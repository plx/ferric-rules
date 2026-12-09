//! Kani proof harnesses for `formatting`: the CLIPS 6.30 `format`
//! control-string grammar, its C `printf` conversions, and CLIPS's `%.15g`
//! float spelling.
//!
//! The references are written in this file from the documentation, not
//! from the production code: the modifier grammar from the doc comments of
//! `FormatError` and docs/compatibility.md (`format`), as a declarative
//! check of the `[-0]*digits[.digits]` order; whole control strings from
//! the doc comments of `parse`, `Piece`, `FormatError` and
//! `DIRECTIVE_CAPACITY` (see the section comment above `spec_parse`); the
//! conversions from C11 7.21.6.1 (`printf`), checked structurally (padding,
//! sign, zero fill, canonical digits read back as a number) rather than by
//! building the expected text the way production does.
//!
//! What is proved, on the production code [bounds]:
//!
//! - `parse_spec_matches_reference_len0_1`, `_len2`, `_len3`: `parse_spec`
//!   of every modifier string of at most 3 bytes over `0-9 . -` agrees with
//!   the declarative reading of the documented `[-0]*digits[.digits]`
//!   order (leading zeros are the zero flag; misordered modifiers are
//!   `Malformed`, reporting the directive).
//! - `parse_matches_reference_chosen`: `parse` agrees with the reference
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
//! - `render_float_{inf,neg_inf,nan,neg_nan}_matches_c` (NaNs with the
//!   quiet-NaN payload, both signs): each of these values, every
//!   conversion, both flags, each width 0..=4 and precision none or <= 2:
//!   `inf`/`-inf`/`nan` (a NaN is never signed: the documented accepted
//!   difference, formatting.rs:248-250), padded with spaces only.
//! - `append_clips_float_non_finite`: `inf.0`, `-inf.0` and `nan.0` (both
//!   NaN signs), appended after text that already contains `.` and `e`
//!   (only the appended part decides the `.0`).
//! - `render_character_matches_c`: every byte, both alignments, any zero
//!   flag and precision, at widths 0 and 3: the byte (U+FFFD for >= 128),
//!   padded; for NUL only right-aligned padding survives.
//!
//! Stubbed harnesses (compiled only with `--cfg kani_stubbing`, run with
//! `-Z stubbing`, as for field_scanner's proofs; not part of `just
//! verify-kani`):
//!
//! - `parse_directive_window_concrete`: the 75-byte directive window
//!   (`DIRECTIVE_CAPACITY`): a conversion letter at offset 74 completes the
//!   directive, one at offset 75 leaves the 75 bytes before it as literal
//!   text [two concrete 75- and 76-byte strings]. The stub replaces core's
//!   `core::slice::memchr::memchr` (behind `str::split`) by a plain scan
//!   (trusted: `memchr` returns the first index of its byte); core's
//!   version reads words at an alignment Kani treats as unknown.
//! - `append_clips_float_point_zero_{short_texts,three_characters,
//!   typical_spellings}`: `append_clips_float`'s own rule, with the
//!   production `render_float` replaced by a stub that asserts it is
//!   called as `%.15g` (`General`, precision 15, no flags, width 0) and
//!   writes a text the harness chooses: the output is that text, once,
//!   followed by `.0` exactly when it has neither `.` nor `e`, and only
//!   the appended part of the output decides [every text of at most 3
//!   characters over `. e 1`, and 10 typical `%.15g` spellings such as
//!   `1e+15`, `-0`, `inf`; all concrete]. The `%.15g` text of finite
//!   values is not covered (see the gaps).
//! - `render_lexeme_chosen`: `%s` on 9 chosen texts and specs (padding on
//!   either side, the `0` flag ignored, precision cutting bytes, a cut
//!   through `é` giving U+FFFD with padding counted from the bytes C
//!   writes, the NUL cut, the empty text), against glibc `printf` output
//!   and the documented U+FFFD difference [concrete; `memchr` stubbed as
//!   above].
//!
//! Gaps:
//!
//! - Finite non-zero floats (`%f %e %g` and CLIPS's `%.15g`, so
//!   subnormals, integral values and the 1e15/1e16 and 1e-5 notation
//!   boundaries) are not covered. Production gets their digits from core's
//!   `{:.*e}` / `{:.*}` formatting and then rewrites them with `format!`
//!   (`general`, `c_exponent`). Kani does not get through core's float
//!   formatting (Grisu with the Dragon fallback) even for one concrete
//!   value (`append_clips_float(0.1)` was still in symbolic execution after
//!   11.5 minutes in an earlier pass), and the `format!` calls on string
//!   arguments are intractable on their own: Kani resolves `fmt::write`'s
//!   `dyn Write` calls to every `Write` implementation, and the recursion
//!   through `PadAdapter` hit the unwinding bound. Measured in this pass:
//!   `c_exponent` on 7 concrete spellings (no float involved) failed after
//!   306 s (CBMC killed for memory); `append_clips_float(1.0)` with
//!   `<f64 as LowerExp>::fmt` stubbed to write the true digits
//!   `1.00000000000000e0` crashed CBMC (SIGSEGV) after 198 s; 21 chosen
//!   values in one such harness ran out of memory after 513 s even with an
//!   unlimited stack; and stubs writing arbitrary digits for every finite
//!   value ran out of memory or crashed for `%g` (519 s), `%e` (755 s) and
//!   `%.15g` (565 s), with precision <= 3 for the first two. Those
//!   harnesses were removed.
//! - Signed zero (`render_float` and `append_clips_float` of 0.0 and
//!   -0.0) is not covered: production spells it through the same
//!   `format!` paths (`general`, `c_exponent`, `{:.*}`), so the zero
//!   harnesses of the previous pass were removed with the others above.
//! - `%s` (`render_lexeme`) is covered only on the chosen concrete cases
//!   above: every 3-byte UTF-8 text with
//!   a symbolic width <= 4 and precision <= 3 ran out of memory after
//!   163 s of symbolic execution (1.5M steps), and every 2-byte text at
//!   widths 0 and 3 with precision <= 2 after 631 s (3.0M steps); the
//!   `from_utf8_lossy` and `split('\0')` calls over symbolic bytes
//!   dominate.
//! - `parse` on symbolic control strings is not covered: every ASCII
//!   string of 1 byte ran out of memory after 388 s, every one of 2 bytes
//!   after 381 s, and after 790 s in a variant that built the string char
//!   by char and stubbed `memchr` and `String::from_utf8_lossy` (behind
//!   `InvalidFlag`); `split_digits`'s char searcher, the `usize` parse and
//!   `from_utf8_lossy` over symbolic bytes dominate. Control strings are
//!   covered by the chosen strings above, and modifiers alone
//!   (`parse_spec`) symbolically up to 3 bytes. A symbolic modifier length
//!   of at most 2 ran out of memory after 68 s, so `parse_spec` lengths are
//!   concrete per harness. `FieldTooLarge` is checked only on concrete
//!   strings.
//! - Integer conversions (`render_integer`, `%d %u %o %x`) are not
//!   covered. Production formats the digits with `format!` / `to_string`
//!   and pads with `String::extend` loops, and Kani did not finish any
//!   harness on it: every `i64` with every spec of width and precision
//!   <= 3 spent 1095 s (`%d`, 2.0M steps) and 1086 s (`%x`, 2.3M steps) in
//!   symbolic execution and then ran out of memory in propositional
//!   reduction; -999..=999 with those specs (`%d`, unwind 8) ran out of
//!   memory there after 41 s of symbolic execution; three concrete values
//!   with those specs after 221 s (1.5M steps); 9 concrete values (unwind
//!   25) were abandoned after 12 minutes of symbolic execution, and so were
//!   the 64-bit extremes with two concrete specs. The C reference for these
//!   conversions (written from C11 7.21.6.1) was removed with them. A review
//!   probe with one concrete spec (`%05d`) and every value in -999..=999
//!   (unwind 8) also ran out of memory in propositional reduction, after
//!   16 s of symbolic execution (285K steps); `u64::to_string` goes through
//!   core's `_fmt_inner` there, and the padding loops have symbolic counts.
//! - Widths and precisions in the rendering harnesses are far below
//!   `MAX_FIELD`.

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

/// `parse_spec` of `modifiers` against the reference: the spec, or
/// `Malformed`, or `FieldTooLarge` for a field above 4096, each error
/// reporting the directive it was given. Returns whether it was accepted.
fn check_parse_spec(bytes: &[u8]) -> bool {
    let modifiers = core::str::from_utf8(bytes).unwrap();
    let result = parse_spec(modifiers, "%d");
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
    // Call by call: iterating over an array of strings makes them symbolic
    // to Kani (that version ran out of memory after 532 s).
    check_too_large("%4097d");
    check_too_large("%.4097e");
    check_too_large("%1.99999g");
}

/// `parse(control)` is `FieldTooLarge`, reporting the whole directive.
fn check_too_large(control: &str) {
    let Err(FormatError::FieldTooLarge { directive }) = parse(control) else {
        panic!("not FieldTooLarge");
    };
    assert!(directive == control);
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
// Floats. Finite non-zero values go through core's float formatting
// (Grisu with a Dragon fallback), which is intractable here, and so is
// signed zero (see the module doc); these harnesses cover the non-finite
// values, whose expected spellings come from C `printf` (glibc) and, for
// NaN signs, the accepted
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
/// signed), precision ignored, the `0` flag ignored, for the given width,
/// every conversion, both flags and precision none or <= 2.
fn check_non_finite(value: f64, width: usize) -> (Spec, usize) {
    let mut spec = any_float_spec();
    spec.width = width;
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
/// them symbolic to Kani and pull in core's float formatting). Widths are
/// concrete, one call each: with a symbolic width the padding loops ran
/// with symbolic counts and the runs were killed for memory (4.9 to
/// 6.3 GB).
macro_rules! non_finite_harness {
    ($($name:ident: $bits:expr;)+) => {
        $(
            /// `render_float` of this non-finite value for every
            /// conversion and every spec with width <= 4 and precision
            /// none or <= 2.
            #[kani::proof]
            #[kani::unwind(8)]
            fn $name() {
                let value = f64::from_bits($bits);
                check_non_finite(value, 0);
                check_non_finite(value, 1);
                let (spec, len) = check_non_finite(value, 2);
                kani::cover!(spec.left && len >= 3);
                check_non_finite(value, 3);
                let (spec, len) = check_non_finite(value, 4);
                kani::cover!(spec.zero && !spec.left && len == 4);
                kani::cover!(spec.left && len == 4);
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

// ---------------------------------------------------------------------------
// `%c`.
// ---------------------------------------------------------------------------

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
    // String literals: built at run time (`format!`, or `str::repeat` and
    // pushes) the text is no longer constant to Kani and the run ran out of
    // memory.
    let inside: &str = concat!(
        "%",
        "0000000000000000000000000000000000000000",
        "000000000000000000000000000000000",
        "d"
    );
    assert!(inside.len() == 75);
    let pieces = parse(inside).unwrap();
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
    let outside: &str = concat!(
        "%0",
        "0000000000000000000000000000000000000000",
        "000000000000000000000000000000000",
        "d"
    );
    assert!(outside.len() == 76);
    let pieces = parse(outside).unwrap();
    assert!(pieces == [Piece::Text(&outside[..75]), Piece::Text("d")]);
}

// ---------------------------------------------------------------------------
// `append_clips_float`'s own rule (`cfg(kani_stubbing)`): `render_float` is
// stubbed, so this covers what `append_clips_float` adds to the `%.15g`
// text, not that text (see the module doc).
// ---------------------------------------------------------------------------

/// Longest spelling the `render_float` stub writes.
#[cfg(kani_stubbing)]
const STUB_SPELLING: usize = 7;

/// The characters the `render_float` stub can write: those of C `%g`
/// spellings, including `.` and `e`, which decide the rule.
#[cfg(kani_stubbing)]
const SPELLING_CHARS: [u8; 11] = [
    b'.', b'e', b'0', b'1', b'5', b'-', b'+', b'i', b'n', b'f', b'a',
];

/// Appends `SPELLING_CHARS[selector]`.
#[cfg(kani_stubbing)]
// Called only by the stub below, which rustc does not see as reached.
#[allow(dead_code)]
fn push_spelling_char(out: &mut String, selector: u8) {
    match selector {
        0 => out.push('.'),
        1 => out.push('e'),
        2 => out.push('0'),
        3 => out.push('1'),
        4 => out.push('5'),
        5 => out.push('-'),
        6 => out.push('+'),
        7 => out.push('i'),
        8 => out.push('n'),
        9 => out.push('f'),
        _ => out.push('a'),
    }
}

/// Stub for `render_float`: checks that it is asked for CLIPS's `%.15g`
/// (`General`, precision 15, no flags, no width) and appends the text the
/// harness encoded in the value's bits (its length in the low byte, then
/// one `SPELLING_CHARS` index per byte), so the stub needs no shared state.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn stub_render_float_spelling(out: &mut String, value: f64, conversion: Conversion, spec: Spec) {
    kani::assert(
        conversion == Conversion::General,
        "append_clips_float renders with %g",
    );
    kani::assert(
        spec == Spec {
            left: false,
            zero: false,
            width: 0,
            precision: Some(15),
        },
        "append_clips_float renders with %.15g and no flags",
    );
    let raw = value.to_bits().to_le_bytes();
    let len = usize::from(raw[0]);
    let mut i = 0;
    while i < STUB_SPELLING {
        if i < len {
            push_spelling_char(out, raw[i + 1]);
        }
        i += 1;
    }
}

/// `append_clips_float` after `.e` when `render_float` writes `text`
/// (characters of `SPELLING_CHARS`, at most `STUB_SPELLING`): the result
/// is `.e`, then `text`, then `.0` exactly when `text` has neither `.` nor
/// `e`. Returns whether `.0` was expected.
#[cfg(kani_stubbing)]
fn check_point_zero_rule(text: &str) -> bool {
    let text = text.as_bytes();
    let mut encoded = [0u8; 8];
    encoded[0] = u8::try_from(text.len()).unwrap();
    let mut decided = false;
    let mut i = 0;
    while i < text.len() {
        let mut selector = 0;
        while SPELLING_CHARS[selector] != text[i] {
            selector += 1;
        }
        encoded[i + 1] = u8::try_from(selector).unwrap();
        decided |= text[i] == b'.' || text[i] == b'e';
        i += 1;
    }
    let mut out = String::from(".e");
    append_clips_float(f64::from_bits(u64::from_le_bytes(encoded)), &mut out);
    let mut expected = Expected::new();
    expected.push_all(b".e");
    expected.push_all(text);
    if !decided {
        expected.push_all(b".0");
    }
    assert!(bytes_eq::<11>(out.as_bytes(), expected.as_slice()));
    !decided
}

/// Calls `check_point_zero_rule` once per listed text (one call site
/// each, so every text stays concrete to Kani) and counts the texts that
/// get `.0`.
#[cfg(kani_stubbing)]
macro_rules! point_zero_cases {
    ($($text:expr),+ $(,)?) => {{
        let mut appended = 0;
        $( appended += usize::from(check_point_zero_rule($text)); )+
        appended
    }};
}

/// `append_clips_float` (CLIPS `FloatToString`: `%.15g`, plus `.0` when
/// that has no `.` or exponent) renders with `%.15g`, once, and appends
/// `.0` exactly when the rendered text has neither `.` nor `e`, appended
/// after `.e` so that only the rendered text decides [every text of at most
/// 2 characters over `. e 1`]. `render_float` is replaced by
/// `stub_render_float_spelling`; the `%.15g` text itself is covered only
/// for the non-finite values (`append_clips_float_non_finite`). The texts
/// are concrete, one call site each: with symbolic characters, the
/// `[char; 2]` searcher behind `str::contains` decodes UTF-8 at symbolic
/// positions, and the run ran out of memory (1.5M steps after 372 s of
/// symbolic execution, with one concrete length per call). All 50 texts of
/// the three `append_clips_float_point_zero_*` harnesses in one harness ran
/// the Kani driver out of memory.
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(12)]
#[kani::stub(crate::formatting::render_float, stub_render_float_spelling)]
fn append_clips_float_point_zero_short_texts() {
    let appended =
        point_zero_cases!("", ".", "e", "1", "..", ".e", ".1", "e.", "ee", "e1", "1.", "1e", "11",);
    // `""`, `1` and `11`.
    assert!(appended == 3);
}

/// As `append_clips_float_point_zero_short_texts`, for every text of 3
/// characters over `. e 1`.
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(12)]
#[kani::stub(crate::formatting::render_float, stub_render_float_spelling)]
fn append_clips_float_point_zero_three_characters() {
    let appended = point_zero_cases!(
        "...", "..e", "..1", ".e.", ".ee", ".e1", ".1.", ".1e", ".11", "e..", "e.e", "e.1", "ee.",
        "eee", "ee1", "e1.", "e1e", "e11", "1..", "1.e", "1.1", "1e.", "1ee", "1e1", "11.", "11e",
        "111",
    );
    // Only `111`.
    assert!(appended == 1);
}

/// As `append_clips_float_point_zero_short_texts`, for 10 typical `%.15g`
/// spellings (`0`, `-0`, `100`, `0.1`, `1e+15`, `1e-05`, `-5e+15`, `inf`,
/// `-inf`, `nan`).
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(12)]
#[kani::stub(crate::formatting::render_float, stub_render_float_spelling)]
fn append_clips_float_point_zero_typical_spellings() {
    let appended = point_zero_cases!(
        "0", "-0", "100", "0.1", "1e+15", "1e-05", "-5e+15", "inf", "-inf", "nan",
    );
    // `0`, `-0`, `100`, `inf`, `-inf` and `nan`.
    assert!(appended == 6);
}

/// `render_lexeme` of `text` with these flags, width and precision is
/// `expected`.
#[cfg(kani_stubbing)]
fn check_lexeme(
    text: &str,
    left: bool,
    zero: bool,
    width: usize,
    precision: Option<usize>,
    expected: &str,
) {
    let mut out = String::new();
    render_lexeme(
        &mut out,
        text,
        Spec {
            left,
            zero,
            width,
            precision,
        },
    );
    assert!(out == expected);
}

/// `%s` (`render_lexeme`) on chosen texts and specs, against C11
/// 7.21.6.1 with the documented differences (module doc of formatting.rs,
/// docs/compatibility.md `format`): the text ends at its first NUL; the
/// precision is the most bytes written and the width counts bytes; `-`
/// pads on the right, otherwise spaces pad on the left (the `0` flag is
/// ignored); a cut through a multi-byte character writes U+FFFD where C
/// writes the partial bytes, with padding still counted from the bytes C
/// writes. The stub replaces core's `memchr` (behind `str::split`) as in
/// `parse_directive_window_concrete`. Symbolic text is not covered (see the
/// module doc).
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(8)]
#[kani::stub(core::slice::memchr::memchr, stub_memchr)]
fn render_lexeme_chosen() {
    check_lexeme("ab", false, false, 4, None, "  ab");
    check_lexeme("ab", true, true, 4, None, "ab  ");
    check_lexeme("ab", false, true, 3, None, " ab");
    check_lexeme("abc", false, false, 0, Some(2), "ab");
    check_lexeme("abc", true, false, 1, Some(0), " ");
    check_lexeme("\u{e9}x", false, false, 3, Some(1), "  \u{fffd}");
    check_lexeme("\u{e9}x", true, false, 4, Some(2), "\u{e9}  ");
    check_lexeme("a\0b", true, false, 3, None, "a  ");
    check_lexeme("", false, false, 2, Some(0), "  ");
}
