//! # Ferric Parser
//!
//! Lexer, S-expression parser, and AST for CLIPS-compatible rule syntax.
//!
//! This crate provides a two-stage parser:
//! - **Stage 1**: Lexical analysis and S-expression parsing
//! - **Stage 2**: Typed construct interpretation and semantic validation for
//!   `deftemplate`, `defrule`, `deffacts`, `deffunction`, `defglobal`,
//!   `defmodule`, `defgeneric`, and `defmethod`
//!
//! This crate is not intended for direct use by end-users; prefer the
//! `ferric-rules` facade crate instead.
//!
//! ## Parser API
//!
//! Stage 1 exposes `parse_sexprs(...) -> ParseResult { exprs, errors, .. }`.
//! Lex errors short-circuit into parse errors (no partial token-stream parse
//! attempt). Stage 2 construct interpretation consumes `ParseResult` directly.
//!
//! # Examples
//!
//! ```
//! use ferric_rules_parser::{parse_sexprs, FileId};
//!
//! let file_id = FileId(0);
//! let result = parse_sexprs("(defrule my-rule (fact ?x) => (assert (result ?x)))", file_id);
//!
//! if result.errors.is_empty() {
//!     println!("Parsed {} expressions", result.exprs.len());
//! } else {
//!     for error in &result.errors {
//!         eprintln!("Error: {}", error);
//!     }
//! }
//! ```

pub mod error;
pub mod lexer;
pub mod numeric_scanner;
pub mod qualified_name;
pub mod sexpr;
pub mod span;
pub mod stage2;

// Re-export commonly used types for convenience
pub use error::{LexError, ParseError, ParseErrorKind, MAX_SYNTAX_ERRORS};
pub use lexer::{lex, SpannedToken, Token, MAX_SOURCE_TOKENS};
pub use qualified_name::{parse_qualified_name, QualifiedName};
pub use sexpr::{
    parse_first_sexpr, parse_sexprs, parse_sexprs_at, Atom, Connective, ParseResult, SExpr,
    MAX_SEXPR_NESTING_DEPTH,
};
pub use span::{FileId, Position, Span};
pub use stage2::{
    asserted_relation, field_loop_name, interpret_action_expr, interpret_action_expr_before,
    interpret_action_expr_with, interpret_action_exprs, interpret_asserted_fields,
    interpret_construct_before, interpret_constructs, interpret_constructs_with, Action,
    ActionExpr, AllowedValueSet, Cardinality, Constraint, Construct, DefaultValue, FactBody,
    FactSlotValue, FactValue, FactsConstruct, FunctionCall, FunctionConstruct, GenericConstruct,
    GlobalConstruct, GlobalDefinition, ImportSpec, InterpretError, InterpretErrorKind,
    InterpretResult, InterpreterConfig, LiteralKind, LiteralValue, MethodConstruct,
    MethodParameter, ModuleConstruct, ModuleSpec, NumericBound, NumericRange, OrderedFactBody,
    OrderedPattern, Pattern, QueryBinding, RuleConstruct, SlotConstraint, SlotConstraints,
    SlotDefinition, SlotType, SlotValueType, TemplateConstruct, TemplateFactBody, TemplatePattern,
    Templates, UNNAMED_FIELD,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_test_parse_integration() {
        let source = "(defrule test (person ?x) => (printout t ?x crlf))";
        let result = parse_sexprs(source, FileId(0));
        assert!(result.errors.is_empty());
        assert_eq!(result.exprs.len(), 1);

        // Verify it's a list
        let list = result.exprs[0].as_list().expect("expected list");
        assert!(!list.is_empty());

        // Verify first element is 'defrule'
        assert_eq!(list[0].as_symbol(), Some("defrule"));
    }

    #[test]
    fn smoke_test_lex_integration() {
        let source = "(a b c)";
        let tokens = lex(source, FileId(0)).expect("lex failed");
        assert_eq!(tokens.len(), 5); // ( a b c )
    }
}
