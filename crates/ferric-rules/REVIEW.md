# Review instructions: `crates/ferric-rules` (facade, tests, benches)

These checks add to the root `REVIEW.md` for changes under this directory. That
includes `tests/` (the compatibility-corpus runner, the scaling tests and the
semantic regressions) and `benches/` (the Criterion suites).

## Treat as Important

- **Facade paths are public API.** The facade re-exports `core`, `parser` and
  `runtime`, and forwards the `serde` and `tracing` features. Embedders, the
  users-guide examples and `tools/bindings-conformance-adapter` use these paths
  (the language bindings depend on the internal crates directly), so renaming or
  removing one breaks the API.
- **Scaling tests keep their teeth** (`tests/scaling_tests.rs`). Each test
  measures two input sizes 4x apart and asserts a time ratio of at most 8.0,
  between linear (~4) and quadratic (~16). Each of these silently disables the
  check:
  - raising a bound toward 16;
  - shrinking the size ratio;
  - cutting warmup or sample counts;
  - moving O(N) setup into the timed closure;
  - dropping the self-test that a quadratic operation exceeds the bound.

  Treat them as Important unless the PR justifies the change with release
  measurements. Tests from `test_scaling_exists_support_assertion` onward also
  assert that their workload actually ran (`assert_run`: rules fired and halt
  reason; often the fact count), so a fast failure cannot pass; the first five
  only `unwrap()` results. Keep those assertions, and expect them in new tests.

  Load from other programs must not fail the check. Samples therefore take the
  CPU time of the thread, a small-size sample runs four copies of the operation
  so that both sizes do the same work in the same amount of memory, each size
  counts with its fastest sample, and a ratio above the bound is measured in more
  rounds before it fails. Undoing one of these makes the check flaky.

- **Benchmark oracles** (`benches/support/` and the repository-root
  `benches/README.md`).
  - Every workload validates its result before Criterion starts timing, normally
    inside `bench_function` before `b.iter`. The existing exception is
    `rhs_query_product_*` in `query_bench.rs`, which checks inside the timed
    routine.
  - Expected values come from a model of the workload, never from recorded
    engine output.
  - `run().unwrap()` alone is not an oracle. Check `HaltReason::AgendaEmpty`,
    the exact `rules_fired` and quiescence.
- **Benchmark IDs are referenced elsewhere.** Criterion group and function IDs
  are hard-coded in `scripts/bench-thresholds.sh` and in
  `tools/ferric-tools/src/ferric_tools/perf/collect.py`. Renaming or regrouping
  breaks the threshold gate and perf comparison. A semantic change to a workload
  gets a new ID, so old timings are never compared against new ones.
- **Corpus runner comparison stays byte-exact** (`tests/compat_corpus/main.rs`).
  Each of these hides divergences:
  - trimming output;
  - sorting output;
  - widening diagnostic stripping;
  - adding diagnostic-offset prefixes without a CLIPS-verified code.

  Every gap must carry an issue link.

- **Corpus replay modes stay complete** (`tests/compat_corpus/main.rs`). Besides
  the normal run, every conforming case is replayed from a snapshot restored
  before the first firing, in every `SerializationFormat` (CBOR also before each
  of the first `RESTORED_FIRINGS` firings), and with rules loaded after reset,
  with and without a restore. Each of these hides snapshot and backfill
  regressions:
  - dropping a mode or a format;
  - lowering `RESTORED_FIRINGS`;
  - extending the late-rule any-order comparison to the other modes.

## Always check

- **New test files.** `BUILD.bazel` names every file in `tests/`, unlike in the
  runtime and CLI crates. One that it leaves out runs only with Cargo, not in CI.

- **Scaling-test count.** Adding or removing a scaling test updates the count
  ("twenty-four") in `AGENTS.md`, `docs/project-overview.md`,
  `site/src/content/docs/docs/architecture.md` and `site/src/pages/index.astro`,
  and the test lists in `AGENTS.md` and the architecture page.
- **Bench generators.** Changes to the waltz, manners, join, churn and negation
  generators are mirrored in `crates/ferric-rules-bench-gen/src/main.rs`. The
  inventory in the root `benches/README.md` must still match.
- **Bench oracles do not run on PRs.** `benchmarks.yml` is weekly, and CI only
  compiles and lints the benches on a PR. For bench changes, ask for
  `cargo bench -p ferric-rules --bench <name> -- --test`; `serialization_bench`
  also needs `--features serde`.
- **Semantic regressions.** Expectations in
  `tests/ferric_semantic_regressions.rs` are Ferric-authored. Changing one to
  match new behaviour needs CLIPS evidence or a documented divergence.
