//! Repeated equality queries over one unchanged or changing column.

use criterion::{BatchSize, Criterion};
use ferric_rules::core::Value;
use ferric_rules::runtime::{Engine, FactHandle};

use super::support::{
    phases::{prepare, traverse},
    queries::{selective_rows, COUNT_GROUP, GROUPS, GROUP_ADDRESSES},
    verify_run,
};

const N: usize = 10_000;

fn queries(engine: &mut Engine, calls: usize) -> i64 {
    (0..calls)
        .map(|i| traverse(engine, if i % 2 == 0 { COUNT_GROUP } else { "(query 0)" }))
        .sum()
}

fn append(engine: &mut Engine, matches: bool) -> FactHandle {
    engine
        .assert_template_slots("item", [("id", 10_000_i64), ("group", i64::from(matches))])
        .unwrap()
}

fn check(engine: &mut Engine, groups: usize, extra: Option<u64>) {
    let expected = (1..N)
        .step_by(groups)
        .map(|i| u64::try_from(i + 1).unwrap())
        .chain(extra);
    let count = i64::try_from(expected.clone().count()).unwrap();
    assert_eq!(traverse(engine, COUNT_GROUP), count);
    assert_eq!(traverse(engine, COUNT_GROUP), count);
    let Value::Multifield(fields) = engine.eval_str(GROUP_ADDRESSES).unwrap() else {
        panic!()
    };
    let actual = fields.iter().map(|v| {
        let Value::FactAddress(a) = v else { panic!() };
        a.public_index().unwrap()
    });
    assert!(actual.eq(expected));
    assert_eq!(traverse(engine, "(query 255)"), 0);
    assert_eq!(traverse(engine, COUNT_GROUP), count);
    verify_run(engine, 0);
    assert_eq!(engine.get_output("t").unwrap_or_default(), "");
    assert!(engine.action_diagnostics().is_empty());
}

fn verify(source: &str, groups: usize) {
    let mut engine = prepare(source);
    for _ in 0..2 {
        assert_eq!(engine.fact_count(), N);
        check(&mut engine, groups, None);
        assert_eq!(
            queries(&mut engine, 32),
            i64::try_from(32 * N / groups).unwrap()
        );
        let mut id = append(&mut engine, false);
        for (i, hit) in [true, false, true].into_iter().enumerate() {
            engine.retract(id).unwrap();
            id = append(&mut engine, hit);
            assert_eq!(engine.fact_count(), N + 1);
            check(
                &mut engine,
                groups,
                hit.then_some(u64::try_from(N + 2 + i).unwrap()),
            );
        }
        engine.reset().unwrap();
    }
}

pub(super) fn bench(c: &mut Criterion) {
    let mut group = c.benchmark_group("query_index");
    for groups in GROUPS {
        let source = selective_rows(N, groups);
        // Run the oracle once for this fixture when any case is selected.
        let checked = std::sync::Once::new();
        let validate = || checked.call_once(|| verify(&source, groups));
        for (name, prior) in [("first", 0), ("second", 1)] {
            group.bench_function(format!("{name}_{groups}"), |b| {
                validate();
                b.iter_batched_ref(
                    || {
                        let mut e = prepare(&source);
                        queries(&mut e, prior);
                        e
                    },
                    |e| traverse(e, COUNT_GROUP),
                    BatchSize::PerIteration,
                );
            });
        }
        for (name, call) in [
            ("repeat", COUNT_GROUP),
            ("addresses", GROUP_ADDRESSES),
            ("miss", "(query 255)"),
        ] {
            group.bench_function(format!("{name}_{groups}"), |b| {
                validate();
                let mut e = prepare(&source);
                queries(&mut e, 2);
                b.iter(|| e.eval_str(call).unwrap());
            });
        }
        for calls in [1, 4] {
            group.bench_function(format!("change_{calls}_{groups}"), |b| {
                validate();
                let mut e = prepare(&source);
                let mut id = append(&mut e, false);
                let mut hit = false;
                queries(&mut e, 2);
                b.iter(|| {
                    e.retract(id).unwrap();
                    hit = !hit;
                    id = append(&mut e, hit);
                    queries(&mut e, calls)
                });
            });
        }
        for calls in [2, 4, 16] {
            group.bench_function(format!("batch_{calls}_{groups}"), |b| {
                validate();
                b.iter_batched_ref(
                    || prepare(&source),
                    |e| queries(e, calls),
                    BatchSize::PerIteration,
                );
            });
        }
        for calls in [1, 8, 32] {
            group.bench_function(format!("cold_{calls}_{groups}"), |b| {
                validate();
                b.iter(|| queries(&mut prepare(&source), calls));
            });
        }
    }
    group.finish();
}
