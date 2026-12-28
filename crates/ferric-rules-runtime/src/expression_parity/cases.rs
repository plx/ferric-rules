use super::Step::{Clear, Continue, Eval, Load, Reset, Run};
use super::{apply, compare, tree, Datum, Engine, EngineConfig, Observation, Outcome, Step};
use crate::HaltReason::{ActionError, AgendaEmpty, HaltRequested, LimitReached};
use crate::RunLimit::{Count, Unlimited};

const INCREMENT: &str = "(deffunction increment (?x) (+ ?x 1))";

fn baseline(config: EngineConfig, steps: &[Step<'_>]) -> Vec<Observation> {
    compare(config, steps, tree, tree, &vec![0; steps.len()])
}

fn check_execution(steps: &[Step<'_>], entries: &[usize]) -> Vec<Observation> {
    #[cfg(all(not(feature = "tracing"), not(kani)))]
    return compare(EngineConfig::utf8(), steps, tree, super::candidate, entries);
    #[cfg(any(feature = "tracing", kani))]
    {
        assert_eq!(steps.len(), entries.len());
        baseline(EngineConfig::utf8(), steps)
    }
}

#[test]
fn clear_and_redefinition_replace_both_the_function_and_the_rule() {
    let first = "(deffunction adjust (?x) (+ ?x 1))
        (defrule total => (bind ?x 0) (loop-for-count 2 (bind ?x (+ ?x 3)))
          (assert (answer (adjust ?x))))";
    let second = "(deffunction adjust (?x) (- ?x 2))
        (defrule total => (bind ?x 1) (loop-for-count 3 (bind ?x (* ?x 3)))
          (assert (answer (adjust ?x))))";
    for (a, b, old, new) in [(first, second, 7, 25), (second, first, 25, 7)] {
        let log = check_execution(
            &[
                Load(a),
                Reset,
                Run(Unlimited),
                Load("(defrule total => (loop-for-count 1.5 (printout t unexpected)))"),
                Reset,
                Run(Unlimited),
                Load(b),
                Reset,
                Run(Unlimited),
                Clear,
                Load(b),
                Reset,
                Run(Unlimited),
                Load("(deffunction adjust (?x) 91)"),
                Reset,
                Run(Unlimited),
            ],
            &[0, 0, 2, 0, 0, 2, 0, 0, 2, 0, 0, 0, 2, 0, 0, 2],
        );
        assert!(matches!(log[3].outcome, Outcome::Failed(_)));
        for (i, answer) in [(2, old), (5, old), (8, new), (12, new), (15, 91)] {
            assert_eq!(log[i].outcome, Outcome::Ran(1, AgendaEmpty));
            assert_eq!(log[i].facts.last().unwrap().3, [Datum::Integer(answer)]);
        }
    }
}

#[test]
fn mixed_calls_write_the_global_once_each_in_a_reused_engine() {
    for calls in [1_i64, 1000] {
        let source = format!(
            "(deftemplate result (slot val))
            (defglobal ?*calls* = 0)
            (deffunction mixed (?x)
              (bind ?*calls* (+ ?*calls* 1))
              (if (> ?x 0) then (+ ?x ?*calls*) else 0))
            (defrule total => (bind ?sum 0)
              (loop-for-count (?i 1 {calls}) (bind ?sum (+ ?sum (mixed ?i))))
              (assert (result (val ?sum))))"
        );
        let log = check_execution(
            &[Load(&source), Reset, Run(Unlimited), Reset, Run(Unlimited)],
            &[0; 5],
        );
        for step in [&log[2], &log[4]] {
            assert_eq!(step.outcome, Outcome::Ran(1, AgendaEmpty));
            assert_eq!(
                step.globals[&("MAIN".to_owned(), "calls".to_owned())],
                Datum::Integer(calls)
            );
            assert_eq!(
                step.facts.last().unwrap().3,
                [Datum::Integer(calls * (calls + 1))]
            );
        }
    }
}

#[cfg(feature = "serde")]
#[test]
fn each_sweep_enters_the_expected_unit_before_and_after_restore() {
    use std::fmt::Write as _;

    let mut branch = "(deffunction absolute (?x) (if (< ?x 0) then".to_owned();
    for i in 0..50 {
        write!(branch, " (bind ?x (+ ?x (* 2 {i})))").unwrap();
    }
    branch.push_str(") ?x)");
    for calls in [1_usize, 2, 8, 32, 128, 512, 1000] {
        let n = i64::try_from(calls).unwrap();
        let sum = n * (n + 1) / 2;
        for (definition, operand, entries, answer) in [
            (INCREMENT, "(increment ?i)", calls, sum + n),
            (branch.as_str(), "(absolute ?i)", calls, sum),
            (
                branch.as_str(),
                "(absolute (* -1 ?i))",
                calls,
                2450 * n - sum,
            ),
            // With no call inside, the whole counted loop runs as one region.
            ("", "?i", 1, sum),
        ] {
            let source = format!(
                "(deftemplate result (slot val)) {definition}
                (defrule total => (bind ?sum 0)
                  (loop-for-count (?i 1 {calls}) (bind ?sum (+ ?sum {operand})))
                  (assert (result (val ?sum))))"
            );
            let log = check_execution(
                &[
                    Load(&source),
                    Reset,
                    Run(Unlimited),
                    Reset,
                    Step::Restore(crate::SerializationFormat::Cbor),
                    Run(Unlimited),
                ],
                &[0, 0, entries, 0, 0, entries],
            );
            for step in [&log[2], &log[5]] {
                assert_eq!(step.outcome, Outcome::Ran(1, AgendaEmpty));
                assert_eq!(step.facts.last().unwrap().3, [Datum::Integer(answer)]);
            }
        }
    }
}

// A deliberately tiny stand-in. It handles one exact input and delegates
// before executing anything for every other operation.
fn double(engine: &mut Engine, step: Step<'_>) -> (Outcome, usize) {
    if let Eval("(increment 41)") = step {
        (Outcome::Returned(Datum::Integer(42)), 1)
    } else {
        tree(engine, step)
    }
}

#[test]
fn the_double_enters_only_for_its_supported_expression() {
    compare(
        EngineConfig::utf8(),
        &[
            Load(INCREMENT),
            Reset,
            Eval("(increment 41)"),
            Eval("(increment 2)"),
        ],
        tree,
        double,
        &[0, 0, 1, 0],
    );
}

#[test]
#[should_panic(expected = "unexpected candidate execution count")]
fn matching_results_do_not_hide_later_fallback() {
    compare(
        EngineConfig::utf8(),
        &[
            Load(INCREMENT),
            Reset,
            Eval("(increment 41)"),
            Eval("(increment 2)"),
        ],
        tree,
        double,
        &[0, 0, 1, 1],
    );
}

#[test]
#[should_panic(expected = "different observations at step 0")]
fn a_different_type_with_the_same_magnitude_fails() {
    compare(
        EngineConfig::utf8(),
        &[Eval("1")],
        tree,
        |_, _| (Outcome::Returned(Datum::Float(1.0_f64.to_bits())), 1),
        &[1],
    );
}

#[test]
#[should_panic(expected = "different observations at step 0")]
fn extra_output_on_another_channel_fails() {
    compare(
        EngineConfig::utf8(),
        &[Eval("1")],
        tree,
        |engine, step| {
            engine.router.write("stderr", "extra");
            (apply(engine, step), 1)
        },
        &[1],
    );
}

#[test]
#[should_panic(expected = "different observations at step 2")]
fn a_replayed_effect_fails_even_with_an_identical_return_value() {
    compare(
        EngineConfig::utf8(),
        &[
            Load(
                "(defglobal ?*calls* = 0)
              (deffunction touch () (bind ?*calls* (+ ?*calls* 1)) TRUE)",
            ),
            Reset,
            Eval("(touch)"),
        ],
        tree,
        |engine, step| {
            if let Eval(_) = step {
                engine.eval_str("(touch)").unwrap();
                (apply(engine, step), 1)
            } else {
                tree(engine, step)
            }
        },
        &[0, 0, 1],
    );
}

#[test]
#[should_panic(expected = "different observations at step 0")]
fn a_different_stop_reason_alone_fails() {
    compare(
        EngineConfig::utf8(),
        &[Run(Unlimited)],
        tree,
        |engine, step| {
            assert_eq!(apply(engine, step), Outcome::Ran(0, AgendaEmpty));
            (Outcome::Ran(0, HaltRequested), 1)
        },
        &[1],
    );
}

#[test]
fn typed_values_wrap_mix_and_skip_unselected_errors() {
    let log = baseline(
        EngineConfig::utf8(),
        &[
            Load(INCREMENT),
            Reset,
            Eval("(increment 9223372036854775807)"),
            Eval("(increment 1.5)"),
            Eval("(if FALSE then (increment bad) else (create$ x \"x\" [x] -0.0))"),
            Eval("(increment bad)"),
            Eval("(increment 1)"),
        ],
    );
    assert_eq!(log[2].outcome, Outcome::Returned(Datum::Integer(i64::MIN)));
    assert_eq!(
        log[3].outcome,
        Outcome::Returned(Datum::Float(2.5_f64.to_bits()))
    );
    assert_eq!(
        log[4].outcome,
        Outcome::Returned(Datum::Fields(vec![
            Datum::Symbol("x".into()),
            Datum::String("x".into()),
            Datum::Instance("x".into()),
            Datum::Float((-0.0_f64).to_bits()),
        ]))
    );
    assert!(
        matches!(&log[5].outcome, Outcome::Failed(s) if s.contains("TypeError") && s.contains("SourceSpan"))
    );
    assert_eq!(log[6].outcome, Outcome::Returned(Datum::Integer(2)));
}

#[test]
fn clips_short_circuiting_and_recursive_local_frames() {
    for (source, output) in [
        (include_str!("../../../../tests/clips_compat/corpus/procedural/013_logic_short_circuit.clp"),
         include_str!("../../../../tests/clips_compat/corpus/procedural/013_logic_short_circuit.out")),
        (include_str!("../../../../tests/clips_compat/corpus/procedural/063_local_bind_recursive_frame_isolation.clp"),
         include_str!("../../../../tests/clips_compat/corpus/procedural/063_local_bind_recursive_frame_isolation.out")),
    ] {
        let log = baseline(EngineConfig::utf8(), &[
            Load(source), Reset, Run(Unlimited), Run(Unlimited), Reset, Run(Unlimited),
        ]);
        for step in [&log[2], &log[5]] {
            assert_eq!(step.outcome, Outcome::Ran(1, AgendaEmpty));
            assert_eq!(step.output.get_output("t").unwrap(), output);
            assert!(step.output.get_output("wtrace").unwrap().contains("FIRE"));
            assert!(step.diagnostics.is_empty());
        }
        assert_eq!(log[3].outcome, Outcome::Ran(0, AgendaEmpty));
        assert_eq!(log[3].output, log[2].output);
    }
}

#[test]
fn a_failed_firing_keeps_effects_and_the_next_rule_can_resume() {
    let source = "(defglobal ?*n* = 0)
(deffunction add (?x) (+ ?x 1))
(defrule fail (declare (salience 1)) =>
   (printout t before) (bind ?*n* (+ ?*n* 1)) (assert (saved ?*n*))
   (add bad) (printout t after))
(defrule later => (printout t later))";
    let steps = [
        Load(source),
        Reset,
        Run(Unlimited),
        Run(Count(1)),
        Run(Unlimited),
        Reset,
        Run(Unlimited),
    ];
    let log = baseline(EngineConfig::utf8(), &steps);
    for step in [&log[2], &log[6]] {
        assert_eq!(step.outcome, Outcome::Ran(1, ActionError));
        assert_eq!(step.output.get_output("t").unwrap(), "before");
        assert_eq!(
            step.globals[&("MAIN".into(), "n".into())],
            Datum::Integer(1)
        );
        assert_eq!(step.facts.last().unwrap().2, "(saved 1)");
        assert_eq!(step.agenda.len(), 1);
        assert_eq!(step.agenda[0].rule_name, "later");
        assert_eq!(step.diagnostics.len(), 1);
        let error = &step.diagnostics[0];
        assert!(
            error.contains("TypeError") && error.contains("SourceSpan { line: 2, column: 23 }"),
            "{error}"
        );
    }
    assert_eq!(log[3].outcome, Outcome::Ran(1, LimitReached));
    assert_eq!(log[3].output.get_output("t").unwrap(), "beforelater");
    assert_eq!(log[4].outcome, Outcome::Ran(0, AgendaEmpty));
}

#[test]
fn exact_and_one_short_depth_and_iteration_budgets() {
    let mut config = EngineConfig::utf8();
    config.max_call_depth = 4;
    let log = baseline(
        config,
        &[
            Load("(deffunction down (?n) (if (> ?n 0) then (down (- ?n 1)) else ?n))"),
            Reset,
            Eval("(down 3)"),
            Eval("(down 4)"),
            Eval("(down 3)"),
        ],
    );
    assert_eq!(log[2].outcome, Outcome::Returned(Datum::Integer(0)));
    assert!(matches!(&log[3].outcome, Outcome::Failed(s) if s.contains("RecursionLimit")));
    assert_eq!(log[4].outcome, log[2].outcome);

    for (budget, stop, output) in [(6, AgendaEmpty, "17812782"), (5, ActionError, "178127")] {
        let mut config = EngineConfig::utf8();
        config.max_action_loop_iterations = budget;
        let log = baseline(
            config,
            &[
                Load(
                    "(defrule scopes => (loop-for-count (?i 1 2)
                (printout t ?i) (loop-for-count (?i 7 8) (printout t ?i)) (printout t ?i)))",
                ),
                Reset,
                Run(Unlimited),
                Run(Unlimited),
                Reset,
                Run(Unlimited),
            ],
        );
        for step in [&log[2], &log[5]] {
            assert_eq!(step.outcome, Outcome::Ran(1, stop));
            assert_eq!(step.output.get_output("t").unwrap(), output);
            assert_eq!(
                step.diagnostics
                    .iter()
                    .any(|s| s.contains("ActionIterationLimit")),
                budget == 5
            );
        }
        assert_eq!(log[3].outcome, Outcome::Ran(0, AgendaEmpty));
    }
}

#[cfg(feature = "serde")]
#[test]
fn restore_before_the_first_call_keeps_the_next_draw() {
    for &format in crate::SerializationFormat::ALL {
        let steps = [
            Load(INCREMENT),
            Reset,
            Eval("(seed 42)"),
            Step::Restore(format),
            Eval("(increment 41)"),
            Eval("(random)"),
            Reset,
            Eval("(increment 41)"),
        ];
        let log = compare(
            EngineConfig::utf8(),
            &steps,
            tree,
            double,
            &[0, 0, 0, 0, 1, 0, 0, 1],
        );
        assert_eq!(log[3].next_draw, 71_876_166);
        assert_eq!(
            log[5].outcome,
            Outcome::Returned(Datum::Integer(log[3].next_draw))
        );
    }
}

#[test]
fn a_suspended_halt_survives_continuation_until_a_fresh_run() {
    let steps = [
        Load(
            "(defrule pause (declare (salience 1)) => (printout t pause) (halt))
              (defrule finish => (printout t finish))",
        ),
        Reset,
        Run(Count(1)),
        Continue(Unlimited),
        Run(Unlimited),
    ];
    let log = baseline(EngineConfig::utf8(), &steps);
    assert_eq!(log[2].outcome, Outcome::Ran(1, LimitReached));
    assert!(log[2].halted);
    assert_eq!(log[3].outcome, Outcome::Ran(0, HaltRequested));
    assert_eq!(log[3].agenda, log[2].agenda);
    assert_eq!(log[3].output, log[2].output);
    assert_eq!(log[4].outcome, Outcome::Ran(1, AgendaEmpty));
    assert_eq!(log[4].output.get_output("t"), Some("pausefinish"));
}
