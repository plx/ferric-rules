//! Kani proof harnesses for `numeric_scanner` (CLIPS 6.30 number scanning).
//!
//! The reference in this file is written independently from the CLIPS 6.30
//! `scanner.c` number grammar as documented (docs/compatibility.md: "Source
//! text and `load-facts` share the field scanner's numeric grammar"; the
//! module, `scan_number` and predicate docs): C `isprint` in the "C" locale,
//! the explicit delimiter set `<"()&|~ ;`, CLIPS's UTF-8 lead/continuation
//! bit patterns, the prefix language `[+-]? D* ('.' D*)? ([eE] ([+-]|D) D*)?`
//! accepted by `ScanNumber`, the classification of a delimited spelling, and
//! `strtoll` saturation. What is proved, on the production code:
//!
//! - `is_utf8_start_matches_clips`, `is_symbol_continuation_matches_clips`:
//!   both public predicates equal the CLIPS definitions [every byte].
//! - `number_delimiter_matches_clips`: the private `number_delimiter` equals
//!   the CLIPS end-of-number rule: end of input, an explicit delimiter, or a
//!   non-printable byte, except that after the first byte a UTF-8 lead byte
//!   does not end a number [every `Option<u8>`, every phase].
//! - `scan_integer_matches_strtoll_short`,
//!   `scan_integer_saturates_exactly_at_the_limits`: the private
//!   `scan_integer` returns the exact value of `[+-]? D+` when it fits in
//!   `i64`, and otherwise the nearest `i64` limit with the overflow flag; the
//!   flag is set exactly when the value was clamped (so
//!   `-9223372036854775808` is exact) [every spelling with an optional sign
//!   and 1..=9 digits; and every spelling with an optional sign, 0 or 3
//!   leading zeros, the digits `9223372036854775` and 3 to 5 more digits,
//!   which contains both limits, their neighbours and 20/21-digit values].
//!   A single harness over every spelling of up to 21 symbolic digits did
//!   not finish in 20 minutes (the solver must relate two 21-step
//!   multiply-add chains of different widths).
//! - `scan_number_matches_reference_on_one_byte`: for the empty input and
//!   every one-byte input, `scan_number` returns the reference's consumed
//!   length, classification, value and overflow flag; `consumed == 0`
//!   exactly for the empty input or an initial delimiter (an explicit
//!   delimiter or any non-printable byte), as documented; inputs meeting the
//!   documented precondition (a digit, `.`, `+` or `-` first) consume their
//!   first byte; no panic or overflow is reachable (the float branch, whose
//!   `expect`s are in the program, cannot be taken with one byte).
//! - `scan_number_matches_reference_on_concrete_non_floats`: the same
//!   reference check, plus `consumed <= len`, on documented examples that do
//!   not reach the float branch: integers at both limits followed by a
//!   delimiter, number-like symbols (`1st`, `0x10`, `1-2`, `5e`, `1e+`,
//!   `1e5.5`, `1.abc`, `1:2`, `+`, `.`) followed by different delimiters
//!   (space, `;`, `&`, `(`, `)`, `|`, LF, tab, `~`, `<`), a UTF-8 lead byte
//!   after digits (a symbol that keeps the continuation bytes), and a lone
//!   continuation byte, NUL or 0xff after digits (which end the number)
//!   [concrete inputs; a first version with 19- to 27-byte inputs took over
//!   12 minutes of symbolic execution for the quadratic reference].
//!
//! Gaps (measured): `scan_number` on symbolic input of two or more bytes is
//! out of reach. Its float branch calls `str::parse::<f64>`, and Kani
//! symbolically executes all of `core`'s `dec2flt` (Eisel-Lemire tables and
//! the big-decimal slow path) whenever the branch is not syntactically dead:
//! two symbolic bytes, `[digit, '.', digit]`, one symbolic byte inside a
//! four-byte template, and even a harness with two concrete float spellings
//! (`1.5 `, `-.5e1`) each ran out of the 7 GB budget. CBMC does not prune the
//! branch for alphabets that exclude `.`/`e`/`E` either, whether the
//! alphabet is imposed with `kani::assume` or by building each byte from
//! `match` arms that assign constants (5 such bytes over digits, signs, every
//! delimiter, a letter, UTF-8 lead/continuation bytes, tab and 0xff ran out
//! of memory in `dec2flt` after 5 minutes). Kani stubbing would
//! remove the cost but needs `-Z stubbing`, which would break the crate's
//! plain `cargo kani` run. So the "every input up to ~5 bytes" reference
//! check, float values (documented as Rust's correctly rounded parse of the
//! consumed ASCII spelling, numeric_scanner.rs:106-110), and the claim that
//! the float spelling always satisfies `f64::from_str`'s grammar (so the
//! `expect` cannot fire) are not proved here; they rest on the unit tests
//! and proptests in numeric_scanner.rs. kani_refinement.rs, which is run
//! with `-Z stubbing`, covers the first: every input of up to 5 bytes
//! against the Verus model's executable code and the documented boundary
//! and kind, plus every INTEGER token of up to 21 bytes
//! (`scan_integer_matches_oracle_up_to_21`); the Verus model proves the
//! grammar claim for its transcription of the scanner.

use super::*;

// ---------------------------------------------------------------------------
// Independent reference (CLIPS 6.30 scanner.c, as documented).
// ---------------------------------------------------------------------------

/// C `isprint` in the "C" locale: 0x20 (space) through 0x7e (`~`).
fn spec_isprint(b: u8) -> bool {
    (0x20..=0x7e).contains(&b)
}

/// The characters CLIPS 6.30 `ScanNumber`/`ScanSymbol` test explicitly as
/// token delimiters: `<`, `"`, `(`, `)`, `&`, `|`, `~`, space and `;`.
fn spec_clips_delimiter_char(b: u8) -> bool {
    b == b'<'
        || b == b'"'
        || b == b'('
        || b == b')'
        || b == b'&'
        || b == b'|'
        || b == b'~'
        || b == b' '
        || b == b';'
}

/// CLIPS `IsUTF8MultiByteStart`: the bit patterns `110xxxxx`, `1110xxxx`
/// and `11110xxx`.
fn spec_utf8_lead(b: u8) -> bool {
    (b & 0xe0) == 0xc0 || (b & 0xf0) == 0xe0 || (b & 0xf8) == 0xf0
}

/// CLIPS `IsUTF8MultiByteContinuation`: the bit pattern `10xxxxxx`.
fn spec_utf8_continuation(b: u8) -> bool {
    (b & 0xc0) == 0x80
}

fn spec_digit(b: u8) -> bool {
    (b'0'..=b'9').contains(&b)
}

fn spec_sign(b: u8) -> bool {
    b == b'+' || b == b'-'
}

fn spec_exponent_marker(b: u8) -> bool {
    b == b'e' || b == b'E'
}

/// CLIPS `ScanSymbol` continuation: not an explicit delimiter, and either
/// printable or part of a UTF-8 multibyte sequence.
fn spec_symbol_byte(b: u8) -> bool {
    !spec_clips_delimiter_char(b)
        && (spec_isprint(b) || spec_utf8_lead(b) || spec_utf8_continuation(b))
}

/// Whether `next` ends a number token. Before any byte is consumed (CLIPS
/// phase -1) every non-printable byte ends it; afterwards a UTF-8 lead byte
/// does not (it makes the token a symbol instead).
fn spec_ends_number(next: Option<u8>, at_start: bool) -> bool {
    match next {
        None => true,
        Some(b) => {
            spec_clips_delimiter_char(b) || (!spec_isprint(b) && (at_start || !spec_utf8_lead(b)))
        }
    }
}

/// Membership in the prefix-closed language of spellings `ScanNumber`
/// accepts byte by byte: `[+-]? D* ('.' D*)? ([eE] ([0-9+-] D*)?)?`.
fn spec_in_number_prefix_language(w: &[u8]) -> bool {
    let n = w.len();
    let mut i = 0;
    if i < n && spec_sign(w[i]) {
        i += 1;
    }
    while i < n && spec_digit(w[i]) {
        i += 1;
    }
    if i < n && w[i] == b'.' {
        i += 1;
        while i < n && spec_digit(w[i]) {
            i += 1;
        }
    }
    if i < n && spec_exponent_marker(w[i]) {
        i += 1;
        if i < n && (spec_digit(w[i]) || spec_sign(w[i])) {
            i += 1;
            while i < n && spec_digit(w[i]) {
                i += 1;
            }
        }
    }
    i == n
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpecClass {
    Integer,
    Float,
    Symbol,
}

/// Classify a delimited spelling of the number-prefix language: an integer
/// is `[+-]? D+`; a float has a mantissa digit, a `.` or an exponent marker,
/// and at least one exponent digit if it has a marker; anything else (a bare
/// sign or point, `5e`, `1e+`, `e5`) is a symbol.
fn spec_classify(w: &[u8]) -> SpecClass {
    let mut mantissa_digits = 0;
    let mut has_point = false;
    let mut has_exponent = false;
    let mut exponent_digits = 0;
    for &b in w {
        if spec_exponent_marker(b) {
            has_exponent = true;
        } else if b == b'.' {
            has_point = true;
        } else if spec_digit(b) {
            if has_exponent {
                exponent_digits += 1;
            } else {
                mantissa_digits += 1;
            }
        }
    }
    if mantissa_digits == 0 || (has_exponent && exponent_digits == 0) {
        SpecClass::Symbol
    } else if has_point || has_exponent {
        SpecClass::Float
    } else {
        SpecClass::Integer
    }
}

/// The exact value of `[+-]? D+` (at most 38 digits fit in `i128`).
fn spec_integer_value(w: &[u8]) -> i128 {
    let mut magnitude: i128 = 0;
    for &b in w {
        if spec_digit(b) {
            magnitude = magnitude * 10 + i128::from(b - b'0');
        }
    }
    if w.first() == Some(&b'-') {
        -magnitude
    } else {
        magnitude
    }
}

/// `strtoll` saturation: values outside `i64` clamp to the nearest limit and
/// report a range error.
fn spec_saturate(value: i128) -> (i64, bool) {
    if value > i128::from(i64::MAX) {
        (i64::MAX, true)
    } else if value < i128::from(i64::MIN) {
        (i64::MIN, true)
    } else {
        (i64::try_from(value).unwrap(), false)
    }
}

/// The reference scan: (consumed, classification).
fn spec_scan(input: &[u8]) -> (usize, SpecClass) {
    // The language is prefix-closed, so the byte-by-byte scan stops exactly
    // after its longest member that prefixes the input.
    let mut longest = 0;
    let mut n = 0;
    while n <= input.len() {
        if spec_in_number_prefix_language(&input[..n]) {
            longest = n;
        }
        n += 1;
    }
    if spec_ends_number(input.get(longest).copied(), longest == 0) {
        (longest, spec_classify(&input[..longest]))
    } else {
        // The offending byte and every following symbol byte form a symbol.
        let mut end = longest + 1;
        while end < input.len() && spec_symbol_byte(input[end]) {
            end += 1;
        }
        (end, SpecClass::Symbol)
    }
}

/// `scan_number(input)` agrees with the reference in consumed length,
/// classification, integer value and overflow flag. Returns the result for
/// the harnesses' covers.
fn check_against_reference(input: &[u8]) -> NumberScan {
    let result = scan_number(input);
    let (consumed, class) = spec_scan(input);
    assert!(result.consumed <= input.len());
    assert_eq!(result.consumed, consumed);
    match result.kind {
        NumberKind::Integer(value) => {
            assert_eq!(class, SpecClass::Integer);
            let (expected, overflow) = spec_saturate(spec_integer_value(&input[..consumed]));
            assert_eq!(value, expected);
            assert_eq!(result.integer_overflow, overflow);
        }
        NumberKind::Float(_) => {
            assert_eq!(class, SpecClass::Float);
            assert!(!result.integer_overflow);
        }
        NumberKind::Symbol => {
            assert_eq!(class, SpecClass::Symbol);
            assert!(!result.integer_overflow);
        }
    }
    result
}

/// `is_utf8_start` is CLIPS's `IsUTF8MultiByteStart`, for every byte.
#[kani::proof]
fn is_utf8_start_matches_clips() {
    let b: u8 = kani::any();
    let actual = is_utf8_start(b);
    assert_eq!(actual, spec_utf8_lead(b));
    kani::cover!(actual && b == 0xc0);
    kani::cover!(actual && b == 0xf7);
    kani::cover!(!actual && b == 0xf8);
    kani::cover!(!actual && b == 0xbf);
}

/// `is_symbol_continuation` is CLIPS `ScanSymbol`'s continuation test, for
/// every byte.
#[kani::proof]
fn is_symbol_continuation_matches_clips() {
    let b: u8 = kani::any();
    let actual = is_symbol_continuation(b);
    assert_eq!(actual, spec_symbol_byte(b));
    kani::cover!(actual && b == b'!');
    kani::cover!(actual && b == 0x80);
    kani::cover!(actual && b == 0xf7);
    kani::cover!(!actual && b == b' ');
    kani::cover!(!actual && b == b'<');
    kani::cover!(!actual && b == 0x7f);
    kani::cover!(!actual && b == 0xf8);
}

/// The phase of the scanner, chosen symbolically.
fn any_phase() -> NumberPhase {
    match kani::any::<u8>() % 5 {
        0 => NumberPhase::Sign,
        1 => NumberPhase::Integral,
        2 => NumberPhase::Decimal,
        3 => NumberPhase::ExponentStart,
        _ => NumberPhase::ExponentValue,
    }
}

/// `number_delimiter` is CLIPS `ScanNumber`'s end-of-number test, for every
/// byte (and end of input) in every phase.
#[kani::proof]
fn number_delimiter_matches_clips() {
    let byte: Option<u8> = kani::any();
    let phase = any_phase();
    let actual = number_delimiter(byte, phase);
    assert_eq!(actual, spec_ends_number(byte, phase == NumberPhase::Sign));
    kani::cover!(actual && byte.is_none());
    kani::cover!(actual && byte == Some(0xc3) && phase == NumberPhase::Sign);
    kani::cover!(!actual && byte == Some(0xc3) && phase == NumberPhase::Decimal);
    kani::cover!(actual && byte == Some(0x80) && phase == NumberPhase::ExponentValue);
    kani::cover!(actual && byte == Some(b'\t') && phase == NumberPhase::Integral);
    kani::cover!(!actual && byte == Some(b',') && phase == NumberPhase::ExponentStart);
}

/// Maximum number of digits in `scan_integer_matches_strtoll_short`.
const SHORT_DIGITS: usize = 9;

/// `scan_integer`'s precondition, enforced by its only caller: it is called
/// at numeric_scanner.rs:114 only when the scanned spelling is in the number
/// language, has a mantissa digit and no `.` or exponent, i.e. it is exactly
/// `[+-]? D+`. These harnesses therefore build only such spellings.
///
/// For every such spelling with up to 9 digits (all of which fit), the
/// result is the exact value and no overflow.
#[kani::proof]
#[kani::unwind(12)]
fn scan_integer_matches_strtoll_short() {
    let mut buf = [0_u8; SHORT_DIGITS + 1];
    let sign: u8 = kani::any_where(|s: &u8| *s < 3);
    let start = usize::from(sign != 0);
    if sign == 1 {
        buf[0] = b'+';
    } else if sign == 2 {
        buf[0] = b'-';
    }
    let digits: usize = kani::any_where(|n: &usize| (1..=SHORT_DIGITS).contains(n));
    let mut i = 0;
    while i < digits {
        buf[start + i] = kani::any_where(|b: &u8| b.is_ascii_digit());
        i += 1;
    }
    let bytes = &buf[..start + digits];

    let (value, overflow) = scan_integer(bytes);
    assert_eq!((value, overflow), spec_saturate(spec_integer_value(bytes)));

    kani::cover!(value == 999_999_999 && sign == 1);
    kani::cover!(value == -999_999_999);
    kani::cover!(value == 0 && sign == 2);
    kani::cover!(value == 7 && digits == SHORT_DIGITS);
}

/// The first 16 digits shared by `i64::MAX` (9223372036854775807) and the
/// magnitude of `i64::MIN` (9223372036854775808).
const LIMIT_PREFIX: &[u8; 16] = b"9223372036854775";

/// Builds `sign`, `zeros` leading zeros, `LIMIT_PREFIX`, three symbolic
/// digits and up to two more, and checks `scan_integer` on it against the
/// `strtoll` reference. Returns (value, overflow, digits after the prefix).
fn check_limit_neighbourhood(sign: Option<u8>, zeros: usize) -> (i64, bool, usize) {
    let mut buf = [b'0'; 32];
    let mut n = 0;
    if let Some(s) = sign {
        buf[0] = s;
        n = 1;
    }
    n += zeros;
    let mut k = 0;
    while k < LIMIT_PREFIX.len() {
        buf[n] = LIMIT_PREFIX[k];
        n += 1;
        k += 1;
    }
    let extra: usize = kani::any_where(|e: &usize| *e <= 2);
    let tail = 3 + extra;
    let mut t = 0;
    while t < tail {
        buf[n + t] = kani::any_where(|b: &u8| b.is_ascii_digit());
        t += 1;
    }
    let bytes = &buf[..n + tail];
    let (value, overflow) = scan_integer(bytes);
    assert_eq!((value, overflow), spec_saturate(spec_integer_value(bytes)));
    (value, overflow, tail)
}

/// Around both limits, `scan_integer` saturates exactly like `strtoll`:
/// for every spelling made of an optional sign, 0 or 3 leading zeros, the
/// 16 digits `LIMIT_PREFIX` and 3 to 5 more digits (so every value from
/// 9223372036854775000 to 9223372036854775999 with either sign, and every
/// 20- and 21-digit extension), the result is the exact value when it fits
/// in `i64` and otherwise the nearest limit with the overflow flag set; the
/// flag is set exactly when the value was clamped (so
/// `-9223372036854775808` is exact and `9223372036854775808` saturates).
/// Each sign and zero count is a separate concrete call: a symbolic sign
/// would shift the concrete prefix to a symbolic position.
#[kani::proof]
#[kani::unwind(34)]
fn scan_integer_saturates_exactly_at_the_limits() {
    let (value, overflow, tail) = check_limit_neighbourhood(None, 0);
    kani::cover!(!overflow && value == i64::MAX && tail == 3);
    kani::cover!(overflow && value == i64::MAX && tail == 3);
    kani::cover!(overflow && tail == 5);
    let (value, overflow, _) = check_limit_neighbourhood(Some(b'+'), 3);
    kani::cover!(!overflow && value == i64::MAX);
    kani::cover!(overflow && value == i64::MAX);
    let (value, overflow, tail) = check_limit_neighbourhood(Some(b'-'), 0);
    kani::cover!(!overflow && value == i64::MIN && tail == 3);
    kani::cover!(overflow && value == i64::MIN && tail == 3);
    kani::cover!(!overflow && value == -9_223_372_036_854_775_000);
    let (value, overflow, _) = check_limit_neighbourhood(Some(b'-'), 3);
    kani::cover!(!overflow && value == i64::MIN);
    kani::cover!(overflow && value == i64::MIN);
}

/// For the empty input and every one-byte input, `scan_number` agrees with
/// the reference, consumes nothing exactly for an initial delimiter, and
/// consumes the first byte whenever the documented precondition (a digit,
/// `.`, `+` or `-` first) holds.
#[kani::proof]
#[kani::unwind(3)]
fn scan_number_matches_reference_on_one_byte() {
    let empty = check_against_reference(&[]);
    assert_eq!(empty.consumed, 0);
    assert_eq!(empty.kind, NumberKind::Symbol);

    let input: [u8; 1] = kani::any();
    let b = input[0];
    let result = check_against_reference(&input);
    let initial_delimiter = spec_clips_delimiter_char(b) || !spec_isprint(b);
    assert_eq!(result.consumed == 0, initial_delimiter);
    if spec_digit(b) || b == b'.' || spec_sign(b) {
        assert_eq!(result.consumed, 1);
    }

    kani::cover!(matches!(result.kind, NumberKind::Integer(7)));
    kani::cover!(result.kind == NumberKind::Symbol && b == b'.');
    kani::cover!(result.kind == NumberKind::Symbol && b == b'e' && result.consumed == 1);
    kani::cover!(result.consumed == 0 && b == 0xc3);
    kani::cover!(result.consumed == 0 && b == b'(');
    kani::cover!(result.consumed == 0 && b == 0x80);
    kani::cover!(result.kind == NumberKind::Symbol && result.consumed == 1 && b == b'x');
}

/// `scan_number` on concrete documented examples that never reach the float
/// branch agrees with the reference (`scan_number_matches_reference_on_one_byte`
/// covers every one-byte input symbolically; `scan_integer`'s harnesses
/// cover the integer limits). Each input is checked by straight-line code:
/// a loop over an array of inputs would let CBMC merge them into one
/// symbolic input that reaches the float branch.
#[kani::proof]
#[kani::unwind(24)]
fn scan_number_matches_reference_on_concrete_non_floats() {
    // Integers at the limits, followed by a delimiter.
    let min = check_against_reference(b"-9223372036854775808)");
    assert_eq!(min.kind, NumberKind::Integer(i64::MIN));
    assert!(!min.integer_overflow);
    assert!(check_against_reference(b"9223372036854775808 ").integer_overflow);
    // Malformed numbers are single symbols up to the next CLIPS delimiter
    // (examples from docs/compatibility.md and docs/migration.md).
    check_against_reference(b"1st tail");
    check_against_reference(b"0x10;");
    check_against_reference(b"1-2&");
    check_against_reference(b"5e(");
    check_against_reference(b"1e+)");
    check_against_reference(b"1e5.5|");
    check_against_reference(b"1.abc\n");
    check_against_reference(b"1:2\t");
    check_against_reference(b"+~");
    check_against_reference(b".<");
    // UTF-8 bytes after digits: a lead byte makes a symbol (and the
    // continuation bytes stay in it); a lone continuation byte, a control
    // byte or 0xff ends the number.
    check_against_reference(b"1\xc3\xa9\x80t)");
    check_against_reference(b"12\x80");
    check_against_reference(b"12\xff");
    check_against_reference(b"-7\x00");
    check_against_reference(b"+3\xe4\xb8\xad\xff");
}
