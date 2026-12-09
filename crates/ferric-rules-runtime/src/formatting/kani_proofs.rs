//! Kani proof harnesses for `formatting`: the CLIPS 6.30 `format`
//! control-string grammar, its C `printf` conversions, and CLIPS's `%.15g`
//! float spelling.
//!
//! The references are written in this file from the documentation, not
//! from the production code: the modifier grammar from the doc comments of
//! `FormatError` and docs/compatibility.md (`format`), as a declarative
//! check of the `[-0]*digits[.digits]` order; the conversions from C11
//! 7.21.6.1 (`printf`), checked structurally (padding, sign, zero fill,
//! canonical digits read back as a number) rather than by building the
//! expected text the way production does.
//!
//! What is proved, on the production code [bounds]:
//!
//! - `parse_spec_matches_reference_len3`: `parse_spec` of every 3-byte
//!   modifier string over `0-9 . -` agrees with the declarative reading of
//!   the documented `[-0]*digits[.digits]` order (leading zeros are the
//!   zero flag; misordered modifiers are `Malformed`, reporting the
//!   directive).
//! - `render_integer_{decimal,unsigned,octal,hex}_matches_c`: for every
//!   `i64`, both flags, width 0..=3 and precision none or 0..=3, the
//!   output is C's: spaces / sign / zero fill / precision zeros / the
//!   canonical digits of |value| (`%d`) or of the 64-bit two's complement
//!   (`%u %o %x`, lowercase), no digits for 0 with precision 0, the zero
//!   flag ignored with `-` or a precision.
//! - `render_float_{inf,neg_inf,nan,neg_nan}_matches_c` (NaNs with the
//!   quiet-NaN payload, both signs): each of these values, every
//!   conversion, both flags, width <= 4 and precision none or <= 2:
//!   `inf`/`-inf`/`nan` (a NaN is never signed: the documented accepted
//!   difference, formatting.rs:248-250), padded with spaces only.
//! - `render_float_zero_matches_c`, `render_float_neg_zero_matches_c`:
//!   `0.0` and `-0.0` with the same specs: `%f` `0`/`0.00`, `%e`
//!   `0.00e+00`, `%g` `0`, default precision 6, `-` kept, zero fill after
//!   the sign. One harness per value: iterating over an array of floats
//!   makes them symbolic to Kani, which pulls in core's float formatting.
//! - `append_clips_float_non_finite`, `append_clips_float_zero`: `inf.0`,
//!   `-inf.0`, `nan.0` (both NaN signs) and `0.0`, appended after text that
//!   already contains `.` and `e` (only the appended part decides the
//!   `.0`).
//! - `render_lexeme_matches_c`: every UTF-8 text of 3 bytes, every spec
//!   with width <= 4 and precision none or <= 3: the text up to its first
//!   NUL, cut to `precision` bytes (a cut inside a character leaves
//!   U+FFFD, the documented accepted difference), padded by the bytes used.
//! - `render_character_matches_c`: every byte, both alignments, any zero
//!   flag and precision, at widths 0 and 3:
//!   the byte (U+FFFD for >= 128), padded; for NUL only right-aligned
//!   padding survives.
//! - `parse_matches_reference_ascii_len1`: `parse` of every 1-byte ASCII
//!   control string (NUL included) agrees with a reference parser written
//!   from the doc comments (see the section comment above `spec_parse`).
//! - `parse_matches_reference_chosen`: `parse` agrees with that reference
//!   on 20 chosen control strings of up to 4 bytes, one per case of the
//!   grammar: text runs, the five `%` controls, directives with flags,
//!   width and precision, literal incomplete directives (at the end and
//!   before `%`), the NUL cut, `InvalidFlag` on an ASCII byte and on a
//!   UTF-8 lead byte (reported as U+FFFD, so no slice splits a character),
//!   and `Malformed`, each error with the exact directive text.
//! - `parse_field_limits_concrete`, `parse_spec_width_overflow_concrete`:
//!   widths and precisions of 4096 are accepted (also after flags with
//!   leading zeros); 4097, and a width whose digits overflow `usize`, are
//!   `FieldTooLarge`, reporting the directive.
//!
//! Stubbed harnesses (compiled only with `--cfg kani_stubbing`, run with
//! `-Z stubbing`, as for field_scanner's proofs; not part of `just
//! verify-kani`). They replace core's `<f64 as LowerExp>::fmt`, which
//! production calls (through `format!("{:.*e}")`) for the correctly
//! rounded digits of a finite magnitude; everything production does with
//! that spelling runs for real:
//!
//! - `render_float_general_matches_c_given_digits`,
//!   `render_float_scientific_matches_c_given_digits`: for every finite
//!   value (any bit pattern), both flags, width <= 3 and precision none or
//!   0..=3, `%g` and `%e` are exactly C11 7.21.6.1's, computed by a
//!   reference from the digits and exponent of the `%e` rounding: the
//!   notation switch (`p > x >= -4`), trailing-zero and point removal, the
//!   `0.000ddd` form, the two-digit signed exponent, signed zero, sign and
//!   padding. The stub writes Rust's spelling of arbitrary digits and an
//!   exponent in -324..=308 (`ghost_digit`, `ghost_exponent`, a fixed
//!   function of the value's bits), so this holds for whatever correctly
//!   rounded digits core produces.
//! - `append_clips_float_matches_c_given_digits`: the same for CLIPS's
//!   `%.15g` with `.0` appended when the result has neither `.` nor `e`
//!   (only the appended text decides) [15 digits; digits 13 and 14 share
//!   bits with the exponent, so they are not independent of it].
//! - `append_clips_float_chosen_values`: with the true 15-digit roundings
//!   of 20 chosen values (`TRUE_DIGITS`, computed outside this crate with
//!   CPython's correctly rounded `'%.14e'`), `append_clips_float` gives the
//!   C `'%.15g'` spelling plus `.0`: 1.0, -1.0, 0.5, 100.0, 0.1, 0.1+0.2,
//!   1e14 / 1e15 / 1e16 and 999999999999999.5 (the `%g` notation switch at
//!   15 digits), 1e-4 / 1e-5 (the switch at -4), the smallest subnormal,
//!   the largest subnormal, the smallest normal, the largest finite value,
//!   2^53, 1.2345678901234568e17, 1234.5678 and -1.5e-7.
//!
//! Trusted base of the stubbed harnesses: core's `LowerExp` writes the
//! correctly rounded digits in the shape the stub writes (and, for the
//! chosen values, CPython's digits are those digits).
//!
//! Gaps:
//!
//! - Finite non-zero floats through core's real float formatting. Kani
//!   does not get through Grisu with its Dragon fallback even for one
//!   concrete value (`append_clips_float(0.1)` was still in symbolic
//!   execution of the Dragon fallback after 11.5 minutes in the previous
//!   pass), hence the stub above. `%f` of a finite non-zero value
//!   (`Display` with a precision) is not covered at all.
//! - `parse` on symbolic control strings stops at 1 byte: every ASCII
//!   string of 2 bytes ran out of memory in symbolic execution after 327 s
//!   (the `InvalidFlag` path's `from_utf8_lossy` and owned copy over a
//!   symbolic span, `str::split`'s `memchr` on a symbolic remainder and
//!   the `usize` parse dominate), as in the previous pass. So text
//!   splitting, controls, the NUL cut and the errors are checked on the
//!   chosen strings above, `parse_spec` alone on every 3-byte modifier,
//!   and `FieldTooLarge` only on concrete strings.
//! - The 75-byte directive window (`DIRECTIVE_CAPACITY`) is not checked:
//!   it needs control strings of 75 bytes or more, and `parse` of two such
//!   concrete strings ran out of memory in symbolic execution (163 s): from
//!   16 bytes on, `str::split`'s `memchr` takes its alignment-dependent
//!   word-at-a-time path, which Kani models with a symbolic alignment. A
//!   concrete harness with a 25-byte width also ran out of memory (276 s),
//!   hence the `usize` overflow is checked on `parse_spec` alone.
//! - Widths and precisions in the rendering harnesses are far below
//!   `MAX_FIELD`; `%s` texts are 3 bytes.

// `cfg(kani_stubbing)` gates the stubbed harnesses (see above).
#![allow(unexpected_cfgs)]

use super::*;

// ---------------------------------------------------------------------------
// Independent reference for the control-string grammar, written from the
// docs: `parse`/`FormatError`/`DIRECTIVE_CAPACITY` doc comments,
// docs/compatibility.md (`format`), and CLIPS 6.30 `FindFormatFlag`.
// ---------------------------------------------------------------------------

/// The decimal value of ASCII digits, saturating just above `MAX_FIELD`.
fn spec_value(digits: &[u8]) -> usize {
    let mut value = 0;
    let mut i = 0;
    while i < digits.len() {
        if digits[i].is_ascii_digit() {
            value = (value * 10 + usize::from(digits[i] - b'0')).min(MAX_FIELD + 1);
        }
        i += 1;
    }
    value
}

/// Width, precision and flags of the modifiers between `%` and the
/// conversion, per the documented `[-0]*digits[.digits]` order: the part
/// before the first `.` may use `-` only before its first non-zero digit,
/// and the part after it must be digits. Flags are the `-`/`0` bytes
/// before the first non-zero digit; the width and precision are the
/// numeric values of the digits (flag zeros do not change a value).
/// `None` means malformed; `Some(Err(()))` means a field above `MAX_FIELD`.
fn spec_modifiers(modifiers: &[u8]) -> Option<Result<Spec, ()>> {
    let dot = modifiers.iter().position(|&b| b == b'.');
    let (before, after) = match dot {
        Some(at) => (&modifiers[..at], Some(&modifiers[at + 1..])),
        None => (modifiers, None),
    };
    let mut spec = Spec::default();
    let mut seen_nonzero_digit = false;
    for &byte in before {
        match byte {
            b'-' if seen_nonzero_digit => return None,
            b'-' => spec.left = true,
            b'0' if !seen_nonzero_digit => spec.zero = true,
            b'0'..=b'9' => seen_nonzero_digit |= byte != b'0',
            _ => return None,
        }
    }
    if let Some(after) = after {
        if !after.iter().all(u8::is_ascii_digit) {
            return None;
        }
    }
    spec.width = spec_value(before);
    spec.precision = after.map(spec_value);
    if spec.width > MAX_FIELD || spec.precision.is_some_and(|p| p > MAX_FIELD) {
        return Some(Err(()));
    }
    Some(Ok(spec))
}

/// Bytes equality for slices of at most `MAX` bytes, with a fixed trip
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

/// The `String` holding the ASCII `bytes`, built char by char so that no
/// UTF-8 validation of symbolic bytes is needed (it is costly in Kani).
fn ascii_string(bytes: &[u8]) -> String {
    let mut text = String::new();
    let mut i = 0;
    while i < bytes.len() {
        assert!(bytes[i] < 0x80);
        text.push(char::from(bytes[i]));
        i += 1;
    }
    text
}

/// `parse_spec` of `modifiers` against the reference: the spec, or
/// `Malformed`, or `FieldTooLarge` for a field above 4096, each error
/// reporting the directive it was given. Returns whether it was accepted.
fn check_parse_spec(bytes: &[u8]) -> bool {
    let modifiers = ascii_string(bytes);
    let result = parse_spec(&modifiers, "%d");
    match (result, spec_modifiers(bytes)) {
        (Ok(spec), Some(Ok(want))) => {
            assert_eq!(spec, want);
            true
        }
        (Err(FormatError::Malformed { directive }), None)
        | (Err(FormatError::FieldTooLarge { directive }), Some(Err(()))) => {
            assert!(bytes_eq::<2>(directive.as_bytes(), b"%d"));
            false
        }
        _ => panic!("parse_spec differs from the reference"),
    }
}

/// A modifier byte: a digit, `.` or `-`.
fn any_modifier_byte() -> u8 {
    kani::any_where(|b: &u8| b.is_ascii_digit() || *b == b'.' || *b == b'-')
}

/// `parse_spec` of every modifier string of 3 bytes over `0-9 . -` (every
/// flag combination and misordering) agrees with the declarative reading
/// of the documented `[-0]*digits[.digits]` grammar.
#[kani::proof]
#[kani::unwind(6)]
#[kani::solver(kissat)]
fn parse_spec_matches_reference_len3() {
    let bytes = [
        any_modifier_byte(),
        any_modifier_byte(),
        any_modifier_byte(),
    ];
    let accepted = check_parse_spec(&bytes);
    kani::cover!(accepted && bytes == *b"-0.");
    kani::cover!(accepted && bytes == *b"0-5");
    kani::cover!(accepted && bytes == *b".05");
    kani::cover!(!accepted && bytes == *b"5-3");
    kani::cover!(!accepted && bytes == *b"..1");
}

/// `parse_spec` of the empty modifier string and of every modifier string
/// of 1 byte over `0-9 . -` agrees with the reference. (Lengths are
/// concrete per harness: with a symbolic length of at most 2 the run ran
/// out of memory after 68 s.)
#[kani::proof]
#[kani::unwind(5)]
#[kani::solver(kissat)]
fn parse_spec_matches_reference_len0_1() {
    assert!(check_parse_spec(&[]));
    let bytes = [any_modifier_byte()];
    let accepted = check_parse_spec(&bytes);
    kani::cover!(accepted && bytes == *b".");
    kani::cover!(accepted && bytes == *b"-");
    kani::cover!(accepted && bytes == *b"7");
}

/// `parse_spec` of every modifier string of 2 bytes over `0-9 . -` agrees
/// with the reference.
#[kani::proof]
#[kani::unwind(5)]
#[kani::solver(kissat)]
fn parse_spec_matches_reference_len2() {
    let bytes = [any_modifier_byte(), any_modifier_byte()];
    let accepted = check_parse_spec(&bytes);
    kani::cover!(accepted && bytes == *b"-9");
    kani::cover!(accepted && bytes == *b"0.");
    kani::cover!(!accepted && bytes == *b"9-");
    kani::cover!(!accepted && bytes == *b"..");
}

// ---------------------------------------------------------------------------
// Reference for whole control strings, from the doc comments of `parse`,
// `Piece`, `FormatError` and `DIRECTIVE_CAPACITY` and docs/compatibility.md
// (`format`): the string ends at its first NUL; text runs up to the next
// `%`; `%n %r %t %v %%` are the controls LF, CR, TAB, VT and `%`; any
// other `%` starts a directive, whose bytes after the `%` (at most 74, as
// CLIPS copies at most 75 bytes with the `%`) are modifiers `0-9 . -`
// until a conversion letter `d o x u c s e f g`; a byte that is neither
// is `InvalidFlag` (reporting the directive through that byte); a
// directive cut short by a `%`, the end or the 75-byte limit is literal
// text; a complete one has its modifiers read by `spec_modifiers`.
// ---------------------------------------------------------------------------

/// Longest control string in the symbolic `parse` harnesses.
const MAX_CONTROL: usize = 4;

/// A piece as the reference sees it.
#[derive(Clone, Copy)]
enum SpecPiece {
    /// Literal text: the control string's bytes in this range.
    Span(usize, usize),
    /// A `%n`-style control: the one byte it stands for.
    Control(u8),
    /// A conversion letter and the modifiers' byte range.
    Directive(u8, usize, usize),
}

/// What `parse` should return: the pieces, or an error with the byte range
/// of the directive it reports.
struct SpecParse {
    pieces: [SpecPiece; MAX_CONTROL],
    count: usize,
    error: Option<(u8, usize, usize)>,
}

/// Error kinds in `SpecParse::error`.
const INVALID_FLAG: u8 = 0;
const MALFORMED: u8 = 1;
const TOO_LARGE: u8 = 2;

/// A `format` conversion letter.
fn spec_conversion(byte: u8) -> bool {
    matches!(
        byte,
        b'd' | b'o' | b'x' | b'u' | b'c' | b's' | b'e' | b'f' | b'g'
    )
}

/// The byte a `%n`-style control stands for.
fn spec_control(byte: u8) -> Option<u8> {
    match byte {
        b'n' => Some(b'\n'),
        b'r' => Some(b'\r'),
        b't' => Some(b'\t'),
        b'v' => Some(0x0b),
        b'%' => Some(b'%'),
        _ => None,
    }
}

/// The reference reading of `control` (at most `MAX_CONTROL` bytes).
fn spec_parse(control: &[u8]) -> SpecParse {
    let mut out = SpecParse {
        pieces: [SpecPiece::Control(0); MAX_CONTROL],
        count: 0,
        error: None,
    };
    let mut n = control.len();
    let mut i = control.len();
    while i > 0 {
        i -= 1;
        if control[i] == 0 {
            n = i;
        }
    }
    let mut i = 0;
    while i < n {
        let piece;
        if control[i] != b'%' {
            let mut j = i;
            while j < n && control[j] != b'%' {
                j += 1;
            }
            piece = SpecPiece::Span(i, j);
            i = j;
        } else if let Some(byte) = (i + 1 < n).then(|| spec_control(control[i + 1])).flatten() {
            piece = SpecPiece::Control(byte);
            i += 2;
        } else {
            let limit = n.min(i + 75);
            let mut k = i + 1;
            while k < limit
                && control[k] != b'%'
                && !spec_conversion(control[k])
                && (control[k].is_ascii_digit() || control[k] == b'.' || control[k] == b'-')
            {
                k += 1;
            }
            if k < limit && spec_conversion(control[k]) {
                match spec_modifiers(&control[i + 1..k]) {
                    Some(Ok(_)) => piece = SpecPiece::Directive(control[k], i + 1, k),
                    Some(Err(())) => {
                        out.error = Some((TOO_LARGE, i, k + 1));
                        return out;
                    }
                    None => {
                        out.error = Some((MALFORMED, i, k + 1));
                        return out;
                    }
                }
                i = k + 1;
            } else if k < limit && control[k] != b'%' {
                out.error = Some((INVALID_FLAG, i, k + 1));
                return out;
            } else {
                piece = SpecPiece::Span(i, k);
                i = k;
            }
        }
        out.pieces[out.count] = piece;
        out.count += 1;
    }
    out
}

/// The conversion a letter names, per the `Conversion` doc order.
fn spec_conversion_kind(byte: u8) -> Conversion {
    match byte {
        b'd' => Conversion::Decimal,
        b'o' => Conversion::Octal,
        b'x' => Conversion::Hex,
        b'u' => Conversion::Unsigned,
        b'c' => Conversion::Character,
        b's' => Conversion::Lexeme,
        b'e' => Conversion::Scientific,
        b'f' => Conversion::Fixed,
        _ => Conversion::General,
    }
}

/// `String::from_utf8_lossy` of a directive that ends at the first byte
/// that is not a modifier, as the reference expects it: the bytes before
/// it, then that byte if ASCII, else U+FFFD (it is then a UTF-8 lead byte
/// cut from its character).
fn check_lossy_directive(got: &[u8], control: &[u8], start: usize, end: usize) {
    let last = control[end - 1];
    let tail: &[u8] = if last < 0x80 {
        &[last]
    } else {
        "\u{fffd}".as_bytes()
    };
    let head = end - 1 - start;
    assert!(got.len() == head + tail.len());
    assert!(bytes_eq::<MAX_CONTROL>(
        &got[..head],
        &control[start..end - 1]
    ));
    assert!(bytes_eq::<3>(&got[head..], tail));
}

/// `parse(control)` against `spec_parse`. Returns the number of pieces, or
/// 10 + the error kind, for covers.
fn check_parse(control: &str) -> usize {
    let bytes = control.as_bytes();
    let expected = spec_parse(bytes);
    match (parse(control), expected.error) {
        (Ok(pieces), None) => {
            assert!(pieces.len() == expected.count);
            let mut p = 0;
            while p < MAX_CONTROL {
                if p < pieces.len() {
                    match (&pieces[p], expected.pieces[p]) {
                        (Piece::Text(text), SpecPiece::Span(a, b)) => {
                            assert!(bytes_eq::<MAX_CONTROL>(text.as_bytes(), &bytes[a..b]));
                        }
                        (Piece::Text(text), SpecPiece::Control(byte)) => {
                            assert!(bytes_eq::<1>(text.as_bytes(), &[byte]));
                        }
                        (Piece::Directive(kind, spec), SpecPiece::Directive(letter, a, b)) => {
                            assert!(*kind == spec_conversion_kind(letter));
                            assert!(spec_modifiers(&bytes[a..b]) == Some(Ok(*spec)));
                        }
                        _ => panic!("piece differs from the reference"),
                    }
                }
                p += 1;
            }
            pieces.len()
        }
        (Err(FormatError::InvalidFlag { directive }), Some((INVALID_FLAG, a, b))) => {
            check_lossy_directive(directive.as_bytes(), bytes, a, b);
            10 + usize::from(INVALID_FLAG)
        }
        (Err(FormatError::Malformed { directive }), Some((MALFORMED, a, b))) => {
            assert!(bytes_eq::<MAX_CONTROL>(directive.as_bytes(), &bytes[a..b]));
            10 + usize::from(MALFORMED)
        }
        (Err(FormatError::FieldTooLarge { directive }), Some((TOO_LARGE, a, b))) => {
            assert!(bytes_eq::<MAX_CONTROL>(directive.as_bytes(), &bytes[a..b]));
            10 + usize::from(TOO_LARGE)
        }
        _ => panic!("parse differs from the reference"),
    }
}

/// `parse` of every ASCII control string of exactly `N` bytes (all 128
/// ASCII values, NUL included, at every position).
fn check_parse_ascii<const N: usize>() -> ([u8; N], usize) {
    let bytes: [u8; N] = kani::any();
    let mut i = 0;
    while i < N {
        kani::assume(bytes[i] < 0x80);
        i += 1;
    }
    let control = ascii_string(&bytes);
    (bytes, check_parse(&control))
}

/// `parse` agrees with the reference on every ASCII control string of 1
/// byte.
#[kani::proof]
#[kani::unwind(6)]
#[kani::solver(kissat)]
fn parse_matches_reference_ascii_len1() {
    let (bytes, result) = check_parse_ascii::<1>();
    kani::cover!(result == 1 && bytes[0] == b'%');
    kani::cover!(result == 0 && bytes[0] == 0);
    kani::cover!(result == 1 && bytes[0] == b'a');
}

/// Stub for `String::from_utf8_lossy` in the ASCII `parse` harnesses (its
/// only call is `parse`'s `InvalidFlag` report): fails the harness unless
/// every byte is ASCII, on which `from_utf8_lossy` is the identity, and
/// returns the same text. Core's `Utf8Chunks` loop over symbolic bytes
/// dominated the formula without it.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_from_utf8_lossy_ascii(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let mut i = 0;
    while i < bytes.len() {
        kani::assert(bytes[i] < 0x80, "from_utf8_lossy on non-ASCII bytes");
        i += 1;
    }
    std::borrow::Cow::Owned(ascii_string(bytes))
}

/// `parse` agrees with the reference on every ASCII control string of 2
/// bytes (stubbed: `memchr`, and `from_utf8_lossy` on ASCII; see the
/// module doc). Without the stubs it ran out of memory after 381 s.
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(5)]
#[kani::solver(kissat)]
#[kani::stub(core::slice::memchr::memchr, stub_memchr)]
#[kani::stub(std::string::String::from_utf8_lossy, stub_from_utf8_lossy_ascii)]
fn parse_matches_reference_ascii_len2() {
    let (bytes, result) = check_parse_ascii::<2>();
    kani::cover!(result == 1 && bytes == *b"%d");
    kani::cover!(result == 1 && bytes == *b"%n");
    kani::cover!(result == 2 && bytes == *b"a%");
    kani::cover!(result == 0 && bytes[0] == 0);
    kani::cover!(result == 10 && bytes == *b"%q");
}

/// `parse` agrees with the reference on every ASCII control string of 3
/// bytes (stubbed as for 2 bytes).
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(5)]
#[kani::solver(kissat)]
#[kani::stub(core::slice::memchr::memchr, stub_memchr)]
#[kani::stub(std::string::String::from_utf8_lossy, stub_from_utf8_lossy_ascii)]
fn parse_matches_reference_ascii_len3() {
    let (bytes, result) = check_parse_ascii::<3>();
    kani::cover!(result == 1 && bytes == *b"%5d");
    kani::cover!(result == 1 && bytes == *b"%..");
    kani::cover!(result == 2 && bytes == *b"%%x");
    kani::cover!(result == 2 && bytes == *b"a%t");
    kani::cover!(result == 1 && bytes == *b"ab\0");
    kani::cover!(result == 10 && bytes == *b"%-q");
}

/// `parse` agrees with the reference on chosen control strings of up to 4
/// bytes, one per case of the grammar: text runs, each `%` control, a
/// `%` control after text, directives with flags, width and precision, a
/// literal incomplete directive at the end and before `%`, the NUL cut,
/// `InvalidFlag` on ASCII and on a UTF-8 lead byte (reported as U+FFFD),
/// and `Malformed` for misordered modifiers. Returns are piece counts or
/// 10 + the error kind.
#[kani::proof]
#[kani::unwind(8)]
fn parse_matches_reference_chosen() {
    assert!(check_parse("") == 0);
    assert!(check_parse("ab") == 1);
    assert!(check_parse("a%nb") == 3);
    assert!(check_parse("%r%t") == 2);
    assert!(check_parse("%v%%") == 2);
    assert!(check_parse("%-5x") == 1);
    assert!(check_parse("%0.f") == 1);
    assert!(check_parse("%.2g") == 1);
    assert!(check_parse("%5") == 1);
    assert!(check_parse("%5%d") == 2);
    assert!(check_parse("ab\0%") == 1);
    assert!(check_parse("\0%q") == 0);
    assert!(check_parse("%5q") == 10);
    assert!(check_parse("%é") == 10);
    assert!(check_parse("a%-z") == 10);
    assert!(check_parse("%5-d") == 11);
    assert!(check_parse("%..e") == 11);
    assert!(check_parse("%c%s") == 2);
    assert!(check_parse("%o%u") == 2);
    assert!(check_parse("%d%e") == 2);
}

/// `parse` at the `MAX_FIELD` (4096) limit, on chosen control strings:
/// widths and precisions of 4096 are accepted (also after flags written
/// with leading zeros); 4097 is `FieldTooLarge`, reporting the directive.
/// (Strings of 16 bytes or more go through `memchr`'s alignment-dependent
/// loop and ran out of memory; see the module doc.)
#[kani::proof]
#[kani::unwind(12)]
fn parse_field_limits_concrete() {
    let spec = |left: bool, zero: bool, width: usize, precision: Option<usize>| Spec {
        left,
        zero,
        width,
        precision,
    };
    let directive = |conversion: Conversion, spec: Spec| [Piece::Directive(conversion, spec)];
    assert!(
        parse("%4096d").unwrap() == directive(Conversion::Decimal, spec(false, false, 4096, None))
    );
    assert!(
        parse("%.4096f").unwrap()
            == directive(Conversion::Fixed, spec(false, false, 0, Some(4096)))
    );
    assert!(
        parse("%-004096s").unwrap() == directive(Conversion::Lexeme, spec(true, true, 4096, None))
    );
    for control in ["%4097d", "%.4097e", "%1.99999g"] {
        let Err(FormatError::FieldTooLarge { directive }) = parse(control) else {
            panic!("not FieldTooLarge");
        };
        assert!(directive == control);
    }
}

/// `parse_spec` of a width that overflows `usize` is `FieldTooLarge`
/// (the digits parse as `usize::MAX`), reporting the directive.
#[kani::proof]
#[kani::unwind(30)]
fn parse_spec_width_overflow_concrete() {
    let result = parse_spec("99999999999999999999999", "%99999999999999999999999x");
    let Err(FormatError::FieldTooLarge { directive }) = result else {
        panic!("not FieldTooLarge");
    };
    assert!(directive == "%99999999999999999999999x");
}

// ---------------------------------------------------------------------------
// Integer conversions: an independent reference from C `printf` semantics
// (C11 7.21.6.1): the canonical base-10/8/16 digits of the magnitude (no
// leading zeros; none at all for zero with precision 0), at least
// `precision` digits by left zero-padding, a `-` for negative `%d`, then
// padding to `width`: on the right with `-`, else with zeros after the
// sign when `0` is given without a precision, else with spaces on the left.
// ---------------------------------------------------------------------------

/// Largest output the integer harnesses produce (sign + 22 octal digits).
const MAX_INT_OUT: usize = 24;

/// Largest width and precision in the integer harnesses.
const MAX_INT_FIELD: usize = 3;

/// Number of base-`radix` digits of `magnitude` (at least one).
fn spec_digit_count(magnitude: u64, radix: u64) -> usize {
    let mut count = 1;
    let mut power = u128::from(radix);
    let mut k = 0;
    while k < 22 {
        if u128::from(magnitude) >= power {
            count += 1;
        }
        power *= u128::from(radix);
        k += 1;
    }
    count
}

/// Checks one `render_integer` output against the C semantics above.
fn check_integer_output(out: &[u8], conversion: Conversion, value: i64, spec: Spec) {
    let radix: u64 = match conversion {
        Conversion::Octal => 8,
        Conversion::Hex => 16,
        _ => 10,
    };
    let negative = conversion == Conversion::Decimal && value < 0;
    // `%d` prints |value|; `%o %x %u` print the 64-bit two's complement.
    let magnitude: u64 = if negative {
        u64::try_from(-i128::from(value)).unwrap()
    } else {
        value as u64
    };
    let digits = if magnitude == 0 && spec.precision == Some(0) {
        0
    } else {
        spec_digit_count(magnitude, radix)
    };
    let zeros = spec.precision.unwrap_or(0).saturating_sub(digits);
    let body = usize::from(negative) + zeros + digits;
    let pad = spec.width.saturating_sub(body);
    let (lead, fill, trail) = if spec.left {
        (0, 0, pad)
    } else if spec.zero && spec.precision.is_none() {
        (0, pad, 0)
    } else {
        (pad, 0, 0)
    };
    assert_eq!(out.len(), lead + body + fill + trail);
    let sign_end = lead + usize::from(negative);
    let zeros_end = sign_end + fill + zeros;
    let digits_end = zeros_end + digits;
    let mut parsed: u128 = 0;
    let mut i = 0;
    while i < MAX_INT_OUT {
        if i < out.len() {
            let byte = out[i];
            if i < lead {
                assert_eq!(byte, b' ');
            } else if i < sign_end {
                assert_eq!(byte, b'-');
            } else if i < zeros_end {
                assert_eq!(byte, b'0');
            } else if i < digits_end {
                let digit = match byte {
                    b'0'..=b'9' => byte - b'0',
                    b'a'..=b'f' => byte - b'a' + 10,
                    _ => panic!("not a digit"),
                };
                assert!(u64::from(digit) < radix);
                // No leading zero, except the single digit of zero.
                assert!(i > zeros_end || digit != 0 || magnitude == 0);
                parsed = parsed * u128::from(radix) + u128::from(digit);
            } else {
                assert_eq!(byte, b' ');
            }
        }
        i += 1;
    }
    assert_eq!(parsed, u128::from(magnitude));
}

/// `render_integer` for `conversion`, every `i64`, both flags, width
/// 0..=3 and precision none or 0..=3. Returns (value, spec, output length)
/// for covers.
fn check_render_integer(conversion: Conversion) -> (i64, Spec, usize) {
    let value: i64 = kani::any();
    let spec = Spec {
        left: kani::any(),
        zero: kani::any(),
        width: kani::any_where(|w: &usize| *w <= MAX_INT_FIELD),
        precision: if kani::any() {
            Some(kani::any_where(|p: &usize| *p <= MAX_INT_FIELD))
        } else {
            None
        },
    };
    let mut out = String::new();
    render_integer(&mut out, conversion, value, spec);
    check_integer_output(out.as_bytes(), conversion, value, spec);
    (value, spec, out.len())
}

/// `%d` agrees with the C reference.
#[kani::proof]
#[kani::unwind(25)]
#[kani::solver(kissat)]
fn render_integer_decimal_matches_c() {
    let (value, spec, len) = check_render_integer(Conversion::Decimal);
    kani::cover!(value == i64::MIN && len == 20);
    kani::cover!(
        value < 0 && value > -10 && spec.zero && !spec.left && spec.precision.is_none() && len == 3
    );
    kani::cover!(value == 0 && spec.precision == Some(0) && spec.width == 0 && len == 0);
    kani::cover!(value > 0 && value < 10 && spec.left && spec.width == 3 && len == 3);
    kani::cover!(value > 0 && value < 10 && spec.precision == Some(2) && spec.width == 3);
}

/// `%u` agrees with the C reference.
#[kani::proof]
#[kani::unwind(25)]
#[kani::solver(kissat)]
fn render_integer_unsigned_matches_c() {
    let (value, spec, len) = check_render_integer(Conversion::Unsigned);
    kani::cover!(value == -1 && len == 20);
    kani::cover!(value == 7 && spec.zero && spec.width == 3 && spec.precision.is_none());
}

/// `%o` agrees with the C reference.
#[kani::proof]
#[kani::unwind(25)]
#[kani::solver(kissat)]
fn render_integer_octal_matches_c() {
    let (value, spec, len) = check_render_integer(Conversion::Octal);
    kani::cover!(value == -1 && len == 22);
    kani::cover!(value == 7 && spec.zero && spec.width == 3 && spec.precision.is_none());
}

/// `%x` agrees with the C reference.
#[kani::proof]
#[kani::unwind(25)]
#[kani::solver(kissat)]
fn render_integer_hex_matches_c() {
    let (value, spec, len) = check_render_integer(Conversion::Hex);
    kani::cover!(value == -1 && len == 16);
    kani::cover!(value == 0xa && spec.precision == Some(3) && len == 3);
}

// ---------------------------------------------------------------------------
// Floats. Finite non-zero values go through core's float formatting
// (Grisu with a Dragon fallback), which is intractable here; these
// harnesses cover the non-finite values and signed zero, whose expected
// spellings come from C `printf` (glibc) and, for NaN signs, the accepted
// difference documented at formatting.rs:248-250 and docs/compatibility.md.
// ---------------------------------------------------------------------------

/// Largest output in the float harnesses.
const MAX_FLOAT_OUT: usize = 16;

/// A spelling held in a fixed buffer.
struct Expected {
    bytes: [u8; MAX_FLOAT_OUT],
    len: usize,
}

impl Expected {
    fn new() -> Self {
        Self {
            bytes: [0; MAX_FLOAT_OUT],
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

    fn push_n(&mut self, byte: u8, count: usize) {
        let mut i = 0;
        while i < count {
            self.push(byte);
            i += 1;
        }
    }

    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// The C `printf` spelling of `sign` + `body`, padded to `spec.width`:
/// with `-` on the right; with `0` (finite values only) by zeros after the
/// sign; otherwise by spaces on the left.
fn spec_padded(negative: bool, body: &[u8], finite: bool, spec: Spec) -> Expected {
    let mut out = Expected::new();
    let content = usize::from(negative) + body.len();
    let pad = spec.width.saturating_sub(content);
    let zero_fill = finite && spec.zero && !spec.left;
    if !spec.left && !zero_fill {
        out.push_n(b' ', pad);
    }
    if negative {
        out.push(b'-');
    }
    if zero_fill {
        out.push_n(b'0', pad);
    }
    out.push_all(body);
    if spec.left {
        out.push_n(b' ', pad);
    }
    out
}

/// A symbolic spec with width <= 4 and precision none or <= 2.
fn any_float_spec() -> Spec {
    Spec {
        left: kani::any(),
        zero: kani::any(),
        width: kani::any_where(|w: &usize| *w <= 4),
        precision: if kani::any() {
            Some(kani::any_where(|p: &usize| *p <= 2))
        } else {
            None
        },
    }
}

/// One of `%f %e %g`.
fn any_float_conversion() -> Conversion {
    match kani::any::<u8>() % 3 {
        0 => Conversion::Fixed,
        1 => Conversion::Scientific,
        _ => Conversion::General,
    }
}

/// `render_float` of a non-finite value: `inf`, `-inf` or `nan` (never
/// signed), precision ignored, the `0` flag ignored.
fn check_non_finite(value: f64) -> (Spec, usize) {
    let spec = any_float_spec();
    let conversion = any_float_conversion();
    let mut out = String::new();
    render_float(&mut out, value, conversion, spec);
    let nan = value.to_bits() & 0x7fff_ffff_ffff_ffff > 0x7ff0_0000_0000_0000;
    let negative = !nan && value.to_bits() >> 63 == 1;
    let body: &[u8] = if nan { b"nan" } else { b"inf" };
    let expected = spec_padded(negative, body, false, spec);
    assert!(bytes_eq::<6>(out.as_bytes(), expected.as_slice()));
    (spec, out.len())
}

/// One harness per value (iterating over an array of values would make
/// them symbolic to Kani and pull in core's float formatting).
macro_rules! non_finite_harness {
    ($($name:ident: $bits:expr;)+) => {
        $(
            /// `render_float` of this non-finite value for every
            /// conversion and every spec with width <= 4 and precision
            /// none or <= 2.
            #[kani::proof]
            #[kani::unwind(8)]
            #[kani::solver(kissat)]
            fn $name() {
                let value = f64::from_bits($bits);
                let (spec, len) = check_non_finite(value);
                kani::cover!(spec.zero && !spec.left && spec.width == 4 && len == 4);
                kani::cover!(spec.left && spec.width == 4 && len == 4);
                kani::cover!(spec.width == 2 && len >= 3);
            }
        )+
    };
}

non_finite_harness! {
    render_float_inf_matches_c: 0x7ff0_0000_0000_0000;
    render_float_neg_inf_matches_c: 0xfff0_0000_0000_0000;
    render_float_nan_matches_c: 0x7ff8_0000_0000_0000;
    render_float_neg_nan_matches_c: 0xfff8_0000_0000_0000;
}

/// `render_float` of `0.0` and `-0.0`: `%.pf` is `0` or `0.` and `p`
/// zeros, `%.pe` adds `e+00`, `%g` is `0`; the default precision is 6; the
/// sign of `-0.0` is printed and the `0` flag fills after it.
fn check_zero(value: f64) -> (Conversion, Spec, usize) {
    let spec = any_float_spec();
    let conversion = any_float_conversion();
    let mut out = String::new();
    render_float(&mut out, value, conversion, spec);
    let precision = spec.precision.unwrap_or(6);
    let mut body = Expected::new();
    body.push(b'0');
    if conversion != Conversion::General && precision > 0 {
        body.push(b'.');
        body.push_n(b'0', precision);
    }
    if conversion == Conversion::Scientific {
        body.push_all(b"e+00");
    }
    let negative = value.to_bits() >> 63 == 1;
    let expected = spec_padded(negative, body.as_slice(), true, spec);
    assert!(bytes_eq::<13>(out.as_bytes(), expected.as_slice()));
    (conversion, spec, out.len())
}

/// `render_float` of `0.0` for every conversion and every spec with width
/// <= 4 and precision none or <= 2.
#[kani::proof]
#[kani::unwind(15)]
#[kani::solver(kissat)]
fn render_float_zero_matches_c() {
    let (conversion, spec, len) = check_zero(0.0);
    kani::cover!(conversion == Conversion::Scientific && spec.precision.is_none() && len == 12);
    kani::cover!(
        conversion == Conversion::Fixed
            && spec.zero
            && spec.width == 4
            && spec.precision == Some(1)
    );
    kani::cover!(conversion == Conversion::General && spec.width == 3 && len == 3);
}

/// `render_float` of `-0.0` for every conversion and every spec with width
/// <= 4 and precision none or <= 2.
#[kani::proof]
#[kani::unwind(15)]
#[kani::solver(kissat)]
fn render_float_neg_zero_matches_c() {
    let (conversion, spec, len) = check_zero(-0.0);
    kani::cover!(conversion == Conversion::General && spec.zero && spec.width == 4 && len == 4);
    kani::cover!(conversion == Conversion::Fixed && spec.precision == Some(0) && len == 2);
    kani::cover!(conversion == Conversion::Scientific && spec.precision.is_none() && len == 13);
}

/// `append_clips_float` of `value` after `x.e `, compared with `expected`.
fn check_clips_float(value: f64, expected: &str) {
    let mut out = String::from("x.e ");
    append_clips_float(value, &mut out);
    assert!(bytes_eq::<10>(out.as_bytes(), expected.as_bytes()));
}

/// `append_clips_float` (CLIPS `%.15g` plus `.0` when the text has no `.`
/// or `e`) of the non-finite values, appended after text that already
/// holds `.` and `e`: only the appended part decides. Call by call:
/// iterating over an array of floats would make them symbolic to Kani and
/// pull in core's float formatting.
#[kani::proof]
#[kani::unwind(12)]
fn append_clips_float_non_finite() {
    check_clips_float(f64::INFINITY, "x.e inf.0");
    check_clips_float(f64::NEG_INFINITY, "x.e -inf.0");
    check_clips_float(f64::NAN, "x.e nan.0");
    check_clips_float(f64::from_bits(0xfff8_0000_0000_0001), "x.e nan.0");
}

/// `append_clips_float` of `0.0` and `-0.0` after text holding `.` and
/// `e`: `0.0` and `-0.0`.
#[kani::proof]
#[kani::unwind(20)]
fn append_clips_float_zero() {
    check_clips_float(0.0, "x.e 0.0");
    check_clips_float(-0.0, "x.e -0.0");
}

/// `c_exponent`, the rewrite of Rust's `LowerExp` exponent into C's
/// (`e`, a sign, at least two digits; C11 7.21.6.1 `e` conversion), on
/// chosen spellings: one- to three-digit exponents of both signs, the
/// subnormal and largest exponents, and a mantissa without a point.
#[kani::proof]
#[kani::unwind(24)]
fn c_exponent_matches_c_concrete() {
    assert!(c_exponent("1.5e3") == "1.5e+03");
    assert!(c_exponent("1e0") == "1e+00");
    assert!(c_exponent("1e-5") == "1e-05");
    assert!(c_exponent("9.99e15") == "9.99e+15");
    assert!(c_exponent("2.5e-100") == "2.5e-100");
    assert!(c_exponent("4.94065645841247e-324") == "4.94065645841247e-324");
    assert!(c_exponent("1.79769313486232e308") == "1.79769313486232e+308");
}

// ---------------------------------------------------------------------------
// `%s` and `%c`.
// ---------------------------------------------------------------------------

/// `render_lexeme` of every UTF-8 text of 3 bytes: the text up to its first
/// NUL, cut to `precision` bytes, padded to `width` bytes (by the bytes
/// used, as C counts); a cut inside a multi-byte character leaves U+FFFD
/// for its kept bytes.
#[kani::proof]
#[kani::unwind(10)]
#[kani::solver(kissat)]
fn render_lexeme_matches_c() {
    let bytes: [u8; 3] = kani::any();
    let text = core::str::from_utf8(&bytes);
    kani::assume(text.is_ok());
    let text = text.unwrap();
    let spec = Spec {
        left: kani::any(),
        zero: kani::any(),
        width: kani::any_where(|w: &usize| *w <= 4),
        precision: if kani::any() {
            Some(kani::any_where(|p: &usize| *p <= 3))
        } else {
            None
        },
    };
    let mut out = String::new();
    render_lexeme(&mut out, text, spec);

    let mut nul = 3;
    let mut i = 3;
    while i > 0 {
        i -= 1;
        if bytes[i] == 0 {
            nul = i;
        }
    }
    let used = spec.precision.map_or(nul, |p| p.min(nul));
    // The kept bytes end inside a character when the next byte continues it.
    let cut = used < nul && (0x80..=0xbf).contains(&bytes[used]);
    let mut body = Expected::new();
    if cut {
        let mut start = used;
        while start > 0 && (0x80..=0xbf).contains(&bytes[start]) {
            start -= 1;
        }
        body.push_all(&bytes[..start]);
        body.push_all("\u{fffd}".as_bytes());
    } else {
        body.push_all(&bytes[..used]);
    }
    let pad = spec.width.saturating_sub(used);
    let mut expected = Expected::new();
    if !spec.left {
        expected.push_n(b' ', pad);
    }
    expected.push_all(body.as_slice());
    if spec.left {
        expected.push_n(b' ', pad);
    }
    assert!(bytes_eq::<8>(out.as_bytes(), expected.as_slice()));
    kani::cover!(cut && spec.width == 4);
    kani::cover!(nul == 1 && spec.width == 3 && !spec.left);
    kani::cover!(!cut && used == 3 && bytes[0] >= 0xe0);
}

/// `render_character` of `byte` with width `width`: the byte (U+FFFD for
/// >= 128) padded to the width; for NUL, only right-aligned padding
/// survives. Returns the output length.
fn check_character(byte: u8, width: usize, left: bool) -> usize {
    let spec = Spec {
        left,
        zero: kani::any(),
        width,
        precision: if kani::any() { Some(kani::any()) } else { None },
    };
    let mut out = String::new();
    render_character(&mut out, byte, spec);
    let pad = width.saturating_sub(1);
    let mut expected = Expected::new();
    if !left {
        expected.push_n(b' ', pad);
    }
    if byte != 0 {
        if byte < 0x80 {
            expected.push(byte);
        } else {
            expected.push_all("\u{fffd}".as_bytes());
        }
        if left {
            expected.push_n(b' ', pad);
        }
    }
    assert!(bytes_eq::<5>(out.as_bytes(), expected.as_slice()));
    out.len()
}

/// `render_character` of every byte, both alignments, any precision and
/// zero flag, at widths 0 and 3 (a symbolic width ran out of memory with
/// every solver tried).
#[kani::proof]
#[kani::unwind(7)]
fn render_character_matches_c() {
    let byte: u8 = kani::any();
    let left: bool = kani::any();
    let narrow = check_character(byte, 0, left);
    let wide = check_character(byte, 3, left);
    kani::cover!(byte == 0 && left && wide == 0);
    kani::cover!(byte == 0 && !left && wide == 2);
    kani::cover!(byte == 200 && left && wide == 5 && narrow == 3);
    kani::cover!(byte == b'A' && narrow == 1);
}

// ---------------------------------------------------------------------------
// Long control strings (`cfg(kani_stubbing)`, run with `-Z stubbing`; see
// the module doc).
// ---------------------------------------------------------------------------

/// Stub for `core::slice::memchr::memchr` (used by `str::split` on a
/// `char`): the first index of `x` in `text`, by a plain scan. Core's
/// version reads words at an alignment Kani treats as unknown, which made
/// the 75-byte control strings below run out of memory.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_memchr(x: u8, text: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i < text.len() {
        if text[i] == x {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// The 75-byte directive window (`DIRECTIVE_CAPACITY`: CLIPS copies at
/// most 75 bytes of a directive, `%` included): a conversion letter at
/// offset 74 completes the directive (`%` and 73 zero flags), one at
/// offset 75 is beyond the window, so the 75 bytes before it are literal
/// text and the letter starts a new text piece.
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(80)]
#[kani::stub(core::slice::memchr::memchr, stub_memchr)]
fn parse_directive_window_concrete() {
    let zeros = "0".repeat(73);
    let inside = format!("%{zeros}d");
    assert!(inside.len() == 75);
    let pieces = parse(&inside).unwrap();
    assert!(
        pieces
            == [Piece::Directive(
                Conversion::Decimal,
                Spec {
                    left: false,
                    zero: true,
                    width: 0,
                    precision: None,
                },
            )]
    );
    let outside = format!("%0{zeros}d");
    assert!(outside.len() == 76);
    let pieces = parse(&outside).unwrap();
    assert!(pieces == [Piece::Text(&outside[..75]), Piece::Text("d")]);
}
