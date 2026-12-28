mod support;

use criterion::{criterion_group, criterion_main, Criterion};
use ferric_rules::runtime::{Engine, EngineConfig, RunLimit};
use support::manners::generate_manners_source;

fn validate_workload(source: &str, n_guests: usize) {
    let engine = support::verify_source(source, n_guests);
    support::manners::check(&engine, n_guests);
}

fn bench_manners_8(c: &mut Criterion) {
    let source = generate_manners_source(8);
    c.bench_function("manners_8_guests", |b| {
        validate_workload(&source, 8);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_manners_16(c: &mut Criterion) {
    let source = generate_manners_source(16);
    c.bench_function("manners_16_guests", |b| {
        validate_workload(&source, 16);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_manners_32(c: &mut Criterion) {
    let source = generate_manners_source(32);
    c.bench_function("manners_32_guests", |b| {
        validate_workload(&source, 32);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_manners_48(c: &mut Criterion) {
    let source = generate_manners_source(48);
    c.bench_function("manners_48_guests", |b| {
        validate_workload(&source, 48);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

fn bench_manners_64(c: &mut Criterion) {
    let source = generate_manners_source(64);
    let mut group = c.benchmark_group("manners_64");
    group.sample_size(10);
    group.bench_function("manners_64_guests", |b| {
        validate_workload(&source, 64);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
    group.finish();
}

fn bench_manners_96(c: &mut Criterion) {
    let source = generate_manners_source(96);
    let mut group = c.benchmark_group("manners_96");
    group.sample_size(10);
    group.bench_function("manners_96_guests", |b| {
        validate_workload(&source, 96);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
    group.finish();
}

fn bench_manners_128(c: &mut Criterion) {
    let source = generate_manners_source(128);
    let mut group = c.benchmark_group("manners_128");
    group.sample_size(10);
    group.bench_function("manners_128_guests", |b| {
        validate_workload(&source, 128);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
    group.finish();
}

fn bench_manners_256(c: &mut Criterion) {
    let source = generate_manners_source(256);
    let mut group = c.benchmark_group("manners_256");
    group.sample_size(10);
    group.bench_function("manners_256_guests", |b| {
        validate_workload(&source, 256);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
    group.finish();
}

fn bench_manners_512(c: &mut Criterion) {
    let source = generate_manners_source(512);
    let mut group = c.benchmark_group("manners_512");
    group.sample_size(10);
    group.bench_function("manners_512_guests", |b| {
        validate_workload(&source, 512);
        b.iter(|| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&source).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
    group.finish();
}

fn bench_manners_8_run_only(c: &mut Criterion) {
    let source = generate_manners_source(8);
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(&source).unwrap();
    c.bench_function("manners_8_guests_run_only", |b| {
        validate_workload(&source, 8);
        b.iter(|| {
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap()
        });
    });
}

criterion_group!(
    benches,
    bench_manners_8,
    bench_manners_16,
    bench_manners_32,
    bench_manners_48,
    bench_manners_64,
    bench_manners_96,
    bench_manners_128,
    bench_manners_256,
    bench_manners_512,
    bench_manners_8_run_only,
);
criterion_main!(benches);
