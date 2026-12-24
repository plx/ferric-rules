use ferric_rules::runtime::{Engine, HaltReason, RunLimit};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = Engine::with_rules(include_str!("rules.clp"))?;

    // Pass 1: healthy sensor reports 82C -> high-temp-alert fires.
    let kiln_1 = engine.symbol_value("kiln-1")?;
    engine.assert_ordered("reading", vec![kiln_1, 82_i64.into()])?;

    let result = engine.run(RunLimit::Count(100))?;
    assert_eq!(result.rules_fired, 1);
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert_eq!(engine.find_facts("alert")?.len(), 1);
    assert_eq!(engine.get_output("t"), Some("Alert on kiln-1: 82C\n"));

    // Pass 2: reuse the compiled network with a faulty sensor -> suppressed.
    engine.reset()?;
    engine.assert_ordered_symbol("sensor-error", "kiln-2")?;
    let kiln_2 = engine.symbol_value("kiln-2")?;
    engine.assert_ordered("reading", vec![kiln_2, 90_i64.into()])?;

    let result = engine.run(RunLimit::Count(100))?;
    assert_eq!(result.rules_fired, 1);
    assert!(engine.find_facts("alert")?.is_empty());
    assert_eq!(engine.get_output("t"), None);

    Ok(())
}
