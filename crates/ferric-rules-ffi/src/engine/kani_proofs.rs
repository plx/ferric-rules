//! Kani proof harnesses for `engine`: the buffer-copy helper
//! `copy_str_to_buffer`, the C-string argument decoder
//! `engine_c_str_to_str`, the null-handle behaviour of exported accessors,
//! `record_boundary_panic`, and `FerricSerializationFormat::from_raw` (see
//! docs/verification.md).
//!
//! # Running
//!
//! One harness at a time:
//!
//! ```text
//! cargo kani -Z stubbing -p ferric-rules-ffi --harness engine::kani_proofs::<name> --exact
//! ```
//!
//! plus `-Z c-ffi` for `engine_c_str_to_str_accepts_exactly_utf8_c_strings`
//! (`CStr::from_ptr` calls C `strlen`; with the flag CBMC's `strlen` model,
//! which carries its own pointer checks, is used) and `--features serde`
//! for `serialization_format_from_raw_accepts_exactly_documented_values`.
//!
//! # Trusted stubs (Kani 0.68 workarounds; production code is unchanged)
//!
//! - `catch_unwind` and `LocalKey::try_with`: the same stubs, with the same
//!   justification, as in error/kani_proofs.rs (repeated here because that
//!   module is private to `error`).
//! - `std::fmt::format` -> `stub_format`, returning the fixed text
//!   `FORMATTED`, in the harnesses that carry it. In the code they reach,
//!   `format!` only builds diagnostic text that is stored and never
//!   inspected, so statuses, `*out_len`, buffer contents and control flow
//!   are unaffected; what is not checked is the text of formatted
//!   diagnostics (see gaps).
//!
//! # What is proved, on the production code (bounds in brackets)
//!
//! - `copy_str_to_buffer_meets_contract_len{0..3}` and
//!   `copy_str_to_buffer_meets_contract_symbolic_len`: `copy_str_to_buffer`
//!   meets `spec_copy_present` (its doc at engine.rs:371-380, the `_copy`
//!   tables, docs/compatibility.md "Copy-to-Buffer Contract"): exact
//!   status, exact `*out_len` (length + 1 in every case), exact buffer
//!   contents (prefix of `min(len, buf_len - 1)` bytes, then NUL, all other
//!   caller bytes unchanged, nothing at or after `buf_len`), no access
//!   through a null `buf` for any `buf_len`; on success neither error
//!   channel changes; `InvalidArgument` (null `buf`, `buf_len > 0`)
//!   publishes exactly "non-zero buf_len with null buf" to both the engine
//!   snapshot and the global channel; `BufferTooSmall` publishes its
//!   formatted diagnostic to both (lib.rs "Error-channel
//!   synchronization"). Together with the `copy_error_to_buffer` harnesses
//!   this shows the two copy helpers agree on status, `*out_len` and
//!   buffer for every present message. [Every UTF-8 string of exactly
//!   0..=3 bytes; every ASCII string (NUL included) of every length <= 16;
//!   caller buffers of length + 2 (18) bytes; every `buf_len`; arbitrary
//!   prior engine and global messages and prior `*out_len`.]
//! - `engine_c_str_to_str_accepts_exactly_utf8_c_strings`: null gives
//!   `NullPointer`; otherwise `Ok` with a `&str` that aliases exactly the
//!   bytes before the first NUL iff they are well-formed UTF-8 (an oracle
//!   written from Unicode Table 3-7), with no diagnostic, and else
//!   `InvalidArgument`; every failure publishes the same diagnostic to both
//!   channels; no byte after the first NUL is read. [5-byte buffers of
//!   arbitrary bytes ending in NUL, so every C string of <= 4 bytes.]
//! - `null_engine_last_error_copy`, `null_engine_get_output_copy` (through
//!   the generated wrappers): with a null `engine`, `NullPointer`,
//!   "engine pointer is null" in the global channel only (lib.rs: failures
//!   before handle validation update only the global channel), no write
//!   to the caller buffer, 0 stored to a non-null `*out_len` as their
//!   contract tables state (engine.rs:614-625, 963-975), and the `channel`
//!   argument (passed dangling) never read. [3-byte buffer, null or not;
//!   any `buf_len`; `out_len` null or not.]
//! - `null_engine_borrowed_accessors_return_null`: `ferric_engine_last_error`
//!   and `ferric_engine_get_output` return null for a null `engine` and
//!   publish the same global diagnostic.
//! - `record_boundary_panic_ignores_null_engine`: the per-engine step of
//!   panic containment is a no-op for a null handle.
//! - `serialization_format_from_raw_accepts_exactly_documented_values`
//!   (feature `serde`): for every `u32`, `from_raw` accepts exactly 1 (JSON)
//!   and 2 (CBOR), rejecting the removed codec values 0, 3, 4 and all
//!   others; accepted values round-trip and map to the runtime format of
//!   the same name.
//!
//! # Gaps (with measurements)
//!
//! - No live engine. `ferric_engine_new` (with `RandomState::new` stubbed to
//!   fixed keys, since `getrandom` is unsupported) ran out of memory after
//!   1105 s at unwind 129: hashbrown's probe loop
//!   (`find_or_find_insert_index_inner`) in `Engine::new`'s map inserts is
//!   unrolled symbolically even for constant keys. Hence not checked:
//!   `write_value_to_ffi` (needs `&Engine`), and every live-handle path of
//!   the copy exports (`ferric_engine_last_error_copy` on a valid handle,
//!   `ferric_engine_get_output_copy` with output or a bad channel,
//!   `ferric_engine_action_diagnostic_copy`, the "standard buffer copy
//!   pattern" accessors). Their copying is done by the helpers proved here
//!   and in error/kani_proofs.rs; their own glue is not.
//! - Null-handle harnesses for the other copy exports did not complete:
//!   symbolic execution explores the infeasible valid-handle branch.
//!   `ferric_engine_action_diagnostic_copy` ran out of memory (after 207 s
//!   through the wrapper, 223 s calling the implementation directly; both
//!   without the `format` stub); `ferric_engine_get_fact_relation` was
//!   stopped after 7 minutes (wrapper, no `format` stub);
//!   `ferric_engine_get_focus`, `ferric_engine_template_name` and
//!   `ferric_engine_current_module` exceeded 5 minutes (implementation,
//!   with the `format` stub). Not attempted for the remaining accessors
//!   (`get_fact_template_name`, `template_slot_name`, `rule_info`,
//!   `focus_stack_entry`, `module_name`), which share the same shape.
//! - Formatted diagnostic text is not checked. Without the `format` stub,
//!   `copy_str_to_buffer` on a two-byte string did not finish in 15
//!   minutes; checking the exact "buffer too small" text for one concrete
//!   string and four concrete lengths did not finish in 10 minutes; the
//!   concrete "channel pointer is null" check ran out of solver memory, and
//!   the invalid-UTF-8 text did not finish in 10 minutes. Statuses and the
//!   publication of each failure to both channels are checked; the
//!   unformatted message "non-zero buf_len with null buf" is checked
//!   exactly.
//! - `ferric_engine_deserialize_as` with an unknown format: compiling a
//!   harness that reaches it (and so `Engine::deserialize`) exhausted the
//!   compiler's 7 GB memory limit.
//! - Strings are bounded as stated.

use super::*;
use crate::error::{clear_global_error, set_global_error, with_global_error};
use std::any::TypeId;
// Named only in `#[kani::stub]` attributes, which rustc's lints do not see.
#[allow(unused_imports)]
use std::fmt::format;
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

/// Text every `format!` produces under the formatting stub.
const FORMATTED: &str = "#";

/// TRUSTED stub for `std::fmt::format` (the function behind `format!`):
/// returns `FORMATTED`. In the functions checked with it, `format!` only
/// builds diagnostic text that is stored, never inspected (engine.rs:358,
/// 366, 408, 425), so control flow, statuses and buffer contents are
/// unaffected. What the stub hides is the diagnostic text, which is not
/// checked (see the module documentation): without the stub, symbolic
/// execution of `copy_str_to_buffer` on a two-byte string did not finish in
/// 15 minutes, and checking the text of a single concrete message did not
/// finish in 10 minutes or ran out of solver memory.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_format(_args: std::fmt::Arguments<'_>) -> String {
    String::from(FORMATTED)
}

// Used only by `LocalKeyStub`, which only `#[kani::stub]` attributes name.
#[allow(dead_code)]
static mut GLOBAL_ERROR_SLOT: RefCell<Option<String>> = RefCell::new(None);
#[allow(dead_code)]
static mut GLOBAL_CSTRING_SLOT: RefCell<Option<CString>> = RefCell::new(None);

/// Holder for the TRUSTED stub of `LocalKey::<T>::try_with` (same generic
/// shape as the original, which Kani requires): `Ok(f(&value))` with one
/// instance per thread-local of error.rs:55-58, selected by value type and
/// starting at its `const` initializer `RefCell::new(None)`. Any other key
/// is reported as a failure.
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
/// `copy_str_to_buffer`'s doc (engine.rs:371-380), the `_copy` tables
/// (engine.rs:614-625, 963-975) and docs/compatibility.md "Copy-to-Buffer Contract":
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
/// engine.rs:380) and any prior `*out_len`, on diagnostics with arbitrary
/// prior engine / global messages. Checks status, `*out_len` and buffer
/// against `spec_copy_present`, and the diagnostics: success leaves both
/// channels unchanged; `InvalidArgument` publishes "non-zero buf_len with
/// null buf" to both; `BufferTooSmall` publishes its (stubbed) formatted
/// diagnostic to both. Returns `(spec, buf_is_null, buf_len)`.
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
            assert!(both_channels_hold(&diagnostics, FORMATTED.as_bytes()));
        }
    }
    (spec, buf_is_null, buf_len)
}

macro_rules! copy_str_to_buffer_harnesses {
    ($($name:ident: $n:tt, $cap:literal, $unwind:literal;)*) => {$(
        /// `copy_str_to_buffer` meets the copy contract for every UTF-8
        /// string of this length, every caller buffer of `len + 2` bytes,
        /// null or not, every `buf_len` (any `usize` for a null `buf`) and
        /// every prior `*out_len`, and publishes each failure to both
        /// channels and nothing on success (see `run_copy_str_to_buffer`;
        /// the formatted diagnostic text itself is stubbed).
        #[kani::proof]
        #[kani::unwind($unwind)]
        #[kani::stub(catch_unwind, stub_catch_unwind)]
        #[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
        #[kani::stub(format, stub_format)]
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
    copy_str_to_buffer_meets_contract_len0: 0, 2, 31;
    copy_str_to_buffer_meets_contract_len1: 1, 3, 31;
    copy_str_to_buffer_meets_contract_len2: 2, 4, 31;
    copy_str_to_buffer_meets_contract_len3: 3, 5, 31;
}

/// `copy_str_to_buffer` meets the copy contract for ASCII strings (embedded
/// NUL included) of every symbolic length `<= 16`, with a caller buffer of
/// 18 bytes and every `buf_len`, including the publication of failures.
#[kani::proof]
#[kani::unwind(31)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
#[kani::stub(format, stub_format)]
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

/// `engine_c_str_to_str` on every C string of up to 4 content bytes (a
/// 5-byte buffer of arbitrary bytes whose last byte is NUL, so an earlier
/// NUL may end the string sooner; the documented precondition is a
/// NUL-terminated string or null): null gives `NullPointer`; otherwise it
/// returns `Ok` with a `&str` aliasing exactly the bytes before the first
/// NUL iff those bytes are well-formed UTF-8 (independent oracle, Unicode
/// Table 3-7), touching neither channel, and else `InvalidArgument`. Each
/// failure publishes its (formatted, here stubbed) diagnostic to both
/// channels. No byte past the first NUL is read (Kani's pointer checks: the
/// buffer ends at the forced NUL; run with `-Z c-ffi`).
#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
#[kani::stub(format, stub_format)]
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
        assert!(both_channels_hold(&diagnostics, FORMATTED.as_bytes()));
    } else if valid {
        let text = result.unwrap_or_default();
        assert_eq!(text.as_ptr(), raw.as_ptr());
        assert_eq!(text.len(), end);
        assert!(engine_message_is(&diagnostics, None));
        assert!(global_message_is(None));
    } else {
        assert_eq!(result, Err(FerricError::InvalidArgument));
        assert!(both_channels_hold(&diagnostics, FORMATTED.as_bytes()));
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

/// Symbolic arguments for one buffer-copy export call with a null engine.
struct NullEngineCall {
    orig: [u8; 3],
    buf: [u8; 3],
    buf_is_null: bool,
    buf_len: usize,
    out_init: usize,
    out_len: usize,
    out_is_null: bool,
    salience_init: i32,
    salience: i32,
}

impl NullEngineCall {
    fn new() -> Self {
        let orig: [u8; 3] = kani::any();
        let out_init: usize = kani::any();
        let salience_init: i32 = kani::any();
        if kani::any() {
            set_global_error(String::from("q"));
        }
        Self {
            orig,
            buf: orig,
            buf_is_null: kani::any(),
            buf_len: kani::any(),
            out_init,
            out_len: out_init,
            out_is_null: kani::any(),
            salience_init,
            salience: salience_init,
        }
    }

    fn buf_ptr(&mut self) -> *mut c_char {
        if self.buf_is_null {
            std::ptr::null_mut()
        } else {
            self.buf.as_mut_ptr().cast()
        }
    }

    fn out_ptr(&mut self) -> *mut usize {
        if self.out_is_null {
            std::ptr::null_mut()
        } else {
            &raw mut self.out_len
        }
    }

    /// The documented null-handle outcome: `NullPointer`, only the global
    /// channel updated, nothing written to the caller buffer or salience,
    /// and `*out_len` zeroed iff `zeroes_out_len` and it is non-null.
    fn check(&self, status: FerricError, zeroes_out_len: bool) {
        assert_eq!(status, FerricError::NullPointer);
        assert!(global_message_is(Some("engine pointer is null")));
        assert_eq!(self.buf, self.orig);
        assert_eq!(self.salience, self.salience_init);
        if zeroes_out_len && !self.out_is_null {
            assert_eq!(self.out_len, 0);
        } else {
            assert_eq!(self.out_len, self.out_init);
        }
        kani::cover!(!self.out_is_null && self.out_init != 0 && !self.buf_is_null);
        kani::cover!(self.out_is_null && self.buf_is_null);
    }
}

/// A dangling string argument: any read through it would be reported.
fn dangling_c_str() -> *const c_char {
    NonNull::<c_char>::dangling().as_ptr()
}

macro_rules! null_engine_copy_harnesses {
    ($($name:ident, zeroes_out_len = $zero:literal:
        |$c:ident, $engine:ident, $index:ident, $fact_id:ident| $call:expr;)*) => {$(
        /// With a null `engine`, this exported buffer-copy accessor (called
        /// through its generated panic-containment wrapper) returns
        /// `NullPointer`, publishes "engine pointer is null" to the global
        /// channel only (lib.rs: failures before handle validation update
        /// only the global channel), writes nothing to the caller buffer,
        /// never reads its string arguments (passed dangling), and stores 0
        /// to a non-null `*out_len` exactly for the accessors whose contract
        /// tables document it (`zeroes_out_len`); see the module docs.
        #[kani::proof]
        #[kani::unwind(24)]
        #[kani::stub(catch_unwind, stub_catch_unwind)]
        #[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
        #[kani::stub(format, stub_format)]
        fn $name() {
            let $engine: *const FerricEngine = std::ptr::null();
            let mut $c = NullEngineCall::new();
            let $index: usize = kani::any();
            let $fact_id: u64 = kani::any();
            let _ = ($index, $fact_id);
            let status = unsafe { $call };
            $c.check(status, $zero);
        }
    )*};
}

null_engine_copy_harnesses! {
    null_engine_last_error_copy, zeroes_out_len = true: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        ferric_engine_last_error_copy(engine, b, l, o)
    };
    null_engine_get_output_copy, zeroes_out_len = true: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        ferric_engine_get_output_copy(engine, dangling_c_str(), b, l, o)
    };
}

/// The borrowed accessors `ferric_engine_last_error` and
/// `ferric_engine_get_output` (through their wrappers) return null for a
/// null `engine` and publish "engine pointer is null" to the global channel;
/// the channel argument is never read (dangling).
#[kani::proof]
#[kani::unwind(24)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn null_engine_borrowed_accessors_return_null() {
    let engine: *const FerricEngine = std::ptr::null();
    let which: bool = kani::any();
    let ptr = unsafe {
        if which {
            ferric_engine_last_error(engine)
        } else {
            ferric_engine_get_output(engine, dangling_c_str())
        }
    };
    assert!(ptr.is_null());
    assert!(global_message_is(Some("engine pointer is null")));
    kani::cover!(which);
    kani::cover!(!which);
}

/// `record_boundary_panic` (the per-engine half of the panic-containment
/// path, engine.rs:321-328) with a null handle returns without touching any
/// memory or the global channel, so a contained panic in an export called
/// with a null `engine` cannot fault in the diagnostic step.
#[kani::proof]
#[kani::unwind(3)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn record_boundary_panic_ignores_null_engine() {
    let prior: bool = kani::any();
    if prior {
        set_global_error(String::from("q"));
    }
    unsafe { record_boundary_panic(std::ptr::null(), String::from("m")) };
    assert!(global_message_is(prior.then_some("q")));
    kani::cover!(prior);
    kani::cover!(!prior);
}

// ---------------------------------------------------------------------------
// Serialization format discriminants (feature "serde")
// ---------------------------------------------------------------------------

/// `FerricSerializationFormat::from_raw` accepts exactly the documented C
/// values (engine.rs:2715-2742, ferric.h `FERRIC_SERIALIZATION_FORMAT_*`
/// assertions): 1 is JSON and 2 is CBOR; every other `u32`, including the
/// removed codec values 0, 3 and 4, is rejected. Accepted values round-trip
/// (`as u32`) and map to the runtime format of the same name.
#[cfg(feature = "serde")]
#[kani::proof]
fn serialization_format_from_raw_accepts_exactly_documented_values() {
    let raw: u32 = kani::any();
    let parsed = FerricSerializationFormat::from_raw(raw);
    match raw {
        1 => assert_eq!(parsed, Some(FerricSerializationFormat::Json)),
        2 => assert_eq!(parsed, Some(FerricSerializationFormat::Cbor)),
        _ => assert_eq!(parsed, None),
    }
    if let Some(format) = parsed {
        assert_eq!(format as u32, raw);
        let runtime = format.to_runtime();
        assert_eq!(
            runtime == ferric_rules_runtime::SerializationFormat::Json,
            raw == 1
        );
        assert_eq!(
            runtime == ferric_rules_runtime::SerializationFormat::Cbor,
            raw == 2
        );
    }
    kani::cover!(parsed.is_some());
    kani::cover!(parsed.is_none() && raw == 4);
    kani::cover!(parsed.is_none() && raw > 4);
}
