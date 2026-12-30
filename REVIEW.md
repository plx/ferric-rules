# Review instructions

These instructions tune automated code review for ferric-rules, a
CLIPS-compatible Rete rules engine in Rust with C, Go, Swift, Node and Python
bindings. Project context and contributor rules are in `AGENTS.md` (which
`CLAUDE.md` includes). This file covers review behaviour only.

Subdirectory `REVIEW.md` files add area-specific checks for changes under their
path:

- `crates/ferric-rules-core/`, `crates/ferric-rules-runtime/`,
  `crates/ferric-rules-parser/`, `crates/ferric-rules-cli/`,
  `crates/ferric-rules/` (facade, its tests and benches),
  `crates/ferric-rules-ffi/` and `crates/ferric-rules-ffi-macros/`;
- the bindings: `crates/ferric-rules-napi/`, `packages/ferric/`,
  `crates/ferric-rules-python/`, `bindings/go/` and `bindings/swift/`;
- the tooling: `tools/` (CI's target selection and the dependency checks),
  `tools/ferric-tools/`, `docker/clips-reference/` and `verification/`;
- infrastructure: `bazel/`, `.github/`, `scripts/`, `site/` and `docs/`.

Directories named `tests`, `examples`, `fixtures` and similar cannot carry their
own `REVIEW.md`. Their rules are in the "Paths without their own REVIEW.md"
section below.

## What Important means here

Reserve **Important** for findings that would cause one of these:

- **Wrong engine results.** Wrong firings, wrong firing order, or wrong output
  relative to CLIPS 6.30, unless the PR records the divergence in
  `docs/compatibility.md` and the corpus or policy files.
- **Memory unsafety or undefined behaviour,** especially at the C ABI, or a Rust
  panic that can cross an `extern "C"` boundary.
- **Crashes or unbounded work on untrusted input:** a panic, abort, stack
  overflow or allocation blow-up reachable from rule source, builtin arguments,
  input lines, host values passed through any binding, or snapshot bytes.
- **Persisted state lost or misread.** A snapshot encoding change without a
  schema bump, or a restore that does not reproduce later rule behaviour.
- **A contract broken without its migration path.** This covers the Rust API,
  the C ABI and header, the binding APIs, the CLI exit codes and streams, and
  the snapshot format.
- **A complexity-class regression** (for example O(N) to O(N²)) on a path that
  scales with facts, tokens, rules or source size.
- **A weakened gate:** a CI job, test target, script, compatibility gate, scaling
  test, benchmark oracle or proof harness that can now pass when it should fail,
  or that silently skips.
- **A security problem** in workflows, scripts or the CLIPS reference sandbox.

The following repository rules from `AGENTS.md` are also **Important**:

- performance claims in commit messages or the PR description that do not come
  from release `cargo bench` runs (before and after, same machine);
- committed measurement dumps, evidence JSON, or audit and execution-record
  documents;
- in-repo plan documents, or turning `docs/history.md` into a status log;
- tests that assert the literal text of CI workflow YAML.

Style, naming, wording, comment polish, refactoring suggestions and test
organization are **Nit** at most.

**Pre-existing** findings: report a pre-existing bug only when the PR touches
the affected code or makes it worse. Behaviour already tracked by an open issue,
a corpus `gap` entry, or a documented divergence in `docs/compatibility.md` is
not new; don't report it unless the PR changes it.

## Cap the nits

Report at most five Nits per review. When choosing, prefer Nits about stale
duplicated facts (counts, versions, contract tables that now disagree with the
code) over style.

## Evidence required before a finding posts

- **Claims about CLIPS behaviour** need pinned CLIPS 6.30 evidence: an existing
  corpus golden, `//tests/compat:goldens`, or a run through
  `bazel run //tools/ferric-tools:clips-reference`. CLIPS documentation, memory and CLIPS 6.4x
  behaviour don't count. The finding must also show that the PR introduced the
  divergence.
- **Performance claims** need release `cargo bench` Criterion medians, before
  and after, on the same machine. **Complexity claims** must name what N counts
  and the loop nesting that grows with it, or cite `just scaling-check` output.
  Timings from `cargo test` (including `cargo test --bench`) or debug builds are
  invalid; `just scaling-check` counts only for its scaling ratios.
- **Panic and resource-exhaustion claims** need a concrete user-controlled input
  that reaches the site past the existing validation (depth, size and item
  limits). An `expect` on a stated internal invariant is not a finding on its
  own.
- **Race, deadlock and use-after-free claims** must describe an interleaving
  that the documented threading contract of that layer actually permits.
- **"Nondeterministic order" claims** must show the order reaching observable
  behaviour without being re-sorted by an explicit chronology key.
- **"CI would catch this" / "CI doesn't cover this"** must be checked against
  the targets of `bazel test //...`, which leave out the ones tagged `manual` and
  the ones for another platform. Every PR to `main` runs the targets that it can
  affect, whatever it touches; `main` and the weekly run cover all of them. A
  stacked PR targets another branch and gets no CI.

## Do not report

### Mechanically enforced by CI

- Formatting: rustfmt, ruff format for `tools/ferric-tools`, and prettier in
  `site/`.
- Lints: clippy with `-D warnings` on every Rust target (the workspace denies
  `clippy::all` and warns on `clippy::pedantic`, so pedantic findings are errors
  too), also without optional features and, for the engine and C ABI crates, with
  `tracing`; ruff check for `tools/ferric-tools`, golangci-lint for `bindings/go`,
  `tsc --strict` for `packages/ferric`, and cspell, `astro check` and `tsgo` for
  `site/`. Rustdoc warnings are errors.
- Tests: the Rust tests, including the scaling tests, the Python binding tests on
  CPython 3.12–3.15, Node package tests, Go tests with the race detector, the C
  programs under ASan/UBSan and TSan, panic containment, the Go tests under ASan,
  the cross-binding conformance suite, the `tools/ferric-tools` pytest suite, and
  the Swift package tests on macOS.
- MSRV `cargo check` (Rust 1.75 for the workspace, 1.83 for the Python crate).
- The users-guide example runs, and the snippet sync for `docs/users-guide.md`
  and the site's getting-started and landing pages.
- `ferric.h` and its Go copy matching the generated header.
- The Verus proofs, but not whether they still describe the code.
- `THIRD_PARTY_NOTICES.md` freshness, cargo-deny (advisories, bans, licenses,
  sources), npm audit and pip-audit.

Nothing lints Python outside `tools/ferric-tools`, shell scripts or Starlark. The
`tracing` feature of the CLI, and `crates/ferric-rules/examples/`, are not linted
either.

Report a CI-enforced issue only if CI cannot see it: for example code behind a
feature that no target enables, or a test that no target runs (see
[Tests that Bazel does not run](#tests-that-bazel-does-not-run)).

### Generated or vendored content

- Lockfiles (`Cargo.lock`, `MODULE.bazel.lock`, `uv.lock`, `package-lock.json`,
  `pnpm-lock.yaml`) line by line. Dependency policy issues still count.
- `THIRD_PARTY_NOTICES.md` and `licenses/`.
- The text of `ferric.h` and `bindings/go/internal/ffi/lib/ferric.h`. Review the
  ABI change in the Rust source instead.
- `tests/generated/**` and `proptest-regressions/*.txt` (committed on purpose).
- Third-party CLIPS programs under `tests/examples/**`. These keep upstream
  bytes, licenses (including GPL), duplicates and malformed source on purpose.
  The Ferric-authored files there (`ferric-semantic/`, `ferric-oracle/`, the
  `compat-*.json` policies and `SOURCES.md`) are still reviewed.

### Documented, intentional engine behaviour

- **Numeric semantics.** INTEGER overflow wraps; float-to-integer conversions
  saturate and map NaN to 0 ("Math Functions" in `docs/compatibility.md`).
  Out-of-range integer literals saturate.
- **Strings and `format`.** Strings are UTF-8 only (U+FFFD where CLIPS would
  emit raw bytes). Malformed `format` directives are errors, and widths or
  precisions above 4096 are rejected.
- **Loading.**
  - An invalid redefinition leaves the old construct in place, except that a
    deffunction with an invalid body is emptied or removed, as in CLIPS.
  - Multi-construct loads are incremental and do not roll back earlier
    successes.
  - Diagnostic wording that differs from CLIPS is fine. The corpus compares
    program output, not Ferric's error text, except where gap entries pin
    Ferric's diagnostics or `recoverable_*` cases require CLIPS's exact notices;
    `cargo test` checks those.
- **Modules.** Template spellings must be distinct across modules. A host
  assertion by plain name fails if only a module that the current one does not
  see has the relation; `find_facts` by plain name reads all modules.
- **`initial-fact`.** It is hidden from host queries and protected from retract
  (except by `(retract *)`), modify and duplicate.
- **Restore.** It does not re-evaluate stored expressions, install callbacks or
  enable output events. Host fact handles and symbols do not survive a restore.
- **Printing.** `printout` does not escape STRING fields inside multifields;
  `implode$` and `save-facts` do.
- **Lexer and syntax.**
  - As in CLIPS, string literals have no `\n`-style control escapes.
  - The 64-level S-expression nesting cap and the limit of four nested `not` /
    `exists` / `forall` levels are deliberate safety limits.
  - COOL constructs and `logical` are rejected by design.
- **CLIPS defects.** Conditions that CLIPS 6.30 decides wrongly are evaluated
  logically ("CLIPS 6.30 condition defects" in `docs/compatibility.md`).
- **Actions with an evaluation error.** An `assert`, `modify`, `duplicate` or
  `bind` of one value leaves the facts and globals as they were, where CLIPS
  completes it ("RHS evaluation errors" in `docs/compatibility.md`). A `bind` of
  several values empties the global in both.
- **Expansions that CLIPS 6.30 gets wrong.** An `expand$` nested in an operand of a
  call with another one, and a fact query whose condition or templates expand to
  nothing ("Multifield Functions" in `docs/compatibility.md`).
- **Empty listings.** `(facts)`, `(rules)` and `(agenda)` print nothing when
  empty, matching CLIPS.
- **CLI.**
  - Every standard router channel (`STANDARD_CHANNELS`), `werror` and `stderr`
    included, goes to process stdout in emission order; output to other channel
    names is not printed.
  - REPL errors do not change the exit code.
  - The hidden `compat-observe` subcommand does not follow the human output
    contract.
- **Rete design.**
  - Rules share the joins that they share in CLIPS (`compiler.rs`, `NodeKey`). A
    test CE belongs to the join before it, and names of variables do not matter.
  - A fact visits its patterns in the order of CLIPS's pattern network, not of
    alpha memories, and each pattern's subscribers newest node first.
  - Multi-pattern `exists` is one NCC node with `exists` set, except where CLIPS
    keeps the two negations, at the start of another group. `forall` compiles as
    an NCC.
  - `NccMemory` groups partial matches and results by the variables that the
    subnetwork reads. A result blocks its whole group, as CLIPS's right memory
    does, although it extends only one of the matches.
  - The Simplicity, Complexity and Random strategies are rejected explicitly.
  - Linear scans below `INDEX_SCAN_THRESHOLD` are by design.

### Intentional implementation choices

- **Hashing.** FxHash (`rustc-hash`) in the engine's internal tables is a
  deliberate speed choice (see its comment in the root `Cargo.toml`). Neither it
  nor the std `HashMap`s that remain are findings on their own; observable order
  that depends on map iteration still is.
- **Deliberate fail-fast panics:**
  - `expect` on counter exhaustion inside the documented panicking helpers
    (user-input and restore paths must use the `try_*` forms), and on stated
    internal invariants;
  - the `assert!` in `request_*_empty`;
  - `debug_assert_consistency` being available in all profiles.
- **`serde(skip)` on lazily rebuilt derived indexes:** structural fingerprints,
  chronology trees, `rule_ordering` and `auto_focus_rules`.
- **Runtime internals.**
  - Atomics in `EngineConfig` keep `Engine` `Sync`.
  - `RuleIndex` is `Vec<Option<T>>`, and IDs stay dense through slot reuse.
  - `Engine::continue_run` is public but `#[doc(hidden)]`.
- **Retired numbers.** Removed snapshot codec and format numbers are rejected
  and never reused.
- **Benchmarks and tests.**
  - The scaling tests are `#[ignore]`, because they need an optimized engine.
    `//crates/ferric-rules:scaling_tests` runs them.
  - Corpus `gap` cases are active characterizations, not skipped tests.
  - `benches/support` allows `dead_code`, and `ferric-rules-bench-gen`
    duplicates the bench generators.
- **Dependency and crate settings.**
  - Exact `=` pins in `[workspace.dependencies]` (kept for the Rust 1.75 MSRV;
    only some carry a comment) and `=0.1.0` on the internal path dependencies
    (required for publishing, per their comment).
  - `multiple-versions = "warn"` in `deny.toml`.
  - The Python crate's MSRV of 1.83, its `unsafe_code = "allow"`, its
    `strip = "none"` release override, and the absence of `locked` in its
    `[tool.maturin]`.

### Intentional binding behaviour

- **C ABI.**
  - Handles are raw `Box` pointers, with no registry or generation counters.
    Use-after-free and overlapping frees are documented host obligations, and an
    overlapping or reentrant call returns `INTERNAL_ERROR`.
  - `ferric_engine_free_unchecked` is an ABI alias of `ferric_engine_free`.
  - `THREAD_VIOLATION` stays defined but is never returned.
  - Mutex poisoning is ignored (`lock_unpoisoned` in `engine.rs`). In
    `boundary.rs`, `AssertUnwindSafe` is used, panic payloads are not formatted,
    and a secondary payload is forgotten.
  - Borrowed last-error readers return `""` for a message containing NUL.
  - Operations inside `unsafe fn` bodies carry no `// SAFETY:` comments (edition
    2021).
- **Fact addresses.** Every binding returns a fact address as an opaque value
  carrying only the public index, and rejects it as input. The index is display
  metadata, so equal indices compare equal. Rust alone accepts the
  `<Dummy Fact>` address as input.
- **Go.**
  - There is no `runtime.KeepAlive`: the lease mutex keeps the engine reachable.
  - `Halt()` cannot interrupt `Run`; cancel the context instead.
  - Convenience methods with an `...E` variant (`Rules`, `AgendaSize`,
    `GetOutput` and so on) drop errors, as do `Halt` and `ClearDiagnostics`.
  - Go's 128-level multifield limit mirrors the C copy constructor, not the
    runtime's 32.
- **Swift.**
  - `NativeState.close()` clears the handle _before_ freeing it (the opposite of
    Go, and deliberate).
  - `deinit` cleans up asynchronously.
  - `halt()` leaves queued runs alone.
- **Node.**
  - `Engine.run(0)` fires zero rules, while an `EvaluateRequest` limit of 0
    means unlimited.
  - Integers come back as `number` or `bigint` depending on magnitude, while
    fact IDs are always `bigint`.
  - A host abort resolves with a partial `HaltRequested` result.
  - `EnginePool.create` throws `RangeError` synchronously for an invalid
    `threads` or `queueCapacity` option.
  - There is no worker respawn and no cross-slot retry on overflow.
  - One inert once-listener remains after a root dispatch.
  - Leases do not roll back state.
  - Worker errors cross as `{name, code, message}` only.
  - The napi-generated `index.d.ts` uses `const enum`.
  - The private `__continueRun` limit is not range-checked.
  - `maxCallDepth` accepts any `u32`, with an effective ceiling of 32.
  - CI loads only the linux-x64-gnu native target.
- **Python.**
  - `Symbol("x") != "x"`.
  - `halt()` on an idle engine is a no-op.
  - Mutex poisoning is ignored.
  - `testing`-feature exports exist.
  - The binding's tests are not ruff-checked.
  - The distribution name is a placeholder and there is no publishing workflow,
    by design.

### Intentional tooling and CI choices

- **CI scope.**
  - GitHub Actions are pinned to major tags or moving refs
    (`dtolnay/rust-toolchain@stable`), not SHAs.
  - CI is deliberately small:
    - `ci.yml` does everything in one Linux job, so that all checks share one build
      of the engine, and starts a macOS job only for the Swift package;
    - `benchmarks.yml` (bench smoke, thresholds and the CLIPS comparative
      benchmarks) runs weekly or on dispatch;
    - `perf-compare.yml` is manual;
    - PRs test faster builds of what ships, and `main` the release builds
      (`--config=shipped`);
    - the MSRV tests only run `cargo check` against the committed lockfile.
  - A new advisory does not fail a PR that leaves the locked dependencies alone
    (`continue-on-error` on that step). `dependency-policy.yml` reports it.
  - In `ci.yml`, the scanner-only comparison never blocks, and `|| true` follows
    only commands that write a summary or measure something.
- **Best-effort steps.** `|| true` on `/usr/bin/time` in `bench-compare.sh` and
  on the comment lookup in `compose-pr-comment.sh`, plus the `--limit` caps in
  the issue-listing scripts.
- **Compatibility tooling.**
  - The evidence targets of `//tests/compat` succeed when an engine fails; the
    verdict is `gate_test`.
  - `test_clips_reference_container` is `manual`: it needs a Docker daemon.
  - `tools/ci/compare_compat.sh` accepts a base without `//tests/compat`.
  - Generated verifier firings are filtered out by `origin == "fixture"`.
  - `ferric-oracle/empty-output-state.clp` deliberately has no committed
    harness.
  - Bazel skips `conformance_swift_test` off macOS; the macOS job of `ci.yml` runs
    it.
  - Host `halt()` differs per binding, as recorded in
    `tests/bindings-conformance/README.md`.
  - Go's zero run limit and Node's 53-bit counts are recorded deviations.
- **Site.** Two type-checkers (`astro check` on TypeScript 6 and `tsgo` on
  TypeScript 7), Playwright running against `vite preview`, `compressHTML`, and
  the documented `svgo` override.
- **Formal verification.**
  - Kani is not run in CI.
  - Citation line drift from unrelated edits is at most a Nit, and only when the
    PR edits the cited function.
  - Refinement harnesses copy their model on purpose.
  - Evaluator harnesses run with `--no-overflow-checks`.
  - C ABI proof files use `unsafe` and `MaybeUninit`.
  - Intractable harnesses that were dropped are recorded as out-of-memory gaps.

## Always check (repo-wide)

- **Regression tests.** A bug fix comes with a test that fails without it. For
  CLIPS-visible behaviour that means a corpus case with a CLIPS golden;
  otherwise a unit or integration test.
- **Documentation follows behaviour.**
  - Rule-author-visible changes update `docs/compatibility.md`.
  - Pre-1.0 breaks to the API, ABI, snapshot format or bindings get a
    `docs/migration.md` entry.
  - Contract documents must not promise more than the code does.
- **Cross-binding parity.** A host-visible semantic change is considered for
  every layer: Rust, C ABI, Go, Swift, Node and Python. It should come with a
  case in `tests/bindings-conformance/`. The compiler catches missing FFI,
  Python and Node matches on Rust enums. It does not catch `bindings/go`,
  `bindings/swift` or `packages/ferric/src/types.ts`.
- **Lint tables.** A change to `[workspace.lints]` in the root `Cargo.toml` is
  copied into the crate-local lint tables of the FFI, napi and Python crates.
  Those crates cannot inherit the workspace table because they allow unsafe
  code.
- **Build profiles.**
  - `ffi-dev` and `ffi-release` keep `panic = "unwind"`, and the release profile
    must not switch to `panic = "abort"`.
  - The release profile keeps `lto = true` and `codegen-units = 1`, because
    benchmark comparability depends on it.
  - Bazel does not read `[profile.*]`. The release profile is repeated in
    `bazel/rust/profiles.bzl` and in the `release` configuration of `.bazelrc`, and
    nothing compares the three.
- **Dependencies and licenses.**
  - `Cargo.lock` changes come with `THIRD_PARTY_NOTICES.md` regenerated by
    `just update-generated`, not edited by hand.
  - A changed lockfile also changes `MODULE.bazel.lock`, which Bazel rewrites by
    itself. CI rejects a stale one.
  - Resolution stays MSRV-aware, using the commands in `README.md`.
  - The `allow` list in `deny.toml` and the `accepted` list in `about.toml` stay
    identical. A copyleft license is only ever a crate-scoped exception, never a
    global allow.
  - A new advisory ignore or npm `overrides` entry needs an applicability
    decision in `docs/dependency-security-policy.md` in the same PR; overrides
    also need a removal condition.
- **Moved, renamed or deleted files.** Nothing checks links to repository files:
  the `github.com/plx/ferric-rules/(blob|tree)/main/...` links in `site/src/`,
  the relative links in `docs/` and READMEs, or `#anchor` links. The tests of the
  site never fetch external links. When a PR moves, renames or deletes a file, grep
  for links to it.
- **Line endings.** A corpus file that contains literal CR bytes needs its own
  `-text` line in `.gitattributes`. Do not weaken
  `tests/clips_compat/corpus/** text eol=lf`.
- **Formal verification.** Kani harnesses live inside the crates
  (`src/**/kani_proofs.rs` and `src/**/kani_refinement.rs` in core, runtime,
  parser and FFI), and Verus models in `verification/verus/`. CI checks that the
  Verus models are proved, but not that they match the code, and it never runs Kani.
  For both, review is the only gate.
  - **Stale proofs.** A production change to a function that a Verus model
    cites, or that a Kani harness exercises, must update the model or harness in
    the same PR, along with the bounds, gaps and counts in its header and in the
    `docs/verification.md` tables. To find models, grep for the file name in
    `verification/verus/*.rs`.
  - **Vacuous harnesses (Important).** A harness with `kani::assume` /
    `any_where` but no satisfiable `kani::cover!`. A `should_panic` harness
    where an earlier call can panic. A check of state the harness never creates.
  - **Copied oracles (Important).** A non-refinement harness whose oracle reuses
    production code. Oracles must be independent.
  - **Overclaims (Important).** A harness header or `docs/verification.md` that
    claims more than the bounds prove. The Kani runner's own fail-open risks are
    in `scripts/REVIEW.md`.
  - **Visibility.** Proof modules are child modules, so production visibility is
    never widened for them.
- **`.claude/` changes.**
  - Adding `hooks` or broad `permissions.allow` to the checked-in
    `.claude/settings.json` is Important, because it affects every contributor's
    agent.
  - Skills that run shell commands or change GitHub state keep
    `disable-model-invocation: true`.
  - Agent and skill guidance must match the repository (crate names, lint
    configuration, test locations). It must not tell agents to add broad
    `#[allow]`s or to write plan documents in the repository.

## Tests that Bazel does not run

`bazel test //...` runs targets, not files. A test that no target runs goes
unnoticed, also in CI, which makes it **Important** in the PR that adds it.

The build itself reports these, so they are not findings:

- a `_test.go` file that no `go_test` lists, a `.test.ts` file of `packages/ferric`
  outside the directories of `_SUITES`, and a `tools/ferric-tools/tests/test_*.py`
  without a `ferric_pytest`;
- a crate that `Cargo.toml` names as a member and that has no `BUILD.bazel` or is not
  in `CARGO_MEMBERS`, and a Cargo feature that code uses but `_FEATURES` leaves out;
- a binding without a conformance test.

Globs find new files in `src/` and `benches/` of a crate, in
`crates/ferric-rules-runtime/tests/*.rs`, `crates/ferric-rules-cli/tests/*.rs`,
`crates/ferric-rules-python/tests/test_*.py` and `site/tests/`.

Nothing reports the rest:

- **Files listed by name.** Every test in `crates/ferric-rules/tests/`,
  `crates/ferric-rules-ffi/tests/c/`, `tools/ci/` and `docker/clips-reference/` is
  named in the `BUILD.bazel` there. So is every test that is a directory
  (`tests/NAME/main.rs`), in all crates.
- **First of its kind.** A new crate needs its `unit_tests`, and a crate without
  integration tests, such as `ferric-rules-core`, has no target for its first file
  in `tests/`. The same goes for `examples/` in a crate. A new folder in
  `examples/users-guide/` needs a `BUILD.bazel`; `Cargo.toml` names these members by
  a glob, so nothing misses it.
- **Features.** A Rust test is built with the features that `cargo test --workspace`
  turns on, which include `serde`. Code behind `tracing` or `testing` is left out
  without a word, even a whole file with `#![cfg(feature = "...")]`. It needs a
  target like `tracing_smoke` or `unit_tests_tracing` in the runtime crate.
- **`#[ignore]`.** Such a test runs only if its target passes `--include-ignored`.
- **`manual`.** The tag hides a target from `//...`, from the selection for PRs and
  from the lints. A test may have it only when another target or a workflow runs it,
  or when it needs something that no runner has.
- **`target_compatible_with`.** Bazel skips a target for another platform. CI has
  x86-64 Linux, and a Mac on which it runs only the Swift package and its
  conformance test.
- **Undeclared inputs.** A test that skips itself when a file is missing, or that
  loops over a directory, sees only the files in its `data`. These are links into the
  checkout, so a test that calls `Path.resolve()` or `realpath` on one finds the files
  beside it, which Bazel does not know: its cached result outlives a change to them.
- **Answers that change while the repository does not,** such as advisories, need
  the tag `external`, or the first pass is reused for ever.

A filter that matches nothing also passes, so output that a PR shows as evidence
must list the tests that ran.

## Paths without their own REVIEW.md

### `.bazelrc`, `MODULE.bazel` and `BUILD.bazel` files

- **Checks that a flag turns off (Important).**
  - `--config=lint` adds clippy and rustfmt; `-Dwarnings` makes their findings, and
    rustc's, errors.
  - `--sandbox_default_allow_network=false` keeps the network from every test that
    does not ask for it, and `BAZEL_DO_NOT_DETECT_CPP_TOOLCHAIN` keeps the compilers
    of the machine out.
  - `--@rules_go//go/config:race` turns on the race detector in the Go tests.
  - What the `ci` configuration is for is in `.github/REVIEW.md`.
- **Tags that open the sandbox (Important without a reason).** `requires-network`,
  `no-sandbox` and `local` let a result depend on the machine, and Bazel shares it
  with others.
- **First-party Rust** uses the macros of `//bazel/rust:defs.bzl`. A bare
  `rust_library` has neither the workspace's lint levels nor Cargo's `cfg` checks.
  `no_clippy` and `no_rustfmt` belong only on a target whose sources another target
  has.
- **Module order.** `bazel/apple.MODULE.bazel` comes before the toolchains of
  `@llvm`, see `bindings/swift/REVIEW.md`.

### `tests/clips_compat/` (granular compatibility corpus)

- **Goldens are CLIPS 6.30 output** and are never regenerated from Ferric. An
  `.out` edit that lands with an engine change, while `//tests/compat:gate_test`
  does not pass, is Important.
- **Hiding a failure.** Making a failing case pass in any of these ways hides a
  regression:
  - adding a `gap` entry;
  - changing an `error` expectation;
  - toggling a `recoverable_*` flag.

  Such a change needs a confirmed, minimized CLIPS discrepancy and a linked
  issue. A gap for a regression the PR itself introduces is never acceptable.
  Fixing a gap means removing its manifest entry.

- **Architecture-independent goldens.** For example, the sign of NaN differs
  between amd64 and arm64, so a golden must not depend on it.
- **Corpus program rules** (see the corpus README). Each program:
  - is complete constructs only, in UTF-8;
  - fires fewer than 1,000 rules per run;
  - prints no text that looks like a CLIPS diagnostic code;
  - tests one observable distinction.
- **Counts.** Case and gap counts in the corpus `README.md`,
  `docs/compatibility.md` and the site's compatibility and home pages move
  together, and `GAPS.md` describes every active gap. Nothing enforces this. The
  219 in `COVERAGE.md` is the historical initial inventory.

### `tests/examples/` (semantic differential lane and third-party programs)

- **Policy edits that accept regressions (Important).**
  - Moving a case in `compat-semantic-policy.json` from `equivalent` to
    `divergent`.
  - Deleting a case.
  - Rewriting expectations in `compat-oracles.json` to match new Ferric output
    without pinned-CLIPS evidence.
  - Adding the `fact-order` normalizer to a scenario that tests ordering.
- **CI policy edits.** `ci_gate.py` rejects a `compat-ci-policy.json` that
  departs from its `_LOCKED_CONTROL`, so the risk is a PR that changes that
  locked control or relaxes the equality check; either weakens the gate.
- **New semantic scenario.** It needs:
  - the fixture;
  - a v2 declaration with source and plan digests;
  - a policy entry in sorted order;
  - a `REQUIRED_CASE_ISSUES` entry;
  - updated scenario and oracle-identity counts in `ferric-semantic/README.md`,
    `SOURCES.md`, `docs/compatibility.md`, `docs/compatibility-assessment.md`,
    `docs/project-overview.md` and the site's compatibility page.
- **New divergent case.** Both `docs/compatibility.md` and the site's
  compatibility page need a `## Known Differential Gaps` section (absent while
  every case is equivalent) with a row giving the case ID, issue URL and family.
  `tools/ferric-tools/tests/test_compat_documentation.py` checks this, but only
  for `FR-*` IDs, so an `RH-CORE-*` divergence also needs that test extended.
- **New third-party source.** It needs a `SOURCES.md` row (upstream URL,
  counts), a `THIRD_PARTY.md` entry for non-MIT/Apache licenses, and updated
  inventory counts.
- **Filenames.** New files must not have Windows-invalid names or case-only
  collisions. No Windows CI would catch them.

### `tests/compat/` (the compatibility gate)

- **What the gate must cover (Important).** `docs/compatibility-assessment.md`
  describes it. `gate_test` and all of its evidence stay in `bazel test //...`, and
  its inputs keep the whole corpus and every example.
- **The assessed program.** Pull requests assess an optimized build, and `main` also
  the released one (`--config=shipped`). Without the second, nothing compares what
  ships with CLIPS.

### `tests/bindings-conformance/` and `tools/bindings-conformance-adapter/`

- **Weakening conformance (Important).**
  - Narrowing `required_bindings`, or adding to `PLATFORM_BINDINGS` in the
    runner or to `_EXTRA_ATTRS` in `defs.bzl`, to skip a failing binding.
  - Adding a deviation without `rationale`, `since` and a `tracking_issue`. A
    temporary deviation cites an open issue; a deliberate one may cite the
    closed issue that decided it.
  - Editing `canonical` to match one binding.
  - An adapter reporting literal canonical values instead of observing the
    engine.
- **New case.** It is implemented in all six adapters (Rust, C, Go, Node,
  Python, Swift), lists any new semantic in `REQUIRED_SEMANTICS`, and comes with a
  `suite_version` bump. Canonical results use the shared, language-neutral
  vocabulary; binding-specific behaviour goes only in `deviations`.

### `examples/`

- **Users guide.** Each `examples/users-guide/*` crate asserts its own results,
  because its `run_test` looks only at the exit status. Snippets in
  `docs/users-guide.md` tagged `<!-- example: path -->` must match the crate, as
  must the site's getting-started and landing-page code.
- **`examples/embedding/launch-selection.clp`** is consumed by:
  - the Swift tests, as a byte-identical copy in
    `bindings/swift/Tests/FerricTests/Fixtures/launch.clp`, and
    `//bindings/swift:consumer_test`;
  - `scripts/build-swift.sh` and `scripts/swift-consumer-smoke.sh`;
  - `scripts/test-node-package-artifact.mjs`;
  - the Python embedding-contract tests.

  `//bindings/swift:launch_fixture_test` compares the Swift copy, on every system.

- **`launch-selection.clp` is also `RH-CORE-035`.** It is a byte-identical copy
  of `tests/examples/ferric-semantic/rh-core-035.clp`, whose CLIPS evidence is
  pinned in `compat-oracles.json`. Nothing checks that they match, so an edit to
  one without the other leaves the embedding example without CLIPS evidence.

### `tests/fixtures/`

- **`tests/fixtures/cli/check_invalid.clp`** must stay a load error. The CLI
  exit-code contract tests depend on it.
- **FFI fixtures** under `tests/fixtures/ffi/` are only checked for existence
  (`crates/ferric-rules-ffi/src/tests/test_helpers.rs`). No test loads them, so
  an edit to one is not evidence of C ABI behaviour.
