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
  `returncode` explicitly (as `ffi-header.py` does for `cargo check`). Only
  cleanup may ignore failures.
- **`dependency-check.sh`.**
  - It accumulates `status` so that every scanner runs, and any scanner or
    export failure must still produce a non-zero exit.
  - `npm audit --audit-level=info` and `pip-audit --strict` must not be
    loosened.
- **`license-notices.sh`.** It keeps the exact cargo-about version check,
  `--locked --offline --fail`, and the `diff` in `check` mode.
- **`compose-pr-comment.sh`.** It posts the comment body from a file and stays
  under its byte cap, which is below GitHub's comment size limit.
- **`ffi-header.py`.** `check` compares without writing. Only `generate` writes,
  and it updates the canonical header and the Go copy together.
- **Sanitizer and panic harnesses** (`ffi-*-harness.sh`). They keep failing on
  any sanitizer report and keep their test selection; the panic harness keeps
  building both `ffi-dev` and `ffi-release`. A test missing from a harness's
  list silently loses coverage.
- **Sanitizers actually applied.** `ffi-c-harness.sh` falls back to an
  unsanitized build unless `FERRIC_REQUIRE_SANITIZERS=1`, which `ci.yml` sets.
  The TSan and Go ASan harnesses exit 1 unless `nm -u` finds `__tsan_` or
  `__asan_` symbols in the Rust static library. Removing any of these guards
  lets a harness pass without sanitizing anything.
- **`build-swift.sh` drift guards.** It runs `ffi-header.py check` before it
  consumes the header, and `cmp`s `examples/embedding/launch-selection.clp`
  against `bindings/swift/Tests/FerricTests/Fixtures/launch.clp`. Removing
  either lets the Swift build use a stale header or fixture. These rules live
  here because `bindings/swift/REVIEW.md` does not apply to script changes.
- **`clips-reference.sh` sandbox.**
  - The repository bind mount stays `:ro`.
  - `--file` / `--scenario` inputs must resolve inside the repository and must
    not be symlinks.
  - The `FERRIC-CLIPS-PROVENANCE` parse stays strict, and in step with
    `docker/clips-reference/` and the pinned constants in
    `tools/ferric-tools/src/ferric_tools/compat/`.

  Fixture code runs inside this container, so loosening any of these widens what
  an untrusted fixture can reach or forge.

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
  release) and any tool version named in harness or model headers.
- **Tests.** `bench-audit.py`, `compose-pr-comment.sh` and `corpus-evidence.sh`
  have pytest coverage in `tools/ferric-tools/tests/`, and a behaviour change
  updates those tests.
- **Script inputs and CI.** Path-filtered workflows must list the scripts their
  jobs call. A new script dependency may need a trigger update in
  `.github/workflows/`.

## Evidence required

- A fail-open finding shows the specific command whose failure no longer reaches
  the exit status.
