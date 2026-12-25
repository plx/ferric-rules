//! Defglobal initializers run when their global is defined and at every reset.
use ferric_rules_runtime::{Engine, EngineConfig, EngineError, RunLimit, Value};

fn partial_load() -> Engine {
    let mut engine = Engine::new(EngineConfig::default());
    let errors = engine
        .load_str(include_str!("fixtures/global_incremental_failure.clp"))
        .unwrap_err();
    assert_eq!(
        errors.len(),
        1,
        "only the divide-by-zero initializer should fail: {errors:?}"
    );
    assert!(errors[0].to_string().contains("bad"));
    for (name, expected) in [
        ("first", 1),
        ("second", 2),
        ("following", 4),
        ("last", 7),
        ("answer", 14),
    ] {
        assert!(
            matches!(engine.get_global(name), Some(Value::Integer(value)) if *value == expected),
            "{name}"
        );
    }
    assert!(engine.get_global("bad").is_none());
    engine
}

#[test]
fn failed_initializer_preserves_earlier_globals_and_following_constructs() {
    let mut engine = partial_load();
    engine.reset().unwrap();
    engine.set_focus("USE").unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.get_output("t"), Some("14\n"));
}

#[cfg(feature = "serde")]
#[test]
fn partial_global_load_snapshots_resume_with_consistent_module_metadata() {
    use ferric_rules_runtime::SerializationFormat;
    let engine = partial_load();
    for &format in SerializationFormat::ALL {
        let bytes = engine.serialize(format).unwrap();
        let mut restored = Engine::deserialize(&bytes, format).unwrap();
        restored.reset().unwrap();
        restored.set_focus("USE").unwrap();
        assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(restored.get_output("t"), Some("14\n"));
    }
}

/// Issue #451: both evaluations of an initializer print, a failed one included.
#[test]
fn initializer_output_is_written_at_load_and_at_every_reset() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            r#"(deffunction note (?x) (printout t "note " ?x crlf) ?x)
               (defglobal ?*x* = (format t "init%n") ?*y* = (note 1))"#,
        )
        .unwrap();
    assert_eq!(engine.get_output("t"), Some("init\nnote 1\n"));
    assert!(engine
        .load_str(r#"(defglobal ?*z* = (progn (printout t "bad" crlf) (/ 1 0)))"#)
        .is_err());
    assert_eq!(engine.get_output("t"), Some("init\nnote 1\nbad\n"));
    engine
        .load_str(r#"(defrule show => (printout t "x=[" ?*x* "]" crlf))"#)
        .unwrap();
    for _ in 0..2 {
        // The host reset clears earlier output before the initializers run.
        engine.reset().unwrap();
        assert_eq!(engine.get_output("t"), Some("init\nnote 1\n"));
        engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(engine.get_output("t"), Some("init\nnote 1\nx=[init\n]\n"));
    }
}

#[test]
fn an_rhs_reset_writes_initializer_output_in_order() {
    let mut engine = Engine::with_rules(
        r#"(defglobal ?*tag* = (progn (printout t "[init]") (gensym*)))
           (deffacts start (go))
           (defrule again (go) => (undeffacts start)
              (printout t ?*tag* " before") (reset) (printout t "after " ?*tag*))"#,
    )
    .unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(
        engine.get_output("t"),
        Some("[init]gen2 before[init]after gen3")
    );
}

/// CLIPS 6.30 stops the reset at the failing initializer: that global becomes
/// FALSE, later ones keep their current values, and nothing else is asserted
/// or matched.
#[test]
fn a_failing_initializer_stops_the_reset() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            r#"(defglobal ?*divisor* = 1)
               (deffunction ratio () (div 10 ?*divisor*))
               (defglobal ?*first* = 1 ?*bad* = (ratio) ?*last* = 9)
               (deffacts seed (item))
               (defrule startup =>
                 (bind ?*first* 2) (bind ?*bad* 2) (bind ?*last* 2))
               (defrule none (not (blocker)) => (printout t "none" crlf))"#,
        )
        .unwrap();
    engine.reset().unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
    engine.load_str("(defglobal ?*divisor* = 0)").unwrap();

    let error = engine.reset().unwrap_err();
    assert!(
        matches!(&error, EngineError::GlobalInitialization { global, .. } if global == "bad"),
        "{error}"
    );
    let is_integer = |name: &str, expected: i64| matches!(engine.get_global(name), Some(Value::Integer(value)) if *value == expected);
    assert!(is_integer("first", 1));
    assert!(is_integer("last", 2));
    assert!(
        matches!(engine.get_global("bad"), Some(Value::Symbol(symbol))
        if engine.resolve_core_symbol(*symbol) == Some("FALSE"))
    );
    assert_eq!(engine.current_module(), "MAIN");
    assert!(engine.fact_listing().is_empty());
    assert_eq!(engine.agenda_len(), 0);
    engine.debug_assert_consistency();

    // Working memory stays usable, and facts are numbered from f-0.
    let fact = engine.assert_ordered("item", ()).unwrap();
    assert_eq!(engine.public_fact_index(fact), Some(0));
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 0);

    engine.load_str("(defglobal ?*divisor* = 2)").unwrap();
    engine.reset().unwrap();
    assert!(matches!(engine.get_global("bad"), Some(Value::Integer(5))));
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
}

/// CLIPS 6.30 keeps every deffacts as it is while a reset runs, including one
/// that the reset itself has defined.
#[test]
fn a_reset_refuses_to_replace_a_deffacts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("seeds.clp");
    std::fs::write(
        &path,
        "(deffacts seed (item loaded))
         (deffacts late (late first))
         (deffacts late (late second))",
    )
    .unwrap();
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str(&format!(
            r#"(deffacts seed (item old))
               (defglobal ?*resetting* = FALSE)
               (defglobal
                 ?*built* = (if ?*resetting* then (build "(deffacts seed (item new))") else none)
                 ?*loaded* = (if ?*resetting* then (load {path:?}) else none))
               (defglobal ?*resetting* = TRUE)"#
        ))
        .unwrap();
    for refused_late in 1..=2 {
        engine.reset().unwrap();
        let refused = |name: &str| {
            format!("[CSTRCPSR4] Cannot redefine deffacts {name} while it is in use.\n")
        };
        assert_eq!(
            engine.get_output("werror").unwrap(),
            refused("seed").repeat(2) + &refused("late").repeat(refused_late)
        );
        for (relation, expected) in [("item", "old"), ("late", "first")] {
            let facts = engine.eval_str(&format!(
                "(length$ (find-all-facts ((?f {relation})) (eq ?f:implied (create$ {expected}))))"
            ));
            assert!(matches!(facts, Ok(Value::Integer(1))), "{facts:?}");
            assert_eq!(engine.find_facts(relation).unwrap().len(), 1);
        }
        for global in ["built", "loaded"] {
            assert!(
                matches!(engine.get_global(global), Some(Value::Symbol(symbol))
                    if engine.resolve_core_symbol(*symbol) == Some("FALSE")),
                "{global}"
            );
        }
    }
    // Outside a reset the same definition replaces the old one.
    engine
        .load_str("(deffacts seed (item new) (item newer))")
        .unwrap();
    engine.load_str("(defglobal ?*resetting* = FALSE)").unwrap();
    engine.reset().unwrap();
    assert_eq!(engine.find_facts("item").unwrap().len(), 2);
}

#[cfg(feature = "serde")]
#[test]
fn a_stopped_reset_survives_a_snapshot() {
    use ferric_rules_runtime::SerializationFormat;
    let mut engine = Engine::with_rules(
        "(defglobal ?*divisor* = 1 ?*bad* = (div 10 ?*divisor*))
         (deffacts seed (item))
         (defrule start =>)
         (defrule none (not (blocker)) =>)
         (defrule every (forall (item) (blocker)) =>)",
    )
    .unwrap();
    engine.load_str("(defglobal ?*divisor* = 0)").unwrap();
    engine.reset().unwrap_err();
    for &format in SerializationFormat::ALL {
        let bytes = engine.serialize(format).unwrap();
        let mut restored = Engine::deserialize(&bytes, format).unwrap();
        assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
        let fact = restored.assert_ordered("item", ()).unwrap();
        assert_eq!(restored.public_fact_index(fact), Some(0));
        restored.load_str("(defglobal ?*divisor* = 2)").unwrap();
        restored.reset().unwrap();
        assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
    }
}

/// CLIPS asserts what the initializers assert before the initial fact, and
/// matches the rules that need no fact only afterwards.
#[test]
fn facts_asserted_by_initializers_match_before_the_rules_that_need_none() {
    let mut engine = Engine::with_rules(
        r#"(defglobal ?*f* = (assert (item 1)))
           (deffacts seed (item 2))
           (defrule start => (printout t "start " (fact-index ?*f*) crlf))
           (defrule any ?f <- (item ?x) => (printout t "item " ?x " f-" (fact-index ?f) crlf))
           (defrule initial ?f <- (initial-fact) => (printout t "initial f-" (fact-index ?f) crlf))"#,
    )
    .unwrap();
    for _ in 0..2 {
        engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(
            engine.get_output("t"),
            Some("item 2 f-2\ninitial f-1\nstart 0\nitem 1 f-0\n")
        );
        engine.reset().unwrap();
    }
}

/// Rules that start with a negation match once, after all initializers, also if
/// one of these has asserted and retracted what would block them. A reset that
/// stops in between leaves nothing recorded for them.
#[cfg(feature = "serde")]
#[test]
fn blockers_that_come_and_go_before_the_first_match_leave_no_trace() {
    use ferric_rules_runtime::SerializationFormat;
    let mut engine = Engine::with_rules(
        "(defrule none (not (blocker ?)) =>)
         (defrule none-1 (not (blocker 1)) =>)
         (defrule none-2 (not (blocker 2)) =>)
         (defglobal ?*divisor* = 1)
         (defglobal ?*first* = (assert (blocker 1)))
         (defglobal ?*second* = (progn (assert (blocker 2)) (retract ?*first*)))
         (defglobal ?*last* = (div 1 ?*divisor*))",
    )
    .unwrap();
    engine.debug_assert_consistency();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    engine.load_str("(defglobal ?*divisor* = 0)").unwrap();
    engine.reset().unwrap_err();
    engine.debug_assert_consistency();
    for &format in SerializationFormat::ALL {
        let bytes = engine.serialize(format).unwrap();
        let mut restored = Engine::deserialize(&bytes, format).unwrap();
        assert_eq!(restored.agenda_len(), 0);
        restored.load_str("(defglobal ?*divisor* = 1)").unwrap();
        restored.reset().unwrap();
        let bytes = restored.serialize(format).unwrap();
        let mut restored = Engine::deserialize(&bytes, format).unwrap();
        assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    }
}

/// A condition error on the fact of an initializer ends the reset before the rules
/// that start with a negation match. They wait for the next reset then, whatever
/// becomes of the facts that would block them, and the engine can be saved.
#[cfg(feature = "serde")]
#[test]
fn a_reset_that_an_error_cuts_short_can_be_saved() {
    use ferric_rules_runtime::SerializationFormat;
    for &format in SerializationFormat::ALL {
        let save = |engine: Engine| {
            engine.debug_assert_consistency();
            let bytes = engine.serialize(format).unwrap();
            Engine::deserialize(&bytes, format).unwrap()
        };
        let mut engine = Engine::with_rules(
            "(defglobal ?*tests* = 0)
             (deffunction tested () (bind ?*tests* (+ ?*tests* 1)) TRUE)
             (defglobal ?*blocker* = (assert (a)))
             (defrule plain (not (a)) =>)
             (defrule tested (not (a)) (test (tested)) =>)
             (defrule group (not (and (a) (a))) (test (tested)) =>)
             (defrule erring (c ?x&:(> (div 1 ?x) 0)) =>)
             (defglobal ?*last* = (assert (c 0)))",
        )
        .unwrap();
        engine.reset().unwrap();
        assert_eq!(engine.action_diagnostics().len(), 1);
        assert_eq!(engine.fact_count(), 2);
        for change in ["(retract 0)", "(assert (a))", "(retract 2)"] {
            engine = save(engine);
            engine.eval_str(change).unwrap();
            assert_eq!(engine.agenda_len(), 0, "{change}");
        }
        engine = save(engine);
        engine.load_str("(defglobal ?*last* = 1)").unwrap();
        engine.reset().unwrap();
        engine = save(engine);
        assert_eq!(engine.agenda_len(), 0);
        engine.eval_str("(retract 0)").unwrap();
        engine = save(engine);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 3);
    }
}

/// If the test CE after a leading negation fails as a reset comes to the rule, no fact
/// blocks or releases it before the next reset, also not the one that an initializer had
/// asserted by then.
#[test]
fn a_reset_leaves_a_negation_alone_whose_test_fails() {
    let limit = std::num::NonZeroUsize::new(100);
    for limit in [None, limit] {
        let mut config = EngineConfig::utf8();
        config.max_partial_matches = limit;
        let mut engine = Engine::with_rules_config(
            "(defglobal ?*level* = 0)
             (deffunction high () (> ?*level* 0))
             (defglobal ?*first* = (assert (alarm 0)))
             (defrule one (not (alarm ?)) (test (high)) =>)
             (defrule tested (not (and (alarm ?x) (test (>= ?*level* ?x)))) (test (high)) =>)
             (defrule group (not (and (alarm ?x) (alarm ?x))) (test (high)) =>)
             (defrule all (forall (alarm ?x) (seen ?x)) (test (high)) =>)",
            config,
        )
        .unwrap();
        let save = |engine: Engine| {
            engine.debug_assert_consistency();
            #[cfg(feature = "serde")]
            let engine = {
                let format = ferric_rules_runtime::SerializationFormat::Cbor;
                let bytes = engine.serialize(format).unwrap();
                Engine::deserialize(&bytes, format).unwrap()
            };
            engine
        };
        engine.reset().unwrap();
        for change in [
            "(assert (alarm 1))",
            "(bind ?*level* 5)",
            "(retract 0)",
            "(assert (alarm 2))",
            "(retract 2)",
            "(retract 3)",
        ] {
            engine = save(engine);
            engine.eval_str(change).unwrap();
            assert_eq!(engine.agenda_len(), 0, "{change}");
        }
        engine.load_str("(defglobal ?*level* = 1)").unwrap();
        engine.reset().unwrap();
        engine = save(engine);
        assert_eq!(engine.agenda_len(), 0, "the fact of the initializer blocks");
        engine.eval_str("(retract 0)").unwrap();
        engine = save(engine);
        assert_eq!(engine.agenda_len(), 4);
    }
}
