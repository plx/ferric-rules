# Review instructions: `crates/ferric-rules-napi`

These checks add to the root `REVIEW.md` for changes under this directory. The
TypeScript side of the binding has its own file in `packages/ferric/`. Where the
code and `docs/typescript-binding-normative-contract.md` disagree, the contract
wins.

## Treat as Important

- **Reentrancy.** Every `#[napi]` `Engine` instance method takes `&self` and
  holds one engine reservation (`self.state()` / `engine()` in `src/engine.rs`)
  for the whole call, including the staging of JS values. `js_to_owned` can run
  user getters that call back into the same engine. Flag `&mut self` receivers,
  dropping and re-taking the reservation mid-call, and runtime references that
  escape the reservation.
- **Engine construction.** Anything that returns an `Engine` goes through the
  crate's `into_js` / `into_instance` path, not napi-rs's `this`-based factory.
  Otherwise a foreign native class can end up wrapping an `Engine` pointer.
- **`__continueRun` stays private.** `src/lib.rs` moves it off
  `Engine.prototype` during module init. `skip_typescript` alone left it
  callable. Flag any change that makes it reachable from the prototype or the
  package barrel.
- **Numeric input.** User numbers arrive as `f64` / `JsUnknown` and are
  range-checked with the crate's helpers (`checked_u32`, `checked_run_limit`,
  `fact_id_from_js`). napi's direct `u32` / `i64` extraction silently truncates
  or wraps. BigInt conversion must check `lossless`. An integral `number`
  outside ±(2^53−1) is rejected, never stored as a float.
- **Numeric output.**
  - Counts go through `checked_count`, never `as u32`.
  - CLIPS integers become `number` inside the safe-integer range and `bigint`
    outside it.
  - Fact IDs are always `bigint`.
- **Address values.** Outgoing `Value::FactAddress` becomes a
  `FerricFactAddress`, and `Value::ExternalAddress` raises an error. Neither may
  become `null`, a number or a fact ID. Incoming fact addresses are rejected.
- **Input shape.**
  - `null` and `undefined` are rejected at any depth.
  - Nesting stays capped at `HOST_VALUE_MAX_DEPTH`, and the total value count at
    `HOST_VALUE_MAX_ITEMS`.
  - The symbol marker is accepted only as an own boolean `true` beside a string
    `value`.
- **Error classes.** `engine_error_class` and `load_error_class` are exhaustive
  matches, and a new runtime error variant needs a deliberate class (contract
  §6.1), not a `_ =>` fallback. Every prefix must also exist in `ERROR_REGISTRY`
  (`packages/ferric/src/types.ts`) and `FERRIC_ERROR_CODES`
  (`packages/ferric/src/wire.ts`); otherwise the sync `Engine` throws a plain
  `Error` and the worker path a generic `FerricError`. Keep the
  parse-before-compile precedence in `load_errors_to_napi`.
- **Enum discriminants are ABI.** Strategy, Encoding, Format, HaltReason and
  FactType values are duplicated in `packages/ferric/src/types.ts` and as
  numeric literals in `worker.ts` / `pool-worker.ts` (HaltReason only).
  Renumbering is a break. Removed snapshot formats stay rejected, and their
  numbers are never reused (see `src/config.rs`).

## Always check

- **New or changed `#[napi]` methods** update all of the following in the same
  PR:
  - `NativeEngine` in `packages/ferric/src/native.ts`, which the public `Engine`
    type derives from;
  - the worker dispatch, plus `pool-worker.ts` and `EngineProxy` if the method
    is exposed there;
  - `EngineHandle`;
  - `docs/typescript-binding-api.md`;
  - the committed napi-generated `index.d.ts`, regenerated with `npm run build`.
    CI does not diff that file, so check it by hand. Bazel builds the addon
    without the napi CLI; `package-lock.json` is here only for this step.
- **Methods that accept a `ClipsValue`** need marshalling in
  `packages/ferric/native/index.js` (`marshalValue`). napi class instances lose
  their native pointer inside `Vec<JsUnknown>`.
- **Serde-only methods** belong in the `#[cfg(feature = "serde")]` impl block,
  not behind per-method `cfg`. CI never builds this crate with
  `--no-default-features`, so a misplaced gate goes unnoticed.
- **Host-visible semantic changes** usually need the same change in the Python,
  C/FFI, Go and Swift bindings, plus a case in `tests/bindings-conformance/`.
  Its README requires a case for every public semantic.

## Evidence required

- A precision or truncation finding must name the exact value (for example 2^53,
  or `u32::MAX + 1`) and the conversion that loses it.
