import { test } from "node:test";
import * as assert from "node:assert/strict";
import { EngineHandle, EnginePool, FerricCompileError, FerricIOError, FerricResourceLimitError, FerricRuntimeError, FerricSymbol } from "../../../helpers/ferric";
import { addFiredCount } from "../../../../dist/limit-validation";

const LOOP = "(defrule count ?f <- (counter ?n) => (retract ?f) (assert (counter (+ ?n 1))))";

test("worker execution permits event-loop progress and retains exact bounded work", { timeout: 15000 }, async () => {
  const engine = await EngineHandle.create({ source: LOOP });
  let turns = 0;
  const timer = setInterval(() => { turns++; }, 0);
  try {
    await engine.assertFact("counter", 0);
    const before = turns;
    const result = await engine.run({ limit: 100000 });
    assert.equal(result.rulesFired, 100000);
    assert.ok(turns > before, "the calling event loop must progress during native work");
    assert.deepEqual((await engine.findFacts("counter"))[0].fields, [100000]);
    assert.ok((await engine.serialize()).length > 0);
    await assert.rejects(engine.load("(unknown-construct x)"), FerricCompileError);
    await assert.rejects(engine.loadFile("/ferric/no-such-file.clp"), FerricIOError);
  } finally { clearInterval(timer); await engine.close(); }
});

test("worker and pool limits reject unsafe numbers and accumulated progress cannot round", async () => {
  const engine = await EngineHandle.create();
  const pool = await EnginePool.create([{ name: "test", source: LOOP }], { threads: 1 });
  try {
    await assert.rejects(engine.run({ limit: Number.MAX_SAFE_INTEGER + 1 }), /safe integer/);
    await assert.rejects(engine.run(100 as unknown as { limit?: number }), /options must be an object/);
    await assert.rejects(pool.evaluate("test", { limit: Number.MAX_SAFE_INTEGER + 1 }), /safe integer/);
    assert.equal(addFiredCount(Number.MAX_SAFE_INTEGER - 2, 2), Number.MAX_SAFE_INTEGER);
    assert.throws(() => addFiredCount(Number.MAX_SAFE_INTEGER, 1), FerricRuntimeError);
  } finally { await Promise.all([engine.close(), pool.close()]); }
});

// Starts more than a dozen workers, one after another.
test("worker constructors reject invalid numeric configuration and snapshot selectors", { timeout: 30000 }, async () => {
  for (const options of [{ maxCallDepth: -1 }, { maxCallDepth: 1.5 }, { maxPartialMatches: 0 }, { maxSplitAttempts: 0 }, { strategy: 2 ** 32 }, { encoding: 0.5 }]) {
    await assert.rejects(EngineHandle.create(options), /maxCallDepth|maxPartialMatches|maxSplitAttempts|strategy|encoding/);
    // Pools instantiate named engines lazily on first use.
    const pool = await EnginePool.create([{ name: "invalid", options }]);
    try { await assert.rejects(pool.evaluate("invalid", {}), /maxCallDepth|maxPartialMatches|maxSplitAttempts|strategy|encoding/); }
    finally { await pool.close(); }
  }
  const engine = await EngineHandle.create();
  try {
    await assert.rejects(engine.serialize(0.5), /snapshot format/);
    const saved = await engine.serialize();
    await assert.rejects(EngineHandle.create({ snapshot: { data: saved, format: 2 ** 32 } }), /snapshot format/);
  } finally { await engine.close(); }
});

test("maxPartialMatches crosses the worker boundary with its error class", async () => {
  const source = "(defrule pair (a ?) (b ?) =>)";
  const options = { maxPartialMatches: 4 };
  const engine = await EngineHandle.create({ source, ...options });
  const pool = await EnginePool.create([{ name: "pair", source, options }], { threads: 1 });
  const facts = [1, 2].map((value) => ({ kind: "ordered" as const, relation: "a", fields: [value] }));
  try {
    for (const { relation, fields } of facts) await engine.assertFact(relation, ...fields);
    await assert.rejects(engine.assertFact("b", 1), FerricResourceLimitError);
    await assert.rejects(engine.run(), FerricResourceLimitError);
    await engine.reset();
    assert.equal((await engine.run()).rulesFired, 0);
    const exceeding = { facts: [...facts, { kind: "ordered" as const, relation: "b", fields: [1] }] };
    await assert.rejects(pool.evaluate("pair", exceeding), FerricResourceLimitError);
    // Each evaluation starts with a reset.
    assert.equal((await pool.evaluate("pair", { facts })).runResult.rulesFired, 0);
  } finally { await Promise.all([engine.close(), pool.close()]); }
});

test("maxSplitAttempts crosses the worker boundary with its error class", async () => {
  const multifields = Array.from({ length: 12 }, (_, index) => `$?c${index}`).join(" ");
  const source = `(defrule slow (seq ${multifields} x $?c0 z) =>)`;
  const options = { maxSplitAttempts: 1000 };
  const engine = await EngineHandle.create({ source, ...options });
  const pool = await EnginePool.create([{ name: "slow", source, options }], { threads: 1 });
  const fields = [...Array<number>(32).fill(1), new FerricSymbol("x"), 2, new FerricSymbol("z")];
  try {
    await assert.rejects(engine.assertFact("seq", ...fields), FerricResourceLimitError);
    await engine.reset();
    assert.equal((await engine.run()).rulesFired, 0);
    const facts = [{ kind: "ordered" as const, relation: "seq", fields }];
    await assert.rejects(pool.evaluate("slow", { facts }), FerricResourceLimitError);
    assert.equal((await pool.evaluate("slow", {})).runResult.rulesFired, 0);
  } finally { await Promise.all([engine.close(), pool.close()]); }
});
