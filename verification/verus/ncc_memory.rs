//! Verus model of `NccMemory` (crates/ferric-rules-core/src/ncc.rs) and of the
//! node protocol around it (crates/ferric-rules-core/src/rete/ncc.rs).
//!
//! What is proved (unbounded: any number of groups, parent tokens and subnetwork
//! results, any history of operations):
//!
//! 1. `new` and `clear` establish `validate_consistency`. `enter`, `add_result`,
//!    `hold`, `set_passed`, `take_passed` and `remove_parent` preserve it. So does
//!    `remove_result` once `release_next` or `remove_parent` has settled every
//!    parent token that the result held, in any order and with any number of
//!    removed results in between: `inv(m, key, pending)` describes the states in
//!    between, where the `pending` parent tokens are neither open nor held by a
//!    result that counts.
//! 2. Who holds whom: a parent token is held only while its group has a result.
//!    Removing a result releases parent tokens exactly if it is the oldest of its
//!    group and holds some, and then all of them, the last one held first. The
//!    next result holds them if there is one, and otherwise they are open. The next
//!    result takes over all of them at once in `release_next`, which is the same as
//!    one after the other (`lemma_hand_over`).
//! 3. Chronology: ranks are unique and grow with every `enter`, so that the order
//!    in which `add_result` offers open parent tokens is the reverse of their
//!    arrival.
//! 4. `remove_parent` removes every trace of the token and changes nothing else.
//! 5. The node (`theorem_node_sequences`): after any sequence of left activations,
//!    right activations and retractions, a parent token has a pass-through exactly
//!    if its test CEs hold and its group has no result (`not`), or has one
//!    (`exists`). Each operation emits `Propagate` exactly for the parent tokens
//!    that begin to pass, and `Retract` with the recorded pass-through exactly for
//!    those that stay and no longer pass. The node lets no result but the oldest
//!    one of a group hold a parent token (`lemma_oldest_holds`).
//! 6. `HeldTokens` keeps one sequence in two sets: `push`, `remove`, `pop` and
//!    `take_over` do on the sequence what the rest of the model says
//!    (`lemma_held_*`).
//! 7. The limit on partial matches (`theorem_counted`): what the node adds to and
//!    takes from `ReteNetwork::listed_facts` is one for each parent token and each
//!    result in its memory. A parent token counts once, also after results have
//!    handed it over.
//!
//! Model / abstractions (the trusted base besides Verus, vstd and Z3):
//!
//! * `FxHashMap<K, V>` is modelled as `Map<K, V>`; `OrderedSet<K>` as a
//!   duplicate-free `Seq<K>` in insertion order (the refinement that `ordered_set`
//!   is expected to satisfy; not proved here). Hashing, capacity and map iteration
//!   order are not modelled.
//! * `sort_unstable_by_key` in `add_result` is modelled by its contract: some
//!   rearrangement of the open tokens in the order of descending rank
//!   (`newest_first`).
//! * `#[verifier::rlimit(..)]` only raises the solver budget.
//! * `TokenId` is `u64` and `NccGroupKey` an opaque `int`: only equality matters.
//!   `is_holder`, `released_by` and `releases` only read the memory, for the order of a
//!   retraction, and are not modelled.
//!   `next_rank` is a `u64` whose `+ 1` is proved not to overflow below the bound
//!   that `validate_consistency` checks. The `id` field and error strings are
//!   omitted.
//! * The test CEs behind the condition are a fixed predicate `pass` on parent
//!   tokens. In production, `group_passes` asks the host, whose answer can change
//!   with a global or a queried fact, and which can stop the drive because of an
//!   error. While it does not change, only the oldest result of a group holds
//!   parent tokens. So the `held` of a group here stands for the entry of its
//!   oldest result in `NccMemory::held`, and there is no other entry.
//! * Production finds the group of a token by its key only when the token enters. From
//!   then on, `NccParent::group` and `NccMemory::results` have the id of the group.
//!   The key of a token never changes, so the operations here take the key instead, and
//!   `groups` stands for both `NccMemory::groups` and the index `NccMemory::keys`. The
//!   checks of `validate_consistency` that these agree are not part of the model.
//! * What a removed result held is here the sequence that `remove_result` returns.
//!   In production it stays in `NccMemory::held` under that result, which stays in
//!   `NccGroup::results` and is listed in `NccMemory::gone`; `next_result` skips it.
//!   A result that held nothing leaves the group at once, as here. Where
//!   `remove_parent` takes a parent token out of that entry, `settle` skips it.
//! * A parent token that `bar` has taken out of its group, so that it has none, is an
//!   `open` one here. Its test CEs fail, and to offer a result to such a token changes
//!   nothing (`settle_offered`). At a reset, `ncc_left_activate` also bars a token whose
//!   test CEs fail before a condition that starts a rule, although their answer can
//!   change: the model does not cover that, as `pass` is fixed.
//! * `test_leading`, which evaluates test CEs for their effects only, is not modelled.
//! * Loops over `OrderedSet::insert` are modelled by `os_insert_all`.
//! * Signals stand for `pass_on` and `retract_token_cascade`, whose downstream
//!   effects are assumed not to touch the same node within one operation (true for
//!   an acyclic network). `right_activate` nevertheless asks again whether a token
//!   is open, as production does.
//!
//! Caller protocol (preconditions, enforced by `NetworkDrive`):
//! * `enter` and `add_result` get the group key of their token (`ncc_entry`,
//!   rete/ncc.rs): `key` is a function of the token here.
//! * A parent token enters once, and a result is added once. A token is never
//!   both, because only results come from the subnetwork's last node.
//! * `retract_fact` (rete/retract.rs) works in three steps, which `retract` models:
//!   withdraw all results that go, remove the parent tokens that go, and settle what
//!   the results held. `retract_token_cascade` removes the parent tokens first and then
//!   withdraws and settles one result after another, or if some of the results hold
//!   something, it takes each result and each parent token (`withdraw_entry`) in turn.
//!   That is a sequence of `retract` steps without results or without parent tokens,
//!   which `theorem_node_sequences` covers like any other.
//!
//! Known gaps: model fidelity is checked by review (each spec function cites its
//! production function and mirrors its branches), not mechanically. Nothing is proved
//! for test CEs whose answer changes, where a younger result can hold parent tokens
//! beside an older one; the property test
//! `results_hold_the_tokens_that_they_block_in_clips` (ncc.rs) covers this for the
//! memory. The order in which `retract` settles the releases of several results,
//! across nodes (`TransitionKey` and `PendingReleases`, rete/retract.rs), is an input
//! here. The bounded Kani harnesses in
//! crates/ferric-rules-core/src/ncc/kani_proofs.rs exercise the production code
//! itself.
use vstd::prelude::*;

verus! {

/// Models `TokenId` (crates/ferric-rules-core/src/token.rs:22).
pub type Tok = u64;

/// Models `NccGroupKey` (crates/ferric-rules-core/src/ncc.rs:62).
pub type Key = int;

/// `MAX_TOKEN_COUNTER` (crates/ferric-rules-core/src/snapshot.rs:51).
pub spec const MAX_TOKEN_COUNTER: int = 0x7fff_ffff_ffff_ffff;

/// Models `OrderedSet::insert` (ordered_set.rs).
pub open spec fn os_insert<K>(s: Seq<K>, k: K) -> Seq<K> {
    if s.contains(k) {
        s
    } else {
        s.push(k)
    }
}

/// Models `OrderedSet::remove` (ordered_set.rs).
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
        s.len() > 0 ==> os_insert(s, k).len() > 0 && os_insert(s, k)[0] == s[0],
        s.len() == 0 ==> os_insert(s, k) == seq![k],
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
        if s.len() == 0 {
            assert(r =~= seq![k]);
        }
    } else {
        assert(s.len() > 0);
    }
}

pub proof fn lemma_os_remove<K>(s: Seq<K>, k: K)
    requires
        s.no_duplicates(),
    ensures
        os_remove(s, k).no_duplicates(),
        forall|x: K| #[trigger] os_remove(s, k).contains(x) <==> (s.contains(x) && x != k),
        s.len() > 0 && s[0] != k ==> os_remove(s, k).len() > 0 && os_remove(s, k)[0] == s[0],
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
                } else {
                    assert(s[j + 1] == x);
                }
            }
            if s.contains(x) && x != k {
                let j = choose|j: int| 0 <= j < s.len() && s[j] == x;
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
    }
}

pub proof fn lemma_reverse<K>(s: Seq<K>)
    ensures
        s.reverse().len() == s.len(),
        forall|x: K| #[trigger] s.reverse().contains(x) <==> s.contains(x),
        s.no_duplicates() ==> s.reverse().no_duplicates(),
{
    let r = s.reverse();
    assert forall|x: K| #[trigger] r.contains(x) <==> s.contains(x) by {
        if r.contains(x) {
            let j = choose|j: int| 0 <= j < r.len() && r[j] == x;
            assert(s[s.len() - 1 - j] == x);
        }
        if s.contains(x) {
            let j = choose|j: int| 0 <= j < s.len() && s[j] == x;
            assert(r[s.len() - 1 - j] == x);
        }
    }
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------
/// Models `struct NccParent` (ncc.rs:144).
pub struct Parent {
    pub rank: u64,
    pub passed: Option<Tok>,
}

/// Models `struct NccGroup` (ncc.rs:235).
pub struct Group {
    /// Oldest first.
    pub results: Seq<Tok>,
    /// The first held first.
    pub held: Seq<Tok>,
    pub open: Seq<Tok>,
}

/// Models `struct NccMemory` (ncc.rs:267), without the `id` field.
pub struct NccMem {
    pub parents: Map<Tok, Parent>,
    pub groups: Map<Key, Group>,
    pub next_rank: u64,
}

pub open spec fn no_group() -> Group {
    Group { results: Seq::empty(), held: Seq::empty(), open: Seq::empty() }
}

/// Models `NccGroup::is_empty` (ncc.rs:244).
pub open spec fn group_is_empty(g: Group) -> bool {
    g.results.len() == 0 && g.held.len() == 0 && g.open.len() == 0
}

/// The group with a key: `entry(key).or_default()`.
pub open spec fn group(m: NccMem, k: Key) -> Group {
    if m.groups.contains_key(k) {
        m.groups[k]
    } else {
        no_group()
    }
}

/// A group after an operation on it, without `if group.is_empty() { remove }`.
pub open spec fn put(m: NccMem, k: Key, g: Group) -> NccMem {
    NccMem { groups: m.groups.insert(k, g), ..m }
}

/// The same with it.
pub open spec fn put_or_drop(m: NccMem, k: Key, g: Group) -> NccMem {
    if group_is_empty(g) {
        NccMem { groups: m.groups.remove(k), ..m }
    } else {
        put(m, k, g)
    }
}

pub open spec fn placed(g: Group, p: Tok) -> bool {
    g.held.contains(p) || g.open.contains(p)
}

/// The invariant, in a form that is easier to maintain than
/// `validate_consistency`. The `pending` parent tokens wait for their release.
pub open spec fn inv(m: NccMem, key: spec_fn(Tok) -> Key, pending: Set<Tok>) -> bool {
    &&& forall|k: Key| #[trigger] m.groups.contains_key(k) ==> !group_is_empty(m.groups[k])
    &&& forall|k: Key| {
        let g = #[trigger] group(m, k);
        &&& g.results.no_duplicates()
        &&& g.held.no_duplicates()
        &&& g.open.no_duplicates()
        &&& g.held.len() > 0 ==> g.results.len() > 0
    }
    &&& forall|k: Key, r: Tok| #[trigger] group(m, k).results.contains(r) ==> k == key(r)
    &&& forall|k: Key, p: Tok| #[trigger]
        group(m, k).held.contains(p) ==> k == key(p) && m.parents.contains_key(p)
            && !pending.contains(p) && !group(m, k).open.contains(p)
    &&& forall|k: Key, p: Tok| #[trigger]
        group(m, k).open.contains(p) ==> k == key(p) && m.parents.contains_key(p)
            && !pending.contains(p)
    &&& forall|p: Tok| #[trigger]
        m.parents.contains_key(p) ==> m.parents[p].rank < m.next_rank && (pending.contains(p)
            || placed(group(m, key(p)), p))
    &&& forall|p: Tok, q: Tok|
        #![trigger m.parents[p], m.parents[q]]
        m.parents.contains_key(p) && m.parents.contains_key(q) && p != q ==> m.parents[p].rank
            != m.parents[q].rank
    &&& forall|p: Tok| #[trigger] pending.contains(p) ==> m.parents.contains_key(p)
}

/// The parent tokens that `validate_consistency` counts in `placed`.
pub open spec fn placed_parents(m: NccMem) -> Set<Tok> {
    m.parents.dom().filter(
        |p: Tok| exists|k: Key| #[trigger] m.groups.contains_key(k) && placed(m.groups[k], p),
    )
}

/// Models `NccMemory::validate_consistency` (ncc.rs:548); one conjunct per check.
/// The checks of `gone`, which is empty between two operations, of barred tokens, and
/// of the ids and the index of the groups have none, as these are not part of the
/// model.
pub open spec fn validate_consistency(m: NccMem) -> bool {
    &&& m.next_rank <= MAX_TOKEN_COUNTER
    &&& forall|p: Tok| #[trigger] m.parents.contains_key(p) ==> m.parents[p].rank < m.next_rank
    // `ranks.insert(parent.rank)`
    &&& forall|p: Tok, q: Tok|
        #![trigger m.parents[p], m.parents[q]]
        m.parents.contains_key(p) && m.parents.contains_key(q) && p != q ==> m.parents[p].rank
            != m.parents[q].rank
    &&& forall|k: Key| #[trigger]
        m.groups.contains_key(k) ==> !group_is_empty(m.groups[k]) && (m.groups[k].held.len() == 0
            || m.groups[k].results.len() > 0)
    // `results.insert(*result)`
    &&& forall|k: Key, l: Key, r: Tok|
        m.groups.contains_key(k) && m.groups.contains_key(l) && #[trigger] m.groups[k].results.contains(
            r,
        ) && #[trigger] m.groups[l].results.contains(r) ==> k == l
    // `self.parents.contains_key(parent) && placed.insert(*parent)`, for held and
    // then for open ones
    &&& forall|k: Key, p: Tok|
        m.groups.contains_key(k) && #[trigger] m.groups[k].held.contains(p)
            ==> m.parents.contains_key(p) && !m.groups[k].open.contains(p)
    &&& forall|k: Key, p: Tok|
        m.groups.contains_key(k) && #[trigger] m.groups[k].open.contains(p)
            ==> m.parents.contains_key(p)
    &&& forall|k: Key, l: Key, p: Tok|
        m.groups.contains_key(k) && m.groups.contains_key(l) && #[trigger] placed(m.groups[k], p)
            && #[trigger] placed(m.groups[l], p) ==> k == l
    // `placed.len() == self.parents.len()`
    &&& placed_parents(m).len() == m.parents.dom().len()
}

pub proof fn lemma_inv_implies_validate(m: NccMem, key: spec_fn(Tok) -> Key)
    requires
        inv(m, key, Set::empty()),
        m.next_rank <= MAX_TOKEN_COUNTER,
    ensures
        validate_consistency(m),
{
    assert forall|k: Key| #[trigger] m.groups.contains_key(k) implies group(m, k) == m.groups[k] by {}
    assert forall|k: Key| #[trigger] m.groups.contains_key(k) implies !group_is_empty(m.groups[k])
        && (m.groups[k].held.len() == 0 || m.groups[k].results.len() > 0) by {
        let g = group(m, k);
    }
    assert forall|k: Key, l: Key, r: Tok|
        m.groups.contains_key(k) && m.groups.contains_key(l) && #[trigger] m.groups[k].results.contains(
            r,
        ) && #[trigger] m.groups[l].results.contains(r) implies k == l by {
        assert(group(m, k).results.contains(r) && group(m, l).results.contains(r));
    }
    assert forall|k: Key, p: Tok|
        m.groups.contains_key(k) && #[trigger] m.groups[k].held.contains(p) implies m.parents.contains_key(
        p,
    ) && !m.groups[k].open.contains(p) by {
        assert(group(m, k).held.contains(p));
    }
    assert forall|k: Key, p: Tok|
        m.groups.contains_key(k) && #[trigger] m.groups[k].open.contains(p) implies m.parents.contains_key(
        p,
    ) by {
        assert(group(m, k).open.contains(p));
    }
    assert forall|k: Key, l: Key, p: Tok|
        m.groups.contains_key(k) && m.groups.contains_key(l) && #[trigger] placed(m.groups[k], p)
            && #[trigger] placed(m.groups[l], p) implies k == l by {
        assert(placed(group(m, k), p) && placed(group(m, l), p));
        assert(k == key(p));
        assert(l == key(p));
    }
    assert(placed_parents(m) =~= m.parents.dom()) by {
        assert forall|p: Tok| #[trigger] m.parents.contains_key(p) implies placed_parents(m).contains(
            p,
        ) by {
            assert(placed(group(m, key(p)), p));
            assert(m.groups.contains_key(key(p)));
        }
    }
}

/// How `put` and `put_or_drop` change what `group` sees.
pub proof fn lemma_put(m: NccMem, k: Key, g: Group)
    ensures
        forall|l: Key| #[trigger] group(put(m, k, g), l) == (if l == k { g } else { group(m, l) }),
        forall|l: Key| #[trigger]
            group(put_or_drop(m, k, g), l).results == (if l == k { g } else { group(m, l) }).results,
        forall|l: Key| #[trigger]
            group(put_or_drop(m, k, g), l).held == (if l == k { g } else { group(m, l) }).held,
        forall|l: Key| #[trigger]
            group(put_or_drop(m, k, g), l).open == (if l == k { g } else { group(m, l) }).open,
{
    if group_is_empty(g) {
        assert(g.results =~= Seq::<Tok>::empty());
        assert(g.held =~= Seq::<Tok>::empty());
        assert(g.open =~= Seq::<Tok>::empty());
        assert(g == no_group());
    }
}

// ---------------------------------------------------------------------------
// Operations
// ---------------------------------------------------------------------------
/// Models `NccMemory::new` (ncc.rs:286).
pub open spec fn new_mem() -> NccMem {
    NccMem { parents: Map::empty(), groups: Map::empty(), next_rank: 0 }
}

/// Models `NccMemory::clear` (ncc.rs:523).
pub open spec fn clear(m: NccMem) -> NccMem {
    NccMem { parents: Map::empty(), groups: Map::empty(), next_rank: 0 }
}

/// The oldest result of a group (`next_result`).
pub open spec fn oldest(g: Group) -> Option<Tok> {
    if g.results.len() > 0 {
        Some(g.results[0])
    } else {
        None
    }
}

/// Models `NccMemory::enter` (ncc.rs:339): the memory and the oldest result.
pub open spec fn enter(m: NccMem, k: Key, p: Tok) -> (NccMem, Option<Tok>) {
    let m1 = NccMem {
        parents: m.parents.insert(p, Parent { rank: m.next_rank, passed: None }),
        next_rank: (m.next_rank + 1) as u64,
        ..m
    };
    let g = group(m, k);
    (put(m1, k, Group { open: os_insert(g.open, p), ..g }), oldest(g))
}

/// Models `NccMemory::add_result` (ncc.rs:367); [`newest_first`] is what it returns.
pub open spec fn add_result(m: NccMem, k: Key, r: Tok) -> NccMem {
    let g = group(m, k);
    put(m, k, Group { results: os_insert(g.results, r), ..g })
}

/// Whether `offered` is what `add_result` returns: the open tokens of the group,
/// sorted by descending rank.
pub open spec fn newest_first(m: NccMem, k: Key, offered: Seq<Tok>) -> bool {
    &&& offered.no_duplicates()
    &&& forall|p: Tok| #[trigger] offered.contains(p) <==> group(m, k).open.contains(p)
    &&& forall|i: int, j: int|
        0 <= i < j < offered.len() ==> m.parents[#[trigger] offered[i]].rank
            > m.parents[#[trigger] offered[j]].rank
}

/// Models `NccMemory::is_open` (ncc.rs:381).
pub open spec fn is_open(m: NccMem, k: Key, p: Tok) -> bool {
    m.groups.contains_key(k) && m.groups[k].open.contains(p)
}

/// Models `NccMemory::hold` (ncc.rs:387) by the oldest result of the group.
pub open spec fn hold(m: NccMem, k: Key, p: Tok) -> NccMem {
    if m.groups.contains_key(k) && m.groups[k].results.len() > 0 && m.groups[k].open.contains(p) {
        let g = m.groups[k];
        put(m, k, Group { open: os_remove(g.open, p), held: os_insert(g.held, p), ..g })
    } else {
        m
    }
}

/// Models `NccMemory::remove_result` (ncc.rs:414): the memory, and the parent tokens
/// that `release_next` has to settle, in this order.
pub open spec fn remove_result(m: NccMem, k: Key, r: Tok) -> (NccMem, Seq<Tok>) {
    if m.groups.contains_key(k) {
        let g = m.groups[k];
        let results = os_remove(g.results, r);
        if g.results.len() > 0 && g.results[0] == r {
            (put_or_drop(m, k, Group { results, held: Seq::empty(), ..g }), g.held.reverse())
        } else {
            (put_or_drop(m, k, Group { results, ..g }), Seq::empty())
        }
    } else {
        (m, Seq::empty())
    }
}

/// Settles one parent token that a removed result held. Without another result,
/// that is a call of `NccMemory::release_next` (ncc.rs:436), which opens the token
/// that was held last; with one, see [`hand_over`].
pub open spec fn release(m: NccMem, k: Key, p: Tok) -> (NccMem, bool) {
    let g = group(m, k);
    if g.results.len() > 0 {
        (put(m, k, Group { held: os_insert(g.held, p), ..g }), true)
    } else {
        (put(m, k, Group { open: os_insert(g.open, p), ..g }), false)
    }
}

/// Models `NccMemory::release_next` (ncc.rs:436) if the group has another result: that
/// one holds all parent tokens of the removed one, the last one held first.
pub open spec fn hand_over(m: NccMem, k: Key, released: Seq<Tok>) -> NccMem {
    if released.len() == 0 {
        m
    } else {
        let g = group(m, k);
        put(m, k, Group { held: g.held + released, ..g })
    }
}

/// Models `NccMemory::set_passed` (ncc.rs:485).
pub open spec fn set_passed(m: NccMem, p: Tok, passed: Tok) -> NccMem {
    if m.parents.contains_key(p) {
        let parent = Parent { passed: Some(passed), ..m.parents[p] };
        NccMem { parents: m.parents.insert(p, parent), ..m }
    } else {
        m
    }
}

/// Models `NccMemory::passed` (ncc.rs:493).
pub open spec fn passed(m: NccMem, p: Tok) -> Option<Tok> {
    if m.parents.contains_key(p) {
        m.parents[p].passed
    } else {
        None
    }
}

/// Models `NccMemory::take_passed` (ncc.rs:498), whose result is [`passed`].
pub open spec fn take_passed(m: NccMem, p: Tok) -> NccMem {
    if m.parents.contains_key(p) {
        NccMem {
            parents: m.parents.insert(p, Parent { passed: None, ..m.parents[p] }),
            ..m
        }
    } else {
        m
    }
}

/// Models `NccMemory::remove_parent` (ncc.rs:503).
pub open spec fn remove_parent(m: NccMem, k: Key, p: Tok) -> NccMem {
    if !m.parents.contains_key(p) {
        m
    } else {
        let m1 = NccMem { parents: m.parents.remove(p), ..m };
        if m1.groups.contains_key(k) {
            let g = m1.groups[k];
            put_or_drop(m1, k, Group { held: os_remove(g.held, p), open: os_remove(g.open, p), ..g })
        } else {
            m1
        }
    }
}

// ---------------------------------------------------------------------------
// The memory keeps its invariant
// ---------------------------------------------------------------------------
/// Nothing that `inv` says about tokens of another group changes.
pub proof fn lemma_new(m: NccMem, key: spec_fn(Tok) -> Key)
    ensures
        inv(new_mem(), key, Set::empty()),
        clear(m) == new_mem(),
        validate_consistency(new_mem()),
{
    lemma_inv_implies_validate(new_mem(), key);
}

pub proof fn lemma_enter(m: NccMem, key: spec_fn(Tok) -> Key, pending: Set<Tok>, p: Tok)
    requires
        inv(m, key, pending),
        !m.parents.contains_key(p),
        m.next_rank < MAX_TOKEN_COUNTER,
    ensures
        inv(enter(m, key(p), p).0, key, pending),
        enter(m, key(p), p).0.next_rank == m.next_rank + 1,
        is_open(enter(m, key(p), p).0, key(p), p),
{
    let k = key(p);
    let g = group(m, k);
    let m2 = enter(m, k, p).0;
    let g2 = Group { open: os_insert(g.open, p), ..g };
    let m1 = NccMem {
        parents: m.parents.insert(p, Parent { rank: m.next_rank, passed: None }),
        next_rank: (m.next_rank + 1) as u64,
        ..m
    };
    lemma_put(m1, k, g2);
    lemma_os_insert(g.open, p);
    assert(!pending.contains(p));
    assert(!g.held.contains(p));
    assert forall|l: Key| #[trigger] group(m2, l) == (if l == k { g2 } else { group(m, l) }) by {
        assert(group(m1, l) == group(m, l));
    }
    assert(g2.open.contains(p));
    assert forall|l: Key| #[trigger] m2.groups.contains_key(l) implies !group_is_empty(m2.groups[l]) by {
        if l != k {
            assert(m.groups.contains_key(l));
        }
    }
    assert forall|q: Tok| #[trigger] m2.parents.contains_key(q) implies m2.parents[q].rank < m2.next_rank
        && (pending.contains(q) || placed(group(m2, key(q)), q)) by {
        if q != p {
            assert(m.parents.contains_key(q));
            assert(pending.contains(q) || placed(group(m, key(q)), q));
        }
    }
}

pub proof fn lemma_add_result(m: NccMem, key: spec_fn(Tok) -> Key, pending: Set<Tok>, r: Tok)
    requires
        inv(m, key, pending),
    ensures
        ({
            let m2 = add_result(m, key(r), r);
            &&& inv(m2, key, pending)
            &&& m2.parents == m.parents && m2.next_rank == m.next_rank
            &&& group(m2, key(r)).results.contains(r)
            &&& group(m2, key(r)).results.len() > 0
            &&& forall|l: Key|
                (#[trigger] group(m2, l)).held == group(m, l).held && group(m2, l).open == group(
                    m,
                    l,
                ).open
            &&& forall|l: Key| l != key(r) ==> #[trigger] group(m2, l) == group(m, l)
            &&& forall|l: Key, s: Tok| #[trigger]
                group(m2, l).results.contains(s) <==> (group(m, l).results.contains(s) || (l == key(
                    r,
                ) && s == r))
        }),
{
    let k = key(r);
    let g = group(m, k);
    let g2 = Group { results: os_insert(g.results, r), ..g };
    let m2 = add_result(m, k, r);
    lemma_put(m, k, g2);
    lemma_os_insert(g.results, r);
    assert(g2.results.contains(r));
    assert(g2.results.len() > 0);
    assert forall|l: Key| #[trigger] m2.groups.contains_key(l) implies !group_is_empty(m2.groups[l]) by {
        if l != k {
            assert(m.groups.contains_key(l));
        }
    }
    assert forall|q: Tok| #[trigger] m2.parents.contains_key(q) implies m2.parents[q].rank < m2.next_rank
        && (pending.contains(q) || placed(group(m2, key(q)), q)) by {
        assert(m.parents.contains_key(q));
        assert(pending.contains(q) || placed(group(m, key(q)), q));
    }
}

pub proof fn lemma_hold(m: NccMem, key: spec_fn(Tok) -> Key, pending: Set<Tok>, p: Tok)
    requires
        inv(m, key, pending),
    ensures
        ({
            let m2 = hold(m, key(p), p);
            &&& inv(m2, key, pending)
            &&& m2.parents == m.parents && m2.next_rank == m.next_rank
            &&& forall|l: Key| (#[trigger] group(m2, l)).results == group(m, l).results
            // Only a token whose group has a result is held.
            &&& is_open(m, key(p), p) && group(m, key(p)).results.len() > 0 ==> group(
                m2,
                key(p),
            ).held == group(m, key(p)).held.push(p) && !is_open(m2, key(p), p)
            &&& is_open(m, key(p), p) && group(m, key(p)).results.len() == 0 ==> m2 == m
            &&& forall|l: Key, q: Tok| q != p ==> (#[trigger] group(m2, l).held.contains(q) <==> group(
                m,
                l,
            ).held.contains(q))
            &&& forall|l: Key, q: Tok| q != p ==> (#[trigger] group(m2, l).open.contains(q) <==> group(
                m,
                l,
            ).open.contains(q))
        }),
{
    let k = key(p);
    let g = group(m, k);
    let m2 = hold(m, k, p);
    if m.groups.contains_key(k) && g.results.len() > 0 && g.open.contains(p) {
        let g2 = Group { open: os_remove(g.open, p), held: os_insert(g.held, p), ..g };
        lemma_put(m, k, g2);
        lemma_os_remove(g.open, p);
        lemma_os_insert(g.held, p);
        assert(!g.held.contains(p));
        assert(g2.held.contains(p) && !g2.open.contains(p));
        assert forall|l: Key| #[trigger] m2.groups.contains_key(l) implies !group_is_empty(
            m2.groups[l],
        ) by {
            if l != k {
                assert(m.groups.contains_key(l));
            }
        }
        assert forall|q: Tok| #[trigger] m2.parents.contains_key(q) implies m2.parents[q].rank
            < m2.next_rank && (pending.contains(q) || placed(group(m2, key(q)), q)) by {
            assert(m.parents.contains_key(q));
            assert(pending.contains(q) || placed(group(m, key(q)), q));
        }
    }
}

/// Removing a result releases all parent tokens of its group, the last one held
/// first, if it is the oldest one, and none otherwise.
pub proof fn lemma_remove_result(m: NccMem, key: spec_fn(Tok) -> Key, pending: Set<Tok>, r: Tok)
    requires
        inv(m, key, pending),
    ensures
        ({
            let (m2, released) = remove_result(m, key(r), r);
            &&& inv(m2, key, pending.union(released.to_set()))
            &&& m2.parents == m.parents && m2.next_rank == m.next_rank
            &&& released == (if group(m, key(r)).results.len() > 0 && group(m, key(r)).results[0]
                == r {
                group(m, key(r)).held.reverse()
            } else {
                Seq::empty()
            })
            &&& released.no_duplicates()
            &&& forall|p: Tok| #[trigger]
                released.contains(p) ==> key(p) == key(r) && !pending.contains(p) && m.parents.contains_key(
                    p,
                ) && group(m, key(p)).held.contains(p)
            &&& forall|l: Key, q: Tok| #[trigger]
                group(m2, l).held.contains(q) <==> (group(m, l).held.contains(q) && !released.contains(q))
            &&& forall|l: Key| (#[trigger] group(m2, l)).open == group(m, l).open
            &&& forall|l: Key, s: Tok| #[trigger]
                group(m2, l).results.contains(s) <==> (group(m, l).results.contains(s) && s != r)
        }),
{
    let k = key(r);
    let g = group(m, k);
    let (m2, released) = remove_result(m, k, r);
    let after = pending.union(released.to_set());
    lemma_reverse(g.held);
    lemma_os_remove(g.results, r);
    let holds = g.results.len() > 0 && g.results[0] == r;
    let results = os_remove(g.results, r);
    let g2 = if holds {
        Group { results, held: Seq::empty(), ..g }
    } else {
        Group { results, ..g }
    };
    lemma_put(m, k, g2);
    if !m.groups.contains_key(k) {
        assert(!g.results.contains(r));
        assert(released =~= Seq::<Tok>::empty());
        assert(released.to_set() =~= Set::<Tok>::empty());
        assert(after =~= pending);
        assert(m2 == m);
        assert forall|l: Key, s: Tok| #[trigger] group(m2, l).results.contains(s) implies s != r by {
            if s == r {
                assert(l == k);
            }
        }
    } else {
        assert forall|l: Key, s: Tok| #[trigger]
            group(m2, l).results.contains(s) <==> (group(m, l).results.contains(s) && s != r) by {
            if l != k && s == r {
                assert(!group(m, l).results.contains(r));
            }
        }
        if !holds {
            assert(released.to_set() =~= Set::<Tok>::empty());
            assert(after =~= pending);
            if g.held.len() > 0 {
                assert(g.results[0] != r);
            }
        } else {
            assert forall|q: Tok| #[trigger] released.contains(q) implies key(q) == k && !pending.contains(
                q,
            ) && m.parents.contains_key(q) by {
                assert(group(m, k).held.contains(q));
            }
        }
        assert forall|l: Key| #[trigger] m2.groups.contains_key(l) implies !group_is_empty(
            m2.groups[l],
        ) by {
            if l != k {
                assert(m.groups.contains_key(l));
            }
        }
        assert forall|l: Key, q: Tok| #[trigger]
            group(m2, l).held.contains(q) <==> (group(m, l).held.contains(q) && !released.contains(q)) by {
            if l != k && released.contains(q) && group(m, l).held.contains(q) {
                assert(l == key(q));
            }
        }
        assert forall|l: Key, q: Tok| #[trigger] group(m2, l).held.contains(q) implies l == key(q)
            && m2.parents.contains_key(q) && !after.contains(q) && !group(m2, l).open.contains(q) by {
            assert(group(m, l).held.contains(q));
        }
        assert forall|l: Key, q: Tok| #[trigger] group(m2, l).open.contains(q) implies l == key(q)
            && m2.parents.contains_key(q) && !after.contains(q) by {
            assert(group(m, l).open.contains(q));
            if released.contains(q) {
                assert(group(m, k).held.contains(q));
                assert(l == k);
            }
        }
        assert forall|q: Tok| #[trigger] m2.parents.contains_key(q) implies m2.parents[q].rank
            < m2.next_rank && (after.contains(q) || placed(group(m2, key(q)), q)) by {
            assert(m.parents.contains_key(q));
            assert(pending.contains(q) || placed(group(m, key(q)), q));
            if !pending.contains(q) && group(m, key(q)).held.contains(q) {
                assert(group(m2, key(q)).held.contains(q) || released.contains(q));
            }
        }
        assert forall|l: Key| {
            let h = #[trigger] group(m2, l);
            &&& h.results.no_duplicates()
            &&& h.held.no_duplicates()
            &&& h.open.no_duplicates()
            &&& h.held.len() > 0 ==> h.results.len() > 0
        } by {
            let old = group(m, l);
        }
    }
}

pub proof fn lemma_release(m: NccMem, key: spec_fn(Tok) -> Key, pending: Set<Tok>, p: Tok)
    requires
        inv(m, key, pending),
        pending.contains(p),
    ensures
        ({
            let (m2, held) = release(m, key(p), p);
            &&& inv(m2, key, pending.remove(p))
            &&& m2.parents == m.parents && m2.next_rank == m.next_rank
            &&& held == (group(m, key(p)).results.len() > 0)
            &&& forall|l: Key| (#[trigger] group(m2, l)).results == group(m, l).results
            &&& held ==> group(m2, key(p)).held == group(m, key(p)).held.push(p)
            &&& forall|l: Key, q: Tok| #[trigger]
                group(m2, l).held.contains(q) <==> (group(m, l).held.contains(q) || (held && l == key(
                    p,
                ) && q == p))
            &&& forall|l: Key, q: Tok| #[trigger]
                group(m2, l).open.contains(q) <==> (group(m, l).open.contains(q) || (!held && l
                    == key(p) && q == p))
        }),
{
    let k = key(p);
    let g = group(m, k);
    let (m2, held) = release(m, k, p);
    let after = pending.remove(p);
    let g2 = if held {
        Group { held: os_insert(g.held, p), ..g }
    } else {
        Group { open: os_insert(g.open, p), ..g }
    };
    assert(!g.held.contains(p) && !g.open.contains(p));
    lemma_put(m, k, g2);
    lemma_os_insert(g.held, p);
    lemma_os_insert(g.open, p);
    assert(g2.held.contains(p) || g2.open.contains(p));
    assert forall|l: Key| #[trigger] m2.groups.contains_key(l) implies !group_is_empty(m2.groups[l]) by {
        if l != k {
            assert(m.groups.contains_key(l));
        }
    }
    assert forall|l: Key, q: Tok| #[trigger] group(m2, l).held.contains(q) implies l == key(q)
        && m2.parents.contains_key(q) && !after.contains(q) && !group(m2, l).open.contains(q) by {
        if q != p {
            assert(group(m, l).held.contains(q));
        }
    }
    assert forall|l: Key, q: Tok| #[trigger] group(m2, l).open.contains(q) implies l == key(q)
        && m2.parents.contains_key(q) && !after.contains(q) by {
        if q != p {
            assert(group(m, l).open.contains(q));
        }
    }
    assert forall|q: Tok| #[trigger] m2.parents.contains_key(q) implies m2.parents[q].rank < m2.next_rank
        && (after.contains(q) || placed(group(m2, key(q)), q)) by {
        assert(m.parents.contains_key(q));
        assert(pending.contains(q) || placed(group(m, key(q)), q));
    }
}

/// `set_passed` and `take_passed` change nothing but the pass-through.
pub proof fn lemma_passed(m: NccMem, key: spec_fn(Tok) -> Key, pending: Set<Tok>, p: Tok, pt: Tok)
    requires
        inv(m, key, pending),
        m.parents.contains_key(p),
    ensures
        inv(set_passed(m, p, pt), key, pending),
        inv(take_passed(m, p), key, pending),
        passed(set_passed(m, p, pt), p) == Some(pt),
        passed(take_passed(m, p), p) == None::<Tok>,
        forall|q: Tok| q != p ==> #[trigger] passed(set_passed(m, p, pt), q) == passed(m, q),
        forall|q: Tok| q != p ==> #[trigger] passed(take_passed(m, p), q) == passed(m, q),
        set_passed(m, p, pt).parents.dom() == m.parents.dom(),
        take_passed(m, p).parents.dom() == m.parents.dom(),
        forall|l: Key| #[trigger] group(set_passed(m, p, pt), l) == group(m, l),
        forall|l: Key| #[trigger] group(take_passed(m, p), l) == group(m, l),
        set_passed(m, p, pt).next_rank == m.next_rank,
        take_passed(m, p).next_rank == m.next_rank,
{
    assert(set_passed(m, p, pt).parents.dom() =~= m.parents.dom());
    assert(take_passed(m, p).parents.dom() =~= m.parents.dom());
    lemma_same_places(m, set_passed(m, p, pt), key, pending);
    lemma_same_places(m, take_passed(m, p), key, pending);
}

pub proof fn lemma_same_places(
    m: NccMem,
    m2: NccMem,
    key: spec_fn(Tok) -> Key,
    pending: Set<Tok>,
)
    requires
        inv(m, key, pending),
        m2.groups == m.groups,
        m2.next_rank == m.next_rank,
        m2.parents.dom() == m.parents.dom(),
        forall|p: Tok| #[trigger] m2.parents.contains_key(p) ==> m2.parents[p].rank == m.parents[p].rank,
    ensures
        inv(m2, key, pending),
{
    assert forall|l: Key| #[trigger] group(m2, l) == group(m, l) by {}
    assert forall|q: Tok| #[trigger] m2.parents.contains_key(q) implies m2.parents[q].rank < m2.next_rank
        && (pending.contains(q) || placed(group(m2, key(q)), q)) by {
        assert(m.parents.contains_key(q));
        assert(pending.contains(q) || placed(group(m, key(q)), q));
    }
}

/// `remove_parent` removes every trace of a token, pending or not, and nothing else.
pub proof fn lemma_remove_parent(m: NccMem, key: spec_fn(Tok) -> Key, pending: Set<Tok>, p: Tok)
    requires
        inv(m, key, pending),
    ensures
        ({
            let m2 = remove_parent(m, key(p), p);
            &&& inv(m2, key, pending.remove(p))
            &&& m2.next_rank == m.next_rank
            &&& m2.parents == m.parents.remove(p)
            &&& forall|l: Key| (#[trigger] group(m2, l)).results == group(m, l).results
            &&& forall|l: Key, q: Tok| #[trigger]
                group(m2, l).held.contains(q) <==> (group(m, l).held.contains(q) && q != p)
            &&& forall|l: Key, q: Tok| #[trigger]
                group(m2, l).open.contains(q) <==> (group(m, l).open.contains(q) && q != p)
        }),
{
    let k = key(p);
    let m2 = remove_parent(m, k, p);
    let after = pending.remove(p);
    if !m.parents.contains_key(p) {
        assert(m.parents.remove(p) =~= m.parents);
        assert(after =~= pending);
        assert forall|l: Key, q: Tok| #[trigger] group(m2, l).held.contains(q) implies q != p by {}
        assert forall|l: Key, q: Tok| #[trigger] group(m2, l).open.contains(q) implies q != p by {}
        return ;
    }
    let m1 = NccMem { parents: m.parents.remove(p), ..m };
    let g = group(m, k);
    let g2 = Group { held: os_remove(g.held, p), open: os_remove(g.open, p), ..g };
    assert forall|l: Key| #[trigger] group(m1, l) == group(m, l) by {}
    lemma_put(m1, k, g2);
    lemma_os_remove(g.held, p);
    lemma_os_remove(g.open, p);
    if !m.groups.contains_key(k) {
        assert(g2.held =~= g.held && g2.open =~= g.open);
    }
    assert forall|l: Key| #[trigger] m2.groups.contains_key(l) implies !group_is_empty(m2.groups[l]) by {
        if l != k {
            assert(m.groups.contains_key(l));
        }
    }
    assert forall|l: Key, q: Tok| #[trigger]
        group(m2, l).held.contains(q) <==> (group(m, l).held.contains(q) && q != p) by {
        if l != k && q == p {
            assert(!group(m, l).held.contains(p));
        }
    }
    assert forall|l: Key, q: Tok| #[trigger]
        group(m2, l).open.contains(q) <==> (group(m, l).open.contains(q) && q != p) by {
        if l != k && q == p {
            assert(!group(m, l).open.contains(p));
        }
    }
    assert forall|l: Key| {
        let h = #[trigger] group(m2, l);
        &&& h.results.no_duplicates()
        &&& h.held.no_duplicates()
        &&& h.open.no_duplicates()
        &&& h.held.len() > 0 ==> h.results.len() > 0
    } by {
        let old = group(m, l);
        if l == k && group(m2, l).held.len() > 0 {
            assert(group(m2, l).held.contains(group(m2, l).held[0]));
            assert(old.held.contains(group(m2, l).held[0]));
        }
    }
    assert forall|q: Tok| #[trigger] m2.parents.contains_key(q) implies m2.parents[q].rank < m2.next_rank
        && (after.contains(q) || placed(group(m2, key(q)), q)) by {
        assert(m.parents.contains_key(q));
        assert(pending.contains(q) || placed(group(m, key(q)), q));
    }
}

// ---------------------------------------------------------------------------
// The parent tokens that one result holds
// ---------------------------------------------------------------------------
/// Models `struct HeldTokens` (ncc.rs:160).
pub struct Held {
    pub earlier: Seq<Tok>,
    pub later: Seq<Tok>,
}

/// Models `HeldTokens::iter` (ncc.rs:175): the sequence that the rest of this file
/// has for them, the first held first.
pub open spec fn held_seq(h: Held) -> Seq<Tok> {
    h.earlier.reverse() + h.later
}

/// A loop that inserts each of `t`.
pub open spec fn os_insert_all<K>(s: Seq<K>, t: Seq<K>) -> Seq<K>
    decreases t.len(),
{
    if t.len() == 0 {
        s
    } else {
        os_insert(os_insert_all(s, t.drop_last()), t.last())
    }
}

/// Models `HeldTokens::push` (ncc.rs:183).
pub open spec fn held_push(h: Held, p: Tok) -> Held {
    Held { later: os_insert(h.later, p), ..h }
}

/// Models `HeldTokens::remove` (ncc.rs:187).
pub open spec fn held_remove(h: Held, p: Tok) -> Held {
    if h.later.contains(p) {
        Held { later: os_remove(h.later, p), ..h }
    } else {
        Held { earlier: os_remove(h.earlier, p), ..h }
    }
}

/// The token that `HeldTokens::pop` (ncc.rs:192) removes: `iter().next_back()`.
pub open spec fn held_last(h: Held) -> Tok {
    if h.later.len() > 0 {
        h.later.last()
    } else {
        h.earlier[0]
    }
}

/// Models `HeldTokens::take_over` (ncc.rs:200).
pub open spec fn take_over(h: Held, other: Held) -> Held {
    if h.earlier.len() + h.later.len() < other.earlier.len() + other.later.len() {
        Held {
            earlier: os_insert_all(other.later, held_seq(h).reverse()),
            later: other.earlier,
        }
    } else {
        Held { later: os_insert_all(h.later, held_seq(other).reverse()), ..h }
    }
}

pub proof fn lemma_concat<K>(s: Seq<K>, t: Seq<K>)
    ensures
        forall|x: K| #[trigger] (s + t).contains(x) <==> s.contains(x) || t.contains(x),
{
    assert forall|x: K| #[trigger] (s + t).contains(x) <==> s.contains(x) || t.contains(x) by {
        if s.contains(x) {
            let i = choose|i: int| 0 <= i < s.len() && s[i] == x;
            assert((s + t)[i] == x);
        }
        if t.contains(x) {
            let i = choose|i: int| 0 <= i < t.len() && t[i] == x;
            assert((s + t)[s.len() + i] == x);
        }
        if (s + t).contains(x) {
            let i = choose|i: int| 0 <= i < (s + t).len() && (s + t)[i] == x;
            if i < s.len() {
                assert(s[i] == x);
            } else {
                assert(t[i - s.len()] == x);
            }
        }
    }
}

pub proof fn lemma_os_insert_all<K>(s: Seq<K>, t: Seq<K>)
    requires
        t.no_duplicates(),
        forall|x: K| #[trigger] t.contains(x) ==> !s.contains(x),
    ensures
        os_insert_all(s, t) == s + t,
    decreases t.len(),
{
    if t.len() == 0 {
        assert(s + t =~= s);
    } else {
        let front = t.drop_last();
        let x = t.last();
        assert forall|y: K| #[trigger] front.contains(y) implies t.contains(y) && y != x by {
            let i = choose|i: int| 0 <= i < front.len() && front[i] == y;
            assert(t[i] == y);
        }
        lemma_os_insert_all(s, front);
        lemma_concat(s, front);
        assert(t.contains(x));
        assert(!(s + front).contains(x));
        assert((s + front).push(x) =~= s + t);
    }
}

/// `push` appends a token that is not held yet.
pub proof fn lemma_held_push(h: Held, p: Tok)
    requires
        !held_seq(h).contains(p),
    ensures
        held_seq(held_push(h, p)) == held_seq(h).push(p),
{
    lemma_concat(h.earlier.reverse(), h.later);
    assert(held_seq(held_push(h, p)) =~= held_seq(h).push(p));
}

/// `remove` takes a token out of the sequence.
pub proof fn lemma_held_remove(h: Held, p: Tok)
    requires
        held_seq(h).no_duplicates(),
    ensures
        held_seq(held_remove(h, p)) == os_remove(held_seq(h), p),
{
    let s = held_seq(h);
    let a = h.earlier.reverse();
    lemma_concat(a, h.later);
    lemma_reverse(h.earlier);
    if h.later.contains(p) {
        let i = h.later.index_of(p);
        assert(s[a.len() + i] == p);
        assert(s.index_of(p) == a.len() + i);
        assert(held_seq(held_remove(h, p)) =~= s.remove(a.len() + i));
    } else if h.earlier.contains(p) {
        let i = h.earlier.index_of(p);
        let j = h.earlier.len() - 1 - i;
        assert(a[j] == p);
        assert(s[j] == p);
        assert(s.index_of(p) == j);
        assert(h.earlier.remove(i).reverse() =~= a.remove(j));
        assert(held_seq(held_remove(h, p)) =~= s.remove(j));
    } else {
        assert(!s.contains(p));
    }
}

/// `pop` removes the last token.
pub proof fn lemma_held_pop(h: Held)
    requires
        held_seq(h).len() > 0,
        held_seq(h).no_duplicates(),
    ensures
        held_last(h) == held_seq(h).last(),
        held_seq(held_remove(h, held_last(h))) == held_seq(h).drop_last(),
{
    let s = held_seq(h);
    let last = held_last(h);
    assert(s.last() == last);
    lemma_held_remove(h, last);
    assert(s.contains(last));
    assert(s.index_of(last) == s.len() - 1);
    assert(s.remove(s.len() - 1) =~= s.drop_last());
}

/// `take_over` pushes all tokens of the other sequence, the last one first, as
/// [`hand_over`] says.
pub proof fn lemma_held_take_over(h: Held, other: Held)
    requires
        held_seq(h).no_duplicates(),
        held_seq(other).no_duplicates(),
        forall|p: Tok| #[trigger] held_seq(h).contains(p) ==> !held_seq(other).contains(p),
    ensures
        held_seq(take_over(h, other)) == held_seq(h) + held_seq(other).reverse(),
{
    let a = held_seq(h);
    let b = held_seq(other);
    lemma_reverse(a);
    lemma_reverse(b);
    lemma_concat(h.earlier.reverse(), h.later);
    lemma_concat(other.earlier.reverse(), other.later);
    if h.earlier.len() + h.later.len() < other.earlier.len() + other.later.len() {
        assert forall|p: Tok| #[trigger] a.reverse().contains(p) implies !other.later.contains(p) by {
            assert(a.contains(p));
        }
        lemma_os_insert_all(other.later, a.reverse());
        assert(held_seq(take_over(h, other)) =~= a + b.reverse());
    } else {
        assert forall|p: Tok| #[trigger] b.reverse().contains(p) implies !h.later.contains(p) by {
            assert(b.contains(p));
            assert(!a.contains(p));
        }
        lemma_os_insert_all(h.later, b.reverse());
        assert(held_seq(take_over(h, other)) =~= a + b.reverse());
    }
}

/// Two tokens go over in the opposite order, whichever sequence is shorter, and
/// come back in the first one.
pub proof fn example_held_take_over()
{
    let first = Held { earlier: Seq::empty(), later: seq![1u64, 2] };
    let next = take_over(Held { earlier: Seq::empty(), later: Seq::empty() }, first);
    assert(held_seq(first) =~= seq![1u64, 2]);
    assert(next.earlier =~= seq![1u64, 2]) by {
        assert(held_seq(Held { earlier: Seq::empty(), later: Seq::empty() }).reverse() =~= Seq::<
            Tok,
        >::empty());
    }
    assert(held_seq(next) =~= seq![2u64, 1]);
    assert(held_last(next) == 1);
    let third = Held { earlier: Seq::empty(), later: seq![3u64, 4, 5] };
    assert(held_seq(third) =~= seq![3u64, 4, 5]);
    lemma_held_take_over(third, next);
    assert(held_seq(take_over(third, next)) =~= seq![3u64, 4, 5, 1, 2]);
    lemma_held_take_over(next, third);
    assert(held_seq(take_over(next, third)) =~= seq![2u64, 1, 5, 4, 3]);
}

// ---------------------------------------------------------------------------
// The node
// ---------------------------------------------------------------------------
pub enum Signal {
    /// `pass_on(node, parent)` created this pass-through.
    Propagate(Tok, Tok),
    /// `retract_token_cascade` of this pass-through.
    Retract(Tok, Tok),
}

/// The parts of `BetaNode::Ncc` that do not change, and of the tokens it sees.
pub struct Node {
    /// `exists`: whether a result lets a parent token pass instead of blocking it.
    pub exists: bool,
    /// Whether the condition is the first one of its rules (`is_leading`).
    pub leading: bool,
    /// The group key of each token (`group_key`, rete/ncc.rs:17).
    pub key: spec_fn(Tok) -> Key,
    /// Whether the test CEs behind the condition hold (`group_passes`).
    pub pass: spec_fn(Tok) -> bool,
}

/// Whether a parent token should have a pass-through, from scratch.
pub open spec fn should_pass(n: Node, m: NccMem, p: Tok) -> bool {
    (n.pass)(p) && (group(m, (n.key)(p)).results.len() > 0) == n.exists
}

/// What the node maintains between two operations.
pub open spec fn node_inv(n: Node, m: NccMem, pending: Set<Tok>) -> bool {
    &&& inv(m, n.key, pending)
    &&& forall|p: Tok| #[trigger]
        m.parents.contains_key(p) ==> {
            let g = group(m, (n.key)(p));
            // An open token whose group has a result failed its test CEs.
            &&& g.open.contains(p) && g.results.len() > 0 ==> !(n.pass)(p)
            &&& n.exists ==> (m.parents[p].passed is Some <==> !g.open.contains(p))
            &&& n.exists && !g.open.contains(p) ==> (n.pass)(p)
            &&& !n.exists ==> (m.parents[p].passed is Some <==> g.open.contains(p) && (n.pass)(p))
        }
}

/// The node decides as a from-scratch evaluation would.
pub proof fn lemma_node_inv_decides(n: Node, m: NccMem)
    requires
        node_inv(n, m, Set::empty()),
    ensures
        forall|p: Tok| #[trigger]
            m.parents.contains_key(p) ==> (passed(m, p) is Some <==> should_pass(n, m, p)),
{
    assert forall|p: Tok| #[trigger] m.parents.contains_key(p) implies (passed(m, p) is Some
        <==> should_pass(n, m, p)) by {
        let g = group(m, (n.key)(p));
        assert(placed(g, p));
        if g.held.contains(p) {
            assert(g.held.len() > 0);
        }
    }
}

/// Exactly the changes from `m` to `m2` are signalled, for tokens in both.
pub open spec fn signals_exact(m: NccMem, m2: NccMem, signals: Seq<Signal>) -> bool {
    &&& forall|p: Tok, pt: Tok| #[trigger]
        signals.contains(Signal::Propagate(p, pt)) <==> passed(m, p) is None && passed(m2, p)
            == Some(pt)
    &&& forall|p: Tok, pt: Tok| #[trigger]
        signals.contains(Signal::Retract(p, pt)) <==> passed(m, p) == Some(pt) && passed(m2, p)
            is None && m2.parents.contains_key(p)
    &&& forall|p: Tok|
        passed(m, p) is Some && #[trigger] passed(m2, p) is Some ==> passed(m2, p) == passed(m, p)
}

pub proof fn lemma_push_contains<A>(s: Seq<A>, x: A)
    ensures
        forall|y: A| #[trigger] s.push(x).contains(y) <==> s.contains(y) || y == x,
{
    assert forall|y: A| #[trigger] s.push(x).contains(y) <==> s.contains(y) || y == x by {
        if s.contains(y) {
            let i = choose|i: int| 0 <= i < s.len() && s[i] == y;
            assert(s.push(x)[i] == y);
        }
        if y == x {
            assert(s.push(x)[s.len() as int] == y);
        }
        if s.push(x).contains(y) {
            let i = choose|i: int| 0 <= i < s.push(x).len() && s.push(x)[i] == y;
            if i < s.len() {
                assert(s[i] == y);
            }
        }
    }
}

/// `pass_on` as far as the memory is concerned: `set_passed` and a signal.
pub open spec fn pass_on(m: NccMem, p: Tok, pt: Tok) -> (NccMem, Seq<Signal>) {
    (set_passed(m, p, pt), seq![Signal::Propagate(p, pt)])
}

/// Models `ncc_left_activate` (rete/ncc.rs:61). The loop over the results repeats
/// a test with a fixed answer here, so its first round decides. At the start of a rule,
/// the test CEs of a `not` group come before the results.
pub open spec fn left_activate(n: Node, m: NccMem, p: Tok, pt: Tok) -> (NccMem, Seq<Signal>) {
    let k = (n.key)(p);
    let (m1, offered) = enter(m, k, p);
    if !n.exists {
        if n.leading && !(n.pass)(p) {
            (m1, Seq::empty())
        } else if offered is Some {
            (hold(m1, k, p), Seq::empty())
        } else if (n.pass)(p) {
            pass_on(m1, p, pt)
        } else {
            (m1, Seq::empty())
        }
    } else if offered is Some && (n.pass)(p) {
        pass_on(hold(m1, k, p), p, pt)
    } else {
        (m1, Seq::empty())
    }
}

pub proof fn lemma_left_activate(n: Node, m: NccMem, p: Tok, pt: Tok)
    requires
        node_inv(n, m, Set::empty()),
        !m.parents.contains_key(p),
        m.next_rank < MAX_TOKEN_COUNTER,
    ensures
        ({
            let (m2, signals) = left_activate(n, m, p, pt);
            &&& node_inv(n, m2, Set::empty())
            &&& signals_exact(m, m2, signals)
            &&& m2.next_rank == m.next_rank + 1
            &&& m2.parents.dom() == m.parents.dom().insert(p)
            &&& forall|l: Key| (#[trigger] group(m2, l)).results == group(m, l).results
        }),
{
    let k = (n.key)(p);
    let none = Set::<Tok>::empty();
    let (m1, offered) = enter(m, k, p);
    let (m2, signals) = left_activate(n, m, p, pt);
    lemma_enter(m, n.key, none, p);
    lemma_hold(m1, n.key, none, p);
    let base = NccMem {
        parents: m.parents.insert(p, Parent { rank: m.next_rank, passed: None }),
        next_rank: (m.next_rank + 1) as u64,
        ..m
    };
    let g = group(m, k);
    lemma_put(base, k, Group { open: os_insert(g.open, p), ..g });
    lemma_os_insert(g.open, p);
    assert forall|l: Key| #[trigger] group(base, l) == group(m, l) by {}
    let h = hold(m1, k, p);
    lemma_passed(m1, n.key, none, p, pt);
    lemma_passed(h, n.key, none, p, pt);
    assert(m1.parents.dom() =~= m.parents.dom().insert(p));
    assert(offered == oldest(group(m1, k)));
    if offered is Some {
        lemma_push_contains(group(m1, k).held, p);
        assert(group(h, k).held.contains(p));
        assert(!group(h, k).open.contains(p));
    }
    assert forall|q: Tok| q != p implies #[trigger] passed(m2, q) == passed(m, q) by {}
    assert forall|q: Tok| #[trigger] m2.parents.contains_key(q) implies ({
        let g = group(m2, (n.key)(q));
        &&& g.open.contains(q) && g.results.len() > 0 ==> !(n.pass)(q)
        &&& n.exists ==> (m2.parents[q].passed is Some <==> !g.open.contains(q))
        &&& n.exists && !g.open.contains(q) ==> (n.pass)(q)
        &&& !n.exists ==> (m2.parents[q].passed is Some <==> g.open.contains(q) && (n.pass)(q))
    }) by {
        if q != p {
            assert(m.parents.contains_key(q));
            assert(passed(m2, q) == passed(m, q));
        } else if group(m2, k).held.contains(p) {
            assert(!group(m2, k).open.contains(p));
        }
    }
    assert(passed(m, p) is None);
    if signals.len() > 0 {
        assert(signals[0] == Signal::Propagate(p, pt));
        assert(signals.contains(Signal::Propagate(p, pt)));
    }
}

/// Models the loop of `ncc_right_activate` (rete/ncc.rs:154) over the first `i`
/// parent tokens that `add_result` offered. `pts` names the pass-throughs.
pub open spec fn settle_offered(
    n: Node,
    m: NccMem,
    offered: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
    i: int,
) -> (NccMem, Seq<Signal>)
    decreases i,
{
    if i <= 0 {
        (m, Seq::empty())
    } else {
        let (m1, signals) = settle_offered(n, m, offered, pts, i - 1);
        let p = offered[i - 1];
        let k = (n.key)(p);
        if !is_open(m1, k, p) || !(n.pass)(p) {
            (m1, signals)
        } else {
            let m2 = hold(m1, k, p);
            if n.exists {
                (set_passed(m2, p, pts(p)), signals.push(Signal::Propagate(p, pts(p))))
            } else if passed(m2, p) is Some {
                (take_passed(m2, p), signals.push(Signal::Retract(p, passed(m2, p)->Some_0)))
            } else {
                (take_passed(m2, p), signals)
            }
        }
    }
}

/// Models `ncc_right_activate` (rete/ncc.rs:154), where `add_result` returned
/// `offered`.
pub open spec fn right_activate(
    n: Node,
    m: NccMem,
    r: Tok,
    offered: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
) -> (NccMem, Seq<Signal>) {
    let m1 = add_result(m, (n.key)(r), r);
    settle_offered(n, m1, offered, pts, offered.len() as int)
}

/// Whether a token is one of the first `i`.
pub open spec fn among(s: Seq<Tok>, i: int, p: Tok) -> bool {
    exists|j: int| 0 <= j < i && #[trigger] s[j] == p
}

pub proof fn lemma_among_next(s: Seq<Tok>, i: int, p: Tok)
    requires
        0 < i <= s.len(),
    ensures
        among(s, i, p) <==> among(s, i - 1, p) || s[i - 1] == p,
{
}

/// The state after the first `i` offered tokens, relative to the one before.
pub open spec fn offered_settled(
    n: Node,
    m: NccMem,
    m2: NccMem,
    k: Key,
    offered: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
    i: int,
) -> bool {
    &&& inv(m2, n.key, Set::empty())
    &&& m2.parents.dom() == m.parents.dom()
    &&& m2.next_rank == m.next_rank
    &&& forall|l: Key| (#[trigger] group(m2, l)).results == group(m, l).results
    &&& forall|j: int|
        0 <= j < i && (n.pass)(#[trigger] offered[j]) ==> !group(m2, k).open.contains(offered[j])
            && passed(m2, offered[j]) == (if n.exists {
            Some(pts(offered[j]))
        } else {
            None::<Tok>
        })
    &&& forall|q: Tok|
        !(among(offered, i, q) && (n.pass)(q)) ==> #[trigger] passed(
            m2,
            q,
        ) == passed(m, q) && forall|l: Key| #[trigger]
            group(m2, l).open.contains(q) <==> group(m, l).open.contains(q)
}

#[verifier::rlimit(40)]
pub proof fn lemma_settle_offered(
    n: Node,
    m: NccMem,
    k: Key,
    offered: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
    i: int,
)
    requires
        inv(m, n.key, Set::empty()),
        newest_first(m, k, offered),
        group(m, k).results.len() > 0,
        0 <= i <= offered.len(),
        n.exists ==> forall|p: Tok| #[trigger] group(m, k).open.contains(p) ==> passed(m, p) is None,
    ensures
        ({
            let (m2, signals) = settle_offered(n, m, offered, pts, i);
            &&& offered_settled(n, m, m2, k, offered, pts, i)
            &&& forall|s: Signal| #[trigger]
                signals.contains(s) <==> exists|j: int|
                    0 <= j < i && (n.pass)(#[trigger] offered[j]) && (if n.exists {
                        s == Signal::Propagate(offered[j], pts(offered[j]))
                    } else {
                        passed(m, offered[j]) is Some && s == Signal::Retract(
                            offered[j],
                            passed(m, offered[j])->Some_0,
                        )
                    })
        }),
    decreases i,
{
    let none = Set::<Tok>::empty();
    let (m2, signals) = settle_offered(n, m, offered, pts, i);
    if i > 0 {
        lemma_settle_offered(n, m, k, offered, pts, i - 1);
        let (m1, before) = settle_offered(n, m, offered, pts, i - 1);
        let p = offered[i - 1];
        assert(offered.contains(p));
        assert(group(m, k).open.contains(p));
        assert(k == (n.key)(p));
        assert(!(among(offered, i - 1, p) && (n.pass)(p)));
        assert(passed(m1, p) == passed(m, p));
        assert(group(m1, k).open.contains(p));
        assert(is_open(m1, k, p));
        assert(m.parents.contains_key(p));
        assert(m1.parents.contains_key(p));
        if (n.pass)(p) {
            let h = hold(m1, k, p);
            lemma_hold(m1, n.key, none, p);
            lemma_push_contains(group(m1, k).held, p);
            assert(group(m1, k).results.len() > 0);
            assert(h.parents == m1.parents);
            assert(passed(h, p) == passed(m, p));
            lemma_passed(h, n.key, none, p, pts(p));
            assert(group(h, k).held.contains(p));
            assert(!group(h, k).open.contains(p));
            assert(m2 == if n.exists {
                set_passed(h, p, pts(p))
            } else {
                take_passed(h, p)
            });
            assert forall|q: Tok| q != p implies #[trigger] passed(m2, q) == passed(m1, q) by {}
            assert forall|j: int| 0 <= j < i && (n.pass)(#[trigger] offered[j]) implies !group(
                m2,
                k,
            ).open.contains(offered[j]) && passed(m2, offered[j]) == (if n.exists {
                Some(pts(offered[j]))
            } else {
                None::<Tok>
            }) by {
                if j < i - 1 {
                    assert(offered[j] != p);
                    assert(!group(m1, k).open.contains(offered[j]));
                }
            }
            assert forall|q: Tok|
                !(among(offered, i, q) && (n.pass)(q)) implies #[trigger] passed(
                m2,
                q,
            ) == passed(m, q) && forall|l: Key| #[trigger]
                group(m2, l).open.contains(q) <==> group(m, l).open.contains(q) by {
                assert(q != p) by {
                    if q == p {
                        assert(offered[i - 1] == q && (n.pass)(q));
                    }
                }
                assert(passed(m1, q) == passed(m, q));
            }
            if n.exists {
                lemma_push_contains(before, Signal::Propagate(p, pts(p)));
            } else if passed(m, p) is Some {
                lemma_push_contains(before, Signal::Retract(p, passed(m, p)->Some_0));
            }
        } else {
            assert forall|j: int| 0 <= j < i && (n.pass)(#[trigger] offered[j]) implies j < i - 1 by {}
        }
        assert forall|s: Signal| #[trigger] signals.contains(s) <==> exists|j: int|
            0 <= j < i && (n.pass)(#[trigger] offered[j]) && (if n.exists {
                s == Signal::Propagate(offered[j], pts(offered[j]))
            } else {
                passed(m, offered[j]) is Some && s == Signal::Retract(
                    offered[j],
                    passed(m, offered[j])->Some_0,
                )
            }) by {
            let says = |j: int|
                (n.pass)(offered[j]) && (if n.exists {
                    s == Signal::Propagate(offered[j], pts(offered[j]))
                } else {
                    passed(m, offered[j]) is Some && s == Signal::Retract(
                        offered[j],
                        passed(m, offered[j])->Some_0,
                    )
                });
            if signals.contains(s) {
                if before.contains(s) {
                    let j = choose|j: int|
                        0 <= j < i - 1 && (n.pass)(#[trigger] offered[j]) && (if n.exists {
                            s == Signal::Propagate(offered[j], pts(offered[j]))
                        } else {
                            passed(m, offered[j]) is Some && s == Signal::Retract(
                                offered[j],
                                passed(m, offered[j])->Some_0,
                            )
                        });
                    assert(says(j));
                } else {
                    assert(says(i - 1));
                }
            }
            if exists|j: int| 0 <= j < i && #[trigger] says(j) {
                let j = choose|j: int| 0 <= j < i && #[trigger] says(j);
                if j < i - 1 {
                    assert(before.contains(s)) by {
                        assert(0 <= j < i - 1 && (n.pass)(offered[j]));
                    }
                }
                assert(signals.contains(s));
            }
            assert(forall|j: int| 0 <= j < i && (n.pass)(#[trigger] offered[j]) && (if n.exists {
                s == Signal::Propagate(offered[j], pts(offered[j]))
            } else {
                passed(m, offered[j]) is Some && s == Signal::Retract(
                    offered[j],
                    passed(m, offered[j])->Some_0,
                )
            }) ==> says(j));
        }
    }
}

pub proof fn lemma_right_activate(
    n: Node,
    m: NccMem,
    r: Tok,
    offered: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
)
    requires
        node_inv(n, m, Set::empty()),
        newest_first(add_result(m, (n.key)(r), r), (n.key)(r), offered),
    ensures
        ({
            let (m2, signals) = right_activate(n, m, r, offered, pts);
            &&& node_inv(n, m2, Set::empty())
            &&& signals_exact(m, m2, signals)
            &&& m2.next_rank == m.next_rank
            &&& m2.parents.dom() == m.parents.dom()
            &&& forall|l: Key, s: Tok| #[trigger]
                group(m2, l).results.contains(s) <==> (group(m, l).results.contains(s) || (l == (
                n.key)(r) && s == r))
        }),
{
    let k = (n.key)(r);
    let none = Set::<Tok>::empty();
    let m1 = add_result(m, k, r);
    let len = offered.len() as int;
    let (m2, signals) = right_activate(n, m, r, offered, pts);
    lemma_add_result(m, n.key, none, r);
    assert forall|q: Tok| #[trigger] passed(m1, q) == passed(m, q) by {}
    assert forall|p: Tok| n.exists && #[trigger] group(m1, k).open.contains(p) implies passed(m1, p)
        is None by {
        assert(group(m, k).open.contains(p));
        assert(m.parents.contains_key(p));
        assert(k == (n.key)(p));
    }
    lemma_settle_offered(n, m1, k, offered, pts, len);
    // Which tokens an offer changes.
    assert forall|q: Tok| #[trigger] m2.parents.contains_key(q) implies ({
        let g = group(m2, (n.key)(q));
        &&& g.open.contains(q) && g.results.len() > 0 ==> !(n.pass)(q)
        &&& n.exists ==> (m2.parents[q].passed is Some <==> !g.open.contains(q))
        &&& n.exists && !g.open.contains(q) ==> (n.pass)(q)
        &&& !n.exists ==> (m2.parents[q].passed is Some <==> g.open.contains(q) && (n.pass)(q))
    }) by {
        assert(m.parents.contains_key(q));
        let g = group(m2, (n.key)(q));
        if among(offered, len, q) && (n.pass)(q) {
            let j = choose|j: int| 0 <= j < len && #[trigger] offered[j] == q && (n.pass)(q);
            assert(offered.contains(q));
            assert(group(m1, k).open.contains(q));
            assert(k == (n.key)(q));
            assert(passed(m2, q) is Some == n.exists);
        } else {
            assert(passed(m2, q) == passed(m, q));
            assert(g.open.contains(q) <==> group(m, (n.key)(q)).open.contains(q));
            if g.open.contains(q) && (n.key)(q) == k {
                assert(group(m1, k).open.contains(q));
                assert(offered.contains(q));
                let j = choose|j: int| 0 <= j < offered.len() && offered[j] == q;
                assert(!(n.pass)(q));
            } else if (n.key)(q) != k {
                assert(group(m1, (n.key)(q)) == group(m, (n.key)(q)));
            }
        }
    }
    assert forall|p: Tok, pt: Tok| #[trigger] signals.contains(Signal::Propagate(p, pt))
        <==> passed(m, p) is None && passed(m2, p) == Some(pt) by {
        if passed(m, p) is None && passed(m2, p) == Some(pt) {
            assert(among(offered, len, p) && (n.pass)(p));
            let j = choose|j: int| 0 <= j < len && #[trigger] offered[j] == p && (n.pass)(p);
            assert((n.pass)(offered[j]));
        }
        if signals.contains(Signal::Propagate(p, pt)) {
            let j = choose|j: int|
                0 <= j < len && (n.pass)(#[trigger] offered[j]) && (if n.exists {
                    Signal::Propagate(p, pt) == Signal::Propagate(offered[j], pts(offered[j]))
                } else {
                    passed(m1, offered[j]) is Some && Signal::Propagate(p, pt) == Signal::Retract(
                        offered[j],
                        passed(m1, offered[j])->Some_0,
                    )
                });
            assert(offered.contains(p));
            assert(group(m1, k).open.contains(p));
        }
    }
    assert forall|p: Tok, pt: Tok| #[trigger] signals.contains(Signal::Retract(p, pt)) <==> passed(
        m,
        p,
    ) == Some(pt) && passed(m2, p) is None && m2.parents.contains_key(p) by {
        if passed(m, p) == Some(pt) && passed(m2, p) is None {
            assert(among(offered, len, p) && (n.pass)(p));
            let j = choose|j: int| 0 <= j < len && #[trigger] offered[j] == p && (n.pass)(p);
            assert((n.pass)(offered[j]));
            assert(!n.exists);
        }
        if signals.contains(Signal::Retract(p, pt)) {
            let j = choose|j: int|
                0 <= j < len && (n.pass)(#[trigger] offered[j]) && (if n.exists {
                    Signal::Retract(p, pt) == Signal::Propagate(offered[j], pts(offered[j]))
                } else {
                    passed(m1, offered[j]) is Some && Signal::Retract(p, pt) == Signal::Retract(
                        offered[j],
                        passed(m1, offered[j])->Some_0,
                    )
                });
            assert(offered[j] == p);
        }
    }
    assert forall|p: Tok| passed(m, p) is Some && #[trigger] passed(m2, p) is Some implies passed(
        m2,
        p,
    ) == passed(m, p) by {
        if among(offered, len, p) && (n.pass)(p) {
            assert(offered.contains(p));
            assert(group(m1, k).open.contains(p));
        }
    }
}

/// Models the calls of `withdraw_result` in `withdraw_fact` (rete/retract.rs:141) for one
/// node: the parent tokens that the removed results held, in the order of these.
pub open spec fn withdraw(n: Node, m: NccMem, results: Seq<Tok>) -> (NccMem, Seq<Tok>)
    decreases results.len(),
{
    if results.len() == 0 {
        (m, Seq::empty())
    } else {
        let (m1, released) = withdraw(n, m, results.drop_last());
        let (m2, more) = remove_result(m1, (n.key)(results.last()), results.last());
        (m2, released + more)
    }
}

/// Models the removal of parent tokens by `remove_tokens` (rete/retract.rs:330).
pub open spec fn drop_parents(n: Node, m: NccMem, gone: Seq<Tok>) -> NccMem
    decreases gone.len(),
{
    if gone.len() == 0 {
        m
    } else {
        let m1 = drop_parents(n, m, gone.drop_last());
        remove_parent(m1, (n.key)(gone.last()), gone.last())
    }
}

/// Models `settle_release` (rete/ncc.rs:227) for the first `i` of `released`, one after
/// the other; see [`lemma_hand_over`] for a group with another result.
pub open spec fn settle(
    n: Node,
    m: NccMem,
    released: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
    i: int,
) -> (NccMem, Seq<Signal>)
    decreases i,
{
    if i <= 0 {
        (m, Seq::empty())
    } else {
        let (m1, signals) = settle(n, m, released, pts, i - 1);
        let p = released[i - 1];
        if !m1.parents.contains_key(p) {
            (m1, signals)
        } else {
            let (m2, held) = release(m1, (n.key)(p), p);
            if held {
                (m2, signals)
            } else if n.exists {
                if passed(m2, p) is Some {
                    (take_passed(m2, p), signals.push(Signal::Retract(p, passed(m2, p)->Some_0)))
                } else {
                    (take_passed(m2, p), signals)
                }
            } else if (n.pass)(p) {
                (set_passed(m2, p, pts(p)), signals.push(Signal::Propagate(p, pts(p))))
            } else {
                (m2, signals)
            }
        }
    }
}

/// A retraction that takes these results and parent tokens away from the node.
pub open spec fn retract(
    n: Node,
    m: NccMem,
    results: Seq<Tok>,
    gone: Seq<Tok>,
    order: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
) -> (NccMem, Seq<Signal>) {
    let m1 = withdraw(n, m, results).0;
    let m2 = drop_parents(n, m1, gone);
    settle(n, m2, order, pts, order.len() as int)
}

pub proof fn lemma_withdraw(n: Node, m: NccMem, results: Seq<Tok>)
    requires
        node_inv(n, m, Set::empty()),
    ensures
        ({
            let (m2, released) = withdraw(n, m, results);
            &&& inv(m2, n.key, released.to_set())
            &&& released.no_duplicates()
            &&& m2.parents == m.parents && m2.next_rank == m.next_rank
            &&& forall|p: Tok| #[trigger]
                released.contains(p) ==> group(m, (n.key)(p)).held.contains(p)
            &&& forall|l: Key| (#[trigger] group(m2, l)).open == group(m, l).open
            &&& forall|l: Key, s: Tok| #[trigger]
                group(m2, l).results.contains(s) <==> (group(m, l).results.contains(s)
                    && !results.contains(s))
        }),
    decreases results.len(),
{
    if results.len() == 0 {
        assert(Seq::<Tok>::empty().to_set() =~= Set::<Tok>::empty());
        assert(withdraw(n, m, results).1.to_set() =~= Set::<Tok>::empty());
    } else {
        let r = results.last();
        let (m1, released) = withdraw(n, m, results.drop_last());
        let (m2, more) = remove_result(m1, (n.key)(r), r);
        lemma_withdraw(n, m, results.drop_last());
        lemma_remove_result(m1, n.key, released.to_set(), r);
        let all = released + more;
        assert forall|p: Tok| #[trigger] all.contains(p) <==> released.contains(p) || more.contains(p) by {
            if all.contains(p) {
                let i = choose|i: int| 0 <= i < all.len() && all[i] == p;
                if i < released.len() {
                    assert(released[i] == p);
                } else {
                    assert(more[i - released.len()] == p);
                }
            }
            if released.contains(p) {
                let i = choose|i: int| 0 <= i < released.len() && released[i] == p;
                assert(all[i] == p);
            }
            if more.contains(p) {
                let i = choose|i: int| 0 <= i < more.len() && more[i] == p;
                assert(all[released.len() + i] == p);
            }
        }
        assert(all.no_duplicates()) by {
            assert forall|i: int, j: int| 0 <= i < all.len() && 0 <= j < all.len() && i != j implies all[i]
                != all[j] by {
                let a = released.len();
                if i < a && j >= a {
                    assert(released.contains(all[i]) && more.contains(all[j]));
                    assert(released.to_set().contains(all[i]));
                    assert(!released.to_set().contains(all[j]));
                }
                if j < a && i >= a {
                    assert(released.contains(all[j]) && more.contains(all[i]));
                    assert(released.to_set().contains(all[j]));
                    assert(!released.to_set().contains(all[i]));
                }
                if i >= a && j >= a {
                    assert(more[i - a] != more[j - a]);
                }
                if i < a && j < a {
                    assert(released[i] != released[j]);
                }
            }
        }
        assert(all.to_set() =~= released.to_set().union(more.to_set()));
        assert forall|p: Tok| #[trigger] all.contains(p) implies group(m, (n.key)(p)).held.contains(
            p,
        ) by {
            if !released.contains(p) {
                assert(group(m1, (n.key)(p)).held.contains(p));
                lemma_withdraw_held(n, m, results.drop_last());
            }
        }
        assert forall|s: Tok| #[trigger] results.contains(s) <==> results.drop_last().contains(s) || s
            == r by {
            assert(results =~= results.drop_last().push(r));
            lemma_push_contains(results.drop_last(), r);
        }
    }
}

/// Withdrawing results never makes a parent token held.
pub proof fn lemma_withdraw_held(n: Node, m: NccMem, results: Seq<Tok>)
    requires
        node_inv(n, m, Set::empty()),
    ensures
        forall|l: Key, p: Tok| #[trigger]
            group(withdraw(n, m, results).0, l).held.contains(p) ==> group(m, l).held.contains(p),
    decreases results.len(),
{
    if results.len() > 0 {
        let r = results.last();
        let (m1, released) = withdraw(n, m, results.drop_last());
        lemma_withdraw_inv(n, m, results.drop_last());
        lemma_withdraw_held(n, m, results.drop_last());
        lemma_remove_result(m1, n.key, released.to_set(), r);
    }
}

pub proof fn lemma_withdraw_inv(n: Node, m: NccMem, results: Seq<Tok>)
    requires
        node_inv(n, m, Set::empty()),
    ensures
        inv(withdraw(n, m, results).0, n.key, withdraw(n, m, results).1.to_set()),
    decreases results.len(),
{
    if results.len() == 0 {
        assert(withdraw(n, m, results).1.to_set() =~= Set::<Tok>::empty());
    } else {
        let r = results.last();
        let (m1, released) = withdraw(n, m, results.drop_last());
        let more = remove_result(m1, (n.key)(r), r).1;
        lemma_withdraw_inv(n, m, results.drop_last());
        lemma_remove_result(m1, n.key, released.to_set(), r);
        assert((released + more).to_set() =~= released.to_set().union(more.to_set())) by {
            assert forall|p: Tok| #[trigger] (released + more).contains(p) <==> released.contains(p)
                || more.contains(p) by {
                let all = released + more;
                if all.contains(p) {
                    let i = choose|i: int| 0 <= i < all.len() && all[i] == p;
                    if i < released.len() {
                        assert(released[i] == p);
                    } else {
                        assert(more[i - released.len()] == p);
                    }
                }
                if released.contains(p) {
                    let i = choose|i: int| 0 <= i < released.len() && released[i] == p;
                    assert(all[i] == p);
                }
                if more.contains(p) {
                    let i = choose|i: int| 0 <= i < more.len() && more[i] == p;
                    assert(all[released.len() + i] == p);
                }
            }
        }
    }
}

pub proof fn lemma_drop_parents(n: Node, m: NccMem, pending: Set<Tok>, gone: Seq<Tok>)
    requires
        inv(m, n.key, pending),
    ensures
        ({
            let m2 = drop_parents(n, m, gone);
            &&& inv(m2, n.key, pending.difference(gone.to_set()))
            &&& m2.next_rank == m.next_rank
            &&& forall|p: Tok| #[trigger]
                m2.parents.contains_key(p) <==> m.parents.contains_key(p) && !gone.contains(p)
            &&& forall|p: Tok| #[trigger]
                m2.parents.contains_key(p) ==> m2.parents[p] == m.parents[p]
            &&& forall|l: Key| (#[trigger] group(m2, l)).results == group(m, l).results
            &&& forall|l: Key, q: Tok| #[trigger]
                group(m2, l).open.contains(q) <==> (group(m, l).open.contains(q) && !gone.contains(
                    q,
                ))
        }),
    decreases gone.len(),
{
    if gone.len() == 0 {
        assert(pending.difference(gone.to_set()) =~= pending);
    } else {
        let p = gone.last();
        let front = gone.drop_last();
        let m1 = drop_parents(n, m, front);
        lemma_drop_parents(n, m, pending, front);
        lemma_remove_parent(m1, n.key, pending.difference(front.to_set()), p);
        assert(gone =~= front.push(p));
        lemma_push_contains(front, p);
        assert(pending.difference(front.to_set()).remove(p) =~= pending.difference(gone.to_set()));
    }
}

/// The state after settling the first `i` of the released tokens.
pub open spec fn released_settled(
    n: Node,
    m: NccMem,
    m2: NccMem,
    released: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
    i: int,
) -> bool {
    &&& inv(m2, n.key, released.skip(i).to_set().intersect(m.parents.dom()))
    &&& m2.parents.dom() == m.parents.dom()
    &&& m2.next_rank == m.next_rank
    &&& forall|l: Key| (#[trigger] group(m2, l)).results == group(m, l).results
    &&& forall|j: int|
        0 <= j < i && m.parents.contains_key(#[trigger] released[j]) ==> {
            let p = released[j];
            let empty = group(m, (n.key)(p)).results.len() == 0;
            &&& group(m2, (n.key)(p)).open.contains(p) == empty
            &&& passed(m2, p) == (if !empty {
                passed(m, p)
            } else if !n.exists && (n.pass)(p) {
                Some(pts(p))
            } else if n.exists {
                None
            } else {
                passed(m, p)
            })
        }
    &&& forall|q: Tok|
        !(among(released, i, q)) ==> #[trigger] passed(m2, q)
            == passed(m, q) && forall|l: Key| #[trigger]
            group(m2, l).open.contains(q) <==> group(m, l).open.contains(q)
}

#[verifier::rlimit(40)]
pub proof fn lemma_settle(
    n: Node,
    m: NccMem,
    released: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
    i: int,
)
    requires
        inv(m, n.key, released.to_set().intersect(m.parents.dom())),
        released.no_duplicates(),
        0 <= i <= released.len(),
        // Before the results went, the released tokens were held.
        forall|p: Tok| #[trigger]
            released.contains(p) && m.parents.contains_key(p) ==> (passed(m, p) is Some <==> n.exists),
    ensures
        ({
            let (m2, signals) = settle(n, m, released, pts, i);
            &&& released_settled(n, m, m2, released, pts, i)
            &&& forall|s: Signal| #[trigger]
                signals.contains(s) <==> exists|j: int| 0 <= j < i && #[trigger] settles(n, m, released[j], pts, s)
        }),
    decreases i,
{
    let (m2, signals) = settle(n, m, released, pts, i);
    if i == 0 {
        assert(released.skip(0) =~= released);
    } else {
        lemma_settle(n, m, released, pts, i - 1);
        let (m1, before) = settle(n, m, released, pts, i - 1);
        let p = released[i - 1];
        let k = (n.key)(p);
        let pending = released.skip(i - 1).to_set().intersect(m.parents.dom());
        let after = released.skip(i).to_set().intersect(m.parents.dom());
        assert(released.contains(p));
        assert(released.skip(i - 1)[0] == p);
        assert(released.skip(i - 1).contains(p));
        assert(released.skip(i - 1).skip(1) =~= released.skip(i));
        assert forall|q: Tok| #[trigger] released.skip(i - 1).contains(q) <==> q == p || released.skip(
            i,
        ).contains(q) by {
            let s = released.skip(i - 1);
            let t = released.skip(i);
            if s.contains(q) {
                let j = choose|j: int| 0 <= j < s.len() && s[j] == q;
                if j > 0 {
                    assert(t[j - 1] == q);
                }
            }
            if t.contains(q) {
                let j = choose|j: int| 0 <= j < t.len() && t[j] == q;
                assert(s[j + 1] == q);
            }
        }
        assert(!released.skip(i).contains(p)) by {
            if released.skip(i).contains(p) {
                let j = choose|j: int| 0 <= j < released.skip(i).len() && released.skip(i)[j] == p;
                assert(released[i + j] == p);
            }
        }
        assert(!(among(released, i - 1, p)));
        assert(passed(m1, p) == passed(m, p));
        if m.parents.contains_key(p) {
            assert(m1.parents.contains_key(p));
            assert(pending.contains(p));
            assert(pending.remove(p) =~= after);
            lemma_release(m1, n.key, pending, p);
            let (h, held) = release(m1, k, p);
            assert(passed(h, p) == passed(m, p));
            assert(h.parents == m1.parents);
            lemma_passed(h, n.key, after, p, pts(p));
            assert(!group(m1, k).open.contains(p) && !group(m1, k).held.contains(p));
            assert forall|q: Tok| q != p implies #[trigger] passed(m2, q) == passed(m1, q) by {}
            assert forall|q: Tok| passed(h, q) == passed(m1, q) by {}
            if !held && n.exists {
                lemma_push_contains(before, Signal::Retract(p, passed(m, p)->Some_0));
            } else if !held && (n.pass)(p) {
                lemma_push_contains(before, Signal::Propagate(p, pts(p)));
            }
        } else {
            assert(!m1.parents.contains_key(p));
            assert(pending =~= after);
        }
        assert forall|j: int| 0 <= j < i && m.parents.contains_key(#[trigger] released[j]) implies ({
            let p = released[j];
            let empty = group(m, (n.key)(p)).results.len() == 0;
            &&& group(m2, (n.key)(p)).open.contains(p) == empty
            &&& passed(m2, p) == (if !empty {
                passed(m, p)
            } else if !n.exists && (n.pass)(p) {
                Some(pts(p))
            } else if n.exists {
                None
            } else {
                passed(m, p)
            })
        }) by {
            if j < i - 1 {
                assert(released[j] != p);
            }
        }
        assert forall|q: Tok| !(among(released, i, q)) implies #[trigger] passed(
            m2,
            q,
        ) == passed(m, q) && forall|l: Key| #[trigger]
            group(m2, l).open.contains(q) <==> group(m, l).open.contains(q) by {
            assert(q != p) by {
                if q == p {
                    assert(released[i - 1] == q);
                }
            }
            assert(!(among(released, i - 1, q)));
            assert(passed(m1, q) == passed(m, q));
        }
        assert forall|s: Signal| #[trigger] signals.contains(s) <==> exists|j: int|
            0 <= j < i && #[trigger] settles(n, m, released[j], pts, s) by {
            if signals.contains(s) && !before.contains(s) {
                assert(settles(n, m, released[i - 1], pts, s));
            }
            if signals.contains(s) && before.contains(s) {
                let j = choose|j: int| 0 <= j < i - 1 && #[trigger] settles(n, m, released[j], pts, s);
                assert(settles(n, m, released[j], pts, s));
            }
            if exists|j: int| 0 <= j < i && #[trigger] settles(n, m, released[j], pts, s) {
                let j = choose|j: int| 0 <= j < i && #[trigger] settles(n, m, released[j], pts, s);
                if j < i - 1 {
                    assert(before.contains(s));
                }
            }
        }
    }
}

/// Those of the first `i` released tokens that `remove_parent` has not removed.
pub open spec fn remaining(m: NccMem, released: Seq<Tok>, i: int) -> Seq<Tok>
    decreases i,
{
    if i <= 0 {
        Seq::empty()
    } else if m.parents.contains_key(released[i - 1]) {
        remaining(m, released, i - 1).push(released[i - 1])
    } else {
        remaining(m, released, i - 1)
    }
}

/// If the group has another result, to settle the released tokens one after the
/// other is to hand all of them over at once, without a signal. This is why
/// `settle_release` (rete/ncc.rs) is done after one call of `release_next` then.
pub proof fn lemma_hand_over(
    n: Node,
    m: NccMem,
    k: Key,
    released: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
    i: int,
)
    requires
        inv(m, n.key, released.to_set().intersect(m.parents.dom())),
        released.no_duplicates(),
        forall|p: Tok| #[trigger] released.contains(p) ==> (n.key)(p) == k,
        group(m, k).results.len() > 0,
        0 <= i <= released.len(),
    ensures
        settle(n, m, released, pts, i) == (hand_over(m, k, remaining(m, released, i)), Seq::<
            Signal,
        >::empty()),
        forall|q: Tok| #[trigger]
            remaining(m, released, i).contains(q) ==> among(released, i, q) && m.parents.contains_key(q),
    decreases i,
{
    if i > 0 {
        lemma_hand_over(n, m, k, released, pts, i - 1);
        let front = remaining(m, released, i - 1);
        let m1 = hand_over(m, k, front);
        let p = released[i - 1];
        let g = group(m, k);
        assert(released.contains(p));
        lemma_put(m, k, Group { held: g.held + front, ..g });
        assert(m1.parents == m.parents);
        if m.parents.contains_key(p) {
            let all = front.push(p);
            assert(remaining(m, released, i) == all);
            assert(group(m1, k).results == g.results);
            assert(group(m1, k).held =~= g.held + front);
            // The token has no place yet.
            assert(released.to_set().intersect(m.parents.dom()).contains(p));
            assert(!g.held.contains(p));
            assert(!front.contains(p)) by {
                if front.contains(p) {
                    assert(among(released, i - 1, p));
                }
            }
            assert(!(g.held + front).contains(p)) by {
                if (g.held + front).contains(p) {
                    let j = choose|j: int| 0 <= j < (g.held + front).len() && (g.held + front)[j] == p;
                    if j < g.held.len() {
                        assert(g.held[j] == p);
                    } else {
                        assert(front[j - g.held.len()] == p);
                    }
                }
            }
            assert(os_insert(g.held + front, p) =~= g.held + all);
            assert(release(m1, k, p).1);
            assert(release(m1, k, p).0.groups =~= hand_over(m, k, all).groups);
            assert forall|q: Tok| #[trigger] all.contains(q) implies among(released, i, q)
                && m.parents.contains_key(q) by {
                lemma_push_contains(front, p);
                if q != p {
                    assert(among(released, i - 1, q));
                }
            }
        } else {
            assert forall|q: Tok| #[trigger] remaining(m, released, i).contains(q) implies among(
                released,
                i,
                q,
            ) by {
                assert(among(released, i - 1, q));
            }
        }
    }
}

/// The result that `ncc_right_activate` (rete/ncc.rs:154) and `ncc_left_activate`
/// (rete/ncc.rs:61) pass to `hold` is the oldest one of its group: a new result
/// where it finds an open token that passes, and otherwise what `enter` returns.
pub proof fn lemma_oldest_holds(n: Node, m: NccMem, r: Tok, p: Tok)
    requires
        node_inv(n, m, Set::empty()),
        group(add_result(m, (n.key)(r), r), (n.key)(r)).open.contains(p),
        (n.pass)(p),
    ensures
        oldest(group(add_result(m, (n.key)(r), r), (n.key)(r))) == Some(r),
        forall|k: Key| #[trigger] enter(m, k, p).1 == oldest(group(m, k)),
{
    let k = (n.key)(r);
    lemma_add_result(m, n.key, Set::empty(), r);
    assert(group(m, k).open.contains(p));
    assert(m.parents.contains_key(p));
    assert(k == (n.key)(p));
    assert(group(m, k).results.len() == 0);
    lemma_os_insert(group(m, k).results, r);
}

/// Whether settling a released token emits a signal.
pub open spec fn settles(n: Node, m: NccMem, p: Tok, pts: spec_fn(Tok) -> Tok, s: Signal) -> bool {
    m.parents.contains_key(p) && group(m, (n.key)(p)).results.len() == 0 && (if n.exists {
        s == Signal::Retract(p, passed(m, p)->Some_0)
    } else {
        (n.pass)(p) && s == Signal::Propagate(p, pts(p))
    })
}

#[verifier::rlimit(40)]
pub proof fn lemma_retract(
    n: Node,
    m: NccMem,
    results: Seq<Tok>,
    gone: Seq<Tok>,
    order: Seq<Tok>,
    pts: spec_fn(Tok) -> Tok,
)
    requires
        node_inv(n, m, Set::empty()),
        order.no_duplicates(),
        forall|p: Tok| #[trigger] order.contains(p) <==> withdraw(n, m, results).1.contains(p),
    ensures
        ({
            let (m2, signals) = retract(n, m, results, gone, order, pts);
            &&& node_inv(n, m2, Set::empty())
            &&& m2.next_rank == m.next_rank
            &&& forall|p: Tok| #[trigger]
                m2.parents.contains_key(p) <==> m.parents.contains_key(p) && !gone.contains(p)
            &&& forall|l: Key, s: Tok| #[trigger]
                group(m2, l).results.contains(s) <==> (group(m, l).results.contains(s)
                    && !results.contains(s))
            &&& forall|p: Tok, pt: Tok| #[trigger]
                signals.contains(Signal::Propagate(p, pt)) <==> passed(m, p) is None && passed(m2, p)
                    == Some(pt)
            &&& forall|p: Tok, pt: Tok| #[trigger]
                signals.contains(Signal::Retract(p, pt)) <==> passed(m, p) == Some(pt) && passed(
                    m2,
                    p,
                ) is None && m2.parents.contains_key(p)
            &&& forall|p: Tok|
                passed(m, p) is Some && #[trigger] passed(m2, p) is Some ==> passed(m2, p) == passed(
                    m,
                    p,
                )
        }),
{
    let (m1, released) = withdraw(n, m, results);
    lemma_withdraw(n, m, results);
    let m2 = drop_parents(n, m1, gone);
    lemma_drop_parents(n, m1, released.to_set(), gone);
    let (m3, signals) = retract(n, m, results, gone, order, pts);
    let len = order.len() as int;
    assert(released.to_set().difference(gone.to_set()) =~= order.to_set().intersect(
        m2.parents.dom(),
    )) by {
        assert forall|p: Tok| released.to_set().difference(gone.to_set()).contains(p) <==> #[trigger] order.to_set().intersect(
            m2.parents.dom(),
        ).contains(p) by {
            if released.contains(p) {
                assert(order.contains(p));
                assert(group(m, (n.key)(p)).held.contains(p));
                assert(m.parents.contains_key(p));
            }
        }
    }
    assert forall|p: Tok| #[trigger] order.contains(p) && m2.parents.contains_key(p) implies (passed(
        m2,
        p,
    ) is Some <==> n.exists) by {
        assert(released.contains(p));
        assert(group(m, (n.key)(p)).held.contains(p));
        assert(m.parents.contains_key(p));
        assert(!group(m, (n.key)(p)).open.contains(p));
    }
    lemma_settle(n, m2, order, pts, len);
    assert(order.skip(len).to_set().intersect(m2.parents.dom()) =~= Set::<Tok>::empty());
    assert forall|p: Tok| #[trigger] m3.parents.contains_key(p) implies m2.parents.contains_key(p)
        && m.parents.contains_key(p) && passed(m2, p) == passed(m, p) by {}
    // A group has a result now if it had one that did not go.
    assert forall|k: Key| group(m3, k).results.len() > 0 implies #[trigger] group(m, k).results.len() > 0 by {
        let s = group(m3, k).results[0];
        assert(group(m3, k).results.contains(s));
        assert(group(m, k).results.contains(s));
    }
    assert forall|p: Tok| #[trigger] m3.parents.contains_key(p) implies ({
        let g = group(m3, (n.key)(p));
        &&& g.open.contains(p) && g.results.len() > 0 ==> !(n.pass)(p)
        &&& n.exists ==> (m3.parents[p].passed is Some <==> !g.open.contains(p))
        &&& n.exists && !g.open.contains(p) ==> (n.pass)(p)
        &&& !n.exists ==> (m3.parents[p].passed is Some <==> g.open.contains(p) && (n.pass)(p))
    }) by {
        let k = (n.key)(p);
        assert(m2.parents.contains_key(p));
        assert(m.parents.contains_key(p));
        assert(passed(m3, p) == m3.parents[p].passed);
        assert(passed(m, p) == m.parents[p].passed);
        if among(order, len, p) {
            let j = choose|j: int| 0 <= j < len && #[trigger] order[j] == p;
            assert(order.contains(p));
            assert(released.contains(p));
            assert(group(m, k).held.contains(p));
            assert(!group(m, k).open.contains(p));
            assert(m2.parents.contains_key(order[j]));
        } else {
            assert(!order.contains(p));
            assert(passed(m3, p) == passed(m2, p));
            assert(group(m3, k).open.contains(p) <==> group(m, k).open.contains(p));
        }
    }
    assert forall|p: Tok, pt: Tok| #[trigger] signals.contains(Signal::Propagate(p, pt)) <==> passed(
        m,
        p,
    ) is None && passed(m3, p) == Some(pt) by {
        let s = Signal::Propagate(p, pt);
        if signals.contains(s) {
            let j = choose|j: int| 0 <= j < len && #[trigger] settles(n, m2, order[j], pts, s);
            assert(order[j] == p);
            assert(order.contains(p));
        }
        if passed(m, p) is None && passed(m3, p) == Some(pt) {
            assert(m3.parents.contains_key(p));
            assert(among(order, len, p));
            let j = choose|j: int| 0 <= j < len && #[trigger] order[j] == p;
            assert(m2.parents.contains_key(order[j]));
            assert(settles(n, m2, order[j], pts, s));
        }
    }
    assert forall|p: Tok, pt: Tok| #[trigger] signals.contains(Signal::Retract(p, pt)) <==> passed(
        m,
        p,
    ) == Some(pt) && passed(m3, p) is None && m3.parents.contains_key(p) by {
        let s = Signal::Retract(p, pt);
        if signals.contains(s) {
            let j = choose|j: int| 0 <= j < len && #[trigger] settles(n, m2, order[j], pts, s);
            assert(order[j] == p);
            assert(order.contains(p));
        }
        if passed(m, p) == Some(pt) && passed(m3, p) is None && m3.parents.contains_key(p) {
            assert(among(order, len, p));
            let j = choose|j: int| 0 <= j < len && #[trigger] order[j] == p;
            assert(order.contains(p));
            assert(m2.parents.contains_key(order[j]));
            assert(settles(n, m2, order[j], pts, s));
        }
    }
    assert forall|p: Tok| passed(m, p) is Some && #[trigger] passed(m3, p) is Some implies passed(
        m3,
        p,
    ) == passed(m, p) by {
        assert(m3.parents.contains_key(p));
        if among(order, len, p) {
            let j = choose|j: int| 0 <= j < len && #[trigger] order[j] == p;
            assert(order.contains(p));
            assert(m2.parents.contains_key(order[j]));
        }
    }
}

// ---------------------------------------------------------------------------
// Any sequence of operations
// ---------------------------------------------------------------------------
pub enum Op {
    Left(Tok),
    /// A new result, with what `add_result` returns.
    Right(Tok, Seq<Tok>),
    /// The results and parent tokens that go, and the order of settlement.
    Retract(Seq<Tok>, Seq<Tok>, Seq<Tok>),
}

/// The ground truth: the parent tokens and results that the node has seen and
/// that have not gone.
pub struct Truth {
    pub parents: Set<Tok>,
    pub results: Set<Tok>,
}

pub open spec fn step(n: Node, m: NccMem, op: Op, pts: spec_fn(Tok) -> Tok) -> (NccMem, Seq<Signal>) {
    match op {
        Op::Left(p) => left_activate(n, m, p, pts(p)),
        Op::Right(r, offered) => right_activate(n, m, r, offered, pts),
        Op::Retract(results, gone, order) => retract(n, m, results, gone, order, pts),
    }
}

pub open spec fn truth_step(t: Truth, op: Op) -> Truth {
    match op {
        Op::Left(p) => Truth { parents: t.parents.insert(p), ..t },
        Op::Right(r, _) => Truth { results: t.results.insert(r), ..t },
        Op::Retract(results, gone, _) => Truth {
            parents: t.parents.difference(gone.to_set()),
            results: t.results.difference(results.to_set()),
        },
    }
}

/// The caller protocol of one operation.
pub open spec fn admissible(n: Node, m: NccMem, op: Op) -> bool {
    match op {
        Op::Left(p) => !m.parents.contains_key(p) && m.next_rank < MAX_TOKEN_COUNTER,
        Op::Right(r, offered) => newest_first(add_result(m, (n.key)(r), r), (n.key)(r), offered),
        Op::Retract(results, _, order) => order.no_duplicates() && forall|p: Tok| #[trigger]
            order.contains(p) <==> withdraw(n, m, results).1.contains(p),
    }
}

pub open spec fn run(n: Node, ops: Seq<Op>, pts: spec_fn(Tok) -> Tok) -> (NccMem, Truth)
    decreases ops.len(),
{
    if ops.len() == 0 {
        (new_mem(), Truth { parents: Set::empty(), results: Set::empty() })
    } else {
        let (m, t) = run(n, ops.drop_last(), pts);
        (step(n, m, ops.last(), pts).0, truth_step(t, ops.last()))
    }
}

pub open spec fn all_admissible(n: Node, ops: Seq<Op>, pts: spec_fn(Tok) -> Tok) -> bool
    decreases ops.len(),
{
    ops.len() == 0 || (all_admissible(n, ops.drop_last(), pts) && admissible(
        n,
        run(n, ops.drop_last(), pts).0,
        ops.last(),
    ))
}

/// Whether a parent token should pass, from the ground truth alone.
pub open spec fn truth_passes(n: Node, t: Truth, p: Tok) -> bool {
    (n.pass)(p) && (exists|r: Tok| #[trigger] t.results.contains(r) && (n.key)(r) == (n.key)(p))
        == n.exists
}

pub open spec fn represents(n: Node, m: NccMem, t: Truth) -> bool {
    &&& m.parents.dom() == t.parents
    &&& forall|r: Tok| #[trigger] t.results.contains(r) <==> group(m, (n.key)(r)).results.contains(r)
}

/// After any admissible sequence of operations, the memory is consistent, and a
/// parent token has a pass-through exactly if it should. The last operation has
/// signalled exactly the changes.
pub proof fn theorem_node_sequences(n: Node, ops: Seq<Op>, pts: spec_fn(Tok) -> Tok)
    requires
        all_admissible(n, ops, pts),
    ensures
        ({
            let (m, t) = run(n, ops, pts);
            &&& node_inv(n, m, Set::empty())
            &&& represents(n, m, t)
            &&& validate_consistency(m)
            &&& forall|p: Tok| #[trigger]
                t.parents.contains(p) ==> (passed(m, p) is Some <==> truth_passes(n, t, p))
            &&& ops.len() > 0 ==> signals_exact(
                run(n, ops.drop_last(), pts).0,
                m,
                step(n, run(n, ops.drop_last(), pts).0, ops.last(), pts).1,
            )
        }),
    decreases ops.len(),
{
    let (m, t) = run(n, ops, pts);
    if ops.len() == 0 {
        lemma_new(m, n.key);
        assert(m.parents.dom() =~= t.parents);
    } else {
        theorem_node_sequences(n, ops.drop_last(), pts);
        let (m0, t0) = run(n, ops.drop_last(), pts);
        match ops.last() {
            Op::Left(p) => {
                lemma_left_activate(n, m0, p, pts(p));
            },
            Op::Right(r, offered) => {
                lemma_right_activate(n, m0, r, offered, pts);
            },
            Op::Retract(results, gone, order) => {
                lemma_retract(n, m0, results, gone, order, pts);
            },
        }
        assert(m.parents.dom() =~= t.parents);
    }
    lemma_inv_implies_validate(m, n.key);
    lemma_node_inv_decides(n, m);
    assert forall|p: Tok| #[trigger] t.parents.contains(p) implies (passed(m, p) is Some
        <==> truth_passes(n, t, p)) by {
        let k = (n.key)(p);
        let some = exists|r: Tok| #[trigger] t.results.contains(r) && (n.key)(r) == k;
        assert(m.parents.contains_key(p));
        if group(m, k).results.len() > 0 {
            let r = group(m, k).results[0];
            assert(group(m, k).results.contains(r));
            assert(t.results.contains(r));
        }
        if some {
            let r = choose|r: Tok| #[trigger] t.results.contains(r) && (n.key)(r) == k;
            assert(group(m, k).results.contains(r));
        }
        assert(some == (group(m, k).results.len() > 0));
    }
}

// ---------------------------------------------------------------------------
// What counts towards the limit on partial matches
// ---------------------------------------------------------------------------
/// Models `NccMemory::has_result` (ncc.rs:628). A result that `gone` lists in
/// production has left `results` here.
pub open spec fn has_result(m: NccMem, k: Key, r: Tok) -> bool {
    m.groups.contains_key(k) && m.groups[k].results.contains(r)
}

/// What the calls of `unlist_result` (rete/ncc.rs:205) for `results` release, each of
/// which production makes before it withdraws the result:
/// one for each that the memory still has at that time.
pub open spec fn released_for_results(n: Node, m: NccMem, results: Seq<Tok>) -> nat
    decreases results.len(),
{
    if results.len() == 0 {
        0
    } else {
        let front = results.drop_last();
        let r = results.last();
        released_for_results(n, m, front) + (if has_result(withdraw(n, m, front).0, (n.key)(r), r) {
            1nat
        } else {
            0nat
        })
    }
}

/// What `cleanup_negative_memories_for_token` (rete.rs:2265) releases for `gone`: one
/// for each that has entered the node and has not left it.
pub open spec fn released_for_parents(n: Node, m: NccMem, gone: Seq<Tok>) -> nat
    decreases gone.len(),
{
    if gone.len() == 0 {
        0
    } else {
        let front = gone.drop_last();
        released_for_parents(n, m, front) + (if drop_parents(n, m, front).parents.contains_key(
            gone.last(),
        ) {
            1nat
        } else {
            0nat
        })
    }
}

/// The share of the node in `ReteNetwork::listed_facts`. `ncc_left_activate` and
/// `ncc_right_activate` add one before the token enters the memory. Nothing is
/// added or released when a result hands over what it held.
pub open spec fn counted(n: Node, ops: Seq<Op>, pts: spec_fn(Tok) -> Tok) -> int
    decreases ops.len(),
{
    if ops.len() == 0 {
        0
    } else {
        let before = counted(n, ops.drop_last(), pts);
        let m = run(n, ops.drop_last(), pts).0;
        match ops.last() {
            Op::Left(_) => before + 1,
            Op::Right(_, _) => before + 1,
            Op::Retract(results, gone, _) => before - released_for_results(n, m, results)
                - released_for_parents(n, withdraw(n, m, results).0, gone),
        }
    }
}

/// A result is added only once.
pub open spec fn results_are_new(n: Node, ops: Seq<Op>, pts: spec_fn(Tok) -> Tok) -> bool
    decreases ops.len(),
{
    ops.len() == 0 || (results_are_new(n, ops.drop_last(), pts) && match ops.last() {
        Op::Right(r, _) => !run(n, ops.drop_last(), pts).1.results.contains(r),
        _ => true,
    })
}

pub proof fn lemma_released_for_results(n: Node, m: NccMem, all: Set<Tok>, results: Seq<Tok>)
    requires
        node_inv(n, m, Set::empty()),
        forall|r: Tok| #[trigger] all.contains(r) <==> group(m, (n.key)(r)).results.contains(r),
    ensures
        all.difference(results.to_set()).len() + released_for_results(n, m, results) == all.len(),
    decreases results.len(),
{
    if results.len() == 0 {
        assert(all.difference(results.to_set()) =~= all);
    } else {
        let front = results.drop_last();
        let r = results.last();
        let left = all.difference(front.to_set());
        lemma_released_for_results(n, m, all, front);
        lemma_withdraw(n, m, front);
        let m1 = withdraw(n, m, front).0;
        assert(left.contains(r) <==> has_result(m1, (n.key)(r), r)) by {
            assert(group(m1, (n.key)(r)).results.contains(r) <==> (group(
                m,
                (n.key)(r),
            ).results.contains(r) && !front.contains(r)));
        }
        assert(results =~= front.push(r));
        lemma_push_contains(front, r);
        assert(all.difference(results.to_set()) =~= left.remove(r));
    }
}

pub proof fn lemma_released_for_parents(n: Node, m: NccMem, pending: Set<Tok>, gone: Seq<Tok>)
    requires
        inv(m, n.key, pending),
    ensures
        m.parents.dom().difference(gone.to_set()).len() + released_for_parents(n, m, gone)
            == m.parents.dom().len(),
    decreases gone.len(),
{
    let all = m.parents.dom();
    if gone.len() == 0 {
        assert(all.difference(gone.to_set()) =~= all);
    } else {
        let front = gone.drop_last();
        let p = gone.last();
        let left = all.difference(front.to_set());
        lemma_released_for_parents(n, m, pending, front);
        lemma_drop_parents(n, m, pending, front);
        assert(left.contains(p) <==> drop_parents(n, m, front).parents.contains_key(p));
        assert(gone =~= front.push(p));
        lemma_push_contains(front, p);
        assert(all.difference(gone.to_set()) =~= left.remove(p));
    }
}

/// The count is the number of parent tokens and results in the memory, whichever
/// result holds a parent token and however often it has changed. That is
/// `NccMemory::listed_matches` (ncc.rs:634), with which `validate_consistency` of the
/// network compares the count: `represents` says that the memory has these tokens,
/// and every result is in one group (`validate_consistency`).
pub proof fn theorem_counted(n: Node, ops: Seq<Op>, pts: spec_fn(Tok) -> Tok)
    requires
        all_admissible(n, ops, pts),
        results_are_new(n, ops, pts),
    ensures
        ({
            let (m, t) = run(n, ops, pts);
            &&& represents(n, m, t)
            &&& counted(n, ops, pts) == t.parents.len() + t.results.len()
        }),
    decreases ops.len(),
{
    theorem_node_sequences(n, ops, pts);
    if ops.len() > 0 {
        theorem_counted(n, ops.drop_last(), pts);
        theorem_node_sequences(n, ops.drop_last(), pts);
        let (m, t) = run(n, ops.drop_last(), pts);
        match ops.last() {
            Op::Left(p) => {
                assert(!t.parents.contains(p));
            },
            Op::Right(r, _) => {},
            Op::Retract(results, gone, _) => {
                lemma_released_for_results(n, m, t.results, results);
                lemma_withdraw(n, m, results);
                lemma_withdraw_inv(n, m, results);
                let (m1, released) = withdraw(n, m, results);
                assert(m1.parents.dom() =~= t.parents);
                lemma_released_for_parents(n, m1, released.to_set(), gone);
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Witnesses: the preconditions can be met, and the signals are as expected
// ---------------------------------------------------------------------------
/// The unit test `tokens_leave_the_oldest_result_last_held_first` (ncc.rs:830):
/// the oldest result holds 1 and 2; without it, the next one holds 2 and then 1;
/// without that one too, both are open.
pub proof fn example_release_order()
{
    let key = |t: Tok| 0int;
    let none = Set::<Tok>::empty();
    let m0 = add_result(new_mem(), 0, 10);
    let m1 = hold(enter(m0, 0, 1).0, 0, 1);
    let m2 = hold(enter(m1, 0, 2).0, 0, 2);
    let m3 = add_result(m2, 0, 11);
    let g = group(m3, 0);
    assert(group(m0, 0).results =~= seq![10u64]);
    assert(group(enter(m0, 0, 1).0, 0).open =~= seq![1u64]);
    assert(group(enter(m0, 0, 1).0, 0).open[0] == 1);
    assert(group(m1, 0).held =~= seq![1u64]);
    assert(group(m1, 0).open =~= Seq::<Tok>::empty());
    assert(group(enter(m1, 0, 2).0, 0).open =~= seq![2u64]);
    assert(group(enter(m1, 0, 2).0, 0).open[0] == 2);
    assert(!group(m1, 0).held.contains(2));
    assert(group(m2, 0).held =~= seq![1u64, 2]);
    assert(group(m2, 0).open =~= Seq::<Tok>::empty());
    assert(!group(m2, 0).results.contains(11));
    assert(g.results =~= seq![10u64, 11]);
    assert(g.held =~= seq![1u64, 2]);
    let (m4, released) = remove_result(m3, 0, 10);
    assert(g.results[0] == 10 && g.results.contains(10));
    assert(g.results.index_of(10) == 0);
    assert(released =~= seq![2u64, 1]);
    assert(group(m4, 0).results =~= seq![11u64]);
    let (m5, held) = release(m4, 0, 2);
    assert(held);
    assert(group(m5, 0).held =~= seq![2u64]);
    let (m6, held) = release(m5, 0, 1);
    assert(held);
    assert(!group(m5, 0).held.contains(1));
    assert(group(m6, 0).held =~= seq![2u64, 1]);
    let (m7, released) = remove_result(m6, 0, 11);
    assert(group(m6, 0).results =~= seq![11u64]);
    assert(group(m6, 0).results[0] == 11 && group(m6, 0).results.contains(11));
    assert(released =~= seq![1u64, 2]);
    assert(group(m7, 0).results =~= Seq::<Tok>::empty());
    assert(!release(m7, 0, 1).1);
}

/// A result of a `not` group blocks both matches of the group, the newer one first,
/// and lets go of them in the opposite order. A match of another group is not
/// concerned.
pub proof fn example_node_scenario()
{
    let n = Node {
        exists: false,
        leading: false,
        key: |t: Tok| if t == 3 { 1int } else { 0int },
        pass: |t: Tok| true,
    };
    let pts = |t: Tok| (t + 100) as u64;
    let left = seq![Op::Left(1), Op::Left(2), Op::Left(3)];
    let blocked = left.push(Op::Right(10, seq![2, 1]));
    lemma_example_left(n, pts);
    let m3 = run(n, left, pts).0;
    // The result.
    assert(blocked.drop_last() =~= left);
    let r1 = add_result(m3, 0, 10);
    assert(group(r1, 0).open =~= seq![1u64, 2]);
    assert(newest_first(r1, 0, seq![2, 1])) by {
        let offered = seq![2u64, 1];
        assert(offered[0] == 2 && offered[1] == 1);
        assert(group(r1, 0).open[0] == 1 && group(r1, 0).open[1] == 2);
        assert forall|p: Tok| #[trigger] offered.contains(p) <==> group(r1, 0).open.contains(p) by {
            if p == 1 || p == 2 {
                assert(offered.contains(1) && offered.contains(2));
            }
        }
    }
    assert(all_admissible(n, blocked, pts));
    theorem_node_sequences(n, blocked, pts);
    let (m4, t4) = run(n, blocked, pts);
    let t3 = run(n, left, pts).1;
    assert(t4 == truth_step(t3, Op::Right(10, seq![2, 1])));
    assert(t4.results =~= set![10u64]);
    assert(t4.results.contains(10));
    assert(t4.parents.contains(1) && t4.parents.contains(2) && t4.parents.contains(3));
    let signals = step(n, m3, Op::Right(10, seq![2, 1]), pts).1;
    assert(signals.contains(Signal::Retract(1, 101)));
    assert(signals.contains(Signal::Retract(2, 102)));
    assert(passed(m4, 3) is Some) by {
        assert(!(exists|r: Tok| #[trigger] t4.results.contains(r) && (n.key)(r) == 1));
    }
}

pub proof fn lemma_example_left(n: Node, pts: spec_fn(Tok) -> Tok)
    requires
        !n.exists,
        n.key == (|t: Tok| if t == 3 { 1int } else { 0int }),
        n.pass == (|t: Tok| true),
        pts == (|t: Tok| (t + 100) as u64),
    ensures
        ({
            let left = seq![Op::Left(1), Op::Left(2), Op::Left(3)];
            let m = run(n, left, pts).0;
            &&& all_admissible(n, left, pts)
            &&& group(m, 0) == Group { results: Seq::empty(), held: Seq::empty(), open: seq![1, 2] }
            &&& m.parents.contains_key(1) && m.parents.contains_key(2)
            &&& m.parents[1].rank == 0 && m.parents[2].rank == 1
            &&& passed(m, 1) == Some(101u64) && passed(m, 2) == Some(102u64)
            &&& run(n, left, pts).1.parents == set![1u64, 2, 3]
            &&& run(n, left, pts).1.results == Set::<Tok>::empty()
        }),
{
    let left = seq![Op::Left(1), Op::Left(2), Op::Left(3)];
    let one = seq![Op::Left(1)];
    let two = seq![Op::Left(1), Op::Left(2)];
    assert(left.drop_last() =~= two);
    assert(two.drop_last() =~= one);
    assert(one.drop_last() =~= Seq::<Op>::empty());
    reveal_with_fuel(run, 5);
    reveal_with_fuel(all_admissible, 5);
    let m0 = new_mem();
    let m1 = left_activate(n, m0, 1, 101).0;
    let m2 = left_activate(n, m1, 2, 102).0;
    let m3 = left_activate(n, m2, 3, 103).0;
    assert(run(n, one, pts).0 == m1);
    assert(run(n, two, pts).0 == m2);
    assert(run(n, left, pts).0 == m3);
    assert(group(m1, 0).open =~= seq![1u64]);
    assert(group(m1, 0).open[0] == 1);
    assert(!group(m1, 0).open.contains(2));
    assert(group(m2, 0).open =~= seq![1u64, 2]);
    assert(group(m3, 0) == group(m2, 0));
    assert(run(n, left, pts).1.parents =~= set![1u64, 2, 3]);
}

} // verus!
