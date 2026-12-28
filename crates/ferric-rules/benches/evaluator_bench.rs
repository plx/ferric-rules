mod support;

use std::fmt::Write as FmtWrite;

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use ferric_rules::runtime::{Engine, EngineConfig, RunLimit};
use support::callables::{callable_cases, CALLS};

fn validate_arithmetic(source: &str, limit: usize) {
    let mut value = 0_i64;
    let mut firings = 0;
    while value < i64::try_from(limit).unwrap() {
        value = value * 2 + (value - value / 3) + 1;
        firings += 1;
    }
    let engine = support::verify_source(source, firings);
    let ids = support::template_ids(&engine, "counter");
    assert_eq!(ids.len(), 1);
    assert_eq!(
        support::integer(engine.get_fact_slot_by_name(ids[0], "val").unwrap()),
        value
    );
}

fn validate_sum(source: &str, n: usize) {
    let n = i64::try_from(n).unwrap();
    checked_sum(source, n * (n + 1) / 2);
}

/// Check both the first execution and reuse of the same loaded rule.
fn checked_sum(source: &str, expected: i64) -> Engine {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(source).unwrap();
    for _ in 0..2 {
        engine.reset().unwrap();
        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 1);
        assert_eq!(
            result.halt_reason,
            ferric_rules::runtime::HaltReason::AgendaEmpty
        );
        assert!(engine.action_diagnostics().is_empty());
        assert_eq!(engine.get_output("t").unwrap_or_default(), "");
        assert_eq!(engine.agenda_len(), 0);
        let ids = support::template_ids(&engine, "result");
        assert_eq!(ids.len(), 1);
        assert_eq!(
            support::integer(engine.get_fact_slot_by_name(ids[0], "val").unwrap()),
            expected
        );
        support::verify_run(&mut engine, 0);
    }
    engine
}

fn cold_run(source: &str) -> ferric_rules::runtime::RunResult {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(source).unwrap();
    engine.reset().unwrap();
    engine.run(RunLimit::Unlimited).unwrap()
}

fn validate_string(source: &str, n: usize) {
    let engine = support::verify_source(source, n);
    let ids = support::template_ids(&engine, "fragment");
    assert_eq!(ids.len(), n);
    let mut seen = std::collections::BTreeSet::new();
    for id in ids {
        let key = usize::try_from(support::integer(
            engine.get_fact_slot_by_name(id, "id").unwrap(),
        ))
        .unwrap();
        assert!(key < n);
        assert!(seen.insert(key));
        let word = WORDS[key % WORDS.len()];
        let ferric_rules::core::Value::String(text) =
            engine.get_fact_slot_by_name(id, "text").unwrap()
        else {
            panic!("fragment text must be a string")
        };
        assert_eq!(text.as_str(), format!("{word}-{}", &word[..3]));
    }
}

fn validate_test_ce(source: &str, n: usize) {
    let expected = (1..n)
        .filter(|i| i % 2 == 0)
        .map(|i| i64::try_from(i).unwrap())
        .collect::<Vec<_>>();
    let engine = support::verify_source(source, expected.len());
    assert_eq!(support::ordered_integers(&engine, "accepted"), expected);
}

const WORDS: [&str; 8] = [
    "hello", "world", "bench", "clips", "rules", "test", "data", "fast",
];

/// Expression evaluator throughput benchmark.
///
/// Exercises the evaluator under varying complexity: arithmetic, user-defined
/// function dispatch, loop constructs, and string operations. Every `test` CE
/// and every RHS argument passes through the evaluator; the dispatch chain
/// (builtins → `FunctionEnv` → `GenericRegistry` → error) adds per-call overhead.
/// Arithmetic RHS: a geometrically increasing counter fires until reaching N.
/// N is a stopping threshold, not a count of activations.
fn generate_arithmetic_source(n: usize) -> String {
    let mut source = String::new();
    writeln!(
        source,
        "\
(deftemplate counter (slot val))
(deffacts init (counter (val 0)))

(defrule compute
    ?f <- (counter (val ?v))
    (test (< ?v {n}))
    =>
    (modify ?f (val (+ (* ?v 2) (- ?v (div ?v 3)) 1))))"
    )
    .unwrap();
    source
}

/// Deffunction dispatch: iterative sum with a supported global accumulator.
/// Local bind inside deffunctions is not currently supported; old timings that
/// stopped at that evaluation error are not comparable.
fn generate_deffunction_source(n: usize) -> String {
    let mut source = String::new();
    writeln!(
        source,
        "\
(defglobal ?*sum* = 0)
(deffunction compute-sum (?n)
    (bind ?*sum* 0)
    (loop-for-count (?i 1 ?n)
        (bind ?*sum* (+ ?*sum* ?i)))
    ?*sum*)

(deftemplate input (slot n))
(deftemplate result (slot val))
(deffacts inputs (input (n {n})))

(defrule call-sum
    (input (n ?n))
    =>
    (assert (result (val (compute-sum ?n)))))"
    )
    .unwrap();
    source
}

/// String operations at scale: rules concatenate string fragments.
fn generate_string_source(n: usize) -> String {
    let mut source = String::from(
        "\
(deftemplate word (slot id) (slot text))
(deftemplate fragment (slot id) (slot text))

(deffacts words\n",
    );

    for i in 0..n {
        let word = WORDS[i % WORDS.len()];
        writeln!(source, "    (word (id {i}) (text \"{word}\"))").unwrap();
    }

    source.push_str(
        ")

(defrule concat-words
    (word (id ?id) (text ?t))
    (not (fragment (id ?id)))
    =>
    (assert (fragment (id ?id) (text (str-cat ?t \"-\" (sub-string 1 3 ?t))))))
",
    );
    source
}

/// Match-time `test` CE throughput with an even split of accepted and rejected
/// partial matches.
fn generate_test_ce_source(n: usize) -> String {
    let mut source = String::from(
        "\
(deffacts candidates\n",
    );
    for value in 0..n {
        writeln!(source, "    (candidate {value})").unwrap();
    }
    source.push_str(
        ")

(defrule accept-even-positive
    (candidate ?value)
    (test (and (> ?value 0) (= (mod ?value 2) 0)))
    =>
    (assert (accepted ?value)))
",
    );
    source
}

fn bench_evaluator_arithmetic(c: &mut Criterion) {
    let mut group = c.benchmark_group("eval_arithmetic");

    let source_100 = generate_arithmetic_source(100);
    group.bench_function("eval_arith_100", |b| {
        validate_arithmetic(&source_100, 100);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_100).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_500 = generate_arithmetic_source(500);
    group.bench_function("eval_arith_500", |b| {
        validate_arithmetic(&source_500, 500);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_500).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_1000 = generate_arithmetic_source(1000);
    group.sample_size(10);
    group.bench_function("eval_arith_1000", |b| {
        validate_arithmetic(&source_1000, 1000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_1000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_5000 = generate_arithmetic_source(5000);
    group.bench_function("eval_arith_5000", |b| {
        validate_arithmetic(&source_5000, 5000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_5000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    group.finish();
}

fn bench_evaluator_deffunction(c: &mut Criterion) {
    let mut group = c.benchmark_group("eval_deffunction");

    let source_100 = generate_deffunction_source(100);
    group.bench_function("eval_defun_global_sum_100", |b| {
        validate_sum(&source_100, 100);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_100).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_1000 = generate_deffunction_source(1000);
    group.bench_function("eval_defun_global_sum_1000", |b| {
        validate_sum(&source_1000, 1000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_1000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_10000 = generate_deffunction_source(10000);
    group.sample_size(10);
    group.bench_function("eval_defun_global_sum_10000", |b| {
        validate_sum(&source_10000, 10000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_10000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    group.finish();
}

fn bench_evaluator_loop(c: &mut Criterion) {
    let mut group = c.benchmark_group("eval_loop");

    let source_1000 = support::loops::counted(1000);
    group.bench_function("eval_loop_1000", |b| {
        validate_sum(&source_1000, 1000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_1000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_10000 = support::loops::counted(10000);
    group.bench_function("eval_loop_10000", |b| {
        validate_sum(&source_10000, 10000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_10000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_100000 = support::loops::counted(100_000);
    group.sample_size(10);
    group.bench_function("eval_loop_100000", |b| {
        validate_sum(&source_100000, 100_000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_100000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    group.bench_function("reset_run_100000", |b| {
        let mut engine = checked_sum(&source_100000, 5_000_050_000);
        b.iter(|| {
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    group.finish();
}

fn bench_evaluator_string(c: &mut Criterion) {
    let mut group = c.benchmark_group("eval_string");

    let source_100 = generate_string_source(100);
    group.bench_function("eval_string_100", |b| {
        validate_string(&source_100, 100);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_100).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_500 = generate_string_source(500);
    group.bench_function("eval_string_500", |b| {
        validate_string(&source_500, 500);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_500).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_1000 = generate_string_source(1000);
    group.sample_size(10);
    group.bench_function("eval_string_1000", |b| {
        validate_string(&source_1000, 1000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_1000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    group.finish();
}

fn bench_test_ce_matching(c: &mut Criterion) {
    let mut group = c.benchmark_group("test_ce_matching");

    let source_100 = generate_test_ce_source(100);
    group.bench_function("test_ce_100", |b| {
        validate_test_ce(&source_100, 100);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_100).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_1000 = generate_test_ce_source(1000);
    group.sample_size(10);
    group.bench_function("test_ce_1000", |b| {
        validate_test_ce(&source_1000, 1000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_1000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    group.finish();
}

fn bench_control_frames(c: &mut Criterion) {
    let mut group = c.benchmark_group("eval_control_frames");
    for (name, source, expected) in support::loops::controls() {
        if matches!(name, "nested_100x100" | "conditional_10000") {
            group.bench_function(format!("cold/{name}"), |b| {
                checked_sum(&source, expected);
                b.iter(|| cold_run(&source));
            });
        }
        group.bench_function(name, |b| {
            let mut engine = checked_sum(&source, expected);
            b.iter(|| {
                engine.reset().unwrap();
                engine.run(RunLimit::Unlimited).unwrap()
            });
        });
    }
    group.finish();
}

fn bench_callables(c: &mut Criterion) {
    let mut group = c.benchmark_group("eval_callables");
    for case in callable_cases() {
        // First call in a freshly loaded and reset engine. Include lazy
        // translation and parameter setup, exclude load, reset and drop.
        let first = case.source(1);
        group.bench_function(format!("first/{}", case.name), |b| {
            let mut engine = support::verify_source(&first, 1);
            case.check(&engine, 1);
            support::verify_reset_run(&mut engine, 1);
            case.check(&engine, 1);
            b.iter_batched_ref(
                || support::phases::prepare(&first),
                |engine| engine.run(RunLimit::Unlimited).unwrap(),
                BatchSize::PerIteration,
            );
        });
        let source = case.source(CALLS);
        if case.is_deffunction() {
            // Same one-call window as first/, with lazy preparation already
            // done. Exclude both the preceding execution and its reset.
            group.bench_function(format!("warm_one/{}", case.name), |b| {
                let mut engine = support::verify_source(&first, 1);
                case.check(&engine, 1);
                support::verify_reset_run(&mut engine, 1);
                case.check(&engine, 1);
                b.iter_batched_ref(
                    || {
                        let mut engine = support::phases::completed(&first);
                        engine.reset().unwrap();
                        engine
                    },
                    |engine| engine.run(RunLimit::Unlimited).unwrap(),
                    BatchSize::PerIteration,
                );
            });
            for (label, program, calls) in [("cold_one", &first, 1), ("cold", &source, CALLS)] {
                group.bench_function(format!("{label}/{}", case.name), |b| {
                    let mut engine = support::verify_source(program, 1);
                    case.check(&engine, calls);
                    support::verify_reset_run(&mut engine, 1);
                    case.check(&engine, calls);
                    b.iter(|| cold_run(program));
                });
            }
        }
        group.bench_function(format!("load/{}", case.name), |b| {
            case.check(&support::verify_source(&source, 1), CALLS);
            b.iter_batched_ref(
                || Engine::new(EngineConfig::utf8()),
                |engine| engine.load_str(&source).unwrap(),
                BatchSize::PerIteration,
            );
        });
        group.bench_function(case.name, |b| {
            let mut engine = support::verify_source(&source, 1);
            case.check(&engine, CALLS);
            support::verify_reset_run(&mut engine, 1);
            case.check(&engine, CALLS);
            b.iter(|| {
                engine.reset().unwrap();
                engine.run(RunLimit::Unlimited).unwrap()
            });
        });
    }
    group.finish();
}

/// Vary the number of calls on the first firing without including load,
/// reset or drop. Use full cold cycles too, including short counted loops.
fn bench_expression_sweep(c: &mut Criterion) {
    let mut group = c.benchmark_group("eval_sweep");
    for case in callable_cases() {
        if !case.is_deffunction() || case.name == "deffunction_mixed" {
            continue;
        }
        for calls in [2, 8, 32, 128, 512, CALLS] {
            let source = case.source(calls);
            let check = || {
                let mut engine = support::verify_source(&source, 1);
                case.check(&engine, calls);
                support::verify_reset_run(&mut engine, 1);
                case.check(&engine, calls);
            };
            group.bench_function(format!("first/{}/{calls}", case.name), |b| {
                check();
                b.iter_batched_ref(
                    || support::phases::prepare(&source),
                    |engine| engine.run(RunLimit::Unlimited).unwrap(),
                    BatchSize::PerIteration,
                );
            });
            if matches!(calls, 8 | 128) {
                group.bench_function(format!("cold/{}/{calls}", case.name), |b| {
                    check();
                    b.iter(|| cold_run(&source));
                });
            }
        }
    }
    for n in [1, 8, 32, 128, 512] {
        let source = support::loops::counted(n);
        group.bench_function(format!("cold/counted_{n}"), |b| {
            validate_sum(&source, n);
            b.iter(|| cold_run(&source));
        });
    }
    let named = [
        ("counted_1", support::loops::counted(1), 1),
        (
            "counted_100000",
            support::loops::counted(100_000),
            5_000_050_000,
        ),
    ];
    for (name, source, sum) in named.into_iter().chain(support::loops::controls()) {
        if name == "progn_1000" {
            continue;
        }
        for phase in ["first", "warm"] {
            group.bench_function(format!("{phase}/{name}"), |b| {
                checked_sum(&source, sum);
                b.iter_batched_ref(
                    || {
                        let mut engine = support::phases::prepare(&source);
                        if phase == "warm" {
                            engine.run(RunLimit::Unlimited).unwrap();
                            engine.reset().unwrap();
                        }
                        engine
                    },
                    |engine| engine.run(RunLimit::Unlimited).unwrap(),
                    BatchSize::PerIteration,
                );
            });
        }
    }
    group.finish();
}

/// `modify`, and `retract` with `assert`, whose slot values are expressions, in a
/// rule's actions and in a deffunction.
fn bench_effects(c: &mut Criterion) {
    let template = "(deftemplate item (slot id) (slot next) (slot half))
        (deffacts items (item (id 0)))";
    let value =
        "(next (+ ?i 1)) (half (if (= (mod ?i 2) 0) then (div ?i 2) else (div (- ?i 1) 2)))";
    let mut group = c.benchmark_group("eval_effects");
    for (name, action, functions) in [
        (
            "rule_modify",
            format!("(bind ?f (modify ?f (id ?i) {value}))"),
            String::new(),
        ),
        (
            "rule_assert_retract",
            format!("(retract ?f) (bind ?f (assert (item (id ?i) {value})))"),
            String::new(),
        ),
        (
            "deffunction_modify",
            "(bind ?f (update ?f ?i))".to_owned(),
            format!("(deffunction update (?f ?i) (modify ?f (id ?i) {value}))"),
        ),
    ] {
        let source = format!(
            "{template} {functions}
            (defrule update ?f <- (item (id 0)) =>
              (loop-for-count (?i 1 {CALLS}) {action}))"
        );
        group.bench_function(name, |b| {
            let mut engine = support::verify_source(&source, 1);
            let ids = support::template_ids(&engine, "item");
            assert_eq!(ids.len(), 1);
            for (slot, expected) in [("id", CALLS), ("next", CALLS + 1), ("half", CALLS / 2)] {
                let value = engine.get_fact_slot_by_name(ids[0], slot).unwrap();
                assert_eq!(support::integer(value), expected, "{slot}");
            }
            b.iter(|| {
                engine.reset().unwrap();
                engine.run(RunLimit::Unlimited).unwrap()
            });
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_evaluator_arithmetic,
    bench_evaluator_deffunction,
    bench_evaluator_loop,
    bench_evaluator_string,
    bench_test_ce_matching,
    bench_control_frames,
    bench_callables,
    bench_expression_sweep,
    bench_effects,
);
criterion_main!(benches);
