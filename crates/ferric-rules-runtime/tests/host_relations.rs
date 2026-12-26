//! Which ordered relation a host names. A relation belongs to a module, as in CLIPS, and
//! the module that is current depends on the calls before.

use std::num::NonZeroUsize;

use ferric_rules_core::{Fact, Value};
use ferric_rules_runtime::{
    Engine, EngineConfig, EngineError, FactAssertionResult, FactHandle, HostFact, RunLimit,
};

fn set_current(engine: &mut Engine, module: &str) {
    engine
        .eval_str(&format!("(set-current-module {module})"))
        .unwrap();
}

fn relations(engine: &mut Engine) -> String {
    engine.clear_output_channel("t");
    engine
        .eval_str("(printout t (get-deftemplate-list *))")
        .unwrap();
    engine.get_output("t").unwrap_or_default().to_owned()
}

/// The module and name of the relation of a fact.
fn relation_of(engine: &Engine, handle: FactHandle) -> (String, String) {
    let Some(Fact::Ordered(fact)) = engine.get_fact(handle).unwrap() else {
        panic!("expected an ordered fact");
    };
    let module = engine.relation_module_name(fact.relation).unwrap();
    let name = engine.resolve_core_symbol(fact.relation.name).unwrap();
    (module.to_owned(), name.to_owned())
}

fn capture(engine: &Engine, handle: FactHandle) -> HostFact {
    engine.get_fact_owned(handle).unwrap().unwrap()
}

/// The integers of the facts that `name` finds, sorted.
fn found(engine: &Engine, name: &str) -> Vec<i64> {
    let facts = engine.find_facts(name).unwrap();
    let mut values: Vec<_> = facts
        .into_iter()
        .map(|(_, fact)| match fact {
            Fact::Ordered(fact) => match fact.fields[..] {
                [Value::Integer(value)] => value,
                _ => panic!("expected one integer: {fact:?}"),
            },
            Fact::Template(_) => panic!("expected an ordered fact"),
        })
        .collect();
    values.sort_unstable();
    values
}

const MODULES: &str = "
    (defmodule MAIN (export deftemplate shared record))
    (deftemplate MAIN::record (slot value))
    (deffacts MAIN::seed (shared 0) (own 0))
    (defmodule A (import MAIN deftemplate shared record) (export deftemplate item))
    (deffacts A::seed (item 0) (common 0))
    (defmodule B (export deftemplate exported))
    (deffacts B::seed (item 0) (common 0))
    (defmodule C (import B ?ALL) (import A ?ALL) (export deftemplate mine))
    (deffacts C::seed (common 0))
    (defmodule D (import C ?ALL))
    (deftemplate D::mine (slot x))
    (deftemplate D::hidden (slot x))";

#[test]
fn a_host_assertion_names_the_relation_that_a_module_sees() {
    for (current, name, expected) in [
        // The current module has or imports it.
        ("MAIN", "own", ("MAIN", "own")),
        ("A", "item", ("A", "item")),
        ("A", "shared", ("MAIN", "shared")),
        ("B", "item", ("B", "item")),
        ("C", "item", ("A", "item")),
        // No module has one yet. A hidden deftemplate does not count.
        ("MAIN", "fresh", ("MAIN", "fresh")),
        ("A", "fresh", ("A", "fresh")),
        ("B", "exported", ("B", "exported")),
        ("MAIN", "hidden", ("MAIN", "hidden")),
        ("MAIN", "test", ("MAIN", "test")),
        // A qualified name says which module.
        ("MAIN", "A::item", ("A", "item")),
        ("B", "MAIN::own", ("MAIN", "own")),
        ("MAIN", "MAIN::item", ("MAIN", "item")),
        ("A", "B::fresh", ("B", "fresh")),
        ("MAIN", "B::shared", ("B", "shared")),
        ("A", "B::record", ("B", "record")),
        ("MAIN", "A::initial-fact", ("A", "initial-fact")),
        ("A", "MAIN::initial-fact", ("MAIN", "initial-fact")),
    ] {
        let mut engine = Engine::with_rules(MODULES).unwrap();
        set_current(&mut engine, current);
        let declared = relations(&mut engine);
        let handle = engine.assert_ordered(name, 7_i64).unwrap();
        let (module, relation) = relation_of(&engine, handle);
        assert_eq!((&*module, &*relation), expected, "{name} in {current}");
        assert_eq!(
            found(&engine, &format!("{module}::{relation}")).last(),
            Some(&7)
        );
        // Only a new relation is declared.
        let owner = format!("{module}::{relation}");
        let is_listed = |list: &str| {
            let list = list.trim_matches(['(', ')'].as_slice());
            list.split(' ').any(|it| it == owner)
        };
        let after = relations(&mut engine);
        assert!(is_listed(&after), "{name} in {current}: {after}");
        assert_eq!(
            after != declared,
            !is_listed(&declared),
            "{name} in {current}"
        );
        engine.debug_assert_consistency();
    }
}

#[test]
fn a_refused_host_assertion_says_why_and_changes_nothing() {
    let template = |name: &str, template: &str| {
        format!("ordered relation `{name}` conflicts with the deftemplate `{template}`; use assert_template_slots with that name")
    };
    let conflict = |name: &str| {
        format!("[CSTRCPSR3] Cannot define implied deftemplate {name} because of an import/export conflict.")
    };
    let malformed = |name: &str| format!("malformed qualified name `{name}`: ");
    for (current, name, expected) in [
        ("MAIN", "record", template("record", "MAIN::record")),
        ("A", "record", template("record", "MAIN::record")),
        ("B", "MAIN::record", template("MAIN::record", "MAIN::record")),
        // A imports it.
        ("B", "A::record", template("A::record", "MAIN::record")),
        ("MAIN", "D::mine", template("D::mine", "D::mine")),
        (
            "B",
            "own",
            "relation `own` belongs to module `MAIN` and is not visible from module `B`; use `MAIN::own`, or `B::own` for a new relation".to_owned(),
        ),
        (
            "B",
            "initial-fact",
            "relation `initial-fact` belongs to module `MAIN` and is not visible from module `B`; use `MAIN::initial-fact`, or `B::initial-fact` for a new relation".to_owned(),
        ),
        (
            "MAIN",
            "item",
            "relation `item` belongs to modules `A` and `B` and is not visible from module `MAIN`; use a qualified name such as `A::item`, or `MAIN::item` for a new relation".to_owned(),
        ),
        (
            "D",
            "common",
            "relation `common` belongs to modules `A`, `B` and `C` and is not visible from module `D`; use a qualified name such as `A::common`, or `D::common` for a new relation".to_owned(),
        ),
        ("C", "mine", conflict("mine")),
        ("MAIN", "C::mine", conflict("mine")),
        (
            "MAIN",
            "A::shared",
            "module `A` imports relation `shared` from module `MAIN`; use `MAIN::shared`".to_owned(),
        ),
        ("MAIN", "::p", malformed("::p") + "empty module name"),
        ("MAIN", "A::", malformed("A::") + "empty name after `A::`"),
        ("MAIN", "A::b::c", malformed("A::b::c") + "multiple `::` separators"),
        ("MAIN", "", "malformed relation name: it is empty".to_owned()),
    ] {
        let mut engine = Engine::with_rules(MODULES).unwrap();
        set_current(&mut engine, current);
        let before = (relations(&mut engine), engine.fact_count());
        let error = engine.assert_ordered(name, 7_i64).unwrap_err();
        assert!(
            matches!(&error, EngineError::InvalidHostValue(message) if *message == expected),
            "{name} in {current}: {error}"
        );
        assert_eq!((relations(&mut engine), engine.fact_count()), before);
        // The engine can still be saved.
        #[cfg(feature = "serde")]
        engine
            .serialize(ferric_rules_runtime::SerializationFormat::Cbor)
            .unwrap();
    }

    let mut engine = Engine::with_rules(MODULES).unwrap();
    let before = (relations(&mut engine), engine.fact_count());
    let error = engine.assert_ordered("NONE::item", 7_i64).unwrap_err();
    assert!(matches!(&error, EngineError::ModuleNotFound(module) if module == "NONE"));
    assert_eq!(error.to_string(), "module not found: NONE");
    assert_eq!((relations(&mut engine), engine.fact_count()), before);
}

#[test]
fn an_import_conflict_leaves_no_other_name_to_suggest() {
    let mut engine = Engine::with_rules(
        "(defmodule A (export ?ALL))
         (defmodule B (import A ?ALL)) (deffacts B::seed (p 0))",
    )
    .unwrap();
    set_current(&mut engine, "A");
    let error = engine.assert_ordered("p", 7_i64).unwrap_err();
    assert!(
        matches!(&error, EngineError::InvalidHostValue(message)
            if message == "relation `p` belongs to module `B` and is not visible from module `A`; use `B::p`"),
        "{error}"
    );
}

#[test]
fn an_invalid_value_or_an_exceeded_limit_declares_no_relation() {
    let mut engine = Engine::new(EngineConfig::ascii());
    let none = "(MAIN::initial-fact)";
    assert!(matches!(
        engine.assert_ordered("caf\u{e9}", ()),
        Err(EngineError::Encoding(_))
    ));
    let utf8 = Engine::new(EngineConfig::utf8());
    let text = utf8.create_string("caf\u{e9}").unwrap();
    engine
        .assert_ordered("text", Value::String(text))
        .unwrap_err();
    let foreign = Engine::new(EngineConfig::utf8())
        .symbol_value("other")
        .unwrap();
    assert!(matches!(
        engine.assert_ordered("symbol", foreign),
        Err(EngineError::ForeignHandle)
    ));
    assert_eq!(relations(&mut engine), none);

    let mut config = EngineConfig::default();
    config.max_partial_matches = NonZeroUsize::new(4);
    let mut engine = Engine::new(config);
    engine.load_str("(defrule pairs (p ?x) (p ?y) =>)").unwrap();
    let limit = |result: Result<FactHandle, EngineError>| {
        matches!(result, Err(EngineError::PartialMatchLimit { limit: 4 }))
    };
    assert!((0..5_i64).any(|value| limit(engine.assert_ordered("p", value))));
    let declared = relations(&mut engine);
    assert!(limit(engine.assert_ordered("later", 1_i64)));
    assert!(limit(engine.assert_ordered("MAIN::later", 1_i64)));
    assert_eq!(relations(&mut engine), declared);
    assert!(!declared.contains("later"));
}

#[test]
fn equal_facts_of_two_relations_are_no_duplicates() {
    let mut engine = Engine::with_rules(MODULES).unwrap();
    let a = engine.assert_ordered_with_result("A::item", 7_i64).unwrap();
    let b = engine.assert_ordered_with_result("B::item", 7_i64).unwrap();
    assert!(a.was_asserted() && b.was_asserted());
    set_current(&mut engine, "C");
    // C imports the relation of A.
    for (name, first) in [("item", a), ("A::item", a), ("B::item", b)] {
        let again = engine.assert_ordered_with_result(name, 7_i64).unwrap();
        assert_eq!(again, FactAssertionResult::Duplicate(first.fact_id()));
    }
    engine.retract(a.fact_id()).unwrap();
    assert!(engine
        .assert_ordered_with_result("item", 7_i64)
        .unwrap()
        .was_asserted());
}

#[test]
fn an_owned_fact_goes_back_to_its_own_relation() {
    let mut engine = Engine::with_rules(MODULES).unwrap();
    let handles = ["A::item", "B::item", "MAIN::item"]
        .map(|name| engine.assert_ordered(name, 7_i64).unwrap());
    let owned = handles.map(|handle| capture(&engine, handle));
    // Whichever module is current, also one that sees none or another one of the name.
    for current in ["MAIN", "A", "B", "C", "D"] {
        set_current(&mut engine, current);
        for (fact, module) in owned.iter().zip(["A", "B", "MAIN"]) {
            let result = engine.assert_with_result(fact.clone()).unwrap();
            let (handle, was_asserted) = (result.fact_id(), result.was_asserted());
            assert_eq!(relation_of(&engine, handle), (module.into(), "item".into()));
            assert_eq!(was_asserted, current != "MAIN", "{module} in {current}");
            engine.retract(handle).unwrap();
        }
    }
}

#[test]
fn an_owned_fact_cannot_go_back_to_a_deftemplate() {
    // A has a relation of that name, too, which must not count.
    let mut engine = Engine::with_rules("(defmodule A) (deffacts A::seed (p 0))").unwrap();
    let handle = engine.assert_ordered("MAIN::p", 1_i64).unwrap();
    let owned = capture(&engine, handle);
    engine.retract(handle).unwrap();
    engine.load_str("(deftemplate MAIN::p (slot x))").unwrap();
    let error = engine.assert(owned).unwrap_err();
    assert!(
        matches!(&error, EngineError::InvalidHostValue(message)
            if message == "ordered relation `MAIN::p` conflicts with the deftemplate `MAIN::p`; use assert_template_slots with that name"),
        "{error}"
    );
    assert_eq!(engine.fact_count(), 1);
}

#[test]
fn an_owned_fact_does_not_outlive_the_engine_state() {
    let mut engine = Engine::with_rules(MODULES).unwrap();
    let handle = engine.assert_ordered("A::item", 1_i64).unwrap();
    let owned = capture(&engine, handle);
    #[cfg(feature = "serde")]
    {
        use ferric_rules_runtime::SerializationFormat::Cbor;
        let mut restored = Engine::deserialize(&engine.serialize(Cbor).unwrap(), Cbor).unwrap();
        assert!(matches!(
            restored.assert(owned.clone()),
            Err(EngineError::ForeignHandle)
        ));
    }
    engine.clear();
    engine.load_str(MODULES).unwrap();
    assert!(matches!(
        engine.assert(owned),
        Err(EngineError::ForeignHandle)
    ));
}

#[test]
fn a_lookup_by_name_reads_one_module_or_all() {
    let mut engine = Engine::with_rules(MODULES).unwrap();
    for (name, value) in [("A::item", 1), ("B::item", 2), ("MAIN::item", 3)] {
        engine.assert_ordered(name, value).unwrap();
    }
    let check = |engine: &Engine| {
        for (name, expected) in [
            ("item", &[0, 0, 1, 2, 3][..]),
            ("A::item", &[0, 1]),
            ("B::item", &[0, 2]),
            ("MAIN::item", &[3]),
            // C imports the relation of A, and has none of its own.
            ("C::item", &[]),
            ("A::shared", &[]),
            ("MAIN::shared", &[0]),
            // The initial fact is the engine's own.
            ("initial-fact", &[]),
            ("MAIN::initial-fact", &[]),
            // Nothing is an error.
            ("record", &[]),
            ("MAIN::record", &[]),
            ("missing", &[]),
            ("NONE::item", &[]),
            ("::item", &[]),
            ("A::", &[]),
            ("A::item::x", &[]),
            ("", &[]),
        ] {
            assert_eq!(found(engine, name), expected, "{name}");
        }
    };
    for current in ["MAIN", "A", "D"] {
        set_current(&mut engine, current);
        check(&engine);
    }
    #[cfg(feature = "serde")]
    for &format in ferric_rules_runtime::SerializationFormat::ALL {
        let restored = Engine::deserialize(&engine.serialize(format).unwrap(), format).unwrap();
        check(&restored);
        for (handle, _) in restored.find_facts("B::item").unwrap() {
            assert_eq!(relation_of(&restored, handle), ("B".into(), "item".into()));
        }
    }
}

#[test]
fn a_host_fact_of_the_initial_relation_is_found() {
    let mut engine = Engine::with_rules("(defmodule A)").unwrap();
    engine.assert_ordered("A::initial-fact", 1_i64).unwrap();
    engine.assert_ordered("MAIN::initial-fact", 2_i64).unwrap();
    assert_eq!(found(&engine, "initial-fact"), [1, 2]);
    assert_eq!(found(&engine, "A::initial-fact"), [1]);
    assert_eq!(found(&engine, "MAIN::initial-fact"), [2]);
}

#[test]
fn an_assertion_that_moves_the_focus_changes_what_a_plain_name_means() {
    // CLIPS 6.30 prints the same for these assertions as commands.
    let mut engine = Engine::with_rules(
        r#"(defmodule MAIN (export ?ALL))
           (defrule MAIN::m (input ?x) => (printout t "MAIN " ?x crlf))
           (defrule MAIN::n (go) =>)
           (defmodule A (import MAIN deftemplate go))
           (defrule A::a (declare (auto-focus TRUE)) (go) => (printout t "A go" crlf))
           (defrule A::b (input ?x) => (printout t "A " ?x crlf))"#,
    )
    .unwrap();
    engine.assert_ordered("go", ()).unwrap();
    let handle = engine.assert_ordered("input", 1_i64).unwrap();
    assert_eq!(relation_of(&engine, handle), ("A".into(), "input".into()));
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.get_output("t"), Some("A 1\nA go\n"));
}
