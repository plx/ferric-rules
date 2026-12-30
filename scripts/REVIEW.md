# Review instructions: `scripts/`

These checks add to the root `REVIEW.md` for changes under this directory. Most
of these scripts back a `just` recipe or a CI job. Their typical failure is not
a crash but a false success, so: **a change that lets a script exit 0 without
doing its job is Important.**

## Treat as Important

- **`set -euo pipefail`.** Every `scripts/*.sh` starts with it. Flag a new
  script without it.
- **Constructs that hide an exit status:**
  - process substitution `< <(cmd)`;
  - `local x=$(cmd)`;
  - `$(cmd)` used as a command argument or test operand, such as
    `echo "$(cmd | tail)"` (a plain `x=$(cmd | tail)` assignment still fails
    under `pipefail`);
  - `set +e` regions that never inspect the exit status or output afterwards.
- **Vacuous success.** A runner that selects work must fail when nothing was
  selected or measured. Existing examples:
  - `verify-kani.sh` exits 1 when no harness matches, or when discovery or
    codegen fails, or when a cover goes unsatisfied;
  - `bench-thresholds.sh` counts a missing `estimates.json` as a failure;
  - `bench-audit.py` raises when there are no measurements.
- **`verify-kani.sh` coverage.** A crate that has harnesses but is missing from
  the script's crate and build tables never runs. `profile_for` assigns flags by
  harness path, so a new harness can silently inherit `--no-overflow-checks`.
- **`bench-audit.py` invariants.** Each of these makes base-vs-head deltas
  meaningless if removed:
  - full 40-hex SHAs;
  - identical release and bench profiles for base and head;
  - head bench sources overlaid on both trees;
  - identical workload key sets.
- **Python `subprocess` calls** use `check=True` or `check_output`, or test
  `returncode` explicitly. Only cleanup may ignore failures.
- **`compose-pr-comment.sh`.** It posts the comment body from a file and stays
  under its byte cap, which is below GitHub's comment size limit.
- **`update-dependencies.sh`** runs unattended every week.
  - `cargo update` keeps the fallback for incompatible Rust versions, or a
    dependency raises the MSRV.
  - A Go module that needs a newer Go fails the script. It must not raise the `go`
    directive, which is the oldest Go that we support.
  - Every Bazel command passes `--lockfile_mode=update`. CI's default, `error`, would
    stop at the first changed lockfile, and the last command has to leave a complete
    `MODULE.bazel.lock`.
  - Each file that it can change is in the list of allowed files in
    `dependency-update.yml`.
- **`build-swift.sh`** `cmp`s `examples/embedding/launch-selection.clp` against
  `bindings/swift/Tests/FerricTests/Fixtures/launch.clp`. Without that, the Swift
  tests can use a stale fixture.

## Always check

- **Renamed benchmarks.** Renaming a Criterion ID updates `bench-thresholds.sh`,
  the tables in `docs/benchmark-policy.md`, and the `BENCHMARKS` registry and
  `SUITES` filters in `tools/ferric-tools/src/ferric_tools/perf/collect.py`.
  Renaming a bench target also updates the `SUITES` table in `bench-audit.py`.
  Breakage would otherwise surface only in the weekly or manual runs.
- **New in-tree output** directories get a `.gitignore` entry.
- **Verification tool pins.** Bumping `KANI_VERSION`, `VERUS_RELEASE` or
  `VERUS_RUST_TOOLCHAIN` in `install-verification-tools.sh` updates the
  trusted-base wording in `docs/verification.md` ("Kani 0.68", the Verus
  release) and any tool version named in harness or model headers. The Verus
  release and its Rust version are also in `bazel/checks.MODULE.bazel`.
- **Tests.** `bench-audit.py` and `compose-pr-comment.sh` have pytest coverage in
  `tools/ferric-tools/tests/`, and a behaviour change updates those tests.
- **Script inputs and Bazel.** Bazel tests use `npm-command.mjs`,
  `test-node-package-artifact.mjs`, `bench-audit.py` and `compose-pr-comment.sh`. A
  file that one of them starts to read is added to the target in `BUILD.bazel`.
  Nothing tests the other scripts.

## Evidence required

- A fail-open finding shows the specific command whose failure no longer reaches
  the exit status.
