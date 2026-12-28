use std::fmt::Write as _;

use ferric_rules::core::ConflictResolutionStrategy;
use ferric_rules::runtime::Engine;

/// Simplified Manners seating benchmark.
///
/// The Manners benchmark assigns N guests to seats at a table subject to
/// the constraint that no two adjacent guests share the same hobby.  This
/// simplified version drives the classic greedy seat-assignment pattern:
///
/// 1. Seat one guest at position 1 (the "seed" rule).
/// 2. Repeatedly extend the seating by choosing any remaining guest whose
///    hobby differs from the guest in the last filled seat.
///
/// It exercises:
///
/// - `deftemplate` with multiple slots
/// - Template fact pattern matching with variable bindings
/// - `retract` + `assert` as the core modification mechanism
/// - Cross-pattern variable sharing (join on `?prev`, `?ph`)
/// - `test` CE for cross-variable inequality (`neq`)
/// - `not` over a template pattern with a variable-bound slot
/// - Multi-rule salience ordering
const HOBBIES: [&str; 4] = ["chess", "hiking", "cooking", "reading"];

pub fn check(engine: &Engine, n_guests: usize) {
    assert_eq!(super::template_ids(engine, "guest").len(), n_guests);
    let counts = super::template_ids(engine, "count");
    assert_eq!(counts.len(), 1);
    assert_eq!(
        super::integer(engine.get_fact_slot_by_name(counts[0], "value").unwrap()),
        i64::try_from(n_guests).unwrap()
    );
    let mut seating = std::collections::BTreeMap::new();
    let mut guests = std::collections::BTreeSet::new();
    for id in super::template_ids(engine, "seating") {
        let seat = super::integer(engine.get_fact_slot_by_name(id, "seat").unwrap());
        let guest = super::symbol(engine, engine.get_fact_slot_by_name(id, "guest").unwrap());
        let guest_index: usize = guest.strip_prefix('g').unwrap().parse().unwrap();
        assert!(guest_index < n_guests);
        assert!(guests.insert(guest_index), "guest was seated twice");
        assert!(
            seating.insert(seat, guest_index).is_none(),
            "seat was assigned twice"
        );
    }
    assert_eq!(
        seating.keys().copied().collect::<Vec<_>>(),
        (1..=i64::try_from(n_guests).unwrap()).collect::<Vec<_>>()
    );
    let guest_order = seating.values().copied().collect::<Vec<_>>();
    // In this input the next oldest (breadth) or newest remaining guest
    // always has a different hobby, so the entire sequence is determined.
    let breadth = engine.rete().agenda.strategy() == ConflictResolutionStrategy::Breadth;
    for (i, &guest) in guest_order.iter().enumerate() {
        assert_eq!(guest, if breadth { i } else { n_guests - 1 - i });
    }
    for pair in guest_order.windows(2) {
        assert_ne!(
            HOBBIES[pair[0] % HOBBIES.len()],
            HOBBIES[pair[1] % HOBBIES.len()]
        );
    }
}

pub fn generate_manners_source(n_guests: usize) -> String {
    let mut source = String::from(
        "\
(deftemplate guest (slot name) (slot hobby))
(deftemplate seating (slot seat) (slot guest))
(deftemplate count (slot value))

(deffacts guests\n",
    );

    for i in 0..n_guests {
        let hobby = HOBBIES[i % HOBBIES.len()];
        writeln!(source, "    (guest (name g{i}) (hobby {hobby}))").unwrap();
    }

    source.push_str(
        "    (count (value 0))
    (phase assign))

(defrule assign-first-seat
    (declare (salience 40))
    (phase assign)
    (guest (name ?n) (hobby ?h))
    ?c <- (count (value 0))
    =>
    (retract ?c)
    (assert (seating (seat 1) (guest ?n)))
    (assert (count (value 1))))

(defrule assign-next-seat
    (declare (salience 30))
    (phase assign)
    ?c <- (count (value ?v))
    (seating (seat ?v) (guest ?prev))
    (guest (name ?prev) (hobby ?ph))
    (guest (name ?next) (hobby ?nh))
    (test (neq ?nh ?ph))
    (not (seating (seat ?) (guest ?next)))
    =>
    (retract ?c)
    (assert (seating (seat (+ ?v 1)) (guest ?next)))
    (assert (count (value (+ ?v 1)))))
",
    );
    source
}
