//! Verus model of `ExistsMemory` (crates/ferric-rules-core/src/exists.rs).
//!
//! What is proved (unbounded: any number of parents and supporting facts,
//! any history of operations):
//!
//! 1. `new` and `clear` establish `validate_consistency`; `add_support`,
//!    `set_support`, `set_satisfied` (called only with support), `remove_satisfied`
//!    and `remove_parent_token` preserve it; `remove_support` preserves it unless
//!    it reports the N->0 transition for a satisfied parent, and the rete's
//!    reaction to that report (`remove_satisfied`, rete.rs
//!    `apply_exists_retraction`) restores it.
//! 2. Counts: `add_support` returns `|support(p) + {f}|`, `remove_support`
//!    returns `(|support(p) - {f}|, f in support(p))`, `support_count`
//!    returns `|support(p)|` (0 for an untracked parent).
//! 3. Transition signals: the rete's 0->N test `old_count == 0 && new_count > 0`
//!    around `add_support` holds exactly when the support set goes from empty
//!    to non-empty, and the N->0 test `was_removed && new_count == 0` after
//!    `remove_support` holds exactly when it goes from non-empty to empty.
//! 4. Chronology: the primary support is the oldest remaining one; the parent's
//!    support order is set by its first support, replaced by `replacement_order`
//!    exactly when the primary support is removed while another one remains, and
//!    is otherwise unchanged. If these orders are fresh, no two parents ever have
//!    the same (`orders_unique`).
//! 5. `parents_supported_by(f) == { p | f in support(p) }` under the invariant.
//! 6. `remove_parent_token(p)` removes every trace of `p` and leaves every
//!    other parent's support untouched.
//!
//! Model / abstractions (the trusted base besides Verus, vstd and Z3):
//!
//! * `FxHashMap<K, V>` is modelled as `Map<K, V>` and `FxHashSet<K>` as
//!   `Set<K>`. Hashing, capacity and iteration order are not modelled.
//! * `OrderedSet<K>` is modelled as a duplicate-free `Seq<K>` in insertion
//!   order, as in negative_memory.rs. This is the refinement that `ordered_set`
//!   is expected to satisfy; it is not proved here.
//! * Counts are `nat`; the production `usize` lengths cannot overflow because
//!   they are lengths of in-memory sets.
//! * `TokenId`/`FactId` are `u64`; the `id` field and error strings are omitted.
//!
//! Caller protocol (precondition, enforced by `ReteNetwork`):
//! * `set_satisfied` is only called for a parent with non-empty support (rete.rs
//!   `exists_left_activate` / `support_parent` call it right after `add_support`).
//! * The orders that take effect come from `allocate_block_order` (rete.rs), which
//!   hands out each number once. Uniqueness across memories is checked by the
//!   network (`validate_block_orders`) and not covered here.
//!
//! Known gaps: model fidelity is checked by review (each spec function cites its
//! production function and mirrors its branches), not mechanically. The bounded
//! Kani harnesses in crates/ferric-rules-core/src/exists/kani_proofs.rs exercise
//! the production code itself.
use vstd::prelude::*;

verus! {

/// Models `TokenId` (crates/ferric-rules-core/src/token.rs:22).
pub type Tok = u64;

/// Models `FactId` (crates/ferric-rules-core/src/fact.rs:174).
pub type Fct = u64;

// ---------------------------------------------------------------------------
// OrderedSet<K> abstraction (crates/ferric-rules-core/src/ordered_set.rs)
// ---------------------------------------------------------------------------
/// Models `OrderedSet::insert` (ordered_set.rs:32): an absent key is appended.
pub open spec fn os_insert<K>(s: Seq<K>, k: K) -> Seq<K> {
    if s.contains(k) {
        s
    } else {
        s.push(k)
    }
}

/// Models `OrderedSet::remove` (ordered_set.rs:92): the key is unlinked in place.
pub open spec fn os_remove<K>(s: Seq<K>, k: K) -> Seq<K> {
    if s.contains(k) {
        s.remove(s.index_of(k))
    } else {
        s
    }
}

pub proof fn lemma_os_insert<K>(s: Seq<K>, k: K)
    requires
        s.no_duplicates(),
    ensures
        os_insert(s, k).no_duplicates(),
        forall|x: K| #[trigger] os_insert(s, k).contains(x) <==> (s.contains(x) || x == k),
        os_insert(s, k).len() > 0,
        s.len() > 0 ==> os_insert(s, k)[0] == s[0],
        s.len() == 0 ==> os_insert(s, k)[0] == k,
{
    let r = os_insert(s, k);
    if !s.contains(k) {
        assert forall|x: K| r.contains(x) <==> (s.contains(x) || x == k) by {
            if r.contains(x) {
                let j = choose|j: int| 0 <= j < r.len() && r[j] == x;
                if j < s.len() {
                    assert(s[j] == x);
                }
            }
            if s.contains(x) {
                let j = choose|j: int| 0 <= j < s.len() && s[j] == x;
                assert(r[j] == x);
            }
            if x == k {
                assert(r[s.len() as int] == x);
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
        os_remove(s, k).len() == (if s.contains(k) {
            s.len() - 1
        } else {
            s.len() as int
        }),
        s.len() > 0 && s[0] != k ==> os_remove(s, k)[0] == s[0],
        s.len() > 1 && s[0] == k ==> os_remove(s, k)[0] == s[1],
{
    let r = os_remove(s, k);
    if s.contains(k) {
        let i = s.index_of(k);
        assert(0 <= i < s.len() && s[i] == k);
        s.remove_ensures(i);
        assert forall|x: K| r.contains(x) <==> (s.contains(x) && x != k) by {
            if r.contains(x) {
                let j = choose|j: int| 0 <= j < r.len() && r[j] == x;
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
                    assert(r[j] == x);
                } else {
                    assert(r[j - 1] == x);
                }
            }
        }
        assert forall|a: int, b: int| 0 <= a < r.len() && 0 <= b < r.len() && a != b implies r[a]
            != r[b] by {
            let sa = if a < i {
                a
            } else {
                a + 1
            };
            let sb = if b < i {
                b
            } else {
                b + 1
            };
            assert(r[a] == s[sa]);
            assert(r[b] == s[sb]);
        }
        if s.len() > 0 && s[0] != k {
            assert(i != 0);
        }
        if s.len() > 1 && s[0] == k {
            assert(i == 0);
        }
    }
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------
/// Models `struct ExistsMemory` (exists.rs:45), without the `id` field.
pub struct ExMem {
    /// `support: HashMap<TokenId, OrderedSet<FactId>>`
    pub support: Map<Tok, Seq<Fct>>,
    /// `satisfied: HashMap<TokenId, TokenId>`
    pub satisfied: Map<Tok, Tok>,
    /// `fact_to_parents: HashMap<FactId, HashSet<TokenId>>`
    pub fact_to_parents: Map<Fct, Set<Tok>>,
    /// `support_order: HashMap<TokenId, u64>`
    pub support_order: Map<Tok, u64>,
}

/// Representation facts guaranteed by the production types: every
/// `OrderedSet` is duplicate-free.
pub open spec fn wf(m: ExMem) -> bool {
    forall|p: Tok| #[trigger] m.support.dom().contains(p) ==> m.support[p].no_duplicates()
}

/// The part of `validate_consistency` that satisfied parents do not matter for; one
/// conjunct per `require!`.
pub open spec fn validate_support(m: ExMem) -> bool {
    // no empty support set
    &&& forall|p: Tok| #[trigger] m.support.dom().contains(p) ==> m.support[p].len() > 0
    // each supported parent has a chronology
    &&& forall|p: Tok| #[trigger] m.support.dom().contains(p) ==> m.support_order.dom().contains(p)
    // forward entries have reverse entries
    &&& forall|p: Tok, f: Fct|
        #![trigger m.support[p].contains(f)]
        m.support.dom().contains(p) && m.support[p].contains(f) ==> m.fact_to_parents.dom().contains(
            f,
        ) && m.fact_to_parents[f].contains(p)
    // no empty reverse set
    &&& forall|f: Fct| #[trigger]
        m.fact_to_parents.dom().contains(f) ==> m.fact_to_parents[f].len() > 0
    // reverse entries have forward entries
    &&& forall|f: Fct, p: Tok|
        #![trigger m.fact_to_parents[f].contains(p)]
        m.fact_to_parents.dom().contains(f) && m.fact_to_parents[f].contains(p)
            ==> m.support.dom().contains(p) && m.support[p].contains(f)
    // no other parent has a chronology
    &&& forall|p: Tok| #[trigger] m.support_order.dom().contains(p) ==> m.support.dom().contains(p)
}

/// Models `ExistsMemory::validate_consistency` (exists.rs:250).
pub open spec fn validate_consistency(m: ExMem) -> bool {
    &&& validate_support(m)
    // a satisfied parent is supported
    &&& forall|p: Tok| #[trigger] m.satisfied.dom().contains(p) ==> support_count(m, p) > 0
}

pub open spec fn inv(m: ExMem) -> bool {
    wf(m) && validate_consistency(m)
}

/// No two parents have the same order.
pub open spec fn orders_unique(m: ExMem) -> bool {
    forall|p: Tok, q: Tok|
        #![trigger m.support_order[p], m.support_order[q]]
        m.support_order.dom().contains(p) && m.support_order.dom().contains(q) && p != q
            ==> m.support_order[p] != m.support_order[q]
}

/// `order` differs from the order of every parent other than `p`.
pub open spec fn fresh_order(m: ExMem, p: Tok, order: u64) -> bool {
    forall|q: Tok| #[trigger]
        m.support_order.dom().contains(q) && q != p ==> m.support_order[q] != order
}

/// The supports of a parent, the oldest first (none when untracked).
pub open spec fn support_seq(m: ExMem, p: Tok) -> Seq<Fct> {
    if m.support.dom().contains(p) {
        m.support[p]
    } else {
        Seq::empty()
    }
}

/// Abstract support set of a parent.
pub open spec fn support_of(m: ExMem, p: Tok) -> Set<Fct> {
    support_seq(m, p).to_set()
}

// ---------------------------------------------------------------------------
// Operations
// ---------------------------------------------------------------------------
/// Models `ExistsMemory::new` (exists.rs:67).
pub open spec fn new_mem() -> ExMem {
    ExMem {
        support: Map::empty(),
        satisfied: Map::empty(),
        fact_to_parents: Map::empty(),
        support_order: Map::empty(),
    }
}

/// Models `ExistsMemory::clear` (exists.rs:228).
pub open spec fn clear(m: ExMem) -> ExMem {
    new_mem()
}

/// Models `ExistsMemory::support_count` (exists.rs:160).
pub open spec fn support_count(m: ExMem, p: Tok) -> nat {
    if m.support.dom().contains(p) {
        m.support[p].len()
    } else {
        0
    }
}

/// Models `ExistsMemory::primary_support` (exists.rs:84).
pub open spec fn primary_support(m: ExMem, p: Tok) -> Option<Fct> {
    if support_seq(m, p).len() > 0 {
        Some(support_seq(m, p)[0])
    } else {
        None
    }
}

/// Models `ExistsMemory::add_support` (exists.rs:106); returns the new state and
/// the returned count.
pub open spec fn add_support(m: ExMem, p: Tok, f: Fct, order: u64) -> (ExMem, nat) {
    // if !self.support.contains_key(&parent_token_id) { self.support_order.insert(..) }
    let support_order = if !m.support.dom().contains(p) {
        m.support_order.insert(p, order)
    } else {
        m.support_order
    };
    // self.support.entry(parent_token_id).or_default().insert(fact_id)
    let support = m.support.insert(p, os_insert(support_seq(m, p), f));
    // self.fact_to_parents.entry(fact_id).or_default().insert(parent_token_id)
    let parents = if m.fact_to_parents.dom().contains(f) {
        m.fact_to_parents[f]
    } else {
        Set::<Tok>::empty()
    };
    let fact_to_parents = m.fact_to_parents.insert(f, parents.insert(p));
    let r = ExMem { support, fact_to_parents, support_order, ..m };
    (r, support_count(r, p))
}

/// The reverse-index update in `remove_support` and in the loop body of
/// `remove_all_support`.
pub open spec fn purge_one(f2p: Map<Fct, Set<Tok>>, p: Tok, f: Fct) -> Map<Fct, Set<Tok>> {
    if f2p.dom().contains(f) {
        let parents = f2p[f].remove(p);
        if parents.len() == 0 {
            f2p.remove(f)
        } else {
            f2p.insert(f, parents)
        }
    } else {
        f2p
    }
}

/// Models `ExistsMemory::remove_support` (exists.rs:125); returns the new state,
/// `new_count` and `was_removed`.
pub open spec fn remove_support(m: ExMem, p: Tok, f: Fct, replacement_order: u64) -> (
    ExMem,
    nat,
    bool,
) {
    // if let Some(facts) = self.support.get_mut(&parent_token_id)
    let (support, support_order, was_removed) = if m.support.dom().contains(p) {
        let facts = m.support[p];
        // let was_primary = facts.iter().next() == Some(&fact_id);
        let was_primary = facts.len() > 0 && facts[0] == f;
        // was_removed = facts.remove(&fact_id);
        let was_removed = facts.contains(f);
        let remaining = os_remove(facts, f);
        if remaining.len() == 0 {
            (m.support.remove(p), m.support_order.remove(p), was_removed)
        } else if was_primary {
            (
                m.support.insert(p, remaining),
                m.support_order.insert(p, replacement_order),
                was_removed,
            )
        } else {
            (m.support.insert(p, remaining), m.support_order, was_removed)
        }
    } else {
        (m.support, m.support_order, false)
    };
    let fact_to_parents = purge_one(m.fact_to_parents, p, f);
    let r = ExMem { support, fact_to_parents, support_order, ..m };
    (r, support_count(r, p), was_removed)
}

/// Models `ExistsMemory::set_satisfied` (exists.rs:182).
pub open spec fn set_satisfied(m: ExMem, p: Tok, pt: Tok) -> ExMem {
    ExMem { satisfied: m.satisfied.insert(p, pt), ..m }
}

/// Models `ExistsMemory::remove_satisfied` (exists.rs:195).
pub open spec fn remove_satisfied(m: ExMem, p: Tok) -> (ExMem, Option<Tok>) {
    let old = if m.satisfied.dom().contains(p) {
        Some(m.satisfied[p])
    } else {
        None
    };
    (ExMem { satisfied: m.satisfied.remove(p), ..m }, old)
}

/// Models the `for fact_id in &facts` loop of `remove_all_support`, which visits
/// `facts[i..]` front to back.
pub open spec fn purge_reverse(f2p: Map<Fct, Set<Tok>>, p: Tok, facts: Seq<Fct>, i: int) -> Map<
    Fct,
    Set<Tok>,
>
    decreases facts.len() - i,
{
    if i < 0 || i >= facts.len() {
        f2p
    } else {
        purge_reverse(purge_one(f2p, p, facts[i]), p, facts, i + 1)
    }
}

/// Models `ExistsMemory::remove_all_support` (exists.rs:212).
pub open spec fn remove_all_support(m: ExMem, p: Tok) -> ExMem {
    let support_order = m.support_order.remove(p);
    let (support, fact_to_parents) = if m.support.dom().contains(p) {
        (m.support.remove(p), purge_reverse(m.fact_to_parents, p, m.support[p], 0))
    } else {
        (m.support, m.fact_to_parents)
    };
    ExMem { support, fact_to_parents, support_order, ..m }
}

/// Models `ExistsMemory::remove_parent_token` (exists.rs:206).
pub open spec fn remove_parent_token(m: ExMem, p: Tok) -> ExMem {
    remove_all_support(ExMem { satisfied: m.satisfied.remove(p), ..m }, p)
}

/// Models `ExistsMemory::set_support` (exists.rs:78).
pub open spec fn set_support(m: ExMem, p: Tok, f: Fct, order: u64) -> ExMem {
    add_support(remove_all_support(m, p), p, f, order).0
}

// ---------------------------------------------------------------------------
// Proofs
// ---------------------------------------------------------------------------
pub proof fn lemma_purge_one(f2p: Map<Fct, Set<Tok>>, p: Tok, f: Fct)
    ensures
        forall|g: Fct|
            g != f ==> (#[trigger] purge_one(f2p, p, f).dom().contains(g) <==> f2p.dom().contains(
                g,
            )),
        forall|g: Fct| g != f && f2p.dom().contains(g) ==> #[trigger] purge_one(f2p, p, f)[g] == f2p[g],
        purge_one(f2p, p, f).dom().contains(f) <==> (f2p.dom().contains(f) && f2p[f].remove(p).len()
            > 0),
        purge_one(f2p, p, f).dom().contains(f) ==> purge_one(f2p, p, f)[f] == f2p[f].remove(p),
{
}

pub proof fn lemma_purge_reverse(f2p: Map<Fct, Set<Tok>>, p: Tok, facts: Seq<Fct>, i: int)
    requires
        0 <= i <= facts.len(),
        facts.no_duplicates(),
    ensures
        forall|g: Fct|
            !(#[trigger] facts.subrange(i, facts.len() as int).contains(g)) ==> (purge_reverse(
                f2p,
                p,
                facts,
                i,
            ).dom().contains(g) <==> f2p.dom().contains(g)),
        forall|g: Fct|
            !(#[trigger] facts.subrange(i, facts.len() as int).contains(g)) && f2p.dom().contains(g)
                ==> purge_reverse(f2p, p, facts, i)[g] == f2p[g],
        forall|g: Fct| #[trigger]
            facts.subrange(i, facts.len() as int).contains(g) ==> (purge_reverse(
                f2p,
                p,
                facts,
                i,
            ).dom().contains(g) <==> (f2p.dom().contains(g) && f2p[g].remove(p).len() > 0)),
        forall|g: Fct| #[trigger]
            facts.subrange(i, facts.len() as int).contains(g) && purge_reverse(
                f2p,
                p,
                facts,
                i,
            ).dom().contains(g) ==> purge_reverse(f2p, p, facts, i)[g] == f2p[g].remove(p),
    decreases facts.len() - i,
{
    let suffix = facts.subrange(i, facts.len() as int);
    if i < facts.len() {
        let f = facts[i];
        let next = purge_one(f2p, p, f);
        lemma_purge_one(f2p, p, f);
        lemma_purge_reverse(next, p, facts, i + 1);
        let rest = facts.subrange(i + 1, facts.len() as int);
        assert(suffix[0] == f);
        assert forall|g: Fct| suffix.contains(g) <==> (g == f || rest.contains(g)) by {
            if suffix.contains(g) {
                let j = choose|j: int| 0 <= j < suffix.len() && suffix[j] == g;
                if j > 0 {
                    assert(rest[j - 1] == g);
                }
            }
            if rest.contains(g) {
                let j = choose|j: int| 0 <= j < rest.len() && rest[j] == g;
                assert(suffix[j + 1] == g);
            }
        }
        assert(!rest.contains(f)) by {
            if rest.contains(f) {
                let j = choose|j: int| 0 <= j < rest.len() && rest[j] == f;
                assert(facts[i + 1 + j] == f);
            }
        }
    } else {
        assert(suffix.len() == 0);
    }
}

pub proof fn theorem_new_and_clear_valid(m: ExMem)
    ensures
        inv(new_mem()),
        inv(clear(m)),
        orders_unique(new_mem()),
{
}

/// `parents_supported_by` (exists.rs:174) answers exactly from the reverse index.
pub proof fn theorem_parents_supported_by_exact(m: ExMem, f: Fct, p: Tok)
    requires
        inv(m),
    ensures
        (m.fact_to_parents.dom().contains(f) && m.fact_to_parents[f].contains(p)) <==> support_of(
            m,
            p,
        ).contains(f),
{
    support_seq(m, p).to_set_ensures();
}

/// The number of supports is the size of the set.
pub proof fn lemma_count(m: ExMem, p: Tok)
    requires
        wf(m),
    ensures
        support_count(m, p) == support_of(m, p).len(),
        support_seq(m, p).no_duplicates(),
        forall|f: Fct| #[trigger] support_of(m, p).contains(f) <==> support_seq(m, p).contains(f),
{
    support_seq(m, p).unique_seq_to_set();
    support_seq(m, p).to_set_ensures();
}

/// `set_support` leaves a satisfied parent without support for a moment.
pub open spec fn inv_but_satisfied(m: ExMem) -> bool {
    wf(m) && validate_support(m)
}

pub proof fn lemma_add_support(m: ExMem, p: Tok, f: Fct, order: u64)
    requires
        inv_but_satisfied(m),
    ensures
        ({
            let (r, new_count) = add_support(m, p, f, order);
            &&& inv_but_satisfied(r)
            &&& support_of(r, p) == support_of(m, p).insert(f)
            &&& new_count == support_of(r, p).len()
            &&& new_count > 0
            &&& forall|q: Tok| q != p ==> #[trigger] support_seq(r, q) == support_seq(m, q)
            &&& r.satisfied == m.satisfied
            &&& primary_support(r, p) == (if support_count(m, p) > 0 {
                primary_support(m, p)
            } else {
                Some(f)
            })
            &&& r.support_order == (if support_count(m, p) > 0 {
                m.support_order
            } else {
                m.support_order.insert(p, order)
            })
        }),
{
    let (r, new_count) = add_support(m, p, f, order);
    let current = support_seq(m, p);
    lemma_os_insert(current, f);
    lemma_count(m, p);
    lemma_count(r, p);
    assert(support_of(r, p) =~= support_of(m, p).insert(f));
    assert forall|q: Tok, g: Fct| r.support.dom().contains(q) && #[trigger] r.support[q].contains(
        g,
    ) implies r.fact_to_parents.dom().contains(g) && r.fact_to_parents[g].contains(q) by {
        if q != p {
            assert(m.support[q].contains(g));
        }
    }
    assert forall|g: Fct, q: Tok|
        r.fact_to_parents.dom().contains(g) && #[trigger] r.fact_to_parents[g].contains(
            q,
        ) implies r.support.dom().contains(q) && r.support[q].contains(g) by {
        if g != f || q != p {
            assert(m.fact_to_parents.dom().contains(g) && m.fact_to_parents[g].contains(q));
        }
    }
    assert forall|g: Fct| #[trigger] r.fact_to_parents.dom().contains(g) implies r.fact_to_parents[g].len()
        > 0 by {
        if g == f {
            assert(r.fact_to_parents[g].contains(p));
        }
    }
}

pub proof fn theorem_add_support(m: ExMem, p: Tok, f: Fct, order: u64)
    requires
        inv(m),
    ensures
        ({
            let (r, new_count) = add_support(m, p, f, order);
            let old_count = support_count(m, p);
            &&& inv(r)
            &&& support_of(r, p) == support_of(m, p).insert(f)
            &&& forall|q: Tok| q != p ==> #[trigger] support_of(r, q) == support_of(m, q)
            &&& r.satisfied == m.satisfied
            &&& new_count == support_of(r, p).len()
            &&& new_count == old_count + (if support_of(m, p).contains(f) {
                0nat
            } else {
                1nat
            })
            // the rete's 0->N test is exactly the empty -> non-empty transition
            &&& (old_count == 0 && new_count > 0) == (support_of(m, p).len() == 0 && support_of(
                r,
                p,
            ).len() > 0)
            &&& new_count > 0
            // chronology: the first support fixes the position; later ones keep it
            &&& primary_support(r, p) == (if old_count > 0 {
                primary_support(m, p)
            } else {
                Some(f)
            })
            &&& r.support_order == (if old_count > 0 {
                m.support_order
            } else {
                m.support_order.insert(p, order)
            })
            &&& orders_unique(m) && (old_count == 0 ==> fresh_order(m, p, order))
                ==> orders_unique(r)
        }),
{
    let (r, new_count) = add_support(m, p, f, order);
    lemma_add_support(m, p, f, order);
    lemma_count(m, p);
    lemma_count(r, p);
    assert forall|q: Tok| q != p implies #[trigger] support_of(r, q) == support_of(m, q) by {
        assert(support_seq(r, q) == support_seq(m, q));
    }
    assert forall|q: Tok| #[trigger] r.satisfied.dom().contains(q) implies support_count(r, q)
        > 0 by {
        if q != p {
            assert(support_seq(r, q) == support_seq(m, q));
        }
    }
}

pub proof fn theorem_remove_support(m: ExMem, p: Tok, f: Fct, replacement_order: u64)
    requires
        inv(m),
    ensures
        ({
            let (r, new_count, was_removed) = remove_support(m, p, f, replacement_order);
            &&& support_of(r, p) == support_of(m, p).remove(f)
            &&& forall|q: Tok| q != p ==> #[trigger] support_of(r, q) == support_of(m, q)
            &&& r.satisfied == m.satisfied
            &&& new_count == support_of(r, p).len()
            &&& was_removed == support_of(m, p).contains(f)
            // the rete's N->0 test is exactly the non-empty -> empty transition
            &&& (was_removed && new_count == 0) == (support_of(m, p).len() > 0 && support_of(
                r,
                p,
            ).len() == 0)
            // the invariant survives unless a satisfied parent lost its last support ...
            &&& !(was_removed && new_count == 0 && m.satisfied.dom().contains(p)) ==> inv(
                r,
            )
            // ... and the rete's reaction (remove_satisfied) restores it in every case
            &&& inv(remove_satisfied(r, p).0)
            // chronology: only a new primary support has a new position
            &&& new_count > 0 && primary_support(m, p) == Some(f) ==> primary_support(r, p)
                == Some(m.support[p][1]) && r.support_order == m.support_order.insert(
                p,
                replacement_order,
            )
            &&& new_count > 0 && primary_support(m, p) != Some(f) ==> primary_support(r, p)
                == primary_support(m, p) && r.support_order == m.support_order
            &&& orders_unique(m) && (new_count > 0 && primary_support(m, p) == Some(f)
                ==> fresh_order(m, p, replacement_order)) ==> orders_unique(r)
        }),
{
    let (r, new_count, was_removed) = remove_support(m, p, f, replacement_order);
    let facts = support_seq(m, p);
    lemma_purge_one(m.fact_to_parents, p, f);
    lemma_os_remove(facts, f);
    lemma_count(m, p);
    assert(support_seq(r, p) =~= os_remove(facts, f)) by {
        if m.support.dom().contains(p) && os_remove(facts, f).len() == 0 {
            assert(os_remove(facts, f) =~= Seq::<Fct>::empty());
        }
    }
    assert(wf(r));
    lemma_count(r, p);
    assert(support_of(r, p) =~= support_of(m, p).remove(f));
    assert forall|q: Tok| q != p implies #[trigger] support_of(r, q) == support_of(m, q) by {
        assert(support_seq(r, q) == support_seq(m, q));
    }
    if facts.len() > 0 {
        assert(support_of(m, p).contains(facts[0]));
        assert(support_of(m, p).len() > 0);
    }
    if facts.len() == 1 && facts[0] == f {
        assert(facts.contains(f));
    }
    if facts.len() > 0 && !facts.contains(f) {
        assert(facts[0] != f);
    }
    assert forall|q: Tok, g: Fct| r.support.dom().contains(q) && #[trigger] r.support[q].contains(
        g,
    ) implies r.fact_to_parents.dom().contains(g) && r.fact_to_parents[g].contains(q) by {
        assert(m.support[q].contains(g));
        assert(m.fact_to_parents[g].contains(q));
        if g == f {
            assert(m.fact_to_parents[g].remove(p).contains(q));
        }
    }
    assert forall|g: Fct, q: Tok|
        r.fact_to_parents.dom().contains(g) && #[trigger] r.fact_to_parents[g].contains(
            q,
        ) implies r.support.dom().contains(q) && r.support[q].contains(g) by {
        assert(m.fact_to_parents[g].contains(q));
        assert(m.support[q].contains(g));
        if q == p {
            assert(os_remove(facts, f).contains(g));
            assert(os_remove(facts, f).len() > 0);
        }
    }
    let r2 = remove_satisfied(r, p).0;
    assert forall|q: Tok| #[trigger] r2.satisfied.dom().contains(q) implies support_count(r2, q)
        > 0 by {
        assert(m.satisfied.dom().contains(q));
    }
    if !(was_removed && new_count == 0 && m.satisfied.dom().contains(p)) {
        assert forall|q: Tok| #[trigger] r.satisfied.dom().contains(q) implies support_count(r, q)
            > 0 by {
            if q == p && !was_removed {
                assert(os_remove(facts, f) == facts);
            }
        }
    }
}

pub proof fn theorem_set_satisfied(m: ExMem, p: Tok, pt: Tok)
    requires
        inv(m),
        support_count(m, p) > 0,
    ensures
        inv(set_satisfied(m, p, pt)),
        set_satisfied(m, p, pt).satisfied[p] == pt,
{
}

pub proof fn theorem_remove_satisfied(m: ExMem, p: Tok)
    requires
        inv(m),
    ensures
        inv(remove_satisfied(m, p).0),
        !remove_satisfied(m, p).0.satisfied.dom().contains(p),
        remove_satisfied(m, p).1 == (if m.satisfied.dom().contains(p) {
            Some(m.satisfied[p])
        } else {
            None
        }),
{
}

pub proof fn lemma_remove_all_support(m: ExMem, p: Tok)
    requires
        inv_but_satisfied(m),
    ensures
        ({
            let r = remove_all_support(m, p);
            &&& inv_but_satisfied(r)
            &&& !r.support.dom().contains(p)
            &&& r.satisfied == m.satisfied
            &&& r.support_order == m.support_order.remove(p)
            &&& forall|f: Fct| #[trigger]
                r.fact_to_parents.dom().contains(f) ==> !r.fact_to_parents[f].contains(p)
            &&& forall|q: Tok| q != p ==> #[trigger] support_seq(r, q) == support_seq(m, q)
        }),
{
    let r = remove_all_support(m, p);
    let facts = support_seq(m, p);
    if m.support.dom().contains(p) {
        lemma_purge_reverse(m.fact_to_parents, p, facts, 0);
    }
    assert(facts.subrange(0, facts.len() as int) =~= facts);
    assert forall|g: Fct| #[trigger] r.fact_to_parents.dom().contains(g) implies m.fact_to_parents.dom().contains(
        g,
    ) && (r.fact_to_parents[g] == m.fact_to_parents[g] || r.fact_to_parents[g]
        == m.fact_to_parents[g].remove(p)) && !r.fact_to_parents[g].contains(p)
        && r.fact_to_parents[g].len() > 0 by {
        assert(facts.subrange(0, facts.len() as int).contains(g) == facts.contains(g));
        if !facts.contains(g) && m.fact_to_parents[g].contains(p) {
            assert(m.support[p].contains(g));
        }
    }
    assert forall|q: Tok, g: Fct| r.support.dom().contains(q) && #[trigger] r.support[q].contains(
        g,
    ) implies r.fact_to_parents.dom().contains(g) && r.fact_to_parents[g].contains(q) by {
        assert(m.support[q].contains(g));
        assert(m.fact_to_parents[g].contains(q));
        assert(facts.subrange(0, facts.len() as int).contains(g) == facts.contains(g));
        if m.support.dom().contains(p) && facts.contains(g) {
            assert(m.fact_to_parents[g].remove(p).contains(q));
        }
    }
    assert forall|g: Fct, q: Tok|
        r.fact_to_parents.dom().contains(g) && #[trigger] r.fact_to_parents[g].contains(
            q,
        ) implies r.support.dom().contains(q) && r.support[q].contains(g) by {
        assert(m.fact_to_parents[g].contains(q));
    }
}

pub proof fn theorem_remove_parent_token(m: ExMem, p: Tok)
    requires
        inv(m),
    ensures
        ({
            let r = remove_parent_token(m, p);
            &&& inv(r)
            &&& support_count(r, p) == 0
            &&& !r.satisfied.dom().contains(p)
            &&& r.support_order == m.support_order.remove(p)
            &&& forall|f: Fct| #[trigger]
                r.fact_to_parents.dom().contains(f) ==> !r.fact_to_parents[f].contains(p)
            &&& forall|q: Tok| q != p ==> #[trigger] support_of(r, q) == support_of(m, q)
            &&& orders_unique(m) ==> orders_unique(r)
        }),
{
    let without = ExMem { satisfied: m.satisfied.remove(p), ..m };
    let r = remove_parent_token(m, p);
    lemma_remove_all_support(without, p);
    assert forall|q: Tok| q != p implies #[trigger] support_seq(r, q) == support_seq(m, q) by {
        assert(support_seq(r, q) == support_seq(without, q));
    }
    assert forall|q: Tok| q != p implies #[trigger] support_of(r, q) == support_of(m, q) by {
        assert(support_seq(r, q) == support_seq(m, q));
    }
    assert forall|q: Tok| #[trigger] r.satisfied.dom().contains(q) implies support_count(r, q)
        > 0 by {
        assert(support_seq(r, q) == support_seq(m, q));
        assert(m.satisfied.dom().contains(q));
    }
}

/// Afterwards, one fact supports the parent, from `order` on, whatever did before.
pub proof fn theorem_set_support(m: ExMem, p: Tok, f: Fct, order: u64)
    requires
        inv(m),
    ensures
        ({
            let r = set_support(m, p, f, order);
            &&& inv(r)
            &&& support_seq(r, p) =~= seq![f]
            &&& r.satisfied == m.satisfied
            &&& r.support_order =~= m.support_order.insert(p, order)
            &&& forall|q: Tok| q != p ==> #[trigger] support_of(r, q) == support_of(m, q)
            &&& orders_unique(m) && fresh_order(m, p, order) ==> orders_unique(r)
        }),
{
    let without = remove_all_support(m, p);
    let r = set_support(m, p, f, order);
    lemma_remove_all_support(m, p);
    lemma_add_support(without, p, f, order);
    assert forall|q: Tok| q != p implies #[trigger] support_seq(r, q) == support_seq(m, q) by {
        assert(support_seq(r, q) == support_seq(without, q));
    }
    assert forall|q: Tok| q != p implies #[trigger] support_of(r, q) == support_of(m, q) by {
        assert(support_seq(r, q) == support_seq(m, q));
    }
    assert forall|q: Tok| #[trigger] r.satisfied.dom().contains(q) implies support_count(r, q)
        > 0 by {
        if q != p {
            assert(support_seq(r, q) == support_seq(m, q));
        }
    }
}

} // verus!
