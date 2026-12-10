//! Verus model of the CLIPS numeric scanner
//! (crates/ferric-rules-parser/src/numeric_scanner.rs): `scan_number`
//! with its `NumberPhase` state machine, `number_delimiter`,
//! `is_symbol_continuation`, `is_utf8_start` and `scan_integer` with its
//! saturation logic.
//!
//! # Specification (written from the documentation, not the code)
//!
//! * CLIPS delimiters (`clips_delimiter`): a symbol "continues through
//!   printable ASCII except the delimiters `<"()&|~ ;` and through UTF-8
//!   bytes" (numeric_scanner.rs:138), and a lexeme starting with a digit,
//!   sign or `.` "runs to the next CLIPS delimiter" (docs/migration.md:294).
//!   UTF-8 bytes are vstd's continuation and 2/3/4-byte leading bytes
//!   (0x80..=0xf7, the range CLIPS 6.30 accepts).
//! * Token language over `Seq<u8>`, as regular expressions with explicit
//!   split points: INTEGER `[+-]? [0-9]+` (`integer_text`); FLOAT
//!   `[+-]? mantissa exponent?` where the mantissa is `[0-9]+` or
//!   `[0-9]* '.' [0-9]*` with at least one digit, the exponent is
//!   `[eE] [+-]? [0-9]+`, and a point or an exponent is present
//!   (`float_text`; docs/compatibility.md:1587-1589: `1.`, `.5`, `1.e3` are
//!   floats; `1st`, `0x10`, `5e` are symbols); anything else is a SYMBOL.
//!   `integer_value` is the sign times the decimal value of the digits
//!   (`digits_value`, by recursion on the last digit); out-of-range
//!   integers saturate (docs/compatibility.md:1581, 1590).
//! * `kind_spec(t, kind, overflow)`: the result prescribed for the token
//!   `t`: `Integer(clamp_i64(integer_value(t)))` with `overflow` exactly
//!   when the value is outside `i64`, `Float(decimal_to_f64(t))`, or
//!   `Symbol`, the last two without `overflow`.
//!
//! # What is proved (unbounded: inputs of any length)
//!
//! For the exec model `scan_number` (no precondition, every `&[u8]`):
//!
//! * termination (`decreases` on both loops), no arithmetic overflow, no
//!   out-of-bounds indexing (including `input[cursor - 1]`), and no panic:
//!   the preconditions of the two `expect`s (valid UTF-8 and the
//!   `f64::from_str` grammar, `lemma_ascii_is_utf8` /
//!   `lemma_float_is_rust_f64`) and of `i64::try_from(..).expect(..)` are
//!   proved where production calls them;
//! * `consumed <= input.len()`, and the token `input[..consumed]` never
//!   contains a CLIPS delimiter;
//! * the kind is exactly the documented one for the consumed token:
//!   `kind_spec(input[..consumed], kind, integer_overflow)`; INTEGER and
//!   FLOAT are disjoint (`lemma_integer_not_float`);
//! * the boundary: for valid UTF-8 input (vstd `valid_utf8`) that is empty
//!   or starts with an ASCII byte, `consumed` is exactly the first CLIPS
//!   delimiter or the end (`is_token_end`). That is the callers' domain: the
//!   source lexer scans a `&str` from a char boundary at `0-9 . + -`
//!   (lexer.rs:212-213, 412) and the field scanner scans a suffix, starting
//!   at `0-9 - + .`, of `str::as_bytes` truncated at NUL
//!   (field_scanner.rs:91-92, 108, 243; evaluator.rs:5636, 5663, 7058);
//! * for all other inputs the boundary is characterized exactly too: it is
//!   `is_token_end` unless the longest numeric prefix (`viable`) is
//!   followed by a UTF-8 byte that number scanning treats as a delimiter
//!   (any UTF-8 byte first, a continuation byte later:
//!   `stops_at_utf8_byte`), in which case the token ends there; the
//!   exception is unique (`lemma_utf8_stop_unique`) and never arises in the
//!   callers' domain (`lemma_callers_domain_has_no_utf8_stop`, from
//!   `lemma_utf8_continuation_follows_non_ascii`). `example_scans` shows
//!   it on `1` followed by byte 0x80 (the token is `1`, where `is_token_end`
//!   would include the stray byte);
//! * `scan_integer` (precondition `integer_text`, which `scan_number`
//!   establishes): returns `clamp_i64(integer_value(bytes))` and sets the
//!   overflow flag exactly when clamping occurred; `checked_mul`,
//!   `checked_add`, `digit - b'0'` and `wrapping_sub_unsigned` never
//!   overflow or wrap;
//! * non-vacuity: `lemma_documented_examples` (the documented examples are
//!   classified as documented) and `example_scans` (concrete scans whose
//!   results the specification determines). Mutating the model (dropping
//!   the exponent sign transition, the "exponent without digits"
//!   adjustment, the negative limit, a continuation byte, the sign-phase
//!   delimiter rule, or `<=` against the limit) makes verification fail.
//!   So did each of these in a review pass: `+` accepted after exponent
//!   digits (loop invariant), the two saturation values swapped
//!   (`scan_integer` postcondition), dropping the `ExponentStart` case of
//!   the adjustment (loop invariant), a symbol tail that runs to the next
//!   space (loop invariant), a negative limit of `i64::MAX` with the
//!   limit assertions changed to match (the saturation-branch assertion:
//!   `-9223372036854775808` would saturate), and `is_utf8_start` narrowed
//!   to 0xc0..=0xf4 with its own `ensures` and `number_delimiter_spec`
//!   changed to match (the `is_symbol_continuation` postcondition and the
//!   boundary proof in `scan_number`).
//!
//! # Abstractions and trusted base
//!
//! * TRUSTED `parse_decimal_float`, the one `external_body`: models
//!   numeric_scanner.rs:108-110 (`str::from_utf8(..).expect(..)` then
//!   `parse::<f64>().expect(..)`); vstd specifies neither. Trusted: per the
//!   core documentation, `from_utf8` succeeds on valid UTF-8 and
//!   `f64::from_str` succeeds on every string of its documented grammar
//!   (`rust_f64_text`). The value is the uninterpreted `decimal_to_f64` of
//!   the token text: correct rounding of the conversion is not modeled.
//! * Library functions are modeled by their documented semantics:
//!   `u8::is_ascii_graphic` (`is_ascii_graphic`), `<[u8]>::strip_prefix`
//!   with a one-byte prefix (`strip_prefix`), `i64::wrapping_sub_unsigned`
//!   (`wrapping_sub_unsigned`, computed in `i128`), and the range
//!   `contains` calls (written as comparisons); `checked_mul`,
//!   `checked_add`, `Option::and_then`, `unwrap_or`, `<[T]>::first`,
//!   `<[T]>::get`, `u64::from`, `i64::try_from` and `Result::expect` use
//!   vstd's specifications.
//! * Structural changes: the `for` loop of `scan_integer` is a `while` loop
//!   over indices; `.or_else(|| ..)` is a `match`; `is_some_and` (no vstd
//!   specification) is a `match` in the `while` condition; `NumberPhase`
//!   derives `Structural` so that `==` is structural equality.
//!
//! # Known gaps
//!
//! * The model is linked to production only by the bounded Kani
//!   refinement harnesses in
//!   crates/ferric-rules-parser/src/numeric_scanner/kani_refinement.rs,
//!   which run a plain-Rust transcription of the exec code below against
//!   production `scan_number` (all inputs of up to 5 bytes, and 7-byte
//!   inputs over one representative of each byte class), `scan_integer`
//!   (INTEGER tokens of 1 to 21 bytes) and `is_symbol_continuation` /
//!   `is_utf8_start` (every byte).
//! * `viable` is described informally as the regular language
//!   `[+-]? [0-9]* ('.' [0-9]*)? ([eE] ([+-]|[0-9]) [0-9]*)?`; only its
//!   local-constraint definition is used and that equivalence is not
//!   proved.
//! * Whether CLIPS 6.30 itself treats a stray continuation byte after a
//!   number as a delimiter is not checked here (the parser's
//!   `number_delimiter_matches_clips` Kani harness checks `number_delimiter`
//!   against CLIPS `ScanNumber`'s rule); the exception is stated as the
//!   model's exact behaviour. The `scan_number` doc states it, with the
//!   example `scan_number(b"1\x80tail ")`, which returns `Integer(1)` after
//!   one byte although `is_symbol_continuation(0x80)` holds. No caller can
//!   pass such input.

use verus_builtin_macros::*;
use vstd::prelude::*;
use vstd::utf8::*;

verus! {

// ===================================================================
// Byte classes
// ===================================================================

pub open spec fn is_digit(b: u8) -> bool {
    b'0' <= b <= b'9'
}

pub open spec fn is_sign(b: u8) -> bool {
    b == b'+' || b == b'-'
}

pub open spec fn is_point(b: u8) -> bool {
    b == b'.'
}

pub open spec fn is_exp_marker(b: u8) -> bool {
    b == b'e' || b == b'E'
}

/// The characters of the number grammar.
pub open spec fn num_char(b: u8) -> bool {
    is_digit(b) || is_sign(b) || is_point(b) || is_exp_marker(b)
}

/// C `isprint` in the C locale: printable ASCII, space included.
pub open spec fn printable_ascii(b: u8) -> bool {
    0x20 <= b <= 0x7e
}

/// The delimiters CLIPS lists explicitly: `<"()&|~ ;`.
pub open spec fn listed_delimiter(b: u8) -> bool {
    b == b'<' || b == b'"' || b == b'(' || b == b')' || b == b'&' || b == b'|' || b == b'~'
        || b == b' ' || b == b';'
}

/// A byte that can occur in a UTF-8 multibyte sequence: a continuation
/// byte or a leading byte of a 2-, 3- or 4-byte sequence, by vstd's
/// bit-pattern definitions (vstd::utf8).
pub open spec fn utf8_byte(b: u8) -> bool {
    is_continuation_byte(b) || is_leading_byte_width_2(b) || is_leading_byte_width_3(b)
        || is_leading_byte_width_4(b)
}

/// A CLIPS token delimiter: a symbol "continues through printable ASCII
/// except the delimiters `<"()&|~ ;` and through UTF-8 bytes"
/// (numeric_scanner.rs:138, the doc of `is_symbol_continuation`), and a
/// number-like lexeme "runs to the next CLIPS delimiter"
/// (docs/migration.md:294).
pub open spec fn clips_delimiter(b: u8) -> bool {
    listed_delimiter(b) || !(printable_ascii(b) || utf8_byte(b))
}

// ===================================================================
// The token language (written from docs/compatibility.md:1587-1590,
// docs/migration.md:294-298 and the CLIPS 6.30 number syntax; indices
// are into the token `t`)
// ===================================================================

/// Every byte of `t[lo..hi]` is a decimal digit.
pub open spec fn digits_in(t: Seq<u8>, lo: int, hi: int) -> bool {
    forall|i: int| lo <= i < hi ==> is_digit(#[trigger] t[i])
}

/// Width (0 or 1) of an optional leading sign of `t[lo..hi]`.
pub open spec fn sign_width(t: Seq<u8>, lo: int, hi: int) -> int {
    if lo < hi && is_sign(t[lo]) {
        1
    } else {
        0
    }
}

/// `t[lo..hi]` matches `[+-]? [0-9]+`.
pub open spec fn signed_digits(t: Seq<u8>, lo: int, hi: int) -> bool {
    &&& lo + sign_width(t, lo, hi) < hi
    &&& digits_in(t, lo + sign_width(t, lo, hi), hi)
}

/// INTEGER: `[+-]? [0-9]+`.
pub open spec fn integer_text(t: Seq<u8>) -> bool {
    signed_digits(t, 0, t.len() as int)
}

/// `t[lo..hi]` is a mantissa with its point at `p` (`p == hi` when it has
/// none): `[0-9]+`, or `[0-9]* '.' [0-9]*` with at least one digit.
pub open spec fn mantissa_at(t: Seq<u8>, lo: int, p: int, hi: int) -> bool {
    ||| p == hi && lo < hi && digits_in(t, lo, hi)
    ||| lo <= p < hi && is_point(t[p]) && digits_in(t, lo, p) && digits_in(t, p + 1, hi) && hi
        - lo >= 2
}

/// `t[lo..hi]` is an exponent: `[eE] [+-]? [0-9]+`.
pub open spec fn exponent_at(t: Seq<u8>, lo: int, hi: int) -> bool {
    &&& lo < hi
    &&& is_exp_marker(t[lo])
    &&& signed_digits(t, lo + 1, hi)
}

/// `t` splits as sign, mantissa `t[a..k]` with its point at `p`, and an
/// exponent `t[k..]`, or no exponent (`k == t.len()`) when the mantissa
/// has a point.
pub open spec fn float_split(t: Seq<u8>, p: int, k: int) -> bool {
    let a = sign_width(t, 0, t.len() as int);
    &&& a <= p <= k <= t.len()
    &&& mantissa_at(t, a, p, k)
    &&& ((k == t.len() && p < k) || exponent_at(t, k, t.len() as int))
}

/// FLOAT: `[+-]? mantissa exponent?` with a decimal point or an exponent
/// (`1.`, `.5`, `1.e3`, `1e5`; not `5e`, `.`, `e5`).
pub open spec fn float_text(t: Seq<u8>) -> bool {
    exists|p: int, k: int| #[trigger] float_split(t, p, k)
}

/// The value of a decimal digit string, most significant digit first.
pub open spec fn digits_value(d: Seq<u8>) -> int
    decreases d.len(),
{
    if d.len() == 0 {
        0
    } else {
        10 * digits_value(d.drop_last()) + (d.last() as int - b'0' as int)
    }
}

/// The mathematical value of an INTEGER token.
pub open spec fn integer_value(t: Seq<u8>) -> int {
    let a = sign_width(t, 0, t.len() as int);
    let magnitude = digits_value(t.subrange(a, t.len() as int));
    if a == 1 && t[0] == b'-' {
        -magnitude
    } else {
        magnitude
    }
}

pub open spec fn out_of_i64(v: int) -> bool {
    v < i64::MIN || v > i64::MAX
}

pub open spec fn clamp_i64(v: int) -> int {
    if v < i64::MIN {
        i64::MIN as int
    } else if v > i64::MAX {
        i64::MAX as int
    } else {
        v
    }
}

/// The decimal-to-binary conversion of `str::parse::<f64>`, left
/// uninterpreted (see "Abstractions" in the module doc).
pub uninterp spec fn decimal_to_f64(text: Seq<u8>) -> f64;

/// The grammar `f64::from_str` documents (core::num, `impl FromStr for
/// f64`): `Number ::= ( Digit+ | Digit+ '.' Digit* | Digit* '.' Digit+ )
/// Exp?`, `Exp ::= 'e' Sign? Digit+`, letters case-insensitive, after an
/// optional sign (the `inf`/`nan` forms are not needed here).
pub open spec fn rust_number_split(t: Seq<u8>, lo: int, p: int, k: int) -> bool {
    &&& lo <= p <= k <= t.len()
    &&& ({
        ||| p == k && lo < k && digits_in(t, lo, k)
        ||| lo < p < k && is_point(t[p]) && digits_in(t, lo, p) && digits_in(t, p + 1, k)
        ||| p + 1 < k && is_point(t[p]) && digits_in(t, lo, p) && digits_in(t, p + 1, k)
    })
    &&& (k == t.len() || (is_exp_marker(t[k]) && signed_digits(t, k + 1, t.len() as int)))
}

pub open spec fn rust_f64_text(t: Seq<u8>) -> bool {
    exists|p: int, k: int| #[trigger]
        rust_number_split(t, sign_width(t, 0, t.len() as int), p, k)
}

// ===================================================================
// Numeric prefixes and the specification of a scan
// ===================================================================

pub open spec fn has_point(t: Seq<u8>) -> bool {
    exists|i: int| 0 <= i < t.len() && is_point(#[trigger] t[i])
}

pub open spec fn has_exp(t: Seq<u8>) -> bool {
    exists|i: int| 0 <= i < t.len() && is_exp_marker(#[trigger] t[i])
}

/// A digit occurs before any exponent marker.
pub open spec fn digit_before_exp(t: Seq<u8>) -> bool {
    exists|i: int|
        0 <= i < t.len() && is_digit(#[trigger] t[i]) && forall|j: int|
            0 <= j < i ==> !is_exp_marker(#[trigger] t[j])
}

/// A numeric prefix: the strings of number characters CLIPS ScanNumber
/// reads before deciding the token type, i.e. the regular language
/// `[+-]? [0-9]* ('.' [0-9]*)? ([eE] ([+-]|[0-9]) [0-9]*)?`, stated as
/// local constraints: only number characters; a sign only first or right
/// after the exponent marker; at most one point and one exponent marker;
/// no point after the exponent marker.
pub open spec fn viable(t: Seq<u8>) -> bool {
    &&& forall|i: int| 0 <= i < t.len() ==> num_char(#[trigger] t[i])
    &&& forall|i: int| 1 <= i < t.len() && is_sign(#[trigger] t[i]) ==> is_exp_marker(t[i - 1])
    &&& forall|i: int, j: int|
        0 <= i < j < t.len() && is_point(#[trigger] t[i]) ==> !is_point(#[trigger] t[j])
    &&& forall|i: int, j: int|
        0 <= i < j < t.len() && is_exp_marker(#[trigger] t[i]) ==> !is_exp_marker(#[trigger] t[j])
            && !is_point(t[j])
}

/// The documented boundary: `c` is the first CLIPS delimiter of `s`, or
/// its end.
pub open spec fn is_token_end(s: Seq<u8>, c: int) -> bool {
    &&& 0 <= c <= s.len()
    &&& (c == s.len() || clips_delimiter(s[c]))
    &&& forall|i: int| 0 <= i < c ==> !clips_delimiter(#[trigger] s[i])
}

/// The one exception to `is_token_end`, which only arises for input that
/// is not UTF-8 or starts with a non-ASCII byte: a numeric prefix `s[..c]`
/// that cannot be extended stops before a UTF-8 byte that number scanning
/// treats as a delimiter (any UTF-8 byte at the start, a continuation byte
/// later).
pub open spec fn stops_at_utf8_byte(s: Seq<u8>, c: int) -> bool {
    &&& 0 <= c < s.len()
    &&& viable(s.subrange(0, c))
    &&& !viable(s.subrange(0, c + 1))
    &&& utf8_byte(s[c])
    &&& (c == 0 || is_continuation_byte(s[c]))
}

pub open spec fn has_utf8_stop(s: Seq<u8>) -> bool {
    exists|c: int| #[trigger] stops_at_utf8_byte(s, c)
}

// ===================================================================
// Model types (numeric_scanner.rs:5-21, 125-131)
// ===================================================================

/// Models numeric_scanner.rs:125 enum NumberPhase.
#[derive(Clone, Copy, PartialEq, Eq, Structural)]
pub enum NumberPhase {
    Sign,
    Integral,
    Decimal,
    ExponentStart,
    ExponentValue,
}

/// Models numeric_scanner.rs:5 enum NumberKind.
pub enum NumberKind {
    Integer(i64),
    Float(f64),
    Symbol,
}

/// Models numeric_scanner.rs:14 struct NumberScan.
pub struct NumberScan {
    pub consumed: usize,
    pub kind: NumberKind,
    pub integer_overflow: bool,
}

/// The result the documentation prescribes for the token `t`.
pub open spec fn kind_spec(t: Seq<u8>, kind: NumberKind, overflow: bool) -> bool {
    if integer_text(t) {
        &&& kind matches NumberKind::Integer(v) && v as int == clamp_i64(integer_value(t))
        &&& overflow == out_of_i64(integer_value(t))
    } else if float_text(t) {
        &&& kind == NumberKind::Float(decimal_to_f64(t))
        &&& !overflow
    } else {
        &&& kind is Symbol
        &&& !overflow
    }
}

// ===================================================================
// Exec model
// ===================================================================

/// Models core's `u8::is_ascii_graphic` (`matches!(*self, b'!'..=b'~')`).
pub fn is_ascii_graphic(byte: u8) -> (r: bool)
    ensures
        r == (b'!' <= byte <= b'~'),
{
    byte >= b'!' && byte <= b'~'
}

/// Models numeric_scanner.rs:134 fn is_utf8_start
/// (`(0xc0..=0xf7).contains(&byte)`).
pub fn is_utf8_start(byte: u8) -> (r: bool)
    ensures
        r == (0xc0 <= byte <= 0xf7),
{
    0xc0 <= byte && byte <= 0xf7
}

/// Models numeric_scanner.rs:139 fn is_symbol_continuation.
pub fn is_symbol_continuation(byte: u8) -> (r: bool)
    ensures
        r == !clips_delimiter(byte),
{
    !matches!(byte, b'<' | b'"' | b'(' | b')' | b'&' | b'|' | b'~' | b' ' | b';') && (
    is_ascii_graphic(byte) || is_utf8_start(byte) || (0x80 <= byte && byte <= 0xbf))
}

pub open spec fn number_delimiter_spec(byte: Option<u8>, phase: NumberPhase) -> bool {
    match byte {
        None => true,
        Some(b) => listed_delimiter(b) || (!(b'!' <= b <= b'~') && (phase == NumberPhase::Sign
            || !(0xc0 <= b <= 0xf7))),
    }
}

/// Models numeric_scanner.rs:146 fn number_delimiter.
fn number_delimiter(byte: Option<u8>, phase: NumberPhase) -> (r: bool)
    ensures
        r == number_delimiter_spec(byte, phase),
{
    match byte {
        None | Some(b'<' | b'"' | b'(' | b')' | b'&' | b'|' | b'~' | b' ' | b';') => true,
        Some(byte) => !is_ascii_graphic(byte) && (phase == NumberPhase::Sign || !is_utf8_start(
            byte,
        )),
    }
}

// ===================================================================
// Invariant vocabulary for the scan loop
// ===================================================================

/// What the bytes read so far say about the phase (a declarative reading
/// of each `NumberPhase` variant).
pub open spec fn phase_inv(phase: NumberPhase, t: Seq<u8>) -> bool {
    match phase {
        NumberPhase::Sign => t.len() == 0,
        NumberPhase::Integral => t.len() >= 1 && !has_point(t) && !has_exp(t),
        NumberPhase::Decimal => has_point(t) && !has_exp(t),
        NumberPhase::ExponentStart => t.len() >= 1 && is_exp_marker(t.last()),
        NumberPhase::ExponentValue => t.len() >= 2 && has_exp(t) && !is_exp_marker(t.last()),
    }
}

pub open spec fn scan_inv(
    s: Seq<u8>,
    c: int,
    phase: NumberPhase,
    mantissa_digit: bool,
    floating: bool,
) -> bool {
    &&& 0 <= c <= s.len()
    &&& viable(s.subrange(0, c))
    &&& phase_inv(phase, s.subrange(0, c))
    &&& mantissa_digit == digit_before_exp(s.subrange(0, c))
    &&& floating == (has_point(s.subrange(0, c)) || has_exp(s.subrange(0, c)))
}

/// `mantissa_digit` after the adjustment at numeric_scanner.rs:75-80.
pub open spec fn final_mantissa_digit(phase: NumberPhase, t: Seq<u8>) -> bool {
    digit_before_exp(t) && !(phase == NumberPhase::ExponentStart || (phase
        == NumberPhase::ExponentValue && is_sign(t.last())))
}

// ===================================================================
// Lemmas
// ===================================================================

pub proof fn lemma_empty_prefix(t: Seq<u8>)
    requires
        t.len() == 0,
    ensures
        viable(t),
        !has_point(t),
        !has_exp(t),
        !digit_before_exp(t),
{
}

/// How each predicate changes when a byte is appended.
pub proof fn lemma_push(t: Seq<u8>, x: u8)
    ensures
        t.push(x).last() == x,
        has_point(t.push(x)) == (has_point(t) || is_point(x)),
        has_exp(t.push(x)) == (has_exp(t) || is_exp_marker(x)),
        digit_before_exp(t.push(x)) == (digit_before_exp(t) || (is_digit(x) && !has_exp(t))),
        viable(t.push(x)) == (viable(t) && num_char(x) && (is_sign(x) && t.len() >= 1
            ==> is_exp_marker(t.last())) && (is_point(x) ==> !has_point(t) && !has_exp(t)) && (
        is_exp_marker(x) ==> !has_exp(t))),
{
    let u = t.push(x);
    let n = t.len() as int;
    assert(forall|i: int| 0 <= i < n ==> u[i] == t[i]);
    assert(u[n] == x);
    // has_point
    if has_point(u) {
        let i = choose|i: int| 0 <= i < u.len() && is_point(#[trigger] u[i]);
        if i < n {
            assert(is_point(t[i]));
        }
    }
    if has_point(t) {
        let i = choose|i: int| 0 <= i < t.len() && is_point(#[trigger] t[i]);
        assert(is_point(u[i]));
    }
    if is_point(x) {
        assert(is_point(u[n]));
    }
    // has_exp
    if has_exp(u) {
        let i = choose|i: int| 0 <= i < u.len() && is_exp_marker(#[trigger] u[i]);
        if i < n {
            assert(is_exp_marker(t[i]));
        }
    }
    if has_exp(t) {
        let i = choose|i: int| 0 <= i < t.len() && is_exp_marker(#[trigger] t[i]);
        assert(is_exp_marker(u[i]));
    }
    if is_exp_marker(x) {
        assert(is_exp_marker(u[n]));
    }
    // digit_before_exp
    if digit_before_exp(u) {
        let i = choose|i: int|
            0 <= i < u.len() && is_digit(#[trigger] u[i]) && forall|j: int|
                0 <= j < i ==> !is_exp_marker(#[trigger] u[j]);
        if i < n {
            assert(is_digit(t[i]));
            assert forall|j: int| 0 <= j < i implies !is_exp_marker(#[trigger] t[j]) by {
                assert(u[j] == t[j]);
            }
            assert(digit_before_exp(t));
        } else {
            assert(i == n);
            assert(is_digit(x));
            if has_exp(t) {
                let j = choose|j: int| 0 <= j < t.len() && is_exp_marker(#[trigger] t[j]);
                assert(is_exp_marker(u[j]));
            }
        }
    }
    if digit_before_exp(t) {
        let i = choose|i: int|
            0 <= i < t.len() && is_digit(#[trigger] t[i]) && forall|j: int|
                0 <= j < i ==> !is_exp_marker(#[trigger] t[j]);
        assert(is_digit(u[i]));
        assert forall|j: int| 0 <= j < i implies !is_exp_marker(#[trigger] u[j]) by {
            assert(u[j] == t[j]);
        }
    }
    if is_digit(x) && !has_exp(t) {
        assert(is_digit(u[n]));
        assert forall|j: int| 0 <= j < n implies !is_exp_marker(#[trigger] u[j]) by {
            assert(u[j] == t[j]);
        }
    }
    // viable
    if viable(u) {
        assert forall|i: int| 0 <= i < t.len() implies num_char(#[trigger] t[i]) by {
            assert(num_char(u[i]));
        }
        assert forall|i: int| 1 <= i < t.len() && is_sign(#[trigger] t[i]) implies is_exp_marker(
            t[i - 1],
        ) by {
            assert(is_sign(u[i]));
        }
        assert forall|i: int, j: int|
            0 <= i < j < t.len() && is_point(#[trigger] t[i]) implies !is_point(#[trigger] t[j]) by {
            assert(is_point(u[i]));
            assert(u[j] == t[j]);
        }
        assert forall|i: int, j: int|
            0 <= i < j < t.len() && is_exp_marker(#[trigger] t[i]) implies !is_exp_marker(
            #[trigger] t[j],
        ) && !is_point(t[j]) by {
            assert(is_exp_marker(u[i]));
            assert(u[j] == t[j]);
        }
        assert(num_char(u[n]));
        if is_sign(x) && t.len() >= 1 {
            assert(is_sign(u[n]));
        }
        if is_point(x) {
            if has_point(t) {
                let i = choose|i: int| 0 <= i < t.len() && is_point(#[trigger] t[i]);
                assert(is_point(u[i]));
                assert(is_point(u[n]));
            }
            if has_exp(t) {
                let i = choose|i: int| 0 <= i < t.len() && is_exp_marker(#[trigger] t[i]);
                assert(is_exp_marker(u[i]));
                assert(is_point(u[n]));
            }
        }
        if is_exp_marker(x) {
            if has_exp(t) {
                let i = choose|i: int| 0 <= i < t.len() && is_exp_marker(#[trigger] t[i]);
                assert(is_exp_marker(u[i]));
                assert(is_exp_marker(u[n]));
            }
        }
    }
    if viable(t) && num_char(x) && (is_sign(x) && t.len() >= 1 ==> is_exp_marker(t.last())) && (
    is_point(x) ==> !has_point(t) && !has_exp(t)) && (is_exp_marker(x) ==> !has_exp(t)) {
        assert forall|i: int| 0 <= i < u.len() implies num_char(#[trigger] u[i]) by {
            if i < n {
                assert(num_char(t[i]));
            }
        }
        assert forall|i: int| 1 <= i < u.len() && is_sign(#[trigger] u[i]) implies is_exp_marker(
            u[i - 1],
        ) by {
            if i < n {
                assert(is_sign(t[i]));
            }
        }
        assert forall|i: int, j: int|
            0 <= i < j < u.len() && is_point(#[trigger] u[i]) implies !is_point(#[trigger] u[j]) by {
            assert(is_point(t[i]));
            if j < n {
                assert(u[j] == t[j]);
            } else {
                assert(has_point(t));
            }
        }
        assert forall|i: int, j: int|
            0 <= i < j < u.len() && is_exp_marker(#[trigger] u[i]) implies !is_exp_marker(
            #[trigger] u[j],
        ) && !is_point(u[j]) by {
            assert(is_exp_marker(t[i]));
            if j < n {
                assert(u[j] == t[j]);
            } else {
                assert(has_exp(t));
            }
        }
    }
}

/// Numeric prefixes are closed under taking prefixes.
pub proof fn lemma_viable_prefix(t: Seq<u8>, n: int)
    requires
        viable(t),
        0 <= n <= t.len(),
    ensures
        viable(t.subrange(0, n)),
{
    let u = t.subrange(0, n);
    assert forall|i: int| 0 <= i < u.len() implies num_char(#[trigger] u[i]) by {
        assert(num_char(t[i]));
    }
    assert forall|i: int| 1 <= i < u.len() && is_sign(#[trigger] u[i]) implies is_exp_marker(
        u[i - 1],
    ) by {
        assert(is_sign(t[i]));
    }
    assert forall|i: int, j: int|
        0 <= i < j < u.len() && is_point(#[trigger] u[i]) implies !is_point(#[trigger] u[j]) by {
        assert(is_point(t[i]));
        assert(u[j] == t[j]);
    }
    assert forall|i: int, j: int|
        0 <= i < j < u.len() && is_exp_marker(#[trigger] u[i]) implies !is_exp_marker(
        #[trigger] u[j],
    ) && !is_point(u[j]) by {
        assert(is_exp_marker(t[i]));
        assert(u[j] == t[j]);
    }
}

/// Necessary conditions of an INTEGER token.
pub proof fn lemma_integer_facts(t: Seq<u8>)
    requires
        integer_text(t),
    ensures
        viable(t),
        !has_point(t),
        !has_exp(t),
        digit_before_exp(t),
{
    let n = t.len() as int;
    let a = sign_width(t, 0, n);
    assert forall|i: int| 0 <= i < n implies (is_digit(#[trigger] t[i]) || (i == 0 && is_sign(
        t[i],
    ))) by {
        if i >= a {
            assert(is_digit(t[i]));
        }
    }
    assert(is_digit(t[n - 1]));
    assert(forall|j: int| 0 <= j < n - 1 ==> !is_exp_marker(#[trigger] t[j]));
}

/// Necessary conditions of a FLOAT token.
pub proof fn lemma_float_facts(t: Seq<u8>)
    requires
        float_text(t),
    ensures
        viable(t),
        digit_before_exp(t),
        has_point(t) || has_exp(t),
        has_exp(t) ==> is_digit(t.last()),
        forall|i: int| 0 <= i < t.len() ==> num_char(#[trigger] t[i]),
{
    let n = t.len() as int;
    let (p, k) = choose|p: int, k: int| #[trigger] float_split(t, p, k);
    let a = sign_width(t, 0, n);
    let exponent = exponent_at(t, k, n);
    let b = if exponent {
        k + 1 + sign_width(t, k + 1, n)
    } else {
        n
    };
    // Layout: [0, a) sign, [a, k) mantissa (point only at p), then
    // optionally e at k, an optional sign at k + 1, digits [b, n).
    assert(exponent ==> b < n && digits_in(t, b, n));
    assert(!exponent ==> k == n && p < k);
    assert forall|i: int| a <= i < k && i != p implies is_digit(#[trigger] t[i]) by {
        if p == k {
            assert(digits_in(t, a, k));
        } else if i < p {
            assert(digits_in(t, a, p));
        } else {
            assert(digits_in(t, p + 1, k));
        }
    }
    assert forall|i: int|
        0 <= i < n implies #[trigger] num_char(t[i]) && (is_sign(t[i]) ==> (i == 0 || (exponent
            && i == k + 1))) && (is_point(t[i]) ==> i == p && p < k) && (is_exp_marker(t[i]) ==> (
        exponent && i == k)) by {
        if i < a {
            assert(i == 0 && is_sign(t[0]));
        } else if i < k {
            if i == p {
                assert(p < k ==> is_point(t[p]));
            } else {
                assert(is_digit(t[i]));
            }
        } else if exponent {
            if i == k {
            } else if i < b {
                assert(i == k + 1 && is_sign(t[i]));
            } else {
                assert(is_digit(t[i]));
            }
        }
    }
    // viable
    assert forall|i: int| 1 <= i < n && is_sign(#[trigger] t[i]) implies is_exp_marker(t[i - 1]) by {
        assert(num_char(t[i]));
    }
    assert forall|i: int, j: int|
        0 <= i < j < n && is_point(#[trigger] t[i]) implies !is_point(#[trigger] t[j]) by {
        assert(num_char(t[i]));
        assert(num_char(t[j]));
    }
    assert forall|i: int, j: int|
        0 <= i < j < n && is_exp_marker(#[trigger] t[i]) implies !is_exp_marker(#[trigger] t[j])
            && !is_point(t[j]) by {
        assert(num_char(t[i]));
        assert(num_char(t[j]));
    }
    // a digit before the exponent
    let d = if a == p {
        a + 1
    } else {
        a
    };
    assert(a <= d < k && d != p);
    assert(is_digit(t[d]));
    assert forall|j: int| 0 <= j < d implies !is_exp_marker(#[trigger] t[j]) by {
        assert(num_char(t[j]));
    }
    // a point or an exponent
    if exponent {
        assert(is_exp_marker(t[k]));
    } else {
        assert(is_point(t[p]));
    }
    // an exponent ends in a digit
    if has_exp(t) {
        let i = choose|i: int| 0 <= i < n && is_exp_marker(#[trigger] t[i]);
        assert(num_char(t[i]));
        assert(exponent);
        assert(is_digit(t[n - 1]));
    }
}

/// INTEGER and FLOAT are disjoint.
pub proof fn lemma_integer_not_float(t: Seq<u8>)
    requires
        integer_text(t),
    ensures
        !float_text(t),
{
    lemma_integer_facts(t);
    if float_text(t) {
        lemma_float_facts(t);
    }
}

/// The classification performed after the scan loop
/// (numeric_scanner.rs:103-116) is exactly the documented one.
pub proof fn lemma_classify(t: Seq<u8>, phase: NumberPhase, floating: bool)
    requires
        viable(t),
        phase_inv(phase, t),
        floating == (has_point(t) || has_exp(t)),
    ensures
        integer_text(t) == (final_mantissa_digit(phase, t) && !floating),
        float_text(t) == (final_mantissa_digit(phase, t) && floating),
{
    let n = t.len() as int;
    let a = sign_width(t, 0, n);
    let md = digit_before_exp(t);
    if integer_text(t) {
        lemma_integer_facts(t);
        lemma_integer_not_float(t);
    }
    if float_text(t) {
        lemma_float_facts(t);
    }
    match phase {
        NumberPhase::Sign => {
            lemma_empty_prefix(t);
        },
        NumberPhase::Integral => {
            // every byte from `a` on is a digit
            assert forall|i: int| a <= i < n implies is_digit(#[trigger] t[i]) by {
                assert(num_char(t[i]));
                assert(!is_point(t[i]));
                assert(!is_exp_marker(t[i]));
                if i >= 1 && is_sign(t[i]) {
                    assert(!is_exp_marker(t[i - 1]));
                }
            }
            if md {
                let i = choose|i: int|
                    0 <= i < n && is_digit(#[trigger] t[i]) && forall|j: int|
                        0 <= j < i ==> !is_exp_marker(#[trigger] t[j]);
                assert(a <= i);
                assert(integer_text(t));
            } else {
                if a < n {
                    assert(is_digit(t[a]));
                    assert(forall|j: int| 0 <= j < a ==> !is_exp_marker(#[trigger] t[j]));
                    assert(digit_before_exp(t));
                }
            }
        },
        NumberPhase::Decimal => {
            if md {
                let p = choose|p: int| 0 <= p < n && is_point(#[trigger] t[p]);
                let i = choose|i: int|
                    0 <= i < n && is_digit(#[trigger] t[i]) && forall|j: int|
                        0 <= j < i ==> !is_exp_marker(#[trigger] t[j]);
                assert forall|j: int| a <= j < n && j != p implies is_digit(#[trigger] t[j]) by {
                    assert(num_char(t[j]));
                    assert(!is_exp_marker(t[j]));
                    if j < p {
                        assert(!is_point(t[j]));
                    } else {
                        assert(!is_point(t[j]));
                    }
                    if j >= 1 && is_sign(t[j]) {
                        assert(!is_exp_marker(t[j - 1]));
                    }
                }
                assert(a <= p);
                assert(a <= i && i != p);
                assert(digits_in(t, a, p));
                assert(digits_in(t, p + 1, n));
                assert(mantissa_at(t, a, p, n));
                assert(float_split(t, p, n));
            }
        },
        NumberPhase::ExponentStart => {
            assert(is_exp_marker(t[n - 1]));
            assert(has_exp(t));
        },
        NumberPhase::ExponentValue => {
            if md && !is_sign(t.last()) {
                let q = choose|q: int| 0 <= q < n && is_exp_marker(#[trigger] t[q]);
                let i = choose|i: int|
                    0 <= i < n && is_digit(#[trigger] t[i]) && forall|j: int|
                        0 <= j < i ==> !is_exp_marker(#[trigger] t[j]);
                assert(i < q) by {
                    if i > q {
                        assert(!is_exp_marker(t[q]));
                    }
                }
                assert(a <= i);
                // after the exponent marker: an optional sign, then digits
                assert forall|j: int| q + 1 <= j < n implies #[trigger] num_char(t[j]) && !is_point(
                    t[j],
                ) && !is_exp_marker(t[j]) && (is_sign(t[j]) ==> j == q + 1) by {
                    assert(num_char(t[j]));
                    if is_sign(t[j]) && j != q + 1 {
                        assert(is_exp_marker(t[j - 1]));
                        assert(q < j - 1);
                    }
                }
                assert(n - 1 > q);
                assert(is_digit(t[n - 1]));
                let sw = sign_width(t, q + 1, n);
                assert(q + 1 + sw < n);
                assert forall|j: int| q + 1 + sw <= j < n implies is_digit(#[trigger] t[j]) by {
                    assert(num_char(t[j]));
                }
                assert(exponent_at(t, q, n));
                // before the exponent marker: digits and at most one point
                assert forall|j: int| a <= j < q implies #[trigger] num_char(t[j]) && !is_sign(t[j])
                    && !is_exp_marker(t[j]) by {
                    assert(num_char(t[j]));
                    if is_sign(t[j]) && j >= 1 {
                        assert(is_exp_marker(t[j - 1]));
                    }
                }
                if has_point(t) {
                    let p = choose|p: int| 0 <= p < n && is_point(#[trigger] t[p]);
                    assert(p < q) by {
                        if p > q {
                            assert(!is_point(t[p]));
                        }
                    }
                    assert(a <= p);
                    assert forall|j: int| a <= j < q && j != p implies is_digit(#[trigger] t[j]) by {
                        assert(num_char(t[j]));
                        if j < p {
                            assert(!is_point(t[j]));
                        } else {
                            assert(!is_point(t[j]));
                        }
                    }
                    assert(digits_in(t, a, p));
                    assert(digits_in(t, p + 1, q));
                    assert(mantissa_at(t, a, p, q));
                    assert(float_split(t, p, q));
                } else {
                    assert forall|j: int| a <= j < q implies is_digit(#[trigger] t[j]) by {
                        assert(num_char(t[j]));
                        assert(!is_point(t[j]));
                    }
                    assert(mantissa_at(t, a, q, q));
                    assert(float_split(t, q, q));
                }
            }
        },
    }
}

/// Every FLOAT token is in the grammar `f64::from_str` documents, so the
/// `expect` at numeric_scanner.rs:110 cannot panic.
pub proof fn lemma_float_is_rust_f64(t: Seq<u8>)
    requires
        float_text(t),
    ensures
        rust_f64_text(t),
{
    let n = t.len() as int;
    let (p, k) = choose|p: int, k: int| #[trigger] float_split(t, p, k);
    let a = sign_width(t, 0, n);
    assert(rust_number_split(t, a, p, k));
}

/// ASCII text is valid UTF-8 (vstd's definition), so the `expect` at
/// numeric_scanner.rs:108 cannot panic.
pub proof fn lemma_ascii_is_utf8(t: Seq<u8>)
    requires
        forall|i: int| 0 <= i < t.len() ==> #[trigger] t[i] < 0x80,
    ensures
        valid_utf8(t),
    decreases t.len(),
{
    if t.len() > 0 {
        let b = t[0];
        assert(b < 0x80);
        assert((b & 0x7Fu8) as u32 <= 0x7Fu32) by (bit_vector);
        assert(valid_first_scalar(t));
        let rest = pop_first_scalar(t);
        assert(rest =~= t.subrange(1, t.len() as int));
        assert forall|i: int| 0 <= i < rest.len() implies #[trigger] rest[i] < 0x80 by {
            assert(rest[i] == t[i + 1]);
        }
        lemma_ascii_is_utf8(rest);
    }
}

/// In valid UTF-8, a continuation byte never follows an ASCII byte.
pub proof fn lemma_utf8_continuation_follows_non_ascii(s: Seq<u8>, i: int)
    requires
        valid_utf8(s),
        1 <= i < s.len(),
        is_continuation_byte(s[i]),
    ensures
        s[i - 1] >= 0x80,
    decreases s.len(),
{
    let w = length_of_first_scalar(s);
    let rest = pop_first_scalar(s);
    assert(1 <= w <= 4 && w <= s.len());
    assert(rest =~= s.subrange(w, s.len() as int));
    if i < w {
        // inside the first sequence: s[i - 1] is its leading byte or a
        // continuation byte
        assert(w >= 2);
    } else if i == w {
        // s[i] starts the next scalar
        assert(valid_utf8(rest));
        reveal_with_fuel(valid_utf8, 2);
        assert(rest.len() > 0 && valid_first_scalar(rest));
        assert(rest[0] == s[i]);
        assert(false);
    } else {
        assert(rest[i - w] == s[i]);
        assert(rest[i - w - 1] == s[i - 1]);
        lemma_utf8_continuation_follows_non_ascii(rest, i - w);
    }
}

/// The number-scanning exception to the documented boundary never arises
/// for the callers' inputs: valid UTF-8 that is empty or starts with an
/// ASCII byte.
pub proof fn lemma_callers_domain_has_no_utf8_stop(s: Seq<u8>)
    requires
        valid_utf8(s),
        s.len() == 0 || s[0] < 0x80,
    ensures
        !has_utf8_stop(s),
{
    if has_utf8_stop(s) {
        let c = choose|c: int| #[trigger] stops_at_utf8_byte(s, c);
        if c > 0 {
            let t = s.subrange(0, c);
            assert(num_char(t[c - 1]));
            assert(t[c - 1] == s[c - 1]);
            lemma_utf8_continuation_follows_non_ascii(s, c);
        }
    }
}

/// The longest numeric prefix is unique.
pub proof fn lemma_utf8_stop_unique(s: Seq<u8>, c1: int, c2: int)
    requires
        0 <= c1 <= c2 < s.len(),
        viable(s.subrange(0, c2)),
        !viable(s.subrange(0, c1 + 1)),
    ensures
        c1 == c2,
{
    if c1 < c2 {
        lemma_viable_prefix(s.subrange(0, c2), c1 + 1);
        assert(s.subrange(0, c2).subrange(0, c1 + 1) =~= s.subrange(0, c1 + 1));
    }
}

/// A token that extends past a non-numeric prefix is a symbol.
pub proof fn lemma_symbol_beyond_break(s: Seq<u8>, c0: int, c: int)
    requires
        0 <= c0 < c <= s.len(),
        !viable(s.subrange(0, c0 + 1)),
    ensures
        !integer_text(s.subrange(0, c)),
        !float_text(s.subrange(0, c)),
{
    let t = s.subrange(0, c);
    assert(t.subrange(0, c0 + 1) =~= s.subrange(0, c0 + 1));
    if integer_text(t) {
        lemma_integer_facts(t);
        lemma_viable_prefix(t, c0 + 1);
    }
    if float_text(t) {
        lemma_float_facts(t);
        lemma_viable_prefix(t, c0 + 1);
    }
}

pub proof fn lemma_digits_value_nonneg(d: Seq<u8>)
    requires
        digits_in(d, 0, d.len() as int),
    ensures
        digits_value(d) >= 0,
    decreases d.len(),
{
    if d.len() > 0 {
        let e = d.drop_last();
        assert forall|i: int| 0 <= i < e.len() implies is_digit(#[trigger] e[i]) by {
            assert(e[i] == d[i]);
        }
        lemma_digits_value_nonneg(e);
        assert(is_digit(d[d.len() - 1]));
    }
}

/// Appending digits never decreases the value.
pub proof fn lemma_digits_value_prefix(d: Seq<u8>, n: int)
    requires
        digits_in(d, 0, d.len() as int),
        0 <= n <= d.len(),
    ensures
        digits_value(d.subrange(0, n)) <= digits_value(d),
    decreases d.len(),
{
    if n == d.len() {
        assert(d.subrange(0, n) =~= d);
    } else {
        let e = d.drop_last();
        assert forall|i: int| 0 <= i < e.len() implies is_digit(#[trigger] e[i]) by {
            assert(e[i] == d[i]);
        }
        lemma_digits_value_prefix(e, n);
        assert(e.subrange(0, n) =~= d.subrange(0, n));
        lemma_digits_value_nonneg(e);
        assert(is_digit(d[d.len() - 1]));
    }
}

pub proof fn lemma_digits_value_step(d: Seq<u8>, i: int)
    requires
        0 <= i < d.len(),
    ensures
        digits_value(d.subrange(0, i + 1)) == 10 * digits_value(d.subrange(0, i)) + (d[i] as int
            - b'0' as int),
{
    let u = d.subrange(0, i + 1);
    assert(u.drop_last() =~= d.subrange(0, i));
    assert(u.last() == d[i]);
}

// ===================================================================
// Exec model of scan_integer (numeric_scanner.rs:156)
// ===================================================================

/// Models `<[u8]>::strip_prefix` with a one-byte prefix (core: "If the
/// slice starts with `prefix`, returns the subslice after the prefix,
/// wrapped in `Some`"), as called at numeric_scanner.rs:159-160.
fn strip_prefix(bytes: &[u8], prefix: u8) -> (r: Option<&[u8]>)
    ensures
        match r {
            Some(rest) => bytes@.len() > 0 && bytes@[0] == prefix && rest@ == bytes@.subrange(
                1,
                bytes@.len() as int,
            ),
            None => !(bytes@.len() > 0 && bytes@[0] == prefix),
        },
{
    if bytes.len() > 0 && bytes[0] == prefix {
        Some(&bytes[1..])
    } else {
        None
    }
}

/// Models core's `i64::wrapping_sub_unsigned` ("Wrapping (modular)
/// subtraction with an unsigned integer. Computes `self - rhs`, wrapping
/// around at the boundary of the type."): `lhs - rhs` is at most
/// `i64::MAX` and at least `i64::MIN - u64::MAX`, so one addition of 2^64
/// brings any underflow back into range.
fn wrapping_sub_unsigned(lhs: i64, rhs: u64) -> (r: i64)
    ensures
        r as int == if lhs - rhs < i64::MIN {
            lhs - rhs + 0x1_0000_0000_0000_0000
        } else {
            lhs - rhs
        },
{
    let difference = lhs as i128 - rhs as i128;
    if difference < i64::MIN as i128 {
        (difference + 0x1_0000_0000_0000_0000i128) as i64
    } else {
        difference as i64
    }
}

/// Models numeric_scanner.rs:156 fn scan_integer. The `for` loop over
/// `digits.unwrap_or(bytes)` is a `while` loop over its indices.
fn scan_integer(bytes: &[u8]) -> (r: (i64, bool))
    requires
        integer_text(bytes@),
    ensures
        r.0 as int == clamp_i64(integer_value(bytes@)),
        r.1 == out_of_i64(integer_value(bytes@)),
{
    let ghost s = bytes@;
    let ghost a = sign_width(s, 0, s.len() as int);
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
    assert(limit == if negative {
        0x8000_0000_0000_0000u64
    } else {
        0x7fff_ffff_ffff_ffffu64
    }) by (bit_vector)
        requires
            limit == if negative {
                1_u64 << 63
            } else {
                i64::MAX as u64
            },
    ;
    let mut magnitude = 0_u64;
    let digits = digits.unwrap_or(bytes);
    let ghost d = digits@;
    assert(d =~= s.subrange(a, s.len() as int));
    assert forall|i: int| 0 <= i < d.len() implies is_digit(#[trigger] d[i]) by {
        assert(d[i] == s[i + a]);
    }
    let ghost value = integer_value(s);
    assert(value == if negative {
        -digits_value(d)
    } else {
        digits_value(d)
    });
    let mut index: usize = 0;
    assert(d.subrange(0, 0) =~= Seq::<u8>::empty());
    while index < digits.len()
        invariant
            d == digits@,
            value == integer_value(bytes@),
            digits_in(d, 0, d.len() as int),
            0 <= index <= d.len(),
            magnitude as int == digits_value(d.subrange(0, index as int)),
            magnitude <= limit,
            limit == if negative {
                0x8000_0000_0000_0000u64
            } else {
                0x7fff_ffff_ffff_ffffu64
            },
            value == if negative {
                -digits_value(d)
            } else {
                digits_value(d)
            },
        decreases d.len() - index,
    {
        let digit = digits[index];
        assert(is_digit(digit));
        proof {
            lemma_digits_value_step(d, index as int);
            lemma_digits_value_prefix(d, index as int + 1);
        }
        match magnitude.checked_mul(10).and_then(
            |value: u64|
                -> (next: Option<u64>)
                ensures
                    next == (if value + (digit - b'0') > u64::MAX {
                        None
                    } else {
                        Some((value + (digit - b'0')) as u64)
                    }),
                { value.checked_add(u64::from(digit - b'0')) },
        ) {
            Some(value) if value <= limit => magnitude = value,
            _ => {
                proof {
                    let next = digits_value(d.subrange(0, index as int + 1));
                    assert(next == 10 * magnitude + (digit - b'0'));
                    assert(next > limit);
                    lemma_digits_value_prefix(d, index as int + 1);
                    assert(out_of_i64(value));
                }
                return (
                    if negative {
                        i64::MIN
                    } else {
                        i64::MAX
                    },
                    true,
                );
            },
        }
        index += 1;
    }
    assert(d.subrange(0, d.len() as int) =~= d);
    let value = if negative {
        wrapping_sub_unsigned(0_i64, magnitude)
    } else {
        i64::try_from(magnitude).expect("magnitude was checked against i64::MAX")
    };
    (value, false)
}

// ===================================================================
// Exec model of scan_number (numeric_scanner.rs:44)
// ===================================================================

// TRUSTED: models numeric_scanner.rs:108-110,
// `std::str::from_utf8(bytes).expect("numeric grammar is ASCII")` followed
// by `text.parse().expect("scanned decimal float parses")`. vstd has no
// specification of `str::from_utf8` or `f64::from_str`. Trusted: per the
// core documentation, `from_utf8` succeeds on valid UTF-8 and
// `f64::from_str` succeeds on every string of its documented grammar
// (`rust_f64_text`), returning a value determined by the text
// (`decimal_to_f64`, uninterpreted). The preconditions are the panic
// freedom of the two `expect`s and are proved at the call site.
#[verifier::external_body]
fn parse_decimal_float(bytes: &[u8]) -> (value: f64)
    requires
        valid_utf8(bytes@),
        rust_f64_text(bytes@),
    ensures
        value == decimal_to_f64(bytes@),
{
    let text = std::str::from_utf8(bytes).expect("numeric grammar is ASCII");
    text.parse().expect("scanned decimal float parses")
}

/// Models numeric_scanner.rs:44 fn scan_number. The `match`, its arms
/// and guards, the `loop`, the symbol tail and the classification are
/// transcribed one to one; `while input.get(cursor).copied()
/// .is_some_and(is_symbol_continuation)` is written as a `match` on
/// `input.get(cursor).copied()` because vstd has no specification of
/// `Option::is_some_and`.
pub fn scan_number(input: &[u8]) -> (r: NumberScan)
    ensures
        r.consumed <= input@.len(),
        forall|i: int| 0 <= i < r.consumed ==> !clips_delimiter(#[trigger] input@[i]),
        kind_spec(input@.subrange(0, r.consumed as int), r.kind, r.integer_overflow),
        !has_utf8_stop(input@) ==> is_token_end(input@, r.consumed as int),
        has_utf8_stop(input@) ==> stops_at_utf8_byte(input@, r.consumed as int),
        valid_utf8(input@) && (input@.len() == 0 || input@[0] < 0x80) ==> is_token_end(
            input@,
            r.consumed as int,
        ),
{
    let ghost s = input@;
    proof {
        assert(s.len() == input.len());
        if valid_utf8(s) && (s.len() == 0 || s[0] < 0x80) {
            lemma_callers_domain_has_no_utf8_stop(s);
        }
        lemma_empty_prefix(s.subrange(0, 0));
    }
    let mut cursor = 0;
    let mut phase = NumberPhase::Sign;
    let mut mantissa_digit = false;
    let mut floating = false;
    loop
        invariant_except_break
            s == input@,
            s.len() == input.len(),
            valid_utf8(s) && (s.len() == 0 || s[0] < 0x80) ==> !has_utf8_stop(s),
            scan_inv(s, cursor as int, phase, mantissa_digit, floating),
        ensures
            s == input@,
            s.len() == input.len(),
            valid_utf8(s) && (s.len() == 0 || s[0] < 0x80) ==> !has_utf8_stop(s),
            0 <= cursor <= s.len(),
            viable(s.subrange(0, cursor as int)),
            phase_inv(phase, s.subrange(0, cursor as int)),
            floating == (has_point(s.subrange(0, cursor as int)) || has_exp(
                s.subrange(0, cursor as int),
            )),
            mantissa_digit == final_mantissa_digit(phase, s.subrange(0, cursor as int)),
            cursor == s.len() || number_delimiter_spec(Some(s[cursor as int]), phase),
        decreases s.len() - cursor,
    {
        let ghost t = s.subrange(0, cursor as int);
        let ghost old_phase = phase;
        let byte = input.get(cursor).copied();
        proof {
            if cursor < s.len() {
                lemma_push(t, s[cursor as int]);
                assert(s.subrange(0, cursor + 1) =~= t.push(s[cursor as int]));
            }
            if old_phase == NumberPhase::ExponentStart {
                assert(has_exp(t)) by {
                    assert(is_exp_marker(t[t.len() - 1]));
                }
            }
        }
        match (phase, byte) {
            (NumberPhase::Sign, Some(b'+' | b'-')) => phase = NumberPhase::Integral,
            (NumberPhase::Sign | NumberPhase::Integral, Some(b'0'..=b'9')) => {
                phase = NumberPhase::Integral;
                mantissa_digit = true;
            },
            (NumberPhase::Sign | NumberPhase::Integral, Some(b'.')) => {
                phase = NumberPhase::Decimal;
                floating = true;
            },
            (NumberPhase::Decimal, Some(b'0'..=b'9')) => mantissa_digit = true,
            (
                NumberPhase::Sign | NumberPhase::Integral | NumberPhase::Decimal,
                Some(b'e' | b'E'),
            ) => {
                phase = NumberPhase::ExponentStart;
                floating = true;
            },
            (NumberPhase::ExponentStart, Some(b'0'..=b'9' | b'+' | b'-')) => {
                phase = NumberPhase::ExponentValue;
            },
            (NumberPhase::ExponentValue, Some(b'0'..=b'9')) => {},
            _ if number_delimiter(byte, phase) => {
                // An exponent without digits leaves a symbol.
                if phase == NumberPhase::ExponentStart || (phase == NumberPhase::ExponentValue
                    && matches!(input[cursor - 1], b'+' | b'-')) {
                    mantissa_digit = false;
                }
                break;
            },
            _ => {
                // Any other byte turns the whole token into a symbol.
                let ghost c0 = cursor as int;
                proof {
                    assert(!viable(s.subrange(0, c0 + 1)));
                    assert(!clips_delimiter(s[c0]));
                    assert forall|i: int| 0 <= i <= c0 implies !clips_delimiter(#[trigger] s[i]) by {
                        if i < c0 {
                            assert(num_char(t[i]));
                        }
                    }
                }
                cursor += 1;
                while match input.get(cursor).copied() {
                    Some(byte) => is_symbol_continuation(byte),
                    None => false,
                }
                    invariant
                        s == input@,
                        s.len() == input.len(),
                        c0 < cursor <= s.len(),
                        !viable(s.subrange(0, c0 + 1)),
                        viable(s.subrange(0, c0)),
                        forall|i: int| 0 <= i <= c0 ==> !clips_delimiter(#[trigger] s[i]),
                        forall|i: int| c0 < i < cursor ==> !clips_delimiter(#[trigger] s[i]),
                    decreases s.len() - cursor,
                {
                    cursor += 1;
                }
                proof {
                    lemma_symbol_beyond_break(s, c0, cursor as int);
                    // the boundary is the documented one, so no UTF-8
                    // exception applies
                    if has_utf8_stop(s) {
                        let c = choose|c: int| #[trigger] stops_at_utf8_byte(s, c);
                        if c <= c0 {
                            lemma_utf8_stop_unique(s, c, c0);
                        } else {
                            lemma_utf8_stop_unique(s, c0, c);
                        }
                        assert(false);
                    }
                }
                return NumberScan { consumed: cursor, kind: NumberKind::Symbol, integer_overflow: false };
            },
        }
        cursor += 1;
    }
    let bytes = &input[..cursor];
    let ghost t = s.subrange(0, cursor as int);
    proof {
        assert(bytes@ == t);
        lemma_classify(t, phase, floating);
    }
    let (kind, integer_overflow) = if !mantissa_digit {
        (NumberKind::Symbol, false)
    } else if floating {
        // The grammar admits only ASCII decimal floats, which Rust parses
        // exactly, including signed zero, underflow and infinity.
        proof {
            lemma_float_facts(t);
            lemma_float_is_rust_f64(t);
            assert forall|i: int| 0 <= i < t.len() implies #[trigger] t[i] < 0x80 by {
                assert(num_char(t[i]));
            }
            lemma_ascii_is_utf8(t);
        }
        (NumberKind::Float(parse_decimal_float(bytes)), false)
    } else {
        let (value, overflow) = scan_integer(bytes);
        (NumberKind::Integer(value), overflow)
    };
    proof {
        let c = cursor as int;
        if integer_text(t) {
            lemma_integer_not_float(t);
        }
        // boundary
        assert forall|i: int| 0 <= i < c implies !clips_delimiter(#[trigger] s[i]) by {
            assert(num_char(t[i]));
        }
        if c < s.len() {
            lemma_push(t, s[c]);
            assert(s.subrange(0, c + 1) =~= t.push(s[c]));
            assert(!viable(s.subrange(0, c + 1)));
            if has_utf8_stop(s) {
                let c2 = choose|c2: int| #[trigger] stops_at_utf8_byte(s, c2);
                if c2 <= c {
                    lemma_utf8_stop_unique(s, c2, c);
                } else {
                    lemma_utf8_stop_unique(s, c, c2);
                }
            }
            if !clips_delimiter(s[c]) {
                assert(stops_at_utf8_byte(s, c));
            }
        } else {
            assert(t =~= s);
            if has_utf8_stop(s) {
                let c2 = choose|c2: int| #[trigger] stops_at_utf8_byte(s, c2);
                lemma_viable_prefix(s, c2 + 1);
            }
        }
    }
    NumberScan { consumed: cursor, kind, integer_overflow }
}

// ===================================================================
// Non-vacuity: the documented examples, and concrete scans
// ===================================================================

/// The examples of docs/compatibility.md:1587-1589 and
/// docs/migration.md:294-298 are classified as documented: `1.`, `.5`,
/// `1.e3` are FLOATs; `5e`, `1st`, `0x10`, `1-2`, `12abc` are neither
/// INTEGER nor FLOAT (so SYMBOLs); `-42` is the INTEGER -42 and `+007` the
/// INTEGER 7.
pub proof fn lemma_documented_examples()
    ensures
        float_text(seq![b'1', b'.']),
        float_text(seq![b'.', b'5']),
        float_text(seq![b'1', b'.', b'e', b'3']),
        !integer_text(seq![b'5', b'e']) && !float_text(seq![b'5', b'e']),
        !integer_text(seq![b'1', b's', b't']) && !float_text(seq![b'1', b's', b't']),
        !integer_text(seq![b'0', b'x', b'1', b'0']) && !float_text(seq![b'0', b'x', b'1', b'0']),
        !integer_text(seq![b'1', b'-', b'2']) && !float_text(seq![b'1', b'-', b'2']),
        !integer_text(seq![b'1', b'2', b'a', b'b', b'c']) && !float_text(
            seq![b'1', b'2', b'a', b'b', b'c'],
        ),
        integer_text(seq![b'-', b'4', b'2']) && integer_value(seq![b'-', b'4', b'2']) == -42,
        integer_text(seq![b'+', b'0', b'0', b'7']) && integer_value(seq![b'+', b'0', b'0', b'7'])
            == 7,
{
    let t = seq![b'1', b'.'];
    assert(float_split(t, 1, 2));
    let t = seq![b'.', b'5'];
    assert(float_split(t, 0, 2));
    let t = seq![b'1', b'.', b'e', b'3'];
    assert(exponent_at(t, 2, 4));
    assert(float_split(t, 1, 2));
    let t = seq![b'5', b'e'];
    assert(!is_digit(t[1]));
    if float_text(t) {
        lemma_float_facts(t);
        assert(is_exp_marker(t[1]));
    }
    let t = seq![b'1', b's', b't'];
    assert(!is_digit(t[1]));
    if float_text(t) {
        lemma_float_facts(t);
        assert(!num_char(t[1]));
    }
    let t = seq![b'0', b'x', b'1', b'0'];
    assert(!is_digit(t[1]));
    if float_text(t) {
        lemma_float_facts(t);
        assert(!num_char(t[1]));
    }
    let t = seq![b'1', b'-', b'2'];
    assert(!is_digit(t[1]));
    if float_text(t) {
        lemma_float_facts(t);
        assert(is_sign(t[1]) && !is_exp_marker(t[0]));
    }
    let t = seq![b'1', b'2', b'a', b'b', b'c'];
    assert(!is_digit(t[2]));
    if float_text(t) {
        lemma_float_facts(t);
        assert(!num_char(t[2]));
    }
    let t = seq![b'-', b'4', b'2'];
    assert(t.subrange(1, 3) =~= seq![b'4', b'2']);
    assert(seq![b'4', b'2'].drop_last() =~= seq![b'4']);
    assert(seq![b'4'].drop_last() =~= Seq::<u8>::empty());
    assert(digits_value(Seq::<u8>::empty()) == 0);
    assert(seq![b'4'].last() == b'4');
    assert(seq![b'4', b'2'].last() == b'2');
    assert(digits_value(seq![b'4']) == 4);
    assert(digits_value(seq![b'4', b'2']) == 42);
    assert(sign_width(t, 0, 3) == 1);
    let t = seq![b'+', b'0', b'0', b'7'];
    assert(t.subrange(1, 4) =~= seq![b'0', b'0', b'7']);
    assert(seq![b'0', b'0', b'7'].drop_last() =~= seq![b'0', b'0']);
    assert(seq![b'0', b'0'].drop_last() =~= seq![b'0']);
    assert(seq![b'0'].drop_last() =~= Seq::<u8>::empty());
    assert(digits_value(Seq::<u8>::empty()) == 0);
    assert(seq![b'0'].last() == b'0');
    assert(seq![b'0', b'0'].last() == b'0');
    assert(seq![b'0', b'0', b'7'].last() == b'7');
    assert(digits_value(seq![b'0']) == 0);
    assert(digits_value(seq![b'0', b'0']) == 0);
    assert(digits_value(seq![b'0', b'0', b'7']) == 7);
    assert(sign_width(t, 0, 4) == 1);
}

/// Concrete scans through the exec model: its specification determines
/// each result.
fn example_scans() {
    proof {
        lemma_documented_examples();
    }
    // `1.5 x`: the FLOAT `1.5`, ending at the space
    let input: [u8; 5] = [b'1', b'.', b'5', b' ', b'x'];
    let r = scan_number(input.as_slice());
    proof {
        let s = input@;
        lemma_ascii_is_utf8(s);
        assert(clips_delimiter(s[3]));
        assert(!clips_delimiter(s[0]) && !clips_delimiter(s[1]) && !clips_delimiter(s[2]));
        assert(s.subrange(0, 3) =~= seq![b'1', b'.', b'5']);
        assert(float_split(seq![b'1', b'.', b'5'], 1, 3));
    }
    assert(r.consumed == 3);
    assert(r.kind == NumberKind::Float(decimal_to_f64(seq![b'1', b'.', b'5'])));
    assert(!r.integer_overflow);
    // `1st)`: one SYMBOL of three bytes
    let input: [u8; 4] = [b'1', b's', b't', b')'];
    let r = scan_number(input.as_slice());
    proof {
        let s = input@;
        lemma_ascii_is_utf8(s);
        assert(clips_delimiter(s[3]));
        assert(!clips_delimiter(s[0]) && !clips_delimiter(s[1]) && !clips_delimiter(s[2]));
        assert(s.subrange(0, 3) =~= seq![b'1', b's', b't']);
    }
    assert(r.consumed == 3);
    assert(r.kind is Symbol);
    // `-42;`: the INTEGER -42
    let input: [u8; 4] = [b'-', b'4', b'2', b';'];
    let r = scan_number(input.as_slice());
    proof {
        let s = input@;
        lemma_ascii_is_utf8(s);
        assert(clips_delimiter(s[3]));
        assert(!clips_delimiter(s[0]) && !clips_delimiter(s[1]) && !clips_delimiter(s[2]));
        assert(s.subrange(0, 3) =~= seq![b'-', b'4', b'2']);
    }
    assert(r.consumed == 3);
    assert(r.kind matches NumberKind::Integer(v) && v == -42);
    assert(!r.integer_overflow);
    // `1` followed by a stray continuation byte (not UTF-8): the number
    // stops before the byte, unlike the documented boundary
    let input: [u8; 2] = [b'1', 0x80];
    let r = scan_number(input.as_slice());
    proof {
        let s = input@;
        assert(s.subrange(0, 1) =~= seq![b'1']);
        assert(!num_char(s[1]));
        assert(s.subrange(0, 2) =~= seq![b'1'].push(s[1]));
        lemma_push(seq![b'1'], s[1]);
        assert(viable(seq![b'1'])) by {
            assert(num_char(seq![b'1'][0]));
        }
        assert(stops_at_utf8_byte(s, 1));
        assert(!clips_delimiter(s[1]));
    }
    assert(r.consumed == 1);
    assert(!is_token_end(input@, 1));
}

} // verus!
