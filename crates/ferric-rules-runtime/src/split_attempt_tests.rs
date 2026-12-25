//! Every change stops cleanly at every limit on split attempts that is too low for
//! it. The limit is set just before the change, so that no earlier one reaches it,
//! which a test from outside the crate cannot do.

use std::num::NonZeroUsize;

use crate::{Engine, EngineConfig, FactHandle, LoadError, RunLimit};

#[path = "../tests/match_limits/mod.rs"]
mod match_limits;
use match_limits::{
    assert_consistent, late_sharing_changes, Subject, SHARING_CHANGES, SHARING_RULES,
};

/// Enough for every change.
const AMPLE: usize = 1_000_000;

fn set_limit(engine: &mut Engine, limit: usize) {
    engine.config.max_split_attempts = NonZeroUsize::new(limit);
    engine.config.limit_network(&mut engine.rete);
}

/// An engine without a limit after some changes.
fn after(rules: &str, changes: &[&'static str]) -> Subject {
    let mut subject = Subject::new(Engine::new(EngineConfig::utf8()));
    subject.start(rules).unwrap();
    for change in changes {
        subject.apply(change).unwrap();
    }
    subject
}

/// Make each change with a limit that suffices and with some that do not. Returns
/// how many changes a limit can stop.
fn stop_each_change(rules: &str, changes: &[&'static str]) -> usize {
    let mut stopped = 0;
    for (index, change) in changes.iter().enumerate() {
        let before = || after(rules, &changes[..index]);
        let made = || after(rules, &changes[..=index]);
        let mut subject = before();
        set_limit(&mut subject.engine, AMPLE);
        subject.apply(change).unwrap();
        let needed = subject.engine.rete.split_attempts();
        assert_eq!(subject.observe(), made().observe(), "{change}");
        stopped += usize::from(needed > 1);

        let mut limits = vec![1, 2, needed / 3, needed / 2, needed.saturating_sub(1)];
        if needed < 10 {
            limits = (1..needed).collect();
        }
        limits.retain(|&limit| limit > 0 && limit < needed);
        limits.dedup();
        for limit in limits {
            let mut subject = before();
            set_limit(&mut subject.engine, limit);
            let error = subject.apply(change).unwrap_err();
            assert!(error.contains("split attempts"), "{change}: {error}");
            let engine = &mut subject.engine;
            assert_eq!(engine.rete.split_attempts(), limit, "{change}");
            assert_eq!(engine.rete.partial_matches(), 0, "{change}");
            assert_consistent(engine);

            // A reset makes it an engine that never had a limit, except that a rule
            // which reached it is not there.
            set_limit(engine, AMPLE);
            engine.reset().unwrap();
            assert_consistent(engine);
            let twins = [before(), made()];
            let twin = twins
                .into_iter()
                .find(|twin| twin.engine.rules() == engine.rules());
            if let Some(mut twin) = twin {
                twin.engine.reset().unwrap();
                assert_eq!(subject.observe(), twin.observe(), "{limit}: {change}");
            }
        }
    }
    stopped
}

#[test]
fn a_change_stops_at_each_limit_where_rules_share_joins() {
    let mut changes = SHARING_CHANGES.to_vec();
    changes.extend([
        "+(seq 1 2)",
        "+(b 2)",
        "+(seq 2 1 2)",
        "-(seq 1 2)",
        "-(b 1)",
    ]);
    let stopped = stop_each_change(SHARING_RULES, &changes);
    assert!(stopped >= 10, "a limit stops only {stopped} changes");
}

#[test]
fn a_change_stops_at_each_limit_where_rules_come_late() {
    let (functions, mut changes, _) = late_sharing_changes();
    changes.extend([
        "+(seq 1 2)",
        "+(b 2)",
        "+(seq 2 1 2)",
        "-(seq 1 2)",
        "+(b 1)",
    ]);
    let stopped = stop_each_change(functions, &changes);
    assert!(stopped >= 7, "a limit stops only {stopped} changes");
}

/// Rules that differ only in a test CE, so that they find out together what a fact and a
/// partial match have in common, and groups that a fact enters twice.
const ALIKE_RULES: &str = "
    (defglobal ?*calls* = 0)
    (deffunction called (?n) (bind ?*calls* (+ ?*calls* 1)) (> ?n 0))
    (deffacts start (b 1) (seq 2 1 2))
    (defrule join (b ?x) (seq $? ?x $?) (test (called ?x)) =>)
    (defrule join-more (b ?x) (seq $? ?x $?) (test (> ?x 0)) =>)
    (defrule join-most (b ?x) (seq $? ?x $?) (test (> ?x 1)) =>)
    (defrule not (b ?x) (not (seq $? ?x ?x $?)) (test (called ?x)) =>)
    (defrule not-more (b ?x) (not (seq $? ?x ?x $?)) (test (> ?x 0)) =>)
    (defrule exists (b ?x) (exists (seq $? ?x ?x $?)) (test (called ?x)) =>)
    (defrule exists-more (b ?x) (exists (seq $? ?x ?x $?)) (test (> ?x 0)) =>)
    (defrule walk (b ?x) (seq $? ?y&:(called ?y)&:(< ?y ?x) $?) (test (called ?x)) =>)
    (defrule walk-more (b ?x) (seq $? ?y&:(called ?y)&:(< ?y ?x) $?) (test (> ?x 0)) =>)
    (defrule not-walk (b ?x) (not (seq $? ?y&:(called ?y)&:(< ?y ?x) $?)) (test (> ?x 0)) =>)
    (defrule not-walk-more (b ?x) (not (seq $? ?y&:(called ?y)&:(< ?y ?x) $?))
      (test (called ?x)) =>)
    (defrule once (not (and (b ?x) (seq $? ?x $?))) =>)
    (defrule twice (not (and (b ?x) (seq $? ?x $?) (seq $? ?x ?x $?))) =>)
    (defrule some (not (and (b ?x) (exists (seq $? ?x ?x $?)) (not (seq ?x $?)))) =>)";

#[test]
fn a_change_stops_at_each_limit_where_rules_are_alike() {
    let stopped = stop_each_change(
        ALIKE_RULES,
        &[
            "+(b 2)",
            "+(seq 1 1 2)",
            "+(seq 3 2 2 1)",
            "(defrule late (b ?x) (seq $? ?x $?) (test (> ?x 2)) =>)
             (defrule late-not (b ?x) (not (seq $? ?x ?x $?)) (test (> ?x 1)) =>)
             (defrule late-group (not (and (b ?x) (seq $? ?x $?) (b ?x))) =>)",
            "+(b 3)",
            "-(seq 1 1 2)",
            "!(reset)",
            "+(seq 2 2)",
            "+(b 2)",
            "-(seq 2 2)",
            "+(seq 9 1 8 8)",
            "-(b 2)",
            "!(undefrule join)",
            "+(seq 1 2 3)",
            "!(reset)",
        ],
    );
    assert!(stopped >= 9, "a limit stops only {stopped} changes");
}

/// The search that reaches the limit comes before a reset tests the conditions of older
/// rules. These do not fail then, so they do not bar the negations before them.
#[test]
fn a_reset_that_stops_bars_no_negation() {
    let rules = "
        (defglobal ?*calls* = 0)
        (deffunction called (?n) (bind ?*calls* (+ ?*calls* 1)) (> ?n 0))
        (deffunction put () (assert (seq 1 2)) 0)
        (defglobal ?*put* = (put))
        (defrule tested (not (b ?)) (test (called 1)) =>)
        (defrule tested-group (not (and (b ?x) (c ?x))) (test (called 1)) =>)
        (defrule searching (not (none)) (seq $? ? $?) =>)";
    let stopped = stop_each_change(rules, &["!(reset)", "+(b 1)", "!(reset)"]);
    assert_eq!(stopped, 2);
}
