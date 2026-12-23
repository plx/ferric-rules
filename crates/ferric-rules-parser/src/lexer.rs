//! Lexical analyzer for CLIPS-compatible syntax.

use crate::error::{error_limit_message, LexError, ParseErrorKind, MAX_SYNTAX_ERRORS};
use crate::numeric_scanner::{scan_number, NumberKind};
use crate::span::{FileId, Position, Span};

/// Maximum number of tokens in one source.
///
/// A token, and what is later built from it, takes far more memory than the
/// one or two bytes it can be written in, so a limit on source bytes does not
/// bound memory on its own. This one is checked before each token is stored.
/// CLIPS text has from two (dense fact data) to six (commented rules) bytes
/// per token.
pub const MAX_SOURCE_TOKENS: usize = 2_097_152;

/// A token in the CLIPS lexical grammar.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Token {
    /// `(`
    LeftParen,
    /// `)`
    RightParen,
    /// Integer literal: `42`, `-7`, `+3`
    Integer(i64),
    /// Floating-point literal: `1.0`, `-3.14`, `2.5e10`
    Float(f64),
    /// String literal: `"hello"`
    String(String),
    /// Bare identifier/symbol: `defrule`, `person`, `name`
    Symbol(String),
    /// Single-field variable: `?x`, `?name`
    SingleVar(String),
    /// Multi-field variable: `$?rest`, `$?values`
    MultiVar(String),
    /// Global variable: `?*name*`
    GlobalVar(String),
    /// `&` (and connective)
    Ampersand,
    /// `|` (or connective)
    Pipe,
    /// `~` (not connective)
    Tilde,
    /// `:` (colon)
    Colon,
    /// `=` (equals)
    Equals,
    /// `<-` (left arrow / assignment)
    LeftArrow,
    /// Bracketed instance-name literal such as `[widget]`, stored without brackets.
    InstanceName(String),
}

/// A token paired with its source location.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SpannedToken {
    /// The token itself.
    pub token: Token,
    /// Source location.
    pub span: Span,
}

impl SpannedToken {
    fn new(token: Token, span: Span) -> Self {
        Self { token, span }
    }
}

/// Tokenizes CLIPS source code.
///
/// Returns all successfully lexed tokens. If any errors are encountered,
/// they are collected and returned, but lexing continues to find as many
/// errors as possible in a single pass.
///
/// As in CLIPS 6.30 `GetToken`, a NUL or ETX (U+0003) between tokens ends the
/// source: the text after it is not read.
///
/// # Errors
///
/// Returns a vector of `LexError` if any lexical errors are encountered
/// (unterminated strings, invalid characters, etc.). Lexing stops early at
/// more than [`MAX_SOURCE_TOKENS`] tokens or [`MAX_SYNTAX_ERRORS`] errors; the
/// last error then has the kind [`ParseErrorKind::TokenLimitExceeded`] or
/// [`ParseErrorKind::ErrorLimitExceeded`].
pub fn lex(source: &str, file_id: FileId) -> Result<Vec<SpannedToken>, Vec<LexError>> {
    lex_at(source, file_id, 1, 1).tokens
}

/// The result of one pass over a source.
pub(crate) struct Lexed {
    pub(crate) tokens: Result<Vec<SpannedToken>, Vec<LexError>>,
    /// Spans of the integers outside the signed 64-bit range, in source
    /// order. They saturate and are not errors; CLIPS prints a notice for each.
    /// Empty when the source has too many tokens.
    pub(crate) integer_overflows: Vec<Span>,
}

/// How much one pass may collect.
struct Limits {
    tokens: usize,
    errors: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            tokens: MAX_SOURCE_TOKENS,
            errors: MAX_SYNTAX_ERRORS,
        }
    }
}

/// Tokenize only the first expression, or up to an error in it.
pub(crate) fn lex_first(source: &str, file_id: FileId) -> Lexed {
    Lexer::new(source, file_id).lex_until(true)
}

/// Tokenize text whose first character sits at `line`/`column` of a larger source.
/// Offsets remain relative to `source`, so spans still slice it directly.
pub(crate) fn lex_at(source: &str, file_id: FileId, line: u32, column: u32) -> Lexed {
    let mut lexer = Lexer::new(source, file_id);
    lexer.position.line = line.max(1);
    lexer.position.column = column.max(1);
    lexer.lex_until(false)
}

struct Lexer<'a> {
    source: &'a str,
    chars: std::iter::Peekable<std::str::CharIndices<'a>>,
    position: Position,
    previous_was_cr: bool,
    file_id: FileId,
    limits: Limits,
    /// Every token read; `tokens` holds none after an error.
    token_count: usize,
    tokens: Vec<SpannedToken>,
    errors: Vec<LexError>,
    integer_overflows: Vec<Span>,
    /// A limit was exceeded, and the last error says so.
    stopped: bool,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str, file_id: FileId) -> Self {
        Self {
            source,
            chars: source.char_indices().peekable(),
            position: Position::new(),
            previous_was_cr: false,
            file_id,
            limits: Limits::default(),
            token_count: 0,
            tokens: Vec::new(),
            errors: Vec::new(),
            integer_overflows: Vec::new(),
            stopped: false,
        }
    }

    fn lex_until(mut self, first_only: bool) -> Lexed {
        let mut depth = 0_usize;
        while let Some(&(_, ch)) = self.chars.peek() {
            let previous_tokens = self.tokens.len();
            match ch {
                // Whitespace, as in CLIPS 6.30 `GetToken`: a form feed is a
                // blank and not a line ending; a vertical tab is an error.
                ' ' | '\t' | '\n' | '\x0c' | '\r' => {
                    self.advance();
                }
                // `GetToken` reads these two as its end-of-file token.
                '\0' | '\x03' => break,
                // Comments
                ';' => {
                    self.advance();
                    self.skip_comment();
                }
                // Delimiters
                '(' => self.lex_delimiter(Token::LeftParen),
                ')' => self.lex_delimiter(Token::RightParen),
                // Strings
                '"' => {
                    self.lex_string();
                }
                // Variables
                '?' => {
                    self.lex_variable();
                }
                '$' => {
                    if self.peek_ahead(1) == Some('?') {
                        self.lex_multivar();
                    } else {
                        self.lex_symbol();
                    }
                }
                // Single-character operators
                '&' => self.lex_delimiter(Token::Ampersand),
                '|' => self.lex_delimiter(Token::Pipe),
                '~' => self.lex_delimiter(Token::Tilde),
                ':' => self.lex_delimiter(Token::Colon),
                '=' => {
                    // Check if this is part of a symbol like `=>`
                    if self.peek_ahead(1).is_some_and(is_symbol_char) {
                        self.lex_symbol();
                    } else {
                        self.lex_delimiter(Token::Equals);
                    }
                }
                '<' => {
                    if self.peek_ahead(1) == Some('-') {
                        let start = self.position;
                        self.advance();
                        self.advance();
                        self.push_token(Token::LeftArrow, start);
                    } else {
                        self.lex_symbol();
                    }
                }
                // Numbers and number-like symbols use the same CLIPS scanner.
                '0'..='9' | '.' | '+' | '-' => {
                    self.lex_number();
                }
                // Symbols
                _ if is_symbol_start(ch) => {
                    self.lex_symbol();
                }
                _ => {
                    let start = self.position;
                    self.advance();
                    self.push_error(
                        format!("unexpected character: {ch:?}"),
                        start,
                        ParseErrorKind::UnexpectedCharacter,
                    );
                }
            }
            if self.stopped {
                break;
            }
            if first_only {
                if !self.errors.is_empty() {
                    break;
                }
                for token in &self.tokens[previous_tokens..] {
                    match token.token {
                        Token::LeftParen => depth += 1,
                        Token::RightParen => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                }
                if self.tokens.len() != previous_tokens && depth == 0 {
                    break;
                }
            }
        }

        Lexed {
            tokens: if self.errors.is_empty() {
                Ok(self.tokens)
            } else {
                Err(self.errors)
            },
            integer_overflows: self.integer_overflows,
        }
    }

    /// Record the token that runs from `start` to the current position.
    fn push_token(&mut self, token: Token, start: Position) {
        self.token_count += 1;
        let span = Span::new(start, self.position, self.file_id);
        if self.token_count > self.limits.tokens {
            self.errors.push(LexError::new(
                format!("source exceeds the {}-token limit", self.limits.tokens),
                span,
                ParseErrorKind::TokenLimitExceeded,
            ));
            self.integer_overflows.clear();
            self.stopped = true;
        } else if self.errors.is_empty() {
            self.tokens.push(SpannedToken::new(token, span));
        }
    }

    /// Record an error in the text from `start` to the current position. The
    /// first one past the limit becomes the final error.
    fn push_error(&mut self, message: impl Into<String>, start: Position, kind: ParseErrorKind) {
        // An error discards every token, so do not keep them any longer.
        self.tokens = Vec::new();
        let span = Span::new(start, self.position, self.file_id);
        self.stopped = self.errors.len() == self.limits.errors;
        self.errors.push(if self.stopped {
            LexError::new(
                error_limit_message(self.limits.errors),
                span,
                ParseErrorKind::ErrorLimitExceeded,
            )
        } else {
            LexError::new(message, span, kind)
        });
    }

    fn lex_delimiter(&mut self, token: Token) {
        let start = self.position;
        self.advance();
        self.push_token(token, start);
    }

    fn advance(&mut self) -> Option<char> {
        if let Some((_, ch)) = self.chars.next() {
            if ch == '\n' && self.previous_was_cr {
                // CRLF is one line ending, but both bytes belong to the span.
                self.position.offset += 1;
            } else {
                self.position.advance(if ch == '\r' { '\n' } else { ch });
            }
            self.previous_was_cr = ch == '\r';
            Some(ch)
        } else {
            None
        }
    }

    fn peek_ahead(&mut self, n: usize) -> Option<char> {
        // Peek at the character n positions ahead
        let mut iter = self.chars.clone();
        for _ in 0..n {
            iter.next();
        }
        iter.peek().map(|&(_, ch)| ch)
    }

    fn skip_comment(&mut self) {
        while let Some(&(_, ch)) = self.chars.peek() {
            if matches!(ch, '\n' | '\r') {
                break;
            }
            self.advance();
        }
    }

    fn lex_string(&mut self) {
        let start = self.position;
        self.advance(); // consume opening "

        let mut string = String::new();
        let mut terminated = false;

        while let Some(&(_, ch)) = self.chars.peek() {
            if ch == '"' {
                self.advance();
                terminated = true;
                break;
            } else if ch == '\\' {
                self.advance();
                // As in CLIPS 6.30 `ScanString`, a backslash makes the next
                // character literal, whatever it is: `\"` is `"`, `\\` is `\`,
                // `\n` is `n` and `\q` is `q` (there are no control-character
                // escapes; source text uses `crlf` and `tab` for those). A
                // backslash at the end of input leaves the string unterminated.
                if let Some(escaped) = self.advance() {
                    string.push(escaped);
                }
            } else {
                string.push(ch);
                self.advance();
            }
        }

        if terminated {
            self.push_token(Token::String(string), start);
        } else {
            self.push_error(
                "unterminated string literal",
                start,
                ParseErrorKind::UnterminatedString,
            );
        }
    }

    fn lex_variable(&mut self) {
        let start = self.position;
        self.advance(); // consume ?

        // Check for global variable ?*...*
        if self.chars.peek().map(|&(_, ch)| ch) == Some('*') {
            self.advance(); // consume *
            let mut name = String::new();
            let mut saw_module_separator = false;
            while let Some(&(_, ch)) = self.chars.peek() {
                if ch == '*' {
                    self.advance();
                    break;
                } else if ch == ':'
                    && !saw_module_separator
                    && self.peek_ahead(1) == Some(':')
                    && !name.is_empty()
                    && self.peek_ahead(2).is_some_and(is_symbol_char)
                {
                    saw_module_separator = true;
                    name.push(':');
                    self.advance(); // consume first ':'
                    name.push(':');
                    self.advance(); // consume second ':'
                } else if is_symbol_char(ch) {
                    name.push(ch);
                    self.advance();
                } else {
                    break;
                }
            }
            self.push_token(Token::GlobalVar(name), start);
        } else {
            // Regular single-field variable
            let mut name = String::new();
            while let Some(&(_, ch)) = self.chars.peek() {
                // Allow compact assignment syntax without whitespace:
                // `?f<-(pattern)` should tokenize as `?f`, `<-`, ...
                if ch == '<' && self.peek_ahead(1) == Some('-') {
                    break;
                }
                if is_symbol_char(ch) {
                    name.push(ch);
                    self.advance();
                } else {
                    break;
                }
            }
            self.push_token(Token::SingleVar(name), start);
        }
    }

    fn lex_multivar(&mut self) {
        let start = self.position;
        self.advance(); // consume $
        self.advance(); // consume ?

        let mut name = String::new();
        while let Some(&(_, ch)) = self.chars.peek() {
            // Allow compact assignment syntax without whitespace:
            // `$?f<-(pattern)` should tokenize as `$?f`, `<-`, ...
            if ch == '<' && self.peek_ahead(1) == Some('-') {
                break;
            }
            if is_symbol_char(ch) {
                name.push(ch);
                self.advance();
            } else {
                break;
            }
        }

        self.push_token(Token::MultiVar(name), start);
    }

    fn lex_number(&mut self) {
        let start = self.position;
        let scanned = scan_number(&self.source.as_bytes()[start.offset..]);
        let end = start.offset + scanned.consumed;
        while self.position.offset < end {
            self.advance();
        }
        let token = match scanned.kind {
            NumberKind::Integer(value) => Token::Integer(value),
            NumberKind::Float(value) => Token::Float(value),
            NumberKind::Symbol => Token::Symbol(self.source[start.offset..end].to_owned()),
        };
        if scanned.integer_overflow {
            let span = Span::new(start, self.position, self.file_id);
            self.integer_overflows.push(span);
        }
        self.push_token(token, start);
    }

    fn lex_symbol(&mut self) {
        let start = self.position;
        let mut symbol = String::new();
        let bracket_prefix = self.chars.peek().is_some_and(|&(_, ch)| ch == '[');

        while let Some(&(_, ch)) = self.chars.peek() {
            if bracket_prefix {
                if !is_bracket_symbol_char(ch) {
                    break;
                }
                symbol.push(ch);
                self.advance();
            } else if is_symbol_char(ch) {
                symbol.push(ch);
                self.advance();
            } else if ch == ':' {
                // Check for module-qualified name: SYMBOL::SYMBOL
                // peek_ahead(0) == ch == ':' (the first colon)
                // peek_ahead(1) is the character after the first colon
                // peek_ahead(2) is the character after that
                if self.peek_ahead(1) == Some(':') && self.peek_ahead(2).is_some_and(is_symbol_char)
                {
                    symbol.push(':');
                    self.advance(); // consume first ':'
                    symbol.push(':');
                    self.advance(); // consume second ':'
                                    // Continue scanning the rest as part of the same symbol
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        let token = if symbol.len() > 2 && symbol.starts_with('[') && symbol.ends_with(']') {
            Token::InstanceName(symbol[1..symbol.len() - 1].to_owned())
        } else {
            Token::Symbol(symbol)
        };
        self.push_token(token, start);
    }
}

fn is_symbol_start(ch: char) -> bool {
    is_symbol_char(ch)
}

/// CLIPS 6.30 `ScanSymbol` continues a `[`-prefixed token through every
/// printable non-delimiter ASCII character and every non-ASCII character, so a
/// bracketed instance name may contain `?`, `\\` or Unicode spaces.
fn is_bracket_symbol_char(ch: char) -> bool {
    !ch.is_ascii()
        || (ch.is_ascii_graphic() && !matches!(ch, '<' | '"' | '(' | ')' | '&' | '|' | '~' | ';'))
}

fn is_symbol_char(ch: char) -> bool {
    ch.is_alphanumeric()
        || matches!(
            ch,
            '-' | '_'
                | '.'
                | '*'
                | '+'
                | '/'
                | '>'
                | '<'
                | '='
                | '!'
                | '#'
                | '$'
                | '%'
                | '^'
                | '@'
                | '{'
                | '}'
                | '['
                | ']'
                | '\''
                | '\\'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> FileId {
        FileId(0)
    }

    #[test]
    fn lex_empty_source() {
        let tokens = lex("", file()).unwrap();
        assert!(tokens.is_empty());
    }

    #[test]
    fn lex_whitespace() {
        let tokens = lex("  \t\n  ", file()).unwrap();
        assert!(tokens.is_empty());
    }

    /// As in CLIPS 6.30 `GetToken`, a form feed is a blank that does not end
    /// a line, in or outside a comment, and is content inside a string.
    #[test]
    fn lex_form_feed_is_whitespace_within_a_line() {
        let source = "\x0c(a\x0c1\x0c?x\x0c\"q\x0cr\"\x0c.5\x0c)\x0c; c\x0c b\n\x0cz";
        let tokens = lex(source, file()).unwrap();
        let actual: Vec<_> = tokens
            .iter()
            .map(|token| {
                let start = token.span.start;
                (token.token.clone(), start.line, start.column)
            })
            .collect();
        assert_eq!(
            actual,
            [
                (Token::LeftParen, 1, 2),
                (Token::Symbol("a".into()), 1, 3),
                (Token::Integer(1), 1, 5),
                (Token::SingleVar("x".into()), 1, 7),
                (Token::String("q\x0cr".into()), 1, 10),
                (Token::Float(0.5), 1, 16),
                (Token::RightParen, 1, 19),
                (Token::Symbol("z".into()), 2, 2),
            ]
        );
    }

    #[test]
    fn lex_vertical_tab_and_other_controls_stay_errors() {
        for ch in ['\x01', '\x08', '\x0b', '\x1a', '\x7f'] {
            let errors = lex(&format!("a{ch}b"), file()).unwrap_err();
            assert_eq!(errors.len(), 1, "{ch:?}");
            assert_eq!(errors[0].kind, ParseErrorKind::UnexpectedCharacter);
            assert_eq!(errors[0].span.start.column, 2);
        }
    }

    /// CLIPS 6.30 `GetToken` returns its end-of-file token for NUL and ETX,
    /// but only between tokens: a comment or a string runs past them.
    #[test]
    fn lex_nul_and_etx_between_tokens_end_the_source() {
        for end in ['\0', '\x03'] {
            for (source, count) in [
                (format!("(a){end} (b \"open"), 3),
                (format!("(a{end})"), 2),
                (format!("12{end}3"), 1),
                (format!("{end}(a)"), 0),
                (format!("; c{end} d\n(a)"), 3),
                (format!("\"x{end}y\" z"), 2),
            ] {
                let tokens = lex(&source, file()).unwrap();
                assert_eq!(tokens.len(), count, "{source:?}");
            }
        }
    }

    fn limited(source: &str, tokens: usize, errors: usize, first_only: bool) -> Lexed {
        let mut lexer = Lexer::new(source, file());
        lexer.limits = Limits { tokens, errors };
        lexer.lex_until(first_only)
    }

    /// The kind and starting offset of each error.
    fn error_starts(lexed: Lexed) -> Vec<(ParseErrorKind, usize)> {
        let errors = lexed.tokens.unwrap_err();
        let starts = errors
            .iter()
            .map(|error| (error.kind, error.span.start.offset));
        starts.collect()
    }

    #[test]
    fn token_limit_accepts_its_last_token_and_rejects_the_next() {
        // One token of each kind that the lexer builds in its own way.
        for token in [
            "(", ")", "&", "|", "~", ":", "=", "<-", "?x", "?*g*", "$?x", "1", ".5", "1st", "a",
            "[a]", "\"s\"",
        ] {
            let source = format!("{token} {token} {token} ");
            let tokens = limited(&source, 3, 9, false).tokens.unwrap();
            assert_eq!(tokens.len(), 3, "{token}");
            // Nothing after the token past the limit is read.
            let source = format!("{source}{token} \u{1} \"open");
            let errors = limited(&source, 3, 9, false).tokens.unwrap_err();
            assert_eq!(errors.len(), 1, "{token}: {errors:?}");
            assert_eq!(errors[0].kind, ParseErrorKind::TokenLimitExceeded);
            assert_eq!(errors[0].message, "source exceeds the 3-token limit");
            let start = errors[0].span.start.offset;
            assert_eq!(start, 3 * (token.len() + 1), "{token}");
        }
        // Whitespace, comments and the text after the first form are free.
        let source = format!("(a b) {}", "c ".repeat(50));
        assert_eq!(limited(&source, 4, 9, true).tokens.unwrap().len(), 4);
        let source = format!("(a b) ; {}\n{}", "( ".repeat(50), " ".repeat(50));
        assert_eq!(limited(&source, 4, 9, false).tokens.unwrap().len(), 4);
        // A rejected source reports no integers.
        let lexed = limited("99999999999999999999 1 1 1", 3, 9, false);
        assert!(lexed.integer_overflows.is_empty());
        assert_eq!(
            error_starts(lexed),
            [(ParseErrorKind::TokenLimitExceeded, 25)]
        );
    }

    #[test]
    fn error_limit_ends_a_stream_of_invalid_characters() {
        use ParseErrorKind::{ErrorLimitExceeded, UnexpectedCharacter};
        let kept = [0, 1, 2].map(|offset| (UnexpectedCharacter, offset));
        assert_eq!(error_starts(limited(&"\u{1}".repeat(3), 9, 3, false)), kept);
        let errors = limited(&"\u{1}".repeat(500), 9, 3, false)
            .tokens
            .unwrap_err();
        assert_eq!(errors.len(), 4);
        assert_eq!(errors[2].message, "unexpected character: '\\u{1}'");
        assert_eq!(errors[3].kind, ErrorLimitExceeded);
        assert_eq!(errors[3].message, "too many syntax errors; stopped after 3");
        assert_eq!(errors[3].span.start.offset, 3);

        // An unterminated string can be the error past the limit.
        let lexed = limited("\u{1}\u{1}\u{1}\"open", 9, 3, false);
        assert_eq!(error_starts(lexed)[3], (ErrorLimitExceeded, 3));
    }

    /// Tokens count toward their limit after an error, when none are kept.
    #[test]
    fn both_limits_apply_to_alternating_valid_and_invalid_input() {
        use ParseErrorKind::{ErrorLimitExceeded, TokenLimitExceeded, UnexpectedCharacter};
        let source = "(\u{1}".repeat(500);
        assert_eq!(
            error_starts(limited(&source, 9, 2, false)),
            [
                (UnexpectedCharacter, 1),
                (UnexpectedCharacter, 3),
                (ErrorLimitExceeded, 5),
            ]
        );
        assert_eq!(
            error_starts(limited(&source, 2, 9, false)),
            [
                (UnexpectedCharacter, 1),
                (UnexpectedCharacter, 3),
                (TokenLimitExceeded, 4),
            ]
        );
    }

    #[test]
    fn lex_comment() {
        let tokens = lex("; this is a comment", file()).unwrap();
        assert!(tokens.is_empty());
    }

    #[test]
    fn lex_comment_with_tokens() {
        let tokens = lex("(defrule ; comment\ntest)", file()).unwrap();
        assert_eq!(tokens.len(), 4);
        assert!(matches!(tokens[0].token, Token::LeftParen));
        assert!(matches!(tokens[1].token, Token::Symbol(ref s) if s == "defrule"));
        assert!(matches!(tokens[2].token, Token::Symbol(ref s) if s == "test"));
        assert!(matches!(tokens[3].token, Token::RightParen));
    }

    #[test]
    fn lex_parens() {
        let tokens = lex("()", file()).unwrap();
        assert_eq!(tokens.len(), 2);
        assert!(matches!(tokens[0].token, Token::LeftParen));
        assert!(matches!(tokens[1].token, Token::RightParen));
    }

    #[test]
    fn lex_integer() {
        let tokens = lex("42", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::Integer(42)));
    }

    #[test]
    fn lex_negative_integer() {
        let tokens = lex("-7", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::Integer(-7)));
    }

    #[test]
    fn lex_positive_integer() {
        let tokens = lex("+3", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::Integer(3)));
    }

    #[test]
    fn lex_float() {
        let tokens = lex("2.71", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        if let Token::Float(val) = tokens[0].token {
            assert!((val - 2.71).abs() < 0.001);
        } else {
            panic!("expected float token");
        }
    }

    #[test]
    fn lex_float_with_exponent() {
        let tokens = lex("2.5e10", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        if let Token::Float(val) = tokens[0].token {
            assert!((val - 2.5e10).abs() < 1e8);
        } else {
            panic!("expected float token");
        }
    }

    #[test]
    fn lex_float_negative_exponent() {
        let tokens = lex("1e-3", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        if let Token::Float(val) = tokens[0].token {
            assert!((val - 0.001).abs() < 1e-6);
        } else {
            panic!("expected float token");
        }
    }

    #[test]
    fn lex_clips_decimal_forms() {
        for (source, expected) in [
            ("1.", 1.0_f64),
            ("1.e3", 1000.0),
            (".5", 0.5),
            ("+.5", 0.5),
            ("-.5", -0.5),
            ("-.5e1", -5.0),
            ("-0.0", -0.0),
        ] {
            let tokens = lex(source, file()).unwrap();
            assert_eq!(tokens.len(), 1, "{source}");
            let Token::Float(actual) = tokens[0].token else {
                panic!("expected one float for {source}");
            };
            assert_eq!(actual.to_bits(), expected.to_bits(), "{source}");
            assert_eq!(tokens[0].span.end.offset, source.len());
        }
    }

    #[test]
    fn lex_number_like_symbols_are_single_fields() {
        for source in [
            "1st", "0x10", "12abc", "1.abc", "3.14.15", "1-2", "1e5x", "1e5.5", "5f", "5e", "1.5e",
            "1e+", "1e-", "+", "-", ".", "1,2", "1:2",
        ] {
            let tokens = lex(source, file()).unwrap();
            assert_eq!(tokens.len(), 1, "{source}");
            assert_eq!(tokens[0].token, Token::Symbol(source.to_owned()));
            assert_eq!(tokens[0].span.end.offset, source.len());
        }
        let tokens = lex("1st|2nd&~3rd; comment\n4th", file()).unwrap();
        assert_eq!(
            tokens
                .into_iter()
                .map(|token| token.token)
                .collect::<Vec<_>>(),
            [
                Token::Symbol("1st".into()),
                Token::Pipe,
                Token::Symbol("2nd".into()),
                Token::Ampersand,
                Token::Tilde,
                Token::Symbol("3rd".into()),
                Token::Symbol("4th".into()),
            ]
        );
    }

    #[test]
    fn lex_integer_overflow_saturates_without_rejecting_source() {
        let tokens = lex(
            "99999999999999999999 -99999999999999999999 9223372036854775807 -9223372036854775808",
            file(),
        )
        .unwrap();
        assert_eq!(
            tokens
                .into_iter()
                .map(|token| token.token)
                .collect::<Vec<_>>(),
            [
                Token::Integer(i64::MAX),
                Token::Integer(i64::MIN),
                Token::Integer(i64::MAX),
                Token::Integer(i64::MIN),
            ]
        );
    }

    #[test]
    fn lex_number_like_utf8_symbols_keep_byte_and_character_spans() {
        let source = "(1é中 .5)";
        let tokens = lex(source, file()).unwrap();
        assert_eq!(tokens.len(), 4);
        assert_eq!(tokens[1].token, Token::Symbol("1é中".into()));
        assert_eq!(tokens[1].span.start.offset, 1);
        assert_eq!(tokens[1].span.start.column, 2);
        assert_eq!(tokens[1].span.end.offset, 7);
        assert_eq!(tokens[1].span.end.column, 5);
        assert_eq!(tokens[2].token, Token::Float(0.5));
        assert_eq!(tokens[2].span.start.offset, 8);
        assert_eq!(tokens[2].span.start.column, 6);
        assert_eq!(tokens[3].span.end.offset, source.len());
    }

    #[test]
    fn lex_comments_and_spans_handle_cr_lf_and_crlf() {
        for ending in ["\r", "\n", "\r\n"] {
            let source = format!("; comment{ending}(1st){ending}; next{ending}.5");
            let tokens = lex(&source, file()).unwrap();
            assert_eq!(tokens.len(), 4, "{ending:?}");
            assert_eq!(tokens[0].token, Token::LeftParen);
            assert_eq!(tokens[0].span.start.line, 2);
            assert_eq!(tokens[0].span.start.column, 1);
            assert_eq!(
                tokens[0].span.start.offset,
                "; comment".len() + ending.len()
            );
            assert_eq!(tokens[1].token, Token::Symbol("1st".into()));
            assert_eq!(tokens[3].token, Token::Float(0.5));
            assert_eq!(tokens[3].span.start.line, 4);
            assert_eq!(tokens[3].span.start.column, 1);
            assert_eq!(tokens[3].span.end.offset, source.len());
        }
        let tokens = lex("a\r\r\nb\nc\rd", file()).unwrap();
        assert_eq!(
            tokens
                .iter()
                .map(|token| token.span.start.line)
                .collect::<Vec<_>>(),
            [1, 3, 4, 5]
        );
    }

    #[test]
    fn lex_string() {
        let tokens = lex(r#""hello world""#, file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::String(ref s) if s == "hello world"));
    }

    #[test]
    fn lex_string_with_escape() {
        let tokens = lex(r#""hello \"world\"""#, file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::String(ref s) if s == "hello \"world\""));
    }

    /// Lexes `source` as one string literal and returns its contents.
    fn string_contents(source: &str) -> String {
        match lex(source, file()).unwrap().as_slice() {
            [SpannedToken {
                token: Token::String(contents),
                ..
            }] => contents.clone(),
            other => panic!("expected one string token for {source:?}, got {other:?}"),
        }
    }

    /// As in CLIPS 6.30 `ScanString`, a backslash makes the next character
    /// literal: there are no control-character escapes.
    #[test]
    fn lex_string_backslash_makes_the_next_character_literal() {
        assert_eq!(string_contents(r#""a\nb""#), "anb");
        assert_eq!(string_contents(r#""\t\r""#), "tr");
        assert_eq!(string_contents(r#""\q""#), "q");
        assert_eq!(string_contents(r#""a\\b""#), r"a\b");
        assert_eq!(string_contents(r#""a\"b""#), r#"a"b"#);
        assert_eq!(string_contents(r#""\\n""#), r"\n");
        // An escaped line ending or multi-byte character is kept as is.
        assert_eq!(string_contents("\"a\\\nb\""), "a\nb");
        assert_eq!(string_contents("\"\\é\""), "é");
    }

    #[test]
    fn lex_unterminated_string() {
        let result = lex(r#""hello"#, file());
        assert!(result.is_err());
        let errors = result.unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].kind, ParseErrorKind::UnterminatedString);
    }

    /// A backslash at the end of input escapes nothing: the string is still
    /// unterminated, and an escaped quote does not close it.
    #[test]
    fn lex_string_ending_in_a_backslash_is_unterminated() {
        for source in [r#""abc\"#, r#""abc\""#, r#""\\\""#] {
            let errors = lex(source, file()).unwrap_err();
            assert_eq!(errors.len(), 1, "{source:?}");
            assert_eq!(errors[0].kind, ParseErrorKind::UnterminatedString);
            assert_eq!(errors[0].span.start.offset, 0);
            assert_eq!(errors[0].span.end.offset, source.len());
        }
    }

    #[test]
    fn lex_symbol() {
        let tokens = lex("defrule", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::Symbol(ref s) if s == "defrule"));
    }

    #[test]
    fn lex_symbol_with_special_chars() {
        let tokens = lex("my-rule*", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::Symbol(ref s) if s == "my-rule*"));
    }

    #[test]
    fn lex_symbol_with_brackets() {
        let tokens = lex("Templates[1]", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::Symbol(ref s) if s == "Templates[1]"));
    }

    #[test]
    fn lex_instance_names_follow_clips_bracket_continuation() {
        let tokens = lex(
            "[widget] [] [x]tail [a?b] [DATA::é] [a\u{a0}b] [a<b]",
            file(),
        )
        .unwrap();
        let expected = [
            Token::InstanceName("widget".into()),
            Token::Symbol("[]".into()),
            Token::Symbol("[x]tail".into()),
            Token::InstanceName("a?b".into()),
            Token::InstanceName("DATA::é".into()),
            Token::InstanceName("a\u{a0}b".into()),
            Token::Symbol("[a".into()),
            Token::Symbol("<b]".into()),
        ];
        let actual: Vec<_> = tokens.into_iter().map(|token| token.token).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn lex_global_var_with_brackets() {
        let tokens = lex("?*partial-OR2-gwhip[10]-salience-1*", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(
            matches!(tokens[0].token, Token::GlobalVar(ref s) if s == "partial-OR2-gwhip[10]-salience-1")
        );
    }

    #[test]
    fn lex_single_var() {
        let tokens = lex("?name", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::SingleVar(ref s) if s == "name"));
    }

    #[test]
    fn lex_multi_var() {
        let tokens = lex("$?rest", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::MultiVar(ref s) if s == "rest"));
    }

    #[test]
    fn lex_global_var() {
        let tokens = lex("?*global*", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::GlobalVar(ref s) if s == "global"));
    }

    #[test]
    fn lex_global_var_module_qualified() {
        let tokens = lex("?*CONFIG::threshold*", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(
            tokens[0].token,
            Token::GlobalVar(ref s) if s == "CONFIG::threshold"
        ));
    }

    #[test]
    fn lex_connectives() {
        let tokens = lex("& | ~ : =", file()).unwrap();
        assert_eq!(tokens.len(), 5);
        assert!(matches!(tokens[0].token, Token::Ampersand));
        assert!(matches!(tokens[1].token, Token::Pipe));
        assert!(matches!(tokens[2].token, Token::Tilde));
        assert!(matches!(tokens[3].token, Token::Colon));
        assert!(matches!(tokens[4].token, Token::Equals));
    }

    #[test]
    fn lex_left_arrow() {
        let tokens = lex("<-", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::LeftArrow));
    }

    #[test]
    fn lex_variable_compact_assign_sequence() {
        let tokens = lex("?w<-(foo)", file()).unwrap();
        assert_eq!(tokens.len(), 5);
        assert!(matches!(tokens[0].token, Token::SingleVar(ref s) if s == "w"));
        assert!(matches!(tokens[1].token, Token::LeftArrow));
        assert!(matches!(tokens[2].token, Token::LeftParen));
        assert!(matches!(tokens[3].token, Token::Symbol(ref s) if s == "foo"));
        assert!(matches!(tokens[4].token, Token::RightParen));
    }

    #[test]
    fn lex_clips_rule() {
        let source = r#"(defrule my-rule (person (name "John") (age ?a)) =>)"#;
        let tokens = lex(source, file()).unwrap();
        assert_eq!(tokens.len(), 16);
        assert!(matches!(tokens[0].token, Token::LeftParen));
        assert!(matches!(tokens[1].token, Token::Symbol(ref s) if s == "defrule"));
        assert!(matches!(tokens[2].token, Token::Symbol(ref s) if s == "my-rule"));
        assert!(matches!(tokens[3].token, Token::LeftParen));
        assert!(matches!(tokens[4].token, Token::Symbol(ref s) if s == "person"));
        assert!(matches!(tokens[5].token, Token::LeftParen));
        assert!(matches!(tokens[6].token, Token::Symbol(ref s) if s == "name"));
        assert!(matches!(tokens[7].token, Token::String(ref s) if s == "John"));
        assert!(matches!(tokens[8].token, Token::RightParen));
        assert!(matches!(tokens[9].token, Token::LeftParen));
        assert!(matches!(tokens[10].token, Token::Symbol(ref s) if s == "age"));
        assert!(matches!(tokens[11].token, Token::SingleVar(ref s) if s == "a"));
        assert!(matches!(tokens[12].token, Token::RightParen));
        assert!(matches!(tokens[13].token, Token::RightParen));
        assert!(matches!(tokens[14].token, Token::Symbol(ref s) if s == "=>"));
        assert!(matches!(tokens[15].token, Token::RightParen));
    }

    #[test]
    fn lex_mixed_symbols_and_operators() {
        let tokens = lex("+ - foo bar", file()).unwrap();
        assert_eq!(tokens.len(), 4);
        assert!(matches!(tokens[0].token, Token::Symbol(ref s) if s == "+"));
        assert!(matches!(tokens[1].token, Token::Symbol(ref s) if s == "-"));
        assert!(matches!(tokens[2].token, Token::Symbol(ref s) if s == "foo"));
        assert!(matches!(tokens[3].token, Token::Symbol(ref s) if s == "bar"));
    }

    #[test]
    fn lex_span_tracking() {
        let tokens = lex("(a)", file()).unwrap();
        assert_eq!(tokens.len(), 3);
        assert_eq!(tokens[0].span.start.line, 1);
        assert_eq!(tokens[0].span.start.column, 1);
        assert_eq!(tokens[1].span.start.line, 1);
        assert_eq!(tokens[1].span.start.column, 2);
        assert_eq!(tokens[2].span.start.line, 1);
        assert_eq!(tokens[2].span.start.column, 3);
    }

    #[test]
    fn lex_multiline_span_tracking() {
        let tokens = lex("(\na\n)", file()).unwrap();
        assert_eq!(tokens.len(), 3);
        assert_eq!(tokens[0].span.start.line, 1);
        assert_eq!(tokens[0].span.start.column, 1);
        assert_eq!(tokens[1].span.start.line, 2);
        assert_eq!(tokens[1].span.start.column, 1);
        assert_eq!(tokens[2].span.start.line, 3);
        assert_eq!(tokens[2].span.start.column, 1);
    }

    #[test]
    fn lex_equals_followed_by_close_paren() {
        let tokens = lex("= )", file()).unwrap();
        assert_eq!(tokens.len(), 2);
        assert!(matches!(tokens[0].token, Token::Equals));
        assert!(matches!(tokens[1].token, Token::RightParen));
    }

    #[test]
    fn lex_arrow_symbol() {
        let tokens = lex("=>", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::Symbol(ref s) if s == "=>"));
    }

    #[test]
    fn lex_module_qualified_symbol() {
        let tokens = lex("SENSOR::reading", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::Symbol(ref s) if s == "SENSOR::reading"));
    }

    #[test]
    fn lex_module_qualified_symbol_in_parens() {
        let tokens = lex("(SENSOR::reading)", file()).unwrap();
        assert_eq!(tokens.len(), 3);
        assert!(matches!(tokens[0].token, Token::LeftParen));
        assert!(matches!(tokens[1].token, Token::Symbol(ref s) if s == "SENSOR::reading"));
        assert!(matches!(tokens[2].token, Token::RightParen));
    }

    #[test]
    fn lex_module_qualified_main() {
        let tokens = lex("MAIN::person", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert!(matches!(tokens[0].token, Token::Symbol(ref s) if s == "MAIN::person"));
    }

    #[test]
    fn lex_single_colon_not_qualified() {
        // Single colon between symbols still produces separate tokens
        let tokens = lex("foo:bar", file()).unwrap();
        assert_eq!(tokens.len(), 3);
        assert!(matches!(tokens[0].token, Token::Symbol(ref s) if s == "foo"));
        assert!(matches!(tokens[1].token, Token::Colon));
        assert!(matches!(tokens[2].token, Token::Symbol(ref s) if s == "bar"));
    }

    #[test]
    fn lex_double_colon_no_following_symbol() {
        // `FOO::` followed by a space should NOT form a qualified name
        // (no symbol char immediately after the second colon)
        let tokens = lex("FOO:: bar", file()).unwrap();
        // Should be: Symbol("FOO"), Colon, Colon, Symbol("bar")
        assert_eq!(tokens.len(), 4);
        assert!(matches!(tokens[0].token, Token::Symbol(ref s) if s == "FOO"));
        assert!(matches!(tokens[1].token, Token::Colon));
        assert!(matches!(tokens[2].token, Token::Colon));
        assert!(matches!(tokens[3].token, Token::Symbol(ref s) if s == "bar"));
    }

    #[test]
    fn lex_module_qualified_in_function_call() {
        let tokens = lex("(MATH::add 1 2)", file()).unwrap();
        assert_eq!(tokens.len(), 5);
        assert!(matches!(tokens[1].token, Token::Symbol(ref s) if s == "MATH::add"));
    }

    #[test]
    fn lex_module_qualified_preserves_span() {
        // "SENSOR::reading" is 15 characters; start col=1, end col=16
        let tokens = lex("SENSOR::reading", file()).unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].span.start.column, 1);
        assert_eq!(tokens[0].span.end.column, 16);
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    fn file() -> FileId {
        FileId(0)
    }

    /// Generate valid CLIPS-like token strings.
    fn clips_token() -> impl Strategy<Value = String> {
        prop_oneof![
            // Integers
            (0i64..=9999).prop_map(|n| n.to_string()),
            // Negative integers
            (1i64..=9999).prop_map(|n| format!("-{n}")),
            // Floats
            (0i64..=999, 0i64..=99).prop_map(|(a, b)| format!("{a}.{b:02}")),
            // Simple symbols (alphabetic)
            "[a-z][a-z0-9_-]{0,10}".prop_map(|s| s),
            // String literals
            "[a-zA-Z0-9 ]{0,20}".prop_map(|s| format!("\"{s}\"")),
            // Variables
            "[a-z][a-z0-9]{0,5}".prop_map(|s| format!("?{s}")),
            // Multi-field variables
            "[a-z][a-z0-9]{0,5}".prop_map(|s| format!("$?{s}")),
            // Parentheses
            Just("(".to_string()),
            Just(")".to_string()),
            // Connectives
            Just("&".to_string()),
            Just("|".to_string()),
            Just("~".to_string()),
        ]
    }

    proptest! {
        /// The lexer should never panic on arbitrary ASCII input.
        #[test]
        fn lex_never_panics(s in "[\\x20-\\x7e]{0,100}") {
            // It's fine to get errors, but it should not panic
            let _ = lex(&s, file());
        }

        /// Token spans should be non-overlapping and ordered by start offset.
        #[test]
        fn lex_spans_are_ordered_and_non_overlapping(s in "[\\x20-\\x7e]{0,100}") {
            if let Ok(tokens) = lex(&s, file()) {
                for pair in tokens.windows(2) {
                    prop_assert!(
                        pair[0].span.end.offset <= pair[1].span.start.offset,
                        "Token spans overlap or are out of order: {:?} and {:?}",
                        pair[0], pair[1]
                    );
                }
            }
        }

        /// Token spans should stay within the source string bounds.
        #[test]
        fn lex_spans_within_source_bounds(s in "[\\x20-\\x7e]{0,100}") {
            if let Ok(tokens) = lex(&s, file()) {
                for token in &tokens {
                    prop_assert!(
                        token.span.start.offset <= s.len(),
                        "Token start offset {} exceeds source length {}",
                        token.span.start.offset, s.len()
                    );
                    prop_assert!(
                        token.span.end.offset <= s.len(),
                        "Token end offset {} exceeds source length {}",
                        token.span.end.offset, s.len()
                    );
                }
            }
        }

        /// Sequences of valid tokens separated by spaces should lex without errors.
        #[test]
        fn lex_valid_tokens_no_errors(
            tokens in proptest::collection::vec(clips_token(), 0..10)
        ) {
            let source = tokens.join(" ");
            let result = lex(&source, file());
            prop_assert!(
                result.is_ok(),
                "Expected successful lex for {:?}, got errors: {:?}",
                source, result.unwrap_err()
            );
        }

        /// Lexing an integer always produces an Integer token.
        #[test]
        fn lex_integer_roundtrip(n in -99999i64..=99999) {
            let source = n.to_string();
            let result = lex(&source, file());
            prop_assert!(result.is_ok());
            let tokens = result.unwrap();
            prop_assert_eq!(tokens.len(), 1);
            match &tokens[0].token {
                Token::Integer(v) => prop_assert_eq!(*v, n),
                other => prop_assert!(false, "Expected Integer, got {:?}", other),
            }
        }

        /// Lexing a quoted string always produces a String token with the original content.
        #[test]
        fn lex_string_roundtrip(s in "[a-zA-Z0-9 ]{0,30}") {
            let source = format!("\"{s}\"");
            let result = lex(&source, file());
            prop_assert!(result.is_ok());
            let tokens = result.unwrap();
            prop_assert_eq!(tokens.len(), 1);
            match &tokens[0].token {
                Token::String(v) => prop_assert_eq!(v, &s),
                other => prop_assert!(false, "Expected String, got {:?}", other),
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
