/**
 * Pool value/wire conversion tests (B-002, B-004 via EnginePool).
 */
import { test } from "node:test";
import * as assert from "node:assert/strict";

import {
  EnginePool,
  FerricFactAddress,
  FerricModuleNotFoundError,
  FerricRuntimeError,
  FerricSymbol,
  HaltReason,
} from "../../../helpers/ferric";

const SYMBOL_RULE = `
(defrule detect-sym
  (color ?c)
  =>
  (printout t "found=" ?c crlf))

(deftemplate info
  (slot key)
  (slot val))

(defrule detect-template
  (info (key ?k))
  =>
  (printout t "key=" ?k crlf))
`;

// ---------------------------------------------------------------------------
// B-002: FerricSymbol input via EnginePool.evaluate
// ---------------------------------------------------------------------------
test("B-002 FerricSymbol in ordered facts via EnginePool.evaluate", async () => {
  const pool = await EnginePool.create(
    [{ name: "test", source: SYMBOL_RULE }],
    { threads: 1 },
  );
  try {
    const result = await pool.evaluate("test", {
      facts: [
        { kind: "ordered", relation: "color", fields: [new FerricSymbol("green")] },
      ],
    });
    assert.ok(result.output.stdout?.includes("found=green"));
  } finally {
    await pool.close();
  }
});

test("B-002 FerricSymbol in template slots via EnginePool.evaluate", async () => {
  const pool = await EnginePool.create(
    [{ name: "test", source: SYMBOL_RULE }],
    { threads: 1 },
  );
  try {
    const result = await pool.evaluate("test", {
      facts: [
        {
          kind: "template",
          templateName: "info",
          slots: { key: new FerricSymbol("status"), val: new FerricSymbol("active") },
        },
      ],
    });
    assert.ok(result.output.stdout?.includes("key=status"));
  } finally {
    await pool.close();
  }
});

// ---------------------------------------------------------------------------
// B-004: Symbol values in EnginePool results are FerricSymbol instances
// ---------------------------------------------------------------------------
test("B-004 symbol outputs from EnginePool.evaluate facts are FerricSymbol", async () => {
  const pool = await EnginePool.create(
    [{ name: "test", source: "(deffacts init (color red))" }],
    { threads: 1 },
  );
  try {
    const result = await pool.evaluate("test", {});
    const colorFact = result.facts.find(
      (f: any) => f.relation === "color"
    );
    assert.ok(colorFact, "color fact should exist");
    const field = (colorFact as any).fields?.[0];
    assert.ok(
      field instanceof FerricSymbol,
      `Expected FerricSymbol, got ${field?.constructor?.name}`
    );
    assert.strictEqual(field.value, "red");
  } finally {
    await pool.close();
  }
});

test("B-004 symbol outputs from EnginePool.do proxy are FerricSymbol", async () => {
  const pool = await EnginePool.create(
    [{ name: "test", source: "(deffacts init (color blue))" }],
    { threads: 1 },
  );
  try {
    const facts = await pool.do("test", async (proxy) => {
      await proxy.reset();
      return proxy.facts();
    });
    const colorFact = facts.find(
      (f: any) => f.relation === "color"
    );
    assert.ok(colorFact, "color fact should exist");
    const field = (colorFact as any).fields?.[0];
    assert.ok(
      field instanceof FerricSymbol,
      `Expected FerricSymbol, got ${field?.constructor?.name}`
    );
    assert.strictEqual(field.value, "blue");
  } finally {
    await pool.close();
  }
});

test("B-012 fact addresses in EnginePool results are FerricFactAddress values", async () => {
  const pool = await EnginePool.create(
    [{
      name: "test",
      source: "(deffacts seed (item)) (defrule link ?f <- (item) => (assert (link ?f)))",
    }],
    { threads: 1 },
  );
  try {
    const { facts } = await pool.evaluate("test", {});
    const address = (facts.find((f: any) => f.relation === "link") as any).fields[0];
    assert.ok(address instanceof FerricFactAddress);
    assert.strictEqual(String(address), "<Fact-1>");
    await assert.rejects(
      pool.evaluate("test", { facts: [{ kind: "ordered", relation: "copy", fields: [address] }] }),
      /fact addresses are output only/,
    );
  } finally {
    await pool.close();
  }
});

test("B-014 EnginePool.evaluate relation names say which module", async () => {
  const pool = await EnginePool.create(
    [{
      name: "test",
      source: `
        (defrule MAIN::start => (focus A B))
        (defmodule A) (defrule A::r (item ?x) => (printout t "A " ?x crlf))
        (defmodule B) (defrule B::r (item ?x) => (printout t "B " ?x crlf))
      `,
    }],
    { threads: 1 },
  );
  const evaluate = (...relations: string[]) =>
    pool.evaluate("test", {
      facts: relations.map((relation) => ({ kind: "ordered", relation, fields: [7] })),
    });
  try {
    await assert.rejects(evaluate("item"), FerricRuntimeError);
    await assert.rejects(evaluate("NONE::item"), FerricModuleNotFoundError);
    const { facts, output } = await evaluate("A::item", "MAIN::item");
    assert.deepStrictEqual(facts.map((fact) => fact.relation), ["item", "item"]);
    assert.strictEqual(output["stdout"], "A 7\n");
  } finally {
    await pool.close();
  }
});
