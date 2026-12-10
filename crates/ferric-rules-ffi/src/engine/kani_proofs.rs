//! Kani proof harnesses for `engine`: the buffer-copy helper
//! `copy_str_to_buffer`, the C-string argument decoder
//! `engine_c_str_to_str`, the null-handle behaviour of exported accessors,
//! the diagnostics-only paths of the error accessors on live handles,
//! `record_boundary_panic`, the admission guard's rejection path, and
//! `FerricSerializationFormat::from_raw` (see docs/verification.md).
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
//! and `engine_c_str_to_str_reads_nothing_past_nul_len*` (`CStr::from_ptr`
//! calls C `strlen`; with the flag CBMC's `strlen` model is used) and
//! `--features serde`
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
//! - `<CString as Default>::default` -> `stub_cstring_default` (the empty C
//!   string, as std documents it), only in
//!   `live_engine_borrowed_error_null_or_empty_for_nul`: the real function
//!   uses a `c""` literal, which Kani 0.68 does not support.
//!
//! # Partially initialised live handles (abstraction)
//!
//! `Engine::new` is intractable (see gaps), so live-handle harnesses use
//! `partial_handle`: a `FerricEngine` allocation in which only
//! `diagnostics` and `call_active` are initialised. This is faithful for
//! code that, by the documented design, projects only those fields (cited
//! at `partial_handle`): the error accessors, `ferric_engine_clear_error`,
//! `record_boundary_panic` and the admission guard's rejection path. Kani's
//! default checks do not track initialisation, so these harnesses do not
//! themselves prove that no other field is read; every output is checked.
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
//!   channels; bytes after the first NUL do not affect the result. [5-byte
//!   buffers of arbitrary bytes ending in NUL, so every C string of <= 4
//!   bytes.]
//! - `engine_c_str_to_str_reads_nothing_past_nul_len{0..4}`: the same
//!   result characterization for C strings of exactly 0..=4 non-NUL bytes
//!   stored in a buffer that ends at the terminator, so Kani's pointer
//!   checks show that the decoder reads nothing past the NUL (the 5-byte
//!   harness cannot show this for shorter strings: an unconditional 2-byte
//!   lookahead mutation passes it and fails `..._len0`).
//! - `null_engine_last_error_copy`, `null_engine_get_output_copy` (through
//!   the generated wrappers): with a null `engine`, `NullPointer`,
//!   "engine pointer is null" in the global channel only (lib.rs: failures
//!   before handle validation update only the global channel), no write
//!   to the caller buffer, 0 stored to a non-null `*out_len` as their
//!   contract tables state (engine.rs:620-631, 967-979), and the `channel`
//!   argument (passed dangling) never read. [3-byte buffer, null or not;
//!   any `buf_len`; `out_len` null or not.]
//! - `null_engine_borrowed_accessors_return_null`: `ferric_engine_last_error`
//!   and `ferric_engine_get_output` return null for a null `engine` and
//!   publish the same global diagnostic.
//! - `record_boundary_panic_ignores_null_engine`: the per-engine step of
//!   panic containment is a no-op for a null handle.
//! - `live_engine_last_error_copy_meets_contract` (partial handle, through
//!   the wrapper): `ferric_engine_last_error_copy` meets the copy contract
//!   (`spec_copy`, table at engine.rs:620-631) on the engine snapshot:
//!   exact status, `*out_len` and buffer. A null `out_len` gives
//!   `InvalidArgument` and writes nothing to the caller. No call changes
//!   either channel or the admission flag: like the global variant, the
//!   reader never replaces the message it reads (regression: a null
//!   `out_len` used to publish "out_len pointer is null" to both channels,
//!   replacing the snapshot that was to be read). [Snapshot none or every ASCII
//!   message of length <= 3, NUL included; 5-byte buffer, null or not;
//!   every `buf_len`; `out_len` null or not; prior global state empty or
//!   set.]
//! - `live_engine_borrowed_error_survives_{error_write,clear,copy,global_write}`
//!   (partial handle): `ferric_engine_last_error` returns the snapshot bytes
//!   and a NUL, and the pointer stays readable with the old message after
//!   an engine error write (`record_boundary_panic`), a
//!   `ferric_engine_clear_error`, a `ferric_engine_last_error_copy` size
//!   query or a global error write, as ferric.h OWNERSHIP AND LIFETIME
//!   item 2 documents. [One concrete message, see gaps.]
//! - `live_engine_borrowed_error_null_or_empty_for_nul` (partial handle,
//!   `CString::default` stubbed): null for an empty snapshot; for a
//!   snapshot with an interior NUL, a pointer to the EMPTY string while the
//!   snapshot keeps the full message (undocumented; characterization).
//!   [Concrete snapshots.]
//! - `live_engine_record_boundary_panic_and_clear_error` (partial handle):
//!   `record_boundary_panic` stores exactly the message in the engine
//!   snapshot and leaves the global channel alone; `ferric_engine_clear_error`
//!   then returns `Ok` and empties the snapshot; neither touches the
//!   admission flag, so both work during an active call. [Every ASCII
//!   message of length <= 3, NUL included; prior engine / global states
//!   empty or set; call active or not.]
//! - `live_engine_reentrant_output_copy_is_rejected` (partial handle with an
//!   active call): `ferric_engine_get_output_copy` returns `InternalError`,
//!   zeroes a non-null `*out_len`, leaves the buffer alone, publishes the
//!   exact reentrancy diagnostic to both channels, does not read the
//!   channel argument (dangling) and leaves the active call's guard held.
//!   [3-byte buffer, null or not; any `buf_len`; `out_len` null or not.]
//! - `serialization_format_from_raw_accepts_exactly_documented_values`
//!   (feature `serde`): for every `u32`, `from_raw` accepts exactly 1 (JSON)
//!   and 2 (CBOR), rejecting the removed codec values 0, 3, 4 and all
//!   others; accepted values round-trip and map to the runtime format of
//!   the same name.
//!
//! # Gaps (with measurements)
//!
//! - No runtime `Engine`. `ferric_engine_new` (with `RandomState::new`
//!   stubbed to fixed keys, since `getrandom` is unsupported) ran out of
//!   memory after 1105 s at unwind 129: hashbrown's probe loop
//!   (`find_or_find_insert_index_inner`) in `Engine::new`'s map inserts is
//!   unrolled symbolically even for constant keys. Partially initialised
//!   handles (above) reach only the diagnostics-only paths. Hence not
//!   checked: `write_value_to_ffi` (needs `&Engine`), and every path that
//!   reads the runtime (`ferric_engine_get_output_copy` past admission: with
//!   output, a bad channel or no output; `ferric_engine_action_diagnostic_copy`;
//!   the "standard buffer copy pattern" accessors). Their copying is done by
//!   the helpers proved here and in error/kani_proofs.rs; their own glue is
//!   not.
//! - The borrowed-accessor lifetime harnesses use one concrete message and
//!   one fixed follow-up call each: with a symbolic message, or a symbolic
//!   choice of follow-up call, CBMC ran out of memory in propositional
//!   reduction (after about 15-30 s under the 7 GB limit).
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
use std::mem::MaybeUninit;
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
/// (engine.rs:620-631, 967-979) and docs/compatibility.md "Copy-to-Buffer Contract":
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

/// The full copy contract of the error-copy exports, including the "No
/// error stored" row of the table at engine.rs:620-631 (`NotFound`,
/// `*out_len = 0`, nothing written); a present message follows
/// `spec_copy_present`.
fn spec_copy(msg_len: Option<usize>, buf_is_null: bool, buf_len: usize) -> CopySpec {
    match msg_len {
        None => CopySpec {
            status: FerricError::NotFound,
            out_len: 0,
            copied: 0,
            nul_at: None,
        },
        Some(len) => spec_copy_present(len, buf_is_null, buf_len),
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
/// channels. Bytes after the first NUL do not influence the result. Kani's
/// pointer checks only show that no byte past the 5-byte buffer is read;
/// that nothing past the first NUL is read is shown by
/// `engine_c_str_to_str_reads_nothing_past_nul_len*` (run with `-Z c-ffi`).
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
        assert!(result.is_ok());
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

macro_rules! c_str_exact_harnesses {
    ($($name:ident: $n:tt, $unwind:literal;)*) => {$(
        /// `engine_c_str_to_str` on a C string of exactly this many content
        /// bytes (all non-zero, arbitrary otherwise), stored in a buffer
        /// that ends at its NUL terminator. The buffer has no byte after the
        /// NUL, so Kani's pointer checks (and CBMC's `strlen` model under
        /// `-Z c-ffi`) show that the decoder reads nothing past the
        /// terminator, a property the 5-byte harness above cannot show for
        /// strings shorter than 4 bytes. The result is also checked: `Ok`
        /// aliasing all content bytes iff they are well-formed UTF-8
        /// (`spec_utf8_valid`), with no diagnostic; else `InvalidArgument`
        /// published to both channels.
        #[kani::proof]
        #[kani::unwind($unwind)]
        #[kani::stub(catch_unwind, stub_catch_unwind)]
        #[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
        #[kani::stub(format, stub_format)]
        fn $name() {
            let mut raw: [u8; $n + 1] = kani::any();
            for byte in &raw[..$n] {
                kani::assume(*byte != 0);
            }
            raw[$n] = 0;
            let diagnostics = Mutex::new(EngineDiagnostics::new());
            clear_global_error();

            let result =
                unsafe { engine_c_str_to_str(raw.as_ptr().cast(), "channel", &diagnostics) };

            let valid = spec_utf8_valid(&raw[..$n]);
            match result {
                Ok(text) => {
                    assert!(valid);
                    assert_eq!(text.as_ptr(), raw.as_ptr());
                    assert_eq!(text.len(), $n);
                    assert!(engine_message_is(&diagnostics, None));
                    assert!(global_message_is(None));
                }
                Err(code) => {
                    assert!(!valid);
                    assert_eq!(code, FerricError::InvalidArgument);
                    assert!(both_channels_hold(&diagnostics, FORMATTED.as_bytes()));
                }
            }
            kani::cover!(valid);
            c_str_content_covers!($n, raw, valid);
        }
    )*};
}

/// Covers that need content bytes: an invalid string (at least one byte)
/// and a valid multi-byte character (at least two).
macro_rules! c_str_content_covers {
    (0, $raw:ident, $valid:ident) => {};
    (1, $raw:ident, $valid:ident) => {
        kani::cover!(!$valid);
    };
    ($n:literal, $raw:ident, $valid:ident) => {
        kani::cover!(!$valid);
        kani::cover!($valid && $raw[0] >= 0x80);
    };
}

c_str_exact_harnesses! {
    engine_c_str_to_str_reads_nothing_past_nul_len0: 0, 3;
    engine_c_str_to_str_reads_nothing_past_nul_len1: 1, 4;
    engine_c_str_to_str_reads_nothing_past_nul_len2: 2, 5;
    engine_c_str_to_str_reads_nothing_past_nul_len3: 3, 6;
    engine_c_str_to_str_reads_nothing_past_nul_len4: 4, 7;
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
}

impl NullEngineCall {
    fn new() -> Self {
        let orig: [u8; 3] = kani::any();
        let out_init: usize = kani::any();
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
    /// channel updated, nothing written to the caller buffer,
    /// and `*out_len` zeroed iff `zeroes_out_len` and it is non-null.
    fn check(&self, status: FerricError, zeroes_out_len: bool) {
        assert_eq!(status, FerricError::NullPointer);
        assert!(global_message_is(Some("engine pointer is null")));
        assert_eq!(self.buf, self.orig);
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
// Live handles with only the diagnostic fields initialised
// ---------------------------------------------------------------------------

/// A live raw-engine handle in which only `diagnostics` (engine error
/// snapshot `engine_error`, no borrowed C string) and `call_active` are
/// initialised; the runtime `Engine`, the continuation flag and the output
/// cache are left uninitialised and are never dropped.
///
/// This is how a live handle is obtained without `Engine::new` (intractable,
/// see the module documentation). It is faithful for code that touches only
/// those two fields, which is the documented design: production accessors
/// never form a reference to the whole handle and project individual fields
/// (engine.rs:42-45, `validate_engine_ptr` at engine.rs:146-151); the
/// error accessors and `record_boundary_panic` deliberately skip
/// active-call admission and project only `diagnostics` (engine.rs:321-328,
/// 583-584, 638-660, 669-676); and the admission guard projects only
/// `call_active` before it rejects a call (engine.rs:242-261, 289-303). The
/// harnesses using it do not prove the absence of reads of the
/// uninitialised fields (Kani's default checks do not track
/// initialisation); they do check every output.
fn partial_handle(engine_error: Option<&str>, call_active: bool) -> Box<MaybeUninit<FerricEngine>> {
    let mut handle = Box::<FerricEngine>::new_uninit();
    let raw = handle.as_mut_ptr();
    let mut state = EngineDiagnostics::new();
    if let Some(message) = engine_error {
        state.error_state.set(message.to_string());
    }
    unsafe {
        std::ptr::addr_of_mut!((*raw).diagnostics).write(Mutex::new(state));
        std::ptr::addr_of_mut!((*raw).call_active).write(AtomicBool::new(call_active));
    }
    handle
}

/// The diagnostics of a handle built by `partial_handle`.
fn handle_diagnostics(handle: &MaybeUninit<FerricEngine>) -> &Mutex<EngineDiagnostics> {
    unsafe { &*std::ptr::addr_of!((*handle.as_ptr()).diagnostics) }
}

/// The admission flag of a handle built by `partial_handle`.
fn handle_call_active(handle: &MaybeUninit<FerricEngine>) -> bool {
    unsafe { (*std::ptr::addr_of!((*handle.as_ptr()).call_active)).load(Ordering::Relaxed) }
}

/// `ferric_engine_last_error_copy` on a live handle (through its generated
/// wrapper) meets the documented copy contract (table at engine.rs:620-631,
/// "Same contract as `ferric_last_error_global_copy`") on the engine's
/// error snapshot: exact status, `*out_len` and buffer contents for every
/// snapshot state (none, or every ASCII message of length <= 3, NUL
/// included), null or non-null `buf` (5 bytes), every `buf_len` and any
/// prior `*out_len`. A null `out_len` gives `InvalidArgument` with nothing
/// written to the caller. In every case, the null-`out_len` one included,
/// the call changes neither channel (engine.rs doc of
/// `ferric_engine_last_error_copy` and lib.rs "Error-channel
/// synchronization": an error reader never replaces the message it reads,
/// as for `ferric_last_error_global_copy`) and does not take the admission
/// guard. Regression: a null `out_len` used to publish "out_len pointer is
/// null" to both channels, replacing the snapshot that was to be read.
#[kani::proof]
#[kani::unwind(25)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn live_engine_last_error_copy_meets_contract() {
    let bytes: [u8; 3] = kani::any();
    let text = any_ascii_prefix(&bytes, kani::any());
    let present: bool = kani::any();
    let handle = partial_handle(present.then_some(text), false);
    let engine: *const FerricEngine = handle.as_ptr();
    let global_prior: bool = kani::any();
    if global_prior {
        set_global_error(String::from("q"));
    }

    let orig: [u8; 5] = kani::any();
    let mut buf = orig;
    let buf_is_null: bool = kani::any();
    let buf_len: usize = kani::any();
    if !buf_is_null {
        kani::assume(buf_len <= 5);
    }
    let buf_ptr: *mut c_char = if buf_is_null {
        std::ptr::null_mut()
    } else {
        buf.as_mut_ptr().cast()
    };
    let out_is_null: bool = kani::any();
    let out_init: usize = kani::any();
    let mut out_len = out_init;
    let out_ptr: *mut usize = if out_is_null {
        std::ptr::null_mut()
    } else {
        &raw mut out_len
    };

    let status = unsafe { ferric_engine_last_error_copy(engine, buf_ptr, buf_len, out_ptr) };

    let diagnostics = handle_diagnostics(&handle);
    if out_is_null {
        assert_eq!(status, FerricError::InvalidArgument);
        assert_eq!(out_len, out_init);
        assert_eq!(buf, orig);
    } else {
        let spec = spec_copy(present.then_some(text.len()), buf_is_null, buf_len);
        assert_eq!(status, spec.status);
        assert_eq!(out_len, spec.out_len);
        check_buffer(spec, text.as_bytes(), &orig, &buf, buf_len);
    }
    assert!(engine_message_is(diagnostics, present.then_some(text)));
    assert!(global_message_is(global_prior.then_some("q")));
    assert!(!handle_call_active(&handle));

    kani::cover!(out_is_null && present);
    kani::cover!(!out_is_null && !present && status == FerricError::NotFound);
    kani::cover!(!out_is_null && present && buf_is_null && status == FerricError::Ok);
    kani::cover!(present && text.len() == 3 && !buf_is_null && status == FerricError::Ok);
    kani::cover!(present && text.len() == 3 && buf_len == 2 && !out_is_null);
    kani::cover!(present && text.as_bytes().contains(&0) && status == FerricError::Ok);
    kani::cover!(!out_is_null && status == FerricError::InvalidArgument);
}

/// Message stored in the engine snapshot by the borrowed-accessor lifetime
/// harnesses. It is concrete: with a symbolic message, or with a symbolic
/// choice of the follow-up call, these harnesses ran out of memory in
/// CBMC's propositional reduction (the 2720-byte partially initialised
/// handle is rewritten by every diagnostics lock). The accessor's code
/// path depends on the content only through the interior-NUL check.
const BORROWED: &str = "ab";

macro_rules! live_borrowed_last_error_harnesses {
    ($($name:ident: $what:literal, |$engine:ident| $op:expr, $after:expr;)*) => {$(
        /// The borrowed accessor `ferric_engine_last_error` on a live
        /// handle (through its wrapper) returns a pointer to exactly the
        /// snapshot bytes and a NUL, without changing either channel. Its
        /// documented lifetime then holds across
        #[doc = $what]
        /// (ferric.h OWNERSHIP AND LIFETIME item 2: the pointer "remains
        /// valid until the next borrowed read on that engine or engine
        /// destruction; error writers and the copy API do not invalidate
        /// it"): afterwards the pointer still reads the old message (a
        /// freed buffer would be reported by Kani's pointer checks), and
        /// the snapshot is the one that call leaves. [Concrete message
        /// `BORROWED`, see there.]
        #[kani::proof]
        #[kani::unwind(6)]
        #[kani::stub(catch_unwind, stub_catch_unwind)]
        #[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
        fn $name() {
            let handle = partial_handle(Some(BORROWED), false);
            let $engine: *const FerricEngine = handle.as_ptr();
            clear_global_error();

            let ptr = unsafe { ferric_engine_last_error($engine) };
            assert!(!ptr.is_null());
            assert!(global_message_is(None));

            $op;

            let expected: Option<&str> = $after;
            assert!(engine_message_is(handle_diagnostics(&handle), expected));
            let mut i = 0;
            while i < BORROWED.len() {
                assert_eq!(unsafe { *ptr.add(i) }.cast_unsigned(), BORROWED.as_bytes()[i]);
                i += 1;
            }
            assert_eq!(unsafe { *ptr.add(BORROWED.len()) }, 0);
        }
    )*};
}

live_borrowed_last_error_harnesses! {
    live_engine_borrowed_error_survives_error_write:
        "an engine error write (`record_boundary_panic`, the per-engine writer of panic containment)",
        |engine| unsafe { record_boundary_panic(engine, String::from("zz")) },
        Some("zz");
    live_engine_borrowed_error_survives_clear:
        "`ferric_engine_clear_error`",
        |engine| assert_eq!(
            unsafe { ferric_engine_clear_error(engine.cast_mut()) },
            FerricError::Ok
        ),
        None;
    live_engine_borrowed_error_survives_copy:
        "a size query through `ferric_engine_last_error_copy`",
        |engine| {
            let mut needed = 0usize;
            let status = unsafe {
                ferric_engine_last_error_copy(engine, std::ptr::null_mut(), 0, &raw mut needed)
            };
            assert_eq!(status, FerricError::Ok);
            assert_eq!(needed, BORROWED.len() + 1);
        },
        Some(BORROWED);
    live_engine_borrowed_error_survives_global_write:
        "a global error write",
        |engine| {
            let _ = engine;
            set_global_error(String::from("zz"));
        },
        Some(BORROWED);
}

/// TRUSTED stub for `<CString as Default>::default` (the empty C string,
/// as std documents it), built without the `c""` literal Kani 0.68 does
/// not support; same stub as in error/kani_proofs.rs.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_cstring_default() -> CString {
    CString::new(Vec::<u8>::new()).expect("an empty vector has no NUL")
}

/// `ferric_engine_last_error` on a live handle: null for an empty snapshot;
/// and, characterizing undocumented behaviour, a non-null pointer to the
/// EMPTY string when the snapshot contains an interior NUL (engine.rs:593,
/// `unwrap_or_default`), while the snapshot keeps the full message (which
/// `ferric_engine_last_error_copy` returns exactly,
/// `live_engine_last_error_copy_meets_contract`). [Concrete snapshots
/// `None` and "a\0b"; see `BORROWED` for why concrete.]
#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
#[kani::stub(<CString as std::default::Default>::default, stub_cstring_default)]
fn live_engine_borrowed_error_null_or_empty_for_nul() {
    let empty = partial_handle(None, false);
    assert!(unsafe { ferric_engine_last_error(empty.as_ptr()) }.is_null());

    let handle = partial_handle(Some("a\0b"), false);
    let ptr = unsafe { ferric_engine_last_error(handle.as_ptr()) };
    assert!(!ptr.is_null());
    assert_eq!(unsafe { *ptr }, 0);
    assert!(engine_message_is(handle_diagnostics(&handle), Some("a\0b")));
}

/// `record_boundary_panic` on a live handle (the per-engine half of panic
/// containment, engine.rs:321-328) stores exactly the containment message
/// in the engine snapshot, replacing any earlier one, and leaves the global
/// channel to `boundary::invoke`; `ferric_engine_clear_error` (through its
/// wrapper) then returns `Ok` and empties the snapshot without touching the
/// global channel. Neither takes the admission guard, so both also work
/// while a runtime call is active (the reentrant host-callback case).
#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn live_engine_record_boundary_panic_and_clear_error() {
    let bytes: [u8; 3] = kani::any();
    let text = any_ascii_prefix(&bytes, kani::any());
    let engine_prior: bool = kani::any();
    let active: bool = kani::any();
    let handle = partial_handle(engine_prior.then_some("p"), active);
    let engine: *const FerricEngine = handle.as_ptr();
    let global_prior: bool = kani::any();
    if global_prior {
        set_global_error(String::from("q"));
    }

    unsafe { record_boundary_panic(engine, text.to_string()) };
    assert!(engine_message_is(handle_diagnostics(&handle), Some(text)));
    assert!(global_message_is(global_prior.then_some("q")));

    let status = unsafe { ferric_engine_clear_error(engine.cast_mut()) };
    assert_eq!(status, FerricError::Ok);
    assert!(engine_message_is(handle_diagnostics(&handle), None));
    assert!(global_message_is(global_prior.then_some("q")));
    assert_eq!(handle_call_active(&handle), active);

    kani::cover!(engine_prior && active && text.len() == 3);
    kani::cover!(!engine_prior && !active && text.is_empty());
    kani::cover!(global_prior && text.as_bytes().contains(&0));
}

/// The admission guard rejects an overlapping or reentrant runtime call: on
/// a live handle whose runtime call is already active,
/// `ferric_engine_get_output_copy` (through its wrapper) returns
/// `InternalError` before touching the runtime engine or the channel
/// argument (passed dangling), stores 0 to a non-null `*out_len` (table at
/// engine.rs:967-979: every failure before the copy reports 0), leaves the
/// caller buffer untouched, publishes the reentrancy diagnostic to both
/// channels (lib.rs "Error-channel synchronization"), and leaves the guard
/// held by the active call (engine.rs:242-261).
#[kani::proof]
#[kani::unwind(132)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn live_engine_reentrant_output_copy_is_rejected() {
    let engine_prior: bool = kani::any();
    let handle = partial_handle(engine_prior.then_some("p"), true);
    let engine: *const FerricEngine = handle.as_ptr();
    let mut c = NullEngineCall::new();
    let (b, l, o) = (c.buf_ptr(), c.buf_len, c.out_ptr());

    let status = unsafe { ferric_engine_get_output_copy(engine, dangling_c_str(), b, l, o) };

    assert_eq!(status, FerricError::InternalError);
    assert_eq!(c.buf, c.orig);
    if c.out_is_null {
        assert_eq!(c.out_len, c.out_init);
    } else {
        assert_eq!(c.out_len, 0);
    }
    assert!(both_channels_hold(
        handle_diagnostics(&handle),
        b"overlapping or reentrant call on a raw engine is not supported; only per-engine error accessors may be called from a host callback"
    ));
    assert!(handle_call_active(&handle));
    kani::cover!(!c.out_is_null && c.out_init != 0 && !c.buf_is_null);
    kani::cover!(c.out_is_null && engine_prior);
}

// ---------------------------------------------------------------------------
// Serialization format discriminants (feature "serde")
// ---------------------------------------------------------------------------

/// `FerricSerializationFormat::from_raw` accepts exactly the documented C
/// values (engine.rs:2719-2746, ferric.h `FERRIC_SERIALIZATION_FORMAT_*`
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
