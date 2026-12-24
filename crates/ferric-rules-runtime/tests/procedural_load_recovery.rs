//! A rejected callable must not reserve a namespace or method index.

use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

fn call(engine: &mut Engine, expression: &str) -> String {
    engine
        .load_str(&format!(
            "(defrule probe => (printout t {expression} crlf))"
        ))
        .unwrap();
    let module = engine.current_module().to_owned();
    engine.reset().unwrap();
    engine.set_focus(&module).unwrap();
    let result = engine.run(RunLimit::Count(10)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty());
    engine.get_output("t").unwrap_or_default().to_owned()
}

/// What evaluating and printing `expression` writes, without a reset.
fn print(engine: &mut Engine, expression: &str) -> String {
    engine.clear_output_channel("t");
    engine
        .eval_str(&format!("(printout t {expression})"))
        .unwrap_or_else(|error| panic!("{expression}: {error}"));
    engine.get_output("t").unwrap_or_default().to_owned()
}

#[test]
fn invalid_callable_does_not_block_a_later_valid_kind() {
    for (source, expected) in [
        (
            "(deffunction f (?x) (missing ?x))
             (defmethod f ((?x INTEGER)) (+ ?x 200))",
            "207\n",
        ),
        (
            "(deffunction f (?x) (missing ?x))
             (defgeneric f)
             (defmethod f ((?x INTEGER)) (+ ?x 200))",
            "207\n",
        ),
        (
            "(defmethod f ((?x INTEGER)) (missing ?x))
             (deffunction f (?x) (+ ?x 100))",
            "107\n",
        ),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        let errors = engine.load_str(source).expect_err(source);
        assert!(errors
            .iter()
            .any(|error| error.to_string().contains("missing")));
        assert_eq!(call(&mut engine, "(f 7)"), expected, "{source}");
    }
}

#[test]
fn the_first_valid_callable_kind_wins_in_source_order() {
    for (source, expected) in [
        (
            "(deffunction f (?x) (+ ?x 100))
             (defmethod f ((?x INTEGER)) (+ ?x 200))",
            "107\n",
        ),
        (
            "(defmethod f ((?x INTEGER)) (+ ?x 200))
             (deffunction f (?x) (+ ?x 100))",
            "207\n",
        ),
        (
            "(deffunction f (?x) (missing ?x))
             (defmethod f ((?x INTEGER)) (+ ?x 200))
             (deffunction f (?x) (+ ?x 100))",
            "207\n",
        ),
        (
            "(defmethod f ((?x INTEGER)) (missing ?x))
             (deffunction f (?x) (+ ?x 100))
             (defmethod f ((?x INTEGER)) (+ ?x 200))",
            "107\n",
        ),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        assert!(engine.load_str(source).is_err(), "{source}");
        assert_eq!(call(&mut engine, "(f 7)"), expected, "{source}");
    }
}

/// CLIPS 6.30 prints `207` for both: a rejected body removes the previous
/// deffunction, so the name is free for a method, while a rejected method
/// leaves the generic, which keeps the name.
#[test]
fn rejected_replacements_free_a_function_name_but_not_a_generic_name() {
    for (original, replacements) in [
        (
            "(deffunction f (?x) (+ ?x 100))",
            "(deffunction f (?x) (missing ?x))
             (defmethod f ((?x INTEGER)) (+ ?x 200))",
        ),
        (
            "(defmethod f ((?x INTEGER)) (+ ?x 200))",
            "(defmethod f ((?x SYMBOL)) (missing ?x))
             (deffunction f (?x) (+ ?x 100))",
        ),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        engine.load_str(original).unwrap();
        assert!(engine.load_str(replacements).is_err());
        assert_eq!(call(&mut engine, "(f 7)"), "207\n");
    }
}

/// The names a load reports as undeclared callables, in order.
fn undeclared(engine: &mut Engine, source: &str) -> Vec<String> {
    let errors = engine.load_str(source).err().unwrap_or_default();
    errors
        .iter()
        .map(|error| {
            let error = error.to_string();
            let (_, rest) = error
                .split_once("[EXPRNPSR3] Missing function declaration for ")
                .unwrap_or_else(|| panic!("{error}"));
            rest.split(' ').next().unwrap_or_default().to_owned()
        })
        .collect()
}

/// Issue #457: with nothing calling it, a deffunction whose new body is
/// rejected is gone, as in CLIPS 6.30, which reports `[EXPRNPSR3]` for the
/// later callers.
#[test]
fn a_rejected_body_removes_an_unused_function() {
    for (previous, body) in [
        ("old", "(missing)"),
        ("old", "(if)"),
        ("old", "?undefined ?*undefined*"),
        // Calls to itself do not keep a function.
        ("(if (= ?x 0) then old else (f 0))", "(missing)"),
    ] {
        for separately in [false, true] {
            let mut engine = Engine::new(EngineConfig::default());
            let mut forms = vec![
                format!("(deffunction f (?x) {previous})"),
                format!("(deffunction f (?x) {body})"),
            ];
            if !separately {
                forms = vec![forms.join("\n")];
            }
            let last = forms.len() - 1;
            for (index, form) in forms.iter().enumerate() {
                assert_eq!(engine.load_str(form).is_err(), index == last, "{form}");
            }
            assert_eq!(
                undeclared(&mut engine, "(deffunction caller () (f 1))"),
                ["f"],
                "{previous} / {body}"
            );
        }
    }
}

/// Issue #457: CLIPS 6.30 has replaced the header by the time it rejects the
/// body, so a deffunction that something calls stays, empty and with the new
/// parameters. For each caller below, `(get-deffunction-list)` still has `f`.
#[test]
fn a_rejected_body_empties_a_function_in_use() {
    for caller in [
        "(deffunction user (?x) (f ?x))",
        "(defmethod user (?x) (f ?x))",
        "(defmethod user ((?x INTEGER (f ?x))) 1)",
        "(defrule user (go ?x) => (printout t (create$ (f ?x))))",
        "(defrule user (go ?x) => (assert (went (f ?x))))",
        "(defrule user (go ?x) (test (f ?x)) =>)",
        "(defrule user (go ?x&:(f ?x)) =>)",
        "(defrule user (declare (salience (length$ (create$ (f 1))))) =>)",
        "(deffacts user (seed (f 1)))",
        "(deftemplate user (slot x (default-dynamic (f 1))))",
        "(defmodule OTHER (import MAIN deffunction f)) (deffunction user (?x) (f ?x)) (defmodule MAIN (export ?ALL))",
        "(defmodule OTHER (import MAIN deffunction f)) (deffunction user (?x) (MAIN::f ?x)) (defmodule MAIN (export ?ALL))",
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(&format!(
                "(defmodule MAIN (export ?ALL)) (deffunction f (?x) old) {caller}"
            ))
            .unwrap_or_else(|errors| panic!("{caller}: {errors:?}"));
        assert_eq!(
            undeclared(&mut engine, "(deffunction f (?x ?y) (missing))"),
            ["missing"]
        );
        assert_eq!(print(&mut engine, "(f 1 2)"), "FALSE", "{caller}");
        let error = engine.eval_str("(f 1)").unwrap_err().to_string();
        assert!(error.contains("expected 2"), "{caller}: {error}");
        // A valid definition replaces the empty one.
        engine.load_str("(deffunction f (?x) new)").unwrap();
        assert_eq!(print(&mut engine, "(f 1)"), "new", "{caller}");
    }

    // A callable with the same name in another module is not a caller.
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(
            "(defmodule MAIN (export ?ALL)) (deffunction f () old)
             (defmodule OTHER) (deffunction f () other) (deffunction user () (f))
             (defmodule MAIN)",
        )
        .unwrap();
    assert!(engine.load_str("(deffunction f () (missing))").is_err());
    assert_eq!(undeclared(&mut engine, "(assert (one (f)))"), ["f"]);
}

/// CLIPS 6.30 keeps the previous definition when it rejects the name or the
/// parameter list, which it reads before it touches anything.
#[test]
fn a_rejected_header_keeps_the_previous_function() {
    for header in ["f", "f 1", "f (1)", "f ($?x ?y)", "f \"comment\""] {
        let mut engine = Engine::new(EngineConfig::default());
        engine.load_str("(deffunction f () old)").unwrap();
        assert!(engine.load_str(&format!("(deffunction {header})")).is_err());
        assert_eq!(call(&mut engine, "(f)"), "old\n", "{header}");
    }
}

/// The expression that runs a `build` counts as a caller. CLIPS 6.30 prints
/// `FALSE FALSE` and then still lists `f`; it does not list `g`.
#[test]
fn a_rejected_build_follows_the_same_rules() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str("(deffunction f () old) (deffunction g () old)")
        .unwrap();
    assert_eq!(
        print(
            &mut engine,
            "(build \"(deffunction f () (missing))\") \" \" (f)"
        ),
        "FALSE FALSE"
    );
    assert_eq!(print(&mut engine, "(f)"), "FALSE");
    assert_eq!(
        print(&mut engine, "(build \"(deffunction g () (missing))\")"),
        "FALSE"
    );
    assert!(engine.eval_str("(g)").is_err());
}

/// Issue #457: a rejected callable neither blocks the replacement of a
/// template it names nor leaves its previous body behind to use the old slots.
/// CLIPS 6.30 reports only the missing function and prints `new=2`.
#[test]
fn a_rejected_function_does_not_hold_a_template() {
    let replacement = "(deffunction f () (missing) (assert (item (old 1))))
         (deftemplate item (slot new))
         (defrule r (item (new ?n)) => (printout t \"new=\" ?n crlf))
         (assert (item (new 2)))";
    for previous in ["", "(deffunction f () (assert (item (old 1))))"] {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(&format!("(deftemplate item (slot old)) {previous}"))
            .unwrap();
        assert_eq!(undeclared(&mut engine, replacement), ["missing"]);
        assert_eq!(engine.run(RunLimit::Count(10)).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("new=2\n"));
        assert_eq!(undeclared(&mut engine, "(defrule s => (f))"), ["f"]);
    }

    // One that survives still blocks the replacement.
    let mut engine = Engine::new(EngineConfig::default());
    let errors = engine
        .load_str(
            "(deftemplate item (slot old))
             (deffunction f () (assert (item (old 1))))
             (deftemplate item (slot new))",
        )
        .unwrap_err();
    assert!(
        matches!(&errors[..], [error] if error.to_string().contains("[CSTRCPSR4]")),
        "{errors:?}"
    );
}

/// Issue #457: an initializer cannot run a rejected callable, whose fault may
/// be in a branch that would not have run. CLIPS 6.30 rejects all three.
#[test]
fn a_rejected_function_cannot_define_a_global() {
    let mut engine = Engine::new(EngineConfig::default());
    let errors: Vec<_> = engine
        .load_str(
            "(deffunction f (?x) (if (> ?x 0) then ok else (missing)))
             (defglobal ?*x* = (f 1))
             (defrule r => (printout t \"x=\" ?*x* crlf))",
        )
        .unwrap_err()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(errors.len(), 3, "{errors:?}");
    for (error, expected) in errors
        .iter()
        .zip(["missing", "for f in defglobal `x`", "?*x*"])
    {
        assert!(error.contains(expected), "{errors:?}");
    }
    assert!(engine.get_global("x").is_none());
    assert!(engine.rules().is_empty());
}

/// Issue #451: an initializer runs again on every reset, so CLIPS 6.30 counts
/// it as a caller until the global is redefined.
#[test]
fn a_global_initializer_keeps_a_rejected_function_defined() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str("(deffunction f (?x) (+ ?x 1)) (defglobal ?*g* = (f 1))")
        .unwrap();
    let show = r#"(defrule show => (printout t ?*g* " " (f 1) crlf))"#;
    let rejected = engine.load_str(&format!("(deffunction f (?x) (missing ?x)) {show}"));
    assert_eq!(rejected.unwrap_err().len(), 1);
    engine.reset().unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.get_output("t"), Some("FALSE FALSE\n"));

    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str("(deffunction f (?x) (+ ?x 1)) (defglobal ?*g* = (f 1)) (defglobal ?*g* = 3)")
        .unwrap();
    let errors = engine
        .load_str(&format!("(deffunction f (?x) (missing ?x)) {show}"))
        .unwrap_err();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[1].to_string().contains("for f in"), "{errors:?}");
}

#[test]
fn callers_remain_valid_when_a_rejected_function_is_replaced_by_a_method() {
    let mut engine = Engine::new(EngineConfig::default());
    assert!(engine
        .load_str(
            "(deffunction top (?x) (f ?x))
             (deffunction f (?x) (missing ?x))
             (defmethod f ((?x INTEGER)) (+ ?x 200))
             (deffunction independent () 9)"
        )
        .is_err());
    assert_eq!(call(&mut engine, "(+ (top 7) (independent))"), "216\n");
}

#[test]
fn invalid_methods_do_not_reserve_explicit_or_automatic_indexes() {
    let mut engine = Engine::new(EngineConfig::default());
    assert!(engine
        .load_str(
            "(defmethod f 1 ((?x INTEGER)) (missing ?x))
             (defmethod f 1 ((?x INTEGER)) (+ ?x 200))"
        )
        .is_err());
    assert_eq!(call(&mut engine, "(f 7)"), "207\n");

    let mut engine = Engine::new(EngineConfig::default());
    assert!(engine
        .load_str(
            "(defmethod f ((?x SYMBOL)) (missing ?x))
             (defmethod f ((?x INTEGER)) (+ ?x 200))"
        )
        .is_err());
    // Ferric's existing duplicate-index rejection proves the surviving method
    // received index 1; the rejected automatic method did not consume it.
    assert!(engine
        .load_str("(defmethod f 1 ((?x SYMBOL)) 300)")
        .is_err());
    assert_eq!(call(&mut engine, "(f 7)"), "207\n");
}

#[test]
fn rejected_kind_does_not_grant_kind_specific_import_visibility() {
    let mut engine = Engine::new(EngineConfig::default());
    assert!(engine
        .load_str(
            "(defmodule A (export ?ALL))
             (deffunction f (?x) (missing ?x))
             (defmethod f ((?x INTEGER)) (+ ?x 200))
             (defmodule B (import A deffunction ?ALL))
             (deffunction rejected (?x) (f ?x))
             (defmodule C (import A defgeneric ?ALL))
             (deffunction accepted (?x) (f ?x))"
        )
        .is_err());
    assert_eq!(call(&mut engine, "(accepted 7)"), "207\n");
    engine
        .load_str("(defmodule B (import A deffunction ?ALL))")
        .unwrap();
    assert!(engine.load_str("(defrule bad => (rejected 7))").is_err());
}

#[cfg(feature = "serde")]
#[test]
fn snapshots_keep_only_surviving_callable_definitions_after_load_errors() {
    use ferric_rules_runtime::SerializationFormat;
    let mut engine = Engine::new(EngineConfig::default());
    assert!(engine
        .load_str(
            "(deffunction f (?x) (missing ?x))
             (defmethod f ((?x INTEGER)) (+ ?x 200))
             (deffunction f (?x) (+ ?x 100))"
        )
        .is_err());
    for &format in SerializationFormat::ALL {
        let bytes = engine.serialize(format).unwrap();
        let mut restored = Engine::deserialize(&bytes, format).unwrap();
        assert_eq!(call(&mut restored, "(f 7)"), "207\n");
    }
}

#[test]
fn selected_kind_cascades_settle_callees_before_forward_callers() {
    let definitions = [
        "(defmodule C (export ?ALL))
         (defmethod h () TRUE)
         (deffunction h () FALSE)",
        "(defmodule B (import C deffunction ?ALL) (export ?ALL))
         (defmethod g () (h))
         (deffunction g () TRUE)",
        "(defmodule A (import B deffunction ?ALL))
         (deffunction f () (g))",
    ];
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        let mut source = String::from(
            "(defmodule C (export ?ALL))
             (defmodule B (import C deffunction ?ALL) (export ?ALL))
             (defmodule A (import B deffunction ?ALL))\n",
        );
        for index in order {
            source.push_str(definitions[index]);
            source.push('\n');
        }
        assert!(engine.load_str(&source).is_err());
        engine
            .load_str("(defmodule A (import B deffunction ?ALL))")
            .unwrap();
        assert_eq!(call(&mut engine, "(f)"), "TRUE\n", "order {order:?}");
    }
}

/// Two modules define a method and then a deffunction of one name, and each
/// method calls the other module's name. Source order decides which kind each
/// name gets, and with it whether A, which imports deffunctions, sees `g`.
#[test]
fn source_order_selects_the_kind_a_forward_caller_sees() {
    let modules = "(defmodule B (export ?ALL))
        (defmodule D (import B deffunction ?ALL) (export ?ALL))
        (defmodule B (import D deffunction ?ALL) (export ?ALL))
        (defmodule A (import B deffunction ?ALL))\n";
    let g = "(defmodule B (import D deffunction ?ALL) (export ?ALL))
        (defmethod g () (j))
        (deffunction g () TRUE)\n";
    let j = "(defmodule D (import B deffunction ?ALL) (export ?ALL))
        (defmethod j () (g))
        (deffunction j () TRUE)\n";
    let f = "(defmodule A (import B deffunction ?ALL))
        (deffunction f () (g))\n";

    // `j` is not defined when the method of `g` is read, so the deffunction
    // takes the name. The method of `j` then finds it and takes `j`.
    let mut engine = Engine::new(EngineConfig::default());
    assert!(engine.load_str(&[modules, g, j, f].concat()).is_err());
    assert_eq!(call(&mut engine, "(f)"), "TRUE\n");

    // The other way round, `g` is generic, which A does not import.
    let mut engine = Engine::new(EngineConfig::default());
    assert!(engine.load_str(&[modules, f, j, g].concat()).is_err());
    engine
        .load_str("(defmodule A (import B deffunction ?ALL))")
        .unwrap();
    assert!(engine.load_str("(defrule probe => (f))").is_err());
}
