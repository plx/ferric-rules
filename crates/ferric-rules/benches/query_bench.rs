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
        let mut source =
            String::from("(deftemplate p (slot v))\n(deftemplate q (slot v))\n(deffacts seed\n");
        for i in 0..n {
            writeln!(source, "(p (v {i})) (q (v {i}))").unwrap();
        }
        source.push_str(
            ")\n(defrule scan => (do-for-all-facts ((?x p) (?y q)) FALSE (printout t never crlf)))\n",
        );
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
    c.bench_function("expression_query_find_all_10k_first", |b| {
        phases::check_traversals(&items);
        b.iter_batched_ref(
            || prepare(&items),
            |engine| phases::traverse(engine, GROUP_QUERY),
            BatchSize::PerIteration,
        );
    });
    c.bench_function("expression_query_find_all_10k_repeat", |b| {
        phases::check_traversals(&items);
        let mut engine = prepare(&items);
        assert_eq!(phases::traverse(&mut engine, GROUP_QUERY), 100);
        b.iter(|| phases::traverse(&mut engine, GROUP_QUERY));
    });

    let mut pairs =
        String::from("(deftemplate p (slot v))\n(deftemplate q (slot v))\n(deffacts seed\n");
    for i in 0..100 {
        writeln!(pairs, "(p (v {i})) (q (v {}))", i + 100).unwrap();
    }
    let mut wide = String::from("(deftemplate row (slot id) (multislot fields))\n(deffacts seed\n");
    for i in 0..1_000 {
        write!(wide, "(row (id {i}) (fields").unwrap();
        for field in 0..100 {
            write!(wide, " {field}").unwrap();
        }
        wide.push_str("))\n");
    }
    pairs.push_str(
        ")\n(deffunction query (?n) (if (any-factp ((?x p) (?y q)) (= ?x:v ?y:v)) then 1 else 0))",
    );
    wide.push_str(")\n(deffunction query (?n) (length$ (find-all-facts ((?f row)) (< ?f:id ?n))))");
    for (name, mut source, expected) in [
        ("find_all_10k", items, 100),
        ("any_product_100x100", pairs, 0),
        ("find_all_wide_1k", wide, 7),
    ] {
        source.push_str("\n(defrule ask => (assert (answer (query 7))))");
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

criterion_group!(
    benches,
    bench_api_queries,
    bench_rhs_queries,
    bench_expression_queries
);
criterion_main!(benches);
