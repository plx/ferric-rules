# Review instructions: `crates/ferric-rules-ffi-macros`

These checks add to the root `REVIEW.md` for changes under this directory. This
proc macro (`ffi_export`) is what keeps Rust panics from unwinding across the C
ABI. Every exported function in `crates/ferric-rules-ffi` depends on it.

## Treat as Important

- **Wrapper shape.**
  - The generated `extern "C"` wrapper calls a private, non-extern
    implementation function, and only through `crate::boundary::invoke`.
  - `#[no_mangle]` stays on the wrapper only.
  - The implementation keeps `#[cfg]` / `#[allow]` attributes but not docs.

  Flag a change that lets the implementation keep `pub`, `extern "C"` or
  `#[no_mangle]`, or that calls it outside `invoke`.
- **Per-engine panic diagnostics depend on the parameter name.** Only a
  parameter named exactly `engine`, of type `*const FerricEngine` or
  `*mut FerricEngine`, gets the per-engine panic diagnostic. A change to that
  detection, or a new export whose handle parameter has another name, silently
  loses the documented per-engine message.
- **`global_only`.** Ownership-consuming exports must use `global_only`.
  Otherwise the containment path would lock the diagnostics mutex inside a
  handle that may already be freed.
- **Test-only code paths.** Panic injection stays behind
  `cfg(ferric_ffi_test_panic_injection)`, never in normal builds.

## Always check

- Macro changes come with `cargo test -p ferric-rules-ffi` and
  `just ffi-panic-harness`, which exercises both the debug and the release FFI
  profiles.
