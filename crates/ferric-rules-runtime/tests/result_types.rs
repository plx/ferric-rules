//! Load-time checks of nested built-in results against CLIPS 6.30, whose
//! verdict on each form here was observed with the reference image.

use ferric_rules_runtime::{Engine, EngineConfig, RunLimit};

const PRELUDE: &str = "(deftemplate t (slot n)) (deffunction any () 3) (defglobal ?*g* = 4)\n";

fn load(construct: &str) -> Result<(), String> {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(&format!("{PRELUDE}{construct}"))
        .map(|_| ())
        .map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })
}

#[test]
fn a_rejected_nested_result_leaves_later_rules() {
    let mut engine = Engine::new(EngineConfig::default());
    let errors = engine
        .load_str(
            r#"(defrule bad => (printout t (+ 1 (str-cat "a" "b")) crlf))
               (defrule later => (printout t "later" crlf))"#,
        )
        .unwrap_err();
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0]
            .to_string()
            .contains("[ARGACCES5] Function + expected argument #2 to be of type integer or float"),
        "{errors:?}"
    );
    engine.reset().unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(engine.get_output("t"), Some("later\n"));
}

#[test]
fn a_nested_result_that_cannot_satisfy_its_argument_is_rejected() {
    for expression in [
        "(abs (str-cat a))",
        "(str-length (+ 1 2))",
        "(+ 1 (create$ 1))",
        "(+ 1 (printout t x))",
        "(length$ (+ 1 2))",
        "(evenp (sqrt 4))",
        "(explode$ (gensym))",
        "(implode$ (str-cat a))",
        "(+ (> 1 2) 3)",
        "(fact-index (+ 1 2))",
        "(+ 1 (any-factp ((?f t)) TRUE))",
        "(+ 1 (find-fact ((?f t)) TRUE))",
        "(+ 1 (abs (str-cat a)))",
        "(loop-for-count (?i 1 a) do 1)",
        "(loop-for-count (?i 1.5 3) do 1)",
        "(loop-for-count (?i 1 (sqrt 9)) do 1)",
        "(loop-for-count (str-cat a) do 1)",
        "(progn$ (?i abc) 1)",
        "(progn$ (?i (+ 1 2)) 1)",
        "(foreach ?i 3 1)",
    ] {
        for construct in [
            format!("(defrule r => {expression})"),
            format!("(defrule r => (if FALSE then {expression}))"),
            format!("(defrule r => (assert (x {expression})))"),
            format!("(defrule r => (assert (t (n {expression}))))"),
            format!("(defrule r (test {expression}) =>)"),
            format!("(defrule r (a ?x&:(eq ?x {expression})) =>)"),
            format!("(deffunction f () {expression})"),
            format!("(defmethod m () {expression})"),
            format!("(defmethod m ((?x INTEGER (eq ?x {expression}))) 1)"),
            format!("(defglobal ?*h* = {expression})"),
            format!("(deffacts d (x {expression}))"),
            format!("(deftemplate u (slot n (default-dynamic {expression})))"),
        ] {
            let error = load(&construct).expect_err(&construct);
            assert!(
                error.contains("[ARGACCES5]") || error.contains("[PRNTUTIL2]"),
                "{construct}: {error}"
            );
        }
    }
}

#[test]
fn a_nested_result_of_an_unknown_or_overlapping_type_loads() {
    for expression in [
        "(+ 1 (any))",
        "(+ 1 ?*g*)",
        "(+ 1 (nth$ 1 (create$ 1)))",
        "(+ 1 (if TRUE then 1))",
        "(+ 1 (progn (str-cat a)))",
        "(+ 1 (member$ a (create$ a)))",
        "(evenp (+ 1 2))",
        "(evenp (div 4 2))",
        "(explode$ (str-cat a b))",
        "(explode$ (upcase abc))",
        "(length$ (str-cat a))",
        "(implode$ (nth$ 1 (create$ a)))",
        "(str-cat (printout t \"\"))",
        "(str-cat (create$ a b))",
        "(symbol-to-instance-name (str-cat a))",
        "(random 1 (max 2 3))",
        // An expansion hides the types of its call's arguments and result.
        "(+ (str-cat 1) (expand$ (create$ 1 2)))",
        "(+ 1 (str-cat (expand$ (create$ 1 2))))",
        "(loop-for-count (?i 1 (+ 1 2)) do 1)",
        "(loop-for-count (any) do 1)",
        "(progn$ (?i (any)) 1)",
        "(foreach ?i (find-all-facts ((?f t)) TRUE) 1)",
    ] {
        for construct in [
            format!("(defrule r => (if FALSE then {expression}))"),
            format!("(deffunction f () {expression})"),
        ] {
            load(&construct).unwrap_or_else(|error| panic!("{construct}: {error}"));
        }
    }
    load("(defrule r => (if FALSE then (retract (+ 1 2)) (focus (sym-cat MA IN))))").unwrap();
}
