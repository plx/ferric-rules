//! Parse error types with source location information.

use crate::span::Span;
use std::fmt;

/// Maximum number of syntax errors reported for one source. The first one past
/// it is replaced by a final [`ParseErrorKind::ErrorLimitExceeded`] error.
pub const MAX_SYNTAX_ERRORS: usize = 1_000;

pub(crate) fn error_limit_message(limit: usize) -> String {
    format!("too many syntax errors; stopped after {limit}")
}

fn error_fields(
    message: impl Into<String>,
    span: Span,
    kind: ParseErrorKind,
) -> (String, Span, ParseErrorKind) {
    (message.into(), span, kind)
}

fn display_error(f: &mut fmt::Formatter<'_>, span: Span, message: &str) -> fmt::Result {
    write!(f, "{}:{}: {}", span.start.line, span.start.column, message)
}

macro_rules! define_diagnostic_error {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        pub struct $name {
            /// Human-readable error message.
            pub message: String,
            /// Location of the error in source code.
            pub span: Span,
            /// Category of error for programmatic handling.
            pub kind: ParseErrorKind,
        }

        impl $name {
            /// Creates a new error with location information.
            #[must_use]
            pub fn new(message: impl Into<String>, span: Span, kind: ParseErrorKind) -> Self {
                let (message, span, kind) = error_fields(message, span, kind);
                Self {
                    message,
                    span,
                    kind,
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                display_error(f, self.span, &self.message)
            }
        }

        impl std::error::Error for $name {}
    };
}

define_diagnostic_error!(
    /// A parse error with location information.
    ParseError
);

/// Categories of parse errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ParseErrorKind {
    /// Encountered a character that is not valid in any token.
    UnexpectedCharacter,
    /// String literal was not closed before end of input.
    UnterminatedString,
    /// Formerly: a number literal could not be parsed.
    ///
    /// Since #404 the lexer follows CLIPS 6.30: malformed number-like lexemes
    /// are SYMBOLs and out-of-range integers saturate, so this kind is no
    /// longer produced. It remains only for API and serialization
    /// compatibility.
    InvalidNumber,
    /// Token appeared where it was not expected.
    UnexpectedToken,
    /// Opening parenthesis was not closed.
    UnclosedParen,
    /// Closing parenthesis without matching opening parenthesis.
    UnexpectedCloseParen,
    /// S-expression list nesting exceeded the supported safety limit.
    NestingDepthExceeded,
    /// The source has more tokens than [`MAX_SOURCE_TOKENS`]. The rest of it
    /// was not read, and this is the last error.
    ///
    /// [`MAX_SOURCE_TOKENS`]: crate::MAX_SOURCE_TOKENS
    TokenLimitExceeded,
    /// The source has more syntax errors than [`MAX_SYNTAX_ERRORS`]. The rest
    /// of it was not checked, and this is the last error.
    ErrorLimitExceeded,
}

define_diagnostic_error!(
    /// A lexical error encountered during tokenization.
    LexError
);

impl From<LexError> for ParseError {
    fn from(value: LexError) -> Self {
        Self {
            message: value.message,
            span: value.span,
            kind: value.kind,
        }
    }
}
