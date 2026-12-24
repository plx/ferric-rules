//! CLIPS argument expansion, sequence member operations, and progn control flow.
use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

fn run(source: &str) -> Engine {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(source).unwrap();
    engine.reset().unwrap();
    engine.run(RunLimit::Count(50)).unwrap();
    engine
}

fn output(source: &str) -> String {
    let engine = run(source);
    assert!(
        engine.action_diagnostics().is_empty(),
        "{:?}",
        engine.action_diagnostics()
    );
    engine.get_output("t").unwrap_or("").to_owned()
}

#[test]
fn expansion_runs_once_before_ordinary_arguments_and_preserves_lazy_operands() {
    assert_eq!(
        output(
            r"
      (deffunction mark (?tag ?value) (printout t ?tag) ?value)
      (defrule run =>
       (printout t (+ (mark A 1) (expand$ (mark B (create$ 2 3)))
         (mark C 4) (expand$ (mark D (create$ 5)))) crlf)
       (printout t (and FALSE (mark skipped TRUE) (expand$ (mark E (create$ TRUE)))) crlf))
    "
        ),
        "BDAC15\nEFALSE\n"
    );
}

#[test]
fn expanded_arguments_reach_fixed_variadic_generic_qualified_and_funcall_targets() {
    assert_eq!(
        output(
            r#"
      (defmodule A (export deffunction pair))
      (deffunction pair (?a ?b) (str-cat ?a ":" ?b))
      (defmodule MAIN (import A deffunction pair))
      (deffunction tail (?head $?rest) (create$ (length$ ?head) (length$ ?rest)))
      (defgeneric total)
      (defmethod total ((?a INTEGER) (?b INTEGER)) (+ ?a ?b))
      (defrule run =>
       (printout t (A::pair (expand$ (create$ a b))) ":"
         (funcall pair (expand$ (create$ c d))) ":"
         (total (expand$ (create$ 1 2))) ":"
         (funcall + (expand$ (create$ 3 4))) ":"
         (tail (create$ a b) (expand$ (create$ 1 2))) crlf))
    "#
        ),
        "a:b:c:d:3:7:(2 2)\n"
    );
}

#[test]
fn rhs_printout_and_bind_expand_and_nil_router_still_runs_expansions() {
    assert_eq!(
        output(
            r#"
      (deffunction mark () (printout t "expanded;") (create$ a b))
      (defrule run =>
       (printout nil (expand$ (mark)))
       (printout t (expand$ (create$ x y)) crlf)
       (bind ?values (expand$ (create$ a b)))
       (printout t ?values crlf))
    "#
        ),
        "expanded;xy\n(a b)\n"
    );
}

#[test]
fn println_prints_expanded_fields_without_a_literal_form() {
    assert_eq!(
        output(
            r#"
      (deffacts seed (a))
      (deffunction mark (?tag ?value) (printout t ?tag ";") ?value)
      (defrule run ?f <- (a) =>
       (println "g=" (expand$ (create$ ?f 1 x)))
       (println (mark A "a") (expand$ (mark B (create$ b))) (mark C "c"))
       (println "done"))
    "#
        ),
        "g=<Fact-1>1x\nA;aB;bC;c\ndone\n"
    );
}

#[test]
fn println_expansion_of_a_non_multifield_is_a_type_error() {
    let engine =
        run(r#"(defrule run => (println "before" (expand$ (nth$ 1 (create$ 3))) "after"))"#);
    assert!(
        engine
            .action_diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.to_string().contains("expand$")),
        "{:?}",
        engine.action_diagnostics()
    );
    assert_eq!(engine.get_output("t"), Some("before"));
}

#[test]
fn progn_keeps_bindings_and_propagates_return_and_break_to_their_owners() {
    assert_eq!(
        output(
            r#"
      (deffunction value () (progn (bind ?x 7) (return ?x) 99) 100)
      (defrule run =>
       (printout t (progn) ":" (progn 1 2 3) ":" (value) crlf)
       (loop-for-count (?i 1 3) do
         (progn (printout t ?i) (break) (printout t "bad")))
       (progn (bind ?x done) (printout t ?x crlf) (return 7) (printout t "bad"))
       (printout t "bad"))
    "#
        ),
        "FALSE:3:7\n1done\n"
    );
}

#[test]
fn member_search_uses_leftmost_match_then_pattern_order_and_distinct_boundaries() {
    assert_eq!(
        output(
            r#"
      (defrule run =>
       (printout t (delete-member$ (create$ a b a c b) a b) ":"
         (delete-member$ (create$ a b c) b (create$ a c)) ":"
         (replace-member$ (create$ a b c a b) X b (create$ a b)) ":"
         (replace-member$ (create$ a b c) X a (create$ a b)) ":"
         (replace-member$ (create$ a b c) X (create$ a b) a) ":"
         (replace-member$ (create$ a b c) (create$) b (create$ a c)) ":"
         (replace-member$ (create$ a a) (create$ a b) a) crlf))
    "#
        ),
        "(c):():(X c X):(X b c):(X c):(a c):(a b a b)\n"
    );
}

#[test]
fn member_equality_preserves_numeric_kinds_signed_zero_and_lexeme_types() {
    assert_eq!(
        output(
            r#"
      (defrule run =>
       (printout t (delete-member$ (create$ 1 1.0 0.0 -0.0 a "a") 1 0.0 a) ":"
         (delete-member$ (create$) (create$)) ":"
         (replace-member$ (create$) X (create$)) crlf))
    "#
        ),
        "(1.0 -0.0 \"a\"):():()\n"
    );
}

#[test]
fn dynamic_expansion_arity_type_and_empty_search_errors_stop_actions() {
    for expression in [
        "(+ (expand$ (create$)))",
        "(abs (expand$ (create$ 1 2)))",
        "(+ 1 (expand$ (bad)))",
        "(delete-member$ (create$ a b) (create$))",
        "(replace-member$ (create$ a b) X (create$))",
    ] {
        let source = format!(
            "(deffunction bad () 3) (defrule run => (printout t prefix {expression} after))"
        );
        let mut engine = Engine::with_rules(&source).unwrap();
        engine.reset().unwrap();
        assert_eq!(
            engine.run(RunLimit::Count(5)).unwrap().halt_reason,
            HaltReason::ActionError,
            "{expression}"
        );
        assert!(!engine.action_diagnostics().is_empty());
        assert_eq!(engine.get_output("t"), Some("prefix"), "{expression}");
    }
}

#[test]
fn positions_outside_a_multifield_are_errors_with_the_message_of_clips() {
    for (expression, message) in [
        (
            "(delete$ (create$ a b) 1 5)",
            "range 1..5 out of range 1..2",
        ),
        ("(delete$ (create$ a b) 3 3)", "3 out of range 1..2"),
        (
            "(delete$ (create$ a b) 0 1)",
            "range 0..1 out of range 1..2",
        ),
        ("(delete$ (create$) 1 1)", "1 out of range 1..0"),
        (
            "(delete$ (create$ a) -9223372036854775808 9223372036854775807)",
            "range -9223372036854775808..9223372036854775807 out of range 1..1",
        ),
        (
            "(replace$ (create$ a b) 2 1 x)",
            "range 2..1 out of range 1..2",
        ),
        (
            "(replace$ (create$ a b) 2 3 (create$))",
            "range 2..3 out of range 1..2",
        ),
        ("(insert$ (create$ a b) 0 x)", "0 out of range 1..3"),
        (
            "(insert$ (create$) -9223372036854775808 x)",
            "-9223372036854775808 out of range 1..1",
        ),
        (
            "(delete-member$ (create$ a b) (create$))",
            "range 1..0 out of range 1..2",
        ),
        (
            "(replace-member$ (create$ a b c) x a (create$))",
            "range 3..2 out of range 1..3",
        ),
    ] {
        let error = Engine::new(EngineConfig::utf8())
            .eval_str(expression)
            .unwrap_err()
            .to_string();
        let message = format!("[MULTIFUN1] Multifield index {message}");
        assert!(error.contains(&message), "{expression}: {error}");
    }
    assert_eq!(
        output(
            r"(defrule run => (printout t
                (delete$ (create$ a b) 1 2) (delete$ (create$ a b c) 2 2)
                (replace$ (create$ a b c) 2 3 (create$)) (replace$ (create$ a) 1 1 x (create$ y))
                (insert$ (create$ a) 1 x) (insert$ (create$ a) 9223372036854775807 x)
                (replace-member$ (create$ a b) x a (create$))))"
        ),
        "()(a c)(a)(x y)(x a)(a x)(x b)"
    );
}

#[test]
fn invalid_expansion_placement_and_progn_operand_return_are_load_errors() {
    for source in [
        "(defrule r => (expand$ (create$ a b)))",
        "(defrule r => (progn (expand$ (create$ a b))))",
        "(deffunction f () (return (expand$ (create$ 7))))",
        "(defrule r => (if TRUE then (expand$ (create$ a b))))",
        "(defrule r => (assert (p (expand$ (create$ a b)))))",
        "(defrule r => (+ (expand$ (expand$ (create$ 1 2)))))",
        "(defrule r => (printout t (progn (return 7))))",
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        assert!(engine.load_str(source).is_err(), "{source}");
    }
}

/// Outside a call, `$?*g*` ends the process of CLIPS, some of these once a fact is
/// asserted.
#[test]
fn a_global_sequence_outside_a_call_is_an_error() {
    let globals = "(defglobal ?*g* = (create$ 1 2))";
    for source in [
        "(defglobal ?*h* = $?*g*)",
        "(deftemplate t (multislot m (default $?*g*)))",
        "(deftemplate t (multislot m (default 0 $?*g* 3)))",
        "(defrule r (declare (salience $?*g*)) =>)",
    ] {
        let mut engine = Engine::with_rules(globals).unwrap();
        let error = format!("{:?}", engine.load_str(source).unwrap_err());
        assert!(error.contains("expand$"), "{source}: {error}");
    }
    let templates = "(deftemplate t (multislot m) (multislot n (default-dynamic $?*g*)))";
    for source in [
        "(deffacts d (a $?*g*))",
        "(deffacts d (t (n 1) (m $?*g*)))",
        "(deffacts d (t (m 1)))",
    ] {
        let mut engine = Engine::with_rules(&format!("{globals}{templates}")).unwrap();
        engine.load_str(source).unwrap();
        let error = engine.reset().unwrap_err().to_string();
        assert!(error.contains("expand$"), "{source}: {error}");
    }
    for expression in ["$?*g*", "(eval \"$?*g*\")", "(assert-string \"(a $?*g*)\")"] {
        let mut engine = Engine::with_rules(globals).unwrap();
        assert!(engine.eval_str(expression).is_err(), "{expression}");
    }
}

#[test]
fn a_construct_that_expands_an_undefined_global_is_refused_at_its_name() {
    for source in [
        "(defrule r (a =(+ $?*nog* 1)) =>)",
        "(defrule r (a ?x&:(= ?x (+ $?*nog* 1))) =>)",
        "(defrule r (a ?x) (test (= ?x (+ $?*nog* 1))) =>)",
        "(defrule r => (if TRUE then (create$ $?*nog*)))",
        "(deffunction f () (create$ (create$ $?*nog*)))",
        "(defmethod f ((?x (< $?*nog*))) 1)",
        "(defmethod f (?x) (create$ $?*nog*))",
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        let error = format!("{:?}", engine.load_str(source).unwrap_err());
        let column = source.find("$?*nog*").unwrap() + 1;
        assert!(error.contains("[GLOBLPSR1]"), "{source}: {error}");
        assert!(
            error.contains(&format!("column {column}")),
            "{source}: {error}"
        );
    }
}

/// The value counts when the call runs, also in a condition that is evaluated again.
#[test]
fn a_global_sequence_follows_the_value_of_the_global() {
    let mut engine = run("(defglobal ?*g* = (create$ 1 2))
        (defrule r (n =(+ $?*g*)) => (printout t \"r\" crlf))
        (defrule s (n ?x) (not (m =(+ $?*g*))) => (printout t \"s\" ?x crlf))
        (deffacts start (n 3))");
    engine.eval_str("(bind ?*g* 2 2 2)").unwrap();
    engine.eval_str("(assert (n 3 3) (n 6))").unwrap();
    engine.run(RunLimit::Count(50)).unwrap();
    assert_eq!(engine.get_output("t"), Some("r\ns3\nr\ns6\n"));
    engine.eval_str("(bind ?*g* 1)").unwrap();
    let error = engine.eval_str("(+ 1 $?*g*)").unwrap_err().to_string();
    assert!(error.contains("type error in `expand$`"), "{error}");
}

/// An argument without a multifield is reported once: as the error of a call that
/// evaluates it, and as a notice or diagnostic if none does.
#[test]
fn a_failed_expansion_is_the_error_of_an_argument() {
    const NOTICE: &str =
        "[ARGACCES5] Function expand$ expected argument #1 to be of type multifield\n";
    let mut engine = Engine::with_rules(
        "(defglobal ?*one* = 1 ?*two* = 2)
         (deffunction half (?x) (/ ?x 2))
         (deftemplate a (slot v))",
    )
    .unwrap();
    let yes = format!("{:?}", engine.eval_str("TRUE").unwrap());
    for (expression, notices) in [
        ("(or TRUE $?*one*)", 1),
        ("(or TRUE $?*one* $?*two*)", 2),
        ("(not (any-factp ((?f a)) $?*one*))", 1),
        ("(or TRUE (create$ $?*one*))", 0),
    ] {
        let value = engine.eval_str(expression).unwrap();
        assert_eq!(format!("{value:?}"), yes, "{expression}");
        let output = engine.get_output("werror").unwrap_or_default().to_owned();
        assert_eq!(output, NOTICE.repeat(notices), "{expression}");
        engine.clear_output_channel("werror");
        assert!(engine.action_diagnostics().is_empty(), "{expression}");
    }
    for expression in [
        "(create$ $?*one*)",
        "(or FALSE $?*one*)",
        "(any-factp ((?f $?*one*)) TRUE)",
    ] {
        let error = engine.eval_str(expression).unwrap_err().to_string();
        assert!(error.contains("type error in `expand$`"), "{error}");
        assert_eq!(engine.get_output("werror"), None, "{expression}");
        assert!(engine.action_diagnostics().is_empty(), "{expression}");
    }
    let value = engine.eval_str("(or TRUE (expand$ (half x)))").unwrap();
    assert_eq!(format!("{value:?}"), yes);
    let [error] = engine.action_diagnostics() else {
        panic!("{:?}", engine.action_diagnostics());
    };
    assert!(error.to_string().contains("type error in `/`"), "{error}");
}

/// A limit of the engine stops the evaluation even if no call needs the argument.
#[test]
fn a_limit_in_an_expansion_is_not_deferred() {
    let mut config = EngineConfig::utf8();
    config.max_action_loop_iterations = 10;
    let mut engine = Engine::new(config);
    let error = engine
        .eval_str("(or TRUE (expand$ (progn (while TRUE do 1) (create$))))")
        .unwrap_err();
    assert!(error.to_string().contains("iteration limit"), "{error}");
}

/// For the missing condition, CLIPS takes the next operand, and for templates the
/// values after the first.
#[test]
fn the_condition_of_a_query_expands_to_one_value() {
    let mut engine = Engine::with_rules(
        "(defglobal ?*two* = (create$ TRUE TRUE) ?*none* = (create$))
         (deftemplate a (slot v)) (deffacts start (a (v 1)))",
    )
    .unwrap();
    engine.reset().unwrap();
    for query in ["any-factp", "find-fact", "find-all-facts", "do-for-fact"] {
        let error = engine
            .eval_str(&format!("({query} ((?f a)) $?*two*)"))
            .unwrap_err();
        assert!(error.to_string().contains("is one value"), "{error}");
        // No template among those of a member leaves nothing to find.
        let found = engine
            .eval_str(&format!("({query} ((?f a) (?g $?*none*)) TRUE)"))
            .unwrap();
        let nothing = engine
            .eval_str(&format!("({query} ((?f a)) FALSE)"))
            .unwrap();
        assert_eq!(format!("{found:?}"), format!("{nothing:?}"), "{query}");
    }
}
