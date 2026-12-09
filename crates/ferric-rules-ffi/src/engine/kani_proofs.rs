//! Kani proof harnesses for `engine` (see docs/verification.md).
//!
//! (module documentation is completed once all runs are recorded)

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
const FORMATTED: &str = "<formatted diagnostic>";

/// TRUSTED stub for `std::fmt::format` (the function behind `format!`):
/// returns `FORMATTED`. In the functions checked with it, `format!` only
/// builds diagnostic text that is stored, never inspected (engine.rs:362,
/// 371, 409, 421), so control flow, statuses and buffer contents are
/// unaffected; what the stub hides is the text, which is checked separately
/// on concrete inputs without the stub. Symbolic integer formatting made
/// symbolic execution exceed 15 minutes for a two-byte string.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_format(_args: std::fmt::Arguments<'_>) -> String {
    String::from(FORMATTED)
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
        _ => assert!(both_channels_hold(&diagnostics, FORMATTED.as_bytes())),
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
        /// the diagnostic text is checked in
        /// `copy_str_to_buffer_diagnostic_text`).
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

/// The text of the `BufferTooSmall` diagnostic is exactly "output buffer is
/// too small: need <needed> bytes, got <buf_len>" (engine.rs:409, 421) on
/// both channels, with `needed` = length + 1 [the string "abc" and every
/// `buf_len` in 0..=3, each value concrete; no formatting stub].
#[kani::proof]
#[kani::unwind(70)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn copy_str_to_buffer_diagnostic_text() {
    let mut buf = [0u8; 3];
    let mut out_len = 0usize;
    for buf_len in 0..=3 {
        let diagnostics = Mutex::new(EngineDiagnostics::new());
        let status = unsafe {
            copy_str_to_buffer(
                "abc",
                buf.as_mut_ptr().cast(),
                buf_len,
                &raw mut out_len,
                &diagnostics,
            )
        };
        assert_eq!(status, FerricError::BufferTooSmall);
        assert!(both_channels_hold(
            &diagnostics,
            &too_small_message(4, buf_len)
        ));
    }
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
/// failure publishes its diagnostic to both channels (text stubbed here;
/// see `engine_c_str_to_str_diagnostic_text`). No byte past the first NUL
/// is read (Kani's pointer checks: the buffer ends at the forced NUL).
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

/// The diagnostics of `engine_c_str_to_str` name the argument: a null
/// pointer publishes exactly "channel pointer is null" to both channels,
/// and the invalid C string `"\xC3("` publishes a message starting with
/// "channel is not valid UTF-8: " to both (no formatting stub).
#[kani::proof]
#[kani::unwind(80)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn engine_c_str_to_str_diagnostic_text() {
    let diagnostics = Mutex::new(EngineDiagnostics::new());
    let result = unsafe { engine_c_str_to_str(std::ptr::null(), "channel", &diagnostics) };
    assert_eq!(result, Err(FerricError::NullPointer));
    assert!(both_channels_hold(&diagnostics, b"channel pointer is null"));

    let raw = [0xC3u8, b'(', 0];
    let diagnostics = Mutex::new(EngineDiagnostics::new());
    let result = unsafe { engine_c_str_to_str(raw.as_ptr().cast(), "channel", &diagnostics) };
    assert_eq!(result, Err(FerricError::InvalidArgument));
    let engine_text = lock_unpoisoned(&diagnostics)
        .error_state
        .message()
        .map(str::to_owned)
        .unwrap_or_default();
    assert!(engine_text.starts_with("channel is not valid UTF-8: "));
    assert!(global_message_is(Some(&engine_text)));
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
    null_engine_action_diagnostic_copy, zeroes_out_len = true: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        __ferric_ffi_impl_ferric_engine_action_diagnostic_copy(engine, index, b, l, o)
    };
    null_engine_get_fact_relation, zeroes_out_len = false: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        __ferric_ffi_impl_ferric_engine_get_fact_relation(engine, fact_id, b, l, o)
    };
    null_engine_get_fact_template_name, zeroes_out_len = false: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        __ferric_ffi_impl_ferric_engine_get_fact_template_name(engine, fact_id, b, l, o)
    };
    null_engine_template_name, zeroes_out_len = false: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        __ferric_ffi_impl_ferric_engine_template_name(engine, index, b, l, o)
    };
    null_engine_template_slot_name, zeroes_out_len = false: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        __ferric_ffi_impl_ferric_engine_template_slot_name(engine, dangling_c_str(), index, b, l, o)
    };
    null_engine_rule_info, zeroes_out_len = false: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        let s = &raw mut c.salience;
        __ferric_ffi_impl_ferric_engine_rule_info(engine, index, b, l, o, s)
    };
    null_engine_current_module, zeroes_out_len = false: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        __ferric_ffi_impl_ferric_engine_current_module(engine, b, l, o)
    };
    null_engine_get_focus, zeroes_out_len = false: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        __ferric_ffi_impl_ferric_engine_get_focus(engine, b, l, o)
    };
    null_engine_focus_stack_entry, zeroes_out_len = false: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        __ferric_ffi_impl_ferric_engine_focus_stack_entry(engine, index, b, l, o)
    };
    null_engine_module_name, zeroes_out_len = false: |c, engine, index, fact_id| {
        let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());
        __ferric_ffi_impl_ferric_engine_module_name(engine, index, b, l, o)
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
