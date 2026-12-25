//! FFI error model — `FerricError` codes, error mapping, and retrieval APIs.

use std::cell::RefCell;
use std::ffi::CString;
use std::os::raw::c_char;

use ferric_rules_ffi_macros::ffi_export;

/// C-facing error codes returned by all fallible FFI entry points.
///
/// Stable numeric values — new codes may be added but existing values
/// must never change or be reused.
///
/// Numeric ranges:
///
/// - `0`           : success
/// - `1..=10`      : engine errors (`2`, the old thread-violation code, is retired)
/// - `11..=15`     : retired (the removed `ferric_pinned_*` API); never reused
/// - `16`          : engine error
/// - `17..=98`     : reserved for future growth
/// - `99`          : internal/unexpected error
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FerricError {
    /// Operation succeeded.
    Ok = 0,
    /// A required pointer argument was null.
    NullPointer = 1,
    /// Retired: never returned. Engines are `Send + Sync` and carry no
    /// thread affinity. The value stays reserved so it is never reused.
    ThreadViolation = 2,
    /// Requested fact/item not found.
    NotFound = 3,
    /// Parse error in CLIPS source.
    ParseError = 4,
    /// Compilation/validation error.
    CompileError = 5,
    /// Runtime evaluation error.
    RuntimeError = 6,
    /// I/O error (file not found, etc).
    IoError = 7,
    /// Provided buffer too small for result.
    BufferTooSmall = 8,
    /// Invalid argument value.
    InvalidArgument = 9,
    /// Serialization or deserialization error.
    SerializationError = 10,
    /// `FerricConfig.max_partial_matches` or `FerricConfig.max_split_attempts`
    /// was exceeded, now or earlier. The engine matches and runs again after a
    /// successful `ferric_engine_reset` or `ferric_engine_clear`.
    ResourceLimit = 16,
    /// Internal/unexpected error.
    InternalError = 99,
}

// ---------------------------------------------------------------------------
// Thread-local global error storage
// ---------------------------------------------------------------------------

thread_local! {
    static LAST_ERROR_GLOBAL: RefCell<Option<String>> = const { RefCell::new(None) };
    static LAST_CSTRING: RefCell<Option<CString>> = const { RefCell::new(None) };
}

/// Store a global (thread-local) error message.
pub(crate) fn set_global_error(msg: String) {
    LAST_ERROR_GLOBAL.with(|e| *e.borrow_mut() = Some(msg));
}

/// Best-effort global diagnostic update for panic-containment paths.
///
/// Unlike [`set_global_error`], this never panics if containment interrupted a
/// previous borrow of the thread-local slot or thread-local teardown is in
/// progress.
pub(crate) fn try_set_global_error(msg: String) {
    let _ = LAST_ERROR_GLOBAL.try_with(|error| {
        if let Ok(mut slot) = error.try_borrow_mut() {
            *slot = Some(msg);
        }
    });
}

/// Store one current failure in both an engine-local snapshot and the
/// thread-local global fallback.
pub(crate) fn set_engine_and_global_error(state: &mut EngineErrorState, msg: String) {
    state.set(msg.clone());
    set_global_error(msg);
}

/// Clear the global error message.
pub(crate) fn clear_global_error() {
    LAST_ERROR_GLOBAL.with(|e| *e.borrow_mut() = None);
}

/// Call `f` with the current global error message (if any).
///
/// The returned string reference is valid only for the duration of the call.
pub(crate) fn with_global_error<F, R>(f: F) -> R
where
    F: FnOnce(Option<&str>) -> R,
{
    LAST_ERROR_GLOBAL.with(|e| {
        let borrow = e.borrow();
        f(borrow.as_deref())
    })
}

// ---------------------------------------------------------------------------
// Per-engine error storage
// ---------------------------------------------------------------------------

/// Per-engine error state, stored inside the opaque engine handle.
#[derive(Debug, Default)]
pub struct EngineErrorState {
    last_error: Option<String>,
}

impl EngineErrorState {
    /// Create a new, empty error state.
    pub fn new() -> Self {
        Self { last_error: None }
    }

    /// Store an error message.
    pub fn set(&mut self, msg: String) {
        self.last_error = Some(msg);
    }

    /// Clear the stored error message.
    pub fn clear(&mut self) {
        self.last_error = None;
    }

    /// Retrieve the stored error message, if any.
    pub fn message(&self) -> Option<&str> {
        self.last_error.as_deref()
    }
}

// ---------------------------------------------------------------------------
// Error mapping from runtime types
// ---------------------------------------------------------------------------

use ferric_rules_runtime::engine::EngineError;
use ferric_rules_runtime::loader::LoadError;

/// Map a runtime [`EngineError`] to an FFI error code.
pub(crate) fn map_engine_error(err: &EngineError) -> FerricError {
    match err {
        EngineError::FactNotFound(_)
        | EngineError::ModuleNotFound(_)
        | EngineError::TemplateNotFound(_)
        | EngineError::SlotNotFound { .. } => FerricError::NotFound,
        EngineError::ForeignHandle
        | EngineError::InvalidHostValue(_)
        | EngineError::NotATemplateFact(_)
        | EngineError::Encoding(_)
        | EngineError::SlotCountMismatch { .. }
        | EngineError::DuplicateSlot { .. }
        | EngineError::InvalidSlotValue { .. }
        | EngineError::ProtectedInitialFact => FerricError::InvalidArgument,
        EngineError::FactTimestampExhausted(_) | EngineError::FactEpochExhausted => {
            FerricError::InternalError
        }
        EngineError::FactInitialization { .. } | EngineError::GlobalInitialization { .. } => {
            FerricError::RuntimeError
        }
        EngineError::PartialMatchLimit { .. } | EngineError::SplitAttemptLimit { .. } => {
            FerricError::ResourceLimit
        }
    }
}

/// Map a [`LoadError`] to an FFI error code.
pub(crate) fn map_load_error(err: &LoadError) -> FerricError {
    match err {
        LoadError::Parse(_) | LoadError::Interpret(_) => FerricError::ParseError,
        LoadError::UnsupportedForm { .. }
        | LoadError::InvalidAssert(_)
        | LoadError::InvalidDefrule(_)
        | LoadError::Compile(_)
        | LoadError::ResourceLimit { .. }
        | LoadError::Validation(_) => FerricError::CompileError,
        LoadError::PartialMatchLimit { .. } | LoadError::SplitAttemptLimit { .. } => {
            FerricError::ResourceLimit
        }
        LoadError::Engine(e) => map_engine_error(e),
        LoadError::Io(_) => FerricError::IoError,
    }
}

// ---------------------------------------------------------------------------
// C API: Global error retrieval
// ---------------------------------------------------------------------------

/// Retrieve the last global error message as a C string pointer.
///
/// Returns a pointer to a NUL-terminated UTF-8 string, or null if no error
/// is stored. The string is borrowed from the calling thread's global error
/// channel:
///
/// - Repeated calls to `ferric_last_error_global` do not invalidate it:
///   while the stored message is unchanged, they return the same pointer.
/// - A later call on this thread that records or clears a global error
///   invalidates it: `ferric_clear_error_global`, or a failing call that
///   records its message here. Treat every failing FFI call as such a call.
///
/// # Safety
///
/// The returned pointer must not be freed by the caller and must not be
/// used after a later call on this thread records or clears a global error.
#[cfg_attr(ferric_ffi_compile, ffi_export)]
#[no_mangle]
pub unsafe extern "C" fn ferric_last_error_global() -> *const c_char {
    with_global_error(|msg| match msg {
        Some(msg) => {
            // The empty string stands in for a message with an interior NUL.
            let cstring = CString::new(msg).unwrap_or_default();
            LAST_CSTRING.with(|cache| {
                let mut cache = cache.borrow_mut();
                // Replacing the cached string frees the one returned earlier,
                // so keep it while it already holds the same text.
                if cache.as_ref() != Some(&cstring) {
                    *cache = Some(cstring);
                }
                cache.as_ref().map_or(std::ptr::null(), |cs| cs.as_ptr())
            })
        }
        None => std::ptr::null(),
    })
}

/// Clear the global error channel.
#[cfg_attr(ferric_ffi_compile, ffi_export)]
#[no_mangle]
pub extern "C" fn ferric_clear_error_global() {
    clear_global_error();
}

/// Copy the last global error message into a caller-provided buffer.
///
/// ## Contract
///
/// | Condition | Return | `*out_len` |
/// |-----------|--------|------------|
/// | No error stored | `NotFound` | 0 |
/// | `buf` is null AND `buf_len` is 0 (size query) | `Ok` | required size (incl. NUL) |
/// | `buf` non-null, `buf_len` >= needed | `Ok` | bytes written (incl. NUL) |
/// | `buf` non-null, `buf_len` < needed | `BufferTooSmall` | full needed size (incl. NUL) |
/// | `buf_len` is 0 with non-null `buf` | `BufferTooSmall` | full needed size (incl. NUL) |
/// | `out_len` is null | `InvalidArgument` | (not written) |
///
/// When truncation occurs (`BufferTooSmall`), the buffer receives `buf_len - 1`
/// bytes of the message followed by a NUL terminator. If `buf_len` is 0,
/// nothing is written.
///
/// # Safety
///
/// - `buf` must point to `buf_len` writable bytes, or be null for size query.
/// - `out_len` must be a valid pointer (non-null).
#[cfg_attr(ferric_ffi_compile, ffi_export)]
#[no_mangle]
pub unsafe extern "C" fn ferric_last_error_global_copy(
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> FerricError {
    if out_len.is_null() {
        return FerricError::InvalidArgument;
    }
    with_global_error(|msg| copy_error_to_buffer(msg, buf, buf_len, out_len))
}

// ---------------------------------------------------------------------------
// Copy-to-buffer helper (shared by global and per-engine copy APIs)
// ---------------------------------------------------------------------------

/// Copy an error message into a caller-provided buffer.
///
/// `out_len` must already have been validated as non-null before calling this
/// function. Writes the appropriate length value to `*out_len` in every branch.
///
/// # Safety
///
/// - `out_len` must be a valid, non-null pointer.
/// - If `buf` is non-null, it must point to at least `buf_len` writable bytes.
pub(crate) unsafe fn copy_error_to_buffer(
    msg: Option<&str>,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> FerricError {
    let Some(s) = msg else {
        *out_len = 0;
        return FerricError::NotFound;
    };

    let needed = s.len() + 1; // message bytes + NUL terminator

    if buf.is_null() {
        *out_len = needed;
        return if buf_len == 0 {
            FerricError::Ok // size query: null buf + zero len → report needed size
        } else {
            FerricError::InvalidArgument // nonsensical: non-zero len but null buf
        };
    }

    if buf_len == 0 {
        *out_len = needed;
        return FerricError::BufferTooSmall;
    }

    if buf_len >= needed {
        // Full copy: message bytes then NUL terminator
        std::ptr::copy_nonoverlapping(s.as_ptr(), buf.cast::<u8>(), s.len());
        *buf.add(s.len()) = 0;
        *out_len = needed;
        FerricError::Ok
    } else {
        // Truncation: copy buf_len - 1 bytes then NUL terminator
        let copy_len = buf_len - 1;
        std::ptr::copy_nonoverlapping(s.as_ptr(), buf.cast::<u8>(), copy_len);
        *buf.add(copy_len) = 0;
        *out_len = needed;
        FerricError::BufferTooSmall
    }
}

#[cfg(kani)]
mod kani_proofs;
