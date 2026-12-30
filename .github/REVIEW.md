# Review instructions: `.github/` (CI workflows)

These checks add to the root `REVIEW.md` for changes under this directory. A
workflow bug rarely fails loudly. It usually turns into a check that passes
without testing anything, so the organizing rule here is: **a change that lets a
job succeed while skipping or weakening its check is Important.**

`ci.yml` runs Bazel, so most checks are targets and not steps. What decides which
targets run is in `tools/ci/` and `.bazelrc`; see `tools/REVIEW.md` and
`bazel/REVIEW.md`.

## Treat as Important

- **The required check.** `PR Compatibility Gate`, the `linux` job of `ci.yml`, is
  a required status check, enforced by a repository ruleset that matches it by
  name. Flag any of these:
  - renaming that job's `name:`;
  - adding `paths`, `paths-ignore` or extra branch filters to the `pull_request`
    trigger of `ci.yml`: without the job, every pull request waits forever;
  - an `if:` or a `needs:` on the job, because GitHub reports a skipped required
    job as success;
  - moving a check into another job. The ruleset does not name it, so a pull
    request can merge while it fails.
- **Steps of the required job.**
  - `Select targets`, `Build and test` and `Compare compatibility with the base`
    end with the exit status of the program that they run, and have no
    `continue-on-error`.
  - `Build and test` accepts exit status 4 of Bazel ("no tests") only when
    `MODE` is `some`. In a full run it means that all tests are gone.
  - It is skipped only for the mode `none`, and passes `--config=lint`, without
    which clippy and rustfmt do not run.
  - `Compare compatibility with the base` stops early unless the selection names
    `//...` or `//tests/compat:examples`, `:corpus` or `:plan`. Renaming one of
    these targets without that pattern skips the comparison.
  - `//bindings/swift:artifacts_test` is `manual`, so nothing runs it unless the
    step adds it to the selection.
  - `Test exactly what ships` runs on `main` with `--config=shipped`. No other step
    tests the release builds of the Node addon and the CLI, and the one of the Go
    library is otherwise tested only weekly, so it keeps every target of the full
    run.
  - `Scan for new advisories` is the one check that may fail without failing the
    job: advisories appear without a change here. A pull request that changes a
    lockfile or a manifest (`DEPENDENCIES` in `tools/ci/select_targets.py`) runs the
    same tests in `Build and test`, where they block.
  - A dispatched run reports the required check for the tip of its branch. An input
    that leaves out a test, or tests something else, would let a pull request merge
    untested.
- **Bazel's setup.** `.github/actions/setup-bazel` is the only place that
  configures Bazel for CI, and every job that starts Bazel uses it.
  - The `sysctl` allows user namespaces, and `unshare ... true` fails the job when
    they still do not work. Without them Bazel silently uses a sandbox that hides
    neither the network nor undeclared files.
  - `common --config=ci` has `--lockfile_mode=error`. Without it, a job resolves
    other versions than the ones in `MODULE.bazel.lock` and says nothing.
- **Caches.** `ci.yml` writes them only in runs on `main`. A pull request's own caches serve no other pull request and push
  main's out of the repository's 10 GB. A new `actions/cache/save` keeps that
  condition. `actions/cache` and `Swatinem/rust-cache` save too, so no workflow that
  runs on pull requests uses them.
  - `Drop unused cache entries` deletes what this run did not use, so it stays off
    in runs that do not cover all targets, and in the weekly run, where
    `--nocache_test_results` leaves test results untouched.
  - The evidence and the target hashes of a commit are stored under its SHA. A pull
    request reads those of its base commit and nothing older.
- **The weekly run** keeps `--nocache_test_results`. It is the only run that finds
  a test that has become flaky, depends on something undeclared, or needs new
  random inputs, such as the property tests of the Go binding.
- **Untrusted input.**
  - Flag `pull_request_target`, `workflow_run`, or secrets in any PR-triggered
    workflow. None exist today, and the only token used is `github.token` for
    the PR comment.
  - Checkouts in jobs that build a pull request keep `persist-credentials: false`.
  - Flag PR-controlled strings interpolated directly into `run:` (titles,
    bodies, branch names, `head_ref`). They go through `env:`, and SHA inputs
    are validated with a regex, as in `ci.yml`.
- **Permissions.**
  - Workflows default to `contents: read`.
  - A job-level `permissions:` block replaces the workflow-level block instead
    of merging with it, so a job that checks out code must list `contents: read`
    again.
  - Write scopes appear only on the `comment` job of `ci.yml`
    (`pull-requests: write`), in `site-publish.yml` (`pages`, `id-token`), and on
    the `propose` and `merge` jobs of `dependency-update.yml` (`actions`,
    `contents`, `pull-requests`). Flag a write scope anywhere else.
  - The `comment` job runs the pull request's own `scripts/compose-pr-comment.sh`
    with its write token, so it keeps the condition that the head branch is in this
    repository. Nothing else of the pull request runs there.
- **Unattended merges.** `dependency-update.yml` is the only workflow that
  merges. Flag any of these:
  - running an updater, a package manager or repository code in a job that holds
    its write token (the `refresh` job stays read-only);
  - widening the list of files its patch may change beyond the lockfiles, `go.mod`,
    `site/chromium.json` and `THIRD_PARTY_NOTICES.md`;
  - dropping a workflow from `CHECK_WORKFLOWS`, or accepting a conclusion other
    than `success`, a run on another commit, or a head commit by a person.
- **Path filters.** A workflow that checks something has none. `site-publish.yml`
  has one, because it checks nothing and publishes only what is in `site/`. A filter
  lists every file that the jobs read, the workflow included.
- **Pipelines without pipefail.** No workflow sets `shell:`, so `run:` steps use
  `bash -e {0}` without `pipefail`. A new pipeline whose left side is the real
  check (`bazel test ... | tee log`) passes even when the check fails.
- **Removed fixes.** Dropping `rm -rf target/criterion` between the base and
  head runs in `perf-compare.yml` brings back stale base estimates reported as
  head results.
- **Base-revision steps.** `Benchmark base` in `perf-compare.yml` runs on
  the base commit with only `tools/ferric-tools/` overlaid from the head. A crate
  name, CLI flag or file that exists only at head fails that step.

## Always check

- **CI description.** Adding, removing or renaming workflows, jobs or triggers
  updates the CI description in `docs/project-overview.md` §5 and every other
  document that describes the changed workflow:
  `docs/compatibility-assessment.md` and `bindings/go/CI_POLICY.md` (`ci.yml`),
  `docs/benchmark-policy.md` and `benches/PROTOCOL.md` (`benchmarks.yml`), and
  `docs/dependency-security-policy.md` (`dependency-policy.yml` and
  `dependency-update.yml`).
- **Pinned versions** move together:
  - the Rust version in `rust-toolchain.toml`, `bazel/rust.MODULE.bazel`, every
    workflow that uses Cargo and `docs/dependency-security-policy.md`;
  - the hyperfine version in `benchmarks.yml` and `bazel/containers.MODULE.bazel`.

  A mismatch that makes a check vacuous is Important. Versions that only Bazel
  uses are in `MODULE.bazel`, `bazel/*.MODULE.bazel` and
  `tools/multitool.lock.json`, and not in a workflow.

## Evidence required

- A finding that something is not tested shows that the target is not in
  `bazel query 'tests(//...)'`, or the change that `bazel-diff` would not connect
  with it.
- A fail-open finding shows the specific command whose non-zero exit no longer
  propagates. `|| true` alone is not enough: some of those steps are
  intentional, best-effort fallbacks.
- An injection finding names the trigger and who controls the field: a fork
  author, or a dispatcher with write access.
