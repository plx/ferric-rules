#[path = "query_bench/selectivity.rs"]
mod selectivity;
mod support;

use std::fmt::Write as FmtWrite;

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use ferric_rules::core::{Fact, Value};
use ferric_rules::runtime::{Engine, RunLimit};
use support::phases::{self, prepare, GROUP_QUERY};

/// Host-side template queries over the public fact inspection API. Each category
/// requires a full scan; the workload reports both a count and a value sum.
fn generate_query_source(n_items: usize, n_categories: usize) -> String {
    let mut source =
        String::from("(deftemplate item (slot category) (slot value))\n(deffacts items\n");
    for i in 0..n_items {
        writeln!(
            source,
            "(item (category cat{}) (value {i}))",
            i % n_categories
        )
        .unwrap();
    }
    source.push_str(")\n");
    source
}

fn query_summaries(engine: &Engine, n_categories: usize) -> Vec<(usize, i64)> {
    (0..n_categories)
        .map(|category| {
            let name = format!("cat{category}");
            engine
                .facts()
                .unwrap()
                .filter_map(|(id, fact)| {
                    let Fact::Template(fact) = fact else {
                        return None;
                    };
                    if engine.template_name_by_id(fact.template_id) != Some("item") {
                        return None;
                    }
                    let Value::Symbol(actual_category) =
                        engine.get_fact_slot_by_name(id, "category").unwrap()
                    else {
                        return None;
                    };
                    if engine.resolve_core_symbol(*actual_category) != Some(name.as_str()) {
                        return None;
                    }
                    let Value::Integer(value) = engine.get_fact_slot_by_name(id, "value").unwrap()
                    else {
                        return None;
                    };
                    Some(*value)
                })
                .fold((0, 0), |(count, sum), value| (count + 1, sum + value))
        })
        .collect()
}

fn validate_workload(engine: &mut Engine, n_items: usize, n_categories: usize) {
    support::verify_run(engine, 0);
    assert_eq!(support::template_ids(engine, "item").len(), n_items);
    let expected = (0..n_categories)
        .map(|category| {
            let values = (category..n_items).step_by(n_categories);
            (
                values.clone().count(),
                values.map(|i| i64::try_from(i).unwrap()).sum(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(query_summaries(engine, n_categories), expected);
}

fn bench_api_queries(c: &mut Criterion) {
    for (n_items, n_categories) in [(100, 10), (500, 20), (1_000, 50), (5_000, 100)] {
        let source = generate_query_source(n_items, n_categories);
        c.bench_function(&format!("api_query_load_{n_items}i_{n_categories}c"), |b| {
            validate_workload(&mut prepare(&source), n_items, n_categories);
            b.iter(|| query_summaries(&prepare(&source), n_categories));
        });
        let mut engine = prepare(&source);
        c.bench_function(&format!("api_query_scan_{n_items}i_{n_categories}c"), |b| {
            validate_workload(&mut engine, n_items, n_categories);
            b.iter(|| query_summaries(&engine, n_categories));
        });
    }
}

/// An RHS `do-for-all-facts` over the product of two templates whose
/// predicate rejects every tuple: the per-candidate cost of action queries.
fn bench_rhs_queries(c: &mut Criterion) {
    for n in [50, 100] {
        let source = support::queries::product(n);
        c.bench_function(&format!("rhs_query_product_{n}x{n}"), |b| {
            b.iter_batched(
                || prepare(&source),
                |mut engine| {
                    support::verify_run(&mut engine, 1);
                    engine
                },
                BatchSize::SmallInput,
            );
        });
    }
}

/// Fact queries that return a value, called from a deffunction: one that
/// selects 1% of 10,000 facts, one that rejects every pair of a product, and
/// one over facts with long multislots.
fn bench_expression_queries(c: &mut Criterion) {
    let items = phases::grouped_items(10_000);
    let wide = support::queries::wide_rows();
    for (name, source, count, expected, miss) in [
        ("10k", &items, 10_000, 100, "(query 100)"),
        ("wide_1k", &wide, 1_000, 7, "(query 0)"),
    ] {
        c.bench_function(&format!("expression_query_find_all_{name}_first"), |b| {
            phases::check_traversals(source, count, expected, miss);
            b.iter_batched_ref(
                || prepare(source),
                |engine| phases::traverse(engine, GROUP_QUERY),
                BatchSize::PerIteration,
            );
        });
        c.bench_function(&format!("expression_query_find_all_{name}_repeat"), |b| {
            phases::check_traversals(source, count, expected, miss);
            let mut engine = prepare(source);
            assert_eq!(phases::traverse(&mut engine, GROUP_QUERY), expected);
            b.iter(|| phases::traverse(&mut engine, GROUP_QUERY));
        });
    }

    for (name, source, expected) in support::queries::expressions(items, wide) {
        c.bench_function(&format!("expression_query_{name}"), |b| {
            let mut engine = prepare(&source);
            support::verify_run(&mut engine, 1);
            assert_eq!(support::ordered_integers(&engine, "answer"), [expected]);
            b.iter_batched(
                || prepare(&source),
                |mut engine| {
                    engine.run(RunLimit::Unlimited).unwrap();
                    engine
                },
                BatchSize::LargeInput,
            );
        });
    }
}

fn check_counted_rows(source: &str) {
    let mut engine = prepare(source);
    for _ in 0..2 {
        for n in [0, 100, 5_000, 10_000, 0] {
            assert_eq!(
                phases::traverse(&mut engine, &format!("(count-rows {n})")),
                n
            );
            let rows = engine.eval_str(&format!("(select-rows {n})")).unwrap();
            support::queries::check_rows(&rows, u64::try_from(n).unwrap());
        }
        support::verify_run(&mut engine, 0);
        assert_eq!(engine.fact_count(), 10_000);
        assert_eq!(engine.get_output("t").unwrap_or_default(), "");
        assert!(engine.action_diagnostics().is_empty());
        engine.reset().unwrap();
    }
}

fn bench_counted_rows(c: &mut Criterion) {
    const ALL: &str = "(count-rows 10000)";
    let source = support::queries::counted_rows();
    let mut group = c.benchmark_group("query_count_10k");
    group.bench_function("first_all", |b| {
        check_counted_rows(&source);
        b.iter_batched_ref(
            || prepare(&source),
            |engine| phases::traverse(engine, ALL),
            BatchSize::PerIteration,
        );
    });
    for (name, call) in [
        ("repeat_none", "(count-rows 0)"),
        ("repeat_sparse", "(count-rows 100)"),
        ("repeat_half", "(count-rows 5000)"),
        ("repeat_all", ALL),
        ("addresses_none", "(select-rows 0)"),
        ("addresses_all", "(select-rows 10000)"),
    ] {
        group.bench_function(name, |b| {
            check_counted_rows(&source);
            let mut engine = prepare(&source);
            engine.eval_str(call).unwrap();
            b.iter(|| engine.eval_str(call).unwrap());
        });
    }
    group.bench_function("cold_all", |b| {
        check_counted_rows(&source);
        b.iter(|| phases::traverse(&mut prepare(&source), ALL));
    });
    group.finish();
}

fn check_outer_product(source: &str) {
    let mut engine = prepare(source);
    for _ in 0..2 {
        for (call, qualifying) in [("(query 50)", 50_u64), ("(query 0)", 0), ("(query 50)", 50)] {
            let Value::Multifield(result) = engine.eval_str(call).unwrap() else {
                panic!("expected a flat result of fact addresses");
            };
            let expected =
                (0..qualifying).flat_map(|x| (0..100).flat_map(move |y| [2 * x + 1, 2 * y + 2]));
            assert!(result
                .iter()
                .map(|value| {
                    let Value::FactAddress(address) = value else {
                        panic!("expected a fact address")
                    };
                    address.public_index().unwrap()
                })
                .eq(expected));
        }
        support::verify_run(&mut engine, 0);
        assert_eq!(engine.fact_count(), 200);
        assert_eq!(engine.get_output("t").unwrap_or_default(), "");
        assert!(engine.action_diagnostics().is_empty());
        engine.reset().unwrap();
    }
}

fn bench_outer_product(c: &mut Criterion) {
    let source = support::queries::outer_product();
    let mut group = c.benchmark_group("query_outer_100x100");
    group.bench_function("first", |b| {
        check_outer_product(&source);
        b.iter_batched_ref(
            || prepare(&source),
            |engine| engine.eval_str("(query 50)").unwrap(),
            BatchSize::PerIteration,
        );
    });
    for (name, call) in [("repeat", "(query 50)"), ("reject_all", "(query 0)")] {
        group.bench_function(name, |b| {
            check_outer_product(&source);
            let mut engine = prepare(&source);
            engine.eval_str(call).unwrap();
            b.iter(|| engine.eval_str(call).unwrap());
        });
    }
    group.bench_function("cold", |b| {
        check_outer_product(&source);
        b.iter(|| prepare(&source).eval_str("(query 50)").unwrap());
    });
    group.finish();
}

fn check_equality_product(source: &str, n: usize, expected: i64) {
    let mut engine = prepare(source);
    for _ in 0..2 {
        for _ in 0..2 {
            assert_eq!(phases::traverse(&mut engine, GROUP_QUERY), expected);
        }
        support::verify_run(&mut engine, 0);
        assert_eq!(engine.fact_count(), 2 * n);
        assert_eq!(engine.get_output("t").unwrap_or_default(), "");
        assert!(engine.action_diagnostics().is_empty());
        engine.reset().unwrap();
    }
}

fn bench_equality_product(c: &mut Criterion) {
    let mut group = c.benchmark_group("query_equality");
    for (name, n, hit) in support::queries::equality_cases() {
        let source = support::queries::equality_product(n, hit);
        let expected = i64::from(hit.is_some());
        group.bench_function(&name, |b| {
            check_equality_product(&source, n, expected);
            // Every invocation includes any temporary index and its drop.
            let mut engine = prepare(&source);
            b.iter(|| phases::traverse(&mut engine, GROUP_QUERY));
        });
        if n == 100 && matches!(hit, None | Some((0, 0))) {
            group.bench_function(format!("cold_{name}"), |b| {
                check_equality_product(&source, n, expected);
                b.iter(|| phases::traverse(&mut prepare(&source), GROUP_QUERY));
            });
        }
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_api_queries,
    bench_rhs_queries,
    bench_expression_queries,
    bench_outer_product,
    bench_counted_rows,
    bench_equality_product,
    selectivity::bench
);
criterion_main!(benches);
