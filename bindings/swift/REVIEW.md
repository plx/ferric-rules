# Review instructions: `bindings/swift`

These checks add to the root `REVIEW.md` for changes under this directory. The
Swift package wraps the C ABI, so `crates/ferric-rules-ffi/REVIEW.md` describes
the native contract it relies on.

## Treat as Important

- **Every native call stays on the queue.** Each `ferric_*` call runs on the
  storage's serial queue inside `Mutex<NativeState>`: through `storage.perform`,
  `Storage.run` (which shares the private `enqueue`), or the free that
  `scheduleCleanup` queues from `deinit`. `halt()` and `requestClose()` may
  touch only `RunControl` and the run admission state. A native call from either
  of them would race with close.
- **Thread-local error reads.** `check(code)` without a handle reads
  thread-local native storage. It must run in the same synchronous block as the
  failing call.
- **No concurrency escape hatches.** Flag `@unchecked Sendable`,
  `nonisolated(unsafe)`, or a native pointer leaving a `perform` block. Only
  owned, `Sendable` results may leave.
- **Run and close ordering.**
  - `run` stays one queue operation: `run_ex(handle, 0)`, then `continue_run_ex`
    chunks with an `is_halted` check after each.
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

- **Concurrency checking.** The package stays in Swift 6 language mode:
  `swift-tools-version: 6.0`, `swiftLanguageModes: [.v6]`, and no per-target
  `.swiftLanguageMode(.v5)`. In Swift 5 mode, CI's
  `-strict-concurrency=complete` reports data-race problems only as warnings,
  and the Swift job still passes.
- **New public behaviour.** It needs a case in `tests/bindings-conformance/` and
  support in `Sources/BindingsConformance`, which uses only the public API and
  reports what it observes.

## Evidence required

- A finding that Swift diverges from another binding must show the Swift
  behaviour from a Swift test, a traced call path or a
  `tests/bindings-conformance/` case.
