//! Verus models and unbounded proofs for the support-tracking memories of
//! ferric-rules-core -- `NegativeMemory` (negative.rs) and `ExistsMemory`
//! (exists.rs) -- and for the rete.rs call sites that drive them and own their
//! pass-through tokens. `ncc_memory.rs` does the same for groups of conditions.
//!
//! Check: `verus --crate-type=lib verification/verus/support_counting.rs`
//! (80 functions verified, 0 errors).
//!
//! # What is modelled
//! Sections 1-2: every operation of the two memories (including
//! `validate_consistency`) is a spec function that follows the production
//! code branch by branch; each cites `file:line`.  Sections 3-4: the callers
//! that keep pass-through tokens and propagate/retract downstream
//! ("signals"): `negative_left_activate`, `right_activate` with `block_parent`,
//! `retract_fact` (`collect_match_retractions`, parent cleanup,
//! `apply_negative_retraction`), `exists_left_activate`,
//! `right_activate` with `support_parent`, `apply_exists_retraction`.
//!
//! # What is proved (arbitrary finite operation sequences, by induction)
//! Memory level (`theorem_neg_sequences`, `theorem_ex_sequences`):
//! * From scratch: forward and reverse indexes equal `scratch_fwd`/`scratch_rev`
//!   of the ground-truth set of (parent, blocker | support) pairs; exists support
//!   counts equal the from-scratch cardinalities (`scratch_count`).
//! * Order: negative blocker lists are ordered by first insertion; the primary
//!   blocker is the oldest survivor.
//! * Return values are exact transitions: `remove_blocker`'s `now_unblocked` and
//!   the caller tests on `add_support` (rete.rs:2493) and `remove_support`
//!   (rete.rs:2526) hold exactly when the parent's ground-truth set goes
//!   non-empty <-> empty.
//! * Exists counts are `OrderedSet::len` (no arithmetic); the negative memory has no
//!   counter.
//! * `remove_parent_token` deletes every entry of that parent in every map
//!   and leaves all other parents' entries unchanged.
//! * Per-memory block-list positions stay unique given fresh orders; the
//!   dummy `0` orders passed by callers (rete.rs:2095, 2222) are
//!   provably unused.  The `expect` at rete.rs:2151 cannot fail (chronology
//!   domain = blocked).
//! * The model of `validate_consistency` holds: for NegativeMemory at memory
//!   level (given the caller obligations in `neg_pre`); for ExistsMemory the
//!   cross-check (satisfied => supported) is caller protocol and is proved at
//!   node level.
//!
//! Node level (`theorem_neg_node_sequences`, `theorem_ex_node_sequences`):
//! * A live parent has a pass-through iff its ground-truth blocker set is empty
//!   (negative) / its ground-truth support set is non-empty (exists); stored sets
//!   equal the from-scratch matches against the alpha memory.
//! * Every step emits `Propagate(p, pt)` exactly when p becomes unblocked /
//!   supported and `Retract(p, pt)` exactly when a parent that stays live
//!   becomes blocked / unsupported, with the recorded pass-through, and at
//!   most one signal per parent; a parent that stays unblocked / supported
//!   keeps its pass-through token (no silent replacement).
//!   `validate_consistency` holds after every step.
//!
//! Section 5 replays a production unit test (negative.rs:442), proves the
//! dummy-order and chronology-lookup facts above, and shows on concrete scenarios
//! that the node theorems have satisfiable preconditions and emit the expected
//! signals: negative (Propagate, Retract, Propagate) and exists (none, Propagate,
//! Retract).
//!
//! # Abstractions
//! * `HashMap`/`HashSet` -> vstd `Map`/`Set`; a loop over a `HashSet` uses an
//!   arbitrary enumeration (`to_seq`), and every lemma holds for any order.
//! * `OrderedSet<K>` -> its abstract value, an insertion-ordered duplicate-free
//!   `Seq` (`os_insert`/`os_remove`/`os_first`).  That the endpoint/linked-table
//!   implementation in ordered_set.rs refines this is NOT proved here.
//! * The supports of `ExistsMemory` are a `Set` here, and `support_order` is left out:
//!   nothing here depends on which support is the oldest. exists_memory.rs models both.
//! * `TokenId`/`FactId` -> `int`; `u64` orders stay `u64`; the memories' `id`
//!   fields are omitted.
//! * Join tests (`evaluate_pattern`, `collect_candidate_facts`,
//!   `compare_matches`) are a fixed relation `m: JoinRel`.  Node
//!   operations take the sequences these produce and require that they enumerate
//!   exactly the matching facts / parents (trusted).
//! * `allocate_block_order` is a counter (`next_order`); its renumbering path
//!   at `u64::MAX` is excluded by preconditions.  The retraction model
//!   (`neg_rf_apply`) reserves one counter value per event, whereas production
//!   allocates only for events that reach the allocation, so the model's counter
//!   can run ahead of production's; only freshness is used, which this preserves.
//!   Pass-through ids are inputs.
//! * Signals stand for `propagate_token` / `retract_token_cascade` calls; their
//!   downstream effects are assumed not to touch the same node's memory within
//!   one operation (true for an acyclic beta network).
//!
//! # Trusted base
//! Verus 0.2026.11.02, vstd and Z3.  No `assume`, `admit`, `external_body`,
//! `external`, `assume_specification` or `exec_allows_no_decreases_clause`.
//!
//! # Known gaps
//! * Negative and exists nodes that search for one match at a time or have test
//!   CEs behind them (`rete/search.rs`), with `ExistsMemory::set_support`.
//! * Network-wide uniqueness of block orders across memories
//!   (`validate_block_orders`) and the renumbering in `allocate_block_order`.
//! * Node-level ordering (blockers in fact-assertion order, snapshot.rs:3139);
//!   only insertion order is proved, at memory level.
//! * Node-level `clear`, serde snapshots, and the beta-memory / token-store side
//!   of pass-through tokens.
//! * These are models: nothing here is checked against the compiled Rust.
use vstd::prelude::*;

verus! {

// =====================================================================
// Section 0. Shared abstractions
// =====================================================================

/// Opaque identifiers.  Production `TokenId`/`FactId` are slotmap keys
/// (crates/ferric-rules-core/src/token.rs:22, fact.rs:172); only equality matters.
pub type TokenId = int;

pub type FactId = int;

// ---------------------------------------------------------------------
// OrderedSet<K> (crates/ferric-rules-core/src/ordered_set.rs:15) modelled as
// its abstract value: the insertion-ordered key sequence without duplicates.
// ---------------------------------------------------------------------

/// Models ordered_set.rs:32 `OrderedSet::insert` (append if absent).
pub open spec fn os_insert<K>(s: Seq<K>, k: K) -> Seq<K> {
    if s.contains(k) {
        s
    } else {
        s.push(k)
    }
}

/// Models ordered_set.rs:92 `OrderedSet::remove` (unlink, keep order).
pub open spec fn os_remove<K>(s: Seq<K>, k: K) -> Seq<K> {
    if s.contains(k) {
        s.remove(s.index_of(k))
    } else {
        s
    }
}

/// Models `OrderedSet::iter().next()` (ordered_set.rs:166, 168).
pub open spec fn os_first<K>(s: Seq<K>) -> Option<K> {
    if s.len() > 0 {
        Some(s[0])
    } else {
        None
    }
}

/// `key` is strictly increasing along `s`.
pub open spec fn sorted_by<K>(s: Seq<K>, key: spec_fn(K) -> nat) -> bool {
    forall|i: int, j: int| 0 <= i < j < s.len() ==> key(#[trigger] s[i]) < key(#[trigger] s[j])
}

pub proof fn lemma_os_insert<K>(s: Seq<K>, k: K)
    requires
        s.no_duplicates(),
    ensures
        os_insert(s, k).no_duplicates(),
        forall|x: K| #[trigger] os_insert(s, k).contains(x) <==> (s.contains(x) || x == k),
        os_insert(s, k).len() > 0,
        os_insert(s, k).len() == if s.contains(k) { s.len() as int } else { s.len() + 1 as int },
        s.len() > 0 ==> os_insert(s, k)[0] == s[0],
        s.len() == 0 ==> os_insert(s, k)[0] == k,
        forall|key: spec_fn(K) -> nat|
            sorted_by(s, key) && (forall|x: K| s.contains(x) ==> key(x) < key(k)) ==> #[trigger] sorted_by(
                os_insert(s, k),
                key,
            ),
{
    if !s.contains(k) {
        let t = s.push(k);
        assert(t[t.len() - 1] == k);
        assert forall|x: K| #[trigger] t.contains(x) <==> (s.contains(x) || x == k) by {
            if s.contains(x) {
                let i = choose|i: int| 0 <= i < s.len() && s[i] == x;
                assert(t[i] == x);
            }
            if x == k {
                assert(t[t.len() - 1] == x);
            }
            if t.contains(x) {
                let i = choose|i: int| 0 <= i < t.len() && t[i] == x;
                if i < s.len() {
                    assert(s[i] == x);
                }
            }
        }
        assert forall|key: spec_fn(K) -> nat|
            sorted_by(s, key) && (forall|x: K| s.contains(x) ==> key(x) < key(k)) implies #[trigger] sorted_by(
            t,
            key,
        ) by {
            assert forall|i: int, j: int| 0 <= i < j < t.len() implies key(#[trigger] t[i]) < key(
                #[trigger] t[j],
            ) by {
                if j == s.len() {
                    assert(s.contains(s[i]));
                } else {
                    assert(t[i] == s[i] && t[j] == s[j]);
                }
            }
        }
    }
}

pub proof fn lemma_os_remove<K>(s: Seq<K>, k: K)
    requires
        s.no_duplicates(),
    ensures
        os_remove(s, k).no_duplicates(),
        forall|x: K| #[trigger] os_remove(s, k).contains(x) <==> (s.contains(x) && x != k),
        os_remove(s, k).len() == if s.contains(k) { s.len() - 1 } else { s.len() as int },
        s.len() > 0 && s[0] != k ==> os_remove(s, k)[0] == s[0],
        s.len() > 1 && s[0] == k ==> os_remove(s, k)[0] == s[1],
        forall|key: spec_fn(K) -> nat| sorted_by(s, key) ==> #[trigger] sorted_by(os_remove(s, k), key),
{
    if s.contains(k) {
        let i = s.index_of(k);
        let t = s.remove(i);
        assert(0 <= i < s.len() && s[i] == k);
        assert(t.len() == s.len() - 1);
        assert forall|j: int| 0 <= j < t.len() implies #[trigger] t[j] == (if j < i {
            s[j]
        } else {
            s[j + 1]
        }) by {}
        assert forall|x: K| #[trigger] t.contains(x) <==> (s.contains(x) && x != k) by {
            if t.contains(x) {
                let j = choose|j: int| 0 <= j < t.len() && t[j] == x;
                if j < i {
                    assert(s[j] == x);
                    assert(j != i);
                } else {
                    assert(s[j + 1] == x);
                    assert(j + 1 != i);
                }
            }
            if s.contains(x) && x != k {
                let j = choose|j: int| 0 <= j < s.len() && s[j] == x;
                assert(j != i);
                if j < i {
                    assert(t[j] == x);
                } else {
                    assert(t[j - 1] == x);
                }
            }
        }
        if s.len() > 0 && s[0] == k {
            assert(i == 0);
        }
        if s.len() > 0 && s[0] != k {
            assert(i != 0);
        }
        assert forall|key: spec_fn(K) -> nat| sorted_by(s, key) implies #[trigger] sorted_by(
            t,
            key,
        ) by {
            assert forall|a: int, b: int| 0 <= a < b < t.len() implies key(#[trigger] t[a]) < key(
                #[trigger] t[b],
            ) by {
                let a2 = if a < i {
                    a
                } else {
                    a + 1
                };
                let b2 = if b < i {
                    b
                } else {
                    b + 1
                };
                assert(t[a] == s[a2] && t[b] == s[b2]);
            }
        }
    }
}

// ---------------------------------------------------------------------
// HashMap<K, HashSet<T>> reverse-index idioms used verbatim by several
// production functions.
// ---------------------------------------------------------------------
/// `m.entry(k).or_default().insert(t)`
pub open spec fn link<K, T>(m: Map<K, Set<T>>, k: K, t: T) -> Map<K, Set<T>> {
    m.insert(
        k,
        (if m.contains_key(k) {
            m[k]
        } else {
            Set::empty()
        }).insert(t),
    )
}

/// `if let Some(ts) = m.get_mut(&k) { ts.remove(&t); if ts.is_empty() { m.remove(&k); } }`
/// (negative.rs:132-137, negative.rs:219-224, exists.rs:145-150, exists.rs:217-222).
pub open spec fn unlink<K, T>(m: Map<K, Set<T>>, k: K, t: T) -> Map<K, Set<T>> {
    if m.contains_key(k) {
        let ts = m[k].remove(t);
        if ts.is_empty() {
            m.remove(k)
        } else {
            m.insert(k, ts)
        }
    } else {
        m
    }
}

/// The `for k in ks { unlink(k, t) }` loops of negative.rs:218 / exists.rs:216,
/// as a left fold in iteration order.
pub open spec fn unlink_all<K, T>(m: Map<K, Set<T>>, ks: Seq<K>, t: T) -> Map<K, Set<T>>
    decreases ks.len(),
{
    if ks.len() == 0 {
        m
    } else {
        unlink(unlink_all(m, ks.drop_last(), t), ks.last(), t)
    }
}

pub open spec fn in_rel<K, T>(m: Map<K, Set<T>>, k: K, t: T) -> bool {
    m.contains_key(k) && m[k].contains(t)
}

pub open spec fn no_empty_sets<K, T>(m: Map<K, Set<T>>) -> bool {
    forall|k: K| #[trigger] m.contains_key(k) ==> !m[k].is_empty()
}

pub proof fn lemma_link<K, T>(m: Map<K, Set<T>>, k: K, t: T)
    ensures
        forall|k2: K, t2: T| #[trigger]
            in_rel(link(m, k, t), k2, t2) <==> (in_rel(m, k2, t2) || (k2 == k && t2 == t)),
        no_empty_sets(m) ==> no_empty_sets(link(m, k, t)),
        link(m, k, t).dom() == m.dom().insert(k),
        forall|k2: K| k2 != k && m.contains_key(k2) ==> #[trigger] link(m, k, t)[k2] == m[k2],
        link(m, k, t)[k] == (if m.contains_key(k) {
            m[k]
        } else {
            Set::empty()
        }).insert(t),
{
    let r = link(m, k, t);
    assert(r.dom() =~= m.dom().insert(k));
    assert(r[k].contains(t));
}

pub proof fn lemma_unlink<K, T>(m: Map<K, Set<T>>, k: K, t: T)
    requires
        no_empty_sets(m),
    ensures
        forall|k2: K, t2: T| #[trigger]
            in_rel(unlink(m, k, t), k2, t2) <==> (in_rel(m, k2, t2) && !(k2 == k && t2 == t)),
        no_empty_sets(unlink(m, k, t)),
        forall|k2: K| #[trigger] unlink(m, k, t).contains_key(k2) ==> m.contains_key(k2),
        forall|k2: K|
            k2 != k ==> (#[trigger] unlink(m, k, t).contains_key(k2) == m.contains_key(k2)),
        forall|k2: K| k2 != k && m.contains_key(k2) ==> #[trigger] unlink(m, k, t)[k2] == m[k2],
{
    let r = unlink(m, k, t);
    if m.contains_key(k) {
        let ts = m[k].remove(t);
        if ts.is_empty() {
            assert(r == m.remove(k));
        } else {
            assert(r == m.insert(k, ts));
        }
    } else {
        assert(r == m);
    }
    assert forall|k2: K, t2: T| #[trigger]
        in_rel(r, k2, t2) <==> (in_rel(m, k2, t2) && !(k2 == k && t2 == t)) by {
        if m.contains_key(k) && k2 == k {
            let ts = m[k].remove(t);
            assert(ts.contains(t2) <==> (m[k].contains(t2) && t2 != t));
            if ts.is_empty() {
                assert(!ts.contains(t2));
            }
        }
    }
    assert forall|k2: K| #[trigger] r.contains_key(k2) implies !r[k2].is_empty() by {
        if k2 != k {
            assert(m.contains_key(k2));
        }
    }
}

pub proof fn lemma_unlink_all<K, T>(m: Map<K, Set<T>>, ks: Seq<K>, t: T)
    requires
        no_empty_sets(m),
    ensures
        forall|k2: K, t2: T| #[trigger]
            in_rel(unlink_all(m, ks, t), k2, t2) <==> (in_rel(m, k2, t2) && !(t2 == t && ks.contains(
                k2,
            ))),
        no_empty_sets(unlink_all(m, ks, t)),
        forall|k2: K| #[trigger] unlink_all(m, ks, t).contains_key(k2) ==> m.contains_key(k2),
    decreases ks.len(),
{
    if ks.len() > 0 {
        let prev = unlink_all(m, ks.drop_last(), t);
        lemma_unlink_all(m, ks.drop_last(), t);
        lemma_unlink(prev, ks.last(), t);
        assert forall|k2: K| #[trigger] ks.contains(k2) <==> (ks.drop_last().contains(k2) || k2 == ks.last()) by {
            if ks.contains(k2) {
                let i = choose|i: int| 0 <= i < ks.len() && ks[i] == k2;
                if i < ks.len() - 1 {
                    assert(ks.drop_last()[i] == k2);
                }
            }
            if ks.drop_last().contains(k2) {
                let i = choose|i: int| 0 <= i < ks.drop_last().len() && ks.drop_last()[i] == k2;
                assert(ks[i] == k2);
            }
            if k2 == ks.last() {
                assert(ks[ks.len() - 1] == k2);
            }
        }
    }
}

/// With no empty sets stored, a key is present iff it relates to something.
pub proof fn lemma_dom_has<K, T>(m: Map<K, Set<T>>, k: K)
    requires
        no_empty_sets(m),
    ensures
        m.contains_key(k) <==> exists|t: T| in_rel(m, k, t),
{
    if m.contains_key(k) {
        assert(!m[k].is_empty());
        let t = m[k].choose();
        assert(m[k].contains(t));
        assert(in_rel(m, k, t));
    }
}

// ---------------------------------------------------------------------
// From-scratch views of a ground-truth relation `pairs: Set<(A, B)>`.
// ---------------------------------------------------------------------
/// The from-scratch forward index: each `a` related to something maps to its
/// set of partners.
pub open spec fn scratch_fwd<A, B>(pairs: Set<(A, B)>) -> Map<A, Set<B>> {
    Map::new(
        pairs.map(|pr: (A, B)| pr.0),
        |a: A| pairs.filter(|pr: (A, B)| pr.0 == a).map_by(|pr: (A, B)| pr.1, |b: B| (a, b)),
    )
}

/// The from-scratch reverse index.
pub open spec fn scratch_rev<A, B>(pairs: Set<(A, B)>) -> Map<B, Set<A>> {
    Map::new(
        pairs.map(|pr: (A, B)| pr.1),
        |b: B| pairs.filter(|pr: (A, B)| pr.1 == b).map_by(|pr: (A, B)| pr.0, |a: A| (a, b)),
    )
}

/// A map of sets that stores no empty set and agrees pointwise with `pairs`
/// *is* the from-scratch forward index of `pairs`.
pub proof fn lemma_scratch_fwd<A, B>(m: Map<A, Set<B>>, pairs: Set<(A, B)>)
    requires
        no_empty_sets(m),
        forall|a: A, b: B| #[trigger] pairs.contains((a, b)) <==> in_rel(m, a, b),
    ensures
        m == scratch_fwd(pairs),
        forall|a: A| #[trigger] m.contains_key(a) <==> exists|b: B| pairs.contains((a, b)),
{
    let sf = scratch_fwd(pairs);
    assert forall|a: A| #[trigger] m.contains_key(a) <==> exists|b: B| pairs.contains((a, b)) by {
        lemma_dom_has(m, a);
        if m.contains_key(a) {
            let b = choose|b: B| in_rel(m, a, b);
            assert(pairs.contains((a, b)));
        }
    }
    assert forall|a: A| #[trigger] m.contains_key(a) <==> sf.contains_key(a) by {
        if m.contains_key(a) {
            let b = choose|b: B| pairs.contains((a, b));
            assert(pairs.contains((a, b)) && (a, b).0 == a);
        }
        if sf.contains_key(a) {
            let pr = choose|pr: (A, B)| #![trigger pairs.contains(pr)] pairs.contains(pr) && a == pr.0;
            assert(pairs.contains((pr.0, pr.1)));
        }
    }
    assert(m.dom() =~= sf.dom());
    assert forall|a: A| #[trigger] m.contains_key(a) implies m[a] == sf[a] by {
        let fa = pairs.filter(|pr: (A, B)| pr.0 == a);
        assert(sf[a] == fa.map_by(|pr: (A, B)| pr.1, |b: B| (a, b)));
        assert forall|b: B| m[a].contains(b) <==> sf[a].contains(b) by {
            assert(in_rel(m, a, b) <==> pairs.contains((a, b)));
            assert(fa.contains((a, b)) <==> pairs.contains((a, b)));
        }
        assert(m[a] =~= sf[a]);
    }
    assert(m =~= sf);
}

/// Same for the reverse index.
pub proof fn lemma_scratch_rev<A, B>(m: Map<B, Set<A>>, pairs: Set<(A, B)>)
    requires
        no_empty_sets(m),
        forall|a: A, b: B| #[trigger] pairs.contains((a, b)) <==> in_rel(m, b, a),
    ensures
        m == scratch_rev(pairs),
{
    let sr = scratch_rev(pairs);
    assert forall|b: B| #[trigger] m.contains_key(b) <==> sr.contains_key(b) by {
        lemma_dom_has(m, b);
        if m.contains_key(b) {
            let a = choose|a: A| in_rel(m, b, a);
            assert(pairs.contains((a, b)) && (a, b).1 == b);
        }
        if sr.contains_key(b) {
            let pr = choose|pr: (A, B)| #![trigger pairs.contains(pr)] pairs.contains(pr) && b == pr.1;
            assert(pairs.contains((pr.0, pr.1)));
            assert(in_rel(m, b, pr.0));
        }
    }
    assert(m.dom() =~= sr.dom());
    assert forall|b: B| #[trigger] m.contains_key(b) implies m[b] == sr[b] by {
        let fb = pairs.filter(|pr: (A, B)| pr.1 == b);
        assert(sr[b] == fb.map_by(|pr: (A, B)| pr.0, |a: A| (a, b)));
        assert forall|a: A| m[b].contains(a) <==> sr[b].contains(a) by {
            assert(in_rel(m, b, a) <==> pairs.contains((a, b)));
            assert(fb.contains((a, b)) <==> pairs.contains((a, b)));
        }
        assert(m[b] =~= sr[b]);
    }
    assert(m =~= sr);
}

/// A block-list chronology value not used by any parent of this memory
/// (what rete.rs:563 `allocate_block_order` hands out).
pub open spec fn fresh_order(m: Map<TokenId, u64>, o: u64) -> bool {
    forall|q: TokenId| #[trigger] m.contains_key(q) ==> m[q] != o
}

// =====================================================================
// Section 1. NegativeMemory (crates/ferric-rules-core/src/negative.rs)
// =====================================================================

/// negative.rs:41 `struct NegativeMemory` (the `id` field only feeds error
/// messages and is omitted).  `HashMap` -> `Map`, `HashSet` -> `Set`,
/// `OrderedSet` -> insertion-ordered `Seq` (see `os_*`).
pub struct NegMem {
    pub blocked: Map<TokenId, Seq<FactId>>,
    pub block_order: Map<TokenId, u64>,
    pub fact_to_blocked: Map<FactId, Set<TokenId>>,
    pub unblocked: Map<TokenId, TokenId>,
}

/// negative.rs:66 `NegativeMemory::new`
pub open spec fn neg_new() -> NegMem {
    NegMem {
        blocked: Map::empty(),
        block_order: Map::empty(),
        fact_to_blocked: Map::empty(),
        unblocked: Map::empty(),
    }
}

/// negative.rs:93 `NegativeMemory::add_blocker`
pub open spec fn neg_add_blocker(s: NegMem, p: TokenId, f: FactId, order: u64) -> NegMem {
    // 79-81: the first blocker fixes the block-list position.
    let block_order = if !s.blocked.contains_key(p) {
        s.block_order.insert(p, order)
    } else {
        s.block_order
    };
    // 82-85: self.blocked.entry(p).or_default().insert(f)
    let blockers = if s.blocked.contains_key(p) {
        s.blocked[p]
    } else {
        Seq::<FactId>::empty()
    };
    let blocked = s.blocked.insert(p, os_insert(blockers, f));
    // 86-89: self.fact_to_blocked.entry(f).or_default().insert(p)
    let fact_to_blocked = link(s.fact_to_blocked, f, p);
    NegMem { blocked, block_order, fact_to_blocked, unblocked: s.unblocked }
}

/// negative.rs:112 `NegativeMemory::remove_blocker`; returns `(state, now_unblocked)`.
pub open spec fn neg_remove_blocker(s: NegMem, p: TokenId, f: FactId, replacement_order: u64) -> (
    NegMem,
    bool,
) {
    // 105-115
    let (blocked, block_order, now_unblocked) = if s.blocked.contains_key(p) {
        let was_primary = os_first(s.blocked[p]) == Some(f);  // 106
        let blockers = os_remove(s.blocked[p], f);  // 107
        if blockers.len() == 0 {  // 108 (OrderedSet::is_empty)
            (s.blocked.remove(p), s.block_order.remove(p), true)  // 109-111
        } else if was_primary {
            (s.blocked.insert(p, blockers), s.block_order.insert(p, replacement_order), false)  // 113
        } else {
            (s.blocked.insert(p, blockers), s.block_order, false)
        }
    } else {
        (s.blocked, s.block_order, false)
    };
    // 117-122
    let fact_to_blocked = unlink(s.fact_to_blocked, f, p);
    (NegMem { blocked, block_order, fact_to_blocked, unblocked: s.unblocked }, now_unblocked)
}

/// negative.rs:153 `is_blocked`
pub open spec fn neg_is_blocked(s: NegMem, p: TokenId) -> bool {
    s.blocked.contains_key(p)
}

/// negative.rs:158 `tokens_blocked_by` (the returned SmallVec holds exactly this set).
pub open spec fn neg_tokens_blocked_by(s: NegMem, f: FactId) -> Set<TokenId> {
    if s.fact_to_blocked.contains_key(f) {
        s.fact_to_blocked[f]
    } else {
        Set::empty()
    }
}

/// negative.rs:167 `primary_blocker`
pub open spec fn neg_primary_blocker(s: NegMem, p: TokenId) -> Option<FactId> {
    if s.blocked.contains_key(p) {
        os_first(s.blocked[p])
    } else {
        None
    }
}

/// negative.rs:184 `set_unblocked`
pub open spec fn neg_set_unblocked(s: NegMem, p: TokenId, pt: TokenId) -> NegMem {
    NegMem {
        blocked: s.blocked,
        block_order: s.block_order,
        fact_to_blocked: s.fact_to_blocked,
        unblocked: s.unblocked.insert(p, pt),
    }
}

/// negative.rs:197 `remove_unblocked`; returns `(state, removed pass-through)`.
pub open spec fn neg_remove_unblocked(s: NegMem, p: TokenId) -> (NegMem, Option<TokenId>) {
    (
        NegMem {
            blocked: s.blocked,
            block_order: s.block_order,
            fact_to_blocked: s.fact_to_blocked,
            unblocked: s.unblocked.remove(p),
        },
        s.unblocked.get(p),
    )
}

/// negative.rs:210 `remove_parent_token`
pub open spec fn neg_remove_parent_token(s: NegMem, p: TokenId) -> NegMem {
    let unblocked = s.unblocked.remove(p);  // 196
    let block_order = s.block_order.remove(p);  // 199
    if s.blocked.contains_key(p) {  // 200
        NegMem {
            blocked: s.blocked.remove(p),
            block_order,
            fact_to_blocked: unlink_all(s.fact_to_blocked, s.blocked[p], p),  // 201-208
            unblocked,
        }
    } else {
        NegMem { blocked: s.blocked, block_order, fact_to_blocked: s.fact_to_blocked, unblocked }
    }
}

/// negative.rs:143 `clear`
pub open spec fn neg_clear(s: NegMem) -> NegMem {
    NegMem {
        blocked: Map::empty(),
        block_order: Map::empty(),
        fact_to_blocked: Map::empty(),
        unblocked: Map::empty(),
    }
}

/// negative.rs:231 `is_empty`
pub open spec fn neg_is_empty(s: NegMem) -> bool {
    s.blocked.is_empty() && s.fact_to_blocked.is_empty() && s.unblocked.is_empty()
}

// ----------------------------- invariants -----------------------------
/// Forward index relation: `p` is blocked by `f`.
pub open spec fn neg_fwd(s: NegMem, p: TokenId, f: FactId) -> bool {
    s.blocked.contains_key(p) && s.blocked[p].contains(f)
}

/// Structural invariant maintained by every operation unconditionally
/// (modulo order freshness).
pub open spec fn neg_wf(s: NegMem) -> bool {
    &&& forall|p: TokenId| #[trigger]
        s.blocked.contains_key(p) ==> s.blocked[p].no_duplicates() && s.blocked[p].len() > 0
    &&& s.block_order.dom() == s.blocked.dom()
    &&& s.block_order.is_injective()
    &&& no_empty_sets(s.fact_to_blocked)
    &&& forall|p: TokenId, f: FactId|
        #![trigger neg_fwd(s, p, f)]
        #![trigger in_rel(s.fact_to_blocked, f, p)]
        neg_fwd(s, p, f) <==> in_rel(s.fact_to_blocked, f, p)
}

/// The cross-map protocol invariant: no parent both blocked and unblocked.
pub open spec fn neg_disjoint(s: NegMem) -> bool {
    forall|p: TokenId| #[trigger] s.unblocked.contains_key(p) ==> !s.blocked.contains_key(p)
}

pub open spec fn neg_valid(s: NegMem) -> bool {
    neg_wf(s) && neg_disjoint(s)
}

/// Literal model of negative.rs:276 `validate_consistency` returning `Ok(())`.
pub open spec fn neg_validate_consistency(s: NegMem) -> bool {
    // 250-258
    &&& s.block_order.len() == s.blocked.len()
    &&& forall|p: TokenId| #[trigger] s.blocked.contains_key(p) ==> s.block_order.contains_key(p)
    // 259-264: `unique_orders: HashSet<_>` has one entry per parent
    &&& s.block_order.values().len() == s.block_order.len()
    // 266-280
    &&& forall|p: TokenId| #[trigger]
        s.blocked.contains_key(p) ==> s.blocked[p].len() != 0 && (forall|f: FactId| #[trigger]
            s.blocked[p].contains(f) ==> in_rel(s.fact_to_blocked, f, p))
    // 282-296
    &&& forall|f: FactId| #[trigger]
        s.fact_to_blocked.contains_key(f) ==> !s.fact_to_blocked[f].is_empty() && (forall|
            p: TokenId,
        | #[trigger] s.fact_to_blocked[f].contains(p) ==> neg_fwd(s, p, f))
    // 299-305
    &&& forall|p: TokenId| #[trigger] s.unblocked.contains_key(p) ==> !s.blocked.contains_key(p)
}

pub proof fn lemma_neg_valid_implies_validate(s: NegMem)
    requires
        neg_valid(s),
    ensures
        neg_validate_consistency(s),
{
    s.block_order.lemma_injective_values_len();
    assert forall|p: TokenId| #[trigger] s.blocked.contains_key(p) implies s.blocked[p].len() != 0
        && (forall|f: FactId| #[trigger]
        s.blocked[p].contains(f) ==> in_rel(s.fact_to_blocked, f, p)) by {
        assert forall|f: FactId| #[trigger] s.blocked[p].contains(f) implies in_rel(
            s.fact_to_blocked,
            f,
            p,
        ) by {
            assert(neg_fwd(s, p, f));
        }
    }
    assert forall|f: FactId| #[trigger] s.fact_to_blocked.contains_key(f) implies !s.fact_to_blocked[f].is_empty()
        && (forall|p: TokenId| #[trigger] s.fact_to_blocked[f].contains(p) ==> neg_fwd(s, p, f)) by {
        assert forall|p: TokenId| #[trigger] s.fact_to_blocked[f].contains(p) implies neg_fwd(
            s,
            p,
            f,
        ) by {
            assert(in_rel(s.fact_to_blocked, f, p));
        }
    }
}

pub proof fn lemma_neg_new()
    ensures
        neg_valid(neg_new()),
        neg_is_empty(neg_new()),
{
    let s = neg_new();
    assert(s.block_order.dom() =~= s.blocked.dom());
    assert(s.blocked.dom() =~= Set::empty());
    assert(s.fact_to_blocked.dom() =~= Set::empty());
    assert(s.unblocked.dom() =~= Set::empty());
}

// ------------------------ per-operation lemmas ------------------------
pub proof fn lemma_neg_add_blocker(s: NegMem, p: TokenId, f: FactId, order: u64)
    requires
        neg_wf(s),
        !s.blocked.contains_key(p) ==> fresh_order(s.block_order, order),
    ensures
        ({
            let t = neg_add_blocker(s, p, f, order);
            &&& neg_wf(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) || (q == p && g == f))
            &&& t.unblocked == s.unblocked
            &&& t.blocked.dom() == s.blocked.dom().insert(p)
            &&& forall|q: TokenId| #[trigger]
                s.blocked.contains_key(q) && q != p ==> t.blocked[q] == s.blocked[q]
                    && t.block_order[q] == s.block_order[q]
            &&& t.blocked[p] == os_insert(
                if s.blocked.contains_key(p) {
                    s.blocked[p]
                } else {
                    Seq::empty()
                },
                f,
            )
            &&& t.block_order[p] == if s.blocked.contains_key(p) {
                s.block_order[p]
            } else {
                order
            }
        }),
{
    let t = neg_add_blocker(s, p, f, order);
    let old_b = if s.blocked.contains_key(p) {
        s.blocked[p]
    } else {
        Seq::<FactId>::empty()
    };
    lemma_os_insert(old_b, f);
    lemma_link(s.fact_to_blocked, f, p);
    assert(t.blocked.dom() =~= s.blocked.dom().insert(p));
    assert(t.block_order.dom() =~= t.blocked.dom());
    assert forall|q: TokenId, g: FactId| #[trigger]
        neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) || (q == p && g == f)) by {
        if q == p {
            assert(t.blocked[p].contains(g) <==> (old_b.contains(g) || g == f));
        }
    }
    assert forall|q: TokenId, g: FactId|
        #![trigger neg_fwd(t, q, g)]
        #![trigger in_rel(t.fact_to_blocked, g, q)]
        neg_fwd(t, q, g) <==> in_rel(t.fact_to_blocked, g, q) by {
        assert(neg_fwd(s, q, g) <==> in_rel(s.fact_to_blocked, g, q));
    }
    assert forall|x: TokenId, y: TokenId|
        x != y && t.block_order.dom().contains(x) && t.block_order.dom().contains(
            y,
        ) implies #[trigger] t.block_order[x] != #[trigger] t.block_order[y] by {
        if !s.blocked.contains_key(p) && (x == p || y == p) {
            if x == p {
                assert(s.block_order.contains_key(y));
            } else {
                assert(s.block_order.contains_key(x));
            }
        }
    }
}

pub proof fn lemma_neg_remove_blocker(s: NegMem, p: TokenId, f: FactId, o: u64)
    requires
        neg_wf(s),
        neg_primary_blocker(s, p) == Some(f) && s.blocked[p].len() > 1 ==> fresh_order(
            s.block_order,
            o,
        ),
    ensures
        ({
            let (t, r) = neg_remove_blocker(s, p, f, o);
            &&& neg_wf(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && !(q == p && g == f))
            &&& r == (s.blocked.contains_key(p) && !t.blocked.contains_key(p))
            &&& t.unblocked == s.unblocked
            &&& forall|q: TokenId| #[trigger]
                t.blocked.contains_key(q) ==> s.blocked.contains_key(q)
            &&& forall|q: TokenId| #[trigger]
                s.blocked.contains_key(q) && q != p ==> t.blocked.contains_key(q) && t.blocked[q]
                    == s.blocked[q] && t.block_order[q] == s.block_order[q]
            &&& t.blocked.contains_key(p) ==> t.blocked[p] == os_remove(s.blocked[p], f)
                && t.block_order[p] == if s.blocked[p][0] == f {
                o
            } else {
                s.block_order[p]
            }
        }),
{
    let (t, r) = neg_remove_blocker(s, p, f, o);
    lemma_unlink(s.fact_to_blocked, f, p);
    if s.blocked.contains_key(p) {
        lemma_os_remove(s.blocked[p], f);
        let nb = os_remove(s.blocked[p], f);
        if nb.len() == 0 {
            assert(t.blocked.dom() =~= s.blocked.dom().remove(p));
            assert forall|g: FactId| !s.blocked[p].contains(g) || g == f by {
                if s.blocked[p].contains(g) && g != f {
                    assert(nb.contains(g));
                }
            }
        } else {
            assert(t.blocked.dom() =~= s.blocked.dom());
        }
    } else {
        assert(t.blocked == s.blocked);
    }
    assert(t.block_order.dom() =~= t.blocked.dom());
    assert forall|q: TokenId, g: FactId| #[trigger]
        neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && !(q == p && g == f)) by {
        if q == p && s.blocked.contains_key(p) {
            let nb = os_remove(s.blocked[p], f);
            if nb.len() != 0 {
                assert(t.blocked[p] == nb);
            }
        }
    }
    assert forall|q: TokenId, g: FactId|
        #![trigger neg_fwd(t, q, g)]
        #![trigger in_rel(t.fact_to_blocked, g, q)]
        neg_fwd(t, q, g) <==> in_rel(t.fact_to_blocked, g, q) by {
        assert(neg_fwd(s, q, g) <==> in_rel(s.fact_to_blocked, g, q));
    }
    assert forall|x: TokenId, y: TokenId|
        x != y && t.block_order.dom().contains(x) && t.block_order.dom().contains(
            y,
        ) implies #[trigger] t.block_order[x] != #[trigger] t.block_order[y] by {
        assert(s.block_order.contains_key(x) && s.block_order.contains_key(y));
        if x == p && s.blocked[p][0] == f {
            assert(s.blocked[p].len() > 1);
            assert(s.block_order.contains_key(y));
        } else if y == p && s.blocked[p][0] == f {
            assert(s.blocked[p].len() > 1);
            assert(s.block_order.contains_key(x));
        }
    }
}

pub proof fn lemma_neg_remove_parent_token(s: NegMem, p: TokenId)
    requires
        neg_wf(s),
    ensures
        ({
            let t = neg_remove_parent_token(s, p);
            &&& neg_wf(t)
            &&& neg_disjoint(s) ==> neg_disjoint(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && q != p)
            // all bookkeeping for `p` is gone ...
            &&& !t.blocked.contains_key(p)
            &&& !t.block_order.contains_key(p)
            &&& !t.unblocked.contains_key(p)
            &&& forall|g: FactId| !(#[trigger] in_rel(t.fact_to_blocked, g, p))
            // ... and nothing else changed.
            &&& forall|q: TokenId| #[trigger]
                s.blocked.contains_key(q) && q != p ==> t.blocked.contains_key(q) && t.blocked[q]
                    == s.blocked[q] && t.block_order[q] == s.block_order[q]
            &&& forall|q: TokenId| #[trigger] t.blocked.contains_key(q) ==> s.blocked.contains_key(q)
            &&& t.unblocked == s.unblocked.remove(p)
        }),
{
    let t = neg_remove_parent_token(s, p);
    if s.blocked.contains_key(p) {
        lemma_unlink_all(s.fact_to_blocked, s.blocked[p], p);
        assert forall|q: TokenId, g: FactId|
            #![trigger neg_fwd(t, q, g)]
            #![trigger in_rel(t.fact_to_blocked, g, q)]
            neg_fwd(t, q, g) <==> in_rel(t.fact_to_blocked, g, q) by {
            assert(neg_fwd(s, q, g) <==> in_rel(s.fact_to_blocked, g, q));
            if q == p {
                assert(in_rel(s.fact_to_blocked, g, p) ==> s.blocked[p].contains(g));
            }
        }
        assert forall|g: FactId| !(#[trigger] in_rel(t.fact_to_blocked, g, p)) by {
            assert(in_rel(s.fact_to_blocked, g, p) ==> neg_fwd(s, p, g));
        }
        assert(t.blocked.dom() =~= s.blocked.dom().remove(p));
    } else {
        assert forall|g: FactId| !(#[trigger] in_rel(t.fact_to_blocked, g, p)) by {
            assert(in_rel(s.fact_to_blocked, g, p) ==> neg_fwd(s, p, g));
        }
    }
    assert(t.block_order.dom() =~= t.blocked.dom());
}

pub proof fn lemma_neg_clear(s: NegMem)
    ensures
        neg_valid(neg_clear(s)),
        neg_is_empty(neg_clear(s)),
        neg_clear(s) == neg_new(),
{
    lemma_neg_new();
}

/// Callers pass a dummy order (0) where it cannot be used: rete.rs:2095 adds a
/// blocker to an already blocked parent; rete.rs:2158 removes a nonprimary
/// blocker.  Both are order-independent.
pub proof fn lemma_neg_order_irrelevant(s: NegMem, p: TokenId, f: FactId, o1: u64, o2: u64)
    requires
        neg_wf(s),
    ensures
        s.blocked.contains_key(p) ==> neg_add_blocker(s, p, f, o1) == neg_add_blocker(s, p, f, o2),
        neg_primary_blocker(s, p) != Some(f) ==> neg_remove_blocker(s, p, f, o1)
            == neg_remove_blocker(s, p, f, o2),
{
}

// ------------------- ground truth and refinement ----------------------
/// Abstract ground truth: the live (parent, blocker) pairs, each stamped with
/// the logical time at which it was (first) recorded.
pub struct NegAbs {
    pub pairs: Map<(TokenId, FactId), nat>,
    pub clock: nat,
}

pub open spec fn neg_abs_new() -> NegAbs {
    NegAbs { pairs: Map::empty(), clock: 0 }
}

pub open spec fn neg_abs_add(a: NegAbs, p: TokenId, f: FactId) -> NegAbs {
    if a.pairs.contains_key((p, f)) {
        a
    } else {
        NegAbs { pairs: a.pairs.insert((p, f), a.clock), clock: a.clock + 1 }
    }
}

pub open spec fn neg_abs_remove(a: NegAbs, p: TokenId, f: FactId) -> NegAbs {
    NegAbs { pairs: a.pairs.remove((p, f)), clock: a.clock }
}

pub open spec fn neg_abs_remove_parent(a: NegAbs, p: TokenId) -> NegAbs {
    NegAbs {
        pairs: Map::new(
            a.pairs.dom().filter(|pr: (TokenId, FactId)| pr.0 != p),
            |pr: (TokenId, FactId)| a.pairs[pr],
        ),
        clock: a.clock,
    }
}

pub open spec fn neg_abs_clear(a: NegAbs) -> NegAbs {
    NegAbs { pairs: Map::empty(), clock: a.clock }
}

pub open spec fn neg_stamp(a: NegAbs, p: TokenId) -> spec_fn(FactId) -> nat {
    |g: FactId| a.pairs[(p, g)]
}

/// The concrete memory represents the ground truth: the forward index holds
/// exactly the live pairs, each blocker list is ordered oldest first.
pub open spec fn neg_refines(s: NegMem, a: NegAbs) -> bool {
    &&& forall|p: TokenId, f: FactId|
        #![trigger a.pairs.contains_key((p, f))]
        #![trigger neg_fwd(s, p, f)]
        a.pairs.contains_key((p, f)) <==> neg_fwd(s, p, f)
    &&& forall|pr: (TokenId, FactId)| #[trigger] a.pairs.contains_key(pr) ==> a.pairs[pr] < a.clock
    &&& forall|p: TokenId| #[trigger]
        s.blocked.contains_key(p) ==> sorted_by(s.blocked[p], neg_stamp(a, p))
}

/// The forward index viewed as plain sets.
pub open spec fn neg_fwd_view(s: NegMem) -> Map<TokenId, Set<FactId>> {
    Map::new(s.blocked.dom(), |p: TokenId| s.blocked[p].to_set())
}

/// THEOREM (from-scratch equality): both indexes equal the values computed
/// from scratch from the ground-truth pair set.
pub proof fn lemma_neg_from_scratch(s: NegMem, a: NegAbs)
    requires
        neg_wf(s),
        neg_refines(s, a),
    ensures
        neg_fwd_view(s) == scratch_fwd(a.pairs.dom()),
        s.fact_to_blocked == scratch_rev(a.pairs.dom()),
        forall|p: TokenId| #[trigger]
            s.blocked.contains_key(p) <==> scratch_fwd(a.pairs.dom()).contains_key(p),
{
    let v = neg_fwd_view(s);
    assert forall|p: TokenId| #[trigger] v.contains_key(p) implies !v[p].is_empty() by {
        assert(v[p].contains(s.blocked[p][0]));
    }
    assert forall|p: TokenId, f: FactId| #[trigger]
        a.pairs.dom().contains((p, f)) <==> in_rel(v, p, f) by {
        assert(a.pairs.contains_key((p, f)) <==> neg_fwd(s, p, f));
    }
    lemma_scratch_fwd(v, a.pairs.dom());
    assert forall|p: TokenId, f: FactId| #[trigger]
        a.pairs.dom().contains((p, f)) <==> in_rel(s.fact_to_blocked, f, p) by {
        assert(a.pairs.contains_key((p, f)) <==> neg_fwd(s, p, f));
        assert(neg_fwd(s, p, f) <==> in_rel(s.fact_to_blocked, f, p));
    }
    lemma_scratch_rev(s.fact_to_blocked, a.pairs.dom());
}

/// THEOREM (primary = oldest surviving blocker, negative.rs:165-168).
pub proof fn lemma_neg_primary_is_oldest(s: NegMem, a: NegAbs, p: TokenId)
    requires
        neg_wf(s),
        neg_refines(s, a),
        s.blocked.contains_key(p),
    ensures
        neg_primary_blocker(s, p) == Some(s.blocked[p][0]),
        a.pairs.contains_key((p, s.blocked[p][0])),
        forall|g: FactId|
            a.pairs.contains_key((p, g)) && g != s.blocked[p][0] ==> a.pairs[(p, s.blocked[p][0])]
                < #[trigger] a.pairs[(p, g)],
{
    let b = s.blocked[p];
    assert(neg_fwd(s, p, b[0]));
    assert forall|g: FactId|
        a.pairs.contains_key((p, g)) && g != b[0] implies a.pairs[(p, b[0])] < #[trigger] a.pairs[(
        p,
        g,
    )] by {
        assert(neg_fwd(s, p, g));
        let j = choose|j: int| 0 <= j < b.len() && b[j] == g;
        assert(j != 0);
        assert(sorted_by(b, neg_stamp(a, p)));
        assert(neg_stamp(a, p)(b[0]) < neg_stamp(a, p)(b[j]));
    }
}

pub proof fn lemma_neg_refines_add(s: NegMem, a: NegAbs, p: TokenId, f: FactId, o: u64)
    requires
        neg_wf(s),
        neg_refines(s, a),
        !s.blocked.contains_key(p) ==> fresh_order(s.block_order, o),
    ensures
        neg_refines(neg_add_blocker(s, p, f, o), neg_abs_add(a, p, f)),
{
    let t = neg_add_blocker(s, p, f, o);
    let b = neg_abs_add(a, p, f);
    lemma_neg_add_blocker(s, p, f, o);
    assert forall|q: TokenId, g: FactId|
        #![trigger b.pairs.contains_key((q, g))]
        #![trigger neg_fwd(t, q, g)]
        b.pairs.contains_key((q, g)) <==> neg_fwd(t, q, g) by {
        assert(a.pairs.contains_key((q, g)) <==> neg_fwd(s, q, g));
    }
    assert forall|q: TokenId| #[trigger] t.blocked.contains_key(q) implies sorted_by(
        t.blocked[q],
        neg_stamp(b, q),
    ) by {
        if q != p {
            let sq = s.blocked[q];
            assert(sorted_by(sq, neg_stamp(a, q)));
            assert forall|i: int, j: int| 0 <= i < j < sq.len() implies neg_stamp(b, q)(
                #[trigger] sq[i],
            ) < neg_stamp(b, q)(#[trigger] sq[j]) by {
                assert(neg_stamp(a, q)(sq[i]) < neg_stamp(a, q)(sq[j]));
            }
        } else if a.pairs.contains_key((p, f)) {
            assert(neg_fwd(s, p, f));
            assert(t.blocked[p] == s.blocked[p]);
            assert(sorted_by(s.blocked[p], neg_stamp(a, p)));
        } else {
            let ob = if s.blocked.contains_key(p) {
                s.blocked[p]
            } else {
                Seq::<FactId>::empty()
            };
            lemma_os_insert(ob, f);
            assert(!ob.contains(f)) by {
                if ob.contains(f) {
                    assert(neg_fwd(s, p, f));
                }
            }
            assert forall|i: int, j: int| 0 <= i < j < ob.len() implies neg_stamp(b, p)(
                #[trigger] ob[i],
            ) < neg_stamp(b, p)(#[trigger] ob[j]) by {
                assert(sorted_by(ob, neg_stamp(a, p)));
                assert(neg_stamp(a, p)(ob[i]) < neg_stamp(a, p)(ob[j]));
                assert(ob.contains(ob[i]) && ob.contains(ob[j]));
            }
            assert forall|x: FactId| ob.contains(x) implies neg_stamp(b, p)(x) < neg_stamp(b, p)(
                f,
            ) by {
                assert(neg_fwd(s, p, x));
                assert(a.pairs.contains_key((p, x)));
            }
            assert(sorted_by(ob, neg_stamp(b, p)));
            assert(sorted_by(os_insert(ob, f), neg_stamp(b, p)));
        }
    }
}

pub proof fn lemma_neg_refines_remove(s: NegMem, a: NegAbs, p: TokenId, f: FactId, o: u64)
    requires
        neg_wf(s),
        neg_refines(s, a),
        neg_primary_blocker(s, p) == Some(f) && s.blocked[p].len() > 1 ==> fresh_order(
            s.block_order,
            o,
        ),
    ensures
        neg_refines(neg_remove_blocker(s, p, f, o).0, neg_abs_remove(a, p, f)),
{
    let t = neg_remove_blocker(s, p, f, o).0;
    let b = neg_abs_remove(a, p, f);
    lemma_neg_remove_blocker(s, p, f, o);
    assert forall|q: TokenId, g: FactId|
        #![trigger b.pairs.contains_key((q, g))]
        #![trigger neg_fwd(t, q, g)]
        b.pairs.contains_key((q, g)) <==> neg_fwd(t, q, g) by {
        assert(a.pairs.contains_key((q, g)) <==> neg_fwd(s, q, g));
    }
    assert forall|q: TokenId| #[trigger] t.blocked.contains_key(q) implies sorted_by(
        t.blocked[q],
        neg_stamp(b, q),
    ) by {
        let sq = s.blocked[q];
        assert(sorted_by(sq, neg_stamp(a, q)));
        let tq = t.blocked[q];
        if q == p {
            lemma_os_remove(sq, f);
            assert(sorted_by(tq, neg_stamp(a, q)));
        }
        assert forall|i: int, j: int| 0 <= i < j < tq.len() implies neg_stamp(b, q)(
            #[trigger] tq[i],
        ) < neg_stamp(b, q)(#[trigger] tq[j]) by {
            assert(sorted_by(tq, neg_stamp(a, q)));
            assert(neg_stamp(a, q)(tq[i]) < neg_stamp(a, q)(tq[j]));
            assert(tq.contains(tq[i]) && tq.contains(tq[j]));
            assert(neg_fwd(t, q, tq[i]) && neg_fwd(t, q, tq[j]));
        }
    }
}

pub proof fn lemma_neg_refines_remove_parent(s: NegMem, a: NegAbs, p: TokenId)
    requires
        neg_wf(s),
        neg_refines(s, a),
    ensures
        neg_refines(neg_remove_parent_token(s, p), neg_abs_remove_parent(a, p)),
{
    let t = neg_remove_parent_token(s, p);
    let b = neg_abs_remove_parent(a, p);
    lemma_neg_remove_parent_token(s, p);
    assert forall|q: TokenId, g: FactId|
        #![trigger b.pairs.contains_key((q, g))]
        #![trigger neg_fwd(t, q, g)]
        b.pairs.contains_key((q, g)) <==> neg_fwd(t, q, g) by {
        assert(a.pairs.contains_key((q, g)) <==> neg_fwd(s, q, g));
    }
    assert forall|q: TokenId| #[trigger] t.blocked.contains_key(q) implies sorted_by(
        t.blocked[q],
        neg_stamp(b, q),
    ) by {
        let sq = s.blocked[q];
        assert(sorted_by(sq, neg_stamp(a, q)));
        assert forall|i: int, j: int| 0 <= i < j < sq.len() implies neg_stamp(b, q)(
            #[trigger] sq[i],
        ) < neg_stamp(b, q)(#[trigger] sq[j]) by {
            assert(neg_stamp(a, q)(sq[i]) < neg_stamp(a, q)(sq[j]));
            assert(sq.contains(sq[i]) && sq.contains(sq[j]));
            assert(neg_fwd(s, q, sq[i]) && neg_fwd(s, q, sq[j]));
        }
    }
}

// ------------------- arbitrary operation sequences ---------------------
pub enum NegOp {
    AddBlocker(TokenId, FactId, u64),
    RemoveBlocker(TokenId, FactId, u64),
    SetUnblocked(TokenId, TokenId),
    RemoveUnblocked(TokenId),
    RemoveParentToken(TokenId),
    Clear,
}

pub open spec fn neg_step(s: NegMem, op: NegOp) -> NegMem {
    match op {
        NegOp::AddBlocker(p, f, o) => neg_add_blocker(s, p, f, o),
        NegOp::RemoveBlocker(p, f, o) => neg_remove_blocker(s, p, f, o).0,
        NegOp::SetUnblocked(p, pt) => neg_set_unblocked(s, p, pt),
        NegOp::RemoveUnblocked(p) => neg_remove_unblocked(s, p).0,
        NegOp::RemoveParentToken(p) => neg_remove_parent_token(s, p),
        NegOp::Clear => neg_clear(s),
    }
}

pub open spec fn neg_abs_step(a: NegAbs, op: NegOp) -> NegAbs {
    match op {
        NegOp::AddBlocker(p, f, _) => neg_abs_add(a, p, f),
        NegOp::RemoveBlocker(p, f, _) => neg_abs_remove(a, p, f),
        NegOp::RemoveParentToken(p) => neg_abs_remove_parent(a, p),
        NegOp::Clear => neg_abs_clear(a),
        _ => a,
    }
}

/// Caller obligations, discharged by the rete.rs call sites (see Section 4):
/// a parent gains blockers only after its pass-through entry is removed
/// (rete.rs:2102) or when it has none (rete.rs:1998);
/// it is marked unblocked only when it has no blockers (`pass_on`, rete.rs:2310);
/// every block-list position that is actually stored comes from
/// `allocate_block_order` (rete.rs:1995, 2161, 2336).
pub open spec fn neg_pre(s: NegMem, op: NegOp) -> bool {
    match op {
        NegOp::AddBlocker(p, f, o) => !s.unblocked.contains_key(p) && (!s.blocked.contains_key(p)
            ==> fresh_order(s.block_order, o)),
        NegOp::RemoveBlocker(p, f, o) => neg_primary_blocker(s, p) == Some(f) && s.blocked[p].len()
            > 1 ==> fresh_order(s.block_order, o),
        NegOp::SetUnblocked(p, _) => !s.blocked.contains_key(p),
        _ => true,
    }
}

pub open spec fn neg_run(ops: Seq<NegOp>) -> NegMem
    decreases ops.len(),
{
    if ops.len() == 0 {
        neg_new()
    } else {
        neg_step(neg_run(ops.drop_last()), ops.last())
    }
}

pub open spec fn neg_abs_run(ops: Seq<NegOp>) -> NegAbs
    decreases ops.len(),
{
    if ops.len() == 0 {
        neg_abs_new()
    } else {
        neg_abs_step(neg_abs_run(ops.drop_last()), ops.last())
    }
}

pub open spec fn neg_admissible(ops: Seq<NegOp>) -> bool
    decreases ops.len(),
{
    ops.len() == 0 || (neg_admissible(ops.drop_last()) && neg_pre(
        neg_run(ops.drop_last()),
        ops.last(),
    ))
}

/// One step preserves validity and refinement; `remove_blocker` reports
/// `now_unblocked` exactly when the parent's ground-truth blocker set goes
/// from non-empty to empty.
pub proof fn lemma_neg_step(s: NegMem, a: NegAbs, op: NegOp)
    requires
        neg_valid(s),
        neg_refines(s, a),
        neg_pre(s, op),
    ensures
        neg_valid(neg_step(s, op)),
        neg_refines(neg_step(s, op), neg_abs_step(a, op)),
        op is RemoveBlocker ==> ({
            let (p, f, o) = (
                op->RemoveBlocker_0,
                op->RemoveBlocker_1,
                op->RemoveBlocker_2,
            );
            neg_remove_blocker(s, p, f, o).1 == (scratch_fwd(a.pairs.dom()).contains_key(p)
                && !scratch_fwd(neg_abs_step(a, op).pairs.dom()).contains_key(p))
        }),
{
    match op {
        NegOp::AddBlocker(p, f, o) => {
            lemma_neg_add_blocker(s, p, f, o);
            lemma_neg_refines_add(s, a, p, f, o);
        },
        NegOp::RemoveBlocker(p, f, o) => {
            lemma_neg_remove_blocker(s, p, f, o);
            lemma_neg_refines_remove(s, a, p, f, o);
            let t = neg_step(s, op);
            lemma_neg_remove_blocker(s, p, f, o);
            lemma_neg_from_scratch(s, a);
            assert(neg_wf(t));
            lemma_neg_from_scratch(t, neg_abs_step(a, op));
        },
        NegOp::SetUnblocked(p, pt) => {
            let t = neg_step(s, op);
            assert forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> neg_fwd(s, q, g) by {}
        },
        NegOp::RemoveUnblocked(p) => {
            let t = neg_step(s, op);
            assert forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> neg_fwd(s, q, g) by {}
        },
        NegOp::RemoveParentToken(p) => {
            lemma_neg_remove_parent_token(s, p);
            lemma_neg_refines_remove_parent(s, a, p);
        },
        NegOp::Clear => {
            lemma_neg_clear(s);
        },
    }
}

/// THEOREM (NegativeMemory, arbitrary finite operation sequences): starting
/// from `new()`, after any admissible sequence the memory passes
/// `validate_consistency`, refines the ground truth (oldest-first blocker
/// lists), and both indexes equal their from-scratch values.
pub proof fn theorem_neg_sequences(ops: Seq<NegOp>)
    requires
        neg_admissible(ops),
    ensures
        ({
            let s = neg_run(ops);
            let a = neg_abs_run(ops);
            &&& neg_valid(s)
            &&& neg_validate_consistency(s)
            &&& neg_refines(s, a)
            &&& neg_fwd_view(s) == scratch_fwd(a.pairs.dom())
            &&& s.fact_to_blocked == scratch_rev(a.pairs.dom())
        }),
    decreases ops.len(),
{
    if ops.len() == 0 {
        lemma_neg_new();
    } else {
        theorem_neg_sequences(ops.drop_last());
        lemma_neg_step(neg_run(ops.drop_last()), neg_abs_run(ops.drop_last()), ops.last());
    }
    lemma_neg_valid_implies_validate(neg_run(ops));
    lemma_neg_from_scratch(neg_run(ops), neg_abs_run(ops));
}

// =====================================================================
// Section 2. ExistsMemory (crates/ferric-rules-core/src/exists.rs)
// =====================================================================

/// exists.rs:45 `struct ExistsMemory` (`id` and the order of supports omitted).
pub struct ExMem {
    pub support: Map<TokenId, Set<FactId>>,
    pub satisfied: Map<TokenId, TokenId>,
    pub fact_to_parents: Map<FactId, Set<TokenId>>,
}

/// exists.rs:67 `ExistsMemory::new`
pub open spec fn ex_new() -> ExMem {
    ExMem { support: Map::empty(), satisfied: Map::empty(), fact_to_parents: Map::empty() }
}

/// exists.rs:160 `support_count`: `support.get(p).map_or(0, OrderedSet::len)`.
pub open spec fn ex_support_count(s: ExMem, p: TokenId) -> nat {
    if s.support.contains_key(p) {
        s.support[p].len()
    } else {
        0
    }
}

/// exists.rs:106 `add_support`; returns `(state, new count)`.
pub open spec fn ex_add_support(s: ExMem, p: TokenId, f: FactId) -> (ExMem, nat) {
    let support = link(s.support, p, f);
    let fact_to_parents = link(s.fact_to_parents, f, p);
    let t = ExMem { support, satisfied: s.satisfied, fact_to_parents };
    (t, ex_support_count(t, p))
}

/// exists.rs:125 `remove_support`; returns `(state, (new_count, was_removed))`.
pub open spec fn ex_remove_support(s: ExMem, p: TokenId, f: FactId) -> (ExMem, (nat, bool)) {
    // was_removed = facts.remove(&f)
    let was_removed = s.support.contains_key(p) && s.support[p].contains(f);
    let support = unlink(s.support, p, f);
    let fact_to_parents = unlink(s.fact_to_parents, f, p);
    let t = ExMem { support, satisfied: s.satisfied, fact_to_parents };
    (t, (ex_support_count(t, p), was_removed))
}

/// exists.rs:174 `parents_supported_by` (the Vec holds exactly this set).
pub open spec fn ex_parents_supported_by(s: ExMem, f: FactId) -> Set<TokenId> {
    if s.fact_to_parents.contains_key(f) {
        s.fact_to_parents[f]
    } else {
        Set::empty()
    }
}

/// exists.rs:182 `set_satisfied`
pub open spec fn ex_set_satisfied(s: ExMem, p: TokenId, pt: TokenId) -> ExMem {
    ExMem {
        support: s.support,
        satisfied: s.satisfied.insert(p, pt),
        fact_to_parents: s.fact_to_parents,
    }
}

/// exists.rs:195 `remove_satisfied`
pub open spec fn ex_remove_satisfied(s: ExMem, p: TokenId) -> (ExMem, Option<TokenId>) {
    (
        ExMem {
            support: s.support,
            satisfied: s.satisfied.remove(p),
            fact_to_parents: s.fact_to_parents,
        },
        s.satisfied.get(p),
    )
}

/// exists.rs:206 `remove_parent_token`.  The `for fact_id in &facts` loop visits the
/// supports from the oldest on; `to_seq()` is an arbitrary enumeration and
/// `lemma_unlink_all` holds for every order.
pub open spec fn ex_remove_parent_token(s: ExMem, p: TokenId) -> ExMem {
    let satisfied = s.satisfied.remove(p);
    if s.support.contains_key(p) {
        ExMem {
            support: s.support.remove(p),
            satisfied,
            fact_to_parents: unlink_all(s.fact_to_parents, s.support[p].to_seq(), p),
        }
    } else {
        ExMem { support: s.support, satisfied, fact_to_parents: s.fact_to_parents }
    }
}

/// exists.rs:228 `clear`
pub open spec fn ex_clear(s: ExMem) -> ExMem {
    ex_new()
}

/// exists.rs:237 `is_empty`
pub open spec fn ex_is_empty(s: ExMem) -> bool {
    s.support.is_empty() && s.satisfied.is_empty() && s.fact_to_parents.is_empty()
}

// ----------------------------- invariants -----------------------------
pub open spec fn ex_wf(s: ExMem) -> bool {
    &&& no_empty_sets(s.support)
    &&& no_empty_sets(s.fact_to_parents)
    &&& forall|p: TokenId, f: FactId|
        #![trigger in_rel(s.support, p, f)]
        #![trigger in_rel(s.fact_to_parents, f, p)]
        in_rel(s.support, p, f) <==> in_rel(s.fact_to_parents, f, p)
}

/// Check 2 of validate_consistency (satisfied parents are supported); this
/// is the caller's protocol obligation (Section 5).
pub open spec fn ex_sat_supported(s: ExMem) -> bool {
    forall|p: TokenId| #[trigger] s.satisfied.contains_key(p) ==> s.support.contains_key(p)
}

pub open spec fn ex_valid(s: ExMem) -> bool {
    ex_wf(s) && ex_sat_supported(s)
}

/// Literal model of exists.rs:250 `validate_consistency` returning `Ok(())`, without the
/// checks of `support_order`.
pub open spec fn ex_validate_consistency(s: ExMem) -> bool {
    // forward and reverse indexes agree, and no support set is empty
    &&& forall|p: TokenId| #[trigger]
        s.support.contains_key(p) ==> !s.support[p].is_empty() && (forall|f: FactId| #[trigger]
            s.support[p].contains(f) ==> in_rel(s.fact_to_parents, f, p))
    // the same from the other side
    &&& forall|f: FactId| #[trigger]
        s.fact_to_parents.contains_key(f) ==> !s.fact_to_parents[f].is_empty() && (forall|
            p: TokenId,
        | #[trigger] s.fact_to_parents[f].contains(p) ==> in_rel(s.support, p, f))
    // a satisfied parent is supported
    &&& forall|p: TokenId| #[trigger] s.satisfied.contains_key(p) ==> ex_support_count(s, p) > 0
}

pub proof fn lemma_ex_valid_implies_validate(s: ExMem)
    requires
        ex_valid(s),
    ensures
        ex_validate_consistency(s),
{
    assert forall|p: TokenId| #[trigger] s.support.contains_key(p) implies !s.support[p].is_empty()
        && (forall|f: FactId| #[trigger]
        s.support[p].contains(f) ==> in_rel(s.fact_to_parents, f, p)) by {
        assert forall|f: FactId| #[trigger] s.support[p].contains(f) implies in_rel(
            s.fact_to_parents,
            f,
            p,
        ) by {
            assert(in_rel(s.support, p, f));
        }
    }
    assert forall|f: FactId| #[trigger] s.fact_to_parents.contains_key(f) implies !s.fact_to_parents[f].is_empty()
        && (forall|p: TokenId| #[trigger] s.fact_to_parents[f].contains(p) ==> in_rel(s.support, p, f)) by {
        assert forall|p: TokenId| #[trigger] s.fact_to_parents[f].contains(p) implies in_rel(
            s.support,
            p,
            f,
        ) by {
            assert(in_rel(s.fact_to_parents, f, p));
        }
    }
    assert forall|p: TokenId| #[trigger] s.satisfied.contains_key(p) implies ex_support_count(s, p)
        > 0 by {
        vstd::set_lib::lemma_set_empty_equivalency_len(s.support[p]);
    }
}

pub proof fn lemma_ex_new()
    ensures
        ex_valid(ex_new()),
        ex_is_empty(ex_new()),
{
    let s = ex_new();
    assert(s.support.dom() =~= Set::empty());
    assert(s.fact_to_parents.dom() =~= Set::empty());
    assert(s.satisfied.dom() =~= Set::empty());
}

/// support_count is the size of the parent's support set, and positive
/// exactly when the parent has support.
pub proof fn lemma_ex_count(s: ExMem, p: TokenId)
    requires
        ex_wf(s),
    ensures
        ex_support_count(s, p) > 0 <==> s.support.contains_key(p),
        ex_support_count(s, p) > 0 <==> exists|f: FactId| in_rel(s.support, p, f),
{
    if s.support.contains_key(p) {
        vstd::set_lib::lemma_set_empty_equivalency_len(s.support[p]);
    }
    lemma_dom_has(s.support, p);
}

pub proof fn lemma_ex_add_support(s: ExMem, p: TokenId, f: FactId)
    requires
        ex_wf(s),
    ensures
        ({
            let (t, c) = ex_add_support(s, p, f);
            &&& ex_wf(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) || (q == p && g == f))
            &&& t.satisfied == s.satisfied
            &&& c == ex_support_count(t, p)
            &&& c > 0
            &&& t.support.dom() == s.support.dom().insert(p)
            &&& forall|q: TokenId| #[trigger]
                s.support.contains_key(q) && q != p ==> t.support[q] == s.support[q]
        }),
{
    let (t, c) = ex_add_support(s, p, f);
    lemma_link(s.support, p, f);
    lemma_link(s.fact_to_parents, f, p);
    assert forall|q: TokenId, g: FactId|
        #![trigger in_rel(t.support, q, g)]
        #![trigger in_rel(t.fact_to_parents, g, q)]
        in_rel(t.support, q, g) <==> in_rel(t.fact_to_parents, g, q) by {
        assert(in_rel(s.support, q, g) <==> in_rel(s.fact_to_parents, g, q));
    }
    lemma_ex_count(t, p);
    assert(in_rel(t.support, p, f));
}

pub proof fn lemma_ex_remove_support(s: ExMem, p: TokenId, f: FactId)
    requires
        ex_wf(s),
    ensures
        ({
            let (t, (c, removed)) = ex_remove_support(s, p, f);
            &&& ex_wf(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) && !(q == p && g == f))
            &&& t.satisfied == s.satisfied
            &&& removed == in_rel(s.support, p, f)
            &&& c == ex_support_count(t, p)
            &&& forall|q: TokenId| #[trigger] t.support.contains_key(q) ==> s.support.contains_key(q)
            &&& forall|q: TokenId| #[trigger]
                s.support.contains_key(q) && q != p ==> t.support.contains_key(q) && t.support[q]
                    == s.support[q]
        }),
{
    let (t, (c, removed)) = ex_remove_support(s, p, f);
    lemma_unlink(s.support, p, f);
    lemma_unlink(s.fact_to_parents, f, p);
    assert forall|q: TokenId, g: FactId|
        #![trigger in_rel(t.support, q, g)]
        #![trigger in_rel(t.fact_to_parents, g, q)]
        in_rel(t.support, q, g) <==> in_rel(t.fact_to_parents, g, q) by {
        assert(in_rel(s.support, q, g) <==> in_rel(s.fact_to_parents, g, q));
    }
}

pub proof fn lemma_ex_remove_parent_token(s: ExMem, p: TokenId)
    requires
        ex_wf(s),
    ensures
        ({
            let t = ex_remove_parent_token(s, p);
            &&& ex_wf(t)
            &&& ex_sat_supported(s) ==> ex_sat_supported(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) && q != p)
            // all bookkeeping for `p` is gone ...
            &&& !t.support.contains_key(p)
            &&& !t.satisfied.contains_key(p)
            &&& forall|g: FactId| !(#[trigger] in_rel(t.fact_to_parents, g, p))
            // ... and nothing else changed.
            &&& forall|q: TokenId| #[trigger]
                s.support.contains_key(q) && q != p ==> t.support.contains_key(q) && t.support[q]
                    == s.support[q]
            &&& forall|q: TokenId| #[trigger] t.support.contains_key(q) ==> s.support.contains_key(q)
            &&& t.satisfied == s.satisfied.remove(p)
        }),
{
    let t = ex_remove_parent_token(s, p);
    if s.support.contains_key(p) {
        let fs = s.support[p].to_seq();
        lemma_unlink_all(s.fact_to_parents, fs, p);
        s.support[p].lemma_to_seq_to_set_id();
        assert(fs.to_set() =~= s.support[p]);
        assert forall|q: TokenId, g: FactId|
            #![trigger in_rel(t.support, q, g)]
            #![trigger in_rel(t.fact_to_parents, g, q)]
            in_rel(t.support, q, g) <==> in_rel(t.fact_to_parents, g, q) by {
            assert(in_rel(s.support, q, g) <==> in_rel(s.fact_to_parents, g, q));
            if q == p {
                assert(in_rel(s.fact_to_parents, g, p) ==> fs.to_set().contains(g));
            }
        }
        assert forall|g: FactId| !(#[trigger] in_rel(t.fact_to_parents, g, p)) by {
            assert(in_rel(s.fact_to_parents, g, p) ==> in_rel(s.support, p, g));
            assert(in_rel(s.support, p, g) ==> fs.to_set().contains(g));
        }
    } else {
        assert forall|g: FactId| !(#[trigger] in_rel(t.fact_to_parents, g, p)) by {
            assert(in_rel(s.fact_to_parents, g, p) ==> in_rel(s.support, p, g));
        }
    }
}

// ------------------- ground truth and refinement ----------------------
/// Abstract ground truth: the live (parent, supporting fact) pairs.
pub open spec fn ex_refines(s: ExMem, pairs: Set<(TokenId, FactId)>) -> bool {
    forall|p: TokenId, f: FactId| #[trigger] pairs.contains((p, f)) <==> in_rel(s.support, p, f)
}

/// The from-scratch support count of a parent.
pub open spec fn scratch_count<A, B>(pairs: Set<(A, B)>, a: A) -> nat {
    if scratch_fwd(pairs).contains_key(a) {
        scratch_fwd(pairs)[a].len()
    } else {
        0
    }
}

/// THEOREM (from-scratch equality): both indexes, and every support count,
/// equal the values computed from scratch from the ground-truth pair set.
pub proof fn lemma_ex_from_scratch(s: ExMem, pairs: Set<(TokenId, FactId)>)
    requires
        ex_wf(s),
        ex_refines(s, pairs),
    ensures
        s.support == scratch_fwd(pairs),
        s.fact_to_parents == scratch_rev(pairs),
        forall|p: TokenId| #[trigger] ex_support_count(s, p) == scratch_count(pairs, p),
{
    lemma_scratch_fwd(s.support, pairs);
    assert forall|p: TokenId, f: FactId| #[trigger]
        pairs.contains((p, f)) <==> in_rel(s.fact_to_parents, f, p) by {
        assert(in_rel(s.support, p, f) <==> in_rel(s.fact_to_parents, f, p));
    }
    lemma_scratch_rev(s.fact_to_parents, pairs);
}

pub enum ExOp {
    AddSupport(TokenId, FactId),
    RemoveSupport(TokenId, FactId),
    SetSatisfied(TokenId, TokenId),
    RemoveSatisfied(TokenId),
    RemoveParentToken(TokenId),
    Clear,
}

pub open spec fn ex_step(s: ExMem, op: ExOp) -> ExMem {
    match op {
        ExOp::AddSupport(p, f) => ex_add_support(s, p, f).0,
        ExOp::RemoveSupport(p, f) => ex_remove_support(s, p, f).0,
        ExOp::SetSatisfied(p, pt) => ex_set_satisfied(s, p, pt),
        ExOp::RemoveSatisfied(p) => ex_remove_satisfied(s, p).0,
        ExOp::RemoveParentToken(p) => ex_remove_parent_token(s, p),
        ExOp::Clear => ex_clear(s),
    }
}

pub open spec fn ex_abs_step(pairs: Set<(TokenId, FactId)>, op: ExOp) -> Set<(TokenId, FactId)> {
    match op {
        ExOp::AddSupport(p, f) => pairs.insert((p, f)),
        ExOp::RemoveSupport(p, f) => pairs.remove((p, f)),
        ExOp::RemoveParentToken(p) => pairs.filter(|pr: (TokenId, FactId)| pr.0 != p),
        ExOp::Clear => Set::empty(),
        _ => pairs,
    }
}

pub open spec fn ex_run(ops: Seq<ExOp>) -> ExMem
    decreases ops.len(),
{
    if ops.len() == 0 {
        ex_new()
    } else {
        ex_step(ex_run(ops.drop_last()), ops.last())
    }
}

pub open spec fn ex_abs_run(ops: Seq<ExOp>) -> Set<(TokenId, FactId)>
    decreases ops.len(),
{
    if ops.len() == 0 {
        Set::empty()
    } else {
        ex_abs_step(ex_abs_run(ops.drop_last()), ops.last())
    }
}

/// One step preserves wf and refinement.  The values returned by
/// `add_support` / `remove_support` are the from-scratch counts, and the
/// caller's transition tests (rete.rs:2493 `old == 0 && new > 0`,
/// rete.rs:2526 `was_removed && new == 0`) hold exactly on the
/// empty <-> non-empty transitions of the ground-truth support set.
pub proof fn lemma_ex_step(s: ExMem, pairs: Set<(TokenId, FactId)>, op: ExOp)
    requires
        ex_wf(s),
        ex_refines(s, pairs),
    ensures
        ex_wf(ex_step(s, op)),
        ex_refines(ex_step(s, op), ex_abs_step(pairs, op)),
        op is AddSupport ==> ({
            let (p, f) = (op->AddSupport_0, op->AddSupport_1);
            let c = ex_add_support(s, p, f).1;
            &&& c == scratch_count(ex_abs_step(pairs, op), p)
            &&& (ex_support_count(s, p) == 0 && c > 0) <==> (!scratch_fwd(pairs).contains_key(p)
                && scratch_fwd(ex_abs_step(pairs, op)).contains_key(p))
        }),
        op is RemoveSupport ==> ({
            let (p, f) = (op->RemoveSupport_0, op->RemoveSupport_1);
            let (c, removed) = ex_remove_support(s, p, f).1;
            &&& c == scratch_count(ex_abs_step(pairs, op), p)
            &&& removed == pairs.contains((p, f))
            &&& (removed && c == 0) <==> (scratch_fwd(pairs).contains_key(p) && !scratch_fwd(
                ex_abs_step(pairs, op),
            ).contains_key(p))
        }),
{
    let t = ex_step(s, op);
    let pairs2 = ex_abs_step(pairs, op);
    match op {
        ExOp::AddSupport(p, f) => {
            lemma_ex_add_support(s, p, f);
        },
        ExOp::RemoveSupport(p, f) => {
            lemma_ex_remove_support(s, p, f);
        },
        ExOp::SetSatisfied(p, pt) => {},
        ExOp::RemoveSatisfied(p) => {},
        ExOp::RemoveParentToken(p) => {
            lemma_ex_remove_parent_token(s, p);
        },
        ExOp::Clear => {
            lemma_ex_new();
        },
    }
    assert(ex_wf(t));
    assert forall|p: TokenId, f: FactId| #[trigger]
        pairs2.contains((p, f)) <==> in_rel(t.support, p, f) by {
        assert(pairs.contains((p, f)) <==> in_rel(s.support, p, f));
    }
    lemma_ex_from_scratch(s, pairs);
    lemma_ex_from_scratch(t, pairs2);
    match op {
        ExOp::AddSupport(p, f) => {
            lemma_ex_count(s, p);
            lemma_ex_count(t, p);
        },
        ExOp::RemoveSupport(p, f) => {
            lemma_ex_count(s, p);
            lemma_ex_count(t, p);
            if s.support.contains_key(p) && !t.support.contains_key(p) {
                assert(in_rel(s.support, p, f)) by {
                    let g = choose|g: FactId| in_rel(s.support, p, g);
                    assert(!in_rel(t.support, p, g));
                }
            }
        },
        _ => {},
    }
}

/// THEOREM (ExistsMemory, arbitrary finite operation sequences): both
/// indexes and all support counts equal their from-scratch values computed
/// from the ground-truth support pairs, and the structural checks of
/// `validate_consistency` hold.  (Check 2, satisfied => supported, depends
/// on the caller protocol and is proved in Section 5.)
pub proof fn theorem_ex_sequences(ops: Seq<ExOp>)
    ensures
        ({
            let s = ex_run(ops);
            let pairs = ex_abs_run(ops);
            &&& ex_wf(s)
            &&& ex_refines(s, pairs)
            &&& s.support == scratch_fwd(pairs)
            &&& s.fact_to_parents == scratch_rev(pairs)
            &&& forall|p: TokenId| #[trigger] ex_support_count(s, p) == scratch_count(pairs, p)
        }),
    decreases ops.len(),
{
    if ops.len() == 0 {
        lemma_ex_new();
    } else {
        theorem_ex_sequences(ops.drop_last());
        lemma_ex_step(ex_run(ops.drop_last()), ex_abs_run(ops.drop_last()), ops.last());
    }
    lemma_ex_from_scratch(ex_run(ops), ex_abs_run(ops));
}

// =====================================================================
// Section 3. Negative node protocol (crates/ferric-rules-core/src/rete.rs)
// =====================================================================
/// What a node operation does to downstream matches.
pub enum Signal {
    /// a pass-through token `pt` for `parent` is created and propagated
    Propagate(TokenId, TokenId),
    /// the pass-through token `pt` of `parent` is cascade-retracted
    Retract(TokenId, TokenId),
}

pub open spec fn sig_parent(x: Signal) -> TokenId {
    match x {
        Signal::Propagate(p, _) => p,
        Signal::Retract(p, _) => p,
    }
}

/// No parent is signalled twice by one operation.
pub open spec fn one_per_parent(sig: Seq<Signal>) -> bool {
    forall|i: int, j: int|
        0 <= i < sig.len() && 0 <= j < sig.len() && i != j ==> sig_parent(#[trigger] sig[i])
            != sig_parent(#[trigger] sig[j])
}

/// The join tests of a node, as a fixed relation between (immutable) parent
/// tokens and facts.  Abstracts `evaluate_pattern` (rete.rs:2820)
/// in the left activations, and the same test in `compare_matches`.
pub type JoinRel = spec_fn(TokenId, FactId) -> bool;

/// Ground truth: the facts of the alpha memory that match `p`.
pub open spec fn gt_matches(facts: Set<FactId>, m: JoinRel, p: TokenId) -> Set<FactId> {
    facts.filter(|f: FactId| m(p, f))
}

/// A negative node: its memory plus the world it summarises.
pub struct NegNode {
    pub mem: NegMem,
    /// live parent tokens in the upstream beta memory
    pub parents: Set<TokenId>,
    /// facts in the node's alpha memory
    pub facts: Set<FactId>,
    /// `ReteNetwork::next_block_order` (rete.rs:322)
    pub next_order: nat,
}

pub open spec fn neg_node_inv(n: NegNode, m: JoinRel) -> bool {
    &&& neg_valid(n.mem)
    &&& forall|p: TokenId, f: FactId| #[trigger]
        neg_fwd(n.mem, p, f) <==> (n.parents.contains(p) && n.facts.contains(f) && m(p, f))
    &&& forall|p: TokenId| #[trigger]
        n.mem.unblocked.contains_key(p) <==> (n.parents.contains(p) && !n.mem.blocked.contains_key(
            p,
        ))
    &&& forall|p: TokenId| #[trigger] n.mem.blocked.contains_key(p) ==> n.parents.contains(p)
    &&& neg_orders_below(n.mem, n.next_order as int)
}

pub open spec fn neg_orders_below(s: NegMem, n: int) -> bool {
    forall|q: TokenId| #[trigger] s.block_order.contains_key(q) ==> s.block_order[q] < n
}

/// Ground-truth "unblocked": live, and no fact of the alpha memory matches.
pub open spec fn neg_gt_unblocked(n: NegNode, m: JoinRel, p: TokenId) -> bool {
    n.parents.contains(p) && gt_matches(n.facts, m, p).is_empty()
}

/// Signals are exactly the ground-truth blocked <-> unblocked transitions of
/// live parents, carrying the pass-through token concerned, and a parent that
/// stays unblocked keeps its pass-through token (no silent replacement).
pub open spec fn neg_signals_exact(n: NegNode, n2: NegNode, m: JoinRel, sig: Seq<Signal>) -> bool {
    &&& one_per_parent(sig)
    &&& forall|p: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Propagate(p, x)) <==> (!neg_gt_unblocked(n, m, p) && neg_gt_unblocked(
            n2,
            m,
            p,
        ) && n2.mem.unblocked[p] == x)
    &&& forall|p: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Retract(p, x)) <==> (neg_gt_unblocked(n, m, p) && !neg_gt_unblocked(
            n2,
            m,
            p,
        ) && n2.parents.contains(p) && n.mem.unblocked[p] == x)
    &&& forall|p: TokenId| #![trigger n2.mem.unblocked[p], n.mem.unblocked[p]]
        neg_gt_unblocked(n2, m, p) && neg_gt_unblocked(n, m, p) ==> n2.mem.unblocked[p]
            == n.mem.unblocked[p]
}

pub proof fn lemma_neg_blocked_iff_fwd(s: NegMem, p: TokenId)
    requires
        neg_wf(s),
    ensures
        s.blocked.contains_key(p) <==> exists|f: FactId| neg_fwd(s, p, f),
{
    if s.blocked.contains_key(p) {
        assert(neg_fwd(s, p, s.blocked[p][0]));
    }
}

/// THEOREM (pass-through iff unblocked; incremental = from scratch): in every
/// node state satisfying the invariant, a parent has a pass-through token
/// iff it is live and no fact of the alpha memory matches it, its blocker
/// list holds exactly the matching facts, and `validate_consistency` holds.
pub proof fn lemma_neg_node_passthrough(n: NegNode, m: JoinRel, p: TokenId)
    requires
        neg_node_inv(n, m),
    ensures
        n.mem.unblocked.contains_key(p) <==> neg_gt_unblocked(n, m, p),
        n.mem.blocked.contains_key(p) <==> (n.parents.contains(p) && !gt_matches(
            n.facts,
            m,
            p,
        ).is_empty()),
        n.mem.blocked.contains_key(p) ==> n.mem.blocked[p].to_set() == gt_matches(n.facts, m, p),
        neg_validate_consistency(n.mem),
{
    let g = gt_matches(n.facts, m, p);
    lemma_neg_blocked_iff_fwd(n.mem, p);
    if n.mem.blocked.contains_key(p) {
        let f0 = n.mem.blocked[p][0];
        assert(neg_fwd(n.mem, p, f0));
        assert(g.contains(f0));
        assert(n.mem.blocked[p].to_set() =~= g) by {
            assert forall|f: FactId| #[trigger] n.mem.blocked[p].to_set().contains(f) <==> g.contains(f) by {
                assert(neg_fwd(n.mem, p, f) <==> (n.parents.contains(p) && n.facts.contains(f) && m(
                    p,
                    f,
                )));
            }
        }
    } else if n.parents.contains(p) && !g.is_empty() {
        let f = g.choose();
        assert(g.contains(f));
        assert(neg_fwd(n.mem, p, f));
    }
    lemma_neg_valid_implies_validate(n.mem);
}

/// Signals stated on the concrete memory imply the ground-truth statement.
pub proof fn lemma_neg_signals_from_concrete(n: NegNode, n2: NegNode, m: JoinRel, sig: Seq<Signal>)
    requires
        neg_node_inv(n, m),
        neg_node_inv(n2, m),
        one_per_parent(sig),
        forall|p: TokenId, x: TokenId| #[trigger]
            sig.contains(Signal::Propagate(p, x)) <==> (!n.mem.unblocked.contains_key(p)
                && n2.mem.unblocked.contains_key(p) && n2.mem.unblocked[p] == x),
        forall|p: TokenId, x: TokenId| #[trigger]
            sig.contains(Signal::Retract(p, x)) <==> (n.mem.unblocked.contains_key(p)
                && !n2.mem.unblocked.contains_key(p) && n2.parents.contains(p)
                && n.mem.unblocked[p] == x),
        forall|p: TokenId| #[trigger]
            n2.mem.unblocked.contains_key(p) && n.mem.unblocked.contains_key(p)
                ==> n2.mem.unblocked[p] == n.mem.unblocked[p],
    ensures
        neg_signals_exact(n, n2, m, sig),
{
    assert forall|p: TokenId| #![trigger n2.mem.unblocked[p], n.mem.unblocked[p]]
        neg_gt_unblocked(n2, m, p) && neg_gt_unblocked(n, m, p) implies n2.mem.unblocked[p]
        == n.mem.unblocked[p] by {
        lemma_neg_node_passthrough(n, m, p);
        lemma_neg_node_passthrough(n2, m, p);
    }
    assert forall|p: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Propagate(p, x)) <==> (!neg_gt_unblocked(n, m, p) && neg_gt_unblocked(
            n2,
            m,
            p,
        ) && n2.mem.unblocked[p] == x) by {
        lemma_neg_node_passthrough(n, m, p);
        lemma_neg_node_passthrough(n2, m, p);
    }
    assert forall|p: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Retract(p, x)) <==> (neg_gt_unblocked(n, m, p) && !neg_gt_unblocked(
            n2,
            m,
            p,
        ) && n2.parents.contains(p) && n.mem.unblocked[p] == x) by {
        lemma_neg_node_passthrough(n, m, p);
        lemma_neg_node_passthrough(n2, m, p);
    }
}

// ----------------------------- left activation -------------------------
/// rete.rs:1997 `for fact_id in blocking_facts { add_blocker(p, fact_id, order) }`
pub open spec fn neg_add_blockers(s: NegMem, p: TokenId, fs: Seq<FactId>, order: u64) -> NegMem
    decreases fs.len(),
{
    if fs.len() == 0 {
        s
    } else {
        neg_add_blocker(neg_add_blockers(s, p, fs.drop_last(), order), p, fs.last(), order)
    }
}

/// rete.rs:1965 `negative_left_activate`: `bfs` are the blocking facts found
/// by `collect_candidate_facts` + `evaluate_pattern`; `pt` is the
/// pass-through token inserted into the token store (`store_passthrough`, rete.rs:812).
pub open spec fn neg_left_activate(n: NegNode, p: TokenId, bfs: Seq<FactId>, pt: TokenId) -> (
    NegNode,
    Seq<Signal>,
) {
    let parents = n.parents.insert(p);
    if bfs.len() == 0 {
        // 1278-1301
        (
            NegNode { mem: neg_set_unblocked(n.mem, p, pt), parents, ..n },
            seq![Signal::Propagate(p, pt)],
        )
    } else {
        // 1305-1310
        let order = n.next_order as u64;
        (
            NegNode {
                mem: neg_add_blockers(n.mem, p, bfs, order),
                parents,
                next_order: n.next_order + 1,
                ..n
            },
            Seq::empty(),
        )
    }
}

/// Preconditions: a new parent token; `bfs` lists exactly the matching facts
/// (the candidate index and join tests are trusted); no order wrap-around.
pub open spec fn neg_left_ok(n: NegNode, m: JoinRel, p: TokenId, bfs: Seq<FactId>) -> bool {
    &&& !n.parents.contains(p)
    &&& bfs.no_duplicates()
    &&& forall|f: FactId| #[trigger] bfs.contains(f) <==> (n.facts.contains(f) && m(p, f))
    &&& n.next_order < u64::MAX
}

pub proof fn lemma_neg_add_blockers(s: NegMem, p: TokenId, fs: Seq<FactId>, order: u64)
    requires
        neg_wf(s),
        !s.blocked.contains_key(p) ==> fresh_order(s.block_order, order),
    ensures
        ({
            let t = neg_add_blockers(s, p, fs, order);
            &&& neg_wf(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) || (q == p && fs.contains(g)))
            &&& t.unblocked == s.unblocked
            &&& forall|q: TokenId| #[trigger]
                t.blocked.contains_key(q) <==> (s.blocked.contains_key(q) || (q == p && fs.len()
                    > 0))
            &&& forall|q: TokenId| #[trigger]
                t.block_order.contains_key(q) && q != p ==> t.block_order[q] == s.block_order[q]
            &&& t.block_order.contains_key(p) ==> t.block_order[p] == if s.blocked.contains_key(p) {
                s.block_order[p]
            } else {
                order
            }
        }),
    decreases fs.len(),
{
    if fs.len() > 0 {
        let prev = neg_add_blockers(s, p, fs.drop_last(), order);
        lemma_neg_add_blockers(s, p, fs.drop_last(), order);
        if !prev.blocked.contains_key(p) {
            assert(fs.drop_last().len() == 0);
            assert(prev == s);
        }
        lemma_neg_add_blocker(prev, p, fs.last(), order);
        let t = neg_add_blockers(s, p, fs, order);
        assert forall|q: TokenId, g: FactId| #[trigger]
            neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) || (q == p && fs.contains(g))) by {
            if fs.contains(g) && g != fs.last() {
                let i = choose|i: int| 0 <= i < fs.len() && fs[i] == g;
                assert(fs.drop_last()[i] == g);
            }
            if fs.drop_last().contains(g) {
                let i = choose|i: int| 0 <= i < fs.drop_last().len() && fs.drop_last()[i] == g;
                assert(fs[i] == g);
            }
            assert(fs[fs.len() - 1] == fs.last());
        }
    }
}

pub proof fn lemma_neg_node_left(n: NegNode, m: JoinRel, p: TokenId, bfs: Seq<FactId>, pt: TokenId)
    requires
        neg_node_inv(n, m),
        neg_left_ok(n, m, p, bfs),
    ensures
        neg_node_inv(neg_left_activate(n, p, bfs, pt).0, m),
        neg_signals_exact(n, neg_left_activate(n, p, bfs, pt).0, m, neg_left_activate(n, p, bfs, pt).1),
{
    let (n2, sig) = neg_left_activate(n, p, bfs, pt);
    assert(!n.mem.blocked.contains_key(p) && !n.mem.unblocked.contains_key(p));
    if bfs.len() == 0 {
        assert forall|q: TokenId, f: FactId| #[trigger]
            neg_fwd(n2.mem, q, f) <==> (n2.parents.contains(q) && n2.facts.contains(f) && m(q, f)) by {
            assert(neg_fwd(n2.mem, q, f) == neg_fwd(n.mem, q, f));
            if q == p && n.facts.contains(f) && m(p, f) {
                assert(bfs.contains(f));
            }
        }
        assert(sig[0] == Signal::Propagate(p, pt));
        assert forall|q: TokenId, x: TokenId| #[trigger]
            sig.contains(Signal::Propagate(q, x)) <==> (!n.mem.unblocked.contains_key(q)
                && n2.mem.unblocked.contains_key(q) && n2.mem.unblocked[q] == x) by {
            if sig.contains(Signal::Propagate(q, x)) {
                let i = choose|i: int| 0 <= i < sig.len() && sig[i] == Signal::Propagate(q, x);
                assert(i == 0);
            }
        }
        assert forall|q: TokenId, x: TokenId| !(#[trigger] sig.contains(Signal::Retract(q, x))) by {
            if sig.contains(Signal::Retract(q, x)) {
                let i = choose|i: int| 0 <= i < sig.len() && sig[i] == Signal::Retract(q, x);
                assert(i == 0);
            }
        }
    } else {
        lemma_neg_add_blockers(n.mem, p, bfs, n.next_order as u64);
        assert forall|q: TokenId, f: FactId| #[trigger]
            neg_fwd(n2.mem, q, f) <==> (n2.parents.contains(q) && n2.facts.contains(f) && m(q, f)) by {
            assert(neg_fwd(n.mem, q, f) <==> (n.parents.contains(q) && n.facts.contains(f) && m(
                q,
                f,
            )));
        }
        assert forall|q: TokenId| #[trigger] n2.mem.unblocked.contains_key(q) implies !n2.mem.blocked.contains_key(
            q,
        ) by {}
    }
    lemma_neg_signals_from_concrete(n, n2, m, sig);
}

// ----------------------------- right activation ------------------------
/// rete.rs:2075 `block_parent` for each matching parent: one that is not blocked
/// leaves `unblocked`, attaches to the fact's block list at a fresh order and
/// its pass-through is retracted; a blocked one records the new fact too. A
/// parent that is neither, because a test CE after the condition has kept it back,
/// is not covered (`lemma_neg_ra`), nor is a node that a reset has yet to prime.
pub open spec fn neg_ra(s: NegMem, f: FactId, ps: Seq<TokenId>, next: nat) -> (NegMem, Seq<Signal>)
    decreases ps.len(),
{
    if ps.len() == 0 {
        (s, Seq::empty())
    } else {
        let (s1, sig) = neg_ra(s, f, ps.drop_last(), next);
        let p = ps.last();
        let order = if s1.blocked.contains_key(p) {  // `is_blocked`
            0
        } else {
            (next + sig.len()) as u64  // `allocate_block_order`
        };
        let (s2, passthrough) = neg_remove_unblocked(s1, p);
        let s3 = neg_add_blocker(s2, p, f, order);
        match passthrough {
            None => (s3, sig),
            Some(pt) => (s3, sig.push(Signal::Retract(p, pt))),
        }
    }
}

/// rete.rs:1572 `right_activate` at a negative node for a newly asserted fact
/// `f`: `ps` are the parents it matches (`compare_matches`), blocked or not.
pub open spec fn neg_right_activate(n: NegNode, f: FactId, ps: Seq<TokenId>) -> (
    NegNode,
    Seq<Signal>,
) {
    let (s, sig) = neg_ra(n.mem, f, ps, n.next_order);
    (NegNode { mem: s, facts: n.facts.insert(f), next_order: n.next_order + sig.len(), ..n }, sig)
}

pub open spec fn neg_right_ok(n: NegNode, m: JoinRel, f: FactId, ps: Seq<TokenId>) -> bool {
    &&& !n.facts.contains(f)
    &&& ps.no_duplicates()
    &&& forall|p: TokenId| #[trigger] ps.contains(p) <==> (n.parents.contains(p) && m(p, f))
    &&& n.next_order + ps.len() <= u64::MAX
}

pub proof fn lemma_seq_contains_drop_last<A>(s: Seq<A>, x: A)
    requires
        s.len() > 0,
    ensures
        s.contains(x) <==> (s.drop_last().contains(x) || x == s.last()),
{
    if s.contains(x) {
        let i = choose|i: int| 0 <= i < s.len() && s[i] == x;
        if i < s.len() - 1 {
            assert(s.drop_last()[i] == x);
        }
    }
    if s.drop_last().contains(x) {
        let i = choose|i: int| 0 <= i < s.drop_last().len() && s.drop_last()[i] == x;
        assert(s[i] == x);
    }
    if x == s.last() {
        assert(s[s.len() - 1] == x);
    }
}

pub proof fn lemma_neg_ra(s: NegMem, f: FactId, ps: Seq<TokenId>, next: nat)
    requires
        neg_valid(s),
        ps.no_duplicates(),
        forall|p: TokenId| #[trigger]
            ps.contains(p) ==> s.blocked.contains_key(p) || s.unblocked.contains_key(p),
        neg_orders_below(s, next as int),
        next + ps.len() <= u64::MAX + 1,
    ensures
        ({
            let (t, sig) = neg_ra(s, f, ps, next);
            &&& neg_valid(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) || (g == f && ps.contains(q)))
            &&& forall|q: TokenId| #[trigger]
                t.unblocked.contains_key(q) <==> (s.unblocked.contains_key(q) && !ps.contains(q))
            &&& forall|q: TokenId| #[trigger]
                t.unblocked.contains_key(q) ==> t.unblocked[q] == s.unblocked[q]
            &&& forall|q: TokenId| #[trigger]
                t.blocked.contains_key(q) <==> (s.blocked.contains_key(q) || ps.contains(q))
            &&& neg_orders_below(t, next + sig.len() as int)
            &&& sig.len() <= ps.len()
            &&& one_per_parent(sig)
            &&& forall|i: int| 0 <= i < sig.len() ==> ps.contains(sig_parent(#[trigger] sig[i]))
            &&& forall|q: TokenId, x: TokenId| !(#[trigger] sig.contains(Signal::Propagate(q, x)))
            &&& forall|q: TokenId, x: TokenId| #[trigger]
                sig.contains(Signal::Retract(q, x)) <==> (ps.contains(q)
                    && s.unblocked.contains_key(q) && x == s.unblocked[q])
        }),
    decreases ps.len(),
{
    if ps.len() > 0 {
        let pl = ps.drop_last();
        let p = ps.last();
        assert(pl.no_duplicates());
        assert forall|q: TokenId| #[trigger] ps.contains(q) <==> (pl.contains(q) || q == p) by {
            lemma_seq_contains_drop_last(ps, q);
        }
        assert forall|q: TokenId| #[trigger] pl.contains(q) implies s.blocked.contains_key(q)
            || s.unblocked.contains_key(q) by {
            assert(ps.contains(q));
        }
        lemma_neg_ra(s, f, pl, next);
        let (s1, sig1) = neg_ra(s, f, pl, next);
        assert(!pl.contains(p)) by {
            if pl.contains(p) {
                let i = choose|i: int| 0 <= i < pl.len() && pl[i] == p;
                assert(ps[i] == ps[ps.len() - 1]);
            }
        }
        let (t, sig) = neg_ra(s, f, ps, next);
        if s1.unblocked.contains_key(p) {
            let order = (next + sig1.len()) as u64;
            let s2 = neg_remove_unblocked(s1, p).0;
            assert(forall|q: TokenId, g: FactId| #[trigger] neg_fwd(s2, q, g) == neg_fwd(s1, q, g));
            assert(neg_wf(s2));
            assert(fresh_order(s2.block_order, order));
            lemma_neg_add_blocker(s2, p, f, order);
            assert(sig == sig1.push(Signal::Retract(p, s.unblocked[p])));
            assert(sig.drop_last() == sig1);
            assert forall|q: TokenId, x: TokenId| !(#[trigger] sig.contains(
                Signal::Propagate(q, x),
            )) by {
                lemma_seq_contains_drop_last(sig, Signal::Propagate(q, x));
            }
            assert forall|q: TokenId, x: TokenId| #[trigger]
                sig.contains(Signal::Retract(q, x)) <==> (ps.contains(q)
                    && s.unblocked.contains_key(q) && x == s.unblocked[q]) by {
                lemma_seq_contains_drop_last(sig, Signal::Retract(q, x));
            }
            assert forall|i: int, j: int|
                0 <= i < sig.len() && 0 <= j < sig.len() && i != j implies sig_parent(
                #[trigger] sig[i],
            ) != sig_parent(#[trigger] sig[j]) by {
                if i == sig.len() - 1 {
                    assert(pl.contains(sig_parent(sig1[j])));
                } else if j == sig.len() - 1 {
                    assert(pl.contains(sig_parent(sig1[i])));
                } else {
                    assert(sig[i] == sig1[i] && sig[j] == sig1[j]);
                }
            }
            assert forall|i: int| 0 <= i < sig.len() implies ps.contains(
                sig_parent(#[trigger] sig[i]),
            ) by {
                if i < sig.len() - 1 {
                    assert(sig[i] == sig1[i]);
                }
            }
        } else {
            // The dummy order is not used: `p` is blocked already.
            assert(ps.contains(p));
            assert(s1.blocked.contains_key(p));
            assert(neg_remove_unblocked(s1, p).0.unblocked =~= s1.unblocked);
            assert(neg_remove_unblocked(s1, p).0 == s1);
            lemma_neg_add_blocker(s1, p, f, 0);
            assert(t == neg_add_blocker(s1, p, f, 0) && sig == sig1);
        }
        assert forall|q: TokenId, g: FactId| #[trigger]
            neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) || (g == f && ps.contains(q))) by {}
    }
}

pub proof fn lemma_neg_node_right(n: NegNode, m: JoinRel, f: FactId, ps: Seq<TokenId>)
    requires
        neg_node_inv(n, m),
        neg_right_ok(n, m, f, ps),
    ensures
        neg_node_inv(neg_right_activate(n, f, ps).0, m),
        neg_signals_exact(
            n,
            neg_right_activate(n, f, ps).0,
            m,
            neg_right_activate(n, f, ps).1,
        ),
{
    assert forall|p: TokenId| #[trigger] ps.contains(p) implies n.mem.blocked.contains_key(p)
        || n.mem.unblocked.contains_key(p) by {
        assert(n.parents.contains(p));
    }
    lemma_neg_ra(n.mem, f, ps, n.next_order);
    let (n2, sig) = neg_right_activate(n, f, ps);
    assert forall|q: TokenId, g: FactId| #[trigger]
        neg_fwd(n2.mem, q, g) <==> (n2.parents.contains(q) && n2.facts.contains(g) && m(q, g)) by {
        assert(neg_fwd(n.mem, q, g) <==> (n.parents.contains(q) && n.facts.contains(g) && m(q, g)));
        if neg_fwd(n.mem, q, g) {
            assert(g != f);
        }
    }
    assert forall|q: TokenId| #[trigger]
        n2.mem.unblocked.contains_key(q) <==> (n2.parents.contains(q)
            && !n2.mem.blocked.contains_key(q)) by {}
    lemma_neg_signals_from_concrete(n, n2, m, sig);
}

// ----------------------------- fact retraction -------------------------
/// rete.rs:2143-2161: for each parent the fact blocks, a nonprimary blocker
/// is dropped at once; a primary one becomes an event.
pub open spec fn neg_rf_collect(s: NegMem, f: FactId, ps: Seq<TokenId>) -> (NegMem, Seq<TokenId>)
    decreases ps.len(),
{
    if ps.len() == 0 {
        (s, Seq::empty())
    } else {
        let (s1, evs) = neg_rf_collect(s, f, ps.drop_last());
        let p = ps.last();
        if neg_primary_blocker(s1, p) == Some(f) {
            (s1, evs.push(p))  // 1431-1439

        } else {
            (neg_remove_blocker(s1, p, f, 0).0, evs)  // 1440-1443

        }
    }
}

/// rete.rs:2359 `cleanup_negative_memories_for_token`: `remove_parent_token` for the parent tokens removed by
/// the same retraction cascade.
pub open spec fn neg_drop_parents(s: NegMem, dead: Seq<TokenId>) -> NegMem
    decreases dead.len(),
{
    if dead.len() == 0 {
        s
    } else {
        neg_remove_parent_token(neg_drop_parents(s, dead.drop_last()), dead.last())
    }
}

/// rete.rs:2255 `apply_negative_retraction` for each event, in the order
/// production sorts them (any permutation is allowed here); `pts(p)` is the
/// pass-through token inserted for `p` (rete.rs:812).
pub open spec fn neg_rf_apply(
    s: NegMem,
    f: FactId,
    evs: Seq<TokenId>,
    alive: Set<TokenId>,
    next: nat,
    pts: spec_fn(TokenId) -> TokenId,
) -> (NegMem, Seq<Signal>)
    decreases evs.len(),
{
    if evs.len() == 0 {
        (s, Seq::empty())
    } else {
        let (s1, sig) = neg_rf_apply(s, f, evs.drop_last(), alive, next, pts);
        let p = evs.last();
        if !alive.contains(p) || neg_primary_blocker(s1, p) != Some(f) {
            (s1, sig)  // 1458-1476

        } else {
            let order = (next + evs.len() - 1) as u64;  // 1477
            let (s2, unblocked) = neg_remove_blocker(s1, p, f, order);  // 1478-1482
            if !unblocked {
                (s2, sig)  // 1483-1485

            } else {
                (neg_set_unblocked(s2, p, pts(p)), sig.push(Signal::Propagate(p, pts(p))))  // 1486-1508

            }
        }
    }
}

/// rete/retract.rs:97 `retract_fact`, restricted to one negative node: `ps`
/// enumerates `tokens_blocked_by(f)`, `dead` the parent tokens removed by the
/// fact's positive cascade, `apply` the sorted events.
pub open spec fn neg_retract_fact(
    n: NegNode,
    f: FactId,
    ps: Seq<TokenId>,
    dead: Seq<TokenId>,
    apply: Seq<TokenId>,
    pts: spec_fn(TokenId) -> TokenId,
) -> (NegNode, Seq<Signal>) {
    let s1 = neg_rf_collect(n.mem, f, ps).0;
    let s2 = neg_drop_parents(s1, dead);
    let parents = n.parents.difference(dead.to_set());
    let (s3, sig) = neg_rf_apply(s2, f, apply, parents, n.next_order, pts);
    (
        NegNode {
            mem: s3,
            parents,
            facts: n.facts.remove(f),
            next_order: n.next_order + apply.len(),
        },
        sig,
    )
}

pub open spec fn neg_retract_ok(
    n: NegNode,
    f: FactId,
    ps: Seq<TokenId>,
    dead: Seq<TokenId>,
    apply: Seq<TokenId>,
) -> bool {
    &&& n.facts.contains(f)
    &&& ps.no_duplicates()
    &&& forall|p: TokenId| #[trigger] ps.contains(p) <==> neg_tokens_blocked_by(n.mem, f).contains(p)
    &&& forall|p: TokenId| #[trigger] dead.contains(p) ==> n.parents.contains(p)
    &&& apply.no_duplicates()
    &&& forall|p: TokenId| #[trigger]
        apply.contains(p) <==> neg_rf_collect(n.mem, f, ps).1.contains(p)
    &&& n.next_order + apply.len() <= u64::MAX
}

pub proof fn lemma_neg_rf_collect(s: NegMem, f: FactId, ps: Seq<TokenId>)
    requires
        neg_valid(s),
        ps.no_duplicates(),
    ensures
        ({
            let (t, evs) = neg_rf_collect(s, f, ps);
            &&& neg_valid(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && !(g == f && ps.contains(q)
                    && neg_primary_blocker(s, q) != Some(f)))
            &&& evs.no_duplicates()
            &&& forall|q: TokenId| #[trigger]
                evs.contains(q) <==> (ps.contains(q) && neg_primary_blocker(s, q) == Some(f))
            &&& forall|q: TokenId| #[trigger]
                t.blocked.contains_key(q) <==> s.blocked.contains_key(q)
            &&& forall|q: TokenId| #[trigger]
                neg_primary_blocker(t, q) == neg_primary_blocker(s, q)
            &&& t.unblocked == s.unblocked
            &&& t.block_order == s.block_order
        }),
    decreases ps.len(),
{
    if ps.len() > 0 {
        let pl = ps.drop_last();
        let p = ps.last();
        assert(pl.no_duplicates());
        lemma_neg_rf_collect(s, f, pl);
        let (s1, evs1) = neg_rf_collect(s, f, pl);
        assert(!pl.contains(p)) by {
            if pl.contains(p) {
                let i = choose|i: int| 0 <= i < pl.len() && pl[i] == p;
                assert(ps[i] == ps[ps.len() - 1]);
            }
        }
        let (t, evs) = neg_rf_collect(s, f, ps);
        assert(neg_primary_blocker(s1, p) == neg_primary_blocker(s, p));
        if neg_primary_blocker(s1, p) == Some(f) {
            assert(evs == evs1.push(p));
            assert(evs.drop_last() =~= evs1);
            assert forall|q: TokenId| #[trigger]
                evs.contains(q) <==> (ps.contains(q) && neg_primary_blocker(s, q) == Some(f)) by {
                lemma_seq_contains_drop_last(ps, q);
                lemma_seq_contains_drop_last(evs, q);
                assert(evs1.contains(q) <==> (pl.contains(q) && neg_primary_blocker(s, q) == Some(
                    f,
                )));
            }
            assert(!evs1.contains(p));
            assert forall|i: int, j: int|
                0 <= i < evs.len() && 0 <= j < evs.len() && i != j implies evs[i] != evs[j] by {
                if i == evs.len() - 1 {
                    assert(evs1.contains(evs[j]));
                } else if j == evs.len() - 1 {
                    assert(evs1.contains(evs[i]));
                }
            }
            assert forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && !(g == f && ps.contains(q)
                    && neg_primary_blocker(s, q) != Some(f))) by {
                lemma_seq_contains_drop_last(ps, q);
            }
        } else {
            lemma_neg_remove_blocker(s1, p, f, 0);
            if s1.blocked.contains_key(p) {
                let b = s1.blocked[p];
                lemma_os_remove(b, f);
                assert(b[0] != f);
                assert(neg_fwd(s1, p, b[0]));
                assert(neg_fwd(t, p, b[0]));
                assert(t.blocked.contains_key(p));
            }
            assert(t.block_order =~= s1.block_order);
            assert forall|q: TokenId| #[trigger]
                t.blocked.contains_key(q) <==> s.blocked.contains_key(q) by {
                if q == p && s1.blocked.contains_key(p) {
                    assert(neg_fwd(t, p, s1.blocked[p][0]));
                }
            }
            assert forall|q: TokenId| #[trigger]
                neg_primary_blocker(t, q) == neg_primary_blocker(s, q) by {
                assert(neg_primary_blocker(s1, q) == neg_primary_blocker(s, q));
                if q == p {
                    if s1.blocked.contains_key(p) {
                        lemma_os_remove(s1.blocked[p], f);
                        assert(t.blocked.contains_key(p));
                        assert(t.blocked[p] == os_remove(s1.blocked[p], f));
                    } else {
                        assert(!t.blocked.contains_key(p));
                    }
                } else if s1.blocked.contains_key(q) {
                    assert(t.blocked.contains_key(q) && t.blocked[q] == s1.blocked[q]);
                } else {
                    assert(!t.blocked.contains_key(q));
                }
            }
            assert forall|q: TokenId| #[trigger]
                evs.contains(q) <==> (ps.contains(q) && neg_primary_blocker(s, q) == Some(f)) by {
                lemma_seq_contains_drop_last(ps, q);
            }
            assert forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && !(g == f && ps.contains(q)
                    && neg_primary_blocker(s, q) != Some(f))) by {
                lemma_seq_contains_drop_last(ps, q);
            }
        }
    }
}

pub proof fn lemma_neg_drop_parents(s: NegMem, dead: Seq<TokenId>)
    requires
        neg_valid(s),
    ensures
        ({
            let t = neg_drop_parents(s, dead);
            &&& neg_valid(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && !dead.contains(q))
            &&& forall|q: TokenId| #[trigger]
                t.unblocked.contains_key(q) <==> (s.unblocked.contains_key(q) && !dead.contains(q))
            &&& forall|q: TokenId| #[trigger]
                t.unblocked.contains_key(q) ==> t.unblocked[q] == s.unblocked[q]
            &&& forall|q: TokenId| #[trigger]
                t.blocked.contains_key(q) <==> (s.blocked.contains_key(q) && !dead.contains(q))
            &&& forall|q: TokenId| #[trigger]
                t.blocked.contains_key(q) ==> t.blocked[q] == s.blocked[q]
            &&& forall|q: TokenId| #[trigger]
                t.block_order.contains_key(q) ==> s.block_order.contains_key(q)
                    && t.block_order[q] == s.block_order[q]
        }),
    decreases dead.len(),
{
    if dead.len() > 0 {
        let prev = neg_drop_parents(s, dead.drop_last());
        lemma_neg_drop_parents(s, dead.drop_last());
        lemma_neg_remove_parent_token(prev, dead.last());
        let t = neg_drop_parents(s, dead);
        assert forall|q: TokenId| #[trigger]
            t.block_order.contains_key(q) implies s.block_order.contains_key(q)
            && t.block_order[q] == s.block_order[q] by {
            assert(prev.block_order.contains_key(q));
        }
        assert forall|q: TokenId, g: FactId| #[trigger]
            neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && !dead.contains(q)) by {
            lemma_seq_contains_drop_last(dead, q);
        }
        assert forall|q: TokenId| #[trigger]
            t.unblocked.contains_key(q) <==> (s.unblocked.contains_key(q) && !dead.contains(q)) by {
            lemma_seq_contains_drop_last(dead, q);
        }
        assert forall|q: TokenId| #[trigger]
            t.blocked.contains_key(q) <==> (s.blocked.contains_key(q) && !dead.contains(q)) by {
            lemma_seq_contains_drop_last(dead, q);
        }
    }
}

pub proof fn lemma_neg_rf_apply(
    s: NegMem,
    f: FactId,
    evs: Seq<TokenId>,
    alive: Set<TokenId>,
    next: nat,
    pts: spec_fn(TokenId) -> TokenId,
)
    requires
        neg_valid(s),
        evs.no_duplicates(),
        neg_orders_below(s, next as int),
        next + evs.len() <= u64::MAX + 1,
        forall|q: TokenId| #[trigger]
            evs.contains(q) && alive.contains(q) ==> neg_primary_blocker(s, q) == Some(f),
    ensures
        ({
            let (t, sig) = neg_rf_apply(s, f, evs, alive, next, pts);
            let hit = |q: TokenId| evs.contains(q) && alive.contains(q);
            &&& neg_valid(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && !(g == f && hit(q)))
            &&& forall|q: TokenId| #[trigger]
                t.unblocked.contains_key(q) <==> (s.unblocked.contains_key(q) || (hit(q)
                    && !t.blocked.contains_key(q)))
            &&& forall|q: TokenId| #[trigger]
                t.unblocked.contains_key(q) ==> t.unblocked[q] == if s.unblocked.contains_key(q) {
                    s.unblocked[q]
                } else {
                    pts(q)
                }
            &&& forall|q: TokenId| #[trigger] t.blocked.contains_key(q) ==> s.blocked.contains_key(q)
            &&& neg_orders_below(t, next + evs.len() as int)
            &&& one_per_parent(sig)
            &&& forall|q: TokenId, x: TokenId| #[trigger]
                sig.contains(Signal::Propagate(q, x)) <==> (hit(q) && !t.blocked.contains_key(q)
                    && x == pts(q))
            &&& forall|q: TokenId, x: TokenId| !(#[trigger] sig.contains(Signal::Retract(q, x)))
            &&& forall|i: int| 0 <= i < sig.len() ==> evs.contains(sig_parent(#[trigger] sig[i]))
            // parents without an event are untouched
            &&& forall|q: TokenId| #[trigger]
                t.blocked.contains_key(q) && !evs.contains(q) ==> t.blocked[q] == s.blocked[q]
            &&& forall|q: TokenId| #[trigger]
                s.blocked.contains_key(q) && !evs.contains(q) ==> t.blocked.contains_key(q)
        }),
    decreases evs.len(),
{
    let hit = |q: TokenId| evs.contains(q) && alive.contains(q);
    if evs.len() == 0 {
    } else {
        let el = evs.drop_last();
        let p = evs.last();
        assert(el.no_duplicates());
        assert forall|q: TokenId| #[trigger]
            el.contains(q) && alive.contains(q) implies neg_primary_blocker(s, q) == Some(f) by {
            lemma_seq_contains_drop_last(evs, q);
        }
        lemma_neg_rf_apply(s, f, el, alive, next, pts);
        let (s1, sig1) = neg_rf_apply(s, f, el, alive, next, pts);
        let hit1 = |q: TokenId| el.contains(q) && alive.contains(q);
        assert(!el.contains(p)) by {
            if el.contains(p) {
                let i = choose|i: int| 0 <= i < el.len() && el[i] == p;
                assert(evs[i] == evs[evs.len() - 1]);
            }
        }
        assert forall|q: TokenId| #[trigger] evs.contains(q) <==> (el.contains(q) || q == p) by {
            lemma_seq_contains_drop_last(evs, q);
        }
        let (t, sig) = neg_rf_apply(s, f, evs, alive, next, pts);
        // `p`'s entry is untouched by the earlier events.
        assert(s1.blocked.contains_key(p) == s.blocked.contains_key(p));
        assert(s1.blocked.contains_key(p) ==> s1.blocked[p] == s.blocked[p]);
        assert(neg_primary_blocker(s1, p) == neg_primary_blocker(s, p));
        assert(forall|q: TokenId| #[trigger]
            sig1.contains(Signal::Propagate(p, q)) ==> false) by {
            assert forall|q: TokenId| #[trigger] sig1.contains(Signal::Propagate(p, q)) implies false by {
                let i = choose|i: int|
                    0 <= i < sig1.len() && sig1[i] == Signal::Propagate(p, q);
                assert(el.contains(sig_parent(sig1[i])));
            }
        }
        if !alive.contains(p) || neg_primary_blocker(s1, p) != Some(f) {
            assert(!hit(p));
            assert(t == s1 && sig == sig1);
        } else {
            let order = (next + evs.len() - 1) as u64;
            assert(fresh_order(s1.block_order, order));
            lemma_neg_remove_blocker(s1, p, f, order);
            let (s2, r) = neg_remove_blocker(s1, p, f, order);
            assert(neg_disjoint(s2));
            assert(neg_orders_below(s2, next + evs.len() as int));
            if !r {
                assert(t == s2 && sig == sig1);
                assert(s2.blocked.contains_key(p));
                assert forall|q: TokenId| #[trigger]
                    t.unblocked.contains_key(q) <==> (s.unblocked.contains_key(q) || (hit(q)
                        && !t.blocked.contains_key(q))) by {}
                assert forall|q: TokenId, x: TokenId| #[trigger]
                    sig.contains(Signal::Propagate(q, x)) <==> (hit(q) && !t.blocked.contains_key(q)
                        && x == pts(q)) by {}
            } else {
                assert(t == neg_set_unblocked(s2, p, pts(p)));
                assert(sig == sig1.push(Signal::Propagate(p, pts(p))));
                assert(sig.drop_last() == sig1);
                assert(!s2.blocked.contains_key(p));
                assert forall|q: TokenId, x: TokenId| #[trigger]
                    sig.contains(Signal::Propagate(q, x)) <==> (hit(q) && !t.blocked.contains_key(q)
                        && x == pts(q)) by {
                    lemma_seq_contains_drop_last(sig, Signal::Propagate(q, x));
                }
                assert forall|q: TokenId, x: TokenId| !(#[trigger] sig.contains(
                    Signal::Retract(q, x),
                )) by {
                    lemma_seq_contains_drop_last(sig, Signal::Retract(q, x));
                }
                assert forall|i: int, j: int|
                    0 <= i < sig.len() && 0 <= j < sig.len() && i != j implies sig_parent(
                    #[trigger] sig[i],
                ) != sig_parent(#[trigger] sig[j]) by {
                    if i == sig.len() - 1 {
                        assert(el.contains(sig_parent(sig1[j])));
                    } else if j == sig.len() - 1 {
                        assert(el.contains(sig_parent(sig1[i])));
                    } else {
                        assert(sig[i] == sig1[i] && sig[j] == sig1[j]);
                    }
                }
                assert forall|i: int| 0 <= i < sig.len() implies evs.contains(
                    sig_parent(#[trigger] sig[i]),
                ) by {
                    if i < sig.len() - 1 {
                        assert(sig[i] == sig1[i]);
                    }
                }
            }
        }
        assert(neg_valid(t));
        assert forall|q: TokenId, g: FactId| #[trigger]
            neg_fwd(t, q, g) <==> (neg_fwd(s, q, g) && !(g == f && hit(q))) by {
            assert(hit(q) <==> (hit1(q) || (q == p && alive.contains(p))));
        }
        assert forall|q: TokenId| #[trigger]
            t.unblocked.contains_key(q) <==> (s.unblocked.contains_key(q) || (hit(q)
                && !t.blocked.contains_key(q))) by {
            assert(hit(q) <==> (hit1(q) || (q == p && alive.contains(p))));
        }
        assert forall|q: TokenId| #[trigger]
            t.unblocked.contains_key(q) implies t.unblocked[q] == if s.unblocked.contains_key(q) {
                s.unblocked[q]
            } else {
                pts(q)
            } by {}
        assert forall|q: TokenId| #[trigger]
            t.blocked.contains_key(q) implies s.blocked.contains_key(q) by {}
        assert(neg_orders_below(t, next + evs.len() as int));
        assert(one_per_parent(sig));
        assert forall|q: TokenId, x: TokenId| #[trigger]
            sig.contains(Signal::Propagate(q, x)) <==> (hit(q) && !t.blocked.contains_key(q) && x
                == pts(q)) by {
            assert(hit(q) <==> (hit1(q) || (q == p && alive.contains(p))));
        }
        assert forall|q: TokenId| #[trigger]
            t.blocked.contains_key(q) && !evs.contains(q) implies t.blocked[q] == s.blocked[q] by {}
        assert forall|q: TokenId| #[trigger]
            s.blocked.contains_key(q) && !evs.contains(q) implies t.blocked.contains_key(q) by {}
    }
}

pub proof fn lemma_neg_node_retract_fact(
    n: NegNode,
    m: JoinRel,
    f: FactId,
    ps: Seq<TokenId>,
    dead: Seq<TokenId>,
    apply: Seq<TokenId>,
    pts: spec_fn(TokenId) -> TokenId,
)
    requires
        neg_node_inv(n, m),
        neg_retract_ok(n, f, ps, dead, apply),
    ensures
        neg_node_inv(neg_retract_fact(n, f, ps, dead, apply, pts).0, m),
        neg_signals_exact(
            n,
            neg_retract_fact(n, f, ps, dead, apply, pts).0,
            m,
            neg_retract_fact(n, f, ps, dead, apply, pts).1,
        ),
{
    let s = n.mem;
    let (s1, evs) = neg_rf_collect(s, f, ps);
    lemma_neg_rf_collect(s, f, ps);
    let s2 = neg_drop_parents(s1, dead);
    lemma_neg_drop_parents(s1, dead);
    let alive = n.parents.difference(dead.to_set());
    assert forall|q: TokenId| #[trigger] alive.contains(q) <==> (n.parents.contains(q)
        && !dead.contains(q)) by {}
    assert forall|q: TokenId| #[trigger]
        apply.contains(q) && alive.contains(q) implies neg_primary_blocker(s2, q) == Some(f) by {
        assert(evs.contains(q));
        assert(neg_primary_blocker(s1, q) == Some(f));
        assert(s1.blocked.contains_key(q));
        assert(s2.blocked.contains_key(q) && s2.blocked[q] == s1.blocked[q]);
    }
    assert(neg_orders_below(s2, n.next_order as int)) by {
        assert forall|q: TokenId| #[trigger] s2.block_order.contains_key(q) implies s2.block_order[q]
            < n.next_order by {
            assert(s1.block_order.contains_key(q));
        }
    }
    lemma_neg_rf_apply(s2, f, apply, alive, n.next_order, pts);
    let (n2, sig) = neg_retract_fact(n, f, ps, dead, apply, pts);
    let t = n2.mem;
    assert(t == neg_rf_apply(s2, f, apply, alive, n.next_order, pts).0);
    // `ps` enumerates exactly the parents that `f` blocks
    assert forall|q: TokenId| #[trigger] ps.contains(q) <==> neg_fwd(s, q, f) by {
        assert(neg_fwd(s, q, f) <==> in_rel(s.fact_to_blocked, f, q));
    }
    assert forall|q: TokenId, g: FactId| #[trigger]
        neg_fwd(t, q, g) <==> (n2.parents.contains(q) && n2.facts.contains(g) && m(q, g)) by {
        assert(neg_fwd(s, q, g) <==> (n.parents.contains(q) && n.facts.contains(g) && m(q, g)));
        assert(neg_fwd(s1, q, g) <==> (neg_fwd(s, q, g) && !(g == f && ps.contains(q)
            && neg_primary_blocker(s, q) != Some(f))));
        assert(neg_fwd(s2, q, g) <==> (neg_fwd(s1, q, g) && !dead.contains(q)));
        if g == f && neg_fwd(s, q, f) && neg_primary_blocker(s, q) == Some(f) && alive.contains(q) {
            assert(apply.contains(q));
        }
    }
    assert forall|q: TokenId| #[trigger] t.blocked.contains_key(q) implies n2.parents.contains(q) by {
        assert(s2.blocked.contains_key(q));
    }
    assert forall|q: TokenId| #[trigger]
        t.unblocked.contains_key(q) <==> (n2.parents.contains(q) && !t.blocked.contains_key(q)) by {
        if n2.parents.contains(q) && !t.blocked.contains_key(q) && !s.unblocked.contains_key(q) {
            // `q` was blocked and lost every blocker: `f` was its only one,
            // hence its primary, hence an applied event.
            assert(s.blocked.contains_key(q));
            let b0 = s.blocked[q][0];
            assert(neg_fwd(s, q, b0));
            lemma_neg_blocked_iff_fwd(t, q);
            assert(!neg_fwd(t, q, b0));
            assert(b0 == f);
            assert(neg_primary_blocker(s, q) == Some(f));
            assert(ps.contains(q));
            assert(evs.contains(q));
            assert(apply.contains(q));
        }
        if t.unblocked.contains_key(q) && s.unblocked.contains_key(q) {
            assert(!s.blocked.contains_key(q));
        }
    }
    assert(neg_orders_below(t, n2.next_order as int));
    // signals, on the concrete memory
    // (spelled out step by step: without the intermediate facts this proof
    // was unstable under unrelated edits elsewhere in the file)
    assert forall|q: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Propagate(q, x)) <==> (!s.unblocked.contains_key(q)
            && t.unblocked.contains_key(q) && t.unblocked[q] == x) by {
        let hit = apply.contains(q) && alive.contains(q);
        assert(sig.contains(Signal::Propagate(q, x)) <==> (hit && !t.blocked.contains_key(q) && x
            == pts(q)));
        assert(t.unblocked.contains_key(q) <==> (s2.unblocked.contains_key(q) || (hit
            && !t.blocked.contains_key(q))));
        assert(s2.unblocked.contains_key(q) <==> (s1.unblocked.contains_key(q) && !dead.contains(
            q,
        )));
        assert(s1.unblocked == s.unblocked);
        if apply.contains(q) {
            assert(evs.contains(q));
            assert(s.blocked.contains_key(q));
            assert(!s.unblocked.contains_key(q));
            assert(!s2.unblocked.contains_key(q));
        }
        if t.unblocked.contains_key(q) && !s2.unblocked.contains_key(q) {
            assert(t.unblocked[q] == pts(q));
        }
    }
    assert forall|q: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Retract(q, x)) <==> (s.unblocked.contains_key(q)
            && !t.unblocked.contains_key(q) && n2.parents.contains(q) && s.unblocked[q] == x) by {}
    assert forall|q: TokenId| #[trigger]
        t.unblocked.contains_key(q) && s.unblocked.contains_key(q) implies t.unblocked[q]
        == s.unblocked[q] by {
        assert(s2.unblocked.contains_key(q));
    }
    lemma_neg_signals_from_concrete(n, n2, m, sig);
}

/// rete.rs:2359 `cleanup_negative_memories_for_token` when a parent token
/// is removed; its pass-through token, a descendant, goes in the same
/// subtree, so the node itself emits no signal.
pub open spec fn neg_retract_parent(n: NegNode, p: TokenId) -> NegNode {
    NegNode { mem: neg_remove_parent_token(n.mem, p), parents: n.parents.remove(p), ..n }
}

pub proof fn lemma_neg_node_retract_parent(n: NegNode, m: JoinRel, p: TokenId)
    requires
        neg_node_inv(n, m),
    ensures
        neg_node_inv(neg_retract_parent(n, p), m),
        neg_signals_exact(n, neg_retract_parent(n, p), m, Seq::empty()),
{
    let n2 = neg_retract_parent(n, p);
    lemma_neg_remove_parent_token(n.mem, p);
    assert forall|q: TokenId, g: FactId| #[trigger]
        neg_fwd(n2.mem, q, g) <==> (n2.parents.contains(q) && n2.facts.contains(g) && m(q, g)) by {
        assert(neg_fwd(n.mem, q, g) <==> (n.parents.contains(q) && n.facts.contains(g) && m(q, g)));
    }
    assert(neg_orders_below(n2.mem, n2.next_order as int)) by {
        assert forall|q: TokenId| #[trigger] n2.mem.block_order.contains_key(q) implies n2.mem.block_order[q]
            < n2.next_order by {
            assert(n.mem.block_order.contains_key(q));
        }
    }
    lemma_neg_signals_from_concrete(n, n2, m, Seq::empty());
}

// --------------------- node operation sequences -------------------------
pub enum NegNodeOp {
    Left(TokenId, Seq<FactId>, TokenId),
    Right(FactId, Seq<TokenId>),
    RetractFact(FactId, Seq<TokenId>, Seq<TokenId>, Seq<TokenId>, spec_fn(TokenId) -> TokenId),
    RetractParent(TokenId),
}

pub open spec fn neg_node_step(n: NegNode, op: NegNodeOp) -> (NegNode, Seq<Signal>) {
    match op {
        NegNodeOp::Left(p, bfs, pt) => neg_left_activate(n, p, bfs, pt),
        NegNodeOp::Right(f, ps) => neg_right_activate(n, f, ps),
        NegNodeOp::RetractFact(f, ps, dead, apply, pts) => neg_retract_fact(
            n,
            f,
            ps,
            dead,
            apply,
            pts,
        ),
        NegNodeOp::RetractParent(p) => (neg_retract_parent(n, p), Seq::empty()),
    }
}

pub open spec fn neg_node_ok(n: NegNode, m: JoinRel, op: NegNodeOp) -> bool {
    match op {
        NegNodeOp::Left(p, bfs, _) => neg_left_ok(n, m, p, bfs),
        NegNodeOp::Right(f, ps) => neg_right_ok(n, m, f, ps),
        NegNodeOp::RetractFact(f, ps, dead, apply, _) => neg_retract_ok(n, f, ps, dead, apply),
        NegNodeOp::RetractParent(_) => true,
    }
}

/// A freshly built node: no parents yet, any alpha-memory contents, any
/// network-wide order counter.
pub open spec fn neg_node_init(facts: Set<FactId>, next_order: nat) -> NegNode {
    NegNode { mem: neg_new(), parents: Set::empty(), facts, next_order }
}

pub open spec fn neg_node_run(n0: NegNode, ops: Seq<NegNodeOp>) -> NegNode
    decreases ops.len(),
{
    if ops.len() == 0 {
        n0
    } else {
        neg_node_step(neg_node_run(n0, ops.drop_last()), ops.last()).0
    }
}

pub open spec fn neg_node_admissible(n0: NegNode, m: JoinRel, ops: Seq<NegNodeOp>) -> bool
    decreases ops.len(),
{
    ops.len() == 0 || (neg_node_admissible(n0, m, ops.drop_last()) && neg_node_ok(
        neg_node_run(n0, ops.drop_last()),
        m,
        ops.last(),
    ))
}

/// THEOREM (negative node, arbitrary finite sequences of left activations,
/// fact assertions, fact retractions and parent retractions): the node
/// invariant holds after every step, so the blocker lists equal the
/// from-scratch matches, the pass-through exists iff the parent is unblocked,
/// `validate_consistency` passes, and every step's signals are exactly the
/// ground-truth blocked <-> unblocked transitions.
pub proof fn theorem_neg_node_sequences(
    facts: Set<FactId>,
    next_order: nat,
    m: JoinRel,
    ops: Seq<NegNodeOp>,
)
    requires
        neg_node_admissible(neg_node_init(facts, next_order), m, ops),
    ensures
        neg_node_inv(neg_node_run(neg_node_init(facts, next_order), ops), m),
        forall|p: TokenId|
            #![trigger neg_node_run(neg_node_init(facts, next_order), ops).mem.unblocked.contains_key(p)]
            neg_node_run(neg_node_init(facts, next_order), ops).mem.unblocked.contains_key(p)
                <==> neg_gt_unblocked(neg_node_run(neg_node_init(facts, next_order), ops), m, p),
        neg_validate_consistency(neg_node_run(neg_node_init(facts, next_order), ops).mem),
        ops.len() > 0 ==> neg_signals_exact(
            neg_node_run(neg_node_init(facts, next_order), ops.drop_last()),
            neg_node_run(neg_node_init(facts, next_order), ops),
            m,
            neg_node_step(
                neg_node_run(neg_node_init(facts, next_order), ops.drop_last()),
                ops.last(),
            ).1,
        ),
    decreases ops.len(),
{
    let n0 = neg_node_init(facts, next_order);
    if ops.len() == 0 {
        lemma_neg_new();
        assert forall|p: TokenId, f: FactId| #[trigger]
            neg_fwd(n0.mem, p, f) <==> (n0.parents.contains(p) && n0.facts.contains(f) && m(p, f)) by {}
    } else {
        theorem_neg_node_sequences(facts, next_order, m, ops.drop_last());
        let n = neg_node_run(n0, ops.drop_last());
        match ops.last() {
            NegNodeOp::Left(p, bfs, pt) => lemma_neg_node_left(n, m, p, bfs, pt),
            NegNodeOp::Right(f, ps) => lemma_neg_node_right(n, m, f, ps),
            NegNodeOp::RetractFact(f, ps, dead, apply, pts) => lemma_neg_node_retract_fact(
                n,
                m,
                f,
                ps,
                dead,
                apply,
                pts,
            ),
            NegNodeOp::RetractParent(p) => lemma_neg_node_retract_parent(n, m, p),
        }
    }
    let nf = neg_node_run(n0, ops);
    assert forall|p: TokenId| #[trigger]
        nf.mem.unblocked.contains_key(p) <==> neg_gt_unblocked(nf, m, p) by {
        lemma_neg_node_passthrough(nf, m, p);
    }
    lemma_neg_valid_implies_validate(nf.mem);
}

// =====================================================================
// Section 4. Exists node protocol (crates/ferric-rules-core/src/rete.rs)
// =====================================================================
pub struct ExNode {
    pub mem: ExMem,
    /// live parent tokens in the upstream beta memory
    pub parents: Set<TokenId>,
    /// facts in the node's alpha memory
    pub facts: Set<FactId>,
}

pub open spec fn ex_node_inv(n: ExNode, m: JoinRel) -> bool {
    &&& ex_wf(n.mem)
    &&& forall|p: TokenId, f: FactId| #[trigger]
        in_rel(n.mem.support, p, f) <==> (n.parents.contains(p) && n.facts.contains(f) && m(p, f))
    &&& forall|p: TokenId| #[trigger]
        n.mem.satisfied.contains_key(p) <==> n.mem.support.contains_key(p)
}

/// Ground-truth "supported": live, and some fact of the alpha memory matches.
pub open spec fn ex_gt_supported(n: ExNode, m: JoinRel, p: TokenId) -> bool {
    n.parents.contains(p) && !gt_matches(n.facts, m, p).is_empty()
}

pub open spec fn ex_signals_exact(n: ExNode, n2: ExNode, m: JoinRel, sig: Seq<Signal>) -> bool {
    &&& one_per_parent(sig)
    &&& forall|p: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Propagate(p, x)) <==> (!ex_gt_supported(n, m, p) && ex_gt_supported(
            n2,
            m,
            p,
        ) && n2.mem.satisfied[p] == x)
    &&& forall|p: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Retract(p, x)) <==> (ex_gt_supported(n, m, p) && !ex_gt_supported(
            n2,
            m,
            p,
        ) && n2.parents.contains(p) && n.mem.satisfied[p] == x)
    // a parent that stays supported keeps its pass-through token
    &&& forall|p: TokenId| #![trigger n2.mem.satisfied[p], n.mem.satisfied[p]]
        ex_gt_supported(n2, m, p) && ex_gt_supported(n, m, p) ==> n2.mem.satisfied[p]
            == n.mem.satisfied[p]
}

/// A parent's stored support set is exactly its from-scratch match set.
pub proof fn lemma_ex_node_support_set(
    support: Map<TokenId, Set<FactId>>,
    parents: Set<TokenId>,
    facts: Set<FactId>,
    m: JoinRel,
    p: TokenId,
)
    requires
        no_empty_sets(support),
        forall|q: TokenId, f: FactId| #[trigger]
            in_rel(support, q, f) <==> (parents.contains(q) && facts.contains(f) && m(q, f)),
    ensures
        support.contains_key(p) ==> support[p] == gt_matches(facts, m, p),
        support.contains_key(p) <==> (parents.contains(p) && !gt_matches(facts, m, p).is_empty()),
{
    let g = gt_matches(facts, m, p);
    if support.contains_key(p) {
        let sp = support[p];
        assert(!sp.is_empty());
        let f0 = sp.choose();
        assert(sp.contains(f0));
        assert(in_rel(support, p, f0));
        assert forall|f: FactId| sp.contains(f) <==> g.contains(f) by {
            assert(in_rel(support, p, f) <==> (parents.contains(p) && facts.contains(f) && m(p, f)));
        }
        assert(sp =~= g);
        assert(g.contains(f0));
    } else if parents.contains(p) {
        assert forall|f: FactId| !g.contains(f) by {
            assert(!in_rel(support, p, f));
            assert(in_rel(support, p, f) <==> (parents.contains(p) && facts.contains(f) && m(p, f)));
        }
        assert(g =~= Set::empty());
    }
}

/// THEOREM (pass-through iff supported; incremental = from scratch).
pub proof fn lemma_ex_node_passthrough(n: ExNode, m: JoinRel, p: TokenId)
    requires
        ex_node_inv(n, m),
    ensures
        n.mem.satisfied.contains_key(p) <==> ex_gt_supported(n, m, p),
        n.mem.support.contains_key(p) ==> n.mem.support[p] == gt_matches(n.facts, m, p),
        ex_support_count(n.mem, p) == if n.parents.contains(p) {
            gt_matches(n.facts, m, p).len()
        } else {
            0
        },
        ex_validate_consistency(n.mem),
{
    lemma_ex_node_support_set(n.mem.support, n.parents, n.facts, m, p);
    let g = gt_matches(n.facts, m, p);
    if n.parents.contains(p) && !n.mem.support.contains_key(p) {
        assert(g =~= Set::empty());
    }
    assert(n.mem.satisfied.contains_key(p) <==> n.mem.support.contains_key(p));
    lemma_ex_valid_implies_validate(n.mem);
}

pub proof fn lemma_ex_signals_from_concrete(n: ExNode, n2: ExNode, m: JoinRel, sig: Seq<Signal>)
    requires
        ex_node_inv(n, m),
        ex_node_inv(n2, m),
        one_per_parent(sig),
        forall|p: TokenId, x: TokenId| #[trigger]
            sig.contains(Signal::Propagate(p, x)) <==> (!n.mem.satisfied.contains_key(p)
                && n2.mem.satisfied.contains_key(p) && n2.mem.satisfied[p] == x),
        forall|p: TokenId, x: TokenId| #[trigger]
            sig.contains(Signal::Retract(p, x)) <==> (n.mem.satisfied.contains_key(p)
                && !n2.mem.satisfied.contains_key(p) && n2.parents.contains(p)
                && n.mem.satisfied[p] == x),
        forall|p: TokenId| #[trigger]
            n2.mem.satisfied.contains_key(p) && n.mem.satisfied.contains_key(p)
                ==> n2.mem.satisfied[p] == n.mem.satisfied[p],
    ensures
        ex_signals_exact(n, n2, m, sig),
{
    assert forall|p: TokenId| #![trigger n2.mem.satisfied[p], n.mem.satisfied[p]]
        ex_gt_supported(n2, m, p) && ex_gt_supported(n, m, p) implies n2.mem.satisfied[p]
        == n.mem.satisfied[p] by {
        lemma_ex_node_passthrough(n, m, p);
        lemma_ex_node_passthrough(n2, m, p);
    }
    assert forall|p: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Propagate(p, x)) <==> (!ex_gt_supported(n, m, p) && ex_gt_supported(
            n2,
            m,
            p,
        ) && n2.mem.satisfied[p] == x) by {
        lemma_ex_node_passthrough(n, m, p);
        lemma_ex_node_passthrough(n2, m, p);
    }
    assert forall|p: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Retract(p, x)) <==> (ex_gt_supported(n, m, p) && !ex_gt_supported(
            n2,
            m,
            p,
        ) && n2.parents.contains(p) && n.mem.satisfied[p] == x) by {
        lemma_ex_node_passthrough(n, m, p);
        lemma_ex_node_passthrough(n2, m, p);
    }
}

// ----------------------------- left activation -------------------------
/// rete.rs:2451 `for fact_id in supporting_facts { add_support(p, fact_id, order) }`
pub open spec fn ex_add_supports(s: ExMem, p: TokenId, fs: Seq<FactId>) -> ExMem
    decreases fs.len(),
{
    if fs.len() == 0 {
        s
    } else {
        ex_add_support(ex_add_supports(s, p, fs.drop_last()), p, fs.last()).0
    }
}

/// rete.rs:2418 `exists_left_activate`
pub open spec fn ex_left_activate(n: ExNode, p: TokenId, sfs: Seq<FactId>, pt: TokenId) -> (
    ExNode,
    Seq<Signal>,
) {
    let s1 = ex_add_supports(n.mem, p, sfs);
    let parents = n.parents.insert(p);
    if sfs.len() > 0 {
        // 2118-2141
        (ExNode { mem: ex_set_satisfied(s1, p, pt), parents, ..n }, seq![Signal::Propagate(p, pt)])
    } else {
        (ExNode { mem: s1, parents, ..n }, Seq::empty())
    }
}

pub open spec fn ex_left_ok(n: ExNode, m: JoinRel, p: TokenId, sfs: Seq<FactId>) -> bool {
    &&& !n.parents.contains(p)
    &&& forall|f: FactId| #[trigger] sfs.contains(f) <==> (n.facts.contains(f) && m(p, f))
}

pub proof fn lemma_ex_add_supports(s: ExMem, p: TokenId, fs: Seq<FactId>)
    requires
        ex_wf(s),
    ensures
        ({
            let t = ex_add_supports(s, p, fs);
            &&& ex_wf(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) || (q == p && fs.contains(
                    g,
                )))
            &&& t.satisfied == s.satisfied
        }),
    decreases fs.len(),
{
    if fs.len() > 0 {
        let prev = ex_add_supports(s, p, fs.drop_last());
        lemma_ex_add_supports(s, p, fs.drop_last());
        lemma_ex_add_support(prev, p, fs.last());
        let t = ex_add_supports(s, p, fs);
        assert forall|q: TokenId, g: FactId| #[trigger]
            in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) || (q == p && fs.contains(g))) by {
            lemma_seq_contains_drop_last(fs, g);
        }
    }
}

pub proof fn lemma_ex_node_left(n: ExNode, m: JoinRel, p: TokenId, sfs: Seq<FactId>, pt: TokenId)
    requires
        ex_node_inv(n, m),
        ex_left_ok(n, m, p, sfs),
    ensures
        ex_node_inv(ex_left_activate(n, p, sfs, pt).0, m),
        ex_signals_exact(n, ex_left_activate(n, p, sfs, pt).0, m, ex_left_activate(n, p, sfs, pt).1),
{
    let (n2, sig) = ex_left_activate(n, p, sfs, pt);
    lemma_ex_add_supports(n.mem, p, sfs);
    let s1 = ex_add_supports(n.mem, p, sfs);
    assert(!n.mem.support.contains_key(p)) by {
        lemma_dom_has(n.mem.support, p);
    }
    assert forall|q: TokenId, g: FactId| #[trigger]
        in_rel(n2.mem.support, q, g) <==> (n2.parents.contains(q) && n2.facts.contains(g) && m(q, g)) by {
        assert(in_rel(n.mem.support, q, g) <==> (n.parents.contains(q) && n.facts.contains(g) && m(
            q,
            g,
        )));
    }
    assert(n2.mem.support == s1.support);
    assert forall|q: TokenId| #[trigger]
        n2.mem.satisfied.contains_key(q) <==> n2.mem.support.contains_key(q) by {
        assert(n.mem.satisfied.contains_key(q) <==> n.mem.support.contains_key(q));
        assert(n2.mem.satisfied.contains_key(q) <==> (n.mem.satisfied.contains_key(q) || (q == p
            && sfs.len() > 0)));
        if q == p && sfs.len() > 0 {
            assert(sfs.contains(sfs[0]));
            assert(in_rel(s1.support, p, sfs[0]));
        }
        if n.mem.support.contains_key(q) {
            assert(!n.mem.support[q].is_empty());
            let g = n.mem.support[q].choose();
            assert(in_rel(n.mem.support, q, g));
            assert(in_rel(s1.support, q, g));
        }
        if s1.support.contains_key(q) {
            assert(!s1.support[q].is_empty());
            let g = s1.support[q].choose();
            assert(in_rel(s1.support, q, g));
            if !(q == p && sfs.contains(g)) {
                assert(in_rel(n.mem.support, q, g));
            } else {
                assert(sfs.len() > 0);
            }
        }
    }
    if sfs.len() > 0 {
        assert(sig[0] == Signal::Propagate(p, pt));
    }
    assert forall|q: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Propagate(q, x)) <==> (!n.mem.satisfied.contains_key(q)
            && n2.mem.satisfied.contains_key(q) && n2.mem.satisfied[q] == x) by {
        if sig.contains(Signal::Propagate(q, x)) {
            let i = choose|i: int| 0 <= i < sig.len() && sig[i] == Signal::Propagate(q, x);
            assert(i == 0);
        }
    }
    assert forall|q: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Retract(q, x)) <==> (n.mem.satisfied.contains_key(q)
            && !n2.mem.satisfied.contains_key(q) && n2.parents.contains(q) && n.mem.satisfied[q]
            == x) by {
        if sig.contains(Signal::Retract(q, x)) {
            let i = choose|i: int| 0 <= i < sig.len() && sig[i] == Signal::Retract(q, x);
            assert(i == 0);
        }
    }
    lemma_ex_signals_from_concrete(n, n2, m, sig);
}

// ----------------------------- right activation ------------------------
/// rete.rs:2463 `support_parent`: each matching parent gains `f`; a 0 -> 1 support
/// transition creates and propagates a pass-through `pts(p)`.
pub open spec fn ex_ra(s: ExMem, f: FactId, ps: Seq<TokenId>, pts: spec_fn(TokenId) -> TokenId) -> (
    ExMem,
    Seq<Signal>,
)
    decreases ps.len(),
{
    if ps.len() == 0 {
        (s, Seq::empty())
    } else {
        let (s1, sig) = ex_ra(s, f, ps.drop_last(), pts);
        let p = ps.last();
        let old_count = ex_support_count(s1, p);  // 2214
        let (s2, new_count) = ex_add_support(s1, p, f);  // 2215
        if old_count == 0 && new_count > 0 {
            // 2217-2245
            (ex_set_satisfied(s2, p, pts(p)), sig.push(Signal::Propagate(p, pts(p))))
        } else {
            (s2, sig)
        }
    }
}

/// rete.rs:1572 `right_activate` at an exists node: `ps` are the parent tokens
/// the new fact matches (`compare_matches`).
pub open spec fn ex_right_activate(
    n: ExNode,
    f: FactId,
    ps: Seq<TokenId>,
    pts: spec_fn(TokenId) -> TokenId,
) -> (ExNode, Seq<Signal>) {
    let (s, sig) = ex_ra(n.mem, f, ps, pts);
    (ExNode { mem: s, facts: n.facts.insert(f), ..n }, sig)
}

pub open spec fn ex_right_ok(n: ExNode, m: JoinRel, f: FactId, ps: Seq<TokenId>) -> bool {
    &&& !n.facts.contains(f)
    &&& ps.no_duplicates()
    &&& forall|p: TokenId| #[trigger] ps.contains(p) <==> (n.parents.contains(p) && m(p, f))
}

pub proof fn lemma_ex_ra(s: ExMem, f: FactId, ps: Seq<TokenId>, pts: spec_fn(TokenId) -> TokenId)
    requires
        ex_wf(s),
        ps.no_duplicates(),
    ensures
        ({
            let (t, sig) = ex_ra(s, f, ps, pts);
            &&& ex_wf(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) || (g == f && ps.contains(q)))
            &&& forall|q: TokenId| #[trigger]
                t.satisfied.contains_key(q) <==> (s.satisfied.contains_key(q) || (ps.contains(q)
                    && !s.support.contains_key(q)))
            &&& forall|q: TokenId| #[trigger]
                t.satisfied.contains_key(q) ==> t.satisfied[q] == if ps.contains(q)
                    && !s.support.contains_key(q) {
                    pts(q)
                } else {
                    s.satisfied[q]
                }
            &&& one_per_parent(sig)
            &&& forall|q: TokenId, x: TokenId| #[trigger]
                sig.contains(Signal::Propagate(q, x)) <==> (ps.contains(q)
                    && !s.support.contains_key(q) && x == pts(q))
            &&& forall|q: TokenId, x: TokenId| !(#[trigger] sig.contains(Signal::Retract(q, x)))
            &&& forall|i: int| 0 <= i < sig.len() ==> ps.contains(sig_parent(#[trigger] sig[i]))
        }),
    decreases ps.len(),
{
    if ps.len() > 0 {
        let pl = ps.drop_last();
        let p = ps.last();
        assert(pl.no_duplicates());
        lemma_ex_ra(s, f, pl, pts);
        let (s1, sig1) = ex_ra(s, f, pl, pts);
        assert(!pl.contains(p)) by {
            if pl.contains(p) {
                let i = choose|i: int| 0 <= i < pl.len() && pl[i] == p;
                assert(ps[i] == ps[ps.len() - 1]);
            }
        }
        assert forall|q: TokenId| #[trigger] ps.contains(q) <==> (pl.contains(q) || q == p) by {
            lemma_seq_contains_drop_last(ps, q);
        }
        // `p`'s support is untouched by the earlier parents
        lemma_ex_count(s1, p);
        lemma_ex_count(s, p);
        assert(s1.support.contains_key(p) == s.support.contains_key(p)) by {
            lemma_dom_has(s1.support, p);
            lemma_dom_has(s.support, p);
            if s.support.contains_key(p) {
                let g = choose|g: FactId| in_rel(s.support, p, g);
                assert(in_rel(s1.support, p, g));
            }
            if s1.support.contains_key(p) {
                let g = choose|g: FactId| in_rel(s1.support, p, g);
                assert(in_rel(s.support, p, g));
            }
        }
        lemma_ex_add_support(s1, p, f);
        let (s2, c) = ex_add_support(s1, p, f);
        let (t, sig) = ex_ra(s, f, ps, pts);
        assert(forall|x: TokenId| #[trigger] sig1.contains(Signal::Propagate(p, x)) ==> false) by {
            assert forall|x: TokenId| #[trigger] sig1.contains(Signal::Propagate(p, x)) implies false by {
                let i = choose|i: int| 0 <= i < sig1.len() && sig1[i] == Signal::Propagate(p, x);
                assert(pl.contains(sig_parent(sig1[i])));
            }
        }
        if ex_support_count(s1, p) == 0 && c > 0 {
            assert(sig == sig1.push(Signal::Propagate(p, pts(p))));
            assert(sig.drop_last() == sig1);
            assert forall|q: TokenId, x: TokenId| #[trigger]
                sig.contains(Signal::Propagate(q, x)) <==> (ps.contains(q)
                    && !s.support.contains_key(q) && x == pts(q)) by {
                lemma_seq_contains_drop_last(sig, Signal::Propagate(q, x));
            }
            assert forall|q: TokenId, x: TokenId| !(#[trigger] sig.contains(Signal::Retract(q, x))) by {
                lemma_seq_contains_drop_last(sig, Signal::Retract(q, x));
            }
            assert forall|i: int, j: int|
                0 <= i < sig.len() && 0 <= j < sig.len() && i != j implies sig_parent(
                #[trigger] sig[i],
            ) != sig_parent(#[trigger] sig[j]) by {
                if i == sig.len() - 1 {
                    assert(pl.contains(sig_parent(sig1[j])));
                } else if j == sig.len() - 1 {
                    assert(pl.contains(sig_parent(sig1[i])));
                } else {
                    assert(sig[i] == sig1[i] && sig[j] == sig1[j]);
                }
            }
            assert forall|i: int| 0 <= i < sig.len() implies ps.contains(
                sig_parent(#[trigger] sig[i]),
            ) by {
                if i < sig.len() - 1 {
                    assert(sig[i] == sig1[i]);
                }
            }
        } else {
            assert(t == s2 && sig == sig1);
        }
        assert forall|q: TokenId, g: FactId| #[trigger]
            in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) || (g == f && ps.contains(q))) by {}
    }
}

pub proof fn lemma_ex_node_right(
    n: ExNode,
    m: JoinRel,
    f: FactId,
    ps: Seq<TokenId>,
    pts: spec_fn(TokenId) -> TokenId,
)
    requires
        ex_node_inv(n, m),
        ex_right_ok(n, m, f, ps),
    ensures
        ex_node_inv(ex_right_activate(n, f, ps, pts).0, m),
        ex_signals_exact(
            n,
            ex_right_activate(n, f, ps, pts).0,
            m,
            ex_right_activate(n, f, ps, pts).1,
        ),
{
    lemma_ex_ra(n.mem, f, ps, pts);
    let (n2, sig) = ex_right_activate(n, f, ps, pts);
    assert forall|q: TokenId, g: FactId| #[trigger]
        in_rel(n2.mem.support, q, g) <==> (n2.parents.contains(q) && n2.facts.contains(g) && m(q, g)) by {
        assert(in_rel(n.mem.support, q, g) <==> (n.parents.contains(q) && n.facts.contains(g) && m(
            q,
            g,
        )));
    }
    assert forall|q: TokenId| #[trigger]
        n2.mem.satisfied.contains_key(q) <==> n2.mem.support.contains_key(q) by {
        assert(n.mem.satisfied.contains_key(q) <==> n.mem.support.contains_key(q));
        if ps.contains(q) {
            assert(in_rel(n2.mem.support, q, f));
        }
        if n.mem.support.contains_key(q) {
            assert(!n.mem.support[q].is_empty());
            let g = n.mem.support[q].choose();
            assert(in_rel(n.mem.support, q, g));
            assert(in_rel(n2.mem.support, q, g));
        }
        if n2.mem.support.contains_key(q) && !n.mem.support.contains_key(q) {
            assert(!n2.mem.support[q].is_empty());
            let g = n2.mem.support[q].choose();
            assert(in_rel(n2.mem.support, q, g));
            assert(!in_rel(n.mem.support, q, g));
            assert(ps.contains(q));
        }
    }
    assert forall|q: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Propagate(q, x)) <==> (!n.mem.satisfied.contains_key(q)
            && n2.mem.satisfied.contains_key(q) && n2.mem.satisfied[q] == x) by {}
    assert forall|q: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Retract(q, x)) <==> (n.mem.satisfied.contains_key(q)
            && !n2.mem.satisfied.contains_key(q) && n2.parents.contains(q) && n.mem.satisfied[q]
            == x) by {}
    lemma_ex_signals_from_concrete(n, n2, m, sig);
}

// ----------------------------- fact retraction -------------------------
/// rete.rs:2359 `cleanup_negative_memories_for_token`: `remove_parent_token` for parent tokens removed by the
/// same retraction, which runs before `apply_exists_retraction`.
pub open spec fn ex_drop_parents(s: ExMem, dead: Seq<TokenId>) -> ExMem
    decreases dead.len(),
{
    if dead.len() == 0 {
        s
    } else {
        ex_remove_parent_token(ex_drop_parents(s, dead.drop_last()), dead.last())
    }
}

/// rete.rs:2503 `apply_exists_retraction`: drop `f`'s support; an N -> 0 transition retracts the
/// pass-through.
pub open spec fn ex_rf(s: ExMem, f: FactId, ps: Seq<TokenId>) -> (ExMem, Seq<Signal>)
    decreases ps.len(),
{
    if ps.len() == 0 {
        (s, Seq::empty())
    } else {
        let (s1, sig) = ex_rf(s, f, ps.drop_last());
        let p = ps.last();
        let (s2, (new_count, was_removed)) = ex_remove_support(s1, p, f);  // 2291-2292
        if was_removed && new_count == 0 {
            // 2294-2303
            let (s3, pt) = ex_remove_satisfied(s2, p);
            match pt {
                Some(x) => (s3, sig.push(Signal::Retract(p, x))),
                None => (s3, sig),
            }
        } else {
            (s2, sig)
        }
    }
}

/// rete/retract.rs:97 `retract_fact` restricted to one exists node: `ps` enumerates
/// `parents_supported_by(f)` (`collect_match_retractions`) before dead parents
/// are cleaned up; `apply_exists_retraction` then finds no support for those.
pub open spec fn ex_retract_fact(n: ExNode, f: FactId, dead: Seq<TokenId>, ps: Seq<TokenId>) -> (
    ExNode,
    Seq<Signal>,
) {
    let s1 = ex_drop_parents(n.mem, dead);
    let (s2, sig) = ex_rf(s1, f, ps);
    (
        ExNode { mem: s2, parents: n.parents.difference(dead.to_set()), facts: n.facts.remove(f) },
        sig,
    )
}

pub open spec fn ex_retract_ok(n: ExNode, f: FactId, dead: Seq<TokenId>, ps: Seq<TokenId>) -> bool {
    &&& n.facts.contains(f)
    &&& ps.no_duplicates()
    &&& forall|p: TokenId| #[trigger]
        ps.contains(p) <==> ex_parents_supported_by(n.mem, f).contains(p)
}

pub proof fn lemma_ex_drop_parents(s: ExMem, dead: Seq<TokenId>)
    requires
        ex_wf(s),
    ensures
        ({
            let t = ex_drop_parents(s, dead);
            &&& ex_wf(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) && !dead.contains(q))
            &&& forall|q: TokenId| #[trigger]
                t.satisfied.contains_key(q) <==> (s.satisfied.contains_key(q) && !dead.contains(q))
            &&& forall|q: TokenId| #[trigger]
                t.satisfied.contains_key(q) ==> t.satisfied[q] == s.satisfied[q]
        }),
    decreases dead.len(),
{
    if dead.len() > 0 {
        let prev = ex_drop_parents(s, dead.drop_last());
        lemma_ex_drop_parents(s, dead.drop_last());
        lemma_ex_remove_parent_token(prev, dead.last());
        let t = ex_drop_parents(s, dead);
        assert forall|q: TokenId, g: FactId| #[trigger]
            in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) && !dead.contains(q)) by {
            lemma_seq_contains_drop_last(dead, q);
        }
        assert forall|q: TokenId| #[trigger]
            t.satisfied.contains_key(q) <==> (s.satisfied.contains_key(q) && !dead.contains(q)) by {
            lemma_seq_contains_drop_last(dead, q);
        }
    }
}

pub proof fn lemma_ex_rf(s: ExMem, f: FactId, ps: Seq<TokenId>)
    requires
        ex_wf(s),
        ps.no_duplicates(),
        forall|q: TokenId| #[trigger] s.satisfied.contains_key(q) <==> s.support.contains_key(q),
    ensures
        ({
            let (t, sig) = ex_rf(s, f, ps);
            &&& ex_wf(t)
            &&& forall|q: TokenId, g: FactId| #[trigger]
                in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) && !(g == f && ps.contains(
                    q,
                )))
            &&& forall|q: TokenId| #[trigger]
                t.satisfied.contains_key(q) <==> t.support.contains_key(q)
            &&& forall|q: TokenId| #[trigger]
                t.satisfied.contains_key(q) ==> t.satisfied[q] == s.satisfied[q]
            &&& forall|q: TokenId| #[trigger] t.support.contains_key(q) ==> s.support.contains_key(q)
            &&& one_per_parent(sig)
            &&& forall|q: TokenId, x: TokenId| !(#[trigger] sig.contains(Signal::Propagate(q, x)))
            &&& forall|q: TokenId, x: TokenId| #[trigger]
                sig.contains(Signal::Retract(q, x)) <==> (s.support.contains_key(q)
                    && !t.support.contains_key(q) && x == s.satisfied[q])
            &&& forall|i: int| 0 <= i < sig.len() ==> ps.contains(sig_parent(#[trigger] sig[i]))
        }),
    decreases ps.len(),
{
    if ps.len() > 0 {
        let pl = ps.drop_last();
        let p = ps.last();
        assert(pl.no_duplicates());
        lemma_ex_rf(s, f, pl);
        let (s1, sig1) = ex_rf(s, f, pl);
        assert(!pl.contains(p)) by {
            if pl.contains(p) {
                let i = choose|i: int| 0 <= i < pl.len() && pl[i] == p;
                assert(ps[i] == ps[ps.len() - 1]);
            }
        }
        assert forall|q: TokenId| #[trigger] ps.contains(q) <==> (pl.contains(q) || q == p) by {
            lemma_seq_contains_drop_last(ps, q);
        }
        lemma_ex_remove_support(s1, p, f);
        let (s2, (c, removed)) = ex_remove_support(s1, p, f);
        lemma_ex_count(s2, p);
        lemma_dom_has(s1.support, p);
        lemma_dom_has(s2.support, p);
        lemma_dom_has(s.support, p);
        // `p`'s support set was untouched by the earlier parents
        assert(s1.support.contains_key(p) == s.support.contains_key(p)) by {
            if s.support.contains_key(p) {
                let g = choose|g: FactId| in_rel(s.support, p, g);
                assert(in_rel(s1.support, p, g));
            }
        }
        assert((removed && c == 0) <==> (s1.support.contains_key(p) && !s2.support.contains_key(p)))
            by {
            if s1.support.contains_key(p) && !s2.support.contains_key(p) {
                let g = choose|g: FactId| in_rel(s1.support, p, g);
                assert(!in_rel(s2.support, p, g));
            }
        }
        assert(forall|x: TokenId| #[trigger] sig1.contains(Signal::Retract(p, x)) ==> false) by {
            assert forall|x: TokenId| #[trigger] sig1.contains(Signal::Retract(p, x)) implies false by {
                let i = choose|i: int| 0 <= i < sig1.len() && sig1[i] == Signal::Retract(p, x);
                assert(pl.contains(sig_parent(sig1[i])));
            }
        }
        let (t, sig) = ex_rf(s, f, ps);
        if removed && c == 0 {
            assert(s1.satisfied.contains_key(p));
            assert(s1.satisfied[p] == s.satisfied[p]);
            assert(sig == sig1.push(Signal::Retract(p, s.satisfied[p])));
            assert(sig.drop_last() == sig1);
            assert forall|q: TokenId, x: TokenId| !(#[trigger] sig.contains(
                Signal::Propagate(q, x),
            )) by {
                lemma_seq_contains_drop_last(sig, Signal::Propagate(q, x));
            }
            assert forall|q: TokenId, x: TokenId| #[trigger]
                sig.contains(Signal::Retract(q, x)) <==> (s.support.contains_key(q)
                    && !t.support.contains_key(q) && x == s.satisfied[q]) by {
                lemma_seq_contains_drop_last(sig, Signal::Retract(q, x));
            }
            assert forall|i: int, j: int|
                0 <= i < sig.len() && 0 <= j < sig.len() && i != j implies sig_parent(
                #[trigger] sig[i],
            ) != sig_parent(#[trigger] sig[j]) by {
                if i == sig.len() - 1 {
                    assert(pl.contains(sig_parent(sig1[j])));
                } else if j == sig.len() - 1 {
                    assert(pl.contains(sig_parent(sig1[i])));
                } else {
                    assert(sig[i] == sig1[i] && sig[j] == sig1[j]);
                }
            }
            assert forall|i: int| 0 <= i < sig.len() implies ps.contains(
                sig_parent(#[trigger] sig[i]),
            ) by {
                if i < sig.len() - 1 {
                    assert(sig[i] == sig1[i]);
                }
            }
        } else {
            assert(t == s2 && sig == sig1);
        }
        assert forall|q: TokenId, g: FactId| #[trigger]
            in_rel(t.support, q, g) <==> (in_rel(s.support, q, g) && !(g == f && ps.contains(q))) by {}
        assert forall|q: TokenId| #[trigger] t.support.contains_key(q) implies s.support.contains_key(
            q,
        ) by {}
    }
}

pub proof fn lemma_ex_node_retract_fact(
    n: ExNode,
    m: JoinRel,
    f: FactId,
    dead: Seq<TokenId>,
    ps: Seq<TokenId>,
)
    requires
        ex_node_inv(n, m),
        ex_retract_ok(n, f, dead, ps),
    ensures
        ex_node_inv(ex_retract_fact(n, f, dead, ps).0, m),
        ex_signals_exact(n, ex_retract_fact(n, f, dead, ps).0, m, ex_retract_fact(n, f, dead, ps).1),
{
    let s1 = ex_drop_parents(n.mem, dead);
    lemma_ex_drop_parents(n.mem, dead);
    assert forall|q: TokenId| #[trigger] s1.satisfied.contains_key(q) <==> s1.support.contains_key(q)
        by {
        lemma_dom_has(s1.support, q);
        lemma_dom_has(n.mem.support, q);
        if n.mem.support.contains_key(q) && !dead.contains(q) {
            let g = choose|g: FactId| in_rel(n.mem.support, q, g);
            assert(in_rel(s1.support, q, g));
        }
    }
    lemma_ex_rf(s1, f, ps);
    let (n2, sig) = ex_retract_fact(n, f, dead, ps);
    let t = n2.mem;
    assert forall|q: TokenId| #[trigger] ps.contains(q) <==> in_rel(n.mem.support, q, f) by {
        assert(in_rel(n.mem.support, q, f) <==> in_rel(n.mem.fact_to_parents, f, q));
    }
    assert forall|q: TokenId, g: FactId| #[trigger]
        in_rel(t.support, q, g) <==> (n2.parents.contains(q) && n2.facts.contains(g) && m(q, g)) by {
        assert(in_rel(n.mem.support, q, g) <==> (n.parents.contains(q) && n.facts.contains(g) && m(
            q,
            g,
        )));
    }
    assert forall|q: TokenId| #[trigger] s1.support.contains_key(q) <==> (
    n.mem.support.contains_key(q) && !dead.contains(q)) by {
        assert(s1.satisfied.contains_key(q) <==> s1.support.contains_key(q));
        assert(n.mem.satisfied.contains_key(q) <==> n.mem.support.contains_key(q));
        assert(s1.satisfied.contains_key(q) <==> (n.mem.satisfied.contains_key(q) && !dead.contains(
            q,
        )));
    }
    assert forall|q: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Propagate(q, x)) <==> (!n.mem.satisfied.contains_key(q)
            && t.satisfied.contains_key(q) && t.satisfied[q] == x) by {
        assert(!sig.contains(Signal::Propagate(q, x)));
        if t.satisfied.contains_key(q) {
            assert(t.support.contains_key(q));
            assert(s1.support.contains_key(q));
            assert(n.mem.support.contains_key(q));
            assert(n.mem.satisfied.contains_key(q));
        }
    }
    assert forall|q: TokenId, x: TokenId| #[trigger]
        sig.contains(Signal::Retract(q, x)) <==> (n.mem.satisfied.contains_key(q)
            && !t.satisfied.contains_key(q) && n2.parents.contains(q) && n.mem.satisfied[q] == x) by {
        assert(sig.contains(Signal::Retract(q, x)) <==> (s1.support.contains_key(q)
            && !t.support.contains_key(q) && x == s1.satisfied[q]));
        assert(t.satisfied.contains_key(q) <==> t.support.contains_key(q));
        assert(n.mem.satisfied.contains_key(q) <==> n.mem.support.contains_key(q));
        assert(n2.parents.contains(q) <==> (n.parents.contains(q) && !dead.contains(q)));
        if n.mem.support.contains_key(q) {
            assert(!n.mem.support[q].is_empty());
            let g = n.mem.support[q].choose();
            assert(in_rel(n.mem.support, q, g));
            assert(n.parents.contains(q));
        }
        if s1.support.contains_key(q) {
            assert(s1.satisfied.contains_key(q));
            assert(s1.satisfied[q] == n.mem.satisfied[q]);
        }
    }
    assert forall|q: TokenId| #[trigger]
        t.satisfied.contains_key(q) && n.mem.satisfied.contains_key(q) implies t.satisfied[q]
        == n.mem.satisfied[q] by {
        assert(t.support.contains_key(q));
        assert(s1.support.contains_key(q));
        assert(s1.satisfied.contains_key(q));
    }
    lemma_ex_signals_from_concrete(n, n2, m, sig);
}

/// rete.rs:2359 cleanup for a removed parent token (its pass-through
/// is a descendant removed by the same cascade).
pub open spec fn ex_retract_parent(n: ExNode, p: TokenId) -> ExNode {
    ExNode { mem: ex_remove_parent_token(n.mem, p), parents: n.parents.remove(p), ..n }
}

pub proof fn lemma_ex_node_retract_parent(n: ExNode, m: JoinRel, p: TokenId)
    requires
        ex_node_inv(n, m),
    ensures
        ex_node_inv(ex_retract_parent(n, p), m),
        ex_signals_exact(n, ex_retract_parent(n, p), m, Seq::empty()),
{
    let n2 = ex_retract_parent(n, p);
    lemma_ex_remove_parent_token(n.mem, p);
    assert forall|q: TokenId, g: FactId| #[trigger]
        in_rel(n2.mem.support, q, g) <==> (n2.parents.contains(q) && n2.facts.contains(g) && m(q, g)) by {
        assert(in_rel(n.mem.support, q, g) <==> (n.parents.contains(q) && n.facts.contains(g) && m(
            q,
            g,
        )));
    }
    lemma_ex_signals_from_concrete(n, n2, m, Seq::empty());
}

pub enum ExNodeOp {
    Left(TokenId, Seq<FactId>, TokenId),
    Right(FactId, Seq<TokenId>, spec_fn(TokenId) -> TokenId),
    RetractFact(FactId, Seq<TokenId>, Seq<TokenId>),
    RetractParent(TokenId),
}

pub open spec fn ex_node_step(n: ExNode, op: ExNodeOp) -> (ExNode, Seq<Signal>) {
    match op {
        ExNodeOp::Left(p, sfs, pt) => ex_left_activate(n, p, sfs, pt),
        ExNodeOp::Right(f, ps, pts) => ex_right_activate(n, f, ps, pts),
        ExNodeOp::RetractFact(f, dead, ps) => ex_retract_fact(n, f, dead, ps),
        ExNodeOp::RetractParent(p) => (ex_retract_parent(n, p), Seq::empty()),
    }
}

pub open spec fn ex_node_ok(n: ExNode, m: JoinRel, op: ExNodeOp) -> bool {
    match op {
        ExNodeOp::Left(p, sfs, _) => ex_left_ok(n, m, p, sfs),
        ExNodeOp::Right(f, ps, _) => ex_right_ok(n, m, f, ps),
        ExNodeOp::RetractFact(f, dead, ps) => ex_retract_ok(n, f, dead, ps),
        ExNodeOp::RetractParent(_) => true,
    }
}

pub open spec fn ex_node_init(facts: Set<FactId>) -> ExNode {
    ExNode { mem: ex_new(), parents: Set::empty(), facts }
}

pub open spec fn ex_node_run(n0: ExNode, ops: Seq<ExNodeOp>) -> ExNode
    decreases ops.len(),
{
    if ops.len() == 0 {
        n0
    } else {
        ex_node_step(ex_node_run(n0, ops.drop_last()), ops.last()).0
    }
}

pub open spec fn ex_node_admissible(n0: ExNode, m: JoinRel, ops: Seq<ExNodeOp>) -> bool
    decreases ops.len(),
{
    ops.len() == 0 || (ex_node_admissible(n0, m, ops.drop_last()) && ex_node_ok(
        ex_node_run(n0, ops.drop_last()),
        m,
        ops.last(),
    ))
}

/// THEOREM (exists node, arbitrary finite sequences): the support sets equal
/// the from-scratch matches, support counts are the from-scratch match
/// counts, the pass-through exists iff the parent is supported,
/// `validate_consistency` passes (including check 2), and every step's
/// signals are exactly the ground-truth unsupported <-> supported
/// transitions.
pub proof fn theorem_ex_node_sequences(facts: Set<FactId>, m: JoinRel, ops: Seq<ExNodeOp>)
    requires
        ex_node_admissible(ex_node_init(facts), m, ops),
    ensures
        ex_node_inv(ex_node_run(ex_node_init(facts), ops), m),
        forall|p: TokenId|
            #![trigger ex_node_run(ex_node_init(facts), ops).mem.satisfied.contains_key(p)]
            ex_node_run(ex_node_init(facts), ops).mem.satisfied.contains_key(p)
                <==> ex_gt_supported(ex_node_run(ex_node_init(facts), ops), m, p),
        ex_validate_consistency(ex_node_run(ex_node_init(facts), ops).mem),
        ops.len() > 0 ==> ex_signals_exact(
            ex_node_run(ex_node_init(facts), ops.drop_last()),
            ex_node_run(ex_node_init(facts), ops),
            m,
            ex_node_step(ex_node_run(ex_node_init(facts), ops.drop_last()), ops.last()).1,
        ),
    decreases ops.len(),
{
    let n0 = ex_node_init(facts);
    if ops.len() == 0 {
        lemma_ex_new();
    } else {
        theorem_ex_node_sequences(facts, m, ops.drop_last());
        let n = ex_node_run(n0, ops.drop_last());
        match ops.last() {
            ExNodeOp::Left(p, sfs, pt) => lemma_ex_node_left(n, m, p, sfs, pt),
            ExNodeOp::Right(f, ps, pts) => lemma_ex_node_right(n, m, f, ps, pts),
            ExNodeOp::RetractFact(f, dead, ps) => lemma_ex_node_retract_fact(n, m, f, dead, ps),
            ExNodeOp::RetractParent(p) => lemma_ex_node_retract_parent(n, m, p),
        }
    }
    let nf = ex_node_run(n0, ops);
    assert forall|p: TokenId| #[trigger]
        nf.mem.satisfied.contains_key(p) <==> ex_gt_supported(nf, m, p) by {
        lemma_ex_node_passthrough(nf, m, p);
    }
    assert(ex_valid(nf.mem));
    lemma_ex_valid_implies_validate(nf.mem);
}

// =====================================================================
// Section 5. Fidelity checks: production unit tests replayed on the model
// (these also show that the theorems' preconditions are satisfiable)
// =====================================================================
/// negative.rs:442 `oldest_blocker_migration_uses_a_new_position_and_retains_support_order`
pub proof fn example_neg_oldest_blocker_migration() {
    let (p, f0, f1, f2) = (1int, 10int, 11int, 12int);
    let s0 = neg_new();
    lemma_neg_new();
    assert(s0.blocked.dom() =~= Set::empty());
    let s1 = neg_add_blocker(s0, p, f0, 10);
    assert(s1.blocked[p] =~= seq![f0]);
    let s2 = neg_add_blocker(s1, p, f1, 20);
    assert(!seq![f0].contains(f1));
    assert(s2.blocked[p] =~= seq![f0, f1]);
    let s3 = neg_add_blocker(s2, p, f2, 30);
    assert(!seq![f0, f1].contains(f2));
    assert(s3.blocked[p] =~= seq![f0, f1, f2]);
    // assert_eq!(primary_blocker(parent), Some(facts[0])); block_order == 10
    assert(neg_primary_blocker(s3, p) == Some(f0));
    assert(s3.block_order[p] == 10);
    lemma_neg_add_blocker(s0, p, f0, 10);
    lemma_neg_add_blocker(s1, p, f1, 20);
    lemma_neg_add_blocker(s2, p, f2, 30);
    assert(s3.block_order.dom() =~= set![p]);
    // remove_blocker(parent, facts[0], 40) == false; primary facts[1]; order 40
    let (s4, r4) = neg_remove_blocker(s3, p, f0, 40);
    lemma_neg_remove_blocker(s3, p, f0, 40);
    lemma_os_remove(s3.blocked[p], f0);
    assert(!r4);
    assert(neg_primary_blocker(s4, p) == Some(f1));
    assert(s4.block_order[p] == 40);
    assert(neg_tokens_blocked_by(s4, f0).is_empty()) by {
        assert(!neg_fwd(s4, p, f0));
        assert forall|q: TokenId| !neg_tokens_blocked_by(s4, f0).contains(q) by {
            assert(!neg_fwd(s4, q, f0) <==> !in_rel(s4.fact_to_blocked, f0, q));
        }
    }
    assert(s4.blocked[p] =~= seq![f1, f2]) by {
        assert(s3.blocked[p].index_of(f0) == 0);
    }
    assert(s4.block_order.dom() =~= set![p]);
    // remove_blocker(parent, facts[1], 50) == false; primary facts[2]; order 50
    let (s5, r5) = neg_remove_blocker(s4, p, f1, 50);
    lemma_neg_remove_blocker(s4, p, f1, 50);
    lemma_os_remove(s4.blocked[p], f1);
    assert(!r5);
    assert(neg_primary_blocker(s5, p) == Some(f2));
    assert(s5.block_order[p] == 50);
    assert(s5.blocked[p] =~= seq![f2]) by {
        assert(s4.blocked[p].index_of(f1) == 0);
    }
    // remove_blocker(parent, facts[2], 60) == true; no primary, no order, empty
    let (s6, r6) = neg_remove_blocker(s5, p, f2, 60);
    lemma_neg_remove_blocker(s5, p, f2, 60);
    lemma_os_remove(s5.blocked[p], f2);
    assert(r6);
    assert(neg_primary_blocker(s6, p) == None::<FactId>);
    assert(!s6.block_order.contains_key(p));
    assert(neg_is_empty(s6)) by {
        assert(s6.blocked.dom() =~= Set::empty()) by {
            assert forall|q: TokenId| !s6.blocked.contains_key(q) by {
                if s6.blocked.contains_key(q) {
                    assert(s5.blocked.contains_key(q));
                }
            }
        }
        assert(s6.fact_to_blocked.dom() =~= Set::empty()) by {
            assert forall|g: FactId| !s6.fact_to_blocked.contains_key(g) by {
                lemma_dom_has(s6.fact_to_blocked, g);
                if s6.fact_to_blocked.contains_key(g) {
                    let q = choose|q: TokenId| in_rel(s6.fact_to_blocked, g, q);
                    assert(neg_fwd(s6, q, g));
                }
            }
        }
        assert(s6.unblocked.dom() =~= Set::empty());
    }
    lemma_neg_valid_implies_validate(s6);
}

/// The chronology lookup of the retraction collector cannot panic in any state
/// satisfying the invariant: `block_order(parent).expect(..)` (rete.rs:2151) after
/// `primary_blocker(parent) == Some(fact)`.
pub proof fn lemma_chronology_lookup_total(s: NegMem, p: TokenId, f: FactId)
    requires
        neg_wf(s),
    ensures
        neg_primary_blocker(s, p) == Some(f) ==> neg_block_order_of(s, p) is Some,
{
}

/// negative.rs:171 `block_order`
pub open spec fn neg_block_order_of(s: NegMem, p: TokenId) -> Option<u64> {
    s.block_order.get(p)
}

/// Negative-node scenario: a parent arrives with no blocker (propagates), a
/// matching fact is asserted (its pass-through is retracted), the fact is
/// retracted (a fresh pass-through propagates).  The three-step sequence is
/// admissible, so `theorem_neg_node_sequences` applies to it.
pub proof fn example_neg_node_scenario() {
    let m: JoinRel = |q: TokenId, g: FactId| true;
    let (p, f, pt1, pt2) = (1int, 7int, 100int, 200int);
    let pts = |q: TokenId| pt2;
    let n0 = neg_node_init(Set::empty(), 0);
    let op1 = NegNodeOp::Left(p, Seq::empty(), pt1);
    let op2 = NegNodeOp::Right(f, seq![p]);
    let op3 = NegNodeOp::RetractFact(f, seq![p], Seq::empty(), seq![p], pts);
    theorem_neg_node_sequences(Set::empty(), 0, m, Seq::empty());
    assert(neg_node_run(n0, Seq::empty()) == n0);
    // 1. left activation without blockers: Propagate(p, pt1)
    assert(neg_node_ok(n0, m, op1));
    let (n1, sig1) = neg_node_step(n0, op1);
    lemma_neg_node_left(n0, m, p, Seq::empty(), pt1);
    assert(sig1 == seq![Signal::Propagate(p, pt1)]);
    assert(n1.mem.unblocked[p] == pt1);
    // 2. a matching fact is asserted: Retract(p, pt1)
    assert(n1.mem.blocked.dom() =~= Set::empty());
    assert forall|q: TokenId| #[trigger] seq![p].contains(q) <==> q == p by {
        if q == p {
            assert(seq![p][0] == p);
        }
    }
    assert(neg_node_ok(n1, m, op2));
    let (n2, sig2) = neg_node_step(n1, op2);
    lemma_neg_node_right(n1, m, f, seq![p]);
    lemma_neg_ra(n1.mem, f, seq![p], 0);
    assert(sig2.contains(Signal::Retract(p, pt1)));
    assert(sig2.len() == 1);
    assert(sig2 =~= seq![Signal::Retract(p, pt1)]);
    // 3. the fact is retracted: Propagate(p, pt2)
    assert forall|q: TokenId| #[trigger]
        seq![p].contains(q) <==> neg_tokens_blocked_by(n2.mem, f).contains(q) by {
        assert(neg_fwd(n2.mem, q, f) <==> in_rel(n2.mem.fact_to_blocked, f, q));
    }
    lemma_neg_rf_collect(n2.mem, f, seq![p]);
    assert(neg_primary_blocker(n2.mem, p) == Some(f)) by {
        let b = n2.mem.blocked[p];
        assert(neg_fwd(n2.mem, p, f));
        assert(neg_fwd(n2.mem, p, b[0]));
    }
    assert(neg_node_ok(n2, m, op3));
    let (n3, sig3) = neg_node_step(n2, op3);
    lemma_neg_node_retract_fact(n2, m, f, seq![p], Seq::empty(), seq![p], pts);
    assert(!neg_gt_unblocked(n2, m, p)) by {
        assert(gt_matches(n2.facts, m, p).contains(f));
    }
    assert(neg_gt_unblocked(n3, m, p)) by {
        assert(gt_matches(n3.facts, m, p) =~= Set::empty());
    }
    lemma_neg_node_passthrough(n3, m, p);
    lemma_neg_rf_apply(
        neg_drop_parents(neg_rf_collect(n2.mem, f, seq![p]).0, Seq::empty()),
        f,
        seq![p],
        n2.parents.difference(Seq::<TokenId>::empty().to_set()),
        n2.next_order,
        pts,
    );
    assert(n3.mem.unblocked[p] == pt2);
    assert(sig3.contains(Signal::Propagate(p, pt2)));
    // the whole sequence is admissible, so the theorem covers it
    let ops = seq![op1, op2, op3];
    assert(ops.drop_last() =~= seq![op1, op2]);
    assert(seq![op1, op2].drop_last() =~= seq![op1]);
    assert(seq![op1].drop_last() =~= Seq::<NegNodeOp>::empty());
    assert(neg_node_run(n0, seq![op1]) == n1);
    assert(neg_node_run(n0, seq![op1, op2]) == n2);
    assert(seq![op1].last() == op1 && seq![op1, op2].last() == op2 && ops.last() == op3);
    assert(neg_node_admissible(n0, m, Seq::<NegNodeOp>::empty()));
    assert(neg_node_admissible(n0, m, seq![op1]));
    assert(neg_node_admissible(n0, m, seq![op1, op2]));
    assert(neg_node_admissible(n0, m, ops));
    theorem_neg_node_sequences(Set::empty(), 0, m, ops);
}

/// Exists-node scenario: a parent arrives without support (no signal), a
/// matching fact is asserted (Propagate), the fact is retracted (Retract).
/// The sequence is admissible, so `theorem_ex_node_sequences` applies to it.
pub proof fn example_ex_node_scenario() {
    let m: JoinRel = |q: TokenId, g: FactId| true;
    let (p, f, pt) = (1int, 7int, 100int);
    let pts = |q: TokenId| pt;
    let n0 = ex_node_init(Set::empty());
    let op1 = ExNodeOp::Left(p, Seq::empty(), pt);
    let op2 = ExNodeOp::Right(f, seq![p], pts);
    let op3 = ExNodeOp::RetractFact(f, Seq::empty(), seq![p]);
    theorem_ex_node_sequences(Set::empty(), m, Seq::empty());
    assert(ex_node_run(n0, Seq::empty()) == n0);
    assert forall|q: TokenId| #[trigger] seq![p].contains(q) <==> q == p by {
        if q == p {
            assert(seq![p][0] == p);
        }
    }
    // 1. no supporting fact: no signal
    assert(ex_node_ok(n0, m, op1));
    let (n1, sig1) = ex_node_step(n0, op1);
    assert(ex_node_inv(n1, m) && sig1 == Seq::<Signal>::empty()) by {
        lemma_ex_node_left(n0, m, p, Seq::empty(), pt);
    }
    // 2. a matching fact is asserted: Propagate(p, pt)
    assert(n1.parents.contains(p));
    assert(ex_node_ok(n1, m, op2));
    let (n2, sig2) = ex_node_step(n1, op2);
    assert(ex_node_inv(n2, m) && sig2.contains(Signal::Propagate(p, pt))
        && n2.mem.satisfied[p] == pt) by {
        lemma_ex_node_right(n1, m, f, seq![p], pts);
        lemma_ex_ra(n1.mem, f, seq![p], pts);
        assert(!n1.mem.support.contains_key(p)) by {
            assert(n1.mem.satisfied.dom() =~= Set::empty());
        }
    }
    // 3. the fact is retracted: Retract(p, pt)
    assert(ex_drop_parents(n2.mem, Seq::empty()) == n2.mem);
    assert forall|q: TokenId| #[trigger]
        seq![p].contains(q) <==> ex_parents_supported_by(n2.mem, f).contains(q) by {
        assert(in_rel(n2.mem.support, q, f) <==> in_rel(n2.mem.fact_to_parents, f, q));
    }
    assert(ex_node_ok(n2, m, op3));
    let (n3, sig3) = ex_node_step(n2, op3);
    assert(sig3.contains(Signal::Retract(p, pt))) by {
        lemma_ex_node_retract_fact(n2, m, f, Seq::empty(), seq![p]);
        assert(ex_gt_supported(n2, m, p)) by {
            assert(gt_matches(n2.facts, m, p).contains(f));
        }
        assert(!ex_gt_supported(n3, m, p)) by {
            assert(gt_matches(n3.facts, m, p) =~= Set::empty());
        }
        assert(n3.parents.contains(p));
    }
    // the sequence is admissible
    let ops = seq![op1, op2, op3];
    assert(ops.drop_last() =~= seq![op1, op2]);
    assert(seq![op1, op2].drop_last() =~= seq![op1]);
    assert(seq![op1].drop_last() =~= Seq::<ExNodeOp>::empty());
    assert(ex_node_run(n0, seq![op1]) == n1);
    assert(ex_node_run(n0, seq![op1, op2]) == n2);
    assert(seq![op1].last() == op1 && seq![op1, op2].last() == op2 && ops.last() == op3);
    assert(ex_node_admissible(n0, m, Seq::<ExNodeOp>::empty()));
    assert(ex_node_admissible(n0, m, seq![op1]));
    assert(ex_node_admissible(n0, m, seq![op1, op2]));
    assert(ex_node_admissible(n0, m, ops));
    theorem_ex_node_sequences(Set::empty(), m, ops);
}

} // verus!

