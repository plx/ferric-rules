//! Kani proof harnesses for `value_print`: CLIPS value spelling for
//! `printout` (`append_printout_value`), the shell (`append_display_value`),
//! `implode$` (`append_implode_field`) and `save-facts`
//! (`append_save_value`), and the round trip of the `implode$` and
//! `save-facts` spellings through the production field scanner (what
//! `explode$` and `load-facts` read back).
//!
//! Expected spellings are written from the doc comments of the four
//! functions and docs/compatibility.md (`printout`, `implode$`, FLOAT
//! output).
//!
//! What is proved, on the production code [bounds]:
//!
//! - `float_spelling_by_context`: `inf.0`, `-inf.0`, and `nan.0` for both
//!   NaN signs, in all four contexts.
//! - `symbol_*` (one harness per name; each interns one name): only
//!   `printout` at the top level expands `crlf`, `tab`, `vtab`, `ff` (to
//!   LF, TAB, VT, FF); the shell, `implode$` and `save-facts` print every
//!   symbol verbatim. The `implode$` spelling then reads back as the same
//!   SYMBOL for `crlf`, `tab`, `vtab`, `ff`, `x`, `1st` and `ét`; it
//!   does not for symbols spelled as another token, as in CLIPS:
//!   `12` reads back as INTEGER 12, `[w]` as INSTANCE-NAME `w`, `?x` as a
//!   variable token (which `explode$` turns into a STRING, per
//!   docs/compatibility.md; not checked here), `a b` as two SYMBOLs, and
//!   the empty symbol as nothing. Which names read back in general is
//!   field_scanner's `symbol_name_reads_back_iff_reference_*`.
//! - `instance_name_spelling`: an instance name prints bracketed in every
//!   context (`[crlf]`, not expanded) and reads back as the same instance
//!   name.
//! - `unresolved_symbol_spelling`: a symbol or instance name whose id does
//!   not resolve in the given table prints nothing, in every context.
//! - `void_and_address_spelling`: VOID prints nothing; `<Dummy Fact>`,
//!   quoted for `save-facts`; `<ExternalAddress>`, and nothing for
//!   `save-facts`.
//!
//! Stubbed harnesses (compiled only with `--cfg kani_stubbing` and run
//! with `-Z stubbing`, as for field_scanner's proofs; not part of `just
//! verify-kani`):
//!
//! - `float_round_trip_chosen_values`: the scanner side of the FLOAT round
//!   trip, for 17 chosen finite FLOATs (1.0, -1.0, 0.1, 0.1 + 0.2, 1/3,
//!   1e15, 1e16, 1.2345678901234568e17, 1e-5, 1e-4, the smallest
//!   subnormal, the largest finite value, -0.0, 0.0, 2^53, 100.0,
//!   999999999999999.5). `append_clips_float` is replaced by a table of the
//!   documented CLIPS spellings of these values (C `'%.15g'`, `.0` when
//!   that has no `.` or `e`, computed outside this crate with CPython; the
//!   production printer for finite non-zero values is not covered, see
//!   formatting's proofs), and `f64::from_str` by a table of the correctly
//!   rounded values of those spellings (CPython `float()`). Proved on the
//!   production code: the `implode$` and `save-facts` printers write
//!   `append_clips_float`'s text unchanged; each table spelling scans back
//!   as one FLOAT (the `.0` keeps integral values from reading back as
//!   INTEGERs) with no notice and nothing after it, holding exactly what
//!   `f64::from_str` returns for the whole spelling. Which values come back
//!   exactly (11 of the 17: 15 significant digits do not name 0.1 + 0.2,
//!   1/3, 2^53, 1.2345678901234568e17 or 999999999999999.5, and the
//!   largest finite value prints as `1.79769313486232e+308`, which reads
//!   back as infinity) is a fact about the two trusted tables, not about
//!   production code: the harness asserts it only as a check of the
//!   tables, and it describes Ferric only if production's `%.15g` text and
//!   core's `f64::from_str` agree with them, which is not verified. (That
//!   `inf.0`, `-inf.0` and `nan.0` read back as SYMBOLs is field_scanner's
//!   `documented_spellings_scan_concrete`.)
//!
//! Gaps:
//!
//! - Symbols and instance names only for the chosen concrete names:
//!   interning goes through `FxHashMap` probing (hashbrown), which Kani
//!   handles poorly, so each harness interns one concrete name (and leaks
//!   the table, whose drop only costs time). Symbolic names are covered on
//!   the scanner side only (field_scanner's
//!   `symbol_name_reads_back_iff_reference_*`), using that the printer
//!   writes the name verbatim.
//! - FLOATs: the spelling of finite non-zero values (`append_clips_float`
//!   through core's float formatting) is not covered (see formatting's
//!   proofs); their round trip is checked on the scanner side for the
//!   chosen values only, against tables of correctly rounded results.
//! - STRING spellings and their round trip are not covered here; the
//!   scanner half (the `implode$` spelling reads back to the content iff
//!   it holds neither NUL nor backspace) is field_scanner's
//!   `implode_string_round_trip*`. Kani does not resolve `append_value`'s
//!   match on a STRING `Value` (its discriminant is stored in the niche of
//!   `FerricString`'s tag, next to the heap pointer) and explores every
//!   arm, including core's float and integer formatting. Measured, with
//!   the FLOAT, INTEGER, fact-address and MULTIFIELD arms replaced by stubs
//!   that assert they are unreachable: the `implode$` printer on 1-byte
//!   ASCII contents ran out of memory in propositional reduction (after
//!   24 s of symbolic execution, 392K steps); printing and scanning 1-byte
//!   contents ran out of memory after 249 s, 2-byte contents after 19 s;
//!   and the `implode$` and `save-facts` printers on 2-byte contents after
//!   94 s (1.0M steps). A review attempt with a concrete content (the
//!   empty STRING through the four printers, then the `implode$` spelling
//!   through the scanner; no stubs) also ran out of memory, after 334 s:
//!   symbolic execution still reached core's Grisu float formatting, so the
//!   discriminant is not resolved even for a concrete STRING value. The
//!   quoting and escaping rules are unverified.
//! - INTEGER spellings and their round trip, and `<Fact-N>`: `append_value`
//!   spells an INTEGER and a fact index with `write!`, which Kani does not
//!   get through here (see formatting's proofs for `format!`): every `i64`
//!   in all four contexts did not finish within 600 s, nor did the
//!   `implode$` and `save-facts` spellings of the fact address with index
//!   42 (still in symbolic execution, unwinding `write_fmt`, at 600 s;
//!   with index `u64::MAX` it ran out of memory in symbolic execution after
//!   312 s). The scanner side (INTEGER tokens and saturation) is in
//!   field_scanner's proofs.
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
use ferric_rules_core::{InstanceName, StringEncoding};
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

// ---------------------------------------------------------------------------
// FLOAT round trip on chosen values (`cfg(kani_stubbing)`). The printer
// side of a FLOAT is `append_clips_float`, whose spelling of finite values
// is not covered (see formatting's proofs); here it is replaced by a table
// of the documented spellings, so that the scanner side gets concrete
// text. The scanner then runs for real, except core's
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
/// whose value is the table's parse of the spelling. Returns whether the
/// table's parse is the original value (a property of the trusted table
/// alone).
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

/// The FLOAT round trip of every chosen value (`FLOATS`). `expected`
/// records which of them the trusted tables bring back exactly (11); that
/// comparison involves only table constants, so it checks the tables, not
/// production code.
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
