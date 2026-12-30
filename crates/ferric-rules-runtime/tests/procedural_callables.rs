//! Callable load validation supports forward declarations without publishing bad bodies.

use ferric_rules_core::Value;
use ferric_rules_runtime::evaluator::EvalError;
use ferric_rules_runtime::{ActionError, Engine, EngineConfig, EvalStrError, HaltReason, RunLimit};

fn run_output(engine: &mut Engine, action: &str) -> String {
    engine
        .load_str(&format!("(defrule exercise => {action})"))
        .unwrap();
    let module = engine.current_module().to_string();
    engine.reset().unwrap();
    engine.set_focus(&module).unwrap();
    let result = engine.run(RunLimit::Count(10)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert_eq!(result.rules_fired, 1);
    assert!(engine.action_diagnostics().is_empty());
    engine.get_output("t").unwrap_or_default().to_string()
}

#[test]
fn direct_and_dynamic_recursion_keep_their_own_parameter_values() {
    let mut config = EngineConfig::utf8();
    config.max_call_depth = 4;
    let mut engine = Engine::new(config);
    engine
        .load_str(
            "(deffunction descend (?n $?tail)
            (bind ?saved ?n)
            (bind ?n 99)
            (bind ?n)
            (if (= ?n 0) then (return (length$ ?tail)))
            (+ (descend (- ?n 1) ?tail ?saved) ?n))",
        )
        .unwrap();
    let mut diagnostics = Vec::new();
    for target in ["descend", "funcall descend"] {
        let call = |n| format!("({target} {n} (create$ 8 9))");
        assert!(matches!(engine.eval_str(&call(3)), Ok(Value::Integer(11))));
        let failure = engine.eval_str(&call(4)).unwrap_err();
        assert!(matches!(
            failure,
            EvalStrError::Evaluation(EvalError::RecursionLimit { depth: 4, .. })
        ));
        diagnostics.push(failure.to_string());
        assert!(matches!(engine.eval_str(&call(0)), Ok(Value::Integer(2))));
    }
    assert_eq!(diagnostics[0], diagnostics[1]);
}

#[test]
fn parameter_order_belongs_to_the_definition_even_after_clear() {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str(
            "(deffunction delta (?left ?right) (- ?left ?right))
             (defmodule OTHER)
             (deffunction delta (?right ?left) (- ?left ?right))",
        )
        .unwrap();
    engine.eval_str("(set-current-module MAIN)").unwrap();
    assert!(matches!(
        engine.eval_str("(delta 5 3)"),
        Ok(Value::Integer(2))
    ));
    engine.eval_str("(set-current-module OTHER)").unwrap();
    assert!(matches!(
        engine.eval_str("(funcall delta 5 3)"),
        Ok(Value::Integer(-2))
    ));
    engine.clear();
    engine
        .load_str("(deffunction delta (?other ?z ?a ?b ?c) (- ?c ?other))")
        .unwrap();
    assert!(matches!(
        engine.eval_str("(delta 8 7 6 5 4)"),
        Ok(Value::Integer(-4))
    ));
}

#[test]
fn functions_and_methods_call_each_other_once_declared() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            r"
            (deffunction twice (?x))
            (deffunction odd (?n))
            (deffunction top (?x) (twice ?x))
            (deffunction even (?n) (if (= ?n 0) then TRUE else (odd (- ?n 1))))
            (deffunction odd (?n) (if (= ?n 0) then FALSE else (even (- ?n 1))))
            (defmethod later ((?x INTEGER)) (twice ?x))
            (deffunction twice (?x) (+ ?x ?x))
            ",
        )
        .unwrap();
    assert_eq!(
        run_output(
            &mut engine,
            r#"(printout t (top 3) " " (even 4) " " (odd 4) " " (later 5) crlf)"#,
        ),
        "6 TRUE FALSE 10\n"
    );
}

#[test]
fn nested_and_qualified_unknown_calls_reject_functions_and_methods() {
    for expression in [
        "(+ (missing ?x) 1)",
        "(MAIN::missing ?x)",
        "(UNKNOWN::f ?x)",
    ] {
        for definition in [
            format!("(deffunction rejected (?x) {expression})"),
            format!("(defmethod rejected ((?x INTEGER)) {expression})"),
        ] {
            let mut engine = Engine::new(EngineConfig::default());
            let errors = engine.load_str(&definition).expect_err(&definition);
            assert!(
                errors
                    .iter()
                    .any(|error| error.to_string().contains("[EXPRNPSR3]")),
                "{definition}: {errors:?}"
            );
            assert!(engine.load_str("(defrule probe => (rejected 1))").is_err());
        }
    }
}

#[test]
fn invalid_new_callable_invalidates_its_callers_without_removing_valid_definitions() {
    let mut engine = Engine::new(EngineConfig::default());
    assert!(engine
        .load_str(
            r"
            (deffunction third () (missing))
            (deffunction second () (third))
            (deffunction first () (second))
            (deffunction independent () 7)
            "
        )
        .is_err());
    for name in ["first", "second", "third"] {
        assert!(
            engine
                .load_str(&format!("(defrule probe-{name} => ({name}))"))
                .is_err(),
            "invalid callable {name} remained registered"
        );
    }
    assert_eq!(
        run_output(&mut engine, "(printout t (independent) crlf)"),
        "7\n"
    );
}

#[test]
fn rule_calling_a_function_rejected_in_the_same_source_is_rejected() {
    let mut engine = Engine::new(EngineConfig::default());
    let errors = engine
        .load_str(
            r"
            (deffunction f (?x) (+ (nosuch ?x) 1))
            (defrule r => (printout t (f 1) crlf))
            ",
        )
        .expect_err("invalid function and its caller should be rejected");
    let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
    for name in ["nosuch", "f"] {
        let expected = format!("[EXPRNPSR3] Missing function declaration for {name} ");
        assert!(
            messages.iter().any(|message| message.contains(&expected)),
            "{name}: {messages:?}"
        );
    }
    assert!(engine.rules().is_empty(), "{:?}", engine.rules());
}

#[test]
fn rejected_method_does_not_change_existing_dispatch() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str("(defmethod kind ((?x INTEGER)) 7)")
        .unwrap();
    assert!(engine
        .load_str("(defmethod kind ((?x SYMBOL)) (missing ?x))")
        .is_err());
    assert_eq!(run_output(&mut engine, "(printout t (kind 3) crlf)"), "7\n");

    engine.load_str("(defrule exercise => (kind a))").unwrap();
    engine.reset().unwrap();
    let result = engine.run(RunLimit::Count(10)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
    assert!(matches!(
        engine.action_diagnostics(),
        [ActionError::Evaluator(EvalError::NoApplicableMethod { name, .. })] if name == "kind"
    ));
}

#[test]
fn unknown_calls_in_method_restriction_queries_are_rejected() {
    let mut engine = Engine::new(EngineConfig::default());
    let errors = engine
        .load_str("(defmethod rejected ((?x SYMBOL (missing ?x))) TRUE)")
        .expect_err("query callable must be validated");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("[EXPRNPSR3]")),
        "{errors:?}"
    );
    assert!(engine.load_str("(defrule probe => (rejected a))").is_err());
}

#[test]
fn method_queries_validate_free_variables_including_nested_fact_queries() {
    for query in [
        "(> ?missing 0)",
        "(any-factp ((?f item)) (= ?missing 1))",
        "(any-factp ((?f item)) (= ?unknown:n 1))",
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        let source = format!(
            "(deftemplate item (slot n))
             (defmethod rejected ((?x INTEGER {query})) TRUE)"
        );
        let errors = engine.load_str(&source).expect_err(query);
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains("PRCCODE3")),
            "{query}: {errors:?}"
        );
    }
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str("(defmethod later ((?x SYMBOL (eq ?y allowed)) ?y) ?x)")
        .unwrap();
    assert_eq!(
        run_output(&mut engine, "(printout t (later valid allowed) crlf)"),
        "valid\n"
    );
}

#[test]
fn method_query_templates_must_exist_at_the_definition_site() {
    let mut engine = Engine::new(EngineConfig::default());
    let errors = engine
        .load_str(
            "(defmethod rejected ((?x INTEGER (any-factp ((?f item)) (= ?f:n 1)))) TRUE)
         (deftemplate item (slot n))",
        )
        .expect_err("a later template cannot repair the method's query");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("item")),
        "{errors:?}"
    );
    assert!(engine.load_str("(defrule probe => (rejected 1))").is_err());
}

#[test]
fn unqualified_callable_names_require_module_visibility() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(defmodule A (export ?ALL))
         (deffunction visible () 1)
         (defmodule B)",
        )
        .unwrap();
    let errors = engine
        .load_str("(deffunction rejected () (visible))")
        .unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("EXPRNPSR3")),
        "{errors:?}"
    );
    engine
        .load_str("(deffunction qualified () (A::visible))")
        .unwrap();
    engine
        .load_str(
            "(defmodule C (import A ?ALL))
         (deffunction imported () (visible))",
        )
        .unwrap();
    assert_eq!(
        run_output(&mut engine, "(printout t (imported) crlf)"),
        "1\n"
    );
}

#[test]
fn query_callers_resolve_the_recovered_callable_kind() {
    for (definitions, kind) in [
        (
            "(deffunction predicate () (missing)) (defmethod predicate () TRUE)",
            "defgeneric",
        ),
        (
            "(defmethod predicate () (missing)) (deffunction predicate () TRUE)",
            "deffunction",
        ),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        let source = format!(
            "(defmodule A (export ?ALL)) {definitions}
             (defmodule B (import A {kind} ?ALL))
             (deftemplate item (slot n))
             (deffacts seed (item (n 1)))
             (deffunction caller () (any-factp ((?f item)) (predicate)))
             (defmethod method-caller ((?n INTEGER (any-factp ((?f item)) (predicate)))) ?n)"
        );
        assert!(engine.load_str(&source).is_err());
        assert_eq!(
            run_output(
                &mut engine,
                r#"(printout t (caller) " " (method-caller 7) crlf)"#
            ),
            "TRUE 7\n",
            "{kind}"
        );
    }
}

#[test]
fn query_caller_survives_after_an_invalid_import_stops_being_ambiguous() {
    let mut engine = Engine::new(EngineConfig::default());
    assert!(engine
        .load_str(
            "(defmodule A (export ?ALL))
         (deffunction predicate () TRUE)
         (defmodule B (export ?ALL))
         (deffunction predicate () (missing))
         (defmodule C (import A ?ALL) (import B ?ALL))
         (deftemplate item (slot n))
         (deffacts seed (item (n 1)))
         (deffunction caller () (any-factp ((?f item)) (predicate)))"
        )
        .is_err());
    assert_eq!(
        run_output(&mut engine, "(printout t (caller) crlf)"),
        "TRUE\n"
    );
}

#[test]
fn fact_and_slot_heads_do_not_create_callable_recovery_cycles() {
    for data_action in [
        "(assert (caller 1))",
        "(assert (item (caller 1)))",
        "(modify 1 (caller 1))",
        "(duplicate 1 (caller 1))",
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        let source = format!(
            "(defmodule C (export ?ALL))
             (defmodule B (export ?ALL))
             (defmodule A (import B deffunction ?ALL) (export ?ALL))
             (defmodule C (export ?ALL))
             (defmethod h () TRUE)
             (deffunction h () TRUE)
             (defmodule B (import C deffunction ?ALL) (import A deffunction ?ALL) (export ?ALL))
             (deftemplate item (slot caller))
             (defmethod g () {data_action} (h))
             (deffunction g () TRUE)
             (defmodule A (import B deffunction ?ALL) (export ?ALL))
             (deffunction caller () (g))"
        );
        assert!(engine.load_str(&source).is_err());
        assert_eq!(
            run_output(&mut engine, "(printout t (caller) crlf)"),
            "TRUE\n",
            "{data_action}"
        );
    }
}

#[test]
fn cyclic_method_precedence_follows_definition_order() {
    // A outranks B by type, B outranks C by type, and C outranks A because a
    // wildcard slot loses to a method without one. CLIPS 6.30 inserts each
    // method before the first one it outranks.
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            r"
            (defmethod g (($?x INTEGER)) A)
            (defmethod g ((?x NUMBER) $?y) B)
            (defmethod g (?x) C)
            (defmethod h (?x) C)
            (defmethod h (($?x INTEGER)) A)
            (defmethod h ((?x NUMBER) $?y) B)
            ",
        )
        .unwrap();
    assert_eq!(
        run_output(&mut engine, r#"(printout t (g 1) " " (h 1) crlf)"#),
        "C B\n"
    );
}

#[test]
fn many_cyclic_methods_dispatch_without_a_total_order() {
    // More than twenty applicable methods whose precedence relation has
    // cycles; sorting them by that relation can panic.
    let methods = [
        "(($?x INTEGER LEXEME))",
        "(($?x NUMBER LEXEME))",
        "((?x INTEGER FLOAT SYMBOL) $?y)",
        "($?x)",
        "(($?x INTEGER STRING))",
        "(?x)",
        "((?x NUMBER) $?y)",
        "(($?x INTEGER SYMBOL))",
        "((?x NUMBER))",
        "((?x NUMBER LEXEME) $?y)",
        "((?x INTEGER SYMBOL) $?y)",
        "((?x INTEGER STRING) $?y)",
        "((?x NUMBER SYMBOL) $?y)",
        "(($?x INTEGER FLOAT SYMBOL))",
        "((?x INTEGER))",
        "(($?x INTEGER))",
        "((?x INTEGER) $?y)",
        "(($?x NUMBER SYMBOL))",
        "((?x INTEGER LEXEME) $?y)",
        "(($?x NUMBER))",
        "(?x $?y)",
    ];
    let source = methods
        .iter()
        .enumerate()
        .map(|(label, parameters)| format!("(defmethod g {parameters} {label})"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut engine = Engine::new(EngineConfig::default());
    engine.load_str(&source).unwrap();
    assert_eq!(run_output(&mut engine, "(printout t (g 1) crlf)"), "14\n");
}

#[test]
fn callable_body_diagnostics_name_their_construct() {
    for (definition, label) in [
        (
            "(deffunction has-one () (missing))",
            "in deffunction `has-one`",
        ),
        (
            "(defmethod picks ((?x INTEGER)) (missing))",
            "in defmethod `picks`",
        ),
        (
            "(defmethod picks ((?x INTEGER (missing ?x))) ?x)",
            "in defmethod `picks`",
        ),
        (
            "(defmethod picks ((?x INTEGER (> ?unbound 0))) ?x)",
            "Undefined variable unbound referenced in method of `picks`",
        ),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        let errors = engine.load_str(definition).expect_err(definition);
        let messages: Vec<_> = errors.iter().map(ToString::to_string).collect();
        assert!(
            messages.iter().any(|message| message.contains(label)),
            "{definition}: {messages:?}"
        );
        assert!(
            messages.iter().all(|message| !message.contains("rule `")),
            "{definition}: {messages:?}"
        );
    }
}

/// CLIPS 6.30 names the function that the source calls, wherever the loop is.
#[test]
fn a_loop_over_a_single_value_is_reported_by_the_name_it_was_written_with() {
    for (name, call) in [
        ("foreach", "(foreach ?x ?*one* (printout t ?x))"),
        ("progn$", "(progn$ (?x ?*one*) (printout t ?x))"),
        ("progn$", "(progn$ ?*one* (printout t one))"),
    ] {
        for source in [
            format!("(defrule r => {call})"),
            format!("(defrule r => (if TRUE then {call}))"),
            format!("(defrule r => (while TRUE do (switch 1 (case 1 then {call}))))"),
            format!("(defrule r => (printout t (create$ {call})))"),
            format!("(deffunction f () {call}) (defrule r => (f))"),
            format!("(deffunction f () (if TRUE then {call})) (defrule r => (printout t (f)))"),
            format!("(defmethod f () {call}) (defrule r => (f))"),
        ] {
            let mut engine =
                Engine::with_rules(&format!("(defglobal ?*one* = 1) {source}")).unwrap();
            let result = engine.run(RunLimit::Unlimited).unwrap();
            assert_eq!(result.halt_reason, HaltReason::ActionError, "{source}");
            let error = engine.action_diagnostics()[0].to_string();
            assert!(
                error.contains(&format!("type error in `{name}`: expected MULTIFIELD")),
                "{source}: {error}"
            );
        }
        // So does the check at load.
        let source = format!("(defrule r => {})", call.replace("?*one*", "(+ 1 2)"));
        let Err(error) = Engine::with_rules(&source) else {
            panic!("{source} loaded");
        };
        assert!(
            error
                .to_string()
                .contains(&format!("appropriate syntax for {name}, which")),
            "{error}"
        );
    }
}
