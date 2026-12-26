//! Scaling regression tests.
//!
//! Each test measures a core engine operation at two input sizes (4x apart),
//! computes the time ratio, and asserts it stays within bounds consistent with
//! the expected complexity class. This catches full complexity-class regressions
//! (e.g. O(N) → O(N²)) while tolerating normal measurement noise.
//!
//! Other programs on the machine must not decide the result:
//!
//! - A sample takes the CPU time of the thread and not the elapsed time, which
//!   includes the time the thread waits for a core.
//! - A sample of the small size runs four copies of the operation, each on state
//!   of its own. A linear operation then does the same work in the same amount of
//!   memory at both sizes, so losing the caches to another program costs both the
//!   same. With one copy, the small size alone would still fit in a cache.
//! - Load makes a sample slower, never faster. Each size counts with its fastest
//!   sample, the samples of the two sizes alternate, and a ratio above the bound
//!   takes more of them before it fails.
//!
//! These tests are `#[ignore]` because they need release-mode compilation for
//! meaningful timings. Run via:
//!
//! ```sh
//! just scaling-check
//! ```

use std::fmt::Write as FmtWrite;
use std::hint::black_box;
use std::time::Duration;

use ferric_rules::core::Value;
use ferric_rules::runtime::{Engine, EngineConfig, HaltReason, RunLimit, SerializationFormat};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

const WARMUP: usize = 3;
const SAMPLES: usize = 7;
/// How often to take the samples while the ratio exceeds the bound. More samples
/// can only find a faster one, which a quadratic operation does not have.
const ROUNDS: usize = 4;

/// CPU time that this thread has used.
#[cfg(unix)]
fn thread_time() -> Duration {
    let time = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    Duration::new(
        u64::try_from(time.tv_sec).unwrap(),
        u32::try_from(time.tv_nsec).unwrap(),
    )
}

/// Elapsed time, where there is no safe interface to the CPU time of a thread.
#[cfg(not(unix))]
fn thread_time() -> Duration {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed()
}

/// Take one sample: prepare the states with `setup`, then time only `op`. What
/// `op` returns is dropped after the measurement.
fn sample<T, R>(
    n: usize,
    copies: usize,
    setup: impl Fn(usize) -> T,
    op: impl Fn(usize, T) -> R,
) -> Duration {
    let states: Vec<T> = (0..copies).map(|_| setup(n)).collect();
    let mut results = Vec::with_capacity(copies);
    let start = thread_time();
    for state in states {
        results.push(black_box(op(n, state)));
    }
    thread_time()
        .checked_sub(start)
        .expect("the time of a thread does not run backwards")
}

/// Assert that the time of `op` grows by at most `max_ratio` from the small to
/// the large size. Only `op` is timed, on the state that `setup` returns.
/// Always prints diagnostics (useful even when passing, to watch for drift).
fn assert_scaling<T, R>(
    name: &str,
    (small_n, large_n): (usize, usize),
    setup: impl Fn(usize) -> T,
    op: impl Fn(usize, T) -> R,
    max_ratio: f64,
) {
    let input_ratio = large_n / small_n;
    let sample_small = || sample(small_n, input_ratio, &setup, &op);
    let sample_large = || sample(large_n, 1, &setup, &op);
    for _ in 0..WARMUP {
        sample_small();
        sample_large();
    }
    let copies = u32::try_from(input_ratio).unwrap();
    let (mut t_small, mut t_large) = (Duration::MAX, Duration::MAX);
    let mut ratio = f64::INFINITY;
    for _ in 0..ROUNDS {
        for _ in 0..SAMPLES {
            t_small = t_small.min(sample_small() / copies);
            t_large = t_large.min(sample_large());
        }
        ratio = t_large.as_secs_f64() / t_small.as_secs_f64();
        if ratio <= max_ratio {
            break;
        }
    }

    eprintln!(
        "[scaling] {name}: N={small_n} → {large_n} ({input_ratio}x), \
         time={t_small:.2?} → {t_large:.2?}, ratio={ratio:.2} (max={max_ratio:.1})"
    );

    assert!(
        ratio <= max_ratio,
        "SCALING REGRESSION in {name}: ratio {ratio:.2} exceeds max {max_ratio:.1} \
         (input grew {input_ratio:.0}x, time grew {ratio:.1}x — \
         suggests worse-than-expected complexity)"
    );
}

/// Trivial work: `inner` steps for each of `outer` elements.
fn steps(outer: usize, inner: usize) {
    for row in 0..outer {
        for column in 0..inner {
            black_box(row ^ column);
        }
    }
}

#[test]
fn a_linear_operation_stays_within_the_bound() {
    assert_scaling("linear", (500, 2000), |_| (), |n, ()| steps(n, 1000), 8.0);
}

#[test]
#[should_panic(expected = "SCALING REGRESSION in quadratic")]
fn a_quadratic_operation_exceeds_the_bound() {
    assert_scaling("quadratic", (500, 2000), |_| (), |n, ()| steps(n, n), 8.0);
}

// ---------------------------------------------------------------------------
// Source generators
// ---------------------------------------------------------------------------

/// Join propagation: N items in group "a", N in group "b", joined on key.
/// Each pair matches exactly once → N rule firings.
fn generate_join_source(n: usize) -> String {
    let mut source = String::from(
        "(deftemplate item (slot key) (slot group))\n\
         (defrule match-pairs\n    \
             (item (key ?k) (group a))\n    \
             (item (key ?k) (group b))\n    \
             =>\n    \
             (assert (matched ?k)))\n\n\
         (deffacts preload\n",
    );
    for i in 0..n {
        writeln!(source, "    (item (key k{i}) (group a))").unwrap();
        writeln!(source, "    (item (key k{i}) (group b))").unwrap();
    }
    source.push_str(")\n");
    source
}

/// Simple engine run: N ordered facts, one rule fires per fact.
fn generate_run_source(n: usize) -> String {
    let mut source =
        String::from("(defrule process (item ?x) => (assert (done ?x)))\n(deffacts items\n");
    for i in 0..n {
        writeln!(source, "    (item f{i})").unwrap();
    }
    source.push_str(")\n");
    source
}

/// Retraction cascade: 1 base fact joined with N partner facts → N tokens.
/// Retracting the base fact cascades through all N tokens.
fn generate_cascade_source(n: usize) -> String {
    let mut source = String::from(
        "(defrule cascade-match\n    \
             (base anchor)\n    \
             (partner anchor ?id)\n    \
             =>\n    \
             (assert (matched ?id)))\n\n\
         (deffacts data\n    \
             (base anchor)\n",
    );
    for i in 0..n {
        writeln!(source, "    (partner anchor p{i})").unwrap();
    }
    source.push_str(")\n");
    source
}

/// Churn lifecycle: N items go through assert(pending) → modify(done) → retract.
/// Total: 2N+1 rule firings, ~3N Rete operations.
fn generate_churn_source(n: usize) -> String {
    let mut source = String::from(
        "(deftemplate item (slot id) (slot status (default pending)))\n\
         (deftemplate phase (slot name))\n\n\
         (deffacts initial\n    \
             (phase (name run))\n",
    );
    for i in 0..n {
        writeln!(source, "    (item (id {i}) (status pending))").unwrap();
    }
    source.push_str(
        ")\n\n\
         (defrule process-item\n    \
             (declare (salience 10))\n    \
             (phase (name run))\n    \
             ?item <- (item (id ?id) (status pending))\n    \
             =>\n    \
             (modify ?item (status done)))\n\n\
         (defrule cleanup-item\n    \
             (declare (salience 5))\n    \
             (phase (name run))\n    \
             ?item <- (item (id ?id) (status done))\n    \
             =>\n    \
             (retract ?item))\n\n\
         (defrule all-done\n    \
             (declare (salience -10))\n    \
             (phase (name run))\n    \
             (not (item))\n    \
             =>\n    \
             (printout t \"done\" crlf))\n",
    );
    source
}

/// Alpha fanout: R rules each matching a different constant on the `type` slot.
/// Fixed fact count (100 events cycling through types).
fn generate_alpha_fanout_source(n_rules: usize) -> String {
    let n_facts = 100;
    let mut source = String::from("(deftemplate event (slot type) (slot value))\n\n");
    for i in 0..n_rules {
        writeln!(
            source,
            "(defrule handle-{i}\n    (event (type t{i}) (value ?v))\n    =>\n    (assert (handled-{i} ?v)))\n"
        )
        .unwrap();
    }
    source.push_str("(deffacts events\n");
    for i in 0..n_facts {
        let type_idx = i % n_rules;
        writeln!(source, "    (event (type t{type_idx}) (value v{i}))").unwrap();
    }
    source.push_str(")\n");
    source
}

// ---------------------------------------------------------------------------
// Scaling tests
// ---------------------------------------------------------------------------

/// A whole program: load, reset and run.
#[allow(clippy::needless_pass_by_value)] // An operation owns its state.
fn run_program(_: usize, source: String) -> Engine {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine.load_str(&source).unwrap();
    engine.reset().unwrap();
    black_box(engine.run(RunLimit::Unlimited).unwrap());
    engine
}

/// Join propagation: batch of N join-matches should scale as O(N).
/// Catches: broken indexing degrading per-match cost from O(1) to O(N).
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_join_propagation() {
    assert_scaling(
        "join_propagation",
        (200, 800),
        generate_join_source,
        run_program,
        8.0,
    );
}

/// Engine run loop: N facts, N simple rule firings, no joins.
/// Catches: quadratic behavior in the fire loop or agenda scanning.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_engine_run() {
    assert_scaling(
        "engine_run",
        (500, 2000),
        generate_run_source,
        run_program,
        8.0,
    );
}

/// Retraction cascade: retracting one base fact cascades through N tokens.
/// Catches: quadratic cascade cleanup in `TokenStore::remove_cascade`.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_retraction_cascade() {
    // We measure ONLY the retract() call. Setup (load+reset+run) is excluded
    // from timing, which is critical: setup is O(N) and would mask a retraction
    // regression if included.
    assert_scaling(
        "retraction_cascade",
        (200, 800),
        |n| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(&generate_cascade_source(n)).unwrap();
            engine.reset().unwrap();
            engine.run(RunLimit::Unlimited).unwrap();
            let base_id = engine.find_facts("base").unwrap()[0].0;
            (engine, base_id)
        },
        |_, (mut engine, base_id)| {
            engine.retract(base_id).unwrap();
            engine
        },
        8.0,
    );
}

/// Churn lifecycle: N items through assert → modify → retract cycle.
/// Catches: quadratic cost in modify/retract lifecycle.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_churn_lifecycle() {
    assert_scaling(
        "churn_lifecycle",
        (250, 1000),
        generate_churn_source,
        run_program,
        8.0,
    );
}

/// Alpha fanout: R rules sharing a template, fixed fact count.
/// Catches: quadratic alpha routing when many rules match one template.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_alpha_fanout() {
    assert_scaling(
        "alpha_fanout",
        (50, 200),
        generate_alpha_fanout_source,
        run_program,
        8.0,
    );
}

/// Check that a run fired `rules_fired` rules without an error, so that a fast
/// failure cannot pass.
fn assert_run(engine: &mut Engine, rules_fired: usize) {
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.rules_fired, rules_fired);
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty());
}

fn integer(value: usize) -> i64 {
    i64::try_from(value).unwrap()
}

/// Incoming existential support must not scan every unrelated parent token.
/// Keep supports per sensor fixed, so a full parent scan is quadratic in N.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_exists_support_assertion() {
    assert_scaling(
        "exists_support_assertion",
        (512, 2048),
        |n| {
            let mut engine = Engine::with_rules(
                "(defrule ready (sensor ?id) (exists (reading ?id ?sample)) =>)",
            )
            .unwrap();
            for sensor in 0..n {
                engine.assert_ordered("sensor", integer(sensor)).unwrap();
            }
            engine
        },
        |n, mut engine| {
            for sensor in 0..n {
                for sample in 0..8 {
                    engine
                        .assert_ordered(
                            "reading",
                            vec![Value::Integer(integer(sensor)), Value::Integer(sample)],
                        )
                        .unwrap();
                }
            }
            assert_run(&mut engine, n);
            assert_eq!(engine.fact_count(), n * 9);
            engine
        },
        8.0,
    );
}

/// Completing an indexed NCC result must order just its matching parents.
/// Each key has two parents: sorting a batch must not scan all 2N parents.
///
/// A group that reads no variable has all N parents and one result for each of
/// them. Each result must not go through the parents again, whether it arrives,
/// goes away or takes over from an older one.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_indexed_ncc_completion() {
    assert_scaling(
        "indexed_ncc_completion",
        (512, 2048),
        |n| {
            let mut engine = Engine::with_rules(
                "(defrule absent (item ?key ?copy)
                   (not (and (blocker ?key) (other ?key))) =>)",
            )
            .unwrap();
            for key in 0..n {
                for copy in 0..2 {
                    engine
                        .assert_ordered(
                            "item",
                            vec![Value::Integer(integer(key)), Value::Integer(copy)],
                        )
                        .unwrap();
                }
                engine.assert_ordered("blocker", integer(key)).unwrap();
            }
            engine
        },
        |n, mut engine| {
            for key in 0..n {
                engine.assert_ordered("other", integer(key)).unwrap();
            }
            assert_run(&mut engine, 0);
            assert_eq!(engine.fact_count(), n * 4);
            engine
        },
        8.0,
    );
    assert_scaling(
        "uncorrelated_ncc_retraction",
        (1024, 4096),
        |_| {
            let mut engine = Engine::with_rules(
                "(defrule none (item ?key) (not (and (blocker) (other))) =>)
                 (defrule kept (item ?key) (not (and (blocker) (other)))
                   (test (< ?key 0)) =>)
                 (defrule some (item ?key) (exists (blocker) (other)) =>)
                 (defrule out (item ?key) (exists (blocker) (other)) (test (< ?key 0)) =>)",
            )
            .unwrap();
            engine.assert_ordered("blocker", ()).unwrap();
            engine
        },
        |n, mut engine| {
            let other = engine.assert_ordered("other", ()).unwrap();
            let mut items: Vec<_> = (0..n)
                .map(|key| engine.assert_ordered("item", integer(key)).unwrap())
                .collect();
            // The oldest item goes with the oldest result, which holds all others.
            for item in items.drain(..n / 2) {
                engine.retract(item).unwrap();
            }
            assert_eq!(engine.agenda_len(), n / 2);
            // Every result is offered to the items that their test rules out.
            engine.retract(other).unwrap();
            engine.assert_ordered("other", ()).unwrap();
            assert_eq!(engine.agenda_len(), n / 2);
            for item in items {
                engine.retract(item).unwrap();
            }
            assert_eq!(engine.agenda_len(), 0);
            engine
        },
        8.0,
    );
}

/// Retracting N independent parents must not scan N unrelated negative memories.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_independent_negative_cleanup() {
    assert_scaling(
        "independent_negative_cleanup",
        (256, 1024),
        |n| {
            let mut source = String::new();
            for group in 0..n {
                writeln!(
                    source,
                    "(defrule r-{group} (item {group}) (not (block {group})) =>)"
                )
                .unwrap();
            }
            let mut engine = Engine::with_rules(&source).unwrap();
            let handles: Vec<_> = (0..n)
                .map(|group| engine.assert_ordered("item", integer(group)).unwrap())
                .collect();
            (engine, handles)
        },
        |_, (mut engine, handles)| {
            for handle in handles {
                engine.retract(handle).unwrap();
            }
            assert_run(&mut engine, 0);
            assert_eq!(engine.fact_count(), 0);
            engine
        },
        8.0,
    );
}

/// Focus selection must not rescan every dormant activation for each firing.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_dormant_focus_selection() {
    assert_scaling(
        "dormant_focus_selection",
        (1024, 4096),
        |n| {
            let mut source = String::from(
                "(defmodule MAIN (export ?ALL))\n\
                 (deftemplate MAIN::item (slot id))\n\
                 (deffacts MAIN::seed\n",
            );
            for id in 0..n {
                writeln!(source, "(item (id {id}))").unwrap();
            }
            source.push_str(
                ")\n\
                 (defmodule DORMANT (import MAIN ?ALL))\n\
                 (defmodule ACTIVE (import MAIN ?ALL))\n\
                 (defrule DORMANT::wait (declare (salience 100)) (MAIN::item (id ?id)) =>)\n\
                 (defrule ACTIVE::work (MAIN::item (id ?id)) =>)\n\
                 (defrule MAIN::start => (focus ACTIVE))\n",
            );
            let mut engine = Engine::with_rules(&source).unwrap();
            engine.reset().unwrap();
            assert_eq!(engine.agenda_len(), 2 * n + 1);
            engine
        },
        |n, mut engine| {
            assert_run(&mut engine, n + 1);
            assert_eq!(engine.agenda_len(), n);
            assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
            engine
        },
        8.0,
    );
}

/// A join on a scalar template slot must stay indexed when the pattern also
/// constrains a multislot: both a whole-slot capture and a positional split.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_template_multislot_join() {
    for tags in ["$?t", "$? b $?"] {
        assert_scaling(
            &format!("template_multislot_join ({tags})"),
            (1000, 4000),
            |n| {
                let mut source = format!(
                    "(deftemplate order (slot id))\n\
                     (deftemplate item (slot id) (multislot tags))\n\
                     (defrule match (order (id ?id)) (item (id ?id) (tags {tags})) =>)\n\
                     (deffacts seed\n"
                );
                for id in 0..n {
                    writeln!(source, "(order (id {id})) (item (id {id}) (tags a b))").unwrap();
                }
                source.push_str(")\n");
                Engine::with_rules(&source).unwrap()
            },
            reset_and_run_n,
            8.0,
        );
    }
}

/// Reset, then run a program that fires once for each of its N inputs.
fn reset_and_run_n(n: usize, mut engine: Engine) -> Engine {
    engine.reset().unwrap();
    assert_run(&mut engine, n);
    engine
}

/// Split enumeration must reject a placed constant before trying the later
/// captures: against a fact with no `x`, `$? x $? y $?` is linear in the
/// fact's length, not quadratic.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_sequence_constant_pruning() {
    assert_scaling(
        "sequence_constant_pruning",
        (2000, 8000),
        |n| {
            let mut source =
                String::from("(defrule m (data $? x $? y $?) =>)\n(deffacts seed (data");
            for i in 0..n {
                write!(source, " f{i}").unwrap();
            }
            source.push_str("))\n");
            Engine::with_rules(&source).unwrap()
        },
        |_, mut engine| {
            engine.reset().unwrap();
            assert_run(&mut engine, 0);
            engine
        },
        8.0,
    );
}

/// A sequence pattern's constants filter facts once, in the alpha network:
/// a negated `$? red $?` over N items without `red` costs each of N parent
/// tokens nothing, instead of a split search per item.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_sequence_negative_admission() {
    assert_scaling(
        "sequence_negative_admission",
        (500, 2000),
        |n| {
            let mut source = String::from(
                "(deftemplate item (slot id) (multislot tags))\n\
                 (defrule none-red (go ?i) (not (item (tags $? red $?))) =>)\n\
                 (deffacts seed\n",
            );
            for i in 0..n {
                writeln!(source, "(go {i}) (item (id {i}) (tags a b c d e f g h))").unwrap();
            }
            source.push_str(")\n");
            Engine::with_rules(&source).unwrap()
        },
        reset_and_run_n,
        8.0,
    );
}

/// With four fixed bound keys and unique list values, placement pruning should
/// scale with list length in the positive join, in the first-match search of a
/// negated pattern, and when a bound multifield capture is compared before a
/// later same-fact test rejects the split. Each direction must still produce
/// exactly six positive pairs and ten absent pairs; `bound-prefix` never fires.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_bound_sequence_join() {
    const N_KEYS: usize = 4;
    const RULE: &str = "
        (defrule bound-sequence
            (key ?a) (key ?b) (lst $? ?a $? ?b $?)
            => (assert (hit ?a ?b)))
        (defrule bound-sequence-absent
            (key ?a) (key ?b) (not (lst $? ?a $? ?b $?))
            => (assert (miss ?a ?b)))
        (defrule bound-prefix
            (key $?p) (lst $?p ?x $? ?x)
            => (assert (prefix $?p)))";

    fn prepare(length: usize, list_first: bool) -> (Engine, Vec<i64>) {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str(RULE).unwrap();
        engine.reset().unwrap();
        let keys = (0..N_KEYS)
            .map(|index| integer((index + 1) * length / (N_KEYS + 1)))
            .collect::<Vec<_>>();
        // The -1 frame lets the list pass `bound-prefix`'s same-fact test
        // (empty prefix, ?x = -1 at both ends), so each key's join search
        // runs, yet no key equals a list value outside 0..length.
        let list = std::iter::once(-1)
            .chain(0..integer(length))
            .chain(std::iter::once(-1))
            .collect::<Vec<_>>();
        let incoming = if list_first {
            engine.assert_ordered("lst", list).unwrap();
            keys
        } else {
            for key in keys {
                engine.assert_ordered("key", key).unwrap();
            }
            list
        };
        (engine, incoming)
    }

    fn complete(mut engine: Engine, incoming: Vec<i64>, list_first: bool) -> Engine {
        if list_first {
            for key in incoming {
                engine.assert_ordered("key", key).unwrap();
            }
        } else {
            engine.assert_ordered("lst", incoming).unwrap();
        }
        // Six ordered pairs occur in the list; the other ten (four with
        // ?a = ?b, six reversed) are absent.
        assert_run(&mut engine, N_KEYS * N_KEYS);
        engine
    }

    for (arrival, list_first) in [("list_arrives", false), ("keys_arrive", true)] {
        assert_scaling(
            &format!("bound_sequence_join ({arrival})"),
            (2_000, 8_000),
            |length| prepare(length, list_first),
            |_, (engine, incoming)| complete(engine, incoming, list_first),
            8.0,
        );
    }
}

/// N rules sharing `(item ?x)` leave N NCC siblings under one join. Each has a
/// last condition of its own, since rules share equal groups. An item must enter an
/// NCC without looking at its siblings, or each parent token costs O(N²).
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_shared_parent_ncc_fanout() {
    const ITEMS: i64 = 32;
    assert_scaling(
        "shared_parent_ncc_fanout",
        (2000, 8000),
        |n| {
            let mut source = String::new();
            for rule in 0..n {
                writeln!(
                    source,
                    "(defrule absent-{rule} (item ?x) (not (and (blocker ?x) (other ?x ~{rule}))) =>)"
                )
                .unwrap();
            }
            let mut engine = Engine::with_rules(&source).unwrap();
            for key in 0..ITEMS {
                engine.assert_ordered("blocker", key).unwrap();
                engine.assert_ordered("other", [key, -1]).unwrap();
            }
            engine
        },
        // Every item is blocked, so each token reaches all N NCCs and creates no
        // activations.
        |_, mut engine| {
            for key in 0..ITEMS {
                engine.assert_ordered("item", key).unwrap();
            }
            assert_eq!(engine.agenda_len(), 0);
            engine
        },
        8.0,
    );
}

/// N rules with the same conditions end at one join. Firing one of them must not look
/// for it among the others.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_shared_join_firing() {
    assert_scaling(
        "shared_join_firing",
        (1000, 4000),
        |n| {
            let mut source = String::new();
            for rule in 0..n {
                writeln!(source, "(defrule same-{rule} (item ?x) =>)").unwrap();
            }
            Engine::with_rules(&source).unwrap()
        },
        |n, mut engine| {
            for item in 0..4 {
                engine.assert_ordered("item", item).unwrap();
                assert_run(&mut engine, n);
            }
            engine
        },
        8.0,
    );
    // The rules can fire in any order, and share the node of a condition like `not`.
    assert_scaling(
        "shared_join_firing (saliences in another order)",
        (1000, 4000),
        |n| {
            let mut source = String::new();
            for rule in 0..n {
                let salience = rule * 1999 % n;
                writeln!(
                    source,
                    "(defrule same-{rule} (declare (salience {salience}))
                       (item ?x) (not (stop)) =>)"
                )
                .unwrap();
            }
            Engine::with_rules(&source).unwrap()
        },
        |n, mut engine| {
            for item in 0..4 {
                engine.assert_ordered("item", item).unwrap();
                assert_run(&mut engine, n);
            }
            engine
        },
        8.0,
    );
}

/// N rules that read N different slots share the join of the template. It binds all of
/// them, but what each rule keeps of a match must not grow with what the others read.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_shared_join_fields() {
    assert_scaling(
        "shared_join_fields",
        (400, 1600),
        |n| {
            let mut source = String::from("(deftemplate item");
            for slot in 0..n {
                write!(source, " (slot s{slot} (default 0))").unwrap();
            }
            source.push(')');
            let mut engine = Engine::with_rules(&source).unwrap();
            engine.assert_ordered("limit", 0).unwrap();
            let mut rules = String::new();
            for rule in 0..n {
                writeln!(rules, "(defrule r{rule} (item (s{rule} ?x)) (limit ?x) =>)").unwrap();
            }
            (engine, rules)
        },
        |n, (mut engine, rules)| {
            engine.load_str(&rules).unwrap();
            for _ in 0..4 {
                let item = engine.load_str("(assert (item))").unwrap().asserted_facts[0];
                assert_run(&mut engine, n);
                engine.retract(item).unwrap();
            }
            engine
        },
        8.0,
    );
}

/// A rule that is added over existing facts sees the older matches of a join that it
/// shares in an order of its own, which refers to that of the rule before it. With an
/// item after each of N rules, the last order is N steps away from the first. A key
/// that enters all N joins must not take each of those steps for the two items that
/// it finds there.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_late_rule_fact_entry() {
    const KEYS: i64 = 32;
    assert_scaling(
        "late_rule_fact_entry",
        (500, 2000),
        |n| {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str("(assert (item 0 1) (item 0 2))").unwrap();
            for rule in 1..=n {
                let source = format!(
                    "(defrule late-{rule} (item ?key ?n) (key ?key ~?n ~?n ~{rule}) =>)
                     (assert (item {rule} 0))"
                );
                engine.load_str(&source).unwrap();
            }
            engine
        },
        // Only the last key matches, with both items in every rule.
        |n, mut engine| {
            for key in 0..KEYS {
                engine.assert_ordered("key", [0, 1, 2, -key]).unwrap();
            }
            assert_eq!(engine.agenda_len(), 0);
            engine.assert_ordered("key", [0, 3, 3, -1]).unwrap();
            assert_run(&mut engine, 2 * n);
            engine
        },
        8.0,
    );
}

/// Loading a rule looks for an older definition of the same name and for a free
/// rule slot. Neither may search all the rules loaded before it.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_rule_loading() {
    assert_scaling(
        "rule_loading",
        (2000, 8000),
        |n| {
            let mut source = String::new();
            for rule in 0..n {
                writeln!(
                    source,
                    "(defrule r{rule} (a{rule} ?x) (b{rule} ?x&:(> ?x 1)) => (assert (c{rule} ?x)))"
                )
                .unwrap();
            }
            source
        },
        |n, source| {
            let mut engine = Engine::with_rules(&source).unwrap();
            assert_eq!(engine.rules().len(), n);
            for relation in [format!("a{}", n - 1), format!("b{}", n - 1)] {
                engine.assert_ordered(&relation, 2).unwrap();
            }
            assert_run(&mut engine, 1);
            assert_eq!(engine.fact_count(), 3);
            engine
        },
        8.0,
    );
    // CLIPS takes `(b ? $?)` for `(b $? ?)`, so a node for either form will do. A
    // rule must not look for one among those of the rules that have another test.
    assert_scaling(
        "rule_loading (one pattern, other tests)",
        (2000, 8000),
        |n| {
            let mut source = String::new();
            for rule in 0..n {
                writeln!(
                    source,
                    "(defrule r{rule} (a ?x) (exists (b ? $?)) (test (> ?x {rule})) =>)"
                )
                .unwrap();
            }
            source
        },
        |n, source| {
            let mut engine = Engine::with_rules(&source).unwrap();
            assert_eq!(engine.rules().len(), n);
            engine.assert_ordered("b", [1, 2]).unwrap();
            engine.assert_ordered("a", 1).unwrap();
            assert_run(&mut engine, 1);
            engine
        },
        8.0,
    );
    // Two rules with one pattern of N fields that they name differently, one of them
    // below a `not` and with a test.
    assert_scaling(
        "rule_loading (many variables)",
        (2000, 8000),
        |n| {
            let fields = |name: &str| -> String {
                let names = (0..n).map(|field| format!(" ?{name}{field}"));
                names.collect()
            };
            let (first, second, last) = (fields("x"), fields("y"), n - 1);
            format!(
                "(defrule first (row{first}) (a) =>)
                 (defrule second (row{second}) (b) =>)
                 (defrule none (a ?z) (not (row{first}&:(> (abs ?x{last}) ?z))) =>)
                 (defrule none-again (a ?z) (not (row{second}&:(> (abs ?y{last}) ?z))) =>)"
            )
        },
        |_, source| {
            let engine = Engine::with_rules(&source).unwrap();
            assert_eq!(engine.rules().len(), 4);
            engine
        },
        8.0,
    );
}

/// One fact decides about a partial match at a `not` or `exists`. The others that
/// match it take neither time nor memory, whichever side comes first.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_one_fact_decides() {
    for (condition, supports) in [
        ("not (b ?)", false),
        ("exists (b ?)", true),
        ("not (b $? ?tail)", false),
    ] {
        for order in [["b", "a"], ["a", "b"]] {
            assert_scaling(
                &format!("one_fact_decides ({condition}, {} last)", order[1]),
                (1024, 4096),
                |_| Engine::with_rules(&format!("(defrule r (a ?) ({condition}) =>)")).unwrap(),
                |n, mut engine| {
                    for relation in order {
                        for number in 0..n {
                            engine.assert_ordered(relation, integer(number)).unwrap();
                        }
                    }
                    assert_eq!(engine.agenda_len(), if supports { n } else { 0 });
                    engine
                },
                8.0,
            );
        }
    }
}

/// Facts that decide about nothing go without a look at the partial matches.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_retraction_of_idle_blockers() {
    assert_scaling(
        "retraction_of_idle_blockers",
        (1024, 4096),
        |n| {
            let mut engine = Engine::with_rules("(defrule r (a ?) (not (b ?)) =>)").unwrap();
            let facts: Vec<_> = (0..n)
                .map(|number| engine.assert_ordered("b", integer(number)).unwrap())
                .collect();
            for number in 0..n {
                engine.assert_ordered("a", integer(number)).unwrap();
            }
            (engine, facts)
        },
        |n, (mut engine, facts)| {
            for fact in facts.into_iter().rev() {
                engine.retract(fact).unwrap();
            }
            assert_run(&mut engine, n);
            engine
        },
        8.0,
    );
}

/// A search takes the most selective of several equalities, whether a partial match
/// arrives, a fact arrives, or the fact that decided goes.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_negation_with_two_equalities() {
    let fields = |number| vec![Value::Integer(1), Value::Integer(integer(number))];
    assert_scaling(
        "negation_with_two_equalities",
        (1024, 4096),
        |_| Engine::with_rules("(defrule r (a ?k ?x) (not (b ?k ?x)) =>)").unwrap(),
        |n, mut engine| {
            let mut blockers = Vec::new();
            for number in 0..n / 2 {
                blockers.push(engine.assert_ordered("b", fields(number)).unwrap());
            }
            for number in 0..n {
                engine.assert_ordered("a", fields(number)).unwrap();
            }
            for number in n / 2..n {
                blockers.push(engine.assert_ordered("b", fields(number)).unwrap());
            }
            assert_eq!(engine.agenda_len(), 0);
            for fact in blockers {
                engine.retract(fact).unwrap();
            }
            assert_run(&mut engine, n);
            engine
        },
        8.0,
    );
}

/// Partial matches that lose the fact that decided look for the next one by the values
/// they have, also if these can be anywhere in a multifield.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_retraction_searches_multifields() {
    // Multifields that are compared as a whole begin with the same fields.
    for (name, rule, facts, freed) in [
        (
            "member",
            "(defrule r (k ?x) (not (b $? ?x $?)) =>)",
            ["(b # u v)", "(k #)"],
            true,
        ),
        (
            "member of a slot",
            "(deftemplate b (multislot v)) (defrule r (k ?x) (not (b (v $? ?x $?))) =>)",
            ["(b (v u # v))", "(k #)"],
            true,
        ),
        (
            "whole",
            "(defrule r (k $?x) (exists (b $?x)) =>)",
            ["(b 1 2 3 4 5 6 7 8 9 #)", "(k 1 2 3 4 5 6 7 8 9 #)"],
            false,
        ),
        (
            "rest",
            "(defrule r (k $?x) (not (b ? $?x)) =>)",
            ["(b u 1 2 3 4 5 6 7 8 9 #)", "(k 1 2 3 4 5 6 7 8 9 #)"],
            true,
        ),
        (
            "whole slot",
            "(deftemplate b (multislot v)) (defrule r (k $?x) (not (b (v $?x))) =>)",
            ["(b (v 1 2 3 4 5 6 7 8 9 #))", "(k 1 2 3 4 5 6 7 8 9 #)"],
            true,
        ),
    ] {
        assert_scaling(
            &format!("retraction_searches_multifields ({name})"),
            (512, 2048),
            |n| {
                let mut engine = Engine::with_rules(rule).unwrap();
                let mut source = String::new();
                for fact in facts {
                    for number in 0..n {
                        let fact = fact.replace('#', &number.to_string());
                        writeln!(source, "(assert {fact})").unwrap();
                    }
                }
                engine.load_str(&source).unwrap();
                assert_eq!(engine.agenda_len(), if freed { 0 } else { n });
                engine
            },
            |n, mut engine| {
                engine
                    .eval_str("(do-for-all-facts ((?f b)) TRUE (retract ?f))")
                    .unwrap();
                assert_run(&mut engine, if freed { n } else { 0 });
                engine
            },
            8.0,
        );
    }
}

/// Where a call decides about the ways to split a list, a `not` or `exists` asks for one
/// after the other until one passes. If none does, it must not start over for each.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_rejected_splits() {
    for (condition, retracts) in [
        ("not (l $? ?y $? ?z&:(= (+ ?x ?y ?z) 10) $?)", false),
        ("not (l $? ?y $? ?z&:(= (+ ?x ?y ?z) 10) $?)", true),
        (
            "exists (l $? ?y $? ?z $?) (test (= (+ ?x ?y ?z) 10))",
            false,
        ),
    ] {
        let event = if retracts { "retraction" } else { "assertion" };
        assert_scaling(
            &format!("rejected_splits ({condition}, {event})"),
            (45_000, 180_000),
            |splits| {
                let rule = format!("(defrule r (a ?x) ({condition}) =>)");
                let mut engine = Engine::with_rules(&rule).unwrap();
                let first = engine.assert_ordered("l", [5, 5]).unwrap();
                let length = (0..=splits).find(|it| it * it >= 2 * splits).unwrap();
                engine.assert_ordered("l", vec![0; length]).unwrap();
                if retracts {
                    engine.assert_ordered("a", 0).unwrap();
                } else {
                    engine.retract(first).unwrap();
                }
                (engine, first)
            },
            |_, (mut engine, first)| {
                if retracts {
                    engine.retract(first).unwrap();
                } else {
                    engine.assert_ordered("a", 0).unwrap();
                }
                let passes = condition.starts_with("not");
                assert_eq!(engine.agenda_len(), usize::from(passes));
                engine
            },
            8.0,
        );
    }
}

/// Saving an engine checks each decision, but it does not repeat a long search for it.
#[test]
#[ignore = "requires release mode; run via just scaling-check"]
fn test_scaling_saved_decisions() {
    for (name, rule, relations, sizes) in [
        (
            "the first fact",
            "(defrule r (a ?) (not (b ?)) =>)",
            &["b", "a"][..],
            (512, 2048),
        ),
        // Each fact waits for the next one, and a search passes all those before it.
        (
            "a greater value",
            "(defrule r (a ?x) (not (a ?y&:(> ?y ?x))) (b) =>)",
            &["a"],
            (2048, 8192),
        ),
    ] {
        assert_scaling(
            &format!("saved_decisions ({name})"),
            sizes,
            |n| {
                let mut engine = Engine::with_rules(rule).unwrap();
                for relation in relations {
                    for number in 0..n {
                        engine.assert_ordered(relation, integer(number)).unwrap();
                    }
                }
                assert_eq!(engine.agenda_len(), 0, "each has a fact that decides");
                engine
            },
            |_, engine| engine.serialize(SerializationFormat::Cbor).unwrap().len(),
            8.0,
        );
    }
}
