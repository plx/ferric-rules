# Benchmark Regression Policy

## Overview

Benchmark validation runs weekly (and on manual dispatch) in the `Benchmarks`
workflow (`.github/workflows/benchmarks.yml`), not on every pull request:

1. The smoke tests run every benchmark once, which checks its results.
2. The threshold check runs Criterion measurements and enforces absolute
   pass/fail thresholds for key workloads and selected microbenchmarks.

The threshold gate is implemented by `scripts/bench-thresholds.sh`.

## Threshold Definitions

Thresholds are evaluated against Criterion `median.point_estimate` (ns) from
`target/criterion/**/new/estimates.json`.

| Benchmark | Threshold (ns) | Rationale |
|---|---:|---|
| `waltz_100_junctions` | `10_000_000_000` | Section 14 target: Waltz <= 10s |
| `manners_64_guests` | `5_000_000_000` | Section 14 target: Manners 64 <= 5s |
| `engine_create` | `5_000_000` | Micro guardrail for lifecycle path |
| `load_and_run_simple` | `50_000_000` | Micro guardrail for end-to-end simple pipeline |
| `reset_run_retract_3` | `50_000_000` | Micro guardrail for retraction-sensitive path |
| `compile_template_rule` | `50_000_000` | Micro guardrail for parse/load hot path |

These thresholds are intentionally conservative to minimize CI flake while still
failing catastrophic regressions deterministically.

### Stress Benchmarks (no thresholds yet)

The following stress-test suites are run by the threshold check for data collection
but do not yet have enforced thresholds (pending baseline data):

| Suite | Benchmarks | Target subsystem |
|---|---|---|
| `join_bench` | `join_{3,5,7,9}_wide` | Beta network depth / token propagation |
| `churn_bench` | `churn_{100,500,2000,10000}_facts` | Fact assert/modify/retract volume |
| `negation_bench` | `negation_{50,200,1000,5000}_blockers` | Negative node blocker management |

These are designed to reveal superlinear scaling by comparing runtimes across sizes.
Thresholds will be added once baseline measurements are established.

## CI Integration

Both run weekly or on manual dispatch, never as a pull request check:

| Check | Command |
|-------|---------|
| Smoke tests | `bazel test` on the targets with the tag `bench-smoke` |
| Thresholds | `scripts/bench-thresholds.sh` |

The threshold check publishes:
- `target/bench-threshold-report.json`
- `target/bench-threshold-report.md`
- selected Criterion `new/estimates.json` artifacts

## Local Validation

Run the same threshold gate locally:

```sh
just bench-thresholds
```

For deeper analysis of intentional performance work, use baseline comparisons:

```sh
just bench engine --save-baseline before
just bench engine --baseline before
```

## Anti-Flake Guidance

- Treat sub-1% differences as noise unless repeated across runs.
- Run full local measurements at least twice before concluding a regression.
- Compare results only on like-for-like hardware/OS.
- Use the generated threshold report artifacts to review outliers before
  adjusting thresholds.

See `benches/PROTOCOL.md` for the execution protocol and environment guidance.
