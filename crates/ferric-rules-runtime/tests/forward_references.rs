//! As in CLIPS 6.30, a construct can call itself and the functions defined before
//! it, but none that the same load defines later. A construct that does is
//! rejected, and the load goes on. As after any rejected construct, the relations
//! that it names before the call stay declared, and a deffunction has lost its
//! previous body. Unless noted otherwise, the expected values here are those of
//! CLIPS after `load*`.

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

/// What evaluating and printing `expression` writes to `t`.
fn print(engine: &mut Engine, expression: &str) -> String {
    engine.clear_output_channel("t");
    engine
        .eval_str(&format!("(printout t {expression})"))
        .unwrap_or_else(|error| panic!("{expression}: {error}"));
    engine.get_output("t").unwrap_or_default().to_owned()
}

#[test]
fn a_call_to_a_later_function_rejects_the_construct() {
    for caller in [
        "(deffunction caller (?x) (late ?x))",
        "(deffunction caller (?x) (if ?x then (progn (+ 1 (late ?x)))))",
        "(deffunction caller (?x) (MAIN::late ?x))",
        "(defmethod caller ((?x INTEGER)) (late ?x))",
        "(defmethod caller ((?x INTEGER (late ?x))) ?x)",
        "(defmethod caller (($?x (late ?x))) ?x)",
        "(defrule caller (go ?x) => (late ?x))",
        "(defrule caller (go ?x) => (while (late ?x) do (retract *)))",
        "(defrule caller (go ?x) (test (late ?x)) =>)",
        "(defrule caller (go ?x&:(late ?x)) =>)",
        "(defrule caller (go =(late 1)) =>)",
        "(defrule caller (go ?x) (not (stop ?y&:(late ?y))) =>)",
        "(defrule caller (declare (salience (late 1))) (go ?x) =>)",
        "(deffacts caller (go (late 1)))",
        "(deftemplate caller (slot x (default (late 1))))",
        "(deftemplate caller (slot x (default-dynamic (late 1))))",
        "(defglobal ?*caller* = (late 1))",
    ] {
        // A deffunction, or a generic that gets its first method.
        for late in [
            "(deffunction late (?x) ?x)",
            "(defmethod late ((?x INTEGER)) ?x)",
        ] {
            let (mut engine, errors) = load(&format!("{caller} {late}"));
            assert!(
                matches!(&errors[..], [error] if error.contains("[EXPRNPSR3] ") && error.contains("late")),
                "{caller} {late}: {errors:?}"
            );
            assert_eq!(print(&mut engine, "(late 1) (get-defrule-list)"), "1()");
            // Only the order was wrong.
            engine
                .load_str(caller)
                .unwrap_or_else(|errors| panic!("{caller}: {errors:?}"));
            engine.debug_assert_consistency();
        }
    }
}

/// An empty deffunction declares a function, and so does a defgeneric.
#[test]
fn functions_that_call_each_other_need_a_declaration() {
    let is_even = "(deffunction is-even (?n) (if (= ?n 0) then TRUE else (is-odd (- ?n 1))))";
    let is_odd = "(deffunction is-odd (?n) (if (= ?n 0) then FALSE else (is-even (- ?n 1))))";
    let odd_method =
        "(defmethod is-odd ((?n INTEGER)) (if (= ?n 0) then FALSE else (is-even (- ?n 1))))";

    let (_, errors) = load(&format!("{is_even} {is_odd}"));
    assert_eq!(undeclared(&errors), ["is-odd", "is-even"]);

    for (declaration, definition) in [
        ("(deffunction is-odd (?n))", is_odd),
        ("(defgeneric is-odd)", odd_method),
    ] {
        let (mut engine, errors) = load(&format!("{declaration} {is_even} {definition}"));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            print(&mut engine, "(is-even 4) (is-even 3) (is-odd 3)"),
            "TRUEFALSETRUE"
        );
    }
}

#[test]
fn what_calls_a_rejected_function_is_rejected_too() {
    let (mut engine, errors) = load(
        "(deffunction first () (second))
         (deffunction second () (third))
         (deffunction third () 3)
         (deffunction fourth () (third))
         (defrule r => (first))
         (defrule s => (printout t (fourth) crlf))",
    );
    assert_eq!(undeclared(&errors), ["second", "third", "first"]);
    for name in ["first", "second"] {
        assert!(engine.eval_str(&format!("({name})")).is_err(), "{name}");
    }
    assert_eq!(print(&mut engine, "(get-defrule-list)"), "(s)");
    engine.clear_output_channel("t");
    assert_eq!(output(&mut engine), "3\n");
}

/// The missing function does not bring the rejected construct back, whether another
/// one of its name was written before it or after it.
#[test]
fn another_definition_of_the_name_stands() {
    for (source, rejected, expected) in [
        (
            "(deffunction f () (late)) (deffunction f () 2) (deffunction late () 3)
             (defrule r => (printout t (f) crlf))",
            1,
            "2\n",
        ),
        (
            "(defrule r => (printout t old (late) crlf)) (defrule r => (printout t new crlf))
             (deffunction late () 3)",
            1,
            "new\n",
        ),
        (
            "(defmethod m ((?x INTEGER)) old)
             (defmethod m ((?x INTEGER)) (late)) (defmethod m ((?x SYMBOL)) (late))
             (deffunction late () 3) (defmethod m ((?x STRING)) (late))
             (defrule r => (printout t (m 1) (m \"a\") crlf))",
            2,
            "old3\n",
        ),
        // The name is free for a construct of another kind.
        (
            "(defmethod g ((?x INTEGER)) (late)) (deffunction late () 3) (deffunction g () 2)
             (defrule r => (printout t (g) crlf))",
            1,
            "2\n",
        ),
        // The previous body is gone. A function that something calls stays, empty.
        (
            "(deffunction f () old) (deffunction user () (f)) (deffunction f () (late))
             (deffunction late () 3)
             (defrule r => (printout t (user) (late) crlf))",
            1,
            "FALSE3\n",
        ),
        (
            "(deffunction f () old) (deffunction f () (late)) (deffunction late () 3)
             (deffunction user () (f))
             (defrule r => (printout t (late) crlf))",
            2,
            "3\n",
        ),
        // Unlike CLIPS, Ferric keeps the previous rule.
        (
            "(defrule r => (printout t old crlf)) (defrule r => (printout t new (late) crlf))
             (deffunction late () 3)",
            1,
            "old\n",
        ),
    ] {
        let (mut engine, errors) = load(source);
        assert_eq!(undeclared(&errors).len(), rejected, "{source}: {errors:?}");
        assert_eq!(output(&mut engine), expected, "{source}");
    }
}

/// Of the relations that a rejected construct names, only those before the missing
/// function are declared, and it holds no deftemplate in use.
#[test]
fn a_rejected_caller_leaves_what_comes_before_the_call() {
    let (mut engine, errors) = load(
        "(deftemplate item (slot old))
         (defrule r => (assert (a 1)) (late (assert (b 1))) (assert (c 1)))
         (deffunction f () (assert (item (old 1)) (d 1)) (late (assert (e 1))))
         (defrule s (item (old ?)) (g ?) (test (late (assert (h 1)))) (i) => (assert (j 1)))
         (deftemplate item (slot new))
         (deffunction late (?x) ?x)",
    );
    assert_eq!(undeclared(&errors), ["late"; 3]);
    assert_eq!(print(&mut engine, "(deftemplate-slot-names item)"), "(new)");
    assert_eq!(
        print(&mut engine, "(get-deftemplate-list)"),
        "(initial-fact a d g item)"
    );
}
