mod support;

use std::fmt::Write as FmtWrite;

use criterion::{criterion_group, criterion_main, Criterion};
use ferric_rules::runtime::{Engine, EngineConfig, RunLimit};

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
    let engine = support::verify_source(source, 1);
    let ids = support::template_ids(&engine, "result");
    assert_eq!(ids.len(), 1);
    assert_eq!(
        support::integer(engine.get_fact_slot_by_name(ids[0], "val").unwrap()),
        i64::try_from(n * (n + 1) / 2).unwrap()
    );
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

/// Loop-for-count in RHS: single rule fires once with tight loop.
fn generate_loop_source(n: usize) -> String {
    let mut source = String::new();
    writeln!(
        source,
        "\
(deftemplate result (slot val))
(deffacts init (trigger))

(defrule loop-test
    (trigger)
    =>
    (bind ?sum 0)
    (loop-for-count (?i 1 {n})
        (bind ?sum (+ ?sum ?i)))
    (assert (result (val ?sum))))"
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

    let source_1000 = generate_loop_source(1000);
    group.bench_function("eval_loop_1000", |b| {
        validate_sum(&source_1000, 1000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_1000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_10000 = generate_loop_source(10000);
    group.bench_function("eval_loop_10000", |b| {
        validate_sum(&source_10000, 10000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source_10000).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });

    let source_100000 = generate_loop_source(100_000);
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
    let mut members = String::new();
    for i in 1..=1000 {
        write!(members, " {i}").unwrap();
    }
    let cases = [
        (
            "unnamed_10000",
            "(loop-for-count 10000 (bind ?sum (+ ?sum 1)))".to_owned(),
            10000_i64,
        ),
        (
            "progn_1000",
            format!(
                "(progn$ (?item (create${members})) (bind ?sum (+ ?sum (* ?item ?item-index))))"
            ),
            1000 * 1001 * 2001 / 6,
        ),
        (
            "nested_100x100",
            "(loop-for-count (?i 1 100) (loop-for-count (?j 1 100) (bind ?sum (+ ?sum 1))))"
                .to_owned(),
            10000,
        ),
        (
            "conditional_10000",
            "(loop-for-count (?i 1 10000) (if (= (mod ?i 2) 0) then (bind ?sum (+ ?sum ?i))))"
                .to_owned(),
            5000 * 5001,
        ),
    ];
    let mut group = c.benchmark_group("eval_control_frames");
    for (name, body, expected) in cases {
        let source = format!(
            "(deftemplate result (slot val)) (deffacts seed (trigger))
            (defrule control (trigger) => (bind ?sum 0) {body} (assert (result (val ?sum))))"
        );
        group.bench_function(name, |b| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            support::verify_run(&mut engine, 1);
            let ids = support::template_ids(&engine, "result");
            assert_eq!(ids.len(), 1);
            assert_eq!(
                support::integer(engine.get_fact_slot_by_name(ids[0], "val").unwrap()),
                expected
            );
            b.iter(|| {
                engine.reset().unwrap();
                engine.run(RunLimit::Unlimited).unwrap()
            });
        });
    }
    group.finish();
}

/// How often each callable and effect workload runs its expression.
const CALLS: i64 = 1000;

struct CallableCase {
    name: &'static str,
    definitions: String,
    /// The call to time, with the loop variable `?i`.
    call: &'static str,
    /// The value of `call`.
    model: fn(i64) -> i64,
}

/// Small deffunctions called directly and through `funcall`, a long branch that
/// is never taken, a generic with 40 methods, and a chain of five methods.
fn callable_cases() -> [CallableCase; 5] {
    let increment = "(deffunction increment (?x) (+ ?x 1))".to_owned();
    let mut long_branch = "(deffunction absolute (?x) (if (< ?x 0) then".to_owned();
    for i in 0..50 {
        write!(long_branch, " (bind ?x (+ ?x (* 2 {i})))").unwrap();
    }
    long_branch.push_str(") ?x)");
    let kinds = [
        "INTEGER",
        "FLOAT",
        "SYMBOL",
        "STRING",
        "MULTIFIELD",
        "INSTANCE-NAME",
    ];
    let mut methods = String::new();
    for first in kinds {
        for second in kinds {
            writeln!(
                methods,
                "(defmethod twice ((?x {first}) (?y {second})) (create$ ?x ?y))"
            )
            .unwrap();
        }
    }
    for kind in ["STRING", "SYMBOL", "FLOAT", "INTEGER"] {
        writeln!(methods, "(defmethod twice ((?x {kind})) (+ ?x ?x))").unwrap();
    }
    let mut chain = "(defmethod chain ($?x) (nth$ 1 ?x))".to_owned();
    for parameter in ["?x", "(?x NUMBER)", "(?x INTEGER)", "(?x INTEGER (> ?x 0))"] {
        write!(
            chain,
            "(defmethod chain ({parameter}) (+ 1 (call-next-method)))"
        )
        .unwrap();
    }
    [
        CallableCase {
            name: "deffunction",
            definitions: increment.clone(),
            call: "(increment ?i)",
            model: |i| i + 1,
        },
        CallableCase {
            name: "deffunction_untaken_branch",
            definitions: long_branch,
            call: "(absolute ?i)",
            model: |i| i,
        },
        CallableCase {
            name: "funcall",
            definitions: increment,
            call: "(funcall increment ?i)",
            model: |i| i + 1,
        },
        CallableCase {
            name: "generic_40_methods",
            definitions: methods,
            call: "(twice ?i)",
            model: |i| 2 * i,
        },
        CallableCase {
            name: "call_next_method_5",
            definitions: chain,
            call: "(chain ?i)",
            model: |i| i + 4,
        },
    ]
}

fn bench_callables(c: &mut Criterion) {
    let mut group = c.benchmark_group("eval_callables");
    for case in callable_cases() {
        let source = format!(
            "(deftemplate result (slot val))
            {}
            (defrule total => (bind ?sum 0)
              (loop-for-count (?i 1 {CALLS}) (bind ?sum (+ ?sum {})))
              (assert (result (val ?sum))))",
            case.definitions, case.call
        );
        group.bench_function(case.name, |b| {
            let mut engine = support::verify_source(&source, 1);
            let ids = support::template_ids(&engine, "result");
            assert_eq!(ids.len(), 1);
            assert_eq!(
                support::integer(engine.get_fact_slot_by_name(ids[0], "val").unwrap()),
                (1..=CALLS).map(case.model).sum::<i64>()
            );
            b.iter(|| {
                engine.reset().unwrap();
                engine.run(RunLimit::Unlimited).unwrap()
            });
        });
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
    bench_effects,
);
criterion_main!(benches);
