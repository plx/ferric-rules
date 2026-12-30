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

- **`swiftpm.sh` must not pass without testing.** `swift test` exits 0 when it
  finds no tests, so the script compares the number that ran with the number of
  `@Test` in the sources. Command substitutions are plain assignments, because
  `--sdk "$(cmd)"` would hide a failure.
- **`//bazel/apple:archive_only` is for static libraries.** Its toolchain has no
  linker, and nothing that links may be built with it. `MODULE.bazel` registers it
  before `@llvm`, which matches macOS too, and the build of the XCFramework must
  not come to need Apple's SDK.
- **`artifacts_test` keeps its own table of slices.** The one in
  `//bazel/apple:xcframework.bzl` decides what is built and what `Info.plist` says,
  and no other check looks at the iOS libraries. Do not derive one from the other.
- **The XCFramework ships the generated header**, not the committed `ferric.h`,
  which can be stale when somebody stages the package.

## Always check

- **One build definition.** `Package.swift` alone says how the Swift code is
  built, since that is what users of the package get. Bazel builds the native
  libraries and runs SwiftPM.
- **A new macOS test** takes `SWIFTPM_TEST_ATTRS`. Without the `requires-macos` tag
  and `target_compatible_with`, it fails on Linux or never runs on a Mac. Any other
  target for macOS only that is not `manual` needs the tag too: naming it on Linux
  is an error, so whatever selects targets there has to leave it out.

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
