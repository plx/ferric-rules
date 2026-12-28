use std::cell::Cell;

thread_local! {
    pub(super) static FORCE_NESTED: Cell<bool> = const { Cell::new(false) };
    pub(super) static BUILT: Cell<usize> = const { Cell::new(0) };
    pub(super) static PROBED: Cell<usize> = const { Cell::new(0) };
}

use std::fmt::Write;

use ferric_rules_core::{StringEncoding, Symbol, Value};

use super::super::query_comparison_tests::prepare;
use super::MAX_INNER;
use crate::{evaluator::EvalError, EvalStrError};

const QUERY: &str = "(if (any-factp ((?x p) (?y q)) (= ?x:v ?y:v)) then 1 else 0)";

fn rows(left: &[String], right: &[String]) -> String {
    let mut source = String::from(
        "(deftemplate p (slot id) (slot v))
        (deftemplate q (slot v) (slot id)) (deffacts rows",
    );
    for (name, values) in [("p", left), ("q", right)] {
        for (id, key) in values.iter().enumerate() {
            write!(source, " ({name} (id {id}) (v {key}))").unwrap();
        }
    }
    source.push(')');
    source
}

fn keys(n: usize) -> Vec<String> {
    (0..n).map(|k| k.to_string()).collect()
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Answer(i64),
    Limit(String, usize),
    Type(String),
}

#[derive(Debug, PartialEq, Eq)]
struct Observed {
    result: Outcome,
    remaining: usize,
    output: String,
    booleans: [Option<Symbol>; 2],
    symbols: usize,
}

fn compare(source: &str, expr: &str, limit: usize, expected: (usize, usize)) -> Observed {
    let evaluate = |nested| {
        let mut engine = prepare(source, limit);
        BUILT.set(0);
        PROBED.set(0);
        FORCE_NESTED.set(nested);
        let result = engine.eval_str(expr);
        FORCE_NESTED.set(false);
        let work = if nested || cfg!(feature = "tracing") {
            (0, 0)
        } else {
            expected
        };
        assert_eq!((BUILT.get(), PROBED.get()), work, "{expr} at {limit}");
        assert!(engine.action_diagnostics().is_empty());
        assert!(engine.active_query_targets.is_empty());
        Observed {
            result: match result {
                Ok(Value::Integer(answer)) => Outcome::Answer(answer),
                Err(EvalStrError::Evaluation(EvalError::ActionIterationLimit {
                    function,
                    limit,
                    span: None,
                })) => Outcome::Limit(function, limit),
                Err(EvalStrError::Evaluation(EvalError::TypeError { function, .. })) => {
                    Outcome::Type(function)
                }
                other => panic!("unexpected result from {expr}: {other:?}"),
            },
            output: engine.get_output("t").unwrap_or_default().to_owned(),
            remaining: engine.config.remaining_action_loop_iterations(),
            booleans: ["TRUE", "FALSE"]
                .map(|name| engine.symbol_table.find_symbol(name, StringEncoding::Utf8)),
            symbols: engine.symbol_table.len(),
        }
    };
    let reference = evaluate(true);
    assert_eq!(evaluate(false), reference, "{expr} at {limit}");
    reference
}

fn exhausted(limit: usize) -> Outcome {
    Outcome::Limit("any-factp".into(), limit)
}

#[test]
fn disjoint_work_is_linear_and_the_budget_is_still_the_product() {
    for n in [4, 25, 100, 400] {
        if cfg!(feature = "tracing") && n > 100 {
            continue;
        }
        let right = (n..2 * n).map(|k| k.to_string()).collect::<Vec<_>>();
        let source = rows(&keys(n), &right);
        let budget = n * (n + 1);
        let work = if n < 8 { (0, 0) } else { (n, n - 1) };
        let exact = compare(&source, QUERY, budget, work);
        assert_eq!(exact.result, Outcome::Answer(0));
        assert_eq!(exact.remaining, 0);
        let short = compare(&source, QUERY, budget - 1, work);
        assert_eq!(short.result, exhausted(budget - 1));
        assert_eq!(short.remaining, 0);
    }
}

#[test]
fn first_ordinal_wins_for_both_operand_orders_and_duplicate_keys() {
    for (x, y) in [(0, 0), (0, 1), (0, 7), (1, 0), (3, 4), (7, 7)] {
        let mut left = keys(8);
        let mut right = vec!["-1".to_owned(); 8];
        right[y] = x.to_string();
        right[7] = x.to_string();
        left[7] = x.to_string();
        let source = rows(&left, &right);
        for expression in [QUERY.to_owned(), QUERY.replace("?x:v ?y:v", "?y:v ?x:v")] {
            let visits = x * 9 + y + 2;
            let work = if x == 0 { (0, 0) } else { (8, x) };
            let hit = compare(&source, &expression, visits + 4, work);
            assert_eq!(hit.result, Outcome::Answer(1));
            assert_eq!(hit.remaining, 4);
            let short = if x > 0 && y == 0 { (8, x - 1) } else { work };
            assert_eq!(
                compare(&source, &expression, visits - 1, short).result,
                exhausted(visits - 1)
            );
        }
    }
}

#[test]
fn unreachable_bad_keys_and_reached_nonintegers_observe_the_same_order() {
    let mut left = keys(8);
    let mut right = vec!["-1".to_owned(); 8];
    right[4] = "0".into();
    right[5] = "bad".into();
    assert_eq!(
        compare(&rows(&left, &right), QUERY, 72, (0, 0)).result,
        Outcome::Answer(1)
    );
    right[4] = "1".into();
    assert_eq!(
        compare(&rows(&left, &right), QUERY, 72, (0, 0)).result,
        Outcome::Type("=".into())
    );
    right[5] = "-1".into();
    left[2] = "bad".into();
    assert_eq!(
        compare(&rows(&left, &right), QUERY, 72, (8, 1)).result,
        Outcome::Answer(1)
    );
    right[4] = "-1".into();
    assert_eq!(
        compare(&rows(&left, &right), QUERY, 19, (8, 1)).result,
        exhausted(19)
    );
    assert_eq!(
        compare(&rows(&left, &right), QUERY, 20, (8, 1)).result,
        Outcome::Type("=".into())
    );
    left[2] = "9007199254740993".into();
    right[6] = "9007199254740992.0".into();
    assert_eq!(
        compare(&rows(&left, &right), QUERY, 72, (0, 0)).result,
        Outcome::Answer(1)
    );
    right[6] = "9007199254740992".into();
    assert_eq!(
        compare(&rows(&left, &right), QUERY, 72, (8, 7)).result,
        Outcome::Answer(0)
    );
    left[2] = "9007199254740992.0".into();
    assert_eq!(
        compare(&rows(&left, &right), QUERY, 72, (8, 1)).result,
        Outcome::Answer(1)
    );
}

#[test]
fn empty_repeated_effectful_and_oversized_domains_keep_the_cursor() {
    let left = keys(8);
    let mut right = vec!["-1".to_owned(); 8];
    for source in [rows(&[], &right), rows(&left, &[])] {
        assert_eq!(
            compare(&source, QUERY, 0, (0, 0)).result,
            Outcome::Answer(0)
        );
    }
    let source = rows(&left, &right);
    let repeated = QUERY.replace("?y q", "?y q q");
    assert_eq!(compare(&source, &repeated, 136, (0, 0)).remaining, 0);
    let effect = format!(
        r"{source}
        (deffunction seen (?v) (printout t ?v) ?v)"
    );
    let prints = compare(&effect, &QUERY.replace("?x:v", "(seen ?x:v)"), 72, (0, 0));
    assert_eq!(
        prints.output,
        "0000000011111111222222223333333344444444555555556666666677777777"
    );
    right.resize(MAX_INNER + 1, "-1".into());
    right[0] = "1".into();
    assert_eq!(
        compare(&rows(&left, &right), QUERY, MAX_INNER + 4, (0, 0)).result,
        Outcome::Answer(1)
    );
}

#[test]
fn each_probe_charges_the_enclosing_loop_in_place() {
    let source = format!(
        "{}
        (deffunction twice () (loop-for-count (?i 1 2) {QUERY}) 9)",
        rows(&keys(8), &vec!["-1".into(); 8])
    );
    let exact = compare(&source, "(twice)", 146, (16, 14));
    assert_eq!((exact.result, exact.remaining), (Outcome::Answer(9), 0));
    let short = compare(&source, "(twice)", 145, (16, 14));
    assert_eq!(short.result, exhausted(145));
}
