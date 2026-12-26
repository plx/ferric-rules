import Ferric

// Native error codes that `EngineError.native` carries; see `FerricError` in ferric.h.
private let nativeErrorFamilies: [Int32: String] = [
  3: "fact_not_found", 4: "parse", 5: "compile", 9: "invalid_argument", 16: "resource_limit",
]

/// Observe one corpus case.
func observe(_ caseID: String) async throws -> JSON {
  switch caseID {
  case "value.void": return try await voidValue(.void)
  case "value.void.nested": return try await voidValue(.multifield([.void]))
  case "value.integer.boundaries":
    return .object([
      "minimum": try await assertedField(.integer(.min)),
      "maximum": try await assertedField(.integer(.max)),
    ])
  case "value.float": return try await assertedField(.float(1.5))
  case "value.symbol.explicit": return try await assertedField(.symbol("red"))
  case "value.instance-name.explicit": return try await assertedField(.instanceName("widget"))
  case "value.string.explicit", "value.string.plain-host":
    return try await assertedField(.string("red"))
  case "value.multifield.nested":
    return try await assertedField(
      .multifield([
        .integer(0), .integer(7), .float(2.5), .symbol("blue"), .string("text"),
        .multifield([.integer(9)]),
      ])
    )
  case "value.external-address":
    // `Value` has no external-address case, so neither direction can be written.
    return .object([
      "host_representation": .string("rejected"), "ingress": .string("unsupported"),
    ])
  case "value.fact-address": return try await factAddress()
  case "configuration.default": return try await configurationDefault()
  case "configuration.custom": return try await configurationCustom()
  case "configuration.isolation": return try await configurationIsolation()
  case "configuration.partial-match-limit": return try await configurationPartialMatchLimit()
  case "configuration.split-attempt-limit": return try await configurationSplitAttemptLimit()
  case "error.parse": return try await loadError("(defrule incomplete")
  case "error.compile": return try await loadError("(defrule bad => (nonexistent-fn))")
  case "error.unsupported-construct": return try await loadError("(defclass Probe (is-a USER))")
  case "error.runtime": return try await staleRetract()
  case "fact.template-names": return try await factTemplateNames()
  case "fact.lifecycle": return try await factLifecycle()
  case "fact.relation-modules": return try await factRelationModules()
  case "execution.run-limits":
    return .object([
      "zero": try await run("run-limits.clp", limit: 0),
      "one": try await run("run-limits.clp", limit: 1),
      "unlimited": try await run("run-limits.clp"),
    ])
  case "execution.step": return try await step()
  case "execution.halt": return try await run("halt.clp")
  case "execution.halt-at-limit": return try await run("halt.clp", limit: 1)
  case "execution.diagnostic": return try await diagnostic()
  case "execution.diagnostic.condition": return try await conditionDiagnostic()
  case "execution.batch-boundary-halt": return try await run("batch-boundary-halt.clp")
  case "execution.host-halt.idle": return try await idleHostHalt()
  case "execution.host-halt.active": return try await activeHostHalt()
  case "execution.host-cancel.before-run": return try await cancelledBeforeRun(limit: 2)
  case "execution.host-cancel.zero-limit": return try await cancelledBeforeRun(limit: 0)
  case "snapshot.json-roundtrip": return try await snapshotRoundTrip()
  case "lifecycle.close": return try await lifecycleClose()
  case "robustness.embedded-nul": return try await embeddedNUL()
  case "identifier.high-fact-id": return try await highFactID()
  case "count.run-result-width": return try await runResultWidth()
  default: throw AdapterError("unknown case")
  }
}

// MARK: - Values

private func assertedField(_ value: Value) async throws -> JSON {
  try await withEngine { engine in
    try await engine.assertFact("probe", fields: [value])
    let facts = try await engine.findFacts(relation: "probe")
    guard facts.count == 1, case .ordered(_, _, let fields) = facts[0], fields.count == 1 else {
      throw AdapterError("asserted fact did not retain one field")
    }
    return normalize(fields[0])
  }
}

private func voidValue(_ value: Value) async throws -> JSON {
  try await withEngine { engine in
    let outcome = try await ingress(value, into: engine)
    return .object([
      "ingress": .string(outcome), "facts": .int(try await engine.facts().count),
    ])
  }
}

private func factAddress() async throws -> JSON {
  try await withEngine(fixture: "fact-address.clp") { engine in
    _ = try await engine.run()
    guard let address = try await engine.global("address") else {
      throw AdapterError("global address is missing")
    }
    let facts = try await engine.facts()
    var slots: [String: Value] = [:]
    for case .template(_, "holder", let values) in facts { slots = values }
    guard let at = slots["at"], let unset = slots["unset"] else {
      throw AdapterError("holder fact is missing")
    }
    return .object([
      "egress": normalize(address),
      "facts": .object([
        "at": normalize(at), "count": .int(facts.count), "unset": normalize(unset),
      ]),
      "ingress": .object([
        "address": .string(try await ingress(address, into: engine)),
        "dummy": .string(try await ingress(unset, into: engine)),
      ]),
    ])
  }
}

// MARK: - Configuration

/// Whether the engine's encoding accepts a non-ASCII string.
private func unicodeIngress(_ engine: Engine) async throws -> JSON {
  do {
    _ = try await engine.assertFact("unicode", fields: [.string("\u{e9}")])
    return .string("accepted")
  } catch EngineError.native {
    return .string("rejected")
  }
}

private func configurationDefault() async throws -> JSON {
  let config = EngineConfig()
  return try await withEngine(config: config) { engine in
    .object([
      "max_call_depth": .int(config.maxCallDepth),
      "strategy": .string(String(describing: config.strategy)),
      "unicode": try await unicodeIngress(engine),
    ])
  }
}

private func configurationCustom() async throws -> JSON {
  let config = EngineConfig(stringEncoding: .ascii, strategy: .breadth, maxCallDepth: 1)
  return try await withEngine(fixture: "custom-config.clp", config: config) { engine in
    let unicode = try await unicodeIngress(engine)
    guard try await engine.run().haltReason == .actionError else {
      throw AdapterError("custom maxCallDepth did not bound recursion")
    }
    let strategies = (0..<32).compactMap { ConflictResolutionStrategy(rawValue: $0) }
    return .object([
      "ascii_unicode": unicode,
      "max_call_depth": .string("configurable"),
      "strategy_count": .int(strategies.count),
    ])
  }
}

private func configurationObservation(
  _ name: String, _ config: EngineConfig
) async throws -> [String: JSON] {
  try await withEngine(fixture: name, config: config) { engine in
    let unicode = try await unicodeIngress(engine)
    let result = try await engine.run()
    return ["halt_reason": normalize(result.haltReason), "unicode": unicode]
  }
}

private func configurationIsolation() async throws -> JSON {
  let defaultDepth = "configuration-default-depth.clp"
  let breadth = EngineConfig(strategy: .breadth)
  var strategyOnly = try await configurationObservation(defaultDepth, breadth)
  strategyOnly["strategy_fired"] = try await withEngine(
    fixture: "configuration-strategy-order.clp", config: breadth
  ) { engine in
    .int(Int(try await engine.run().rulesFired))
  }
  return .object([
    "depth_1_only": .object(
      try await configurationObservation("custom-config.clp", EngineConfig(maxCallDepth: 1))
    ),
    "depth_256_only": .object(
      try await configurationObservation(defaultDepth, EngineConfig(maxCallDepth: 256))
    ),
    "encoding_ascii_only": .object(
      try await configurationObservation(defaultDepth, EngineConfig(stringEncoding: .ascii))
    ),
    "strategy_breadth_only": .object(strategyOnly),
  ])
}

private func configurationPartialMatchLimit() async throws -> JSON {
  try await configurationMatchLimit(
    rules: "partial-match-limit.clp",
    config: EngineConfig(maxPartialMatches: 4),
    before: "(assert (item 1) (item 2))",
    exceeding: { engine in _ = try await engine.assertFact("tag", fields: [.integer(1)]) },
    after: "(assert (item 1) (tag 1))"
  )
}

private func configurationSplitAttemptLimit() async throws -> JSON {
  let fact = try fixture("split-attempt-limit-fact.clp")
  return try await configurationMatchLimit(
    rules: "split-attempt-limit.clp",
    config: EngineConfig(maxSplitAttempts: 10_000),
    before: "(assert (seq x 1))",
    exceeding: { engine in try await engine.load(fact) },
    after: "(assert (seq x 2))"
  )
}

/// Observe an assertion that exceeds a limit, and the engine after it.
private func configurationMatchLimit(
  rules: String,
  config: EngineConfig,
  before: String,
  exceeding: (Engine) async throws -> Void,
  after: String
) async throws -> JSON {
  try await withEngine(fixture: rules, config: config) { engine in
    func outcome(_ operation: () async throws -> Void) async -> JSON {
      do {
        try await operation()
        return .string("accepted")
      } catch EngineError.native(let code, _) {
        return .string(nativeErrorFamilies[code] ?? "other_error")
      } catch {
        return .string("other_error")
      }
    }
    try await engine.load(before)
    let asserted = await outcome { try await exceeding(engine) }
    let run = await outcome { _ = try await engine.run() }
    let facts = try await engine.facts().count
    try await engine.reset()
    try await engine.load(after)
    return .object([
      "assert": asserted,
      "facts": .int(facts),
      "fired_after_reset": .int(Int(try await engine.run().rulesFired)),
      "run": run,
    ])
  }
}

// MARK: - Errors and facts

private func family(_ code: Int32) throws -> JSON {
  guard let family = nativeErrorFamilies[code] else {
    throw AdapterError("unexpected native error code \(code)")
  }
  return .object(["family": .string(family)])
}

private func loadError(_ source: String) async throws -> JSON {
  try await withEngine { engine in
    do {
      try await engine.load(source)
    } catch EngineError.native(let code, _) {
      return try family(code)
    }
    throw AdapterError("invalid source was accepted")
  }
}

private func staleRetract() async throws -> JSON {
  try await withEngine { engine in
    let id = try await engine.assertFact("stale")
    try await engine.retract(id)
    do {
      try await engine.retract(id)
    } catch EngineError.native(let code, _) {
      return try family(code)
    }
    throw AdapterError("a stale fact was retracted")
  }
}

/// Assert facts of the templates that names with and without a module mean.
private func factTemplateNames() async throws -> JSON {
  try await withEngine(fixture: "template-names.clp") { engine in
    var asserted: [String: JSON] = [:]
    for name in ["note", "A::note", "MAIN::note", "record", "A::record", "NONE::record"] {
      do {
        try await engine.assertTemplate(name, slots: ["value": .integer(7)])
        asserted[name] = .string("accepted")
      } catch EngineError.native(let code, _) {
        asserted[name] = .string(code == 3 ? "not_found" : "other_error")
      }
    }
    return .object(asserted)
  }
}

private func factLifecycle() async throws -> JSON {
  try await withEngine(fixture: "template.clp") { engine in
    let orderedID = try await engine.assertFact("ordered", fields: [.integer(7)])
    let ordered = try await engine.facts().first { $0.id == orderedID }
    try await engine.retract(orderedID)
    let templateID = try await engine.assertTemplate("person", slots: ["name": .string("Ada")])
    let template = try await engine.facts().first { $0.id == templateID }
    try await engine.retract(templateID)
    let count = try await engine.facts().count
    return .object([
      "count_after_retract": .int(count),
      "ordered_snapshot_retained": .bool(
        ordered == .ordered(id: orderedID, relation: "ordered", fields: [.integer(7)])
      ),
      "template_snapshot_retained": .bool(
        template == .template(id: templateID, name: "person", slots: ["name": .string("Ada")])
      ),
    ])
  }
}

/// Assert and look up relations by name in a program with several modules.
private func factRelationModules() async throws -> JSON {
  try await withEngine(fixture: "relation-modules.clp") { engine in
    var relation: JSON = .null
    var asserted: [String: JSON] = [:]
    for name in [
      "item", "A::item", "fresh", "B::fresh",
      "A::shared", "MAIN::shared", "MAIN::record", "NONE::item",
    ] {
      do {
        let id = try await engine.assertFact(name, fields: [.integer(7)])
        asserted[name] = .string("accepted")
        let fact = try await engine.facts().first { $0.id == id }
        if name == "A::item", case .ordered(_, let factRelation, _) = fact {
          relation = .string(factRelation)
        }
      } catch EngineError.native(let code, _) {
        let outcomes: [Int32: String] = [3: "not_found", 9: "invalid"]
        asserted[name] = .string(outcomes[code] ?? "other_error")
      }
    }
    var found: [String: JSON] = [:]
    for name in [
      "item", "A::item", "B::item", "MAIN::item",
      "A::shared", "fresh", "MAIN::fresh", "NONE::item",
    ] {
      found[name] = .int(try await engine.findFacts(relation: name).count)
    }
    _ = try await engine.run()
    let output = try await engine.output(channel: "t")
    return .object([
      "asserted": .object(asserted),
      "found": .object(found),
      "output": output.map(JSON.string) ?? .null,
      "relation": relation,
    ])
  }
}

// MARK: - Execution

private func run(_ name: String, limit: Int? = nil) async throws -> JSON {
  try await withEngine(fixture: name) { engine in
    normalize(try await engine.run(limit: limit))
  }
}

private func step() async throws -> JSON {
  try await withEngine(fixture: "one-rule.clp") { engine in
    guard case .fired = try await engine.step() else {
      throw AdapterError("first step did not fire")
    }
    // `StepResult.fired` carries diagnostics but no rule name.
    let second = try await engine.step()
    return .object(["first_rule": .null, "empty": .bool(second == .agendaEmpty)])
  }
}

private func diagnostic() async throws -> JSON {
  try await withEngine(fixture: "diagnostic.clp") { engine in
    let result = try await engine.run()
    return .object([
      "diagnostic_count": .int(result.diagnostics.count),
      "fired": .int(Int(result.rulesFired)),
      "reason": normalize(result.haltReason),
    ])
  }
}

/// An error in a condition ends the reset, but is reported by the next run.
private func conditionDiagnostic() async throws -> JSON {
  try await withEngine(fixture: "condition-diagnostic.clp") { engine in
    _ = try await engine.assertFact("reading", fields: [.string("worse")])
    let facts = try await engine.facts().count
    let result = try await engine.run()
    let next = try await engine.run()
    return .object([
      "diagnostic_count": .int(result.diagnostics.count),
      "facts": .int(facts),
      "next_diagnostic_count": .int(next.diagnostics.count),
      "run": normalize(result),
    ])
  }
}

private func idleHostHalt() async throws -> JSON {
  try await withEngine(fixture: "run-limits.clp") { engine in
    engine.halt()
    let halted = try await engine.isHalted
    return .object(["halted": .bool(halted), "next_run": normalize(try await engine.run())])
  }
}

/// Halt a run from another task until it ends, then show what it left.
private func activeHostHalt() async throws -> JSON {
  try await withEngine(fixture: "long-run.clp") { engine in
    // A call that comes before the run is admitted does nothing.
    let halting = Task.detached {
      while !Task.isCancelled {
        engine.halt()
        await Task.yield()
      }
    }
    defer { halting.cancel() }
    let result = try await engine.run()
    halting.cancel()
    await halting.value
    let halted = try await engine.isHalted
    return .object([
      "outcome": normalize(result.haltReason),
      "halted": .bool(halted),
      "next_run": normalize(try await engine.run(limit: 1)),
    ])
  }
}

/// Run in a task that is already cancelled, then again in this one to show what
/// the cancelled call left on the agenda.
private func cancelledBeforeRun(limit: Int) async throws -> JSON {
  try await withEngine(fixture: "run-limits.clp") { engine in
    let cancelled = Task {
      withUnsafeCurrentTask { $0?.cancel() }
      return try await engine.run(limit: limit)
    }
    let result = try await cancelled.value
    let halted = try await engine.isHalted
    // No rule in this fixture halts, so haltRequested can only be the host's.
    let outcome: JSON =
      result.haltReason == .haltRequested && !halted
      ? .string("cancelled") : normalize(result.haltReason)
    return .object(["outcome": outcome, "next_run": normalize(try await engine.run())])
  }
}

// MARK: - Snapshots, lifecycle and limits

/// Swift exposes only the recommended CBOR snapshot format.
private func snapshotRoundTrip() async throws -> JSON {
  let snapshot = try await withEngine(fixture: "snapshot.clp") { engine in
    try await engine.assertFact("seed")
    return try await engine.snapshot()
  }
  let restored = try await Engine.restore(snapshot)
  let count = try await restored.facts().count
  let result = try await restored.run()
  try await restored.close()
  return .object([
    "fact_count": .int(count),
    "format": .string("cbor"),
    "rules_fired": .int(Int(result.rulesFired)),
  ])
}

private func lifecycleClose() async throws -> JSON {
  let engine = try await Engine.create()
  try await engine.close()
  try await engine.close()
  var state = "no_error"
  do {
    _ = try await engine.facts()
  } catch EngineError.closed {
    state = "closed_error"
  }
  return .object([
    "explicit": .bool(true), "idempotent": .bool(true), "post_close": .string(state),
  ])
}

private func embeddedNUL() async throws -> JSON {
  do {
    return try await assertedField(.string("a\0b"))
  } catch EngineError.native(let code, _) {
    guard let family = nativeErrorFamilies[code] else {
      throw AdapterError("unexpected native error code \(code)")
    }
    return .object(["error": .string(family)])
  }
}

private func highFactID() async throws -> JSON {
  try await withEngine { engine in
    let retracted = try await engine.assertFact("generation")
    try await engine.retract(retracted)
    let id = try await engine.assertFact("generation")
    let found = try await engine.facts().contains { $0.id == id }
    return .object(["roundtrip": .bool(id.rawValue > 9_007_199_254_740_991 && found)])
  }
}

private func runResultWidth() async throws -> JSON {
  try await withEngine { engine in
    let limit = Int.max
    let result = try await engine.run(limit: limit)
    return .object([
      "run_count_bits": .int(result.rulesFired.bitWidth), "run_limit_bits": .int(limit.bitWidth),
    ])
  }
}
