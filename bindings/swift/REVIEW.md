# Review instructions: `bindings/swift`

These checks add to the root `REVIEW.md` for changes under this directory. The
Swift package wraps the C ABI, so `crates/ferric-rules-ffi/REVIEW.md` describes
the native contract it relies on.

## Treat as Important

- **Every native call stays on the queue.** Each `ferric_*` call runs inside
  `storage.perform`, which pairs a serial queue with `Mutex<NativeState>`.
  `halt()` and `requestClose()` may touch only `RunControl` and the run
  admission state. A native call from either of them would race with close.
- **Thread-local error reads.** `check(code)` without a handle reads
  thread-local native storage. It must run in the same synchronous block as the
  failing call.
- **No concurrency escape hatches.** Flag `@unchecked Sendable`,
  `nonisolated(unsafe)`, or a native pointer leaving a `perform` block. Only
  owned, `Sendable` results may leave.
- **Run and close ordering.**
  - `run` stays one queue operation: `run_ex(handle, 0)`, then
    `continue_run_ex` chunks with an `is_halted` check after each.
  - `close()` calls `requestClose()` before it queues the free, so runs still
    waiting for the queue fail with `.closed`.
- **Values.**
  - Every encoded native value is freed in a `defer`, including on partial
    failure.
  - The 32-level and 1,000,000-value limits mirror `HOST_VALUE_MAX_DEPTH` and
    `HOST_VALUE_MAX_ITEMS` in `crates/ferric-rules-runtime/src/host.rs`, and
    must change with them.
  - `FactID` ownership is checked before any native call.

## Always check

- **Header check before use.** `scripts/build-swift.sh` keeps running
  `scripts/ffi-header.py check` before it consumes the header.
- **Serde build settings.** `CFerric.h` keeps `#define FERRIC_SERDE`, and the
  native library is built with `--features serde --profile ffi-release`.
- **Concurrency checking.** Changes must still compile under
  `-strict-concurrency=complete`.

## Evidence required

- Swift is not yet part of `tests/bindings-conformance/`. A behavioural
  difference from another binding is a policy question to raise, not a
  confirmed bug.
