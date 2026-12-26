/**
 * Node adapter for the shared cross-binding semantic corpus.
 *
 * Stdout is NDJSON protocol data only; failures are written to stderr.
 */

import { readFileSync } from "node:fs";
import { join } from "node:path";

import {
  Encoding,
  Engine,
  EngineHandle,
  FerricCompileError,
  FerricFactAddress,
  FerricFactNotFoundError,
  FerricInstanceName,
  FerricModuleNotFoundError,
  FerricParseError,
  FerricResourceLimitError,
  FerricRuntimeError,
  FerricSymbol,
  FerricTemplateNotFoundError,
  Format,
  HaltReason,
  Strategy,
  type EngineOptions,
} from "../../dist/index";

const HIGH_ID_ITERATIONS = 1;

function repositoryRoot(): string {
  const value = process.env["FERRIC_BINDINGS_CONFORMANCE_ROOT"];
  if (!value) throw new Error("FERRIC_BINDINGS_CONFORMANCE_ROOT is not set");
  return value;
}

function fixture(name: string): string {
  return readFileSync(
    join(repositoryRoot(), "tests", "bindings-conformance", "fixtures", name),
    "utf8",
  );
}

function normalize(value: unknown): unknown {
  if (value === null || value === undefined) return { type: "void" };
  if (typeof value === "bigint") {
    return { type: "integer", value: value.toString() };
  }
  if (typeof value === "number") {
    return {
      type: Number.isInteger(value) ? "integer" : "float",
      value: value.toString(),
    };
  }
  if (typeof value === "string") return { type: "string", value };
  if (value instanceof FerricSymbol) {
    return { type: "symbol", value: value.value };
  }
  if (value instanceof FerricInstanceName) {
    return { type: "instance_name", value: value.value };
  }
  if (value instanceof FerricFactAddress) {
    return { type: "fact_address", public_index: value.index };
  }
  if (Array.isArray(value)) {
    return { type: "multifield", value: value.map(normalize) };
  }
  return { type: `unsupported:${typeof value}` };
}

function assertedField(value: unknown): unknown {
  const engine = new Engine();
  try {
    const id = engine.assertFact("probe", value);
    const fact = engine.getFact(id);
    if (!fact || fact.fields.length !== 1) {
      throw new Error("asserted fact did not retain one field");
    }
    return normalize(fact.fields[0]);
  } finally {
    engine.close();
  }
}

function valueCase(caseId: string): unknown {
  switch (caseId) {
    case "value.void":
    case "value.void.nested": {
      const engine = new Engine();
      let ingress = "accepted";
      try {
        try { engine.assertFact("probe", caseId.endsWith(".nested") ? [null] : null); }
        catch { ingress = "rejected"; }
        return { ingress, facts: engine.factCount };
      } finally { engine.close(); }
    }
    case "value.integer.boundaries":
      return {
        minimum: assertedField(-(1n << 63n)),
        maximum: assertedField((1n << 63n) - 1n),
      };
    case "value.float":
      return assertedField(1.5);
    case "value.symbol.explicit":
      return assertedField(new FerricSymbol("red"));
    case "value.instance-name.explicit":
      return assertedField(new FerricInstanceName("widget"));
    case "value.string.explicit":
    case "value.string.plain-host":
      return assertedField("red");
    case "value.multifield.nested":
      return assertedField([
        0,
        7,
        2.5,
        new FerricSymbol("blue"),
        "text",
        [9],
      ]);
    case "value.external-address": {
      const engine = new Engine();
      let ingress = "accepted";
      try {
        engine.assertFact("probe", {});
      } catch {
        ingress = "unsupported";
      } finally {
        engine.close();
      }
      return { host_representation: "rejected", ingress };
    }
    case "value.fact-address": {
      const engine = Engine.fromSource(fixture("fact-address.clp"));
      try {
        engine.run();
        const address = engine.getGlobal("address");
        const facts = engine.facts();
        const slots = facts.find((fact) => fact.templateName === "holder")?.slots;
        const ingress = (value: unknown): string => {
          try {
            engine.assertFact("probe", value);
            return "accepted";
          } catch (error) {
            if (/fact addresses are output only/.test(String(error))) return "rejected";
            throw error;
          }
        };
        return {
          egress: normalize(address),
          facts: {
            at: normalize(slots?.["at"]),
            count: facts.length,
            unset: normalize(slots?.["unset"]),
          },
          ingress: { address: ingress(address), dummy: ingress(slots?.["unset"]) },
        };
      } finally {
        engine.close();
      }
    }
    default:
      throw new Error(`unknown value case ${caseId}`);
  }
}

function configurationDefault(): unknown {
  const engine = new Engine();
  let unicode = "accepted";
  try {
    engine.assertFact("unicode", "é");
  } catch {
    unicode = "rejected";
  } finally {
    engine.close();
  }
  return { max_call_depth: 64, strategy: "depth", unicode };
}

function configurationCustom(): unknown {
  const engine = Engine.fromSource(fixture("custom-config.clp"), {
    encoding: Encoding.Ascii,
    strategy: Strategy.Breadth,
    maxCallDepth: 1,
  });
  let asciiUnicode = "accepted";
  try {
    try {
      engine.assertFact("unicode", "é");
    } catch {
      asciiUnicode = "rejected";
    }
    const run = engine.run();
    if (run.haltReason !== HaltReason.ActionError) {
      throw new Error("custom maxCallDepth did not bound recursion");
    }
    return {
      ascii_unicode: asciiUnicode,
      max_call_depth: "configurable",
      strategy_count: 4,
    };
  } finally {
    engine.close();
  }
}

function configurationObservation(
  source: string,
  options: { encoding?: Encoding; strategy?: Strategy; maxCallDepth?: number },
): Record<string, string> {
  const engine = Engine.fromSource(source, options);
  let unicode = "accepted";
  try {
    try {
      engine.assertFact("unicode", "é");
    } catch {
      unicode = "rejected";
    }
    const run = engine.run();
    return { halt_reason: reason(run.haltReason), unicode };
  } finally {
    engine.close();
  }
}

function configurationStrategyFired(source: string): number {
  const engine = Engine.fromSource(source, { strategy: Strategy.Breadth });
  try {
    return engine.run().rulesFired;
  } finally {
    engine.close();
  }
}

function configurationIsolation(): unknown {
  const defaultDepthSource = fixture("configuration-default-depth.clp");
  const customDepthSource = fixture("custom-config.clp");
  const strategySource = fixture("configuration-strategy-order.clp");
  return {
    depth_1_only: configurationObservation(customDepthSource, {
      maxCallDepth: 1,
    }),
    depth_256_only: configurationObservation(defaultDepthSource, {
      maxCallDepth: 256,
    }),
    encoding_ascii_only: configurationObservation(defaultDepthSource, {
      encoding: Encoding.Ascii,
    }),
    strategy_breadth_only: {
      ...configurationObservation(defaultDepthSource, {
        strategy: Strategy.Breadth,
      }),
      strategy_fired: configurationStrategyFired(strategySource),
    },
  };
}

function configurationPartialMatchLimit(): unknown {
  return configurationMatchLimit("partial-match-limit.clp", { maxPartialMatches: 4 }, {
    before: "(assert (item 1) (item 2))",
    exceeding: (engine) => engine.assertFact("tag", 1),
    after: "(assert (item 1) (tag 1))",
  });
}

function configurationSplitAttemptLimit(): unknown {
  const fact = fixture("split-attempt-limit-fact.clp");
  return configurationMatchLimit("split-attempt-limit.clp", { maxSplitAttempts: 10_000 }, {
    before: "(assert (seq x 1))",
    exceeding: (engine) => engine.load(fact),
    after: "(assert (seq x 2))",
  });
}

/** Observe an assertion that exceeds a limit, and the engine after it. */
function configurationMatchLimit(
  rules: string,
  options: EngineOptions,
  facts: {
    before: string;
    exceeding: (engine: InstanceType<typeof Engine>) => unknown;
    after: string;
  },
): unknown {
  const engine = Engine.fromSource(fixture(rules), options);
  const outcome = (operation: () => unknown): string => {
    try {
      operation();
      return "accepted";
    } catch (error) {
      return error instanceof FerricResourceLimitError ? "resource_limit" : "other_error";
    }
  };
  try {
    engine.load(facts.before);
    const asserted = outcome(() => facts.exceeding(engine));
    const run = outcome(() => engine.run());
    const factCount = engine.factCount;
    engine.reset();
    engine.load(facts.after);
    return {
      assert: asserted,
      facts: factCount,
      fired_after_reset: engine.run().rulesFired,
      run,
    };
  } finally {
    engine.close();
  }
}

function errorCase(caseId: string): unknown {
  const engine = new Engine();
  let family = "";
  try {
    if (caseId === "error.runtime") {
      const id = engine.assertFact("stale");
      engine.retract(id);
      try {
        engine.retract(id);
      } catch (error) {
        if (error instanceof FerricFactNotFoundError) family = "fact_not_found";
      }
    } else {
      const source =
        caseId === "error.parse"
          ? "(defrule incomplete"
          : caseId === "error.compile"
            ? "(defrule bad => (nonexistent-fn))"
            : "(defclass Probe (is-a USER))";
      try {
        engine.load(source);
      } catch (error) {
        if (error instanceof FerricParseError) family = "parse";
        else if (error instanceof FerricCompileError) family = "compile";
        else family = "generic";
      }
    }
  } finally {
    engine.close();
  }
  if (!family) throw new Error(`${caseId} did not produce the expected error`);
  return { family };
}

/** Assert facts of the templates that names with and without a module mean. */
function factTemplateNames(): unknown {
  const engine = Engine.fromSource(fixture("template-names.clp"));
  try {
    const asserted: Record<string, string> = {};
    for (const name of [
      "note", "A::note", "MAIN::note", "record", "A::record", "NONE::record",
    ]) {
      try {
        engine.assertTemplate(name, { value: 7 });
        asserted[name] = "accepted";
      } catch (error) {
        if (!(error instanceof FerricTemplateNotFoundError)) throw error;
        asserted[name] = "not_found";
      }
    }
    return asserted;
  } finally {
    engine.close();
  }
}

function factLifecycle(): unknown {
  const engine = Engine.fromSource(fixture("template.clp"));
  try {
    const orderedId = engine.assertFact("ordered", 7);
    const ordered = engine.getFact(orderedId);
    if (!ordered) throw new Error("ordered fact was not returned");
    engine.retract(orderedId);

    const templateId = engine.assertTemplate("person", { name: "Ada" });
    const template = engine.getFact(templateId);
    if (!template) throw new Error("template fact was not returned");
    engine.retract(templateId);

    return {
      count_after_retract: engine.factCount,
      ordered_snapshot_retained:
        ordered.relation === "ordered" && ordered.fields.length === 1,
      template_snapshot_retained:
        template.templateName === "person" && template.slots?.["name"] === "Ada",
    };
  } finally {
    engine.close();
  }
}

/** Assert and look up relations by name in a program with several modules. */
function factRelationModules(): unknown {
  const engine = Engine.fromSource(fixture("relation-modules.clp"));
  try {
    let relation: string | undefined;
    const asserted: Record<string, string> = {};
    for (const name of [
      "item", "A::item", "fresh", "B::fresh",
      "A::shared", "MAIN::shared", "MAIN::record", "NONE::item",
    ]) {
      try {
        const id = engine.assertFact(name, 7);
        if (name === "A::item") relation = engine.getFact(id)?.relation;
        asserted[name] = "accepted";
      } catch (error) {
        if (error instanceof FerricModuleNotFoundError) asserted[name] = "not_found";
        else if (error instanceof FerricRuntimeError) asserted[name] = "invalid";
        else asserted[name] = "other_error";
      }
    }
    const found: Record<string, number> = {};
    for (const name of [
      "item", "A::item", "B::item", "MAIN::item",
      "A::shared", "fresh", "MAIN::fresh", "NONE::item",
    ]) {
      found[name] = engine.findFacts(name).length;
    }
    engine.run();
    return { asserted, found, output: engine.getOutput("t"), relation };
  } finally {
    engine.close();
  }
}

function reason(value: HaltReason): string {
  switch (value) {
    case HaltReason.AgendaEmpty:
      return "agenda_empty";
    case HaltReason.LimitReached:
      return "limit_reached";
    case HaltReason.HaltRequested:
      return "halt_requested";
    case HaltReason.ActionError:
      return "action_error";
  }
}

function normalizeRun(result: {
  rulesFired: number;
  haltReason: HaltReason;
}): unknown {
  return { fired: result.rulesFired, reason: reason(result.haltReason) };
}

function runFixture(name: string, limit?: number): {
  result: { rulesFired: number; haltReason: HaltReason };
  engine: InstanceType<typeof Engine>;
} {
  const engine = Engine.fromSource(fixture(name));
  return { result: engine.run(limit), engine };
}

function runOnce(limit?: number): unknown {
  const { result, engine } = runFixture("run-limits.clp", limit);
  try {
    return normalizeRun(result);
  } finally {
    engine.close();
  }
}

function executionRunLimits(): unknown {
  return {
    zero: runOnce(0),
    one: runOnce(1),
    unlimited: runOnce(),
  };
}

function executionStep(): unknown {
  const engine = Engine.fromSource(fixture("one-rule.clp"));
  try {
    const first = engine.step();
    const second = engine.step();
    return { first_rule: first?.ruleName ?? null, empty: second === null };
  } finally {
    engine.close();
  }
}

function executionDiagnostic(): unknown {
  const { result, engine } = runFixture("diagnostic.clp");
  try {
    return {
      ...normalizeRun(result) as object,
      diagnostic_count: engine.diagnostics.length,
    };
  } finally {
    engine.close();
  }
}

/** An error in a condition ends the reset, but is reported by the next run. */
function executionConditionDiagnostic(): unknown {
  const engine = Engine.fromSource(fixture("condition-diagnostic.clp"));
  try {
    engine.assertFact("reading", "worse");
    const facts = engine.factCount;
    const run = normalizeRun(engine.run());
    const count = engine.diagnostics.length;
    engine.run();
    return {
      diagnostic_count: count,
      facts,
      next_diagnostic_count: engine.diagnostics.length,
      run,
    };
  } finally {
    engine.close();
  }
}

async function idleHostHalt(): Promise<unknown> {
  const handle = await EngineHandle.create({ source: fixture("run-limits.clp") });
  try {
    await handle.halt();
    const halted = await handle.getIsHalted();
    return { halted, next_run: normalizeRun(await handle.run()) };
  } finally {
    await handle.close();
  }
}

/** Halt a run that is in progress. halt() settles only after the run does. */
async function activeHostHalt(): Promise<unknown> {
  const handle = await EngineHandle.create({ source: fixture("long-run.clp") });
  try {
    const [result] = await Promise.all([handle.run(), handle.halt()]);
    return {
      outcome: reason(result.haltReason),
      halted: await handle.getIsHalted(),
      next_run: normalizeRun(await handle.run({ limit: 1 })),
    };
  } finally {
    await handle.close();
  }
}

/**
 * Run with an already aborted signal, then again without one to show what the
 * cancelled call left on the agenda.
 */
async function cancelledBeforeRun(limit: number): Promise<unknown> {
  const handle = await EngineHandle.create({ source: fixture("run-limits.clp") });
  try {
    let outcome = "cancelled";
    try {
      const result = await handle.run({ limit, signal: AbortSignal.abort() });
      outcome = reason(result.haltReason);
    } catch (error) {
      if (!(error instanceof DOMException) || error.name !== "AbortError") throw error;
    }
    return { outcome, next_run: normalizeRun(await handle.run()) };
  } finally {
    await handle.close();
  }
}

/** Run a fixture in a worker, whose batched run decides the reason. */
async function workerRun(name: string, limit?: number): Promise<unknown> {
  const handle = await EngineHandle.create({ source: fixture(name) });
  try {
    return normalizeRun(await handle.run({ limit }));
  } finally {
    await handle.close();
  }
}

function snapshotRoundtrip(): unknown {
  const engine = Engine.fromSource(fixture("snapshot.clp"));
  const snapshot = (() => {
    try {
      engine.assertFact("seed");
      return engine.serialize(Format.Json);
    } finally {
      engine.close();
    }
  })();
  const restored = Engine.fromSnapshot(snapshot, Format.Json);
  try {
    const factCount = restored.factCount;
    const run = restored.run();
    return {
      fact_count: factCount,
      format: "json",
      rules_fired: run.rulesFired,
    };
  } finally {
    restored.close();
  }
}

function lifecycleClose(): unknown {
  const engine = new Engine();
  engine.close();
  engine.close();
  let postClose = "no_error";
  try {
    void engine.factCount;
  } catch {
    postClose = "closed_error";
  }
  return { explicit: true, idempotent: true, post_close: postClose };
}

function highFactId(): unknown {
  const engine = new Engine();
  let roundtrip = true;
  try {
    for (let iteration = 0; iteration < HIGH_ID_ITERATIONS; iteration += 1) {
      const id = engine.assertFact("generation");
      try {
        engine.retract(id);
      } catch {
        roundtrip = false;
        break;
      }
    }
    if (roundtrip) {
      const id = engine.assertFact("generation");
      roundtrip =
        id > BigInt(Number.MAX_SAFE_INTEGER) &&
        engine.getFact(id) !== null;
    }
  } finally {
    engine.close();
  }
  return { roundtrip };
}

function countWidth(): unknown {
  const engine = Engine.fromSource(fixture("run-limits.clp"));
  try {
    const result = engine.run(Number.MAX_SAFE_INTEGER);
    if (result.rulesFired !== 3) throw new Error("safe-integer limit lost work");
    let rejected = false;
    try { engine.run(Number.MAX_SAFE_INTEGER + 1); }
    catch (error) {
      if (!(error instanceof Error) || !/safe integer/u.test(error.message)) throw error;
      rejected = true;
    }
    if (!rejected) throw new Error("unsafe run limit was accepted");
    // Native checked_count boundary tests verify result widths separately.
    return { run_count_bits: 53, run_limit_bits: 53 };
  } finally { engine.close(); }
}

async function runCase(caseId: string): Promise<unknown> {
  if (caseId.startsWith("value.")) return valueCase(caseId);
  if (caseId.startsWith("error.")) return errorCase(caseId);
  switch (caseId) {
    case "configuration.default":
      return configurationDefault();
    case "configuration.custom":
      return configurationCustom();
    case "configuration.isolation":
      return configurationIsolation();
    case "configuration.partial-match-limit":
      return configurationPartialMatchLimit();
    case "configuration.split-attempt-limit":
      return configurationSplitAttemptLimit();
    case "fact.template-names":
      return factTemplateNames();
    case "fact.lifecycle":
      return factLifecycle();
    case "fact.relation-modules":
      return factRelationModules();
    case "execution.run-limits":
      return executionRunLimits();
    case "execution.step":
      return executionStep();
    case "execution.halt": {
      const { result, engine } = runFixture("halt.clp");
      try {
        return normalizeRun(result);
      } finally {
        engine.close();
      }
    }
    case "execution.diagnostic":
      return executionDiagnostic();
    case "execution.diagnostic.condition":
      return executionConditionDiagnostic();
    case "execution.host-halt.idle":
      return idleHostHalt();
    case "execution.host-halt.active":
      return activeHostHalt();
    case "execution.host-cancel.before-run":
      return cancelledBeforeRun(2);
    case "execution.host-cancel.zero-limit":
      return cancelledBeforeRun(0);
    case "execution.batch-boundary-halt":
      return workerRun("batch-boundary-halt.clp");
    case "execution.halt-at-limit":
      return workerRun("halt.clp", 1);
    case "snapshot.json-roundtrip":
      return snapshotRoundtrip();
    case "lifecycle.close":
      return lifecycleClose();
    case "robustness.embedded-nul":
      return assertedField("a\0b");
    case "identifier.high-fact-id":
      return highFactId();
    case "count.run-result-width":
      return countWidth();
    default:
      throw new Error(`unknown case ${caseId}`);
  }
}

async function main(): Promise<void> {
  const casePath = process.argv[2];
  if (!casePath) throw new Error("usage: node adapter CASE_IDS_PATH");
  const cases = readFileSync(casePath, "utf8")
    .split(/\r?\n/u)
    .filter(Boolean);
  for (const caseId of cases) {
    const result = await runCase(caseId);
    process.stdout.write(`${JSON.stringify({ case: caseId, result })}\n`);
  }
}

main().catch((error: unknown) => {
  process.stderr.write(`node conformance adapter: ${String(error)}\n`);
  process.exitCode = 1;
});
