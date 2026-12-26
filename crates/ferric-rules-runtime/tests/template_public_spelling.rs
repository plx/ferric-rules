//! Cross-module template identity must preserve the public name index.

use ferric_rules_core::Fact;
use ferric_rules_runtime::{Engine, EngineError, RunLimit, Value};

#[test]
fn conflicting_unqualified_template_is_rejected_without_changing_existing_state() {
    let mut engine = Engine::with_rules(
        "(defmodule A) (deftemplate item (slot left (type INTEGER)))
         (deffacts first (item (left 7)))
         (defrule observe (item (left ?value)) => (printout t ?value crlf))",
    )
    .unwrap();
    let original = engine.facts().unwrap().next().unwrap().0;
    let errors = engine
        .load_str("(defmodule B) (deftemplate item (slot right (type STRING)))")
        .unwrap_err();
    assert!(errors
        .iter()
        .any(|error| error.to_string().contains("module-qualified")));
    assert_eq!(engine.templates(), vec!["item"]);
    assert_eq!(engine.template_slot_names("item"), Some(vec!["left"]));
    assert!(matches!(
        engine.get_fact_slot_by_name(original, "left").unwrap(),
        Value::Integer(7)
    ));
    assert_eq!(engine.facts().unwrap().count(), 1);

    // The preceding defmodule is committed by incremental load. Its distinct
    // explicit template spelling is supported and cannot overwrite A's index.
    engine
        .load_str("(deftemplate B::item (slot right (type STRING))) (deffacts second (item (right \"B\")))")
        .unwrap();
    let mut templates = engine.templates();
    templates.sort_unstable();
    assert_eq!(templates, vec!["B::item", "item"]);
    assert_eq!(engine.template_slot_names("item"), Some(vec!["left"]));
    assert_eq!(engine.template_slot_names("B::item"), Some(vec!["right"]));
    engine.reset().unwrap();
    assert_eq!(engine.facts().unwrap().count(), 2);
    engine.set_focus("A").unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.get_output("t"), Some("7\n"));
}

#[cfg(feature = "serde")]
#[test]
fn rejected_spelling_and_distinct_qualified_templates_remain_persistable() {
    use ferric_rules_runtime::SerializationFormat;

    let mut engine = Engine::with_rules(
        "(defmodule A) (deftemplate item (slot left (type INTEGER)))
         (deffacts first (item (left 7)))
         (defrule observe (item (left ?value)) => (printout t ?value crlf))",
    )
    .unwrap();
    assert!(engine
        .load_str("(defmodule B) (deftemplate item (slot right))")
        .is_err());
    let after_rejection = engine.serialize(SerializationFormat::Cbor).unwrap();
    let restored = Engine::deserialize(&after_rejection, SerializationFormat::Cbor).unwrap();
    assert_eq!(restored.template_slot_names("item"), Some(vec!["left"]));
    assert_eq!(restored.facts().unwrap().count(), 1);

    engine
        .load_str("(deftemplate B::item (slot right (type STRING))) (deffacts second (item (right \"B\")))")
        .unwrap();
    engine.reset().unwrap();
    engine.set_focus("A").unwrap();
    let snapshot = engine.serialize(SerializationFormat::Cbor).unwrap();
    let mut restored = Engine::deserialize(&snapshot, SerializationFormat::Cbor).unwrap();
    assert_eq!(restored.templates().len(), 2);
    assert_eq!(restored.template_slot_names("item"), Some(vec!["left"]));
    assert_eq!(restored.template_slot_names("B::item"), Some(vec!["right"]));
    assert_eq!(restored.facts().unwrap().count(), 2);
    assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(restored.get_output("t"), Some("7\n"));
}

#[test]
fn programs_and_messages_give_the_plain_name() {
    for spelling in ["t", "A::t"] {
        let mut engine = Engine::with_rules(&format!(
            "(defmodule A) (deftemplate {spelling} (slot x (type INTEGER) (default ?NONE)))
             (deffacts A::d (t (x 1)))"
        ))
        .unwrap();
        engine.set_focus("A").unwrap();
        engine
            .eval_str("(printout t (fact-relation 1) crlf)")
            .unwrap();
        assert_eq!(engine.get_output("t"), Some("t\n"), "{spelling}");
        for (command, message) in [
            ("(fact-slot-value 1 y)", "in template `t`"),
            ("(modify 1 (y 1))", "in template `t`"),
            ("(modify 1 (x a))", "in template `t`"),
            ("(assert (t))", "in template `t` requires a value"),
            (
                "(deftemplate-slot-types A::t y)",
                "corresponding deftemplate t.",
            ),
        ] {
            let error = engine.eval_str(command).unwrap_err().to_string();
            assert!(error.contains(message), "{spelling} {command}: {error}");
        }
        // A host reads the name of the declaration.
        assert_eq!(engine.templates(), vec![spelling]);
    }
}

/// Assert a fact of the template that `name` means to a host. Return the module of the
/// template, or `None` if there is none.
fn owner_of(engine: &mut Engine, name: &str) -> Option<String> {
    let slots = engine
        .template_slot_names(name)
        .map(|slots| slots.into_iter().map(str::to_owned).collect::<Vec<_>>());
    match engine.assert_template_slots(name, [("x", 1_i64)]) {
        Ok(fact) => {
            assert_eq!(slots, Some(vec!["x".to_owned()]), "{name}");
            let Some(Fact::Template(fact)) = engine.get_fact(fact).unwrap() else {
                panic!("{name} asserted no template fact");
            };
            engine
                .template_module_name_by_id(fact.template_id)
                .map(str::to_owned)
        }
        Err(EngineError::TemplateNotFound(missing)) => {
            assert_eq!((missing.as_str(), slots), (name, None));
            None
        }
        Err(error) => panic!("{name}: {error}"),
    }
}

fn assert_owners(engine: &mut Engine, current: &str, owners: &[(&str, Option<&str>)]) {
    for (name, owner) in owners {
        assert_eq!(engine.current_module(), current);
        assert_eq!(
            owner_of(engine, name).as_deref(),
            *owner,
            "{name} in {current}"
        );
    }
}

#[test]
fn hosts_name_a_template_of_a_module_however_it_was_declared() {
    for spelling in ["t", "A::t"] {
        let mut engine = Engine::with_rules(&format!(
            "(defmodule A (export deftemplate t)) (deftemplate {spelling} (slot x))
             (defmodule B (import A deftemplate t))
             (defmodule C)"
        ))
        .unwrap();
        // The name of the declaration works everywhere, any other plain name where the
        // template is visible.
        let hidden = (spelling == "t").then_some("A");
        for (module, plain) in [("A", Some("A")), ("B", Some("A")), ("C", hidden)] {
            engine.set_focus(module).unwrap();
            assert_owners(
                &mut engine,
                module,
                &[
                    ("A::t", Some("A")),
                    ("t", plain),
                    // B imports the template and does not have it, as in CLIPS.
                    ("B::t", None),
                    ("NONE::t", None),
                    ("A::none", None),
                    ("A::t::t", None),
                ],
            );
        }
        // A plain name that is refused for an ordered fact means a template.
        engine.set_focus("B").unwrap();
        assert!(engine.assert_ordered("t", 1_i64).is_err());
        assert_eq!(owner_of(&mut engine, "t").as_deref(), Some("A"));
    }
}

#[test]
fn the_name_of_a_declaration_means_the_same_template_in_every_module() {
    let mut engine = Engine::with_rules(
        "(defmodule A) (deftemplate t (slot x)) (deftemplate A::u (slot x))
         (defmodule B) (deftemplate B::t (slot x)) (deftemplate B::u (slot x))",
    )
    .unwrap();
    for (module, u) in [("A", Some("A")), ("B", Some("B")), ("MAIN", None)] {
        engine.set_focus(module).unwrap();
        assert_owners(
            &mut engine,
            module,
            &[
                ("t", Some("A")),
                ("A::t", Some("A")),
                ("B::t", Some("B")),
                ("u", u),
                ("A::u", Some("A")),
                ("B::u", Some("B")),
            ],
        );
    }
}

/// The template that the message names if `name` is refused for an ordered fact.
fn conflicting_template(engine: &mut Engine, name: &str) -> String {
    let error = engine.assert_ordered(name, 1_i64).unwrap_err().to_string();
    let (_, template) = error
        .split_once("conflicts with the deftemplate `")
        .unwrap();
    let (template, advice) = template.split_once('`').unwrap();
    assert_eq!(advice, "; use assert_template_slots with that name");
    template.to_owned()
}

#[test]
fn a_refused_ordered_fact_names_the_template_to_assert_instead() {
    let mut engine = Engine::with_rules(
        "(defmodule A (export deftemplate ?ALL)) (deftemplate t (slot x))
         (defmodule B) (deftemplate B::t (slot x))
         (defrule B::r (t (x ?x)) => (printout t \"B \" ?x crlf))
         (defmodule D (import A ?ALL))",
    )
    .unwrap();
    // Each name means what its module, or else the current one, sees.
    for (current, name, template) in [
        ("A", "t", "A::t"),
        ("D", "t", "A::t"),
        ("B", "D::t", "A::t"),
        ("D", "B::t", "B::t"),
        ("B", "t", "B::t"),
    ] {
        engine.set_focus(current).unwrap();
        let named = conflicting_template(&mut engine, name);
        assert_eq!(named, template, "{name} in {current}");
        let owner = owner_of(&mut engine, &named);
        assert_eq!(owner.as_deref(), template.split("::").next());
    }
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.get_output("t"), Some("B 1\n"));
}

#[test]
fn the_name_of_a_template_can_start_with_a_colon() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("facts.fct");
    let mut engine = Engine::with_rules("(defmodule A) (deftemplate A:::t (slot x))").unwrap();
    // The engine can be saved and restored.
    #[cfg(feature = "serde")]
    {
        let format = ferric_rules_runtime::SerializationFormat::Cbor;
        engine = Engine::deserialize(&engine.serialize(format).unwrap(), format).unwrap();
    }
    engine.set_focus("A").unwrap();
    engine.eval_str("(assert (:t (x 1)))").unwrap();
    engine
        .eval_str(&format!(
            "(printout t (get-deftemplate-list) (save-facts \"{}\" local :t))",
            path.display()
        ))
        .unwrap();
    assert_eq!(engine.get_output("t"), Some("(:t)TRUE"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "(:t (x 1))\n");
    assert_eq!(conflicting_template(&mut engine, ":t"), "A:::t");
    assert_eq!(owner_of(&mut engine, "A:::t").as_deref(), Some("A"));
    // The name without the colon is free.
    engine.assert_ordered("t", 1_i64).unwrap();
}
