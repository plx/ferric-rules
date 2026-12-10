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
  - Inputs are size-checked and copied into owned values before detaching (see
    `src/engine.rs`).
- **Reentrancy.** Any path that converts Python values while holding the engine
  reservation goes through `EngineOperationGuard`. Reentry must raise
  `FerricRuntimeError`, not deadlock. Python `__eq__`, `__hash__` and
  `__index__` can call back into the engine.
- **Lifecycle.**
  - Flag any `unsafe impl Send` or `unsafe impl Sync` on `PyEngine`.
  - Flag any return of creator-thread affinity or thread-local ownership.
  - Flag any change to `Drop for PyEngine` that does not destroy the engine
    exactly once, on whichever thread deallocates it.
- **`run()` semantics** (`run_with_external_cancel`).
  - A logical run enters through `RunLimit::Count(0)` exactly once, then
    proceeds in chunks of at most 64 firings.
  - Each chunk's terminal result is kept.
  - `LimitReached` while the engine is halted becomes `HaltRequested`.
  - Deterministic tests for this live in `tests/test_gil_release.py`.
- **Error mapping** (`src/error.rs`).
  - Every `EngineError` and `LoadError` variant is matched explicitly. A `_ =>`
    arm hides new native errors.
  - Snapshot failures map to `FerricSerializationError`, and I/O failures to
    `OSError`.
  - Any `unwrap`, `expect`, `panic!` or unchecked index reachable from Python
    input is Important. A PyO3 `PanicException` is not a `FerricError`, and
    `src/` currently has none.
- **Value conversion** (`src/value.rs`).
  - `bool` is checked before `int`, and `None` is rejected.
  - Fact and external addresses raise `TypeError`. They never become `None` or
    an `int`.
  - `Symbol`, `String` and `InstanceName` compare equal only to the same
    wrapper type, and `__hash__` includes a type tag. Equal values with unequal
    hashes break `dict` and `set` (see `TestHashContract`).
  - The `HOST_VALUE_MAX_DEPTH` and `HOST_VALUE_MAX_ITEMS` budgets stay in force.
  - Template slots are resolved through the template's id, never by template
    name alone.
- **Packaging contract.**
  - The `abi3-py312` floor stays identical in `pyproject.toml` (maturin
    features) and in the workspace `pyo3` dependency in the root `Cargo.toml`.
  - Adding `locked` to `[tool.maturin]` breaks sdist builds (see the comment in
    `pyproject.toml`).
  - `testing` never becomes a default feature. The consumer smoke asserts that
    the wheel has no `engine_instance_count`.
  - `PYO3_USE_ABI3_FORWARD_COMPATIBILITY` is forbidden, as
    `tests/test_support_contract.py` enforces.
  - `#[pymodule(gil_used = true)]` stays, because free-threaded CPython is not
    supported.

## Always check

- **Supported Python range changes** update all of these together:
  - `requires-python` and the classifiers;
  - `uv.lock`;
  - `SUPPORTED_MINORS` in `tests/test_support_contract.py`;
  - the Python matrix in `.github/workflows/ci.yml`;
  - the `cp312-abi3` wheel glob in `scripts/python-consumer-smoke.sh`.
- **Public name added or removed:** update `tests/test_public_surface.py`, the
  README, and the bindings-conformance case and Python adapter.
- **GIL release list:** an operation that starts or stops releasing the GIL
  updates the README list (which says it is exact) and
  `tests/test_gil_release.py`.
- **PyO3 bumps** keep `rust-version = "1.83"`, the `python-msrv` CI job, the
  README's Rust requirement and `THIRD_PARTY_NOTICES.md` (regenerated with
  `just license-notices`) consistent.
- **Python dependency changes** update `uv.lock`. CI runs `uv --locked`, and
  `scripts/dependency-check.sh` runs `pip-audit` against the lockfile.

## Evidence required

- A deadlock or race finding must name the interleaving: which thread holds the
  GIL and which holds the engine mutex.
- A panic finding must show the Python call that reaches it.
- A Python-version-support finding must be checked against
  `tests/test_support_contract.py`.
