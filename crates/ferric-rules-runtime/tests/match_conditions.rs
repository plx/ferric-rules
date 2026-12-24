//! Test CEs run inside the assertion, retraction, reset or installation that
//! reaches them, so nothing they do may disturb the rest of that operation.

use ferric_rules_runtime::{ActionError, Engine, HaltReason, RunLimit, Value};

fn output(engine: &mut Engine) -> String {
    let text = engine.get_output("t").unwrap_or_default().to_owned();
    engine.clear_output_channel("t");
    text
}

const FALLIBLE: &str = r#"
    (defrule direct (item ?x) => (printout t "direct " ?x crlf))
    (defrule tested (item ?x) (test (> (div 6 ?x) 0)) => (printout t "tested " ?x crlf))
    (defrule guarded (item ?x) (not (and (flag) (test (> (div 6 ?x) 0)))) =>
      (printout t "guarded " ?x crlf))
    (defrule unflagged (item ?x) (not (flag)) (test (> (div 6 ?x) 0)) =>
      (printout t "unflagged " ?x crlf))
    (defrule last (declare (salience -1)) ?f <- (flag) => (retract ?f))
"#;

#[test]
fn a_failing_condition_does_not_disturb_the_operation_around_it() {
    let mut engine = Engine::with_rules(FALLIBLE).unwrap();
    engine.assert_ordered("flag", ()).unwrap();

    // `tested` and the test inside `guarded` divide by zero. The first does not
    // match, the second blocks the rule, and the propagation continues with the
    // other rules. CLIPS 6.30 prints the same in every step.
    let zero = engine.assert_ordered("item", Value::Integer(0)).unwrap();
    assert_eq!(engine.action_diagnostics().len(), 2);
    engine.debug_assert_consistency();
    engine.assert_ordered("item", Value::Integer(2)).unwrap();
    assert_eq!(engine.action_diagnostics().len(), 2);
    engine.debug_assert_consistency();

    engine.run(RunLimit::Count(3)).unwrap();
    assert_eq!(output(&mut engine), "direct 2\ntested 2\ndirect 0\n");

    // The retraction in `last` fails on (item 0) for `unflagged` and still frees
    // the other matches, but it ends the run.
    let run = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(run.halt_reason, HaltReason::ActionError);
    assert!(matches!(
        engine.action_diagnostics(),
        [ActionError::Condition { rules, .. }, ActionError::Evaluator(_)] if rules == &["unflagged"]
    ));
    assert_eq!(output(&mut engine), "");
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.action_diagnostics().len(), 0);
    assert_eq!(output(&mut engine), "guarded 0\nunflagged 2\nguarded 2\n");
    engine.debug_assert_consistency();

    engine.retract(zero).unwrap();
    engine.debug_assert_consistency();
}

#[test]
fn a_failing_condition_leaves_an_installed_rule_usable() {
    let mut engine = Engine::with_rules("(deffacts seed (item 0) (item 2))").unwrap();
    engine.load_str(FALLIBLE).unwrap();
    assert_eq!(engine.action_diagnostics().len(), 2, "tested and unflagged");
    engine.debug_assert_consistency();
    engine.assert_ordered("item", Value::Integer(3)).unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    let text = output(&mut engine);
    for value in [2, 3] {
        for rule in ["direct", "tested", "guarded", "unflagged"] {
            assert!(text.contains(&format!("{rule} {value}\n")), "{text}");
        }
    }
    assert!(!text.contains("tested 0"), "{text}");
}

#[test]
fn a_condition_cannot_change_the_engine_it_is_matching_in() {
    for effect in [
        "(assert (extra))",
        "(retract 1)",
        "(focus MAIN)",
        "(reset)",
        "(clear)",
        "(halt)",
        r#"(build "(defrule extra (item ?) =>)")"#,
        "(set-strategy breadth)",
    ] {
        let mut engine = Engine::with_rules(&format!(
            "(deffunction change () {effect} TRUE)
             (defrule tested (item ?x) (test (change)) => (printout t tested crlf))
             (defrule direct (item ?x) => (printout t direct crlf))"
        ))
        .unwrap();
        engine.assert_ordered("item", Value::Integer(1)).unwrap();
        assert_eq!(engine.action_diagnostics().len(), 1, "{effect}");
        assert_eq!(engine.facts().unwrap().count(), 1, "{effect}");
        assert_eq!(engine.agenda_len(), 1, "{effect}");
        engine.debug_assert_consistency();
        engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(output(&mut engine), "direct\n", "{effect}");
    }
}

#[test]
fn stepping_through_tested_matches_equals_one_run() {
    let source = r#"
        (defrule open (gate) => (printout t "open" crlf))
        (defrule plain (item ?x) (not (gate)) => (printout t "plain " ?x crlf))
        (defrule tested (item ?x) (not (gate)) (test (> ?x 1)) =>
          (printout t "tested " ?x crlf) (assert (seen ?x)))
        (defrule pair (seen ?x) (item ?y) (test (<> ?x ?y)) => (printout t "pair " ?x ?y crlf))
        (defrule release (declare (salience -5)) ?g <- (gate) => (retract ?g))
        (deffacts seed (gate) (item 1) (item 2) (item 3))
    "#;
    let mut whole = Engine::with_rules(source).unwrap();
    whole.run(RunLimit::Unlimited).unwrap();
    let mut stepped = Engine::with_rules(source).unwrap();
    while stepped.run(RunLimit::Count(1)).unwrap().rules_fired == 1 {
        stepped.debug_assert_consistency();
    }
    let expected = output(&mut whole);
    assert_eq!(output(&mut stepped), expected);
    assert_eq!(expected.lines().count(), 1 + 3 + 2 + 4);
}
