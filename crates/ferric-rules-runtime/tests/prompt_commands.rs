//! Commands of the CLIPS prompt called from rules, callables and expressions.
//! Expected output is what CLIPS 6.30 prints, except where a comment names a
//! Ferric limit.

use ferric_rules_core::Value;
use ferric_rules_runtime::evaluator::EvalError;
use ferric_rules_runtime::{Engine, EngineConfig, EvalStrError, HaltReason, RunLimit};

/// Everything the engine printed, on any channel, in emission order.
fn drain(engine: &mut Engine) -> String {
    engine
        .drain_output_events()
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

fn engine(source: &str) -> Engine {
    let mut engine = Engine::with_rules(source).unwrap();
    engine.enable_output_events();
    engine
}

fn eval(engine: &mut Engine, source: &str) -> Value {
    engine
        .eval_str(source)
        .unwrap_or_else(|error| panic!("{source}: {error}"))
}

fn unsupported(engine: &mut Engine, source: &str) -> String {
    match engine.eval_str(source) {
        Err(EvalStrError::Evaluation(error @ EvalError::UnsupportedOperation { .. })) => {
            error.to_string()
        }
        other => panic!("{source}: {other:?}"),
    }
}

const TWO_RULES: &str = r#"
    (deffacts d (a) (b))
    (defrule r1 (a) => (printout t "r1" crlf))
    (defrule r2 (b) => (printout t "r2" crlf))
    (deffunction go () (printout t "go" crlf) (run) (printout t "ran" crlf) 7)
"#;

#[test]
fn an_expression_and_a_callable_run_rules_in_place() {
    let mut engine = engine(TWO_RULES);
    assert!(matches!(eval(&mut engine, "(go)"), Value::Integer(7)));
    assert_eq!(drain(&mut engine), "go\nr2\nr1\nran\n");

    eval(
        &mut engine,
        "(progn (reset) (loop-for-count (?i 1 3) do (run 1) (printout t ?i crlf)))",
    );
    assert_eq!(drain(&mut engine), "r2\n1\nr1\n2\n3\n");

    assert!(matches!(eval(&mut engine, "(run)"), Value::Void));
    assert_eq!(drain(&mut engine), "");
}

#[test]
fn a_run_in_progress_makes_a_nested_run_do_nothing() {
    let mut engine = engine(&format!(
        "{TWO_RULES} (defrule first (declare (salience 5)) => (go) (run 1) (run (go)))"
    ));
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.rules_fired, 3);
    assert_eq!(drain(&mut engine), "go\nran\ngo\nran\nr2\nr1\n");
}

/// CLIPS counts the limit down and compares what is left of it with the number
/// of rules fired.
#[test]
fn run_limits_convert_floats_ignore_negatives_and_report_like_clips() {
    for (limit, expected) in [
        ("0", "rule firing limit reached\n"),
        ("1", "r2\n"),
        ("(+ 1.5 0)", "r2\n"),
        ("2", "r2\nr1\n"),
        ("3", "r2\nr1\n"),
        ("4", "r2\nr1\nrule firing limit reached\n"),
        ("(- 0 5)", "r2\nr1\n"),
    ] {
        let mut engine = engine(TWO_RULES);
        eval(&mut engine, &format!("(progn (run {limit}))"));
        assert_eq!(drain(&mut engine), expected, "{limit}");
    }
    let mut engine = engine(TWO_RULES);
    assert!(matches!(
        engine.eval_str("(run (funcall str-cat x))"),
        Err(EvalStrError::Evaluation(EvalError::TypeError { .. }))
    ));
}

/// The rule's error halts execution, so the expression that started the run
/// stops as well.
#[test]
fn an_action_error_stops_the_expression_that_started_the_run() {
    let mut engine = engine(
        r#"(defrule bad => (printout t "before" crlf) (printout t (/ 1 0) crlf))
           (defrule later (declare (salience -1)) => (printout t "later" crlf))"#,
    );
    let error = engine
        .eval_str(r#"(progn (run) (printout t "unreached" crlf))"#)
        .unwrap_err();
    assert!(
        matches!(
            error,
            EvalStrError::Evaluation(EvalError::DivisionByZero { .. })
        ),
        "{error}"
    );
    assert_eq!(drain(&mut engine), "before\n");
    assert!(engine.action_diagnostics().is_empty(), "reported once");
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert_eq!(drain(&mut engine), "later\n");
}

/// A Ferric limit: a host cannot interrupt an evaluation, so each rule fired
/// by one costs an iteration of its action-loop budget. A run by the host has
/// no such limit, and the rules keep a budget of their own.
#[test]
fn rules_fired_by_an_expression_use_its_iteration_budget() {
    let mut config = EngineConfig::default();
    config.max_action_loop_iterations = 20;
    let mut engine = Engine::with_rules_config(
        "(deffacts d (n 1))
         (defrule forever ?f <- (n ?x) =>
           (loop-for-count (?i 1 15) do (bind ?y ?i))
           (retract ?f) (assert (n (+ ?x 1))))",
        config,
    )
    .unwrap();
    // Ten firings leave nine iterations for the rest of the expression.
    eval(&mut engine, "(progn (run 10) (loop-for-count 9 do 1))");
    let error = engine
        .eval_str("(progn (run 10) (loop-for-count 11 do 1))")
        .unwrap_err();
    assert!(error.to_string().contains("loop-for-count"), "{error}");
    let error = engine.eval_str("(run)").unwrap_err();
    assert!(
        error
            .to_string()
            .contains("action iteration limit exceeded in `run` (limit 20)"),
        "{error}"
    );
    assert_eq!(engine.run(RunLimit::Count(50)).unwrap().rules_fired, 50);
}

#[test]
fn commands_that_change_the_engine_are_refused_where_it_is_not_consistent() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str("(deffacts d (a)) (defrule r (a) (test (progn (run) TRUE)) =>)")
        .unwrap();
    engine.reset().unwrap();
    assert!(
        engine.action_diagnostics()[0]
            .to_string()
            .contains("unavailable while evaluating a match condition"),
        "{:?}",
        engine.action_diagnostics()
    );

    let file = tempfile::NamedTempFile::new().unwrap();
    let load = format!(
        "(load \"{}\")",
        file.path().to_string_lossy().replace('\\', "\\\\")
    );
    for command in ["(run)", load.as_str()] {
        let mut engine = Engine::new(EngineConfig::default());
        let errors = engine
            .load_str(&format!("(defglobal ?*g* = (progn {command} 1))"))
            .unwrap_err();
        assert!(
            errors[0].to_string().contains("during source loading"),
            "{errors:?}"
        );
    }

    let mut engine = engine_with_rule_removing_initializers();
    engine.reset().unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.get_output("t"), Some("kept\n"));
}

/// An initializer may remove rules and deffacts that are already defined.
fn engine_with_rule_removing_initializers() -> Engine {
    let mut engine = Engine::with_rules(
        r#"(deffacts gone (go))
           (defrule one => (printout t "one" crlf))
           (defrule two (go) => (printout t "two" crlf))
           (defrule kept => (printout t "kept" crlf))"#,
    )
    .unwrap();
    engine
        .load_str(
            "(defglobal ?*g* = (progn (undefrule one) (undeffacts gone) 1))
             (deffunction drop () (undefrule two) 5)
             (defrule late (declare (salience (drop))) (never) =>)",
        )
        .unwrap();
    engine
}

#[test]
fn listings_and_removals_return_no_value_and_read_the_callable_module() {
    let mut engine = engine(
        r"(defmodule MAIN (export ?ALL))
           (deffacts d (a))
           (defrule m =>)
           (deffunction show () (rules) (facts) (undefrule shared) (undeffacts d))
           (defmodule A (import MAIN ?ALL))
           (deftemplate at (slot x))
           (deffacts d (at (x 1)))
           (defrule shared (at) =>)",
    );
    eval(&mut engine, "(reset)");
    drain(&mut engine);
    for source in ["(rules)", "(facts)", "(agenda)", "(list-focus-stack)"] {
        assert!(matches!(eval(&mut engine, source), Value::Void), "{source}");
    }
    drain(&mut engine);
    // `show` belongs to MAIN, where A's rule is not visible.
    eval(&mut engine, "(show)");
    assert_eq!(
        drain(&mut engine),
        "m\nFor a total of 1 defrule.\n\
         f-0     (initial-fact)\nf-1     (a)\nFor a total of 2 facts.\n\
         [PRNTUTIL1] Unable to find defrule shared.\n"
    );
    eval(&mut engine, "(progn (reset) (facts *))");
    assert_eq!(
        drain(&mut engine),
        "f-0     (initial-fact)\nf-1     (at (x 1))\nFor a total of 2 facts.\n"
    );
}

/// CLIPS removes `initial-fact` like any other deffacts; Ferric protects it.
#[test]
fn undeffacts_protects_the_built_in_initial_fact() {
    let mut engine = engine("(deffacts d (a))");
    for name in ["initial-fact", "MAIN::initial-fact"] {
        let error = unsupported(&mut engine, &format!("(undeffacts {name})"));
        assert!(error.contains("protected"), "{error}");
    }
    eval(&mut engine, "(progn (undeffacts *) (reset) (facts))");
    assert_eq!(
        drain(&mut engine),
        "f-0     (initial-fact)\nFor a total of 1 fact.\n"
    );
}

#[test]
fn load_reads_a_file_from_a_callable_and_an_expression() {
    let directory = tempfile::tempdir().unwrap();
    let path = |name: &str, source: &str| {
        let path = directory.path().join(name);
        std::fs::write(&path, source).unwrap();
        path.to_string_lossy().replace('\\', "\\\\")
    };
    let good = path("good.clp", r#"(defrule good => (printout t "good" crlf))"#);
    let partly = path(
        "partly.clp",
        "(defrule first =>)\n(defrule broken => (nofunc))\n(defrule last =>)",
    );
    // Neither the running deffunction nor the executing rule is replaced.
    let own = path(
        "own.clp",
        "(deffunction own () \"é\")\n(defrule caller =>)\n(defmodule X)\n(defrule caller =>)",
    );
    let mut engine = engine(&format!(
        r#"(defglobal ?*n* = 7)
           (deffunction try (?file) (load ?file))
           (deffunction own () (load "{own}"))
           (defrule caller => (printout t (own) crlf (load ?*n*) crlf))"#
    ));

    eval(
        &mut engine,
        &format!(r#"(printout t (try "{good}") (load "{partly}") (load "nosuch") crlf)"#),
    );
    let output = drain(&mut engine);
    assert!(
        output
            .starts_with("TRUEcompile error: [EXPRNPSR3] Missing function declaration for nofunc")
            && output.ends_with(
                "FALSE[ARGACCES2] Function load was unable to open file nosuch.\nFALSE\n"
            ),
        "{output}"
    );
    let names = |engine: &Engine| {
        let mut names: Vec<_> = engine
            .rules()
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&engine), ["caller", "first", "good", "last"]);

    engine.run(RunLimit::Unlimited).unwrap();
    let output = drain(&mut engine);
    assert!(
        output.contains(
            "[DFNXPSR4] Deffunction own may not be redefined while it is executing.\n\
             [CSTRCPSR4] Cannot redefine defrule caller while it is in use.\nFALSE\n\
             [ARGACCES5] Function load expected argument #1 to be of type file name\nFALSE\n"
        ),
        "{output}"
    );
    assert_eq!(
        names(&engine),
        ["caller", "caller", "first", "good", "last"]
    );
    assert!(matches!(eval(&mut engine, "(own)"), Value::Symbol(_)));
}

/// A definition of an executing construct is refused in the module that the
/// form selects, however the file came to select it, and where it stands.
#[test]
fn load_refuses_executing_constructs_in_the_module_each_form_selects() {
    let directory = tempfile::tempdir().unwrap();
    for (select, refused) in [
        ("(deftemplate MAIN::fresh (slot x))", true),
        ("(defglobal MAIN ?*fresh* = 1)", true),
        // The rejected rule before it selects MAIN too.
        ("", true),
        // CLIPS rejects this one for its import conflict instead.
        ("(defrule A::fresh =>)", false),
    ] {
        let path = directory.path().join("own.clp");
        std::fs::write(
            &path,
            format!(
                r#"(defglobal A ?*first* = (progn (printout t "init" crlf) 1))
                   (defrule MAIN::broken => (nofunc))
                   {select}
                   (deffunction own () replaced)
                   (defmethod gen ((?x INTEGER)) replaced)
                   (defrule caller => replaced)
                   (defrule MAIN::later => (nofunc))"#
            ),
        )
        .unwrap();
        let path = path.to_string_lossy().replace('\\', "\\\\");
        let mut engine = engine(&format!(
            r#"(defmodule MAIN (export ?ALL))
               (defmodule A (import MAIN ?ALL))
               (deffunction MAIN::own () (focus A) (load "{path}"))
               (defmethod MAIN::gen ((?x INTEGER)) (own))
               (defrule MAIN::caller => (gen 1))"#
        ));
        engine.run(RunLimit::Unlimited).unwrap();
        let output = drain(&mut engine);
        let lines: Vec<_> = output.lines().collect();
        let at = |text: &str| lines.iter().position(|line| line.contains(text));
        assert_eq!(at("init"), Some(0), "{select}: {output}");
        let refusals = [
            "[DFNXPSR4] Deffunction own may not be redefined while it is executing.",
            "[GENRCFUN1] Defgeneric gen cannot be modified while one of its methods is executing.",
            "[CSTRCPSR4] Cannot redefine defrule caller while it is in use.",
        ];
        if refused {
            assert!(
                lines[1].contains("nofunc in rule `MAIN::broken`"),
                "{output}"
            );
            assert_eq!(&lines[2..5], refusals, "{select}: {output}");
            assert!(
                lines[5].contains("nofunc in rule `MAIN::later`"),
                "{output}"
            );
        } else {
            assert!(refusals.iter().all(|text| at(text).is_none()), "{output}");
        }
    }
}

/// The module that a loaded file selects is current for the rest of the rule.
#[test]
fn load_selects_its_last_module_for_the_rest_of_the_rule() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("modules.clp");
    std::fs::write(
        &path,
        r#"(defmodule NEW (export ?ALL))
           (defrule dropped => (printout t "dropped" crlf))
           (defrule kept => (printout t "kept" crlf))"#,
    )
    .unwrap();
    let path = path.to_string_lossy().replace('\\', "\\\\");
    let mut engine = engine(&format!(
        r#"(defrule r => (load "{path}") (undefrule dropped) (undefrule r) (rules) (focus NEW))"#
    ));
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert_eq!(
        drain(&mut engine),
        "[PRNTUTIL1] Unable to find defrule r.\nkept\nFor a total of 1 defrule.\nkept\n"
    );
}

/// A rule or callable restores its caller's current module, whatever it
/// builds or loads, while a root expression keeps the module it selected.
#[test]
fn construct_loading_restores_the_module_of_a_rule_but_not_of_a_command() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("modules.clp");
    std::fs::write(&path, "(defmodule FILE)").unwrap();
    let path = path.to_string_lossy().replace('\\', "\\\\");
    for load in [
        format!(r#"(load "{path}")"#),
        r#"(build "(defmodule FILE)")"#.to_owned(),
        r#"(build "(defrule x =>)")"#.to_owned(),
    ] {
        for caller in [
            format!("(defmodule A) (defrule r => {load})"),
            format!("(defmodule A) (deffunction f () {load}) (defrule r => (f))"),
        ] {
            let mut engine = engine(&caller);
            eval(&mut engine, "(progn (focus A) (run))");
            assert_eq!(engine.current_module(), "MAIN", "{caller}");
        }
    }
    let mut engine = engine("(defmodule A)");
    eval(&mut engine, &format!(r#"(progn (load "{path}") (rules))"#));
    assert_eq!(engine.current_module(), "FILE");
}
