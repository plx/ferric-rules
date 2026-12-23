//! Every top-level form takes effect before the next one is read.

use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, LoadError, RunLimit};

fn load(source: &str) -> (Engine, Vec<String>) {
    let mut engine = Engine::new(EngineConfig::default());
    let errors = engine
        .load_str(source)
        .err()
        .unwrap_or_default()
        .iter()
        .map(ToString::to_string)
        .collect();
    (engine, errors)
}

fn output(engine: &mut Engine) -> &str {
    let result = engine.run(RunLimit::Count(20)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty());
    engine.get_output("t").unwrap_or_default()
}

#[test]
fn errors_are_reported_in_source_order_and_later_forms_still_load() {
    let (mut engine, errors) = load(
        "(assert (p (missing-1)))
         (deffunction f () (missing-2))
         (unknown-form)
         (deffacts d (p (missing-3)))
         (deffunction ok () 5)
         (defrule r => (missing-4))
         (assert (q (ok)))
         (defrule show (q ?x) => (printout t ?x crlf))",
    );
    let expected = [
        "missing-1",
        "missing-2",
        "unknown-form",
        "missing-3",
        "missing-4",
    ];
    assert_eq!(errors.len(), expected.len(), "{errors:?}");
    for (error, expected) in errors.iter().zip(expected) {
        assert!(error.contains(expected), "{errors:?}");
    }
    assert_eq!(output(&mut engine), "5\n");
}

/// CLIPS 6.30 rejects each of these constructs, most with `[GLOBLPSR1]
/// Global variable ?*late* was referenced, but is not defined.` (conditions
/// get `[ANALYSIS4]`).
#[test]
fn constructs_cannot_name_an_undefined_global() {
    for construct in [
        "(defrule r => (printout t ?*late*))",
        "(defrule r => (if TRUE then (bind ?*late* 3)))",
        "(defrule r (a) (test (> ?*late* 1)) =>)",
        "(defrule r (a =(+ ?*late* 1)) =>)",
        "(defrule r (a ?x&:(> ?*late* 1)) =>)",
        "(deffunction f () ?*late*)",
        "(deffunction f () (bind ?*late* 1))",
        "(defmethod m ((?x INTEGER)) ?*late*)",
        "(defmethod m ((?x INTEGER (> ?*late* 1))) 1)",
        "(deffacts d (p (bind ?*late* 3)))",
        "(deftemplate t (slot x (default-dynamic (bind ?*late* 3))))",
    ] {
        // Neither a later definition nor one in a module that this one does
        // not import makes the reference valid.
        for source in [
            format!("{construct} (defglobal ?*late* = 3)"),
            format!(
                "(defmodule A (export ?ALL)) (defglobal ?*late* = 3) (defmodule B) {construct}"
            ),
        ] {
            let (_, errors) = load(&source);
            assert!(
                matches!(&errors[..], [error] if error.contains("[GLOBLPSR1]")
                    && error.contains("?*late*")),
                "{source}: {errors:?}"
            );
        }
        let (_, errors) = load(&format!("(defglobal ?*late* = 3) {construct}"));
        assert!(errors.is_empty(), "{construct}: {errors:?}");
        let (_, errors) = load(&format!(
            "(defmodule A (export ?ALL)) (defglobal ?*late* = 3)
             (defmodule B (import A ?ALL)) {construct}"
        ));
        assert!(errors.is_empty(), "{construct}: {errors:?}");
    }
}

/// CLIPS 6.30 accepts these and prints the same, because it reads a defglobal
/// in a fact field or dynamic default when that is evaluated.
#[test]
fn fact_fields_and_dynamic_defaults_may_read_a_later_global() {
    let (mut engine, errors) = load(
        "(deffacts d (p ?*late*) (q (+ 1 ?*late*)) (t))
         (deftemplate u (slot x (default-dynamic ?*late*)))
         (deffacts e (u))
         (defglobal ?*late* = 3)
         (defrule r (p ?p) (q ?q) (u (x ?x)) => (printout t ?p \" \" ?q \" \" ?x crlf))",
    );
    assert!(errors.is_empty(), "{errors:?}");
    engine.reset().unwrap();
    assert_eq!(output(&mut engine), "3 4 3\n");
}

/// CLIPS 6.30 reports `[EXPRNPSR3]` for each.
#[test]
fn conditions_cannot_call_an_unknown_function() {
    for condition in [
        "(test (nosuch 1))",
        "(a ?x&:(nosuch ?x))",
        "(a =(nosuch 1))",
        "(not (a ?x&:(or (nosuch ?x) TRUE)))",
    ] {
        let (engine, errors) = load(&format!("(defrule r {condition} =>)"));
        assert!(
            matches!(&errors[..], [error] if error.contains("[EXPRNPSR3]")
                && error.contains("nosuch")),
            "{condition}: {errors:?}"
        );
        assert!(engine.rules().is_empty(), "{condition}");
    }
}

/// A construct evaluated during a load can only `build` from a top-level
/// assertion, which owns no unfinished construct.
#[test]
fn an_assertion_between_constructs_can_build_what_the_next_ones_use() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(defmodule A (export ?ALL))
             (assert (built (build \"(deffunction helper () 4)\")))
             (assert (value (helper)))
             (defrule show (value ?x) => (printout t ?x crlf))",
        )
        .unwrap();
    engine.set_focus("A").unwrap();
    assert_eq!(output(&mut engine), "4\n");

    let errors = engine
        .load_str("(defglobal ?*g* = (build \"(deffunction other () 4)\"))")
        .unwrap_err();
    assert!(
        matches!(&errors[..], [LoadError::Compile(message)]
            if message.contains("during source loading")),
        "{errors:?}"
    );
}
