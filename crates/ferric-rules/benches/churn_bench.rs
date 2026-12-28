mod support;

use criterion::{criterion_group, criterion_main, Criterion};
use ferric_rules::runtime::{Engine, EngineConfig, RunLimit};
use support::churn::generate_churn_source;

fn validate_workload(source: &str, n_items: usize) {
    let engine = support::verify_source(source, 2 * n_items + 1);
    support::churn::check(&engine);
}

fn bench_churn_100(c: &mut Criterion) {
    let source = generate_churn_source(100);
    c.bench_function("churn_100_facts", |b| {
        validate_workload(&source, 100);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_churn_250(c: &mut Criterion) {
    let source = generate_churn_source(250);
    c.bench_function("churn_250_facts", |b| {
        validate_workload(&source, 250);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_churn_500(c: &mut Criterion) {
    let source = generate_churn_source(500);
    c.bench_function("churn_500_facts", |b| {
        validate_workload(&source, 500);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_churn_1000(c: &mut Criterion) {
    let source = generate_churn_source(1000);
    c.bench_function("churn_1000_facts", |b| {
        validate_workload(&source, 1000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_churn_2000(c: &mut Criterion) {
    let source = generate_churn_source(2000);
    c.bench_function("churn_2000_facts", |b| {
        validate_workload(&source, 2000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_churn_5000(c: &mut Criterion) {
    let source = generate_churn_source(5000);
    c.bench_function("churn_5000_facts", |b| {
        validate_workload(&source, 5000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_churn_10000(c: &mut Criterion) {
    let source = generate_churn_source(10_000);
    let mut group = c.benchmark_group("churn_10000");
    group.sample_size(10);
    group.bench_function("churn_10000_facts", |b| {
        validate_workload(&source, 10_000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
    group.finish();
}

fn bench_churn_25000(c: &mut Criterion) {
    let source = generate_churn_source(25_000);
    let mut group = c.benchmark_group("churn_25000");
    group.sample_size(10);
    group.bench_function("churn_25000_facts", |b| {
        validate_workload(&source, 25_000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
    group.finish();
}

fn bench_churn_50000(c: &mut Criterion) {
    let source = generate_churn_source(50_000);
    let mut group = c.benchmark_group("churn_50000");
    group.sample_size(10);
    group.bench_function("churn_50000_facts", |b| {
        validate_workload(&source, 50_000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
    group.finish();
}

fn bench_churn_100000(c: &mut Criterion) {
    let source = generate_churn_source(100_000);
    let mut group = c.benchmark_group("churn_100000");
    group.sample_size(10);
    group.bench_function("churn_100000_facts", |b| {
        validate_workload(&source, 100_000);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
    group.finish();
}

fn bench_churn_100_run_only(c: &mut Criterion) {
    let source = generate_churn_source(100);
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(&source).unwrap();
    c.bench_function("churn_100_facts_run_only", |b| {
        validate_workload(&source, 100);
        b.iter(|| {
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

criterion_group!(
    benches,
    bench_churn_100,
    bench_churn_250,
    bench_churn_500,
    bench_churn_1000,
    bench_churn_2000,
    bench_churn_5000,
    bench_churn_10000,
    bench_churn_25000,
    bench_churn_50000,
    bench_churn_100000,
    bench_churn_100_run_only,
);
criterion_main!(benches);
