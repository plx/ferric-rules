//! After a retraction, groups of conditions release what they hold in the order in which
//! CLIPS goes through its copies of the partial matches. All outputs are those of
//! CLIPS 6.30.

use ferric_rules_runtime::{Engine, EngineConfig, RunLimit};

/// Give an engine commands, which `;` separates. With `restored`, it goes on from a
/// snapshot after each of them.
fn output(commands: &str, restored: bool) -> String {
    let mut engine = Engine::new(EngineConfig::default());
    let mut output = String::new();
    for command in commands.split(';').map(str::trim) {
        if command == "(run)" {
            engine.run(RunLimit::Unlimited).unwrap();
            output += engine.get_output("t").unwrap_or_default();
            engine.clear_output_channel("t");
        } else if command.starts_with("(def") {
            engine.load_str(command).unwrap();
        } else {
            engine.eval_str(command).unwrap();
        }
        engine.rete().debug_assert_consistency();
        #[cfg(feature = "serde")]
        if restored {
            use ferric_rules_runtime::serialization::SerializationFormat;

            let format = SerializationFormat::RECOMMENDED;
            let saved = engine.serialize(format).unwrap();
            engine = Engine::deserialize(&saved, format).unwrap();
        }
    }
    let _ = restored;
    output
}

fn check(programs: &[(&str, &str)]) {
    for (commands, expected) in programs {
        for restored in [false, true] {
            assert_eq!(output(commands, restored), *expected, "{commands}");
        }
    }
}

/// One fact matches several conditions of a group, and other rules go on from a partial
/// match in between. What follows from this partial match at one join is younger than it,
/// but older than the copy that another join gets.
#[test]
fn a_partial_match_goes_when_its_last_copy_does() {
    check(&[
        (
            r#"(defrule one (not (and (a ?) (b ?))) => (printout t "one "));
               (defrule two (not (and (a ?) (b ?) (b ?))) => (printout t "two "));
               (assert (a 3)); (assert (b 3)); (retract 2); (run)"#,
            "two one ",
        ),
        (
            r#"(defrule one (go) (not (and (a ?) (b ?))) => (printout t "one "));
               (defrule two (go) (not (and (a ?) (b ?) (b ?))) => (printout t "two "));
               (assert (go)); (assert (a 3)); (assert (b 3)); (retract 3); (run)"#,
            "two one ",
        ),
        (
            r#"(defrule one (not (and (c ?) (d ?))) => (printout t "one "));
               (defrule two (not (and (c ?) (c ?))) => (printout t "two "));
               (assert (d 1)); (assert (c 1)); (retract 2); (run)"#,
            "two one ",
        ),
        // The rule in between is not there any more.
        (
            r#"(defrule one (not (and (a ?) (b ?))) => (printout t "one "));
               (defrule between (not (and (a ?) (b ?) (c ?))) => (printout t "between "));
               (defrule two (not (and (a ?) (b ?) (b ?))) => (printout t "two "));
               (assert (a 3)); (assert (b 3)); (undefrule between); (retract 2); (run)"#,
            "two one ",
        ),
    ]);
}

/// The join of a late rule copies partial matches when the rule is added, so its copies
/// are the last ones of these.
#[test]
fn copies_of_a_late_rule_go_first() {
    check(&[
        (
            r#"(assert (a 1)); (assert (b 1)); (assert (c 1));
               (defrule one (not (and (a ?) (b ?))) => (printout t "one "));
               (defrule two (not (and (a ?) (c ?))) => (printout t "two "));
               (retract 1); (run)"#,
            "one two ",
        ),
        (
            r#"(defrule one (not (and (a ?) (b ?))) => (printout t "one "));
               (defrule two (not (and (a ?) (c ?))) => (printout t "two "));
               (assert (a 1)); (assert (b 1)); (assert (c 1)); (retract 1); (run)"#,
            "two one ",
        ),
        (
            r#"(defrule one (go) (not (and (a ?) (b ?))) => (printout t "one "));
               (assert (go)); (assert (a 1)); (assert (b 1)); (assert (c 1));
               (defrule two (go) (not (and (a ?) (c ?))) => (printout t "two "));
               (retract 2); (run)"#,
            "one two ",
        ),
        // The groups have the conditions in common, but not the partner.
        (
            r#"(defglobal ?*on* = 1); (assert (a 2));
               (defrule one (not (and (test (> ?*on* 0)) (a 2))) => (printout t "one "));
               (defrule two (not (and (test (> ?*on* 0)) (a 2))) => (printout t "two "));
               (retract 1); (run)"#,
            "one two ",
        ),
        // The late copy is of a partial match that is older than another one.
        (
            r#"(defrule one (not (and (a ?) (b ?))) => (printout t "one "));
               (defrule two (x) (a ?) (c ?) => (printout t "two "));
               (assert (a 1)); (assert (b 1)); (assert (d 1)); (assert (x));
               (defrule three (x) (not (and (a ?) (d ?))) => (printout t "three "));
               (retract 1); (run)"#,
            "one three ",
        ),
        (
            r#"(defrule one (x) (not (and (a ?) (b ?))) => (printout t "one "));
               (assert (x)); (assert (a 1)); (assert (b 1)); (assert (d 1));
               (defrule two (not (and (a ?) (d ?))) => (printout t "two "));
               (defrule three (x) (not (and (a ?) (d ?))) => (printout t "three "));
               (retract 2); (run)"#,
            "one two three ",
        ),
    ]);
}

/// A late join copies one partial match after another, and what follows from the first can
/// have the same match as the second.
#[test]
fn copies_of_a_late_rule_take_turns() {
    let program = |first: u8, second: u8| {
        format!(
            r#"(defrule old (k ?x) (not (and (a ?x) (b ?w) (test (= ?w {first})) (z))) =>);
               (assert (k 1)); (assert (k 2)); (assert (a 1)); (assert (a 2));
               (assert (b {first})); (assert (b {second}));
               (defrule late (k ?x)
                 (not (and (a ?x) (b ?w) (test (= ?w {first})) (b ?z) (test (= ?z ?x)))) =>
                 (printout t "late" ?x " "));
               (retract 5); (run)"#
        )
    };
    for (first, second) in [(1, 2), (2, 1)] {
        check(&[(&program(first, second), "late1 late2 ")]);
    }
}

/// A fact supports `exists` conditions of several rules, or also blocks a `not`. CLIPS
/// links each partial match to its first support, and goes through these links.
#[test]
fn an_exists_loses_its_support_in_turn() {
    check(&[
        (
            r#"(defrule one (not (and (c ?) (exists (b ?)))) => (printout t "one "));
               (defrule two (not (and (a ?) (exists (b ?)))) => (printout t "two "));
               (assert (b 1)); (assert (b 2)); (assert (a 1)); (assert (c 2));
               (retract 1); (retract 2); (run)"#,
            "one two ",
        ),
        (
            r#"(defrule one (not (and (exists (a ?)))) => (printout t "one "));
               (defrule two (go) (not (and (b ?) (exists (a ?)))) => (printout t "two "));
               (assert (b 2)); (assert (a 2)); (assert (go)); (retract 2); (run)"#,
            "one two ",
        ),
        // The support moves on to the next fact, and with it the turn. One matches both
        // conditions, so the rule does not fire again.
        (
            r#"(defrule one (not (and (exists (b ?)) (not (b ?)))) => (printout t "one "));
               (assert (b 1)); (assert (b 2)); (retract 1); (run); (retract 2); (run)"#,
            "one ",
        ),
        (
            r#"(defrule one (k ?x) (not (and (a ?x) (exists (b ?)))) => (printout t "one" ?x " "));
               (assert (k 1)); (assert (k 2)); (assert (k 3)); (assert (b 1)); (assert (a 3));
               (assert (a 1)); (assert (b 2)); (assert (a 2)); (run); (retract 4); (run);
               (retract 7); (run)"#,
            "one2 one1 one3 ",
        ),
    ]);
}

/// A result can go before the turn of its own match of the fact comes, because a condition
/// in it loses its support or is blocked.
#[test]
fn a_result_goes_with_what_it_rests_on() {
    check(&[
        // The match of a later pattern supports an `exists` in the result.
        (
            r#"(defrule one (exists (and (not (b ?)) (exists (a ?)))) => (printout t "one "));
               (defrule two (not (and (c ?y) (b ?y) (exists (b ?x)))) => (printout t "two "));
               (assert (b 1)); (assert (c 1)); (assert (a 2)); (retract 1); (run)"#,
            "one two ",
        ),
        (
            r#"(assert (c 1));
               (defrule one (exists (and (not (and (b ?x) (not (c ?x)) (c ?))))) =>
                 (printout t "one "));
               (defrule two (not (and (c ?y) (exists (c ?y)))) => (printout t "two "));
               (assert (b 2)); (retract 1); (run)"#,
            "one two ",
        ),
        // The last result of a group in it goes first.
        (
            r#"(assert (c 1));
               (defrule one (not (and (c ?) (exists (and (exists (a ?)) (c ?))))) =>
                 (printout t "one "));
               (defrule two (not (and (exists (c ?)) (exists (and (c ?) (a ?))))) =>
                 (printout t "two "));
               (assert (a 2)); (retract 1); (run)"#,
            "two one ",
        ),
        (
            r#"(defrule one
                 (not (and (exists (b ?)) (c ?) (exists (and (b ?) (exists (c ?)) (c ?)))
                   (not (and (exists (a ?)) (not (a ?)))))) => (printout t "one "));
               (defrule two (not (and (b ?) (c ?) (exists (b ?)))) => (printout t "two "));
               (assert (b 1)); (assert (c 1)); (assert (b 2)); (retract 1); (retract 2); (run)"#,
            "two one ",
        ),
        // A result blocks what the match of the fact extends.
        (
            r#"(assert (go)); (assert (b 1));
               (defrule one (go) (not (and (exists (and (a ?) (b ?))) (a ?))) =>
                 (printout t "one "));
               (defrule two (go) (not (and (a ?) (exists (and (c ?))) (not (and (not (a ?)))))) =>
                 (printout t "two "));
               (assert (a 1)); (assert (a 2)); (assert (c 2)); (retract 3); (retract 4); (run)"#,
            "two one ",
        ),
    ]);
}

/// What extends a partial match goes in turn. Until then, a result among it can hold what
/// another one has released.
#[test]
fn a_result_holds_matches_until_its_turn() {
    check(&[(
        r#"(defrule one (go) (not (and (exists (a ?)) (c ?) (not (and (not (c ?)))))) =>
             (printout t "one "));
           (defrule two (go) (not (and (exists (a ?)) (c ?) (exists (and (not (a ?)))))) =>
             (printout t "two "));
           (assert (go)); (assert (a 1)); (assert (c 1)); (assert (c 2)); (retract 2); (run)"#,
        "two one ",
    )]);
}

/// A retraction can take both the result that blocks a partial match and what this partial
/// match rests on. Nothing is left to release then.
#[test]
fn a_blocked_match_can_go_before_its_release() {
    check(&[
        (
            r#"(defrule one (not (and (c ?x) (not (a ?x)))) (not (and (b ?) (a ?))) =>
                 (printout t "one "));
               (assert (a 1)); (assert (b 1)); (assert (c 1)); (retract 1); (run);
               (assert (a 1)); (run); (retract 2); (run)"#,
            "one ",
        ),
        (
            r#"(defrule one (exists (and (c ?) (a ?x))) (not (and (b ?) (a ?))) =>
                 (printout t "one "));
               (assert (a 1)); (assert (b 1)); (assert (c 1)); (assert (a 2)); (retract 1);
               (retract 4); (run); (assert (a 3)); (run); (retract 2); (run)"#,
            "one ",
        ),
    ]);
}

/// If a group starts with another group, what the rest of the outer one reads of earlier
/// patterns also tells the results of the inner one apart.
#[test]
fn a_group_that_starts_a_group_is_tied_to_the_same() {
    check(&[
        (
            r#"(defrule r (a ?x) (exists (exists (t ?) (c ?)) (b ?x)) => (printout t "r" ?x " "));
               (assert (a 1)); (assert (a 2)); (assert (b 1)); (assert (b 2)); (assert (t 1));
               (assert (c 1)); (run)"#,
            "r2 r1 ",
        ),
        // The result for `(a 2)` does not take hold of `(a 1)`.
        (
            r#"(defglobal ?*g* = 1);
               (defrule r (a ?z) (not (and (exists (c ?) (d ?)) (test (> ?z ?*g*)))) =>
                 (printout t "r" ?z " "));
               (assert (a 1)); (bind ?*g* 0); (assert (a 2)); (retract 2); (run)"#,
            "r1 ",
        ),
        (
            r#"(defrule one (a ?z) (not (and (c ?) (d ?))) => (printout t "one" ?z " "));
               (defrule three (a ?z) (exists (not (and (c ?) (d ?))) (e ?z)) =>
                 (printout t "three" ?z " "));
               (assert (c 1)); (assert (e 1)); (assert (a 1)); (assert (d 1)); (retract 4);
               (run)"#,
            "three1 one1 ",
        ),
        // The test CE is evaluated for the partial match that the result concerns.
        (
            r#"(deffunction seen (?x) (printout t "s" ?x " ") (> ?x 1));
               (defrule r (a ?x ?y)
                   (not (and (exists (not (and (c ?) (d ?))) (e ?y)) (test (seen ?x)))) =>
                 (printout t "r" ?x ?y " "));
               (assert (c 1)); (assert (a 1 1)); (assert (a 1 2)); (assert (a 2 1));
               (assert (e 1)); (assert (d 1)); (assert (e 2)); (retract 6); (run)"#,
            "s1 s1 s1 s1 s2 s2 s2 s2 s1 s2 r12 r11 ",
        ),
    ]);
}

/// A partial match that goes because a condition has lost its support or is blocked still
/// takes what a group releases, until its own turn comes. A rule is activated anew then, and
/// test CEs are evaluated once more.
#[test]
fn a_partial_match_passes_on_until_its_turn() {
    check(&[
        (
            r#"(defrule zero (not (a ?)) => (printout t "zero "));
               (defrule one
                   (not (and (exists (a ?)) (exists (exists (a ?) (a ?)) (c ?))))
                   (not (and (exists (not (c ?)) (a ?)) (a 2))) =>
                 (printout t "one "));
               (reset); (assert (a 2)); (retract 1); (run)"#,
            "one zero ",
        ),
        // The rule has fired before.
        (
            r#"(defrule zero (not (a ?)) => (printout t "zero "));
               (defrule one
                   (not (and (exists (a ?)) (exists (not (and (b ?) (c ?))) (d ?)))) =>
                 (printout t "one "));
               (reset); (assert (b 1)); (assert (c 1)); (assert (d 1)); (run);
               (assert (a 2)); (run); (retract 4); (run)"#,
            "zero one one one zero ",
        ),
        (
            r#"(deffunction seen (?x) (printout t ?x " ") TRUE);
               (defrule one (a ?x)
                   (not (and (exists (d ?) (e ?))
                             (exists (exists (not (c ?x)) (c ?x)) (test (<= ?x ?x)))))
                   (test (seen ?x)) =>
                 (printout t "one" ?x " "));
               (assert (a 2)); (assert (c 2)); (assert (a 3)); (run)"#,
            "2 2 2 2 2 2 2 2 2 3 3 3 3 3 3 3 3 3 one3 one2 ",
        ),
    ]);
}

/// A `clear` in a rule is refused, but removes all facts. The patterns are no longer newer
/// than some facts then, as after a reset.
#[test]
fn facts_after_a_refused_clear_are_not_older_than_the_rules() {
    let first_fact = r#"(defrule wipe (p) => (clear));
               (defrule one (go) (not (b ?x)) => (printout t "one "));
               (defrule two (go) (not (b 1)) => (printout t "two "));
               (defrule three (go) (not (b ~2)) => (printout t "three "));
               (assert (p)); (run); (assert (b 1)); (assert (go)); (retract 0); (run)"#;
    let later_fact = r#"(assert (old 1)); (assert (old 2)); (assert (old 3)); (assert (old 4));
               (defrule one (go) (not (b $? ?x&2 $?)) => (printout t "one "));
               (defrule two (go) (not (and (b $?) (c ?))) => (printout t "two "));
               (defrule three (go) (not (b ? $?)) => (printout t "three "));
               (defrule wipe (p) => (clear));
               (assert (p)); (run); (assert (go)); (assert (c 1)); (assert (b 1 2 3));
               (retract 2); (run)"#;
    // Patterns that come after the clear are newer than its facts again.
    let later_rules = r#"(defrule wipe (p) => (clear)); (assert (p)); (run); (assert (b 1));
               (defrule one (go) (not (b ?x)) => (printout t "one "));
               (defrule two (go) (not (b 1)) => (printout t "two "));
               (assert (go)); (retract 0); (run)"#;
    check(&[
        (first_fact, "three two one "),
        (later_fact, "three two one "),
        (later_rules, "one two "),
    ]);
}
