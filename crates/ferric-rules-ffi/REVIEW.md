# Review instructions: `crates/ferric-rules-ffi`

These checks add to the root `REVIEW.md` for changes under this directory. That
includes `ferric.h`, `build.rs`, `cbindgen.toml` and the C harnesses in
`tests/c/`.

The C ABI contract is stated in `docs/compatibility.md` §16.13, and the same
contract text also appears in four other places: the header preamble, export
rustdoc, the "Contracts" section of `src/lib.rs`, and the `src/engine.rs`
module doc. Unsafe code is allowed in this crate, so the compiler checks far
less here than elsewhere.

## Treat as Important

- **Exports outside the panic wrapper.**
  - Every `extern "C" fn ferric_*` carries `#[cfg_attr(ferric_ffi_compile,
    ffi_export ...)]` and `#[no_mangle]` immediately above it.
  - It must live in `engine.rs`, `error.rs` or `types.rs`. The export audit in
    `src/tests/header.rs` scans only those files.
  - Ownership-consuming (free) exports use `#[ffi_export(global_only)]`.
- **Process termination from caller input.** Panic containment does not cover
  stack overflow or an out-of-memory abort, so flag:
  - an allocation sized by the caller without a cap, such as
    `Vec::with_capacity(count)` without the `HOST_VALUE_MAX_ITEMS` check used
    by the assert exports;
  - recursion over a caller-supplied value tree without the depth and cycle
    bounds (`HOST_VALUE_MAX_DEPTH` in `ferric_to_value`, and
    `MAX_MULTIFIELD_COPY_DEPTH` with the range-overlap check in `types.rs`).
- **Rust enums read from C memory.** Any discriminant the caller writes
  (`FerricValue.value_type`, `FerricConfig` fields, the serialization format)
  is read as a `u32` and validated with `from_raw` / `TryFrom` before use. A
  `#[repr(C)]` Rust enum as a parameter or as a caller-filled field is UB on
  bad input. Rust enums are fine only for values Rust writes, such as out-params.
- **Handle aliasing and guard bypass.**
  - Never form `&FerricEngine` or `&mut FerricEngine`; project individual
    fields instead.
  - `engine`, `output_cstrings` (a `RefCell`) and
    `logical_run_continuation_ready` (a `Cell`) are touched only through
    `borrow_engine_mut` / `borrow_engine_checked`, which hold the admission
    guard.
  - The diagnostic readers (`ferric_engine_last_error`, `_last_error_copy`,
    `_clear_error`) and `record_boundary_panic` run concurrently with admitted
    calls, so they may touch only the `diagnostics` mutex.
  - Never hold that mutex across a runtime call or a host callback: a host
    `FerricAllocFn` may call `last_error_copy`.
- **Logical-run continuation.** Any export that can mutate engine state uses
  `borrow_engine_mut`, which ends continuation eligibility. Only
  `ferric_engine_continue_run_ex` may use
  `borrow_engine_mut_preserving_logical_run`. A mutating export on a read-only
  path silently changes fired counts and halt results.
- **Error channels stay in sync.**
  - After handle validation, every failure publishes through
    `set_engine_error_message` / `set_engine_runtime_error` /
    `set_engine_load_error`, which write both the per-engine and the global
    channel.
  - Before validation, a failure writes only the global channel.
  - A bare `return FerricError::X` after validation is a bug.
  - The error readers themselves write neither channel.
- **Borrowed pointer lifetimes.**
  - Output C strings are cached per engine and channel. The entry is reused
    while its text is unchanged.
  - Every path that can clear runtime output must prune `output_cstrings`. That
    includes run, step and continue, because rule actions can call `(reset)`
    and `(clear)`.
  - `ferric_last_error_global` returns the same pointer while its text is
    unchanged.
  - A thread-local or cross-engine slot for borrowed strings is a
    dangling-pointer bug.
- **Out-params and copy contracts.**
  - Value out-params are set to Void before any failure path
    (`write_value_to_ffi`).
  - Copy APIs follow the §16.13 table: truncation is `BufferTooSmall`, never
    `Ok`, and a null `out_len` is never written.
  - Use `copy_str_to_buffer` / `copy_error_to_buffer`, not new copy loops.
- **Freeing.**
  - Validate the tag first, and leak rather than free on an unknown tag.
  - Free only storage Rust allocated: `CString::into_raw`,
    `Box<[FerricValue]>`, and `Box<[u8]>` with its exact length.
  - Caller-allocated trees must never reach Rust cleanup.
- **Embedded NUL on output.** Legacy C-string and `FerricValue` output returns
  `InvalidArgument`, never an empty or truncated string.
- **ABI numbers are permanent.** Never change or reuse a numeric value.
  Retired `FerricError` codes and serialization formats stay retired (see
  `error.rs` and `engine.rs`). Changing the field order or width of
  `FerricValue` or `FerricConfig` breaks the ABI.
- **Panic strategy.** `ffi-dev` and `ffi-release` keep `panic = "unwind"`, and
  `[profile.release]` must not switch to `panic = "abort"`. The Go build and the
  C conformance adapter link the plain release profile.

## Always check

- **Header regeneration.** Any change to an export signature, an export's
  rustdoc, a `#[repr(C)]` type, or the `build.rs` preamble or annotations needs
  `just generate-ffi-header`. That updates both copies, `ferric.h` and
  `bindings/go/internal/ffi/lib/ferric.h`, byte-identically. The header must
  still compile as C11 and as C++98 with `-pedantic-errors`.
- **Adding or removing an export.**
  - Update the export count asserted in `src/tests/header.rs` and in
    `scripts/ffi-panic-harness.sh`.
  - Add `BOUNDS_ANNOTATIONS` entries in `build.rs` for NUL-terminated and
    pointer-plus-length parameters.
  - A new return category needs:
    - a `PanicSentinel` impl;
    - a header preamble row;
    - a row in the `docs/compatibility.md` "Panic Policy" table;
    - a case in `tests/c/panic_containment.c`.
- **New enum or value type.** Update all of these:
  - `STATIC_ASSERTIONS` in `build.rs`;
  - the contract-lock tests;
  - `from_raw` and its expected-range messages;
  - `free_value_resources`, `copy_borrowed_ferric_value` and
    `ferric_to_value`;
  - `tests/c/discriminant_abuse.c`;
  - Go `types.go` / `values.go` and Swift `Native.swift`;
  - `docs/migration.md`.
- **ABI removals, renames or behaviour changes** need a "Pre-1.0 …" entry in
  `docs/migration.md`, and the Go and Swift wrappers must change in the same PR.
- **Contract text.** The five copies of the contract text must agree with each
  other and must not promise more than the code does. Overclaims have been
  caught here before.
- **C harness wiring.** A new `tests/c/*.c` file must be listed in exactly one
  of `scripts/ffi-c-harness.sh`, `scripts/ffi-tsan-harness.sh` or
  `scripts/ffi-panic-harness.sh`. Otherwise it never runs.
- **New exported `unsafe fn`.** It needs a `# Safety` section.

## Evidence required

- A use-after-free or race finding names an interleaving the contract allows:
  a diagnostic reader during an admitted call, a pointer used inside its
  documented window, or state shared across engines. "The host could call after
  free" is not a finding; it is the host's documented obligation.
- "A panic reaches C" needs a concrete export without the wrapper, an
  uncontained callback, or an abort path.
- An ABI-break finding cites the header diff that `just generate-ffi-header`
  produces.
