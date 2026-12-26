//! Engine effects shared by RHS actions and ordinary expression evaluation.

use std::sync::OnceLock;

use ferric_rules_core::{Fact, FactAddress, FactId, OrderedFact, Relation, TemplateFact, Value};
use ferric_rules_parser::{ActionExpr, FunctionCall, SlotType};

use crate::engine::{Engine, EngineError, FactAssertionResult, FactIdentity};
use crate::evaluator::{self, EvalContext, EvalError, RuntimeExpr, SourceSpan};
use crate::fact_address::{live_fact_id, make_fact_address};
use crate::modules::ModuleId;
use crate::retired_facts::RetiredFact;
use crate::template_defaults;
use crate::templates::RegisteredTemplate;

pub(crate) fn is_effect(name: &str) -> bool {
    matches!(
        name,
        "assert"
            | "retract"
            | "modify"
            | "duplicate"
            | "halt"
            | "focus"
            | "reset"
            | "clear"
            | "load-facts"
            | "save-facts"
    )
}

fn failure(name: &str, reason: impl Into<String>, span: Option<&SourceSpan>) -> EvalError {
    EvalError::UnsupportedOperation {
        operation: name.into(),
        reason: reason.into(),
        span: span.cloned(),
    }
}

/// Report an engine error as a failure of the function `name`.
pub(crate) fn engine_failure(
    name: &str,
    error: &EngineError,
    span: Option<&SourceSpan>,
) -> EvalError {
    match *error {
        EngineError::PartialMatchLimit { limit } => EvalError::PartialMatchLimit {
            limit,
            span: span.cloned(),
        },
        EngineError::SplitAttemptLimit { limit } => EvalError::SplitAttemptLimit {
            limit,
            span: span.cloned(),
        },
        _ => failure(name, error.to_string(), span),
    }
}

/// See [`Engine::check_match_limits`].
pub(crate) fn check_match_limits(
    engine: &Engine,
    span: Option<&SourceSpan>,
) -> Result<(), EvalError> {
    engine
        .check_match_limits()
        .map_err(|error| engine_failure("", &error, span))
}

pub(crate) fn require_effects(
    ctx: &EvalContext<'_>,
    name: &str,
    span: Option<&SourceSpan>,
) -> Result<(), EvalError> {
    if ctx.allow_engine_effects {
        Ok(())
    } else {
        Err(EvalError::EffectInCondition {
            operation: name.into(),
            span: span.cloned(),
        })
    }
}

fn boolean(ctx: &mut EvalContext<'_>, value: bool) -> Result<Value, EvalError> {
    ctx.engine
        .symbol_table
        .intern_symbol(
            if value { "TRUE" } else { "FALSE" },
            ctx.engine.config.string_encoding,
        )
        .map(Value::Symbol)
        .map_err(|error| failure("boolean", error.to_string(), None))
}

fn arity(
    name: &str,
    actual: usize,
    minimum: usize,
    exact: bool,
    span: Option<&SourceSpan>,
) -> Result<(), EvalError> {
    if actual >= minimum && (!exact || actual == minimum) {
        return Ok(());
    }
    Err(EvalError::ArityMismatch {
        name: name.into(),
        expected: if exact {
            minimum.to_string()
        } else {
            format!("at least {minimum}")
        },
        actual,
        span: span.cloned(),
    })
}

/// Syntax wrappers name facts and slots. Only these leaves are expressions.
/// Sharing this walk keeps predicate validation from treating data heads as calls.
pub(crate) fn evaluated_arguments<'a>(
    engine: &Engine,
    module: ModuleId,
    call: &'a FunctionCall,
) -> Vec<&'a ActionExpr> {
    fn slots<'a>(fields: &'a [ActionExpr], arguments: &mut Vec<&'a ActionExpr>) {
        for field in fields {
            match field {
                ActionExpr::FunctionCall(slot) => arguments.extend(&slot.args),
                other => arguments.push(other),
            }
        }
    }
    let mut arguments = Vec::new();
    match call.name.as_str() {
        "assert" => {
            // Each fact may be ordered or explicitly templated.
            for argument in &call.args {
                if let ActionExpr::FunctionCall(fact) = argument {
                    if engine.resolve_template_id(&fact.name, module).is_ok() {
                        slots(&fact.args, &mut arguments);
                    } else {
                        arguments.extend(&fact.args);
                    }
                } else {
                    arguments.push(argument);
                }
            }
        }
        "modify" | "duplicate" => {
            if let Some((target, overrides)) = call.args.split_first() {
                slots(overrides, &mut arguments);
                arguments.insert(0, target);
            }
        }
        _ => arguments.extend(&call.args),
    }
    arguments
}

/// Run an engine effect with the evaluator depth of its call site as the
/// floor for every evaluation root the effect opens. A match condition,
/// deffacts or defglobal initializer evaluated by the effect then counts
/// against the same call and expression limits instead of starting at zero,
/// which keeps the native stack bounded however effects nest. `build` uses it
/// for the initializers and match conditions its loading evaluates.
pub(crate) fn with_depth_floor<T>(
    ctx: &mut EvalContext<'_>,
    effect: impl FnOnce(&mut EvalContext<'_>) -> T,
) -> T {
    let floor = (ctx.call_depth, ctx.expression_depth);
    let previous = std::mem::replace(&mut ctx.engine.eval_depth_floor, floor);
    let result = effect(ctx);
    ctx.engine.eval_depth_floor = previous;
    result
}

/// Whether `ctx` evaluates a top-level expression (or `eval` source it runs)
/// rather than a rule, callable body or fact initializer.
pub(crate) fn is_root_context(ctx: &EvalContext<'_>) -> bool {
    ctx.call_depth == 0
        && ctx.engine.active_rules.is_empty()
        && ctx.engine.active_fact_initializers == 0
        && ctx.engine.active_expression_scopes != 0
}

/// The module that dynamic source (`eval`, `assert-string`, `build`, source
/// and fact files), run-time name lookups, listings and construct removal
/// resolve in: the engine's current module.
///
/// As in CLIPS, a rule, deffunction or method body starts in its own module
/// and restores its caller's when it ends. In between, a focus push, `reset`,
/// `clear` or a loaded `defmodule` selects another one. References parsed with
/// a construct or expression stay bound to `ctx.current_module`.
pub(crate) fn dynamic_module(ctx: &EvalContext<'_>) -> ModuleId {
    ctx.engine.module_registry.current_module()
}

/// The module `bind` resolves an unqualified defglobal in. CLIPS binds the
/// global a command names when it parses the command, so this is the
/// expression's own module, unless a root `clear` has deleted that module.
pub(crate) fn bind_module(ctx: &EvalContext<'_>) -> ModuleId {
    if ctx.engine.root_cleared && is_root_context(ctx) {
        ctx.engine.module_registry.current_module()
    } else {
        ctx.current_module
    }
}

pub(crate) fn eval_call(
    ctx: &mut EvalContext<'_>,
    name: &str,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    with_depth_floor(ctx, |ctx| eval_call_inner(ctx, name, args, span))
}

fn eval_call_inner(
    ctx: &mut EvalContext<'_>,
    name: &str,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    require_effects(ctx, name, span)?;
    match name {
        "load-facts" | "save-facts" => crate::fact_io::eval_call(ctx, name, args, span),
        "halt" | "reset" | "clear" => {
            arity(name, args.len(), 0, true, span)?;
            match name {
                "halt" => ctx.engine.halt(),
                "reset" => {
                    ctx.engine
                        .reset_for_evaluation()
                        .map_err(|error| engine_failure(name, &error, span))?;
                }
                "clear" => {
                    if ctx
                        .engine
                        .clear_for_evaluation()
                        .map_err(|error| engine_failure(name, &error, span))?
                    {
                        let main = ctx.engine.module_registry.current_module();
                        // Enclosing contexts of the expression still hold the
                        // deleted module; see `bind_module`.
                        if is_root_context(ctx) {
                            ctx.engine.root_cleared = true;
                        }
                        // The clear deleted the expression's module, and module
                        // ids restart. It refused if the expression names a
                        // template, fact or user callable, so nothing left in
                        // it is bound to the old module.
                        ctx.current_module = main;
                        ctx.global_module = None;
                    }
                }
                _ => unreachable!(),
            }
            Ok(Value::Void)
        }
        "retract" => eval_retract(ctx, name, args, span),
        "focus" => {
            arity(name, args.len(), 1, false, span)?;
            // CLIPS evaluates and pushes right to left. A later failure keeps
            // earlier pushes and skips the remaining operand expressions.
            for expression in args.iter().rev() {
                let value = evaluator::eval_inner(ctx, expression)?;
                let Value::Symbol(symbol) = value else {
                    return Err(EvalError::TypeError {
                        function: name.into(),
                        expected: "SYMBOL module name".into(),
                        actual: value.type_name().into(),
                        span: span.cloned(),
                    });
                };
                let name = ctx
                    .engine
                    .symbol_table
                    .resolve_symbol_str(symbol)
                    .ok_or_else(|| failure("focus", "invalid module symbol", span))?;
                let Some(module) = ctx.engine.module_registry.get_by_name(name) else {
                    let name = name.to_owned();
                    evaluator::missing_item_notice(ctx, "defmodule", &name);
                    return boolean(ctx, false);
                };
                ctx.engine.module_registry.push_focus(module);
            }
            boolean(ctx, true)
        }
        _ => Err(failure(name, "unknown engine effect", span)),
    }
}

/// CLIPS 6.30's `retract` reports and skips a missing index, skips a stale
/// address, and reports a negative index and ignores the later targets;
/// execution continues in each case. The symbol `*` retracts every fact and
/// also ignores the later targets. A wrong-type target, or one whose evaluation
/// fails, stops execution after the remaining targets, which are evaluated and
/// matched with the engine halted already (see [`Engine::halted_by_condition`]).
/// So does the initial fact, which CLIPS retracts and Ferric protects, but it
/// does not halt the engine before the end.
fn eval_retract(
    ctx: &mut EvalContext<'_>,
    name: &str,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    arity(name, args.len(), 1, false, span)?;
    let in_failed_retract = ctx.engine.failed_target;
    let result = retract_targets(ctx, name, args, span);
    ctx.engine.failed_target &= in_failed_retract;
    result
}

fn retract_targets(
    ctx: &mut EvalContext<'_>,
    name: &str,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    let mut failed = None;
    let mut is_halted = false;
    for (position, expression) in args.iter().enumerate() {
        let value = evaluator::eval_inner(ctx, expression);
        // An `expand$` that fails lowers the flags of an earlier error, which has only
        // been reported then, unless its argument is evaluated and raises them again.
        let raised = matches!(value, Err(EvalError::HaltedByCondition));
        if is_halted && !ctx.engine.halted_by_condition && !raised {
            let reported = failed.take().map(crate::ActionError::Evaluator);
            ctx.engine.action_diagnostics.extend(reported);
            is_halted = false;
        }
        let value = match value {
            Ok(value) => value,
            Err(error) if unwinds(&error) => return Err(error),
            Err(error) => {
                failed.get_or_insert(error);
                is_halted = true;
                ctx.engine.halted_by_condition = true;
                ctx.engine.failed_target = true;
                continue;
            }
        };
        if matches!(value, Value::Symbol(symbol)
            if ctx.engine.symbol_table.resolve_symbol_str(symbol) == Some("*"))
        {
            retract_all(ctx.engine).map_err(|error| engine_failure(name, &error, span))?;
            break;
        }
        match resolve_target(ctx, &value) {
            FactTarget::Live(id) => {
                retract(ctx.engine, id).map_err(|error| engine_failure(name, &error, span))?;
            }
            FactTarget::InitialFact => {
                failed.get_or_insert_with(|| protected_target(name, span));
            }
            FactTarget::MissingIndex(index) => missing_fact_notice(ctx, index),
            FactTarget::StaleAddress => {}
            FactTarget::NegativeIndex => {
                evaluator::argument_type_notice(
                    ctx,
                    name,
                    position + 1,
                    "fact-address, fact-index, or the symbol *",
                );
                break;
            }
            FactTarget::WrongType => {
                failed.get_or_insert_with(|| wrong_target_type(name, &value, span));
                is_halted = true;
                ctx.engine.halted_by_condition = true;
                ctx.engine.failed_target = true;
            }
        }
    }
    failed.map_or(Ok(Value::Void), Err)
}

/// The arguments of an `assert`, `modify` or `duplicate` call, translated for
/// evaluation. Fact and slot heads are translated like calls; the source call
/// tells which arguments are heads. A snapshot stores only the source call, so
/// a restored effect translates its arguments when it first runs.
#[derive(Clone, Debug, Default)]
pub struct EffectOperands(OnceLock<Vec<RuntimeExpr>>);

impl From<Vec<RuntimeExpr>> for EffectOperands {
    fn from(operands: Vec<RuntimeExpr>) -> Self {
        Self(OnceLock::from(operands))
    }
}

impl EffectOperands {
    fn of(&self, call: &FunctionCall, engine: &mut Engine) -> Result<&[RuntimeExpr], EvalError> {
        if let Some(operands) = self.0.get() {
            return Ok(operands);
        }
        let operands = call
            .args
            .iter()
            .map(|operand| {
                evaluator::from_action_expr(operand, &mut engine.symbol_table, &engine.config)
            })
            .collect::<Result<_, _>>()?;
        Ok(self.0.get_or_init(|| operands))
    }
}

/// The arguments of a translated fact or slot head. A head with an effect's
/// name was translated as one, together with its arguments.
fn head_arguments(head: &RuntimeExpr) -> &[RuntimeExpr] {
    match head {
        RuntimeExpr::Call { args, .. } => args,
        RuntimeExpr::EffectCall { operands, .. } => operands
            .0
            .get()
            .expect("translating an effect translates the effects in its arguments"),
        _ => unreachable!("a head has call syntax"),
    }
}

fn eval_fields(
    ctx: &mut EvalContext<'_>,
    expressions: &[RuntimeExpr],
) -> Result<Vec<Value>, EvalError> {
    let mut values = Vec::new();
    for expression in expressions {
        match evaluator::eval_inner(ctx, expression)? {
            Value::Multifield(fields) => values.extend(fields.iter().cloned()),
            Value::Void => {}
            value => values.push(value),
        }
    }
    Ok(values)
}

fn apply_slots(
    ctx: &mut EvalContext<'_>,
    name: &str,
    template: &RegisteredTemplate,
    slots: &mut [Value],
    overrides: &[ActionExpr],
    operands: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<(), EvalError> {
    // The target's template is held in use while its slots are evaluated,
    // so the layouts agree; report rather than index a mismatched fact.
    if slots.len() != template.slot_types.len() {
        return Err(failure(
            name,
            "target fact does not match its template's slots",
            span,
        ));
    }
    let overrides = template
        .slot_overrides(overrides)
        .map_err(|error| failure(name, error, span))?;
    for ((index, call), operand) in overrides.into_iter().zip(operands) {
        let values = head_arguments(operand);
        slots[index] = match template.slot_types[index] {
            SlotType::Single => match evaluator::eval_inner(ctx, &values[0])? {
                Value::Multifield(_) => {
                    return Err(failure(
                        name,
                        format!(
                            "single-field slot `{}` requires one scalar value",
                            call.name
                        ),
                        span,
                    ))
                }
                Value::Void => template_defaults::nil(ctx.engine)
                    .map_err(|error| failure(name, error, span))?,
                value => value,
            },
            SlotType::Multi => {
                Value::Multifield(Box::new(eval_fields(ctx, values)?.into_iter().collect()))
            }
        };
    }
    template
        .validate_slots(slots)
        .map_err(|error| failure(name, error, span))
}

/// Hold a fact's template or ordered relation in use from the moment the
/// fact is captured until it is published (see [`Engine::with_active_fact`]).
fn with_active_fact<T>(
    ctx: &mut EvalContext<'_>,
    identity: FactIdentity,
    assemble: impl FnOnce(&mut EvalContext<'_>) -> Result<T, EvalError>,
) -> Result<T, EvalError> {
    let templates = ctx.engine.active_templates.len();
    let relations = ctx.engine.active_ordered_relations.len();
    match identity {
        FactIdentity::Template(id) => ctx.engine.active_templates.push(id),
        FactIdentity::Ordered(relation) => ctx.engine.active_ordered_relations.push(relation),
    }
    let result = assemble(ctx);
    ctx.engine.active_templates.truncate(templates);
    ctx.engine.active_ordered_relations.truncate(relations);
    result
}

fn assert_result(
    ctx: &mut EvalContext<'_>,
    name: &str,
    fact: Fact,
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    match ctx
        .engine
        .assert_fact_internal(fact)
        .map_err(|error| engine_failure(name, &error, span))?
    {
        FactAssertionResult::Duplicate(_) => boolean(ctx, false),
        FactAssertionResult::Asserted(id) => make_fact_address(
            &ctx.engine.fact_base,
            ctx.engine.initial_fact_id,
            ctx.engine.fact_epoch,
            ctx.engine.fact_index_starts_at_zero,
            id,
        )
        .map(Value::FactAddress)
        .ok_or_else(|| failure(name, "asserted fact disappeared during propagation", span)),
    }
}

pub(crate) fn eval_syntax(
    ctx: &mut EvalContext<'_>,
    call: &FunctionCall,
    operands: &EffectOperands,
) -> Result<Value, EvalError> {
    with_depth_floor(ctx, |ctx| {
        ctx.engine.active_fact_initializers += 1;
        let result = eval_syntax_inner(ctx, call, operands);
        ctx.engine.active_fact_initializers -= 1;
        result
    })
}

fn eval_syntax_inner(
    ctx: &mut EvalContext<'_>,
    call: &FunctionCall,
    operands: &EffectOperands,
) -> Result<Value, EvalError> {
    let span = SourceSpan {
        line: call.span.start.line,
        column: call.span.start.column,
    };
    let span = Some(&span);
    let name = call.name.as_str();
    require_effects(ctx, name, span)?;
    arity(name, call.args.len(), 1, false, span)?;
    let operands = operands.of(call, ctx.engine)?;
    match name {
        "assert" => eval_assert(ctx, call, operands, span),
        "modify" | "duplicate" => {
            let target = evaluator::eval_inner(ctx, &operands[0])?;
            // CLIPS 6.30 reports a missing index and continues without
            // evaluating or applying the slot overrides; other unresolved
            // targets stop execution.
            let mut original = None;
            let fact = match resolve_target(ctx, &target) {
                FactTarget::Live(id) => {
                    let engine = &*ctx.engine;
                    original = make_fact_address(
                        &engine.fact_base,
                        engine.initial_fact_id,
                        engine.fact_epoch,
                        engine.fact_index_starts_at_zero,
                        id,
                    );
                    match engine.fact_base.get(id).map(|entry| &entry.fact) {
                        Some(Fact::Template(fact)) => RetiredFact::Template(fact.clone()),
                        _ => RetiredFact::Ordered,
                    }
                }
                FactTarget::InitialFact => return Err(protected_target(name, span)),
                FactTarget::MissingIndex(index) => {
                    missing_fact_notice(ctx, index);
                    return boolean(ctx, false);
                }
                // CLIPS copies a retracted fact like a live one.
                FactTarget::StaleAddress => match &target {
                    Value::FactAddress(address) => ctx.engine.retired_facts.get(address),
                    _ => None,
                }
                .ok_or_else(|| failure(name, "target fact does not exist", span))?,
                FactTarget::NegativeIndex => {
                    return Err(failure(name, "fact index must not be negative", span))
                }
                FactTarget::WrongType => return Err(wrong_target_type(name, &target, span)),
            };
            // Ordered facts have no slots to replace: CLIPS changes nothing and
            // does not evaluate the overrides.
            let RetiredFact::Template(fact) = fact else {
                return boolean(ctx, false);
            };
            // A slot expression may retract the original first, so the live
            // fact alone does not keep its template in use until publication.
            with_active_fact(ctx, FactIdentity::Template(fact.template_id), |ctx| {
                replace_fact(
                    ctx,
                    name,
                    (&call.args[1..], &operands[1..]),
                    fact,
                    original.as_ref(),
                    span,
                )
            })
        }
        _ => Err(failure(name, "unknown syntax effect", span)),
    }
}

/// Apply `modify`/`duplicate` slot overrides, given as source and translated,
/// to a copy of the target and publish it, retracting a live `original` for
/// `modify`.
fn replace_fact(
    ctx: &mut EvalContext<'_>,
    name: &str,
    (overrides, operands): (&[ActionExpr], &[RuntimeExpr]),
    mut fact: TemplateFact,
    original: Option<&FactAddress>,
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    let template = ctx
        .engine
        .template_defs
        .get(fact.template_id)
        .cloned()
        .ok_or_else(|| failure(name, "target has unknown template", span))?;
    apply_slots(
        ctx,
        name,
        &template,
        &mut fact.slots,
        overrides,
        operands,
        span,
    )?;
    if name == "modify" {
        ctx.engine
            .fact_base
            .ensure_assertion_capacity()
            .map_err(|error| failure(name, error.to_string(), span))?;
        // A slot expression may have reset working memory or retracted the
        // original. Never apply its old slot key to a fact of a new epoch.
        let live = original.and_then(|address| {
            live_fact_id(&ctx.engine.fact_base, ctx.engine.fact_epoch, address)
        });
        if let Some(id) = live {
            retract(ctx.engine, id).map_err(|error| engine_failure(name, &error, span))?;
        }
    }
    assert_result(ctx, name, Fact::Template(fact), span)
}

fn eval_assert(
    ctx: &mut EvalContext<'_>,
    call: &FunctionCall,
    operands: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    let name = "assert";
    // CLIPS reads several facts as a `progn` of one `assert` each.
    let is_sequence = call.args.len() > 1;
    // The caller has checked that there is at least one fact.
    let mut result = Value::Void;
    for (argument, operand) in call.args.iter().zip(operands) {
        if is_sequence && evaluator::is_halted(ctx) {
            break;
        }
        let ActionExpr::FunctionCall(pattern) = argument else {
            return Err(failure(name, "expected a fact pattern", span));
        };
        let fields = head_arguments(operand);
        result = match ctx
            .engine
            .asserted_template(&pattern.name, ctx.current_module)
        {
            Ok(Some(id)) => with_active_fact(ctx, FactIdentity::Template(id), |ctx| {
                let definition = ctx.engine.template_defs[id].clone();
                let validated = definition
                    .slot_overrides(&pattern.args)
                    .map_err(|error| failure(name, error, span))?;
                let mut sources = template_defaults::default_sources(&definition);
                for ((index, _), slot) in validated.into_iter().zip(fields) {
                    sources[index] = template_defaults::SlotSource::Exprs(head_arguments(slot));
                }
                let slots = template_defaults::evaluate_slots(ctx, &definition, sources).map_err(
                    |error| match error.failure {
                        template_defaults::SlotFailure::Invalid(reason) => {
                            failure(name, reason, span)
                        }
                        template_defaults::SlotFailure::Eval(error) => error,
                    },
                )?;
                let fact = Fact::Template(TemplateFact {
                    template_id: id,
                    slots: slots.into_boxed_slice(),
                });
                assert_result(ctx, name, fact, span)
            })?,
            Ok(None) => {
                let relation = Relation {
                    name: ctx
                        .engine
                        .symbol_table
                        .intern_symbol(&pattern.name, ctx.engine.config.string_encoding)
                        .map_err(|error| failure(name, error.to_string(), span))?,
                    module: ctx
                        .engine
                        .declare_implicit_template(&pattern.name, ctx.current_module)
                        .map_err(|error| failure(name, error, span))?,
                };
                with_active_fact(ctx, FactIdentity::Ordered(relation), |ctx| {
                    let fact = Fact::Ordered(OrderedFact {
                        relation,
                        fields: eval_fields(ctx, fields)?.into(),
                    });
                    assert_result(ctx, name, fact, span)
                })?
            }
            Err(error) => {
                return Err(failure(
                    name,
                    format!("template `{}` is unavailable: {error:?}", pattern.name),
                    span,
                ))
            }
        };
    }
    if is_sequence && evaluator::is_halted(ctx) {
        return Ok(evaluator::boolean(ctx, false));
    }
    Ok(result)
}

/// What a fact-effect target designates. Each effect decides which of the
/// non-live outcomes are recoverable, following CLIPS 6.30.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FactTarget {
    Live(FactId),
    /// The live internal initial fact, which only `(retract *)` may change.
    InitialFact,
    /// A non-negative INTEGER index that names no live fact.
    MissingIndex(i64),
    /// A fact address whose fact was retracted (or a dummy address).
    StaleAddress,
    NegativeIndex,
    /// Neither a fact address nor an INTEGER index.
    WrongType,
}

fn missing_fact_notice(ctx: &mut EvalContext<'_>, index: i64) {
    evaluator::missing_item_notice(ctx, "fact", &format!("f-{index}"));
}

fn wrong_target_type(name: &str, value: &Value, span: Option<&SourceSpan>) -> EvalError {
    EvalError::TypeError {
        function: name.into(),
        expected: "fact-address or INTEGER fact index".into(),
        actual: value.type_name().into(),
        span: span.cloned(),
    }
}

fn protected_target(name: &str, span: Option<&SourceSpan>) -> EvalError {
    failure(name, "the internal initial-fact is protected", span)
}

fn resolve_target(ctx: &EvalContext<'_>, value: &Value) -> FactTarget {
    let missing = match value {
        Value::FactAddress(_) => FactTarget::StaleAddress,
        Value::Integer(index) if *index < 0 => return FactTarget::NegativeIndex,
        Value::Integer(index) => FactTarget::MissingIndex(*index),
        _ => return FactTarget::WrongType,
    };
    let id = evaluator::designated_fact(
        &ctx.engine.fact_base,
        ctx.engine.initial_fact_id,
        ctx.engine.fact_index_starts_at_zero,
        ctx.engine.fact_epoch,
        value,
    );
    match id {
        Some(_) if id == ctx.engine.initial_fact_id => FactTarget::InitialFact,
        Some(id) => FactTarget::Live(id),
        None => missing,
    }
}

/// Whether an evaluation error leaves the enclosing call at once instead of
/// failing one operand: a control signal, or an exhausted evaluation limit
/// that the remaining operands would only exhaust again.
pub(crate) fn unwinds(error: &EvalError) -> bool {
    matches!(
        error,
        EvalError::ReturnControl { .. }
            | EvalError::BreakControl { .. }
            | EvalError::RecursionLimit { .. }
            | EvalError::ExpressionNestingLimit { .. }
            | EvalError::ActionIterationLimit { .. }
            | EvalError::PartialMatchLimit { .. }
            | EvalError::SplitAttemptLimit { .. }
    )
}

fn retract(engine: &mut Engine, id: FactId) -> Result<(), EngineError> {
    engine.check_match_limits()?;
    engine.trace_fact(id, false);
    engine.retract_fact_internal(id);
    engine.check_match_limits()
}

/// `(retract *)`: retract every fact in assertion order, including the
/// otherwise protected `initial-fact`, which stays absent until the next reset.
/// Fact indices keep counting.
fn retract_all(engine: &mut Engine) -> Result<(), EngineError> {
    // No address survives this, so a new epoch lets a snapshot keep addresses
    // whose indices were assigned relative to the removed initial fact.
    let epoch = engine
        .fact_epoch
        .checked_add(1)
        .ok_or(EngineError::FactEpochExhausted)?;
    let mut facts: Vec<_> = engine
        .fact_base
        .iter()
        .map(|(id, entry)| (entry.timestamp, id))
        .collect();
    facts.sort_unstable_by_key(|(timestamp, _)| *timestamp);
    for (_, id) in facts {
        engine.check_match_limits()?;
        engine.trace_fact(id, false);
        if engine.initial_fact_id == Some(id) {
            // Every remaining fact was asserted after f-0. Without it, their
            // indices and those of new facts still equal the timestamps.
            engine.initial_fact_id = None;
            engine.fact_index_starts_at_zero = true;
        }
        engine.retract_fact_internal(id);
    }
    engine.fact_epoch = epoch;
    engine.check_match_limits()
}
