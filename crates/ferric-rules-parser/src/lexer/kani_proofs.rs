//! Kani proof harnesses for `lexer`.
//!
//! Lexing *symbolic* whole sources is out of Kani's reach here (see Gaps),
//! so the lexer is verified in two layers, both on the production code: the
//! `Lexer` methods that the dispatcher (`lex_until`) hands each token to,
//! called directly on templates with a symbolic or enumerated character; and `lex`,
//! `lex_first` and `lex_at` on concrete sources (with a symbolic start line
//! and column for `lex_at`). The independent specifications are: a
//! line/column count from the documented line-ending rule (CR, LF and CRLF
//! each end one line, lexer.rs:257 and docs/compatibility.md; a column
//! counts characters); CLIPS 6.30's symbol characters (printable ASCII
//! except `<"()&|~;`, as documented for
//! `numeric_scanner::is_symbol_continuation`); the escape rule documented at
//! lexer.rs:302 (completed from the code for `\r` and for other escapes,
//! which the comment does not mention, so for those the oracle pins the
//! current behaviour rather than checking it independently) and, for
//! comparison, CLIPS 6.30's; and declarative maximal-munch descriptions of
//! each token.
//!
//! Character predicates:
//! - `is_symbol_char_on_ascii_is_clips_minus_four_plus_less_than`: on ASCII,
//!   `is_symbol_char` (and `is_symbol_start`) accepts exactly CLIPS's symbol
//!   characters minus `,`, `` ` ``, `?` and `:`, plus `<` (83 characters)
//!   [all 128, enumerated].
//! - `is_symbol_char_off_ascii_examples`: off ASCII it follows
//!   `char::is_alphanumeric`: `é`, `中`, `²` accepted; U+00A0, `€`, `😀`
//!   rejected [six concrete characters].
//! - `is_bracket_symbol_char_matches_doc`: `is_bracket_symbol_char` is
//!   exactly its documentation [every `char`].
//!
//! Token methods. Besides its own property, each harness checks that exactly
//! one token (or error) is emitted and that its span runs from the start
//! position to where the lexer stopped, which is non-empty, in bounds, and
//! at the independent line/column count of that offset (the advance and
//! comment harnesses also check that the character iterator stays in step
//! with the position; only `advance` moves either):
//! - `advance_tracks_lines_and_columns`: `advance` keeps offset, line and
//!   column equal to the independent count after every character and is a
//!   no-op at the end [every valid 5-byte source over a letter, space, tab,
//!   LF, CR and `é`].
//! - `skip_comment_stops_at_cr_or_lf`: after `;`, a comment stops at the
//!   first CR or LF or at the end and emits nothing [`;` + 4 bytes over a
//!   letter, space, `;`, `"`, CR, LF and `é`].
//! - `lex_string_unterminated_runs_to_the_end`: `"c` is one
//!   `UnterminatedString` error spanning the whole input (also for a final
//!   lone backslash) except `""`, which is one empty `String` token [every
//!   ASCII character `c`; the error carries no decoded text, so decoding is
//!   not checked by this harness].
//! - `lex_string_contents_follow_the_escape_rule`: string literals decode
//!   per Ferric's rule (`\n`, `\t`, `\r` become LF, TAB, CR; `\"` and
//!   `\\` become `"` and `\`; any other escaped character keeps its
//!   backslash) and end at the first unescaped quote: the decoded bytes are
//!   exactly the oracle's [`"\c"` and `"c"` for `c` in `n`, `t`, `r`, `"`,
//!   `\`, `q`, `a`, LF, CR, space; concrete].
//! - `lex_variable_reads_single_names`, `lex_variable_reads_global_names`,
//!   `lex_multivar_reads_names`: a variable's name is exactly the source
//!   text it spans, made of symbol characters, stops before `<-`, is
//!   maximal, and (globals) ends at a closing `*` and takes at most one `::`
//!   module separator after a non-empty name [the templates `?ca`, `?a<c`,
//!   `?*acb*`, `?*a:cb`, `$?a<c` for every `c` in a letter, `*`, `:`, `<`,
//!   `-`, space, `é`; concrete].
//! - `lex_symbol_spelling_is_the_maximal_source_text`: a symbol's spelling
//!   is exactly the source text, made of symbol characters and `::`
//!   separators followed by a symbol character, and maximal; a
//!   `[`-prefixed token is the maximal run of bracket characters and is the
//!   `InstanceName` of the text between the brackets exactly when longer
//!   than two bytes and closed by `]` [the templates `a:cb` and `[a]c` for
//!   the same seven characters; concrete].
//! - `lex_variable_and_symbol_boundaries`: the cases those templates miss:
//!   `?*::b*` (no separator before a name), `?*a::b::c*` (at most one
//!   separator in a global), `a::b::c` (any number in a symbol) and `[]`
//!   (a `Symbol`, not an empty `InstanceName`) [concrete].
//!
//! Whole sources:
//! - `lex_whole_source_rule_shape`, `lex_whole_source_globals_and_operators`,
//!   `lex_whole_source_comments_strings_numbers`: token spans are non-empty,
//!   in bounds, ordered and non-overlapping; every byte outside them is
//!   whitespace or comment; every span's positions equal the independent
//!   count; and `lex_first` returns exactly the tokens of the first
//!   expression (up to the first token at which the count of `(` minus `)`
//!   is at most zero) [three concrete sources covering every token kind but
//!   `Float`, CR, LF and CRLF, comments, escapes and `é`]. These do not
//!   look at token kinds or values.
//! - `lex_whole_source_nested_expression`: the same on `((a)b)c`, where
//!   `lex_first` must track nesting depth (6 of 7 tokens).
//! - `lex_tokens_relex_variables`, `lex_tokens_relex_operators`,
//!   `lex_tokens_relex_globals_and_instances`,
//!   `lex_tokens_relex_strings_and_numbers` (`check_relex`): the token
//!   spans are exactly the byte ranges written by hand from the token
//!   grammar, and the source text under each span, lexed on its own, is
//!   exactly that token, so no token depends on context outside its span
//!   [the concrete sources `?x<-$?y`, `(=&|~:)`, `?*M::g* [i] =>` and
//!   `"a\"\n" 1st -7`].
//! - `lex_reports_unterminated_strings_in_bounds` [concrete sources].
//! - `lex_at_shifts_positions_by_the_start`: `lex_at` equals `lex` with
//!   lines shifted by `line - 1` and first-line columns by `column - 1`
//!   (`0` meaning `1`), for tokens and errors [one concrete source with CR,
//!   LF, CRLF, a multi-line string and `é`, and one unterminated string;
//!   every `u32` line up to `u32::MAX` minus the number of line endings and
//!   every column up to `u32::MAX` minus the number of characters on the
//!   first line, i.e. exactly the starts whose positions are
//!   representable].
//! - `lex_at_never_panics`: **expected to fail**, defect 1.
//!
//! Defects:
//! 1. `lex_at` (public through `parse_sexprs_at`, `Engine::eval_str_at` and
//!    `Engine::load_str_at`) accepts any `u32` line and column, and
//!    `Position::advance` overflows from column `u32::MAX` or line
//!    `u32::MAX`: `parse_sexprs_at("a", FileId(0), 1, u32::MAX)` panics with
//!    "attempt to add with overflow" (span.rs:48) in debug builds and
//!    reports column 0 in release builds.
//! 2. `lex_string_matches_clips_scanstring` (**expected to fail**): CLIPS
//!    6.30's `ScanString` makes the character after a backslash literal, as
//!    Ferric's own CLIPS field scanner does, but the source lexer turns
//!    `\n`, `\t`, `\r` into control characters and keeps the backslash of
//!    other escapes. `(eq "a\nb" (string-to-field "\"a\\nb\""))` is FALSE
//!    (CLIPS: TRUE, both are `anb`) and `(str-length "\q")` is 2 (CLIPS: 1).
//!    docs/compatibility.md does not list the difference, and the comment at
//!    lexer.rs:302 omits `\r` and the keep-the-backslash rule.
//! 3. The symbol-character characterization above differs from CLIPS 6.30
//!    and from Ferric's own CLIPS field scanner: `a<b` is one symbol in
//!    source but two fields for `(explode$ "a<b")`, while `a,b`, `a:b`,
//!    `a?b` and `a` U+00A0 `b` are one field for `explode$` but, in source,
//!    a lexical error, a `Colon` token, a variable, and a lexical error.
//!    docs/compatibility.md does not list the difference.
//!
//! Gaps (measured): `lex` on two symbolic characters ran out of the 7 GB
//! budget. Any symbolic character can reach `lex_number`, whose
//! `scan_number` calls `str::parse::<f64>` (see
//! numeric_scanner/kani_proofs.rs), and the unexpected-character arm, whose
//! `format!("{ch:?}")` pulls in the formatting machinery; CBMC prunes
//! neither for alphabets that avoid them (building each byte from `match`
//! arms that assign constants did not prune `scan_number`'s float branch
//! either; see numeric_scanner/kani_proofs.rs). So the dispatcher `lex_until`
//! itself (its whitespace, delimiter and operator arms, the `=`/`<`/`$`
//! look-ahead, the `first_only` depth logic) is checked only on the
//! concrete sources above. `Float` tokens and `UnexpectedCharacter` errors
//! are not checked at all: even the concrete source `a` LF `,` (one
//! unexpected character) ran out of memory after 14 minutes in the
//! formatting machinery behind `format!("{ch:?}")`. String literals are
//! checked symbolically only for `"c` (one symbolic ASCII byte: outcome and
//! span; the error of an unterminated literal carries no decoded text):
//! `"c"`, `"\c"`, two symbolic bytes, one symbolic `char` pushed onto a
//! `String`, and reading even one byte of the decoded heap buffer with a
//! symbolic input ran out of memory, so escape decoding is checked on 10
//! concrete samples. Variables and symbols are checked on concrete samples
//! only: with any symbolic character (even one ASCII byte in `?ca`),
//! `is_symbol_char` sends CBMC through the Unicode tables behind
//! `char::is_alphanumeric` and ran out of memory, as did `lex_multivar` on
//! two symbolic bytes. Multi-byte characters inside tokens are covered only
//! by `é` in the samples and concrete sources and by
//! `advance`/`skip_comment`; the lexer's character iterator is checked
//! against its position only in those two harnesses (peeking it in the
//! token harnesses also ran out of memory). Concrete lexing is itself
//! costly under Kani (tens of seconds per call), which limited the concrete
//! sources to the ones above: a harness with six longer sources did not
//! finish in 20 minutes. An earlier attempt to re-lex every token of
//! `(r ?x<-$?y)` also did not finish in 20 minutes; slicing each token's
//! text at constant, hand-written offsets (`check_relex`) makes re-lexing
//! cheap (20 to 40 seconds per short source), but adding it to the
//! whole-source harnesses made the SAT solver run out of memory, so the
//! re-lex property is checked on the four short concrete sources above
//! only, not on symbolic text.

use super::*;

// ---------------------------------------------------------------------------
// Symbolic sources and independent specifications.
// ---------------------------------------------------------------------------

/// The UTF-8 encoding of `é` (U+00E9), the multi-byte character of the
/// harness alphabets: two bytes, alphabetic, so a symbol character.
const E_ACUTE: [u8; 2] = [0xc3, 0xa9];

/// `N` symbolic bytes, each satisfying `allowed`.
fn bytes_where<const N: usize>(allowed: impl Fn(u8) -> bool) -> [u8; N] {
    let bytes: [u8; N] = kani::any();
    let mut i = 0;
    while i < N {
        kani::assume(allowed(bytes[i]));
        i += 1;
    }
    bytes
}

/// Borrow symbolic bytes as `&str` (the lexer's input type), assuming they
/// are valid UTF-8.
fn as_source(bytes: &[u8]) -> &str {
    let parsed = std::str::from_utf8(bytes);
    kani::assume(parsed.is_ok());
    parsed.unwrap()
}

/// Independent line/column count at byte `offset` of `bytes`, from the
/// lexer's line-ending rule (CR, LF and CRLF each end one line: lexer.rs:257
/// "CRLF is one line ending", docs/compatibility.md "Comments end at CR or
/// LF, including files that use CR-only line endings"): the line is 1 plus
/// the number of line endings before `offset`; the column is 1 plus the
/// number of characters (UTF-8 non-continuation bytes) after the last CR or
/// LF.
fn spec_line_column(bytes: &[u8], offset: usize) -> (u32, u32) {
    let mut line = 1;
    let mut column = 1;
    let mut i = 0;
    while i < offset {
        let b = bytes[i];
        if b == b'\r' {
            line += 1;
            column = 1;
        } else if b == b'\n' {
            if i == 0 || bytes[i - 1] != b'\r' {
                line += 1;
            }
            column = 1;
        } else if (b & 0xc0) != 0x80 {
            column += 1;
        }
        i += 1;
    }
    (line, column)
}

/// The position the lexer must report at byte `offset` of `bytes`.
fn spec_position(bytes: &[u8], offset: usize) -> Position {
    let (line, column) = spec_line_column(bytes, offset);
    Position {
        offset,
        line,
        column,
    }
}

/// Byte index of the lexer's next character (the source length at the end).
fn next_index(lexer: &mut Lexer<'_>) -> usize {
    match lexer.chars.peek() {
        Some(&(index, _)) => index,
        None => lexer.source.len(),
    }
}

/// The lexer's state invariant: its position is the spec position of the
/// byte index of its next character.
fn assert_position_consistent(lexer: &mut Lexer<'_>, bytes: &[u8]) {
    let index = next_index(lexer);
    assert_eq!(lexer.position, spec_position(bytes, index));
}

/// ASCII symbol constituents of CLIPS 6.30 `ScanSymbol` (printable, not one
/// of the delimiters `<"()&|~ ;`), as documented for
/// `numeric_scanner::is_symbol_continuation`.
fn spec_clips_symbol_ascii(c: char) -> bool {
    c.is_ascii_graphic() && !matches!(c, '<' | '"' | '(' | ')' | '&' | '|' | '~' | ';')
}

/// Ferric's ASCII symbol characters: CLIPS's, minus `,`, `` ` ``, `?` and
/// `:` (variables and the `Colon` token), plus `<`.
fn spec_ferric_symbol_ascii(c: char) -> bool {
    (spec_clips_symbol_ascii(c) && !matches!(c, ',' | '`' | '?' | ':')) || c == '<'
}

/// `is_symbol_char` restricted to the harness alphabets: the ASCII
/// characterization above, and `é` (alphabetic).
fn spec_symbol_char(c: char) -> bool {
    if c.is_ascii() {
        spec_ferric_symbol_ascii(c)
    } else {
        c == 'é'
    }
}

// ---------------------------------------------------------------------------
// Character predicates.
// ---------------------------------------------------------------------------

/// On ASCII, `is_symbol_char` (and `is_symbol_start`, which delegates to it)
/// accepts exactly CLIPS 6.30's printable non-delimiter characters except
/// `,`, `` ` ``, `?` and `:`, plus `<`; no control character, space, or
/// other delimiter. This characterizes where Ferric's symbols diverge from
/// CLIPS (see the module doc). The 128 characters are enumerated with a
/// concrete counter: with a symbolic character, CBMC unrolls the Unicode
/// table search behind `char::is_alphanumeric` (1519 entries) even though
/// ASCII never reaches it.
#[kani::proof]
#[kani::unwind(130)]
fn is_symbol_char_on_ascii_is_clips_minus_four_plus_less_than() {
    let mut accepted = 0;
    let mut b: u8 = 0;
    while b < 0x80 {
        let c = char::from(b);
        let actual = is_symbol_char(c);
        assert_eq!(actual, spec_ferric_symbol_ascii(c));
        assert_eq!(is_symbol_start(c), actual);
        if actual {
            accepted += 1;
        }
        b += 1;
    }
    // 62 alphanumerics and 21 punctuation characters.
    assert_eq!(accepted, 83);
}

/// Off ASCII, `is_symbol_char` accepts exactly the Unicode alphanumerics:
/// `é`, `中` and `²` are symbol characters; `U+00A0`, `€` and `😀` are not,
/// although CLIPS 6.30 accepts every UTF-8 byte in a symbol.
#[kani::proof]
#[kani::unwind(1600)]
fn is_symbol_char_off_ascii_examples() {
    assert!(is_symbol_char('é'));
    assert!(is_symbol_char('中'));
    assert!(is_symbol_char('²'));
    assert!(!is_symbol_char('\u{a0}'));
    assert!(!is_symbol_char('€'));
    assert!(!is_symbol_char('😀'));
}

/// `is_bracket_symbol_char` is exactly its documentation: every non-ASCII
/// character and every printable ASCII character except the CLIPS
/// delimiters `<"()&|~;` (space is not printable in `is_ascii_graphic`'s
/// sense and is a delimiter), for every `char`.
#[kani::proof]
fn is_bracket_symbol_char_matches_doc() {
    let c: char = kani::any();
    let actual = is_bracket_symbol_char(c);
    assert_eq!(actual, !c.is_ascii() || spec_clips_symbol_ascii(c));
    kani::cover!(actual && c == '?');
    kani::cover!(actual && c == '\u{a0}');
    kani::cover!(!actual && c == ' ');
    kani::cover!(!actual && c == ';');
}

// ---------------------------------------------------------------------------
// Position bookkeeping and comments.
// ---------------------------------------------------------------------------

/// Bytes of the line-bookkeeping alphabet: a letter, space, tab, LF, CR and
/// the two bytes of `é`.
fn line_byte(b: u8) -> bool {
    matches!(b, b'a' | b' ' | b'\t' | b'\n' | b'\r') || E_ACUTE.contains(&b)
}

/// `Lexer::advance` keeps byte offset, line and column equal to the
/// independent count after every character of every valid source of 5 bytes
/// over the alphabet (CR, LF and CRLF each end one line; `é` is one column),
/// and leaves the position unchanged at the end of input.
#[kani::proof]
#[kani::unwind(7)]
fn advance_tracks_lines_and_columns() {
    const N: usize = 5;
    let bytes: [u8; N] = bytes_where(line_byte);
    let source = as_source(&bytes);
    let mut lexer = Lexer::new(source, FileId(0));
    assert_position_consistent(&mut lexer, &bytes);
    while lexer.advance().is_some() {
        assert_position_consistent(&mut lexer, &bytes);
    }
    let end = lexer.position;
    assert_eq!(end, spec_position(&bytes, N));
    assert!(lexer.advance().is_none());
    assert_eq!(lexer.position, end);
    std::mem::forget(lexer);

    kani::cover!(end.line == 3 && end.column == 1);
    kani::cover!(end.line == 2 && end.column == 3);
    kani::cover!(end.line == 1 && end.column == 4);
    kani::cover!(end.line == 6);
}

/// Bytes of the comment alphabet: a letter, space, `;`, `"`, CR, LF and the
/// bytes of `é`.
fn comment_byte(b: u8) -> bool {
    matches!(b, b'a' | b' ' | b';' | b'"' | b'\n' | b'\r') || E_ACUTE.contains(&b)
}

/// After the dispatcher consumes `;` (lexer.rs:133), `skip_comment` stops at
/// the first CR or LF (which it leaves for the dispatcher) or at the end of
/// input, emits nothing, and keeps the position consistent [every valid
/// 5-byte source starting with `;` over the alphabet].
#[kani::proof]
#[kani::unwind(7)]
fn skip_comment_stops_at_cr_or_lf() {
    const N: usize = 5;
    let bytes: [u8; N] = bytes_where(comment_byte);
    kani::assume(bytes[0] == b';');
    let source = as_source(&bytes);
    let mut lexer = Lexer::new(source, FileId(0));
    assert_eq!(lexer.advance(), Some(';'));
    lexer.skip_comment();

    let mut end = 1;
    while end < N && bytes[end] != b'\n' && bytes[end] != b'\r' {
        end += 1;
    }
    assert_eq!(next_index(&mut lexer), end);
    assert_position_consistent(&mut lexer, &bytes);
    assert!(lexer.tokens.is_empty() && lexer.errors.is_empty());
    std::mem::forget(lexer);

    kani::cover!(end == N);
    kani::cover!(end < N && bytes[end] == b'\r');
    kani::cover!(end == 3 && bytes[end] == b'\n' && bytes[1] == 0xc3);
}

// ---------------------------------------------------------------------------
// String literals.
// ---------------------------------------------------------------------------

/// Which escape semantics a string oracle follows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EscapeRule {
    /// Ferric's rule: lexer.rs:302 documents `\n`, `\t`, `\"` and `\\`; the
    /// code also decodes `\r` and keeps any other escape as backslash plus
    /// character.
    Ferric,
    /// CLIPS 6.30 `ScanString`: a backslash makes the next character
    /// literal, whatever it is (the rule of the runtime's field scanner,
    /// field_scanner.rs, and of the CLIPS-recorded compat case
    /// stdlib/083_string_to_field_quoted_strings_and_escapes, where `"a\nb"`
    /// reads as `anb`).
    Clips,
}

/// Width in bytes of the UTF-8 sequence that starts with `lead`.
fn spec_utf8_width(lead: u8) -> usize {
    if lead < 0x80 {
        1
    } else if (lead & 0xe0) == 0xc0 {
        2
    } else if (lead & 0xf0) == 0xe0 {
        3
    } else {
        4
    }
}

/// Decodes the string literal that starts with `bytes[0] == b'"'`: returns
/// the index of the closing quote (`None` if unterminated) and the decoded
/// content. A backslash at the end of input is dropped and leaves the
/// literal unterminated.
fn spec_string_literal(bytes: &[u8], rule: EscapeRule) -> (Option<usize>, [u8; 8], usize) {
    let mut out = [0_u8; 8];
    let mut len = 0;
    let mut i = 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return (Some(i), out, len);
        }
        if b != b'\\' {
            out[len] = b;
            len += 1;
            i += 1;
            continue;
        }
        if i + 1 == bytes.len() {
            return (None, out, len);
        }
        let escaped = bytes[i + 1];
        let width = spec_utf8_width(escaped);
        let decoded = match (rule, escaped) {
            (EscapeRule::Ferric, b'n') => Some(b'\n'),
            (EscapeRule::Ferric, b't') => Some(b'\t'),
            (EscapeRule::Ferric, b'r') => Some(b'\r'),
            (EscapeRule::Ferric, b'"' | b'\\') => Some(escaped),
            _ => None,
        };
        if let Some(d) = decoded {
            out[len] = d;
            len += 1;
        } else {
            if rule == EscapeRule::Ferric {
                out[len] = b'\\';
                len += 1;
            }
            let mut k = 0;
            while k < width {
                out[len] = bytes[i + 1 + k];
                len += 1;
                k += 1;
            }
        }
        i += 1 + width;
    }
    (None, out, len)
}

/// Element-wise byte-slice equality (avoids `memcmp`'s unwinding cost).
fn bytes_equal(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// A symbolic ASCII byte. The string harnesses place one in concrete byte
/// templates (borrowed as `&str` with `as_source`): two symbolic bytes
/// (`lex_string` on `"xy"`) ran out of memory, as did one symbolic `char`
/// pushed onto a `String`.
fn any_ascii_byte() -> u8 {
    kani::any_where(|b: &u8| *b < 0x80)
}

/// Runs `lex_string` on `source` (which starts with `"`, the dispatcher's
/// precondition at lexer.rs:150) and checks the outcome against the oracle
/// for `rule`: a terminated literal yields one `String` token with the
/// decoded content, spanning the opening through the closing quote; an
/// unterminated one yields one `UnterminatedString` error spanning to the
/// end of input; either way the lexer stops right after the span with a
/// consistent position. Returns (terminated, decoded length).
fn check_lex_string(source: &str, rule: EscapeRule) -> (bool, usize) {
    let bytes = source.as_bytes();
    let mut lexer = Lexer::new(source, FileId(0));
    lexer.lex_string();
    let (close, out, len) = spec_string_literal(bytes, rule);
    let end = close.map_or(bytes.len(), |c| c + 1);
    let span = Span::new(Position::new(), spec_position(bytes, end), FileId(0));
    if close.is_some() {
        assert!(lexer.errors.is_empty());
        assert_eq!(lexer.tokens.len(), 1);
        assert_eq!(lexer.tokens[0].span, span);
        match &lexer.tokens[0].token {
            Token::String(s) => {
                // Only the length: reading even one byte of the decoded
                // heap buffer with a symbolic input ran out of memory. The
                // exact contents are checked concretely in
                // `lex_string_contents_follow_the_escape_rule`.
                let _ = out;
                assert_eq!(s.len(), len);
            }
            _ => panic!("a terminated literal must be a String token"),
        }
    } else {
        assert!(lexer.tokens.is_empty());
        assert_eq!(lexer.errors.len(), 1);
        assert_eq!(lexer.errors[0].kind, ParseErrorKind::UnterminatedString);
        assert_eq!(lexer.errors[0].span, span);
    }
    // The lexer stops right after the span (only `advance` moves it, and
    // `advance_tracks_lines_and_columns` keeps its character iterator in
    // step with the position; peeking here as well ran out of memory).
    assert_eq!(lexer.position, span.end);
    std::mem::forget(lexer);
    (close.is_some(), len)
}

/// `"c` (no closing quote) for every ASCII character `c`: one
/// `UnterminatedString` error spanning the whole input (a final lone
/// backslash included), except `""`, which is one empty `String` token.
/// An unterminated literal's error carries no decoded text, so for every
/// `c` but `"` the oracle's decoded length is not compared with anything
/// the lexer produces (the covers on `len` only exercise the oracle).
#[kani::proof]
#[kani::unwind(4)]
fn lex_string_unterminated_runs_to_the_end() {
    let b = any_ascii_byte();
    let c = char::from(b);
    let bytes = [b'"', b];
    let (terminated, len) = check_lex_string(as_source(&bytes), EscapeRule::Ferric);
    assert_eq!(terminated, c == '"');
    kani::cover!(terminated && c == '"' && len == 0);
    kani::cover!(!terminated && c == '\\');
    kani::cover!(!terminated && c == 'a');
}

/// Lexes the literal `"\c"` (when `escaped`) or `"c"` for the concrete
/// ASCII byte `c` and checks that its decoded contents are exactly the
/// oracle's for `rule` (an unterminated literal must emit no token).
fn string_contents_match(c: u8, escaped: bool, rule: EscapeRule) -> bool {
    let mut source = String::with_capacity(4);
    source.push('"');
    if escaped {
        source.push('\\');
    }
    source.push(char::from(c));
    source.push('"');
    let mut lexer = Lexer::new(&source, FileId(0));
    lexer.lex_string();
    let (close, out, len) = spec_string_literal(source.as_bytes(), rule);
    let matches = match (close, lexer.tokens.first().map(|t| &t.token)) {
        (Some(_), Some(Token::String(s))) => bytes_equal(s.as_bytes(), &out[..len]),
        (None, None) => true,
        _ => false,
    };
    std::mem::forget(lexer);
    matches
}

/// Characters whose literals' contents are checked exactly: the documented
/// escape letters, both escapable characters, an undocumented escape
/// letter, a plain letter, LF, CR and space. (Concrete lexing costs about
/// ten seconds of symbolic execution per literal; all 128 ASCII characters
/// did not finish in 20 minutes.)
const STRING_SAMPLES: [u8; 10] = [
    b'n', b't', b'r', b'"', b'\\', b'q', b'a', b'\n', b'\r', b' ',
];

/// The decoded contents of `"\c"` and `"c"` are exactly the oracle's under
/// Ferric's rule, for every `c` in `STRING_SAMPLES` (enumerated with a
/// concrete counter, so each literal is lexed concretely).
#[kani::proof]
#[kani::unwind(12)]
fn lex_string_contents_follow_the_escape_rule() {
    let mut i = 0;
    while i < STRING_SAMPLES.len() {
        assert!(string_contents_match(
            STRING_SAMPLES[i],
            true,
            EscapeRule::Ferric
        ));
        assert!(string_contents_match(
            STRING_SAMPLES[i],
            false,
            EscapeRule::Ferric
        ));
        i += 1;
    }
}

/// **Expected to fail** (a CLIPS-compatibility defect, see the module doc):
/// the contents of `"\c"` for every `c` in `STRING_SAMPLES`, checked
/// against CLIPS 6.30 `ScanString`, where a backslash makes the next
/// character literal. Ferric decodes `"\n"` to a newline (CLIPS: `n`),
/// `"\t"` and `"\r"` likewise, and keeps the backslash of every other
/// escape but `\"` and `\\` (`"\q"`: CLIPS `q`, Ferric `\q`).
#[kani::proof]
#[kani::unwind(12)]
fn lex_string_matches_clips_scanstring() {
    let mut i = 0;
    while i < STRING_SAMPLES.len() {
        assert!(string_contents_match(
            STRING_SAMPLES[i],
            true,
            EscapeRule::Clips
        ));
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// Variables and symbols.
// ---------------------------------------------------------------------------

/// The character starting at byte `i` of a harness source and its width
/// (the alphabets contain ASCII and `é` only).
fn char_at(bytes: &[u8], i: usize) -> Option<(char, usize)> {
    if i >= bytes.len() {
        None
    } else if bytes[i] < 0x80 {
        Some((char::from(bytes[i]), 1))
    } else {
        Some(('é', 2))
    }
}

/// Whether the source has a symbol character at byte `i`.
fn symbol_char_at(bytes: &[u8], i: usize) -> bool {
    char_at(bytes, i).is_some_and(|(c, _)| spec_symbol_char(c))
}

/// Whether the source has `<-` at byte `i`.
fn arrow_at(bytes: &[u8], i: usize) -> bool {
    i + 1 < bytes.len() && bytes[i] == b'<' && bytes[i + 1] == b'-'
}

/// Whether the source has a module separator `::` followed by a symbol
/// character at byte `i`.
fn separator_at(bytes: &[u8], i: usize) -> bool {
    i + 2 < bytes.len() && bytes[i] == b':' && bytes[i + 1] == b':' && symbol_char_at(bytes, i + 2)
}

/// Checks the name of a single-field or multi-field variable that starts at
/// byte `name_start` and whose span ends at `end`: it is exactly the source
/// bytes in between, made of symbol characters with no `<-` starting inside,
/// and maximal (the next character is not a symbol character, or starts
/// `<-`).
fn check_variable_name(bytes: &[u8], name: &str, name_start: usize, end: usize) {
    assert!(bytes_equal(name.as_bytes(), &bytes[name_start..end]));
    let mut i = name_start;
    while i < end {
        assert!(symbol_char_at(bytes, i) && !arrow_at(bytes, i));
        i += char_at(bytes, i).map_or(1, |(_, w)| w);
    }
    assert!(!symbol_char_at(bytes, end) || arrow_at(bytes, end));
}

/// Runs a token method on `source` and checks that it emits exactly one
/// token, spanning from the start to where the lexer stopped, whose end
/// position is the independent line/column count of that offset (only
/// `advance` moves the lexer, and `advance_tracks_lines_and_columns` keeps
/// its character iterator in step with the position). Returns the lexer
/// and the end of the span.
fn lex_one<'a>(source: &'a str, method: fn(&mut Lexer<'a>)) -> (Lexer<'a>, usize) {
    let bytes = source.as_bytes();
    let mut lexer = Lexer::new(source, FileId(0));
    method(&mut lexer);
    let end = lexer.position.offset;
    assert!(end > 0 && end <= bytes.len());
    assert!(lexer.errors.is_empty());
    assert_eq!(lexer.tokens.len(), 1);
    assert_eq!(
        lexer.tokens[0].span,
        Span::new(Position::new(), spec_position(bytes, end), FileId(0))
    );
    (lexer, end)
}

/// `lex_variable` on `source` (which starts with `?`, the dispatcher's
/// precondition at lexer.rs:154): one token from the start to the lexer's
/// next character. `?*` starts a `GlobalVar` whose name is the span's text
/// after `?*`, minus the closing `*` when there is one; that name has no
/// `*` and at most one `::`, which follows a non-empty name and precedes a
/// symbol character, and without a closing `*` it is maximal. Otherwise the
/// token is a `SingleVar` whose name is the maximal run of symbol
/// characters that stops before `<-`.
fn check_variable(source: &str) -> usize {
    let bytes = source.as_bytes();
    let (lexer, end) = lex_one(source, Lexer::lex_variable);
    match &lexer.tokens[0].token {
        Token::SingleVar(name) => {
            assert!(bytes.len() < 2 || bytes[1] != b'*');
            check_variable_name(bytes, name, 1, end);
        }
        Token::GlobalVar(name) => {
            assert!(bytes[1] == b'*');
            let closed = end > 2 && bytes[end - 1] == b'*';
            let name_end = if closed { end - 1 } else { end };
            assert!(bytes_equal(name.as_bytes(), &bytes[2..name_end]));
            let mut separators = 0;
            let mut i = 2;
            while i < name_end {
                if bytes[i] == b':' {
                    // `*` is a symbol character, so `?*a::*` is the name
                    // `a::` (the separator then ends the name).
                    assert!(i > 2 && i + 1 < name_end && separator_at(bytes, i));
                    separators += 1;
                    i += 2;
                } else {
                    assert!(bytes[i] != b'*' && symbol_char_at(bytes, i));
                    i += char_at(bytes, i).map_or(1, |(_, w)| w);
                }
            }
            assert!(separators <= 1);
            if !closed {
                let continues = symbol_char_at(bytes, end)
                    || (separators == 0 && name_end > 2 && separator_at(bytes, end));
                assert!(!continues);
            }
        }
        _ => panic!("lex_variable emits a SingleVar or a GlobalVar"),
    }
    std::mem::forget(lexer);
    end
}

/// Characters substituted into the token templates: a letter, the
/// characters with special roles in variables and symbols (`*`, `:`, `<`,
/// `-`), space and `é`. The templates are lexed concretely, one per sample:
/// with a symbolic character, `is_symbol_char` sends CBMC through the
/// Unicode tables behind `char::is_alphanumeric`, which ran out of memory
/// even for `?ca`; and about 30 concrete token lexes per harness already
/// exhaust the memory budget, which bounds the samples and templates.
const TOKEN_SAMPLES: [char; 7] = ['a', '*', ':', '<', '-', ' ', '\u{e9}'];

/// `prefix`, then `c`, then `suffix`.
fn template(prefix: &str, c: char, suffix: &str) -> String {
    let mut source = String::with_capacity(16);
    source.push_str(prefix);
    source.push(c);
    source.push_str(suffix);
    source
}

/// `lex_variable` on `?ca` and `?a<c` for every `c` in `TOKEN_SAMPLES`
/// (see `check_variable`): a name starts with a symbol character (`?*`
/// starts a global), stops before `<-` and otherwise keeps `<`.
#[kani::proof]
#[kani::unwind(24)]
fn lex_variable_reads_single_names() {
    let mut i = 0;
    while i < TOKEN_SAMPLES.len() {
        let c = TOKEN_SAMPLES[i];
        check_variable(&template("?", c, "a"));
        check_variable(&template("?a<", c, ""));
        i += 1;
    }
}

/// `lex_variable` on `?*acb*` and `?*a:cb` for every `c` in
/// `TOKEN_SAMPLES` (see `check_variable`): `*` closes a global, a single
/// `:` or another non-symbol character ends it unclosed, and `::` followed
/// by a symbol character is a module separator.
#[kani::proof]
#[kani::unwind(24)]
fn lex_variable_reads_global_names() {
    let mut i = 0;
    while i < TOKEN_SAMPLES.len() {
        let c = TOKEN_SAMPLES[i];
        check_variable(&template("?*a", c, "b*"));
        check_variable(&template("?*a:", c, "b"));
        i += 1;
    }
}

/// `lex_multivar` on `source` (which starts with `$?`, the dispatcher's
/// precondition at lexer.rs:158): one `MultiVar` token whose name is the
/// maximal run of symbol characters that stops before `<-`.
fn check_multivar(source: &str) -> usize {
    let bytes = source.as_bytes();
    let (lexer, end) = lex_one(source, Lexer::lex_multivar);
    match &lexer.tokens[0].token {
        Token::MultiVar(name) => check_variable_name(bytes, name, 2, end),
        _ => panic!("lex_multivar emits a MultiVar"),
    }
    std::mem::forget(lexer);
    end
}

/// `lex_multivar` on `$?a<c` for every `c` in `TOKEN_SAMPLES` (see
/// `check_multivar`): the name stops before `<-` and otherwise keeps `<`.
#[kani::proof]
#[kani::unwind(24)]
fn lex_multivar_reads_names() {
    let mut i = 0;
    while i < TOKEN_SAMPLES.len() {
        check_multivar(&template("$?a<", TOKEN_SAMPLES[i], ""));
        i += 1;
    }
}

/// `lex_symbol` on `source`, whose first character is one the dispatcher
/// hands it (a symbol character or `[`: lexer.rs:161, 192, 208, 216): one
/// token from the start to the lexer's next character. A `[`-prefixed
/// token is the maximal run of bracket-symbol characters and is the
/// `InstanceName` of the text between the brackets exactly when it is
/// longer than two bytes and ends in `]`; any other token is the `Symbol`
/// spelled exactly as the source text, made of symbol characters and `::`
/// separators followed by a symbol character, and maximal.
fn check_symbol(source: &str) -> usize {
    let bytes = source.as_bytes();
    let (lexer, end) = lex_one(source, Lexer::lex_symbol);
    let bracketed = bytes[0] == b'[';
    let instance = bracketed && end > 2 && bytes[end - 1] == b']';
    if bracketed {
        let mut i = 0;
        while i < end {
            let (c, w) = char_at(bytes, i).unwrap();
            assert!(!c.is_ascii() || spec_clips_symbol_ascii(c));
            i += w;
        }
        if let Some((c, _)) = char_at(bytes, end) {
            assert!(c.is_ascii() && !spec_clips_symbol_ascii(c));
        }
    } else {
        let mut i = 0;
        while i < end {
            if bytes[i] == b':' {
                assert!(i + 2 < end && separator_at(bytes, i));
                i += 2;
            } else {
                assert!(symbol_char_at(bytes, i));
                i += char_at(bytes, i).map_or(1, |(_, w)| w);
            }
        }
        assert!(!symbol_char_at(bytes, end) && !separator_at(bytes, end));
    }
    match &lexer.tokens[0].token {
        Token::InstanceName(name) => {
            assert!(instance);
            assert!(bytes_equal(name.as_bytes(), &bytes[1..end - 1]));
        }
        Token::Symbol(spelling) => {
            assert!(!instance);
            assert!(bytes_equal(spelling.as_bytes(), &bytes[..end]));
        }
        _ => panic!("lex_symbol emits a Symbol or an InstanceName"),
    }
    std::mem::forget(lexer);
    end
}

/// `lex_symbol` on `a:cb` and `[a]c` for every `c` in `TOKEN_SAMPLES` (see
/// `check_symbol`): a single `:` ends a symbol and `::` followed by a
/// symbol character continues it; a bracket token runs on after `]`
/// through bracket characters, as in CLIPS, and is an instance name only
/// when it ends in `]`.
#[kani::proof]
#[kani::unwind(24)]
fn lex_symbol_spelling_is_the_maximal_source_text() {
    let mut i = 0;
    while i < TOKEN_SAMPLES.len() {
        let c = TOKEN_SAMPLES[i];
        check_symbol(&template("a:", c, "b"));
        check_symbol(&template("[a]", c, ""));
        i += 1;
    }
}

/// The boundaries the templates above never reach (the first, second and
/// fourth were found by mutations the template harnesses did not detect):
/// a global's module separator needs a non-empty name before it (`?*::b*`
/// is the empty global `?*`), a global takes at most one separator
/// (`?*a::b::c*` is `?*a::b`), a symbol takes any number (`a::b::c` is one
/// symbol), and `[]` (two bytes) is a `Symbol`, not an empty
/// `InstanceName` (see `check_variable` and `check_symbol`).
#[kani::proof]
#[kani::unwind(24)]
fn lex_variable_and_symbol_boundaries() {
    assert_eq!(check_variable("?*::b*"), 2);
    assert_eq!(check_variable("?*a::b::c*"), 6);
    assert_eq!(check_symbol("a::b::c"), 7);
    assert_eq!(check_symbol("[]"), 2);
}

// ---------------------------------------------------------------------------
// Whole sources (concrete text; see the module doc for why).
// ---------------------------------------------------------------------------

/// Independent check that `bytes[from..to]` is only whitespace (space, tab,
/// CR, LF) and `;` comments, each running to a CR or LF or to `to`.
fn assert_only_whitespace_and_comments(bytes: &[u8], from: usize, to: usize) {
    let mut i = from;
    let mut in_comment = false;
    while i < to {
        let b = bytes[i];
        if b == b'\n' || b == b'\r' {
            in_comment = false;
        } else if b == b';' {
            in_comment = true;
        } else {
            assert!(in_comment || b == b' ' || b == b'\t');
        }
        i += 1;
    }
}

/// The token count after which `lex_first` must stop, from the
/// `parse_first_sexpr` contract (one expression): the first token at which
/// the number of `(` minus the number of `)` seen so far is at most zero,
/// or all tokens if there is none.
fn spec_first_expression_len(tokens: &[SpannedToken]) -> usize {
    let mut balance: i64 = 0;
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i].token {
            Token::LeftParen => balance += 1,
            Token::RightParen => balance -= 1,
            _ => {}
        }
        i += 1;
        if balance <= 0 {
            return i;
        }
    }
    tokens.len()
}

/// Checks the tokens `lex` returned for a concrete source: spans are in the
/// source's file, non-empty, in bounds, strictly ordered and
/// non-overlapping; every byte outside them is whitespace or comment; every
/// span's positions equal the independent line/column count. Then
/// `lex_first` must return exactly the tokens of the first expression.
fn check_tokens(source: &str, file: FileId, tokens: &[SpannedToken]) {
    let bytes = source.as_bytes();
    let mut previous_end = 0;
    for token in tokens {
        let span = token.span;
        assert_eq!(span.file_id, file);
        assert!(previous_end <= span.start.offset);
        assert!(span.start.offset < span.end.offset && span.end.offset <= bytes.len());
        assert_only_whitespace_and_comments(bytes, previous_end, span.start.offset);
        assert_eq!(span.start, spec_position(bytes, span.start.offset));
        assert_eq!(span.end, spec_position(bytes, span.end.offset));
        previous_end = span.end.offset;
    }
    assert_only_whitespace_and_comments(bytes, previous_end, bytes.len());

    let first = lex_first(source, file).expect("the first expression lexes");
    assert_eq!(first.len(), spec_first_expression_len(tokens));
    assert_eq!(first[..], tokens[..first.len()]);
}

/// The token spans of `tokens` are exactly `bounds` (byte ranges written by
/// hand from the token grammar), and the source text under each span,
/// lexed on its own, is exactly that token. The ranges are constants so
/// that each re-lexed text is a concrete slice (an earlier attempt that
/// re-lexed at offsets read back from the token vector did not finish).
fn check_relex(source: &str, tokens: &[SpannedToken], bounds: &[(usize, usize)]) {
    assert_eq!(tokens.len(), bounds.len());
    let mut k = 0;
    while k < bounds.len() {
        let (start, end) = bounds[k];
        assert_eq!(tokens[k].span.start.offset, start);
        assert_eq!(tokens[k].span.end.offset, end);
        let relexed = lex(&source[start..end], FileId(0)).expect("a token's text lexes");
        assert_eq!(relexed.len(), 1);
        assert_eq!(relexed[0].token, tokens[k].token);
        assert_eq!(relexed[0].span.end.offset, end - start);
        k += 1;
    }
}

/// `check_tokens` on a concrete source that lexes without errors.
fn check_whole_source(source: &str) {
    let file = FileId(7);
    let tokens = lex(source, file).expect("the source lexes");
    check_tokens(source, file, &tokens);
}

/// `check_relex` on the tokens `lex` returns for `source`.
fn check_source_relexes(source: &str, bounds: &[(usize, usize)]) {
    let tokens = lex(source, FileId(0)).expect("the source lexes");
    check_relex(source, &tokens, bounds);
}

/// `check_whole_source` on a rule-shaped source: parentheses, symbols,
/// variables, the compact `?x<-` assignment and a multi-field variable.
#[kani::proof]
#[kani::unwind(24)]
fn lex_whole_source_rule_shape() {
    check_whole_source("(r ?x<-$?y)");
}

/// `check_whole_source` on globals, instance names, `=>`, CRLF and every
/// single-character operator: `?*M::g* [i] =>`, CRLF, `= &|~:`.
#[kani::proof]
#[kani::unwind(24)]
fn lex_whole_source_globals_and_operators() {
    check_whole_source("?*M::g* [i] =>\r\n= &|~:");
}

/// `check_whole_source` on a comment ended by CRLF, a string with escapes,
/// a number-like symbol, a CR line ending, an integer and a multi-byte
/// symbol.
#[kani::proof]
#[kani::unwind(24)]
fn lex_whole_source_comments_strings_numbers() {
    check_whole_source("; c\r\n\"a\\\"\\n\" 1st\r-7 \u{e9}\n");
}

/// `check_whole_source` on nested parentheses followed by a second
/// expression: `lex_first` must count depth through the inner `(a)` and stop
/// after the outer `)` (6 of the 7 tokens). The other whole sources have at
/// most one `)` in their first expression, so they do not distinguish
/// depth counting from stopping at the first `)`.
#[kani::proof]
#[kani::unwind(24)]
fn lex_whole_source_nested_expression() {
    check_whole_source("((a)b)c");
}

/// `check_relex` on the variables of the rule-shaped source: `?x` stops
/// before `<-`, and `$?y`.
#[kani::proof]
#[kani::unwind(12)]
fn lex_tokens_relex_variables() {
    let bounds = [(0, 2), (2, 4), (4, 7)];
    check_source_relexes("?x<-$?y", &bounds);
}

/// `check_relex` on a module-qualified global, an instance name and `=>`.
#[kani::proof]
#[kani::unwind(16)]
fn lex_tokens_relex_globals_and_instances() {
    let bounds = [(0, 7), (8, 11), (12, 14)];
    check_source_relexes("?*M::g* [i] =>", &bounds);
}

/// `check_relex` on parentheses and every single-character operator (`=`
/// before a non-symbol character is `Equals`).
#[kani::proof]
#[kani::unwind(12)]
fn lex_tokens_relex_operators() {
    let bounds = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6), (6, 7)];
    check_source_relexes("(=&|~:)", &bounds);
}

/// `check_relex` on a string with escapes, a number-like symbol and an
/// integer.
#[kani::proof]
#[kani::unwind(16)]
fn lex_tokens_relex_strings_and_numbers() {
    let bounds = [(0, 7), (8, 11), (12, 14)];
    check_source_relexes("\"a\\\"\\n\" 1st -7", &bounds);
}

/// On a source with an unterminated string, `lex` reports one
/// `UnterminatedString` error spanning from the quote to the end of input,
/// with the independently counted positions; `lex_first` reports it only
/// when the string is within the first expression.
#[kani::proof]
#[kani::unwind(16)]
fn lex_reports_unterminated_strings_in_bounds() {
    let source = "(a)\r\n \"op\\\"en";
    let bytes = source.as_bytes();
    let quote = 6;
    let expected = Span::new(
        spec_position(bytes, quote),
        spec_position(bytes, bytes.len()),
        FileId(0),
    );
    let errors = lex(source, FileId(0)).expect_err("unterminated string");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].kind, ParseErrorKind::UnterminatedString);
    assert_eq!(errors[0].span, expected);
    // `lex_first` stops after `(a)` and never reaches the string.
    let first = lex_first(source, FileId(0)).expect("first expression");
    assert_eq!(first.len(), 3);
    let errors = lex_first(" \"x", FileId(0)).expect_err("unterminated string");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].span.start.offset, 1);
    assert_eq!(errors[0].span.end.offset, 3);
}

/// Number of line endings (CR, LF, CRLF) in a source, and of characters
/// before its first CR or LF (the columns its first line advances).
fn line_endings_and_first_line_chars(bytes: &[u8]) -> (u32, u32) {
    let (line, _) = spec_line_column(bytes, bytes.len());
    let mut chars = 0;
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b'\r' && bytes[i] != b'\n' {
        if (bytes[i] & 0xc0) != 0x80 {
            chars += 1;
        }
        i += 1;
    }
    (line - 1, chars)
}

/// `a + b`, capped at `u32::MAX` (computed in `u64`, without the standard
/// library's saturating arithmetic).
fn spec_capped_u32_sum(a: u32, b: u32) -> u32 {
    let sum = u64::from(a) + u64::from(b);
    if sum > u64::from(u32::MAX) {
        u32::MAX
    } else {
        // In range: checked just above.
        #[allow(clippy::cast_possible_truncation)]
        let sum = sum as u32;
        sum
    }
}

/// `lex_at(source, file, line, column)` returns exactly `lex(source, file)`
/// with every position moved to start at `line.max(1)`/`column.max(1)`:
/// offsets unchanged, lines shifted by `line - 1`, and columns on the first
/// line shifted by `column - 1` (the `parse_sexprs_at` contract), each
/// shifted value capped at `u32::MAX` (the documented saturation of
/// `Position::advance` and `parse_sexprs_at`), for every `u32` line and
/// column; error spans move the same way. The cap is exact because
/// saturation is sticky: a line `L + k` after `k` line endings is
/// `min(L + k, u32::MAX)`, and a first-line column `C + c` after `c`
/// characters is `min(C + c, u32::MAX)`. The sources have at most 3 line
/// endings and 2 characters on the first line, so the covers show both the
/// exact and the saturated cases.
#[kani::proof]
#[kani::unwind(24)]
fn lex_at_shifts_positions_by_the_start() {
    let source = "(a\r\n ?x\n\"s\r\nt\" \u{e9})";
    let bytes = source.as_bytes();
    let open = "\n\"x";
    let (endings, first_chars) = line_endings_and_first_line_chars(bytes);
    let (open_endings, open_first_chars) = line_endings_and_first_line_chars(open.as_bytes());
    let endings = endings.max(open_endings);
    let first_chars = first_chars.max(open_first_chars);
    let line: u32 = kani::any();
    let column: u32 = kani::any();
    let (first_line, first_column) = (line.max(1), column.max(1));
    let shift = |p: Position| Position {
        offset: p.offset,
        line: spec_capped_u32_sum(p.line - 1, first_line),
        column: if p.line == 1 {
            spec_capped_u32_sum(p.column - 1, first_column)
        } else {
            p.column
        },
    };

    let base = lex(source, FileId(0)).expect("the source lexes");
    let moved = lex_at(source, FileId(0), line, column).expect("the source lexes");
    assert_eq!(base.len(), moved.len());
    for (a, b) in base.iter().zip(moved.iter()) {
        assert_eq!(a.token, b.token);
        assert_eq!(shift(a.span.start), b.span.start);
        assert_eq!(shift(a.span.end), b.span.end);
    }

    let base = lex(open, FileId(0)).expect_err("unterminated");
    let moved = lex_at(open, FileId(0), line, column).expect_err("unterminated");
    assert_eq!(base.len(), moved.len());
    assert_eq!(base[0].kind, moved[0].kind);
    assert_eq!(shift(base[0].span.start), moved[0].span.start);
    assert_eq!(shift(base[0].span.end), moved[0].span.end);

    kani::cover!(line == 0 && column == 0);
    kani::cover!(first_line == u32::MAX - endings);
    kani::cover!(first_column == u32::MAX - first_chars);
    kani::cover!(first_line > u32::MAX - endings && first_line < u32::MAX);
    kani::cover!(first_column > u32::MAX - first_chars && first_column < u32::MAX);
    kani::cover!(line == u32::MAX && column == u32::MAX);
}

/// `lex_at` accepts every `u32` line and column without panicking (it
/// starts at a caller-supplied line and column, and `Position::advance`
/// saturates: see `advance_never_overflows` in span/kani_proofs.rs).
/// Before the saturation, `parse_sexprs_at("a", FileId(0), 1, u32::MAX)`
/// panicked with "attempt to add with overflow" in debug builds and
/// reported column 0 in release builds, and `Engine::eval_str_at` and
/// `Engine::load_str_at` reached it the same way. The exact positions are
/// pinned by `lex_at_shifts_positions_by_the_start`.
#[kani::proof]
#[kani::unwind(6)]
fn lex_at_never_panics() {
    let line: u32 = kani::any();
    let column: u32 = kani::any();
    let _ = lex_at("a\nb", FileId(0), line, column);
}
