//! Two positive joins with the same number of choices and firings. With
//! separate requests, an offer has a single consumer. With one request,
//! choosing an offer invalidates every other choice for that request.

use std::fmt::Write as _;

use ferric_rules::core::{ConflictResolutionStrategy, Fact};
use ferric_rules::runtime::Engine;

#[derive(Clone, Copy, Debug)]
pub enum Requests {
    Separate,
    Shared,
}

impl Requests {
    pub fn source(self, n: usize) -> String {
        assert!(n > 0);
        let mut source = String::from(
            "(deftemplate offer (slot id))
             (deftemplate request (slot id))
             (deftemplate choice (slot request) (slot offer))
             (deffacts inputs\n",
        );
        for i in 0..n {
            writeln!(source, "  (offer (id {i}))").unwrap();
        }
        let count = match self {
            Self::Separate => n,
            Self::Shared => 1,
        };
        for i in 0..count {
            writeln!(source, "  (request (id {i}))").unwrap();
        }
        source.push_str(")\n(defrule choose\n  ?r <- (request (id ?i))\n");
        let offer = match self {
            Self::Separate => "?i",
            Self::Shared => "?j",
        };
        writeln!(
            source,
            "  (offer (id {offer}))\n  =>\n  (retract ?r)\n  (assert (choice (request ?i) (offer {offer})))"
        )
        .unwrap();
        if matches!(self, Self::Shared) {
            writeln!(
                source,
                "  (if (< (+ ?i 1) {n}) then (assert (request (id (+ ?i 1)))))"
            )
            .unwrap();
        }
        source.push_str(")\n");
        source
    }

    /// Check the exact choice sequence in public assertion order. In the
    /// shared case each new request has the original offers to choose from.
    pub fn check(self, engine: &Engine, n: usize, strategy: ConflictResolutionStrategy) {
        let pick = |i| match strategy {
            ConflictResolutionStrategy::Depth => n - 1 - i,
            ConflictResolutionStrategy::Breadth => i,
            _ => unreachable!("the request controls compare depth and breadth"),
        };
        let mut choices = 0;
        let mut offers = 0;
        for (_, fact) in engine.fact_listing() {
            let Fact::Template(fact) = fact else {
                continue;
            };
            let slot = |i: usize| usize::try_from(super::integer(&fact.slots[i])).unwrap();
            match engine.template_name_by_id(fact.template_id).unwrap() {
                "offer" => {
                    assert_eq!(slot(0), offers);
                    offers += 1;
                }
                "choice" => {
                    let expected = match self {
                        Self::Separate => (pick(choices), pick(choices)),
                        Self::Shared => (choices, pick(0)),
                    };
                    assert_eq!((slot(0), slot(1)), expected);
                    choices += 1;
                }
                other => panic!("unexpected fact {other}"),
            }
        }
        assert_eq!((offers, choices), (n, n));
        assert_eq!(engine.fact_count(), n * 2);
        assert!(engine.action_diagnostics().is_empty());
        assert!(engine.get_output("t").is_none());
    }
}
