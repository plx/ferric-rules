//! Ferric's extension over CLIPS 6.30: a deffunction, defmethod or defrule may
//! call a function that the same load defines later. It takes effect with that
//! function, and nothing that is evaluated during the load can use it earlier.

use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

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

fn loaded(source: &str) -> Engine {
    let (engine, errors) = load(source);
    assert!(errors.is_empty(), "{errors:?}");
    engine
}

/// The names the errors report as undeclared, in order.
fn undeclared(errors: &[String]) -> Vec<&str> {
    errors
        .iter()
        .map(|error| {
            error
                .split_once("[EXPRNPSR3] Missing function declaration for ")
                .and_then(|(_, rest)| rest.split_once(' '))
                .unwrap_or_else(|| panic!("{errors:?}"))
                .0
        })
        .collect()
}

fn output(engine: &mut Engine) -> &str {
    let result = engine.run(RunLimit::Count(20)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty());
    engine.get_output("t").unwrap_or_default()
}

#[test]
fn callers_take_effect_with_the_function_they_wait_for() {
    let mut engine = loaded(
        "(defglobal ?*g* = 0 ?*n* = 0)
         (defrule r (a ?x&:(big ?x)) => (printout t (top ?x) \" \" ?*g* \" \" ?*n* crlf))
         (deffunction top (?x) (kind (twice ?x)))
         (defmethod kind ((?x INTEGER (big ?x))) (str-cat big- ?x))
         (defmethod kind ((?x INTEGER)) (str-cat small- ?x))
         (deffunction twice (?x) (+ ?x ?x))
         (defglobal ?*unused* = (bind ?*n* (length$ (get-defrule-list))))
         (deffunction big (?x) (> ?x 4))
         (defglobal ?*set* = (bind ?*g* (top 1)))
         (assert (a 1) (a 5))",
    );
    // The rule is not defined yet when `?*n*` is set; `top` is when `?*g*` is.
    assert_eq!(output(&mut engine), "big-10 small-2 0\n");
}

#[test]
fn expressions_evaluated_before_the_function_exists_are_rejected() {
    for form in [
        "(assert (p (caller)))",
        "(deffacts d (p (caller)))",
        "(defglobal ?*g* = (caller))",
        "(deftemplate t (slot x (default (caller))))",
        "(deftemplate t (slot x (default-dynamic (caller))))",
        "(defrule s (declare (salience (caller))) =>)",
        "(assert (p (late)))",
        "(defrule s (declare (salience (late))) =>)",
    ] {
        let (mut engine, errors) = load(&format!(
            "(deffunction caller () (late)) {form} (deffunction late () 3)
             (defrule r => (printout t (caller) crlf))"
        ));
        assert!(
            matches!(&errors[..], [error] if error.contains("caller") || error.contains("late")),
            "{form}: {errors:?}"
        );
        assert_eq!(output(&mut engine), "3\n", "{form}");
    }
}

#[test]
fn mutually_recursive_callables_are_defined_together() {
    let mut engine = loaded(
        "(deffunction a (?n) (if (= ?n 0) then a else (b (- ?n 1))))
         (deffunction other () (a 7))
         (defmethod b ((?n INTEGER)) (if (= ?n 0) then b else (c (- ?n 1))))
         (deffunction c (?n) (if (= ?n 0) then c else (a (late (- ?n 1)))))
         (deffunction late (?n) ?n)
         (defrule r => (printout t (other) (a 8) (b 7) crlf))",
    );
    assert_eq!(output(&mut engine), "bcc\n");
}

/// Each construct reports the call it lacks once, and what does not depend on
/// the rejected one is unaffected.
#[test]
fn rejecting_the_awaited_function_rejects_its_callers() {
    let (mut engine, errors) = load(
        "(defrule r => (first))
         (deffunction first () (second))
         (defmethod second () (third) (fine))
         (deffunction loop-1 () (loop-2) (third))
         (deffunction loop-2 () (loop-1))
         (deffunction ok () (fine))
         (deffunction third () (missing))
         (deffunction fine () fine)
         (defrule s => (printout t (ok) crlf))",
    );
    assert_eq!(
        undeclared(&errors),
        ["missing", "third", "loop-1", "third", "second", "first"]
    );
    for name in ["first", "second", "third", "loop-1", "loop-2"] {
        assert!(
            engine
                .load_str(&format!("(deffunction probe () ({name}))"))
                .is_err(),
            "{name}"
        );
    }
    assert_eq!(output(&mut engine), "fine\n");
}

/// Issue #453: a construct that waits does not come back over a later
/// definition of the same name. CLIPS 6.30, which rejects the waiting one at
/// once, prints the same values.
#[test]
fn a_later_definition_replaces_a_waiting_one() {
    for (source, expected) in [
        (
            "(deffunction f () (late)) (deffunction f () 2)
             (defglobal ?*before* = (f))
             (deffunction late () 3)
             (defglobal ?*after* = (f))
             (defrule r => (printout t ?*before* ?*after* (f) crlf))",
            "222\n",
        ),
        // An empty body is a definition too.
        (
            "(deffunction f () (late)) (deffunction f ()) (deffunction late () 3)
             (defrule r => (printout t (f) crlf))",
            "FALSE\n",
        ),
        (
            "(defrule r (declare (salience 5)) => (printout t old (late) crlf))
             (defrule r => (printout t new crlf))
             (deffunction late () 3)",
            "new\n",
        ),
        (
            "(defmodule OTHER) (defmodule MAIN)
             (deffunction MAIN::f () (late)) (defrule r => (printout t old (late) crlf))
             (deffunction f () 2) (defrule MAIN::r => (printout t (f) crlf))
             (deffunction late () 3)",
            "2\n",
        ),
        (
            "(deffunction f () (late)) (defrule r => (printout t old (late) crlf))
             (assert (built (build \"(deffunction f () 2)\")))
             (assert (built (build \"(defrule r => (printout t new (f) crlf))\")))
             (deffunction late () 3)",
            "new2\n",
        ),
    ] {
        assert_eq!(output(&mut loaded(source)), expected, "{source}");
    }

    // The same name in another module is another construct.
    let mut engine = loaded(
        "(defmodule OTHER) (defmodule MAIN)
         (deffunction f () (late)) (defrule r => (printout t (f) crlf))
         (deffunction OTHER::f () other) (defrule r => (printout t other crlf))
         (defmodule MAIN)
         (deffunction late () 3)",
    );
    assert_eq!(output(&mut engine), "3\n");

    // Of two that wait, the last written is defined, whichever is first ready.
    for order in [
        "(deffunction one () 1) (deffunction two () 2)",
        "(deffunction two () 2) (deffunction one () 1)",
    ] {
        let mut engine = loaded(&format!(
            "(deffunction f () (one)) (defrule r => (printout t old (one) crlf))
             (deffunction f () (two)) (defrule r => (printout t (f) (two) crlf))
             {order}"
        ));
        assert_eq!(output(&mut engine), "22\n", "{order}");
    }
}

/// Issue #457: rejecting a construct that waited leaves a newer definition of
/// its name alone. For the first two, CLIPS 6.30 also prints `f=2` and `new`;
/// it reports the calls to `late` as well, wherever they are.
#[test]
fn rejecting_a_replaced_construct_keeps_the_newer_one() {
    for (source, expected_errors, expected) in [
        (
            "(deffunction f () (late)) (deffunction f () 2)
             (deffunction late () (missing))
             (defrule r => (printout t f= (f) crlf))",
            &["missing", "late"][..],
            "f=2\n",
        ),
        (
            "(defrule r => (printout t old (late) crlf)) (defrule r => (printout t new crlf))
             (deffunction late () (missing))",
            &["missing", "late"],
            "new\n",
        ),
        (
            "(deffunction f () (late) (missing)) (deffunction f () (late))
             (deffunction late () 3)
             (defrule r => (printout t f= (f) crlf))",
            &["missing"],
            "f=3\n",
        ),
        // As for a definition that is in place, a rejected body removes the
        // function, and a rejected rule keeps the one written before it.
        (
            "(deffunction f () (late)) (deffunction f () (missing))
             (deffunction late () 3)
             (defrule r => (f)) (defrule s => (printout t late= (late) crlf))",
            &["missing", "f"],
            "late=3\n",
        ),
        (
            "(defrule r => (printout t old= (late) crlf)) (defrule r => (missing))
             (deffunction late () 3)",
            &["missing"],
            "old=3\n",
        ),
    ] {
        let (mut engine, errors) = load(source);
        assert_eq!(undeclared(&errors), expected_errors, "{source}");
        assert_eq!(output(&mut engine), expected, "{source}");
    }
}

/// Issue #457: a new body that waits has already replaced the previous one, as
/// a rejected one does. CLIPS 6.30 leaves the same functions behind: an unused
/// one is gone, and one that is called returns `FALSE`.
#[test]
fn a_waiting_body_has_dropped_the_previous_one() {
    let mut engine = loaded(
        "(deffunction f () 1) (deffunction user () (f))
         (deffunction f () (late))
         (defglobal ?*before* = (user))
         (deffunction late () 3)
         (defrule r => (printout t ?*before* \" \" (user) crlf))",
    );
    assert_eq!(output(&mut engine), "FALSE 3\n");

    let (mut engine, errors) = load(
        "(deffunction f () 1)
         (deffunction f () (late))
         (assert (before (f)))
         (deffunction late () 3)
         (defrule r => (printout t (f) crlf))",
    );
    assert_eq!(undeclared(&errors), ["f"]);
    assert_eq!(output(&mut engine), "3\n");
}

/// A caller takes effect with whichever definition of its callee comes first.
#[test]
fn callers_do_not_wait_for_a_redefinition() {
    for (definitions, expected) in [
        // The first body of `helper` still waits when the second replaces it.
        ("(deffunction helper () 2)", "2 2\n"),
        // The first body of `helper` is defined before the second replaces it.
        ("(deffunction late () 3)", "3 2\n"),
    ] {
        let mut engine = loaded(&format!(
            "(deffunction caller () (helper))
             (deffunction helper () (late))
             {definitions}
             (defglobal ?*x* = (caller))
             (deffunction late () 3)
             (deffunction helper () 2)
             (defrule r => (printout t ?*x* \" \" (caller) crlf))"
        ));
        assert_eq!(output(&mut engine), expected);
    }
}

/// The awaited name is only a candidate: a definition elsewhere that the
/// caller cannot see does not satisfy it, but a later visible one still does.
#[test]
fn callers_wait_for_a_definition_they_can_see() {
    let mut engine = loaded(
        "(defmodule A (export ?ALL))
         (defmodule HIDDEN)
         (defmodule B (import A ?ALL))
         (deffunction caller () (helper))
         (defmodule HIDDEN)
         (deffunction helper () hidden)
         (defmodule A (export ?ALL))
         (deffunction helper () visible)
         (defmodule B (import A ?ALL))
         (defrule r => (printout t (caller) crlf))",
    );
    engine.set_focus("B").unwrap();
    assert_eq!(output(&mut engine), "visible\n");

    let (_, errors) = load(
        "(defmodule HIDDEN)
         (defmodule B)
         (deffunction caller () (helper))
         (defmodule HIDDEN)
         (deffunction helper () hidden)",
    );
    assert_eq!(undeclared(&errors), ["helper"]);
}

/// Methods of one generic can wait for different functions. Withdrawing one
/// must neither remove the generic nor leave it behind.
#[test]
fn methods_of_one_generic_wait_independently() {
    let mut engine = loaded(
        "(deffunction caller (?x) (g ?x))
         (defmethod g ((?x INTEGER)) (first ?x))
         (defmethod g ((?x SYMBOL)) (second ?x))
         (deffunction first (?x) (str-cat i ?x))
         (defglobal ?*early* = (caller 1))
         (deffunction second (?x) (str-cat s ?x))
         (defrule r => (printout t ?*early* \" \" (caller a) crlf))",
    );
    assert_eq!(output(&mut engine), "i1 sa\n");

    let (mut engine, errors) = load(
        "(deffunction caller (?x) (g ?x))
         (defmethod g ((?x INTEGER)) (late) (missing))
         (defmethod g ((?x SYMBOL)) (late) ?x)
         (deffunction late () 1)
         (defrule r => (printout t (caller a) crlf))",
    );
    assert_eq!(undeclared(&errors), ["missing"]);
    assert_eq!(output(&mut engine), "a\n");

    let (mut engine, errors) = load(
        "(defmethod g ((?x INTEGER)) (late) (missing))
         (deffunction late () 1)",
    );
    assert_eq!(undeclared(&errors), ["missing"]);
    engine
        .load_str("(deffunction g () 2) (defrule r => (printout t (g) crlf))")
        .unwrap();
    assert_eq!(output(&mut engine), "2\n");
}

/// A construct that waits holds nothing in use.
#[test]
fn a_waiting_callable_does_not_block_a_template() {
    let (mut engine, errors) = load(
        "(deftemplate item (slot old))
         (deffunction make () (assert (item (new (late)))))
         (deftemplate item (slot new))
         (deffunction late () 4)
         (defrule start => (make))
         (defrule show (item (new ?x)) => (printout t ?x crlf))",
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(output(&mut engine), "4\n");
}

/// A long chain of forward calls is settled without recursion, and in work
/// proportional to its length whether or not it holds, in either direction and
/// when its functions are written twice.
#[test]
fn long_chains_settle() {
    const LENGTH: usize = 2_000;
    let chain = (0..LENGTH)
        .map(|index| format!("(deffunction f{index} () (f{}))", index + 1))
        .collect::<Vec<_>>()
        .join("\n");
    let mut engine = loaded(&format!(
        "{chain}(deffunction f{LENGTH} () end)
         (defrule r => (printout t (f{}) crlf))",
        LENGTH - 1
    ));
    assert_eq!(output(&mut engine), "end\n");

    let (_, errors) = load(&format!("{chain}(deffunction f{LENGTH} () (missing))"));
    assert_eq!(errors.len(), LENGTH + 1);

    let (_, errors) = load(&format!("{chain}(deffunction f{LENGTH} () (f0))"));
    assert!(errors.is_empty(), "{} errors", errors.len());

    let backwards = (1..LENGTH)
        .map(|index| format!("(deffunction f{index} () (f{}))", index - 1))
        .collect::<Vec<_>>()
        .join("\n");
    let backwards = format!("(deffunction f0 () (f{LENGTH})) {backwards}");
    for chain in [chain, backwards] {
        loaded(&format!("{chain} {chain} (deffunction f{LENGTH} () end)"));
    }
}
