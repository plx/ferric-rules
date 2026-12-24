//! Patterns with very many multifield captures, and facts that match in many
//! ways.

use ferric_rules_runtime::{Engine, EngineConfig, RunLimit};

/// Run on a stack that native recursion over the captures of a pattern would
/// overflow.
fn on_a_small_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}

/// Rules with many captures at a join and in a negation.
fn wide_engine(captures: usize) -> Engine {
    let captures = "$? ".repeat(captures);
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str(&format!(
            "(defrule positive (seq {captures} x) => (printout t positive crlf))
             (defrule negative (go) (not (seq {captures} x)) => (printout t negative crlf))"
        ))
        .unwrap();
    engine
}

fn run(engine: &mut Engine) -> String {
    engine.run(RunLimit::Unlimited).unwrap();
    let output = engine.get_output("t").unwrap_or_default().to_owned();
    engine.clear_output_channel("t");
    output
}

#[test]
fn thousands_of_captures_match_without_native_recursion() {
    on_a_small_stack(|| {
        let mut engine = wide_engine(16_000);
        engine.load_str("(assert (go))").unwrap();
        assert_eq!(run(&mut engine), "negative\n");
        engine.load_str("(assert (seq x))").unwrap();
        assert_eq!(run(&mut engine), "positive\n");
        let seq = engine.find_facts("seq").unwrap()[0].0;
        engine.retract(seq).unwrap();
        assert_eq!(run(&mut engine), "negative\n");
        engine.rete().debug_assert_consistency();
    });
}

#[cfg(feature = "serde")]
#[test]
fn thousands_of_captures_survive_a_snapshot_without_native_recursion() {
    use ferric_rules_runtime::SerializationFormat;

    on_a_small_stack(|| {
        // More of them would exceed the work allowed for validation.
        let mut engine = wide_engine(1_500);
        engine.load_str("(assert (go) (seq x))").unwrap();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(run(&mut restored), "positive\n");
            let seq = restored.find_facts("seq").unwrap()[0].0;
            restored.retract(seq).unwrap();
            assert_eq!(run(&mut restored), "negative\n");
        }
    });
}

/// A join finds a fact's splits in batches. That must not show, whether the
/// fact, its partner or the rule comes last.
#[test]
fn matches_found_in_batches_keep_their_order() {
    const RULES: &str = "
        (defrule plain (row $?a $?b) => (printout t (length$ ?a) \" \"))
        (defrule joined (key ?k) (row $?a ?k $?b) => (printout t \"k\" (length$ ?a) \" \"))";
    const WIDTH: usize = 200;
    let row = format!("(assert (row {}))", "x ".repeat(WIDTH));
    let split = |prefix: &str, lengths: Vec<usize>| {
        let printed = lengths.iter().map(|length| format!("{prefix}{length} "));
        printed.collect::<String>()
    };
    // Longest first capture first, so the last activation has the shortest.
    let plain = split("", (0..=WIDTH).collect());
    let joined = split("k", (0..WIDTH).collect());

    for sources in [
        [RULES, "(assert (key x))", &row],
        [RULES, &row, "(assert (key x))"],
        ["(assert (key x))", &row, RULES],
        [&row, "(assert (key x))", RULES],
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        for source in sources {
            engine.load_str(source).unwrap();
        }
        let output = run(&mut engine);
        let (of_plain, of_joined): (Vec<_>, Vec<_>) = output
            .split_inclusive(' ')
            .partition(|text| !text.starts_with('k'));
        assert_eq!(of_plain.concat(), plain, "{sources:?}");
        assert_eq!(of_joined.concat(), joined, "{sources:?}");
        engine.rete().debug_assert_consistency();
    }
}
