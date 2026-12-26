//! Loading a template must not reinterpret an existing ordered relation.
use ferric_rules_runtime::{Engine, EngineConfig, RunLimit, Value};

fn rejects_template(engine: &mut Engine, name: &str) {
    let errors = engine
        .load_str(&format!("(deftemplate {name} (slot x))"))
        .expect_err("a live ordered identity must remain ordered");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("ordered relation is in use")),
        "{errors:?}"
    );
}

#[test]
fn later_template_cannot_reinterpret_an_installed_rhs_assertion() {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str("(defrule make => (assert (item 1)))")
        .unwrap();
    rejects_template(&mut engine, "item");
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert!(engine.action_diagnostics().is_empty());
    let facts = engine.find_facts("item").unwrap();
    assert_eq!(facts.len(), 1);
    assert!(
        matches!(facts[0].1, ferric_rules_core::Fact::Ordered(fact) if matches!(fact.fields.as_slice(), [Value::Integer(1)]))
    );
}

#[test]
fn current_facts_seeds_and_unmatched_ordered_patterns_keep_their_identity() {
    for source in [
        "(assert (item 1))",
        "(deffacts seed (item 1))",
        "(defrule match (item ?x) => (assert (matched ?x)))",
        "(defrule absent (not (item ?)) =>)",
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str(source).unwrap();
        rejects_template(&mut engine, "item");
        engine
            .assert_ordered("item", vec![Value::Integer(2)])
            .unwrap();
        engine.run(RunLimit::Unlimited).unwrap();
        assert!(engine.action_diagnostics().is_empty(), "{source}");
        #[cfg(debug_assertions)]
        engine.debug_assert_consistency();
    }
}

#[test]
fn earlier_constructs_in_one_load_keep_ordered_classification() {
    for source in [
        "(defrule make => (assert (item 1)))",
        "(defrule match (item ?x) =>)",
        "(deffacts seed (item 1))",
        "(assert (item 1))",
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        let errors = engine
            .load_str(&format!("{source} (deftemplate item (slot x))"))
            .unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains("ordered relation is in use")),
            "{source}: {errors:?}"
        );
        engine.run(RunLimit::Unlimited).unwrap();
        assert!(engine.action_diagnostics().is_empty(), "{source}");
        assert!(!engine.templates().contains(&"item"));
    }
}

#[test]
fn callable_and_nested_rhs_assertions_cannot_be_reinterpreted() {
    for source in [
        "(deffunction make () (assert (item 1)))",
        "(defgeneric make) (defmethod make () (assert (item 1)))",
        "(defrule make => (if TRUE then (assert (item 1))))",
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str(source).unwrap();
        rejects_template(&mut engine, "item");
    }
}

#[test]
fn reserved_initial_identity_cannot_be_shadowed_even_before_first_load() {
    let mut engine = Engine::new(EngineConfig::utf8());
    rejects_template(&mut engine, "initial-fact");
    engine
        .load_str("(defrule boot (initial-fact) => (assert (started)))")
        .unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.find_facts("started").unwrap().len(), 1);
}

#[test]
fn unrelated_and_already_explicit_template_identities_still_work() {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str("(defrule ordered => (assert (item 1))) (deftemplate other (slot x))")
        .unwrap();
    engine
        .load_str(
            "(defmodule A) (deftemplate item (slot x)) (defrule make => (assert (item (x 2))))",
        )
        .unwrap();
    // The relation of MAIN and the deftemplate of A are apart.
    engine.push_focus("A").unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.fact_count(), 2);
    assert_eq!(engine.find_facts("item").unwrap().len(), 1);
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str("(defmodule A) (deftemplate item (slot x)) (defrule make => (assert (item (x 2)))) (defmodule B) (deftemplate B::item (slot y))").unwrap();
    assert!(engine.action_diagnostics().is_empty());
}

/// CLIPS refuses every module qualifier in a pattern or fact. Ferric accepts one that names
/// a deftemplate.
#[test]
fn qualified_ordered_references_are_refused_and_declare_nothing() {
    for source in [
        "(defrule make => (assert (MAIN::item 1)))",
        "(defrule make => (printout t (assert (a) (MAIN::item (x 1)))))",
        "(deffunction make () (assert (MAIN::item 1)))",
        "(defmethod make () (if TRUE then (assert (MAIN::item 1))))",
        "(defmethod make ((?x (assert (MAIN::item 1)))) 1)",
        "(defglobal ?*g* = (assert (MAIN::item 1)))",
        "(defrule r (declare (salience (progn (assert (MAIN::item 1)) 1))) =>)",
        "(defrule r (test (assert (MAIN::item 1))) =>)",
        "(deftemplate other (slot x (default (assert (MAIN::item 1)))))",
        "(deftemplate other (slot x (default-dynamic (assert (MAIN::item 1)))))",
        "(defrule match (MAIN::item ?x) =>)",
        "(defrule match (a) (not (and (a) (exists (or (b) (MAIN::item ?x))))) =>)",
        "(defrule match ?f <- (MAIN::item (x ?x)) =>)",
        "(deffacts seed (MAIN::item 1))",
        "(deffacts seed (MAIN::item (x 1)))",
        "(deffacts seed (a (assert (MAIN::item 1))))",
        "(assert (MAIN::item 1))",
        "(assert (a (assert (MAIN::item 1))))",
        "(assert (item::))",
        "(assert (::item 1))",
        "(assert (a::b::c 1))",
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        let errors = engine.load_str(source).unwrap_err();
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert!(
            errors[0]
                .to_string()
                .contains("[MODULDEF1] Illegal use of the module specifier. at line 1"),
            "{source}: {errors:?}"
        );
        assert_eq!(engine.facts().unwrap().count(), 0, "{source}");
        engine
            .load_str("(deftemplate MAIN::item (slot x))")
            .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
        // Now the name is a template's, if the source has its slots.
        if source.contains("(x 1)") || source.contains("(x ?x)") {
            engine
                .load_str(source)
                .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
        }
    }

    // A template that the module cannot see is reported as such.
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str("(defmodule A) (deftemplate item (slot x)) (defmodule B)")
        .unwrap();
    for source in [
        "(defrule make => (assert (A::item (x 1))))",
        "(defrule match (A::item (x 1)) =>)",
        "(deffacts seed (A::item (x 1)))",
    ] {
        let error = engine.load_str(source).unwrap_err()[0].to_string();
        assert!(error.contains("is not visible from module `B`"), "{error}");
    }

    // The host may name the module of a relation.
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .assert_ordered("MAIN::item", vec![Value::Integer(1)])
        .unwrap();
    rejects_template(&mut engine, "MAIN::item");
    engine
        .load_str("(defrule see (item ?x) => (printout t ?x crlf))")
        .unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.get_output("t"), Some("1\n"));
}
