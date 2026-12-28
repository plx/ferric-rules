//! Shared sources for timed and untimed counted loop measurements.
use std::fmt::Write as _;

/// Loop-for-count in RHS: single rule fires once with tight loop.
pub fn counted(n: usize) -> String {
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

pub fn controls() -> [(&'static str, String, i64); 4] {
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
    cases.map(|(name, body, expected)| {
        let source = format!(
            "(deftemplate result (slot val)) (deffacts seed (trigger))
            (defrule control (trigger) => (bind ?sum 0) {body} (assert (result (val ?sum))))"
        );
        (name, source, expected)
    })
}
