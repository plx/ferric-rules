//! Integration tests for the standard library and module system:
//! - Module-qualified `MODULE::name` resolution
//! - Cross-module function/global visibility
//! - `deffunction`/`defgeneric` conflict diagnostics
//! - Generic specificity ranking and `call-next-method`
//! - Predicate/math/type builtins
//! - String/symbol builtins
//! - Multifield builtins
//! - I/O and environment functions
//! - Agenda/focus query functions

use crate::test_helpers::*;

// ===========================================================================
// Language fixture regression checks: each fixture loads, runs, and leaves
// the engine consistent.
// ===========================================================================

#[test]
fn phase3_fixtures_remain_green() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase3_deffunction.clp");
    run_to_completion(&mut engine);
    assert_engine_consistent(&engine);
}

#[test]
fn phase3_defgeneric_fixture_remains_green() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase3_defgeneric.clp");
    run_to_completion(&mut engine);
    assert_engine_consistent(&engine);
}

#[test]
fn phase3_defglobal_fixture_remains_green() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase3_defglobal.clp");
    run_to_completion(&mut engine);
    assert_engine_consistent(&engine);
}

#[test]
fn phase3_defmodule_fixture_remains_green() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase3_defmodule.clp");
    run_to_completion(&mut engine);
    assert_engine_consistent(&engine);
}

#[test]
fn phase3_expression_eval_fixture_remains_green() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase3_expression_eval.clp");
    run_to_completion(&mut engine);
    assert_engine_consistent(&engine);
}

// ===========================================================================
// Module-qualified name resolution
// ===========================================================================

#[test]
fn qualified_name_parses_through_lexer() {
    // Verify that MODULE::name is lexed as a single symbol token.
    let result =
        ferric_rules_parser::parse_sexprs("(SENSOR::reading)", ferric_rules_parser::FileId(0));
    assert!(result.errors.is_empty());
    let items = result.exprs[0].as_list().unwrap();
    assert_eq!(items[0].as_symbol(), Some("SENSOR::reading"));
}

#[test]
fn qualified_name_in_function_call_position() {
    // Verify that MODULE::func appears as function name in stage2 interpretation.
    let result = ferric_rules_parser::parse_sexprs(
        "(defrule test (go) => (MATH::add 1 2))",
        ferric_rules_parser::FileId(0),
    );
    assert!(result.errors.is_empty());
    let config = ferric_rules_parser::InterpreterConfig::default();
    let interp = ferric_rules_parser::interpret_constructs(&result.exprs, &config);
    // Should parse without errors (the function call name is just a string).
    assert!(
        interp.errors.is_empty(),
        "interpretation errors: {:?}",
        interp.errors
    );
}

#[test]
fn qualified_name_utility_splits_correctly() {
    use crate::qualified_name::{parse_qualified_name, QualifiedName};

    let q = parse_qualified_name("SENSOR::reading").unwrap();
    assert!(
        matches!(q, QualifiedName::Qualified { ref module, ref name }
        if module == "SENSOR" && name == "reading")
    );

    let u = parse_qualified_name("plain-name").unwrap();
    assert!(matches!(u, QualifiedName::Unqualified(ref name) if name == "plain-name"));
}

#[test]
fn malformed_qualified_name_diagnostics() {
    use crate::qualified_name::parse_qualified_name;

    // Empty module
    assert!(parse_qualified_name("::reading").is_err());
    // Empty name
    assert!(parse_qualified_name("SENSOR::").is_err());
    // Multiple separators
    assert!(parse_qualified_name("A::B::C").is_err());
}

// ---------------------------------------------------------------------------
// Module-qualified callable and global lookup diagnostics
// ---------------------------------------------------------------------------

#[test]
fn qualified_function_call_resolves() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule MATH (export deffunction ?ALL))
(deffunction add (?x ?y) (+ ?x ?y))

(defmodule MAIN (import MATH deffunction ?ALL))
(defrule test-call (go) => (printout t (MATH::add 3 4) crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "7");
}

#[test]
fn qualified_function_call_unknown_module() {
    let mut engine = new_utf8_engine();
    let source = r"
(defrule test-call (go) => (printout t (NONEXISTENT::add 3 4) crlf))
(deffacts startup (go))
";
    let errors = engine
        .load_str(source)
        .expect_err("unknown qualified call must fail at load");
    assert!(
        errors.iter().any(|error| {
            let message = error.to_string();
            message.contains("EXPRNPSR3") && message.contains("NONEXISTENT::add")
        }),
        "{errors:?}"
    );
    engine.reset().unwrap();
    assert_eq!(
        engine
            .run(crate::execution::RunLimit::Unlimited)
            .unwrap()
            .rules_fired,
        0
    );
}

#[test]
fn action_error_stops_current_rhs_and_run_without_discarding_later_activations() {
    let temp = tempfile::NamedTempFile::new().expect("tempfile");
    let path = temp.path().to_string_lossy().replace('\\', "\\\\");
    let source = format!(
        r#"
(deftemplate item (slot id) (slot state))
(deffacts startup
    (trigger)
    (retractable)
    (item (id 1) (state original)))

(deffunction callback-sentinel ()
    (printout t "callback-after|" crlf)
    TRUE)

(defrule failing
    (declare (salience 10))
    (trigger)
    ?retractable <- (retractable)
    ?modifiable <- (item (id 1) (state original))
    =>
    (printout t "before-error|" crlf)
    (/ 1 0)
    (assert (assert-after))
    (retract ?retractable)
    (modify ?modifiable (state modified))
    (printout t "print-after|" crlf)
    (printout stderr "router-after|" crlf)
    (callback-sentinel)
    (save-facts "{path}"))

(defrule later
    (declare (salience 0))
    (trigger)
    =>
    (printout t "later-activation|" crlf)
    (assert (later-ran)))
"#
    );

    let mut engine = new_utf8_engine();
    load_ok(&mut engine, &source);
    engine.reset().expect("reset");

    let first = engine.run(crate::RunLimit::Unlimited).expect("first run");
    assert_eq!(first.rules_fired, 1);
    assert_eq!(first.halt_reason, crate::HaltReason::ActionError);
    assert_eq!(engine.get_output("t").unwrap_or(""), "before-error|\n");
    assert_eq!(engine.get_output("stderr").unwrap_or(""), "");
    assert_no_fact_with_relation(&engine, "assert-after");
    assert_has_fact_with_relation(&engine, "retractable");
    assert_no_fact_with_relation(&engine, "later-ran");
    let item_facts = find_template_facts(&engine, "item");
    assert_eq!(item_facts.len(), 1);
    let state = item_facts[0]
        .iter()
        .find(|(slot, _)| slot == "state")
        .map(|(_, value)| value)
        .expect("item state slot");
    let crate::Value::Symbol(state) = state else {
        panic!("expected item state to be a symbol, got {state:?}");
    };
    assert_eq!(engine.resolve_core_symbol(*state), Some("original"));
    assert_eq!(
        std::fs::metadata(temp.path())
            .expect("tempfile metadata")
            .len(),
        0,
        "save-facts after the error must not run"
    );
    assert!(matches!(
        engine.action_diagnostics(),
        [crate::ActionError::Evaluator(
            crate::evaluator::EvalError::DivisionByZero { .. }
        )]
    ));
    assert!(!engine.is_halted());
    assert_eq!(engine.agenda_len(), 1);

    let second = engine.run(crate::RunLimit::Unlimited).expect("second run");
    assert_eq!(second.rules_fired, 1);
    assert_eq!(second.halt_reason, crate::HaltReason::AgendaEmpty);
    assert_eq!(
        engine.get_output("t").unwrap_or(""),
        "before-error|\nlater-activation|\n"
    );
    assert_has_fact_with_relation(&engine, "later-ran");
    assert!(
        engine.action_diagnostics().is_empty(),
        "a fresh run should clear the prior action diagnostic"
    );

    engine.reset().expect("reset after action error");
    let after_reset = engine
        .run(crate::RunLimit::Unlimited)
        .expect("run after reset");
    assert_eq!(after_reset.rules_fired, 1);
    assert_eq!(after_reset.halt_reason, crate::HaltReason::ActionError);
    assert_eq!(engine.get_output("t").unwrap_or(""), "before-error|\n");
    assert_eq!(engine.agenda_len(), 1);
    assert!(matches!(
        engine.action_diagnostics(),
        [crate::ActionError::Evaluator(
            crate::evaluator::EvalError::DivisionByZero { .. }
        )]
    ));
}

#[test]
fn action_error_preserves_arity_type_and_domain_diagnostics() {
    for (label, failing_expression) in [
        ("arity", r#"(funcall str-length "a" "b")"#),
        ("type", "(funcall + 1 not-a-number)"),
        ("domain", "(/ 1 0)"),
    ] {
        let source = format!(
            r"
(defrule failing
    =>
    {failing_expression}
    (assert (sentinel-after-{label})))
"
        );
        let mut engine = new_utf8_engine();
        load_ok(&mut engine, &source);
        engine.reset().expect("reset");

        let result = engine.run(crate::RunLimit::Unlimited).expect("run");
        assert_eq!(result.rules_fired, 1, "{label}");
        assert_eq!(
            result.halt_reason,
            crate::HaltReason::ActionError,
            "{label}"
        );
        assert_no_fact_with_relation(&engine, &format!("sentinel-after-{label}"));

        let [crate::ActionError::Evaluator(diagnostic)] = engine.action_diagnostics() else {
            panic!(
                "{label}: expected one evaluator diagnostic, got {:?}",
                engine.action_diagnostics()
            );
        };
        match label {
            "arity" => assert!(
                matches!(
                    diagnostic,
                    crate::evaluator::EvalError::ArityMismatch { .. }
                ),
                "got {diagnostic:?}"
            ),
            "type" => assert!(
                matches!(diagnostic, crate::evaluator::EvalError::TypeError { .. }),
                "got {diagnostic:?}"
            ),
            "domain" => assert!(
                matches!(
                    diagnostic,
                    crate::evaluator::EvalError::DivisionByZero { .. }
                ),
                "got {diagnostic:?}"
            ),
            _ => unreachable!(),
        }
    }
}

#[test]
fn action_error_step_processes_only_the_failing_activation() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule failing
    (declare (salience 10))
    =>
    (/ 1 0)
    (assert (failing-sentinel)))
(defrule later
    =>
    (assert (later-ran)))
",
    );
    engine.reset().expect("reset");

    let first = engine
        .step()
        .expect("first step")
        .expect("first activation");
    assert_eq!(engine.rule_name(first.rule_id), Some("failing"));
    assert_no_fact_with_relation(&engine, "failing-sentinel");
    assert_no_fact_with_relation(&engine, "later-ran");
    assert_eq!(engine.agenda_len(), 1);
    assert!(matches!(
        engine.action_diagnostics(),
        [crate::ActionError::Evaluator(
            crate::evaluator::EvalError::DivisionByZero { .. }
        )]
    ));

    let second = engine
        .step()
        .expect("second step")
        .expect("second activation");
    assert_eq!(engine.rule_name(second.rule_id), Some("later"));
    assert_has_fact_with_relation(&engine, "later-ran");
    assert!(engine.action_diagnostics().is_empty());
}

#[test]
fn qualified_function_call_wrong_module() {
    // Function exists in MATH but qualified as MAIN::add — should fail.
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule MATH (export deffunction ?ALL))
(deffunction add (?x ?y) (+ ?x ?y))

(defmodule MAIN (import MATH deffunction ?ALL))
(defrule test-call (go) => (printout t (MAIN::add 3 4) crlf))
(deffacts startup (go))
";
    let errors = engine
        .load_str(source)
        .expect_err("unknown qualified call must fail at load");
    assert!(
        errors.iter().any(|error| {
            let message = error.to_string();
            message.contains("EXPRNPSR3") && message.contains("MAIN::add")
        }),
        "{errors:?}"
    );
    engine.reset().unwrap();
    assert_eq!(
        engine
            .run(crate::execution::RunLimit::Unlimited)
            .unwrap()
            .rules_fired,
        0
    );
}

#[test]
fn qualified_function_not_visible() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule MATH (export ?NONE))
(deffunction add (?x ?y) (+ ?x ?y))

(defmodule MAIN)
(defrule test-call (go) => (printout t (MATH::add 3 4) crlf))
(deffacts startup (go))
";
    let errors = engine.load_str(source).unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    let error = errors[0].to_string();
    assert!(
        error.contains("[EXPRNPSR3] Missing function declaration for MATH::add"),
        "{error}"
    );
    assert!(engine.rules().is_empty());
}

#[test]
fn qualified_generic_call_resolves() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule MATH (export defgeneric ?ALL))
(defgeneric display-value)
(defmethod display-value ((?x INTEGER)) (+ ?x 100))

(defmodule MAIN (import MATH defgeneric ?ALL))
(defrule test-call (go) => (printout t (MATH::display-value 5) crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "105");
}

#[test]
fn no_silent_fallback_to_builtin() {
    // MAIN::+ should NOT resolve to the builtin + function.
    let mut engine = new_utf8_engine();
    let source = r"
(defrule test-call (go) => (printout t (MAIN::+ 3 4) crlf))
(deffacts startup (go))
";
    let errors = engine
        .load_str(source)
        .expect_err("unknown qualified call must fail at load");
    assert!(
        errors.iter().any(|error| {
            let message = error.to_string();
            message.contains("EXPRNPSR3") && message.contains("MAIN::+")
        }),
        "{errors:?}"
    );
    engine.reset().unwrap();
    assert_eq!(
        engine
            .run(crate::execution::RunLimit::Unlimited)
            .unwrap()
            .rules_fired,
        0
    );
}

#[test]
fn qualified_global_reference_resolves() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule CONFIG (export defglobal ?ALL))
(defglobal ?*threshold* = 100)

(defmodule MAIN (import CONFIG defglobal ?ALL))
(defrule test-global (go) => (printout t ?*CONFIG::threshold* crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "100");
}

#[test]
fn qualified_global_reference_not_visible() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule CONFIG (export ?NONE))
(defglobal ?*threshold* = 100)

(defmodule MAIN)
(defrule test-global (go) => (printout t ?*CONFIG::threshold* crlf))
(deffacts startup (go))
";
    let errors = load_err(&mut engine, source);
    assert!(
        matches!(&errors[..], [error] if error.to_string().contains("[GLOBLPSR1]")),
        "{errors:?}"
    );
}

#[test]
fn deffacts_can_resolve_global_values() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defglobal ?*x* = 3 ?*y* = (create$ a b c))
(deffacts info
  (fact-1 ?*x*)
  (fact-2 ?*y*))
(defrule probe
  (fact-1 ?x)
  (fact-2 $?y)
  =>
  (printout t ?x "|" ?y crlf))
"#;
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.contains("3|(a b c)"),
        "expected resolved deffacts global output, got: {output}"
    );
    assert!(
        engine.action_diagnostics().is_empty(),
        "unexpected diagnostics: {:?}",
        engine.action_diagnostics()
    );
}

#[test]
fn rhs_bind_can_rebind_local_variable() {
    let mut engine = new_utf8_engine();
    let source = r"
(deffacts test
  (go))
(defrule ok
  (go)
  =>
  (bind ?one 1)
  (bind ?one (+ ?one 2))
  (printout t ?one crlf))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.contains('3'),
        "expected local bind-rebind output, got: {output}"
    );
    assert!(
        engine.action_diagnostics().is_empty(),
        "unexpected diagnostics: {:?}",
        engine.action_diagnostics()
    );
}

#[test]
fn rhs_integer_expressions_keep_wrapping_and_local_shadowing() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"(deffacts seed (number 7))
           (defrule compute (number ?x) =>
               (bind ?y 9223372036854775807)
               (bind ?y (+ ?y 1))
               (bind ?z (- ?y 1))
               (bind ?x (* ?x 2))
               (bind ?total (+ ?x (* ?x 3)))
               (printout t ?y "|" ?z "|" ?total))"#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    assert_eq!(
        engine.get_output("t"),
        Some("-9223372036854775808|9223372036854775807|56")
    );
}

#[test]
fn rhs_integer_fallback_keeps_float_and_nested_effects() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"(defrule compute =>
               (bind ?n 3)
               (bind ?half (+ ?n 0.5))
               (bind ?next (+ ?n (bind ?n (+ ?n 1))))
               (bind ?sum (+ ?next (+ ?n (* 2 3))))
               (printout t ?half "|" ?n "|" ?next "|" ?sum))"#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    assert_eq!(engine.get_output("t"), Some("3.5|4|7|17"));
}

#[test]
fn repeated_rhs_binds_read_current_values_and_preserve_nested_effects() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (deffacts seed (number 7))
        (defrule step (number ?x) =>
            (bind ?total 0)
            (loop-for-count (?i 1 3)
                (bind ?total (+ ?total (bind ?x (+ ?x ?i))))
                (bind ?saved (assert (step ?i ?x ?total))))
            (bind ?x)
            (printout t ?x crlf ?total crlf))",
    );
    for _ in 0..2 {
        engine.reset().unwrap();
        let run = run_to_completion(&mut engine);
        assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
        assert_eq!(engine.get_output("t"), Some("7\n31\n"));
        assert_eq!(engine.find_facts("step").unwrap().len(), 3);
    }
}

#[test]
fn loop_binds_keep_multifield_aliases_visible() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (deffacts seed (data a b c))
        (defrule count (data $?parts) =>
            (bind ?n 0)
            (loop-for-count 2 (bind ?n (+ ?n (length$ ?parts))))
            (printout t ?n))",
    );
    engine.reset().unwrap();
    let run = run_to_completion(&mut engine);
    assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
    assert_eq!(engine.get_output("t"), Some("6"));
}

#[test]
fn trailing_multivariable_capture_behaves_as_multifield_in_rhs() {
    let mut engine = new_utf8_engine();
    let source = r"
(deffacts test
  (_2 x y z p))
(defrule ok
  (_2 ? $?two)
  =>
  (printout t (subseq$ ?two 1 2) crlf))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.contains("(y z)"),
        "expected subseq$ to see multifield capture, got: {output}"
    );
    assert!(
        engine.action_diagnostics().is_empty(),
        "unexpected diagnostics: {:?}",
        engine.action_diagnostics()
    );
}

#[test]
fn bind_rejects_undeclared_global() {
    let mut engine = new_utf8_engine();
    let source = r"
(defrule test-bind (go) => (bind ?*missing* 1))
(deffacts startup (go))
";
    let errors = load_err(&mut engine, source);
    assert!(
        matches!(&errors[..], [error] if error.to_string().contains("[GLOBLPSR1]")),
        "{errors:?}"
    );
}

#[test]
fn bind_respects_qualified_global_visibility() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule CONFIG (export ?NONE))
(defglobal ?*counter* = 0)

(defmodule MAIN)
(defrule test-bind (go) => (bind ?*CONFIG::counter* 10))
(deffacts startup (go))
";
    let errors = load_err(&mut engine, source);
    assert!(
        matches!(&errors[..], [error] if error.to_string().contains("[GLOBLPSR1]")),
        "{errors:?}"
    );
}

#[test]
fn same_name_functions_can_coexist_across_modules() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defmodule A (export deffunction ?ALL))
(deffunction f () 1)

(defmodule B (export deffunction ?ALL))
(deffunction f () 2)

(defrule MAIN::test-call (go) => (printout t (A::f) " " (B::f) crlf))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "1 2");
}

#[test]
fn importing_one_function_name_from_two_modules_is_rejected() {
    let mut engine = new_utf8_engine();
    let errors = engine
        .load_str(
            "(defmodule A (export deffunction ?ALL)) (deffunction f () 1)
             (defmodule B (export deffunction ?ALL)) (deffunction f () 2)
             (defmodule MAIN (import A deffunction ?ALL) (import B deffunction ?ALL))",
        )
        .unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].to_string().contains(
            "[CSTRCPSR3] Cannot define defmodule MAIN because of an import/export conflict caused by the deffunction f."
        ),
        "{errors:?}"
    );
}

#[test]
fn same_name_globals_can_coexist_across_modules() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defmodule A (export defglobal ?ALL))
(defglobal ?*g* = 1)

(defmodule B (export defglobal ?ALL))
(defglobal ?*g* = 2)

(defmodule MAIN (import A defglobal ?ALL))
(defrule test-global (go) => (printout t ?*A::g* " " ?*g*) (focus B))
(deffacts startup (go))
(defrule B::test-global => (printout t " " ?*g* crlf))
"#;
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "1 1 2");
}

// ===========================================================================
// Cross-module function/global visibility
// ===========================================================================

#[test]
fn same_module_function_always_visible() {
    let mut engine = new_utf8_engine();
    let source = r"
(deffunction double (?x) (* ?x 2))
(defrule test-call (go) => (printout t (double 5) crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "10");
}

#[test]
fn deffunction_body_can_printout_to_router() {
    let mut engine = new_utf8_engine();
    let source = r#"
(deffunction printem (?x ?y)
  (printout t "Passed values: |" ?x "|" ?y "|" crlf))
(defrule test-call (go)
  =>
  (printout t "before" crlf)
  (printem 3 (create$ a b c))
  (printout t "after" crlf))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains("before"), "missing before marker: {output}");
    assert!(
        output.contains("Passed values: |3|(a b c)|"),
        "missing deffunction printout output: {output}"
    );
    assert!(output.contains("after"), "missing after marker: {output}");
}

#[test]
fn cross_module_function_visible_when_exported_and_imported() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule MATH (export deffunction ?ALL))
(deffunction add (?x ?y) (+ ?x ?y))

(defmodule MAIN (import MATH deffunction ?ALL))
(defrule test-call (go) => (printout t (add 3 4) crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "7");
}

#[test]
fn cross_module_function_not_visible_without_export() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule MATH (export ?NONE))
(deffunction add (?x ?y) (+ ?x ?y))

(defmodule MAIN (import MATH ?ALL))
(defrule test-call (go) => (printout t (add 3 4) crlf))
(deffacts startup (go))
";
    let errors = engine.load_str(source).unwrap_err();
    assert!(errors
        .iter()
        .any(|error| error.to_string().contains("does not export")));
    // The rejected MAIN import leaves the prior module context intact.
    assert_eq!(engine.current_module(), "MATH");
    engine.reset().unwrap();
    assert_eq!(
        engine
            .run(crate::execution::RunLimit::Unlimited)
            .unwrap()
            .rules_fired,
        0
    );
    assert_eq!(engine.get_output("t"), None);
}

#[test]
fn cross_module_function_not_visible_without_import() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule MATH (export deffunction ?ALL))
(deffunction add (?x ?y) (+ ?x ?y))

(defmodule MAIN)
(defrule test-call (go) => (printout t (add 3 4) crlf))
(deffacts startup (go))
";
    let errors = engine
        .load_str(source)
        .expect_err("invisible unqualified call must fail at load");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("EXPRNPSR3")),
        "{errors:?}"
    );
    engine.reset().unwrap();
    assert_eq!(
        engine
            .run(crate::execution::RunLimit::Unlimited)
            .unwrap()
            .rules_fired,
        0
    );
}

#[test]
fn same_module_global_always_visible() {
    let mut engine = new_utf8_engine();
    let source = r"
(defglobal ?*count* = 42)
(defrule test-global (go) => (printout t ?*count* crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "42");
}

#[test]
fn cross_module_global_visible_when_exported_and_imported() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule CONFIG (export defglobal ?ALL))
(defglobal ?*threshold* = 100)

(defmodule MAIN (import CONFIG defglobal ?ALL))
(defrule test-global (go) => (printout t ?*threshold* crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "100");
}

#[test]
fn cross_module_global_not_visible_without_export() {
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule CONFIG (export ?NONE))
(defglobal ?*threshold* = 100)

(defmodule MAIN (import CONFIG ?ALL))
(defrule test-global (go) => (printout t ?*threshold* crlf))
(deffacts startup (go))
";
    let errors = engine.load_str(source).unwrap_err();
    assert!(errors
        .iter()
        .any(|error| error.to_string().contains("does not export")));
    // The rejected MAIN import leaves the prior module context intact.
    assert_eq!(engine.current_module(), "CONFIG");
    engine.reset().unwrap();
    assert_eq!(
        engine
            .run(crate::execution::RunLimit::Unlimited)
            .unwrap()
            .rules_fired,
        0
    );
    assert_eq!(engine.get_output("t"), None);
}

#[test]
fn function_body_executes_in_own_module_context() {
    // A function defined in MATH should be able to call another MATH function
    // even when called from MAIN (which doesn't import the helper).
    let mut engine = new_utf8_engine();
    let source = r"
(defmodule MATH (export deffunction add))
(deffunction helper (?x) (* ?x 2))
(deffunction add (?x ?y) (+ (helper ?x) ?y))

(defmodule MAIN (import MATH deffunction add))
(defrule test-call (go) => (printout t (add 3 4) crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    // add(3, 4) = helper(3) + 4 = 6 + 4 = 10
    assert_eq!(output.trim(), "10");
}

// ===========================================================================
// deffunction/defgeneric conflict diagnostics
// ===========================================================================

#[test]
fn conflict_deffunction_then_defgeneric_produces_error() {
    let mut engine = new_utf8_engine();
    assert_load_error_contains(
        &mut engine,
        r"
        (deffunction compute (?x) (+ ?x 1))
        (defgeneric compute)
        ",
        "cannot define defgeneric `compute`",
    );
}

#[test]
fn conflict_defgeneric_then_deffunction_produces_error() {
    let mut engine = new_utf8_engine();
    assert_load_error_contains(
        &mut engine,
        r"
        (defgeneric compute)
        (deffunction compute (?x) (+ ?x 1))
        ",
        "cannot define deffunction `compute`",
    );
}

#[test]
fn conflict_defmethod_autocreate_with_deffunction_produces_error() {
    let mut engine = new_utf8_engine();
    assert_load_error_contains(
        &mut engine,
        r"
        (deffunction process (?x) ?x)
        (defmethod process ((?x INTEGER)) (+ ?x 1))
        ",
        "cannot define defmethod `process`",
    );
}

#[test]
fn no_conflict_separate_names_function_and_generic() {
    let mut engine = new_utf8_engine();
    let source = r"
        (deffunction helper (?x) (+ ?x 1))
        (defgeneric format-value)
        (defmethod format-value ((?x INTEGER)) ?x)
        (defrule test-both
            (data ?v)
            =>
            (printout t (helper ?v) crlf))
    ";
    load_ok(&mut engine, source);
    engine.reset().unwrap();
    load_ok(&mut engine, "(assert (data 5))");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "6");
}

// ===========================================================================
// Generic specificity ranking
// ===========================================================================

#[test]
fn generic_dispatch_prefers_integer_over_number() {
    // Method returning distinct sentinel values; rule prints the result.
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defgeneric classify)
        (defmethod classify ((?x INTEGER)) 1)
        (defmethod classify ((?x NUMBER))  2)
        (defrule test (go) => (printout t (classify 42) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(
        output.trim(),
        "1",
        "INTEGER method should be selected for integer arg"
    );
}

#[test]
fn generic_dispatch_falls_through_to_number_for_float() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defgeneric classify)
        (defmethod classify ((?x INTEGER)) 1)
        (defmethod classify ((?x NUMBER))  2)
        (defrule test (go) => (printout t (classify 3.14) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(
        output.trim(),
        "2",
        "NUMBER method should be selected for float arg"
    );
}

#[test]
fn generic_dispatch_prefers_symbol_over_lexeme() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defgeneric classify)
        (defmethod classify ((?x SYMBOL)) 1)
        (defmethod classify ((?x LEXEME)) 2)
        (defrule test (go) => (printout t (classify hello) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(
        output.trim(),
        "1",
        "SYMBOL method should be selected for symbol arg"
    );
}

#[test]
fn generic_dispatch_unrestricted_is_least_specific() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defgeneric classify)
        (defmethod classify ((?x INTEGER)) 1)
        (defmethod classify (?x)          2)
        (defrule test (go) => (printout t (classify 42) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(
        output.trim(),
        "1",
        "INTEGER method should beat unrestricted method"
    );
}

#[test]
fn generic_dispatch_wildcard_less_specific_than_fixed() {
    // Method with only fixed parameters is more specific than one with a wildcard.
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defgeneric classify)
        (defmethod classify ((?x INTEGER))         1)
        (defmethod classify ((?x INTEGER) $?rest)  2)
        (defrule test (go) => (printout t (classify 42) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(
        output.trim(),
        "1",
        "Fixed-param method should beat variadic method"
    );
}

#[test]
fn generic_dispatch_registration_order_irrelevant() {
    // Register less specific method first, more specific second.
    // Specificity should still pick the more specific one.
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defgeneric classify)
        (defmethod classify ((?x NUMBER))  2)
        (defmethod classify ((?x INTEGER)) 1)
        (defrule test (go) => (printout t (classify 42) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(
        output.trim(),
        "1",
        "INTEGER method should win regardless of registration order"
    );
}

// ===========================================================================
// call-next-method
// ===========================================================================

#[test]
fn call_next_method_chains_to_less_specific() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defgeneric classify)
        (defmethod classify ((?x INTEGER)) (+ 100 (call-next-method)))
        (defmethod classify ((?x NUMBER))  42)
        (defrule test (go) => (printout t (classify 5) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(
        output.trim(),
        "142",
        "INTEGER method should chain to NUMBER method: 100 + 42"
    );
}

#[test]
fn call_next_method_three_level_chain() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defgeneric classify)
        (defmethod classify ((?x INTEGER)) (+ 1000 (call-next-method)))
        (defmethod classify ((?x NUMBER))  (+ 100 (call-next-method)))
        (defmethod classify (?x)          7)
        (defrule test (go) => (printout t (classify 5) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "1107", "Three-level chain: 1000 + 100 + 7");
}

#[test]
fn call_next_method_no_next_method_produces_error() {
    // The only method calls call-next-method but there is no next method.
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defgeneric classify)
        (defmethod classify ((?x INTEGER)) (call-next-method))
        (defrule test (go) => (printout t (classify 5) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    // The rule fires but the action produces a diagnostic (no next method).
    // The printout won't produce output since the call-next-method errors.
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.trim().is_empty() || !output.contains('5'),
        "call-next-method with no next should produce an error, not output"
    );
}

#[test]
fn call_next_method_outside_generic_produces_error() {
    // call-next-method inside a deffunction (not a defmethod) should error.
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (deffunction bad () (call-next-method))
        (defrule test (go) => (printout t (bad) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    // The function call should produce an error diagnostic.
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.trim().is_empty(),
        "call-next-method outside generic should produce error, got: {output}"
    );
}

// ===========================================================================
// Predicate/math/type builtins
// ===========================================================================

#[test]
fn type_predicates_in_rule_rhs() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            =>
            (printout t (integerp 42) " " (floatp 3.14) " " (symbolp hello) " " (stringp "hi") " " (lexemep hello) crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "TRUE TRUE TRUE TRUE TRUE");
}

#[test]
fn type_conversion_integer_and_float() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            =>
            (printout t (integer 3.7) " " (float 42) crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "3 42.0");
}

#[test]
fn evenp_oddp_in_test_ce() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule even-rule (num ?x) (test (evenp ?x))
            => (printout t ?x " is even" crlf))
        (deffacts startup (num 4) (num 7))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.contains("4 is even"),
        "4 should be even, got: {output}"
    );
    assert!(
        !output.contains("7 is even"),
        "7 should not be even, got: {output}"
    );
}

#[test]
fn multifieldp_false_for_non_multifield() {
    // multifieldp returns FALSE for non-multifield values.
    // (The TRUE case is covered with create$ in the multifield tests.)
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (multifieldp 42) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(
        output.trim(),
        "FALSE",
        "multifieldp of integer should be FALSE, got: {output}"
    );
}

#[test]
fn type_conversion_integer_passthrough_and_float_passthrough() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            =>
            (printout t (integer 10) " " (float 2.5) crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "10 2.5");
}

// ===========================================================================
// String/symbol builtins
// ===========================================================================

#[test]
fn str_cat_basic_concatenation() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t (str-cat "hello" " " "world") crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "hello world");
}

#[test]
fn str_cat_mixed_types() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t (str-cat "x=" 42 " y=" 1.5) crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "x=42 y=1.5");
}

#[test]
fn str_cat_empty_string_operand_returns_empty_string() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t "|" (str-cat "") "|" crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "||");
}

#[test]
fn sym_cat_returns_symbol() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t (symbolp (sym-cat "foo" "bar")) crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "TRUE");
}

#[test]
fn sym_cat_content_matches_concatenation() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t (sym-cat "foo" "bar") crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "foobar");
}

#[test]
fn gensym_and_setgen_generate_expected_sequence() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            =>
            (setgen 10)
            (printout t (gensym) " " (gensym*) crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "gen10 gen11");
}

#[test]
fn str_length_of_string() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t (str-length "hello") crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "5");
}

#[test]
fn str_length_of_empty_string_is_zero() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t (str-length "") crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "0");
}

#[test]
fn str_length_counts_utf8_characters() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t (str-length "é") crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "1");
}

#[test]
fn sub_string_extracts_middle() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t (sub-string 2 4 "hello") crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "ell");
}

#[test]
fn sub_string_uses_character_positions_for_utf8() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t (sub-string 2 2 "héllo") crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "é");
}

#[test]
fn sub_string_out_of_range_returns_empty() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t "|" (sub-string 10 20 "hello") "|" crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "||");
}

#[test]
fn sub_string_utf8_out_of_range_returns_empty() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
        (defrule test (go)
            => (printout t "|" (sub-string 2 2 "é") "|" crlf))
        (deffacts startup (go))
    "#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "||");
}

#[test]
fn str_cat_float_always_includes_decimal() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (str-cat 3.0) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "3.0");
}

// ===========================================================================
// Multifield builtins
// ===========================================================================

#[test]
fn create_mf_and_length_pipeline() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (length$ (create$ 10 20 30)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "3");
}

#[test]
fn create_mf_empty_has_length_zero() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (length$ (create$)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "0");
}

#[test]
fn nth_mf_extracts_element() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (nth$ 2 (create$ 10 20 30)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "20");
}

#[test]
fn member_mf_found_prints_position() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (member$ 30 (create$ 10 20 30 40)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "3");
}

#[test]
fn member_mf_not_found_prints_false() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (member$ 99 (create$ 10 20 30)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "FALSE");
}

#[test]
fn subsetp_true_case() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (subsetp (create$ 1 2) (create$ 1 2 3)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "TRUE");
}

#[test]
fn subsetp_false_case() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (subsetp (create$ 1 4) (create$ 1 2 3)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "FALSE");
}

#[test]
fn multifieldp_true_for_create_mf() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (multifieldp (create$ 1 2 3)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "TRUE");
}

#[test]
fn create_mf_flattens_nested_multifield_integration() {
    // (create$ 1 (create$ 2 3) 4) should flatten to length 4.
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (length$ (create$ 1 (create$ 2 3) 4)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "4");
}

#[test]
fn assert_splices_multifield_values_into_ordered_fact() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule produce (go)
            => (assert (vals (create$ a b c))))
        (defrule consume (vals $?x)
            => (printout t ?x crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.contains("(a b c)"),
        "expected spliced multifield assertion output, got: {output:?}"
    );
    assert!(
        !output.contains("((a b c))"),
        "multifield should be spliced, not nested: {output:?}"
    );
}

#[test]
fn implode_mf_returns_space_separated_string() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (implode$ (create$ 1 2 3)) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "1 2 3");
}

#[test]
fn subseq_mf_extracts_expected_slice() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
        (defrule test (go)
            => (printout t (subseq$ (create$ a b c d) 2 3) crlf))
        (deffacts startup (go))
    ",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "(b c)");
}

// ===========================================================================
// I/O and environment functions
// ===========================================================================

#[test]
fn format_basic_string_formatting() {
    let mut engine = new_utf8_engine();
    let output = eval_expr_via_printout(&mut engine, r#"(format nil "hello %s" "world")"#);
    assert_eq!(output.trim(), "hello world");
}

#[test]
fn format_integer_and_float() {
    let mut engine = new_utf8_engine();
    let output = eval_expr_via_printout(&mut engine, r#"(format nil "%d items at %f each" 5 3.5)"#);
    assert_eq!(output.trim(), "5 items at 3.500000 each");
}

#[test]
fn format_newline_and_percent() {
    let mut engine = new_utf8_engine();
    let output = eval_expr_via_printout(&mut engine, r#"(format nil "100%% done%n")"#);
    // trimmed of trailing newline produced by %n
    assert_eq!(output.trim(), "100% done");
}

#[test]
fn read_integer_from_input() {
    let mut engine = new_utf8_engine();
    engine.push_input("42");
    let source = r"
(defrule read-test
    (go)
    =>
    (printout t (read) crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "42");
}

#[test]
fn readline_from_input() {
    let mut engine = new_utf8_engine();
    engine.push_input("hello world");
    let source = r"
(defrule readline-test
    (go)
    =>
    (printout t (readline) crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "hello world");
}

#[test]
fn read_eof_when_no_input() {
    let mut engine = new_utf8_engine();
    let source = r"
(defrule eof-test
    (go)
    =>
    (printout t (read) crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "EOF");
}

#[test]
fn reset_from_rhs_clears_facts() {
    let mut engine = new_utf8_engine();
    let source = r"
(defrule trigger
    (go)
    =>
    (assert (created yes))
    (reset)
    (printout t continued)
    (halt))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_eq!(engine.get_output("t"), Some("continued"));
    // After reset-from-RHS, the (created yes) fact should be gone
    // and (go) should be re-asserted from deffacts.
    let facts: Vec<_> = engine.facts().unwrap().collect();
    let has_created = facts.iter().any(|(_, fact)| {
        if let ferric_rules_core::Fact::Ordered(of) = fact {
            engine.symbol_table.resolve_symbol_str(of.relation.name) == Some("created")
        } else {
            false
        }
    });
    assert!(
        !has_created,
        "reset should have cleared the (created yes) fact"
    );
}

#[test]
fn clear_from_rhs_removes_facts_but_preserves_constructs() {
    let mut engine = new_utf8_engine();
    let source = r"
(defrule do-clear
    (go)
    =>
    (clear)
    (printout t continued))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    // A live evaluation refuses construct removal after clearing the facts.
    assert_eq!(engine.rules().len(), 1);
    assert_eq!(engine.get_output("t"), Some("continued"));
    assert_eq!(engine.facts().unwrap().count(), 0);
    assert_eq!(engine.agenda_len(), 0);
}

#[test]
fn printout_special_symbols_crlf_tab() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defrule print-specials
    (go)
    =>
    (printout t "a" tab "b" crlf "c"))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output, "a\tb\nc");
}

#[test]
fn printout_to_different_channels() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defrule multi-channel
    (go)
    =>
    (printout t "stdout" crlf)
    (printout stderr "error" crlf))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_eq!(engine.get_output("t").unwrap_or(""), "stdout\n");
    assert_eq!(engine.get_output("stderr").unwrap_or(""), "error\n");
}

#[test]
fn printout_mixed_types() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defrule mixed-print
    (go)
    =>
    (printout t "count=" 42 " val=" 3.5 crlf))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output, "count=42 val=3.5\n");
}

/// `println` is not a CLIPS 6.30 function, so a program's own one is called.
#[test]
fn println_works_in_callables_and_expressions_unless_redefined() {
    for (definitions, expected) in [
        ("", "x=1\n2\nx=1\n2\n"),
        ("(deffunction println (?a ?b) 7)", "2\n2\n"),
    ] {
        let mut engine = new_utf8_engine();
        let source = format!(
            r#"{definitions}
               (deffunction show (?x) (println "x=" ?x) 2)
               (defrule r => (printout t (show 1) crlf) (printout t (progn (println "x=" 1) 2) crlf))"#
        );
        load_ok(&mut engine, &source);
        engine.reset().expect("reset");
        run_to_completion(&mut engine);
        assert_eq!(engine.get_output("t"), Some(expected), "{definitions}");
    }
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"(deffacts d (a 1))
           (defrule r => (if (any-factp ((?f a)) (println "asked")) then (halt)))"#,
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_eq!(engine.get_output("t"), Some("asked\n"));
}

#[test]
fn println_writes_to_t_with_trailing_newline() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defrule say-line
    (go)
    =>
    (println "count=" 42))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_eq!(engine.get_output("t").unwrap_or(""), "count=42\n");
}

#[test]
fn rhs_fact_slot_access_supports_compact_assignment_and_nested_calls() {
    let mut engine = new_utf8_engine();
    let source = r#"
(deftemplate point
    (slot x))
(deffacts startup
    (point (x 4)))
(defrule inspect-point
    =>
    (do-for-fact ((?p point)) TRUE
        (bind ?inc (+ ?p:x 1))
        (println ?inc "|" (+ ?p:x ?inc))))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    let run = run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("").to_string();
    let diagnostics = engine.action_diagnostics().to_vec();
    assert_eq!(
        run.rules_fired, 1,
        "expected inspect-point to fire once; output={output:?} diagnostics={diagnostics:?}"
    );
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics in inspect-point run: {diagnostics:?}"
    );
    assert_eq!(output, "5|9\n");
}

// ===========================================================================
// Agenda/focus query functions
// ===========================================================================

#[test]
fn get_focus_returns_main_by_default() {
    let mut engine = new_utf8_engine();
    let output = eval_expr_via_printout(&mut engine, "(get-focus)");
    assert_eq!(output.trim(), "MAIN");
}

#[test]
fn get_focus_in_rule_rhs() {
    // Verify that get-focus can be called from a rule RHS and returns the current focus.
    let mut engine = new_utf8_engine();
    let source = r"
(defrule check-focus
    (go)
    =>
    (printout t (get-focus) crlf))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "MAIN");
}

#[test]
fn get_focus_stack_default() {
    let mut engine = new_utf8_engine();
    let output = eval_expr_via_printout(&mut engine, "(get-focus-stack)");
    // Default focus stack is just (MAIN)
    assert_eq!(output.trim(), "(MAIN)");
}

#[test]
fn list_focus_stack_prints_to_stdout() {
    let mut engine = new_utf8_engine();
    let source = r"
(defrule show-stack
    (go)
    =>
    (list-focus-stack))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.contains("MAIN"),
        "should show MAIN in focus stack, got: {output}"
    );
}

#[test]
fn agenda_prints_activations() {
    let mut engine = new_utf8_engine();
    // We need a rule that fires and prints the agenda while another rule is still on the agenda
    let source = r#"
(defrule low-priority
    (declare (salience -10))
    (go)
    =>
    (printout t "low fired" crlf))
(defrule show-agenda
    (go)
    =>
    (agenda))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    // The agenda printout should have mentioned "low-priority"
    // since it was on the agenda when show-agenda fired
    assert!(
        output.contains("low-priority"),
        "agenda should show low-priority rule, got: {output}"
    );
}

#[test]
fn rules_prints_loaded_rule_names() {
    let mut engine = new_utf8_engine();
    let source = r"
(defrule alpha (go) =>)
(defrule beta (go) => (rules))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.contains("alpha"),
        "rules output missing alpha: {output}"
    );
    assert!(
        output.contains("beta"),
        "rules output missing beta: {output}"
    );
}

#[test]
fn ppdefrule_prints_named_rule_definition() {
    let mut engine = new_utf8_engine();
    let source = r"
(defrule target
    (go)
    =>
    (assert (done)))
(defrule inspector
    (declare (salience 10))
    (go)
    =>
    (ppdefrule target))
(deffacts startup (go))
";
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.contains("(defrule target"),
        "ppdefrule output missing rule header: {output}"
    );
    assert!(
        output.contains("(assert (done))"),
        "ppdefrule output missing rule body: {output}"
    );
}

#[test]
fn runtime_load_mutates_rule_set_and_rules_output() {
    use std::io::Write as _;

    let mut temp = tempfile::NamedTempFile::new().expect("tempfile");
    writeln!(temp, "(defrule loaded-one (go) =>)").expect("write loaded-one");
    writeln!(temp, "(defrule loaded-two (go) =>)").expect("write loaded-two");
    let load_path = temp.path().to_string_lossy().replace('\\', "\\\\");

    let mut engine = new_utf8_engine();
    let source = format!(
        r#"
(defrule inspector
    (go)
    =>
    (undefrule *)
    (load "{load_path}")
    (rules))
(deffacts startup (go))
"#
    );
    load_ok(&mut engine, &source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);

    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.lines().any(|line| line.trim() == "loaded-one"),
        "rules output should include loaded-one after runtime load: {output}"
    );
    assert!(
        output.lines().any(|line| line.trim() == "loaded-two"),
        "rules output should include loaded-two after runtime load: {output}"
    );

    let names: std::collections::HashSet<_> =
        engine.rules().into_iter().map(|(name, _)| name).collect();
    assert!(
        names.contains("loaded-one"),
        "loaded-one missing from registry"
    );
    assert!(
        names.contains("loaded-two"),
        "loaded-two missing from registry"
    );
}

#[test]
fn undefrule_star_removes_rules_and_cancels_pending_activations() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defrule seed => (assert (go)))
(defrule victim (go) => (printout t "VICTIM-FIRED" crlf))
(defrule inspector
    (declare (salience 10))
    (go)
    =>
    (rules)
    (undefrule *)
    (rules))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);

    let output = engine.get_output("t").unwrap_or("");
    // The second listing is empty, so it prints nothing, not even a tally.
    assert_eq!(
        output,
        "seed\nvictim\ninspector\nFor a total of 3 defrules.\n"
    );
    assert!(
        engine.rules().is_empty(),
        "engine should have no rules after undefrule *"
    );
}

#[test]
fn undefrule_by_name_removes_targeted_rule_before_it_fires() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defrule seed => (assert (go)))
(defrule victim (go) => (printout t "VICTIM-FIRED" crlf))
(defrule killer
    (declare (salience 5))
    (go)
    =>
    (undefrule victim))
(defrule reporter
    (declare (salience -5))
    (go)
    =>
    (rules))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);

    let output = engine.get_output("t").unwrap_or("");
    assert!(
        !output.contains("VICTIM-FIRED"),
        "targeted undefrule should cancel victim activation: {output}"
    );
    assert!(
        !output.lines().any(|line| line.trim() == "victim"),
        "rules output should not include removed victim rule: {output}"
    );

    let remaining_names: std::collections::HashSet<_> =
        engine.rules().into_iter().map(|(name, _)| name).collect();
    assert!(
        !remaining_names.contains("victim"),
        "victim should be removed from engine rule registry"
    );
}

#[test]
fn run_from_rhs_is_noop() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defrule run-test
    (go)
    =>
    (run)
    (printout t "survived" crlf))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "survived");
}

#[test]
fn halt_stops_execution_from_rhs() {
    let mut engine = new_utf8_engine();
    let source = r#"
(defrule first-rule
    (go)
    =>
    (printout t "first" crlf)
    (halt))
(defrule second-rule
    (declare (salience -10))
    (go)
    =>
    (printout t "second" crlf))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "first");
    assert!(engine.is_halted());
}

#[test]
fn focus_changes_execution_order() {
    // Verify that (focus MODULE) causes rules in that module to fire next.
    // This mirrors the structure of the phase3_defmodule fixture which is known to work.
    let mut engine = new_utf8_engine();
    let source = r#"
(defmodule MAIN (export ?ALL))
(defrule MAIN::kick
    (go)
    =>
    (assert (reading))
    (focus SENSOR)
    (printout t "setup" crlf))
(defmodule SENSOR (import MAIN ?ALL))
(defrule SENSOR::sense (reading) => (printout t "sensed" crlf))
(deffacts startup (go) (reading))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    // SENSOR imports the relation of MAIN, so that one fact activates its rule. The
    // `assert` finds it as a duplicate.
    assert_eq!(output, "setup\nsensed\n");
}

// ===========================================================================
// Fixture-driven and cross-feature validation
// ===========================================================================

// --- Fixture-driven validation ---

#[test]
fn fixture_phase4_stdlib_math() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase4_stdlib_math.clp");
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains("abs(-5): 5"), "output: {output}");
    assert!(output.contains("min(3,1,2): 1"), "output: {output}");
    assert!(output.contains("max(3,1,2): 3"), "output: {output}");
    assert!(output.contains("mod(10,3): 1"), "output: {output}");
    assert!(output.contains("5+3: 8"), "output: {output}");
    assert!(output.contains("integerp(42): TRUE"), "output: {output}");
    assert!(output.contains("evenp(4): TRUE"), "output: {output}");
    assert!(output.contains("oddp(3): TRUE"), "output: {output}");
}

#[test]
fn fixture_phase4_stdlib_string() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase4_stdlib_string.clp");
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains("str-cat: hello world"), "output: {output}");
    assert!(output.contains("sym-cat: foobar"), "output: {output}");
    assert!(output.contains("str-length: 5"), "output: {output}");
    assert!(output.contains("sub-string: hello"), "output: {output}");
    assert!(
        output.contains("format: val=42 pi=3.14"),
        "output: {output}"
    );
}

#[test]
fn fixture_phase4_stdlib_multifield() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase4_stdlib_multifield.clp");
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains("length$: 4"), "output: {output}");
    assert!(output.contains("member$: 2"), "output: {output}");
    assert!(output.contains("subsetp: TRUE"), "output: {output}");
}

#[test]
fn fixture_phase4_stdlib_io() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase4_stdlib_io.clp");
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains("hello\tworld"), "output: {output}");
    assert!(output.contains("focus: MAIN"), "output: {output}");
    assert!(output.contains("stack: (MAIN)"), "output: {output}");
}

#[test]
fn fixture_phase4_generic_dispatch() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase4_generic_dispatch.clp");
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    // classify(42) should dispatch to INTEGER method → 1
    assert!(output.contains("classify(42)=1"), "output: {output}");
    // classify(3.14) should dispatch to FLOAT method → 2
    assert!(output.contains("classify(3.14)=2"), "output: {output}");
    // classify(abc) should dispatch to SYMBOL method → 3
    assert!(output.contains("classify(abc)=3"), "output: {output}");
}

#[test]
fn fixture_phase4_module_qualified() {
    let mut engine = new_utf8_engine();
    load_fixture(&mut engine, "phase4_module_qualified.clp");
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains("add: 7"), "output: {output}");
    assert!(output.contains("square: 9"), "output: {output}");
}

// --- Cross-feature integration ---

#[test]
fn cross_feature_deffunction_with_stdlib() {
    // User-defined function using stdlib builtins (str-cat, format, math)
    let mut engine = new_utf8_engine();
    let source = r#"
(deffunction describe-number (?n)
    (format nil "value=%d doubled=%d" ?n (* ?n 2)))

(defrule describe
    (number ?n)
    =>
    (printout t (describe-number ?n) crlf))
(deffacts startup (number 4))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "value=4 doubled=8");
}

#[test]
fn cross_feature_generic_with_multifield() {
    // Generic dispatch + multifield operations
    let mut engine = new_utf8_engine();
    let source = r#"
(defgeneric item-count "Count items based on type")
(defmethod item-count ((?items MULTIFIELD))
    (length$ ?items))
(defmethod item-count ((?single INTEGER))
    1)

(defrule count-stuff
    (go)
    =>
    (printout t "mf-count: " (item-count (create$ a b c)) crlf)
    (printout t "int-count: " (item-count 42) crlf))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains("mf-count: 3"), "output: {output}");
    assert!(output.contains("int-count: 1"), "output: {output}");
}

#[test]
fn cross_feature_globals_with_format() {
    // Global variables + format + math
    let mut engine = new_utf8_engine();
    let source = r#"
(defglobal ?*counter* = 0)

(defrule increment
    (go)
    =>
    (bind ?*counter* (+ ?*counter* 1))
    (printout t (format nil "counter=%d" ?*counter*) crlf))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "counter=1");
}

#[test]
fn cross_feature_read_and_deffunction() {
    // Input reading + user-defined function
    let mut engine = new_utf8_engine();
    engine.push_input("hello");
    let source = r#"
(deffunction greet (?name)
    (str-cat "Hello, " ?name "!"))

(defrule process-input
    (go)
    =>
    (printout t (greet (read)) crlf))
(deffacts startup (go))
"#;
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert_eq!(output.trim(), "Hello, hello!");
}

// --- Unsupported construct validation ---

#[test]
fn unsupported_defclass_fails_loudly() {
    let mut engine = new_utf8_engine();
    let errors = load_err(
        &mut engine,
        "(defclass POINT (is-a USER) (slot x) (slot y))",
    );
    assert!(
        !errors.is_empty(),
        "defclass should produce an error diagnostic"
    );
}

#[test]
fn unsupported_definstances_fails_loudly() {
    let mut engine = new_utf8_engine();
    let errors = load_err(
        &mut engine,
        "(definstances startup (p1 of POINT (x 1) (y 2)))",
    );
    assert!(
        !errors.is_empty(),
        "definstances should produce an error diagnostic"
    );
}

#[test]
fn unsupported_defmessage_handler_fails_loudly() {
    let mut engine = new_utf8_engine();
    let errors = load_err(
        &mut engine,
        r#"(defmessage-handler POINT print () (printout t "point" crlf))"#,
    );
    assert!(
        !errors.is_empty(),
        "defmessage-handler should produce an error diagnostic"
    );
}

#[test]
fn unknown_function_in_rhs_fails_at_load_time() {
    let mut engine = new_utf8_engine();
    let source = r"
(defrule bad-call
    (go)
    =>
    (nonexistent-function 42))
(deffacts startup (go))
";
    let errors = load_err(&mut engine, source);
    let diags: Vec<String> = errors.into_iter().map(|e| e.to_string()).collect();
    assert!(!diags.is_empty(), "unknown function should fail load");
    let msg = diags.join("; ");
    assert!(
        msg.contains("[EXPRNPSR3]") && msg.contains("nonexistent-function"),
        "diagnostic should mention the function name: {msg}"
    );
}

#[test]
fn deffunction_defgeneric_conflict_at_load_time() {
    let mut engine = new_utf8_engine();
    let errors = load_err(
        &mut engine,
        r#"
(deffunction classify (?x) 0)
(defgeneric classify "conflict")
"#,
    );
    let msgs: Vec<String> = errors.iter().map(|e| format!("{e}")).collect();
    let combined = msgs.join("; ");
    assert!(
        combined.contains("classify"),
        "conflict diagnostic should mention 'classify': {combined}"
    );
}

// ===========================================================================
// if/then/else control flow
// ===========================================================================

#[test]
fn load_rule_with_if_then_else() {
    let mut engine = new_utf8_engine();
    engine
        .load_str(r"(defrule test (data ?x) => (if (> ?x 0) then (assert (positive)) else (assert (negative))))")
        .unwrap();
}

#[test]
fn load_rule_with_if_then_no_else() {
    let mut engine = new_utf8_engine();
    engine
        .load_str(r"(defrule test (data ?x) => (if (> ?x 0) then (assert (positive))))")
        .unwrap();
}

#[test]
fn if_then_branch_fires_assert_when_truthy() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule classify
    (data ?x)
    =>
    (if (> ?x 0) then (assert (positive)) else (assert (negative))))
(deffacts startup (data 5))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_has_fact_with_relation(&engine, "positive");
    assert_no_fact_with_relation(&engine, "negative");
}

#[test]
fn if_else_branch_fires_assert_when_falsy() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule classify
    (data ?x)
    =>
    (if (> ?x 0) then (assert (positive)) else (assert (negative))))
(deffacts startup (data -3))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_has_fact_with_relation(&engine, "negative");
    assert_no_fact_with_relation(&engine, "positive");
}

#[test]
fn if_then_no_else_does_nothing_when_falsy() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule classify
    (data ?x)
    =>
    (if (> ?x 0) then (assert (positive))))
(deffacts startup (data 0))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_no_fact_with_relation(&engine, "positive");
}

#[test]
fn if_then_multiple_actions_in_branch() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule classify
    (data ?x)
    =>
    (if (> ?x 0)
        then
            (assert (positive))
            (assert (greater-than-zero))
        else
            (assert (non-positive))))
(deffacts startup (data 10))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_has_fact_with_relation(&engine, "positive");
    assert_has_fact_with_relation(&engine, "greater-than-zero");
    assert_no_fact_with_relation(&engine, "non-positive");
}

#[test]
fn if_nested_in_then_branch() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule classify
    (data ?x)
    =>
    (if (> ?x 0)
        then
            (if (> ?x 10)
                then (assert (large))
                else (assert (small-positive)))
        else
            (assert (non-positive))))
(deffacts startup (data 15))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_has_fact_with_relation(&engine, "large");
    assert_no_fact_with_relation(&engine, "small-positive");
    assert_no_fact_with_relation(&engine, "non-positive");
}

#[test]
fn if_with_printout_in_branch() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
(defrule report
    (data ?x)
    =>
    (if (> ?x 0)
        then (printout t "positive" crlf)
        else (printout t "negative" crlf)))
(deffacts startup (data 7))
"#,
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        output.contains("positive"),
        "expected 'positive' in output, got: {output:?}"
    );
    assert!(
        !output.contains("negative"),
        "unexpected 'negative' in output: {output:?}"
    );
}

#[test]
fn if_in_deffunction_body_returns_branch_value() {
    let mut engine = new_utf8_engine();
    let output = eval_function_via_rule(
        &mut engine,
        r"(deffunction sign (?x) (if (> ?x 0) then positive else negative))",
        "(sign 5)",
    );
    let output = output.trim_end_matches('\n');
    assert_eq!(output, "positive");
}

#[test]
fn if_in_deffunction_body_else_branch() {
    let mut engine = new_utf8_engine();
    let output = eval_function_via_rule(
        &mut engine,
        r"(deffunction sign (?x) (if (> ?x 0) then positive else negative))",
        "(sign -1)",
    );
    let output = output.trim_end_matches('\n');
    assert_eq!(output, "negative");
}

// ===========================================================================
// Loop special forms: while, loop-for-count, progn$ / foreach
// ===========================================================================

fn run_with_action_loop_budget(
    source: &str,
    max_action_loop_iterations: usize,
) -> (crate::Engine, crate::execution::RunResult) {
    let mut config = crate::config::EngineConfig::utf8();
    config.max_action_loop_iterations = max_action_loop_iterations;
    let mut engine = crate::Engine::new(config);
    load_ok(&mut engine, source);
    engine.reset().expect("reset");
    let run = run_to_completion(&mut engine);
    (engine, run)
}

fn assert_action_iteration_limit(
    engine: &crate::Engine,
    expected_function: &str,
    expected_limit: usize,
) {
    let [crate::ActionError::Evaluator(crate::evaluator::EvalError::ActionIterationLimit {
        function,
        limit,
        ..
    })] = engine.action_diagnostics()
    else {
        panic!(
            "expected one action-iteration diagnostic, got {:?}",
            engine.action_diagnostics()
        );
    };
    assert_eq!(function, expected_function);
    assert_eq!(*limit, expected_limit);
}

#[test]
fn load_rule_with_while_loop() {
    let mut engine = new_utf8_engine();
    engine
        .load_str("(defrule test (data ?x) => (while (> ?x 0) do (printout t ?x)))")
        .unwrap();
}

#[test]
fn load_rule_with_loop_for_count() {
    let mut engine = new_utf8_engine();
    engine
        .load_str("(defrule test => (loop-for-count (?i 1 10) do (printout t ?i)))")
        .unwrap();
}

#[test]
fn load_rule_with_progn_dollar() {
    let mut engine = new_utf8_engine();
    // Use create$ so we don't depend on $? multifield patterns (not yet fully supported).
    engine
        .load_str("(defrule test (go) => (progn$ (?item (create$ a b c)) (printout t ?item)))")
        .unwrap();
}

#[test]
fn load_rule_with_foreach() {
    let mut engine = new_utf8_engine();
    // Use create$ so we don't depend on $? multifield patterns (not yet fully supported).
    engine
        .load_str("(defrule test (go) => (foreach ?item (create$ a b c) do (printout t ?item)))")
        .unwrap();
}

#[test]
fn loop_for_count_runs_correct_iterations() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule count-up
    (go)
    =>
    (loop-for-count (?i 1 5) do
        (printout t ?i crlf)))
(deffacts startup (go))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains('1'), "output: {output:?}");
    assert!(output.contains('2'), "output: {output:?}");
    assert!(output.contains('3'), "output: {output:?}");
    assert!(output.contains('4'), "output: {output:?}");
    assert!(output.contains('5'), "output: {output:?}");
}

#[test]
fn loop_for_count_default_start_is_one() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule count
    (go)
    =>
    (loop-for-count (?i 3) do
        (printout t ?i crlf)))
(deffacts startup (go))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    // Should print 1, 2, 3
    assert!(output.contains('1'), "output: {output:?}");
    assert!(output.contains('2'), "output: {output:?}");
    assert!(output.contains('3'), "output: {output:?}");
}

#[test]
fn loop_for_count_asserts_facts() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule make-numbers
    (go)
    =>
    (loop-for-count (?i 1 3) do
        (assert (number ?i))))
(deffacts startup (go))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    assert_has_fact_with_relation(&engine, "number");
    // Should have exactly 3 number facts.
    let count = find_facts_by_relation(&engine, "number").len();
    assert_eq!(count, 3, "expected 3 number facts, got {count}");
}

#[test]
fn while_loop_runs_printout() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defglobal ?*counter* = 3)
(defrule countdown
    (go)
    =>
    (while (> ?*counter* 0) do
        (printout t ?*counter* crlf)
        (bind ?*counter* (- ?*counter* 1))))
(deffacts startup (go))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains('3'), "output: {output:?}");
    assert!(output.contains('2'), "output: {output:?}");
    assert!(output.contains('1'), "output: {output:?}");
}

#[test]
fn while_loop_body_never_executes_on_false_condition() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
(defrule no-run
    (go)
    =>
    (while (> 0 1) do
        (printout t "should-not-appear" crlf)))
(deffacts startup (go))
"#,
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(
        !output.contains("should-not-appear"),
        "output should be empty, got: {output:?}"
    );
}

#[test]
fn progn_dollar_iterates_multifield() {
    // Use create$ to build multifield instead of $? LHS pattern.
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule print-items
    (go)
    =>
    (progn$ (?x (create$ a b c))
        (printout t ?x crlf)))
(deffacts startup (go))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains('a'), "output: {output:?}");
    assert!(output.contains('b'), "output: {output:?}");
    assert!(output.contains('c'), "output: {output:?}");
}

#[test]
fn progn_dollar_binds_index_variable() {
    // Use create$ to build multifield instead of $? LHS pattern.
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule print-indices
    (go)
    =>
    (progn$ (?x (create$ a b c))
        (printout t ?x-index crlf)))
(deffacts startup (go))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains('1'), "expected index 1: {output:?}");
    assert!(output.contains('2'), "expected index 2: {output:?}");
    assert!(output.contains('3'), "expected index 3: {output:?}");
}

#[test]
fn foreach_is_equivalent_to_progn_dollar() {
    // Use create$ to build multifield instead of $? LHS pattern.
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(defrule print-items
    (go)
    =>
    (foreach ?x (create$ x y z) do
        (printout t ?x crlf)))
(deffacts startup (go))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains('x'), "output: {output:?}");
    assert!(output.contains('y'), "output: {output:?}");
    assert!(output.contains('z'), "output: {output:?}");
}

#[test]
fn loop_for_count_in_deffunction() {
    // Use a defglobal for the accumulator since deffunction doesn't have local mutable vars.
    let mut engine = new_utf8_engine();
    let output = eval_function_via_rule(
        &mut engine,
        r"(defglobal ?*total* = 0)
(deffunction sum-to (?n)
    (bind ?*total* 0)
    (loop-for-count (?i 1 ?n) do
        (bind ?*total* (+ ?*total* ?i)))
    ?*total*)",
        "(sum-to 4)",
    );
    let output = output.trim_end_matches('\n');
    // sum 1+2+3+4 = 10
    assert_eq!(output, "10", "sum-to 4 should be 10, got {output:?}");
}

#[test]
fn loop_for_count_handles_zero_descending_and_negative_ranges() {
    for (label, start, end, expected) in [
        ("zero", 0, 0, "0|"),
        ("descending", 2, 1, ""),
        ("negative", -2, 0, "-2|-1|0|"),
        (
            "maximum-singleton",
            i64::MAX,
            i64::MAX,
            "9223372036854775807|",
        ),
    ] {
        let source = format!(
            r#"
(defrule range-{label}
    =>
    (loop-for-count (?i {start} {end}) do
        (printout t ?i "|")))
"#
        );
        let (engine, run) = run_with_action_loop_budget(&source, 4);
        assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty, "{label}");
        assert!(
            engine.action_diagnostics().is_empty(),
            "{label}: {:?}",
            engine.action_diagnostics()
        );
        assert_eq!(engine.get_output("t").unwrap_or(""), expected, "{label}");
    }
}

#[test]
fn live_query_charges_only_the_members_it_visits_after_unlink() {
    let walk = r#"(do-for-all-facts ((?f item)) TRUE
                    (printout t ?f ":" ?f:implied "|")
                    (if (= (fact-index ?f) 1) then
                      (retract ?f 2 3)
                      (assert (item 5))))"#;
    // Both the RHS action and the expression path in a callable share the
    // cursor. The first fact and two successive pending positions disappear.
    for action in [walk, "(walk)"] {
        let source = format!(
            "(deffacts seed (item 1) (item 2) (item 3) (item 4))
             (deffunction walk () {walk})
             (defrule scan => {action})"
        );
        let (engine, run) = run_with_action_loop_budget(&source, 3);
        assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
        assert_eq!(
            engine.get_output("t"),
            Some("<Fact-1>:(1)|<Fact-4>:(4)|<Fact-5>:(5)|")
        );
        assert!(engine.action_diagnostics().is_empty());

        let (engine, run) = run_with_action_loop_budget(&source, 2);
        assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
        assert_action_iteration_limit(&engine, "do-for-all-facts", 2);
        assert_eq!(engine.get_output("t"), Some("<Fact-1>:(1)|<Fact-4>:(4)|"));
    }
}

#[test]
fn rejected_query_charges_each_prefix_and_shares_the_rule_budget() {
    // Two outer facts, three inner facts, and the first alternative repeated:
    // 4 outer visits + 12 inner visits, followed by one loop iteration.
    for (function, action) in [
        (
            "do-for-all-facts",
            "(do-for-all-facts ((?a p p) (?b q)) FALSE (assert (bad)))",
        ),
        (
            "delayed-do-for-all-facts",
            "(delayed-do-for-all-facts ((?a p p) (?b q)) FALSE (assert (bad)))",
        ),
        (
            "find-all-facts",
            "(bind ?found (find-all-facts ((?a p p) (?b q)) FALSE))",
        ),
        (
            "any-factp",
            "(if (any-factp ((?a p p) (?b q)) FALSE) then (assert (bad)))",
        ),
    ] {
        let source = format!(
            "(deftemplate q (slot id))
             (deffacts seed (p 1) (p 2) (q (id 1)) (q (id 2)) (q (id 3)))
             (defrule check => {action} (loop-for-count 1 (assert (done))))"
        );
        for budget in [1, 2, 15, 16, 17] {
            let (engine, run) = run_with_action_loop_budget(&source, budget);
            assert_no_fact_with_relation(&engine, "bad");
            if budget == 17 {
                assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
                assert_has_fact_with_relation(&engine, "done");
            } else {
                assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
                assert_no_fact_with_relation(&engine, "done");
                let failed = if budget == 16 {
                    "loop-for-count"
                } else {
                    function
                };
                assert_action_iteration_limit(&engine, failed, budget);
            }
        }
    }
}

#[test]
fn rejecting_the_first_tuple_does_not_skip_a_dynamic_predicate() {
    let (engine, run) = run_with_action_loop_budget(
        "(deftemplate row (slot id)) (deffacts data (row (id 1)) (row (id 2)))
         (defrule check => (do-for-all-facts ((?x row)) (= ?x:id 2) (assert (found))))",
        2,
    );
    assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
    assert_has_fact_with_relation(&engine, "found");
}

#[test]
fn loop_for_count_accepts_exact_budget_and_rejects_budget_plus_one() {
    let exact_source = r#"
(defrule exact
    =>
    (loop-for-count (?i 1 3) do
        (printout t "x"))
    (assert (after-loop)))
"#;
    let (exact_engine, exact_run) = run_with_action_loop_budget(exact_source, 3);
    assert_eq!(exact_run.halt_reason, crate::HaltReason::AgendaEmpty);
    assert_eq!(exact_engine.get_output("t"), Some("xxx"));
    assert_has_fact_with_relation(&exact_engine, "after-loop");

    let over_source = r#"
(defrule over
    =>
    (loop-for-count (?i 1 4) do
        (printout t "x"))
    (assert (after-loop)))
"#;
    let (over_engine, over_run) = run_with_action_loop_budget(over_source, 3);
    assert_eq!(over_run.halt_reason, crate::HaltReason::ActionError);
    assert_eq!(over_engine.get_output("t"), Some("xxx"));
    assert_no_fact_with_relation(&over_engine, "after-loop");
    assert_action_iteration_limit(&over_engine, "loop-for-count", 3);
}

#[test]
fn loop_for_count_i64_max_terminates_with_action_error() {
    const CHILD_ENV: &str = "FERRIC_LOOP_FOR_COUNT_I64_MAX_CHILD";

    if std::env::var_os(CHILD_ENV).is_some() {
        let mut config = crate::config::EngineConfig::utf8();
        config.max_action_loop_iterations = 8;
        let mut engine = crate::Engine::new(config);
        load_ok(
            &mut engine,
            r"
(defglobal ?*last* = 0)
(defrule maximum-range
    (go)
    =>
    (loop-for-count (?i 1 9223372036854775807) do
        (bind ?*last* ?i)))
(deffacts startup (go))
",
        );
        engine.reset().expect("reset");
        let run = run_to_completion(&mut engine);
        assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
        return;
    }

    let current_exe = std::env::current_exe().expect("current test executable");
    let mut child = std::process::Command::new(current_exe)
        .args([
            "--exact",
            "phase4_integration_tests::loop_for_count_i64_max_terminates_with_action_error",
            "--nocapture",
        ])
        .env(CHILD_ENV, "1")
        .spawn()
        .expect("spawn maximum-range child");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);

    loop {
        if let Some(status) = child.try_wait().expect("poll maximum-range child") {
            assert!(status.success(), "maximum-range child failed: {status}");
            break;
        }
        if std::time::Instant::now() >= deadline {
            child.kill().expect("kill hung maximum-range child");
            let _ = child.wait();
            panic!("maximum loop-for-count range did not terminate within 2 seconds");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn loop_for_count_full_i64_range_is_overflow_safe() {
    let (engine, run) = run_with_action_loop_budget(
        r#"
(defrule full-integer-range
    =>
    (loop-for-count (?i -9223372036854775808 9223372036854775807) do
        (printout t "x"))
    (assert (after-loop)))
"#,
        2,
    );
    assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
    assert_eq!(engine.get_output("t"), Some("xx"));
    assert_no_fact_with_relation(&engine, "after-loop");
    assert_action_iteration_limit(&engine, "loop-for-count", 2);
}

#[test]
fn nested_while_and_loop_for_count_share_one_budget() {
    let while_outer = r#"
(defglobal ?*outer* = 0)
(defrule while-outer
    =>
    (while (< ?*outer* 2) do
        (bind ?*outer* (+ ?*outer* 1))
        (loop-for-count (?i 1 2) do
            (printout t "x")))
    (assert (after-loop)))
"#;
    let (engine, run) = run_with_action_loop_budget(while_outer, 4);
    assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
    assert_eq!(engine.get_output("t"), Some("xx"));
    assert_no_fact_with_relation(&engine, "after-loop");
    assert_action_iteration_limit(&engine, "loop-for-count", 4);

    let count_outer = r#"
(defglobal ?*inner* = 0)
(defrule count-outer
    =>
    (loop-for-count (?i 1 2) do
        (bind ?*inner* 0)
        (while (< ?*inner* 2) do
            (bind ?*inner* (+ ?*inner* 1))
            (printout t "x")))
    (assert (after-loop)))
"#;
    let (engine, run) = run_with_action_loop_budget(count_outer, 4);
    assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
    assert_eq!(engine.get_output("t"), Some("xx"));
    assert_no_fact_with_relation(&engine, "after-loop");
    assert_action_iteration_limit(&engine, "while", 4);
}

#[test]
fn rhs_and_deffunction_loops_have_equivalent_budget_errors() {
    for (label, source, expected_function) in [
        (
            "rhs-count",
            r#"
(defrule rhs-count
    =>
    (loop-for-count (?i 1 3) do (printout t "x"))
    (assert (after-loop)))
"#,
            "loop-for-count",
        ),
        (
            "function-count",
            r#"
(deffunction counted ()
    (loop-for-count (?i 1 3) do (printout t "x")))
(defrule function-count
    =>
    (counted)
    (assert (after-loop)))
"#,
            "loop-for-count",
        ),
        (
            "rhs-while",
            r#"
(defglobal ?*counter* = 0)
(defrule rhs-while
    =>
    (while (< ?*counter* 3) do
        (bind ?*counter* (+ ?*counter* 1))
        (printout t "x"))
    (assert (after-loop)))
"#,
            "while",
        ),
        (
            "function-while",
            r#"
(defglobal ?*counter* = 0)
(deffunction repeated ()
    (while (< ?*counter* 3) do
        (bind ?*counter* (+ ?*counter* 1))
        (printout t "x")))
(defrule function-while
    =>
    (repeated)
    (assert (after-loop)))
"#,
            "while",
        ),
    ] {
        let (engine, run) = run_with_action_loop_budget(source, 2);
        assert_eq!(run.halt_reason, crate::HaltReason::ActionError, "{label}");
        assert_eq!(engine.get_output("t"), Some("xx"), "{label}");
        assert_no_fact_with_relation(&engine, "after-loop");
        assert_action_iteration_limit(&engine, expected_function, 2);
    }
}

#[test]
fn rhs_loop_and_nested_deffunction_loop_share_one_budget() {
    let (engine, run) = run_with_action_loop_budget(
        r#"
(deffunction inner-loop ()
    (loop-for-count (?j 1 3) do
        (printout t "x")))
(defrule cross-path
    =>
    (loop-for-count (?i 1 1) do
        (inner-loop))
    (assert (after-loop)))
"#,
        3,
    );
    assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
    assert_eq!(engine.get_output("t"), Some("xx"));
    assert_no_fact_with_relation(&engine, "after-loop");
    assert_action_iteration_limit(&engine, "loop-for-count", 3);
}

#[test]
fn action_loop_budget_resets_for_each_activation() {
    let (engine, run) = run_with_action_loop_budget(
        r#"
(deffacts inputs (item a) (item b))
(defrule per-activation
    (item ?value)
    =>
    (loop-for-count (?i 1 2) do
        (printout t "x")))
"#,
        2,
    );
    assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
    assert_eq!(run.rules_fired, 2);
    assert_eq!(engine.get_output("t"), Some("xxxx"));
    assert!(engine.action_diagnostics().is_empty());
}

#[test]
fn nested_loops_work_correctly() {
    // loop-for-count inside loop-for-count
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
(defrule nested
    (go)
    =>
    (loop-for-count (?i 1 2) do
        (loop-for-count (?j 1 2) do
            (printout t ?i "-" ?j crlf))))
(deffacts startup (go))
"#,
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    let output = engine.get_output("t").unwrap_or("");
    assert!(output.contains("1-1"), "output: {output:?}");
    assert!(output.contains("1-2"), "output: {output:?}");
    assert!(output.contains("2-1"), "output: {output:?}");
    assert!(output.contains("2-2"), "output: {output:?}");
}

// ===========================================================================
// Fact-query macro forms (do-for-fact, any-factp, find-fact, find-all-facts)
// ===========================================================================

/// Verify that a rule containing `do-for-fact` loads without error.
#[test]
fn load_rule_with_do_for_fact() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
(deftemplate data (slot value))
(defrule test => (do-for-fact ((?f data)) TRUE (printout t "found" crlf)))
"#,
    );
}

/// Verify that a rule containing `do-for-all-facts` loads without error.
#[test]
fn load_rule_with_do_for_all_facts() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(deftemplate item (slot name))
(defrule list-all => (do-for-all-facts ((?i item)) TRUE (printout t ?i crlf)))
",
    );
}

/// `do-for-all-facts` iterates all facts of the given template and executes
/// the body for each.  With three `data` facts and a body that asserts an
/// ordered `hit` fact, we expect three `hit` facts after running.
#[test]
fn do_for_all_facts_iterates_matching_facts() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(deftemplate data (slot value))
(deffacts setup
    (data (value 1))
    (data (value 2))
    (data (value 3)))
(defrule find-all
    (go)
    =>
    (do-for-all-facts ((?f data)) TRUE
        (assert (hit ?f))))
(deffacts trigger (go))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    // Three data facts → three ordered hit facts asserted.
    let hits = find_facts_by_relation(&engine, "hit");
    assert_eq!(hits.len(), 3, "expected 3 hit facts, got: {hits:?}");
}

/// `do-for-fact` stops after the first matching fact.
#[test]
fn do_for_fact_stops_after_first_match() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(deftemplate data (slot value))
(deffacts setup
    (data (value 10))
    (data (value 20))
    (data (value 30)))
(defrule find-first
    (go)
    =>
    (do-for-fact ((?f data)) TRUE
        (assert (hit ?f))))
(deffacts trigger (go))
",
    );
    engine.reset().expect("reset");
    run_to_completion(&mut engine);
    // do-for-fact stops at the first match, so exactly one hit fact.
    let hits = find_facts_by_relation(&engine, "hit");
    assert_eq!(
        hits.len(),
        1,
        "expected 1 hit fact from do-for-fact, got: {hits:?}"
    );
}

/// Delayed query members remain usable by fact actions after selection.
#[test]
fn delayed_do_for_all_facts_retracts_each_selected_fact_once() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
(deftemplate item (slot value))
(deffacts seed (item (value 10)) (item (value 20)) (item (value 30)))
(defglobal ?*count* = 0)
(defrule probe =>
    (delayed-do-for-all-facts ((?f item)) TRUE
        (retract ?f)
        (bind ?*count* (+ ?*count* 1)))
    (printout t ?*count* ":" (any-factp ((?f item)) TRUE) crlf))
"#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    assert!(
        engine.action_diagnostics().is_empty(),
        "{:?}",
        engine.action_diagnostics()
    );
    assert_eq!(engine.get_output("t"), Some("3:FALSE\n"));
}

#[test]
fn numeric_query_rejects_without_losing_a_later_tuple_or_its_budget() {
    let source = r"
        (deftemplate a (slot k))
        (deftemplate b (slot k) (slot tag))
        (deffacts seed (a (k 0)) (a (k 2))
                       (b (k 1)) (b (k 2) (tag x)) (b (k 2.0) (tag y)))
        (defrule scan =>
          (printout t (find-all-facts ((?x a) (?y b)) (= ?x:k ?y:k)) crlf))";
    // Two outer visits and three inner visits per outer fact. The first
    // match needs both addresses after the first four tuples failed.
    let (engine, run) = run_with_action_loop_budget(source, 8);
    assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
    assert_eq!(
        engine.get_output("t"),
        Some("(<Fact-2> <Fact-4> <Fact-2> <Fact-5>)\n")
    );
    assert!(engine.action_diagnostics().is_empty());
    let (engine, run) = run_with_action_loop_budget(source, 7);
    assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
    assert_action_iteration_limit(&engine, "find-all-facts", 7);
}

#[test]
fn numeric_query_nested_calls_stop_at_first_or_last_hit_and_return_empty_on_miss() {
    let source = r#"
        (deftemplate row (slot id))
        (deffacts seed (row (id 2)) (row (id 1)) (row (id 3)))
        (deffunction lookup (?id) (find-fact ((?r row)) (= ?r:id ?id)))
        (defrule scan =>
          (do-for-all-facts ((?r row)) TRUE
            (printout t ?r ":" (lookup (+ 1 ?r:id)) ":" ?r crlf)))"#;
    // Outer visits plus inner visits to the last, first and absent facts.
    let (engine, run) = run_with_action_loop_budget(source, 10);
    assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
    assert_eq!(
        engine.get_output("t"),
        Some("<Fact-1>:(<Fact-3>):<Fact-1>\n<Fact-2>:(<Fact-1>):<Fact-2>\n<Fact-3>:():<Fact-3>\n")
    );
    assert!(engine.action_diagnostics().is_empty());
}

#[test]
fn numeric_query_result_keeps_identity_after_reuse_and_reset() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        "(deftemplate row (slot id)) (deffacts seed (row (id 1)) (row (id 2)))",
    );
    engine.reset().unwrap();
    let query = "(nth$ 1 (find-fact ((?r row)) (= ?r:id 2)))";
    let crate::Value::FactAddress(old) = engine.eval_str(query).unwrap() else {
        panic!()
    };
    let handle = engine
        .facts()
        .unwrap()
        .map(|(id, _)| id)
        .find(|id| engine.public_fact_index(*id) == Some(2))
        .unwrap();
    engine.retract(handle).unwrap();
    engine.eval_str("(assert (row (id 2)))").unwrap();
    let crate::Value::FactAddress(replacement) = engine.eval_str(query).unwrap() else {
        panic!()
    };
    assert_eq!(old.public_index(), Some(2));
    assert_eq!(replacement.public_index(), Some(3));
    assert_ne!(old, replacement);
    assert!(engine.get_fact(handle).unwrap().is_none());
    assert!(
        crate::fact_address::live_fact_id(&engine.fact_base, engine.fact_epoch, &old).is_none()
    );
    engine.reset().unwrap();
    let crate::Value::FactAddress(after_reset) = engine.eval_str(query).unwrap() else {
        panic!()
    };
    assert_eq!(old.public_index(), after_reset.public_index());
    assert_ne!(old.epoch(), after_reset.epoch());
    assert_ne!(old, after_reset);
    assert!(
        crate::fact_address::live_fact_id(&engine.fact_base, engine.fact_epoch, &old).is_none()
    );
    assert!(
        crate::fact_address::live_fact_id(&engine.fact_base, engine.fact_epoch, &after_reset)
            .is_some()
    );
}

#[test]
fn numeric_query_keeps_order_across_templates_and_compares_mixed_numbers() {
    let (engine, run) = run_with_action_loop_budget(
        r#"(deftemplate row (slot id))
           (deftemplate other (slot ignored) (slot id))
           (deffacts data (row (id 1)) (row (id 2.5)) (row (id 3))
                          (other (ignored 0) (id 4)))
           (deffunction above (?limit)
               (find-all-facts ((?r row other row)) (> ?r:id ?limit)))
           (defrule check =>
               (progn$ (?f (above 2)) (printout t (fact-slot-value ?f id) "|")))"#,
        12,
    );
    assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
    assert_eq!(engine.get_output("t"), Some("2.5|3|4|2.5|3|"));
    assert!(engine.action_diagnostics().is_empty());
}

#[test]
fn numeric_query_charges_prefixes_and_stops_at_first_match() {
    let source = "(deftemplate p (slot id)) (deftemplate q (slot id))
                  (deffacts data (p (id 1)) (p (id 2)) (q (id 3)) (q (id 2)))
                  (defrule check =>
                      (if (any-factp ((?x p) (?y q)) (= ?x:id ?y:id))
                          then (assert (found))))";
    let (engine, run) = run_with_action_loop_budget(source, 5);
    assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
    assert_action_iteration_limit(&engine, "any-factp", 5);
    let (engine, run) = run_with_action_loop_budget(source, 6);
    assert_eq!(run.halt_reason, crate::HaltReason::AgendaEmpty);
    assert_has_fact_with_relation(&engine, "found");
}

#[test]
fn numeric_query_reports_a_late_type_error_only_if_visited() {
    for (function, expected) in [
        ("find-fact", crate::HaltReason::AgendaEmpty),
        ("find-all-facts", crate::HaltReason::ActionError),
    ] {
        let source = format!(
            "(deftemplate row (slot id))
             (deffacts data (row (id 1)) (row (id 2)) (row (id bad)))
             (defrule check => (bind ?found ({function} ((?r row)) (= ?r:id 2))))"
        );
        let (engine, run) = run_with_action_loop_budget(&source, 3);
        assert_eq!(run.halt_reason, expected);
        assert_eq!(
            engine.action_diagnostics().is_empty(),
            function == "find-fact"
        );
    }
}

/// `any-factp` evaluates existing template facts inside an `if` condition.
#[test]
fn any_factp_in_if_condition_reads_matching_facts() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r#"
(deftemplate flag (slot active))
(deffacts trigger (go) (flag (active TRUE)))
(defrule check (go) =>
    (if (any-factp ((?f flag)) ?f:active)
        then (printout t "has flags" crlf)
        else (printout t "no flags" crlf)))
"#,
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.get_output("t"), Some("has flags\n"));
}

/// `find-all-facts` returns every matching address in a bind value.
#[test]
fn find_all_facts_in_bind_returns_matching_addresses() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(deftemplate record (slot id))
(deffacts trigger (go) (record (id 10)) (record (id 20)))
(defrule gather (go) =>
    (bind ?all (find-all-facts ((?r record)) TRUE))
    (printout t (length$ ?all) crlf))
",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.get_output("t"), Some("2\n"));
}

/// `find-fact` returns the earliest matching address in a bind value.
#[test]
fn find_fact_in_bind_returns_first_matching_address() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(deftemplate widget (slot id))
(deffacts trigger (go) (widget (id 30)) (widget (id 10)))
(defrule get-first (go) =>
    (bind ?w (find-fact ((?r widget)) TRUE))
    (printout t (fact-slot-value (nth$ 1 ?w) id) crlf))
",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.get_output("t"), Some("30\n"));
}

/// Discarding a result query's return value does not disable early stopping.
#[test]
fn standalone_result_queries_keep_predicate_evaluation_counts() {
    let mut engine = new_utf8_engine();
    load_ok(
        &mut engine,
        r"
(deftemplate item (slot value))
(deffacts seed (item (value 10)) (item (value 20)) (item (value 30)))
(defglobal ?*count* = 0)
(defrule probe =>
    (any-factp ((?f item)) (bind ?*count* (+ ?*count* 1)))
    (printout t ?*count* crlf)
    (find-fact ((?f item)) (bind ?*count* (+ ?*count* 1)))
    (printout t ?*count* crlf)
    (find-all-facts ((?f item)) (bind ?*count* (+ ?*count* 1)))
    (printout t ?*count* crlf))
",
    );
    engine.reset().unwrap();
    run_to_completion(&mut engine);
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.get_output("t"), Some("1\n2\n5\n"));
}

// ===========================================================================
// load-facts / save-facts
// ===========================================================================

/// `save-facts` writes ordered facts to a file, verified via file contents.
#[test]
fn save_facts_writes_bare_fact_forms_to_file() {
    let temp = tempfile::NamedTempFile::new().expect("tempfile");
    let path = temp.path().to_string_lossy().replace('\\', "\\\\");

    let src = format!(
        r#"
(deffacts startup
    (planet Earth)
    (planet Mars))
(defrule do-save
    (initial-fact)
    =>
    (save-facts "{path}"))
"#
    );
    let mut engine = new_utf8_engine();
    load_ok(&mut engine, &src);
    engine.reset().unwrap();
    run_to_completion(&mut engine);

    let contents = std::fs::read_to_string(temp.path()).expect("read fct file");
    assert!(
        contents.contains("(planet Earth)"),
        "expected (planet Earth) in:\n{contents}"
    );
    assert!(
        contents.contains("(planet Mars)"),
        "expected (planet Mars) in:\n{contents}"
    );
}

/// `load-facts` with a real temp file containing bare fact forms.
#[test]
fn load_facts_asserts_facts_from_fct_file() {
    use std::io::Write as _;

    let mut temp = tempfile::NamedTempFile::new().expect("tempfile");
    writeln!(temp, "(animal cat)").unwrap();
    writeln!(temp, "(animal dog)").unwrap();
    writeln!(temp, "(count 42)").unwrap();
    let path = temp.path().to_string_lossy().replace('\\', "\\\\");

    let src = format!(
        r#"
(defrule do-load
    (initial-fact)
    =>
    (load-facts "{path}"))
"#
    );
    let mut engine = new_utf8_engine();
    load_ok(&mut engine, &src);
    run_to_completion(&mut engine);

    // Count non-initial-fact ordered facts.
    let visible_count = engine
        .facts()
        .unwrap()
        .filter(|(_, f)| {
            matches!(f, ferric_rules_core::Fact::Ordered(o) if
                engine.resolve_core_symbol(o.relation.name) != Some("initial-fact"))
        })
        .count();
    assert_eq!(
        visible_count, 3,
        "expected 3 loaded facts, got {visible_count}"
    );
}

/// Reject oversized fact source before allocating the deffacts wrapper.
#[test]
fn load_facts_checks_source_size_before_wrapping_or_parsing() {
    let mut engine = new_utf8_engine();
    let source = " ".repeat(crate::source_limits::MAX_SOURCE_BYTES + 1);
    assert!(matches!(
        engine.load_facts_str(&source),
        Err(crate::LoadError::ResourceLimit {
            resource: "source bytes",
            ..
        })
    ));
    assert_eq!(engine.facts().unwrap().count(), 0);
}

/// `load-facts` loaded facts are NOT re-asserted on reset.
#[test]
fn load_facts_does_not_register_for_reset() {
    use crate::Engine;
    use std::io::Write as _;

    let mut temp = tempfile::NamedTempFile::new().expect("tempfile");
    writeln!(temp, "(ephemeral thing)").unwrap();
    let path = temp.path().to_string_lossy().replace('\\', "\\\\");

    let src = format!(
        r#"
(defrule do-load
    (initial-fact)
    =>
    (load-facts "{path}"))
"#
    );
    let mut engine = new_utf8_engine();
    load_ok(&mut engine, &src);
    run_to_completion(&mut engine);

    // After first run, ephemeral should be present.
    let has_ephemeral = |e: &Engine| {
        e.facts().unwrap().any(|(_, f)| {
            matches!(f, ferric_rules_core::Fact::Ordered(o) if
                e.resolve_core_symbol(o.relation.name) == Some("ephemeral"))
        })
    };
    assert!(
        has_ephemeral(&engine),
        "ephemeral should be present after first run"
    );

    // Snapshot the registered_deffacts count before reset.
    let registered_count_snapshot = engine.registered_deffacts.len();

    // Reset and run again: the rule fires again (via initial-fact), re-loading the facts.
    engine.reset().unwrap();
    run_to_completion(&mut engine);

    // registered_deffacts count should be the same — load-facts must not register.
    assert_eq!(
        engine.registered_deffacts.len(),
        registered_count_snapshot,
        "load-facts must not add to registered_deffacts"
    );
}

/// `save-facts` then `load-facts` roundtrip preserves ordered facts.
#[test]
fn save_and_load_facts_roundtrip() {
    let save_temp = tempfile::NamedTempFile::new().expect("tempfile");
    let save_path = save_temp.path().to_string_lossy().replace('\\', "\\\\");

    let src = format!(
        r#"
(deffacts startup
    (color red)
    (color green)
    (data 1 2 3))
(defrule do-save-then-reload
    (initial-fact)
    =>
    (save-facts "{save_path}"))
"#
    );
    // First engine: populate and save.
    let mut engine1 = new_utf8_engine();
    load_ok(&mut engine1, &src);
    engine1.reset().unwrap();
    run_to_completion(&mut engine1);

    // Second engine: load the saved facts.
    let load_src = format!(
        r#"
(defrule do-load
    (initial-fact)
    =>
    (load-facts "{save_path}"))
"#
    );
    let mut engine2 = new_utf8_engine();
    load_ok(&mut engine2, &load_src);
    run_to_completion(&mut engine2);

    let visible_count = engine2
        .facts()
        .unwrap()
        .filter(|(_, f)| {
            matches!(f, ferric_rules_core::Fact::Ordered(o) if
                engine2.resolve_core_symbol(o.relation.name) != Some("initial-fact"))
        })
        .count();
    // color red, color green, data 1 2 3 = 3 facts (initial-fact excluded)
    assert_eq!(
        visible_count, 3,
        "expected 3 facts after roundtrip, got {visible_count}"
    );
}
