# Review instructions: `docker/clips-reference`

These checks add to the root `REVIEW.md` for changes under this directory. It
builds the pinned CLIPS 6.30 oracle that every compatibility claim rests on, twice
from the same files: `:runtime`, which `//tests/compat` starts without a container,
and `:image`. Its observation rules are in `docs/compatibility-assessment.md`,
under "Observation boundary".

## Treat as Important

- **Pinning.** `bazel/containers.MODULE.bazel` keeps the base image pinned by
  digest, and every Debian package by its exact version and the SHA-256 of both
  architectures. Changing one is incomplete unless the same PR also updates all of
  these:
  - with the base image, the `debian_libc6` package: the native runtime uses its
    loader and C library, and `runtime_matches_image_test` fails when they are not
    the ones in the image;
  - the `reference` block of `tests/examples/compat-semantic-policy.json`: base
    image, package version, and binary and library SHA-256 for both
    `linux/amd64` and `linux/arm64`;
  - for a CLIPS version change, or a base other than `debian:bookworm-slim`,
    the version in `BUILD.bazel` and `structure.yaml`, the strict provenance parse
    in `tools/ferric-tools/src/ferric_tools/compat/reference.py` and the constants
    in `semantic_gate.py` there, with their tests. These accept any bookworm-slim
    digest.
- **Provenance record.** The `FERRIC-CLIPS-PROVENANCE` line keeps its exact
  field count and order. `write_provenance.py` measures the files and writes it,
  and `compat/reference.py` parses it strictly, so the two change together.
  `ferric-clips-launcher.c` only checks the `FERRIC-CLIPS-PROVENANCE|1|` prefix, a
  size under 1024 bytes, and a single LF-terminated line without control
  characters; keep those checks.
- **Observer invariants** (`ferric-clips-observer.c`).
  - The nonce and authentication key are consumed before the CLIPS environment
    exists and are never visible to fixture code.
  - Authenticated (HMAC) records go to stderr.
  - Fixture text alone cannot forge a diagnostic or an authenticated record.
  - Capture adds no output of its own to the fixture's output.
- **Sandboxing.** Fixtures cannot change any file. In the container Docker sees to
  that, and without it `ferric-clips-confine.c`. That program must start every
  other one, handle every write access that Landlock knows, and fail on a kernel
  without Landlock. It does not block the network: the evidence actions
  of `//tests/compat` do, and `bazel run` does not. In the observer,
  `resolve_regular_repository_file` rejects symlinks, non-regular files and paths
  that resolve outside the workspace, and `valid_source_path` keeps scenario
  sources under `tests/examples/` with no `.` or `..` segments. The workspace is
  `/workspace` unless the caller, never a fixture, passes `--repository-root`. How
  each runtime confines a program is in `compat/reference.py`; see
  `tools/ferric-tools/REVIEW.md`. Without the container, a fixture can read files
  of the host, so nothing secret may be in a file or an argument list.
- **One set of files.** What the image gains or loses, `clips_runtime` does too,
  and `runtime_matches_image_test` compares it. Only the two programs that start
  the others differ: `ferric-clips-launcher` and `ferric-clips-confine`.
- **Nothing from the host.** The observer initializes libcrypto without the
  host's OpenSSL configuration, which the image does not have.

## Always check

- **Protocol mirroring.** Observer protocol changes are mirrored in
  `crates/ferric-rules-cli/src/commands/compat_observe.rs` and in
  `tools/ferric-tools/src/ferric_tools/compat/`: `clips_oracle.py` parses and
  authenticates the observer's records, and `oracle.py` renders the scenario
  plan and holds its size limits.
- **Test run.** For a change to the image, the PR should show
  `bazel test //tools/ferric-tools:test_clips_reference_container` passing with a
  Docker daemon. All other tests of this directory run in CI.
