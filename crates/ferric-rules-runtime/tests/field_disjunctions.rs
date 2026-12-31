//! Field alternatives remain one match and preserve quantified support lifetimes.

use ferric_rules_runtime::{Engine, EngineConfig, FactHandle, HaltReason, RunLimit, Value};

fn assert_item(engine: &mut Engine, key: i64, tag: i64) -> FactHandle {
    engine
        .assert_ordered("item", [Value::Integer(key), Value::Integer(tag)])
        .unwrap()
}

fn fire(engine: &mut Engine, expected: usize) {
    assert_eq!(engine.agenda_len(), expected);
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.rules_fired, expected);
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty());
    engine.rete().validate_consistency().unwrap();
}

#[test]
fn nine_literal_disjunctions_compile_to_one_rule_and_one_activation() {
    let mut engine =
        Engine::with_rules("(defrule select (item 0|1 0|1 0|1 0|1 0|1 0|1 0|1 0|1 0|1) =>)")
            .unwrap();
    assert_eq!(engine.rules(), [("select", 0)]);
    engine
        .assert_ordered("item", vec![Value::Integer(1); 9])
        .unwrap();
    fire(&mut engine, 1);
    let mut excluded = vec![Value::Integer(1); 9];
    excluded[8] = Value::Integer(2);
    engine.assert_ordered("item", excluded).unwrap();
    fire(&mut engine, 0);
}

#[test]
fn quantified_variable_alternatives_follow_every_support_transition() {
    for (condition, negative) in [
        ("(not (item ?k|99 ?tag))", true),
        ("(exists (item ?k|99 ?tag))", false),
        ("(not (not (item ?k|99 ?tag)))", false),
        ("(not (and (guard ?v) (item ?v|?k ?tag)))", true),
        ("(exists (guard ?v) (item ?v|?k ?tag))", false),
    ] {
        for load_after_facts in [false, true] {
            let source = format!("(defrule select (key ?k) {condition} => (assert (selected ?k)))");
            let mut engine = Engine::new(EngineConfig::default());
            if !load_after_facts {
                engine.load_str(&source).unwrap();
            }
            let parent = engine.assert_ordered("key", [Value::Integer(7)]).unwrap();
            engine
                .assert_ordered("guard", [Value::Integer(99)])
                .unwrap();
            let unrelated = assert_item(&mut engine, 8, 0);
            if load_after_facts {
                engine.load_str(&source).unwrap();
            }
            assert_eq!(engine.rules().len(), 1, "{condition}");
            assert_eq!(engine.agenda_len(), usize::from(negative), "{condition}");

            // Both alternatives are supports. Removing either one must leave
            // the other in place, including when a rule attaches after facts.
            let first = assert_item(&mut engine, 7, 1);
            let second = assert_item(&mut engine, 99, 2);
            assert_eq!(engine.agenda_len(), usize::from(!negative), "{condition}");
            engine.retract(first).unwrap();
            fire(&mut engine, usize::from(!negative));
            engine.retract(unrelated).unwrap();
            fire(&mut engine, 0);
            engine.retract(second).unwrap();
            fire(&mut engine, usize::from(negative));

            let replacement = assert_item(&mut engine, 7, 3);
            fire(&mut engine, usize::from(!negative));
            engine.retract(replacement).unwrap();
            fire(&mut engine, usize::from(negative));
            assert_eq!(engine.find_facts("selected").unwrap().len(), 1);

            // Destroying the owner while supported must clean all links; later
            // support retraction cannot recreate an activation for that owner.
            let final_support = assert_item(&mut engine, 99, 4);
            engine.retract(parent).unwrap();
            engine.retract(final_support).unwrap();
            fire(&mut engine, 0);
        }
    }
}

#[test]
fn forall_alternatives_track_both_condition_and_consequence_changes() {
    let mut engine = Engine::with_rules(
        "(defrule select (key ?k)
           (forall (item ?v&?k|99 ?tag) (ok ?v|?k))
           => (assert (selected ?k)))",
    )
    .unwrap();
    engine.assert_ordered("key", [Value::Integer(7)]).unwrap();
    fire(&mut engine, 1);
    assert_item(&mut engine, 8, 0);
    fire(&mut engine, 0);
    let ninety_nine = assert_item(&mut engine, 99, 1);
    fire(&mut engine, 0);
    engine.assert_ordered("ok", [Value::Integer(8)]).unwrap();
    fire(&mut engine, 0);
    let first_support = engine.assert_ordered("ok", [Value::Integer(99)]).unwrap();
    fire(&mut engine, 1);
    let seven = assert_item(&mut engine, 7, 2);
    fire(&mut engine, 0);
    let shared_support = engine.assert_ordered("ok", [Value::Integer(7)]).unwrap();
    fire(&mut engine, 1);
    engine.retract(first_support).unwrap();
    fire(&mut engine, 0);
    engine.retract(shared_support).unwrap();
    fire(&mut engine, 0);
    engine.retract(seven).unwrap();
    fire(&mut engine, 0);
    engine.retract(ninety_nine).unwrap();
    fire(&mut engine, 1);
}

#[test]
fn an_alternative_cannot_rebind_the_value_seen_by_later_predicates() {
    for source in [
        "(defrule select (key ?x) (item ?x|99)
           (test (= ?x 7)) => (printout t ?x crlf))",
        "(defrule select (pair ?x ?x|99)
           (test (= ?x 7)) => (printout t ?x crlf))",
    ] {
        let mut engine = Engine::with_rules(source).unwrap();
        engine.assert_ordered("key", [Value::Integer(7)]).unwrap();
        engine.assert_ordered("item", [Value::Integer(99)]).unwrap();
        engine
            .assert_ordered("pair", [Value::Integer(7), Value::Integer(99)])
            .unwrap();
        fire(&mut engine, 1);
        assert_eq!(engine.get_output("t"), Some("7\n"));
    }
}

#[test]
fn alternatives_and_quantified_locals_do_not_introduce_outer_bindings() {
    for source in [
        "(defrule invalid (item ?x|99) (test (= ?x 7)) =>)",
        "(defrule invalid (key ?k) (exists (item ?x&?k|99))
           (test (= ?x 7)) =>)",
        "(defrule invalid (key ?k) (not (not (item ?x&?k|99)))
           (test (= ?x 7)) =>)",
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        assert!(engine.load_str(source).is_err(), "{source}");
        assert!(engine.rules().is_empty());
    }
}

#[test]
fn a_general_predicate_is_an_alternative_in_a_negated_pattern() {
    let mut engine = Engine::with_rules(
        "(defrule select (key ?k)
           (not (item ?x&:(> (* ?x ?x) ?k)|99)) => (printout t ?k crlf))",
    )
    .unwrap();
    engine.assert_ordered("key", [Value::Integer(10)]).unwrap();
    engine
        .assert_ordered("key", [Value::Integer(10_000)])
        .unwrap();
    let small = engine.assert_ordered("item", [Value::Integer(4)]).unwrap();
    fire(&mut engine, 1);
    assert_eq!(engine.get_output("t"), Some("10000\n"));
    // 99 blocks every key, whatever its square is.
    let literal = engine.assert_ordered("item", [Value::Integer(99)]).unwrap();
    engine.retract(small).unwrap();
    fire(&mut engine, 0);
    engine.retract(literal).unwrap();
    fire(&mut engine, 2);
}

#[test]
fn negated_exists_over_a_disjunction_compiles_to_one_rule() {
    let mut engine = Engine::with_rules(
        "(defrule select (key ?k) (not (exists (item ?k|99)))
           => (printout t ?k crlf))",
    )
    .unwrap();
    assert_eq!(engine.rules(), [("select", 0)]);
    engine.assert_ordered("key", [Value::Integer(1)]).unwrap();
    engine.assert_ordered("key", [Value::Integer(2)]).unwrap();
    let support = engine.assert_ordered("item", [Value::Integer(2)]).unwrap();
    fire(&mut engine, 1);
    assert_eq!(engine.get_output("t"), Some("1\n"));

    // The literal alternative supports every key; removing the variable
    // witness alone must not unblock its key.
    let shared = engine.assert_ordered("item", [Value::Integer(99)]).unwrap();
    engine.retract(support).unwrap();
    fire(&mut engine, 0);
    engine.retract(shared).unwrap();
    fire(&mut engine, 2);
    let mut keys: Vec<_> = engine.get_output("t").unwrap().lines().collect();
    keys.sort_unstable();
    assert_eq!(keys, ["1", "1", "2"]);
}

#[test]
fn a_general_alternative_works_in_either_order_in_a_negated_position() {
    for field in ["?x&?k|:(> (* ?x ?x) ?k)", "?x&:(> (* ?x ?x) ?k)|?k"] {
        for condition in [
            format!("(not (cell (v {field})))"),
            format!("(not (item {field}))"),
        ] {
            let mut engine = Engine::with_rules(&format!(
                "(deftemplate cell (slot v))
                 (defrule select (key ?k) {condition} => (printout t ?k crlf))
                 (deffacts seed (key 1) (key 5) (cell (v 1)) (item 1))"
            ))
            .unwrap();
            engine.reset().unwrap();
            fire(&mut engine, 1);
            assert_eq!(engine.get_output("t"), Some("5\n"), "{field} {condition}");
        }
        let mut engine = Engine::with_rules(&format!(
            "(deftemplate cell (slot v))
             (defrule select (key ?k) (forall (go) (cell (v {field})))
               => (printout t ?k crlf))
             (deffacts seed (go) (key 1) (key 5) (cell (v 1)))"
        ))
        .unwrap();
        engine.reset().unwrap();
        fire(&mut engine, 1);
        assert_eq!(engine.get_output("t"), Some("1\n"), "{field}");
    }
}

#[test]
fn a_negated_predicate_or_return_value_works_alone_and_in_an_alternative() {
    for (condition, expected) in [
        ("(item ?x&~:(> ?x 1))", "1\n0\n"),
        ("(item ?x&~=(+ ?k 2))", "5\n1\n0\n"),
        ("(item ?x&?k|~:(> ?x 0))", "5\n0\n"),
        ("(item ?x&~:(> ?x 0)|?k)", "5\n0\n"),
        ("(item ?x) (not (item ~:(< ?x 8)))", "7\n5\n1\n0\n"),
        ("(item ?x) (not (item ~=(+ ?x 0)))", ""),
        ("(item ?x) (exists (item ~=(+ ?x 0)&:(= ?x 7)))", "7\n"),
    ] {
        let mut engine = Engine::with_rules(&format!(
            "(defrule select (key ?k) {condition} => (printout t ?x crlf))
             (deffacts seed (key 5) (item 0) (item 1) (item 5) (item 7))"
        ))
        .unwrap();
        engine.reset().unwrap();
        fire(&mut engine, expected.lines().count());
        assert_eq!(
            engine.get_output("t").unwrap_or(""),
            expected,
            "{condition}"
        );
    }
}

/// CLIPS starts a return-value constraint only at `=(`. It reads `=?k` as a
/// symbol, so that `~=?k` is any value but that symbol, whatever `?k` holds.
#[test]
fn a_return_value_needs_a_function_call() {
    for (condition, expected) in [
        ("(item ?x&~=?k)", "7\n5\n"),
        ("(item ?x&=?k)", "=?k\n"),
        ("(item ?x&5|=?k)", "=?k\n5\n"),
        ("(item ?x) (exists (item ~=?k))", "=?k\n7\n5\n"),
        ("(item ?x) (not (item ~=?k))", ""),
    ] {
        let mut engine = Engine::with_rules(&format!(
            "(defrule select (key ?k) {condition} => (printout t ?x crlf))
             (deffacts seed (key 5) (item 5) (item 7) (item =?k))"
        ))
        .unwrap();
        engine.reset().unwrap();
        fire(&mut engine, expected.lines().count());
        assert_eq!(
            engine.get_output("t").unwrap_or(""),
            expected,
            "{condition}"
        );
    }
    let Err(error) = Engine::with_rules("(defrule select (key ?k) (item ~= ?k) =>)") else {
        panic!("`~= ?k` loaded");
    };
    assert!(error.to_string().contains("function call"), "{error}");
}

#[test]
fn a_field_wider_than_the_alpha_budget_still_loads_as_one_rule() {
    // `~0` plus 64 literals needs 66 alpha test nodes as one compound test.
    let alternatives = std::iter::once("~0".to_owned())
        .chain((1..=64).map(|index| index.to_string()))
        .collect::<Vec<_>>()
        .join("|");
    for (condition, fires) in [
        (format!("(sym {alternatives})"), 1),
        (format!("(go) (not (sym {alternatives}))"), 0),
    ] {
        let mut engine = Engine::with_rules(&format!("(defrule select {condition} =>)")).unwrap();
        assert_eq!(engine.rules(), [("select", 0)]);
        engine.assert_ordered("go", Vec::<Value>::new()).unwrap();
        engine.assert_ordered("sym", [Value::Integer(99)]).unwrap();
        fire(&mut engine, fires);
    }
}

#[test]
fn a_later_field_cannot_push_an_alpha_disjunction_over_budget() {
    // `~0` plus 62 literals fills the 64-test alpha budget on its own, so the
    // later field's test must move the disjunction to a match-time predicate.
    let alternatives = std::iter::once("~0".to_owned())
        .chain((1..=62).map(|index| index.to_string()))
        .collect::<Vec<_>>()
        .join("|");
    for (rules, fact) in [
        (
            format!("(defrule select (sym {alternatives} x) =>)"),
            "(sym 99 x)",
        ),
        (
            format!(
                "(deftemplate t (slot a) (slot b))
                 (defrule select (t (a {alternatives}) (b x)) =>)"
            ),
            "(t (a 99) (b x))",
        ),
        (
            format!("(defrule select (sym ?v&{alternatives} ?w&~z) =>)"),
            "(sym 99 x)",
        ),
        (
            format!("(defrule select (go) (not (sym {alternatives} x)) =>)"),
            "(sym 0 x)",
        ),
    ] {
        let mut engine = Engine::with_rules(&rules).unwrap();
        assert_eq!(engine.rules(), [("select", 0)], "{rules}");
        engine
            .load_str(&format!("(deffacts seed (go) {fact})"))
            .unwrap();
        engine.reset().unwrap();
        fire(&mut engine, 1);
    }
}

#[test]
fn single_pattern_existentials_accept_general_predicates_and_disjunctions() {
    for (pattern, supports) in [
        ("(foo ?x&:(> (* ?x ?x) 4))", "(foo 1) (foo 3) (foo 4)"),
        (
            "(foo ?x&:(> (* ?x ?x) 4) a|b)",
            "(foo 1 a) (foo 3 c) (foo 3 a) (foo 4 b)",
        ),
        (
            "(foo ?x&:(> (* ?x ?x) 4) ?k|99)",
            "(foo 1 99) (foo 3 98) (foo 3 99) (foo 4 7)",
        ),
        ("(item ?k|99)", "(item 98) (item 7) (item 99)"),
    ] {
        for condition in [
            format!("(exists {pattern})"),
            format!("(not (not {pattern}))"),
        ] {
            let mut engine = Engine::with_rules(&format!(
                "(defrule select (key ?k) {condition} => (printout t ?k crlf))
                 (deffacts seed (key 7) {supports})"
            ))
            .unwrap();
            assert_eq!(engine.rules(), [("select", 0)]);
            engine.reset().unwrap();
            fire(&mut engine, 1);
            assert_eq!(engine.get_output("t"), Some("7\n"), "{condition}");
        }
    }
}

/// The loader puts calls around an expression in a field constraint. They do not count for
/// the depth that a snapshot can hold, so a rule that loads never keeps an engine from being
/// saved.
#[cfg(feature = "serde")]
#[test]
fn a_rule_with_the_deepest_constraint_that_loads_can_be_saved() {
    use ferric_rules_runtime::SerializationFormat;

    // `=` compares the field with the value; `:` needs a value of its own.
    for constraint in [
        "=E",
        "~=E",
        ":(eq ?x E)",
        "~:(neq ?x E)",
        "70|=E",
        "70|~=E",
        "70|~:(neq ?x E)",
        "~80&=E",
        "~80&~=E",
        "70|~80&=E",
        "70|~80&~=E",
        "70|~80&~:(neq ?x E)|~90&=E",
    ] {
        for pattern in [
            "(a ?x&C)",
            "(b ?x) (a C)",
            "(b ?x) (not (a C))",
            "(b ?x) (a $? C $?)",
        ] {
            let conditions = pattern.replace('C', constraint);
            let mut loaded = 0;
            for calls in 12..=16_i64 {
                let value = (0..calls).fold("1".to_owned(), |inner, _| format!("(+ 1 {inner})"));
                let source = format!(
                    "(defrule r {} => (printout t fired))",
                    conditions.replace('E', &value)
                );
                let mut engine = Engine::new(EngineConfig::default());
                if engine.load_str(&source).is_err() {
                    break;
                }
                loaded = calls;
                let mut engines = vec![];
                for &format in SerializationFormat::ALL {
                    let bytes = engine
                        .serialize(format)
                        .unwrap_or_else(|error| panic!("{calls} calls, {conditions}: {error}"));
                    engines.push(Engine::deserialize(&bytes, format).unwrap());
                }
                engines.push(engine);
                let outcomes = engines.iter_mut().map(|engine| {
                    engine.reset().unwrap();
                    engine.assert_ordered("b", calls + 1).unwrap();
                    engine.assert_ordered("a", calls + 1).unwrap();
                    engine.run(RunLimit::Count(5)).unwrap().rules_fired
                });
                let outcomes = outcomes.collect::<Vec<_>>();
                let negations =
                    conditions.matches("~=").count() + conditions.matches("(not").count();
                let expected = usize::from(negations % 2 == 0);
                assert_eq!(outcomes, [expected; 3], "{calls} calls, {conditions}");
            }
            assert!(loaded >= 14, "{conditions}: only {loaded} calls");
        }
    }
}

/// Of all calls, nested `switch` cases take the most levels of the decoder. This is the
/// deepest condition that loads, and it takes all 128.
#[cfg(feature = "serde")]
#[test]
fn a_constraint_with_the_deepest_switch_that_loads_can_be_saved() {
    use ferric_rules_runtime::SerializationFormat;

    let rule = |levels| {
        let value = (0..levels).fold("[abc]".to_owned(), |inner, _| {
            format!("(switch 1 (case 1 then {inner}) (default 0))")
        });
        format!("(defrule r (a ?x&70|~80&~={value}) =>)")
    };
    assert!(Engine::with_rules(&rule(16)).is_err());
    let engine = Engine::with_rules(&rule(15)).unwrap();
    for &format in SerializationFormat::ALL {
        let bytes = engine.serialize(format).unwrap();
        let mut restored = Engine::deserialize(&bytes, format).unwrap();
        restored.assert_ordered("a", 5).unwrap();
        assert_eq!(restored.run(RunLimit::Count(5)).unwrap().rules_fired, 1);
    }
}
