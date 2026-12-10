//! Kani proof harnesses for `boundary`: panic sentinels and the
//! non-panicking path of `invoke`, the function every generated C export
//! wrapper calls (see docs/verification.md).
//!
//! # Running
//!
//! One harness at a time:
//!
//! ```text
//! cargo kani -Z stubbing -p ferric-rules-ffi --harness boundary::kani_proofs::<name> --exact
//! ```
//!
//! # Scope: panic containment itself is NOT verified
//!
//! Kani cannot model unwinding: a panic is a failed verification check,
//! never a value that `catch_unwind` returns. Moreover any reachable
//! `catch_unwind` makes the Kani 0.68 compiler crash (internal compiler
//! error, intrinsics.rs:243), so the harnesses replace it with the TRUSTED
//! stub `Ok(f())`, which is exact whenever `f` returns and turns a panic in
//! `f` into a reported failure. The `Err` arm of `invoke` (payload
//! disposal of a panicking destructor, the containment diagnostic, the
//! sentinel return) is therefore unreachable here, and that panics never
//! cross the C ABI is not proved. The `LocalKey::try_with` stub of
//! error/kani_proofs.rs is repeated here for the global channel.
//!
//! # What is proved, on the production code
//!
//! - `panic_sentinels_are_documented_values`: each `PanicSentinel` is the
//!   value documented in lib.rs "Panic containment" and the ferric.h PANIC
//!   CONTAINMENT section: `FerricError` -> `InternalError` (99); `*const T`
//!   / `*mut T` -> null (for the pointer types the exports return);
//!   `FerricValue` -> Void (`value_type` 0, all other fields zero or null,
//!   so freeing it releases nothing); `()` -> `()`.
//! - `invoke_returns_operation_result`: on the non-panicking path `invoke`
//!   calls the operation exactly once, returns its result unchanged, and
//!   changes neither the global error channel nor anything behind the
//!   panic target, which is never dereferenced (null, dangling and
//!   arbitrary-address engine pointers are used) [every `FerricError`
//!   variant; every pointer address; every value of the scalar `FerricValue`
//!   fields; `()`; prior global channel empty or set].
//! - `discard_panic_payload_drops_payload_once`: a payload whose destructor
//!   returns is dropped exactly once.
//!
//! Related harnesses elsewhere: `error::kani_proofs::
//! generated_wrappers_agree_with_implementations` (an exported wrapper and
//! its generated implementation agree), `engine::kani_proofs::
//! record_boundary_panic_ignores_null_engine` and `engine::kani_proofs::
//! live_engine_record_boundary_panic_and_clear_error`.
//!
//! # Gaps
//!
//! - Everything on the unwinding path (see above). Its per-engine step,
//!   `record_boundary_panic`, is checked on its own, for a null handle and
//!   for a live (partially initialised) one, in engine/kani_proofs.rs; that
//!   `invoke`'s `Err` arm calls it is not.
//! - That the `#[ffi_export]` macro routes every export through `invoke`
//!   with the right target is a property of the proc macro, not checked.

use super::*;
use crate::error::{clear_global_error, set_global_error, with_global_error};
use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::os::raw::c_char;
// Named only in `#[kani::stub]` attributes, which rustc's lints do not see.
#[allow(unused_imports)]
use std::panic::catch_unwind;
use std::thread::{AccessError, LocalKey};

// ---------------------------------------------------------------------------
// Trusted stubs (see the module documentation)
// ---------------------------------------------------------------------------

/// TRUSTED stub for `std::panic::catch_unwind`: `Ok(f())`. Exact whenever
/// `f` returns normally; a panic in `f` is reported by Kani as a failure.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_catch_unwind<F: FnOnce() -> R + std::panic::UnwindSafe, R>(f: F) -> std::thread::Result<R> {
    Ok(f())
}

// Used only by `LocalKeyStub`, which only `#[kani::stub]` attributes name.
#[allow(dead_code)]
static mut GLOBAL_ERROR_SLOT: RefCell<Option<String>> = RefCell::new(None);
#[allow(dead_code)]
static mut GLOBAL_CSTRING_SLOT: RefCell<Option<CString>> = RefCell::new(None);

/// Holder for the TRUSTED stub of `LocalKey::<T>::try_with` (same generic
/// shape as the original): `Ok(f(&value))` with one instance per
/// thread-local of error.rs:55-58, selected by value type and starting at
/// its `const` initializer. Any other key is reported as a failure.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
struct LocalKeyStub<T>(std::marker::PhantomData<T>);

impl<T: 'static> LocalKeyStub<T> {
    #[allow(dead_code)] // named only in `#[kani::stub]` attributes
    fn try_with<F, R>(_key: &'static LocalKey<T>, f: F) -> Result<R, AccessError>
    where
        F: FnOnce(&T) -> R,
    {
        let slot: *const T = if TypeId::of::<T>() == TypeId::of::<RefCell<Option<String>>>() {
            (&raw const GLOBAL_ERROR_SLOT).cast::<T>()
        } else if TypeId::of::<T>() == TypeId::of::<RefCell<Option<CString>>>() {
            (&raw const GLOBAL_CSTRING_SLOT).cast::<T>()
        } else {
            unreachable!("thread-local key not modelled by the stub")
        };
        Ok(f(unsafe { &*slot }))
    }
}

// ---------------------------------------------------------------------------
// Panic sentinels
// ---------------------------------------------------------------------------

/// Every `PanicSentinel` value is the documented one (lib.rs "Panic
/// containment" and the ferric.h PANIC CONTAINMENT section): `FerricError`
/// → `InternalError` (`FERRIC_ERROR_INTERNAL_ERROR`, 99); `*const T` and
/// `*mut T` → NULL (checked for the pointer types the exports return); a
/// `FerricValue` → Void, i.e. `value_type` 0 (`FERRIC_VALUE_TYPE_VOID`) with
/// every other field zero / null, so a C caller that frees it releases
/// nothing; `()` → unit.
#[kani::proof]
fn panic_sentinels_are_documented_values() {
    assert_eq!(FerricError::panic_sentinel(), FerricError::InternalError);
    assert_eq!(FerricError::panic_sentinel() as u32, 99);
    assert!(<*const c_char as PanicSentinel>::panic_sentinel().is_null());
    assert!(<*mut FerricEngine as PanicSentinel>::panic_sentinel().is_null());
    assert!(<*const FerricEngine as PanicSentinel>::panic_sentinel().is_null());
    assert!(<*mut u8 as PanicSentinel>::panic_sentinel().is_null());
    let value = FerricValue::panic_sentinel();
    assert_eq!(value.value_type, 0);
    assert_eq!(value.integer, 0);
    assert_eq!(value.float.to_bits(), 0);
    assert!(value.string_ptr.is_null());
    assert!(value.multifield_ptr.is_null());
    assert_eq!(value.multifield_len, 0);
    assert_eq!(value.external_type_id, 0);
    assert!(value.external_pointer.is_null());
    <() as PanicSentinel>::panic_sentinel();
}

// ---------------------------------------------------------------------------
// invoke: the non-panicking path
// ---------------------------------------------------------------------------

/// An arbitrary panic target: `Global`, or a raw-engine target holding a
/// null, dangling, or arbitrary-address pointer. The non-panicking path
/// must never dereference it (Kani would report the access).
fn any_target() -> PanicTarget {
    let choice: u8 = kani::any_where(|choice: &u8| *choice < 4);
    kani::cover!(choice == 0);
    kani::cover!(choice == 3);
    match choice {
        0 => PanicTarget::Global,
        1 => PanicTarget::RawEngine(std::ptr::null()),
        2 => PanicTarget::RawEngine(std::ptr::NonNull::<FerricEngine>::dangling().as_ptr()),
        _ => PanicTarget::RawEngine(std::ptr::without_provenance(kani::any::<usize>())),
    }
}

/// Run `invoke` on an operation returning `value` and check that the
/// operation ran exactly once, that `invoke` returned its result, and that
/// neither diagnostic channel was written (the global channel keeps its
/// prior state; a raw-engine target is never touched).
fn check_invoke_returns<R: PanicSentinel>(value: R) -> R {
    let prior: bool = kani::any();
    if prior {
        set_global_error(String::from("q"));
    } else {
        clear_global_error();
    }
    let calls = Cell::new(0u8);
    let counter = &calls;
    let result = invoke("export", any_target(), move || {
        counter.set(counter.get() + 1);
        value
    });
    assert_eq!(calls.get(), 1);
    assert!(with_global_error(|m| m == prior.then_some("q")));
    result
}

/// `invoke`'s non-panicking path returns the operation's result unchanged
/// and has no other effect, for every return category of the C exports:
/// every `FerricError`, every pointer value (null or not), every
/// `FerricValue` bit pattern of its scalar fields, and `()`; for every
/// panic target. Panic containment itself (the `Err` branch) is out of
/// scope: Kani cannot model unwinding.
#[kani::proof]
#[kani::unwind(3)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn invoke_returns_operation_result() {
    let errors = [
        FerricError::Ok,
        FerricError::NullPointer,
        FerricError::ThreadViolation,
        FerricError::NotFound,
        FerricError::ParseError,
        FerricError::CompileError,
        FerricError::RuntimeError,
        FerricError::IoError,
        FerricError::BufferTooSmall,
        FerricError::InvalidArgument,
        FerricError::SerializationError,
        FerricError::InternalError,
    ];
    let which: u8 = kani::any_where(|w: &u8| *w < 4);
    match which {
        0 => {
            let i: usize = kani::any_where(|i: &usize| *i < errors.len());
            assert_eq!(check_invoke_returns(errors[i]), errors[i]);
        }
        1 => {
            let address: usize = kani::any();
            let ptr: *const c_char = std::ptr::without_provenance(address);
            assert_eq!(check_invoke_returns(ptr).addr(), address);
        }
        2 => {
            let (value_type, integer, float, multifield_len, external_type_id): (
                u32,
                i64,
                f64,
                usize,
                u32,
            ) = (
                kani::any(),
                kani::any(),
                kani::any(),
                kani::any(),
                kani::any(),
            );
            let result = check_invoke_returns(FerricValue {
                value_type,
                integer,
                float,
                multifield_len,
                external_type_id,
                ..FerricValue::void()
            });
            assert_eq!(result.value_type, value_type);
            assert_eq!(result.integer, integer);
            assert_eq!(result.float.to_bits(), float.to_bits());
            assert_eq!(result.multifield_len, multifield_len);
            assert_eq!(result.external_type_id, external_type_id);
        }
        _ => check_invoke_returns(()),
    }
    kani::cover!(which == 0);
    kani::cover!(which == 1);
    kani::cover!(which == 2);
    kani::cover!(which == 3);
}

/// `discard_panic_payload` (the containment path's payload disposal) drops
/// a payload whose destructor returns normally exactly once and returns.
/// The case it exists for, a panicking destructor, needs unwinding and is
/// out of scope.
#[kani::proof]
#[kani::stub(catch_unwind, stub_catch_unwind)]
fn discard_panic_payload_drops_payload_once() {
    struct CountsDrops(&'static std::sync::atomic::AtomicU8);
    impl Drop for CountsDrops {
        fn drop(&mut self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    static DROPS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(7);
    let before = DROPS.load(std::sync::atomic::Ordering::Relaxed);
    discard_panic_payload(Box::new(CountsDrops(&DROPS)));
    assert_eq!(DROPS.load(std::sync::atomic::Ordering::Relaxed), before + 1);
}
