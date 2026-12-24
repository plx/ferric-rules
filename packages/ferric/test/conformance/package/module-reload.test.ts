/**
 * Evaluating the package again while the native addon stays loaded, as a host
 * with hot reload does.
 */
import { test } from "node:test";
import * as assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

type Ferric = typeof import("../../../dist/index");

const requireFromHere = createRequire(__filename);
const packageRoot = resolve(__dirname, "../../..");
const entry = resolve(packageRoot, "dist/index.js");

/** Evaluate every JavaScript file of the package again, then restore the cache. */
function evaluateAgain(): Ferric {
  const cache = requireFromHere.cache;
  const evaluated = Object.keys(cache).filter(
    (key) =>
      key.endsWith(".js") &&
      (key.startsWith(resolve(packageRoot, "dist")) ||
        key.startsWith(resolve(packageRoot, "native"))),
  );
  const saved = evaluated.map((key) => [key, cache[key]] as const);
  for (const key of evaluated) delete cache[key];
  try {
    return requireFromHere(entry) as Ferric;
  } finally {
    for (const [key, module] of saved) cache[key] = module;
  }
}

function assertStoresFacts(ferric: Ferric, label: string): void {
  const engine = new ferric.Engine();
  try {
    engine.load("(deftemplate item (slot color) (multislot sizes))");
    const red = new ferric.FerricSymbol("red");

    const ordered = engine.getFact(engine.assertFact("pair", 1, red, [2, red]))!;
    assert.deepStrictEqual(
      ordered.fields!.map((field) => JSON.stringify(field)),
      ["1", JSON.stringify(red), JSON.stringify([2, red])],
      label,
    );
    assert.ok(ordered.fields![1] instanceof ferric.FerricSymbol, label);

    const item = engine.getFact(engine.assertTemplate("item", { color: red, sizes: [1, red] }))!;
    assert.strictEqual(
      JSON.stringify(item.slots),
      JSON.stringify({ color: red, sizes: [1, red] }),
      label,
    );
  } finally {
    engine.close();
  }
}

test("G-002 evaluating the package again keeps assertFact and assertTemplate correct", () => {
  const first = requireFromHere(entry) as Ferric;
  assertStoresFacts(first, "first copy before the reload");
  const second = evaluateAgain();
  assert.notStrictEqual(second.Engine, first.Engine, "the package was not evaluated again");
  const third = evaluateAgain();
  for (const [label, ferric] of Object.entries({ first, second, third })) {
    assertStoresFacts(ferric, `${label} copy after the reloads`);
  }
});
