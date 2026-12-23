//! Fact addresses keep their type and captured identity across RHS operations.

use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

fn run(source: &str) -> Engine {
    let mut engine = Engine::new(EngineConfig::default());
    engine.load_str(source).unwrap();
    engine.reset().unwrap();
    let result = engine.run(RunLimit::Count(20)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty());
    engine
}

#[test]
fn pattern_and_query_members_emit_the_same_typed_addresses() {
    let engine = run(r#"
        (deftemplate item (slot v))
        (deffacts seed (item (v 1)) (item (v 2)))
        (defrule inspect ?f <- (item (v 1)) =>
          (printout t ?f " " (integerp ?f) " " (numberp ?f) crlf)
          (printout t (find-all-facts ((?g item)) TRUE) crlf)
          (do-for-fact ((?g item)) (= ?g:v 1)
            (printout t ?g " " (eq ?f ?g) crlf)))
        "#);
    assert_eq!(
        engine.get_output("t"),
        Some("<Fact-1> FALSE FALSE\n(<Fact-1> <Fact-2>)\n<Fact-1> TRUE\n")
    );
}

#[test]
fn delayed_query_addresses_retain_metadata_after_prior_body_retractions() {
    let engine = run(r#"
        (deftemplate item (slot v))
        (deffacts seed (item (v 1)) (item (v 2)))
        (defrule inspect =>
          (delayed-do-for-all-facts ((?g item)) TRUE
            (printout t ?g ":" ?g:v "|")
            (do-for-all-facts ((?h item)) TRUE (retract ?h))
            (printout t ?g ":" ?g:v ":" (fact-existp ?g) crlf)))
        "#);
    assert_eq!(
        engine.get_output("t"),
        Some("<Fact-1>:1|<Fact-1>:1:FALSE\n<Fact-2>:2|<Fact-2>:2:FALSE\n")
    );
    assert_eq!(engine.fact_count(), 0);
}

#[test]
fn missing_negative_and_raw_key_integers_do_not_retract_a_fact_or_stop_the_rule() {
    let engine = run(r#"
        (defglobal ?*evaluations* = 0)
        (deffacts seed (item 7))
        (defrule inspect (item ?value) =>
          (retract 9 -1 4294967298)
          (printout t (fact-existp 1) " " (fact-relation 4294967298) crlf)
          (retract 9 (bind ?*evaluations* (+ ?*evaluations* 1)) -1)
          (printout t (fact-existp 1) " " ?*evaluations* " continued" crlf))
        "#);
    assert_eq!(
        engine.get_output("t"),
        Some("TRUE FALSE\nFALSE 1 continued\n")
    );
    // Each notice CLIPS prints for these designators; `fact-relation` reports
    // no missing index.
    assert_eq!(
        engine.get_output("werror"),
        Some(
            "[PRNTUTIL1] Unable to find fact f-9.\n\
             [ARGACCES5] Function retract expected argument #2 to be of type \
             fact-address, fact-index, or the symbol *\n\
             [PRNTUTIL1] Unable to find fact f-9.\n\
             [ARGACCES5] Function retract expected argument #3 to be of type \
             fact-address, fact-index, or the symbol *\n"
        )
    );
    assert_eq!(engine.fact_count(), 0);
}

#[test]
fn missing_mutation_indices_and_negative_retract_indices_continue_the_rule() {
    // CLIPS 6.30: a missing index makes modify/duplicate a no-op without
    // evaluating the overrides; a negative retract index stops that retract
    // before later targets are evaluated, and the rule continues.
    let engine = run(r#"
        (deftemplate item (slot value))
        (deffacts seed (item (value 1)))
        (deffunction boom () (printout t "evaluated|") 1)
        (defrule inspect ?f <- (item (value 1)) =>
          (bind ?i 9)
          (modify ?i (value (boom)))
          (duplicate ?i (value (boom)))
          (retract -1 ?f (boom))
          (printout t (fact-existp ?f) ":continued" crlf))
        "#);
    assert_eq!(engine.get_output("t"), Some("TRUE:continued\n"));
    assert_eq!(
        engine.get_output("werror"),
        Some(
            "[PRNTUTIL1] Unable to find fact f-9.\n\
             [PRNTUTIL1] Unable to find fact f-9.\n\
             [ARGACCES5] Function retract expected argument #1 to be of type \
             fact-address, fact-index, or the symbol *\n"
        )
    );
    assert_eq!(engine.fact_count(), 1);
}

#[test]
fn fact_functions_report_bad_designators_on_werror_and_continue() {
    // CLIPS 6.30 output: only fact-slot-names and fact-slot-value report a
    // missing index, no function reports a stale address, and the slot
    // argument of a failed fact-slot-value is not evaluated.
    let engine = run(r#"
        (deffacts seed (item 7))
        (deffunction inspect-designator (?d)
          (fact-existp ?d) (fact-relation ?d) (fact-slot-names ?d)
          (fact-slot-value ?d (progn (printout t "evaluated") implied))
          (fact-index ?d))
        (defrule inspect ?f <- (item ?) =>
          (retract ?f)
          (inspect-designator ?f)
          (printout werror "stale" crlf)
          (inspect-designator 9)
          (printout werror "missing" crlf)
          (inspect-designator "x"))
        "#);
    let typed = |function: &str, expected: &str| {
        format!("[ARGACCES5] Function {function} expected argument #1 to be of type {expected}\n")
    };
    assert_eq!(engine.get_output("t"), None);
    assert_eq!(
        engine.get_output("werror").unwrap(),
        [
            "stale\n".to_owned(),
            "[PRNTUTIL1] Unable to find fact f-9.\n".repeat(2),
            typed("fact-index", "fact-address"),
            "missing\n".to_owned(),
            typed("fact-existp", "fact-address or fact-index"),
            typed("fact-relation", "fact-address or fact-index"),
            typed("fact-slot-names", "fact-address or fact-index"),
            typed("fact-slot-value", "fact-address or fact-index"),
            typed("fact-index", "fact-address"),
        ]
        .concat()
    );
}

#[test]
fn negative_and_wrong_type_mutation_targets_still_stop_execution() {
    for action in [
        "(bind ?i -1) (modify ?i (value 2))",
        "(bind ?i -1) (duplicate ?i (value 2))",
        "(bind ?i \"x\") (modify ?i (value 2))",
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(&format!(
                "(deftemplate item (slot value))
                 (deffacts seed (item (value 1)))
                 (defrule inspect (item) => (printout t before) {action} (printout t after))"
            ))
            .unwrap();
        engine.reset().unwrap();
        assert_eq!(
            engine.run(RunLimit::Count(10)).unwrap().halt_reason,
            HaltReason::ActionError,
            "{action}"
        );
        assert_eq!(engine.get_output("t"), Some("before"), "{action}");
        assert_eq!(engine.fact_count(), 1);
        assert_eq!(engine.action_diagnostics().len(), 1);
    }
}

#[test]
fn wrong_type_retract_targets_stop_the_rule_after_retracting_later_targets() {
    // CLIPS 6.30 reports the wrong-type operand, keeps retracting the
    // remaining targets, and then halts the rule. A literal string operand is
    // rejected when the rule loads, so the string is computed.
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(deffacts seed (item))
             (defrule inspect ?f <- (item) =>
               (printout t before)
               (retract (str-cat \"not an address\") ?f)
               (printout t after))",
        )
        .unwrap();
    engine.reset().unwrap();
    assert_eq!(
        engine.run(RunLimit::Count(10)).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert_eq!(engine.get_output("t"), Some("before"));
    assert_eq!(engine.fact_count(), 0);
    assert_eq!(engine.action_diagnostics().len(), 1);
}

#[test]
fn wrong_type_retract_skips_later_user_callable_targets() {
    // After a wrong-type target, CLIPS 6.30 returns FALSE from later
    // deffunction and generic calls without running them, so their facts
    // stay; variable and builtin targets are still retracted.
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(deffacts seed (a) (b) (c) (d))
             (deffunction boom (?f) (printout t boom) ?f)
             (defgeneric gen)
             (defmethod gen ((?f FACT-ADDRESS)) (printout t gen) ?f)
             (defrule inspect ?a <- (a) ?b <- (b) ?c <- (c) =>
               (printout t before)
               (retract x (boom ?a) (MAIN::gen ?b) ?c (+ 0 4))
               (printout t after))",
        )
        .unwrap();
    engine.reset().unwrap();
    assert_eq!(
        engine.run(RunLimit::Count(10)).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert_eq!(engine.get_output("t"), Some("before"));
    for (relation, remaining) in [("a", 1), ("b", 1), ("c", 0), ("d", 0)] {
        assert_eq!(
            engine.find_facts(relation).unwrap().len(),
            remaining,
            "{relation}"
        );
    }
    assert_eq!(engine.action_diagnostics().len(), 1);
}

#[test]
fn save_facts_writes_address_spellings_as_strings() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("addresses.fct");
    let path_literal = format!("{:?}", path.to_string_lossy());
    let engine = run(&format!(
        "(deftemplate item (slot v))
         (deftemplate saved (slot address (type FACT-ADDRESS)))
         (deffacts seed (item (v 1)) (saved))
         (defrule save ?f <- (item) =>
           (assert (saved (address ?f)))
           (retract ?f)
           (save-facts {path_literal}))"
    ));
    assert_eq!(engine.fact_count(), 2);
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(saved.contains("(address \"<Fact-1>\")"), "{saved}");
    assert!(saved.contains("(address \"<Dummy Fact>\")"), "{saved}");
}
