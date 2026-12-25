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
