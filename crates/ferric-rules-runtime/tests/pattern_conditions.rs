//! Conditions that CLIPS evaluates in its pattern network run once for each
//! fact, and an error in any condition ends the execution that led to it.
//!
//! The corpus cases `patterns/488_*`, `patterns/445_*` and `*/530_*` compare the
//! results with CLIPS 6.30. These tests cover what a host sees of them.

use ferric_rules_runtime::{ActionError, Engine, EngineConfig, HaltReason, RunLimit, Value};

const TRACE: &str = "(deffunction seen (?x) (printout t \"seen \" ?x crlf) (neq ?x x))";

fn load(source: &str) -> Engine {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(source).unwrap();
    engine
}

fn output(engine: &mut Engine) -> String {
    let text = engine.get_output("t").unwrap_or_default().to_owned();
    engine.clear_output_channel("t");
    text
}

fn eval(engine: &mut Engine, source: &str) {
    engine.eval_str(source).unwrap();
    engine.debug_assert_consistency();
}

fn run(engine: &mut Engine) -> HaltReason {
    let result = engine.run(RunLimit::Unlimited).unwrap();
    engine.debug_assert_consistency();
    result.halt_reason
}

/// The rules of the recorded condition errors.
fn failed_rules(engine: &Engine) -> Vec<Vec<String>> {
    let diagnostics = engine.action_diagnostics().iter();
    diagnostics
        .filter_map(|error| match error {
            ActionError::Condition { rules, .. } => Some(rules.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn rules_with_the_same_constraint_share_its_evaluation() {
    let mut engine = load(TRACE);
    let rule = |name: &str, pattern: &str| {
        format!("(defrule {name} (key ?k) {pattern} => (printout t {name} \" \" ?k crlf))")
    };
    engine
        .load_str(&rule("one", "(item ?x&:(seen ?x) 1)"))
        .unwrap();
    engine
        .load_str(&rule("two", "(item ?y&:(seen ?y) 2)"))
        .unwrap();
    engine
        .load_str(&rule("none", "(not (item ?z&:(seen ?z) 1))"))
        .unwrap();
    eval(&mut engine, "(assert (item a 1))");
    assert_eq!(output(&mut engine), "seen a\n", "once for three rules");
    eval(&mut engine, "(assert (key 1))");
    eval(&mut engine, "(assert (key 2))");
    assert_eq!(output(&mut engine), "", "and not again for a partial match");
    run(&mut engine);
    assert_eq!(output(&mut engine), "one 2\none 1\n");

    // The others go on without the rule whose expression ran so far.
    eval(&mut engine, "(undefrule one)");
    eval(&mut engine, "(assert (item b 1))");
    eval(&mut engine, "(assert (item c 2))");
    assert_eq!(output(&mut engine), "seen b\nseen c\n");
    run(&mut engine);
    assert_eq!(output(&mut engine), "two 1\ntwo 2\n");
}

#[test]
fn a_new_rule_evaluates_its_constraints_on_the_facts_in_order() {
    let mut engine = load(TRACE);
    for fact in ["(item b 1)", "(item x 1)", "(item a 1)", "(item c 2)"] {
        eval(&mut engine, &format!("(assert {fact})"));
    }
    let rule = "(defrule late (item ?x&:(seen ?x) 1) => (printout t late \" \" ?x crlf))";
    engine.load_str(rule).unwrap();
    engine.debug_assert_consistency();
    assert_eq!(output(&mut engine), "seen b\nseen x\nseen a\nseen c\n");
    run(&mut engine);
    assert_eq!(output(&mut engine), "late a\nlate b\n");

    // A second rule with the same pattern takes over what the first one found.
    engine
        .load_str("(defrule later (item ?y&:(seen ?y) 1) => (printout t later crlf))")
        .unwrap();
    assert_eq!(output(&mut engine), "");
    assert_eq!(engine.agenda_len(), 2);
}

#[test]
fn an_error_names_its_rules_and_does_not_fail_a_host_call() {
    let mut engine = load(
        "(defrule plus (item ?x&:(> (+ ?x 1) 0) ?) =>)
         (defrule more (item ?x&:(> (+ ?x 1) 0) ?) (other) =>)
         (defrule joined (limit ?l) (item ? ?x&:(> ?x ?l)) =>)
         (defrule evaluated (item ? ?x&:(evenp ?x)) =>)",
    );
    engine.assert_ordered("limit", 0_i64).unwrap();
    let item = engine
        .assert_ordered("item", [1_i64, 1_i64])
        .map(|_| engine.symbol_value("a").unwrap())
        .unwrap();
    assert!(engine.action_diagnostics().is_empty());
    let fact = engine
        .assert_ordered("item", vec![item.clone(), item])
        .unwrap();
    assert!(engine.get_fact(fact).unwrap().is_some());
    let mut failed = failed_rules(&engine);
    failed.sort();
    assert_eq!(failed, [&["evaluated"][..], &["joined"], &["plus", "more"]]);
    let messages: Vec<_> = engine
        .action_diagnostics()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(
        messages.contains(
            &"condition of rules `plus`, `more`: expression evaluation error: \
              type error in `+`: expected INTEGER or FLOAT, got SYMBOL"
                .to_owned()
        ),
        "{messages:?}"
    );

    // The error ended nothing but the call: conditions work as before.
    engine.clear_action_diagnostics();
    engine.assert_ordered("item", [2_i64, 2_i64]).unwrap();
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.agenda_len(), 5);
    engine.retract(fact).unwrap();
    engine.debug_assert_consistency();
}

/// A comparison is an error of the function that the rule calls, wherever the field
/// stands in the call.
#[test]
fn an_error_names_the_function_in_the_source() {
    for (condition, function) in [
        ("(b ?y&:(> ?x ?y))", ">"),
        ("(b ?y&:(> ?y ?x))", ">"),
        ("(b ?y) (test (> ?x ?y))", ">"),
        ("(b ?y) (test (<= ?x ?y))", "<="),
        ("(b ?y&:(< 1 ?y))", "<"),
        ("(b ?y&:(>= ?x (+ ?y 1)))", "+"),
        ("(b ?y&:(eq (- ?y 1) ?x))", "-"),
        ("(b =(- ?x 1))", "-"),
        ("(b ?y&:(> (+ ?x 1) ?y))", ">"),
        ("(b ?y&:(> (+ ?y -1) ?x))", "+"),
        ("(b ?y&:(!= ?x ?y))", "<>"),
    ] {
        let mut engine = load(&format!("(defrule r (a ?x) {condition} =>)"));
        let first = if condition.contains("=(-") { "s" } else { "1" };
        engine.load_str(&format!("(assert (a {first}))")).unwrap();
        engine.load_str("(assert (b s))").unwrap();
        let error = engine.action_diagnostics()[0].to_string();
        let expected = format!("type error in `{function}`: expected INTEGER or FLOAT, got SYMBOL");
        assert!(error.contains(&expected), "{condition}: {error}");
    }
}

#[test]
fn an_error_names_all_rules_that_share_the_condition() {
    for (one, two, fact) in [
        ("?x&:(evenp ?x)", "?y&:(evenp ?y)", "a"),
        // The patterns part after the constraint.
        ("?x&:(evenp ?x) 1", "?x&:(evenp ?x) 2", "a 1"),
        ("$? ?x&:(evenp ?x) 1", "$? ?x&:(evenp ?x) 2", "a 1"),
        ("?x&:(> ?x 0)", "?y&:(> ?y 0)", "a"),
        ("?x&:(> ?x 0) ?", "?x&:(> ?x 0) ?y&:(evenp ?y)", "a 1"),
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        for (name, pattern) in [("one", one), ("two", two), ("other", "?")] {
            let rule = format!("(defrule {name} (key) (item {pattern}) =>)");
            engine.load_str(&rule).unwrap();
        }
        eval(&mut engine, &format!("(assert (item {fact}))"));
        let mut rules = failed_rules(&engine).concat();
        rules.sort();
        assert_eq!(rules, ["one", "two"], "{one}, {two}");
    }
}

#[test]
fn an_error_ends_an_assertion_of_several_facts() {
    let assertion = "(assert (item 1) (item a) (item 2)) ";
    let mut engine = load("(defrule positive (item ?x&:(> ?x 0)) =>)");
    let loaded = engine
        .load_str(&format!("{assertion} (assert (item 3))"))
        .unwrap();
    assert_eq!(loaded.asserted_facts.len(), 3, "the next form goes on");
    assert_eq!(engine.find_facts("item").unwrap().len(), 3);
    assert_eq!(failed_rules(&engine), [["positive"]]);

    engine.reset().unwrap();
    let value = engine.eval_str(&format!("(if {assertion} then 1 else 2)"));
    assert!(matches!(value.unwrap(), Value::Integer(2)));
    assert_eq!(engine.find_facts("item").unwrap().len(), 2);
    assert_eq!(failed_rules(&engine), [["positive"]]);
}

#[test]
fn an_error_ends_a_reset_without_failing_it() {
    let mut engine = load(
        "(deffacts first (item 1) (item a) (item 2))
         (deffacts second (item 3))
         (defrule positive (item ?x&:(> ?x 0)) => (printout t ?x crlf))",
    );
    engine.reset().unwrap();
    engine.debug_assert_consistency();
    assert_eq!(engine.find_facts("item").unwrap().len(), 2);
    assert_eq!(failed_rules(&engine), [["positive"]]);
    assert_eq!(run(&mut engine), HaltReason::AgendaEmpty);
    assert_eq!(output(&mut engine), "1\n");

    // The rules that match without a fact all run before the reset stops.
    let mut engine = load(
        "(defglobal ?*limit* = a)
         (deffacts facts (item 1))
         (defrule free => (printout t free crlf))
         (defrule tested (test (> ?*limit* 0)) => (printout t tested crlf))",
    );
    engine.reset().unwrap();
    assert_eq!(engine.facts().unwrap().count(), 0);
    run(&mut engine);
    assert_eq!(output(&mut engine), "free\n");
}

/// `patterns/530_*` has what CLIPS prints in such cases.
#[test]
fn an_error_in_an_action_halts_the_conditions_until_the_operation_ends() {
    let mut engine = load(
        "(deffunction say (?tag) (printout t ?tag crlf) TRUE)
         (defrule no-b (key) (not (b)) (test (say no-b)) =>)
         (defrule no-c (key) (not (c)) (test (say no-c)) =>)
         (defrule r (go) ?f <- (b) => (retract none ?f) (printout t \"never\" crlf))",
    );
    engine.eval_str("(assert (b) (c) (d) (go) (key))").unwrap();
    assert_eq!(run(&mut engine), HaltReason::ActionError);
    assert!(engine.find_facts("b").unwrap().is_empty());
    assert_eq!(output(&mut engine), "");
    // The first error is the only one to report.
    assert_eq!(engine.action_diagnostics().len(), 1);
    assert!(failed_rules(&engine).is_empty());

    // The host's next operation starts over, and so does one after an
    // expression that failed.
    let c = engine.find_facts("c").unwrap()[0].0;
    engine.retract(c).unwrap();
    assert_eq!(output(&mut engine), "no-c\n");
    assert_eq!(engine.agenda_len(), 1);
    engine.eval_str("(retract none 3)").unwrap_err();
    assert!(engine.find_facts("d").unwrap().is_empty());
    engine.eval_str("(assert (b))").unwrap();
    // Evaluated for the fact that is about to block, and when it goes.
    assert_eq!(output(&mut engine), "no-b\n");
    let b = engine.find_facts("b").unwrap()[0].0;
    engine.retract(b).unwrap();
    assert_eq!(output(&mut engine), "no-b\n");
}

/// Only an error in a condition leaves the reset without an error of its own.
#[test]
fn a_reset_reports_the_error_of_a_retract_in_an_initializer() {
    for (source, message) in [
        (
            "(deffunction drop (?x) (retract ?x) 5)
             (deffacts d (a) (b =(drop none)) (c))",
            "deffacts `d` initializer failed",
        ),
        (
            "(deftemplate t (slot x))
             (deffunction drop (?x) (retract ?x) 5)
             (deffacts d (t (x =(drop none))) (c))",
            "deffacts `d` initializer failed",
        ),
        (
            "(deffunction drop (?x) 5)
             (defglobal ?*x* = (drop none))
             (deffunction drop (?x) (retract ?x) 5)
             (deffacts d (c))",
            "defglobal `x` initializer failed",
        ),
    ] {
        let mut engine = load(source);
        engine
            .load_str("(defrule resets (go) => (reset) (assert (never)))")
            .unwrap();
        let error = engine.reset().unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
        assert!(error.contains("type error in `retract`"), "{error}");
        assert!(engine.find_facts("c").unwrap().is_empty());

        engine.load_str("(assert (go))").unwrap();
        assert_eq!(run(&mut engine), HaltReason::ActionError);
        let messages = engine.action_diagnostics();
        assert_eq!(messages.len(), 1, "{messages:?}");
        let error = messages[0].to_string();
        assert!(error.contains(message), "{error}");
        assert!(engine.find_facts("never").unwrap().is_empty());
    }
}

/// `facts/530_retract_expansion_after_error` has what CLIPS does in such cases.
#[test]
fn an_error_of_a_retract_is_reported_once_whether_or_not_the_rule_goes_on() {
    for (target, goes_on) in [
        ("(nth$ 1 (create$ (expand$ (create$ 1 2))))", false),
        (
            "(if (and FALSE (expand$ (create$ 1 2))) then 1 else 2)",
            true,
        ),
    ] {
        let mut engine = load(&format!(
            "(defrule r (go) => (retract none {target} 3) (assert (on)))"
        ));
        eval(&mut engine, "(assert (a) (b) (c) (go))");
        let reason = if goes_on {
            HaltReason::AgendaEmpty
        } else {
            HaltReason::ActionError
        };
        assert_eq!(run(&mut engine), reason, "{target}");
        let facts = |relation| engine.find_facts(relation).unwrap().len();
        assert_eq!(facts("a"), 1);
        assert_eq!(facts("b"), usize::from(!goes_on), "{target}");
        assert_eq!(facts("c"), 0, "{target}");
        assert_eq!(facts("on"), usize::from(goes_on), "{target}");
        let [error] = engine.action_diagnostics() else {
            panic!("{target}: {:?}", engine.action_diagnostics());
        };
        assert!(error.to_string().contains("type error in `retract`"));
    }
}

#[test]
fn a_clear_after_an_error_changes_nothing() {
    let mut engine = load(
        "(defrule positive (item ?x&:(> ?x 0)) =>)
         (defrule clears ?go <- (go ?x) => (retract ?go) (if (assert (item ?x)) then (clear)))",
    );
    for (item, reason, left) in [
        ("a", HaltReason::ActionError, 1),
        // Without an error, the rule at least loses the facts.
        ("1", HaltReason::AgendaEmpty, 0),
    ] {
        eval(&mut engine, &format!("(assert (go {item}))"));
        assert_eq!(run(&mut engine), reason);
        let notice = engine.get_output("werror").unwrap_or_default().to_owned();
        engine.clear_output_channel("werror");
        assert!(notice.starts_with("[CONSTRCT1] "), "{notice}");
        assert_eq!(engine.find_facts("item").unwrap().len(), left);
        assert_eq!(engine.rules().len(), 2);
    }
}

/// As in CLIPS, which gives TRUE nevertheless.
#[test]
fn a_load_after_an_error_defines_nothing() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), "(defrule loaded =>)").unwrap();
    let path = file.path().to_string_lossy().replace('\\', "\\\\");
    let mut engine = load(&format!(
        "(defrule positive (item ?x&:(> ?x 0)) =>)
         (deffunction try (?x) (assert (item ?x)) TRUE)
         (defrule loads (go ?x) => (assert (loaded (try ?x) (load \"{path}\"))))"
    ));
    for (item, reason, rules, values) in [
        ("a", HaltReason::ActionError, 2, "(loaded FALSE TRUE)"),
        ("1", HaltReason::AgendaEmpty, 3, "(loaded TRUE TRUE)"),
    ] {
        eval(&mut engine, &format!("(assert (go {item}))"));
        assert_eq!(run(&mut engine), reason);
        assert_eq!(engine.rules().len(), rules);
        let (_, newest) = engine.fact_listing().pop().unwrap();
        assert_eq!(engine.format_fact(newest).unwrap(), values);
    }
}

#[test]
fn an_error_ends_the_actions_and_the_run() {
    let mut engine = load(
        "(deffunction add (?x) (assert (item ?x)) (printout t \"not printed\" crlf))
         (defrule positive (item ?x&:(> ?x 0)) =>)
         (defrule nested (go nested) => (printout t nested (add a) crlf))
         (defrule looped (go looped) =>
           (loop-for-count (?i 1 3) do (printout t ?i) (assert (item (sym-cat s ?i)))))
         (defrule last (declare (salience -1)) (go ?) => (printout t last crlf))",
    );
    eval(&mut engine, "(assert (go nested))");
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
    assert_eq!(result.rules_fired, 1);
    assert!(!engine.is_halted(), "a later run goes on");
    assert_eq!(output(&mut engine), "nested");
    assert_eq!(engine.action_diagnostics().len(), 2, "error and stop");
    assert_eq!(run(&mut engine), HaltReason::AgendaEmpty);
    assert_eq!(output(&mut engine), "last\n");

    eval(&mut engine, "(assert (go looped))");
    assert!(engine.step().unwrap().is_some());
    assert_eq!(output(&mut engine), "1");
    assert_eq!(engine.action_diagnostics().len(), 2);
    assert_eq!(run(&mut engine), HaltReason::AgendaEmpty);
}

/// `patterns/530_break_*` and `agenda/530_*` have what CLIPS does in such cases.
#[test]
fn a_break_or_return_after_an_error_does_not_let_the_run_go_on() {
    for action in [
        "(while TRUE do (if (assert (item a)) then (break)))",
        "(loop-for-count 3 do (if (assert (item a)) then (break)))",
        "(progn$ (?i (create$ 1 2)) (if (assert (item a)) then (break)))",
        "(foreach ?i (create$ 1 (assert (item a))) (break))",
        "(do-for-all-facts ((?f go)) TRUE (if (assert (item a)) then (break)))",
        "(delayed-do-for-all-facts ((?f go)) TRUE (if (assert (item a)) then (break)))",
        "(if (assert (item a)) then (return))",
        "(while TRUE do (if (assert (item a)) then (if TRUE then (return))))",
        "(progn$ (?i (create$ 1 (assert (item a)))) (return))",
    ] {
        for rest in ["", "(assert (never))"] {
            let mut engine = load(&format!(
                "(defrule positive (item ?x&:(> ?x 0)) =>)
                 (defrule next (go) => (printout t \"next\" crlf))
                 (defrule first (declare (salience 1)) (go) => {action} {rest})"
            ));
            eval(&mut engine, "(assert (go))");
            assert_eq!(run(&mut engine), HaltReason::ActionError, "{action}");
            assert_eq!(engine.agenda_len(), 1, "{action}");
            assert!(engine.find_facts("never").unwrap().is_empty(), "{action}");
            assert_eq!(failed_rules(&engine), [["positive"]]);
            let [_, stopped] = engine.action_diagnostics() else {
                panic!("{action}: {:?}", engine.action_diagnostics());
            };
            assert!(stopped.to_string().contains("execution stopped"));

            assert_eq!(run(&mut engine), HaltReason::AgendaEmpty);
            assert_eq!(output(&mut engine), "next\n");
        }
    }
}

#[test]
fn a_run_reports_the_errors_that_came_before_it() {
    let mut engine = load(
        "(deffacts facts (item a) (item 1))
         (defrule positive (item ?x&:(> ?x 0)) =>)
         (defrule fails (go) => (assert (item b)))",
    );
    engine.reset().unwrap();
    engine.assert_ordered("item", 1.5).unwrap();
    let symbol = engine.symbol_value("c").unwrap();
    engine.assert_ordered("item", symbol).unwrap();
    assert_eq!(engine.action_diagnostics().len(), 2);
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(
        (result.rules_fired, result.halt_reason),
        (1, HaltReason::AgendaEmpty)
    );
    assert_eq!(engine.action_diagnostics().len(), 2, "still the only sign");
    // The next run or step starts anew, but takes over what follows this one.
    run(&mut engine);
    assert!(engine.action_diagnostics().is_empty());
    eval(&mut engine, "(assert (item d))");
    engine.assert_ordered("go", ()).unwrap();
    assert!(engine.step().unwrap().is_some());
    assert_eq!(failed_rules(&engine).len(), 2);
    assert!(engine.step().unwrap().is_none());
    assert!(engine.action_diagnostics().is_empty());

    // A reset forgets all of them, and clearing them leaves nothing to report.
    engine.reset().unwrap();
    assert_eq!(engine.action_diagnostics().len(), 1);
    engine.clear_action_diagnostics();
    run(&mut engine);
    assert!(engine.action_diagnostics().is_empty());
}

/// CLIPS has no error in these conditions, so nothing but the match is missing.
#[test]
fn a_limit_of_ferric_ends_nothing_but_the_condition() {
    let effects = [
        "(assert (seen ?x))",
        "(retract 1)",
        "(set-strategy lex)",
        "(build \"(defrule late =>)\")",
        "(deep 100)",
        "(while TRUE do (create$))",
    ];
    for effect in effects {
        let mut config = EngineConfig::utf8();
        config.max_call_depth = 20;
        config.max_action_loop_iterations = 50;
        let mut engine = Engine::new(config);
        let source = format!(
            "(deffunction deep (?n) (if (> ?n 0) then (deep (- ?n 1)) else 0))
             (deffunction refused (?x) {effect} TRUE)
             (deffacts facts (item 1) (k 1) (item 2) (other))
             (defrule matched (item ?x&:(refused ?x)) => (printout t matched crlf))
             (defrule joined (k ?k) (item ?x) (test (refused (+ ?x ?k))) => (printout t joined crlf))
             (defrule go (other) => (assert (item 3)) (printout t went crlf))"
        );
        engine.load_str(&source).unwrap();
        engine.reset().unwrap();
        engine.debug_assert_consistency();
        assert_eq!(engine.facts().unwrap().count(), 4, "{effect}");
        assert_eq!(engine.action_diagnostics().len(), 4, "{effect}");
        assert_eq!(run(&mut engine), HaltReason::AgendaEmpty, "{effect}");
        assert_eq!(output(&mut engine), "went\n", "{effect}");
        assert_eq!(engine.action_diagnostics().len(), 6, "{effect}");
    }
}

#[test]
fn an_error_while_a_rule_is_built_does_not_end_the_actions_around_it() {
    let mut engine = load(
        "(defrule go (initial-fact) =>
           (assert (item a) (item 1))
           (build \"(defrule built (item ?x&:(> ?x 0)) => (printout t built ?x crlf))\")
           (printout t end crlf))",
    );
    engine.reset().unwrap();
    assert_eq!(run(&mut engine), HaltReason::AgendaEmpty);
    assert_eq!(failed_rules(&engine), [["built"]]);
    assert_eq!(output(&mut engine), "end\nbuilt1\n");
}

#[test]
fn facts_of_a_global_initializer_are_tested_once_by_leading_conditions() {
    let mut engine = load(
        "(deffunction seen (?x) (printout t \"seen \" ?x crlf) (> ?x 1))
         (defglobal ?*seed* = (progn (assert (item 1)) (assert (item 2))))
         (defrule none (not (and (item ?x) (test (seen ?x)))) => (printout t none crlf))",
    );
    engine.reset().unwrap();
    engine.debug_assert_consistency();
    assert_eq!(output(&mut engine), "seen 1\nseen 2\n");
}

/// A restored engine has the matches of the original one, although it does not
/// evaluate a condition again.
#[cfg(feature = "serde")]
#[test]
fn restoring_at_any_point_changes_nothing() {
    use ferric_rules_runtime::SerializationFormat;

    let source = "
        (defglobal ?*limit* = 1)
        (deftemplate t (slot a) (multislot m))
        (deffunction seen (?x) (printout t \"seen \" ?x crlf) (> ?x ?*limit*))
        (defrule walked (item $?a ?x&:(> ?x ?*limit*) $?b) => (printout t walked ?a ?b crlf))
        (defrule named (key ?k) (t (m $? ?x&:(seen ?x) $?) (a ?k)) => (printout t named ?x crlf))
        (defrule none (key ?k) (not (item ?x&:(> ?x ?k) $?)) => (printout t none ?k crlf))
        (defrule neither (key ?k) (not (item $? ?x&:(seen ?x)&:(> ?x ?k) $?)) =>
          (printout t neither ?k crlf))
        (defrule some (key ?k) (exists (item ? ?x) (test (> ?x ?k))) => (printout t some ?k crlf))
        (defrule leading (not (and (item ?x) (test (> ?x ?*limit*)))) => (printout t leading crlf))
        (defrule nested (not (and (key ?k) (exists (item ?x&:(seen ?x)&:(>= ?x ?k)))))
          => (printout t nested crlf))";
    let steps = [
        "(assert (key 1))",
        "(assert (item 3 0 2))",
        "(assert (item a))",
        "(assert (t (a 1) (m 2 0 5)))",
        "(run)",
        "(bind ?*limit* 0)",
        "(assert (item 1 b))",
        "(assert (key 2))",
        "(assert (key b))",
        "(retract 2)",
        "(run)",
        "(assert (item 2 4))",
        "(assert (item 5))",
        "(retract 6)",
        "(undefrule neither)",
        "(retract 3)",
        "(assert (t (a 2) (m 1)))",
        "(run)",
        "(retract *)",
        "(run)",
    ];
    for &format in SerializationFormat::ALL {
        let mut original = load(source);
        original.reset().unwrap();
        let mut restored = load(source);
        restored.reset().unwrap();
        for step in steps {
            let bytes = restored.serialize(format).unwrap();
            restored = Engine::deserialize(&bytes, format).unwrap();
            for engine in [&mut original, &mut restored] {
                engine.eval_str(step).unwrap();
                engine.debug_assert_consistency();
            }
            assert_eq!(output(&mut restored), output(&mut original), "{step}");
            assert_eq!(restored.agenda_len(), original.agenda_len(), "{step}");
        }
    }
}

/// Two rules for each kind of join, whose test CE they have in common under other
/// names of the variables.
const SHARED_TESTS: &str = "
    (defrule join-1 (a ?x) (test (seen ?x)) => (printout t join-1 \" \" ?x crlf))
    (defrule join-2 (a ?y) (test (seen ?y)) (go) => (printout t join-2 \" \" ?y crlf))
    (defrule not-1 (k ?k) (b ?x) (not (z ?x)) (test (seen ?x)) => (printout t not-1 \" \" ?x crlf))
    (defrule not-2 (k ?) (b ?y) (not (z ?y)) (test (seen ?y)) => (printout t not-2 \" \" ?y crlf))
    (defrule some-1 (c ?x ?) (exists (z ?x) (go)) (test (seen ?x)) => (printout t some-1 \" \" ?x crlf))
    (defrule some-2 (c ?a ?b) (exists (z ?a) (go)) (test (seen ?a)) => (printout t some-2 \" \" ?b crlf))";

#[test]
fn rules_with_the_same_test_ce_share_its_evaluation() {
    let mut engine = load(TRACE);
    engine.load_str(SHARED_TESTS).unwrap();
    for fact in ["(k 1)", "(go)", "(z 5)", "(a 1)", "(b 2)", "(c 5 3)"] {
        eval(&mut engine, &format!("(assert {fact})"));
    }
    assert_eq!(output(&mut engine), "seen 1\nseen 2\nseen 5\n");
    run(&mut engine);
    assert_eq!(
        output(&mut engine),
        "some-1 5\nsome-2 3\nnot-1 2\nnot-2 2\njoin-1 1\njoin-2 1\n"
    );

    // The rules that go take their form of the tests with them.
    eval(&mut engine, "(undefrule join-1)");
    eval(&mut engine, "(undefrule not-1)");
    eval(&mut engine, "(undefrule some-1)");
    for fact in ["(a 6)", "(b 7)", "(c 5 8)"] {
        eval(&mut engine, &format!("(assert {fact})"));
    }
    assert_eq!(output(&mut engine), "seen 6\nseen 7\nseen 5\n");
    run(&mut engine);
    assert_eq!(output(&mut engine), "some-2 8\nnot-2 7\njoin-2 6\n");
}

#[test]
fn an_error_in_a_shared_test_ce_names_all_its_rules() {
    let source = SHARED_TESTS.replace("seen", "evenp");
    let mut engine = load(&source);
    let errors = |engine: &mut Engine, fact: &str| {
        engine.load_str(&format!("(assert {fact})")).unwrap();
        engine.debug_assert_consistency();
        let rules = failed_rules(engine);
        engine.clear_action_diagnostics();
        rules
    };
    for fact in ["(k 1)", "(go)", "(z s)"] {
        assert!(errors(&mut engine, fact).is_empty());
    }
    assert_eq!(errors(&mut engine, "(a t)"), [["join-1", "join-2"]]);
    assert_eq!(errors(&mut engine, "(b t)"), [["not-1", "not-2"]]);
    assert_eq!(errors(&mut engine, "(c s 1)"), [["some-1", "some-2"]]);
    eval(&mut engine, "(undefrule not-1)");
    assert_eq!(errors(&mut engine, "(b u)"), [["not-2"]]);

    // The first variant of a rule with `or` can take the ID of a rule that is gone,
    // so the ID of another rule lies between those of its variants.
    let mut engine = load("(defrule gone (z) =>) (defrule other (a ?x) (test (evenp ?x)) =>)");
    eval(&mut engine, "(undefrule gone)");
    let many = "(defrule many (a ?y) (test (evenp ?y)) (or (b) (c)) =>)";
    engine.load_str(many).unwrap();
    assert_eq!(errors(&mut engine, "(a t)"), [["many", "other"]]);
}

/// `(log $? ?)` is `(log ? $?)` in CLIPS. Rules share the join of either form,
/// whether it is easier to find below the join before it or among the many joins
/// of the pattern.
#[test]
fn patterns_that_name_no_field_share_a_join_in_any_form() {
    let joins = |engine: &Engine| engine.rete().cardinality().beta_memories;
    for others in 0..3 {
        let mut engine = Engine::new(EngineConfig::utf8());
        for other in 0..others {
            let before = joins(&engine);
            engine
                .load_str(&format!("(defrule o{other} (p{other}) (log $? ?) =>)"))
                .unwrap();
            assert_eq!(joins(&engine), before + 2);
            engine
                .load_str(&format!("(defrule q{other} (p) (q{other}) =>)"))
                .unwrap();
        }
        engine.load_str("(defrule a (p) (log ? $?) =>)").unwrap();
        let before = joins(&engine);
        for (name, pattern) in [("b", "(log $? ?)"), ("c", "(log ? $?)")] {
            engine
                .load_str(&format!("(defrule {name} (p) {pattern} =>)"))
                .unwrap();
            assert_eq!(joins(&engine), before, "{name} after {others} others");
        }
        engine.load_str("(assert (p) (log 1 2))").unwrap();
        assert_eq!(engine.agenda_len(), 3);
        engine.debug_assert_consistency();
        // A rule that reads a field has to find it at its own place.
        engine.load_str("(defrule d (p) (log $? ?x) =>)").unwrap();
        assert_eq!(engine.agenda_len(), 4);
    }
}

/// No rule ends inside a group, so only the tests there tell which numbers a rule uses
/// for its variables. A rule that makes the shared join bind one more field must not
/// take one of them, here that of the address `?f`.
#[test]
fn a_test_in_a_group_keeps_its_variables_when_a_rule_binds_more() {
    let reads = "(defrule reads ?f <- (order ?id)
        (not (and (item ?i ?) (stock ?n) (test (= (fact-index ?f) ?n)))) =>)";
    let binds = "(defrule binds (order ?id) (not (and (item ?i ?price) (cheap ?price))) =>)";
    let facts = ["(order 7)", "(item 2 99)", "(stock 1)"];
    for late in 0..=facts.len() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str(reads).unwrap();
        engine.reset().unwrap();
        for (position, fact) in facts.iter().enumerate() {
            if position == late {
                engine.load_str(binds).unwrap();
            }
            engine.load_str(&format!("(assert {fact})")).unwrap();
        }
        if late == facts.len() {
            engine.load_str(binds).unwrap();
        }
        engine.debug_assert_consistency();
        assert!(engine.action_diagnostics().is_empty());
        let agenda = engine.agenda_entries();
        let rules: Vec<_> = agenda
            .iter()
            .map(|entry| entry.rule_name.as_str())
            .collect();
        assert_eq!(rules, ["binds"], "added before fact {late}");
    }
}

/// Ferric adds `floor` to the functions of CLIPS, and a module that defines its own
/// calls that one from then on. The rules of other modules keep theirs, also if they
/// were loaded before.
#[test]
fn a_replaced_function_changes_the_tests_of_its_module_only() {
    let own = "(deffunction A::floor (?x) (- ?x 1.5))";
    for before in ["", own] {
        let mut engine = load(&format!(
            "(defmodule MAIN (export ?ALL))
             (deftemplate a (slot v))
             (defmodule A (import MAIN ?ALL))
             (defmodule B (import MAIN ?ALL))
             {before}
             (defrule A::r (a (v ?x)) (test (= (floor ?x) 2)) =>
               (printout t \"A \" ?x crlf))
             (defrule B::r (a (v ?x)) (test (= (floor ?x) 2)) =>
               (printout t \"B \" ?x crlf))"
        ));
        if before.is_empty() {
            engine.load_str(own).unwrap();
        }
        engine
            .load_str("(deffacts MAIN::d (a (v 2.5)) (a (v 3.5)))")
            .unwrap();
        engine.reset().unwrap();
        eval(&mut engine, "(focus B A)");
        run(&mut engine);
        assert_eq!(output(&mut engine), "B 2.5\nA 3.5\n", "{before}");
    }
}
