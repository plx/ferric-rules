//! Kani proof harnesses for `field_scanner`, the CLIPS 6.30 `scanner.c`
//! port behind `string-to-field`, `explode$` and `read`.
//!
//! The reference these harnesses compare against is written in this file
//! from CLIPS 6.30's scanner as documented (the module doc, docs/
//! compatibility.md "string-to-field", and `GetToken` / `ScanSymbol` /
//! `ScanString` / `ExpandStringWithChar`): byte-class predicates and
//! end-position searches, not a copy of the production cursor code.
//!
//! What is proved, on the production code [bounds]:
//!
//! - `new_ends_at_first_nul`: `FieldScanner::new` keeps exactly the bytes
//!   before the first NUL (all of them without one), borrowed in place, and
//!   starts at 0 [every byte string of length <= 8]. Every other harness
//!   relies on this invariant: a scanner's input has no NUL.
//! - `skip_blanks_matches_reference`: blank and comment skipping (space,
//!   LF, FF, CR, tab; `;` through the next CR or LF, or the end; vertical
//!   tab is not blank) stops exactly where CLIPS does, from every start
//!   position [every byte string of length <= 6].
//! - `append_string_byte_matches_reference`: backspace erases back to and
//!   including the last byte at index >= 1 that is not a UTF-8
//!   continuation byte (everything if none), other bytes append [every
//!   buffer of length <= 3, every byte].
//! - `first_token_after_letter`, `first_token_after_utf8_lead_c0_db`,
//!   `first_token_after_utf8_lead_dc_f7`, `first_token_after_other_printable`,
//!   `first_token_after_variable_marks`, `first_token_single_byte`,
//!   `first_token_string`, `first_token_after_blanks`: one `next_token` call
//!   returns the reference's token (kind; spelling, or decoded text for
//!   strings; instance-name brackets stripped; `Cow::Borrowed` except for a
//!   string that needed decoding), the reference's notice (unterminated
//!   string only), and leaves the cursor exactly after the token: within
//!   the input, and strictly advanced unless only blanks remained.
//!   `print_form` is the spelling for non-value tokens and `None` for
//!   values. First bytes: all 52 letters, all 56 UTF-8 lead bytes, all 19
//!   other printable symbol starts, `?` `$` `<` `"`, and 11 representatives
//!   of the 105 bytes that form a token on their own (all of them are in
//!   the concrete harnesses below); each first byte alone and followed by every
//!   3-byte tail of non-NUL bytes (so symbols, instance names, variables,
//!   wildcards, global variables, escapes, backspace erasure across UTF-8
//!   sequences, the trailing-backslash 0xff byte and unterminated strings);
//!   blanks and a comment before a token.
//! - `first_token_every_byte_concrete_{01_3f,40_7f,80_bf,c0_ff}`: all 255
//!   non-NUL first bytes (including the 14 number starts), alone and
//!   followed by `a` and a space, classify as the reference says. With the
//!   symbolic harnesses above this makes the first-byte dispatch
//!   exhaustive.
//! - `number_tokens_concrete`: number tokens on 28 chosen inputs, scanned
//!   to the end: integers, `-0`, the `i64` boundaries with and without the
//!   `[SCANNER1]` saturation notice, malformed numbers that are symbols
//!   (and never saturate), and where a number ends (CLIPS delimiters, a
//!   UTF-8 continuation byte or a byte >= 0xf8 ends it; a UTF-8 lead byte
//!   makes it a symbol), with expected values written from the docs.
//! - `implode_string_round_trip`, `implode_string_round_trip_concrete`:
//!   the scanner side of `explode$` of `implode$`. The documented
//!   `implode$` spelling (quoted; `"` and `\` escaped) scans back to
//!   exactly the original, closed and fully consumed, iff the content
//!   contains neither NUL nor backspace; otherwise the result is what CLIPS
//!   produces (content up to the first NUL, unterminated with the notice;
//!   backspaces erase) [every 3-byte content without NUL, `"` and `\`;
//!   chosen contents with escapes and NULs]. CLIPS behaves the same (its
//!   `implode$` does not escape backspace, and its strings cannot hold
//!   NUL), so this characterizes where the documented round trip
//!   (docs/compatibility.md, `implode$`) holds rather than showing a
//!   defect. The spelling is built from the documented rule: that
//!   `append_implode_field` produces it is not checked (Kani cannot print a
//!   STRING `Value`; see value_print's proofs).
//! - `documented_spellings_scan_concrete`: the scanner side of the round
//!   trip for non-STRING values, on the `implode$` spellings value_print's
//!   proofs establish: INTEGERs at the `i64` limits, a plain symbol and
//!   `[w]` come back; `inf.0`, `-inf.0`, `nan.0`, `[]`, `42` as a symbol,
//!   `a b`, the empty spelling (empty symbol, VOID) and `<Dummy Fact>` do
//!   not (they follow CLIPS, so this is a characterization, not a defect).
//! - `print_forms_and_notices`: the exact `print_form` texts and the
//!   `[SCANNER1]` notices' routers and texts.
//!
//! Why number tokens are only checked on concrete inputs: `next_token`
//! hands every token that starts with a digit, sign or `.` to the parser's
//! `scan_number`, whose float branch calls `str::parse::<f64>`. Kani cannot
//! prune that branch for symbolic bytes, and core's `dec2flt` (Eisel-Lemire
//! with a big-decimal fallback) is far beyond this machine: `scan_number`
//! on 2 symbolic bytes produced 5.9M variables / 36M clauses and ran out of
//! 7 GB; restricting the alphabet to bytes that cannot form a number does
//! not help (the branch is still explored); even the concrete token
//! `1.5e3` ran out of memory in the slow-path loops. So every symbolic
//! harness fixes the byte at each token start (which is why the token is
//! read on a scanner built directly over a NUL-free input of fixed length,
//! the invariant `new` establishes: through `new`, a symbolic NUL cut
//! makes the dispatch symbolic), and number tokens are concrete and
//! limited to inputs that do not parse as floats.
//!
//! Gaps: float tokens (`1.5`, `.5`, `1e3`) are not checked at all here;
//! whole-input scans (`explode$` of a symbolic string) are covered by the
//! per-token results plus progress, not by a harness; tails are 3 bytes;
//! the integer scanner (`scan_integer` saturation) is checked only on the
//! listed inputs. The parser crate's own `numeric_scanner` proofs, if any,
//! are separate.

use super::*;

/// Length of the symbolic tail that follows a fixed first byte.
const TAIL: usize = 3;

/// Capacity of the reference decoder's output buffer.
const SPEC_BUF: usize = TAIL + 1;

/// Longest byte string the bounded comparison accepts.
const MAX_CMP: usize = TAIL + 1;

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
    (b'0'..=b'9').contains(&byte) || byte == b'+' || byte == b'-' || byte == b'.'
}

/// A byte `ScanSymbol` keeps: printable and not one of `<"()&|~;` (or the
/// space), or any UTF-8 lead or continuation byte.
fn spec_symbol_byte(byte: u8) -> bool {
    let delimiter = byte == b'<'
        || byte == b'"'
        || byte == b'('
        || byte == b')'
        || byte == b'&'
        || byte == b'|'
        || byte == b'~'
        || byte == b';';
    (spec_printable(byte) && !delimiter) || spec_utf8_lead(byte) || spec_utf8_continuation(byte)
}

/// The end of the run of symbol bytes starting at `from`.
fn spec_symbol_end(input: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < input.len() && spec_symbol_byte(input[i]) {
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
    bytes: [u8; SPEC_BUF],
    len: usize,
}

impl SpecString {
    fn new() -> Self {
        Self {
            bytes: [0; SPEC_BUF],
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
        while i < SPEC_BUF {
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
    /// A number start: outside the symbolic harnesses (see the module doc).
    Number,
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
        (SpecToken::Number, start)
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

/// Element-wise byte equality for slices of at most `MAX_CMP` bytes. The
/// loop has a fixed trip count, so a symbolic length does not unroll it to
/// the harness's unwinding bound.
fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() || a.len() > MAX_CMP {
        return false;
    }
    let mut i = 0;
    while i < MAX_CMP {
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

/// Runs `next_token` once on a scanner at `from` over `input` (no NUL:
/// the invariant `FieldScanner::new` establishes) and checks the token,
/// the notice, the new cursor and `print_form` against the reference.
fn check_next_token(input: &[u8], from: usize) -> Outcome {
    let mut scanner = FieldScanner {
        input,
        cursor: from,
    };
    let field = scanner.next_token();
    let (expected, end) = spec_first_token(input, from);
    assert!(
        !matches!(expected, SpecToken::Number),
        "number starts are excluded"
    );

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
        _ => panic!("token kind differs from the reference"),
    };
    if kind != STRING {
        assert!(field.notice.is_none());
    }
    Outcome {
        kind,
        consumed: scanner.cursor - from,
        borrowed,
        notice: field.notice,
    }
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
/// (Inputs that end earlier are covered by tails whose bytes delimit the
/// token, and by `first_token_every_byte_concrete`.)
fn check_first_byte(first: u8, tail: &[u8; TAIL]) -> Outcome {
    let input = [first, tail[0], tail[1], tail[2]];
    check_next_token(&input[..1], 0);
    check_next_token(&input, 0)
}

/// Checks a first byte that forms a token on its own, at input lengths 1
/// and TAIL+1, from position 0 and (after a symbolic non-NUL byte that
/// must not be read) from position 1.
fn check_single_byte(first: u8, tail: &[u8; TAIL]) -> Outcome {
    let input = [first, tail[0], tail[1], tail[2]];
    check_next_token(&input[..1], 0);
    let shifted = [tail[2], first, tail[0], tail[1]];
    check_next_token(&shifted, 1);
    check_next_token(&input, 0)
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

/// First tokens that start with one of the 52 ASCII letters [every non-NUL
/// tail of 0..=3 bytes].
#[kani::proof]
#[kani::unwind(6)]
fn first_token_after_letter() {
    let tail = any_tail();
    for_each_byte!(check_first_byte, &tail;
        b'A', b'B', b'C', b'D', b'E', b'F', b'G', b'H', b'I', b'J', b'K', b'L', b'M',
        b'N', b'O', b'P', b'Q', b'R', b'S', b'T', b'U', b'V', b'W', b'X', b'Y', b'Z',
        b'b', b'c', b'd', b'e', b'f', b'g', b'h', b'i', b'j', b'k', b'l', b'm',
        b'n', b'o', b'p', b'q', b'r', b's', b't', b'u', b'v', b'w', b'x', b'y', b'z',
    );
    let probe = check_first_byte(b'a', &tail);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 4);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 1);
    kani::cover!(probe.kind == SYMBOL && probe.consumed == 2 && tail[1] == b'(');
}

/// First tokens that start with a UTF-8 lead byte 0xc0..=0xdb [every
/// non-NUL tail of 0 or 3 bytes].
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

/// First tokens that start with a UTF-8 lead byte 0xdc..=0xf7 [every
/// non-NUL tail of 0 or 3 bytes].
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
/// `}`) [every non-NUL tail of 0..=3 bytes].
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
/// symbols [every non-NUL tail of 0..=3 bytes].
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
/// run was still in symbolic execution after 9 minutes.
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

/// Checks a concrete input whose first token starts with a number byte:
/// a lone digit is that INTEGER, a lone sign or point is a SYMBOL, and a
/// number byte followed by a letter is a malformed number, so a SYMBOL of
/// both bytes (CLIPS `ScanNumber`, docs/compatibility.md).
fn check_number_start(first: u8) {
    let alone = [first];
    let mut scanner = FieldScanner {
        input: &alone,
        cursor: 0,
    };
    let field = scanner.next_token();
    assert!(field.notice.is_none() && scanner.cursor == 1);
    match field.token {
        FieldToken::Integer(value) => {
            assert!(first.is_ascii_digit() && value == i64::from(first - b'0'));
        }
        FieldToken::Symbol(spelling) => {
            assert!(!first.is_ascii_digit() && bytes_eq(&spelling, &alone));
        }
        _ => panic!("unexpected token"),
    }
    let word = [first, b'a', b' '];
    let mut scanner = FieldScanner {
        input: &word,
        cursor: 0,
    };
    let field = scanner.next_token();
    assert!(scanner.cursor == 2);
    let FieldToken::Symbol(spelling) = field.token else {
        panic!("unexpected token");
    };
    assert!(bytes_eq(&spelling, &word[..2]));
}

/// Every byte in `lo..=hi` as the first byte of a concrete input, alone and
/// followed by `a` and a space: the token, the cursor and `print_form`
/// agree with the reference (number starts with the CLIPS number grammar).
fn check_every_first_byte(lo: u8, hi: u8) {
    let mut first = lo;
    loop {
        if spec_number_start(first) {
            check_number_start(first);
        } else {
            check_next_token(&[first], 0);
            check_next_token(&[first, b'a', b' '], 0);
        }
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
/// unterminated notice, and borrowing [every non-NUL tail of 0..=3 bytes].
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
                check_next_token(&[$blank, b'a', tail[0], tail[1]], 0);
                check_next_token(&[$blank, b'(', tail[0], tail[1]], 0);
                check_next_token(&[$blank, 0x7f, tail[0], tail[1]], 0);
            )+
        };
    }
    after_blank!(b' ', b'\t', b'\n', b'\r', 0x0c);
    let outcome = check_next_token(&[0x0c, b'a', tail[0], tail[1]], 0);
    kani::cover!(outcome.kind == SYMBOL && outcome.consumed == 4);
    kani::cover!(outcome.kind == SYMBOL && outcome.consumed == 2 && tail[0] == b' ');
    check_next_token(b";x\ra", 0);
    check_next_token(b";x\na", 0);
    check_next_token(b"; \x0b(", 0);
    check_next_token(b";\n\ta", 0);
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
/// The spelling is built from the documented rule, not by
/// `append_implode_field`: Kani cannot print a STRING `Value` (see
/// value_print's module doc). The token is read with `scan_string` from
/// just after the opening quote, which is what `next_token` does on a
/// leading `"` (field_scanner.rs:109-112, checked in `first_token_string`),
/// on a scanner built over the NUL-free spelling (`new_ends_at_first_nul`).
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

/// Builds the documented `implode$` spelling of `content` in `out`
/// (quoted, `"` and `\` escaped) and scans it with `next_token`, returning
/// the decoded text and the notice.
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
