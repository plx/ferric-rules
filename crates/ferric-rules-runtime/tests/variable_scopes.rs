//! Load-time variable scoping against CLIPS 6.30: which names a construct may
//! read, and where, and which a pattern address may take. The `460_*` and
//! `463_*` corpus cases hold the CLIPS evidence.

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

/// A `bind` of a loop variable must not make its name readable elsewhere.
#[test]
fn every_body_rejects_a_bind_of_an_enclosing_loop_variable() {
    for (code, body) in [
        (
            "PRCDRPSR1",
            "(loop-for-count (?i 1 2) (bind ?i 7)) (printout t ?i)",
        ),
        (
            "PRCDRPSR1",
            "(if FALSE then (printout t ?i)) (loop-for-count (?i 1 2) (bind ?i 7))",
        ),
        (
            "PRCDRPSR1",
            "(loop-for-count (?x-index 1 2) (progn$ (?x (create$ a)) (bind ?x-index 7)))",
        ),
        (
            "MULTIFUN2",
            "(progn$ (?x (create$ a b)) (bind ?x 7)) (printout t ?x)",
        ),
        (
            "MULTIFUN2",
            "(foreach ?x (create$ a b) (while FALSE (bind ?x 7))) (printout t ?x)",
        ),
        (
            "MULTIFUN2",
            "(progn$ (?x (create$ a b)) (assert (p (n (bind ?x 7)))))",
        ),
    ] {
        rejected(&format!("(defrule r => {body})"), code);
        rejected(&format!("(deffunction f () {body})"), code);
        rejected(&format!("(defmethod g () {body})"), code);
    }
    // The loop protects its variable only in its body.
    let body = r"(loop-for-count (?i 1 2) (bind ?j ?i))
                 (bind ?i 4) (progn$ (?i (create$ a b)) (printout t ?i)) (printout t ?i ?j)";
    assert_eq!(output(&format!("(defrule r => {body})")), "ab42");
    assert_eq!(
        output(&format!("(deffunction f () {body}) (defrule r => (f))")),
        "ab42"
    );
}

/// A name such as `?x:n` belongs to the innermost loop or query that defines it:
/// a loop by the whole name, a query of `?x` as the slot `n` of its member.
#[test]
fn a_loop_variable_named_like_a_slot_hides_the_slot_of_an_outer_member() {
    for (body, expected) in [
        (
            r#"(do-for-all-facts ((?x p)) TRUE
                 (loop-for-count (?x:n 1 2) do (printout t ?x:n " "))
                 (printout t ?x:n))"#,
            "1 2 3",
        ),
        (
            r#"(do-for-all-facts ((?x p)) TRUE
                 (progn$ (?x:n (create$ a ?x:n)) (printout t ?x:n ?x:n-index " ")))"#,
            "a1 32 ",
        ),
        (
            r#"(do-for-all-facts ((?x p)) (foreach ?x:n (create$ FALSE TRUE) do ?x:n)
                 (foreach ?x:n (create$ a b) do (printout t ?x:n $?x:n-index " ")))"#,
            "a1 b2 ",
        ),
        (
            r#"(progn$ (?x:n (create$ a b))
                 (do-for-all-facts ((?x p)) TRUE (printout t ?x:n))
                 (do-for-all-facts ((?y p)) TRUE (printout t ?x:n ?y:n))
                 (printout t ?x:n " "))"#,
            "3a3a 3b3b ",
        ),
        (
            r#"(do-for-all-facts ((?x p)) TRUE
                 (progn$ (?x (create$ a b)) (printout t ?x ?x:n " ")))"#,
            "a3 b3 ",
        ),
        (
            r"(do-for-all-facts ((?x p)) TRUE
                 (foreach ?x:n (create$ 5 6) (assert (q ?x:n))))
               (do-for-all-facts ((?f q)) TRUE (printout t ?f:implied))",
            "(5)(6)",
        ),
    ] {
        let facts = "(deffacts d (p (n 3)))";
        for source in [
            format!("{facts} (defrule r => {body})"),
            format!("{facts} (deffunction f () {body}) (defrule r => (f))"),
            format!("{facts} (defmethod g () {body}) (defrule r => (g))"),
        ] {
            assert_eq!(output(&source), expected, "{source}");
        }
    }
    for (condition, fires) in [
        (
            "(any-factp ((?x p)) (progn$ (?x:n (create$ a FALSE)) ?x:n))",
            false,
        ),
        (
            "(any-factp ((?x p)) (progn$ (?x:m (create$ a FALSE)) ?x:n))",
            true,
        ),
        (
            "(progn$ (?x:n (create$ a FALSE)) (any-factp ((?x p)) ?x:n))",
            true,
        ),
        (
            "(any-factp ((?x p)) (foreach ?x:n (create$ a b) (= ?x:n-index 2)))",
            true,
        ),
    ] {
        for conditions in [
            format!("(go) (test {condition})"),
            format!("(go $?z&:{condition})"),
        ] {
            let source = format!(
                "(deffacts d (p (n 3)) (go)) (defrule r {conditions} => (printout t fired))"
            );
            assert_eq!(
                output(&source),
                if fires { "fired" } else { "" },
                "{source}"
            );
        }
    }
}

/// The index that a `progn$` or `foreach` defines hides the body's own local of
/// that name from reads, but a `bind` in the loop assigns the local.
#[test]
fn a_bind_of_a_field_index_assigns_the_local_that_the_loop_hides() {
    for (body, expected) in [
        (
            r#"(progn$ (?x (create$ a b)) (bind ?x-index 7) (printout t ?x-index " "))
               (printout t ?x-index)"#,
            "1 2 7",
        ),
        (
            r#"(bind ?x-index 40)
               (foreach ?x (create$ a b)
                 (bind ?x-index (+ ?x-index 10))
                 (if (= ?x-index 2) then (printout t two " ") (break)))
               (printout t ?x-index)"#,
            "two 12",
        ),
        (
            r#"(progn$ (?x (create$ a b))
                 (progn$ (?x (create$ c)) (bind ?x-index 7) (printout t ?x ?x-index " "))
                 (printout t ?x ?x-index " "))
               (printout t ?x-index)"#,
            "c1 a1 c1 b2 7",
        ),
        (
            r#"(progn$ (?x (create$ a b))
                 (bind ?x-index 7)
                 (loop-for-count (?x-index 5 6) (printout t ?x-index " "))
                 (do-for-all-facts ((?x-index p)) TRUE (printout t ?x-index:n " "))
                 (printout t ?x-index " "))
               (printout t ?x-index)"#,
            "5 6 3 1 5 6 3 2 7",
        ),
        (
            r#"(bind ?x-index 3)
               (progn$ (?x (create$ a b)) (bind ?x-index) (printout t ?x-index " "))
               (progn$ (?x (create$)) (bind ?x-index 8))
               (bind ?x-index (progn$ (?x (create$ a b c)) (bind ?x-index 9) ?x-index))
               (printout t ?x-index)"#,
            "1 2 3",
        ),
    ] {
        let facts = "(deffacts d (p (n 3)))";
        assert_eq!(
            output(&format!("{facts} (defrule r => {body})")),
            expected,
            "{body}"
        );
        assert_eq!(
            output(&format!(
                "{facts} (deffunction f () {body}) (defrule r => (f))"
            )),
            expected,
            "{body}"
        );
    }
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
        ("(loop-for-count (?i 1 ?i) do 1)", "i"),
        ("(loop-for-count (?i 1 2) do 1) (printout t ?i)", "i"),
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

/// CLIPS 6.30 reports `f:n` as unbound in each of these.
#[test]
fn an_unset_local_never_reads_the_slot_of_a_pattern_address() {
    for actions in [
        "(printout t ?f:n) (bind ?f:n 99)",
        "(if FALSE then (bind ?f:n 99)) (assert (a ?f:n))",
        "(bind ?f:n 99) (bind ?f:n) (switch 1 (default (printout t ?f:n)))",
        "(if FALSE then (bind ?f:n 99)) (progn$ (?x (create$ 1)) (loop-for-count 1 (while ?f:n do 1)))",
        "(do-for-fact ((?f p)) (= ?f:n 1) (bind ?v ?f:n) (if FALSE then (bind ?f:n 9))) (assert (a ?v ?f:n))",
        "(do-for-fact ((?g p)) (bind-later) (bind ?f:n 9))",
    ] {
        let mut engine = load(&format!(
            "(deffacts d (p (n 1)))
             (deffunction bind-later () (if FALSE then (bind ?f:n 1)) ?f:n)
             (defrule r ?f <- (p) => {actions})"
        ))
        .unwrap();
        engine.reset().unwrap();
        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.halt_reason, HaltReason::ActionError, "{actions}");
        let [error] = engine.action_diagnostics() else {
            panic!("{actions}")
        };
        assert!(
            error.to_string().contains("unbound variable `?f:n`"),
            "{actions}: {error}"
        );
        assert_eq!(engine.get_output("t").unwrap_or_default(), "", "{actions}");
        assert!(engine.find_facts("a").unwrap().is_empty(), "{actions}");
    }
}

#[test]
fn a_variable_name_may_contain_several_colons() {
    assert_eq!(
        output(
            r"(deffacts d (a 5 6) (b 6) (c 1 2))
               (defrule r (a ?x:n:m ?x:1) (b ?y:n&?x:1&~?x:n:m) (c $?z::n) (test (> ?x:1 ?x:n:m)) =>
                 (bind ?x: (+ ?x:n:m 1))
                 (bind $?w:2 (create$ ?x: $?z::n))
                 (printout t ?x:n:m ?x:1 ?y:n ?x: ?w:2 (length$ ?z::n)))"
        ),
        "5666(6 1 2)2"
    );
    for (rule, name) in [
        ("(defrule r (a ?x:n) => (printout t ?x:n:m))", "x:n:m"),
        ("(defrule r (a ?x:n:m) => (printout t ?x:n))", "x:n"),
        ("(defrule r (a ?x:2) => (printout t ?x:1))", "x:1"),
    ] {
        rejected(rule, &format!("Undefined variable {name} "));
    }
    // Whatever follows a colon belongs to the name, in every place that names a
    // variable. Only a query member may not have a colon in Ferric.
    assert_eq!(
        output(
            r"(deffacts d (a 1 2 3 4))
               (deffunction f (?p:1 $?q:n)
                 (loop-for-count (?i:n 1 2) (printout t ?i:n))
                 (progn$ (?e:f ?q:n) (printout t ?e:f ?e:f-index))
                 (foreach ?g:h ?q:n (printout t ?g:h ?g:h-index))
                 ?p:1)
               (defmethod g ((?m:n INTEGER)) ?m:n)
               (defrule r ?f:x <- (a ?x:01 ?x:1.5 ?x:?y ?x:+1) (not (b ?x:01)) =>
                 (assert (b ?x:01))
                 (printout t (f 7 u) (g 8) ?x:01 ?x:1.5 ?x:?y ?x:+1)
                 (retract ?f:x))"
        ),
        "12u1u1781234"
    );
    rejected(
        "(deffunction f () (any-factp ((?f:n p)) TRUE))",
        "its name cannot contain a colon",
    );
}

/// The calls that no native test replaces are checked in quantified patterns too.
#[test]
fn calls_in_quantified_patterns_read_only_bound_variables() {
    for constraint in [
        "?a&:(> (* ?a 2) ?b)",
        "=(* ?b 2)",
        "?a&~:(> ?a ?b)",
        "~=(* ?b 2)",
        "1|=(* ?b 2)",
    ] {
        for condition in [
            format!("(not (g {constraint}))"),
            format!("(exists (g {constraint}))"),
            format!("(forall (f ?c) (g {constraint}))"),
            format!("(forall (f ?c) (h ?c) (g {constraint}))"),
            format!("(not (and (f ?c) (not (g {constraint}))))"),
        ] {
            rejected(
                &format!("(defrule r (e) {condition} =>)"),
                "[ANALYSIS4] rule `r` variable ?b is ",
            );
            accepted(&format!("(defrule r (e ?b) {condition} =>)"));
        }
    }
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

#[test]
fn a_pattern_address_needs_a_name_that_its_scope_does_not_bind() {
    for (conditions, code) in [
        ("?f <- (a ?) ?f <- (b ?)", "ANALYSIS1"),
        ("(and ?f <- (a ?) ?f <- (b ?))", "ANALYSIS1"),
        ("(or ?f <- (a ?) (b ?)) ?f <- (c ?)", "ANALYSIS1"),
        ("?f <- (a ?) (b ~?f) ?f <- (c ?)", "ANALYSIS1"),
        ("(a ?f) ?f <- (b ?)", "ANALYSIS2"),
        ("(or (a ?f) (b ?)) ?f <- (c ?)", "ANALYSIS2"),
        ("?f <- (a ?) (b ?f) ?f <- (c ?)", "ANALYSIS2"),
        ("?f <- (a ?f) ?f <- (b ?)", "ANALYSIS2"),
        ("(p (m $? ?f $?)) ?f <- (b ?)", "ANALYSIS2"),
        ("(a $?f) ?f <- (b ?)", "ANALYSIS3"),
    ] {
        let rule = format!("(defrule r {conditions} => (printout t ?f))");
        rejected(&rule, &format!("[{code}] rule `r` variable ?f "));
    }
    for conditions in [
        "(or ?f <- (a ?) ?f <- (b ?))",
        "(or ?f <- (a ?) (b ?f)) (c ?f)",
        "(not (a ?f)) ?f <- (b ?)",
        "(not (a $?f)) ?f <- (b ?)",
        "(exists (a ?f) (b ?f)) ?f <- (c ?)",
        "(forall (a ?f) (b ?f)) ?f <- (c ?)",
        "?f <- (a ?f)",
    ] {
        accepted(&format!("(defrule r {conditions} => (printout t ?f))"));
    }
}

#[test]
fn fields_spell_a_variable_in_one_way() {
    for conditions in [
        "(a ?v) (b $?v)",
        "(a $?v) (b ?v)",
        "(a ?v $?v)",
        "(a $?v) (b ?w&~?v)",
        "(a $?v) (b 1|?v)",
        "(p (m $?v)) (p (n ?v))",
        "(a ?v) (not (b $?v))",
        "(a ?v) (not (and (b ?) (c $?v)))",
        "(not (and (a ?v) (b $?v)))",
        "(or (a $?v) (b ?)) (c ?v)",
        "?v <- (a ?) (b $?v)",
        "?v <- (a $?v)",
        "?v <- (a ?) (forall (b ?) (c $?v))",
    ] {
        rejected(
            &format!("(defrule r {conditions} =>)"),
            "[ANALYSIS3] rule `r` variable ?v is used as both a single and a multifield variable",
        );
    }
    for conditions in [
        // Expressions take either spelling.
        "(a ?v) (test (eq $?v 1))",
        "(a $?v) (b ?w&:(member$ ?w ?v)&=(nth$ 1 ?v))",
        "?v <- (a ?) (test (neq $?v 1))",
        // Neither variable is visible to the other.
        "(not (a ?v)) (b $?v)",
        "(or (a ?v) (b $?v))",
        "(not (a ?v)) (not (b $?v))",
    ] {
        accepted(&format!("(defrule r {conditions} =>)"));
    }
}
