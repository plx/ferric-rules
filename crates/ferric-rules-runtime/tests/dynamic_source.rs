//! Dynamic builtins preserve caller limits while isolating textual local variables.
use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit, Value};

fn run(source: &str) -> Engine {
    let mut engine = Engine::with_rules(source).unwrap();
    let result = engine.run(RunLimit::Count(30)).unwrap();
    assert_eq!(
        result.halt_reason,
        HaltReason::AgendaEmpty,
        "{:?}",
        engine.action_diagnostics()
    );
    engine
}

#[test]
fn issue_403_composed_builtin_example() {
    let engine = run(r#"(defrule r => (seed 42)
      (printout t (eval "(+ 1 2)") " "
        (delete-member$ (create$ a b a c) a) " "
        (+ (expand$ (create$ 1 2 3))) crlf))"#);
    assert_eq!(engine.get_output("t"), Some("3 (b c) 6\n"));
}

#[test]
fn eval_and_assert_string_evaluate_first_form_and_ignore_trailing_source() {
    let engine = run(r#"(deftemplate p (slot x (default 4)))
      (defrule run =>
        (printout t (eval "(+ 1 2) (other)") " " (eval "42 )") "|")
        (printout t (fact-slot-value (assert-string "(p)") x) " "
          (fact-slot-value (str-assert "(p (x (+ 3 4))) (p (x 9))") x) crlf))"#);
    assert_eq!(engine.get_output("t"), Some("3 42|4 7\n"));
    assert_eq!(engine.fact_count(), 2);
}

/// As in CLIPS 6.30, the rule goes on. In a construct, Ferric's error says that the
/// deftemplate is hidden.
#[test]
fn assert_string_returns_false_for_a_relation_that_is_refused() {
    const MODULE: &str = "\n[MODULDEF1] Illegal use of the module specifier.\n";
    let reserved = "\n[PATTERN1] The symbol and has special meaning\nand may not be used as a relation name.\n";
    for (fact, notice) in [
        ("(A::item (v 1))", MODULE),
        ("(A::item 1)", MODULE),
        ("(A::other 1)", MODULE),
        ("(A::item (v (nosuch)) (assert (and)))", MODULE),
        ("(A::item (v ?) (and))", MODULE),
        ("(b (assert (A::item (v 1))))", MODULE),
        ("(and 1)", reserved),
        ("(b (assert (and 1)))", reserved),
    ] {
        let engine = run(&format!(
            r#"(defmodule A) (deftemplate A::item (slot v))
               (defrule MAIN::r => (printout t (assert-string "{fact}") after))"#
        ));
        assert_eq!(engine.get_output("t"), Some("FALSEafter"), "{fact}");
        assert_eq!(engine.get_output("werror"), Some(notice), "{fact}");
        assert_eq!(engine.facts().unwrap().count(), 0, "{fact}");
    }
    let source = "(defmodule A) (deftemplate A::item (slot v))
         (defrule MAIN::r => (assert (A::item (v 1))))";
    let error = Engine::with_rules(source).err().unwrap().to_string();
    assert!(
        error.contains("is not visible from module `MAIN`"),
        "{error}"
    );
}

/// The error is told by its kind, whatever names or texts the fact quotes.
#[test]
fn assert_string_errors_that_quote_a_notice_are_not_taken_for_it() {
    let source = r#"(defrule r => (assert-string "(a (x[MODULDEF1] 1))"))"#;
    let mut engine = Engine::with_rules(source).unwrap();
    let result = engine.run(RunLimit::Count(30)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert_eq!(
        engine.get_output("werror"),
        Some("\n[EXPRNPSR3] Missing function declaration for x[MODULDEF1].\n")
    );
}

/// Run a rule that prints the value of an `assert-string` of `fact`, and then `after`.
fn assert_string(fact: &str) -> (Engine, HaltReason) {
    let mut engine = Engine::with_rules(&format!(
        r#"(deftemplate t (slot a) (multislot m) (slot n (type INTEGER)))
           (deftemplate required (slot a (default ?NONE)))
           (deffunction one (?x) ?x)
           (defrule r => (printout t (assert-string "{fact}") after))"#
    ))
    .unwrap();
    let result = engine.run(RunLimit::Count(30)).unwrap();
    assert_eq!(engine.facts().unwrap().count(), 0, "{fact}");
    (engine, result.halt_reason)
}

/// CLIPS 6.30 says what it does not accept in the text and returns FALSE.
#[test]
fn assert_string_goes_on_after_what_it_refuses() {
    let single = "[TMPLTDEF2] The single field slot a can only contain a single field value.";
    for (fact, notice) in [
        (
            "(b (nosuch))",
            "[EXPRNPSR3] Missing function declaration for nosuch.",
        ),
        (
            "(t (a (nosuch)))",
            "[EXPRNPSR3] Missing function declaration for nosuch.",
        ),
        (
            "(b (assert (c (nosuch))))",
            "[EXPRNPSR3] Missing function declaration for nosuch.",
        ),
        (
            "(t (z 1))",
            "[TMPLTDEF1] Invalid slot z not defined in corresponding deftemplate t.",
        ),
        (
            "(t (a 1) (a 2))",
            "[PRNTUTIL5] The slot a has already been parsed.",
        ),
        ("(t (a 1 2))", single),
        ("(t (a))", single),
        ("(t (a (create$ 1)))", single),
        ("(t (a $?x))", single),
        (
            "(required)",
            "[TMPLTRHS1] Slot a requires a value because of its (default ?NONE) attribute.",
        ),
        ("(b (3 4))", "[EXPRNPSR1] A function name must be a symbol"),
        ("(b ())", "[EXPRNPSR1] A function name must be a symbol"),
        (
            "(b (+ 1 ?))",
            "[EXPRNPSR2] Expected a constant, variable, or expression.",
        ),
        (
            "(b (if))",
            "[EXPRNPSR2] Expected a constant, variable, or expression.",
        ),
        (
            "(b (switch 1 (case 1 then 1) (case 1 then 2)))",
            "[PRCDRPSR3] Duplicate case found in switch function.",
        ),
        (
            "(b (switch 1 (case 1 then 1) (case 1)))",
            "[PRCDRPSR3] Duplicate case found in switch function.",
        ),
        (
            "(b (return 1))",
            "[PRCDRPSR2] The return function is not valid in this context.",
        ),
        (
            "(b (break))",
            "[PRCDRPSR2] The break function not valid in this context.",
        ),
        // Only the actions of a query make another error a syntax error.
        (
            "(b (any-factp ((?f t)) (nosuch)))",
            "[EXPRNPSR3] Missing function declaration for nosuch.",
        ),
        (
            "(b (do-for-fact ((?f t)) (+ 1 ?) 1))",
            "[EXPRNPSR2] Expected a constant, variable, or expression.",
        ),
        (
            "(b (assert (do-for-fact ((?f t)) TRUE (nosuch))))",
            "[EXPRNPSR1] A function name must be a symbol",
        ),
        (
            "(b (modify ?*g* (a 1) (a 2)))",
            "[PRNTUTIL5] The slot a has already been parsed.",
        ),
        // The first error decides, and variables come last.
        (
            "(b ?x (nosuch) (bind 1 2))",
            "[EXPRNPSR3] Missing function declaration for nosuch.",
        ),
    ] {
        let (engine, halt_reason) = assert_string(fact);
        assert_eq!(halt_reason, HaltReason::AgendaEmpty, "{fact}");
        assert_eq!(engine.get_output("t"), Some("FALSEafter"), "{fact}");
        let notice = format!("\n{notice}\n");
        assert_eq!(engine.get_output("werror"), Some(&notice[..]), "{fact}");
    }
}

#[test]
fn assert_string_words_some_errors_as_a_load_does() {
    for (fact, code) in [
        ("(t (n x))", "[CSTRNCHK1]"),
        ("(b (one))", "[ARGACCES4]"),
        ("(b (length$))", "[ARGACCES4]"),
        ("(b (+ 1 a))", "[ARGACCES5]"),
        // An error in a call comes before one of the form that needs its value.
        ("(b (progn$ (abs) 1))", "[ARGACCES4]"),
        ("(b (foreach ?f (abs) 1))", "[ARGACCES4]"),
        (
            "(b (loop-for-count (?i 1 (create$ (abs))) 1))",
            "[ARGACCES4]",
        ),
        ("(b (if (abs)))", "[ARGACCES4]"),
        ("(b (switch 1 (case (one))))", "[ARGACCES4]"),
        ("(b (modify 1 (a 2)))", "[TMPLTFUN1]"),
        ("(b (bind ?*nosuch* 1))", "[GLOBLPSR1]"),
        ("(b (progn$ (?f (create$ 1)) (bind ?f 1)))", "[MULTIFUN2]"),
        ("(b (any-factp ((?f t)) (bind ?q 1)))", "[FACTQPSR2]"),
        ("(b (do-for-fact ((?f t)) TRUE (bind ?f 1)))", "[FACTQPSR3]"),
        (
            "(b (any-factp ((?f t) (?f t)) TRUE))",
            "duplicate query member",
        ),
    ] {
        let (engine, halt_reason) = assert_string(fact);
        assert_eq!(halt_reason, HaltReason::AgendaEmpty, "{fact}");
        assert_eq!(engine.get_output("t"), Some("FALSEafter"), "{fact}");
        let notice = engine.get_output("werror").unwrap_or_default();
        assert!(notice.contains(code), "{fact}: {notice}");
    }
}

/// A syntax error, a local variable and an error of the evaluation end the actions.
#[test]
fn assert_string_stops_for_syntax_errors_and_variables() {
    for fact in [
        "(b ?x)",
        "(t (a ?x))",
        "(b ?)",
        "(b = 3)",
        "(t (m = 3))",
        "(t 3)",
        "(t (3 4))",
        "(t ())",
        "(3 4)",
        "()",
        "",
        "(b",
        "(b (if TRUE))",
        "(b (bind 3 1))",
        "(b (assert))",
        "(b (progn$ (?f 1) 1))",
        "(b (any-factp () TRUE))",
        "(initial-fact 1)",
        "(b (bind 1 2) (nosuch))",
        "(b (bind ? 1))",
        "(b (bind $? 1))",
        "(b (bind | 1))",
        "(b (bind (5) 1))",
        "(b (bind () 1))",
        "(b (bind (if) 1))",
        "(b (bind (+ 1 ?) 1))",
        "(b (if TRUE then ?))",
        "(b (while FALSE do $?))",
        "(b (loop-for-count (5) do))",
        "(b (progn$ ((f)) 1))",
        "(b (progn$ a|b 1))",
        "(b (loop-for-count (?i 1 (create$ 2)) do 1))",
        "(b (modify ?*g* a))",
        "(b (modify ?*g* ?))",
        "(b (duplicate ?*g* (a 1) | (n 1)))",
        "(t $?)",
        "(b (assert (t ?)))",
        "(b (assert (t (a 1) $?)))",
        "(b (switch 1 (default ? 1)))",
        "(b (switch 1 (case 1 then 1 & 1)))",
        "(b (do-for-fact ((?f t)) TRUE (nosuch)))",
        "(b (do-for-all-facts ((?f t)) TRUE (create$ (+ 1 ?))))",
        "(b (delayed-do-for-all-facts ((?f t)) TRUE 1 (one) 2))",
        "(b (do-for-fact ((?f t)) TRUE (any-factp ((?g nosuch)) TRUE)))",
        "(b (do-for-fact ((?f t)) TRUE (do-for-fact ((?g t)) (bind ?q 1) 1)))",
        "(b (do-for-fact ((?f t)) TRUE (assert (not 1))))",
        "(b (/ 1 0))",
    ] {
        let (engine, halt_reason) = assert_string(fact);
        assert_eq!(halt_reason, HaltReason::ActionError, "{fact}");
        assert_eq!(engine.get_output("t"), None, "{fact}");
        assert_eq!(engine.get_output("werror"), None, "{fact}");
    }
}

#[test]
fn build_installs_executable_constructs_during_a_run() {
    let engine = run(r#"(defrule run =>
      (printout t (build "(deftemplate p (slot n))") " ")
      (printout t (build "(defrule later (p (n ?n)) => (printout t later ?n crlf))") crlf)
      (assert-string "(p (n 8))"))"#);
    assert_eq!(engine.get_output("t"), Some("TRUE TRUE\nlater8\n"));
    assert_eq!(engine.fact_count(), 1);
}

#[test]
fn build_failure_returns_false_and_preserves_a_previous_definition() {
    let engine = run(r#"(deftemplate p (slot n (default 7)))
      (defrule run =>
        (printout t (build "(deftemplate p (slot n (type INTEGER) (default bad)))") " ")
        (printout t (build "(assert (p))") " ")
        (printout t (fact-slot-value (assert-string "(p)") n) crlf))"#);
    assert_eq!(engine.get_output("t"), Some("FALSE FALSE 7\n"));
}

#[test]
fn textual_eval_cannot_capture_or_modify_a_callers_local_bindings() {
    let mut engine = Engine::with_rules(
        r#"(deffunction f (?x) (eval "?x"))
      (defrule run => (printout t prefix ":" (f 7) "after"))"#,
    )
    .unwrap();
    assert_eq!(
        engine.run(RunLimit::Unlimited).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert_eq!(engine.get_output("t"), Some("prefix:"));
    let engine = run(r#"(defrule run => (bind ?x 9)
      (printout t (eval "(bind ?x 4)") " " ?x " ")
      (printout t (eval "(loop-for-count (?i 1 2) (printout t ?i))") crlf))"#);
    assert_eq!(engine.get_output("t"), Some("4 9 12FALSE\n"));
}

#[test]
fn dynamic_source_retains_effect_restrictions_and_loop_limits() {
    let mut engine = Engine::with_rules(
        r#"(deffunction effect () (eval "(assert (bad))"))
      (defrule run (test (effect)) => (assert (after)))"#,
    )
    .unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.fact_count(), 0);
    let mut config = EngineConfig::default();
    config.max_action_loop_iterations = 3;
    let mut engine = Engine::new(config);
    engine
        .load_str(r#"(defrule run => (loop-for-count 2 (eval "(loop-for-count 2 do 1)")))"#)
        .unwrap();
    engine.reset().unwrap();
    assert_eq!(
        engine.run(RunLimit::Unlimited).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert!(engine.action_diagnostics()[0]
        .to_string()
        .contains("iteration"));
}

#[test]
fn construct_initializers_reject_reentrant_build_without_corrupting_templates() {
    for source in [
        r#"(deftemplate p (slot x (default (build "(deftemplate p (slot y))"))))"#,
        r#"(defglobal ?*g* = (build "(deftemplate p)"))"#,
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        assert!(engine.load_str(source).is_err());
        engine
            .load_str("(deftemplate p (slot n (default 7)))")
            .unwrap();
        let fact = engine.assert_template("p", &[], ()).unwrap();
        assert!(matches!(
            engine.get_fact_slot_by_name(fact, "n").unwrap(),
            Value::Integer(7)
        ));
    }
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(r#"(assert (created (build "(deftemplate p (slot n))")))"#)
        .unwrap();
    engine.assert_template("p", &[], ()).unwrap();
}

// A `build` reached while a fact of the template is being assembled must not
// redefine that template. CLIPS 6.30 rejects the redefinition, keeps the fact
// as `(x)` and halts the rule at the `modify` of a slot the template lacks:
//
//   [CSTRCPSR4] Cannot redefine deftemplate p while it is in use.
//
//   ERROR:
//   (deftemplate MAIN::p
//   (x)
//
//   [TMPLTDEF1] Invalid slot z not defined in corresponding deftemplate p.
//   [PRCCODE4] Execution halted during the actions of defrule r.
//
// These stay Rust tests rather than a corpus golden: Ferric reports the
// CSTRCPSR4 rejection but does not echo the failed construct (`ERROR:` and
// `(deftemplate MAIN::p`) as CLIPS's parser does.
fn assert_rejected_template_redefinition(source: &str) {
    let mut engine = Engine::with_rules(source).unwrap();
    assert_eq!(
        engine.run(RunLimit::Count(30)).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert_eq!(engine.get_output("t"), Some("FALSE (x)\n"));
    assert!(engine
        .get_output("werror")
        .is_some_and(|text| text.contains("CSTRCPSR4")));
    assert!(format!("{:?}", engine.action_diagnostics()).contains("modify"));
}

#[test]
fn eval_assert_cannot_redefine_its_template_from_a_slot_expression() {
    assert_rejected_template_redefinition(
        r#"(deftemplate p (slot x))
      (deffunction mk ()
        (eval "(assert (p (x (build \"(deftemplate p (slot y) (slot z))\"))))"))
      (defrule r => (bind ?f (mk))
        (printout t (fact-slot-value ?f x) " " (fact-slot-names ?f) crlf)
        (modify ?f (z 3)))"#,
    );
}

#[test]
fn a_dynamic_default_cannot_redefine_the_template_it_is_filling() {
    assert_rejected_template_redefinition(
        r#"(deftemplate p
        (slot x (default-dynamic (build "(deftemplate p (slot y) (slot z))"))))
      (defrule r => (bind ?f (eval "(assert (p))"))
        (printout t (fact-slot-value ?f x) " " (fact-slot-names ?f) crlf)
        (modify ?f (z 3)))"#,
    );
}

#[test]
fn host_template_assertion_keeps_its_template_while_defaults_build() {
    let mut engine = Engine::with_rules(
        r#"(deftemplate p
        (slot x (default-dynamic (build "(deftemplate p (slot y) (slot z))"))))"#,
    )
    .unwrap();
    let fact = engine.assert_template("p", &[], ()).unwrap();
    assert!(matches!(
        engine.get_fact_slot_by_name(fact, "x").unwrap(),
        Value::Symbol(_)
    ));
    assert!(engine.get_fact_slot_by_name(fact, "z").is_err());
    assert!(engine
        .get_output("werror")
        .is_some_and(|text| text.contains("CSTRCPSR4")));
    engine
        .load_str(
            "(defrule r ?f <- (p (x ?x))
          => (printout t ?x \" \" (fact-slot-names ?f) crlf)
             (bind ?g ?f) (modify ?g (z 3)))",
        )
        .unwrap();
    assert_eq!(
        engine.run(RunLimit::Count(30)).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert_eq!(engine.get_output("t"), Some("FALSE (x)\n"));
    assert!(format!("{:?}", engine.action_diagnostics()).contains("modify"));
}

// The same holds for an ordered relation that only dynamically evaluated
// source names: its fact keeps the relation implied while its fields run
// `build`. CLIPS 6.30 prints the following; Ferric reports its own rejection
// text on werror instead of the CSTRCPSR4 diagnostic and construct echo:
//
//   [CSTRCPSR4] Cannot redefine deftemplate p while it is in use.
//
//   ERROR:
//   (deftemplate MAIN::p
//   p (implied) (implied)
//   later FALSE
#[test]
fn eval_assert_keeps_its_ordered_relation_implied_while_fields_build() {
    let engine = run(r#"(defrule r =>
      (bind ?f (eval "(assert (p (build \"(deftemplate p (slot x))\")))"))
      (printout t (fact-relation ?f) " " (fact-slot-names ?f) " "
        (deftemplate-slot-names p) crlf)
      (build "(defrule later (p ?x) => (printout t later \" \" ?x crlf))"))"#);
    assert_eq!(
        engine.get_output("t"),
        Some("p (implied) (implied)\nlater FALSE\n")
    );
    assert!(engine
        .get_output("werror")
        .is_some_and(|text| text.contains("ordered relation is in use")));
}

// A top-level assertion holds its relation the same way. CLIPS 6.30 rejects
// the build and `(deftemplate-slot-names p)` is then `(implied)`.
#[test]
fn top_level_assert_keeps_its_ordered_relation_implied_while_fields_build() {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str(r#"(assert (p (build "(deftemplate p (slot x))")))"#)
        .unwrap();
    assert!(engine
        .get_output("werror")
        .is_some_and(|text| text.contains("ordered relation is in use")));
    engine
        .load_str("(defrule show => (printout t (deftemplate-slot-names p) crlf))")
        .unwrap();
    engine.reset().unwrap();
    engine.run(RunLimit::Count(30)).unwrap();
    assert_eq!(engine.get_output("t"), Some("(implied)\n"));
}

fn rejections(engine: &Engine) -> Vec<&str> {
    engine
        .get_output("werror")
        .unwrap_or("")
        .lines()
        .filter(|line| line.contains("in use"))
        .collect()
}

// A top-level assertion prepares every fact first and keeps all of them, not
// only the one being evaluated, in use until the last is published. CLIPS
// 6.30 rejects both builds (CSTRCPSR4 for p and for q) and then prints
//   q 1 / trigger2 FALSE / trigger FALSE / (x) (implied) / p 42
#[test]
fn top_level_assert_holds_every_prepared_fact() {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str(
            r#"(deftemplate p (slot x))
        (assert (trigger (build "(deftemplate p (slot y))")) (p (x 42)))
        (assert (trigger2 (build "(deftemplate q (slot a))")) (q 1))
        (defrule show => (printout t (deftemplate-slot-names p) " " (deftemplate-slot-names q) crlf)
          (do-for-all-facts ((?f p)) TRUE (printout t p " " ?f:x crlf)))
        (defrule t1 (trigger ?x) => (printout t "trigger " ?x crlf))
        (defrule t2 (trigger2 ?x) => (printout t "trigger2 " ?x crlf))
        (defrule q (q ?x) => (printout t "q " ?x crlf))"#,
        )
        .unwrap();
    assert_eq!(rejections(&engine).len(), 2);
    engine.run(RunLimit::Count(30)).unwrap();
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(
        engine.get_output("t"),
        Some("q 1\ntrigger2 FALSE\ntrigger FALSE\n(x) (implied)\np 42\n")
    );
}

// An eval expression holds the templates and relations it names while it
// runs, even when its caller does not name them. CLIPS 6.30 rejects all three
// builds and prints <Fact-1> <Fact-3> <Fact-4>, (x) (implied), p 41, p 42.
#[test]
fn eval_holds_the_templates_and_relations_its_expression_names() {
    let engine = run(r#"(deftemplate p (slot x))
      (defrule r =>
        (printout t (eval "(progn (build \"(deftemplate p (slot y))\") (assert (p (x 41))))") " ")
        (printout t (eval "(assert (trigger (build \"(deftemplate p (slot z))\")) (p (x 42)))") " ")
        (printout t (eval "(assert (trigger (build \"(deftemplate q (slot a))\")) (q 1))") crlf)
        (printout t (deftemplate-slot-names p) " " (deftemplate-slot-names q) crlf)
        (eval "(do-for-all-facts ((?f p)) TRUE (printout t p \" \" ?f:x crlf))"))"#);
    assert_eq!(rejections(&engine).len(), 3);
    assert_eq!(
        engine.get_output("t"),
        Some("<Fact-1> <Fact-3> <Fact-4>\n(x) (implied)\np 41\np 42\n")
    );
}

// The hold ends with the expression: a later build replaces the template.
#[test]
fn eval_releases_its_templates_when_it_returns() {
    let engine = run(r#"(deftemplate p (slot x))
      (defrule r =>
        (eval "(progn (assert (p (x 1))) (retract 1))")
        (printout t (build "(deftemplate p (slot y))") " " (deftemplate-slot-names p) crlf))"#);
    assert_eq!(engine.get_output("t"), Some("TRUE (y)\n"));
}

// A rule that removes itself keeps running its actions, and they keep their
// templates in use. CLIPS 6.30 instead refuses the undefrule
// ([PRNTUTIL4] Unable to delete defrule r.), then likewise rejects the build
// (CSTRCPSR4) and prints FALSE and (x).
#[test]
fn a_rule_that_removed_itself_keeps_its_templates_in_use() {
    let engine = run(r#"(deftemplate p (slot x))
      (defrule r =>
        (undefrule r)
        (printout t (build "(deftemplate p (slot y))") " ")
        (assert (p (x 42)))
        (printout t (deftemplate-slot-names p) " "
          (eval "(find-all-facts ((?f p)) (eq ?f:x 42))") crlf))"#);
    assert_eq!(engine.get_output("t"), Some("FALSE (x) (<Fact-1>)\n"));
    assert_eq!(rejections(&engine).len(), 1);
}

// As loading source does, parsing an eval expression declares the implied
// template of an assertion that never runs. CLIPS 6.30 prints
// (initial-fact) / (initial-fact hidden) (implied).
#[test]
fn eval_declares_the_implied_templates_it_parses() {
    let engine = run(r#"(defrule probe =>
      (printout t (get-deftemplate-list) crlf)
      (eval "(if FALSE then (assert (hidden)))")
      (assert-string "(other)")
      (printout t (get-deftemplate-list) " " (deftemplate-slot-names hidden) crlf))"#);
    assert_eq!(
        engine.get_output("t"),
        Some("(initial-fact)\n(initial-fact hidden other) (implied)\n")
    );
}

/// A rejected definition leaves an empty function if anything calls it. A call in
/// a salience is only found in the source of the rule, which has to be read with
/// the templates in mind: `assert` and `if` are slots here.
#[test]
fn a_function_named_in_a_salience_is_in_use_whatever_the_slots_are_called() {
    let mut engine = Engine::with_rules(
        "(deftemplate t (slot assert) (slot if))
         (deffunction f () 1)
         (deffunction g () 1)
         (deffunction unused () 1)
         (defrule r (declare (salience (f))) => (assert (t (assert 1))))
         (defrule s (declare (salience (progn (assert (t (if 2))) (g)))) =>)",
    )
    .unwrap();
    for (name, remains) in [("f", true), ("g", true), ("unused", false)] {
        let source = format!("(deffunction {name} () (missing))");
        assert!(engine.load_str(&source).is_err());
        assert_eq!(
            engine.eval_str(&format!("({name})")).is_ok(),
            remains,
            "{name}"
        );
    }
}
