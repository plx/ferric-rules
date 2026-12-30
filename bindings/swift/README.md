# Ferric for Swift

An asynchronous Swift 6 package over Ferric's C ABI. It supports macOS 15 and
iOS 18 or newer, using the standard library's `Synchronization.Mutex` to own the
native state. The local build provides Apple Silicon macOS, arm64 iOS devices,
and Apple Silicon iOS simulators. Intel slices are not currently provided.

## Build and use a local package

The package needs native libraries in `bindings/swift/Artifacts`, which Git
ignores. Install [Bazelisk](https://github.com/bazelbuild/bazelisk) and run this
from the repository root, on a Mac or on Linux:

```sh
bazel run --config=shipped //bindings/swift:stage
```

It builds the three static libraries with `serde` and the optimizations of the
`ffi-release` profile, and writes `Artifacts/CFerric.xcframework`. It uses neither
Xcode nor an installed Rust toolchain. If iOS is unnecessary, this is faster:

```sh
bazel run --config=shipped --//bazel/apple:slices=macos-arm64 //bindings/swift:stage
```

So far the Bazel targets have run on Linux only. Until CI has run them on macOS,
`scripts/build-swift.sh` still builds the same package with Cargo and `xcodebuild`.

Everything else needs a Mac and Xcode with its macOS and iOS SDKs. Select Xcode
with `xcode-select`, or set `DEVELOPER_DIR` in the shell running these commands
(for example, `export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`).

Add `bindings/swift` as a local package in Xcode, or use
`.package(path: "/path/to/ferric-rules/bindings/swift")` and depend on the `Ferric`
product in a Swift package. After building, the entire `bindings/swift` directory
can be copied elsewhere: it contains the Swift source, headers, and native
artifact needed by consumers, with license texts and third-party notices in
`Artifacts`. `//bindings/swift:consumer_test` does exactly this and
runs without paths back into the repository. No registry or signing account is
required.

```swift
import Ferric

let engine = try await Engine.create()
try await engine.load("""
    (defrule choose (candidate ?name) => (assert (selected ?name)))
    """)
let candidate = try await engine.assertFact("candidate", fields: [.symbol("welcome")])
let result = try await engine.run(limit: 100)
let facts = try await engine.facts()
try await engine.retract(candidate)
let saved = try await engine.snapshot()
try await engine.close()

let restored = try await Engine.restore(saved)
try await restored.close()
```

`assertTemplate(_:slots:)` asserts declared templates, applying native defaults
for omitted slots. In a program with several modules, `assertFact("A::item")` names
the relation `item` of module `A`; a plain name depends on the current module (see
[host-api.md](../../docs/host-api.md)). `reset()` reinstalls named deffacts.
`output(channel:)` returns a copied string, or `nil` when the channel has no output. Loads are
incremental according to the engine's supported CLIPS contract. A run that
stops with `.actionError` includes owned messages in `RunResult.diagnostics`;
inspect them when handling a failed rule action. They also hold the errors in
conditions that a reset, load, assertion or retraction has met since the previous
run. A reset with such an error succeeds but leaves out the rest of the deffacts.

Create a configured engine with
`Engine.create(config: EngineConfig(stringEncoding: .utf8, strategy: .breadth))`.
The default configuration uses UTF-8, depth ordering, and a requested callable
depth of 64; native evaluation caps callable depth at 32. A depth of zero
disables user-defined calls. Encoding options are `.ascii`, `.utf8`, and
`.asciiSymbolsUTF8Strings`; strategies are `.depth`, `.breadth`, `.lex`, and `.mea`.

The wrapper also exposes these native operations:

| API | Result or behavior |
| --- | --- |
| `step()` | `.fired(diagnostics:)`, `.agendaEmpty`, or `.halted` (no eligible activation while the native halt flag is set); action errors accompany a fired step. Step does not honour or clear a pending halt |
| `clear()` | Remove all constructs, globals, modules, and facts, invalidating old fact IDs; also discards captured output, queued `pushInput` lines, action diagnostics, and the halt flag |
| `isHalted`, `agendaCount` | Async throwing properties for the native halt flag and pending activation count |
| `global(_:)` | An owned `Value`, or `nil` for the ABI's missing/ambiguous lookup result |
| `pushInput(_:)` | Queue a complete line for `read` or `readline` |
| `clearOutput(channel:)` | Clear one output channel, defaulting to `t` |
| `findFacts(relation:)` | Owned ordered facts for a relation name in all modules, or for `A::name` in module `A`; use `facts()` to include templates |
| `slotValue(_:of:)` | An owned template slot value; foreign, stale, or invalid IDs/slots throw |
| `currentModule`, `focus` | Async throwing properties; focus is `nil` when its stack is empty |
| `focusStack()` | Module names from bottom to top |
| `rules()`, `templates()`, `modules()` | Owned native metadata; rule listings include compiled disjunction branches. Rules keep registration order; template and module order is unspecified |

## Ownership and concurrency

`Engine` is `Sendable`. Independent tasks can share it. Every native call,
including reads, conversion, error copying, and destruction, executes on its
serial dispatch queue. Native work does not block the main actor or a Swift
cooperative executor. This uses Ferric's serialized thread-transfer contract;
the queue is not assumed to remain on one OS thread.

`run()` cooperatively checks Swift task cancellation and `engine.halt()` between
bounded native chunks. Both stop the logical run and return its completed rule
count with `.haltRequested`. `halt()` is synchronous and does not wait for the
engine queue. It affects only a run that has started executing on the queue and
does nothing when no run is executing, including while a run is still queued
(for example, immediately after starting it in a new `Task`). To stop a specific
run, including one started moments ago, cancel its task: a cancellation belongs
to one run, is recorded even while that run waits, and canceling an older or
queued task cannot stop a different run.

```swift
let running = Task { try await engine.run() }
// Later, from the task that owns this handle (works even before the run starts):
running.cancel()
let stopped = try await running.value
try await engine.close()
```

The wrapper keeps the entire logical run on one queue operation. Other engine
calls cannot interleave between chunks. A source `(halt)` at an internal chunk
boundary is preserved; there is no need to implement a manual batching loop.
Each public `run` is still a fresh run. An explicit caller limit takes precedence
on its exact final firing, while native terminal results such as `.actionError`
or `.agendaEmpty` take precedence over late cancellation. `run(limit: 0)` retains
the native zero-limit behavior, including clearing earlier halt/diagnostics.
A canceled positive/unlimited run starts fresh and can return zero progress.
Cancellation is cooperative: it cannot interrupt a rule activation while its
actions are executing. The wrapper's `.haltRequested` cancellation result does not
set the native halt flag; `isHalted` reports the native flag.

`close()` marks the engine as closing, requests cancellation of its active run,
then waits for queued cleanup and releases the native engine exactly once.
Runs that have not gained admission throw `EngineError.closed` once closing
begins, including runs already waiting in the queue. Other previously queued
operations finish according to queue order. Repeated close succeeds, and
canceling the task awaiting close does not cancel cleanup. Dropping the final
Swift reference schedules cleanup without blocking the dropping thread. Prefer
explicit close when cleanup completion matters.

Values, facts, output, snapshot bytes, and error messages are owned Swift data
and remain usable after close. Integers retain all signed 64-bit precision;
symbols, strings and instance names (`.instanceName("widget")` for `[widget]`)
are distinct, and nested multifields are supported up to
32 levels and one million aggregate values per assertion. Fact input rejects
`.void`, including nested instances, before allocating C values; it represents
an absent result rather than durable fact data. Use an application symbol such
as `.symbol("nil")` for a stored sentinel. External addresses have no Swift
representation and are rejected explicitly. A fact address that a rule stored
(`?f <- (...)`, or the `<Dummy Fact>` slot default) is returned as
`.factAddress(index:)`, with the printed `<Fact-N>` number or nil. It is output
only: asserting one throws, and the index is not a `FactID` and repeats after a
reset. Use `FactID`s and application keys to look up facts. Embedded NUL text is rejected at C string/value boundaries instead
of being silently truncated. `FactID` retains the full unsigned 64-bit native ID and belongs to one engine
instance. Reset and restore invalidate old IDs; query new IDs and persist
application keys instead of raw fact IDs. Copied symbol/string values are owned
text and can be asserted into a different engine after their source closes.

Snapshots use recommended CBOR through the native versioned snapshot API. They
preserve engine state and subsequent rule behavior, subject to the native
snapshot compatibility policy; the wrapper does not erase unsupported values
or attempt its own migration. Corrupt or incompatible input produces an owned
`EngineError.native` diagnostic.

## Validation and shared example

The tests cover independent tasks, task cancellation and host halt, source halt
at chunk boundaries, queued-run isolation, overlapping close/use, draining
admitted work, final-reference cleanup, exact typed values, template defaults,
retraction, limited execution, meaningful snapshot continuation, and errors.
Both the tests and external consumer use the canonical
[`examples/embedding/launch-selection.clp`](../../examples/embedding/launch-selection.clp):
three candidates deterministically select `sign-in` at most once for a session,
including after pending and completed snapshot/resume.
`//bindings/swift:launch_fixture_test` rejects fixture drift, and
`bazel run //bindings/swift:launch_fixture` updates the copy.

On a Mac, this runs the package's tests, compiles the wrapper for iOS devices and
simulators, and runs the external consumer in [`tests/swift-consumer`](../../tests/swift-consumer):

```sh
XCODE_BUILD_VERSION="$(xcodebuild -version | tail -1)" bazel test //bindings/swift/...
```

Bazel cannot see which Xcode is installed; the variable keeps it from reusing the
results of another one. The command builds the native libraries first. With
`--config=staged-swift-artifacts` it tests those in `Artifacts` instead. Each test
runs SwiftPM on a copy of the package; for quick iteration, use the package itself:

```sh
swift test --package-path bindings/swift -Xswiftc -strict-concurrency=complete
```

No check runs on an iOS device or simulator. Other systems skip all of these
except the fixture check.

`bazel test //bindings/swift:artifacts_test` reads the three native libraries, on a
Mac or on Linux: each must be for the right platform and oldest system, define
every function of the C header and link. It is the only check of the iOS ones.
Name it: `//bindings/swift/...` leaves it out, because on Linux nothing else there
builds the libraries.

`//bindings/swift:conformance_adapter` is the package's program for the semantic
corpus that all bindings share; see
[the corpus README](../../tests/bindings-conformance/README.md).
