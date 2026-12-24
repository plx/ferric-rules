//! Environment-owned builtin state and dynamic source evaluation.

use ferric_rules_core::Value;
use ferric_rules_parser::{
    parse_first_sexpr, ActionExpr, Atom, FileId, InterpretErrorKind, ParseResult, SExpr, Span,
};

use crate::effects::dynamic_module;
use crate::engine::Engine;
use crate::evaluator::{self, boolean, EvalContext, EvalError, RuntimeExpr, SourceSpan};
use crate::loader::LoadError;
use crate::modules::ModuleId;
use crate::query_source_order::Source;
use crate::unread_source::{is_in_query_actions, ReadError};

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
    let value = evaluator::eval_inner(ctx, expression)?;
    evaluator::integer_argument(&value).ok_or_else(|| EvalError::TypeError {
        function: name.to_owned(),
        expected: "INTEGER".to_owned(),
        actual: value.type_name().to_owned(),
        span: span.cloned(),
    })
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
            // Activations created so far drew from the old stream.
            ctx.engine.settle_activation_draws();
            ctx.engine.globals.random = crate::random::RandomState::seeded(seed as u32);
            Ok(Value::Void)
        }
        "random" => {
            // The reference draws before evaluating its bounds: nested random
            // calls in argument expressions consume the following values. A
            // condition can draw in the middle of a change that has already
            // created activations.
            ctx.engine.settle_activation_draws();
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
        crate::effects::require_effects(ctx, name, span)?;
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
    let module = dynamic_module(ctx);
    let read = if name == "eval" {
        let engine = &mut *ctx.engine;
        engine
            .interpret_expression(&first, module)
            .map_err(|error| {
                engine.declare_rejected_expression(&first, &error, module, false);
                (LoadError::Interpret(error), None)
            })
    } else {
        read_fact(ctx.engine, first, module)
    };
    let prepared =
        read.and_then(|expression| ctx.engine.prepare_eval_expression(&expression, module));
    let expression = match prepared {
        Ok(expression) => std::sync::Arc::new(expression),
        // CLIPS prints these errors of `assert-string`, and the evaluation goes on.
        Err((error, Some(ReadError::Refused(text)))) if name != "eval" => {
            evaluator::notice(ctx, text.unwrap_or_else(|| format!("\n{error}\n")));
            return Ok(boolean(ctx, false));
        }
        Err((error, _)) => return Err(failure(name, &error, span)),
    };
    if ctx.engine.expression_inserts_address(&expression, module) {
        let reason = if name == "eval" {
            "[STRNGFUN2] Some variables could not be accessed by the eval function"
        } else {
            "[PRNTUTIL6] Local variables can not be accessed by the assert-string function"
        };
        let reason = format!("{reason}: a slot that a fact omits defaults to a fact address");
        return Err(failure(name, &reason, span));
    }
    eval_detached(ctx, module, &expression)
}

/// Read the text of a fact as an `assert` of it. Its relation comes before any
/// error in its fields.
///
/// The first error counts, also if it comes before one of the parser.
fn read_fact(
    engine: &mut Engine,
    fact: SExpr,
    module: ModuleId,
) -> Result<ActionExpr, (LoadError, Option<ReadError>)> {
    let span = fact.span();
    let relation = fact
        .as_list()
        .and_then(|fields| fields.first()?.as_symbol());
    if let Some(name) = relation {
        engine
            .check_relation(name, false, module, &span)
            .map_err(|error| {
                let text = "[MODULDEF1] Illegal use of the module specifier.";
                (error, Some(ReadError::refused(text)))
            })?;
    }
    let assert = Span::point(span.start, span.file_id);
    let assert = SExpr::Atom(Atom::Symbol("assert".to_owned()), assert);
    let command = SExpr::List(vec![assert, fact], span);
    engine
        .interpret_expression(&command, module)
        .map_err(|error| {
            let mut in_query = false;
            if let Some((part, end)) = engine.expression_before(&command, &error, module) {
                in_query = is_in_query_actions(&part, end);
                let source = Source::Expressions(std::slice::from_ref(&part));
                if let earlier @ Some(_) = engine.declare_part(source, module, end) {
                    let rejected = engine.prepare_eval_expression(&part, module);
                    let error =
                        rejected.map_or_else(|(error, _)| error, |_| LoadError::Interpret(error));
                    return (error, earlier);
                }
            }
            let refused = match error.kind {
                _ if in_query => ReadError::Syntax,
                // CLIPS breaks this line.
                InterpretErrorKind::ReservedName => {
                    ReadError::refused(&error.message.replace(" meaning and ", " meaning\nand "))
                }
                InterpretErrorKind::FunctionName => {
                    ReadError::refused("[EXPRNPSR1] A function name must be a symbol")
                }
                InterpretErrorKind::ExpectedExpression => {
                    ReadError::refused("[EXPRNPSR2] Expected a constant, variable, or expression.")
                }
                InterpretErrorKind::DuplicateQueryMember => ReadError::Refused(None),
                _ => ReadError::Syntax,
            };
            (LoadError::Interpret(error), Some(refused))
        })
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
                global_module: None,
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
    crate::effects::require_effects(ctx, "build", span)?;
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
    let loaded = load_source(ctx, &source[..first.span().end.offset], span)?;
    Ok(boolean(ctx, loaded))
}

/// Load constructs where dynamic source runs, reporting each error as output,
/// and return whether all of them loaded. Exceeding the limit on partial
/// matches stops the evaluation.
///
/// As in CLIPS, the module that the source selects stays current for the rest
/// of the calling body or root expression.
pub(crate) fn load_source(
    ctx: &mut EvalContext<'_>,
    source: &str,
    span: Option<&SourceSpan>,
) -> Result<bool, EvalError> {
    // Defglobal initializers, rule-priming conditions, template defaults and
    // fact initializers evaluated by this load continue the caller's depth.
    let result = crate::effects::with_depth_floor(ctx, |ctx| ctx.engine.load_str_at(source, 1, 1));
    crate::effects::check_partial_match_limit(ctx.engine, span)?;
    let Err(errors) = result else {
        return Ok(true);
    };
    for error in errors {
        let notice = match &error {
            crate::LoadError::Compile(reason) => crate::Engine::definition_notice(reason),
            _ => None,
        };
        let text = notice.map_or_else(|| error.to_string(), ToOwned::to_owned);
        evaluator::notice(ctx, format!("{text}\n"));
    }
    Ok(false)
}
