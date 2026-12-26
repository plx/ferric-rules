/**
 * Sync Engine runtime smoke tests.
 */
import { test } from "node:test";
import * as assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import {
  Engine,
  FerricFactAddress,
  FerricInstanceName,
  FerricModuleNotFoundError,
  FerricRuntimeError,
  FerricSymbol,
  HaltReason,
} from "../../../helpers/ferric";

const FIXTURES = resolve(__dirname, "../../../fixtures");

function loadFixture(name: string): string {
  return readFileSync(resolve(FIXTURES, name), "utf-8");
}

// ---------------------------------------------------------------------------
// B-001: FerricSymbol works in sync Engine
// ---------------------------------------------------------------------------
test("fact id with fractional part is rejected", () => {
  const e = new Engine();
  e.reset();
  assert.throws(
    () => e.retract(1.5),
    /fact id number must be a non-negative safe integer; pass a bigint for 64-bit IDs/,
  );
  assert.throws(
    () => e.getFact(Number.NaN),
    /fact id number must be a non-negative safe integer; pass a bigint for 64-bit IDs/,
  );
  assert.throws(
    () => e.retract(-1),
    /fact id number must be a non-negative safe integer; pass a bigint for 64-bit IDs/,
  );
  e.close();
});

test("B-001 FerricSymbol input works in sync assertFact", () => {
  const e = new Engine();
  e.load("(defrule sym-test (color ?c) =>)");
  e.reset();
  const id = e.assertFact("color", new FerricSymbol("red"));
  assert.ok(typeof id === "bigint");
  e.close();
});

// ---------------------------------------------------------------------------
// B-003: CLIPS symbols returned as FerricSymbol
// ---------------------------------------------------------------------------
test("B-003 CLIPS symbols returned via sync Engine are FerricSymbol", () => {
  const e = new Engine();
  e.load("(deffacts init (color red))");
  e.reset();
  const facts = e.facts() as any[];
  const colorFact = facts.find(
    (f: any) => f.relation === "color" || f.templateName === "color"
  );
  assert.ok(colorFact, "color fact should exist");
  // The symbol 'red' should come back as FerricSymbol
  const firstField = colorFact.fields?.[0];
  assert.ok(
    firstField && typeof firstField === "object" && firstField.constructor?.name === "FerricSymbol",
    `Expected FerricSymbol, got ${typeof firstField} (${firstField?.constructor?.name})`
  );
  e.close();
});

test("instance names round-trip as FerricInstanceName, distinct from symbols", () => {
  const e = new Engine();
  e.load("(defrule typed (tag ?x&:(instance-namep ?x)) => (assert (seen ?x)))");
  e.reset();
  const name = new FerricInstanceName("widget");
  assert.strictEqual(name.value, "widget");
  assert.strictEqual(name.toString(), "[widget]");
  e.assertFact("tag", name);
  e.assertFact("tag", new FerricSymbol("widget"));
  assert.strictEqual(e.run().rulesFired, 1);
  const seen = (e.facts() as any[]).find((f: any) => f.relation === "seen");
  const field = seen.fields[0];
  assert.ok(field instanceof FerricInstanceName, `got ${field?.constructor?.name}`);
  assert.strictEqual(field.value, "widget");
  e.close();
});

// ---------------------------------------------------------------------------
// B-005: string maps to CLIPS string, not symbol
// ---------------------------------------------------------------------------
test("B-005 string maps to CLIPS string, not symbol", () => {
  const e = new Engine();
  e.load(loadFixture("symbol-string-discrimination.clp"));
  e.reset();
  // Assert with symbol red and string "red"
  e.assertTemplate("color-info", {
    "color-sym": new FerricSymbol("red"),
    "color-str": "red",
  });
  const result = e.run();
  const output = e.getOutput("t");
  assert.ok(output?.includes("symbol-match"), "Symbol rule should fire");
  assert.ok(output?.includes("string-match"), "String rule should fire");
  e.close();
});

// ---------------------------------------------------------------------------
// B-008: assertString returns all asserted fact IDs
// ---------------------------------------------------------------------------
test("B-008 assertString returns all asserted fact IDs", () => {
  const e = new Engine();
  e.reset();
  const ids = e.assertString("(a 1)(b 2)(c 3)");
  assert.strictEqual(ids.length, 3);
  for (const id of ids) {
    assert.strictEqual(typeof id, "bigint");
  }
  e.close();
});

test("assertString evaluates ordered and template fields and splices multifields", () => {
  const e = new Engine();
  try {
    e.load(`
      (deftemplate item (slot n) (multislot tags))
      (defglobal ?*g* = 5 ?*tags* = (create$ a b))
    `);
    const ids = e.assertString(`
      (p (+ 1 2) ?*g* (create$ x y) ?*tags* q)
      (item (n (+ ?*g* 1)) (tags prefix ?*tags* (create$ x y)))
      (item (tags ?*g*))
    `);
    assert.strictEqual(ids.length, 3);
    const [ordered, template, defaults] = ids.map((id) => e.getFact(id));
    const sym = (value: string) => new FerricSymbol(value);
    assert.deepStrictEqual(ordered?.fields, [3, 5, sym("x"), sym("y"), sym("a"), sym("b"), sym("q")]);
    assert.deepStrictEqual(template?.slots, {
      n: 6,
      tags: [sym("prefix"), sym("a"), sym("b"), sym("x"), sym("y")],
    });
    assert.deepStrictEqual(defaults?.slots, { n: sym("nil"), tags: [5] });
  } finally {
    e.close();
  }
});

for (const source of [
  "(bad prefix ?missing suffix)",
  "(bad prefix (missing-function) suffix)",
  "(bad prefix ?*missing* suffix)",
  "(item (n ?missing))",
  "(item (tags prefix (missing-function) suffix))",
  "(item (n (create$ 3)))",
]) {
  test(`assertString rejects erroneous fields without asserting a partial fact: ${source}`, () => {
    const e = new Engine();
    try {
      e.load("(deftemplate item (slot n) (multislot tags))");
      assert.throws(() => e.assertString(source));
      assert.deepStrictEqual(e.facts(), []);
    } finally {
      e.close();
    }
  });
}

test("assertString keeps completed facts when a later expression fails", () => {
  const e = new Engine();
  try {
    assert.throws(() => e.assertString("(before (+ 1 2)) (bad ?missing) (after)"));
    const facts = e.facts();
    assert.strictEqual(facts.length, 1);
    assert.strictEqual(facts[0].relation, "before");
    assert.deepStrictEqual(facts[0].fields, [3]);
  } finally {
    e.close();
  }
});

test("assertString asserts nothing when a later fact has a static error", () => {
  const e = new Engine();
  try {
    assert.throws(() => e.assertString("(before (+ 1 2)) (bad (missing-function)) (after)"));
    assert.deepStrictEqual(e.facts(), []);
  } finally {
    e.close();
  }
});

test("deffacts expression errors surface as runtime errors at reset", () => {
  const e = new Engine();
  try {
    e.load("(deffacts seed (before (+ 1 2)) (bad (/ 1 0)) (after))");
    assert.deepStrictEqual(e.facts(), []);
    assert.throws(() => e.reset(), FerricRuntimeError);
    const facts = e.facts();
    assert.strictEqual(facts.length, 1);
    assert.strictEqual(facts[0].relation, "before");
    assert.deepStrictEqual(facts[0].fields, [3]);
  } finally {
    e.close();
  }
});

// ---------------------------------------------------------------------------
// B-009: Fact shape
// ---------------------------------------------------------------------------
test("B-009 fact shape conforms: ordered facts have relation+fields", () => {
  const e = new Engine();
  e.reset();
  const [id] = e.assertString("(color red blue)");
  const fact = e.getFact(id) as any;
  assert.ok(fact);
  assert.strictEqual(typeof fact.id, "bigint");
  assert.ok(Array.isArray(fact.fields));
  e.close();
});

// ---------------------------------------------------------------------------
// Basic run test
// ---------------------------------------------------------------------------
test("G-003 basic engine run smoke test", () => {
  const e = new Engine();
  e.load(loadFixture("basic-rule.clp"));
  e.reset();
  const result = e.run();
  assert.strictEqual(result.rulesFired, 1);
  assert.strictEqual(result.haltReason, HaltReason.AgendaEmpty);
  const output = e.getOutput("t");
  assert.ok(output?.includes("hello from ferric"));
  e.close();
});

test("action evaluation error stops the current run", () => {
  const e = new Engine();
  e.load(`
    (defrule failing
      =>
      (/ 1 0)
      (assert (must-not-run)))
  `);
  e.reset();
  const result = e.run();
  assert.strictEqual(result.rulesFired, 1);
  assert.strictEqual(result.haltReason, HaltReason.ActionError);
  assert.strictEqual(e.diagnostics.length, 1);
  e.close();
});

test("B-012 fact addresses are opaque output values and do not block fact enumeration", () => {
  const e = new Engine();
  try {
    e.load(`
      (deftemplate item (slot value))
      (deftemplate saved (slot address) (multislot nested) (slot unset (type FACT-ADDRESS)))
      (defglobal ?*address* = FALSE)
      (deffacts seed (item (value 7)))
      (defrule capture ?f <- (item) =>
        (bind ?*address* ?f)
        (assert (link ?f) (saved (address ?f) (nested "first" ?f))))
    `);
    e.reset();
    assert.strictEqual(e.run().rulesFired, 1);
    const original = e.facts().find((fact) => fact.templateName === "item")!;
    for (const retracted of [false, true]) {
      if (retracted) e.retract(original.id);
      const facts = e.facts();
      assert.strictEqual(facts.length, retracted ? 2 : 3);
      const slots = facts.find((fact) => fact.templateName === "saved")!.slots as any;
      const address = e.getGlobal("address") as any;
      for (const value of [address, e.findFacts("link")[0].fields![0], slots.address, slots.nested[1]]) {
        assert.ok(value instanceof FerricFactAddress);
        assert.strictEqual(value.index, 1);
        assert.strictEqual(String(value), "<Fact-1>");
      }
      assert.ok(slots.unset instanceof FerricFactAddress);
      assert.strictEqual(slots.unset.index, null);
      assert.strictEqual(String(slots.unset), "<Dummy Fact>");
    }
  } finally {
    e.close();
  }
});

test("B-012 fact addresses are rejected as fact input without changing state", () => {
  const e = new Engine();
  try {
    e.load("(deftemplate holder (multislot all))");
    for (const value of [
      new FerricFactAddress(1),
      new FerricFactAddress(null),
      { __type: "FerricFactAddress", index: 1 },
      ["first", [new FerricFactAddress(1)]],
    ]) {
      assert.throws(() => e.assertFact("copy", value), /fact addresses are output only/);
      assert.throws(() => e.assertTemplate("holder", { all: value }), /fact addresses are output only/);
    }
    assert.strictEqual(e.factCount, 0);
  } finally {
    e.close();
  }
});

test("B-013 JSON.stringify writes the value classes as tagged objects", () => {
  const symbol = { __type: "FerricSymbol", value: "a \"b\"" };
  const instance = { __type: "FerricInstanceName", value: "i" };
  const address = { __type: "FerricFactAddress", index: 3 };
  const dummy = { __type: "FerricFactAddress", index: null };
  for (const [value, form] of [
    [new FerricSymbol(symbol.value), symbol],
    [new FerricInstanceName(instance.value), instance],
    [new FerricFactAddress(3), address],
    [new FerricFactAddress(null), dummy],
  ] as const) {
    assert.deepStrictEqual(value.toJSON(), form);
    assert.strictEqual(JSON.stringify(value), JSON.stringify(form));
  }
});

test("B-013 JSON of facts and multifields keeps symbols apart from strings", () => {
  const e = new Engine();
  try {
    e.load(`
      (deftemplate slots (slot one) (multislot many) (slot unset (type FACT-ADDRESS)))
      (deffacts seed (item sym "str" 1 [i]))
      (defrule store ?f <- (item $?) => (assert (link ?f) (slots (one red) (many "red" red))))
    `);
    e.reset();
    e.run();

    const sym = (value: string) => ({ __type: "FerricSymbol", value });
    const item = e.findFacts("item")[0];
    assert.strictEqual(
      JSON.stringify(item.fields),
      '[{"__type":"FerricSymbol","value":"sym"},"str",1,{"__type":"FerricInstanceName","value":"i"}]',
    );
    assert.deepStrictEqual(JSON.parse(JSON.stringify(e.findFacts("link")[0].fields)), [
      { __type: "FerricFactAddress", index: 1 },
    ]);
    const slots = e.facts().find((fact) => fact.templateName === "slots")!.slots;
    assert.deepStrictEqual(JSON.parse(JSON.stringify(slots)), {
      one: sym("red"),
      many: ["red", sym("red")],
      unset: { __type: "FerricFactAddress", index: null },
    });

    // The parsed forms are fact inputs with the same meaning.
    const parsed = JSON.parse(JSON.stringify([...item.fields!, [new FerricSymbol("nested")]]));
    const copy = e.getFact(e.assertFact("copy", ...parsed))!;
    assert.deepStrictEqual(
      JSON.parse(JSON.stringify(copy.fields)),
      [sym("sym"), "str", 1, { __type: "FerricInstanceName", value: "i" }, [sym("nested")]],
    );
    assert.ok(copy.fields![0] instanceof FerricSymbol);
    assert.ok(copy.fields![3] instanceof FerricInstanceName);
  } finally {
    e.close();
  }
});

test("B-014 relation names say which module", () => {
  const e = Engine.fromSource(`
    (defmodule A) (deffacts A::seed (item 0))
    (defmodule B) (deffacts B::seed (item 0))
  `);
  try {
    assert.throws(() => e.assertFact("item", 7), (error: unknown) => {
      assert.ok(error instanceof FerricRuntimeError);
      assert.match(error.message, /use a qualified name such as `A::item`/);
      return true;
    });
    assert.throws(() => e.assertFact("NONE::item", 7), FerricModuleNotFoundError);
    const id = e.assertFact("A::item", 7);
    assert.strictEqual(e.getFact(id)!.relation, "item");
    assert.strictEqual(e.findFacts("item").length, 3);
    assert.strictEqual(e.findFacts("A::item").length, 2);
    assert.strictEqual(e.findFacts("B::item").length, 1);
    assert.deepStrictEqual(e.findFacts("NONE::item"), []);
  } finally {
    e.close();
  }
});
