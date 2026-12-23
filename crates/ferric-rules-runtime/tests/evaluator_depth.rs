use std::fmt::Write;

use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

fn recursive_engine(source: &str, requested: usize) -> Engine {
    let mut config = EngineConfig::default();
    config.max_call_depth = requested;
    Engine::with_rules_config(source, config).unwrap()
}

/// Recurses `n` calls deep before it returns TRUE.
const DEEP: &str = "(deffunction deep (?n) (if (> ?n 0) then (+ 0 (deep (- ?n 1))) else TRUE))";

/// The condition runs inside the propagation that reaches it, so the
/// longest join chain a rule can have comes on top of the evaluator's
/// own depth. Asserting the first pattern's fact last, or releasing a
/// leading negation, sends one match down the whole chain.
fn assert_longest_chain_is_bounded() {
    let deep = DEEP;
    let mut chain = String::new();
    let mut facts = String::new();
    for n in 1..62 {
        write!(chain, "(c{n} ?v{n}) ").unwrap();
        write!(facts, "(c{n} {n}) ").unwrap();
    }
    for (first, held, trigger) in [
        ("(c0 ?v0)", "", "(assert (c0 0))"),
        (
            "(not (block)) (c0 ?v0)",
            "(c0 0) (block)",
            "(do-for-fact ((?b block)) TRUE (retract ?b))",
        ),
    ] {
        let mut engine = Engine::with_rules(&format!(
            "{deep}
          (deffacts seed {facts} {held})
          (defrule watch {first} {chain} (test (deep 20)) =>)
          (deffunction outer (?n) (if (> ?n 0) then (+ 0 (outer (- ?n 1))) else {trigger} 0))
          (defrule run => (outer 19))"
        ))
        .unwrap();
        engine.run(RunLimit::Count(10)).unwrap();
        assert!(
            engine
                .action_diagnostics()
                .iter()
                .any(|error| error.to_string().contains("limit exceeded")),
            "{trigger}: {:?}",
            engine.action_diagnostics()
        );
    }
}

/// A run that a nested call starts fires its rules on top of the
/// caller's frames, so their actions continue its depth too.
fn assert_nested_run_is_bounded() {
    let deep = DEEP;
    let nested = |depth: usize, body: String| {
        (0..depth).fold(body, |body, _| format!("(if TRUE then {body})"))
    };
    let mut engine = Engine::with_rules(&format!(
        "{deep}
          (defrule plain (declare (salience 1)) => {})
          (defrule recursing => (deep 20))
          (deffunction outer (?n) (if (> ?n 0) then (+ 0 (outer (- ?n 1))) else (run) 0))",
        nested(7, "(assert (done))".to_owned())
    ))
    .unwrap();
    let error = engine.eval_str("(outer 19)").unwrap_err();
    assert!(error.to_string().contains("limit exceeded"), "{error}");
    assert_eq!(engine.find_facts("done").unwrap().len(), 1);
}

#[test]
fn bounded_native_evaluation_child() {
    if std::env::var_os("FERRIC_DEPTH_CHILD").is_none() {
        return;
    }
    // Release embeddings commonly have 512 KiB worker stacks; unoptimized
    // builds need the ordinary Rust 2 MiB thread stack for these runtime paths.
    let stack = if cfg!(debug_assertions) {
        2 * 1024 * 1024
    } else {
        512 * 1024
    };
    std::thread::Builder::new().stack_size(stack).spawn(|| {
        for source in [
            "(deffunction recurse () (recurse)) (defrule run => (recurse))",
            "(deffunction recurse (?x) (if (> ?x 0) then (recurse (- ?x 1)) else 0)) (defrule run => (recurse 100000))",
            "(defgeneric recurse) (defmethod recurse ((?x INTEGER)) (recurse ?x)) (defrule run => (recurse 1))",
            "(deffunction recurse () (if TRUE then (if TRUE then (if TRUE then (if TRUE then (recurse)))))) (defrule run => (recurse))",
        ] {
            let mut engine = recursive_engine(source, 100_000);
            assert_eq!(engine.max_call_depth(), 100_000);
            assert_eq!(engine.effective_max_call_depth(), 32);
            assert_eq!(engine.run(RunLimit::Unlimited).unwrap().halt_reason, HaltReason::ActionError);
            assert!(engine.action_diagnostics().iter().any(|error| error.to_string().contains("limit exceeded")), "{:?}", engine.action_diagnostics());
            engine.clear();
            engine.load_str("(defrule recovered => (assert (done)))").unwrap();
            assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            assert_eq!(engine.find_facts("done").unwrap().len(), 1);
        }
        // Engine effects at depth open further evaluation roots: a match
        // condition drained by assert or retract, and deffacts initializers
        // run by reset. Those roots continue the effect's depth.
        let deep = DEEP;
        for source in [
            format!("(deftemplate t (slot v)) {deep}
              (defrule watch (t (v ?x)) (test (deep 20)) =>)
              (deffunction outer (?n) (if (> ?n 0) then (+ 0 (outer (- ?n 1))) else (assert (t (v 1)))))
              (defrule run => (outer 19))"),
            format!("(deftemplate t (slot v)) {deep}
              (deffacts seed (t (v 1)))
              (defrule watch (not (t (v ?x))) (test (deep 20)) =>)
              (deffunction outer (?n) (if (> ?n 0) then (+ 0 (outer (- ?n 1))) else (retract 1)))
              (defrule run => (outer 19))"),
            format!("(deftemplate t (slot v)) (deftemplate u (slot v)) {deep}
              (deffunction mid (?n) (if (> ?n 0) then (+ 0 (mid (- ?n 1))) else (assert (u (v 1))) 1))
              (deffacts d (t (v (mid 19))))
              (defrule watch (declare (salience -10)) (u (v ?x)) (test (deep 19)) => (halt))
              (deffunction outer (?n) (if (> ?n 0) then (+ 0 (outer (- ?n 1))) else (reset) 0))
              (defrule run (not (t (v ?))) => (outer 19))"),
        ] {
            let mut engine = Engine::new(EngineConfig::default());
            engine.load_str(&source).unwrap();
            if source.contains("deffacts seed") {
                engine.reset().unwrap();
            }
            engine.run(RunLimit::Count(10)).unwrap();
            assert!(engine.action_diagnostics().iter().any(|error| error.to_string().contains("limit exceeded")), "{source}: {:?}", engine.action_diagnostics());
            engine.clear();
            engine.load_str("(defrule recovered => (assert (done)))").unwrap();
            assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            assert_eq!(engine.find_facts("done").unwrap().len(), 1);
        }

        assert_longest_chain_is_bounded();
        assert_nested_run_is_bounded();

        // `build` at depth loads a defglobal whose initializer recurses, or a
        // rule whose definition-time salience recurses; each evaluation root
        // continues the caller's depth instead of starting over.
        assert_build_at_depth_is_bounded("(defglobal ?*g* = (deep 20))", |engine| {
            engine.get_global("g").is_none()
        });
        assert_build_at_depth_is_bounded("(defrule x (declare (salience (deep 8))) =>)", |engine| {
            engine.rules().iter().all(|(name, _)| *name != "x")
        });

        // Different queries keep the methods apart. They never run, because
        // the wildcard matches no arguments.
        let mut chain = "(defgeneric chain)".to_owned();
        for index in 1..35 {
            write!(chain, "(defmethod chain (($?rest (neq {index} 0))) (call-next-method))").unwrap();
        }
        chain.push_str("(defmethod chain ($?rest) 42) (defrule run => (chain))");
        let mut engine = recursive_engine(&chain, 100_000);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().halt_reason, HaltReason::ActionError);
        assert!(engine.action_diagnostics()[0].to_string().contains("call-next-method"));

        // Translation and cached parser-body cloning must reject before their
        // own recursive traversal, even when user-call depth is only one.
        let mut body = "(recurse)".to_owned();
        for _ in 0..48 { body = format!("(if TRUE then {body})"); }
        let mut engine = Engine::with_rules("(deffunction recurse () 7) (defrule run => (assert (value (recurse))))").unwrap();
        let errors = engine.load_str(&format!("(deffunction recurse () {body})")).unwrap_err();
        assert!(errors.iter().any(|error| error.to_string().contains("limit 16")));
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.find_facts("value").unwrap().len(), 1);
    }).unwrap().join().unwrap();
}

/// Run `construct` through `build` from 19 nested calls and require a depth
/// limit failure that leaves the construct uninstalled and the engine usable.
fn assert_build_at_depth_is_bounded(construct: &str, uninstalled: impl Fn(&Engine) -> bool) {
    let escaped = construct.replace('"', "\\\"");
    let mut engine = Engine::with_rules(&format!(
        r#"(deffunction deep (?n) (if (> ?n 0) then (if TRUE then (if TRUE then (deep (- ?n 1)))) else 0))
          (deffunction outer (?n) (if (> ?n 0) then (+ 0 (outer (- ?n 1)))
            else (if (build "{escaped}") then 1 else 0)))
          (defrule run => (printout t "build=" (outer 19) crlf))"#
    ))
    .unwrap();
    engine.run(RunLimit::Count(10)).unwrap();
    let werror = engine.get_output("werror").unwrap_or_default();
    assert!(
        engine.get_output("t") == Some("build=0\n")
            || werror.contains("limit")
            || engine
                .action_diagnostics()
                .iter()
                .any(|error| error.to_string().contains("limit")),
        "{construct}: {:?} {werror} {:?}",
        engine.get_output("t"),
        engine.action_diagnostics()
    );
    assert!(uninstalled(&engine), "{construct} was installed");
    engine.clear();
    engine
        .load_str("(defrule recovered => (assert (done)))")
        .unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.find_facts("done").unwrap().len(), 1);
}

#[test]
fn evaluator_limits_prevent_native_thread_failure() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "bounded_native_evaluation_child", "--nocapture"])
        .env("FERRIC_DEPTH_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "child status {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn configured_and_effective_depth_are_distinct() {
    for requested in [0, 1, 8, 32, 64, usize::MAX] {
        let engine = recursive_engine("", requested);
        assert_eq!(engine.max_call_depth(), requested);
        assert_eq!(engine.effective_max_call_depth(), requested.min(32));
    }
}

#[cfg(feature = "serde")]
#[test]
fn snapshot_preserves_requested_depth_and_reapplies_effective_ceiling() {
    use ferric_rules_runtime::SerializationFormat;
    let engine = recursive_engine(
        "(deffunction recurse () (recurse)) (defrule run => (recurse))",
        100_000,
    );
    let bytes = engine.serialize(SerializationFormat::RECOMMENDED).unwrap();
    let mut restored = Engine::deserialize(&bytes, SerializationFormat::RECOMMENDED).unwrap();
    assert_eq!(restored.max_call_depth(), 100_000);
    assert_eq!(restored.effective_max_call_depth(), 32);
    assert_eq!(
        restored.run(RunLimit::Unlimited).unwrap().halt_reason,
        HaltReason::ActionError
    );
}

#[test]
fn excessive_callable_bodies_are_rejected_like_other_invalid_ones() {
    let mut body = "7".to_owned();
    for _ in 0..20 {
        body = format!("(if TRUE then {body})");
    }
    let mut engine = Engine::with_rules(
        "(deffunction keep () 42) (defgeneric method) (defmethod method 1 () 7)",
    )
    .unwrap();
    for source in [
        format!("(deffunction keep () {body})"),
        format!("(defmethod method 1 () {body})"),
        format!("(defmethod fresh () {body})"),
    ] {
        let errors = engine.load_str(&source).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains("limit 16")),
            "{errors:?}"
        );
    }
    // The rejected body took `keep` with it, and a failed implicit generic
    // registration must not reserve its name.
    engine.load_str(r#"(defmethod keep () 8) (deffunction fresh () 9) (defrule check => (printout t (keep) ":" (method) ":" (fresh)))"#).unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.get_output("t"), Some("8:7:9"));
}
