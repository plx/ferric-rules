# Benchmark Measurement Protocol

## Execution Commands

### Full benchmark run
```sh
cargo bench -p ferric-rules
```

### Smoke test (CI/quick validation)
```sh
cargo bench -p ferric-rules -- --test
```

### No-plot run (CI-friendly, suppresses HTML report generation)
```sh
cargo bench -p ferric-rules --bench engine_bench -- --noplot
cargo bench -p ferric-rules --bench waltz_bench -- --noplot
cargo bench -p ferric-rules --bench manners_bench -- --noplot
```

### Paired comparisons for selected workloads

The manual **Perf Compare** workflow accepts two full commit SHAs and a
`workload_set`. Use `audit-reset` for the 100- and 1,000-item lifecycle phases
and the 200-sensor exists control. Use `audit-matches` for parent walks, joins,
Manners, Waltz, a result query and lifecycle controls. Use `audit-withdrawal`
for churn, negation, Manners, cascades and the gate withdrawal controls.
Use `audit-agenda` for all four strategies, dormant focus, Manners, token
cancellation and long recency lists. The `audit-buckets` comparison adds
one, two and 1,024 priorities, churn and a 1,000-item lifecycle breakdown.
Use `audit-expressions` to compare the first and repeated calls, full
cycles and control frames described in [the benchmark guide](README.md#evaluator-control-frames).
Use `audit-queries` for the outer-member product, the existing expression
queries, the rule action product and host inspection controls described in
[the query workloads](README.md#shared-value-and-query-workloads).
`audit-counts` adds the 10,000-row count and address controls at different
selectivities, including the first call and cold load.
`audit-equality` extends `audit-queries` with a size sweep of existential
equality joins, first, second and last tuple matches and two adjacent
matches on opposite sides of the temporary table build.
`audit-index` compares repeated equality lookups at three selectivities,
including the second call, changing facts, query batches and full cold
cycles. It also runs the original scans, address results, churn and
unqueried lifecycle controls.
Use `audit-siblings` for the [request controls](README.md#manners_bench),
Manners, conflict strategies and churn. Keep the [sibling diagnostics](README.md#sibling-matches-and-live-bytes)
in a separate process from the paired measurements. Use
`audit-alternatives` to include the 3-, 9- and 21-layer joins and the
nested multifield join as controls for changes to sibling matches.

Use `audit-stack` to compare a sequence of changes against one baseline.
The report separates the 36 workloads named in the original comparisons
and the 128-guest Manners case from 29 additional controls. The controls
cover smaller inputs, callable load and first calls, method selection and
individual lifecycle phases. Keep the two groups separate when counting
wins. The exact Criterion IDs are in `STACK_REFERENCE` and `STACK_CONTROLS`
in [the audit script](../scripts/bench-audit.py). This compares two Ferric
revisions. A claim about native CLIPS needs a separate run with equivalent
inputs and timing boundaries.

The historical `audit-pilot` and `audit-decision` suites reproduce the
[expression interpreter experiment](../docs/project-overview.md#expression-execution).
Use a head revision containing the complete pilot. The current runtime no
longer includes that executor. The runner refuses a head without it.

- `audit-pilot` passes `--cfg ferric_expression_pilot` to both builds.
  Revisions before the experiment ignore that setting. This suite adds
  warm single calls, the taken branch, shorter named loops and an unnamed
  loop to the ordinary expression selection.
- `audit-decision` enables the pilot only on the head. It also covers the
  [invocation sweep and restore windows](README.md#expression-invocation-sweep).
  It records both `base_rustflags` and `rustflags`. Leave
  `CARGO_ENCODED_RUSTFLAGS` unset and start without the pilot flag.

To compare the two builds of the same source, use the last pilot commit
with the full sweep and entry-count tests. The script uses separate build
directories. Each command below runs from the repository root.

```sh
revision=6a95632d45f4de601e9a4d9b79aff89cb4509a59
python3 scripts/bench-audit.py "$revision" "$revision" audit-decision /tmp/ferric-decision
```

To check actual execution counts on this revision, run
`cargo test -p ferric-rules-runtime --features serde --lib expression_parity`
in a checkout of that commit. Tracing always uses the tree.

To run locally, use
`python3 scripts/bench-audit.py BASE_SHA HEAD_SHA audit-matches OUTPUT_DIR`
with Python 3.11 or newer and an output directory outside the repository.

These suites overlay the head benchmark sources on both revisions, build both
and check all selected workloads before timing. The runner measures base then
head, followed by head then base. The output includes the settings, both
rounds of medians in nanoseconds and the raw Criterion estimates. Missing or
extra workloads fail the comparison. To repeat a close result, append
`-long` to one of these selections, for example `audit-withdrawal-long`.
This uses a 2-second warmup, a 6-second measurement target, 40 samples and
50,000 resamples. Per-group sample counts still take precedence.

## Criterion Configuration

Criterion defaults are used unless overridden per-benchmark:

- **Warmup:** 3 seconds
- **Measurement time:** 5 seconds
- **Sample size:** 100 samples
- **Noise threshold:** 0.01 (1%)

Each benchmark is sampled separately; a full suite can take many minutes. Use
explicit filters and identical settings for a bounded before/after comparison.

## Environment Guidance

### Local development

1. Close unnecessary applications to reduce background CPU contention.
2. Plug in power (laptops may throttle on battery).
3. Avoid running on initial build — let the system settle after compilation.
4. Run the benchmark suite 2-3 times; trust the median, not any single run.

### CI environments

1. Pin to a specific runner type if available (avoid shared/burstable runners).
2. Use `--noplot` to skip HTML report generation (faster, no gnuplot dependency).
3. Use `--test` mode for smoke checks (verifies benchmarks compile and execute,
   does not measure performance).
4. For regression detection, compare baseline JSON files rather than raw timing
   (Criterion supports `--save-baseline` and `--baseline` flags), and run the
   threshold gate script used by CI.

## Anti-Flake Recommendations

- **Do not** interpret sub-1% changes as meaningful — they are likely noise.
- **Do** run benchmarks at least twice before reporting regressions.
- **Do** report `median.point_estimate` from each run's
  `target/criterion/<name>/new/estimates.json`, including units and deltas. The
  slope or mean printed in Criterion's summary is not the median.
- **Do not** mix benchmark runs across different hardware or OS versions.
- **Do** document the hardware/environment when publishing baseline numbers.

## Baseline Capture

Record both exact revisions, compiler/features/profile, workload inputs, sampling
settings, and hardware. Validate the same workload oracles on both revisions
before timing, and stop competing builds or workers during measurements. Preserve
logs and Criterion estimates for each run. Repeat a decision-changing comparison
with alternating baseline/candidate runs, and report instability rather than
selecting a favorable run. See [the workload notes](README.md) for invalid
historical comparisons discovered by correctness oracles.

To save a named baseline for comparison:

```sh
cargo bench -p ferric-rules --bench engine_bench -- --save-baseline phase6-start
```

To compare against a saved baseline:

```sh
cargo bench -p ferric-rules --bench engine_bench -- --baseline phase6-start
```

## Output Artifacts

| Artifact | Location |
|----------|----------|
| HTML reports | `target/criterion/report/index.html` |
| Per-benchmark data | `target/criterion/<name>/` |
| Baseline JSON | `target/criterion/<name>/new/estimates.json` |

## CI Integration

The weekly `Benchmarks` workflow (`.github/workflows/benchmarks.yml`, also
manually dispatchable) runs:
- `bench-smoke`: `cargo bench -p ferric-rules -- --test`
- `bench-thresholds`: `./scripts/bench-thresholds.sh`
- `bench-compare`: `./scripts/bench-compare.sh --quick`

The threshold job publishes `target/bench-threshold-report.json` and
`target/bench-threshold-report.md` artifacts, plus selected Criterion estimate
JSON files. See `docs/benchmark-policy.md` for threshold values and policy.

## Comparative Benchmarks (ferric vs. CLIPS)

The comparative benchmark suite measures ferric against stock CLIPS on identical
workloads using the **hyperfine subtraction method**.

### Phases Measured

Three progressively-more-complete commands are timed per engine per workload:

| Phase | Stdin to engine | Measures |
|-------|----------------|----------|
| A | `(exit)` | Launch only |
| B | `(load "w.clp") (exit)` | Launch + Load |
| C | `(load "w.clp") (reset) (run) (exit)` | Launch + Load + Eval |

Derived phase times: `load ≈ median(B) − median(A)`, `eval ≈ median(C) − median(B)`.

### Workloads

Generated by `ferric-rules-bench-gen` using the same simplified waltz/manners logic as
the Criterion benchmarks.  All `.clp` files use only syntax both engines support.

### Running Locally

```sh
# Prerequisites: hyperfine, clips, jq
./scripts/bench-compare.sh            # full run (all workloads, 10 runs)
./scripts/bench-compare.sh --quick    # CI mode (small workloads, 3 runs)
./scripts/bench-compare.sh --docker --quick    # macOS: runs inside container; needs docker and bazel
```

### Output

| Artifact | Location |
|----------|----------|
| JSON report | `target/bench-compare/report.json` |
| Markdown report | `target/bench-compare/report.md` |
| Per-phase hyperfine data | `target/bench-compare/<engine>-<workload>-phase<X>.json` |
| Peak memory data | `target/bench-compare/memory.txt` |

### Interpreting Results

Ratios are `ferric / clips` — values above 1.0 mean ferric is slower or uses more
memory.  Derived phase times (load, eval) are computed by subtracting medians, so
they carry higher variance than direct measurements.  For authoritative per-phase
ferric timing, prefer the Criterion benchmark data.
