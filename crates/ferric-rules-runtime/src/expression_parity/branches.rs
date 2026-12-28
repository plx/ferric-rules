use super::Step::{Eval, Load, Reset, Run};
use super::{transcript, Datum, EngineConfig, Outcome};
use crate::{HaltReason, RunLimit::Unlimited};

#[test]
fn branches_keep_the_selected_value_and_only_false_is_false() {
    let steps = [
        Load(
            "(deffunction choice (?x) (if ?x then 1 2 else 3))
              (deffunction missing (?x) (if ?x then 42))
              (deffunction nested (?x ?y)
                (if ?x then (if ?y then 1 else 2) else 3))
              (deffunction operand (?x)
                (+ 10 (if (>= ?x 1) then (bind ?r 3) (* ?r ?x) else 4)))",
        ),
        Reset,
        Eval("(choice FALSE)"),
        Eval("(choice 0)"),
        Eval("(choice \"FALSE\")"),
        Eval("(choice (create$))"),
        Eval("(missing FALSE)"),
        Eval("(missing TRUE)"),
        Eval("(nested 0 FALSE)"),
        Eval("(nested FALSE FALSE)"),
        Eval("(operand 3)"),
        Eval("(operand 0)"),
    ];
    let log = transcript(EngineConfig::utf8(), &steps);
    for (i, n) in [
        (2, 3),
        (3, 2),
        (4, 2),
        (5, 2),
        (7, 42),
        (8, 2),
        (9, 3),
        (10, 19),
        (11, 14),
    ] {
        assert_eq!(log[i].outcome, Outcome::Returned(Datum::Integer(n)));
    }
    assert_eq!(
        log[6].outcome,
        Outcome::Returned(Datum::Symbol("FALSE".into()))
    );
}

#[test]
fn nested_assignment_evaluates_before_replacing_the_local_binding() {
    let log = transcript(
        EngineConfig::utf8(),
        &[
            Load(
                "(deffunction both (?x)
                (if (< ?x 0) then (bind ?y 10) else (bind ?y 20))
                (bind ?x (+ (bind ?x (+ ?x 1)) ?x)) (+ ?x ?y))
              (deffunction in-condition (?x)
                (if (bind ?temp ?x) then ?temp else ?temp))
              (deffunction outside (?x) (bind ?x 8) (+ (both -1) ?x))
              (deffunction sometimes (?x) (if ?x then (bind ?y 9)) ?y)
              (deffunction undo (?x) (bind ?x 9) (bind ?x) ?x)",
            ),
            Reset,
            Eval("(both 3)"),
            Eval("(both -2)"),
            Eval("(outside 1)"),
            Eval("(in-condition FALSE)"),
            Eval("(in-condition (create$ cat dog))"),
            Eval("(sometimes TRUE)"),
            Eval("(sometimes FALSE)"),
            Eval("(undo 42)"),
        ],
    );
    for (i, n) in [(2, 28), (3, 8), (4, 18), (7, 9), (9, 42)] {
        assert_eq!(log[i].outcome, Outcome::Returned(Datum::Integer(n)));
    }
    assert_eq!(
        log[5].outcome,
        Outcome::Returned(Datum::Symbol("FALSE".into()))
    );
    assert_eq!(
        log[6].outcome,
        Outcome::Returned(Datum::Fields(vec![
            Datum::Symbol("cat".into()),
            Datum::Symbol("dog".into())
        ]))
    );
    assert!(matches!(&log[8].outcome, Outcome::Failed(s) if s.contains("UnboundVariable")));
}

#[test]
fn comparisons_preserve_numeric_precision_and_operand_error_order() {
    for op in [">", "<", ">=", "<=", "=", "!=", "<>"] {
        let source = format!("(deffunction relation (?x ?y)\n  ({op} ?x (* 1 ?y)))");
        let log = transcript(
            EngineConfig::utf8(),
            &[
                Load(&source),
                Reset,
                Eval("(relation 9007199254740992 9007199254740993)"),
                Eval("(relation 3 3.0)"),
                Eval("(relation -0.0 1)"),
                Eval("(relation bad bad)"),
                Eval("(relation 3 bad)"),
            ],
        );
        let less = matches!(op, "<" | "<=" | "!=" | "<>");
        let equal = matches!(op, "=" | "<=" | ">=");
        for (i, result) in [(2, less), (3, equal), (4, less)] {
            let symbol = if result { "TRUE" } else { "FALSE" };
            assert_eq!(
                log[i].outcome,
                Outcome::Returned(Datum::Symbol(symbol.into()))
            );
        }
        for i in [5, 6] {
            let Outcome::Failed(error) = &log[i].outcome else {
                panic!("expected a type error")
            };
            let column = if i == 5 { 3 } else { 8 + op.len() };
            assert!(
                error.contains(&format!("line: 2, column: {column}")),
                "{error}"
            );
        }
    }
}

#[test]
fn late_errors_preserve_the_callers_effects_and_do_not_replay_operands() {
    let log = transcript(
        EngineConfig::utf8(),
        &[
            Load(
                "(deffunction try-it (?flag ?arg)
                (if ?flag then (bind ?arg (+ ?arg 1)) (* ?arg 3) else 2))
              (deffunction log-it () (printout t once) bad)
              (defrule fail => (assert (saved)) (try-it TRUE (log-it)) (printout t after))",
            ),
            Reset,
            Eval("(try-it FALSE bad)"),
            Eval("(try-it TRUE 4)"),
            Eval("(try-it TRUE bad)"),
            Run(Unlimited),
        ],
    );
    assert_eq!(log[2].outcome, Outcome::Returned(Datum::Integer(2)));
    assert_eq!(log[3].outcome, Outcome::Returned(Datum::Integer(15)));
    assert!(matches!(&log[4].outcome, Outcome::Failed(s) if s.contains("TypeError")));
    assert_eq!(log[5].outcome, Outcome::Ran(1, HaltReason::ActionError));
    assert_eq!(log[5].output.get_output("t"), Some("once"));
    assert_eq!(log[5].facts.last().unwrap().2, "(saved)");
    assert_eq!(log[5].diagnostics.len(), 1);
}

#[test]
fn validation_checks_all_arms_but_only_the_selected_arm_has_effects() {
    let log = transcript(
        EngineConfig::utf8(),
        &[
            Load("(deffunction broken (?x) (if ?x then (+ 1 bad) else 2))"),
            Load(
                "(deffunction effect (?x) (if ?x then 1 else (printout t seen)))
              (deffunction early (?x) (if ?x then (return 3)) 9)",
            ),
            Reset,
            Eval("(effect TRUE)"),
            Eval("(effect FALSE)"),
            Eval("(early TRUE)"),
        ],
    );
    assert!(matches!(log[0].outcome, Outcome::Failed(_)));
    assert_eq!(log[3].output.get_output("t"), None);
    assert_eq!(log[4].output.get_output("t"), Some("seen"));
    assert_eq!(log[5].outcome, Outcome::Returned(Datum::Integer(3)));
}
