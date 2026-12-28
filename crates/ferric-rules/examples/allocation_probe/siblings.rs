//! Match and agenda measurements for three controlled programs.
//! Each sample starts with a reset. Row zero includes the new root.

mod history;

use ferric_rules::core::ConflictResolutionStrategy::{self as Strategy, Breadth, Depth};
use ferric_rules::runtime::{Engine, EngineConfig, RunLimit};

use super::counter::{checkpoint, peak_heap, Heap};
use super::support::{manners, requests::Requests};
use super::{check_run, outcome, state};
use history::{History, Step};

fn prepare(source: &str, strategy: Strategy) -> Engine {
    let mut engine = Engine::new(EngineConfig::utf8().with_strategy(strategy));
    assert!(engine.load_str(source).unwrap().warnings.is_empty());
    engine
}

// Use separate executions with no agenda inspection, reference engine,
// random calls or reporting. Allocate the checkpoint buffer before sampling.
fn memory(source: &str, strategy: Strategy, n: usize) -> (usize, Vec<Heap>) {
    let full = peak_heap(|| {
        let mut engine = prepare(source, strategy);
        engine.reset().unwrap();
        let run = engine.run(RunLimit::Unlimited).unwrap();
        check_run(&engine, run, n);
    });
    let mut rows = vec![Heap::default(); n + 1];
    peak_heap(|| {
        let mut engine = prepare(source, strategy);
        engine.reset().unwrap();
        rows[0] = checkpoint();
        for row in &mut rows[1..] {
            assert!(engine.step().unwrap().is_some());
            *row = checkpoint();
        }
        assert!(engine.step().unwrap().is_none());
    });
    (full, rows)
}

fn inspect(source: &str, strategy: Strategy, n: usize, check: impl Fn(&Engine)) -> Vec<Step> {
    let mut ordinary = prepare(source, strategy);
    let mut observed = prepare(source, strategy);
    let mut uninterrupted = prepare(source, strategy);
    let mut random = Engine::new(EngineConfig::utf8());
    let mut rows = Vec::new();
    for _ in 0..2 {
        // None of the programs draws explicitly. Use a fresh reference
        // stream to check that even cancelled activations cost one draw.
        for engine in [
            &mut random,
            &mut observed,
            &mut ordinary,
            &mut uninterrupted,
        ] {
            engine.eval_str("(seed 42)").unwrap();
            engine.reset().unwrap();
        }
        let mut history = History::default();
        let mut pass = vec![history.observe(observed.rete(), None)];
        for _ in 0..n {
            assert_eq!(observed.agenda_entries(), ordinary.agenda_entries());
            assert_eq!(state(&observed), state(&ordinary));
            let first = observed.rete().agenda.iter_ordered().next().unwrap();
            let selected = (first.rule, first.token, first.id);
            let fired = observed.step().unwrap().unwrap();
            assert_eq!(ordinary.step().unwrap(), Some(fired.clone()));
            assert_eq!((fired.rule_id, fired.token_id), (selected.0, selected.1));
            pass.push(history.observe(observed.rete(), Some(selected.2)));
        }
        let run = uninterrupted.run(RunLimit::Unlimited).unwrap();
        check_run(&uninterrupted, run, n);
        let expected = outcome(&uninterrupted);
        for engine in [&mut observed, &mut ordinary, &mut uninterrupted] {
            assert_eq!(outcome(engine), expected);
            check(engine);
            let quiet = engine.run(RunLimit::Unlimited).unwrap();
            check_run(engine, quiet, 0);
            assert_eq!(outcome(engine), expected);
        }
        for _ in 0..history.created {
            random.eval_str("(random)").unwrap();
        }
        let draw =
            |engine: &mut Engine| super::support::integer(&engine.eval_str("(random)").unwrap());
        let next = draw(&mut random);
        for engine in [&mut observed, &mut ordinary, &mut uninterrupted] {
            assert_eq!(draw(engine), next);
        }
        if !rows.is_empty() {
            assert_eq!(rows, pass);
        }
        rows = pass;
    }
    rows
}

fn report(name: &str, n: usize, strategy: Strategy, source: &str, check: impl Fn(&Engine)) {
    let rows = inspect(source, strategy, n, check);
    let (full, heaps) = memory(source, strategy, n);
    for (i, (row, heap)) in rows.into_iter().zip(heaps).enumerate() {
        let Step {
            born,
            removed,
            descendants,
            created,
            cancelled,
            fired,
            tokens,
            pending,
            payload,
            widths,
            withdrawn_widths,
            repeated_births,
            token_bytes,
            terminal_repeats,
            terminal_bytes,
            negative,
        } = row;
        let Heap {
            live,
            interval_peak,
            ..
        } = heap;
        println!(
            "{name}\t{strategy:?}\t{n}\t{i}\t{born}\t{removed}\t{descendants}\t\
             {created}\t{cancelled}\t{fired}\t{tokens}\t{pending}\t{payload}\t\
             {widths:?}\t{withdrawn_widths:?}\t{repeated_births}\t{token_bytes}\t\
             {terminal_repeats}\t{terminal_bytes}\t{negative}\t{live}\t{interval_peak}\t{full}"
        );
    }
}

pub fn run() {
    println!(
        "input\tstrategy\tn\tstep\tborn\tremoved\tdescendants\t\
         created\tcancelled\tfired\ttokens\tpending\tpayload\t\
         widths\twithdrawn_widths\trepeated_births\ttoken_bytes\t\
         terminal_repeats\tterminal_bytes\tnegative\tlive\tpeak\tfull_peak"
    );
    for n in [16, 32, 64, 128] {
        for strategy in [Depth, Breadth] {
            report(
                "Manners",
                n,
                strategy,
                &manners::generate_manners_source(n),
                |e| {
                    manners::check(e, n);
                },
            );
            for requests in [Requests::Separate, Requests::Shared] {
                report(
                    &format!("{requests:?}"),
                    n,
                    strategy,
                    &requests.source(n),
                    |e| {
                        requests.check(e, n, strategy);
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn occupancy_distinguishes_waiting_from_replacement() {
        for strategy in [Depth, Breadth] {
            let n = 8;
            let rows =
                |r: Requests| inspect(&r.source(n), strategy, n, |e| r.check(e, n, strategy));
            let separate = rows(Requests::Separate);
            assert_eq!(separate[0].created, n);
            assert!(separate
                .iter()
                .all(|s| s.widths.is_empty() && s.cancelled == 0));
            for row in &separate[1..] {
                assert_eq!((row.created, row.removed, row.descendants), (0, 2, 1));
            }

            let shared = rows(Requests::Shared);
            for row in &shared[..n] {
                assert_eq!((row.created, row.pending), (n, n));
                assert_eq!(row.widths, [n]);
                assert_eq!((row.repeated_births, row.terminal_repeats), (n - 1, n - 1));
                assert!(row.token_bytes > 0 && row.terminal_bytes > 0);
            }
            for row in &shared[1..] {
                assert_eq!((row.removed, row.descendants), (n + 1, n));
                assert_eq!(row.withdrawn_widths, [n]);
                assert_eq!((row.fired, row.cancelled), (1, n - 1));
            }
            assert_eq!(shared[n].created, 0);
        }
    }

    #[test]
    #[should_panic(expected = "unobserved token activity")]
    fn reject_an_activation_created_and_cancelled_between_samples() {
        let source = "(deffacts inputs (start))
                      (defrule begin (start) =>
                        (bind ?f (assert (temporary))) (retract ?f))
                      (defrule transient (temporary) =>)";
        let mut engine = prepare(source, Depth);
        engine.reset().unwrap();
        let mut history = History::default();
        history.observe(engine.rete(), None);
        let first = engine.rete().agenda.iter_ordered().next().unwrap().id;
        engine.step().unwrap().unwrap();
        assert!(engine.action_diagnostics().is_empty());
        history.observe(engine.rete(), Some(first));
    }

    #[test]
    fn candidate_siblings_can_lead_to_distinct_negative_matches() {
        for strategy in [Depth, Breadth] {
            let n = 16;
            let rows = inspect(&manners::generate_manners_source(n), strategy, n, |e| {
                manners::check(e, n)
            });
            assert_eq!(rows.iter().map(|s| s.created).sum::<usize>(), 112);
            assert_eq!(rows.iter().map(|s| s.cancelled).sum::<usize>(), 112 - n);
            assert!(rows.iter().all(|s| s.terminal_repeats == 0));
            assert_eq!(rows[1].widths, [12, n]);
            assert_eq!(rows[1].negative, 12);
            assert!(rows[1].withdrawn_widths.is_empty());
            assert!(rows[2..].iter().all(|s| s.withdrawn_widths == [12]));
            assert_eq!(rows[1].cancelled, n - 1);
        }
    }
}
