//! Programs for the tests of the limits on matching, and engines to run them in.
//! The parent module chooses where the types of the crate come from.

#![allow(dead_code)] // Each parent uses only a part.

use std::collections::HashMap;

use super::{Engine, FactHandle, LoadError, RunLimit};

pub fn assert_consistent(engine: &Engine) {
    engine.rete().debug_assert_consistency();
    #[cfg(debug_assertions)]
    engine.debug_assert_consistency();
}

/// Rules that share joins of every kind under other names of variables, with other
/// fields bound and with other conditions behind them.
pub const SHARING_RULES: &str = "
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
    (defrule group-splits (a ?x ?) (not (and (b ?x) (seq $? ?x $?))) (test (called ?x)) =>)
    (defrule some-splits (a ?p ?) (exists (b ?p) (seq $? ?p $?)) (test (called ?p)) =>)
    (defrule group-walk (a ?x ?) (not (and (b ?x) (seq $? ?y&:(called ?y)&:(> ?y ?x) $?))) =>)
    (defrule address ?f <- (a ? ?) (b ?) =>)";

/// Changes for [`SHARING_RULES`], with rules that share what older ones have
/// matched, bind more of it or go on behind it, and rules that leave shared joins.
pub const SHARING_CHANGES: &[&str] = &[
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
       (not (and (seq ?z&:(called ?z) ? $?) (test (> ?z ?x)))) (c ?) =>)
     (defrule late-known (a ?x ?) (not (seq $? ?z $?)) (test (called ?x)) =>)
     (defrule late-known-more (a ?x ?) (exists (seq $? ?z $?) (test (called ?z))) =>)",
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

/// [`SHARING_RULES`] added one by one over the facts: what to load first, the
/// changes, and which of them are the rules.
pub fn late_sharing_changes() -> (&'static str, Vec<&'static str>, std::ops::Range<usize>) {
    let (functions, rules) = SHARING_RULES.split_at(SHARING_RULES.find("(defrule").unwrap());
    let mut changes = vec!["+(a 1 2)", "+(c 2)", "+(b 1)", "+(seq 1 2 1)"];
    changes.extend(["+(a 2 1)", "+(d 1)", "+(b 2)"]);
    let first_rule = changes.len();
    changes.extend(rules.lines().map(str::trim));
    let rules = first_rule..changes.len();
    changes.extend(["-(b 1)", "+(c 1)", "-(c 2)", "-(d 1)", "-(a 1 2)", "run"]);
    (functions, changes, rules)
}

/// An engine and the facts it was given, by their text.
pub struct Subject {
    pub engine: Engine,
    facts: HashMap<&'static str, FactHandle>,
}

impl Subject {
    pub fn new(engine: Engine) -> Self {
        let facts = HashMap::new();
        Self { engine, facts }
    }

    fn load(&mut self, source: &str) -> Result<Vec<FactHandle>, String> {
        let loaded = self.engine.load_str(source);
        let error = |errors: Vec<LoadError>| errors[0].to_string();
        loaded.map(|it| it.asserted_facts).map_err(error)
    }

    pub fn start(&mut self, rules: &str) -> Result<(), String> {
        self.load(rules)?;
        self.engine.reset().map_err(|error| error.to_string())
    }

    pub fn apply(&mut self, change: &'static str) -> Result<(), String> {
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
    /// What must not depend on a limit: the agenda, and how often `called` ran.
    pub fn observe(&self) -> (Vec<String>, String) {
        let engine = &self.engine;
        let agenda = engine.rete().agenda.iter_ordered();
        let agenda = agenda.map(|it| engine.rule_name(it.rule).unwrap().to_owned());
        let calls = format!("{:?}", engine.get_global("calls"));
        (agenda.collect(), calls)
    }
}
