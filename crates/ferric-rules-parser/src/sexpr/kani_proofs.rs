//! Kani proof harnesses for `sexpr` (see docs/verification.md).
//!
//! What is proved, on the production code (bounds in brackets):
//!
//! - `parse_atom_classifies_every_token_per_docs`: `Parser::parse_atom`, the
//!   parser's only constructor of atoms, maps every token to the atom the
//!   `Token`, `Atom` and `Connective` docs name (`&` And, `|` Or, `~` Not,
//!   `:` Colon, `=` Equals, `<-` Assign; literals and variables keep their
//!   payload) with the token's span, and advances by one token; on `(`,
//!   `)` and at the end of input it returns `None` and does not move; it
//!   never adds a diagnostic [every token variant with every `i64`, every
//!   `f64` (compared bit for bit, NaNs included) and every one-`char`
//!   string, at every position of a 3-token stream and at its end].
//! - `skip_current_list_consumes_exactly_one_list`:
//!   `Parser::skip_current_list`, the recovery `parse_all` uses for a list
//!   deeper than `MAX_SEXPR_NESTING_DEPTH`, consumes exactly the list the
//!   current `(` opens, through its matching `)` or to the end of input
//!   when it is unclosed, adds no diagnostic, and its depth counter never
//!   underflows [every stream of one token, `(`, and 10 tokens over `(`,
//!   `)`, atom; started at that `(`, its precondition].
//! - `lex_errors_pass_through_unchanged`: `parse_tokens` given the lexer's
//!   errors returns no expressions and exactly those errors, in order, with
//!   message, span and kind unchanged (the "lex errors short-circuit"
//!   contract of the crate docs, the path `parse_sexprs`,
//!   `parse_sexprs_at` and `parse_first_sexpr` take on a lexical error),
//!   and `into_result` returns them [two arbitrary errors].
//! - `into_result_is_ok_exactly_without_errors` [three concrete
//!   combinations; the fourth drops a non-empty forest, see Drop below].
//! - `connective_display_round_trips_through_lexer_and_parse_atom`: the
//!   `Display` text of each connective is the documented symbol, and it
//!   lexes to one token that `parse_atom` turns back into the same
//!   connective spanning the whole text [all six].
//! - `parse_tokens_on_empty_stream`: `parse_tokens` (hence `parse_all`) on
//!   the empty token stream returns no expressions and no errors, drops no
//!   expression and formats no message. This is the only token stream on
//!   which `parse_all` is checked (see below).
//!
//! # Running
//!
//! `parse_tokens_on_empty_stream` carries `#[kani::stub]` attributes, so it
//! is run with `-Z stubbing`:
//!
//! ```text
//! cargo kani -Z stubbing -p ferric-rules-parser --harness sexpr::kani_proofs::<name> --exact
//! ```
//!
//! Its two stubs, `stub_sexpr_drop_unreachable` (for `<SExpr as
//! Drop>::drop`) and `stub_format_unreachable` (for `std::fmt::format`),
//! fail if reached. They are not trusted: on a path where production would
//! drop an expression or format a message the harness fails, and on every
//! other path they are never executed; they only stop CBMC from expanding
//! those calls on infeasible paths.
//!
//! Not proved: Kani 0.68 runs out of memory (7 GB) or time on the rest of
//! the module, for the reasons measured here.
//!
//! - `Parser::parse_all` (the iterative list-frame builder) on any
//!   non-empty token stream, hence `parse_sexprs`, `parse_sexprs_at`,
//!   `parse_first_sexpr` on any input that lexes to a token, and
//!   `parse_tokens` on any non-empty stream. So the tree/bracket
//!   correspondence, list spans, the diagnostics for unbalanced input and
//!   the depth limit (64 accepted, 65 rejected with the documented message)
//!   are not proved. CBMC does not resolve token variants read back from
//!   the heap-allocated token vector (checked: a branch on the kind of a
//!   concretely built `(` token is symbolically executed on both sides), so
//!   after the first loop iteration `frames.len()` is symbolic and the
//!   `format!` of `nesting_depth_message` (sexpr.rs:307) is symbolically
//!   executed in every later iteration; executing `format!` explores every
//!   formatting function reachable through the formatter's function
//!   pointers, including the recursive `PadAdapter` of the `Debug` builders
//!   (reachable through `debug_assert_eq!` in `Span::merge`). Measured:
//!   `parse_tokens` on the concrete stream `( )` at unwind 4, out of memory
//!   after 414 s; on two atoms, the same exploration (stopped); on every
//!   stream of at most 2 tokens at unwind 3, out of memory after 547 s; on
//!   every stream of at most 7 tokens at unwind 9, still in symbolic
//!   execution at 4.2 GB after 5 minutes (stopped); `parse_sexprs` on the
//!   one-token sources `&` and ` (` and `parse_first_sexpr` on `a "open`,
//!   more than 10 minutes in the formatting machinery (stopped). Harnesses
//!   comparing `parse_tokens` with an independent recursive-descent
//!   reference parser (all streams of up to 7 tokens, depth 64 accepted,
//!   depth 65 rejected, a symbolic middle at the depth boundary) and the
//!   text-level entry points with an independent lexer were written but are
//!   not kept, since they cannot complete.
//!
//!   `format!` is not the only obstacle. With `std::fmt::format` stubbed
//!   (to fixed text, or to fail if reached) the drop glue of `SExpr`, whose
//!   variants and vector lengths CBMC cannot resolve either, recurses to
//!   the unwind bound on infeasible paths (the drop of `frames` at the end
//!   of `parse_all` and of the `None` returned by `frames.pop()`): `( )` at
//!   unwind 4 was still in symbolic execution after 400 s (stopped). With
//!   both stubs that fail if reached, `( )` at unwind 4 finishes symbolic
//!   execution (75 s, 871,724 steps) and then runs out of memory in
//!   CBMC's propositional reduction. With the same two stubs, these also
//!   ran out of memory there: every one-token stream (every token variant
//!   and payload) at unwind 3 (601,529 steps); every stream of at most one
//!   token over `(`, `)`, atom compared with an independent
//!   bracket-matching reference at unwind 3 (886,353 steps) and at unwind 2
//!   (413,828 steps); the concrete stream `)` at unwind 2 checked for its
//!   error's kind alone, and for kind and span (about 50 s; CaDiCaL and
//!   MiniSat alike). The concrete streams `(` and one atom at unwind 2,
//!   checked for their exact result, failed to verify as well (not
//!   investigated further).
//! - `SExpr::nesting_depth_violation` (used by Stage 2): a violating tree
//!   has more than 64 nodes, and the traversal reads nodes CBMC does not
//!   resolve: 61 concrete levels around a symbolic 5-token forest ran out of
//!   memory after 546 s, and even shallow symbolic 6-token forests stayed in
//!   symbolic execution for more than 10 minutes (stopped).
//! - Drop: dropping an `SExpr` whose variant CBMC cannot resolve explores
//!   the drop glue's recursion (`SExpr`, `Vec<SExpr>`, `SExpr`, ...) up to
//!   the unwind bound; with the `Option<SExpr>` of `parse_atom` dropped, the
//!   classification harness ran out of memory after 454 s. Harnesses
//!   therefore `mem::forget` parsed values (Kani does not check for leaks),
//!   and the iterative `Drop for SExpr` is not checked.
//! - `nesting_depth_message` itself (`format!`), and the `MAX_SYNTAX_ERRORS`
//!   limit (unit tests in sexpr.rs lower it to reach it).
//!
//! Observed by running the production code directly (not proved): a list
//! left unclosed at the end of input spans from its `(` to the end of its
//! last item, so it encloses its items (`parse_sexprs("(a b", FileId(0))`
//! gives a list spanning bytes 0..4, and `((a) (b` an outer list spanning
//! 0..7 around the inner one), while its `UnclosedParen` error keeps the
//! span of the `(` (unit test `unclosed_list_span_encloses_its_items` and
//! proptest `lists_enclose_their_items`; before that fix such a list kept
//! the span of its `(` only, 0..1);
//! `parse_sexprs_at` accepts every `u32` start line and column, saturating
//! at `u32::MAX` (unit tests `excerpt_columns_saturate_at_u32_max` and
//! `excerpt_lines_saturate_at_u32_max`; `lex_at_never_panics` in
//! lexer/kani_proofs.rs proves the lexer part). The depth limit behaves as
//! documented on `(((...x...)))`: depth 64 parses with no error, depth 65
//! gives one `NestingDepthExceeded` error at the 65th `(` with the message
//! "S-expression nesting depth 65 exceeds maximum of 64".

use super::*;
use crate::lexer::lex;
use crate::span::Position;

// ---------------------------------------------------------------------------
// Token streams.

/// Token kinds of the symbolic streams.
const OPEN: u8 = 0;
const CLOSE: u8 = 1;
const ATOM: u8 = 2;

/// Position of byte `offset` on line 1.
#[allow(clippy::cast_possible_truncation)]
fn pos(offset: usize) -> Position {
    Position {
        offset,
        line: 1,
        column: offset as u32 + 1,
    }
}

/// The span of token `i` in a lexer-shaped stream: token `i` is source byte
/// `i` (tokens are in source order and do not overlap, as the lexer
/// produces them).
fn token_span(i: usize) -> Span {
    Span::new(pos(i), pos(i + 1), FileId(0))
}

/// The token stream for `kinds`: `(`, `)`, or the atom `Integer(i)` for the
/// token at index `i` (so every atom is identifiable by value and span).
#[allow(clippy::cast_possible_wrap)]
fn stream_tokens(kinds: &[u8]) -> Vec<SpannedToken> {
    let mut tokens = Vec::with_capacity(kinds.len());
    let mut i = 0;
    while i < kinds.len() {
        let token = match kinds[i] {
            OPEN => Token::LeftParen,
            CLOSE => Token::RightParen,
            _ => Token::Integer(i as i64),
        };
        tokens.push(SpannedToken {
            token,
            span: token_span(i),
        });
        i += 1;
    }
    tokens
}

/// Appends `n` symbolic token kinds to `kinds`.
fn push_symbolic_kinds(kinds: &mut Vec<u8>, n: usize) {
    let mut i = 0;
    while i < n {
        kinds.push(kani::any_where(|&k: &u8| k <= ATOM));
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// `Parser::parse_atom`: atom classification.

/// The atom the documentation of `Token`, `Atom` and `Connective` assigns
/// to a token (`&` and, `|` or, `~` not, `:` colon, `=` equals, `<-`
/// assign; literals and variables keep their payload); `None` for the
/// parentheses, which are not atoms.
fn spec_atom(token: &Token) -> Option<Atom> {
    Some(match token {
        Token::LeftParen | Token::RightParen => return None,
        Token::Integer(n) => Atom::Integer(*n),
        Token::Float(f) => Atom::Float(*f),
        Token::String(s) => Atom::String(s.clone()),
        Token::Symbol(s) => Atom::Symbol(s.clone()),
        Token::SingleVar(s) => Atom::SingleVar(s.clone()),
        Token::MultiVar(s) => Atom::MultiVar(s.clone()),
        Token::GlobalVar(s) => Atom::GlobalVar(s.clone()),
        Token::InstanceName(s) => Atom::InstanceName(s.clone()),
        Token::Ampersand => Atom::Connective(Connective::And),
        Token::Pipe => Atom::Connective(Connective::Or),
        Token::Tilde => Atom::Connective(Connective::Not),
        Token::Colon => Atom::Connective(Connective::Colon),
        Token::Equals => Atom::Connective(Connective::Equals),
        Token::LeftArrow => Atom::Connective(Connective::Assign),
    })
}

/// Atom equality with floats compared bit for bit (so NaN payloads count).
fn same_atom(a: &Atom, b: &Atom) -> bool {
    match (a, b) {
        (Atom::Float(x), Atom::Float(y)) => x.to_bits() == y.to_bits(),
        _ => a == b,
    }
}

/// Any token: every variant, with any `i64`, any `f64`, and strings holding
/// any one `char`.
fn any_token() -> Token {
    let text = String::from(kani::any::<char>());
    match kani::any_where(|&k: &u8| k < 16) {
        0 => Token::LeftParen,
        1 => Token::RightParen,
        2 => Token::Integer(kani::any()),
        3 => Token::Float(kani::any()),
        4 => Token::String(text),
        5 => Token::Symbol(text),
        6 => Token::SingleVar(text),
        7 => Token::MultiVar(text),
        8 => Token::GlobalVar(text),
        9 => Token::InstanceName(text),
        10 => Token::Ampersand,
        11 => Token::Pipe,
        12 => Token::Tilde,
        13 => Token::Colon,
        14 => Token::Equals,
        _ => Token::LeftArrow,
    }
}

/// `Parser::parse_atom` (the parser's only constructor of atoms) turns the
/// current token into exactly the atom its documentation names, with the
/// token's span, and advances past it; on `(`, `)` or at the end of input it
/// returns `None` and leaves the position unchanged. Checked for every token
/// variant and payload (see `any_token`) at every position of a 3-token
/// stream, and at the end of the stream; diagnostics are never added.
#[kani::proof]
#[kani::unwind(5)]
fn parse_atom_classifies_every_token_per_docs() {
    let token = any_token();
    let at: usize = kani::any_where(|&p: &usize| p <= 3);
    // At the end of input there is no current token, hence no atom.
    let expected = if at < 3 { spec_atom(&token) } else { None };
    let mut tokens = stream_tokens(&[ATOM; 3]);
    if at < 3 {
        tokens[at].token = token;
    }

    let mut parser = Parser::new(tokens);
    parser.position = at;
    let parsed = parser.parse_atom();
    assert!(parser.errors.is_empty());
    match (&parsed, &expected) {
        (Some(SExpr::Atom(atom, span)), Some(want)) => {
            assert!(at < 3);
            assert!(same_atom(atom, want));
            assert!(*span == token_span(at));
            assert!(parser.position == at + 1);
        }
        (None, None) => {
            assert!(parser.position == at);
        }
        _ => panic!("parse_atom must return exactly the documented atom"),
    }

    kani::cover!(at == 2 && matches!(expected, Some(Atom::Float(f)) if f.is_nan()));
    kani::cover!(at == 0 && matches!(&expected, Some(Atom::Symbol(s)) if s.len() == 4));
    kani::cover!(at == 1 && matches!(expected, Some(Atom::Connective(Connective::Assign))));
    kani::cover!(at == 1 && expected.is_none());
    kani::cover!(at == 3);
    // Not dropped: see "Drop" in the module doc.
    std::mem::forget(parsed);
}

// ---------------------------------------------------------------------------
// `Parser::skip_current_list`: recovery after a depth error.

/// Reference: the index after the `)` matching the `(` at `i`, or the end
/// of input when it has none (written from the bracket structure).
fn reference_skip_list(kinds: &[u8], i: usize) -> usize {
    let mut open = 0_usize;
    let mut j = i;
    while j < kinds.len() {
        if kinds[j] == OPEN {
            open += 1;
        } else if kinds[j] == CLOSE {
            open -= 1;
            if open == 0 {
                return j + 1;
            }
        }
        j += 1;
    }
    j
}

/// `Parser::skip_current_list`, which `parse_all` uses to discard a list
/// that would exceed `MAX_SEXPR_NESTING_DEPTH`, consumes exactly that list:
/// from the current `(` through its matching `)` (nested lists and atoms
/// included), or through the end of input when the list is unclosed. It
/// adds no diagnostics and its depth counter never underflows. Checked on
/// every stream `t (` followed by `AFTER` tokens (each of `t` and the
/// `AFTER` tokens any of `(`, `)`, atom), starting at that `(` (the
/// documented precondition, `debug_assert!`ed at sexpr.rs:401 and
/// guaranteed by the only caller, sexpr.rs:303-311). This covers every
/// list of up to `AFTER + 1` tokens that is closed within the stream and
/// every list left unclosed at its end. The stream length is concrete: with
/// a symbolic length and start (up to 9 tokens) the SAT solver ran out of
/// memory (7 GB) after about 60 s.
fn check_skip<const AFTER: usize>() -> (usize, usize) {
    let mut kinds = Vec::with_capacity(AFTER + 2);
    push_symbolic_kinds(&mut kinds, 1);
    kinds.push(OPEN);
    push_symbolic_kinds(&mut kinds, AFTER);

    let mut parser = Parser::new(stream_tokens(&kinds));
    parser.position = 1;
    parser.skip_current_list();
    let expected = reference_skip_list(&kinds, 1);
    assert!(parser.position == expected);
    assert!(parser.errors.is_empty());
    // Not dropped: see "Drop" in the module doc.
    std::mem::forget(parser);
    (expected, kinds.len())
}

/// `check_skip` with 10 tokens after the `(`.
#[kani::proof]
#[kani::unwind(14)]
fn skip_current_list_consumes_exactly_one_list() {
    let (end, len) = check_skip::<10>();
    kani::cover!(end == 3);
    kani::cover!(end == 5);
    kani::cover!(end == 11);
    kani::cover!(end == len);
}

// ---------------------------------------------------------------------------
// `parse_tokens` on lexical errors, `ParseResult::into_result`.

/// A lexical error with a symbolic one-character message, span and kind.
fn any_lex_error() -> LexError {
    let kind = if kani::any() {
        ParseErrorKind::UnexpectedCharacter
    } else {
        ParseErrorKind::UnterminatedString
    };
    let start: usize = kani::any_where(|&o: &usize| o < 1000);
    let len: usize = kani::any_where(|&l: &usize| l < 10);
    let span = Span::new(pos(start), pos(start + len), FileId(kani::any()));
    LexError::new(String::from(kani::any::<char>()), span, kind)
}

/// Lex errors short-circuit (crate docs, "Parser API"): `parse_tokens`
/// given the lexer's errors returns no expressions and exactly those errors,
/// in order, with message, span and kind unchanged. Checked for two
/// arbitrary errors (any kind the lexer reports, any span and file, any
/// one-character message).
#[kani::proof]
#[kani::unwind(6)]
fn lex_errors_pass_through_unchanged() {
    let first = any_lex_error();
    let second = any_lex_error();
    let result = parse_tokens(Err(vec![first.clone(), second.clone()]));
    assert!(result.exprs.is_empty());
    assert!(result.errors.len() == 2);
    for (got, want) in result.errors.iter().zip([&first, &second]) {
        assert!(got.message == want.message);
        assert!(got.span == want.span);
        assert!(got.kind == want.kind);
    }
    let errors = result.into_result().err().expect("errors were reported");
    assert!(errors.len() == 2);
    kani::cover!(first.kind != second.kind && first.span.file_id != second.span.file_id);
}

/// `ParseResult::into_result` is `Ok(exprs)` exactly when there are no
/// errors, and `Err(errors)` otherwise: checked with no expression and no
/// error, one expression and no error, and no expression and one error
/// (concrete). The fourth combination makes `into_result` drop a non-empty
/// forest, which Kani cannot execute here (see "Drop" in the module doc).
#[kani::proof]
#[kani::unwind(4)]
fn into_result_is_ok_exactly_without_errors() {
    let mut combination = 0;
    while combination < 3 {
        let with_expr = combination == 1;
        let with_error = combination == 2;
        let mut result = ParseResult::default();
        if with_expr {
            let atom = Atom::Symbol(String::from("x"));
            result.exprs.push(SExpr::Atom(atom, token_span(0)));
        }
        if with_error {
            let kind = ParseErrorKind::UnclosedParen;
            result
                .errors
                .push(ParseError::new("e", token_span(1), kind));
        }
        match result.into_result() {
            Ok(exprs) => {
                assert!(!with_error);
                assert!(exprs.len() == usize::from(with_expr));
                std::mem::forget(exprs);
            }
            Err(errors) => {
                assert!(with_error);
                assert!(errors.len() == 1 && errors[0].span == token_span(1));
            }
        }
        combination += 1;
    }
}

// ---------------------------------------------------------------------------
// `Connective`'s `Display`.

/// `Connective`'s `Display` writes exactly the symbol its documentation
/// gives (`&`, `|`, `~`, `:`, `=`, `<-`), and that text lexes to one token
/// that `Parser::parse_atom` turns back into the same connective spanning
/// the whole text, for each of the six connectives. (The whole-pipeline
/// `parse_sexprs` round trip is out of reach, see the module doc.)
#[kani::proof]
#[kani::unwind(8)]
fn connective_display_round_trips_through_lexer_and_parse_atom() {
    let all = [
        (Connective::And, "&"),
        (Connective::Or, "|"),
        (Connective::Not, "~"),
        (Connective::Colon, ":"),
        (Connective::Equals, "="),
        (Connective::Assign, "<-"),
    ];
    for (connective, documented) in all {
        assert!(connective.to_string() == documented);
        let tokens = lex(documented, FileId(0)).expect("a connective lexes");
        assert!(tokens.len() == 1);
        let mut parser = Parser::new(tokens);
        let parsed = parser.parse_atom();
        let Some(SExpr::Atom(Atom::Connective(got), span)) = &parsed else {
            panic!("a connective's text must parse as a connective atom");
        };
        assert!(*got == connective);
        assert!(span.start.offset == 0 && span.end.offset == documented.len());
        std::mem::forget(parsed);
        std::mem::forget(parser);
    }
}

// ---------------------------------------------------------------------------
// `parse_tokens` / `Parser::parse_all` on short token streams.

/// Stub for `<SExpr as Drop>::drop` that fails if it is ever reached.
/// `parse_all` moves every expression it builds into its result and drops
/// none, so on every feasible path this stub is unreachable; the harnesses
/// that carry it therefore also prove that no expression is dropped. (It
/// cuts the drop-glue recursion CBMC otherwise explores on infeasible
/// paths, see the module doc; it is not trusted.)
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_sexpr_drop_unreachable(_this: &mut SExpr) {
    unreachable!("parse_all never drops an SExpr");
}

/// Stub for `std::fmt::format` that fails if it is ever reached. On the
/// stream checked here (the empty one) no list is deeper than
/// `MAX_SEXPR_NESTING_DEPTH` and no error is reported, so the parser's only
/// `format!`s, in `nesting_depth_message` (sexpr.rs:307) and
/// `error_limit_message`, are never called on a feasible path, and this stub
/// is not trusted.
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_format_unreachable(_args: std::fmt::Arguments<'_>) -> String {
    unreachable!("no message is formatted below the depth limit")
}

/// `parse_tokens` on the empty stream returns no expressions and no errors.
#[kani::proof]
#[kani::unwind(2)]
#[kani::stub(<SExpr as std::ops::Drop>::drop, stub_sexpr_drop_unreachable)]
#[kani::stub(std::fmt::format, stub_format_unreachable)]
fn parse_tokens_on_empty_stream() {
    let result = parse_tokens(Ok(Vec::new()));
    assert!(result.exprs.is_empty() && result.errors.is_empty());
    std::mem::forget(result);
}
