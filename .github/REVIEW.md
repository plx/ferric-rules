# Review instructions: `.github/` (CI workflows)

These checks add to the root `REVIEW.md` for changes under this directory. A
workflow bug rarely fails loudly. It usually turns into a check that passes
without testing anything, so the organizing rule here is: **a change that lets
a job succeed while skipping or weakening its check is Important.**

## Treat as Important

- **The required check.** `PR Compatibility Gate` in `pr-assessment.yml` is a
  required status check, enforced by a repository ruleset that matches it by
  name. Flag any of these:
  - renaming that job's `name:`;
  - adding `paths`, `paths-ignore` or extra branch filters to
    `pr-assessment.yml`;
  - removing `if: always()` from the gate job (GitHub reports a skipped
    required job as success);
  - weakening `test "$COMPAT_RESULT" = success`;
  - adding `continue-on-error` to the compatibility job.
- **Untrusted input.**
  - Flag `pull_request_target`, `workflow_run`, or secrets in any PR-triggered
    workflow. None exist today, and the only token used is `github.token` for
    the PR comment.
  - Flag PR-controlled strings interpolated directly into `run:` (titles,
    bodies, branch names, `head_ref`). They go through `env:`, and SHA inputs
    are validated with a regex, as in `compat-compare.yml`.
- **Permissions.**
  - Workflows default to `contents: read`.
  - A job-level `permissions:` block replaces the workflow-level block instead
    of merging with it, so a job that checks out code must list
    `contents: read` again.
  - Write scopes belong only on the comment job (`pull-requests: write`) and in
    `site-publish.yml` (`pages`, `id-token`).
- **Path filters cover every input.** A path-filtered workflow lists every file
  its jobs read:
  - the scripts it invokes, and any scripts those scripts call;
  - `justfile` when a job runs a `just` recipe;
  - shared fixtures (for example `examples/embedding/**`);
  - `rust-toolchain.toml`;
  - `.gitattributes`, where line endings matter;
  - the workflow file itself.
- **Pipelines without pipefail.** No workflow sets `shell:`, so `run:` steps
  use `bash -e {0}` without `pipefail`. A new pipeline whose left side is the
  real check (`cargo test ... | tee log`, `just x | tail`) passes even when the
  check fails.
- **MSRV jobs** in `ci.yml`.
  - Removing `RUSTUP_TOOLCHAIN` silently runs the MSRV job on the pinned
    development toolchain, because `rust-toolchain.toml` takes precedence.
  - Each job keeps `--locked`, keeps both its default-features and
    `--all-features` runs, and keeps the split between 1.75 (workspace minus
    the Python crate) and 1.83 (the Python crate).
- **Removed fixes.** Dropping `rm -rf target/criterion` between the base and
  head runs in `perf-compare.yml` brings back stale base estimates reported as
  head results.

## Always check

- **CI description.** Adding, removing or renaming workflows, jobs or triggers
  updates the CI description in `docs/project-overview.md` §5.
- **Pinned versions** move together:
  - the Rust version in `rust-toolchain.toml`, every workflow's
    `RUST_TOOLCHAIN`, the other literal copies in workflows,
    `docs/dependency-security-policy.md` and `docker/bench-runner/Dockerfile`;
  - the nightly date used by the sanitizer jobs, and the defaults in the
    sanitizer harness scripts;
  - the golangci-lint version in `ci.yml` and the `justfile`;
  - the hyperfine version in `benchmarks.yml` and the bench-runner Dockerfile.

  A mismatch is a Nit unless it makes a check vacuous.
- **Python matrix.** The matrix in `ci.yml` lists every CPython minor allowed by
  the Python crate's `requires-python`.

## Evidence required

- A path-filter finding names the file and line where the job reads the
  uncovered path.
- A fail-open finding shows the specific command whose non-zero exit no longer
  propagates. `|| true` alone is not enough: some of those steps are
  intentional, best-effort fallbacks.
- An injection finding names the trigger and who controls the field: a fork
  author, or a dispatcher with write access.
