//! Names a deffunction, defgeneric or defmethod may take, against CLIPS 6.30.

use ferric_rules_runtime::{Engine, EngineConfig, RunLimit};

fn load_error(source: &str) -> String {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(source)
        .expect_err(source)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn output(source: &str) -> String {
    let mut engine = Engine::with_rules(source).unwrap();
    engine.run(RunLimit::Count(100)).unwrap();
    assert!(engine.action_diagnostics().is_empty(), "{source}");
    engine.get_output("t").unwrap_or_default().to_owned()
}

#[test]
fn callables_cannot_take_reserved_names() {
    for (source, diagnostic) in [
        ("(deffunction time () 42)", "[DFFNXPSR2]"),
        ("(deffunction if () 1)", "[DFFNXPSR2]"),
        ("(deffunction any-factp () 1)", "[DFFNXPSR2]"),
        ("(deffunction call-next-method () 1)", "[DFFNXPSR2]"),
        ("(deffunction MAIN::time () 1)", "[DFFNXPSR2]"),
        ("(deffunction defrule () 1)", "[DFFNXPSR1]"),
        ("(deffunction defclass () 1)", "[DFFNXPSR1]"),
        ("(defgeneric progn)", "[GENRCPSR16]"),
        ("(defgeneric deftemplate)", "[GENRCPSR3]"),
        ("(defmethod assert ((?x INTEGER)) 1)", "[GENRCPSR16]"),
        ("(defmethod defglobal ((?x INTEGER)) 1)", "[GENRCPSR3]"),
        // CLIPS runs these; Ferric does not overload system functions.
        (
            "(defmethod + ((?a STRING) (?b STRING)) (str-cat ?a ?b))",
            "defining methods for the system function `+` is not supported",
        ),
    ] {
        let error = load_error(source);
        assert!(error.contains(diagnostic), "{source}: {error}");
    }
    for source in [
        "(deffunction defrules () 1)",
        "(defgeneric str-cat)",
        "(defgeneric floor)",
        "(deffunction get-defmodule-list () MAIN)",
    ] {
        Engine::with_rules(source).unwrap();
    }
}

#[test]
fn a_visible_definition_replaces_a_function_that_clips_lacks() {
    assert_eq!(
        output(
            r#"(deffunction ceiling (?x) (integer (+ ?x 0.999)))
               (deffunction atan2 (?y) (if (> ?y 0) then (atan2 (- ?y 1)) else (str-cat at ?y)))
               (deffunction println ($?x) (printout t "[" (implode$ ?x) "]"))
               (defmethod floor ((?x STRING)) (str-cat "f-" ?x))
               (defmethod floor ((?x INTEGER) (?y INTEGER)) (div ?x ?y))
               (defrule r =>
                 (println (ceiling 2.0005) (atan2 2) (floor "s") (floor (expand$ (create$ 7 2))))
                 (printout t " " (funcall ceiling 2.0005) (sort floor 5 9) crlf))"#
        ),
        "[2 \"at0\" \"f-s\" 3] 2(9 5)\n"
    );
    // Only where the definition is visible.
    assert_eq!(
        output(
            r#"(defmodule A (export ?ALL))
               (deffunction floor (?x) a-floor)
               (defmodule B (import A ?ALL))
               (defrule r => (printout t (floor 1.5) " "))
               (defmodule C)
               (defrule r => (printout t (floor 1.5) crlf))
               (defmodule MAIN)
               (defrule start => (focus B C))"#
        ),
        "a-floor 1\n"
    );
    assert_eq!(
        output("(defrule r => (println (ceiling 2.1) (floor 2.1) (atan2 0.0 1.0)))"),
        "320.0\n"
    );
}

#[test]
fn duplicate_parameter_names_are_rejected_before_the_definition_is_replaced() {
    let mut engine = Engine::new(EngineConfig::default());
    engine.load_str("(deffunction f (?x) old)").unwrap();
    for source in [
        "(deffunction f (?x ?x) new)",
        "(deffunction f (?x $?x) new)",
        "(deffunction f (?a ?b ?a) new)",
        "(defmethod g ((?x INTEGER) (?x STRING)) 1)",
    ] {
        let errors = engine.load_str(source).expect_err(source);
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains("[PRCCODE7]")),
            "{source}: {errors:?}"
        );
    }
    engine
        .load_str("(defrule r => (printout t (f 1) crlf))")
        .unwrap();
    engine.reset().unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.get_output("t"), Some("old\n"));
}
