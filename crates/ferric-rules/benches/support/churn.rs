use std::fmt::Write as _;

use ferric_rules::runtime::Engine;

pub fn check(engine: &Engine) {
    assert!(super::template_ids(engine, "item").is_empty());
    assert_eq!(super::template_symbols(engine, "phase", "name"), ["run"]);
    assert_eq!(engine.get_output("t"), Some("All items processed\n"));
}

/// Fact assert/retract churn benchmark.
///
/// Scales the number of facts asserted, modified, and retracted to detect
/// per-operation overhead that grows with working memory size.  Each
/// benchmark creates N items with `status=pending`, then:
///
/// 1. A process rule (salience 10) modifies each item to `done`.
/// 2. A cleanup rule (salience 5) retracts each `done` item.
/// 3. A finish rule (salience -10) fires when no items remain.
///
/// Total: 2N+1 rule firings.  Each `modify` is internally retract+assert,
/// so the Rete network processes ~3N operations.  If per-operation cost
/// grows with working memory size (O(N) instead of O(1)), total time
/// becomes O(N^2).
///
/// It exercises:
///
/// - `deftemplate` with `default` values
/// - `modify` at scale (N modifications)
/// - `retract` at scale (N retractions)
/// - `not` over a template pattern (finish condition)
/// - Working memory lifecycle: assert -> modify -> retract
pub fn generate_churn_source(n_items: usize) -> String {
    let mut source = String::from(
        "\
(deftemplate item (slot id) (slot status (default pending)))
(deftemplate phase (slot name))

(deffacts initial
    (phase (name run))\n",
    );

    for i in 0..n_items {
        writeln!(source, "    (item (id {i}) (status pending))").unwrap();
    }

    source.push_str(
        ")

(defrule process-item
    (declare (salience 10))
    (phase (name run))
    ?item <- (item (id ?id) (status pending))
    =>
    (modify ?item (status done)))

(defrule cleanup-item
    (declare (salience 5))
    (phase (name run))
    ?item <- (item (id ?id) (status done))
    =>
    (retract ?item))

(defrule all-done
    (declare (salience -10))
    (phase (name run))
    (not (item (id ?)))
    =>
    (printout t \"All items processed\" crlf))
",
    );
    source
}
