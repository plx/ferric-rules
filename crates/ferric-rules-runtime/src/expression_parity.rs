//! Differential tests at host operation boundaries. Each execution owns its
//! engine, including the symbol table, callable caches and random stream.
//! An executor reports entries into the implementation under test, separately
//! from observable results. Selecting a path does not count as entering it.

use std::collections::BTreeMap;

use ferric_rules_core::{Fact, Timestamp};

use crate::{AgendaEntry, Engine, EngineConfig, ExternalAddress, HaltReason, RunLimit, Value};

#[cfg(all(not(feature = "tracing"), not(kani)))]
mod branches;
mod cases;
#[cfg(all(not(feature = "tracing"), not(kani)))]
mod counted;
#[cfg(all(not(feature = "tracing"), not(kani)))]
mod numeric;

#[cfg(all(not(feature = "tracing"), not(kani)))]
fn candidate(engine: &mut Engine, step: Step<'_>) -> (Outcome, usize) {
    crate::evaluator::instructions::measure_entries(|| apply(engine, step))
}

#[derive(Clone, Copy, Debug)]
enum Step<'a> {
    Load(&'a str),
    Reset,
    Clear,
    Eval(&'a str),
    Run(RunLimit),
    Continue(RunLimit),
    #[cfg(feature = "serde")]
    Restore(crate::SerializationFormat),
}

/// Compare interned spellings across engines and floats by bits, including
/// signed zero. Printing values would lose both type and precision.
#[derive(Debug, PartialEq, Eq)]
enum Datum {
    Integer(i64),
    Float(u64),
    String(String),
    Symbol(String),
    Instance(String),
    Fields(Vec<Self>),
    Address {
        epoch: Option<u64>,
        timestamp: Option<u64>,
        index: Option<u64>,
    },
    External(ExternalAddress),
    Void,
}

fn datum(engine: &Engine, value: &Value) -> Datum {
    let spelling = |s| engine.resolve_core_symbol(s).unwrap().to_owned();
    match value {
        Value::Integer(n) => Datum::Integer(*n),
        Value::Float(f) => Datum::Float(f.to_bits()),
        Value::String(s) => Datum::String(s.as_str().to_owned()),
        Value::Symbol(s) => Datum::Symbol(spelling(*s)),
        Value::InstanceName(n) => Datum::Instance(spelling(n.as_symbol())),
        Value::Multifield(xs) => Datum::Fields(xs.iter().map(|x| datum(engine, x)).collect()),
        Value::FactAddress(a) => Datum::Address {
            epoch: a.epoch(),
            timestamp: a.timestamp().map(Timestamp::get),
            index: a.public_index(),
        },
        Value::ExternalAddress(a) => Datum::External(*a),
        Value::Void => Datum::Void,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Loaded(Vec<String>),
    Ready,
    Returned(Datum),
    Failed(String),
    Ran(usize, HaltReason),
}

#[derive(Debug, PartialEq, Eq)]
struct Observation {
    outcome: Outcome,
    facts: Vec<(u64, String, String, Vec<Datum>)>,
    globals: BTreeMap<(String, String), Datum>,
    agenda: Vec<AgendaEntry>,
    module: String,
    focus: Vec<String>,
    halted: bool,
    next_draw: i64,
    // Both per-channel buffers and ordered events, including wtrace firings.
    // Draining the live queue here would clear the engine's output buffers.
    output: crate::router::OutputRouter,
    // Debug retains the error variant, nested causes, and complete SourceSpan
    // even when two errors have the same Display message.
    diagnostics: Vec<String>,
}

fn observe(engine: &Engine, outcome: Outcome) -> Observation {
    let mut globals = BTreeMap::new();
    for (&module, bindings) in &engine.globals.values {
        let module = engine.module_registry.module_name(module).unwrap();
        for (name, value) in bindings {
            globals.insert((module.to_owned(), name.to_string()), datum(engine, value));
        }
    }
    let facts = engine
        .fact_listing()
        .into_iter()
        .map(|(index, fact)| {
            let (module, values): (_, &[Value]) = match fact {
                Fact::Ordered(f) => (engine.relation_module_name(f.relation), &f.fields),
                Fact::Template(f) => (engine.template_module_name_by_id(f.template_id), &f.slots),
            };
            (
                index,
                module.unwrap().to_owned(),
                engine.format_fact(fact).unwrap(),
                values.iter().map(|v| datum(engine, v)).collect(),
            )
        })
        .collect();
    Observation {
        outcome,
        globals,
        facts,
        agenda: engine.agenda_entries_in_module("*").unwrap(),
        module: engine.current_module().to_owned(),
        focus: engine
            .get_focus_stack()
            .into_iter()
            .map(str::to_owned)
            .collect(),
        halted: engine.is_halted(),
        next_draw: engine.globals.random.clone().next(),
        output: engine.router.clone(),
        diagnostics: engine
            .action_diagnostics()
            .iter()
            .map(|d| format!("{d:?}"))
            .collect(),
    }
}

fn apply(engine: &mut Engine, step: Step<'_>) -> Outcome {
    match step {
        Step::Load(source) => match engine.load_str(source) {
            Ok(report) => {
                Outcome::Loaded(report.warnings.iter().map(|w| format!("{w:?}")).collect())
            }
            Err(errors) => Outcome::Failed(format!("{errors:?}")),
        },
        Step::Reset => {
            engine.reset().unwrap();
            Outcome::Ready
        }
        Step::Clear => {
            engine.clear();
            engine.set_watch_rules(true);
            engine.enable_output_events();
            Outcome::Ready
        }
        Step::Eval(expr) => match engine.eval_str(expr) {
            Ok(value) => Outcome::Returned(datum(engine, &value)),
            Err(error) => Outcome::Failed(format!("{error:?}")),
        },
        Step::Run(limit) | Step::Continue(limit) => {
            let result = if matches!(step, Step::Run(_)) {
                engine.run(limit)
            } else {
                engine.continue_run(limit)
            }
            .unwrap();
            Outcome::Ran(result.rules_fired, result.halt_reason)
        }
        #[cfg(feature = "serde")]
        Step::Restore(format) => {
            let bytes = engine.serialize(format).unwrap();
            *engine = Engine::deserialize(&bytes, format).unwrap();
            engine.enable_output_events();
            Outcome::Ready
        }
    }
}

type Executor = fn(&mut Engine, Step<'_>) -> (Outcome, usize);

fn tree(engine: &mut Engine, step: Step<'_>) -> (Outcome, usize) {
    (apply(engine, step), 0)
}

fn drive(
    config: EngineConfig,
    steps: &[Step<'_>],
    execute: Executor,
) -> (Vec<Observation>, Vec<usize>) {
    let mut engine = Engine::new(config);
    engine.set_watch_rules(true);
    engine.enable_output_events();
    steps
        .iter()
        .map(|&step| {
            let (outcome, hits) = execute(&mut engine, step);
            (observe(&engine, outcome), hits)
        })
        .unzip()
}

/// Check entry counts per operation. An earlier hit must not hide a later
/// fallback, for instance after reset or snapshot restore.
#[track_caller]
fn compare(
    config: EngineConfig,
    steps: &[Step<'_>],
    reference: Executor,
    candidate: Executor,
    expected_entries: &[usize],
) -> Vec<Observation> {
    let (expected, _) = drive(config.clone(), steps, reference);
    let (observed, entries) = drive(config, steps, candidate);
    assert_eq!(
        entries, expected_entries,
        "unexpected candidate execution count"
    );
    for (i, step) in steps.iter().enumerate() {
        assert_eq!(
            observed[i], expected[i],
            "different observations at step {i} {step:?}"
        );
    }
    observed
}
