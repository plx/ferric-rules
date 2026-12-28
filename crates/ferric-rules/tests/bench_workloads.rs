//! Exercise the benchmark oracles independently of Criterion's timing loops.

#[path = "../benches/support/mod.rs"]
mod support;

#[path = "bench_workloads/siblings.rs"]
mod siblings;

use support::phases;

#[test]
fn consume_twice_in_depth_order() {
    phases::check_lifecycle(&phases::consume_source(4), 4);
}

#[test]
#[should_panic(expected = "missing input")]
fn omitted_item_invalidates_the_sample() {
    phases::check_lifecycle(&phases::consume_source(3), 4);
}

#[test]
#[should_panic(expected = "unconsumed activations")]
fn skipped_run_invalidates_the_sample() {
    let engine = phases::prepare(&phases::consume_source(4));
    phases::check_consumed(&engine, 4);
}

#[test]
#[should_panic(expected = "wrong result order")]
fn same_values_in_a_different_order_invalidate_the_sample() {
    let source = phases::consume_source(3).replace("(item 0)\n(item 1)", "(item 1)\n(item 0)");
    phases::check_lifecycle(&source, 3);
}

#[test]
#[should_panic(expected = "stale count")]
fn query_that_keeps_returning_the_previous_count_is_rejected() {
    let source = phases::grouped_items(10_000).replace("?f:group ?n", "?f:group 7");
    phases::check_traversals(&source, 10_000, 100, "(query 100)");
}

#[test]
#[should_panic(expected = "stale count")]
fn wide_query_must_respond_to_a_changed_threshold() {
    let source = support::queries::wide_rows().replace("?f:id ?n", "?f:id 7");
    phases::check_traversals(&source, 1_000, 7, "(query 0)");
}
