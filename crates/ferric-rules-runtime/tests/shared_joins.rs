//! Which conditions are one join, one `not` or one group for two rules. CLIPS shows
//! that for the same rules under `(watch compilations)`: `=j` for a join that is
//! shared and `+j` for a new one.

use ferric_rules_runtime::{Engine, EngineConfig};

const TEMPLATES: &str = "
    (deftemplate t (slot a) (slot b) (multislot c))
    (deffunction some-test (?x) TRUE)";

/// The conditions of two rules that have all nodes in common.
const SAME: &[[&str; 2]] = &[
    // A constraint and a test CE.
    ["(l ?x) (m ?y&:(> ?y ?x))", "(l ?x) (m ?y) (test (> ?y ?x))"],
    [
        "(l ?x) (m ?y&:(neq ?y ?x))",
        "(l ?x) (m ?y) (test (neq ?y ?x))",
    ],
    [
        "(l ?x) (m ?y&:(some-test ?x))",
        "(l ?x) (m ?y) (test (some-test ?x))",
    ],
    [
        "(l ?x) (m ?z ?y&:(> ?z ?x))",
        "(l ?x) (m ?z ?y) (test (> ?z ?x))",
    ],
    ["(l ?x) (m ?z ?y&:(> ?z ?x))", "(l ?x) (m ?z&:(> ?z ?x) ?y)"],
    [
        "(l ?x) (m ?y&:(<= ?x (+ ?y 1)))",
        "(l ?x) (m ?y) (test (<= ?x (+ ?y 1)))",
    ],
    // `and`, separate constraints and separate test CEs.
    [
        "(l ?x ?w) (m ?y&:(and (>= ?y ?x) (<= ?y ?w)))",
        "(l ?x ?w) (m ?y) (test (and (>= ?y ?x) (<= ?y ?w)))",
    ],
    [
        "(l ?x ?w) (m ?y&:(>= ?y ?x)&:(<= ?y ?w))",
        "(l ?x ?w) (m ?y) (test (>= ?y ?x)) (test (<= ?y ?w))",
    ],
    [
        "(l ?x ?w) (m ?y&:(>= ?y ?x)) (test (<= ?y ?w))",
        "(l ?x ?w) (m ?y&:(and (>= ?y ?x) (<= ?y ?w)))",
    ],
    [
        "(l ?x) (m ?y&:(and (some-test ?x) (> ?y ?x)))",
        "(l ?x) (m ?y&:(some-test ?x)&:(> ?y ?x))",
    ],
    // Tests of the pattern alone.
    [
        "(l ?x) (m ?y&:(> ?y 0)&:(< ?y 9))",
        "(l ?x) (m ?y&:(and (> ?y 0) (< ?y 9)))",
    ],
    [
        "(l ?x) (m ?y&:(> ?y 0)|:(< ?y 9))",
        "(l ?x) (m ?y&:(or (> ?y 0) (< ?y 9)))",
    ],
    [
        "(l ?x) (m ?y&:(or (and (> ?y 0) (< ?y 9)) (some-test ?y)))",
        "(l ?x) (m ?y&:(> ?y 0)&:(< ?y 9)|:(some-test ?y))",
    ],
    [
        "(l ?x) (m ?z ?y&:(and (> ?y 0) (> ?z 0)))",
        "(l ?x) (m ?z ?y&:(> ?y 0)&:(> ?z 0))",
    ],
    [
        "(l ?x) (m $? ?z ?y $? ?y&~?z)",
        "(l ?x) (m $? ?z ?y $? ?y&:(neq ?y ?z))",
    ],
    // The address of the fact itself.
    ["(l ?x) ?f <- (m ?y&~?f)", "(l ?x) ?g <- (m ?z&~?g)"],
    [
        "(l ?x) ?f <- (m ?y&:(neq ?f ?x))",
        "(l ?x) ?g <- (m ?z) (test (neq ?g ?x))",
    ],
    // `not`, `exists` and groups.
    [
        "(l ?x) (not (m ?y&:(> ?y ?x)))",
        "(l ?x) (not (and (m ?y) (test (> ?y ?x))))",
    ],
    [
        "(l ?x ?w) (exists (m ?y&:(and (> ?y ?x) (> ?y ?w))))",
        "(l ?x ?w) (exists (m ?y) (test (> ?y ?x)) (test (> ?y ?w)))",
    ],
    [
        "(l ?x ?w) (not (and (k) (m ?y&:(and (> ?y ?x) (> ?y ?w)))))",
        "(l ?x ?w) (not (and (k) (m ?y) (test (> ?y ?x)) (test (> ?y ?w))))",
    ],
    // `~?x` is a call of `neq` except between single fields at a fixed place.
    [
        "(l ?x) (m $? ?y&~?x $?)",
        "(l ?x) (m $? ?y&:(neq ?y ?x) $?)",
    ],
    [
        "(l $? ?x $?) (m ?y&~?x)",
        "(l $? ?x $?) (m ?y) (test (neq ?y ?x))",
    ],
    ["?f <- (l) (m ?y&~?f)", "?f <- (l) (m ?y&:(neq ?y ?f))"],
    // Slots that a template pattern names beside those it tests.
    ["(l ?x) (t (c ?z $?))", "(l ?x) (t (a ?y) (c ?z $?))"],
    ["(l ?x) (t (a ?y) (c ?z $?))", "(l ?x) (t (c ?z $?) (b ?y))"],
    [
        "(l ?x) (t (c $? ?z $?)) (test (some-test ?z))",
        "(l ?x) (t (a ?y) (c $? ?z $?)) (test (some-test ?z))",
    ],
    [
        "(l ?x) (exists (k) (t (c ?x $?)))",
        "(l ?x) (exists (k) (t (a ?y) (c ?x $?)))",
    ],
    // Every variable stands for the field that CLIPS refers to.
    [
        "(l ?x) (p ?y&:(eq ?y ?x)) (m ?u&:(neq ?u ?x))",
        "(l ?x) (p ?y&:(eq ?y ?x)) (m ?u) (test (neq ?u ?x))",
    ],
    [
        "(l ?x) (m ?y ?x) (test (> ?y ?x))",
        "(l ?z) (m ?y ?z) (test (> ?y ?z))",
    ],
    [
        "(l ?x) (m ?y ?x) (test (> ?y ?x)) (test (some-test ?x))",
        "(l ?z) (m ?y ?z) (test (and (> ?y ?z) (some-test ?z)))",
    ],
];

/// Conditions of two rules that differ in the last node.
const DIFFERENT: &[[&str; 2]] = &[
    ["(l ?x) (m ?y&:(> ?y ?x))", "(l ?x) (m ?y&:(< ?x ?y))"],
    ["(l ?x) (m ?y&~?x)", "(l ?x) (m ?y&:(neq ?y ?x))"],
    ["(l ?x) (m $? ?y&~?x)", "(l ?x) (m $? ?y&:(neq ?y ?x))"],
    [
        "(l ?x ?w) (m ?y&:(> ?y ?x)&:(> ?y ?w))",
        "(l ?x ?w) (m ?y&:(> ?y ?w)&:(> ?y ?x))",
    ],
    [
        "(l ?x) (m ?y&:(and (> ?y ?x) (or (> ?y 0) (> ?y 1))))",
        "(l ?x) (m ?y&:(and (> ?y ?x) (or (> ?y 1) (> ?y 0))))",
    ],
    ["(l ?x) ?f <- (m ?y&~?f)", "(l ?x) ?f <- (m ?y)"],
    [
        "(l ?x) ?f <- (m ?y&:(some-test ?f))",
        "(l ?x) ?f <- (m ?y) (test (some-test ?f))",
    ],
    [
        "(l ?x) ?f <- (m ?y&~?f|~?x)",
        "(l ?x) ?f <- (m ?y&:(neq ?y ?f)|~?x)",
    ],
    // CLIPS analyses the slots after an empty multislot twice.
    [
        "(l ?x) (t (c) (a ?y&:(> ?y ?x)))",
        "(l ?x) (t (c) (a ?y)) (test (> ?y ?x))",
    ],
    // Tests of the pattern alone belong to it, but test CEs to the join.
    ["(l ?x) (m ?y&:(> ?y 0))", "(l ?x) (m ?y) (test (> ?y 0))"],
    // The variable of an earlier pattern comes before other tests of its field.
    [
        "(l ?x ?w) (m ?y&:(> ?y ?w) ?x)",
        "(l ?x ?w) (m ?y ?x) (test (> ?y ?w))",
    ],
    [
        "(l ?x) (p ?x) (m ?u&:(neq ?u ?x))",
        "(l ?x) (p ?x) (m ?u) (test (neq ?u ?x))",
    ],
    [
        "(l ?x) (m ?y ?x) (test (> ?y ?x))",
        "(l ?x) (m ?y ?z&?x) (test (> ?y ?z))",
    ],
    [
        "(l ?x) (not (m ?y&:(and (> ?y ?x) (some-test ?y))))",
        "(l ?x) (not (m ?y&:(some-test ?y)&:(> ?y ?x)))",
    ],
    // Groups that refer to the facts before them in another order.
    [
        "(l ?x ?w) (exists (k) (m ?y&:(> ?y ?x)&:(> ?y ?w)))",
        "(l ?x ?w) (exists (k) (m ?y&:(and (> ?y ?x) (> ?y ?w))))",
    ],
    [
        "?f <- (l ?x) (not (and (k) (m ?y&:(neq ?y ?f)&:(> ?y ?x))))",
        "?f <- (l ?x) (not (and (k) (m ?y) (test (neq ?y ?f)) (test (> ?y ?x))))",
    ],
];

fn nodes(engine: &Engine) -> usize {
    engine.rete().cardinality().beta_nodes
}

/// How many nodes the second rule has of its own, except that of its actions.
fn own_nodes(conditions: &[&str; 2]) -> usize {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(TEMPLATES).unwrap();
    let mut before = 0;
    for (name, conditions) in ["one", "other"].into_iter().zip(conditions) {
        before = nodes(&engine);
        engine
            .load_str(&format!("(defrule {name} {conditions} =>)"))
            .unwrap();
        engine.debug_assert_consistency();
    }
    nodes(&engine) - before - 1
}

#[test]
fn conditions_with_the_same_tests_in_clips_are_shared() {
    for [one, other] in SAME {
        for conditions in [[*one, *other], [*other, *one]] {
            assert_eq!(own_nodes(&conditions), 0, "{conditions:?}");
        }
    }
}

#[test]
fn conditions_with_other_tests_in_clips_are_not_shared() {
    for [one, other] in DIFFERENT {
        for conditions in [[*one, *other], [*other, *one]] {
            assert_ne!(own_nodes(&conditions), 0, "{conditions:?}");
        }
    }
}
