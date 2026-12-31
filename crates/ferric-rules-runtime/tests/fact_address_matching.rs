//! Address identity participates in ordinary fact matching without becoming an index.

use ferric_rules_core::{Fact, Value};
use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

fn run_clean(engine: &mut Engine) {
    let result = engine.run(RunLimit::Count(30)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty());
}

fn labels(engine: &Engine, relation: &str) -> Vec<String> {
    let mut labels: Vec<_> = engine
        .find_facts(relation)
        .unwrap()
        .into_iter()
        .map(|(_, fact)| {
            let Fact::Ordered(fact) = fact else {
                panic!("ordered result")
            };
            let Value::Symbol(symbol) = fact.fields[0] else {
                panic!("symbol result")
            };
            engine.resolve_core_symbol(symbol).unwrap().to_owned()
        })
        .collect();
    labels.sort();
    labels
}

#[test]
fn address_join_keys_and_duplicate_suppression_survive_target_replacement() {
    let mut engine = Engine::with_rules(
        r#"
        (deftemplate item (slot v))
        (defglobal ?*old* = FALSE ?*new* = FALSE)
        (deffacts seed (item (v 1)))
        (defrule capture (declare (salience 100)) =>
          (bind ?*old* (nth$ 1 (find-all-facts ((?f item)) TRUE)))
          (retract ?*old*)
          (assert (item (v 1)))
          (bind ?*new* (nth$ 1 (find-all-facts ((?f item)) TRUE)))
          (assert (identity ?*old*) (identity ?*old*)
                  (identity ?*new*) (identity ?*new*)
                  (identity (fact-index ?*new*)))
          (assert (left old ?*old*) (left new ?*new*)
                  (right old ?*old*) (right new ?*new*)
                  (blocked ?*old*) (current ?*new*))
          (printout t (eq ?*old* ?*new*) " " (fact-existp ?*old*) " " (fact-existp ?*new*) crlf))
        (defrule join (left ?label ?address) (right ?label ?address) => (assert (joined ?label)))
        (defrule negative (left ?label ?address) (not (blocked ?address)) => (assert (unblocked ?label)))
        (defrule existence (left ?label ?address) (exists (current ?address)) => (assert (current-label ?label)))
        (defrule type-safe-index (identity ?address) (current ?address) => (assert (same-identity yes)))
        "#,
    ).unwrap();
    run_clean(&mut engine);
    assert_eq!(engine.get_output("t"), Some("FALSE FALSE TRUE\n"));
    assert_eq!(engine.find_facts("identity").unwrap().len(), 3);
    assert_eq!(labels(&engine, "joined"), ["new", "old"]);
    assert_eq!(labels(&engine, "unblocked"), ["new"]);
    assert_eq!(labels(&engine, "current-label"), ["new"]);
    assert_eq!(engine.find_facts("same-identity").unwrap().len(), 1);

    // Removing the blocker changes negative matching even though its referent
    // has already gone; stored address identity remains an ordinary join key.
    let blocked = engine.find_facts("blocked").unwrap()[0].0;
    engine.retract(blocked).unwrap();
    run_clean(&mut engine);
    assert_eq!(labels(&engine, "unblocked"), ["new", "old"]);
}

#[test]
fn fact_address_defaults_are_dummy_values_and_multislots_start_empty() {
    let mut engine = Engine::with_rules(
        r#"
        (deftemplate holder (slot label) (slot ref (type FACT-ADDRESS))
                            (multislot refs (type FACT-ADDRESS)))
        (defrule seed (declare (salience 1)) => (assert (holder (label a)) (holder (label b))))
        (defmethod kind ((?value FACT-ADDRESS)) address)
        (defrule inspect (holder (label a) (ref ?a) (refs $?empty))
                         (holder (label b) (ref ?b)) =>
          (printout t ?a " " (eq ?a ?b) " " (kind ?a) " " (length$ ?empty) crlf)
          (assert (holder (label a))))
        "#,
    )
    .unwrap();
    run_clean(&mut engine);
    assert_eq!(
        engine.get_output("t"),
        Some("<Dummy Fact> TRUE address 0\n")
    );
    assert_eq!(
        engine.fact_count(),
        2,
        "duplicate dummy-valued facts are suppressed"
    );
    for (id, _) in engine.facts().unwrap() {
        assert!(
            matches!(engine.get_fact_slot_by_name(id, "ref").unwrap(), Value::FactAddress(address) if address.is_dummy())
        );
        assert!(
            matches!(engine.get_fact_slot_by_name(id, "refs").unwrap(), Value::Multifield(values) if values.is_empty())
        );
    }
}

#[test]
fn typed_address_slots_accept_real_addresses_and_reject_integer_indices() {
    let mut engine = Engine::with_rules(
        r"
        (deftemplate item (slot v))
        (deftemplate holder (slot ref (type FACT-ADDRESS)) (multislot refs (type FACT-ADDRESS)))
        (deffacts seed (item (v 1)))
        (defrule store ?f <- (item) =>
          (assert (holder (ref ?f) (refs ?f ?f)))
          (printout t stored crlf)
          (assert (holder (ref (fact-index ?f))))
          (printout t unreachable crlf))
        ",
    )
    .unwrap();
    assert_eq!(
        engine.run(RunLimit::Count(10)).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert_eq!(engine.get_output("t"), Some("stored\n"));
    assert_eq!(
        engine.fact_count(),
        2,
        "failed typed assertion does not install a partial fact"
    );
    let holder = engine
        .facts()
        .unwrap()
        .find_map(|(id, fact)| {
            let Fact::Template(fact) = fact else {
                return None;
            };
            (engine.template_name_by_id(fact.template_id) == Some("holder")).then_some(id)
        })
        .unwrap();
    let address = engine.get_fact_slot_by_name(holder, "ref").unwrap();
    let Value::Multifield(fields) = engine.get_fact_slot_by_name(holder, "refs").unwrap() else {
        panic!("multislot")
    };
    assert_eq!(fields.len(), 2);
    assert!(fields.iter().all(|field| field.structural_eq(address)));
}

#[test]
fn unresolved_designators_return_false_before_the_slot_argument_is_evaluated() {
    // CLIPS 6.30 resolves the designator first: missing, negative, stale, and
    // wrong-type designators return FALSE (fact-index -1) without evaluating
    // the slot argument, and the rule continues.
    let mut engine = Engine::with_rules(
        r#"
        (deftemplate item (slot v))
        (deffacts seed (item (v 1)))
        (deffunction seven () 7)
        (deffunction slot-v () (printout t "evaluated|") v)
        (deffunction text () "x")
        (deffunction one () 1)
        (defrule inspect ?f <- (item) =>
          (printout t (fact-slot-value 9 v) " " (fact-slot-value -1 v) crlf)
          (printout t (fact-slot-value 9 (seven)) " " (fact-slot-value -1 (slot-v)) " "
                      (fact-slot-value (text) (slot-v)) crlf)
          (printout t (fact-existp (text)) " " (fact-relation (text)) " "
                      (fact-slot-names (text)) " " (fact-index (one)) crlf)
          (retract ?f)
          (printout t (fact-slot-value ?f (slot-v)) crlf)
          (printout t continued crlf))
        "#,
    )
    .unwrap();
    run_clean(&mut engine);
    assert_eq!(
        engine.get_output("t"),
        Some("FALSE FALSE\nFALSE FALSE FALSE\nFALSE FALSE FALSE -1\nFALSE\ncontinued\n")
    );
}

#[test]
fn invalid_slots_and_slot_argument_types_on_live_facts_still_stop() {
    for expression in ["(fact-slot-value 1 absent)", "(fact-slot-value 1 (seven))"] {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(&format!(
                "(deftemplate item (slot v))
             (deffacts seed (item (v 1)))
             (deffunction seven () 7)
             (defrule inspect => (printout t before) {expression} (printout t after))"
            ))
            .unwrap();
        engine.reset().unwrap();
        assert_eq!(
            engine.run(RunLimit::Count(10)).unwrap().halt_reason,
            HaltReason::ActionError,
            "{expression}"
        );
        assert_eq!(engine.get_output("t"), Some("before"), "{expression}");
        assert_eq!(engine.fact_count(), 1);
    }
}

/// Rules over `(item ?n)`, whose addresses `holder` and `row` facts store.
const ADDRESS_JOINS: &str = r#"
    (defrule held (declare (salience 5))
      ?f <- (item ?n) (holder ?f) => (printout t "held " ?n crlf))
    (defrule free (declare (salience 4))
      ?f <- (item ?n) (not (holder ?f)) => (printout t "free " ?n crlf))
    (defrule listed (declare (salience 3))
      ?f <- (item ?n) (exists (row $? ?f $?)) => (printout t "listed " ?n crlf))
    (defrule spare (declare (salience 2))
      ?f <- (item ?n) (row $? ?r&~?f&:(neq ?r none) $?) => (printout t "spare " ?n crlf))
    (defrule loose (declare (salience 1))
      ?f <- (item ?n) (not (and (holder ?f) (row $? ?f $?))) => (printout t "loose " ?n crlf))
"#;

/// Working-memory changes, each with what [`ADDRESS_JOINS`] prints after it.
const ADDRESS_STEPS: [(&str, &str); 8] = [
    ("(bind ?*a* (assert (item 1)))", "free 1\nloose 1\n"),
    ("(bind ?*b* (assert (item 2)))", "free 2\nloose 2\n"),
    ("(assert (holder ?*a*))", "held 1\n"),
    ("(assert (row none ?*a*))", "listed 1\nspare 2\n"),
    ("(retract ?*a*)", ""),
    // An equal fact is another one, which the stored addresses do not name.
    (
        "(bind ?*a* (assert (item 1)))",
        "free 1\nspare 1\nloose 1\n",
    ),
    ("(assert (row ?*b* none))", "listed 2\nspare 1\n"),
    ("(assert (holder ?*b*))", "held 2\n"),
];

fn verify_address_steps(rules_before: usize, mut between: impl FnMut(&mut Engine)) {
    let mut engine = Engine::with_rules("(defglobal ?*a* = none ?*b* = none)").unwrap();
    // Shares the first pattern, so that a late rule finds its matches.
    engine
        .load_str("(defrule never (item ?x) (item ?y) (never) =>)")
        .unwrap();
    let mut late = Vec::new();
    for (index, (step, expected)) in ADDRESS_STEPS.into_iter().enumerate() {
        if index == rules_before {
            engine.load_str(ADDRESS_JOINS).unwrap();
            run_clean(&mut engine);
            let output = engine.get_output("t").unwrap_or_default();
            late = output.lines().map(str::to_owned).collect();
            between(&mut engine);
        }
        engine.clear_output_channel("t");
        engine.eval_str(step).unwrap();
        between(&mut engine);
        run_clean(&mut engine);
        between(&mut engine);
        if index >= rules_before {
            let output = engine.get_output("t").unwrap_or_default();
            assert_eq!(output, expected, "{step} after rules at {rules_before}");
        }
        engine.debug_assert_consistency();
    }
    // CLIPS takes the matches that a late rule finds from hash tables keyed by
    // the addresses, so their order within one rule means nothing.
    late.sort_unstable();
    let expected: &[&str] = match rules_before {
        0 => &[],
        2 => &["free 1", "free 2", "loose 1", "loose 2"],
        4 => &["free 2", "held 1", "listed 1", "loose 2", "spare 2"],
        5 => &["free 2", "loose 2", "spare 2"],
        6 => &[
            "free 1", "free 2", "loose 1", "loose 2", "spare 1", "spare 2",
        ],
        _ => unreachable!(),
    };
    assert_eq!(late, expected, "rules at {rules_before}");
    // Working memory starts over, and the global still names an old fact.
    engine.reset().unwrap();
    engine.clear_output_channel("t");
    engine.eval_str("(assert (item 3))").unwrap();
    run_clean(&mut engine);
    assert_eq!(engine.get_output("t"), Some("free 3\nloose 3\n"));
}

#[test]
fn addresses_join_across_late_rules_retraction_and_reset() {
    for rules_before in [0, 2, 4, 5, 6] {
        verify_address_steps(rules_before, |_| {});
    }
}

#[cfg(feature = "serde")]
#[test]
fn addresses_join_in_an_engine_restored_at_any_point() {
    use ferric_rules_runtime::SerializationFormat;
    for rules_before in [0, 2, 4, 5, 6] {
        for &format in SerializationFormat::ALL {
            verify_address_steps(rules_before, |engine| {
                let bytes = engine.serialize(format).unwrap();
                *engine = Engine::deserialize(&bytes, format).unwrap();
            });
        }
    }
}

/// A new engine has no `initial-fact`. A fact that is asserted before the first load gives
/// it one comes first, but has the index 1.
#[cfg(feature = "serde")]
#[test]
fn addresses_of_facts_older_than_the_initial_fact_join_after_a_restore() {
    use ferric_rules_runtime::SerializationFormat;

    let rules = [
        "(defrule keep ?f <- (item ?) => (assert (holder ?f)))",
        "(defrule join ?f <- (item ?) (holder ?f) => (printout t ?f crlf))",
        "(defrule none ?f <- (item ?) (not (holder ?f)) => (printout t none crlf))",
        "(defrule initial ?f <- (initial-fact) (holder ~?f) (not (holder ?f)) =>
           (printout t ?f crlf))",
    ];
    for restore_with in [None]
        .into_iter()
        .chain(SerializationFormat::ALL.iter().copied().map(Some))
    {
        let mut engine = Engine::new(EngineConfig::default());
        let restore = |engine: &mut Engine| {
            if let Some(format) = restore_with {
                let bytes = engine.serialize(format).unwrap();
                *engine = Engine::deserialize(&bytes, format).unwrap();
            }
        };
        engine.assert_ordered("item", 1_i64).unwrap();
        for rule in rules {
            restore(&mut engine);
            engine.load_str(rule).unwrap();
        }
        for fired in [1, 1, 1, 1, 0] {
            restore(&mut engine);
            let result = engine.run(RunLimit::Count(1)).unwrap();
            assert_eq!(result.rules_fired, fired, "{restore_with:?}");
        }
        assert_eq!(
            engine.get_output("t"),
            Some("none\n<Fact-1>\n<Fact-0>\n"),
            "{restore_with:?}"
        );
    }
}

#[test]
fn an_address_kept_across_a_reset_joins_none_of_the_new_facts() {
    let mut engine = Engine::with_rules(
        r#"
        (defglobal ?*now* = none)
        (deffacts seed (item 1))
        (defrule same ?f <- (item ?n) (kept ?f) => (printout t "same " ?n crlf))
        (defrule other ?f <- (item ?n) (kept ~?f) => (printout t "other " ?n crlf))
        "#,
    )
    .unwrap();
    engine
        .eval_str("(bind ?*now* (nth$ 1 (find-fact ((?f item)) TRUE)))")
        .unwrap();
    // The value that a defglobal has when it is defined survives a reset.
    engine.load_str("(defglobal ?*kept* = ?*now*)").unwrap();
    for expected in ["same 1\n", "other 1\n"] {
        engine.eval_str("(assert (kept ?*kept*))").unwrap();
        run_clean(&mut engine);
        assert_eq!(engine.get_output("t"), Some(expected));
        engine.reset().unwrap();
    }
}

#[test]
fn a_test_against_the_own_address_keeps_the_join_of_the_pattern_apart() {
    // Both tests always hold. CLIPS 6.30 orders the ties the same with either.
    for test in ["~?f", "~none"] {
        let mut engine = Engine::with_rules(&format!(
            r#"
            (deffacts seed (i 1) (i 2) (go))
            (defrule tested ?f <- (i ?n&{test}) (go) => (printout t "tested " ?n crlf))
            (defrule plain (i ?n) (go) => (printout t "plain " ?n crlf))
            (defrule tested-too ?f <- (i ?n&{test}) (go) => (printout t "too " ?n crlf))
            "#
        ))
        .unwrap();
        run_clean(&mut engine);
        assert_eq!(
            engine.get_output("t"),
            Some("tested 1\ntoo 1\ntested 2\ntoo 2\nplain 1\nplain 2\n"),
            "{test}"
        );
    }
}
