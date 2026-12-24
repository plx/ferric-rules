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

use std::collections::HashSet;

use ferric_rules_parser::{
    ActionExpr, Constraint, FactBody, FunctionCall, MethodConstruct, Pattern, RuleConstruct,
    SlotConstraint, SlotType, Span, TemplatePattern,
};

use crate::asserted_facts::misplaced_equals;
use crate::effects::{evaluated_arguments, is_effect};
use crate::fact_initializer::{expression_span, fact_expression};
use crate::loader::{
    method_parameter_names, method_queries, operands_and_body, CallableDefinition, LoadError,
};
use crate::modules::ModuleId;
use crate::pattern_checks::mixes_single_and_multifield;
use crate::query_source_order::Source;
use crate::variable_validation::{check_closed_expression, variable_name};
use crate::Engine;

impl Engine {
    /// Declare the relations that `source` names and then check it. If that
    /// fails, only the relations that CLIPS reads before the error stay declared.
    pub(crate) fn reading<T>(
        &mut self,
        source: Source<'_>,
        module: ModuleId,
        check: impl FnOnce(&mut Self) -> Result<T, LoadError>,
    ) -> Result<T, LoadError> {
        let declared = self.template_declarations.len();
        let outcome = self
            .declare_relations(source, module)
            .and_then(|()| check(self));
        if outcome.is_err() {
            self.forget_unread(source, module, declared);
        }
        outcome
    }

    /// Of the relations that the rejected `source` declared, all after the first
    /// `declared` declarations, keep those that CLIPS reads before the error.
    pub(crate) fn forget_unread(&mut self, source: Source<'_>, module: ModuleId, declared: usize) {
        let mut reader = Reader {
            engine: self,
            module,
            callable: None,
            top_level: matches!(source, Source::Command(_)),
            fixed: Vec::new(),
            end: usize::MAX,
        };
        reader.source(source);
        let end = reader.end;
        self.withdraw_declarations(declared);
        // A query of a missing deftemplate is another error that ends the reading.
        let _ = self.declare_relations_until(source, module, end);
    }
}

/// What the place of an expression allows.
#[derive(Clone, Copy)]
struct Place {
    returns: bool,
    breaks: bool,
    /// Whether `bind` may set a local variable.
    binds: bool,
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
    binds: true,
};

/// A query of a method parameter.
const METHOD_QUERY: Place = Place {
    binds: false,
    ..OPERAND
};

/// CLIPS refuses a module qualifier on a relation (MODULDEF1). Ferric accepts one
/// that leads to a deftemplate.
fn is_qualified(relation: &str) -> bool {
    relation.contains("::")
}

/// Whether a field mixes one value and a multifield (PATTERN2). CLIPS finds other
/// conflicts between constraints only when it has read the whole rule.
fn is_mixed(engine: &Engine, module: ModuleId, field: &Constraint) -> bool {
    mixes_single_and_multifield(engine, module, field).unwrap_or(false)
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
    /// set.
    fixed: Vec<String>,
    /// The offset of the first error so far.
    end: usize,
}

impl<'a> Reader<'a> {
    fn stop_at(&mut self, offset: usize) {
        self.end = self.end.min(offset);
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
            if let Ok(expression) = self.engine.interpret_expression(condition, self.module) {
                self.expression(&expression, OPERAND);
            }
        }
        for action in &rule.actions {
            if Engine::is_rule_action_wrapper(&action.call.name) {
                for expression in &action.call.args {
                    self.expression(expression, ACTION);
                }
            } else {
                self.call(&action.call, ACTION);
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
                if explicit && !pattern.constraints.is_empty()
                    || !explicit && is_qualified(&pattern.relation)
                {
                    self.stop_at(pattern.span.start.offset);
                }
                for field in &pattern.constraints {
                    if is_mixed(self.engine, self.module, field) {
                        self.stop_at(field.span().start.offset);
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
            return self.stop_at(pattern.span.start.offset + 1);
        };
        let template = &self.engine.template_defs[template];
        let mut seen = HashSet::new();
        let mut is_valid = |slot: &SlotConstraint| {
            template.slot_index(&slot.slot_name).is_some_and(|index| {
                seen.insert(index)
                    && !slot
                        .constraints
                        .iter()
                        .any(|field| is_mixed(self.engine, self.module, field))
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
            self.stop_at(offset);
        }
    }

    fn callable(&mut self, callable: &'a CallableDefinition) {
        if self
            .engine
            .check_callable_name(callable, self.module)
            .is_err()
        {
            return self.stop_at(0);
        }
        self.callable = Some(callable);
        let body = match callable {
            CallableDefinition::Function(function) => &function.body,
            CallableDefinition::Method(method) => {
                for query in method_queries(method) {
                    self.expression(query, METHOD_QUERY);
                }
                if let Some(action) = method.body.first() {
                    if self.is_refused_before_body(method) {
                        self.stop_at(expression_span(action).start.offset);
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
        let operand = Place {
            binds: place.binds,
            ..OPERAND
        };
        let (operands, body) = operands_and_body(expression);
        let (fixed, repeats) = match expression {
            ActionExpr::FunctionCall(call) => return self.call(call, place),
            ActionExpr::QueryAction {
                name,
                bindings,
                query,
                body,
                span,
            } => {
                if Engine::validate_query_members(name, bindings, body, span).is_err() {
                    self.stop_at(span.start.offset);
                }
                for restriction in bindings.iter().flat_map(|binding| &binding.restrictions) {
                    self.expression(restriction, operand);
                }
                let predicate = Place {
                    binds: false,
                    ..operand
                };
                self.expression(query, predicate);
                let members = bindings.iter().map(|binding| &binding.variable);
                (members.cloned().collect(), true)
            }
            _ => {
                if crate::builtin_validation::validate_iteration(expression).is_err() {
                    self.stop_at(expression_span(expression).start.offset);
                }
                for expression in operands {
                    self.expression(expression, operand);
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
        self.fixed.extend(fixed);
        for action in body {
            let place = Place {
                breaks: place.breaks || repeats,
                ..place
            };
            self.expression(action, place);
        }
        self.fixed.truncate(outer);
    }

    fn call(&mut self, call: &FunctionCall, place: Place) {
        let Span { start, end, .. } = call.span;
        let name = call.name.as_str();
        match (name, call.args.first()) {
            ("return", _) if !place.returns => self.stop_at(start.offset),
            ("break", _) if !place.breaks => self.stop_at(start.offset),
            ("bind", Some(ActionExpr::GlobalVariable(global, span)))
                if !self.engine.sees_global(global, self.module) =>
            {
                self.stop_at(span.start.offset);
            }
            ("bind", Some(ActionExpr::Variable(variable, _)))
                if !place.binds || self.is_fixed(variable) =>
            {
                self.stop_at(end.offset);
            }
            ("assert", _) => {
                for fact in &call.args {
                    if let ActionExpr::FunctionCall(fact) = fact {
                        self.fact(fact);
                    }
                }
            }
            ("modify" | "duplicate", _) => {
                if Engine::validate_mutation_target(call, self.top_level).is_err() {
                    self.stop_at(start.offset);
                } else if Engine::validate_mutation_slots(call).is_err() {
                    self.stop_at(end.offset);
                }
            }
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
            return self.stop_at(start.offset);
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
            self.stop_at(end.offset);
        }
        let arguments = if name == "progn" {
            place
        } else {
            Place {
                binds: place.binds,
                ..OPERAND
            }
        };
        for argument in evaluated_arguments(self.engine, self.module, call) {
            self.expression(argument, arguments);
        }
    }

    fn is_fixed(&self, variable: &str) -> bool {
        let variable = variable_name(variable);
        self.fixed
            .iter()
            .any(|fixed| variable_name(fixed) == variable)
    }

    /// The relation of a fact, and its slots if a deftemplate is defined for it.
    fn fact(&mut self, fact: &FunctionCall) {
        let Ok(template) = self.engine.resolve_template_id(&fact.name, self.module) else {
            if is_qualified(&fact.name) {
                self.stop_at(fact.span.start.offset);
            }
            return;
        };
        let template = &self.engine.template_defs[template];
        let mut supplied = HashSet::new();
        let mut is_valid = |slot: &ActionExpr| {
            template
                .slot_overrides(std::slice::from_ref(slot))
                .is_ok_and(|slots| {
                    slots.iter().all(|(index, slot)| {
                        supplied.insert(*index)
                            && misplaced_equals(&slot.args).is_none()
                            && template
                                .validate_asserted_slot(
                                    *index,
                                    &slot.args,
                                    &self.engine.symbol_table,
                                )
                                .is_ok()
                    })
                })
        };
        if let Some(slot) = fact.args.iter().find(|slot| !is_valid(slot)) {
            return self.stop_at(expression_span(slot).start.offset);
        }
        if (0..template.slot_names.len())
            .any(|index| template.requires_value(index) && !supplied.contains(&index))
        {
            self.stop_at(fact.span.end.offset);
        }
    }
}
