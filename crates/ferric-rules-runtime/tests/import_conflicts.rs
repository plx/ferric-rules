//! Definitions that make a module see one name twice (CSTRCPSR3). Which programs
//! CLIPS 6.30 rejects is covered by the `528_*` corpus cases.

use ferric_rules_runtime::{Engine, EngineConfig, EngineError, RunLimit};

fn engine(source: &str) -> Engine {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(source)
        .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    engine
}

fn errors(engine: &mut Engine, source: &str) -> Vec<String> {
    engine
        .load_str(source)
        .err()
        .unwrap_or_default()
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// What evaluating and printing `expression` writes to `t`.
fn print(engine: &mut Engine, expression: &str) -> String {
    engine.clear_output_channel("t");
    engine
        .eval_str(&format!("(printout t {expression})"))
        .unwrap_or_else(|error| panic!("{expression}: {error}"));
    engine.get_output("t").unwrap_or_default().to_owned()
}

fn assert_refused(engine: &mut Engine, source: &str, what: &str) {
    let errors = errors(engine, source);
    let expected = format!("[CSTRCPSR3] Cannot define {what} because of an import/export conflict");
    assert!(
        matches!(errors.as_slice(), [error] if error.contains(&expected)),
        "{source}: {errors:?}"
    );
}

#[test]
fn a_refused_definition_leaves_nothing_behind() {
    let mut engine = engine(
        "(defmodule A (export ?ALL))
         (deffunction A::f () a)
         (deftemplate A::t (slot x))
         (defglobal A ?*g* = a)
         (defmethod A::m ((?n INTEGER)) a)
         (deffacts A::d (p 1))
         (defmodule B (import A ?ALL))",
    );
    for (source, what) in [
        ("(deffunction B::f () b)", "deffunction f"),
        ("(deftemplate B::t (slot y))", "deftemplate t"),
        ("(defglobal B ?*g* = b)", "defglobal g"),
        ("(defgeneric B::m)", "defgeneric m"),
        ("(defmethod B::m ((?n SYMBOL)) b)", "defgeneric m"),
        ("(deftemplate B::p (slot y))", "deftemplate p"),
    ] {
        assert_refused(&mut engine, source, what);
    }
    engine.load_str("(deffunction B::look () 1)").unwrap();
    assert_eq!(engine.current_module(), "B");
    assert_eq!(
        print(&mut engine, "(f) (deftemplate-slot-names t) ?*g* (m 1)"),
        "a(x)aa"
    );
    assert_eq!(
        print(&mut engine, "(get-deftemplate-list) (get-defglobal-list)"),
        "()()"
    );
    // A definition of the module that has the name is no conflict.
    engine.load_str("(deffunction A::f () again)").unwrap();
    assert_eq!(print(&mut engine, "(f)"), "again");
}

#[test]
fn a_refused_defmodule_does_not_exist() {
    let mut engine = engine(
        "(defmodule A (export ?ALL)) (defglobal A ?*g* = 1)
         (defmodule B (export ?ALL)) (defglobal B ?*g* = 2)",
    );
    let errors = errors(
        &mut engine,
        "(defmodule C (import A ?ALL) (import B defglobal g)) (defrule C::r =>)",
    );
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors[0].contains(
            "[CSTRCPSR3] Cannot define defmodule C because of an import/export conflict caused by the defglobal g."
        ) && errors[1].contains("[PRNTUTIL1] Unable to find defmodule C."),
        "{errors:?}"
    );
    assert_eq!(engine.current_module(), "B");
    engine
        .load_str("(defmodule C (import A ?ALL) (import B deffunction ?ALL))")
        .unwrap();
}

#[test]
fn a_refused_definition_of_main_changes_nothing() {
    let mut engine = engine("(defmodule A (export ?ALL)) (deffunction A::f () a)");
    for (source, refused) in [
        // `f` is imported only after the import that needs it.
        (
            "(defmodule MAIN (export ?ALL) (import MAIN deffunction f) (import A ?ALL))",
            "[MODULPSR1] Module MAIN does not export the deffunction f.",
        ),
        (
            "(defmodule MAIN (export ?ALL) (import MAIN ?ALL) (import NO ?ALL))",
            "[PRNTUTIL1] Unable to find defmodule NO.",
        ),
        // MAIN has no export list yet.
        (
            "(defmodule B (import MAIN ?ALL))",
            "[MODULPSR1] Module MAIN does not export any constructs.",
        ),
    ] {
        let errors = errors(&mut engine, source);
        assert!(
            matches!(errors.as_slice(), [error] if error.contains(refused)),
            "{source}: {errors:?}"
        );
        assert_eq!(engine.current_module(), "A");
    }
    engine
        .load_str("(defmodule MAIN (export ?ALL) (import A ?ALL) (import MAIN deffunction f))")
        .unwrap();
    assert_eq!(print(&mut engine, "(f)"), "a");
}

#[test]
fn a_definition_that_waited_for_a_function_is_checked_again() {
    // CLIPS has no forward references. `B::f` waits for `later`, so `A::f` comes
    // first and `B::f` is the one refused.
    let mut engine = Engine::new(EngineConfig::default());
    assert_refused(
        &mut engine,
        "(defmodule A (export ?ALL))
         (defmodule B (import A ?ALL))
         (deffunction B::f () (later))
         (deffunction A::f () a)
         (deffunction B::later () b)",
        "deffunction f",
    );
    assert_eq!(print(&mut engine, "(f) (later)"), "ab");
}

#[test]
fn a_function_that_waits_for_another_can_be_imported_by_name() {
    // `A::f`, `A::h` and `B::g` call each other across modules, and `C` imports
    // through `B`.
    let mut engine = engine(
        "(defmodule A (export ?ALL))
         (deffunction A::f (?x) (B::g ?x))
         (defmethod A::h ((?x INTEGER)) (B::g ?x))
         (defmodule B (import A deffunction f) (import A defgeneric h) (export ?ALL))
         (defmodule C (import B deffunction f))
         (deffunction B::g (?x) (+ ?x 1))",
    );
    assert_eq!(print(&mut engine, "(f 1)"), "2");
    engine
        .load_str("(defmodule B2 (import A defgeneric h))")
        .unwrap();
    assert_eq!(print(&mut engine, "(h 2)"), "3");

    // It has to be exported, and a rule that waits defines nothing to import.
    for (export, import) in [("?NONE", "deffunction f"), ("?ALL", "deffunction r")] {
        let mut engine = Engine::new(EngineConfig::default());
        let source = format!(
            "(defmodule A (export {export}))
             (deffunction A::f () (g))
             (defrule A::r => (g))
             (defmodule B (import A {import}))
             (deffunction A::g () 1)"
        );
        let errors = errors(&mut engine, &source);
        assert!(
            matches!(errors.as_slice(), [error] if error.contains("[MODULPSR1] Module A does not export")),
            "{source}: {errors:?}"
        );
    }
}

#[test]
fn modules_that_do_not_see_each_other_have_a_relation_each() {
    let mut engine = engine(
        "(defmodule A) (deffacts A::d (p 1))
         (defmodule B) (defrule B::r (declare (auto-focus TRUE)) (p ?x) => (printout t ?x))",
    );
    assert_eq!(
        print(&mut engine, "(get-deftemplate-list *)"),
        "(MAIN::initial-fact A::p B::p)"
    );
    engine.clear_output_channel("t");
    engine.reset().unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.get_output("t"), None);
    for (module, facts) in [("A", "f-1     (p 1)\nFor a total of 1 fact.\n"), ("B", "")] {
        engine
            .eval_str(&format!("(set-current-module {module})"))
            .unwrap();
        engine.clear_output_channel("t");
        engine.eval_str("(facts)").unwrap();
        assert_eq!(
            engine.get_output("t").unwrap_or_default(),
            facts,
            "{module}"
        );
    }
}

#[test]
fn a_host_assertion_declares_only_a_new_relation() {
    let mut engine = engine(
        "(defmodule A (export ?ALL))
         (defmodule B (import A ?ALL)) (deffacts B::d (p 1))",
    );
    engine.load_str("(deffunction A::here () 1)").unwrap();
    // `p` belongs to B, which A does not see. B would see one of A beside it.
    for (relation, expected) in [
        (
            "p",
            "relation `p` belongs to module `B` and is not visible from module `A`; use `B::p`",
        ),
        (
            "A::p",
            "[CSTRCPSR3] Cannot define implied deftemplate p because of an import/export conflict.",
        ),
    ] {
        let error = engine.assert_ordered(relation, 2_i64).unwrap_err();
        assert!(
            matches!(&error, EngineError::InvalidHostValue(message) if message == expected),
            "{error}"
        );
    }
    engine.assert_ordered("B::p", 2_i64).unwrap();
    engine.assert_ordered("q", 2_i64).unwrap();
    assert_eq!(
        print(&mut engine, "(get-deftemplate-list *)"),
        "(MAIN::initial-fact A::q B::p)"
    );
    assert_refused(
        &mut engine,
        "(defrule A::r (p ?) =>)",
        "implied deftemplate p",
    );
}

#[test]
#[allow(clippy::too_many_lines)] // One table of sources.
fn a_rejected_construct_declares_the_relations_before_the_error() {
    // The relations are those that CLIPS 6.30 lists after the same source.
    for (source, relations) in [
        (
            "(defrule r (a 1) => (assert (b 1)) (prinout t x) (assert (c 1)))",
            "a b",
        ),
        ("(defrule r (a ?x&:(nofun ?x)) (b 1) =>)", "a"),
        ("(defrule r (a 1) (p 1) (b 1) =>)", "a"),
        ("(defrule r (a 1) (p (t 1)) (b 1) =>)", "a"),
        ("(defrule r (a 1) (p (s 1 2)) (b 1) =>)", "a"),
        ("(defrule r (a 1) (b (s 1)) (c 1) =>)", "a b"),
        ("(defrule r (a 1) (b $?x&y) (c 1) =>)", "a b"),
        ("(defrule r (a 1) (p (s ?x&$?y)) (b 1) =>)", "a"),
        ("(defrule r (a 1) (b y&z) (c 1) =>)", "a b c"),
        ("(defrule r (a 1) (MAIN::b (s 1)) (c 1) =>)", "a"),
        ("(defrule r (a 1) (MAIN::b 1) (c 1) => (nofun))", "a"),
        (
            "(deffunction f () (assert (a 1)) (assert (MAIN::b 1)) (assert (c 1)) (nofun))",
            "a",
        ),
        (
            "(defrule r (a 1) => (assert (b (nth$ (assert (c 1))))) (assert (d 1)))",
            "a b c",
        ),
        ("(defrule r (a 1) => (printout t ?x) (assert (b 1)))", "a b"),
        (
            "(defrule r (a 1) => (printout t ?*x*) (assert (b 1)))",
            "a b",
        ),
        ("(defrule r (a 1) => (break) (assert (b 1)))", "a"),
        ("(defrule r (a 1) (test (return 1)) (b 1) =>)", "a"),
        (
            "(defrule r (declare (salience (nofun (assert (a 1))))) (b 1) =>)",
            "",
        ),
        (
            "(deffunction f () (assert (a 1)) (one) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f (?x) (assert (a 1)) (f) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f () (assert (a 1)) (f) (nofun) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f () (loop-for-count (?i 2) (bind ?i 1)) (assert (a 1)))",
            "",
        ),
        (
            "(deffunction f () (do-for-fact ((?f p)) TRUE (bind ?f 1)) (assert (a 1)))",
            "",
        ),
        (
            "(deffunction f () (bind ?*x* (assert (a 1))) (assert (b 1)))",
            "",
        ),
        ("(deffunction f () (modify 1 (s 2)) (assert (a 1)))", ""),
        (
            "(deffunction f () (any-factp ((?f q)) TRUE) (assert (q 1)))",
            "",
        ),
        ("(deffunction g () (assert (a 1)))", ""),
        (
            "(defmethod m ((?x INTEGER (nofun)) (?y (assert (a 1)))) (assert (b 1)))",
            "",
        ),
        (
            "(defmethod m ((?x INTEGER (assert (a 1))) (?y (> ?z 1))) (assert (b 1)))",
            "a",
        ),
        ("(defmethod g 2 ((?x INTEGER)) (assert (a 1)))", ""),
        ("(deffacts d (a 1) (p (t 1)) (b 1))", "a"),
        ("(deffacts d (a 1) (p (i x)) (b 1))", "a"),
        ("(deffacts d (a 1) (p (m = 3)) (b 1))", "a"),
        ("(deffacts d (a 1) (NO::b 1) (c 1))", "a"),
        ("(deffacts d (a ?x) (b 1))", "a b"),
        (
            "(defglobal ?*g* = (assert (a 1)) ?*h* = (nofun) ?*i* = (assert (b 1)))",
            "a",
        ),
        (
            "(deftemplate t (slot s (default (nofun))) (slot u (default-dynamic (assert (a 1)))))",
            "",
        ),
        ("(assert (a 1) (p (i x)) (b 1))", "a"),
        (
            "(deffunction f () (assert (p (m =(+ 1 2)))) (assert (a 1)) (assert (p (m = 3))) (assert (b 1)))",
            "a",
        ),
        (
            "(defrule r (a 1) => (assert (b 1) (NO::c 1)) (assert (d 1)))",
            "a b",
        ),
        (
            "(defmethod m ((?x INTEGER (assert (a 1)))) (assert (NO::b 1)) (assert (c 1)))",
            "a",
        ),
        (
            "(defglobal ?*g* = (progn (assert (a 1)) (assert (NO::b 1)) (assert (c 1))))",
            "a",
        ),
        ("(assert (a 1) (NO::b 1) (c 1))", "a"),
        ("(assert (p (if x then y)) (a 1) (p (i x)) (b 1))", "a"),
        // The new function replaces an extension of Ferric with two arguments.
        (
            "(deffunction atan2 (?y) (atan2 1) (assert (a 1)) (nofun) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f () (loop-for-count (?i 2) (bind ?i 1) (assert (a 1))) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f () (progn$ (?i (create$ 1)) (if TRUE then (bind ?i 1)) (assert (a 1))) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f () (do-for-fact ((?f p)) TRUE (bind ?f 1) (assert (a 1))) (assert (b 1)))",
            "a",
        ),
        (
            "(defrule r (test (do-for-fact ((?f p)) TRUE (bind ?f 1) (assert (a 1)))) (b 1) =>)",
            "a",
        ),
        (
            "(deffunction f () (any-factp ((?f p)) (progn (bind ?x 1) (assert (a 1)))) (assert (b 1)))",
            "a",
        ),
        (
            "(defmethod m ((?x INTEGER (progn (bind ?y 1) (assert (a 1)))) (?z (assert (b 1)))))",
            "a",
        ),
        (
            "(deffunction f () (assert (a 1)) (assert) (assert (b 1)))",
            "a",
        ),
        (
            "(defrule r (a 1) => (bind 3 (assert (b 1))) (assert (c 1)))",
            "a",
        ),
        (
            "(defrule r (a 1) => (bind) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f (?x) (switch ?x (case 1 then (assert (a 1))) (case 1 then (assert (b 1)))))",
            "a",
        ),
        (
            "(deffunction f (?x) (switch ?x (case (assert (a 1)) then (assert (b 1))) (case (assert (a 1)) then (assert (c 1)))))",
            "a b",
        ),
        (
            "(deffunction f () (assert (a 1)) (HID::hf) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f () (assert (a 1) (initial-fact (assert (b 1))) (c 1)))",
            "a",
        ),
        (
            "(defrule r (a 1) (initial-fact 1) (b 1) =>)",
            "a",
        ),
        (
            "(deffacts d (a 1) (initial-fact 1) (b 1))",
            "a",
        ),
        (
            "(deffunction f () (assert (p (s (assert (a 1)) (assert (b 1))))) (assert (c 1)))",
            "a",
        ),
        (
            "(deffunction f () (assert (p (i (create$ (assert (a 1)))))) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f () (assert (p (m (assert (a 1)) = 3))) (assert (b 1)))",
            "a",
        ),
        (
            "(deffunction f () (modify 1 (s = 2)) (assert (a 1)))",
            "",
        ),
        (
            "(defrule r ?f <- (p) => (modify ?f (m (assert (a 1)) = 3)) (assert (b 1)))",
            "a",
        ),
        (
            "(deffacts d (a (assert (b 1)) (if TRUE then (return 1)) (assert (c 1))) (d 1))",
            "a b",
        ),
        (
            "(deffunction f () (return (assert (a 1)) (assert (b 1))) (assert (c 1)))",
            "a",
        ),
        (
            "(defrule r => (while TRUE do (assert (a 1)) (break (assert (b 1)))))",
            "a",
        ),
    ] {
        check_declared(source, relations);
    }
}

/// Load `source`, which has one error, and compare the relations that are declared
/// then.
fn check_declared(source: &str, relations: &str) {
    let mut engine = engine(
        "(deftemplate p (slot s) (slot i (type INTEGER)) (multislot m) (multislot if))
         (deffunction one (?x) ?x)
         (defmethod g 1 ((?x INTEGER)) 1)
         (defmodule HID)
         (deffunction HID::hf () 1)
         (deffunction MAIN::two () 2)",
    );
    let errors = errors(&mut engine, source);
    assert_eq!(errors.len(), 1, "{source}: {errors:?}");
    assert_eq!(
        print(
            &mut engine,
            "(delete-member$ (get-deftemplate-list) initial-fact p)"
        ),
        format!("({relations})"),
        "{source}"
    );
}

#[test]
fn a_construct_with_a_syntax_error_declares_the_relations_before_it() {
    // The relations are those that CLIPS 6.30 lists after the same source.
    for (source, relations) in [
        ("(defrule r (a 1) => (assert (b 1)) (if))", "a b"),
        ("(defrule r (a 1) (b (assert (c 1))) => (assert (d 1)))", "a b"),
        ("(defrule r (a 1) (not (and (b 1) (c 1 &))) (d 1) =>)", "a b c"),
        ("(defrule r (a 1) (exists) (b 1) =>)", "a"),
        ("(defrule r (a 1) ?f <- (b 1) ?f (c 1) =>)", "a b"),
        ("(defrule r (a 1) (b 1))", "a b"),
        ("(defrule r (a ?x&:(and (assert (b 1)) (while (assert (c 1))))) (d 1) =>)", "a b c"),
        ("(defrule r (test (or (assert (a 1)) (switch 1 x (assert (b 1))))) (c 1) =>)", "a"),
        ("(defrule r (declare (salience (progn (assert (a 1)) ()))) (b 1) =>)", "a"),
        ("(defrule r (declare (salience (nofun))) (a 1) => (if))", ""),
        ("(defrule HID::r (declare (salience (progn (set-current-module MAIN) 1))) (a 1) => (if))", "a"),
        ("(deffunction f () (if (assert (a 1)) (assert (b 1))))", "a"),
        ("(deffunction f () (if (assert (a 1)) then (assert (b 1)) () (assert (c 1))))", "a b"),
        ("(deffunction f () (while (assert (a 1))))", "a"),
        ("(deffunction f () (while (assert (a 1)) do (break) (assert (b 1)) ()))", "a b"),
        ("(deffunction f () (loop-for-count (?i 1 (progn (assert (a 1)) 2) (assert (b 1))) do (assert (c 1))))", "a"),
        ("(deffunction f () (loop-for-count (?i (progn (assert (a 1)) ())) do (assert (b 1))))", "a"),
        ("(deffunction f () (progn$ (?i (assert (a 1)) (assert (b 1))) (assert (c 1))))", "a"),
        ("(deffunction f () (foreach ?i (assert (a 1)) (assert (b 1)) () (assert (c 1))))", "a b"),
        ("(deffunction f () (switch (assert (a 1)) (case (assert (b 1)) (assert (c 1)))))", "a b"),
        ("(deffunction f () (switch 1 (default (assert (a 1))) (case 1 then (assert (b 1)))))", "a"),
        ("(deffunction f () (any-factp ((?f p)) (assert (a 1)) (assert (b 1))))", "a"),
        ("(deffunction f () (do-for-fact ((?f p) (?f p)) (assert (a 1))))", ""),
        ("(deffunction f () (assert (a (assert (b 1)) (if (assert (c 1)))) (d 1)))", "a b c"),
        ("(deffunction f () (assert (p (m (assert (a 1)) ()) (s (assert (b 1))))))", "a"),
        ("(deffunction f () (modify 1 (m (assert (a 1)) ())))", ""),
        ("(deffunction f () (assert (a 1)) (nofun) (assert (b 1)) (if))", "a"),
        ("(deffunction f (?x ?x) (assert (a 1)))", ""),
        ("(defmethod m ((?x INTEGER (assert (a 1))) (?y (assert (b 1)) INTEGER)) (assert (c 1)))", "a b"),
        ("(defmethod m ((?x INTEGER (assert (a 1)))) (assert (b 1)) (if) (assert (c 1)))", "a b"),
        ("(defmethod m ((?x INTEGER (assert (a 1))) (?y NOCLASS (assert (b 1)))) (if))", "a"),
        ("(defmethod m ((?x NOCLASS (assert (a 1)))) (if))", ""),
        ("(defglobal ?*g* = (assert (a 1)) ?*h* = (progn (assert (b 1)) ()) ?*i* = (assert (c 1)))", "a b"),
        ("(deftemplate t (slot s (default-dynamic (assert (a 1)))) (slot u (default-dynamic (progn (assert (b 1)) ()))))", "a b"),
        ("(deftemplate t (slot s (default-dynamic (nofun))) (slot u (default-dynamic (progn (assert (b 1)) ()))))", ""),
        ("(deftemplate t (multislot s (default (assert (a 1)) (one) (assert (b 1)) ())))", "a"),
        ("(deftemplate t (multislot s (default (assert (a 1)) (one (assert (b 1)) ()))))", "a b"),
        ("(deffacts d (a 1) (b (assert (c 1)) (if (assert (d 1)))) (e 1))", "a b c d"),
        ("(deffacts d (a (one 1) (while (assert (b 1)))) (c 1))", "a b"),
        ("(deffacts d (p (if 1) (m (assert (a 1)) ())) (b 1))", "a"),
        ("(deffacts d (a 1) (not 1) (b 1))", "a"),
        ("(assert (a (assert (b 1)) ()) (c 1))", "a b"),
    ] {
        check_declared(source, relations);
    }
}

#[test]
fn globals_before_a_syntax_error_are_defined() {
    let mut engine = engine("(defglobal ?*a* = 1)");
    let errors = errors(
        &mut engine,
        "(defglobal ?*a* = 2 ?*b* = (+ ?*a* 1) ?*c* = (progn (assert (r 1)) (if)) ?*d* = 4)",
    );
    assert!(
        matches!(errors.as_slice(), [error] if error.contains("missing condition in (if ...)")),
        "{errors:?}"
    );
    assert_eq!(
        print(&mut engine, "?*a* ?*b* (get-defglobal-list)"),
        "23(a b)"
    );
    assert_eq!(print(&mut engine, "(any-factp ((?f r)) TRUE)"), "FALSE");
}

/// CLIPS checks the classes of a parameter where it reads them.
#[test]
fn a_refused_class_leaves_the_relations_of_earlier_queries() {
    for (source, relations) in [
        (
            "(defmethod m ((?x INTEGER (assert (a 1))) (?y NOCLASS (assert (b 1)))) (assert (c 1)))",
            "a",
        ),
        (
            "(defmethod m ((?x INTEGER (assert (a 1))) (?y (assert (b 1))) (?z INTEGER INTEGER)) 1)",
            "a b",
        ),
        (
            "(defmethod m ((?x INTEGER (assert (a 1))) ($?y NUMBER INTEGER (assert (b 1)))) 1)",
            "a",
        ),
        (
            "(defmethod m ((?x (progn (nofun) (assert (a 1)))) (?y NOCLASS)) 1)",
            "",
        ),
        ("(defmethod if ((?x (assert (a 1))) (?y NOCLASS)) 1)", ""),
        ("(defmethod HID::hf ((?x (assert (a 1))) (?y NOCLASS)) 1)", ""),
    ] {
        check_declared(source, relations);
    }
}

#[test]
fn a_default_that_is_not_read_to_its_end_is_not_evaluated() {
    let mut engine = engine("(deftemplate unused (slot v (default 1)))");
    for (source, error, facts) in [
        (
            "(deftemplate t (slot a (default (assert (a 1)))) (multislot b (default (assert (b 1)) (if))))",
            "missing condition in (if ...)",
            1,
        ),
        (
            "(deftemplate t (slot a (default (assert (c 1)) ?NONE)))",
            "?NONE and ?DERIVE must be the entire static default",
            1,
        ),
        // CLIPS compares the default with the type once it has read the slot.
        (
            "(deftemplate t (slot a (type INTEGER) (default (progn (assert (d 1)) x)) (range)))",
            "range requires two endpoints",
            2,
        ),
        // The default comes after an error that the loader finds.
        (
            "(deftemplate t (slot a) (slot a (default (assert (e 1))) (range)))",
            "[PRNTUTIL5]",
            2,
        ),
        (
            "(deftemplate unused (slot a (default (assert (f 1)) (if))))",
            "missing condition in (if ...)",
            2,
        ),
    ] {
        let errors = errors(&mut engine, source);
        assert!(
            matches!(errors.as_slice(), [found] if found.contains(error)),
            "{source}: {errors:?}"
        );
        assert_eq!(engine.facts().unwrap().count(), facts, "{source}");
    }
}

#[test]
fn a_relation_after_an_error_does_not_conflict() {
    let mut engine = Engine::new(EngineConfig::default());
    let errors = errors(
        &mut engine,
        "(defmodule A (export ?ALL))
         (defmodule B (import A ?ALL))
         (defrule A::r (go) => (prinout t x) (assert (q 1)))
         (deftemplate B::q (slot s))
         (deffacts B::d (q (s 1)))
         (defrule B::b (declare (auto-focus TRUE)) (q (s ?x)) => (printout t ?x))",
    );
    assert!(
        matches!(errors.as_slice(), [error] if error.contains("[EXPRNPSR3]")),
        "{errors:?}"
    );
    assert_eq!(
        print(&mut engine, "(get-deftemplate-list *)"),
        "(MAIN::initial-fact A::go B::q)"
    );
    engine.clear_output_channel("t");
    engine.reset().unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.get_output("t"), Some("1"));
}

#[test]
fn a_construct_that_waits_declares_relations_when_it_is_defined() {
    // Until `later` comes, the engine is as CLIPS leaves it after rejecting `f`.
    let modules = "(defmodule A (export ?ALL)) (defmodule B (import A ?ALL))";
    let waiting = "(deffunction A::f () (assert (go 1)) (later) (assert (q 1))
                     (any-factp ((?x q)) TRUE))";
    let mut engine = engine(&format!(
        "{modules} {waiting} (deftemplate A::t (slot s)) (deffunction A::later () 1)"
    ));
    assert_eq!(print(&mut engine, "(get-deftemplate-list)"), "(go t q)");

    let mut engine = Engine::new(EngineConfig::default());
    let source =
        format!("{modules} {waiting} (deftemplate B::q (slot s)) (deffunction A::later () 1)");
    assert_refused(&mut engine, &source, "implied deftemplate q");
    assert_eq!(
        print(&mut engine, "(get-deftemplate-list *)"),
        "(MAIN::initial-fact A::go B::q)"
    );

    // Another definition of `f` replaces the one that waits.
    let mut engine = Engine::new(EngineConfig::default());
    let source = format!("{modules} {waiting} (deffunction A::f () 2) (deffunction A::later () 1)");
    engine.load_str(&source).unwrap();
    assert_eq!(print(&mut engine, "(get-deftemplate-list)"), "(go)");
}

#[cfg(feature = "serde")]
#[test]
fn a_restored_engine_finds_the_same_conflicts() {
    use ferric_rules_runtime::SerializationFormat;

    let original = engine(
        "(defmodule A (export ?ALL)) (deffacts A::d (p 1)) (deffunction A::f () a)
         (defmodule B (export ?ALL)) (deffacts B::d (p 2))
         (defmodule C (import A ?ALL))",
    );
    for &format in SerializationFormat::ALL {
        let bytes = original.serialize(format).unwrap();
        let mut restored = Engine::deserialize(&bytes, format).unwrap();
        assert_eq!(
            print(&mut restored, "(get-deftemplate-list *)"),
            "(MAIN::initial-fact A::p B::p)"
        );
        assert_refused(&mut restored, "(deffunction C::f () c)", "deffunction f");
        assert_refused(
            &mut restored,
            "(deftemplate C::p (slot x))",
            "deftemplate p",
        );
        let errors = errors(
            &mut restored,
            "(defmodule D (import A ?ALL) (import B ?ALL))",
        );
        assert!(
            errors.len() == 1 && errors[0].contains("caused by the deftemplate p"),
            "{errors:?}"
        );
        restored.load_str("(defrule C::r (p ?x) =>)").unwrap();
    }
}

/// CLIPS 6.30 refuses each of these the same way (MODULPSR1).
#[test]
fn a_module_imports_only_what_is_there() {
    const MODULES: &str = "(defmodule A (export deftemplate shown early) (export deffunction ?ALL))
         (deftemplate A::shown (slot v))
         (deftemplate A::hidden (slot v))
         (deffunction A::f () 1)
         (defmethod A::g () 1)";
    for (import, what) in [
        ("A deftemplate nosuch", "the deftemplate nosuch"),
        ("A deftemplate early", "the deftemplate early"),
        ("A deftemplate early shown", "the deftemplate early"),
        ("A deftemplate shown hidden", "the deftemplate hidden"),
        ("A deftemplate A::shown", "the deftemplate A::shown"),
        ("A deffunction g", "the deffunction g"),
        ("A defgeneric g", "the defgeneric g"),
        ("A defglobal ?ALL", "any defglobal constructs"),
    ] {
        let mut engine = engine(MODULES);
        let errors = errors(&mut engine, &format!("(defmodule C (import {import}))"));
        let expected = format!("[MODULPSR1] Module A does not export {what}. at line 1, column 14");
        assert_eq!(errors.len(), 1, "{import}: {errors:?}");
        assert!(errors[0].contains(&expected), "{import}: {errors:?}");
        assert_eq!(engine.current_module(), "A", "{import}");
    }
    for import in [
        "A deftemplate shown",
        // Only the last name has to be exported.
        "A deftemplate hidden shown",
        "A deffunction f",
        "A deffunction ?ALL",
        "A defglobal ?NONE",
        "A ?NONE",
        "A ?ALL",
    ] {
        let mut engine = engine(MODULES);
        engine
            .load_str(&format!("(defmodule C (import {import}))"))
            .unwrap_or_else(|errors| panic!("{import}: {errors:?}"));
        assert_eq!(engine.current_module(), "C", "{import}");
    }
}
