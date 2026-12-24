//! General field expressions in a directly negated pattern are match conditions.

use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

#[test]
fn direct_constraints_and_ncc_tests_track_the_same_blockers() {
    // Blockers of `(anchor 2)`: data whose square is above 4. The return-value
    // form states the complement, so that 1 is its only blocker.
    for (condition, blockers, others) in [
        (
            "(not (data ?x&:(> (* ?x ?x) (* ?min ?min))))",
            [3_i64, 4],
            1_i64,
        ),
        (
            "(not (and (data ?x) (test (> (* ?x ?x) (* ?min ?min)))))",
            [3, 4],
            1,
        ),
        ("(not (data ?x&=(* ?x ?x)))", [1, 0], 3),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        engine.assert_ordered("anchor", 2_i64).unwrap();
        // One blocker is already there when the rule is installed.
        let blocker = engine.assert_ordered("data", blockers[0]).unwrap();
        engine
            .load_str(&format!(
                "(defrule candidate (anchor ?min) {condition} => (printout t \"safe\" crlf))"
            ))
            .unwrap();
        let irrelevant = engine.assert_ordered("data", others).unwrap();
        assert_eq!(engine.agenda_len(), 0, "{condition}");
        engine.retract(blocker).unwrap();
        assert_eq!(engine.agenda_len(), 1, "{condition}");

        // The replacement witness must cancel the pending activation before run.
        let replacement = engine.assert_ordered("data", blockers[1]).unwrap();
        assert_eq!(engine.agenda_len(), 0, "{condition}");
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
        assert_eq!(engine.get_output("t"), None);
        engine.retract(irrelevant).unwrap();
        assert_eq!(engine.agenda_len(), 0, "{condition}");
        engine.retract(replacement).unwrap();
        assert_eq!(engine.agenda_len(), 1, "{condition}");

        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 1);
        assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
        assert_eq!(engine.get_output("t"), Some("safe\n"));
        assert!(engine.action_diagnostics().is_empty());
        engine.rete().validate_consistency().unwrap();
    }
}

/// In CLIPS an error in a join test of a negated pattern counts as a match, so
/// the fact blocks the rule. Every other pattern does not match it.
#[test]
fn an_error_in_a_native_comparison_blocks_a_negation() {
    // Agenda length with no `item`, and with `(item word 1)`.
    for (condition, without, with) in [
        ("(not (item ?x&:(<> ?x ?k) ?))", 1, 0),
        ("(not (item ?x&:(!= ?k ?x) ?))", 1, 0),
        ("(not (item ?x&:(>= ?x ?k) ?))", 1, 0),
        ("(not (item =(+ ?s 1) ?))", 1, 0),
        ("(not (item ?x&:(eq (- ?x 1) ?k) ?))", 1, 0),
        ("(not (not (not (item ?x&:(<> ?x ?k) ?))))", 1, 0),
        ("(not (item $? ?x&:(<> ?x ?k) $?))", 1, 0),
        ("(not (item $?x&:(> ?x ?k)))", 1, 0),
        // The tests after the error are not evaluated, except that the
        // equality tests find the fact. Those before it are.
        ("(not (item ?x&:(> ?x ?k) ~?one))", 1, 0),
        ("(not (item ?x&:(> ?x ?k) ?one))", 1, 0),
        ("(not (item ?x&:(> ?x ?k) ?k))", 1, 1),
        ("(not (item ?x&~?s&:(> ?x ?k) ?))", 1, 1),
        ("(not (item ?x&:(> ?x ?k)&~word ?))", 1, 1),
        ("(forall (one ?) (item ?x&:(<> ?x ?k) ?))", 0, 1),
        // An error in any other pattern is no match. Tests of one fact, here
        // with a literal, are not join tests.
        ("(item ?x&:(<> ?x ?k) ?)", 0, 0),
        ("(exists (item ?x&:(<> ?x ?k) ?))", 0, 0),
        ("(not (and (item ?x&:(<> ?x ?k) ?) (one ?)))", 1, 1),
        ("(not (item ?x&:(<> ?x 3) ?))", 1, 1),
        ("(not (item ?x ?y&:(<> ?x ?y)))", 1, 1),
    ] {
        let rule = format!("(defrule r (one ?one) (k ?k) (s ?s) {condition} =>)");
        for rule_first in [true, false] {
            let mut engine = Engine::new(EngineConfig::default());
            if rule_first {
                engine.load_str(&rule).unwrap();
            }
            engine.load_str("(assert (one 1) (k 3) (s word))").unwrap();
            if !rule_first {
                engine.load_str(&rule).unwrap();
            }
            assert_eq!(engine.agenda_len(), without, "{condition}");
            engine.load_str("(assert (item word 1))").unwrap();
            assert_eq!(engine.agenda_len(), with, "{condition}");
            engine.rete().validate_consistency().unwrap();
            #[cfg(feature = "serde")]
            {
                let format = ferric_rules_runtime::SerializationFormat::RECOMMENDED;
                let bytes = engine.serialize(format).unwrap();
                engine = Engine::deserialize(&bytes, format).unwrap();
            }
            let item = engine.find_facts("item").unwrap()[0].0;
            engine.retract(item).unwrap();
            assert_eq!(engine.agenda_len(), without, "{condition}");
        }
    }
}

/// Enough facts for an indexed lookup must give the same blockers as a scan.
#[test]
fn an_error_blocks_only_the_matches_that_its_equality_tests_select() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(defrule r (limit ?id ?l) (not (item ?x&:(> ?x ?l) ?id)) => (printout t ?id \" \"))",
        )
        .unwrap();
    for id in 0_i64..20 {
        let value = if id % 5 == 0 { "word" } else { "3" };
        engine
            .load_str(&format!("(assert (item {value} {id}))"))
            .unwrap();
    }
    for id in 0..20 {
        engine
            .load_str(&format!("(assert (limit {id} {}))", id % 4))
            .unwrap();
    }
    engine.run(RunLimit::Unlimited).unwrap();
    // Only a limit of 3 is not below the item 3, and `word` blocks 15 too.
    assert_eq!(engine.get_output("t"), Some("19 11 7 3 "));
}

/// A retraction releases the matches it blocked in the order of the splits that
/// blocked them, also where the test of such a split was an error. The outputs
/// are those of CLIPS 6.30.
#[test]
fn a_retraction_releases_matches_by_the_split_whose_error_blocked_them() {
    for (fact, released) in [("(r 0 2 foo)", "13"), ("(r 0 foo 2)", "31")] {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(
                "(defrule release (a ?limit) (not (r $? ?x&:(> ?x ?limit) $?))
                   => (printout t ?limit))",
            )
            .unwrap();
        for command in [
            "(set-strategy breadth)",
            "(reset)",
            "(assert (a 1))",
            "(assert (a 3))",
            &format!("(assert {fact})"),
        ] {
            engine.eval_str(command).unwrap();
        }
        assert_eq!(engine.agenda_len(), 0, "{fact}");
        engine.eval_str("(retract 3)").unwrap();
        engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(engine.get_output("t"), Some(released), "{fact}");
    }
}
