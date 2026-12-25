//! `EngineConfig::max_partial_matches`: what happens at the limit and after it.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;

use ferric_rules_runtime::evaluator::EvalError;
use ferric_rules_runtime::{
    ActionError, Engine, EngineConfig, EngineError, FactHandle, HaltReason, LoadError, RunLimit,
};

fn limited(limit: usize) -> Engine {
    let mut config = EngineConfig::utf8();
    config.max_partial_matches = NonZeroUsize::new(limit);
    Engine::new(config)
}

fn is_limit(error: &EngineError, expected: usize) -> bool {
    matches!(error, EngineError::PartialMatchLimit { limit } if *limit == expected)
}

fn assert_consistent(engine: &Engine) {
    engine.rete().debug_assert_consistency();
    #[cfg(debug_assertions)]
    engine.debug_assert_consistency();
}

/// The engine holds no partial match, refuses to match or run, and still
/// answers questions about its facts and constructs.
#[track_caller]
fn assert_stopped(engine: &mut Engine, limit: usize) {
    assert_consistent(engine);
    assert_eq!(engine.agenda_len(), 0);
    let facts: Vec<FactHandle> = engine.facts().unwrap().map(|(fact, _)| fact).collect();
    assert_eq!(facts.len(), engine.fact_count());
    let rules = engine.rules().len();

    assert!(is_limit(
        &engine.assert_ordered("other", ()).unwrap_err(),
        limit
    ));
    if let Some(&fact) = facts.first() {
        assert!(is_limit(&engine.retract(fact).unwrap_err(), limit));
    }
    assert!(is_limit(
        &engine.run(RunLimit::Unlimited).unwrap_err(),
        limit
    ));
    assert!(is_limit(
        &engine.continue_run(RunLimit::Count(1)).unwrap_err(),
        limit
    ));
    assert!(is_limit(&engine.step().unwrap_err(), limit));
    for source in ["(defrule new =>)", "(assert (other))", "(deffacts new)"] {
        let errors = engine.load_str(source).unwrap_err();
        assert!(
            matches!(&errors[..], [LoadError::Engine(error)] if is_limit(error, limit)),
            "{errors:?}"
        );
    }
    for effect in ["(assert (other))", "(retract *)", "(run)"] {
        let error = engine.eval_str(effect).unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("limit of {limit} partial matches")),
            "{effect}: {error}"
        );
    }

    assert_eq!(engine.fact_count(), facts.len());
    assert_eq!(engine.rules().len(), rules);
    assert_consistent(engine);
}

#[test]
fn there_is_no_limit_by_default() {
    assert_eq!(EngineConfig::default().max_partial_matches, None);
    let mut engine = Engine::with_rules(
        "(deffacts d (seq 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15))
         (defrule r (seq $?a $?b $?c $?d) => (halt))",
    )
    .unwrap();
    assert_eq!(engine.max_partial_matches(), None);
    assert_eq!(engine.agenda_len(), 969);
    engine.run(RunLimit::Unlimited).unwrap();
}

#[test]
fn an_assertion_stops_at_the_limit() {
    let mut engine = limited(6);
    engine
        .load_str("(defrule pair (a ?x) (b ?y) => (printout t ?x ?y crlf))")
        .unwrap();
    engine.reset().unwrap();
    engine.assert_ordered("a", 1_i64).unwrap();
    engine.assert_ordered("a", 2_i64).unwrap();
    // Two tokens for (a), and for each a token and an activation: exactly 6.
    engine.assert_ordered("b", 1_i64).unwrap();
    assert_eq!(engine.rete().partial_matches(), 6);
    assert_consistent(&engine);

    let error = engine.assert_ordered("b", 2_i64).unwrap_err();
    assert!(is_limit(&error, 6));
    assert_eq!(
        error.to_string(),
        "the limit of 6 partial matches was exceeded; reset or clear the engine to use it again"
    );
    // The fact that led there stays in working memory.
    assert_eq!(engine.find_facts("b").unwrap().len(), 2);
    assert_stopped(&mut engine, 6);

    engine.reset().unwrap();
    assert_eq!(engine.fact_count(), 0);
    engine.assert_ordered("a", 1_i64).unwrap();
    engine.assert_ordered("b", 2_i64).unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.rules_fired, 1);
    assert_eq!(engine.get_output("t"), Some("12\n"));
    assert_consistent(&engine);
}

#[test]
fn splits_stop_at_the_limit_before_they_fill_memory() {
    // 32 fields among 8 captures split in 15,380,937 ways.
    let fields = "a ".repeat(32);
    let ordered = format!("(assert (seq {fields}))");
    let template = format!("(assert (list (left {fields}) (right a)))");
    for (pattern, fact) in [
        ("(seq $?a $?b $?c $?d $?e $?f $?g $?h)", &ordered),
        ("(seq $? $? $? $? $? $? $? $?)", &ordered),
        (
            "(list (right $? $?) (left $?a $? $? $? $? $? $? $?h))",
            &template,
        ),
        ("(go) (seq $? $? $? $? $? $? $? $?)", &ordered),
    ] {
        let mut engine = limited(10_000);
        engine
            .load_str("(deftemplate list (multislot left) (multislot right))")
            .unwrap();
        engine.load_str("(assert (go))").unwrap();
        let rule = format!("(defrule split {pattern} => (assert (hit)))");

        // A fact that arrives after the rule.
        engine.load_str(&rule).unwrap();
        let errors = engine.load_str(fact).unwrap_err();
        assert!(
            matches!(&errors[..], [LoadError::Engine(error)] if is_limit(error, 10_000)),
            "{pattern}: {errors:?}"
        );
        assert_stopped(&mut engine, 10_000);

        // A partial match that arrives after the fact, and a reset.
        engine
            .load_str("(assert (go))")
            .expect_err("the engine is stopped");
        engine.clear();
        engine
            .load_str("(deftemplate list (multislot left) (multislot right))")
            .unwrap();
        engine
            .load_str(&format!(
                "(deffacts d {} (go))",
                fact.strip_prefix("(assert ")
                    .unwrap()
                    .strip_suffix(')')
                    .unwrap()
            ))
            .unwrap();
        engine.load_str(&rule).unwrap();
        assert!(is_limit(&engine.reset().unwrap_err(), 10_000), "{pattern}");
        assert_stopped(&mut engine, 10_000);
    }
}

#[test]
fn matches_within_the_limit_are_those_of_an_engine_without_one() {
    let source = "(deffacts d (seq a b c))
        (defrule r (seq $?x $?y $?z) => (printout t ?x ?y ?z crlf))";
    let run = |engine: &mut Engine| {
        engine.load_str(source).unwrap();
        engine.reset().unwrap();
        engine.run(RunLimit::Unlimited).unwrap();
        engine.get_output("t").unwrap().to_owned()
    };
    // Ten splits, each a token and an activation.
    let expected = run(&mut Engine::new(EngineConfig::utf8()));
    assert_eq!(expected.lines().count(), 10);
    assert_eq!(run(&mut limited(20)), expected);
    let mut engine = limited(19);
    engine.load_str(source).unwrap();
    assert!(is_limit(&engine.reset().unwrap_err(), 19));
}

#[test]
fn a_rule_that_exceeds_the_limit_is_not_defined() {
    let mut engine = limited(8);
    engine
        .load_str(
            "(deffacts d (a 1) (a 2) (a 3) (b 1) (b 2) (b 3))
             (defrule small (a 1) => (printout t small crlf))",
        )
        .unwrap();
    engine.reset().unwrap();
    let errors = engine
        .load_str(
            "(defrule harmless (b 1) =>)
             (defrule cross (or (a 1) (a ?)) (b ?) =>)
             (defrule later (a 2) =>)",
        )
        .unwrap_err();
    assert!(
        matches!(
            &errors[..],
            [LoadError::PartialMatchLimit { rule, limit: 8, line: 2, .. }] if rule == "cross"
        ),
        "{errors:?}"
    );
    assert_eq!(
        engine.rules().iter().map(|rule| rule.0).collect::<Vec<_>>(),
        ["small", "harmless"]
    );
    assert_stopped(&mut engine, 8);

    engine.reset().unwrap();
    assert_eq!(engine.agenda_len(), 2);
    assert_consistent(&engine);

    // A rule goes as soon as its replacement is ready to be matched.
    engine
        .load_str("(defrule small (a ?) (b ?) =>)")
        .unwrap_err();
    assert_eq!(engine.rules().len(), 1);
    assert_stopped(&mut engine, 8);
}

#[test]
fn a_load_that_exceeds_the_limit_names_it_first() {
    // An expression that exceeds the limit also makes its construct fail, which
    // is the second error.
    let expected = "the limit of 12 partial matches was exceeded";
    for (form, reported) in [
        ("(assert (b 1) (b 2) (b 3) (b 4))", 1),
        ("(assert (z (boom)))", 2),
        ("(defglobal ?*g* = (boom))", 2),
        ("(defrule s (declare (salience (boom))) (zz) =>)", 2),
        ("(deftemplate q (slot v (default (boom))))", 2),
        ("(defrule c2 (a ?) (a ?) (a ?) =>)", 1),
    ] {
        for (before, errors_before) in [("", 0), ("(defrule bad => (nofn)) ", 1)] {
            let mut engine = limited(12);
            engine
                .load_str(
                    "(defrule cross (a ?x) (b ?y) =>)
                     (deffunction boom () (assert (b 1) (b 2) (b 3) (b 4)) 5)
                     (assert (a 1) (a 2) (a 3))",
                )
                .unwrap();
            let source = format!("{before}{form} (defrule never =>)");
            let errors = engine.load_str(&source).unwrap_err();
            assert_eq!(errors.len(), errors_before + reported, "{form}: {errors:?}");
            match &errors[0] {
                LoadError::PartialMatchLimit {
                    rule, limit: 12, ..
                } => assert_eq!(rule, "c2"),
                LoadError::Engine(error) => assert!(is_limit(error, 12), "{form}: {errors:?}"),
                _ => panic!("{form}: {errors:?}"),
            }
            // The others still say what failed.
            if errors_before == 1 {
                assert!(errors[1].to_string().contains("nofn"), "{errors:?}");
            }
            if reported == 2 {
                let last = errors.last().unwrap();
                assert!(!matches!(last, LoadError::Engine(_)), "{errors:?}");
                assert!(last.to_string().contains(expected), "{errors:?}");
            }
            assert_eq!(engine.rules().len(), 1, "{form}");
            assert_stopped(&mut engine, 12);
            engine.reset().unwrap();
        }
    }
}

/// A `not` or `exists` lists every fact that matches a partial match, which
/// takes as much memory as a join of the two.
#[test]
fn facts_that_block_or_support_a_match_count() {
    let engine = |conditions: &str, order: [&str; 2], limit| {
        let mut engine = limited(limit);
        let source = format!("(defrule r {conditions} => (printout t fired crlf))");
        engine.load_str(&source).unwrap();
        engine.reset().unwrap();
        let mut result = Ok(());
        for relation in order {
            for number in 0..10_i64 {
                result = result.and_then(|()| {
                    let asserted = engine.assert_ordered(relation, number);
                    assert_consistent(&engine);
                    asserted.map(drop)
                });
            }
        }
        (engine, result)
    };
    for (conditions, needed) in [
        // Ten tokens with ten facts each.
        ("(a ?) (not (b ?))", 110),
        // Each token also has a pass-through token and an activation.
        ("(a ?) (exists (b ?))", 130),
        // All ten facts match the empty prefix, which is no token to count.
        ("(not (b ?)) (a ?)", 10),
        ("(exists (b ?)) (a ?)", 31),
    ] {
        for order in [["a", "b"], ["b", "a"]] {
            // A fact is listed before the pass-through that it retracts goes.
            let enough = needed + 22;
            let (mut limited, result) = engine(conditions, order, enough);
            result.unwrap_or_else(|error| panic!("{conditions}: {error}"));
            assert_eq!(limited.rete().partial_matches(), needed, "{conditions}");

            let (mut stopped, result) = engine(conditions, order, needed - 1);
            assert!(is_limit(&result.unwrap_err(), needed - 1), "{conditions}");
            assert_stopped(&mut stopped, needed - 1);

            // Room comes back with a reset, with retractions and with the rule.
            limited.reset().unwrap();
            assert_consistent(&limited);
            limited
                .load_str("(assert (b 1) (b 2) (a 1) (a 2))")
                .unwrap();
            let facts: Vec<_> = limited.facts().unwrap().map(|(fact, _)| fact).collect();
            for fact in facts {
                limited.retract(fact).unwrap();
                assert_consistent(&limited);
            }
            let left = usize::from(conditions.starts_with("(not"));
            assert_eq!(limited.rete().partial_matches(), left, "{conditions}");
            limited.load_str("(assert (a 1) (b 1) (b 2))").unwrap();
            limited.eval_str("(undefrule r)").unwrap();
            assert_eq!(limited.rete().partial_matches(), 0, "{conditions}");
            assert_consistent(&limited);
        }
    }
}

/// A group lists the partial matches that reach it, also while it lets none of them
/// through, and the matches of its conditions. Rules can share all that leads to a
/// group and still have a group each.
#[test]
fn what_groups_list_counts_for_each_group() {
    const RULES: usize = 3;
    let numbers = |relation: &str, count: usize| {
        let facts = (0..count).map(|number| format!("({relation} {number})"));
        format!("(assert {})", facts.collect::<String>())
    };
    let waiting = [numbers("a", 10)];
    let blocked = [numbers("a", 1), numbers("b", 2), numbers("c", 5)];
    for (conditions, facts, shared, each) in [
        // Nothing supports the ten matches.
        ("(a ?x) (exists (b ?x) (c# ?x))", &waiting[..], 10, 10),
        // Nothing blocks them, but the test CE does not let them pass.
        (
            "(a ?x) (not (and (b ?x) (c# ?x))) (test (> ?x #00))",
            &waiting,
            10,
            10,
        ),
        // The rules share the subnetwork with its 2 + 10 matches, and each group
        // has 10 results for one partial match.
        (
            "(a ?x) (not (and (b ?) (c ?))) (test (> ?x #00))",
            &blocked,
            13,
            11,
        ),
    ] {
        let rules: Vec<_> = (1..=RULES)
            .map(|number| {
                let conditions = conditions.replace('#', &number.to_string());
                format!("(defrule r{number} {conditions} =>)")
            })
            .collect();
        let first: Vec<_> = rules.iter().chain(facts).cloned().collect();
        let late: Vec<_> = facts.iter().chain(&rules).cloned().collect();
        let needed = shared + RULES * each;
        for changes in [first, late] {
            let run = |limit| {
                let mut engine = limited(limit);
                let mut result = Ok(());
                for change in &changes {
                    result = result.and_then(|()| engine.load_str(change).map(drop));
                    assert_consistent(&engine);
                }
                (engine, result)
            };
            let (mut stopped, result) = run(needed - 1);
            let errors = result.unwrap_err();
            assert!(
                errors[0].to_string().contains("partial matches"),
                "{conditions}: {errors:?}"
            );
            assert_stopped(&mut stopped, needed - 1);
            stopped.reset().unwrap();
            assert_eq!(stopped.rete().partial_matches(), 0, "{conditions}");

            let (mut engine, result) = run(needed);
            result.unwrap_or_else(|errors| panic!("{conditions}: {errors:?}"));
            assert_eq!(engine.rete().partial_matches(), needed, "{conditions}");
            engine.eval_str("(undefrule r2)").unwrap();
            assert_consistent(&engine);
            assert_eq!(
                engine.rete().partial_matches(),
                needed - each,
                "{conditions}"
            );
            let facts: Vec<_> = engine.facts().unwrap().map(|(fact, _)| fact).collect();
            for fact in facts {
                engine.retract(fact).unwrap();
                assert_consistent(&engine);
            }
            assert_eq!(engine.rete().partial_matches(), 0, "{conditions}");
        }
    }
}

/// If a fact matches two conditions of a rule, the match of the first one has to know when
/// other rules got it. That takes one entry, for any number of them.
#[test]
fn the_time_of_a_repeated_match_counts_once_for_all_rules() {
    const RULES: usize = 20;
    let engine = |limit| {
        let mut engine = limited(limit);
        for rule in 0..RULES {
            let source = format!("(defrule r{rule} (a ?) (b ?) (c {rule}) =>)");
            engine.load_str(&source).unwrap();
        }
        engine
            .load_str("(defrule twice (a ?) (b ?) (b ?) =>)")
            .unwrap();
        let result = engine.load_str("(assert (a 1) (b 1))").map(drop);
        assert_consistent(&engine);
        (engine, result)
    };
    // The matches of one, two and three conditions, an activation and the entry.
    engine(4).1.unwrap_err();
    let (mut engine, result) = engine(5);
    result.unwrap();
    assert_eq!(engine.rete().partial_matches(), 5);
    for (rule, left) in [("twice", 3), ("r19", 3), ("*", 0)] {
        engine.eval_str(&format!("(undefrule {rule})")).unwrap();
        assert_consistent(&engine);
        assert_eq!(engine.rete().partial_matches(), left, "{rule}");
    }
}

/// Groups that read no variable, so that one result can hold every match. The
/// test CEs keep a match back until a global changes, or for good.
const HELD_RULES: &str = "
    (defglobal ?*open* = 1)
    (defrule none (a ?x) (not (and (b ?) (c))) =>)
    (defrule none-now (a ?x) (not (and (b ?) (c))) (test (> ?*open* 0)) =>)
    (defrule none-ever (a ?x) (not (and (b ?) (c))) (test (> ?x 2)) =>)
    (defrule some (a ?x) (exists (b ?) (c)) =>)
    (defrule some-now (a ?x) (exists (b ?) (c)) (test (> ?*open* 0)) =>)
    (defrule some-ever (a ?x) (exists (b ?) (c)) (test (> ?x 2)) =>)";

/// Matches go from the oldest result to the next one, are held by a younger one
/// because a test CE has failed for the others, or go together with results.
const HELD_CHANGES: &[&str] = &[
    "+(c)",
    "+(a 1)",
    "+(b 1)",
    "+(a 2)",
    "+(a 3)",
    "+(b 2)",
    "!(bind ?*open* 0)",
    "+(a 4)",
    "+(b 3)",
    "-(b 1)",
    "+(a 5)",
    "!(bind ?*open* 1)",
    "+(b 4)",
    "-(b 2)",
    "-(a 3)",
    "+(b 1)",
    "-(b 3)",
    "-(b 4)",
    "-(b 1)",
    "+(b 2)",
    "!(undefrule some-now)",
    "+(b 3)",
    "-(a 1)",
    "-(c)",
    "+(c)",
    "-(a 5)",
];

/// A group lists the matches that each result holds. A match counts once there,
/// whether a result holds it or not and however often it goes to another result.
#[test]
fn matches_that_results_hand_over_count_once() {
    let relation = |engine: &Engine, name: &str| engine.find_facts(name).unwrap().len();
    let play = |limit| {
        let mut unlimited = Subject::new(Engine::new(EngineConfig::utf8()));
        unlimited.start(HELD_RULES).unwrap();
        let mut subject = Subject::new(limited(limit));
        let mut most = 0;
        subject.start(HELD_RULES)?;
        for change in HELD_CHANGES {
            unlimited.apply(change).unwrap();
            subject.apply(change)?;
            assert_consistent(&subject.engine);
            let engine = &unlimited.engine;
            let [matches, b, c] = ["a", "b", "c"].map(|it| relation(engine, it));
            // The conditions of a group go on from each match, so each has results
            // of its own, which concern all matches.
            let listed = engine.rules().len() * (matches + matches * b * c);
            // Without a limit, only tokens and activations count.
            let expected = engine.rete().partial_matches() + listed;
            assert_eq!(
                subject.engine.rete().partial_matches(),
                expected,
                "{change}"
            );
            most = most.max(expected);
        }
        Ok::<_, String>(most)
    };
    let needed = play(1000).unwrap();
    assert_eq!(play(needed), Ok(needed));
    assert!(play(needed - 1).unwrap_err().contains("partial matches"));
}

/// A `not` or `exists` that starts a rule is matched last in a reset, but a
/// fact that an initializer asserts before then reaches it at once.
#[test]
fn facts_listed_before_a_reset_matches_every_rule_count_once() {
    let mut engine = limited(20);
    engine
        .load_str(
            "(deffunction early () (assert (a 1) (a 2) (a 3)) 1)
             (defglobal ?*g* = 0)
             (defrule blocked (not (a ?)) =>)
             (defrule supported (exists (a ?)) =>)
             (defglobal ?*g* = (early))",
        )
        .unwrap();
    for _ in 0..2 {
        engine.reset().unwrap();
        assert_eq!(engine.fact_count(), 3);
        // Three blockers, three supports, and the match of `supported`.
        assert_eq!(engine.rete().partial_matches(), 8);
        assert_consistent(&engine);
    }
    let facts = engine.find_facts("a").unwrap();
    let facts: Vec<_> = facts.into_iter().map(|(fact, _)| fact).collect();
    for fact in facts {
        engine.retract(fact).unwrap();
    }
    // The match of `blocked`.
    assert_eq!(engine.rete().partial_matches(), 2);
    assert_consistent(&engine);
}

#[test]
fn a_retraction_stops_at_the_limit() {
    for conditions in [
        "(not (stop)) (a ?) (b ?)",
        "(not (and (stop) (stop))) (a ?) (b ?)",
        "(a ?) (not (stop)) (b ?)",
        "(a ?) (not (and (stop) (stop))) (b ?)",
    ] {
        let mut engine = limited(20);
        engine
            .load_str(&format!("(defrule r {conditions} =>)"))
            .unwrap();
        engine.reset().unwrap();
        let stop = engine.assert_ordered("stop", ()).unwrap();
        for number in 0..3_i64 {
            engine.assert_ordered("a", number).unwrap();
            engine.assert_ordered("b", number).unwrap();
        }
        assert_eq!(engine.agenda_len(), 0);
        let facts = engine.fact_count();
        assert!(
            is_limit(&engine.retract(stop).unwrap_err(), 20),
            "{conditions}"
        );
        assert_eq!(engine.fact_count(), facts - 1);
        assert_stopped(&mut engine, 20);
        engine.reset().unwrap();
        assert_consistent(&engine);
    }
}

#[test]
fn an_action_that_exceeds_the_limit_stops_the_run() {
    let directory = tempfile::tempdir().unwrap();
    let path = |name: &str| {
        let path = directory.path().join(name);
        path.to_str().unwrap().replace('\\', "/")
    };
    std::fs::write(path("facts"), "(b 1) (b 2) (b 3)").unwrap();
    std::fs::write(path("rule"), "(defrule loaded (a ?) (a ?) =>)").unwrap();
    for action in [
        "(assert (b 1) (b 2) (b 3))".to_owned(),
        "(loop-for-count (?n 1 3) (assert (b ?n)))".to_owned(),
        "(retract ?stop)".to_owned(),
        "(retract *)".to_owned(),
        "(modify ?item (value 2))".to_owned(),
        "(reset)".to_owned(),
        "(build \"(defrule built (a ?) (a ?) =>)\")".to_owned(),
        "(eval \"(assert (b 1) (b 2) (b 3))\")".to_owned(),
        format!("(load-facts \"{}\")", path("facts")),
        format!("(load \"{}\")", path("rule")),
    ] {
        let mut engine = limited(13);
        engine
            .load_str(&format!(
                "(deftemplate item (slot value))
                 (deffacts d (stop) (a 1) (a 2) (a 3) (item (value 1)))
                 (defrule pairs (a ?) (b ?) =>)
                 (defrule unblocked (a ?) (not (stop)) (a ?) =>)
                 (defrule changed (item (value 2)) (a ?) (a ?) =>)
                 (defrule act
                     (declare (salience 10))
                     ?stop <- (stop)
                     ?item <- (item)
                     (go)
                     =>
                     (printout t before crlf)
                     {action}
                     (printout t after crlf))"
            ))
            .unwrap();
        engine
            .reset()
            .unwrap_or_else(|error| panic!("{action}: {error}"));
        if action == "(reset)" {
            engine
                .load_str("(deffacts more (b 1) (b 2) (b 3))")
                .unwrap();
        }
        engine.assert_ordered("go", ()).unwrap();

        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.halt_reason, HaltReason::ActionError, "{action}");
        assert_eq!(result.rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("before\n"), "{action}");
        assert!(
            matches!(
                engine.action_diagnostics(),
                [ActionError::Evaluator(EvalError::PartialMatchLimit {
                    limit: 13,
                    ..
                })]
            ),
            "{action}: {:?}",
            engine.action_diagnostics()
        );
        assert_stopped(&mut engine, 13);
        engine.clear();
        engine.load_str("(defrule fresh =>)").unwrap();
        engine.reset().unwrap();
        assert_eq!(engine.agenda_len(), 1);
    }
}

#[test]
fn a_reset_that_exceeds_the_limit_leaves_the_engine_stopped() {
    for source in [
        // Deffacts, their initializers and those of globals.
        "(defrule r (a ?) =>) (deffacts d (a 1) (a 2) (a 3))",
        "(defrule r (a ?) =>) (deffacts d (b (progn (assert (a 1) (a 2) (a 3)) 1)))",
        "(defrule r (a ?) =>) (deffunction f () (assert (a 1) (a 2) (a 3)) 1)
         (defglobal ?*g* = (if ?*on* then (f) else 0))",
        "(defrule r (test (= 1 1)) (a ?) =>) (deffacts d (a 1) (a 2) (a 3))",
        "(defrule r (exists (a ?x)) (a ?) =>) (deffacts d (a 1) (a 2) (a 3))",
    ] {
        let mut engine = limited(5);
        engine.load_str("(defglobal ?*on* = FALSE)").unwrap();
        engine.load_str(source).unwrap();
        engine.load_str("(defglobal ?*on* = TRUE)").unwrap();
        for _ in 0..2 {
            assert!(is_limit(&engine.reset().unwrap_err(), 5), "{source}");
            assert_stopped(&mut engine, 5);
        }
        engine
            .eval_str("(reset)")
            .expect_err("a source reset reports the limit too");
        assert_stopped(&mut engine, 5);
        engine.eval_str("(clear)").unwrap();
        engine.assert_ordered("a", 1_i64).unwrap();
        assert_consistent(&engine);
    }
}

#[test]
fn constructs_can_be_removed_before_a_reset() {
    let mut engine = limited(6);
    engine
        .load_str(
            "(deffacts d (a 1) (a 2) (a 3))
             (defrule cross (a ?) (a ?) =>)
             (defrule single (a 1) =>)",
        )
        .unwrap();
    engine.reset().unwrap_err();
    engine.eval_str("(undefrule cross)").unwrap();
    assert_consistent(&engine);
    engine.reset().unwrap();
    assert_eq!(engine.agenda_len(), 1);
    assert_consistent(&engine);
}

/// Every kind of node.
const RULES: &str = "
    (defmodule MAIN (export ?ALL))
    (deftemplate list (multislot items) (slot tag))
    (defglobal ?*calls* = 0)
    (deffunction called (?n) (bind ?*calls* (+ ?*calls* 1)) (> ?n 0))
    (defrule split (seq $?a $?b $?c) =>)
    (defrule split-join (a ?x) (seq $? ?x $?) (seq $? $?) =>)
    (defrule split-not (seq $? ?x $?) (not (seq $? ?x $? ?x $?)) =>)
    (defrule split-exists (a ?x) (exists (list (items $? ?x $?) (tag ?))) =>)
    (defrule slots (list (items $?a $?b) (tag ?t)) (a ?t) =>)
    (defrule ncc (a ?x) (not (and (b ?x) (seq $? ?x $?))) (b ?) =>)
    (defrule nested (a ?x) (not (and (b ?y) (not (c ?x ?y)))) =>)
    (defrule all (forall (a ?x) (b ?x)) (a ?) =>)
    (defrule pair (exists (and (a ?x) (b ?x))) (b ?) =>)
    (defrule test (a ?x) (test (called ?x)) (b ?y) =>)
    (defrule either (or (a 1) (b 2) (not (c 1 1))) (a ?) =>)
    (defrule walk (a ?x) (seq $? ?y&:(called ?y) $?) =>)
    (defrule walk-not (a ?x) (not (list (items $? ?y&:(called ?y) $?) (tag ?x))) =>)
    (defrule search-not (a ?x) (not (b ?y&:(> ?y ?x))) =>)
    (defrule search-exists (a ?x) (exists (b ?y) (test (called ?y))) =>)
    (defrule search-first (not (seq $? ?y&:(> ?y 5) $?)) =>)
    (defrule empty =>)
    (defmodule OTHER (import MAIN ?ALL))
    (defrule OTHER::focus (declare (auto-focus TRUE)) (a ?) (b ?) =>)";

/// Every kind of change: a fact to assert or retract, a rule, and a run.
const CHANGES: &[&str] = &[
    "+(a 1)",
    "+(seq 1 2)",
    "+(b 1)",
    "+(list (items 1 2 3) (tag 1))",
    "+(c 1 1)",
    "(defrule late (a ?x) (seq $?p ?x $?q) (not (c ?x ?)) (b ?) =>)
     (defrule late-ncc (a ?x) (not (and (b ?x) (seq $? $?))) =>)",
    "+(b 2)",
    "-(b 1)",
    "+(seq 1 2 1)",
    "+(a 2)",
    "-(seq 1 2)",
    "-(c 1 1)",
    "run",
    "+(b 1)",
    "-(a 1)",
];

/// Rules that share joins of every kind under other names of variables, with other
/// fields bound and with other conditions behind them.
const SHARING_RULES: &str = "
    (defglobal ?*calls* = 0)
    (deffunction called (?n) (bind ?*calls* (+ ?*calls* 1)) (> ?n 0))
    (defrule join (a ?x ?) (b ?x) =>)
    (defrule join-other (a ?p ?q) (b ?p) (test (called ?q)) =>)
    (defrule join-more (a ? ?q) (b ?r) (test (called ?r)) (c ?q) =>)
    (defrule join-again (a ? ?z) (b ?n) (test (called ?n)) =>)
    (defrule not (a ?x ?) (not (b ?x)) =>)
    (defrule not-more (a ?y ?z) (not (b ?y)) (c ?z) =>)
    (defrule not-search (a ?x ?) (not (b ?y&:(called (+ ?x ?y)))) (c ?) =>)
    (defrule not-search-more (a ?p ?) (not (b ?q&:(called (+ ?p ?q)))) =>)
    (defrule exists (a ?x ?) (exists (b ?x)) =>)
    (defrule exists-more (a ?p ?q) (exists (b ?p)) (c ?q) =>)
    (defrule group (a ?x ?) (not (and (b ?x) (c ?y))) =>)
    (defrule group-more (a ?p ?q) (not (and (b ?p) (c ?r))) (b ?q) =>)
    (defrule group-tested (a ?x ?) (not (and (b ?x) (c ?y))) (test (called ?x)) =>)
    (defrule group-any (a ?x ?) (not (and (b ?y) (c ?y))) =>)
    (defrule group-any-more (a ? ?z) (not (and (b ?m) (c ?m))) (c ?z) =>)
    (defrule some (a ?x ?) (exists (b ?x) (c ?y)) =>)
    (defrule some-more (a ?p ?) (exists (b ?p) (c ?q)) (b ?) =>)
    (defrule some-tested (a ?p ?q) (exists (b ?p) (c ?)) (test (called ?q)) =>)
    (defrule nested (a ?x ?) (not (and (exists (b ?x) (c ?y)) (d ?x))) =>)
    (defrule nested-more (a ?p ?) (not (and (exists (b ?p) (c ?q)) (d ?p))) (b ?) =>)
    (defrule leading (not (and (b ?x) (d ?x))) (a ? ?) =>)
    (defrule leading-more (not (and (b ?y) (d ?y))) (c ?) =>)
    (defrule splits (a ?x ?) (seq $?p ?x $?q) =>)
    (defrule splits-more (a ?k ?) (seq $? ?k $?z) (not (d ?k)) =>)
    (defrule walk (a ?x ?) (seq $? ?y&:(called ?y) $?) =>)
    (defrule walk-more (a ?p ?) (seq $?s ?q&:(called ?q) $?) (c ?q) =>)
    (defrule places (a ? ?) (seq ?p $?) =>)
    (defrule places-more (a ? ?) (seq ?p&:(called ?p) $? ?) =>)
    (defrule address ?f <- (a ? ?) (b ?) =>)";

/// Changes for [`SHARING_RULES`], with rules that share what older ones have
/// matched, bind more of it or go on behind it, and rules that leave shared joins.
const SHARING_CHANGES: &[&str] = &[
    "+(a 1 2)",
    "+(c 2)",
    "+(b 1)",
    "+(seq 1 2 1)",
    "+(d 1)",
    "(defrule late-join (a ?x ?y) (b ?x) (c ?y) =>)
     (defrule late-address ?f <- (a ?x ?y) (b ?x) (b ?z&:(neq ?f ?z)) =>)",
    "+(a 2 1)",
    "(defrule late-quantified (a ?x ?y) (not (b ?x)) (not (c ?y)) =>)
     (defrule late-group (a ?x ?y) (not (and (b ?x) (c ?z))) (not (d ?y)) =>)
     (defrule late-some (a ?x ?y) (exists (b ?x) (c ?z)) (exists (d ?)) =>)",
    "+(b 2)",
    "(defrule late-inner (a ?x ?y) (not (and (b ?x) (c ?y) (d ?))) =>)
     (defrule late-first (not (and (b ?x) (d ?x))) (not (and (b ?x) (c ?x))) =>)",
    "-(b 1)",
    "(defrule late-splits (seq $?l ?m $?r) (or (a ?m ?) (b ?m) (not (d ?m))) =>)
     (defrule late-walk (a ?x ?y) (seq $? ?z&:(called ?z) $?r) (not (seq $? ?y $?)) =>)",
    "(defrule late-places (a ?x ?) (exists (seq $? ?z) (test (called ?z))) (b ?x) =>)
     (defrule late-places-more (a ?x ?)
       (not (and (seq ?z&:(called ?z) ? $?) (test (> ?z ?x)))) (c ?) =>)",
    "run",
    "+(c 1)",
    "!(undefrule group)",
    "!(undefrule late-join)",
    "+(b 1)",
    "-(c 2)",
    "(defrule group (a ?x ?) (not (and (b ?x) (c ?y))) (d ?x) =>)",
    "-(d 1)",
    "-(a 1 2)",
    "+(a 1 1)",
    "!(undefrule some)",
    "-(seq 1 2 1)",
    "run",
];

/// An engine and the facts it was given, by their text.
struct Subject {
    engine: Engine,
    facts: HashMap<&'static str, FactHandle>,
}

impl Subject {
    fn new(engine: Engine) -> Self {
        let facts = HashMap::new();
        Self { engine, facts }
    }

    fn load(&mut self, source: &str) -> Result<Vec<FactHandle>, String> {
        let loaded = self.engine.load_str(source);
        let error = |errors: Vec<LoadError>| errors[0].to_string();
        loaded.map(|it| it.asserted_facts).map_err(error)
    }

    fn start(&mut self, rules: &str) -> Result<(), String> {
        self.load(rules)?;
        self.engine.reset().map_err(|error| error.to_string())
    }

    fn apply(&mut self, change: &'static str) -> Result<(), String> {
        match change.split_at(1) {
            ("+", fact) => {
                let asserted = self.load(&format!("(assert {fact})"))?;
                self.facts.insert(fact, asserted[0]);
                Ok(())
            }
            ("-", fact) => {
                let retracted = self.engine.retract(self.facts[fact]);
                retracted.map_err(|error| error.to_string())
            }
            ("!", command) => {
                let done = self.engine.eval_str(command);
                done.map(drop).map_err(|error| error.to_string())
            }
            _ if change == "run" => {
                let ran = self.engine.run(RunLimit::Count(3));
                ran.map(drop).map_err(|error| error.to_string())
            }
            _ => self.load(change).map(drop),
        }
    }
}

/// Exercise rules and changes to them and to the facts with each limit up to one
/// that suffices. Wherever the limit falls, the engine must agree with one without
/// a limit until then, stop cleanly there and work again after a reset. Returns
/// how many limits were too low, and which changes reached one.
fn sweep_limits(rules: &str, changes: &[&'static str]) -> (usize, HashSet<usize>) {
    let agenda = |engine: &Engine| {
        let agenda = &engine.rete().agenda;
        agenda
            .iter_ordered()
            .map(|activation| engine.rule_name(activation.rule).unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    let mut stopped = 0;
    let mut stopped_at = HashSet::new();
    for limit in 1.. {
        let mut reference = Subject::new(Engine::new(EngineConfig::utf8()));
        reference.start(rules).unwrap();
        let mut subject = Subject::new(limited(limit));
        let mut result = subject.start(rules);
        for (index, change) in changes.iter().enumerate() {
            if result.is_err() {
                break;
            }
            result = subject.apply(change);
            assert_consistent(&subject.engine);
            if result.is_err() {
                stopped_at.insert(index);
                break;
            }
            reference.apply(change).unwrap();
            assert_eq!(
                agenda(&subject.engine),
                agenda(&reference.engine),
                "{limit}: {change}"
            );
            assert!(subject.engine.rete().partial_matches() <= limit);
        }
        let Err(message) = result else { break };
        assert!(message.contains("partial matches"), "{message}");
        stopped += 1;
        assert_stopped(&mut subject.engine, limit);

        // The facts are gone, so the rules that are left need less.
        let mut engine = subject.engine;
        if engine.reset().is_ok() {
            assert_consistent(&engine);
            let mut again = Engine::new(EngineConfig::utf8());
            again.load_str(rules).unwrap();
            again.reset().unwrap();
            if engine.rules() == again.rules() {
                assert_eq!(agenda(&engine), agenda(&again), "{limit}");
            }
        } else {
            assert_stopped(&mut engine, limit);
        }
    }
    (stopped, stopped_at)
}

#[test]
fn every_limit_stops_cleanly_or_changes_nothing() {
    let (stopped, stopped_at) = sweep_limits(RULES, CHANGES);
    assert!(stopped > 100, "the changes need a limit of only {stopped}");
    assert!(
        stopped_at.len() >= 5,
        "only the changes {stopped_at:?} reach a limit"
    );
}

#[test]
fn every_limit_stops_cleanly_where_rules_share_joins() {
    let (stopped, stopped_at) = sweep_limits(SHARING_RULES, SHARING_CHANGES);
    assert!(stopped > 100, "the changes need a limit of only {stopped}");
    assert!(
        stopped_at.len() >= 8,
        "only the changes {stopped_at:?} reach a limit"
    );
}

#[test]
fn every_limit_stops_cleanly_where_results_hand_over_matches() {
    let (stopped, stopped_at) = sweep_limits(HELD_RULES, HELD_CHANGES);
    assert!(stopped > 60, "the changes need a limit of only {stopped}");
    assert!(
        stopped_at.len() >= 5,
        "only the changes {stopped_at:?} reach a limit"
    );
}

/// The same rules, added one by one over the facts.
#[test]
fn every_limit_stops_cleanly_where_rules_come_late() {
    let (functions, rules) = SHARING_RULES.split_at(SHARING_RULES.find("(defrule").unwrap());
    let mut changes = vec!["+(a 1 2)", "+(c 2)", "+(b 1)", "+(seq 1 2 1)"];
    changes.extend(["+(a 2 1)", "+(d 1)", "+(b 2)"]);
    let first_rule = changes.len();
    changes.extend(rules.lines().map(str::trim));
    let last_rule = changes.len();
    changes.extend(["-(b 1)", "+(c 1)", "-(c 2)", "-(d 1)", "-(a 1 2)", "run"]);
    let (stopped, stopped_at) = sweep_limits(functions, &changes);
    assert!(stopped > 100, "the changes need a limit of only {stopped}");
    let late = stopped_at
        .iter()
        .filter(|&&it| it >= first_rule && it < last_rule);
    let late = late.count();
    assert!(late > 15, "only {late} rules reach a limit");
}

/// A pattern with a call keeps the splits of a fact, also while nothing joins
/// them, and it stops looking for more at the limit.
#[test]
fn the_splits_that_a_pattern_keeps_count() {
    let mut engine = limited(100);
    engine
        .load_str(
            "(deffunction any (?x) TRUE)
             (defrule r (never) (seq $?a $?b $?c ?x&:(any ?x)) =>)",
        )
        .unwrap();
    // The three captures share the four values before `?x` in 15 ways.
    let fact = engine
        .load_str("(assert (seq 1 2 3 4 5))")
        .unwrap()
        .asserted_facts[0];
    assert_eq!(engine.rete().partial_matches(), 15);
    assert_consistent(&engine);
    engine.retract(fact).unwrap();
    assert_eq!(engine.rete().partial_matches(), 0);
    engine.load_str("(assert (seq 1 2 3 4 5))").unwrap();
    engine.eval_str("(undefrule r)").unwrap();
    assert_eq!(engine.rete().partial_matches(), 0);
    assert_consistent(&engine);

    engine
        .load_str("(defrule r (never) (seq $?a $?b $?c $?d $?e $?f $?g ?x&:(any ?x)) =>)")
        .unwrap_err();
    assert_stopped(&mut engine, 100);
    let wide = format!("(assert (seq {}))", "1 ".repeat(60));
    engine.eval_str("(undefrule r)").unwrap();
    engine.reset().unwrap();
    engine
        .load_str("(defrule r (never) (seq $?a $?b $?c $?d $?e $?f $?g ?x&:(any ?x)) =>)")
        .unwrap();
    engine.load_str(&wide).unwrap_err();
    assert_stopped(&mut engine, 100);
}

/// The matches of a pattern with multifields that count while nothing joins them, by
/// the tests on its fields.
#[test]
fn a_pattern_keeps_its_splits_only_for_tests_that_need_them() {
    for (condition, kept) in [
        ("(seq $? ?y $?)", 0),
        ("(seq $? ?y&~?x $?)", 0),
        ("(seq $? ?y&:(> ?y ?x) $?)", 10),
        ("(seq $? ?y $?) (test (> ?y ?x))", 10),
        ("(seq $? ?y $?) (test (> ?y (+ ?x 1)))", 10),
        ("(seq $? ?y&:(numberp ?y) $?)", 10),
        ("(seq $? ?y&:(= ?y ?x) $?)", 0),
        ("(seq $? ?y&:(= ?y 1) $?)", 1),
        ("(seq $? ?y&:(and (neq ?y 1) (neq ?y 2)) $?)", 0),
        ("(seq $? ?y&:(or (neq ?y 1) (> ?y 2)) $?)", 9),
        ("(seq $? ?y $?) (test (and (neq ?y ?x) (> ?y ?x)))", 10),
        ("(seq $? ?y $?) (test (= ?y ?x))", 0),
        ("(seq $? ?y $?) (test (eq ?y ?x))", 0),
        ("(seq $? ?y $?) (test (<> ?y ?x))", 10),
        ("(seq $? ?y $?) (test (!= ?y ?x))", 10),
        ("(seq $? ?y $?) (test (eq ?y (+ ?x 1)))", 10),
        ("(seq $? ?y $?) (test (neq (- ?y 1) ?x))", 10),
        ("(seq $? ?y&=(+ ?x 1) $?)", 10),
        ("(seq $? ?y&:(neq ?y ?x) $?)", 0),
        ("(seq $? ?y $?) (test (> (abs ?y) ?x))", 0),
        ("(seq $? ?y $?) (test (evenp ?x)) (test (> ?y ?x))", 0),
        ("(seq $? ?y $?) (test (neq ?y ?x))", 0),
        ("(seq $? ?y $?) (test (> ?y 3))", 0),
        ("(not (and (seq $? ?y $?) (test (neq ?y 3))))", 10),
        ("(not (seq $? ?y&:(= ?y ?x) $?))", 10),
        ("(not (seq $? ?x $?))", 0),
    ] {
        let mut engine = limited(100);
        let rule = format!("(defrule r (never ?x) {condition} =>)");
        engine.load_str(&rule).unwrap();
        engine
            .load_str("(assert (seq 0 1 2 3 4 5 6 7 8 9))")
            .unwrap();
        assert_eq!(engine.rete().partial_matches(), kept, "{condition}");
        assert_consistent(&engine);
    }
}

/// A late rule that needs matches of a known pattern in a memory of its own takes
/// them over, or finds them, only as far as the limit allows.
#[test]
fn the_matches_that_a_late_rule_keeps_count() {
    let rules = "(deffunction any (?x) TRUE)
         (defrule called (never) (seq ?x&:(any ?x) $? ?) =>)
         (defrule plain (never) (row ?x $?) =>)
         (deffacts d (seq 1 2) (seq 3 4) (row 1) (row 2) (row 3))";
    let elsewhere = "(defrule late (never) (seq ?x&:(any ?x) ? $?) =>)";
    let tested = "(defrule late (never) (exists (row $? ?x) (test (any ?x))) =>)";
    for (late, count) in [(elsewhere, 4), (tested, 5)] {
        for limit in [count - 1, count] {
            let mut engine = limited(limit);
            engine.load_str(rules).unwrap();
            engine.reset().unwrap();
            assert_eq!(engine.rete().partial_matches(), 2);
            let loaded = engine.load_str(late);
            if limit < count {
                loaded.unwrap_err();
                assert_stopped(&mut engine, limit);
            } else {
                loaded.unwrap();
                assert_eq!(engine.rete().partial_matches(), count);
                assert_consistent(&engine);
            }
        }
    }
}
