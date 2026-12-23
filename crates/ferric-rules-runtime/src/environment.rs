//! Environment-owned builtin state and dynamic source evaluation.

use ferric_rules_core::Value;
use ferric_rules_parser::{
    interpret_action_expr, parse_first_sexpr, parse_sexprs, Atom, FileId, ParseResult, SExpr,
};

use crate::effects::dynamic_module;
use crate::evaluator::{self, boolean, EvalContext, EvalError, RuntimeExpr, SourceSpan};
use crate::modules::ModuleId;

pub(crate) fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "random"
            | "seed"
            | "time"
            | "eval"
            | "build"
            | "assert-string"
            | "str-assert"
            | "get-strategy"
            | "set-strategy"
    )
}

fn arity(name: &str, args: &[RuntimeExpr], expected: &str, span: Option<&SourceSpan>) -> EvalError {
    EvalError::ArityMismatch {
        name: name.to_owned(),
        expected: expected.to_owned(),
        actual: args.len(),
        span: span.cloned(),
    }
}

fn integer(
    ctx: &mut EvalContext<'_>,
    expression: &RuntimeExpr,
    name: &str,
    span: Option<&SourceSpan>,
) -> Result<i64, EvalError> {
    match evaluator::eval_inner(ctx, expression)? {
        Value::Integer(value) => Ok(value),
        value => Err(EvalError::TypeError {
            function: name.to_owned(),
            expected: "INTEGER".to_owned(),
            actual: value.type_name().to_owned(),
            span: span.cloned(),
        }),
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) fn eval(
    ctx: &mut EvalContext<'_>,
    name: &str,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    match name {
        "get-strategy" | "set-strategy" => strategy(ctx, name, args, span),
        "eval" | "build" | "assert-string" | "str-assert" => dynamic_source(ctx, name, args, span),
        "seed" => {
            let [argument] = args else {
                return Err(arity(name, args, "1", span));
            };
            let seed = integer(ctx, argument, name, span)?;
            ctx.engine.globals.random = crate::random::RandomState::seeded(seed as u32);
            Ok(Value::Void)
        }
        "random" => {
            // The reference draws before evaluating its bounds: nested random
            // calls in argument expressions consume the following values.
            let draw = ctx.engine.globals.random.next();
            if args.is_empty() {
                return Ok(Value::Integer(draw));
            }
            let [minimum, maximum] = args else {
                ctx.engine.globals.push_printout_event(
                    "werror".to_owned(),
                    "[MISCFUN2] Function random expected either 0 or 2 arguments\n".to_owned(),
                );
                return Ok(Value::Integer(draw));
            };
            let minimum = integer(ctx, minimum, name, span)?;
            let maximum = integer(ctx, maximum, name, span)?;
            if maximum < minimum {
                ctx.engine.globals.push_printout_event(
                    "werror".to_owned(),
                    "[MISCFUN3] Function random expected argument #1 to be less than argument #2\n"
                        .to_owned(),
                );
                return Ok(Value::Integer(draw));
            }
            // i128 retains the inclusive full i64 range without overflow.
            let width = i128::from(maximum) - i128::from(minimum) + 1;
            let result = i128::from(minimum) + i128::from(draw) % width;
            Ok(Value::Integer(
                i64::try_from(result).expect("bounded random is within i64"),
            ))
        }
        "time" => {
            if !args.is_empty() {
                return Err(arity(name, args, "0", span));
            }
            let now = std::time::SystemTime::now();
            let seconds = match now.duration_since(std::time::UNIX_EPOCH) {
                Ok(duration) => duration.as_secs_f64(),
                Err(error) => -error.duration().as_secs_f64(),
            };
            Ok(Value::Float(seconds))
        }
        _ => Err(EvalError::UnknownFunction {
            name: name.to_owned(),
            span: span.cloned(),
        }),
    }
}

fn failure(name: &str, reason: &dyn std::fmt::Display, span: Option<&SourceSpan>) -> EvalError {
    EvalError::UnsupportedOperation {
        operation: name.to_owned(),
        reason: reason.to_string(),
        span: span.cloned(),
    }
}

fn strategy(
    ctx: &mut EvalContext<'_>,
    name: &str,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    use ferric_rules_core::ConflictResolutionStrategy;

    // The reference captures the return value before evaluating the argument,
    // which can itself call set-strategy.
    let previous = ctx.engine.config.strategy;
    let expected = usize::from(name == "set-strategy");
    if args.len() != expected {
        return Err(arity(
            name,
            args,
            if expected == 0 { "0" } else { "1" },
            span,
        ));
    }
    if let Some(argument) = args.first() {
        if !ctx.allow_engine_effects {
            return Err(failure(
                name,
                &"engine mutation is unavailable while evaluating a match condition",
                span,
            ));
        }
        let value = evaluator::eval_inner(ctx, argument)?;
        let Value::Symbol(symbol) = value else {
            return Err(EvalError::TypeError {
                function: name.to_owned(),
                expected: "SYMBOL strategy".to_owned(),
                actual: value.type_name().to_owned(),
                span: span.cloned(),
            });
        };
        let strategy = match ctx.engine.symbol_table.resolve_symbol_str(symbol) {
            Some("depth") => Some(ConflictResolutionStrategy::Depth),
            Some("breadth") => Some(ConflictResolutionStrategy::Breadth),
            Some("lex") => Some(ConflictResolutionStrategy::Lex),
            Some("mea") => Some(ConflictResolutionStrategy::Mea),
            Some("complexity" | "simplicity" | "random") => {
                return Err(failure(
                    name,
                    &"supported strategies are depth, breadth, lex, and mea",
                    span,
                ))
            }
            // CLIPS reports any other name, keeps the strategy, and continues.
            _ => {
                ctx.engine.globals.push_printout_event(
                    "werror".to_owned(),
                    "[ARGACCES5] Function set-strategy expected argument #1 to be of type symbol with value depth, breadth, lex, mea, complexity, simplicity, or random\n".to_owned(),
                );
                None
            }
        };
        if let Some(strategy) = strategy {
            ctx.engine.rete.agenda.set_strategy(strategy);
            ctx.engine.config.strategy = strategy;
        }
    }
    let name = match previous {
        ConflictResolutionStrategy::Depth => "depth",
        ConflictResolutionStrategy::Breadth => "breadth",
        ConflictResolutionStrategy::Lex => "lex",
        ConflictResolutionStrategy::Mea => "mea",
    };
    ctx.engine
        .symbol_table
        .intern_symbol(name, ctx.engine.config.string_encoding)
        .map(Value::Symbol)
        .map_err(|error| failure("strategy", &error, span))
}

fn dynamic_source(
    ctx: &mut EvalContext<'_>,
    name: &str,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    let [argument] = args else {
        return Err(arity(name, args, "1", span));
    };
    let source = match evaluator::eval_inner(ctx, argument)? {
        Value::String(value) => value.as_str().to_owned(),
        Value::Symbol(symbol) if matches!(name, "eval" | "build") => ctx
            .engine
            .symbol_table
            .resolve_symbol_str(symbol)
            .unwrap_or("")
            .to_owned(),
        value => {
            return Err(EvalError::TypeError {
                function: name.to_owned(),
                expected: if matches!(name, "eval" | "build") {
                    "SYMBOL or STRING"
                } else {
                    "STRING"
                }
                .to_owned(),
                actual: value.type_name().to_owned(),
                span: span.cloned(),
            })
        }
    };
    crate::source_limits::check_source_size(source.len())
        .map_err(|error| failure(name, &error, span))?;
    let source = source
        .split_once('\0')
        .map_or(source.as_str(), |(first, _)| first);
    let mut parsed = parse_first_sexpr(source, FileId(0));
    // CLIPS writes these while it reads the form, before any other effect.
    let notices = if name == "build" {
        build_notice_count(source, &parsed)
    } else {
        parsed.integer_overflows.len()
    };
    ctx.engine.queue_integer_range_notices(notices);
    if !parsed.errors.is_empty() || parsed.exprs.is_empty() {
        let reason = parsed
            .errors
            .first()
            .map_or_else(|| "expected an expression".to_owned(), ToString::to_string);
        if name == "build" {
            evaluator::notice(ctx, format!("{reason}\n"));
            return Ok(boolean(ctx, false));
        }
        return Err(failure(name, &reason, span));
    }
    let first = parsed.exprs.remove(0);
    if name == "build" {
        return build(ctx, source, &first, span);
    }
    let expression = if name == "eval" {
        interpret_action_expr(&first)
    } else {
        let first_span = first.span();
        let wrapped = SExpr::List(
            vec![
                SExpr::Atom(Atom::Symbol("assert".to_owned()), first_span),
                first,
            ],
            first_span,
        );
        interpret_action_expr(&wrapped)
    }
    .map_err(|error| failure(name, &error, span))?;
    let module = dynamic_module(ctx);
    let expression = std::sync::Arc::new(
        ctx.engine
            .prepare_eval_expression(&expression, module)
            .map_err(|error| failure(name, &error, span))?,
    );
    eval_detached(ctx, module, &expression)
}

/// Evaluate prepared `eval`/`assert-string` source in a fresh local scope.
fn eval_detached(
    ctx: &mut EvalContext<'_>,
    current_module: ModuleId,
    expression: &std::sync::Arc<RuntimeExpr>,
) -> Result<Value, EvalError> {
    // Dynamic source cannot see the surrounding rule/callable's local variables.
    let bindings = ferric_rules_core::binding::BindingSet::new();
    let variables = ferric_rules_core::binding::VarMap::new();
    let mut locals = evaluator::CallableLocals::default();
    let (call_depth, expression_depth) = (ctx.call_depth, ctx.expression_depth);
    let global_module = ctx.global_module;
    let allow_engine_effects = ctx.allow_engine_effects;
    // As in CLIPS, the parsed expression keeps the templates and ordered
    // relations it names in use while it runs, so its own `build` cannot
    // redefine them underneath a later assertion (CSTRCPSR4).
    ctx.engine.with_active_expressions(
        current_module,
        [std::sync::Arc::clone(expression)],
        |engine| {
            let mut child = EvalContext {
                engine,
                bindings: &bindings,
                var_map: &variables,
                callable_locals: Some(&mut locals),
                call_depth,
                expression_depth,
                current_module,
                global_module,
                method_chain: None,
                compact_fact_bindings: None,
                allow_engine_effects,
            };
            evaluator::eval_inner(&mut child, expression)
        },
    )
}

/// Whether a form starts with a construct keyword, which `build` requires.
fn is_construct(form: &SExpr) -> bool {
    form.as_list()
        .and_then(<[_]>::first)
        .and_then(SExpr::as_symbol)
        .is_some_and(|name| {
            matches!(
                name,
                "defrule"
                    | "deftemplate"
                    | "deffacts"
                    | "deffunction"
                    | "defglobal"
                    | "defgeneric"
                    | "defmethod"
                    | "defmodule"
            )
        })
}

/// The integer-range notices that `build` writes before it loads its form.
///
/// `load_str` writes those of a construct that parses. Of other text CLIPS
/// reads one token, or two when the first is `(`.
fn build_notice_count(source: &str, parsed: &ParseResult) -> usize {
    let Some(first) = parsed.integer_overflows.first() else {
        return 0;
    };
    // A lexical error discards the form, so recover what precedes the error.
    let prefix = match parsed.errors.first() {
        Some(error) if parsed.exprs.is_empty() => {
            let before = source.get(..error.span.start.offset).unwrap_or("");
            Some(parse_first_sexpr(before, FileId(0)))
        }
        _ => None,
    };
    match prefix.as_ref().unwrap_or(parsed).exprs.first() {
        Some(form) if !is_construct(form) => {
            let token = form.as_list().map_or(Some(form), <[_]>::first);
            usize::from(token.is_some_and(|token| token.span() == *first))
        }
        Some(_) if parsed.errors.is_empty() => 0,
        _ => parsed.integer_overflows.len(),
    }
}

fn build(
    ctx: &mut EvalContext<'_>,
    source: &str,
    first: &SExpr,
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    if !ctx.allow_engine_effects {
        return Err(failure(
            "build",
            &"engine mutation is unavailable while evaluating a match condition",
            span,
        ));
    }
    if !is_construct(first) {
        return Ok(boolean(ctx, false));
    }
    // Reentrant construct loading can invalidate the outer loader's provisional
    // definitions. The reference itself crashes for these initializer calls;
    // reject them explicitly rather than publishing inconsistent metadata.
    if ctx.engine.source_load_depth != 0 {
        return Err(failure(
            "build",
            &"building a construct during source loading is unsupported",
            span,
        ));
    }
    if let Some(reason) = active_definition_error(ctx, first, Some(dynamic_module(ctx))) {
        evaluator::notice(ctx, format!("{reason}\n"));
        return Ok(boolean(ctx, false));
    }
    let loaded = load_source(ctx, &source[..first.span().end.offset]);
    Ok(boolean(ctx, loaded))
}

/// Load constructs where dynamic source runs, reporting each error as output,
/// and return whether all of them loaded.
///
/// The module that the source selects stays current for the rest of a root
/// expression, as after a CLIPS command. A rule, callable or initializer
/// restores the current module of its caller, so the load must not change it.
pub(crate) fn load_source(ctx: &mut EvalContext<'_>, source: &str) -> bool {
    let caller = ctx.engine.module_registry.current_module();
    let restore = !crate::effects::is_root_context(ctx);
    let module = dynamic_module(ctx);
    ctx.engine.module_registry.set_current_module(module);
    // Defglobal initializers, rule-priming conditions, template defaults and
    // fact initializers evaluated by this load continue the caller's depth.
    let result = crate::effects::with_depth_floor(ctx, |ctx| ctx.engine.load_str(source));
    if restore {
        ctx.engine.module_registry.set_current_module(caller);
    }
    let Err(errors) = result else {
        return true;
    };
    for error in errors {
        evaluator::notice(ctx, format!("{error}\n"));
    }
    false
}

/// Replace with spaces each definition of `source` that CLIPS would refuse
/// because the construct is executing, reporting each. The rest of the source
/// keeps its locations. Returns whether any was replaced.
pub(crate) fn without_active_definitions(
    ctx: &mut EvalContext<'_>,
    source: String,
) -> (String, bool) {
    if ctx.engine.active_rules.is_empty() && ctx.engine.active_callables.is_empty() {
        return (source, false);
    }
    // A module that the source itself creates owns no executing construct.
    let mut module = Some(dynamic_module(ctx));
    let mut kept = String::with_capacity(source.len());
    let mut copied = 0;
    for form in parse_sexprs(&source, FileId(0)).exprs {
        if let Some([head, name, ..]) = form.as_list() {
            if head.as_symbol() == Some("defmodule") {
                module = name
                    .as_symbol()
                    .and_then(|name| ctx.engine.module_registry.get_by_name(name));
                continue;
            }
        }
        let Some(reason) = active_definition_error(ctx, &form, module) else {
            continue;
        };
        evaluator::notice(ctx, format!("{reason}\n"));
        let (start, end) = (form.span().start.offset, form.span().end.offset);
        kept.push_str(&source[copied..start]);
        kept.extend(
            source[start..end]
                .chars()
                .map(|character| if character == '\n' { '\n' } else { ' ' }),
        );
        copied = end;
    }
    if copied == 0 {
        return (source, false);
    }
    kept.push_str(&source[copied..]);
    (kept, true)
}

/// Why CLIPS refuses `definition` while its construct executes. `module` owns
/// an unqualified name, or is `None` for one that does not exist yet.
fn active_definition_error(
    ctx: &EvalContext<'_>,
    definition: &SExpr,
    module: Option<ModuleId>,
) -> Option<String> {
    let items = definition.as_list()?;
    let kind = items.first()?.as_symbol()?;
    if !matches!(kind, "deffunction" | "defgeneric" | "defmethod" | "defrule") {
        return None;
    }
    let parsed = crate::qualified_name::parse_qualified_name(items.get(1)?.as_symbol()?).ok()?;
    let module = match parsed.module_name() {
        Some(name) => ctx.engine.module_registry.get_by_name(name)?,
        None => module?,
    };
    let name = parsed.local_name();
    let active = if kind == "defrule" {
        ctx.engine
            .active_rules
            .iter()
            .any(|(owner, info)| *owner == module && info.name.rsplit("::").next() == Some(name))
    } else {
        ctx.engine
            .active_callables
            .iter()
            .any(|(owner, local)| *owner == module && local == name)
    };
    if !active {
        return None;
    }
    Some(match kind {
        "deffunction" => {
            format!("[DFNXPSR4] Deffunction {name} may not be redefined while it is executing.")
        }
        "defrule" => {
            format!("[CSTRCPSR4] Cannot redefine defrule {name} while it is in use.")
        }
        _ => format!(
            "[GENRCFUN1] Defgeneric {name} cannot be modified while one of its methods is executing."
        ),
    })
}
