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

/// An error in a condition halts the operation that has led to it. That ends with the
/// operation, even if this fails before its end: as in CLIPS, the next one starts anew.
#[test]
fn an_error_in_a_condition_halts_no_later_operation() {
    let seed = r#"
        (defrule go (start) => (printout t "go ") (printout t "on" crlf))
        (deffacts seed (start))"#;
    let failing = "
        (deffunction make () (assert (item 0)) (create$ 1 2))
        (deftemplate made (slot value (type INTEGER) (default-dynamic (make))))
        (defrule fails (item ?x) (test (> (div 6 ?x) 0)) =>)";
    for next in ["run", "step", "facts", "reset", "clear"] {
        let mut engine = Engine::with_rules(&format!("{seed}{failing}")).unwrap();
        engine.assert_template("made", &[], ()).unwrap_err();
        assert_eq!(engine.action_diagnostics().len(), 1, "{next}");
        match next {
            "step" => drop(engine.step().unwrap().unwrap()),
            "facts" => {
                engine.eval_str("(facts)").unwrap();
                assert!(output(&mut engine).contains("(start)"));
            }
            "reset" => engine.reset().unwrap(),
            "clear" => {
                engine.clear();
                engine.load_str(seed).unwrap();
                engine.reset().unwrap();
            }
            _ => {}
        }
        engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(output(&mut engine), "go on\n", "{next}");
        engine.debug_assert_consistency();
    }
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

/// A fact can match a `not` or `exists` in several ways. CLIPS evaluates the test CE behind
/// the condition for each of them until one decides, in turn with other conditions of the
/// same pattern. The outputs are those of CLIPS 6.30, and so is the number of errors.
#[test]
fn a_test_ce_behind_a_condition_is_evaluated_for_each_way_to_match() {
    let seen = "(deffunction seen (?what) (printout t ?what \" \") FALSE)";
    let late = "(defglobal ?*n* = 0)
        (deffunction late (?from) (bind ?*n* (+ ?*n* 1)) (= ?*n* ?from))";
    // Definitions, rules, the commands after them, the output and the number of errors.
    let programs = [
        (
            seen,
            "(defrule a (k ?k) (not (l $? ?x $?)) (test (seen a)) =>)
             (defrule b (k ?k) (exists (l $? ?x $?)) (test (seen b)) =>)
             (defrule c (k ?k) (not (l $? 1 $?)) (test (seen c)) =>)",
            "(assert (k 1)); (assert (k 2)); (assert (l 1 2 1)); (assert (k 3))",
            "c a c a c c b b a a b b a a c c b b a a b b b ",
            0,
        ),
        // The fact is still arriving when it leads to a partial match for the `exists`.
        (
            seen,
            "(defrule a (l $? ?x $?) (exists (l $? ?y $?)) (test (seen ?x)) =>)",
            "(assert (l 1 2 3)); (assert (l 4))",
            "3 3 2 2 2 3 1 1 1 1 2 3 4 4 4 4 ",
            0,
        ),
        (
            seen,
            "(defrule a (exists (l $? ?x $?)) (test (seen a)) =>)
             (defrule b (not (l $? ?x $?)) (test (seen b)) =>)",
            "(assert (l 1 2 3))",
            "b b a b a b a ",
            0,
        ),
        // One of the ways decides although the first did not.
        (
            late,
            "(defrule a (k ?k) (not (l $? ?x $?)) (test (late 4)) =>)
             (defrule b (k ?k) (exists (l $? ?x $?)) (test (late 9)) => (printout t \"b\" ?k))",
            "(assert (k 1)); (assert (l 1 2 3)); (assert (k 2)); (printout t ?*n*); (run)",
            "9b2",
            0,
        ),
        (
            "",
            "(defrule a (k ?k) (exists (l $? ?x $?)) (test (> ?k 0)) =>)",
            "(assert (k a)); (assert (l 1 2 3)); (assert (l 4)); (assert (k b))",
            "",
            8,
        ),
        // A test that can only fail again is not repeated.
        (
            "",
            "(defrule a (k ?k) (exists (l $? ?x $?)) (test (> ?k 1)) => (printout t \"a\" ?k))",
            "(assert (k 1)); (assert (l 1 2 3)); (assert (k 2)); (run)",
            "a2",
            0,
        ),
    ];
    for (definitions, rules, commands, expected, errors) in programs {
        for restored in [false, true] {
            let mut engine = Engine::with_rules(definitions).unwrap();
            engine.load_str(rules).unwrap();
            let (mut printed, mut diagnostics) = (output(&mut engine), 0);
            for command in commands.split(';').map(str::trim) {
                #[cfg(feature = "serde")]
                if restored {
                    let format = ferric_rules_runtime::SerializationFormat::Cbor;
                    let saved = engine.serialize(format).unwrap();
                    engine = Engine::deserialize(&saved, format).unwrap();
                }
                if command == "(run)" {
                    engine.run(RunLimit::Unlimited).unwrap();
                } else {
                    engine.eval_str(command).unwrap();
                }
                printed += &output(&mut engine);
                diagnostics += engine.action_diagnostics().len();
                engine.clear_action_diagnostics();
                engine.debug_assert_consistency();
            }
            let _ = restored;
            assert_eq!((&*printed, diagnostics), (expected, errors), "{rules}");
        }
    }
}
