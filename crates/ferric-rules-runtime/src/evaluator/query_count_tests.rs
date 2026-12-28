//! Count fields actually appended to a query result in the test build.
use std::cell::Cell;

use ferric_rules_core::Value;

use super::query_comparison_tests::{indices, prepare};
use super::EvalError;
use crate::{Engine, EvalStrError};

thread_local! {
    static APPENDED: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn record_fields(n: usize) {
    APPENDED.set(APPENDED.get() + n);
}

const ROWS: &str = "(deftemplate p (slot v)) (deftemplate q (slot v)) (deftemplate empty)
    (deffacts rows (p (v 1)) (q (v 2)) (p (v 3)) (q (v 4)))";

fn count(engine: &mut Engine, call: &str, expected: i64, materialized: bool) {
    assert!(
        matches!(engine.eval_str(call).unwrap(),Value::Integer(n) if n==expected),
        "{call}"
    );
    let fields = if materialized || cfg!(feature = "tracing") {
        usize::try_from(expected).unwrap()
    } else {
        0
    };
    assert_eq!(APPENDED.replace(0), fields, "{call}");
}

#[test]
fn counts_match_flattened_addresses_including_repeated_alternatives() {
    let mut engine = prepare(ROWS, 12);
    for (query, expected) in [
        ("(find-all-facts ((?x p) (?y empty)) (/ 1 0))", &[][..]),
        ("(find-all-facts ((?x p) (?y q)) FALSE)", &[]),
        ("(find-all-facts ((?x p) (?y q)) (> ?x:v ?y:v))", &[3, 2]),
        (
            "(find-all-facts ((?x p) (?y q)) TRUE)",
            &[1, 2, 1, 4, 3, 2, 3, 4],
        ),
        (
            "(find-all-facts ((?x p p) (?y q)) (< ?x:v 2))",
            &[1, 2, 1, 4, 1, 2, 1, 4],
        ),
    ] {
        let n = i64::try_from(expected.len()).unwrap();
        count(&mut engine, &format!("(length$ {query})"), n, false);
        count(&mut engine, &format!("(length {query})"), n, true);
        assert_eq!(indices(&mut engine, query), expected);
        assert_eq!(APPENDED.replace(0), expected.len());
    }
}

#[test]
fn expanded_and_indirect_calls_still_build_the_multifield() {
    let mut engine = prepare(
        &format!(
            "{ROWS}
        (defglobal ?*targets* = (create$ p) ?*yes* = (create$ TRUE))
        (deffunction rows () (find-all-facts ((?x p)) TRUE))"
        ),
        4,
    );
    for call in [
        "(length$ (rows))",
        "(length$ (find-all-facts ((?x (expand$ ?*targets*))) TRUE))",
        "(length$ (find-all-facts ((?x p)) (expand$ ?*yes*)))",
        "(length$ (expand$ (create$)) (find-all-facts ((?x p)) TRUE))",
        "(length$ (create$ (find-all-facts ((?x p)) TRUE)))",
        "(funcall length$ (find-all-facts ((?x p)) TRUE))",
    ] {
        count(&mut engine, call, 2, true);
    }
    count(
        &mut engine,
        "(length$ (find-fact ((?x p) (?y q)) TRUE))",
        2,
        true,
    );
    assert!(engine
        .eval_str("(MAIN::length$ (find-all-facts ((?x p)) TRUE))")
        .is_err());
}

#[test]
fn count_preserves_lexical_scope_effects_late_errors_and_budget() {
    let code = format!(
        r#"{ROWS}
        (deffunction seen (?x ?y) (printout t ?x ":" ?y "|") TRUE)
        (deffunction scan (?x)
           (create$ (length$ (find-all-facts ((?x p) (?y q)) (seen ?x:v ?y:v))) ?x))"#
    );
    let mut engine = prepare(&code, 6);
    let Value::Multifield(answer) = engine.eval_str("(scan 99)").unwrap() else {
        panic!()
    };
    assert!(matches!(
        answer.as_slice(),
        [Value::Integer(8), Value::Integer(99)]
    ));
    assert_eq!(engine.get_output("t"), Some("1:2|1:4|3:2|3:4|"));
    let mut short = prepare(&code, 5);
    assert!(matches!(short.eval_str("(scan 99)"),
        Err(EvalStrError::Evaluation(EvalError::ActionIterationLimit {function,limit:5,..}))
        if function=="find-all-facts"));
    assert_eq!(short.get_output("t"), Some("1:2|1:4|3:2|"));

    for consumer in ["length$", "length"] {
        let mut engine = prepare(&code, 12);
        engine.eval_str("(assert (p (v bad)))").unwrap();
        let call = format!(
            "({consumer} (find-all-facts ((?x p) (?y q)) (and (seen ?x:v ?y:v) (> ?x:v 0))))"
        );
        assert!(
            matches!(engine.eval_str(&call), Err(EvalStrError::Evaluation(EvalError::TypeError {function,..})) if function==">")
        );
        assert_eq!(engine.get_output("t"), Some("1:2|1:4|3:2|3:4|bad:2|"));
        assert!(engine.active_query_targets.is_empty());
    }
}
