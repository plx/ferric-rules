//! Count actual predicate evaluations independently of cursor charges.
//! Each test owns its thread. No instrumentation in the benchmark builds.
use std::cell::Cell;
use std::fmt::Write;

use ferric_rules_core::Value;

use super::EvalError;
use crate::{Engine, EngineConfig, EvalStrError};

thread_local! {
    static ORDINARY: Cell<usize> = const { Cell::new(0) };
    static COMPARISONS: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn record_evaluation() {
    ORDINARY.set(ORDINARY.get() + 1);
}

pub(super) fn record_comparison() {
    COMPARISONS.set(COMPARISONS.get() + 1);
}

fn counts(ordinary: usize, comparisons: usize, visits: usize) {
    let expected = if cfg!(feature = "tracing") {
        (visits, 0)
    } else {
        (ordinary, comparisons)
    };
    assert_eq!((ORDINARY.replace(0), COMPARISONS.replace(0)), expected);
}

pub(super) fn prepare(source: &str, budget: usize) -> Engine {
    let mut config = EngineConfig::utf8();
    config.max_action_loop_iterations = budget;
    let mut engine = Engine::new(config);
    assert!(engine.load_str(source).unwrap().warnings.is_empty());
    engine.reset().unwrap();
    engine
}

pub(super) fn indices(engine: &mut Engine, query: &str) -> Vec<u64> {
    let Value::Multifield(values) = engine.eval_str(query).unwrap() else {
        panic!("expected a flat query result");
    };
    values
        .iter()
        .map(|value| {
            let Value::FactAddress(address) = value else {
                panic!("expected a fact address")
            };
            address.public_index().unwrap()
        })
        .collect()
}

#[test]
fn one_evaluation_per_outer_fact_preserves_every_tuple_and_charge() {
    let mut source =
        String::from("(deftemplate p (slot v)) (deftemplate q (slot v)) (deffacts rows");
    for i in 0..100 {
        write!(source, " (p (v {i})) (q (v {i}))").unwrap();
    }
    source.push_str(
        ") (deffunction query (?limit) (find-all-facts ((?x p) (?y q)) (< ?x:v ?limit)))",
    );
    let mut engine = prepare(&source, 10_100);
    for limit in [50, 0, 50] {
        let expected = (0..limit).flat_map(|x| (0..100).flat_map(move |y| [2 * x + 1, 2 * y + 2]));
        assert!(indices(&mut engine, &format!("(query {limit})"))
            .into_iter()
            .eq(expected));
        counts(1, 99, 10_000);
    }
    let mut short = prepare(&source, 10_099);
    assert!(matches!(short.eval_str("(query 50)"),
        Err(EvalStrError::Evaluation(EvalError::ActionIterationLimit {function, limit:10_099,..}))
        if function=="find-all-facts"));
    counts(1, 99, 9_999);
}

#[test]
fn empty_inner_skips_bad_value_and_early_exit_never_reaches_it() {
    let mut engine = prepare(
        "(deftemplate p (slot v)) (deftemplate q (slot v))
        (deftemplate empty) (deffacts rows (p (v 1)) (p (v 2.0)) (p (v bad)) (q (v a)) (q (v b)))",
        9,
    );
    assert!(indices(
        &mut engine,
        "(find-all-facts ((?x p) (?y empty)) (= ?x:v 2))"
    )
    .is_empty());
    counts(0, 0, 0);
    assert_eq!(
        indices(&mut engine, "(find-fact ((?x p) (?y q)) (= ?x:v 2))"),
        [2, 4]
    );
    counts(1, 1, 3);
    let found = engine
        .eval_str("(any-factp ((?x p) (?y q)) (= ?x:v 2))")
        .unwrap();
    assert!(super::is_truthy(&found, &engine.symbol_table));
    counts(1, 1, 3);
    assert!(
        matches!(engine.eval_str("(find-all-facts ((?x p) (?y q)) (= ?x:v 2))"),
        Err(EvalStrError::Evaluation(EvalError::TypeError {function, ..})) if function == "=")
    );
    counts(2, 1, 5);
}

#[test]
fn resolved_alternatives_distinguish_repeated_visits_from_incompatible_layouts() {
    let mut engine = prepare(
        r#"
        (deftemplate p (slot v) (slot hi))
        (deftemplate q (slot v))
        (deftemplate other (slot ignored) (slot v))
        (deffacts rows (p (v 1) (hi 1.5)) (q (v 1)) (q (v 2)) (other (ignored 0) (v 3)))
        (deffunction pick () (printout t "pick") (create$ p p))"#,
        100,
    );
    assert_eq!(
        indices(
            &mut engine,
            "(find-all-facts ((?x (pick)) (?y q q)) (< ?x:v ?x:hi))"
        ),
        [1, 2, 1, 3, 1, 2, 1, 3, 1, 2, 1, 3, 1, 2, 1, 3]
    );
    counts(1, 1, 8);
    assert_eq!(engine.get_output("t"), Some("pick"));
    assert_eq!(
        indices(
            &mut engine,
            "(find-all-facts ((?x p other p) (?y q)) (> ?x:v 1))"
        ),
        [4, 2, 4, 3]
    );
    counts(6, 0, 6);
    assert_eq!(
        indices(
            &mut engine,
            "(find-all-facts ((?x p) (?y q)) (= ?x:v ?y:v))"
        ),
        [1, 2]
    );
    counts(1, 1, 2);
    assert_eq!(
        indices(
            &mut engine,
            "(find-all-facts ((?x p) (?y q) (?z q)) (= 1 ?x:v))"
        ),
        [1, 2, 2, 1, 2, 3, 1, 3, 2, 1, 3, 3]
    );
    counts(1, 0, 4);
}

#[test]
fn effects_calls_globals_and_action_queries_keep_their_multiplicity() {
    let mut engine = prepare(
        r#"
        (deftemplate p (slot v)) (deftemplate q (slot v))
        (deffacts rows (p (v 1)) (p (v 2)) (q (v 3)) (q (v 4)))
        (defglobal ?*count* = 0)
        (deffunction tick (?v)
            (bind ?*count* (+ 1 ?*count*))
            (printout t ?v ":" ?*count* "|")
            ?*count*)"#,
        50,
    );
    assert_eq!(
        indices(
            &mut engine,
            "(find-all-facts ((?x p) (?y q)) (> (tick ?x:v) 1))"
        ),
        [1, 4, 2, 3, 2, 4]
    );
    counts(4, 0, 4);
    assert_eq!(engine.get_output("t"), Some("1:1|1:2|2:3|2:4|"));
    assert_eq!(
        indices(
            &mut engine,
            "(find-all-facts ((?x p) (?y q)) (< ?x:v ?*count*))"
        ),
        [1, 3, 1, 4, 2, 3, 2, 4]
    );
    counts(4, 0, 4);
    engine
        .eval_str("(do-for-all-facts ((?x p) (?y q)) (> ?x:v 0) (printout t ?x:v ?y:v))")
        .unwrap();
    counts(4, 0, 4);
    assert_eq!(engine.get_output("t"), Some("1:1|1:2|2:3|2:4|13142324"));
}

#[test]
fn numeric_mixing_keeps_strict_equality_offsets_and_lexemes_on_their_own_paths() {
    let mut engine = prepare(
        "(deftemplate p (slot v)) (deftemplate q (slot v))
        (deffacts rows (p (v 1.0)) (p (v 9007199254740993)) (p (v 9223372036854775807))
                       (q (v 3)) (q (v 4)))",
        20,
    );
    for (predicate, expected) in [
        ("(<> ?x:v 1)", &[2, 4, 2, 5, 3, 4, 3, 5][..]),
        ("(= ?x:v 9007199254740992.0)", &[2, 4, 2, 5]),
        ("(= ?x:v 9007199254740992)", &[]),
        ("(< 9007199254740992 ?x:v)", &[2, 4, 2, 5, 3, 4, 3, 5]),
    ] {
        let query = format!("(find-all-facts ((?x p) (?y q)) {predicate})");
        assert_eq!(indices(&mut engine, &query), expected, "{predicate}");
        counts(1, 2, 6);
    }
    for (predicate, expected) in [
        ("(eq ?x:v 1)", &[][..]),
        ("(neq ?x:v 1)", &[1, 4, 1, 5, 2, 4, 2, 5, 3, 4, 3, 5]),
        ("(eq (+ ?x:v 1) 2)", &[]),
        ("(= (+ ?x:v 1) -9223372036854775808)", &[3, 4, 3, 5]),
        (
            r#"(= (str-compare one "one") 0)"#,
            &[1, 4, 1, 5, 2, 4, 2, 5, 3, 4, 3, 5],
        ),
    ] {
        let query = format!("(find-all-facts ((?x p) (?y q)) {predicate})");
        assert_eq!(indices(&mut engine, &query), expected, "{predicate}");
        counts(6, 0, 6);
    }
}
