//! Inputs and untimed checks for the separate lifecycle and traversal phases.

use std::fmt::Write as _;

use ferric_rules::runtime::{Engine, EngineConfig, HaltReason, RunLimit};

pub fn consume_source(count: usize) -> String {
    let mut source = String::from("(deffacts startup\n");
    for i in 0..count {
        writeln!(source, "(item {i})").unwrap();
    }
    source.push_str(")\n(defrule consume ?f <- (item ?i) => (retract ?f) (assert (done ?i)))");
    source
}

pub fn prepare(source: &str) -> Engine {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(source).unwrap();
    engine.reset().unwrap();
    engine
}

pub fn completed(source: &str) -> Engine {
    let mut engine = prepare(source);
    engine.run(RunLimit::Unlimited).unwrap();
    engine
}

pub fn check_consumed(engine: &Engine, count: usize) {
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.agenda_len(), 0, "unconsumed activations");
    assert!(engine.find_facts("item").unwrap().is_empty());
    assert_eq!(engine.fact_count(), count);
    // The host iterator and relation lookup do not promise assertion order.
    // Depth strategy consumes the most recently inserted item first.
    let listing = engine.fact_listing();
    assert_eq!(listing.len(), count + 1);
    for ((_, fact), i) in listing[1..].iter().zip((0..count).rev()) {
        assert_eq!(
            engine.format_fact(fact).unwrap(),
            format!("(done {i})"),
            "wrong result order"
        );
    }
}

pub fn check_cycles(engine: &mut Engine, count: usize) {
    for _ in 0..2 {
        engine.reset().unwrap();
        assert_eq!(engine.fact_count(), count, "missing input");
        assert_eq!(engine.agenda_len(), count);
        let run = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(run.halt_reason, HaltReason::AgendaEmpty);
        assert_eq!(run.rules_fired, count);
        check_consumed(engine, count);
        let again = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(again.halt_reason, HaltReason::AgendaEmpty);
        assert_eq!(again.rules_fired, 0);
        assert!(engine.action_diagnostics().is_empty());
    }
}

pub fn check_lifecycle(source: &str, count: usize) {
    let mut engine = Engine::new(EngineConfig::utf8());
    let loaded = engine.load_str(source).unwrap();
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    check_cycles(&mut engine, count);
}

pub fn grouped_items(count: usize) -> String {
    items_by_group(count, 100)
}

pub fn items_by_group(count: usize, groups: usize) -> String {
    let mut source = String::from("(deftemplate item (slot id) (slot group))\n(deffacts seed\n");
    for i in 0..count {
        writeln!(source, "(item (id {i}) (group {}))", i % groups).unwrap();
    }
    source.push_str(
        ")\n(deffunction query (?n) (length$ (find-all-facts ((?f item)) (= ?f:group ?n))))",
    );
    source
}

pub const GROUP_QUERY: &str = "(query 7)";

pub fn traverse(engine: &mut Engine, call: &str) -> i64 {
    super::integer(&engine.eval_str(call).unwrap())
}

pub fn check_traversals(source: &str, facts: usize, expected: i64, miss: &str) {
    let mut engine = Engine::new(EngineConfig::utf8());
    let loaded = engine.load_str(source).unwrap();
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    for _ in 0..2 {
        engine.reset().unwrap();
        assert_eq!(engine.fact_count(), facts);
        // Each eval returns its own value. Probe an empty result as well so
        // reusing a stale answer cannot satisfy all calls.
        assert_eq!(traverse(&mut engine, GROUP_QUERY), expected);
        assert_eq!(traverse(&mut engine, GROUP_QUERY), expected);
        assert_eq!(traverse(&mut engine, miss), 0, "stale count");
        assert_eq!(traverse(&mut engine, GROUP_QUERY), expected);
        assert_eq!(engine.fact_count(), facts);
        assert!(engine.action_diagnostics().is_empty());
        super::verify_run(&mut engine, 0);
        assert!(engine.action_diagnostics().is_empty());
    }
}
