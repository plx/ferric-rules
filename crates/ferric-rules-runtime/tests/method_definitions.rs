//! Defining and redefining methods through source loads, and their indices.

use std::fmt::Write;

use ferric_rules_runtime::{Engine, EngineConfig, RunLimit};

/// What each expression prints, one per line.
fn call(engine: &mut Engine, expressions: &[&str]) -> String {
    let mut rule = "(defrule call =>".to_owned();
    for expression in expressions {
        write!(rule, "(printout t {expression} crlf)").unwrap();
    }
    rule.push(')');
    engine
        .load_str(&rule)
        .unwrap_or_else(|errors| panic!("{errors:?}"));
    engine.reset().unwrap();
    engine.clear_output_channel("t");
    engine.run(RunLimit::Unlimited).unwrap();
    assert!(engine.action_diagnostics().is_empty());
    engine.get_output("t").unwrap_or_default().to_owned()
}

/// `engine` itself, and a copy restored from each snapshot format.
fn with_restored(engine: Engine) -> Vec<Engine> {
    #[cfg(feature = "serde")]
    let mut engines: Vec<_> = ferric_rules_runtime::SerializationFormat::ALL
        .iter()
        .map(|&format| Engine::deserialize(&engine.serialize(format).unwrap(), format).unwrap())
        .collect();
    #[cfg(not(feature = "serde"))]
    let mut engines = Vec::new();
    engines.push(engine);
    engines
}

#[test]
fn methods_after_the_highest_index_start_over_and_survive_snapshots() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(defmethod pick 2147483647 ((?x INTEGER)) integer)
             (defmethod pick ((?x FLOAT)) float)",
        )
        .unwrap();
    for mut engine in with_restored(engine) {
        engine
            .load_str("(defmethod pick ((?x SYMBOL)) symbol)")
            .unwrap();
        assert_eq!(
            call(
                &mut engine,
                &[
                    "(pick 1) (pick 1.0) (pick a)",
                    "(call-specific-method pick 2147483647 1)",
                    "(call-specific-method pick 1 2.0)",
                    "(call-specific-method pick 2 b)",
                ],
            ),
            "integerfloatsymbol\ninteger\nfloat\nsymbol\n"
        );
        engine.debug_assert_consistency();
    }
}

#[test]
fn a_method_index_below_one_is_rejected_without_creating_the_generic() {
    for index in ["0", "-3", "2147483648", "4294967297"] {
        let mut engine = Engine::new(EngineConfig::default());
        let errors = engine
            .load_str(&format!("(defmethod pick {index} ((?x INTEGER)) integer)"))
            .unwrap_err();
        assert!(
            errors[0]
                .to_string()
                .contains("[GENRCPSR6] Method index out of range."),
            "{errors:?}"
        );
        assert!(engine.load_str("(deffunction pick (?x) ?x)").is_ok());
    }
}
