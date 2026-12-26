//! `EngineConfig::max_split_attempts`: what counts, what one operation is, and
//! what happens at the limit and after it.

mod match_limits;

use std::collections::HashSet;
use std::num::NonZeroUsize;

use ferric_rules_runtime::evaluator::EvalError;
use ferric_rules_runtime::{
    ActionError, Engine, EngineConfig, EngineError, FactHandle, HaltReason, InitError, LoadError,
    RunLimit,
};
use match_limits::{assert_consistent, Subject};

/// Enough for every operation of a small program, and few enough to stop at once.
const AMPLE: usize = 100_000;

fn limited(limit: usize) -> Engine {
    let mut config = EngineConfig::utf8();
    config.max_split_attempts = NonZeroUsize::new(limit);
    Engine::new(config)
}

fn is_limit(error: &EngineError, expected: usize) -> bool {
    matches!(error, EngineError::SplitAttemptLimit { limit } if *limit == expected)
}

/// The engine is as after the limit on partial matches: it holds none, refuses
/// to match or run, and still answers questions about its facts and constructs.
#[track_caller]
fn assert_stopped(engine: &mut Engine, limit: usize) {
    assert_consistent(engine);
    assert_eq!(engine.agenda_len(), 0);
    assert_eq!(engine.rete().partial_matches(), 0);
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
                .contains(&format!("limit of {limit} split attempts")),
            "{effect}: {error}"
        );
    }

    assert_eq!(engine.fact_count(), facts.len());
    assert_eq!(engine.rules().len(), rules);
    assert_consistent(engine);
}

/// How many attempts the last operation of an engine made.
fn made(engine: &Engine) -> usize {
    engine.rete().split_attempts()
}

/// The program of issue 532: vastly many splits and no match.
fn hopeless(captures: usize) -> (String, String) {
    let captures: Vec<_> = (0..captures).map(|index| format!("$?c{index}")).collect();
    let pattern = format!("(seq {} x $?c0 z)", captures.join(" "));
    let fact = format!("(seq {}x y z)", "1 ".repeat(32));
    (pattern, fact)
}

#[test]
fn there_is_no_limit_by_default() {
    assert_eq!(EngineConfig::default().max_split_attempts, None);
    let (pattern, fact) = hopeless(3);
    let source = format!("(defrule r {pattern} =>) (deffacts d {fact})");
    let engine = Engine::with_rules(&source).unwrap();
    assert_eq!(engine.max_split_attempts(), None);
    assert_eq!(made(&engine), 0);
    assert_consistent(&engine);
}

/// The issue's program ends wherever the search starts.
#[test]
fn a_hopeless_search_stops_at_the_limit() {
    let (pattern, fact) = hopeless(12);
    let template = "(deftemplate list (multislot left) (multislot right))";
    let slots = pattern.replace("(seq ", "(list (left ").replace(')', "))");
    let slot_fact = fact.replace("(seq ", "(list (left ").replace(')', "))");
    let calls = pattern.replace(" x ", " ?x&:(eq ?x x) ");
    for (conditions, fact) in [
        (pattern.clone(), &fact),
        (slots, &slot_fact),
        (format!("(go) {pattern}"), &fact),
        (format!("(go) (not {pattern})"), &fact),
        (format!("(go) (exists {pattern})"), &fact),
        (format!("(not (and (go) {pattern}))"), &fact),
        // The constraint has CLIPS's pattern network walk the fact.
        (calls.clone(), &fact),
        (format!("(go) (not {calls})"), &fact),
        // Which split decides depends on the other pattern.
        (pattern.replace("(seq", "(go $?c0) (seq"), &fact),
    ] {
        let rule = format!("(defrule slow {conditions} =>)");
        let start = |sources: &[&str]| {
            let mut engine = limited(AMPLE);
            engine.load_str(template).unwrap();
            for source in sources {
                engine.load_str(source).unwrap();
            }
            engine
        };
        let assertion = format!("(assert {fact})");

        // The fact arrives last, or the partial match before it does.
        let mut engine = start(&["(assert (go))", &rule]);
        let errors = engine.load_str(&assertion).unwrap_err();
        assert!(
            matches!(&errors[..], [LoadError::Engine(error)] if is_limit(error, AMPLE)),
            "{conditions}: {errors:?}"
        );
        assert_eq!(made(&engine), AMPLE);
        assert_eq!(engine.fact_count(), 2);
        assert_stopped(&mut engine, AMPLE);
        engine.reset().unwrap();
        assert_consistent(&engine);
        engine.load_str("(assert (go))").unwrap();

        // The rule arrives last. It is not defined then.
        let mut engine = start(&["(assert (go))", &assertion]);
        let errors = engine.load_str(&rule).unwrap_err();
        assert!(
            matches!(
                &errors[..],
                [LoadError::SplitAttemptLimit { rule, limit: AMPLE, line: 1, column: 1 }]
                    if rule == "slow"
            ),
            "{conditions}: {errors:?}"
        );
        assert!(engine.rules().is_empty());
        assert_stopped(&mut engine, AMPLE);

        // A reset asserts the fact again.
        engine.clear();
        engine.load_str(template).unwrap();
        engine
            .load_str(&format!("(deffacts d (go) {fact}) {rule}"))
            .unwrap();
        for _ in 0..2 {
            assert!(is_limit(&engine.reset().unwrap_err(), AMPLE));
            assert_stopped(&mut engine, AMPLE);
        }
    }
}

#[test]
fn a_new_engine_reports_the_limit() {
    let (pattern, fact) = hopeless(12);
    let mut config = EngineConfig::utf8();
    config.max_split_attempts = NonZeroUsize::new(AMPLE);
    let create = |source: String| Engine::with_rules_config(&source, config.clone());
    let Err(InitError::Load(errors)) =
        create(format!("(assert {fact}) (defrule slow {pattern} =>)"))
    else {
        panic!("the load must fail");
    };
    assert_eq!(
        errors[0].to_string(),
        format!(
            "rule `slow` at line 1, column 86 exceeds the limit of {AMPLE} split attempts; \
             reset or clear the engine to use it again"
        )
    );
    let Err(InitError::Reset(error)) =
        create(format!("(deffacts d {fact}) (defrule slow {pattern} =>)"))
    else {
        panic!("the reset must fail");
    };
    assert_eq!(
        error.to_string(),
        format!(
            "the limit of {AMPLE} split attempts was exceeded; reset or clear the engine to \
             use it again"
        )
    );
}

/// What each kind of search counts, exactly.
#[test]
fn every_length_that_a_multifield_tries_counts() {
    let mut engine = limited(AMPLE);
    engine
        .load_str("(deftemplate list (multislot left) (multislot right))")
        .unwrap();
    let mut count = |rules: &str, before: &str, last: &str| {
        engine.eval_str("(undefrule *)").unwrap();
        engine.reset().unwrap();
        engine.load_str(rules).unwrap();
        if !before.is_empty() {
            engine.load_str(before).unwrap();
        }
        engine.load_str(last).unwrap();
        assert_consistent(&engine);
        made(&engine)
    };
    let five = "(assert (seq 1 2 3 4 5))";

    // A single multifield, or one for each slot, has no choice.
    assert_eq!(count("(defrule r (seq ?a $?b ?c) =>)", "", five), 0);
    assert_eq!(
        count(
            "(defrule r (list (left $?a) (right $?b)) =>)",
            "",
            "(assert (list (left 1 2 3) (right 4 5 6)))"
        ),
        0
    );
    // `?a` tries 5 fields down to none, and `?b` takes the rest.
    assert_eq!(count("(defrule r (seq $?a $?b) =>)", "", five), 6);
    // `?a` tries the 4 fields beside the 3. Where that comes next, `?b` tries 2.
    // A pattern with constants looks for its first match before all others.
    assert_eq!(
        count("(defrule r (seq $?a 3 $?b $?c) =>)", "", five),
        (3 + 1) + (5 + 3)
    );
    // The slots multiply.
    assert_eq!(
        count(
            "(defrule r (list (left $?a $?b) (right $?c $?d)) =>)",
            "",
            "(assert (list (left 1 2) (right 1)))"
        ),
        3 + 3 * 2
    );
    // A pattern searches for each partial match, and for each rule that does not
    // share it, whichever side arrives last.
    let twice = "(defrule r (a ?x) (seq $? ?x $?) =>)";
    assert_eq!(count(twice, "(assert (a 1) (a 9))", five), 2 * 5);
    assert_eq!(count(twice, five, "(assert (a 1) (a 9))"), 2 * 5);
    assert_eq!(
        count(
            "(defrule r (seq $?a $?b) =>) (defrule s (seq $?a 9 $?b) =>)",
            "",
            five
        ),
        6 + 5
    );
    // Rules that share the join do so once, also if one of them comes later.
    let more = "(defrule s (a ?y) (seq $? ?y $?) (b) =>) (defrule t (a ?z) (seq $? ?z $?) =>)";
    let shared = format!("{twice} {more}");
    assert_eq!(count(&shared, "(assert (a 1) (a 9))", five), 2 * 5);
    let facts = "(assert (a 1) (a 9) (seq 1 2 3 4 5))";
    assert_eq!(count(twice, facts, more), 0);
    // A negated or existential condition stops at the first split that matches,
    // from the longest first field on.
    let negated = "(defrule r (a ?x) (not (seq $? ?x $?)) =>)";
    assert_eq!(count(negated, five, "(assert (a 4))"), 2);
    assert_eq!(count(negated, five, "(assert (a 9))"), 5);
    let existential = "(defrule r (a ?x) (exists (seq $? ?x $?)) =>)";
    assert_eq!(count(existential, five, "(assert (a 4))"), 2);
    // Rules that differ only in a test CE have a join each and look for the splits
    // together, also for those behind the first.
    for condition in [
        "(seq $? ?x $?)",
        "(not (seq $? ?x $?))",
        "(exists (seq $? ?x $?))",
    ] {
        let rule =
            |name: usize| format!("(defrule r{name} (a ?x) {condition} (test (<> ?x {name})) =>)");
        let (one, three) = (rule(7), rule(7) + &rule(8) + &rule(9));
        for (before, last) in [
            ("(assert (a 1) (a 4) (a 6))", "(assert (seq 1 4 4 1 5))"),
            (
                "(assert (seq 1 4 4 1 5) (seq 4 4 1))",
                "(assert (a 1) (a 4) (a 6))",
            ),
        ] {
            let expected = count(&one, before, last);
            assert!(expected > 4, "{condition}: {expected}");
            assert_eq!(count(&three, before, last), expected, "{condition}");
        }
    }
}

/// If the test CE behind a condition fails for one split of a fact, the search goes on to
/// the next one, unless the test can only fail again. These lengths count as well, once
/// for rules alike, and nothing is tested behind the limit.
#[test]
fn splits_behind_a_test_ce_that_failed_count() {
    // How many attempts the change takes, and how often it calls the function.
    let count = |limit, condition: &str, test: &str, rules: usize, changes: [&str; 2]| {
        let mut engine = limited(limit);
        engine
            .load_str(
                "(defglobal ?*calls* = 0)
                 (deffunction call (?until)
                     (bind ?*calls* (+ ?*calls* 1))
                     (= ?*calls* ?until))
                 (deffunction any (?x) TRUE)",
            )
            .unwrap();
        for rule in 0..rules {
            let rule = format!("(defrule r{rule} (a ?x) {condition} (test {test} {rule}))) =>)");
            engine.load_str(&rule).unwrap();
        }
        engine.load_str(changes[0]).unwrap();
        engine.eval_str("(bind ?*calls* 0)").unwrap();
        let result = engine.load_str(changes[1]);
        let attempts = made(&engine);
        let calls = format!("{:?}", engine.get_global("calls").unwrap());
        if result.is_err() {
            assert_stopped(&mut engine, limit);
        } else {
            assert_consistent(&engine);
        }
        (attempts, calls, result.is_err())
    };
    let calls = |count: usize| format!("Integer({count})");
    let (partial, fact) = ("(assert (a 1))", "(assert (seq 1 2 3 4 5))");
    for negated in [true, false] {
        let condition = if negated {
            "(not (seq $? ?y $?))"
        } else {
            "(exists (seq $? ?y $?))"
        };
        for (test, rules, attempts, called) in [
            ("(call (- 0", 1, 5, 5),
            ("(call (+ 3", 1, 3, 3),
            ("(call (- 0", 3, 5, 3 * 5),
            // This one computes a value of what the rule binds.
            ("(> ?x (+ 1", 3, 1, 0),
        ] {
            let count = |limit, changes| count(limit, condition, test, rules, changes);
            let expected = (attempts, calls(called), false);
            assert_eq!(count(attempts, [partial, fact]), expected, "{test}");
            // If the fact is there already, a negated condition stops at the first split.
            let blocked = (1, calls(0), false);
            let from_left = if negated { &blocked } else { &expected };
            assert_eq!(&count(attempts, [fact, partial]), from_left, "{test}");
            for limit in 1..attempts {
                let (made, called, stopped) = count(limit, [partial, fact]);
                assert_eq!((made, stopped), (limit, true), "{test}");
                // The first rule to look for another split ends it for all.
                assert_eq!(called, calls((limit - 1) * rules + 1), "{test}");
            }
        }
    }
    // A pattern with a call keeps its splits, and each of them has its turn.
    let walked = "(exists (seq $? ?y&:(any ?y) $?))";
    let made = |changes| count(AMPLE, walked, "(call (- 0", 3, changes);
    assert_eq!(made([partial, fact]), (5 + 5, calls(15), false));
    assert_eq!(made([fact, partial]), (5, calls(15), false));
}

/// Facts that are there before a rule count like those that come after it.
#[test]
fn a_rule_counts_for_all_facts_that_are_there() {
    let mut engine = limited(AMPLE);
    engine
        .load_str("(deffunction any (?x) TRUE) (assert (seq 1 2) (seq 3 4) (seq 5 6))")
        .unwrap();
    assert_eq!(made(&engine), 0);
    engine.load_str("(defrule r (seq $?a $?b) =>)").unwrap();
    assert_eq!(made(&engine), 3 * 3);
    // `?a` leaves room for `?x`, and the last multifield is tried as in CLIPS.
    engine
        .load_str("(defrule s (seq $?a ?x&:(any ?x) $?b) =>)")
        .unwrap();
    let walked = made(&engine);
    assert!(walked >= 3 * 2, "{walked}");

    // A rule with the pattern of an older one copies the splits that this one keeps.
    engine
        .load_str("(defrule t (never) (seq ?x&:(any ?x) $? ?) =>)")
        .unwrap();
    engine
        .load_str("(defrule u (never) (seq ?x&:(any ?x) ? $?) =>)")
        .unwrap();
    assert_eq!(made(&engine), 3);
    assert_consistent(&engine);
}

/// A rule that is added later finds the matches of a pattern that an older rule has
/// before it matches anything else. That counts too.
#[test]
fn a_late_rule_counts_the_matches_of_a_known_pattern() {
    let mut engine = limited(AMPLE);
    let mut count = |source: &str| {
        engine.load_str(source).unwrap();
        assert_consistent(&engine);
        made(&engine)
    };
    count("(deffunction any (?x) TRUE) (defrule r (seq $?a ?x $?b) =>)");
    assert_eq!(count("(assert (seq 1 2 3))"), 3);
    // The older rule keeps no splits, so the new one tries the lengths again, and then
    // each split that it keeps.
    let tested = "(exists (seq $? ?x $?) (test (any ?x)))";
    assert_eq!(count(&format!("(defrule s {tested} =>)")), 3 + 3);
    // This one needs the same splits, but has no partial match for them yet.
    assert_eq!(count(&format!("(defrule t (go) {tested} =>)")), 0);
    // Its first split decides.
    assert_eq!(count("(assert (go))"), 1);

    // These are one pattern to CLIPS. A single multifield has one length to try, but
    // each condition with a test CE keeps the match as it numbers the fields.
    count("(defrule first (l ?x $?) =>)");
    assert_eq!(count("(assert (l 1 2 3))"), 0);
    let tested = |fields: &str| format!("(exists (l {fields}) (test (any ?x))) =>)");
    assert_eq!(count(&format!("(defrule u {}", tested("$? ?x"))), 1);
    // The match of `u` is copied and tried.
    assert_eq!(count(&format!("(defrule v {}", tested("?x $?"))), 1 + 1);
    assert_eq!(count("(assert (l 4 5))"), 2);
}

/// A pattern with a call keeps the splits of a fact. Each partial match goes
/// through them again until one decides, and may call another function for each.
#[test]
fn splits_that_a_pattern_keeps_count_for_each_partial_match() {
    let mut engine = limited(AMPLE);
    engine
        .load_str(
            "(defglobal ?*tested* = 0)
             (deffunction any (?x) TRUE)
             (deffunction tested (?x ?y) (bind ?*tested* (+ ?*tested* 1)) FALSE)",
        )
        .unwrap();
    for (condition, tries, tests) in [
        ("(seq $?a ?x&:(any ?x) $?b)", 5, 0),
        ("(not (seq $?a ?x&:(any ?x) $?b))", 1, 0),
        ("(exists (seq $?a ?x&:(any ?x) $?b))", 1, 0),
        ("(not (seq $?a ?x&:(any ?x)&:(tested ?x ?n) $?b))", 5, 5),
        ("(exists (seq $?a ?x&:(any ?x)&:(tested ?x ?n) $?b))", 5, 5),
    ] {
        engine.eval_str("(undefrule *)").unwrap();
        engine.reset().unwrap();
        engine
            .load_str(&format!("(defrule r (a ?n) {condition} =>)"))
            .unwrap();
        engine.load_str("(assert (seq 1 2 3 4 5))").unwrap();
        engine
            .load_str("(assert (a 1) (a 2) (a 3))")
            .unwrap_or_else(|errors| panic!("{condition}: {errors:?}"));
        assert_eq!(made(&engine), 3 * tries, "{condition}");
        let tested = engine.get_global("tested").cloned();
        assert!(
            tested.is_some_and(|it| it.structural_eq(&(3 * tests).into())),
            "{condition}"
        );
        assert_consistent(&engine);
    }
}

/// Rules that differ only in a test CE go through these splits together. The partial match
/// `(a 1)` meets all five before the one that a `not` or `exists` looks for, `(a 2)` four.
#[test]
fn splits_that_a_pattern_keeps_count_once_for_rules_alike() {
    for (condition, tried, later) in [
        ("(seq $?a ?x&:(any ?x) $?b)", 3 * 5, 3 * 3),
        ("(not (seq $?a ?n&:(any ?n) $?b))", 5 + 4 + 3, 0),
        ("(exists (seq $?a ?n&:(any ?n) $?b))", 5 + 4 + 3, 0),
    ] {
        for rules in 1..=3 {
            let mut engine = limited(AMPLE);
            engine
                .load_str("(deffunction any (?x) TRUE) (deffunction late (?x ?y) TRUE)")
                .unwrap();
            for rule in 0..rules {
                let source =
                    format!("(defrule r{rule} (a ?n) {condition} (test (late ?n {rule})) =>)");
                engine.load_str(&source).unwrap();
            }
            engine
                .load_str("(assert (seq 1 2 3 4 5) (a 1) (a 2) (a 3))")
                .unwrap();
            // The walk of the fact tries each length, and the partial matches come later.
            let walked = 5;
            assert_eq!(made(&engine), walked + tried, "{condition}: {rules}");
            engine.load_str("(assert (seq 5 4 3))").unwrap();
            assert_eq!(made(&engine), 3 + later, "{condition}: {rules}");
            assert_consistent(&engine);
        }
    }
}

/// A search among the facts that are there counts the kept splits of a fact up to the
/// one that decides, and the function is called for no other.
#[test]
fn a_condition_that_searches_counts_the_kept_splits_that_it_tries() {
    for condition in ["not", "exists"] {
        let start = |limit| {
            let mut engine = limited(limit);
            engine
                .load_str(&format!(
                    "(defglobal ?*tested* = 0)
                     (deffunction any (?x) TRUE)
                     (deffunction tested (?x ?y) (bind ?*tested* (+ ?*tested* 1)) (= ?x 3))
                     (defrule r
                         (a ?n)
                         ({condition} (seq $?a ?x&:(any ?x)&:(tested ?x ?n) $?b))
                         =>)"
                ))
                .unwrap();
            engine.load_str("(assert (seq 1 2 3 4 5))").unwrap();
            engine
        };
        let mut engine = start(6);
        engine.load_str("(assert (a 1) (a 2))").unwrap();
        assert_eq!(made(&engine), 2 * 3, "{condition}");
        let tested = engine.get_global("tested").unwrap();
        assert!(tested.structural_eq(&6.into()), "{condition}: {tested:?}");
        assert_consistent(&engine);

        let mut engine = start(5);
        engine.load_str("(assert (a 1) (a 2))").unwrap_err();
        assert_stopped(&mut engine, 5);
    }
}

/// A host call counts everything that it does, and nothing of the one before.
#[test]
fn each_host_call_is_an_operation() {
    let mut config = EngineConfig::utf8();
    config.max_split_attempts = NonZeroUsize::new(20);
    let mut engine = Engine::new(config);
    engine
        .load_str(
            "(deftemplate list (multislot items (default 1 2 3 4))
                               (slot id (default-dynamic (gensym*))))
             (defrule ordered (seq $?a $?b) =>)
             (defrule template (list (items $?a $?b)) =>)
             (defrule gated (not (gate)) (kept $?a $?b) =>)
             (deffunction put (?n) (assert (seq 1 2 3 ?n)))",
        )
        .unwrap();
    engine.load_str("(assert (kept 1 2 3 4))").unwrap();
    // Five attempts each time, and room for four times that.
    for number in 0..40_i64 {
        let gate = engine.assert_ordered("gate", ()).unwrap();
        assert_eq!(made(&engine), 0);
        engine.retract(gate).unwrap();
        assert_eq!(made(&engine), 5);
        let fields = vec![0_i64, 0, 0, number];
        let fact = engine.assert_ordered("seq", fields).unwrap();
        assert_eq!(made(&engine), 5);
        let owned = engine.get_fact_owned(fact).unwrap().unwrap();
        engine.retract(fact).unwrap();
        let again = engine.assert(owned).unwrap();
        assert_eq!(made(&engine), 5);
        engine.retract(again).unwrap();
        engine
            .assert_template_slots("list", [("id", number)])
            .unwrap();
        assert_eq!(made(&engine), 5);
        engine
            .load_str(&format!("(assert (seq 1 1 1 {number}))"))
            .unwrap();
        assert_eq!(made(&engine), 5);
        engine.eval_str(&format!("(put {number})")).unwrap();
        assert_eq!(made(&engine), 5);
    }
    let facts: Vec<_> = engine.facts().unwrap().map(|(fact, _)| fact).collect();
    for fact in facts {
        engine.retract(fact).unwrap();
    }

    // Everything in one call counts together: four facts are enough, five are not.
    let numbered = |form: &str, count: usize| -> String {
        let number = |it: usize| form.replace('#', &it.to_string());
        (0..count).map(number).collect()
    };
    for (count, stops) in [(4, false), (5, true)] {
        let puts = numbered("(put #) ", count);
        let facts = numbered("(seq 1 2 3 #) ", count);
        let rule = |body: &str| format!("(defrule act (declare (salience 10)) (go) => {body})");
        engine.reset().unwrap();
        let loaded = engine.load_str(&format!("(assert {facts})"));
        assert_eq!(loaded.is_err(), stops);
        // In several forms, and in functions that they call.
        engine.reset().unwrap();
        let loaded = engine.load_str(&format!("(assert {facts}) (assert (n (put 9)))"));
        assert!(loaded.is_err());
        engine.reset().unwrap();
        assert_eq!(engine.eval_str(&format!("(progn {puts})")).is_err(), stops);
        // In the actions of one rule.
        engine.reset().unwrap();
        engine.load_str(&rule(&puts)).unwrap();
        engine.assert_ordered("go", ()).unwrap();
        let result = engine.run(RunLimit::Count(1)).unwrap();
        assert_eq!(result.halt_reason == HaltReason::ActionError, stops);
        engine.reset().unwrap();
        engine.load_str(&rule("")).unwrap();
        // In a reset.
        let source = format!("(deffacts d {facts})");
        engine.load_str(&source).unwrap();
        for _ in 0..3 {
            assert_eq!(engine.reset().is_err(), stops);
        }
        engine.eval_str("(undeffacts d)").unwrap();
    }
}

/// However many rules fire, each has as many attempts as the first.
#[test]
fn a_run_does_not_add_up() {
    let source = "(deffacts d (count 0) (go))
        (defglobal ?*splits* = 0)
        (defrule split (seq $?a $?b) => (bind ?*splits* (+ ?*splits* 1)))
        (defrule count
            ?f <- (count ?n&:(< ?n 100))
            =>
            (retract ?f)
            (assert (seq 1 2 3 ?n) (count (+ ?n 1))))";
    let expected = |engine: &Engine| {
        let splits = engine.get_global("splits").unwrap();
        assert!(splits.structural_eq(&500.into()), "{splits:?}");
        assert_eq!(engine.rete().exceeded_limit(), None);
    };
    let start = || {
        let mut engine = limited(5);
        engine.load_str(source).unwrap();
        engine.reset().unwrap();
        engine
    };
    let mut engine = start();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.rules_fired, 600);
    expected(&engine);

    let mut engine = start();
    while engine.step().unwrap().is_some() {}
    expected(&engine);

    // The rules that an action fires do not count for it, nor for one another.
    let mut engine = start();
    engine
        .eval_str("(progn (assert (seq 1 2 3 4)) (run) (retract 1))")
        .unwrap();
    assert_eq!(made(&engine), 5);
    let mut engine = start();
    engine
        .load_str(
            "(defrule nested (declare (salience 10)) (go) =>
                 (assert (seq a b)) (run) (assert (seq 1)))",
        )
        .unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.rete().exceeded_limit(), None);
}

/// The actions before and after a nested run count together.
#[test]
fn a_nested_run_does_not_renew_the_attempts_of_its_caller() {
    let mut engine = limited(5);
    engine
        .load_str(
            "(defrule split (seq $?a $?b) =>)
             (defrule nested (declare (salience 10)) (go) =>
                 (assert (seq 1 2)) (run) (assert (seq 3 4)) (printout t never))
             (assert (go))",
        )
        .unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
    assert_eq!(engine.get_output("t"), None);
    assert_stopped(&mut engine, 5);
}

#[test]
fn an_action_that_exceeds_the_limit_stops_the_run() {
    let directory = tempfile::tempdir().unwrap();
    let path = |name: &str| {
        let path = directory.path().join(name);
        path.to_str().unwrap().replace('\\', "/")
    };
    std::fs::write(path("facts"), "(seq 1 2 3 4 5 6 7 8 9)").unwrap();
    std::fs::write(path("rule"), "(defrule loaded (long $?a $?b) =>)").unwrap();
    for action in [
        "(assert (seq 1 2 3 4 5 6 7 8 9))".to_owned(),
        "(loop-for-count (?n 1 9) (assert (seq ?n)))".to_owned(),
        "(retract ?stop)".to_owned(),
        "(retract *)".to_owned(),
        "(modify ?item (value 1 2 3 4 5 6 7 8))".to_owned(),
        "(reset)".to_owned(),
        "(build \"(defrule built (long $?a $?b) =>)\")".to_owned(),
        "(eval \"(assert (seq 1 2 3 4 5 6 7 8 9))\")".to_owned(),
        format!("(load-facts \"{}\")", path("facts")),
        format!("(load \"{}\")", path("rule")),
    ] {
        let mut engine = limited(8);
        engine
            .load_str(&format!(
                "(deftemplate item (multislot value))
                 (deffacts d (stop) (item (value 1)) (long 1 2 3 4 5 6 7 8 9))
                 (defrule split (seq $?a $?b) =>)
                 (defrule unblocked (not (stop)) (long $?a $?b) =>)
                 (defrule changed (item (value $?a $?b)) =>)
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
                .load_str("(deffacts more (seq 1 2 3 4 5 6 7 8 9))")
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
                [ActionError::Evaluator(EvalError::SplitAttemptLimit {
                    limit: 8,
                    ..
                })]
            ),
            "{action}: {:?}",
            engine.action_diagnostics()
        );
        assert_stopped(&mut engine, 8);
        engine.clear();
        engine.load_str("(defrule fresh =>)").unwrap();
        engine.reset().unwrap();
        assert_eq!(engine.agenda_len(), 1);
    }
}

#[test]
fn a_load_that_exceeds_the_limit_names_it_first() {
    for (form, reported) in [
        ("(assert (seq 1 2 3 4 5 6 7 8 9))", 1),
        ("(assert (z (boom)))", 2),
        ("(defglobal ?*g* = (boom))", 2),
        ("(defrule s (declare (salience (boom))) (zz) =>)", 2),
        ("(deftemplate q (slot v (default (boom))))", 2),
        ("(defrule c2 (long $?a $?b) =>)", 1),
    ] {
        for (before, errors_before) in [("", 0), ("(defrule bad => (nofn)) ", 1)] {
            let mut engine = limited(8);
            engine
                .load_str(
                    "(defrule split (seq $?a $?b) =>)
                     (deffunction boom () (assert (seq 1 2 3 4 5 6 7 8 9)) 5)
                     (assert (long 1 2 3 4 5 6 7 8 9))",
                )
                .unwrap();
            let source = format!("{before}{form} (defrule never =>)");
            let errors = engine.load_str(&source).unwrap_err();
            assert_eq!(errors.len(), errors_before + reported, "{form}: {errors:?}");
            match &errors[0] {
                LoadError::SplitAttemptLimit { rule, limit: 8, .. } => assert_eq!(rule, "c2"),
                LoadError::Engine(error) => assert!(is_limit(error, 8), "{form}: {errors:?}"),
                _ => panic!("{form}: {errors:?}"),
            }
            assert_eq!(engine.rules().len(), 1, "{form}");
            assert_stopped(&mut engine, 8);
        }
    }
}

/// `clear` and `load` in one expression do not start a new operation.
#[test]
fn an_expression_cannot_renew_its_attempts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("again");
    std::fs::write(&path, "(assert (seq 1 2 3 4)) (defrule r (seq $?a $?b) =>)").unwrap();
    let path = path.to_str().unwrap().replace('\\', "/");
    let mut engine = limited(12);
    let again = |count: usize| {
        let round = format!("(clear) (load \"{path}\") ");
        format!("(progn {})", round.repeat(count))
    };
    engine.eval_str(&again(2)).unwrap();
    assert_eq!(made(&engine), 10);
    engine.eval_str(&again(3)).unwrap_err();
    assert_stopped(&mut engine, 12);
}

/// Matching that a limit ends calls no more functions of the program, although
/// the search that gave up can have come before other conditions.
#[test]
fn conditions_after_the_limit_are_not_evaluated() {
    for order in [[0, 1], [1, 0]] {
        let rules = [
            "(defrule slow (a ?x) (not (seq $?a $?b $?c $?d ?x)) =>)",
            "(defrule call (a ?) (test (called)) =>)",
        ];
        let mut engine = limited(30);
        engine
            .load_str(
                "(defglobal ?*calls* = 0)
                 (deffunction called () (bind ?*calls* (+ ?*calls* 1)) TRUE)
                 (assert (seq 1 2 3 4 5 6))",
            )
            .unwrap();
        for index in order {
            engine.load_str(rules[index]).unwrap();
        }
        engine.assert_ordered("a", 9_i64).unwrap_err();
        assert_stopped(&mut engine, 30);
        let calls = engine.get_global("calls").unwrap();
        // The newest rule comes first.
        let expected = i64::from(order == [0, 1]);
        assert!(
            calls.structural_eq(&expected.into()),
            "{order:?}: {calls:?}"
        );
    }
}

/// A fact goes through its patterns one after the other. If a match of the first one
/// leads to a search that gives up, the constraints of the others are not evaluated.
#[test]
fn constraints_of_later_patterns_are_not_evaluated_after_the_limit() {
    let slow = "(defrule slow (seq ?k $?) (big $?a $?b $?c $?d ?k) =>)";
    for (other, called, erring) in [
        ("(defrule call (seq ?x&:(called ?x) $?) =>)", 1, 0),
        ("(defrule walked (seq ?x&:(> ?x 1) $?) =>)", 0, 1),
        ("(defrule field (seq ?x&:(> ?x 1) ?) =>)", 0, 1),
        (
            "(defrule walked-join (a ?n) (seq ?x&:(> ?x ?n) $?) =>)",
            0,
            1,
        ),
        ("(defrule join (a ?n) (seq ?x&:(> ?x ?n) ?) =>)", 0, 1),
    ] {
        // The pattern of the newest rule comes first.
        for (rules, runs) in [([slow, other], true), ([other, slow], false)] {
            let mut engine = limited(30);
            engine
                .load_str(
                    "(defglobal ?*calls* = 0)
                     (deffunction called (?n) (bind ?*calls* (+ ?*calls* 1)) TRUE)
                     (assert (a 1) (big 1 2 3 4 5 6))",
                )
                .unwrap();
            for rule in rules {
                engine.load_str(rule).unwrap();
            }
            engine.load_str("(assert (seq x y))").unwrap_err();
            assert_stopped(&mut engine, 30);
            let calls = engine.get_global("calls").unwrap();
            let expected = if runs { called } else { 0 };
            assert!(
                calls.structural_eq(&expected.into()),
                "{rules:?}: {calls:?}"
            );
            let errors = engine.action_diagnostics().len();
            assert_eq!(errors, if runs { erring } else { 0 }, "{rules:?}");
        }
    }
}

/// A search that gives up looks as if nothing blocks or supports a match. The test
/// CEs behind it must not run for that reason.
#[test]
fn test_ces_behind_a_search_that_gave_up_are_not_evaluated() {
    let slow = "(seq $?a $?b $?c $?d ?x)";
    let start = |limit: usize, conditions: &str| {
        let mut engine = limited(limit);
        engine
            .load_str(&format!(
                "(defglobal ?*calls* = 0)
                 (deffunction called (?x) (bind ?*calls* (+ ?*calls* 1)) TRUE)
                 (defrule r (a ?x) {conditions} (test (called ?x)) =>)"
            ))
            .unwrap();
        engine
    };
    let calls = |engine: &Engine| format!("{:?}", engine.get_global("calls").unwrap());
    for conditions in [
        format!("(not {slow})"),
        format!("(exists {slow})"),
        format!("(not (and {slow} (never)))"),
        format!("(not (and (seq $?) {slow}))"),
        format!("(exists (seq $?) {slow})"),
        format!("(not (and (a ?x) (not {slow})))"),
    ] {
        let mut engine = start(30, &conditions);
        engine.load_str("(assert (seq 1 2 3 4 5 6))").unwrap();
        engine.assert_ordered("a", 9_i64).unwrap_err();
        assert_eq!(calls(&engine), "Integer(0)", "{conditions}");
        assert_stopped(&mut engine, 30);

        // The match gets there only when a fact goes away.
        let held = format!("(not (stop)) {conditions}");
        let mut engine = start(30, &held);
        let stop = engine.assert_ordered("stop", ()).unwrap();
        engine.assert_ordered("a", 9_i64).unwrap();
        engine.load_str("(assert (seq 1 2 3 4 5 6))").unwrap();
        engine.retract(stop).unwrap_err();
        assert_eq!(calls(&engine), "Integer(0)", "{held}");
        assert_stopped(&mut engine, 30);
    }

    // The fact that blocked the match goes away, and the search for another one
    // gives up.
    let looks_on = "(not (seq $?a $?b $?c ?y&:(> ?y ?x)))";
    for (limit, expected) in [(AMPLE, "Integer(1)"), (60, "Integer(0)")] {
        let mut engine = start(limit, looks_on);
        let first = engine.assert_ordered("seq", vec![10_i64]).unwrap();
        engine.load_str("(assert (seq 1 2 3 4 5 6))").unwrap();
        engine.load_str("(assert (seq 1 2 3 4 5 7))").unwrap();
        engine.load_str("(assert (seq 1 2 3 4 5 8))").unwrap();
        engine.assert_ordered("a", 9_i64).unwrap();
        assert_eq!(calls(&engine), "Integer(0)");
        assert_eq!(engine.retract(first).is_err(), limit == 60);
        assert_eq!(calls(&engine), expected);
        assert_consistent(&engine);
    }
}

/// Every kind of node and change that splits facts, and some that do not.
const RULES: &str = "
    (defmodule MAIN (export ?ALL))
    (deftemplate list (multislot items) (slot tag))
    (defglobal ?*calls* = 0)
    (deffunction called (?n) (bind ?*calls* (+ ?*calls* 1)) (> ?n 0))
    (defrule split (seq $?a $?b $?c) =>)
    (defrule split-join (a ?x) (seq $? ?x $?) (seq $? $?) =>)
    (defrule split-not (seq $? ?x $?) (not (seq $? ?x $? ?x $?)) =>)
    (defrule split-not-later (a ?x) (not (seq $? ?x $?)) (b ?) =>)
    (defrule split-exists (a ?x) (exists (list (items $? ?x $?) (tag ?))) =>)
    (defrule split-exists-first (exists (seq $? ?x $? ?x $?)) (a ?) =>)
    (defrule slots (list (items $?a $?b) (tag ?t)) (a ?t) =>)
    (defrule ncc (a ?x) (not (and (b ?x) (seq $? ?x $?))) (b ?) =>)
    (defrule all (forall (a ?x) (seq $? ?x $?)) (a ?) =>)
    (defrule pair (exists (and (a ?x) (seq $? ?x $?))) (b ?) =>)
    (defrule test (a ?x) (test (called ?x)) (seq $? ?x $?) =>)
    (defrule either (or (seq $? 2 $?) (b 2) (not (c 1 1))) (a ?) =>)
    (defrule walk (a ?x) (seq $? ?y&:(called ?y) $?) =>)
    (defrule walk-order (seq $? ?y $? ?z&:(> ?z ?y) $?) =>)
    (defrule walk-not (a ?x) (not (list (items $? ?y&:(called ?y) $?) (tag ?x))) =>)
    (defrule search-not (a ?x) (not (seq $? ?y&:(> ?y ?x) $?)) =>)
    (defrule search-exists (a ?x) (exists (seq $? ?y $?) (test (called ?y))) =>)
    (defrule search-first (not (seq $? ?y&:(> ?y 5) $?)) =>)
    (defrule tested-not (a ?x) (not (seq $? ?y $?)) (test (called (- ?x 5))) =>)
    (defrule tested-exists (a ?x) (exists (seq $? ?x $?)) (test (called (- ?x 5))) =>)
    (defrule tested-walk (a ?x) (exists (seq $? ?y&:(> ?y 0) $?)) (test (called (- ?x 5))) =>)
    (defrule tested-join (a ?x) (seq $? ?y&:(called ?y) $?) (test (called (- ?x 1))) =>)
    (defrule empty =>)
    (defmodule OTHER (import MAIN ?ALL))
    (defrule OTHER::focus (declare (auto-focus TRUE)) (a ?) (seq $? ?) =>)";

const CHANGES: &[&str] = &[
    "+(a 1)",
    "+(b 1)",
    "+(seq 1)",
    "(defrule late (a ?x) (seq $?p ?x $?q) (not (c ?x ?)) (b ?) =>)
     (defrule late-walk (a ?x) (seq $? ?y&:(called ?y) $?q) =>)
     (defrule late-ncc (a ?x) (not (and (b ?x) (seq $? $?))) =>)",
    "+(c 1 1)",
    "-(b 1)",
    "+(list (items 1 2 3) (tag 1))",
    "+(b 1)",
    "+(seq 1 2)",
    "-(seq 1)",
    "+(b 2)",
    "+(a 2)",
    "+(seq 1 2 1)",
    "-(seq 1 2)",
    "-(list (items 1 2 3) (tag 1))",
    "-(c 1 1)",
    "run",
    "-(a 1)",
];

/// Apply every kind of change with each limit up to one that suffices. Wherever
/// the limit falls, the engine must agree with one without a limit until then,
/// count the same as with any other, and stop cleanly there.
#[test]
fn every_limit_stops_cleanly_or_changes_nothing() {
    let mut unlimited = Subject::new(Engine::new(EngineConfig::utf8()));
    unlimited.start(RULES).unwrap();
    let expected: Vec<_> = CHANGES
        .iter()
        .map(|change| {
            unlimited.apply(change).unwrap();
            unlimited.observe()
        })
        .collect();

    let run = |limit: usize| {
        let mut subject = Subject::new(limited(limit));
        subject.start(RULES).unwrap();
        let mut counts = Vec::new();
        for (change, expected) in CHANGES.iter().zip(&expected) {
            let result = subject.apply(change);
            assert_consistent(&subject.engine);
            counts.push(made(&subject.engine));
            if let Err(message) = result {
                assert!(message.contains("split attempts"), "{message}");
                assert_eq!(made(&subject.engine), limit);
                assert_stopped(&mut subject.engine, limit);
                return (counts, true);
            }
            assert_eq!(&subject.observe(), expected, "{limit}: {change}");
        }
        (counts, false)
    };

    let (needed, stopped) = run(AMPLE);
    assert!(!stopped);
    let most = *needed.iter().max().unwrap();
    let mut stopped_at = HashSet::new();
    for limit in 1..=most {
        let (counts, stopped) = run(limit);
        assert_eq!(stopped, limit < most, "{limit}");
        if stopped {
            // The first change that needs more is where it stops.
            let index = needed.iter().position(|&count| count > limit).unwrap();
            assert_eq!(counts.len(), index + 1, "{limit}");
            assert_eq!(counts[..index], needed[..index], "{limit}");
            stopped_at.insert(index);
        }
    }
    assert!(stopped_at.len() >= 3, "{needed:?}: {stopped_at:?}");
}

/// A retraction can make a search start as well. It stops at any limit that is
/// too low.
#[test]
fn a_retraction_stops_at_the_limit() {
    for conditions in [
        "(not (stop)) (seq $?a $?b)",
        "(not (and (stop) (stop))) (seq $?a $?b)",
        "(go ?) (not (stop)) (seq $?a $?b)",
        // An index finds the facts with the value, but another one always follows it.
        "(go ?x) (not (stop)) (not (seq $?a ?x ~2&~3 $?b))",
        "(go ?x) (not (stop)) (exists (seq $?a ?x ~2&~3 $?b))",
        "(go ?x) (not (stop)) (seq $?a ?y&:(eq ?x ?y) $?b)",
    ] {
        let retract = |limit: usize| {
            let mut engine = limited(limit);
            engine
                .load_str(&format!("(defrule r {conditions} =>)"))
                .unwrap();
            engine.reset().unwrap();
            engine.assert_ordered("go", 1_i64).unwrap();
            let stop = engine.assert_ordered("stop", ()).unwrap();
            for number in 0..3_i64 {
                engine
                    .assert_ordered("seq", vec![number + 4, 1, 2, 1, 3])
                    .unwrap_or_else(|error| panic!("{conditions}: {error}"));
            }
            assert_eq!(engine.fact_count(), 5);
            let result = engine.retract(stop);
            assert_eq!(engine.fact_count(), 4);
            (engine, result)
        };
        let (engine, result) = retract(AMPLE);
        result.unwrap();
        let needed = made(&engine);
        assert!(needed >= 12, "{conditions}: {needed}");
        retract(needed).1.unwrap();
        for limit in 5..needed {
            let (mut engine, result) = retract(limit);
            assert!(is_limit(&result.unwrap_err(), limit), "{conditions}");
            assert_stopped(&mut engine, limit);
            engine.reset().unwrap();
            assert_consistent(&engine);
        }
    }
}

/// When the match that decides about a partial match goes, a condition that looks
/// for one at a time goes on to the kept splits of the next fact.
#[test]
fn a_retraction_that_looks_for_the_next_match_stops_at_the_limit() {
    for condition in [
        "(not (seq $? ?y&:(> ?y ?x) $?))",
        "(exists (seq $? ?y&:(> ?y ?x) $?))",
    ] {
        let retract = |limit: usize| {
            let mut engine = limited(limit);
            engine
                .load_str(&format!("(defrule r (a ?x) {condition} (go) =>)"))
                .unwrap();
            engine.reset().unwrap();
            engine.assert_ordered("go", ()).unwrap();
            let first = engine.assert_ordered("seq", vec![9_i64, 9, 9]).unwrap();
            // No split of the first one matches, and only the last one of the second.
            for start in [0_i64, 9] {
                engine.assert_ordered("seq", vec![start, 0, 0, 0]).unwrap();
            }
            assert_eq!(engine.fact_count(), 4);
            for number in 0..5_i64 {
                engine
                    .assert_ordered("a", number)
                    .unwrap_or_else(|error| panic!("{condition}, {limit}: {error}"));
            }
            let result = engine.retract(first);
            (engine, result)
        };
        let (engine, result) = retract(AMPLE);
        result.unwrap();
        assert_consistent(&engine);
        let needed = made(&engine);
        assert_eq!(needed, 5 * (4 + 4), "{condition}");
        let mut stopped = 0;
        for limit in 7..needed {
            let (mut engine, result) = retract(limit);
            assert!(is_limit(&result.unwrap_err(), limit), "{condition}");
            assert_stopped(&mut engine, limit);
            engine.reset().unwrap();
            assert_consistent(&engine);
            stopped += 1;
        }
        assert!(stopped > 5, "{condition}: {needed}");
    }
}

/// An error in a condition stops the reset that has led to it, but not one that follows an
/// assertion with such an error and too many attempts.
#[test]
fn a_condition_that_failed_before_the_limit_stops_no_later_reset() {
    let source = format!(
        "(deffacts d (path {}))
         (defrule slow (key ?a ?b ?c) (path $? ?a $? ?b $? ?c $?) =>)
         (defrule fails (key $?) (test (> (div 1 0) 1)) =>)
         (defrule go (path $?) =>)",
        "x ".repeat(20)
    );
    for clears in [false, true] {
        let mut engine = limited(100);
        engine.load_str(&source).unwrap();
        engine.reset().unwrap();
        let key = ["x", "x", "y"].map(|name| engine.symbol_value(name).unwrap());
        let error = engine.assert_ordered("key", key).unwrap_err();
        assert!(is_limit(&error, 100));
        assert_eq!(engine.action_diagnostics().len(), 1);
        if clears {
            engine.clear();
            engine.load_str(&source).unwrap();
        }
        engine.reset().unwrap();
        assert_eq!(engine.fact_count(), 1);
        assert_eq!(engine.agenda_len(), 1);
        assert_consistent(&engine);
    }
}

/// With both limits, the engine reports the one that it exceeds first.
#[test]
fn both_limits_hold_together() {
    let (pattern, fact) = hopeless(12);
    let mut config = EngineConfig::utf8();
    config.max_partial_matches = NonZeroUsize::new(10);
    config.max_split_attempts = NonZeroUsize::new(100);
    let mut engine = Engine::new(config);
    engine
        .load_str(&format!(
            "(defrule r (short $?a $?b) =>) (defrule s {pattern} =>)"
        ))
        .unwrap();
    let limits = |engine: &mut Engine, fact: &str| {
        let errors = engine.load_str(&format!("(assert {fact})")).unwrap_err();
        let message = errors[0].to_string();
        assert_eq!(engine.agenda_len(), 0);
        assert_consistent(engine);
        engine.reset().unwrap();
        message
    };
    assert!(limits(&mut engine, &fact).contains("100 split attempts"));
    assert!(limits(&mut engine, "(short 1 2 3 4 5 6 7)").contains("10 partial matches"));
    engine.load_str("(assert (short 1 2 3))").unwrap();
    assert_eq!(engine.rete().partial_matches(), 8);
    assert_consistent(&engine);
}
