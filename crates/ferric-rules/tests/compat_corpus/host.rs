//! Host-driven lifecycles that the corpus protocol cannot express: top-level
//! assertions and host fact operations between runs.

use ferric_rules::core::{Fact, Value};
use ferric_rules::runtime::{
    Engine, EngineConfig, FactHandle, HaltReason, RunLimit, SerializationFormat,
};

fn run(engine: &mut Engine) -> usize {
    let result = engine.run(RunLimit::Count(1_000)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(
        engine.action_diagnostics().is_empty(),
        "{:?}",
        engine.action_diagnostics()
    );
    result.rules_fired
}

fn restored(engine: &Engine) -> Engine {
    let format = SerializationFormat::RECOMMENDED;
    Engine::deserialize(&engine.serialize(format).unwrap(), format).unwrap()
}

fn loaded(source: &str) -> Engine {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(source).unwrap();
    engine
}

/// Issue #322: top-level `assert` keeps singleton, several, empty and
/// defaulted multislots, also in a restored engine. CLIPS 6.30 prints the
/// same after `(reset)` and these assertions at its prompt.
#[test]
fn top_level_multislot_assertions() {
    let mut engine = loaded(
        "(deftemplate bag (slot id) (multislot left (default seed)) (multislot right))
         (defrule exact-fields (declare (salience 10))
           (bag (id several) (right ?first ?last))
           => (printout t \"two:\" ?first \":\" ?last crlf))
         (defrule observe (bag (id ?id) (left $?left) (right $?right))
           => (printout t ?id \" \" ?left \"|\" ?right crlf))",
    );
    engine.reset().unwrap();
    let mut restored = restored(&engine);
    for engine in [&mut engine, &mut restored] {
        engine
            .load_str(
                "(assert (bag (id singleton) (left d) (right e)))
                 (assert (bag (id several) (left d) (right e f)))
                 (assert (bag (id empty) (left) (right)))
                 (assert (bag (id omitted)))",
            )
            .unwrap();
        assert_eq!(run(engine), 5);
        assert_eq!(
            engine.get_output("t"),
            Some("two:e:f\nomitted (seed)|()\nempty ()|()\nseveral (d)|(e f)\nsingleton (d)|(e)\n")
        );
    }
}

/// Issue #329: facts the host asserts before loading source, and after
/// `clear`, take public fact indices as CLIPS 6.30 top-level assertions do:
/// `clear; assert pre10; assert pre20; load; assert item30; run` prints 3,
/// `reset; assert item30; run` prints 1, and `clear; assert pre10; load;
/// assert item30; run` prints 2. The `initial-fact` variant pins Ferric's
/// own policy: a host-made `initial-fact` is an ordinary user fact, where
/// CLIPS gives it index 0.
#[test]
fn host_assertions_take_public_fact_indices() {
    const SOURCE: &str = "(deftemplate item (slot value))
        (defrule report => (do-for-fact ((?f item)) TRUE (printout t (fact-index ?f) crlf)))";
    for user_initial_fact in [false, true] {
        let preload = |engine: &mut Engine| {
            if user_initial_fact {
                engine.assert_ordered("initial-fact", ()).unwrap();
            } else {
                engine.assert_ordered("pre", 10_i64).unwrap();
            }
        };
        let mut observed = String::new();
        let mut engine = Engine::new(EngineConfig::utf8());
        preload(&mut engine);
        engine.assert_ordered("pre", 20_i64).unwrap();
        engine.load_str(SOURCE).unwrap();
        assert_eq!(engine.fact_count(), 2, "source load keeps both user facts");
        for step in 0..3 {
            if step == 1 {
                engine.reset().unwrap();
            } else if step == 2 {
                engine.clear();
                preload(&mut engine);
                engine.load_str(SOURCE).unwrap();
            }
            engine
                .assert_template("item", &["value"], [30_i64])
                .unwrap();
            assert_eq!(run(&mut engine), 1);
            observed.push_str(engine.get_output("t").unwrap_or(""));
        }
        assert_eq!(engine.fact_count(), 2);
        assert_eq!(
            observed, "3\n1\n2\n",
            "user initial-fact: {user_initial_fact}"
        );
    }
}

/// Issue #321 (PR #352): host retractions and reassertions update the fixed
/// prefix sequence indexes of `patterns/046`, including the partitions and
/// filtered descendants of rows removed before the first run.
#[test]
fn sequence_prefix_indexes_follow_host_retraction_and_reassertion() {
    const GLOBALS: [&str; 12] = [
        "right-empty",
        "right-tail",
        "left-empty",
        "left-tail",
        "right-splits",
        "right-prefix",
        "right-suffix",
        "left-splits",
        "left-prefix",
        "left-suffix",
        "right-selected",
        "left-selected",
    ];
    const COMPLETE: [i64; 12] = [24, 24, 24, 24, 72, 48, 96, 72, 48, 96, 24, 24];
    const AFTER_REMOVAL: [i64; 12] = [23, 24, 24, 24, 70, 46, 92, 72, 48, 96, 23, 24];
    const AFTER_NEW_KEY: [i64; 12] = [24, 24, 25, 25, 72, 48, 96, 75, 50, 100, 24, 25];
    const REMOVED_OUTPUT: &str = "tails:23:24:24:24\nsplits:70:46:92:72:48:96\nselected:23:24\n";
    const REPEATED_ROW: [i64; 7] = [900, 7, 207, 7, 207, 8, 999];

    fn handle(engine: &Engine, relation: &str, expected: &[i64]) -> FactHandle {
        engine
            .find_facts(relation)
            .unwrap()
            .into_iter()
            .find_map(|(handle, fact)| match fact {
                Fact::Ordered(row)
                    if row.fields.len() == expected.len()
                        && row.fields.iter().zip(expected).all(
                            |(field, expected)| matches!(field, Value::Integer(value) if value == expected),
                        ) =>
                {
                    Some(handle)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {relation} {expected:?}"))
    }

    fn check(engine: &mut Engine, firings: usize, counts: &[i64; 12]) {
        assert_eq!(run(engine), firings);
        for (name, expected) in GLOBALS.into_iter().zip(counts) {
            assert!(
                matches!(engine.get_global(name), Some(Value::Integer(value)) if value == expected),
                "{name}: {:?}, expected {expected}",
                engine.get_global(name)
            );
        }
        assert_eq!(engine.get_output("t").unwrap_or(""), REMOVED_OUTPUT);
    }

    let source = std::fs::read_to_string(
        super::corpus_root().join("patterns/046_ordered_sequence_prefix_indexing.clp"),
    )
    .unwrap();
    let mut engine = loaded(&source);
    engine.reset().unwrap();
    let empty = handle(&engine, "tail-after", &[3]);
    let repeated = handle(&engine, "split-after", &REPEATED_ROW);
    engine.retract(empty).unwrap();
    engine.retract(repeated).unwrap();
    check(&mut engine, 285, &AFTER_REMOVAL);

    // Removed rows and completed matches must survive a restore.
    let mut engine = restored(&engine);
    engine
        .assert_ordered("tail-after", vec![Value::Integer(3)])
        .unwrap();
    engine
        .assert_ordered("split-after", REPEATED_ROW.map(Value::Integer).to_vec())
        .unwrap();
    // The empty tail yields one match; the repeated row recreates both
    // partitions and the descendant that passes the later TEST filters.
    check(&mut engine, 4, &COMPLETE);

    let key = handle(&engine, "key-after", &[7, 207]);
    engine.retract(key).unwrap();
    engine
        .assert_ordered("key-after", vec![Value::Integer(7), Value::Integer(207)])
        .unwrap();
    // A new parent recreates two tails, three partitions and one filtered
    // descendant against the resident sequence facts.
    check(&mut engine, 6, &AFTER_NEW_KEY);
}

/// Issue #453: a top-level assertion or deffacts cannot call a function the
/// source defines later. CLIPS 6.30 `batch*` reports
/// `[EXPRNPSR3] Missing function declaration for late.` for each form below
/// and drops it; the function and the rule still load, so `(reset) (run)`
/// prints only `after 3`. An assertion cannot read a later defglobal either, but
/// CLIPS resolves one in a deffacts field when `reset` evaluates it, so there it
/// is not an error.
#[test]
fn top_level_forms_do_not_see_later_definitions() {
    for form in ["(deffacts d (p (late)))", "(assert (p (late)))"] {
        let mut engine = Engine::new(EngineConfig::utf8());
        let errors = engine
            .load_str(&format!(
                "{form}
                 (deffunction late () 3)
                 (deffacts after (after (late)))
                 (defrule show (p ?x) => (printout t \"p \" ?x crlf))
                 (defrule show-after (after ?x) => (printout t \"after \" ?x crlf))"
            ))
            .unwrap_err();
        assert!(
            matches!(&errors[..], [error] if error
                .to_string()
                .contains("[EXPRNPSR3] Missing function declaration for late ")),
            "{form}: {errors:?}"
        );
        assert!(engine.find_facts("p").unwrap().is_empty(), "{form}");
        engine.reset().unwrap();
        assert_eq!(run(&mut engine), 1, "{form}");
        assert_eq!(engine.get_output("t"), Some("after 3\n"), "{form}");
    }

    // An assertion reads it at once: `[GLOBLDEF1] Global variable ?*late* is
    // unbound.` CLIPS then asserts `(p)` without the field; Ferric, nothing.
    let mut engine = Engine::new(EngineConfig::utf8());
    let errors = engine
        .load_str("(assert (p ?*late*)) (defglobal ?*late* = 3) (assert (p after ?*late*))")
        .unwrap_err();
    assert!(
        matches!(&errors[..], [error] if error
            .to_string()
            .contains("unbound global variable `?*late*`")),
        "{errors:?}"
    );
    assert_eq!(engine.find_facts("p").unwrap().len(), 1);

    let mut engine = loaded(
        "(deffacts d (p ?*late*))
         (defglobal ?*late* = 3)
         (defrule show (p ?x) => (printout t \"p \" ?x crlf))",
    );
    engine.reset().unwrap();
    assert_eq!(run(&mut engine), 1);
    assert_eq!(engine.get_output("t"), Some("p 3\n"));
}

/// Issue #473: a top-level assertion runs before the next form is read, so
/// static defaults and defglobal initializers see its effects. CLIPS 6.30
/// prints these values and fact indexes.
#[test]
fn top_level_assertions_run_in_source_order() {
    for (definition, assertion, expected) in [
        (
            "(deftemplate sample (slot n (default ?*n*)))
             (defrule show ?f <- (sample (n ?n)) => (printout t \"n=\" ?n \" \" (fact-index ?f) crlf))",
            "(assert (sample))",
            "n=7 2\n",
        ),
        (
            "(defglobal ?*m* = ?*n*)
             (defrule show ?f <- (m ?m) => (printout t \"m=\" ?m \" \" (fact-index ?f) crlf))",
            "(assert (m ?*m*))",
            "m=7 2\n",
        ),
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(&format!(
                "(defglobal ?*n* = 1)
                 (assert (before (bind ?*n* 7)))
                 {definition}
                 {assertion}"
            ))
            .unwrap();
        let mut restored = restored(&engine);
        for engine in [&mut engine, &mut restored] {
            assert_eq!(run(engine), 1);
            assert_eq!(engine.get_output("t"), Some(expected));
        }
    }
}

/// Issue #473: each interleaved assertion is evaluated in the module that is
/// current at its position. Both modules define a private `value`. CLIPS 6.30
/// prints these two lines after `(focus B) (run)`, in the opposite order
/// (issue #480 tracks the order of rules defined after their facts).
#[test]
fn interleaved_assertions_follow_the_current_module() {
    let mut engine = loaded(
        "(defmodule A (export deftemplate ?ALL))
         (deftemplate seen (slot by) (slot value))
         (deffunction value () 1)
         (assert (seen (by a) (value (value))))
         (defmodule B (import A deftemplate ?ALL))
         (deffunction value () 2)
         (assert (seen (by b) (value (value))))
         (deftemplate copy (slot value (default (value))))
         (assert (copy))
         (defrule show (seen (by ?who) (value ?v)) (copy (value ?c))
           => (printout t ?who \" \" ?v \" \" ?c crlf))",
    );
    assert_eq!(engine.current_module(), "B");
    engine.set_focus("B").unwrap();
    assert_eq!(run(&mut engine), 2);
    let mut lines: Vec<_> = engine.get_output("t").unwrap().lines().collect();
    lines.sort_unstable();
    assert_eq!(lines, ["a 1 2", "b 2 2"]);
}

/// Issue #455: a qualified construct name makes its module current for the
/// top-level assertion after it. `value` is visible only in A. CLIPS 6.30
/// prints `p 1` after `(focus A) (run)`.
#[test]
fn assertions_after_a_qualified_name_run_in_its_module() {
    let mut engine = loaded(
        "(defmodule A (export ?ALL))
         (defmodule B)
         (deffunction A::value () 1)
         (assert (p (value)))
         (defrule A::show (p ?x) => (printout t \"p \" ?x crlf))
         (defmodule C)",
    );
    engine.set_focus("A").unwrap();
    assert_eq!(run(&mut engine), 1);
    assert_eq!(engine.get_output("t"), Some("p 1\n"));
}
