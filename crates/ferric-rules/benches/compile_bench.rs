mod support;

use std::fmt::Write as FmtWrite;

use criterion::{black_box, criterion_group, criterion_main, BatchSize, BenchmarkId, Criterion};
use ferric_rules::runtime::{Engine, EngineConfig};

fn validate_workload(source: &str, n_rules: usize, n_templates: usize) {
    let mut engine = support::verify_source(source, 0);
    for template in 0..n_templates {
        engine
            .load_str(&format!(
                "(assert (t{template} (s0 key) (s1 left) (s2 right)))"
            ))
            .unwrap();
    }
    support::verify_run(&mut engine, n_rules);
    for rule in 0..n_rules {
        let result = engine.find_facts(&format!("result-{rule}")).unwrap();
        assert_eq!(result.len(), 1);
        let ferric_rules::core::Fact::Ordered(fact) = result[0].1 else {
            unreachable!()
        };
        assert_eq!(
            fact.fields
                .iter()
                .map(|value| support::symbol(&engine, value))
                .collect::<Vec<_>>(),
            ["key", "left", "right"]
        );
    }
}

/// Compilation scaling benchmark: cold-start parse + Rete network construction
/// for large rule bases.
///
/// Measures `load_str` only (no reset/run). Rete sharing decisions involve
/// comparing existing alpha/beta nodes, which is potentially `O(existing_nodes)`
/// per new pattern if not indexed.
fn generate_compile_source(n_rules: usize, n_templates: usize) -> String {
    let mut source = String::new();

    // Generate T templates, each with 4 slots
    for t in 0..n_templates {
        writeln!(
            source,
            "(deftemplate t{t} (slot s0) (slot s1) (slot s2) (slot s3))"
        )
        .unwrap();
    }
    source.push('\n');

    // Generate R rules, each joining two consecutive templates on s0
    for r in 0..n_rules {
        let t1 = r % n_templates;
        let t2 = (r + 1) % n_templates;
        writeln!(
            source,
            "\
(defrule rule-{r}
    (t{t1} (s0 ?x) (s1 ?y))
    (t{t2} (s0 ?x) (s2 ?z))
    =>
    (assert (result-{r} ?x ?y ?z)))\n"
        )
        .unwrap();
    }
    source
}

fn bench_compile_10r_5t(c: &mut Criterion) {
    let source = generate_compile_source(10, 5);
    c.bench_function("compile_10r_5t", |b| {
        validate_workload(&source, 10, 5);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
        });
    });
}

fn bench_compile_50r_10t(c: &mut Criterion) {
    let source = generate_compile_source(50, 10);
    c.bench_function("compile_50r_10t", |b| {
        validate_workload(&source, 50, 10);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
        });
    });
}

fn bench_compile_100r_20t(c: &mut Criterion) {
    let source = generate_compile_source(100, 20);
    let mut group = c.benchmark_group("compile_100r_20t");
    group.sample_size(10);
    group.bench_function("compile_100r_20t", |b| {
        validate_workload(&source, 100, 20);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
        });
    });
    group.finish();
}

fn bench_compile_200r_30t(c: &mut Criterion) {
    let source = generate_compile_source(200, 30);
    let mut group = c.benchmark_group("compile_200r_30t");
    group.sample_size(10);
    group.bench_function("compile_200r_30t", |b| {
        validate_workload(&source, 200, 30);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
        });
    });
    group.finish();
}

fn bench_compile_500r_50t(c: &mut Criterion) {
    let source = generate_compile_source(500, 50);
    let mut group = c.benchmark_group("compile_500r_50t");
    group.sample_size(10);
    group.bench_function("compile_500r_50t", |b| {
        validate_workload(&source, 500, 50);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
        });
    });
    group.finish();
}

/// Per-rule work must not depend on the number of rules loaded before.
fn bench_compile_2000r_100t(c: &mut Criterion) {
    let source = generate_compile_source(2_000, 100);
    let mut group = c.benchmark_group("compile_2000r_100t");
    group.sample_size(10);
    group.bench_function("compile_2000r_100t", |b| {
        validate_workload(&source, 2_000, 100);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
        });
    });
    group.finish();
}

fn generate_existing_wmes(n_wmes: usize) -> String {
    let mut source = String::new();
    for index in 0..n_wmes {
        writeln!(source, "(assert (item {index} bucket-{}))", index % 10).unwrap();
    }
    source
}

fn generate_late_rules(n_rules: usize) -> String {
    let mut source = String::new();
    for index in 0..n_rules {
        writeln!(
            source,
            "(defrule late-{index} (item ?value bucket-{}) =>)",
            index % 10
        )
        .unwrap();
    }
    source
}

/// Online installation benchmark: compile rules after working memory is
/// populated. Setup is excluded so the measurement covers alpha-memory
/// backfill, beta-frontier initialization, and terminal activation only.
fn bench_online_rule_install(c: &mut Criterion) {
    let mut group = c.benchmark_group("online_rule_install");
    group.sample_size(10);

    for &(n_wmes, n_rules) in &[(100, 1), (100, 10), (1_000, 1), (1_000, 10)] {
        let fact_source = generate_existing_wmes(n_wmes);
        let rule_source = generate_late_rules(n_rules);
        group.bench_with_input(
            BenchmarkId::new(format!("{n_wmes}_wmes"), format!("{n_rules}_rules")),
            &(n_wmes, n_rules),
            |b, _| {
                let mut oracle = Engine::new(EngineConfig::utf8());
                oracle.load_str(&fact_source).unwrap();
                oracle.load_str(&rule_source).unwrap();
                support::verify_run(&mut oracle, n_wmes / 10 * n_rules);
                assert_eq!(oracle.find_facts("item").unwrap().len(), n_wmes);
                b.iter_batched(
                    || {
                        let mut engine = Engine::new(EngineConfig::utf8());
                        engine.load_str(&fact_source).expect("load existing WMEs");
                        engine
                    },
                    |mut engine| {
                        engine
                            .load_str(black_box(&rule_source))
                            .expect("install late rules");
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_compile_10r_5t,
    bench_compile_50r_10t,
    bench_compile_100r_20t,
    bench_compile_200r_30t,
    bench_compile_500r_50t,
    bench_compile_2000r_100t,
    bench_online_rule_install,
);
criterion_main!(benches);
