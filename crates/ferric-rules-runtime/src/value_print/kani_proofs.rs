//! Kani proof harnesses for `value_print`: CLIPS value spelling for
//! `printout` (`append_printout_value`), the shell (`append_display_value`),
//! `implode$` (`append_implode_field`) and `save-facts`
//! (`append_save_value`).
//!
//! Expected spellings are written from the doc comments of the four
//! functions and docs/compatibility.md (`printout`, `implode$`, FLOAT
//! output), and from C's `%lld` for integers.
//!
//! What is proved, on the production code [bounds]:
//!
//! - `integer_spelling_by_context`: every `i64` prints, in all four
//!   contexts, as `-` (when negative) and the canonical decimal digits of
//!   its magnitude (no leading zeros; the digits read back as |n|), appended
//!   after the text already in the output.
//! - `float_spelling_by_context`: `0.0`, `-0.0`, `inf.0`, `-inf.0`, and
//!   `nan.0` for both NaN signs, in all four contexts.
//! - `symbol_spelling_by_context`: only `printout` at the top level expands
//!   `crlf`, `tab`, `vtab`, `ff` (to LF, TAB, VT, FF); inside a multifield
//!   and in the other three contexts they stay literal, as does any other
//!   symbol; instance names print bracketed in every context; a symbol or
//!   instance name whose id does not resolve in the given table prints
//!   nothing [the five interned names `crlf tab vtab ff x`].
//! - `multifield_void_and_address_spelling`: `printout` and display wrap a
//!   multifield in parentheses, nested ones too; `implode$` and `save-facts`
//!   join the fields with single spaces and flatten nested multifields;
//!   VOID prints nothing (so it leaves two adjacent spaces); a fact address
//!   prints `<Fact-N>` and the dummy address `<Dummy Fact>`, both quoted
//!   for `save-facts`; an external address prints `<ExternalAddress>`, and
//!   nothing for `save-facts` [one concrete multifield holding INTEGER,
//!   VOID, both kinds of fact address (index `u64::MAX`), an external
//!   address and a nested multifield].
//! - `implode_round_trip_concrete`: what `explode$` (the field scanner)
//!   reads back from the `implode$` spelling. INTEGERs (`i64::MIN`, -1, 0,
//!   `i64::MAX`), a plain symbol and a non-empty instance name come back
//!   unchanged. These spellings, which follow CLIPS, do not round-trip:
//!   `inf.0`, `-inf.0`, `nan.0` read back as SYMBOLs; the empty instance
//!   name `[]` as a SYMBOL; a symbol spelled like a number (`42`) as an
//!   INTEGER; a symbol holding a space as its first word; the empty symbol
//!   and VOID as end of input; `<Dummy Fact>` as the SYMBOL `<Dummy`.
//!
//! Gaps:
//!
//! - STRING values are not checked here at all. `Value` stores its
//!   discriminant in the niche of `FerricString`'s own tag (a `Value` is 24
//!   bytes, like a `FerricString`), next to the string's heap pointer, and
//!   Kani does not resolve that discriminant for a STRING value even when
//!   the value is concrete: `append_implode_field` of the concrete
//!   `"a\"c"` explored every arm of `append_value`, including the float
//!   formatter on reinterpreted bytes, and was abandoned after 10 minutes
//!   at 6.3 GB (VOID and INTEGER values take 1-3 s). So the quoting and
//!   escaping rules, and the STRING fields of multifields, are unverified;
//!   field_scanner's `implode_string_round_trip` checks the scanner side of
//!   the STRING round trip against the documented spelling instead.
//! - Finite non-zero FLOATs (core's float formatting is intractable under
//!   Kani, see formatting's proofs), so no float round trip either.
//! - Symbol and instance-name spellings only for the interned concrete
//!   names (interning symbolic names goes through `FxHashMap` probing,
//!   which the core proofs found intractable); multifield structure only
//!   for the one concrete value.

use super::*;
use crate::field_scanner::{FieldScanner, FieldToken};
use ferric_rules_core::value::{ExternalAddress, ExternalTypeId, FactAddress, Multifield};
use ferric_rules_core::{FactId, InstanceName, StringEncoding, Timestamp};

/// Capacity of the reference buffers.
const BUF: usize = 8;

/// A printer's signature.
type Printer = fn(&Value, &SymbolTable, &mut String);

/// Every printer, in the order printout, display, implode, save.
const PRINTERS: [Printer; 4] = [
    append_printout_value,
    append_display_value,
    append_implode_field,
    append_save_value,
];

/// A spelling held in a fixed buffer.
struct Expected {
    bytes: [u8; BUF],
    len: usize,
}

impl Expected {
    fn new() -> Self {
        Self {
            bytes: [0; BUF],
            len: 0,
        }
    }

    fn push(&mut self, byte: u8) {
        self.bytes[self.len] = byte;
        self.len += 1;
    }

    fn push_all(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            self.push(bytes[i]);
            i += 1;
        }
    }

    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// Byte equality for slices of at most `MAX` bytes, with a fixed trip
/// count.
fn bytes_eq<const MAX: usize>(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() || a.len() > MAX {
        return false;
    }
    let mut i = 0;
    while i < MAX {
        if i < a.len() && a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The output of `print` for `value`, appended after `"p"`, without the
/// prefix (which must be kept).
fn printed(print: Printer, value: &Value, symbols: &SymbolTable) -> String {
    let mut out = String::from("p");
    print(value, symbols, &mut out);
    assert_eq!(out.as_bytes()[0], b'p');
    out.split_off(1)
}

/// INTEGER spellings: in every context, every `i64` prints as C's `%lld`:
/// an optional `-`, then the canonical decimal digits of its magnitude.
#[kani::proof]
#[kani::unwind(22)]
#[kani::solver(kissat)]
fn integer_spelling_by_context() {
    let number: i64 = kani::any();
    let value = Value::Integer(number);
    let symbols = SymbolTable::new();
    let reference = printed(append_implode_field, &value, &symbols);
    let out = reference.as_bytes();
    let negative = number < 0;
    assert_eq!(out[0] == b'-', negative);
    let digits = &out[usize::from(negative)..];
    assert!(!digits.is_empty() && digits.len() <= 19);
    assert!(digits[0] != b'0' || digits.len() == 1);
    let mut magnitude: u128 = 0;
    let mut i = 0;
    while i < 20 {
        if i < digits.len() {
            assert!(digits[i].is_ascii_digit());
            magnitude = magnitude * 10 + u128::from(digits[i] - b'0');
        }
        i += 1;
    }
    assert_eq!(magnitude, i128::from(number).unsigned_abs());
    // The other contexts spell it identically.
    let mut k = 0;
    while k < 4 {
        if k != 2 {
            let other = printed(PRINTERS[k], &value, &symbols);
            assert!(bytes_eq::<20>(other.as_bytes(), out));
        }
        k += 1;
    }
    kani::cover!(number == i64::MIN);
    kani::cover!(number == 0);
    kani::cover!(number == i64::MAX);
}

/// FLOAT spellings that core's float formatting can be checked on (signed
/// zero and the non-finite values; see the module doc): CLIPS's `%.15g`
/// with `.0` added, the same in every context.
#[kani::proof]
#[kani::unwind(20)]
fn float_spelling_by_context() {
    // Value by value (iterating over an array of floats would make them
    // symbolic to Kani and pull in core's float formatting).
    fn check(number: f64, expected: &str) {
        let symbols = SymbolTable::new();
        let value = Value::Float(number);
        let mut k = 0;
        while k < 4 {
            let out = printed(PRINTERS[k], &value, &symbols);
            assert!(bytes_eq::<BUF>(out.as_bytes(), expected.as_bytes()));
            k += 1;
        }
    }
    check(0.0, "0.0");
    check(-0.0, "-0.0");
    check(f64::INFINITY, "inf.0");
    check(f64::NEG_INFINITY, "-inf.0");
    check(f64::NAN, "nan.0");
    check(-f64::NAN, "nan.0");
}

/// SYMBOL and INSTANCE-NAME spellings: only `printout` at the top level
/// expands the control symbols `crlf`, `tab`, `vtab` and `ff`; inside a
/// multifield, and in every other context, they keep their spelling; an
/// instance name prints in brackets everywhere; a symbol id that does not
/// resolve in the table prints nothing.
#[kani::proof]
#[kani::unwind(10)]
fn symbol_spelling_by_context() {
    let mut symbols = SymbolTable::new();
    let mut intern = |name: &str| symbols.intern_symbol(name, StringEncoding::Utf8).unwrap();
    let names = ["crlf", "tab", "vtab", "ff", "x"];
    let ids = [
        intern("crlf"),
        intern("tab"),
        intern("vtab"),
        intern("ff"),
        intern("x"),
    ];
    let expanded = ["\n", "\t", "\x0b", "\x0c", "x"];
    let empty = SymbolTable::new();
    for i in 0..names.len() {
        let value = Value::Symbol(ids[i]);
        let top = printed(append_printout_value, &value, &symbols);
        assert!(bytes_eq::<BUF>(top.as_bytes(), expanded[i].as_bytes()));
        let mut k = 1;
        while k < 4 {
            let out = printed(PRINTERS[k], &value, &symbols);
            assert!(bytes_eq::<BUF>(out.as_bytes(), names[i].as_bytes()));
            k += 1;
        }
        // Inside a multifield the field is not top level.
        let nested = Value::Multifield(Box::new([value.clone()].into_iter().collect()));
        let out = printed(append_printout_value, &nested, &symbols);
        let mut expected = Expected::new();
        expected.push(b'(');
        expected.push_all(names[i].as_bytes());
        expected.push(b')');
        assert!(bytes_eq::<BUF>(out.as_bytes(), expected.as_slice()));
        // An instance name with the same spelling is bracketed everywhere.
        let instance = Value::InstanceName(InstanceName::from_symbol(ids[i]));
        let mut bracketed = Expected::new();
        bracketed.push(b'[');
        bracketed.push_all(names[i].as_bytes());
        bracketed.push(b']');
        let mut k = 0;
        while k < 4 {
            let out = printed(PRINTERS[k], &instance, &symbols);
            assert!(bytes_eq::<BUF>(out.as_bytes(), bracketed.as_slice()));
            assert!(printed(PRINTERS[k], &value, &empty).is_empty());
            assert!(printed(PRINTERS[k], &instance, &empty).is_empty());
            k += 1;
        }
    }
}

/// Multifields, VOID and addresses: `printout` and display wrap a
/// multifield in parentheses and print its fields (nested multifields
/// included, parenthesized); `implode$` and `save-facts` join the fields
/// with spaces without parentheses, flattening nested multifields. VOID
/// prints nothing. A fact address prints as `<Fact-N>` (quoted for
/// `save-facts`), the dummy address as `<Dummy Fact>` (likewise); an
/// external address as `<ExternalAddress>`, and nothing for `save-facts`.
#[kani::proof]
#[kani::unwind(100)]
fn multifield_void_and_address_spelling() {
    let symbols = SymbolTable::new();
    let fact = FactAddress::new(
        FactId::from(slotmap::KeyData::from_ffi(1)),
        0,
        Timestamp::new(1),
        u64::MAX,
    );
    let external = ExternalAddress {
        type_id: ExternalTypeId(1),
        token: 7,
    };
    let inner: Multifield = [Value::Integer(-3), Value::Void].into_iter().collect();
    let outer: Multifield = [
        Value::Integer(1),
        Value::Void,
        Value::Integer(7),
        Value::FactAddress(FactAddress::dummy()),
        Value::FactAddress(fact),
        Value::ExternalAddress(external),
        Value::Multifield(Box::new(inner)),
    ]
    .into_iter()
    .collect();
    let value = Value::Multifield(Box::new(outer));
    let parenthesized = "(1  7 <Dummy Fact> <Fact-18446744073709551615> <ExternalAddress> (-3 ))";
    let expected = [
        parenthesized,
        parenthesized,
        "1  7 <Dummy Fact> <Fact-18446744073709551615> <ExternalAddress> -3 ",
        "1  7 \"<Dummy Fact>\" \"<Fact-18446744073709551615>\"  -3 ",
    ];
    for i in 0..4 {
        let out = printed(PRINTERS[i], &value, &symbols);
        assert_eq!(out.as_str(), expected[i]);
    }
    let mut k = 0;
    while k < 4 {
        assert!(printed(PRINTERS[k], &Value::Void, &symbols).is_empty());
        k += 1;
    }
}

/// What `explode$` reads back from the `implode$` spelling of values other
/// than STRINGs (see the module doc). Integers, instance names and plain
/// symbols come back; the documented CLIPS spellings of the non-finite
/// floats, of the empty instance name, of fact addresses, of VOID and of
/// symbols that are not lexically symbols do not.
#[kani::proof]
#[kani::unwind(30)]
fn implode_round_trip_concrete() {
    let mut symbols = SymbolTable::new();
    let mut intern = |name: &str| symbols.intern_symbol(name, StringEncoding::Utf8).unwrap();
    let plain = intern("w");
    let numeric = intern("42");
    let spaced = intern("a b");
    let empty_name = intern("");
    let first = |value: &Value| -> FieldToken<'static> {
        let spelling = printed(append_implode_field, value, &symbols);
        let mut scanner = FieldScanner::new(spelling.as_bytes());
        match scanner.next_token().token {
            FieldToken::Integer(n) => FieldToken::Integer(n),
            FieldToken::Float(f) => FieldToken::Float(f),
            FieldToken::Symbol(s) => FieldToken::Symbol(s.into_owned().into()),
            FieldToken::String(s) => FieldToken::String(s.into_owned().into()),
            FieldToken::InstanceName(s) => FieldToken::InstanceName(s.into_owned().into()),
            FieldToken::Other(s) => FieldToken::Other(s.into_owned().into()),
            FieldToken::Unknown => FieldToken::Unknown,
            FieldToken::Stop => FieldToken::Stop,
        }
    };
    assert_eq!(
        first(&Value::Integer(i64::MIN)),
        FieldToken::Integer(i64::MIN)
    );
    assert_eq!(first(&Value::Integer(-1)), FieldToken::Integer(-1));
    assert_eq!(first(&Value::Integer(0)), FieldToken::Integer(0));
    assert_eq!(
        first(&Value::Integer(i64::MAX)),
        FieldToken::Integer(i64::MAX)
    );
    let symbol = |s: &'static [u8]| FieldToken::Symbol(s.into());
    assert_eq!(first(&Value::Float(f64::INFINITY)), symbol(b"inf.0"));
    assert_eq!(first(&Value::Float(f64::NEG_INFINITY)), symbol(b"-inf.0"));
    assert_eq!(first(&Value::Float(f64::NAN)), symbol(b"nan.0"));
    assert_eq!(first(&Value::Symbol(plain)), symbol(b"w"));
    assert_eq!(
        first(&Value::InstanceName(InstanceName::from_symbol(plain))),
        FieldToken::InstanceName(b"w".as_slice().into())
    );
    assert_eq!(
        first(&Value::InstanceName(InstanceName::from_symbol(empty_name))),
        symbol(b"[]")
    );
    assert_eq!(first(&Value::Symbol(numeric)), FieldToken::Integer(42));
    assert_eq!(first(&Value::Symbol(spaced)), symbol(b"a"));
    assert_eq!(first(&Value::Symbol(empty_name)), FieldToken::Stop);
    assert_eq!(first(&Value::Void), FieldToken::Stop);
    assert_eq!(
        first(&Value::FactAddress(FactAddress::dummy())),
        symbol(b"<Dummy")
    );
}
