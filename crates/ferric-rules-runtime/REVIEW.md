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
  - Modifying `tests/fixtures/snapshots/legacy-raw.cbor`, or a `.cbor` file of a
    superseded schema, is also Important. Those bytes are frozen: replacing
    one would hide an incompatible layout change. Only the current-schema
    fixtures may be regenerated, with their ignored regeneration test, after an
    intentional change to their unreleased layout (see the fixture README).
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
  - Flag `unwrap`, `expect`, indexing, slicing (byte slicing of UTF-8 included)
    and unchecked arithmetic on anything derived from rule source, builtin
    arguments, input lines, host values or snapshot bytes.
  - Recursion over user-shaped data must stay within the documented limits:
    `MAX_EXPRESSION_DEPTH`, the call-depth cap in `config.rs` and
    `HOST_VALUE_MAX_DEPTH`. Otherwise it uses an explicit work stack, as
    `serialization.rs` and `host.rs` do.
  - A new evaluation root (load-time salience, defaults, initializers, `eval` /
    `build`) starts from `eval_depth_floor`.
  - Every path that ingests source text goes through `check_source_size` /
    `read_source_file` in `source_limits.rs`.
- **INTEGER arithmetic.** CLIPS INTEGER operations use explicit `wrapping_`,
  `checked_` or `saturating_` methods. Plain `+ - * neg abs` panics in debug
  builds and wraps silently in release. The documented semantics are in
  `docs/compatibility.md` "Math Functions": wrapping, saturating float→int,
  NaN→0, and operands evaluated only up to the first error. Also flag truncating
  `as` casts of user `i64` values.
- **Output order and float spelling.**
  - Evaluator output is queued as printout events. A direct `router.write` must
    flush that queue first (`write_output`, `flush_expression_output`).
  - Every evaluation boundary drains the queue: loader initializers, nested body
    items, `clear` and `reset`.
  - FLOATs in CLIPS-visible text go through `formatting::append_clips_float` or
    `value_print`, which produce `%.15g` plus `.0`, and `nan.0`. Never use Rust
    `{}` or `{:?}`.
- **Changes to matching state go through `Engine::drive`** (`src/matching.rs`),
  so test CEs and auto-focus pushes happen inside the change, as in CLIPS. The
  engine must already be in the state a condition may observe: an asserted fact
  is in the fact base, a retracted one is not, a new rule's metadata is
  registered, and reset has reinitialized globals and focus. A condition never
  starts another drive. An error in a condition is recorded with its rules and
  sets `halted_by_condition` until the host call or the top-level command is
  over; it is never the `Err` of a host call. An action that goes on after an
  error of its own, as `retract` does, sets it too, and still returns that error.
  The flag alone is no error of an expression: a new evaluation loop, sequence or
  way to call a function or method stops for it (`is_halted`) with the value FALSE,
  even if a `break` or `return` ends it. Listings, input and output stop too. An action
  of a rule fails with it. As in CLIPS, an `expand$` without a multifield lowers it
  (`Sequence::new`), so an action asks for it anew after each part instead of
  remembering it.
- **In-use holds and scope unwinding.**
  - Holds and scopes are opened through the closure helpers
    (`with_active_facts`, `with_active_expressions`, `with_active_callable`,
    `with_local_scope`). A manual push followed by `?`, `return` or `break`
    leaks the hold.
  - Code that removes or replaces constructs (`clear`, `build`, redefinition,
    `undef*`) must respect those holds and report the CLIPS error (CONSTRCT1,
    CSTRCPSR4).
- **Same fact, every entry point.** One fact form must produce identical facts
  from:
  - top-level `assert` and RHS `assert`;
  - `deffacts`;
  - `assert-string` and `load-facts`;
  - the host API.
- **Module and binding time.**
  - Name lookups resolve in the module CLIPS uses at that point. Names written
    in a rule or callable use the module that defines it. Dynamic source and
    computed names use the current one (`effects::dynamic_module`), which every
    body restores (`docs/compatibility.md` "Current Module").
  - A decision made at load time is not re-resolved at fire time against
    registries that may have changed since.
- **Native fast paths.** A native fast path that replaces an expression must
  give the same result as evaluating it. That includes mixed INTEGER/FLOAT,
  SYMBOL vs STRING, `i64` limits and exact ordered arity.
- **Failure class and stage.** A builtin fails the way CLIPS 6.30 does, at the
  same stage.
  - Load-time rejection uses the restriction strings in `builtin_validation.rs`,
    which mirror CLIPS `get-function-restrictions`. Load checks stricter than
    CLIPS reject valid programs.
  - A halting RHS error yields `HaltReason::ActionError` and skips the rest of
    the RHS.
  - A recoverable condition returns FALSE and continues.
- **Host values and handles** (`src/host.rs`, `docs/host-api.md`).
  - Host-facing APIs validate through `HostValue`.
  - They reject raw core symbols, `FactAddress` (except the dummy address,
    which names no fact), `Void` and over-limit values.
  - A foreign or stale `FactHandle` returns `ForeignHandle` / `FactNotFound` and
    never selects some other fact.
- **Focus and the run loop.**
  - `run` and `step` fire only activations from the module on top of the focus
    stack.
  - `push_focus` of the module already on top is a no-op.
  - A chunked `continue_run` must give the same result as one equivalent run
    (`docs/compatibility.md` "Logical Run Continuation").
  - An action error does not set the halt flag.
- **Loop and query budget.** A new loop, query traversal or delayed query body
  charges the shared per-activation budget
  (`EngineConfig::max_action_loop_iterations`) through
  `evaluator::consume_action_loop_iteration`, which reports
  `ActionIterationLimit`. A new evaluation entry point starts the budget with
  `begin_action_loop_budget_if_inactive` (as `eval_with_budget` does). Skipping
  either lets rule source drive unbounded work.
- **Operations.** A new host call that can change working memory or the rules, that
  fires rules or that evaluates source starts with `Engine::begin_operation`.
  Otherwise the split attempts of earlier calls count for it, and a long-lived engine
  runs into `EngineConfig::max_split_attempts` for no reason. An error in a condition
  would also halt it if it occurred in an earlier call that failed: a `reset` would
  then assert no facts and still succeed. Code that rules can call does not do so, or
  it could try without bound; the firing of a rule already starts and ends an
  operation in `execute_activation_actions`.
- **Host value portability.** Only host values containing a SYMBOL or
  INSTANCE-NAME carry an engine owner (`HostFact::value` in `src/host.rs`).
  Integers, floats, strings and symbol-free multifields captured from a fact
  stay portable to other engines and after `clear`. Stamping an owner on them
  makes valid assertions fail with `ForeignHandle`. `HostValue::multifield`
  rejects mixed owners, and a raw symbol never borrows provenance from an owned
  neighbour.

## Always check

- **Builtin added or changed.** Update in the same PR:
  - `is_builtin_callable` and `dispatch_builtin` in the evaluator or, for a
    builtin implemented in `commands.rs`, `introspection.rs` or
    `environment.rs`, that module's `is_builtin` list and `eval` (the evaluator
    delegates to them);
  - the restriction table in `builtin_validation.rs`;
  - the `docs/compatibility.md` §16.10 entry;
  - a corpus case with a CLIPS golden.

  A function recognized but not dispatchable is a common miss.

- **Snapshot schema bump checklist.**
  - A new `schema-N.clp` / `schema-N.cbor` pair from a default (UTF-8) engine and
    a `schema-N-ascii.clp` / `schema-N-ascii.cbor` pair from an ASCII-mode one,
    each with a resume test. Neither shows a changed layout of the other's text.
  - A test that schema N−1 is rejected.
  - The fixture README.
  - `docs/snapshots.md`: the current-schema sentence, the envelope table row and
    the rejection paragraph.
  - `docs/migration.md`: the schema section and its list of rejected schemas.
    That list has been missed before.
  - The site pages that state the current schema version:
    `site/src/content/docs/docs/embedding.md` and
    `site/src/content/docs/docs/index.md`.
- **Public API changes.** A new variant on `EngineError`, `EvalError`,
  `ActionError`, `LoadError`, `HaltReason`, `SerializationError` or `Value`, or
  any new public field on a struct that callers build with a literal, or any
  changed or removed public item or signature, needs a `docs/migration.md`
  entry. A purely additive API, such as a new method, does not. The compiler
  checks the FFI, Python and Node mappings. It does not check `bindings/go`,
  `bindings/swift` or `packages/ferric/src/types.ts`, so check those by hand.
- **New `Value` variant.** Also update the `value_print` contexts, host
  provenance checks and snapshot validation. If the variant also gets a source
  literal (a new parser `LiteralKind`), update
  `builtin_validation::expression_types` as well.
- **Kernels with Kani harnesses.** The harnesses under
  `src/{evaluator,formatting,value_print,field_scanner,source_limits,random,qualified_name}/kani_proofs.rs`
  call production kernels by name, so the root file's formal-verification rules
  apply to changes in those modules.
- **Limit constants.** A change to any of these updates every doc that states
  it, including `docs/snapshots.md` "Envelope and limits",
  `docs/compatibility.md` ("Source and compiled network limits", "Recursive
  Calls", "Slots" and "I/O Functions"), `docs/host-api.md` and the TypeScript
  binding docs. It also keeps `serialization/acceptance_tests.rs` passing:
  - source bytes and tokens, syntax errors, expression depth and the call cap;
  - `HOST_VALUE_MAX_*`;
  - snapshot byte, step and depth limits;
  - format width and precision limits;
  - derived-default bounds.
- **Tracing macro arguments.** Arguments to `ferric_span!` / `ferric_event!` are
  side-effect free, because the macros compile to nothing without the `tracing`
  feature.

## Evidence required

- A snapshot finding names the serialized type and its path from
  `EngineSnapshotRef`. A "missing validation" finding describes a checksum-valid
  payload that decodes and then breaks an invariant.
- An output-order finding shows the sequence of queued and direct writes that
  produces the wrong order.
- A thread-safety finding needs a real path that mutates shared state.
  `Send + Sync` is asserted at compile time (`tests/thread_transfer.rs`).
