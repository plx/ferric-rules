//! Verus model of `NccMemory` (crates/ferric-rules-core/src/ncc.rs) and of the
//! node protocol around it (crates/ferric-rules-core/src/rete/ncc.rs).
//!
//! What is proved (unbounded: any number of groups, parent tokens and subnetwork
//! results, any history of operations):
//!
//! 1. `new` and `clear` establish `validate_consistency`. `enter`, `add_result`,
//!    `hold`, `set_passed`, `take_passed` and `remove_parent` preserve it. So does
//!    `remove_result` followed by a `release` or `remove_parent` of every parent
//!    token that it returns, in any order and with any number of removed results
//!    in between: `inv(m, key, pending)` describes the states in between, where the
//!    `pending` parent tokens are in no group.
//! 2. Who holds whom: a parent token is held only while its group has a result.
//!    Removing a result releases parent tokens exactly if it is the oldest of its
//!    group and holds some, and then all of them, the last one held first.
//!    `release` lets the next result hold a parent token if there is one, and
//!    otherwise opens it.
//! 3. Chronology: ranks are unique and grow with every `enter`, so that the order
//!    in which `add_result` offers open parent tokens is the reverse of their
//!    arrival.
//! 4. `remove_parent` removes every trace of the token and changes nothing else.
//! 5. The node (`theorem_node_sequences`): after any sequence of left activations,
//!    right activations and retractions, a parent token has a pass-through exactly
//!    if its test CEs hold and its group has no result (`not`), or has one
//!    (`exists`). Each operation emits `Propagate` exactly for the parent tokens
//!    that begin to pass, and `Retract` with the recorded pass-through exactly for
//!    those that stay and no longer pass.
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
//!   `next_rank` is a `u64` whose `+ 1` is proved not to overflow below the bound
//!   that `validate_consistency` checks. The `id` field and error strings are
//!   omitted.
//! * A test CE behind the condition is a fixed predicate `pass` on parent tokens.
//!   In production, `may_pass` asks the host, whose answer can change with a
//!   global or a queried fact, and which can stop the drive because of an error.
//! * Signals stand for `pass_on` and `retract_token_cascade`, whose downstream
//!   effects are assumed not to touch the same node within one operation (true for
//!   an acyclic network). `right_activate` nevertheless asks again whether a token
//!   is open, as production does.
//!
//! Caller protocol (preconditions, enforced by `NetworkDrive`):
//! * Every operation gets the group key of its token (`ncc_entry`, rete/ncc.rs),
//!   and that never changes for a token: `key` is a function of the token here.
//! * A parent token enters once, and a result is added once. A token is never
//!   both, because only results come from the subnetwork's last node.
//! * `retract_fact` and `retract_token_cascade` (rete/retract.rs) work in three
//!   steps, which `retract` models: withdraw all results that go, remove the parent
//!   tokens that go, and settle what the results held.
//!
//! Known gaps: model fidelity is checked by review (each spec function cites its
//! production function and mirrors its branches), not mechanically. The order in
//! which `retract` settles the releases of several results, across nodes
//! (`TransitionKey`, rete/retract.rs), is an input here. The bounded Kani harnesses
//! in crates/ferric-rules-core/src/ncc/kani_proofs.rs exercise the production code
//! itself.
use vstd::prelude::*;

verus! {

/// Models `TokenId` (crates/ferric-rules-core/src/token.rs:20).
pub type Tok = u64;

/// Models `NccGroupKey` (crates/ferric-rules-core/src/ncc.rs:45).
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
/// Models `struct NccParent` (ncc.rs:69).
pub struct Parent {
    pub rank: u64,
    pub passed: Option<Tok>,
}

/// Models `struct NccGroup` (ncc.rs:79).
pub struct Group {
    /// Oldest first.
    pub results: Seq<Tok>,
    /// The first held first.
    pub held: Seq<Tok>,
    pub open: Seq<Tok>,
}

/// Models `struct NccMemory` (ncc.rs:99), without the `id` field.
pub struct NccMem {
    pub parents: Map<Tok, Parent>,
    pub groups: Map<Key, Group>,
    pub next_rank: u64,
}

pub open spec fn no_group() -> Group {
    Group { results: Seq::empty(), held: Seq::empty(), open: Seq::empty() }
}

/// Models `NccGroup::is_empty` (ncc.rs:89).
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

/// Models `NccMemory::validate_consistency` (ncc.rs:252); one conjunct per check.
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
    // `self.parents.contains_key(parent) && placed.insert(*parent)`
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
/// Models `NccMemory::new` (ncc.rs:111).
pub open spec fn new_mem() -> NccMem {
    NccMem { parents: Map::empty(), groups: Map::empty(), next_rank: 0 }
}

/// Models `NccMemory::clear` (ncc.rs:232).
pub open spec fn clear(m: NccMem) -> NccMem {
    NccMem { parents: Map::empty(), groups: Map::empty(), next_rank: 0 }
}

/// Models `NccMemory::enter` (ncc.rs:122): the memory and the number of results.
pub open spec fn enter(m: NccMem, k: Key, p: Tok) -> (NccMem, nat) {
    let m1 = NccMem {
        parents: m.parents.insert(p, Parent { rank: m.next_rank, passed: None }),
        next_rank: (m.next_rank + 1) as u64,
        ..m
    };
    let g = group(m, k);
    (put(m1, k, Group { open: os_insert(g.open, p), ..g }), g.results.len())
}

/// Models `NccMemory::add_result` (ncc.rs:139); [`newest_first`] is what it returns.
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

/// Models `NccMemory::is_open` (ncc.rs:151).
pub open spec fn is_open(m: NccMem, k: Key, p: Tok) -> bool {
    m.groups.contains_key(k) && m.groups[k].open.contains(p)
}

/// Models `NccMemory::hold` (ncc.rs:158).
pub open spec fn hold(m: NccMem, k: Key, p: Tok) -> NccMem {
    if m.groups.contains_key(k) && m.groups[k].results.len() > 0 && m.groups[k].open.contains(p) {
        let g = m.groups[k];
        put(m, k, Group { open: os_remove(g.open, p), held: os_insert(g.held, p), ..g })
    } else {
        m
    }
}

/// Models `NccMemory::remove_result` (ncc.rs:169).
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

/// Models `NccMemory::release` (ncc.rs:188).
pub open spec fn release(m: NccMem, k: Key, p: Tok) -> (NccMem, bool) {
    let g = group(m, k);
    if g.results.len() > 0 {
        (put(m, k, Group { held: os_insert(g.held, p), ..g }), true)
    } else {
        (put(m, k, Group { open: os_insert(g.open, p), ..g }), false)
    }
}

/// Models `NccMemory::set_passed` (ncc.rs:200).
pub open spec fn set_passed(m: NccMem, p: Tok, passed: Tok) -> NccMem {
    if m.parents.contains_key(p) {
        let parent = Parent { passed: Some(passed), ..m.parents[p] };
        NccMem { parents: m.parents.insert(p, parent), ..m }
    } else {
        m
    }
}

/// Models `NccMemory::passed` (ncc.rs:208).
pub open spec fn passed(m: NccMem, p: Tok) -> Option<Tok> {
    if m.parents.contains_key(p) {
        m.parents[p].passed
    } else {
        None
    }
}

/// Models `NccMemory::take_passed` (ncc.rs:213), whose result is [`passed`].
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

/// Models `NccMemory::remove_parent` (ncc.rs:218).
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
    /// The group key of each token (`group_key`, rete/ncc.rs:14).
    pub key: spec_fn(Tok) -> Key,
    /// Whether the test CEs behind the condition hold (`may_pass`).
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

/// Models `ncc_left_activate` (rete/ncc.rs:50). The loop over the results repeats
/// a test with a fixed answer here, so its first round decides.
pub open spec fn left_activate(n: Node, m: NccMem, p: Tok, pt: Tok) -> (NccMem, Seq<Signal>) {
    let k = (n.key)(p);
    let (m1, results) = enter(m, k, p);
    if !n.exists {
        if results > 0 {
            (hold(m1, k, p), Seq::empty())
        } else if (n.pass)(p) {
            pass_on(m1, p, pt)
        } else {
            (m1, Seq::empty())
        }
    } else if results > 0 && (n.pass)(p) {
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
    let (m1, results) = enter(m, k, p);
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
    assert(group(m1, k).results.len() == results);
    if results > 0 {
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

/// Models the loop of `ncc_right_activate` (rete/ncc.rs:79) over the first `i`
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

/// Models `ncc_right_activate` (rete/ncc.rs:79), where `add_result` returned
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

/// Models the loop of `withdraw_results` (rete/retract.rs:184) over one node: the
/// parent tokens that the removed results held, in the order of these.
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

/// Models the removal of parent tokens by `remove_tokens` (rete/retract.rs:166).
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

/// Models `settle_release` (rete/ncc.rs:118) for the first `i` of `released`.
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
// Witnesses: the preconditions can be met, and the signals are as expected
// ---------------------------------------------------------------------------
/// The unit test `tokens_leave_the_oldest_result_last_held_first` (ncc.rs:341):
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
