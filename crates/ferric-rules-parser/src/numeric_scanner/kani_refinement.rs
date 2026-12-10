//! Kani refinement harnesses linking `numeric_scanner` to its Verus model (see docs/verification.md).
//!
//! The Verus model verification/verus/numeric_scanner.rs proves, for inputs
//! of any length, that its exec `scan_number` / `scan_integer` meet a
//! declarative specification of CLIPS numeric tokens. `model` below is a
//! plain-Rust transcription of that exec code, kept textually aligned with
//! it: specifications, ghost variables, proof blocks, the closure's
//! `ensures` and the `Structural` derive are removed, and
//! `parse_decimal_float` (the Verus file's one `external_body`) keeps its
//! body, which is production's numeric_scanner.rs:108-110. The harnesses run
//! the transcription and production on the same inputs, and also check
//! production directly against oracles written from the documentation.
//!
//! # What is proved (Kani's default checks and unwinding assertions)
//!
//! * `scan_number_refines_production_N`, N = 0..=5: for every input of N
//!   bytes, each byte any `u8` (digits, signs, `.`, `e`/`E`, every
//!   delimiter, control bytes, UTF-8 leading and continuation bytes and
//!   bytes that never occur in UTF-8), model `scan_number` returns exactly
//!   what production `scan_number` returns: `consumed`,
//!   `integer_overflow`, the kind, the integer value, and the float's bit
//!   pattern. Production panic and overflow freedom on these inputs follows
//!   from Kani's default checks, except inside `f64::from_str`, which is
//!   stubbed (see below): there the stub asserts that the text is in the
//!   documented `f64::from_str` grammar instead. Unwind 7.
//! * `scan_number_refines_production_representatives_7`: the same
//!   equality on every 7-byte input over one representative of each byte
//!   class (`class_representative`: `0 9 + - . e E`, space, `)`, LF, `x`,
//!   0x80, 0xc3, 0xff), long enough for a token through every phase with
//!   every optional part (`+9.9e-9`) and for a stray continuation byte
//!   after a 6-byte number. Unwind 9.
//! * `scan_number_meets_documented_spec_N`, N = 1..=5: production
//!   `scan_number` against oracles written from the documentation, not
//!   from the model: on valid UTF-8 (`str::from_utf8`) starting with an
//!   ASCII byte (the callers' domain), `consumed` is the first CLIPS
//!   delimiter (`clips_delimiter_oracle`) or the end, and the kind is
//!   INTEGER with the clamped value and overflow flag of `integer_oracle`,
//!   FLOAT (with the text's encoding, see below), or SYMBOL, as
//!   `clips_integer_text` / `clips_float_text` prescribe. Unwind 7.
//! * `scan_number_exact_boundary_N`, N = 1..=5: production on arbitrary
//!   bytes against the exact boundary of the Verus postcondition: the first
//!   CLIPS delimiter, unless the longest numeric prefix (`viable_oracle`)
//!   is followed by a UTF-8 byte that number scanning treats as a
//!   delimiter (any such byte first, a continuation byte later), where the
//!   token ends instead; and the documented kind of the consumed token.
//!   Unwind 7.
//! * `scan_integer_matches_oracle_N`, N = 20, 21: production
//!   `scan_integer`, the model's `scan_integer` and `integer_oracle` (exact
//!   `i128` value, clamped) agree on every INTEGER token of N bytes (a sign
//!   or digit, then digits: `scan_integer`'s precondition, established by
//!   `scan_number`). Covers reach both saturations, both exact limits
//!   (`-9223372036854775808`, `+9223372036854775807`) and in-range values
//!   of both signs. Unwind 22.
//! * `scan_integer_matches_oracle_up_to_21`: the same three-way agreement
//!   on every INTEGER token of 1 to 21 bytes, the length symbolic, with
//!   covers at lengths 1, 2, below 19, and at the limits for lengths 19,
//!   20 and 21. Unwind 22.
//! * `byte_classes_match_model_and_documentation`: for every byte,
//!   production `is_symbol_continuation` and `is_utf8_start` (both `pub`,
//!   and used directly by the runtime field scanner) equal their model
//!   transcriptions and the documentation oracle (`!clips_delimiter_oracle`,
//!   0xc0..=0xf7), linking the Verus postconditions of these two functions
//!   to production for all inputs.
//!
//! # The float conversion stub (`-Z stubbing`)
//!
//! Every `scan_number` harness replaces `<f64 as FromStr>::from_str` with
//! `f64_from_str_stub`, so they run with
//! `cargo kani -p ferric-rules-parser -Z stubbing --harness <name> --exact`;
//! without the flag Kani refuses to build a selected stubbed harness
//! ("Using the stub attribute requires activating the unstable `stubbing`
//! feature"). Harnesses without the attribute are unaffected: the
//! `scan_integer` and byte-class harnesses verify with the plain command
//! (and with the flag). Without the stub,
//! production `scan_number` ran out of memory in CBMC's propositional
//! reduction on 3 arbitrary bytes after 131 s (98 s of symbolic execution,
//! 1.7M program steps, dominated by `core::num::dec2flt`'s slow path), and
//! on 2 arbitrary bytes after 165 s (a harness checking the values of the
//! 2-byte floats `D.` and `.D` against `D` and `D / 10`). The
//! stub plays the role of the Verus model's uninterpreted
//! `decimal_to_f64`: it asserts that the text is in the documented
//! `f64::from_str` grammar (`rust_float_grammar`), so the real `expect`
//! would not panic, and returns an injective encoding of the text, so two
//! floats are bit-equal exactly when they were parsed from the same text.
//! `str::from_utf8` and its `expect` run unstubbed.
//!
//! # Measured cost (wall clock including the build, `ulimit -v 7000000`, shared 4-CPU host)
//!
//! All verified with every cover satisfied:
//!
//! | harness family | N = 0 | 1 | 2 | 3 | 4 | 5 |
//! |---|---|---|---|---|---|---|
//! | `scan_number_refines_production_N` | 3 s | 11 s | 28 s | 56 s | 85 s | 123 s |
//! | `scan_number_meets_documented_spec_N` | | 11 s | 25 s | 43 s | 62 s | 79 s |
//! | `scan_number_exact_boundary_N` | | 8 s | 20 s | 37 s | 53 s | 73 s |
//!
//! `scan_integer_matches_oracle_20`: 57 s (plain command; 42 s in an
//! earlier run); `scan_integer_matches_oracle_21`: 52 s.
//! `scan_integer_matches_oracle_up_to_21`: 88 s;
//! `byte_classes_match_model_and_documentation`: 1 s;
//! `scan_number_refines_production_representatives_7`: 359 s. A review
//! re-run of the families above took 14/33/58/85/155 s, 17/37/61/87/95 s,
//! 11/28/49/66/97 s and 76/68 s, every cover satisfied.
//!
//! # Mutation check
//!
//! Each of these temporary production changes made the named harness fail
//! (each was reverted afterwards): dropping the sign-phase case of
//! `number_delimiter` (`scan_number_refines_production_1`, 11 s); `<`
//! instead of `<=` against the limit in `scan_integer`
//! (`scan_integer_matches_oracle_20`, 42 s); dropping `-` from the
//! exponent-start transition (`scan_number_meets_documented_spec_4`, 61 s);
//! dropping byte 0xbf from `is_symbol_continuation`
//! (`scan_number_exact_boundary_3`, 37 s).
//!
//! A review pass made five more, each detected and reverted: dropping `~`
//! from the listed delimiters of `number_delimiter`
//! (`scan_number_meets_documented_spec_2`, 30 s); a negative limit of
//! `(1 << 63) - 1` (`scan_integer_matches_oracle_20`, 48 s); only `+`, not
//! `-`, in the "exponent without digits" adjustment
//! (`scan_number_refines_production_3`, 56 s: production then parses
//! `1e-` as a float, which the stub's grammar assertion rejects); dropping
//! the `Sign` phase from the `e`/`E` arm (`scan_number_exact_boundary_3`,
//! 42 s; it changes only inputs such as `e5` followed by a continuation
//! byte, so `scan_number_meets_documented_spec_3`, restricted to the
//! callers' domain, verifies it, as expected); and narrowing
//! `is_utf8_start` to the strictly valid 0xc2..=0xf4
//! (`scan_number_exact_boundary_2`, 24 s). A sixth, a fast path that
//! skips the `i64::MAX` limit for unsigned tokens of up to 19 bytes (off
//! by one: 19 digits can exceed `i64::MAX`), is detected by
//! `scan_integer_matches_oracle_up_to_21` (105 s, the `expect` panics)
//! but not by `scan_integer_matches_oracle_20` (verified, 65 s), which is
//! why the symbolic-length harness exists.
//!
//! # A stray continuation byte (not reachable from the callers)
//!
//! `scan_number(b"1\x80tail ")` returns `consumed: 1, Integer(1)`: after a
//! numeric prefix a stray continuation byte ends the token (the CLIPS
//! `ScanNumber` rule of `number_delimiter`, `!is_ascii_graphic &&
//! !is_utf8_start`), although `is_symbol_continuation(0x80)` is true, so
//! `scan_number(b"1a\x80tail ")` consumes 7 bytes. The `scan_number` doc
//! states this rule and both examples; `scan_number_exact_boundary_N` pins
//! it on arbitrary bytes. Valid UTF-8 never has a continuation byte after
//! an ASCII byte, so the lexer and the field scanner (which scan `str` data)
//! never see this.
//!
//! # Not covered
//!
//! * The value of the decimal-to-binary conversion (rounding,
//!   `dec2flt`), and that the real `f64::from_str` accepts its documented
//!   grammar: trusted here as in the Verus model.
//! * `scan_number` on arbitrary inputs longer than 5 bytes (7 bytes only
//!   over the class representatives), and `scan_integer` on INTEGER
//!   tokens longer than 21 bytes: the Verus model covers every length, but its link
//!   to production is the bounded equality above plus the textual fidelity
//!   of the transcription.
//! * The callers themselves (lexer, field scanner) are not run; the
//!   callers' domain is argued from their code in the Verus file.

use super::*;

/// Plain-Rust transcription of the exec code of
/// verification/verus/numeric_scanner.rs (specifications, ghost code and
/// proof blocks removed; the closure's `ensures` and the `Structural`
/// derive, which only Verus understands, removed).
#[allow(clippy::all, clippy::pedantic)]
mod model {
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum NumberPhase {
        Sign,
        Integral,
        Decimal,
        ExponentStart,
        ExponentValue,
    }

    pub enum NumberKind {
        Integer(i64),
        Float(f64),
        Symbol,
    }

    pub struct NumberScan {
        pub consumed: usize,
        pub kind: NumberKind,
        pub integer_overflow: bool,
    }

    pub fn is_ascii_graphic(byte: u8) -> bool {
        byte >= b'!' && byte <= b'~'
    }

    pub fn is_utf8_start(byte: u8) -> bool {
        0xc0 <= byte && byte <= 0xf7
    }

    pub fn is_symbol_continuation(byte: u8) -> bool {
        !matches!(
            byte,
            b'<' | b'"' | b'(' | b')' | b'&' | b'|' | b'~' | b' ' | b';'
        ) && (is_ascii_graphic(byte) || is_utf8_start(byte) || (0x80 <= byte && byte <= 0xbf))
    }

    fn number_delimiter(byte: Option<u8>, phase: NumberPhase) -> bool {
        match byte {
            None | Some(b'<' | b'"' | b'(' | b')' | b'&' | b'|' | b'~' | b' ' | b';') => true,
            Some(byte) => {
                !is_ascii_graphic(byte) && (phase == NumberPhase::Sign || !is_utf8_start(byte))
            }
        }
    }

    fn strip_prefix(bytes: &[u8], prefix: u8) -> Option<&[u8]> {
        if bytes.len() > 0 && bytes[0] == prefix {
            Some(&bytes[1..])
        } else {
            None
        }
    }

    fn wrapping_sub_unsigned(lhs: i64, rhs: u64) -> i64 {
        let difference = lhs as i128 - rhs as i128;
        if difference < i64::MIN as i128 {
            (difference + 0x1_0000_0000_0000_0000i128) as i64
        } else {
            difference as i64
        }
    }

    pub fn scan_integer(bytes: &[u8]) -> (i64, bool) {
        let negative = bytes.first() == Some(&b'-');
        let digits = match strip_prefix(bytes, b'+') {
            Some(rest) => Some(rest),
            None => strip_prefix(bytes, b'-'),
        };
        let limit = if negative {
            1_u64 << 63
        } else {
            i64::MAX as u64
        };
        let mut magnitude = 0_u64;
        let digits = digits.unwrap_or(bytes);
        let mut index: usize = 0;
        while index < digits.len() {
            let digit = digits[index];
            match magnitude
                .checked_mul(10)
                .and_then(|value: u64| value.checked_add(u64::from(digit - b'0')))
            {
                Some(value) if value <= limit => magnitude = value,
                _ => {
                    return (if negative { i64::MIN } else { i64::MAX }, true);
                }
            }
            index += 1;
        }
        let value = if negative {
            wrapping_sub_unsigned(0_i64, magnitude)
        } else {
            i64::try_from(magnitude).expect("magnitude was checked against i64::MAX")
        };
        (value, false)
    }

    fn parse_decimal_float(bytes: &[u8]) -> f64 {
        let text = std::str::from_utf8(bytes).expect("numeric grammar is ASCII");
        text.parse().expect("scanned decimal float parses")
    }

    pub fn scan_number(input: &[u8]) -> NumberScan {
        let mut cursor = 0;
        let mut phase = NumberPhase::Sign;
        let mut mantissa_digit = false;
        let mut floating = false;
        loop {
            let byte = input.get(cursor).copied();
            match (phase, byte) {
                (NumberPhase::Sign, Some(b'+' | b'-')) => phase = NumberPhase::Integral,
                (NumberPhase::Sign | NumberPhase::Integral, Some(b'0'..=b'9')) => {
                    phase = NumberPhase::Integral;
                    mantissa_digit = true;
                }
                (NumberPhase::Sign | NumberPhase::Integral, Some(b'.')) => {
                    phase = NumberPhase::Decimal;
                    floating = true;
                }
                (NumberPhase::Decimal, Some(b'0'..=b'9')) => mantissa_digit = true,
                (
                    NumberPhase::Sign | NumberPhase::Integral | NumberPhase::Decimal,
                    Some(b'e' | b'E'),
                ) => {
                    phase = NumberPhase::ExponentStart;
                    floating = true;
                }
                (NumberPhase::ExponentStart, Some(b'0'..=b'9' | b'+' | b'-')) => {
                    phase = NumberPhase::ExponentValue;
                }
                (NumberPhase::ExponentValue, Some(b'0'..=b'9')) => {}
                _ if number_delimiter(byte, phase) => {
                    // An exponent without digits leaves a symbol.
                    if phase == NumberPhase::ExponentStart
                        || (phase == NumberPhase::ExponentValue
                            && matches!(input[cursor - 1], b'+' | b'-'))
                    {
                        mantissa_digit = false;
                    }
                    break;
                }
                _ => {
                    // Any other byte turns the whole token into a symbol.
                    cursor += 1;
                    while match input.get(cursor).copied() {
                        Some(byte) => is_symbol_continuation(byte),
                        None => false,
                    } {
                        cursor += 1;
                    }
                    return NumberScan {
                        consumed: cursor,
                        kind: NumberKind::Symbol,
                        integer_overflow: false,
                    };
                }
            }
            cursor += 1;
        }
        let bytes = &input[..cursor];
        let (kind, integer_overflow) = if !mantissa_digit {
            (NumberKind::Symbol, false)
        } else if floating {
            // The grammar admits only ASCII decimal floats, which Rust parses
            // exactly, including signed zero, underflow and infinity.
            (NumberKind::Float(parse_decimal_float(bytes)), false)
        } else {
            let (value, overflow) = scan_integer(bytes);
            (NumberKind::Integer(value), overflow)
        };
        NumberScan {
            consumed: cursor,
            kind,
            integer_overflow,
        }
    }
}

/// The grammar `f64::from_str` documents (core::num, `impl FromStr for
/// f64`), without the `inf`/`nan` forms: `Sign? Number`, `Number ::= (
/// Digit+ | Digit+ '.' Digit* | Digit* '.' Digit+ ) Exp?`, `Exp ::= 'e'
/// Sign? Digit+`, letters case-insensitive. Written from that grammar.
#[allow(dead_code)] // reached only through `#[kani::stub]`
fn rust_float_grammar(text: &[u8]) -> bool {
    let mut i = 0;
    if i < text.len() && (text[i] == b'+' || text[i] == b'-') {
        i += 1;
    }
    let mut integral_digits = 0;
    while i < text.len() && text[i].is_ascii_digit() {
        i += 1;
        integral_digits += 1;
    }
    let mut fraction_digits = 0;
    let point = i < text.len() && text[i] == b'.';
    if point {
        i += 1;
        while i < text.len() && text[i].is_ascii_digit() {
            i += 1;
            fraction_digits += 1;
        }
    }
    // Digit+ | Digit+ '.' Digit* | Digit* '.' Digit+
    if integral_digits == 0 && fraction_digits == 0 {
        return false;
    }
    if i < text.len() && (text[i] == b'e' || text[i] == b'E') {
        i += 1;
        if i < text.len() && (text[i] == b'+' || text[i] == b'-') {
            i += 1;
        }
        let mut exponent_digits = 0;
        while i < text.len() && text[i].is_ascii_digit() {
            i += 1;
            exponent_digits += 1;
        }
        if exponent_digits == 0 {
            return false;
        }
    }
    i == text.len()
}

/// Stub for `<f64 as FromStr>::from_str`, the Kani counterpart of the Verus
/// model's uninterpreted `decimal_to_f64`: it checks that the text is in the
/// documented grammar (so the real `from_str` returns `Ok`, and the
/// `expect` cannot panic) and returns an injective encoding of the text
/// (length and bytes packed into the bit pattern, injective for texts of
/// up to 7 bytes), so two results are bit-equal exactly when the texts are
/// equal.
#[allow(dead_code)] // reached only through `#[kani::stub]`
fn f64_from_str_stub(text: &str) -> Result<f64, core::num::ParseFloatError> {
    let bytes = text.as_bytes();
    assert!(
        rust_float_grammar(bytes),
        "a scanned float is in the f64::from_str grammar"
    );
    Ok(f64::from_bits(encode_text(bytes)))
}

/// The stub's value for `text`: its length and bytes packed into 64 bits.
fn encode_text(bytes: &[u8]) -> u64 {
    assert!(bytes.len() <= 7, "the encoding is injective up to 7 bytes");
    let mut bits = bytes.len() as u64;
    let mut index = 0;
    while index < bytes.len() {
        bits = (bits << 8) | u64::from(bytes[index]);
        index += 1;
    }
    bits
}

/// Model and production results are identical (floats by bit pattern).
fn assert_same(model: &model::NumberScan, production: &NumberScan) {
    assert_eq!(model.consumed, production.consumed);
    assert_eq!(model.integer_overflow, production.integer_overflow);
    match (&model.kind, &production.kind) {
        (model::NumberKind::Integer(a), NumberKind::Integer(b)) => assert_eq!(a, b),
        (model::NumberKind::Float(a), NumberKind::Float(b)) => assert_eq!(a.to_bits(), b.to_bits()),
        (model::NumberKind::Symbol, NumberKind::Symbol) => {}
        _ => panic!("model and production disagree on the token kind"),
    }
}

macro_rules! scan_number_refinement {
    ($name:ident, $len:literal, [$($cover:expr),* $(,)?]) => {
        /// The transcription of the Verus model returns exactly what
        /// production `scan_number` returns, for every input of this length.
        #[kani::proof]
        #[kani::unwind(7)]
        #[kani::stub(<f64 as core::str::FromStr>::from_str, f64_from_str_stub)]
        fn $name() {
            let input: [u8; $len] = kani::any();
            let production = scan_number(&input);
            let model = model::scan_number(&input);
            assert_same(&model, &production);
            $(kani::cover!(($cover)(&input, &production));)*
        }
    };
}

/// Independent oracle for an INTEGER token `[+-]? [0-9]+`, written from
/// the specification (docs/compatibility.md:1581, 1590-1591: integers
/// outside the signed 64-bit range saturate, with a notice): the sign times
/// the decimal value of the digits, computed exactly in `i128`, clamped to
/// the `i64` range, and whether clamping occurred.
fn integer_oracle(bytes: &[u8]) -> (i64, bool) {
    let (negative, digits) = match bytes.first() {
        Some(b'-') => (true, &bytes[1..]),
        Some(b'+') => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    let mut value: i128 = 0;
    let mut index = 0;
    while index < digits.len() {
        value = value * 10 + i128::from(digits[index] - b'0');
        index += 1;
    }
    if negative {
        value = -value;
    }
    if value > i128::from(i64::MAX) {
        (i64::MAX, true)
    } else if value < i128::from(i64::MIN) {
        (i64::MIN, true)
    } else {
        (value as i64, false)
    }
}

/// An arbitrary INTEGER token of exactly `N` bytes: an optional sign (or a
/// digit) followed by digits.
fn any_integer_token<const N: usize>() -> [u8; N] {
    let mut bytes: [u8; N] = [b'0'; N];
    bytes[0] = kani::any_where(|byte: &u8| byte.is_ascii_digit() || *byte == b'+' || *byte == b'-');
    let mut index = 1;
    while index < N {
        bytes[index] = kani::any_where(|digit: &u8| digit.is_ascii_digit());
        index += 1;
    }
    bytes
}

macro_rules! scan_integer_refinement {
    ($name:ident, $len:literal) => {
        /// Production `scan_integer`, the model's transcription and the
        /// independent oracle agree on every INTEGER token of this length
        /// (the precondition `integer_text`, which `scan_number` establishes
        /// before calling it).
        #[kani::proof]
        #[kani::unwind(22)]
        fn $name() {
            let bytes: [u8; $len] = any_integer_token();
            let production = scan_integer(&bytes);
            assert_eq!(production, model::scan_integer(&bytes));
            assert_eq!(production, integer_oracle(&bytes));
            kani::cover!(production == (i64::MAX, true));
            kani::cover!(production == (i64::MIN, true));
            kani::cover!(production == (i64::MAX, false));
            kani::cover!(production == (i64::MIN, false));
            kani::cover!(!production.1 && production.0 < 0 && production.0 > i64::MIN);
            kani::cover!(!production.1 && production.0 >= 0 && production.0 < i64::MAX);
        }
    };
}

/// CLIPS delimiter, written from the documentation: a symbol "continues
/// through printable ASCII except the delimiters `<"()&|~ ;` and through
/// UTF-8 bytes" (numeric_scanner.rs:138; UTF-8 bytes are 0x80..=0xf7), and
/// a number-like lexeme "runs to the next CLIPS delimiter"
/// (docs/migration.md:294).
fn clips_delimiter_oracle(byte: u8) -> bool {
    matches!(
        byte,
        b'<' | b'"' | b'(' | b')' | b'&' | b'|' | b'~' | b' ' | b';'
    ) || !((0x20..=0x7e).contains(&byte) || (0x80..=0xf7).contains(&byte))
}

/// INTEGER: `[+-]? [0-9]+`.
fn clips_integer_text(t: &[u8]) -> bool {
    let start = usize::from(matches!(t.first(), Some(b'+' | b'-')));
    if start >= t.len() {
        return false;
    }
    let mut index = start;
    while index < t.len() {
        if !t[index].is_ascii_digit() {
            return false;
        }
        index += 1;
    }
    true
}

/// FLOAT: `[+-]? mantissa exponent?`, the mantissa `[0-9]+` or
/// `[0-9]* '.' [0-9]*` with at least one digit, the exponent
/// `[eE] [+-]? [0-9]+`, and a point or an exponent present
/// (docs/compatibility.md:1587-1589). The expression is deterministic, so a
/// greedy left-to-right match decides it.
fn clips_float_text(t: &[u8]) -> bool {
    let mut i = usize::from(matches!(t.first(), Some(b'+' | b'-')));
    let mut mantissa_digits = 0;
    while i < t.len() && t[i].is_ascii_digit() {
        i += 1;
        mantissa_digits += 1;
    }
    let point = i < t.len() && t[i] == b'.';
    if point {
        i += 1;
        while i < t.len() && t[i].is_ascii_digit() {
            i += 1;
            mantissa_digits += 1;
        }
    }
    if mantissa_digits == 0 {
        return false;
    }
    let exponent = i < t.len() && (t[i] == b'e' || t[i] == b'E');
    if exponent {
        i += 1;
        if i < t.len() && (t[i] == b'+' || t[i] == b'-') {
            i += 1;
        }
        let digits_start = i;
        while i < t.len() && t[i].is_ascii_digit() {
            i += 1;
        }
        if i == digits_start {
            return false;
        }
    }
    i == t.len() && (point || exponent)
}

/// The documented result for the token `t` (`kind_spec` of the Verus
/// model), with floats valued by the stub's encoding.
fn assert_documented_kind(t: &[u8], result: &NumberScan) {
    if clips_integer_text(t) {
        let (value, overflow) = integer_oracle(t);
        assert!(matches!(result.kind, NumberKind::Integer(v) if v == value));
        assert_eq!(result.integer_overflow, overflow);
    } else if clips_float_text(t) {
        let expected = encode_text(t);
        assert!(matches!(result.kind, NumberKind::Float(v) if v.to_bits() == expected));
        assert!(!result.integer_overflow);
    } else {
        assert!(matches!(result.kind, NumberKind::Symbol));
        assert!(!result.integer_overflow);
    }
}

/// A numeric prefix (`viable` of the Verus model): only number characters;
/// a sign only first or right after the exponent marker; at most one point
/// and one exponent marker; no point after the exponent marker.
fn viable_oracle(t: &[u8]) -> bool {
    let mut seen_point = false;
    let mut seen_exponent = false;
    let mut index = 0;
    while index < t.len() {
        match t[index] {
            b'0'..=b'9' => {}
            b'+' | b'-' => {
                if index > 0 && !matches!(t[index - 1], b'e' | b'E') {
                    return false;
                }
            }
            b'.' => {
                if seen_point || seen_exponent {
                    return false;
                }
                seen_point = true;
            }
            b'e' | b'E' => {
                if seen_exponent {
                    return false;
                }
                seen_exponent = true;
            }
            _ => return false,
        }
        index += 1;
    }
    true
}

macro_rules! documented_spec {
    ($name:ident, $len:literal, [$($cover:expr),* $(,)?]) => {
        /// Production `scan_number` meets the documented specification
        /// directly (the oracles above, not the model): on valid UTF-8 that
        /// starts with an ASCII byte (the callers' domain), the token runs
        /// to the first CLIPS delimiter and has the documented kind and
        /// value.
        #[kani::proof]
        #[kani::unwind(7)]
        #[kani::stub(<f64 as core::str::FromStr>::from_str, f64_from_str_stub)]
        fn $name() {
            let input: [u8; $len] = kani::any();
            kani::assume(input[0] < 0x80);
            kani::assume(core::str::from_utf8(&input).is_ok());
            let result = scan_number(&input);
            let mut end = 0;
            while end < $len && !clips_delimiter_oracle(input[end]) {
                end += 1;
            }
            assert_eq!(result.consumed, end);
            assert_documented_kind(&input[..end], &result);
            $(kani::cover!(($cover)(&input, &result));)*
        }
    };
}

macro_rules! exact_boundary {
    ($name:ident, $len:literal, [$($cover:expr),* $(,)?]) => {
        /// Production `scan_number` on arbitrary bytes: the documented
        /// result for the consumed token, and the exact boundary of the
        /// Verus model's `scan_number` postcondition: the first CLIPS
        /// delimiter, unless the longest numeric prefix stops before a
        /// UTF-8 byte that number scanning treats as a delimiter (any first,
        /// a continuation byte later), where the token then ends.
        #[kani::proof]
        #[kani::unwind(7)]
        #[kani::stub(<f64 as core::str::FromStr>::from_str, f64_from_str_stub)]
        fn $name() {
            let input: [u8; $len] = kani::any();
            let result = scan_number(&input);
            let mut end = 0;
            while end < $len && !clips_delimiter_oracle(input[end]) {
                end += 1;
            }
            let mut numeric = 0;
            while numeric < $len && viable_oracle(&input[..numeric + 1]) {
                numeric += 1;
            }
            let stops_at_utf8_byte = numeric < $len
                && (0x80..=0xf7).contains(&input[numeric])
                && (numeric == 0 || (0x80..=0xbf).contains(&input[numeric]));
            assert_eq!(
                result.consumed,
                if stops_at_utf8_byte { numeric } else { end }
            );
            assert_documented_kind(&input[..result.consumed], &result);
            $(kani::cover!(($cover)(&input, &result, stops_at_utf8_byte, numeric, end));)*
        }
    };
}

// Cover predicates over (input, result); the exact-boundary ones also
// receive `stops_at_utf8_byte`, `numeric` and `end`.

fn is_integer(_: &[u8], r: &NumberScan) -> bool {
    matches!(r.kind, NumberKind::Integer(_))
}

fn is_float(_: &[u8], r: &NumberScan) -> bool {
    matches!(r.kind, NumberKind::Float(_))
}

fn is_nonempty_symbol(_: &[u8], r: &NumberScan) -> bool {
    matches!(r.kind, NumberKind::Symbol) && r.consumed > 0
}

fn stops_early(input: &[u8], r: &NumberScan) -> bool {
    r.consumed < input.len()
}

fn consumes_nothing(_: &[u8], r: &NumberScan) -> bool {
    r.consumed == 0
}

fn token_has_non_ascii(input: &[u8], r: &NumberScan) -> bool {
    input[..r.consumed].iter().any(|byte| *byte >= 0x80)
}

fn utf8_stop_after_number(_: &[u8], _: &NumberScan, stop: bool, numeric: usize, _: usize) -> bool {
    stop && numeric > 0
}

fn utf8_stop_first(_: &[u8], _: &NumberScan, stop: bool, numeric: usize, _: usize) -> bool {
    stop && numeric == 0
}

fn symbol_tail(_: &[u8], _: &NumberScan, stop: bool, numeric: usize, end: usize) -> bool {
    !stop && end > numeric
}

fn bounded_float(input: &[u8], r: &NumberScan, _: bool, _: usize, _: usize) -> bool {
    is_float(input, r)
}

scan_number_refinement!(scan_number_refines_production_0, 0, [consumes_nothing]);
scan_number_refinement!(
    scan_number_refines_production_1,
    1,
    [is_integer, is_nonempty_symbol, stops_early]
);
scan_number_refinement!(
    scan_number_refines_production_2,
    2,
    [is_integer, is_float, is_nonempty_symbol, stops_early]
);
scan_number_refinement!(
    scan_number_refines_production_3,
    3,
    [is_integer, is_float, is_nonempty_symbol, stops_early]
);
scan_number_refinement!(
    scan_number_refines_production_4,
    4,
    [is_integer, is_float, is_nonempty_symbol, stops_early]
);
scan_number_refinement!(
    scan_number_refines_production_5,
    5,
    [is_integer, is_float, is_nonempty_symbol, stops_early]
);

documented_spec!(
    scan_number_meets_documented_spec_1,
    1,
    [is_integer, is_nonempty_symbol, stops_early]
);
documented_spec!(
    scan_number_meets_documented_spec_2,
    2,
    [is_integer, is_float, is_nonempty_symbol, stops_early]
);
documented_spec!(
    scan_number_meets_documented_spec_3,
    3,
    [
        is_integer,
        is_float,
        is_nonempty_symbol,
        stops_early,
        token_has_non_ascii
    ]
);
documented_spec!(
    scan_number_meets_documented_spec_4,
    4,
    [
        is_integer,
        is_float,
        is_nonempty_symbol,
        stops_early,
        token_has_non_ascii
    ]
);
documented_spec!(
    scan_number_meets_documented_spec_5,
    5,
    [
        is_integer,
        is_float,
        is_nonempty_symbol,
        stops_early,
        token_has_non_ascii
    ]
);

exact_boundary!(
    scan_number_exact_boundary_1,
    1,
    [utf8_stop_first, symbol_tail]
);
exact_boundary!(
    scan_number_exact_boundary_2,
    2,
    [
        utf8_stop_after_number,
        utf8_stop_first,
        symbol_tail,
        bounded_float
    ]
);
exact_boundary!(
    scan_number_exact_boundary_3,
    3,
    [
        utf8_stop_after_number,
        utf8_stop_first,
        symbol_tail,
        bounded_float
    ]
);
exact_boundary!(
    scan_number_exact_boundary_4,
    4,
    [
        utf8_stop_after_number,
        utf8_stop_first,
        symbol_tail,
        bounded_float
    ]
);
exact_boundary!(
    scan_number_exact_boundary_5,
    5,
    [
        utf8_stop_after_number,
        utf8_stop_first,
        symbol_tail,
        bounded_float
    ]
);

scan_integer_refinement!(scan_integer_matches_oracle_20, 20);
scan_integer_refinement!(scan_integer_matches_oracle_21, 21);

/// Production `scan_integer`, the model's transcription and the
/// independent oracle agree on every INTEGER token of 1 to 21 bytes (the
/// length is symbolic): every length below, at and just above the one
/// where the `i64` limits are reached. The generated tokens are INTEGER
/// tokens (`clips_integer_text`), and every INTEGER token of these lengths
/// is generated.
#[kani::proof]
#[kani::unwind(22)]
fn scan_integer_matches_oracle_up_to_21() {
    let bytes: [u8; 21] = any_integer_token();
    let len: usize = kani::any_where(|len: &usize| (1..=21).contains(len));
    // A sign alone is not an INTEGER token.
    kani::assume(len >= 2 || bytes[0].is_ascii_digit());
    let token = &bytes[..len];
    assert!(clips_integer_text(token));
    let production = scan_integer(token);
    assert_eq!(production, model::scan_integer(token));
    assert_eq!(production, integer_oracle(token));
    kani::cover!(len == 1);
    kani::cover!(len == 2 && production.0 < 0);
    kani::cover!(len < 19 && !production.1 && production.0 > 999_999_999);
    kani::cover!(len == 19 && production == (i64::MAX, false));
    kani::cover!(len == 19 && production == (i64::MAX, true));
    kani::cover!(len == 20 && production == (i64::MIN, false));
    kani::cover!(len == 20 && production == (i64::MIN, true));
    kani::cover!(len == 21 && production == (i64::MAX, true));
}

/// The byte classifiers that the runtime field scanner imports
/// (`is_symbol_continuation`, `is_utf8_start`, both `pub`) equal their
/// model transcriptions, whose Verus postconditions are
/// `!clips_delimiter(byte)` and `0xc0 <= byte <= 0xf7`, and agree with
/// the documentation oracle `clips_delimiter_oracle`, for every byte.
#[kani::proof]
fn byte_classes_match_model_and_documentation() {
    let byte: u8 = kani::any();
    let continues = is_symbol_continuation(byte);
    assert_eq!(continues, model::is_symbol_continuation(byte));
    assert_eq!(continues, !clips_delimiter_oracle(byte));
    assert_eq!(is_utf8_start(byte), model::is_utf8_start(byte));
    assert_eq!(is_utf8_start(byte), (0xc0..=0xf7).contains(&byte));
    kani::cover!(continues && byte >= 0x80);
    kani::cover!(!continues && byte >= 0x80);
    kani::cover!(!continues && byte.is_ascii_graphic());
    kani::cover!(continues && byte.is_ascii_graphic());
}

/// One representative of each byte class that `scan_number` and the
/// documentation distinguish: two digits, both signs, the point, both
/// exponent markers, two listed delimiters, a control byte, another
/// printable ASCII byte, a UTF-8 continuation byte, a UTF-8 leading byte
/// and a byte that never occurs in UTF-8.
fn class_representative(byte: &u8) -> bool {
    matches!(
        *byte,
        b'0' | b'9'
            | b'+'
            | b'-'
            | b'.'
            | b'e'
            | b'E'
            | b' '
            | b')'
            | b'\n'
            | b'x'
            | 0x80
            | 0xc3
            | 0xff
    )
}

/// The transcription of the Verus model returns exactly what production
/// `scan_number` returns on every 7-byte input over the class
/// representatives: long enough for a token that passes through every
/// phase with every optional part present (`+9.9e-9`).
#[kani::proof]
#[kani::unwind(9)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, f64_from_str_stub)]
fn scan_number_refines_production_representatives_7() {
    let mut input = [0_u8; 7];
    let mut index = 0;
    while index < 7 {
        input[index] = kani::any_where(class_representative);
        index += 1;
    }
    let production = scan_number(&input);
    let model = model::scan_number(&input);
    assert_same(&model, &production);
    kani::cover!(is_float(&input, &production) && production.consumed == 7);
    kani::cover!(is_integer(&input, &production) && production.consumed == 7);
    kani::cover!(is_nonempty_symbol(&input, &production) && production.consumed == 7);
    kani::cover!(production.consumed == 6 && input[6] == 0x80);
}
