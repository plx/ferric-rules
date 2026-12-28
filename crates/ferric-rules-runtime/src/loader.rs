//! Source code loader for CLIPS-compatible syntax.
//!
//! This module provides functionality to load CLIPS source code from strings
//! or files and convert it into engine-level constructs: Stage 2
//! interpretation of every supported construct, pattern validation, rule
//! compilation into the Rete network, and top-level `(assert ...)` forms.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use thiserror::Error;

use crate::builtin_validation::{supplied_fields, SuppliedFields};
use crate::qualified_name::{parse_qualified_name, QualifiedName};

use ferric_rules_core::compiler::MAX_ALPHA_TESTS;
use ferric_rules_core::{
    AlphaEntryType, AtomKey, Comparison, ComparisonOp, CompilableCondition, CompilablePattern,
    CompileResult, ConditionCompilationPlan, ConstantTest, ConstantTestType, ExpressionKey,
    FerricString, FieldKey, InstanceName, JoinKey, JoinTestType, MatchCondition, PatternExpression,
    PatternPath, PatternTest, PatternWalk, Relation, RulePriming, Salience, SequenceField,
    SequencePattern, SequenceSegment, SequenceSource, SlotIndex, Symbol, Value,
};
use ferric_rules_parser::{
    interpret_construct_before, interpret_constructs, interpret_constructs_with, parse_sexprs,
    parse_sexprs_at, ActionExpr, Atom, Constraint, Construct, DefaultValue, FactBody,
    FactsConstruct, FileId, FunctionCall, FunctionConstruct, GenericConstruct, GlobalConstruct,
    InterpretError, InterpreterConfig, LiteralKind, MethodConstruct, ModuleConstruct, ParseError,
    ParseErrorKind, Pattern, RuleConstruct, SExpr, SlotDefinition, SlotType, Span,
    TemplateConstruct,
};

use crate::actions::{CompiledRuleInfo, CompiledTestCondition};
use crate::engine::{Engine, EngineError};
use crate::field_scanner::ScanNotice;
use crate::forward_references::ForwardReferences;
use crate::functions::{
    insert_module_entry, remove_module_entry, CallableEntry, MethodPlacement, RegisteredMethod,
    UserFunction,
};
use crate::pattern_path::{FieldPlacement, PartTest, PatternSlot};
use crate::query_identity::QueryNames;
use crate::query_source_order::Source;
use crate::slot_constraints::RuntimeSlotConstraints;
use crate::template_identity::OwnedRelation;
use crate::templates::RegisteredTemplate;
use crate::tracing_support::{ferric_event, ferric_span};
use crate::variable_validation::{variable_name, CheckedReads, InvalidBody};
// GenericRegistry accessed via self.generics (field on Engine)

/// Derived name index, rebuilt from definitions when restoring a snapshot.
pub(crate) type TemplateLocalIndex =
    rustc_hash::FxHashMap<Box<str>, smallvec::SmallVec<[ferric_rules_core::TemplateId; 2]>>;

#[derive(Debug)]
pub(crate) enum TemplateLookupError {
    Unknown,
    NotVisible,
    Ambiguous(smallvec::SmallVec<[crate::modules::ModuleId; 2]>),
}

/// Borrowed template lookup state shared by loading and expression queries.
/// Visibility is evaluated against the live module registry on every lookup.
#[derive(Clone, Copy)]
pub(crate) struct TemplateResolver<'a> {
    pub(crate) template_local_ids: &'a TemplateLocalIndex,
    pub(crate) template_modules:
        &'a slotmap::SecondaryMap<ferric_rules_core::TemplateId, crate::modules::ModuleId>,
    pub(crate) module_registry: &'a crate::modules::ModuleRegistry,
    pub(crate) declaration_owners: &'a crate::template_identity::DeclarationOwners,
}

impl TemplateResolver<'_> {
    pub(crate) fn resolve_reference(
        &self,
        raw_name: &str,
        current_module: crate::modules::ModuleId,
    ) -> Result<ferric_rules_core::TemplateId, String> {
        self.resolve_id(raw_name, current_module).map_err(|error| {
            let current_module_label = self.module_registry.module_name(current_module).unwrap_or("?");
            match error {
                TemplateLookupError::Unknown => format!("unknown template `{raw_name}`"),
                TemplateLookupError::NotVisible => format!(
                    "template `{raw_name}` is not visible from module `{current_module_label}`"
                ),
                TemplateLookupError::Ambiguous(modules) => {
                    let modules: BTreeSet<_> = modules.iter().map(|module| {
                        self.module_registry.module_name(*module).unwrap_or("?")
                    }).collect();
                    format!(
                        "template `{raw_name}` is ambiguous from module `{current_module_label}` (matches modules: {})",
                        modules.into_iter().collect::<Vec<_>>().join(", ")
                    )
                }
            }
        })
    }

    /// Resolve without allocating diagnostics that ordered-relation probes discard.
    /// Only name candidates are indexed; visibility is always checked live.
    pub(crate) fn resolve_id(
        &self,
        raw_name: &str,
        current_module: crate::modules::ModuleId,
    ) -> Result<ferric_rules_core::TemplateId, TemplateLookupError> {
        let (qualified_module_name, wanted_local_name) = Engine::template_ref_parts(raw_name);
        let candidates = self
            .template_local_ids
            .get(wanted_local_name)
            .ok_or(TemplateLookupError::Unknown)?;
        let module_for = |id| {
            self.template_modules
                .get(id)
                .copied()
                .unwrap_or_else(|| self.module_registry.main_module_id())
        };
        let choose = |ids: smallvec::SmallVec<[ferric_rules_core::TemplateId; 2]>| {
            if ids.len() == 1 {
                Ok(ids[0])
            } else {
                Err(TemplateLookupError::Ambiguous(
                    ids.into_iter().map(module_for).collect(),
                ))
            }
        };
        if let Some(module_name) = qualified_module_name {
            let target_module = self
                .module_registry
                .get_by_name(module_name)
                .ok_or(TemplateLookupError::Unknown)?;
            let matches: smallvec::SmallVec<_> = candidates
                .iter()
                .copied()
                .filter(|id| module_for(*id) == target_module)
                .collect();
            if matches.is_empty() {
                return Err(TemplateLookupError::Unknown);
            }
            let id = choose(matches)?;
            if !self.module_registry.is_construct_visible(
                current_module,
                target_module,
                "deftemplate",
                wanted_local_name,
            ) {
                return Err(TemplateLookupError::NotVisible);
            }
            return Ok(id);
        }
        let local: smallvec::SmallVec<_> = candidates
            .iter()
            .copied()
            .filter(|id| module_for(*id) == current_module)
            .collect();
        if !local.is_empty() {
            return choose(local);
        }
        // MAIN can import a deftemplate of a name that one of its own relations has.
        if self
            .declaration_owners
            .get(wanted_local_name)
            .is_some_and(|owners| owners.contains(&current_module))
        {
            return Err(TemplateLookupError::NotVisible);
        }
        let visible: smallvec::SmallVec<_> = candidates
            .iter()
            .copied()
            .filter(|id| {
                self.module_registry.is_construct_visible(
                    current_module,
                    module_for(*id),
                    "deftemplate",
                    wanted_local_name,
                )
            })
            .collect();
        if visible.is_empty() {
            return Err(TemplateLookupError::NotVisible);
        }
        choose(visible)
    }
}

/// Resolve predicate call names before candidate iteration, including empty
/// queries. A callable being defined can refer to itself before registration.
pub(crate) fn validate_query_callable(
    raw_name: &str,
    functions: &crate::functions::FunctionEnv,
    generics: &crate::functions::GenericRegistry,
    modules: &crate::modules::ModuleRegistry,
    current_module: crate::modules::ModuleId,
    self_name: Option<&str>,
) -> Result<(), String> {
    if self_name == Some(raw_name)
        || matches!(raw_name, "call-next-method" | "println")
        || crate::evaluator::is_builtin_callable(raw_name)
    {
        return Ok(());
    }
    let unknown =
        || format!("[EXPRNPSR3] query predicate callable `{raw_name}` is not declared or visible");
    let qualified = parse_qualified_name(raw_name).map_err(|_| unknown())?;
    let visible =
        |owner, name: &str, kind| modules.is_construct_visible(current_module, owner, kind, name);
    let (name, requested_module) = match &qualified {
        QualifiedName::Qualified { module, name } => (
            name.as_str(),
            Some(modules.get_by_name(module).ok_or_else(unknown)?),
        ),
        QualifiedName::Unqualified(name) => (name.as_str(), None),
    };
    if let Some(owner) = requested_module {
        let callable =
            |kind| modules.is_callable_by_qualified_name(current_module, owner, kind, name);
        if (functions.contains(owner, name) && callable("deffunction"))
            || (generics.contains(owner, name) && callable("defgeneric"))
        {
            return Ok(());
        }
        return Err(unknown());
    }
    if functions.contains(current_module, name) || generics.contains(current_module, name) {
        return Ok(());
    }
    // As when the call runs, a visible defgeneric comes before a deffunction.
    for (kind, owners) in [
        ("defgeneric", generics.modules_for_name(name)),
        ("deffunction", functions.modules_for_name(name)),
    ] {
        match owners
            .into_iter()
            .filter(|owner| visible(*owner, name, kind))
            .count()
        {
            0 => {}
            1 => return Ok(()),
            _ => {
                return Err(format!(
                    "[EXPRNPSR3] query predicate callable `{raw_name}` is ambiguous"
                ))
            }
        }
    }
    Err(unknown())
}

/// Translated rule data including fact-address variable bindings.
struct TranslatedRule {
    salience: Salience,
    conditions: Vec<CompilableCondition>,
    fact_address_vars: HashMap<String, usize>,
    /// Test conditions referenced by match-time predicate nodes.
    test_conditions: Vec<CompiledTestCondition>,
}

struct PreparedRuleInstallation {
    plan: ConditionCompilationPlan,
    info: Arc<CompiledRuleInfo>,
    module: crate::modules::ModuleId,
}

/// A field disjunction compiled as one alpha `Any` test, kept so the pattern
/// can evaluate it as an expression if its alpha path is over budget.
#[derive(Clone)]
struct AlphaDisjunction {
    /// Position of the `Any` test in the pattern's constant tests.
    index: usize,
    slot: SlotIndex,
    constraint: Constraint,
    key: ExpressionKey,
}

/// A constraint that reads its own pattern alone and needs the evaluator. As in
/// CLIPS, it runs when the fact is asserted.
#[derive(Clone)]
struct LocalExpression {
    /// How many constant tests come before it.
    after: usize,
    slot: SlotIndex,
    key: ExpressionKey,
    expression: crate::evaluator::RuntimeExpr,
    /// The internal variable for the field, if it reads that.
    field: Option<Symbol>,
}

/// The internal variable through which a [`LocalExpression`] reads its field. No
/// source variable can have this name.
const FIELD_VARIABLE: &str = "(field)";

/// What the constraints of a pattern have been translated to so far.
#[derive(Clone, Default)]
struct PatternTests {
    constant_tests: Vec<ConstantTest>,
    expressions: Vec<LocalExpression>,
    /// The fields that start with a variable, which bind it or equal its value
    /// in an earlier pattern.
    variable_slots: Vec<(SlotIndex, Symbol)>,
    /// Comparisons with variables of earlier patterns, in source order.
    join_comparisons: Vec<(SlotIndex, Symbol, JoinTestType)>,
    /// What the evaluator tests with earlier patterns. CLIPS runs the tests of a
    /// join in source order, so later comparisons join them.
    join_expressions: Vec<crate::evaluator::RuntimeExpr>,
    /// What makes all of these the same as those of another pattern in CLIPS.
    join_key: JoinKey,
    /// Whether something is missing there, so that no other rule can have the same.
    is_unique: bool,
    seen_variable_slots: HashMap<Symbol, SlotIndex>,
    /// The last field so far that starts with each variable. The constraints of the
    /// pattern refer to it, as in CLIPS, so that it does not matter how they do.
    last_variable_slots: HashMap<Symbol, SlotIndex>,
    alpha_disjunctions: Vec<AlphaDisjunction>,
    /// Internal variables that join expressions read a field through.
    slot_runtime_vars: HashMap<SlotIndex, String>,
    /// The nodes of the pattern's path that test its fields.
    nodes: HashMap<SlotIndex, usize>,
    /// Whether the field that is being translated belongs to an ordered pattern
    /// or a multislot without any multifield. CLIPS then compares it with a `$?`
    /// variable as a multifield of one value. Any other single value equals no
    /// multifield.
    in_fixed_fields: bool,
    /// Whether an `and` in a predicate constraint becomes several constant tests. See
    /// [`Engine::translate_predicate`]. A pattern has room for a limited number of
    /// them, and one that would have more is not one of separate constraints either.
    splits_conjunctions: bool,
}

impl PatternTests {
    /// After an empty multislot, CLIPS analyses the later slots twice, so their tests
    /// are in the join once more.
    fn repeat_keys(&mut self, slots: &[PatternSlot<'_>]) {
        let last = slots.iter().rposition(|slot| slot.multifield);
        let Some(last) = last.filter(|&last| slots[last].constraints.is_empty()) else {
            return;
        };
        let after = slots[last + 1..].iter().map(|slot| slot.constraints.len());
        let first = self.join_key.fields.len() - after.sum::<usize>();
        let fields = self.join_key.fields[first..].iter();
        let tests: Vec<_> = fields
            .flat_map(|field| field.tests.iter().cloned())
            .collect();
        if !tests.is_empty() {
            self.join_key.fields.push(FieldKey {
                tests: vec![ExpressionKey::list(tests)],
                ..FieldKey::default()
            });
        }
    }

    /// Note how CLIPS compares a part of the current field, if it tests that in the
    /// join. The parts of alternatives are compared as a whole.
    fn add_key(&mut self, part: &PartTest) {
        let Some(field) = self.join_key.fields.last_mut() else {
            return;
        };
        match part {
            PartTest::Join(test) => {
                field.tests.extend(test.key.clone().conjuncts());
                field.reads.extend(&test.reads);
            }
            PartTest::Pattern(_) => {}
            PartTest::None => self.is_unique = true,
        }
    }
}

/// What an error in the expression of a predicate constraint names as its place.
const PREDICATE_CONTEXT: &str = "predicate constraint translation";

/// The arguments of a call of `and` or `or` that has several.
fn logical_arguments<'a>(expression: &'a SExpr, function: &str) -> Option<&'a [SExpr]> {
    match expression.as_list()? {
        [name, arguments @ ..] if arguments.len() > 1 && name.as_symbol() == Some(function) => {
            Some(arguments)
        }
        _ => None,
    }
}

/// How many tests constraints have, each argument of an `and` counted.
fn count_conjuncts<'a>(constraints: impl IntoIterator<Item = &'a Constraint>) -> usize {
    fn count(expression: &SExpr) -> usize {
        let arguments = logical_arguments(expression, "and");
        arguments.map_or(1, |arguments| arguments.iter().map(count).sum())
    }
    let constraints = constraints.into_iter();
    constraints
        .map(|constraint| match constraint {
            Constraint::And(parts, _) => count_conjuncts(parts),
            Constraint::Predicate(expression, _) => count(expression),
            _ => 1,
        })
        .sum()
}

/// A construct that CLIPS rejects unless every function it calls is declared.
pub(crate) enum CallingConstruct {
    Callable(CallableDefinition),
    Rule(Box<RuleConstruct>),
}

impl CallingConstruct {
    pub(crate) fn source(&self) -> Source<'_> {
        match self {
            Self::Callable(callable) => Source::Callable(callable),
            Self::Rule(rule) => Source::Rule(rule),
        }
    }
}

pub(crate) enum CallableDefinition {
    Function(Box<FunctionConstruct>),
    Method(Box<MethodConstruct>),
}

impl CallableDefinition {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Function(function) => &function.name,
            Self::Method(method) => &method.name,
        }
    }
}

/// What [`Engine::withdraw_callable`] needs to undo a declaration.
pub(crate) enum DeclaredCallable {
    Function {
        replaced: Option<Arc<CallableEntry<UserFunction>>>,
    },
    Generic {
        created: bool,
    },
}

/// State shared by the forms of one [`Engine::load_str`] call.
pub(crate) struct SourceLoad<'a> {
    source: &'a str,
    pub(crate) expansion_budget: crate::source_limits::LoadBudget,
    pub(crate) forward: ForwardReferences<'a>,
    result: LoadResult,
    pub(crate) errors: Vec<LoadError>,
}

/// The keyword of a supported construct form, such as `defrule`.
fn construct_keyword(form: &SExpr) -> Option<&str> {
    let keyword = form.as_list()?.first()?.as_symbol()?;
    matches!(
        keyword,
        "defrule"
            | "deftemplate"
            | "deffacts"
            | "deffunction"
            | "defglobal"
            | "defmodule"
            | "defgeneric"
            | "defmethod"
    )
    .then_some(keyword)
}

/// The expressions of a default that the engine evaluates.
fn default_expressions(slot: &SlotDefinition) -> &[ActionExpr] {
    match &slot.default {
        Some(DefaultValue::Expressions(default) | DefaultValue::Dynamic(default)) => default,
        _ => &[],
    }
}

/// A deffunction form's name and parameters, if both are valid. The body is
/// left out and may be malformed.
pub(crate) fn deffunction_header(form: &SExpr) -> Option<FunctionConstruct> {
    let items = form.as_list()?;
    if items.first()?.as_symbol()? != "deffunction" {
        return None;
    }
    let parameters = items.iter().position(|item| item.as_list().is_some())?;
    let header = SExpr::List(items[..=parameters].to_vec(), form.span());
    match interpret_constructs(&[header], &InterpreterConfig::default())
        .constructs
        .pop()?
    {
        Construct::Function(mut function) => {
            function.name = Engine::construct_local_name(&function.name);
            Some(function)
        }
        _ => None,
    }
}

/// The parts of a structured form. Conditions, bounds, selectors and query
/// predicates are operands, not actions of its body.
pub(crate) fn operands_and_body(expression: &ActionExpr) -> (Vec<&ActionExpr>, Vec<&ActionExpr>) {
    let mut operands: Vec<&ActionExpr> = Vec::new();
    let mut body = Vec::new();
    match expression {
        ActionExpr::If {
            condition,
            then_actions,
            else_actions,
            ..
        } => {
            operands.push(condition);
            body.extend(then_actions.iter().chain(else_actions));
        }
        ActionExpr::While {
            condition,
            body: actions,
            ..
        } => {
            operands.push(condition);
            body.extend(actions);
        }
        ActionExpr::LoopForCount {
            start,
            end,
            body: actions,
            ..
        } => {
            operands.extend([start.as_ref(), end.as_ref()]);
            body.extend(actions);
        }
        ActionExpr::Progn {
            list_expr,
            body: actions,
            ..
        } => {
            operands.push(list_expr);
            body.extend(actions);
        }
        ActionExpr::QueryAction {
            bindings,
            query,
            body: actions,
            ..
        } => {
            operands.extend(bindings.iter().flat_map(|binding| &binding.restrictions));
            operands.push(query);
            body.extend(actions);
        }
        ActionExpr::Switch {
            expr,
            cases,
            default,
            ..
        } => {
            operands.push(expr);
            for (selector, actions) in cases {
                operands.push(selector);
                body.extend(actions);
            }
            body.extend(default.iter().flatten());
        }
        ActionExpr::FunctionCall(..)
        | ActionExpr::Literal(..)
        | ActionExpr::Variable(..)
        | ActionExpr::GlobalVariable(..) => {}
    }
    (operands, body)
}

/// A method's parameter queries and its wildcard query, in source order.
pub(crate) fn method_queries(method: &MethodConstruct) -> impl Iterator<Item = &ActionExpr> {
    method
        .parameters
        .iter()
        .filter_map(|parameter| parameter.query.as_ref())
        .chain(method.wildcard_query.as_ref())
}

pub(crate) fn method_parameter_names(method: &MethodConstruct) -> HashSet<String> {
    method
        .parameters
        .iter()
        .map(|parameter| parameter.name.clone())
        .chain(method.wildcard_parameter.iter().cloned())
        .collect()
}

/// Variables of a rule that its patterns share while they are translated.
#[derive(Default)]
struct RuleVariables {
    /// Number of the next internal variable for an unnamed field.
    next_internal: usize,
    /// The address `?f` of the pattern `?f <- (item)` being translated. Only
    /// a later pattern can join on it.
    own_address: Option<ferric_rules_core::Symbol>,
    /// What the conditions before the current one bind for it, in this order.
    earlier: Vec<Symbol>,
    is_earlier: HashSet<Symbol>,
    /// Variables bound as `$?x`. Literal tests reject every multifield.
    multifields: HashSet<String>,
    /// What the evaluator decides at match time: test CEs and the constraints
    /// that no native test can replace.
    conditions: Vec<CompiledTestCondition>,
}

impl RuleVariables {
    /// Let the conditions after a pattern refer to what it binds.
    fn bind(&mut self, variable: Symbol) {
        if self.is_earlier.insert(variable) {
            self.earlier.push(variable);
        }
    }

    /// Leave a group of conditions, whose variables are not visible outside.
    fn truncate(&mut self, before: usize) {
        for variable in self.earlier.drain(before..) {
            self.is_earlier.remove(&variable);
        }
    }

    /// Add a match-time condition and return its index.
    fn add_condition(
        &mut self,
        expression: crate::evaluator::RuntimeExpr,
    ) -> Result<u32, LoadError> {
        let index = u32::try_from(self.conditions.len())
            .map_err(|_| LoadError::Compile("too many test CEs in one rule".to_string()))?;
        self.conditions
            .push(CompiledTestCondition::Expr(expression));
        Ok(index)
    }
}

/// What gives a pattern a test in its join.
#[derive(Clone, Copy, PartialEq)]
enum JoinTestSource {
    Constraint,
    /// A test CE after the pattern.
    TestCe,
}

/// An argument of a comparison that a native test can read.
enum ComparisonOperand {
    Literal(LiteralKind),
    /// A variable, or `(+ ?x offset)` when the offset is not 0.
    Variable {
        name: String,
        offset: i64,
    },
}

/// Errors that can occur during source loading.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("parse error: {0}")]
    Parse(ParseError),

    #[error("interpret error: {0}")]
    Interpret(InterpretError),

    #[error("unsupported top-level form: {name} at line {line}, column {column}")]
    UnsupportedForm {
        name: String,
        line: u32,
        column: u32,
    },

    #[error("invalid assert form: {0}")]
    InvalidAssert(String),

    #[error("invalid defrule form: {0}")]
    InvalidDefrule(String),

    #[error("compile error: {0}")]
    Compile(String),

    #[error("rule `{rule}` at line {line}, column {column}: {resource} requires at least {required}, exceeding the supported limit of {limit}")]
    ResourceLimit {
        rule: String,
        resource: &'static str,
        required: usize,
        limit: usize,
        line: u32,
        column: u32,
    },

    /// The rule has more partial matches with the present facts than
    /// [`EngineConfig::max_partial_matches`](crate::EngineConfig::max_partial_matches)
    /// allows. It is not defined, and the engine is in the state that
    /// [`EngineError::PartialMatchLimit`] describes.
    #[error("rule `{rule}` at line {line}, column {column} exceeds the limit of {limit} partial matches; reset or clear the engine to use it again")]
    PartialMatchLimit {
        rule: String,
        limit: usize,
        line: u32,
        column: u32,
    },

    /// Matching the rule with the present facts exceeded
    /// [`EngineConfig::max_split_attempts`](crate::EngineConfig::max_split_attempts),
    /// which counts the attempts of the whole load. The rule is not defined, and
    /// the engine is in the state that [`EngineError::SplitAttemptLimit`]
    /// describes.
    #[error("rule `{rule}` at line {line}, column {column} exceeds the limit of {limit} split attempts; reset or clear the engine to use it again")]
    SplitAttemptLimit {
        rule: String,
        limit: usize,
        line: u32,
        column: u32,
    },

    #[error("pattern validation failed: {}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
    Validation(Vec<ferric_rules_core::PatternValidationError>),

    #[error("engine error: {0}")]
    Engine(#[from] EngineError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Lead the errors of a load with the limit on matching that ended it: it stops
/// the engine, whatever else went wrong. A construct with an expression that ran
/// into the limit has only reported a failed expression.
fn put_match_limit_first(errors: &mut Vec<LoadError>, limit: EngineError) {
    let reported = errors.iter().position(|error| {
        matches!(
            error,
            LoadError::PartialMatchLimit { .. }
                | LoadError::SplitAttemptLimit { .. }
                | LoadError::Engine(
                    EngineError::PartialMatchLimit { .. } | EngineError::SplitAttemptLimit { .. }
                )
        )
    });
    let first = reported.map_or_else(|| limit.into(), |index| errors.remove(index));
    errors.insert(0, first);
}

/// A minimal rule definition stored at S-expression level.
///
/// Captures the raw S-expression structure without Stage 2 interpretation.
/// The loader itself compiles typed Stage 2 constructs; this type is retained
/// only as part of the public API.
#[derive(Clone, Debug)]
pub struct RuleDef {
    /// Rule name
    pub name: String,
    /// Raw LHS patterns (S-expressions before the `=>`)
    pub lhs: Vec<SExpr>,
    /// Raw RHS actions (S-expressions after the `=>`)
    pub rhs: Vec<SExpr>,
}

/// Result of loading source code.
#[derive(Debug, Default)]
pub struct LoadResult {
    /// Facts asserted during loading.
    pub asserted_facts: Vec<crate::FactHandle>,
    /// Rules registered during loading (typed constructs from Stage 2).
    pub rules: Vec<RuleConstruct>,
    /// Templates registered during loading.
    pub templates: Vec<TemplateConstruct>,
    /// Functions parsed during loading.
    pub functions: Vec<FunctionConstruct>,
    /// Globals parsed during loading.
    pub globals: Vec<GlobalConstruct>,
    /// Modules parsed during loading.
    pub modules: Vec<ModuleConstruct>,
    /// Generic function declarations parsed during loading.
    pub generics: Vec<GenericConstruct>,
    /// Method definitions parsed during loading.
    pub methods: Vec<MethodConstruct>,
    /// Warnings/diagnostics (non-fatal).
    pub warnings: Vec<String>,
}

impl Engine {
    /// Define a deffunction, defmethod or defrule in `module`. A rejected
    /// construct leaves the engine as it was.
    pub(crate) fn define_calling_construct(
        &mut self,
        construct: &CallingConstruct,
        module: crate::modules::ModuleId,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let callable = match construct {
            CallingConstruct::Callable(callable) => callable,
            CallingConstruct::Rule(rule) => {
                let current = self.module_registry.current_module();
                self.module_registry.set_current_module(module);
                let compiled =
                    self.compile_rule_construct(rule, load.source, &mut load.expansion_budget);
                self.module_registry.set_current_module(current);
                return compiled.map(|_| ());
            }
        };
        let declared = self.declare_callable(callable, module)?;
        let installed = self
            .validate_callable(callable, module)
            .and_then(|()| match callable {
                CallableDefinition::Function(_) => Ok(()),
                CallableDefinition::Method(method) => self.install_method(method, module),
            });
        if installed.is_err() {
            self.withdraw_callable(callable, module, declared);
        }
        installed
    }

    fn install_method(
        &mut self,
        method: &MethodConstruct,
        module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        let registered = Self::registered_method(method);
        let placement =
            self.generics
                .get(module, &method.name)
                .map_or(MethodPlacement::FIRST, |generic| {
                    self.with_query_names(module, |names| {
                        generic.placement(method.index, &registered, names)
                    })
                });
        Arc::make_mut(self.generics.generic_mut(module, &method.name))
            .place_method(placement, method.index, registered)
            .map(|_| ())
            .map_err(|error| Self::compile_error_at(&method.span, &error.to_string()))
    }

    fn registered_method(method: &MethodConstruct) -> RegisteredMethod {
        RegisteredMethod {
            index: method.index.unwrap_or_default(),
            parameters: method.parameters.iter().map(|p| p.name.clone()).collect(),
            type_restrictions: method
                .parameters
                .iter()
                .map(|p| p.type_restrictions.clone())
                .collect(),
            parameter_queries: method.parameters.iter().map(|p| p.query.clone()).collect(),
            wildcard_parameter: method.wildcard_parameter.clone(),
            wildcard_type_restrictions: method.wildcard_type_restrictions.clone(),
            wildcard_query: method.wildcard_query.clone(),
            body: method.body.clone(),
        }
    }

    /// The index of the method that defining `method` in `module` replaces.
    pub(crate) fn method_to_replace(
        &self,
        method: &MethodConstruct,
        module: crate::modules::ModuleId,
    ) -> Option<i32> {
        let generic = self.generics.get(module, &method.name)?;
        self.with_query_names(module, |names| {
            generic.method_to_replace(method.index, &Self::registered_method(method), names)
        })
    }

    /// Tell `compare` what the names in a method query of `module` stand for.
    fn with_query_names<T>(
        &self,
        module: crate::modules::ModuleId,
        compare: impl FnOnce(QueryNames<'_>) -> T,
    ) -> T {
        compare(QueryNames {
            same_callable: &|a, b| self.same_callable(module, a, b),
            is_template: &|name| self.resolve_template_id(name, module).is_ok(),
        })
    }

    /// Publish a deffunction, or the generic of a defmethod, so that its own
    /// body can call it.
    pub(crate) fn declare_callable(
        &mut self,
        callable: &CallableDefinition,
        module: crate::modules::ModuleId,
    ) -> Result<DeclaredCallable, LoadError> {
        self.check_callable_name(callable, module)?;
        match callable {
            CallableDefinition::Function(function) => {
                insert_module_entry(
                    &mut self.function_modules,
                    module,
                    function.name.clone(),
                    module,
                );
                let replaced = self.functions.register_entry(
                    module,
                    CallableEntry::new(UserFunction {
                        name: function.name.clone(),
                        parameters: function.parameters.clone(),
                        wildcard_parameter: function.wildcard_parameter.clone(),
                        body: function.body.clone(),
                    }),
                );
                Ok(DeclaredCallable::Function { replaced })
            }
            CallableDefinition::Method(method) => {
                let created = !self.generics.contains(module, &method.name);
                if created {
                    self.register_generic(module, &method.name);
                }
                Ok(DeclaredCallable::Generic { created })
            }
        }
    }

    /// Refuse a name that conflicts with an import or export, or with a callable
    /// of the other kind. The name can have become a conflict while the construct
    /// waited for a function that it calls.
    pub(crate) fn check_callable_name(
        &self,
        callable: &CallableDefinition,
        module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        let (construct, owner, other, exists, span) = match callable {
            CallableDefinition::Function(function) => (
                "deffunction",
                "deffunction",
                "defgeneric",
                self.generics.contains(module, &function.name),
                &function.span,
            ),
            CallableDefinition::Method(method) => (
                "defmethod",
                "defgeneric",
                "deffunction",
                self.functions.contains(module, &method.name),
                &method.span,
            ),
        };
        self.check_definition(owner, module, callable.name(), span)?;
        if exists {
            return Err(Self::construct_conflict_error(
                construct,
                other,
                callable.name(),
                span,
            ));
        }
        Ok(())
    }

    /// Undo [`Self::declare_callable`].
    pub(crate) fn withdraw_callable(
        &mut self,
        callable: &CallableDefinition,
        module: crate::modules::ModuleId,
        declared: DeclaredCallable,
    ) {
        match declared {
            DeclaredCallable::Function {
                replaced: Some(previous),
            } => {
                self.functions.register_entry(module, previous);
            }
            DeclaredCallable::Function { replaced: None } => {
                self.remove_function(module, callable.name());
            }
            DeclaredCallable::Generic { created: true } => {
                remove_module_entry(&mut self.generics.generics, module, callable.name());
                remove_module_entry(&mut self.generic_modules, module, callable.name());
            }
            DeclaredCallable::Generic { created: false } => {}
        }
    }

    fn register_generic(&mut self, module: crate::modules::ModuleId, name: &str) {
        insert_module_entry(&mut self.generic_modules, module, name, module);
        self.generics.register_generic(module, name);
    }

    /// Check a declared callable's body and method queries against the
    /// callables visible from its module.
    pub(crate) fn validate_callable(
        &self,
        callable: &CallableDefinition,
        module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        match callable {
            CallableDefinition::Function(function) => {
                self.validate_callable_body(&function.body, module, "deffunction", &function.name)
            }
            CallableDefinition::Method(method) => self.validate_method_body(method, module),
        }
    }

    fn validate_method_body(
        &self,
        method: &MethodConstruct,
        module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        self.validate_callable_body(&method.body, module, "defmethod", &method.name)?;
        let parameters = method_parameter_names(method);
        self.validate_method_queries(&parameters, method_queries(method), module, &method.name)
    }

    pub(crate) fn validate_method_queries<'a>(
        &self,
        parameters: &HashSet<String>,
        queries: impl IntoIterator<Item = &'a ActionExpr>,
        module: crate::modules::ModuleId,
        name: &str,
    ) -> Result<(), LoadError> {
        let context = format!("defmethod `{name}`");
        let mut readable = parameters.clone();
        readable.insert(crate::functions::CURRENT_ARGUMENT.to_owned());
        for query in queries {
            crate::evaluator::validate_action_depth(query)
                .map_err(|error| LoadError::Compile(error.to_string()))?;
            crate::callable_validation::validate_breaks_with_templates(
                std::slice::from_ref(query),
                &|name| self.resolve_template_id(name, module).is_ok(),
            )
            .map_err(|(span, message)| Self::compile_error_at(&span, &message))?;
            crate::callable_validation::validate_iterator_binds_with_templates(
                std::slice::from_ref(query),
                &|name| self.resolve_template_id(name, module).is_ok(),
            )
            .map_err(|(span, message)| Self::compile_error_at(&span, &message))?;
            let mut pending = vec![query];
            while let Some(expression) = pending.pop() {
                if let ActionExpr::FunctionCall(call) = expression {
                    if call.name == "bind"
                        && matches!(call.args.first(), Some(ActionExpr::Variable(..)))
                    {
                        return Err(Self::compile_error_at(
                            &call.span,
                            "[GENRCPSR12] Binds are not allowed in query expressions.",
                        ));
                    }
                    // A query runs outside the method body, so CLIPS rejects
                    // `return` anywhere in it.
                    if call.name == "return" {
                        return Err(Self::compile_error_at(
                            &call.span,
                            "[PRCDRPSR2] The return function is not valid in this context.",
                        ));
                    }
                }
                if let ActionExpr::FunctionCall(call) = expression {
                    pending.extend(crate::effects::evaluated_arguments(self, module, call));
                } else {
                    expression.push_children(&mut pending);
                }
            }
            crate::variable_validation::check_closed_expression(self, module, query, &readable)
                .map_err(|undefined| undefined.into_error(&format!("method of `{name}`")))?;
            self.validate_expression_query_declarations(query, module, Some(name))?;
            self.validate_action_expr_as_expression(query, module, &context, &HashSet::new())?;
        }
        Ok(())
    }

    fn validate_callable_body(
        &self,
        body: &[ActionExpr],
        module: crate::modules::ModuleId,
        construct: &str,
        name: &str,
    ) -> Result<(), LoadError> {
        let context = format!("{construct} `{name}`");
        crate::callable_validation::validate_breaks_with_templates(body, &|name| {
            self.resolve_template_id(name, module).is_ok()
        })
        .map_err(|(span, message)| Self::compile_error_at(&span, &message))?;
        for expression in body {
            self.validate_action_expr_as_action(expression, module, &context, &HashSet::new())?;
            self.validate_expression_query_declarations(expression, module, Some(name))?;
        }
        Ok(())
    }

    /// Load CLIPS source code from a string.
    ///
    /// Parses the source, then processes its top-level forms in order. Each
    /// takes effect before the next one is read:
    /// - `(assert ...)` — assert facts into working memory
    /// - `(defrule ...)` — register rule definitions
    /// - `(deffacts ...)` — register named seed facts, asserted only by `reset`
    /// - Other forms produce `UnsupportedForm` errors
    ///
    /// The source may be the content of a file: a byte order mark at its start is
    /// skipped, and the locations in errors count from the text after it.
    ///
    /// # Errors
    ///
    /// Returns a vector of errors if:
    /// - Parse errors occur
    /// - Top-level forms are invalid or unsupported
    /// - Engine operations fail (e.g., encoding errors)
    ///
    /// A form that exceeds the limit on partial matches ends the load. The first
    /// error is then [`LoadError::PartialMatchLimit`] for a rule that has too many
    /// of them, or [`EngineError::PartialMatchLimit`] in [`LoadError::Engine`],
    /// even if the load collected other errors before. Such a rule is not
    /// defined, and neither is one that it replaces. The same holds for the
    /// limit on split attempts and the errors named `SplitAttemptLimit`; the
    /// attempts of all forms count together.
    ///
    /// # Examples
    ///
    /// ```
    /// use ferric_rules_runtime::{Engine, EngineConfig};
    ///
    /// let mut engine = Engine::new(EngineConfig::utf8());
    /// let result = engine.load_str("(assert (person John 30))").unwrap();
    /// assert_eq!(result.asserted_facts.len(), 1);
    /// ```
    pub fn load_str(&mut self, source: &str) -> Result<LoadResult, Vec<LoadError>> {
        let source = source
            .strip_prefix(crate::source_limits::BYTE_ORDER_MARK)
            .unwrap_or(source);
        self.load_str_at(source, 1, 1)
    }

    /// Like [`Self::load_str`], for an excerpt that begins at `line`/`column`
    /// of a larger source; diagnostics report locations in that source.
    ///
    /// Any `u32` start is accepted: a line or column of 0 is treated as 1,
    /// and one that would pass `u32::MAX` stays at `u32::MAX` instead of
    /// overflowing.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::load_str`].
    pub fn load_str_at(
        &mut self,
        source: &str,
        line: u32,
        column: u32,
    ) -> Result<LoadResult, Vec<LoadError>> {
        ferric_span!(info_span, "engine_load_str", len = source.len());
        crate::source_limits::check_source_size(source.len()).map_err(|e| vec![e])?;
        self.check_match_limits()
            .map_err(|error| vec![error.into()])?;
        // `load` and `build` belong to the operation that evaluates them.
        if !self.config.action_loop_budget_is_active() {
            self.begin_operation();
        }

        // Parse the source into S-expressions (Stage 1)
        let parse_result = {
            ferric_span!(debug_span, "load_parse");
            parse_sexprs_at(source, FileId(0), line, column)
        };
        ferric_event!(
            debug,
            top_level_forms = parse_result.exprs.len(),
            parse_error_count = parse_result.errors.len(),
            "load_parse_complete"
        );
        self.queue_integer_range_notices(parse_result.integer_overflows.len());
        self.flush_expression_output();

        // Convert parse errors to LoadError
        if !parse_result.errors.is_empty() {
            let errors = parse_result
                .errors
                .into_iter()
                .map(crate::source_limits::source_error)
                .collect();
            ferric_event!(warn, "engine_load_str_failed_parse");
            return Err(errors);
        }

        let forms = parse_result.exprs;
        let mut load = SourceLoad {
            source,
            expansion_budget: crate::source_limits::LoadBudget::default(),
            forward: ForwardReferences::new(&forms),
            result: LoadResult::default(),
            errors: Vec::new(),
        };

        // Explicit initial-fact patterns use a protected built-in fact, which
        // precedes every fact this source asserts. Empty/negative prefixes use
        // the independent RETE root token.
        if forms.iter().any(|form| construct_keyword(form).is_some()) {
            if let Err(error) = self.ensure_initial_fact() {
                load.errors.push(error.into());
            }
        }

        // As in CLIPS, each form takes effect before the next one is read, and
        // a rejected form does not stop the ones after it.
        for (position, form) in forms.iter().enumerate() {
            // The engine takes no more forms once it cannot match them.
            if self.check_match_limits().is_err() {
                break;
            }
            load.forward.start_form(position);
            // A condition that cannot be evaluated for the facts of one form
            // stops neither the later forms nor the actions that load them.
            let halted = std::mem::take(&mut self.halted_by_condition);
            let failed_target = std::mem::take(&mut self.failed_target);
            self.with_retired_facts(|engine| engine.load_form(form, &mut load));
            self.halted_by_condition = halted;
            self.failed_target = failed_target;
        }

        self.host.prune(&self.fact_base);
        let SourceLoad {
            result, mut errors, ..
        } = load;
        if let Err(limit) = self.check_match_limits() {
            put_match_limit_first(&mut errors, limit);
        }
        if errors.is_empty() {
            ferric_event!(
                info,
                asserted_facts = result.asserted_facts.len(),
                rules = result.rules.len(),
                templates = result.templates.len(),
                functions = result.functions.len(),
                globals = result.globals.len(),
                modules = result.modules.len(),
                generics = result.generics.len(),
                methods = result.methods.len(),
                warning_count = result.warnings.len(),
                "engine_load_str_complete"
            );
            Ok(result)
        } else {
            ferric_event!(warn, error_count = errors.len(), "engine_load_str_failed");
            Err(errors)
        }
    }

    /// Load one top-level form, collecting its errors.
    fn load_form(&mut self, form: &SExpr, load: &mut SourceLoad<'_>) {
        let Some(items) = form.as_list() else {
            load.result.warnings.push(format!(
                "skipping non-list top-level form at line {}",
                form.span().start.line
            ));
            return;
        };
        if construct_keyword(form).is_some() {
            // Expressions evaluated while a construct is being defined cannot
            // `build` another one; those of a top-level assertion can.
            self.source_load_depth += 1;
            let named = self
                .select_construct_module(items)
                .and_then(|()| self.check_construct_name(items));
            if let Err(error) = named {
                load.errors.push(error);
            } else if let Some(reason) = self.active_definition_error(items) {
                load.errors.push(LoadError::Compile(reason));
            } else {
                let module = self.module_registry.current_module();
                self.redefine_function(form, module, load);
                if let Err(error) = self.load_construct(form, load) {
                    load.errors.push(error);
                    if let Some(function) = deffunction_header(form) {
                        self.drop_previous_function(module, &function);
                    }
                }
            }
            self.resume_deferred(form, load);
            self.source_load_depth -= 1;
        } else if items.first().and_then(SExpr::as_symbol) == Some("assert") {
            let asserted = self.noting_builds(load, |engine, load| {
                engine.load_assertion(form, &items[1..], &mut load.result)
            });
            load.errors.extend(asserted.err());
        } else {
            // Unknown top-level form
            let (name, span) = items.first().map_or(("<empty-list>", form.span()), |head| {
                (head.as_symbol().unwrap_or("<non-symbol>"), head.span())
            });
            load.errors.push(LoadError::UnsupportedForm {
                name: name.to_string(),
                line: span.start.line,
                column: span.start.column,
            });
        }
    }

    /// Read a construct's name as CLIPS does, before the rest of the form. A
    /// `MODULE::` qualifier, or the module a defglobal names, makes that module
    /// current, and it stays current whether or not the construct is accepted.
    fn select_construct_module(&mut self, form: &[SExpr]) -> Result<(), LoadError> {
        let [keyword, name, ..] = form else {
            return Ok(());
        };
        // Stage 2 reports a missing name.
        let (Some(keyword), Some(raw)) = (keyword.as_symbol(), name.as_symbol()) else {
            return Ok(());
        };
        let syntax_error = |subject: &str| {
            Self::compile_error_at(
                &name.span(),
                &format!("[PRNTUTIL2] Syntax Error: Check appropriate syntax for {subject}."),
            )
        };
        let (module, local) = match (keyword, raw.split_once("::")) {
            ("defglobal", None) => (raw, None),
            (_, None) => return Ok(()),
            ("defglobal", Some(_)) => return Err(syntax_error("defglobal")),
            ("defmodule", Some(_)) => return Err(syntax_error("module specifier")),
            (_, Some(("", _))) => return Err(syntax_error("construct name")),
            (_, Some((module, local))) => (module, Some(local)),
        };
        let module = self.module_registry.get_by_name(module).ok_or_else(|| {
            Self::compile_error_at(
                &name.span(),
                &format!("[PRNTUTIL1] Unable to find defmodule {module}."),
            )
        })?;
        self.module_registry.set_current_module(module);
        if local.is_some_and(|local| local.is_empty() || local.contains("::")) {
            return Err(syntax_error("construct name"));
        }
        Ok(())
    }

    /// Why CLIPS refuses to replace the construct that `form` defines in the
    /// current module: it is executing, and this source is loaded by it.
    fn active_definition_error(&self, form: &[SExpr]) -> Option<String> {
        if self.active_rules.is_empty() && self.active_callables.is_empty() {
            return None;
        }
        let [keyword, name, ..] = form else {
            return None;
        };
        let keyword = keyword.as_symbol()?;
        let name = Self::construct_local_name(name.as_symbol()?);
        let module = self.module_registry.current_module();
        let active_callable = || {
            self.active_callables
                .iter()
                .any(|(owner, callable)| *owner == module && callable.name() == name)
        };
        let reason = match keyword {
            "defrule"
                if self.active_rules.iter().any(|(owner, info)| {
                    *owner == module && Self::construct_local_name(&info.name) == name
                }) =>
            {
                format!("[CSTRCPSR4] Cannot redefine defrule {name} while it is in use.")
            }
            "deffunction" if active_callable() => {
                format!("[DFNXPSR4] Deffunction {name} may not be redefined while it is executing.")
            }
            "defgeneric" | "defmethod" if active_callable() => format!(
                "[GENRCFUN1] Defgeneric {name} cannot be modified while one of its methods is executing."
            ),
            _ => return None,
        };
        Some(reason)
    }

    /// The notice CLIPS prints for a [`LoadError::Compile`] that is worded as
    /// there, without the location that Ferric adds: the name is that of a
    /// construct that cannot be replaced now, or conflicts with an import or export.
    pub(crate) fn definition_notice(reason: &str) -> Option<&str> {
        let in_use = ["defrule", "deffacts", "defmodule"]
            .iter()
            .any(|construct| {
                reason.starts_with(&format!("[CSTRCPSR4] Cannot redefine {construct} "))
            });
        let refused = ["[CSTRCPSR3] ", "[DFFNXPSR5] ", "[GENRCPSR4] "]
            .iter()
            .chain(&["[DFNXPSR4] ", "[GENRCFUN1] "])
            .any(|code| reason.starts_with(code));
        if !in_use && !refused {
            return None;
        }
        // Names hold no spaces, so the first match is the location.
        Some(reason.split(" at line ").next().unwrap_or(reason))
    }

    /// Drop the definition that a deffunction whose body was rejected would
    /// have replaced.
    ///
    /// CLIPS replaces a deffunction as soon as it has read the new name and
    /// parameters. A body it then rejects takes the previous definition with
    /// it: an empty function with the new parameters remains if anything calls
    /// it, and otherwise nothing. Other constructs keep their previous
    /// definition, which for a defmethod is what CLIPS does.
    pub(crate) fn drop_previous_function(
        &mut self,
        module: crate::modules::ModuleId,
        rejected: &FunctionConstruct,
    ) {
        if !self.functions.contains(module, &rejected.name) {
            return;
        }
        if self.function_is_referenced(module, &rejected.name) {
            self.functions.register(
                module,
                UserFunction {
                    name: rejected.name.clone(),
                    parameters: rejected.parameters.clone(),
                    wildcard_parameter: rejected.wildcard_parameter.clone(),
                    body: Vec::new(),
                },
            );
        } else {
            self.remove_function(module, &rejected.name);
        }
    }

    fn remove_function(&mut self, module: crate::modules::ModuleId, name: &str) {
        remove_module_entry(&mut self.functions.functions, module, name);
        remove_module_entry(&mut self.function_modules, module, name);
    }

    fn load_assertion(
        &mut self,
        form: &SExpr,
        facts: &[SExpr],
        result: &mut LoadResult,
    ) -> Result<(), LoadError> {
        if facts.is_empty() {
            return Err(LoadError::InvalidAssert(
                "assert requires at least one fact".to_owned(),
            ));
        }
        let module = self.module_registry.current_module();
        let prepare = |engine: &mut Self| {
            facts
                .iter()
                .map(|fact| engine.prepare_assertion(fact))
                .collect::<Result<Vec<_>, _>>()
        };
        // Like CLIPS, every fact is parsed before any is evaluated, so a static
        // error in a later fact asserts nothing.
        let prepared = match self.interpret_expression(form, module) {
            Ok(command) => self.reading(Source::Command(&command), module, prepare),
            Err(error) => {
                self.declare_rejected_expression(form, &error, module, true);
                prepare(self)
            }
        }?;
        self.assert_prepared(&prepared, module, result)
    }

    /// Interpret one construct form (Stage 2) and define it.
    fn load_construct(&mut self, form: &SExpr, load: &mut SourceLoad<'_>) -> Result<(), LoadError> {
        let interpreted = {
            ferric_span!(debug_span, "load_interpret");
            let module = self.module_registry.current_module();
            interpret_constructs_with(
                std::slice::from_ref(form),
                &InterpreterConfig::default(),
                &|name| self.resolve_template_id(name, module).is_ok(),
            )
        };
        if let Some(error) = interpreted.errors.into_iter().next() {
            self.load_part(form, &error, load)?;
            return Err(LoadError::Interpret(error));
        }
        for construct in interpreted.constructs {
            match construct {
                Construct::Rule(rule) => self.load_rule(rule, load)?,
                Construct::Template(template) => self.load_template(template, load)?,
                Construct::Facts(facts) => {
                    if let Some(error) = self.rejected_ordered_field(form, &facts) {
                        self.load_part(form, &error, load)?;
                        return Err(LoadError::Interpret(error));
                    }
                    self.load_deffacts(&facts)?;
                }
                Construct::Function(function) => self.load_function(function, load)?,
                Construct::Global(global) => {
                    self.process_global_construct(&global)?;
                    load.result.globals.push(global);
                }
                Construct::Module(module) => {
                    self.define_module(&module, &load.forward)?;
                    load.result.modules.push(module);
                }
                Construct::Generic(generic) => self.load_generic(generic, load)?,
                Construct::Method(method) => self.load_method(method, load)?,
            }
        }
        Ok(())
    }

    /// The error in a field of an ordered fact that the parser took for a slot. The
    /// name of a slot can be that of a special form, whose rules a slot need not
    /// follow.
    fn rejected_ordered_field(
        &self,
        form: &SExpr,
        facts: &FactsConstruct,
    ) -> Option<InterpretError> {
        let module = self.module_registry.current_module();
        let is_template = |name: &str| self.resolve_template_id(name, module).is_ok();
        let taken_for_slot = facts.facts.iter().any(|fact| match fact {
            FactBody::Template(fact) => {
                let mut fields = fact.slot_values.iter();
                fields.any(|field| field.ordered_expression.is_none())
                    && !is_template(&fact.template)
            }
            FactBody::Ordered(_) => false,
        });
        if !taken_for_slot {
            return None;
        }
        let facts = form.as_list()?.iter().filter_map(SExpr::as_list);
        facts
            .filter(|fact| {
                let name = fact.first().and_then(SExpr::as_symbol);
                name.is_some_and(|name| !is_template(name))
            })
            .flat_map(|fact| &fact[1..])
            .filter(|field| field.as_list().is_some())
            .find_map(|field| self.interpret_expression(field, module).err())
    }

    /// Take in the part of a construct that comes before `error`, which the parser
    /// reports for it. As in CLIPS, the relations in it are declared, its globals
    /// are defined, and its salience and static defaults are evaluated. An error
    /// there is the first.
    fn load_part(
        &mut self,
        form: &SExpr,
        error: &InterpretError,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let module = self.module_registry.current_module();
        let part = interpret_construct_before(form, error, &|name| {
            self.resolve_template_id(name, module).is_ok()
        });
        let Some((construct, end)) = part else {
            return Ok(());
        };
        let is_cut_off = |expression: &ActionExpr| {
            crate::fact_initializer::expression_span(expression)
                .end
                .offset
                > end
        };
        match construct {
            Construct::Rule(mut rule) => match &rule.salience_expression {
                Some(salience) if is_cut_off(salience) => {
                    let salience = std::slice::from_ref(salience);
                    self.declare_part(Source::Expressions(salience), module, end);
                }
                _ => {
                    self.evaluate_rule_salience(&mut rule, module)?;
                    let module = self.module_registry.current_module();
                    self.declare_part(Source::Rule(&rule), module, end);
                }
            },
            Construct::Facts(facts) => {
                self.declare_part(Source::Facts(&facts.facts), module, end);
            }
            Construct::Function(mut function) => {
                function.name = Self::construct_local_name(&function.name);
                crate::callable_names::validate_deffunction_name(&function.name, &function.span)?;
                let function = CallableDefinition::Function(Box::new(function));
                self.declare_part(Source::Callable(&function), module, end);
            }
            Construct::Method(mut method) => {
                method.name = Self::construct_local_name(&method.name);
                let head = Self::validate_method_head(&method);
                let method = CallableDefinition::Method(Box::new(method));
                self.declare_part(Source::Callable(&method), module, end);
                head?;
            }
            Construct::Global(mut global) => {
                let read = global
                    .globals
                    .partition_point(|global| !is_cut_off(&global.value));
                let cut_off = global.globals.split_off(read);
                self.process_global_construct(&global)?;
                if let [global] = &cut_off[..] {
                    let value = std::slice::from_ref(&global.value);
                    let module = self.module_registry.current_module();
                    self.declare_part(Source::Expressions(value), module, end);
                }
            }
            Construct::Template(mut template) => {
                // CLIPS compares the attributes of a slot at its end, but evaluates a
                // static default at the end of the attribute. One that has not been
                // read to its end is a dynamic default here.
                let read = template
                    .slots
                    .partition_point(|slot| slot.span.end.offset <= end);
                let cut_off = template.slots.split_off(read);
                let (registered, existing) = self.prepare_template(&template, &mut load.result)?;
                if let [slot] = &cut_off[..] {
                    Self::check_new_slot(&registered, slot)?;
                    let default = default_expressions(slot);
                    if default.iter().any(is_cut_off) {
                        self.declare_part(Source::Expressions(default), module, end);
                    } else if !default.is_empty() {
                        self.template_slot_default(
                            slot,
                            &RuntimeSlotConstraints::default(),
                            module,
                            existing,
                            &mut load.result,
                        )?;
                    }
                }
            }
            Construct::Module(_) | Construct::Generic(_) => {}
        }
        Ok(())
    }

    /// Define a module and make it current. A rejected definition changes
    /// neither the module it names nor the current one.
    fn define_module(
        &mut self,
        module: &ModuleConstruct,
        forward: &ForwardReferences<'_>,
    ) -> Result<(), LoadError> {
        if !self.module_registry.can_define(&module.name) {
            return Err(Self::compile_error_at(
                &module.span,
                &format!(
                    "[CSTRCPSR4] Cannot redefine defmodule {} while it is in use.",
                    module.name
                ),
            ));
        }
        self.check_imports(module, forward)?;
        let id = self.module_registry.register(
            &module.name,
            module.exports.clone(),
            module.imports.clone(),
        );
        self.module_registry.set_current_module(id);
        Ok(())
    }

    fn load_rule(
        &mut self,
        mut rule: RuleConstruct,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let module = self.module_registry.current_module();
        self.evaluate_rule_salience(&mut rule, module)?;
        // As in CLIPS, the rule belongs to the module that its salience leaves current.
        let module = self.module_registry.current_module();
        let declared = self.template_declarations.len();
        self.reading(Source::Rule(&rule), module, |engine| {
            for action in &rule.actions {
                engine.check_facts_of_action(&action.call, module)?;
            }
            // Query restrictions must exist where the rule is written;
            // later declarations must not make an invalid query loadable.
            for action in &rule.actions {
                for expr in crate::effects::evaluated_arguments(engine, module, &action.call) {
                    engine.validate_expression_query_declarations(expr, module, None)?;
                }
            }
            for action in &rule.actions {
                let expressions = crate::effects::evaluated_arguments(engine, module, &action.call);
                engine.validate_global_references(expressions.clone(), module, true)?;
                Self::validate_fact_mutation(&action.call, false)?;
                engine.validate_fact_mutations(expressions, module, false)?;
            }
            Ok(())
        })?;
        load.result.rules.push(rule.clone());
        crate::variable_validation::resolve_slot_references(&mut rule.actions);
        let rule = CallingConstruct::Rule(Box::new(rule));
        self.define_or_defer(rule, module, declared, load)
    }

    fn load_template(
        &mut self,
        template: TemplateConstruct,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        self.register_template(&template, &mut load.result)?;
        load.result.templates.push(template);
        Ok(())
    }

    fn load_deffacts(&mut self, facts: &FactsConstruct) -> Result<(), LoadError> {
        // Loading only registers the definition; reset asserts its facts.
        self.process_deffacts_construct(facts)
    }

    fn load_function(
        &mut self,
        mut function: FunctionConstruct,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let module = self.module_registry.current_module();
        let name = Self::construct_local_name(&function.name);
        crate::callable_names::validate_deffunction_name(&name, &function.span)?;
        let written = function.clone();
        function.name = name;
        let callable = CallableDefinition::Function(Box::new(function));
        let declared = self.template_declarations.len();
        self.reading(Source::Callable(&callable), module, |engine| {
            engine.prepare_callable_expressions(
                &written.body.iter().collect::<Vec<_>>(),
                &written.span,
                module,
            )?;
            engine.validate_callable_locals(
                &format!("deffunction `{}`", written.name),
                &written.body,
                written.parameters.iter().chain(&written.wildcard_parameter),
                module,
            )
        })?;
        load.result.functions.push(written);
        let callable = CallingConstruct::Callable(callable);
        self.define_or_defer(callable, module, declared, load)
    }

    fn load_generic(
        &mut self,
        generic: GenericConstruct,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let module = self.module_registry.current_module();
        let name = Self::construct_local_name(&generic.name);
        crate::callable_names::validate_defgeneric_name(&name, &generic.span)?;
        if self.functions.contains(module, &name) {
            return Err(Self::construct_conflict_error(
                "defgeneric",
                "deffunction",
                &name,
                &generic.span,
            ));
        }
        // Declaring a generic again keeps its methods.
        self.register_generic(module, &name);
        load.result.generics.push(generic);
        Ok(())
    }

    /// Check the name of a method, without a module, and the classes that restrict
    /// its parameters.
    fn validate_method_head(method: &MethodConstruct) -> Result<(), LoadError> {
        crate::callable_names::validate_defmethod_name(&method.name, &method.span)?;
        let restrictions = method
            .parameters
            .iter()
            .map(|parameter| (&parameter.type_restrictions, &parameter.span))
            .chain([(&method.wildcard_type_restrictions, &method.span)]);
        for (classes, span) in restrictions {
            crate::evaluator::validate_restriction_classes(classes)
                .map_err(|message| Self::compile_error_at(span, &message))?;
        }
        Ok(())
    }

    fn load_method(
        &mut self,
        mut method: MethodConstruct,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let module = self.module_registry.current_module();
        let written = method.clone();
        method.name = Self::construct_local_name(&method.name);
        let head = Self::validate_method_head(&method);
        let callable = CallableDefinition::Method(Box::new(method));
        if let Err(error) = head {
            // The queries before a class that CLIPS refuses have been read.
            self.declare_part(Source::Callable(&callable), module, usize::MAX);
            return Err(error);
        }
        let declared = self.template_declarations.len();
        self.reading(Source::Callable(&callable), module, |engine| {
            let expressions: Vec<_> = method_queries(&written).chain(&written.body).collect();
            engine.prepare_callable_expressions(&expressions, &written.span, module)?;
            engine.validate_callable_locals(
                &format!("method of `{}`", written.name),
                &written.body,
                written
                    .parameters
                    .iter()
                    .map(|parameter| &parameter.name)
                    .chain(&written.wildcard_parameter),
                module,
            )
        })?;
        load.result.methods.push(written);
        let callable = CallingConstruct::Callable(callable);
        self.define_or_defer(callable, module, declared, load)
    }

    /// Check what in a callable's body and queries does not depend on other
    /// callables.
    fn prepare_callable_expressions(
        &self,
        expressions: &[&ActionExpr],
        span: &Span,
        module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        for expression in expressions {
            crate::evaluator::validate_action_depth(expression)
                .map_err(|error| Self::compile_error_at(span, &error.to_string()))?;
        }
        for expression in expressions {
            self.check_asserted_facts(expression, module)?;
        }
        for expression in expressions {
            self.validate_expression_query_structure(expression, module)?;
        }
        self.validate_fact_mutations(expressions.to_vec(), module, false)?;
        self.validate_global_references(expressions.to_vec(), module, true)
    }

    /// CLIPS rejects a construct that names a defglobal its module cannot see.
    /// Only fact fields and dynamic defaults may read one before it is defined.
    pub(crate) fn validate_global_references(
        &self,
        expressions: Vec<&ActionExpr>,
        module: crate::modules::ModuleId,
        reads: bool,
    ) -> Result<(), LoadError> {
        match self.undefined_global(expressions, module, reads) {
            None => Ok(()),
            Some((name, span)) => Err(Self::compile_error_at(
                &span,
                &format!(
                    "[GLOBLPSR1] Global variable ?*{name}* was referenced, but is not defined."
                ),
            )),
        }
    }

    /// Check a callable body's uses of its parameters and local variables.
    fn validate_callable_locals<'a>(
        &self,
        construct: &str,
        body: &[ActionExpr],
        parameters: impl Iterator<Item = &'a String>,
        module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        crate::variable_validation::check_body(
            self,
            module,
            body.iter(),
            &parameters.cloned().collect(),
            CheckedReads::All,
        )
        .map_err(|undefined| undefined.into_error(construct))?;
        crate::callable_validation::validate_iterator_binds_with_templates(body, &|name| {
            self.resolve_template_id(name, module).is_ok()
        })
        .map_err(|(span, message)| Self::compile_error_at(&span, &message))
    }

    /// Load CLIPS source code from a file.
    ///
    /// Reads at most the supported source limit plus one byte, then delegates
    /// to `load_str`. Oversized files are rejected before full allocation.
    ///
    /// # Errors
    ///
    /// Returns errors if:
    /// - File cannot be read
    /// - Source parsing or processing fails
    pub fn load_file(&mut self, path: &Path) -> Result<LoadResult, Vec<LoadError>> {
        ferric_span!(info_span, "engine_load_file", path = %path.display());
        let source = crate::source_limits::read_source_file(path).map_err(|e| vec![e])?;
        self.load_str_at(&source, 1, 1)
    }

    /// Prepare all seed facts before replacing the named definition. Loading
    /// changes metadata only; reset is the sole consumer of these seed facts.
    fn process_deffacts_construct(&mut self, definition: &FactsConstruct) -> Result<(), LoadError> {
        let name = parse_qualified_name(&definition.name).map_err(LoadError::Compile)?;
        let module = self.module_registry.current_module();
        let name = name.local_name().to_string();
        if module == self.module_registry.main_module_id() && name == "initial-fact" {
            return Err(LoadError::Compile(
                "the built-in initial-fact definition is protected".to_string(),
            ));
        }
        // CLIPS keeps every deffacts as it is until the running reset has ended.
        if self.reset_in_progress
            && self
                .registered_deffacts
                .iter()
                .any(|entry| entry.module == module && entry.name == name)
        {
            return Err(LoadError::Compile(format!(
                "[CSTRCPSR4] Cannot redefine deffacts {name} while it is in use."
            )));
        }
        let checkpoint = self.symbol_table.checkpoint();
        let facts = match self.reading(Source::Facts(&definition.facts), module, |engine| {
            definition
                .facts
                .iter()
                .map(|body| engine.prepare_fact_body(body, false))
                .collect::<Result<Vec<_>, _>>()
        }) {
            Ok(facts) => facts,
            Err(error) => {
                self.symbol_table.restore(checkpoint);
                return Err(error);
            }
        };
        if facts
            .iter()
            .any(|fact| self.fact_inserts_address(fact, module))
        {
            self.symbol_table.restore(checkpoint);
            return Err(Self::compile_error_at(
                &definition.span,
                "[PRNTUTIL6] Local variables can not be accessed by a deffacts construct: a slot that a fact omits defaults to a fact address",
            ));
        }
        self.registered_deffacts
            .retain(|entry| entry.module != module || entry.name != name);
        self.registered_deffacts
            .push(crate::engine::RegisteredDeffacts {
                module,
                name,
                facts: Arc::new(facts),
            });
        Ok(())
    }

    /// Queue the notice that the CLIPS scanner writes for an integer outside
    /// the signed 64-bit range, once for each of `count` source integers.
    pub(crate) fn queue_integer_range_notices(&mut self, count: usize) {
        if count > 0 {
            let notice = ScanNotice::IntegerRange;
            self.globals
                .push_printout_event(notice.router().to_owned(), notice.text().repeat(count));
        }
    }

    /// Reuse source fact validation without publishing a temporary definition.
    pub(crate) fn load_facts_str(&mut self, contents: &str) -> Result<usize, LoadError> {
        crate::source_limits::check_source_size(contents.len())?;
        let parsed = parse_sexprs(contents, FileId(0));
        // Like an oversized file, one with too many tokens loads no facts.
        if let Some(error) = parsed
            .errors
            .iter()
            .find(|error| error.kind == ParseErrorKind::TokenLimitExceeded)
        {
            return Err(crate::source_limits::source_error(error.clone()));
        }
        // CLIPS writes its notices as it reads each fact, before asserting it,
        // and reads nothing after the token or fact that ends the file.
        let mut unread = parsed.integer_overflows.as_slice();
        let mut read = |engine: &mut Self, fact: Option<&SExpr>, end: usize| {
            if !unread.first().is_some_and(|span| span.start.offset < end) {
                return;
            }
            let end = fact
                .and_then(|fact| engine.rejected_fact_end(fact))
                .unwrap_or(end);
            let count = unread.partition_point(|span| span.start.offset < end);
            unread = &unread[count..];
            engine.queue_integer_range_notices(count);
        };
        let mut first_error = parsed
            .errors
            .into_iter()
            .min_by_key(|error| error.span.start.offset);
        // A lexical error discards every expression, so recover the complete
        // facts before the first error from the source that precedes it. Of its
        // own errors, a stray `)` ends the file first; the others (an unclosed
        // fact cut short) only bound the prefix. Without any, no fact is open
        // at the lexical error.
        let mut between_facts = false;
        let (expressions, cutoff) = match &mut first_error {
            None => (parsed.exprs, usize::MAX),
            Some(first) if !parsed.exprs.is_empty() => (parsed.exprs, first.span.start.offset),
            Some(first) => {
                let offset = first.span.start.offset;
                let prefix = parse_sexprs(contents.get(..offset).unwrap_or(""), FileId(0));
                let earlier = prefix
                    .errors
                    .into_iter()
                    .min_by_key(|error| error.span.start.offset);
                between_facts = earlier.is_none()
                    && matches!(
                        first.kind,
                        ParseErrorKind::UnexpectedCharacter | ParseErrorKind::UnterminatedString
                    );
                let cutoff = earlier
                    .as_ref()
                    .map_or(offset, |error| error.span.start.offset);
                if let Some(stray) =
                    earlier.filter(|error| error.kind == ParseErrorKind::UnexpectedCloseParen)
                {
                    *first = stray;
                }
                (prefix.exprs, cutoff)
            }
        };
        let mut count = 0;
        let mut cut_short = None;
        for expression in expressions {
            if expression.span().end.offset > cutoff {
                cut_short = Some(expression);
                break;
            }
            read(self, Some(&expression), expression.span().end.offset);
            // As in CLIPS, the first token that does not open a fact ends the
            // file quietly: earlier facts stay and everything after it,
            // including a later syntax error, is ignored.
            if expression.as_list().is_none() {
                return Ok(count);
            }
            if !self.load_fact(expression)? {
                return Ok(count);
            }
            count += 1;
        }
        match first_error {
            // So does a token with a lexical error that does not open a fact.
            Some(error) if between_facts => {
                read(self, None, error.span.start.offset);
                if error.kind == ParseErrorKind::UnterminatedString {
                    let notice = ScanNotice::UnterminatedString;
                    self.globals
                        .push_printout_event(notice.router().to_owned(), notice.text().to_owned());
                }
                Ok(count)
            }
            // A stray closing parenthesis is another token that ends the file.
            Some(error) if error.kind != ParseErrorKind::UnexpectedCloseParen => {
                // CLIPS reads the fact that has the error up to there, or to
                // the end of the file when it is never closed.
                let end = if error.kind == ParseErrorKind::UnclosedParen {
                    usize::MAX
                } else {
                    error.span.start.offset
                };
                read(self, cut_short.as_ref(), end);
                Err(LoadError::Parse(error))
            }
            _ => Ok(count),
        }
    }

    /// Assert one fact of a fact file. Returns false for a fact that CLIPS takes
    /// for the end of the file: a static default inserts a fact address.
    fn load_fact(&mut self, fact: SExpr) -> Result<bool, LoadError> {
        let span = fact.span();
        // Interpret each complete fact independently, keeping its original
        // locations and retaining prior assertions if a later form fails.
        let wrapper = SExpr::List(
            vec![
                SExpr::Atom(Atom::Symbol("deffacts".to_owned()), span),
                SExpr::Atom(Atom::Symbol("__loaded_facts__".to_owned()), span),
                fact,
            ],
            span,
        );
        let interpreted = interpret_constructs(&[wrapper], &InterpreterConfig::default());
        if let Some(error) = interpreted.errors.into_iter().next() {
            return Err(LoadError::Interpret(error));
        }
        for construct in interpreted.constructs {
            let Construct::Facts(definition) = construct else {
                continue;
            };
            for body in definition.facts {
                let prepared = self.prepare_fact_body(&body, true)?;
                let module = self.module_registry.current_module();
                if self.fact_inserts_address(&prepared, module) {
                    return Ok(false);
                }
                self.with_active_fact(prepared.identity(), |engine| {
                    let module = engine.module_registry.current_module();
                    let fact = engine
                        .evaluate_prepared_fact(&prepared, module)
                        .map_err(LoadError::Compile)?;
                    engine.assert_fact_internal(fact).map_err(LoadError::from)
                })?;
            }
        }
        Ok(true)
    }

    pub(crate) fn template_ref_parts(raw: &str) -> (Option<&str>, &str) {
        // Each assertion asks this. Most names have no colon, which a byte scan
        // finds without setting up a substring search.
        if !raw.contains(':') {
            return (None, raw);
        }
        match raw.split_once("::") {
            Some((module, name))
                if !module.is_empty() && !name.is_empty() && !name.contains("::") =>
            {
                (Some(module), name)
            }
            // Keep the parser's malformed-name fallback used by ordered probes.
            _ => (None, raw),
        }
    }

    fn construct_local_name(raw: &str) -> String {
        Self::template_ref_parts(raw).1.to_owned()
    }

    #[cfg(any(feature = "serde", debug_assertions, test))]
    pub(crate) fn build_template_local_index(
        definitions: &slotmap::SlotMap<ferric_rules_core::TemplateId, Arc<RegisteredTemplate>>,
    ) -> TemplateLocalIndex {
        let mut index = TemplateLocalIndex::default();
        for (id, definition) in definitions {
            index
                .entry(Self::template_ref_parts(&definition.name).1.into())
                .or_default()
                .push(id);
        }
        index
    }

    /// Interpret an expression that is written in `module`.
    pub(crate) fn interpret_expression(
        &self,
        expression: &SExpr,
        module: crate::modules::ModuleId,
    ) -> Result<ActionExpr, InterpretError> {
        ferric_rules_parser::interpret_action_expr_with(expression, &|name| {
            self.resolve_template_id(name, module).is_ok()
        })
    }

    pub(crate) fn template_resolver(&self) -> TemplateResolver<'_> {
        TemplateResolver {
            template_local_ids: &self.template_local_ids,
            template_modules: &self.template_modules,
            module_registry: &self.module_registry,
            declaration_owners: &self.template_declaration_owners,
        }
    }

    pub(crate) fn resolve_template_reference(
        &self,
        raw_name: &str,
        current_module: crate::modules::ModuleId,
    ) -> Result<ferric_rules_core::TemplateId, String> {
        self.template_resolver()
            .resolve_reference(raw_name, current_module)
    }

    /// Resolve without allocating diagnostics that ordered-relation probes discard.
    /// Only name candidates are indexed; visibility is always checked live.
    pub(crate) fn resolve_template_id(
        &self,
        raw_name: &str,
        current_module: crate::modules::ModuleId,
    ) -> Result<ferric_rules_core::TemplateId, TemplateLookupError> {
        self.template_resolver()
            .resolve_id(raw_name, current_module)
    }

    fn ordered_template_conflict(template: &TemplateConstruct) -> LoadError {
        Self::compile_error_at(&template.span, &format!(
            "cannot define template `{}` while its ordered relation is in use by facts or constructs", template.name
        ))
    }

    pub(crate) fn template_defined_in(
        &self,
        module: crate::modules::ModuleId,
        local_name: &str,
    ) -> Option<ferric_rules_core::TemplateId> {
        let candidates = self.template_local_ids.get(local_name)?;
        candidates
            .iter()
            .copied()
            .find(|id| self.template_modules.get(*id) == Some(&module))
    }

    fn template_in_use_error(template: &TemplateConstruct) -> LoadError {
        Self::compile_error_at(&template.span, &format!(
            "[CSTRCPSR4] cannot redefine template `{}` while it is in use by facts or constructs", template.name
        ))
    }

    /// Prepare defaults without installing a partially valid template.
    ///
    /// `redefining` is the definition this construct replaces. CLIPS removes
    /// it before parsing the new body, so it rejects a slot-syntax assertion
    /// or a fact query of it. Ferric rejects any reference to it, including an
    /// ordered-form `(assert (item))` for which CLIPS instead creates a second,
    /// implied template (a Ferric-only rejection). The check runs before this
    /// slot's default is evaluated, leaving the previous definition installed
    /// and redefinable.
    fn template_slot_default(
        &mut self,
        slot: &SlotDefinition,
        constraints: &RuntimeSlotConstraints,
        module: crate::modules::ModuleId,
        redefining: Option<ferric_rules_core::TemplateId>,
        result: &mut LoadResult,
    ) -> Result<(Value, Option<crate::templates::DynamicSlotDefault>), LoadError> {
        let reject_self_reference = |engine: &Self, compiled: &[crate::evaluator::RuntimeExpr]| {
            if redefining
                .is_some_and(|id| engine.runtime_expressions_use_template(compiled, module, id))
            {
                return Err(Self::compile_error_at(
                    &slot.span,
                    &format!(
                        "default for slot `{}` refers to its own template while that template is being redefined",
                        slot.name
                    ),
                ));
            }
            Ok(())
        };
        // CLIPS counts the values once it has read them all, and evaluates them after.
        // Of a call it knows the declared result.
        let check_count = |expressions: &[ActionExpr]| {
            let one = matches!(expressions, [value] if supplied_fields(value) != SuppliedFields::Multifield);
            if one || slot.slot_type == ferric_rules_parser::SlotType::Multi {
                return Ok(());
            }
            Err(Self::compile_error_at(
                &slot.span,
                &format!(
                    "[DEFAULT1] The default value for the single field slot `{}` must be a single field value",
                    slot.name
                ),
            ))
        };
        let value = match &slot.default {
            Some(DefaultValue::None) => Value::Void,
            Some(DefaultValue::Value(literal)) => self
                .literal_to_value(&literal.value, literal.span.start.line, result)
                .ok_or_else(|| Self::compile_error_at(&literal.span, "invalid template default"))?,
            Some(DefaultValue::Values(literals)) => {
                let values = literals
                    .iter()
                    .map(|literal| {
                        self.literal_to_value(&literal.value, literal.span.start.line, result)
                            .ok_or_else(|| {
                                Self::compile_error_at(&literal.span, "invalid template default")
                            })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Value::Multifield(Box::new(values.into_iter().collect()))
            }
            Some(DefaultValue::Expressions(expressions)) => {
                let compiled = self.prepare_default_expressions(expressions, module)?;
                reject_self_reference(self, &compiled)?;
                check_count(expressions)?;
                self.evaluate_static_default(slot.slot_type, &slot.name, &compiled, module)
                    .map_err(|error| Self::compile_error_at(&slot.span, &error))?
            }
            Some(DefaultValue::Dynamic(expressions)) => {
                let compiled = self.prepare_default_expressions(expressions, module)?;
                reject_self_reference(self, &compiled)?;
                check_count(expressions)?;
                return Ok((
                    Value::Void,
                    Some(crate::templates::DynamicSlotDefault {
                        module,
                        expressions: compiled,
                    }),
                ));
            }
            None | Some(DefaultValue::Derive) => crate::slot_constraints::derive_default(
                slot.slot_type,
                slot.allowed_types.as_deref(),
                constraints,
                &mut self.symbol_table,
                self.config.string_encoding,
            )
            .map_err(|error| Self::compile_error_at(&slot.span, &error))?,
        };
        let value = match (slot.slot_type, value) {
            (ferric_rules_parser::SlotType::Multi, Value::Void) => Value::Void,
            (ferric_rules_parser::SlotType::Multi, value @ Value::Multifield(_)) => value,
            (ferric_rules_parser::SlotType::Multi, value) => {
                Value::Multifield(Box::new(std::iter::once(value).collect()))
            }
            (_, value) => value,
        };
        Ok((value, None))
    }

    fn check_new_slot(
        template: &RegisteredTemplate,
        slot: &SlotDefinition,
    ) -> Result<(), LoadError> {
        if template.slot_index(&slot.name).is_none() {
            return Ok(());
        }
        Err(Self::compile_error_at(
            &slot.span,
            &format!(
                "[PRNTUTIL5] The slot {} has already been parsed.",
                slot.name
            ),
        ))
    }

    /// Check a template and prepare its slots without installing it. Its static
    /// defaults are evaluated on the way. Also return the unused definition of
    /// that name, which it can replace.
    fn prepare_template(
        &mut self,
        template: &TemplateConstruct,
        result: &mut LoadResult,
    ) -> Result<(RegisteredTemplate, Option<ferric_rules_core::TemplateId>), LoadError> {
        let owning_module = self.module_registry.current_module();
        let local_name = Self::construct_local_name(&template.name);
        let existing = self.template_defined_in(owning_module, &local_name);
        // What the name can mean in the module as long as it has no such deftemplate.
        let relation = OwnedRelation {
            name: &local_name,
            owner: owning_module,
        };
        if existing.is_some_and(|id| self.template_is_in_use(id)) {
            return Err(Self::template_in_use_error(template));
        }
        if existing.is_none() && self.template_ids.contains_key(template.name.as_str()) {
            return Err(Self::compile_error_at(
                &template.span,
                &format!(
                    "template spelling `{}` already belongs to another module; use a module-qualified declaration such as `MODULE::{}` for a distinct template",
                    template.name, local_name
                ),
            ));
        }
        if existing.is_none() && self.relation_is_in_use(relation) {
            return Err(Self::ordered_template_conflict(template));
        }
        let slot_count = template.slots.len();
        let slot_index = HashMap::with_capacity_and_hasher(slot_count, rustc_hash::FxBuildHasher);
        let mut registered = RegisteredTemplate {
            name: template.name.clone(),
            slot_names: Vec::with_capacity(slot_count),
            slot_types: Vec::with_capacity(slot_count),
            allowed_types: Vec::with_capacity(slot_count),
            slot_index,
            defaults: Vec::with_capacity(slot_count),
            constraints: Vec::with_capacity(slot_count),
            dynamic_defaults: Vec::with_capacity(slot_count),
        };
        for (index, slot) in template.slots.iter().enumerate() {
            Self::check_new_slot(&registered, slot)?;
            let constraints = crate::slot_constraints::compile_constraints(
                &slot.constraints,
                &mut self.symbol_table,
                self.config.string_encoding,
            )
            .map_err(|error| Self::compile_error_at(&slot.span, &error))?;
            constraints
                .validate_metadata(
                    slot.allowed_types.as_deref(),
                    slot.slot_type,
                    &self.symbol_table,
                )
                .map_err(|error| Self::compile_error_at(&slot.span, &error))?;
            let (value, dynamic) =
                self.template_slot_default(slot, &constraints, owning_module, existing, result)?;
            // An ordered-form assertion of a new template's own name would
            // stop working once the template is installed. CLIPS 6.30 instead
            // creates a second, implied template, which Ferric does not model.
            if existing.is_none()
                && dynamic
                    .as_ref()
                    .is_some_and(|default| self.dynamic_default_uses_relation(default, relation))
            {
                return Err(Self::compile_error_at(
                    &slot.span,
                    &format!(
                        "default for slot `{}` uses its own template `{}` as an ordered relation",
                        slot.name, template.name
                    ),
                ));
            }
            registered.slot_names.push(slot.name.clone());
            registered.slot_index.insert(slot.name.clone(), index);
            registered.slot_types.push(slot.slot_type);
            registered.allowed_types.push(slot.allowed_types.clone());
            registered.defaults.push(value);
            registered.dynamic_defaults.push(dynamic);
            registered.constraints.push(constraints);

            // A failing slot stops definition-time evaluation immediately;
            // later defaults must not produce effects after that error.
            if let Some(ferric_rules_parser::DefaultValue::Dynamic(expressions)) = &slot.default {
                registered
                    .validate_supplied_slot(index, expressions, &self.symbol_table)
                    .map_err(|error| Self::compile_error_at(&slot.span, &error))?;
            } else if !matches!(registered.defaults[index], Value::Void) {
                registered
                    .validate_slot(index, &registered.defaults[index])
                    .map_err(|message| Self::compile_error_at(&slot.span, &message))?;
            }
        }
        // Definition-time expressions may assert facts. Recheck consumers after
        // evaluating defaults so an effect cannot invalidate a live fact layout.
        if existing.is_some_and(|id| self.template_is_in_use(id)) {
            return Err(Self::template_in_use_error(template));
        }
        if existing.is_none() && self.relation_is_in_use(relation) {
            return Err(Self::ordered_template_conflict(template));
        }
        Ok((registered, existing))
    }

    /// Install a validated new template or replace an unused definition in place.
    fn register_template(
        &mut self,
        template: &TemplateConstruct,
        result: &mut LoadResult,
    ) -> Result<(), LoadError> {
        let owning_module = self.module_registry.current_module();
        let local_name = Self::construct_local_name(&template.name);
        let (mut registered, existing) = self.prepare_template(template, result)?;
        let template_id = if let Some(id) = existing {
            // The old ID and public spelling remain stable. No fact or compiled
            // construct can observe the new slot layout, and repeated unused
            // definitions do not leave orphaned registry entries behind.
            registered.name.clone_from(&self.template_defs[id].name);
            self.template_defs[id] = Arc::new(registered);
            id
        } else {
            let id = self.template_defs.insert(Arc::new(registered));
            self.template_ids
                .insert(template.name.clone().into_boxed_str(), id);
            self.template_local_ids
                .entry(local_name.into_boxed_str())
                .or_default()
                .push(id);
            id
        };
        self.template_modules.insert(template_id, owning_module);
        self.declare_explicit_template(&template.name, owning_module);

        Ok(())
    }

    /// Resolve salience at its source declaration, before later constructs exist.
    fn evaluate_rule_salience(
        &mut self,
        rule: &mut RuleConstruct,
        module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        let Some(expression) = rule.salience_expression.as_ref() else {
            return Ok(());
        };
        let source = Source::Expressions(std::slice::from_ref(expression));
        let runtime = self.reading(source, module, |engine| {
            engine.prepare_salience_expression(expression, module)
        })?;
        let bindings = ferric_rules_core::binding::BindingSet::new();
        let var_map = ferric_rules_core::binding::VarMap::new();
        let mut locals = crate::evaluator::CallableLocals::default();
        // A `build` at depth continues its caller's evaluation budget.
        let (call_depth, expression_depth) = self.eval_depth_floor;
        let value = {
            let mut context = crate::evaluator::EvalContext {
                engine: self,
                current_module: module,
                global_module: Some(module),
                bindings: &bindings,
                var_map: &var_map,
                callable_locals: Some(&mut locals),
                call_depth,
                expression_depth,
                method_chain: None,
                compact_fact_bindings: None,
                allow_engine_effects: true,
            };
            crate::evaluator::eval(&mut context, &runtime)
        };
        for (channel, text) in self.globals.take_printout_events() {
            self.router.write(&channel, &text);
        }
        let value = value.map_err(|error| {
            Self::compile_error_at(
                &rule.span,
                &format!("rule `{}` salience: {error}", rule.name),
            )
        })?;
        let Value::Integer(value) = value else {
            return Err(Self::compile_error_at(
                &rule.span,
                "[PRNTUTIL10] Salience must evaluate to an integer.",
            ));
        };
        if !(-10_000..=10_000).contains(&value) {
            return Err(Self::compile_error_at(
                &rule.span,
                "[PRNTUTIL9] Salience must be in the range -10000 to 10000.",
            ));
        }
        rule.salience = i32::try_from(value).expect("salience range fits i32");
        Ok(())
    }

    /// Define each global of a construct once its initializer succeeds.
    ///
    /// As in CLIPS, an initializer is read in the module that is current then
    /// and its global belongs to the one that is current afterwards, where it
    /// replaces the value and initializer of an existing global. A failure
    /// leaves the globals before it defined.
    fn process_global_construct(&mut self, global: &GlobalConstruct) -> Result<(), LoadError> {
        let mut locals = crate::evaluator::CallableLocals::default();
        for def in &global.globals {
            let initializer_module = self.module_registry.current_module();
            self.check_definition("defglobal", initializer_module, &def.name, &def.span)?;
            // Declare query targets one initializer at a time, as CLIPS
            // parses each definition just before installing it: a bad
            // target in a later initializer must not discard earlier globals.
            let context = format!("defglobal `{}`", def.name);
            let initializer =
                self.prepare_root_expression(&def.value, initializer_module, &context, false)?;
            let value = self
                .evaluate_global_initializer(&initializer, initializer_module, &mut locals)
                .map_err(|error| {
                    LoadError::Compile(format!("global `{}` init: {error}", def.name))
                })?;

            let module = self.module_registry.current_module();
            let definition = crate::engine::RegisteredGlobal {
                module,
                name: def.name.clone(),
                initializer_module,
                initializer: Arc::new(initializer),
            };
            if self.globals.contains(module, &def.name) {
                let existing = self
                    .registered_globals
                    .iter_mut()
                    .find(|existing| existing.module == module && existing.name == def.name);
                if let Some(existing) = existing {
                    *existing = definition;
                }
            } else {
                insert_module_entry(&mut self.global_modules, module, def.name.clone(), module);
                self.registered_globals.push(definition);
            }
            self.globals.set(module, &def.name, value);
        }
        Ok(())
    }

    /// Convert a `LiteralKind` to an engine Value.
    fn literal_to_value(
        &mut self,
        literal: &LiteralKind,
        line: u32,
        result: &mut LoadResult,
    ) -> Option<Value> {
        match literal {
            LiteralKind::Integer(n) => Some(Value::Integer(*n)),
            LiteralKind::Float(f) => Some(Value::Float(*f)),
            LiteralKind::String(s) => self.warned_string_value(s, line, result),
            LiteralKind::Symbol(s) => self.warned_symbol_value(s, line, result),
            LiteralKind::InstanceName(s) => self.warned_instance_name_value(s, line, result),
        }
    }

    /// Evaluate the facts of an `(assert ...)` form. Evaluation errors stop the
    /// command and keep the facts already asserted.
    fn assert_prepared(
        &mut self,
        prepared: &[crate::fact_initializer::PreparedFact],
        module: crate::modules::ModuleId,
        result: &mut LoadResult,
    ) -> Result<(), LoadError> {
        // Like CLIPS's parsed command, the whole assertion keeps every fact's
        // template or relation, and whatever its fields name, in use until
        // the last fact is published: a `build` in an earlier fact cannot
        // redefine a later one (CSTRCPSR4).
        let identities: Vec<_> = prepared
            .iter()
            .map(crate::fact_initializer::PreparedFact::identity)
            .collect();
        let expressions: Vec<_> = prepared
            .iter()
            .flat_map(crate::fact_initializer::PreparedFact::expressions)
            .cloned()
            .map(std::sync::Arc::new)
            .collect();
        self.with_active_expressions(module, expressions, |engine| {
            engine.with_active_facts(identities, |engine| {
                let mut locals = crate::evaluator::CallableLocals::default();
                for fact in prepared {
                    // Each fact is evaluated completely before it is published.
                    let fact = engine
                        .evaluate_prepared_fact_with_locals(fact, module, &mut locals)
                        .map_err(LoadError::InvalidAssert)?;
                    let fact_id = engine.assert_fact_internal(fact)?.fact_id();
                    result.asserted_facts.push(engine.host.export(fact_id));
                    // CLIPS reads several facts as one `assert` each.
                    if engine.halted_by_condition {
                        break;
                    }
                }
                Ok(())
            })
        })
    }

    fn warned_string_value(
        &self,
        value: &str,
        line: u32,
        result: &mut LoadResult,
    ) -> Option<Value> {
        match FerricString::new(value, self.config.string_encoding) {
            Ok(fs) => Some(Value::String(fs)),
            Err(error) => {
                Self::warn_with_detail(result, line, "string encoding error", &error);
                None
            }
        }
    }

    fn warned_symbol_value(
        &mut self,
        symbol: &str,
        line: u32,
        result: &mut LoadResult,
    ) -> Option<Value> {
        match self
            .symbol_table
            .intern_symbol(symbol, self.config.string_encoding)
        {
            Ok(sym) => Some(Value::Symbol(sym)),
            Err(error) => {
                Self::warn_with_detail(result, line, "symbol encoding error", &error);
                None
            }
        }
    }

    fn warned_instance_name_value(
        &mut self,
        name: &str,
        line: u32,
        result: &mut LoadResult,
    ) -> Option<Value> {
        match self.warned_symbol_value(name, line, result)? {
            Value::Symbol(symbol) => Some(Value::InstanceName(InstanceName::from_symbol(symbol))),
            _ => None,
        }
    }

    // -----------------------------------------------------------------------
    // Rule compilation pipeline
    // -----------------------------------------------------------------------

    /// Compile a `RuleConstruct` into the engine's rete network.
    fn compile_rule_construct(
        &mut self,
        rule: &RuleConstruct,
        source: &str,
        expansion_budget: &mut crate::source_limits::LoadBudget,
    ) -> Result<CompileResult, LoadError> {
        self.check_match_limits()?;
        Self::reject_logical_conditions(&rule.patterns)?;
        crate::source_limits::check_expansion(rule, expansion_budget)?;
        // Validate patterns first (max nesting depth: 4 to support deeply nested NCCs)
        let validation_errors = validate_rule_patterns(&rule.patterns, 4);
        if !validation_errors.is_empty() {
            return Err(LoadError::Validation(validation_errors));
        }
        let module = self.module_registry.current_module();
        crate::pattern_checks::validate_patterns(self, module, rule)?;
        crate::variable_validation::validate_conditions(self, module, rule)?;

        // Pre-process: distribute or CEs inside NCC/exists contexts.
        // This transforms patterns like (not (and A (or B C))) into
        // (and (not (and A B)) (not (and A C))) which can then be flattened.
        let rule = Self::normalize_nested_or_ces(rule);
        crate::source_limits::check_expansion(&rule, expansion_budget)?;

        // Expand (or ...) CEs via rule duplication: a rule with (or P1 P2) becomes
        // N internal rules, each with one branch substituted. Multiple or CEs produce
        // the Cartesian product.
        let expanded_rules = Self::expand_or_patterns(&rule);
        if expanded_rules.is_empty() {
            return Err(LoadError::Compile("empty or-expansion".to_string()));
        }
        for variant in &expanded_rules {
            crate::pattern_checks::validate_constraints(self, module, variant)?;
        }

        // Translation interns symbols, so include that table in the detached
        // planning transaction. No compiler, Rete, rule ID, or metadata state is
        // touched until every expansion is ready to install.
        let symbol_table_checkpoint = self.symbol_table.checkpoint();
        let mut prepared_rules = Vec::with_capacity(expanded_rules.len());
        for variant in &expanded_rules {
            match self.prepare_single_rule(variant, source) {
                Ok(prepared) => prepared_rules.push(prepared),
                Err(error) => {
                    self.symbol_table.restore(symbol_table_checkpoint);
                    return Err(error);
                }
            }
        }

        let maximum_new_nodes = prepared_rules
            .iter()
            .map(|prepared| prepared.plan.maximum_new_beta_nodes())
            .sum();
        if let Err(error) = self.rete.beta.ensure_node_capacity(maximum_new_nodes) {
            self.symbol_table.restore(symbol_table_checkpoint);
            return Err(LoadError::Compile(error.to_string()));
        }

        // Rule identity is its owning module plus local name. Retire all
        // internal disjunction variants only after the replacement is fully
        // prepared, leaving failed reloads and unrelated shared matches intact.
        let local_name = parse_qualified_name(&rule.name)
            .map_err(|error| LoadError::Compile(error.clone()))?
            .local_name()
            .to_string();
        let module = self.module_registry.current_module();
        let replaced = self.rule_variants(module, &local_name).to_vec();
        self.remove_compiled_rules(&replaced);

        // Only a limit on matching can stop the installation now.
        // Return the last result because all expansions share source semantics.
        let mut variants = prepared_rules.into_iter();
        let first = variants
            .next()
            .expect("non-empty expansion must produce a prepared rule");
        // CLIPS matches all variants of a rule against the facts together.
        let (mut last_result, mut priming) = self.install_prepared_rule(first);
        let mut installed = vec![last_result.rule_id];
        for prepared in variants {
            let (result, next) = self.install_prepared_rule(prepared);
            installed.push(result.rule_id);
            last_result = result;
            priming.append(next);
        }
        self.drive().prime_rule(&priming);
        if let Err(exceeded) = self.check_match_limits() {
            self.remove_compiled_rules(&installed);
            let start = &rule.span.start;
            let (line, column) = (start.line, start.column);
            let rule = rule.name.clone();
            return Err(match exceeded {
                EngineError::PartialMatchLimit { limit } => LoadError::PartialMatchLimit {
                    rule,
                    limit,
                    line,
                    column,
                },
                EngineError::SplitAttemptLimit { limit } => LoadError::SplitAttemptLimit {
                    rule,
                    limit,
                    line,
                    column,
                },
                other => other.into(),
            });
        }
        self.rule_declarations.push((module, local_name));
        Ok(last_result)
    }

    /// Logical support cannot be approximated by an ordinary conjunction.
    /// Inspect the original tree before normalization can erase its wrapper.
    fn reject_logical_conditions(patterns: &[Pattern]) -> Result<(), LoadError> {
        let mut pending: Vec<_> = patterns.iter().collect();
        while let Some(pattern) = pending.pop() {
            match pattern {
                Pattern::Logical(_, span) => {
                    return Err(Self::unsupported_pattern(
                        "logical",
                        span,
                        "truth maintenance is not implemented; use ordinary stated facts with explicit retraction",
                    ));
                }
                Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => {
                    pending.push(inner);
                }
                Pattern::And(children, _)
                | Pattern::Or(children, _)
                | Pattern::Exists(children, _)
                | Pattern::Forall(children, _) => pending.extend(children),
                Pattern::Ordered(_) | Pattern::Template(_) | Pattern::Test(_, _) => {}
            }
        }
        Ok(())
    }

    pub(crate) fn validate_rule_action_callables(
        &self,
        rule: &RuleConstruct,
        current_module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        let is_template = |name: &str| self.resolve_template_id(name, current_module).is_ok();
        crate::callable_validation::validate_action_breaks_with_templates(
            &rule.actions,
            &is_template,
        )
        .and_then(|()| {
            crate::callable_validation::validate_action_iterator_binds_with_templates(
                &rule.actions,
                &is_template,
            )
        })
        .map_err(|(span, message)| Self::compile_error_at(&span, &message))?;
        let context = format!("rule `{}`", rule.name);
        self.validate_condition_calls(rule, current_module, &context)?;
        for action in &rule.actions {
            self.validate_rule_action_call(
                &action.call,
                current_module,
                &context,
                &HashSet::new(),
            )?;
        }
        Ok(())
    }

    fn validate_condition_calls(
        &self,
        rule: &RuleConstruct,
        module: crate::modules::ModuleId,
        context: &str,
    ) -> Result<(), LoadError> {
        for expression in crate::template_identity::rule_lhs_expressions(rule) {
            let expression = &self
                .interpret_expression(expression, module)
                .map_err(LoadError::Interpret)?;
            self.check_asserted_facts(expression, module)?;
            self.validate_sequence_expansion(expression, module, true, false)?;
            self.validate_expression_query_declarations(expression, module, None)?;
            self.validate_fact_mutations(vec![expression], module, false)?;
            self.validate_action_expr_as_expression(expression, module, context, &HashSet::new())?;
            self.validate_global_references(vec![expression], module, true)?;
            // CLIPS rejects a `break` outside every loop of the expression
            // (PRCDRPSR2), and a `bind` of a loop variable (PRCDRPSR1, MULTIFUN2).
            let body = std::slice::from_ref(expression);
            let is_template = |name: &str| self.resolve_template_id(name, module).is_ok();
            crate::callable_validation::validate_breaks_with_templates(body, &is_template)
                .and_then(|()| {
                    crate::callable_validation::validate_iterator_binds_with_templates(
                        body,
                        &is_template,
                    )
                })
                .map_err(|(span, message)| Self::compile_error_at(&span, &message))?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // Keeps action-specific argument roles in one dispatch.
    fn validate_rule_action_call(
        &self,
        call: &FunctionCall,
        current_module: crate::modules::ModuleId,
        context: &str,
        query_members: &HashSet<String>,
    ) -> Result<(), LoadError> {
        if call.name == "expand$" {
            return Err(Self::compile_error_at(
                &call.span,
                "[EXPRNPSR4] sequence expansion is not valid as a body action",
            ));
        }
        let expansion_allowed = Self::allows_sequence_arguments(&call.name);
        for argument in crate::effects::evaluated_arguments(self, current_module, call) {
            self.validate_sequence_expansion(
                argument,
                current_module,
                expansion_allowed,
                Self::is_rule_action_wrapper(&call.name),
            )?;
        }
        self.validate_builtin_call(call, current_module)?;
        Self::validate_query_member_rebinding(call, query_members)?;
        match call.name.as_str() {
            "refresh-agenda" => Err(Self::compile_error_at(
                &call.span,
                "refresh-agenda is unsupported: only definition-time salience is supported",
            )),
            // `(assert (relation ...))`: each argument list represents a fact pattern,
            // so the relation name is data, not a callable. For template facts,
            // slot names are also data and only slot values are expressions.
            "assert" => {
                self.validate_asserted_facts(call, current_module)?;
                for value in crate::effects::evaluated_arguments(self, current_module, call) {
                    self.validate_action_expr_as_expression(
                        value,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            // `(modify ?f (slot value) ...)` / `(duplicate ?f (slot value) ...)`:
            // slot names are data, but slot values are expressions.
            "modify" | "duplicate" => {
                if let Some(target) = call.args.first() {
                    self.validate_action_expr_as_expression(
                        target,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                for slot_override in call.args.iter().skip(1) {
                    if let ActionExpr::FunctionCall(slot_pair) = slot_override {
                        for value_expr in &slot_pair.args {
                            self.validate_action_expr_as_expression(
                                value_expr,
                                current_module,
                                context,
                                query_members,
                            )?;
                        }
                    } else {
                        self.validate_action_expr_as_expression(
                            slot_override,
                            current_module,
                            context,
                            query_members,
                        )?;
                    }
                }
                Ok(())
            }
            name if Self::is_rule_action_wrapper(name) => {
                for arg in &call.args {
                    self.validate_action_expr_as_action(
                        arg,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            name if Self::is_rule_action_builtin(name) => {
                for arg in &call.args {
                    self.validate_action_expr_as_expression(
                        arg,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            _ => {
                self.validate_called_function(call, current_module, context)?;
                for arg in &call.args {
                    self.validate_action_expr_as_expression(
                        arg,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
        }
    }

    /// Check every `modify` and `duplicate` in `expressions`.
    pub(crate) fn validate_fact_mutations(
        &self,
        mut expressions: Vec<&ActionExpr>,
        module: crate::modules::ModuleId,
        top_level: bool,
    ) -> Result<(), LoadError> {
        while let Some(expression) = expressions.pop() {
            if let ActionExpr::FunctionCall(call) = expression {
                Self::validate_fact_mutation(call, top_level)?;
                expressions.extend(crate::effects::evaluated_arguments(self, module, call));
            } else {
                expression.push_children(&mut expressions);
            }
        }
        Ok(())
    }

    /// Check what CLIPS requires of a `modify` or `duplicate` whatever its
    /// target turns out to be.
    fn validate_fact_mutation(call: &FunctionCall, top_level: bool) -> Result<(), LoadError> {
        if !matches!(call.name.as_str(), "modify" | "duplicate") {
            return Ok(());
        }
        Self::validate_mutation_target(call, top_level)?;
        Self::validate_mutation_slots(call)
    }

    /// Only a top-level command may name a fact by a literal index. Ferric also
    /// accepts a call as the target.
    pub(crate) fn validate_mutation_target(
        call: &FunctionCall,
        top_level: bool,
    ) -> Result<(), LoadError> {
        let name = &call.name;
        let reject = |detail: &str| Err(Self::compile_error_at(&call.span, detail));
        let valid_target = match call.args.first() {
            Some(ActionExpr::Literal(literal)) => {
                if matches!(literal.value, LiteralKind::Integer(_)) && !top_level {
                    return reject(&format!(
                        "[TMPLTFUN1] Fact-indexes can only be used by {name} as a top level command"
                    ));
                }
                matches!(literal.value, LiteralKind::Integer(_))
            }
            Some(ActionExpr::Variable(variable, _)) => !variable.starts_with("$?"),
            Some(target) => !crate::builtin_validation::is_expansion(target),
            None => false,
        };
        if !valid_target {
            return reject(&format!(
                "[ARGACCES5] Function {name} expected argument #1 to be of type fact-address or fact-index"
            ));
        }
        Ok(())
    }

    fn validate_mutation_slots(call: &FunctionCall) -> Result<(), LoadError> {
        let reject = |detail: &str| Err(Self::compile_error_at(&call.span, detail));
        let mut seen = HashSet::new();
        for slot in call.args.iter().skip(1) {
            let ActionExpr::FunctionCall(slot) = slot else {
                return reject(
                    "[PRNTUTIL2] Syntax Error: Check appropriate syntax for duplicate/modify function",
                );
            };
            if !seen.insert(&slot.name) {
                return reject(&format!(
                    "[PRNTUTIL5] The slot {} has already been parsed",
                    slot.name
                ));
            }
        }
        Ok(())
    }

    /// Check the template facts of an `assert` call. The values of their slots
    /// are not checked as expressions.
    fn validate_asserted_facts(
        &self,
        call: &FunctionCall,
        module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        for argument in &call.args {
            let ActionExpr::FunctionCall(fact) = argument else {
                continue;
            };
            let Ok(template) = self.resolve_template_id(&fact.name, module) else {
                continue;
            };
            let template = &self.template_defs[template];
            let slots = self.validate_asserted_slots(template, &fact.args, &fact.span)?;
            for (index, name) in template.slot_names.iter().enumerate() {
                if slots.iter().any(|(slot, _)| *slot == index) {
                    continue;
                }
                let reason = if template.requires_value(index) {
                    "requires a value because of its (default ?NONE) attribute"
                } else if template.defaults_to_expansion(index) {
                    "requires a value: its default is a sequence operator, which `assert` does not take ([EXPRNPSR4])"
                } else {
                    continue;
                };
                return Err(Self::compile_error_at(
                    &fact.span,
                    &format!(
                        "slot `{name}` in template `{}` {reason}",
                        template.local_name()
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Check the slots that an assertion or a deffacts supplies to a fact, as
    /// CLIPS does when it parses them: their names, and what is known of their
    /// values.
    pub(crate) fn validate_asserted_slots<'a>(
        &self,
        template: &RegisteredTemplate,
        slots: &'a [ActionExpr],
        span: &Span,
    ) -> Result<Vec<(usize, &'a FunctionCall)>, LoadError> {
        let slots = template
            .slot_overrides(slots)
            .map_err(|message| Self::compile_error_at(span, &message))?;
        for (index, slot) in &slots {
            template
                .validate_asserted_slot(*index, &slot.args, &self.symbol_table)
                .map_err(|message| Self::compile_error_at(&slot.span, &message))?;
        }
        Ok(slots)
    }

    /// [`Self::validate_asserted_slots`] for a `modify` or `duplicate` of a fact
    /// that a pattern of `template` matched.
    pub(crate) fn validate_replaced_slots(
        &self,
        template: &RegisteredTemplate,
        slots: &[ActionExpr],
        span: &Span,
    ) -> Result<(), LoadError> {
        let slots = template
            .slot_overrides(slots)
            .map_err(|message| Self::compile_error_at(span, &message))?;
        slots.into_iter().try_for_each(|(index, slot)| {
            template
                .validate_supplied_slot(index, &slot.args, &self.symbol_table)
                .map_err(|message| Self::compile_error_at(&slot.span, &message))
        })
    }

    #[allow(clippy::too_many_lines)] // Mirrors every structured expression and its query scope.
    pub(crate) fn validate_action_expr_as_expression(
        &self,
        expr: &ActionExpr,
        current_module: crate::modules::ModuleId,
        context: &str,
        query_members: &HashSet<String>,
    ) -> Result<(), LoadError> {
        match expr {
            ActionExpr::Literal(_)
            | ActionExpr::Variable(_, _)
            | ActionExpr::GlobalVariable(_, _) => Ok(()),
            ActionExpr::FunctionCall(call) => {
                if crate::effects::is_effect(&call.name) {
                    return self.validate_rule_action_call(
                        call,
                        current_module,
                        context,
                        query_members,
                    );
                }
                Self::validate_query_member_rebinding(call, query_members)?;
                self.validate_called_function(call, current_module, context)?;
                self.validate_builtin_call(call, current_module)?;
                for arg in &call.args {
                    self.validate_action_expr_as_expression(
                        arg,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::If {
                condition,
                then_actions,
                else_actions,
                ..
            } => {
                self.validate_action_expr_as_expression(
                    condition,
                    current_module,
                    context,
                    query_members,
                )?;
                for action in then_actions {
                    self.validate_action_expr_as_expression(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                for action in else_actions {
                    self.validate_action_expr_as_expression(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::While {
                condition, body, ..
            } => {
                self.validate_action_expr_as_expression(
                    condition,
                    current_module,
                    context,
                    query_members,
                )?;
                for action in body {
                    self.validate_action_expr_as_expression(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::LoopForCount {
                start, end, body, ..
            } => {
                self.validate_action_expr_as_expression(
                    start,
                    current_module,
                    context,
                    query_members,
                )?;
                self.validate_action_expr_as_expression(
                    end,
                    current_module,
                    context,
                    query_members,
                )?;
                for action in body {
                    self.validate_action_expr_as_expression(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::Progn {
                list_expr, body, ..
            } => {
                self.validate_action_expr_as_expression(
                    list_expr,
                    current_module,
                    context,
                    query_members,
                )?;
                for action in body {
                    self.validate_action_expr_as_expression(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::QueryAction {
                name,
                bindings,
                query,
                body,
                span,
            } => {
                self.validate_query_declaration(name, bindings, body, span, current_module)?;
                self.validate_query_predicate_bindings(query, current_module)?;
                for restriction in bindings.iter().flat_map(|binding| &binding.restrictions) {
                    self.validate_action_expr_as_expression(
                        restriction,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                let mut nested_members = query_members.clone();
                nested_members.extend(bindings.iter().map(|binding| binding.variable.clone()));
                self.validate_action_expr_as_expression(
                    query,
                    current_module,
                    context,
                    &nested_members,
                )?;
                for action in body {
                    self.validate_action_expr_as_expression(
                        action,
                        current_module,
                        context,
                        &nested_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::Switch {
                expr,
                cases,
                default,
                ..
            } => {
                self.validate_action_expr_as_expression(
                    expr,
                    current_module,
                    context,
                    query_members,
                )?;
                for (case_expr, actions) in cases {
                    self.validate_action_expr_as_expression(
                        case_expr,
                        current_module,
                        context,
                        query_members,
                    )?;
                    for action in actions {
                        self.validate_action_expr_as_expression(
                            action,
                            current_module,
                            context,
                            query_members,
                        )?;
                    }
                }
                if let Some(default_actions) = default {
                    for action in default_actions {
                        self.validate_action_expr_as_expression(
                            action,
                            current_module,
                            context,
                            query_members,
                        )?;
                    }
                }
                Ok(())
            }
        }
    }

    #[allow(clippy::too_many_lines)] // Mirrors every structured RHS scope in ActionExpr.
    fn validate_action_expr_as_action(
        &self,
        expr: &ActionExpr,
        current_module: crate::modules::ModuleId,
        context: &str,
        query_members: &HashSet<String>,
    ) -> Result<(), LoadError> {
        match expr {
            ActionExpr::Literal(_)
            | ActionExpr::Variable(_, _)
            | ActionExpr::GlobalVariable(_, _) => Ok(()),
            ActionExpr::FunctionCall(call) => {
                self.validate_rule_action_call(call, current_module, context, query_members)
            }
            ActionExpr::If {
                condition,
                then_actions,
                else_actions,
                ..
            } => {
                self.validate_action_expr_as_expression(
                    condition,
                    current_module,
                    context,
                    query_members,
                )?;
                for action in then_actions {
                    self.validate_action_expr_as_action(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                for action in else_actions {
                    self.validate_action_expr_as_action(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::While {
                condition, body, ..
            } => {
                self.validate_action_expr_as_expression(
                    condition,
                    current_module,
                    context,
                    query_members,
                )?;
                for action in body {
                    self.validate_action_expr_as_action(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::LoopForCount {
                start, end, body, ..
            } => {
                self.validate_action_expr_as_expression(
                    start,
                    current_module,
                    context,
                    query_members,
                )?;
                self.validate_action_expr_as_expression(
                    end,
                    current_module,
                    context,
                    query_members,
                )?;
                for action in body {
                    self.validate_action_expr_as_action(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::Progn {
                list_expr, body, ..
            } => {
                self.validate_action_expr_as_expression(
                    list_expr,
                    current_module,
                    context,
                    query_members,
                )?;
                for action in body {
                    self.validate_action_expr_as_action(
                        action,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::QueryAction {
                name,
                bindings,
                query,
                body,
                span,
            } => {
                if Self::is_result_query(name) {
                    return self.validate_action_expr_as_expression(
                        expr,
                        current_module,
                        context,
                        query_members,
                    );
                }
                self.validate_query_declaration(name, bindings, body, span, current_module)?;
                self.validate_query_predicate_bindings(query, current_module)?;
                for restriction in bindings.iter().flat_map(|binding| &binding.restrictions) {
                    self.validate_action_expr_as_expression(
                        restriction,
                        current_module,
                        context,
                        query_members,
                    )?;
                }
                let mut nested_members = query_members.clone();
                nested_members.extend(bindings.iter().map(|binding| binding.variable.clone()));
                self.validate_action_expr_as_expression(
                    query,
                    current_module,
                    context,
                    &nested_members,
                )?;
                for action in body {
                    self.validate_action_expr_as_action(
                        action,
                        current_module,
                        context,
                        &nested_members,
                    )?;
                }
                Ok(())
            }
            ActionExpr::Switch {
                expr,
                cases,
                default,
                ..
            } => {
                self.validate_action_expr_as_expression(
                    expr,
                    current_module,
                    context,
                    query_members,
                )?;
                for (case_expr, actions) in cases {
                    self.validate_action_expr_as_expression(
                        case_expr,
                        current_module,
                        context,
                        query_members,
                    )?;
                    for action in actions {
                        self.validate_action_expr_as_action(
                            action,
                            current_module,
                            context,
                            query_members,
                        )?;
                    }
                }
                if let Some(default_actions) = default {
                    for action in default_actions {
                        self.validate_action_expr_as_action(
                            action,
                            current_module,
                            context,
                            query_members,
                        )?;
                    }
                }
                Ok(())
            }
        }
    }

    fn is_result_query(name: &str) -> bool {
        matches!(name, "any-factp" | "find-fact" | "find-all-facts")
    }

    fn validate_query_declaration(
        &self,
        name: &str,
        bindings: &[ferric_rules_parser::QueryBinding],
        body: &[ActionExpr],
        span: &Span,
        current_module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        Self::validate_query_members(name, bindings, body, span)?;
        for binding in bindings {
            for restriction in &binding.restrictions {
                if let ActionExpr::Literal(literal) = restriction {
                    if let LiteralKind::Symbol(template) = &literal.value {
                        self.query_reference(template, current_module)
                            .map_err(|message| Self::compile_error_at(&literal.span, &message))?;
                    }
                }
                crate::query_validation::validate_restriction_members(
                    restriction,
                    bindings,
                    self,
                    current_module,
                )
                .map_err(|(span, message)| Self::compile_error_at(&span, &message))?;
            }
        }
        Ok(())
    }

    /// Check the form of a fact query, apart from its restrictions.
    pub(crate) fn validate_query_members(
        name: &str,
        bindings: &[ferric_rules_parser::QueryBinding],
        body: &[ActionExpr],
        span: &Span,
    ) -> Result<(), LoadError> {
        if bindings.is_empty() {
            return Err(Self::compile_error_at(
                span,
                "fact queries require at least one member",
            ));
        }
        if Self::is_result_query(name) && !body.is_empty() {
            return Err(Self::compile_error_at(
                span,
                "result fact queries cannot have body actions",
            ));
        }
        let mut names = HashSet::new();
        for binding in bindings {
            if !crate::evaluator::valid_query_member(&binding.variable)
                || !names.insert(&binding.variable)
                || binding.restrictions.is_empty()
            {
                return Err(Self::compile_error_at(
                    span,
                    "fact queries require distinct named single-field members",
                ));
            }
        }
        Ok(())
    }

    /// Validate query declarations inside callable/global expressions without
    /// changing the existing declaration policy for ordinary function calls.
    pub(crate) fn validate_expression_query_declarations(
        &self,
        expr: &ActionExpr,
        current_module: crate::modules::ModuleId,
        self_name: Option<&str>,
    ) -> Result<(), LoadError> {
        self.validate_expression_query_structure(expr, current_module)?;
        let mut pending = vec![expr];
        while let Some(expr) = pending.pop() {
            if let ActionExpr::QueryAction { query, .. } = expr {
                self.validate_query_predicate_callables(query, current_module, self_name)?;
            }
            if let ActionExpr::FunctionCall(call) = expr {
                pending.extend(crate::effects::evaluated_arguments(
                    self,
                    current_module,
                    call,
                ));
            } else {
                expr.push_children(&mut pending);
            }
        }
        Ok(())
    }

    pub(crate) fn allows_sequence_arguments(name: &str) -> bool {
        !matches!(
            name,
            "progn" | "return" | "expand$" | "assert" | "modify" | "duplicate"
        )
    }

    /// Explicit sequence operators are arguments of ordinary calls and operands of
    /// queries, never body actions, operands of other control forms, or fact/slot
    /// syntax fields.
    fn validate_sequence_expansion(
        &self,
        expression: &ActionExpr,
        module: crate::modules::ModuleId,
        root_allowed: bool,
        root_return_allowed: bool,
    ) -> Result<(), LoadError> {
        let mut pending = vec![(expression, root_allowed, root_return_allowed)];
        while let Some((expression, allowed, return_allowed)) = pending.pop() {
            if let ActionExpr::FunctionCall(call) = expression {
                if call.name == "expand$" && !allowed {
                    return Err(Self::compile_error_at(
                        &call.span,
                        "[EXPRNPSR4] sequence operator is not valid in this argument position",
                    ));
                }
                if call.name == "return" && !return_allowed {
                    return Err(Self::compile_error_at(
                        &call.span,
                        "[PRCDRPSR2] return is not valid inside an argument expression",
                    ));
                }
                let children_allowed = Self::allows_sequence_arguments(&call.name);
                let children_return_allowed = call.name == "progn" && return_allowed;
                pending.extend(
                    crate::effects::evaluated_arguments(self, module, call)
                        .into_iter()
                        .map(|child| (child, children_allowed, children_return_allowed)),
                );
            } else {
                // Of the control forms, only a query is an ordinary call to CLIPS.
                let is_query = matches!(expression, ActionExpr::QueryAction { .. });
                let (operands, body) = operands_and_body(expression);
                pending.extend(body.into_iter().map(|child| (child, false, return_allowed)));
                pending.extend(operands.into_iter().map(|child| (child, is_query, false)));
            }
        }
        Ok(())
    }

    // Templates must exist where the expression is written, also for a
    // construct that is defined later because of a forward reference.
    fn validate_expression_query_structure(
        &self,
        expr: &ActionExpr,
        current_module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        self.validate_sequence_expansion(expr, current_module, true, true)?;
        let mut pending = vec![expr];
        while let Some(expr) = pending.pop() {
            if let ActionExpr::QueryAction {
                name,
                bindings,
                query,
                body,
                span,
            } = expr
            {
                self.validate_query_declaration(name, bindings, body, span, current_module)?;
                self.validate_query_predicate_bindings(query, current_module)?;
            }
            if let ActionExpr::FunctionCall(call) = expr {
                // A callable is checked here before it is declared, and it may
                // be a recursive replacement of the extension it calls.
                if !crate::callable_names::is_extension(&call.name) {
                    self.validate_builtin_call(call, current_module)?;
                }
                pending.extend(crate::effects::evaluated_arguments(
                    self,
                    current_module,
                    call,
                ));
            } else {
                // CLIPS has read the operand when it finds that its type is wrong.
                if let Some(operand) = crate::builtin_validation::rejected_iteration_operand(expr) {
                    self.validate_expression_query_structure(operand, current_module)?;
                }
                crate::builtin_validation::validate_iteration(expr)
                    .and_then(|()| self.duplicate_case(expr, current_module))
                    .map_err(|(span, message)| Self::compile_error_at(&span, &message))?;
                expr.push_children(&mut pending);
            }
        }
        Ok(())
    }

    fn validate_query_predicate_callables(
        &self,
        expr: &ActionExpr,
        current_module: crate::modules::ModuleId,
        self_name: Option<&str>,
    ) -> Result<(), LoadError> {
        let mut pending = vec![expr];
        while let Some(expr) = pending.pop() {
            if let ActionExpr::FunctionCall(call) = expr {
                validate_query_callable(
                    &call.name,
                    &self.functions,
                    &self.generics,
                    &self.module_registry,
                    current_module,
                    self_name,
                )
                .map_err(|message| Self::compile_error_at(&call.span, &message))?;
            }
            if let ActionExpr::FunctionCall(call) = expr {
                pending.extend(crate::effects::evaluated_arguments(
                    self,
                    current_module,
                    call,
                ));
            } else {
                expr.push_children(&mut pending);
            }
        }
        Ok(())
    }

    /// CLIPS disallows local bind syntax anywhere in a query predicate; a
    /// called function's body belongs to its own scope and is not inspected.
    fn validate_query_predicate_bindings(
        &self,
        expr: &ActionExpr,
        current_module: crate::modules::ModuleId,
    ) -> Result<(), LoadError> {
        let mut pending = vec![expr];
        while let Some(expr) = pending.pop() {
            if let ActionExpr::FunctionCall(call) = expr {
                if call.name == "bind"
                    && matches!(call.args.first(), Some(ActionExpr::Variable(..)))
                {
                    return Err(Self::compile_error_at(
                        &call.span,
                        "[FACTQPSR2] local bind is not allowed in a fact-query predicate",
                    ));
                }
            }
            if let ActionExpr::FunctionCall(call) = expr {
                pending.extend(crate::effects::evaluated_arguments(
                    self,
                    current_module,
                    call,
                ));
            } else {
                expr.push_children(&mut pending);
            }
        }
        Ok(())
    }

    fn validate_query_member_rebinding(
        call: &FunctionCall,
        query_members: &HashSet<String>,
    ) -> Result<(), LoadError> {
        if call.name == "bind" {
            if let Some(ActionExpr::Variable(name, span)) = call.args.first() {
                if query_members.contains(variable_name(name)) {
                    return Err(Self::compile_error_at(
                        span,
                        &format!("[FACTQPSR3] cannot rebind query member ?{name}"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Check that a call names a declared function. The argument count of a
    /// deffunction is settled here as well, unless `expand$` supplies arguments.
    fn validate_called_function(
        &self,
        call: &FunctionCall,
        current_module: crate::modules::ModuleId,
        context: &str,
    ) -> Result<(), LoadError> {
        if call.name == "refresh-agenda" {
            return Err(Self::compile_error_at(
                &call.span,
                "refresh-agenda is unsupported: only definition-time salience is supported",
            ));
        }
        if !self.is_declared_expression_callable(&call.name, current_module) {
            return Err(Self::missing_function_declaration_error(
                &call.name, &call.span, context,
            ));
        }
        if crate::builtin_validation::expands_sequence(call) {
            return Ok(());
        }
        let mismatch = self
            .called_deffunction(&call.name, current_module)
            .and_then(|function| function.count_mismatch(call.args.len()));
        match mismatch {
            None => Ok(()),
            Some(expected) => Err(Self::compile_error_at(
                &call.span,
                &format!(
                    "[ARGACCES4] Function {} expected {expected} argument(s), got {}",
                    call.name,
                    call.args.len()
                ),
            )),
        }
    }

    /// The deffunction that a call of `callable` from `current_module` runs.
    pub(crate) fn called_deffunction(
        &self,
        callable: &str,
        current_module: crate::modules::ModuleId,
    ) -> Option<&UserFunction> {
        if crate::evaluator::is_builtin_callable(callable)
            && !self.replaces_extension(current_module, callable)
        {
            return None;
        }
        match parse_qualified_name(callable).ok()? {
            QualifiedName::Qualified { module, name } => self
                .functions
                .get(self.module_registry.get_by_name(&module)?, &name),
            QualifiedName::Unqualified(name) => {
                let visible = |owners: Vec<_>, construct_type| {
                    let mut visible = owners.into_iter().filter(|owner| {
                        self.module_registry.is_construct_visible(
                            current_module,
                            *owner,
                            construct_type,
                            &name,
                        )
                    });
                    // An ambiguous call fails when it runs.
                    let owner = visible.next();
                    owner.filter(|_| visible.next().is_none())
                };
                if visible(self.generics.modules_for_name(&name), "defgeneric").is_some() {
                    return None;
                }
                let owner = if self.functions.contains(current_module, &name) {
                    current_module
                } else {
                    visible(self.functions.modules_for_name(&name), "deffunction")?
                };
                self.functions.get(owner, &name)
            }
        }
    }

    pub(crate) fn is_declared_expression_callable(
        &self,
        callable: &str,
        current_module: crate::modules::ModuleId,
    ) -> bool {
        if callable == "__fact_slot_ref" {
            return true;
        }
        if matches!(callable, "call-next-method" | "println")
            || crate::evaluator::is_builtin_callable(callable)
        {
            return true;
        }

        match parse_qualified_name(callable) {
            Ok(QualifiedName::Qualified { module, name }) => self
                .module_registry
                .get_by_name(&module)
                .is_some_and(|owner| {
                    let callable = |construct| {
                        self.module_registry.is_callable_by_qualified_name(
                            current_module,
                            owner,
                            construct,
                            &name,
                        )
                    };
                    self.functions.contains(owner, &name) && callable("deffunction")
                        || self.generics.contains(owner, &name) && callable("defgeneric")
                }),
            Ok(QualifiedName::Unqualified(name)) => {
                self.functions.modules_for_name(&name).iter().any(|owner| {
                    self.module_registry.is_construct_visible(
                        current_module,
                        *owner,
                        "deffunction",
                        &name,
                    )
                }) || self.generics.modules_for_name(&name).iter().any(|owner| {
                    self.module_registry.is_construct_visible(
                        current_module,
                        *owner,
                        "defgeneric",
                        &name,
                    )
                })
            }
            Err(_) => false,
        }
    }

    fn missing_function_declaration_error(callable: &str, span: &Span, context: &str) -> LoadError {
        LoadError::Compile(format!(
            "[EXPRNPSR3] Missing function declaration for {callable} in {context} at line {}, column {}",
            span.start.line, span.start.column
        ))
    }

    pub(crate) fn is_rule_action_builtin(name: &str) -> bool {
        matches!(
            name,
            "assert"
                | "retract"
                | "modify"
                | "duplicate"
                | "halt"
                | "reset"
                | "clear"
                | "printout"
                | "println"
                | "focus"
                | "watch"
                | "unwatch"
                | "refresh-agenda"
                | "set-fact-duplication"
                | "get-fact-duplication"
                | "close"
                | "return"
                | "break"
                | "if"
                | "while"
                | "loop-for-count"
                | "switch"
                | "progn$"
                | "foreach"
                | "do-for-fact"
                | "do-for-all-facts"
                | "delayed-do-for-all-facts"
                | "any-factp"
                | "find-fact"
                | "find-all-facts"
        )
    }

    pub(crate) fn is_rule_action_wrapper(name: &str) -> bool {
        matches!(
            name,
            "if" | "while"
                | "progn"
                | "loop-for-count"
                | "switch"
                | "progn$"
                | "foreach"
                | "do-for-fact"
                | "do-for-all-facts"
                | "delayed-do-for-all-facts"
                | "any-factp"
                | "find-fact"
                | "find-all-facts"
        )
    }

    /// Name the rule and its location when the compiled condition plan is
    /// rejected, since a multi-rule source otherwise cannot identify it.
    fn located_rule_compile_error(
        rule: &RuleConstruct,
        error: ferric_rules_core::CompileError,
    ) -> LoadError {
        let (line, column) = (rule.span.start.line, rule.span.start.column);
        match error {
            ferric_rules_core::CompileError::ResourceLimit {
                resource,
                required,
                limit,
            } => LoadError::ResourceLimit {
                rule: rule.name.clone(),
                resource,
                required,
                limit,
                line,
                column,
            },
            error => LoadError::Compile(format!(
                "rule `{}` at line {line}, column {column}: {error}",
                rule.name
            )),
        }
    }

    fn prepare_single_rule(
        &mut self,
        rule: &RuleConstruct,
        source: &str,
    ) -> Result<PreparedRuleInstallation, LoadError> {
        self.validate_rule_action_callables(rule, self.module_registry.current_module())?;

        // Each normalized OR variant has its own shape. Read it off the source
        // AST rather than the translated tests, which may already be optimized.
        let shape = crate::rule_shape::rule_shape(rule);
        let complexity = shape.specificity;

        // Translate the LHS first to preserve source-order symbol interning, but
        // do not expose any Rete nodes or consume a rule ID until every fallible
        // RHS translation has also completed.
        let translated = self
            .translate_rule_construct(rule, &shape.standalone_tests)
            .map_err(|e| LoadError::Compile(format!("{e}")))?;

        let mut runtime_actions = Vec::with_capacity(rule.actions.len());
        for action in &rule.actions {
            let expr = ActionExpr::FunctionCall(action.call.clone());
            let runtime_expr =
                crate::evaluator::from_action_expr(&expr, &mut self.symbol_table, &self.config)
                    .map_err(|error| {
                        LoadError::Compile(format!(
                            "rule `{}` action `{}` at line {}: {error}",
                            rule.name, action.call.name, action.call.span.start.line
                        ))
                    })?;
            runtime_actions.push(Some(runtime_expr));
        }

        let plan = self
            .compiler
            .plan_conditions(translated.salience, translated.conditions)
            .map_err(|error| Self::located_rule_compile_error(rule, error))?
            .with_complexity(complexity);

        let source_definition = source
            .get(rule.span.start.offset..rule.span.end.offset)
            .map(str::trim_end)
            .filter(|snippet| !snippet.is_empty())
            .map(ToOwned::to_owned);

        // Pattern fact addresses get variable slots after the match variables,
        // so each activation can bind them into its own token copy.
        let mut var_map = plan.var_map().clone();
        let mut address_names: Vec<&String> = translated.fact_address_vars.keys().collect();
        address_names.sort_unstable();
        for name in address_names {
            let symbol = self
                .symbol_table
                .intern_symbol(name, self.config.string_encoding)
                .map_err(|e| LoadError::Compile(format!("{e}")))?;
            var_map
                .get_or_create(symbol)
                .map_err(|e| LoadError::Compile(format!("{e}")))?;
        }

        // Store rule info for action execution
        let info = CompiledRuleInfo {
            name: rule.name.clone(),
            source_definition,
            actions: rule.actions.clone(),
            var_map,
            fact_address_vars: translated.fact_address_vars,
            salience: Salience::new(rule.salience),
            complexity,
            auto_focus: rule.auto_focus,
            test_conditions: translated.test_conditions,
            runtime_actions,
            activation_layout: std::sync::OnceLock::new(),
        };
        Ok(PreparedRuleInstallation {
            plan,
            info: Arc::new(info),
            module: self.module_registry.current_module(),
        })
    }

    /// Build the nodes of a rule variant. The caller primes them.
    fn install_prepared_rule(
        &mut self,
        prepared: PreparedRuleInstallation,
    ) -> (CompileResult, RulePriming) {
        let auto_focus = prepared.info.auto_focus;
        // Publish executable metadata before network initialization can produce
        // a predicate candidate or terminal activation for this rule.
        let rule_id = self.register_compiled_rule(prepared.module, prepared.info);
        self.rete.set_rule_auto_focus(rule_id, auto_focus);

        self.compiler
            .build_condition_plan(&mut self.rete, &self.fact_base, rule_id, prepared.plan)
    }

    /// Recursively flatten a pattern for top-level condition processing.
    /// - `And`: flatten children. Logical CEs are rejected before translation.
    /// - Double negation remains intact so translation can compile it as exists.
    /// - Everything else: push as-is.
    fn flatten_pattern<'a>(pattern: &'a Pattern, out: &mut Vec<&'a Pattern>) {
        match pattern {
            Pattern::And(inner, _) => {
                for sub in inner {
                    Self::flatten_pattern(sub, out);
                }
            }
            _ => out.push(pattern),
        }
    }

    fn collect_pattern_binding_variables(pattern: &Pattern, variables: &mut HashSet<String>) {
        match pattern {
            Pattern::Ordered(ordered) => {
                for constraint in &ordered.constraints {
                    Self::collect_constraint_binding_variables(constraint, variables);
                }
            }
            Pattern::Template(template) => {
                for slot in &template.slot_constraints {
                    for constraint in &slot.constraints {
                        Self::collect_constraint_binding_variables(constraint, variables);
                    }
                }
            }
            Pattern::Assigned {
                variable, pattern, ..
            } => {
                variables.insert(variable.clone());
                Self::collect_pattern_binding_variables(pattern, variables);
            }
            Pattern::And(children, _)
            | Pattern::Logical(children, _)
            | Pattern::Or(children, _)
            | Pattern::Exists(children, _)
            | Pattern::Forall(children, _) => {
                for child in children {
                    Self::collect_pattern_binding_variables(child, variables);
                }
            }
            Pattern::Not(inner, _) => {
                Self::collect_pattern_binding_variables(inner, variables);
            }
            Pattern::Test(_, _) => {}
        }
    }

    fn collect_constraint_binding_variables(
        constraint: &Constraint,
        variables: &mut HashSet<String>,
    ) {
        match constraint {
            Constraint::Variable(name, _) | Constraint::MultiVariable(name, _) => {
                variables.insert(name.clone());
            }
            Constraint::And(parts, _) => {
                for part in parts {
                    Self::collect_constraint_binding_variables(part, variables);
                }
            }
            Constraint::Or(_, _)
            | Constraint::Literal(_)
            | Constraint::Wildcard(_)
            | Constraint::MultiWildcard(_)
            | Constraint::Predicate(_, _)
            | Constraint::ReturnValue(_, _)
            | Constraint::Not(_, _) => {}
        }
    }

    fn collect_existential_local_variables(pattern: &Pattern, variables: &mut HashSet<String>) {
        match pattern {
            Pattern::Exists(children, _) | Pattern::Forall(children, _) => {
                for child in children {
                    Self::collect_pattern_binding_variables(child, variables);
                }
            }
            // Every variable first bound beneath a negation is local to it,
            // whatever the negated body is. Normalization rewrites `exists`
            // over `or` as a negated conjunction of negations, so the local
            // scope must not depend on a direct double negation.
            Pattern::Not(inner, _) => {
                Self::collect_pattern_binding_variables(inner, variables);
            }
            Pattern::Assigned { pattern, .. } => {
                Self::collect_existential_local_variables(pattern, variables);
            }
            Pattern::And(children, _)
            | Pattern::Logical(children, _)
            | Pattern::Or(children, _) => {
                for child in children {
                    Self::collect_existential_local_variables(child, variables);
                }
            }
            Pattern::Ordered(_) | Pattern::Template(_) | Pattern::Test(_, _) => {}
        }
    }

    /// Normalize conditional elements so that `or` survives only at rule level.
    ///
    /// Works bottom-up: every child is normalized before its parent is rebuilt.
    /// - `and` groups are spliced into their enclosing conjunction.
    /// - `or` branches that are themselves `or` groups are spliced in source
    ///   order, and a branch conjunction containing `or` is distributed into
    ///   several branches, so no branch contains an `or`.
    /// - `not(and(A, or(B, C)))` → `not(and(A, B))`, `not(and(A, C))`
    ///   (De Morgan, including `not(or(B, C))` → `not(B)`, `not(C)`).
    /// - `not(exists(A, B ...))` → `not(and(A, B ...))`, and
    ///   `not(not(and(A, B ...)))` → `exists(A, B ...)`.
    /// - `exists(not(A))` → `not(A)`, and `exists(exists(A ...))` →
    ///   `exists(A ...)`.
    /// - `exists(A, or(B, C))` → `not(and(not(and(A, B)), not(and(A, C))))`:
    ///   `exists` is one boolean condition, so it is rewritten as its double
    ///   negation instead of being split into separately firing rule variants.
    /// - `forall(P, Q ...)` → `not(and(P, not(and(Q ...))))`, as the CLIPS
    ///   parser reads it.
    pub(crate) fn normalize_nested_or_ces(rule: &RuleConstruct) -> RuleConstruct {
        let patterns = Self::normalize_conjunction(&rule.patterns);

        RuleConstruct {
            name: rule.name.clone(),
            span: rule.span,
            comment: rule.comment.clone(),
            salience: rule.salience,
            salience_expression: rule.salience_expression.clone(),
            auto_focus: rule.auto_focus,
            patterns,
            actions: rule.actions.clone(),
        }
    }

    /// Normalize a sequence of conjuncts into one flat conjunction. The only
    /// `or` CEs in the result are direct members, and their branches contain
    /// no `or`.
    fn normalize_conjunction(patterns: &[Pattern]) -> Vec<Pattern> {
        let mut conjunction = Vec::with_capacity(patterns.len());
        for pattern in patterns {
            for normalized in Self::normalize_pattern(pattern) {
                Self::push_conjunct(&mut conjunction, normalized);
            }
        }
        conjunction
    }

    /// Append a pattern to a conjunction, splicing nested `and` groups.
    fn push_conjunct(conjunction: &mut Vec<Pattern>, pattern: Pattern) {
        match pattern {
            Pattern::And(children, _) => {
                for child in children {
                    Self::push_conjunct(conjunction, child);
                }
            }
            pattern => conjunction.push(pattern),
        }
    }

    /// Distribute a normalized conjunction over its `or` members. Alternatives
    /// keep source order, with the first `or` varying slowest.
    fn conjunction_disjuncts(conjunction: Vec<Pattern>) -> Vec<Vec<Pattern>> {
        let mut disjuncts = vec![Vec::with_capacity(conjunction.len())];
        for pattern in conjunction {
            match pattern {
                Pattern::Or(branches, _) if !branches.is_empty() => {
                    let mut next = Vec::with_capacity(disjuncts.len() * branches.len());
                    for prefix in &disjuncts {
                        for branch in &branches {
                            let mut disjunct = prefix.clone();
                            Self::push_conjunct(&mut disjunct, branch.clone());
                            next.push(disjunct);
                        }
                    }
                    disjuncts = next;
                }
                pattern => {
                    for disjunct in &mut disjuncts {
                        disjunct.push(pattern.clone());
                    }
                }
            }
        }
        disjuncts
    }

    fn conjunction_pattern(mut conjunction: Vec<Pattern>, span: Span) -> Pattern {
        if conjunction.len() == 1 {
            conjunction.pop().expect("one conjunct")
        } else {
            Pattern::And(conjunction, span)
        }
    }

    /// Negate a normalized conjunction. An `or` member is distributed first,
    /// so the result is a conjunction of negations that contains no `or`.
    fn negate_conjunction(conjunction: Vec<Pattern>, inner_span: Span, span: Span) -> Vec<Pattern> {
        if !conjunction
            .iter()
            .any(|pattern| matches!(pattern, Pattern::Or(..)))
        {
            return vec![Self::negated_pattern(
                Self::conjunction_pattern(conjunction, inner_span),
                span,
            )];
        }
        Self::conjunction_disjuncts(conjunction)
            .into_iter()
            .map(|disjunct| {
                Self::negated_pattern(Self::conjunction_pattern(disjunct, inner_span), span)
            })
            .collect()
    }

    /// Build `(not inner)` from a normalized, `or`-free operand.
    fn negated_pattern(inner: Pattern, span: Span) -> Pattern {
        // `(not (exists X ...))` is `(not (and X ...))`, through any number
        // of directly nested `exists`.
        let mut inner = inner;
        while let Pattern::Exists(children, exists_span) = inner {
            if children.is_empty() {
                inner = Pattern::Exists(children, exists_span);
                break;
            }
            inner = Self::conjunction_pattern(children, exists_span);
        }
        // A doubly negated conjunction is the existential tuple condition.
        if let Pattern::Not(negated, _) = &inner {
            if let Pattern::And(children, _) = negated.as_ref() {
                return Pattern::Exists(children.clone(), span);
            }
        }
        let negated = Pattern::Not(Box::new(inner), span);
        match Self::test_only_pattern_expression(&negated) {
            Some(expression) => Pattern::Test(expression, span),
            None => negated,
        }
    }

    /// Recursively normalize a single pattern into a conjunction of patterns.
    fn normalize_pattern(pattern: &Pattern) -> Vec<Pattern> {
        // Pure tests beneath a quantifier have no fact tuple to retain. Collapse
        // them to a predicate while preserving ordinary OR-CE multiplicity.
        if let Pattern::Not(_, span) | Pattern::Exists(_, span) = pattern {
            if let Some(expression) = Self::test_only_pattern_expression(pattern) {
                return vec![Pattern::Test(expression, *span)];
            }
        }
        match pattern {
            Pattern::And(children, _) => Self::normalize_conjunction(children),
            Pattern::Or(children, span) => {
                let mut branches = Vec::with_capacity(children.len());
                for child in children {
                    let child_span = *pattern_source_span(child);
                    let conjunction = Self::normalize_conjunction(std::slice::from_ref(child));
                    // Splitting one branch into a conjunction must not turn
                    // those conjuncts into additional OR branches; only its
                    // own `or` members multiply it.
                    branches.extend(
                        Self::conjunction_disjuncts(conjunction)
                            .into_iter()
                            .map(|disjunct| Self::conjunction_pattern(disjunct, child_span)),
                    );
                }
                if branches.len() == 1 {
                    let mut conjunction = Vec::new();
                    Self::push_conjunct(&mut conjunction, branches.pop().expect("one branch"));
                    return conjunction;
                }
                vec![Pattern::Or(branches, *span)]
            }
            Pattern::Not(inner, span) => {
                let inner_span = *pattern_source_span(inner);
                let conjunction = match inner.as_ref() {
                    // `(not (exists X ...))` is `(not (and X ...))`.
                    Pattern::Exists(children, _) => Self::normalize_conjunction(children),
                    inner => Self::normalize_conjunction(std::slice::from_ref(inner)),
                };
                Self::negate_conjunction(conjunction, inner_span, *span)
            }
            Pattern::Exists(children, span) => {
                let body = Self::normalize_conjunction(children);
                if body
                    .iter()
                    .any(|pattern| matches!(pattern, Pattern::Or(..)))
                {
                    // CLIPS treats `exists` as `(not (not (and ...)))`: one
                    // condition however many disjuncts hold. Distributing the
                    // `or` into rule variants would fire once per true branch.
                    let negated = Self::negate_conjunction(body, *span, *span);
                    return Self::negate_conjunction(negated, *span, *span);
                }
                // An `exists` around a single negation or another `exists` holds
                // three nested negations, two of which cancel.
                if matches!(body.as_slice(), [Pattern::Not(..) | Pattern::Exists(..)]) {
                    return body;
                }
                vec![Pattern::Exists(body, *span)]
            }
            Pattern::Forall(children, span) => {
                Self::normalize_pattern(&Self::forall_negation(children, *span))
            }
            Pattern::Assigned {
                variable,
                pattern: inner,
                span,
            } => Self::normalize_pattern(inner)
                .into_iter()
                .map(|p| Pattern::Assigned {
                    variable: variable.clone(),
                    pattern: Box::new(p),
                    span: *span,
                })
                .collect(),
            // All other patterns pass through unchanged
            _ => vec![pattern.clone()],
        }
    }

    /// The negation that CLIPS parses `(forall condition requirement ...)` into.
    fn forall_negation(children: &[Pattern], span: Span) -> Pattern {
        let (condition, requirements) = children.split_at(1.min(children.len()));
        let requirement_span = requirements.iter().map(pattern_source_span).copied();
        let requirement_span = requirement_span.reduce(Span::merge).unwrap_or(span);
        let requirement = Pattern::And(requirements.to_vec(), requirement_span);
        let mut counterexample = condition.to_vec();
        counterexample.push(Pattern::Not(Box::new(requirement), requirement_span));
        Pattern::Not(Box::new(Pattern::And(counterexample, span)), span)
    }

    /// Turn a fact-free quantified CE into its boolean test. This helper is
    /// deliberately not applied to ordinary positive OR CEs, whose disjuncts
    /// retain separate activations even when several branches are true.
    fn test_only_pattern_expression(pattern: &Pattern) -> Option<SExpr> {
        let (name, arguments, span) = match pattern {
            Pattern::Test(expression, _) => return Some(expression.clone()),
            Pattern::Not(inner, span) => (
                "not",
                vec![Self::test_only_pattern_expression(inner)?],
                *span,
            ),
            // CLIPS 6.30 reads `exists` as `(not (not (and ...)))` and keeps
            // both negations in the test, which tells it from a plain one.
            Pattern::Exists(children, span) => {
                let conjunction = Pattern::And(children.clone(), *span);
                let negated = Pattern::Not(Box::new(conjunction), *span);
                return Self::test_only_pattern_expression(&Pattern::Not(Box::new(negated), *span));
            }
            Pattern::Forall(children, span) => {
                return Self::test_only_pattern_expression(&Self::forall_negation(children, *span));
            }
            Pattern::And(children, span) => (
                "and",
                children
                    .iter()
                    .map(Self::test_only_pattern_expression)
                    .collect::<Option<Vec<_>>>()?,
                *span,
            ),
            Pattern::Or(children, span) => (
                "or",
                children
                    .iter()
                    .map(Self::test_only_pattern_expression)
                    .collect::<Option<Vec<_>>>()?,
                *span,
            ),
            _ => return None,
        };
        // An empty group has no condition to test. The parser rejects it;
        // leave it to the ordinary CE paths rather than synthesize `(and)`.
        if arguments.is_empty() {
            return None;
        }
        if name != "not" && arguments.len() == 1 {
            return arguments.into_iter().next();
        }
        let mut call = Vec::with_capacity(arguments.len() + 1);
        call.push(SExpr::Atom(Atom::Symbol(name.to_owned()), span));
        call.extend(arguments);
        Some(SExpr::List(call, span))
    }

    /// Expand `Pattern::Or` CEs via rule duplication.
    /// Returns a vec of rule variants (1 if no disjunctions, N*M*... for Cartesian product).
    ///
    /// Runs to a fixpoint: top-level `and` groups are flattened and each
    /// rule-level `or` (possibly under a fact assignment) is replaced by its
    /// branches until none remains. Variants keep source order, with the first
    /// `or` varying slowest.
    fn expand_or_patterns(rule: &RuleConstruct) -> Vec<RuleConstruct> {
        // Without any `or` CE, every pattern has exactly one
        // alternative; skip building (and cloning) the single-variant product.
        if !rule.patterns.iter().any(Self::pattern_has_disjunction) {
            return vec![rule.clone()];
        }

        let mut flat_patterns = Vec::with_capacity(rule.patterns.len());
        for pattern in &rule.patterns {
            Self::push_conjunct(&mut flat_patterns, pattern.clone());
        }
        let mut combinations = Vec::new();
        Self::expand_disjunction_variants(flat_patterns, &mut combinations);
        if combinations.len() <= 1 {
            return vec![rule.clone()];
        }

        // Create rule variants
        combinations
            .into_iter()
            .map(|patterns| RuleConstruct {
                name: rule.name.clone(),
                span: rule.span,
                comment: rule.comment.clone(),
                salience: rule.salience,
                salience_expression: rule.salience_expression.clone(),
                auto_focus: rule.auto_focus,
                patterns,
                actions: rule.actions.clone(),
            })
            .collect()
    }

    /// Replace the first rule-level `or` with each branch, then expand the
    /// rest of each variant the same way.
    fn expand_disjunction_variants(patterns: Vec<Pattern>, out: &mut Vec<Vec<Pattern>>) {
        let Some(index) = patterns.iter().position(Self::is_rule_disjunction) else {
            out.push(patterns);
            return;
        };
        for option in Self::pattern_disjunction_options(&patterns[index]) {
            let mut variant = Vec::with_capacity(patterns.len());
            variant.extend(patterns[..index].iter().cloned());
            Self::push_conjunct(&mut variant, option);
            variant.extend(patterns[index + 1..].iter().cloned());
            Self::expand_disjunction_variants(variant, out);
        }
    }

    /// Whether a pattern contains an `or` CE. Field disjunctions stay in one test.
    fn pattern_has_disjunction(pattern: &Pattern) -> bool {
        match pattern {
            Pattern::Or(..) => true,
            Pattern::Test(..) | Pattern::Ordered(_) | Pattern::Template(_) => false,
            Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => {
                Self::pattern_has_disjunction(inner)
            }
            Pattern::And(children, _)
            | Pattern::Exists(children, _)
            | Pattern::Forall(children, _)
            | Pattern::Logical(children, _) => children.iter().any(Self::pattern_has_disjunction),
        }
    }

    /// Whether a rule-level pattern is an `or` CE, possibly under an assignment.
    fn is_rule_disjunction(pattern: &Pattern) -> bool {
        match pattern {
            Pattern::Or(branches, _) => !branches.is_empty(),
            Pattern::Assigned { pattern, .. } => Self::is_rule_disjunction(pattern),
            _ => false,
        }
    }

    /// Expand only a top-level `or` CE (possibly wrapped in a fact assignment).
    fn pattern_disjunction_options(pattern: &Pattern) -> Vec<Pattern> {
        match pattern {
            Pattern::Or(branches, _) if !branches.is_empty() => branches.clone(),
            Pattern::Assigned {
                variable,
                pattern: inner,
                span,
            } => Self::pattern_disjunction_options(inner)
                .into_iter()
                .map(|branch| Pattern::Assigned {
                    variable: variable.clone(),
                    pattern: Box::new(branch),
                    span: *span,
                })
                .collect(),
            _ => vec![pattern.clone()],
        }
    }

    /// Translate a `RuleConstruct` (parser types) into a `CompilableRule` (core types).
    #[allow(clippy::too_many_lines)] // Preserves source-order CE translation in one pass.
    fn translate_rule_construct(
        &mut self,
        rule: &RuleConstruct,
        standalone_tests: &[usize],
    ) -> Result<TranslatedRule, LoadError> {
        let mut conditions = Vec::new();
        let mut fact_address_vars = HashMap::new();
        let mut fact_index = 0usize;
        let mut rule_variables = RuleVariables::default();
        let mut exported_variables = HashSet::new();
        let mut existential_locals = HashSet::new();

        // Flatten ordinary conjunctions. Logical CEs have already been rejected.
        // CLIPS treats (and ...) as a grouping CE equivalent to listing sub-patterns directly.
        // Double negation stays intact and is translated through an exists node.
        let mut flat_patterns: Vec<&Pattern> = Vec::new();
        for pattern in &rule.patterns {
            Self::flatten_pattern(pattern, &mut flat_patterns);
        }

        let mut test_ces = 0;
        let mut remaining = flat_patterns.as_slice();
        while let Some((pattern, after)) = remaining.split_first() {
            remaining = after;
            // Test CEs do not consume a fact index. Their expressions are
            // retained in rule metadata and referenced by the beta node that
            // evaluates them.
            if let Pattern::Test(sexpr, _span) = pattern {
                conditions.push(CompilableCondition::Predicate {
                    condition: self.compile_test(sexpr, &mut rule_variables)?,
                    own_join: standalone_tests.binary_search(&test_ces).is_ok(),
                });
                test_ces += 1;
                continue;
            }

            Self::collect_existential_local_variables(pattern, &mut existential_locals);

            // Check for Pattern::Assigned to track fact-address variables
            let (var_name, is_negated) = match pattern {
                Pattern::Assigned {
                    variable,
                    pattern: inner,
                    ..
                } => {
                    // Check if inner is negated (which wouldn't make sense for fact address)
                    let negated = matches!(inner.as_ref(), Pattern::Not(..));
                    (Some(variable.clone()), negated)
                }
                Pattern::Not(..) => (None, true),
                _ => (None, false),
            };

            // The join of a pattern takes over the test CEs after it.
            let tests = Self::tests_after(pattern, after).len();
            let tests = (0..tests)
                .take_while(|test| standalone_tests.binary_search(&(test_ces + test)).is_err())
                .count();
            let translated =
                self.translate_condition(pattern, &after[..tests], false, &mut rule_variables)?;
            remaining = &after[tests..];
            test_ces += tests;
            if Self::condition_has_fact_address(&translated) {
                if let Some(name) = var_name.filter(|_| !is_negated) {
                    fact_address_vars.insert(name, fact_index);
                }
                Self::collect_pattern_binding_variables(pattern, &mut exported_variables);
                fact_index += 1;
            }
            match translated {
                // CLIPS puts the test CEs of `(exists (exists (a)) (test ...))`
                // into the join of `(a)` if they start the rule.
                CompilableCondition::Exists(mut group)
                    if conditions.is_empty() && Self::tests_one_existence(&group) =>
                {
                    conditions.append(&mut group);
                }
                translated => conditions.push(translated),
            }
        }

        // Empty conjunctions attach directly to the existing non-fact root.
        // The visible initial-fact is separate state, not support for this match.

        crate::variable_validation::check_actions(
            self,
            self.module_registry.current_module(),
            &rule.actions,
            &flat_patterns,
            &exported_variables,
        )
        .map_err(|mut invalid| {
            if let InvalidBody::Undefined(undefined) = &mut invalid {
                if existential_locals.contains(&undefined.name) {
                    undefined
                        .name
                        .push_str(" (not exported by existential or negated conditional element)");
                }
            }
            invalid.into_error(&format!("RHS of defrule `{}`", rule.name))
        })?;

        Ok(TranslatedRule {
            salience: Salience::new(rule.salience),
            conditions,
            fact_address_vars,
            test_conditions: rule_variables.conditions,
        })
    }

    fn condition_has_fact_address(condition: &CompilableCondition) -> bool {
        match condition {
            CompilableCondition::Pattern(pattern) => !pattern.negated && !pattern.exists,
            CompilableCondition::Predicate { .. }
            | CompilableCondition::Ncc(_)
            | CompilableCondition::Exists(_) => false,
        }
    }

    /// Whether a group consists of one existential pattern and test CEs.
    fn tests_one_existence(group: &[CompilableCondition]) -> bool {
        let Some((CompilableCondition::Pattern(pattern), tests)) = group.split_first() else {
            return false;
        };
        let mut tests = tests.iter();
        pattern.exists && tests.all(|test| matches!(test, CompilableCondition::Predicate { .. }))
    }

    /// The test CEs that a positive pattern takes over from the conditions after it.
    fn tests_after<'a, 'p>(pattern: &Pattern, after: &'a [&'p Pattern]) -> &'a [&'p Pattern] {
        let mut positive = pattern;
        while let Pattern::Assigned { pattern, .. } = positive {
            positive = pattern;
        }
        if !matches!(positive, Pattern::Ordered(_) | Pattern::Template(_)) {
            return &[];
        }
        let tests = after
            .iter()
            .take_while(|it| matches!(it, Pattern::Test(..)));
        &after[..tests.count()]
    }

    /// Add an expression that a join tests to the conditions of its rule.
    fn join_condition(
        &self,
        expression: crate::evaluator::RuntimeExpr,
        key: Option<ExpressionKey>,
        rule_variables: &mut RuleVariables,
    ) -> Result<MatchCondition, LoadError> {
        let symbols = &self.symbol_table;
        let names = crate::variable_validation::variables_read(symbols, &expression);
        let encoding = self.config.string_encoding;
        let variables = names
            .iter()
            .filter_map(|name| symbols.find_symbol(name, encoding))
            .collect();
        Ok(MatchCondition {
            index: rule_variables.add_condition(expression)?,
            key,
            variables,
        })
    }

    /// Compile a test CE that does not belong to the join of a pattern.
    fn compile_test(
        &mut self,
        expression: &SExpr,
        rule_variables: &mut RuleVariables,
    ) -> Result<MatchCondition, LoadError> {
        let test = self.compile_match_expression(expression, "test CE translation")?;
        let key = self.test_key(expression)?;
        self.join_condition(test, Some(key), rule_variables)
    }

    /// Translate a conditional element. Only a positive pattern has test CEs that
    /// belong to it. `opens_group` tells whether it is the first condition of a
    /// negated or existential group.
    fn translate_condition(
        &mut self,
        pattern: &Pattern,
        tests: &[&Pattern],
        opens_group: bool,
        rule_variables: &mut RuleVariables,
    ) -> Result<CompilableCondition, LoadError> {
        match pattern {
            Pattern::Not(inner, span) => {
                // `(not (not X))` is `(exists X)`, also for more negations.
                if let Pattern::Not(doubly_inner, _) = inner.as_ref() {
                    if matches!(doubly_inner.as_ref(), Pattern::Not(..)) {
                        return self.translate_condition(
                            doubly_inner,
                            tests,
                            opens_group,
                            rule_variables,
                        );
                    }
                    let operand = std::slice::from_ref(doubly_inner.as_ref());
                    return self.translate_exists(operand, span, opens_group, rule_variables);
                }
                let operand = std::slice::from_ref(inner.as_ref());
                if let Some(negated) = self.translate_quantified_pattern(operand, rule_variables)? {
                    return Ok(CompilableCondition::Pattern(CompilablePattern {
                        negated: true,
                        ..negated
                    }));
                }
                let group = self.translate_group(operand, rule_variables)?;
                if group.is_empty() {
                    return Err(Self::unsupported_pattern(
                        "not/and",
                        span,
                        "not(and ...) requires at least one inner pattern",
                    ));
                }
                Ok(CompilableCondition::Ncc(group))
            }
            Pattern::Exists(sub_patterns, span) => {
                self.translate_exists(sub_patterns, span, opens_group, rule_variables)
            }
            Pattern::Test(sexpr, _) => Ok(CompilableCondition::Predicate {
                condition: self.compile_test(sexpr, rule_variables)?,
                own_join: false,
            }),
            Pattern::Forall(_, span) | Pattern::And(_, span) | Pattern::Or(_, span) => {
                Err(Self::unnormalized_condition(span))
            }
            _ => {
                let compiled = self.translate_pattern(pattern, tests, false, rule_variables)?;
                let fields = compiled.variable_slots.iter().map(|&(_, name)| name);
                for variable in fields.chain(compiled.fact_variable) {
                    rule_variables.bind(variable);
                }
                Ok(CompilableCondition::Pattern(compiled))
            }
        }
    }

    fn translate_exists(
        &mut self,
        operands: &[Pattern],
        span: &Span,
        opens_group: bool,
        rule_variables: &mut RuleVariables,
    ) -> Result<CompilableCondition, LoadError> {
        if let Some(existential) = self.translate_quantified_pattern(operands, rule_variables)? {
            return Ok(CompilableCondition::Pattern(CompilablePattern {
                exists: true,
                ..existential
            }));
        }
        let group = self.translate_group(operands, rule_variables)?;
        // CLIPS reads `(exists X ...)` as `(not (not (and X ...)))`. It makes one
        // existential join of the two negations only if no other group starts or
        // ends with them (`IsExistsSubjoin` in `reorder.c`).
        Ok(match group.first() {
            None => {
                return Err(Self::unsupported_pattern(
                    "exists",
                    span,
                    "exists requires at least one inner pattern",
                ))
            }
            Some(CompilableCondition::Ncc(_) | CompilableCondition::Exists(_)) => {
                CompilableCondition::Ncc(vec![CompilableCondition::Ncc(group)])
            }
            Some(_) if opens_group => {
                CompilableCondition::Ncc(vec![CompilableCondition::Ncc(group)])
            }
            Some(_) => CompilableCondition::Exists(group),
        })
    }

    /// Translate the conditions of a negated group or of an `exists` over several
    /// conditions.
    fn translate_group(
        &mut self,
        operands: &[Pattern],
        rule_variables: &mut RuleVariables,
    ) -> Result<Vec<CompilableCondition>, LoadError> {
        let members: Vec<&Pattern> = operands
            .iter()
            .flat_map(|operand| match operand {
                Pattern::And(children, _) | Pattern::Logical(children, _) => children.as_slice(),
                operand => std::slice::from_ref(operand),
            })
            .collect();
        let earlier = rule_variables.earlier.len();
        let mut conditions = Vec::new();
        let mut remaining = members.as_slice();
        while let Some((member, after)) = remaining.split_first() {
            let tests = Self::tests_after(member, after);
            let opens_group = conditions.is_empty();
            conditions.push(self.translate_condition(
                member,
                tests,
                opens_group,
                rule_variables,
            )?);
            remaining = &after[tests.len()..];
        }
        rule_variables.truncate(earlier);
        Ok(conditions)
    }

    /// Translate one pattern and the test CEs after it, which CLIPS makes a
    /// single negated or existential join. Returns `None` for other operands.
    ///
    /// Everything that the evaluator tests stays within the quantified match.
    /// After the condition, its local variables would be unbound, and changes
    /// to the facts that decide about it would go unnoticed.
    fn translate_quantified_pattern(
        &mut self,
        operands: &[Pattern],
        rule_variables: &mut RuleVariables,
    ) -> Result<Option<CompilablePattern>, LoadError> {
        let operands = match operands {
            [Pattern::And(children, _) | Pattern::Logical(children, _)] => children.as_slice(),
            operands => operands,
        };
        let Some((pattern, after)) = operands.split_first() else {
            return Ok(None);
        };
        let after: Vec<&Pattern> = after.iter().collect();
        let positive = matches!(
            pattern,
            Pattern::Ordered(_) | Pattern::Template(_) | Pattern::Assigned { .. }
        );
        let tests = Self::tests_after(pattern, &after);
        if !positive || tests.len() < after.len() {
            return Ok(None);
        }
        let mut compiled = self.translate_pattern(pattern, tests, true, rule_variables)?;
        // No later pattern can join on the address of a quantified one.
        compiled.fact_variable = None;
        Ok(Some(compiled))
    }

    /// Translate a single `Pattern` and the test CEs that belong to it into a
    /// `CompilablePattern`. `quantified` tells whether it is below a `not` or
    /// `exists`.
    #[allow(clippy::too_many_lines)] // Template pattern arm adds lines but is clear as-is
    fn translate_pattern(
        &mut self,
        pattern: &Pattern,
        after: &[&Pattern],
        quantified: bool,
        rule_variables: &mut RuleVariables,
    ) -> Result<CompilablePattern, LoadError> {
        match pattern {
            Pattern::Ordered(ordered) => {
                // The parser cannot distinguish `(template-name)` from an
                // empty ordered pattern without the runtime template registry.
                let current_module = self.module_registry.current_module();
                let entry_type = if let Ok(template_id) =
                    self.resolve_template_id(&ordered.relation, current_module)
                {
                    if !ordered.constraints.is_empty() {
                        return Err(Self::compile_error_at(
                            &ordered.span,
                            &format!(
                                "template `{}` requires named slot constraints",
                                ordered.relation
                            ),
                        ));
                    }
                    AlphaEntryType::Template(template_id)
                } else {
                    AlphaEntryType::OrderedRelation(Relation {
                        name: self.compile_symbol(&ordered.relation)?,
                        module: self
                            .declare_implicit_template(&ordered.relation, current_module)
                            .map_err(|error| Self::compile_error_at(&ordered.span, &error))?,
                    })
                };
                let ordered_fields = matches!(entry_type, AlphaEntryType::OrderedRelation(_))
                    .then_some(PatternSlot {
                        index: 0,
                        multifield: true,
                        constraints: &ordered.constraints,
                    });
                let (path, placements) = self.pattern_path(
                    ordered_fields.as_slice(),
                    ordered_fields.is_some(),
                    rule_variables.own_address,
                )?;
                let mut tests = PatternTests {
                    splits_conjunctions: count_conjuncts(&ordered.constraints) <= MAX_ALPHA_TESTS,
                    ..PatternTests::default()
                };
                let fixed_fields = Self::are_single_fields(&ordered.constraints);
                for (i, (constraint, placement)) in ordered
                    .constraints
                    .iter()
                    .zip(placements.iter().flatten())
                    .enumerate()
                {
                    self.translate_field(
                        constraint,
                        placement,
                        SlotIndex::Ordered(i),
                        fixed_fields,
                        &mut tests,
                        rule_variables,
                    )?;
                }

                let segments = (!fixed_fields).then(|| {
                    vec![SequenceSegment {
                        source: SequenceSource::Ordered,
                        fields: ordered
                            .constraints
                            .iter()
                            .map(Self::sequence_field)
                            .collect(),
                    }]
                });
                let mut compiled = self.finish_pattern(
                    entry_type,
                    path,
                    segments,
                    tests,
                    after,
                    quantified,
                    rule_variables,
                )?;
                if compiled.walk.is_none()
                    && matches!(compiled.entry_type, AlphaEntryType::OrderedRelation(_))
                {
                    // Single-field constraints consume exactly one field, even
                    // when anonymous. Multifield constraints may consume none
                    // or more, so only their fixed neighbors set a lower bound.
                    let min = ordered
                        .constraints
                        .iter()
                        .filter(|constraint| !Self::constraint_is_multifield(constraint))
                        .count();
                    let max = (min == ordered.constraints.len()).then_some(min);
                    // The count goes last: alpha paths share no prefixes, so a
                    // leading count test would run once per pattern of the
                    // relation. Value tests already fail on a missing field,
                    // and one that is an error looks ahead for the count.
                    if min > 0 || max.is_some() {
                        compiled.constant_tests.push(ConstantTest {
                            slot: SlotIndex::Ordered(0),
                            test_type: ConstantTestType::OrderedFieldCount { min, max },
                        });
                    }
                }
                Ok(compiled)
            }
            Pattern::Assigned {
                variable, pattern, ..
            } => {
                let address = self.compile_symbol(variable)?;
                rule_variables.own_address = Some(address);
                let translated = self.translate_pattern(pattern, after, quantified, rule_variables);
                rule_variables.own_address = None;
                let mut compiled = translated?;
                compiled.fact_variable = Some(address);
                Ok(compiled)
            }
            Pattern::Template(template) => {
                let current_module = self.module_registry.current_module();
                let template_id = self
                    .resolve_template_reference(&template.template, current_module)
                    .map_err(|msg| Self::compile_error_at(&template.span, &msg))?;

                let registered = self
                    .template_defs
                    .get(template_id)
                    .cloned()
                    .ok_or_else(|| {
                        Self::compile_error_at(
                            &template.span,
                            &format!("template `{}` not found in registry", template.template),
                        )
                    })?;

                let mut slot_indices = Vec::with_capacity(template.slot_constraints.len());
                let mut seen_slots = HashSet::new();
                for slot_constraint in &template.slot_constraints {
                    let slot_idx = registered
                        .slot_index(&slot_constraint.slot_name)
                        .ok_or_else(|| {
                            Self::compile_error_at(
                                &slot_constraint.span,
                                &format!(
                                    "unknown slot `{}` in template `{}`",
                                    slot_constraint.slot_name, template.template
                                ),
                            )
                        })?;
                    if !seen_slots.insert(slot_idx) {
                        return Err(Self::compile_error_at(
                            &slot_constraint.span,
                            &format!(
                                "duplicate slot `{}` in template pattern",
                                slot_constraint.slot_name
                            ),
                        ));
                    }
                    if registered.slot_types[slot_idx] == SlotType::Single {
                        Self::validate_single_field(&slot_constraint.constraints).map_err(
                            |reason| {
                                Self::compile_error_at(
                                    &slot_constraint.span,
                                    &format!(
                                        "single-field slot `{}` {reason}",
                                        slot_constraint.slot_name
                                    ),
                                )
                            },
                        )?;
                    }
                    for constraint in &slot_constraint.constraints {
                        self.validate_template_constraint(&registered, slot_idx, constraint)?;
                    }
                    // CLIPS 6.30 loads an empty multislot restriction such as
                    // `(values)` whatever its cardinality; the runtime check
                    // then keeps it from matching a valid fact.
                    if registered.slot_types[slot_idx] == SlotType::Multi
                        && !slot_constraint.constraints.is_empty()
                        && !slot_constraint
                            .constraints
                            .iter()
                            .any(Self::constraint_is_multifield)
                    {
                        registered.constraints[slot_idx]
                            .validate_cardinality(slot_constraint.constraints.len())
                            .map_err(|reason| {
                                Self::compile_error_at(
                                    &slot_constraint.span,
                                    &format!(
                                        "[CSTRNCHK1] {reason} for slot `{}` in template `{}`",
                                        slot_constraint.slot_name, template.template
                                    ),
                                )
                            })?;
                    }
                    slot_indices.push(slot_idx);
                }

                let slots: Vec<_> = template
                    .slot_constraints
                    .iter()
                    .zip(&slot_indices)
                    .map(|(slot_constraint, &index)| PatternSlot {
                        index,
                        multifield: registered.slot_types[index] == SlotType::Multi,
                        constraints: &slot_constraint.constraints,
                    })
                    .collect();

                let (path, placements) =
                    self.pattern_path(&slots, false, rule_variables.own_address)?;
                let constraints = slots.iter().flat_map(|slot| slot.constraints);
                let mut tests = PatternTests {
                    splits_conjunctions: count_conjuncts(constraints) <= MAX_ALPHA_TESTS,
                    ..PatternTests::default()
                };
                let mut segments = Vec::new();
                let mut logical_offset = 0;

                // Preserve written slot order: independent multislot splits
                // form a Cartesian product in that order in CLIPS.
                for ((slot_constraint, slot_idx), placements) in template
                    .slot_constraints
                    .iter()
                    .zip(slot_indices)
                    .zip(&placements)
                {
                    let is_multi = registered.slot_types[slot_idx] == SlotType::Multi;
                    let constraints = &slot_constraint.constraints;
                    // A multislot constrained by one multifield term captures the
                    // whole stored multifield, so like a single-field slot it is read
                    // from the fact itself. Only positional constraints need a
                    // projection, whose numbers must not depend on the other slots:
                    // rules that name different ones can share a join.
                    let whole = matches!(
                        constraints.as_slice(),
                        [constraint] if Self::constraint_is_multifield(constraint)
                    );
                    let positional = is_multi && !whole;
                    if positional {
                        segments.push(SequenceSegment {
                            source: SequenceSource::TemplateSlot(slot_idx),
                            fields: constraints.iter().map(Self::sequence_field).collect(),
                        });
                    }
                    let fixed_fields = is_multi && Self::are_single_fields(constraints);
                    for (constraint, placement) in constraints.iter().zip(placements) {
                        let slot = if positional {
                            logical_offset += 1;
                            SlotIndex::Ordered(logical_offset - 1)
                        } else {
                            SlotIndex::Template(slot_idx)
                        };
                        self.translate_field(
                            constraint,
                            placement,
                            slot,
                            fixed_fields,
                            &mut tests,
                            rule_variables,
                        )?;
                    }
                }
                tests.repeat_keys(&slots);
                self.finish_pattern(
                    AlphaEntryType::Template(template_id),
                    path,
                    (!segments.is_empty()).then_some(segments),
                    tests,
                    after,
                    quantified,
                    rule_variables,
                )
            }

            Pattern::Logical(_, span) => Err(Self::unsupported_pattern(
                "logical",
                span,
                "truth maintenance is not implemented",
            )),
            Pattern::Not(_, span)
            | Pattern::Exists(_, span)
            | Pattern::Forall(_, span)
            | Pattern::Test(_, span)
            | Pattern::And(_, span)
            | Pattern::Or(_, span) => Err(Self::unnormalized_condition(span)),
        }
    }

    /// Decide where the tests of a pattern run, once all of them are known.
    #[allow(clippy::too_many_arguments)]
    fn finish_pattern(
        &mut self,
        entry_type: AlphaEntryType,
        path: PatternPath,
        segments: Option<Vec<SequenceSegment>>,
        mut tests: PatternTests,
        after: &[&Pattern],
        quantified: bool,
        rule_variables: &mut RuleVariables,
    ) -> Result<CompilablePattern, LoadError> {
        self.fit_alpha_disjunctions(&mut tests)?;
        for test in after {
            if let Pattern::Test(expression, _) = test {
                self.translate_test_after(expression, &mut tests, rule_variables)?;
            }
        }
        // Which splits of a fact are tested, and in which order, can be seen if
        // a test has an effect or is an error.
        let split_shows = segments.is_some()
            && (tests.constant_tests.iter().any(ConstantTest::can_err)
                || tests
                    .join_comparisons
                    .iter()
                    .any(|(_, _, test)| test.can_err())
                || (quantified && !tests.join_expressions.is_empty()));
        let walk = if split_shows || !tests.expressions.is_empty() {
            let walk = self.pattern_walk(&path, &mut tests, rule_variables)?;
            Some(Box::new(walk))
        } else {
            None
        };
        let mut constant_tests = std::mem::take(&mut tests.constant_tests);
        let sequence = segments.map(|segments| {
            let logical = std::mem::take(&mut constant_tests);
            Self::sequence_pattern(segments, logical, &mut constant_tests)
        });
        let compiled = CompilablePattern {
            fact_variable: None,
            entry_type,
            constant_tests,
            sequence,
            variable_slots: tests.variable_slots,
            negated_variable_slots: tests.join_comparisons,
            join_key: (!tests.is_unique).then_some(tests.join_key),
            negated: false,
            exists: false,
            path: Some(path),
            walk,
            conditions: tests
                .join_expressions
                .into_iter()
                .map(|test| self.join_condition(test, None, rule_variables))
                .collect::<Result<_, _>>()?,
        };
        Ok(compiled)
    }

    /// Translate a test CE that belongs to the pattern before it.
    fn translate_test_after(
        &mut self,
        expression: &SExpr,
        tests: &mut PatternTests,
        rule_variables: &RuleVariables,
    ) -> Result<(), LoadError> {
        let key = self.test_key(expression)?;
        let conjuncts = key.conjuncts();
        let source = JoinTestSource::TestCe;
        self.translate_join_test(expression, conjuncts.len(), source, tests, rule_variables)?;
        tests.join_key.after.extend(conjuncts);
        Ok(())
    }

    /// Translate an expression that CLIPS tests in the join of a pattern: a test CE
    /// after it, or a predicate constraint that refers to an earlier pattern.
    ///
    /// CLIPS does not see which of the two it is, nor which field a constraint is on,
    /// and joins all tests of a pattern into one `and`. Rules share the join if these
    /// are the same, so the form of the test must not depend on the difference. A
    /// comparison of a field with an earlier variable is a native one everywhere, and
    /// an `and` counts as separate tests. `conjuncts` tells how many.
    fn translate_join_test(
        &mut self,
        expression: &SExpr,
        conjuncts: usize,
        source: JoinTestSource,
        tests: &mut PatternTests,
        rule_variables: &RuleVariables,
    ) -> Result<(), LoadError> {
        let parts = match expression.as_list() {
            Some([_, arguments @ ..]) if conjuncts > 1 && arguments.len() == conjuncts => arguments,
            _ => std::slice::from_ref(expression),
        };
        let context = match source {
            JoinTestSource::Constraint => PREDICATE_CONTEXT,
            JoinTestSource::TestCe => "test CE translation",
        };
        Self::check_expression_depth(expression, context)?;
        for part in parts {
            if !self.lower_join_comparison(part, source, tests, rule_variables)? {
                let test = self.compile_match_expression(part, context)?;
                tests.join_expressions.push(test);
            }
        }
        Ok(())
    }

    /// Compile a test in the join of a pattern to a native one if it compares a field
    /// of the pattern with an earlier variable, unless an expression has its turn
    /// before.
    ///
    /// A pattern can bind a variable again that an earlier one binds, or bind it twice.
    /// The test then reads the field that it refers to in CLIPS: a constraint the last
    /// one so far, a test CE the first one of the rule.
    fn lower_join_comparison(
        &mut self,
        expression: &SExpr,
        source: JoinTestSource,
        tests: &mut PatternTests,
        rule_variables: &RuleVariables,
    ) -> Result<bool, LoadError> {
        let Some((op, left, right)) = Self::native_comparison(expression) else {
            return Ok(false);
        };
        let (
            ComparisonOperand::Variable {
                name: left,
                offset: left_offset,
            },
            ComparisonOperand::Variable {
                name: right,
                offset: right_offset,
            },
        ) = (left, right)
        else {
            return Ok(false);
        };
        if !tests.join_expressions.is_empty() {
            return Ok(false);
        }
        let (left, right) = (self.compile_symbol(&left)?, self.compile_symbol(&right)?);
        let own = |variable: Symbol| match source {
            JoinTestSource::Constraint => tests.last_variable_slots.get(&variable),
            JoinTestSource::TestCe if rule_variables.is_earlier.contains(&variable) => None,
            JoinTestSource::TestCe => tests.seen_variable_slots.get(&variable),
        };
        let (slot, variable, comparison) = match (own(left), own(right)) {
            (Some(&slot), None) => {
                let comparison = Comparison::new(op, left_offset, right_offset);
                (slot, right, comparison)
            }
            (None, Some(&slot)) => {
                let comparison = Comparison::exchanged(op, right_offset, left_offset);
                (slot, left, comparison)
            }
            _ => return Ok(false),
        };
        if rule_variables.own_address == Some(variable) {
            return Ok(false);
        }
        let test = Self::join_comparison(comparison);
        tests.join_comparisons.push((slot, variable, test));
        Ok(true)
    }

    /// The test of a field with an earlier variable for a comparison of both.
    fn join_comparison(comparison: Comparison) -> JoinTestType {
        let plain = comparison.field_offset == 0 && comparison.other_offset == 0;
        match comparison.op {
            ComparisonOp::Equal if plain => JoinTestType::Equal,
            ComparisonOp::NotEqual if plain => JoinTestType::NotEqual,
            _ => JoinTestType::Compare(comparison),
        }
    }

    /// Give each test of a pattern to the node of its path that tests the field.
    fn pattern_walk(
        &mut self,
        path: &PatternPath,
        tests: &mut PatternTests,
        rule_variables: &mut RuleVariables,
    ) -> Result<PatternWalk, LoadError> {
        let mut walk = PatternWalk {
            tests: vec![Vec::new(); path.nodes.len()],
            remaining: Vec::new(),
        };
        let nodes = std::mem::take(&mut tests.nodes);
        let mut place = |slot, test| match nodes.get(&slot) {
            Some(&node) => walk.tests[node].push(test),
            None => walk.remaining.push(test),
        };
        let constants = std::mem::take(&mut tests.constant_tests);
        let mut constants = constants.into_iter().enumerate().peekable();
        for local in std::mem::take(&mut tests.expressions) {
            while let Some((_, test)) = constants.next_if(|(index, _)| *index < local.after) {
                place(test.slot, PatternTest::Constant(test));
            }
            let mut variables: Vec<_> = tests
                .variable_slots
                .iter()
                .copied()
                .filter(|(_, variable)| {
                    let name = self.symbol_table.resolve_symbol_str(*variable);
                    name.map_or(true, |name| {
                        crate::actions::runtime_expr_reads(&local.expression, |read| {
                            read.strip_prefix("$?").unwrap_or(read) == name
                        })
                    })
                })
                .collect();
            variables.extend(local.field.map(|field| (local.slot, field)));
            place(
                local.slot,
                PatternTest::Expression(PatternExpression {
                    key: local.key,
                    condition_index: rule_variables.add_condition(local.expression)?,
                    variables,
                }),
            );
        }
        for (_, test) in constants {
            place(test.slot, PatternTest::Constant(test));
        }
        Ok(walk)
    }

    /// Normalization leaves no such conditional element in this position.
    fn unnormalized_condition(span: &Span) -> LoadError {
        Self::unsupported_pattern(
            "conditional element",
            span,
            "internal invariant violated: normalization did not rewrite this condition",
        )
    }

    /// Check that a pattern constrains a single-field slot by one field. As in
    /// CLIPS, `$?x` and `$?x&...` are not one, but `$?x|...` is.
    pub(crate) fn validate_single_field(constraints: &[Constraint]) -> Result<(), &'static str> {
        match constraints {
            [Constraint::And(parts, _)] => Self::validate_single_field(&parts[..1]),
            [Constraint::MultiVariable(..)] => Err("cannot bind a multifield variable"),
            [_] => Ok(()),
            _ => Err("requires exactly one field constraint"),
        }
    }

    /// Literal constraints must be valid even when negated or part of an OR.
    /// A predicate or return-value expression is checked when its value exists.
    fn validate_template_constraint(
        &self,
        template: &crate::templates::RegisteredTemplate,
        slot_index: usize,
        constraint: &Constraint,
    ) -> Result<(), LoadError> {
        match constraint {
            Constraint::Literal(literal) => template
                .validate_literal(slot_index, &literal.value, &self.symbol_table)
                .map_err(|reason| {
                    Self::compile_error_at(&literal.span, &format!("[CSTRNCHK1] {reason}"))
                }),
            Constraint::Not(inner, _) => {
                self.validate_template_constraint(template, slot_index, inner)
            }
            Constraint::And(parts, _) | Constraint::Or(parts, _) => {
                for part in parts {
                    self.validate_template_constraint(template, slot_index, part)?;
                }
                Ok(())
            }
            Constraint::Variable(..)
            | Constraint::MultiVariable(..)
            | Constraint::Wildcard(_)
            | Constraint::MultiWildcard(_)
            | Constraint::Predicate(..)
            | Constraint::ReturnValue(..) => Ok(()),
        }
    }

    fn sequence_field(constraint: &Constraint) -> SequenceField {
        if Self::constraint_is_multifield(constraint) {
            SequenceField::Multi
        } else {
            SequenceField::Single
        }
    }

    /// Build a sequence plan from logical constant tests. Tests that read only
    /// split-independent fields (an ordered prefix or scalar template slots)
    /// move to physical alpha selectors and filter facts before enumeration.
    fn sequence_pattern(
        segments: Vec<SequenceSegment>,
        tests: Vec<ConstantTest>,
        alpha_tests: &mut Vec<ConstantTest>,
    ) -> SequencePattern {
        let mut sequence = SequencePattern {
            segments,
            tests: Vec::new(),
        };
        for test in tests {
            match sequence.physical_test(&test) {
                Some(physical) => alpha_tests.push(physical),
                None => sequence.tests.push(test),
            }
        }
        sequence
    }

    fn are_single_fields(constraints: &[Constraint]) -> bool {
        !constraints.iter().any(Self::constraint_is_multifield)
    }

    pub(crate) fn constraint_is_multifield(constraint: &Constraint) -> bool {
        match constraint {
            Constraint::MultiVariable(_, _) | Constraint::MultiWildcard(_) => true,
            Constraint::And(parts, _) | Constraint::Or(parts, _) => {
                parts.first().is_some_and(Self::constraint_is_multifield)
            }
            Constraint::Not(inner, _) => Self::constraint_is_multifield(inner),
            Constraint::Literal(_)
            | Constraint::Variable(_, _)
            | Constraint::Wildcard(_)
            | Constraint::Predicate(_, _)
            | Constraint::ReturnValue(_, _) => false,
        }
    }

    /// Translate one field constraint, given what the pattern's path says of it.
    fn translate_field(
        &mut self,
        constraint: &Constraint,
        placement: &FieldPlacement,
        slot: SlotIndex,
        in_fixed_fields: bool,
        tests: &mut PatternTests,
        rule_variables: &mut RuleVariables,
    ) -> Result<(), LoadError> {
        tests.in_fixed_fields = in_fixed_fields;
        tests.join_key.fields.push(FieldKey::default());
        if let Some(node) = placement.node {
            tests.nodes.insert(slot, node);
        }
        let parts = match constraint {
            Constraint::And(parts, _) => parts.as_slice(),
            constraint => std::slice::from_ref(constraint),
        };
        for (index, part) in parts.iter().enumerate() {
            let test = placement.parts.get(index).unwrap_or(&PartTest::None);
            self.translate_constraint(part, index == 0, test, slot, tests, rule_variables)?;
        }
        Ok(())
    }

    /// Translate a part of a field constraint into native tests, variable slots
    /// or an expression. The first part binds its variable. `part` tells where
    /// CLIPS tests it.
    #[allow(clippy::too_many_lines)]
    fn translate_constraint(
        &mut self,
        constraint: &Constraint,
        first: bool,
        part: &PartTest,
        slot: SlotIndex,
        tests: &mut PatternTests,
        rule_variables: &mut RuleVariables,
    ) -> Result<(), LoadError> {
        let mut constant = |test_type| tests.constant_tests.push(ConstantTest { slot, test_type });
        match constraint {
            Constraint::Literal(lit) => {
                if let Some(key) = self.literal_to_atom_key(&lit.value)? {
                    constant(ConstantTestType::Equal(key));
                }
            }
            Constraint::Wildcard(_) | Constraint::MultiWildcard(_) => {
                // No test needed — matches anything
            }
            Constraint::Variable(name, _) | Constraint::MultiVariable(name, _) => {
                // Ordered sequence plans project this logical field to a
                // multifield value; template selectors already hold a full slot.
                if matches!(constraint, Constraint::MultiVariable(..)) {
                    rule_variables.multifields.insert(name.clone());
                }
                let variable = self.compile_symbol(name)?;
                let previous = tests.last_variable_slots.get(&variable).copied();
                if first {
                    tests.last_variable_slots.insert(variable, slot);
                }
                match previous {
                    // No fact holds its own address, so no field passes.
                    _ if rule_variables.own_address == Some(variable) => {
                        constant(ConstantTestType::NotEqualSlot(slot));
                    }
                    _ if tests.in_fixed_fields
                        && matches!(constraint, Constraint::MultiVariable(..)) =>
                    {
                        self.evaluate_constraint(constraint, part, slot, tests, rule_variables)?;
                    }
                    Some(previous) => constant(ConstantTestType::EqualSlot(previous)),
                    None if first => {
                        tests.seen_variable_slots.insert(variable, slot);
                        tests.variable_slots.push((slot, variable));
                        if let Some(field) = tests.join_key.fields.last_mut() {
                            field.variable = Some(variable);
                        }
                    }
                    None => self.compare_with_earlier(
                        constraint,
                        (slot, variable, JoinTestType::Equal),
                        part,
                        tests,
                        rule_variables,
                    )?,
                }
            }
            Constraint::Not(inner, span) => match inner.as_ref() {
                Constraint::Literal(lit) => {
                    // ~literal → NotEqual constant test
                    if let Some(key) = self.literal_to_atom_key(&lit.value)? {
                        constant(ConstantTestType::NotEqual(key));
                    }
                }
                Constraint::Variable(name, _) | Constraint::MultiVariable(name, _) => {
                    let variable = self.compile_symbol(name)?;
                    if rule_variables.own_address == Some(variable) {
                        // No fact holds its own address, so every field passes. As
                        // in CLIPS, the pattern still differs from one without the
                        // test and shares no join with it, which decides ties.
                        constant(ConstantTestType::EqualSlot(slot));
                    } else if tests.in_fixed_fields
                        && matches!(inner.as_ref(), Constraint::MultiVariable(..))
                    {
                        self.evaluate_constraint(constraint, part, slot, tests, rule_variables)?;
                    } else if let Some(previous_slot) =
                        tests.last_variable_slots.get(&variable).copied()
                    {
                        // `?x&~?x` on the same slot is unsatisfiable, and a distinct
                        // previously-bound slot is the normal inequality case.
                        constant(ConstantTestType::NotEqualSlot(previous_slot));
                    } else {
                        // ~?x or ~$?x against a previously-bound variable.
                        self.compare_with_earlier(
                            constraint,
                            (slot, variable, JoinTestType::NotEqual),
                            part,
                            tests,
                            rule_variables,
                        )?;
                    }
                }
                Constraint::Wildcard(_) | Constraint::MultiWildcard(_) => {
                    // ~? or ~$? — negated wildcard, effectively a no-op
                    // (matches nothing? or everything?) — treat as accept-all
                }
                Constraint::Predicate(expr, _) => {
                    let test = self.compile_match_expression(expr, PREDICATE_CONTEXT)?;
                    let test = crate::evaluator::RuntimeExpr::Call {
                        name: "not".to_owned(),
                        args: vec![test],
                        span: None,
                    };
                    Self::add_expression(test, None, part, slot, tests);
                }
                Constraint::ReturnValue(expr, _) => self.translate_return_value_constraint(
                    constraint,
                    expr,
                    ComparisonOp::NotEqual,
                    part,
                    slot,
                    tests,
                    rule_variables,
                )?,
                Constraint::Not(..) | Constraint::And(..) | Constraint::Or(..) => {
                    return Err(Self::unsupported_constraint(
                        "not",
                        span,
                        "`~` applies to one literal, variable, `:` or `=` constraint",
                    ));
                }
            },
            Constraint::And(parts, _) => {
                for conjunct in parts {
                    let part = &PartTest::None;
                    self.translate_constraint(conjunct, false, part, slot, tests, rule_variables)?;
                }
            }
            Constraint::Or(alternatives, span) => {
                self.translate_alternatives(
                    constraint,
                    alternatives,
                    span,
                    part,
                    slot,
                    tests,
                    rule_variables,
                )?;
            }
            Constraint::Predicate(expr, span) => self.translate_predicate(
                constraint,
                (expr, span),
                part,
                slot,
                tests,
                rule_variables,
            )?,
            Constraint::ReturnValue(expr, _) => self.translate_return_value_constraint(
                constraint,
                expr,
                ComparisonOp::Equal,
                part,
                slot,
                tests,
                rule_variables,
            )?,
        }
        Ok(())
    }

    /// Translate `:(...)`. CLIPS builds the same expression for `:(and A B)` as for
    /// `:A&:B` and for `:(or A B)` as for `:A|:B`, so they are the same tests here too.
    fn translate_predicate(
        &mut self,
        constraint: &Constraint,
        (expression, span): (&SExpr, &Span),
        part: &PartTest,
        slot: SlotIndex,
        tests: &mut PatternTests,
        rule_variables: &mut RuleVariables,
    ) -> Result<(), LoadError> {
        // The parts of an `and` or `or` have fewer levels than the whole.
        Self::check_expression_depth(expression, PREDICATE_CONTEXT)?;
        if let PartTest::Join(test) = part {
            let conjuncts = test.key.clone().conjuncts().len();
            let source = JoinTestSource::Constraint;
            self.translate_join_test(expression, conjuncts, source, tests, rule_variables)?;
            tests.add_key(part);
            return Ok(());
        }
        let constraints = |arguments: &[SExpr]| -> Vec<Constraint> {
            let arguments = arguments.iter();
            arguments
                .map(|argument| Constraint::Predicate(argument.clone(), argument.span()))
                .collect()
        };
        if let Some(arguments) = logical_arguments(expression, "and") {
            if tests.splits_conjunctions {
                let mut keys = match part {
                    PartTest::Pattern(key) => key.clone().conjuncts(),
                    _ => Vec::new(),
                }
                .into_iter();
                for conjunct in constraints(arguments) {
                    let part = keys.next().map_or(PartTest::None, PartTest::Pattern);
                    self.translate_constraint(
                        &conjunct,
                        false,
                        &part,
                        slot,
                        tests,
                        rule_variables,
                    )?;
                }
                return Ok(());
            }
        }
        if let Some(arguments) = logical_arguments(expression, "or") {
            return self.translate_alternatives(
                constraint,
                &constraints(arguments),
                span,
                part,
                slot,
                tests,
                rule_variables,
            );
        }
        if !self.lower_predicate_constraint(expression, slot, tests, rule_variables)? {
            let test = self.compile_match_expression(expression, PREDICATE_CONTEXT)?;
            Self::add_expression(test, None, part, slot, tests);
        }
        Ok(())
    }

    /// Translate the alternatives of a field into one test.
    #[allow(clippy::too_many_arguments)]
    fn translate_alternatives(
        &mut self,
        constraint: &Constraint,
        alternatives: &[Constraint],
        span: &Span,
        part: &PartTest,
        slot: SlotIndex,
        tests: &mut PatternTests,
        rule_variables: &mut RuleVariables,
    ) -> Result<(), LoadError> {
        if alternatives.is_empty() {
            return Err(Self::unsupported_constraint(
                "or",
                span,
                "or constraints require at least one alternative",
            ));
        }
        // Literal alternatives use the existing compact alpha test.
        let mut keys = Vec::with_capacity(alternatives.len());
        for sub in alternatives {
            let Constraint::Literal(lit) = sub else { break };
            let Some(key) = self.literal_to_atom_key(&lit.value)? else {
                break;
            };
            keys.push(key);
        }
        if keys.len() == alternatives.len() {
            tests.constant_tests.push(ConstantTest {
                slot,
                test_type: ConstantTestType::EqualAny(keys),
            });
            return Ok(());
        }

        // Preserve each alternative as a conjunction, without leaking its
        // bindings or comparisons into the other alternatives. Constant and
        // same-fact comparisons can run in alpha memory, including inside
        // not/exists and sequence plans. Every alternative is translated, so
        // each one is held to the same restrictions as a standalone constraint
        // in this position, whatever its order.
        let mut branches = Vec::with_capacity(alternatives.len());
        let mut alpha_only = true;
        for sub in alternatives {
            let mut branch = PatternTests {
                last_variable_slots: tests.last_variable_slots.clone(),
                in_fixed_fields: tests.in_fixed_fields,
                splits_conjunctions: tests.splits_conjunctions,
                ..PatternTests::default()
            };
            let part = &PartTest::None;
            self.translate_constraint(sub, false, part, slot, &mut branch, rule_variables)?;
            alpha_only &= branch.variable_slots.is_empty()
                && branch.join_comparisons.is_empty()
                && branch.join_expressions.is_empty();
            branches.push(branch.constant_tests);
        }
        let candidate = ConstantTest {
            slot,
            test_type: ConstantTestType::Any(branches),
        };
        // A field too wide for the alpha path budget is evaluated as one
        // expression instead of failing to load. Later fields can still exceed
        // the budget, so the pattern rechecks it once all of its fields are
        // translated.
        let count = ferric_rules_core::alpha::constant_test_count;
        let fits_alpha_budget = count(&tests.constant_tests)
            .saturating_add(count(std::slice::from_ref(&candidate)))
            <= MAX_ALPHA_TESTS;
        if !(alpha_only && fits_alpha_budget) {
            return self.evaluate_constraint(constraint, part, slot, tests, rule_variables);
        }
        if let PartTest::Pattern(key) = part {
            tests.alpha_disjunctions.push(AlphaDisjunction {
                index: tests.constant_tests.len(),
                slot,
                constraint: constraint.clone(),
                key: key.clone(),
            });
        }
        tests.constant_tests.push(candidate);
        Ok(())
    }

    /// Compare a field with a variable of an earlier pattern. After an
    /// expression for the same join, the comparison is evaluated like one.
    fn compare_with_earlier(
        &mut self,
        constraint: &Constraint,
        comparison: (SlotIndex, Symbol, JoinTestType),
        part: &PartTest,
        tests: &mut PatternTests,
        rule_variables: &mut RuleVariables,
    ) -> Result<(), LoadError> {
        if tests.join_expressions.is_empty() {
            tests.join_comparisons.push(comparison);
            tests.add_key(part);
            return Ok(());
        }
        self.evaluate_constraint(constraint, part, comparison.0, tests, rule_variables)
    }

    /// Leave a part of a field constraint to the evaluator.
    fn evaluate_constraint(
        &mut self,
        constraint: &Constraint,
        part: &PartTest,
        slot: SlotIndex,
        tests: &mut PatternTests,
        rule_variables: &mut RuleVariables,
    ) -> Result<(), LoadError> {
        let (name, field) = if matches!(part, PartTest::Pattern(_)) {
            let field = self.compile_symbol(FIELD_VARIABLE)?;
            (FIELD_VARIABLE.to_owned(), Some(field))
        } else {
            let name = self.ensure_slot_runtime_variable(slot, tests, rule_variables)?;
            (name, None)
        };
        let test = self.constraint_runtime_expr(constraint, &name, tests.in_fixed_fields)?;
        Self::add_expression(test, field, part, slot, tests);
        Ok(())
    }

    fn add_expression(
        expression: crate::evaluator::RuntimeExpr,
        field: Option<Symbol>,
        part: &PartTest,
        slot: SlotIndex,
        tests: &mut PatternTests,
    ) {
        match part {
            PartTest::Pattern(key) => tests.expressions.push(LocalExpression {
                after: tests.constant_tests.len(),
                slot,
                key: key.clone(),
                expression,
                field,
            }),
            PartTest::Join(_) | PartTest::None => {
                tests.join_expressions.push(expression);
                tests.add_key(part);
            }
        }
    }

    /// Translate `=(expr)`, or `~=(expr)` when `op` is `NotEqual`. `constraint`
    /// is the whole term.
    #[allow(clippy::too_many_arguments)]
    fn translate_return_value_constraint(
        &mut self,
        constraint: &Constraint,
        expr: &SExpr,
        op: ComparisonOp,
        part: &PartTest,
        slot: SlotIndex,
        tests: &mut PatternTests,
        rule_variables: &mut RuleVariables,
    ) -> Result<(), LoadError> {
        if let Some(operand) = Self::comparison_operand(expr) {
            let comparison = |other| Comparison::new(op, 0, other);
            if self.lower_field_comparison(slot, comparison, operand, tests, rule_variables)? {
                tests.add_key(part);
                return Ok(());
            }
        }
        self.evaluate_constraint(constraint, part, slot, tests, rule_variables)
    }

    fn check_expression_depth(expression: &SExpr, context: &str) -> Result<(), LoadError> {
        crate::evaluator::validate_expression_depth(expression).map_err(|error| {
            Self::compile_error_at(&expression.span(), &format!("{context}: {error}"))
        })
    }

    /// LHS expressions share the typed procedural grammar used by RHS expressions.
    /// Evaluation still uses the match-time context, which forbids engine effects.
    fn compile_match_expression(
        &mut self,
        expression: &SExpr,
        context: &str,
    ) -> Result<crate::evaluator::RuntimeExpr, LoadError> {
        let module = self.module_registry.current_module();
        let expression_ast = self
            .interpret_expression(expression, module)
            .map_err(LoadError::Interpret)?;
        crate::evaluator::from_action_expr(&expression_ast, &mut self.symbol_table, &self.config)
            .map_err(|error| {
                Self::compile_error_at(&expression.span(), &format!("{context}: {error}"))
            })
    }

    /// Decide the alpha budget once the whole pattern is translated: while its
    /// constant tests exceed `MAX_ALPHA_TESTS`, the widest alpha disjunctions
    /// become expressions. An alpha-only disjunction binds nothing, so the swap
    /// leaves the pattern's bindings unchanged.
    fn fit_alpha_disjunctions(&mut self, tests: &mut PatternTests) -> Result<(), LoadError> {
        use ferric_rules_core::alpha::constant_test_count;
        use std::cmp::Reverse;
        // Sequence plans split these tests between alpha selectors and
        // sequence tests without changing the total, and the field-count
        // test is added later and not counted, so this total is the budget.
        let mut count = constant_test_count(&tests.constant_tests);
        if count <= MAX_ALPHA_TESTS {
            return Ok(());
        }
        let size = |disjunction: &AlphaDisjunction| {
            constant_test_count(std::slice::from_ref(
                &tests.constant_tests[disjunction.index],
            ))
        };
        let mut disjunctions = std::mem::take(&mut tests.alpha_disjunctions);
        disjunctions.sort_by_cached_key(|disjunction| Reverse(size(disjunction)));
        let mut fallbacks = Vec::new();
        for disjunction in disjunctions {
            if count <= MAX_ALPHA_TESTS {
                break;
            }
            // The expression takes the place of the test.
            count = count.saturating_sub(size(&disjunction)) + 1;
            fallbacks.push(disjunction);
        }
        // Remove from the back so the recorded positions stay valid.
        fallbacks.sort_by_key(|disjunction| Reverse(disjunction.index));
        for disjunction in fallbacks {
            let AlphaDisjunction {
                index,
                slot,
                constraint,
                key,
            } = disjunction;
            tests.constant_tests.remove(index);
            let field = self.compile_symbol(FIELD_VARIABLE)?;
            // No alpha test compares one value of a multifield with a `$?` variable.
            let expression = self.constraint_runtime_expr(&constraint, FIELD_VARIABLE, false)?;
            let before = tests.expressions.partition_point(|it| it.after <= index);
            for later in &mut tests.expressions[before..] {
                later.after -= 1;
            }
            tests.expressions.insert(
                before,
                LocalExpression {
                    after: index,
                    slot,
                    key,
                    expression,
                    field: Some(field),
                },
            );
        }
        Ok(())
    }

    /// A connected constraint is a Boolean expression over one field. Variables
    /// within alternatives reference existing bindings; only the leading binding
    /// (outside the disjunction) introduces a variable.
    fn constraint_runtime_expr(
        &mut self,
        constraint: &Constraint,
        slot_var: &str,
        in_fixed_fields: bool,
    ) -> Result<crate::evaluator::RuntimeExpr, LoadError> {
        use crate::evaluator::RuntimeExpr;
        let call = |name: &str, args| RuntimeExpr::Call {
            name: name.to_owned(),
            args,
            span: None,
        };
        let field = || RuntimeExpr::BoundVar {
            name: slot_var.to_owned(),
            span: None,
        };
        Ok(match constraint {
            Constraint::Literal(literal) => {
                let value = crate::evaluator::from_action_expr(
                    &ActionExpr::Literal(literal.clone()),
                    &mut self.symbol_table,
                    &self.config,
                )
                .map_err(|error| LoadError::Compile(format!("field constraint: {error}")))?;
                call("eq", vec![field(), value])
            }
            Constraint::Variable(name, _) | Constraint::MultiVariable(name, _) => {
                let variable = RuntimeExpr::BoundVar {
                    name: name.clone(),
                    span: None,
                };
                let as_multifield =
                    in_fixed_fields && matches!(constraint, Constraint::MultiVariable(..));
                let field = if as_multifield {
                    call("create$", vec![field()])
                } else {
                    field()
                };
                call("eq", vec![field, variable])
            }
            Constraint::Wildcard(_) | Constraint::MultiWildcard(_) => {
                RuntimeExpr::Literal(Value::Symbol(self.compile_symbol("TRUE")?))
            }
            Constraint::Not(inner, _) => {
                let inner = self.constraint_runtime_expr(inner, slot_var, in_fixed_fields)?;
                call("not", vec![inner])
            }
            Constraint::And(parts, _) | Constraint::Or(parts, _) => {
                let args = parts
                    .iter()
                    .map(|part| self.constraint_runtime_expr(part, slot_var, in_fixed_fields))
                    .collect::<Result<Vec<_>, _>>()?;
                call(
                    if matches!(constraint, Constraint::And(..)) {
                        "and"
                    } else {
                        "or"
                    },
                    args,
                )
            }
            Constraint::Predicate(expr, _) | Constraint::ReturnValue(expr, _) => {
                let value = self.compile_match_expression(expr, "field constraint")?;
                if matches!(constraint, Constraint::ReturnValue(..)) {
                    call("eq", vec![field(), value])
                } else {
                    value
                }
            }
        })
    }

    /// Compile `(op left right)` to one native test if it reads the constrained
    /// field and native tests give the result of the call. Any other call is
    /// left to the expression evaluator.
    fn lower_predicate_constraint(
        &mut self,
        expr: &SExpr,
        slot: SlotIndex,
        tests: &mut PatternTests,
        rule_variables: &RuleVariables,
    ) -> Result<bool, LoadError> {
        let Some((op, left, right)) = Self::native_comparison(expr) else {
            return Ok(false);
        };
        if let (ComparisonOperand::Literal(_), ComparisonOperand::Variable { name, .. })
        | (ComparisonOperand::Variable { name, .. }, ComparisonOperand::Literal(_)) =
            (&left, &right)
        {
            if rule_variables.multifields.contains(name) {
                return Ok(false);
            }
        }
        let own = &tests.last_variable_slots;
        if let Some(offset) = self.field_offset(&left, slot, own)? {
            let comparison = |other| Comparison::new(op, offset, other);
            return self.lower_field_comparison(slot, comparison, right, tests, rule_variables);
        }
        if let Some(offset) = self.field_offset(&right, slot, own)? {
            let comparison = |other| Comparison::exchanged(op, offset, other);
            return self.lower_field_comparison(slot, comparison, left, tests, rule_variables);
        }
        Ok(false)
    }

    /// The operands of a call if native tests give its result.
    fn native_comparison(
        expression: &SExpr,
    ) -> Option<(ComparisonOp, ComparisonOperand, ComparisonOperand)> {
        let [function, left, right] = expression.as_list()? else {
            return None;
        };
        Some((
            Self::comparison_op(function.as_symbol()?)?,
            Self::comparison_operand(left)?,
            Self::comparison_operand(right)?,
        ))
    }

    /// Compile the comparison of the field at `slot` with `other`, for whose offset
    /// `comparison` gives it. Returns false if no native test gives its result.
    fn lower_field_comparison(
        &mut self,
        slot: SlotIndex,
        comparison: impl FnOnce(i64) -> Comparison,
        other: ComparisonOperand,
        tests: &mut PatternTests,
        rule_variables: &RuleVariables,
    ) -> Result<bool, LoadError> {
        let (name, other_offset) = match other {
            ComparisonOperand::Literal(literal) => {
                let Some(key) = self.literal_to_atom_key(&literal)? else {
                    return Ok(false);
                };
                let comparison = comparison(0);
                let test_type = match comparison.op {
                    ComparisonOp::Equal if comparison.field_offset == 0 => {
                        ConstantTestType::Equal(key)
                    }
                    ComparisonOp::NotEqual if comparison.field_offset == 0 => {
                        ConstantTestType::NotEqual(key)
                    }
                    _ => ConstantTestType::Compare(comparison, key),
                };
                tests.constant_tests.push(ConstantTest { slot, test_type });
                return Ok(true);
            }
            ComparisonOperand::Variable { name, offset } => (name, offset),
        };
        let symbol = self.compile_symbol(&name)?;
        if rule_variables.own_address == Some(symbol) {
            return Ok(false);
        }
        let comparison = comparison(other_offset);
        let test = Self::join_comparison(comparison);
        if let Some(other_slot) = tests.last_variable_slots.get(&symbol).copied() {
            let test_type = match test {
                JoinTestType::Equal => ConstantTestType::EqualSlot(other_slot),
                JoinTestType::NotEqual => ConstantTestType::NotEqualSlot(other_slot),
                JoinTestType::Compare(_) => ConstantTestType::CompareSlot(comparison, other_slot),
            };
            tests.constant_tests.push(ConstantTest { slot, test_type });
        } else if !tests.join_expressions.is_empty() {
            // It takes its turn after the expressions of the same join.
            return Ok(false);
        } else {
            tests.join_comparisons.push((slot, symbol, test));
        }
        Ok(true)
    }

    /// The offset of an operand that reads the constrained field itself.
    fn field_offset(
        &mut self,
        operand: &ComparisonOperand,
        slot: SlotIndex,
        own_variables: &HashMap<Symbol, SlotIndex>,
    ) -> Result<Option<i64>, LoadError> {
        let ComparisonOperand::Variable { name, offset } = operand else {
            return Ok(None);
        };
        let symbol = self.compile_symbol(name)?;
        Ok((own_variables.get(&symbol) == Some(&slot)).then_some(*offset))
    }

    /// The functions that a native test can replace. `=` is lexed as a
    /// connective and always evaluated as a call.
    fn comparison_op(name: &str) -> Option<ComparisonOp> {
        Some(match name {
            "eq" => ComparisonOp::Equal,
            "neq" => ComparisonOp::NotEqual,
            "<>" | "!=" => ComparisonOp::NumericNotEqual,
            ">" => ComparisonOp::GreaterThan,
            "<" => ComparisonOp::LessThan,
            ">=" => ComparisonOp::GreaterOrEqual,
            "<=" => ComparisonOp::LessOrEqual,
            _ => return None,
        })
    }

    /// Read an operand that needs no evaluator: a literal, a variable, or one
    /// addition or subtraction of an INTEGER literal, to a variable or to
    /// another literal. Longer sums stay calls, because folding their literals
    /// would change how FLOATs round. So do those with a literal below 0, since the
    /// sign of the offset tells an error which function it was.
    fn comparison_operand(expr: &SExpr) -> Option<ComparisonOperand> {
        if let Some(atom) = expr.as_atom() {
            return Some(match atom {
                Atom::Integer(value) => ComparisonOperand::Literal(LiteralKind::Integer(*value)),
                Atom::Float(value) => ComparisonOperand::Literal(LiteralKind::Float(*value)),
                Atom::String(value) => {
                    ComparisonOperand::Literal(LiteralKind::String(value.clone()))
                }
                Atom::Symbol(value) => {
                    ComparisonOperand::Literal(LiteralKind::Symbol(value.clone()))
                }
                Atom::InstanceName(value) => {
                    ComparisonOperand::Literal(LiteralKind::InstanceName(value.clone()))
                }
                Atom::SingleVar(name) | Atom::MultiVar(name) => ComparisonOperand::Variable {
                    name: name.clone(),
                    offset: 0,
                },
                Atom::GlobalVar(_) | Atom::MultiGlobalVar(_) | Atom::Connective(_) => return None,
            });
        }
        let [function, first, second] = expr.as_list()? else {
            return None;
        };
        let (name, offset) = match (function.as_symbol()?, first.as_atom()?, second.as_atom()?) {
            ("+", Atom::SingleVar(name), Atom::Integer(value))
            | ("+", Atom::Integer(value), Atom::SingleVar(name))
                if *value > 0 =>
            {
                (name, *value)
            }
            ("-", Atom::SingleVar(name), Atom::Integer(value)) if *value > 0 => (name, -value),
            (function @ ("+" | "-"), Atom::Integer(first), Atom::Integer(second)) => {
                let value = if function == "+" {
                    first.checked_add(*second)
                } else {
                    first.checked_sub(*second)
                }?;
                return Some(ComparisonOperand::Literal(LiteralKind::Integer(value)));
            }
            _ => return None,
        };
        Some(ComparisonOperand::Variable {
            name: name.clone(),
            offset,
        })
    }

    fn ensure_slot_runtime_variable(
        &mut self,
        slot: SlotIndex,
        tests: &mut PatternTests,
        rule_variables: &mut RuleVariables,
    ) -> Result<String, LoadError> {
        if let Some(existing) = tests.slot_runtime_vars.get(&slot) {
            return Ok(existing.clone());
        }

        loop {
            let candidate = match slot {
                SlotIndex::Ordered(index) => {
                    format!("__ferric_slot_ord_{index}_{}", rule_variables.next_internal)
                }
                SlotIndex::Template(index) => {
                    format!("__ferric_slot_tpl_{index}_{}", rule_variables.next_internal)
                }
            };
            rule_variables.next_internal += 1;

            let sym = self.compile_symbol(&candidate)?;
            if tests.seen_variable_slots.contains_key(&sym) {
                continue;
            }

            tests.seen_variable_slots.insert(sym, slot);
            tests.variable_slots.push((slot, sym));
            tests.slot_runtime_vars.insert(slot, candidate.clone());
            return Ok(candidate);
        }
    }

    pub(crate) fn literal_to_atom_key(
        &mut self,
        literal: &LiteralKind,
    ) -> Result<Option<AtomKey>, LoadError> {
        match literal {
            LiteralKind::Integer(n) => Ok(Some(AtomKey::Integer(*n))),
            LiteralKind::Float(f) => Ok(Some(AtomKey::FloatBits(f.to_bits()))),
            LiteralKind::Symbol(s) => {
                let sym = self.compile_symbol(s)?;
                Ok(Some(AtomKey::Symbol(sym)))
            }
            LiteralKind::InstanceName(s) => {
                let sym = self.compile_symbol(s)?;
                Ok(Some(AtomKey::InstanceName(InstanceName::from_symbol(sym))))
            }
            LiteralKind::String(s) => {
                let fs = self.compile_string(s)?;
                Ok(Some(AtomKey::String(fs)))
            }
        }
    }

    fn compile_encoding_error(error: impl std::fmt::Display) -> LoadError {
        LoadError::Compile(format!("encoding error: {error}"))
    }

    pub(crate) fn compile_symbol(&mut self, symbol: &str) -> Result<Symbol, LoadError> {
        self.symbol_table
            .intern_symbol(symbol, self.config.string_encoding)
            .map_err(Self::compile_encoding_error)
    }

    fn compile_string(&self, value: &str) -> Result<FerricString, LoadError> {
        FerricString::new(value, self.config.string_encoding).map_err(Self::compile_encoding_error)
    }

    fn construct_conflict_error(
        new_construct: &str,
        existing_construct: &str,
        name: &str,
        span: &ferric_rules_parser::Span,
    ) -> LoadError {
        LoadError::Compile(format!(
            "cannot define {new_construct} `{name}`: a {existing_construct} with the same name already exists at line {}, column {}",
            span.start.line, span.start.column
        ))
    }

    fn warn_with_detail(
        result: &mut LoadResult,
        line: u32,
        message: &str,
        detail: &dyn std::fmt::Display,
    ) {
        result
            .warnings
            .push(format!("{message} at line {line}: {detail}"));
    }

    pub(crate) fn compile_error_at(span: &ferric_rules_parser::Span, detail: &str) -> LoadError {
        LoadError::Compile(format!(
            "{detail} at line {}, column {}",
            span.start.line, span.start.column
        ))
    }

    fn unsupported_pattern(
        kind: &str,
        span: &ferric_rules_parser::Span,
        detail: &str,
    ) -> LoadError {
        Self::unsupported_compile_form("pattern", kind, span, detail)
    }

    fn unsupported_constraint(
        kind: &str,
        span: &ferric_rules_parser::Span,
        detail: &str,
    ) -> LoadError {
        Self::unsupported_compile_form("constraint", kind, span, detail)
    }

    fn unsupported_compile_form(
        category: &str,
        kind: &str,
        span: &ferric_rules_parser::Span,
        detail: &str,
    ) -> LoadError {
        LoadError::Compile(format!(
            "unsupported {category} form `{kind}` at line {}, column {}: {detail}",
            span.start.line, span.start.column
        ))
    }
}

// ============================================================================
// Pattern Validation
// ============================================================================

/// Validate source conditional elements before normalization and Rete compilation.
///
/// `not`, `exists`, and `forall` each consume one nesting level, but two of
/// three directly nested `not`s cancel, as in CLIPS. Grouping CEs and
/// fact-address assignments are transparent. An error is located at the source
/// construct that exceeds the limit, before lowering loses spans.
fn validate_rule_patterns(
    patterns: &[Pattern],
    max_nesting_depth: usize,
) -> Vec<ferric_rules_core::PatternValidationError> {
    let mut errors = Vec::new();
    for pattern in patterns {
        validate_pattern_recursive(pattern, 0, max_nesting_depth, &mut errors);
    }
    errors
}

fn validate_pattern_recursive(
    pattern: &Pattern,
    depth: usize,
    max_depth: usize,
    errors: &mut Vec<ferric_rules_core::PatternValidationError>,
) {
    let pattern = without_cancelled_negations(pattern);
    let quantified = matches!(
        pattern,
        Pattern::Not(..) | Pattern::Exists(..) | Pattern::Forall(..)
    );
    let child_depth = depth + usize::from(quantified);
    if quantified && child_depth > max_depth {
        push_nesting_depth_error(
            errors,
            pattern_source_span(pattern),
            child_depth,
            max_depth,
            ferric_rules_core::ValidationStage::ReteCompilation,
        );
    }
    match pattern {
        Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => {
            validate_pattern_recursive(inner, child_depth, max_depth, errors);
        }
        Pattern::Exists(children, _)
        | Pattern::Forall(children, _)
        | Pattern::And(children, _)
        | Pattern::Logical(children, _)
        | Pattern::Or(children, _) => {
            for child in children {
                validate_pattern_recursive(child, child_depth, max_depth, errors);
            }
        }
        Pattern::Ordered(..) | Pattern::Template(..) | Pattern::Test(..) => {}
    }
}

/// `(not (not (not X)))` is `(not X)`.
fn without_cancelled_negations(mut pattern: &Pattern) -> &Pattern {
    while let Pattern::Not(second, _) = pattern {
        let Pattern::Not(third, _) = second.as_ref() else {
            break;
        };
        if !matches!(third.as_ref(), Pattern::Not(..)) {
            break;
        }
        pattern = third;
    }
    pattern
}

fn pattern_source_span(pattern: &Pattern) -> &ferric_rules_parser::Span {
    match pattern {
        Pattern::Ordered(pattern) => &pattern.span,
        Pattern::Template(pattern) => &pattern.span,
        Pattern::Assigned { span, .. }
        | Pattern::Not(_, span)
        | Pattern::Exists(_, span)
        | Pattern::Forall(_, span)
        | Pattern::Test(_, span)
        | Pattern::And(_, span)
        | Pattern::Or(_, span)
        | Pattern::Logical(_, span) => span,
    }
}

fn push_nesting_depth_error(
    errors: &mut Vec<ferric_rules_core::PatternValidationError>,
    span: &ferric_rules_parser::Span,
    depth: usize,
    max: usize,
    stage: ferric_rules_core::ValidationStage,
) {
    let error = ferric_rules_core::PatternValidationError::new(
        ferric_rules_core::PatternViolation::NestingTooDeep { depth, max },
        Some(span_to_source_location(span)),
        stage,
    );
    errors.push(error);
}

/// Convert a parser `Span` to a core `SourceLocation`.
fn span_to_source_location(span: &ferric_rules_parser::Span) -> ferric_rules_core::SourceLocation {
    ferric_rules_core::SourceLocation::new(
        span.start.line,
        span.start.column,
        span.end.line,
        span.end.column,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::test_helpers::{
        find_facts_by_relation, load_err, load_ok, new_utf8_engine, run_to_completion,
    };
    use ferric_rules_core::{Fact, Value};

    #[test]
    fn template_resolution_preserves_visibility_diagnostics_and_local_preference() {
        let mut engine = Engine::with_rules(
            "(defmodule Z (export ?ALL)) (deftemplate Z::item (slot z))
             (defmodule A (export ?ALL)) (deftemplate A::item (slot a))
             (defmodule BOTH)
             (defmodule ONE (import A ?ALL))
             (defmodule NONE)",
        )
        .unwrap();
        // Source cannot declare these imports, which conflict (CSTRCPSR3).
        let imports = |names: &[&str]| {
            names
                .iter()
                .map(|name| ferric_rules_parser::ImportSpec {
                    module_name: (*name).to_owned(),
                    spec: ferric_rules_parser::ModuleSpec::All,
                    span: test_span(1, 1),
                })
                .collect()
        };
        engine
            .module_registry
            .register("BOTH", vec![], imports(&["Z", "A"]));
        let a = engine.module_registry.get_by_name("A").unwrap();
        let both = engine.module_registry.get_by_name("BOTH").unwrap();
        let one = engine.module_registry.get_by_name("ONE").unwrap();
        let none = engine.module_registry.get_by_name("NONE").unwrap();
        let a_item = engine.resolve_template_reference("item", a).unwrap();
        assert_eq!(engine.resolve_template_reference("item", one), Ok(a_item));
        assert_eq!(
            engine.resolve_template_reference("A::item", both),
            Ok(a_item)
        );
        assert_eq!(
            engine.resolve_template_reference("item", both).unwrap_err(),
            "template `item` is ambiguous from module `BOTH` (matches modules: A, Z)"
        );
        assert_eq!(
            engine.resolve_template_reference("item", none).unwrap_err(),
            "template `item` is not visible from module `NONE`"
        );
        assert_eq!(
            engine
                .resolve_template_reference("A::item", none)
                .unwrap_err(),
            "template `A::item` is not visible from module `NONE`"
        );
        for name in [
            "missing",
            "MISSING::item",
            "A::missing",
            "A::",
            "::item",
            "A::B::item",
        ] {
            assert_eq!(
                engine.resolve_template_reference(name, both).unwrap_err(),
                format!("unknown template `{name}`")
            );
        }
        engine
            .module_registry
            .register("NONE", vec![], imports(&["A"]));
        assert_eq!(engine.resolve_template_reference("item", none), Ok(a_item));
        engine.module_registry.register("NONE", vec![], vec![]);
        assert_eq!(
            engine.resolve_template_reference("item", none).unwrap_err(),
            "template `item` is not visible from module `NONE`"
        );
        engine.module_registry.register("BOTH", vec![], vec![]);
        engine
            .load_str("(deftemplate BOTH::item (slot local))")
            .unwrap();
        let local = engine.resolve_template_reference("item", both).unwrap();
        assert_ne!(local, a_item);
        engine
            .load_str("(deftemplate BOTH::item (slot replacement))")
            .unwrap();
        assert_eq!(engine.resolve_template_reference("item", both), Ok(local));
        engine.reset().unwrap();
        assert_eq!(engine.resolve_template_reference("item", both), Ok(local));
        engine.clear();
        let main = engine.module_registry.main_module_id();
        assert!(engine.resolve_template_reference("item", main).is_err());
        engine.load_str("(deftemplate item (slot fresh))").unwrap();
        assert!(engine.resolve_template_reference("item", main).is_ok());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn restored_template_resolution_rebuilds_candidates_in_every_format() {
        use crate::serialization::SerializationFormat;
        let engine = Engine::with_rules(
            "(defmodule A (export ?ALL)) (deftemplate A::item (slot a))
             (defmodule B (export ?ALL)) (deftemplate B::item (slot b))
             (defmodule USER (import A ?ALL)) (defmodule APP)",
        )
        .unwrap();
        for &format in SerializationFormat::ALL {
            let mut restored =
                Engine::deserialize(&engine.serialize(format).unwrap(), format).unwrap();
            for module in ["A", "B", "USER", "APP", "MAIN"] {
                let module = restored.module_registry.get_by_name(module).unwrap();
                for name in ["item", "A::item", "B::item", "missing"] {
                    assert_eq!(
                        restored.resolve_template_reference(name, module),
                        engine.resolve_template_reference(name, module)
                    );
                }
            }
            restored
                .load_str("(deftemplate APP::item (slot c))")
                .unwrap();
            let app = restored.module_registry.get_by_name("APP").unwrap();
            assert!(restored.resolve_template_reference("item", app).is_ok());
        }
    }

    fn test_span(line: u32, column: u32) -> ferric_rules_parser::Span {
        let pos = ferric_rules_parser::Position {
            offset: 0,
            line,
            column,
        };
        ferric_rules_parser::Span::new(pos, pos, FileId(0))
    }

    fn parser_depth_nested_list_source(depth: usize) -> String {
        let mut source = String::with_capacity(depth.saturating_mul(2).saturating_add(1));
        source.extend(std::iter::repeat('(').take(depth));
        source.push('x');
        source.extend(std::iter::repeat(')').take(depth));
        source
    }

    fn parser_depth_action_rule(action_depth: usize) -> String {
        let mut source = String::from("(defrule depth-action (trigger) => ");
        for _ in 0..action_depth {
            source.push_str("(+ 1 ");
        }
        source.push('1');
        source.extend(std::iter::repeat(')').take(action_depth));
        source.push(')');
        source
    }

    fn parser_depth_conditional_rule(not_depth: usize) -> String {
        let mut source = String::from("(defrule depth-ce ");
        for _ in 0..not_depth {
            source.push_str("(not ");
        }
        source.push_str("(leaf)");
        source.extend(std::iter::repeat(')').take(not_depth));
        source.push_str(" => (assert (ok)))");
        source
    }

    #[test]
    fn action_translation_accepts_its_bound_and_rejects_deeper_parser_valid_input() {
        let action_depth = 15;
        let mut engine = new_utf8_engine();

        let result = engine.load_str(&parser_depth_action_rule(action_depth));

        assert!(
            result.is_ok(),
            "an action within the translation bound must load: {result:?}"
        );
        assert_eq!(engine.rules().len(), 1);
        let errors = engine
            .load_str(&parser_depth_action_rule(
                ferric_rules_parser::MAX_SEXPR_NESTING_DEPTH - 1,
            ))
            .unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.to_string().contains("expression nesting limit")));
        // Failed replacement preserves the earlier, executable rule.
        engine.assert_ordered("trigger", ()).unwrap();
        assert_eq!(
            engine.run(crate::RunLimit::Unlimited).unwrap().rules_fired,
            1
        );
    }

    /// An `and` or `or` in a condition can become several tests, but its levels count
    /// all the same.
    #[test]
    fn conditions_have_one_limit_on_their_levels_however_they_are_translated() {
        let nested = |levels: usize, functions: &[&str], test: &str| {
            let functions = functions.iter().cycle().take(levels);
            functions.fold(test.to_owned(), |inner, function| {
                format!("({function} {test} {inner})")
            })
        };
        let cases: [(&str, &[&str], &str); 7] = [
            ("(a ?x&:TEST)", &["or"], "(neq ?x 1)"),
            ("(a ?x&:TEST)", &["and"], "(neq ?x 1)"),
            ("(not (a ?x&:TEST))", &["and", "or"], "(evenp ?x)"),
            ("(l ?z) (a ?x&:TEST)", &["and"], "(> ?x ?z)"),
            ("(l ?z) (a ?x&:TEST)", &["or", "and"], "(> ?x ?z)"),
            ("(l ?z) (a ?x) (test TEST)", &["and"], "(> ?x ?z)"),
            ("(l ?z) (a ?x) (test TEST)", &["or"], "(> ?x ?z)"),
        ];
        for (condition, functions, test) in cases {
            for (levels, loads) in [(14, true), (15, false), (31, false)] {
                let mut engine = new_utf8_engine();
                let condition = condition.replace("TEST", &nested(levels, functions, test));
                let result = engine.load_str(&format!("(defrule r {condition} =>)"));
                assert_eq!(result.is_ok(), loads, "{condition}: {result:?}");
                if let Err(errors) = result {
                    let message = errors[0].to_string();
                    assert!(
                        message.contains("nesting limit exceeded (limit 16)"),
                        "{message}"
                    );
                }
            }
        }
    }

    #[test]
    fn parser_depth_rejects_maximum_plus_one_actions_and_conditional_elements() {
        let rejected_action =
            parser_depth_action_rule(ferric_rules_parser::MAX_SEXPR_NESTING_DEPTH);
        let rejected_ce =
            parser_depth_conditional_rule(ferric_rules_parser::MAX_SEXPR_NESTING_DEPTH);

        for source in [rejected_action, rejected_ce] {
            let mut engine = new_utf8_engine();
            let errors = engine
                .load_str(&source)
                .expect_err("maximum plus one must be rejected");
            assert_eq!(errors.len(), 1, "diagnostics must remain bounded");
            assert!(matches!(
                &errors[0],
                LoadError::Parse(error)
                    if error.kind == ferric_rules_parser::ParseErrorKind::NestingDepthExceeded
                        && error.message
                            == format!(
                                "S-expression nesting depth {} exceeds maximum of {}",
                                ferric_rules_parser::MAX_SEXPR_NESTING_DEPTH + 1,
                                ferric_rules_parser::MAX_SEXPR_NESTING_DEPTH
                            )
            ));
        }
    }

    #[test]
    fn parser_depth_extreme_is_bounded_in_small_stack_subprocess() {
        const CHILD_ENV: &str = "FERRIC_ROBUST_001_RUNTIME_SMALL_STACK_CHILD";
        const TEST_NAME: &str =
            "loader::tests::parser_depth_extreme_is_bounded_in_small_stack_subprocess";

        if std::env::var_os(CHILD_ENV).is_some() {
            std::thread::Builder::new()
                .name("fr-robust-001-runtime-stack".to_string())
                .stack_size(64 * 1024)
                .spawn(|| {
                    let mut engine = new_utf8_engine();
                    let errors = engine
                        .load_str(&parser_depth_nested_list_source(50_000))
                        .expect_err("extreme nesting must be rejected");
                    assert_eq!(errors.len(), 1);
                    assert!(matches!(
                        &errors[0],
                        LoadError::Parse(error)
                            if error.kind
                                == ferric_rules_parser::ParseErrorKind::NestingDepthExceeded
                    ));
                })
                .expect("small-stack runtime thread must start")
                .join()
                .expect("small-stack runtime load must not panic");
            return;
        }

        let status =
            std::process::Command::new(std::env::current_exe().expect("current test executable"))
                .args(["--exact", TEST_NAME, "--nocapture"])
                .env(CHILD_ENV, "1")
                .status()
                .expect("isolated runtime test subprocess must start");

        assert!(
            status.success(),
            "extreme runtime input must not abort the isolated subprocess: {status}"
        );
    }

    #[test]
    fn load_empty_string_returns_empty_result() {
        let mut engine = new_utf8_engine();
        let result = load_ok(&mut engine, "");
        assert!(result.asserted_facts.is_empty());
        assert!(result.rules.is_empty());
        assert!(result.warnings.is_empty());
    }

    #[test]
    fn load_single_assert_form() {
        let mut engine = new_utf8_engine();
        let result = load_ok(&mut engine, "(assert (person John 30))");

        assert_eq!(result.asserted_facts.len(), 1);
        assert!(result.rules.is_empty());

        // Verify the fact was actually asserted
        let fact_id = result.asserted_facts[0];
        let fact = engine.get_fact(fact_id).unwrap().unwrap();
        if let Fact::Ordered(ordered) = fact {
            assert_eq!(ordered.fields.len(), 2);
        } else {
            panic!("expected ordered fact");
        }
    }

    #[test]
    fn load_multiple_assert_forms() {
        let mut engine = new_utf8_engine();
        let source = r"
            (assert (person Alice 25))
            (assert (person Bob 30))
            (assert (person Carol 35))
        ";
        let result = load_ok(&mut engine, source);

        assert_eq!(result.asserted_facts.len(), 3);
        assert!(result.rules.is_empty());
    }

    #[test]
    fn load_assert_with_multiple_facts() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(assert (person Alice) (person Bob))")
            .unwrap();

        assert_eq!(result.asserted_facts.len(), 2);
    }

    #[test]
    fn load_assert_with_various_value_types() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str(r#"(assert (data 42 3.14 "hello" world))"#)
            .unwrap();

        assert_eq!(result.asserted_facts.len(), 1);

        let fact_id = result.asserted_facts[0];
        let fact = engine.get_fact(fact_id).unwrap().unwrap();
        if let Fact::Ordered(ordered) = fact {
            assert_eq!(ordered.fields.len(), 4);
            assert!(matches!(ordered.fields[0], Value::Integer(42)));
            #[allow(clippy::approx_constant)]
            {
                assert!(matches!(ordered.fields[1], Value::Float(f) if (f - 3.14).abs() < 0.001));
            }
            assert!(matches!(&ordered.fields[2], Value::String(s) if s.as_str() == "hello"));
            assert!(matches!(&ordered.fields[3], Value::Symbol(_)));
        } else {
            panic!("expected ordered fact");
        }
    }

    #[test]
    fn load_simple_defrule() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defrule test (person ?x) => (printout t ?x crlf))")
            .unwrap();

        assert!(result.asserted_facts.is_empty());
        assert_eq!(result.rules.len(), 1);

        let rule = &result.rules[0];
        assert_eq!(rule.name, "test");
        assert_eq!(rule.patterns.len(), 1);
        assert_eq!(rule.actions.len(), 1);
    }

    #[test]
    fn load_rule_with_test_pattern_compiles_successfully() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defrule t (value ?x) (test (> ?x 0)) => (assert (ok)))")
            .unwrap();
        assert_eq!(result.rules.len(), 1);
    }

    #[test]
    fn load_empty_lhs_rule_compiles_with_implicit_initial_fact() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defrule empty-rule => (assert (fired)))")
            .unwrap();
        assert_eq!(result.rules.len(), 1);
    }

    #[test]
    fn load_test_only_rule_compiles_with_implicit_initial_fact() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defrule test-only (test (> 5 3)) => (assert (ok)))")
            .unwrap();
        assert_eq!(result.rules.len(), 1);
    }

    #[test]
    fn empty_lhs_rule_fires_after_reset() {
        let mut engine = new_utf8_engine();
        engine
            .load_str("(defrule empty-rule => (assert (fired)))")
            .unwrap();
        engine.reset().unwrap();
        let result = engine.run(crate::execution::RunLimit::Unlimited).unwrap();
        assert!(
            result.rules_fired > 0,
            "empty-LHS rule should fire after reset, fired: {}",
            result.rules_fired
        );
    }

    #[test]
    fn load_rule_with_toplevel_and_ce_compiles() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defrule test (and (data ?x) (info ?y)) => (assert (combined ?x ?y)))")
            .unwrap();
        assert_eq!(result.rules.len(), 1);
    }

    #[test]
    fn load_rule_with_and_containing_test_compiles() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defrule test (and (value ?x) (test (> ?x 0))) => (assert (ok)))")
            .unwrap();
        assert_eq!(result.rules.len(), 1);
    }

    #[test]
    fn load_rule_with_template_pattern_compiles_with_defined_template() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str(
                r"
                (deftemplate person (slot name))
                (defrule t (person (name Alice)) => (assert (ok)))
            ",
            )
            .unwrap();
        assert_eq!(result.rules.len(), 1);
    }

    #[test]
    fn load_rule_with_undefined_template_pattern_returns_error() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str("(defrule t (person (name Alice)) => (assert (ok)))")
            .unwrap_err();

        assert_eq!(
            errors.len(),
            1,
            "expected exactly one error, got {errors:?}"
        );
        match &errors[0] {
            LoadError::Compile(msg) => assert!(
                msg.contains("unknown template"),
                "expected 'unknown template' in error message, got: `{msg}`"
            ),
            other => panic!("expected compile error, got {other:?}"),
        }
    }

    #[test]
    fn load_rule_with_multi_pattern_exists_compiles() {
        let mut engine = new_utf8_engine();
        let result = engine.load_str("(defrule t (exists (a) (b)) => (assert (ok)))");

        assert!(
            result.is_ok(),
            "multi-pattern exists should compile: {result:?}"
        );
    }

    #[test]
    fn load_rule_with_template_assert_slot_names_not_treated_as_callables() {
        let mut engine = new_utf8_engine();
        let result = engine.load_str(
            r"
            (deftemplate example (slot value))
            (defrule t
              =>
              (assert (example (value (eq 1 1)))))
            ",
        );

        assert!(
            result.is_ok(),
            "template assert slot names should not require function declarations: {result:?}"
        );
        engine.reset().unwrap();
        let run = engine.run(crate::RunLimit::Unlimited).unwrap();
        assert_eq!(run.rules_fired, 1);
        assert!(engine.action_diagnostics().is_empty());
        let (fact_id, _) = engine
            .facts()
            .unwrap()
            .find(|(_, fact)| matches!(fact, Fact::Template(_)))
            .expect("RHS assert must create a template fact");
        let Value::Symbol(value) = engine.get_fact_slot_by_name(fact_id, "value").unwrap() else {
            panic!("eq must produce a symbol value");
        };
        assert_eq!(engine.resolve_core_symbol(*value), Some("TRUE"));
    }

    #[test]
    fn load_rule_with_ordered_assert_still_validates_function_calls() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str(
                r"
                (defrule t
                  =>
                  (assert (foo (nonexistent-fn))))
                ",
            )
            .unwrap_err();

        let has_missing_decl = errors.iter().any(
            |e| matches!(e, LoadError::Compile(msg) if msg.contains("[EXPRNPSR3]") && msg.contains("nonexistent-fn")),
        );
        assert!(
            has_missing_decl,
            "expected missing function declaration error, got: {errors:?}"
        );
    }

    #[test]
    fn load_rule_with_nested_multi_pattern_exists_compiles() {
        let mut engine = new_utf8_engine();
        let result =
            engine.load_str("(defrule t (exists (b) (exists (h) (i) (j)) (k)) => (assert (ok)))");

        assert!(
            result.is_ok(),
            "nested multi-pattern exists should compile: {result:?}"
        );
    }

    #[test]
    fn load_rule_with_multi_pattern_exists_including_not_compiles() {
        let mut engine = new_utf8_engine();
        let result = engine.load_str(
            r"
            (defrule t
              (a)
              (exists
                (b)
                (not (and (c) (d))))
              =>)
            ",
        );

        assert!(
            result.is_ok(),
            "multi-pattern exists including not should compile: {result:?}"
        );
    }

    #[test]
    fn load_rule_with_distributed_or_and_nested_exists_compiles() {
        let mut engine = new_utf8_engine();
        let result = engine.load_str(
            r"
            (deffacts seed (a) (b) (c) (d) (e) (f))
            (defrule t
              (exists
                (or
                  (and
                    (exists (a) (b) (c))
                    (test (eq 1 1)))
                  (and
                    (exists (d) (e) (f)))))
              =>)
            ",
        );

        assert!(
            result.is_ok(),
            "exists(or(...)) with nested multi-pattern exists should compile: {result:?}"
        );
        // Both disjuncts hold, but exists is one condition (CLIPS 6.30
        // crashes on this rule, so there is no reference behavior to pin).
        engine.reset().unwrap();
        assert_eq!(engine.agenda_len(), 1);
    }

    #[test]
    fn load_rule_with_not_and_compiles() {
        let mut engine = new_utf8_engine();
        let result = engine.load_str(
            "(defrule t (item ?x) (not (and (block ?x) (reason ?x))) => (assert (ok ?x)))",
        );

        assert!(result.is_ok(), "not(and ...) should compile in Phase 2");
    }

    #[test]
    fn load_rule_with_multivariable_constraint_compiles() {
        let mut engine = new_utf8_engine();
        let result = engine.load_str("(defrule t (items $?values) => (assert (ok)))");

        assert!(
            result.is_ok(),
            "$?var in slot constraint should compile: {result:?}"
        );
    }

    #[test]
    fn load_rule_with_connected_slot_variables_compiles() {
        let mut engine = new_utf8_engine();
        let result = engine.load_str("(defrule t (o ?x) ?f <- (x ?y&?x) => (retract ?f))");

        assert!(
            result.is_ok(),
            "connected variables in one slot should compile: {result:?}"
        );
    }

    #[test]
    fn load_rule_with_intra_pattern_slot_variable_reuse_compiles() {
        let mut engine = new_utf8_engine();
        let result = engine.load_str(
            r"
            (deftemplate foo (slot x) (slot y))
            (defrule t (foo (x ?x) (y ?x)) => (assert (ok ?x)))
            ",
        );

        assert!(
            result.is_ok(),
            "same variable across slots in one pattern should compile: {result:?}"
        );
    }

    #[test]
    fn intra_pattern_slot_variable_reuse_enforces_equality() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deftemplate foo (slot x) (slot y))
            (deffacts startup
                (foo (x 1) (y 1))
                (foo (x 1) (y 2)))
            (defrule t
                (foo (x ?x) (y ?x))
                =>
                (assert (matched ?x)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(
            run.rules_fired, 1,
            "only the (x==y) fact should satisfy the pattern"
        );

        let matched = find_facts_by_relation(&engine, "matched");
        assert_eq!(matched.len(), 1, "expected exactly one matched fact");
    }

    #[test]
    fn field_alternatives_require_previously_bound_variables() {
        let mut engine = new_utf8_engine();
        let result = engine.load_str(
            r"
            (deftemplate mnj (slot x) (slot y))
            (defrule t
              (mnj (x ?x | ?y) (y ?x | ?y))
              =>)
            ",
        );

        assert!(
            result.as_ref().is_err_and(|errors| errors
                .iter()
                .any(|error| { error.to_string().contains("referenced before being bound") })),
            "alternatives cannot introduce variables: {result:?}"
        );
    }

    #[test]
    fn or_constraint_preserves_bindings_without_rule_duplication() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (v 2)
              (v 3))
            (defrule branchy
              (v ?x&2|?x&:(> ?x 1))
              =>
              (assert (hit ?x)))
            ",
        );
        assert_eq!(engine.rules().len(), 1);
        engine.reset().unwrap();

        // (v 2) satisfies both alternatives; a duplicated rule would fire
        // for it twice.
        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 2);

        let mut hits: Vec<_> = find_facts_by_relation(&engine, "hit")
            .into_iter()
            .map(|handle| match engine.get_fact(handle).unwrap().unwrap() {
                Fact::Ordered(ordered) => match ordered.fields.as_slice() {
                    [Value::Integer(value)] => *value,
                    fields => panic!("unexpected hit fields {fields:?}"),
                },
                Fact::Template(_) => panic!("expected ordered fact"),
            })
            .collect();
        hits.sort_unstable();
        assert_eq!(hits, [2, 3]);
    }

    #[test]
    fn predicate_constraint_filters_positive_pattern_matches() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (data 1)
              (data 3)
              (data 5))
            (defrule gt-two
              (data ?x&:(> ?x 2))
              =>
              (assert (gt2 ?x)))
            ",
        );
        engine.reset().unwrap();

        let rule_info = engine
            .rule_info
            .iter()
            .flatten()
            .find(|info| info.name == "gt-two")
            .expect("compiled rule metadata");
        assert!(
            rule_info.test_conditions.is_empty(),
            "simple slot comparisons should lower into alpha tests"
        );

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 2);
        assert_eq!(find_facts_by_relation(&engine, "gt2").len(), 2);
    }

    #[test]
    fn return_value_constraint_filters_positive_pattern_matches() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (pair 3 4)
              (pair 3 5))
            (defrule plus-one
              (pair ?x =(+ ?x 1))
              =>
              (assert (ok ?x)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "ok").len(), 1);
    }

    #[test]
    fn predicate_constraint_filters_template_slot_matches() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deftemplate zc8 (slot x) (slot y))
            (deffacts startup
              (zc8 (x a) (y 5))
              (zc8 (x a) (y -1)))
            (defrule positive-y
              (zc8 (x ?x) (y ?y&:(> ?y 0)))
              =>
              (assert (pos ?y)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "pos").len(), 1);
    }

    #[test]
    fn return_value_constraint_filters_template_slot_matches() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deftemplate pair (slot a) (slot b))
            (deffacts startup
              (pair (a 2) (b 3))
              (pair (a 2) (b 4)))
            (defrule plus-one
              (pair (a ?a) (b =(+ ?a 1)))
              =>
              (assert (tpl-ok ?a)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "tpl-ok").len(), 1);
    }

    #[test]
    fn negated_predicate_constraint_filters_with_outer_variable_comparison() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (anchor 2)
              (anchor 5)
              (data 1)
              (data 3))
            (defrule no-greater
              (anchor ?min)
              (not (data ?x&:(> ?x ?min)))
              =>
              (assert (safe ?min)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "safe").len(), 1);
    }

    #[test]
    fn negated_predicate_constraint_filters_with_offset_expression() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (anchor 1)
              (anchor 3)
              (data 2)
              (data 4))
            (defrule no-far-greater
              (anchor ?min)
              (not (data ?x&:(> ?x (+ ?min 1))))
              =>
              (assert (safe-offset ?min)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "safe-offset").len(), 1);
    }

    #[test]
    fn negated_predicate_constraint_filters_with_slot_side_offset_expression() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (anchor 5)
              (anchor 8)
              (data 4)
              (data 7))
            (defrule no-greater-after-bump
              (anchor ?min)
              (not (data ?x&:(> (+ ?x 1) ?min)))
              =>
              (assert (safe-bump ?min)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "safe-bump").len(), 1);
    }

    #[test]
    fn negated_predicate_constraint_filters_with_nested_linear_expression() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (anchor 2)
              (anchor 4)
              (data 3))
            (defrule no-nested-greater
              (anchor ?min)
              (not (data ?x&:(> (+ (+ ?x 2) 1) (+ ?min 3))))
              =>
              (assert (safe-nested ?min)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "safe-nested").len(), 1);
    }

    #[test]
    fn negated_predicate_constraint_filters_with_str_compare_expression() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r#"
            (deffacts startup
              (answer id1 "apple")
              (answer id2 "banana")
              (answer id3 "carrot"))
            (defrule lex-min
              (answer ? ?a)
              (not (answer ? ?b&:(> (str-compare ?a ?b) 0)))
              =>
              (assert (min-answer ?a)))
            "#,
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "min-answer").len(), 1);
    }

    /// CLIPS reads `=?x` as a symbol, which no pair holds here, and not as a
    /// return value of `?x`.
    #[test]
    fn an_equals_sign_before_a_variable_is_part_of_a_symbol() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (target 3)
              (target 4)
              (pair 2)
              (pair 3))
            (defrule missing-pair
              (target ?x)
              (not (pair =?x))
              =>
              (assert (missing ?x)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 2);
        assert_eq!(find_facts_by_relation(&engine, "missing").len(), 2);
    }

    #[test]
    fn negated_predicate_constraint_filters_with_non_linear_expression() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (anchor 2)
              (anchor 4)
              (data 3))
            (defrule no-square-greater
              (anchor ?min)
              (not (data ?x&:(> (* ?x ?x) (* ?min ?min))))
              =>
              (assert (safe-square ?min)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "safe-square").len(), 1);
    }

    #[test]
    fn negated_return_value_constraint_filters_with_offset_expression() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (target 1)
              (target 2)
              (target 3)
              (pair 1 2)
              (pair 2 3))
            (defrule missing-offset
              (target ?x)
              (not (pair ?x =(+ ?x 1)))
              =>
              (assert (missing-offset ?x)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "missing-offset").len(), 1);
    }

    #[test]
    fn negated_return_value_constraint_filters_with_nested_linear_expression() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (target 1)
              (target 2)
              (target 3)
              (pair 3)
              (pair 4))
            (defrule missing-nested-offset
              (target ?x)
              (not (pair =(+ (+ ?x 1) 1)))
              =>
              (assert (missing-nested ?x)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "missing-nested").len(), 1);
    }

    #[test]
    fn negated_return_value_constraint_filters_with_non_linear_expression() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (target 2)
              (target 3)
              (pair 4))
            (defrule missing-square
              (target ?x)
              (not (pair =(* ?x ?x)))
              =>
              (assert (missing-square ?x)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "missing-square").len(), 1);
    }

    #[test]
    fn negated_predicate_constraint_need_not_read_its_own_field() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deffacts startup
              (seed 1 2)
              (seed 2 1)
              (data b))
            (defrule t (seed ?x ?y) (not (data b&:(> ?x ?y))) => (assert (ok ?x)))
            ",
        );
        engine.reset().unwrap();

        let run = run_to_completion(&mut engine);
        assert_eq!(run.rules_fired, 1);
        assert_eq!(find_facts_by_relation(&engine, "ok").len(), 1);
    }

    #[test]
    fn translate_empty_or_constraint_returns_compile_error() {
        let mut engine = new_utf8_engine();
        let mut tests = PatternTests::default();
        let mut rule_variables = RuleVariables::default();
        let span = test_span(9, 4);
        let constraint = Constraint::Or(Vec::new(), span);

        let error = engine
            .translate_constraint(
                &constraint,
                true,
                &PartTest::None,
                SlotIndex::Ordered(0),
                &mut tests,
                &mut rule_variables,
            )
            .unwrap_err();

        match error {
            LoadError::Compile(message) => {
                assert!(
                    message.contains("or"),
                    "expected 'or' in error message, got: `{message}`"
                );
                assert!(message.contains("line 9, column 4"));
            }
            other => panic!("expected compile error, got {other:?}"),
        }
    }

    #[test]
    fn translate_negated_variable_constraint_produces_negated_slot() {
        let mut engine = new_utf8_engine();
        let mut tests = PatternTests::default();
        let mut rule_variables = RuleVariables::default();
        let outer_span = test_span(7, 2);
        let inner_span = test_span(7, 3);
        let constraint = Constraint::Not(
            Box::new(Constraint::Variable("x".to_string(), inner_span)),
            outer_span,
        );

        engine
            .translate_constraint(
                &constraint,
                true,
                &PartTest::None,
                SlotIndex::Ordered(0),
                &mut tests,
                &mut rule_variables,
            )
            .unwrap();

        assert_eq!(tests.join_comparisons.len(), 1);
        assert_eq!(tests.join_comparisons[0].0, SlotIndex::Ordered(0));
        assert_eq!(tests.join_comparisons[0].2, JoinTestType::NotEqual);
    }

    #[test]
    fn translate_negated_literal_constraint_still_compiles() {
        let mut engine = new_utf8_engine();
        let mut tests = PatternTests::default();
        let mut rule_variables = RuleVariables::default();
        let span = test_span(3, 8);
        let literal = ferric_rules_parser::LiteralValue {
            value: LiteralKind::Integer(42),
            span,
        };
        let constraint = Constraint::Not(Box::new(Constraint::Literal(literal)), span);

        engine
            .translate_constraint(
                &constraint,
                true,
                &PartTest::None,
                SlotIndex::Ordered(0),
                &mut tests,
                &mut rule_variables,
            )
            .unwrap();

        assert_eq!(tests.constant_tests.len(), 1);
        assert!(matches!(
            tests.constant_tests[0].test_type,
            ConstantTestType::NotEqual(AtomKey::Integer(42))
        ));
    }

    #[test]
    fn translate_reused_variable_across_slots_generates_slot_equality_test() {
        let mut engine = new_utf8_engine();
        let mut tests = PatternTests::default();
        let mut rule_variables = RuleVariables::default();
        let span = test_span(12, 7);

        let first = Constraint::Variable("x".to_string(), span);
        let second = Constraint::Variable("x".to_string(), span);

        engine
            .translate_constraint(
                &first,
                true,
                &PartTest::None,
                SlotIndex::Ordered(0),
                &mut tests,
                &mut rule_variables,
            )
            .unwrap();
        engine
            .translate_constraint(
                &second,
                true,
                &PartTest::None,
                SlotIndex::Ordered(1),
                &mut tests,
                &mut rule_variables,
            )
            .unwrap();

        assert_eq!(
            tests.variable_slots.len(),
            1,
            "only the first slot binds ?x"
        );
        assert_eq!(tests.constant_tests.len(), 1);
        assert_eq!(tests.constant_tests[0].slot, SlotIndex::Ordered(1));
        assert!(matches!(
            tests.constant_tests[0].test_type,
            ConstantTestType::EqualSlot(SlotIndex::Ordered(0))
        ));
    }

    #[test]
    fn load_defrule_with_multiple_patterns() {
        let mut engine = new_utf8_engine();
        let source = r"
            (defrule match-pair
                (person ?x)
                (person ?y)
                =>
                (assert (pair ?x ?y)))
        ";
        let result = load_ok(&mut engine, source);

        assert_eq!(result.rules.len(), 1);
        let rule = &result.rules[0];
        assert_eq!(rule.name, "match-pair");
        assert_eq!(rule.patterns.len(), 2);
        assert_eq!(rule.actions.len(), 1);
    }

    #[test]
    fn load_mixed_assert_and_defrule() {
        let mut engine = new_utf8_engine();
        let source = r#"
            (assert (person Alice))
            (defrule greet (person ?x) => (printout t "Hello " ?x crlf))
            (assert (person Bob))
        "#;
        let result = load_ok(&mut engine, source);

        assert_eq!(result.asserted_facts.len(), 2);
        assert_eq!(result.rules.len(), 1);
    }

    #[test]
    fn load_deftemplate() {
        let mut engine = new_utf8_engine();
        let result = load_ok(&mut engine, "(deftemplate person (slot name))");

        assert_eq!(result.templates.len(), 1);
        assert_eq!(result.templates[0].name, "person");
        assert_eq!(result.templates[0].slots.len(), 1);
        assert_eq!(result.templates[0].slots[0].name, "name");
    }

    #[test]
    fn load_unsupported_form_returns_error() {
        // defclass is not yet supported; verify the UnsupportedForm error fires
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str("(defclass Sensor (is-a USER))")
            .unwrap_err();

        assert_eq!(errors.len(), 1);
        match &errors[0] {
            LoadError::UnsupportedForm { name, .. } => {
                assert_eq!(name, "defclass");
            }
            _ => panic!("expected UnsupportedForm error"),
        }
    }

    #[test]
    fn load_deffunction_succeeds() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(deffunction add-one (?x) (+ ?x 1))")
            .unwrap();

        assert_eq!(result.functions.len(), 1);
        assert_eq!(result.functions[0].name, "add-one");
        assert!(result.rules.is_empty());
        assert!(result.asserted_facts.is_empty());
    }

    #[test]
    fn expression_queries_in_global_initializers_share_live_engine_context() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deftemplate item (slot value))
            (deffacts seed (item (value 30)))
            (deffunction query () (find-fact ((?f item)) TRUE))
            (defglobal ?*kept* = 7)
        ",
        );
        engine.reset().unwrap();
        for (index, initializer) in [
            "(any-factp ((?f item)) TRUE)",
            "(find-fact ((?f item)) TRUE)",
            "(find-all-facts ((?f item)) TRUE)",
            "(query)",
            "(do-for-fact ((?f item)) TRUE ?f:value)",
        ]
        .iter()
        .enumerate()
        {
            let name = format!("captured-{index}");
            engine
                .load_str(&format!("(defglobal ?*{name}* = {initializer})"))
                .unwrap();
            let value = engine.get_global(&name).unwrap();
            match index {
                0 => assert!(
                    matches!(value, Value::Symbol(symbol) if engine.resolve_core_symbol(*symbol) == Some("TRUE"))
                ),
                4 => assert!(matches!(value, Value::Integer(30))),
                _ => assert!(
                    matches!(value, Value::Multifield(fields) if fields.len() == 1 && matches!(&fields[0], Value::FactAddress(_)))
                ),
            }
        }
        engine.reset().unwrap();
        assert!(matches!(engine.get_global("kept"), Some(Value::Integer(7))));
        // The initializers ran again before the deffacts did.
        assert!(matches!(
            engine.get_global("captured-4"),
            Some(Value::Symbol(symbol)) if engine.resolve_core_symbol(*symbol) == Some("FALSE")
        ));
        assert!(matches!(
            engine.get_global("captured-2"),
            Some(Value::Multifield(facts)) if facts.is_empty()
        ));
    }

    #[test]
    fn global_initializer_queries_keep_duplicate_targets_and_release_them() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (deftemplate item (slot value))
            (deffacts seed (item (value 30)) (marker 1))
        ",
        );
        engine.reset().unwrap();
        let count = |engine: &Engine, name: &str| match engine.get_global(name) {
            Some(Value::Multifield(fields)) => fields.len(),
            other => panic!("?*{name}* = {other:?}"),
        };
        // Duplicate alternatives are kept, whether dynamic or literal.
        load_ok(
            &mut engine,
            "(defglobal ?*items* = (find-all-facts ((?f (sym-cat item) item)) TRUE))",
        );
        assert_eq!(count(&engine, "items"), 2);
        load_ok(
            &mut engine,
            "(defglobal ?*markers* = (find-all-facts ((?f (sym-cat marker) marker)) TRUE))",
        );
        assert_eq!(count(&engine, "markers"), 2);
        assert!(engine.active_query_targets.is_empty());

        // A resolved target is released once the initializer completes.
        load_ok(&mut engine, "(deftemplate spare (slot x))");
        load_ok(
            &mut engine,
            "(defglobal ?*spares* = (find-all-facts ((?f (sym-cat spare))) TRUE))",
        );
        assert_eq!(count(&engine, "spares"), 0);
        assert!(engine.active_query_targets.is_empty());
        load_ok(&mut engine, "(deftemplate spare (slot y))");

        // ...and when a later alternative fails to resolve.
        let bad = "(defglobal ?*bad* =
            (find-all-facts ((?f (sym-cat spare) (sym-cat missing))) TRUE))";
        assert!(engine.load_str(bad).is_err());
        assert!(engine.active_query_targets.is_empty());
        load_ok(&mut engine, "(deftemplate spare (slot z))");
    }

    #[test]
    fn global_query_error_keeps_earlier_globals_in_group() {
        // CLIPS installs each global of a group before parsing the next, so
        // an unknown query target in a later initializer keeps earlier ones.
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str(
                r"
                (defglobal ?*a* = 42
                           ?*b* = (any-factp ((?f missing)) TRUE)
                           ?*c* = 7)
                (defrule r => (printout t ?*a* crlf))
            ",
            )
            .unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.to_string().contains("unknown template `missing`")));
        assert!(matches!(engine.get_global("a"), Some(Value::Integer(42))));
        assert!(engine.get_global("b").is_none());
        assert!(engine.get_global("c").is_none());
        engine.reset().unwrap();
        engine.run(crate::RunLimit::Unlimited).unwrap();
        assert!(engine.action_diagnostics().is_empty());
        assert!(matches!(engine.get_global("a"), Some(Value::Integer(42))));
    }

    #[test]
    fn invalid_expression_query_removes_function_and_does_not_create_generic() {
        let mut engine = new_utf8_engine();
        load_ok(&mut engine, "(deffunction keep () 7)");
        let main = engine.module_registry.main_module_id();
        for source in [
            "(deffunction keep () (any-factp ((?f missing)) TRUE))",
            "(defmethod absent ((?x INTEGER)) (find-fact ((?f missing)) TRUE))",
        ] {
            let errors = engine.load_str(source).unwrap_err();
            assert!(errors
                .iter()
                .any(|error| error.to_string().contains("unknown template")));
        }
        assert!(!engine.functions.contains(main, "keep"));
        assert!(!engine
            .function_modules
            .get(&main)
            .is_some_and(|names| names.contains_key("keep")));
        assert!(!engine.generics.contains(main, "absent"));
        assert!(!engine
            .generic_modules
            .get(&main)
            .is_some_and(|names| names.contains_key("absent")));
        engine.debug_assert_consistency();
    }

    #[test]
    fn expression_query_cannot_resolve_a_template_declared_later() {
        let mut engine = new_utf8_engine();
        load_ok(&mut engine, "(defrule keep => (assert (kept)))");
        let errors = engine
            .load_str(
                r"
            (defrule keep => (printout t (any-factp ((?f later)) TRUE) crlf))
            (deftemplate later (slot value))
        ",
            )
            .unwrap_err();
        assert!(errors
            .iter()
            .any(|error| error.to_string().contains("unknown template `later`")));
        engine.reset().unwrap();
        engine.run(crate::RunLimit::Unlimited).unwrap();
        assert_eq!(engine.find_facts("kept").unwrap().len(), 1);
        assert_eq!(engine.get_output("t").unwrap_or(""), "");
    }

    #[test]
    fn failed_global_initializers_cannot_leave_phantom_persisted_metadata() {
        let mut engine = Engine::new(EngineConfig::default());
        let errors = engine
            .load_str(include_str!(
                "../tests/fixtures/global_incremental_failure.clp"
            ))
            .unwrap_err();
        assert_eq!(errors.len(), 1);
        // Snapshot restoration and module visibility must describe the same set
        // of globals as the active value store, even after a partial load.
        for (module, names) in &engine.global_modules {
            for (name, owner) in names {
                assert_eq!(module, owner);
                assert!(
                    engine.globals.contains(*module, name),
                    "phantom global {module:?}::{name}"
                );
            }
        }
        for global in &engine.registered_globals {
            let (module, name) = (&global.module, &global.name);
            assert!(engine.globals.contains(*module, name));
            assert_eq!(
                engine
                    .global_modules
                    .get(module)
                    .and_then(|names| names.get(name.as_str())),
                Some(module)
            );
        }
    }

    #[test]
    fn load_defglobal_succeeds() {
        let mut engine = new_utf8_engine();
        let result = load_ok(&mut engine, "(defglobal ?*threshold* = 50)");

        assert_eq!(result.globals.len(), 1);
        assert_eq!(result.globals[0].globals.len(), 1);
        assert_eq!(result.globals[0].globals[0].name, "threshold");
        assert!(result.rules.is_empty());
        assert!(result.asserted_facts.is_empty());
    }

    #[test]
    fn load_deffunction_with_comment_succeeds() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str(r#"(deffunction inc "Increment" (?x) (+ ?x 1))"#)
            .unwrap();

        assert_eq!(result.functions.len(), 1);
        assert_eq!(result.functions[0].comment, Some("Increment".to_string()));
    }

    #[test]
    fn load_defglobal_multiple_globals_succeeds() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defglobal ?*pi* = 3.14159 ?*e* = 2.71828)")
            .unwrap();

        assert_eq!(result.globals.len(), 1);
        assert_eq!(result.globals[0].globals.len(), 2);
        assert_eq!(result.globals[0].globals[0].name, "pi");
        assert_eq!(result.globals[0].globals[1].name, "e");
    }

    #[test]
    fn load_empty_top_level_list_returns_error_not_panic() {
        let mut engine = new_utf8_engine();
        let errors = load_err(&mut engine, "()");

        assert_eq!(errors.len(), 1);
        match &errors[0] {
            LoadError::UnsupportedForm { name, line, column } => {
                assert_eq!(name, "<empty-list>");
                assert_eq!((*line, *column), (1, 1));
            }
            other => panic!("expected UnsupportedForm, got {other:?}"),
        }
    }

    #[test]
    fn load_invalid_assert_empty_fact() {
        let mut engine = new_utf8_engine();
        let errors = load_err(&mut engine, "(assert ())");

        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0], LoadError::InvalidAssert(_)));
    }

    #[test]
    fn load_invalid_assert_non_symbol_relation() {
        let mut engine = new_utf8_engine();
        let errors = load_err(&mut engine, "(assert (42 value))");

        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0], LoadError::InvalidAssert(_)));
    }

    #[test]
    fn load_invalid_defrule_missing_name() {
        let mut engine = new_utf8_engine();
        let errors = load_err(&mut engine, "(defrule)");

        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0], LoadError::Interpret(_)));
    }

    #[test]
    fn load_invalid_defrule_missing_arrow() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str("(defrule test (person ?x) (printout t ?x))")
            .unwrap_err();

        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0], LoadError::Interpret(_)));
    }

    #[test]
    fn load_invalid_defrule_non_symbol_name() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str("(defrule 123 (person ?x) => (printout t ?x))")
            .unwrap_err();

        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0], LoadError::Interpret(_)));
    }

    #[test]
    fn load_invalid_defrule_not_with_multiple_patterns() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str("(defrule test (not (a) (b)) => (printout t ok))")
            .unwrap_err();

        assert_eq!(errors.len(), 1);
        match &errors[0] {
            LoadError::Interpret(error) => {
                let message = error.to_string();
                assert!(message.contains("expected exactly one pattern"));
                assert!(message.contains("line 1, column "));
            }
            other => panic!("expected interpret error, got {other:?}"),
        }
    }

    #[test]
    fn load_parse_error() {
        let mut engine = new_utf8_engine();
        let errors = load_err(&mut engine, "(assert (person)");

        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0], LoadError::Parse(_)));
    }

    #[test]
    fn load_recovers_after_malformed_deffunction_and_runs_later_constructs() {
        let mut engine = new_utf8_engine();
        let source = r"
            (deffunction foo (42))
            (deffunction bar () 42)
            (defrule test (go) => (printout t (bar) crlf))
            (deffacts startup (go))
        ";
        let errors = load_err(&mut engine, source);
        let joined = errors
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        assert!(
            joined.contains("deffunction parameter must be a variable"),
            "expected malformed deffunction diagnostic, got: {joined}"
        );

        engine.reset().expect("reset");
        run_to_completion(&mut engine);
        let output = engine.get_output("t").unwrap_or("").trim().to_string();
        assert_eq!(output, "42");
    }

    #[test]
    fn load_recovers_after_bad_rule_and_runs_other_rules() {
        let mut engine = new_utf8_engine();
        let source = r"
            (deftemplate a (slot one) (slot two))
            (defrule bad  (a (three 3)) => (printout t BAD crlf))
            (defrule good (a (one 1))  => (printout t GOOD crlf))
            (deffacts startup (a (one 1) (two ok)))
        ";
        let errors = load_err(&mut engine, source);
        let joined = errors
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        assert!(
            joined.contains("unknown slot `three`"),
            "expected unknown-slot diagnostic, got: {joined}"
        );

        engine.reset().expect("reset");
        run_to_completion(&mut engine);
        let output = engine.get_output("t").unwrap_or("");
        assert!(
            output.contains("GOOD"),
            "expected valid rule to run after recovery, got: {output:?}"
        );
        assert!(
            !output.contains("BAD"),
            "bad rule should not compile/fire after unknown-slot error, got: {output:?}"
        );
    }

    #[test]
    fn load_deffacts() {
        let mut engine = new_utf8_engine();
        let source = r"
            (deffacts startup
                (person Alice)
                (person Bob))
        ";
        let result = load_ok(&mut engine, source);
        engine.reset().unwrap();

        assert!(result.asserted_facts.is_empty());
        assert!(result.rules.is_empty());
    }

    #[test]
    fn load_deffacts_ambiguous_empty_slot_form_evaluates_ordered_expression() {
        let mut engine = new_utf8_engine();
        let result = load_ok(
            &mut engine,
            "(deffunction field () clear) (deffacts startup (foo bar) (foo (field)))",
        );
        assert!(result.asserted_facts.is_empty());
        engine.reset().unwrap();
        let facts = engine.find_facts("foo").unwrap();
        let Fact::Ordered(fact) = facts[1].1 else {
            panic!("expected ordered fact")
        };
        let [Value::Symbol(value)] = fact.fields.as_slice() else {
            panic!("expected one symbol")
        };
        assert_eq!(engine.resolve_core_symbol(*value), Some("clear"));
    }

    #[test]
    fn load_deffacts_unknown_ordered_field_function_errors() {
        let mut engine = new_utf8_engine();
        let errors = load_err(&mut engine, "(deffacts startup (ghost (slot1 value)))");

        assert!(
            errors
                .iter()
                .any(|e| matches!(e, LoadError::Compile(msg) if msg.contains("Missing function declaration for slot1"))),
            "expected unknown-function error, got: {errors:?}"
        );
    }

    #[test]
    fn load_nested_unknown_function_rejects_the_whole_fact() {
        let mut engine = new_utf8_engine();
        let source = r#"(assert (person (name "John") (age 30)))"#;
        let errors = load_err(&mut engine, source);
        assert!(errors[0]
            .to_string()
            .contains("Missing function declaration for name"));
        assert!(engine.find_facts("person").unwrap().is_empty());
    }

    #[test]
    fn load_encoding_error_rejects_the_whole_fact() {
        let mut engine = Engine::new(EngineConfig::ascii());
        let source = "(assert (person \"héllo\"))";
        let errors = load_err(&mut engine, source);
        assert!(errors[0].to_string().contains("encoding error"));
        assert!(engine.find_facts("person").unwrap().is_empty());
    }

    #[test]
    fn load_file_reads_from_disk() {
        use std::io::Write;
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        write!(temp, "(assert (item 123))").unwrap();

        let mut engine = new_utf8_engine();
        let result = engine.load_file(temp.path()).unwrap();

        assert_eq!(result.asserted_facts.len(), 1);
    }

    #[test]
    fn load_nonexistent_file_returns_error() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_file(Path::new("/nonexistent/path"))
            .unwrap_err();

        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0], LoadError::Io(_)));
    }

    // -----------------------------------------------------------------------
    // defmodule / defgeneric / defmethod loader tests
    // -----------------------------------------------------------------------

    #[test]
    fn load_defmodule_succeeds() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defmodule SENSOR (export ?ALL))")
            .expect("load should succeed");
        assert_eq!(result.modules.len(), 1);
        assert_eq!(result.modules[0].name, "SENSOR");
    }

    #[test]
    fn load_defgeneric_succeeds() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defgeneric display)")
            .expect("load should succeed");
        assert_eq!(result.generics.len(), 1);
        assert_eq!(result.generics[0].name, "display");
    }

    #[test]
    fn load_defmethod_succeeds() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defmethod display ((?x INTEGER)) ?x)")
            .expect("load should succeed");
        assert_eq!(result.methods.len(), 1);
        assert_eq!(result.methods[0].name, "display");
    }

    #[test]
    fn load_defmethod_with_index_succeeds() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str("(defmethod display 1 (?x) ?x)")
            .expect("load should succeed");
        assert_eq!(result.methods.len(), 1);
        assert_eq!(result.methods[0].index, Some(1));
    }

    #[test]
    fn defglobal_redefinition_replaces_the_value_and_keeps_the_position() {
        let mut engine = new_utf8_engine();
        load_ok(
            &mut engine,
            r"
            (defglobal ?*count* = 1 ?*next* = (+ ?*count* 1))
            (defglobal ?*count* = 5 ?*count* = (+ ?*count* 1))
        ",
        );
        let integer = |engine: &Engine, name: &str| match engine.get_global(name) {
            Some(Value::Integer(value)) => *value,
            other => panic!("expected an integer in {name}: {other:?}"),
        };
        assert_eq!(integer(&engine, "count"), 6);
        assert_eq!(integer(&engine, "next"), 2);
        // Reset evaluates the last initializer of `count`, then `next`.
        engine.reset().unwrap();
        assert_eq!(integer(&engine, "count"), 7);
        assert_eq!(integer(&engine, "next"), 8);
        assert_eq!(engine.registered_globals.len(), 2);

        assert!(engine.load_str("(defglobal ?*count* = (/ 1 0))").is_err());
        assert_eq!(integer(&engine, "count"), 7);
        engine.reset().unwrap();
        assert_eq!(integer(&engine, "count"), 8);
        engine.debug_assert_consistency();
    }

    #[test]
    fn duplicate_defmodule_is_rejected_and_changes_nothing() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str(
                "(defmodule A (export ?ALL)) (deftemplate A::p (slot x)) (defmodule B)
                 (defmodule A)
                 (defrule in-b =>)
                 (defmodule C (import A ?ALL))
                 (defrule C::uses-p (p (x 1)) =>)",
            )
            .unwrap_err();
        let messages: Vec<_> = errors.iter().map(ToString::to_string).collect();
        assert_eq!(
            messages,
            ["compile error: [CSTRCPSR4] Cannot redefine defmodule A while it is in use. at line 2, column 18"]
        );
        let b = engine.module_registry.get_by_name("B").unwrap();
        assert_eq!(engine.rule_declarations[0], (b, "in-b".to_owned()));
    }

    #[test]
    fn main_can_be_redefined_until_it_has_ports_and_again_after_clear() {
        let mut engine = new_utf8_engine();
        for _ in 0..2 {
            engine.load_str("(defmodule MAIN)").unwrap();
            engine.load_str("(defmodule MAIN (export ?ALL))").unwrap();
            for source in ["(defmodule MAIN)", "(defmodule MAIN (export ?ALL))"] {
                let errors = engine.load_str(source).unwrap_err();
                assert!(errors[0].to_string().contains("[CSTRCPSR4]"), "{errors:?}");
            }
            engine.clear();
        }
    }

    // -----------------------------------------------------------------------
    // deffunction/defgeneric conflict diagnostics
    // -----------------------------------------------------------------------

    #[test]
    fn deffunction_then_defgeneric_same_name_errors() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str(
                r"
            (deffunction display (?x) ?x)
            (defgeneric display)
        ",
            )
            .unwrap_err();

        let has_conflict = errors.iter().any(|e| {
            matches!(e, LoadError::Compile(msg)
                if msg.contains("cannot define defgeneric `display`")
                    && msg.contains("deffunction with the same name"))
        });
        assert!(
            has_conflict,
            "expected defgeneric/deffunction conflict error, got: {errors:?}"
        );
    }

    #[test]
    fn defgeneric_then_deffunction_same_name_errors() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str(
                r"
            (defgeneric display)
            (deffunction display (?x) ?x)
        ",
            )
            .unwrap_err();

        let has_conflict = errors.iter().any(|e| {
            matches!(e, LoadError::Compile(msg)
                if msg.contains("cannot define deffunction `display`")
                    && msg.contains("defgeneric with the same name"))
        });
        assert!(
            has_conflict,
            "expected deffunction/defgeneric conflict error, got: {errors:?}"
        );
    }

    #[test]
    fn defmethod_autocreate_conflicts_with_deffunction() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str(
                r"
            (deffunction display (?x) ?x)
            (defmethod display ((?x INTEGER)) ?x)
        ",
            )
            .unwrap_err();

        let has_conflict = errors.iter().any(|e| {
            matches!(e, LoadError::Compile(msg)
                if msg.contains("cannot define defmethod `display`")
                    && msg.contains("deffunction with the same name"))
        });
        assert!(
            has_conflict,
            "expected defmethod/deffunction conflict error, got: {errors:?}"
        );
    }

    #[test]
    fn deffunction_and_defgeneric_different_names_ok() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str(
                r"
            (deffunction add-one (?x) (+ ?x 1))
            (defgeneric display)
            (defmethod display ((?x INTEGER)) ?x)
        ",
            )
            .expect("different names should not conflict");

        assert_eq!(result.functions.len(), 1);
        assert_eq!(result.generics.len(), 1);
        assert_eq!(result.methods.len(), 1);
    }

    #[test]
    fn defmethod_with_existing_generic_not_conflicting_with_deffunction() {
        // If a defgeneric already exists, a defmethod for that generic should
        // succeed even if a deffunction with a different name exists.
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str(
                r"
            (deffunction helper (?x) ?x)
            (defgeneric display)
            (defmethod display ((?x INTEGER)) ?x)
        ",
            )
            .expect("defmethod for existing generic should succeed");

        assert_eq!(result.functions.len(), 1);
        assert_eq!(result.generics.len(), 1);
        assert_eq!(result.methods.len(), 1);
    }

    #[test]
    fn repeated_defgeneric_keeps_the_methods() {
        let mut engine = new_utf8_engine();
        let result = engine
            .load_str(
                "(defgeneric display)
                 (defmethod display ((?x INTEGER)) ?x)
                 (defgeneric display)",
            )
            .unwrap();
        assert_eq!(result.generics.len(), 2);
        assert_eq!(result.methods.len(), 1);
        let main = engine.module_registry.main_module_id();
        assert!(engine.generics.has_method_index(main, "display", 1));
    }

    #[test]
    fn indistinguishable_defmethod_reports_source_location() {
        let mut engine = new_utf8_engine();
        let errors = engine
            .load_str(
                "(defmethod describe 1 ((?x INTEGER)) ?x)
                 (defmethod describe 2 ((?y INTEGER)) ?y)",
            )
            .unwrap_err();
        let [LoadError::Compile(message)] = &errors[..] else {
            panic!("expected one compile error, got: {errors:?}");
        };
        assert!(message
            .contains("[GENRCPSR2] New method #2 would be indistinguishable from method #1."));
        assert!(message.contains("line 2"), "{message}");
    }
}

#[cfg(test)]
mod proptests {
    use super::{parse_qualified_name, Engine};
    use crate::test_helpers::new_utf8_engine;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn borrowed_template_names_match_owned_parser(raw in any::<String>()) {
            let parsed = parse_qualified_name(&raw);
            let expected = match &parsed {
                Ok(name) => (name.module_name(), name.local_name()),
                Err(_) => (None, raw.as_str()),
            };
            prop_assert_eq!(Engine::template_ref_parts(&raw), expected);
        }

        #[test]
        fn borrowed_template_names_match_parser_at_colon_boundaries(raw in "[a-z:]{0,30}") {
            let parsed = parse_qualified_name(&raw);
            let expected = match &parsed {
                Ok(name) => (name.module_name(), name.local_name()),
                Err(_) => (None, raw.as_str()),
            };
            prop_assert_eq!(Engine::template_ref_parts(&raw), expected);
        }

        /// Any valid assert form should produce at least one fact.
        #[test]
        fn valid_assert_produces_facts(
            relation in "[a-z][a-z0-9]{0,10}",
            values in prop::collection::vec(0i64..=100, 0..5)
        ) {
            let mut engine = new_utf8_engine();
            let fields = values.iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            let source = format!("(assert ({relation} {fields}))");

            if let Ok(result) = engine.load_str(&source) {
                prop_assert!(!result.asserted_facts.is_empty(),
                    "Valid assert should produce facts: {}", source);
            }
        }

        /// Rule name should be preserved in RuleDef.
        #[test]
        fn rule_name_preserved(
            name in "[a-z][a-z0-9-]{0,15}",
        ) {
            let mut engine = new_utf8_engine();
            let source = format!("(defrule {name} (item ?x) => (assert (result ?x)))");

            if let Ok(result) = engine.load_str(&source) {
                prop_assert_eq!(result.rules.len(), 1);
                prop_assert_eq!(&result.rules[0].name, &name);
            }
        }

        /// The loader should never panic on arbitrary input.
        #[test]
        fn loader_never_panics(source in "[\\x20-\\x7e]{0,200}") {
            let mut engine = new_utf8_engine();
            let _ = engine.load_str(&source);
        }
    }
}

#[cfg(test)]
mod pattern_restriction_tests {
    use super::{validate_rule_patterns, Engine};
    use ferric_rules_parser::{
        interpret_constructs, parse_sexprs, Construct, FileId, InterpreterConfig, Pattern,
        RuleConstruct,
    };

    fn rule(lhs: &str) -> RuleConstruct {
        let source = format!("(defrule example\n  {lhs}\n  =>)");
        let parsed = parse_sexprs(&source, FileId(0));
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        let mut interpreted = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        assert!(interpreted.errors.is_empty(), "{:?}", interpreted.errors);
        let Construct::Rule(rule) = interpreted.constructs.remove(0) else {
            panic!("expected rule");
        };
        rule
    }

    #[test]
    fn source_quantifier_depth_counts_wrappers_but_not_grouping() {
        for depth in [4, 5] {
            let mut lhs = "(a)".to_owned();
            for _ in 0..depth {
                lhs = format!("(not (and {lhs}))");
            }
            let parsed = rule(&lhs);
            let errors = validate_rule_patterns(&parsed.patterns, 4);
            if depth == 4 {
                assert!(errors.is_empty(), "{errors:?}");
            } else {
                assert_eq!(errors.len(), 1);
                assert_eq!(errors[0].code, "E0001");
                assert!(errors[0]
                    .to_string()
                    .contains("nesting depth 5 exceeds maximum of 4"));
                assert_eq!(errors[0].location.unwrap().line, 2);
            }
        }
        let parsed = rule("(exists (a) (exists (b) (exists (c) (exists (d) (forall (e) (f))))))");
        let errors = validate_rule_patterns(&parsed.patterns, 4);
        assert!(
            errors.iter().any(|error| error.code == "E0001"),
            "forall counts in source depth"
        );
        // Directly nested negations cancel in pairs, so any number of them has
        // at most two levels.
        for (negations, depth) in [(3, 1), (4, 2), (9, 1), (10, 2)] {
            let lhs = format!("{}(a){}", "(not ".repeat(negations), ")".repeat(negations));
            let parsed = rule(&lhs);
            assert!(validate_rule_patterns(&parsed.patterns, depth).is_empty());
            assert_eq!(validate_rule_patterns(&parsed.patterns, depth - 1).len(), 1);
        }
    }

    #[test]
    fn every_operand_and_position_of_a_quantifier_passes_validation() {
        for lhs in [
            "(forall (a) (forall (b) (c)))",
            "(forall (a) (and (forall (b) (c))))",
            "(not (and (a) (forall (b) (c))))",
            "(exists (a) (and (forall (b) (c))))",
            "(forall (a) (b) (c))",
            "(forall (exists (a)) (b))",
            "(forall (a) (not (b)))",
            "(forall (and (a)) (b))",
            "(forall (a ?x) (test (> ?x 0)))",
            "(forall (a ?x) (not (test (< ?x 0))))",
            "(forall (a ?x) (exists (and (test (> ?x 0)) (test (< ?x 5)))))",
            "(exists (not (test (< 1 0))))",
            "(exists (not (a)))",
            "(exists (and (not (a))))",
            "(exists (or (not (a)) (b)))",
            "(exists (a) (not (b)))",
            "(exists (and (a) (not (b))))",
            "(forall (a) (b)) (forall (c) (d))",
            "(and (forall (a) (b)) (or (forall (c) (d)) (e)))",
        ] {
            let parsed = rule(lhs);
            let errors = validate_rule_patterns(&parsed.patterns, 4);
            assert!(errors.is_empty(), "{lhs}: {errors:?}");
        }
    }

    /// Each `exists` and `not` of one pattern is one join, as in CLIPS, wherever
    /// it stands. The numbers count negative, NCC and exists nodes.
    #[test]
    fn a_quantified_pattern_is_one_join_in_any_position() {
        for (lhs, expected) in [
            ("(exists (a))", (0, 0, 1)),
            ("(exists (exists (a)))", (0, 0, 1)),
            ("(exists (not (a)))", (1, 0, 0)),
            ("(not (exists (a)))", (1, 0, 0)),
            ("(not (and (a) (exists (b))))", (0, 1, 1)),
            ("(not (and (exists (b) (test (> 1 0))) (a)))", (0, 1, 1)),
            ("(forall (a) (not (b)))", (0, 1, 1)),
            ("(exists (a) (exists (b)))", (0, 1, 1)),
            ("(exists (exists (a) (exists (b))))", (0, 1, 1)),
            // Only one that opens a group is two negations.
            ("(not (and (c) (exists (a) (b))))", (0, 2, 0)),
            ("(not (and (exists (a) (b)) (c)))", (0, 3, 0)),
        ] {
            let mut engine = Engine::new(crate::EngineConfig::utf8());
            engine.load_str(&format!("(defrule r {lhs} =>)")).unwrap();
            let mut quantified = (0, 0, 0);
            for node in engine.rete.beta.iter_nodes() {
                match node.1 {
                    ferric_rules_core::BetaNode::Negative { .. } => quantified.0 += 1,
                    ferric_rules_core::BetaNode::Ncc { .. } => quantified.1 += 1,
                    ferric_rules_core::BetaNode::Exists { .. } => quantified.2 += 1,
                    _ => {}
                }
            }
            assert_eq!(quantified, expected, "{lhs}");
        }
    }

    #[test]
    fn a_forall_over_tests_is_a_test_in_any_position() {
        let parsed =
            rule("(exists (not (and (test (> 1 0)) (forall (test (> 1 0)) (test (> 2 0))))))");
        let normalized = Engine::normalize_nested_or_ces(&parsed);
        assert!(matches!(
            normalized.patterns.as_slice(),
            [Pattern::Test(..)]
        ));
    }

    #[test]
    fn logical_wrappers_are_never_classified_as_pure_tests() {
        let parsed = rule("(exists (logical (test (eq 1 1))))");
        assert!(Engine::test_only_pattern_expression(&parsed.patterns[0]).is_none());
    }
}
