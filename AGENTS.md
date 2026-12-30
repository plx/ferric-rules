# ferric-rules

`ferric-rules` is intended to be an *almost* drop-in replacement for the CLIPS rules engine.

It is written in Rust and has been designed for easy building and for easy embedding within other applications.

At this point we have a fully-functional prototype with all core functionality implemented and *apparently* working, and are continuing to focus on validation, polish, and performance.

## Building and testing

Bazel builds and tests everything, locally and in CI. `just setup` installs it; Bazel then fetches the compilers and tools.

- `just --list` shows the common tasks. The recipes are short wrappers, so use `bazel` directly for anything finer: `bazel test //crates/ferric-rules-runtime:shared_joins --test_arg=large_field --test_output=all`.
- `Cargo.toml` and `Cargo.lock` are the source of truth for Rust dependencies and lint levels. Bazel reads them, and `cargo build`, `cargo test` and `cargo clippy` work as usual.
- `BUILD.bazel` files are written by hand. The macros in `bazel/` find sources and most tests by themselves, but not all: see "Tests that Bazel does not run" in [`REVIEW.md`](REVIEW.md) when you add a test, a crate or a package.
- Clippy and rustfmt run only with `--config=lint`, which `just check` and CI use and a plain `bazel test` does not.
- Results are cached by their declared inputs, so a test that uses a file, an environment variable or the network has to declare it.

Please always run `just preflight-pr` before opening a PR or pushing code to update a PR—let's find-and-fix formatting and linter issues locally, rather than in CI.

## Benchmarking

**Performance numbers in commit messages and PR descriptions must come from release-profile Criterion runs: `just bench <name>` or `cargo bench`.** Never report timings from tests, smoke tests or other builds—these compile without all optimizations, and debug builds produce numbers 10–25x slower than release, which is what CI measures and what users experience.

`just bench join` runs `bazel run --config=release //crates/ferric-rules:join_bench -- --bench`. `cargo bench -p ferric-rules --bench join_bench` uses the same optimizations, including LTO. Without `--config=release`, Bazel does not.

When claiming performance improvements:
- Run the benchmark **before and after** the change, with the same command on the same machine.
- Quote the actual Criterion median values from the output, not theoretical estimates.
- Note the machine/environment if relevant (CI numbers may differ from local Apple Silicon results).

### Scaling regression checks

`just scaling-check` runs the twenty-four `#[ignore]` tests in `crates/ferric-rules/tests/scaling_tests.rs` (release mode), which assert asymptotic scaling behavior of core operations: join propagation, engine run, retraction cascade, churn lifecycle, alpha fanout, exists support assertion, indexed NCC completion, independent negative cleanup, dormant focus selection, template multislot join, sequence constant pruning, bound sequence joins, sequence negative admission, shared-parent NCC fanout, rule loading, facts that enter late rules, firing rules that share a join, rules that read different slots of a shared join, many facts of which one decides at a `not` or `exists`, retraction of facts that decide nothing, negation with two equalities, retraction that searches multifields, splits that a call rejects, and saving decisions. Each test measures at two input sizes (4x apart) and asserts the time ratio stays within bounds consistent with the expected complexity class. This catches full complexity-class regressions (e.g. O(N) → O(N²)) without relying on absolute timing thresholds.

## Repository hygiene

- Do not commit measurement dumps, evidence JSON, or audit/execution-record documents. Put numbers in the PR description; raw output belongs in CI artifacts or local scratch space.
- Do not write tests that assert the literal text of CI workflow YAML.
- Plans and work tracking live in GitHub issues, not in-repo plan documents. [`docs/history.md`](docs/history.md) is a short record of past phases; do not extend it into a status log.
