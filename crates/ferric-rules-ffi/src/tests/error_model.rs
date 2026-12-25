//! Tests for the FFI error model.

use crate::engine::ferric_engine_load_string;
use crate::error::{
    clear_global_error, ferric_clear_error_global, ferric_last_error_global, map_engine_error,
    map_load_error, set_engine_and_global_error, set_global_error, with_global_error,
    EngineErrorState, FerricError,
};
use std::ffi::{CStr, CString};

#[test]
fn ferric_error_ok_is_zero() {
    assert_eq!(FerricError::Ok as i32, 0);
}

#[test]
fn ferric_error_codes_are_distinct() {
    let codes = [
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
        FerricError::ResourceLimit,
        FerricError::InternalError,
    ];
    let as_ints: Vec<i32> = codes.iter().map(|c| *c as i32).collect();
    let unique: std::collections::HashSet<i32> = as_ints.iter().copied().collect();
    assert_eq!(
        as_ints.len(),
        unique.len(),
        "all error codes must be distinct"
    );
}

#[test]
fn global_error_starts_empty() {
    clear_global_error();
    with_global_error(|msg| assert!(msg.is_none()));
}

#[test]
fn set_and_retrieve_global_error() {
    clear_global_error();
    set_global_error("test error message".to_string());
    with_global_error(|msg| {
        assert_eq!(msg, Some("test error message"));
    });
    clear_global_error();
}

#[test]
fn clear_global_error_removes_message() {
    set_global_error("an error".to_string());
    clear_global_error();
    with_global_error(|msg| assert!(msg.is_none()));
}

#[test]
fn global_error_overwrite() {
    set_global_error("first".to_string());
    set_global_error("second".to_string());
    with_global_error(|msg| assert_eq!(msg, Some("second")));
    clear_global_error();
}

#[test]
fn engine_error_state_starts_empty() {
    let state = EngineErrorState::new();
    assert!(state.message().is_none());
}

#[test]
fn engine_error_state_set_and_read() {
    let mut state = EngineErrorState::new();
    state.set("engine error".to_string());
    assert_eq!(state.message(), Some("engine error"));
}

#[test]
fn engine_error_state_clear() {
    let mut state = EngineErrorState::new();
    state.set("error".to_string());
    state.clear();
    assert!(state.message().is_none());
}

#[test]
fn map_engine_module_not_found() {
    use ferric_rules_runtime::engine::EngineError;
    let err = EngineError::ModuleNotFound("MAIN".to_string());
    assert_eq!(map_engine_error(&err), FerricError::NotFound);
}

#[test]
fn map_partial_match_limit() {
    use ferric_rules_runtime::{EngineError, LoadError};
    let engine = || EngineError::PartialMatchLimit { limit: 5 };
    assert_eq!(map_engine_error(&engine()), FerricError::ResourceLimit);
    let refused = LoadError::Engine(engine());
    assert_eq!(map_load_error(&refused), FerricError::ResourceLimit);
    let rule = LoadError::PartialMatchLimit {
        rule: "r".to_string(),
        limit: 5,
        line: 1,
        column: 1,
    };
    assert_eq!(map_load_error(&rule), FerricError::ResourceLimit);
}

#[test]
fn map_split_attempt_limit() {
    use ferric_rules_runtime::{EngineError, LoadError};
    let engine = || EngineError::SplitAttemptLimit { limit: 5 };
    assert_eq!(map_engine_error(&engine()), FerricError::ResourceLimit);
    let refused = LoadError::Engine(engine());
    assert_eq!(map_load_error(&refused), FerricError::ResourceLimit);
    let rule = LoadError::SplitAttemptLimit {
        rule: "r".to_string(),
        limit: 5,
        line: 1,
        column: 1,
    };
    assert_eq!(map_load_error(&rule), FerricError::ResourceLimit);
}

#[test]
fn map_load_parse_error() {
    use ferric_rules_parser::{parse_sexprs, FileId};
    use ferric_rules_runtime::loader::LoadError;
    let parse = parse_sexprs("(", FileId(0))
        .errors
        .into_iter()
        .next()
        .expect("expected parse error for malformed source");
    let err = LoadError::Parse(parse);
    assert_eq!(map_load_error(&err), FerricError::ParseError);
}

#[test]
fn map_load_compile_error() {
    use ferric_rules_runtime::loader::LoadError;
    let err = LoadError::Compile("invalid pattern".to_string());
    assert_eq!(map_load_error(&err), FerricError::CompileError);
}

#[test]
fn map_load_io_error() {
    use ferric_rules_runtime::loader::LoadError;
    let err = LoadError::Io(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "file not found",
    ));
    assert_eq!(map_load_error(&err), FerricError::IoError);
}

#[test]
fn global_error_c_api_null_when_empty() {
    clear_global_error();
    unsafe {
        let ptr = ferric_last_error_global();
        assert!(ptr.is_null());
    }
}

#[test]
fn global_error_c_api_returns_message() {
    set_global_error("hello from FFI".to_string());
    unsafe {
        let ptr = ferric_last_error_global();
        assert!(!ptr.is_null());
        let cstr = std::ffi::CStr::from_ptr(ptr);
        assert_eq!(cstr.to_str().unwrap(), "hello from FFI");
    }
    clear_global_error();
}

#[test]
fn global_error_pointer_survives_a_repeated_read() {
    // A second read does not change the global channel, so it must not
    // invalidate the pointer the first read returned. Each read used to
    // replace the cached C string, freeing the first pointer's buffer.
    let source = CString::new("(defrule r =>)").unwrap();
    unsafe {
        assert_eq!(
            ferric_engine_load_string(std::ptr::null_mut(), source.as_ptr()),
            FerricError::NullPointer
        );
        let first = ferric_last_error_global();
        let second = ferric_last_error_global();
        assert!(!first.is_null());
        assert_eq!(first, second, "an unchanged message keeps its pointer");
        assert_eq!(
            CStr::from_ptr(first).to_str().unwrap(),
            "engine pointer is null"
        );
    }
    clear_global_error();
}

#[test]
fn global_error_pointer_for_a_changed_message_reads_the_new_message() {
    set_global_error("first failure".to_string());
    unsafe {
        let first = ferric_last_error_global();
        assert_eq!(CStr::from_ptr(first).to_str().unwrap(), "first failure");

        set_global_error("second failure".to_string());
        let second = ferric_last_error_global();
        assert!(!second.is_null());
        assert_eq!(CStr::from_ptr(second).to_str().unwrap(), "second failure");

        // The new pointer is in turn kept by a repeated read.
        assert_eq!(ferric_last_error_global(), second);
        assert_eq!(CStr::from_ptr(second).to_str().unwrap(), "second failure");
    }
    clear_global_error();
}

#[test]
fn global_error_pointer_for_an_interior_nul_message_survives_a_repeated_read() {
    // A message with an interior NUL is not a C string: the accessor returns
    // the empty string for it, and keeps that pointer too.
    set_global_error("bad\0message".to_string());
    unsafe {
        let first = ferric_last_error_global();
        let second = ferric_last_error_global();
        assert!(!first.is_null());
        assert_eq!(first, second, "an unchanged message keeps its pointer");
        assert_eq!(CStr::from_ptr(first).to_bytes(), b"");
    }
    clear_global_error();
}

#[test]
fn global_error_pointer_never_keeps_a_stale_text() {
    // The cached C string may be kept only when it holds exactly the new
    // text: not when the new text merely has the same length, extends it,
    // is a prefix of it, or is the empty string that stands in for an
    // interior-NUL message.
    let cases: [(&str, &str, &[u8]); 5] = [
        ("failure one", "failure two", b"failure two"),
        (
            "engine failure",
            "engine failure: detail",
            b"engine failure: detail",
        ),
        (
            "engine failure: detail",
            "engine failure",
            b"engine failure",
        ),
        ("engine failure", "engine\0failure", b""),
        ("bad\0message", "message", b"message"),
    ];
    for (first, second, expected) in cases {
        set_global_error(first.to_string());
        unsafe {
            let p0 = ferric_last_error_global();
            assert!(!p0.is_null());

            set_global_error(second.to_string());
            let p1 = ferric_last_error_global();
            assert!(!p1.is_null());
            assert_eq!(
                CStr::from_ptr(p1).to_bytes(),
                expected,
                "{first:?} -> {second:?}"
            );

            // The new pointer is in turn kept by a repeated read.
            assert_eq!(ferric_last_error_global(), p1);
            assert_eq!(
                CStr::from_ptr(p1).to_bytes(),
                expected,
                "{first:?} -> {second:?}"
            );
        }
        clear_global_error();
    }
}

#[test]
fn global_clear_c_api_works() {
    set_global_error("some error".to_string());
    ferric_clear_error_global();
    unsafe {
        let ptr = ferric_last_error_global();
        assert!(ptr.is_null());
    }
}

#[test]
fn error_channels_are_independent() {
    // Global and per-engine errors should not interfere with each other.
    clear_global_error();
    let mut state = EngineErrorState::new();

    set_global_error("global error".to_string());
    state.set("engine error".to_string());

    with_global_error(|msg| assert_eq!(msg, Some("global error")));
    assert_eq!(state.message(), Some("engine error"));

    clear_global_error();
    assert!(state.message().is_some()); // engine error unaffected

    state.clear();
    with_global_error(|msg| assert!(msg.is_none())); // global still clear
}

#[test]
fn set_engine_and_global_error_mirrors_message() {
    clear_global_error();
    let mut state = EngineErrorState::new();
    set_engine_and_global_error(&mut state, "current failure".to_string());
    assert_eq!(state.message(), Some("current failure"));
    with_global_error(|msg| assert_eq!(msg, Some("current failure")));
    clear_global_error();
}
