# Review instructions: `crates/ferric-rules-runtime`

These checks add to the root `REVIEW.md` for changes under this directory,
including `tests/` and `benches/`. The runtime's contracts are spread across
`docs/compatibility.md`, `docs/snapshots.md`, `docs/host-api.md` and
`docs/migration.md`. A behaviour change that contradicts one of them, without
updating it, is a finding.

## Treat as Important

- **Snapshot encoding changed without a schema bump.** A type reachable from
  `EngineSnapshotRef` / `EngineSnapshotOwned` (`src/serialization.rs`) changes
  how it encodes, or what stored state means, without bumping `SCHEMA_VERSION`.
  - Reachability is wider than it looks. It includes `EvalError` and
    `ActionError` (through stored action diagnostics), `EngineConfig`,
    `OutputRouter`, `ModuleRegistry`, template, rule and function metadata, core
    Rete types, and parser AST types stored in function bodies.
  - Modifying an existing `tests/fixtures/snapshots/schema-N.cbor` is also
    Important. Those fixtures are immutable by design: replacing one would hide
    an incompatible layout change.
- **Restored state lost, unchecked or executed.**
  - A new `Engine` field that `into_engine` sets to a default must be genuinely
    transient (host-session state or an active-evaluation scope). Otherwise
    restore silently changes behaviour.
  - Snapshots are untrusted input, and the checksum is not authentication. Each
    new persisted field or invariant needs a check in
    `src/serialization/validation.rs`.
  - Restore never evaluates stored code: no salience, default, predicate or
    query-restriction expressions run.
- **Panics or unbounded work on user input.**
  - Flag `unwrap`, `expect`, indexing, slicing (byte slicing of UTF-8
    included) and unchecked arithmetic on anything derived from rule source,
    builtin arguments, input lines, host values or snapshot bytes.
  - Recursion over user-shaped data must stay within the documented limits:
    `MAX_EXPRESSION_DEPTH`, the call-depth cap in `config.rs` and
    `HOST_VALUE_MAX_DEPTH`. Otherwise it uses an explicit work stack, as
    `serialization.rs` and `host.rs` do.
  - A new evaluation root (load-time salience, defaults, initializers,
    `eval` / `build`) starts from `eval_depth_floor`.
  - Every path that ingests source text goes through `check_source_size` /
    `read_source_file` in `source_limits.rs`.
- **INTEGER arithmetic.** CLIPS INTEGER operations use explicit `wrapping_`,
  `checked_` or `saturating_` methods. Plain `+ - * neg abs` panics in debug
  builds and wraps silently in release. The documented semantics are in
  `docs/compatibility.md` "Math Functions": wrapping, saturating float→int,
  NaN→0, and operands evaluated only up to the first error. Also flag
  truncating `as` casts of user `i64` values.
- **Output order and float spelling.**
  - Evaluator output is queued as printout events. A direct `router.write`
    must flush that queue first (`write_output`, `flush_expression_output`).
  - Every evaluation boundary drains the queue: loader initializers, nested
    body items, `clear` and `reset`.
  - FLOATs in CLIPS-visible text go through `formatting::append_clips_float` or
    `value_print`, which produce `%.15g` plus `.0`, and `nan.0`. Never use Rust
    `{}` or `{:?}`.
- **Rete event draining.** After any fact mutation, `drain_network_events()`
  runs before a later action reads state. Draining only once after a whole RHS
  evaluates later test CEs against stale state. Per-candidate predicate error
  state resets for each candidate.
- **In-use holds and scope unwinding.**
  - Holds and scopes are opened through the closure helpers
    (`with_active_facts`, `with_active_expressions`, `with_active_callable`,
    `with_local_scope`). A manual push followed by `?`, `return` or `break`
    leaks the hold.
  - Code that removes or replaces constructs (`clear`, `build`, redefinition,
    `undef*`) must respect those holds and report the CLIPS error
    (CONSTRCT1, CSTRCPSR4).
- **Same fact, every entry point.** One fact form must produce identical facts
  from:
  - top-level `assert` and RHS `assert`;
  - `deffacts`;
  - `assert-string` and `load-facts`;
  - the host API.
- **Module and binding time.**
  - Name lookups resolve in the module CLIPS uses at that point: the
    assertion's source module, or the current module after a root `reset` or
    `clear`.
  - A decision made at load time is not re-resolved at fire time against
    registries that may have changed since.
- **Native fast paths.** A native fast path that replaces an expression must
  give the same result as evaluating it. That includes mixed INTEGER/FLOAT,
  SYMBOL vs STRING, `i64` limits and exact ordered arity.
- **Failure class and stage.** A builtin fails the way CLIPS 6.30 does, at the
  same stage.
  - Load-time rejection uses the restriction strings in
    `builtin_validation.rs`, which mirror CLIPS `get-function-restrictions`.
    Load checks stricter than CLIPS reject valid programs.
  - A halting RHS error yields `HaltReason::ActionError` and skips the rest of
    the RHS.
  - A recoverable condition returns FALSE and continues.
- **Host values and handles** (`src/host.rs`, `docs/host-api.md`).
  - Host-facing APIs validate through `HostValue`.
  - They reject raw core symbols, `FactAddress`, `Void` and over-limit values.
  - A foreign or stale `FactHandle` returns `ForeignHandle` / `FactNotFound`
    and never selects some other fact.
- **Focus and the run loop.**
  - `run` and `step` fire only activations from the module on top of the focus
    stack.
  - `push_focus` of the module already on top is a no-op.
  - A chunked `continue_run` must give the same result as one equivalent run
    (`docs/compatibility.md` "Logical Run Continuation").
  - An action error does not set the halt flag.

## Always check

- **Builtin added or changed.** Update in the same PR:
  - `is_builtin_callable` and `dispatch_builtin` in the evaluator, plus the
    introspection and environment `is_builtin` lists;
  - the restriction table in `builtin_validation.rs`;
  - the `docs/compatibility.md` §16.10 entry;
  - a corpus case with a CLIPS golden.

  A function recognized but not dispatchable is a common miss.
- **Snapshot schema bump checklist.**
  - A new `schema-N.clp` / `schema-N.cbor` pair with a resume test.
  - A test that schema N−1 is rejected.
  - The fixture README.
  - `docs/snapshots.md`: the current-schema sentence, the envelope table row
    and the rejection paragraph.
  - `docs/migration.md`: the schema section and its list of rejected schemas.
    That list has been missed before.
- **Public API changes.** A new variant on `EngineError`, `EvalError`,
  `ActionError`, `LoadError`, `HaltReason`, `SerializationError` or `Value`, or
  any new public field or signature, needs a `docs/migration.md` entry. The
  compiler checks the FFI, Python and Node mappings. It does not check
  `bindings/go`, `bindings/swift` or `packages/ferric/src/types.ts`, so check
  those by hand.
- **New `Value` variant.** Also update the `value_print` contexts, host
  provenance checks, `builtin_validation::literal_matches` and snapshot
  validation.
- **Numeric and formatting kernels.** The Kani harnesses under
  `src/{evaluator,formatting,value_print,field_scanner}/kani_proofs.rs` call
  these kernels by name, so the root file's formal-verification rules apply.
- **Limit constants.** A change to any of these updates `docs/snapshots.md`
  "Envelope and limits" and `docs/compatibility.md` "Source and compiled network
  limits", and keeps `serialization/acceptance_tests.rs` passing:
  - source bytes, expression depth and the call cap;
  - `HOST_VALUE_MAX_*`;
  - snapshot byte, step and depth limits;
  - format width and precision limits;
  - derived-default bounds.
- **Tracing macro arguments.** Arguments to `ferric_span!` / `ferric_event!`
  are side-effect free, because the macros compile to nothing without the
  `tracing` feature.

## Evidence required

- A snapshot finding names the serialized type and its path from
  `EngineSnapshotRef`. A "missing validation" finding describes a checksum-valid
  payload that decodes and then breaks an invariant.
- An output-order finding shows the sequence of queued and direct writes that
  produces the wrong order.
- A thread-safety finding needs a real path that mutates shared state. `Send +
  Sync` is asserted at compile time (`tests/thread_transfer.rs`).
