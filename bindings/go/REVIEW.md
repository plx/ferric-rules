# Review instructions: `bindings/go`

These checks add to the root `REVIEW.md` for changes under this directory. The
Go binding wraps the C ABI through cgo, so `crates/ferric-rules-ffi/REVIEW.md`
describes the native contract it relies on.

## Treat as Important

- **Lease discipline.** Every public `Engine` method except `Close`, directly or
  through the method it wraps (such as `RunWithLimit` or an `E` form), holds
  `leaseHandle()` (with `defer release()`) until all native calls, and all error
  and output copies, have finished. A native call after release, or a cached raw
  handle, is a use-after-free. `Close` and the finalizer share `closeWith`,
  which clears the handle only after a successful free.
- **Thread-local diagnostics.** Reads of the global error channel
  (`errorFromFFI(rc, nil)`, `ffi.LastErrorGlobal`) happen under
  `runtime.LockOSThread()`, with the failing native call inside the same lock.
  Otherwise the goroutine can migrate between the call and the read.
- **Stale error text.** An error that Go itself creates does not go through
  `errorFromFFI`, which would attach whatever native message is current. Public
  methods validate arguments, for example with `validateCStringArgument`, before
  calling into `internal/ffi`.
- **C strings.** `C.CString` is called only inside `checkedCString` in
  `internal/ffi/ffi.go`. Values with an explicit length use the
  `ferric_value_*_bytes` constructors.
- **Allocator provenance.**
  - Go-allocated or `C.malloc` arrays never reach Rust cleanup. Multifields are
    built only with `ValueMultifieldCopy`.
  - Every intermediate `ffi.Value` is freed on every path, including a partial
    conversion failure.
  - Native out-values are freed with `ffiValueToGoAndFree`. An element returned
    by `ValueGetMultifieldElement` is never freed on its own.
- **cgo pointer rules.** Go memory passed to C (`&vals[0]`, `unsafe.StringData`)
  may contain only C or Rust pointers, and is borrowed for that single call.
- **Narrowing conversions are checked.** `copyAndFreeBytes` rejects lengths
  above `1<<31-1` with `ErrInvalidArgument`, because `C.GoBytes` takes a
  `C.int`. New `uint64` or `uintptr` to `int` conversions use `uint64ToInt` or
  `uintptrToInt` (or `clampUintptrToInt` where saturating is intended, as in
  `AgendaSizeE`), not a bare cast.
- **Runs.**
  - A Go limit of 0 means unlimited (native -1 on the direct path, repeated
    100-firing chunks on the cancellable path), and negative limits are
    rejected.
  - Cancellable runs call `run_ex` once, then `continue_run_ex` per chunk, and
    check `IsHalted` after `LimitReached`.
  - Calling `run_ex` again for each chunk drops halt requests and diagnostics.
- **Unknown enum values.** An unknown `Format`, `Encoding` or `Strategy` returns
  `ErrInvalidArgument` and never falls back to a default.
- **Engine options.** A new `EngineOption` records presence in its own `*Set`
  field, never by comparing with a zero or default value. A configuration
  override is counted in `hasEngineConfig()`, so it selects the `_with_config`
  constructors and `validateInputs` rejects it alongside `WithSnapshot`.
  `defaultEngineConfig` keeps matching the runtime defaults (UTF-8, Depth, call
  depth 64).

## Always check

- **New public methods.** Each needs a row in `TestEngineMethodsAfterClose`
  (`engine_close_test.go`). The table is maintained by hand; no reflection
  checks it.
- **New packages.** Bazel reports a test that no `go_test` lists, but not a
  missing `go_asan_test`. A new package with tests needs both, like the existing
  two, and one with cgo needs the `copts` of `internal/ffi`.
- **New public behaviour.** It needs a case in `tests/bindings-conformance/` and
  support in `cmd/bindings-conformance`.
- **Lifecycle changes.** CI runs the race tests only once. For changes to
  `leaseHandle`, `closeWith` or the run loop, ask for the output of the
  `--runs_per_test=30` command in `CI_POLICY.md`, which CI does not run.
- **Error-returning forms.** A new fallible public method returns an `error`.
  The error-dropping non-`E` forms (`GetOutput`, `Rules`, `IsHalted` and
  similar) exist only for backward compatibility, so a new one is added only
  next to an `E` counterpart that reports closed-state and native errors.

## Evidence required

- A race or use-after-free finding on the engine handle must show a native call
  made outside the lease, or a global diagnostic read made outside the OS-thread
  lock. A value use-after-free or double free must name the `ffi.Value` and the
  two paths that free or read it.
