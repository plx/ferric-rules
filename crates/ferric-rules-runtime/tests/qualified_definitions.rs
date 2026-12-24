//! Constructs defined with a `MODULE::name`, and defglobals that name a module.

use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

fn engine(source: &str) -> Engine {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(source)
        .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    engine
}

fn errors(engine: &mut Engine, source: &str) -> Vec<String> {
    engine
        .load_str(source)
        .err()
        .unwrap_or_default()
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// What evaluating and printing `expression` writes to `t`.
fn print(engine: &mut Engine, expression: &str) -> String {
    engine.clear_output_channel("t");
    engine
        .eval_str(&format!("(printout t {expression})"))
        .unwrap_or_else(|error| panic!("{expression}: {error}"));
    engine.get_output("t").unwrap_or_default().to_owned()
}

/// Every construct kind, defined in module A.
const DEFINITIONS: [&str; 8] = [
    "(defrule A::x (declare (salience 5)) (never) =>)",
    "(deftemplate A::x (slot s))",
    "(deffacts A::x (seed 1))",
    "(deffunction A::x () 1)",
    "(defgeneric A::x)",
    "(defmethod A::x ((?n INTEGER)) ?n)",
    "(defmethod A::x 3 ((?n INTEGER)) ?n)",
    "(defglobal A ?*x* = 1)",
];

const MODULES: &str = "(defmodule A (export ?ALL))
    (deffunction private () 7)
    (defmodule B)";

/// Issue #455: CLIPS 6.30 makes the named module current, so what follows is
/// defined and evaluated there. `private` is visible only in A.
#[test]
fn a_qualified_name_selects_its_module() {
    for definition in DEFINITIONS {
        let mut together = engine(&format!(
            "{MODULES} {definition} (assert (p (private))) (deffunction next () 1)"
        ));
        let mut separate = engine(MODULES);
        assert_eq!(separate.current_module(), "B");
        for form in [
            definition,
            "(assert (p (private)))",
            "(deffunction next () 1)",
        ] {
            assert!(errors(&mut separate, form).is_empty(), "{definition}");
        }
        for engine in [&mut together, &mut separate] {
            assert_eq!(engine.current_module(), "A", "{definition}");
            assert_eq!(engine.find_facts("p").unwrap().len(), 1, "{definition}");
            assert_eq!(print(engine, "(A::next)"), "1", "{definition}");
        }
    }
}

/// CLIPS 6.30 selects the module when it reads the name, so a construct it
/// then rejects selects it too.
#[test]
fn a_rejected_construct_still_selects_its_module() {
    for definition in [
        "(defrule A::x => (missing))",
        "(defrule A::x (declare (salience high)) =>)",
        "(defrule A::x)",
        "(deftemplate A::x (slot s (default (missing))))",
        "(deffacts A::x (p (missing)))",
        "(deffunction A::x () (missing))",
        "(deffunction A::x)",
        "(defmethod A::x () (missing))",
        "(defglobal A ?*x* = (missing))",
        "(defglobal A ?*x*)",
    ] {
        let mut engine = engine(MODULES);
        let reported = errors(&mut engine, definition);
        assert_eq!(reported.len(), 1, "{definition}: {reported:?}");
        assert_eq!(engine.current_module(), "A", "{definition}");
    }
}

#[test]
fn unknown_modules_and_malformed_names_are_rejected() {
    let mut engine = engine(&format!(
        "{MODULES} (deffunction f () kept) (defgeneric unrelated)"
    ));
    for definition in DEFINITIONS {
        let unknown = definition
            .replace("A::x", "NOPE::f")
            .replace("(defglobal A", "(defglobal NOPE");
        let reported = errors(&mut engine, &unknown);
        assert!(
            matches!(&reported[..], [error]
                if error.contains("[PRNTUTIL1] Unable to find defmodule NOPE.")),
            "{unknown}: {reported:?}"
        );
    }
    for malformed in [
        "(deffunction A::x::y () 1)",
        "(defrule A::x::y =>)",
        "(defglobal A::x ?*x* = 1)",
        "(defmodule A::x)",
    ] {
        let reported = errors(&mut engine, malformed);
        assert!(
            matches!(&reported[..], [error] if error.contains("[PRNTUTIL2]")),
            "{malformed}: {reported:?}"
        );
    }
    // The name was never accepted, so the same function here is not affected.
    assert!(engine
        .load_str("(deffunction NOPE::f () (missing))")
        .is_err());
    engine.load_str("(defmodule B)").unwrap();
    assert_eq!(print(&mut engine, "(f)"), "kept");
}

/// CLIPS 6.30 puts `?*x*` in A although B is current, so an importer of A sees
/// it. Ferric ignored the module and defined it in B.
#[test]
fn a_defglobal_belongs_to_the_module_it_names() {
    let mut engine = engine(
        "(defmodule A (export ?ALL)) (defmodule B) (defglobal A ?*x* = 1 ?*y* = (+ ?*x* 1))
         (defmodule C (import A ?ALL)) (defrule r => (printout t ?*x* ?*y* crlf))",
    );
    engine.reset().unwrap();
    engine.set_focus("C").unwrap();
    let result = engine.run(RunLimit::Count(5)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert_eq!(engine.get_output("t"), Some("12\n"));
}

/// Issue #494: the qualifier is not part of a callable's name.
#[test]
fn qualified_callables_are_known_by_their_local_names() {
    const DEFINED: &str = "(defmodule LIB (export ?ALL))
        (defmodule OTHER)
        (deffunction LIB::fact (?n) (if (<= ?n 1) then 1 else (* ?n (fact (- ?n 1)))))
        (defgeneric LIB::kind)
        (defmethod LIB::kind ((?x INTEGER)) integer)
        (defmethod kind ((?x SYMBOL)) symbol)
        (defmethod LIB::twice ((?x NUMBER)) (* 2 ?x))
        (defmodule USER (import LIB ?ALL))";
    const CALLS: &str = "(fact 5) \" \" (LIB::fact 3) \" \" (kind 1) \" \" (LIB::kind a) \" \"
        (twice 4) \" \" (LIB::twice 5) \" \" (funcall fact 4)";
    const EXPECTED: &str = "120 6 integer symbol 8 10 24";

    let mut engine = engine(DEFINED);
    for module in ["USER", "LIB"] {
        let current = if module == "LIB" {
            "(defmodule LIB (export ?ALL))"
        } else {
            ""
        };
        engine
            .load_str(&format!(
                "{current} (defrule {module}::show => (printout t {CALLS}))"
            ))
            .unwrap();
        assert_eq!(print(&mut engine, CALLS), EXPECTED, "top level of {module}");
        engine.reset().unwrap();
        engine.set_focus(module).unwrap();
        engine.run(RunLimit::Count(5)).unwrap();
        assert_eq!(engine.get_output("t"), Some(EXPECTED), "rule in {module}");
    }
    // As for a name that was never qualified, `funcall` takes no module.
    assert_eq!(print(&mut engine, "(funcall LIB::fact 4)"), "FALSE");
}

#[test]
fn qualified_and_unqualified_definitions_are_the_same_callable() {
    let mut engine = engine(
        "(deffunction MAIN::f () 1) (deffunction f () 2)
         (deffunction g () 1) (deffunction MAIN::g () 2)
         (deffunction caller () (h)) (deffunction MAIN::h () (caller-2))
         (deffunction caller-2 () 3)",
    );
    assert_eq!(print(&mut engine, "(f) (g) (caller)"), "223");
    for (conflict, expected) in [
        ("(defgeneric MAIN::f)", "`f`"),
        ("(defmethod MAIN::f () 1)", "`f`"),
        (
            "(defmethod MAIN::m 1 () 1) (defmethod m 2 () 1)",
            "GENRCPSR2",
        ),
        ("(defgeneric n) (deffunction MAIN::n () 1)", "`n`"),
    ] {
        let reported = errors(&mut engine, conflict);
        assert!(
            matches!(&reported[..], [error] if error.contains(expected)),
            "{conflict}: {reported:?}"
        );
    }
    engine
        .load_str("(defmethod k () 1) (defgeneric MAIN::k) (defmethod MAIN::k () 2)")
        .unwrap();
    assert_eq!(print(&mut engine, "(k)"), "2");
    // A rejected body is dropped under either spelling.
    assert_eq!(
        errors(&mut engine, "(deffunction MAIN::g () (missing))").len(),
        1
    );
    assert!(engine.eval_str("(g)").is_err());
}

/// `LoadResult` reports constructs as the source wrote them.
#[test]
fn load_results_keep_the_written_names() {
    let mut engine = Engine::new(EngineConfig::default());
    let result = engine
        .load_str("(deffunction MAIN::f () 1) (defgeneric MAIN::g) (defmethod MAIN::m () 1)")
        .unwrap();
    assert_eq!(result.functions[0].name, "MAIN::f");
    assert_eq!(result.generics[0].name, "MAIN::g");
    assert_eq!(result.methods[0].name, "MAIN::m");
}

/// CLIPS 6.30 lists `qq` in MAIN: the built deffunction selected it.
#[test]
fn a_built_qualified_construct_selects_its_module() {
    let mut engine = engine("(defmodule B)");
    assert_eq!(
        print(
            &mut engine,
            "(progn (build \"(deffunction MAIN::zz () 1)\") (build \"(defrule qq =>)\"))
             (get-defrule-list MAIN) (get-defrule-list B)"
        ),
        "TRUE(qq)()"
    );
    assert_eq!(engine.current_module(), "MAIN");
}
