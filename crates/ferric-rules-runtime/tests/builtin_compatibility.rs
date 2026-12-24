//! Existing built-ins agree with CLIPS value, failure, and source-validation rules.
use ferric_rules_runtime::evaluator::EvalError;
use ferric_rules_runtime::{Engine, EngineConfig, EvalStrError, HaltReason, RunLimit, Value};

fn output(source: &str) -> String {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(source).unwrap();
    engine.run(RunLimit::Unlimited).unwrap();
    assert!(
        engine.action_diagnostics().is_empty(),
        "{:?}",
        engine.action_diagnostics()
    );
    engine.get_output("t").unwrap_or_default().to_owned()
}

fn eval(source: &str) -> Result<Value, EvalStrError> {
    Engine::new(EngineConfig::utf8()).eval_str(source)
}

fn assert_integer(source: &str, expected: i64) {
    match eval(source) {
        Ok(Value::Integer(actual)) => assert_eq!(actual, expected, "{source}"),
        other => panic!("{source}: expected INTEGER {expected}, got {other:?}"),
    }
}

/// Compares bit patterns, so the sign of a zero counts.
fn assert_float(source: &str, expected: f64) {
    match eval(source) {
        Ok(Value::Float(actual)) => assert_eq!(
            actual.to_bits(),
            expected.to_bits(),
            "{source}: {actual:?} != {expected:?}"
        ),
        other => panic!("{source}: expected FLOAT {expected:?}, got {other:?}"),
    }
}

fn assert_division_by_zero(source: &str, function: &str) {
    match eval(source) {
        Err(EvalStrError::Evaluation(EvalError::DivisionByZero { function: f, .. })) => {
            assert_eq!(f, function, "{source}");
        }
        other => panic!("{source}: expected division by zero, got {other:?}"),
    }
}

#[test]
fn equality_is_variadic_type_sensitive_and_short_circuits() {
    assert_eq!(
        output(
            r#"(defrule check => (printout t
      (eq a a a) "|" (eq a a b) "|" (neq a b b) "|" (neq a b a) "|"
      (eq 1 1.0 1) "|" (eq a b (/ 1 0)) "|" (neq a a (/ 1 0)) "|"
      (eq (create$ a b) (create$ a b) (create$ a b)) crlf))"#
        ),
        "TRUE|FALSE|TRUE|FALSE|FALSE|FALSE|FALSE|TRUE\n"
    );
}

#[test]
fn modulo_preserves_fractional_operands_and_result_kind() {
    assert_eq!(
        output(
            r#"(defrule check => (printout t
      (mod 5 2) "|" (mod 5 2.0) "|" (mod 7.5 2) "|" (mod 5 0.5) "|"
      (mod -7.5 2) "|" (mod 7.5 -2) "|" (mod -7.5 -2) crlf))"#
        ),
        "1|1.0|1.5|0.0|-1.5|1.5|-1.5\n"
    );
}

/// CLIPS 6.30 (BPG 12.5.1; `AdditionFunction`, `SubtractionFunction` and
/// `MultiplicationFunction`) keeps an exact INTEGER total until the first
/// FLOAT operand and converts that total once, so INTEGERs beyond 2^53 are
/// not rounded one by one.
#[test]
fn mixed_arithmetic_converts_the_integer_prefix_at_the_first_float() {
    assert_float("(+ 9007199254740993 1 0.5)", 9_007_199_254_740_994.0);
    assert_float("(- 9007199254740993 1 0.5)", 9_007_199_254_740_992.0);
    assert_float("(* 9007199254740993 3 1.0)", 27_021_597_764_222_980.0);
    // The INTEGER prefix wraps, like any INTEGER arithmetic, before it is
    // converted.
    assert_float(
        "(+ 9223372036854775807 1 0.0)",
        -9_223_372_036_854_775_808.0,
    );
    // After the first FLOAT, each operand is converted and applied on its own.
    assert_float("(+ 0.5 9007199254740993 1)", 9_007_199_254_740_992.0);
    assert_float("(- 0.5 9007199254740993 1)", -9_007_199_254_740_992.0);
}

/// The INTEGER product 0 converts to 0.0; converting each operand instead
/// would give 0.0 * -5.0 = -0.0.
#[test]
fn mixed_product_of_an_integer_zero_prefix_is_positive_zero() {
    let Ok(Value::Float(product)) = eval("(* 0 -5 1.0)") else {
        panic!("(* 0 -5 1.0) is not a FLOAT");
    };
    assert!(product == 0.0 && !product.is_sign_negative(), "{product:?}");
    assert_eq!(
        output("(defrule check => (printout t (* 0 -5 1.0) crlf))"),
        "0.0\n"
    );
}

/// INTEGER arithmetic wraps on 64-bit overflow: the one `div` quotient and
/// the one `abs` value that are not representable give
/// -9223372036854775808 instead of panicking.
#[test]
fn integer_division_and_abs_wrap_at_the_smallest_integer() {
    assert_integer("(div -9223372036854775808 -1)", i64::MIN);
    // -1e19 truncates (saturating) to -9223372036854775808.
    assert_integer("(div -1e19 -1)", i64::MIN);
    assert_integer("(div -9223372036854775808 1 -1)", i64::MIN);
    assert_integer("(abs -9223372036854775808)", i64::MIN);
    assert_integer("(abs -9223372036854775807)", i64::MAX);
}

/// CLIPS 6.30's `AbsFunction` (bmathfun.c) negates a FLOAT only when it is
/// `< 0.0`, so -0.0 keeps its sign.
#[test]
fn float_abs_negates_only_values_below_zero() {
    assert_float("(abs -0.0)", -0.0);
    assert_float("(abs -1.5)", 1.5);
    assert_eq!(
        output(r#"(defrule check => (printout t (abs -0.0) "|" (abs -1.5) crlf))"#),
        "-0.0|1.5\n"
    );
}

/// INTEGER `+`, `-` and `*` wrap on 64-bit overflow (docs/compatibility.md),
/// on every step, including the INTEGER prefix of a mixed call before it is
/// converted to FLOAT.
#[test]
fn integer_sum_difference_and_product_wrap_on_overflow() {
    assert_integer("(+ 9223372036854775807 1)", i64::MIN);
    assert_integer("(+ 9223372036854775807 1 -1)", i64::MAX);
    assert_integer("(- -9223372036854775808 1)", i64::MAX);
    assert_integer("(- -9223372036854775808 1 -1)", i64::MIN);
    assert_integer("(* 4611686018427387904 2)", i64::MIN);
    assert_integer("(* 4611686018427387904 4 3)", 0);
    // The prefix wraps to 2^63 - 1, which converts to 2^63.
    assert_float(
        "(- -9223372036854775808 1 0.0)",
        9_223_372_036_854_775_808.0,
    );
    assert_float("(* 4611686018427387904 4 1.0)", 0.0);
    assert_float(
        "(* 4611686018427387904 2 -1.0)",
        9_223_372_036_854_775_808.0,
    );
}

/// `/` and `div` take two or more operands, as in CLIPS 6.30 (`(/ <n> <n>+)`):
/// each later operand divides the running quotient, and a zero divisor in
/// any position is an error.
#[test]
fn division_takes_two_or_more_operands() {
    assert_float("(/ 100 2 5)", 10.0);
    assert_float("(/ 100 2.5 -4)", -10.0);
    assert_float("(funcall / 100 2 5)", 10.0);
    assert_float("(/ (expand$ (create$ 100 2 5)))", 10.0);
    assert_integer("(div 100 2 5)", 10);
    // Each FLOAT operand truncates first: 100 div 2 div 5.
    assert_integer("(div 100.9 2.9 5.5)", 10);
    assert_integer("(funcall div 100 2 5)", 10);
    assert_integer("(div (expand$ (create$ 100 2 5)))", 10);
    for source in [
        "(/ 100 2 0)",
        "(/ 100 2 0.0)",
        "(/ 100 2 -0.0)",
        "(/ 0 0 1)",
    ] {
        assert_division_by_zero(source, "/");
    }
    for source in ["(div 100 2 0)", "(div 100 2 0.5)", "(div 0 0 1)"] {
        assert_division_by_zero(source, "div");
    }
}

/// Each later operand divides the running quotient, in source order: with
/// -9223372036854775808, -1 and 2 the first step wraps (to
/// -9223372036854775808) before the second halves it, and the FLOAT
/// quotients round at each step.
#[test]
fn division_applies_divisors_left_to_right() {
    assert_integer(
        "(div -9223372036854775808 -1 2)",
        -4_611_686_018_427_387_904,
    );
    assert_integer("(div -9223372036854775808 2 -1)", 4_611_686_018_427_387_904);
    assert_float("(/ 1 3 0.1)", 1.0 / 3.0 / 0.1);
    assert_float("(/ 1 0.1 3)", 1.0 / 0.1 / 3.0);
    assert_ne!(
        (1.0f64 / 3.0 / 0.1).to_bits(),
        (1.0f64 / 0.1 / 3.0).to_bits()
    );
}

/// As in CLIPS 6.30, whose arithmetic functions read each operand with
/// `GetNumericArgument` in turn, `+ - * / div` evaluate an operand only
/// after the earlier ones were accepted: a non-numeric operand, or a zero
/// divisor of `/` or `div`, ends the call (and the rule's actions) before
/// any later operand is evaluated. `nth$` hides the operand's type from the
/// load-time check.
#[test]
fn arithmetic_stops_evaluating_operands_at_the_first_error() {
    for (call, error) in [
        ("(+ (nth$ 1 (create$ x)) LATER)", "type error"),
        ("(- (nth$ 1 (create$ x)) LATER)", "type error"),
        ("(* (nth$ 1 (create$ x)) LATER)", "type error"),
        ("(/ (nth$ 1 (create$ x)) LATER)", "type error"),
        ("(div (nth$ 1 (create$ x)) LATER)", "type error"),
        ("(/ 2 (nth$ 1 (create$ x)) LATER)", "type error"),
        ("(div 2 (nth$ 1 (create$ x)) LATER)", "type error"),
        ("(/ 2 0 LATER)", "division by zero"),
        ("(/ 2 1 -0.0 LATER)", "division by zero"),
        ("(div 2 0.5 LATER)", "division by zero"),
        ("(div 2 1 0 LATER)", "division by zero"),
    ] {
        let call = call.replace("LATER", "(progn (printout t later) 1)");
        let mut engine = Engine::with_rules(&format!(
            "(defrule fail => (printout t first) {call} (assert (after)))"
        ))
        .unwrap();
        assert_eq!(
            engine.run(RunLimit::Unlimited).unwrap().halt_reason,
            HaltReason::ActionError,
            "{call}"
        );
        assert_eq!(engine.fact_count(), 0, "{call}");
        assert_eq!(engine.get_output("t"), Some("first"), "{call}");
        assert!(
            engine
                .action_diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.to_string().contains(error)),
            "{call}: {:?}",
            engine.action_diagnostics()
        );
    }
}

/// `ceiling` and `floor` return an INTEGER operand unchanged, as `round`
/// does; only a FLOAT operand is rounded.
#[test]
fn ceiling_and_floor_keep_integer_operands_exact() {
    assert_integer("(ceiling 9007199254740993)", 9_007_199_254_740_993);
    assert_integer("(floor 9007199254740993)", 9_007_199_254_740_993);
    assert_integer("(ceiling -9223372036854775807)", -9_223_372_036_854_775_807);
    assert_integer("(floor -9223372036854775807)", -9_223_372_036_854_775_807);
    assert_integer("(ceiling 2.5)", 3);
    assert_integer("(floor -2.5)", -3);
}

#[test]
fn both_length_names_count_lexeme_bytes_and_multifield_fields() {
    assert_eq!(
        output(
            r#"(defrule check => (printout t
      (length abc) "|" (length$ abc) "|" (length "héllo") "|" (length$ "héllo") "|"
      (length (create$ a b c)) "|" (length$ (create$)) crlf))"#
        ),
        "3|3|6|6|3|0\n"
    );
}

#[test]
fn random_single_argument_returns_a_draw_without_evaluating_the_operand() {
    for expression in [
        "(random (progn (printout t unexpected) 1))",
        "(random (expand$ (create$ 1)))",
    ] {
        let mut engine = Engine::with_rules(&format!(
            "(defrule check => (seed 1) (printout t {expression} crlf (random) crlf))"
        ))
        .unwrap();
        assert_eq!(
            engine.run(RunLimit::Unlimited).unwrap().halt_reason,
            HaltReason::AgendaEmpty
        );
        assert_eq!(engine.get_output("t"), Some("1804289383\n846930886\n"));
        assert_eq!(
            engine.get_output("werror"),
            Some("[MISCFUN2] Function random expected either 0 or 2 arguments\n")
        );
        assert!(engine.action_diagnostics().is_empty());
    }
}

#[test]
fn excessive_expanded_random_arguments_fail_before_consuming_a_draw() {
    let mut engine =
        Engine::with_rules("(defrule check => (seed 1) (random (expand$ (create$ 1 2 3))))")
            .unwrap();
    assert_eq!(
        engine.run(RunLimit::Unlimited).unwrap().halt_reason,
        HaltReason::ActionError
    );
    engine
        .load_str("(defrule after => (printout t (random) crlf))")
        .unwrap();
    assert_eq!(
        engine.run(RunLimit::Unlimited).unwrap().halt_reason,
        HaltReason::AgendaEmpty
    );
    // The activation of `after` took the first draw.
    assert_eq!(engine.get_output("t"), Some("846930886\n"));
}

#[test]
fn funcall_evaluates_operands_before_short_circuiting_and_target_arity_checks() {
    assert_eq!(
        output(
            r#"(defrule check =>
              (printout t (funcall eq a b (progn (printout t eager) c)) "|"
                (funcall and FALSE (progn (printout t eager) TRUE)) crlf))"#
        ),
        "eagerFALSE|eagerFALSE\n"
    );
    let mut engine = Engine::with_rules(
        "(defrule check =>
          (funcall abs (progn (printout t left) 1) (progn (printout t right) 2)))",
    )
    .unwrap();
    assert_eq!(
        engine.run(RunLimit::Unlimited).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert_eq!(engine.get_output("t"), Some("leftright"));
}

#[test]
fn funcall_random_invalid_count_evaluates_operands_then_recovers_with_a_draw() {
    let mut engine = Engine::with_rules(
        "(defrule check => (seed 1)
          (printout t (funcall random (progn (printout t eager) 1) 2 3) crlf
            (random) crlf))",
    )
    .unwrap();
    assert_eq!(
        engine.run(RunLimit::Unlimited).unwrap().halt_reason,
        HaltReason::AgendaEmpty
    );
    assert_eq!(engine.get_output("t"), Some("eager1804289383\n846930886\n"));
    assert_eq!(
        engine.get_output("werror"),
        Some("[MISCFUN2] Function random expected either 0 or 2 arguments\n")
    );
    assert!(engine.action_diagnostics().is_empty());
}

#[test]
fn math_errors_stop_the_run_before_later_actions_and_rules() {
    for (expression, diagnostic) in [
        ("(sqrt -1)", "EMATHFUN1"),
        ("(acos 2)", "EMATHFUN1"),
        ("(asin 2)", "EMATHFUN1"),
        ("(acosh 0)", "EMATHFUN1"),
        ("(atanh 1)", "EMATHFUN1"),
        ("(atanh -1)", "EMATHFUN1"),
        ("(log -1)", "EMATHFUN1"),
        ("(** -8 0.5)", "EMATHFUN1"),
        ("(** 0 0)", "EMATHFUN1"),
        ("(** 0 -1)", "EMATHFUN1"),
        ("(log 0)", "EMATHFUN2"),
        ("(log10 0)", "EMATHFUN2"),
        ("(tan 1.5707963267948966)", "EMATHFUN3"),
    ] {
        let mut engine = Engine::with_rules(&format!(
            "(defrule fail (declare (salience 10)) => (printout t prefix) {expression} (assert (after)))
             (defrule later => (assert (later)))"
        )).unwrap();
        assert_eq!(
            engine.run(RunLimit::Unlimited).unwrap().halt_reason,
            HaltReason::ActionError,
            "{expression}"
        );
        assert_eq!(engine.fact_count(), 0, "{expression}");
        assert_eq!(engine.get_output("t"), Some("prefix"));
        assert!(
            engine
                .action_diagnostics()
                .iter()
                .any(|error| error.to_string().contains(diagnostic)),
            "{expression}: {:?}",
            engine.action_diagnostics()
        );
    }
}

#[test]
fn valid_math_boundaries_and_clips_infinities_continue_normally() {
    assert_eq!(
        output(
            r#"(defrule check => (printout t
      (sqrt 0) "|" (acos 1) "|" (asin 0) "|" (acosh 1) "|" (atanh 0) "|"
      (log 1) "|" (log10 1) "|" (** -8 3) "|" (exp 1000) "|" (sinh 1000) "|" (cosh 1000) crlf))"#
        ),
        "0.0|0.0|0.0|0.0|0.0|0.0|0.0|-512.0|inf.0|inf.0|inf.0\n"
    );
}

// CLIPS 6.30 rejects only out-of-range arguments, so NaN propagates; a
// negative base with a NaN exponent is still a domain error for `**`.
#[test]
fn nan_arguments_propagate_through_math_domain_checks() {
    assert_eq!(
        output(
            r#"(defrule check => (bind ?n (- (exp 1000) (exp 1000))) (printout t
      (sqrt ?n) "|" (asin ?n) "|" (acos ?n) "|" (acosh ?n) "|" (atanh ?n) "|"
      (log ?n) "|" (log10 ?n) "|" (** ?n 0.5) crlf))"#
        ),
        "nan.0|nan.0|nan.0|nan.0|nan.0|nan.0|nan.0|nan.0\n"
    );
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str("(defrule check => (** -2 (- (exp 1000) (exp 1000))))")
        .unwrap();
    assert_eq!(
        engine.run(RunLimit::Unlimited).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert!(engine
        .action_diagnostics()
        .iter()
        .any(|error| error.to_string().contains("EMATHFUN1")));
}

#[test]
fn concatenation_rejects_multifields_and_void_without_evaluating_later_operands() {
    for function in ["str-cat", "sym-cat"] {
        for value in ["(create$ x y)", "(printout t first)"] {
            let mut engine = Engine::with_rules(&format!(
                "(defrule fail => ({function} {value} (printout t later)) (assert (after)))"
            ))
            .unwrap();
            assert_eq!(
                engine.run(RunLimit::Unlimited).unwrap().halt_reason,
                HaltReason::ActionError
            );
            assert_eq!(engine.fact_count(), 0);
            assert_eq!(
                engine.get_output("t").unwrap_or_default(),
                if value.starts_with("(printout") {
                    "first"
                } else {
                    ""
                }
            );
            assert!(engine
                .action_diagnostics()
                .iter()
                .any(|error| error.to_string().contains("type error")));
        }
    }
}

#[test]
fn invalid_builtin_calls_do_not_replace_a_rule_or_prevent_later_rules_loading() {
    for (call, code) in [
        ("(abs 1 2)", "ARGACCES4"),
        ("(str-length)", "ARGACCES4"),
        ("(eq a)", "ARGACCES4"),
        ("(min 1 a)", "ARGACCES5"),
        ("(mod 1 wrong)", "ARGACCES5"),
        ("(length$ 1)", "ARGACCES5"),
        ("(sqrt wrong)", "ARGACCES5"),
        ("(str-cat)", "ARGACCES4"),
        ("(retract \"x\")", "ARGACCES5"),
        ("(fact-existp 1.5)", "ARGACCES5"),
        ("(fact-index 1)", "ARGACCES5"),
        ("(fact-slot-value 1 \"x\")", "ARGACCES5"),
    ] {
        let mut engine = Engine::with_rules("(defrule keep => (assert (kept)))").unwrap();
        let errors = engine
            .load_str(&format!(
                "(defrule keep => {call}) (defrule good => (assert (good)))"
            ))
            .unwrap_err();
        assert!(
            errors.iter().any(|error| error.to_string().contains(code)),
            "{call}: {errors:?}"
        );
        assert_eq!(
            engine.run(RunLimit::Unlimited).unwrap().rules_fired,
            2,
            "{call}"
        );
        assert_eq!(engine.find_facts("kept").unwrap().len(), 1);
        assert_eq!(engine.find_facts("good").unwrap().len(), 1);
        assert!(engine.action_diagnostics().is_empty());
    }
}

#[test]
fn checks_cover_nested_callable_default_global_and_lhs_contexts() {
    for source in [
        "(deffunction bad () (abs 1 2))",
        "(defmethod bad () (abs 1 2))",
        "(defglobal ?*bad* = (if FALSE then (abs 1 2) else 1))",
        "(deftemplate bad (slot x (default-dynamic (abs 1 2))))",
        "(deffacts bad (item (abs 1 2)))",
        "(defrule bad (test (eq a)) =>)",
        "(defrule bad (item ?x&:(abs 1 2)) =>)",
        "(defrule bad (item =(abs 1 2)) =>)",
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        let errors = engine.load_str(source).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains("ARGACCES4")),
            "{source}: {errors:?}"
        );
    }
}

#[test]
fn fact_and_slot_data_heads_are_not_builtin_calls() {
    assert_eq!(
        output(
            r"(deftemplate box (slot abs))
      (defrule check => (assert (abs a b c)) (assert (box (abs 7))) (printout t ok crlf))"
        ),
        "ok\n"
    );
}

#[test]
fn unknown_expression_types_are_checked_when_evaluated() {
    let mut engine = Engine::with_rules(
        "(deffunction operand () bad)
         (defrule fail => (min 1 (operand)) (assert (after)))",
    )
    .unwrap();
    assert_eq!(
        engine.run(RunLimit::Unlimited).unwrap().halt_reason,
        HaltReason::ActionError
    );
    assert_eq!(engine.fact_count(), 0);
}

#[test]
fn invalid_callable_replacement_empties_the_function_and_keeps_later_definitions() {
    let mut engine =
        Engine::with_rules("(deffunction keep () 7) (deffunction caller () (keep))").unwrap();
    let errors = engine
        .load_str(
            r#"(deffunction keep () (abs 1 2))
           (deffunction good () 8)
           (defrule report => (printout t (keep) "|" (good) crlf))"#,
        )
        .unwrap_err();
    assert!(errors
        .iter()
        .any(|error| error.to_string().contains("ARGACCES4")));
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    // CLIPS 6.30 prints the same: `caller` keeps the emptied function in use.
    assert_eq!(engine.get_output("t"), Some("FALSE|8\n"));
    assert!(engine.action_diagnostics().is_empty());
}

/// CLIPS 6.30 checks a `sort` predicate before it evaluates the values, prints
/// one notice and returns FALSE. Only the predicate's own error stops the rule.
#[test]
fn sort_reports_an_unusable_predicate_and_continues() {
    let notice = |expected: &str| {
        format!("[ARGACCES5] Function sort expected argument #1 to be of type {expected}\n")
    };
    let unknown = notice("function name, deffunction name, or defgeneric name");
    let deffunction = notice("deffunction name expecting two arguments");
    for (call, expected) in [
        ("(sort nosuch (value))", unknown.clone()),
        ("(sort MAIN::gt (value))", unknown),
        ("(sort one (value))", deffunction.clone()),
        ("(sort one)", deffunction),
        (
            "(sort not (value))",
            notice("function name expecting two arguments"),
        ),
    ] {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(&format!(
                "(deffunction gt (?a ?b) (> ?a ?b))
                 (deffunction one (?a) FALSE)
                 (deffunction value () (printout t \"evaluated\") 1)
                 (defrule r => (printout t {call} \" after\"))"
            ))
            .unwrap();
        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.halt_reason, HaltReason::AgendaEmpty, "{call}");
        assert_eq!(engine.get_output("t"), Some("FALSE after"), "{call}");
        assert_eq!(
            engine.get_output("werror"),
            Some(expected.as_str()),
            "{call}"
        );
    }

    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str("(defrule r => (printout t (sort + 1 b) \" after\"))")
        .unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
    assert_eq!(engine.get_output("t"), None);
}
