//! Slot evaluation shared by source assertions, dormant seeds, and host assertions.

use ferric_rules_core::binding::{BindingSet, VarMap};
use ferric_rules_core::Value;
use ferric_rules_parser::{ActionExpr, FunctionCall, SlotType};

use crate::evaluator::{self, CallableLocals, EvalContext, EvalError, RuntimeExpr};
use crate::fact_initializer::{PreparedFact, RuntimeExpressions};
use crate::modules::ModuleId;
use crate::templates::{DynamicSlotDefault, RegisteredTemplate};
use crate::Engine;

/// Where one slot's value comes from. Callers list one source per slot in
/// declaration order, so explicit fields and omitted defaults interleave.
pub(crate) enum SlotSource<'a> {
    /// A host value the caller has already checked against the slot.
    Supplied(Value),
    /// The runtime expressions of a deffacts slot or an assertion's slot.
    Exprs(&'a [RuntimeExpr]),
    /// The template default: a dynamic default is evaluated, a static one copied.
    Default,
}

/// Each entry point reports a constraint or shape violation in its own form;
/// evaluation failures keep their original error.
pub(crate) enum SlotFailure {
    Invalid(String),
    Eval(EvalError),
}

impl From<EvalError> for SlotFailure {
    fn from(error: EvalError) -> Self {
        Self::Eval(error)
    }
}

pub(crate) struct SlotEvaluationError {
    pub index: usize,
    pub failure: SlotFailure,
}

/// How a void result (such as `printout`'s) is treated in a slot expression.
#[derive(Clone, Copy, PartialEq, Eq)]
enum VoidPolicy {
    /// Supplied slots and dynamic defaults: as in CLIPS 6.30, a void
    /// single-field value becomes `nil`, and a void multislot element is
    /// omitted.
    NilOrOmit,
    /// Static defaults: CLIPS 6.30 rejects any void result (CSTRNCHK1).
    Reject,
}

/// The symbol that a void single-field slot value is stored as.
pub(crate) fn nil(engine: &mut Engine) -> Result<Value, String> {
    engine
        .symbol_table
        .intern_symbol("nil", engine.config.string_encoding)
        .map(Value::Symbol)
        .map_err(|error| error.to_string())
}

/// Evaluate one complete slot; multifield expressions splice into the aggregate.
/// Recursive calls retain the active evaluator depth and shared execution budget.
fn evaluate_expressions(
    ctx: &mut EvalContext<'_>,
    slot_type: SlotType,
    name: &str,
    expressions: &[RuntimeExpr],
    void_policy: VoidPolicy,
) -> Result<Value, SlotFailure> {
    if slot_type == SlotType::Single {
        let [expression] = expressions else {
            return Err(SlotFailure::Invalid(format!(
                "single-field slot `{name}` requires exactly one scalar expression"
            )));
        };
        let mut value = evaluator::eval_inner(ctx, expression)?;
        if void_policy == VoidPolicy::NilOrOmit && matches!(value, Value::Void) {
            value = nil(ctx.engine).map_err(SlotFailure::Invalid)?;
        }
        if matches!(value, Value::Multifield(_) | Value::Void) {
            return Err(SlotFailure::Invalid(format!(
                "single-field slot `{name}` requires one scalar value"
            )));
        }
        return Ok(value);
    }
    let mut fields = ferric_rules_core::Multifield::new();
    let mut produced_void = false;
    for expression in expressions {
        match evaluator::eval_inner(ctx, expression)? {
            Value::Multifield(values) => fields.extend(values.iter().cloned()),
            Value::Void => produced_void = true,
            value => fields.push(value),
        }
    }
    // Like CLIPS, every element runs before the whole default is checked.
    if produced_void && void_policy == VoidPolicy::Reject {
        return Err(SlotFailure::Invalid(format!(
            "static default for multislot `{name}` produced no value"
        )));
    }
    Ok(Value::Multifield(Box::new(fields)))
}

pub(crate) fn evaluate_dynamic(
    ctx: &mut EvalContext<'_>,
    default: &DynamicSlotDefault,
    slot_type: SlotType,
    name: &str,
) -> Result<Value, SlotFailure> {
    with_dynamic_context(ctx, default, |child| {
        evaluate_expressions(
            child,
            slot_type,
            name,
            &default.expressions,
            VoidPolicy::NilOrOmit,
        )
    })
    .map_err(|failure| match failure {
        SlotFailure::Eval(error) => SlotFailure::Eval(evaluator::contain_control_signals(error)),
        invalid @ SlotFailure::Invalid(_) => invalid,
    })
}

/// Evaluate a dynamic default as `deftemplate-slot-default-value` reports it.
/// Like CLIPS, a single expression for a single-field slot keeps its result,
/// even a void or multifield one; otherwise the results are spliced into a
/// multifield and void results are omitted. No slot shape or constraint is
/// checked: that happens only when a fact is asserted.
pub(crate) fn evaluate_dynamic_raw(
    ctx: &mut EvalContext<'_>,
    default: &DynamicSlotDefault,
    slot_type: SlotType,
) -> Result<Value, EvalError> {
    with_dynamic_context(ctx, default, |child| {
        if let (SlotType::Single, [expression]) = (slot_type, default.expressions.as_slice()) {
            return evaluator::eval_inner(child, expression);
        }
        let mut fields = ferric_rules_core::Multifield::new();
        for expression in &default.expressions {
            match evaluator::eval_inner(child, expression)? {
                Value::Multifield(values) => fields.extend(values.iter().cloned()),
                Value::Void => {}
                value => fields.push(value),
            }
        }
        Ok(Value::Multifield(Box::new(fields)))
    })
    .map_err(evaluator::contain_control_signals)
}

/// Run `evaluate` in a dynamic default's own frame: the default's module,
/// fresh locals, and the caller's depth, budget and global scope.
fn with_dynamic_context<T>(
    ctx: &mut EvalContext<'_>,
    default: &DynamicSlotDefault,
    evaluate: impl FnOnce(&mut EvalContext<'_>) -> T,
) -> T {
    let bindings = BindingSet::new();
    let variables = VarMap::new();
    let mut locals = CallableLocals::default();
    // CLIPS binds callable/template references at definition, but a direct
    // global reference observes the assertion caller. A called function gets
    // its own ordinary lexical global scope from execute_callable_body.
    let mut child = EvalContext {
        global_module: Some(evaluator::global_lookup_module(ctx)),
        engine: ctx.engine,
        bindings: &bindings,
        var_map: &variables,
        callable_locals: Some(&mut locals),
        call_depth: ctx.call_depth,
        expression_depth: ctx.expression_depth,
        current_module: default.module,
        method_chain: None,
        compact_fact_bindings: None,
        allow_engine_effects: ctx.allow_engine_effects,
    };
    // A default is not lexically inside the asserting callable or loop. Loading
    // rejects a `return` or `break` written there and `funcall` refuses both;
    // callers still contain a control signal in the result as a backstop.
    // The counter makes `clear` refuse while a fact initializer is running.
    child.engine.active_fact_initializers += 1;
    let result = evaluate(&mut child);
    child.engine.active_fact_initializers -= 1;
    result
}

/// One source per slot for a prepared fact, whose overrides may be stored out
/// of declaration order (older snapshots) and are checked for duplicates here.
pub(crate) fn prepared_sources<'a>(
    template: &RegisteredTemplate,
    overrides: &'a [(usize, Vec<RuntimeExpr>)],
) -> Result<Vec<SlotSource<'a>>, SlotEvaluationError> {
    let mut sources = default_sources(template);
    for (index, expressions) in overrides {
        let entry = sources.get_mut(*index).ok_or_else(|| SlotEvaluationError {
            index: *index,
            failure: SlotFailure::Invalid(format!(
                "unknown slot position {index} in template `{}`",
                template.local_name()
            )),
        })?;
        if !matches!(
            std::mem::replace(entry, SlotSource::Exprs(expressions)),
            SlotSource::Default
        ) {
            return Err(SlotEvaluationError {
                index: *index,
                failure: SlotFailure::Invalid(format!(
                    "duplicate slot `{}` in template `{}`",
                    template.slot_names[*index],
                    template.local_name()
                )),
            });
        }
    }
    Ok(sources)
}

/// Every slot of `template` taking its default.
pub(crate) fn default_sources<'a>(template: &RegisteredTemplate) -> Vec<SlotSource<'a>> {
    std::iter::repeat_with(|| SlotSource::Default)
        .take(template.slot_names.len())
        .collect()
}

/// Evaluate every slot in declaration order and validate each computed value.
/// Supplied values were checked by the caller and are moved into place as-is.
pub(crate) fn evaluate_slots(
    ctx: &mut EvalContext<'_>,
    template: &RegisteredTemplate,
    sources: Vec<SlotSource<'_>>,
) -> Result<Vec<Value>, SlotEvaluationError> {
    let owns_budget = ctx.engine.config.begin_action_loop_budget_if_inactive();
    ctx.engine.active_fact_initializers += 1;
    let result = evaluate_slots_inner(ctx, template, sources);
    ctx.engine.active_fact_initializers -= 1;
    if owns_budget {
        ctx.engine.end_evaluation();
    }
    result
}

fn evaluate_slots_inner(
    ctx: &mut EvalContext<'_>,
    template: &RegisteredTemplate,
    sources: Vec<SlotSource<'_>>,
) -> Result<Vec<Value>, SlotEvaluationError> {
    debug_assert_eq!(sources.len(), template.slot_names.len());
    let mut values = Vec::with_capacity(sources.len());
    for (index, source) in sources.into_iter().enumerate() {
        let name = &template.slot_names[index];
        let slot_type = template.slot_types[index];
        let result = match source {
            SlotSource::Supplied(value) => {
                values.push(value);
                continue;
            }
            SlotSource::Exprs(expressions) => {
                evaluate_expressions(ctx, slot_type, name, expressions, VoidPolicy::NilOrOmit)
            }
            SlotSource::Default => match &template.dynamic_defaults[index] {
                Some(default) => evaluate_dynamic(ctx, default, slot_type, name),
                None => Ok(template.defaults[index].clone()),
            },
        };
        let value = result.map_err(|failure| SlotEvaluationError { index, failure })?;
        template
            .validate_slot(index, &value)
            .map_err(|reason| SlotEvaluationError {
                index,
                failure: SlotFailure::Invalid(reason),
            })?;
        values.push(value);
    }
    Ok(values)
}

impl Engine {
    /// A root evaluation frame for host assertions and definition-time defaults.
    pub(crate) fn evaluate_template_defaults(
        &mut self,
        template: &RegisteredTemplate,
        sources: Vec<SlotSource<'_>>,
        module: ModuleId,
    ) -> Result<Vec<Value>, SlotEvaluationError> {
        self.with_default_context(module, |ctx| evaluate_slots(ctx, template, sources))
    }

    pub(crate) fn evaluate_static_default(
        &mut self,
        slot_type: SlotType,
        name: &str,
        expressions: &[RuntimeExpr],
        module: ModuleId,
    ) -> Result<Value, String> {
        self.with_default_context(module, |ctx| {
            evaluate_expressions(ctx, slot_type, name, expressions, VoidPolicy::Reject)
        })
        .map_err(|failure| match failure {
            SlotFailure::Invalid(reason) => reason,
            // Static defaults evaluate at a root: contain escaped control signals.
            SlotFailure::Eval(error) => evaluator::contain_control_signals(error).to_string(),
        })
    }

    fn with_default_context<T>(
        &mut self,
        module: ModuleId,
        evaluate: impl FnOnce(&mut EvalContext<'_>) -> T,
    ) -> T {
        let owns_budget = self.config.begin_action_loop_budget_if_inactive();
        let bindings = BindingSet::new();
        let variables = VarMap::new();
        let mut locals = CallableLocals::default();
        // A template defined or asserted by an engine effect counts against
        // the effect's evaluator depth instead of starting a fresh root.
        let (call_depth, expression_depth) = self.eval_depth_floor;
        let mut ctx = EvalContext {
            global_module: None,
            engine: self,
            bindings: &bindings,
            var_map: &variables,
            callable_locals: Some(&mut locals),
            call_depth,
            expression_depth,
            current_module: module,
            method_chain: None,
            compact_fact_bindings: None,
            allow_engine_effects: true,
        };
        let result = evaluate(&mut ctx);
        if owns_budget {
            self.end_evaluation();
        }
        self.flush_expression_output();
        result
    }
}
/// Facts whose omitted slots get a fact address from a static default.
///
/// CLIPS inserts a static default when it parses a fact, and its check for local
/// variables also objects to a fact address there. So it refuses such a fact in a
/// deffacts, `assert-string`, `eval` and a fact file, while an `assert` in a rule
/// or callable has no such check.
impl Engine {
    /// Whether `fact`, or an assertion in one of its fields, is such a fact.
    pub(crate) fn fact_inserts_address(&self, fact: &PreparedFact, module: ModuleId) -> bool {
        let inserts = match fact {
            PreparedFact::Ordered { .. } => false,
            PreparedFact::Template { template_id, slots } => self
                .template_defs
                .get(*template_id)
                .is_some_and(|template| {
                    template.defaults_to_address(|index| {
                        slots.iter().any(|(supplied, _)| *supplied == index)
                    })
                }),
        };
        inserts
            || fact
                .expressions()
                .any(|expression| self.expression_inserts_address(expression, module))
    }

    /// Whether `expression` asserts such a fact.
    pub(crate) fn expression_inserts_address(
        &self,
        expression: &RuntimeExpr,
        module: ModuleId,
    ) -> bool {
        RuntimeExpressions::new(expression).any(|expression| {
            let RuntimeExpr::EffectCall { call, .. } = expression else {
                return false;
            };
            let mut calls = vec![&**call];
            while let Some(call) = calls.pop() {
                if call.name == "assert" && self.assertion_inserts_address(call, module) {
                    return true;
                }
                let mut pending = crate::effects::evaluated_arguments(self, module, call);
                while let Some(expression) = pending.pop() {
                    if let ActionExpr::FunctionCall(call) = expression {
                        calls.push(call);
                    } else {
                        expression.push_children(&mut pending);
                    }
                }
            }
            false
        })
    }

    fn assertion_inserts_address(&self, call: &FunctionCall, module: ModuleId) -> bool {
        call.args.iter().any(|fact| {
            let ActionExpr::FunctionCall(fact) = fact else {
                return false;
            };
            let Ok(id) = self.resolve_template_id(&fact.name, module) else {
                return false;
            };
            let template = &self.template_defs[id];
            template.defaults_to_address(|index| {
                fact.args.iter().any(|slot| {
                    matches!(slot, ActionExpr::FunctionCall(slot)
                        if template.slot_index(&slot.name) == Some(index))
                })
            })
        })
    }
}
