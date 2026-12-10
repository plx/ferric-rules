# Review instructions: `crates/ferric-rules` (facade, tests, benches)

These checks add to the root `REVIEW.md` for changes under this directory. That
includes `tests/` (the compatibility-corpus runner, the scaling tests and the
semantic regressions) and `benches/` (the Criterion suites).

## Treat as Important

- **Facade paths are public API.** The facade re-exports `core`, `parser` and
  `runtime`, and forwards the `serde` and `tracing` features. Every guide
  example and binding uses these paths, so renaming or removing one breaks the
  API.
- **Scaling tests keep their teeth** (`tests/scaling_tests.rs`). Each test
  measures two input sizes 4x apart and asserts a time ratio of at most 8.0,
  between linear (~4) and quadratic (~16). Each of these silently disables the
  check:
  - raising a bound toward 16;
  - shrinking the size ratio;
  - cutting warmup or sample counts;
  - moving O(N) setup into the timed closure.

  Treat them as Important unless the PR justifies the change with release
  measurements. Each test also asserts that its workload actually ran (rules
  fired, halt reason, fact count), so a fast failure cannot pass. Keep those
  assertions.
- **Benchmark oracles** (`benches/support/`, `benches/README.md`).
  - Every workload validates its result inside `bench_function`, before
    `b.iter`.
  - Expected values come from a model of the workload, never from recorded
    engine output.
  - `run().unwrap()` alone is not an oracle. Check `HaltReason::AgendaEmpty`,
    the exact `rules_fired` and quiescence.
- **Benchmark IDs are referenced elsewhere.** Criterion group and function IDs
  are hard-coded in `scripts/bench-thresholds.sh` and in
  `tools/ferric-tools/src/ferric_tools/perf/collect.py`. Renaming or regrouping
  breaks the threshold gate and perf comparison. A semantic change to a
  workload gets a new ID, so old timings are never compared against new ones.
- **Corpus runner comparison stays byte-exact**
  (`tests/compat_corpus/main.rs`). Each of these hides divergences:
  - trimming output;
  - sorting output;
  - widening diagnostic stripping;
  - adding diagnostic-offset prefixes without a CLIPS-verified code.

  Every gap must carry an issue link.

## Always check

- **Scaling-test count.** Adding or removing a scaling test updates the count
  ("fourteen") and the list in `AGENTS.md`, `docs/project-overview.md` and the
  site's architecture page.
- **Bench generators.** Changes to the waltz, manners, join, churn and negation
  generators are mirrored in `crates/ferric-rules-bench-gen/src/main.rs`. The
  inventory in `benches/README.md` must still match.
- **Bench oracles do not run on PRs.** `benchmarks.yml` is weekly, and
  `cargo test` does not run `[[bench]]` targets. For bench changes, ask for
  `cargo bench -p ferric-rules --bench <name> -- --test`;
  `serialization_bench` also needs `--features serde`.
- **Semantic regressions.** Expectations in
  `tests/ferric_semantic_regressions.rs` are Ferric-authored. Changing one to
  match new behaviour needs CLIPS evidence or a documented divergence.
