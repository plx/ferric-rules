//! Stage 2: Construct AST and semantic interpretation.
//!
//! Stage 2 transforms the S-expression trees produced by Stage 1 into typed
//! construct representations for `deftemplate`, `defrule`, `deffacts`,
//! `deffunction`, `defglobal`, `defmodule`, `defgeneric`, and `defmethod`:
//! patterns, constraints, actions, slot definitions, and fact bodies.
//! Source spans are preserved through the transformation for diagnostics.

use crate::sexpr::{nesting_depth_message, Atom, Connective, SExpr};
use crate::span::Span;
use std::collections::HashSet;
use std::fmt;

mod conditional_elements;
mod read_part;
mod rule_declarations;
mod slot_attributes;

pub use read_part::{interpret_action_expr_before, interpret_construct_before};

// ============================================================================
// Pattern types for rule LHS
// ============================================================================

/// A pattern in a rule's LHS.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Pattern {
    /// Ordered fact pattern: `(relation constraint ...)`
    Ordered(OrderedPattern),
    /// Template fact pattern: `(template (slot-name constraint) ...)`
    Template(TemplatePattern),
    /// Conjunction CE: `(and <pattern> <pattern> ...)`
    And(Vec<Pattern>, Span),
    /// Negation CE: `(not <pattern>)`
    Not(Box<Pattern>, Span),
    /// Test CE: `(test <expression>)` -- kept as a raw `SExpr` for the runtime to translate
    Test(SExpr, Span),
    /// Exists CE: `(exists <pattern> ...)`
    Exists(Vec<Pattern>, Span),
    /// Forall CE: `(forall <condition> <then-clause>...)`
    Forall(Vec<Pattern>, Span),
    /// Logical CE: `(logical <pattern> ...)` — truth maintenance wrapper
    Logical(Vec<Pattern>, Span),
    /// Disjunction CE: `(or <pattern> <pattern> ...)`
    Or(Vec<Pattern>, Span),
    /// Assigned fact pattern: `?var <- <ordered-or-template-pattern>`
    Assigned {
        variable: String,
        pattern: Box<Pattern>,
        span: Span,
    },
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OrderedPattern {
    pub relation: String,
    pub constraints: Vec<Constraint>,
    pub span: Span,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TemplatePattern {
    pub template: String,
    pub slot_constraints: Vec<SlotConstraint>,
    pub span: Span,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SlotConstraint {
    pub slot_name: String,
    pub constraints: Vec<Constraint>,
    pub span: Span,
}

// ============================================================================
// Constraint types
// ============================================================================

/// A constraint on a pattern field or slot.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Constraint {
    /// Literal value
    Literal(LiteralValue),
    /// Single-field variable: `?x`
    Variable(String, Span),
    /// Multi-field variable: `$?x`
    MultiVariable(String, Span),
    /// Wildcard: `?` (matches any single value)
    Wildcard(Span),
    /// Multi-field wildcard: `$?` (matches zero or more values)
    MultiWildcard(Span),
    /// Predicate constraint: `:(<expr>)`
    Predicate(SExpr, Span),
    /// Return-value constraint: `=(<expr>)`
    ReturnValue(SExpr, Span),
    /// Negation: `~<constraint>`
    Not(Box<Constraint>, Span),
    /// Conjunction: `<constraint>&<constraint>`
    And(Vec<Constraint>, Span),
    /// Disjunction: `<constraint>|<constraint>`
    Or(Vec<Constraint>, Span),
}

/// A literal value in a pattern or fact body.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LiteralValue {
    pub value: LiteralKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum LiteralKind {
    Integer(i64),
    Float(f64),
    String(String),
    Symbol(String),
    /// Instance name, stored without brackets.
    InstanceName(String),
}

// ============================================================================
// Action types for rule RHS
// ============================================================================

/// An action in a rule's RHS. A constant or variable is read as the operand of a
/// `progn` call, which evaluates it and nothing else.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Action {
    pub call: FunctionCall,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FunctionCall {
    pub name: String,
    pub args: Vec<ActionExpr>,
    pub span: Span,
}

const FACT_SLOT_REF_FN: &str = "__fact_slot_ref";

impl FunctionCall {
    /// The member and the slot, if this call stands for `?member:slot`.
    fn slot_reference(&self) -> Option<(&str, &str)> {
        match self.args.as_slice() {
            [ActionExpr::Variable(member, _), ActionExpr::Literal(slot)]
                if self.name == FACT_SLOT_REF_FN =>
            {
                match &slot.value {
                    LiteralKind::Symbol(slot) => Some((member, slot)),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// A fact-query member and its source-ordered template restriction expressions.
///
/// Symbol literals name declarations resolved when the containing construct is
/// loaded. Other expressions produce a template symbol or a nonempty multifield
/// of template symbols when the query runs. Alternatives retain duplicates.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct QueryBinding {
    pub variable: String,
    pub restrictions: Vec<ActionExpr>,
    /// The entire `(?variable restriction ...)` binding specification.
    pub span: Span,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ActionExpr {
    Literal(LiteralValue),
    Variable(String, Span),
    GlobalVariable(String, Span),
    FunctionCall(FunctionCall),
    /// CLIPS `(if <condition> then <action>* [else <action>*])` form.
    ///
    /// `else_actions` is empty only without an `else`. One that has no actions
    /// is read as `else (progn)`.
    If {
        condition: Box<ActionExpr>,
        then_actions: Vec<ActionExpr>,
        else_actions: Vec<ActionExpr>,
        span: Span,
    },
    /// CLIPS `(while <condition> do <action>*)` loop form.
    While {
        condition: Box<ActionExpr>,
        body: Vec<ActionExpr>,
        span: Span,
    },
    /// CLIPS `(loop-for-count (?var <start> <end>) do <action>*)` loop form.
    ///
    /// If `var_name` is `None`, no variable is bound (anonymous counter).
    LoopForCount {
        var_name: Option<String>,
        start: Box<ActionExpr>,
        end: Box<ActionExpr>,
        body: Vec<ActionExpr>,
        span: Span,
    },
    /// CLIPS `(progn$ (?var <multifield-expr>) <action>*)` /
    /// `(progn$ <multifield-expr> <action>*)` /
    /// `(foreach ?var <multifield-expr> <action>*)` form.
    ///
    /// Iterates over each element of a multifield value, binding `var_name`
    /// to each element and `<var_name>-index` to the 1-based iteration index.
    /// The form without a variable has [`UNNAMED_FIELD`] as its `var_name`.
    Progn {
        var_name: String,
        list_expr: Box<ActionExpr>,
        body: Vec<ActionExpr>,
        span: Span,
        /// Whether the source says `foreach`, for diagnostics (see
        /// [`field_loop_name`]). It has no other meaning, and a snapshot does
        /// not contain it.
        #[cfg_attr(feature = "serde", serde(skip))]
        foreach: bool,
    },
    /// CLIPS fact-query macro forms:
    /// - `(do-for-fact ((?v tmpl)) <query> <action>*)`
    /// - `(do-for-all-facts ((?v tmpl)) <query> <action>*)`
    /// - `(delayed-do-for-all-facts ((?v tmpl)) <query> <action>*)`
    /// - `(any-factp ((?v tmpl)) <query>)` — no body
    /// - `(find-fact ((?v tmpl)) <query>)` — no body
    /// - `(find-all-facts ((?v tmpl)) <query>)` — no body
    ///
    /// `name` is the macro name. Each binding declares a member and one or more
    /// template restriction expressions, evaluated before candidate traversal.
    /// `query` is the filter expression. `body` holds body actions (empty for
    /// `any-factp`, `find-fact`, and `find-all-facts`).
    QueryAction {
        /// The specific macro name (e.g. `"do-for-fact"`).
        name: String,
        /// Member bindings in source order.
        bindings: Vec<QueryBinding>,
        /// Query expression evaluated against each candidate fact.
        query: Box<ActionExpr>,
        /// Body actions executed for matching facts (empty for query-only forms).
        body: Vec<ActionExpr>,
        span: Span,
    },
    /// CLIPS `(switch <expr> (case <value> then <action>*) ... [(default <action>*)])` form.
    Switch {
        expr: Box<ActionExpr>,
        cases: Vec<(ActionExpr, Vec<ActionExpr>)>,
        default: Option<Vec<ActionExpr>>,
        span: Span,
    },
}

/// The `var_name` of a `progn$` without a loop variable: a name that no source
/// text can refer to or bind. It is not an `Option`, which would change what
/// snapshots of such loops contain.
pub const UNNAMED_FIELD: &str = " ";

/// A method that pushes an expression's direct subexpressions onto a stack, by
/// shared or by mutable reference.
macro_rules! push_children {
    ($(#[$documentation:meta])* $name:ident $(, $mutable:tt)?) => {
        $(#[$documentation])*
        pub fn $name<'a>(&'a $($mutable)? self, pending: &mut Vec<&'a $($mutable)? ActionExpr>) {
            match self {
                ActionExpr::FunctionCall(FunctionCall { args, .. }) => pending.extend(args),
                ActionExpr::If {
                    condition,
                    then_actions,
                    else_actions,
                    ..
                } => {
                    pending.push(condition);
                    pending.extend(then_actions);
                    pending.extend(else_actions);
                }
                ActionExpr::While {
                    condition, body, ..
                } => {
                    pending.push(condition);
                    pending.extend(body);
                }
                ActionExpr::LoopForCount {
                    start, end, body, ..
                } => {
                    pending.push(start);
                    pending.push(end);
                    pending.extend(body);
                }
                ActionExpr::Progn {
                    list_expr, body, ..
                } => {
                    pending.push(list_expr);
                    pending.extend(body);
                }
                ActionExpr::QueryAction {
                    bindings,
                    query,
                    body,
                    ..
                } => {
                    for QueryBinding { restrictions, .. } in bindings {
                        pending.extend(restrictions);
                    }
                    pending.push(query);
                    pending.extend(body);
                }
                ActionExpr::Switch {
                    expr,
                    cases,
                    default,
                    ..
                } => {
                    pending.push(expr);
                    for (value, actions) in cases {
                        pending.push(value);
                        pending.extend(actions);
                    }
                    if let Some(actions) = default {
                        pending.extend(actions);
                    }
                }
                ActionExpr::Literal(..)
                | ActionExpr::Variable(..)
                | ActionExpr::GlobalVariable(..) => {}
            }
        }
    };
}

/// The name of the function that an [`ActionExpr::Progn`] calls.
#[must_use]
pub const fn field_loop_name(foreach: bool) -> &'static str {
    if foreach {
        "foreach"
    } else {
        "progn$"
    }
}

impl ActionExpr {
    push_children! {
        /// Push this expression's direct subexpressions onto `pending`, for an
        /// iterative walk of the tree.
        push_children
    }

    push_children! {
        /// [`Self::push_children`], to change the subexpressions.
        push_children_mut, mut
    }
}

// ============================================================================
// Slot definition types for deftemplate
// ============================================================================

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SlotDefinition {
    pub name: String,
    pub slot_type: SlotType,
    /// Canonical primitive type union; None means unconstrained.
    pub allowed_types: Option<Vec<SlotValueType>>,
    pub constraints: SlotConstraints,
    pub default: Option<DefaultValue>,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SlotType {
    Single,
    Multi,
}

/// Primitive value kinds accepted by a template slot's `(type ...)` attribute.
/// Ordering also matches CLIPS' derived-default preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SlotValueType {
    Symbol,
    String,
    Integer,
    Float,
    InstanceName,
    FactAddress,
    ExternalAddress,
}

/// Additional constraints applied to individual fields and multislot lengths.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SlotConstraints {
    /// Canonical kind order, preserving source value order within each kind.
    /// Missing kinds are unrestricted; an empty entry forbids that kind.
    pub allowed_values: Vec<AllowedValueSet>,
    pub range: Option<NumericRange>,
    pub cardinality: Option<Cardinality>,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AllowedValueSet {
    pub kind: SlotValueType,
    pub values: Vec<LiteralValue>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum NumericBound {
    Integer(i64),
    Float(f64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NumericRange {
    /// None represents the corresponding unbounded ?VARIABLE endpoint.
    pub min: Option<NumericBound>,
    pub max: Option<NumericBound>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Cardinality {
    pub min: u64,
    pub max: Option<u64>,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum DefaultValue {
    /// `(default ?NONE)` - field is required
    None,
    /// `(default ?DERIVE)` - system derives default
    Derive,
    /// `(default <value>)`
    Value(LiteralValue),
    /// All literal fields of an explicit multifield default, including empty.
    Values(Vec<LiteralValue>),
    /// Evaluate expressions once, when the template is registered. Those of a
    /// single-field slot may be too many or none, or return a multifield, which the
    /// loader rejects.
    Expressions(Vec<ActionExpr>),
    /// Evaluate expressions whenever this slot is omitted from an assertion. They
    /// are checked like [`Self::Expressions`].
    Dynamic(Vec<ActionExpr>),
}

// ============================================================================
// Fact body types for deffacts
// ============================================================================

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FactBody {
    Ordered(OrderedFactBody),
    Template(TemplateFactBody),
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OrderedFactBody {
    pub relation: String,
    pub values: Vec<FactValue>,
    pub span: Span,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TemplateFactBody {
    pub template: String,
    pub slot_values: Vec<FactSlotValue>,
    pub span: Span,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FactSlotValue {
    pub name: String,
    /// Every supplied field, in order. Empty is valid for a multislot.
    pub values: Vec<FactValue>,
    /// The complete list as an ordered-fact expression, when valid. The loader
    /// resolves whether this list denotes a template slot or an expression;
    /// slot names such as `if` need not form valid expression syntax.
    pub ordered_expression: Option<Box<ActionExpr>>,
    pub span: Span,
}

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum FactValue {
    Literal(LiteralValue),
    Variable(String, Span),
    GlobalVariable(String, Span),
    /// Empty multifield value — represents `(slot-name)` with no values.
    EmptyMultifield(Span),
    /// An expression evaluated when the fact is asserted, including on reset.
    Expression(Box<ActionExpr>),
}

// ============================================================================
// Construct types
// ============================================================================

/// A top-level construct produced by Stage 2 interpretation.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Construct {
    Rule(RuleConstruct),
    Template(TemplateConstruct),
    Facts(FactsConstruct),
    Function(FunctionConstruct),
    Global(GlobalConstruct),
    Module(ModuleConstruct),
    Generic(GenericConstruct),
    Method(MethodConstruct),
}

/// Interpreted `(defrule ...)`.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RuleConstruct {
    pub name: String,
    pub span: Span,
    /// Optional doc comment string.
    pub comment: Option<String>,
    /// Literal or resolved salience (defaults to 0).
    pub salience: i32,
    /// A non-integer-literal salience expression, evaluated once at definition.
    pub salience_expression: Option<ActionExpr>,
    /// Whether a new activation automatically focuses the rule's module.
    pub auto_focus: bool,
    /// LHS patterns (typed).
    pub patterns: Vec<Pattern>,
    /// RHS actions (typed).
    pub actions: Vec<Action>,
}

/// Interpreted `(deftemplate ...)`.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TemplateConstruct {
    pub name: String,
    pub span: Span,
    pub comment: Option<String>,
    /// Slot definitions (typed).
    pub slots: Vec<SlotDefinition>,
}

/// Interpreted `(deffacts ...)`.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FactsConstruct {
    pub name: String,
    pub span: Span,
    pub comment: Option<String>,
    /// Fact bodies (typed).
    pub facts: Vec<FactBody>,
}

/// Interpreted `(deffunction ...)`.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FunctionConstruct {
    /// Function name.
    pub name: String,
    /// Source span of the entire construct.
    pub span: Span,
    /// Optional doc comment.
    pub comment: Option<String>,
    /// Regular parameters (e.g., `?x`, `?y`).  Names do not include the `?` prefix.
    pub parameters: Vec<String>,
    /// Optional wildcard parameter (e.g., `$?rest`).  Name does not include the `$?` prefix.
    pub wildcard_parameter: Option<String>,
    /// Function body expressions (one or more).
    pub body: Vec<ActionExpr>,
}

/// A single global variable definition.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GlobalDefinition {
    /// Global variable name (without `?*` and `*` delimiters).
    pub name: String,
    /// Source span of this definition (the `?*name*` token).
    pub span: Span,
    /// Initial value expression.
    pub value: ActionExpr,
}

/// Interpreted `(defglobal ...)`.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GlobalConstruct {
    /// Source span of the entire construct.
    pub span: Span,
    /// The global definitions.
    pub globals: Vec<GlobalDefinition>,
}

/// A module import/export specification.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ModuleSpec {
    /// Export/import everything (`?ALL`).
    All,
    /// Export/import nothing (`?NONE`).
    None,
    /// Export/import specific constructs of a given type.
    /// e.g., `(export deftemplate reading sensor)` →
    /// `construct_type` = `"deftemplate"`, `names` = `["reading", "sensor"]`
    Specific {
        /// The construct type keyword (e.g., `"deftemplate"`).
        construct_type: String,
        /// The specific construct names.
        names: Vec<String>,
    },
}

/// An import declaration within a defmodule.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ImportSpec {
    /// The module to import from.
    pub module_name: String,
    /// What to import.
    pub spec: ModuleSpec,
    /// Source span.
    pub span: Span,
}

/// Interpreted `(defmodule ...)`.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ModuleConstruct {
    /// Module name.
    pub name: String,
    /// Source span of the entire construct.
    pub span: Span,
    /// Optional doc comment.
    pub comment: Option<String>,
    /// Export specifications.
    pub exports: Vec<ModuleSpec>,
    /// Where each of the `exports` is.
    pub export_spans: Vec<Span>,
    /// Import specifications.
    pub imports: Vec<ImportSpec>,
}

/// Interpreted `(defgeneric ...)`.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GenericConstruct {
    /// Generic function name.
    pub name: String,
    /// Source span.
    pub span: Span,
    /// Optional doc comment.
    pub comment: Option<String>,
}

/// A method parameter with optional type restriction.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MethodParameter {
    /// Parameter name (without `?` prefix).
    pub name: String,
    /// Type restrictions (e.g., `["INTEGER"]`, `["INTEGER", "FLOAT"]`), empty = any type.
    pub type_restrictions: Vec<String>,
    /// Optional expression evaluated to determine whether this method applies.
    pub query: Option<ActionExpr>,
    /// Source span of this parameter.
    pub span: Span,
}

/// Interpreted `(defmethod ...)`.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MethodConstruct {
    /// The generic function name this method belongs to.
    pub name: String,
    /// Source span.
    pub span: Span,
    /// Optional method index, at least 1.
    pub index: Option<i32>,
    /// Optional doc comment.
    pub comment: Option<String>,
    /// Regular parameters with optional type restrictions.
    pub parameters: Vec<MethodParameter>,
    /// Optional wildcard parameter name (without `$?` prefix).
    pub wildcard_parameter: Option<String>,
    /// Type restrictions applied to each argument consumed by the wildcard.
    pub wildcard_type_restrictions: Vec<String>,
    /// Optional query evaluated with the flattened wildcard binding.
    pub wildcard_query: Option<ActionExpr>,
    /// Method body expressions.
    pub body: Vec<ActionExpr>,
}

/// Configuration for Stage 2 interpretation.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InterpreterConfig {
    /// If true, stop on first error. If false, collect all errors.
    pub strict: bool,
}

/// Error during Stage 2 construct interpretation.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InterpretError {
    pub message: String,
    pub span: Span,
    pub kind: InterpretErrorKind,
    pub suggestions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum InterpretErrorKind {
    /// Expected a construct (top-level list), got something else.
    ExpectedConstruct,
    /// Empty construct (e.g., `()`).
    EmptyConstruct,
    /// Expected a keyword like defrule/deftemplate, got something else.
    ExpectedKeyword,
    /// Unknown construct keyword.
    UnknownConstruct,
    /// Missing required element (e.g., rule name, => separator).
    MissingElement,
    /// Invalid construct structure.
    InvalidStructure,
    /// S-expression list nesting exceeded the shared parser safety limit.
    NestingDepthExceeded,
    /// The name of a conditional element, or `object`, names a relation or a
    /// deftemplate.
    ReservedName,
    /// The first item of a call is no symbol, or there is none.
    FunctionName,
    /// A constant, variable or call is missing where an operand must be one.
    ExpectedExpression,
    /// Two members of a fact query have the same name.
    DuplicateQueryMember,
}

impl InterpretError {
    /// Creates an error for expecting a specific element.
    pub fn expected(what: &str, span: Span) -> Self {
        Self::expected_with_kind(what, span, InterpretErrorKind::InvalidStructure)
    }

    /// Creates an error for expecting a top-level construct.
    pub fn expected_construct(what: &str, span: Span) -> Self {
        Self::expected_with_kind(what, span, InterpretErrorKind::ExpectedConstruct)
    }

    fn expected_with_kind(what: &str, span: Span, kind: InterpretErrorKind) -> Self {
        Self {
            message: format!("expected {what}"),
            span,
            kind,
            suggestions: Vec::new(),
        }
    }

    /// Creates an error for an empty construct.
    pub fn empty_construct(span: Span) -> Self {
        Self {
            message: "empty construct".to_string(),
            span,
            kind: InterpretErrorKind::EmptyConstruct,
            suggestions: vec![
                "constructs must have a keyword (defrule, deftemplate, deffacts)".to_string(),
            ],
        }
    }

    /// Creates an error for an unknown construct keyword.
    pub fn unknown_construct(keyword: &str, span: Span) -> Self {
        let suggestions = suggest_keyword(keyword);
        Self {
            message: format!("unknown construct keyword: {keyword}"),
            span,
            kind: InterpretErrorKind::UnknownConstruct,
            suggestions,
        }
    }

    /// Creates an error for a missing required element.
    pub fn missing(what: &str, span: Span) -> Self {
        Self {
            message: format!("missing {what}"),
            span,
            kind: InterpretErrorKind::MissingElement,
            suggestions: Vec::new(),
        }
    }

    /// Creates an error for a missing operand of a special form.
    fn missing_operand(what: &str, span: Span) -> Self {
        Self {
            kind: InterpretErrorKind::ExpectedExpression,
            ..Self::missing(what, span)
        }
    }

    /// Creates an error for an invalid structure.
    pub fn invalid(what: &str, span: Span) -> Self {
        Self {
            message: format!("invalid {what}"),
            span,
            kind: InterpretErrorKind::InvalidStructure,
            suggestions: Vec::new(),
        }
    }

    /// The same error where CLIPS looks for something else than an operand or a call.
    fn into_syntax_error(self) -> Self {
        Self {
            kind: InterpretErrorKind::InvalidStructure,
            ..self
        }
    }

    /// Creates an error for an S-expression that exceeds the shared nesting
    /// safety limit.
    pub fn nesting_depth_exceeded(depth: usize, span: Span) -> Self {
        Self {
            message: nesting_depth_message(depth),
            span,
            kind: InterpretErrorKind::NestingDepthExceeded,
            suggestions: vec!["reduce S-expression list nesting".to_string()],
        }
    }
}

impl fmt::Display for InterpretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at line {}, column {}",
            self.message, self.span.start.line, self.span.start.column
        )?;
        if !self.suggestions.is_empty() {
            write!(f, "\n  suggestions:")?;
            for suggestion in &self.suggestions {
                write!(f, "\n    - {suggestion}")?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for InterpretError {}

/// Result of Stage 2 interpretation.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct InterpretResult {
    pub constructs: Vec<Construct>,
    pub errors: Vec<InterpretError>,
}

fn push_interpret_error(
    result: &mut InterpretResult,
    config: &InterpreterConfig,
    error: InterpretError,
) -> bool {
    result.errors.push(error);
    config.strict
}

/// Whether a relation names a deftemplate where the source is read. As CLIPS
/// does, the parser then takes the lists in an asserted fact for slots, even if
/// the name of a slot is that of a special form, such as `if`.
pub type Templates<'a> = &'a dyn Fn(&str) -> bool;

const NO_TEMPLATES: Templates<'static> = &|_| false;

/// Interpret a slice of S-expressions into typed constructs.
pub fn interpret_constructs(sexprs: &[SExpr], config: &InterpreterConfig) -> InterpretResult {
    interpret_constructs_with(sexprs, config, NO_TEMPLATES)
}

/// Like [`interpret_constructs`], where some deftemplates are known.
#[allow(clippy::too_many_lines)] // Dispatch table grows as constructs are added; each arm is small
pub fn interpret_constructs_with(
    sexprs: &[SExpr],
    config: &InterpreterConfig,
    templates: Templates<'_>,
) -> InterpretResult {
    let mut result = InterpretResult::default();

    for sexpr in sexprs {
        // Stage 2 is also a public boundary for callers that construct or
        // deserialize S-expression trees without using Stage 1. Validate
        // iteratively before any recursive interpretation or typed AST clone.
        if let Some((depth, span)) = sexpr.nesting_depth_violation() {
            if push_interpret_error(
                &mut result,
                config,
                InterpretError::nesting_depth_exceeded(depth, span),
            ) {
                return result;
            }
            continue;
        }

        // Each top-level element must be a list
        let Some(list) = sexpr.as_list() else {
            if push_interpret_error(
                &mut result,
                config,
                InterpretError::expected_construct(
                    "a construct (list starting with defrule, deftemplate, or deffacts)",
                    sexpr.span(),
                ),
            ) {
                return result;
            }
            continue;
        };

        // List must be non-empty
        if list.is_empty() {
            if push_interpret_error(
                &mut result,
                config,
                InterpretError::empty_construct(sexpr.span()),
            ) {
                return result;
            }
            continue;
        }

        // First element must be a symbol (the keyword)
        let Some(keyword) = list[0].as_symbol() else {
            if push_interpret_error(
                &mut result,
                config,
                InterpretError {
                    message: "expected construct keyword (symbol), got something else".to_string(),
                    span: list[0].span(),
                    kind: InterpretErrorKind::ExpectedKeyword,
                    suggestions: vec![
                        "construct keywords: defrule, deftemplate, deffacts".to_string()
                    ],
                },
            ) {
                return result;
            }
            continue;
        };

        // Dispatch on keyword
        match keyword {
            "defrule" => match interpret_rule(&list[1..], sexpr.span(), templates) {
                Ok(construct) => result.constructs.push(Construct::Rule(construct)),
                Err(err) => {
                    if push_interpret_error(&mut result, config, err) {
                        return result;
                    }
                }
            },
            "deftemplate" => match interpret_template(&list[1..], sexpr.span(), templates) {
                Ok(construct) => result.constructs.push(Construct::Template(construct)),
                Err(err) => {
                    if push_interpret_error(&mut result, config, err) {
                        return result;
                    }
                }
            },
            "deffacts" => match interpret_facts(&list[1..], sexpr.span(), templates) {
                Ok(construct) => result.constructs.push(Construct::Facts(construct)),
                Err(err) => {
                    if push_interpret_error(&mut result, config, err) {
                        return result;
                    }
                }
            },
            "deffunction" => match interpret_function(&list[1..], sexpr.span(), templates) {
                Ok(construct) => result.constructs.push(Construct::Function(construct)),
                Err(err) => {
                    if push_interpret_error(&mut result, config, err) {
                        return result;
                    }
                }
            },
            "defglobal" => match interpret_global(&list[1..], sexpr.span(), templates) {
                Ok(construct) => result.constructs.push(Construct::Global(construct)),
                Err(err) => {
                    if push_interpret_error(&mut result, config, err) {
                        return result;
                    }
                }
            },
            "defmodule" => match interpret_module(&list[1..], sexpr.span()) {
                Ok(construct) => result.constructs.push(Construct::Module(construct)),
                Err(err) => {
                    if push_interpret_error(&mut result, config, err) {
                        return result;
                    }
                }
            },
            "defgeneric" => match interpret_generic(&list[1..], sexpr.span()) {
                Ok(construct) => result.constructs.push(Construct::Generic(construct)),
                Err(err) => {
                    if push_interpret_error(&mut result, config, err) {
                        return result;
                    }
                }
            },
            "defmethod" => match interpret_method(&list[1..], sexpr.span(), templates) {
                Ok(construct) => result.constructs.push(Construct::Method(construct)),
                Err(err) => {
                    if push_interpret_error(&mut result, config, err) {
                        return result;
                    }
                }
            },
            // Known CLIPS keywords that are not yet supported
            "defclass" | "definstances" | "defmessage-handler" => {
                if push_interpret_error(
                    &mut result,
                    config,
                    InterpretError {
                        message: format!("{keyword} is not yet supported"),
                        span: list[0].span(),
                        kind: InterpretErrorKind::UnknownConstruct,
                        suggestions: vec![
                            "currently supported: defrule, deftemplate, deffacts, deffunction, defglobal, defmodule, defgeneric, defmethod".to_string()
                        ],
                    },
                ) {
                    return result;
                }
            }
            // Unknown keyword
            _ => {
                if push_interpret_error(
                    &mut result,
                    config,
                    InterpretError::unknown_construct(keyword, list[0].span()),
                ) {
                    return result;
                }
            }
        }
    }

    result
}

fn parse_optional_comment(elements: &[SExpr], idx: &mut usize) -> Option<String> {
    let comment = elements
        .get(*idx)
        .and_then(SExpr::as_atom)
        .and_then(|atom| match atom {
            Atom::String(s) => Some(s.clone()),
            _ => None,
        });

    if comment.is_some() {
        *idx += 1;
    }

    comment
}

/// Interprets a `defrule` construct.
///
/// Expects elements after the `defrule` keyword:
/// - name (symbol)
/// - optional comment (string)
/// - optional declare forms
/// - LHS patterns
/// - `=>` separator
/// - RHS actions
fn interpret_rule(
    elements: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<RuleConstruct, InterpretError> {
    if elements.is_empty() {
        return Err(InterpretError::missing("rule name", span));
    }

    // First element must be the rule name (symbol)
    let name = elements[0]
        .as_symbol()
        .ok_or_else(|| InterpretError::expected("rule name (symbol)", elements[0].span()))?
        .to_string();

    let mut idx = 1;
    // Check for optional comment (string as second element).
    let comment = parse_optional_comment(elements, &mut idx);
    let rule_declarations::Declarations {
        salience,
        salience_expression,
        auto_focus,
    } = rule_declarations::interpret(elements, &mut idx, templates)?;

    // Find the => separator
    let arrow_pos = elements[idx..]
        .iter()
        .position(|e| e.as_symbol() == Some("=>"))
        .ok_or_else(|| InterpretError::missing("=> separator in rule", span))?;

    let arrow_idx = idx + arrow_pos;

    // Assignment prefixes occupy three S-expressions but form one CE operand.
    let patterns = conditional_elements::interpret_sequence(&elements[idx..arrow_idx], true)?;

    // Interpret RHS actions
    let rhs_elements = &elements[arrow_idx + 1..];
    let mut actions = Vec::new();
    for rhs_expr in rhs_elements {
        actions.push(interpret_action(rhs_expr, templates)?);
    }

    Ok(RuleConstruct {
        name,
        span,
        comment,
        salience,
        salience_expression,
        auto_focus,
        patterns,
        actions,
    })
}

/// Interprets a `deftemplate` construct.
///
/// Expects elements after the `deftemplate` keyword:
/// - name (symbol)
/// - optional comment (string)
/// - slot definitions
fn interpret_template(
    elements: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<TemplateConstruct, InterpretError> {
    if elements.is_empty() {
        return Err(InterpretError::missing("template name", span));
    }

    // First element must be the template name (symbol)
    let name = elements[0]
        .as_symbol()
        .ok_or_else(|| InterpretError::expected("template name (symbol)", elements[0].span()))?
        .to_string();
    let local_name = name
        .split_once("::")
        .map_or(name.as_str(), |(_, local)| local);
    reject_reserved_name(local_name, "a deftemplate name", elements[0].span())?;

    let mut idx = 1;
    let comment = parse_optional_comment(elements, &mut idx);

    // Parse slot definitions
    let mut slots = Vec::new();
    for slot_expr in &elements[idx..] {
        slots.push(interpret_slot_definition(slot_expr, templates)?);
    }

    Ok(TemplateConstruct {
        name,
        span,
        comment,
        slots,
    })
}

/// Interprets a `deffacts` construct.
///
/// Expects elements after the `deffacts` keyword:
/// - name (symbol)
/// - optional comment (string)
/// - fact bodies
fn interpret_facts(
    elements: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<FactsConstruct, InterpretError> {
    if elements.is_empty() {
        return Err(InterpretError::missing("facts name", span));
    }

    // First element must be the facts name (symbol)
    let name = elements[0]
        .as_symbol()
        .ok_or_else(|| InterpretError::expected("facts name (symbol)", elements[0].span()))?
        .to_string();

    let mut idx = 1;
    let comment = parse_optional_comment(elements, &mut idx);

    // Parse fact bodies
    let mut facts = Vec::new();
    for fact_expr in &elements[idx..] {
        facts.push(interpret_fact_body(fact_expr, templates)?);
    }

    Ok(FactsConstruct {
        name,
        span,
        comment,
        facts,
    })
}

// ============================================================================
// Deffunction interpretation
// ============================================================================

/// Interprets a `deffunction` construct.
///
/// Expects elements after the `deffunction` keyword:
/// - name (symbol)
/// - optional comment (string)
/// - parameter list (a list of `?name` and optionally a trailing `$?name`)
/// - one or more body expressions
#[allow(clippy::too_many_lines)] // Parameter and body parsing sections keep the logic clear inline
fn interpret_function(
    elements: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<FunctionConstruct, InterpretError> {
    if elements.is_empty() {
        return Err(InterpretError {
            message: "deffunction requires a name".to_string(),
            span,
            kind: InterpretErrorKind::MissingElement,
            suggestions: vec!["(deffunction name (<parameters>) <body>)".to_string()],
        });
    }

    let name = elements[0]
        .as_symbol()
        .ok_or_else(|| InterpretError {
            message: "deffunction name must be a symbol".to_string(),
            span: elements[0].span(),
            kind: InterpretErrorKind::InvalidStructure,
            suggestions: vec![],
        })?
        .to_string();

    let mut idx = 1;

    // Optional doc comment (string literal immediately after the name)
    let comment = parse_optional_comment(elements, &mut idx);

    // Parameter list (required; must be a list)
    if idx >= elements.len() {
        return Err(InterpretError {
            message: "deffunction requires a parameter list".to_string(),
            span,
            kind: InterpretErrorKind::MissingElement,
            suggestions: vec!["(deffunction name (<parameters>) <body>)".to_string()],
        });
    }

    let param_list = elements[idx].as_list().ok_or_else(|| InterpretError {
        message: "deffunction parameter list must be a list".to_string(),
        span: elements[idx].span(),
        kind: InterpretErrorKind::InvalidStructure,
        suggestions: vec!["(deffunction name (?x ?y) <body>)".to_string()],
    })?;
    idx += 1;

    let mut parameters = Vec::new();
    let mut wildcard_parameter = None;
    let mut parameter_names = HashSet::new();

    for param_expr in param_list {
        if let Some(Atom::SingleVar(name) | Atom::MultiVar(name)) = param_expr.as_atom() {
            if !parameter_names.insert(name) {
                return Err(duplicate_parameter(name, param_expr.span()));
            }
        }
        match param_expr.as_atom() {
            Some(Atom::SingleVar(var_name)) if !var_name.is_empty() => {
                if wildcard_parameter.is_some() {
                    return Err(InterpretError {
                        message: "regular parameters cannot follow a wildcard parameter"
                            .to_string(),
                        span: param_expr.span(),
                        kind: InterpretErrorKind::InvalidStructure,
                        suggestions: vec![],
                    });
                }
                parameters.push(var_name.clone());
            }
            Some(Atom::MultiVar(var_name)) if !var_name.is_empty() => {
                if wildcard_parameter.is_some() {
                    return Err(InterpretError {
                        message: "only one wildcard parameter is allowed".to_string(),
                        span: param_expr.span(),
                        kind: InterpretErrorKind::InvalidStructure,
                        suggestions: vec![],
                    });
                }
                wildcard_parameter = Some(var_name.clone());
            }
            _ => {
                return Err(InterpretError {
                    message: "deffunction parameter must be a variable (?name or $?name)"
                        .to_string(),
                    span: param_expr.span(),
                    kind: InterpretErrorKind::InvalidStructure,
                    suggestions: vec![],
                });
            }
        }
    }

    let body = interpret_action_expr_sequence(&elements[idx..], templates)?;

    Ok(FunctionConstruct {
        name,
        span,
        comment,
        parameters,
        wildcard_parameter,
        body,
    })
}

// ============================================================================
// Defglobal interpretation
// ============================================================================

/// Interprets a `defglobal` construct.
///
/// Expects elements after the `defglobal` keyword in repeating triplets:
/// `?*name* = <value-expression>`
///
/// At least one global definition is required.
fn interpret_global(
    elements: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<GlobalConstruct, InterpretError> {
    let mut globals = Vec::new();
    let mut idx = 0;

    // CLIPS allows an optional module name prefix: (defglobal MAIN ?*x* = 1)
    // If the first element is a plain symbol (not a global var), skip it as
    // the module qualifier. The loader reads and checks it from the source
    // form, as it does the qualifier in every other construct's name.
    if idx < elements.len() {
        if let Some(Atom::Symbol(_)) = elements[idx].as_atom() {
            idx += 1;
        }
    }

    while idx < elements.len() {
        // Expect a global variable atom: ?*name*
        let global_name = match elements[idx].as_atom() {
            Some(Atom::GlobalVar(name)) => name.clone(),
            _ => {
                return Err(InterpretError {
                    message: format!(
                        "expected global variable name (?*name*), found {:?}",
                        elements[idx]
                    ),
                    span: elements[idx].span(),
                    kind: InterpretErrorKind::InvalidStructure,
                    suggestions: vec!["(defglobal ?*name* = value)".to_string()],
                });
            }
        };
        let def_span = elements[idx].span();
        idx += 1;

        // Expect `=` sign
        if idx >= elements.len() {
            return Err(InterpretError {
                message: format!("expected `=` after ?*{global_name}*"),
                span: def_span,
                kind: InterpretErrorKind::MissingElement,
                suggestions: vec!["(defglobal ?*name* = value)".to_string()],
            });
        }

        if elements[idx].as_symbol() != Some("=") {
            return Err(InterpretError {
                message: format!(
                    "expected `=` after ?*{global_name}*, found {:?}",
                    elements[idx]
                ),
                span: elements[idx].span(),
                kind: InterpretErrorKind::InvalidStructure,
                suggestions: vec!["(defglobal ?*name* = value)".to_string()],
            });
        }
        idx += 1;

        // Expect value expression
        if idx >= elements.len() {
            return Err(InterpretError {
                message: format!("expected value expression after ?*{global_name}* ="),
                span: def_span,
                kind: InterpretErrorKind::MissingElement,
                suggestions: vec!["(defglobal ?*name* = value)".to_string()],
            });
        }

        let value = interpret_action_expr_inner(&elements[idx], templates)?;
        idx += 1;

        globals.push(GlobalDefinition {
            name: global_name,
            span: def_span,
            value,
        });
    }

    if globals.is_empty() {
        return Err(InterpretError {
            message: "defglobal requires at least one global definition".to_string(),
            span,
            kind: InterpretErrorKind::MissingElement,
            suggestions: vec!["(defglobal ?*name* = value)".to_string()],
        });
    }

    Ok(GlobalConstruct { span, globals })
}

// ============================================================================
// Defmodule interpretation
// ============================================================================

/// Interprets a `defmodule` construct.
///
/// Syntax:
/// ```clips
/// (defmodule NAME
///   "optional comment"
///   (export ?ALL)
///   (export deftemplate name1 name2)
///   (import OTHER-MODULE ?ALL)
///   (import OTHER-MODULE deftemplate name1))
/// ```
fn interpret_module(elements: &[SExpr], span: Span) -> Result<ModuleConstruct, InterpretError> {
    if elements.is_empty() {
        return Err(InterpretError::missing("module name", span));
    }

    let name = elements[0]
        .as_symbol()
        .ok_or_else(|| InterpretError::expected("module name (symbol)", elements[0].span()))?
        .to_string();

    let mut idx = 1;

    // Optional comment
    let comment = parse_optional_comment(elements, &mut idx);

    let mut exports = Vec::new();
    let mut export_spans = Vec::new();
    let mut imports = Vec::new();

    // Process remaining elements — each should be a list starting with "export" or "import"
    while idx < elements.len() {
        let spec_list = elements[idx].as_list().ok_or_else(|| {
            InterpretError::expected(
                "export or import specification (list)",
                elements[idx].span(),
            )
        })?;

        if spec_list.is_empty() {
            return Err(InterpretError::invalid(
                "empty module specification",
                elements[idx].span(),
            ));
        }

        let keyword = spec_list[0].as_symbol().ok_or_else(|| {
            InterpretError::expected("\"export\" or \"import\" keyword", spec_list[0].span())
        })?;

        match keyword {
            "export" => {
                let spec = interpret_module_spec(&spec_list[1..], "export", elements[idx].span())?;
                exports.push(spec);
                export_spans.push(elements[idx].span());
            }
            "import" => {
                let import = interpret_import_spec(&spec_list[1..], elements[idx].span())?;
                imports.push(import);
            }
            other => {
                return Err(InterpretError::invalid(
                    &format!(
                        "unknown module specification keyword `{other}`; expected `export` or `import`"
                    ),
                    spec_list[0].span(),
                ));
            }
        }

        idx += 1;
    }

    Ok(ModuleConstruct {
        name,
        span,
        comment,
        exports,
        export_spans,
        imports,
    })
}

/// The construct types that a module can export and import. Ferric has no
/// classes, but as in CLIPS a specification may name them.
const PORT_CONSTRUCTS: [&str; 5] = [
    "deftemplate",
    "defglobal",
    "deffunction",
    "defgeneric",
    "defclass",
];

/// Parse a module spec: `?ALL`, `?NONE`, or a construct type followed by `?ALL`,
/// `?NONE` or names. `keyword` is `export` or `import`.
fn interpret_module_spec(
    elements: &[SExpr],
    keyword: &str,
    span: Span,
) -> Result<ModuleSpec, InterpretError> {
    let [first, rest @ ..] = elements else {
        return Err(InterpretError::missing(
            &format!("{keyword} specification"),
            span,
        ));
    };
    if let Some(all) = port_wildcard(first) {
        return match rest.first() {
            None if all => Ok(ModuleSpec::All),
            None => Ok(ModuleSpec::None),
            Some(extra) => Err(InterpretError::invalid(
                &format!("{keyword} specification: nothing can follow ?ALL or ?NONE"),
                extra.span(),
            )),
        };
    }
    let construct_type = first
        .as_symbol()
        .filter(|name| PORT_CONSTRUCTS.contains(name))
        .ok_or_else(|| {
            InterpretError::expected(
                &format!(
                    "?ALL, ?NONE or a construct type ({}) in {keyword} specification",
                    PORT_CONSTRUCTS.join(", ")
                ),
                first.span(),
            )
        })?;
    let names = match rest {
        [] => {
            return Err(InterpretError::missing(
                &format!("?ALL, ?NONE or a construct name after `{construct_type}`"),
                span,
            ));
        }
        [only] if port_wildcard(only).is_some() => {
            let all = port_wildcard(only) == Some(true);
            vec![if all { "?ALL" } else { "?NONE" }.to_string()]
        }
        names => names
            .iter()
            .map(|name| {
                name.as_symbol()
                    .map(str::to_owned)
                    .ok_or_else(|| InterpretError::expected("construct name (symbol)", name.span()))
            })
            .collect::<Result<_, _>>()?,
    };
    Ok(ModuleSpec::Specific {
        construct_type: construct_type.to_string(),
        names,
    })
}

/// Whether `expr` is `?ALL` (true) or `?NONE` (false).
fn port_wildcard(expr: &SExpr) -> Option<bool> {
    match single_variable(expr)? {
        "ALL" => Some(true),
        "NONE" => Some(false),
        _ => None,
    }
}

/// Parse an import spec like `MODULE-NAME ?ALL` or `MODULE-NAME deftemplate name1`.
fn interpret_import_spec(elements: &[SExpr], span: Span) -> Result<ImportSpec, InterpretError> {
    if elements.is_empty() {
        return Err(InterpretError::missing("module name for import", span));
    }

    let module_name = elements[0]
        .as_symbol()
        .ok_or_else(|| InterpretError::expected("module name (symbol)", elements[0].span()))?
        .to_string();

    if elements.len() < 2 {
        return Err(InterpretError::missing(
            "import specification after module name",
            span,
        ));
    }

    let spec = interpret_module_spec(&elements[1..], "import", span)?;

    Ok(ImportSpec {
        module_name,
        spec,
        span,
    })
}

// ============================================================================
// Defgeneric interpretation
// ============================================================================

/// Interprets a `defgeneric` construct.
///
/// Syntax:
/// ```clips
/// (defgeneric display "Display any value")
/// ```
fn interpret_generic(elements: &[SExpr], span: Span) -> Result<GenericConstruct, InterpretError> {
    if elements.is_empty() {
        return Err(InterpretError::missing("generic function name", span));
    }

    let name = elements[0]
        .as_symbol()
        .ok_or_else(|| {
            InterpretError::expected("generic function name (symbol)", elements[0].span())
        })?
        .to_string();

    let mut idx = 1;

    // Optional comment
    let comment = parse_optional_comment(elements, &mut idx);

    // defgeneric should have no more elements after name and optional comment
    if idx < elements.len() {
        return Err(InterpretError::invalid(
            "unexpected elements after defgeneric declaration",
            elements[idx].span(),
        ));
    }

    Ok(GenericConstruct {
        name,
        span,
        comment,
    })
}

// ============================================================================
// Defmethod interpretation
// ============================================================================

/// Interprets a `defmethod` construct.
///
/// Syntax:
/// ```clips
/// (defmethod display ((?x INTEGER))        ; typed param
///   (printout t "Int:" ?x crlf))
///
/// (defmethod display 1 "a comment" ((?x INTEGER)) ; with explicit index
///   (printout t "Int:" ?x crlf))
///
/// (defmethod display (?x $?rest) ?x)       ; untyped + wildcard
/// ```
fn interpret_method(
    elements: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<MethodConstruct, InterpretError> {
    if elements.is_empty() {
        return Err(InterpretError::missing("method name", span));
    }

    let name = elements[0]
        .as_symbol()
        .ok_or_else(|| InterpretError::expected("method name (symbol)", elements[0].span()))?
        .to_string();

    let mut idx = 1;

    let index = match elements.get(idx).and_then(SExpr::as_atom) {
        Some(Atom::Integer(number)) => {
            let index = i32::try_from(*number)
                .ok()
                .filter(|index| *index >= 1)
                .ok_or_else(|| {
                    InterpretError::invalid(
                        "[GENRCPSR6] Method index out of range.",
                        elements[idx].span(),
                    )
                })?;
            idx += 1;
            Some(index)
        }
        _ => None,
    };
    let comment = parse_optional_comment(elements, &mut idx);

    // Required parameter list
    if idx >= elements.len() {
        return Err(InterpretError::missing("parameter restrictions list", span));
    }

    let param_list = elements[idx].as_list().ok_or_else(|| {
        InterpretError::expected("parameter restrictions list", elements[idx].span())
    })?;
    idx += 1;

    // Parse parameters
    let mut parameters = Vec::new();
    let mut wildcard_parameter = None;
    let mut wildcard_type_restrictions = Vec::new();
    let mut wildcard_query = None;
    let mut parameter_names = HashSet::new();
    let mut register_name = |name: &str, span| {
        if name.is_empty() {
            return Err(InterpretError::missing("method parameter name", span));
        }
        if !parameter_names.insert(name.to_owned()) {
            return Err(duplicate_parameter(name, span));
        }
        Ok(())
    };

    for param_expr in param_list {
        if wildcard_parameter.is_some() {
            return Err(InterpretError::invalid(
                "wildcard parameter must be the last method parameter",
                param_expr.span(),
            ));
        }
        let parameter = interpret_method_parameter(param_expr, templates)?;
        register_name(&parameter.name, parameter.span)?;
        let variable = param_expr
            .as_list()
            .and_then(|list| list.first())
            .unwrap_or(param_expr);
        if matches!(variable.as_atom(), Some(Atom::MultiVar(_))) {
            wildcard_parameter = Some(parameter.name);
            wildcard_type_restrictions = parameter.type_restrictions;
            wildcard_query = parameter.query;
        } else {
            parameters.push(parameter);
        }
    }

    let body = interpret_action_expr_sequence(&elements[idx..], templates)?;

    Ok(MethodConstruct {
        name,
        span,
        index,
        comment,
        parameters,
        wildcard_parameter,
        wildcard_type_restrictions,
        wildcard_query,
        body,
    })
}

fn duplicate_parameter(name: &str, span: Span) -> InterpretError {
    InterpretError {
        message: format!("[PRCCODE7] Duplicate parameter names not allowed: {name}"),
        span,
        kind: InterpretErrorKind::InvalidStructure,
        suggestions: vec![],
    }
}

/// Unrestricted method parameters are bare variables; parentheses introduce
/// type restrictions and/or a final query (a function call or a global
/// variable) rather than another spelling of a bare variable.
fn interpret_method_parameter(
    param_expr: &SExpr,
    templates: Templates<'_>,
) -> Result<MethodParameter, InterpretError> {
    if let Some(Atom::SingleVar(name) | Atom::MultiVar(name)) = param_expr.as_atom() {
        return Ok(MethodParameter {
            name: name.clone(),
            type_restrictions: Vec::new(),
            query: None,
            span: param_expr.span(),
        });
    }
    let restriction_list = param_expr.as_list().ok_or_else(|| {
        InterpretError::expected(
            "parameter variable (?name) or restriction list like (?name INTEGER)",
            param_expr.span(),
        )
    })?;
    if restriction_list.is_empty() {
        return Err(InterpretError::invalid(
            "empty parameter restriction",
            param_expr.span(),
        ));
    }
    let name = match restriction_list[0].as_atom() {
        Some(Atom::SingleVar(name) | Atom::MultiVar(name)) => name.clone(),
        _ => {
            return Err(InterpretError::expected(
                "parameter variable (?name)",
                restriction_list[0].span(),
            ));
        }
    };
    if restriction_list.len() == 1 {
        return Err(InterpretError::missing(
            "type restriction; use a bare ?name for an unrestricted parameter",
            param_expr.span(),
        ));
    }
    let mut type_restrictions = Vec::new();
    let mut query = None;
    for restriction in &restriction_list[1..] {
        if query.is_some() {
            return Err(InterpretError::invalid(
                "[GENRCPSR10] Query must be last in parameter restriction.",
                restriction.span(),
            ));
        }
        if let Some(name) = restriction.as_symbol() {
            type_restrictions.push(name.to_owned());
        } else if restriction.as_list().is_some()
            || matches!(restriction.as_atom(), Some(Atom::GlobalVar(_)))
        {
            // CLIPS also accepts a global variable as the query, re-read at
            // each dispatch.
            query = Some(interpret_action_expr_inner(restriction, templates)?);
        } else {
            return Err(InterpretError::expected(
                "type restriction or final query expression",
                restriction.span(),
            ));
        }
    }
    Ok(MethodParameter {
        name,
        type_restrictions,
        query,
        span: param_expr.span(),
    })
}

// ============================================================================
// Pattern interpretation
// ============================================================================

/// Interpret a single pattern element from a rule's LHS.
fn interpret_pattern(expr: &SExpr, bindings_allowed: bool) -> Result<Pattern, InterpretError> {
    let list = expr
        .as_list()
        .ok_or_else(|| InterpretError::expected("pattern (list)", expr.span()))?;

    if list.is_empty() {
        return Err(InterpretError::invalid("empty pattern", expr.span()));
    }

    if let Some(conditional) = interpret_conditional_pattern(list, expr, bindings_allowed)? {
        return Ok(conditional);
    }

    interpret_relation_pattern(list, expr)
}

fn interpret_conditional_pattern(
    list: &[SExpr],
    expr: &SExpr,
    bindings_allowed: bool,
) -> Result<Option<Pattern>, InterpretError> {
    match list[0].as_symbol() {
        Some("and") => {
            if list.len() < 2 {
                return Err(InterpretError::missing(
                    "pattern after 'and'",
                    list[0].span(),
                ));
            }
            let patterns = conditional_elements::interpret_sequence(&list[1..], bindings_allowed)?;
            Ok(Some(Pattern::And(patterns, expr.span())))
        }
        Some("not") => {
            let mut patterns = conditional_elements::interpret_sequence(&list[1..], false)?;
            if patterns.is_empty() {
                return Err(InterpretError::missing(
                    "pattern after 'not'",
                    list[0].span(),
                ));
            }
            if patterns.len() > 1 {
                return Err(InterpretError::invalid(
                    "'not' conditional element: expected exactly one pattern",
                    list[2].span(),
                ));
            }
            let inner_pattern = patterns.remove(0);
            Ok(Some(Pattern::Not(Box::new(inner_pattern), expr.span())))
        }
        Some("test") => {
            // Keep the test expression as a raw S-expression; the runtime loader compiles it.
            match &list[1..] {
                [] => Err(InterpretError::missing(
                    "expression after 'test'",
                    expr.span(),
                )),
                [condition, ..] if !is_call(condition) => Err(InterpretError::expected(
                    "function call after 'test'",
                    condition.span(),
                )),
                [condition] => Ok(Some(Pattern::Test(condition.clone(), expr.span()))),
                [_, extra, ..] => Err(InterpretError::invalid(
                    "'test' conditional element: expected exactly one function call",
                    extra.span(),
                )),
            }
        }
        Some("exists") => {
            if list.len() < 2 {
                return Err(InterpretError::missing(
                    "pattern after 'exists'",
                    list[0].span(),
                ));
            }
            let patterns = conditional_elements::interpret_sequence(&list[1..], false)?;
            Ok(Some(Pattern::Exists(patterns, expr.span())))
        }
        Some("forall") => {
            let patterns = conditional_elements::interpret_sequence(&list[1..], false)?;
            if patterns.len() < 2 {
                return Err(InterpretError::missing(
                    "condition and then-clause (forall requires at least two sub-patterns)",
                    expr.span(),
                ));
            }
            Ok(Some(Pattern::Forall(patterns, expr.span())))
        }
        Some("logical") => {
            let patterns = conditional_elements::interpret_sequence(&list[1..], bindings_allowed)?;
            Ok(Some(Pattern::Logical(patterns, expr.span())))
        }
        Some("or") => {
            if list.len() < 2 {
                return Err(InterpretError::missing(
                    "pattern after 'or'",
                    list[0].span(),
                ));
            }
            let patterns = conditional_elements::interpret_sequence(&list[1..], bindings_allowed)?;
            Ok(Some(Pattern::Or(patterns, expr.span())))
        }
        _ => Ok(None),
    }
}

fn interpret_relation_pattern(list: &[SExpr], expr: &SExpr) -> Result<Pattern, InterpretError> {
    // Template patterns have slot-value pairs like: (template (slot-name value) ...)
    // Ordered patterns have fields like: (relation value1 value2 ...)
    let relation = relation_name(&list[0], "pattern name (symbol)")?.to_string();

    if is_template_style_fields(&list[1..]) {
        interpret_template_pattern(relation, &list[1..], expr.span())
    } else {
        interpret_ordered_pattern(relation, &list[1..], expr.span())
    }
}

/// The names of the conditional elements and of object patterns. In CLIPS they
/// name neither a relation nor a deftemplate.
const RESERVED_PATTERN_NAMES: [&str; 8] = [
    "and", "or", "not", "test", "exists", "forall", "logical", "object",
];

/// Refuse a reserved name for `role`, such as `a relation name`.
fn reject_reserved_name(name: &str, role: &str, span: Span) -> Result<(), InterpretError> {
    if !RESERVED_PATTERN_NAMES.contains(&name) {
        return Ok(());
    }
    Err(InterpretError {
        message: format!(
            "[PATTERN1] The symbol {name} has special meaning and may not be used as {role}."
        ),
        span,
        kind: InterpretErrorKind::ReservedName,
        suggestions: Vec::new(),
    })
}

/// The relation or template name that a fact starts with.
///
/// # Errors
/// Returns an error for anything but a symbol, for `=` and `:`, and for the name
/// of a conditional element.
pub fn asserted_relation(expr: &SExpr) -> Result<&str, InterpretError> {
    let name = relation_name(expr, "fact relation or template name (symbol)")?;
    check_asserted_relation(name, expr.span())?;
    Ok(name)
}

/// Refuse the name of a conditional element as that of an asserted relation.
///
/// # Errors
/// Returns an error of kind [`InterpretErrorKind::ReservedName`] for such a name.
pub fn check_asserted_relation(name: &str, span: Span) -> Result<(), InterpretError> {
    reject_reserved_name(name, "a relation name", span)
}

/// The first field of a pattern or fact: any symbol but `=` and `:`, which
/// introduce an expression in the other fields.
fn relation_name<'a>(expr: &'a SExpr, what: &str) -> Result<&'a str, InterpretError> {
    expr.as_symbol()
        .filter(|name| !matches!(*name, "=" | ":"))
        .ok_or_else(|| InterpretError::expected(what, expr.span()))
}

fn is_template_style_fields(fields: &[SExpr]) -> bool {
    !fields.is_empty() && fields.iter().all(is_named_pair_list)
}

fn is_named_pair_list(expr: &SExpr) -> bool {
    let Some(sub_list) = expr.as_list() else {
        return false;
    };

    !sub_list.is_empty() && sub_list[0].as_symbol().is_some()
}

fn interpret_template_pattern(
    relation: String,
    slot_exprs: &[SExpr],
    span: Span,
) -> Result<Pattern, InterpretError> {
    let mut slot_constraints = Vec::with_capacity(slot_exprs.len());
    for slot_expr in slot_exprs {
        slot_constraints.push(interpret_pattern_slot_constraint(slot_expr)?);
    }

    Ok(Pattern::Template(TemplatePattern {
        template: relation,
        slot_constraints,
        span,
    }))
}

fn interpret_pattern_slot_constraint(slot_expr: &SExpr) -> Result<SlotConstraint, InterpretError> {
    let slot_list = slot_expr
        .as_list()
        .ok_or_else(|| InterpretError::expected("slot constraint (list)", slot_expr.span()))?;

    if slot_list.is_empty() {
        return Err(InterpretError::invalid(
            "empty slot constraint",
            slot_expr.span(),
        ));
    }

    let slot_name = slot_list[0]
        .as_symbol()
        .ok_or_else(|| InterpretError::expected("slot name (symbol)", slot_list[0].span()))?
        .to_string();

    let mut constraints = Vec::new();
    let mut offset = 1;
    while offset < slot_list.len() {
        let (constraint, consumed) = interpret_constraint_sequence(&slot_list[offset..])?;
        constraints.push(constraint);
        offset += consumed;
    }

    Ok(SlotConstraint {
        slot_name,
        constraints,
        span: slot_expr.span(),
    })
}

fn interpret_ordered_pattern(
    relation: String,
    field_exprs: &[SExpr],
    span: Span,
) -> Result<Pattern, InterpretError> {
    let mut constraints = Vec::new();
    let mut i = 0;
    while i < field_exprs.len() {
        let (constraint, consumed) = interpret_constraint_sequence(&field_exprs[i..])?;
        constraints.push(constraint);
        i += consumed;
    }

    Ok(Pattern::Ordered(OrderedPattern {
        relation,
        constraints,
        span,
    }))
}

/// Interpret a sequence of S-expressions as a single constraint, handling
/// connective operators (`&`, `|`, `~`) with correct precedence.
///
/// Precedence (highest to lowest): `~` (prefix not) > `&` (and) > `|` (or).
/// A leading named variable followed by `&` binds the whole connected field,
/// so `?x&a|b` is `?x&(a|b)` rather than `(?x&a)|b`.
///
/// Returns the parsed `Constraint` and the number of S-expressions consumed
/// from `exprs`.
fn interpret_constraint_sequence(exprs: &[SExpr]) -> Result<(Constraint, usize), InterpretError> {
    if exprs.is_empty() {
        // Should not happen in normal flow, but guard anyway.
        return Err(InterpretError::invalid(
            "empty constraint sequence",
            // We have no span; callers always check length first.
            Span::point(crate::span::Position::new(), crate::span::FileId(0)),
        ));
    }
    // A wildcard is a whole field. A connective after it starts no other field.
    match exprs[0].as_atom() {
        Some(Atom::SingleVar(name)) if name.is_empty() => {
            return Ok((Constraint::Wildcard(exprs[0].span()), 1));
        }
        Some(Atom::MultiVar(name)) if name.is_empty() => {
            return Ok((Constraint::MultiWildcard(exprs[0].span()), 1));
        }
        _ => {}
    }
    if let Some(binding) = interpret_variable_constraint(&exprs[0]) {
        let connective = exprs
            .get(1)
            .filter(|expr| is_connective(expr, Connective::And));
        if let Some(connective) = connective {
            let rest = &exprs[2..];
            if rest.is_empty() {
                return Err(InterpretError::invalid(
                    "expected constraint after `&`",
                    connective.span(),
                ));
            }
            let (constraint, consumed) = parse_or_expr(rest)?;
            let span = binding.span().merge(constraint.span());
            let mut terms = vec![binding];
            match constraint {
                Constraint::And(constraints, _) => terms.extend(constraints),
                other => terms.push(other),
            }
            return Ok((Constraint::And(terms, span), 2 + consumed));
        }
    }

    parse_or_expr(exprs)
}

/// Interpret a named variable field.
fn interpret_variable_constraint(expr: &SExpr) -> Option<Constraint> {
    match expr.as_atom()? {
        Atom::SingleVar(name) if !name.is_empty() => {
            Some(Constraint::Variable(name.clone(), expr.span()))
        }
        Atom::MultiVar(name) if !name.is_empty() => {
            Some(Constraint::MultiVariable(name.clone(), expr.span()))
        }
        _ => None,
    }
}

/// Parse an or-expression: `and_expr ("|" and_expr)*`.
///
/// Returns `(constraint, consumed)`.
fn parse_or_expr(exprs: &[SExpr]) -> Result<(Constraint, usize), InterpretError> {
    let (mut lhs, mut pos) = parse_and_expr(exprs)?;

    loop {
        if pos >= exprs.len() {
            break;
        }
        // Check if the next token is `|`
        if !is_connective(&exprs[pos], Connective::Or) {
            break;
        }
        // Consume the `|`
        pos += 1;

        if pos >= exprs.len() {
            return Err(InterpretError::invalid(
                "expected constraint after `|`",
                exprs[pos - 1].span(),
            ));
        }

        let (rhs, rhs_len) = parse_and_expr(&exprs[pos..])?;
        let combined_span = lhs.span().merge(rhs.span());

        // Flatten nested Or into a single Or if possible.
        lhs = match lhs {
            Constraint::Or(mut terms, _) => {
                terms.push(rhs);
                Constraint::Or(terms, combined_span)
            }
            other => Constraint::Or(vec![other, rhs], combined_span),
        };
        pos += rhs_len;
    }

    Ok((lhs, pos))
}

/// Parse an and-expression: `unary_expr ("&" unary_expr)*`.
///
/// Returns `(constraint, consumed)`.
fn parse_and_expr(exprs: &[SExpr]) -> Result<(Constraint, usize), InterpretError> {
    let (mut lhs, mut pos) = parse_unary_expr(exprs)?;

    loop {
        if pos >= exprs.len() {
            break;
        }
        // Check if the next token is `&`
        if !is_connective(&exprs[pos], Connective::And) {
            break;
        }
        // Consume the `&`
        pos += 1;

        if pos >= exprs.len() {
            return Err(InterpretError::invalid(
                "expected constraint after `&`",
                exprs[pos - 1].span(),
            ));
        }

        let (rhs, rhs_len) = parse_unary_expr(&exprs[pos..])?;
        let combined_span = lhs.span().merge(rhs.span());

        // Flatten nested And into a single And if possible.
        lhs = match lhs {
            Constraint::And(mut terms, _) => {
                terms.push(rhs);
                Constraint::And(terms, combined_span)
            }
            other => Constraint::And(vec![other, rhs], combined_span),
        };
        pos += rhs_len;
    }

    Ok((lhs, pos))
}

/// Parse a unary expression: `atom_constraint | "~" atom_constraint`.
///
/// Returns `(constraint, consumed)`.
fn parse_unary_expr(exprs: &[SExpr]) -> Result<(Constraint, usize), InterpretError> {
    if exprs.is_empty() {
        return Err(InterpretError::invalid(
            "expected constraint",
            Span::point(crate::span::Position::new(), crate::span::FileId(0)),
        ));
    }

    if is_connective(&exprs[0], Connective::Not) {
        let not_span = exprs[0].span();
        // Consume the `~` and parse the inner constraint.
        if exprs.len() < 2 {
            return Err(InterpretError::invalid(
                "expected constraint after `~`",
                not_span,
            ));
        }
        if is_connective(&exprs[1], Connective::Not) {
            return Err(InterpretError::invalid(
                "second `~`: it negates one literal, variable, `:` or `=` constraint",
                exprs[1].span(),
            ));
        }
        let (inner, inner_len) = parse_unary_expr(&exprs[1..])?;
        let combined_span = not_span.merge(inner.span());
        return Ok((
            Constraint::Not(Box::new(inner), combined_span),
            1 + inner_len,
        ));
    }

    // `:` and `=` introduce predicate/return-value constraint forms.
    if let Some(symbol @ (":" | "=")) = exprs[0].as_symbol() {
        let call = introduced_call(exprs)?;
        let span = exprs[0].span().merge(call.span());
        let constraint = if symbol == ":" {
            Constraint::Predicate(call.clone(), span)
        } else {
            Constraint::ReturnValue(call.clone(), span)
        };
        return Ok((constraint, 2));
    }

    // Any other atom constraint is exactly one S-expression.
    let c = interpret_constraint(&exprs[0])?;
    Ok((c, 1))
}

/// Whether `expr` is a list that starts with the name of a function.
fn is_call(expr: &SExpr) -> bool {
    let head = expr.as_list().and_then(<[_]>::first);
    head.is_some_and(|head| head.as_symbol().is_some())
}

/// The function call that a `=` or `:` at the start of `exprs` introduces.
/// CLIPS accepts nothing else after it, white space excepted.
fn introduced_call(exprs: &[SExpr]) -> Result<&SExpr, InterpretError> {
    let call = exprs.get(1).filter(|expr| is_call(expr));
    call.ok_or_else(|| {
        let symbol = exprs[0].as_symbol().unwrap_or_default();
        InterpretError::expected(
            &format!("function call in parentheses after `{symbol}`"),
            exprs.get(1).unwrap_or(&exprs[0]).span(),
        )
    })
}

/// Returns `true` if `expr` is a connective atom of the given kind.
fn is_connective(expr: &SExpr, kind: Connective) -> bool {
    matches!(expr.as_atom(), Some(Atom::Connective(c)) if *c == kind)
}

impl Constraint {
    /// Returns the span of this constraint.
    pub fn span(&self) -> Span {
        match self {
            Self::Literal(lit) => lit.span,
            Self::Variable(_, span)
            | Self::MultiVariable(_, span)
            | Self::Wildcard(span)
            | Self::MultiWildcard(span)
            | Self::Predicate(_, span)
            | Self::ReturnValue(_, span)
            | Self::Not(_, span)
            | Self::And(_, span)
            | Self::Or(_, span) => *span,
        }
    }
}

/// Interpret a single constraint from a pattern field.
fn interpret_constraint(expr: &SExpr) -> Result<Constraint, InterpretError> {
    // Check if this is a list (might be a connected constraint expression)
    if let Some(_list) = expr.as_list() {
        // List-shaped constraint expressions are not supported; reject them.
        return Err(InterpretError::invalid(
            "complex constraint expressions not yet supported",
            expr.span(),
        ));
    }

    // Must be an atom
    let atom = expr
        .as_atom()
        .ok_or_else(|| InterpretError::expected("constraint atom", expr.span()))?;

    match atom {
        Atom::Integer(n) => Ok(Constraint::Literal(LiteralValue {
            value: LiteralKind::Integer(*n),
            span: expr.span(),
        })),
        Atom::Float(f) => Ok(Constraint::Literal(LiteralValue {
            value: LiteralKind::Float(*f),
            span: expr.span(),
        })),
        Atom::String(s) => Ok(Constraint::Literal(LiteralValue {
            value: LiteralKind::String(s.clone()),
            span: expr.span(),
        })),
        Atom::Symbol(s) => Ok(Constraint::Literal(LiteralValue {
            value: LiteralKind::Symbol(s.clone()),
            span: expr.span(),
        })),
        Atom::InstanceName(name) => Ok(Constraint::Literal(LiteralValue {
            value: LiteralKind::InstanceName(name.clone()),
            span: expr.span(),
        })),
        Atom::SingleVar(name) if !name.is_empty() => {
            Ok(Constraint::Variable(name.clone(), expr.span()))
        }
        Atom::MultiVar(name) if !name.is_empty() => {
            Ok(Constraint::MultiVariable(name.clone(), expr.span()))
        }
        Atom::SingleVar(_) | Atom::MultiVar(_) => Err(InterpretError::invalid(
            "wildcard next to a connective: `?` and `$?` are fields by themselves",
            expr.span(),
        )),
        Atom::GlobalVar(_) | Atom::MultiGlobalVar(_) => Err(InterpretError::invalid(
            "global variables not supported in patterns",
            expr.span(),
        )),
        Atom::Connective(_) => Err(InterpretError::invalid(
            "bare connective in pattern (use in constraint expression)",
            expr.span(),
        )),
    }
}

// ============================================================================
// Action interpretation
// ============================================================================

/// Interpret a single action from a rule's RHS.
fn interpret_action(expr: &SExpr, templates: Templates<'_>) -> Result<Action, InterpretError> {
    if expr.as_atom().is_some() {
        // The actions of a rule are the operands of a `progn` in CLIPS, so that a
        // constant or variable is one too.
        return Ok(Action {
            call: FunctionCall {
                name: "progn".to_string(),
                args: vec![interpret_action_expr_inner(expr, templates)?],
                span: expr.span(),
            },
        });
    }
    // Detect special forms at the action level and wrap them as synthetic
    // `FunctionCall`s so the action executor can route them.
    if let Some(list) = expr.as_list() {
        if !list.is_empty() {
            match list[0].as_symbol() {
                Some("if") => {
                    let if_expr = interpret_if_expr(&list[1..], expr.span(), templates)?;
                    // Wrap the parsed `if` form as the sole argument to a synthetic
                    // `FunctionCall` with name `"if"`.  The action executor detects
                    // this name and unpacks `args[0]` as `ActionExpr::If`.
                    return Ok(Action {
                        call: FunctionCall {
                            name: "if".to_string(),
                            args: vec![if_expr],
                            span: expr.span(),
                        },
                    });
                }
                Some("while") => {
                    let while_expr = interpret_while_expr(&list[1..], expr.span(), templates)?;
                    return Ok(Action {
                        call: FunctionCall {
                            name: "while".to_string(),
                            args: vec![while_expr],
                            span: expr.span(),
                        },
                    });
                }
                Some("switch") => {
                    let switch_expr = interpret_switch_expr(&list[1..], expr.span(), templates)?;
                    return Ok(Action {
                        call: FunctionCall {
                            name: "switch".to_string(),
                            args: vec![switch_expr],
                            span: expr.span(),
                        },
                    });
                }
                Some("loop-for-count") => {
                    let lfc_expr =
                        interpret_loop_for_count_expr(&list[1..], expr.span(), templates)?;
                    return Ok(Action {
                        call: FunctionCall {
                            name: "loop-for-count".to_string(),
                            args: vec![lfc_expr],
                            span: expr.span(),
                        },
                    });
                }
                Some("progn$") => {
                    let progn_expr =
                        interpret_progn_dollar_expr(&list[1..], expr.span(), templates)?;
                    return Ok(Action {
                        call: FunctionCall {
                            name: "progn$".to_string(),
                            args: vec![progn_expr],
                            span: expr.span(),
                        },
                    });
                }
                Some("foreach") => {
                    let foreach_expr = interpret_foreach_expr(&list[1..], expr.span(), templates)?;
                    return Ok(Action {
                        call: FunctionCall {
                            name: "foreach".to_string(),
                            args: vec![foreach_expr],
                            span: expr.span(),
                        },
                    });
                }
                Some(
                    name @ ("do-for-fact"
                    | "do-for-all-facts"
                    | "delayed-do-for-all-facts"
                    | "any-factp"
                    | "find-fact"
                    | "find-all-facts"),
                ) => {
                    let name = name.to_string();
                    let query_expr =
                        interpret_query_action_expr(&name, &list[1..], expr.span(), templates)?;
                    return Ok(Action {
                        call: FunctionCall {
                            name,
                            args: vec![query_expr],
                            span: expr.span(),
                        },
                    });
                }
                _ => {}
            }
        }
    }
    let call = interpret_function_call(expr, templates)?;
    Ok(Action { call })
}

/// Parse a slot of a template fact, or one that a `modify` or `duplicate`
/// replaces.
///
/// The first element of the list is a slot name, which can be any symbol. A
/// name such as `if` must not be read as the start of a special form. A `=` that
/// no call follows stays, for the loader to refuse once it has read what comes
/// before it.
fn interpret_slot(expr: &SExpr, templates: Templates<'_>) -> Result<ActionExpr, InterpretError> {
    let Some(slot) = expr.as_list() else {
        return interpret_item(expr, templates);
    };
    let name = slot.first().and_then(SExpr::as_symbol).ok_or_else(|| {
        let span = slot.first().map_or(expr.span(), SExpr::span);
        InterpretError::expected("slot name (symbol)", span)
    })?;
    let values = slot[1..].iter().enumerate();
    let values = values.filter(|(index, value)| {
        value.as_symbol() != Some("=") || !slot.get(index + 2).is_some_and(is_call)
    });
    Ok(ActionExpr::FunctionCall(FunctionCall {
        name: name.to_owned(),
        args: interpret_items(values.map(|(_, value)| value), templates)?,
        span: expr.span(),
    }))
}

/// Parse a fact that an `assert` asserts.
///
/// If it is a template fact, its fields are slots, and a `=` in one of them
/// introduces a call. In an ordered fact the same list is a call, in which `=`
/// is an argument. The symbol stays if the relation is not a known template.
fn interpret_asserted_fact(
    expr: &SExpr,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    let Some([relation, fields @ ..]) = expr.as_list() else {
        return Err(InterpretError::expected("fact (list)", expr.span()));
    };
    let name = asserted_relation(relation)?;
    let args = if templates(name) {
        fields
            .iter()
            .map(|field| interpret_slot(field, templates))
            .collect::<Result<_, _>>()?
    } else {
        interpret_asserted_values(fields, templates)?
    };
    Ok(ActionExpr::FunctionCall(FunctionCall {
        name: name.to_owned(),
        args,
        span: expr.span(),
    }))
}

/// Interpret the fields of an asserted fact.
fn interpret_asserted_values(
    exprs: &[SExpr],
    templates: Templates<'_>,
) -> Result<Vec<ActionExpr>, InterpretError> {
    interpret_items(asserted_values(exprs)?, templates)
}

/// Interpret the fields of a fact or slot, or the actions of an `if`, `while`,
/// `loop-for-count`, `switch` or fact query.
fn interpret_items<'a>(
    items: impl IntoIterator<Item = &'a SExpr>,
    templates: Templates<'_>,
) -> Result<Vec<ActionExpr>, InterpretError> {
    let interpret = |expr| interpret_item(expr, templates);
    items.into_iter().map(interpret).collect()
}

/// Interpret an item of a form. To CLIPS, a wildcard or connective in its place is a
/// syntax error of the form, and not a missing operand.
fn interpret_item(expr: &SExpr, templates: Templates<'_>) -> Result<ActionExpr, InterpretError> {
    interpret_action_expr_inner(expr, templates).map_err(|error| match expr {
        SExpr::Atom(..) => error.into_syntax_error(),
        SExpr::List(..) => error,
    })
}

/// The values of an asserted fact or slot. As in CLIPS, a call may have a `=` in
/// front of it, which is not a value and cannot stand anywhere else.
fn asserted_values(exprs: &[SExpr]) -> Result<Vec<&SExpr>, InterpretError> {
    let mut values = Vec::with_capacity(exprs.len());
    let mut index = 0;
    while let Some(expr) = exprs.get(index) {
        let introduced = expr.as_symbol() == Some("=");
        values.push(if introduced {
            introduced_call(&exprs[index..])?
        } else {
            expr
        });
        index += 1 + usize::from(introduced);
    }
    Ok(values)
}

/// Interpret a function call expression.
fn interpret_function_call(
    expr: &SExpr,
    templates: Templates<'_>,
) -> Result<FunctionCall, InterpretError> {
    let list = expr
        .as_list()
        .ok_or_else(|| InterpretError::expected("function call (list)", expr.span()))?;

    if list.is_empty() {
        return Err(InterpretError {
            kind: InterpretErrorKind::FunctionName,
            ..InterpretError::invalid("empty function call", expr.span())
        });
    }

    let name = list[0]
        .as_symbol()
        .ok_or_else(|| {
            let kind = InterpretErrorKind::FunctionName;
            InterpretError::expected_with_kind("function name (symbol)", list[0].span(), kind)
        })?
        .to_string();

    // A bind target is a variable name, not an evaluated expression: it may
    // contain a colon, while such a name elsewhere can be a slot reference.
    let args = match &list[1..] {
        [target, values @ ..] if name == "bind" => {
            let target = match target.as_atom() {
                Some(Atom::SingleVar(_) | Atom::MultiVar(_)) => interpret_variable_name(target),
                _ => interpret_action_expr_inner(target, templates),
            };
            // CLIPS does not read what else is there, such as a call.
            let mut args = vec![target.map_err(InterpretError::into_syntax_error)?];
            args.extend(interpret_action_expr_sequence(values, templates)?);
            args
        }
        [target, slots @ ..] if matches!(name.as_str(), "modify" | "duplicate") => {
            let mut args = vec![interpret_action_expr_inner(target, templates)?];
            for slot in slots {
                args.push(interpret_slot(slot, templates)?);
            }
            args
        }
        facts if name == "assert" => facts
            .iter()
            .map(|expr| interpret_asserted_fact(expr, templates))
            .collect::<Result<_, _>>()?,
        operands => interpret_action_expr_sequence(operands, templates)?,
    };

    Ok(FunctionCall {
        name,
        args,
        span: expr.span(),
    })
}

/// What `$?*name*` denotes, as in CLIPS: `(expand$ ?*name*)`.
fn expanded_global(name: &str, span: Span) -> ActionExpr {
    ActionExpr::FunctionCall(FunctionCall {
        name: "expand$".to_owned(),
        args: vec![ActionExpr::GlobalVariable(name.to_owned(), span)],
        span,
    })
}

/// The name of a `?name` variable. The wildcard `?` is not one.
fn single_variable(expr: &SExpr) -> Option<&str> {
    match expr.as_atom()? {
        Atom::SingleVar(name) if !name.is_empty() => Some(name),
        _ => None,
    }
}

/// A variable by its whole name, which may contain colons.
fn interpret_variable_name(expr: &SExpr) -> Result<ActionExpr, InterpretError> {
    match expr.as_atom() {
        Some(Atom::SingleVar(name)) if !name.is_empty() => {
            Ok(ActionExpr::Variable(name.clone(), expr.span()))
        }
        Some(Atom::MultiVar(name)) if !name.is_empty() => {
            Ok(ActionExpr::Variable(format!("$?{name}"), expr.span()))
        }
        _ => Err(InterpretError::expected_with_kind(
            "a constant, variable or function call; a wildcard is none of them",
            expr.span(),
            InterpretErrorKind::ExpectedExpression,
        )),
    }
}

/// What a read of the variable `expr` denotes: for a name such as `x:n`, the
/// slot `n` of a query member `x`, if a query of that member encloses it and no
/// loop in between binds the whole name (see [`bind_loop_variable`]). The `$?`
/// spelling makes no difference.
fn interpret_variable_read(expr: &SExpr) -> Result<ActionExpr, InterpretError> {
    let (prefix, name) = match expr.as_atom() {
        Some(Atom::SingleVar(name)) => ("?", name),
        Some(Atom::MultiVar(name)) => ("$?", name),
        _ => return interpret_variable_name(expr),
    };
    let Some((member, slot)) = name
        .split_once(':')
        .filter(|(member, slot)| !member.is_empty() && !slot.is_empty())
    else {
        return interpret_variable_name(expr);
    };
    let span = expr.span();
    let mut member_end = span.start;
    prefix
        .chars()
        .chain(member.chars())
        .for_each(|ch| member_end.advance(ch));
    let mut slot_start = member_end;
    slot_start.advance(':');
    Ok(ActionExpr::FunctionCall(FunctionCall {
        name: FACT_SLOT_REF_FN.to_string(),
        args: vec![
            ActionExpr::Variable(
                member.to_owned(),
                Span::new(span.start, member_end, span.file_id),
            ),
            ActionExpr::Literal(LiteralValue {
                value: LiteralKind::Symbol(slot.to_owned()),
                span: Span::new(slot_start, span.end, span.file_id),
            }),
        ],
        span,
    }))
}

/// Let the body of a loop read its `variable` if the name contains a colon. As
/// CLIPS does when it has read a loop, take the variable, and `<variable>-index`
/// if `indexed`, by the whole name: the slot of a member of a query outside the
/// loop is hidden, and that of a query inside it is not.
fn bind_loop_variable(body: &mut [ActionExpr], variable: &str, indexed: bool) {
    let Some((member, name)) = variable.split_once(':') else {
        return;
    };
    let binds = |owner: &str, slot: &str| {
        owner == member && (slot == name || indexed && slot.strip_suffix("-index") == Some(name))
    };
    let mut pending: Vec<_> = body.iter_mut().collect();
    while let Some(expression) = pending.pop() {
        let local = match &*expression {
            ActionExpr::FunctionCall(call) => call
                .slot_reference()
                .filter(|(owner, slot)| binds(owner, slot))
                .map(|(_, slot)| ActionExpr::Variable(format!("{member}:{slot}"), call.span)),
            _ => None,
        };
        if let Some(local) = local {
            *expression = local;
        } else if let ActionExpr::QueryAction {
            bindings,
            query,
            body,
            ..
        } = expression
        {
            if !bindings.iter().any(|binding| binding.variable == member) {
                pending.push(query);
                pending.extend(body);
            }
            pending.extend(bindings.iter_mut().flat_map(|it| &mut it.restrictions));
        } else {
            expression.push_children_mut(&mut pending);
        }
    }
}

/// Interpret the bound or list of a loop that has no variable for it.
fn interpret_unnamed_operand(
    expr: &SExpr,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    interpret_action_expr_inner(expr, templates).map_err(|error| {
        let head = expr.as_list().map(|call| call.first());
        if head.is_some_and(|head| head.and_then(SExpr::as_symbol).is_none()) {
            // CLIPS looks for a variable or the name of a function.
            error.into_syntax_error()
        } else {
            error
        }
    })
}

/// Interpret every expression in an argument list or body.
fn interpret_action_expr_sequence(
    exprs: &[SExpr],
    templates: Templates<'_>,
) -> Result<Vec<ActionExpr>, InterpretError> {
    exprs
        .iter()
        .map(|expr| interpret_action_expr_inner(expr, templates))
        .collect()
}

/// Interpret a CLIPS `(if <cond> then <action>* [else <action>*])` form.
///
/// The S-expression list has already had its head `if` consumed — `rest` is
/// the remaining elements: `[<cond>, then, <action>*, [else, <action>*]]`.
fn interpret_if_expr(
    rest: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    let (condition, rest) = rest
        .split_first()
        .ok_or_else(|| InterpretError::missing_operand("condition in (if ...)", span))?;
    let condition = interpret_action_expr_inner(condition, templates)?;

    // There must be exactly one complete expression before `then`.
    let (then, branches) = rest
        .split_first()
        .ok_or_else(|| InterpretError::missing("then keyword in (if ... then ...)", span))?;
    if then.as_symbol() != Some("then") {
        return Err(InterpretError::expected(
            "'then' immediately after the if-condition",
            then.span(),
        ));
    }

    // Elements after `then` until `else` (or end) are the then-branch actions.
    let else_pos = branches
        .iter()
        .position(|e| e.as_symbol() == Some("else"))
        .unwrap_or(branches.len());
    let (then_branch, else_branch) = branches.split_at(else_pos);
    let then_actions = interpret_items(then_branch, templates)?;
    let mut else_actions = interpret_items(else_branch.get(1..).unwrap_or_default(), templates)?;
    if else_branch.len() == 1 {
        // CLIPS reads an `else` without actions as `else (progn)`, which is not
        // the same expression as an `if` without `else`.
        else_actions.push(ActionExpr::FunctionCall(FunctionCall {
            name: "progn".to_string(),
            args: Vec::new(),
            span,
        }));
    }

    Ok(ActionExpr::If {
        condition: Box::new(condition),
        then_actions,
        else_actions,
        span,
    })
}

/// The actions of a `while` or `loop-for-count` after its condition or range. As
/// in CLIPS, only a list can follow without a `do`.
fn interpret_loop_body(
    name: &str,
    rest: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<Vec<ActionExpr>, InterpretError> {
    let body = match rest {
        [first, body @ ..] if first.as_symbol() == Some("do") => body,
        [SExpr::List(..), ..] => rest,
        [] => {
            return Err(InterpretError::missing(
                &format!("`do` or an action in parentheses in ({name} ...)"),
                span,
            ));
        }
        [other, ..] => {
            return Err(InterpretError::expected(
                &format!("`do` or an action in parentheses in ({name} ...)"),
                other.span(),
            ));
        }
    };
    interpret_items(body, templates)
}

/// Interpret a CLIPS `(while <cond> do <action>*)` form.
///
/// `rest` is the elements after the `while` keyword.
fn interpret_while_expr(
    rest: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    let (condition, rest) = rest
        .split_first()
        .ok_or_else(|| InterpretError::missing_operand("condition in (while ...)", span))?;
    let condition = interpret_action_expr_inner(condition, templates)?;

    let body = interpret_loop_body("while", rest, span, templates)?;

    Ok(ActionExpr::While {
        condition: Box::new(condition),
        body,
        span,
    })
}

/// Interpret a CLIPS `(switch <expr> (case <value> then <action>*)* [(default <action>*)])` form.
/// No clause can follow the `default`.
///
/// `rest` is the elements after the `switch` keyword.
fn interpret_switch_expr(
    rest: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    let (discriminant, clauses) = rest
        .split_first()
        .ok_or_else(|| InterpretError::missing_operand("expression in (switch ...)", span))?;
    let discriminant = interpret_action_expr_inner(discriminant, templates)?;

    let mut cases = Vec::new();
    let mut default = None;

    for clause in clauses {
        let clause_list = clause
            .as_list()
            .ok_or_else(|| InterpretError::expected("case or default clause", clause.span()))?;

        if clause_list.is_empty() {
            return Err(InterpretError::expected(
                "case or default clause",
                clause.span(),
            ));
        }

        match clause_list[0].as_symbol() {
            Some("case" | "default") if default.is_some() => {
                return Err(InterpretError::invalid(
                    "clause after the default clause in switch",
                    clause.span(),
                ));
            }
            Some("case") => {
                // (case <value> then <action>*)
                let [value, rest @ ..] = &clause_list[1..] else {
                    return Err(InterpretError::missing_operand(
                        "value in case clause",
                        clause.span(),
                    ));
                };
                let case_value = interpret_action_expr_inner(value, templates)?;
                let [then, actions @ ..] = rest else {
                    return Err(InterpretError::missing(
                        "'then' keyword in case clause",
                        clause.span(),
                    ));
                };
                if then.as_symbol() != Some("then") {
                    return Err(InterpretError::expected(
                        "'then' keyword after case value",
                        then.span(),
                    ));
                }
                let actions = interpret_items(actions, templates)?;
                cases.push((case_value, actions));
            }
            Some("default") => {
                let actions = interpret_items(&clause_list[1..], templates)?;
                default = Some(actions);
            }
            _ => {
                return Err(InterpretError::expected(
                    "case or default clause",
                    clause.span(),
                ));
            }
        }
    }

    Ok(ActionExpr::Switch {
        expr: Box::new(discriminant),
        cases,
        default,
        span,
    })
}

/// Interpret a CLIPS `(loop-for-count ...)` form.
///
/// `rest` is the elements after the `loop-for-count` keyword.
/// Forms:
///   `(loop-for-count (?var start end) do <action>*)`
///   `(loop-for-count (?var end) do <action>*)`
///   `(loop-for-count end do <action>*)`
fn interpret_loop_for_count_expr(
    rest: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    if rest.is_empty() {
        return Err(InterpretError::missing_operand(
            "loop bound in (loop-for-count ...)",
            span,
        ));
    }

    let default_start = ActionExpr::Literal(LiteralValue {
        value: LiteralKind::Integer(1),
        span: rest[0].span(),
    });
    // A list that starts with a variable is a range, and any other list is a
    // call.
    let range = rest[0].as_list().and_then(|range| {
        let (variable, bounds) = range.split_first()?;
        Some((single_variable(variable)?.to_owned(), bounds))
    });
    let (var_name, start_expr, end_expr) = match range {
        Some((_, [])) => {
            return Err(InterpretError::missing_operand(
                "end index after loop variable",
                rest[0].span(),
            ));
        }
        Some((name, [end])) => (
            Some(name),
            default_start,
            interpret_action_expr_inner(end, templates)?,
        ),
        Some((name, [start, end])) => {
            let start = interpret_action_expr_inner(start, templates)?;
            (
                Some(name),
                start,
                interpret_action_expr_inner(end, templates)?,
            )
        }
        Some((_, [_, _, extra, ..])) => {
            return Err(InterpretError::invalid(
                "loop-for-count spec must be (?var end) or (?var start end)",
                extra.span(),
            ));
        }
        None => (
            None,
            default_start,
            interpret_unnamed_operand(&rest[0], templates)?,
        ),
    };

    let mut body = interpret_loop_body("loop-for-count", &rest[1..], span, templates)?;
    if let Some(name) = &var_name {
        bind_loop_variable(&mut body, name, false);
    }

    Ok(ActionExpr::LoopForCount {
        var_name,
        start: Box::new(start_expr),
        end: Box::new(end_expr),
        body,
        span,
    })
}

/// Interpret a CLIPS `(progn$ (?var <expr>) <action>*)` or
/// `(progn$ <expr> <action>*)` form.
///
/// `rest` is the elements after the `progn$` keyword.
fn interpret_progn_dollar_expr(
    rest: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    let Some((first, body)) = rest.split_first() else {
        return Err(InterpretError::missing_operand(
            "list in (progn$ ...)",
            span,
        ));
    };
    // A list that starts with a variable is a binding spec, and any other list
    // is a call.
    let spec = first.as_list().and_then(|spec| {
        let (variable, list) = spec.split_first()?;
        Some((single_variable(variable)?, list))
    });
    let (var_name, list_expr) = match spec {
        Some((_, [])) => {
            return Err(InterpretError::missing_operand(
                "list expression in progn$ spec",
                first.span(),
            ));
        }
        Some((name, [list])) => (name, interpret_action_expr_inner(list, templates)?),
        Some((_, [_, extra, ..])) => {
            return Err(InterpretError::invalid(
                "progn$ spec must contain exactly one list expression after ?variable",
                extra.span(),
            ));
        }
        None => (UNNAMED_FIELD, interpret_unnamed_operand(first, templates)?),
    };

    // The remaining elements are body actions: progn$ has no `do` delimiter.
    let mut body = interpret_action_expr_sequence(body, templates)?;
    bind_loop_variable(&mut body, var_name, true);

    Ok(ActionExpr::Progn {
        var_name: var_name.to_owned(),
        list_expr: Box::new(list_expr),
        body,
        span,
        foreach: false,
    })
}

/// Interpret a CLIPS `(foreach ?var <expr> <action>*)` form.
///
/// `rest` is the elements after the `foreach` keyword.
/// This is semantically equivalent to `progn$` but uses a different syntax.
fn interpret_foreach_expr(
    rest: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    // foreach ?var <expr> <action>*
    if rest.is_empty() {
        return Err(InterpretError::missing(
            "?variable and list expression in (foreach ...)",
            span,
        ));
    }

    let var_name = single_variable(&rest[0])
        .ok_or_else(|| InterpretError::expected("?variable in foreach", rest[0].span()))?
        .to_owned();

    let list_expr = rest
        .get(1)
        .ok_or_else(|| InterpretError::missing_operand("list expression in foreach", span))?;
    let list_expr = interpret_action_expr_inner(list_expr, templates)?;

    // As in progn$, there is no `do` before the actions.
    let mut body = interpret_action_expr_sequence(&rest[2..], templates)?;
    bind_loop_variable(&mut body, &var_name, true);

    Ok(ActionExpr::Progn {
        var_name,
        list_expr: Box::new(list_expr),
        body,
        span,
        foreach: true,
    })
}

/// Interpret a CLIPS fact-query macro form.
///
/// Handles: `do-for-fact`, `do-for-all-facts`, `delayed-do-for-all-facts`,
/// `any-factp`, `find-fact`, and `find-all-facts`.
///
/// `name` is the macro keyword that was already consumed. `rest` is the
/// remaining elements: `[<binding-list>, <query>, <action>*]`.
/// For query-only forms (`any-factp`, `find-fact`, `find-all-facts`) there
/// are no trailing action elements.
fn interpret_query_action_expr(
    name: &str,
    rest: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    if rest.len() < 2 {
        return Err(InterpretError::missing(
            &format!("binding list and query in ({name} ...)"),
            span,
        ));
    }

    // Each member has one or more template restriction expressions.
    let binding_list = rest[0].as_list().ok_or_else(|| {
        InterpretError::expected(
            &format!("binding list ((?var restriction ...) ...) in ({name} ...)"),
            rest[0].span(),
        )
    })?;
    if binding_list.is_empty() {
        return Err(InterpretError::missing(
            "at least one query member binding",
            rest[0].span(),
        ));
    }

    let mut bindings = Vec::with_capacity(binding_list.len());
    let mut member_names = std::collections::HashSet::with_capacity(binding_list.len());
    for binding_expr in binding_list {
        let pair = binding_expr.as_list().ok_or_else(|| {
            InterpretError::expected(
                "(?variable restriction ...) binding specification",
                binding_expr.span(),
            )
        })?;

        let member_expr = pair.first().ok_or_else(|| {
            InterpretError::missing(
                "?variable and template restriction in query binding",
                binding_expr.span(),
            )
        })?;
        let var_name = single_variable(member_expr).ok_or_else(|| {
            InterpretError::expected(
                "named single-field query member (?name)",
                member_expr.span(),
            )
        })?;
        // A slot reference such as `?f:n` splits at its first colon.
        if var_name.contains(':') {
            return Err(InterpretError::invalid(
                &format!("query member ?{var_name}: its name cannot contain a colon"),
                member_expr.span(),
            ));
        }
        if !member_names.insert(var_name) {
            let message = format!("duplicate query member ?{var_name} in ({name} ...)");
            return Err(InterpretError {
                kind: InterpretErrorKind::DuplicateQueryMember,
                ..InterpretError::invalid(&message, member_expr.span())
            });
        }

        if pair.len() == 1 {
            return Err(InterpretError::missing(
                "at least one template restriction in query binding",
                binding_expr.span(),
            ));
        }
        bindings.push(QueryBinding {
            variable: var_name.to_owned(),
            restrictions: interpret_action_expr_sequence(&pair[1..], templates)?,
            span: binding_expr.span(),
        });
    }

    let query = interpret_action_expr_inner(&rest[1], templates)?;

    // Result-only queries have exactly one predicate and no body.
    let body_exprs = &rest[2..];
    if matches!(name, "any-factp" | "find-fact" | "find-all-facts") && !body_exprs.is_empty() {
        return Err(InterpretError::invalid(
            &format!("{name} does not accept body expressions after its query predicate"),
            body_exprs[0].span(),
        ));
    }
    let body = interpret_items(body_exprs, templates)?;

    Ok(ActionExpr::QueryAction {
        name: name.to_string(),
        bindings,
        query: Box::new(query),
        body,
        span,
    })
}

/// Interpret one expression using the same syntax as rule action operands.
///
/// Checks the shared nesting limit before recursively interpreting a manually
/// constructed S-expression, as [`interpret_constructs`] does for constructs.
///
/// # Errors
/// Returns an error for malformed expression syntax or excessive nesting.
pub fn interpret_action_expr(expr: &SExpr) -> Result<ActionExpr, InterpretError> {
    interpret_action_expr_with(expr, NO_TEMPLATES)
}

/// Like [`interpret_action_expr`], where some deftemplates are known.
///
/// # Errors
/// Returns an error for malformed expression syntax or excessive nesting.
pub fn interpret_action_expr_with(
    expr: &SExpr,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    if let Some((depth, span)) = expr.nesting_depth_violation() {
        return Err(InterpretError::nesting_depth_exceeded(depth, span));
    }
    interpret_action_expr_inner(expr, templates)
}

/// Interpret a sequence of operands, using the same syntax as rule action
/// arguments. Every element passes the shared nesting check first.
///
/// # Errors
/// Returns an error for malformed expression syntax or excessive nesting.
pub fn interpret_action_exprs(exprs: &[SExpr]) -> Result<Vec<ActionExpr>, InterpretError> {
    for expr in exprs {
        if let Some((depth, span)) = expr.nesting_depth_violation() {
            return Err(InterpretError::nesting_depth_exceeded(depth, span));
        }
    }
    interpret_action_expr_sequence(exprs, NO_TEMPLATES)
}

/// Interpret the fields of an ordered fact, or of one slot of a template fact, as
/// `assert` does: a `=` may introduce a call, and is no value by itself. Every
/// element passes the shared nesting check first.
///
/// # Errors
/// Returns an error for malformed expression syntax or excessive nesting.
pub fn interpret_asserted_fields(
    exprs: &[SExpr],
    templates: Templates<'_>,
) -> Result<Vec<ActionExpr>, InterpretError> {
    for expr in exprs {
        if let Some((depth, span)) = expr.nesting_depth_violation() {
            return Err(InterpretError::nesting_depth_exceeded(depth, span));
        }
    }
    interpret_asserted_values(exprs, templates)
}

/// Interpret an expression after the containing source has passed depth checks.
fn interpret_action_expr_inner(
    expr: &SExpr,
    templates: Templates<'_>,
) -> Result<ActionExpr, InterpretError> {
    // Check if it's a list (nested function call or special form)
    if let Some(list) = expr.as_list() {
        // Detect the `(if ...)` special form.
        if !list.is_empty() && list[0].as_symbol() == Some("if") {
            return interpret_if_expr(&list[1..], expr.span(), templates);
        }
        // Detect loop special forms.
        if !list.is_empty() {
            match list[0].as_symbol() {
                Some("while") => return interpret_while_expr(&list[1..], expr.span(), templates),
                Some("loop-for-count") => {
                    return interpret_loop_for_count_expr(&list[1..], expr.span(), templates)
                }
                Some("switch") => return interpret_switch_expr(&list[1..], expr.span(), templates),
                Some("progn$") => {
                    return interpret_progn_dollar_expr(&list[1..], expr.span(), templates)
                }
                Some("foreach") => {
                    return interpret_foreach_expr(&list[1..], expr.span(), templates)
                }
                Some(
                    name @ ("do-for-fact"
                    | "do-for-all-facts"
                    | "delayed-do-for-all-facts"
                    | "any-factp"
                    | "find-fact"
                    | "find-all-facts"),
                ) => {
                    let name = name.to_string();
                    return interpret_query_action_expr(&name, &list[1..], expr.span(), templates);
                }
                _ => {}
            }
        }
        let call = interpret_function_call(expr, templates)?;
        return Ok(ActionExpr::FunctionCall(call));
    }

    // Must be an atom
    let atom = expr
        .as_atom()
        .ok_or_else(|| InterpretError::expected("action expression", expr.span()))?;

    match atom {
        Atom::Integer(n) => Ok(ActionExpr::Literal(LiteralValue {
            value: LiteralKind::Integer(*n),
            span: expr.span(),
        })),
        Atom::Float(f) => Ok(ActionExpr::Literal(LiteralValue {
            value: LiteralKind::Float(*f),
            span: expr.span(),
        })),
        Atom::String(s) => Ok(ActionExpr::Literal(LiteralValue {
            value: LiteralKind::String(s.clone()),
            span: expr.span(),
        })),
        Atom::Symbol(s) => Ok(ActionExpr::Literal(LiteralValue {
            value: LiteralKind::Symbol(s.clone()),
            span: expr.span(),
        })),
        Atom::InstanceName(name) => Ok(ActionExpr::Literal(LiteralValue {
            value: LiteralKind::InstanceName(name.clone()),
            span: expr.span(),
        })),
        Atom::SingleVar(_) | Atom::MultiVar(_) => interpret_variable_read(expr),
        Atom::GlobalVar(name) => Ok(ActionExpr::GlobalVariable(name.clone(), expr.span())),
        Atom::MultiGlobalVar(name) => Ok(expanded_global(name, expr.span())),
        Atom::Connective(_) => Err(InterpretError {
            kind: InterpretErrorKind::ExpectedExpression,
            ..InterpretError::invalid("connectives not allowed in actions", expr.span())
        }),
    }
}

// ============================================================================
// Template slot interpretation
// ============================================================================

/// Interpret a slot definition in a deftemplate.
fn interpret_slot_definition(
    expr: &SExpr,
    templates: Templates<'_>,
) -> Result<SlotDefinition, InterpretError> {
    let list = expr
        .as_list()
        .ok_or_else(|| InterpretError::expected("slot definition (list)", expr.span()))?;

    if list.is_empty() {
        return Err(InterpretError::invalid(
            "empty slot definition",
            expr.span(),
        ));
    }

    let keyword = list[0].as_symbol().ok_or_else(|| {
        InterpretError::expected(
            "slot keyword (slot, multislot, field, or multifield)",
            list[0].span(),
        )
    })?;

    let (slot_type, name_idx) = match keyword {
        "slot" | "field" => (SlotType::Single, 1),
        "multislot" | "multifield" => (SlotType::Multi, 1),
        _ => {
            return Err(InterpretError::invalid(
                "expected 'slot', 'multislot', 'field', or 'multifield'",
                list[0].span(),
            ))
        }
    };

    if list.len() < name_idx + 1 {
        return Err(InterpretError::missing("slot name", expr.span()));
    }

    let name = list[name_idx]
        .as_symbol()
        .ok_or_else(|| InterpretError::expected("slot name (symbol)", list[name_idx].span()))?
        .to_string();

    let slot_attributes::Attributes {
        allowed_types,
        constraints,
        default,
    } = slot_attributes::interpret_attributes(&list[name_idx + 1..], slot_type, templates)?;

    Ok(SlotDefinition {
        name,
        slot_type,
        allowed_types,
        constraints,
        default,
        span: expr.span(),
    })
}

fn interpret_slot_types(
    values: &[SExpr],
    span: Span,
) -> Result<Option<Vec<SlotValueType>>, InterpretError> {
    if values.len() == 1
        && matches!(values[0].as_atom(), Some(Atom::SingleVar(name)) if name == "VARIABLE")
    {
        return Ok(None);
    }
    if values.is_empty() {
        return Err(InterpretError::missing("type name", span));
    }
    let mut types: Vec<SlotValueType> = Vec::new();
    for value in values {
        use SlotValueType::{
            ExternalAddress, FactAddress, Float, InstanceName, Integer, String, Symbol,
        };
        let kinds: &[_] = match value.as_symbol() {
            Some("SYMBOL") => &[Symbol],
            Some("STRING") => &[String],
            Some("INTEGER") => &[Integer],
            Some("FLOAT") => &[Float],
            Some("NUMBER") => &[Integer, Float],
            Some("LEXEME") => &[Symbol, String],
            Some("EXTERNAL-ADDRESS") => &[ExternalAddress],
            Some("INSTANCE-NAME") => &[InstanceName],
            Some("FACT-ADDRESS") => &[FactAddress],
            _ => return Err(InterpretError::invalid("unsupported slot type; expected SYMBOL, STRING, INTEGER, FLOAT, NUMBER, LEXEME, INSTANCE-NAME, FACT-ADDRESS, or EXTERNAL-ADDRESS", value.span())),
        };
        // NUMBER and LEXEME stand for two types each.
        if kinds.iter().any(|kind| types.contains(kind)) {
            return Err(InterpretError::invalid(
                "slot type: it overlaps an earlier type of the slot",
                value.span(),
            ));
        }
        types.extend_from_slice(kinds);
    }
    types.sort_unstable();
    Ok(Some(types))
}

// ============================================================================
// Fact body interpretation
// ============================================================================

/// Interpret a fact body in a deffacts.
fn interpret_fact_body(expr: &SExpr, templates: Templates<'_>) -> Result<FactBody, InterpretError> {
    let list = expr
        .as_list()
        .ok_or_else(|| InterpretError::expected("fact (list)", expr.span()))?;

    if list.is_empty() {
        return Err(InterpretError::invalid("empty fact", expr.span()));
    }

    let name = asserted_relation(&list[0])?.to_string();

    if is_template_style_fields(&list[1..]) {
        // Special forms can contain lists that are not expressions by
        // themselves, such as the variable specification in loop-for-count.
        // If slot parsing fails, retain a valid ordered expression instead.
        // A registered template still rejects positional fields in the loader.
        let is_template = templates(&name);
        interpret_template_fact(name.clone(), &list[1..], expr.span(), templates).or_else(|error| {
            interpret_ordered_fact(name, &list[1..], expr.span(), templates).map_err(|ordered| {
                if is_template {
                    error
                } else {
                    ordered
                }
            })
        })
    } else {
        interpret_ordered_fact(name, &list[1..], expr.span(), templates)
    }
}

fn interpret_template_fact(
    template: String,
    slot_exprs: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<FactBody, InterpretError> {
    let mut slot_values = Vec::with_capacity(slot_exprs.len());
    for slot_expr in slot_exprs {
        slot_values.push(interpret_fact_slot_value(slot_expr, templates)?);
    }

    Ok(FactBody::Template(TemplateFactBody {
        template,
        slot_values,
        span,
    }))
}

fn interpret_fact_slot_value(
    slot_expr: &SExpr,
    templates: Templates<'_>,
) -> Result<FactSlotValue, InterpretError> {
    let slot_list = slot_expr
        .as_list()
        .ok_or_else(|| InterpretError::expected("slot value (list)", slot_expr.span()))?;

    if slot_list.is_empty() {
        return Err(InterpretError::invalid(
            "empty slot value",
            slot_expr.span(),
        ));
    }

    let slot_name = slot_list[0]
        .as_symbol()
        .ok_or_else(|| InterpretError::expected("slot name (symbol)", slot_list[0].span()))?
        .to_string();

    Ok(FactSlotValue {
        name: slot_name,
        values: interpret_fact_values(&slot_list[1..], templates)?,
        ordered_expression: interpret_action_expr_inner(slot_expr, templates)
            .ok()
            .map(Box::new),
        span: slot_expr.span(),
    })
}

fn interpret_ordered_fact(
    relation: String,
    value_exprs: &[SExpr],
    span: Span,
    templates: Templates<'_>,
) -> Result<FactBody, InterpretError> {
    Ok(FactBody::Ordered(OrderedFactBody {
        relation,
        values: interpret_fact_values(value_exprs, templates)?,
        span,
    }))
}

/// Interpret the values of a fact body or of one of its slots.
fn interpret_fact_values(
    exprs: &[SExpr],
    templates: Templates<'_>,
) -> Result<Vec<FactValue>, InterpretError> {
    let values = asserted_values(exprs)?;
    values
        .into_iter()
        .map(|expr| interpret_fact_value(expr, templates))
        .collect()
}

/// Interpret a value in a fact body.
fn interpret_fact_value(
    expr: &SExpr,
    templates: Templates<'_>,
) -> Result<FactValue, InterpretError> {
    if expr.as_list().is_some() {
        return interpret_action_expr_inner(expr, templates)
            .map(Box::new)
            .map(FactValue::Expression);
    }
    let atom = expr
        .as_atom()
        .ok_or_else(|| InterpretError::expected("fact value (atom)", expr.span()))?;

    match atom {
        Atom::Integer(n) => Ok(FactValue::Literal(LiteralValue {
            value: LiteralKind::Integer(*n),
            span: expr.span(),
        })),
        Atom::Float(f) => Ok(FactValue::Literal(LiteralValue {
            value: LiteralKind::Float(*f),
            span: expr.span(),
        })),
        Atom::String(s) => Ok(FactValue::Literal(LiteralValue {
            value: LiteralKind::String(s.clone()),
            span: expr.span(),
        })),
        Atom::Symbol(s) => Ok(FactValue::Literal(LiteralValue {
            value: LiteralKind::Symbol(s.clone()),
            span: expr.span(),
        })),
        Atom::InstanceName(name) => Ok(FactValue::Literal(LiteralValue {
            value: LiteralKind::InstanceName(name.clone()),
            span: expr.span(),
        })),
        Atom::SingleVar(name) if !name.is_empty() => {
            Ok(FactValue::Variable(name.clone(), expr.span()))
        }
        Atom::MultiVar(name) if !name.is_empty() => {
            Ok(FactValue::Variable(format!("$?{name}"), expr.span()))
        }
        Atom::SingleVar(_) | Atom::MultiVar(_) => Err(InterpretError::invalid(
            "wildcard not allowed in facts",
            expr.span(),
        )),
        Atom::GlobalVar(name) => Ok(FactValue::GlobalVariable(name.clone(), expr.span())),
        Atom::MultiGlobalVar(name) => {
            let expansion = expanded_global(name, expr.span());
            Ok(FactValue::Expression(Box::new(expansion)))
        }
        Atom::Connective(_) => Err(InterpretError::invalid(
            "connectives not allowed in facts",
            expr.span(),
        )),
    }
}

// ============================================================================
// Helper functions
// ============================================================================

/// Suggests a keyword based on edit distance.
fn suggest_keyword(input: &str) -> Vec<String> {
    let known = [
        "defrule",
        "deftemplate",
        "deffacts",
        "deffunction",
        "defglobal",
        "defmodule",
    ];

    let mut suggestions = Vec::new();

    for &keyword in &known {
        if edit_distance(input, keyword) <= 2 {
            suggestions.push(format!("did you mean '{keyword}'?"));
        }
    }

    if suggestions.is_empty() {
        suggestions.push("valid keywords: defrule, deftemplate, deffacts".to_string());
    }

    suggestions
}

/// Computes Levenshtein edit distance between two strings.
fn edit_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();

    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }

    let mut prev_row: Vec<usize> = (0..=n).collect();
    let mut curr_row = vec![0; n + 1];

    for i in 1..=m {
        curr_row[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            curr_row[j] = (prev_row[j] + 1)
                .min(curr_row[j - 1] + 1)
                .min(prev_row[j - 1] + cost);
        }
        std::mem::swap(&mut prev_row, &mut curr_row);
    }

    prev_row[n]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sexpr::{parse_sexprs, MAX_SEXPR_NESTING_DEPTH};
    use crate::span::FileId;
    use proptest::prelude::*;

    fn file() -> FileId {
        FileId(0)
    }

    fn maximum_depth_action_construct() -> String {
        let action_depth = MAX_SEXPR_NESTING_DEPTH - 1;
        let mut source = String::from("(deffunction depth-safe () ");
        for _ in 0..action_depth {
            source.push_str("(+ 1 ");
        }
        source.push('1');
        source.extend(std::iter::repeat(')').take(action_depth));
        source.push(')');
        source
    }

    #[test]
    fn fr_robust_001_stage2_rejects_programmatic_over_limit_tree() {
        let mut parsed = parse_sexprs("leaf", file());
        let mut expr = parsed.exprs.pop().expect("leaf expression");
        let span = expr.span();
        for _ in 0..=MAX_SEXPR_NESTING_DEPTH {
            expr = SExpr::List(vec![expr], span);
        }

        let result = interpret_constructs(&[expr], &InterpreterConfig::default());

        assert!(result.constructs.is_empty());
        assert_eq!(result.errors.len(), 1);
        assert_eq!(
            result.errors[0].kind,
            InterpretErrorKind::NestingDepthExceeded
        );
        assert_eq!(
            result.errors[0].message,
            nesting_depth_message(MAX_SEXPR_NESTING_DEPTH + 1)
        );
    }

    #[test]
    fn fr_robust_001_stage2_maximum_depth_parses_and_drops_on_small_stack() {
        const CHILD_ENV: &str = "FERRIC_ROBUST_001_STAGE2_SMALL_STACK_CHILD";
        const TEST_NAME: &str =
            "stage2::tests::fr_robust_001_stage2_maximum_depth_parses_and_drops_on_small_stack";

        if std::env::var_os(CHILD_ENV).is_some() {
            std::thread::Builder::new()
                .name("fr-robust-001-stage2-stack".to_string())
                // Rust's debug-build Stage 2 frames are substantially larger
                // than optimized frames. One MiB remains deliberately small
                // relative to common multi-megabyte native thread stacks.
                .stack_size(1024 * 1024)
                .spawn(|| {
                    let parsed = parse_sexprs(&maximum_depth_action_construct(), file());
                    assert!(
                        parsed.errors.is_empty(),
                        "documented maximum must parse: {:?}",
                        parsed.errors
                    );
                    let interpreted =
                        interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
                    assert!(
                        interpreted.errors.is_empty(),
                        "documented maximum must interpret: {:?}",
                        interpreted.errors
                    );
                    assert_eq!(interpreted.constructs.len(), 1);
                    drop(interpreted);
                    drop(parsed);
                })
                .expect("small-stack Stage 2 thread must start")
                .join()
                .expect("maximum-depth Stage 2 thread must not panic");
            return;
        }

        let status =
            std::process::Command::new(std::env::current_exe().expect("current test executable"))
                .args(["--exact", TEST_NAME, "--nocapture"])
                .env(CHILD_ENV, "1")
                .status()
                .expect("isolated Stage 2 test subprocess must start");

        assert!(
            status.success(),
            "maximum-depth Stage 2 work must not abort the isolated subprocess: {status}"
        );
    }

    /// Strategy that produces valid CLIPS identifiers: a letter followed by up to 10
    /// alphanumeric-or-underscore characters.
    fn arb_identifier() -> impl Strategy<Value = String> {
        "[a-zA-Z][a-zA-Z0-9_]{0,10}".prop_filter("not a reserved keyword", |s| {
            !matches!(
                s.as_str(),
                "defrule"
                    | "deftemplate"
                    | "deffacts"
                    | "deffunction"
                    | "defglobal"
                    | "defmodule"
                    | "defgeneric"
                    | "defmethod"
                    | "declare"
                    | "salience"
                    | "slot"
                    | "multislot"
                    | "not"
                    | "and"
                    | "or"
                    | "test"
                    | "exists"
                    | "forall"
                    | "logical"
                    | "if"
                    | "while"
                    | "switch"
                    | "foreach"
            )
        })
    }

    proptest! {
        /// Panic-safety invariant: interpret_constructs must never panic on any input
        /// produced by parse_sexprs, even if it returns errors.  This validates the
        /// robustness contract of the entire Stage 2 pipeline.
        #[test]
        fn interpret_never_panics(source in "([a-zA-Z0-9?$_\\-]+ ?){0,10}") {
            let parsed = parse_sexprs(&source, file());
            let config = InterpreterConfig::default();
            // The call itself is the assertion — we must not panic
            let _result = interpret_constructs(&parsed.exprs, &config);
        }

        /// Postcondition: a well-formed `(defrule NAME (PAT) => (ACT))` must parse
        /// without errors and produce exactly one Rule construct whose name matches.
        #[test]
        fn valid_defrule_parses_successfully(
            name in arb_identifier(),
            pat in arb_identifier(),
            act in arb_identifier(),
        ) {
            let source = format!("(defrule {name} ({pat}) => ({act}))");
            let parsed = parse_sexprs(&source, file());
            let config = InterpreterConfig::default();
            let result = interpret_constructs(&parsed.exprs, &config);
            // A syntactically correct defrule must produce no interpreter errors
            prop_assert!(result.errors.is_empty(),
                "valid defrule produced errors: {:?}", result.errors);
            // Exactly one construct must be emitted
            prop_assert_eq!(result.constructs.len(), 1,
                "expected exactly 1 construct, got {}", result.constructs.len());
            // That construct must be a Rule
            let Construct::Rule(ref rule) = result.constructs[0] else {
                return Err(TestCaseError::fail("expected Construct::Rule"));
            };
            // The rule name must match the generated identifier
            prop_assert_eq!(&rule.name, &name,
                "rule name must round-trip through parsing");
        }

        /// Postcondition: a well-formed `(deftemplate NAME (slot SLOT_NAME))` must parse
        /// without errors and produce a Template construct with correct name and slot.
        #[test]
        fn valid_deftemplate_parses_successfully(
            name in arb_identifier(),
            slot_name in arb_identifier(),
        ) {
            let source = format!("(deftemplate {name} (slot {slot_name}))");
            let parsed = parse_sexprs(&source, file());
            let config = InterpreterConfig::default();
            let result = interpret_constructs(&parsed.exprs, &config);
            // A well-formed deftemplate must produce no interpreter errors
            prop_assert!(result.errors.is_empty(),
                "valid deftemplate produced errors: {:?}", result.errors);
            // Exactly one construct
            prop_assert_eq!(result.constructs.len(), 1,
                "expected exactly 1 construct");
            // Must be a Template construct
            let Construct::Template(ref tmpl) = result.constructs[0] else {
                return Err(TestCaseError::fail("expected Construct::Template"));
            };
            // Template name must round-trip
            prop_assert_eq!(&tmpl.name, &name,
                "template name must match generated identifier");
            // The single slot must be present with the correct name
            prop_assert_eq!(tmpl.slots.len(), 1,
                "template must have exactly one slot");
            prop_assert_eq!(&tmpl.slots[0].name, &slot_name,
                "slot name must match generated identifier");
        }

        /// Invariant: the salience value declared in a defrule is preserved verbatim
        /// through Stage 2 interpretation; no clamping or alteration must occur.
        #[test]
        fn salience_value_preserved(
            name in arb_identifier(),
            pat in arb_identifier(),
            act in arb_identifier(),
            salience in -10000i32..=10000i32,
        ) {
            let source = format!(
                "(defrule {name} (declare (salience {salience})) ({pat}) => ({act}))"
            );
            let parsed = parse_sexprs(&source, file());
            let config = InterpreterConfig::default();
            let result = interpret_constructs(&parsed.exprs, &config);
            // A valid defrule with declare/salience must not produce errors
            prop_assert!(result.errors.is_empty(),
                "defrule with salience produced errors: {:?}", result.errors);
            prop_assert_eq!(result.constructs.len(), 1);
            let Construct::Rule(ref rule) = result.constructs[0] else {
                return Err(TestCaseError::fail("expected Construct::Rule"));
            };
            // The salience stored on the rule must equal the declared value exactly
            prop_assert_eq!(rule.salience, salience,
                "salience must be preserved without alteration");
            prop_assert!(rule.salience_expression.is_none());
            prop_assert!(!rule.auto_focus);
        }

        /// Postcondition: a well-formed `(deffacts NAME (fact1) (fact2))` must parse
        /// without errors and produce a Facts construct with the correct name and fact
        /// count.
        #[test]
        fn valid_deffacts_parses_successfully(
            name in arb_identifier(),
            fact1 in arb_identifier(),
            fact2 in arb_identifier(),
        ) {
            let source = format!("(deffacts {name} ({fact1}) ({fact2}))");
            let parsed = parse_sexprs(&source, file());
            let config = InterpreterConfig::default();
            let result = interpret_constructs(&parsed.exprs, &config);
            // A well-formed deffacts must produce no interpreter errors
            prop_assert!(result.errors.is_empty(),
                "valid deffacts produced errors: {:?}", result.errors);
            // Exactly one construct
            prop_assert_eq!(result.constructs.len(), 1,
                "expected exactly 1 construct");
            // Must be a Facts construct
            let Construct::Facts(ref facts) = result.constructs[0] else {
                return Err(TestCaseError::fail("expected Construct::Facts"));
            };
            // Name must round-trip
            prop_assert_eq!(&facts.name, &name,
                "deffacts name must match generated identifier");
            // Both facts must be recorded
            prop_assert_eq!(facts.facts.len(), 2,
                "deffacts must contain exactly 2 facts");
        }
    }

    #[test]
    fn interpret_empty_input() {
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&[], &config);
        assert!(result.errors.is_empty());
        assert!(result.constructs.is_empty());
    }

    #[test]
    fn interpret_non_list_top_level() {
        let parsed = parse_sexprs("42", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, InterpretErrorKind::ExpectedConstruct);
        assert!(result.constructs.is_empty());
    }

    #[test]
    fn interpret_empty_list() {
        let parsed = parse_sexprs("()", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, InterpretErrorKind::EmptyConstruct);
        assert!(result.constructs.is_empty());
    }

    #[test]
    fn interpret_non_symbol_head() {
        let parsed = parse_sexprs("(42 foo bar)", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, InterpretErrorKind::ExpectedKeyword);
        assert!(result.constructs.is_empty());
    }

    #[test]
    fn interpret_unknown_keyword() {
        let parsed = parse_sexprs("(defwidget foo)", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, InterpretErrorKind::UnknownConstruct);
        assert!(result.errors[0].message.contains("defwidget"));
        assert!(result.constructs.is_empty());
    }

    #[test]
    fn interpret_defrule_minimal() {
        let parsed = parse_sexprs("(defrule test (a) => (b))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.name, "test");
            assert_eq!(rule.salience, 0);
            assert!(rule.comment.is_none());
            assert_eq!(rule.patterns.len(), 1);
            assert_eq!(rule.actions.len(), 1);
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_defrule_missing_name() {
        let parsed = parse_sexprs("(defrule)", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, InterpretErrorKind::MissingElement);
        assert!(result.errors[0].message.contains("rule name"));
    }

    #[test]
    fn interpret_defrule_missing_arrow() {
        let parsed = parse_sexprs("(defrule test (a) (b))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, InterpretErrorKind::MissingElement);
        assert!(result.errors[0].message.contains("=>"));
    }

    #[test]
    fn interpret_deftemplate_minimal() {
        let parsed = parse_sexprs("(deftemplate person (slot name))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Template(template) = &result.constructs[0] {
            assert_eq!(template.name, "person");
            assert!(template.comment.is_none());
            assert_eq!(template.slots.len(), 1);
            assert_eq!(template.slots[0].name, "name");
            assert_eq!(template.slots[0].slot_type, SlotType::Single);
            assert!(template.slots[0].default.is_none());
        } else {
            panic!("expected Template construct");
        }
    }

    #[test]
    fn interpret_deffacts_minimal() {
        let parsed = parse_sexprs("(deffacts startup (person Alice))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Facts(facts) = &result.constructs[0] {
            assert_eq!(facts.name, "startup");
            assert!(facts.comment.is_none());
            assert_eq!(facts.facts.len(), 1);
        } else {
            panic!("expected Facts construct");
        }
    }

    #[test]
    fn interpret_strict_stops_on_first_error() {
        let parsed = parse_sexprs("(defwidget foo) (defrule test (a) => (b))", file());
        let config = InterpreterConfig { strict: true };
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert!(result.constructs.is_empty());
    }

    #[test]
    fn interpret_classic_collects_all_errors() {
        let parsed = parse_sexprs("(defwidget foo) (defrule) (deffacts)", file());
        let config = InterpreterConfig { strict: false };
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 3);
        assert!(result.constructs.is_empty());
    }

    #[test]
    fn interpret_defrule_with_salience() {
        let parsed = parse_sexprs("(defrule test (declare (salience 10)) (a) => (b))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.name, "test");
            assert_eq!(rule.salience, 10);
            assert_eq!(rule.patterns.len(), 1);
            assert_eq!(rule.actions.len(), 1);
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_defrule_with_comment() {
        let parsed = parse_sexprs(r#"(defrule test "A test rule" (a) => (b))"#, file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.name, "test");
            assert_eq!(rule.comment, Some("A test rule".to_string()));
            assert_eq!(rule.patterns.len(), 1);
            assert_eq!(rule.actions.len(), 1);
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_mixed_constructs() {
        let source = r#"
            (deftemplate person (slot name) (slot age))
            (defrule greet (person (name ?n)) => (printout t "Hi " ?n))
            (deffacts initial (person (name Alice) (age 30)))
        "#;
        let parsed = parse_sexprs(source, file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 3);

        assert!(matches!(result.constructs[0], Construct::Template(_)));
        assert!(matches!(result.constructs[1], Construct::Rule(_)));
        assert!(matches!(result.constructs[2], Construct::Facts(_)));
    }

    #[test]
    fn interpret_known_unsupported() {
        // defclass is still unsupported; verify it produces the right error
        let parsed = parse_sexprs("(defclass Sensor (is-a USER))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].kind, InterpretErrorKind::UnknownConstruct);
        assert!(result.errors[0].message.contains("not yet supported"));
        assert!(result.constructs.is_empty());
    }

    #[test]
    fn interpret_deftemplate_with_comment() {
        let parsed = parse_sexprs(
            r#"(deftemplate person "Person template" (slot name))"#,
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Template(template) = &result.constructs[0] {
            assert_eq!(template.name, "person");
            assert_eq!(template.comment, Some("Person template".to_string()));
            assert_eq!(template.slots.len(), 1);
        } else {
            panic!("expected Template construct");
        }
    }

    #[test]
    fn interpret_deffacts_with_comment() {
        let parsed = parse_sexprs(
            r#"(deffacts startup "Initial facts" (person Alice))"#,
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Facts(facts) = &result.constructs[0] {
            assert_eq!(facts.name, "startup");
            assert_eq!(facts.comment, Some("Initial facts".to_string()));
            assert_eq!(facts.facts.len(), 1);
        } else {
            panic!("expected Facts construct");
        }
    }

    #[test]
    fn interpret_defrule_with_multiple_lhs_patterns() {
        let parsed = parse_sexprs("(defrule test (a) (b ?x) (c ?y) => (d))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 3);
            assert_eq!(rule.actions.len(), 1);
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_defrule_with_multiple_rhs_actions() {
        let parsed = parse_sexprs("(defrule test (a) => (b) (c) (d))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 1);
            assert_eq!(rule.actions.len(), 3);
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_deftemplate_multiple_slots() {
        let parsed = parse_sexprs(
            "(deftemplate person (slot name) (slot age) (multislot hobbies))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Template(template) = &result.constructs[0] {
            assert_eq!(template.slots.len(), 3);
            assert_eq!(template.slots[0].name, "name");
            assert_eq!(template.slots[0].slot_type, SlotType::Single);
            assert_eq!(template.slots[1].name, "age");
            assert_eq!(template.slots[1].slot_type, SlotType::Single);
            assert_eq!(template.slots[2].name, "hobbies");
            assert_eq!(template.slots[2].slot_type, SlotType::Multi);
        } else {
            panic!("expected Template construct");
        }
    }

    #[test]
    fn interpret_deffacts_multiple_facts() {
        let parsed = parse_sexprs(
            "(deffacts startup (person Alice) (person Bob) (setting debug on))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Facts(facts) = &result.constructs[0] {
            assert_eq!(facts.facts.len(), 3);
        } else {
            panic!("expected Facts construct");
        }
    }

    #[test]
    fn interpret_error_display() {
        let span = Span::new(
            crate::span::Position {
                offset: 0,
                line: 5,
                column: 12,
            },
            crate::span::Position {
                offset: 10,
                line: 5,
                column: 22,
            },
            file(),
        );
        let error = InterpretError::unknown_construct("defrulz", span);
        let display = format!("{error}");
        assert!(display.contains("line 5"));
        assert!(display.contains("column 12"));
        assert!(display.contains("defrulz"));
    }

    #[test]
    fn edit_distance_identical() {
        assert_eq!(edit_distance("hello", "hello"), 0);
    }

    #[test]
    fn edit_distance_one_insert() {
        assert_eq!(edit_distance("helo", "hello"), 1);
    }

    #[test]
    fn edit_distance_one_delete() {
        assert_eq!(edit_distance("hello", "helo"), 1);
    }

    #[test]
    fn edit_distance_one_substitution() {
        assert_eq!(edit_distance("hello", "hallo"), 1);
    }

    #[test]
    fn edit_distance_multiple_changes() {
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }

    #[test]
    fn suggest_keyword_close_match() {
        let suggestions = suggest_keyword("defrulz");
        assert!(!suggestions.is_empty());
        assert!(suggestions.iter().any(|s| s.contains("defrule")));
    }

    #[test]
    fn suggest_keyword_no_close_match() {
        let suggestions = suggest_keyword("foobar");
        assert!(!suggestions.is_empty());
        assert!(suggestions.iter().any(|s| s.contains("valid keywords")));
    }

    // ========================================================================
    // Typed interpretation tests
    // ========================================================================

    #[test]
    fn interpret_template_with_default_value() {
        let parsed = parse_sexprs("(deftemplate person (slot age (default 0)))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Template(template) = &result.constructs[0] {
            assert_eq!(template.slots.len(), 1);
            assert_eq!(template.slots[0].name, "age");
            assert!(template.slots[0].default.is_some());
            if let Some(DefaultValue::Value(lit)) = &template.slots[0].default {
                assert!(matches!(lit.value, LiteralKind::Integer(0)));
            } else {
                panic!("expected default value");
            }
        } else {
            panic!("expected Template construct");
        }
    }

    #[test]
    fn interpret_template_with_default_none() {
        let parsed = parse_sexprs("(deftemplate person (slot name (default ?NONE)))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Template(template) = &result.constructs[0] {
            assert!(matches!(
                template.slots[0].default,
                Some(DefaultValue::None)
            ));
        } else {
            panic!("expected Template construct");
        }
    }

    #[test]
    fn interpret_template_with_default_derive() {
        let parsed = parse_sexprs("(deftemplate person (slot id (default ?DERIVE)))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Template(template) = &result.constructs[0] {
            assert!(matches!(
                template.slots[0].default,
                Some(DefaultValue::Derive)
            ));
        } else {
            panic!("expected Template construct");
        }
    }

    #[test]
    fn interpret_ordered_pattern_with_literals() {
        let parsed = parse_sexprs(
            "(defrule test (person Alice 30) => (printout t ok))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 1);
            if let Pattern::Ordered(ord) = &rule.patterns[0] {
                assert_eq!(ord.relation, "person");
                assert_eq!(ord.constraints.len(), 2);
                assert!(matches!(&ord.constraints[0], Constraint::Literal(_)));
                assert!(matches!(&ord.constraints[1], Constraint::Literal(_)));
            } else {
                panic!("expected ordered pattern");
            }
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_ordered_pattern_with_variables() {
        let parsed = parse_sexprs(
            "(defrule test (person ?name ?age) => (printout t ?name))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Rule(rule) = &result.constructs[0] {
            if let Pattern::Ordered(ord) = &rule.patterns[0] {
                assert_eq!(ord.constraints.len(), 2);
                assert!(matches!(&ord.constraints[0], Constraint::Variable(n, _) if n == "name"));
                assert!(matches!(&ord.constraints[1], Constraint::Variable(n, _) if n == "age"));
            } else {
                panic!("expected ordered pattern");
            }
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_ordered_pattern_with_wildcard() {
        let parsed = parse_sexprs(
            "(defrule test (person ? ?age) => (printout t ?age))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Rule(rule) = &result.constructs[0] {
            if let Pattern::Ordered(ord) = &rule.patterns[0] {
                assert_eq!(ord.constraints.len(), 2);
                assert!(matches!(&ord.constraints[0], Constraint::Wildcard(_)));
                assert!(matches!(&ord.constraints[1], Constraint::Variable(n, _) if n == "age"));
            } else {
                panic!("expected ordered pattern");
            }
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_template_pattern() {
        let parsed = parse_sexprs(
            "(defrule test (person (name ?n) (age ?a)) => (printout t ?n))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Rule(rule) = &result.constructs[0] {
            if let Pattern::Template(tmpl) = &rule.patterns[0] {
                assert_eq!(tmpl.template, "person");
                assert_eq!(tmpl.slot_constraints.len(), 2);
                assert_eq!(tmpl.slot_constraints[0].slot_name, "name");
                assert_eq!(tmpl.slot_constraints[1].slot_name, "age");
            } else {
                panic!("expected template pattern");
            }
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_negation_pattern() {
        let parsed = parse_sexprs(
            "(defrule test (not (blocker ?x)) => (assert (ok ?x)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 1);
            if let Pattern::Not(inner, _) = &rule.patterns[0] {
                if let Pattern::Ordered(ord) = inner.as_ref() {
                    assert_eq!(ord.relation, "blocker");
                    assert_eq!(ord.constraints.len(), 1);
                } else {
                    panic!("expected ordered inner pattern");
                }
            } else {
                panic!("expected not pattern");
            }
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_negation_pattern_missing_inner_pattern() {
        let parsed = parse_sexprs("(defrule test (not) => (assert (ok)))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert!(result.constructs.is_empty());

        let err = &result.errors[0];
        assert_eq!(err.kind, InterpretErrorKind::MissingElement);
        assert!(err.message.contains("pattern after 'not'"));
        assert_eq!(err.span.start.line, 1);
        assert_eq!(err.span.start.column, 16);
    }

    #[test]
    fn interpret_negation_pattern_rejects_multiple_inner_patterns() {
        let parsed = parse_sexprs(
            "(defrule test (not (blocker) (other)) => (assert (ok)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert!(result.constructs.is_empty());

        let err = &result.errors[0];
        assert_eq!(err.kind, InterpretErrorKind::InvalidStructure);
        assert!(err.message.contains("'not' conditional element"));
        assert!(err.message.contains("exactly one pattern"));
        assert_eq!(err.span.start.line, 1);
        assert_eq!(err.span.start.column, 30);
    }

    #[test]
    fn interpret_negation_conjunction_pattern() {
        let parsed = parse_sexprs(
            "(defrule test (not (and (blocker ?x) (other ?x))) => (assert (ok ?x)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 1);
            if let Pattern::Not(inner, _) = &rule.patterns[0] {
                if let Pattern::And(parts, _) = inner.as_ref() {
                    assert_eq!(parts.len(), 2);
                    assert!(matches!(&parts[0], Pattern::Ordered(_)));
                    assert!(matches!(&parts[1], Pattern::Ordered(_)));
                } else {
                    panic!("expected and inside not");
                }
            } else {
                panic!("expected not pattern");
            }
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_test_pattern() {
        let parsed = parse_sexprs("(defrule test (test (> ?x 10)) => (assert (big)))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 1);
            assert!(matches!(&rule.patterns[0], Pattern::Test(_, _)));
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_exists_pattern() {
        let parsed = parse_sexprs(
            "(defrule test (exists (person ?x)) => (assert (has-person)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 1);
            if let Pattern::Exists(patterns, _) = &rule.patterns[0] {
                assert_eq!(patterns.len(), 1);
            } else {
                panic!("expected exists pattern");
            }
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_action_with_nested_calls() {
        let parsed = parse_sexprs("(defrule test (x) => (printout t (+ 1 2) crlf))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.actions.len(), 1);
            let action = &rule.actions[0];
            assert_eq!(action.call.name, "printout");
            assert_eq!(action.call.args.len(), 3);
            assert!(matches!(&action.call.args[1], ActionExpr::FunctionCall(_)));
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_constants_and_variables_as_actions_of_a_rule() {
        let result = interpret_source_inner(
            r#"(defrule test (x ?y) => 5 "s" word [name] ?*g* ?y $?y => (printout t ?y) =)"#,
        );
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct")
        };
        assert_eq!(rule.actions.len(), 10);
        for (index, action) in rule.actions.iter().enumerate() {
            if index == 8 {
                assert_eq!(action.call.name, "printout");
                continue;
            }
            assert_eq!(action.call.name, "progn");
            let [operand] = action.call.args.as_slice() else {
                panic!("one operand: {action:?}")
            };
            assert!(!matches!(operand, ActionExpr::FunctionCall(_)));
        }
    }

    #[test]
    fn interpret_rejects_wildcards_and_connectives_as_actions() {
        for action in ["?", "$?", "?1", "|", "a|b", "~a", "&", "()", "(5)", "(?x)"] {
            let source = format!("(defrule test (x ?x) => (printout t a) {action})");
            let result = interpret_source_inner(&source);
            assert_eq!(result.errors.len(), 1, "{action}: {:?}", result.errors);
        }
    }

    #[test]
    fn interpret_action_exprs_consumes_compact_references_as_one_operand() {
        let parsed = parse_sexprs("(bind ?x:y 7) ?x:y tail", file());
        let expressions = interpret_action_exprs(&parsed.exprs).unwrap();
        assert_eq!(expressions.len(), 3);
        assert!(
            matches!(&expressions[1], ActionExpr::FunctionCall(call) if call.name == "__fact_slot_ref")
        );
    }

    #[test]
    fn interpret_action_fact_slot_access_compacts_var_colon_slot() {
        let parsed = parse_sexprs(
            "(defrule test ?p<-(point) => (bind ?x ?p:x) (printout t (+ ?p:x 1)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);

        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        assert_eq!(rule.actions.len(), 2);

        let bind_call = &rule.actions[0].call;
        assert_eq!(bind_call.name, "bind");
        assert_eq!(bind_call.args.len(), 2);
        assert!(matches!(
            &bind_call.args[1],
            ActionExpr::FunctionCall(FunctionCall { name, args, .. })
                if name == FACT_SLOT_REF_FN
                    && args.len() == 2
                    && matches!(&args[0], ActionExpr::Variable(v, _) if v == "p")
        ));
    }

    fn slot_reference_expression(source: &str) -> ActionExpr {
        let parsed = parse_sexprs(source, file());
        assert!(parsed.errors.is_empty(), "{source}: {:?}", parsed.errors);
        assert_eq!(parsed.exprs.len(), 1);
        interpret_action_expr_inner(&parsed.exprs[0], NO_TEMPLATES)
            .unwrap_or_else(|error| panic!("{source}: {error:?}"))
    }

    fn assert_slot_reference(expression: &ActionExpr, variable: &str, slot: &str) {
        let ActionExpr::FunctionCall(call) = expression else {
            panic!("expected compact slot reference, got {expression:?}");
        };
        assert_eq!(call.name, FACT_SLOT_REF_FN);
        assert_eq!(call.args.len(), 2);
        assert!(matches!(&call.args[0], ActionExpr::Variable(name, _) if name == variable));
        assert!(matches!(
            &call.args[1],
            ActionExpr::Literal(LiteralValue { value: LiteralKind::Symbol(name), .. })
                if name == slot
        ));
    }

    #[test]
    fn compact_slot_reference_locates_its_member_and_slot() {
        let source = " ?f:value $?gé:other 42";
        let parsed = parse_sexprs(source, file());
        assert!(parsed.errors.is_empty());
        let expressions = interpret_action_exprs(&parsed.exprs).unwrap();
        assert_eq!(expressions.len(), 3);
        for (expression, member, slot, spelling) in [
            (&expressions[0], "f", "value", "?f"),
            (&expressions[1], "gé", "other", "$?gé"),
        ] {
            assert_slot_reference(expression, member, slot);
            let ActionExpr::FunctionCall(call) = expression else {
                unreachable!();
            };
            let [ActionExpr::Variable(_, member_span), ActionExpr::Literal(slot_literal)] =
                call.args.as_slice()
            else {
                unreachable!();
            };
            let text = |span: Span| &source[span.start.offset..span.end.offset];
            assert_eq!(text(call.span), format!("{spelling}:{slot}"));
            assert_eq!(text(*member_span), spelling);
            assert_eq!(text(slot_literal.span), slot);
            let column = |offset| u32::try_from(source[..offset].chars().count()).unwrap() + 1;
            for position in [
                call.span.start,
                member_span.end,
                slot_literal.span.start,
                slot_literal.span.end,
            ] {
                assert_eq!(position.column, column(position.offset));
            }
        }
        assert!(matches!(&expressions[2], ActionExpr::Literal(lit)
            if matches!(lit.value, LiteralKind::Integer(42))));
    }

    /// The names of the variables and slot references in `expression`, sorted.
    fn read_names(expression: &ActionExpr) -> Vec<String> {
        let mut names = Vec::new();
        let mut pending = vec![expression];
        while let Some(next) = pending.pop() {
            match next {
                ActionExpr::Variable(name, _) => names.push(name.clone()),
                ActionExpr::FunctionCall(call) if call.name == FACT_SLOT_REF_FN => {
                    let (member, slot) = call.slot_reference().unwrap();
                    names.push(format!("slot {slot} of {member}"));
                }
                _ => next.push_children(&mut pending),
            }
        }
        names.sort_unstable();
        names
    }

    #[test]
    fn a_loop_variable_with_a_colon_is_read_by_its_whole_name() {
        for (source, names) in [
            (
                "(loop-for-count (?x:n 1 ?x:n) do (f ?x:n ?x:n-index ?x:m ?y:n $?x:n))",
                &[
                    "slot m of x",
                    "slot n of x",
                    "slot n of y",
                    "slot n-index of x",
                    "x:n",
                    "x:n",
                ][..],
            ),
            (
                "(progn$ (?x:n (f ?x:n)) ?x:n ?x:n-index ?x:n-index-index ?x:index)",
                &[
                    "slot index of x",
                    "slot n of x",
                    "slot n-index-index of x",
                    "x:n",
                    "x:n-index",
                ],
            ),
            (
                "(foreach ?x:n:m ?x:n:m do (if ?x:n:m then ?x:n else ?x:n:m-index))",
                &["slot n of x", "slot n:m of x", "x:n:m", "x:n:m-index"],
            ),
            ("(foreach ?x: $?l ?x: ?x:-index)", &["$?l", "x:", "x:-index"]),
            // The variable `?x` hides no slot.
            ("(progn$ (?x ?l) ?x:n ?x)", &["l", "slot n of x", "x"]),
            // A query in the loop reads the slots of its own members, though
            // not in their restrictions.
            (
                "(progn$ (?x:n ?l) (do-for-all-facts ((?x (f ?x:n))) ?x:n ?x:n) ?x:n)",
                &["l", "slot n of x", "slot n of x", "x:n", "x:n"],
            ),
            (
                "(progn$ (?x:n ?l) (do-for-fact ((?y t)) (eq ?y:n ?x:n) (while ?x:n do ?x:n)))",
                &["l", "slot n of y", "x:n", "x:n", "x:n"],
            ),
            (
                "(loop-for-count (?x:n 2) (progn$ (?x:m ?x:n) (switch ?x:n (case ?x:m then ?x:k))))",
                &["slot k of x", "x:m", "x:n", "x:n"],
            ),
        ] {
            let expression = slot_reference_expression(source);
            assert_eq!(read_names(&expression), names, "{source}");
        }
    }

    #[test]
    fn compact_slot_reference_query_predicate_preserves_complete_body() {
        for name in [
            "do-for-fact",
            "do-for-all-facts",
            "delayed-do-for-all-facts",
        ] {
            let expression = slot_reference_expression(&format!(
                "({name} ((?f item)) ?f:enabled ?f:value (printout t ?f:value) ?f:other)"
            ));
            let ActionExpr::QueryAction { query, body, .. } = expression else {
                panic!("expected query action");
            };
            assert_slot_reference(&query, "f", "enabled");
            assert_eq!(body.len(), 3);
            assert_slot_reference(&body[0], "f", "value");
            let ActionExpr::FunctionCall(printout) = &body[1] else {
                panic!("expected printout");
            };
            assert_eq!(printout.name, "printout");
            assert_eq!(printout.args.len(), 2);
            assert_slot_reference(&printout.args[1], "f", "value");
            assert_slot_reference(&body[2], "f", "other");
        }
    }

    #[test]
    fn compact_slot_reference_if_respects_keyword_slots_and_branch_boundaries() {
        let expression = slot_reference_expression(
            "(if ?f:then then ?f:else (printout t yes) else ?f:then ?g:else)",
        );
        let ActionExpr::If {
            condition,
            then_actions,
            else_actions,
            ..
        } = expression
        else {
            panic!("expected if");
        };
        assert_slot_reference(&condition, "f", "then");
        assert_eq!(then_actions.len(), 2);
        assert_slot_reference(&then_actions[0], "f", "else");
        assert_eq!(else_actions.len(), 2);
        assert_slot_reference(&else_actions[0], "f", "then");
        assert_slot_reference(&else_actions[1], "g", "else");
    }

    /// The first action of a loop, or the argument of its `(progn ...)`.
    fn loop_start(body: &[ActionExpr], in_call: bool) -> &ActionExpr {
        match &body[0] {
            ActionExpr::FunctionCall(call) if in_call => &call.args[0],
            action => action,
        }
    }

    #[test]
    fn compact_slot_reference_while_condition_preserves_optional_do_and_body() {
        for (start, in_call) in [("do ?f:value", false), ("(progn ?f:value)", true)] {
            let expression = slot_reference_expression(&format!("(while ?f:do {start} (break))"));
            let ActionExpr::While {
                condition, body, ..
            } = expression
            else {
                panic!("expected while");
            };
            assert_slot_reference(&condition, "f", "do");
            assert_eq!(body.len(), 2);
            assert_slot_reference(loop_start(&body, in_call), "f", "value");
            assert!(matches!(&body[1], ActionExpr::FunctionCall(call) if call.name == "break"));
        }
    }

    #[test]
    fn compact_slot_reference_switch_discriminant_cases_and_bodies() {
        let expression = slot_reference_expression(
            "(switch ?f:value (case ?g:then then ?f:first ?f:second)
                (case 2 then (printout t two)) (default ?f:last (printout t end)))",
        );
        let ActionExpr::Switch {
            expr,
            cases,
            default,
            ..
        } = expression
        else {
            panic!("expected switch");
        };
        assert_slot_reference(&expr, "f", "value");
        assert_eq!(cases.len(), 2);
        assert_slot_reference(&cases[0].0, "g", "then");
        assert_eq!(cases[0].1.len(), 2);
        assert_slot_reference(&cases[0].1[0], "f", "first");
        assert_slot_reference(&cases[0].1[1], "f", "second");
        assert_eq!(cases[1].1.len(), 1);
        let default = default.unwrap();
        assert_eq!(default.len(), 2);
        assert_slot_reference(&default[0], "f", "last");
    }

    #[test]
    fn compact_slot_reference_loop_bounds_count_expressions_not_atoms() {
        for (spec, expected_variable, explicit_start) in [
            ("?f:end", None, false),
            ("(?i ?f:end)", Some("i"), false),
            ("(?i ?f:start ?f:end)", Some("i"), true),
        ] {
            for (start, in_call) in [("do ?f:value", false), ("(progn ?f:value)", true)] {
                let expression = slot_reference_expression(&format!(
                    "(loop-for-count {spec} {start} (printout t ?i))"
                ));
                let ActionExpr::LoopForCount {
                    var_name,
                    start,
                    end,
                    body,
                    ..
                } = expression
                else {
                    panic!("expected loop-for-count");
                };
                assert_eq!(var_name.as_deref(), expected_variable);
                if explicit_start {
                    assert_slot_reference(&start, "f", "start");
                } else {
                    assert!(matches!(start.as_ref(), ActionExpr::Literal(lit)
                        if matches!(lit.value, LiteralKind::Integer(1))));
                }
                assert_slot_reference(&end, "f", "end");
                assert_eq!(body.len(), 2);
                assert_slot_reference(loop_start(&body, in_call), "f", "value");
            }
        }
    }

    #[test]
    fn compact_slot_reference_multifield_loop_operands_preserve_body() {
        for source in [
            "(progn$ (?item ?f:items) ?f:first (printout t ?item) ?f:last)",
            "(foreach ?item ?f:items ?f:first (printout t ?item) ?f:last)",
        ] {
            let expression = slot_reference_expression(source);
            let ActionExpr::Progn {
                var_name,
                list_expr,
                body,
                ..
            } = expression
            else {
                panic!("expected multifield loop");
            };
            assert_eq!(var_name, "item");
            assert_slot_reference(&list_expr, "f", "items");
            assert_eq!(body.len(), 3);
            assert_slot_reference(&body[0], "f", "first");
            assert_slot_reference(&body[2], "f", "last");
        }
        // Unlike `while` and `loop-for-count`, these loops have no `do` keyword.
        for source in ["(progn$ (?v ?l) do ?v)", "(foreach ?v ?l do ?v)"] {
            let ActionExpr::Progn { body, .. } = slot_reference_expression(source) else {
                panic!("expected multifield loop");
            };
            let [ActionExpr::Literal(first), ActionExpr::Variable(..)] = body.as_slice() else {
                panic!("{source}: {body:?}");
            };
            assert!(matches!(&first.value, LiteralKind::Symbol(symbol) if symbol == "do"));
        }
    }

    #[test]
    fn compact_slot_reference_callable_bodies_preserve_following_expressions() {
        for source in [
            "(deffunction read-values (?f) ?f:first (printout t middle) ?f:last)",
            "(defmethod read-values ((?f FACT-ADDRESS)) ?f:first (printout t middle) ?f:last)",
        ] {
            let parsed = parse_sexprs(source, file());
            let result = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
            assert!(result.errors.is_empty(), "{source}: {:?}", result.errors);
            let body = match &result.constructs[0] {
                Construct::Function(function) => &function.body,
                Construct::Method(method) => &method.body,
                other => panic!("expected callable, got {other:?}"),
            };
            assert_eq!(body.len(), 3);
            assert_slot_reference(&body[0], "f", "first");
            assert_slot_reference(&body[2], "f", "last");
        }
    }

    #[test]
    fn compact_slot_reference_slot_pairs_preserve_keyword_names_and_all_values() {
        let parsed = parse_sexprs("(modify ?target (if ?f:first ?f:second 42))", file());
        let action = interpret_action(&parsed.exprs[0], NO_TEMPLATES).unwrap();
        let ActionExpr::FunctionCall(slot) = &action.call.args[1] else {
            panic!("expected slot pair");
        };
        assert_eq!(slot.name, "if");
        assert_eq!(slot.args.len(), 3);
        assert_slot_reference(&slot.args[0], "f", "first");
        assert_slot_reference(&slot.args[1], "f", "second");
        assert!(matches!(&slot.args[2], ActionExpr::Literal(lit)
            if matches!(lit.value, LiteralKind::Integer(42))));
    }

    #[test]
    fn compact_slot_reference_bind_target_is_a_distinct_colon_named_local() {
        let expression = slot_reference_expression(
            "(do-for-fact ((?f item)) TRUE
                (bind ?f:value ?f:value ?g:other)
                (bind ?f:then)
                (bind ?local ?f:value)
                ?f:value)",
        );
        let ActionExpr::QueryAction { body, .. } = expression else {
            panic!("expected query");
        };
        assert_eq!(body.len(), 4);
        let ActionExpr::FunctionCall(bind) = &body[0] else {
            panic!("expected bind");
        };
        assert_eq!(bind.name, "bind");
        assert_eq!(bind.args.len(), 3);
        assert!(matches!(&bind.args[0], ActionExpr::Variable(name, _) if name == "f:value"));
        assert_slot_reference(&bind.args[1], "f", "value");
        assert_slot_reference(&bind.args[2], "g", "other");
        let ActionExpr::FunctionCall(unbind) = &body[1] else {
            panic!("expected unbind");
        };
        assert_eq!(unbind.args.len(), 1);
        assert!(matches!(&unbind.args[0], ActionExpr::Variable(name, _) if name == "f:then"));
        let ActionExpr::FunctionCall(ordinary_bind) = &body[2] else {
            panic!("expected ordinary bind");
        };
        assert_eq!(ordinary_bind.args.len(), 2);
        assert!(matches!(&ordinary_bind.args[0], ActionExpr::Variable(name, _) if name == "local"));
        assert_slot_reference(&ordinary_bind.args[1], "f", "value");
        assert_slot_reference(&body[3], "f", "value");
    }

    #[test]
    fn compact_slot_reference_rejects_malformed_and_trailing_expressions() {
        for source in [
            "(printout t ? value)",
            "(if ?f:value extra then yes)",
            "(switch ?f:value extra (default yes))",
            "(switch ?f:value (case ?g:value extra then yes))",
            "(switch ?f:value (case ?g:value))",
            "(loop-for-count (?i ?f:start ?f:end extra) do yes)",
            "(loop-for-count ($?i ?f:end) do yes)",
            "(progn$ (?item ?f:items extra) yes)",
            "(progn$ (?item (create$ a b) ignored) yes)",
            "(progn$ (?item ?f:items ?g:items) yes)",
            "(do-for-fact ((?f item)) ?f:value (printout t yes) &)",
            "(do-for-fact ((?f:x item)) ?f:x:value)",
            "(while ?f:value do (break) |)",
            "(foreach ?item ?f:items do (printout t ?item) ~)",
        ] {
            let parsed = parse_sexprs(source, file());
            assert!(parsed.errors.is_empty(), "{source}: {:?}", parsed.errors);
            assert!(
                interpret_action_expr_inner(&parsed.exprs[0], NO_TEMPLATES).is_err(),
                "accepted {source}"
            );
        }
    }

    #[test]
    fn interpret_deffacts_ordered() {
        let parsed = parse_sexprs(
            "(deffacts startup (person Alice 30) (person Bob 25))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Facts(facts) = &result.constructs[0] {
            assert_eq!(facts.facts.len(), 2);
            for fact in &facts.facts {
                if let FactBody::Ordered(ord) = fact {
                    assert_eq!(ord.relation, "person");
                    assert_eq!(ord.values.len(), 2);
                } else {
                    panic!("expected ordered fact");
                }
            }
        } else {
            panic!("expected Facts construct");
        }
    }

    #[test]
    fn interpret_deffacts_template() {
        let parsed = parse_sexprs("(deffacts startup (person (name Alice) (age 30)))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Facts(facts) = &result.constructs[0] {
            assert_eq!(facts.facts.len(), 1);
            if let FactBody::Template(tmpl) = &facts.facts[0] {
                assert_eq!(tmpl.template, "person");
                assert_eq!(tmpl.slot_values.len(), 2);
                assert_eq!(tmpl.slot_values[0].name, "name");
                assert_eq!(tmpl.slot_values[1].name, "age");
            } else {
                panic!("expected template fact");
            }
        } else {
            panic!("expected Facts construct");
        }
    }

    #[test]
    fn deffacts_preserve_ordered_and_slot_field_expressions() {
        let parsed = parse_sexprs(
            "(deffacts seed
               (ordered (+ 1 2) ?*g* q (create$ a b))
               (item (n (+ 1 2)) (tags ?*g* (create$ a b))))",
            file(),
        );
        let interpreted = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        assert!(interpreted.errors.is_empty(), "{:?}", interpreted.errors);
        let Construct::Facts(definition) = &interpreted.constructs[0] else {
            panic!("expected deffacts");
        };
        let FactBody::Ordered(ordered) = &definition.facts[0] else {
            panic!("expected ordered fields");
        };
        assert_eq!(ordered.values.len(), 4);
        assert!(matches!(&ordered.values[0], FactValue::Expression(expr)
            if matches!(&**expr, ActionExpr::FunctionCall(call) if call.name == "+")));
        assert!(matches!(&ordered.values[1], FactValue::GlobalVariable(name, _) if name == "g"));
        assert!(matches!(&ordered.values[3], FactValue::Expression(expr)
            if matches!(&**expr, ActionExpr::FunctionCall(call) if call.name == "create$")));
        let FactBody::Template(template) = &definition.facts[1] else {
            panic!("expected named slots");
        };
        assert!(matches!(
            template.slot_values[0].values[0],
            FactValue::Expression(_)
        ));
        assert_eq!(template.slot_values[1].values.len(), 2);
        assert!(matches!(
            template.slot_values[1].values[1],
            FactValue::Expression(_)
        ));
    }

    #[test]
    fn deffacts_list_fields_preserve_special_forms_and_keyword_slot_names() {
        let parsed = parse_sexprs(
            "(deffacts seed (ordered (if TRUE then 1 else 2)) (item (if value)))",
            file(),
        );
        let interpreted = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        assert!(interpreted.errors.is_empty(), "{:?}", interpreted.errors);
        let Construct::Facts(definition) = &interpreted.constructs[0] else {
            panic!("expected deffacts");
        };
        let FactBody::Template(ambiguous) = &definition.facts[0] else {
            panic!("a list field retains both possible interpretations");
        };
        assert!(matches!(
            ambiguous.slot_values[0].ordered_expression.as_deref(),
            Some(ActionExpr::If { .. })
        ));
        let FactBody::Template(template) = &definition.facts[1] else {
            panic!("expected named slot");
        };
        assert_eq!(template.slot_values[0].name, "if");
        assert!(template.slot_values[0].ordered_expression.is_none());
        assert!(
            matches!(&template.slot_values[0].values[0], FactValue::Literal(value)
            if matches!(&value.value, LiteralKind::Symbol(symbol) if symbol == "value"))
        );
    }

    #[test]
    fn deffacts_ordered_special_forms_preserve_lexical_binding_lists() {
        let parsed = parse_sexprs(
            "(deffacts seed
               (count (loop-for-count (?i 1 2) do ?i))
               (items (foreach ?item (create$ a b) ?item)))",
            file(),
        );
        let interpreted = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        assert!(interpreted.errors.is_empty(), "{:?}", interpreted.errors);
        let Construct::Facts(definition) = &interpreted.constructs[0] else {
            panic!("expected deffacts");
        };
        let FactBody::Ordered(count) = &definition.facts[0] else {
            panic!("loop binding specification requires ordered interpretation");
        };
        assert!(matches!(&count.values[0], FactValue::Expression(expression)
            if matches!(&**expression, ActionExpr::LoopForCount { .. })));
        let FactBody::Template(items) = &definition.facts[1] else {
            panic!("foreach field retains both interpretations");
        };
        assert!(matches!(
            items.slot_values[0].ordered_expression.as_deref(),
            Some(ActionExpr::Progn { .. })
        ));
    }

    #[test]
    fn standalone_action_expression_rejects_programmatic_excessive_nesting() {
        let mut parsed = parse_sexprs("leaf", file());
        let mut expr = parsed.exprs.pop().unwrap();
        let span = expr.span();
        for _ in 0..=MAX_SEXPR_NESTING_DEPTH {
            expr = SExpr::List(vec![expr], span);
        }
        let error = interpret_action_expr(&expr).unwrap_err();
        assert_eq!(error.kind, InterpretErrorKind::NestingDepthExceeded);
        assert_eq!(
            error.message,
            nesting_depth_message(MAX_SEXPR_NESTING_DEPTH + 1)
        );
    }

    #[test]
    fn interpret_comprehensive_clips_example() {
        let source = r#"
            (deftemplate person
                (slot name)
                (slot age (default 0))
                (multislot hobbies))

            (defrule greet
                (person (name ?n) (age ?a))
                =>
                (printout t "Hello " ?n crlf))

            (defrule check-adult
                (person (name ?n) (age ?a))
                (not (minor ?n))
                =>
                (assert (adult ?n)))

            (deffacts initial
                (person (name Alice) (age 30))
                (setting debug on))
        "#;
        let parsed = parse_sexprs(source, file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);

        assert!(result.errors.is_empty());
        assert_eq!(result.constructs.len(), 4);

        // Verify template
        if let Construct::Template(tmpl) = &result.constructs[0] {
            assert_eq!(tmpl.name, "person");
            assert_eq!(tmpl.slots.len(), 3);
        } else {
            panic!("expected Template");
        }

        // Verify first rule
        if let Construct::Rule(rule) = &result.constructs[1] {
            assert_eq!(rule.name, "greet");
            assert_eq!(rule.patterns.len(), 1);
            assert_eq!(rule.actions.len(), 1);
        } else {
            panic!("expected Rule");
        }

        // Verify second rule with negation
        if let Construct::Rule(rule) = &result.constructs[2] {
            assert_eq!(rule.name, "check-adult");
            assert_eq!(rule.patterns.len(), 2);
            assert!(matches!(&rule.patterns[1], Pattern::Not(_, _)));
        } else {
            panic!("expected Rule");
        }

        // Verify deffacts
        if let Construct::Facts(facts) = &result.constructs[3] {
            assert_eq!(facts.name, "initial");
            assert_eq!(facts.facts.len(), 2);
        } else {
            panic!("expected Facts");
        }
    }

    #[test]
    fn interpret_error_empty_pattern() {
        let parsed = parse_sexprs("(defrule test () => (b))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].message.contains("empty pattern"));
    }

    #[test]
    fn interpret_error_empty_action() {
        let parsed = parse_sexprs("(defrule test (a) => ())", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].message.contains("empty function call"));
    }

    #[test]
    fn interpret_field_alias_for_slot() {
        let parsed = parse_sexprs("(deftemplate person (field name))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(
            result.errors.is_empty(),
            "field should be accepted as alias for slot"
        );
        assert_eq!(result.constructs.len(), 1);
        if let Construct::Template(tmpl) = &result.constructs[0] {
            assert_eq!(tmpl.slots.len(), 1);
            assert_eq!(tmpl.slots[0].name, "name");
            assert_eq!(tmpl.slots[0].slot_type, SlotType::Single);
        } else {
            panic!("expected template construct");
        }
    }

    #[test]
    fn interpret_multifield_alias_for_multislot() {
        let parsed = parse_sexprs("(deftemplate data (multifield values))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(
            result.errors.is_empty(),
            "multifield should be accepted as alias for multislot"
        );
        assert_eq!(result.constructs.len(), 1);
        if let Construct::Template(tmpl) = &result.constructs[0] {
            assert_eq!(tmpl.slots.len(), 1);
            assert_eq!(tmpl.slots[0].name, "values");
            assert_eq!(tmpl.slots[0].slot_type, SlotType::Multi);
        } else {
            panic!("expected template construct");
        }
    }

    #[test]
    fn interpret_error_invalid_slot_keyword() {
        let parsed = parse_sexprs("(deftemplate person (bogus name))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].message.contains("slot"));
    }

    #[test]
    fn interpret_multivar_in_pattern() {
        let parsed = parse_sexprs("(defrule test (list $?items) => (printout t ok))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty());

        if let Construct::Rule(rule) = &result.constructs[0] {
            if let Pattern::Ordered(ord) = &rule.patterns[0] {
                assert_eq!(ord.constraints.len(), 1);
                assert!(
                    matches!(&ord.constraints[0], Constraint::MultiVariable(n, _) if n == "items")
                );
            } else {
                panic!("expected ordered pattern");
            }
        } else {
            panic!("expected Rule construct");
        }
    }

    // -----------------------------------------------------------------------
    // Pattern::Assigned (?var <- pattern) tests
    // -----------------------------------------------------------------------

    #[test]
    fn interpret_assigned_pattern_ordered() {
        let parsed = parse_sexprs(
            "(defrule cleanup ?f <- (temporary ?x) => (retract ?f))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        assert_eq!(result.constructs.len(), 1);

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 1);
            if let Pattern::Assigned {
                variable, pattern, ..
            } = &rule.patterns[0]
            {
                assert_eq!(variable, "f");
                assert!(
                    matches!(pattern.as_ref(), Pattern::Ordered(o) if o.relation == "temporary")
                );
            } else {
                panic!("expected Assigned pattern, got {:?}", rule.patterns[0]);
            }
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_assigned_pattern_with_other_patterns() {
        let parsed = parse_sexprs(
            "(defrule test (trigger) ?f <- (item ?x) (other) => (retract ?f))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 3);
            assert!(matches!(&rule.patterns[0], Pattern::Ordered(o) if o.relation == "trigger"));
            assert!(
                matches!(&rule.patterns[1], Pattern::Assigned { variable, .. } if variable == "f")
            );
            assert!(matches!(&rule.patterns[2], Pattern::Ordered(o) if o.relation == "other"));
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_multiple_assigned_patterns() {
        let parsed = parse_sexprs(
            "(defrule test ?a <- (alpha) ?b <- (beta) => (retract ?a))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);

        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.patterns.len(), 2);
            assert!(
                matches!(&rule.patterns[0], Pattern::Assigned { variable, .. } if variable == "a")
            );
            assert!(
                matches!(&rule.patterns[1], Pattern::Assigned { variable, .. } if variable == "b")
            );
        } else {
            panic!("expected Rule construct");
        }
    }

    #[test]
    fn interpret_assigned_not_pattern_is_rejected() {
        let result =
            interpret_source_inner("(defrule test ?f <- (not (danger)) => (printout t ok))");
        assert!(result.constructs.is_empty());
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].message.contains("fact pattern"));
    }

    // -----------------------------------------------------------------------
    // deffunction interpretation tests
    // -----------------------------------------------------------------------

    fn interpret_source_inner(source: &str) -> InterpretResult {
        let parsed = parse_sexprs(source, file());
        assert!(
            parsed.errors.is_empty(),
            "parse errors: {:?}",
            parsed.errors
        );
        interpret_constructs(&parsed.exprs, &InterpreterConfig::default())
    }

    #[test]
    fn interpret_deffunction_simple() {
        let result = interpret_source_inner("(deffunction add-one (?x) (+ ?x 1))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        assert_eq!(result.constructs.len(), 1);
        match &result.constructs[0] {
            Construct::Function(func) => {
                assert_eq!(func.name, "add-one");
                assert_eq!(func.parameters, vec!["x"]);
                assert!(func.wildcard_parameter.is_none());
                assert_eq!(func.body.len(), 1);
                assert!(func.comment.is_none());
            }
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn interpret_deffunction_with_comment() {
        let result = interpret_source_inner(r#"(deffunction inc "Increment by 1" (?x) (+ ?x 1))"#);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        match &result.constructs[0] {
            Construct::Function(func) => {
                assert_eq!(func.comment, Some("Increment by 1".to_string()));
                assert_eq!(func.name, "inc");
            }
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn interpret_deffunction_with_wildcard_only() {
        let result = interpret_source_inner("(deffunction sum-all ($?values) (+ $?values))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        match &result.constructs[0] {
            Construct::Function(func) => {
                assert!(func.parameters.is_empty());
                assert_eq!(func.wildcard_parameter, Some("values".to_string()));
                assert_eq!(func.body.len(), 1);
            }
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn interpret_deffunction_mixed_params() {
        let result = interpret_source_inner(
            "(deffunction fmt (?prefix $?rest) (printout t ?prefix $?rest))",
        );
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        match &result.constructs[0] {
            Construct::Function(func) => {
                assert_eq!(func.parameters, vec!["prefix"]);
                assert_eq!(func.wildcard_parameter, Some("rest".to_string()));
            }
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn interpret_deffunction_rejects_duplicate_parameters() {
        for source in [
            "(deffunction f (?x ?x) ?x)",
            "(deffunction f (?x ?y $?x) ?x)",
        ] {
            let result = interpret_source_inner(source);
            assert!(result.constructs.is_empty(), "{source}");
            assert!(
                result.errors[0].message.contains("[PRCCODE7]"),
                "{source}: {:?}",
                result.errors
            );
        }
    }

    #[test]
    fn interpret_deffunction_multiple_body_expressions() {
        let result = interpret_source_inner(
            "(deffunction two-steps (?x) (assert (step1)) (assert (step2)))",
        );
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        match &result.constructs[0] {
            Construct::Function(func) => {
                assert_eq!(func.body.len(), 2);
            }
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn interpret_deffunction_no_params() {
        let result = interpret_source_inner("(deffunction greet () (printout t hello crlf))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        match &result.constructs[0] {
            Construct::Function(func) => {
                assert!(func.parameters.is_empty());
                assert!(func.wildcard_parameter.is_none());
                assert_eq!(func.body.len(), 1);
            }
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn interpret_deffunction_qualified_global_reference() {
        let result = interpret_source_inner("(deffunction get-threshold () ?*CONFIG::threshold*)");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        match &result.constructs[0] {
            Construct::Function(func) => {
                assert_eq!(func.body.len(), 1);
                assert!(matches!(
                    &func.body[0],
                    ActionExpr::GlobalVariable(name, _) if name == "CONFIG::threshold"
                ));
            }
            other => panic!("expected Function, got {other:?}"),
        }
    }

    #[test]
    fn interpret_deffunction_missing_name_errors() {
        let result = interpret_source_inner("(deffunction)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::MissingElement
        ));
    }

    #[test]
    fn interpret_deffunction_missing_params_errors() {
        let result = interpret_source_inner("(deffunction foo)");
        assert!(!result.errors.is_empty());
    }

    #[test]
    fn interpret_deffunction_empty_body() {
        let result = interpret_source_inner("(deffunction foo (?x))");
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let Construct::Function(callable) = &result.constructs[0] else {
            panic!("expected callable")
        };
        assert!(callable.body.is_empty());
    }

    #[test]
    fn interpret_deffunction_non_symbol_name_errors() {
        let result = interpret_source_inner("(deffunction 42 (?x) (+ ?x 1))");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::InvalidStructure
        ));
    }

    #[test]
    fn interpret_deffunction_non_list_params_errors() {
        let result = interpret_source_inner("(deffunction foo ?x (+ ?x 1))");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::InvalidStructure
        ));
    }

    #[test]
    fn interpret_deffunction_duplicate_wildcard_errors() {
        let result = interpret_source_inner("(deffunction foo ($?a $?b) (+ 1 2))");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::InvalidStructure
        ));
    }

    #[test]
    fn interpret_deffunction_param_after_wildcard_errors() {
        let result = interpret_source_inner("(deffunction foo ($?a ?b) (+ 1 2))");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::InvalidStructure
        ));
    }

    // -----------------------------------------------------------------------
    // defglobal interpretation tests
    // -----------------------------------------------------------------------

    #[test]
    fn interpret_defglobal_single() {
        let result = interpret_source_inner("(defglobal ?*threshold* = 50)");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        assert_eq!(result.constructs.len(), 1);
        match &result.constructs[0] {
            Construct::Global(global) => {
                assert_eq!(global.globals.len(), 1);
                assert_eq!(global.globals[0].name, "threshold");
            }
            other => panic!("expected Global, got {other:?}"),
        }
    }

    #[test]
    fn interpret_defglobal_multiple() {
        let result = interpret_source_inner("(defglobal ?*a* = 1 ?*b* = 2 ?*c* = 3)");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        match &result.constructs[0] {
            Construct::Global(global) => {
                assert_eq!(global.globals.len(), 3);
                assert_eq!(global.globals[0].name, "a");
                assert_eq!(global.globals[1].name, "b");
                assert_eq!(global.globals[2].name, "c");
            }
            other => panic!("expected Global, got {other:?}"),
        }
    }

    #[test]
    fn interpret_defglobal_float_value() {
        let result = interpret_source_inner("(defglobal ?*pi* = 3.14159)");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        match &result.constructs[0] {
            Construct::Global(global) => {
                assert_eq!(global.globals.len(), 1);
                assert_eq!(global.globals[0].name, "pi");
                assert!(matches!(
                    &global.globals[0].value,
                    ActionExpr::Literal(lit) if matches!(lit.value, LiteralKind::Float(_))
                ));
            }
            other => panic!("expected Global, got {other:?}"),
        }
    }

    #[test]
    fn interpret_defglobal_expression_value() {
        let result = interpret_source_inner("(defglobal ?*doubled* = (* 2 3))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        match &result.constructs[0] {
            Construct::Global(global) => {
                assert!(matches!(
                    &global.globals[0].value,
                    ActionExpr::FunctionCall(_)
                ));
            }
            other => panic!("expected Global, got {other:?}"),
        }
    }

    #[test]
    fn interpret_defglobal_empty_errors() {
        let result = interpret_source_inner("(defglobal)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::MissingElement
        ));
    }

    #[test]
    fn interpret_defglobal_missing_equals_errors() {
        let result = interpret_source_inner("(defglobal ?*x* 50)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::InvalidStructure
        ));
    }

    #[test]
    fn interpret_defglobal_missing_value_errors() {
        let result = interpret_source_inner("(defglobal ?*x* =)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::MissingElement
        ));
    }

    #[test]
    fn interpret_defglobal_non_global_var_errors() {
        // ?x is a SingleVar, not a GlobalVar
        let result = interpret_source_inner("(defglobal ?x = 50)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::InvalidStructure
        ));
    }

    // -----------------------------------------------------------------------
    // defmodule interpretation tests
    // -----------------------------------------------------------------------

    #[test]
    fn interpret_defmodule_simple_no_specs() {
        let result = interpret_source_inner("(defmodule MAIN)");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        assert_eq!(result.constructs.len(), 1);
        let Construct::Module(m) = &result.constructs[0] else {
            panic!("expected Module construct");
        };
        assert_eq!(m.name, "MAIN");
        assert!(m.comment.is_none());
        assert!(m.exports.is_empty());
        assert!(m.imports.is_empty());
    }

    #[test]
    fn interpret_defmodule_with_export_all() {
        let result = interpret_source_inner("(defmodule MAIN (export ?ALL))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        assert_eq!(result.constructs.len(), 1);
        let Construct::Module(m) = &result.constructs[0] else {
            panic!("expected Module construct");
        };
        assert_eq!(m.name, "MAIN");
        assert_eq!(m.exports.len(), 1);
        assert!(matches!(m.exports[0], ModuleSpec::All));
    }

    #[test]
    fn interpret_defmodule_with_export_none() {
        let result = interpret_source_inner("(defmodule MAIN (export ?NONE))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Module(m) = &result.constructs[0] else {
            panic!("expected Module construct");
        };
        assert_eq!(m.exports.len(), 1);
        assert!(matches!(m.exports[0], ModuleSpec::None));
    }

    #[test]
    fn interpret_defmodule_with_specific_exports() {
        let result = interpret_source_inner("(defmodule MAIN (export deftemplate reading sensor))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Module(m) = &result.constructs[0] else {
            panic!("expected Module construct");
        };
        assert_eq!(m.exports.len(), 1);
        let ModuleSpec::Specific {
            construct_type,
            names,
        } = &m.exports[0]
        else {
            panic!("expected Specific export");
        };
        assert_eq!(construct_type, "deftemplate");
        assert_eq!(names, &["reading", "sensor"]);
    }

    #[test]
    fn interpret_defmodule_with_import() {
        let result = interpret_source_inner("(defmodule SENSOR (import MAIN ?ALL))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Module(m) = &result.constructs[0] else {
            panic!("expected Module construct");
        };
        assert_eq!(m.name, "SENSOR");
        assert_eq!(m.imports.len(), 1);
        assert_eq!(m.imports[0].module_name, "MAIN");
        assert!(matches!(m.imports[0].spec, ModuleSpec::All));
    }

    #[test]
    fn interpret_defmodule_with_import_and_export() {
        let result = interpret_source_inner(
            "(defmodule SENSOR (import MAIN ?ALL) (export deftemplate reading))",
        );
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Module(m) = &result.constructs[0] else {
            panic!("expected Module construct");
        };
        assert_eq!(m.imports.len(), 1);
        assert_eq!(m.exports.len(), 1);
    }

    #[test]
    fn interpret_defmodule_with_comment() {
        let result = interpret_source_inner(r#"(defmodule MAIN "Main module" (export ?ALL))"#);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Module(m) = &result.constructs[0] else {
            panic!("expected Module construct");
        };
        assert_eq!(m.comment.as_deref(), Some("Main module"));
        assert_eq!(m.exports.len(), 1);
    }

    #[test]
    fn interpret_defmodule_missing_name_errors() {
        let result = interpret_source_inner("(defmodule)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::MissingElement
        ));
    }

    /// `modules/522_*` in the corpus holds the CLIPS evidence.
    #[test]
    fn interpret_defmodule_specifications_reject_what_clips_does() {
        for (specification, valid) in [
            ("?ALL", true),
            ("?NONE", true),
            ("deftemplate ?ALL", true),
            ("defclass ?NONE", true),
            ("defgeneric a b", true),
            ("deffunction = :", true),
            ("", false),
            ("?ALL ?ALL", false),
            ("?NONE deftemplate a", false),
            ("?SOME", false),
            ("?", false),
            ("BAD ?ALL", false),
            ("defrule ?ALL", false),
            ("deffacts a", false),
            ("deftemplate", false),
            ("deftemplate ?ALL a", false),
            ("deftemplate a ?ALL", false),
            ("deftemplate a ?NONE b", false),
            ("deftemplate ?SOME", false),
            ("deftemplate \"a\"", false),
            ("defglobal ?*a*", false),
            ("deftemplate (a)", false),
        ] {
            for source in [
                format!("(defmodule M (export {specification}))"),
                format!("(defmodule M (import A {specification}))"),
            ] {
                let result = interpret_source_inner(&source);
                assert_eq!(result.errors.is_empty(), valid, "{source}: {result:?}");
            }
        }
    }

    #[test]
    fn interpret_defmodule_invalid_spec_keyword_errors() {
        let result = interpret_source_inner("(defmodule MAIN (reexport ?ALL))");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::InvalidStructure
        ));
    }

    // -----------------------------------------------------------------------
    // defgeneric interpretation tests
    // -----------------------------------------------------------------------

    #[test]
    fn interpret_defgeneric_simple() {
        let result = interpret_source_inner("(defgeneric display)");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        assert_eq!(result.constructs.len(), 1);
        let Construct::Generic(g) = &result.constructs[0] else {
            panic!("expected Generic construct");
        };
        assert_eq!(g.name, "display");
        assert!(g.comment.is_none());
    }

    #[test]
    fn interpret_defgeneric_with_comment() {
        let result = interpret_source_inner(r#"(defgeneric display "Display any value")"#);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Generic(g) = &result.constructs[0] else {
            panic!("expected Generic construct");
        };
        assert_eq!(g.name, "display");
        assert_eq!(g.comment.as_deref(), Some("Display any value"));
    }

    #[test]
    fn interpret_defgeneric_missing_name_errors() {
        let result = interpret_source_inner("(defgeneric)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::MissingElement
        ));
    }

    // -----------------------------------------------------------------------
    // defmethod interpretation tests
    // -----------------------------------------------------------------------

    #[test]
    fn interpret_defmethod_simple_typed_param() {
        let result = interpret_source_inner("(defmethod display ((?x INTEGER)) (printout t ?x))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        assert_eq!(result.constructs.len(), 1);
        let Construct::Method(m) = &result.constructs[0] else {
            panic!("expected Method construct");
        };
        assert_eq!(m.name, "display");
        assert!(m.index.is_none());
        assert_eq!(m.parameters.len(), 1);
        assert_eq!(m.parameters[0].name, "x");
        assert_eq!(m.parameters[0].type_restrictions, ["INTEGER"]);
        assert!(m.wildcard_parameter.is_none());
        assert_eq!(m.body.len(), 1);
    }

    #[test]
    fn interpret_defmethod_with_explicit_index() {
        let result = interpret_source_inner("(defmethod display 1 ((?x INTEGER)) (printout t ?x))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Method(m) = &result.constructs[0] else {
            panic!("expected Method construct");
        };
        assert_eq!(m.index, Some(1));
        assert_eq!(m.parameters.len(), 1);
    }

    #[test]
    fn interpret_defmethod_index_range() {
        for (source, expected) in [("1", 1), ("2147483647", i32::MAX)] {
            let result = interpret_source_inner(&format!("(defmethod display {source} (?x) ?x)"));
            assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
            let Construct::Method(m) = &result.constructs[0] else {
                panic!("expected Method construct");
            };
            assert_eq!(m.index, Some(expected));
        }
        for source in [
            "0",
            "-1",
            "-4294967295",
            "2147483648",
            "4294967297",
            "9223372036854775807",
            "99999999999999999999",
        ] {
            let result = interpret_source_inner(&format!("(defmethod display {source} (?x) ?x)"));
            assert!(result.constructs.is_empty(), "{source}");
            let [error] = &result.errors[..] else {
                panic!("expected one error for {source}, got {:?}", result.errors);
            };
            assert!(
                error
                    .message
                    .contains("[GENRCPSR6] Method index out of range."),
                "{source}: {error:?}"
            );
            assert_eq!(error.span.start.column, 20, "{source}");
        }
    }

    #[test]
    fn interpret_defmethod_comment() {
        for (source, index, comment) in [
            ("(defmethod display \"c\" (?x) ?x)", None, Some("c")),
            ("(defmethod display 5 \"c\" (?x) ?x)", Some(5), Some("c")),
            ("(defmethod display 5 (?x) ?x)", Some(5), None),
        ] {
            let result = interpret_source_inner(source);
            assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
            let Construct::Method(m) = &result.constructs[0] else {
                panic!("expected Method construct");
            };
            assert_eq!((m.index, m.comment.as_deref()), (index, comment));
        }
        // CLIPS reads the comment after the index, not before it.
        let result = interpret_source_inner("(defmethod display \"c\" 5 (?x) ?x)");
        assert_eq!(result.errors.len(), 1);
    }

    #[test]
    fn interpret_defmethod_multiple_params() {
        let result =
            interpret_source_inner("(defmethod display ((?x INTEGER) (?y FLOAT)) (+ ?x ?y))");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Method(m) = &result.constructs[0] else {
            panic!("expected Method construct");
        };
        assert_eq!(m.parameters.len(), 2);
        assert_eq!(m.parameters[0].name, "x");
        assert_eq!(m.parameters[0].type_restrictions, ["INTEGER"]);
        assert_eq!(m.parameters[1].name, "y");
        assert_eq!(m.parameters[1].type_restrictions, ["FLOAT"]);
    }

    #[test]
    fn interpret_defmethod_multi_type_restriction() {
        let result = interpret_source_inner("(defmethod display ((?x INTEGER FLOAT)) ?x)");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Method(m) = &result.constructs[0] else {
            panic!("expected Method construct");
        };
        assert_eq!(m.parameters.len(), 1);
        assert_eq!(m.parameters[0].type_restrictions, ["INTEGER", "FLOAT"]);
    }

    #[test]
    fn interpret_defmethod_untyped_param() {
        let result = interpret_source_inner("(defmethod display (?x) ?x)");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Method(m) = &result.constructs[0] else {
            panic!("expected Method construct");
        };
        assert_eq!(m.parameters.len(), 1);
        assert_eq!(m.parameters[0].name, "x");
        assert!(m.parameters[0].type_restrictions.is_empty());
    }

    #[test]
    fn interpret_defmethod_wildcard_param() {
        let result = interpret_source_inner("(defmethod display (?x $?rest) ?x)");
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Method(m) = &result.constructs[0] else {
            panic!("expected Method construct");
        };
        assert_eq!(m.parameters.len(), 1);
        assert_eq!(m.wildcard_parameter.as_deref(), Some("rest"));
    }

    #[test]
    fn interpret_defmethod_mixed_unrestricted_and_typed_parameters() {
        let result = interpret_source_inner(
            "(defmethod display 3 (?first (?number INTEGER FLOAT) ?last $?rest) ?first)",
        );
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Method(method) = &result.constructs[0] else {
            panic!("expected method");
        };
        assert_eq!(method.index, Some(3));
        assert_eq!(method.parameters.len(), 3);
        assert_eq!(method.parameters[0].name, "first");
        assert!(method.parameters[0].type_restrictions.is_empty());
        assert_eq!(method.parameters[1].type_restrictions, ["INTEGER", "FLOAT"]);
        assert_eq!(method.parameters[2].name, "last");
        assert!(method.parameters[2].type_restrictions.is_empty());
        assert_eq!(method.wildcard_parameter.as_deref(), Some("rest"));
    }

    #[test]
    fn interpret_defmethod_parenthesized_unrestricted_parameter_is_invalid() {
        let result = interpret_source_inner("(defmethod display ((?x)) ?x)");
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].message.contains("bare ?name"));
        assert!(result.constructs.is_empty());
    }

    #[test]
    fn interpret_defmethod_wildcard_must_be_last() {
        for signature in ["($?rest ?x)", "($?rest (?x INTEGER))", "($?a $?b)"] {
            let result = interpret_source_inner(&format!("(defmethod display {signature} 1)"));
            assert_eq!(result.errors.len(), 1, "{signature}");
            assert!(result.errors[0].message.contains("last method parameter"));
            assert!(result.constructs.is_empty());
        }
    }

    #[test]
    fn interpret_defmethod_anonymous_parameters_are_invalid() {
        for signature in ["(?)", "($?)", "((? INTEGER))"] {
            let result = interpret_source_inner(&format!("(defmethod display {signature} 1)"));
            assert_eq!(result.errors.len(), 1, "{signature}");
            assert!(result.errors[0].message.contains("method parameter name"));
            assert!(result.constructs.is_empty());
        }
    }

    #[test]
    fn interpret_defmethod_parameter_names_must_be_unique() {
        for signature in ["(?x ?x)", "(?x $?x)", "(?x (?x INTEGER))"] {
            let result = interpret_source_inner(&format!("(defmethod display {signature} 1)"));
            assert_eq!(result.errors.len(), 1, "{signature}");
            assert!(result.errors[0]
                .message
                .contains("Duplicate parameter names not allowed"));
            assert!(result.constructs.is_empty());
        }
    }

    #[test]
    fn interpret_defmethod_missing_name_errors() {
        let result = interpret_source_inner("(defmethod)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::MissingElement
        ));
    }

    #[test]
    fn interpret_defmethod_missing_param_list_errors() {
        let result = interpret_source_inner("(defmethod display)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::MissingElement
        ));
    }

    #[test]
    fn interpret_defmethod_empty_body() {
        let result = interpret_source_inner("(defmethod display ((?x INTEGER)))");
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let Construct::Method(callable) = &result.constructs[0] else {
            panic!("expected callable")
        };
        assert!(callable.body.is_empty());
    }

    #[test]
    fn interpret_defmethod_empty_param_restriction_errors() {
        let result = interpret_source_inner("(defmethod display (()) ?x)");
        assert!(!result.errors.is_empty());
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::InvalidStructure
        ));
    }

    // -----------------------------------------------------------------------
    // forall interpretation tests
    // -----------------------------------------------------------------------

    #[test]
    fn interpret_forall_basic() {
        let result = interpret_source_inner(
            r"
            (defrule all-checked
                (forall (item ?id) (checked ?id))
                =>
                (assert (all-complete)))
            ",
        );
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        assert_eq!(result.constructs.len(), 1);
        if let Construct::Rule(rule) = &result.constructs[0] {
            assert_eq!(rule.name, "all-checked");
            assert_eq!(rule.patterns.len(), 1);
            assert!(
                matches!(&rule.patterns[0], Pattern::Forall(pats, _) if pats.len() == 2),
                "expected Forall with 2 sub-patterns, got {:?}",
                rule.patterns[0]
            );
        } else {
            panic!("expected Rule");
        }
    }

    #[test]
    fn interpret_forall_too_few_patterns_errors() {
        let result = interpret_source_inner(
            r"
            (defrule bad
                (forall (item ?id))
                =>
                (assert (done)))
            ",
        );
        assert!(
            !result.errors.is_empty(),
            "expected an error for forall with too few patterns"
        );
        assert!(matches!(
            result.errors[0].kind,
            InterpretErrorKind::MissingElement
        ));
    }

    // -----------------------------------------------------------------------
    // Connective constraint tests
    // -----------------------------------------------------------------------

    #[test]
    fn interpret_ordered_connective_and() {
        // ?x&~red should parse as And([Variable("x"), Not(Literal("red"))])
        let parsed = parse_sexprs("(defrule test (data ?x&~red) => (printout t ok))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule");
        };
        // The LHS has one pattern: (data ?x&~red)
        let Pattern::Ordered(op) = &rule.patterns[0] else {
            panic!("expected ordered pattern");
        };
        assert_eq!(op.constraints.len(), 1);
        let Constraint::And(terms, _) = &op.constraints[0] else {
            panic!("expected And constraint, got {:?}", op.constraints[0]);
        };
        assert_eq!(terms.len(), 2);
        assert!(matches!(&terms[0], Constraint::Variable(name, _) if name == "x"));
        let Constraint::Not(inner, _) = &terms[1] else {
            panic!("expected Not constraint");
        };
        assert!(
            matches!(inner.as_ref(), Constraint::Literal(lit) if matches!(&lit.value, LiteralKind::Symbol(s) if s == "red"))
        );
    }

    #[test]
    fn interpret_ordered_connective_or() {
        // a|b should parse as Or([Literal("a"), Literal("b")])
        let parsed = parse_sexprs("(defrule test (data a|b) => (printout t ok))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule");
        };
        let Pattern::Ordered(op) = &rule.patterns[0] else {
            panic!("expected ordered pattern");
        };
        assert_eq!(op.constraints.len(), 1);
        let Constraint::Or(terms, _) = &op.constraints[0] else {
            panic!("expected Or constraint, got {:?}", op.constraints[0]);
        };
        assert_eq!(terms.len(), 2);
        assert!(
            matches!(&terms[0], Constraint::Literal(lit) if matches!(&lit.value, LiteralKind::Symbol(s) if s == "a"))
        );
        assert!(
            matches!(&terms[1], Constraint::Literal(lit) if matches!(&lit.value, LiteralKind::Symbol(s) if s == "b"))
        );
    }

    #[test]
    fn interpret_leading_binding_covers_every_disjunction_alternative() {
        for field in [
            "?x&a|b",
            "?x&~a|b",
            "?x&:(> ?x 0)|:(< ?x 10)",
            "?x&=(+ 1 2)|=(+ 3 4)",
        ] {
            let result = interpret_source_inner(&format!("(defrule test (data {field} next) =>)"));
            assert!(result.errors.is_empty(), "{field}: {:?}", result.errors);
            let Construct::Rule(rule) = &result.constructs[0] else {
                panic!("expected rule");
            };
            let Pattern::Ordered(pattern) = &rule.patterns[0] else {
                panic!("expected ordered pattern");
            };
            assert_eq!(pattern.constraints.len(), 2, "{field}");
            let Constraint::And(terms, _) = &pattern.constraints[0] else {
                panic!("expected binding around alternatives for {field}");
            };
            assert_eq!(terms.len(), 2, "{field}");
            assert!(matches!(&terms[0], Constraint::Variable(name, _) if name == "x"));
            assert!(
                matches!(&terms[1], Constraint::Or(alternatives, _) if alternatives.len() == 2)
            );
            assert!(matches!(&pattern.constraints[1], Constraint::Literal(value)
                if matches!(&value.value, LiteralKind::Symbol(name) if name == "next")));
        }
    }

    #[test]
    fn interpret_connected_constraints_keep_precedence_inside_binding() {
        let parsed = parse_sexprs("?x&a&~b|c&d", file());
        let (constraint, consumed) = interpret_constraint_sequence(&parsed.exprs).unwrap();
        assert_eq!(consumed, parsed.exprs.len());
        let Constraint::And(binding, _) = constraint else {
            panic!("expected binding around alternatives");
        };
        assert_eq!(binding.len(), 2);
        assert!(matches!(&binding[0], Constraint::Variable(name, _) if name == "x"));
        let Constraint::Or(alternatives, _) = &binding[1] else {
            panic!("expected alternatives after binding");
        };
        assert_eq!(alternatives.len(), 2);
        let Constraint::And(first, _) = &alternatives[0] else {
            panic!("expected conjunction in first alternative");
        };
        assert_eq!(first.len(), 2);
        assert!(matches!(&first[0], Constraint::Literal(_)));
        assert!(matches!(&first[1], Constraint::Not(inner, _)
            if matches!(inner.as_ref(), Constraint::Literal(_))));
        assert!(matches!(&alternatives[1], Constraint::And(terms, _) if terms.len() == 2));
    }

    #[test]
    fn interpret_binding_exception_only_applies_at_start_of_field() {
        for (field, alternative_count, conjunction_index) in
            [("a&?x|b", 2, 0), ("a|?x&b|c", 3, 1), ("~a&b|c", 2, 0)]
        {
            let parsed = parse_sexprs(field, file());
            let (constraint, consumed) = interpret_constraint_sequence(&parsed.exprs).unwrap();
            assert_eq!(consumed, parsed.exprs.len());
            let Constraint::Or(alternatives, _) = constraint else {
                panic!("expected ordinary disjunction for {field}");
            };
            assert_eq!(alternatives.len(), alternative_count, "{field}");
            assert!(
                matches!(&alternatives[conjunction_index], Constraint::And(terms, _)
                if terms.len() == 2)
            );
        }
    }

    #[test]
    fn interpret_leading_binding_keeps_flat_conjunctions() {
        let parsed = parse_sexprs("?x&a&~b", file());
        let (constraint, consumed) = interpret_constraint_sequence(&parsed.exprs).unwrap();
        assert_eq!(consumed, parsed.exprs.len());
        let Constraint::And(terms, _) = constraint else {
            panic!("expected conjunction");
        };
        assert_eq!(terms.len(), 3);
        assert!(matches!(&terms[0], Constraint::Variable(name, _) if name == "x"));
        assert!(matches!(&terms[1], Constraint::Literal(_)));
        assert!(matches!(&terms[2], Constraint::Not(_, _)));
    }

    #[test]
    fn a_field_reads_a_colon_name_as_one_variable() {
        for (field, name) in [
            ("?x:n", "x:n"),
            ("$?x:n", "x:n"),
            ("?x:n:m", "x:n:m"),
            ("?x::n", "x::n"),
            ("?x:12:-3", "x:12:-3"),
            ("?x:01", "x:01"),
            ("?x:9999999999999999999", "x:9999999999999999999"),
            ("?x:?y", "x:?y"),
            ("?x: n", "x:"),
            ("?x:\"n\"", "x:"),
        ] {
            let (constraint, consumed) =
                interpret_constraint_sequence(&parse_sexprs(field, file()).exprs).unwrap();
            assert_eq!(consumed, 1, "{field}");
            assert!(
                matches!(&constraint, Constraint::Variable(found, _) | Constraint::MultiVariable(found, _) if found == name),
                "{field}: {constraint:?}"
            );
        }
        let connected = parse_sexprs("?x:n&~?y:n|:(eq ?x:n 1)", file()).exprs;
        let (constraint, consumed) = interpret_constraint_sequence(&connected).unwrap();
        assert_eq!(consumed, connected.len());
        let Constraint::And(terms, _) = constraint else {
            panic!("expected a binding constraint");
        };
        assert!(matches!(&terms[0], Constraint::Variable(name, _) if name == "x:n"));
    }

    /// As in CLIPS, `=` and `:` introduce a call, with or without white space
    /// before it, and are a symbol only as a part of one.
    #[test]
    fn a_field_reads_an_expression_only_after_a_lone_equals_or_colon() {
        for (field, predicate) in [
            ("=(f)", false),
            ("= (f)", false),
            (":(f)", true),
            (": (f)", true),
        ] {
            let (constraint, consumed) =
                interpret_constraint_sequence(&parse_sexprs(field, file()).exprs).unwrap();
            assert_eq!(consumed, 2, "{field}");
            assert_eq!(
                matches!(constraint, Constraint::Predicate(..)),
                predicate,
                "{field}"
            );
            assert!(matches!(
                constraint,
                Constraint::Predicate(..) | Constraint::ReturnValue(..)
            ));
        }
        for symbol in ["=?x", ":?x", "=1", "==", "::", "<-", "a:b", "a?b"] {
            let (constraint, consumed) =
                interpret_constraint_sequence(&parse_sexprs(symbol, file()).exprs).unwrap();
            assert_eq!(consumed, 1, "{symbol}");
            assert!(
                matches!(&constraint, Constraint::Literal(LiteralValue { value: LiteralKind::Symbol(name), .. }) if name == symbol),
                "{symbol}: {constraint:?}"
            );
        }
        for field in [
            "=", ":", "= 1", ": ?x", "=()", ":(1)", "~=", "?x&: y", "= =(f)",
        ] {
            let error =
                interpret_constraint_sequence(&parse_sexprs(field, file()).exprs).unwrap_err();
            assert!(
                error.message.contains("function call in parentheses after"),
                "{field}: {error}"
            );
        }
    }

    #[test]
    fn conditional_elements_name_no_relation_or_template() {
        let names = [
            "and", "or", "not", "test", "exists", "forall", "logical", "object",
        ];
        for name in names {
            for (source, role) in [
                (format!("(deffacts d ({name} 1))"), "a relation name"),
                (
                    format!("(deffacts d (a) ({name} (x 1)))"),
                    "a relation name",
                ),
                (
                    format!("(defrule r => (assert (a) ({name})))"),
                    "a relation name",
                ),
                (
                    format!("(deffunction f () (g (assert ({name} 1))))"),
                    "a relation name",
                ),
                (
                    format!("(deftemplate {name} (slot x))"),
                    "a deftemplate name",
                ),
                (format!("(deftemplate MAIN::{name})"), "a deftemplate name"),
            ] {
                let errors = interpret_source_inner(&source).errors;
                assert_eq!(errors.len(), 1, "{source}");
                assert_eq!(errors[0].kind, InterpretErrorKind::ReservedName, "{source}");
                assert_eq!(
                    errors[0].message,
                    format!(
                        "[PATTERN1] The symbol {name} has special meaning and may not be used as {role}."
                    ),
                    "{source}"
                );
                assert_eq!(
                    errors[0].span.start.offset,
                    source.rfind(name).unwrap() - {
                        if source.contains("MAIN::") {
                            "MAIN::".len()
                        } else {
                            0
                        }
                    }
                );
            }
        }
        for name in ["declare", "if", "while", "initial", "=>", "And"] {
            for source in [
                format!("(deffacts d ({name} 1))"),
                format!("(defrule r => (assert ({name} 1)))"),
                format!("(deftemplate {name} (slot x))"),
            ] {
                assert!(
                    interpret_source_inner(&source).errors.is_empty(),
                    "{source}"
                );
            }
        }
    }

    /// `patterns/522_*` in the corpus holds the CLIPS evidence.
    #[test]
    fn a_wildcard_is_a_field_by_itself() {
        let pattern_errors = |pattern: &str| {
            let source = format!("(defrule r {pattern} =>)");
            interpret_source_inner(&source).errors.len()
        };
        for field in [
            "?&~1", "?|6", "?x&?", "$?&~1", "~?", "~$?", "?x&~?", "a|?", "1&$?", "?&?", "? | 1",
            "~~1", "~~?x", "?x&", "~",
        ] {
            assert_eq!(pattern_errors(&format!("(u {field})")), 1, "{field}");
            assert_eq!(
                pattern_errors(&format!("(t (s a) (m {field}))")),
                1,
                "{field}"
            );
        }
        for fields in ["?", "$?", "? $? ?", "? ~1", "$? ?x&~1 ?", "? 1|2"] {
            assert_eq!(pattern_errors(&format!("(u {fields})")), 0, "{fields}");
            assert_eq!(pattern_errors(&format!("(t (m {fields}))")), 0, "{fields}");
        }
    }

    #[test]
    fn a_test_condition_is_exactly_one_call() {
        for (condition, valid) in [
            ("(test (eq 1 1))", true),
            ("(not (test (eq 1 1)))", true),
            ("(test)", false),
            ("(test TRUE)", false),
            ("(test 5)", false),
            ("(test ?x)", false),
            ("(test ?*g*)", false),
            ("(test ())", false),
            ("(test (1 2))", false),
            ("(test (eq 1 1) (eq 1 2))", false),
            ("(test (eq 1 1) TRUE)", false),
            ("(not (test TRUE))", false),
            ("(exists (a) (test (eq 1 1) x))", false),
        ] {
            let result = interpret_source_inner(&format!("(defrule r {condition} =>)"));
            assert_eq!(result.errors.is_empty(), valid, "{condition}: {result:?}");
        }
    }

    #[test]
    fn a_loop_body_without_do_starts_with_a_list() {
        for head in ["while FALSE", "loop-for-count (?i 1 2)", "loop-for-count 2"] {
            for (body, valid) in [
                ("do", true),
                ("do 1", true),
                ("do ?i (f)", true),
                ("(f)", true),
                ("(f) 1", true),
                ("", false),
                ("1", false),
                ("?i", false),
                ("done (f)", false),
            ] {
                let source = format!("({head} {body})");
                let parsed = parse_sexprs(&source, file());
                assert_eq!(
                    interpret_action_expr(&parsed.exprs[0]).is_ok(),
                    valid,
                    "{source}"
                );
                let rule = format!("(defrule r (a ?i) => {source})");
                assert_eq!(
                    interpret_source_inner(&rule).errors.is_empty(),
                    valid,
                    "{rule}"
                );
            }
        }
        // `progn$` and `foreach` take any body.
        for source in [
            "(progn$ (?i (f)) ?i)",
            "(foreach ?i (f) ?i)",
            "(foreach ?i (f))",
        ] {
            let parsed = parse_sexprs(source, file());
            assert!(interpret_action_expr(&parsed.exprs[0]).is_ok(), "{source}");
        }
    }

    #[test]
    fn a_switch_takes_empty_cases_before_one_default() {
        for (clauses, valid) in [
            ("", true),
            ("(case 1 then)", true),
            ("(case 1 then) (case then then) (default)", true),
            ("(case 1 then (switch 2 (default) (default)))", false),
            ("(case)", false),
            ("(case 1)", false),
            ("(case 1 2)", false),
            ("(case 1 2 then)", false),
            ("(default) (default 1)", false),
            ("(default 1) (case 1 then 1)", false),
            ("(default) 1", false),
        ] {
            let source = format!("(switch ?x {clauses})");
            let parsed = parse_sexprs(&source, file());
            assert_eq!(
                interpret_action_expr(&parsed.exprs[0]).is_ok(),
                valid,
                "{source}"
            );
        }
    }

    #[test]
    fn asserted_fields_drop_the_equals_sign_before_a_call() {
        let fields = |source: &str| {
            interpret_asserted_fields(&parse_sexprs(source, file()).exprs, NO_TEMPLATES)
        };
        let values = fields("=(f) x = (if a then b) (g =(h)) =x").unwrap();
        assert_eq!(values.len(), 5);
        assert!(matches!(&values[0], ActionExpr::FunctionCall(call) if call.name == "f"));
        assert!(matches!(&values[2], ActionExpr::If { .. }));
        // An argument of a call is no asserted field.
        assert!(matches!(&values[3], ActionExpr::FunctionCall(call) if call.args.len() == 2));
        for source in ["= x", "=", "= ?x:y", "=()", "= = (f)"] {
            let error = fields(source).unwrap_err();
            assert!(error.message.contains("after `=`"), "{source}: {error}");
        }

        // A list in an `assert` is a slot in the fact of a template, here `t`. In a
        // `modify` it is always one, also where the call is an argument.
        let call = |source: &str| {
            let parsed = parse_sexprs(source, file());
            let expression = interpret_action_expr_with(&parsed.exprs[0], &|name| name == "t");
            let ActionExpr::FunctionCall(call) = expression.unwrap() else {
                panic!("{source}");
            };
            call
        };
        let slot = |call: &FunctionCall, path: &[usize]| {
            let mut call = call.clone();
            for &index in path {
                let ActionExpr::FunctionCall(inner) = call.args.swap_remove(index) else {
                    panic!("expected a list");
                };
                call = inner;
            }
            (call.name, call.args.len())
        };
        let ordered = call("(assert (o (v =(f)) =(g)))");
        assert_eq!(slot(&ordered, &[0]), ("o".to_owned(), 2));
        assert_eq!(slot(&ordered, &[0, 0]), ("v".to_owned(), 2));
        // The loader refuses a `=` that introduces no value.
        let template = call("(assert (t (v =(f)) =(g)))");
        assert_eq!(slot(&template, &[0]), ("t".to_owned(), 3));
        assert_eq!(slot(&template, &[0, 0]), ("v".to_owned(), 1));
        for name in ["assert", "modify", "if", "while", "progn$", "bind"] {
            for values in ["1", "=(f)", "(and TRUE FALSE)"] {
                let template = call(&format!("(assert (t ({name} {values})))"));
                assert_eq!(slot(&template, &[0, 0]), (name.to_owned(), 1));
            }
        }
        for source in [
            "(modify ?f (if =(f) x))",
            "(printout t (duplicate ?f (if =(f) x)))",
        ] {
            let mutation = call(source);
            let path: &[usize] = if mutation.name == "modify" {
                &[1]
            } else {
                &[1, 1]
            };
            assert_eq!(slot(&mutation, path), ("if".to_owned(), 2), "{source}");
        }
    }

    /// `=`, `:` and `<-` name constructs and are values of expressions and
    /// facts, but `=` and `:` cannot start a fact or pattern.
    #[test]
    fn operator_symbols_are_names_and_values() {
        let interpret = |source: &str| {
            let parsed = parse_sexprs(source, file());
            interpret_constructs(&parsed.exprs, &InterpreterConfig::default())
        };
        for source in [
            "(defrule = =>)",
            "(defrule <- (a) =>)",
            "(defgeneric =)",
            "(deffacts : (a x : 1) (b y <- 2) (c a:b M:: =?x) (<- 1))",
            "(deftemplate = (slot =))",
            "(defglobal ?*g* = =)",
            "(defrule r (<- ?x) ?f <- (a) => (printout t = : <- a:b) (retract ?f))",
        ] {
            let result = interpret(source);
            assert!(result.errors.is_empty(), "{source}: {:?}", result.errors);
        }
        for source in [
            "(deffacts d (= 1))",
            "(deffacts d (: (f)))",
            "(defrule r (= 1) =>)",
            "(defrule r (: (a 1)) =>)",
            "(defrule r => (~ 1))",
            "(defrule r => (& 1 2))",
            "(defrule r => (printout t ?))",
            "(defrule r ? <- (a) =>)",
            "(deffacts d (a $?))",
            "(deffunction f (?))",
        ] {
            assert_eq!(interpret(source).errors.len(), 1, "{source}");
        }
    }

    #[test]
    fn a_colon_name_in_an_expression_splits_at_its_first_colon() {
        for (source, member, slot) in [
            ("?f:n", "f", "n"),
            ("$?f:n", "f", "n"),
            ("?f:n:m", "f", "n:m"),
            ("?f:42", "f", "42"),
        ] {
            let parsed = parse_sexprs(source, file());
            let expressions = interpret_action_exprs(&parsed.exprs).unwrap();
            let [expression] = expressions.as_slice() else {
                panic!("{source}: {expressions:?}");
            };
            assert_slot_reference(expression, member, slot);
            let ActionExpr::FunctionCall(call) = expression else {
                unreachable!();
            };
            let ActionExpr::Literal(slot) = &call.args[1] else {
                unreachable!();
            };
            assert_eq!(slot.span.end, call.span.end, "{source}");
            assert_eq!(call.span.end.offset, source.len(), "{source}");
        }
        let parsed = parse_sexprs("?f: (bind $?f:n:m 1)", file());
        let expressions = interpret_action_exprs(&parsed.exprs).unwrap();
        let [ActionExpr::Variable(name, _), ActionExpr::FunctionCall(bind)] =
            expressions.as_slice()
        else {
            panic!("{expressions:?}");
        };
        assert_eq!(name, "f:");
        assert_eq!(bind.args.len(), 2);
        assert!(matches!(&bind.args[0], ActionExpr::Variable(name, _) if name == "$?f:n:m"));
    }

    #[test]
    fn interpret_leading_binding_requires_constraint_after_connective() {
        for field in ["?x&", "$?x&", "?x&a|", "?x&a&"] {
            let parsed = parse_sexprs(field, file());
            let error = interpret_constraint_sequence(&parsed.exprs).unwrap_err();
            assert!(
                error.message.contains("expected constraint after"),
                "{field}"
            );
        }
    }

    #[test]
    fn interpret_multislot_binding_covers_every_disjunction_alternative() {
        for field in [
            "?t&a|b",
            "?t&~a|b",
            "?t&:(> ?t 0)|:(< ?t 10)",
            "$?t&:(> (length$ $?t) 0)|:(= (length$ $?t) 0)",
        ] {
            let result = interpret_source_inner(&format!(
                "(deftemplate item (multislot tags))
                 (defrule test (item (tags $? {field} $?)) =>)"
            ));
            assert!(result.errors.is_empty(), "{field}: {:?}", result.errors);
            let Construct::Rule(rule) = &result.constructs[1] else {
                panic!("expected rule");
            };
            let Pattern::Template(pattern) = &rule.patterns[0] else {
                panic!("expected template pattern");
            };
            let fields = &pattern.slot_constraints[0].constraints;
            assert_eq!(fields.len(), 3);
            assert!(matches!(&fields[0], Constraint::MultiWildcard(_)));
            assert!(matches!(&fields[2], Constraint::MultiWildcard(_)));
            let Constraint::And(terms, _) = &fields[1] else {
                panic!("expected binding around alternatives for {field}");
            };
            assert_eq!(terms.len(), 2);
            if field.starts_with('$') {
                assert!(matches!(&terms[0], Constraint::MultiVariable(name, _) if name == "t"));
            } else {
                assert!(matches!(&terms[0], Constraint::Variable(name, _) if name == "t"));
            }
            assert!(
                matches!(&terms[1], Constraint::Or(alternatives, _) if alternatives.len() == 2)
            );
        }
    }

    #[test]
    fn interpret_template_multislot_preserves_every_connected_field() {
        let parsed = parse_sexprs(
            "(deftemplate item (multislot tags))
             (defrule test (item (tags head $?middle ?last&~tail)) =>)",
            file(),
        );
        let result = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[1] else {
            panic!("expected rule");
        };
        let Pattern::Template(pattern) = &rule.patterns[0] else {
            panic!("expected template pattern");
        };
        let fields = &pattern.slot_constraints[0].constraints;
        assert_eq!(fields.len(), 3);
        assert!(matches!(&fields[0], Constraint::Literal(value)
            if matches!(&value.value, LiteralKind::Symbol(symbol) if symbol == "head")));
        assert!(matches!(&fields[1], Constraint::MultiVariable(name, _) if name == "middle"));
        assert!(matches!(&fields[2], Constraint::And(parts, _) if parts.len() == 2));
    }

    #[test]
    fn interpret_template_empty_multislot_is_distinct_from_wildcard() {
        let parsed = parse_sexprs(
            "(deftemplate item (multislot tags))
             (defrule empty (item (tags)) =>)
             (defrule one (item (tags ?)) =>)
             (defrule any (item (tags $?)) =>)",
            file(),
        );
        let result = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let fields: Vec<_> = result.constructs[1..]
            .iter()
            .map(|construct| {
                let Construct::Rule(rule) = construct else {
                    panic!("expected rule");
                };
                let Pattern::Template(pattern) = &rule.patterns[0] else {
                    panic!("expected template pattern");
                };
                pattern.slot_constraints[0].constraints.as_slice()
            })
            .collect();
        assert!(fields[0].is_empty());
        assert!(matches!(fields[1], [Constraint::Wildcard(_)]));
        assert!(matches!(fields[2], [Constraint::MultiWildcard(_)]));
    }

    #[test]
    fn interpret_template_connective_constraint() {
        let parsed = parse_sexprs(
            r"
            (deftemplate item (slot color))
            (defrule test (item (color ?c&~red)) => (printout t ok))
            ",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[1] else {
            panic!("expected Rule as second construct");
        };
        let Pattern::Template(tp) = &rule.patterns[0] else {
            panic!("expected template pattern");
        };
        assert_eq!(tp.slot_constraints.len(), 1);
        let sc = &tp.slot_constraints[0];
        assert_eq!(sc.slot_name, "color");
        let Constraint::And(terms, _) = &sc.constraints[0] else {
            panic!("expected And constraint in slot, got {:?}", sc.constraints);
        };
        assert_eq!(terms.len(), 2);
        assert!(matches!(&terms[0], Constraint::Variable(name, _) if name == "c"));
        assert!(matches!(&terms[1], Constraint::Not(_, _)));
    }

    #[test]
    fn interpret_ordered_predicate_constraint_preserved() {
        let parsed = parse_sexprs(
            "(defrule test (data ?x&:(> ?x 3)) => (printout t ok))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule");
        };
        let Pattern::Ordered(op) = &rule.patterns[0] else {
            panic!("expected ordered pattern");
        };
        let Constraint::And(terms, _) = &op.constraints[0] else {
            panic!("expected And constraint, got {:?}", op.constraints[0]);
        };
        assert_eq!(terms.len(), 2);
        assert!(matches!(&terms[0], Constraint::Variable(name, _) if name == "x"));
        assert!(matches!(
            &terms[1],
            Constraint::Predicate(SExpr::List(items, _), _) if items.len() == 3
        ));
    }

    #[test]
    fn interpret_ordered_return_value_constraint_preserved() {
        let parsed = parse_sexprs("(defrule test (data =(+ 1 2)) => (printout t ok))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule");
        };
        let Pattern::Ordered(op) = &rule.patterns[0] else {
            panic!("expected ordered pattern");
        };
        assert!(matches!(
            &op.constraints[0],
            Constraint::ReturnValue(SExpr::List(items, _), _) if items.len() == 3
        ));
    }

    #[test]
    fn interpret_negation_constraint() {
        // ~red should parse as Not(Literal("red"))
        let parsed = parse_sexprs("(defrule test (data ~red) => (printout t ok))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule");
        };
        let Pattern::Ordered(op) = &rule.patterns[0] else {
            panic!("expected ordered pattern");
        };
        assert_eq!(op.constraints.len(), 1);
        let Constraint::Not(inner, _) = &op.constraints[0] else {
            panic!("expected Not constraint, got {:?}", op.constraints[0]);
        };
        assert!(
            matches!(inner.as_ref(), Constraint::Literal(lit) if matches!(&lit.value, LiteralKind::Symbol(s) if s == "red"))
        );
    }

    // -------------------------------------------------------------------------
    // if/then/else parsing tests
    // -------------------------------------------------------------------------

    #[test]
    fn interpret_if_then_else_action() {
        let parsed = parse_sexprs(
            "(defrule test (data ?x) => (if (> ?x 0) then (assert (positive)) else (assert (negative))))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        assert_eq!(rule.actions.len(), 1);
        let ActionExpr::If {
            then_actions,
            else_actions,
            ..
        } = &rule.actions[0].call.args[0]
        else {
            panic!(
                "expected If in action args, got {:?}",
                rule.actions[0].call.args[0]
            );
        };
        assert_eq!(then_actions.len(), 1, "then branch should have one action");
        assert_eq!(else_actions.len(), 1, "else branch should have one action");
    }

    #[test]
    fn interpret_if_then_no_else_action() {
        let parsed = parse_sexprs(
            "(defrule test (data ?x) => (if (> ?x 0) then (assert (positive))))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        assert_eq!(rule.actions.len(), 1);
        let ActionExpr::If {
            then_actions,
            else_actions,
            ..
        } = &rule.actions[0].call.args[0]
        else {
            panic!("expected If in action args");
        };
        assert_eq!(then_actions.len(), 1);
        assert!(else_actions.is_empty(), "else branch should be empty");
    }

    #[test]
    fn interpret_else_without_actions_as_an_empty_progn() {
        for (source, expected) in [("(if ?x then a)", 0), ("(if ?x then a else)", 1)] {
            let parsed = parse_sexprs(source, file());
            let expression = interpret_action_expr(&parsed.exprs[0]).unwrap();
            let ActionExpr::If { else_actions, .. } = &expression else {
                panic!("expected If, got {expression:?}");
            };
            assert_eq!(else_actions.len(), expected, "{source}");
            assert!(else_actions.iter().all(|action| matches!(
                action,
                ActionExpr::FunctionCall(call) if call.name == "progn" && call.args.is_empty()
            )));
        }
    }

    #[test]
    fn interpret_if_then_multiple_actions_in_branch() {
        let parsed = parse_sexprs(
            "(defrule test (data ?x) => (if (> ?x 0) then (assert (p)) (assert (q)) else (assert (r))))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        let ActionExpr::If {
            then_actions,
            else_actions,
            ..
        } = &rule.actions[0].call.args[0]
        else {
            panic!("expected If in action args");
        };
        assert_eq!(then_actions.len(), 2, "then branch should have two actions");
        assert_eq!(else_actions.len(), 1, "else branch should have one action");
    }

    #[test]
    fn interpret_if_missing_then_keyword_is_error() {
        // `then` keyword is missing — should produce an error
        let parsed = parse_sexprs(
            "(defrule test (data ?x) => (if (> ?x 0) (assert (positive))))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(
            !result.errors.is_empty(),
            "should have reported a missing `then` error"
        );
    }

    #[test]
    fn interpret_if_in_deffunction_body() {
        let parsed = parse_sexprs(
            "(deffunction classify (?x) (if (> ?x 0) then positive else negative))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Function(func) = &result.constructs[0] else {
            panic!("expected Function construct");
        };
        assert_eq!(func.body.len(), 1);
        assert!(
            matches!(&func.body[0], ActionExpr::If { .. }),
            "expected If in function body"
        );
    }

    // =========================================================================
    // Loop special form tests
    // =========================================================================

    #[test]
    fn interpret_while_action() {
        let parsed = parse_sexprs(
            "(defrule test (data ?x) => (while (> ?x 0) do (printout t ?x)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        // Top-level action should be a synthetic FunctionCall wrapping a While.
        assert_eq!(rule.actions.len(), 1);
        assert_eq!(rule.actions[0].call.name, "while");
        assert_eq!(rule.actions[0].call.args.len(), 1);
        assert!(
            matches!(&rule.actions[0].call.args[0], ActionExpr::While { .. }),
            "expected While variant in args[0]"
        );
    }

    #[test]
    fn interpret_while_body_has_correct_actions() {
        let parsed = parse_sexprs(
            "(defrule test => (while (> ?x 1) do (printout t hello) (printout t world)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        let ActionExpr::While { body, .. } = &rule.actions[0].call.args[0] else {
            panic!("expected While");
        };
        assert_eq!(body.len(), 2, "while body should have 2 actions");
    }

    #[test]
    fn interpret_loop_for_count_action() {
        let parsed = parse_sexprs(
            "(defrule test => (loop-for-count (?i 1 10) do (printout t ?i)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        assert_eq!(rule.actions[0].call.name, "loop-for-count");
        let ActionExpr::LoopForCount { var_name, .. } = &rule.actions[0].call.args[0] else {
            panic!("expected LoopForCount");
        };
        assert_eq!(var_name.as_deref(), Some("i"));
    }

    #[test]
    fn interpret_loop_for_count_two_arg_spec() {
        // `(?var end)` form — start defaults to 1.
        let parsed = parse_sexprs(
            "(defrule test => (loop-for-count (?i 5) do (printout t ?i)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        let ActionExpr::LoopForCount {
            var_name, start, ..
        } = &rule.actions[0].call.args[0]
        else {
            panic!("expected LoopForCount");
        };
        assert_eq!(var_name.as_deref(), Some("i"));
        // Start should be the literal integer 1 (default).
        assert!(
            matches!(start.as_ref(), ActionExpr::Literal(lit) if matches!(lit.value, LiteralKind::Integer(1))),
            "expected start = 1"
        );
    }

    #[test]
    fn interpret_loop_for_count_anonymous() {
        // A bare end expression uses an anonymous counter.
        let parsed = parse_sexprs(
            "(defrule test => (loop-for-count 5 do (printout t hi)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        let ActionExpr::LoopForCount { var_name, .. } = &rule.actions[0].call.args[0] else {
            panic!("expected LoopForCount");
        };
        assert!(
            var_name.is_none(),
            "anonymous counter should have no var_name"
        );
    }

    #[test]
    fn loop_for_count_accepts_end_expressions_and_rejects_parenthesized_literals() {
        for bound in [
            "2",
            "?n",
            "(+ 1 1)",
            "?f:end",
            "(?i (+ 1 1))",
            "(?i 1 (+ 1 1))",
        ] {
            let expression = slot_reference_expression(&format!("(loop-for-count {bound} do yes)"));
            assert!(matches!(expression, ActionExpr::LoopForCount { .. }));
        }
        for bound in ["(2)", "(?i)", "(?f:end)", "()", "(?i 1 2 3)"] {
            let source = format!("(defrule bad => (loop-for-count {bound} do yes))");
            assert!(
                !interpret_source_inner(&source).errors.is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn method_queries_and_typed_wildcards_are_preserved() {
        let result = interpret_source_inner(
            "(defmethod select ((?x INTEGER FLOAT (> ?x 0)) ($?rest SYMBOL (member$ special ?rest))) ?x)",
        );
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let Construct::Method(method) = &result.constructs[0] else {
            panic!("expected method")
        };
        assert_eq!(method.parameters[0].type_restrictions, ["INTEGER", "FLOAT"]);
        assert!(
            matches!(&method.parameters[0].query, Some(ActionExpr::FunctionCall(call)) if call.name == ">")
        );
        assert_eq!(method.wildcard_parameter.as_deref(), Some("rest"));
        assert_eq!(method.wildcard_type_restrictions, ["SYMBOL"]);
        assert!(
            matches!(&method.wildcard_query, Some(ActionExpr::FunctionCall(call)) if call.name == "member$")
        );
        for source in [
            "(defmethod select ((?x (> ?x 0))) ?x)",
            "(defmethod select (($?rest SYMBOL)))",
            "(defmethod select (($?rest (> (length$ ?rest) 0))))",
        ] {
            assert!(interpret_source_inner(source).errors.is_empty(), "{source}");
        }
    }

    #[test]
    fn method_queries_accept_a_final_global_variable() {
        let result = interpret_source_inner(
            "(defmethod select ((?x INTEGER ?*enabled*) ($?rest ?*MAIN::rest-ok*)) ?x)",
        );
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let Construct::Method(method) = &result.constructs[0] else {
            panic!("expected method")
        };
        assert_eq!(method.parameters[0].type_restrictions, ["INTEGER"]);
        assert!(
            matches!(&method.parameters[0].query, Some(ActionExpr::GlobalVariable(name, _)) if name == "enabled")
        );
        assert!(method.wildcard_type_restrictions.is_empty());
        assert!(
            matches!(&method.wildcard_query, Some(ActionExpr::GlobalVariable(name, _)) if name == "MAIN::rest-ok")
        );
        for source in [
            "(defmethod bad ((?x ?*enabled* INTEGER)) ?x)",
            "(defmethod bad ((?x ?*enabled* (> ?x 0))) ?x)",
            "(defmethod bad ((?x ?y)) ?x)",
        ] {
            assert!(
                !interpret_source_inner(source).errors.is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn method_query_must_be_final_and_wildcard_must_be_last() {
        for source in [
            "(defmethod bad ((?x (> ?x 0) INTEGER)) ?x)",
            "(defmethod bad ((?x (> ?x 0) (< ?x 2))) ?x)",
            "(defmethod bad (($?rest SYMBOL) ?x) ?x)",
            "(defmethod bad (($?rest)) FALSE)",
            "(defmethod bad ((?x 42)) ?x)",
        ] {
            assert!(
                !interpret_source_inner(source).errors.is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn interpret_progn_dollar_action() {
        let parsed = parse_sexprs(
            "(defrule test (data $?items) => (progn$ (?item ?items) (printout t ?item)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        assert_eq!(rule.actions[0].call.name, "progn$");
        let ActionExpr::Progn { var_name, .. } = &rule.actions[0].call.args[0] else {
            panic!("expected Progn");
        };
        assert_eq!(var_name, "item");
    }

    #[test]
    fn field_loops_take_a_list_with_or_without_a_variable() {
        let interpret = |form: &str| {
            let source = format!("(deffunction f ($?l) {form})");
            interpret_source_inner(&source)
        };
        for (form, body_len) in [
            ("(progn$ ?l (printout t x))", 1),
            ("(progn$ $?l)", 0),
            ("(progn$ ?*g* a b)", 2),
            ("(progn$ (create$ 1 2) (printout t x))", 1),
            // The loader rejects a list that cannot be a multifield.
            ("(progn$ abc x)", 1),
        ] {
            let result = interpret(form);
            assert!(result.errors.is_empty(), "{form}: {:?}", result.errors);
            let Construct::Function(function) = &result.constructs[0] else {
                panic!("expected Function construct");
            };
            let ActionExpr::Progn { var_name, body, .. } = &function.body[0] else {
                panic!("expected Progn: {form}");
            };
            assert_eq!(var_name, UNNAMED_FIELD);
            assert_eq!(body.len(), body_len, "{form}");
        }
        for form in [
            "(progn$)",
            "(progn$ (5 6) x)",
            "(progn$ ($?x ?l) x)",
            "(progn$ (?x) x)",
            "(progn$ (?x ?l ?l) x)",
            "(progn$ () x)",
        ] {
            assert!(!interpret(form).errors.is_empty(), "{form}");
        }
    }

    #[test]
    fn interpret_foreach_action() {
        let parsed = parse_sexprs(
            "(defrule test (data $?items) => (foreach ?item ?items do (printout t ?item)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        // foreach is translated to a Progn variant wrapped in a "foreach" call.
        assert_eq!(rule.actions[0].call.name, "foreach");
        let ActionExpr::Progn { var_name, .. } = &rule.actions[0].call.args[0] else {
            panic!("expected Progn");
        };
        assert_eq!(var_name, "item");
    }

    #[test]
    fn interpret_while_in_deffunction_body() {
        let parsed = parse_sexprs(
            "(deffunction count-down (?n) (while (> ?n 0) do (bind ?*n* (- ?n 1))))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Function(func) = &result.constructs[0] else {
            panic!("expected Function construct");
        };
        assert_eq!(func.body.len(), 1);
        assert!(
            matches!(&func.body[0], ActionExpr::While { .. }),
            "expected While in function body"
        );
    }

    #[test]
    fn interpret_while_optional_do() {
        // `do` keyword is optional in while — both forms should parse successfully
        let parsed = parse_sexprs("(defrule test => (while (> ?x 0) (printout t ?x)))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "while without do should succeed");
    }

    #[test]
    fn interpret_loop_for_count_optional_do() {
        // `do` keyword is optional in loop-for-count — both forms should parse
        let parsed = parse_sexprs(
            "(defrule test => (loop-for-count (?i 1 5) (printout t ?i)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(
            result.errors.is_empty(),
            "loop-for-count without do should succeed"
        );
    }

    // -----------------------------------------------------------------------
    // Fact-query macro forms (do-for-fact, any-factp, etc.)
    // -----------------------------------------------------------------------

    #[test]
    fn interpret_do_for_fact_action() {
        let parsed = parse_sexprs(
            "(defrule test => (do-for-fact ((?f data)) TRUE (printout t ?f)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule construct");
        };
        assert_eq!(rule.actions.len(), 1);
        assert_eq!(rule.actions[0].call.name, "do-for-fact");
        // The sole argument is the wrapped QueryAction expression.
        assert_eq!(rule.actions[0].call.args.len(), 1);
        assert!(
            matches!(&rule.actions[0].call.args[0], ActionExpr::QueryAction { name, bindings, body, .. }
                if name == "do-for-fact" && bindings.len() == 1 && body.len() == 1),
            "unexpected QueryAction shape"
        );
    }

    #[test]
    fn interpret_do_for_all_facts_action() {
        let parsed = parse_sexprs(
            r"(defrule test => (do-for-all-facts ((?f data)) (> (fact-slot-value ?f val) 0) (printout t ?f crlf)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule");
        };
        assert_eq!(rule.actions[0].call.name, "do-for-all-facts");
        assert!(
            matches!(&rule.actions[0].call.args[0], ActionExpr::QueryAction { bindings, body, .. }
                if bindings.len() == 1 && body.len() == 1)
        );
    }

    #[test]
    fn interpret_any_factp_action() {
        // any-factp used as a condition inside an if form.
        let parsed = parse_sexprs(
            r"(defrule test => (if (any-factp ((?f data)) TRUE) then (printout t found)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
    }

    #[test]
    fn interpret_find_all_facts_action() {
        let parsed = parse_sexprs(
            r"(defrule test => (bind ?result (find-all-facts ((?f data)) TRUE)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
    }

    #[test]
    fn interpret_find_fact_action() {
        let parsed = parse_sexprs(
            r"(defrule test => (bind ?r (find-fact ((?f person)) (eq (fact-slot-value ?f name) Alice))))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
    }

    #[test]
    fn interpret_query_action_multi_binding() {
        // Two binding variables in a single query macro.
        let parsed = parse_sexprs(
            r"(defrule test => (do-for-all-facts ((?a person) (?b address)) TRUE (printout t ?a ?b)))",
            file(),
        );
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(result.errors.is_empty(), "errors: {:?}", result.errors);
        let Construct::Rule(rule) = &result.constructs[0] else {
            panic!("expected Rule");
        };
        assert!(
            matches!(&rule.actions[0].call.args[0], ActionExpr::QueryAction { bindings, .. }
                if bindings.len() == 2)
        );
    }

    #[test]
    fn interpret_query_action_missing_binding_list_is_error() {
        let parsed = parse_sexprs("(defrule test => (do-for-fact TRUE))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(
            !result.errors.is_empty(),
            "should error: missing binding list"
        );
    }

    #[test]
    fn interpret_query_action_bad_binding_var_is_error() {
        // Using a plain symbol instead of ?var in a binding is an error.
        let parsed = parse_sexprs("(defrule test => (do-for-fact ((f data)) TRUE))", file());
        let config = InterpreterConfig::default();
        let result = interpret_constructs(&parsed.exprs, &config);
        assert!(
            !result.errors.is_empty(),
            "should error: bad binding variable"
        );
    }

    #[test]
    fn query_bindings_require_nonempty_named_single_field_members() {
        for name in [
            "do-for-fact",
            "do-for-all-facts",
            "delayed-do-for-all-facts",
            "any-factp",
            "find-fact",
            "find-all-facts",
        ] {
            for (bindings, diagnostic) in [
                ("()", "at least one query member binding"),
                ("(())", "?variable and template restriction"),
                ("((? item))", "named single-field query member"),
                ("(($? item))", "named single-field query member"),
                ("(($?f item))", "named single-field query member"),
                ("((f item))", "named single-field query member"),
                ("((?*f* item))", "named single-field query member"),
                ("((?f))", "at least one template restriction"),
            ] {
                let source = format!("({name} {bindings} TRUE)");
                let parsed = parse_sexprs(&source, file());
                assert!(parsed.errors.is_empty(), "{source}: {:?}", parsed.errors);
                let error =
                    interpret_action_expr_inner(&parsed.exprs[0], NO_TEMPLATES).unwrap_err();
                assert!(error.message.contains(diagnostic), "{source}: {error:?}");
            }
        }
    }

    #[test]
    fn query_bindings_reject_duplicate_members_within_one_scope() {
        for name in [
            "do-for-fact",
            "do-for-all-facts",
            "delayed-do-for-all-facts",
            "any-factp",
            "find-fact",
            "find-all-facts",
        ] {
            let source = format!("({name} ((?f item) (?f other)) TRUE)");
            let parsed = parse_sexprs(&source, file());
            let error = interpret_action_expr_inner(&parsed.exprs[0], NO_TEMPLATES).unwrap_err();
            assert!(
                error.message.contains("duplicate query member ?f"),
                "{error:?}"
            );
            assert_eq!(error.span.start.offset, source.rfind("?f").unwrap());
        }
    }

    #[test]
    fn a_global_after_a_dollar_sign_is_an_expansion_of_it() {
        let source = "(create$ 1 $?*M::g* ?*g*)";
        let ActionExpr::FunctionCall(call) = slot_reference_expression(source) else {
            panic!("expected a call");
        };
        let ActionExpr::FunctionCall(expansion) = &call.args[1] else {
            panic!("expected an expansion: {:?}", call.args);
        };
        assert_eq!(expansion.name, "expand$");
        assert!(
            matches!(&expansion.args[..], [ActionExpr::GlobalVariable(name, span)]
            if name == "M::g" && *span == expansion.span)
        );
        assert_eq!(
            &source[expansion.span.start.offset..expansion.span.end.offset],
            "$?*M::g*"
        );
        assert!(matches!(&call.args[2], ActionExpr::GlobalVariable(name, _) if name == "g"));
    }

    /// CLIPS reads a name there, or a value that is not a global.
    #[test]
    fn a_global_after_a_dollar_sign_names_nothing() {
        for source in [
            "(deffunction f ($?*g*) 1)",
            "(defmethod f ($?*g*) 1)",
            "(defmethod f (($?*g* INTEGER)) 1)",
            "(defmethod f ((?x INTEGER $?*g*)) 1)",
            "(defglobal $?*g* = 1)",
            "(defrule r (a $?*g*) =>)",
            "(defrule r (a ?x&$?*g*) =>)",
            "(defrule r (a 1|~$?*g*) =>)",
            "(defrule r (a = $?*g*) =>)",
            "(defrule r (test $?*g*) =>)",
            "(defrule r $?*g* <- (a) =>)",
            "(defrule r => (assert $?*g*))",
            "(defrule r => (assert ($?*g* 1)))",
            "(defrule r => ($?*g* 1))",
            "(defrule r => (foreach $?*g* (create$ 1) 1))",
            "(defrule r => (progn$ ($?*g* (create$ 1)) 1))",
            "(defrule r => (loop-for-count ($?*g* 1 2) 1))",
            "(defrule r => (do-for-fact (($?*g* a)) TRUE 1))",
            "(deftemplate t (slot a (type $?*g*)))",
            "(deftemplate t (slot a (allowed-values $?*g*)))",
        ] {
            let parsed = parse_sexprs(source, file());
            let result = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
            assert!(!result.errors.is_empty(), "{source}");
            let offset = result.errors[0].span.start.offset;
            assert!(offset <= source.find("$?*g*").unwrap(), "{source}");
        }
    }

    #[test]
    fn query_restrictions_preserve_expression_kinds_order_and_spans() {
        for name in [
            "do-for-fact",
            "do-for-all-facts",
            "delayed-do-for-all-facts",
            "any-factp",
            "find-fact",
            "find-all-facts",
        ] {
            let source = format!(
                "({name} ((?f item ?target ?*global* (create$ other item) 42 \"item\")) TRUE)"
            );
            let expression = slot_reference_expression(&source);
            let ActionExpr::QueryAction { bindings, .. } = expression else {
                panic!("expected query");
            };
            let [binding] = bindings.as_slice() else {
                panic!("expected one member");
            };
            assert_eq!(binding.variable, "f");
            assert_eq!(binding.span.start.offset, source.find("(?f").unwrap());
            assert_eq!(binding.span.end.offset, source.rfind(") TRUE").unwrap());
            let [literal, local, global, call, number, string] = binding.restrictions.as_slice()
            else {
                panic!("expected all six restriction expressions");
            };
            assert!(matches!(literal, ActionExpr::Literal(value)
                if matches!(&value.value, LiteralKind::Symbol(name) if name == "item")));
            assert!(matches!(local, ActionExpr::Variable(name, span)
                if name == "target" && span.start.offset == source.find("?target").unwrap()));
            assert!(matches!(global, ActionExpr::GlobalVariable(name, _) if name == "global"));
            assert!(matches!(call, ActionExpr::FunctionCall(call)
                if call.name == "create$" && call.args.len() == 2));
            // Value type and declaration visibility are runtime/loader concerns.
            assert!(matches!(number, ActionExpr::Literal(value)
                if matches!(value.value, LiteralKind::Integer(42))));
            assert!(matches!(string, ActionExpr::Literal(value)
                if matches!(&value.value, LiteralKind::String(name) if name == "item")));
        }
    }

    #[test]
    fn query_restrictions_preserve_compact_references_and_nested_lexical_forms() {
        let expression = slot_reference_expression(
            "(any-factp ((?f ?outer:kind (if TRUE then item else other) \
             (progn$ (?f (create$ item)) ?f) \
             (if (any-factp ((?f item)) ?f:enabled) then item else other))) TRUE)",
        );
        let ActionExpr::QueryAction { bindings, .. } = expression else {
            panic!("expected query");
        };
        let [binding] = bindings.as_slice() else {
            panic!("expected one member");
        };
        let [compact, conditional, iterator, nested] = binding.restrictions.as_slice() else {
            panic!("expected four restrictions");
        };
        assert_slot_reference(compact, "outer", "kind");
        assert!(matches!(conditional, ActionExpr::If { .. }));
        assert!(matches!(iterator, ActionExpr::Progn { var_name, .. } if var_name == "f"));
        assert!(matches!(nested, ActionExpr::If { condition, .. }
            if matches!(condition.as_ref(), ActionExpr::QueryAction { .. })));
    }

    #[test]
    fn query_child_walk_includes_restrictions_before_predicate_and_body() {
        let expression = slot_reference_expression(
            "(do-for-fact ((?a (sym-cat first) item) (?b ?target)) \
             (> ?a:value 0) (printout t ?b:value))",
        );
        let mut children = Vec::new();
        expression.push_children(&mut children);
        assert_eq!(children.len(), 5);
        assert!(matches!(children[0], ActionExpr::FunctionCall(call) if call.name == "sym-cat"));
        assert!(matches!(children[1], ActionExpr::Literal(_)));
        assert!(matches!(children[2], ActionExpr::Variable(name, _) if name == "target"));
        assert!(matches!(children[3], ActionExpr::FunctionCall(call) if call.name == ">"));
        assert!(matches!(children[4], ActionExpr::FunctionCall(call) if call.name == "printout"));
    }

    #[test]
    fn query_result_forms_reject_body_after_the_complete_predicate() {
        for name in ["any-factp", "find-fact", "find-all-facts"] {
            for predicate in ["TRUE", "?f:enabled", "(> ?f:value 10)"] {
                for trailing in ["ignored", "(printout t wrong)", "?f:other"] {
                    let source = format!("({name} ((?f item)) {predicate} {trailing})");
                    let parsed = parse_sexprs(&source, file());
                    let error =
                        interpret_action_expr_inner(&parsed.exprs[0], NO_TEMPLATES).unwrap_err();
                    assert!(
                        error.message.contains("does not accept body expressions"),
                        "{error:?}"
                    );
                    assert_eq!(error.span.start.offset, source.len() - trailing.len() - 1);
                }
            }
        }
    }

    fn assert_query_literal_binding(binding: &QueryBinding, variable: &str, template: &str) {
        assert_eq!(binding.variable, variable);
        assert!(
            matches!(binding.restrictions.as_slice(), [ActionExpr::Literal(value)]
            if matches!(&value.value, LiteralKind::Symbol(name) if name == template))
        );
    }

    #[test]
    fn query_result_forms_preserve_compact_predicates_and_binding_order() {
        for name in ["any-factp", "find-fact", "find-all-facts"] {
            let expression = slot_reference_expression(&format!(
                "({name} ((?second right) (?first left)) ?second:enabled)"
            ));
            let ActionExpr::QueryAction {
                bindings,
                query,
                body,
                ..
            } = expression
            else {
                panic!("expected query");
            };
            assert_eq!(bindings.len(), 2);
            assert_query_literal_binding(&bindings[0], "second", "right");
            assert_query_literal_binding(&bindings[1], "first", "left");
            assert_slot_reference(&query, "second", "enabled");
            assert!(body.is_empty());
        }
    }

    #[test]
    fn nested_query_members_can_shadow_outer_members() {
        let expression = slot_reference_expression(
            "(any-factp ((?f item)) (any-factp ((?f other)) ?f:enabled))",
        );
        let ActionExpr::QueryAction {
            bindings, query, ..
        } = expression
        else {
            panic!("expected outer query");
        };
        assert_eq!(bindings.len(), 1);
        assert_query_literal_binding(&bindings[0], "f", "item");
        let ActionExpr::QueryAction {
            bindings,
            query,
            body,
            ..
        } = query.as_ref()
        else {
            panic!("expected nested query");
        };
        assert_eq!(bindings.len(), 1);
        assert_query_literal_binding(&bindings[0], "f", "other");
        assert_slot_reference(query, "f", "enabled");
        assert!(body.is_empty());
    }

    #[test]
    fn only_a_fact_of_a_template_has_slots_named_like_special_forms() {
        let parsed = parse_sexprs("(assert (t (if a then b)) (r (if a then b)))", file());
        let templates = |name: &str| name == "t";
        let ActionExpr::FunctionCall(call) =
            interpret_action_expr_with(&parsed.exprs[0], &templates).unwrap()
        else {
            panic!("expected assert");
        };
        let [ActionExpr::FunctionCall(template), ActionExpr::FunctionCall(ordered)] =
            call.args.as_slice()
        else {
            panic!("expected two facts");
        };
        let [ActionExpr::FunctionCall(slot)] = template.args.as_slice() else {
            panic!("expected a slot");
        };
        assert_eq!((slot.name.as_str(), slot.args.len()), ("if", 3));
        assert!(matches!(ordered.args[..], [ActionExpr::If { .. }]));

        for slot in [
            "(if 3)",
            "(while)",
            "(switch on)",
            "(assert x)",
            "(bind)",
            "(foreach)",
        ] {
            for (relation, valid) in [
                ("t", true),
                ("r", slot == "(switch on)" || slot == "(bind)"),
            ] {
                let source = format!("(progn (assert ({relation} {slot})))");
                let parsed = parse_sexprs(&source, file());
                let result = interpret_action_expr_with(&parsed.exprs[0], &templates);
                assert_eq!(result.is_ok(), valid, "{source}: {result:?}");
            }
        }
        // The definition of the templates decides also inside a construct.
        let source = "(defrule r => (if TRUE then (assert (t (if 3)))))";
        let forms = parse_sexprs(source, file()).exprs;
        let config = InterpreterConfig::default();
        assert_eq!(interpret_constructs(&forms, &config).errors.len(), 1);
        let result = interpret_constructs_with(&forms, &config, &templates);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
    }

    #[test]
    fn a_misplaced_equals_sign_stays_in_a_slot() {
        let parsed = parse_sexprs("(modify ?f (a =(f)) (b x = 3))", file());
        let ActionExpr::FunctionCall(call) = interpret_action_expr(&parsed.exprs[0]).unwrap()
        else {
            panic!("expected modify");
        };
        let lengths: Vec<_> = call.args[1..]
            .iter()
            .map(|slot| match slot {
                ActionExpr::FunctionCall(slot) => slot.args.len(),
                other => panic!("expected a slot: {other:?}"),
            })
            .collect();
        assert_eq!(lengths, [1, 3]);
    }

    #[test]
    fn errors_of_operands_and_function_names_have_their_own_kind() {
        use InterpretErrorKind::{
            DuplicateQueryMember, ExpectedExpression, FunctionName, InvalidStructure,
            MissingElement,
        };
        for (source, kind) in [
            ("(3 4)", FunctionName),
            ("(+ 1 ())", FunctionName),
            ("(+ 1 ?)", ExpectedExpression),
            ("(+ 1 &)", ExpectedExpression),
            ("(if)", ExpectedExpression),
            ("(if TRUE)", MissingElement),
            ("(foreach)", MissingElement),
            ("(foreach ?x)", ExpectedExpression),
            ("(progn$ (?x))", ExpectedExpression),
            ("(switch 1 (case))", ExpectedExpression),
            ("(assert (a ?))", InvalidStructure),
            ("(any-factp ((?f t) (?f t)) TRUE)", DuplicateQueryMember),
        ] {
            let parsed = parse_sexprs(source, file());
            let error = interpret_action_expr(&parsed.exprs[0]).unwrap_err();
            assert_eq!(error.kind, kind, "{source}");
        }
    }
}
