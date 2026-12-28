//! Compiled fact initializers shared by source assertions and dormant deffacts.

use std::collections::HashSet;

use ferric_rules_core::{Fact, OrderedFact, Relation, TemplateFact, TemplateId, Value};
use ferric_rules_parser::{
    asserted_relation, interpret_asserted_fields, ActionExpr, Atom, FactBody, FactValue,
    FunctionCall, SExpr, SlotType, Span,
};

use crate::engine::{Engine, FactIdentity};
use crate::evaluator::{self, EvalContext, RuntimeExpr};
use crate::loader::LoadError;
use crate::modules::ModuleId;
use crate::query_source_order::Source;
use crate::unread_source::ReadError;
use crate::variable_validation::CheckedReads;

/// Fact identity is fixed when a definition is registered. Values are evaluated
/// against the current globals and callable definitions whenever it is asserted.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum PreparedFact {
    Ordered {
        relation: Relation,
        fields: Vec<RuntimeExpr>,
    },
    Template {
        template_id: TemplateId,
        slots: Vec<(usize, Vec<RuntimeExpr>)>,
    },
}

impl PreparedFact {
    pub(crate) fn identity(&self) -> FactIdentity {
        match self {
            Self::Ordered { relation, .. } => FactIdentity::Ordered(*relation),
            Self::Template { template_id, .. } => FactIdentity::Template(*template_id),
        }
    }

    pub(crate) fn expressions(&self) -> impl Iterator<Item = &RuntimeExpr> {
        let (ordered, slots): (&[RuntimeExpr], &[(usize, Vec<RuntimeExpr>)]) = match self {
            Self::Ordered { fields, .. } => (fields, &[]),
            Self::Template { slots, .. } => (&[], slots),
        };
        ordered
            .iter()
            .chain(slots.iter().flat_map(|(_, fields)| fields))
    }

    pub(crate) fn all_expressions(&self) -> RuntimeExpressions<'_> {
        RuntimeExpressions {
            pending: self.expressions().collect(),
        }
    }
}

/// Iterative traversal also visits dormant compiled branches. No initializer is
/// executed while checking dependencies or unsupported snapshot values.
pub(crate) struct RuntimeExpressions<'a> {
    pending: Vec<&'a RuntimeExpr>,
}

impl<'a> RuntimeExpressions<'a> {
    pub(crate) fn new(root: &'a RuntimeExpr) -> Self {
        Self {
            pending: vec![root],
        }
    }
}

impl<'a> Iterator for RuntimeExpressions<'a> {
    type Item = &'a RuntimeExpr;

    fn next(&mut self) -> Option<Self::Item> {
        let expression = self.pending.pop()?;
        let mut branches = Vec::new();
        match expression {
            RuntimeExpr::EffectCall { .. }
            | RuntimeExpr::Literal(_)
            | RuntimeExpr::BoundVar { .. }
            | RuntimeExpr::GlobalVar { .. }
            | RuntimeExpr::FailedExpansion(_) => {}
            RuntimeExpr::Call { args, .. } => self.pending.extend(args),
            RuntimeExpr::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                self.pending.push(condition);
                branches.extend([then_branch, else_branch]);
            }
            RuntimeExpr::While {
                condition, body, ..
            } => {
                self.pending.push(condition);
                branches.push(body);
            }
            RuntimeExpr::LoopForCount {
                start, end, body, ..
            } => {
                self.pending.extend([start.as_ref(), end.as_ref()]);
                branches.push(body);
            }
            RuntimeExpr::Progn {
                list_expr, body, ..
            } => {
                self.pending.push(list_expr);
                branches.push(body);
            }
            RuntimeExpr::QueryAction {
                bindings,
                query,
                body,
                ..
            } => {
                self.pending
                    .extend(bindings.iter().flat_map(|binding| &binding.restrictions));
                self.pending.push(query);
                branches.push(body);
            }
            RuntimeExpr::Switch {
                expr,
                cases,
                default,
                ..
            } => {
                self.pending.push(expr);
                for (value, body) in cases {
                    self.pending.push(value);
                    branches.push(body);
                }
                branches.extend(default.iter());
            }
        }
        for branch in branches {
            self.pending
                .extend(branch.iter().filter_map(|(_, runtime)| runtime.as_deref()));
        }
        Some(expression)
    }
}

fn invalid_at(span: Span, message: &str) -> LoadError {
    LoadError::Compile(format!(
        "{message} at line {}, column {}",
        span.start.line, span.start.column
    ))
}

pub(crate) fn expression_span(expression: &ActionExpr) -> Span {
    match expression {
        ActionExpr::Literal(literal) => literal.span,
        ActionExpr::FunctionCall(call) => call.span,
        ActionExpr::Variable(_, span)
        | ActionExpr::GlobalVariable(_, span)
        | ActionExpr::If { span, .. }
        | ActionExpr::While { span, .. }
        | ActionExpr::LoopForCount { span, .. }
        | ActionExpr::Progn { span, .. }
        | ActionExpr::QueryAction { span, .. }
        | ActionExpr::Switch { span, .. } => *span,
    }
}

pub(crate) fn fact_expression(
    value: &FactValue,
    literal_only: bool,
) -> Result<ActionExpr, LoadError> {
    match value {
        FactValue::Literal(literal) => Ok(ActionExpr::Literal(literal.clone())),
        FactValue::Variable(name, span) if !literal_only => {
            Ok(ActionExpr::Variable(name.clone(), *span))
        }
        FactValue::GlobalVariable(name, span) if !literal_only => {
            Ok(ActionExpr::GlobalVariable(name.clone(), *span))
        }
        FactValue::Expression(expression) if !literal_only => Ok((**expression).clone()),
        FactValue::EmptyMultifield(span) => Ok(ActionExpr::FunctionCall(FunctionCall {
            name: "create$".to_owned(),
            args: Vec::new(),
            span: *span,
        })),
        FactValue::Variable(_, span) | FactValue::GlobalVariable(_, span) => Err(invalid_at(
            *span,
            "load-facts requires literal field values",
        )),
        FactValue::Expression(expression) => Err(invalid_at(
            expression_span(expression),
            "load-facts requires literal field values",
        )),
    }
}

/// Whether CLIPS takes a field of a `load-facts` file as a value. It refuses
/// the `=` that would introduce an expression.
fn is_literal(field: &SExpr) -> bool {
    match field.as_atom() {
        Some(Atom::Symbol(symbol)) => symbol != "=",
        Some(Atom::Integer(_) | Atom::Float(_) | Atom::String(_) | Atom::InstanceName(_)) => true,
        Some(
            Atom::SingleVar(_)
            | Atom::MultiVar(_)
            | Atom::GlobalVar(_)
            | Atom::MultiGlobalVar(_)
            | Atom::Connective(_),
        )
        | None => false,
    }
}

impl Engine {
    pub(crate) fn prepare_fact_body(
        &mut self,
        body: &FactBody,
        literal_only: bool,
    ) -> Result<PreparedFact, LoadError> {
        let module = self.module_registry.current_module();
        match body {
            FactBody::Ordered(fact) => {
                if let Some(template_id) = self.initializer_template(&fact.relation, module)? {
                    if !fact.values.is_empty() {
                        return Err(invalid_at(fact.span, "template facts require named slots"));
                    }
                    return self.prepare_template_initializer(
                        template_id,
                        &[],
                        fact.span,
                        module,
                        false,
                    );
                }
                let has_fields = !fact.values.is_empty();
                self.check_relation(&fact.relation, has_fields, module, &fact.span)?;
                let fields = fact
                    .values
                    .iter()
                    .map(|value| fact_expression(value, literal_only))
                    .collect::<Result<Vec<_>, _>>()?;
                self.prepare_ordered_initializer(&fact.relation, &fields, module, false)
            }
            FactBody::Template(fact) => {
                if let Some(template_id) = self.initializer_template(&fact.template, module)? {
                    let slots = fact
                        .slot_values
                        .iter()
                        .map(|slot| {
                            Ok(ActionExpr::FunctionCall(FunctionCall {
                                name: slot.name.clone(),
                                args: slot
                                    .values
                                    .iter()
                                    .map(|value| fact_expression(value, literal_only))
                                    .collect::<Result<Vec<_>, LoadError>>()?,
                                span: slot.span,
                            }))
                        })
                        .collect::<Result<Vec<_>, LoadError>>()?;
                    self.prepare_template_initializer(template_id, &slots, fact.span, module, false)
                } else {
                    self.check_relation(&fact.template, true, module, &fact.span)?;
                    if literal_only {
                        // `load-facts` has no ordered-expression reading of slot lists.
                        return Err(invalid_at(
                            fact.span,
                            &format!("unknown template `{}`", fact.template),
                        ));
                    }
                    let fields = fact
                        .slot_values
                        .iter()
                        .map(|slot| {
                            slot.ordered_expression.as_deref().cloned().ok_or_else(|| {
                                invalid_at(
                                    slot.span,
                                    "invalid expression in ordered fact initializer",
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    self.prepare_ordered_initializer(&fact.template, &fields, module, false)
                }
            }
        }
    }

    /// The offset just past the start of the last token that CLIPS reads of a
    /// fact `load-facts` rejects, or `None` if it reads all of `fact`.
    ///
    /// CLIPS checks a fact as it reads it, while Ferric has the whole fact
    /// first. `fact` may also be cut short by the end of the file.
    pub(crate) fn rejected_fact_end(&self, fact: &SExpr) -> Option<usize> {
        let stop_at = |token: &SExpr| Some(token.span().start.offset + 1);
        let (relation, fields) = fact.as_list()?.split_first()?;
        let Some(name) = relation.as_symbol() else {
            return stop_at(relation);
        };
        let Ok(template) = self.initializer_template(name, self.module_registry.current_module())
        else {
            return stop_at(relation);
        };
        let Some(template) = template.map(|id| &self.template_defs[id]) else {
            let has_slots = self.is_initial_fact(name, self.module_registry.current_module());
            return fields
                .iter()
                .find(|field| has_slots || !is_literal(field))
                .and_then(stop_at);
        };
        let mut seen = HashSet::new();
        for slot in fields {
            let Some((label, values)) = slot.as_list().and_then(<[_]>::split_first) else {
                return stop_at(slot);
            };
            let index = label
                .as_symbol()
                .and_then(|name| template.slot_index(name))
                .filter(|index| seen.insert(*index));
            let Some(index) = index else {
                return stop_at(label);
            };
            let single = template.slot_types[index] == SlotType::Single;
            let unusable = values
                .iter()
                .enumerate()
                .find(|(position, value)| (single && *position > 0) || !is_literal(value));
            if let Some((_, token)) = unusable {
                return stop_at(token);
            }
            // Only the end of a slot shows that it is empty or holds a value
            // its constraints refuse.
            let refused = (single && values.is_empty())
                || interpret_asserted_fields(values, &|_| false).is_ok_and(|values| {
                    template
                        .validate_supplied_slot(index, &values, &self.symbol_table)
                        .is_err()
                });
            if refused {
                return Some(slot.span().end.offset);
            }
        }
        None
    }

    /// Source assertions retain raw slot wrappers so slots named `if`, for
    /// example, do not pass through special-form expression interpretation.
    pub(crate) fn prepare_assertion(
        &mut self,
        expression: &SExpr,
    ) -> Result<PreparedFact, LoadError> {
        let fields = expression
            .as_list()
            .filter(|fields| !fields.is_empty())
            .ok_or_else(|| LoadError::InvalidAssert("expected nonempty fact list".to_owned()))?;
        let name = asserted_relation(&fields[0])
            .map_err(|error| LoadError::InvalidAssert(error.to_string()))?;
        let module = self.module_registry.current_module();
        let templates = |name: &str| self.resolve_template_id(name, module).is_ok();
        if let Some(template_id) = self.initializer_template(name, module)? {
            let slots = fields[1..]
                .iter()
                .map(|slot| {
                    let values = slot
                        .as_list()
                        .filter(|values| !values.is_empty())
                        .ok_or_else(|| invalid_at(slot.span(), "expected named slot list"))?;
                    let name = values[0].as_symbol().ok_or_else(|| {
                        invalid_at(values[0].span(), "slot name must be a symbol")
                    })?;
                    Ok(ActionExpr::FunctionCall(FunctionCall {
                        name: name.to_owned(),
                        args: interpret_asserted_fields(&values[1..], &templates)
                            .map_err(LoadError::Interpret)?,
                        span: slot.span(),
                    }))
                })
                .collect::<Result<Vec<_>, LoadError>>()?;
            self.prepare_template_initializer(template_id, &slots, expression.span(), module, true)
        } else {
            self.check_relation(name, fields.len() > 1, module, &fields[0].span())?;
            let values = interpret_asserted_fields(&fields[1..], &templates)
                .map_err(LoadError::Interpret)?;
            self.prepare_ordered_initializer(name, &values, module, true)
        }
    }

    fn initializer_template(
        &self,
        name: &str,
        module: ModuleId,
    ) -> Result<Option<TemplateId>, LoadError> {
        self.asserted_template(name, module).map_err(|_| {
            LoadError::Compile(self.resolve_template_reference(name, module).unwrap_err())
        })
    }

    pub(crate) fn prepare_default_expressions(
        &mut self,
        expressions: &[ActionExpr],
        module: ModuleId,
    ) -> Result<Vec<RuntimeExpr>, LoadError> {
        self.reading(Source::Expressions(expressions), module, |engine| {
            expressions
                .iter()
                .map(|expression| engine.prepare_field(expression, module, false))
                .collect()
        })
    }

    /// Prepare the text of an `eval` or `assert-string`. If CLIPS finds an error
    /// while it reads the text, also tell what kind of error comes first.
    pub(crate) fn prepare_eval_expression(
        &mut self,
        expression: &ActionExpr,
        module: ModuleId,
    ) -> Result<RuntimeExpr, (LoadError, Option<ReadError>)> {
        // As when loading source, parsing an assertion declares its implied
        // template, whether or not the assertion runs.
        let source = Source::Expressions(std::slice::from_ref(expression));
        self.reading_first_error(source, module, |engine| {
            engine.prepare_field(expression, module, false)
        })
    }

    /// Host root expressions and defglobal initializers have fresh, mutable
    /// locals. Unlike dormant fact initializers and dynamic eval, ordinary local
    /// reads are resolved at run time, so preceding effects survive a later
    /// unbound-variable error. `context` names the expression in errors, and
    /// `top_level` says whether it is a command.
    pub(crate) fn prepare_root_expression(
        &mut self,
        expression: &ActionExpr,
        module: ModuleId,
        context: &str,
        top_level: bool,
    ) -> Result<RuntimeExpr, LoadError> {
        let source = if top_level {
            Source::Command(expression)
        } else {
            Source::Expressions(std::slice::from_ref(expression))
        };
        self.reading(source, module, |engine| {
            engine.check_asserted_facts(expression, module)?;
            engine.prepare_declared_root(expression, module, context, top_level)
        })
    }

    fn prepare_declared_root(
        &mut self,
        expression: &ActionExpr,
        module: ModuleId,
        context: &str,
        top_level: bool,
    ) -> Result<RuntimeExpr, LoadError> {
        self.refuse_return(expression, module)?;
        crate::callable_validation::validate_iterator_binds_with_templates(
            std::slice::from_ref(expression),
            &|name| self.resolve_template_id(name, module).is_ok(),
        )
        .map_err(|(span, message)| invalid_at(span, &message))?;
        crate::callable_validation::validate_breaks_with_templates(
            std::slice::from_ref(expression),
            &|name| self.resolve_template_id(name, module).is_ok(),
        )
        .map_err(|(span, message)| invalid_at(span, &message))?;
        self.validate_expression_query_declarations(expression, module, None)?;
        self.validate_fact_mutations(vec![expression], module, top_level)?;
        // As in a fact initializer, only a `bind` needs the global at once.
        self.validate_global_references(vec![expression], module, false)?;
        crate::variable_validation::check_body(
            self,
            module,
            std::iter::once(expression),
            &HashSet::new(),
            CheckedReads::ResultQueries,
        )
        .map_err(|undefined| undefined.into_error(context))?;
        self.validate_action_expr_as_expression(expression, module, context, &HashSet::new())?;
        evaluator::from_action_expr(expression, &mut self.symbol_table, &self.config)
            .map_err(|error| invalid_at(expression_span(expression), &error.to_string()))
    }

    pub(crate) fn prepare_salience_expression(
        &mut self,
        expression: &ActionExpr,
        module: ModuleId,
    ) -> Result<RuntimeExpr, LoadError> {
        self.check_asserted_facts(expression, module)?;
        self.refuse_return(expression, module)?;
        // Salience is evaluated immediately. An unbound local fails when read,
        // preserving any preceding expression effects, as CLIPS does.
        crate::callable_validation::validate_iterator_binds_with_templates(
            std::slice::from_ref(expression),
            &|name| self.resolve_template_id(name, module).is_ok(),
        )
        .map_err(|(span, message)| invalid_at(span, &message))?;
        crate::callable_validation::validate_breaks_with_templates(
            std::slice::from_ref(expression),
            &|name| self.resolve_template_id(name, module).is_ok(),
        )
        .map_err(|(span, message)| invalid_at(span, &message))?;
        self.validate_expression_query_declarations(expression, module, None)?;
        self.validate_fact_mutations(vec![expression], module, false)?;
        self.validate_action_expr_as_expression(expression, module, "salience", &HashSet::new())?;
        evaluator::from_action_expr(expression, &mut self.symbol_table, &self.config)
            .map_err(|error| LoadError::Compile(format!("salience: {error}")))
    }

    /// Refuse a `return` in an expression that no callable or rule runs.
    fn refuse_return(&self, root: &ActionExpr, module: ModuleId) -> Result<(), LoadError> {
        let mut pending = vec![root];
        while let Some(expression) = pending.pop() {
            match expression {
                ActionExpr::FunctionCall(call) => {
                    if call.name == "return" {
                        return Err(invalid_at(
                            call.span,
                            "[PRCDRPSR2] The return function is not valid in this context.",
                        ));
                    }
                    pending.extend(crate::effects::evaluated_arguments(self, module, call));
                }
                expression => expression.push_children(&mut pending),
            }
        }
        Ok(())
    }

    /// Top-level assertions report unbound local reads when they are evaluated
    /// (CLIPS `[EVALUATN1]`); dormant deffacts reject every local read at load.
    fn prepare_field(
        &mut self,
        expression: &ActionExpr,
        module: ModuleId,
        allow_local_reads: bool,
    ) -> Result<RuntimeExpr, LoadError> {
        self.refuse_return(expression, module)?;
        self.check_asserted_facts(expression, module)?;
        if !allow_local_reads {
            crate::variable_validation::check_closed_expression(
                self,
                module,
                expression,
                &HashSet::new(),
            )
            .map_err(|undefined| undefined.into_error("fact initializer"))?;
        }
        // Reading an undefined global waits until the field is evaluated, but
        // CLIPS resolves a `bind` target when it parses the call.
        self.validate_global_references(vec![expression], module, false)?;
        crate::callable_validation::validate_iterator_binds_with_templates(
            std::slice::from_ref(expression),
            &|name| self.resolve_template_id(name, module).is_ok(),
        )
        .map_err(|(span, message)| invalid_at(span, &message))?;
        crate::callable_validation::validate_breaks_with_templates(
            std::slice::from_ref(expression),
            &|name| self.resolve_template_id(name, module).is_ok(),
        )
        .map_err(|(span, message)| invalid_at(span, &message))?;
        self.validate_expression_query_declarations(expression, module, None)?;
        // Only the fields of a top-level assertion are a top-level command.
        self.validate_fact_mutations(vec![expression], module, allow_local_reads)?;
        self.validate_action_expr_as_expression(
            expression,
            module,
            "fact initializer",
            &HashSet::new(),
        )?;
        evaluator::from_action_expr(expression, &mut self.symbol_table, &self.config)
            .map_err(|error| LoadError::Compile(format!("fact initializer: {error}")))
    }

    fn prepare_ordered_initializer(
        &mut self,
        name: &str,
        fields: &[ActionExpr],
        module: ModuleId,
        allow_local_reads: bool,
    ) -> Result<PreparedFact, LoadError> {
        let relation = Relation {
            name: self
                .symbol_table
                .intern_symbol(name, self.config.string_encoding)
                .map_err(|error| LoadError::Engine(error.into()))?,
            module: self
                .declare_implicit_template(name, module)
                .map_err(LoadError::Compile)?,
        };
        let fields = self.prepare_fields(fields, module, allow_local_reads)?;
        Ok(PreparedFact::Ordered { relation, fields })
    }

    /// Declare the relations that the fields of a fact or slot name, and
    /// prepare them.
    fn prepare_fields(
        &mut self,
        fields: &[ActionExpr],
        module: ModuleId,
        allow_local_reads: bool,
    ) -> Result<Vec<RuntimeExpr>, LoadError> {
        // Literals cannot declare relations, read variables or invoke a
        // callable. Slot constraints were checked before preparing fields.
        // Still convert them in source order, including encoding errors.
        if fields
            .iter()
            .all(|field| matches!(field, ActionExpr::Literal(_)))
        {
            return fields
                .iter()
                .map(|field| {
                    let ActionExpr::Literal(literal) = field else {
                        unreachable!()
                    };
                    evaluator::literal_to_value(
                        &literal.value,
                        &mut self.symbol_table,
                        &self.config,
                    )
                    .map(RuntimeExpr::Literal)
                    .map_err(|error| LoadError::Compile(format!("fact initializer: {error}")))
                })
                .collect();
        }
        self.reading(Source::Expressions(fields), module, |engine| {
            fields
                .iter()
                .map(|expression| engine.prepare_field(expression, module, allow_local_reads))
                .collect()
        })
    }

    fn prepare_template_initializer(
        &mut self,
        template_id: TemplateId,
        slots: &[ActionExpr],
        span: Span,
        module: ModuleId,
        allow_local_reads: bool,
    ) -> Result<PreparedFact, LoadError> {
        let template = self.template_defs[template_id].clone();
        let validated = self.validate_asserted_slots(&template, slots, &span)?;
        // Validation rejects duplicate slots, so equal lengths mean every
        // slot is supplied and there are no defaults to check.
        if validated.len() < template.defaults.len() {
            let assigned: HashSet<_> = validated.iter().map(|(index, _)| *index).collect();
            for (index, default) in template.defaults.iter().enumerate() {
                if !assigned.contains(&index) && template.dynamic_defaults[index].is_none() {
                    template
                        .validate_slot(index, default)
                        .map_err(|message| invalid_at(span, &message))?;
                }
            }
        }
        let slots = validated
            .into_iter()
            .map(|(index, slot)| {
                let fields = self.prepare_fields(&slot.args, module, allow_local_reads)?;
                Ok((index, fields))
            })
            .collect::<Result<Vec<_>, LoadError>>()?;
        Ok(PreparedFact::Template { template_id, slots })
    }

    /// Flush evaluation output before returning either a value or an error.
    /// A failed initializer never publishes a partially assembled fact.
    pub(crate) fn evaluate_prepared_fact(
        &mut self,
        fact: &PreparedFact,
        module: ModuleId,
    ) -> Result<Fact, String> {
        self.evaluate_prepared_fact_with_locals(
            fact,
            module,
            &mut evaluator::CallableLocals::default(),
        )
    }

    pub(crate) fn evaluate_prepared_fact_with_locals(
        &mut self,
        fact: &PreparedFact,
        module: ModuleId,
        locals: &mut evaluator::CallableLocals,
    ) -> Result<Fact, String> {
        self.active_fact_initializers += 1;
        let result = self.evaluate_prepared_fact_inner(fact, module, locals);
        self.active_fact_initializers -= 1;
        for (channel, text) in self.globals.take_printout_events() {
            self.router.write(&channel, &text);
        }
        result
    }

    fn evaluate_prepared_fact_inner(
        &mut self,
        fact: &PreparedFact,
        module: ModuleId,
        locals: &mut evaluator::CallableLocals,
    ) -> Result<Fact, String> {
        let template = match fact {
            PreparedFact::Template { template_id, .. } => Some(
                self.template_defs
                    .get(*template_id)
                    .cloned()
                    .ok_or_else(|| "fact initializer references an unknown template".to_owned())?,
            ),
            PreparedFact::Ordered { .. } => None,
        };
        let bindings = ferric_rules_core::binding::BindingSet::new();
        let var_map = ferric_rules_core::binding::VarMap::new();
        let (call_depth, expression_depth) = self.eval_depth_floor;
        let mut ctx = crate::evaluator::EvalContext {
            global_module: None,
            current_module: module,
            engine: self,
            bindings: &bindings,
            var_map: &var_map,
            callable_locals: Some(locals),
            call_depth,
            expression_depth,
            method_chain: None,
            compact_fact_bindings: None,
            allow_engine_effects: true,
        };
        let evaluate_fields = |ctx: &mut EvalContext<'_>, expressions: &[RuntimeExpr]| {
            // Fill the ordered fact's inline storage directly. The values
            // (including multifield expansions) are evaluated on every reset.
            let mut fields = smallvec::SmallVec::new();
            for expression in expressions {
                match evaluator::eval(ctx, expression).map_err(|error| error.to_string())? {
                    Value::Multifield(values) => fields.extend(values.as_slice().iter().cloned()),
                    Value::Void => {}
                    value => fields.push(value),
                }
            }
            Ok::<_, String>(fields)
        };
        match fact {
            PreparedFact::Ordered { relation, fields } => Ok(Fact::Ordered(OrderedFact {
                relation: *relation,
                fields: evaluate_fields(&mut ctx, fields)?,
            })),
            PreparedFact::Template { template_id, slots } => {
                let template = template.expect("template resolved above");
                let values = crate::template_defaults::prepared_sources(&template, slots)
                    .and_then(|sources| {
                        crate::template_defaults::evaluate_slots(&mut ctx, &template, sources)
                    })
                    .map_err(|error| match error.failure {
                        crate::template_defaults::SlotFailure::Invalid(reason) => reason,
                        // Initializers evaluate at a root, as `evaluator::eval` does.
                        crate::template_defaults::SlotFailure::Eval(error) => {
                            evaluator::contain_control_signals(error).to_string()
                        }
                    })?;
                Ok(Fact::Template(TemplateFact {
                    template_id: *template_id,
                    slots: values.into_boxed_slice(),
                }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Engine, EngineConfig};

    #[test]
    fn dormant_queries_keep_their_template_dependencies_live() {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(
                "(deftemplate item (slot n))
             (deffacts seed (probe ready (if FALSE then (any-factp ((?f item)) TRUE) else FALSE)))",
            )
            .unwrap();
        assert!(engine
            .load_str("(deftemplate item (slot replacement))")
            .is_err());
        assert!(engine.find_facts("probe").unwrap().is_empty());
        engine.reset().unwrap();
        assert_eq!(engine.find_facts("probe").unwrap().len(), 1);
    }

    #[test]
    fn pending_deffacts_queries_keep_a_template_live_in_the_same_load() {
        let mut engine = Engine::new(EngineConfig::default());
        assert!(engine
            .load_str(
                "(deftemplate item (slot n))
             (deffacts seed (probe ready (if FALSE then (any-factp ((?f item)) TRUE) else FALSE)))
             (deftemplate item (slot replacement))",
            )
            .is_err());
        engine.reset().unwrap();
        assert_eq!(engine.find_facts("probe").unwrap().len(), 1);
    }

    #[test]
    fn literal_fields_keep_constraints_and_failed_replacement_is_atomic() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(
                "(deftemplate row (slot id (type INTEGER)) (multislot tags))
             (deffacts seed (row (tags a b) (id 7)))",
            )
            .unwrap();
        for slots in ["(id bad) (tags ok)", "(id 1) (id 2)", "(id 1) (missing 2)"] {
            assert!(engine
                .load_str(&format!("(deffacts seed (row {slots}))"))
                .is_err());
            engine.reset().unwrap();
            let rows: Vec<_> = engine
                .facts()
                .unwrap()
                .filter(|(_, fact)| matches!(fact, super::Fact::Template(_)))
                .collect();
            assert_eq!(rows.len(), 1);
            assert!(matches!(
                engine.get_fact_slot_by_name(rows[0].0, "id").unwrap(),
                super::Value::Integer(7)
            ));
        }
    }

    #[test]
    fn shared_seed_expressions_are_evaluated_afresh_on_each_reset() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(
                "(defglobal ?*n* = 7)
             (deftemplate row (slot id) (slot value (default-dynamic (+ ?*n* 1))))
             (deffacts seed (row (id 1)) (row (id 2) (value (+ 1 2))))",
            )
            .unwrap();
        for n in [7, 11] {
            engine.load_str(&format!("(defglobal ?*n* = {n})")).unwrap();
            engine.reset().unwrap();
            let rows: Vec<_> = engine
                .facts()
                .unwrap()
                .filter(|(_, fact)| matches!(fact, super::Fact::Template(_)))
                .collect();
            let mut values = rows
                .iter()
                .map(|(id, _)| {
                    let super::Value::Integer(n) =
                        engine.get_fact_slot_by_name(*id, "value").unwrap()
                    else {
                        panic!()
                    };
                    *n
                })
                .collect::<Vec<_>>();
            values.sort_unstable();
            assert_eq!(values, [3, n + 1]);
        }
    }

    #[test]
    fn empty_assertions_are_errors() {
        let mut engine = Engine::new(EngineConfig::default());
        assert!(engine.load_str("(assert)").is_err());
        assert_eq!(engine.facts().unwrap().count(), 0);
    }
}
