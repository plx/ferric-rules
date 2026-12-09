//! Kani proof harnesses for `engine` (see docs/verification.md).
//!
//! (module documentation is completed once all runs are recorded)

use super::*;
use crate::error::{clear_global_error, set_global_error, with_global_error};
use std::any::TypeId;
use std::hash::RandomState;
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

/// TRUSTED stub for `RandomState::new`: fixed SipHash keys instead of
/// keys from the OS random source (Kani does not support `getrandom`).
/// `RandomState` consists of two `u64` keys, so every 16-byte pattern is a
/// valid value; the keys only seed the hash function.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_random_state_new() -> RandomState {
    unsafe { std::mem::transmute::<[u64; 2], RandomState>([0, 0]) }
}

static mut GLOBAL_ERROR_SLOT: RefCell<Option<String>> = RefCell::new(None);
static mut GLOBAL_CSTRING_SLOT: RefCell<Option<CString>> = RefCell::new(None);

/// Holder for the TRUSTED stub of `LocalKey::<T>::try_with` (same generic
/// shape as the original, which Kani requires): `Ok(f(&value))` with one
/// instance per thread-local of error.rs:55-58, selected by value type and
/// starting at its `const` initializer `RefCell::new(None)`. Any other key
/// is reported as a failure.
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
// Generators and observers
// ---------------------------------------------------------------------------

/// A symbolic `&str` of exactly `N` bytes: every well-formed UTF-8 byte
/// sequence of that length.
fn any_utf8<const N: usize>(bytes: &[u8; N]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => {
            kani::assume(false);
            ""
        }
    }
}

/// A symbolic ASCII `&str` (embedded NUL allowed) of symbolic length
/// `<= N`; ASCII bytes are complete UTF-8 sequences, so the unchecked
/// conversion is sound.
fn any_ascii_prefix<const N: usize>(bytes: &[u8; N], len: usize) -> &str {
    kani::assume(len <= N);
    let mut i = 0;
    while i < N {
        kani::assume(bytes[i] < 0x80);
        i += 1;
    }
    unsafe { std::str::from_utf8_unchecked(&bytes[..len]) }
}

/// Diagnostics of a handle whose engine error is either empty or a prior
/// message, with the global channel independently empty or holding a prior
/// message. Returns the diagnostics and the two prior states.
fn diagnostics_with_prior_state() -> (Mutex<EngineDiagnostics>, bool, bool) {
    let diagnostics = Mutex::new(EngineDiagnostics::new());
    let engine_prior: bool = kani::any();
    if engine_prior {
        lock_unpoisoned(&diagnostics)
            .error_state
            .set(String::from("p"));
    }
    let global_prior: bool = kani::any();
    if global_prior {
        set_global_error(String::from("q"));
    }
    (diagnostics, engine_prior, global_prior)
}

fn engine_message_is(diagnostics: &Mutex<EngineDiagnostics>, expected: Option<&str>) -> bool {
    lock_unpoisoned(diagnostics).error_state.message() == expected
}

fn global_message_is(expected: Option<&str>) -> bool {
    with_global_error(|current| current == expected)
}

/// The failure was published, identically, to the engine snapshot and the
/// global fallback (lib.rs "Error-channel synchronization").
fn both_channels_hold(diagnostics: &Mutex<EngineDiagnostics>, expected: &[u8]) -> bool {
    let engine_ok = lock_unpoisoned(diagnostics)
        .error_state
        .message()
        .is_some_and(|m| m.as_bytes() == expected);
    engine_ok && with_global_error(|m| m.is_some_and(|m| m.as_bytes() == expected))
}

/// Independent decimal rendering for small numbers (`n < 100`), used to
/// build expected diagnostic text without the formatting machinery under
/// test.
fn push_decimal(out: &mut Vec<u8>, n: usize) {
    assert!(n < 100);
    if n >= 10 {
        out.push(b'0' + u8::try_from(n / 10).unwrap_or(0));
    }
    out.push(b'0' + u8::try_from(n % 10).unwrap_or(0));
}

/// Expected text of the "buffer too small" diagnostic (engine.rs:409, 421).
fn too_small_message(needed: usize, got: usize) -> Vec<u8> {
    let mut out = b"output buffer is too small: need ".to_vec();
    push_decimal(&mut out, needed);
    out.extend_from_slice(b" bytes, got ");
    push_decimal(&mut out, got);
    out
}

// ---------------------------------------------------------------------------
// Specification of the copy-to-buffer contract
// ---------------------------------------------------------------------------

/// What one copy call must do (same contract as error/kani_proofs.rs; it is
/// repeated because that module is private to `error`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct CopySpec {
    status: FerricError,
    out_len: usize,
    copied: usize,
    nul_at: Option<usize>,
}

/// The copy contract for a present source string, written from
/// `copy_str_to_buffer`'s doc (engine.rs:368-379), the `_copy` tables
/// (engine.rs:965-974) and docs/compatibility.md "Copy-to-Buffer Contract":
/// size query → `Ok` with the needed size; enough room → `Ok`, string +
/// NUL; `0 < buf_len < needed` → `BufferTooSmall` with a `buf_len - 1` byte
/// prefix + NUL; `buf_len == 0` with a buffer → `BufferTooSmall`, nothing
/// written; null `buf` with `buf_len > 0` → `InvalidArgument` (the
/// diagnostic "non-zero buf_len with null buf"). `*out_len` is the needed
/// size in every case (for the last case a characterization: the docs do
/// not say).
fn spec_copy_present(len: usize, buf_is_null: bool, buf_len: usize) -> CopySpec {
    let needed = len + 1;
    let nothing = |status| CopySpec {
        status,
        out_len: needed,
        copied: 0,
        nul_at: None,
    };
    if buf_is_null {
        if buf_len == 0 {
            nothing(FerricError::Ok)
        } else {
            nothing(FerricError::InvalidArgument)
        }
    } else if buf_len == 0 {
        nothing(FerricError::BufferTooSmall)
    } else if buf_len >= needed {
        CopySpec {
            status: FerricError::Ok,
            out_len: needed,
            copied: len,
            nul_at: Some(len),
        }
    } else {
        CopySpec {
            status: FerricError::BufferTooSmall,
            out_len: needed,
            copied: buf_len - 1,
            nul_at: Some(buf_len - 1),
        }
    }
}

/// Caller buffer after a copy: message prefix, NUL at `nul_at`, original
/// bytes everywhere else (in particular at and beyond `buf_len`).
fn check_buffer<const CAP: usize>(
    spec: CopySpec,
    msg: &[u8],
    orig: &[u8; CAP],
    buf: &[u8; CAP],
    buf_len: usize,
) {
    let mut i = 0;
    while i < CAP {
        let expected = if i < spec.copied {
            msg[i]
        } else if spec.nul_at == Some(i) {
            0
        } else {
            orig[i]
        };
        assert_eq!(buf[i], expected);
        i += 1;
    }
    if let Some(end) = spec.nul_at {
        assert!(end < buf_len);
    }
}

// ---------------------------------------------------------------------------
// copy_str_to_buffer
// ---------------------------------------------------------------------------

/// One symbolic call of `copy_str_to_buffer` on `text` with a `CAP`-byte
/// caller buffer of arbitrary content, null or non-null `buf`, any
/// `buf_len` (`<= CAP` for a non-null `buf`: the precondition at
/// engine.rs:378) and any prior `*out_len`, on diagnostics with arbitrary
/// prior engine / global messages. Checks status, `*out_len` and buffer
/// against `spec_copy_present`, and the diagnostics: success leaves both
/// channels unchanged; each failure publishes its documented message to
/// both. Returns `(spec, buf_is_null, buf_len)`.
fn run_copy_str_to_buffer<const CAP: usize>(text: &str) -> (CopySpec, bool, usize) {
    let (diagnostics, engine_prior, global_prior) = diagnostics_with_prior_state();
    let orig: [u8; CAP] = kani::any();
    let mut buf = orig;
    let buf_is_null: bool = kani::any();
    let buf_len: usize = kani::any();
    if !buf_is_null {
        kani::assume(buf_len <= CAP);
    }
    let buf_ptr: *mut c_char = if buf_is_null {
        std::ptr::null_mut()
    } else {
        buf.as_mut_ptr().cast()
    };
    let mut out_len: usize = kani::any();

    let status =
        unsafe { copy_str_to_buffer(text, buf_ptr, buf_len, &raw mut out_len, &diagnostics) };

    let spec = spec_copy_present(text.len(), buf_is_null, buf_len);
    assert_eq!(status, spec.status);
    assert_eq!(out_len, spec.out_len);
    check_buffer(spec, text.as_bytes(), &orig, &buf, buf_len);
    match status {
        FerricError::Ok => {
            assert!(engine_message_is(&diagnostics, engine_prior.then_some("p")));
            assert!(global_message_is(global_prior.then_some("q")));
        }
        FerricError::InvalidArgument => {
            assert!(both_channels_hold(
                &diagnostics,
                b"non-zero buf_len with null buf"
            ));
        }
        _ => {
            let expected = too_small_message(spec.out_len, buf_len);
            assert!(both_channels_hold(&diagnostics, &expected));
        }
    }
    (spec, buf_is_null, buf_len)
}

macro_rules! copy_str_to_buffer_harnesses {
    ($($name:ident: $n:tt, $cap:literal, $unwind:literal;)*) => {$(
        /// `copy_str_to_buffer` meets the copy contract for every UTF-8
        /// string of this length, every caller buffer of `len + 2` bytes,
        /// null or not, every `buf_len` (any `usize` for a null `buf`) and
        /// every prior `*out_len`, and publishes exactly the documented
        /// diagnostics (see `run_copy_str_to_buffer`).
        #[kani::proof]
        #[kani::unwind($unwind)]
        #[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
        fn $name() {
            let bytes: [u8; $n] = kani::any();
            let text = any_utf8(&bytes);
            let (spec, buf_is_null, buf_len) = run_copy_str_to_buffer::<$cap>(text);
            kani::cover!(buf_is_null && spec.status == FerricError::Ok);
            kani::cover!(spec.status == FerricError::InvalidArgument);
            kani::cover!(!buf_is_null && buf_len == $n + 1 && spec.status == FerricError::Ok);
            kani::cover!(!buf_is_null && buf_len == $cap && spec.status == FerricError::Ok);
            kani::cover!(!buf_is_null && buf_len == 0);
            str_content_covers!($n, text, spec);
        }
    )*};
}

macro_rules! str_content_covers {
    (0, $text:ident, $spec:ident) => {};
    ($n:literal, $text:ident, $spec:ident) => {
        kani::cover!($spec.status == FerricError::BufferTooSmall && $spec.copied == $n - 1);
        kani::cover!(
            $spec.status == FerricError::Ok && $spec.copied == $n && $text.as_bytes().contains(&0)
        );
    };
}

copy_str_to_buffer_harnesses! {
    copy_str_to_buffer_meets_contract_len0: 0, 2, 4;
    copy_str_to_buffer_meets_contract_len1: 1, 3, 5;
    copy_str_to_buffer_meets_contract_len2: 2, 4, 6;
    copy_str_to_buffer_meets_contract_len3: 3, 5, 7;
}

/// `copy_str_to_buffer` meets the copy contract for ASCII strings (embedded
/// NUL included) of every symbolic length `<= 16`, with a caller buffer of
/// 18 bytes and every `buf_len`, including the diagnostics.
#[kani::proof]
#[kani::unwind(19)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn copy_str_to_buffer_meets_contract_symbolic_len() {
    let bytes: [u8; 16] = kani::any();
    let len: usize = kani::any();
    let text = any_ascii_prefix(&bytes, len);
    let (spec, buf_is_null, buf_len) = run_copy_str_to_buffer::<18>(text);
    kani::cover!(len == 16 && !buf_is_null && spec.status == FerricError::Ok);
    kani::cover!(len == 16 && buf_len == 9 && spec.copied == 8);
    kani::cover!(len == 12 && buf_len == 11 && spec.status == FerricError::BufferTooSmall);
    kani::cover!(spec.status == FerricError::InvalidArgument);
}

// ---------------------------------------------------------------------------
// engine_c_str_to_str
// ---------------------------------------------------------------------------

/// Independent UTF-8 well-formedness oracle, written from Table 3-7
/// ("Well-Formed UTF-8 Byte Sequences") of the Unicode Standard.
fn spec_utf8_valid(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        let (n, lo, hi): (usize, u8, u8) = match bytes[i] {
            0x00..=0x7F => (1, 0, 0),
            0xC2..=0xDF => (2, 0x80, 0xBF),
            0xE0 => (3, 0xA0, 0xBF),
            0xE1..=0xEC | 0xEE..=0xEF => (3, 0x80, 0xBF),
            0xED => (3, 0x80, 0x9F),
            0xF0 => (4, 0x90, 0xBF),
            0xF1..=0xF3 => (4, 0x80, 0xBF),
            0xF4 => (4, 0x80, 0x8F),
            _ => return false,
        };
        let mut k = 1;
        while k < n {
            if i + k >= bytes.len() {
                return false;
            }
            let (l, h) = if k == 1 { (lo, hi) } else { (0x80, 0xBF) };
            if bytes[i + k] < l || bytes[i + k] > h {
                return false;
            }
            k += 1;
        }
        i += n;
    }
    true
}

/// `engine_c_str_to_str` on a C string of up to 4 content bytes (a
/// 5-byte buffer of arbitrary bytes whose last byte is NUL, so earlier NULs
/// may end the string sooner; the documented precondition is a
/// NUL-terminated string or null): null gives `NullPointer` and publishes
/// "<label> pointer is null" to both channels; otherwise it returns `Ok`
/// with a `&str` aliasing exactly the bytes before the first NUL iff those
/// bytes are well-formed UTF-8 (independent oracle), without touching
/// either channel, and else `InvalidArgument` with the same
/// "<label> is not valid UTF-8: ..." diagnostic on both channels. No byte
/// past the first NUL is read (Kani's pointer checks; the buffer ends at
/// the forced terminator).
#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn engine_c_str_to_str_accepts_exactly_utf8_c_strings() {
    let mut raw: [u8; 5] = kani::any();
    raw[4] = 0;
    let is_null: bool = kani::any();
    let ptr: *const c_char = if is_null {
        std::ptr::null()
    } else {
        raw.as_ptr().cast()
    };
    let diagnostics = Mutex::new(EngineDiagnostics::new());
    clear_global_error();

    let result = unsafe { engine_c_str_to_str(ptr, "channel", &diagnostics) };

    let mut end = 0;
    while raw[end] != 0 {
        end += 1;
    }
    let valid = spec_utf8_valid(&raw[..end]);
    if is_null {
        assert_eq!(result, Err(FerricError::NullPointer));
        assert!(both_channels_hold(&diagnostics, b"channel pointer is null"));
    } else if valid {
        let text = result.unwrap_or_default();
        assert_eq!(text.as_ptr(), raw.as_ptr());
        assert_eq!(text.len(), end);
        assert!(engine_message_is(&diagnostics, None));
        assert!(global_message_is(None));
    } else {
        assert_eq!(result, Err(FerricError::InvalidArgument));
        let engine_text = lock_unpoisoned(&diagnostics)
            .error_state
            .message()
            .map(str::to_owned)
            .unwrap_or_default();
        assert!(engine_text.starts_with("channel is not valid UTF-8: "));
        assert!(global_message_is(Some(&engine_text)));
    }
    kani::cover!(!is_null && valid && end == 4 && raw[0] >= 0x80);
    kani::cover!(!is_null && valid && end == 0);
    kani::cover!(!is_null && valid && end == 1 && raw[2] != 0);
    kani::cover!(!is_null && !valid && end == 2);
    kani::cover!(is_null);
}

// ---------------------------------------------------------------------------
// Copy exports with a null engine handle
// ---------------------------------------------------------------------------

/// Every exported buffer-copy accessor that takes an engine handle, called
/// through its generated panic-containment wrapper with a null `engine`:
/// returns `NullPointer`, publishes "engine pointer is null" to the global
/// channel only (lib.rs: failures before handle validation update only the
/// global channel), writes nothing to the caller buffer, never reads the
/// string arguments (passed dangling here, so any read would be reported),
/// and, for the three `_copy` accessors whose tables document it
/// (engine.rs:616, 965; action diagnostics share the contract), stores 0
/// to a non-null `*out_len`. For the other accessors ("standard buffer
/// copy pattern", whose safety sections require a valid engine) `*out_len`
/// and `*out_salience` are left unwritten (characterization). The borrowed
/// accessors `ferric_engine_last_error` / `ferric_engine_get_output` return
/// null with the same diagnostic.
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn null_engine_copy_exports_fail_without_writes() {
    let engine: *const FerricEngine = std::ptr::null();
    let dangling: *const c_char = NonNull::<c_char>::dangling().as_ptr();
    let orig: [u8; 3] = kani::any();
    let mut buf = orig;
    let buf_is_null: bool = kani::any();
    let buf_ptr: *mut c_char = if buf_is_null {
        std::ptr::null_mut()
    } else {
        buf.as_mut_ptr().cast()
    };
    let buf_len: usize = kani::any();
    let out_init: usize = kani::any();
    let mut out_len = out_init;
    let out_is_null: bool = kani::any();
    let out_ptr: *mut usize = if out_is_null {
        std::ptr::null_mut()
    } else {
        &raw mut out_len
    };
    let salience_init: i32 = kani::any();
    let mut salience = salience_init;
    let index: usize = kani::any();
    let fact_id: u64 = kani::any();
    if kani::any() {
        set_global_error(String::from("q"));
    }

    let which: u8 = kani::any_where(|w: &u8| *w < 14);
    let mut zeroes_out_len = false;
    let status = unsafe {
        match which {
            0 => {
                zeroes_out_len = true;
                ferric_engine_last_error_copy(engine, buf_ptr, buf_len, out_ptr)
            }
            1 => {
                zeroes_out_len = true;
                ferric_engine_get_output_copy(engine, dangling, buf_ptr, buf_len, out_ptr)
            }
            2 => {
                zeroes_out_len = true;
                ferric_engine_action_diagnostic_copy(engine, index, buf_ptr, buf_len, out_ptr)
            }
            3 => ferric_engine_get_fact_relation(engine, fact_id, buf_ptr, buf_len, out_ptr),
            4 => ferric_engine_get_fact_template_name(engine, fact_id, buf_ptr, buf_len, out_ptr),
            5 => ferric_engine_template_name(engine, index, buf_ptr, buf_len, out_ptr),
            6 => {
                ferric_engine_template_slot_name(engine, dangling, index, buf_ptr, buf_len, out_ptr)
            }
            7 => {
                ferric_engine_rule_info(engine, index, buf_ptr, buf_len, out_ptr, &raw mut salience)
            }
            8 => ferric_engine_current_module(engine, buf_ptr, buf_len, out_ptr),
            9 => ferric_engine_get_focus(engine, buf_ptr, buf_len, out_ptr),
            10 => ferric_engine_focus_stack_entry(engine, index, buf_ptr, buf_len, out_ptr),
            11 => ferric_engine_module_name(engine, index, buf_ptr, buf_len, out_ptr),
            12 => {
                assert!(ferric_engine_last_error(engine).is_null());
                FerricError::NullPointer
            }
            _ => {
                assert!(ferric_engine_get_output(engine, dangling).is_null());
                FerricError::NullPointer
            }
        }
    };
    assert_eq!(status, FerricError::NullPointer);
    assert!(global_message_is(Some("engine pointer is null")));
    assert_eq!(buf, orig);
    assert_eq!(salience, salience_init);
    if zeroes_out_len && !out_is_null {
        assert_eq!(out_len, 0);
    } else {
        assert_eq!(out_len, out_init);
    }
    kani::cover!(which == 0 && !out_is_null && out_init != 0);
    kani::cover!(which == 7 && !buf_is_null);
    kani::cover!(which == 13);
}
