//! Defining and redefining methods through source loads, and their indices.

use std::fmt::Write;

use ferric_rules_runtime::evaluator::EvalError;
use ferric_rules_runtime::{Engine, EngineConfig, EvalStrError, RunLimit};

/// What each expression prints, one per line.
fn call(engine: &mut Engine, expressions: &[&str]) -> String {
    let mut rule = "(defrule call =>".to_owned();
    for expression in expressions {
        write!(rule, "(printout t {expression} crlf)").unwrap();
    }
    rule.push(')');
    engine
        .load_str(&rule)
        .unwrap_or_else(|errors| panic!("{errors:?}"));
    engine.reset().unwrap();
    engine.clear_output_channel("t");
    engine.run(RunLimit::Unlimited).unwrap();
    assert!(
        engine.action_diagnostics().is_empty(),
        "{:?}",
        engine.action_diagnostics()
    );
    engine.get_output("t").unwrap_or_default().to_owned()
}

/// `engine` itself, and a copy restored from each snapshot format.
fn with_restored(engine: Engine) -> Vec<Engine> {
    #[cfg(feature = "serde")]
    let restored: Vec<_> = ferric_rules_runtime::SerializationFormat::ALL
        .iter()
        .map(|&format| Engine::deserialize(&engine.serialize(format).unwrap(), format).unwrap())
        .collect();
    #[cfg(not(feature = "serde"))]
    let restored = Vec::new();
    restored.into_iter().chain([engine]).collect()
}

#[test]
fn indexed_chains_recheck_queries_with_original_and_replacement_arguments() {
    let mut engine = Engine::with_rules(&indexed_generic(
        "(defglobal ?*seen* = 0)
         (deffunction mark ()
           (bind ?*seen* (+ ?*seen* 1)) (printout t ?*seen*) TRUE)
         (defmethod pick ((?x INTEGER))
           (create$ (call-next-method) (override-next-method word 9) (call-next-method)))
         (defmethod pick ((?x NUMBER (mark))) ?*seen*)
         (defmethod pick ((?x SYMBOL (progn (printout t s) TRUE)) (?y STRING)) wrong)
         (defmethod pick ((?x SYMBOL) (?y INTEGER)) ?y)
         (defmethod pick ((?x STRING (/ 1 0))) wrong)",
    ))
    .unwrap();
    // The SYMBOL query prints even though the second type will reject the method.
    assert_eq!(
        call(&mut engine, &["(pick 5)", "(funcall pick 7)"]),
        "1s2(1 9 2)\n3s4(3 9 4)\n"
    );
    assert!(matches!(
        engine.eval_str("(pick \"text\")"),
        Err(EvalStrError::Evaluation(EvalError::DivisionByZero { .. }))
    ));
    assert_eq!(call(&mut engine, &["(pick 1)"]), "1s2(1 9 2)\n");
}

/// Put unrelated arities in the same definition to exercise indexed selection.
fn indexed_generic(source: &str) -> String {
    let mut definitions = String::new();
    for kind in [
        "FLOAT",
        "SYMBOL",
        "STRING",
        "INTEGER",
        "MULTIFIELD",
        "INSTANCE-NAME",
        "NUMBER",
        "LEXEME",
    ] {
        writeln!(
            definitions,
            "(defmethod pick ((?a FLOAT) (?b {kind}) ?c) unrelated)"
        )
        .unwrap();
    }
    definitions.push_str(source);
    definitions
}

#[test]
fn method_changes_after_warmup_and_restore_use_the_new_positions() {
    let mut engine = Engine::with_rules(&indexed_generic(
        r#"(defmethod pick 20 ((?x INTEGER)) (build "(defmethod pick ((?y INTEGER)) 99)"))
           (defmethod pick (?x) other)"#,
    ))
    .unwrap();
    assert_eq!(
        call(&mut engine, &["(pick a)", "(pick 1)"]),
        "other\nFALSE\n"
    );
    assert!(engine.get_output("werror").unwrap().contains("GENRCFUN1"));
    for mut engine in with_restored(engine) {
        assert_eq!(call(&mut engine, &["(pick a)"]), "other\n");
        // Take over the old index, removing its integer restriction.
        engine
            .load_str("(defmethod pick 20 ((?v SYMBOL)) symbol)")
            .unwrap();
        assert_eq!(
            call(&mut engine, &["(pick 1)", "(pick a)"]),
            "other\nsymbol\n"
        );
        engine
            .load_str(
                "(defmethod pick ((?v SYMBOL)) replaced)
                 (defmethod pick ((?v INTEGER)) added)",
            )
            .unwrap();
        assert_eq!(
            call(&mut engine, &["(pick 1)", "(pick a)"]),
            "added\nreplaced\n"
        );
    }
}

#[test]
fn recursion_limit_precedes_queries_but_follows_static_rejection() {
    let mut config = EngineConfig::utf8();
    config.max_call_depth = 1;
    let mut engine = Engine::with_rules_config(
        &indexed_generic(
            "(defmethod pick ((?x FLOAT)) float)
         (defmethod pick ((?x SYMBOL (printout t wrong)) ?y) symbol)
         (deffunction one (?x) (pick ?x))
         (deffunction two (?x) (pick ?x 2))",
        ),
        config,
    )
    .unwrap();
    assert!(matches!(
        engine.eval_str("(one 1)"),
        Err(EvalStrError::Evaluation(
            EvalError::NoApplicableMethod { .. }
        ))
    ));
    for source in ["(one 1.0)", "(two 1)", "(two sym)"] {
        assert!(
            matches!(
                engine.eval_str(source),
                Err(EvalStrError::Evaluation(EvalError::RecursionLimit { .. }))
            ),
            "{source}"
        );
    }
    assert_eq!(engine.get_output("t").unwrap_or_default(), "");
}

#[test]
fn methods_after_the_highest_index_start_over_and_survive_snapshots() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(defmethod pick 2147483647 ((?x INTEGER)) integer)
             (defmethod pick ((?x FLOAT)) float)",
        )
        .unwrap();
    for mut engine in with_restored(engine) {
        engine
            .load_str("(defmethod pick ((?x SYMBOL)) symbol)")
            .unwrap();
        assert_eq!(
            call(
                &mut engine,
                &[
                    "(pick 1) (pick 1.0) (pick a)",
                    "(call-specific-method pick 2147483647 1)",
                    "(call-specific-method pick 1 2.0)",
                    "(call-specific-method pick 2 b)",
                ],
            ),
            "integerfloatsymbol\ninteger\nfloat\nsymbol\n"
        );
        engine.debug_assert_consistency();
    }
}

#[test]
fn a_method_index_below_one_is_rejected_without_creating_the_generic() {
    for index in ["0", "-3", "2147483648", "4294967297"] {
        let mut engine = Engine::new(EngineConfig::default());
        let errors = engine
            .load_str(&format!("(defmethod pick {index} ((?x INTEGER)) integer)"))
            .unwrap_err();
        assert!(
            errors[0]
                .to_string()
                .contains("[GENRCPSR6] Method index out of range."),
            "{errors:?}"
        );
        assert!(engine.load_str("(deffunction pick (?x) ?x)").is_ok());
    }
}

#[test]
fn a_method_with_the_same_restrictions_replaces_the_first_across_loads_and_snapshots() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(defmethod g ((?x INTEGER)) first)
             (defmethod g ((?x NUMBER)) number)
             (defmethod g ((?other INTEGER)) (sym-cat second- (call-next-method)))",
        )
        .unwrap();
    let calls = ["(g 1)", "(call-specific-method g 1 1)"];
    for mut engine in with_restored(engine) {
        assert_eq!(call(&mut engine, &calls), "second-number\nsecond-number\n");
        engine
            .load_str("(defmethod g 1 ((?x INTEGER)) third)")
            .unwrap();
        assert_eq!(call(&mut engine, &calls), "third\nthird\n");
        assert!(engine
            .load_str("(defmethod g 2 ((?x INTEGER)) fourth)")
            .is_err());
        // A rejected body also leaves the method alone.
        assert!(engine
            .load_str("(defmethod g ((?x INTEGER)) (missing ?x))")
            .is_err());
        assert_eq!(call(&mut engine, &calls), "third\nthird\n");
        engine.debug_assert_consistency();
    }
}

/// CLIPS rejects the first definition of `g`, because it calls a function that
/// is not defined yet, so it never replaces the second one.
#[test]
fn a_method_set_aside_for_a_later_function_does_not_replace_a_newer_one() {
    for (first, second, expected) in [
        ("((?x INTEGER))", "((?x INTEGER))", "newer\n"),
        ("3 ((?x INTEGER))", "3 ((?x NUMBER))", "newer\n"),
        ("3 ((?x INTEGER))", "((?x INTEGER))", "newer\n"),
        // These don't collide, so the older one still joins the generic.
        ("((?x INTEGER))", "((?x NUMBER))", "later\n"),
        ("3 ((?x INTEGER))", "4 ((?x NUMBER))", "later\n"),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(&format!(
                "(defmethod g {first} (later))
                 (defmethod g {second} newer)
                 (deffunction later () later)"
            ))
            .unwrap_or_else(|errors| panic!("{first} {second}: {errors:?}"));
        assert_eq!(call(&mut engine, &["(g 1)"]), expected, "{first} {second}");
        engine.debug_assert_consistency();
    }
}

#[test]
fn methods_set_aside_together_are_defined_in_source_order() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(defmethod g ((?x INTEGER)) (sym-cat older- (later)))
             (defmethod g ((?x INTEGER)) (sym-cat newer- (later)))
             (deffunction later () later)",
        )
        .unwrap();
    assert_eq!(
        call(&mut engine, &["(g 1)", "(call-specific-method g 1 1)"]),
        "newer-later\nnewer-later\n"
    );
}

/// Whether a method with the parameters `second` is the one with `first`, so that
/// it is refused another index. The expected answers are those of CLIPS.
fn is_same_method(first: &str, second: &str) -> bool {
    is_same_method_after(
        "(defglobal ?*a* = (create$ 3 4) ?*b* = 1)
         (deftemplate item (slot n)) (deftemplate other (slot n))
         (deffunction big (?x) (> ?x 5)) (defmethod pick (?x) TRUE)",
        first,
        second,
    )
}

fn is_same_method_after(definitions: &str, first: &str, second: &str) -> bool {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(&format!("{definitions} (defmethod g 1 {first} first)"))
        .unwrap_or_else(|errors| panic!("{first}: {errors:?}"));
    match engine.load_str(&format!("(defmethod g 2 {second} second)")) {
        Ok(_) => false,
        Err(errors) => {
            let message = errors[0].to_string();
            assert!(message.contains("[GENRCPSR2]"), "{second}: {message}");
            true
        }
    }
}

#[test]
fn queries_are_the_same_method_when_they_differ_only_in_variable_names() {
    for (first, second, same) in [
        ("((?x (> ?x 0)))", "((?y (> ?y 0)))", true),
        ("((?x (> ?x 0)))", "((?x (> ?x 0.0)))", false),
        ("((?x (> ?x 0)))", "((?x (>= ?x 0)))", false),
        ("((?x (eq ?x a)))", "((?x (eq ?x \"a\")))", false),
        ("((?x (> ?y 0)) ?y)", "((?a (> ?b 0)) ?b)", true),
        ("((?x (> ?y 0)) ?y)", "((?y (> ?y 0)) ?x)", false),
        ("((?x ?*a*))", "((?y ?*a*))", true),
        ("((?x ?*a*))", "((?x ?*b*))", false),
        (
            "(($?r (> (length$ $?r) 0)))",
            "(($?q (> (length$ ?q) 0)))",
            true,
        ),
        (
            "((?x (any-factp ((?f item)) (= ?f:n ?x))))",
            "((?y (any-factp ((?g item)) (= ?g:n ?y))))",
            true,
        ),
        (
            "((?x (any-factp ((?f item)) (= ?f:n ?x))))",
            "((?x (any-factp ((?f other)) (= ?f:n ?x))))",
            false,
        ),
        (
            "((?x (progn$ (?i ?*a*) (> ?i ?i-index))))",
            "((?x (progn$ (?j ?*a*) (> ?j ?j-index))))",
            true,
        ),
        (
            "((?x (progn$ (?i ?*a*) (> ?x ?i-index))))",
            "((?x (progn$ (?i ?*a*) (> ?x ?i))))",
            false,
        ),
        (
            "((?x (loop-for-count (?i 1 2) do (loop-for-count (?j 1 2) do (> ?j ?i)))))",
            "((?x (loop-for-count (?j 1 2) do (loop-for-count (?i 1 2) do (> ?i ?j)))))",
            true,
        ),
        (
            "((?x (loop-for-count (?i 1 2) do (loop-for-count (?j 1 2) do (> ?j ?i)))))",
            "((?x (loop-for-count (?j 1 2) do (loop-for-count (?i 1 2) do (> ?j ?i)))))",
            false,
        ),
        (
            "((?x (loop-for-count (?i 1 2) do (> ?x 1))))",
            "((?x (loop-for-count 2 do (> ?x 1))))",
            true,
        ),
        (
            "((?x (switch ?x (case 1 then TRUE) (default FALSE))))",
            "((?y (switch ?y (case 1 then TRUE) (default FALSE))))",
            true,
        ),
        (
            "((?x (switch ?x (case 1 then TRUE) (default FALSE))))",
            "((?x (switch ?x (case 1 then TRUE))))",
            false,
        ),
        (
            "((?x (if (eq ?x 1) then TRUE)))",
            "((?x (if (eq ?x 1) then TRUE else FALSE)))",
            false,
        ),
    ] {
        assert_eq!(is_same_method(first, second), same, "{first} {second}");
    }
}

#[test]
fn queries_are_the_same_method_when_clips_reads_them_as_the_same_expression() {
    for (first, second, same) in [
        (
            "((?x (if (eq ?x 1) then TRUE)))",
            "((?x (if (eq ?x 1) then TRUE else)))",
            false,
        ),
        (
            "((?x (if (eq ?x 1) then TRUE else)))",
            "((?x (if (eq ?x 1) then TRUE else (progn))))",
            true,
        ),
        // CLIPS groups the actions of a branch in a `progn` unless there is one.
        (
            "((?x (if (eq ?x 1) then a b)))",
            "((?x (if (eq ?x 1) then (progn a b))))",
            true,
        ),
        (
            "((?x (if (eq ?x 1) then a)))",
            "((?x (if (eq ?x 1) then (progn a))))",
            false,
        ),
        (
            "((?x (while FALSE do a)))",
            "((?x (while FALSE do (progn a))))",
            false,
        ),
        ("((?x (big ?x)))", "((?x (MAIN::big ?x)))", true),
        ("((?x (MAIN::pick ?x)))", "((?x (pick ?x)))", true),
        ("((?x (big ?x)))", "((?x (MAIN::pick ?x)))", false),
    ] {
        assert_eq!(is_same_method(first, second), same, "{first} {second}");
    }
}

#[test]
fn a_qualified_call_in_a_query_is_the_unqualified_one_if_both_reach_the_same_callable() {
    let definitions = "(defmodule A (export deffunction big own))
                       (deffunction big (?x) (> ?x 5))
                       (deffunction own (?x) TRUE)
                       (defmodule B (import A deffunction big))
                       (deffunction own (?x) TRUE)";
    for (first, second, same) in [
        ("((?x (big ?x)))", "((?x (A::big ?x)))", true),
        ("((?x (B::own ?x)))", "((?x (own ?x)))", true),
        ("((?x (own ?x)))", "((?x (A::own ?x)))", false),
        ("((?x (A::own ?x)))", "((?x (B::own ?x)))", false),
    ] {
        assert_eq!(
            is_same_method_after(definitions, first, second),
            same,
            "{first} {second}"
        );
    }
}

/// The relation and the slots of a fact look like calls in the source. A slot
/// can have the name of a function, or a name with colons.
#[test]
fn the_slots_of_a_fact_in_a_query_are_no_calls() {
    let definitions = "(deftemplate item (slot foo) (slot MAIN::foo))
                       (deffunction foo (?x) ?x)";
    for (first, second, same) in [
        ("(item (foo ?x))", "(item (foo ?x))", true),
        ("(item (foo ?x))", "(item (MAIN::foo ?x))", false),
        ("(item (foo (foo ?x)))", "(item (foo (MAIN::foo ?x)))", true),
        // In an ordered fact the same syntax is a call.
        ("(row (foo ?x))", "(row (MAIN::foo ?x))", true),
        ("(row (foo ?x))", "(foo (foo ?x))", false),
    ] {
        for effect in ["(assert @)", "(progn (assert @))"] {
            let query = |fact| format!("((?x {}))", effect.replace('@', fact));
            assert_eq!(
                is_same_method_after(definitions, &query(first), &query(second)),
                same,
                "{effect} {first} {second}"
            );
        }
    }
    for (first, second, same) in [
        ("(foo 1)", "(MAIN::foo 1)", false),
        ("(foo (foo 1))", "(foo (MAIN::foo 1))", true),
    ] {
        let query = |slot| format!("((?x (modify (MAIN::foo ?x) {slot})))");
        assert_eq!(
            is_same_method_after(definitions, &query(first), &query(second)),
            same,
            "{first} {second}"
        );
    }
}
