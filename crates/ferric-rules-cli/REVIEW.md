# Review instructions: `crates/ferric-rules-cli`

These checks add to the root `REVIEW.md` for changes under this directory,
including `tests/`. The CLI's user-facing contract is `docs/compatibility.md`
§16.14 and its "Command-line evaluation and inspection" section.

## Treat as Important

- **Exit codes.** 0 means success, 1 a load, runtime or I/O error, and 2 a usage
  error (from clap). A program's own `(exit status)` can set any status.
  `tests/cli_integration.rs` holds the contract tests. Flag a `ferric run` that
  returns 0 after an error, or a non-usage failure that exits 2.
- **Stream discipline.**
  - Engine output goes to stdout. Host diagnostics go to stderr.
  - `snapshot -o -` writes binary to stdout, so any stdout print on that path
    corrupts the snapshot.
  - With `--json`, every diagnostic is exactly one JSON object on one stderr
    line, with `command`, `level`, `kind` and `message`, emitted through the
    `common::emit_*` helpers. A new bare `eprintln!` on a `run` / `check` /
    `snapshot` path breaks machine consumers. `snapshot`'s "Wrote N bytes"
    confirmation is an existing plain-text line, which `tests/snapshots.rs`
    filters out.
  - Documented JSON fields are never removed or repurposed.
- **Drain and ordering.**
  - Reset and run clear the engine's action-diagnostics buffer, but load appends
    to it, so session code drains and clears after every engine call.
    `ferric snapshot` emits after load, before reset clears the buffer, and
    again after reset.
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
- **Echo.** The REPL echoes non-void results and prints `TRUE` after
  `(load ...)`. `ferric run` scripts never echo (`dispatch(command, false)` in
  `run.rs`). Changing the `echo` flag on either path changes stdout that
  `docs/compatibility.md` documents.

## Always check

- **Features and tests.** The Bazel tests run the program with `serde`, so they cover
  the `snapshot` subcommand and `repl --snapshot`. `tests/snapshots.rs` has zero
  tests without it, as in a plain `cargo test`. No test runs `ferric_bare`, which
  ships, except the compatibility gate on `main`. The `trace-chrome` feature is only
  compiled, by the MSRV test, and never linted; ask for
  `cargo clippy -p ferric-rules-cli --all-targets --features tracing -- -D warnings`
  when a PR changes that code.
- **`compat-observe` JSON.** It carries `SCHEMA_VERSION` and
  `DIAGNOSTIC_TAXONOMY_VERSION`. It is parsed by `projection.py`, which checks
  the taxonomy version defined in `diagnostics.py` (both in
  `tools/ferric-tools/src/ferric_tools/compat/`), and mirrors the CLIPS observer
  in `docker/clips-reference/` and its Python reader `clips_oracle.py`. A field
  change bumps the matching version and updates all of those.
- **Docs and help.** A user-visible behaviour change updates whichever of these
  describe it: `docs/compatibility.md` (§16.14 and "Command-line evaluation and
  inspection"), the REPL help text (`cmd_help` in
  `src/commands/repl/session.rs`) and the module docs in
  `src/commands/repl/mod.rs`.
- **REPL tests and benchmarks.**
  - New tests that pipe into the REPL clear `HOME` and `TERM`, as
    `tests/shell.rs` does. The REPL writes its history file under `HOME`, and
    rustyline prints prompts on piped stdin for some `TERM` values.
  - `scripts/bench-compare.sh` pipes `(load ...)` and `(exit)` into
    `ferric repl`, so changes to REPL startup and stdin handling affect the
    comparative benchmarks.
- **Construct keywords.** `is_construct` in `src/commands/repl/commands.rs` must
  list the same construct keywords as `interpret_constructs` in
  `crates/ferric-rules-parser/src/stage2.rs`. A missing keyword makes the CLI
  evaluate that construct as an expression, and makes `ferric run` treat the
  file as a script, with no implicit reset and run.
