//! S-expression tree types and parser.

use crate::error::{error_limit_message, LexError, ParseError, ParseErrorKind, MAX_SYNTAX_ERRORS};
use crate::lexer::{lex_at, lex_first, Lexed, SpannedToken, Token};
use crate::span::{FileId, Span};

/// Maximum supported nesting depth for S-expression lists.
///
/// A top-level list has depth 1. Atoms outside lists have depth 0. Parsing is
/// iterative at every depth, but this limit also keeps downstream Stage 2
/// interpretation, typed AST construction, and destruction within a safe stack
/// budget. The parser runs in O(source bytes + tokens) time and memory, while
/// its open-list stack is bounded by this value.
pub const MAX_SEXPR_NESTING_DEPTH: usize = 64;

/// An S-expression: either an atom or a list.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SExpr {
    /// Atomic value (number, string, symbol, variable, connective).
    Atom(Atom, Span),
    /// List of S-expressions.
    List(Vec<SExpr>, Span),
}

impl SExpr {
    /// Returns the span of this S-expression.
    #[must_use]
    pub fn span(&self) -> Span {
        match self {
            Self::Atom(_, span) | Self::List(_, span) => *span,
        }
    }

    /// Returns the list contents if this is a `List`, otherwise `None`.
    #[must_use]
    pub fn as_list(&self) -> Option<&[SExpr]> {
        match self {
            Self::List(items, _) => Some(items),
            Self::Atom(_, _) => None,
        }
    }

    /// Returns the atom if this is an `Atom`, otherwise `None`.
    #[must_use]
    pub fn as_atom(&self) -> Option<&Atom> {
        match self {
            Self::Atom(atom, _) => Some(atom),
            Self::List(_, _) => None,
        }
    }

    /// Returns the symbol string if this is `Atom(Symbol(_))`, otherwise `None`.
    #[must_use]
    pub fn as_symbol(&self) -> Option<&str> {
        match self {
            Self::Atom(Atom::Symbol(s), _) => Some(s),
            _ => None,
        }
    }

    /// Whether this is an argument that supplies the fields of a multifield one by
    /// one: `$?*name*` or an `(expand$ ...)` call.
    #[must_use]
    pub fn is_expansion(&self) -> bool {
        match self {
            Self::Atom(atom, _) => matches!(atom, Atom::MultiGlobalVar(_)),
            Self::List(items, _) => items.first().and_then(Self::as_symbol) == Some("expand$"),
        }
    }

    pub(crate) fn nesting_depth_violation(&self) -> Option<(usize, Span)> {
        let mut pending = vec![(self, 0_usize)];
        while let Some((expr, parent_depth)) = pending.pop() {
            let Self::List(items, span) = expr else {
                continue;
            };
            let depth = parent_depth + 1;
            if depth > MAX_SEXPR_NESTING_DEPTH {
                return Some((depth, *span));
            }
            pending.extend(items.iter().rev().map(|item| (item, depth)));
        }
        None
    }
}

impl Drop for SExpr {
    fn drop(&mut self) {
        let Self::List(items, _) = self else {
            return;
        };

        // Detach descendants before ordinary enum drop glue can recurse through
        // them. Each popped list is emptied before it is dropped, so stack use
        // remains constant even for programmatically constructed hostile trees.
        let mut pending = std::mem::take(items);
        while let Some(mut expr) = pending.pop() {
            if let Self::List(children, _) = &mut expr {
                pending.append(children);
            }
        }
    }
}

/// An atomic value in an S-expression.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Atom {
    /// Integer literal.
    Integer(i64),
    /// Floating-point literal.
    Float(f64),
    /// String literal.
    String(String),
    /// Symbol/identifier.
    Symbol(String),
    /// Single-field variable (`?name`).
    SingleVar(String),
    /// Multi-field variable (`$?name`).
    MultiVar(String),
    /// Global variable (`?*name*`).
    GlobalVar(String),
    /// Global variable whose fields become arguments of a call (`$?*name*`).
    MultiGlobalVar(String),
    /// Connective operator.
    Connective(Connective),
    /// Instance-name literal, stored without brackets.
    InstanceName(String),
}

/// Connective operators in CLIPS. `=`, `:` and `<-` are symbols.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Connective {
    /// `&` (and)
    And,
    /// `|` (or)
    Or,
    /// `~` (not)
    Not,
}

impl std::fmt::Display for Connective {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let symbol = match self {
            Self::And => "&",
            Self::Or => "|",
            Self::Not => "~",
        };
        f.write_str(symbol)
    }
}

/// Result of parsing S-expressions.
///
/// Contains both successfully parsed expressions and any errors encountered.
/// The parser attempts error recovery to parse as much as possible.
#[derive(Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ParseResult {
    /// Successfully parsed S-expressions.
    pub exprs: Vec<SExpr>,
    /// Parse errors encountered.
    pub errors: Vec<ParseError>,
    /// Spans of the integers outside the signed 64-bit range, in source order.
    ///
    /// These saturate, as in CLIPS 6.30, which also prints a `[SCANNER1]`
    /// notice for each one it reads. They are listed whether or not the source
    /// has errors.
    #[cfg_attr(feature = "serde", serde(default))]
    pub integer_overflows: Vec<Span>,
}

impl ParseResult {
    /// Returns `Ok` if there were no errors, `Err` otherwise.
    pub fn into_result(self) -> Result<Vec<SExpr>, Vec<ParseError>> {
        if self.errors.is_empty() {
            Ok(self.exprs)
        } else {
            Err(self.errors)
        }
    }
}

/// Parses CLIPS source code into S-expressions.
///
/// This function performs both lexing and parsing. It attempts to recover
/// from errors to provide multiple diagnostics in a single pass, up to
/// [`MAX_SYNTAX_ERRORS`]. A source with more than
/// [`MAX_SOURCE_TOKENS`](crate::MAX_SOURCE_TOKENS) tokens is rejected without
/// building any expression.
///
/// # Examples
///
/// ```
/// use ferric_rules_parser::{parse_sexprs, FileId};
///
/// let file_id = FileId(0);
/// let result = parse_sexprs("(a (b c) d)", file_id);
/// assert!(result.errors.is_empty());
/// assert_eq!(result.exprs.len(), 1);
/// ```
pub fn parse_sexprs(source: &str, file_id: FileId) -> ParseResult {
    parse_sexprs_at(source, file_id, 1, 1)
}

/// Parse an excerpt whose first character is at `line`/`column` of its file.
///
/// Spans report locations in that file, while their byte offsets remain
/// relative to `source`. This keeps an excerpt's diagnostics located without
/// re-lexing the text that precedes it.
///
/// A `line` or `column` of 0 is treated as 1, and any other `u32` start is
/// accepted: a line or column that would pass `u32::MAX` stays at
/// `u32::MAX` instead of overflowing (see [`crate::Position::advance`]), so
/// every location stays 1-indexed.
///
/// # Examples
///
/// ```
/// use ferric_rules_parser::{parse_sexprs_at, FileId};
///
/// let result = parse_sexprs_at("(a\n b)", FileId(0), 3, 5);
/// let span = result.exprs[0].span();
/// assert_eq!((span.start.line, span.start.column, span.start.offset), (3, 5, 0));
/// assert_eq!((span.end.line, span.end.column), (4, 4));
/// ```
pub fn parse_sexprs_at(source: &str, file_id: FileId, line: u32, column: u32) -> ParseResult {
    parse_lexed(lex_at(source, file_id, line, column))
}

fn parse_lexed(lexed: Lexed) -> ParseResult {
    let mut result = parse_tokens(lexed.tokens);
    result.integer_overflows = lexed.integer_overflows;
    result
}

fn parse_tokens(tokens: Result<Vec<SpannedToken>, Vec<LexError>>) -> ParseResult {
    match tokens {
        Ok(tokens) => Parser::new(tokens).parse_all(),
        // Lex errors are reported as parse errors.
        Err(lex_errors) => ParseResult {
            errors: lex_errors.into_iter().map(ParseError::from).collect(),
            ..ParseResult::default()
        },
    }
}

/// Parse one expression, ignoring subsequent input, as CLIPS `eval` and `build` do.
/// Trailing input is not lexed; errors within the first expression remain errors.
pub fn parse_first_sexpr(source: &str, file_id: FileId) -> ParseResult {
    parse_lexed(lex_first(source, file_id))
}

struct Parser {
    tokens: Vec<SpannedToken>,
    position: usize,
    errors: Vec<ParseError>,
    max_errors: usize,
}

struct ListFrame {
    items: Vec<SExpr>,
    start_span: Span,
}

impl Parser {
    fn new(tokens: Vec<SpannedToken>) -> Self {
        Self {
            tokens,
            position: 0,
            errors: Vec::new(),
            max_errors: MAX_SYNTAX_ERRORS,
        }
    }

    /// Whether the error limit was exceeded, so that nothing more is reported.
    fn stopped(&self) -> bool {
        self.errors.len() > self.max_errors
    }

    /// Record an error. The first one past the limit becomes the final error.
    fn push_error(&mut self, message: impl Into<String>, span: Span, kind: ParseErrorKind) {
        if self.stopped() {
            return;
        }
        self.errors.push(if self.errors.len() == self.max_errors {
            ParseError::new(
                error_limit_message(self.max_errors),
                span,
                ParseErrorKind::ErrorLimitExceeded,
            )
        } else {
            ParseError::new(message, span, kind)
        });
    }

    fn parse_all(mut self) -> ParseResult {
        let mut exprs = Vec::new();
        let mut frames: Vec<ListFrame> = Vec::new();

        while self.position < self.tokens.len() && !self.stopped() {
            let token = self.current().expect("position is in bounds");
            match token.token {
                Token::LeftParen => {
                    if frames.len() == MAX_SEXPR_NESTING_DEPTH {
                        let (depth, span) = (frames.len() + 1, token.span);
                        self.push_error(
                            nesting_depth_message(depth),
                            span,
                            ParseErrorKind::NestingDepthExceeded,
                        );
                        self.skip_current_list();
                    } else {
                        let start_span = token.span;
                        self.position += 1;
                        frames.push(ListFrame {
                            items: Vec::new(),
                            start_span,
                        });
                    }
                }
                Token::RightParen => {
                    let end_span = token.span;
                    self.position += 1;
                    if let Some(frame) = frames.pop() {
                        let expr = build_list_expr(frame.items, frame.start_span, end_span);
                        append_expr(expr, &mut frames, &mut exprs);
                    } else {
                        self.push_error(
                            "unexpected closing parenthesis",
                            end_span,
                            ParseErrorKind::UnexpectedCloseParen,
                        );
                    }
                }
                _ => {
                    let expr = self
                        .parse_atom()
                        .expect("non-parenthesis token must parse as an atom");
                    append_expr(expr, &mut frames, &mut exprs);
                }
            }
        }

        // Close the lists still open at the end of input, innermost first: the
        // error points at the `(`, and the list's span runs from the `(` to
        // the end of its last item (an enclosed unclosed list included).
        while let Some(frame) = frames.pop() {
            self.push_error(
                "unclosed parenthesis",
                frame.start_span,
                ParseErrorKind::UnclosedParen,
            );
            let span = frame
                .items
                .last()
                .map_or(frame.start_span, |last| frame.start_span.merge(last.span()));
            let expr = SExpr::List(frame.items, span);
            append_expr(expr, &mut frames, &mut exprs);
        }

        ParseResult {
            exprs,
            errors: self.errors,
            ..ParseResult::default()
        }
    }

    fn current(&self) -> Option<&SpannedToken> {
        self.tokens.get(self.position)
    }

    fn parse_atom(&mut self) -> Option<SExpr> {
        let (atom, span) = {
            let token = self.current()?;
            let span = token.span;
            let atom = match &token.token {
                Token::LeftParen | Token::RightParen => return None,
                Token::Integer(n) => Atom::Integer(*n),
                Token::Float(f) => Atom::Float(*f),
                Token::String(s) => Atom::String(s.clone()),
                Token::Symbol(s) => Atom::Symbol(s.clone()),
                Token::InstanceName(name) => Atom::InstanceName(name.clone()),
                Token::SingleVar(v) => Atom::SingleVar(v.clone()),
                Token::MultiVar(v) => Atom::MultiVar(v.clone()),
                Token::GlobalVar(v) => Atom::GlobalVar(v.clone()),
                Token::MultiGlobalVar(v) => Atom::MultiGlobalVar(v.clone()),
                Token::Ampersand => Atom::Connective(Connective::And),
                Token::Pipe => Atom::Connective(Connective::Or),
                Token::Tilde => Atom::Connective(Connective::Not),
            };
            (atom, span)
        };

        self.position += 1;
        Some(SExpr::Atom(atom, span))
    }

    fn skip_current_list(&mut self) {
        debug_assert!(matches!(
            self.current().map(|token| &token.token),
            Some(Token::LeftParen)
        ));
        let mut depth = 0_usize;
        while let Some(token) = self.current() {
            match token.token {
                Token::LeftParen => depth += 1,
                Token::RightParen => {
                    depth -= 1;
                    self.position += 1;
                    if depth == 0 {
                        return;
                    }
                    continue;
                }
                _ => {}
            }
            self.position += 1;
        }
    }
}

fn append_expr(expr: SExpr, frames: &mut [ListFrame], roots: &mut Vec<SExpr>) {
    if let Some(parent) = frames.last_mut() {
        parent.items.push(expr);
    } else {
        roots.push(expr);
    }
}

fn build_list_expr(items: Vec<SExpr>, start_span: Span, end_span: Span) -> SExpr {
    SExpr::List(items, start_span.merge(end_span))
}

pub(crate) fn nesting_depth_message(depth: usize) -> String {
    format!("S-expression nesting depth {depth} exceeds maximum of {MAX_SEXPR_NESTING_DEPTH}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXTREME_NESTING_DEPTH: usize = 50_000;
    const SMALL_TEST_STACK_BYTES: usize = 64 * 1024;

    fn file() -> FileId {
        FileId(0)
    }

    fn nested_list_source(depth: usize) -> String {
        let mut source = String::with_capacity(depth.saturating_mul(2).saturating_add(1));
        source.extend(std::iter::repeat('(').take(depth));
        source.push('x');
        source.extend(std::iter::repeat(')').take(depth));
        source
    }

    #[test]
    fn parse_empty_source() {
        let result = parse_sexprs("", file());
        assert!(result.errors.is_empty());
        assert!(result.exprs.is_empty());
    }

    #[test]
    fn parse_integer_atom() {
        let result = parse_sexprs("42", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);
        assert!(matches!(result.exprs[0], SExpr::Atom(Atom::Integer(42), _)));
    }

    #[test]
    fn parse_float_atom() {
        let result = parse_sexprs("2.71", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);
        if let SExpr::Atom(Atom::Float(val), _) = result.exprs[0] {
            assert!((val - 2.71).abs() < 0.001);
        } else {
            panic!("expected float atom");
        }
    }

    #[test]
    fn parse_string_atom() {
        let result = parse_sexprs(r#""hello""#, file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);
        assert!(matches!(
            &result.exprs[0],
            SExpr::Atom(Atom::String(s), _) if s == "hello"
        ));
    }

    #[test]
    fn parse_symbol_atom() {
        let result = parse_sexprs("foo", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);
        assert!(matches!(
            &result.exprs[0],
            SExpr::Atom(Atom::Symbol(s), _) if s == "foo"
        ));
    }

    #[test]
    fn parse_variable_atoms() {
        let result = parse_sexprs("?x $?rest ?*global* $?*global*", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 4);
        assert!(matches!(
            &result.exprs[0],
            SExpr::Atom(Atom::SingleVar(v), _) if v == "x"
        ));
        assert!(matches!(
            &result.exprs[1],
            SExpr::Atom(Atom::MultiVar(v), _) if v == "rest"
        ));
        assert!(matches!(
            &result.exprs[2],
            SExpr::Atom(Atom::GlobalVar(v), _) if v == "global"
        ));
        assert!(matches!(
            &result.exprs[3],
            SExpr::Atom(Atom::MultiGlobalVar(v), _) if v == "global"
        ));
    }

    #[test]
    fn an_expansion_is_a_call_or_a_global() {
        for (source, expected) in [
            ("$?*g*", true),
            ("(expand$ ?x)", true),
            ("(expand$)", true),
            ("?*g*", false),
            ("$?g", false),
            ("expand$", false),
            ("(create$ $?*g*)", false),
            ("()", false),
        ] {
            let parsed = parse_sexprs(source, file());
            assert_eq!(parsed.exprs[0].is_expansion(), expected, "{source}");
        }
    }

    #[test]
    fn parse_connectives() {
        let result = parse_sexprs("& | ~", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 3);
        assert!(matches!(
            result.exprs[0],
            SExpr::Atom(Atom::Connective(Connective::And), _)
        ));
        assert!(matches!(
            result.exprs[1],
            SExpr::Atom(Atom::Connective(Connective::Or), _)
        ));
        assert!(matches!(
            result.exprs[2],
            SExpr::Atom(Atom::Connective(Connective::Not), _)
        ));
    }

    #[test]
    fn parse_empty_list() {
        let result = parse_sexprs("()", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);
        if let SExpr::List(items, _) = &result.exprs[0] {
            assert!(items.is_empty());
        } else {
            panic!("expected list");
        }
    }

    #[test]
    fn parse_simple_list() {
        let result = parse_sexprs("(a b c)", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);
        if let SExpr::List(items, _) = &result.exprs[0] {
            assert_eq!(items.len(), 3);
            assert!(matches!(&items[0], SExpr::Atom(Atom::Symbol(s), _) if s == "a"));
            assert!(matches!(&items[1], SExpr::Atom(Atom::Symbol(s), _) if s == "b"));
            assert!(matches!(&items[2], SExpr::Atom(Atom::Symbol(s), _) if s == "c"));
        } else {
            panic!("expected list");
        }
    }

    #[test]
    fn parse_nested_list() {
        let result = parse_sexprs("(a (b c) d)", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);
        if let SExpr::List(items, _) = &result.exprs[0] {
            assert_eq!(items.len(), 3);
            assert!(matches!(&items[0], SExpr::Atom(Atom::Symbol(s), _) if s == "a"));
            if let SExpr::List(inner, _) = &items[1] {
                assert_eq!(inner.len(), 2);
            } else {
                panic!("expected nested list");
            }
            assert!(matches!(&items[2], SExpr::Atom(Atom::Symbol(s), _) if s == "d"));
        } else {
            panic!("expected list");
        }
    }

    #[test]
    fn parse_clips_rule_structure() {
        let source = r#"(defrule example (person (name ?n)) => (printout t "Hello " ?n crlf))"#;
        let result = parse_sexprs(source, file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);

        if let SExpr::List(items, _) = &result.exprs[0] {
            assert!(items.len() >= 4);
            assert_eq!(items[0].as_symbol(), Some("defrule"));
            assert_eq!(items[1].as_symbol(), Some("example"));
        } else {
            panic!("expected list");
        }
    }

    /// Only INTEGER tokens outside the 64-bit range are listed, whatever
    /// errors the source has; `parse_first_sexpr` lists those it read.
    #[test]
    fn integer_overflows_are_listed_in_source_order() {
        let big = "99999999999999999999";
        let texts = |source: &str, result: &ParseResult| -> Vec<String> {
            result
                .integer_overflows
                .iter()
                .map(|span| source[span.start.offset..span.end.offset].to_owned())
                .collect()
        };
        let quiet = format!(
            "(a 9223372036854775807 -9223372036854775808 1e400 {big}.0 {big}x x{big} \"{big}\" ?x{big}) ; {big}"
        );
        let result = parse_sexprs(&quiet, file());
        assert!(result.errors.is_empty());
        assert!(result.integer_overflows.is_empty());

        for (tail, valid) in [("", true), (" (", false), (" )", false), (" \"open", false)] {
            let source = format!("(a {big}) -{big} (b +{big} 9223372036854775808){tail}");
            let result = parse_sexprs(&source, file());
            assert_eq!(result.errors.is_empty(), valid, "{source}");
            assert_eq!(
                texts(&source, &result),
                [
                    big,
                    &format!("-{big}"),
                    &format!("+{big}"),
                    "9223372036854775808"
                ],
                "{source}"
            );
            let first = parse_first_sexpr(&source, file());
            assert!(first.errors.is_empty());
            assert_eq!(texts(&source, &first), [big]);
        }

        let source = format!("(a {big} \u{1} {big})");
        assert_eq!(texts(&source, &parse_first_sexpr(&source, file())), [big]);
        assert_eq!(texts(&source, &parse_sexprs(&source, file())), [big, big]);
        let excerpt = parse_sexprs_at(&source, file(), 7, 3);
        let start = excerpt.integer_overflows[0].start;
        assert_eq!((start.line, start.column, start.offset), (7, 6, 3));
    }

    #[test]
    fn error_limit_ends_parsing_with_one_final_error() {
        let parse = |source: &str| {
            let mut parser = Parser::new(lex_at(source, file(), 1, 1).tokens.unwrap());
            parser.max_errors = 3;
            parser.parse_all()
        };
        let errors = |result: &ParseResult| -> Vec<_> {
            let errors = result.errors.iter();
            errors
                .map(|error| (error.kind, error.span.start.offset))
                .collect()
        };
        let stray = ParseErrorKind::UnexpectedCloseParen;
        let last = ParseErrorKind::ErrorLimitExceeded;
        let kept = [(stray, 0), (stray, 1), (stray, 2)];

        assert_eq!(errors(&parse(")))")), kept);
        assert_eq!(errors(&parse(")))(a)")), kept);
        // The final error takes the place of the next one, and parsing stops.
        let result = parse(&format!(")))({}", ")".repeat(500)));
        assert_eq!(errors(&result), [&kept[..], &[(last, 5)]].concat());
        assert_eq!(
            result.errors[3].message,
            "too many syntax errors; stopped after 3"
        );
        assert_eq!(result.exprs.len(), 1);
        // Lists left open at the end of input count too.
        assert_eq!(errors(&parse(")))(((")), [&kept[..], &[(last, 5)]].concat());

        // So do lists past the depth limit. The 64 around them are not
        // reported as unclosed once parsing has stopped.
        let source = format!("{}{}", "(".repeat(64), "(a)".repeat(500));
        let result = parse(&source);
        assert_eq!(result.errors.len(), 4);
        assert!(result.errors[..3]
            .iter()
            .all(|error| error.kind == ParseErrorKind::NestingDepthExceeded));
        assert_eq!(errors(&result)[3], (last, 64 + 9));
    }

    #[test]
    fn public_limits_apply_to_every_entry_point() {
        let valid = "()".repeat(crate::MAX_SOURCE_TOKENS / 2);
        for result in [
            parse_sexprs(&format!("{valid}("), file()),
            parse_sexprs_at(&format!("{valid}("), file(), 4, 2),
            parse_first_sexpr(&format!("({valid})"), file()),
        ] {
            assert!(result.exprs.is_empty());
            assert_eq!(result.errors.len(), 1);
            assert_eq!(result.errors[0].kind, ParseErrorKind::TokenLimitExceeded);
            assert_eq!(
                result.errors[0].message,
                "source exceeds the 2097152-token limit"
            );
        }
        assert!(crate::lex(&valid, file()).is_ok());

        for invalid in ["\u{1}", ")"] {
            let result = parse_sexprs(&invalid.repeat(MAX_SYNTAX_ERRORS), file());
            assert_eq!(result.errors.len(), MAX_SYNTAX_ERRORS);
            let result = parse_sexprs(&invalid.repeat(3 * MAX_SYNTAX_ERRORS), file());
            assert_eq!(result.errors.len(), MAX_SYNTAX_ERRORS + 1);
            let last = result.errors.last().unwrap();
            assert_eq!(last.kind, ParseErrorKind::ErrorLimitExceeded);
            assert_eq!(last.span.start.offset, MAX_SYNTAX_ERRORS);
            assert_eq!(last.message, "too many syntax errors; stopped after 1000");
        }
    }

    #[test]
    fn parse_deeply_nested_list() {
        let result = parse_sexprs("(a (b (c (d))))", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);
    }

    #[test]
    fn fr_robust_001_parser_nesting_boundaries() {
        for depth in [1, MAX_SEXPR_NESTING_DEPTH - 1, MAX_SEXPR_NESTING_DEPTH] {
            let result = parse_sexprs(&nested_list_source(depth), file());
            assert!(
                result.errors.is_empty(),
                "depth {depth} must be accepted: {:?}",
                result.errors
            );
            assert_eq!(result.exprs.len(), 1);
        }

        let rejected_depth = MAX_SEXPR_NESTING_DEPTH + 1;
        let result = parse_sexprs(&nested_list_source(rejected_depth), file());
        assert_eq!(result.errors.len(), 1);
        let error = &result.errors[0];
        assert_eq!(error.kind, ParseErrorKind::NestingDepthExceeded);
        assert_eq!(
            error.message,
            nesting_depth_message(rejected_depth),
            "the public-boundary diagnostic must remain stable"
        );
        assert_eq!(error.span.start.line, 1);
        assert_eq!(
            error.span.start.column as usize, rejected_depth,
            "diagnostic must point at the first disallowed opening parenthesis"
        );
    }

    #[test]
    fn fr_robust_001_extreme_unclosed_nesting_has_bounded_errors() {
        let result = parse_sexprs(&"(".repeat(EXTREME_NESTING_DEPTH), file());

        assert_eq!(
            result.errors.len(),
            MAX_SEXPR_NESTING_DEPTH + 1,
            "one depth error plus one error per retained open-list frame"
        );
        assert_eq!(result.errors[0].kind, ParseErrorKind::NestingDepthExceeded);
        assert_eq!(
            result.errors[0].message,
            nesting_depth_message(MAX_SEXPR_NESTING_DEPTH + 1)
        );
        assert!(result.errors[1..]
            .iter()
            .all(|error| error.kind == ParseErrorKind::UnclosedParen));
    }

    #[test]
    fn fr_robust_001_extreme_parse_and_drop_survive_small_stack_subprocess() {
        const CHILD_ENV: &str = "FERRIC_ROBUST_001_SMALL_STACK_CHILD";
        const TEST_NAME: &str =
            "sexpr::tests::fr_robust_001_extreme_parse_and_drop_survive_small_stack_subprocess";

        if std::env::var_os(CHILD_ENV).is_some() {
            std::thread::Builder::new()
                .name("fr-robust-001-small-stack".to_string())
                .stack_size(SMALL_TEST_STACK_BYTES)
                .spawn(|| {
                    let result = parse_sexprs(&nested_list_source(EXTREME_NESTING_DEPTH), file());
                    assert_eq!(result.errors.len(), 1);
                    assert_eq!(result.errors[0].kind, ParseErrorKind::NestingDepthExceeded);
                    assert_eq!(
                        result.errors[0].message,
                        nesting_depth_message(MAX_SEXPR_NESTING_DEPTH + 1)
                    );

                    // Exercise destruction independently of the parser limit.
                    // Public SExpr values can be built programmatically, so drop
                    // itself must not recurse through an adversarial tree.
                    let mut expr =
                        SExpr::Atom(Atom::Symbol("leaf".to_string()), result.errors[0].span);
                    for _ in 0..EXTREME_NESTING_DEPTH {
                        expr = SExpr::List(vec![expr], result.errors[0].span);
                    }
                    drop(expr);
                })
                .expect("small-stack thread must start")
                .join()
                .expect("small-stack parser/drop thread must not panic");
            return;
        }

        let status =
            std::process::Command::new(std::env::current_exe().expect("current test executable"))
                .args(["--exact", TEST_NAME, "--nocapture"])
                .env(CHILD_ENV, "1")
                .status()
                .expect("isolated parser test subprocess must start");

        assert!(
            status.success(),
            "extreme nesting must not abort the isolated subprocess: {status}"
        );
    }

    #[test]
    fn parse_multiple_top_level_exprs() {
        let result = parse_sexprs("(a) (b) (c)", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 3);
    }

    #[test]
    fn parse_unclosed_paren() {
        let result = parse_sexprs("(a b", file());
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, ParseErrorKind::UnclosedParen);
        assert_eq!(result.exprs.len(), 1); // Still produces a list
    }

    fn offsets(span: Span) -> (usize, usize) {
        (span.start.offset, span.end.offset)
    }

    /// An unclosed list still encloses its items: its span runs from its `(`
    /// to the end of its last item, while the error points at the `(`.
    #[test]
    fn unclosed_list_span_encloses_its_items() {
        let result = parse_sexprs("(a b", file());
        assert_eq!(offsets(result.exprs[0].span()), (0, 4));
        let end = result.exprs[0].span().end;
        assert_eq!((end.line, end.column), (1, 5));
        assert_eq!(offsets(result.errors[0].span), (0, 1));

        // Nested: the inner list is closed first, so the outer one encloses it.
        let result = parse_sexprs("((a) (b", file());
        let outer = &result.exprs[0];
        assert_eq!(offsets(outer.span()), (0, 7));
        let items = outer.as_list().unwrap();
        assert_eq!(offsets(items[0].span()), (1, 4));
        assert_eq!(offsets(items[1].span()), (5, 7));
        let errors: Vec<_> = result
            .errors
            .iter()
            .map(|error| (error.kind, offsets(error.span)))
            .collect();
        assert_eq!(
            errors,
            [
                (ParseErrorKind::UnclosedParen, (5, 6)),
                (ParseErrorKind::UnclosedParen, (0, 1)),
            ]
        );

        // An empty unclosed list keeps the span of its `(`.
        let result = parse_sexprs("x (", file());
        assert_eq!(offsets(result.exprs[1].span()), (2, 3));
    }

    #[test]
    fn parse_unexpected_close_paren() {
        let result = parse_sexprs(")", file());
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, ParseErrorKind::UnexpectedCloseParen);
        assert!(result.exprs.is_empty());
    }

    #[test]
    fn parse_mixed_errors() {
        let result = parse_sexprs("(a b) ) (c", file());
        assert_eq!(result.errors.len(), 2);
        assert_eq!(result.errors[0].kind, ParseErrorKind::UnexpectedCloseParen);
        assert_eq!(result.errors[1].kind, ParseErrorKind::UnclosedParen);
        assert_eq!(result.exprs.len(), 2); // Two lists parsed
    }

    #[test]
    fn parse_span_correctness() {
        let result = parse_sexprs("(a)", file());
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);

        let span = result.exprs[0].span();
        assert_eq!(span.start.line, 1);
        assert_eq!(span.start.column, 1);
        assert_eq!(span.end.line, 1);
        assert_eq!(span.end.column, 4); // After the closing paren
    }

    #[test]
    fn excerpt_spans_use_the_origin_and_slice_the_excerpt() {
        let source = "(a \"x\")\r\n  (b";
        let result = parse_sexprs_at(source, file(), 40, 7);
        let first = result.exprs[0].span();
        assert_eq!((first.start.line, first.start.column), (40, 7));
        assert_eq!(&source[first.start.offset..first.end.offset], "(a \"x\")");
        let second = result.exprs[1].span();
        assert_eq!((second.start.line, second.start.column), (41, 3));
        assert_eq!(result.errors[0].kind, ParseErrorKind::UnclosedParen);
        assert_eq!(result.errors[0].span.start.line, 41);

        let lex_error = parse_sexprs_at("\"open", file(), 9, 4);
        assert_eq!(
            (
                lex_error.errors[0].span.start.line,
                lex_error.errors[0].span.start.column
            ),
            (9, 4)
        );
    }

    #[test]
    fn excerpt_columns_saturate_at_u32_max() {
        let result = parse_sexprs_at("(a)\nb", file(), 1, u32::MAX - 1);
        assert!(result.errors.is_empty());
        let list = result.exprs[0].span();
        assert_eq!((list.start.line, list.start.column), (1, u32::MAX - 1));
        assert_eq!((list.end.line, list.end.column), (1, u32::MAX));
        assert_eq!(list.end.offset, 3);
        let item = result.exprs[0].as_list().unwrap()[0].span();
        assert_eq!((item.start.column, item.end.column), (u32::MAX, u32::MAX));
        // The next line starts at column 1 again.
        let b = result.exprs[1].span();
        assert_eq!((b.start.line, b.start.column, b.end.column), (2, 1, 2));
    }

    #[test]
    fn excerpt_lines_saturate_at_u32_max() {
        let result = parse_sexprs_at("a\nb\r\nc", file(), u32::MAX - 1, 9);
        assert!(result.errors.is_empty());
        let lines: Vec<_> = result
            .exprs
            .iter()
            .map(|expr| (expr.span().start.line, expr.span().start.column))
            .collect();
        assert_eq!(lines, [(u32::MAX - 1, 9), (u32::MAX, 1), (u32::MAX, 1)]);
        assert_eq!(result.exprs[2].span().start.offset, 5);

        let lex_error = parse_sexprs_at("\n\"open", file(), u32::MAX, u32::MAX);
        let span = lex_error.errors[0].span;
        assert_eq!((span.start.line, span.start.column), (u32::MAX, 1));
        assert_eq!((span.end.line, span.end.column), (u32::MAX, 6));
    }

    #[test]
    fn sexpr_as_list() {
        let result = parse_sexprs("(a b c)", file());
        assert!(result.errors.is_empty());
        let list = result.exprs[0].as_list();
        assert!(list.is_some());
        assert_eq!(list.unwrap().len(), 3);
    }

    #[test]
    fn sexpr_as_atom() {
        let result = parse_sexprs("42", file());
        assert!(result.errors.is_empty());
        let atom = result.exprs[0].as_atom();
        assert!(atom.is_some());
        assert!(matches!(atom.unwrap(), Atom::Integer(42)));
    }

    #[test]
    fn sexpr_as_symbol() {
        let result = parse_sexprs("foo", file());
        assert!(result.errors.is_empty());
        let symbol = result.exprs[0].as_symbol();
        assert_eq!(symbol, Some("foo"));
    }

    #[test]
    fn sexpr_as_symbol_on_non_symbol_returns_none() {
        let result = parse_sexprs("42", file());
        assert!(result.errors.is_empty());
        let symbol = result.exprs[0].as_symbol();
        assert_eq!(symbol, None);
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    fn file() -> FileId {
        FileId(0)
    }

    /// Generate balanced, well-formed S-expression source strings.
    fn balanced_sexpr() -> impl Strategy<Value = String> {
        let leaf = prop_oneof![
            "[a-z][a-z0-9]{0,5}".prop_map(|s| s),
            (0i64..=999).prop_map(|n| n.to_string()),
            "[a-z]{0,8}".prop_map(|s| format!("?{s}")),
        ];

        leaf.prop_recursive(
            4,  // max depth
            32, // max nodes
            8,  // items per list
            |inner| {
                proptest::collection::vec(inner, 0..5)
                    .prop_map(|items| format!("({})", items.join(" ")))
            },
        )
    }

    /// Checks that `expr` and every list nested in it start at their `(`,
    /// enclose each of their items, and end at their `)`, at the end of
    /// their last item (a list left unclosed at the end of input), or, when
    /// empty and unclosed, right after their `(`.
    fn check_list_spans(source: &str, expr: &SExpr) -> Result<(), TestCaseError> {
        let Some(items) = expr.as_list() else {
            return Ok(());
        };
        let span = expr.span();
        prop_assert_eq!(source.as_bytes()[span.start.offset], b'(');
        for item in items {
            prop_assert!(span.start.offset < item.span().start.offset);
            prop_assert!(item.span().end.offset <= span.end.offset);
            check_list_spans(source, item)?;
        }
        let closed = source.as_bytes()[span.end.offset - 1] == b')'
            && items
                .last()
                .map_or(true, |last| last.span().end.offset < span.end.offset);
        if !closed {
            let end = items
                .last()
                .map_or(span.start.offset + 1, |last| last.span().end.offset);
            prop_assert_eq!(span.end.offset, end, "{:?} in {:?}", span, source);
            if let Some(last) = items.last() {
                prop_assert_eq!(span.end, last.span().end);
            }
        }
        Ok(())
    }

    proptest! {
        /// Every list, closed or left unclosed at the end of input, encloses
        /// its items, whatever errors the input has.
        #[test]
        fn lists_enclose_their_items(s in "[()a ]{0,30}") {
            let result = parse_sexprs(&s, file());
            for expr in &result.exprs {
                check_list_spans(&s, expr)?;
            }
        }

        /// The parser should never panic on arbitrary ASCII input.
        #[test]
        fn parse_never_panics(s in "[\\x20-\\x7e]{0,100}") {
            let _ = parse_sexprs(&s, file());
        }

        /// Balanced parenthesized input should parse without errors.
        #[test]
        fn parse_balanced_parens_no_errors(s in balanced_sexpr()) {
            let result = parse_sexprs(&s, file());
            prop_assert!(
                result.errors.is_empty(),
                "Expected no errors for balanced input {:?}, got: {:?}",
                s, result.errors
            );
        }

        /// Top-level atom count + list count should equal total parsed expressions.
        #[test]
        fn parse_preserves_atom_and_list_structure(s in balanced_sexpr()) {
            let result = parse_sexprs(&s, file());
            if result.errors.is_empty() {
                prop_assert!(
                    !result.exprs.is_empty(),
                    "Non-empty balanced input {:?} should produce at least one expr",
                    s
                );
            }
        }

        /// An unmatched `)` at the top level always produces an error.
        #[test]
        fn parse_unmatched_close_paren_is_error(
            prefix in "[a-z ]{0,10}",
        ) {
            let source = format!("{prefix})");
            let result = parse_sexprs(&source, file());
            prop_assert!(
                result.errors.iter().any(|e| e.kind == crate::error::ParseErrorKind::UnexpectedCloseParen),
                "Expected UnexpectedCloseParen error for {:?}, got: {:?}",
                source, result.errors
            );
        }

        /// An unclosed `(` with valid tokens always produces an UnclosedParen error.
        #[test]
        fn parse_unclosed_paren_is_error(
            content in "[a-z ]{0,15}",
        ) {
            let source = format!("({content}");
            let result = parse_sexprs(&source, file());
            prop_assert!(
                result.errors.iter().any(|e| e.kind == crate::error::ParseErrorKind::UnclosedParen),
                "Expected UnclosedParen error for {:?}, got: {:?}",
                source, result.errors
            );
        }

        /// For valid balanced input, span of root expression covers entire source (modulo whitespace).
        #[test]
        fn parse_root_span_covers_source(s in balanced_sexpr()) {
            let result = parse_sexprs(&s, file());
            if result.errors.is_empty() && result.exprs.len() == 1 {
                let span = result.exprs[0].span();
                // The span should start at or near offset 0 and end at or near s.len()
                prop_assert!(
                    span.start.offset <= 1,
                    "Root span start offset {} too far from 0 for {:?}",
                    span.start.offset, s
                );
                prop_assert!(
                    span.end.offset >= s.trim_end().len() - 1,
                    "Root span end offset {} too far from source end {} for {:?}",
                    span.end.offset, s.len(), s
                );
            }
        }
    }
}

#[cfg(test)]
mod first_expression_tests {
    use super::{parse_first_sexpr, FileId};

    #[test]
    fn ignores_unlexable_trailing_source_after_a_complete_first_form() {
        for (source, end) in [("(+ 1 2) \"unterminated", 7), ("42 )", 2), ("abc \0", 3)] {
            let parsed = parse_first_sexpr(source, FileId(0));
            assert!(parsed.errors.is_empty(), "{source:?}: {:?}", parsed.errors);
            assert_eq!(parsed.exprs.len(), 1);
            assert_eq!(parsed.exprs[0].span().end.offset, end);
        }
    }

    #[test]
    fn balances_lists_using_real_tokens_and_preserves_first_form_errors() {
        let parsed = parse_first_sexpr("; comment\r\n(a \"()\\\"\" (b)) garbage", FileId(0));
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        assert_eq!(parsed.exprs[0].as_list().unwrap().len(), 3);
        for source in [") (valid)", "(a", "(a\0)", "\"unterminated", "\x0b 7"] {
            assert!(
                !parse_first_sexpr(source, FileId(0)).errors.is_empty(),
                "{source:?}"
            );
        }
    }

    /// NUL and ETX end the source, so nothing after them is the first form.
    #[test]
    fn finds_no_expression_before_an_end_of_source_character() {
        for source in ["", "; comment", "\0 7", " \x03 7"] {
            let parsed = parse_first_sexpr(source, FileId(0));
            assert!(parsed.errors.is_empty(), "{source:?}: {:?}", parsed.errors);
            assert!(parsed.exprs.is_empty(), "{source:?}");
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
