//! Load-time checks of `modify` and `duplicate`, against CLIPS 6.30. The
//! `471_*` corpus cases hold the CLIPS evidence.

use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

const TEMPLATE: &str = "(deftemplate t
  (slot n (type INTEGER) (range 1 5)) (slot s (allowed-symbols a b))
  (multislot m (type INTEGER) (cardinality 0 2)))\n";

fn load(construct: &str) -> Result<Engine, String> {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(&format!("{TEMPLATE}{construct}"))
        .map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
    Ok(engine)
}

fn rejected(construct: &str, diagnostic: &str) {
    match load(construct) {
        Ok(_) => panic!("{construct} loaded"),
        Err(error) => assert!(error.contains(diagnostic), "{construct}: {error}"),
    }
}

fn accepted(construct: &str) {
    if let Err(error) = load(construct) {
        panic!("{construct}: {error}");
    }
}

#[test]
fn slots_of_a_matched_fact_are_checked_when_the_rule_loads() {
    for (slots, diagnostic) in [
        ("(n 99)", "[CSTRNCHK1]"),
        ("(n abc)", "[CSTRNCHK1]"),
        ("(n (str-cat a))", "[CSTRNCHK1]"),
        ("(s z)", "[CSTRNCHK1]"),
        ("(m 1 2 3)", "[CSTRNCHK1]"),
        ("(m 1 ?x 2 3)", "[CSTRNCHK1]"),
        ("(n)", "[TMPLTDEF2]"),
        ("(n 1 2)", "[TMPLTDEF2]"),
        ("(n (create$ 1))", "[TMPLTDEF2]"),
        ("(n 1) (nosuch 1)", "[TMPLTDEF1]"),
        ("(n 1) (n 2)", "[PRNTUTIL5]"),
    ] {
        for action in ["modify", "duplicate"] {
            for rule in [
                format!("(defrule r (a ?x) ?f <- (t) => ({action} ?f {slots}))"),
                format!("(defrule r (a ?x) ?f <- (t) => (if ?x then ({action} ?f {slots})))"),
                // The name decides, whatever the rule binds to it.
                format!("(defrule r (a ?x) ?f <- (t) => (bind ?f 3) ({action} ?f {slots}))"),
                format!("(defrule r (a ?x) (or ?f <- (b) ?f <- (t)) => ({action} ?f {slots}))"),
                format!(
                    "(defrule r (a ?x) (and (b) ?f <- (t)) => (printout t ({action} ?f {slots})))"
                ),
            ] {
                rejected(&rule, diagnostic);
            }
        }
    }
}

#[test]
fn other_targets_are_checked_only_when_the_action_runs() {
    for construct in [
        // CLIPS does not know these values at load.
        "(defrule r (a ?x $?y) ?f <- (t) => (modify ?f (n ?x) (s (nth$ 1 ?y)) (m 1 $?y)))",
        "(defrule r ?f <- (t) => (modify ?f (n (+ 1 98)) (m (create$ a b c))))",
        "(defrule r (a $?y) ?f <- (t) => (modify ?f (n $?y)))",
        "(defrule r ?f <- (t) => (modify ?f))",
        // Another name, a query member, a loop variable, a fact without slots.
        "(defrule r ?f <- (t) => (bind ?g ?f) (modify ?g (n 99)))",
        "(defrule r ?f <- (t) => (do-for-fact ((?f t)) TRUE (modify ?f (n 99))))",
        "(defrule r ?f <- (t) => (progn$ (?f (create$ 1)) (modify ?f (n 99))))",
        "(defrule r ?f <- (t) => (loop-for-count (?f 1 2) do (duplicate ?f (nosuch 1))))",
        "(defrule r ?f <- (o) => (modify ?f (n 99)))",
        "(defrule r (a ?f) => (modify ?f (n 99)))",
        "(deffunction f (?f) (modify ?f (n 99)) (duplicate ?f (nosuch 1)))",
    ] {
        accepted(construct);
    }
    let mut engine =
        load("(deffacts d (t)) (defrule r ?f <- (t) => (bind ?g ?f) (modify ?g (n 99)))").unwrap();
    engine.reset().unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
}

#[test]
fn every_construct_checks_the_form_of_a_fact_mutation() {
    for (call, diagnostic) in [
        ("(modify 1 (n 2))", "[TMPLTFUN1]"),
        ("(duplicate 1 (n 2))", "[TMPLTFUN1]"),
        ("(modify t (n 2))", "[ARGACCES5]"),
        ("(modify \"t\" (n 2))", "[ARGACCES5]"),
        ("(modify 1.0 (n 2))", "[ARGACCES5]"),
        ("(modify)", "[ARGACCES5]"),
        ("(modify ?*f* n 2)", "[PRNTUTIL2]"),
        ("(duplicate ?*f* (n 2) (m) (n 3))", "[PRNTUTIL5]"),
    ] {
        for construct in [
            format!("(defrule r => {call})"),
            format!("(defrule r => (if FALSE then {call}))"),
            format!("(defrule r (test {call}) =>)"),
            format!("(defrule r (declare (salience {call})) =>)"),
            format!("(deffunction f () {call})"),
            format!("(defmethod g () {call})"),
            format!("(defglobal ?*g* = {call})"),
            format!("(deffacts d (o {call}))"),
            format!("(deftemplate u (slot v (default-dynamic {call})))"),
        ] {
            rejected(&format!("(defglobal ?*f* = 1){construct}"), diagnostic);
        }
    }
}

#[test]
fn only_a_top_level_command_may_name_a_fact_by_a_literal_index() {
    let mut engine = load("(deffacts d (t (n 1)))").unwrap();
    engine.reset().unwrap();
    engine.eval_str("(modify 1 (n 2))").unwrap();
    engine
        .load_str("(assert (o (modify 2 (n 3))))")
        .expect("the field of a top-level assertion is a top-level command");
    assert_eq!(engine.find_facts("o").unwrap().len(), 1);
    let error = engine
        .eval_str("(eval \"(modify 3 (n 4))\")")
        .unwrap_err()
        .to_string();
    assert!(error.contains("[TMPLTFUN1]"), "{error}");
}
