//! Every comparison that the loader compiles to a native test must give the
//! result of evaluating the call, for every type of operand.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::test_helpers::{assert_engine_consistent, load_ok, new_utf8_engine};
use crate::Engine;

const VALUES: [&str; 18] = [
    "1",
    "1.0",
    "2",
    "2.0",
    "0.1",
    "1.1",
    "-0.0",
    "0.0",
    "-9223372036854775808",
    "9223372036854775807",
    "9007199254740993",
    "9007199254740992.0",
    "(- (** 10.0 400) (** 10.0 400))",
    "(** 10.0 400)",
    "word",
    "\"word\"",
    "[word]",
    "TRUE",
];

const FUNCTIONS: [&str; 8] = ["eq", "neq", "<>", "!=", "<", ">", "<=", ">="];

/// The operands of `variable` that native tests read directly.
fn operands(variable: &str) -> [String; 6] {
    [
        variable.to_owned(),
        format!("(+ {variable} 1)"),
        format!("(+ 1 {variable})"),
        format!("(- {variable} 1)"),
        format!("(+ {variable} 9223372036854775807)"),
        format!("(- {variable} 9223372036854775807)"),
    ]
}

/// Rules in pairs: `native-N` states a condition with a field constraint, and
/// `called-N` states it with a test CE.
#[derive(Default)]
struct Pairs {
    source: String,
    conditions: Vec<String>,
}

impl Pairs {
    fn add(&mut self, native: &str, called: &str) {
        let number = self.conditions.len();
        writeln!(self.source, "(defrule native-{number} {native} =>)").unwrap();
        writeln!(self.source, "(defrule called-{number} {called} =>)").unwrap();
        self.conditions.push(native.to_owned());
    }

    fn load(&self) -> Engine {
        let mut engine = new_utf8_engine();
        load_ok(&mut engine, &self.source);
        engine
    }

    /// Whether `native-N` runs without the expression evaluator.
    fn is_native(engine: &Engine, number: usize) -> bool {
        let name = format!("native-{number}");
        let info = engine.rule_info.iter().flatten();
        let mut rules = info.filter(|info| info.name == name);
        rules.next().unwrap().test_conditions.is_empty()
    }

    fn assert_all_native(&self, engine: &Engine) {
        for (number, condition) in self.conditions.iter().enumerate() {
            assert!(Self::is_native(engine, number), "{condition}");
        }
    }

    /// Assert `facts`, compare the activations of each pair and retract them.
    fn compare(&self, engine: &mut Engine, facts: &str) {
        let asserted = load_ok(engine, &format!("(assert {facts})")).asserted_facts;
        let mut activations = BTreeMap::<&str, BTreeSet<usize>>::new();
        for activation in engine.rete.agenda.iter_activations() {
            let name = &crate::engine::rule_index_get(&engine.rule_info, activation.rule)
                .unwrap()
                .name;
            let (kind, number) = name.split_once('-').unwrap();
            let numbers = activations.entry(kind).or_default();
            assert!(numbers.insert(number.parse().unwrap()), "{name} {facts}");
        }
        let native = activations.remove("native").unwrap_or_default();
        let called = activations.remove("called").unwrap_or_default();
        let different: Vec<_> = native
            .symmetric_difference(&called)
            .map(|number| (&self.conditions[*number], native.contains(number)))
            .collect();
        assert!(
            different.is_empty(),
            "{facts}: native results {different:?}"
        );
        for fact in asserted {
            engine.retract(fact).unwrap();
        }
        engine.clear_action_diagnostics();
    }

    fn compare_pairs(&self, engine: &mut Engine, fact: impl Fn(&str, &str) -> String) {
        for first in VALUES {
            for second in VALUES {
                self.compare(engine, &fact(first, second));
            }
        }
        assert_engine_consistent(engine);
    }
}

#[test]
fn comparisons_with_an_earlier_pattern_match_the_evaluator() {
    let mut pairs = Pairs::default();
    for function in FUNCTIONS {
        for left in operands("?x") {
            for right in operands("?y") {
                for call in [
                    format!("({function} {left} {right})"),
                    format!("({function} {right} {left})"),
                ] {
                    pairs.add(
                        &format!("(a ?x) (b ?y&:{call})"),
                        &format!("(a ?x) (b ?y) (test {call})"),
                    );
                    // An error blocks the negation, as in CLIPS, so with one
                    // fact it holds only if the call is FALSE.
                    pairs.add(
                        &format!("(a ?x) (not (b ?y&:{call}))"),
                        &format!("(a ?x) (b ?y) (test (not {call}))"),
                    );
                }
            }
        }
    }
    for operand in operands("?x").into_iter().skip(1) {
        for (constraint, function) in [("=", "eq"), ("~=", "neq")] {
            pairs.add(
                &format!("(a ?x) (b {constraint}{operand})"),
                &format!("(a ?x) (b ?y) (test ({function} ?y {operand}))"),
            );
            pairs.add(
                &format!("(a ?x) (not (b {constraint}{operand}))"),
                &format!("(a ?x) (b ?y) (test (not ({function} ?y {operand})))"),
            );
        }
    }
    let mut engine = pairs.load();
    pairs.assert_all_native(&engine);
    pairs.compare_pairs(&mut engine, |x, y| format!("(a {x}) (b {y})"));
}

#[test]
fn comparisons_with_a_pattern_address_match_the_evaluator() {
    let mut pairs = Pairs::default();
    for function in FUNCTIONS {
        for call in [
            format!("({function} ?y ?f)"),
            format!("({function} ?f ?y)"),
            format!("({function} (+ ?y 1) ?f)"),
            format!("({function} ?y (- ?f 1))"),
        ] {
            pairs.add(
                &format!("?f <- (a ?) (b ?y&:{call})"),
                &format!("?f <- (a ?) (b ?y) (test {call})"),
            );
            // As above, an error blocks the negation.
            pairs.add(
                &format!("?f <- (a ?) (not (b ?y&:{call}))"),
                &format!("?f <- (a ?) (b ?y) (test (not {call}))"),
            );
        }
    }
    let mut engine = pairs.load();
    pairs.assert_all_native(&engine);
    load_ok(&mut engine, "(defglobal ?*own* = none ?*other* = none)");
    engine.eval_str("(bind ?*own* (assert (a 1)))").unwrap();
    engine.eval_str("(bind ?*other* (assert (c 1)))").unwrap();
    for value in VALUES.into_iter().chain(["?*own*", "?*other*"]) {
        pairs.compare(&mut engine, &format!("(b {value})"));
    }
    assert_engine_consistent(&engine);
}

#[test]
fn comparisons_within_one_fact_match_the_evaluator() {
    let mut pairs = Pairs::default();
    for function in FUNCTIONS {
        for left in operands("?x") {
            for right in operands("?y") {
                let call = format!("({function} {left} {right})");
                pairs.add(
                    &format!("(pair ?x ?y&:{call})"),
                    &format!("(pair ?x ?y) (test {call})"),
                );
                pairs.add(
                    &format!("(pair $? ?x ?y&:{call})"),
                    &format!("(pair $? ?x ?y) (test {call})"),
                );
            }
            // A field compared with itself wraps, rounds or is an error too.
            for right in operands("?x") {
                let call = format!("({function} {left} {right})");
                pairs.add(
                    &format!("(pair ?x&:{call} ?)"),
                    &format!("(pair ?x ?) (test {call})"),
                );
            }
        }
    }
    let mut engine = pairs.load();
    pairs.assert_all_native(&engine);
    pairs.compare_pairs(&mut engine, |x, y| format!("(pair {x} {y})"));
}

#[test]
fn comparisons_with_a_literal_match_the_evaluator() {
    let mut pairs = Pairs::default();
    for (index, function) in FUNCTIONS.into_iter().enumerate() {
        let literals: &[&str] = &["1", "1.0", "0.1", "-9223372036854775808", "word", "[word]"];
        // CLIPS and Ferric reject a call such as `(< ?x word)` at load.
        let literals = if index < 2 { literals } else { &literals[..4] };
        for operand in operands("?x") {
            for literal in literals {
                for call in [
                    format!("({function} {operand} {literal})"),
                    format!("({function} {literal} {operand})"),
                ] {
                    pairs.add(&format!("(a ?x&:{call})"), &format!("(a ?x) (test {call})"));
                }
            }
        }
    }
    let mut engine = pairs.load();
    pairs.assert_all_native(&engine);
    for value in VALUES {
        pairs.compare(&mut engine, &format!("(a {value})"));
    }
}

#[test]
fn a_multifield_is_unequal_to_every_other_value() {
    let mut pairs = Pairs::default();
    for call in [
        "(neq ?x ?y)",
        "(eq ?x ?y)",
        "(neq (+ ?x 1) ?y)",
        "(eq (- ?x 1) ?y)",
    ] {
        pairs.add(
            &format!("(a ?x) (row $?y&:{call})"),
            &format!("(a ?x) (row $?y) (test {call})"),
        );
        pairs.add(
            &format!("(a ?x) (row $?y&:{call} ?)"),
            &format!("(a ?x) (row $?y ?) (test {call})"),
        );
    }
    let native = pairs.conditions.len();
    // Literal tests reject every multifield, so these stay calls.
    for call in ["(neq ?y 1)", "(neq word ?y)"] {
        pairs.add(
            &format!("(row $?y&:{call})"),
            &format!("(row $?y) (test {call})"),
        );
    }
    let mut engine = pairs.load();
    for (number, condition) in pairs.conditions.iter().enumerate() {
        assert_eq!(
            Pairs::is_native(&engine, number),
            number < native,
            "{condition}"
        );
    }
    pairs.compare_pairs(&mut engine, |x, y| format!("(a {x}) (row {y} {x})"));
}

#[test]
fn calls_that_native_tests_cannot_reproduce_stay_calls() {
    let mut pairs = Pairs::default();
    for call in [
        // Folding the literals would round FLOATs differently.
        "(> (+ (+ ?y 1) 1) ?x)",
        "(eq (+ ?y 1 -1) ?x)",
        "(<> (- 1 ?y) ?x)",
        // `(+ ?x 0)` is an error for a value that is no number.
        "(neq (+ ?y 0) ?x)",
        "(neq (- ?y 0) ?x)",
        // The sign of an offset tells an error whether to name `+` or `-`.
        "(> (+ ?y -1) ?x)",
        "(<= (+ -9223372036854775808 ?y) ?x)",
        "(neq (- ?y -1) ?x)",
        "(> (- ?y -9223372036854775808) ?x)",
        "(> (+ ?y 0.5) ?x)",
        // `str-compare` takes any lexeme and `=` is no symbol.
        "(> (str-compare ?x ?y) 0)",
        "(= ?x ?y)",
        "(< ?x ?y 3)",
    ] {
        pairs.add(
            &format!("(a ?x) (b ?y&:{call})"),
            &format!("(a ?x) (b ?y) (test {call})"),
        );
        pairs.add(
            &format!("(a ?x) (not (b ?y&:{call}))"),
            &format!("(a ?x) (not (and (b ?y) (test {call})))"),
        );
    }
    // A pattern has no native test that reads its own address.
    pairs.add(
        "(a ?) ?f <- (b ?y&:(neq ?y ?f))",
        "(a ?) ?f <- (b ?y) (test (neq ?y ?f))",
    );
    let mut engine = pairs.load();
    for (number, condition) in pairs.conditions.iter().enumerate() {
        assert!(!Pairs::is_native(&engine, number), "{condition}");
    }
    pairs.compare_pairs(&mut engine, |x, y| format!("(a {x}) (b {y})"));
}
