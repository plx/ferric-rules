//! Kani proof harnesses for `field_scanner`, the CLIPS 6.30 `scanner.c`
//! port behind `string-to-field`, `explode$` and `read`.
//!
//! The references these harnesses compare against are written in this
//! file from CLIPS 6.30's scanner as documented (the module doc, docs/
//! compatibility.md "string-to-field" and its numeric-grammar paragraph,
//! and `GetToken` / `ScanSymbol` / `ScanNumber` / `ScanString` /
//! `ExpandStringWithChar`): byte-class predicates, end-position searches
//! and a greedy reading of the number grammar
//! `[+-]? D* (. D*)? ([eE] [+-]? D*)?`, not a copy of the production
//! cursor code (the number state machine is in the parser crate's
//! `numeric_scanner`, which these harnesses run but do not restate). UTF-8
//! validity is checked against RFC 3629's byte-sequence table (`spec_utf8`),
//! not core's validator.
//!
//! What is proved, on the production code [bounds]:
//!
//! - `new_ends_at_first_nul`: `FieldScanner::new` keeps exactly the bytes
//!   before the first NUL (all of them without one), borrowed in place, and
//!   starts at 0 [every byte string of length <= 8].
//! - `skip_blanks_matches_reference`: blank and comment skipping (space,
//!   LF, FF, CR, tab; `;` through the next CR or LF, or the end; vertical
//!   tab is not blank) stops exactly where CLIPS does, from every start
//!   position [every byte string of length <= 6].
//! - `append_string_byte_matches_reference`: backspace erases back to and
//!   including the last byte at index >= 1 that is not a UTF-8
//!   continuation byte (everything if none), other bytes append [every
//!   buffer of length <= 3, every byte].
//! - `first_token_after_{upper,lower}_letter`,
//!   `first_token_after_utf8_lead_{c0_db,dc_f7}`,
//!   `first_token_after_other_printable`,
//!   `first_token_after_variable_marks`, `first_token_string`: one
//!   `next_token` call from position 0 returns the reference's token (kind;
//!   spelling, or decoded text for strings; instance-name brackets
//!   stripped; `Cow::Borrowed` except for a string that needed decoding),
//!   the reference's notice (unterminated string only), and leaves the
//!   cursor exactly after the token: within the input, and strictly
//!   advanced unless only blanks remained. `print_form` is the spelling for
//!   non-value tokens and `None` for values. First bytes: all 52 letters,
//!   all 56 UTF-8 lead bytes, all 19 other printable symbol starts, `?`
//!   `$` `<` `"`; each alone and followed by every non-NUL 3-byte tail, so
//!   symbols, instance names, variables, wildcards, global variables,
//!   escapes, backspace erasure across UTF-8 sequences, the
//!   trailing-backslash 0xff byte and unterminated strings. Inputs of 2
//!   and 3 bytes are not compared with the reference (the per-step
//!   harnesses below check structural properties on them); a symbolic
//!   input length makes the first byte symbolic (see `check_first_byte`).
//! - `first_token_single_byte`: the same for 11 representatives of the 105
//!   bytes that form a token on their own (`(`, `|`, `&`; ETX; the unknown
//!   bytes 0x01, VT, DEL, 0x80, 0xbf, 0xf8, 0xff) at input lengths 1 and 4,
//!   also from position 1 after a byte that must not be read.
//! - `first_token_after_blanks`: blanks and comments before a token (each
//!   blank byte before `a`, `(` and DEL with a symbolic non-NUL tail;
//!   comments ending in LF or CR, a comment running to the end, an empty
//!   comment line followed by a blank). Symbolic blank and comment
//!   skipping is `skip_blanks_matches_reference`.
//! - `first_token_every_byte_concrete_{01_3f,40_7f,80_bf,c0_ff}`: all 255
//!   non-NUL first bytes (number starts included), alone and followed by
//!   `a` and a space, give the reference's token. With the symbolic
//!   harnesses above this makes the first-byte dispatch exhaustive.
//! - `number_tokens_concrete`: number tokens on 28 chosen inputs, scanned
//!   to the end, against expected tokens written from the docs: integers,
//!   `-0`, the `i64` boundaries with and without the `[SCANNER1]`
//!   saturation notice, malformed numbers that are symbols (and never
//!   saturate), and where a number ends (CLIPS delimiters, a UTF-8
//!   continuation byte or a byte >= 0xf8 ends it; a UTF-8 lead byte makes
//!   it a symbol).
//! - `implode_string_round_trip`, `implode_string_round_trip_concrete`:
//!   the scanner side of `explode$` of `implode$`. The documented
//!   `implode$` spelling (quoted; `"` and `\` escaped) scans back to
//!   exactly the original, closed and fully consumed, iff the content
//!   contains neither NUL nor backspace; otherwise the result is what CLIPS
//!   produces (content up to the first NUL, unterminated with the notice;
//!   backspaces erase) [every 3-byte content without NUL, `"` and `\`;
//!   chosen contents with escapes and NULs]. The production printer side
//!   of this round trip is value_print's `string_round_trip_*`.
//! - `documented_spellings_scan_concrete`: what the scanner reads back from
//!   `implode$` spellings of non-STRING values: INTEGERs at the `i64`
//!   limits, a plain symbol and `[w]` come back; `inf.0`, `-inf.0`,
//!   `nan.0`, `[]`, `a b`, the empty spelling (empty symbol, VOID) and
//!   `<Dummy Fact>` do not (CLIPS behaves the same).
//! - `print_forms_and_notices`: the exact `print_form` texts and the
//!   `[SCANNER1]` notices' routers and texts.
//!
//! Stubbed harnesses (compiled only with `--cfg kani_stubbing` and run
//! with `-Z stubbing`; see below):
//!
//! - `first_token_after_{digit_0..digit_9,plus,minus,point}`: as the
//!   `first_token_*` harnesses above, for each of the 13 number starts
//!   alone and followed by every non-NUL 3-byte tail: no panic (the two
//!   `expect`s in the parser's `scan_number` included), INTEGER with its
//!   exact value, FLOAT, or a malformed number as one SYMBOL, and the
//!   token's end, all as the reference says.
//! - `next_token_any_step_len2`: one `next_token` call on every reachable
//!   scanner state over an alphabet of 23 bytes (NUL, `"`, `\`, both
//!   parentheses, `0`, `9`, both signs, `.`, `e`, space, LF, TAB, `;`, `?`,
//!   `$`, `a`, `[`, `]`, backspace, and the UTF-8 lead and continuation
//!   bytes of `é`): the input is what `new` keeps of every 2-byte string
//!   over the alphabet (so every input of at most 2 bytes), the cursor any
//!   position up to its end. The call never panics; the cursor stays
//!   within the input; the call returns `Stop` exactly at the end and
//!   otherwise consumes at least one byte, so (by induction over calls,
//!   since the scanner's state is the input and the cursor) a scan from 0
//!   ends with `Stop` at the end after at most len + 1 calls; symbols,
//!   variables and instance names are non-empty and borrowed from the bytes
//!   just consumed; a STRING is shorter than its spelling and an
//!   unterminated one runs to the end; the only notice is the
//!   unterminated-string one. And the module doc's UTF-8 claim: for valid
//!   UTF-8 input and a cursor on a character boundary (as every reachable
//!   cursor is, by the same induction), the call ends on a boundary and
//!   every token is valid UTF-8 except a STRING whose content ends in a
//!   backslash at the end of the input.
//! - `next_token_from_start_len3`: the same checks for the first call (from
//!   position 0) on every 3-byte string over the alphabet, cut by `new`.
//! - `symbol_name_reads_back_iff_reference`: the scanner side of the
//!   SYMBOL round trip (`implode$` writes a symbol as its name, value_print
//!   `symbol_*`): a valid UTF-8 name reads back as exactly that SYMBOL,
//!   with the scan at its end, iff it is not empty, starts a symbol, holds
//!   only symbol bytes after that, and is not a `$?` variable, a `[x]`
//!   instance name or a number [every valid UTF-8 name of <= 3 bytes over
//!   an 18-byte alphabet with NUL, delimiters, number bytes and `é`].
//!
//! Why number tokens need stubs: `next_token` hands every token that
//! starts with a digit, sign or `.` to the parser's `scan_number`, whose
//! float branch calls `str::from_utf8` and `str::parse::<f64>`
//! (numeric_scanner.rs:94-96). Kani cannot prune that branch for symbolic
//! bytes (an input over an alphabet with no `.`, `e` or `E`, built so that
//! no float can form, still reached core's `dec2flt` in symbolic execution
//! in an earlier pass), and core's `dec2flt` is beyond this machine even
//! on a concrete token (`scan_number(b"1.5e3")` was at 5.6 GB in the
//! decimal slow path after 200 s in an earlier pass). So the default
//! harnesses fix the byte at each token start, and their number tokens are
//! concrete and never floats. The stubbed harnesses replace two core
//! functions, not production code: `core::str::from_utf8` by
//! `stub_from_utf8`, which asserts that the token bytes are ASCII and in
//! the grammar the std documentation gives for `f64::from_str` and returns
//! `"0"`, and `<f64 as FromStr>::from_str` by `stub_f64_from_str`, which
//! asserts that grammar on its argument and returns an arbitrary `f64`.
//! The harness therefore fails wherever either production `expect` could
//! panic. Trusted base: `from_utf8` succeeds on ASCII, `f64::from_str`
//! succeeds on its documented grammar, and the result of `from_utf8` in
//! `scan_number` is used only for that parse (the scanner reaches
//! `from_utf8` nowhere else). Float token *values* are not checked here;
//! value_print's `float_round_trip_chosen_values` checks chosen ones.
//!
//! The stubbed harnesses are gated by `cfg(kani_stubbing)` because a
//! `#[kani::stub]` attribute is a compile error without `-Z stubbing`, which
//! `just verify-kani` does not pass. Run one with
//! `RUSTFLAGS="--cfg kani_stubbing" cargo kani -p ferric-rules-runtime
//! -Z stubbing --harness field_scanner::kani_proofs::first_token_after_digit_1
//! --exact` (a separate `CARGO_TARGET_DIR` avoids rebuilding the default
//! one). `unexpected_cfgs` is allowed in this module for that cfg.
//!
//! Gaps:
//!
//! - Whole scans are covered by the per-call induction above, only for
//!   inputs of at most 2 bytes over the alphabet, and from position 0 for
//!   3 bytes. A symbolic cursor over 3 bytes ran out of memory in the
//!   solver after 56 s with CaDiCaL (4.6M variables, 20M clauses) and did
//!   not finish within 20 minutes with Kissat; scanning every 2-byte input
//!   through `new` to `Stop` in one looping harness (no reference
//!   comparison) took 275 s of symbolic execution (1.5M steps) and then
//!   ran out of memory in propositional reduction.
//! - Lengths: symbolic inputs are at most 4 bytes, so integer saturation is
//!   checked only on the concrete inputs; the per-byte harnesses use all
//!   non-NUL tails, the per-step harnesses a 23-byte alphabet (no ETX,
//!   vertical tab, CR, FF or other bytes), the symbol characterization an
//!   18-byte one.
//! - Float values (the stubs return any `f64`), and the reference
//!   comparison of number tokens only after a fixed first byte.

// `cfg(kani_stubbing)` gates the stubbed harnesses (see above).
#![allow(unexpected_cfgs)]

use super::*;

/// Length of the symbolic tail that follows a fixed first byte.
const TAIL: usize = 3;

/// Longest input in any symbolic harness here, and so the capacity of the
/// reference decoder's buffer and the bound of `bytes_eq`.
const MAX_LEN: usize = 4;

// ---------------------------------------------------------------------------
// Independent reference, written from CLIPS 6.30 `scanner.c` / `utility.c`
// as documented (module docs, docs/compatibility.md "string-to-field").
// ---------------------------------------------------------------------------

/// C `isprint` minus the space: 0x21..=0x7e.
fn spec_printable(byte: u8) -> bool {
    (0x21..=0x7e).contains(&byte)
}

/// C `isalpha` in the C locale.
fn spec_letter(byte: u8) -> bool {
    (b'a'..=b'z').contains(&byte) || (b'A'..=b'Z').contains(&byte)
}

/// C `isdigit`.
fn spec_digit(byte: u8) -> bool {
    (b'0'..=b'9').contains(&byte)
}

/// `IsUTF8MultiByteStart`: 0xc0..=0xf7.
fn spec_utf8_lead(byte: u8) -> bool {
    (0xc0..=0xf7).contains(&byte)
}

/// `IsUTF8MultiByteContinuation`: 0x80..=0xbf.
fn spec_utf8_continuation(byte: u8) -> bool {
    (0x80..=0xbf).contains(&byte)
}

/// A byte that starts a CLIPS number (`ScanNumber`).
fn spec_number_start(byte: u8) -> bool {
    spec_digit(byte) || byte == b'+' || byte == b'-' || byte == b'.'
}

/// One of the CLIPS token delimiters `<"()&|~;` (the space is separate).
fn spec_delimiter(byte: u8) -> bool {
    byte == b'<'
        || byte == b'"'
        || byte == b'('
        || byte == b')'
        || byte == b'&'
        || byte == b'|'
        || byte == b'~'
        || byte == b';'
}

/// A byte `ScanSymbol` keeps: printable and not a delimiter (or the
/// space), or any UTF-8 lead or continuation byte.
fn spec_symbol_byte(byte: u8) -> bool {
    (spec_printable(byte) && !spec_delimiter(byte))
        || spec_utf8_lead(byte)
        || spec_utf8_continuation(byte)
}

/// A byte that ends a number in `ScanNumber`: a delimiter, the space, or a
/// byte that is neither printable ASCII nor a UTF-8 lead byte (so a UTF-8
/// continuation byte ends a number although it continues a symbol).
fn spec_number_end(byte: u8) -> bool {
    spec_delimiter(byte) || byte == b' ' || (!spec_printable(byte) && !spec_utf8_lead(byte))
}

/// The end of the run of symbol bytes starting at `from`.
fn spec_symbol_end(input: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < input.len() && spec_symbol_byte(input[i]) {
        i += 1;
    }
    i
}

/// The end of the run of digits in `input[from..to]` starting at `from`.
fn spec_digits_end(input: &[u8], from: usize, to: usize) -> usize {
    let mut i = from;
    while i < to && spec_digit(input[i]) {
        i += 1;
    }
    i
}

/// `GetToken`'s blank skipping: spaces, LF, FF, CR and tabs, and comments
/// from `;` through the next LF or CR (inclusive) or the end of input.
fn spec_skip_blanks(input: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < input.len() {
        let byte = input[i];
        if byte == b' ' || byte == b'\n' || byte == 0x0c || byte == b'\r' || byte == b'\t' {
            i += 1;
        } else if byte == b';' {
            i += 1;
            while i < input.len() && input[i] != b'\n' && input[i] != b'\r' {
                i += 1;
            }
            if i < input.len() {
                i += 1;
            }
        } else {
            break;
        }
    }
    i
}

/// A decoded string held in a fixed buffer.
#[derive(Clone, Copy)]
struct SpecString {
    bytes: [u8; MAX_LEN],
    len: usize,
}

impl SpecString {
    fn new() -> Self {
        Self {
            bytes: [0; MAX_LEN],
            len: 0,
        }
    }

    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// `ExpandStringWithChar`: a backspace erases back to, and including, the
/// last byte at index >= 1 that is not a UTF-8 continuation byte, or the
/// whole buffer if there is none; any other byte is appended.
fn spec_expand(out: &mut SpecString, byte: u8) {
    if byte == 0x08 {
        let mut keep = 0;
        let mut i = 1;
        while i < MAX_LEN {
            if i < out.len && !spec_utf8_continuation(out.bytes[i]) {
                keep = i;
            }
            i += 1;
        }
        out.len = keep;
    } else {
        out.bytes[out.len] = byte;
        out.len += 1;
    }
}

/// `ScanString` from just after the opening quote: a backslash takes the
/// next byte literally (C's EOF, appended as 0xff, at the end of input);
/// every resulting byte goes through `ExpandStringWithChar`. Returns the
/// decoded text, whether a closing quote was found, the end position and
/// whether the content held a backslash or backspace.
fn spec_scan_string(input: &[u8], from: usize) -> (SpecString, bool, usize, bool) {
    let mut out = SpecString::new();
    let mut special = false;
    let mut i = from;
    loop {
        if i == input.len() {
            return (out, false, i, special);
        }
        let byte = input[i];
        i += 1;
        if byte == b'"' {
            return (out, true, i, special);
        }
        let mut decoded = byte;
        if byte == b'\\' {
            special = true;
            if i < input.len() {
                decoded = input[i];
                i += 1;
            } else {
                decoded = 0xff;
            }
        }
        if byte == 0x08 {
            special = true;
        }
        spec_expand(&mut out, decoded);
    }
}

/// The token CLIPS's `GetToken` reads first, as the reference sees it.
enum SpecToken<'a> {
    Stop,
    Unknown,
    Symbol(&'a [u8]),
    InstanceName(&'a [u8]),
    Other(&'a [u8]),
    /// Decoded text, closing quote found, content held `\` or backspace.
    String(SpecString, bool, bool),
    /// Value and whether it saturated.
    Integer(i64, bool),
    /// The value itself is not part of the reference (see the module doc).
    Float,
}

/// A variable or wildcard starting at `start` whose name, if any, starts
/// at `name`: `?`/`$?` followed by a letter, UTF-8 lead byte or `*` takes
/// the symbol run as its name.
fn spec_variable(input: &[u8], start: usize, name: usize) -> (SpecToken<'_>, usize) {
    let end = if name < input.len()
        && (spec_letter(input[name]) || spec_utf8_lead(input[name]) || input[name] == b'*')
    {
        spec_symbol_end(input, name)
    } else {
        name
    };
    (SpecToken::Other(&input[start..end]), end)
}

/// The INTEGER value of `[+-]? digits`, saturating at the `i64` limits.
fn spec_integer(word: &[u8]) -> SpecToken<'_> {
    let negative = word[0] == b'-';
    let limit: u128 = if negative { 1 << 63 } else { (1 << 63) - 1 };
    let mut magnitude: u128 = 0;
    let mut i = 0;
    while i < word.len() {
        if spec_digit(word[i]) {
            // Capped just above the limit, so it cannot overflow.
            magnitude = (magnitude * 10 + u128::from(word[i] - b'0')).min(limit + 1);
        }
        i += 1;
    }
    let saturated = magnitude > limit;
    let magnitude = magnitude.min(limit);
    // In i128, where both limits and their negations fit.
    let signed = if negative {
        -i128::try_from(magnitude).unwrap()
    } else {
        i128::try_from(magnitude).unwrap()
    };
    SpecToken::Integer(i64::try_from(signed).unwrap(), saturated)
}

/// `ScanNumber` from a number start at `start`. The token is the run of
/// bytes up to the next number end (or the end of input). If the run is
/// not a prefix of `[+-]? D* (. D*)? ([eE] [+-]? D*)?`, the first byte the
/// grammar rejects turns the token into one SYMBOL through the following
/// symbol bytes. Otherwise it is a number when it has a mantissa digit and
/// an exponent (if any) has a digit: FLOAT with `.` or an exponent,
/// INTEGER otherwise; and the run as a SYMBOL when it is not a number
/// (`+`, `.`, `1e`, `1e+`).
fn spec_number(input: &[u8], start: usize) -> (SpecToken<'_>, usize) {
    let mut end = start;
    while end < input.len() && !spec_number_end(input[end]) {
        end += 1;
    }
    let mut i = start;
    if input[i] == b'+' || input[i] == b'-' {
        i += 1;
    }
    let integral_end = spec_digits_end(input, i, end);
    let mut mantissa_digits = integral_end - i;
    i = integral_end;
    let mut float = false;
    if i < end && input[i] == b'.' {
        float = true;
        let fraction_end = spec_digits_end(input, i + 1, end);
        mantissa_digits += fraction_end - (i + 1);
        i = fraction_end;
    }
    let mut exponent_complete = true;
    if i < end && (input[i] == b'e' || input[i] == b'E') {
        float = true;
        i += 1;
        if i < end && (input[i] == b'+' || input[i] == b'-') {
            i += 1;
        }
        let exponent_end = spec_digits_end(input, i, end);
        exponent_complete = exponent_end > i;
        i = exponent_end;
    }
    if i != end {
        let end = spec_symbol_end(input, start);
        return (SpecToken::Symbol(&input[start..end]), end);
    }
    let token = if mantissa_digits == 0 || !exponent_complete {
        SpecToken::Symbol(&input[start..end])
    } else if float {
        SpecToken::Float
    } else {
        spec_integer(&input[start..end])
    };
    (token, end)
}

/// The first token of `input[from..]` and the position after it.
fn spec_first_token(input: &[u8], from: usize) -> (SpecToken<'_>, usize) {
    let start = spec_skip_blanks(input, from);
    if start == input.len() {
        return (SpecToken::Stop, start);
    }
    let byte = input[start];
    if byte == 3 {
        (SpecToken::Stop, start + 1)
    } else if spec_letter(byte) || spec_utf8_lead(byte) {
        let end = spec_symbol_end(input, start + 1);
        (SpecToken::Symbol(&input[start..end]), end)
    } else if spec_number_start(byte) {
        spec_number(input, start)
    } else if byte == b'"' {
        let (text, closed, end, special) = spec_scan_string(input, start + 1);
        (SpecToken::String(text, closed, special), end)
    } else if byte == b'?' {
        spec_variable(input, start, start + 1)
    } else if byte == b'$' {
        if start + 1 < input.len() && input[start + 1] == b'?' {
            spec_variable(input, start, start + 2)
        } else {
            let end = spec_symbol_end(input, start + 1);
            (SpecToken::Symbol(&input[start..end]), end)
        }
    } else if byte == b'<' {
        let end = spec_symbol_end(input, start + 1);
        (SpecToken::Symbol(&input[start..end]), end)
    } else if byte == b'(' || byte == b')' || byte == b'~' || byte == b'|' || byte == b'&' {
        (SpecToken::Other(&input[start..=start]), start + 1)
    } else if spec_printable(byte) {
        let end = spec_symbol_end(input, start + 1);
        let word = &input[start..end];
        if word.len() > 2 && word[0] == b'[' && word[word.len() - 1] == b']' {
            (SpecToken::InstanceName(&word[1..word.len() - 1]), end)
        } else {
            (SpecToken::Symbol(word), end)
        }
    } else {
        (SpecToken::Unknown, start + 1)
    }
}

/// Element-wise byte equality for slices of at most `MAX_LEN` bytes. The
/// loop has a fixed trip count, so a symbolic length does not unroll it to
/// the harness's unwinding bound.
fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() || a.len() > MAX_LEN {
        return false;
    }
    let mut i = 0;
    while i < MAX_LEN {
        if i < a.len() && a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Token kinds, for cover statements.
const STOP: u8 = 0;
const UNKNOWN: u8 = 1;
const SYMBOL: u8 = 2;
const INSTANCE: u8 = 3;
const OTHER: u8 = 4;
const STRING: u8 = 5;
const INTEGER: u8 = 6;
const FLOAT: u8 = 7;

/// What one `next_token` call did, for cover statements.
#[derive(Clone, Copy)]
struct Outcome {
    kind: u8,
    consumed: usize,
    borrowed: bool,
    notice: Option<ScanNotice>,
}

/// The `print_form` CLIPS stores for an unknown byte.
const UNPRINTABLE: &[u8] = b"<<<unprintable character>>>";

/// Runs `next_token` once on `scanner` (whose input has no NUL: the
/// invariant `FieldScanner::new` establishes) and checks the token, the
/// notice, the new cursor and `print_form` against the reference.
fn check_step(scanner: &mut FieldScanner<'_>) -> Outcome {
    let input = scanner.input;
    let from = scanner.cursor;
    let field = scanner.next_token();
    let (expected, end) = spec_first_token(input, from);

    // The cursor lands exactly after the token, within the input, and a
    // call consumes at least one byte unless it reports the end of input.
    assert!(scanner.cursor == end);
    assert!(scanner.cursor <= input.len());
    if spec_skip_blanks(input, from) < input.len() {
        assert!(scanner.cursor > from);
    }

    let mut borrowed = true;
    let kind = match (&field.token, &expected) {
        (FieldToken::Stop, SpecToken::Stop) => {
            assert!(field.token.print_form().map(<[u8]>::len) == Some(0));
            STOP
        }
        (FieldToken::Unknown, SpecToken::Unknown) => {
            // The exact text is checked in `print_forms_and_notices`.
            assert!(field.token.print_form().map(<[u8]>::len) == Some(UNPRINTABLE.len()));
            UNKNOWN
        }
        (FieldToken::Symbol(got), SpecToken::Symbol(want)) => {
            assert!(bytes_eq(got, want));
            assert!(matches!(got, Cow::Borrowed(_)));
            assert!(field.token.print_form().is_none());
            SYMBOL
        }
        (FieldToken::InstanceName(got), SpecToken::InstanceName(want)) => {
            assert!(bytes_eq(got, want));
            assert!(matches!(got, Cow::Borrowed(_)));
            assert!(field.token.print_form().is_none());
            INSTANCE
        }
        (FieldToken::Other(got), SpecToken::Other(want)) => {
            assert!(bytes_eq(got, want));
            assert!(bytes_eq(field.token.print_form().unwrap(), want));
            OTHER
        }
        (FieldToken::String(got), SpecToken::String(want, closed, special)) => {
            assert!(bytes_eq(got, want.as_slice()));
            // The input is borrowed exactly when nothing needed decoding.
            borrowed = matches!(got, Cow::Borrowed(_));
            assert!(borrowed == !*special);
            assert!(field.token.print_form().is_none());
            let expected_notice = if *closed {
                None
            } else {
                Some(ScanNotice::UnterminatedString)
            };
            assert!(field.notice == expected_notice);
            STRING
        }
        (FieldToken::Integer(got), SpecToken::Integer(want, saturated)) => {
            assert!(*got == *want);
            assert!(field.token.print_form().is_none());
            let expected_notice = if *saturated {
                Some(ScanNotice::IntegerRange)
            } else {
                None
            };
            assert!(field.notice == expected_notice);
            INTEGER
        }
        (FieldToken::Float(_), SpecToken::Float) => {
            assert!(field.token.print_form().is_none());
            FLOAT
        }
        _ => panic!("token kind differs from the reference"),
    };
    if kind != STRING && kind != INTEGER {
        assert!(field.notice.is_none());
    }
    Outcome {
        kind,
        consumed: scanner.cursor - from,
        borrowed,
        notice: field.notice,
    }
}

/// `check_step` on a scanner at `from` over `input` (no NUL).
fn check_from(input: &[u8], from: usize) -> Outcome {
    let mut scanner = FieldScanner {
        input,
        cursor: from,
    };
    check_step(&mut scanner)
}

/// A symbolic tail with no NUL byte (`FieldScanner::new` cuts the input at
/// its first NUL, field_scanner.rs:90-96, proved in `new_ends_at_first_nul`).
fn any_tail() -> [u8; TAIL] {
    let tail: [u8; TAIL] = kani::any();
    let mut i = 0;
    while i < TAIL {
        kani::assume(tail[i] != 0);
        i += 1;
    }
    tail
}

/// Checks the first token of `first` alone and followed by `tail`,
/// scanning from position 0; returns the outcome for the longer input.
/// Both lengths are concrete: with a symbolic length, symbolic execution
/// merges the in-bounds and out-of-bounds reads of the first byte, the
/// dispatch on it is no longer concrete, and the number arm pulls in
/// core's `dec2flt` (measured: out of memory after 350 s).
fn check_first_byte(first: u8, tail: &[u8; TAIL]) -> Outcome {
    let input = [first, tail[0], tail[1], tail[2]];
    check_from(&input[..1], 0);
    check_from(&input, 0)
}

/// Checks a first byte that forms a token on its own, at input lengths 1
/// and TAIL+1, from position 0 and (after a symbolic non-NUL byte that
/// must not be read) from position 1.
fn check_single_byte(first: u8, tail: &[u8; TAIL]) -> Outcome {
    let input = [first, tail[0], tail[1], tail[2]];
    check_from(&input[..1], 0);
    let shifted = [tail[2], first, tail[0], tail[1]];
    check_from(&shifted, 1);
    check_from(&input, 0)
}

/// Calls `$check(byte, $tail)` for every listed byte (each one concrete,
/// so `next_token` dispatches without reaching the number scanner).
macro_rules! for_each_byte {
    ($check:ident, $tail:expr; $($byte:expr),+ $(,)?) => {
        $( $check($byte, $tail); )+
    };
}

// ---------------------------------------------------------------------------
// Harnesses
// ---------------------------------------------------------------------------

/// `FieldScanner::new` keeps exactly the bytes before the first NUL (all of
/// them when there is none) and starts at position 0 [every byte string of
/// length <= 8].
#[kani::proof]
#[kani::unwind(10)]
fn new_ends_at_first_nul() {
    let buf: [u8; 8] = kani::any();
    let len: usize = kani::any_where(|&n: &usize| n <= 8);
    let bytes = &buf[..len];
    let mut first_nul = len;
    let mut i = 0;
    while i < len {
        if bytes[i] == 0 {
            first_nul = i;
            break;
        }
        i += 1;
    }
    let scanner = FieldScanner::new(bytes);
    assert_eq!(scanner.cursor, 0);
    assert_eq!(scanner.input.len(), first_nul);
    assert_eq!(scanner.input.as_ptr(), bytes.as_ptr());
    kani::cover!(first_nul == len && len == 8);
    kani::cover!(first_nul == 0 && len > 0);
    kani::cover!(first_nul == 5 && len == 8);
}

/// `skip_whitespace_and_comments` stops exactly where CLIPS's blank skipping
/// does, from any start position [every byte string of length <= 6, every
/// start position].
#[kani::proof]
#[kani::unwind(8)]
fn skip_blanks_matches_reference() {
    let buf: [u8; 6] = kani::any();
    let len: usize = kani::any_where(|&n: &usize| n <= 6);
    let from: usize = kani::any_where(|&n: &usize| n <= len);
    let input = &buf[..len];
    let mut scanner = FieldScanner {
        input,
        cursor: from,
    };
    scanner.skip_whitespace_and_comments();
    let expected = spec_skip_blanks(input, from);
    assert_eq!(scanner.cursor, expected);
    kani::cover!(len == 6 && from == 0 && input[0] == b';' && input[2] == b'\r' && expected == 3);
    kani::cover!(len == 6 && input[0] == b';' && expected == 6);
    kani::cover!(len == 6 && from == 1 && input[1] == b'\t' && input[2] == 0x0b && expected == 2);
    kani::cover!(
        len == 6
            && from == 0
            && input[0] == b';'
            && input[1] == b'\n'
            && input[2] == b';'
            && expected > 3
    );
}

/// `append_string_byte` matches `ExpandStringWithChar` [every buffer of
/// length <= 3, every byte].
#[kani::proof]
#[kani::unwind(6)]
fn append_string_byte_matches_reference() {
    let buf: [u8; 3] = kani::any();
    let len: usize = kani::any_where(|&n: &usize| n <= 3);
    let byte: u8 = kani::any();
    let mut actual = buf[..len].to_vec();
    append_string_byte(&mut actual, byte);
    let mut expected = SpecString::new();
    let mut i = 0;
    while i < len {
        expected.bytes[i] = buf[i];
        i += 1;
    }
    expected.len = len;
    spec_expand(&mut expected, byte);
    assert!(bytes_eq(&actual, expected.as_slice()));
    let erase = byte == 0x08;
    kani::cover!(erase && len == 0);
    kani::cover!(erase && len == 3 && expected.len == 1);
    kani::cover!(erase && len == 3 && expected.len == 0 && !spec_utf8_continuation(buf[0]));
    kani::cover!(erase && len == 3 && expected.len == 0 && spec_utf8_continuation(buf[0]));
    kani::cover!(erase && len == 3 && expected.len == 2);
    kani::cover!(!erase && len == 3);
}

/// The exact `print_form` texts and the notices' routers and texts.
#[kani::proof]
#[kani::unwind(70)]
fn print_forms_and_notices() {
    assert_eq!(FieldToken::Unknown.print_form(), Some(UNPRINTABLE));
    assert_eq!(FieldToken::Stop.print_form(), Some(b"".as_slice()));
    assert_eq!(
        FieldToken::Other(Cow::Borrowed(b"?x")).print_form(),
        Some(b"?x".as_slice())
    );
    assert_eq!(FieldToken::Integer(1).print_form(), None);
    assert_eq!(FieldToken::Float(1.0).print_form(), None);
    assert_eq!(FieldToken::Symbol(Cow::Borrowed(b"a")).print_form(), None);
    assert_eq!(FieldToken::String(Cow::Borrowed(b"a")).print_form(), None);
    assert_eq!(
        FieldToken::InstanceName(Cow::Borrowed(b"a")).print_form(),
        None
    );
    assert_eq!(ScanNotice::IntegerRange.router(), "wwarning");
    assert_eq!(ScanNotice::UnterminatedString.router(), "werror");
    assert_eq!(
        ScanNotice::IntegerRange.text(),
        "[SCANNER1] WARNING: Over or underflow of long long integer.\n"
    );
    assert_eq!(
        ScanNotice::UnterminatedString.text(),
        "\n[SCANNER1] Encountered End-Of-File while scanning a string\n"
    );
}

/// First tokens that start with one of the 26 upper-case ASCII letters
/// [the byte alone and followed by every non-NUL 3-byte tail].
#[kani::proof]
#[kani::unwind(6)]
fn first_token_after_upper_letter() {
    let tail = any_tail();
    for_each_byte!(check_first_byte, &tail;
        b'B', b'C', b'D', b'E', b'F', b'G', b'H', b'I', b'J', b'K', b'L', b'M',
        b'N', b'O', b'P', b'Q', b'R', b'S', b'T', b'U', b'V', b'W', b'X', b'Y', b'Z',
    );
    let probe = check_first_byte(b'A', &tail);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 4);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 1);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 2 && tail[1] == b'(');
}

/// First tokens that start with one of the 26 lower-case ASCII letters
/// [the byte alone and followed by every non-NUL 3-byte tail].
#[kani::proof]
#[kani::unwind(6)]
fn first_token_after_lower_letter() {
    let tail = any_tail();
    for_each_byte!(check_first_byte, &tail;
        b'b', b'c', b'd', b'e', b'f', b'g', b'h', b'i', b'j', b'k', b'l', b'm',
        b'n', b'o', b'p', b'q', b'r', b's', b't', b'u', b'v', b'w', b'x', b'y', b'z',
    );
    let probe = check_first_byte(b'a', &tail);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 4);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 1);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 2 && tail[1] == b'(');
}

/// First tokens that start with a UTF-8 lead byte 0xc0..=0xdb [the byte
/// alone and followed by every non-NUL 3-byte tail].
#[kani::proof]
#[kani::unwind(6)]
fn first_token_after_utf8_lead_c0_db() {
    let tail = any_tail();
    for_each_byte!(check_first_byte, &tail;
        0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xcb, 0xcc, 0xcd,
        0xce, 0xcf, 0xd0, 0xd1, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xdb,
    );
    let probe = check_first_byte(0xc0, &tail);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 4 && tail[0] == 0x80);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 1);
}

/// First tokens that start with a UTF-8 lead byte 0xdc..=0xf7 [the byte
/// alone and followed by every non-NUL 3-byte tail].
#[kani::proof]
#[kani::unwind(6)]
fn first_token_after_utf8_lead_dc_f7() {
    let tail = any_tail();
    for_each_byte!(check_first_byte, &tail;
        0xdc, 0xdd, 0xde, 0xdf, 0xe0, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9,
        0xea, 0xeb, 0xec, 0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6,
    );
    let probe = check_first_byte(0xf7, &tail);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 4 && tail[0] == 0xbf);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 3 && tail[2] == b')');
}

/// First tokens that start with one of the 19 other printable bytes that
/// begin a symbol or instance name (`!#%'*,/:=>@[\]^_` and backtick, `{`,
/// `}`) [the byte alone and followed by every non-NUL 3-byte tail].
#[kani::proof]
#[kani::unwind(6)]
fn first_token_after_other_printable() {
    let tail = any_tail();
    for_each_byte!(check_first_byte, &tail;
        b'!', b'#', b'%', b'\'', b'*', b',', b'/', b':', b'=', b'>', b'@',
        b'\\', b']', b'^', b'_', b'`', b'{', b'}',
    );
    let probe = check_first_byte(b'[', &tail);
    kani::cover!(probe.kind == INSTANCE && probe.consumed == 4);
    kani::cover!(probe.kind == INSTANCE && probe.consumed == 3);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 4);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 2 && tail[0] == b']');
}

/// First tokens that start with `?`, `$` or `<`: variables, wildcards and
/// symbols [the byte alone and followed by every non-NUL 3-byte tail].
#[kani::proof]
#[kani::unwind(6)]
fn first_token_after_variable_marks() {
    let tail = any_tail();
    let question = check_first_byte(b'?', &tail);
    let dollar = check_first_byte(b'$', &tail);
    let less = check_first_byte(b'<', &tail);
    kani::cover!(question.kind == OTHER && question.consumed == 1);
    kani::cover!(question.kind == OTHER && question.consumed == 4 && tail[0] == b'*');
    kani::cover!(dollar.kind == OTHER && dollar.consumed == 2);
    kani::cover!(dollar.kind == OTHER && dollar.consumed == 4);
    kani::cover!(dollar.kind == SYMBOL && dollar.consumed == 4);
    kani::cover!(dollar.kind == SYMBOL && dollar.consumed == 1);
    kani::cover!(less.kind == SYMBOL && less.consumed == 4);
    kani::cover!(less.kind == SYMBOL && less.consumed == 1 && tail[0] == b'<');
}

/// First tokens that are a single byte, for representatives of each kind
/// (`(`, `|`, `&`; ETX; the unknown bytes 0x01, VT, DEL, 0x80, 0xbf, 0xf8,
/// 0xff) [every non-NUL tail of 3 bytes; also from position 1 after a byte
/// that must not be read]. All 105 such bytes are checked on concrete
/// inputs in `first_token_every_byte_concrete_*`; with all of them here the
/// run was still in symbolic execution after 9 minutes (previous pass).
#[kani::proof]
#[kani::unwind(6)]
fn first_token_single_byte() {
    let tail = any_tail();
    for_each_byte!(check_single_byte, &tail; b'(', b'|', 0x01, 0x0b, 0x7f, 0x80, 0xbf, 0xf8);
    let other = check_single_byte(b'&', &tail);
    let stop = check_single_byte(0x03, &tail);
    let unknown = check_single_byte(0xff, &tail);
    kani::cover!(other.kind == OTHER && other.consumed == 1);
    kani::cover!(stop.kind == STOP && stop.consumed == 1);
    kani::cover!(unknown.kind == UNKNOWN && unknown.consumed == 1);
}

/// Every byte in `lo..=hi` as the first byte of a concrete input, alone and
/// followed by `a` and a space: the token, the cursor and `print_form`
/// agree with the reference (number starts with the CLIPS number grammar:
/// a lone digit is an INTEGER, a lone sign or point and a number byte
/// followed by a letter are SYMBOLs).
fn check_every_first_byte(lo: u8, hi: u8) {
    let mut first = lo;
    loop {
        check_from(&[first], 0);
        check_from(&[first, b'a', b' '], 0);
        if first == hi {
            break;
        }
        first += 1;
    }
}

/// `check_every_first_byte` for 0x01..=0x3f. With the three harnesses below
/// and the symbolic-tail harnesses for each dispatch arm this covers
/// `next_token`'s first-byte classification for all 255 non-NUL bytes.
#[kani::proof]
#[kani::unwind(66)]
fn first_token_every_byte_concrete_01_3f() {
    check_every_first_byte(0x01, 0x3f);
}

/// `check_every_first_byte` for 0x40..=0x7f.
#[kani::proof]
#[kani::unwind(66)]
fn first_token_every_byte_concrete_40_7f() {
    check_every_first_byte(0x40, 0x7f);
}

/// `check_every_first_byte` for 0x80..=0xbf.
#[kani::proof]
#[kani::unwind(66)]
fn first_token_every_byte_concrete_80_bf() {
    check_every_first_byte(0x80, 0xbf);
}

/// `check_every_first_byte` for 0xc0..=0xff.
#[kani::proof]
#[kani::unwind(66)]
fn first_token_every_byte_concrete_c0_ff() {
    check_every_first_byte(0xc0, 0xff);
}

/// A first token that is a quoted string: escapes, backspace erasure
/// (including whole UTF-8 sequences), the trailing-backslash 0xff byte, the
/// unterminated notice, and borrowing [the quote alone and followed by
/// every non-NUL 3-byte tail].
#[kani::proof]
#[kani::unwind(6)]
#[kani::solver(kissat)]
fn first_token_string() {
    let tail = any_tail();
    let full = check_first_byte(b'"', &tail);
    let closed = full.kind == STRING && full.notice.is_none();
    let open = full.kind == STRING && full.notice.is_some();
    kani::cover!(closed && full.consumed == 4 && full.borrowed);
    kani::cover!(closed && full.consumed == 4 && !full.borrowed);
    kani::cover!(closed && full.consumed == 2);
    kani::cover!(open && tail[2] == b'\\' && tail[1] != b'\\');
    kani::cover!(open && tail == [0xc3, 0xa9, 0x08]);
    kani::cover!(open && tail == [b'\\', b'"', b'a']);
}

/// Blanks and comments before a token: the token found after them is the
/// reference's [each blank byte before `a`, `(` and DEL with a symbolic
/// non-NUL tail; comments ending in LF or CR before `a`, a comment running
/// to the end, and an empty comment line followed by a blank]. The comment
/// bodies are concrete: a symbolic body would put the next token start at
/// a symbolic position (see the module doc); symbolic blank and comment
/// skipping is `skip_blanks_matches_reference`.
#[kani::proof]
#[kani::unwind(6)]
fn first_token_after_blanks() {
    let tail = any_tail();
    // Written out call by call: iterating over an array of bytes makes
    // them symbolic to Kani, which would reach the float parser.
    macro_rules! after_blank {
        ($($blank:expr),+) => {
            $(
                check_from(&[$blank, b'a', tail[0], tail[1]], 0);
                check_from(&[$blank, b'(', tail[0], tail[1]], 0);
                check_from(&[$blank, 0x7f, tail[0], tail[1]], 0);
            )+
        };
    }
    after_blank!(b' ', b'\t', b'\n', b'\r', 0x0c);
    let outcome = check_from(&[0x0c, b'a', tail[0], tail[1]], 0);
    kani::cover!(outcome.kind == SYMBOL && outcome.consumed == 4);
    kani::cover!(outcome.kind == SYMBOL && outcome.consumed == 2 && tail[0] == b' ');
    check_from(b";x\ra", 0);
    check_from(b";x\na", 0);
    check_from(b"; \x0b(", 0);
    check_from(b";\n\ta", 0);
}

/// Round trip of the documented `implode$`/`save-facts` STRING spelling
/// (docs/compatibility.md: quoted, with `"` and `\` escaped by a backslash)
/// through the scanner, for every 3-byte content without NUL, `"` or `\`
/// (so the spelling is the content between quotes): it scans back to
/// exactly the original bytes, closed and fully consumed, iff the content
/// holds no backspace; otherwise each backspace erases the character
/// before it, as in CLIPS. Contents with escapes and NULs are
/// `implode_string_round_trip_concrete`.
///
/// The spelling is built from the documented rule (value_print's stubbed
/// `string_round_trip_*` harnesses run the production printer). The token
/// is read with `scan_string` from just after the opening quote, which is
/// what `next_token` does on a leading `"` (field_scanner.rs:109-112,
/// checked in `first_token_string`), on a scanner built over the NUL-free
/// spelling (`new_ends_at_first_nul`).
#[kani::proof]
#[kani::unwind(6)]
#[kani::solver(kissat)]
fn implode_string_round_trip() {
    let bytes = any_tail();
    let mut i = 0;
    while i < TAIL {
        kani::assume(bytes[i] != b'"' && bytes[i] != b'\\');
        i += 1;
    }
    let spelling = [b'"', bytes[0], bytes[1], bytes[2], b'"'];
    let mut scanner = FieldScanner {
        input: &spelling,
        cursor: 1,
    };
    let mut notice = None;
    let FieldToken::String(decoded) = scanner.scan_string(&mut notice) else {
        panic!("not a string");
    };
    let mut expected = SpecString::new();
    let mut backspace = false;
    let mut i = 0;
    while i < TAIL {
        backspace |= bytes[i] == 0x08;
        spec_expand(&mut expected, bytes[i]);
        i += 1;
    }
    assert!(bytes_eq(&decoded, expected.as_slice()));
    assert!(notice.is_none());
    assert!(scanner.cursor == spelling.len());
    let round_trip = bytes_eq(&decoded, &bytes);
    assert!(round_trip == !backspace);
    kani::cover!(round_trip && bytes == *b"a(e");
    kani::cover!(!round_trip && bytes == [b'a', 0x08, b'b']);
    kani::cover!(!round_trip && bytes == [0xc3, 0xa9, 0x08] && decoded.is_empty());
}

/// Builds the documented `implode$` spelling of `content` (quoted, `"` and
/// `\` escaped) and scans it with `new` and `next_token`, returning the
/// decoded text, the notice and whether the whole spelling was consumed.
fn scan_documented_spelling(content: &[u8]) -> (Vec<u8>, Option<ScanNotice>, bool) {
    let mut spelling = Vec::new();
    spelling.push(b'"');
    let mut i = 0;
    while i < content.len() {
        if content[i] == b'"' || content[i] == b'\\' {
            spelling.push(b'\\');
        }
        spelling.push(content[i]);
        i += 1;
    }
    spelling.push(b'"');
    let mut scanner = FieldScanner::new(&spelling);
    let field = scanner.next_token();
    let FieldToken::String(decoded) = field.token else {
        panic!("not a string");
    };
    let consumed_all = scanner.cursor == scanner.input.len();
    (decoded.into_owned(), field.notice, consumed_all)
}

/// The STRING round trip for contents with escapes and NULs (chosen
/// concrete inputs, through `new` and `next_token`): escaped `"` and `\`
/// come back; a NUL ends the source, so the string is unterminated (with
/// the notice) and holds the content before the NUL; a backspace erases
/// the character before it.
#[kani::proof]
#[kani::unwind(10)]
fn implode_string_round_trip_concrete() {
    let unterminated = Some(ScanNotice::UnterminatedString);
    assert!(scan_documented_spelling(b"\"") == (b"\"".to_vec(), None, true));
    assert!(scan_documented_spelling(b"\\") == (b"\\".to_vec(), None, true));
    assert!(scan_documented_spelling(b"a\\\"b") == (b"a\\\"b".to_vec(), None, true));
    assert!(scan_documented_spelling(b"a\0b") == (b"a".to_vec(), unterminated, true));
    assert!(scan_documented_spelling(b"\0") == (Vec::new(), unterminated, true));
    assert!(scan_documented_spelling(b"x\x08\"") == (b"\"".to_vec(), None, true));
}

/// One expected token in `number_tokens_concrete`.
#[derive(Clone, Copy)]
enum Expect {
    Int(i64, Option<ScanNotice>),
    Sym(&'static [u8]),
    Inst(&'static [u8]),
    Other(&'static [u8]),
    Unknown,
}

/// Scans `input` to the end and compares every token with `expected`.
fn check_all_tokens(input: &[u8], expected: &[Expect]) {
    let mut scanner = FieldScanner::new(input);
    let mut index = 0;
    loop {
        let before = scanner.cursor;
        let field = scanner.next_token();
        if field.token == FieldToken::Stop {
            assert_eq!(index, expected.len());
            assert_eq!(scanner.cursor, scanner.input.len());
            return;
        }
        assert!(scanner.cursor > before);
        match (expected[index], field.token) {
            (Expect::Int(want, notice), FieldToken::Integer(got)) => {
                assert_eq!(got, want);
                assert_eq!(field.notice, notice);
            }
            (Expect::Sym(want), FieldToken::Symbol(got)) => {
                assert!(*got == *want);
                assert!(field.notice.is_none());
            }
            (Expect::Other(want), FieldToken::Other(got)) => {
                assert!(*got == *want);
            }
            (Expect::Unknown, FieldToken::Unknown) => {}
            (Expect::Inst(want), FieldToken::InstanceName(got)) => {
                assert!(*got == *want);
            }
            _ => panic!("unexpected token"),
        }
        index += 1;
    }
}

/// Number-start tokens on concrete inputs (expected values written from
/// docs/compatibility.md and CLIPS 6.30 `ScanNumber`): integers, signed
/// zero, the saturation boundaries with and without the `[SCANNER1]`
/// notice, malformed numbers that are symbols (and so never saturate),
/// and where a number ends: at CLIPS delimiters, at a UTF-8 continuation
/// byte or a byte >= 0xf8, but not at a UTF-8 lead byte.
#[kani::proof]
#[kani::unwind(30)]
fn number_tokens_concrete() {
    use Expect::{Int, Other, Sym, Unknown};
    let range = Some(ScanNotice::IntegerRange);
    check_all_tokens(b"42 tail", &[Int(42, None), Sym(b"tail")]);
    check_all_tokens(b"-17", &[Int(-17, None)]);
    check_all_tokens(b"+17)", &[Int(17, None), Other(b")")]);
    check_all_tokens(b"00042", &[Int(42, None)]);
    check_all_tokens(b"-0", &[Int(0, None)]);
    check_all_tokens(b"9223372036854775807", &[Int(i64::MAX, None)]);
    check_all_tokens(b"-9223372036854775808", &[Int(i64::MIN, None)]);
    check_all_tokens(b"9223372036854775808 x", &[Int(i64::MAX, range), Sym(b"x")]);
    check_all_tokens(b"-9223372036854775809", &[Int(i64::MIN, range)]);
    check_all_tokens(b"99999999999999999999999999", &[Int(i64::MAX, range)]);
    check_all_tokens(b"99999999999999999999x", &[Sym(b"99999999999999999999x")]);
    check_all_tokens(b"1e", &[Sym(b"1e")]);
    check_all_tokens(b"1e+(", &[Sym(b"1e+"), Other(b"(")]);
    check_all_tokens(b"5e-", &[Sym(b"5e-")]);
    check_all_tokens(b"+ - .", &[Sym(b"+"), Sym(b"-"), Sym(b".")]);
    check_all_tokens(b"1.2.3", &[Sym(b"1.2.3")]);
    check_all_tokens(b"1-2", &[Sym(b"1-2")]);
    check_all_tokens(b"-1e5x", &[Sym(b"-1e5x")]);
    check_all_tokens(b"42abc<tail", &[Sym(b"42abc"), Sym(b"<tail")]);
    check_all_tokens(b"0x10", &[Sym(b"0x10")]);
    check_all_tokens(b"1\xc3\xa9\x80t)", &[Sym(b"1\xc3\xa9\x80t"), Other(b")")]);
    check_all_tokens(b"+\xc3\xa9", &[Sym(b"+\xc3\xa9")]);
    check_all_tokens(b"1\x80", &[Int(1, None), Unknown]);
    check_all_tokens(b"7\xf8", &[Int(7, None), Unknown]);
    check_all_tokens(b"1;c\n2", &[Int(1, None), Int(2, None)]);
    check_all_tokens(b"\x0b42", &[Unknown, Int(42, None)]);
    check_all_tokens(b"42\0ignored", &[Int(42, None)]);
    check_all_tokens(b"?2", &[Other(b"?"), Int(2, None)]);
}

/// The scanner side of `explode$` of `implode$` for values other than
/// STRINGs: what the scanner reads back from the spellings value_print's
/// proofs show `append_implode_field` producing (which follow CLIPS).
/// INTEGERs at the `i64` limits, a plain symbol and a non-empty instance
/// name come back; `inf.0`, `-inf.0`, `nan.0`, the empty instance name
/// `[]`, a symbol spelled like a number or holding a space, the empty
/// symbol (and VOID, both spelled as nothing) and `<Dummy Fact>` do not.
#[kani::proof]
#[kani::unwind(30)]
fn documented_spellings_scan_concrete() {
    use Expect::{Inst, Int, Sym};
    check_all_tokens(b"-9223372036854775808", &[Int(i64::MIN, None)]);
    check_all_tokens(b"9223372036854775807", &[Int(i64::MAX, None)]);
    check_all_tokens(b"-1 0", &[Int(-1, None), Int(0, None)]);
    check_all_tokens(b"w", &[Sym(b"w")]);
    check_all_tokens(b"[w]", &[Inst(b"w")]);
    check_all_tokens(b"inf.0", &[Sym(b"inf.0")]);
    check_all_tokens(b"-inf.0", &[Sym(b"-inf.0")]);
    check_all_tokens(b"nan.0", &[Sym(b"nan.0")]);
    check_all_tokens(b"[]", &[Sym(b"[]")]);
    check_all_tokens(b"42", &[Int(42, None)]);
    check_all_tokens(b"a b", &[Sym(b"a"), Sym(b"b")]);
    check_all_tokens(b"", &[]);
    check_all_tokens(b"<Dummy Fact>", &[Sym(b"<Dummy"), Sym(b"Fact>")]);
    check_all_tokens(b"<Fact-3>", &[Sym(b"<Fact-3>")]);
}

// ---------------------------------------------------------------------------
// Stubbed harnesses: `cfg(kani_stubbing)`, run with `-Z stubbing` (see the
// module doc). The stub replaces core's `f64::from_str` only.
// ---------------------------------------------------------------------------

/// The grammar the std documentation gives for `f64::from_str` (`impl
/// FromStr for f64`), for which it returns `Ok`, case-insensitively:
/// `Sign? ( Digit+ | Digit+ '.' Digit* | Digit* '.' Digit+ ) Exp?` with
/// `Exp ::= 'e' Sign? Digit+`. The `inf`/`infinity`/`nan` alternatives are
/// left out, which only makes this check stricter.
#[cfg(kani_stubbing)]
// Reached only through `kani::stub`, which rustc does not see.
#[allow(dead_code)]
fn spec_rust_float_syntax(text: &[u8]) -> bool {
    let n = text.len();
    let mut i = 0;
    if i < n && (text[i] == b'+' || text[i] == b'-') {
        i += 1;
    }
    let integral_end = spec_digits_end(text, i, n);
    let integral = integral_end - i;
    i = integral_end;
    if i < n && text[i] == b'.' {
        let fraction_end = spec_digits_end(text, i + 1, n);
        if integral == 0 && fraction_end == i + 1 {
            return false;
        }
        i = fraction_end;
    } else if integral == 0 {
        return false;
    }
    if i < n && (text[i] == b'e' || text[i] == b'E') {
        i += 1;
        if i < n && (text[i] == b'+' || text[i] == b'-') {
            i += 1;
        }
        let exponent_end = spec_digits_end(text, i, n);
        if exponent_end == i {
            return false;
        }
        i = exponent_end;
    }
    i == n
}

/// Stub for `<f64 as FromStr>::from_str`: fails the harness where the real
/// function could return `Err` (outside the documented grammar) and
/// otherwise returns an arbitrary `f64`.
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

/// Stub for `core::str::from_utf8`. Its only call in these harnesses is
/// `scan_number`'s float branch (numeric_scanner.rs:94-96), which passes
/// the token's bytes and parses the result as an `f64`, so the stub checks
/// both obligations on those bytes: every byte is ASCII (stronger than
/// valid UTF-8, so `expect("numeric grammar is ASCII")` cannot panic) and
/// they are in the documented `f64::from_str` grammar (so `expect("scanned
/// decimal float parses")` cannot panic). It returns the valid float
/// spelling `0`, which the parse stub turns into an arbitrary `f64`. Core's
/// validation loop on symbolic lengths, and an allocated copy of the
/// bytes, each made the formula too large for this machine.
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

/// One harness per number start (digit, sign or `.`): the first token of
/// that byte alone and followed by every non-NUL 3-byte tail is the
/// reference's (INTEGER with its value, FLOAT, a malformed number as one
/// SYMBOL, and its end). The covers name the kinds that byte can start.
#[cfg(kani_stubbing)]
macro_rules! number_start_harness {
    ($($name:ident: $byte:expr => [$($kind:expr),+];)+) => {
        $(
            /// The first token after this number start (see
            /// `number_start_harness`).
            #[kani::proof]
            #[kani::unwind(6)]
            #[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str)]
            #[kani::stub(core::str::from_utf8, stub_from_utf8)]
            fn $name() {
                let tail = any_tail();
                let outcome = check_first_byte($byte, &tail);
                $( kani::cover!(outcome.kind == $kind && outcome.consumed == 4); )+
                kani::cover!(outcome.consumed == 1);
            }
        )+
    };
}

#[cfg(kani_stubbing)]
number_start_harness! {
    first_token_after_digit_0: b'0' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_digit_1: b'1' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_digit_2: b'2' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_digit_3: b'3' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_digit_4: b'4' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_digit_5: b'5' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_digit_6: b'6' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_digit_7: b'7' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_digit_8: b'8' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_digit_9: b'9' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_plus: b'+' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_minus: b'-' => [INTEGER, FLOAT, SYMBOL];
    first_token_after_point: b'.' => [FLOAT, SYMBOL];
}

// ---------------------------------------------------------------------------
// Any reachable scanner state (stubbed as above): symbolic inputs over an
// alphabet that holds NUL, cut by `new`, with the cursor anywhere in them.
// ---------------------------------------------------------------------------

/// RFC 3629 UTF-8 validity, written from the RFC's byte-sequence table
/// (not from core's validator): a lead byte C2..DF takes one continuation
/// byte (80..BF); E0 takes A0..BF then one; E1..EC and EE..EF take two;
/// ED takes 80..9F then one; F0 takes 90..BF then two; F1..F3 take three;
/// F4 takes 80..8F then two; 00..7F stand alone; everything else is
/// invalid. The trip count is fixed at `MAX`.
#[cfg(kani_stubbing)]
fn spec_utf8<const MAX: usize>(bytes: &[u8]) -> bool {
    // `need`: continuation bytes still expected; `lo..=hi`: the range the
    // next continuation byte must lie in.
    let mut need = 0;
    let mut lo = 0x80;
    let mut hi = 0xbf;
    let mut i = 0;
    while i < MAX {
        if i < bytes.len() {
            let b = bytes[i];
            if need > 0 {
                if b < lo || b > hi {
                    return false;
                }
                need -= 1;
                lo = 0x80;
                hi = 0xbf;
            } else if b < 0x80 {
            } else if (0xc2..=0xdf).contains(&b) {
                need = 1;
            } else if b == 0xe0 {
                need = 2;
                lo = 0xa0;
            } else if (0xe1..=0xec).contains(&b) || b == 0xee || b == 0xef {
                need = 2;
            } else if b == 0xed {
                need = 2;
                hi = 0x9f;
            } else if b == 0xf0 {
                need = 3;
                lo = 0x90;
            } else if (0xf1..=0xf3).contains(&b) {
                need = 3;
            } else if b == 0xf4 {
                need = 3;
                hi = 0x8f;
            } else {
                return false;
            }
        }
        i += 1;
    }
    need == 0
}

/// A byte of the whole-input alphabet: NUL, `"`, `\`, both parentheses, two
/// digits, both signs, `.`, `e`, space, LF, TAB, `;`, `?`, `$`, `a`, `[`,
/// `]`, backspace, and the two bytes of `é` (UTF-8 lead C3, continuation
/// A9).
#[cfg(kani_stubbing)]
fn any_alphabet_byte() -> u8 {
    kani::any_where(|b: &u8| {
        matches!(
            *b,
            0 | b'"'
                | b'\\'
                | b'('
                | b')'
                | b'0'
                | b'9'
                | b'+'
                | b'-'
                | b'.'
                | b'e'
                | b' '
                | b'\n'
                | b'\t'
                | b';'
                | b'?'
                | b'$'
                | b'a'
                | b'['
                | b']'
                | 0x08
                | 0xc3
                | 0xa9
        )
    })
}

/// Whether `part` equals `whole[end - part.len()..end]` (it is the bytes
/// just before `end`), with a fixed trip count of `MAX`.
#[cfg(kani_stubbing)]
fn ends_at<const MAX: usize>(part: &[u8], whole: &[u8], end: usize) -> bool {
    if part.len() > end || end > whole.len() {
        return false;
    }
    let start = end - part.len();
    let mut i = 0;
    while i < MAX {
        if i < part.len() && part[i] != whole[start + i] {
            return false;
        }
        i += 1;
    }
    true
}

/// What one `next_token` call from an arbitrary position did, for covers.
#[cfg(kani_stubbing)]
#[derive(Clone, Copy)]
struct Step {
    cut: usize,
    from: usize,
    consumed: usize,
    kind: u8,
    unterminated: bool,
    escaped_end: bool,
    valid: bool,
}

/// One `next_token` call on any reachable scanner state over `N` alphabet
/// bytes: the input is what `new` keeps of `N` alphabet bytes (so it ends
/// before the first NUL) and the cursor is any position up to its end
/// (every cursor a scan can reach is one of these). Checks:
///
/// - the cursor stays within the input; the call returns `Stop` exactly at
///   the end of the input (the alphabet has no ETX) and otherwise consumes
///   at least one byte. By induction over the calls, scanning any such
///   input from 0 ends with `Stop` at its end after at most len + 1 calls;
/// - a SYMBOL, variable/wildcard or instance name is borrowed from the
///   bytes just consumed (an instance name between `[` and `]`), and is
///   not empty; a STRING is shorter than the bytes consumed, and an
///   unterminated one runs to the end; the only notice is the
///   unterminated-string one (no integer of `N` bytes saturates);
/// - for valid UTF-8 input and a cursor on a character boundary (as every
///   reachable cursor is, by induction from 0), the call ends on a
///   character boundary and the token's bytes are valid UTF-8, except a
///   STRING whose content ends in a backslash at the end of the input,
///   which ends in 0xff (the exception the module doc of field_scanner.rs
///   states).
#[cfg(kani_stubbing)]
fn check_any_step<const N: usize>(fixed_from: Option<usize>) -> Step {
    let mut buf = [0u8; N];
    let mut i = 0;
    while i < N {
        buf[i] = any_alphabet_byte();
        i += 1;
    }
    let input = FieldScanner::new(&buf).input;
    let from = match fixed_from {
        Some(from) => {
            kani::assume(from <= input.len());
            from
        }
        None => kani::any_where(|&c: &usize| c <= input.len()),
    };
    let mut scanner = FieldScanner {
        input,
        cursor: from,
    };
    let valid = spec_utf8::<N>(input);
    let boundary = |at: usize| at == input.len() || !spec_utf8_continuation(input[at]);
    let field = scanner.next_token();
    let after = scanner.cursor;
    assert!(after <= input.len());
    let mut step = Step {
        cut: input.len(),
        from,
        consumed: after - from,
        kind: STOP,
        unterminated: false,
        escaped_end: false,
        valid,
    };
    let mut token_utf8 = true;
    match &field.token {
        FieldToken::Stop => {
            assert!(after == input.len());
        }
        FieldToken::Symbol(text) | FieldToken::Other(text) => {
            assert!(matches!(text, Cow::Borrowed(_)));
            assert!(!text.is_empty());
            assert!(ends_at::<N>(text, input, after));
            token_utf8 = spec_utf8::<N>(text);
            step.kind = if matches!(field.token, FieldToken::Symbol(_)) {
                SYMBOL
            } else {
                OTHER
            };
        }
        FieldToken::InstanceName(name) => {
            assert!(matches!(name, Cow::Borrowed(_)));
            assert!(!name.is_empty());
            assert!(after >= name.len() + 2);
            assert!(input[after - 1] == b']');
            assert!(input[after - name.len() - 2] == b'[');
            assert!(ends_at::<N>(name, input, after - 1));
            token_utf8 = spec_utf8::<N>(name);
            step.kind = INSTANCE;
        }
        FieldToken::String(text) => {
            assert!(text.len() < after - from);
            if field.notice.is_some() {
                assert!(after == input.len());
                step.unterminated = true;
            }
            token_utf8 = spec_utf8::<N>(text);
            if !token_utf8 && valid && boundary(from) {
                // The documented exception: an escaped end of input.
                assert!(field.notice.is_some());
                assert!(input[input.len() - 1] == b'\\');
                assert!(text.last() == Some(&0xff));
                token_utf8 = true;
                step.escaped_end = true;
            }
            step.kind = STRING;
        }
        FieldToken::Integer(_) => step.kind = INTEGER,
        FieldToken::Float(_) => step.kind = FLOAT,
        FieldToken::Unknown => step.kind = UNKNOWN,
    }
    if step.kind != STOP {
        assert!(after > from);
    }
    if step.kind != STRING {
        assert!(field.notice.is_none());
    }
    if valid && boundary(from) {
        assert!(boundary(after));
        assert!(token_utf8);
    }
    step
}

/// One `next_token` call on every input of exactly 2 alphabet bytes, cut
/// by `new`, from every cursor position up to its end (see
/// `check_any_step`): with the step harness below, the per-call induction
/// for every input of at most 2 bytes.
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str)]
#[kani::stub(core::str::from_utf8, stub_from_utf8)]
fn next_token_any_step_len2() {
    let step = check_any_step::<2>(None);
    kani::cover!(step.cut == 2 && step.from == 0 && step.consumed == 2);
    kani::cover!(step.cut < 2 && step.from > 0 && step.kind == STOP);
    kani::cover!(step.kind == STRING && step.unterminated);
    kani::cover!(step.kind == STRING && !step.unterminated);
    kani::cover!(step.escaped_end);
    kani::cover!(step.kind == INTEGER && step.from > 0);
    kani::cover!(step.kind == FLOAT);
    kani::cover!(step.kind == SYMBOL && step.consumed == 2);
    kani::cover!(step.kind == OTHER && step.from > 0);
    kani::cover!(step.kind == UNKNOWN && step.valid);
    kani::cover!(step.kind == SYMBOL && !step.valid);
}

/// One `next_token` call from position 0 on every input of exactly 3
/// alphabet bytes, cut by `new` (see `check_any_step`). With a symbolic
/// cursor, 3 bytes did not finish within 20 minutes (see the module doc).
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(5)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str)]
#[kani::stub(core::str::from_utf8, stub_from_utf8)]
fn next_token_from_start_len3() {
    let step = check_any_step::<3>(Some(0));
    kani::cover!(step.cut == 3 && step.consumed == 3 && step.kind == SYMBOL);
    kani::cover!(step.cut < 3 && step.kind == STOP);
    kani::cover!(step.kind == STRING && step.unterminated);
    kani::cover!(step.kind == STRING && !step.unterminated && step.cut == 3);
    kani::cover!(step.escaped_end);
    kani::cover!(step.kind == INTEGER && step.consumed == 3);
    kani::cover!(step.kind == FLOAT && step.consumed == 3);
    kani::cover!(step.kind == OTHER && step.consumed == 2);
    kani::cover!(step.kind == INSTANCE);
    kani::cover!(step.kind == UNKNOWN && step.valid);
    kani::cover!(step.kind == SYMBOL && !step.valid);
}
// ---------------------------------------------------------------------------
// Symbol spellings (stubbed as above): which names the scanner reads back
// as exactly that SYMBOL. `implode$` and `save-facts` write a SYMBOL as its
// name (value_print.rs, checked on chosen names in value_print's proofs),
// so this characterizes the SYMBOL round trip.
// ---------------------------------------------------------------------------

/// Whether `name` (valid UTF-8) reads back as exactly one SYMBOL spelled
/// `name`, per the documented scanner (module doc, docs/compatibility.md
/// "string-to-field", CLIPS 6.30 `GetToken`): it is not empty; its first
/// byte starts a symbol (a letter, a UTF-8 lead byte, or printable ASCII
/// other than `"()&|~;?`, which includes `<`, `$`, `[`, digits, signs and
/// `.`); every later byte is a symbol byte (printable ASCII other than the
/// delimiters `<"()&|~;` and space, or a UTF-8 byte 80..F7); and it is not
/// another token: not `$?...` (a multifield variable), not `[x]` with
/// something between the brackets (an instance name), and not a number of
/// the `[+-]? D* (. D*)? ([eE] [+-]? D+)?` grammar with a mantissa digit.
#[cfg(kani_stubbing)]
fn spec_reads_back_as_symbol(name: &[u8]) -> bool {
    let n = name.len();
    if n == 0 {
        return false;
    }
    let first = name[0];
    let starts = spec_letter(first)
        || spec_utf8_lead(first)
        || (spec_printable(first)
            && !matches!(first, b'"' | b'(' | b')' | b'&' | b'|' | b'~' | b';' | b'?'));
    if !starts {
        return false;
    }
    let mut i = 1;
    while i < n {
        if !spec_symbol_byte(name[i]) {
            return false;
        }
        i += 1;
    }
    if first == b'$' && n >= 2 && name[1] == b'?' {
        return false;
    }
    if n > 2 && first == b'[' && name[n - 1] == b']' {
        return false;
    }
    !spec_is_number(name)
}

/// Whether all of `word` is a CLIPS number: `[+-]? D* (. D*)? ([eE] [+-]?
/// D+)?` with at least one mantissa digit.
#[cfg(kani_stubbing)]
fn spec_is_number(word: &[u8]) -> bool {
    let n = word.len();
    let mut i = 0;
    if i < n && (word[i] == b'+' || word[i] == b'-') {
        i += 1;
    }
    let integral_end = spec_digits_end(word, i, n);
    let mut mantissa = integral_end - i;
    i = integral_end;
    if i < n && word[i] == b'.' {
        let fraction_end = spec_digits_end(word, i + 1, n);
        mantissa += fraction_end - (i + 1);
        i = fraction_end;
    }
    if i < n && (word[i] == b'e' || word[i] == b'E') {
        i += 1;
        if i < n && (word[i] == b'+' || word[i] == b'-') {
            i += 1;
        }
        let exponent_end = spec_digits_end(word, i, n);
        if exponent_end == i {
            return false;
        }
        i = exponent_end;
    }
    i == n && mantissa > 0
}

/// A byte of the symbol-name alphabet: NUL, `a`, `e`, `1`, `+`, `-`, `.`,
/// `[`, `]`, `$`, `?`, `<`, `"`, `(`, space, `;`, and the two bytes of `é`.
#[cfg(kani_stubbing)]
fn any_name_byte() -> u8 {
    kani::any_where(|b: &u8| {
        matches!(
            *b,
            0 | b'a'
                | b'e'
                | b'1'
                | b'+'
                | b'-'
                | b'.'
                | b'['
                | b']'
                | b'$'
                | b'?'
                | b'<'
                | b'"'
                | b'('
                | b' '
                | b';'
                | 0xc3
                | 0xa9
        )
    })
}

/// Every valid UTF-8 name of exactly `N` bytes over the alphabet above:
/// the scanner (`new`, then `next_token`) returns one SYMBOL spelled
/// exactly like the name and stops at its end (where the next call returns
/// `Stop`: `next_token_any_step_len2`) iff `spec_reads_back_as_symbol`.
/// Returns the name for covers.
#[cfg(kani_stubbing)]
fn check_symbol_name<const N: usize>() -> ([u8; N], bool) {
    let mut name = [0u8; N];
    let mut i = 0;
    while i < N {
        name[i] = any_name_byte();
        i += 1;
    }
    kani::assume(spec_utf8::<N>(&name));
    let mut scanner = FieldScanner::new(&name);
    let field = scanner.next_token();
    let reads_back = scanner.cursor == N
        && matches!(&field.token, FieldToken::Symbol(text) if bytes_eq(text, &name));
    let expected = spec_reads_back_as_symbol(&name);
    assert!(reads_back == expected);
    (name, expected)
}

/// Names of 1 and 2 bytes (see `check_symbol_name`); the empty name does
/// not read back (the scan stops at once).
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str)]
#[kani::stub(core::str::from_utf8, stub_from_utf8)]
fn symbol_name_reads_back_iff_reference_len1_2() {
    assert!(!spec_reads_back_as_symbol(&[]));
    assert!(FieldScanner::new(&[]).next_token().token == FieldToken::Stop);
    let (one, expected) = check_symbol_name::<1>();
    kani::cover!(expected && one == *b"$");
    kani::cover!(!expected && one == *b"1");
    kani::cover!(!expected && one == *b"?");
    let (two, expected) = check_symbol_name::<2>();
    kani::cover!(expected && two == *b"\xc3\xa9");
    kani::cover!(expected && two == *b"<a");
    kani::cover!(expected && two == *b"1e");
    kani::cover!(!expected && two == *b"$?");
    kani::cover!(!expected && two == *b"a<");
    kani::cover!(!expected && two == *b".1");
    kani::cover!(!expected && two[1] == 0);
}

/// Names of 3 bytes (see `check_symbol_name`).
#[cfg(kani_stubbing)]
#[kani::proof]
#[kani::unwind(5)]
#[kani::stub(<f64 as core::str::FromStr>::from_str, stub_f64_from_str)]
#[kani::stub(core::str::from_utf8, stub_from_utf8)]
fn symbol_name_reads_back_iff_reference_len3() {
    let (name, expected) = check_symbol_name::<3>();
    kani::cover!(expected && name[0] == b'1');
    kani::cover!(expected && name == *b"[a?");
    kani::cover!(!expected && name == *b"1e1");
    kani::cover!(!expected && name == *b"[a]");
    kani::cover!(!expected && name == *b"$?a");
}
