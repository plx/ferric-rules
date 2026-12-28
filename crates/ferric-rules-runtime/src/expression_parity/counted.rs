use super::Step::{Continue, Load, Reset, Run};
use super::{candidate, compare, tree, Datum, EngineConfig, Outcome};
use crate::HaltReason::{ActionError, AgendaEmpty, HaltRequested, LimitReached};
use crate::RunLimit::{Count, Unlimited};

const NESTED: &str = "(loop-for-count (?i 1 100)
                         (loop-for-count (?j 1 100) (bind ?sum (+ ?sum 1))))";

fn total(body: &str) -> String {
    format!(
        "(deftemplate result (slot val)) (deffacts init (trigger))
             (defrule control (trigger) => (bind ?sum 0) {body} (assert (result (val ?sum))))"
    )
}

#[test]
fn each_benchmark_enters_one_complete_region_per_firing() {
    for (body, answer) in [
        (
            "(loop-for-count (?i 1 100000) (bind ?sum (+ ?sum ?i)))",
            5_000_050_000,
        ),
        ("(loop-for-count 10000 (bind ?sum (+ ?sum 1)))", 10_000),
        (NESTED, 10_000),
        (
            "(loop-for-count (?i 1 10000)
            (if (= (mod ?i 2) 0) then (bind ?sum (+ ?sum ?i))))",
            25_005_000,
        ),
    ] {
        let source = total(body);
        let log = compare(
            EngineConfig::utf8(),
            &[
                Load(&source),
                Reset,
                Run(Unlimited),
                Run(Unlimited),
                Reset,
                Run(Unlimited),
            ],
            tree,
            candidate,
            &[0, 0, 1, 0, 0, 1],
        );
        for step in [&log[2], &log[5]] {
            assert_eq!(step.outcome, Outcome::Ran(1, AgendaEmpty));
            assert_eq!(step.facts.last().unwrap().3, [Datum::Integer(answer)]);
        }
    }
}

#[test]
fn bounds_run_once_in_order_with_the_outer_bindings() {
    let log = compare(
        EngineConfig::utf8(),
        &[
            Load(
                "(deffacts input (range 3))
              (defrule sum (range ?n) =>
                (bind ?i 0) (bind ?sum 0)
                (loop-for-count (?i (bind ?i (+ 1 ?i)) (bind ?i (+ ?i ?n)))
                  (bind ?sum (+ ?sum ?i)))
                (assert (answer ?sum ?i)))",
            ),
            Reset,
            Run(Unlimited),
        ],
        tree,
        candidate,
        &[0, 0, 1],
    );
    assert_eq!(log[2].facts.last().unwrap().2, "(answer 10 4)");
    for (range, answer) in [
        ("(?i 1 0)", 0),
        ("(?i 4 4)", 4),
        ("(?i 9223372036854775807 9223372036854775807)", i64::MAX),
        ("(?i -9223372036854775808 -9223372036854775807)", 1),
    ] {
        let source = total(&format!("(loop-for-count {range} (bind ?sum (+ ?sum ?i)))"));
        let log = compare(
            EngineConfig::utf8(),
            &[Load(&source), Reset, Run(Unlimited)],
            tree,
            candidate,
            &[0, 0, 1],
        );
        assert_eq!(log[2].facts.last().unwrap().3, [Datum::Integer(answer)]);
    }
}

#[test]
fn conversion_follows_evaluation_of_both_bounds() {
    let invalid = total("(loop-for-count (?i 1.9 3) (bind ?sum ?i))");
    let log = compare(
        EngineConfig::utf8(),
        &[Load(&invalid)],
        tree,
        candidate,
        &[0],
    );
    assert!(matches!(log[0].outcome, Outcome::Failed(_)));
    for (lo, hi, end, error) in [
        ("1.9", "3.75", "?hi", None),
        ("bad", "3", "?hi", Some("start value must be an integer")),
        ("1", "bad", "?hi", Some("end value must be an integer")),
        ("bad", "0", "(mod 3 ?hi)", Some("DivisionByZero")),
    ] {
        let source = total(&format!(
            "(bind ?lo {lo}) (bind ?hi {hi})
            (loop-for-count (?i ?lo {end}) (bind ?sum (+ ?sum ?i)))"
        ));
        let log = compare(
            EngineConfig::utf8(),
            &[Load(&source), Reset, Run(Unlimited)],
            tree,
            candidate,
            &[0, 0, 1],
        );
        if let Some(error) = error {
            assert_eq!(log[2].outcome, Outcome::Ran(1, ActionError));
            assert!(log[2].diagnostics[0].contains(error));
        } else {
            assert_eq!(log[2].facts.last().unwrap().3, [Datum::Integer(6)]);
        }
    }
}

#[test]
fn nested_indexes_shadow_for_exactly_their_own_iterations() {
    let source = "(defrule counts =>
        (bind ?i 9) (bind ?sum 0)
        (loop-for-count (?i 1 2)
           (bind ?sum (+ (* ?sum 10) ?i))
           (loop-for-count (?i 7 8) (bind ?sum (+ (* ?sum 10) ?i)))
           (bind ?sum (+ (* ?sum 10) ?i)))
        (assert (answer ?sum ?i)))";
    for (budget, stop) in [(6, AgendaEmpty), (5, ActionError), (0, ActionError)] {
        let mut config = EngineConfig::utf8();
        config.max_action_loop_iterations = budget;
        let log = compare(
            config,
            &[
                Load(source),
                Reset,
                Run(Unlimited),
                Run(Unlimited),
                Reset,
                Run(Unlimited),
            ],
            tree,
            candidate,
            &[0, 0, 1, 0, 0, 1],
        );
        for entry in [&log[2], &log[5]] {
            assert_eq!(entry.outcome, Outcome::Ran(1, stop));
            if budget == 6 {
                assert_eq!(entry.facts.last().unwrap().2, "(answer 17812782 9)");
            } else {
                assert!(entry.diagnostics[0].contains("ActionIterationLimit"));
            }
        }
    }
}

#[test]
fn mixed_values_survive_branching_and_a_second_loop_uses_the_same_budget() {
    let source = total(
        "(loop-for-count (?i 1 4)
                          (if (< ?i 3) then (bind ?sum (+ ?sum 0.25))
                           else (bind ?sum (+ ?sum ?i))))
                        (loop-for-count 1 (bind ?sum (* ?sum 2)))",
    );
    for budget in [4, 5] {
        let mut config = EngineConfig::utf8();
        config.max_action_loop_iterations = budget;
        let log = compare(
            config,
            &[Load(&source), Reset, Run(Unlimited)],
            tree,
            candidate,
            &[0, 0, 2],
        );
        if budget == 4 {
            assert_eq!(log[2].outcome, Outcome::Ran(1, ActionError));
            assert!(log[2].diagnostics[0].contains("ActionIterationLimit"));
        } else {
            assert_eq!(
                log[2].facts.last().unwrap().3,
                [Datum::Float(15.0_f64.to_bits())]
            );
        }
    }
}

#[test]
fn errors_and_halt_keep_earlier_effects_and_the_remaining_agenda() {
    let log = compare(EngineConfig::utf8(), &[
        Load("(defrule problem (declare (salience 5)) =>
                (assert (saved)) (printout t before)
                (bind ?sum 0) (bind ?bad apple)
                (loop-for-count (?i 1 3)
                  (bind ?sum (+ ?sum 1))
                  (if (> ?i 1) then (bind ?sum (+ ?sum ?bad))))
                (printout t after))
              (defrule pause (declare (salience 4)) => (printout t pause) (halt))
              (defrule finish => (bind ?x 1) (loop-for-count 2 (bind ?x (* 3 ?x))) (printout t ?x))"),
        Reset, Run(Unlimited), Run(Count(1)), Continue(Unlimited), Run(Unlimited),
    ],tree,candidate,&[0,0,1,0,0,1]);
    assert_eq!(log[2].outcome, Outcome::Ran(1, ActionError));
    assert_eq!(log[2].facts.last().unwrap().2, "(saved)");
    assert!(log[2].diagnostics[0].contains("TypeError"));
    assert_eq!(log[3].outcome, Outcome::Ran(1, LimitReached));
    assert_eq!(log[4].outcome, Outcome::Ran(0, HaltRequested));
    assert_eq!(log[5].output.get_output("t"), Some("beforepause9"));
}

#[test]
fn unsupported_actions_and_missing_local_storage_decline_before_entry() {
    let log = compare(
        EngineConfig::utf8(),
        &[
            Load(
                "(defrule effect =>
            (bind ?sum 0) (bind ?start 0)
            (loop-for-count (?i (bind ?start (+ 1 ?start)) 3)
              (bind ?sum (+ ?sum ?i))
              (if (= ?i 2) then (printout t seen)))
            (loop-for-count 1 (bind ?late 7))
            (assert (answer ?start ?sum ?late)))",
            ),
            Reset,
            Run(Unlimited),
        ],
        tree,
        candidate,
        &[0, 0, 0],
    );
    assert_eq!(log[2].output.get_output("t"), Some("seen"));
    assert_eq!(log[2].facts.last().unwrap().2, "(answer 1 6 7)");
}

#[cfg(feature = "serde")]
#[test]
fn a_warm_rule_rebuilds_the_region_on_restore() {
    let source = total(NESTED);
    for &format in crate::SerializationFormat::ALL {
        let restore = super::Step::Restore(format);
        let log = compare(
            EngineConfig::utf8(),
            &[
                Load(&source),
                Reset,
                restore,
                Run(Unlimited),
                Reset,
                restore,
                Run(Unlimited),
            ],
            tree,
            candidate,
            &[0, 0, 0, 1, 0, 0, 1],
        );
        assert_eq!(log[3].facts, log[6].facts);
    }
}
