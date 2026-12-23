import Ferric
import Foundation

/// One normalized observation, encoded as JSON.
enum JSON: Sendable, Encodable {
  case null
  case bool(Bool)
  case int(Int)
  case string(String)
  case array([JSON])
  case object([String: JSON])

  func encode(to encoder: any Encoder) throws {
    var container = encoder.singleValueContainer()
    switch self {
    case .null: try container.encodeNil()
    case .bool(let value): try container.encode(value)
    case .int(let value): try container.encode(value)
    case .string(let value): try container.encode(value)
    case .array(let values): try container.encode(values)
    case .object(let members): try container.encode(members)
    }
  }
}

struct AdapterError: Error, CustomStringConvertible {
  let description: String

  init(_ description: String) { self.description = description }
}

func fixture(_ name: String) throws -> String {
  let environment = ProcessInfo.processInfo.environment
  guard let root = environment["FERRIC_BINDINGS_CONFORMANCE_ROOT"], !root.isEmpty else {
    throw AdapterError("FERRIC_BINDINGS_CONFORMANCE_ROOT is not set")
  }
  let url = URL(fileURLWithPath: root)
    .appendingPathComponent("tests/bindings-conformance/fixtures")
    .appendingPathComponent(name)
  return try String(contentsOf: url, encoding: .utf8)
}

/// Run `body` with a fresh engine, loaded from a fixture and reset when one is
/// named, and close the engine afterwards.
func withEngine<Result: Sendable>(
  fixture name: String? = nil,
  config: EngineConfig = EngineConfig(),
  _ body: (Engine) async throws -> Result
) async throws -> Result {
  let engine = try await Engine.create(config: config)
  do {
    if let name {
      try await engine.load(try fixture(name))
      try await engine.reset()
    }
    let result = try await body(engine)
    try await engine.close()
    return result
  } catch {
    try? await engine.close()
    throw error
  }
}

func normalize(_ value: Value) -> JSON {
  switch value {
  case .void: return .object(["type": .string("void")])
  case .integer(let number):
    return .object(["type": .string("integer"), "value": .string(String(number))])
  case .float(let number):
    return .object(["type": .string("float"), "value": .string(String(number))])
  case .symbol(let name): return .object(["type": .string("symbol"), "value": .string(name)])
  case .string(let text): return .object(["type": .string("string"), "value": .string(text)])
  case .instanceName(let name):
    return .object(["type": .string("instance_name"), "value": .string(name)])
  case .multifield(let values):
    return .object(["type": .string("multifield"), "value": .array(values.map(normalize))])
  case .factAddress(let index):
    let publicIndex: JSON = if let index { .int(Int(index)) } else { .null }
    return .object(["type": .string("fact_address"), "public_index": publicIndex])
  }
}

func normalize(_ reason: HaltReason) -> JSON {
  switch reason {
  case .agendaEmpty: return .string("agenda_empty")
  case .limitReached: return .string("limit_reached")
  case .haltRequested: return .string("halt_requested")
  case .actionError: return .string("action_error")
  }
}

func normalize(_ result: RunResult) -> JSON {
  .object(["fired": .int(Int(result.rulesFired)), "reason": normalize(result.haltReason)])
}

/// Assert one field and report whether the binding or the engine rejected it.
/// Other failures propagate, so an unrelated error is not taken for a rejection.
func ingress(_ value: Value, into engine: Engine) async throws -> String {
  do {
    _ = try await engine.assertFact("probe", fields: [value])
    return "accepted"
  } catch EngineError.invalidArgument {
    return "rejected"
  }
}
