//! Verus model of `MatchMemory` (crates/ferric-rules-core/src/match_memory.rs) and of the
//! negative and exists nodes that use it (rete/search.rs, rete/retract.rs): which match
//! of a pattern decides about which partial match. `ncc_memory.rs` does the same for groups
//! of conditions.
//!
//! What is proved (unbounded: any number of partial matches and facts, any history of
//! operations):
//!
//! 1. Memory. `decide`, `release`, `remove_parent`, `set_passed` and `take_passed` keep the
//!    lists equal to the decisions: the list of a fact holds exactly the partial matches that
//!    it decides about, by rising order, and no list is empty (`valid`). `release` and
//!    `remove_parent` report whether a match decided. The check of production accepts exactly
//!    these memories (`theorem_check_is_exact`), so counting the entries is enough to notice
//!    a decision without one. `bar` takes the partial match out and leaves all others as they
//!    are (`theorem_bar`).
//! 2. `decided_by` gives the partial matches of a fact newest first, each once
//!    (`theorem_decided_by_is_newest_first`).
//! 3. The lists that a restored memory derives are those of the saved one
//!    (`theorem_rebuilt_lists_equal_the_live_ones`).
//! 4. Search. A search in any part of the facts that holds all that match, in the same order,
//!    finds the same match, from the start and behind a fact of both
//!    (`theorem_a_bucket_finds_the_same_match`). So the bucket may be another one for each
//!    search.
//! 5. Node. After any sequence of arrivals and departures of partial matches and facts
//!    (`theorem_any_sequence`), the match that decides about a partial match is the first one
//!    of the first fact that matches it, although a node compares nothing behind it and a
//!    retraction searches only behind the old fact. A partial match has a pass-through token
//!    exactly if a fact decides at an `exists`, or none at a `not`. Each operation sends
//!    one signal for each partial match for which that changes, with the right token, and
//!    none for another one; a partial match that passes on keeps its token.
//! 6. With as many decisions as partial matches, a new fact changes nothing
//!    (`theorem_an_offer_to_decided_partial_matches_does_nothing`), which lets
//!    `compare_matches` (rete/compare.rs) return early.
//!
//! `example_the_next_fact_takes_over` shows for a `not` and an `exists` that the
//! preconditions can be met, and what the operations then do. Mutation checks (each made
//! verification fail): searching one fact too far behind the old one, keeping the order of a
//! replaced decision, offering a fact to decided partial matches, keeping an empty list,
//! keeping the pass-through of a partial match that becomes blocked, and rebuilding the lists
//! from decisions that are not sorted.
//!
//! Model and abstractions (the trusted base besides Verus 0.2026.11.02, vstd and Z3; there is no
//! `assume`, `admit` or `external_body`):
//!
//! * Hash maps are `Map`s, and `OrderedSet` is its abstract value, a sequence without
//!   duplicates in insertion order. That ordered_set.rs refines this is proved in
//!   ordered_set.rs of this directory. Identifiers are integers; the `id` field and the error
//!   strings are omitted.
//! * A relation `Matches` stands for the join tests and the tests of the host on a match: it
//!   gives the first split of a fact that matches, if there is one. It is fixed, so the
//!   outcome of a test may not change between two evaluations, and an error counts as a
//!   match or as none whenever it comes.
//! * Orders are `nat`s from a counter, so the renumbering in `allocate_block_order` at
//!   `u64::MAX` is not modelled.
//! * A node is taken alone. Signals stand for `pass_on` and `retract_token_cascade`, whose
//!   effects do not reach the same node within one operation, as the network has no cycle.
//!   Tokens for `pass_on` are given.
//!
//! Caller protocol (preconditions that rete.rs and its modules see to):
//!
//! * A decision has an order that is greater than all others (`allocate_block_order`), also
//!   one that replaces another.
//! * A partial match arrives once (`search_left`), and a fact once in each alpha memory.
//! * `search_right` gets every partial match that the fact matches and that is not decided
//!   yet, each once (`compare_matches`; beta_memory.rs has the index).
//! * `collect_decisions` lists what a fact decides about, and where the search goes on, before
//!   the fact leaves the alpha memory. The partial matches that go with it are removed before the
//!   first decision is settled.
//! * A decision is recorded before the partial match is passed on, and before `take_passed`
//!   and the cascade.
//! * `bar` is only called for the root token, before a condition that starts a rule. No
//!   decision is recorded for a barred partial match, and it is not passed on (`is_decided`
//!   of rete/search.rs).
//!
//! Known gaps: test CEs behind the condition, which can keep back a partial match
//! (`may_pass`), bar it, or let a later split of a fact decide than the first one that
//! matches (`offer`), the different meaning of an error when a match arrives and when the search
//! goes on, the first condition of a rule with tests of the host, which tests every match
//! (`is_exhaustive`), splits of a new fact that arrive one by one (`enter_splits`), what nodes
//! that compare alike find together (rete/compare.rs), facts whose turn is still to come (`is_hidden`), a reset's facts before
//! the priming (`unprimed`), the order across several nodes and splits
//! (`TransitionKey`), orders that are unique across memories
//! (`validate_block_orders`), and the limits. That each pair is compared at most once is
//! checked by rete/search_tests.rs only. These are models: nothing here is checked against
//! the compiled Rust. The bounded Kani harnesses in
//! crates/ferric-rules-core/src/match_memory/kani_proofs.rs exercise the production code.
use vstd::prelude::*;

verus! {

broadcast use {vstd::set::group_set_lemmas, vstd::map::group_map_lemmas};

// =====================================================================
// Section 0. Shared abstractions
// =====================================================================

/// Opaque identifiers. Production `TokenId`/`FactId` are slotmap keys
/// (crates/ferric-rules-core/src/token.rs:22, fact.rs:172); only equality matters.
pub type TokenId = int;

pub type FactId = int;

/// The capture lengths of a split, `Decision::split`. Only equality matters.
pub type Split = int;

/// Models `OrderedSet::insert` (ordered_set.rs:32) on the abstract value of the set:
/// the keys without duplicates, in insertion order.
pub open spec fn os_insert(s: Seq<TokenId>, k: TokenId) -> Seq<TokenId> {
    if s.contains(k) {
        s
    } else {
        s.push(k)
    }
}

/// Models `OrderedSet::remove` (ordered_set.rs:92): unlink, and keep the order.
pub open spec fn os_remove(s: Seq<TokenId>, k: TokenId) -> Seq<TokenId> {
    if s.contains(k) {
        s.remove(s.index_of(k))
    } else {
        s
    }
}

// =====================================================================
// Section 1. MatchMemory (match_memory.rs)
// =====================================================================

/// Models `struct Decision` (match_memory.rs:33).
pub struct Decision {
    pub fact: FactId,
    pub split: Split,
    pub order: nat,
}

/// Models `struct MatchMemory` (match_memory.rs:47), without the `id` field.
pub struct Memory {
    pub decided: Map<TokenId, Decision>,
    pub lists: Map<FactId, Seq<TokenId>>,
    pub passed: Map<TokenId, TokenId>,
    pub barred: Option<TokenId>,
}

/// The list of a fact, empty if it has none.
pub open spec fn list_of(m: Memory, f: FactId) -> Seq<TokenId> {
    if m.lists.contains_key(f) {
        m.lists[f]
    } else {
        Seq::empty()
    }
}

/// Models `MatchMemory::new` (match_memory.rs:92) and `clear` (match_memory.rs:188).
pub open spec fn empty_memory() -> Memory {
    Memory { decided: Map::empty(), lists: Map::empty(), passed: Map::empty(), barred: None }
}

/// Models `MatchMemory::release` (match_memory.rs:138); the flag is what it returns.
pub open spec fn release(m: Memory, p: TokenId) -> (Memory, bool) {
    if m.decided.contains_key(p) {
        let f = m.decided[p].fact;
        let lists = if m.lists.contains_key(f) {
            let list = os_remove(m.lists[f], p);
            if list.len() == 0 {
                m.lists.remove(f)
            } else {
                m.lists.insert(f, list)
            }
        } else {
            m.lists
        };
        (Memory { decided: m.decided.remove(p), lists, ..m }, true)
    } else {
        (m, false)
    }
}

/// Models `MatchMemory::decide` (match_memory.rs:130).
pub open spec fn decide(m: Memory, p: TokenId, d: Decision) -> Memory {
    let r = release(m, p).0;
    Memory {
        decided: r.decided.insert(p, d),
        lists: r.lists.insert(d.fact, os_insert(list_of(r, d.fact), p)),
        ..r
    }
}

/// Models `MatchMemory::decided_by` (match_memory.rs:152): the list backwards.
pub open spec fn decided_by(m: Memory, f: FactId) -> Seq<TokenId> {
    list_of(m, f).reverse()
}

/// Models `MatchMemory::set_passed` (match_memory.rs:165).
pub open spec fn set_passed(m: Memory, p: TokenId, token: TokenId) -> Memory {
    Memory { passed: m.passed.insert(p, token), ..m }
}

/// Models `MatchMemory::take_passed` (match_memory.rs:176).
pub open spec fn take_passed(m: Memory, p: TokenId) -> (Memory, Option<TokenId>) {
    (
        Memory { passed: m.passed.remove(p), ..m },
        if m.passed.contains_key(p) {
            Some(m.passed[p])
        } else {
            None
        },
    )
}

/// Models `MatchMemory::remove_parent` (match_memory.rs:181).
pub open spec fn remove_parent(m: Memory, p: TokenId) -> (Memory, bool) {
    let barred = if m.barred == Some(p) {
        None
    } else {
        m.barred
    };
    release(Memory { barred, ..take_passed(m, p).0 }, p)
}

/// Models `MatchMemory::bar` (match_memory.rs:105).
pub open spec fn bar(m: Memory, p: TokenId) -> (Memory, bool) {
    let r = remove_parent(m, p);
    (Memory { barred: Some(p), ..r.0 }, r.1)
}

/// No match decides about a barred partial match, and it does not pass.
pub open spec fn barred_is_out(m: Memory) -> bool {
    m.barred matches Some(p) ==> !m.decided.contains_key(p) && !m.passed.contains_key(p)
}

/// Whether the orders rise along a list.
pub open spec fn rises(decided: Map<TokenId, Decision>, s: Seq<TokenId>) -> bool {
    forall|i: int, j: int|
        0 <= i < j < s.len() ==> (#[trigger] decided[s[i]]).order < (#[trigger] decided[s[j]]).order
}

/// The lists agree with the decisions.
pub open spec fn valid(m: Memory) -> bool {
    &&& forall|f: FactId| #[trigger] m.lists.contains_key(f) ==> m.lists[f].len() > 0
    &&& forall|f: FactId, p: TokenId| #[trigger]
        list_of(m, f).contains(p) <==> m.decided.contains_key(p) && m.decided[p].fact == f
    &&& forall|f: FactId| rises(m.decided, #[trigger] list_of(m, f))
}

/// Every order is below the network's counter `next_block_order`.
pub open spec fn orders_below(m: Memory, next: nat) -> bool {
    forall|p: TokenId| #[trigger] m.decided.contains_key(p) ==> m.decided[p].order < next
}

pub proof fn lemma_rises_no_duplicates(decided: Map<TokenId, Decision>, s: Seq<TokenId>)
    requires
        rises(decided, s),
    ensures
        s.no_duplicates(),
{
    assert forall|i: int, j: int| 0 <= i < s.len() && 0 <= j < s.len() && i != j implies s[i]
        != s[j] by {
        if i < j {
            assert(decided[s[i]].order < decided[s[j]].order);
        } else {
            assert(decided[s[j]].order < decided[s[i]].order);
        }
    }
}

/// A list without one member keeps the others in their order.
pub proof fn lemma_os_remove(decided: Map<TokenId, Decision>, s: Seq<TokenId>, k: TokenId)
    requires
        rises(decided, s),
    ensures
        rises(decided, os_remove(s, k)),
        forall|x: TokenId| #[trigger] os_remove(s, k).contains(x) <==> s.contains(x) && x != k,
{
    lemma_rises_no_duplicates(decided, s);
    if s.contains(k) {
        let i = s.index_of(k);
        let t = s.remove(i);
        assert forall|x: TokenId| #[trigger] t.contains(x) <==> s.contains(x) && x != k by {
            if t.contains(x) {
                let j = choose|j: int| 0 <= j < t.len() && t[j] == x;
                let at = if j < i { j } else { j + 1 };
                assert(s[at] == x && at != i);
            }
            if s.contains(x) && x != k {
                let j = choose|j: int| 0 <= j < s.len() && s[j] == x;
                let at = if j < i { j } else { j - 1 };
                assert(t[at] == x);
            }
        }
        assert forall|a: int, b: int| 0 <= a < b < t.len() implies (#[trigger] decided[t[a]]).order
            < (#[trigger] decided[t[b]]).order by {
            let x = if a < i { a } else { a + 1 };
            let y = if b < i { b } else { b + 1 };
            assert(t[a] == s[x] && t[b] == s[y]);
        }
    }
}

pub proof fn lemma_release(m: Memory, p: TokenId)
    requires
        valid(m),
    ensures
        valid(release(m, p).0),
        release(m, p).0.decided == m.decided.remove(p),
        release(m, p).0.passed == m.passed,
        release(m, p).0.barred == m.barred,
        release(m, p).1 == m.decided.contains_key(p),
{
    let r = release(m, p).0;
    if m.decided.contains_key(p) {
        let g = m.decided[p].fact;
        assert(list_of(m, g).contains(p));
        lemma_os_remove(m.decided, m.lists[g], p);
        let list = os_remove(m.lists[g], p);
        assert(list_of(r, g) =~= list);
        assert forall|f: FactId, q: TokenId| #[trigger]
            list_of(r, f).contains(q) <==> r.decided.contains_key(q) && r.decided[q].fact == f by {
            assert(list_of(m, f).contains(q) <==> m.decided.contains_key(q) && m.decided[q].fact
                == f);
            if f != g {
                assert(list_of(r, f) == list_of(m, f));
            }
        }
        assert forall|f: FactId| rises(r.decided, #[trigger] list_of(r, f)) by {
            let s = list_of(r, f);
            if f != g {
                assert(s == list_of(m, f));
            }
            assert(rises(m.decided, s));
            assert forall|i: int, j: int| 0 <= i < j < s.len() implies (#[trigger]
            r.decided[s[i]]).order < (#[trigger] r.decided[s[j]]).order by {
                assert(s.contains(s[i]) && s.contains(s[j]));
                assert(m.decided[s[i]].order < m.decided[s[j]].order);
            }
        }
        assert forall|f: FactId| #[trigger] r.lists.contains_key(f) implies r.lists[f].len() > 0 by {
            if f != g {
                assert(m.lists.contains_key(f));
            }
        }
    } else {
        assert(m.decided.remove(p) =~= m.decided);
    }
}

pub proof fn lemma_decide(m: Memory, p: TokenId, d: Decision)
    requires
        valid(m),
        orders_below(m, d.order),
    ensures
        valid(decide(m, p, d)),
        decide(m, p, d).decided == m.decided.insert(p, d),
        decide(m, p, d).passed == m.passed,
        decide(m, p, d).barred == m.barred,
        // It is the newest one of its fact.
        list_of(decide(m, p, d), d.fact).last() == p,
{
    lemma_release(m, p);
    let r = release(m, p).0;
    let n = decide(m, p, d);
    let old = list_of(r, d.fact);
    assert(!old.contains(p));
    let new = old.push(p);
    assert(list_of(n, d.fact) =~= new);
    assert(n.decided =~= m.decided.insert(p, d));
    assert forall|f: FactId, q: TokenId| #[trigger]
        list_of(n, f).contains(q) <==> n.decided.contains_key(q) && n.decided[q].fact == f by {
        assert(list_of(r, f).contains(q) <==> r.decided.contains_key(q) && r.decided[q].fact == f);
        if f == d.fact {
            if new.contains(q) {
                let i = choose|i: int| 0 <= i < new.len() && new[i] == q;
                if i < old.len() {
                    assert(old[i] == q);
                }
            }
            if q == p {
                assert(new[old.len() as int] == p);
            }
            if old.contains(q) {
                let i = choose|i: int| 0 <= i < old.len() && old[i] == q;
                assert(new[i] == q);
            }
        } else {
            assert(list_of(n, f) == list_of(r, f));
        }
    }
    assert forall|f: FactId| rises(n.decided, #[trigger] list_of(n, f)) by {
        let s = list_of(n, f);
        let t = list_of(r, f);
        assert(rises(r.decided, t));
        assert forall|i: int, j: int| 0 <= i < j < s.len() implies (#[trigger]
        n.decided[s[i]]).order < (#[trigger] n.decided[s[j]]).order by {
            assert(s[i] == t[i]);
            assert(t.contains(t[i]));
            assert(r.decided.contains_key(t[i]) && t[i] != p);
            assert(m.decided.contains_key(t[i]));
            if j < t.len() {
                assert(s[j] == t[j]);
                assert(t.contains(t[j]));
                assert(r.decided[t[i]].order < r.decided[t[j]].order);
            } else {
                assert(f == d.fact && s[j] == p);
            }
        }
    }
    assert forall|f: FactId| #[trigger] n.lists.contains_key(f) implies n.lists[f].len() > 0 by {
        if f != d.fact {
            assert(r.lists.contains_key(f));
        }
    }
}

pub proof fn lemma_remove_parent(m: Memory, p: TokenId)
    requires
        valid(m),
    ensures
        valid(remove_parent(m, p).0),
        remove_parent(m, p).0.decided == m.decided.remove(p),
        remove_parent(m, p).0.passed == m.passed.remove(p),
        remove_parent(m, p).0.barred == if m.barred == Some(p) {
            None
        } else {
            m.barred
        },
        remove_parent(m, p).1 == m.decided.contains_key(p),
{
    let barred = remove_parent(m, p).0.barred;
    let t = Memory { barred, ..take_passed(m, p).0 };
    assert forall|f: FactId| #[trigger] list_of(t, f) == list_of(m, f) by {}
    assert(valid(t));
    lemma_release(t, p);
}

/// A barred partial match has neither a decision nor a pass-through, as if it had never
/// come, and the memory notices if it is given one. All others keep theirs. The caller only
/// bars the root token before a condition that starts a rule, so no other one is barred.
pub proof fn theorem_bar(m: Memory, p: TokenId, d: Decision, token: TokenId)
    requires
        valid(m),
        m.barred is None || m.barred == Some(p),
    ensures
        valid(bar(m, p).0),
        barred_is_out(bar(m, p).0),
        bar(m, p).0.barred == Some(p),
        bar(m, p).0.decided == m.decided.remove(p),
        bar(m, p).0.passed == m.passed.remove(p),
        bar(m, p).1 == m.decided.contains_key(p),
        !barred_is_out(decide(bar(m, p).0, p, d)),
        !barred_is_out(set_passed(bar(m, p).0, p, token)),
        remove_parent(bar(m, p).0, p).0.barred is None,
{
    lemma_remove_parent(m, p);
    let r = remove_parent(m, p).0;
    let b = bar(m, p).0;
    assert forall|f: FactId| #[trigger] list_of(b, f) == list_of(r, f) by {}
    assert(valid(b));
    lemma_release(b, p);
    lemma_remove_parent(b, p);
}

/// The partial matches of a fact come newest first, and are those that it decides about.
pub proof fn theorem_decided_by_is_newest_first(m: Memory, f: FactId)
    requires
        valid(m),
    ensures
        ({
            let turns = decided_by(m, f);
            &&& turns.no_duplicates()
            &&& forall|p: TokenId| #[trigger]
                turns.contains(p) <==> m.decided.contains_key(p) && m.decided[p].fact == f
            &&& forall|i: int, j: int|
                0 <= i < j < turns.len() ==> (#[trigger] m.decided[turns[j]]).order < (
                #[trigger] m.decided[turns[i]]).order
        }),
{
    let s = list_of(m, f);
    let turns = decided_by(m, f);
    assert(rises(m.decided, s));
    lemma_rises_no_duplicates(m.decided, s);
    let n = s.len() as int;
    assert forall|p: TokenId| #[trigger] turns.contains(p) <==> s.contains(p) by {
        if turns.contains(p) {
            let i = choose|i: int| 0 <= i < turns.len() && turns[i] == p;
            assert(s[n - 1 - i] == p);
        }
        if s.contains(p) {
            let i = choose|i: int| 0 <= i < s.len() && s[i] == p;
            assert(turns[n - 1 - i] == p);
        }
    }
    assert forall|i: int, j: int| 0 <= i < j < turns.len() implies (#[trigger]
    m.decided[turns[j]]).order < (#[trigger] m.decided[turns[i]]).order by {
        assert(turns[i] == s[n - 1 - i] && turns[j] == s[n - 1 - j]);
    }
}

// ---------------------------------------------------------------------
// Rebuilding the lists
// ---------------------------------------------------------------------

/// Models the loop of `MatchMemory::derive_lists` (match_memory.rs:213) over the decisions
/// sorted by order.
pub open spec fn derive(decided: Map<TokenId, Decision>, sorted: Seq<TokenId>) -> Map<
    FactId,
    Seq<TokenId>,
>
    decreases sorted.len(),
{
    if sorted.len() == 0 {
        Map::empty()
    } else {
        let lists = derive(decided, sorted.drop_last());
        let p = sorted.last();
        let f = decided[p].fact;
        let list = if lists.contains_key(f) {
            lists[f]
        } else {
            Seq::empty()
        };
        lists.insert(f, os_insert(list, p))
    }
}

/// Two lists with the same members in the order of the decisions are the same.
pub proof fn lemma_sorted_unique(decided: Map<TokenId, Decision>, s: Seq<TokenId>, t: Seq<TokenId>)
    requires
        rises(decided, s),
        rises(decided, t),
        forall|p: TokenId| #[trigger] s.contains(p) <==> t.contains(p),
    ensures
        s == t,
    decreases s.len(),
{
    if s.len() == 0 {
        if t.len() > 0 {
            assert(t.contains(t[0]));
            assert(s.contains(t[0]));
        }
        assert(s =~= t);
    } else {
        assert(s.contains(s.last()));
        assert(t.contains(s.last()));
        assert(t.contains(t.last()));
        assert(s.contains(t.last()));
        let i = choose|i: int| 0 <= i < t.len() && t[i] == s.last();
        let j = choose|j: int| 0 <= j < s.len() && s[j] == t.last();
        if s.last() != t.last() {
            assert(decided[t[i]].order < decided[t[t.len() - 1]].order);
            assert(decided[s[j]].order < decided[s[s.len() - 1]].order);
        }
        let (a, b) = (s.drop_last(), t.drop_last());
        assert forall|p: TokenId| #[trigger] a.contains(p) <==> b.contains(p) by {
            if a.contains(p) {
                let k = choose|k: int| 0 <= k < a.len() && a[k] == p;
                assert(s[k] == p);
                assert(s.contains(p));
                assert(decided[s[k]].order < decided[s[s.len() - 1]].order);
                assert(t.contains(p));
                let l = choose|l: int| 0 <= l < t.len() && t[l] == p;
                assert(l != t.len() - 1);
                assert(b[l] == p);
            }
            if b.contains(p) {
                let k = choose|k: int| 0 <= k < b.len() && b[k] == p;
                assert(t[k] == p);
                assert(t.contains(p));
                assert(decided[t[k]].order < decided[t[t.len() - 1]].order);
                assert(s.contains(p));
                let l = choose|l: int| 0 <= l < s.len() && s[l] == p;
                assert(l != s.len() - 1);
                assert(a[l] == p);
            }
        }
        assert forall|x: int, y: int| 0 <= x < y < a.len() implies (#[trigger]
        decided[a[x]]).order < (#[trigger] decided[a[y]]).order by {
            assert(a[x] == s[x] && a[y] == s[y]);
        }
        assert forall|x: int, y: int| 0 <= x < y < b.len() implies (#[trigger]
        decided[b[x]]).order < (#[trigger] decided[b[y]]).order by {
            assert(b[x] == t[x] && b[y] == t[y]);
        }
        lemma_sorted_unique(decided, a, b);
        assert(s =~= a.push(s.last()));
        assert(t =~= b.push(t.last()));
    }
}

pub proof fn lemma_derive(decided: Map<TokenId, Decision>, sorted: Seq<TokenId>)
    requires
        rises(decided, sorted),
        forall|p: TokenId| #[trigger] sorted.contains(p) ==> decided.contains_key(p),
    ensures
        ({
            let m = Memory { decided, lists: derive(decided, sorted), passed: Map::empty(), barred: None };
            &&& forall|f: FactId| #[trigger] m.lists.contains_key(f) ==> m.lists[f].len() > 0
            &&& forall|f: FactId, p: TokenId| #[trigger]
                list_of(m, f).contains(p) <==> sorted.contains(p) && decided[p].fact == f
            &&& forall|f: FactId| rises(decided, #[trigger] list_of(m, f))
        }),
    decreases sorted.len(),
{
    let m = Memory { decided, lists: derive(decided, sorted), passed: Map::empty(), barred: None };
    if sorted.len() > 0 {
        let rest = sorted.drop_last();
        let q = sorted.last();
        let g = decided[q].fact;
        assert forall|p: TokenId| #[trigger] rest.contains(p) implies decided.contains_key(p)
            && sorted.contains(p) && p != q by {
            let i = choose|i: int| 0 <= i < rest.len() && rest[i] == p;
            assert(sorted[i] == p);
            assert(sorted.contains(p));
            assert(decided[sorted[i]].order < decided[sorted[sorted.len() - 1]].order);
        }
        assert forall|x: int, y: int| 0 <= x < y < rest.len() implies (#[trigger]
        decided[rest[x]]).order < (#[trigger] decided[rest[y]]).order by {
            assert(rest[x] == sorted[x] && rest[y] == sorted[y]);
        }
        lemma_derive(decided, rest);
        let before = Memory { decided, lists: derive(decided, rest), passed: Map::empty(), barred: None };
        let old = list_of(before, g);
        assert(!old.contains(q));
        let new = old.push(q);
        assert(list_of(m, g) =~= new);
        assert forall|f: FactId, p: TokenId| #[trigger]
            list_of(m, f).contains(p) <==> sorted.contains(p) && decided[p].fact == f by {
            assert(list_of(before, f).contains(p) <==> rest.contains(p) && decided[p].fact == f);
            if sorted.contains(p) && p != q {
                let i = choose|i: int| 0 <= i < sorted.len() && sorted[i] == p;
                assert(rest[i] == p);
            }
            if p == q {
                assert(sorted[sorted.len() - 1] == p);
                assert(new[old.len() as int] == p);
            }
            if f == g {
                if new.contains(p) {
                    let i = choose|i: int| 0 <= i < new.len() && new[i] == p;
                    if i < old.len() {
                        assert(old[i] == p);
                    }
                }
                if old.contains(p) {
                    let i = choose|i: int| 0 <= i < old.len() && old[i] == p;
                    assert(new[i] == p);
                }
            } else {
                assert(list_of(m, f) == list_of(before, f));
            }
        }
        assert forall|f: FactId| rises(decided, #[trigger] list_of(m, f)) by {
            let t = list_of(before, f);
            assert(rises(decided, t));
            if f == g {
                assert forall|i: int, j: int| 0 <= i < j < new.len() implies (#[trigger]
                decided[new[i]]).order < (#[trigger] decided[new[j]]).order by {
                    assert(new[i] == old[i]);
                    assert(old.contains(old[i]));
                    if j < old.len() {
                        assert(new[j] == old[j]);
                    } else {
                        assert(rest.contains(old[i]));
                        let k = choose|k: int| 0 <= k < rest.len() && rest[k] == old[i];
                        assert(sorted[k] == old[i]);
                        assert(decided[sorted[k]].order < decided[sorted[sorted.len() - 1]].order);
                    }
                }
            } else {
                assert(list_of(m, f) == t);
            }
        }
        assert forall|f: FactId| #[trigger] m.lists.contains_key(f) implies m.lists[f].len()
            > 0 by {
            if f != g {
                assert(before.lists.contains_key(f));
            }
        }
    }
}

/// The lists that a restored memory derives are those of the saved one.
pub proof fn theorem_rebuilt_lists_equal_the_live_ones(m: Memory, sorted: Seq<TokenId>)
    requires
        valid(m),
        // What `sort_unstable_by_key` returns: the orders are unique.
        rises(m.decided, sorted),
        forall|p: TokenId| #[trigger] sorted.contains(p) <==> m.decided.contains_key(p),
    ensures
        derive(m.decided, sorted) == m.lists,
{
    lemma_derive(m.decided, sorted);
    let r = Memory { decided: m.decided, lists: derive(m.decided, sorted), passed: Map::empty(), barred: None };
    assert forall|f: FactId| #[trigger] list_of(r, f) == list_of(m, f) by {
        assert forall|p: TokenId| #[trigger]
            list_of(r, f).contains(p) <==> list_of(m, f).contains(p) by {}
        assert(rises(m.decided, list_of(r, f)) && rises(m.decided, list_of(m, f)));
        lemma_sorted_unique(m.decided, list_of(r, f), list_of(m, f));
    }
    assert forall|f: FactId| r.lists.contains_key(f) <==> #[trigger] m.lists.contains_key(f) by {
        assert(list_of(r, f) == list_of(m, f));
    }
    assert forall|f: FactId| #[trigger] r.lists.contains_key(f) implies r.lists[f] == m.lists[f] by {
        assert(list_of(r, f) == list_of(m, f));
    }
    assert(r.lists =~= m.lists);
}


// ---------------------------------------------------------------------
// The check of production
// ---------------------------------------------------------------------

/// Models the loop of `MatchMemory::validate_consistency` (match_memory.rs:235) over `keys`,
/// the facts that have a list in any order: how many entries it counts.
pub open spec fn count_listed(m: Memory, keys: Seq<FactId>) -> nat
    decreases keys.len(),
{
    if keys.len() == 0 {
        0
    } else {
        count_listed(m, keys.drop_last()) + list_of(m, keys.last()).len()
    }
}

/// Models `MatchMemory::validate_consistency`: each entry of a list is a decision for its
/// fact, the orders rise, no list is empty, and there are as many entries as decisions.
pub open spec fn passes_check(m: Memory, keys: Seq<FactId>) -> bool {
    &&& forall|f: FactId, i: int|
        m.lists.contains_key(f) && 0 <= i < m.lists[f].len() ==> m.decided.contains_key(
            #[trigger] m.lists[f][i],
        ) && m.decided[m.lists[f][i]].fact == f
    &&& forall|f: FactId| #[trigger] m.lists.contains_key(f) ==> rises(m.decided, m.lists[f])
    &&& forall|f: FactId| #[trigger] m.lists.contains_key(f) ==> m.lists[f].len() > 0
    &&& count_listed(m, keys) == m.decided.dom().len()
    &&& barred_is_out(m)
}

pub open spec fn listed(m: Memory, keys: Seq<FactId>) -> Set<TokenId>
    decreases keys.len(),
{
    if keys.len() == 0 {
        Set::empty()
    } else {
        listed(m, keys.drop_last()).union(list_of(m, keys.last()).to_set())
    }
}

pub proof fn lemma_count_listed(m: Memory, keys: Seq<FactId>)
    requires
        forall|f: FactId, p: TokenId| #[trigger]
            list_of(m, f).contains(p) ==> m.decided.contains_key(p) && m.decided[p].fact == f,
        forall|f: FactId| rises(m.decided, #[trigger] list_of(m, f)),
        keys.no_duplicates(),
    ensures
        listed(m, keys).len() == count_listed(m, keys),
        forall|p: TokenId| #[trigger]
            listed(m, keys).contains(p) <==> m.decided.contains_key(p) && keys.contains(
                m.decided[p].fact,
            ) && list_of(m, m.decided[p].fact).contains(p),
    decreases keys.len(),
{
    if keys.len() > 0 {
        let rest = keys.drop_last();
        let g = keys.last();
        lemma_count_listed(m, rest);
        let list = list_of(m, g);
        lemma_rises_no_duplicates(m.decided, list);
        list.unique_seq_to_set();
        assert(!rest.contains(g)) by {
            if rest.contains(g) {
                let i = choose|i: int| 0 <= i < rest.len() && rest[i] == g;
                assert(keys[i] == keys[keys.len() - 1]);
            }
        }
        let before = listed(m, rest);
        assert(before.disjoint(list.to_set())) by {
            assert forall|p: TokenId| #[trigger] before.contains(p) implies !list.to_set().contains(p) by {
                if list.contains(p) {
                    assert(m.decided[p].fact == g);
                }
            }
        }
        vstd::set_lib::lemma_set_disjoint_lens(before, list.to_set());
        assert forall|p: TokenId| #[trigger]
            listed(m, keys).contains(p) <==> m.decided.contains_key(p) && keys.contains(
                m.decided[p].fact,
            ) && list_of(m, m.decided[p].fact).contains(p) by {
            let f = m.decided[p].fact;
            if rest.contains(f) {
                let i = choose|i: int| 0 <= i < rest.len() && rest[i] == f;
                assert(keys[i] == f);
            }
            if keys.contains(f) && f != g {
                let i = choose|i: int| 0 <= i < keys.len() && keys[i] == f;
                assert(rest[i] == f);
            }
            if f == g {
                assert(keys[keys.len() - 1] == f);
            }
            if list.contains(p) {
                assert(m.decided[p].fact == g);
            }
        }
    }
}

/// The check accepts exactly the memories whose lists agree with the decisions and whose
/// barred partial match is out.
pub proof fn theorem_check_is_exact(m: Memory, keys: Seq<FactId>)
    requires
        keys.no_duplicates(),
        forall|f: FactId| #[trigger] keys.contains(f) <==> m.lists.contains_key(f),
    ensures
        passes_check(m, keys) <==> valid(m) && barred_is_out(m),
{
    if passes_check(m, keys) || valid(m) && barred_is_out(m) {
        assert forall|f: FactId, p: TokenId| #[trigger] list_of(m, f).contains(p) implies m.decided.contains_key(
            p,
        ) && m.decided[p].fact == f by {
            let i = choose|i: int| 0 <= i < list_of(m, f).len() && list_of(m, f)[i] == p;
            assert(m.lists[f][i] == p);
        }
        assert forall|f: FactId| rises(m.decided, #[trigger] list_of(m, f)) by {
            if m.lists.contains_key(f) {
                assert(m.lists[f] == list_of(m, f));
            }
        }
        lemma_count_listed(m, keys);
        let all = listed(m, keys);
        assert(all.subset_of(m.decided.dom()));
        if passes_check(m, keys) {
            vstd::set_lib::lemma_subset_equality(all, m.decided.dom());
            assert forall|f: FactId, p: TokenId| #[trigger]
                list_of(m, f).contains(p) <==> m.decided.contains_key(p) && m.decided[p].fact == f by {
                if m.decided.contains_key(p) {
                    assert(all.contains(p));
                }
            }
        } else {
            assert forall|p: TokenId| m.decided.contains_key(p) implies #[trigger] all.contains(p) by {
                assert(list_of(m, m.decided[p].fact).contains(p));
                assert(keys.contains(m.decided[p].fact));
            }
            assert(all =~= m.decided.dom());
            assert forall|f: FactId, i: int|
                m.lists.contains_key(f) && 0 <= i < m.lists[f].len() implies m.decided.contains_key(
                #[trigger] m.lists[f][i],
            ) && m.decided[m.lists[f][i]].fact == f by {
                assert(list_of(m, f).contains(m.lists[f][i]));
            }
            assert forall|f: FactId| #[trigger] m.lists.contains_key(f) implies rises(
                m.decided,
                m.lists[f],
            ) by {
                assert(rises(m.decided, list_of(m, f)));
            }
        }
    }
}

// =====================================================================
// Section 2. The search for the match that decides (rete/search.rs)
// =====================================================================

/// The first split of a fact that matches a partial match, if there is one: join tests and
/// tests of the host together. A pattern that matches a fact in one way has one split.
pub type Matches = spec_fn(TokenId, FactId) -> Option<Split>;

/// The first fact of `s` from `at` on that matches, with its split. Models
/// `search_first` (rete/search.rs:224) from the start and `search_next`
/// (rete/search.rs:440) from behind the old fact.
pub open spec fn first_from(s: Seq<FactId>, m: Matches, p: TokenId, at: int) -> Option<
    (FactId, Split),
>
    decreases s.len() - at,
{
    if at < 0 || at >= s.len() {
        None
    } else {
        match m(p, s[at]) {
            Some(split) => Some((s[at], split)),
            None => first_from(s, m, p, at + 1),
        }
    }
}

/// `s[i]` is the first fact from `at` on that matches.
pub open spec fn is_first(s: Seq<FactId>, m: Matches, p: TokenId, at: int, i: int) -> bool {
    &&& at <= i < s.len()
    &&& m(p, s[i]) is Some
    &&& forall|j: int| at <= j < i ==> m(p, #[trigger] s[j]) is None
}

pub proof fn lemma_first(s: Seq<FactId>, m: Matches, p: TokenId, at: int) -> (i: int)
    requires
        0 <= at <= s.len(),
    ensures
        match first_from(s, m, p, at) {
            Some((f, split)) => is_first(s, m, p, at, i) && s[i] == f && m(p, f) == Some(split),
            None => forall|j: int| at <= j < s.len() ==> m(p, #[trigger] s[j]) is None,
        },
    decreases s.len() - at,
{
    if at < s.len() && m(p, s[at]) is None {
        lemma_first(s, m, p, at + 1)
    } else {
        at
    }
}

/// The fact at an index decides if none before it matches.
pub proof fn lemma_is_first(s: Seq<FactId>, m: Matches, p: TokenId, at: int, i: int)
    requires
        0 <= at,
        is_first(s, m, p, at, i),
    ensures
        first_from(s, m, p, at) == Some((s[i], m(p, s[i])->0)),
    decreases i - at,
{
    if at < i {
        assert(m(p, s[at]) is None);
        lemma_is_first(s, m, p, at + 1, i);
    }
}

pub proof fn lemma_none_from(s: Seq<FactId>, m: Matches, p: TokenId, at: int)
    requires
        0 <= at <= s.len(),
        forall|j: int| at <= j < s.len() ==> m(p, #[trigger] s[j]) is None,
    ensures
        first_from(s, m, p, at) is None,
    decreases s.len() - at,
{
    if at < s.len() {
        assert(m(p, s[at]) is None);
        lemma_none_from(s, m, p, at + 1);
    }
}

/// `bucket` holds some of `facts` in the same order: `place` gives where.
pub open spec fn is_part(bucket: Seq<FactId>, facts: Seq<FactId>, place: spec_fn(int) -> int) -> bool {
    &&& forall|i: int| 0 <= i < bucket.len() ==> 0 <= #[trigger] place(i) < facts.len() && facts[place(i)] == bucket[i]
    &&& forall|i: int, j: int| 0 <= i < j < bucket.len() ==> #[trigger] place(i) < #[trigger] place(j)
}

/// A search may look at any part of the facts that has all that match (`facts_to_search`,
/// whose candidate theorem is in core_matching.rs): it finds the same match, from the start
/// (`x == 0`, `at == 0`) as well as behind a fact that both hold.
pub proof fn theorem_a_bucket_finds_the_same_match(
    facts: Seq<FactId>,
    bucket: Seq<FactId>,
    place: spec_fn(int) -> int,
    m: Matches,
    p: TokenId,
    x: int,
    at: int,
)
    requires
        facts.no_duplicates(),
        is_part(bucket, facts, place),
        forall|j: int|
            0 <= j < facts.len() && m(p, #[trigger] facts[j]) is Some ==> bucket.contains(facts[j]),
        (x == 0 && at == 0) || (0 < x <= bucket.len() && at == place(x - 1) + 1),
    ensures
        first_from(bucket, m, p, x) == first_from(facts, m, p, at),
{
    assert(0 <= at <= facts.len());
    let i = lemma_first(facts, m, p, at);
    if first_from(facts, m, p, at) is Some {
        assert(bucket.contains(facts[i]));
        let b = choose|b: int| 0 <= b < bucket.len() && bucket[b] == facts[i];
        assert(facts[place(b)] == facts[i] && place(b) == i);
        assert(x <= b) by {
            if b < x {
                if b < x - 1 {
                    assert(place(b) < place(x - 1));
                }
            }
        }
        assert forall|j: int| x <= j < b implies m(p, #[trigger] bucket[j]) is None by {
            assert(place(j) < place(b));
            if x > 0 {
                assert(place(x - 1) < place(j));
            }
            assert(m(p, facts[place(j)]) is None);
        }
        lemma_is_first(bucket, m, p, x, b);
    } else {
        assert forall|j: int| x <= j < bucket.len() implies m(p, #[trigger] bucket[j]) is None by {
            if x > 0 {
                assert(place(x - 1) < place(j));
            }
            assert(0 <= place(j));
            assert(m(p, facts[place(j)]) is None);
        }
        lemma_none_from(bucket, m, p, x);
    }
}

// =====================================================================
// Section 3. A negative or exists node (rete/search.rs, rete/retract.rs)
// =====================================================================

/// What a node does to the nodes below it.
pub enum Signal {
    /// `pass_on` (rete.rs:1952): the parent goes on with a new pass-through token.
    Propagate(TokenId, TokenId),
    /// `retract_token_cascade` of the parent's pass-through token.
    Retract(TokenId, TokenId),
}

pub open spec fn parent_of(s: Signal) -> TokenId {
    match s {
        Signal::Propagate(p, _) => p,
        Signal::Retract(p, _) => p,
    }
}

/// A `not` or `exists` of one pattern, without test CEs behind it.
pub struct Node {
    pub negative: bool,
    /// The facts of the alpha memory, the oldest first.
    pub facts: Seq<FactId>,
    /// The partial matches in the parent's beta memory.
    pub live: Set<TokenId>,
    pub mem: Memory,
    /// `next_block_order`
    pub next: nat,
}

/// The decision about a partial match is the first match of the first fact that matches.
pub open spec fn agrees(n: Node, m: Matches, p: TokenId) -> bool {
    match first_from(n.facts, m, p, 0) {
        Some((f, split)) => n.mem.decided.contains_key(p) && n.mem.decided[p].fact == f
            && n.mem.decided[p].split == split,
        None => !n.mem.decided.contains_key(p),
    }
}

/// Whether the condition holds: some fact matches, or for a `not` none does.
pub open spec fn holds(n: Node, m: Matches, p: TokenId) -> bool {
    (first_from(n.facts, m, p, 0) is Some) != n.negative
}

pub open spec fn passes(n: Node, p: TokenId) -> bool {
    n.mem.passed.contains_key(p)
}

pub open spec fn inv(n: Node, m: Matches) -> bool {
    &&& n.facts.no_duplicates()
    &&& valid(n.mem)
    &&& orders_below(n.mem, n.next)
    &&& forall|p: TokenId| #[trigger] n.mem.decided.contains_key(p) ==> n.live.contains(p)
    &&& forall|p: TokenId| #[trigger] n.mem.passed.contains_key(p) ==> n.live.contains(p)
    &&& forall|p: TokenId| #[trigger]
        n.live.contains(p) ==> agrees(n, m, p) && (passes(n, p) <==> holds(n, m, p))
}

/// The signals tell exactly which partial matches of both states pass in one of them only,
/// each once and with its token; the others keep the token that they had.
pub open spec fn exact(n: Node, r: Node, signals: Seq<Signal>) -> bool {
    &&& forall|i: int, j: int|
        0 <= i < j < signals.len() ==> parent_of(#[trigger] signals[i]) != parent_of(
            #[trigger] signals[j],
        )
    &&& forall|i: int|
        0 <= i < signals.len() ==> match #[trigger] signals[i] {
            Signal::Propagate(p, t) => !passes(n, p) && passes(r, p) && r.mem.passed[p] == t,
            Signal::Retract(p, t) => passes(n, p) && n.mem.passed[p] == t && r.live.contains(p)
                && !passes(r, p),
        }
    &&& forall|p: TokenId| #[trigger]
        r.live.contains(p) && passes(n, p) != passes(r, p) ==> exists|i: int|
            0 <= i < signals.len() && parent_of(#[trigger] signals[i]) == p
    &&& forall|p: TokenId|
        passes(n, p) && #[trigger] passes(r, p) ==> r.mem.passed[p] == n.mem.passed[p]
}

// ---------------------------------------------------------------------
// A partial match arrives
// ---------------------------------------------------------------------

/// Models `search_left` (rete/search.rs:179).
pub open spec fn left_activate(n: Node, m: Matches, p: TokenId, token: TokenId) -> (
    Node,
    Seq<Signal>,
) {
    let found = first_from(n.facts, m, p, 0);
    let (mem, next) = match found {
        Some((fact, split)) => (
            decide(n.mem, p, Decision { fact, split, order: n.next }),
            n.next + 1,
        ),
        None => (n.mem, n.next),
    };
    let goes_on = mem.decided.contains_key(p) != n.negative;
    (
        Node {
            live: n.live.insert(p),
            mem: if goes_on {
                set_passed(mem, p, token)
            } else {
                mem
            },
            next,
            ..n
        },
        if goes_on {
            seq![Signal::Propagate(p, token)]
        } else {
            seq![]
        },
    )
}

pub proof fn lemma_left(n: Node, m: Matches, p: TokenId, token: TokenId)
    requires
        inv(n, m),
        !n.live.contains(p),
    ensures
        inv(left_activate(n, m, p, token).0, m),
        exact(n, left_activate(n, m, p, token).0, left_activate(n, m, p, token).1),
{
    let (r, signals) = left_activate(n, m, p, token);
    assert(!n.mem.decided.contains_key(p) && !n.mem.passed.contains_key(p));
    if let Some((fact, split)) = first_from(n.facts, m, p, 0) {
        lemma_decide(n.mem, p, Decision { fact, split, order: n.next });
    }
    assert forall|f: FactId| #[trigger] list_of(r.mem, f) == list_of(
        if first_from(n.facts, m, p, 0) is Some {
            decide(
                n.mem,
                p,
                Decision {
                    fact: (first_from(n.facts, m, p, 0)->0).0,
                    split: (first_from(n.facts, m, p, 0)->0).1,
                    order: n.next,
                },
            )
        } else {
            n.mem
        },
        f,
    ) by {}
    assert(valid(r.mem));
    assert forall|q: TokenId| #[trigger] r.live.contains(q) implies agrees(r, m, q) && (passes(r, q)
        <==> holds(r, m, q)) by {
        if q != p {
            assert(n.live.contains(q));
        }
    }
    if signals.len() > 0 {
        assert(parent_of(signals[0]) == p);
    }
}

// ---------------------------------------------------------------------
// A fact arrives
// ---------------------------------------------------------------------

/// Models the loop of `search_right` (rete/search.rs:297) with `decide`
/// (rete/search.rs:155) over the partial matches that a fact is offered to. The tokens that
/// `pass_on` creates are given.
pub open spec fn offer(
    n: Node,
    m: Matches,
    f: FactId,
    parents: Seq<TokenId>,
    tokens: spec_fn(TokenId) -> TokenId,
) -> (Memory, nat, Seq<Signal>)
    decreases parents.len(),
{
    if parents.len() == 0 {
        (n.mem, n.next, seq![])
    } else {
        let (mem, next, signals) = offer(n, m, f, parents.drop_last(), tokens);
        let p = parents.last();
        if mem.decided.contains_key(p) || m(p, f) is None {
            (mem, next, signals)
        } else {
            let mem = decide(mem, p, Decision { fact: f, split: m(p, f)->0, order: next });
            if n.negative {
                match take_passed(mem, p) {
                    (mem, Some(token)) => (mem, next + 1, signals.push(Signal::Retract(p, token))),
                    (mem, None) => (mem, next + 1, signals),
                }
            } else {
                (
                    set_passed(mem, p, tokens(p)),
                    next + 1,
                    signals.push(Signal::Propagate(p, tokens(p))),
                )
            }
        }
    }
}

/// A fact arrives in the alpha memory and is offered to `parents`.
pub open spec fn right_activate(
    n: Node,
    m: Matches,
    f: FactId,
    parents: Seq<TokenId>,
    tokens: spec_fn(TokenId) -> TokenId,
) -> (Node, Seq<Signal>) {
    let (mem, next, signals) = offer(n, m, f, parents, tokens);
    (Node { facts: n.facts.push(f), mem, next, ..n }, signals)
}

/// Whether the fact decides about a partial match on its arrival.
pub open spec fn is_new_decision(n: Node, m: Matches, f: FactId, parents: Seq<TokenId>, p: TokenId) -> bool {
    parents.contains(p) && !n.mem.decided.contains_key(p) && m(p, f) is Some
}

pub open spec fn right_signal(n: Node, tokens: spec_fn(TokenId) -> TokenId, p: TokenId) -> Signal {
    if n.negative {
        Signal::Retract(p, n.mem.passed[p])
    } else {
        Signal::Propagate(p, tokens(p))
    }
}

pub proof fn lemma_offer(
    n: Node,
    m: Matches,
    f: FactId,
    parents: Seq<TokenId>,
    tokens: spec_fn(TokenId) -> TokenId,
)
    requires
        inv(n, m),
        parents.no_duplicates(),
        forall|p: TokenId| #[trigger] parents.contains(p) ==> n.live.contains(p),
    ensures
        ({
            let (mem, next, signals) = offer(n, m, f, parents, tokens);
            &&& valid(mem)
            &&& orders_below(mem, next)
            &&& n.next <= next
            &&& forall|p: TokenId| #[trigger]
                mem.decided.contains_key(p) <==> n.mem.decided.contains_key(p)
                    || is_new_decision(n, m, f, parents, p)
            &&& forall|p: TokenId| #[trigger]
                n.mem.decided.contains_key(p) ==> mem.decided[p] == n.mem.decided[p]
            &&& forall|p: TokenId| #[trigger]
                is_new_decision(n, m, f, parents, p) ==> mem.decided[p].fact == f
                    && mem.decided[p].split == m(p, f)->0
            &&& forall|p: TokenId|
                !is_new_decision(n, m, f, parents, p) ==> (#[trigger] mem.passed.contains_key(p)
                    <==> n.mem.passed.contains_key(p))
            &&& forall|p: TokenId|
                !is_new_decision(n, m, f, parents, p) && #[trigger] mem.passed.contains_key(p)
                    ==> mem.passed[p] == n.mem.passed[p]
            &&& forall|p: TokenId| #[trigger]
                is_new_decision(n, m, f, parents, p) ==> (mem.passed.contains_key(p)
                    <==> !n.negative)
            &&& forall|p: TokenId| #[trigger]
                is_new_decision(n, m, f, parents, p) && !n.negative ==> mem.passed[p] == tokens(p)
            &&& forall|i: int|
                0 <= i < signals.len() ==> is_new_decision(
                    n,
                    m,
                    f,
                    parents,
                    parent_of(#[trigger] signals[i]),
                ) && signals[i] == right_signal(n, tokens, parent_of(signals[i]))
            &&& forall|p: TokenId| #[trigger]
                is_new_decision(n, m, f, parents, p) ==> exists|i: int|
                    0 <= i < signals.len() && parent_of(#[trigger] signals[i]) == p
            &&& forall|i: int, j: int|
                0 <= i < j < signals.len() ==> parent_of(#[trigger] signals[i]) != parent_of(
                    #[trigger] signals[j],
                )
        }),
    decreases parents.len(),
{
    if parents.len() > 0 {
        let rest = parents.drop_last();
        let q = parents.last();
        assert forall|p: TokenId| #[trigger] rest.contains(p) implies parents.contains(p) && p != q by {
            let i = choose|i: int| 0 <= i < rest.len() && rest[i] == p;
            assert(parents[i] == p && parents[parents.len() - 1] == q);
        }
        assert forall|p: TokenId| #[trigger] parents.contains(p) implies rest.contains(p) || p == q by {
            let i = choose|i: int| 0 <= i < parents.len() && parents[i] == p;
            if i < rest.len() {
                assert(rest[i] == p);
            }
        }
        assert(parents.contains(q)) by {
            assert(parents[parents.len() - 1] == q);
        }
        lemma_offer(n, m, f, rest, tokens);
        let (mem0, next0, signals0) = offer(n, m, f, rest, tokens);
        let (mem, next, signals) = offer(n, m, f, parents, tokens);
        assert(!is_new_decision(n, m, f, rest, q));
        assert forall|p: TokenId| #[trigger]
            is_new_decision(n, m, f, parents, p) <==> is_new_decision(n, m, f, rest, p) || (p == q
                && !n.mem.decided.contains_key(q) && m(q, f) is Some) by {}
        if mem0.decided.contains_key(q) || m(q, f) is None {
            assert forall|p: TokenId| #[trigger]
                is_new_decision(n, m, f, parents, p) implies exists|i: int|
                0 <= i < signals.len() && parent_of(#[trigger] signals[i]) == p by {
                assert(is_new_decision(n, m, f, rest, p));
            }
        } else {
            let d = Decision { fact: f, split: m(q, f)->0, order: next0 };
            lemma_decide(mem0, q, d);
            let after = decide(mem0, q, d);
            assert forall|g: FactId| #[trigger] list_of(mem, g) == list_of(after, g) by {}
            assert(valid(mem));
            assert(n.live.contains(q));
            assert(agrees(n, m, q) && (passes(n, q) <==> holds(n, m, q)));
            assert(signals == signals0.push(right_signal(n, tokens, q)));
            assert(is_new_decision(n, m, f, parents, q));
            assert(parent_of(signals[signals0.len() as int]) == q);
            assert forall|i: int| 0 <= i < signals.len() implies is_new_decision(
                n,
                m,
                f,
                parents,
                parent_of(#[trigger] signals[i]),
            ) && signals[i] == right_signal(n, tokens, parent_of(signals[i])) by {
                if i < signals0.len() {
                    assert(signals[i] == signals0[i]);
                    assert(is_new_decision(n, m, f, rest, parent_of(signals0[i])));
                }
            }
            assert forall|p: TokenId| #[trigger]
                is_new_decision(n, m, f, parents, p) implies exists|i: int|
                0 <= i < signals.len() && parent_of(#[trigger] signals[i]) == p by {
                if p != q {
                    assert(is_new_decision(n, m, f, rest, p));
                    let i = choose|i: int|
                        0 <= i < signals0.len() && parent_of(#[trigger] signals0[i]) == p;
                    assert(signals[i] == signals0[i]);
                }
            }
            assert forall|i: int, j: int| 0 <= i < j < signals.len() implies parent_of(
                #[trigger] signals[i],
            ) != parent_of(#[trigger] signals[j]) by {
                assert(signals[i] == signals0[i]);
                assert(is_new_decision(n, m, f, rest, parent_of(signals0[i])));
                if j < signals0.len() {
                    assert(signals[j] == signals0[j]);
                }
            }
        }
    } else {
        assert forall|p: TokenId| !(#[trigger] is_new_decision(n, m, f, parents, p)) by {}
    }
}

/// The offer reaches every partial match that the fact matches and none has decided about.
pub open spec fn reaches(n: Node, m: Matches, f: FactId, parents: Seq<TokenId>) -> bool {
    &&& !n.facts.contains(f)
    &&& parents.no_duplicates()
    &&& forall|p: TokenId| #[trigger] parents.contains(p) ==> n.live.contains(p)
    &&& forall|p: TokenId| #[trigger]
        n.live.contains(p) && !n.mem.decided.contains_key(p) && m(p, f) is Some
            ==> parents.contains(p)
}

pub proof fn lemma_push(s: Seq<FactId>, f: FactId, m: Matches, p: TokenId)
    requires
        !s.contains(f),
        s.no_duplicates(),
    ensures
        s.push(f).no_duplicates(),
        first_from(s.push(f), m, p, 0) == (if first_from(s, m, p, 0) is Some {
            first_from(s, m, p, 0)
        } else if m(p, f) is Some {
            Some((f, m(p, f)->0))
        } else {
            None
        }),
{
    let t = s.push(f);
    assert forall|a: int, b: int| 0 <= a < t.len() && 0 <= b < t.len() && a != b implies t[a]
        != t[b] by {
        if a < s.len() {
            assert(s.contains(s[a]));
        }
        if b < s.len() {
            assert(s.contains(s[b]));
        }
    }
    let i = lemma_first(s, m, p, 0);
    if first_from(s, m, p, 0) is Some {
        assert(t[i] == s[i]);
        assert forall|j: int| 0 <= j < i implies m(p, #[trigger] t[j]) is None by {
            assert(t[j] == s[j]);
        }
        lemma_is_first(t, m, p, 0, i);
    } else {
        let last = s.len() as int;
        assert forall|j: int| 0 <= j < last implies m(p, #[trigger] t[j]) is None by {
            assert(t[j] == s[j]);
        }
        assert(t[last] == f);
        if m(p, f) is Some {
            lemma_is_first(t, m, p, 0, last);
        } else {
            assert forall|j: int| 0 <= j < t.len() implies m(p, #[trigger] t[j]) is None by {
                if j < last {
                    assert(t[j] == s[j]);
                }
            }
            lemma_none_from(t, m, p, 0);
        }
    }
}

pub proof fn lemma_right(
    n: Node,
    m: Matches,
    f: FactId,
    parents: Seq<TokenId>,
    tokens: spec_fn(TokenId) -> TokenId,
)
    requires
        inv(n, m),
        reaches(n, m, f, parents),
    ensures
        inv(right_activate(n, m, f, parents, tokens).0, m),
        exact(
            n,
            right_activate(n, m, f, parents, tokens).0,
            right_activate(n, m, f, parents, tokens).1,
        ),
{
    let (r, signals) = right_activate(n, m, f, parents, tokens);
    lemma_offer(n, m, f, parents, tokens);
    lemma_push(n.facts, f, m, 0);
    assert forall|p: TokenId| #[trigger] r.live.contains(p) implies agrees(r, m, p) && (passes(r, p)
        <==> holds(r, m, p)) by {
        assert(n.live.contains(p));
        lemma_push(n.facts, f, m, p);
        assert(is_new_decision(n, m, f, parents, p) <==> !n.mem.decided.contains_key(p) && m(p, f)
            is Some);
    }
    assert forall|p: TokenId| #[trigger] r.mem.decided.contains_key(p) implies r.live.contains(p) by {
        assert(n.mem.decided.contains_key(p) || is_new_decision(n, m, f, parents, p));
    }
    assert forall|p: TokenId| #[trigger] r.mem.passed.contains_key(p) implies r.live.contains(p) by {
        if is_new_decision(n, m, f, parents, p) {
            assert(parents.contains(p));
        }
    }
    assert forall|i: int| 0 <= i < signals.len() implies match #[trigger] signals[i] {
        Signal::Propagate(p, t) => !passes(n, p) && passes(r, p) && r.mem.passed[p] == t,
        Signal::Retract(p, t) => passes(n, p) && n.mem.passed[p] == t && r.live.contains(p)
            && !passes(r, p),
    } by {
        let p = parent_of(signals[i]);
        assert(is_new_decision(n, m, f, parents, p));
        assert(n.live.contains(p));
        assert(agrees(n, m, p) && (passes(n, p) <==> holds(n, m, p)));
    }
    assert forall|p: TokenId| #[trigger]
        r.live.contains(p) && passes(n, p) != passes(r, p) implies exists|i: int|
        0 <= i < signals.len() && parent_of(#[trigger] signals[i]) == p by {
        assert(is_new_decision(n, m, f, parents, p));
    }
}

/// If there are as many decisions as partial matches (`compare_matches`), an
/// offer to any of them does nothing.
pub proof fn theorem_an_offer_to_decided_partial_matches_does_nothing(
    n: Node,
    m: Matches,
    f: FactId,
    parents: Seq<TokenId>,
    tokens: spec_fn(TokenId) -> TokenId,
)
    requires
        inv(n, m),
        n.mem.decided.dom().len() == n.live.len(),
        forall|p: TokenId| #[trigger] parents.contains(p) ==> n.live.contains(p),
    ensures
        offer(n, m, f, parents, tokens) == (n.mem, n.next, Seq::<Signal>::empty()),
    decreases parents.len(),
{
    assert(n.mem.decided.dom().subset_of(n.live));
    vstd::set_lib::lemma_subset_equality(n.mem.decided.dom(), n.live);
    if parents.len() > 0 {
        let rest = parents.drop_last();
        assert forall|p: TokenId| #[trigger] rest.contains(p) implies n.live.contains(p) by {
            let i = choose|i: int| 0 <= i < rest.len() && rest[i] == p;
            assert(parents[i] == p);
            assert(parents.contains(p));
        }
        theorem_an_offer_to_decided_partial_matches_does_nothing(n, m, f, rest, tokens);
        assert(parents[parents.len() - 1] == parents.last());
        assert(parents.contains(parents.last()));
        assert(n.mem.decided.dom().contains(parents.last()));
    }
}

// ---------------------------------------------------------------------
// A partial match goes
// ---------------------------------------------------------------------

/// Models `cleanup_negative_memories_for_token` (rete.rs:1994) for this node.
pub open spec fn retract_parent(n: Node, p: TokenId) -> Node {
    Node { live: n.live.remove(p), mem: remove_parent(n.mem, p).0, ..n }
}

pub proof fn lemma_retract_parent(n: Node, m: Matches, p: TokenId)
    requires
        inv(n, m),
    ensures
        inv(retract_parent(n, p), m),
        exact(n, retract_parent(n, p), seq![]),
{
    let r = retract_parent(n, p);
    lemma_remove_parent(n.mem, p);
    assert forall|q: TokenId| #[trigger] r.live.contains(q) implies agrees(r, m, q) && (passes(r, q)
        <==> holds(r, m, q)) by {
        assert(n.live.contains(q));
    }
}

// ---------------------------------------------------------------------
// A fact goes
// ---------------------------------------------------------------------

/// The partial matches that contain the fact, or extend one that does, go before anything
/// is settled (`remove_tokens`, rete/retract.rs:324).
pub open spec fn drop_parents(mem: Memory, dead: Seq<TokenId>) -> Memory
    decreases dead.len(),
{
    if dead.len() == 0 {
        mem
    } else {
        remove_parent(drop_parents(mem, dead.drop_last()), dead.last()).0
    }
}

/// Models the loop of `withdraw_fact` (rete/retract.rs:169) with `settle_decision`
/// (rete/search.rs:483) over the partial matches that `collect_decisions` (rete.rs:1885) has
/// listed. `n` is the node without the fact, which was at `i`.
pub open spec fn settle(
    n: Node,
    m: Matches,
    f: FactId,
    i: int,
    turns: Seq<TokenId>,
    tokens: spec_fn(TokenId) -> TokenId,
) -> (Memory, nat, Seq<Signal>)
    decreases turns.len(),
{
    if turns.len() == 0 {
        (n.mem, n.next, seq![])
    } else {
        let (mem, next, signals) = settle(n, m, f, i, turns.drop_last(), tokens);
        let p = turns.last();
        if !mem.decided.contains_key(p) || mem.decided[p].fact != f {
            (mem, next, signals)
        } else {
            match first_from(n.facts, m, p, i) {
                Some((fact, split)) => (
                    decide(mem, p, Decision { fact, split, order: next }),
                    next + 1,
                    signals,
                ),
                None => {
                    let mem = release(mem, p).0;
                    if n.negative {
                        (
                            set_passed(mem, p, tokens(p)),
                            next,
                            signals.push(Signal::Propagate(p, tokens(p))),
                        )
                    } else {
                        match take_passed(mem, p) {
                            (mem, Some(token)) => (
                                mem,
                                next,
                                signals.push(Signal::Retract(p, token)),
                            ),
                            (mem, None) => (mem, next, signals),
                        }
                    }
                },
            }
        }
    }
}

/// The node when the fact at `i` and the partial matches in `dead` are gone.
pub open spec fn without(n: Node, i: int, dead: Seq<TokenId>) -> Node {
    Node {
        facts: n.facts.remove(i),
        live: n.live.difference(dead.to_set()),
        mem: drop_parents(n.mem, dead),
        ..n
    }
}

/// Models `withdraw_fact` (rete/retract.rs:106) for this node.
pub open spec fn retract_fact(
    n: Node,
    m: Matches,
    i: int,
    dead: Seq<TokenId>,
    turns: Seq<TokenId>,
    tokens: spec_fn(TokenId) -> TokenId,
) -> (Node, Seq<Signal>) {
    let rest = without(n, i, dead);
    let (mem, next, signals) = settle(rest, m, n.facts[i], i, turns, tokens);
    (Node { mem, next, ..rest }, signals)
}

pub proof fn lemma_drop_parents(mem: Memory, dead: Seq<TokenId>)
    requires
        valid(mem),
    ensures
        valid(drop_parents(mem, dead)),
        forall|p: TokenId| #[trigger]
            drop_parents(mem, dead).decided.contains_key(p) <==> mem.decided.contains_key(p)
                && !dead.contains(p),
        forall|p: TokenId| #[trigger]
            drop_parents(mem, dead).decided.contains_key(p) ==> drop_parents(mem, dead).decided[p]
                == mem.decided[p],
        forall|p: TokenId| #[trigger]
            drop_parents(mem, dead).passed.contains_key(p) <==> mem.passed.contains_key(p)
                && !dead.contains(p),
        forall|p: TokenId| #[trigger]
            drop_parents(mem, dead).passed.contains_key(p) ==> drop_parents(mem, dead).passed[p]
                == mem.passed[p],
    decreases dead.len(),
{
    if dead.len() > 0 {
        let rest = dead.drop_last();
        lemma_drop_parents(mem, rest);
        lemma_remove_parent(drop_parents(mem, rest), dead.last());
        assert forall|p: TokenId| #[trigger] dead.contains(p) <==> rest.contains(p) || p == dead.last() by {
            if dead.contains(p) {
                let i = choose|i: int| 0 <= i < dead.len() && dead[i] == p;
                if i < rest.len() {
                    assert(rest[i] == p);
                }
            }
            if rest.contains(p) {
                let i = choose|i: int| 0 <= i < rest.len() && rest[i] == p;
                assert(dead[i] == p);
            }
            if p == dead.last() {
                assert(dead[dead.len() - 1] == p);
            }
        }
    }
}

/// What a search from the start finds without the fact at `i`: the same as with it, or what
/// comes behind it if it was the first.
pub proof fn lemma_remove_fact(s: Seq<FactId>, i: int, m: Matches, p: TokenId)
    requires
        s.no_duplicates(),
        0 <= i < s.len(),
    ensures
        s.remove(i).no_duplicates(),
        first_from(s.remove(i), m, p, 0) == (match first_from(s, m, p, 0) {
            Some((f, split)) => if f == s[i] {
                first_from(s.remove(i), m, p, i)
            } else {
                Some((f, split))
            },
            None => None,
        }),
{
    let t = s.remove(i);
    assert forall|a: int, b: int| 0 <= a < t.len() && 0 <= b < t.len() && a != b implies t[a]
        != t[b] by {
        let x = if a < i { a } else { a + 1 };
        let y = if b < i { b } else { b + 1 };
        assert(t[a] == s[x] && t[b] == s[y] && x != y);
    }
    let k = lemma_first(s, m, p, 0);
    match first_from(s, m, p, 0) {
        None => {
            assert forall|j: int| 0 <= j < t.len() implies m(p, #[trigger] t[j]) is None by {
                assert(t[j] == s[if j < i { j } else { j + 1 }]);
            }
            lemma_none_from(t, m, p, 0);
        },
        Some((f, _)) => {
            if f == s[i] {
                assert(k == i);
                let l = lemma_first(t, m, p, i);
                assert forall|j: int| 0 <= j < i implies m(p, #[trigger] t[j]) is None by {
                    assert(t[j] == s[j]);
                }
                if first_from(t, m, p, i) is Some {
                    assert(is_first(t, m, p, 0, l));
                    lemma_is_first(t, m, p, 0, l);
                    lemma_is_first(t, m, p, i, l);
                } else {
                    lemma_none_from(t, m, p, 0);
                }
            } else {
                assert(k != i);
                let l = if k < i { k } else { k - 1 };
                assert(t[l] == s[k]);
                assert forall|j: int| 0 <= j < l implies m(p, #[trigger] t[j]) is None by {
                    assert(t[j] == s[if j < i { j } else { j + 1 }]);
                }
                lemma_is_first(t, m, p, 0, l);
            }
        },
    }
}

/// Whether a turn comes to a partial match that the fact has decided about.
pub open spec fn is_settled(n: Node, f: FactId, turns: Seq<TokenId>, p: TokenId) -> bool {
    turns.contains(p) && n.mem.decided.contains_key(p) && n.mem.decided[p].fact == f
}

/// Whether no other fact decides about it.
pub open spec fn is_released(
    n: Node,
    m: Matches,
    f: FactId,
    i: int,
    turns: Seq<TokenId>,
    p: TokenId,
) -> bool {
    is_settled(n, f, turns, p) && first_from(n.facts, m, p, i) is None
}

pub open spec fn release_signal(n: Node, tokens: spec_fn(TokenId) -> TokenId, p: TokenId) -> Signal {
    if n.negative {
        Signal::Propagate(p, tokens(p))
    } else {
        Signal::Retract(p, n.mem.passed[p])
    }
}

pub proof fn lemma_settle(
    n: Node,
    m: Matches,
    f: FactId,
    i: int,
    turns: Seq<TokenId>,
    tokens: spec_fn(TokenId) -> TokenId,
)
    requires
        valid(n.mem),
        orders_below(n.mem, n.next),
        !n.facts.contains(f),
        0 <= i <= n.facts.len(),
        turns.no_duplicates(),
        forall|p: TokenId| #[trigger]
            n.mem.decided.contains_key(p) ==> (n.mem.passed.contains_key(p) <==> !n.negative),
    ensures
        ({
            let (mem, next, signals) = settle(n, m, f, i, turns, tokens);
            &&& valid(mem)
            &&& orders_below(mem, next)
            &&& forall|p: TokenId| #[trigger]
                mem.decided.contains_key(p) <==> n.mem.decided.contains_key(p) && !is_released(
                    n,
                    m,
                    f,
                    i,
                    turns,
                    p,
                )
            &&& forall|p: TokenId| #[trigger]
                mem.decided.contains_key(p) ==> if is_settled(n, f, turns, p) {
                    first_from(n.facts, m, p, i) == Some(
                        (mem.decided[p].fact, mem.decided[p].split),
                    )
                } else {
                    mem.decided[p] == n.mem.decided[p]
                }
            &&& forall|p: TokenId|
                !is_released(n, m, f, i, turns, p) ==> (#[trigger] mem.passed.contains_key(p)
                    <==> n.mem.passed.contains_key(p))
            &&& forall|p: TokenId|
                !is_released(n, m, f, i, turns, p) && #[trigger] mem.passed.contains_key(p)
                    ==> mem.passed[p] == n.mem.passed[p]
            &&& forall|p: TokenId| #[trigger]
                is_released(n, m, f, i, turns, p) ==> (mem.passed.contains_key(p) <==> n.negative)
            &&& forall|p: TokenId| #[trigger]
                is_released(n, m, f, i, turns, p) && n.negative ==> mem.passed[p] == tokens(p)
            &&& forall|k: int|
                0 <= k < signals.len() ==> is_released(
                    n,
                    m,
                    f,
                    i,
                    turns,
                    parent_of(#[trigger] signals[k]),
                ) && signals[k] == release_signal(n, tokens, parent_of(signals[k]))
            &&& forall|p: TokenId| #[trigger]
                is_released(n, m, f, i, turns, p) ==> exists|k: int|
                    0 <= k < signals.len() && parent_of(#[trigger] signals[k]) == p
            &&& forall|k: int, l: int|
                0 <= k < l < signals.len() ==> parent_of(#[trigger] signals[k]) != parent_of(
                    #[trigger] signals[l],
                )
        }),
    decreases turns.len(),
{
    if turns.len() > 0 {
        let rest = turns.drop_last();
        let q = turns.last();
        assert forall|p: TokenId| #[trigger] rest.contains(p) implies turns.contains(p) && p != q by {
            let k = choose|k: int| 0 <= k < rest.len() && rest[k] == p;
            assert(turns[k] == p && turns[turns.len() - 1] == q);
        }
        assert forall|p: TokenId| #[trigger] turns.contains(p) implies rest.contains(p) || p == q by {
            let k = choose|k: int| 0 <= k < turns.len() && turns[k] == p;
            if k < rest.len() {
                assert(rest[k] == p);
            }
        }
        assert(turns.contains(q)) by {
            assert(turns[turns.len() - 1] == q);
        }
        lemma_settle(n, m, f, i, rest, tokens);
        let (mem0, next0, signals0) = settle(n, m, f, i, rest, tokens);
        let (mem, next, signals) = settle(n, m, f, i, turns, tokens);
        assert(!is_settled(n, f, rest, q) && !is_released(n, m, f, i, rest, q));
        assert forall|p: TokenId| #[trigger]
            is_settled(n, f, turns, p) <==> is_settled(n, f, rest, p) || (p == q
                && n.mem.decided.contains_key(q) && n.mem.decided[q].fact == f) by {}
        assert forall|p: TokenId| #[trigger]
            is_released(n, m, f, i, turns, p) <==> is_released(n, m, f, i, rest, p) || (p == q
                && is_settled(n, f, turns, q) && first_from(n.facts, m, q, i) is None) by {
            assert(is_settled(n, f, turns, p) <==> is_settled(n, f, rest, p) || (p == q
                && n.mem.decided.contains_key(q) && n.mem.decided[q].fact == f));
        }
        assert(mem0.decided.contains_key(q) <==> n.mem.decided.contains_key(q));
        if !is_settled(n, f, turns, q) {
            assert(mem == mem0 && signals == signals0);
            assert forall|p: TokenId| #[trigger]
                is_released(n, m, f, i, turns, p) implies exists|k: int|
                0 <= k < signals.len() && parent_of(#[trigger] signals[k]) == p by {
                assert(is_released(n, m, f, i, rest, p));
            }
        } else if let Some((fact, split)) = first_from(n.facts, m, q, i) {
            lemma_decide(mem0, q, Decision { fact, split, order: next0 });
            assert(signals == signals0);
            assert forall|p: TokenId| #[trigger]
                is_released(n, m, f, i, turns, p) implies exists|k: int|
                0 <= k < signals.len() && parent_of(#[trigger] signals[k]) == p by {
                assert(is_released(n, m, f, i, rest, p));
            }
        } else {
            lemma_release(mem0, q);
            let after = release(mem0, q).0;
            assert forall|g: FactId| #[trigger] list_of(mem, g) == list_of(after, g) by {}
            assert(valid(mem));
            assert(signals == signals0.push(release_signal(n, tokens, q)));
            assert(is_released(n, m, f, i, turns, q));
            assert(parent_of(signals[signals0.len() as int]) == q);
            assert forall|k: int| 0 <= k < signals.len() implies is_released(
                n,
                m,
                f,
                i,
                turns,
                parent_of(#[trigger] signals[k]),
            ) && signals[k] == release_signal(n, tokens, parent_of(signals[k])) by {
                if k < signals0.len() {
                    assert(signals[k] == signals0[k]);
                    assert(is_released(n, m, f, i, rest, parent_of(signals0[k])));
                }
            }
            assert forall|p: TokenId| #[trigger]
                is_released(n, m, f, i, turns, p) implies exists|k: int|
                0 <= k < signals.len() && parent_of(#[trigger] signals[k]) == p by {
                if p != q {
                    assert(is_released(n, m, f, i, rest, p));
                    let k = choose|k: int|
                        0 <= k < signals0.len() && parent_of(#[trigger] signals0[k]) == p;
                    assert(signals[k] == signals0[k]);
                }
            }
            assert forall|k: int, l: int| 0 <= k < l < signals.len() implies parent_of(
                #[trigger] signals[k],
            ) != parent_of(#[trigger] signals[l]) by {
                assert(signals[k] == signals0[k]);
                assert(is_released(n, m, f, i, rest, parent_of(signals0[k])));
                if l < signals0.len() {
                    assert(signals[l] == signals0[l]);
                }
            }
        }
    } else {
        assert forall|p: TokenId| !(#[trigger] is_settled(n, f, turns, p)) by {}
    }
}

/// The turns are the partial matches that the fact decides about, in any order, as listed
/// before anything is removed; `theorem_decided_by_is_newest_first` gives them for one fact.
pub open spec fn lists_all(n: Node, i: int, turns: Seq<TokenId>) -> bool {
    &&& turns.no_duplicates()
    &&& forall|p: TokenId| #[trigger]
        turns.contains(p) <==> n.mem.decided.contains_key(p) && n.mem.decided[p].fact == n.facts[i]
}

pub proof fn lemma_retract_fact(
    n: Node,
    m: Matches,
    i: int,
    dead: Seq<TokenId>,
    turns: Seq<TokenId>,
    tokens: spec_fn(TokenId) -> TokenId,
)
    requires
        inv(n, m),
        0 <= i < n.facts.len(),
        lists_all(n, i, turns),
    ensures
        inv(retract_fact(n, m, i, dead, turns, tokens).0, m),
        exact(
            n,
            retract_fact(n, m, i, dead, turns, tokens).0,
            retract_fact(n, m, i, dead, turns, tokens).1,
        ),
{
    let f = n.facts[i];
    let rest = without(n, i, dead);
    let (r, signals) = retract_fact(n, m, i, dead, turns, tokens);
    lemma_drop_parents(n.mem, dead);
    lemma_remove_fact(n.facts, i, m, 0);
    assert(!rest.facts.contains(f)) by {
        if rest.facts.contains(f) {
            let j = choose|j: int| 0 <= j < rest.facts.len() && rest.facts[j] == f;
            assert(n.facts[if j < i { j } else { j + 1 }] == f);
        }
    }
    assert forall|p: TokenId| #[trigger] rest.mem.decided.contains_key(p) implies (
    rest.mem.passed.contains_key(p) <==> !n.negative) by {
        assert(n.mem.decided.contains_key(p));
        assert(n.live.contains(p));
        assert(agrees(n, m, p) && (passes(n, p) <==> holds(n, m, p)));
    }
    assert(orders_below(rest.mem, rest.next));
    lemma_settle(rest, m, f, i, turns, tokens);
    assert forall|p: TokenId| #[trigger] r.live.contains(p) implies agrees(r, m, p) && (passes(r, p)
        <==> holds(r, m, p)) by {
        assert(n.live.contains(p) && !dead.contains(p));
        assert(agrees(n, m, p) && (passes(n, p) <==> holds(n, m, p)));
        lemma_remove_fact(n.facts, i, m, p);
        assert(rest.mem.decided.contains_key(p) <==> n.mem.decided.contains_key(p));
        assert(is_settled(rest, f, turns, p) <==> n.mem.decided.contains_key(p)
            && n.mem.decided[p].fact == f);
        if is_released(rest, m, f, i, turns, p) {
            assert(!r.mem.decided.contains_key(p));
        } else {
            assert(r.mem.passed.contains_key(p) <==> rest.mem.passed.contains_key(p));
            assert(rest.mem.passed.contains_key(p) <==> n.mem.passed.contains_key(p));
            assert(r.mem.decided.contains_key(p) <==> rest.mem.decided.contains_key(p));
        }
    }
    assert forall|p: TokenId| #[trigger] r.mem.decided.contains_key(p) implies r.live.contains(p) by {
        assert(rest.mem.decided.contains_key(p));
        assert(n.mem.decided.contains_key(p));
    }
    assert forall|p: TokenId| #[trigger] r.mem.passed.contains_key(p) implies r.live.contains(p) by {
        if is_released(rest, m, f, i, turns, p) {
            assert(rest.mem.decided.contains_key(p));
            assert(n.mem.decided.contains_key(p));
        } else {
            assert(rest.mem.passed.contains_key(p));
            assert(n.mem.passed.contains_key(p));
        }
    }
    assert forall|k: int| 0 <= k < signals.len() implies match #[trigger] signals[k] {
        Signal::Propagate(p, t) => !passes(n, p) && passes(r, p) && r.mem.passed[p] == t,
        Signal::Retract(p, t) => passes(n, p) && n.mem.passed[p] == t && r.live.contains(p)
            && !passes(r, p),
    } by {
        let p = parent_of(signals[k]);
        assert(is_released(rest, m, f, i, turns, p));
        assert(rest.mem.decided.contains_key(p));
        assert(n.mem.decided.contains_key(p));
        assert(n.live.contains(p));
        assert(agrees(n, m, p) && (passes(n, p) <==> holds(n, m, p)));
        assert(rest.mem.passed.contains_key(p) <==> n.mem.passed.contains_key(p));
    }
    assert forall|p: TokenId| #[trigger]
        r.live.contains(p) && passes(n, p) != passes(r, p) implies exists|k: int|
        0 <= k < signals.len() && parent_of(#[trigger] signals[k]) == p by {
        assert(rest.mem.passed.contains_key(p) <==> n.mem.passed.contains_key(p));
        assert(is_released(rest, m, f, i, turns, p));
    }
    assert forall|p: TokenId| passes(n, p) && #[trigger] passes(r, p) implies r.mem.passed[p]
        == n.mem.passed[p] by {
        if is_released(rest, m, f, i, turns, p) {
            assert(rest.mem.decided.contains_key(p));
            assert(n.mem.decided.contains_key(p));
            assert(n.live.contains(p));
            assert(agrees(n, m, p) && (passes(n, p) <==> holds(n, m, p)));
        } else {
            assert(rest.mem.passed.contains_key(p));
        }
    }
}

// ---------------------------------------------------------------------
// Any sequence of operations
// ---------------------------------------------------------------------

pub enum Op {
    /// A partial match arrives, with the token that would pass it on.
    Left(TokenId, TokenId),
    /// A fact arrives and is offered to these partial matches.
    Right(FactId, Seq<TokenId>, spec_fn(TokenId) -> TokenId),
    /// The fact at this place goes, with these partial matches, and settles those.
    RetractFact(int, Seq<TokenId>, Seq<TokenId>, spec_fn(TokenId) -> TokenId),
    /// A partial match goes.
    RetractParent(TokenId),
}

pub open spec fn step(n: Node, m: Matches, op: Op) -> (Node, Seq<Signal>) {
    match op {
        Op::Left(p, token) => left_activate(n, m, p, token),
        Op::Right(f, parents, tokens) => right_activate(n, m, f, parents, tokens),
        Op::RetractFact(i, dead, turns, tokens) => retract_fact(n, m, i, dead, turns, tokens),
        Op::RetractParent(p) => (retract_parent(n, p), seq![]),
    }
}

/// What the callers see to.
pub open spec fn admissible(n: Node, m: Matches, op: Op) -> bool {
    match op {
        Op::Left(p, _) => !n.live.contains(p),
        Op::Right(f, parents, _) => reaches(n, m, f, parents),
        Op::RetractFact(i, _, turns, _) => 0 <= i < n.facts.len() && lists_all(n, i, turns),
        Op::RetractParent(_) => true,
    }
}

/// A node that a reset has cleared, or a new one over facts that are there.
pub open spec fn start(negative: bool, facts: Seq<FactId>, next: nat) -> Node {
    Node { negative, facts, live: Set::empty(), mem: empty_memory(), next }
}

pub open spec fn run(n: Node, m: Matches, ops: Seq<Op>) -> Node
    decreases ops.len(),
{
    if ops.len() == 0 {
        n
    } else {
        step(run(n, m, ops.drop_last()), m, ops.last()).0
    }
}

pub open spec fn all_admissible(n: Node, m: Matches, ops: Seq<Op>) -> bool
    decreases ops.len(),
{
    ops.len() == 0 || (all_admissible(n, m, ops.drop_last()) && admissible(
        run(n, m, ops.drop_last()),
        m,
        ops.last(),
    ))
}

/// After any sequence of arrivals and departures on both sides, the first match decides
/// about each partial match, it passes exactly if the condition holds, and the last
/// operation has sent one signal for each partial match for which that changed.
pub proof fn theorem_any_sequence(negative: bool, facts: Seq<FactId>, next: nat, m: Matches, ops: Seq<Op>)
    requires
        facts.no_duplicates(),
        all_admissible(start(negative, facts, next), m, ops),
    ensures
        ({
            let n = start(negative, facts, next);
            &&& inv(run(n, m, ops), m)
            &&& run(n, m, ops).negative == negative
            &&& ops.len() > 0 ==> exact(
                run(n, m, ops.drop_last()),
                run(n, m, ops),
                step(run(n, m, ops.drop_last()), m, ops.last()).1,
            )
        }),
    decreases ops.len(),
{
    let n = start(negative, facts, next);
    if ops.len() > 0 {
        theorem_any_sequence(negative, facts, next, m, ops.drop_last());
        let before = run(n, m, ops.drop_last());
        match ops.last() {
            Op::Left(p, token) => lemma_left(before, m, p, token),
            Op::Right(f, parents, tokens) => lemma_right(before, m, f, parents, tokens),
            Op::RetractFact(i, dead, turns, tokens) => lemma_retract_fact(
                before,
                m,
                i,
                dead,
                turns,
                tokens,
            ),
            Op::RetractParent(p) => lemma_retract_parent(before, m, p),
        }
    } else {
        assert(valid(n.mem)) by {
            assert forall|f: FactId| (#[trigger] list_of(n.mem, f)).len() == 0 by {}
        }
    }
}

// ---------------------------------------------------------------------
// Witnesses
// ---------------------------------------------------------------------

/// Two facts match one partial match, which arrives between them. The second takes over when
/// the first goes, and the partial match changes only when both are gone: a `not` blocks it
/// until then, and an `exists` lets it pass until then.
pub proof fn example_the_next_fact_takes_over(negative: bool)
    ensures
        ({
            let m: Matches = |p: TokenId, f: FactId| Some(f + 1);
            let tokens = |p: TokenId| p + 100;
            let n0 = start(negative, seq![10], 0);
            let (n1, s1) = left_activate(n0, m, 1, 101);
            let (n2, s2) = right_activate(n1, m, 20, seq![], tokens);
            let (n3, s3) = retract_fact(n2, m, 0, seq![], seq![1], tokens);
            let (n4, s4) = retract_fact(n3, m, 0, seq![], seq![1], tokens);
            &&& all_admissible(
                n0,
                m,
                seq![
                    Op::Left(1, 101),
                    Op::Right(20, seq![], tokens),
                    Op::RetractFact(0, seq![], seq![1], tokens),
                    Op::RetractFact(0, seq![], seq![1], tokens),
                ],
            )
            &&& n1.mem.decided[1] == (Decision { fact: 10, split: 11, order: 0 })
            &&& n2.mem == n1.mem
            &&& n3.mem.decided[1] == (Decision { fact: 20, split: 21, order: 1 })
            &&& !n4.mem.decided.contains_key(1)
            &&& s2.len() == 0 && s3.len() == 0
            &&& negative ==> s1.len() == 0 && s4 == seq![Signal::Propagate(1, 101)]
            &&& !negative ==> s1 == seq![Signal::Propagate(1, 101)] && s4 == seq![
                Signal::Retract(1, 101),
            ]
        }),
{
    reveal_with_fuel(first_from, 3);
    reveal_with_fuel(settle, 3);
    reveal_with_fuel(offer, 3);
    reveal_with_fuel(drop_parents, 3);
    let m: Matches = |p: TokenId, f: FactId| Some(f + 1);
    let tokens = |p: TokenId| p + 100;
    let n0 = start(negative, seq![10], 0);
    let ops = seq![
        Op::Left(1, 101),
        Op::Right(20, seq![], tokens),
        Op::RetractFact(0, seq![], seq![1], tokens),
        Op::RetractFact(0, seq![], seq![1], tokens),
    ];
    let o3 = ops.drop_last();
    let o2 = o3.drop_last();
    let o1 = o2.drop_last();
    let o0 = o1.drop_last();
    assert(o0.len() == 0);
    assert(run(n0, m, o0) == n0 && all_admissible(n0, m, o0));
    let (n1, s1) = left_activate(n0, m, 1, 101);
    assert(run(n0, m, o1) == n1 && all_admissible(n0, m, o1));
    let d = Decision { fact: 10, split: 11, order: 0 };
    assert(n1.mem.decided =~= map![1int => d]);
    let (n2, s2) = right_activate(n1, m, 20, seq![], tokens);
    assert(!n1.facts.contains(20)) by {
        assert(n1.facts.len() == 1 && n1.facts[0] == 10);
    }
    assert forall|p: TokenId| #[trigger] n1.live.contains(p) implies p == 1 by {}
    assert(reaches(n1, m, 20, seq![]));
    assert(run(n0, m, o2) == n2 && all_admissible(n0, m, o2));
    assert(n2.facts =~= seq![10, 20]);
    let one = seq![1int];
    assert(one.contains(1)) by {
        assert(one[0] == 1);
    }
    assert(lists_all(n2, 0, one));
    let (n3, s3) = retract_fact(n2, m, 0, seq![], one, tokens);
    assert(n2.facts.remove(0) =~= seq![20]);
    assert(one.drop_last().len() == 0);
    assert(run(n0, m, o3) == n3 && all_admissible(n0, m, o3));
    assert(n3.mem.decided[1] == (Decision { fact: 20, split: 21, order: 1 }));
    assert(n3.facts =~= seq![20]);
    assert(lists_all(n3, 0, one));
    let (n4, s4) = retract_fact(n3, m, 0, seq![], one, tokens);
    assert(n3.facts.remove(0).len() == 0);
    assert(all_admissible(n0, m, ops));
    if negative {
        assert(s4 =~= seq![Signal::Propagate(1, 101)]);
    } else {
        assert(n3.mem.passed[1] == 101);
        assert(s4 =~= seq![Signal::Retract(1, 101)]);
    }
}

} // verus!
