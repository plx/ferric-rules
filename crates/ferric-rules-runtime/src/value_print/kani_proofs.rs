//! Kani proof harnesses for `value_print`: CLIPS value spelling for
//! `printout` (`append_printout_value`), the shell (`append_display_value`),
//! `implode$` (`append_implode_field`) and `save-facts`
//! (`append_save_value`), and the round trip of the `implode$` and
//! `save-facts` spellings through the production field scanner (what
//! `explode$` and `load-facts` read back).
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
//! - `symbol_*` (one harness per name; each interns one name): only
//!   `printout` at the top level expands `crlf`, `tab`, `vtab`, `ff` (to
//!   LF, TAB, VT, FF); the shell, `implode$` and `save-facts` print every
//!   symbol verbatim. The `implode$` spelling then reads back as the same
//!   SYMBOL for `crlf`, `tab`, `vtab`, `ff`, `x`, `1st` and
//!   `ét`; it does not for symbols spelled as another token, as in CLIPS:
//!   `12` reads back as INTEGER 12, `[w]` as INSTANCE-NAME `w`, `?x` as a
//!   variable token (a STRING for `explode$`), `a b` as two SYMBOLs, and the
//!   empty symbol as nothing. Which names read back in general is
//!   field_scanner's `symbol_name_reads_back_iff_reference`.
//! - `instance_name_spelling`: an instance name prints bracketed in every
//!   context (`[crlf]`, not expanded) and reads back as the same instance
//!   name.
//! - `unresolved_symbol_spelling`: a symbol or instance name whose id does
//!   not resolve in the given table prints nothing, in every context.
//! - `void_and_address_spelling`, `fact_address_spelling`: VOID prints
//!   nothing; `<Dummy Fact>` and `<Fact-N>` (index 42), quoted for
//!   `save-facts`; `<ExternalAddress>`, and nothing for `save-facts`.
//!
//! Stubbed harnesses (compiled only with `--cfg kani_stubbing` and run
//! with `-Z stubbing`, as for field_scanner's proofs; not part of `just
//! verify-kani`). They scan the printed `String` with the production field
//! scanner, which needs field_scanner's stubs for core's `from_utf8` and
//! `f64::from_str` (same trusted base: `from_utf8` succeeds on ASCII,
//! `f64::from_str` on its documented grammar):
//!
//! - `integer_round_trip`: for every `i64`, the `implode$` and
//!   `save-facts` spellings scan back to exactly that INTEGER, with no
//!   `[SCANNER1]` notice and nothing after it.
//! - `string_round_trip_implode`, `string_round_trip_save`: for every
//!   STRING with 2 bytes of ASCII content (NUL, backspace, `"` and `\`
//!   included), the spelling is the documented one (quoted, `"` and `\`
//!   escaped with `\`), and it scans back to exactly the original STRING,
//!   closed and with nothing after it, iff the content holds neither NUL
//!   (the scanner's input ends there) nor backspace (the scanner erases
//!   the character before it). CLIPS behaves the same; these are the only
//!   contents for which the documented `implode$` round trip
//!   (docs/compatibility.md) fails.
//! - `string_display_spelling`: the shell spelling is quoted but not
//!   escaped, so it scans back to the original only when the content holds
//!   none of NUL, backspace, `"` and `\`.
//! - `float_round_trip_chosen_values`: the scanner side of the FLOAT round
//!   trip, for 17 chosen finite FLOATs (1.0, -1.0, 0.1, 0.1 + 0.2, 1/3,
//!   1e15, 1e16, 1.2345678901234568e17, 1e-5, 1e-4, the smallest
//!   subnormal, the largest finite value, -0.0, 0.0, 2^53, 100.0,
//!   999999999999999.5). `append_clips_float` is replaced by a table of the
//!   documented CLIPS spellings of these values (C `'%.15g'`, `.0` when
//!   that has no `.` or `e`, computed outside this crate with CPython; the
//!   production printer for finite non-zero values is not covered, see
//!   formatting's proofs), and `f64::from_str` by a table of the correctly
//!   rounded values of those spellings (CPython `float()`). Proved: the
//!   `implode$` and `save-facts` spellings are `append_clips_float`'s,
//!   unchanged; each scans back as one FLOAT (the `.0` keeps integral
//!   values from reading back as INTEGERs) with no notice and nothing after
//!   it; and the value read back is the original for exactly 11 of them:
//!   15 significant digits do not name 0.1 + 0.2, 1/3, 2^53,
//!   1.2345678901234568e17 or 999999999999999.5, and the largest finite
//!   value prints as `1.79769313486232e+308`, which reads back as
//!   infinity. (That `inf.0`, `-inf.0` and `nan.0` read back as SYMBOLs is
//!   field_scanner's `documented_spellings_scan_concrete`.)
//!
//! In the STRING harnesses Kani does not resolve `append_value`'s match on
//! a STRING `Value` (its discriminant is stored in the niche of
//! `FerricString`'s tag, next to the heap pointer) and explores every arm;
//! without help that reaches core's float formatting and recursion into
//! multifields (a 2-byte STRING with only the FLOAT arm stubbed was still
//! in symbolic execution after 331 s in an earlier pass). So these
//! harnesses also replace what the other arms call (`append_clips_float`,
//! `Multifield::iter`, the `Display` of `i64` and `u64`) with stubs
//! that assert they are never reached. That keeps the result sound: if an
//! arm other than STRING were reached, the harness would fail.
//!
//! Gaps:
//!
//! - Symbols and instance names only for the chosen concrete names:
//!   interning goes through `FxHashMap` probing (hashbrown), which Kani
//!   handles poorly, so each harness interns one concrete name (and leaks
//!   the table, whose drop only costs time). Symbolic names are covered on
//!   the scanner side only (field_scanner's
//!   `symbol_name_reads_back_iff_reference`), using that the printer
//!   writes the name verbatim.
//! - FLOATs: the spelling of finite non-zero values (`append_clips_float`
//!   through core's float formatting) is not covered (see formatting's
//!   proofs); their round trip is checked on the scanner side for the
//!   chosen values only, against tables of correctly rounded results.
//!   Non-ASCII STRING content (the `from_utf8` stub requires ASCII) and
//!   contents longer than 2 bytes are not covered.
//! - MULTIFIELD values are not checked: their fields come back from the
//!   multifield's storage with a discriminant Kani does not resolve. A
//!   multifield of INTEGER, VOID, fact and external addresses and a nested
//!   multifield was abandoned after 10 minutes at 6.2 GB in an earlier
//!   pass, and a flat one of two INTEGERs and VOID ran out of memory. The
//!   parenthesizing and space-joining rules, and the `printout` rule that
//!   control symbols inside a multifield stay literal, are unverified.

// `cfg(kani_stubbing)` gates the stubbed harnesses (see above).
#![allow(unexpected_cfgs)]

use super::*;
use crate::field_scanner::{FieldScanner, FieldToken};
use ferric_rules_core::value::{ExternalAddress, ExternalTypeId, FactAddress};
use ferric_rules_core::{FactId, InstanceName, StringEncoding, Timestamp};
use std::borrow::Cow;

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
#[cfg(kani_stubbing)]
struct Expected {
    bytes: [u8; BUF],
    len: usize,
}

#[cfg(kani_stubbing)]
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

/// Interns `name` alone in a new table (one `intern_symbol` per harness:
/// interning goes through `FxHashMap` probing, which Kani handles poorly),
/// checks its SYMBOL spellings (`printout` at the top level prints `top`;
/// the shell, `implode$` and `save-facts` print the name), then scans the
/// `implode$` spelling with the production field scanner and checks that
/// the first two tokens are `first` and `second` (the round trip holds
/// when they are the SYMBOL itself and `Stop`). The table is leaked: its
/// drop iterates over hashbrown's buckets, which only costs time.
fn check_symbol(name: &str, top: &str, first: &FieldToken<'_>, second: &FieldToken<'_>) {
    let mut symbols = SymbolTable::new();
    let id = symbols.intern_symbol(name, StringEncoding::Utf8).unwrap();
    let value = Value::Symbol(id);
    assert!(printed(append_printout_value, &value, &symbols) == top);
    assert!(printed(append_display_value, &value, &symbols) == name);
    assert!(printed(append_save_value, &value, &symbols) == name);
    let spelling = printed(append_implode_field, &value, &symbols);
    assert!(spelling == name);
    let mut scanner = FieldScanner::new(spelling.as_bytes());
    let field = scanner.next_token();
    assert!(field.token == *first);
    assert!(field.notice.is_none());
    assert!(scanner.next_token().token == *second);
    core::mem::forget(symbols);
}

/// A borrowed token payload, for `check_symbol`.
const fn text(bytes: &[u8]) -> Cow<'_, [u8]> {
    Cow::Borrowed(bytes)
}

/// One harness per name: interning several names in one table goes
/// through `FxHashMap` probing that Kani handles poorly.
macro_rules! symbol_harness {
    ($($harness:ident: $name:expr => $top:expr, $first:expr, $second:expr;)+) => {
        $(
            /// The SYMBOL spellings of this name and what the scanner reads
            /// back from its `implode$` spelling (see `check_symbol`).
            #[kani::proof]
            #[kani::unwind(6)]
            fn $harness() {
                check_symbol($name, $top, &$first, &$second);
            }
        )+
    };
}

symbol_harness! {
    // Control names expand only in `printout` at the top level, and read
    // back as themselves.
    symbol_crlf: "crlf" => "\n", FieldToken::Symbol(text(b"crlf")), FieldToken::Stop;
    symbol_tab: "tab" => "\t", FieldToken::Symbol(text(b"tab")), FieldToken::Stop;
    symbol_vtab: "vtab" => "\x0b", FieldToken::Symbol(text(b"vtab")), FieldToken::Stop;
    symbol_ff: "ff" => "\x0c", FieldToken::Symbol(text(b"ff")), FieldToken::Stop;
    // Ordinary symbols read back as themselves, also when they start like
    // a number or hold a multi-byte character.
    symbol_plain: "x" => "x", FieldToken::Symbol(text(b"x")), FieldToken::Stop;
    symbol_number_start: "1st" => "1st", FieldToken::Symbol(text(b"1st")), FieldToken::Stop;
    symbol_utf8: "\u{e9}t" => "\u{e9}t", FieldToken::Symbol(text("\u{e9}t".as_bytes())),
        FieldToken::Stop;
    // Symbols spelled as another token, which `sym-cat` and
    // `string-to-field` can make, do not read back: `implode$` writes a
    // symbol verbatim, as CLIPS does.
    symbol_spelled_as_integer: "12" => "12", FieldToken::Integer(12), FieldToken::Stop;
    symbol_spelled_as_instance_name: "[w]" => "[w]", FieldToken::InstanceName(text(b"w")),
        FieldToken::Stop;
    symbol_spelled_as_variable: "?x" => "?x", FieldToken::Other(text(b"?x")), FieldToken::Stop;
    symbol_with_space: "a b" => "a b", FieldToken::Symbol(text(b"a")),
        FieldToken::Symbol(text(b"b"));
    symbol_empty: "" => "", FieldToken::Stop, FieldToken::Stop;
}

/// An INSTANCE-NAME prints in brackets in all four contexts (`crlf` too:
/// only a top-level SYMBOL expands), and its `implode$` spelling reads back
/// as the same instance name [name `crlf`].
#[kani::proof]
#[kani::unwind(8)]
fn instance_name_spelling() {
    let mut symbols = SymbolTable::new();
    let id = symbols.intern_symbol("crlf", StringEncoding::Utf8).unwrap();
    let instance = Value::InstanceName(InstanceName::from_symbol(id));
    let mut k = 0;
    while k < 4 {
        assert!(printed(PRINTERS[k], &instance, &symbols) == "[crlf]");
        k += 1;
    }
    let spelling = printed(append_implode_field, &instance, &symbols);
    let mut scanner = FieldScanner::new(spelling.as_bytes());
    let field = scanner.next_token();
    assert!(field.token == FieldToken::InstanceName(text(b"crlf")));
    assert!(field.notice.is_none());
    assert!(scanner.next_token().token == FieldToken::Stop);
    core::mem::forget(symbols);
}

/// A SYMBOL or INSTANCE-NAME whose id does not resolve in the given table
/// prints nothing, in all four contexts [an id from another table].
#[kani::proof]
#[kani::unwind(6)]
fn unresolved_symbol_spelling() {
    let mut symbols = SymbolTable::new();
    let id = symbols.intern_symbol("x", StringEncoding::Utf8).unwrap();
    let empty = SymbolTable::new();
    let value = Value::Symbol(id);
    let instance = Value::InstanceName(InstanceName::from_symbol(id));
    let mut k = 0;
    while k < 4 {
        assert!(printed(PRINTERS[k], &value, &empty).is_empty());
        assert!(printed(PRINTERS[k], &instance, &empty).is_empty());
        k += 1;
    }
    core::mem::forget(symbols);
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
/// `save-facts`) [index 42; with `u64::MAX` (a 27-byte spelling) the run
/// ran out of memory in symbolic execution after 312 s].
#[kani::proof]
#[kani::unwind(12)]
fn fact_address_spelling() {
    let symbols = SymbolTable::new();
    let fact = Value::FactAddress(FactAddress::new(
        FactId::from(slotmap::KeyData::from_ffi(1)),
        0,
        Timestamp::new(1),
        42,
    ));
    let out = printed(append_implode_field, &fact, &symbols);
    assert!(bytes_eq::<11>(out.as_bytes(), b"<Fact-42>"));
    let out = printed(append_save_value, &fact, &symbols);
    assert!(bytes_eq::<11>(out.as_bytes(), b"\"<Fact-42>\""));
}

// ---------------------------------------------------------------------------
// Stubbed harnesses (`cfg(kani_stubbing)`, run with `-Z stubbing`; see the
// module doc). For a STRING value Kani does not resolve `append_value`'s
// match, so it explores every arm; the "arm" stubs below replace what the
// other arms call with an assertion that they are not reached, which
// keeps the harness sound (an arm that were reached would fail it).
// ---------------------------------------------------------------------------

/// Replaces `append_clips_float` (the FLOAT arm) in STRING harnesses.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_float_arm(_value: f64, _out: &mut String) {
    kani::assert(false, "float arm reached");
}

/// Replaces `Multifield::iter` (what the MULTIFIELD arm calls) in STRING
/// harnesses.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_multifield_arm(_fields: &ferric_rules_core::Multifield) -> core::slice::Iter<'_, Value> {
    kani::assert(false, "multifield arm reached");
    [].iter()
}

/// Replaces `i64`'s `Display` (the INTEGER arm) in STRING harnesses.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_i64_display(_n: &i64, _f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
    kani::assert(false, "integer arm reached");
    Ok(())
}

/// Replaces `u64`'s `Display` (the FACT-ADDRESS arm) in STRING harnesses.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_u64_display(_n: &u64, _f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
    kani::assert(false, "fact arm reached");
    Ok(())
}

/// The grammar the std documentation gives for `f64::from_str`, without
/// the `inf`/`nan` alternatives (as in field_scanner's proofs).
#[cfg(kani_stubbing)]
#[allow(dead_code)] // Reached only through `kani::stub` (the stubs below).
fn spec_rust_float_syntax(bytes: &[u8]) -> bool {
    let n = bytes.len();
    let digits_end = |from: usize| {
        let mut i = from;
        while i < n && bytes[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let mut i = 0;
    if i < n && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let integral_end = digits_end(i);
    let mut ok = integral_end > i;
    i = integral_end;
    if i < n && bytes[i] == b'.' {
        let fraction_end = digits_end(i + 1);
        ok |= fraction_end > i + 1;
        i = fraction_end;
    }
    if i < n && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < n && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exponent_end = digits_end(i);
        ok &= exponent_end > i;
        i = exponent_end;
    }
    ok && i == n
}

/// Stub for `<f64 as FromStr>::from_str`, as in field_scanner's proofs:
/// asserts the documented grammar and returns an arbitrary value.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_f64_from_str(text: &str) -> Result<f64, core::num::ParseFloatError> {
    kani::assert(
        spec_rust_float_syntax(text.as_bytes()),
        "f64::from_str could fail on a scanned number",
    );
    Ok(kani::any())
}

/// Stub for `core::str::from_utf8`, as in field_scanner's proofs (its only
/// call in these harnesses is `scan_number`'s float branch): asserts that
/// the bytes are ASCII and in the `f64::from_str` grammar, and returns the
/// valid float spelling `0`.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_from_utf8(bytes: &[u8]) -> Result<&str, core::str::Utf8Error> {
    let mut i = 0;
    while i < bytes.len() {
        kani::assert(bytes[i] < 0x80, "from_utf8 on a non-ASCII number token");
        i += 1;
    }
    kani::assert(
        spec_rust_float_syntax(bytes),
        "f64::from_str could fail on a scanned number",
    );
    Ok("0")
}

/// INTEGER round trip: for every `i64`, scanning its `implode$` and
/// `save-facts` spellings with the production field scanner gives back
/// exactly that INTEGER, with no notice, and nothing after it.
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(23)]
#[kani::solver(kissat)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str)]
#[kani::stub(core::str::from_utf8, stub_from_utf8)]
fn integer_round_trip() {
    let number: i64 = kani::any();
    let value = Value::Integer(number);
    let symbols = SymbolTable::new();
    let mut k = 2;
    while k < 4 {
        let out = printed(PRINTERS[k], &value, &symbols);
        let mut scanner = FieldScanner::new(out.as_bytes());
        let first = scanner.next_token();
        assert!(first.token == FieldToken::Integer(number));
        assert!(first.notice.is_none());
        assert!(scanner.next_token().token == FieldToken::Stop);
        k += 1;
    }
    kani::cover!(number == i64::MIN);
    kani::cover!(number == i64::MAX);
    kani::cover!(number == 0);
}

/// Prints a STRING of the given 2-byte ASCII content with `print` and
/// checks the spelling against the documented rule (quoted; `"` and `\`
/// escaped by a backslash when `escaped`), then scans it with the
/// production field scanner. Returns the content and whether the scan gave
/// back exactly the original STRING, closed, with nothing after it.
#[cfg(kani_stubbing)]
fn check_string_round_trip(print: Printer, escaped: bool) -> ([u8; 2], bool) {
    let bytes: [u8; 2] = kani::any();
    kani::assume(bytes[0] < 0x80 && bytes[1] < 0x80);
    // Built char by char: `from_utf8` is stubbed in these harnesses.
    let mut text = String::with_capacity(2);
    text.push(char::from(bytes[0]));
    text.push(char::from(bytes[1]));
    let string = ferric_rules_core::FerricString::new(&text, StringEncoding::Utf8);
    let value = Value::String(string.unwrap());
    let symbols = SymbolTable::new();
    let out = printed(print, &value, &symbols);
    core::mem::forget(value);

    let mut expected = Expected::new();
    expected.push(b'"');
    let mut i = 0;
    while i < 2 {
        if escaped && (bytes[i] == b'"' || bytes[i] == b'\\') {
            expected.push(b'\\');
        }
        expected.push(bytes[i]);
        i += 1;
    }
    expected.push(b'"');
    assert!(bytes_eq::<BUF>(out.as_bytes(), expected.as_slice()));

    let mut scanner = FieldScanner::new(out.as_bytes());
    let first = scanner.next_token();
    let same = matches!(&first.token, FieldToken::String(text) if **text == bytes);
    let round_trip =
        same && first.notice.is_none() && scanner.next_token().token == FieldToken::Stop;
    (bytes, round_trip)
}

/// STRING round trip through `implode$`: the spelling is the documented
/// one, and it scans back to exactly the original STRING iff the content
/// holds neither NUL (the scanner's input ends there) nor backspace (the
/// scanner erases the character before it) [every ASCII content of 2
/// bytes, `"` and `\` included].
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(6)]
#[kani::solver(kissat)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str)]
#[kani::stub(core::str::from_utf8, stub_from_utf8)]
#[kani::stub(crate::formatting::append_clips_float, stub_float_arm)]
#[kani::stub(ferric_rules_core::Multifield::iter, stub_multifield_arm)]
#[kani::stub(<i64 as core::fmt::Display>::fmt, stub_i64_display)]
#[kani::stub(<u64 as core::fmt::Display>::fmt, stub_u64_display)]
fn string_round_trip_implode() {
    let (bytes, round_trip) = check_string_round_trip(append_implode_field, true);
    let clean = !bytes.contains(&0) && !bytes.contains(&0x08);
    assert!(round_trip == clean);
    kani::cover!(round_trip && bytes == *b"\"\\");
    kani::cover!(round_trip && bytes == *b"a ");
    kani::cover!(!round_trip && bytes[1] == 0);
    kani::cover!(!round_trip && bytes[1] == 0x08);
}

/// STRING round trip through `save-facts`: as for `implode$` (the same
/// documented escaping) [every ASCII content of 2 bytes].
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(6)]
#[kani::solver(kissat)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str)]
#[kani::stub(core::str::from_utf8, stub_from_utf8)]
#[kani::stub(crate::formatting::append_clips_float, stub_float_arm)]
#[kani::stub(ferric_rules_core::Multifield::iter, stub_multifield_arm)]
#[kani::stub(<i64 as core::fmt::Display>::fmt, stub_i64_display)]
#[kani::stub(<u64 as core::fmt::Display>::fmt, stub_u64_display)]
fn string_round_trip_save() {
    let (bytes, round_trip) = check_string_round_trip(append_save_value, true);
    let clean = !bytes.contains(&0) && !bytes.contains(&0x08);
    assert!(round_trip == clean);
    kani::cover!(round_trip && bytes == *b"\\\"");
    kani::cover!(!round_trip && bytes[0] == 0x08);
}

/// The shell spelling of a STRING is quoted but not escaped, so it scans
/// back to the original only when the content holds none of NUL,
/// backspace, `"` and `\` [every ASCII content of 2 bytes]. (This is the
/// documented display form, not a round-trip format.)
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(6)]
#[kani::solver(kissat)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str)]
#[kani::stub(core::str::from_utf8, stub_from_utf8)]
#[kani::stub(crate::formatting::append_clips_float, stub_float_arm)]
#[kani::stub(ferric_rules_core::Multifield::iter, stub_multifield_arm)]
#[kani::stub(<i64 as core::fmt::Display>::fmt, stub_i64_display)]
#[kani::stub(<u64 as core::fmt::Display>::fmt, stub_u64_display)]
fn string_display_spelling() {
    let (bytes, round_trip) = check_string_round_trip(append_display_value, false);
    let clean = !bytes.contains(&0)
        && !bytes.contains(&0x08)
        && !bytes.contains(&b'"')
        && !bytes.contains(&b'\\');
    assert!(round_trip == clean);
    kani::cover!(round_trip && bytes == *b"a(");
    kani::cover!(!round_trip && bytes == *b"a\"");
    kani::cover!(!round_trip && bytes == *b"\\a");
}

// ---------------------------------------------------------------------------
// FLOAT round trip on chosen values (`cfg(kani_stubbing)`). The printer
// side of a FLOAT is `append_clips_float`, whose spelling of each of these
// values is checked in formatting's proofs (`append_clips_float_chosen_values`
// for the finite non-zero ones, `append_clips_float_zero` for both zeros);
// here it is replaced by a table of those spellings, so that the scanner
// side gets concrete text. The scanner then runs for real, except core's
// `f64::from_str`, replaced by a table of its correctly rounded results for
// these spellings, computed outside this crate with CPython (`float()`).
// ---------------------------------------------------------------------------

/// Chosen FLOATs: the value's bits, its CLIPS spelling (C `'%.15g'`, plus
/// `.0` when that has no `.` or `e`; docs/compatibility.md), and the bits
/// `f64::from_str` gives for that spelling. The value round-trips through
/// `implode$`/`explode$` exactly when the last bits equal the first: 15
/// significant digits do not name every `f64` (`0.1 + 0.2`, `1/3`, `2^53`,
/// 1.2345678901234568e17 and 999999999999999.5 do not come back), and the
/// largest finite value prints as `1.79769313486232e+308`, which is above
/// it and reads back as infinity.
#[cfg(kani_stubbing)]
const FLOATS: [(u64, &str, u64); 17] = [
    (0x3ff0_0000_0000_0000, "1.0", 0x3ff0_0000_0000_0000),
    (0xbff0_0000_0000_0000, "-1.0", 0xbff0_0000_0000_0000),
    (0x3fb9_9999_9999_999a, "0.1", 0x3fb9_9999_9999_999a),
    (0x3fd3_3333_3333_3334, "0.3", 0x3fd3_3333_3333_3333),
    (
        0x3fd5_5555_5555_5555,
        "0.333333333333333",
        0x3fd5_5555_5555_554f,
    ),
    (0x430c_6bf5_2634_0000, "1e+15", 0x430c_6bf5_2634_0000),
    (0x4341_c379_37e0_8000, "1e+16", 0x4341_c379_37e0_8000),
    (
        0x437b_69b4_ba63_0f35,
        "1.23456789012346e+17",
        0x437b_69b4_ba63_0f49,
    ),
    (0x3ee4_f8b5_88e3_68f1, "1e-05", 0x3ee4_f8b5_88e3_68f1),
    (0x3f1a_36e2_eb1c_432d, "0.0001", 0x3f1a_36e2_eb1c_432d),
    (
        0x0000_0000_0000_0001,
        "4.94065645841247e-324",
        0x0000_0000_0000_0001,
    ),
    (
        0x7fef_ffff_ffff_ffff,
        "1.79769313486232e+308",
        0x7ff0_0000_0000_0000,
    ),
    (0x8000_0000_0000_0000, "-0.0", 0x8000_0000_0000_0000),
    (0x0000_0000_0000_0000, "0.0", 0x0000_0000_0000_0000),
    (
        0x4340_0000_0000_0000,
        "9.00719925474099e+15",
        0x433f_ffff_ffff_fffe,
    ),
    (0x4059_0000_0000_0000, "100.0", 0x4059_0000_0000_0000),
    (0x430c_6bf5_2633_fffc, "1e+15", 0x430c_6bf5_2634_0000),
];

/// Table stub for `formatting::append_clips_float`: appends the chosen
/// value's CLIPS spelling (the spelling formatting's proofs check), and
/// fails the harness for any other value.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_clips_float_table(value: f64, out: &mut String) {
    let bits = value.to_bits();
    let mut k = 0;
    while k < FLOATS.len() {
        let (entry, clips, _) = FLOATS[k];
        if entry == bits {
            out.push_str(clips);
            return;
        }
        k += 1;
    }
    kani::assert(false, "a value outside the table");
}

/// Table stub for `<f64 as FromStr>::from_str`: the correctly rounded value
/// of each chosen CLIPS spelling; anything else fails the harness.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_f64_from_str_table(text: &str) -> Result<f64, core::num::ParseFloatError> {
    let mut k = 0;
    while k < FLOATS.len() {
        let (_, spelling, parsed) = FLOATS[k];
        if text == spelling {
            return Ok(f64::from_bits(parsed));
        }
        k += 1;
    }
    kani::assert(false, "a spelling outside the table");
    Ok(0.0)
}

/// Stub for `core::str::from_utf8` (its only call here is `scan_number`'s
/// float branch, on a whole token): returns the chosen spelling equal to
/// the bytes, which is then their exact UTF-8 reading, and fails the
/// harness on any other bytes. (A pass-through would need `unsafe`, which
/// the crate denies.)
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_from_utf8_table(bytes: &[u8]) -> Result<&str, core::str::Utf8Error> {
    let mut k = 0;
    while k < FLOATS.len() {
        let (_, spelling, _) = FLOATS[k];
        if bytes == spelling.as_bytes() {
            return Ok(spelling);
        }
        k += 1;
    }
    kani::assert(false, "from_utf8 on bytes outside the table");
    Ok("")
}

/// FLOAT round trip of `FLOATS[k]`: the `implode$` and `save-facts`
/// spellings are `append_clips_float`'s (no quoting or other change); the
/// spelling scans back as one FLOAT token (never an INTEGER or SYMBOL,
/// which is what the `.0` is for) with no notice and nothing after it,
/// whose value is the table's parse of the spelling. Returns whether that
/// is the original value.
#[cfg(kani_stubbing)]
fn check_float_round_trip(k: usize) -> bool {
    let symbols = SymbolTable::new();
    let (bits, clips, parsed) = FLOATS[k];
    let value = Value::Float(f64::from_bits(bits));
    assert!(printed(append_save_value, &value, &symbols) == clips);
    let spelling = printed(append_implode_field, &value, &symbols);
    assert!(spelling == clips);
    let mut scanner = FieldScanner::new(spelling.as_bytes());
    let field = scanner.next_token();
    let FieldToken::Float(back) = field.token else {
        panic!("not a FLOAT");
    };
    assert!(back.to_bits() == parsed);
    assert!(field.notice.is_none());
    assert!(scanner.next_token().token == FieldToken::Stop);
    parsed == bits
}

/// The FLOAT round trip of every chosen value (`FLOATS`), with the 11 that
/// come back exactly.
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(25)]
#[kani::stub(crate::formatting::append_clips_float, stub_clips_float_table)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str_table)]
#[kani::stub(core::str::from_utf8, stub_from_utf8_table)]
fn float_round_trip_chosen_values() {
    let expected = [
        true, true, true, false, false, true, true, false, true, true, true, false, true, true,
        false, true, false,
    ];
    let mut k = 0;
    while k < FLOATS.len() {
        assert!(check_float_round_trip(k) == expected[k]);
        k += 1;
    }
}
