# Cross-binding semantic conformance

`corpus.json` is the language-neutral contract shared by the Rust, C, Go,
Node, Python, and Swift adapters. `just bindings-conformance` runs every
required case through every adapter, compares normalized JSON observations,
and fails on missing results, unknown drift, or a deviation that has become
stale.

| Binding | Adapter |
| --- | --- |
| Rust | `tools/bindings-conformance-adapter` |
| C | `tests/bindings-conformance/adapters/c` |
| Go | `bindings/go/cmd/bindings-conformance` |
| Node | `packages/ferric/test/bindings-conformance` |
| Python | `crates/ferric-rules-python/tests/bindings_conformance_adapter.py` |
| Swift | `bindings/swift/Sources/BindingsConformance` |

The Swift package builds only on macOS with Apple Silicon and Xcode, so Swift is
required there and left out elsewhere; the runner then prints `NOT RUN swift`
with the number of deviations it did not check. Every other binding is required
on every platform, and an adapter that is missing or cannot start is an error.
`ferric-bindings-conformance --binding rust --binding swift` runs only the named
adapters. The Swift CI job (`swift.yml`) uses that form after
`scripts/build-swift.sh` and `scripts/build-bindings-conformance-swift.sh`.

The canonical result is the intended shared engine semantic. A binding may
temporarily or deliberately differ only through an exact `deviations` entry
that records:

- the expected normalized result;
- a rationale;
- the corpus version that introduced it; and
- the issue that owns the policy or remediation.

When an implementation starts matching the canonical result, the command
fails until its stale deviation is removed. This keeps the matrix honest as
FR-BIND-001, FR-BIND-002, FR-CABI-005, and the binding-specific follow-ups
land.

Every public semantic added to a binding must have a matrix case. The corpus
loader enforces the required semantic inventory, unique case IDs, complete
adapter participation, and versioned deviation metadata.

Adapters read a newline-delimited case-ID file and emit one JSON object per
line:

```json
{"case":"value.void","result":{"ingress":"rejected","facts":0}}
```

Adapter stdout is protocol-only. Diagnostics belong on stderr.

The 1.2 host contract rejects stored void values, including nested values, before
creating facts. Primitive nil remains the CLIPS symbol `nil`. Owned void outputs
and C value constructors still have separate lifecycle tests. Opaque fact handles
use the high-bit u64 namespace; the high-ID oracle checks actual returned handles
without the previous million-iteration arena-generation warmup. Handles must be
refreshed by querying durable fact fields after snapshot restoration.

## Host cancellation and host `halt()`

These are two different host controls. A rule-side `(halt)` is a third thing,
covered by `execution.halt`, `execution.halt-at-limit` and
`execution.batch-boundary-halt`.

**Cancellation** stops a run from outside through the host language's own token.
It stops the run between chunks of firings, reports the completed progress, and
does not set the native halt flag. A completed explicit limit fixes the result
first: a run that has fired its limit, including a run with limit zero, returns
`LimitReached` even when the cancellation arrives during its last chunk. (Zero
means unlimited in Go.) A rule-side `(halt)` in the last allowed firing does not
change that result either; `execution.halt-at-limit` covers it.

| Binding | Token | Already cancelled when the run is called |
| --- | --- | --- |
| Go | the `context.Context` of `Run` | zero progress and an error wrapping `ctx.Err()` |
| Node | the `AbortSignal` of `EngineHandle.run` and `EnginePool` | rejects with `AbortError` before dispatch |
| Swift | the calling `Task` | zero progress with `haltRequested`, or `limitReached` for limit zero |
| Python | `Engine.halt()` from another thread | not possible: `halt()` reaches only an active run |
| Rust, C | none; the host bounds each run | not applicable |

`execution.host-cancel.before-run` and `execution.host-cancel.zero-limit` record
the last column. Each runs again afterwards to show that nothing fired.

**`halt()`** keeps a different documented meaning in each binding. This is a
permanent deviation, not remediation work:

| Binding | Effect of `halt()` on an active run | Effect when idle |
| --- | --- | --- |
| Rust, C | not callable during a run (exclusive access, `INTERNAL_ERROR`) | sets the native halt flag |
| Go | waits for the run to finish, then sets the native halt flag | sets the native halt flag |
| Node | `EngineHandle.halt()` is queued behind the run, then sets the native halt flag | sets the native halt flag |
| Python, Swift | stops the run between chunks, without setting the native halt flag | does nothing |

The native flag never carries over: every fresh run clears it, so in all
bindings a `halt()` before a run does not stop that run.
`execution.host-halt.idle` asserts that, and records the flag as the deviation.
`execution.host-halt.active` calls `halt()` while a long run is active and
records whether the run ended early, the flag, and whether work was left for a
next run. It gives no partial count, because where a run stops depends on timing.

The rationale for keeping both meanings is that Python has no other way to
interrupt a run, Swift documents the same call beside task cancellation, and Go
and Node already interrupt a run through the token their users expect. Changing
either pair would break a published method without adding an ability.

The matrix has no case for a cancellation that lands exactly on the limit: seen
from outside, that is a race. The binding suites cover it with hooks, and also
hold the finer checks of cancellation and `halt()` during a run:

- Go: `TestCancelableRunExplicitLimitPrecedesCancellationAndInspection`,
  `TestCancelableRunReportsCancellationBetweenChunks` and
  `TestHaltDuringARunWaitsForItAndThenSetsTheFlag`;
- Node: `worker-entrypoint-guards.test.ts` for the limit, the `D-005` and
  `E-005` tests for in-flight aborts, and the `D-001` test of
  `EngineHandle.halt` during a run;
- Python: the unit tests in `src/engine.rs` for the limit, and the
  `foreign_halt` scenario of `tests/test_gil_release.py`;
- Swift: `explicitLimitWinsAtACombinedHaltAndCancellationBoundary` and
  `cancellationAndHaltStopAnActiveUnboundedRun`.
