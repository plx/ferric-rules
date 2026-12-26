/**
 * Worker value/wire conversion tests (B-002, B-004).
 *
 * Verifies that FerricSymbol and FerricInstanceName values survive worker
 * boundaries in both directions.
 */
import { test } from "node:test";
import * as assert from "node:assert/strict";

import {
  EngineHandle,
  FerricFactAddress,
  FerricInstanceName,
  FerricModuleNotFoundError,
  FerricRuntimeError,
  FerricSymbol,
  HaltReason,
} from "../../../helpers/ferric";

const SYMBOL_RULE = `
(defrule detect-sym
  (color ?c)
  =>
  (printout t "color=" ?c crlf))
`;

const TEMPLATE_RULE = `
(deftemplate person
  (slot name)
  (slot age)
  (slot active))

(defrule greet
  (person (name ?n) (active TRUE))
  =>
  (printout t "hi " ?n crlf))
`;

// ---------------------------------------------------------------------------
// B-002: FerricSymbol input works across worker boundary
// ---------------------------------------------------------------------------
test("B-002 FerricSymbol in ordered fact fields via EngineHandle", async () => {
  const handle = await EngineHandle.create({ source: SYMBOL_RULE });
  try {
    await handle.reset();
    const id = await handle.assertFact("color", new FerricSymbol("red"));
    assert.strictEqual(typeof id, "bigint");
    const result = await handle.run();
    assert.strictEqual(result.rulesFired, 1);
  } finally {
    await handle.close();
  }
});

test("B-002 FerricSymbol in template slots via EngineHandle", async () => {
  const handle = await EngineHandle.create({ source: TEMPLATE_RULE });
  try {
    await handle.reset();
    const id = await handle.assertTemplate("person", {
      name: new FerricSymbol("Alice"),
      age: 30,
      active: new FerricSymbol("TRUE"),
    });
    assert.strictEqual(typeof id, "bigint");
    const result = await handle.run();
    assert.strictEqual(result.rulesFired, 1);
  } finally {
    await handle.close();
  }
});

test("B-002 FerricSymbol in nested arrays/multifields via EngineHandle", async () => {
  const handle = await EngineHandle.create({
    source: "(defrule x (data $?d) =>)",
  });
  try {
    await handle.reset();
    const id = await handle.assertFact(
      "data",
      new FerricSymbol("a"),
      new FerricSymbol("b"),
      new FerricSymbol("c"),
    );
    assert.strictEqual(typeof id, "bigint");
  } finally {
    await handle.close();
  }
});

// ---------------------------------------------------------------------------
// B-004: CLIPS symbols returned via worker are reconstructed as FerricSymbol
// ---------------------------------------------------------------------------
test("B-004 symbol outputs from EngineHandle.facts are FerricSymbol instances", async () => {
  const handle = await EngineHandle.create({
    source: "(deffacts init (color red))",
  });
  try {
    await handle.reset();
    const facts = await handle.facts();
    const colorFact = facts.find(
      (f: any) => f.relation === "color"
    );
    assert.ok(colorFact, "color fact should exist");
    const firstField = (colorFact as any).fields?.[0];
    assert.ok(
      firstField instanceof FerricSymbol,
      `Expected FerricSymbol instance, got ${firstField?.constructor?.name}`
    );
    assert.strictEqual(firstField.value, "red");
  } finally {
    await handle.close();
  }
});

test("B-004 symbol outputs from EngineHandle.getFact are FerricSymbol instances", async () => {
  const handle = await EngineHandle.create();
  try {
    await handle.reset();
    const [factId] = await handle.assertString("(color blue)");
    const fact = await handle.getFact(factId) as any;
    assert.ok(fact);
    // 'blue' should come back as FerricSymbol
    const blueField = fact.fields?.find(
      (f: any) => f instanceof FerricSymbol && f.value === "blue"
    );
    assert.ok(blueField, "blue should be a FerricSymbol instance");
  } finally {
    await handle.close();
  }
});

test("B-004 symbol outputs from EngineHandle.getGlobal are FerricSymbol instances", async () => {
  const handle = await EngineHandle.create({
    source: "(defglobal ?*status* = running)",
  });
  try {
    await handle.reset();
    const val = await handle.getGlobal("status");
    assert.ok(
      val instanceof FerricSymbol,
      `Expected FerricSymbol, got ${typeof val} (${(val as any)?.constructor?.name})`
    );
    assert.strictEqual((val as any).value, "running");
  } finally {
    await handle.close();
  }
});

test("B-002/B-004 FerricInstanceName round-trips through EngineHandle", async () => {
  const handle = await EngineHandle.create({
    source: "(defrule typed (tag ?x&:(instance-namep ?x)) => (assert (seen ?x)))",
  });
  try {
    await handle.reset();
    await handle.assertFact("tag", new FerricInstanceName("widget"));
    await handle.assertFact("tag", new FerricSymbol("widget"));
    const result = await handle.run();
    assert.strictEqual(result.rulesFired, 1);
    const facts = await handle.facts();
    const seen = facts.find((f: any) => f.relation === "seen") as any;
    assert.ok(seen, "seen fact should exist");
    const field = seen.fields[0];
    assert.ok(
      field instanceof FerricInstanceName,
      `Expected FerricInstanceName instance, got ${field?.constructor?.name}`
    );
    assert.strictEqual(field.value, "widget");
  } finally {
    await handle.close();
  }
});

test("B-012 fact addresses reach EngineHandle callers and are rejected as input", async () => {
  const handle = await EngineHandle.create({
    source: `
      (deftemplate holder (slot unset (type FACT-ADDRESS)) (multislot all))
      (defglobal ?*address* = FALSE)
      (deffacts seed (item))
      (defrule capture ?f <- (item) =>
        (bind ?*address* ?f)
        (assert (holder (all x ?f))))`,
  });
  try {
    await handle.run();
    const address = (await handle.getGlobal("address")) as any;
    assert.ok(address instanceof FerricFactAddress);
    assert.strictEqual(address.index, 1);
    const facts = await handle.facts();
    assert.strictEqual(facts.length, 2);
    const slots = facts.find((fact: any) => fact.templateName === "holder")!.slots as any;
    assert.ok(slots.unset instanceof FerricFactAddress);
    assert.strictEqual(slots.unset.index, null);
    assert.ok(slots.all[1] instanceof FerricFactAddress);
    for (const value of [address, slots.unset, slots.all]) {
      await assert.rejects(handle.assertFact("copy", value), /fact addresses are output only/);
    }
    assert.strictEqual(await handle.getFactCount(), 2);
  } finally {
    await handle.close();
  }
});

test("B-013 EngineHandle results stringify as tagged objects and assert again", async () => {
  const handle = await EngineHandle.create({
    source: `(deffacts seed (item red "red" [widget] 1))`,
  });
  try {
    const text = JSON.stringify((await handle.findFacts("item"))[0].fields);
    assert.strictEqual(
      text,
      '[{"__type":"FerricSymbol","value":"red"},"red",{"__type":"FerricInstanceName","value":"widget"},1]',
    );
    const id = await handle.assertFact("copy", ...JSON.parse(text));
    assert.strictEqual(JSON.stringify((await handle.getFact(id))!.fields), text);
  } finally {
    await handle.close();
  }
});

test("B-014 EngineHandle relation names say which module", async () => {
  const handle = await EngineHandle.create({
    source: `
      (defmodule A) (deffacts A::seed (item 0))
      (defmodule B) (deffacts B::seed (item 0))
    `,
  });
  try {
    await assert.rejects(handle.assertFact("item", 7), (error: unknown) => {
      assert.ok(error instanceof FerricRuntimeError);
      assert.match(error.message, /use a qualified name such as `A::item`/);
      return true;
    });
    await assert.rejects(handle.assertFact("NONE::item", 7), FerricModuleNotFoundError);
    const id = await handle.assertFact("A::item", 7);
    assert.strictEqual((await handle.getFact(id))!.relation, "item");
    assert.strictEqual((await handle.findFacts("item")).length, 3);
    assert.strictEqual((await handle.findFacts("A::item")).length, 2);
    assert.strictEqual((await handle.findFacts("B::item")).length, 1);
    assert.deepStrictEqual(await handle.findFacts("NONE::item"), []);
  } finally {
    await handle.close();
  }
});
