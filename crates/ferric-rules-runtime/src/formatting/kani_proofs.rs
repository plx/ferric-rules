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
//! - `parse_directive_window_concrete`: a conversion 74 bytes after `%`
//!   ends a directive and one byte later the directive is literal text
//!   (CLIPS's 75-byte directive buffer).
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
//!
//! The run status of each harness is in the verification report; some of
//! the harnesses above did not finish on the 7 GB machine used.
//!
//! Gaps:
//!
//! - `parse` itself is checked only on the concrete window inputs. A
//!   reference parse compared on every ASCII control string ran out of
//!   memory in symbolic execution at 3 and even 2 bytes (the `InvalidFlag`
//!   path's `from_utf8_lossy` over a symbolic span, and `str::split`'s
//!   alignment-dependent `memchr`, dominate); `parse_spec` on 4-byte
//!   modifiers (needed to cross 4096) did not finish in 20 minutes, and on
//!   chosen 4- to 21-byte modifiers ran out of memory. So text splitting,
//!   `%n %r %t %v %%`, the NUL cut, `InvalidFlag` and `FieldTooLarge` are
//!   unverified here (they are unit-tested in formatting.rs).
//! - Finite non-zero floats. `render_float` and `append_clips_float` format
//!   them with core's float formatting (Grisu with a Dragon bignum
//!   fallback), and Kani does not get through it even for one concrete
//!   value: `append_clips_float(0.1)` was still in symbolic execution of
//!   the Dragon fallback after 11.5 minutes and was abandoned. So the
//!   1e15/1e16 and 1e-5 boundaries, subnormals and integral values are
//!   unverified here (they are unit-tested in formatting.rs), and the
//!   `general` rounding and notation choice is checked only through zero.
//! - `c_exponent` (Rust's `1.5e3` to C's `1.5e+03`) has no harness of its
//!   own: one over every 3-byte mantissa and every exponent -400..=400 ran
//!   out of memory after 13 minutes.
//! - Widths and precisions are far below `MAX_FIELD`; strings are 3 bytes.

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

/// `parse_spec` of every modifier string of 3 bytes over `0-9 . -` (every
/// flag combination and misordering) agrees with the declarative reading
/// of the documented `[-0]*digits[.digits]` grammar.
#[kani::proof]
#[kani::unwind(6)]
#[kani::solver(kissat)]
fn parse_spec_matches_reference_len3() {
    let mut bytes = [0u8; 3];
    let mut i = 0;
    while i < 3 {
        bytes[i] = kani::any_where(|b: &u8| b.is_ascii_digit() || *b == b'.' || *b == b'-');
        i += 1;
    }
    let accepted = check_parse_spec(&bytes);
    kani::cover!(accepted && bytes == *b"-0.");
    kani::cover!(accepted && bytes == *b"0-5");
    kani::cover!(accepted && bytes == *b".05");
    kani::cover!(!accepted && bytes == *b"5-3");
    kani::cover!(!accepted && bytes == *b"..1");
}

/// The 75-byte directive window: a conversion 74 bytes after `%` ends a
/// directive; one byte later the directive is literal text, as is an
/// incomplete directive at the end. Over-long digit strings are too large.
#[kani::proof]
#[kani::unwind(80)]
fn parse_directive_window_concrete() {
    // `%`, 73 `-`, `d`: the conversion is the 74th byte after `%`.
    let at_limit = "%-------------------------------------------------------------------------d";
    let pieces = parse(at_limit).unwrap();
    assert!(pieces.len() == 1);
    let left = Spec {
        left: true,
        ..Spec::default()
    };
    assert!(pieces[0] == Piece::Directive(Conversion::Decimal, left));
    // `%`, 74 `-`, `d`: the window closes before the conversion.
    let past_limit = "%--------------------------------------------------------------------------d";
    let pieces = parse(past_limit).unwrap();
    assert!(pieces.len() == 2);
    assert!(matches!(pieces[0], Piece::Text(text) if text.len() == 75));
    assert!(matches!(pieces[1], Piece::Text("d")));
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

/// `append_clips_float` of `0.0` after text holding `.` and `e`: `0.0`.
#[kani::proof]
#[kani::unwind(20)]
fn append_clips_float_zero() {
    check_clips_float(0.0, "x.e 0.0");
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
