use std::env;
use std::fs;
use std::path::PathBuf;

use ferric_rules::core::{
    ConflictResolutionStrategy, ExternalAddress, ExternalTypeId, Fact, StringEncoding, Value,
};
use ferric_rules::runtime::{
    Engine, EngineConfig, EngineError, HaltReason, HostValue, LoadError, RunLimit,
    SerializationFormat,
};
use serde_json::{json, Value as JsonValue};

const HIGH_ID_ITERATIONS: usize = 1;

fn root() -> Result<PathBuf, String> {
    env::var_os("FERRIC_BINDINGS_CONFORMANCE_ROOT")
        .map(PathBuf::from)
        .ok_or_else(|| "FERRIC_BINDINGS_CONFORMANCE_ROOT is not set".to_string())
}

fn fixture(name: &str) -> Result<String, String> {
    let path = root()?
        .join("tests")
        .join("bindings-conformance")
        .join("fixtures")
        .join(name);
    fs::read_to_string(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))
}

fn load(engine: &mut Engine, source: &str) -> Result<(), String> {
    engine
        .load_str(source)
        .map(|_| ())
        .map_err(|errors| format!("load failed: {errors:?}"))
}

fn new_with_fixture(name: &str) -> Result<Engine, String> {
    Engine::with_rules(&fixture(name)?).map_err(|error| format!("init failed: {error}"))
}

fn halt_reason(reason: HaltReason) -> &'static str {
    match reason {
        HaltReason::AgendaEmpty => "agenda_empty",
        HaltReason::LimitReached => "limit_reached",
        HaltReason::HaltRequested => "halt_requested",
        HaltReason::ActionError => "action_error",
    }
}

fn normalize_value(value: &Value, engine: &Engine) -> JsonValue {
    match value {
        Value::Void => json!({"type": "void"}),
        Value::Integer(value) => json!({"type": "integer", "value": value.to_string()}),
        Value::Float(value) => json!({"type": "float", "value": value.to_string()}),
        Value::Symbol(symbol) => json!({
            "type": "symbol",
            "value": engine.resolve_core_symbol(*symbol).unwrap_or("<unknown>")
        }),
        Value::InstanceName(name) => json!({
            "type": "instance_name",
            "value": engine.resolve_core_symbol(name.as_symbol()).unwrap_or("<unknown>")
        }),
        Value::String(value) => json!({"type": "string", "value": value.as_str()}),
        Value::Multifield(values) => json!({
            "type": "multifield",
            "value": values
                .as_slice()
                .iter()
                .map(|value| normalize_value(value, engine))
                .collect::<Vec<_>>()
        }),
        Value::ExternalAddress(_) => json!({"type": "external_address"}),
        Value::FactAddress(address) => json!({
            "type": "fact_address", "public_index": address.public_index(),
        }),
    }
}

fn asserted_field(engine: &mut Engine, value: impl Into<HostValue>) -> Result<JsonValue, String> {
    let value: HostValue = value.into();
    let id = engine
        .assert_ordered("probe", value)
        .map_err(|error| error.to_string())?;
    let fact = engine
        .get_fact(id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "asserted fact disappeared".to_string())?;
    match fact {
        Fact::Ordered(fact) => fact
            .fields
            .first()
            .map(|value| normalize_value(value, engine))
            .ok_or_else(|| "asserted fact has no field".to_string()),
        Fact::Template(_) => Err("expected ordered fact".to_string()),
    }
}

fn value_case(case_id: &str) -> Result<JsonValue, String> {
    let mut engine = Engine::new(EngineConfig::default());
    match case_id {
        "value.void" | "value.void.nested" => {
            let value = if case_id.ends_with(".nested") {
                Value::Multifield(Box::new([Value::Void].into_iter().collect()))
            } else {
                Value::Void
            };
            let rejected = matches!(
                engine.assert_ordered("probe", value),
                Err(EngineError::InvalidHostValue(_))
            );
            Ok(
                json!({"ingress": if rejected {"rejected"} else {"accepted"}, "facts": engine.facts().unwrap().count()}),
            )
        }
        "value.integer.boundaries" => {
            let minimum = asserted_field(&mut engine, Value::Integer(i64::MIN))?;
            let maximum = asserted_field(&mut engine, Value::Integer(i64::MAX))?;
            Ok(json!({"minimum": minimum, "maximum": maximum}))
        }
        "value.float" => asserted_field(&mut engine, Value::Float(1.5)),
        "value.symbol.explicit" => {
            let symbol = engine
                .intern_symbol("red")
                .map_err(|error| error.to_string())?;
            asserted_field(&mut engine, HostValue::from(symbol))
        }
        "value.instance-name.explicit" => {
            let name = engine
                .instance_name_value("widget")
                .map_err(|error| error.to_string())?;
            asserted_field(&mut engine, name)
        }
        "value.string.explicit" | "value.string.plain-host" => {
            let value = engine
                .create_string("red")
                .map_err(|error| error.to_string())?;
            asserted_field(&mut engine, Value::String(value))
        }
        "value.multifield.nested" => {
            let blue = engine
                .intern_symbol("blue")
                .map_err(|error| error.to_string())?;
            let text = engine
                .create_string("text")
                .map_err(|error| error.to_string())?;
            let nested =
                HostValue::multifield(vec![9_i64.into()]).map_err(|error| error.to_string())?;
            let values = HostValue::multifield(vec![
                0_i64.into(),
                7_i64.into(),
                2.5_f64.into(),
                blue.into(),
                text.into(),
                nested,
            ])
            .map_err(|error| error.to_string())?;
            asserted_field(&mut engine, values)
        }
        "value.external-address" => {
            let external = Value::ExternalAddress(ExternalAddress {
                type_id: ExternalTypeId(7),
                token: 42,
            });
            let accepted = engine.assert_ordered("probe", vec![external]).is_ok();
            Ok(json!({
                "host_representation": "opaque",
                "ingress": if accepted { "accepted" } else { "rejected" }
            }))
        }
        "value.fact-address" => fact_address_case(),
        _ => Err(format!("unknown value case {case_id}")),
    }
}

/// Read a rule's fact address from a global and from every fact, where one slot
/// keeps its dummy default, then try to assert both.
fn fact_address_case() -> Result<JsonValue, String> {
    let mut engine = new_with_fixture("fact-address.clp")?;
    engine
        .run(RunLimit::Unlimited)
        .map_err(|error| error.to_string())?;
    let address = engine
        .get_global("address")
        .cloned()
        .ok_or_else(|| "global address is missing".to_string())?;
    let facts: Vec<_> = engine
        .facts()
        .map_err(|error| error.to_string())?
        .map(|(_, fact)| fact)
        .collect();
    let slots = facts
        .iter()
        .find_map(|fact| match fact {
            Fact::Template(fact) => Some(&fact.slots),
            Fact::Ordered(_) => None,
        })
        .ok_or_else(|| "holder fact is missing".to_string())?;
    let [at, unset] = &slots[..] else {
        return Err("holder fact does not have two slots".to_string());
    };
    let observed = json!({
        "at": normalize_value(at, &engine),
        "count": facts.len(),
        "unset": normalize_value(unset, &engine),
    });
    let egress = normalize_value(&address, &engine);
    let dummy = unset.clone();
    let mut ingress = |value: Value| match engine.assert_ordered("probe", value) {
        Ok(_) => Ok("accepted"),
        Err(EngineError::InvalidHostValue(_)) => Ok("rejected"),
        Err(error) => Err(error.to_string()),
    };
    Ok(json!({
        "egress": egress,
        "facts": observed,
        "ingress": {"address": ingress(address)?, "dummy": ingress(dummy)?}
    }))
}

fn configuration_default() -> JsonValue {
    let config = EngineConfig::default();
    let engine = Engine::new(config.clone());
    let unicode = engine
        .create_string("é")
        .map(|_| "accepted")
        .unwrap_or("rejected");
    let strategy = match config.strategy {
        ConflictResolutionStrategy::Depth => "depth",
        ConflictResolutionStrategy::Breadth => "breadth",
        ConflictResolutionStrategy::Lex => "lex",
        ConflictResolutionStrategy::Mea => "mea",
    };
    json!({
        "max_call_depth": config.max_call_depth,
        "strategy": strategy,
        "unicode": unicode
    })
}

fn configuration_custom() -> Result<JsonValue, String> {
    let mut config = EngineConfig::from(StringEncoding::Ascii);
    config.max_call_depth = 1;
    let mut engine = Engine::new(config);
    let ascii_unicode = if engine.create_string("é").is_err() {
        "rejected"
    } else {
        "accepted"
    };
    load(&mut engine, &fixture("custom-config.clp")?)?;
    engine.reset().map_err(|error| error.to_string())?;
    let run = engine
        .run(RunLimit::Unlimited)
        .map_err(|error| error.to_string())?;
    if run.halt_reason != HaltReason::ActionError {
        return Err("custom max_call_depth did not bound recursion".to_string());
    }
    Ok(json!({
        "ascii_unicode": ascii_unicode,
        "max_call_depth": "configurable",
        "strategy_count": 4
    }))
}

fn configuration_observation(
    fixture_name: &str,
    config: EngineConfig,
) -> Result<JsonValue, String> {
    let mut engine = Engine::with_rules_config(&fixture(fixture_name)?, config)
        .map_err(|error| format!("init failed: {error}"))?;
    let unicode = engine
        .create_string("é")
        .map(|_| "accepted")
        .unwrap_or("rejected");
    let run = engine
        .run(RunLimit::Unlimited)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "halt_reason": halt_reason(run.halt_reason),
        "unicode": unicode
    }))
}

fn configuration_strategy_fired(config: EngineConfig) -> Result<usize, String> {
    let mut engine =
        Engine::with_rules_config(&fixture("configuration-strategy-order.clp")?, config)
            .map_err(|error| format!("init failed: {error}"))?;
    let run = engine
        .run(RunLimit::Unlimited)
        .map_err(|error| error.to_string())?;
    Ok(run.rules_fired)
}

fn configuration_isolation() -> Result<JsonValue, String> {
    let mut encoding_ascii = EngineConfig::default();
    encoding_ascii.string_encoding = StringEncoding::Ascii;

    let mut strategy_breadth = EngineConfig::default();
    strategy_breadth.strategy = ConflictResolutionStrategy::Breadth;

    let mut depth_one = EngineConfig::default();
    depth_one.max_call_depth = 1;

    let mut depth_256 = EngineConfig::default();
    depth_256.max_call_depth = 256;

    let strategy_fired = configuration_strategy_fired(strategy_breadth.clone())?;
    let mut strategy_observation =
        configuration_observation("configuration-default-depth.clp", strategy_breadth)?;
    strategy_observation["strategy_fired"] = json!(strategy_fired);

    Ok(json!({
        "depth_1_only": configuration_observation("custom-config.clp", depth_one)?,
        "depth_256_only": configuration_observation(
            "configuration-default-depth.clp",
            depth_256
        )?,
        "encoding_ascii_only": configuration_observation(
            "configuration-default-depth.clp",
            encoding_ascii
        )?,
        "strategy_breadth_only": strategy_observation
    }))
}

fn configuration_partial_match_limit() -> Result<JsonValue, String> {
    let mut config = EngineConfig::default();
    config.max_partial_matches = std::num::NonZeroUsize::new(4);
    let mut engine = Engine::with_rules_config(&fixture("partial-match-limit.clp")?, config)
        .map_err(|error| format!("init failed: {error}"))?;
    observe_match_limit(
        &mut engine,
        |error| matches!(error, EngineError::PartialMatchLimit { limit: 4 }),
        "(assert (item 1) (item 2))",
        |engine| Ok(engine.assert_ordered("tag", 1_i64).err()),
        "(assert (item 1) (tag 1))",
    )
}

fn configuration_split_attempt_limit() -> Result<JsonValue, String> {
    let mut config = EngineConfig::default();
    config.max_split_attempts = std::num::NonZeroUsize::new(10_000);
    let mut engine = Engine::with_rules_config(&fixture("split-attempt-limit.clp")?, config)
        .map_err(|error| format!("init failed: {error}"))?;
    let exceeding = fixture("split-attempt-limit-fact.clp")?;
    observe_match_limit(
        &mut engine,
        |error| matches!(error, EngineError::SplitAttemptLimit { limit: 10_000 }),
        "(assert (seq x 1))",
        |engine| match engine.load_str(&exceeding) {
            Ok(_) => Ok(None),
            Err(mut errors) => match errors.swap_remove(0) {
                LoadError::Engine(error) => Ok(Some(error)),
                error => Err(error.to_string()),
            },
        },
        "(assert (seq x 2))",
    )
}

/// Observe an assertion that exceeds a limit, and the engine after it. The error
/// of the assertion is what `exceeding` returns.
fn observe_match_limit(
    engine: &mut Engine,
    is_limit: impl Fn(&EngineError) -> bool,
    before: &str,
    exceeding: impl FnOnce(&mut Engine) -> Result<Option<EngineError>, String>,
    after: &str,
) -> Result<JsonValue, String> {
    let load = |engine: &mut Engine, source: &str| match engine.load_str(source) {
        Ok(_) => Ok(()),
        Err(errors) => Err(format!("{errors:?}")),
    };
    let outcome = |failed: Option<EngineError>| match failed {
        None => "accepted",
        Some(error) if is_limit(&error) => "resource_limit",
        Some(_) => "other_error",
    };
    load(engine, before)?;
    let asserted = outcome(exceeding(engine)?);
    let run = outcome(engine.run(RunLimit::Unlimited).err());
    let facts = engine.fact_count();
    engine.reset().map_err(|error| error.to_string())?;
    load(engine, after)?;
    let after_reset = engine
        .run(RunLimit::Unlimited)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "assert": asserted,
        "facts": facts,
        "fired_after_reset": after_reset.rules_fired,
        "run": run
    }))
}

fn error_case(case_id: &str) -> Result<JsonValue, String> {
    let mut engine = Engine::new(EngineConfig::default());
    let family = match case_id {
        "error.parse" => match engine.load_str("(defrule incomplete") {
            Err(errors)
                if errors
                    .iter()
                    .any(|error| matches!(error, LoadError::Parse(_))) =>
            {
                "parse"
            }
            other => return Err(format!("unexpected parse probe result: {other:?}")),
        },
        "error.compile" => match engine.load_str("(defrule bad => (nonexistent-fn))") {
            Err(errors)
                if errors
                    .iter()
                    .any(|error| matches!(error, LoadError::Compile(_))) =>
            {
                "compile"
            }
            other => return Err(format!("unexpected compile probe result: {other:?}")),
        },
        "error.unsupported-construct" => match engine.load_str("(defclass Probe (is-a USER))") {
            Err(errors)
                if errors
                    .iter()
                    .any(|error| matches!(error, LoadError::UnsupportedForm { .. })) =>
            {
                "compile"
            }
            other => return Err(format!("unexpected unsupported probe result: {other:?}")),
        },
        "error.runtime" => {
            let id = engine
                .assert_ordered("stale", Vec::<Value>::new())
                .map_err(|error| error.to_string())?;
            engine.retract(id).map_err(|error| error.to_string())?;
            match engine.retract(id) {
                Err(EngineError::FactNotFound(_)) => "fact_not_found",
                other => return Err(format!("unexpected runtime probe result: {other:?}")),
            }
        }
        _ => return Err(format!("unknown error case {case_id}")),
    };
    Ok(json!({"family": family}))
}

/// Assert facts of the templates that names with and without a module mean.
fn fact_template_names() -> Result<JsonValue, String> {
    let mut engine = new_with_fixture("template-names.clp")?;
    let mut asserted = serde_json::Map::new();
    for name in [
        "note",
        "A::note",
        "MAIN::note",
        "record",
        "A::record",
        "NONE::record",
    ] {
        let outcome = match engine.assert_template(name, &["value"], vec![Value::Integer(7)]) {
            Ok(_) => "accepted",
            Err(EngineError::TemplateNotFound(_)) => "not_found",
            Err(error) => return Err(error.to_string()),
        };
        asserted.insert(name.to_owned(), json!(outcome));
    }
    Ok(JsonValue::Object(asserted))
}

fn fact_lifecycle() -> Result<JsonValue, String> {
    let mut engine = Engine::new(EngineConfig::default());
    load(&mut engine, &fixture("template.clp")?)?;
    engine.reset().map_err(|error| error.to_string())?;

    let ordered_id = engine
        .assert_ordered("ordered", vec![Value::Integer(7)])
        .map_err(|error| error.to_string())?;
    let ordered_snapshot = engine
        .get_fact(ordered_id)
        .map_err(|error| error.to_string())?
        .cloned()
        .ok_or_else(|| "ordered fact missing".to_string())?;
    engine
        .retract(ordered_id)
        .map_err(|error| error.to_string())?;

    let name = engine
        .create_string("Ada")
        .map_err(|error| error.to_string())?;
    let template_id = engine
        .assert_template("person", &["name"], vec![Value::String(name)])
        .map_err(|error| error.to_string())?;
    let template_snapshot = engine
        .get_fact(template_id)
        .map_err(|error| error.to_string())?
        .cloned()
        .ok_or_else(|| "template fact missing".to_string())?;
    engine
        .retract(template_id)
        .map_err(|error| error.to_string())?;

    let count = engine.facts().map_err(|error| error.to_string())?.count();
    Ok(json!({
        "count_after_retract": count,
        "ordered_snapshot_retained": matches!(ordered_snapshot, Fact::Ordered(_)),
        "template_snapshot_retained": matches!(template_snapshot, Fact::Template(_))
    }))
}

fn run_once(name: &str, limit: RunLimit) -> Result<JsonValue, String> {
    let mut engine = new_with_fixture(name)?;
    let result = engine.run(limit).map_err(|error| error.to_string())?;
    Ok(json!({
        "fired": result.rules_fired,
        "reason": halt_reason(result.halt_reason)
    }))
}

fn execution_run_limits() -> Result<JsonValue, String> {
    Ok(json!({
        "zero": run_once("run-limits.clp", RunLimit::Count(0))?,
        "one": run_once("run-limits.clp", RunLimit::Count(1))?,
        "unlimited": run_once("run-limits.clp", RunLimit::Unlimited)?
    }))
}

fn execution_step() -> Result<JsonValue, String> {
    let mut engine = new_with_fixture("one-rule.clp")?;
    let first = engine
        .step()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "first step did not fire".to_string())?;
    let first_rule = engine.rule_name(first.rule_id).map(str::to_owned);
    let empty = engine.step().map_err(|error| error.to_string())?.is_none();
    Ok(json!({"first_rule": first_rule, "empty": empty}))
}

fn execution_fixture(name: &str) -> Result<(Engine, JsonValue), String> {
    let mut engine = new_with_fixture(name)?;
    let result = engine
        .run(RunLimit::Unlimited)
        .map_err(|error| error.to_string())?;
    let normalized = json!({
        "fired": result.rules_fired,
        "reason": halt_reason(result.halt_reason)
    });
    Ok((engine, normalized))
}

fn execution_diagnostic() -> Result<JsonValue, String> {
    let (engine, mut result) = execution_fixture("diagnostic.clp")?;
    result["diagnostic_count"] = json!(engine.action_diagnostics().len());
    Ok(result)
}

/// An error in a condition ends the reset, but is reported by the next run.
fn execution_condition_diagnostic() -> Result<JsonValue, String> {
    let mut engine = new_with_fixture("condition-diagnostic.clp")?;
    let worse = engine
        .symbol_value("worse")
        .map_err(|error| error.to_string())?;
    engine
        .assert_ordered("reading", worse)
        .map_err(|error| error.to_string())?;
    let facts = engine.facts().map_err(|error| error.to_string())?.count();
    let mut run = || {
        let result = engine
            .run(RunLimit::Unlimited)
            .map_err(|error| error.to_string())?;
        Ok::<_, String>((result, engine.action_diagnostics().len()))
    };
    let (result, diagnostic_count) = run()?;
    let (_, next_diagnostic_count) = run()?;
    Ok(json!({
        "diagnostic_count": diagnostic_count,
        "facts": facts,
        "next_diagnostic_count": next_diagnostic_count,
        "run": {
            "fired": result.rules_fired,
            "reason": halt_reason(result.halt_reason)
        }
    }))
}

fn execution_idle_host_halt() -> Result<JsonValue, String> {
    let mut engine = new_with_fixture("run-limits.clp")?;
    engine.halt();
    let halted = engine.is_halted();
    let next_run = engine
        .run(RunLimit::Unlimited)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "halted": halted,
        "next_run": {
            "fired": next_run.rules_fired,
            "reason": halt_reason(next_run.halt_reason)
        }
    }))
}

fn snapshot_roundtrip() -> Result<JsonValue, String> {
    let mut engine = new_with_fixture("snapshot.clp")?;
    engine
        .assert_ordered("seed", Vec::<Value>::new())
        .map_err(|error| error.to_string())?;
    let bytes = engine
        .serialize(SerializationFormat::Json)
        .map_err(|error| error.to_string())?;
    let mut restored = Engine::deserialize(&bytes, SerializationFormat::Json)
        .map_err(|error| error.to_string())?;
    let fact_count = restored.facts().map_err(|error| error.to_string())?.count();
    let run = restored
        .run(RunLimit::Unlimited)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "fact_count": fact_count,
        "format": "json",
        "rules_fired": run.rules_fired
    }))
}

fn embedded_nul() -> Result<JsonValue, String> {
    let mut engine = Engine::new(EngineConfig::default());
    let string = engine
        .create_string("a\0b")
        .map_err(|error| error.to_string())?;
    asserted_field(&mut engine, Value::String(string))
}

fn high_fact_id() -> Result<JsonValue, String> {
    let mut engine = Engine::new(EngineConfig::default());
    for _ in 0..HIGH_ID_ITERATIONS {
        let id = engine
            .assert_ordered("generation", Vec::<Value>::new())
            .map_err(|error| error.to_string())?;
        engine.retract(id).map_err(|error| error.to_string())?;
    }
    let id = engine
        .assert_ordered("generation", Vec::<Value>::new())
        .map_err(|error| error.to_string())?;
    let above_safe_integer = id.as_raw() > 9_007_199_254_740_991;
    let roundtrip = above_safe_integer
        && engine
            .get_fact(id)
            .map_err(|error| error.to_string())?
            .is_some();
    Ok(json!({"roundtrip": roundtrip}))
}

/// Assert and look up relations by name in a program with several modules.
fn fact_relation_modules() -> Result<JsonValue, String> {
    let mut engine = new_with_fixture("relation-modules.clp")?;
    let mut asserted = serde_json::Map::new();
    let mut item = None;
    for name in [
        "item",
        "A::item",
        "fresh",
        "B::fresh",
        "A::shared",
        "MAIN::shared",
        "MAIN::record",
        "NONE::item",
    ] {
        let result = engine.assert_ordered(name, vec![Value::Integer(7)]);
        let outcome = match &result {
            Ok(_) => "accepted",
            Err(EngineError::InvalidHostValue(_)) => "invalid",
            Err(EngineError::ModuleNotFound(_)) => "not_found",
            Err(_) => "other_error",
        };
        asserted.insert(name.to_owned(), json!(outcome));
        if name == "A::item" {
            item = result.ok();
        }
    }
    let mut found = serde_json::Map::new();
    for name in [
        "item",
        "A::item",
        "B::item",
        "MAIN::item",
        "A::shared",
        "fresh",
        "MAIN::fresh",
        "NONE::item",
    ] {
        let facts = engine.find_facts(name).map_err(|error| error.to_string())?;
        found.insert(name.to_owned(), json!(facts.len()));
    }
    let item = item.ok_or_else(|| "`A::item` was not asserted".to_string())?;
    let relation = match engine.get_fact(item).map_err(|error| error.to_string())? {
        Some(Fact::Ordered(fact)) => engine
            .resolve_core_symbol(fact.relation.name)
            .map(str::to_owned),
        _ => None,
    };
    engine
        .run(RunLimit::Unlimited)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "asserted": asserted,
        "found": found,
        "output": engine.get_output("t"),
        "relation": relation
    }))
}

fn run_case(case_id: &str) -> Result<JsonValue, String> {
    if case_id.starts_with("value.") {
        return value_case(case_id);
    }
    if case_id.starts_with("error.") {
        return error_case(case_id);
    }
    match case_id {
        "configuration.default" => Ok(configuration_default()),
        "configuration.custom" => configuration_custom(),
        "configuration.isolation" => configuration_isolation(),
        "configuration.partial-match-limit" => configuration_partial_match_limit(),
        "configuration.split-attempt-limit" => configuration_split_attempt_limit(),
        "fact.template-names" => fact_template_names(),
        "fact.lifecycle" => fact_lifecycle(),
        "fact.relation-modules" => fact_relation_modules(),
        "execution.run-limits" => execution_run_limits(),
        "execution.step" => execution_step(),
        "execution.halt" => execution_fixture("halt.clp").map(|(_, result)| result),
        "execution.halt-at-limit" => run_once("halt.clp", RunLimit::Count(1)),
        "execution.diagnostic" => execution_diagnostic(),
        "execution.diagnostic.condition" => execution_condition_diagnostic(),
        "execution.batch-boundary-halt" => {
            execution_fixture("batch-boundary-halt.clp").map(|(_, result)| result)
        }
        "execution.host-halt.idle" => execution_idle_host_halt(),
        // A run borrows the engine mutably and takes no cancellation token, so
        // nothing outside can reach it: a host bounds each run instead.
        "execution.host-halt.active"
        | "execution.host-cancel.before-run"
        | "execution.host-cancel.zero-limit" => Ok(json!({"outcome": "unsupported"})),
        "snapshot.json-roundtrip" => snapshot_roundtrip(),
        "lifecycle.close" => Ok(json!({
            "explicit": false,
            "idempotent": false,
            "post_close": "not_applicable"
        })),
        "robustness.embedded-nul" => embedded_nul(),
        "identifier.high-fact-id" => high_fact_id(),
        "count.run-result-width" => Ok(json!({
            "run_count_bits": usize::BITS,
            "run_limit_bits": usize::BITS
        })),
        _ => Err(format!("unknown case {case_id}")),
    }
}

fn main() {
    let result = (|| -> Result<(), String> {
        let case_path = env::args_os()
            .nth(1)
            .map(PathBuf::from)
            .ok_or_else(|| "usage: rust-adapter CASE_IDS_PATH".to_string())?;
        let cases = fs::read_to_string(&case_path)
            .map_err(|error| format!("cannot read {}: {error}", case_path.display()))?;
        for case_id in cases.lines().filter(|line| !line.is_empty()) {
            let result = run_case(case_id)?;
            println!(
                "{}",
                serde_json::to_string(&json!({"case": case_id, "result": result}))
                    .map_err(|error| error.to_string())?
            );
        }
        Ok(())
    })();
    if let Err(error) = result {
        eprintln!("rust conformance adapter: {error}");
        std::process::exit(1);
    }
}
