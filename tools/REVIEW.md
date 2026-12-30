# Review instructions: `tools/`

These checks add to the root `REVIEW.md` for changes under this directory, mostly
to `tools/ci/`, which decides what a CI run tests, and `tools/dependency-policy/`,
the advisory and license checks. `tools/ferric-tools/` has its own file, and the
rules for `tools/bindings-conformance-adapter/` are in the root file. As in
`.github/`, the typical failure is a check that passes without testing anything.

## Treat as Important

- **Every doubt selects everything.** `select_targets.py` answers `//...` when it
  has no base, when the checkout has local changes and when any command fails. Flag a
  new way to reach `some` or `none`, such as an exception that is caught inside.
- **`FULL_RUN` is complete.** `bazel-diff` compares the target graph, which has no
  toolchains and no flags. A file that changes how targets are built without being in
  that graph has to be in the list: one that `.bazelrc` names, one that a
  `MODULE.bazel` segment reads, one with the version of a compiler.
- **`--noimplicit_deps` and `defaulted_labels` belong together.** The first hides the
  default values of rule attributes from `bazel-diff`, and the second finds the ones
  that are targets of this repository.
- **Selected but `manual`.** The selection leaves out `manual` targets, because
  naming one would run it. A check that has to run is not `manual`, or `ci.yml`
  names it.
- **`compare_compat.sh`** fails when the base has no complete evidence. It accepts
  only one base without evidence, a commit without `tests/compat/BUILD.bazel`.
- **Advisory tests are never cached.** They keep the tag `external`; without it Bazel
  reuses the answer of an earlier day. By the tag `advisories`, `ci.yml` keeps them
  from blocking a pull request that changes no dependency. The checks of licenses, bans, sources and
  notices depend only on the lockfile and do not need it.
- **The scanners' strictness.** Flag a loosened `npm audit --audit-level=info`
  (with `dev`, `optional` and `peer` dependencies), `pip-audit --strict`, or
  `--all-groups --all-extras` of `uv export`, and a missing `--locked` or `--fail` in
  `cargo_policy.py`. Its notices test only compares; `--write` alone changes the
  file.

## Always check

- **A new lockfile** gets a test in `tools/dependency-policy/BUILD.bazel`
  (`npm_audit_test` or `uv_project_tests`), a place in the `advisories` suite and in
  `scripts/update-dependencies.sh`, and a row in
  `docs/dependency-security-policy.md`. Nothing reports a lockfile that no scanner
  reads.
- **The runner's Python.** CI starts the programs of `tools/ci/` before Bazel, so
  they use only the standard library.
- **Tests.** A change to the selection comes with a case in `select_targets_test.py`.
- **`multitool.lock.json`** pins each program by its SHA-256 for every platform that
  we build on. Take the hashes from the release's own list where there is one.

## Evidence required

- A finding that the selection misses a target names the changed file and the target,
  and says why neither the graph nor `FULL_RUN` connects them.
