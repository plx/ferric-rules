# Review instructions: `docker/clips-reference`

These checks add to the root `REVIEW.md` for changes under this directory. The
image is the pinned CLIPS 6.30 oracle that every compatibility claim rests on.
Its observation rules are in `docs/compatibility-assessment.md`, under
"Observation boundary".

## Treat as Important

- **Pinning.** The base image stays pinned by `@sha256`, and CLIPS by its exact
  Debian package version. Changing either is incomplete unless the same PR also
  updates all of these:
  - the `reference` block of `tests/examples/compat-semantic-policy.json`:
    base image, package version, and binary and library SHA-256 for both
    `linux/amd64` and `linux/arm64`;
  - the strict provenance parse in `scripts/clips-reference.sh`;
  - the matching constants in `tools/ferric-tools/src/ferric_tools/compat/`
    (`semantic_gate.py` and `run.py`).
- **Provenance record.** The `FERRIC-CLIPS-PROVENANCE` line keeps its exact
  field count and order. `ferric-clips-launcher.c` and
  `scripts/clips-reference.sh` must validate it identically.
- **Observer invariants** (`ferric-clips-observer.c`).
  - The nonce and authentication key are consumed before the CLIPS environment
    exists and are never visible to fixture code.
  - Authenticated (HMAC) records go to stderr.
  - Fixture text alone cannot forge a diagnostic or an authenticated record.
  - Capture adds no output of its own to the fixture's output.
- **Sandboxing.** Fixtures can only read the repository: the bind mount stays
  `:ro`, and `--file` / `--scenario` paths must resolve inside the repository
  and must not be symlinks.

## Always check

- **Protocol mirroring.** Observer protocol changes are mirrored in
  `crates/ferric-rules-cli/src/commands/compat_observe.rs` and in the
  ferric-tools oracle.
- **Test run.** The PR should show `just compat-observer-test` passing after a
  local `docker build`.
