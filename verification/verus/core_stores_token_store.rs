//! Verus model of `TokenStore` (crates/ferric-rules-core/src/token.rs).
//!
//! What is proved (unbounded: any number of tokens, any tree shape, any
//! hash-set iteration order):
//!
//! * `StoreModel::wf` is an invariant strictly stronger than the production
//!   `validate_consistency` checks (`lemma_wf_implies_validate`): it adds the
//!   reverse direction of both indexes (every indexed token really carries
//!   that fact / that parent) and ghost acyclicity data.
//! * `insert` and `insert_sequence_match` preserve `wf` under a caller
//!   contract (fresh id; a parent, if any, is live; sequence matches carry a
//!   fact), and their `debug_assert!(inserted)` checks hold. The contract is
//!   an assumption: `TokenStore::insert` neither documents nor enforces a
//!   live parent (inserting a child of a removed parent creates a
//!   `parent_to_children` entry for a dead key, which
//!   `validate_consistency` rejects), and that every caller in rete.rs
//!   respects it is not verified here.
//! * `remove` preserves `wf` for every id (live or not), returns the token
//!   exactly when the id was live, removes exactly that token, and leaves
//!   every other token unchanged.
//! * `collect_subtree(root)`, for a live root, terminates and lists the tokens
//!   whose live parent chain contains the root, each once and after its parent.
//! * `remove_cascade(root)`, for a live root,
//!   - removes exactly the set `R` of tokens that is the least set containing
//!     `root` and closed under "is a child of" in the pre-state (that is,
//!     exactly the descendants of `root`): `root ∈ R`, every pre-state child
//!     of a member of `R` is in `R`, every member other than `root` has its
//!     parent in `R`, and `R ⊆ X` for every child-closed `X` containing root;
//!   - returns each removed token exactly once, paired with its pre-state
//!     value; leaves all other tokens untouched; and preserves `wf`.
//! * Fact retraction as performed by `NetworkDrive::retract_fact`
//!   (crates/ferric-rules-core/src/rete/retract.rs:106 fn withdraw_fact:
//!   `tokens_containing`, then `retraction_roots`, then the subtree of each root,
//!   in any order, then the removal of all their tokens): the subtrees have no
//!   token in common, `wf` is preserved, every removed token is reported once
//!   with its pre-state value, and the removed tokens are exactly the live
//!   tokens whose live parent chain (including the token itself) contains a
//!   token holding the retracted fact (`lemma_retract_fact`).
//! * `retraction_roots` (its outer loop over the affected set in any
//!   hash-set order, with the parent walk as `has_affected_ancestor`)
//!   returns a duplicate-free enumeration of exactly the affected tokens
//!   with no affected ancestor (`lemma_retraction_roots`); composed with the
//!   previous item, `lemma_retract_fact_end_to_end` covers
//!   `tokens_containing` + `retraction_roots` + subtrees for every hash-set
//!   order of both sets.
//! * `collect_all_facts(t)` (both loops: the parent walk that pushes every
//!   visited id, including a dangling one, and the reversed scan) returns
//!   exactly the facts of the live tokens on the parent chain of `t`, root
//!   first, skipping pass-through tokens, for any id and any well-formed
//!   store, including orphans left by non-cascading `remove`
//!   (`lemma_collect_all_facts` against the independent recursive
//!   specification `chain_facts`; `lemma_chain_facts_members` gives the
//!   membership form in terms of `reaches`).
//!
//! Trusted base and abstractions:
//!
//! * `SlotMap<TokenId, Token>` is modelled as `Map<T, TokenModel<T, F>>`; the
//!   slot map's key freshness is the precondition `!issued.contains(id)` of
//!   `insert` (slotmap returns a key never returned before, modulo version
//!   wrap-around after 2^31 reuses of one slot, which is not modelled).
//! * `FxHashMap<_, FxHashSet<TokenId>>` indexes are modelled as
//!   `Map<_, Set<T>>`; `HashSet::is_empty` as `len() == 0`.
//! * `sequence_matches` is modelled by its key set (the lengths payload is
//!   never inspected by the store).
//! * `values` and `owner_node` are omitted: no modelled operation reads them. So is
//!   `entries`, from which `remove` only takes the ones of the removed token.
//!   `TokenStore::value`, which finds a value in the token or one above it, is
//!   not modelled.
//! * The order in which `subtree.extend(self.children(id))` visits children is
//!   an arbitrary duplicate-free enumeration `order(parent, children)` of the
//!   set; every theorem holds for every such enumeration. `collect_subtree`
//!   appends to the vector of its caller; that is modelled as concatenation.
//! * Ghost fields `issued`, `rank`, `next_rank` record every id ever issued
//!   and an insertion rank; they express the acyclicity that the production
//!   store inherits from inserting parents before children. For live tokens
//!   the ranks are in the order of the `births` of production, whose clock (`tick`)
//!   also gives numbers to `entries`. The checks of both in `validate_consistency`
//!   are not modelled.
//! * `Vec` / `SmallVec` result buffers are `Seq`s. Iteration over
//!   a `HashSet` (`for &token_id in affected` in `retraction_roots`) is an
//!   arbitrary duplicate-free enumeration of the set (`affected_order`);
//!   `lemma_retract_fact` alone takes any duplicate-free enumeration of
//!   `root_set` as the roots.
//! * The `while` parent walks (in `retraction_roots` and
//!   `collect_all_facts`) are modelled as recursive spec functions that
//!   follow the loop body branch by branch; they terminate because ranks
//!   strictly decrease along live parent links.
//!
//! Known gaps: `clear` is trivial and not modelled; the rest of
//! `NetworkDrive::retract_fact` (alpha memories, agenda, negative/NCC
//! bookkeeping) is outside this model; whether every `TokenStore::insert`
//! call in rete.rs satisfies `insert_pre` (fresh id; parent live) is not
//! verified here. No TRUSTED glue, `assume`, `admit` or `external_body` is
//! used.
use vstd::prelude::*;

verus! {

broadcast use {vstd::set::group_set_lemmas, vstd::map::group_map_lemmas};

/// Models `Token` (crates/ferric-rules-core/src/token.rs:35), keeping the
/// two fields the store reads.
pub struct TokenModel<T, F> {
    pub fact: Option<F>,
    pub parent: Option<T>,
}

/// Models `TokenStore` (crates/ferric-rules-core/src/token.rs:200) plus ghost
/// fields `issued`, `rank`, `next_rank`.
pub struct StoreModel<T, F> {
    pub tokens: Map<T, TokenModel<T, F>>,
    pub sequence_matches: Set<T>,
    pub fact_to_tokens: Map<F, Set<T>>,
    pub parent_to_children: Map<T, Set<T>>,
    pub issued: Set<T>,
    pub rank: Map<T, nat>,
    pub next_rank: nat,
}

/// `order` lists the members of each set, each once, in any order.
pub open spec fn enumerates<T>(order: spec_fn(T, Set<T>) -> Seq<T>) -> bool {
    &&& forall|p: T, s: Set<T>| (#[trigger] order(p, s)).no_duplicates()
    &&& forall|p: T, s: Set<T>, c: T| #[trigger] order(p, s).contains(c) <==> s.contains(c)
}

/// Remove `id` from the set stored under `key`, dropping the entry when the
/// set becomes empty (the `get_mut` / `remove` / `is_empty` / `remove`
/// pattern used twice in crates/ferric-rules-core/src/token.rs:328 fn remove).
pub open spec fn remove_from_index<K, T>(index: Map<K, Set<T>>, key: K, id: T) -> Map<K, Set<T>> {
    if index.contains_key(key) {
        let set = index[key].remove(id);
        if set.len() == 0 {
            index.remove(key)
        } else {
            index.insert(key, set)
        }
    } else {
        index
    }
}

/// `index.entry(key).or_default().insert(id)`.
pub open spec fn add_to_index<K, T>(index: Map<K, Set<T>>, key: K, id: T) -> Map<K, Set<T>> {
    index.insert(
        key,
        if index.contains_key(key) {
            index[key]
        } else {
            Set::empty()
        }.insert(id),
    )
}

impl<T, F> StoreModel<T, F> {
    pub open spec fn parent_of(self, t: T) -> Option<T> {
        self.tokens[t].parent
    }

    /// The production checks of
    /// crates/ferric-rules-core/src/token.rs:562 fn validate_consistency.
    pub open spec fn validate(self) -> bool {
        // sequence match metadata references live tokens with a fact
        &&& forall|t: T| #[trigger]
            self.sequence_matches.contains(t) ==> self.tokens.contains_key(t) && self.tokens[t].fact is Some
        // 1. fact_to_tokens members exist
        &&& forall|f: F, t: T|
            #[trigger] self.fact_to_tokens.contains_key(f) && #[trigger] self.fact_to_tokens[f].contains(
                t,
            ) ==> self.tokens.contains_key(t)
        // 2. parent_to_children keys and members exist
        &&& forall|p: T| #[trigger] self.parent_to_children.contains_key(p) ==> self.tokens.contains_key(p)
        &&& forall|p: T, c: T|
            #[trigger] self.parent_to_children.contains_key(p)
                && #[trigger] self.parent_to_children[p].contains(c) ==> self.tokens.contains_key(c)
        // 3. every token's fact is indexed
        &&& forall|t: T| #[trigger]
            self.tokens.contains_key(t) && self.tokens[t].fact is Some ==> {
                &&& self.fact_to_tokens.contains_key(self.tokens[t].fact->0)
                &&& self.fact_to_tokens[self.tokens[t].fact->0].contains(t)
            }
        // 4. every token with a live parent is in its parent's children set
        &&& forall|t: T| #[trigger]
            self.tokens.contains_key(t) && self.tokens[t].parent is Some && self.tokens.contains_key(self.tokens[t].parent->0)
                ==> {
                &&& self.parent_to_children.contains_key(self.tokens[t].parent->0)
                &&& self.parent_to_children[self.tokens[t].parent->0].contains(t)
            }
        // 5. no empty sets
        &&& forall|f: F| #[trigger]
            self.fact_to_tokens.contains_key(f) ==> self.fact_to_tokens[f].len() > 0
        &&& forall|p: T| #[trigger]
            self.parent_to_children.contains_key(p) ==> self.parent_to_children[p].len() > 0
    }

    /// The model invariant: `validate` plus exact reverse indexes and ghost
    /// acyclicity.
    pub open spec fn wf(self) -> bool {
        &&& self.validate()
        // fact_to_tokens is exact
        &&& forall|f: F, t: T|
            #[trigger] self.fact_to_tokens.contains_key(f) && #[trigger] self.fact_to_tokens[f].contains(
                t,
            ) ==> self.tokens[t].fact == Some(f)
        // parent_to_children is exact
        &&& forall|p: T, c: T|
            #[trigger] self.parent_to_children.contains_key(p)
                && #[trigger] self.parent_to_children[p].contains(c) ==> self.tokens[c].parent
                == Some(p)
        // ghost: issued ids and insertion ranks (parents rank below children)
        &&& forall|t: T| #[trigger] self.tokens.contains_key(t) ==> self.issued.contains(t)
        &&& forall|t: T| #[trigger]
            self.tokens.contains_key(t) && self.tokens[t].parent is Some ==> {
                &&& self.issued.contains(self.tokens[t].parent->0)
                &&& self.rank[self.tokens[t].parent->0] < self.rank[t]
            }
        &&& forall|t: T| #[trigger]
            self.issued.contains(t) ==> self.rank.contains_key(t) && self.rank[t] < self.next_rank
    }

    // -----------------------------------------------------------------------
    // Operations
    // -----------------------------------------------------------------------
    /// Models crates/ferric-rules-core/src/token.rs:249 fn insert; `id` is the
    /// key returned by `self.tokens.insert(token)`.
    pub open spec fn insert(self, token: TokenModel<T, F>, id: T) -> Self {
        let tokens = self.tokens.insert(id, token);
        let fact_to_tokens = match token.fact {
            Some(fact_id) => add_to_index(self.fact_to_tokens, fact_id, id),
            None => self.fact_to_tokens,
        };
        let parent_to_children = match token.parent {
            Some(parent_id) => add_to_index(self.parent_to_children, parent_id, id),
            None => self.parent_to_children,
        };
        StoreModel {
            tokens,
            sequence_matches: self.sequence_matches,
            fact_to_tokens,
            parent_to_children,
            issued: self.issued.insert(id),
            rank: self.rank.insert(id, self.next_rank),
            next_rank: self.next_rank + 1,
        }
    }

    /// The two `debug_assert!(inserted, ..)` checks in `insert`.
    pub open spec fn insert_debug_asserts(self, token: TokenModel<T, F>, id: T) -> bool {
        &&& (token.fact is Some && self.fact_to_tokens.contains_key(token.fact->0))
            ==> !self.fact_to_tokens[token.fact->0].contains(id)
        &&& (token.parent is Some && self.parent_to_children.contains_key(token.parent->0))
            ==> !self.parent_to_children[token.parent->0].contains(id)
    }

    /// Caller contract for `insert`: slotmap key freshness, and a parent (if
    /// any) that is live. Assumed, not enforced by the production API (see
    /// the module documentation).
    pub open spec fn insert_pre(self, token: TokenModel<T, F>, id: T) -> bool {
        &&& !self.issued.contains(id)
        &&& token.parent is Some ==> self.tokens.contains_key(token.parent->0)
    }

    /// Models crates/ferric-rules-core/src/token.rs:306 fn insert_sequence_match.
    pub open spec fn insert_sequence_match(self, token: TokenModel<T, F>, id: T) -> Self {
        let inserted = self.insert(token, id);
        StoreModel { sequence_matches: inserted.sequence_matches.insert(id), ..inserted }
    }

    /// Models crates/ferric-rules-core/src/token.rs:328 fn remove.
    pub open spec fn remove(self, id: T) -> (Self, Option<TokenModel<T, F>>) {
        if !self.tokens.contains_key(id) {
            // `self.tokens.remove(id)?`
            (self, None)
        } else {
            let token = self.tokens[id];
            let tokens = self.tokens.remove(id);
            let sequence_matches = if !(self.sequence_matches.len() == 0) {
                self.sequence_matches.remove(id)
            } else {
                self.sequence_matches
            };
            let fact_to_tokens = match token.fact {
                Some(fact_id) => remove_from_index(self.fact_to_tokens, fact_id, id),
                None => self.fact_to_tokens,
            };
            let parent_to_children1 = match token.parent {
                Some(parent_id) => remove_from_index(self.parent_to_children, parent_id, id),
                None => self.parent_to_children,
            };
            // `self.parent_to_children.remove(&id)` orphans the children.
            let parent_to_children = parent_to_children1.remove(id);
            (
                StoreModel {
                    tokens,
                    sequence_matches,
                    fact_to_tokens,
                    parent_to_children,
                    issued: self.issued,
                    rank: self.rank,
                    next_rank: self.next_rank,
                },
                Some(token),
            )
        }
    }

    /// Models crates/ferric-rules-core/src/token.rs:491 fn children.
    pub open spec fn children(self, id: T, order: spec_fn(T, Set<T>) -> Seq<T>) -> Seq<T> {
        if self.parent_to_children.contains_key(id) {
            order(id, self.parent_to_children[id])
        } else {
            Seq::empty()
        }
    }

    /// The loop of crates/ferric-rules-core/src/token.rs:388 fn collect_subtree. The
    /// condition on the number of tokens is only there for termination: it never
    /// ends the loop (`lemma_subtree_loop`).
    pub open spec fn subtree_loop(
        self,
        subtree: Seq<T>,
        next: int,
        order: spec_fn(T, Set<T>) -> Seq<T>,
    ) -> Seq<T>
        decreases self.tokens.len() - next,
    {
        if next < 0 || next >= subtree.len() || next >= self.tokens.len() {
            subtree
        } else {
            let id = subtree[next];
            self.subtree_loop(subtree + self.children(id, order), next + 1, order)
        }
    }

    /// Models crates/ferric-rules-core/src/token.rs:388 fn collect_subtree, as far
    /// as what it appends.
    pub open spec fn collect_subtree(self, root: T, order: spec_fn(T, Set<T>) -> Seq<T>) -> Seq<T> {
        self.subtree_loop(seq![root], 0, order)
    }

    /// `for id in ids { self.remove(id) }`, with the tokens that were removed.
    pub open spec fn remove_all(self, ids: Seq<T>) -> (Self, Seq<(T, TokenModel<T, F>)>)
        decreases ids.len(),
    {
        if ids.len() == 0 {
            (self, Seq::empty())
        } else {
            let (before, removed) = self.remove_all(ids.drop_last());
            let (after, token) = before.remove(ids.last());
            (
                after,
                match token {
                    Some(token) => removed.push((ids.last(), token)),
                    None => removed,
                },
            )
        }
    }

    /// Models crates/ferric-rules-core/src/token.rs:372 fn remove_cascade.
    pub open spec fn remove_cascade(self, root: T, order: spec_fn(T, Set<T>) -> Seq<T>) -> (
        Self,
        Seq<(T, TokenModel<T, F>)>,
    ) {
        self.remove_all(self.collect_subtree(root, order))
    }

    /// `x` contains every pre-state child of each of its members.
    pub open spec fn child_closed(self, x: Set<T>) -> bool {
        forall|t: T, c: T|
            #![trigger x.contains(t), self.tokens[c]]
            x.contains(t) && self.tokens.contains_key(c) && self.tokens[c].parent == Some(t) ==> x.contains(c)
    }

    // -----------------------------------------------------------------------
    // Proofs
    // -----------------------------------------------------------------------
    pub proof fn lemma_wf_implies_validate(self)
        requires
            self.wf(),
        ensures
            self.validate(),
    {
    }

    pub proof fn lemma_insert(self, token: TokenModel<T, F>, id: T)
        requires
            self.wf(),
            self.insert_pre(token, id),
        ensures
            self.insert_debug_asserts(token, id),
            self.insert(token, id).wf(),
            self.insert(token, id).tokens == self.tokens.insert(id, token),
            token.fact is Some ==> self.insert_sequence_match(token, id).wf(),
    {
        let next = self.insert(token, id);
        assert(!self.tokens.contains_key(id));
        assert forall|t: T| #[trigger]
            next.tokens.contains_key(t) && next.tokens[t].parent is Some && next.tokens.contains_key(next.tokens[t].parent->0)
                implies {
            &&& next.parent_to_children.contains_key(next.tokens[t].parent->0)
            &&& next.parent_to_children[next.tokens[t].parent->0].contains(t)
        } by {
            if t != id {
                assert(self.tokens.contains_key(t));
                let p = self.tokens[t].parent->0;
                assert(self.issued.contains(p));
                assert(p != id);
                assert(self.tokens.contains_key(p));
            }
        }
        assert forall|t: T| #[trigger]
            next.tokens.contains_key(t) && next.tokens[t].parent is Some implies {
            &&& next.issued.contains(next.tokens[t].parent->0)
            &&& next.rank[next.tokens[t].parent->0] < next.rank[t]
        } by {
            if t != id {
                assert(self.tokens.contains_key(t));
                let p = self.tokens[t].parent->0;
                assert(self.issued.contains(p));
                assert(p != id);
            } else {
                let p = token.parent->0;
                assert(self.issued.contains(p));
                assert(p != id);
            }
        }
        assert forall|f: F, t: T|
            #[trigger] next.fact_to_tokens.contains_key(f) && #[trigger] next.fact_to_tokens[f].contains(
                t,
            ) implies next.tokens[t].fact == Some(f) && next.tokens.contains_key(t) by {
            if t != id {
                assert(self.fact_to_tokens.contains_key(f) && self.fact_to_tokens[f].contains(t));
            }
        }
        assert forall|p: T, c: T|
            #[trigger] next.parent_to_children.contains_key(p)
                && #[trigger] next.parent_to_children[p].contains(c) implies next.tokens[c].parent
            == Some(p) && next.tokens.contains_key(c) by {
            if c != id {
                assert(self.parent_to_children.contains_key(p)
                    && self.parent_to_children[p].contains(c));
            }
        }
        assert forall|f: F| #[trigger]
            next.fact_to_tokens.contains_key(f) implies next.fact_to_tokens[f].len() > 0 by {
            if token.fact == Some(f) {
                assert(next.fact_to_tokens[f].contains(id));
            }
        }
        assert forall|p: T| #[trigger]
            next.parent_to_children.contains_key(p) implies next.parent_to_children[p].len() > 0 by {
            if token.parent == Some(p) {
                assert(next.parent_to_children[p].contains(id));
            }
        }
        assert forall|p: T| #[trigger] next.parent_to_children.contains_key(p) implies next.tokens.contains_key(
            p,
        ) by {}
        assert(next.wf());
        if token.fact is Some {
            let seq_next = self.insert_sequence_match(token, id);
            assert(seq_next.wf());
        }
    }

    pub proof fn lemma_remove(self, id: T)
        requires
            self.wf(),
        ensures
            self.remove(id).0.wf(),
            self.remove(id).1 == (if self.tokens.contains_key(id) {
                Some(self.tokens[id])
            } else {
                None
            }),
            self.remove(id).0.tokens == self.tokens.remove(id),
            self.remove(id).0.issued == self.issued,
            self.remove(id).0.rank == self.rank,
            self.remove(id).0.next_rank == self.next_rank,
    {
        if !self.tokens.contains_key(id) {
            assert(self.tokens.remove(id) =~= self.tokens);
            return ;
        }
        let token = self.tokens[id];
        let next = self.remove(id).0;
        // `id` never appears in an index entry other than its own.
        assert forall|f: F| #[trigger]
            next.fact_to_tokens.contains_key(f) implies !next.fact_to_tokens[f].contains(id)
            && next.fact_to_tokens[f].len() > 0 && self.fact_to_tokens.contains_key(f) && (
        next.fact_to_tokens[f] == (if token.fact == Some(f) {
            self.fact_to_tokens[f].remove(id)
        } else {
            self.fact_to_tokens[f]
        })) by {
            if self.fact_to_tokens[f].contains(id) {
                assert(token.fact == Some(f));
            }
        }
        assert forall|p: T| #[trigger]
            next.parent_to_children.contains_key(p) implies !next.parent_to_children[p].contains(id)
            && next.parent_to_children[p].len() > 0 && self.parent_to_children.contains_key(p)
            && p != id && (next.parent_to_children[p] == (if token.parent == Some(p) {
            self.parent_to_children[p].remove(id)
        } else {
            self.parent_to_children[p]
        })) by {
            if self.parent_to_children[p].contains(id) {
                assert(token.parent == Some(p));
            }
        }
        assert forall|f: F, t: T|
            #[trigger] next.fact_to_tokens.contains_key(f) && #[trigger] next.fact_to_tokens[f].contains(
                t,
            ) implies next.tokens[t].fact == Some(f) && next.tokens.contains_key(t) by {
            assert(self.fact_to_tokens[f].contains(t));
        }
        assert forall|p: T, c: T|
            #[trigger] next.parent_to_children.contains_key(p)
                && #[trigger] next.parent_to_children[p].contains(c) implies next.tokens[c].parent
            == Some(p) && next.tokens.contains_key(c) && next.tokens.contains_key(p) by {
            assert(self.parent_to_children[p].contains(c));
        }
        assert forall|t: T| #[trigger]
            next.tokens.contains_key(t) && next.tokens[t].fact is Some implies {
            &&& next.fact_to_tokens.contains_key(next.tokens[t].fact->0)
            &&& next.fact_to_tokens[next.tokens[t].fact->0].contains(t)
        } by {
            assert(self.tokens.contains_key(t));
            let f = self.tokens[t].fact->0;
            assert(self.fact_to_tokens[f].contains(t));
            if token.fact == Some(f) {
                assert(self.fact_to_tokens[f].remove(id).contains(t));
            }
        }
        assert forall|t: T| #[trigger]
            next.tokens.contains_key(t) && next.tokens[t].parent is Some && next.tokens.contains_key(next.tokens[t].parent->0)
                implies {
            &&& next.parent_to_children.contains_key(next.tokens[t].parent->0)
            &&& next.parent_to_children[next.tokens[t].parent->0].contains(t)
        } by {
            assert(self.tokens.contains_key(t));
            let p = self.tokens[t].parent->0;
            assert(self.tokens.contains_key(p));
            assert(self.parent_to_children[p].contains(t));
            if token.parent == Some(p) {
                assert(self.parent_to_children[p].remove(id).contains(t));
            }
        }
        assert forall|t: T| #[trigger]
            next.sequence_matches.contains(t) implies next.tokens.contains_key(t) && next.tokens[t].fact is Some by {
            assert(self.sequence_matches.contains(t));
        }
        assert(next.tokens =~= self.tokens.remove(id));
        assert(next.wf());
    }

    /// Loop invariant of `collect_subtree`: `subtree[..next]` has been extended by its
    /// children.
    pub open spec fn subtree_inv(self, root: T, subtree: Seq<T>, next: int) -> bool {
        &&& 0 <= next <= subtree.len()
        &&& subtree.len() > 0 && subtree[0] == root
        &&& subtree.no_duplicates()
        &&& forall|i: int| 0 <= i < subtree.len() ==> self.reaches(#[trigger] subtree[i], root)
        &&& forall|i: int| 0 < i < subtree.len() ==> #[trigger] self.follows_parent(subtree, i, next)
        &&& forall|i: int, c: T|
            0 <= i < next && self.tokens.contains_key(c) && #[trigger] self.tokens[c].parent == Some(
                #[trigger] subtree[i],
            ) ==> subtree.contains(c)
    }

    /// The parent of `subtree[i]` comes before it and before `next`.
    pub open spec fn follows_parent(self, subtree: Seq<T>, i: int, next: int) -> bool {
        exists|j: int|
            0 <= j < i && j < next && self.tokens[subtree[i]].parent == Some(#[trigger] subtree[j])
    }

    /// One iteration. A child was not there before: only `root` has no parent in the
    /// subtree, and it does not descend from itself.
    pub proof fn lemma_subtree_step(
        self,
        root: T,
        subtree: Seq<T>,
        next: int,
        order: spec_fn(T, Set<T>) -> Seq<T>,
    )
        requires
            self.wf(),
            enumerates(order),
            self.subtree_inv(root, subtree, next),
            next < subtree.len(),
        ensures
            self.subtree_inv(root, subtree + self.children(subtree[next], order), next + 1),
    {
        let id = subtree[next];
        let children = self.children(id, order);
        let longer = subtree + children;
        let n = subtree.len() as int;
        assert(self.reaches(id, root));
        self.lemma_reaches_rank(id, root);
        assert forall|c: T| #[trigger] children.contains(c) <==> self.tokens.contains_key(c)
            && self.tokens[c].parent == Some(id) by {
            if self.parent_to_children.contains_key(id) {
                assert(children.contains(c) <==> self.parent_to_children[id].contains(c));
            }
        }
        assert forall|c: T| #[trigger] children.contains(c) implies !subtree.contains(c) by {
            if subtree.contains(c) {
                let i = choose|i: int| 0 <= i < n && subtree[i] == c;
                if i == 0 {
                    assert(self.rank[id] < self.rank[c]);
                } else {
                    assert(self.follows_parent(subtree, i, next));
                    let j = choose|j: int|
                        0 <= j < i && j < next && self.tokens[subtree[i]].parent == Some(
                            #[trigger] subtree[j],
                        );
                    assert(subtree[j] != subtree[next]);
                }
            }
        }
        assert forall|i: int| 0 <= i < longer.len() implies longer[i] == (if i < n {
            subtree[i]
        } else {
            children[i - n]
        }) by {}
        assert(longer.no_duplicates()) by {
            assert forall|i: int, j: int|
                0 <= i < longer.len() && 0 <= j < longer.len() && i != j implies longer[i]
                != longer[j] by {
                if i < n && j >= n {
                    assert(children.contains(children[j - n]));
                    assert(subtree.contains(subtree[i]));
                } else if j < n && i >= n {
                    assert(children.contains(children[i - n]));
                    assert(subtree.contains(subtree[j]));
                }
            }
        }
        assert forall|i: int| 0 <= i < longer.len() implies self.reaches(#[trigger] longer[i], root) by {
            if i >= n {
                let c = children[i - n];
                assert(children.contains(c));
                assert(self.tokens[c].parent == Some(id));
            }
        }
        assert forall|i: int| 0 < i < longer.len() implies #[trigger] self.follows_parent(
            longer,
            i,
            next + 1,
        ) by {
            if i < n {
                assert(self.follows_parent(subtree, i, next));
                let j = choose|j: int|
                    0 <= j < i && j < next && self.tokens[subtree[i]].parent == Some(
                        #[trigger] subtree[j],
                    );
                assert(longer[j] == subtree[j]);
            } else {
                assert(children.contains(children[i - n]));
                assert(self.tokens[longer[i]].parent == Some(longer[next]));
            }
        }
        assert forall|i: int, c: T|
            0 <= i < next + 1 && self.tokens.contains_key(c) && #[trigger] self.tokens[c].parent == Some(
                #[trigger] longer[i],
            ) implies longer.contains(c) by {
            if i < next {
                assert(subtree[i] == longer[i]);
                assert(subtree.contains(c));
                let k = choose|k: int| 0 <= k < n && subtree[k] == c;
                assert(longer[k] == c);
            } else {
                assert(children.contains(c));
                let k = choose|k: int| 0 <= k < children.len() && children[k] == c;
                assert(longer[n + k] == c);
            }
        }
    }

    pub proof fn lemma_subtree_loop(
        self,
        root: T,
        subtree: Seq<T>,
        next: int,
        order: spec_fn(T, Set<T>) -> Seq<T>,
    )
        requires
            self.wf(),
            enumerates(order),
            self.subtree_inv(root, subtree, next),
        ensures
            ({
                let result = self.subtree_loop(subtree, next, order);
                self.subtree_inv(root, result, result.len() as int)
            }),
        decreases self.tokens.len() - next,
    {
        assert(subtree.len() <= self.tokens.len()) by {
            subtree.unique_seq_to_set();
            assert forall|t: T| #[trigger] subtree.to_set().contains(t) implies self.tokens.dom().contains(
                t,
            ) by {
                let i = choose|i: int| 0 <= i < subtree.len() && subtree[i] == t;
                assert(self.reaches(subtree[i], root));
            }
            vstd::set_lib::lemma_len_subset(subtree.to_set(), self.tokens.dom());
        }
        if next < subtree.len() {
            self.lemma_subtree_step(root, subtree, next, order);
            self.lemma_subtree_loop(
                root,
                subtree + self.children(subtree[next], order),
                next + 1,
                order,
            );
        }
    }

    /// `collect_subtree` lists the tokens whose parent chain contains the root, each
    /// once and after its parent.
    pub proof fn lemma_collect_subtree(self, root: T, order: spec_fn(T, Set<T>) -> Seq<T>)
        requires
            self.wf(),
            self.tokens.contains_key(root),
            enumerates(order),
        ensures
            ({
                let subtree = self.collect_subtree(root, order);
                &&& self.subtree_inv(root, subtree, subtree.len() as int)
                &&& self.child_closed(subtree.to_set())
                &&& forall|t: T| #[trigger] subtree.contains(t) <==> self.reaches(t, root)
            }),
    {
        assert(self.reaches(root, root));
        assert(self.subtree_inv(root, seq![root], 0));
        self.lemma_subtree_loop(root, seq![root], 0, order);
        let subtree = self.collect_subtree(root, order);
        assert forall|t: T, c: T|
            #![trigger subtree.to_set().contains(t), self.tokens[c]]
            subtree.to_set().contains(t) && self.tokens.contains_key(c) && self.tokens[c].parent
                == Some(t) implies subtree.to_set().contains(c) by {
            let i = choose|i: int| 0 <= i < subtree.len() && subtree[i] == t;
            assert(self.tokens[c].parent == Some(subtree[i]));
        }
        assert forall|t: T| #[trigger] subtree.contains(t) <==> self.reaches(t, root) by {
            if self.reaches(t, root) {
                assert(subtree[0] == root);
                assert(subtree.to_set().contains(root));
                self.lemma_closed_contains_reaching(subtree.to_set(), t, root);
            }
        }
    }

    /// Removing different live tokens removes exactly these and returns each with its
    /// value.
    pub proof fn lemma_remove_all(self, ids: Seq<T>)
        requires
            self.wf(),
            ids.no_duplicates(),
            forall|t: T| #[trigger] ids.contains(t) ==> self.tokens.contains_key(t),
        ensures
            ({
                let (fin, removed) = self.remove_all(ids);
                &&& fin.wf()
                &&& removed.len() == ids.len()
                &&& forall|i: int|
                    0 <= i < ids.len() ==> #[trigger] removed[i] == (ids[i], self.tokens[ids[i]])
                &&& forall|t: T| #[trigger]
                    fin.tokens.contains_key(t) <==> self.tokens.contains_key(t) && !ids.contains(t)
                &&& forall|t: T| #[trigger]
                    fin.tokens.contains_key(t) ==> fin.tokens[t] == self.tokens[t]
            }),
        decreases ids.len(),
    {
        if ids.len() > 0 {
            let front = ids.drop_last();
            let id = ids.last();
            assert forall|t: T| #[trigger] front.contains(t) implies ids.contains(t) by {
                let i = choose|i: int| 0 <= i < front.len() && front[i] == t;
                assert(ids[i] == t);
            }
            self.lemma_remove_all(front);
            let (before, removed) = self.remove_all(front);
            assert(!front.contains(id)) by {
                if front.contains(id) {
                    let i = choose|i: int| 0 <= i < front.len() && front[i] == id;
                    assert(ids[i] == ids[ids.len() - 1]);
                }
            }
            assert(ids.contains(id)) by {
                assert(ids[ids.len() - 1] == id);
            }
            assert(before.tokens.contains_key(id));
            before.lemma_remove(id);
            assert forall|t: T| #[trigger] ids.contains(t) <==> front.contains(t) || t == id by {
                if ids.contains(t) && t != id {
                    let i = choose|i: int| 0 <= i < ids.len() && ids[i] == t;
                    assert(front[i] == t);
                }
            }
            assert forall|i: int| 0 <= i < ids.len() implies #[trigger] self.remove_all(ids).1[i] == (
                ids[i],
                self.tokens[ids[i]],
            ) by {
                if i < front.len() {
                    assert(removed[i] == (front[i], self.tokens[front[i]]));
                }
            }
        }
    }

    /// Main theorem for `remove_cascade`.
    pub proof fn lemma_remove_cascade(self, root: T, order: spec_fn(T, Set<T>) -> Seq<T>)
        requires
            self.wf(),
            self.tokens.contains_key(root),
            enumerates(order),
        ensures
            ({
                let (fin, removed) = self.remove_cascade(root, order);
                let r = removed.map_values(|e: (T, TokenModel<T, F>)| e.0);
                &&& fin.wf()
                // each removed token is reported once, with its pre-state value
                &&& r.no_duplicates()
                &&& forall|i: int|
                    0 <= i < removed.len() ==> self.tokens.contains_key(#[trigger] removed[i].0)
                        && removed[i].1 == self.tokens[removed[i].0]
                // exactly the reported tokens disappear; the rest are untouched
                &&& forall|t: T| #[trigger]
                    fin.tokens.contains_key(t) <==> self.tokens.contains_key(t) && !r.contains(t)
                &&& forall|t: T| #[trigger]
                    fin.tokens.contains_key(t) ==> fin.tokens[t] == self.tokens[t]
                // the reported set is the descendant closure of `root`
                &&& r.contains(root)
                &&& self.child_closed(r.to_set())
                &&& forall|i: int|
                    0 <= i < r.len() ==> #[trigger] r[i] == root || (self.tokens[r[i]].parent is Some
                        && r.contains(self.tokens[r[i]].parent->0))
                &&& forall|x: Set<T>|
                    x.contains(root) && #[trigger] self.child_closed(x) ==> r.to_set().subset_of(x)
            }),
    {
        let ids = self.collect_subtree(root, order);
        self.lemma_collect_subtree(root, order);
        assert forall|t: T| #[trigger] ids.contains(t) implies self.tokens.contains_key(t) by {
            assert(self.reaches(t, root));
        }
        self.lemma_remove_all(ids);
        let removed = self.remove_cascade(root, order).1;
        let r = removed.map_values(|e: (T, TokenModel<T, F>)| e.0);
        assert(r =~= ids);
        assert(ids[0] == root);
        assert forall|i: int| 0 <= i < removed.len() implies self.tokens.contains_key(
            #[trigger] removed[i].0,
        ) && removed[i].1 == self.tokens[removed[i].0] by {
            assert(ids.contains(ids[i]));
        }
        assert forall|i: int| 0 <= i < r.len() implies #[trigger] r[i] == root || (
        self.tokens[r[i]].parent is Some && r.contains(self.tokens[r[i]].parent->0)) by {
            if i > 0 {
                assert(self.follows_parent(ids, i, ids.len() as int));
            }
        }
        assert forall|x: Set<T>|
            x.contains(root) && #[trigger] self.child_closed(x) implies r.to_set().subset_of(x) by {
            assert forall|t: T| #[trigger] r.to_set().contains(t) implies x.contains(t) by {
                assert(ids.contains(t));
                self.lemma_closed_contains_reaching(x, t, root);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Fact retraction: tokens_containing + retraction_roots + subtrees
// ---------------------------------------------------------------------------
impl<T, F> StoreModel<T, F> {
    /// `t` reaches `target` by following live parent links (`t == target`
    /// counts). Ranks strictly decrease along live parent links.
    pub open spec fn reaches(self, t: T, target: T) -> bool
        decreases self.rank[t],
        when self.wf()
    {
        if !self.tokens.contains_key(t) {
            false
        } else if t == target {
            true
        } else {
            match self.tokens[t].parent {
                None => false,
                Some(p) => self.reaches(p, target),
            }
        }
    }

    /// The parent walk of crates/ferric-rules-core/src/token.rs:503
    /// fn retraction_roots: `true` when the walk meets an affected parent.
    pub open spec fn has_affected_ancestor(self, t: T, affected: Set<T>) -> bool
        decreases self.rank[t],
        when self.wf()
    {
        // `while let Some(token) = self.tokens.get(current)`
        if !self.tokens.contains_key(t) {
            false
        } else {
            match self.tokens[t].parent {
                None => false,
                Some(p) => if affected.contains(p) {
                    true
                } else {
                    self.has_affected_ancestor(p, affected)
                },
            }
        }
    }

    /// Models crates/ferric-rules-core/src/token.rs:483 fn tokens_containing.
    pub open spec fn tokens_containing(self, fact: F) -> Set<T> {
        if self.fact_to_tokens.contains_key(fact) {
            self.fact_to_tokens[fact]
        } else {
            Set::empty()
        }
    }

    /// Models the result set of crates/ferric-rules-core/src/token.rs:503
    /// fn retraction_roots (the production `Vec` lists it in hash-set order).
    pub open spec fn root_set(self, affected: Set<T>) -> Set<T> {
        affected.filter(|t: T| !self.has_affected_ancestor(t, affected))
    }

    /// The `for root in ..` loop of crates/ferric-rules-core/src/rete/retract.rs:106
    /// fn withdraw_fact, which appends the subtree of each root to one vector.
    pub open spec fn collect_subtrees(self, roots: Seq<T>, order: spec_fn(T, Set<T>) -> Seq<T>) -> Seq<T>
        decreases roots.len(),
    {
        if roots.len() == 0 {
            Seq::empty()
        } else {
            self.collect_subtrees(roots.drop_last(), order) + self.collect_subtree(
                roots.last(),
                order,
            )
        }
    }

    /// What `withdraw_fact` does to the store: it collects the subtrees of all roots
    /// and removes their tokens afterwards (`remove_tokens`).
    pub open spec fn retract(self, roots: Seq<T>, order: spec_fn(T, Set<T>) -> Seq<T>) -> (
        Self,
        Seq<(T, TokenModel<T, F>)>,
    ) {
        self.remove_all(self.collect_subtrees(roots, order))
    }

    pub proof fn lemma_reaches_rank(self, t: T, target: T)
        requires
            self.wf(),
            self.reaches(t, target),
        ensures
            self.tokens.contains_key(t),
            self.tokens.contains_key(target),
            t != target ==> self.rank[target] < self.rank[t],
        decreases self.rank[t],
    {
        if t != target {
            let p = self.tokens[t].parent->0;
            self.lemma_reaches_rank(p, target);
        }
    }

    pub proof fn lemma_reaches_trans(self, a: T, b: T, c: T)
        requires
            self.wf(),
            self.reaches(a, b),
            self.reaches(b, c),
        ensures
            self.reaches(a, c),
        decreases self.rank[a],
    {
        self.lemma_reaches_rank(b, c);
        if a != b {
            let p = self.tokens[a].parent->0;
            self.lemma_reaches_trans(p, b, c);
        }
    }

    /// Two ancestors of the same token are related.
    pub proof fn lemma_reaches_linear(self, m: T, a: T, b: T)
        requires
            self.wf(),
            self.reaches(m, a),
            self.reaches(m, b),
        ensures
            self.reaches(a, b) || self.reaches(b, a),
        decreases self.rank[m],
    {
        if m != a && m != b {
            let p = self.tokens[m].parent->0;
            self.lemma_reaches_linear(p, a, b);
        }
    }

    /// A strict affected ancestor is found by the root walk.
    pub proof fn lemma_strict_reach_is_affected_ancestor(self, x: T, y: T, affected: Set<T>)
        requires
            self.wf(),
            self.reaches(x, y),
            x != y,
            affected.contains(y),
        ensures
            self.has_affected_ancestor(x, affected),
        decreases self.rank[x],
    {
        let p = self.tokens[x].parent->0;
        if !affected.contains(p) {
            self.lemma_strict_reach_is_affected_ancestor(p, y, affected);
        }
    }

    /// The root walk only stops at an affected ancestor it reaches.
    pub proof fn lemma_affected_ancestor_reaches(self, t: T, affected: Set<T>)
        requires
            self.wf(),
            self.has_affected_ancestor(t, affected),
            forall|a: T| #[trigger] affected.contains(a) ==> self.tokens.contains_key(a),
        ensures
            exists|a: T| #[trigger]
                affected.contains(a) && a != t && self.reaches(t, a),
        decreases self.rank[t],
    {
        let p = self.tokens[t].parent->0;
        assert(self.rank[p] < self.rank[t]);
        if affected.contains(p) {
            assert(self.reaches(p, p));
            assert(self.reaches(t, p));
        } else {
            self.lemma_affected_ancestor_reaches(p, affected);
            let a = choose|a: T| #[trigger] affected.contains(a) && a != p && self.reaches(p, a);
            self.lemma_reaches_rank(p, a);
            assert(self.reaches(t, a));
        }
    }

    /// Every affected token reaches a root.
    pub proof fn lemma_reaches_some_root(self, t: T, affected: Set<T>)
        requires
            self.wf(),
            affected.contains(t),
            forall|a: T| #[trigger] affected.contains(a) ==> self.tokens.contains_key(a),
        ensures
            exists|r: T| #[trigger] self.root_set(affected).contains(r) && self.reaches(t, r),
        decreases self.rank[t],
    {
        if !self.has_affected_ancestor(t, affected) {
            assert(self.root_set(affected).contains(t));
            assert(self.reaches(t, t));
        } else {
            self.lemma_affected_ancestor_reaches(t, affected);
            let a = choose|a: T| #[trigger] affected.contains(a) && a != t && self.reaches(t, a);
            self.lemma_reaches_rank(t, a);
            self.lemma_reaches_some_root(a, affected);
            let r = choose|r: T| #[trigger] self.root_set(affected).contains(r) && self.reaches(a, r);
            self.lemma_reaches_trans(t, a, r);
        }
    }

    /// A child-closed set containing `target` contains everything reaching it.
    pub proof fn lemma_closed_contains_reaching(self, x: Set<T>, t: T, target: T)
        requires
            self.wf(),
            self.child_closed(x),
            x.contains(target),
            self.reaches(t, target),
        ensures
            x.contains(t),
        decreases self.rank[t],
    {
        if t != target {
            let p = self.tokens[t].parent->0;
            self.lemma_closed_contains_reaching(x, p, target);
        }
    }

    /// The roots handed to the loop: distinct members of the root set.
    pub open spec fn roots_ok(self, affected: Set<T>, roots: Seq<T>) -> bool {
        &&& roots.no_duplicates()
        &&& forall|i: int| 0 <= i < roots.len() ==> self.root_set(affected).contains(#[trigger] roots[i])
        &&& forall|a: T| #[trigger] affected.contains(a) ==> self.tokens.contains_key(a)
    }

    /// The subtrees of different roots have no token in common, since none of the roots
    /// descends from another.
    pub proof fn lemma_collect_subtrees(
        self,
        affected: Set<T>,
        roots: Seq<T>,
        order: spec_fn(T, Set<T>) -> Seq<T>,
    )
        requires
            self.wf(),
            enumerates(order),
            self.roots_ok(affected, roots),
        ensures
            ({
                let ids = self.collect_subtrees(roots, order);
                &&& ids.no_duplicates()
                &&& forall|t: T| #[trigger]
                    ids.contains(t) <==> exists|j: int|
                        0 <= j < roots.len() && self.reaches(t, #[trigger] roots[j])
            }),
        decreases roots.len(),
    {
        if roots.len() > 0 {
            let front = roots.drop_last();
            let root = roots.last();
            let last = roots.len() - 1;
            assert(roots[last] == root);
            assert(self.root_set(affected).contains(roots[last]));
            assert(affected.contains(root));
            assert forall|i: int| 0 <= i < front.len() implies self.root_set(affected).contains(
                #[trigger] front[i],
            ) by {
                assert(front[i] == roots[i]);
            }
            self.lemma_collect_subtrees(affected, front, order);
            self.lemma_collect_subtree(root, order);
            let earlier = self.collect_subtrees(front, order);
            let subtree = self.collect_subtree(root, order);
            let ids = earlier + subtree;
            let n = earlier.len() as int;
            assert forall|t: T| #[trigger] earlier.contains(t) implies !subtree.contains(t) by {
                if subtree.contains(t) {
                    let j = choose|j: int| 0 <= j < front.len() && self.reaches(t, #[trigger] front[j]);
                    let other = front[j];
                    assert(roots[j] == other);
                    assert(self.root_set(affected).contains(other));
                    assert(other != root);
                    self.lemma_reaches_linear(t, other, root);
                    if self.reaches(other, root) {
                        self.lemma_strict_reach_is_affected_ancestor(other, root, affected);
                    } else {
                        self.lemma_strict_reach_is_affected_ancestor(root, other, affected);
                    }
                }
            }
            assert(ids.no_duplicates()) by {
                assert forall|i: int, j: int|
                    0 <= i < ids.len() && 0 <= j < ids.len() && i != j implies ids[i] != ids[j] by {
                    if i < n && j >= n {
                        assert(earlier.contains(earlier[i]) && subtree.contains(subtree[j - n]));
                    } else if j < n && i >= n {
                        assert(earlier.contains(earlier[j]) && subtree.contains(subtree[i - n]));
                    } else if i < n {
                        assert(earlier[i] != earlier[j]);
                    } else {
                        assert(subtree[i - n] != subtree[j - n]);
                    }
                }
            }
            assert forall|t: T| #[trigger] ids.contains(t) <==> earlier.contains(t) || subtree.contains(
                t,
            ) by {
                if ids.contains(t) {
                    let i = choose|i: int| 0 <= i < ids.len() && ids[i] == t;
                    if i < n {
                        assert(earlier[i] == t);
                    } else {
                        assert(subtree[i - n] == t);
                    }
                }
                if earlier.contains(t) {
                    let i = choose|i: int| 0 <= i < n && earlier[i] == t;
                    assert(ids[i] == t);
                }
                if subtree.contains(t) {
                    let i = choose|i: int| 0 <= i < subtree.len() && subtree[i] == t;
                    assert(ids[n + i] == t);
                }
            }
            assert forall|t: T| #[trigger]
                ids.contains(t) <==> exists|j: int|
                    0 <= j < roots.len() && self.reaches(t, #[trigger] roots[j]) by {
                if earlier.contains(t) {
                    let j = choose|j: int| 0 <= j < front.len() && self.reaches(t, #[trigger] front[j]);
                    assert(roots[j] == front[j]);
                }
                if subtree.contains(t) {
                    assert(self.reaches(t, roots[last]));
                }
                if exists|j: int| 0 <= j < roots.len() && self.reaches(t, #[trigger] roots[j]) {
                    let j = choose|j: int| 0 <= j < roots.len() && self.reaches(t, #[trigger] roots[j]);
                    if j < last {
                        assert(front[j] == roots[j]);
                    }
                }
            }
        }
    }

    /// Fact retraction (`tokens_containing`, `retraction_roots`, the subtree of each
    /// root, as in `NetworkDrive::retract_fact`): the removed tokens are exactly the
    /// live tokens whose live parent chain contains a token holding `fact`, each
    /// reported once with its pre-state value.
    pub proof fn lemma_retract_fact(self, fact: F, roots: Seq<T>, order: spec_fn(T, Set<T>) -> Seq<T>)
        requires
            self.wf(),
            enumerates(order),
            roots.no_duplicates(),
            roots.to_set() == self.root_set(self.tokens_containing(fact)),
        ensures
            ({
                let (fin, removed) = self.retract(roots, order);
                let r = removed.map_values(|e: (T, TokenModel<T, F>)| e.0);
                &&& fin.wf()
                &&& r.no_duplicates()
                &&& forall|i: int|
                    0 <= i < removed.len() ==> self.tokens.contains_key(#[trigger] removed[i].0)
                        && removed[i].1 == self.tokens[removed[i].0]
                &&& forall|t: T| #[trigger]
                    fin.tokens.contains_key(t) <==> self.tokens.contains_key(t) && !r.contains(t)
                &&& forall|t: T| #[trigger]
                    r.contains(t) <==> exists|a: T| #[trigger]
                        self.tokens_containing(fact).contains(a) && self.reaches(t, a)
            }),
    {
        let affected = self.tokens_containing(fact);
        assert forall|a: T| #[trigger] affected.contains(a) implies self.tokens.contains_key(a)
            && self.tokens[a].fact == Some(fact) by {}
        assert forall|i: int| 0 <= i < roots.len() implies self.root_set(affected).contains(
            #[trigger] roots[i],
        ) by {
            assert(roots.to_set().contains(roots[i]));
        }
        self.lemma_collect_subtrees(affected, roots, order);
        let ids = self.collect_subtrees(roots, order);
        assert forall|t: T| #[trigger] ids.contains(t) implies self.tokens.contains_key(t) by {
            let j = choose|j: int| 0 <= j < roots.len() && self.reaches(t, #[trigger] roots[j]);
            assert(self.reaches(t, roots[j]));
        }
        self.lemma_remove_all(ids);
        let removed = self.retract(roots, order).1;
        let r = removed.map_values(|e: (T, TokenModel<T, F>)| e.0);
        assert(r =~= ids);
        assert forall|i: int| 0 <= i < removed.len() implies self.tokens.contains_key(
            #[trigger] removed[i].0,
        ) && removed[i].1 == self.tokens[removed[i].0] by {
            assert(ids.contains(ids[i]));
        }
        assert forall|t: T| #[trigger]
            r.contains(t) <==> exists|a: T| #[trigger] affected.contains(a) && self.reaches(t, a) by {
            if r.contains(t) {
                let j = choose|j: int| 0 <= j < roots.len() && self.reaches(t, #[trigger] roots[j]);
                assert(self.root_set(affected).contains(roots[j]));
                assert(affected.contains(roots[j]));
            }
            if exists|a: T| #[trigger] affected.contains(a) && self.reaches(t, a) {
                let a = choose|a: T| #[trigger] affected.contains(a) && self.reaches(t, a);
                self.lemma_reaches_some_root(a, affected);
                let root = choose|root: T| #[trigger]
                    self.root_set(affected).contains(root) && self.reaches(a, root);
                self.lemma_reaches_trans(t, a, root);
                assert(roots.to_set().contains(root));
                let j = choose|j: int| 0 <= j < roots.len() && roots[j] == root;
                assert(self.reaches(t, roots[j]));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Fact-list reconstruction: collect_all_facts
// ---------------------------------------------------------------------------
impl<T, F> StoreModel<T, F> {
    /// Termination measure of the parent walk in `collect_all_facts`:
    /// `None` < a dead id < a live id (ordered by rank).
    pub open spec fn walk_measure(self, current: Option<T>) -> nat {
        match current {
            None => 0,
            Some(id) => if self.tokens.contains_key(id) {
                self.rank[id] + 2
            } else {
                1
            },
        }
    }

    /// The first loop of crates/ferric-rules-core/src/token.rs:417
    /// fn collect_all_facts:
    /// `while let Some(id) = current { chain.push(id);
    ///   current = self.tokens.get(id).and_then(|t| t.parent); }`.
    pub open spec fn collect_chain(self, current: Option<T>, chain: Seq<T>) -> Seq<T>
        decreases self.walk_measure(current),
        when self.wf()
    {
        match current {
            None => chain,
            Some(id) => {
                let chain2 = chain.push(id);
                // `self.tokens.get(id).and_then(|t| t.parent)`
                let next = if self.tokens.contains_key(id) {
                    self.tokens[id].parent
                } else {
                    None
                };
                proof {
                    if self.tokens.contains_key(id) && next is Some && self.tokens.contains_key(
                        next->0,
                    ) {
                        assert(self.rank[next->0] < self.rank[id]);
                    }
                }
                self.collect_chain(next, chain2)
            },
        }
    }

    /// The second loop of crates/ferric-rules-core/src/token.rs:417
    /// fn collect_all_facts: `for &id in chain.iter().rev()`, pushing the fact
    /// of every live token that has one.
    pub open spec fn collect_facts_rev(self, chain: Seq<T>, facts: Seq<F>) -> Seq<F>
        decreases chain.len(),
    {
        if chain.len() == 0 {
            facts
        } else {
            let id = chain.last();
            // `if let Some(token) = self.tokens.get(id) { if let Some(fact_id) = token.fact`
            let facts2 = if self.tokens.contains_key(id) && self.tokens[id].fact is Some {
                facts.push(self.tokens[id].fact->0)
            } else {
                facts
            };
            self.collect_facts_rev(chain.drop_last(), facts2)
        }
    }

    /// Models crates/ferric-rules-core/src/token.rs:417 fn collect_all_facts.
    pub open spec fn collect_all_facts(self, token_id: T) -> Seq<F> {
        self.collect_facts_rev(self.collect_chain(Some(token_id), Seq::empty()), Seq::empty())
    }

    /// Specification (written independently of the two loops): the facts of
    /// the live tokens on the parent chain of `t`, root first, skipping
    /// pass-through tokens; the walk ends at the first missing token.
    pub open spec fn chain_facts(self, t: T) -> Seq<F>
        decreases self.rank[t],
        when self.wf()
    {
        if !self.tokens.contains_key(t) {
            Seq::empty()
        } else {
            let above = match self.tokens[t].parent {
                None => Seq::empty(),
                Some(p) => self.chain_facts(p),
            };
            match self.tokens[t].fact {
                None => above,
                Some(f) => above.push(f),
            }
        }
    }

    /// The ids the parent walk visits from `current`.
    pub open spec fn walk_ids(self, current: Option<T>) -> Seq<T>
        decreases self.walk_measure(current),
        when self.wf()
    {
        match current {
            None => Seq::empty(),
            Some(id) => {
                let next = if self.tokens.contains_key(id) {
                    self.tokens[id].parent
                } else {
                    None
                };
                proof {
                    if self.tokens.contains_key(id) && next is Some && self.tokens.contains_key(
                        next->0,
                    ) {
                        assert(self.rank[next->0] < self.rank[id]);
                    }
                }
                seq![id] + self.walk_ids(next)
            },
        }
    }

    /// The fact contributed by one chain entry.
    pub open spec fn fact_of(self, id: T) -> Seq<F> {
        if self.tokens.contains_key(id) && self.tokens[id].fact is Some {
            seq![self.tokens[id].fact->0]
        } else {
            Seq::empty()
        }
    }

    /// The facts of a chain, last entry first.
    pub open spec fn rev_facts(self, chain: Seq<T>) -> Seq<F>
        decreases chain.len(),
    {
        if chain.len() == 0 {
            Seq::empty()
        } else {
            self.fact_of(chain.last()) + self.rev_facts(chain.drop_last())
        }
    }

    pub proof fn lemma_collect_chain(self, current: Option<T>, chain: Seq<T>)
        requires
            self.wf(),
        ensures
            self.collect_chain(current, chain) == chain + self.walk_ids(current),
        decreases self.walk_measure(current),
    {
        match current {
            None => {
                assert(chain + Seq::<T>::empty() =~= chain);
            },
            Some(id) => {
                let next = if self.tokens.contains_key(id) {
                    self.tokens[id].parent
                } else {
                    None
                };
                if self.tokens.contains_key(id) && next is Some && self.tokens.contains_key(
                    next->0,
                ) {
                    assert(self.rank[next->0] < self.rank[id]);
                }
                self.lemma_collect_chain(next, chain.push(id));
                assert(chain.push(id) + self.walk_ids(next) =~= chain + (seq![id] + self.walk_ids(
                    next,
                )));
            },
        }
    }

    pub proof fn lemma_collect_facts_rev(self, chain: Seq<T>, facts: Seq<F>)
        ensures
            self.collect_facts_rev(chain, facts) == facts + self.rev_facts(chain),
        decreases chain.len(),
    {
        if chain.len() == 0 {
            assert(facts + Seq::<F>::empty() =~= facts);
        } else {
            let id = chain.last();
            let facts2 = if self.tokens.contains_key(id) && self.tokens[id].fact is Some {
                facts.push(self.tokens[id].fact->0)
            } else {
                facts
            };
            assert(facts2 =~= facts + self.fact_of(id));
            self.lemma_collect_facts_rev(chain.drop_last(), facts2);
            assert(facts2 + self.rev_facts(chain.drop_last()) =~= facts + (self.fact_of(id)
                + self.rev_facts(chain.drop_last())));
        }
    }

    /// Prepending an entry appends its fact.
    pub proof fn lemma_rev_facts_prepend(self, id: T, chain: Seq<T>)
        ensures
            self.rev_facts(seq![id] + chain) == self.rev_facts(chain) + self.fact_of(id),
        decreases chain.len(),
    {
        let whole = seq![id] + chain;
        assert(whole.len() > 0);
        assert(self.rev_facts(whole) == self.fact_of(whole.last()) + self.rev_facts(
            whole.drop_last(),
        ));
        if chain.len() == 0 {
            assert(chain =~= Seq::<T>::empty());
            assert(whole =~= seq![id]);
            assert(whole.drop_last() =~= Seq::<T>::empty());
            assert(self.rev_facts(Seq::<T>::empty()) == Seq::<F>::empty());
            assert(self.fact_of(id) + Seq::<F>::empty() =~= self.fact_of(id));
            assert(Seq::<F>::empty() + self.fact_of(id) =~= self.fact_of(id));
        } else {
            assert(whole.last() == chain.last());
            assert(whole.drop_last() =~= seq![id] + chain.drop_last());
            assert(self.rev_facts(chain) == self.fact_of(chain.last()) + self.rev_facts(
                chain.drop_last(),
            ));
            self.lemma_rev_facts_prepend(id, chain.drop_last());
            assert(self.fact_of(chain.last()) + (self.rev_facts(chain.drop_last()) + self.fact_of(
                id,
            )) =~= (self.fact_of(chain.last()) + self.rev_facts(chain.drop_last()))
                + self.fact_of(id));
        }
    }

    pub proof fn lemma_walk_facts(self, t: T)
        requires
            self.wf(),
        ensures
            self.rev_facts(self.walk_ids(Some(t))) == self.chain_facts(t),
        decreases self.rank[t],
    {
        let next = if self.tokens.contains_key(t) {
            self.tokens[t].parent
        } else {
            None
        };
        assert(self.walk_ids(Some(t)) == seq![t] + self.walk_ids(next));
        self.lemma_rev_facts_prepend(t, self.walk_ids(next));
        match next {
            None => {
                assert(self.walk_ids(next) =~= Seq::<T>::empty());
                assert(self.rev_facts(Seq::<T>::empty()) =~= Seq::<F>::empty());
                assert(Seq::<F>::empty() + self.fact_of(t) =~= self.fact_of(t));
                if self.tokens.contains_key(t) && self.tokens[t].fact is Some {
                    assert(self.chain_facts(t) =~= seq![self.tokens[t].fact->0]);
                }
            },
            Some(p) => {
                assert(self.tokens.contains_key(t));
                if self.tokens.contains_key(p) {
                    assert(self.rank[p] < self.rank[t]);
                    self.lemma_walk_facts(p);
                } else {
                    assert(self.walk_ids(Some(p)) == seq![p] + self.walk_ids(None));
                    assert(self.walk_ids(Some(p)) =~= seq![p]);
                    self.lemma_rev_facts_prepend(p, Seq::<T>::empty());
                    assert(seq![p] + Seq::<T>::empty() =~= seq![p]);
                    assert(self.rev_facts(Seq::<T>::empty()) =~= Seq::<F>::empty());
                    assert(self.fact_of(p) =~= Seq::<F>::empty());
                    assert(self.rev_facts(seq![p]) =~= Seq::<F>::empty());
                }
                match self.tokens[t].fact {
                    None => {
                        assert(self.fact_of(t) =~= Seq::<F>::empty());
                        assert(self.chain_facts(p) + Seq::<F>::empty() =~= self.chain_facts(p));
                    },
                    Some(f) => {
                        assert(self.chain_facts(p) + seq![f] =~= self.chain_facts(p).push(f));
                    },
                }
            },
        }
    }

    /// `collect_all_facts` returns exactly the facts of the live tokens on the
    /// parent chain of `token_id`, root first, skipping pass-through tokens,
    /// for every id (live or not) and every well-formed store, including
    /// stores with orphans left by non-cascading `remove`.
    pub proof fn lemma_collect_all_facts(self, token_id: T)
        requires
            self.wf(),
        ensures
            self.collect_all_facts(token_id) == self.chain_facts(token_id),
    {
        self.lemma_collect_chain(Some(token_id), Seq::empty());
        assert(Seq::<T>::empty() + self.walk_ids(Some(token_id)) =~= self.walk_ids(
            Some(token_id),
        ));
        self.lemma_collect_facts_rev(self.walk_ids(Some(token_id)), Seq::empty());
        assert(Seq::<F>::empty() + self.rev_facts(self.walk_ids(Some(token_id))) =~= self.rev_facts(
            self.walk_ids(Some(token_id)),
        ));
        self.lemma_walk_facts(token_id);
    }

    /// The facts returned are exactly those held by tokens that `token_id`
    /// reaches along live parent links (membership form of the theorem).
    pub proof fn lemma_chain_facts_members(self, t: T, f: F)
        requires
            self.wf(),
        ensures
            self.chain_facts(t).contains(f) <==> exists|a: T| #[trigger]
                self.reaches(t, a) && self.tokens[a].fact == Some(f),
        decreases self.rank[t],
    {
        if self.tokens.contains_key(t) {
            let above = match self.tokens[t].parent {
                None => Seq::<F>::empty(),
                Some(p) => self.chain_facts(p),
            };
            if let Some(p) = self.tokens[t].parent {
                if self.tokens.contains_key(p) {
                    assert(self.rank[p] < self.rank[t]);
                }
                self.lemma_chain_facts_members(p, f);
            }
            if self.chain_facts(t).contains(f) {
                if self.tokens[t].fact == Some(f) {
                    assert(self.reaches(t, t));
                } else {
                    let i = choose|i: int| 0 <= i < self.chain_facts(t).len() && self.chain_facts(
                        t,
                    )[i] == f;
                    if self.tokens[t].fact is Some {
                        assert(i < above.len()) by {
                            if i == above.len() as int {
                                assert(self.chain_facts(t)[i] == self.tokens[t].fact->0);
                            }
                        }
                    }
                    assert(above[i] == f);
                    assert(above.contains(f));
                    let p = self.tokens[t].parent->0;
                    let a = choose|a: T| #[trigger] self.reaches(p, a) && self.tokens[a].fact == Some(
                        f,
                    );
                    assert(self.reaches(t, a)) by {
                        self.lemma_reaches_rank(p, a);
                    }
                }
            }
            if exists|a: T| #[trigger] self.reaches(t, a) && self.tokens[a].fact == Some(f) {
                let a = choose|a: T| #[trigger] self.reaches(t, a) && self.tokens[a].fact == Some(f);
                if a == t {
                    assert(self.chain_facts(t) == above.push(f));
                    assert(self.chain_facts(t)[above.len() as int] == f);
                } else {
                    let p = self.tokens[t].parent->0;
                    assert(self.reaches(p, a));
                    assert(above.contains(f));
                    let i = choose|i: int| 0 <= i < above.len() && above[i] == f;
                    match self.tokens[t].fact {
                        None => {},
                        Some(g) => {
                            assert(self.chain_facts(t)[i] == f);
                        },
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// retraction_roots: the loop itself
// ---------------------------------------------------------------------------
impl<T, F> StoreModel<T, F> {
    /// The outer loop of crates/ferric-rules-core/src/token.rs:503
    /// fn retraction_roots, `for &token_id in affected`, visiting the affected
    /// set in the hash-set order `affected_order`; the inner parent walk is
    /// `has_affected_ancestor` (`is_root` is its negation).
    pub open spec fn retraction_roots_loop(
        self,
        affected: Set<T>,
        affected_order: Seq<T>,
        roots: Seq<T>,
    ) -> Seq<T>
        decreases affected_order.len(),
    {
        if affected_order.len() == 0 {
            roots
        } else {
            let token_id = affected_order[0];
            let is_root = !self.has_affected_ancestor(token_id, affected);
            let roots2 = if is_root {
                roots.push(token_id)
            } else {
                roots
            };
            self.retraction_roots_loop(affected, affected_order.drop_first(), roots2)
        }
    }

    /// Models crates/ferric-rules-core/src/token.rs:503 fn retraction_roots.
    pub open spec fn retraction_roots(self, affected: Set<T>, affected_order: Seq<T>) -> Seq<T> {
        self.retraction_roots_loop(affected, affected_order, Seq::empty())
    }

    pub proof fn lemma_retraction_roots_loop(
        self,
        affected: Set<T>,
        done: Seq<T>,
        affected_order: Seq<T>,
        roots: Seq<T>,
    )
        requires
            self.wf(),
            (done + affected_order).no_duplicates(),
            roots.no_duplicates(),
            forall|x: T| #[trigger]
                roots.contains(x) <==> done.contains(x) && !self.has_affected_ancestor(
                    x,
                    affected,
                ),
        ensures
            ({
                let result = self.retraction_roots_loop(affected, affected_order, roots);
                &&& result.no_duplicates()
                &&& forall|x: T| #[trigger]
                    result.contains(x) <==> (done + affected_order).contains(x)
                        && !self.has_affected_ancestor(x, affected)
            }),
        decreases affected_order.len(),
    {
        if affected_order.len() == 0 {
            assert(done + affected_order =~= done);
        } else {
            let token_id = affected_order[0];
            let roots2 = if !self.has_affected_ancestor(token_id, affected) {
                roots.push(token_id)
            } else {
                roots
            };
            let done2 = done.push(token_id);
            let rest = affected_order.drop_first();
            assert(done2 + rest =~= done + affected_order);
            assert(!done.contains(token_id)) by {
                if done.contains(token_id) {
                    let i = choose|i: int| 0 <= i < done.len() && done[i] == token_id;
                    assert((done + affected_order)[i] == (done + affected_order)[done.len() as int]);
                }
            }
            assert(roots2.no_duplicates()) by {
                if !self.has_affected_ancestor(token_id, affected) {
                    assert(!roots.contains(token_id));
                    assert forall|i: int, j: int|
                        0 <= i < roots2.len() && 0 <= j < roots2.len() && i != j implies roots2[i]
                        != roots2[j] by {
                        if i == roots.len() && roots2[j] == token_id {
                            assert(roots[j] == token_id);
                        }
                        if j == roots.len() && roots2[i] == token_id {
                            assert(roots[i] == token_id);
                        }
                    }
                }
            }
            assert forall|x: T| #[trigger]
                roots2.contains(x) <==> done2.contains(x) && !self.has_affected_ancestor(
                    x,
                    affected,
                ) by {
                if roots2.contains(x) && x != token_id {
                    let i = choose|i: int| 0 <= i < roots2.len() && roots2[i] == x;
                    assert(roots[i] == x);
                }
                if roots.contains(x) {
                    let i = choose|i: int| 0 <= i < roots.len() && roots[i] == x;
                    assert(roots2[i] == x);
                }
                if done2.contains(x) && x != token_id {
                    let i = choose|i: int| 0 <= i < done2.len() && done2[i] == x;
                    assert(done[i] == x);
                }
                if done.contains(x) {
                    let i = choose|i: int| 0 <= i < done.len() && done[i] == x;
                    assert(done2[i] == x);
                }
                if x == token_id {
                    assert(done2[done.len() as int] == x);
                    if !self.has_affected_ancestor(token_id, affected) {
                        assert(roots2[roots.len() as int] == x);
                    }
                }
            }
            self.lemma_retraction_roots_loop(affected, done2, rest, roots2);
        }
    }

    /// `retraction_roots`, for any duplicate-free enumeration of the affected
    /// set, returns a duplicate-free enumeration of `root_set(affected)`.
    pub proof fn lemma_retraction_roots(self, affected: Set<T>, affected_order: Seq<T>)
        requires
            self.wf(),
            affected_order.no_duplicates(),
            affected_order.to_set() == affected,
        ensures
            self.retraction_roots(affected, affected_order).no_duplicates(),
            self.retraction_roots(affected, affected_order).to_set() == self.root_set(affected),
    {
        let done = Seq::<T>::empty();
        assert(done + affected_order =~= affected_order);
        self.lemma_retraction_roots_loop(affected, done, affected_order, Seq::empty());
        let result = self.retraction_roots(affected, affected_order);
        assert(result.to_set() =~= self.root_set(affected)) by {
            assert forall|x: T| #[trigger] result.to_set().contains(x) <==> self.root_set(affected).contains(
                x,
            ) by {
                assert(affected_order.to_set().contains(x) <==> affected_order.contains(x));
            }
        }
    }

    /// `NetworkDrive::retract_fact` (crates/ferric-rules-core/src/rete/retract.rs:106
    /// fn withdraw_fact) end to end: `tokens_containing` collected into a set,
    /// `retraction_roots` over any hash-set order of it, then the subtree of each
    /// root.
    pub proof fn lemma_retract_fact_end_to_end(
        self,
        fact: F,
        affected_order: Seq<T>,
        order: spec_fn(T, Set<T>) -> Seq<T>,
    )
        requires
            self.wf(),
            enumerates(order),
            affected_order.no_duplicates(),
            affected_order.to_set() == self.tokens_containing(fact),
        ensures
            ({
                let roots = self.retraction_roots(self.tokens_containing(fact), affected_order);
                let (fin, removed) = self.retract(roots, order);
                let r = removed.map_values(|e: (T, TokenModel<T, F>)| e.0);
                &&& fin.wf()
                &&& r.no_duplicates()
                &&& forall|i: int|
                    0 <= i < removed.len() ==> self.tokens.contains_key(#[trigger] removed[i].0)
                        && removed[i].1 == self.tokens[removed[i].0]
                &&& forall|t: T| #[trigger]
                    fin.tokens.contains_key(t) <==> self.tokens.contains_key(t) && !r.contains(t)
                &&& forall|t: T| #[trigger]
                    r.contains(t) <==> exists|a: T| #[trigger]
                        self.tokens_containing(fact).contains(a) && self.reaches(t, a)
            }),
    {
        let affected = self.tokens_containing(fact);
        self.lemma_retraction_roots(affected, affected_order);
        let roots = self.retraction_roots(affected, affected_order);
        self.lemma_retract_fact(fact, roots, order);
    }
}

} // verus!
