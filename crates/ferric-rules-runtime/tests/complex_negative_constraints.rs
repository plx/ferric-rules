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
