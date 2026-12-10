//! Kani proof harnesses for `error`: the copy-to-buffer helper, the
//! thread-local global error channel and `EngineErrorState`, the exported
//! global accessors, and the `FerricError` codes (see docs/verification.md).
//!
//! # Running
//!
//! One harness at a time:
//!
//! ```text
//! cargo kani -Z stubbing -p ferric-rules-ffi --harness error::kani_proofs::<name> --exact
//! ```
//!
//! # Trusted stubs (Kani 0.68 workarounds; production code is unchanged)
//!
//! - `std::panic::catch_unwind` -> `stub_catch_unwind` (`Ok(f())`). Kani
//!   0.68's compiler crashes (internal compiler error, intrinsics.rs:243,
//!   on the `catch_unwind` intrinsic) whenever one is reachable: from every
//!   exported wrapper (`boundary::invoke`) and from std's thread-local
//!   destructor machinery (`std::rt::thread_cleanup`). For an execution in
//!   which `f` returns, the stub is exact. A panic inside `f` is not caught:
//!   Kani reports it as a failed check, so the stub cannot hide a panic.
//! - `LocalKey::<T>::try_with` -> `LocalKeyStub::<T>::try_with`. The first
//!   real access registers the slot's destructor; std's fallback path calls
//!   `pthread_key_create`, a foreign call Kani does not support (with
//!   `-Z c-ffi`, CBMC rejects its signature). The stub keeps one static
//!   instance per value type of error.rs:55-58, starting at the `const`
//!   initializer `RefCell::new(None)`, and returns `Ok(f(&instance))`, which
//!   is std's documented result of `try_with` on a live key. A harness is
//!   one thread that never exits, so destructors never run. `with` (used by
//!   `set_global_error`, `with_global_error`, ...) reaches the stub through
//!   std's own `with` -> `try_with`. All production code above the slot
//!   lookup (`borrow_mut`, `try_borrow_mut`, assignment, `as_deref`, the
//!   `CString` cache) runs unmodified. Not modelled: the `AccessError` case
//!   (access during thread teardown).
//! - `<CString as Default>::default` -> `stub_cstring_default` (the empty C
//!   string, as std documents it), only in
//!   `global_borrowed_accessor_nul_message_yields_empty_string` and
//!   `global_borrowed_pointer_reused_exactly_while_text_unchanged`: the real
//!   function uses a `c""` literal, which Kani 0.68 does not support.
//!
//! # What is proved, on the production code (bounds in brackets)
//!
//! - `copy_error_to_buffer_meets_contract_len{0..4}` and
//!   `copy_error_to_buffer_meets_contract_symbolic_len`: `copy_error_to_buffer`
//!   meets `spec_copy`, written from the contract table at error.rs:240-253
//!   (repeated in ferric.h and docs/compatibility.md "Copy-to-Buffer
//!   Contract"): exact status; exact `*out_len` (0 without a message, else
//!   message length + 1, also when truncating); exact buffer contents: the
//!   first `min(len, buf_len - 1)` message bytes (embedded NUL copied
//!   verbatim), then NUL, and every other caller byte unchanged, in
//!   particular nothing at or after `buf_len`. Hence a non-empty buffer that
//!   receives a message is NUL-terminated within `buf_len`, truncation is
//!   never `Ok`, and a null `buf` is never touched for any `buf_len`. Kani's
//!   default pointer, bounds and overflow checks hold throughout. [Every
//!   UTF-8 message of exactly 0..=4 bytes and every ASCII message (NUL
//!   included) of every length <= 32, present or absent; a caller buffer of
//!   length + 2 bytes (34) with arbitrary contents; every `buf_len` up to
//!   the buffer size, any `usize` for a null `buf`; any prior `*out_len`.]
//!   The undocumented case (null `buf` with `buf_len > 0`) is
//!   `InvalidArgument` per error.rs:303; that it also stores the needed size
//!   to `*out_len` is asserted as a characterization.
//! - `global_copy_export_meets_contract`: the exported
//!   `ferric_last_error_global_copy`, through its generated
//!   panic-containment wrapper, meets the same specification on the
//!   current global message, returns `InvalidArgument` without writing
//!   anything for a null `out_len` (error.rs:249), and leaves the channel
//!   unchanged. [ASCII messages of length <= 3 (NUL included); channel
//!   empty, set, replaced or cleared; 6-byte buffer; every `buf_len`.]
//! - `global_and_engine_channels_refine_option_model`: over every sequence
//!   of three operations drawn from `set_global_error`,
//!   `try_set_global_error`, `clear_global_error`, the exported
//!   `ferric_clear_error_global`, `set_engine_and_global_error`,
//!   `EngineErrorState::set` / `clear`, and `try_set_global_error` while
//!   `with_global_error` holds the slot borrowed, `with_global_error` and
//!   `EngineErrorState::message` observe exactly an `Option<&str>` model of
//!   each channel after every step, messages with interior NUL included;
//!   the best-effort setter neither panics nor changes a borrowed slot.
//!   [ASCII messages of length <= 2.]
//! - `set_global_error_panics_while_channel_borrowed` (`should_panic`): the
//!   strict setter does panic in that situation, which is why the
//!   containment path uses the best-effort one.
//! - `global_borrowed_accessor_returns_message`: `ferric_last_error_global`
//!   returns null exactly when no message is stored, otherwise a readable
//!   pointer to exactly the message bytes and a NUL; the channel is
//!   unchanged. [ASCII messages of length <= 3 without NUL.]
//! - `global_borrowed_accessor_nul_message_yields_empty_string`
//!   (characterization, `CString::default` stubbed): for a stored message
//!   with an interior NUL, `ferric_last_error_global` returns a non-null
//!   pointer to the EMPTY string (neither null nor the prefix) while the
//!   channel keeps the full message. Undocumented: the function doc
//!   promises the last error message. [ASCII messages of length <= 3 that
//!   contain a NUL.]
//! - `global_borrowed_pointer_survives_second_borrowed_read` (regression for
//!   a fixed use-after-free): a second `ferric_last_error_global` read of an
//!   unchanged message returns the same pointer, and the first pointer still
//!   reads the message, as error.rs:186-198 and ferric.h OWNERSHIP AND
//!   LIFETIME item 2 document. [Concrete message.]
//! - `global_borrowed_pointer_reused_exactly_while_text_unchanged`
//!   (`CString::default` stubbed): over every sequence of three steps (record
//!   a message, clear, or nothing; then read), each read returns null iff
//!   the channel is empty, else a pointer to exactly the message's C text
//!   (the message, or the empty string for an interior NUL) and a NUL; when
//!   the latest earlier non-null read returned the same text, it is the same
//!   pointer and its buffer is still allocated. So the cached string is
//!   replaced exactly when a read finds a different text. [ASCII messages of
//!   length <= 2, NUL included.]
//! - `generated_wrappers_agree_with_implementations`: for
//!   `ferric_last_error_global_copy` and `ferric_clear_error_global`, the
//!   exported wrapper and the generated `__ferric_ffi_impl_*` function give
//!   the same status, `*out_len`, buffer and channel state from the same
//!   state. [ASCII messages of length <= 2; 4-byte buffer.]
//! - `ferric_error_codes_are_total_injective_and_documented`: every
//!   `FerricError` variant has the documented numeric value (error.rs:9-48,
//!   the `FERRIC_ERROR_*` header assertions in build.rs), the mapping is
//!   injective, `==` agrees with code equality, the type is 32 bits, and a
//!   decoder written from the documented ranges (error.rs:14-20) maps each
//!   code back to its meaning and rejects every other `u32`. No production
//!   conversion from a C integer to `FerricError` exists (the type only
//!   crosses the ABI as a return value), so there is no Rust decoder to
//!   check; `spec_meaning`'s exhaustive `match` makes a new variant a
//!   compile error here.
//!
//! # Gaps
//!
//! - The interior-NUL path of `ferric_last_error_global` is checked only
//!   with `CString::default` stubbed (see above).
//! - Thread-local teardown (`AccessError`) and multi-threaded use are not
//!   modelled (one thread, stubbed slot lookup, see above).
//! - `map_engine_error` / `map_load_error` are not checked.
//! - Panic containment is out of scope (boundary/kani_proofs.rs).
//! - Message lengths are bounded as stated; the copy code does not inspect
//!   content, only its length.

use super::*;
use std::any::TypeId;
// Named only in `#[kani::stub]` attributes, which rustc's lints do not see.
#[allow(unused_imports)]
use std::panic::catch_unwind;
use std::thread::{AccessError, LocalKey};

// ---------------------------------------------------------------------------
// Trusted stubs (see the module documentation)
// ---------------------------------------------------------------------------

/// TRUSTED stub for `std::panic::catch_unwind`: `Ok(f())`.
///
/// Exact for every execution in which `f` returns normally. A panic inside
/// `f` is not caught: Kani reports it as a failed check, so a harness using
/// this stub can only pass if no panic is reachable.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_catch_unwind<F: FnOnce() -> R + std::panic::UnwindSafe, R>(f: F) -> std::thread::Result<R> {
    Ok(f())
}

// Used only by `LocalKeyStub`, which only `#[kani::stub]` attributes name.
#[allow(dead_code)]
static mut GLOBAL_ERROR_SLOT: RefCell<Option<String>> = RefCell::new(None);
#[allow(dead_code)]
static mut GLOBAL_CSTRING_SLOT: RefCell<Option<CString>> = RefCell::new(None);

/// Holder for the TRUSTED stub of `LocalKey::<T>::try_with`. It has the
/// same generic shape as the original (impl parameter `T`, method
/// parameters `F`, `R`), which Kani requires of a stub.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
struct LocalKeyStub<T>(std::marker::PhantomData<T>);

impl<T: 'static> LocalKeyStub<T> {
    /// `try_with(f)` on a live thread-local is `Ok(f(&value))`, where
    /// `value` is this thread's instance, created from the `const`
    /// initializer. The two keys of error.rs have distinct value types, so
    /// the type selects the instance; each instance starts as the
    /// initializer of error.rs:56-57 (`RefCell::new(None)`). Any other key
    /// is reported as a failure.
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
// Generators
// ---------------------------------------------------------------------------

/// A symbolic `&str` of exactly `N` bytes: every well-formed UTF-8 byte
/// sequence of that length (one UTF-8 validation).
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
/// `<= N`. Every byte below 0x80 is a complete one-byte UTF-8 sequence
/// (Unicode Table 3-7), so the unchecked conversion is sound.
fn any_ascii_prefix<const N: usize>(bytes: &[u8; N], len: usize) -> &str {
    kani::assume(len <= N);
    let mut i = 0;
    while i < N {
        kani::assume(bytes[i] < 0x80);
        i += 1;
    }
    unsafe { std::str::from_utf8_unchecked(&bytes[..len]) }
}

// ---------------------------------------------------------------------------
// Specification of the copy-to-buffer contract
// ---------------------------------------------------------------------------

/// What one copy call must do, per the contract.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct CopySpec {
    /// Returned status.
    status: FerricError,
    /// Value `*out_len` holds afterwards.
    out_len: usize,
    /// Number of leading message bytes the buffer receives.
    copied: usize,
    /// Position of the NUL terminator written to the buffer, if any.
    nul_at: Option<usize>,
}

/// The copy contract, written from the table at error.rs:240-253 (repeated
/// in ferric.h and docs/compatibility.md "Copy-to-Buffer Contract"):
///
/// - no message: `NotFound`, `*out_len = 0`;
/// - null `buf`, `buf_len == 0` (size query): `Ok`, `*out_len` = message
///   length + 1;
/// - non-null `buf`, `buf_len >= needed`: `Ok`, the message and a NUL are
///   written, `*out_len = needed`;
/// - non-null `buf`, `0 < buf_len < needed`: `BufferTooSmall`, `buf_len - 1`
///   message bytes then NUL, `*out_len = needed` ("When truncation occurs");
/// - non-null `buf`, `buf_len == 0`: `BufferTooSmall`, nothing written,
///   `*out_len = needed`.
///
/// Not in the table: null `buf` with `buf_len > 0`. The safety section only
/// allows a null `buf` for a size query; error.rs:303 and the engine
/// variant's diagnostic ("non-zero buf_len with null buf") classify it as
/// `InvalidArgument`. That `*out_len` then receives the needed size is not
/// documented anywhere; it is asserted as a characterization of the code.
fn spec_copy(msg_len: Option<usize>, buf_is_null: bool, buf_len: usize) -> CopySpec {
    let Some(len) = msg_len else {
        return CopySpec {
            status: FerricError::NotFound,
            out_len: 0,
            copied: 0,
            nul_at: None,
        };
    };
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

/// Check a caller buffer after a copy call against `spec`: byte `i` is the
/// message byte `i` for `i < copied`, NUL at `nul_at`, and the caller's
/// original byte everywhere else (in particular at and beyond `buf_len`).
/// Also checks the derived guarantee that a buffer that received a message
/// is NUL-terminated within its first `buf_len` bytes.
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
        assert_eq!(buf[end], 0);
    }
}

/// One fully symbolic call of `copy_error_to_buffer` with the message
/// `text` (present or absent), a caller buffer of `CAP` bytes holding
/// arbitrary data, null or non-null `buf`, any `buf_len` (`<= CAP` when
/// `buf` is non-null: the documented precondition error.rs:284), and any
/// prior `*out_len`. Returns `(spec, present, buf_is_null, buf_len)`.
fn run_copy_error_to_buffer<const CAP: usize>(text: &str) -> (CopySpec, bool, bool, usize) {
    let present: bool = kani::any();
    let msg = if present { Some(text) } else { None };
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

    let status = unsafe { copy_error_to_buffer(msg, buf_ptr, buf_len, &raw mut out_len) };

    let spec = spec_copy(msg.map(str::len), buf_is_null, buf_len);
    assert_eq!(status, spec.status);
    assert_eq!(out_len, spec.out_len);
    check_buffer(spec, text.as_bytes(), &orig, &buf, buf_len);
    (spec, present, buf_is_null, buf_len)
}

/// Covers that need a message of at least one or two bytes: a truncation
/// into a non-empty buffer (impossible for the empty message, which fits
/// every non-empty buffer), an embedded NUL copied in full, and a truncation
/// that splits a multi-byte character.
macro_rules! content_covers {
    (0, $text:ident, $spec:ident) => {};
    (1, $text:ident, $spec:ident) => {
        kani::cover!($spec.status == FerricError::BufferTooSmall && $spec.nul_at == Some(0));
        kani::cover!(
            $spec.status == FerricError::Ok && $spec.copied == 1 && $text.as_bytes()[0] == 0
        );
    };
    ($n:literal, $text:ident, $spec:ident) => {
        kani::cover!($spec.status == FerricError::BufferTooSmall && $spec.copied == $n - 1);
        kani::cover!(
            $spec.status == FerricError::Ok && $spec.copied == $n && $text.as_bytes().contains(&0)
        );
        kani::cover!(
            $spec.status == FerricError::BufferTooSmall
                && $spec.copied > 0
                && !$text.is_char_boundary($spec.copied)
        );
    };
}

macro_rules! copy_error_to_buffer_harnesses {
    ($($name:ident: $n:tt, $cap:literal, $unwind:literal;)*) => {$(
        /// `copy_error_to_buffer` meets the copy contract (`spec_copy`) for
        /// every UTF-8 message of this length, present or absent, every
        /// caller buffer of `len + 2` bytes, null or not, every `buf_len`
        /// (any `usize` for a null `buf`), and every prior `*out_len`; no
        /// byte outside the first `buf_len` is written.
        #[kani::proof]
        #[kani::unwind($unwind)]
        fn $name() {
            let bytes: [u8; $n] = kani::any();
            let text = any_utf8(&bytes);
            let (spec, present, buf_is_null, buf_len) =
                run_copy_error_to_buffer::<$cap>(text);
            kani::cover!(spec.status == FerricError::NotFound);
            kani::cover!(present && buf_is_null && spec.status == FerricError::Ok);
            kani::cover!(spec.status == FerricError::InvalidArgument);
            kani::cover!(!buf_is_null && buf_len == $cap && spec.status == FerricError::Ok);
            kani::cover!(!buf_is_null && buf_len == $n + 1 && spec.status == FerricError::Ok);
            kani::cover!(!buf_is_null && buf_len == 0 && present);
            content_covers!($n, text, spec);
        }
    )*};
}

copy_error_to_buffer_harnesses! {
    copy_error_to_buffer_meets_contract_len0: 0, 2, 4;
    copy_error_to_buffer_meets_contract_len1: 1, 3, 5;
    copy_error_to_buffer_meets_contract_len2: 2, 4, 6;
    copy_error_to_buffer_meets_contract_len3: 3, 5, 7;
    copy_error_to_buffer_meets_contract_len4: 4, 6, 8;
}

/// `copy_error_to_buffer` meets the copy contract for ASCII messages
/// (embedded NUL included) of every symbolic length `<= 32`, with a caller
/// buffer of 34 bytes and every `buf_len`; complements the per-length
/// harnesses, whose message length is concrete.
#[kani::proof]
#[kani::unwind(35)]
fn copy_error_to_buffer_meets_contract_symbolic_len() {
    let bytes: [u8; 32] = kani::any();
    let len: usize = kani::any();
    let text = any_ascii_prefix(&bytes, len);
    let (spec, present, buf_is_null, buf_len) = run_copy_error_to_buffer::<34>(text);
    kani::cover!(present && len == 32 && !buf_is_null && spec.status == FerricError::Ok);
    kani::cover!(present && len == 32 && buf_len == 9 && spec.copied == 8);
    kani::cover!(
        present && len == 0 && !buf_is_null && buf_len == 1 && spec.status == FerricError::Ok
    );
    kani::cover!(spec.status == FerricError::NotFound);
    kani::cover!(spec.status == FerricError::InvalidArgument);
    kani::cover!(present && buf_is_null && spec.status == FerricError::Ok);
}

// ---------------------------------------------------------------------------
// Global (thread-local) error channel
// ---------------------------------------------------------------------------

/// Read the global channel through the production accessor.
fn global_is(expected: Option<&str>) -> bool {
    with_global_error(|current| current == expected)
}

/// The global channel and `EngineErrorState` refine an `Option<&str>`
/// model: over every sequence of three operations, each drawn from
/// `set_global_error`, `try_set_global_error`, `clear_global_error`, the
/// exported `ferric_clear_error_global`, `set_engine_and_global_error`,
/// `EngineErrorState::set` / `clear`, and `try_set_global_error` called
/// while `with_global_error` holds the channel borrowed, with every ASCII
/// message of length `<= 2` (embedded NUL included), `with_global_error`
/// observes exactly the model after each step and `EngineErrorState::message`
/// observes the engine model. The model, from the function docs: `set*`
/// stores the message (error.rs:60, 70, 119), clearing stores nothing
/// (error.rs:85, 124, 231), `set_engine_and_global_error` stores the same
/// message in both (error.rs:78-79), and `try_set_global_error` gives up
/// without panicking when the slot is already borrowed (error.rs:65-69).
#[kani::proof]
#[kani::unwind(5)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn global_and_engine_channels_refine_option_model() {
    let b0: [u8; 2] = kani::any();
    let b1: [u8; 2] = kani::any();
    let b2: [u8; 2] = kani::any();
    let texts = [
        any_ascii_prefix(&b0, kani::any()),
        any_ascii_prefix(&b1, kani::any()),
        any_ascii_prefix(&b2, kani::any()),
    ];
    let mut engine = EngineErrorState::new();
    assert_eq!(engine.message(), None);
    assert!(global_is(None));
    let mut global_model: Option<&str> = None;
    let mut engine_model: Option<&str> = None;
    let mut ops = [0u8; 3];
    for (step, text) in texts.into_iter().enumerate() {
        let op: u8 = kani::any_where(|op: &u8| *op < 8);
        ops[step] = op;
        match op {
            0 => {
                set_global_error(text.to_string());
                global_model = Some(text);
            }
            1 => {
                try_set_global_error(text.to_string());
                global_model = Some(text);
            }
            2 => {
                clear_global_error();
                global_model = None;
            }
            3 => {
                ferric_clear_error_global();
                global_model = None;
            }
            4 => {
                set_engine_and_global_error(&mut engine, text.to_string());
                global_model = Some(text);
                engine_model = Some(text);
            }
            5 => {
                engine.set(text.to_string());
                engine_model = Some(text);
            }
            6 => {
                engine.clear();
                engine_model = None;
            }
            _ => {
                // Reentrant update while the slot is shared-borrowed: the
                // best-effort setter must neither panic nor change it.
                with_global_error(|_| try_set_global_error(text.to_string()));
            }
        }
        assert!(global_is(global_model));
        assert_eq!(engine.message(), engine_model);
    }
    kani::cover!(ops == [0, 2, 1] && global_model.is_some());
    kani::cover!(ops[2] == 7 && global_model.is_some_and(|m| m.as_bytes().contains(&0)));
    kani::cover!(ops == [4, 3, 6] && global_model.is_none() && engine_model.is_none());
    kani::cover!(ops == [4, 2, 7] && engine_model.is_some() && global_model.is_none());
    kani::cover!(ops == [5, 1, 4] && engine_model == global_model && engine_model.is_some());
}

/// `set_global_error` is the strict setter: called while the channel is
/// borrowed (the situation `try_set_global_error` exists for), it panics.
/// Together with the reentrant step of
/// `global_and_engine_channels_refine_option_model`, this shows the
/// best-effort variant is required on the panic-containment path.
#[kani::proof]
#[kani::should_panic]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn set_global_error_panics_while_channel_borrowed() {
    with_global_error(|_| set_global_error(String::new()));
}

/// The exported `ferric_last_error_global_copy`, called through its
/// generated panic-containment wrapper, meets the copy contract
/// (`spec_copy`) on the current global message, for every channel state
/// (empty, or any ASCII message of length `<= 3` with embedded NUL
/// allowed, possibly after an earlier message was cleared or replaced),
/// every null / non-null `buf` (6 bytes) and `out_len`, and every `buf_len`;
/// a null `out_len` gives `InvalidArgument` and writes nothing
/// (error.rs:249); the call never changes the channel.
#[kani::proof]
#[kani::unwind(7)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn global_copy_export_meets_contract() {
    let bytes: [u8; 3] = kani::any();
    let text = any_ascii_prefix(&bytes, kani::any());
    if kani::any() {
        set_global_error(String::from("earlier"));
    }
    let present: bool = kani::any();
    if present {
        set_global_error(text.to_string());
    } else {
        clear_global_error();
    }

    let orig: [u8; 6] = kani::any();
    let mut buf = orig;
    let buf_is_null: bool = kani::any();
    let buf_len: usize = kani::any();
    if !buf_is_null {
        kani::assume(buf_len <= 6);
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

    let status = unsafe { ferric_last_error_global_copy(buf_ptr, buf_len, out_ptr) };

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
    assert!(global_is(present.then_some(text)));

    kani::cover!(out_is_null && present);
    kani::cover!(!out_is_null && !present && status == FerricError::NotFound);
    kani::cover!(!out_is_null && present && buf_is_null && status == FerricError::Ok);
    kani::cover!(present && text.len() == 3 && !buf_is_null && status == FerricError::Ok);
    kani::cover!(present && text.len() == 3 && buf_len == 2 && !out_is_null);
    kani::cover!(present && text.as_bytes().contains(&0) && status == FerricError::Ok);
}

/// The exported borrowed accessor `ferric_last_error_global` returns null
/// exactly when no message is stored (error.rs:185-186); for a stored
/// message it returns a readable pointer to exactly the message bytes
/// followed by a NUL terminator; the call never changes the channel [every
/// ASCII message of length `<= 3` without NUL].
///
/// Not covered here: a stored message with an interior NUL. It cannot be a
/// C string; the code then returns `CString::default()` (error.rs:211),
/// whose `c""` literal Kani 0.68 does not support ("C string literal is not
/// currently supported"), so that path is excluded by an assumption; it is
/// characterized, with that function stubbed, by
/// `global_borrowed_accessor_nul_message_yields_empty_string`.
#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn global_borrowed_accessor_returns_message() {
    let bytes: [u8; 3] = kani::any();
    let text = any_ascii_prefix(&bytes, kani::any());
    // Kani limitation, see above: no interior NUL.
    kani::assume(!text.as_bytes().contains(&0));
    let present: bool = kani::any();
    if present {
        set_global_error(text.to_string());
    }
    let ptr = unsafe { ferric_last_error_global() };
    assert_eq!(ptr.is_null(), !present);
    if present {
        let mut i = 0;
        while i < text.len() {
            assert_eq!(unsafe { *ptr.add(i) }.cast_unsigned(), text.as_bytes()[i]);
            i += 1;
        }
        assert_eq!(unsafe { *ptr.add(text.len()) }, 0);
    }
    assert!(global_is(present.then_some(text)));
    kani::cover!(present && text.len() == 3);
    kani::cover!(present && text.is_empty());
    kani::cover!(!present);
}

/// TRUSTED stub for `<CString as Default>::default`: std documents it as
/// the empty C string; this builds one without the `c""` literal that
/// Kani 0.68 does not support. Used only to reach the interior-NUL path of
/// the borrowed accessor.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_cstring_default() -> CString {
    CString::new(Vec::<u8>::new()).expect("an empty vector has no NUL")
}

/// Characterization (undocumented behaviour, see the module gaps): when the
/// stored global message contains an interior NUL, `ferric_last_error_global`
/// returns a non-null pointer to the EMPTY string (error.rs:211,
/// `unwrap_or_default`), neither null nor the prefix before the NUL; the
/// channel keeps the full message, which the copy API returns exactly
/// (`global_copy_export_meets_contract`). The function doc promises "the
/// last global error message" and the lib.rs embedded-NUL policy rejects
/// unrepresentable content on other legacy egress paths instead of
/// returning an empty string. [Every ASCII message of length <= 3 that
/// contains a NUL; `CString::default` stubbed, see above.]
#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
#[kani::stub(<CString as std::default::Default>::default, stub_cstring_default)]
fn global_borrowed_accessor_nul_message_yields_empty_string() {
    let bytes: [u8; 3] = kani::any();
    let text = any_ascii_prefix(&bytes, kani::any());
    kani::assume(text.as_bytes().contains(&0));
    set_global_error(text.to_string());
    let ptr = unsafe { ferric_last_error_global() };
    assert!(!ptr.is_null());
    assert_eq!(unsafe { *ptr }, 0);
    assert!(global_is(Some(text)));
    kani::cover!(text.len() == 1);
    kani::cover!(text.len() == 3 && text.as_bytes()[0] != 0);
}

/// Regression for a fixed defect: the pointer from `ferric_last_error_global`
/// survives a second borrowed read of an unchanged message. error.rs:186-198
/// and ferric.h (OWNERSHIP AND LIFETIME item 2) document that repeated reads
/// do not invalidate it and return the same pointer while the message is
/// unchanged; only a later call that records or clears a global error does.
/// The second read used to replace the cached `CString` anyway, freeing the
/// first pointer's buffer (Kani: "dereference failure: deallocated dynamic
/// object"; AddressSanitizer: heap-use-after-free in a C host). Checked: both
/// reads return the same non-null pointer, which after the second read still
/// reads exactly the message and a NUL, and the channel is unchanged.
/// [Concrete message; symbolic messages and interleaved writes:
/// `global_borrowed_pointer_reused_exactly_while_text_unchanged`.]
#[kani::proof]
#[kani::unwind(3)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn global_borrowed_pointer_survives_second_borrowed_read() {
    set_global_error(String::from("e"));
    let first = unsafe { ferric_last_error_global() };
    let second = unsafe { ferric_last_error_global() };
    assert!(!first.is_null());
    assert_eq!(first, second);
    assert!(global_is(Some("e")));
    // Read after the second call: a freed buffer fails Kani's pointer checks.
    assert_eq!(unsafe { *first }, b'e'.cast_signed());
    assert_eq!(unsafe { *first.add(1) }, 0);
}

/// The C text the borrowed accessor returns for a stored message, written
/// from its documented and characterized behaviour: the message bytes, or
/// the EMPTY string when an interior NUL keeps the message from being a C
/// string (`global_borrowed_accessor_nul_message_yields_empty_string`).
fn spec_borrowed_text(message: &str) -> &[u8] {
    let bytes = message.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0 {
            return &[];
        }
        i += 1;
    }
    bytes
}

/// Reference semantics of the borrowed accessor's string cache, over every
/// sequence of three steps, each one of { record a global error (every
/// ASCII message of length <= 2, interior NUL included), clear the channel,
/// nothing } followed by a `ferric_last_error_global` read. Each read
/// returns:
///
/// - null exactly when the channel is empty (error.rs:185-186);
/// - otherwise a non-null pointer that reads exactly
///   `spec_borrowed_text(message)` and a NUL; and if the latest earlier
///   non-null read returned the same text, the SAME pointer (error.rs:189-190),
///   whose buffer is therefore still allocated (Kani's pointer checks).
///
/// Hence a pointer stays valid across repeated reads, and also across an
/// empty read, a clear or a rewrite with the same text (the docs promise
/// less there: such calls may invalidate it). It is replaced exactly when a
/// read finds a different text; whether the replacement gets a new address
/// is not pinned. Reads leave the channel unchanged. [`CString::default`
/// stubbed for the interior-NUL case, see the module documentation.]
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
#[kani::stub(<CString as std::default::Default>::default, stub_cstring_default)]
fn global_borrowed_pointer_reused_exactly_while_text_unchanged() {
    let b0: [u8; 2] = kani::any();
    let b1: [u8; 2] = kani::any();
    let b2: [u8; 2] = kani::any();
    let texts = [
        any_ascii_prefix(&b0, kani::any()),
        any_ascii_prefix(&b1, kani::any()),
        any_ascii_prefix(&b2, kani::any()),
    ];
    let mut model: Option<&str> = None;
    // Pointer and text of the latest non-null read.
    let mut last: Option<(*const c_char, &[u8])> = None;
    let mut reused = [false; 3];
    let mut ops = [0u8; 3];
    for (step, text) in texts.into_iter().enumerate() {
        let op: u8 = kani::any_where(|op: &u8| *op < 3);
        ops[step] = op;
        match op {
            0 => {
                set_global_error(text.to_string());
                model = Some(text);
            }
            1 => {
                clear_global_error();
                model = None;
            }
            _ => {}
        }

        let ptr = unsafe { ferric_last_error_global() };
        match model {
            None => assert!(ptr.is_null()),
            Some(message) => {
                let expected = spec_borrowed_text(message);
                assert!(!ptr.is_null());
                if let Some((previous, previous_text)) = last {
                    if previous_text == expected {
                        assert_eq!(ptr, previous);
                        reused[step] = true;
                    }
                }
                let mut i = 0;
                while i < expected.len() {
                    assert_eq!(unsafe { *ptr.add(i) }.cast_unsigned(), expected[i]);
                    i += 1;
                }
                assert_eq!(unsafe { *ptr.add(expected.len()) }, 0);
                last = Some((ptr, expected));
            }
        }
        assert!(global_is(model));
    }
    kani::cover!(ops == [0, 2, 2] && reused[1] && reused[2]);
    kani::cover!(ops == [0, 1, 0] && texts[0] == texts[2] && reused[2]);
    kani::cover!(ops == [0, 0, 2] && texts[0] != texts[1] && !reused[1] && reused[2]);
    kani::cover!(ops == [0, 0, 0] && texts[0] != texts[1] && reused[1]);
    kani::cover!(ops == [0, 0, 0] && texts[1].len() == 2 && texts[2].is_empty() && reused[2]);
}

// ---------------------------------------------------------------------------
// Generated wrappers
// ---------------------------------------------------------------------------

/// The generated C wrapper and its non-extern implementation agree: for
/// `ferric_last_error_global_copy` (every global state: empty or an ASCII
/// message of length `<= 2`; null / non-null `buf` and `out_len`; every
/// `buf_len` up to the 4-byte buffer, any for a null `buf`) and for
/// `ferric_clear_error_global`, calling the exported wrapper and calling
/// `__ferric_ffi_impl_*` directly from the same state give the same status,
/// `*out_len`, buffer contents and resulting channel state.
#[kani::proof]
#[kani::unwind(5)]
#[kani::stub(catch_unwind, stub_catch_unwind)]
#[kani::stub(LocalKey::try_with, LocalKeyStub::try_with)]
fn generated_wrappers_agree_with_implementations() {
    let bytes: [u8; 2] = kani::any();
    let len: usize = kani::any_where(|l: &usize| *l <= 2);
    kani::assume(bytes[0] < 0x80 && bytes[1] < 0x80);
    let text = unsafe { std::str::from_utf8_unchecked(&bytes[..len]) };
    let present: bool = kani::any();
    if present {
        set_global_error(text.to_string());
    }

    let orig: [u8; 4] = kani::any();
    let (mut buf_a, mut buf_b) = (orig, orig);
    let buf_is_null: bool = kani::any();
    let buf_len: usize = kani::any();
    if !buf_is_null {
        kani::assume(buf_len <= 4);
    }
    let (ptr_a, ptr_b): (*mut c_char, *mut c_char) = if buf_is_null {
        (std::ptr::null_mut(), std::ptr::null_mut())
    } else {
        (buf_a.as_mut_ptr().cast(), buf_b.as_mut_ptr().cast())
    };
    let out_init: usize = kani::any();
    let (mut out_a, mut out_b) = (out_init, out_init);
    let out_is_null: bool = kani::any();
    let (out_ptr_a, out_ptr_b): (*mut usize, *mut usize) = if out_is_null {
        (std::ptr::null_mut(), std::ptr::null_mut())
    } else {
        (&raw mut out_a, &raw mut out_b)
    };

    let status_a = unsafe { ferric_last_error_global_copy(ptr_a, buf_len, out_ptr_a) };
    let status_b =
        unsafe { __ferric_ffi_impl_ferric_last_error_global_copy(ptr_b, buf_len, out_ptr_b) };
    assert_eq!(status_a, status_b);
    assert_eq!(out_a, out_b);
    assert_eq!(buf_a, buf_b);
    assert!(with_global_error(|m| m == present.then_some(text)));

    if kani::any() {
        ferric_clear_error_global();
    } else {
        __ferric_ffi_impl_ferric_clear_error_global();
    }
    assert!(with_global_error(|m| m.is_none()));

    kani::cover!(present && !buf_is_null && !out_is_null && status_a == FerricError::Ok);
    kani::cover!(status_a == FerricError::BufferTooSmall);
    kani::cover!(status_a == FerricError::NotFound);
    kani::cover!(out_is_null);
}

// ---------------------------------------------------------------------------
// FerricError discriminants
// ---------------------------------------------------------------------------

/// Every `FerricError` variant (an exhaustive `match` in `spec_meaning`
/// makes adding a variant without updating this list a compile error there).
const ALL_ERRORS: [FerricError; 12] = [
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

/// Documented meaning of each code, as an index into the documented table
/// (error.rs:9-48 and the `FERRIC_ERROR_*` static assertions in build.rs):
/// returns `(documented numeric value, meaning id)`.
fn spec_meaning(error: FerricError) -> (u32, u8) {
    match error {
        FerricError::Ok => (0, 0),
        FerricError::NullPointer => (1, 1),
        FerricError::ThreadViolation => (2, 2),
        FerricError::NotFound => (3, 3),
        FerricError::ParseError => (4, 4),
        FerricError::CompileError => (5, 5),
        FerricError::RuntimeError => (6, 6),
        FerricError::IoError => (7, 7),
        FerricError::BufferTooSmall => (8, 8),
        FerricError::InvalidArgument => (9, 9),
        FerricError::SerializationError => (10, 10),
        FerricError::InternalError => (99, 11),
    }
}

/// Decoder written from the documented ranges (error.rs:14-20): `0`
/// success, `1..=10` engine errors, `99` internal; `11..=15` retired,
/// `16..=98` reserved and everything else unknown, so they are rejected.
fn spec_decode(code: u32) -> Option<u8> {
    match code {
        0..=10 => Some(u8::try_from(code).unwrap_or(u8::MAX)),
        99 => Some(11),
        _ => None,
    }
}

/// The `FerricError` discriminant mapping is total and injective and
/// matches the documented numeric values: for every pair of variants, the
/// C value (`as u32`, `as i32`) is the documented one, the documented
/// decoder maps it back to the same meaning, equal codes imply equal
/// variants, `==` agrees with code equality, and the enum is 32 bits wide
/// (the header's `sizeof(enum FerricError) == 4` assertion). Every C
/// integer outside `{0..=10, 99}` decodes to no meaning. No production
/// conversion from a C integer to `FerricError` exists (the type only
/// crosses the ABI as a return value), so there is no Rust-side decoder to
/// check beyond this.
#[kani::proof]
fn ferric_error_codes_are_total_injective_and_documented() {
    let i: usize = kani::any_where(|i: &usize| *i < ALL_ERRORS.len());
    let j: usize = kani::any_where(|j: &usize| *j < ALL_ERRORS.len());
    let (a, b) = (ALL_ERRORS[i], ALL_ERRORS[j]);
    let (code_a, meaning_a) = spec_meaning(a);
    let (code_b, meaning_b) = spec_meaning(b);
    assert_eq!(a as u32, code_a);
    assert_eq!(a as i32, i32::try_from(code_a).unwrap_or(-1));
    assert_eq!(usize::from(meaning_a), i);
    assert_eq!(spec_decode(a as u32), Some(meaning_a));
    assert_eq!(a as u32 == b as u32, i == j);
    assert_eq!(code_a == code_b, i == j);
    assert_eq!(a == b, i == j);
    assert_eq!(meaning_a == meaning_b, i == j);
    assert_eq!(std::mem::size_of::<FerricError>(), 4);

    let raw: u32 = kani::any();
    let decoded = spec_decode(raw);
    if decoded.is_none() {
        let mut k = 0;
        while k < ALL_ERRORS.len() {
            assert_ne!(ALL_ERRORS[k] as u32, raw);
            k += 1;
        }
    }
    kani::cover!(i != j && a != b);
    kani::cover!(a == FerricError::InternalError);
    kani::cover!(decoded.is_none() && (11..=98).contains(&raw));
    kani::cover!(decoded == Some(11));
}
