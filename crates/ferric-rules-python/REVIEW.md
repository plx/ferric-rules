# Review instructions: `crates/ferric-rules-python`

These checks add to the root `REVIEW.md` for changes under this directory,
including `tests/`. The binding's README section "Threading, GIL, and lifecycle
contract" is normative.

## Treat as Important

- **Blocking while attached to Python.** Flag code that blocks on the engine
  mutex while holding the GIL, or that carries a `MutexGuard`, a `Bound<'_, _>`
  or a borrowed Python buffer across `py.detach`.
  - Short operations use `try_lock`. If the mutex is busy, they wait for it
    while detached, then retry attached.
  - Long operations acquire and release the mutex entirely while detached.
  - Inputs (source text, snapshot bytes, paths) are copied into owned values
    before detaching. Only `from_snapshot` checks a size first, against
    `MAX_SNAPSHOT_BYTES` (see `src/engine.rs`).
- **Reentrancy.** Any path that converts Python values while holding the engine
  reservation goes through `EngineOperationGuard`. Reentry must raise
  `FerricRuntimeError`, not deadlock. User code can still run during conversion,
  for example when an unsupported value's error formats its type's `__name__`,
  which may be a `str` subclass with `__str__` (the `conversion_reentry`
  scenario in `tests/fixtures/gil_release_handoff.py`).
- **Lifecycle.**
  - Flag any `unsafe impl Send` or `unsafe impl Sync` on `PyEngine`.
  - Flag any return of creator-thread affinity or thread-local ownership.
  - Flag any change to `Drop for PyEngine` that does not destroy the engine
    exactly once, on whichever thread deallocates it.
- **`run()` semantics** (`run_with_external_cancel`).
  - A logical run enters through `RunLimit::Count(0)` exactly once, then
    proceeds in chunks of at most 64 firings.
  - Each chunk's terminal result is kept.
  - A completed explicit limit, including a zero limit, is checked before the
    stop request, as in the TypeScript and Swift bindings, and in Go for
    positive limits (zero means unlimited there).
  - `LimitReached` while the engine is halted becomes `HaltRequested` only while
    part of the caller's limit is left. A rule-side `(halt)` in the last allowed
    firing reports `LimitReached`, as in every other binding.
  - Deterministic tests for this live in `tests/test_gil_release.py` and in the
    unit tests of `src/engine.rs`.
- **Error mapping** (`src/error.rs`, plus `snapshot_file_error_to_pyerr` and the
  snapshot errors in `src/engine.rs`).
  - Every `EngineError` and `LoadError` variant is matched explicitly. A `_ =>`
    arm hides new native errors.
  - Snapshot failures map to `FerricSerializationError`, and I/O failures to
    `OSError`.
  - Any `unwrap`, `expect`, `panic!` or unchecked index reachable from Python
    input is Important. A PyO3 `PanicException` is not a `FerricError`, and
    `src/` currently has none.
- **Value conversion** (`src/value.rs`).
  - `bool` is checked before `int`, and `None` is rejected.
  - Fact addresses become `FactAddress` on output and raise `TypeError` on
    input. External addresses always raise `TypeError`. Neither ever becomes
    `None` or an `int`.
  - `Symbol`, `String` and `InstanceName` compare equal only to the same wrapper
    type, and `__hash__` includes a type tag. Equal values with unequal hashes
    break `dict` and `set` (see `TestHashContract`).
  - The `HOST_VALUE_MAX_DEPTH` and `HOST_VALUE_MAX_ITEMS` budgets stay in force.
  - Template slots are resolved through the template's id, never by template
    name alone.
- **Packaging contract.**
  - The `abi3-py312` floor stays identical in `pyproject.toml` (maturin
    features) and in the workspace `pyo3` dependency in the root `Cargo.toml`.
  - Adding `locked` to `[tool.maturin]` breaks sdist builds (see the comment in
    `pyproject.toml`).
  - `testing` never becomes a default feature. `packaging/consumer_test.py`
    asserts that the wheel has no `engine_instance_count`.
  - `PYO3_USE_ABI3_FORWARD_COMPATIBILITY` is forbidden.
    `tests/test_support_contract.py` checks only the `justfile` and
    `bazel/python.MODULE.bazel`, so look for it in workflows, scripts and
    `bazel/python/maturin_dist.py` too.
  - `#[pymodule(gil_used = true)]` stays, because free-threaded CPython is not
    supported.
- **`halt()` and close cancellation.** `halt()` only sets the token that
  `ActiveRunControl::publish` created for the active run. It must never set
  engine state such as `is_halted`, or an idle halt would latch onto the next
  run. `publish` must keep rechecking `closing` after storing its token under
  the mutex, which closes the race with a concurrent `close()`. See
  `test_idle_and_closed_halt_are_idempotent_and_do_not_latch` in
  `tests/test_gil_release.py` and the `foreign_close` scenario in
  `tests/fixtures/gil_release_handoff.py`.

## Always check

- **Supported Python range changes** update all of these together:
  - `requires-python` and the classifiers;
  - `uv.lock`;
  - `SUPPORTED_MINORS` in `tests/test_support_contract.py`;
  - the interpreters and pip hubs in `bazel/python.MODULE.bazel`, the default
    interpreter in `bazel/tools.MODULE.bazel`, and `PYTHON_VERSIONS` in
    `bazel/python/defs.bzl`. A minor missing from the last one is not tested,
    and nothing fails;
  - the `cp312-abi3` wheel tag in `packaging/consumer_test.py`;
  - the README ("Supported Python and platforms" and the wheel tag under
    "Building from source") and the Python entry in `docs/users-guide.md`.
- **Public name added or removed:** update `tests/test_public_surface.py` and
  the README. If the name exposes a semantic the other bindings share, also add
  a bindings-conformance case and handle it in
  `tests/bindings_conformance_adapter.py`.
- **GIL release list:** an operation that starts or stops releasing the GIL
  updates the README list (which says it is exact) and
  `tests/test_gil_release.py`.
- **PyO3 bumps** keep `rust-version = "1.83"`, `_RUST_VERSION` in `BUILD.bazel`,
  `python_msrv_1_83_test` in `bazel/cargo/BUILD.bazel`, the
  README's Rust requirement and `THIRD_PARTY_NOTICES.md` (regenerated with
  `just update-generated`) consistent.
- **Python dependency changes** update `uv.lock`, from which Bazel takes pytest
  and Maturin. `//tools/dependency-policy` checks that it matches
  `pyproject.toml` and runs `pip-audit` against it.
- **`testing`-feature tests.** `instrumented_bindings_test` runs the whole suite
  with `testing`; `bindings_test` skips the tests that need it.
  `FERRIC_REQUIRE_TESTING` in `BUILD.bazel` makes the first one fail if the
  feature is off, and must stay.
- **One build for all interpreters.** `_any_interpreter` in
  `bazel/python/defs.bzl` keeps the extension out of the tests' per-interpreter
  configurations. A rule that builds Rust below a `python_version` test and does
  not use it compiles the engine once per interpreter.
- **Interpreters that build.** `maturin_dist` builds the wheel with the oldest
  supported interpreter and the sdist with the newest. Those between only install
  the results, because Maturin gives PyO3 the same `abi3-py312` configuration
  under all of them. If the build starts to depend on the interpreter, for example
  without the stable ABI, build with each one.
- **Files that a test reads** are in its `data`. `Path(__file__).resolve()` leads
  into the source tree, where an undeclared file is found and the cached result
  survives its next change; use `absolute()`.

## Evidence required

- A deadlock or race finding must name the interleaving: which thread holds the
  GIL and which holds the engine mutex.
- A panic finding must show the Python call that reaches it.
- A Python-version-support finding must be checked against
  `tests/test_support_contract.py`.
