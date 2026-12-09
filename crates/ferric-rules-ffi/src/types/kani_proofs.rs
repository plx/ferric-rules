//! Kani proof harnesses for `types` (C ABI value layer). Draft.

use super::*;

// ---------------------------------------------------------------------------
// Stubs (see the module documentation)
// ---------------------------------------------------------------------------

/// Initial value of `GLOBAL_ERRORS`. Kani 0.68 let a write to a mutable
/// static change a constant elsewhere in the program whose initial bytes
/// were identical: with a counter starting at 0, `Vec::new()` read the
/// counter's current value as its capacity (seen as spurious invalid
/// deallocations of empty vectors). The counter therefore starts at a
/// distinctive value.
const GLOBAL_ERRORS_BASE: usize = 0x5A17_C0DE_0BAD_F00D;

/// `GLOBAL_ERRORS_BASE` plus the number of diagnostics published to the
/// global error channel during the current harness (each harness is a
/// separate program, so the count starts at 0).
static mut GLOBAL_ERRORS: usize = GLOBAL_ERRORS_BASE;

fn global_errors() -> usize {
    unsafe { GLOBAL_ERRORS - GLOBAL_ERRORS_BASE }
}

/// Stub for `crate::error::set_global_error`: counts the publication and
/// releases the message.
#[allow(dead_code, clippy::needless_pass_by_value)]
fn stub_set_global_error(message: String) {
    drop(message);
    unsafe { GLOBAL_ERRORS += 1 };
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

/// The caller overwrites `len` values of its storage after a call (to show
/// that results do not alias it).
unsafe fn scribble_values(values: *mut FerricValue, len: usize) {
    let mut i = 0;
    while i < len {
        ptr::write(values.add(i), stale_value());
        i += 1;
    }
}

/// The caller overwrites `len` bytes of its storage after a call.
unsafe fn scribble_bytes(bytes: *mut u8, len: usize) {
    let mut i = 0;
    while i < len {
        *bytes.add(i) = kani::any();
        i += 1;
    }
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
        // A null array is covered by `free_null_multifield_array_owns_nothing`
        // (here it would make Kani explore reads through null).
        value.multifield_ptr =
            owned_array(vec![__ferric_ffi_impl_ferric_value_integer(kani::any())]);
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
    kani::cover!(tag == 5);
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

/// The tag of a node of the free harnesses' owned trees: `node` carries an
/// unknown tag (any value above 7) iff it is the `corrupted` one.
fn tag_unless_corrupted(node: u8, corrupted: u8, tag: FerricValueType) -> u32 {
    if node == corrupted {
        kani::any_where(|bad: &u32| *bad > 7)
    } else {
        tag.as_raw()
    }
}

/// `ferric_value_free` on the owned tree `root = [a: String, m: [b: Symbol,
/// c: Integer]]` (allocated as Ferric allocates), with no node or exactly
/// the node `CORRUPTED` carrying an unknown tag (1 = root, 2 = a, 3 = m,
/// 4 = b, 5 = c, 0 = none). Free reports the unknown tag and releases
/// everything except that node's own payload: the harness then releases
/// exactly that payload itself (a double free if production had freed any
/// of it), and the memory-leak check shows that nothing else remains.
fn check_free_owned_tree<const CORRUPTED: u8>() {
    let a = owned_c_string(kani::any());
    let b = owned_c_string(kani::any());
    let inner = owned_array(vec![
        FerricValue {
            value_type: tag_unless_corrupted(4, CORRUPTED, FerricValueType::Symbol),
            string_ptr: b,
            ..FerricValue::void()
        },
        FerricValue {
            value_type: tag_unless_corrupted(5, CORRUPTED, FerricValueType::Integer),
            integer: kani::any(),
            ..FerricValue::void()
        },
    ]);
    let outer = owned_array(vec![
        FerricValue {
            value_type: tag_unless_corrupted(2, CORRUPTED, FerricValueType::String),
            string_ptr: a,
            ..FerricValue::void()
        },
        FerricValue {
            value_type: tag_unless_corrupted(3, CORRUPTED, FerricValueType::Multifield),
            multifield_ptr: inner,
            multifield_len: 2,
            ..FerricValue::void()
        },
    ]);
    let mut root = FerricValue {
        value_type: tag_unless_corrupted(1, CORRUPTED, FerricValueType::Multifield),
        multifield_ptr: outer,
        multifield_len: 2,
        ..FerricValue::void()
    };
    let before = fields(&root);
    let rc = unsafe { __ferric_ffi_impl_ferric_value_free(&raw mut root) };
    let corrupted = CORRUPTED != 0;
    assert_eq!(
        rc,
        if corrupted {
            FerricError::InvalidArgument
        } else {
            FerricError::Ok
        }
    );
    assert_eq!(global_errors(), usize::from(corrupted));
    assert_eq!(fields(&root), before);
    unsafe {
        match CORRUPTED {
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
    // The end is reachable under the unknown-tag assumption.
    kani::cover!(true);
}

macro_rules! free_owned_tree_harnesses {
    ($($name:ident => $corrupted:literal),* $(,)?) => {$(
        #[kani::proof]
        #[kani::unwind(4)]
        #[kani::stub(crate::error::set_global_error, stub_set_global_error)]
        #[kani::stub(std::fmt::format, stub_format)]
        fn $name() {
            check_free_owned_tree::<$corrupted>();
        }
    )*};
}

free_owned_tree_harnesses!(
    free_owned_tree_all_known => 0,
    free_owned_tree_unknown_root => 1,
    free_owned_tree_unknown_string => 2,
    free_owned_tree_unknown_nested_multifield => 3,
    free_owned_tree_unknown_nested_symbol => 4,
    free_owned_tree_unknown_nested_integer => 5,
);

/// `ferric_value_array_free` on null (any length) and on length 0 (any
/// pointer): no-ops. On the owned array `[a: String, m: [c: Integer]]` with
/// no element or exactly the element `CORRUPTED` carrying an unknown tag
/// (1 = a, 2 = m, 3 = c, 0 = none): every known element and the array
/// itself are released, the unknown-tagged node's payload is not (released
/// here instead; see `check_free_owned_tree`).
fn check_array_free<const CORRUPTED: u8>() {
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
    let inner = owned_array(vec![FerricValue {
        value_type: tag_unless_corrupted(3, CORRUPTED, FerricValueType::Integer),
        integer: kani::any(),
        ..FerricValue::void()
    }]);
    let array = owned_array(vec![
        FerricValue {
            value_type: tag_unless_corrupted(1, CORRUPTED, FerricValueType::String),
            string_ptr: a,
            ..FerricValue::void()
        },
        FerricValue {
            value_type: tag_unless_corrupted(2, CORRUPTED, FerricValueType::Multifield),
            multifield_ptr: inner,
            multifield_len: 1,
            ..FerricValue::void()
        },
    ]);
    let rc = unsafe { __ferric_ffi_impl_ferric_value_array_free(array, 2) };
    let corrupted = CORRUPTED != 0;
    assert_eq!(
        rc,
        if corrupted {
            FerricError::InvalidArgument
        } else {
            FerricError::Ok
        }
    );
    assert_eq!(global_errors(), usize::from(corrupted));
    unsafe {
        match CORRUPTED {
            1 => release_c_string(a),
            2 => release_array(inner, 1),
            _ => {}
        }
    }
    // The end is reachable under the unknown-tag assumption.
    kani::cover!(true);
}

macro_rules! array_free_harnesses {
    ($($name:ident => $corrupted:literal),* $(,)?) => {$(
        #[kani::proof]
        #[kani::unwind(4)]
        #[kani::stub(crate::error::set_global_error, stub_set_global_error)]
        #[kani::stub(std::fmt::format, stub_format)]
        fn $name() {
            check_array_free::<$corrupted>();
        }
    )*};
}

array_free_harnesses!(
    array_free_all_known => 0,
    array_free_unknown_string => 1,
    array_free_unknown_multifield => 2,
    array_free_unknown_nested_integer => 3,
);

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

/// The shape of one borrowed flat element: its tag and which of its active
/// pointers are null. Payloads (integer, float bits, text bytes, external
/// type id and pointer) stay symbolic.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flat {
    Void,
    Integer,
    Float,
    /// Symbol (3), String (4) or InstanceName (7); `true` = null pointer.
    Text(u32, bool),
    /// Multifield with a null array; `true` = any non-zero length.
    NullArray(bool),
    External,
    /// A representative unknown tag (`FerricValueType::from_raw` rejects
    /// every tag above 7: `value_type_discriminants_are_validated_exactly`).
    Unknown(u32),
}

/// A borrowed element of the given shape. An active string pointer
/// addresses `text` (or is null); an inactive one addresses `poison`, a
/// NUL-terminated caller text that must not appear in the copy; the inactive
/// array length is arbitrary; the external pointer is garbage (copied, never
/// dereferenced).
fn flat_element(shape: Flat, text: *mut u8, poison: *mut u8) -> FerricValue {
    let mut value = FerricValue {
        value_type: 0,
        integer: kani::any(),
        float: kani::any(),
        string_ptr: poison.cast(),
        multifield_ptr: ptr::null_mut(),
        multifield_len: kani::any(),
        external_type_id: kani::any(),
        external_pointer: garbage::<c_void>(),
    };
    match shape {
        Flat::Void => {}
        Flat::Integer => value.value_type = 1,
        Flat::Float => value.value_type = 2,
        Flat::Text(tag, null) => {
            value.value_type = tag;
            value.string_ptr = if null { ptr::null_mut() } else { text.cast() };
        }
        Flat::NullArray(non_empty) => {
            value.value_type = 5;
            value.multifield_len = if non_empty {
                kani::any_where(|len: &usize| *len > 0)
            } else {
                0
            };
        }
        Flat::External => value.value_type = 6,
        Flat::Unknown(tag) => value.value_type = tag,
    }
    value
}

/// Documented acceptance of one flat element (types.rs:787-791): unknown
/// tags, null active string pointers and null non-empty arrays are rejected.
fn spec_flat_ok(shape: Flat) -> bool {
    match shape {
        Flat::Text(_, null) => !null,
        Flat::NullArray(non_empty) => !non_empty,
        Flat::Unknown(_) => false,
        _ => true,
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

/// Release the copy of an accepted flat element by its documented
/// ownership: a text value owns its string, nothing else owns anything.
/// Together with the leak check this shows that the copy owns exactly these
/// allocations (an extra one would leak; a missing or shared one would be a
/// double or invalid free). Production's `ferric_value_free` is checked on
/// owned trees by `free_owned_tree_*`: run on a copy, Kani's symbolic
/// execution of its recursion ran out of memory (see the module docs).
unsafe fn release_flat_copy(copy: &FerricValue, source: &Fields) {
    if spec_is_text(source.tag) {
        release_c_string(copy.string_ptr);
    }
}

/// Release the copy of an accepted array of flat elements: each element,
/// then the array itself (only a non-empty array is allocated).
unsafe fn release_array_copy(copy: &FerricValue, elements: &[Fields]) {
    let len = elements.len();
    let mut i = 0;
    while i < len {
        release_flat_copy(&*copy.multifield_ptr.add(i), &elements[i]);
        i += 1;
    }
    if len > 0 {
        release_array(copy.multifield_ptr, len);
    }
}

/// `ferric_value_multifield_copy` on `L` borrowed flat elements of the given
/// shapes (texts of 0..=2 arbitrary bytes) into stale `out_value` storage:
/// the result code and `out_value` match the specification; an accepted
/// copy is exact and independent of the caller's storage and is released by
/// `ferric_value_free`; a rejected one leaves nothing allocated.
fn check_flat_copy<const L: usize>(shapes: [Flat; L]) {
    let mut texts: [[u8; 3]; L] = kani::any();
    let mut i = 0;
    while i < L {
        texts[i][2] = 0;
        i += 1;
    }
    let original_texts = texts;
    let mut poison = *b"P\0";
    let poison_ptr = poison.as_mut_ptr();
    let text_ptrs: [*mut u8; L] = std::array::from_fn(|i| texts[i].as_mut_ptr());
    let mut elements: [FerricValue; L] =
        std::array::from_fn(|i| flat_element(shapes[i], text_ptrs[i], poison_ptr));
    let sources: [Fields; L] = std::array::from_fn(|i| fields(&elements[i]));
    let elements_ptr = elements.as_mut_ptr();

    let mut out = stale_value();
    let rc = unsafe {
        __ferric_ffi_impl_ferric_value_multifield_copy(elements_ptr.cast_const(), L, &raw mut out)
    };
    let mut accepted = true;
    let mut i = 0;
    while i < L {
        accepted &= spec_flat_ok(shapes[i]);
        i += 1;
    }
    if !accepted {
        assert_eq!(rc, FerricError::InvalidArgument);
        assert_eq!(fields(&out), VOID);
        assert_eq!(global_errors(), 1);
        kani::cover!(true);
        return;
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
        unsafe { scribble_bytes(text_ptrs[i], 3) };
        i += 1;
    }
    unsafe {
        scribble_bytes(poison_ptr, 2);
        scribble_values(elements_ptr, L);
    }
    let mut i = 0;
    while i < L {
        let text = &original_texts[i];
        let length = spec_first_nul(text).expect("NUL-terminated");
        unsafe { assert_flat_copy(&*out.multifield_ptr.add(i), &sources[i], &text[..length]) };
        i += 1;
    }
    unsafe { release_array_copy(&out, &sources) };
    kani::cover!(true);
}

macro_rules! flat_copy_harnesses {
    ($($name:ident => [$($shape:expr),*]),* $(,)?) => {$(
        #[kani::proof]
        #[kani::unwind(4)]
        #[kani::stub(crate::error::set_global_error, stub_set_global_error)]
        #[kani::stub(std::fmt::format, stub_format)]
        fn $name() {
            check_flat_copy([$($shape),*]);
        }
    )*};
}

flat_copy_harnesses!(
    multifield_copy_flat_void => [Flat::Void],
    multifield_copy_flat_integer => [Flat::Integer],
    multifield_copy_flat_float => [Flat::Float],
    multifield_copy_flat_symbol => [Flat::Text(3, false)],
    multifield_copy_flat_string => [Flat::Text(4, false)],
    multifield_copy_flat_instance_name => [Flat::Text(7, false)],
    multifield_copy_flat_null_symbol => [Flat::Text(3, true)],
    multifield_copy_flat_null_string => [Flat::Text(4, true)],
    multifield_copy_flat_null_instance_name => [Flat::Text(7, true)],
    multifield_copy_flat_empty_array => [Flat::NullArray(false)],
    multifield_copy_flat_null_non_empty_array => [Flat::NullArray(true)],
    multifield_copy_flat_external => [Flat::External],
    multifield_copy_flat_unknown_8 => [Flat::Unknown(8)],
    multifield_copy_flat_unknown_max => [Flat::Unknown(u32::MAX)],
    multifield_copy_flat_empty => [],
    multifield_copy_flat_integer_string => [Flat::Integer, Flat::Text(4, false)],
    multifield_copy_flat_external_symbol => [Flat::External, Flat::Text(3, false)],
    // Failures after a successful string copy: the partial copy is released.
    multifield_copy_flat_string_then_unknown => [Flat::Text(4, false), Flat::Unknown(8)],
    multifield_copy_flat_string_then_null_string => [Flat::Text(4, false), Flat::Text(4, true)],
);

/// `ferric_value_multifield_copy` with a null `out_value` (null or valid
/// elements, any length), and with null `elements`: length 0 builds the
/// documented empty multifield, any other length is a null-pointer error.
#[kani::proof]
#[kani::unwind(3)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn multifield_copy_null_arguments() {
    let element = __ferric_ffi_impl_ferric_value_integer(kani::any());
    let elements: *const FerricValue = if kani::any() {
        ptr::null()
    } else {
        &raw const element
    };
    let rc = unsafe {
        __ferric_ffi_impl_ferric_value_multifield_copy(elements, kani::any(), ptr::null_mut())
    };
    assert_eq!(rc, FerricError::NullPointer);
    assert_eq!(global_errors(), 1);

    let mut out = stale_value();
    let len: usize = kani::any_where(|len: &usize| *len > 0);
    let rc =
        unsafe { __ferric_ffi_impl_ferric_value_multifield_copy(ptr::null(), len, &raw mut out) };
    assert_eq!(rc, FerricError::NullPointer);
    assert_eq!(fields(&out), VOID);
    assert_eq!(global_errors(), 2);

    let mut out = stale_value();
    let rc =
        unsafe { __ferric_ffi_impl_ferric_value_multifield_copy(ptr::null(), 0, &raw mut out) };
    assert_eq!(rc, FerricError::Ok);
    assert_eq!(fields(&out), Fields { tag: 5, ..VOID });
    assert_eq!(global_errors(), 2);
    assert_eq!(
        unsafe { __ferric_ffi_impl_ferric_value_free(&raw mut out) },
        FerricError::Ok
    );
    kani::cover!(true);
}

// ---------------------------------------------------------------------------
// Multifield deep copy: nested arrays, sharing and cycles
// ---------------------------------------------------------------------------

/// Where a nested multifield pointer points, in a caller tree made of three
/// distinct arrays: the top-level `root` (2 elements), `child` (2 elements)
/// and `leaf` (1 element).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Null,
    Root0,
    Root1,
    Child0,
    Child1,
    Leaf,
    /// One byte past the start of `child`: not aligned for `FerricValue`.
    /// Outside the documented contract (an active array pointer must address
    /// initialized values); production rejects it before reading.
    Misaligned,
}

/// The caller arrays, by address.
#[derive(Clone, Copy)]
struct Arrays {
    root: *mut FerricValue,
    child: *mut FerricValue,
    leaf: *mut FerricValue,
}

impl Target {
    fn pointer(self, arrays: Arrays) -> *mut FerricValue {
        unsafe {
            match self {
                Self::Null => ptr::null_mut(),
                Self::Root0 => arrays.root,
                Self::Root1 => arrays.root.add(1),
                Self::Child0 => arrays.child,
                Self::Child1 => arrays.child.add(1),
                Self::Leaf => arrays.leaf,
                Self::Misaligned => arrays.child.cast::<u8>().add(1).cast(),
            }
        }
    }
}

/// Documented acceptance of a nested array reference (types.rs:787-791):
/// an empty array is accepted whatever its pointer; a non-empty one must be
/// non-null (and, beyond the contract, aligned) and must not overlap the
/// storage of any array on its path from the root ("cyclic or
/// ancestor-overlapping array storage"). `root`, `child` and `leaf` are
/// distinct objects, so overlap is decided by which array is targeted.
fn spec_array_ref_ok(target: Target, len: usize, inside_child: bool) -> bool {
    if len == 0 {
        return true;
    }
    match target {
        Target::Null | Target::Misaligned | Target::Root0 | Target::Root1 => false,
        Target::Child0 | Target::Child1 => !inside_child,
        Target::Leaf => true,
    }
}

/// Assert that `copy` is a Ferric-owned copy of a nested array reference
/// whose target holds flat values described by `elements` (with their
/// texts): an empty multifield for length 0, otherwise a fresh array (not
/// the caller's) of exact flat copies.
unsafe fn assert_array_copy(
    copy: &FerricValue,
    source: &Fields,
    elements: &[Fields],
    texts: &[&[u8]],
) {
    let copied = fields(copy);
    assert_eq!(
        copied,
        Fields {
            tag: 5,
            mf_ptr: copied.mf_ptr,
            mf_len: source.mf_len,
            ..VOID
        }
    );
    assert_eq!(copied.mf_ptr == 0, source.mf_len == 0);
    if source.mf_len > 0 {
        assert_ne!(copied.mf_ptr, source.mf_ptr);
    }
    let mut i = 0;
    while i < source.mf_len {
        assert_flat_copy(&*copy.multifield_ptr.add(i), &elements[i], texts[i]);
        i += 1;
    }
}

/// First level: `root = [x, y]` where `x` is an integer (`None`) or a
/// multifield `(target, length)`, and `y` is an integer or (`y_shares_child`)
/// a multifield over all of `child`; `child = [Integer, String]`,
/// `leaf = [Integer]`, payloads and text symbolic. Checks the documented
/// acceptance (non-empty arrays through `root` are cycles; null and
/// misaligned non-empty arrays are rejected; sharing `child` is accepted)
/// and the exact deep copy, independent of the caller's storage and with
/// shared sources copied twice; the copy is released by `ferric_value_free`.
fn check_nested_first_level(x: Option<(Target, usize)>, y_shares_child: bool) {
    let mut text: [u8; 3] = kani::any();
    text[2] = 0;
    let text_len = spec_first_nul(&text).expect("NUL-terminated");
    let original_text = text;
    let text_ptr = text.as_mut_ptr();
    let mut child = [
        __ferric_ffi_impl_ferric_value_integer(kani::any()),
        text_value(FerricValueType::String, text_ptr.cast()),
    ];
    let mut leaf = [__ferric_ffi_impl_ferric_value_integer(kani::any())];
    let mut root = [FerricValue::void(), FerricValue::void()];
    let arrays = Arrays {
        root: root.as_mut_ptr(),
        child: child.as_mut_ptr(),
        leaf: leaf.as_mut_ptr(),
    };
    unsafe {
        ptr::write(
            arrays.root,
            match x {
                Some((target, len)) => multifield_value(target.pointer(arrays), len),
                None => __ferric_ffi_impl_ferric_value_integer(kani::any()),
            },
        );
        ptr::write(
            arrays.root.add(1),
            if y_shares_child {
                multifield_value(arrays.child, 2)
            } else {
                __ferric_ffi_impl_ferric_value_integer(kani::any())
            },
        );
    }
    let x_fields = fields(&root[0]);
    let y_fields = fields(&root[1]);
    let child_fields = [fields(&child[0]), fields(&child[1])];
    let leaf_fields = [fields(&leaf[0])];

    let mut out = stale_value();
    let rc =
        unsafe { __ferric_ffi_impl_ferric_value_multifield_copy(arrays.root, 2, &raw mut out) };
    let accepted = match x {
        Some((target, len)) => spec_array_ref_ok(target, len, false),
        None => true,
    };
    if !accepted {
        assert_eq!(rc, FerricError::InvalidArgument);
        assert_eq!(fields(&out), VOID);
        assert_eq!(global_errors(), 1);
        return;
    }
    assert_eq!(rc, FerricError::Ok);
    assert_eq!(global_errors(), 0);
    let produced = fields(&out);
    assert_eq!(
        produced,
        Fields {
            tag: 5,
            mf_ptr: produced.mf_ptr,
            mf_len: 2,
            ..VOID
        }
    );
    // The caller reuses all of its storage.
    unsafe {
        scribble_values(arrays.root, 2);
        scribble_values(arrays.child, 2);
        scribble_values(arrays.leaf, 1);
        scribble_bytes(text_ptr, 3);
    }
    let child_texts: [&[u8]; 2] = [&[], &original_text[..text_len]];
    let leaf_texts: [&[u8]; 1] = [&[]];
    unsafe {
        let copies = out.multifield_ptr;
        assert_ne!(copies.addr(), arrays.root.addr());
        match x {
            Some((Target::Leaf, _)) => {
                assert_array_copy(&*copies, &x_fields, &leaf_fields, &leaf_texts);
            }
            Some((Target::Child1, _)) => {
                assert_array_copy(&*copies, &x_fields, &child_fields[1..], &child_texts[1..]);
            }
            Some(_) => assert_array_copy(&*copies, &x_fields, &child_fields, &child_texts),
            None => assert_flat_copy(&*copies, &x_fields, &[]),
        }
        if y_shares_child {
            assert_array_copy(&*copies.add(1), &y_fields, &child_fields, &child_texts);
        } else {
            assert_flat_copy(&*copies.add(1), &y_fields, &[]);
        }
        // The copy owns exactly: each non-empty nested array, the string
        // in each copy of `child`, and the top-level array.
        let x_len = x_fields.mf_len;
        match x {
            Some((Target::Leaf, _)) => release_array_copy(&*copies, &leaf_fields[..x_len]),
            Some((Target::Child1, _)) => {
                release_array_copy(&*copies, &child_fields[1..1 + x_len]);
            }
            Some(_) => release_array_copy(&*copies, &child_fields[..x_len]),
            None => {}
        }
        if y_shares_child {
            release_array_copy(&*copies.add(1), &child_fields);
        }
        release_array(copies, 2);
    }
}

macro_rules! nested_first_level_harnesses {
    ($($name:ident => ($x:expr, $y:expr)),* $(,)?) => {$(
        #[kani::proof]
        #[kani::unwind(4)]
        #[kani::stub(crate::error::set_global_error, stub_set_global_error)]
        #[kani::stub(std::fmt::format, stub_format)]
        fn $name() {
            check_nested_first_level($x, $y);
        }
    )*};
}

nested_first_level_harnesses!(
    multifield_copy_nested_child_shared_twice => (Some((Target::Child0, 2)), true),
    multifield_copy_nested_child_suffix => (Some((Target::Child1, 1)), false),
    multifield_copy_nested_leaf => (Some((Target::Leaf, 1)), true),
    multifield_copy_nested_empty_through_root => (Some((Target::Root0, 0)), true),
    multifield_copy_nested_empty_null => (Some((Target::Null, 0)), false),
    multifield_copy_nested_empty_misaligned => (Some((Target::Misaligned, 0)), false),
    multifield_copy_nested_cycle_root => (Some((Target::Root0, 2)), true),
    multifield_copy_nested_overlap_root => (Some((Target::Root1, 1)), false),
    multifield_copy_nested_null_non_empty => (Some((Target::Null, 3)), false),
    multifield_copy_nested_misaligned_non_empty => (Some((Target::Misaligned, 1)), true),
);

/// A second-level element shape: an integer, a string (`true` = null
/// pointer), or a multifield `(target, length)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Second {
    Integer,
    Text(bool),
    Array(Target, usize),
}

/// Second level: `root = [multifield over child, Integer]`,
/// `child = [c0, c1]` of the given shapes, `leaf = [Integer]`. A non-empty
/// array inside `child` is accepted only when it targets `leaf`: targeting
/// `root` (the grandparent) or `child` itself is a cycle. Checks the
/// documented acceptance and the exact two-level deep copy (two elements may
/// share `leaf`), released by `ferric_value_free`.
fn check_nested_second_level(shapes: [Second; 2]) {
    let mut texts: [[u8; 3]; 2] = kani::any();
    texts[0][2] = 0;
    texts[1][2] = 0;
    let original_texts = texts;
    let text_ptrs = [texts[0].as_mut_ptr(), texts[1].as_mut_ptr()];
    let mut child = [FerricValue::void(), FerricValue::void()];
    let mut leaf = [__ferric_ffi_impl_ferric_value_integer(kani::any())];
    let mut root = [FerricValue::void(), FerricValue::void()];
    let arrays = Arrays {
        root: root.as_mut_ptr(),
        child: child.as_mut_ptr(),
        leaf: leaf.as_mut_ptr(),
    };
    unsafe {
        ptr::write(arrays.root, multifield_value(arrays.child, 2));
        ptr::write(
            arrays.root.add(1),
            __ferric_ffi_impl_ferric_value_integer(kani::any()),
        );
        let mut i = 0;
        while i < 2 {
            let element = match shapes[i] {
                Second::Integer => __ferric_ffi_impl_ferric_value_integer(kani::any()),
                Second::Text(null) => text_value(
                    FerricValueType::String,
                    if null {
                        ptr::null_mut()
                    } else {
                        text_ptrs[i].cast()
                    },
                ),
                Second::Array(target, len) => multifield_value(target.pointer(arrays), len),
            };
            ptr::write(arrays.child.add(i), element);
            i += 1;
        }
    }
    let root_fields = [fields(&root[0]), fields(&root[1])];
    let child_fields = [fields(&child[0]), fields(&child[1])];
    let leaf_fields = [fields(&leaf[0])];
    let element_ok = |shape: Second| match shape {
        Second::Integer => true,
        Second::Text(null) => !null,
        Second::Array(target, len) => spec_array_ref_ok(target, len, true),
    };
    let accepted = element_ok(shapes[0]) && element_ok(shapes[1]);

    let mut out = stale_value();
    let rc =
        unsafe { __ferric_ffi_impl_ferric_value_multifield_copy(arrays.root, 2, &raw mut out) };
    if !accepted {
        assert_eq!(rc, FerricError::InvalidArgument);
        assert_eq!(fields(&out), VOID);
        assert_eq!(global_errors(), 1);
        return;
    }
    assert_eq!(rc, FerricError::Ok);
    assert_eq!(global_errors(), 0);
    // The caller reuses all of its storage.
    unsafe {
        scribble_values(arrays.root, 2);
        scribble_values(arrays.child, 2);
        scribble_values(arrays.leaf, 1);
        scribble_bytes(text_ptrs[0], 3);
        scribble_bytes(text_ptrs[1], 3);
    }
    let lengths = [
        spec_first_nul(&original_texts[0]).expect("NUL-terminated"),
        spec_first_nul(&original_texts[1]).expect("NUL-terminated"),
    ];
    let leaf_texts: [&[u8]; 1] = [&[]];
    let child_texts: [&[u8]; 2] = [
        &original_texts[0][..lengths[0]],
        &original_texts[1][..lengths[1]],
    ];
    unsafe {
        let produced = fields(&out);
        assert_eq!(
            produced,
            Fields {
                tag: 5,
                mf_ptr: produced.mf_ptr,
                mf_len: 2,
                ..VOID
            }
        );
        let top = out.multifield_ptr;
        assert_flat_copy(&*top.add(1), &root_fields[1], &[]);
        let child_copy = &*top;
        assert_eq!(
            fields(child_copy),
            Fields {
                tag: 5,
                mf_ptr: child_copy.multifield_ptr.addr(),
                mf_len: 2,
                ..VOID
            }
        );
        assert_ne!(child_copy.multifield_ptr.addr(), arrays.child.addr());
        let copies = child_copy.multifield_ptr;
        let mut i = 0;
        while i < 2 {
            match shapes[i] {
                Second::Array(..) => {
                    assert_array_copy(&*copies.add(i), &child_fields[i], &leaf_fields, &leaf_texts)
                }
                _ => assert_flat_copy(&*copies.add(i), &child_fields[i], child_texts[i]),
            }
            i += 1;
        }
        // The copy owns exactly: the arrays copied from `leaf`, the copied
        // strings, the copy of `child` and the top-level array.
        let mut i = 0;
        while i < 2 {
            match shapes[i] {
                Second::Array(_, len) => release_array_copy(&*copies.add(i), &leaf_fields[..len]),
                _ => release_flat_copy(&*copies.add(i), &child_fields[i]),
            }
            i += 1;
        }
        release_array(copies, 2);
        release_array(top, 2);
    }
}

macro_rules! nested_second_level_harnesses {
    ($($name:ident => [$a:expr, $b:expr]),* $(,)?) => {$(
        #[kani::proof]
        #[kani::unwind(4)]
        #[kani::stub(crate::error::set_global_error, stub_set_global_error)]
        #[kani::stub(std::fmt::format, stub_format)]
        fn $name() {
            check_nested_second_level([$a, $b]);
        }
    )*};
}

nested_second_level_harnesses!(
    multifield_copy_second_level_shared_leaf =>
        [Second::Array(Target::Leaf, 1), Second::Array(Target::Leaf, 1)],
    multifield_copy_second_level_string_and_leaf =>
        [Second::Text(false), Second::Array(Target::Leaf, 1)],
    multifield_copy_second_level_empty_cycles =>
        [Second::Array(Target::Root0, 0), Second::Array(Target::Child0, 0)],
    multifield_copy_second_level_cycle_grandparent =>
        [Second::Array(Target::Root0, 2), Second::Integer],
    multifield_copy_second_level_cycle_self =>
        [Second::Integer, Second::Array(Target::Child0, 1)],
    multifield_copy_second_level_overlap_parent =>
        [Second::Text(false), Second::Array(Target::Child1, 1)],
    multifield_copy_second_level_null_string =>
        [Second::Text(true), Second::Array(Target::Leaf, 1)],
);

// ---------------------------------------------------------------------------
// Multifield deep copy: the documented nesting limit
// ---------------------------------------------------------------------------

/// Capacity of the caller buffer holding a nesting chain.
const CHAIN: usize = 130;

/// Copy a chain of `levels` nested one-element multifields ending in an
/// integer (the input shape of docs/compatibility.md's "no deeper than 128
/// nested multifield levels"): `chain[0]` is the integer and `chain[i]` is a
/// multifield whose one-element array is `chain[i - 1]`; the top-level array
/// is `chain[levels]`. Returns the result code and the produced value.
fn copy_nesting_chain(levels: usize, payload: i64) -> (FerricError, FerricValue) {
    assert!(levels < CHAIN);
    let mut chain: [FerricValue; CHAIN] = std::array::from_fn(|_| FerricValue::void());
    let base = chain.as_mut_ptr();
    chain[0] = __ferric_ffi_impl_ferric_value_integer(payload);
    let mut i = 1;
    while i <= levels {
        chain[i] = multifield_value(unsafe { base.add(i - 1) }, 1);
        i += 1;
    }
    let mut out = stale_value();
    let rc = unsafe {
        __ferric_ffi_impl_ferric_value_multifield_copy(base.add(levels), 1, &raw mut out)
    };
    (rc, out)
}

/// 128 nested levels are accepted and copied exactly (every level a fresh
/// one-element array; the integer at the bottom); the copy owns exactly
/// those arrays.
#[kani::proof]
#[kani::unwind(131)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn multifield_copy_accepts_128_nested_levels() {
    let payload: i64 = kani::any();
    let (rc, out) = copy_nesting_chain(128, payload);
    assert_eq!(rc, FerricError::Ok);
    assert_eq!(global_errors(), 0);
    // `out` holds the top-level array (one element, the outermost of the
    // 128 nested multifields): 129 one-element arrays in all.
    let mut arrays = [ptr::null_mut::<FerricValue>(); CHAIN];
    let mut level = &out;
    let mut count = 0;
    while level.value_type == 5 {
        assert_eq!(level.multifield_len, 1);
        assert!(!level.multifield_ptr.is_null());
        arrays[count] = level.multifield_ptr;
        level = unsafe { &*level.multifield_ptr };
        count += 1;
    }
    assert_eq!(count, 129);
    assert_eq!(
        fields(level),
        Fields {
            tag: 1,
            integer: payload,
            ..VOID
        }
    );
    // The copy owns exactly these 129 arrays (see `release_flat_copy`).
    let mut i = 0;
    while i < count {
        unsafe { release_array(arrays[i], 1) };
        i += 1;
    }
}

/// 129 nested levels are rejected with `FERRIC_ERROR_INVALID_ARGUMENT`,
/// `out_value` stays Void and every partial copy is released.
#[kani::proof]
#[kani::unwind(131)]
#[kani::stub(crate::error::set_global_error, stub_set_global_error)]
#[kani::stub(std::fmt::format, stub_format)]
fn multifield_copy_rejects_129_nested_levels() {
    let (rc, out) = copy_nesting_chain(129, kani::any());
    assert_eq!(rc, FerricError::InvalidArgument);
    assert_eq!(fields(&out), VOID);
    assert_eq!(global_errors(), 1);
}

/// `ferric_value_integer` / `ferric_value_float` / `ferric_value_void`
/// produce exactly the documented active field (floats bit-exact, including
/// every NaN) with every other field zero/null.
#[kani::proof]
fn scalar_constructors_are_exact() {
    let integer: i64 = kani::any();
    let float: f64 = kani::any();
    assert_eq!(
        fields(&__ferric_ffi_impl_ferric_value_integer(integer)),
        Fields {
            tag: 1,
            integer,
            ..VOID
        }
    );
    assert_eq!(
        fields(&__ferric_ffi_impl_ferric_value_float(float)),
        Fields {
            tag: 2,
            float_bits: float.to_bits(),
            ..VOID
        }
    );
    assert_eq!(fields(&__ferric_ffi_impl_ferric_value_void()), VOID);
    assert_eq!(fields(&FerricValue::void()), VOID);
}

/// `FerricHaltReason` values match ferric.h `FERRIC_HALT_REASON_*` and the
/// runtime reasons map one to one.
#[kani::proof]
fn halt_reason_mapping_matches_header() {
    let mapped = [
        (HaltReason::AgendaEmpty, 0_u32),
        (HaltReason::LimitReached, 1),
        (HaltReason::HaltRequested, 2),
        (HaltReason::ActionError, 3),
    ];
    for (reason, number) in mapped {
        assert_eq!(FerricHaltReason::from(reason) as u32, number);
    }
}
