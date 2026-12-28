//! Untimed allocation and agenda diagnostics. Run as an isolated executable
//! with `cargo run --release -p ferric-rules --example allocation_probe`.

mod counter;
mod siblings;
#[path = "../../benches/support/mod.rs"]
mod support;

use counter::{measure, Counts};
use ferric_rules::runtime::{Engine, EngineConfig, HaltReason, RunLimit, RunResult};
use support::{callables, churn, manners, phases, queries};

fn report(name: &str, phase: &str, counts: Counts) {
    let Counts {
        alloc,
        zeroed,
        realloc,
        bytes,
    } = counts;
    let total = alloc + zeroed + realloc;
    println!("{name}\t{phase}\t{alloc}\t{zeroed}\t{realloc}\t{total}\t{bytes}");
}

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    facts: Vec<(u64, String)>,
    output: Option<String>,
}

fn outcome(engine: &Engine) -> Outcome {
    assert_eq!(engine.agenda_len(), 0);
    state(engine)
}

fn state(engine: &Engine) -> Outcome {
    assert!(engine.action_diagnostics().is_empty());
    Outcome {
        facts: engine
            .fact_listing()
            .into_iter()
            .map(|(index, fact)| (index, engine.format_fact(fact).unwrap()))
            .collect(),
        output: engine.get_output("t").map(str::to_owned),
    }
}

fn check_run(engine: &Engine, run: RunResult, expected: usize) {
    assert_eq!(run.halt_reason, HaltReason::AgendaEmpty);
    assert_eq!(run.rules_fired, expected);
    assert!(engine.action_diagnostics().is_empty());
}

fn stepped(source: &str, expected: usize) -> (Outcome, Vec<usize>) {
    let mut engine = phases::prepare(source);
    let mut lengths = Vec::with_capacity(expected);
    for _ in 0..expected {
        lengths.push(engine.agenda_len());
        let result = engine.run(RunLimit::Count(1)).unwrap();
        assert_eq!(result.halt_reason, HaltReason::LimitReached);
        assert_eq!(result.rules_fired, 1);
        assert!(engine.action_diagnostics().is_empty());
    }
    let exhausted = engine.run(RunLimit::Count(1)).unwrap();
    check_run(&engine, exhausted, 0);
    (outcome(&engine), lengths)
}

#[test]
fn agenda_sizes_precede_each_firing() {
    let source = phases::consume_source(4);
    let (actual, lengths) = stepped(&source, 4);
    assert_eq!(lengths, [4, 3, 2, 1]);
    assert_eq!(actual, outcome(&phases::completed(&source)));
}

fn probe(name: &str, source: &str, expected: usize, check: impl Fn(&Engine)) {
    let mut engine = Engine::new(EngineConfig::utf8());
    let (loaded, load) = measure(|| engine.load_str(source).unwrap());
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    drop(loaded);

    engine.reset().unwrap();
    let (first, run) = measure(|| engine.run(RunLimit::Unlimited).unwrap());
    check_run(&engine, first, expected);
    // The public listing does not export fact handles. Leave the host handle
    // tables untouched until after sampling the reset of this completed run.
    let reference = outcome(&engine);
    let ((), reset) = measure(|| engine.reset().unwrap());
    let (second, warm) = measure(|| engine.run(RunLimit::Unlimited).unwrap());
    check_run(&engine, second, expected);
    assert_eq!(outcome(&engine), reference);
    check(&engine);
    let again = engine.run(RunLimit::Unlimited).unwrap();
    check_run(&engine, again, 0);

    // Churn and Manners time the entire lifecycle, including the first reset.
    let ((fresh, result), full) = measure(|| {
        let mut fresh = phases::prepare(source);
        let result = fresh.run(RunLimit::Unlimited).unwrap();
        (fresh, result)
    });
    check_run(&fresh, result, expected);
    assert_eq!(outcome(&fresh), reference);

    // Stepping changes how often the engine enters and leaves the run loop.
    // Never charge those operations to the uninterrupted execution sample.
    let (actual, lengths) = stepped(source, expected);
    assert_eq!(actual, reference);
    report(name, "load", load);
    report(name, "run", run);
    report(name, "reset", reset);
    report(name, "run_after_reset", warm);
    report(name, "load_reset_run", full);
    eprintln!(
        "{name}\tfirings={}\tagenda_sum={}\tagenda_max={}",
        lengths.len(),
        lengths.iter().sum::<usize>(),
        lengths.iter().max().unwrap_or(&0),
    );
    if std::env::args().any(|arg| arg == "--steps") {
        eprintln!("{name}\tagenda_before_each_firing={lengths:?}");
    }
}

fn probe_query_storage() {
    for (n, groups) in queries::GROUPS
        .into_iter()
        .map(|g| (10_000, g))
        .chain([(32_768, 256), (32_769, 256)])
    {
        let mut engine = phases::prepare(&queries::selective_rows(n, groups));
        for phase in ["first", "second", "repeat"] {
            let (count, stats) = measure(|| phases::traverse(&mut engine, queries::COUNT_GROUP));
            assert_eq!(
                usize::try_from(count).unwrap(),
                (1..n).step_by(groups).count()
            );
            assert!(engine.action_diagnostics().is_empty());
            report(&format!("indexed_{n}_{groups}"), phase, stats);
        }
    }
    for (name, n, hit) in
        queries::equality_cases().chain([("second_outer_4097".into(), 4097, Some((1, 0)))])
    {
        let mut engine = phases::prepare(&queries::equality_product(n, hit));
        for phase in ["first", "repeat"] {
            let (count, stats) = measure(|| phases::traverse(&mut engine, phases::GROUP_QUERY));
            assert_eq!(count, i64::from(hit.is_some()));
            assert!(engine.action_diagnostics().is_empty());
            report(&format!("equality_{name}"), phase, stats);
        }
    }
    let source = queries::counted_rows();
    for n in [0, 100, 5_000, 10_000] {
        for function in ["count-rows", "select-rows"] {
            let mut engine = phases::prepare(&source);
            let call = format!("({function} {n:5})");
            for phase in ["first", "repeat"] {
                let (value, counts) = measure(|| engine.eval_str(&call).unwrap());
                if function == "count-rows" {
                    assert_eq!(support::integer(&value), n);
                } else {
                    queries::check_rows(&value, u64::try_from(n).unwrap());
                }
                assert!(engine.action_diagnostics().is_empty());
                report(&format!("{function}_{n}"), phase, counts);
            }
        }
    }
}

fn main() {
    counter::check();
    if std::env::args().any(|arg| arg == "--siblings") {
        siblings::run();
        return;
    }
    println!("workload\tphase\talloc\talloc_zeroed\trealloc\trequests\trequested_bytes");
    for n in [100, 1_000] {
        probe(
            &format!("lifecycle_{n}"),
            &phases::consume_source(n),
            n,
            |engine| phases::check_consumed(engine, n),
        );
    }
    let items = phases::grouped_items(10_000);
    let wide = queries::wide_rows();
    probe_query_storage();
    for (name, source, expected) in [
        ("traverse_10k", &items, 100),
        ("traverse_wide_1k", &wide, 7),
    ] {
        let mut engine = phases::prepare(source);
        for phase in ["first", "repeat"] {
            let (count, stats) = measure(|| phases::traverse(&mut engine, phases::GROUP_QUERY));
            assert_eq!(count, expected);
            assert!(engine.action_diagnostics().is_empty());
            report(name, phase, stats);
        }
    }
    for (name, source, answer) in queries::expressions(items, wide) {
        probe(&format!("expression_query_{name}"), &source, 1, |engine| {
            assert_eq!(support::ordered_integers(engine, "answer"), [answer]);
        });
    }
    probe(
        "rhs_query_product_100x100",
        &queries::product(100),
        1,
        |engine| {
            assert_eq!(engine.fact_count(), 200);
            assert_eq!(engine.get_output("t"), None);
        },
    );
    for case in callables::callable_cases() {
        probe(case.name, &case.source(callables::CALLS), 1, |engine| {
            case.check(engine, callables::CALLS);
        });
    }
    let counted = (
        "counted_100000",
        support::loops::counted(100_000),
        5_000_050_000,
    );
    for (name, source, answer) in std::iter::once(counted).chain(support::loops::controls()) {
        probe(name, &source, 1, |engine| {
            let ids = support::template_ids(engine, "result");
            assert_eq!(ids.len(), 1);
            assert_eq!(
                support::integer(engine.get_fact_slot_by_name(ids[0], "val").unwrap()),
                answer
            );
        });
    }
    for n in [1_000, 2_000] {
        probe(
            &format!("churn_{n}"),
            &churn::generate_churn_source(n),
            2 * n + 1,
            churn::check,
        );
    }
    for n in [32, 64, 128] {
        probe(
            &format!("manners_{n}"),
            &manners::generate_manners_source(n),
            n,
            |engine| {
                manners::check(engine, n);
            },
        );
    }
}
