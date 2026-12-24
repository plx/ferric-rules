//! Source assertions and dormant seed expressions use the normal evaluator.

use ferric_rules_core::Fact;
use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit, Value};

fn run(engine: &mut Engine, firings: usize) {
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.rules_fired, firings);
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty());
    #[cfg(debug_assertions)]
    engine.debug_assert_consistency();
}

fn ordered<'a>(engine: &'a Engine, relation: &str) -> &'a [Value] {
    let facts = engine.find_facts(relation).unwrap();
    assert_eq!(facts.len(), 1, "{relation}");
    let Fact::Ordered(fact) = facts[0].1 else {
        panic!("expected an ordered {relation} fact");
    };
    &fact.fields
}

fn integers(engine: &Engine, relation: &str) -> Vec<i64> {
    ordered(engine, relation)
        .iter()
        .map(|value| {
            let Value::Integer(value) = value else {
                panic!("expected integer in {relation}, got {value:?}");
            };
            *value
        })
        .collect()
}

fn generated_symbol<'a>(engine: &'a Engine, relation: &str) -> &'a str {
    let [Value::Symbol(symbol)] = ordered(engine, relation) else {
        panic!("expected one symbol in {relation}");
    };
    engine.resolve_core_symbol(*symbol).unwrap()
}

#[test]
fn load_str_and_load_file_assert_the_four_expression_facts() {
    const ASSERTIONS: &str = "(assert (p (+ 1 2) ?*g* q))
        (assert (r (create$ a b) c))
        (assert (item (n (+ 1 2))))
        (assert (item (tags ?*g*)))";
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("assertions.clp");
    std::fs::write(&path, ASSERTIONS).unwrap();
    for from_file in [false, true] {
        let mut engine = Engine::with_rules(
            "(deftemplate item (slot n) (multislot tags))
             (defglobal ?*g* = 5)
             (defrule observe (p 3 5 q) (r a b c)
               (item (n 3) (tags)) (item (n nil) (tags 5))
               => (printout t \"all four\" crlf))",
        )
        .unwrap();
        let loaded = if from_file {
            engine.load_file(&path)
        } else {
            engine.load_str(ASSERTIONS)
        }
        .unwrap();
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.asserted_facts.len(), 4);
        assert_eq!(engine.fact_count(), 4);
        run(&mut engine, 1);
        assert_eq!(engine.get_output("t"), Some("all four\n"));
    }
}

#[test]
fn source_assertions_splice_global_and_function_multifields() {
    let mut engine = Engine::with_rules(
        "(deftemplate item (slot one) (multislot many))
         (defglobal ?*many* = (create$ g1 g2))
         (deffunction values () (create$ x (create$ y z)))
         (defrule observe (row head g1 g2 x y z 3 tail)
           (item (one 5) (many head g1 g2 x y z tail))
           => (printout t \"spliced\" crlf))",
    )
    .unwrap();
    let loaded = engine
        .load_str(
            "(assert
               (row head (create$) ?*many* (values) (+ 1 2) tail)
               (item (one (+ 2 3)) (many head ?*many* (values) (create$) tail)))",
        )
        .unwrap();
    assert_eq!(loaded.asserted_facts.len(), 2);
    assert!(loaded.warnings.is_empty());
    run(&mut engine, 1);
    assert_eq!(engine.get_output("t"), Some("spliced\n"));
}

#[test]
fn one_assert_evaluates_every_fact_and_field_in_source_order() {
    let mut engine = Engine::with_rules(
        "(deftemplate item (slot one) (multislot many))
         (defglobal ?*calls* = 0)
         (deffunction next () (bind ?*calls* (+ ?*calls* 1)) ?*calls*)
         (defrule observe (first 1 2) (item (one 3) (many 4 5)) (last 6)
           => (printout t \"ordered\" crlf))",
    )
    .unwrap();
    let loaded = engine
        .load_str(
            "(assert (first (next) (next))
               (item (one (next)) (many (next) (next))) (last (next)))",
        )
        .unwrap();
    assert_eq!(loaded.asserted_facts.len(), 3);
    assert!(matches!(
        engine.get_global("calls"),
        Some(Value::Integer(6))
    ));
    run(&mut engine, 1);
    assert_eq!(engine.get_output("t"), Some("ordered\n"));
}

/// Template slots are evaluated in declaration order, whatever order the
/// source writes them in. CLIPS 6.30 asserts `(item (a 1) (b 2) (c))` and
/// `(item (a 3) (b 4) (c 5 6))` at the top level, and the same seeds after
/// `(reset)`.
#[test]
fn template_slots_are_evaluated_in_declaration_order() {
    const CONSTRUCTS: &str = "(defglobal ?*n* = 0)
        (deffunction next () (bind ?*n* (+ ?*n* 1)) ?*n*)
        (deftemplate item (slot a) (slot b) (multislot c))
        (defrule show (item (a ?a) (b ?b) (c $?c))
          => (printout t ?a \" \" ?b \" \" (implode$ ?c) crlf))";
    const FACTS: &str = "(item (b (next)) (a (next)))
        (item (c (next) (next)) (b (next)) (a (next)))";
    const EXPECTED: &str = "3 4 5 6\n1 2 \n";
    let mut asserted = Engine::with_rules(CONSTRUCTS).unwrap();
    asserted.load_str(&format!("(assert {FACTS})")).unwrap();
    let mut seeded = Engine::with_rules(&format!("{CONSTRUCTS} (deffacts seed {FACTS})")).unwrap();
    seeded.reset().unwrap();
    for engine in [&mut asserted, &mut seeded] {
        run(engine, 2);
        assert_eq!(engine.get_output("t"), Some(EXPECTED));
    }
}

#[test]
fn invalid_source_fields_report_errors_without_asserting_truncated_facts() {
    for expression in ["?missing", "?*missing*", "(unknown 1)", "(+ 1 ?missing)"] {
        for fact in [
            format!("(bad before {expression} after)"),
            format!("(item (one {expression}))"),
            format!("(item (many before {expression} after))"),
        ] {
            let mut engine =
                Engine::with_rules("(deftemplate item (slot one) (multislot many))").unwrap();
            engine.load_str("(assert (kept 7))").unwrap();
            let errors = engine.load_str(&format!("(assert {fact})")).unwrap_err();
            assert!(!errors.is_empty(), "{fact}");
            assert_eq!(engine.fact_count(), 1, "{fact}");
            assert_eq!(integers(&engine, "kept"), [7]);
            assert!(engine.find_facts("bad").unwrap().is_empty());
        }
    }
}

#[test]
fn scalar_template_slots_reject_even_singleton_multifield_results() {
    for expression in ["(create$)", "(create$ 1)", "(create$ 1 2)", "(fields)"] {
        let mut engine = Engine::with_rules(
            "(deftemplate item (slot one))
             (deffunction fields () (create$ 1))",
        )
        .unwrap();
        engine.load_str("(assert (item (one 7)))").unwrap();
        assert!(engine
            .load_str(&format!("(assert (item (one {expression})))"))
            .is_err());
        assert_eq!(engine.fact_count(), 1, "{expression}");
        let handle = engine.facts().unwrap().next().unwrap().0;
        assert!(matches!(
            engine.get_fact_slot_by_name(handle, "one").unwrap(),
            Value::Integer(7)
        ));
    }
}

const DORMANT_SOURCE: &str = "(defglobal ?*base* = 5 ?*calls* = 0)
    (deffunction value () (bind ?*calls* (+ ?*calls* 1)) (+ ?*base* ?*calls*))
    (deffacts seed (row (value) (value)) (token (gensym*)))";

#[test]
fn dormant_expressions_run_on_each_reset_after_globals_and_use_current_functions() {
    let mut engine = Engine::new(EngineConfig::default());
    let loaded = engine.load_str(DORMANT_SOURCE).unwrap();
    assert!(loaded.asserted_facts.is_empty());
    assert_eq!(engine.fact_count(), 0);
    assert!(matches!(
        engine.get_global("calls"),
        Some(Value::Integer(0))
    ));

    engine.reset().unwrap();
    assert_eq!(integers(&engine, "row"), [6, 7]);
    assert_eq!(generated_symbol(&engine, "token"), "gen1");
    assert!(matches!(
        engine.get_global("calls"),
        Some(Value::Integer(2))
    ));

    engine
        .load_str("(assert (temporary (bind ?*base* 9)))")
        .unwrap();
    assert!(matches!(engine.get_global("base"), Some(Value::Integer(9))));
    engine.reset().unwrap();
    assert_eq!(integers(&engine, "row"), [6, 7]);
    assert_eq!(generated_symbol(&engine, "token"), "gen2");

    engine
        .load_str("(deffunction value () (+ ?*base* 100))")
        .unwrap();
    engine.reset().unwrap();
    assert_eq!(integers(&engine, "row"), [105, 105]);
    assert_eq!(generated_symbol(&engine, "token"), "gen3");
    assert!(matches!(
        engine.get_global("calls"),
        Some(Value::Integer(0))
    ));
}

#[test]
fn invalid_deferred_results_fail_reset_without_inserting_a_malformed_fact() {
    for source in [
        "(deffacts seed (bad ?*missing*))",
        "(deftemplate item (slot one))
         (deffunction fields () (create$ 1))
         (deffacts seed (item (one (fields))))",
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        engine.load_str(source).unwrap();
        assert!(engine.reset().is_err(), "{source}");
        assert_eq!(engine.fact_count(), 0, "{source}");
    }
}

#[test]
fn reset_evaluates_seed_functions_in_each_definition_module() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(defmodule A)
             (defglobal ?*base* = 10)
             (deffunction value () (+ ?*base* 1))
             (deftemplate A::item (slot n))
             (deffacts seed (item (n (value))))
             (defrule show (item (n ?n)) => (printout t \"A:\" ?n crlf))
             (defmodule B)
             (defglobal ?*base* = 20)
             (deffunction value () (+ ?*base* 2))
             (deftemplate B::item (slot n))
             (deffacts seed (item (n (value))))
             (defrule show (item (n ?n)) => (printout t \"B:\" ?n crlf))",
        )
        .unwrap();
    for _ in 0..2 {
        engine.reset().unwrap();
        engine.push_focus("B").unwrap();
        engine.push_focus("A").unwrap();
        run(&mut engine, 2);
        assert_eq!(engine.get_output("t"), Some("A:11\nB:22\n"));
    }
}

#[cfg(feature = "serde")]
#[test]
fn snapshots_preserve_pending_expressions_before_the_first_reset() {
    use ferric_rules_runtime::SerializationFormat;

    let mut original = Engine::new(EngineConfig::default());
    original.load_str(DORMANT_SOURCE).unwrap();
    for &format in SerializationFormat::ALL {
        let bytes = original.serialize(format).unwrap();
        let mut engine = Engine::deserialize(&bytes, format).unwrap();
        assert_eq!(engine.fact_count(), 0);
        assert!(matches!(
            engine.get_global("calls"),
            Some(Value::Integer(0))
        ));
        engine.reset().unwrap();
        assert_eq!(integers(&engine, "row"), [6, 7]);
        assert_eq!(generated_symbol(&engine, "token"), "gen1");
        engine
            .load_str("(deffunction value () (+ ?*base* 100))")
            .unwrap();
        engine.reset().unwrap();
        assert_eq!(integers(&engine, "row"), [105, 105]);
        assert_eq!(generated_symbol(&engine, "token"), "gen2");
    }
    assert_eq!(original.fact_count(), 0);
}

#[cfg(feature = "serde")]
#[test]
fn snapshots_keep_seed_globals_that_will_be_defined_before_reset() {
    use ferric_rules_runtime::SerializationFormat;

    let mut original = Engine::new(EngineConfig::default());
    original
        .load_str("(deffacts seed (row ?*late* (+ ?*late* 1)))")
        .unwrap();
    for &format in SerializationFormat::ALL {
        let bytes = original.serialize(format).unwrap();
        let mut engine = Engine::deserialize(&bytes, format).unwrap();
        engine.load_str("(defglobal ?*late* = 7)").unwrap();
        engine.reset().unwrap();
        assert_eq!(integers(&engine, "row"), [7, 8]);
    }
}

#[test]
fn one_top_level_assert_shares_local_bindings_across_its_facts() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str("(assert (first (bind ?x 3) ?x) (second (+ ?x 1)))")
        .unwrap();
    assert_eq!(integers(&engine, "first"), [3, 3]);
    assert_eq!(integers(&engine, "second"), [4]);
}

#[test]
fn deffacts_rejects_local_reads_even_after_an_earlier_bind() {
    for facts in [
        "(first (bind ?x 3) ?x)",
        "(first (bind ?x 3)) (second ?x)",
        "(first (if TRUE then (bind ?x 3) ?x))",
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        assert!(engine
            .load_str(&format!("(deffacts seed {facts})"))
            .is_err());
        engine.reset().unwrap();
        assert_eq!(engine.fact_count(), 0);
    }
}

#[test]
fn load_facts_stays_literal_only_and_preserves_earlier_facts_on_failure() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("expressions.fct");
    let escaped = path
        .to_str()
        .unwrap()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    for invalid in [
        "(bad (mark))",
        "(bad ?*g*)",
        "(bad ?local)",
        "(item (one (mark)))",
        "(item (one ?*g*))",
        "(item (many (create$ a b)))",
        "(item (many ?*g*))",
    ] {
        std::fs::write(&path, format!("(before 7)\n{invalid}\n(after 9)\n")).unwrap();
        let mut engine = Engine::with_rules(&format!(
            "(deftemplate item (slot one) (multislot many))
             (defglobal ?*g* = 5 ?*calls* = 0)
             (deffunction mark () (bind ?*calls* (+ ?*calls* 1)) ?*calls*)
             (defrule read => (load-facts \"{escaped}\") (printout t continued))"
        ))
        .unwrap();
        let result = engine.run(RunLimit::Unlimited).unwrap();
        // As in CLIPS, a content error halts the rule after the prefix loads.
        assert_eq!(result.halt_reason, HaltReason::ActionError, "{invalid}");
        let diagnostics = format!("{:?}", engine.action_diagnostics());
        assert!(
            diagnostics.contains("Function load-facts encountered an error"),
            "{diagnostics}"
        );
        assert_eq!(engine.get_output("t"), None, "{invalid}");
        assert_eq!(integers(&engine, "before"), [7]);
        assert!(engine.find_facts("after").unwrap().is_empty());
        assert!(engine.find_facts("bad").unwrap().is_empty());
        assert_eq!(engine.fact_count(), 1, "{invalid}");
        assert!(matches!(
            engine.get_global("calls"),
            Some(Value::Integer(0))
        ));
    }
}

fn load_both_ways(source: &str, check: impl Fn(&Engine)) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("source.clp");
    std::fs::write(&path, source).unwrap();
    for from_file in [false, true] {
        let mut engine = Engine::new(EngineConfig::default());
        let loaded = if from_file {
            engine.load_file(&path)
        } else {
            engine.load_str(source)
        };
        assert!(loaded.is_ok(), "from_file={from_file}: {loaded:?}");
        assert_eq!(engine.current_module(), "B", "from_file={from_file}");
        check(&engine);
    }
}

fn template_slot(engine: &Engine, slot: &str) -> Vec<Value> {
    engine
        .facts()
        .unwrap()
        .filter(|(_, fact)| matches!(fact, Fact::Template(_)))
        .map(|(handle, _)| engine.get_fact_slot_by_name(handle, slot).unwrap().clone())
        .collect()
}

/// A top-level assertion runs in the module current at its source position.
/// CLIPS 6.30 batches this source and prints `f-1 (p 1)` for `(facts A)`,
/// with B left current.
#[test]
fn source_assertions_call_functions_of_the_module_current_at_their_position() {
    load_both_ways(
        "(defmodule A (export ?ALL))
         (deffunction value () 1)
         (assert (p (value)))
         (defmodule B)
         (deffunction value () 2)",
        |engine| assert_eq!(integers(engine, "p"), [1]),
    );
}

/// CLIPS 6.30 prints `f-1 (item (n 3))` and `f-2 (item (n 1))` for `(facts A)`.
#[test]
fn source_assertions_resolve_templates_of_the_module_current_at_their_position() {
    load_both_ways(
        "(defmodule A (export ?ALL))
         (deftemplate A::item (slot n))
         (assert (item (n (+ 1 2))))
         (assert (item (n 1)))
         (defmodule B)",
        |engine| {
            let mut values = template_slot(engine, "n");
            values.sort_by_key(|value| match value {
                Value::Integer(n) => *n,
                _ => panic!("expected an integer slot, got {value:?}"),
            });
            assert!(matches!(
                values.as_slice(),
                [Value::Integer(1), Value::Integer(3)]
            ));
        },
    );
}

/// CLIPS 6.30 prints `f-1 (q 5)` for `(facts A)`.
#[test]
fn source_assertions_read_globals_of_the_module_current_at_their_position() {
    load_both_ways(
        "(defmodule A (export ?ALL))
         (defglobal A ?*x* = 5)
         (assert (q ?*x*))
         (defmodule B)
         (defglobal B ?*x* = 7)",
        |engine| assert_eq!(integers(engine, "q"), [5]),
    );
}

/// CLIPS 6.30 parses a whole `(assert ...)` before executing it. Static errors
/// assert nothing: `[TMPLTDEF2] The single field slot n can only contain a
/// single field value.`, `[EXPRNPSR3] Missing function declaration for
/// missing-function.` and `[TMPLTDEF1] Invalid slot zz not defined in
/// corresponding deftemplate item.` each leave only `(initial-fact)`.
#[test]
fn a_static_error_in_any_fact_rejects_the_whole_assert() {
    for source in [
        "(assert (a) (item (n (create$ 3))) (b))",
        "(assert (before (+ 1 2)) (bad (missing-function)) (after))",
        "(assert (g) (item (zz 1)) (h))",
    ] {
        let mut engine = Engine::with_rules("(deftemplate item (slot n))").unwrap();
        assert!(engine.load_str(source).is_err(), "{source}");
        assert_eq!(engine.fact_count(), 0, "{source}");
    }
}

/// Evaluation errors stop the command and keep earlier facts. CLIPS 6.30
/// reports `[PRNTUTIL7] Attempt to divide by zero in / function.`,
/// `[EVALUATN1] Variable missing is unbound` and `[GLOBLDEF1] Global variable
/// ?*undefined* is unbound.` and keeps `(e)`, `(before 3)` and `(i)`. It also
/// inserts the failing fact with no fields (`(bad)`); Ferric does not.
#[test]
fn an_evaluation_error_keeps_the_facts_already_asserted() {
    for (source, kept) in [
        ("(assert (e) (bad (/ 1 0)) (f))", "e"),
        (
            "(assert (before (+ 1 2)) (bad prefix ?missing suffix) (after))",
            "before",
        ),
        ("(assert (i) (bad ?*undefined*) (j))", "i"),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        assert!(engine.load_str(source).is_err(), "{source}");
        assert_eq!(engine.fact_count(), 1, "{source}");
        assert_eq!(engine.find_facts(kept).unwrap().len(), 1, "{source}");
        assert!(engine.find_facts("bad").unwrap().is_empty(), "{source}");
    }
}

/// A local named with a colon is one operand, as in rule actions. CLIPS 6.30
/// asserts `(row 7 7)` and `(item (n 3) (tags 3))`.
#[test]
fn colon_named_locals_are_single_assertion_operands() {
    let mut engine = Engine::with_rules("(deftemplate item (slot n) (multislot tags))").unwrap();
    engine
        .load_str("(assert (row (bind ?x:y 7) ?x:y))")
        .unwrap();
    engine
        .load_str("(assert (item (n (bind ?a:b 3)) (tags ?a:b)))")
        .unwrap();
    assert_eq!(integers(&engine, "row"), [7, 7]);
    assert!(matches!(
        template_slot(&engine, "n").as_slice(),
        [Value::Integer(3)]
    ));
    let tags = template_slot(&engine, "tags");
    let [Value::Multifield(tags)] = tags.as_slice() else {
        panic!("expected one multislot value");
    };
    assert!(matches!(tags.as_slice(), [Value::Integer(3)]));
}

/// CLIPS 6.30 rejects the slot-style fact with `[PRNTUTIL2] Syntax Error` and
/// keeps only `(ok 1)`.
#[test]
fn load_facts_reports_an_unknown_template_for_slot_style_facts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("unknown.fct");
    std::fs::write(&path, "(ok 1)\n(person (name bob))\n(after 2)\n").unwrap();
    let escaped = path
        .to_str()
        .unwrap()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let mut engine = Engine::with_rules(&format!(
        "(defrule read => (load-facts \"{escaped}\") (printout t continued))"
    ))
    .unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
    let diagnostics = format!("{:?}", engine.action_diagnostics());
    assert!(
        diagnostics.contains("unknown template `person`"),
        "{diagnostics}"
    );
    assert_eq!(engine.get_output("t"), None);
    assert_eq!(integers(&engine, "ok"), [1]);
    assert_eq!(engine.fact_count(), 1);
}

/// Void results are omitted from ordered facts. CLIPS 6.30 asserts
/// `(row before after)`.
#[test]
fn void_results_are_omitted_from_asserted_ordered_fields() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str("(assert (row before (printout nil x) after))")
        .unwrap();
    let fields: Vec<_> = ordered(&engine, "row")
        .iter()
        .map(|value| {
            let Value::Symbol(symbol) = value else {
                panic!("expected a symbol, got {value:?}");
            };
            engine.resolve_core_symbol(*symbol).unwrap().to_owned()
        })
        .collect();
    assert_eq!(fields, ["before", "after"]);
}

/// The value that `=(+ 1 2)` supplies, by each way to assert a fact or to change
/// a slot. `facts/527_*` in the corpus holds the CLIPS evidence.
#[test]
fn an_equals_sign_may_introduce_a_call_wherever_a_fact_is_asserted() {
    const TEMPLATE: &str = "(deftemplate item (slot n) (multislot tags))
        (deftemplate late (slot n (default-dynamic
          (progn (assert (item (n =(+ 1 2)) (tags = (create$ 3)))) 0))))";
    for source in [
        "(deffacts d (item (n =(+ 1 2)) (tags =(create$ 3))))",
        "(assert (item (n =(+ 1 2)) (tags = (create$ 3))))",
        "(defrule r => (assert (item (n =(+ 1 2)) (tags =(create$ 3)))))",
        "(defrule r => (bind ?z (assert (item (n =(+ 1 2)) (tags =(create$ 3))))))",
        "(defrule r => (if TRUE then (assert (item (n =(+ 1 2)) (tags =(create$ 3))))))",
        "(deffunction f () (assert (item (n =(+ 1 2)) (tags =(create$ 3))))) (defrule r => (f))",
        "(defmethod f () (assert (item (n =(+ 1 2)) (tags =(create$ 3))))) (defrule r => (f))",
        "(defmethod f ((?x (progn (assert (item (n =(+ 1 2)) (tags =(create$ 3)))) TRUE))) ?x)
         (defrule r => (f 1))",
        "(defglobal ?*g* = (progn (assert (item (n =(+ 1 2)) (tags =(create$ 3)))) 0))",
        "(deffacts d (other (progn (assert (item (n =(+ 1 2)) (tags =(create$ 3)))) 0)))",
        "(deffacts d (late))",
        "(defrule r (declare (salience
           (progn (assert (item (n =(+ 1 2)) (tags =(create$ 3)))) 0))) =>)",
        "(defrule r => (assert-string \"(item (n =(+ 1 2)) (tags =(create$ 3)))\"))",
        "(defrule r => (eval \"(assert (item (n =(+ 1 2)) (tags =(create$ 3))))\"))",
        "(deffacts d (item)) (defrule r ?f <- (item (n nil))
           => (modify ?f (n =(+ 1 2)) (tags =(create$ 3))))",
        "(deffacts d (item)) (defrule r ?f <- (item (n nil))
           => (bind ?z (duplicate ?f (n =(+ 1 2)) (tags =(create$ 3)))))",
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str(TEMPLATE).unwrap();
        engine
            .load_str("(defrule seen (item (n 3) (tags 3)) => (printout t seen))")
            .unwrap();
        engine
            .load_str(source)
            .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
        // These assert while they load, before the reset.
        if !(source.starts_with("(assert") || source.contains("salience")) {
            engine.reset().unwrap();
        }
        engine.run(RunLimit::Count(10)).unwrap();
        assert!(engine.action_diagnostics().is_empty(), "{source}");
        assert_eq!(engine.get_output("t"), Some("seen"), "{source}");
    }
    // A command of the host.
    let mut engine = Engine::with_rules(TEMPLATE).unwrap();
    engine
        .eval_str("(assert (data =(+ 1 2)) (item (tags =(create$ 3))))")
        .unwrap();
    assert_eq!(integers(&engine, "data"), [3]);
    // A condition cannot assert, but its construct loads, as in CLIPS.
    engine
        .load_str("(defrule c (test (assert (item (n =(+ 1 2))))) =>)")
        .unwrap();
}

#[test]
fn an_equals_sign_that_introduces_no_call_rejects_the_construct() {
    for field in ["= 1", "=", "= ?x", "= x", "= ()", "= =(+ 1 2)", "= ?f:n"] {
        for source in [
            format!("(deffacts d (a {field}))"),
            format!("(assert (a {field}))"),
            format!("(assert (item (n {field})))"),
            format!("(defrule r (g ?x) => (assert (a {field})))"),
            format!("(defrule r (g ?x) => (assert (item (n {field}))))"),
            format!("(deffunction f (?x) (assert (item (tags {field}))))"),
            format!("(defrule r ?x <- (g) => (modify ?x (n {field})))"),
            format!("(defrule r ?x <- (g) => (printout t (duplicate ?x (n {field}))))"),
        ] {
            let mut engine =
                Engine::with_rules("(deftemplate item (slot n) (multislot tags))").unwrap();
            assert!(engine.load_str(&source).is_err(), "{source}");
        }
    }
    for source in [
        "(assert (= 1))",
        "(deffacts d (= 1))",
        "(defrule r => (assert (= 1)))",
        "(defrule r => (assert (: 1)))",
        "(defrule r => (assert x))",
    ] {
        assert!(Engine::with_rules(source).is_err(), "{source}");
    }
}
