//! Random streams belong to one engine and survive resets and clears without reseeding.
use ferric_rules_runtime::{Engine, EngineConfig, Value};

fn seeded_engine(seed: i64) -> Engine {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(&format!("(assert (seeded (progn (seed {seed}) ready)))"))
        .unwrap();
    engine
}

fn draw(engine: &mut Engine) -> String {
    engine
        .load_str("(assert (sample (progn (printout t (random) crlf) ready)))")
        .unwrap();
    let output = engine.get_output("t").unwrap().to_owned();
    engine.clear_output_channel("t");
    output
}

#[test]
fn resetting_and_clearing_preserve_each_engines_independent_stream() {
    let mut first = seeded_engine(42);
    let mut second = seeded_engine(42);
    assert_eq!(draw(&mut first), "71876166\n");
    assert_eq!(draw(&mut first), "708592740\n");
    assert_eq!(draw(&mut second), "71876166\n");
    first.reset().unwrap();
    assert_eq!(draw(&mut first), "1483128881\n");
    assert_eq!(draw(&mut second), "708592740\n");
    second.clear();
    assert_eq!(draw(&mut second), "1483128881\n");
}

#[test]
fn full_integer_range_is_defined_and_consumes_one_draw() {
    // This is a Ferric guarantee, not a CLIPS oracle: the reference computes
    // the inclusive width in signed long long and overflows for these bounds.
    let mut engine = Engine::new(EngineConfig::default());
    engine.eval_str("(seed 42)").unwrap();
    for (expression, expected) in [
        (
            "(random -9223372036854775808 9223372036854775807)",
            -9_223_372_036_782_899_642,
        ),
        ("(random)", 708_592_740),
        ("(random 9223372036854775807 9223372036854775807)", i64::MAX),
        ("(random)", 907_283_241),
    ] {
        let Value::Integer(actual) = engine.eval_str(expression).unwrap() else {
            panic!("random must return an INTEGER");
        };
        assert_eq!(actual, expected, "{expression}");
    }
}

/// Issue #474: whatever creates an activation, it takes one draw.
#[test]
fn every_new_activation_takes_one_draw() {
    // The seed-42 stream.
    const DRAWS: [i64; 8] = [
        71_876_166,
        708_592_740,
        1_483_128_881,
        907_283_241,
        442_951_012,
        537_146_758,
        1_366_999_021,
        1_854_614_940,
    ];
    let next = |engine: &mut Engine| match engine.eval_str("(random)").unwrap() {
        Value::Integer(draw) => DRAWS.iter().position(|&known| known == draw).unwrap() + 1,
        value => panic!("random must return an INTEGER: {value:?}"),
    };
    let mut engine = Engine::with_rules("(defrule each (item ?) =>)").unwrap();
    // Activations created before the seed drew from the old stream.
    engine.assert_ordered("item", 0_i64).unwrap();
    engine.eval_str("(seed 42)").unwrap();
    let first = engine.assert_ordered("item", 1_i64).unwrap();
    engine.assert_ordered("item", 1_i64).unwrap(); // A duplicate.
    engine.retract(first).unwrap();
    assert_eq!(next(&mut engine), 2);
    // One for each of the facts that an installed rule matches.
    engine.assert_ordered("other", 2_i64).unwrap();
    engine.load_str("(defrule late (other ?) =>)").unwrap();
    assert_eq!(next(&mut engine), 4);
    engine.eval_str("(set-strategy breadth)").unwrap();
    engine
        .run(ferric_rules_runtime::RunLimit::Unlimited)
        .unwrap();
    assert_eq!(next(&mut engine), 5);
    engine.assert_ordered("item", 3_i64).unwrap();
    engine.reset().unwrap();
    engine.assert_ordered("item", 4_i64).unwrap();
    engine.clear();
    assert_eq!(next(&mut engine), 8);
}

#[cfg(feature = "serde")]
#[test]
fn snapshots_include_the_draws_of_pending_activations() {
    use ferric_rules_runtime::SerializationFormat;
    let mut engine = Engine::with_rules("(defrule each (item ?) =>)").unwrap();
    engine.eval_str("(seed 42)").unwrap();
    for item in [1_i64, 2] {
        engine.assert_ordered("item", item).unwrap();
    }
    for &format in SerializationFormat::ALL {
        let bytes = engine.serialize(format).unwrap();
        let mut restored = Engine::deserialize(&bytes, format).unwrap();
        assert_eq!(draw(&mut restored), "1483128881\n");
    }
    assert_eq!(draw(&mut engine), "1483128881\n");
}
