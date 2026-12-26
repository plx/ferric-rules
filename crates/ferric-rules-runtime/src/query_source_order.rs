//! Declare ordered relations and resolve literal query targets in source order.
//!
//! Parsing an ordered pattern/assertion makes its relation available before its
//! fields. A later declaration, including one in an unexecuted branch, must not
//! rescue an earlier query reference in the same construct.

use ferric_rules_parser::{
    ActionExpr, Constraint, FactBody, FactValue, FunctionCall, InterpretError, LiteralKind,
    Pattern, RuleConstruct, SExpr, Span,
};

use crate::loader::{method_queries, CallableDefinition, LoadError};
use crate::modules::ModuleId;
use crate::unread_source::{is_in_query_actions, ReadError};
use crate::Engine;

/// Source whose relations are declared together before it is checked.
#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    Rule(&'a RuleConstruct),
    /// The body of a deffunction or defmethod, and a method's queries.
    Callable(&'a CallableDefinition),
    Facts(&'a [FactBody]),
    /// An initializer, a default, a salience, or the fields of a fact.
    Expressions(&'a [ActionExpr]),
    /// A top-level command.
    Command(&'a ActionExpr),
}

struct Event {
    span: Span,
    kind: EventKind,
}

enum EventKind {
    DeclareOrdered(String),
    QueryLiteral(String),
    InvalidExpression(InterpretError),
}

impl Engine {
    /// Declare the relations that `source` names, up to the first error found on
    /// the way.
    pub(crate) fn declare_relations(
        &mut self,
        source: Source<'_>,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        self.declare_relations_until(source, module, usize::MAX)
            .map_err(|(error, _)| error)
    }

    /// Like [`Self::declare_relations`], for the part of `source` before the
    /// offset `end`. Also tell how CLIPS reports the error, if that is known.
    pub(crate) fn declare_relations_until(
        &mut self,
        source: Source<'_>,
        module: ModuleId,
        end: usize,
    ) -> Result<(), (LoadError, Option<ReadError>)> {
        let mut events = Vec::new();
        match source {
            Source::Rule(rule) => self.collect_rule_events(rule, module, &mut events),
            Source::Callable(callable) => {
                let body = match callable {
                    CallableDefinition::Function(function) => &function.body,
                    CallableDefinition::Method(method) => {
                        for query in method_queries(method) {
                            self.collect_expression_query_events(query, module, &mut events);
                        }
                        &method.body
                    }
                };
                for expression in body {
                    self.collect_expression_query_events(expression, module, &mut events);
                }
            }
            Source::Facts(facts) => self.collect_facts_events(facts, module, &mut events),
            Source::Expressions(expressions) => {
                for expression in expressions {
                    self.collect_expression_query_events(expression, module, &mut events);
                }
            }
            Source::Command(expression) => {
                self.collect_expression_query_events(expression, module, &mut events);
            }
        }
        events.retain(|event| event.span.start.offset < end);
        let expressions = match source {
            Source::Expressions(expressions) => expressions,
            Source::Command(expression) => std::slice::from_ref(expression),
            _ => &[],
        };
        self.apply_query_source_events(events, module, expressions)
    }

    /// Salience is not included: it is read and evaluated before the patterns.
    fn collect_rule_events(&self, rule: &RuleConstruct, module: ModuleId, events: &mut Vec<Event>) {
        let mut patterns: Vec<_> = rule.patterns.iter().collect();
        let mut constraints = Vec::new();
        while let Some(pattern) = patterns.pop() {
            match pattern {
                Pattern::Ordered(pattern) => {
                    events.push(Event {
                        span: pattern.span,
                        kind: EventKind::DeclareOrdered(pattern.relation.clone()),
                    });
                    constraints.extend(&pattern.constraints);
                }
                Pattern::Template(pattern) => {
                    // CLIPS takes an unknown name for an ordered relation, whose
                    // fields then cannot be slots. It refuses a qualified one.
                    if !pattern.template.contains("::") {
                        events.push(Event {
                            span: pattern.span,
                            kind: EventKind::DeclareOrdered(pattern.template.clone()),
                        });
                    }
                    constraints.extend(
                        pattern
                            .slot_constraints
                            .iter()
                            .flat_map(|slot| &slot.constraints),
                    );
                }
                Pattern::Test(expression, _) => {
                    self.collect_raw_query_events(expression, module, events);
                }
                Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => {
                    patterns.push(inner);
                }
                Pattern::And(children, _)
                | Pattern::Or(children, _)
                | Pattern::Exists(children, _)
                | Pattern::Forall(children, _)
                | Pattern::Logical(children, _) => patterns.extend(children),
            }
        }
        while let Some(constraint) = constraints.pop() {
            match constraint {
                Constraint::Predicate(expression, _) | Constraint::ReturnValue(expression, _) => {
                    self.collect_raw_query_events(expression, module, events);
                }
                Constraint::Not(inner, _) => constraints.push(inner),
                Constraint::And(children, _) | Constraint::Or(children, _) => {
                    constraints.extend(children);
                }
                _ => {}
            }
        }
        for action in &rule.actions {
            self.collect_call_query_events(&action.call, module, events);
        }
    }

    fn collect_facts_events(&self, facts: &[FactBody], module: ModuleId, events: &mut Vec<Event>) {
        for fact in facts {
            match fact {
                FactBody::Ordered(fact) => {
                    events.push(Event {
                        span: fact.span,
                        kind: EventKind::DeclareOrdered(fact.relation.clone()),
                    });
                    self.collect_fact_value_query_events(&fact.values, module, events);
                }
                FactBody::Template(fact) => {
                    events.push(Event {
                        span: fact.span,
                        kind: EventKind::DeclareOrdered(fact.template.clone()),
                    });
                    let explicit = self.resolve_template_id(&fact.template, module).is_ok();
                    for slot in &fact.slot_values {
                        if explicit {
                            self.collect_fact_value_query_events(&slot.values, module, events);
                        } else if let Some(expression) = &slot.ordered_expression {
                            self.collect_expression_query_events(expression, module, events);
                        }
                    }
                }
            }
        }
    }

    /// The events are those of `expressions`, or of a construct.
    fn apply_query_source_events(
        &mut self,
        mut events: Vec<Event>,
        module: ModuleId,
        expressions: &[ActionExpr],
    ) -> Result<(), (LoadError, Option<ReadError>)> {
        events.sort_by_key(|event| event.span.start.offset);
        for event in events {
            let read_error = |refused| {
                let offset = event.span.start.offset;
                let is_action = |expression| is_in_query_actions(expression, offset);
                Some(if expressions.iter().any(is_action) {
                    ReadError::Syntax
                } else {
                    refused
                })
            };
            match event.kind {
                // A qualified name is a template's, which has been declared, or refused.
                EventKind::DeclareOrdered(name) if name.contains("::") => {}
                EventKind::DeclareOrdered(name) => {
                    self.declare_implicit_template(&name, module)
                        .map_err(|message| {
                            let error = Self::compile_error_at(&event.span, &message);
                            (error, read_error(ReadError::refused(&message)))
                        })?;
                }
                EventKind::QueryLiteral(name) => {
                    self.query_reference(&name, module).map_err(|message| {
                        let error = Self::compile_error_at(&event.span, &message);
                        let text = format!("[PRNTUTIL1] Unable to find deftemplate {name}.\n");
                        (error, read_error(ReadError::Refused(Some(text))))
                    })?;
                }
                EventKind::InvalidExpression(error) => {
                    return Err((LoadError::Interpret(error), None));
                }
            }
        }
        Ok(())
    }

    fn collect_raw_query_events(&self, raw: &SExpr, module: ModuleId, events: &mut Vec<Event>) {
        match self.interpret_expression(raw, module) {
            Ok(expression) => self.collect_expression_query_events(&expression, module, events),
            Err(error) => {
                let mut span = error.span;
                if let Some((part, end)) = self.expression_before(raw, &error, module) {
                    self.collect_expression_query_events(&part, module, events);
                    events.retain(|event| event.span.start.offset < end);
                    span.start.offset = end;
                }
                events.push(Event {
                    span,
                    kind: EventKind::InvalidExpression(error),
                });
            }
        }
    }

    fn collect_expression_query_events(
        &self,
        expression: &ActionExpr,
        module: ModuleId,
        events: &mut Vec<Event>,
    ) {
        let mut pending = vec![expression];
        while let Some(expression) = pending.pop() {
            match expression {
                ActionExpr::FunctionCall(call) => {
                    Self::collect_call_declaration_events(call, events);
                    pending.extend(crate::effects::evaluated_arguments(self, module, call));
                }
                ActionExpr::QueryAction { bindings, .. } => {
                    for restriction in bindings.iter().flat_map(|binding| &binding.restrictions) {
                        if let ActionExpr::Literal(literal) = restriction {
                            if let LiteralKind::Symbol(name) = &literal.value {
                                events.push(Event {
                                    span: literal.span,
                                    kind: EventKind::QueryLiteral(name.clone()),
                                });
                            }
                        }
                    }
                    expression.push_children(&mut pending);
                }
                _ => expression.push_children(&mut pending),
            }
        }
    }

    fn collect_call_query_events(
        &self,
        call: &FunctionCall,
        module: ModuleId,
        events: &mut Vec<Event>,
    ) {
        Self::collect_call_declaration_events(call, events);
        for expression in crate::effects::evaluated_arguments(self, module, call) {
            self.collect_expression_query_events(expression, module, events);
        }
    }

    fn collect_call_declaration_events(call: &FunctionCall, events: &mut Vec<Event>) {
        if call.name == "assert" {
            for argument in &call.args {
                if let ActionExpr::FunctionCall(fact) = argument {
                    events.push(Event {
                        span: fact.span,
                        kind: EventKind::DeclareOrdered(fact.name.clone()),
                    });
                }
            }
        }
    }

    fn collect_fact_value_query_events(
        &self,
        values: &[FactValue],
        module: ModuleId,
        events: &mut Vec<Event>,
    ) {
        for value in values {
            if let FactValue::Expression(expression) = value {
                self.collect_expression_query_events(expression, module, events);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ferric_rules_parser::{
        interpret_constructs, parse_sexprs, Construct, FileId, InterpreterConfig,
    };

    use super::*;
    use crate::EngineConfig;

    fn construct(source: &str) -> Construct {
        let parsed = parse_sexprs(source, FileId(0));
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        let mut interpreted = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        assert!(interpreted.errors.is_empty(), "{:?}", interpreted.errors);
        interpreted.constructs.remove(0)
    }

    #[test]
    fn literal_targets_observe_lexical_pattern_action_and_branch_order() {
        // Pinned CLIPS 6.30 source-order probes reject the first four forms and
        // accept their reversed variants, even an unexecuted asserting branch.
        for (source, valid) in [
            (
                "(defrule r (test (any-factp ((?f item)) TRUE)) (item ?) =>)",
                false,
            ),
            (
                "(defrule r => (any-factp ((?f item)) TRUE) (assert (item)))",
                false,
            ),
            (
                "(defrule r => (if TRUE then (any-factp ((?f item)) TRUE) else (assert (item))))",
                false,
            ),
            (
                "(defrule r (or (test (any-factp ((?f item)) TRUE)) (item)) =>)",
                false,
            ),
            (
                "(defrule r (item ?) (test (any-factp ((?f item)) TRUE)) =>)",
                true,
            ),
            (
                "(defrule r => (assert (item)) (any-factp ((?f item)) TRUE))",
                true,
            ),
            (
                "(defrule r => (if FALSE then (assert (item)) else (any-factp ((?f item)) TRUE)))",
                true,
            ),
            (
                "(defrule r (or (item) (test (any-factp ((?f item)) TRUE))) =>)",
                true,
            ),
        ] {
            let Construct::Rule(rule) = construct(source) else {
                panic!("expected rule")
            };
            let mut engine = Engine::new(EngineConfig::default());
            let module = engine.module_registry.main_module_id();
            let result = engine.declare_relations(Source::Rule(&rule), module);
            assert_eq!(result.is_ok(), valid, "{source}: {result:?}");
        }
    }

    #[test]
    fn own_assert_relation_is_declared_before_initializer_queries() {
        let Construct::Function(function) =
            construct("(deffunction f () (assert (item (any-factp ((?f item)) TRUE))))")
        else {
            panic!("expected function")
        };
        let mut engine = Engine::new(EngineConfig::default());
        let module = engine.module_registry.main_module_id();
        engine
            .declare_relations(Source::Expressions(&function.body), module)
            .unwrap();
        assert!(engine.declares_relation("item", module));
    }

    #[test]
    fn nested_dynamic_symbols_are_not_load_time_references() {
        let Construct::Function(function) = construct(
            "(deffunction f () (any-factp ((?f (create$ later) (if TRUE then later else other))) TRUE))",
        ) else { panic!("expected function") };
        let mut engine = Engine::new(EngineConfig::default());
        let module = engine.module_registry.main_module_id();
        engine
            .declare_relations(Source::Expressions(&function.body), module)
            .unwrap();
        assert!(!engine.declares_relation("later", module));
        assert!(!engine.declares_relation("other", module));
    }

    #[test]
    fn nested_queries_in_restrictions_still_validate_literal_targets() {
        let Construct::Function(function) = construct(
            "(deffunction f () (any-factp ((?f (if (any-factp ((?g missing)) TRUE) then item else other))) TRUE))",
        ) else { panic!("expected function") };
        let mut engine = Engine::new(EngineConfig::default());
        let module = engine.module_registry.main_module_id();
        let error = engine
            .declare_relations(Source::Expressions(&function.body), module)
            .unwrap_err();
        assert!(error.to_string().contains("missing"));
    }

    #[test]
    fn failure_preserves_prior_declarations_and_reports_query_location() {
        let Construct::Rule(rule) = construct(
            "(defrule r\n (known)\n => (any-factp ((?f missing)) TRUE) (assert (later)))",
        ) else {
            panic!("expected rule")
        };
        let mut engine = Engine::new(EngineConfig::default());
        let module = engine.module_registry.main_module_id();
        let error = engine
            .declare_relations(Source::Rule(&rule), module)
            .unwrap_err()
            .to_string();
        assert!(error.contains("missing"), "{error}");
        assert!(error.contains("line 3"), "{error}");
        assert!(engine.declares_relation("known", module));
        assert!(!engine.declares_relation("later", module));
    }

    #[test]
    fn deffacts_relations_precede_their_fields_but_not_earlier_facts() {
        for (source, valid) in [
            ("(deffacts d (item (any-factp ((?f item)) TRUE)))", true),
            (
                "(deffacts d (before (any-factp ((?f later)) TRUE)) (later))",
                false,
            ),
            (
                "(deffacts d (before) (later (any-factp ((?f before)) TRUE)))",
                true,
            ),
        ] {
            let Construct::Facts(facts) = construct(source) else {
                panic!("expected facts")
            };
            let mut engine = Engine::new(EngineConfig::default());
            let module = engine.module_registry.main_module_id();
            let result = engine.declare_relations(Source::Facts(&facts.facts), module);
            assert_eq!(result.is_ok(), valid, "{source}: {result:?}");
        }
    }
}
