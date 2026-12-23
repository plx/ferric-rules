//! Load-time variable scoping against CLIPS 6.30: which names a construct may
//! read, and where. The `460_*` corpus cases hold the CLIPS evidence.

use ferric_rules_runtime::{Engine, EngineConfig, HaltReason, RunLimit};

const TEMPLATE: &str = "(deftemplate p (slot n) (multislot m))\n";

fn load(construct: &str) -> Result<Engine, String> {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(&format!("{TEMPLATE}{construct}"))
        .map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
    Ok(engine)
}

fn rejected(construct: &str, diagnostic: &str) {
    match load(construct) {
        Ok(_) => panic!("{construct} loaded"),
        Err(error) => assert!(error.contains(diagnostic), "{construct}: {error}"),
    }
}

fn accepted(construct: &str) {
    if let Err(error) = load(construct) {
        panic!("{construct}: {error}");
    }
}

fn output(source: &str) -> String {
    let mut engine = load(source).unwrap();
    engine.reset().unwrap();
    let result = engine.run(RunLimit::Count(100)).unwrap();
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty, "{source}");
    engine.get_output("t").unwrap_or_default().to_owned()
}

#[test]
fn a_local_is_visible_before_and_beside_its_bind() {
    assert_eq!(
        output(
            r#"(defrule loop =>
                 (loop-for-count (?i 1 3) do
                   (if (> ?i 1) then (printout t "prev=" ?prev " "))
                   (bind ?prev ?i))
                 (if FALSE then (printout t ?later))
                 (while (< ?prev 5) do (bind ?prev (+ ?prev 1)) (bind ?later ?prev))
                 (switch ?later (case 0 then (printout t ?other)) (default (bind ?other x)))
                 (do-for-all-facts ((?f p)) (eq ?other x) (bind ?inner 1))
                 (printout t ?later ?other crlf))"#
        ),
        "prev=1 prev=2 5x\n"
    );
    for actions in [
        "(printout t ?z) (bind ?z 1)",
        "(bind ?q ?q)",
        "(bind $?q 1) (printout t ?q)",
        "(bind ?q 1) (printout t $?q)",
        "(printout t (create$ ?z)) (while FALSE (bind ?z 1))",
        "(progn$ (?x (create$ 1)) (bind ?x-index 7)) (printout t ?x-index)",
        "(do-for-all-facts ((?f p)) (> ?limit 1) (bind ?limit ?f:n))",
    ] {
        accepted(&format!("(defrule r => {actions})"));
        accepted(&format!("(deffunction f () {actions})"));
        accepted(&format!("(defmethod g () {actions})"));
    }
}

#[test]
fn reading_a_local_before_its_bind_runs_stops_the_rule() {
    let mut engine =
        load(r#"(defrule r => (printout t "before") (printout t ?z) (bind ?z 1))"#).unwrap();
    engine.reset().unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
    assert_eq!(engine.get_output("t"), Some("before"));
}

#[test]
fn every_body_rejects_a_variable_it_does_not_define() {
    for (body, name) in [
        ("(printout t ?z)", "z"),
        ("(printout t $?z)", "z"),
        ("(create$ (expand$ $?z))", "z"),
        ("(assert (a ?z))", "z"),
        ("(assert (p (n ?z)))", "z"),
        ("(do-for-fact ((?f p)) TRUE (modify ?f (n ?z)))", "z"),
        ("(if FALSE then ?z)", "z"),
        ("(switch 1 (case ?z then 1))", "z"),
        ("(loop-for-count (?i 1 ?i) 1)", "i"),
        ("(loop-for-count (?i 1 2) 1) (printout t ?i)", "i"),
        ("(progn$ (?i (create$ a)) 1) (printout t ?i)", "i"),
        (
            "(printout t ?i-index) (progn$ (?i (create$ a)) 1)",
            "i-index",
        ),
        ("(do-for-fact ((?f p)) TRUE 1) (printout t ?f)", "f"),
        ("(do-for-fact ((?f p)) TRUE 1) (printout t ?f:n)", "f:n"),
        ("(do-for-fact ((?f p)) TRUE (printout t ?g:n))", "g:n"),
        ("(any-factp ((?f p)) (> ?z 1))", "z"),
        ("(progn$ (?f (create$ 1)) (printout t ?f:n))", "f:n"),
        ("(bind ?f (assert (p (n 2)))) (printout t ?f:n)", "f:n"),
    ] {
        for (construct, wording) in [
            (format!("(defrule r => {body})"), "RHS of defrule `r`"),
            (format!("(deffunction f () {body})"), "deffunction `f`"),
            (format!("(defmethod g () {body})"), "method of `g`"),
        ] {
            rejected(
                &construct,
                &format!("[PRCCODE3] Undefined variable {name} referenced in {wording} at line 2"),
            );
        }
    }
}

#[test]
fn a_compact_slot_reference_needs_an_enclosing_query_of_its_member() {
    for (construct, code) in [
        ("(defrule r ?x <- (p) => (printout t ?x:n))", "PRCCODE3"),
        ("(defrule r (a ?x) => (printout t ?x:n))", "PRCCODE3"),
        (
            "(defrule r ?x <- (p) => (do-for-all-facts ((?y p)) (= ?x:n 1) 1))",
            "PRCCODE3",
        ),
        ("(defrule r ?x <- (p) (test (= ?x:n 1)) =>)", "ANALYSIS4"),
        ("(defrule r (a ?x&:(= ?x:n 1)) =>)", "ANALYSIS4"),
        ("(deffunction f (?x) ?x:n)", "PRCCODE3"),
        ("(defmethod g ((?x INTEGER)) ?x:n)", "PRCCODE3"),
        ("(defmethod g ((?x INTEGER (= ?x:n 1))) ?x)", "PRCCODE3"),
    ] {
        rejected(construct, code);
    }
    // The whole name is an ordinary variable if anything defines it, unless a
    // member of an enclosing query takes it.
    assert_eq!(
        output(
            r#"(deffacts d (p (n 1)) (p (n 2)) (a 7) (b 1 2))
               (defrule locals (declare (salience 3)) ?x <- (p (n 2)) =>
                 (bind ?x:n 5)
                 (printout t ?x:n)
                 (do-for-fact ((?x p)) (= ?x:n 1)
                   (do-for-all-facts ((?y p)) (<= ?x:n ?y:n) (printout t " " ?x:n ?y:n)))
                 (printout t crlf))
               (defrule pattern (declare (salience 2)) (a ?x:n) (b ?y:n&:(< ?y:n 5) ~?y:n) =>
                 (printout t ?x:n ?y:n crlf))
               (deffunction f (?x) (bind ?x:n 3) (+ ?x ?x:n))
               (defrule call => (printout t (f 1) crlf))"#
        ),
        "5 11 12\n71\n4\n"
    );
}

#[test]
fn conditions_read_only_what_an_earlier_condition_binds() {
    for (conditions, name) in [
        ("(p (m ?a&:(neq ?a ?b)) (n ?b))", "b"),
        ("(p (n ?a&:(neq ?a ?b))) (p (n ?b))", "b"),
        ("(f ?a&:(neq ?a ?b) ?b)", "b"),
        ("(f =(+ 1 ?b))", "b"),
        ("(f ~?b ?b)", "b"),
        ("(f ?a&~?b)", "b"),
        ("(f ?a&?b ?b)", "b"),
        ("(f 5&?b)", "b"),
        ("(f ~5&?b) (g ?b)", "b"),
        ("(f ~?b&?b)", "b"),
        ("(f ?b|1)", "b"),
        ("(not (f ?a&:(eq ?a ?b)))", "b"),
        ("(not (f ?b)) (g ?a&:(eq ?a ?b))", "b"),
        ("(exists (f ?b)) (g ?a&~?b)", "b"),
        ("(or (f ?b) (h ?c)) (g ?a&~?b)", "b"),
        ("(forall (f ?a) (g ?a&~?b))", "b"),
        ("(f ?a&:(progn (bind ?b 1) (eq ?b 1)))", "b"),
    ] {
        let source = format!("(defrule r {conditions} =>)");
        rejected(
            &source,
            &format!("[ANALYSIS4] rule `r` variable ?{name} is "),
        );
    }
    for conditions in [
        "(p (n ?b) (m ?a&:(neq ?a ?b)))",
        "(f ?a&:(neq ?a ?a))",
        "(f ?a ~?a)",
        "(f ?b) (g ?a&?b)",
        "(f ?b) (g ?a&~?b|5)",
        "(f $?b&:(> (length$ ?b) 1))",
        "?a <- (f ?b&:(neq ?a ?b))",
        "(or (f ?b) (h ?b)) (g ?a&:(eq ?a ?b))",
        "(not (and (f ?b) (g ?a&:(eq ?a ?b))))",
        "(forall (f ?b) (g ?a&:(eq ?a ?b)))",
        "(f ?a&:(progn$ (?i (create$ 1)) (eq ?i ?a)))",
        "(f ?a&:(any-factp ((?f p)) (eq ?f:n ?a)))",
        "(f ?a&:(bind ?b 1))",
    ] {
        accepted(&format!("(defrule r {conditions} =>)"));
    }
}
