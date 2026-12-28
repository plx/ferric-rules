mod support;

use criterion::{criterion_group, criterion_main, Criterion};
use ferric_rules::core::ConflictResolutionStrategy;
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
    use ConflictResolutionStrategy::{Breadth, Depth, Lex, Mea};

    let source = generate_manners_source(128);
    let mut group = c.benchmark_group("manners_128");
    group.sample_size(10);
    for (name, strategy) in [
        ("manners_128_guests", Depth),
        ("manners_128_guests_breadth", Breadth),
        ("manners_128_guests_lex", Lex),
        ("manners_128_guests_mea", Mea),
    ] {
        group.bench_function(name, |b| {
            let make_engine = || Engine::new(EngineConfig::utf8().with_strategy(strategy));
            let mut oracle = make_engine();
            oracle.load_str(&source).unwrap();
            support::verify_reset_run(&mut oracle, 128);
            assert_eq!(oracle.rete().agenda.strategy(), strategy);
            support::manners::check(&oracle, 128);
            assert!(oracle.action_diagnostics().is_empty());
            drop(oracle);
            b.iter(|| {
                let mut engine = make_engine();
                engine.load_str(&source).unwrap();
                engine.reset().unwrap();
                engine.run(RunLimit::Unlimited).unwrap()
            });
        });
    }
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

fn bench_requests(c: &mut Criterion) {
    use support::requests::Requests::{Separate, Shared};
    use ConflictResolutionStrategy::{Breadth, Depth};

    let mut group = c.benchmark_group("requests");
    for requests in [Separate, Shared] {
        for n in [32, 64, 128] {
            let source = requests.source(n);
            for strategy in [Depth, Breadth] {
                group.bench_function(format!("{requests:?}/{strategy:?}/{n}"), |b| {
                    let create = || Engine::new(EngineConfig::utf8().with_strategy(strategy));
                    let mut oracle = create();
                    oracle.load_str(&source).unwrap();
                    for _ in 0..2 {
                        support::verify_reset_run(&mut oracle, n);
                        requests.check(&oracle, n, strategy);
                    }
                    drop(oracle);
                    b.iter(|| {
                        let mut engine = create();
                        engine.load_str(&source).unwrap();
                        engine.reset().unwrap();
                        engine.run(RunLimit::Unlimited).unwrap()
                    });
                });
            }
        }
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_requests,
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
