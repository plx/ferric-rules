use super::Step::{Eval, Load, Reset, Run};
use super::{transcript, Datum, EngineConfig, Outcome, INCREMENT};
use crate::{HaltReason, RunLimit::Unlimited};

#[test]
fn numeric_arguments_and_results_keep_their_order_and_type() {
    let steps = [
        Load(
            "(deffunction diff (?x ?y) (- ?y ?x))
              (deffunction twice (?x) (return (* ?x 2)))
              (deffunction sum (?n ?f) (+ (+ ?n 1) ?f))
              (deffunction id (?a ?b) ?a)
              (deffunction zero () -0.0)",
        ),
        Load(INCREMENT),
        Reset,
        Eval("(diff 2 11)"),
        Eval("(diff 1 -9223372036854775808)"),
        Eval("(increment 9223372036854775807)"),
        Eval("(twice 4611686018427387904)"),
        Eval("(twice -0.0)"),
        Eval("(diff 1.5 4)"),
        Eval("(sum 9007199254740993 0.5)"),
        Eval("(id (create$ a b) other)"),
        Eval("(zero)"),
        Eval("(increment (increment 2))"),
        Eval("(funcall increment 41)"),
    ];
    let log = transcript(EngineConfig::utf8(), &steps);
    assert_eq!(log[3].outcome, Outcome::Returned(Datum::Integer(9)));
    assert_eq!(log[4].outcome, Outcome::Returned(Datum::Integer(i64::MAX)));
    for entry in &log[5..=6] {
        assert_eq!(entry.outcome, Outcome::Returned(Datum::Integer(i64::MIN)));
    }
    for (i, value) in [
        (7, -0.0_f64),
        (8, 2.5),
        (9, 9_007_199_254_740_994.0),
        (11, -0.0),
    ] {
        assert_eq!(
            log[i].outcome,
            Outcome::Returned(Datum::Float(value.to_bits()))
        );
    }
    assert_eq!(
        log[10].outcome,
        Outcome::Returned(Datum::Fields(vec![
            Datum::Symbol("a".into()),
            Datum::Symbol("b".into())
        ]))
    );
    assert_eq!(log[12].outcome, Outcome::Returned(Datum::Integer(4)));
    assert_eq!(log[13].outcome, Outcome::Returned(Datum::Integer(42)));
}

#[test]
fn errors_check_each_operand_before_the_next_one() {
    let steps = [
        Load(
            "(deffunction pair (?a ?b)
  (+ ?a (* 2 ?b)))
(deffunction several (?x) (+ ?x 1) 23)",
        ),
        Reset,
        Eval("(pair bad bad)"),
        Eval("(pair 3 bad)"),
        Eval("(pair 3 2)"),
        Eval("(several bad)"),
        Eval("(several 0)"),
    ];
    let log = transcript(EngineConfig::utf8(), &steps);
    for (index, column) in [(2, 3), (3, 9)] {
        let Outcome::Failed(message) = &log[index].outcome else {
            panic!("expected type error")
        };
        assert!(
            message.contains("TypeError")
                && message.contains(&format!("line: 2, column: {column}")),
            "{message}"
        );
    }
    assert_eq!(log[4].outcome, Outcome::Returned(Datum::Integer(7)));
    assert!(matches!(log[5].outcome, Outcome::Failed(_)));
    assert_eq!(log[6].outcome, Outcome::Returned(Datum::Integer(23)));
}

#[test]
fn an_error_preserves_the_callers_earlier_actions() {
    let log = transcript(
        EngineConfig::utf8(),
        &[
            Load(INCREMENT),
            Load("(deffunction side (?x) (+ ?x 1) (printout t seen) (+ ?x 2))
                (deffunction variadic ($?rest) 3)
                (defrule fail => (printout t before) (assert (saved)) (increment bad) (printout t after))"),
            Reset,
            Eval("(side 4)"),
            Eval("(variadic 1 2)"),
            Run(Unlimited),
            Run(Unlimited),
            Reset,
            Run(Unlimited),
        ],
    );
    assert_eq!(log[3].outcome, Outcome::Returned(Datum::Integer(6)));
    assert_eq!(log[4].outcome, Outcome::Returned(Datum::Integer(3)));
    assert_eq!(log[3].output.get_output("t"), Some("seen"));
    assert_eq!(log[5].output.get_output("t"), Some("seenbefore"));
    for step in [&log[5], &log[8]] {
        assert_eq!(step.outcome, Outcome::Ran(1, HaltReason::ActionError));
        assert_eq!(step.facts.last().unwrap().2, "(saved)");
        assert_eq!(step.diagnostics.len(), 1);
    }
}

#[test]
fn recursive_callers_share_the_same_depth_limits() {
    let down =
        Load("(deffunction down (?n) (if (> ?n 0) then (down (- ?n 1)) else (increment 41)))");
    let mut config = EngineConfig::utf8();
    config.max_call_depth = 3;
    let log = transcript(
        config,
        &[
            Load(INCREMENT),
            down,
            Reset,
            Eval("(down 1)"),
            Eval("(down 2)"),
            Eval("(down 1)"),
        ],
    );
    assert_eq!(log[3].outcome, Outcome::Returned(Datum::Integer(42)));
    assert!(matches!(&log[4].outcome, Outcome::Failed(s) if s.contains("RecursionLimit")));
    let mut config = EngineConfig::utf8();
    config.max_call_depth = 32;
    // Thirty down/if pairs, one outer addition, increment, + and its leaf
    // reach exactly 64. An extra enclosing addition leaves only one frame.
    let log = transcript(
        config,
        &[
            Load(INCREMENT),
            down,
            Reset,
            Eval("(+ 0 (down 29))"),
            Eval("(+ 0 (+ 0 (down 29)))"),
            Eval("(increment 1)"),
        ],
    );
    assert_eq!(log[3].outcome, Outcome::Returned(Datum::Integer(42)));
    assert!(matches!(&log[4].outcome, Outcome::Failed(s) if s.contains("ExpressionNestingLimit")));
}

#[cfg(feature = "serde")]
#[test]
fn restore_and_redefinition_select_the_active_function() {
    for &format in crate::SerializationFormat::ALL {
        let restore = super::Step::Restore(format);
        let log = transcript(
            EngineConfig::utf8(),
            &[
                Load(INCREMENT),
                Reset,
                restore,
                Eval("(increment 1)"),
                restore,
                Eval("(increment 1)"),
                Load("(deffunction increment (?x) (+ ?x 4))"),
                Eval("(increment 1)"),
            ],
        );
        assert_eq!(log[3].outcome, Outcome::Returned(Datum::Integer(2)));
        assert_eq!(log[5].outcome, log[3].outcome);
        assert_eq!(log[7].outcome, Outcome::Returned(Datum::Integer(5)));
    }
}
