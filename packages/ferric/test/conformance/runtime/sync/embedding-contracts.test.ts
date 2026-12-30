import { test } from "node:test";
import * as assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { resolve, join } from "node:path";
import { mkdtempSync, openSync, ftruncateSync, closeSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { Engine, FerricSymbol, FerricRuntimeError, FerricParseError, FerricCompileError, FerricIOError, FerricResourceLimitError, FerricSerializationError, Format, HaltReason } from "../../../helpers/ferric";

const nativeAddon = resolve(__dirname, "../../../../../../crates/ferric-rules-napi/ferric-rules-napi.node");

test("native value getters cannot close, mutate or read the reserved engine", () => {
  const source = `
    const assert = require('node:assert/strict');
    const { Engine } = require(${JSON.stringify(nativeAddon)});
    const engine = new Engine();
    let entries = 0;
    const value = { __ferric_symbol: true, get value() {
      entries++;
      for (const operation of [() => engine.close(), () => engine.reset(), () => engine.factCount]) {
        assert.throws(operation, /FerricRuntimeError: reentrant/);
      }
      return 'still-live';
    }};
    engine.assertFact('probe', [value]);
    assert.equal(entries, 1);
    assert.equal(engine.factCount, 1);
    const bad = { __ferric_symbol: true, get value() { throw new Error('getter failed'); }};
    assert.throws(() => engine.assertFact('bad', [bad]), /getter failed/);
    assert.equal(engine.factCount, 1);
    engine.assertFact('after-error', [42]);
    assert.equal(engine.factCount, 2);
    engine.close();
    engine.close();
  `;
  const child = spawnSync(process.execPath, ["-e", source], { encoding: "utf8", timeout: 10000 });
  assert.equal(child.error, undefined);
  assert.equal(child.signal, null, child.stderr);
  assert.equal(child.status, 0, child.stderr);
});

test("native reentry getter errors normalize and preserve cause", () => {
  const engine = new Engine();
  try {
    const value = { __ferric_symbol: true, get value() { return engine.factCount.toString(); } };
    assert.throws(() => engine.assertFact("bad", value), (error: unknown) => {
      assert.ok(error instanceof FerricRuntimeError);
      assert.match(error.message, /reentrant/);
      assert.ok(error.cause instanceof Error);
      return true;
    });
    assert.equal(engine.factCount, 0);
  } finally { engine.close(); }
});

test("symbol marker requires own true marker and string payload", () => {
  const engine = new Engine();
  try {
    for (const value of [
      { __ferric_symbol: false, value: "x" },
      { __ferric_symbol: 0, value: "x" },
      Object.assign(Object.create({ __ferric_symbol: true }), { value: "x" }),
      { value: "x" },
      { __ferric_symbol: true, value: 12 },
    ]) assert.throws(() => engine.assertFact("bad", value));
    assert.equal(engine.factCount, 0);
    engine.assertFact("good", new FerricSymbol("x"));
    engine.assertFact("wire", { __type: "FerricSymbol", value: "from-worker" });
    assert.equal((engine.findFacts("wire")[0].fields![0] as { value: string }).value, "from-worker");
    assert.equal((engine.facts()[0].fields![0] as { value: string }).value, "x");
  } finally { engine.close(); }
});

test("wide counts and limits stay exact and unsafe integer values are rejected", () => {
  const engine = new Engine();
  try {
    engine.load("(deffacts one (item 1)) (defrule consume ?f <- (item ?n) => (retract ?f))");
    engine.reset();
    assert.equal(engine.run(2 ** 32).rulesFired, 1);
    assert.equal(engine.run(Number.MAX_SAFE_INTEGER).rulesFired, 0);
    for (const limit of [-1, 0.5, Infinity, NaN, Number.MAX_SAFE_INTEGER + 1]) {
      assert.throws(() => engine.run(limit), /safe integer/);
    }
    assert.throws(() => engine.assertFact("unsafe", Number.MAX_SAFE_INTEGER + 1), /bigint/);
    engine.assertFact("exact", 9223372036854775807n, -9223372036854775808n);
    assert.deepEqual(engine.findFacts("exact")[0].fields, [9223372036854775807n, -9223372036854775808n]);
  } finally { engine.close(); }
});

test("known load failure families and default CBOR are explicit", () => {
  const engine = new Engine();
  try {
    assert.throws(() => engine.load("(defrule incomplete"), FerricParseError);
    assert.throws(() => engine.load("(unknown-construct x)"), FerricCompileError);
    assert.throws(() => engine.loadFile("/ferric/no-such-file.clp"), FerricIOError);
    engine.assertFact("saved", "payload");
    const snapshot = engine.serialize();
    const restored = Engine.fromSnapshot(snapshot, Format.Cbor);
    try { assert.deepEqual(restored.facts()[0].fields, ["payload"]); }
    finally { restored.close(); }
  } finally { engine.close(); }
});


test("native continuation and factories cannot confuse wrapped Rust types", () => {
  const source = `
    const assert = require('node:assert/strict');
    const fs = require('node:fs');
    const os = require('node:os');
    const path = require('node:path');
    const native = require(${JSON.stringify(nativeAddon)});
    const { Engine, FerricSymbol, __continueRun: continueRun } = native;
    const engine = new Engine();
    const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'ferric-factory-'));
    try {
      assert.equal(Object.hasOwn(Engine.prototype, '__continueRun'), false);
      const foreign = new FerricSymbol('wrong native type');
      const spoofed = new FerricSymbol('spoofed');
      Object.setPrototypeOf(spoofed, Engine.prototype);
      for (const receiver of [foreign, spoofed, Object.create(Engine.prototype), {}]) {
        assert.throws(() => continueRun.call(receiver, 1), /Illegal invocation|Invalid argument/);
        assert.throws(() => Engine.prototype.close.call(receiver), /Illegal invocation|Invalid argument/);
      }
      const getter = { __ferric_symbol: true, get value() {
        assert.throws(() => continueRun.call(engine, 1), /FerricRuntimeError: reentrant/);
        return 'guarded';
      }};
      engine.assertFact('input', [getter]);
      const snapshot = engine.serialize();
      const file = path.join(temp, 'snapshot');
      fs.writeFileSync(file, snapshot);
      class Derived extends Engine {}
      class Other {}
      for (const receiver of [FerricSymbol, Other, Derived, null]) {
        const results = [
          Engine.fromSource.call(receiver, '(defrule one => (assert (result 42)))'),
          Engine.fromSnapshot.call(receiver, snapshot),
          Engine.fromSnapshotFile.call(receiver, file),
        ];
        for (const result of results) {
          assert.equal(Object.getPrototypeOf(result), Engine.prototype);
          assert.equal(typeof result.factCount, 'number');
          result.close();
        }
      }
      const continued = Engine.fromSource('(defrule once => (assert (result 42)))');
      assert.equal(continued.run(0).rulesFired, 0);
      assert.equal(continueRun.call(continued, 1).rulesFired, 1);
      assert.equal(continued.factCount, 1);
      continued.close();
    } finally { engine.close(); fs.rmSync(temp, { recursive: true, force: true }); }
  `;
  const child = spawnSync(process.execPath, ["-e", source], { encoding: "utf8", timeout: 10000 });
  assert.equal(child.error, undefined);
  assert.equal(child.signal, null, child.stderr);
  assert.equal(child.status, 0, child.stderr);
});


test("configuration numbers are validated before native narrowing", () => {
  const native = require(nativeAddon);
  const source = "(deffunction answer () 42) (defrule once => (assert (result (answer))))";
  for (const Binding of [Engine, native.Engine]) {
    for (const create of [
      (options: object) => new Binding(options),
      (options: object) => Binding.fromSource("(defrule once => (assert (result 42)))", options),
    ]) {
      for (const maxCallDepth of [-1, 1.5, 2 ** 32, Infinity, NaN]) {
        assert.throws(() => create({ maxCallDepth }), /maxCallDepth.*integer/);
      }
      for (const field of ["strategy", "encoding"]) {
        for (const value of [-1, 0.5, 2 ** 32, -(2 ** 32), Infinity, NaN, 99]) {
          assert.throws(() => create({ [field]: value }), new RegExp(field));
        }
      }
      const valid = create({ maxCallDepth: 2 ** 32 - 1 });
      valid.close();
    }
    for (const depth of [0, 1]) {
      const engine = Binding.fromSource(source, { maxCallDepth: depth });
      try {
        const result = engine.run(1);
        if (depth === 0) {
          assert.equal(result.haltReason, HaltReason.ActionError);
          assert.equal(engine.findFacts("result").length, 0);
          assert.match(engine.diagnostics.join(" "), /depth/);
        } else {
          assert.equal(engine.findFacts("result")[0].fields[0], 42);
        }
      } finally { engine.close(); }
    }
  }
});

test("snapshot selectors reject fractional and wrapped enum values before file access", () => {
  const native = require(nativeAddon);
  for (const Binding of [Engine, native.Engine]) {
    const engine = new Binding();
    const saved = engine.serialize();
    try {
      for (const format of [-1, 0.5, 2 ** 32, -(2 ** 32), Infinity, NaN, 99]) {
        assert.throws(() => engine.serialize(format), /snapshot format/);
        assert.throws(() => Binding.fromSnapshot(saved, format), /snapshot format/);
        assert.throws(() => Binding.fromSnapshotFile("/ferric/no-such-snapshot", format), /snapshot format/);
        assert.throws(() => engine.saveSnapshot("/ferric/no-such-snapshot", format), /snapshot format/);
      }
    } finally { engine.close(); }
  }
});

test("native fact handles stay exact, local and transient", () => {
  const { Engine: NativeEngine } = require(nativeAddon);
  const a = new NativeEngine();
  const b = new NativeEngine();
  try {
    const first = a.assertFact("item", 1);
    const second = b.assertFact("item", 2);
    assert.equal(typeof first, "bigint");
    assert.ok(first > 2n ** 53n);
    assert.notEqual(first, second);
    assert.throws(() => b.retract(first), /not found/);
    assert.equal(b.factCount, 1);
    assert.equal(b.facts()[0].id, second);
    assert.equal(b.facts()[0].id, second);
    const restored = NativeEngine.fromSnapshot(b.serialize());
    try {
      assert.throws(() => restored.retract(second), /not found/);
      assert.deepEqual(restored.facts()[0].fields, [2]);
      restored.retract(restored.facts()[0].id);
      assert.equal(restored.factCount, 0);
    } finally { restored.close(); }
    a.reset();
    assert.throws(() => a.retract(first), /not found/);
    b.retract(second);
    assert.equal(b.factCount, 0);
  } finally { a.close(); b.close(); }
});

test("stored void and excessive nesting reject atomically", () => {
  const engine = new Engine();
  try {
    assert.throws(() => engine.assertFact("void", null), /void/i);
    assert.throws(() => engine.assertFact("void", [1, null]), /void/i);
    let nested: any = 42;
    for (let depth = 0; depth < 32; depth++) nested = [nested];
    const id = engine.assertFact("bounded", nested);
    assert.equal(engine.factCount, 1);
    assert.throws(() => engine.assertFact("deep", [nested]), /depth|nest/i);
    const cycle: any[] = [];
    cycle.push(cycle);
    assert.throws(() => engine.assertFact("cycle", cycle), /depth|nest/i);
    assert.equal(engine.factCount, 1);
    engine.retract(id);
    assert.equal(engine.factCount, 0);
  } finally { engine.close(); }
});


test("snapshot file constructors preserve typed errors and bound sparse inputs", () => {
  const directory = mkdtempSync(join(tmpdir(), "ferric-snapshot-limit-"));
  const sparse = join(directory, "large.cbor");
  try {
    assert.throws(() => Engine.fromSnapshotFile(join(directory, "missing")), FerricIOError);
    const file = openSync(sparse, "w");
    try { ftruncateSync(file, 1024 ** 3); } finally { closeSync(file); }
    assert.throws(() => Engine.fromSnapshotFile(sparse), (error: unknown) => {
      assert.ok(error instanceof FerricSerializationError);
      assert.match(error.message, /limit|maximum|large/i);
      return true;
    });
    const corrupt = join(directory, "corrupt.cbor");
    writeFileSync(corrupt, "legacy raw invalid snapshot");
    assert.throws(() => Engine.fromSnapshotFile(corrupt), FerricSerializationError);
  } finally { rmSync(directory, { recursive: true, force: true }); }
});

test("requested recursion limits retain the effective 32-call native ceiling", () => {
  for (const [depth, expected] of [[8, HaltReason.AgendaEmpty], [40, HaltReason.ActionError]] as const) {
    // Each function calls the one that is defined before it.
    const functions = Array.from({ length: depth }, (_, index) =>
      `(deffunction hop${index} () ${index > 0 ? `(hop${index - 1})` : "42"})`).join("\n");
    const engine = Engine.fromSource(`${functions} (defrule once => (assert (answer (hop${depth - 1}))))`, { maxCallDepth: 256 });
    try {
      assert.equal(engine.run().haltReason, expected);
      if (depth === 8) assert.deepEqual(engine.findFacts("answer")[0].fields, [42]);
      else {
        assert.equal(engine.factCount, 0);
        assert.match(engine.diagnostics.join("\n"), /32/);
      }
    } finally { engine.close(); }
  }
});

test("maxPartialMatches precedes the other errors of a load", () => {
  const definitions = `
    (defrule pair (a ?) (b ?) =>)
    (deffunction boom () (assert (a 1) (a 2) (b 1)) 1)`;
  for (const source of [
    "(defrule bad => (nofn)) (assert (a 1) (a 2) (b 1))",
    "(assert (c (boom)))",
    "(defglobal ?*g* = (boom))",
  ]) {
    const engine = Engine.fromSource(definitions, { maxPartialMatches: 4 });
    try {
      assert.throws(
        () => engine.load(source),
        (error: unknown) => {
          assert.ok(error instanceof FerricResourceLimitError);
          assert.equal(error.message.includes("nofn"), source.includes("nofn"));
          return true;
        },
      );
      assert.throws(() => engine.run(), FerricResourceLimitError);
    } finally {
      engine.close();
    }
  }
});

test("maxPartialMatches stops an engine until a reset", () => {
  for (const maxPartialMatches of [0, -1, 1.5, 2 ** 32, NaN]) {
    assert.throws(() => new Engine({ maxPartialMatches }), /maxPartialMatches.*integer/);
  }
  const engine = Engine.fromSource("(defrule pair (a ?) (b ?) =>)", { maxPartialMatches: 4 });
  try {
    engine.assertFact("a", 1);
    engine.assertFact("a", 2);
    const refused = [
      () => engine.assertFact("b", 1),
      () => engine.run(),
      () => engine.step(),
      () => engine.load("(defrule other =>)"),
    ];
    for (const operation of refused) {
      assert.throws(operation, (error: unknown) => {
        assert.ok(error instanceof FerricResourceLimitError);
        assert.equal(error.code, "FERRIC_RESOURCE_LIMIT");
        assert.match(error.message, /4 partial matches/);
        return true;
      });
    }
    assert.equal(engine.factCount, 3);
    engine.reset();
    engine.assertFact("a", 1);
    engine.assertFact("b", 1);
    assert.equal(engine.run().rulesFired, 1);
  } finally {
    engine.close();
  }
});

test("maxSplitAttempts stops a hopeless match until a reset", () => {
  for (const maxSplitAttempts of [0, -1, 1.5, 2 ** 32, NaN]) {
    assert.throws(() => new Engine({ maxSplitAttempts }), /maxSplitAttempts.*integer/);
  }
  const multifields = Array.from({ length: 12 }, (_, index) => `$?c${index}`).join(" ");
  const rules = `(defrule slow (seq ${multifields} x $?c0 z) =>) (defrule quick (seq x $?) =>)`;
  const engine = Engine.fromSource(rules, { maxSplitAttempts: 1000 });
  try {
    const exceeded = (error: unknown): boolean => {
      assert.ok(error instanceof FerricResourceLimitError);
      assert.match(error.message, /1000 split attempts/);
      return true;
    };
    assert.throws(() => engine.load(`(assert (seq ${"1 ".repeat(32)} x y z))`), exceeded);
    assert.throws(() => engine.run(), exceeded);
    assert.equal(engine.factCount, 1);
    engine.reset();
    // Each call counts for itself.
    for (let value = 0; value < 500; value++) engine.assertFact("seq", new FerricSymbol("x"), value);
    assert.equal(engine.run().rulesFired, 500);
  } finally {
    engine.close();
  }
});
