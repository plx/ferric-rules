//! Kani proof harnesses for `types` (C ABI value layer). Draft.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

// ---------------------------------------------------------------------------
// Stubs (see the module documentation)
// ---------------------------------------------------------------------------

/// Number of diagnostics published to the global error channel during the
/// current harness (each harness is a separate program starting from 0).
static GLOBAL_ERRORS: AtomicUsize = AtomicUsize::new(0);

fn global_errors() -> usize {
    GLOBAL_ERRORS.load(Ordering::Relaxed)
}

/// Stub for `crate::error::set_global_error`: counts the publication and
/// releases the message.
#[allow(dead_code, clippy::needless_pass_by_value)]
fn stub_set_global_error(message: String) {
    drop(message);
    GLOBAL_ERRORS.fetch_add(1, Ordering::Relaxed);
}

/// Stub for `std::fmt::format`: diagnostic text is not modeled.
#[allow(dead_code, clippy::needless_pass_by_value)]
fn stub_format(_args: std::fmt::Arguments<'_>) -> String {
    String::new()
}

// ---------------------------------------------------------------------------
// Observation helpers and independent specifications
// ---------------------------------------------------------------------------

/// Every field of a `FerricValue`, pointers as addresses, floats as bits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Fields {
    tag: u32,
    integer: i64,
    float_bits: u64,
    string: usize,
    mf_ptr: usize,
    mf_len: usize,
    ext_id: u32,
    ext_ptr: usize,
}

/// The documented all-zero/null Void value (types.rs `FerricValue::void`).
const VOID: Fields = Fields {
    tag: 0,
    integer: 0,
    float_bits: 0,
    string: 0,
    mf_ptr: 0,
    mf_len: 0,
    ext_id: 0,
    ext_ptr: 0,
};

fn fields(value: &FerricValue) -> Fields {
    Fields {
        tag: value.value_type,
        integer: value.integer,
        float_bits: value.float.to_bits(),
        string: value.string_ptr.addr(),
        mf_ptr: value.multifield_ptr.addr(),
        mf_len: value.multifield_len,
        ext_id: value.external_type_id,
        ext_ptr: value.external_pointer.addr(),
    }
}

/// A pointer value that is not dereferenceable (any address, no provenance).
/// Kani reports any read, write or free through it.
fn garbage<T>() -> *mut T {
    ptr::without_provenance_mut(kani::any())
}

/// Arbitrary stale contents of caller storage that holds no live
/// Ferric-owned resources (the documented precondition of every `out_value`).
fn stale_value() -> FerricValue {
    FerricValue {
        value_type: kani::any(),
        integer: kani::any(),
        float: kani::any(),
        string_ptr: garbage(),
        multifield_ptr: garbage(),
        multifield_len: kani::any(),
        external_type_id: kani::any(),
        external_pointer: garbage(),
    }
}

/// Documented tags whose `string_ptr` is active (types.rs:251-262).
fn spec_is_text(tag: u32) -> bool {
    tag == 3 || tag == 4 || tag == 7
}

/// Index of the first NUL byte, if any.
fn spec_first_nul(bytes: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0 {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Well-formed UTF-8, written from the Unicode Standard, Table 3-7
/// ("Well-Formed UTF-8 Byte Sequences").
fn spec_utf8_valid(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        // (continuation bytes, allowed range of the first continuation byte)
        let (extra, lo, hi): (usize, u8, u8) = match bytes[i] {
            0x00..=0x7F => (0, 0, 0),
            0xC2..=0xDF => (1, 0x80, 0xBF),
            0xE0 => (2, 0xA0, 0xBF),
            0xE1..=0xEC | 0xEE..=0xEF => (2, 0x80, 0xBF),
            0xED => (2, 0x80, 0x9F),
            0xF0 => (3, 0x90, 0xBF),
            0xF1..=0xF3 => (3, 0x80, 0xBF),
            0xF4 => (3, 0x80, 0x8F),
            _ => return false,
        };
        if bytes.len() - i - 1 < extra {
            return false;
        }
        let mut k = 1;
        while k <= extra {
            let byte = bytes[i + k];
            let (low, high) = if k == 1 { (lo, hi) } else { (0x80, 0xBF) };
            if byte < low || byte > high {
                return false;
            }
            k += 1;
        }
        i += 1 + extra;
    }
    true
}

/// Assert that the NUL-terminated string at `s` is exactly `expected`.
unsafe fn assert_c_string_eq(s: *const c_char, expected: &[u8]) {
    assert!(!s.is_null());
    let bytes = s.cast::<u8>();
    let mut i = 0;
    while i < expected.len() {
        assert_eq!(*bytes.add(i), expected[i]);
        i += 1;
    }
    assert_eq!(*bytes.add(expected.len()), 0);
}

// ---------------------------------------------------------------------------
// Discriminants coming from C
// ---------------------------------------------------------------------------

#[kani::proof]
#[kani::unwind(10)]
#[kani::stub(std::fmt::format, stub_format)]
fn value_type_discriminants_are_validated_exactly() {
    // ferric.h FERRIC_VALUE_TYPE_* / types.rs:191-201.
    let documented = [
        (FerricValueType::Void, 0_u32),
        (FerricValueType::Integer, 1),
        (FerricValueType::Float, 2),
        (FerricValueType::Symbol, 3),
        (FerricValueType::String, 4),
        (FerricValueType::Multifield, 5),
        (FerricValueType::ExternalAddress, 6),
        (FerricValueType::InstanceName, 7),
    ];
    let raw: u32 = kani::any();
    let mut expected = None;
    for (variant, number) in documented {
        assert_eq!(variant.as_raw(), number);
        if number == raw {
            expected = Some(variant);
        }
    }
    assert_eq!(FerricValueType::from_raw(raw), expected);
    assert_eq!(FerricValueType::try_from(raw).ok(), expected);
    kani::cover!(expected.is_none());
    kani::cover!(expected == Some(FerricValueType::InstanceName));
}

#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(std::fmt::format, stub_format)]
fn config_discriminants_are_validated_exactly() {
    // ferric.h FERRIC_STRING_ENCODING_* and FERRIC_CONFLICT_STRATEGY_*.
    let encodings = [
        (0_u32, StringEncoding::Ascii),
        (1, StringEncoding::Utf8),
        (2, StringEncoding::AsciiSymbolsUtf8Strings),
    ];
    let strategies = [
        (0_u32, ConflictResolutionStrategy::Depth),
        (1, ConflictResolutionStrategy::Breadth),
        (2, ConflictResolutionStrategy::Lex),
        (3, ConflictResolutionStrategy::Mea),
    ];
    let config = FerricConfig {
        string_encoding: kani::any(),
        strategy: kani::any(),
        max_call_depth: kani::any(),
    };
    let mut encoding = None;
    for (number, value) in encodings {
        if number == config.string_encoding {
            encoding = Some(value);
        }
    }
    let mut strategy = None;
    for (number, value) in strategies {
        if number == config.strategy {
            strategy = Some(value);
        }
    }
    assert_eq!(
        FerricStringEncoding::from_raw(config.string_encoding).map(StringEncoding::from),
        encoding
    );
    assert_eq!(
        FerricStringEncoding::try_from(config.string_encoding)
            .ok()
            .map(StringEncoding::from),
        encoding
    );
    assert_eq!(
        FerricConflictStrategy::from_raw(config.strategy).map(ConflictResolutionStrategy::from),
        strategy
    );
    assert_eq!(
        FerricConflictStrategy::try_from(config.strategy)
            .ok()
            .map(ConflictResolutionStrategy::from),
        strategy
    );
    match (encoding, strategy, engine_config_from_ffi(&config)) {
        (Some(encoding), Some(strategy), Ok(runtime)) => {
            assert_eq!(runtime.string_encoding, encoding);
            assert_eq!(runtime.strategy, strategy);
            assert_eq!(runtime.max_call_depth, config.max_call_depth);
            kani::cover!(true);
        }
        (Some(_), Some(_), Err(_)) => panic!("valid config rejected"),
        (_, _, Ok(_)) => panic!("invalid config accepted"),
        (_, _, Err(_)) => {
            kani::cover!(true);
        }
    }
    // Documented default (types.rs:120-127): UTF-8, depth strategy, 64.
    let default = FerricConfig::default();
    assert_eq!(default.string_encoding, 1);
    assert_eq!(default.strategy, 0);
    assert_eq!(default.max_call_depth, 64);
}

// ---------------------------------------------------------------------------
// NUL-terminated constructors
// ---------------------------------------------------------------------------

/// `ferric_value_symbol` / `ferric_value_string` on a caller buffer of `N`
/// bytes whose last byte is NUL (any earlier bytes, so the C string has any
/// length `0..N`), or on null.
fn check_nul_terminated_constructor<const N: usize>() {
    let mut buf: [u8; N] = kani::any();
    buf[N - 1] = 0;
    let original = buf;
    let input = buf.as_mut_ptr();
    let null: bool = kani::any();
    let name: *const c_char = if null {
        ptr::null()
    } else {
        input.cast_const().cast()
    };
    let symbol: bool = kani::any();
    let mut value = unsafe {
        if symbol {
            __ferric_ffi_impl_ferric_value_symbol(name)
        } else {
            __ferric_ffi_impl_ferric_value_string(name)
        }
    };
    if null {
        // Documented: null input returns a void value.
        assert_eq!(fields(&value), VOID);
        kani::cover!(symbol);
        return;
    }
    // The input is only read.
    let mut i = 0;
    while i < N {
        assert_eq!(buf[i], original[i]);
        i += 1;
    }
    let length = spec_first_nul(&original).expect("buffer ends with NUL");
    let produced = fields(&value);
    assert_eq!(produced.tag, if symbol { 3 } else { 4 });
    assert_eq!(
        Fields {
            tag: 0,
            string: 0,
            ..produced
        },
        VOID
    );
    // The caller reuses its buffer: the value owns an independent copy of
    // exactly the bytes before the first NUL.
    let mut i = 0;
    while i < N {
        unsafe { *input.add(i) = kani::any() };
        i += 1;
    }
    unsafe { assert_c_string_eq(value.string_ptr, &original[..length]) };
    // Releasing it frees exactly its allocation and leaves the struct as is.
    assert_eq!(
        unsafe { __ferric_ffi_impl_ferric_value_free(&raw mut value) },
        FerricError::Ok
    );
    assert_eq!(fields(&value), produced);
    assert_eq!(global_errors(), 0);
    kani::cover!(length == 0);
    kani::cover!(length == N - 1);
}

#[kani::proof]
#[kani::unwind(7)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn nul_terminated_constructors_copy_exactly() {
    check_nul_terminated_constructor::<6>();
}

// ---------------------------------------------------------------------------
// Pointer-plus-length constructors
// ---------------------------------------------------------------------------

/// Assert that `value` is exactly a text value with `tag` owning a copy of
/// `bytes` (every other field void), then release it with
/// `ferric_value_free`, which must succeed without a diagnostic.
unsafe fn check_and_free_text(value: &mut FerricValue, tag: u32, bytes: &[u8]) {
    let produced = fields(value);
    assert_eq!(
        produced,
        Fields {
            tag,
            string: produced.string,
            ..VOID
        }
    );
    assert_c_string_eq(value.string_ptr, bytes);
    let errors = global_errors();
    assert_eq!(__ferric_ffi_impl_ferric_value_free(value), FerricError::Ok);
    assert_eq!(fields(value), produced);
    assert_eq!(global_errors(), errors);
}

/// Call the pointer-plus-length constructor documented to produce `tag`.
unsafe fn bytes_constructor(
    tag: u32,
    data: *const u8,
    len: usize,
    out_value: *mut FerricValue,
) -> FerricError {
    match tag {
        3 => __ferric_ffi_impl_ferric_value_symbol_bytes(data, len, out_value),
        4 => __ferric_ffi_impl_ferric_value_string_bytes(data, len, out_value),
        _ => __ferric_ffi_impl_ferric_value_instance_name_bytes(data, len, out_value),
    }
}

/// Which documented case a call fell into.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BytesOutcome {
    OutNull,
    DataNullNonEmpty,
    InvalidUtf8,
    EmbeddedNul,
    Accepted { data_null: bool },
}

/// `ferric_value_{symbol,string,instance_name}_bytes` with: `data` null (any
/// `len`) or a caller buffer of `N` arbitrary bytes (`len == N`); `out_value`
/// null or caller storage with arbitrary stale contents.
fn check_bytes_constructor<const N: usize>() -> BytesOutcome {
    let mut buf: [u8; N] = kani::any();
    let original = buf;
    let input = buf.as_mut_ptr();
    let tag: u32 = if kani::any() {
        3
    } else if kani::any() {
        4
    } else {
        7
    };
    if kani::any() {
        // Null `out_value` is rejected before `data` is read: here `data`
        // is not even dereferenceable.
        let rc = unsafe { bytes_constructor(tag, garbage(), kani::any(), ptr::null_mut()) };
        assert_eq!(rc, FerricError::NullPointer);
        assert_eq!(global_errors(), 1);
        return BytesOutcome::OutNull;
    }
    let mut out = stale_value();
    if kani::any() {
        let len: usize = kani::any();
        let rc = unsafe { bytes_constructor(tag, ptr::null(), len, &raw mut out) };
        if len != 0 {
            assert_eq!(rc, FerricError::NullPointer);
            assert_eq!(fields(&out), VOID);
            assert_eq!(global_errors(), 1);
            return BytesOutcome::DataNullNonEmpty;
        }
        // Documented: null with zero length creates an empty text value.
        assert_eq!(rc, FerricError::Ok);
        assert_eq!(global_errors(), 0);
        unsafe { check_and_free_text(&mut out, tag, &[]) };
        return BytesOutcome::Accepted { data_null: true };
    }
    let rc = unsafe { bytes_constructor(tag, input.cast_const(), N, &raw mut out) };
    let utf8 = spec_utf8_valid(&original);
    let nul = spec_first_nul(&original).is_some();
    if !utf8 || nul {
        assert_eq!(rc, FerricError::InvalidArgument);
        assert_eq!(fields(&out), VOID);
        assert_eq!(global_errors(), 1);
        return if utf8 {
            BytesOutcome::EmbeddedNul
        } else {
            BytesOutcome::InvalidUtf8
        };
    }
    assert_eq!(rc, FerricError::Ok);
    assert_eq!(global_errors(), 0);
    // The caller reuses its buffer: the value owns an independent copy.
    let mut i = 0;
    while i < N {
        unsafe { *input.add(i) = kani::any() };
        i += 1;
    }
    unsafe { check_and_free_text(&mut out, tag, &original) };
    kani::cover!(tag == 7);
    BytesOutcome::Accepted { data_null: false }
}

#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn bytes_constructors_len0() {
    let outcome = check_bytes_constructor::<0>();
    kani::cover!(outcome == BytesOutcome::OutNull);
    kani::cover!(outcome == BytesOutcome::DataNullNonEmpty);
    kani::cover!(outcome == BytesOutcome::Accepted { data_null: true });
    kani::cover!(outcome == BytesOutcome::Accepted { data_null: false });
}

macro_rules! bytes_constructor_harnesses {
    ($($name:ident => $len:literal),* $(,)?) => {$(
        #[kani::proof]
        #[kani::unwind(6)]
        #[kani::stub(crate::error::set_global_error, stub_set_global_error)]
        #[kani::stub(std::fmt::format, stub_format)]
        fn $name() {
            let outcome = check_bytes_constructor::<$len>();
            kani::cover!(outcome == BytesOutcome::OutNull);
            kani::cover!(outcome == BytesOutcome::DataNullNonEmpty);
            kani::cover!(outcome == BytesOutcome::InvalidUtf8);
            kani::cover!(outcome == BytesOutcome::EmbeddedNul);
            kani::cover!(outcome == BytesOutcome::Accepted { data_null: true });
            kani::cover!(outcome == BytesOutcome::Accepted { data_null: false });
        }
    )*};
}

bytes_constructor_harnesses!(
    bytes_constructors_len1 => 1,
    bytes_constructors_len2 => 2,
    bytes_constructors_len3 => 3,
    bytes_constructors_len4 => 4,
);

// ---------------------------------------------------------------------------
// Resource release
// ---------------------------------------------------------------------------

/// A Ferric-owned one-byte C string, allocated as the constructors do.
fn owned_c_string(byte: u8) -> *mut c_char {
    CString::new([byte | 1]).expect("non-NUL").into_raw()
}

/// A Ferric-owned value array, allocated as `OwnedFerricValues` does.
fn owned_array(values: Vec<FerricValue>) -> *mut FerricValue {
    Box::into_raw(values.into_boxed_slice()).cast::<FerricValue>()
}

fn text_value(tag: FerricValueType, string_ptr: *mut c_char) -> FerricValue {
    FerricValue {
        value_type: tag.as_raw(),
        string_ptr,
        ..FerricValue::void()
    }
}

fn multifield_value(multifield_ptr: *mut FerricValue, multifield_len: usize) -> FerricValue {
    FerricValue {
        value_type: FerricValueType::Multifield.as_raw(),
        multifield_ptr,
        multifield_len,
        ..FerricValue::void()
    }
}

/// Release what a test built and production must not have freed. If
/// production had freed any of it, this is a double free (reported by Kani).
unsafe fn release_c_string(s: *mut c_char) {
    drop(CString::from_raw(s));
}

unsafe fn release_array(values: *mut FerricValue, len: usize) {
    drop(Box::from_raw(ptr::slice_from_raw_parts_mut(values, len)));
}

/// A one-element caller array that free must never touch: its element is a
/// String whose pointer is garbage, so interpreting the array at all is
/// reported (freeing a stack array, or reading through the garbage pointer).
fn poison_array() -> [FerricValue; 1] {
    [FerricValue {
        value_type: FerricValueType::String.as_raw(),
        string_ptr: garbage(),
        ..FerricValue::void()
    }]
}

/// Free on one value with any tag: exactly the active, documented-owned
/// fields are released, and nothing else is interpreted: inactive string and
/// external pointers are garbage, an inactive array pointer addresses a
/// `poison_array`, and an unknown-tagged value has all of these.
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn free_interprets_exactly_the_active_fields() {
    assert_eq!(
        unsafe { __ferric_ffi_impl_ferric_value_free(ptr::null_mut()) },
        FerricError::Ok
    );
    let mut poison = poison_array();
    let tag: u32 = kani::any();
    let owned: bool = kani::any();
    let mut value = stale_value();
    value.value_type = tag;
    value.multifield_ptr = poison.as_mut_ptr();
    value.multifield_len = 1;
    if spec_is_text(tag) {
        value.string_ptr = if owned {
            owned_c_string(kani::any())
        } else {
            ptr::null_mut()
        };
    }
    if tag == 5 {
        value.multifield_ptr = if owned {
            owned_array(vec![__ferric_ffi_impl_ferric_value_integer(kani::any())])
        } else {
            ptr::null_mut()
        };
    }
    let before = fields(&value);
    let rc = unsafe { __ferric_ffi_impl_ferric_value_free(&raw mut value) };
    let known = tag <= 7;
    assert_eq!(
        rc,
        if known {
            FerricError::Ok
        } else {
            FerricError::InvalidArgument
        }
    );
    assert_eq!(global_errors(), usize::from(!known));
    // The caller's struct itself is neither freed nor modified.
    assert_eq!(fields(&value), before);
    kani::cover!(!known);
    kani::cover!(spec_is_text(tag) && owned);
    kani::cover!(spec_is_text(tag) && !owned);
    kani::cover!(tag == 5 && owned);
    kani::cover!(tag == 6);
}

/// A Multifield with a null array owns nothing, whatever its length.
#[kani::proof]
#[kani::unwind(2)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn free_null_multifield_array_owns_nothing() {
    let mut value = multifield_value(ptr::null_mut(), kani::any());
    let before = fields(&value);
    assert_eq!(
        unsafe { __ferric_ffi_impl_ferric_value_free(&raw mut value) },
        FerricError::Ok
    );
    assert_eq!(fields(&value), before);
    assert_eq!(global_errors(), 0);
}

/// Owned tree `[String, [Symbol, Integer]]` with no node or exactly one node
/// carrying an unknown tag: free reports the unknown tag and releases
/// everything except that node's own payload.
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn free_owned_tree_skips_exactly_unknown_tagged_payloads() {
    let a = owned_c_string(kani::any());
    let b = owned_c_string(kani::any());
    let inner = owned_array(vec![
        text_value(FerricValueType::Symbol, b),
        __ferric_ffi_impl_ferric_value_integer(kani::any()),
    ]);
    let outer = owned_array(vec![
        text_value(FerricValueType::String, a),
        multifield_value(inner, 2),
    ]);
    let mut root = multifield_value(outer, 2);
    // 0: none, 1: root, 2: the string, 3: the nested multifield,
    // 4: the nested symbol, 5: the nested integer.
    let corrupted: u8 = kani::any();
    let bad_tag: u32 = kani::any_where(|tag: &u32| *tag > 7);
    unsafe {
        match corrupted {
            1 => root.value_type = bad_tag,
            2 => (*outer).value_type = bad_tag,
            3 => (*outer.add(1)).value_type = bad_tag,
            4 => (*inner).value_type = bad_tag,
            5 => (*inner.add(1)).value_type = bad_tag,
            _ => {}
        }
    }
    let rc = unsafe { __ferric_ffi_impl_ferric_value_free(&raw mut root) };
    let any_corrupted = (1..=5).contains(&corrupted);
    assert_eq!(
        rc,
        if any_corrupted {
            FerricError::InvalidArgument
        } else {
            FerricError::Ok
        }
    );
    assert_eq!(global_errors(), usize::from(any_corrupted));
    // Production must have released everything else (memory-leak check).
    unsafe {
        match corrupted {
            1 => {
                release_c_string(a);
                release_c_string(b);
                release_array(inner, 2);
                release_array(outer, 2);
            }
            2 => release_c_string(a),
            3 => {
                release_c_string(b);
                release_array(inner, 2);
            }
            4 => release_c_string(b),
            _ => {}
        }
    }
    kani::cover!(corrupted == 0);
    kani::cover!(corrupted == 1);
    kani::cover!(corrupted == 3);
    kani::cover!(corrupted == 5);
}

/// `ferric_value_array_free`: null (any length) and length 0 (any pointer)
/// are no-ops; an owned array `[String, [Integer]]` with no or one
/// unknown-tagged element releases every known element and the array.
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn array_free_releases_known_elements_and_the_array() {
    assert_eq!(
        unsafe { __ferric_ffi_impl_ferric_value_array_free(ptr::null_mut(), kani::any()) },
        FerricError::Ok
    );
    assert_eq!(
        unsafe { __ferric_ffi_impl_ferric_value_array_free(garbage(), 0) },
        FerricError::Ok
    );
    assert_eq!(global_errors(), 0);
    let a = owned_c_string(kani::any());
    let inner = owned_array(vec![__ferric_ffi_impl_ferric_value_integer(kani::any())]);
    let array = owned_array(vec![
        text_value(FerricValueType::String, a),
        multifield_value(inner, 1),
    ]);
    // 0: none, 1: the string, 2: the multifield, 3: the nested integer.
    let corrupted: u8 = kani::any();
    let bad_tag: u32 = kani::any_where(|tag: &u32| *tag > 7);
    unsafe {
        match corrupted {
            1 => (*array).value_type = bad_tag,
            2 => (*array.add(1)).value_type = bad_tag,
            3 => (*inner).value_type = bad_tag,
            _ => {}
        }
    }
    let rc = unsafe { __ferric_ffi_impl_ferric_value_array_free(array, 2) };
    let any_corrupted = (1..=3).contains(&corrupted);
    assert_eq!(
        rc,
        if any_corrupted {
            FerricError::InvalidArgument
        } else {
            FerricError::Ok
        }
    );
    assert_eq!(global_errors(), usize::from(any_corrupted));
    unsafe {
        match corrupted {
            1 => release_c_string(a),
            2 => release_array(inner, 1),
            _ => {}
        }
    }
    kani::cover!(corrupted == 0);
    kani::cover!(corrupted == 2);
    kani::cover!(corrupted == 3);
}

/// `ferric_string_free`: null is a no-op; a constructor's string is freed
/// (memory-leak check), as the header documents for Ferric-owned strings.
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn string_free_releases_constructor_strings() {
    unsafe { __ferric_ffi_impl_ferric_string_free(ptr::null_mut()) };
    let mut text: [u8; 3] = kani::any();
    text[2] = 0;
    let value = unsafe { __ferric_ffi_impl_ferric_value_string(text.as_ptr().cast()) };
    unsafe { __ferric_ffi_impl_ferric_string_free(value.string_ptr) };
    let mut out = FerricValue::void();
    let rc = unsafe { __ferric_ffi_impl_ferric_value_symbol_bytes(text.as_ptr(), 1, &raw mut out) };
    if rc == FerricError::Ok {
        unsafe { __ferric_ffi_impl_ferric_string_free(out.string_ptr) };
    }
    kani::cover!(rc == FerricError::Ok);
    kani::cover!(rc == FerricError::InvalidArgument);
}

// ---------------------------------------------------------------------------
// Multifield deep copy: flat arrays
// ---------------------------------------------------------------------------

/// A borrowed element with any tag and payload. Active string pointers are
/// null or address `text`; inactive string and external pointers are
/// garbage. The array pointer is null with any length (nested arrays:
/// `multifield_copy_nested_*`).
fn borrowed_flat_element(text: *mut u8) -> FerricValue {
    let tag: u32 = kani::any();
    FerricValue {
        value_type: tag,
        integer: kani::any(),
        float: kani::any(),
        string_ptr: if spec_is_text(tag) {
            if kani::any() {
                ptr::null_mut()
            } else {
                text.cast()
            }
        } else {
            garbage()
        },
        multifield_ptr: if tag == 5 { ptr::null_mut() } else { garbage() },
        multifield_len: kani::any(),
        external_type_id: kani::any(),
        external_pointer: garbage::<c_void>(),
    }
}

/// Documented acceptance of one flat element (types.rs:787-791).
fn spec_flat_element_ok(source: &Fields) -> bool {
    match source.tag {
        0 | 1 | 2 | 6 => true,
        3 | 4 | 7 => source.string != 0,
        5 => source.mf_len == 0,
        _ => false,
    }
}

/// The copy of an accepted flat element: same tag, active payload copied
/// (strings into a fresh allocation, external pointers shallowly), every
/// inactive field cleared.
unsafe fn assert_flat_copy(copy: &FerricValue, source: &Fields, text: &[u8]) {
    let copied = fields(copy);
    assert_eq!(copied.tag, source.tag);
    let mut expected = Fields {
        tag: source.tag,
        ..VOID
    };
    match source.tag {
        1 => expected.integer = source.integer,
        2 => expected.float_bits = source.float_bits,
        3 | 4 | 7 => {
            assert_ne!(copied.string, source.string);
            assert_c_string_eq(copy.string_ptr, text);
            expected.string = copied.string;
        }
        6 => {
            expected.ext_id = source.ext_id;
            expected.ext_ptr = source.ext_ptr;
        }
        _ => {}
    }
    assert_eq!(copied, expected);
}

/// `ferric_value_multifield_copy` with a null `out_value` (any elements), and
/// with null `elements` and any length.
#[kani::proof]
#[kani::unwind(3)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn multifield_copy_null_arguments() {
    let element = __ferric_ffi_impl_ferric_value_integer(kani::any());
    let (elements, len): (*const FerricValue, usize) = if kani::any() {
        (ptr::null(), kani::any())
    } else {
        (&raw const element, 1)
    };
    let rc =
        unsafe { __ferric_ffi_impl_ferric_value_multifield_copy(elements, len, ptr::null_mut()) };
    assert_eq!(rc, FerricError::NullPointer);
    assert_eq!(global_errors(), 1);

    let mut out = stale_value();
    let len: usize = kani::any();
    let rc =
        unsafe { __ferric_ffi_impl_ferric_value_multifield_copy(ptr::null(), len, &raw mut out) };
    if len == 0 {
        // Documented: an empty multifield.
        assert_eq!(rc, FerricError::Ok);
        assert_eq!(fields(&out), Fields { tag: 5, ..VOID });
        assert_eq!(global_errors(), 1);
        assert_eq!(
            unsafe { __ferric_ffi_impl_ferric_value_free(&raw mut out) },
            FerricError::Ok
        );
    } else {
        assert_eq!(rc, FerricError::NullPointer);
        assert_eq!(fields(&out), VOID);
        assert_eq!(global_errors(), 2);
    }
    kani::cover!(len == 0);
    kani::cover!(len > 0);
}

/// `ferric_value_multifield_copy` on `L` borrowed flat elements into stale
/// `out_value` storage. Returns whether the input was accepted and the
/// elements' fields, for the harnesses' covers.
fn check_flat_multifield_copy<const L: usize>() -> (bool, [Fields; L]) {
    let mut texts: [[u8; 3]; L] = kani::any();
    let mut i = 0;
    while i < L {
        texts[i][2] = 0;
        i += 1;
    }
    let original_texts = texts;
    let text_ptrs: [*mut u8; L] = std::array::from_fn(|i| texts[i].as_mut_ptr());
    let mut elements: [FerricValue; L] =
        std::array::from_fn(|i| borrowed_flat_element(text_ptrs[i]));
    let sources: [Fields; L] = std::array::from_fn(|i| fields(&elements[i]));
    let elements_ptr = elements.as_mut_ptr();

    let mut out = stale_value();
    let rc = unsafe {
        __ferric_ffi_impl_ferric_value_multifield_copy(elements_ptr.cast_const(), L, &raw mut out)
    };
    let mut accepted = true;
    let mut i = 0;
    while i < L {
        accepted &= spec_flat_element_ok(&sources[i]);
        i += 1;
    }
    if !accepted {
        assert_eq!(rc, FerricError::InvalidArgument);
        assert_eq!(fields(&out), VOID);
        assert_eq!(global_errors(), 1);
        return (false, sources);
    }
    assert_eq!(rc, FerricError::Ok);
    assert_eq!(global_errors(), 0);
    let produced = fields(&out);
    assert_eq!(
        produced,
        Fields {
            tag: 5,
            mf_ptr: produced.mf_ptr,
            mf_len: L,
            ..VOID
        }
    );
    assert_eq!(produced.mf_ptr == 0, L == 0);
    // The caller reuses all of its storage: the copy is independent.
    let mut i = 0;
    while i < L {
        texts[i] = kani::any();
        unsafe { ptr::write(elements_ptr.add(i), stale_value()) };
        i += 1;
    }
    let mut i = 0;
    while i < L {
        let text = &original_texts[i];
        let length = spec_first_nul(text).expect("NUL-terminated");
        unsafe { assert_flat_copy(&*out.multifield_ptr.add(i), &sources[i], &text[..length]) };
        i += 1;
    }
    assert_eq!(
        unsafe { __ferric_ffi_impl_ferric_value_free(&raw mut out) },
        FerricError::Ok
    );
    assert_eq!(global_errors(), 0);
    (true, sources)
}

#[kani::proof]
#[kani::unwind(5)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn multifield_copy_flat_len1() {
    let (accepted, s) = check_flat_multifield_copy::<1>();
    kani::cover!(accepted && s[0].tag == 1);
    kani::cover!(accepted && s[0].tag == 2);
    kani::cover!(accepted && spec_is_text(s[0].tag));
    kani::cover!(accepted && s[0].tag == 5);
    kani::cover!(accepted && s[0].tag == 6);
    kani::cover!(!accepted && s[0].tag > 7);
    kani::cover!(!accepted && spec_is_text(s[0].tag));
    kani::cover!(!accepted && s[0].tag == 5);
}

#[kani::proof]
#[kani::unwind(5)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn multifield_copy_flat_len2() {
    let (accepted, s) = check_flat_multifield_copy::<2>();
    kani::cover!(accepted && spec_is_text(s[0].tag) && spec_is_text(s[1].tag));
    // Failure after a successful string copy: the partial copy is released.
    kani::cover!(!accepted && spec_is_text(s[0].tag) && s[0].string != 0 && s[1].tag > 7);
}
