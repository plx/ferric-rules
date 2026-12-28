//! What a host can observe between choices. Derive order from the
//! workload, independently of token layout and the engine's comparator.

use std::collections::HashSet;
use std::num::NonZeroUsize;

use ferric_rules::core::ConflictResolutionStrategy::{Breadth, Depth};
use ferric_rules::core::{ActivationId, TokenId};
use ferric_rules::runtime::{
    Engine, EngineConfig, EngineError, HaltReason, RunLimit, SerializationFormat,
};

use super::support::{self, manners, phases, requests::Requests};

#[test]
fn every_remaining_guest_is_visible_in_order_before_each_choice() {
    const N: u64 = 16;
    for strategy in [Depth, Breadth] {
        let n = usize::try_from(N).unwrap();
        let mut engine = Engine::new(EngineConfig::utf8().with_strategy(strategy));
        engine
            .load_str(&manners::generate_manners_source(n))
            .unwrap();
        let phase = N + 2;
        let guest = |i| if strategy == Depth { N - i } else { i + 1 };
        for _ in 0..2 {
            engine.reset().unwrap();
            for placed in 0..N {
                // Guest indices are one-based. After the first firing
                // each seat is followed immediately by the new count.
                let expected = (placed..N).map(guest).filter_map(|candidate| {
                    if placed == 0 {
                        return Some((
                            "assign-first-seat",
                            vec![Some(phase), Some(candidate), Some(N + 1)],
                        ));
                    }
                    let previous = guest(placed - 1);
                    let count = phase + 2 * placed;
                    (previous % 4 != candidate % 4).then(|| {
                        (
                            "assign-next-seat",
                            vec![
                                Some(phase),
                                Some(count),
                                Some(count - 1),
                                Some(previous),
                                Some(candidate),
                                None,
                            ],
                        )
                    })
                });
                let entries = engine.agenda_entries();
                assert!(entries
                    .iter()
                    .map(|a| (a.rule_name.as_str(), a.basis.clone()))
                    .eq(expected));
                let first = engine.rete().agenda.iter_ordered().next().unwrap().token;
                let fired = engine.step().unwrap().unwrap();
                assert_eq!(fired.token_id, first);
                assert!(engine.action_diagnostics().is_empty());
            }
            assert!(engine.step().unwrap().is_none());
            manners::check(&engine, n);
        }
    }
}

// Include the real token identities. Reordering cannot stand in for
// withdrawing and recreating surviving activations.
fn lineage(engine: &Engine) -> Vec<(ActivationId, TokenId, TokenId)> {
    let network = engine.rete();
    network.validate_consistency().unwrap();
    network
        .agenda
        .iter_ordered()
        .map(|a| {
            let parent = network.token_store.get(a.token).unwrap().parent.unwrap();
            (a.id, a.token, parent)
        })
        .collect()
}

#[test]
fn withdrawing_one_offer_preserves_the_others_across_reorder_and_restore() {
    const N: usize = 8;
    for requests in [Requests::Separate, Requests::Shared] {
        for &format in SerializationFormat::ALL {
            let mut engine = phases::prepare(&requests.source(N));
            let mut original = lineage(&engine);
            assert_eq!(original.len(), N);
            assert_eq!(
                original.iter().map(|a| a.1).collect::<HashSet<_>>().len(),
                N
            );
            let shared = matches!(requests, Requests::Shared);
            let parents = original.iter().map(|a| a.2).collect::<HashSet<_>>();
            assert_eq!(parents.len(), if shared { 1 } else { N });
            let offer = support::template_ids(&engine, "offer")
                .into_iter()
                .find(|id| support::integer(engine.get_fact_slot_by_name(*id, "id").unwrap()) == 3)
                .unwrap();
            engine.retract(offer).unwrap();
            let removed = original.remove(N - 4); // Offer 3 is fourth from the end in depth order.
            assert!(engine.rete().token_store.get(removed.1).is_none());
            assert_eq!(lineage(&engine), original);

            engine.eval_str("(set-strategy breadth)").unwrap();
            original.reverse();
            assert_eq!(lineage(&engine), original);
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(lineage(&restored), original);
            let offers = (1..=u64::try_from(N).unwrap()).filter(|&id| id != 4);
            for step in 0..if shared { N } else { N - 1 } {
                let expected: Vec<_> = offers
                    .clone()
                    .skip(if shared { 0 } else { step })
                    .map(|offer| {
                        let request = if shared {
                            // Each firing inserts a choice and then another request.
                            u64::try_from(N + 1 + 2 * step).unwrap()
                        } else {
                            u64::try_from(N).unwrap() + offer
                        };
                        vec![Some(request), Some(offer)]
                    })
                    .collect();
                assert_eq!(engine.agenda_entries(), restored.agenda_entries());
                for e in [&mut engine, &mut restored] {
                    let rows: Vec<_> = e.agenda_entries().into_iter().map(|a| a.basis).collect();
                    assert_eq!(rows, expected);
                    let before = lineage(e);
                    if shared {
                        // Fresh tokens can reuse vacant slots in different orders after restore.
                        assert!(before.iter().all(|a| a.2 == before[0].2));
                    } else {
                        assert_eq!(before, original[step..]);
                    }
                    assert_eq!(e.step().unwrap().unwrap().token_id, before[0].1);
                    let store = &e.rete().token_store;
                    assert!(store.get(before[0].2).is_none());
                    assert!(store.get(before[0].1).is_none());
                    if shared {
                        assert!(before.iter().all(|a| store.get(a.1).is_none()));
                    }
                }
            }
            assert!(engine.step().unwrap().is_none());
            assert!(restored.step().unwrap().is_none());
            let draw = |e: &mut Engine| support::integer(&e.eval_str("(random)").unwrap());
            assert_eq!(draw(&mut engine), draw(&mut restored));
            assert!(engine.action_diagnostics().is_empty());
            assert!(restored.action_diagnostics().is_empty());
        }
    }
}

#[test]
fn each_positive_match_counts_toward_the_limit_even_when_its_parent_is_shared() {
    let n = 8;
    // The root is free. Count requests, one child per match and one activation per child.
    for (requests, needed) in [(Requests::Separate, 3 * n), (Requests::Shared, 1 + 2 * n)] {
        for limit in [needed - 1, needed] {
            let mut config = EngineConfig::utf8();
            config.max_partial_matches = NonZeroUsize::new(limit);
            let mut engine = Engine::new(config);
            engine.load_str(&requests.source(n)).unwrap();
            if limit == needed {
                engine.reset().unwrap();
                assert_eq!(engine.rete().partial_matches(), needed);
                assert_eq!(engine.agenda_len(), n);
                support::verify_run(&mut engine, n);
                requests.check(&engine, n, Depth);
            } else {
                assert!(
                    matches!(engine.reset(), Err(EngineError::PartialMatchLimit { limit: hit }) if hit == limit)
                );
                assert_eq!(engine.agenda_len(), 0);
                assert!(matches!(
                    engine.step(),
                    Err(EngineError::PartialMatchLimit { .. })
                ));
            }
        }
    }
}

#[test]
fn dormant_siblings_survive_focus_halt_and_resume() {
    let source = "
        (defmodule MAIN (export ?ALL))
        (deftemplate offer (slot id))
        (deftemplate request)
        (deffacts inputs (offer (id 1)) (offer (id 2)) (offer (id 3)) (request))
        (defmodule DORMANT (import MAIN ?ALL))
        (defrule choose (request) (offer (id ?i)) => (printout t ?i) (halt))";
    let mut e = phases::prepare(source);
    let waiting = lineage(&e);
    assert_eq!(waiting.len(), 3);
    assert_eq!(e.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
    assert_eq!(lineage(&e), waiting);
    e.set_watch_rules(true);
    e.eval_str("(focus DORMANT)").unwrap();
    for (i, output) in ["3", "32", "321"].into_iter().enumerate() {
        let pending = e.agenda_entries_in_module("DORMANT").unwrap();
        assert_eq!(pending.len(), 3 - i);
        e.clear_output_channel("wtrace");
        let run = e.run(RunLimit::Unlimited).unwrap();
        assert_eq!(
            (run.rules_fired, run.halt_reason),
            (1, HaltReason::HaltRequested)
        );
        assert_eq!(e.get_output("t"), Some(output));
        let trace = format!("FIRE    1 choose: {}\n", pending[0].format_basis());
        assert_eq!(e.get_output("wtrace"), Some(trace.as_str()));
        assert_eq!(lineage(&e), waiting[i + 1..]);
    }
    support::verify_run(&mut e, 0);
    assert!(e.action_diagnostics().is_empty());
}
