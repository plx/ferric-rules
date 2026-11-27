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
//! - `float_spelling_by_context`: `inf.0`, `-inf.0`, and `nan.0` for both
//!   NaN signs, in all four contexts.
//! - `symbol_spelling_{crlf,tab,vtab,ff,plain}`: only `printout` at the
//!   top level expands `crlf`, `tab`, `vtab`, `ff` (to LF, TAB, VT, FF); in
//!   the other three contexts they stay literal, as does any other symbol;
//!   instance names print bracketed in every context; a symbol or instance
//!   name whose id does not resolve in the given table prints nothing [each
//!   name interned alone].
//! - `void_and_address_spelling`, `fact_address_spelling`: VOID prints
//!   nothing; `<Dummy Fact>` and `<Fact-N>` (index `u64::MAX`), quoted for
//!   `save-facts`; `<ExternalAddress>`, and nothing for `save-facts`.
//!
//! What `explode$` reads back from these spellings (the round trip) is
//! checked on the spellings themselves in field_scanner's proofs
//! (`documented_spellings_scan_concrete`, `number_tokens_concrete`,
//! `implode_string_round_trip`): scanning a `String` produced here makes
//! the scanner's dispatch symbolic to Kani (its bytes come back from the
//! heap), which pulls in the float parser.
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
//! - Finite FLOATs, zero included: core's float formatting is intractable
//!   under Kani (see formatting's proofs); a version of
//!   `float_spelling_by_context` that also printed `0.0` and `-0.0` in all
//!   four contexts was still in symbolic execution after 6 minutes and was
//!   abandoned. So there is no float round trip either.
//! - Symbol and instance-name spellings only for the interned concrete
//!   names (interning symbolic names goes through `FxHashMap` probing,
//!   which the core proofs found intractable).
//! - MULTIFIELD values are not checked: their fields come back from the
//!   multifield's heap storage with a discriminant Kani does not resolve. A
//!   multifield of INTEGER, VOID, fact and external addresses and a nested
//!   multifield (built with `collect`) was abandoned after 10 minutes at
//!   6.2 GB, and a flat one of two INTEGERs and VOID built with `push` ran
//!   out of memory. The parenthesizing and space-joining rules, and the
//!   `printout` rule that control symbols inside a multifield stay literal,
//!   are unverified.

use super::*;
use ferric_rules_core::value::{ExternalAddress, ExternalTypeId, FactAddress};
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

/// FLOAT spellings of the non-finite values (see the module doc): CLIPS's
/// `%.15g` with `.0` added, the same in every context.
#[kani::proof]
#[kani::unwind(10)]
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
    check(f64::INFINITY, "inf.0");
    check(f64::NEG_INFINITY, "-inf.0");
    check(f64::NAN, "nan.0");
    check(-f64::NAN, "nan.0");
}

/// Checks the SYMBOL and INSTANCE-NAME spellings of `name` (interned
/// alone, in a new table): `printout` at the top level prints `top`, the
/// other contexts print the name; an instance name prints in brackets
/// everywhere; the same ids print nothing against a table that does not
/// hold them.
fn check_symbol_spelling(name: &str, top: &str) {
    let mut symbols = SymbolTable::new();
    let id = symbols.intern_symbol(name, StringEncoding::Utf8).unwrap();
    let empty = SymbolTable::new();
    let value = Value::Symbol(id);
    let out = printed(append_printout_value, &value, &symbols);
    assert!(bytes_eq::<BUF>(out.as_bytes(), top.as_bytes()));
    let instance = Value::InstanceName(InstanceName::from_symbol(id));
    let mut bracketed = Expected::new();
    bracketed.push(b'[');
    bracketed.push_all(name.as_bytes());
    bracketed.push(b']');
    let mut k = 0;
    while k < 4 {
        if k > 0 {
            let out = printed(PRINTERS[k], &value, &symbols);
            assert!(bytes_eq::<BUF>(out.as_bytes(), name.as_bytes()));
        }
        let out = printed(PRINTERS[k], &instance, &symbols);
        assert!(bytes_eq::<BUF>(out.as_bytes(), bracketed.as_slice()));
        assert!(printed(PRINTERS[k], &value, &empty).is_empty());
        assert!(printed(PRINTERS[k], &instance, &empty).is_empty());
        k += 1;
    }
}

/// One harness per name: interning several names in one table goes
/// through `FxHashMap` probing that Kani handles poorly.
macro_rules! symbol_spelling_harness {
    ($($harness:ident: $name:expr => $top:expr;)+) => {
        $(
            /// SYMBOL and INSTANCE-NAME spellings of this name (see
            /// `check_symbol_spelling`).
            #[kani::proof]
            #[kani::unwind(10)]
            fn $harness() {
                check_symbol_spelling($name, $top);
            }
        )+
    };
}

symbol_spelling_harness! {
    symbol_spelling_crlf: "crlf" => "\n";
    symbol_spelling_tab: "tab" => "\t";
    symbol_spelling_vtab: "vtab" => "\x0b";
    symbol_spelling_ff: "ff" => "\x0c";
    symbol_spelling_plain: "x" => "x";
}

/// VOID and addresses: VOID prints nothing; the dummy fact address prints
/// `<Dummy Fact>`, quoted for `save-facts`; an external address prints
/// `<ExternalAddress>`, and nothing for `save-facts`.
#[kani::proof]
#[kani::unwind(20)]
fn void_and_address_spelling() {
    let symbols = SymbolTable::new();
    let dummy = Value::FactAddress(FactAddress::dummy());
    let external = Value::ExternalAddress(ExternalAddress {
        type_id: ExternalTypeId(1),
        token: 7,
    });
    let mut k = 0;
    while k < 4 {
        let save = k == 3;
        assert!(printed(PRINTERS[k], &Value::Void, &symbols).is_empty());
        let out = printed(PRINTERS[k], &dummy, &symbols);
        if save {
            assert_eq!(out.as_str(), "\"<Dummy Fact>\"");
        } else {
            assert_eq!(out.as_str(), "<Dummy Fact>");
        }
        let out = printed(PRINTERS[k], &external, &symbols);
        if save {
            assert!(out.is_empty());
        } else {
            assert_eq!(out.as_str(), "<ExternalAddress>");
        }
        k += 1;
    }
}

/// A fact address with an index prints `<Fact-N>` (quoted for
/// `save-facts`) [index `u64::MAX`].
#[kani::proof]
#[kani::unwind(30)]
fn fact_address_spelling() {
    let symbols = SymbolTable::new();
    let fact = Value::FactAddress(FactAddress::new(
        FactId::from(slotmap::KeyData::from_ffi(1)),
        0,
        Timestamp::new(1),
        u64::MAX,
    ));
    let out = printed(append_implode_field, &fact, &symbols);
    assert_eq!(out.as_str(), "<Fact-18446744073709551615>");
    let out = printed(append_save_value, &fact, &symbols);
    assert_eq!(out.as_str(), "\"<Fact-18446744073709551615>\"");
}
