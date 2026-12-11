# Review instructions: `docker/clips-reference`

These checks add to the root `REVIEW.md` for changes under this directory. The
image is the pinned CLIPS 6.30 oracle that every compatibility claim rests on.
Its observation rules are in `docs/compatibility-assessment.md`, under
"Observation boundary".

## Treat as Important

- **Pinning.** The base image stays pinned by `@sha256`, and CLIPS by its exact
  Debian package version. Changing either is incomplete unless the same PR also
  updates all of these:
  - the `reference` block of `tests/examples/compat-semantic-policy.json`: base
    image, package version, and binary and library SHA-256 for both
    `linux/amd64` and `linux/arm64`;
  - for a package version change, or a base other than `debian:bookworm-slim`,
    the strict provenance parse in `scripts/clips-reference.sh` and the
    constants in `tools/ferric-tools/src/ferric_tools/compat/`
    (`semantic_gate.py` and `run.py`) with their tests. These accept any
    bookworm-slim digest, so a digest-only bump changes just the `Dockerfile`
    and the policy.
- **Provenance record.** The `FERRIC-CLIPS-PROVENANCE` line keeps its exact
  field count and order. The `Dockerfile` writes it and
  `scripts/clips-reference.sh` parses it strictly (seven `|` separators and
  fixed constants), so the two change together. `ferric-clips-launcher.c` only
  checks the `FERRIC-CLIPS-PROVENANCE|1|` prefix, a size under 1024 bytes, and a
  single LF-terminated line without control characters; keep those checks.
- **Observer invariants** (`ferric-clips-observer.c`).
  - The nonce and authentication key are consumed before the CLIPS environment
    exists and are never visible to fixture code.
  - Authenticated (HMAC) records go to stderr.
  - Fixture text alone cannot forge a diagnostic or an authenticated record.
  - Capture adds no output of its own to the fixture's output.
- **Sandboxing.** Fixtures can only read the repository. In the observer,
  `resolve_regular_repository_file` rejects symlinks, non-regular files and
  paths that resolve outside `/workspace`, and `valid_source_path` keeps
  scenario sources under `tests/examples/` with no `.` or `..` segments. The
  `:ro` bind mount and the `--file` / `--scenario` checks live in
  `scripts/clips-reference.sh`.

## Always check

- **Protocol mirroring.** Observer protocol changes are mirrored in
  `crates/ferric-rules-cli/src/commands/compat_observe.rs` and in
  `tools/ferric-tools/src/ferric_tools/compat/`: `clips_oracle.py` parses and
  authenticates the observer's records, and `oracle.py` renders the scenario
  plan and holds its size limits.
- **Test run.** The PR should show `just compat-observer-test` passing after a
  local `docker build`.
