use std::cell::Cell;
use std::fmt::Write;

use ferric_rules_core::{FactAddress, Value};

use super::super::query_comparison_tests::prepare;
use super::State;
use crate::{Engine, EvalStrError};

thread_local! {
    pub(super) static FORCE_SCAN: Cell<bool> = const { Cell::new(false) };
    pub(super) static LOOKUPS: Cell<usize> = const { Cell::new(0) };
}

const DEFS: &str = "(deftemplate p (slot id) (slot v)) (deftemplate q (slot v))";
const QUERY: &str = "(find-all-facts ((?x p)) (= ?x:v 7))";

fn rows(count: usize, mut key: impl FnMut(usize) -> String) -> String {
    let mut source = format!("{DEFS} (deffacts seed");
    for id in 0..count {
        write!(source, " (p (id {id}) (v {}))", key(id)).unwrap();
    }
    source.push(')');
    source
}

fn grouped() -> String {
    rows(256, |i| (i % 32).to_string())
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Addresses(Vec<(FactAddress, u64)>),
    Count(i64),
    Error(String),
}

fn run(engine: &mut Engine, expr: &str, force: bool) -> (Outcome, usize, usize) {
    FORCE_SCAN.set(force);
    LOOKUPS.set(0);
    let result = engine.eval_str(expr);
    FORCE_SCAN.set(false);
    let outcome = match result {
        Ok(Value::Multifield(values)) => Outcome::Addresses(
            values
                .iter()
                .map(|v| {
                    let Value::FactAddress(a) = v else { panic!() };
                    (a.clone(), a.public_index().unwrap())
                })
                .collect(),
        ),
        Ok(Value::Integer(n)) => Outcome::Count(n),
        Err(EvalStrError::Evaluation(error)) => Outcome::Error(format!("{error:?}")),
        other => panic!("unexpected {expr} result {other:?}"),
    };
    assert!(engine.active_query_targets.is_empty());
    assert!(engine.action_diagnostics().is_empty());
    (
        outcome,
        engine.config.remaining_action_loop_iterations(),
        LOOKUPS.get(),
    )
}

// The same pure expression can be run twice on the very same live identities.
fn check(engine: &mut Engine, expr: &str, lookups: usize) -> Outcome {
    let (answer, left, actual) = run(engine, expr, false);
    assert_eq!(
        actual,
        if cfg!(feature = "tracing") {
            0
        } else {
            lookups
        },
        "{expr}"
    );
    let (scan, remaining, probes) = run(engine, expr, true);
    assert_eq!(probes, 0);
    assert_eq!(answer, scan, "{expr}");
    assert_eq!(left, remaining);
    answer
}

fn both(engine: &mut Engine, query: &str, first: bool) -> Vec<u64> {
    let Outcome::Addresses(rows) = check(engine, query, usize::from(!first)) else {
        panic!()
    };
    assert_eq!(
        check(engine, &format!("(length$ {query})"), 1),
        Outcome::Count(i64::try_from(rows.len()).unwrap())
    );
    rows.into_iter().map(|(_, index)| index).collect()
}

#[test]
fn first_use_scans_then_collisions_and_duplicates_keep_assertion_order() {
    let source = rows(256, |i| match i {
        0 | 3 | 255 => "7".into(),
        1 => "263".into(),
        2 => "-249".into(),
        5 => "9007199254740993".into(),
        6 => "9007199254740992".into(),
        _ => (10 + i % 64).to_string(),
    });
    let mut engine = prepare(&source, 600);
    assert!(engine.query_index.is_none());
    check(&mut engine, QUERY, 0);
    if !cfg!(feature = "tracing") {
        assert!(matches!(
            engine.query_index.as_deref().unwrap().state,
            State::Pending
        ));
    }
    assert_eq!(both(&mut engine, QUERY, false), [1, 4, 256]);
    for (key, expected) in [
        ("263", 2),
        ("-249", 3),
        ("9007199254740992", 7),
        ("9007199254740993", 6),
    ] {
        assert_eq!(
            both(
                &mut engine,
                &QUERY.replace("?x:v 7", &format!("{key} ?x:v")),
                false
            ),
            [expected]
        );
    }
    assert!(both(&mut engine, &QUERY.replace('7', "99"), false).is_empty());
    assert!(both(&mut engine, &QUERY.replace('7', "519"), false).is_empty());
    check(&mut engine, &QUERY.replace('7', "9007199254740992.0"), 0);
    engine.set_fact_duplication(true);
    engine.eval_str("(assert (p (id 0) (v 7)))").unwrap();
    assert_eq!(both(&mut engine, QUERY, true), [1, 4, 256, 257]);
}

#[test]
fn mutation_checks_the_tail_and_size_even_with_slot_reuse() {
    let mut engine = prepare(&grouped(), 600);
    let mut expected = (8..=256).step_by(32).collect::<Vec<_>>();
    assert_eq!(both(&mut engine, QUERY, true), expected);
    engine.eval_str("(assert (q (v 7)))").unwrap();
    assert_eq!(both(&mut engine, QUERY, false), expected);
    engine.eval_str("(retract 8)").unwrap();
    expected.remove(0);
    assert_eq!(both(&mut engine, QUERY, true), expected);
    engine.eval_str("(retract 40)").unwrap();
    engine.eval_str("(assert (p (id 999) (v 7)))").unwrap();
    expected.remove(0);
    expected.push(258);
    assert_eq!(both(&mut engine, QUERY, true), expected);
    engine.eval_str("(modify 258 (v 1))").unwrap();
    expected.pop();
    assert_eq!(both(&mut engine, QUERY, true), expected);
    engine.reset().unwrap();
    assert!(engine.query_index.is_none());
    assert_eq!(
        both(&mut engine, QUERY, true),
        (8..=256).step_by(32).collect::<Vec<_>>()
    );
    engine.clear();
    assert!(engine.query_index.is_none());
}

#[test]
fn only_complete_selective_integer_domains_qualify() {
    for source in [
        rows(super::MIN_ROWS - 1, |i| i.to_string()),
        rows(256, |_| "7".into()),
    ] {
        let mut engine = prepare(&source, 512);
        for _ in 0..3 {
            check(&mut engine, QUERY, 0);
        }
        assert!(engine.query_index.is_none());
    }
    let mixed = rows(256, |i| {
        if i == 200 {
            "9007199254740992.0".into()
        } else {
            i.to_string()
        }
    });
    let mut engine = prepare(&mixed, 512);
    for _ in 0..3 {
        assert_eq!(
            check(
                &mut engine,
                "(length$ (find-all-facts ((?x p)) (= ?x:v 9007199254740993)))",
                0
            ),
            Outcome::Count(1)
        );
    }
    let mut engine = prepare(&grouped(), 512);
    both(&mut engine, QUERY, true);
    for targets in ["p p", "p q"] {
        check(
            &mut engine,
            &QUERY.replace("?x p", &format!("?x {targets}")),
            0,
        );
    }
    assert!(matches!(
        check(&mut engine, &QUERY.replace(":v", ":missing"), 0),
        Outcome::Error(_)
    ));
    // A dense bucket still scans even after a rare key built the index.
    let mut dense = prepare(
        &rows(256, |i| if i == 0 { "7".into() } else { "8".into() }),
        256,
    );
    both(&mut dense, QUERY, true);
    check(&mut dense, &QUERY.replace('7', "8"), 0);
    check(&mut dense, &QUERY.replace('7', "264"), 0);
}

#[test]
fn gaps_candidates_and_the_tail_charge_the_shared_iteration_limit() {
    let mut engine = prepare(&grouped(), 256);
    check(&mut engine, QUERY, 0);
    engine.config.max_action_loop_iterations = 255;
    check(&mut engine, QUERY, 0);
    engine.config.max_action_loop_iterations = 256;
    both(&mut engine, QUERY, false);
    for budget in [0, 1, 6, 7, 8, 9, 39, 40, 231, 232, 255, 256, 257] {
        engine.config.max_action_loop_iterations = budget;
        for query in [QUERY.to_owned(), QUERY.replace('7', "99")] {
            let actual = check(&mut engine, &query, usize::from(budget > 0));
            assert_eq!(matches!(actual, Outcome::Error(_)), budget < 256);
            assert_eq!(
                engine.config.remaining_action_loop_iterations(),
                budget.saturating_sub(256)
            );
        }
    }
    engine.eval_str("(assert (p (id 300) (v bad)))").unwrap();
    for budget in [256, 257] {
        engine.config.max_action_loop_iterations = budget;
        let Outcome::Error(error) = check(&mut engine, QUERY, 0) else {
            panic!()
        };
        assert!(error.contains(if budget == 256 {
            "ActionIterationLimit"
        } else {
            "TypeError"
        }));
    }
}

#[test]
fn replacement_and_module_switches_never_reuse_another_column() {
    let mut engine = prepare(DEFS, 512);
    let fill = |e: &mut Engine, value: i64| {
        let name = format!("{}::p", e.current_module());
        (0_i64..128)
            .map(|i| {
                e.assert_template_slots(&name, [("v", i % 16 + value), ("id", i)])
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let handles = fill(&mut engine, 0);
    assert!(engine.query_index.is_none());
    assert_eq!(
        both(&mut engine, QUERY, true),
        (8..=128).step_by(16).collect::<Vec<_>>()
    );
    let by_id = QUERY.replace(":v", ":id");
    assert_eq!(both(&mut engine, &by_id, true), [8]);
    for handle in handles {
        engine.retract(handle).unwrap();
    }
    engine
        .load_str("(deftemplate p (slot v) (slot id))")
        .unwrap();
    fill(&mut engine, 2);
    assert_eq!(
        both(&mut engine, QUERY, true),
        (134..=256).step_by(16).collect::<Vec<_>>()
    );
    engine
        .load_str("(defmodule OTHER) (deftemplate OTHER::p (slot id) (slot v))")
        .unwrap();
    engine.eval_str("(set-current-module OTHER)").unwrap();
    fill(&mut engine, 4);
    assert_eq!(
        both(&mut engine, QUERY, true),
        (260..=384).step_by(16).collect::<Vec<_>>()
    );
    engine.eval_str("(set-current-module MAIN)").unwrap();
    assert_eq!(
        both(&mut engine, QUERY, true),
        (134..=256).step_by(16).collect::<Vec<_>>()
    );
}

#[test]
fn a_warm_index_does_not_skip_effects_or_caller_iterations() {
    let mut engine = prepare(
        &format!(
            "{}
        (deffunction seen (?v) (printout t \".\") ?v)
        (deffunction twice () (loop-for-count (?i 1 2) (length$ {QUERY})) 1)",
            grouped()
        ),
        514,
    );
    both(&mut engine, QUERY, true);
    let effect = QUERY.replace("?x:v", "(seen ?x:v)");
    let (_, left, lookups) = run(&mut engine, &effect, false);
    assert_eq!((left, lookups), (258, 0));
    assert_eq!(engine.get_output("t"), Some(".".repeat(256).as_str()));
    engine.clear_output_channel("t");
    assert_eq!(check(&mut engine, "(twice)", 2), Outcome::Count(1));
    assert_eq!(engine.config.remaining_action_loop_iterations(), 0);
    engine.config.max_action_loop_iterations = 513;
    assert!(matches!(
        check(&mut engine, "(twice)", 2),
        Outcome::Error(_)
    ));
}

#[cfg(feature = "serde")]
#[test]
fn restore_starts_cold_and_preserves_the_complete_order() {
    use crate::serialization::SerializationFormat;
    let mut engine = prepare(&grouped(), 256);
    let expected = both(&mut engine, QUERY, true);
    for &format in SerializationFormat::ALL {
        let bytes = engine.serialize(format).unwrap();
        let mut copy = Engine::deserialize(&bytes, format).unwrap();
        assert!(copy.query_index.is_none());
        assert_eq!(both(&mut copy, QUERY, true), expected);
        assert_eq!(both(&mut copy, QUERY, false), expected);
    }
}
