//! Where CLIPS stops reading a construct or command that is rejected.
//!
//! CLIPS checks source as it reads it, so a relation that is first named after an
//! error gets no implied deftemplate. The difference shows later: one that is
//! there can keep another module from defining a deftemplate of that name
//! (CSTRCPSR3). Ferric declares all the relations first and then checks the source
//! in several passes. When one of them fails, [`Engine::forget_unread`] takes back
//! the declarations that CLIPS would not have reached.
//!
//! An error that CLIPS finds once it has read everything, such as an unbound
//! variable, leaves every relation declared. So does an error that is not known
//! here.
//!
//! An error of the parser comes before any declaration. [`Engine::declare_part`]
//! then takes the part of the source before it, and declares what an earlier error
//! does not cut off.
//!
//! The kind of the first error also decides what `assert-string` does with it
//! ([`ReadError`]).

use std::collections::HashSet;

use ferric_rules_parser::{
    field_loop_name, interpret_action_expr_before, Action, ActionExpr, Constraint, FactBody,
    FunctionCall, InterpretError, LiteralKind, MethodConstruct, Pattern, RuleConstruct, SExpr,
    SlotConstraint, SlotType, Span, TemplatePattern,
};

use crate::asserted_facts::misplaced_equals;
use crate::builtin_validation::{is_expansion, supplied_fields, SuppliedFields};
use crate::callable_names::validate_defmethod_name;
use crate::effects::{evaluated_arguments, is_effect};
use crate::evaluator::validate_restriction_classes;
use crate::fact_initializer::{expression_span, fact_expression};
use crate::loader::{
    method_parameter_names, method_queries, operands_and_body, CallableDefinition, LoadError,
};
use crate::modules::ModuleId;
use crate::pattern_checks::mixes_single_and_multifield;
use crate::query_source_order::Source;
use crate::variable_validation::{check_closed_expression, variable_name};
use crate::Engine;

/// An error that CLIPS finds while it reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadError {
    /// A syntax error (PRNTUTIL2), or another error that CLIPS turns into one, as
    /// it does with every error among the actions of a fact query. In the text of
    /// `assert-string`, it stops the evaluation, as an error does that is found
    /// later.
    Syntax,
    /// Any other error, such as an unknown function or slot. `assert-string`
    /// prints what CLIPS says, if that is known here, and returns FALSE.
    Refused(Option<String>),
}

impl ReadError {
    /// An error that CLIPS reports in these words, on a line of their own.
    pub(crate) fn refused(text: &str) -> Self {
        Self::Refused(Some(format!("\n{text}\n")))
    }
}

impl Engine {
    /// Declare the relations that `source` names and then check it. If that
    /// fails, only the relations that CLIPS reads before the error stay declared.
    pub(crate) fn reading<T>(
        &mut self,
        source: Source<'_>,
        module: ModuleId,
        check: impl FnOnce(&mut Self) -> Result<T, LoadError>,
    ) -> Result<T, LoadError> {
        self.reading_first_error(source, module, check)
            .map_err(|(error, _)| error)
    }

    /// Like [`Self::reading`], and also tell which error CLIPS finds first, if
    /// it finds one while it reads.
    pub(crate) fn reading_first_error<T>(
        &mut self,
        source: Source<'_>,
        module: ModuleId,
        check: impl FnOnce(&mut Self) -> Result<T, LoadError>,
    ) -> Result<T, (LoadError, Option<ReadError>)> {
        let declared = self.template_declarations.len();
        self.declare_relations(source, module)
            .and_then(|()| check(self))
            .map_err(|error| (error, self.forget_unread(source, module, declared)))
    }

    /// Declare the relations of `source`, the part of a rejected source that ends
    /// with an error at `end`, up to the first error. Return that error if it
    /// comes before the end and is known here.
    pub(crate) fn declare_part(
        &mut self,
        source: Source<'_>,
        module: ModuleId,
        end: usize,
    ) -> Option<ReadError> {
        // An error that CLIPS finds when it has read an item, such as a call, counts at
        // its end, which can be where the next one starts.
        let (end, error) = self.first_read_error(source, module, end.saturating_add(1));
        self.declare_relations_until(source, module, end)
            .map_or_else(|(_, refused)| refused, |()| error)
    }

    /// Like [`Self::declare_part`], for an expression or a top-level command that
    /// the parser rejects with `error`.
    pub(crate) fn declare_rejected_expression(
        &mut self,
        expression: &SExpr,
        error: &InterpretError,
        module: ModuleId,
        is_command: bool,
    ) {
        if let Some((part, end)) = self.expression_before(expression, error, module) {
            let source = if is_command {
                Source::Command(&part)
            } else {
                Source::Expressions(std::slice::from_ref(&part))
            };
            self.declare_part(source, module, end);
        }
    }

    /// The part of an expression before `error`, and the offset where it ends.
    pub(crate) fn expression_before(
        &self,
        expression: &SExpr,
        error: &InterpretError,
        module: ModuleId,
    ) -> Option<(ActionExpr, usize)> {
        interpret_action_expr_before(expression, error, &|name| {
            self.resolve_template_id(name, module).is_ok()
        })
    }

    /// Of the relations that the rejected `source` declared, all after the first
    /// `declared` declarations, keep those that CLIPS reads before the error, and
    /// return the error if it is known here.
    pub(crate) fn forget_unread(
        &mut self,
        source: Source<'_>,
        module: ModuleId,
        declared: usize,
    ) -> Option<ReadError> {
        let (end, error) = self.first_read_error(source, module, usize::MAX);
        self.withdraw_declarations(declared);
        // A query of a missing deftemplate is another error that ends the reading.
        self.declare_relations_until(source, module, end)
            .map_or_else(|(_, refused)| refused, |()| error)
    }

    /// Where CLIPS stops reading `source`, at `end` or before, and the error that
    /// it finds there if it is before.
    fn first_read_error(
        &self,
        source: Source<'_>,
        module: ModuleId,
        end: usize,
    ) -> (usize, Option<ReadError>) {
        let mut reader = Reader {
            engine: self,
            module,
            callable: None,
            top_level: matches!(source, Source::Command(_)),
            fixed: Vec::new(),
            end,
            error: None,
        };
        reader.source(source);
        (reader.end, reader.error)
    }
}

/// What the place of an expression allows.
#[derive(Clone, Copy)]
struct Place {
    returns: bool,
    breaks: bool,
    /// The end of the enclosing query, which CLIPS refuses there if it sets a
    /// local variable.
    query: Option<usize>,
}

/// An action of a rule or callable.
const ACTION: Place = Place {
    returns: true,
    ..OPERAND
};

/// An argument or a condition.
const OPERAND: Place = Place {
    returns: false,
    breaks: false,
    query: None,
};

impl Place {
    /// The place of an argument here.
    fn operand(self) -> Self {
        Self {
            query: self.query,
            ..OPERAND
        }
    }
}

/// A query of facts or of a method parameter.
fn query(expression: &ActionExpr) -> Place {
    Place {
        query: Some(expression_span(expression).end.offset),
        ..OPERAND
    }
}

/// CLIPS refuses a module qualifier on a relation (MODULDEF1). Ferric accepts one
/// that leads to a deftemplate.
fn is_qualified(relation: &str) -> bool {
    relation.contains("::")
}

/// Whether `offset` is among the actions of a fact query. After any error there, CLIPS
/// also reports a syntax error of the query.
pub(crate) fn is_in_query_actions(expression: &ActionExpr, offset: usize) -> bool {
    let mut pending = vec![expression];
    while let Some(expression) = pending.pop() {
        let Span { start, end, .. } = expression_span(expression);
        if !(start.offset..end.offset).contains(&offset) {
            continue;
        }
        if let ActionExpr::QueryAction { query, .. } = expression {
            if offset >= expression_span(query).end.offset {
                return true;
            }
        }
        expression.push_children(&mut pending);
    }
    false
}

/// Whether CLIPS knows that the value of an expression is a multifield.
fn is_multifield(expression: &ActionExpr) -> bool {
    matches!(expression, ActionExpr::Variable(name, _) if name.starts_with("$?"))
        || supplied_fields(expression) == SuppliedFields::Multifield
}

/// Finds the first error that CLIPS reports while it reads.
struct Reader<'a> {
    engine: &'a Engine,
    module: ModuleId,
    /// The callable being defined, which can call itself.
    callable: Option<&'a CallableDefinition>,
    /// Whether this is a top-level command, which can name facts by index.
    top_level: bool,
    /// The iteration variables and query members in scope, which `bind` cannot
    /// set, each with the end of its form, where CLIPS finds the error.
    fixed: Vec<(String, usize)>,
    /// The offset of the first error so far, where the reading ends.
    end: usize,
    error: Option<ReadError>,
}

impl<'a> Reader<'a> {
    fn stop_at(&mut self, offset: usize, error: ReadError) {
        if offset < self.end {
            self.end = offset;
            self.error = Some(error);
        }
    }

    /// An error other than a syntax error, in the words of CLIPS.
    fn refuse_at(&mut self, offset: usize, text: &str) {
        self.stop_at(offset, ReadError::refused(text));
    }

    /// Like [`Self::refuse_at`], for an error that `assert-string` words as
    /// Ferric does, or that its text cannot have.
    fn refuse_unworded_at(&mut self, offset: usize) {
        self.stop_at(offset, ReadError::Refused(None));
    }

    fn refuse_supplied_slot(&mut self, offset: usize, slot: &str) {
        self.refuse_at(
            offset,
            &format!("[PRNTUTIL5] The slot {slot} has already been parsed."),
        );
    }

    /// Refuse an `expand$` call among the `operands` of a `function` that takes none
    /// and whose form ends at `end`.
    fn refuse_expansion(&mut self, operands: &[&ActionExpr], function: &str, end: usize) {
        if operands.iter().any(|operand| is_expansion(operand)) {
            self.refuse_sequence(function, end);
        }
    }

    fn refuse_sequence(&mut self, function: &str, end: usize) {
        // This error starts no line of its own.
        let text =
            format!("[EXPRNPSR4] $ Sequence operator not a valid argument for {function}.\n");
        self.stop_at(end, ReadError::Refused(Some(text)));
    }

    fn syntax_error_at(&mut self, offset: usize) {
        self.stop_at(offset, ReadError::Syntax);
    }

    /// Whether a field mixes one value and a multifield (PATTERN2). CLIPS finds
    /// other conflicts between constraints only when it has read the whole rule.
    fn is_mixed(&self, field: &Constraint) -> bool {
        mixes_single_and_multifield(self.engine, self.module, field).unwrap_or(false)
    }

    fn source(&mut self, source: Source<'a>) {
        match source {
            Source::Rule(rule) => self.rule(rule),
            Source::Callable(callable) => self.callable(callable),
            Source::Facts(facts) => self.facts(facts),
            Source::Expressions(expressions) => {
                for expression in expressions {
                    self.expression(expression, OPERAND);
                }
            }
            Source::Command(expression) => self.expression(expression, OPERAND),
        }
    }

    fn rule(&mut self, rule: &RuleConstruct) {
        for pattern in &rule.patterns {
            self.pattern(pattern);
        }
        for condition in crate::template_identity::rule_lhs_expressions(rule) {
            match self.engine.interpret_expression(condition, self.module) {
                Ok(expression) => self.expression(&expression, OPERAND),
                Err(error) => {
                    let part = self
                        .engine
                        .expression_before(condition, &error, self.module);
                    let end = part.map_or(error.span.start.offset, |(part, end)| {
                        self.expression(&part, OPERAND);
                        end
                    });
                    self.refuse_unworded_at(end);
                }
            }
        }
        for Action { call } in &rule.actions {
            match &call.args[..] {
                // The parser wraps a control form, constant or variable in a call.
                [action] if expression_span(action) == call.span => {
                    self.expression(action, ACTION);
                }
                _ => self.call(call, ACTION),
            }
        }
    }

    fn pattern(&mut self, pattern: &Pattern) {
        match pattern {
            Pattern::Ordered(pattern) => {
                let explicit = self
                    .engine
                    .resolve_template_id(&pattern.relation, self.module)
                    .is_ok();
                let without_fields =
                    explicit || self.engine.is_initial_fact(&pattern.relation, self.module);
                if without_fields && !pattern.constraints.is_empty()
                    || !explicit && is_qualified(&pattern.relation)
                {
                    self.refuse_unworded_at(pattern.span.start.offset);
                }
                for field in &pattern.constraints {
                    if self.is_mixed(field) {
                        self.refuse_unworded_at(field.span().start.offset);
                    }
                }
            }
            Pattern::Template(pattern) => self.template_pattern(pattern),
            Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => {
                self.pattern(inner);
            }
            Pattern::And(children, _)
            | Pattern::Or(children, _)
            | Pattern::Exists(children, _)
            | Pattern::Forall(children, _)
            | Pattern::Logical(children, _) => {
                for child in children {
                    self.pattern(child);
                }
            }
            Pattern::Test(..) => {}
        }
    }

    fn template_pattern(&mut self, pattern: &TemplatePattern) {
        let Ok(template) = self
            .engine
            .resolve_template_id(&pattern.template, self.module)
        else {
            // The name itself has been read.
            return self.refuse_unworded_at(pattern.span.start.offset + 1);
        };
        let template = &self.engine.template_defs[template];
        let mut seen = HashSet::new();
        let mut is_valid = |slot: &SlotConstraint| {
            template.slot_index(&slot.slot_name).is_some_and(|index| {
                seen.insert(index)
                    && !slot.constraints.iter().any(|field| self.is_mixed(field))
                    && (template.slot_types[index] == SlotType::Multi
                        || Engine::validate_single_field(&slot.constraints).is_ok())
            })
        };
        let invalid = pattern
            .slot_constraints
            .iter()
            .find(|slot| !is_valid(slot))
            .map(|slot| slot.span.start.offset);
        if let Some(offset) = invalid {
            self.refuse_unworded_at(offset);
        }
    }

    fn callable(&mut self, callable: &'a CallableDefinition) {
        if self
            .engine
            .check_callable_name(callable, self.module)
            .is_err()
        {
            return self.refuse_unworded_at(0);
        }
        self.callable = Some(callable);
        let body = match callable {
            CallableDefinition::Function(function) => &function.body,
            CallableDefinition::Method(method) => {
                if validate_defmethod_name(&method.name, &method.span).is_err() {
                    return self.refuse_unworded_at(0);
                }
                let parameters = method.parameters.iter();
                let restrictions = parameters
                    .map(|parameter| (&parameter.type_restrictions, &parameter.query))
                    .chain([(&method.wildcard_type_restrictions, &method.wildcard_query)]);
                let mut read = method.span.start.offset;
                for (classes, restriction) in restrictions {
                    if validate_restriction_classes(classes).is_err() {
                        // The place of the class is not known, but what comes after
                        // the last query names no relation up to there.
                        return self.refuse_unworded_at(read);
                    }
                    if let Some(restriction) = restriction {
                        self.expression(restriction, query(restriction));
                        read = expression_span(restriction).end.offset;
                    }
                }
                if let Some(action) = method.body.first() {
                    if self.is_refused_before_body(method) {
                        self.refuse_unworded_at(expression_span(action).start.offset);
                    }
                }
                &method.body
            }
        };
        for expression in body {
            self.expression(expression, ACTION);
        }
    }

    /// Whether CLIPS rejects a method once it has read the parameters: a query
    /// names an unknown variable or global, or the restrictions are those of a
    /// method with another index.
    fn is_refused_before_body(&self, method: &MethodConstruct) -> bool {
        let Self { engine, module, .. } = *self;
        let existing = engine.method_to_replace(method, module);
        let mut readable = method_parameter_names(method);
        readable.insert(crate::functions::CURRENT_ARGUMENT.to_owned());
        method.index.is_some() && existing.is_some() && existing != method.index
            || engine
                .undefined_global(method_queries(method).collect(), module, true)
                .is_some()
            || method_queries(method)
                .any(|query| check_closed_expression(engine, module, query, &readable).is_err())
    }

    /// A deffacts is read like an assertion of its facts.
    fn facts(&mut self, facts: &[FactBody]) {
        for fact in facts {
            let fields = |values: &[_]| -> Vec<_> {
                values
                    .iter()
                    .filter_map(|value| fact_expression(value, false).ok())
                    .collect()
            };
            let fact = match fact {
                FactBody::Ordered(fact) => FunctionCall {
                    name: fact.relation.clone(),
                    args: fields(&fact.values),
                    span: fact.span,
                },
                FactBody::Template(fact) => {
                    let explicit = self
                        .engine
                        .resolve_template_id(&fact.template, self.module)
                        .is_ok();
                    let slots = fact.slot_values.iter();
                    FunctionCall {
                        name: fact.template.clone(),
                        args: if explicit {
                            slots
                                .map(|slot| {
                                    ActionExpr::FunctionCall(FunctionCall {
                                        name: slot.name.clone(),
                                        args: fields(&slot.values),
                                        span: slot.span,
                                    })
                                })
                                .collect()
                        } else {
                            slots
                                .filter_map(|slot| slot.ordered_expression.as_deref().cloned())
                                .collect()
                        },
                        span: fact.span,
                    }
                }
            };
            let span = fact.span;
            let assertion = FunctionCall {
                name: "assert".to_owned(),
                args: vec![ActionExpr::FunctionCall(fact)],
                span,
            };
            self.call(&assertion, OPERAND);
        }
    }

    fn expression(&mut self, expression: &ActionExpr, place: Place) {
        let operand = place.operand();
        let (operands, body) = operands_and_body(expression);
        let (fixed, repeats) = match expression {
            ActionExpr::FunctionCall(call) => return self.call(call, place),
            ActionExpr::QueryAction {
                name,
                bindings,
                query: predicate,
                body,
                span,
            } => {
                if Engine::validate_query_members(name, bindings, body, span).is_err() {
                    self.syntax_error_at(span.start.offset);
                }
                for restriction in bindings.iter().flat_map(|binding| &binding.restrictions) {
                    self.expression(restriction, operand);
                }
                self.expression(predicate, query(predicate));
                let members = bindings.iter().map(|binding| &binding.variable);
                (members.cloned().collect(), true)
            }
            _ => {
                for expression in operands {
                    self.expression(expression, operand);
                }
                // CLIPS has read the operand or case then, so that an error in it
                // comes first.
                if let Some(operand) =
                    crate::builtin_validation::rejected_iteration_operand(expression)
                {
                    self.syntax_error_at(expression_span(operand).end.offset);
                }
                if let Err((case, text)) = self.engine.duplicate_case(expression, self.module) {
                    self.refuse_at(case.end.offset, &text);
                }
                match expression {
                    ActionExpr::LoopForCount { var_name, .. } => {
                        (var_name.iter().cloned().collect(), true)
                    }
                    ActionExpr::Progn { var_name, .. } => (vec![var_name.clone()], true),
                    ActionExpr::While { .. } => (Vec::new(), true),
                    _ => (Vec::new(), false),
                }
            }
        };
        let outer = self.fixed.len();
        let end = expression_span(expression).end.offset;
        self.expansions_in_form(expression, end);
        self.fixed.extend(fixed.into_iter().map(|name| (name, end)));
        let read = self.end.min(end);
        for action in body {
            let place = Place {
                breaks: place.breaks || repeats,
                ..place
            };
            self.expression(action, place);
        }
        if self.end < read && matches!(expression, ActionExpr::QueryAction { .. }) {
            self.error = Some(ReadError::Syntax);
        }
        self.fixed.truncate(outer);
    }

    /// Refuse an `expand$` call as an operand or action of a control form that ends
    /// at `end`, or as an action of one of its cases. A query takes one as an operand.
    fn expansions_in_form(&mut self, form: &ActionExpr, end: usize) {
        let (operands, body) = operands_and_body(form);
        let name = match form {
            ActionExpr::If { .. } => "if",
            ActionExpr::While { .. } => "while",
            ActionExpr::LoopForCount { .. } => "loop-for-count",
            ActionExpr::Switch { cases, default, .. } => {
                let bodies = cases.iter().map(|(_, body)| body).chain(default);
                for body in bodies {
                    if let Some(last) = body.last() {
                        // At the parenthesis that ends the case.
                        let end = expression_span(last).end.offset + 1;
                        let body: Vec<_> = body.iter().collect();
                        self.refuse_expansion(&body, "progn", end);
                    }
                }
                "switch"
            }
            ActionExpr::Progn { foreach, .. } => field_loop_name(*foreach),
            ActionExpr::QueryAction { .. } if body.iter().any(|action| is_expansion(action)) => {
                // The syntax error of the query follows.
                return self.syntax_error_at(end);
            }
            _ => return,
        };
        self.refuse_expansion(&operands, name, end);
        self.refuse_expansion(&body, "progn", end);
    }

    fn call(&mut self, call: &FunctionCall, place: Place) {
        let Span { start, end, .. } = call.span;
        let name = call.name.as_str();
        // An assertion that stands for the fact of a deffacts or `assert-string` is
        // no call to CLIPS.
        let is_call = !matches!(call.args.first(), Some(ActionExpr::FunctionCall(fact)) if name == "assert" && fact.span == call.span);
        match (name, call.args.first()) {
            ("return", _) if !place.returns => self.refuse_at(
                start.offset,
                "[PRCDRPSR2] The return function is not valid in this context.",
            ),
            ("break", _) if !place.breaks => self.refuse_at(
                start.offset,
                "[PRCDRPSR2] The break function not valid in this context.",
            ),
            ("return", _) if call.args.len() > 1 => {
                self.syntax_error_at(expression_span(&call.args[1]).start.offset);
            }
            ("break", Some(extra)) => {
                self.syntax_error_at(expression_span(extra).start.offset);
            }
            ("bind", Some(ActionExpr::GlobalVariable(global, span)))
                if !self.engine.sees_global(global, self.module) =>
            {
                self.refuse_unworded_at(span.start.offset);
            }
            ("bind", Some(ActionExpr::Variable(variable, _))) => self.bind(variable, place),
            ("bind", target) if !matches!(target, Some(ActionExpr::GlobalVariable(..))) => {
                self.syntax_error_at(start.offset);
            }
            ("assert", None) => self.syntax_error_at(end.offset),
            ("assert", _) => {
                for fact in &call.args {
                    if let ActionExpr::FunctionCall(fact) = fact {
                        self.fact(fact, is_call.then_some(end.offset));
                    }
                }
            }
            ("modify" | "duplicate", _) => self.mutation(call),
            _ => {}
        }
        let calls_itself = self.callable.filter(|callable| {
            self.engine
                .call_reaches(name, self.module, self.module, callable.name())
        });
        let is_known = calls_itself.is_some()
            || is_effect(name)
            || Engine::is_rule_action_wrapper(name)
            || Engine::is_rule_action_builtin(name)
            || self
                .engine
                .is_declared_expression_callable(name, self.module);
        if !is_known {
            return self.refuse_at(
                start.offset,
                &format!("[EXPRNPSR3] Missing function declaration for {name}."),
            );
        }
        // CLIPS checks the arguments once it has read them all.
        let wrong_count = !crate::builtin_validation::expands_sequence(call)
            && match calls_itself {
                Some(CallableDefinition::Function(function)) => crate::functions::count_mismatch(
                    &function.parameters,
                    function.wildcard_parameter.is_some(),
                    call.args.len(),
                )
                .is_some(),
                Some(CallableDefinition::Method(_)) => false,
                None => self
                    .engine
                    .called_deffunction(name, self.module)
                    .is_some_and(|function| function.count_mismatch(call.args.len()).is_some()),
            };
        let refused = || {
            self.engine
                .validate_builtin_call(call, self.module)
                .is_err()
        };
        if wrong_count || calls_itself.is_none() && refused() {
            self.refuse_unworded_at(end.offset);
        }
        let arguments = evaluated_arguments(self.engine, self.module, call);
        if is_call && !Engine::allows_sequence_arguments(name) {
            self.refuse_expansion(&arguments, name, end.offset);
        }
        let place = if name == "progn" {
            place
        } else {
            place.operand()
        };
        for argument in arguments {
            self.expression(argument, place);
        }
    }

    /// The target and the names of the slots of a `modify` or `duplicate`.
    fn mutation(&mut self, call: &FunctionCall) {
        if Engine::validate_mutation_target(call, self.top_level).is_err() {
            let error = match call.args.first() {
                Some(ActionExpr::Literal(literal))
                    if matches!(literal.value, LiteralKind::Integer(_)) =>
                {
                    None
                }
                // This error starts no line of its own.
                _ => Some(format!(
                    "[ARGACCES5] Function {} expected argument #1 to be of type non-void return value\n",
                    call.name
                )),
            };
            self.stop_at(call.span.start.offset, ReadError::Refused(error));
        }
        let mut supplied = HashSet::new();
        for slot in call.args.iter().skip(1) {
            let start = expression_span(slot).start.offset;
            let ActionExpr::FunctionCall(slot) = slot else {
                self.syntax_error_at(start);
                continue;
            };
            if !supplied.insert(slot.name.as_str()) {
                self.refuse_supplied_slot(start, &slot.name);
            }
            if let Some(equals) = misplaced_equals(&slot.args) {
                self.syntax_error_at(equals.start.offset);
            }
        }
    }

    /// The value of a local variable. CLIPS refuses it, if at all, once it has
    /// read the form that does not allow it.
    fn bind(&mut self, variable: &str, place: Place) {
        let variable = variable_name(variable);
        let forms = self.fixed.iter();
        let forms = forms.filter(|(fixed, _)| variable_name(fixed) == variable);
        if let Some(end) = forms.map(|(_, end)| *end).chain(place.query).min() {
            self.refuse_unworded_at(end);
        }
    }

    /// The relation of a fact, and its slots if a deftemplate is defined for it.
    /// `assert` is the end of the call that asserts it, if there is one.
    fn fact(&mut self, fact: &FunctionCall, assert: Option<usize>) {
        let engine = self.engine;
        let name = fact.name.as_str();
        let Ok(template) = engine.resolve_template_id(name, self.module) else {
            if is_qualified(name) {
                self.refuse_at(
                    fact.span.start.offset,
                    "[MODULDEF1] Illegal use of the module specifier.",
                );
            } else if engine.is_initial_fact(name, self.module) {
                if let Some(field) = fact.args.first() {
                    self.slot(name, field, |_| None);
                }
            }
            return;
        };
        let template = &engine.template_defs[template];
        let mut supplied = HashSet::new();
        for field in &fact.args {
            let slot = self.slot(name, field, |slot| template.slot_index(slot));
            let Some((index, slot)) = slot else {
                return;
            };
            let label = &template.slot_names[index];
            if !supplied.insert(index) {
                return self.refuse_supplied_slot(slot.span.start.offset, label);
            }
            let single = template.slot_types[index] == SlotType::Single;
            let values = &slot.args;
            if let Some(equals) = misplaced_equals(values) {
                return self.syntax_error_at(equals.start.offset);
            }
            // CLIPS looks for the end of a single-field slot after it has read one
            // value, and has found any error in that value by then.
            let end = match values.first() {
                Some(value) if single => expression_span(value).end.offset + 1,
                _ => slot.span.end.offset,
            };
            if single && !matches!(&values[..], [value] if !is_multifield(value)) {
                self.refuse_at(
                    end,
                    &format!("[TMPLTDEF2] The single field slot {label} can only contain a single field value."),
                );
            } else if template
                .validate_asserted_slot(index, values, &engine.symbol_table)
                .is_err()
            {
                self.refuse_unworded_at(end);
            }
        }
        let omitted = || (0..template.slot_names.len()).filter(|index| !supplied.contains(index));
        if let Some(end) = assert {
            if omitted().any(|index| template.defaults_to_expansion(index)) {
                self.refuse_sequence("assert", end);
            }
        }
        if let Some(index) = omitted().find(|index| template.requires_value(*index)) {
            self.refuse_at(
                fact.span.end.offset,
                &format!(
                    "[TMPLTRHS1] Slot {} requires a value because of its (default ?NONE) attribute.",
                    template.slot_names[index]
                ),
            );
        }
    }

    /// The slot of a fact of `template` that `field` supplies.
    fn slot<'f>(
        &mut self,
        template: &str,
        field: &'f ActionExpr,
        index: impl FnOnce(&str) -> Option<usize>,
    ) -> Option<(usize, &'f FunctionCall)> {
        let start = expression_span(field).start.offset;
        let ActionExpr::FunctionCall(slot) = field else {
            self.syntax_error_at(start);
            return None;
        };
        let index = index(&slot.name);
        if index.is_none() {
            self.refuse_at(
                start,
                &format!(
                    "[TMPLTDEF1] Invalid slot {} not defined in corresponding deftemplate {template}.",
                    slot.name
                ),
            );
        }
        Some((index?, slot))
    }
}
