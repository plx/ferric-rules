//! Commands of the CLIPS prompt that rules, callables and expressions can call
//! too: listings, `run`, `load`, and construct removal.

use std::path::Path;

use ferric_rules_core::beta::RuleId;
use ferric_rules_core::Value;

use crate::actions::ActionError;
use crate::effects::{
    check_partial_match_limit, dynamic_module, require_effects, with_depth_floor,
};
use crate::evaluator::{
    self, argument_type_notice, eval_inner, missing_item_notice, EvalContext, EvalError,
    RuntimeExpr, SourceSpan,
};
use crate::execution::{HaltReason, RunLimit};
use crate::inspection::ListingScope;
use crate::introspection::construct_argument;
use crate::modules::ModuleId;
use crate::qualified_name::parse_qualified_name;

/// The deffacts that CLIPS predefines in MAIN.
const INITIAL_FACT: &str = "initial-fact";

pub(crate) fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "agenda"
            | "clear-focus-stack"
            | "facts"
            | "get-current-module"
            | "list-defrules"
            | "list-focus-stack"
            | "load"
            | "pop-focus"
            | "ppdefrule"
            | "rules"
            | "run"
            | "set-current-module"
            | "undeffacts"
            | "undefrule"
    )
}

pub(crate) fn eval(
    ctx: &mut EvalContext<'_>,
    name: &str,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    evaluator::validate_expanded_arity(ctx, name, args.len(), span)?;
    match name {
        "agenda" => {
            if let Some(scope) = module_argument(ctx, name, args)? {
                let text = ctx.engine.agenda_listing(scope);
                display(ctx, text);
            }
        }
        // CLIPS registers one command under both names, and its notices use
        // this one.
        "rules" | "list-defrules" => {
            if let Some(scope) = module_argument(ctx, "list-defrules", args)? {
                let text = ctx.engine.rule_listing(scope);
                display(ctx, text);
            }
        }
        "list-focus-stack" => {
            let text = ctx.engine.focus_listing();
            display(ctx, text);
        }
        "clear-focus-stack" => {
            require_effects(ctx, name, span)?;
            while ctx.engine.module_registry.pop_focus().is_some() {}
        }
        "pop-focus" => {
            require_effects(ctx, name, span)?;
            let popped = ctx.engine.module_registry.pop_focus();
            return module_symbol(ctx, name, popped, span);
        }
        "get-current-module" => {
            let current = dynamic_module(ctx);
            return module_symbol(ctx, name, Some(current), span);
        }
        "set-current-module" => return set_current_module(ctx, args, span),
        "facts" => facts(ctx, args, span)?,
        "run" => run(ctx, args, span)?,
        "load" => return load(ctx, args, span),
        "ppdefrule" => {
            if let Some(rule) = construct_argument(ctx, name, &args[0], "defrule name")? {
                if let Some(id) = find_rules(ctx, &rule).first() {
                    let text = ctx.engine.rule_source(*id);
                    display(ctx, text);
                } else {
                    missing_item_notice(ctx, "defrule", &rule);
                }
            }
        }
        "undefrule" => {
            if let Some(rule) = construct_argument(ctx, name, &args[0], "defrule name")? {
                undefrule(ctx, &rule);
            }
        }
        "undeffacts" => {
            if let Some(definition) = construct_argument(ctx, name, &args[0], "deffacts name")? {
                undeffacts(ctx, &definition, span)?;
            }
        }
        _ => {
            return Err(EvalError::UnknownFunction {
                name: name.to_owned(),
                span: span.cloned(),
            })
        }
    }
    Ok(Value::Void)
}

/// The name of `module`, or FALSE for none.
pub(crate) fn module_symbol(
    ctx: &mut EvalContext<'_>,
    function: &str,
    module: Option<ModuleId>,
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    let engine = &mut *ctx.engine;
    let name = module
        .and_then(|module| engine.module_registry.module_name(module))
        .unwrap_or("FALSE");
    engine
        .symbol_table
        .intern_symbol(name, engine.config.string_encoding)
        .map(Value::Symbol)
        .map_err(|error| unsupported(function, &error.to_string(), span))
}

/// `(set-current-module NAME)` returns the module that was current. As in
/// CLIPS, an unknown name changes nothing and evaluation continues.
fn set_current_module(
    ctx: &mut EvalContext<'_>,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    let function = "set-current-module";
    require_effects(ctx, function, span)?;
    let previous = dynamic_module(ctx);
    let value = eval_inner(ctx, &args[0])?;
    let Some(name) = symbol_text(ctx, &value) else {
        return Err(EvalError::TypeError {
            function: function.to_owned(),
            expected: "SYMBOL module name".to_owned(),
            actual: value.type_name().to_owned(),
            span: span.cloned(),
        });
    };
    if let Some(module) = ctx.engine.module_registry.get_by_name(&name) {
        ctx.engine.module_registry.set_current_module(module);
    } else {
        missing_item_notice(ctx, "defmodule", &name);
    }
    module_symbol(ctx, function, Some(previous), span)
}

/// Queue a listing on the channel of the CLIPS display router.
fn display(ctx: &mut EvalContext<'_>, text: String) {
    if !text.is_empty() {
        ctx.engine.globals.push_printout_event("t".to_owned(), text);
    }
}

fn unsupported(name: &str, reason: &str, span: Option<&SourceSpan>) -> EvalError {
    EvalError::UnsupportedOperation {
        operation: name.to_owned(),
        reason: reason.to_owned(),
        span: span.cloned(),
    }
}

fn symbol_text(ctx: &EvalContext<'_>, value: &Value) -> Option<String> {
    let Value::Symbol(symbol) = value else {
        return None;
    };
    Some(
        ctx.engine
            .symbol_table
            .resolve_symbol_str(*symbol)
            .unwrap_or("")
            .to_owned(),
    )
}

/// The module or modules an optional defmodule argument names, by default the
/// current one. A value that names no module is reported as `function`'s and
/// yields `None`; evaluation continues.
pub(crate) fn module_argument(
    ctx: &mut EvalContext<'_>,
    function: &str,
    args: &[RuntimeExpr],
) -> Result<Option<ListingScope>, EvalError> {
    let Some(argument) = args.first() else {
        return Ok(Some(ListingScope::Module(dynamic_module(ctx))));
    };
    let Some(name) = construct_argument(ctx, function, argument, "defmodule name")? else {
        return Ok(None);
    };
    let scope = module_scope(ctx, &name);
    if scope.is_none() {
        argument_type_notice(ctx, function, 1, "defmodule name");
    }
    Ok(scope)
}

fn module_scope(ctx: &EvalContext<'_>, name: &str) -> Option<ListingScope> {
    match ctx.engine.module_registry.get_by_name(name) {
        Some(module) => Some(ListingScope::Module(module)),
        None => (name == "*").then_some(ListingScope::AllModules),
    }
}

/// The module and local name of the `construct` that CLIPS finds for `raw`: in
/// the module of a qualified name, otherwise in the current module or, if that
/// has none, in the one module it imports it from. `owners` returns the modules
/// that define a local name.
fn find_construct(
    ctx: &EvalContext<'_>,
    raw: &str,
    construct: &str,
    owners: impl Fn(&str) -> Vec<ModuleId>,
) -> Option<(ModuleId, String)> {
    let parsed = parse_qualified_name(raw).ok()?;
    let local = parsed.local_name();
    let mut owners = owners(local);
    if let Some(module) = parsed.module_name() {
        let module = ctx.engine.module_registry.get_by_name(module)?;
        return owners.contains(&module).then(|| (module, local.to_owned()));
    }
    let current = dynamic_module(ctx);
    if owners.contains(&current) {
        return Some((current, local.to_owned()));
    }
    owners.retain(|owner| {
        ctx.engine
            .module_registry
            .is_construct_visible(current, *owner, construct, local)
    });
    match owners.as_slice() {
        [owner] => Some((*owner, local.to_owned())),
        _ => None,
    }
}

/// Every compiled variant of the rule that `raw` names, in definition order.
fn find_rules(ctx: &EvalContext<'_>, raw: &str) -> Vec<RuleId> {
    let engine = &*ctx.engine;
    let found = find_construct(ctx, raw, "defrule", |local| {
        engine
            .rule_declarations
            .iter()
            .filter(|(_, name)| name == local)
            .map(|(module, _)| *module)
            .collect()
    });
    found.map_or_else(Vec::new, |(module, local)| {
        engine.compiled_rules(|owner, name| owner == module && name == local)
    })
}

/// Remove one rule, or with `*` the rules of the current module. CLIPS cannot
/// remove a rule while conditions are being matched.
fn undefrule(ctx: &mut EvalContext<'_>, raw: &str) {
    let found = find_rules(ctx, raw);
    let module = dynamic_module(ctx);
    if found.is_empty() && raw != "*" {
        missing_item_notice(ctx, "defrule", raw);
    } else if !ctx.allow_engine_effects {
        let names = if found.is_empty() {
            let declarations = ctx.engine.rule_declarations.iter();
            declarations
                .filter(|(owner, _)| *owner == module)
                .map(|(_, name)| name.clone())
                .collect()
        } else {
            vec![raw.to_owned()]
        };
        undeletable_notices(ctx, "defrule", &names);
    } else if found.is_empty() {
        let rules = ctx.engine.compiled_rules(|owner, _| owner == module);
        ctx.engine.remove_compiled_rules(&rules);
    } else {
        ctx.engine.remove_compiled_rules(&found);
    }
}

/// Remove one deffacts, or with `*` those of the current module. CLIPS cannot
/// remove a deffacts while a reset asserts them. It treats `initial-fact` like
/// any other, but Ferric keeps that definition: naming it is an error.
fn undeffacts(
    ctx: &mut EvalContext<'_>,
    raw: &str,
    span: Option<&SourceSpan>,
) -> Result<(), EvalError> {
    let main = ctx.engine.module_registry.main_module_id();
    let module = dynamic_module(ctx);
    let found = find_construct(ctx, raw, "deffacts", |local| {
        let definitions = ctx.engine.registered_deffacts.iter();
        definitions
            .filter(|definition| definition.name == local)
            .map(|definition| definition.module)
            .chain((local == INITIAL_FACT).then_some(main))
            .collect()
    });
    if found.is_none() && raw != "*" {
        missing_item_notice(ctx, "deffacts", raw);
    } else if ctx.engine.reset_in_progress {
        let names = if found.is_none() {
            let definitions = ctx.engine.registered_deffacts.iter();
            (module == main)
                .then(|| INITIAL_FACT.to_owned())
                .into_iter()
                .chain(
                    definitions
                        .filter(|definition| definition.module == module)
                        .map(|definition| definition.name.clone()),
                )
                .collect()
        } else {
            vec![raw.to_owned()]
        };
        undeletable_notices(ctx, "deffacts", &names);
    } else if let Some((module, local)) = found {
        if local == INITIAL_FACT && module == main {
            return Err(unsupported(
                "undeffacts",
                "the built-in initial-fact definition is protected",
                span,
            ));
        }
        ctx.engine
            .registered_deffacts
            .retain(|definition| definition.module != module || definition.name != local);
    } else {
        ctx.engine
            .registered_deffacts
            .retain(|definition| definition.module != module);
    }
    Ok(())
}

/// Print CLIPS's recoverable `PRNTUTIL4` notice for each construct in use.
fn undeletable_notices(ctx: &mut EvalContext<'_>, kind: &str, names: &[String]) {
    for name in names {
        evaluator::notice(
            ctx,
            format!("[PRNTUTIL4] Unable to delete {kind} {name}.\n"),
        );
    }
}

/// An evaluated INTEGER argument. CLIPS truncates a computed FLOAT to one.
fn integer(value: &Value) -> Option<i64> {
    match *value {
        Value::Integer(value) => Some(value),
        #[allow(clippy::cast_possible_truncation)]
        Value::Float(value) => Some(value as i64),
        _ => None,
    }
}

/// `(facts [MODULE] [START [END [MAXIMUM]]])`. Unlike the other listings, a
/// bad argument stops the evaluation, as in CLIPS.
fn facts(
    ctx: &mut EvalContext<'_>,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<(), EvalError> {
    let mut scope = ListingScope::Module(dynamic_module(ctx));
    // Start, end and maximum. A module takes no place among them.
    let mut limits = [None; 3];
    let mut first_limit = 0;
    if let Some(argument) = args.first() {
        let value = eval_inner(ctx, argument)?;
        if let Some(name) = symbol_text(ctx, &value) {
            let Some(named) = module_scope(ctx, &name) else {
                missing_item_notice(ctx, "defmodule", &name);
                return Err(unsupported("facts", "unknown module", span));
            };
            scope = named;
        } else {
            // Only a later argument may be a FLOAT.
            let start = match value {
                Value::Integer(start) => Some(start),
                _ => None,
            };
            let start = fact_limit(start, &value, 1, "symbol or positive number", span)?;
            limits[0] = Some(start);
            first_limit = 1;
        }
    }
    let later = limits[first_limit..].iter_mut().zip(args.iter().skip(1));
    for (offset, (limit, argument)) in later.enumerate() {
        let value = eval_inner(ctx, argument)?;
        let number = integer(&value);
        *limit = Some(fact_limit(
            number,
            &value,
            offset + 2,
            "positive number",
            span,
        )?);
    }
    let [start, end, maximum] = limits;
    let text = ctx
        .engine
        .fact_listing_text(scope, start.unwrap_or(0), end, maximum)
        .map_err(|error| unsupported("facts", &error.to_string(), span))?;
    display(ctx, text);
    Ok(())
}

/// `limit` is what the evaluated `value` means as an INTEGER.
fn fact_limit(
    limit: Option<i64>,
    value: &Value,
    position: usize,
    expected: &str,
    span: Option<&SourceSpan>,
) -> Result<u64, EvalError> {
    let nonnegative = limit.and_then(|limit| u64::try_from(limit).ok());
    nonnegative.ok_or_else(|| EvalError::TypeError {
        function: "facts".to_owned(),
        expected: format!("{expected} as argument #{position}"),
        actual: limit.map_or_else(|| value.type_name().to_owned(), |limit| limit.to_string()),
        span: span.cloned(),
    })
}

/// `(run [LIMIT])`. As in CLIPS, a run that is already in progress makes this
/// do nothing, and a negative limit means none.
///
/// A run started by an expression fires its rules inside that evaluation, so
/// each firing costs it one iteration of the action-loop budget. The rules
/// themselves have a budget per activation, as in any run.
fn run(
    ctx: &mut EvalContext<'_>,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<(), EvalError> {
    let limit = match args.first() {
        Some(argument) => {
            let value = eval_inner(ctx, argument)?;
            let Some(limit) = integer(&value) else {
                return Err(EvalError::TypeError {
                    function: "run".to_owned(),
                    expected: "INTEGER".to_owned(),
                    actual: value.type_name().to_owned(),
                    span: span.cloned(),
                });
            };
            usize::try_from(limit).ok()
        }
        None => None,
    };
    if !ctx.engine.active_rules.is_empty() {
        return Ok(());
    }
    require_effects(ctx, "run", span)?;
    if ctx.engine.source_load_depth != 0 {
        return Err(unsupported(
            "run",
            "running rules during source loading is unsupported",
            span,
        ));
    }
    // Each activation keeps and releases the facts that it retracts itself.
    let retired_facts = std::mem::take(&mut ctx.engine.retired_facts);
    let fired = with_depth_floor(ctx, |ctx| fire_rules(ctx, limit, span));
    ctx.engine.retired_facts = retired_facts;
    ctx.engine.finish_run();
    let fired = fired?;
    // CLIPS counts its limit down and then compares what is left with the
    // number of rules fired, so a run of half its limit is reported too.
    if limit.and_then(|limit| limit.checked_sub(fired)) == Some(fired) {
        ctx.engine.globals.push_printout_event(
            "wdialog".to_owned(),
            "rule firing limit reached\n".to_owned(),
        );
    }
    Ok(())
}

/// Fire up to `limit` rules and return their number. An action error stops
/// the evaluation that started the run, as its halt does in CLIPS.
fn fire_rules(
    ctx: &mut EvalContext<'_>,
    limit: Option<usize>,
    span: Option<&SourceSpan>,
) -> Result<usize, EvalError> {
    check_partial_match_limit(ctx.engine, span)?;
    // The first activation discards output still queued by an expression.
    ctx.engine.flush_expression_output();
    ctx.engine.begin_run();
    let mut fired = 0;
    while limit.map_or(true, |limit| fired < limit) {
        evaluator::consume_action_loop_iteration(&ctx.engine.config, "run", span.cloned())?;
        let budget = ctx.engine.config.suspend_action_loop_budget();
        let result = ctx.engine.run_inner(RunLimit::Count(1), false);
        ctx.engine.config.resume_action_loop_budget(budget);
        fired += result.rules_fired;
        match result.halt_reason {
            HaltReason::LimitReached => {}
            HaltReason::AgendaEmpty | HaltReason::HaltRequested => break,
            HaltReason::ActionError => {
                return Err(match ctx.engine.action_diagnostics.pop() {
                    Some(ActionError::Evaluator(error)) => error,
                    Some(error) => unsupported("run", &error.to_string(), span),
                    None => unsupported("run", "a rule action failed", span),
                })
            }
        }
    }
    Ok(fired)
}

/// `(load FILE)`: TRUE when every construct loaded. As in CLIPS, a file that
/// cannot be opened and constructs that do not load are notices, and
/// evaluation continues after the other constructs of the file load.
fn load(
    ctx: &mut EvalContext<'_>,
    args: &[RuntimeExpr],
    span: Option<&SourceSpan>,
) -> Result<Value, EvalError> {
    let value = eval_inner(ctx, &args[0])?;
    let filename = match &value {
        Value::String(name) => Some(name.as_str().to_owned()),
        value => symbol_text(ctx, value),
    };
    let loaded = if let Some(filename) = filename {
        load_file(ctx, &filename, span)?
    } else {
        argument_type_notice(ctx, "load", 1, "file name");
        false
    };
    Ok(evaluator::boolean(ctx, loaded))
}

fn load_file(
    ctx: &mut EvalContext<'_>,
    filename: &str,
    span: Option<&SourceSpan>,
) -> Result<bool, EvalError> {
    let source = match crate::source_limits::read_source_file(Path::new(filename)) {
        Ok(source) => source,
        Err(crate::LoadError::Io(_)) => {
            evaluator::notice(
                ctx,
                format!("[ARGACCES2] Function load was unable to open file {filename}.\n"),
            );
            return Ok(false);
        }
        Err(error) => {
            evaluator::notice(ctx, format!("{error}\n"));
            return Ok(false);
        }
    };
    require_effects(ctx, "load", span)?;
    // See `build`: the outer loader still owns provisional definitions.
    if ctx.engine.source_load_depth != 0 {
        return Err(unsupported(
            "load",
            "loading a file during source loading is unsupported",
            span,
        ));
    }
    crate::environment::load_source(ctx, &source, span)
}
