# Review instructions: `crates/ferric-rules-cli`

These checks add to the root `REVIEW.md` for changes under this directory,
including `tests/`. The CLI's user-facing contract is
`docs/compatibility.md` §16.14 and its "Command-line evaluation and inspection"
section.

## Treat as Important

- **Exit codes.** 0 means success, 1 a load, runtime or I/O error, and 2 a
  usage error (from clap). `tests/cli_integration.rs` holds the contract tests.
  Flag a `ferric run` that returns 0 after an error, or a non-usage failure that
  exits 2.
- **Stream discipline.**
  - Engine output goes to stdout. Host diagnostics go to stderr.
  - `snapshot -o -` writes binary to stdout, so any stdout print on that path
    corrupts the snapshot.
  - With `--json`, every stderr line is exactly one JSON object with `command`,
    `level`, `kind` and `message`, emitted through the `common::emit_*`
    helpers. A bare `eprintln!` on a `run` / `check` / `snapshot` path breaks
    machine consumers.
  - Documented JSON fields are never removed or repurposed.
- **Drain and ordering.**
  - Load, reset and run each start a fresh action-diagnostics buffer, so
    session code drains around every engine call. `ferric snapshot` emits after
    load and again after reset.
  - Pending output is flushed before blocking on stdin.
  - A missing drain loses warnings or reorders output.
- **`ferric run` semantics.**
  - The whole file is parsed before anything executes.
  - Piped stdin is read lazily, one line per `read` / `readline`, never drained
    up front.
  - A construct-only file gets an implicit reset and run; a script does not.
  - Source is limited to `MAX_SOURCE_BYTES` and must be valid UTF-8.
- **Per-form complexity.** Forms use `SourceForm` line and column with
  `load_str_at` / `eval_str_at`. Rebuilding the preceding source for each form
  made the CLI O(N²) once.
- **Inspection output.** The text of `(facts)`, `(rules)` and `(agenda)` (`f-N`
  rows, tallies) must match the pinned CLIPS 6.30 reference.

## Always check

- **Serde-gated code is not tested by CI.** This covers the `snapshot`
  subcommand, `repl --snapshot` and `tests/snapshots.rs` (which is
  `#![cfg(feature = "serde")]` and runs zero tests without it). CI's workspace
  test and clippy runs do not enable this crate's `serde` feature. For changes
  there, ask for `cargo test -p ferric-rules-cli --features serde` and clippy
  with that feature.
- **`compat-observe` JSON.** It carries `SCHEMA_VERSION` and
  `DIAGNOSTIC_TAXONOMY_VERSION`. It is parsed by
  `tools/ferric-tools/src/ferric_tools/compat/projection.py` and mirrors the
  CLIPS observer in `docker/clips-reference/`. A field change bumps the version
  and updates both of those.
- **Docs and help.** A behaviour change updates `docs/compatibility.md`
  (§16.14 and the CLI section), the REPL help text and the module docs in
  `src/repl/`.
- **REPL tests and benchmarks.**
  - Tests that pipe into the REPL clear `TERM` and `HOME`.
  - `tests/fixtures/cli/check_invalid.clp` must stay a load error, because the
    exit-code tests depend on it.
  - `scripts/bench-compare.sh` pipes `(load ...)` and `(exit)` into
    `ferric repl`, so changes to REPL startup and stdin handling affect the
    comparative benchmarks.
