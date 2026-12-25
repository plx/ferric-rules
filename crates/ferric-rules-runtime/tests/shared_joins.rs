//! Which conditions are one join, one `not` or one group for two rules. CLIPS shows
//! that for the same rules under `(watch compilations)`: `=j` for a join that is
//! shared and `+j` for a new one.

use std::collections::HashSet;
use std::sync::Arc;

use ferric_rules_core::binding::{SharedValue, ValueRef};
use ferric_rules_core::{AlphaMemory, AlphaMemoryId};
use ferric_rules_runtime::{Engine, EngineConfig, RunLimit};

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
    // Two names for the field that the tests read, each on the other field.
    [
        "(l ?x) (not (m ?y ?y&:(> (abs ?y) ?x)))",
        "(l ?x) (not (m ?a ?b&?a&:(> (abs ?b) ?x)))",
    ],
    [
        "(l ?x) (exists (t (a ?y) (b ?y&:(> (abs ?y) ?x))))",
        "(l ?x) (exists (t (a ?z) (b ?w&?z&:(> (abs ?w) ?x))))",
    ],
    [
        "(l ?x) (not (t (c ?y ?y&:(> (abs ?y) ?x) $?)))",
        "(l ?x) (not (t (c ?a ?b&?a&:(> (abs ?b) ?x) $?)))",
    ],
    [
        "(l ?x) (not (and (k) (not (m ?y ?y&:(> (abs ?y) ?x)))))",
        "(l ?x) (not (and (k) (not (m ?a ?b&?a&:(> (abs ?b) ?x)))))",
    ],
    // A test CE inside a group, unless it comes first in a rule.
    [
        "(l ?x) (not (and (test (> 2 1)) (m ?y)))",
        "(l ?x) (not (and (test (> 2 1)) (m ?z)))",
    ],
    [
        "(test (> 2 1)) (exists (test (> 2 1)) (m ?y))",
        "(test (> 2 1)) (exists (test (> 2 1)) (m ?z))",
    ],
    [
        "(not (and (not (l ?)) (test (> 2 1)) (m ?y)))",
        "(not (and (not (l ?)) (test (> 2 1)) (m ?z)))",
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
    // CLIPS never finds the join of a group that starts a rule with a test CE.
    [
        "(not (and (test (> 2 1)) (m ?y)))",
        "(not (and (test (> 2 1)) (m ?z)))",
    ],
    [
        "(exists (test (> 2 1)) (m ?y))",
        "(exists (test (> 2 1)) (m ?z))",
    ],
    [
        "(forall (test (> 2 1)) (m ?y))",
        "(forall (test (> 2 1)) (m ?z))",
    ],
    [
        "(not (and (not (and (test (> 2 1)) (m ?y))) (l ?x)))",
        "(not (and (not (and (test (> 2 1)) (m ?z))) (l ?x)))",
    ],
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

/// Conditions of two rules with groups that start with groups, and how many joins (`+j`) the
/// second rule has of its own in CLIPS.
const NESTED: &[(&str, &str, usize)] = &[
    (
        "(l ?x) (not (and (not (and (k) (m ?))) (p ?x)))",
        "(l ?z) (not (and (not (and (k) (m ?))) (p ?z)))",
        0,
    ),
    // The inner group is compared on what the rest of the outer one refers to.
    (
        "(l ?x) (not (and (k) (m ?)))",
        "(l ?x) (not (and (not (and (k) (m ?))) (p ?)))",
        2,
    ),
    (
        "(l ?x) (not (and (k) (m ?)))",
        "(l ?x) (not (and (not (and (k) (m ?))) (p ?x)))",
        3,
    ),
    (
        "(l ?x) (not (and (not (and (k) (m ?))) (p ?x)))",
        "(l ?x) (not (and (not (and (k) (m ?))) (m ?x)))",
        2,
    ),
    (
        "(l ?x ?y) (not (and (not (and (k) (m ?))) (p ?x) (q ?y)))",
        "(l ?x ?y) (not (and (not (and (k) (m ?))) (p ?y) (q ?x)))",
        4,
    ),
    // A reference counts once for each of the groups that are open.
    (
        "(l ?x) (not (and (k) (m ?x)))",
        "(l ?x) (not (and (not (and (k) (m ?x))) (p ?)))",
        3,
    ),
    // One that an earlier group of the rule has made does not count.
    (
        "(l ?x) (not (and (q ?x) (k))) (not (and (k) (m ?)))",
        "(l ?x) (not (and (q ?x) (k))) (not (and (not (and (k) (m ?))) (p ?x)))",
        2,
    ),
    // A group that comes later has only the references of its own conditions.
    (
        "(l ?x ?y) (not (and (p ?y) (not (and (k) (m ?))) (q ?x)))",
        "(l ?x ?y) (not (and (p ?y) (not (and (k) (m ?))) (q ?)))",
        2,
    ),
];

#[test]
fn a_group_that_starts_a_group_is_shared_as_in_clips() {
    for &(one, other, expected) in NESTED {
        let mut engine = Engine::new(EngineConfig::utf8());
        let mut joins = Vec::new();
        for (name, conditions) in [("one", one), ("other", other)] {
            engine
                .load_str(&format!("(defrule {name} {conditions} =>)"))
                .unwrap();
            engine.debug_assert_consistency();
            // A group has two nodes for a join of CLIPS.
            joins.push(nodes(&engine) - engine.rete().cardinality().ncc_memories);
        }
        assert_eq!(joins[1] - joins[0] - 1, expected, "{one}, {other}");
    }
}

/// Every rule reads what it shares with others under its own names, also after they
/// are gone.
#[test]
fn a_rule_finds_its_variables_without_the_rules_that_it_shares_with() {
    let facts = [
        "(l 1)",
        "(k)",
        "(p 5)",
        "(m 0 0)",
        "(m 5 5)",
        "(m 5)",
        "(t (a 5) (b 5) (c 5 5 6))",
        "(l 2)",
        "(l 7)",
    ];
    let load = |rules: &[(&str, &str)]| {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str(TEMPLATES).unwrap();
        for (name, conditions) in rules {
            let rule = format!("(defrule {name} {conditions} => (assert (fired {name} ?x)))");
            let rule = if conditions.starts_with("(l ?x") {
                rule
            } else {
                rule.replace("?x)))", "0)))")
            };
            engine.load_str(&rule).unwrap();
        }
        engine
    };
    let fired = |engine: &mut Engine, facts: &[&str]| {
        for fact in facts {
            engine.load_str(&format!("(assert {fact})")).unwrap();
        }
        engine.debug_assert_consistency();
        engine
            .run(ferric_rules_runtime::RunLimit::Unlimited)
            .unwrap();
        assert!(engine.action_diagnostics().is_empty());
        engine.find_facts("fired").unwrap().len()
    };
    for [one, other] in SAME {
        for [first, second] in [[one, other], [other, one]] {
            let expected = fired(&mut load(&[("second", second)]), &facts);
            for before in [0, facts.len()] {
                let mut engine = load(&[("first", first), ("second", second)]);
                for fact in &facts[..before] {
                    engine.load_str(&format!("(assert {fact})")).unwrap();
                }
                #[cfg(feature = "serde")]
                {
                    let format = ferric_rules_runtime::SerializationFormat::Cbor;
                    let snapshot = engine.serialize(format).unwrap();
                    engine = Engine::deserialize(&snapshot, format).unwrap();
                }
                engine.eval_str("(undefrule first)").unwrap();
                let fired = fired(&mut engine, &facts[before..]);
                assert_eq!(fired, expected, "{second} after {first}");
            }
        }
    }
}

/// The strings and multifields that partial matches hold.
fn shared_values(engine: &Engine) -> Vec<&Arc<SharedValue>> {
    let rete = engine.rete();
    let memories = (0..).map_while(|id| rete.alpha.get_memory(AlphaMemoryId(id)));
    let facts: HashSet<_> = memories.flat_map(AlphaMemory::iter).collect();
    let tokens = facts
        .iter()
        .flat_map(|&it| rete.token_store.tokens_containing(it));
    let tokens = tokens.filter_map(|token| rete.token_store.get(token));
    tokens
        .flat_map(|token| token.values.iter().flatten())
        .filter_map(|value| match value {
            ValueRef::Shared(value) => Some(value),
            ValueRef::Inline(_) => None,
        })
        .collect()
}

/// How many times partial matches hold a string or multifield, and how many copies there
/// are.
fn large_values(engine: &Engine) -> (usize, usize) {
    let held = shared_values(engine);
    let copies: HashSet<_> = held.iter().map(|&value| Arc::as_ptr(value)).collect();
    (held.len(), copies.len())
}

/// A fact stays when the last rule that matches it goes, but nothing of it is remembered.
#[test]
fn a_fact_with_a_large_field_outlives_its_rules() {
    let text = "x".repeat(100);
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str(
            "(defrule r (a ?x) => (printout t r))
             (defrule s (a ?x) (not (b ?x)) => (printout t s))",
        )
        .unwrap();
    engine
        .load_str(&format!("(assert (a \"{text}\"))"))
        .unwrap();
    for rule in ["r", "s"] {
        engine.eval_str(&format!("(undefrule {rule})")).unwrap();
        engine.debug_assert_consistency();
    }
    engine
        .load_str("(defrule t (a ?x) => (printout t ?x))")
        .unwrap();
    engine.debug_assert_consistency();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.get_output("t"), Some(text.as_str()));
}

/// Rules that differ only in a test CE have joins of their own, but these do not copy a
/// large field for each rule, nor for each match of an earlier pattern.
#[test]
fn joins_share_one_copy_of_a_large_field() {
    let numbers: Vec<_> = (0..50).map(|it| format!(" {it}")).collect();
    let numbers = numbers.concat();
    let patterns = [
        ("(a ?k $?x)", format!("(a 1{numbers})"), "length$"),
        ("(a $?x ?k)", format!("(a {numbers} 1)"), "length$"),
        (
            "(t (a ?k) (c $?x))",
            format!("(t (a 1) (c{numbers}))"),
            "length$",
        ),
        (
            "(t (a ?k) (c $?x 49))",
            format!("(t (a 1) (c{numbers}))"),
            "length$",
        ),
        (
            "(t (a ?k) (c ? $?x))",
            format!("(t (a 1) (c{numbers}))"),
            "length$",
        ),
        ("(a ?k ?x)", format!("(a 1 \"{numbers}\")"), "str-length"),
        (
            "(t (a ?k) (b ?x))",
            format!("(t (a 1) (b \"{numbers}\"))"),
            "str-length",
        ),
        (
            "(t (a ?k) (c ? ?x))",
            format!("(t (a 1) (c 0 \"{numbers}\"))"),
            "str-length",
        ),
    ];
    for (pattern, fact, length) in patterns {
        let rules = |range: std::ops::Range<i32>| -> String {
            let rule = |it| {
                format!("(defrule r{it} (l ?) {pattern} (test (> ({length} ?x) {it})) => (printout t ?x))")
            };
            range.map(rule).collect()
        };
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str(TEMPLATES).unwrap();
        engine.load_str(&rules(0..5)).unwrap();
        for step in [
            "(assert (l 1))",
            "(assert (l 2))",
            &format!("(assert {fact})"),
        ] {
            engine.load_str(step).unwrap();
        }
        assert_eq!(large_values(&engine), (10, 1), "{pattern}");
        engine.load_str("(assert (l 3))").unwrap();
        assert_eq!(large_values(&engine), (15, 1), "{pattern}");
        engine.load_str(&rules(5..8)).unwrap();
        assert_eq!(large_values(&engine), (24, 1), "{pattern}");
        engine.debug_assert_consistency();
        engine
            .eval_str("(do-for-all-facts ((?l l)) TRUE (retract ?l))")
            .unwrap();
        assert_eq!(large_values(&engine), (0, 0), "{pattern}");
        engine.load_str("(assert (l 4))").unwrap();
        assert_eq!(large_values(&engine), (8, 1), "{pattern}");
        engine.debug_assert_consistency();
    }
}

/// A negated or existential group tells matches apart by the values that it reads. It
/// refers to those of the matches instead of copying them for each rule and match.
#[test]
fn groups_refer_to_the_values_that_they_read() {
    let numbers: Vec<_> = (0..50).map(|it| format!(" {it}")).collect();
    let numbers = numbers.concat();
    let mut engine = Engine::new(EngineConfig::utf8());
    for rule in 0..5 {
        let group = format!("(and (b ?k ?y) (c{rule} ?y) (test (member$ ?y ?x)))");
        engine
            .load_str(&format!("(defrule none{rule} (a ?k $?x) (not {group}) =>)"))
            .unwrap();
        engine
            .load_str(&format!(
                "(defrule some{rule} (a ?k $?x) (exists {group}) =>)"
            ))
            .unwrap();
    }
    engine
        .load_str(&format!("(assert (a 1{numbers}))"))
        .unwrap();
    let holders = |engine: &Engine| {
        let values = shared_values(engine);
        assert_eq!(values.len(), 1);
        Arc::strong_count(values[0])
    };
    assert_eq!(holders(&engine), 1 + 10, "the match and each group");
    engine.load_str("(assert (b 1 7) (c0 7) (c1 7))").unwrap();
    engine.debug_assert_consistency();
    assert_eq!(
        holders(&engine),
        1 + 10,
        "results join the group of the match"
    );
}
