# ferric-rules — Project Overview

A CLIPS-compatible forward-chaining rules engine in Rust, with a CLI, a C ABI,
and TypeScript, Python, Swift, and Go bindings. This page is a map of the
repository: what exists and where. Usage and contracts live in the documents
linked from [§6](#6-documentation-docs).

## 1. Rust workspace (`crates/`)

| Crate | Purpose |
| --- | --- |
| `ferric-rules` | Facade crate. Re-exports `core`, `parser`, and `runtime`; hosts the Criterion benches, the compatibility-corpus test, the semantic regressions, and the scaling tests. |
| `ferric-rules-core` | Rete network internals: values/symbols/encoding, facts, alpha/beta networks, tokens, negative/NCC/exists nodes, agenda and conflict strategies, the rule compiler, and pattern validation. Not for direct use. |
| `ferric-rules-parser` | Lexer → S-expressions → Stage 2 typed constructs (`defrule`, `deftemplate`, `deffacts`, `deffunction`, `defglobal`, `defmodule`, `defgeneric`, `defmethod`). |
| `ferric-rules-runtime` | `Engine`, loader, run loop, expression evaluator, builtin functions, modules/focus, output router, host values (`host.rs`), and snapshots (`serialization.rs`, feature `serde`). |
| `ferric-rules-cli` | The `ferric` binary: `run`, `check`, `repl`, `version`. The `snapshot` command and REPL snapshot options require `--features serde`. Exit codes: 0 success, 1 runtime error, 2 usage error, or the status a program passes to `(exit status)`. |
| `ferric-rules-ffi` | C ABI over the runtime (`libferric_rules_ffi`, checked-in `ferric.h` verified by `:update_header_test`). Has its own `ffi-dev`/`ffi-release` profiles; C regression harnesses live in `crates/ferric-rules-ffi/tests/c/`. |
| `ferric-rules-ffi-macros` | Proc macro that wraps each exported C function in panic containment. |
| `ferric-rules-napi` | napi-rs native addon used by the TypeScript package. |
| `ferric-rules-python` | PyO3 extension module `ferric`, packaged with `maturin`; tests in `tests/*.py`. |
| `ferric-rules-bench-gen` | Generates benchmark inputs. |

`Engine` is `Send + Sync`: ownership can move between threads, shared
references can be read concurrently, and mutation requires exclusive access.
The C handle has its own serialized-call contract (section 16.13 of
[`compatibility.md`](compatibility.md)).

Other workspace members: `examples/users-guide/*` (one crate per guide
chapter, plus the site's published examples), `tools/users-guide-sync` (checks
that code in [`users-guide.md`](users-guide.md), the site's getting-started page
and its landing page matches those crates), and
`tools/bindings-conformance-adapter` (Rust adapter for the cross-binding
corpus).

Feature flags: `serde` enables snapshots (propagated parser → core → runtime →
ffi → facade); `tracing` enables tracing spans; `testing` (Python only) exposes
instrumentation for teardown tests. Bazel builds each engine crate with the
features of `cargo build --workspace`, which include `serde`, and also without any
(`<crate>_bare`) and with `tracing` (`<crate>_tracing`). The runtime's unit tests
run in the first and the last of these.

### Expression execution

The runtime keeps the translated expression tree as its production
executor. [`evaluator.rs`](../crates/ferric-rules-runtime/src/evaluator.rs)
evaluates `RuntimeExpr` nodes in the caller's context.
[`functions.rs`](../crates/ferric-rules-runtime/src/functions.rs) caches
translated bodies and parameter layouts per definition. Calls keep their
own bindings. [`actions.rs`](../crates/ferric-rules-runtime/src/actions.rs)
owns the right-hand-side frame, including the shallow integer shortcut.
A reset can reuse work derived from a definition. Replacement, clear and
snapshot restore must use the newly active definitions.

A private instruction interpreter sped up repeated arithmetic, long
sequences of assignments and counted loops. It also increased first-use
costs and kept the translated trees alongside the instructions. Even a
skipped branch paid to compile its assignments. Programs dominated by
matching, fact queries or mutations seldom reached the new executor.
The [pilot decision](https://github.com/plx/ferric-rules/issues/581)
therefore keeps the existing evaluator and retires the second path.

The [differential tests](../crates/ferric-rules-runtime/src/expression_parity.rs)
and [invocation sweep](../benches/README.md#expression-invocation-sweep)
remain available for changes to either the evaluator or the action frame.
Preserve left-to-right errors, short circuiting, lexical scope, logical
depth and iteration limits. Once an operand has produced an effect, an
optimization must never restart it to handle a type mismatch.

## 2. Bindings

| Binding | Location | Notes |
| --- | --- | --- |
| TypeScript / Node | `crates/ferric-rules-napi` + `packages/ferric` (`@ferric-rules/node`) | Synchronous `Engine`, worker-backed `EngineHandle`, and `EnginePool`. See [`packages/ferric/README.md`](../packages/ferric/README.md) and the [normative contract](typescript-binding-normative-contract.md). |
| Python | `crates/ferric-rules-python` | Local source builds and host abi3 wheels; see [the binding README](../crates/ferric-rules-python/README.md#building-from-source). |
| Swift | `bindings/swift` | Local Swift 6 package over the C ABI (macOS 15 / iOS 18); its native libraries come from `bazel run //bindings/swift:stage`. |
| Go | `bindings/go` | cgo over the C ABI; kept building and tested, without broader distribution. |
| C | `crates/ferric-rules-ffi` | Static/dynamic library plus `ferric.h`. |

`tests/bindings-conformance/` holds a language-neutral corpus with one test per
binding, `//tests/bindings-conformance:conformance_<binding>_test`: Rust, C, Go,
Node, Python and, on macOS, Swift.

CI checks local packages through consumers outside the checkout:
`//crates/ferric-rules-python:consumer_tests` builds a host wheel and an sdist
and installs each into a fresh virtual environment of every supported CPython;
[`scripts/test-node-package-artifact.mjs`](../scripts/test-node-package-artifact.mjs)
packs the Node package and host addon, then installs and exercises them offline.
The Swift binding keeps its native build and external consumer checks.

Registry publication is not currently planned. The full multi-target release
tooling can be restored from git at `3c3c8c7d` if publication work resumes.
Before any PyPI release, the Python distribution must be renamed, for example
to `ferric-rules`; its import name can remain `ferric`.

## 3. Tests and compatibility corpora

- Crate tests: unit tests in each crate's `src/`, integration tests in each
  crate's `tests/`. Runtime fixtures are in
  `crates/ferric-rules-runtime/tests/fixtures/`; facade fixtures in
  `crates/ferric-rules/tests/fixtures/`.
- `tests/fixtures/cli` and `tests/fixtures/ffi` — inputs for the CLI and FFI
  test suites.
- `tests/clips_compat/corpus/` — the granular compatibility corpus: small
  CLIPS programs with exact CLIPS 6.30 output goldens, run by
  `crates/ferric-rules/tests/compat_corpus/`
  (`//crates/ferric-rules:compat_corpus`).
  Known differences are active characterizations; `GAPS.md` links the issues.
  `//tests/compat:goldens` rechecks the goldens against the pinned CLIPS.
  `bazel run //tests/compat:bind -- OUTPUT` writes revision-bound
  Ferric/reference results; reports lead with declared counts and verification
  status rather than inferring success from corpus size.
- `tests/examples/` — third-party CLIPS projects (provenance in `SOURCES.md`)
  and the semantic differential lane: `ferric-semantic/`, `ferric-oracle/`,
  and the reviewed policies `compat-semantic-policy.json` and
  `compat-ci-policy.json` (`bazel test //tests/compat:gate_test`). The schema-v4 inventory retains 1,264 physical
  source paths as 642 canonical rows with 622 aliases and 58 separate oracle
  identities. Static findings and no-oracle files remain unassessed; imported
  bundle paths are preserved. Selected version-1 oracle library harnesses are
  generated and checked inside `.ferric-compat/`; version-2 scenarios use their
  own plans. Schema-v3 execution manifests remain supported.
- `tests/generated/` — tool-generated segments/expectations for `.bat` inputs;
  their presence does not establish executed compatibility.
- `crates/ferric-rules/tests/scaling_tests.rs` — twenty-four `#[ignore]`
  complexity-class checks run by `just scaling-check`.
- Formal verification: `#[cfg(kani)]` Kani harnesses in
  `src/<module>/kani_proofs.rs` and `kani_refinement.rs`, run by `just
  verify-kani`, plus Verus models in `verification/verus/`, each a Bazel test (see
  [`verification.md`](verification.md)).

## 4. Benchmarks

Criterion suites live in `crates/ferric-rules/benches/` (engine, join,
negation, exists, forall, Waltz, Manners, churn, cascade, alpha fanout,
strategies, modules, queries, compile, constraint, evaluator, serialization) plus smaller
suites in `ferric-rules-runtime`, `ferric-rules-core`, and `ferric-rules-ffi`.
`benches/README.md` and `benches/PROTOCOL.md` describe the workloads and
measurement protocol; [`benchmark-policy.md`](benchmark-policy.md) covers
regression thresholds. `just bench NAME` runs one suite; numbers quoted in PRs must
come from release `cargo bench` runs. CI runs the benches weekly
(`benchmarks.yml`: bench smoke, absolute thresholds, CLIPS comparisons, and the
standalone perf report).

## 5. Tooling

- Bazel builds and tests everything. `MODULE.bazel` and `bazel/*.MODULE.bazel` pin
  the toolchains and tools, `bazel/` has the shared rules, and `.bazelrc` the
  settings. Rust dependencies and lint levels come from `Cargo.toml` and
  `Cargo.lock`. `--config=lint` adds clippy and rustfmt. `--config=release` is
  Cargo's release profile for a whole command, and `--config=shipped` lets the tests
  of shipped artifacts use release builds instead of faster ones. Cargo works on the
  Rust crates as well; Kani and the benchmarks in CI use it.
- `justfile` — short wrappers around the usual commands. `just preflight-pr` must
  pass before a PR is opened or updated; `just check` is the non-fixing equivalent.
- `scripts/` — programs that are no Bazel targets (benchmark comparisons, the weekly
  dependency update, Kani, the PR comment, issue triage) and the consumer check of
  the Node package.
- `tools/ferric-tools/` — `uv`-managed Python package: `compat/`
  (scan/run/report/diff and CI gates against the CLIPS reference, and
  `reference.py`, which starts it),
  `bat/` (CLIPS `.bat` batch processing), `perf/` (Criterion result
  collection and diffs), and the bindings-conformance runner.
- `tools/dependency-policy/` — the advisory, license and notices checks (see
  [dependency checks](dependency-security-policy.md)).
- `tools/ci/` — `select_targets.py` finds the targets that a pull request can
  affect, `compare_compat.sh` compares the compatibility of two commits, and
  `report_build.py` writes the job summary.
- `docker/clips-reference/` — the CLIPS 6.30 reference with its observer: as the
  files that `//tests/compat` runs on Linux, and as an image of the same bytes;
  `docker/bench-runner/` — image for bench runs. `bazel/containers.MODULE.bazel`
  pins the base image and the Debian packages; `bazel run
  //docker/clips-reference:load` loads an image into Docker.
- `tests/compat/` — the compatibility gate as Bazel targets.
- `.github/workflows/` — CI:
  - `ci.yml` runs on every pull request to `main`, on pushes to `main`, weekly, and
    by hand. One Linux job, whose check `PR Compatibility Gate` is required, runs
    `bazel test --config=lint`: on a pull request the targets that `bazel-diff` finds
    affected, otherwise all of them. They include every test of §3 except Kani, the
    lints, rustdoc, the MSRV checks (Rust 1.75 for the workspace, 1.83 for the Python
    binding), the sanitizers, the site and the compatibility gate. The job then
    compares the compatibility with the base commit, and a second one posts the
    result as a comment if anything changed. A macOS job tests the Swift package when
    a change affects it. Runs on `main` also test exactly what ships
    (`--config=shipped`) and write the caches that pull requests read; the weekly run
    repeats every test without cached results;
  - path-filtered: `swift.yml` (the Swift package with Cargo and Xcode) and
    `site-publish.yml` (deploys `site/` from `main`);
  - weekly or manual: `dependency-policy.yml` (scans for new advisories),
    `benchmarks.yml`, and `dependency-update.yml` (refreshes
    every lockfile in one pull request on Monday and merges it on Thursday if
    all of its checks pass; see
    [dependency checks](dependency-security-policy.md#weekly-updates));
    `perf-compare.yml` is manual only.
- `site/` — the Astro/Starlight documentation site.
- `examples/embedding/` — shared example program used by consumer smokes.

## 6. Documentation (`docs/`)

Users:

- [`users-guide.md`](users-guide.md) — embedding walkthrough, backed by
  `examples/users-guide/`.
- [`compatibility.md`](compatibility.md) — supported CLIPS subset and known
  differences.
- [`migration.md`](migration.md) — moving from CLIPS, plus pre-1.0 breaking
  changes.
- [`host-api.md`](host-api.md) — host values and fact handles.
- [`snapshots.md`](snapshots.md) — versioned snapshot format (CBOR, plus JSON
  for inspection).

TypeScript binding:
[`typescript-binding-normative-contract.md`](typescript-binding-normative-contract.md),
[`typescript-binding-architecture.md`](typescript-binding-architecture.md),
[`typescript-binding-conformance-matrix.md`](typescript-binding-conformance-matrix.md),
[`typescript-binding-test-spec.md`](typescript-binding-test-spec.md), and the
[public API reference](typescript-binding-api.md).

Maintainers:

- [`compatibility-assessment.md`](compatibility-assessment.md) — differential
  oracle contract for the compatibility tooling.
- [`benchmark-policy.md`](benchmark-policy.md) — performance regression policy.
- [`verification.md`](verification.md) — Kani and Verus proofs: how to run
  them, what they prove, and their trusted base.
- [`dependency-security-policy.md`](dependency-security-policy.md) —
  dependency scanning.
- [`history.md`](history.md) — short project history.

Repository root: `README.md` (introduction), `AGENTS.md` (contributor and
agent guidelines; `CLAUDE.md` includes it), `THIRD_PARTY.md` and
`THIRD_PARTY_NOTICES.md` (third-party material and licenses).
