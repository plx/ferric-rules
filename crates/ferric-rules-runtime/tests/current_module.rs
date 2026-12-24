//! The current module that hosts see follows the focus stack, as `EnvFocus`,
//! `EnvPopFocus` and `EnvRun` make it do in CLIPS 6.30.

use ferric_rules_core::Value;
use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

const TWO_MODULES: &str = r#"
    (defmodule MAIN (export ?ALL))
    (deftemplate go)
    (defglobal ?*g* = main)
    (defrule m1 (declare (salience 1)) => (focus A))
    (defrule m2 => (printout t "m2" crlf))
    (defmodule A (import MAIN deftemplate ?ALL))
    (defglobal ?*g* = a)
    (defrule a1 (declare (salience 1)) => (printout t "a1" crlf))
    (defrule a2 => (printout t "a2" crlf))
    (defrule pushed (declare (auto-focus TRUE)) (go) => (printout t "pushed" crlf))
"#;

fn state(engine: &Engine) -> (&str, Vec<&str>) {
    (engine.current_module(), engine.get_focus_stack())
}

#[test]
fn focus_calls_select_the_current_module() {
    let mut engine = Engine::with_rules(TWO_MODULES).unwrap();
    assert_eq!(state(&engine), ("MAIN", vec!["MAIN"]));
    engine.push_focus("A").unwrap();
    assert_eq!(state(&engine), ("A", vec!["MAIN", "A"]));
    engine.load_str("(defrule loaded =>)").unwrap();
    assert!(engine.rules().iter().any(|(rule, _)| *rule == "loaded"));
    assert!(engine.current_module_rule_names().contains(&"loaded"));
    // Focusing the module on top again still selects it.
    engine.load_str("(defmodule B)").unwrap();
    assert_eq!(state(&engine), ("B", vec!["MAIN", "A"]));
    engine.push_focus("A").unwrap();
    assert_eq!(state(&engine), ("A", vec!["MAIN", "A"]));
    engine.set_focus("MAIN").unwrap();
    assert_eq!(state(&engine), ("MAIN", vec!["MAIN"]));
    // So does an auto-focus push from a host assertion.
    engine
        .assert_template("go", &[] as &[&str], Vec::<Value>::new())
        .unwrap();
    assert_eq!(state(&engine), ("A", vec!["MAIN", "A"]));
    engine.reset().unwrap();
    assert_eq!(state(&engine), ("MAIN", vec!["MAIN"]));
}

/// A run that stops early pops the focuses with nothing left to fire. A run
/// that drains the stack keeps the module of the last focus.
#[test]
fn a_run_leaves_the_module_of_the_next_focus_current() {
    let mut stepped = Engine::with_rules(TWO_MODULES).unwrap();
    let mut limited = Engine::with_rules(TWO_MODULES).unwrap();
    for expected in [
        ("A", vec!["MAIN", "A"]),
        ("A", vec!["MAIN", "A"]),
        ("MAIN", vec!["MAIN"]),
        ("MAIN", vec![]),
    ] {
        assert!(stepped.step().unwrap().is_some());
        assert_eq!(state(&stepped), expected);
        let result = limited.run(RunLimit::Count(1)).unwrap();
        assert_eq!(result.halt_reason, HaltReason::LimitReached);
        assert_eq!(state(&limited), expected);
    }
    assert!(stepped.step().unwrap().is_none());
    assert_eq!(limited.get_output("t"), Some("a1\na2\nm2\n"));

    let mut engine = Engine::with_rules(TWO_MODULES).unwrap();
    engine.set_focus("A").unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(state(&engine), ("A", vec![]));
}

/// An action error leaves the rule's callables and modules like a normal end.
#[test]
fn an_action_error_restores_the_current_module() {
    let mut engine = Engine::with_rules(
        r#"(defmodule MAIN (export ?ALL))
           (deffunction fail () (focus B) (build "(defmodule X)") (+ 1 (nth$ 1 (create$ a))))
           (defrule m => (fail))
           (defrule later (declare (salience -1)) =>)
           (defmodule A (import MAIN ?ALL))
           (defrule a => (focus B) (fail))
           (defmodule B)"#,
    )
    .unwrap();
    engine.set_focus("A").unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
    assert_eq!(state(&engine), ("A", vec![]));
    engine.set_focus("MAIN").unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
    assert_eq!(state(&engine), ("MAIN", vec!["MAIN"]));
}

/// A rule of MAIN with these actions, another one that fires later, and one of A.
fn leaving(actions: &str) -> String {
    format!(
        "(defmodule A)
         (defrule MAIN::go => (printout t go crlf) {actions})
         (defrule MAIN::later (declare (salience -1)) => (printout t later crlf))
         (defrule A::a => (printout t a crlf))"
    )
}

/// A run split into chunks ends like one run, also when the loaded source left
/// a module current that is never focused.
#[test]
fn a_chunked_run_ends_with_the_module_of_one_run() {
    let sources = [
        TWO_MODULES.to_owned(),
        format!("{TWO_MODULES} (defmodule LAST)"),
        "(defrule r1 =>) (defrule r2 =>) (defrule r3 =>) (defmodule LAST)".to_owned(),
        // A rule takes MAIN off the focus stack, so MAIN does not come back.
        leaving("(focus A) (return)"),
        leaving("(pop-focus) (focus A)"),
        leaving("(clear-focus-stack)"),
    ];
    for source in &sources {
        let engine = || {
            let mut engine = Engine::new(EngineConfig::default());
            engine.load_str(source).unwrap();
            engine
        };
        let mut whole = engine();
        whole.run(RunLimit::Unlimited).unwrap();
        let mut chunked = engine();
        let mut result = chunked.run(RunLimit::Count(1)).unwrap();
        while result.halt_reason == HaltReason::LimitReached {
            result = chunked.continue_run(RunLimit::Count(1)).unwrap();
        }
        assert_eq!(state(&chunked), state(&whole), "{source}");
        assert_eq!(chunked.get_output("t"), whole.get_output("t"), "{source}");
    }
    // Facts that a host asserts between chunks can still fire.
    let mut engine = Engine::with_rules("(defrule r (n ?) =>)").unwrap();
    engine.assert_ordered("n", Value::Integer(1)).unwrap();
    engine.run(RunLimit::Count(1)).unwrap();
    engine.assert_ordered("n", Value::Integer(2)).unwrap();
    let result = engine.continue_run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.rules_fired, 1);
}
