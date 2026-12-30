# @ferric-rules/node

Ferric's Node 22+ bindings provide a direct synchronous `Engine`, an asynchronous
`EngineHandle` using one worker, and an `EnginePool` for parallel evaluation.
The package supports CommonJS require and ESM named/dynamic import. The
[API reference](https://github.com/plx/ferric-rules/blob/main/docs/typescript-binding-api.md)
describes the full API; the
[normative contract](https://github.com/plx/ferric-rules/blob/main/docs/typescript-binding-normative-contract.md)
governs where they differ.

```typescript
import { EngineHandle, FerricSymbol } from "@ferric-rules/node";

const engine = await EngineHandle.create({
  source: "(defrule choose (candidate ?name) => (assert (selected ?name)))",
});
await engine.assertFact("candidate", new FerricSymbol("welcome"));
const result = await engine.run({ limit: 100 });
const facts = await engine.facts();
const snapshot = await engine.serialize(); // recommended CBOR
await engine.close();
const restored = await EngineHandle.create({ snapshot: { data: snapshot } });
await restored.close();
```

Use the worker API for potentially long load/run/snapshot work: direct `Engine`
methods block the calling event loop. Worker run cancellation is cooperative
between bounded batches and preserves the existing partial-result contract.
Handle close terminates its worker and rejects pending work; pool close drains
admitted work before terminating workers. Concurrent close calls share one
completion barrier, including cleanup failures.

Plain strings are CLIPS strings; `FerricSymbol` or canonical wire symbols are
CLIPS symbols, and `new FerricInstanceName("widget")` is the instance name `[widget]`. Arrays are multifields; integers beyond the JavaScript safe
integer range must use signed 64-bit `bigint`. Unsafe integral numbers are
rejected, including values formerly guessed as floats. Run limits and counts
are safe-integer numbers. Raw fact IDs are opaque bigint handles belonging
to their engine; persist application keys and query fresh IDs after restore.
Stored null/void values, including nested ones, are rejected. Use a `FerricSymbol("nil")` for the CLIPS symbol. Multifields allow at most 32 nested levels and one million values per assertion. External addresses are rejected instead of silently becoming null. A fact address that a rule stored (`?f <- (...)`, or the `<Dummy Fact>` slot default) is returned as an opaque `FerricFactAddress` whose `index` is the printed `<Fact-N>` number or null. It is output only: asserting one is rejected, and the index is not a fact ID. Use fact IDs and application keys to look up facts.

In a program with several modules, `assertFact("A::item")` names the relation `item` of
module `A`; a plain name depends on the current module (see
[host-api.md](https://github.com/plx/ferric-rules/blob/main/docs/host-api.md)).
`findFacts("item")` reads the relations of that name in all modules,
`findFacts("A::item")` that of `A`.

`JSON.stringify` writes the value classes as tagged objects, so symbols stay
distinct from strings: `{"__type":"FerricSymbol","value":"red"}`,
`{"__type":"FerricInstanceName","value":"widget"}` and
`{"__type":"FerricFactAddress","index":1}`. After `JSON.parse`, `assertFact` and
`assertTemplate` accept the first two in place of the class instances.
`JSON.stringify` rejects `bigint`, so convert `fact.id` with `toString()`, or
serialize `fact.fields` and `fact.slots`.

Configuration and format selectors reject fractional/out-of-range numbers.
`maxCallDepth` accepts integers from zero through 4294967295; zero disallows
user-function calls. The requested default is 64, while evaluation applies an
effective ceiling of 32 user calls even when a higher limit is requested.
`maxPartialMatches` limits the partial matches (tokens, activations, and what
`not`, `exists` and multifield patterns list) an engine holds at a time, from 1
through 4294967295; without it there is no limit. An operation that exceeds the limit
throws `FerricResourceLimitError`, and so does every later one that matches or
runs until `reset()` succeeds or `clear()` is called. Set a limit when others
write the rules or the facts. It does not count the facts themselves, or bound the
time that matching takes.
`maxSplitAttempts` limits the lengths that one operation tries for the multifields
of patterns, which can take very long without a single match. It has the same range,
default and consequences. An operation is one call of a method, such as an
assertion, a load or a reset; in a run, it is the firing of one rule.

Static factories always return `Engine`, including calls through subclasses.

Pre-1.0 migration: the runtime minimum is now Node 22; implicit snapshots now use
CBOR. `Format.Json` remains available for debugging and inspection; the
experimental `Bincode`, `MessagePack` and `Postcard` formats were removed.
Snapshots obey the native version policy. Incompatible legacy raw snapshots are rejected rather
than erased or silently migrated. Syntax/interpretation failures use
`FerricParseError`, unsupported/invalid constructs use `FerricCompileError`,
file failures use `FerricIOError`, and action/runtime failures preserve their
runtime diagnostics. Native error conversion retains the original cause.

In a repository checkout, `bazel test //packages/ferric/...` builds the native
addon and this package and runs every test. One of them,
`//packages/ferric:package_artifact_test`, creates real tarballs and verifies
them in an offline temporary consumer, including CJS/ESM/type resolution and the
shared launch-selection plus snapshot/resume example. Local artifacts are
sufficient; this project does not require public npm publication for embedding
validation.
