//! Token storage with reverse indices for efficient retraction.
//!
//! Tokens represent partial matches through the beta network. They have stable
//! identities to support efficient retraction and cascading deletes.

use std::cell::{Cell, RefCell};

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use slotmap::SlotMap;
use smallvec::SmallVec;

use crate::binding::{BoundField, ValueRef};
use crate::fact::FactId;

mod reverse;
use reverse::ReverseTokens;

/// Identifier for a node in the Rete network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NodeId(pub u32);

slotmap::new_key_type! {
    /// Unique identifier for a token within the token store.
    pub struct TokenId;
}

/// A token representing a partial match through the beta network.
///
/// Each token stores only the single fact matched at *this* level of the
/// network (or `None` for pass-through tokens created by Negative/NCC/Exists
/// nodes) and what its join binds of that fact. The complete fact list can be
/// reconstructed by walking the parent chain via
/// [`TokenStore::collect_all_facts`], and [`TokenStore::value`] finds there what
/// earlier joins bind.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Token {
    /// The fact matched at this level, or `None` for pass-through tokens.
    pub fact: Option<FactId>,
    /// What the join of this level binds, in its order. A value is missing if the
    /// fact does not have the field. Snapshots leave this out, as it is in the fact
    /// ([`ReteNetwork::restore`](crate::ReteNetwork::restore)).
    #[cfg_attr(feature = "serde", serde(skip, default))]
    pub values: BoundValues,
    pub parent: Option<TokenId>,
    pub owner_node: NodeId,
}

/// Parent-first work list for a single withdrawal. A leaf or short chain
/// needs no heap allocation. Larger subtrees spill only for this operation.
pub(crate) type Subtree = SmallVec<[TokenId; 4]>;

/// What one join binds of a fact.
pub type BoundValues = SmallVec<[Option<ValueRef>; 2]>;

/// What a join test reads of the partial match on its left.
pub(crate) trait HeldValues {
    fn held(&self, field: BoundField) -> Option<&ValueRef>;
}

/// The start of a rule, before any fact.
impl HeldValues for () {
    fn held(&self, _field: BoundField) -> Option<&ValueRef> {
        None
    }
}

/// Values without a network, for tests of functions that only read them.
#[cfg(any(test, kani))]
impl HeldValues for BoundValues {
    fn held(&self, field: BoundField) -> Option<&ValueRef> {
        self.get(field.index as usize)?.as_ref()
    }
}

/// The values of a token and of those that it extends.
#[derive(Clone, Copy)]
pub(crate) struct TokenValues<'s> {
    store: &'s TokenStore,
    token: &'s Token,
}

impl<'s> TokenValues<'s> {
    /// Read many of the values, those of the latest joins first.
    pub(crate) fn cursor(self) -> ValueCursor<'s> {
        ValueCursor {
            values: self,
            at: self.token,
        }
    }
}

/// Goes back through a partial match while it reads what this holds, so that all the
/// values of a rule take only one way through its conditions.
pub(crate) struct ValueCursor<'s> {
    values: TokenValues<'s>,
    at: &'s Token,
}

impl<'s> ValueCursor<'s> {
    pub(crate) fn read(&mut self, field: BoundField) -> Option<&'s ValueRef> {
        // Each join has a greater number than those before it.
        if self.at.owner_node.0 < field.node.0 {
            self.at = self.values.token;
        }
        while self.at.owner_node != field.node {
            self.at = self.values.store.before(self.at)?;
        }
        self.at.values.get(field.index as usize)?.as_ref()
    }
}

impl HeldValues for TokenValues<'_> {
    #[inline]
    fn held(&self, field: BoundField) -> Option<&ValueRef> {
        self.store.value_from(self.token, field)
    }
}

/// The values of a partial match for the tests of a node.
///
/// A node can compare a field with any number of variables, as in `?y&~?a&~?b&~?c`. They
/// come in the order of the tests, and the way back to the join that binds one can be as
/// long as the rule. If tests read values from far back, this remembers the way, so that
/// it is gone once for all of them. Most rules are short, and there each value is looked
/// up on its own.
pub(crate) struct TestValues<'s> {
    values: TokenValues<'s>,
    /// Whether something has been read from far back.
    far: Cell<bool>,
    /// The tokens from [`Self::NEAR`] steps back on, as far as they have been needed.
    way: RefCell<SmallVec<[&'s Token; 8]>>,
    /// The place in `way` that has been read last.
    last: Cell<usize>,
}

impl<'s> TestValues<'s> {
    const NEAR: usize = 4;

    fn token_of(&self, node: NodeId) -> Option<&'s Token> {
        // Each join has a greater number than those before it.
        let way = self.way.borrow();
        if way
            .first()
            .is_some_and(|first| first.owner_node.0 >= node.0)
        {
            // Many tests read one condition after another.
            let last = self.last.get();
            for place in [last.wrapping_sub(1), last + 1] {
                if let Some(token) = way.get(place).filter(|it| it.owner_node == node) {
                    self.last.set(place);
                    return Some(token);
                }
            }
            drop(way);
            return self.token_far_back(node);
        }
        drop(way);
        let store = self.values.store;
        let mut token = self.values.token;
        for _ in 0..Self::NEAR {
            if token.owner_node == node {
                return Some(token);
            }
            token = store.before(token)?;
        }
        if !self.far.replace(true) {
            return store.token_from(token, node);
        }
        self.way.borrow_mut().push(token);
        self.token_far_back(node)
    }

    fn token_far_back(&self, node: NodeId) -> Option<&'s Token> {
        let way = &mut *self.way.borrow_mut();
        let mut place = way.partition_point(|token| token.owner_node.0 > node.0);
        while place == way.len() {
            let next = self.values.store.before(way.last()?)?;
            way.push(next);
            place += usize::from(next.owner_node.0 > node.0);
        }
        self.last.set(place);
        way.get(place).copied().filter(|it| it.owner_node == node)
    }
}

impl HeldValues for TestValues<'_> {
    #[inline]
    fn held(&self, field: BoundField) -> Option<&ValueRef> {
        let token = self.token_of(field.node)?;
        token.values.get(field.index as usize)?.as_ref()
    }
}

/// Token storage with reverse indices for efficient retraction.
///
/// Maintains two reverse indices:
/// - `fact_to_tokens`: Maps `FactId` to all tokens that reference it
/// - `parent_to_children`: Maps parent `TokenId` to all its children
///
/// These indices enable efficient cascading deletion when facts are retracted.
///
/// Tokens also remember in which order they came, since CLIPS visits and retracts
/// partial matches by age. A clock that goes on by one each time gives them numbers.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TokenStore {
    pub(crate) tokens: SlotMap<TokenId, Token>,
    pub(crate) sequence_matches:
        slotmap::SparseSecondaryMap<TokenId, SmallVec<[usize; 2]>, rustc_hash::FxBuildHasher>,
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) fact_to_tokens: HashMap<FactId, ReverseTokens>,
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) parent_to_children: HashMap<TokenId, ReverseTokens>,
    /// When each token was inserted.
    pub(crate) births: slotmap::SecondaryMap<TokenId, u64>,
    /// When a token entered some of the nodes below its own, in this order. The nodes
    /// that it entered next, up to the one of another entry, count as entered at the same
    /// time. Most tokens have none, as their births tell everything that matters
    /// (`rete/copies.rs`).
    pub(crate) entries: slotmap::SparseSecondaryMap<
        TokenId,
        SmallVec<[(NodeId, u64); 1]>,
        rustc_hash::FxBuildHasher,
    >,
    /// The time that the next birth or entry gets.
    pub(crate) next_birth: u64,
}

impl TokenStore {
    /// Create a new, empty token store.
    #[must_use]
    pub fn new() -> Self {
        Self {
            tokens: SlotMap::with_key(),
            sequence_matches: slotmap::SparseSecondaryMap::default(),
            fact_to_tokens: HashMap::default(),
            parent_to_children: HashMap::default(),
            births: slotmap::SecondaryMap::new(),
            entries: slotmap::SparseSecondaryMap::default(),
            next_birth: 0,
        }
    }

    /// Insert a token into the store.
    ///
    /// Updates both reverse indices (`fact_to_tokens` and `parent_to_children`).
    ///
    /// Returns the unique `TokenId` assigned to the token.
    pub fn insert(&mut self, token: Token) -> TokenId {
        let parent = token.parent;
        let fact = token.fact;

        let birth = self.tick();
        let id = self.tokens.insert(token);
        self.births.insert(id, birth);

        // Update fact_to_tokens index (single fact per token)
        if let Some(fact_id) = fact {
            let inserted = self.fact_to_tokens.entry(fact_id).or_default().insert(id);
            debug_assert!(inserted, "duplicate TokenId in fact_to_tokens index");
        }

        // Update parent_to_children index
        if let Some(parent_id) = parent {
            let inserted = self
                .parent_to_children
                .entry(parent_id)
                .or_default()
                .insert(id);
            debug_assert!(inserted, "duplicate TokenId in parent_to_children index");
        }

        id
    }

    /// Take the next number of the clock.
    pub(crate) fn tick(&mut self) -> u64 {
        let now = self.next_birth;
        self.next_birth += 1;
        now
    }

    /// Note that a token enters a node below its own now.
    pub(crate) fn note_entry(&mut self, id: TokenId, node: NodeId) {
        if self.tokens.contains_key(id) {
            let now = self.tick();
            if let Some(entries) = self.entries.get_mut(id) {
                entries.push((node, now));
            } else {
                self.entries.insert(id, smallvec::smallvec![(node, now)]);
            }
        }
    }

    /// The entries that have been noted for a token.
    pub(crate) fn entries_of(&self, id: TokenId) -> &[(NodeId, u64)] {
        self.entries.get(id).map_or(&[], SmallVec::as_slice)
    }

    /// The number of entries of all tokens.
    pub(crate) fn noted_entries(&self) -> usize {
        self.entries.values().map(SmallVec::len).sum()
    }

    /// Insert a positive sequence match while preserving its positional identity.
    pub fn insert_sequence_match(
        &mut self,
        token: Token,
        lengths: SmallVec<[usize; 2]>,
    ) -> TokenId {
        let id = self.insert(token);
        self.sequence_matches.insert(id, lengths);
        id
    }

    /// Capture lengths associated with this token's original fact match.
    #[must_use]
    pub fn match_lengths(&self, id: TokenId) -> Option<&[usize]> {
        self.sequence_matches.get(id).map(SmallVec::as_slice)
    }

    /// Remove a single token from the store.
    ///
    /// Updates both reverse indices and prunes empty entries.
    /// Does NOT cascade to children.
    ///
    /// Returns the removed token if it existed, or `None` if not found.
    pub fn remove(&mut self, id: TokenId) -> Option<Token> {
        let token = self.tokens.remove(id)?;
        self.births.remove(id);
        // Only sequence joins record split lengths; skip the lookup otherwise.
        if !self.sequence_matches.is_empty() {
            self.sequence_matches.remove(id);
        }
        if !self.entries.is_empty() {
            self.entries.remove(id);
        }

        if let Some(fact_id) = token.fact {
            reverse::unlink(&mut self.fact_to_tokens, fact_id, id);
        }
        if let Some(parent_id) = token.parent {
            reverse::unlink(&mut self.parent_to_children, parent_id, id);
        }

        // Also remove the entry where this token is the parent (if it has children)
        // This orphans the children, which is acceptable for non-cascading remove
        self.parent_to_children.remove(&id);

        Some(token)
    }

    /// Remove a token and all its descendants.
    ///
    /// Uses the `parent_to_children` index to efficiently find and remove all
    /// descendants. Uses an iterative stack-based traversal to avoid recursion.
    ///
    /// Returns all removed `(TokenId, Token)` pairs in arbitrary order.
    pub fn remove_cascade(&mut self, root_id: TokenId) -> Vec<(TokenId, Token)> {
        debug_assert!(self.tokens.contains_key(root_id), "root token must exist");

        let mut subtree = Subtree::new();
        self.collect_subtree(root_id, &mut subtree);
        let mut removed = Vec::with_capacity(subtree.len());
        for id in subtree {
            if let Some(token) = self.remove(id) {
                removed.push((id, token));
            }
        }
        removed
    }

    /// All matches that depend on a fact, each exactly once.
    pub(crate) fn depending_on(&self, fact: FactId) -> Subtree {
        let mut removed = Subtree::new();
        let Some(references) = self.fact_to_tokens.get(&fact) else {
            return removed;
        };
        // The only direct reference cannot have another one above it.
        if let ReverseTokens::One(root) = references {
            self.collect_subtree(*root, &mut removed);
        } else {
            // Several levels can match the same fact. Keep the same root
            // selection and traversal order as a general cascade.
            let affected: HashSet<_> = self.tokens_containing(fact).collect();
            removed.reserve_exact(affected.len());
            for root in self.retraction_roots(&affected) {
                self.collect_subtree(root, &mut removed);
            }
        }
        removed
    }

    /// Append a token and all its descendants to `subtree`, each token before
    /// its children.
    pub(crate) fn collect_subtree(&self, root_id: TokenId, subtree: &mut Subtree) {
        let mut next = subtree.len();
        subtree.push(root_id);
        while let Some(&id) = subtree.get(next) {
            if let Some(children) = self.parent_to_children.get(&id) {
                // Extend from the set directly so a wide fanout supplies
                // its length before the first child is appended.
                subtree.extend(children.into_iter().copied());
            }
            next += 1;
        }
    }

    /// When a token was inserted. A later one has a greater number.
    pub(crate) fn birth(&self, id: TokenId) -> u64 {
        self.births.get(id).copied().unwrap_or_default()
    }

    /// Remove all tokens and clear all indices.
    pub fn clear(&mut self) {
        self.tokens.clear();
        self.births.clear();
        self.entries.clear();
        self.next_birth = 0;
        self.sequence_matches.clear();
        self.fact_to_tokens.clear();
        self.parent_to_children.clear();
    }

    /// Reconstruct the ordered fact list for a token by walking the parent chain.
    ///
    /// Returns facts in pattern order (root first, current last).
    /// Pass-through tokens (`fact == None`) are skipped.
    pub fn collect_all_facts(&self, token_id: TokenId) -> SmallVec<[FactId; 4]> {
        // Walk up to root, collecting ancestors
        let mut chain = SmallVec::<[TokenId; 8]>::new();
        let mut current = Some(token_id);
        while let Some(id) = current {
            chain.push(id);
            current = self.tokens.get(id).and_then(|t| t.parent);
        }

        // Walk back down (reverse), collecting facts
        let mut facts = SmallVec::new();
        for &id in chain.iter().rev() {
            if let Some(token) = self.tokens.get(id) {
                if let Some(fact_id) = token.fact {
                    facts.push(fact_id);
                }
            }
        }
        facts
    }

    /// What a token, or one that it extends, holds of a fact.
    #[must_use]
    pub fn value(&self, id: TokenId, field: BoundField) -> Option<&ValueRef> {
        self.value_from(self.tokens.get(id)?, field)
    }

    /// Everything that a token holds, unless it is gone.
    pub(crate) fn values_of(&self, id: TokenId) -> Option<TokenValues<'_>> {
        let token = self.tokens.get(id)?;
        Some(TokenValues { store: self, token })
    }

    /// Everything that a token holds, for the tests of a node.
    pub(crate) fn values_for_tests(&self, id: TokenId) -> Option<TestValues<'_>> {
        Some(TestValues {
            values: self.values_of(id)?,
            far: Cell::new(false),
            way: RefCell::new(SmallVec::new()),
            last: Cell::new(0),
        })
    }

    /// The token that a token extends.
    #[inline]
    fn before<'s>(&'s self, token: &'s Token) -> Option<&'s Token> {
        #[cfg(test)]
        STEPS.with(|count| count.set(count.get() + 1));
        self.tokens.get(token.parent?)
    }

    /// The token of a node among a token and those that it extends.
    #[inline]
    fn token_from<'s>(&'s self, mut token: &'s Token, node: NodeId) -> Option<&'s Token> {
        while token.owner_node != node {
            token = self.before(token)?;
        }
        Some(token)
    }

    fn value_from<'s>(&'s self, token: &'s Token, field: BoundField) -> Option<&'s ValueRef> {
        let token = self.token_from(token, field.node)?;
        token.values.get(field.index as usize)?.as_ref()
    }

    /// Return an iterator over all tokens that contain the given fact.
    pub fn tokens_containing(&self, fact_id: FactId) -> impl Iterator<Item = TokenId> + '_ {
        self.fact_to_tokens
            .get(&fact_id)
            .into_iter()
            .flatten()
            .copied()
    }

    /// Return an iterator over the direct children of a token.
    pub fn children(&self, id: TokenId) -> impl Iterator<Item = TokenId> + '_ {
        self.parent_to_children
            .get(&id)
            .into_iter()
            .flatten()
            .copied()
    }

    /// Given a set of affected tokens, return only those that are retraction roots.
    ///
    /// A token is a retraction root if none of its ancestors are in the affected set.
    /// This prevents cascading from both a token and its ancestor (which would be
    /// redundant and incorrect).
    pub fn retraction_roots(&self, affected: &HashSet<TokenId>) -> Vec<TokenId> {
        let mut roots = Vec::new();

        for &token_id in affected {
            let mut is_root = true;
            let mut current = token_id;

            // Walk up the parent chain
            while let Some(token) = self.tokens.get(current) {
                if let Some(parent_id) = token.parent {
                    if affected.contains(&parent_id) {
                        // An ancestor is also affected, so this is not a root
                        is_root = false;
                        break;
                    }
                    current = parent_id;
                } else {
                    // Reached the top of the chain
                    break;
                }
            }

            if is_root {
                roots.push(token_id);
            }
        }

        roots
    }

    /// Get a reference to a token by ID.
    #[must_use]
    pub fn get(&self, id: TokenId) -> Option<&Token> {
        self.tokens.get(id)
    }

    /// Returns the number of tokens in the store.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    /// Returns `true` if the store contains no tokens.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// Verify internal consistency of all indices.
    ///
    /// Available in all profiles so dependent crates can run release tests.
    pub fn debug_assert_consistency(&self) {
        self.validate_consistency()
            .expect("inconsistent engine state");
    }

    /// Validate internal indexes without panicking.
    #[doc(hidden)]
    #[allow(clippy::too_many_lines)]
    pub fn validate_consistency(&self) -> Result<(), String> {
        for (id, _) in &self.sequence_matches {
            crate::snapshot::require!(
                self.tokens
                    .get(id)
                    .is_some_and(|token| token.fact.is_some()),
                "sequence match metadata references a missing or factless token"
            );
        }
        // 1. Every TokenId in fact_to_tokens exists in the tokens SlotMap
        for (fact_id, token_ids) in &self.fact_to_tokens {
            for &token_id in token_ids {
                crate::snapshot::require!(
                    self.tokens.contains_key(token_id),
                    "fact_to_tokens references non-existent token {token_id:?} for fact {fact_id:?}"
                );
            }
        }

        // 2. Every TokenId in parent_to_children (both keys and values) exists in tokens
        for (&parent_id, children) in &self.parent_to_children {
            crate::snapshot::require!(
                self.tokens.contains_key(parent_id),
                "parent_to_children has non-existent parent {parent_id:?}"
            );
            for &child_id in children {
                crate::snapshot::require!(
                    self.tokens.contains_key(child_id),
                    "parent_to_children references non-existent child {child_id:?}"
                );
            }
        }

        // 3. For every token with a fact, it is correctly reflected in fact_to_tokens
        for (token_id, token) in &self.tokens {
            if let Some(fact_id) = token.fact {
                let indexed_tokens = self.fact_to_tokens.get(&fact_id);
                crate::snapshot::require!(
                    indexed_tokens.is_some(),
                    "token {token_id:?} has fact {fact_id:?} but fact_to_tokens has no entry"
                );
                crate::snapshot::require!(
                    indexed_tokens.unwrap().contains(token_id),
                    "token {token_id:?} has fact {fact_id:?} but is not in fact_to_tokens index"
                );
            }
        }

        // 4. For every token with a parent that still exists, the parent's children list contains it
        for (token_id, token) in &self.tokens {
            if let Some(parent_id) = token.parent {
                // Only check if parent still exists (orphaned tokens are allowed after non-cascading remove)
                if self.tokens.contains_key(parent_id) {
                    let children = self.parent_to_children.get(&parent_id);
                    crate::snapshot::require!(
                        children.is_some(),
                        "token {token_id:?} has parent {parent_id:?} but parent has no children entry"
                    );
                    crate::snapshot::require!(
                        children.unwrap().contains(token_id),
                        "token {token_id:?} has parent {parent_id:?} but is not in parent's children list"
                    );
                }
            }
        }

        // 5. Every token has a place in the order of insertion
        let mut births = HashSet::default();
        crate::snapshot::require!(
            self.births.len() == self.tokens.len(),
            "token births do not match the tokens"
        );
        crate::snapshot::require!(
            self.next_birth <= crate::snapshot::MAX_TOKEN_COUNTER,
            "token births are out of range"
        );
        for (token_id, &birth) in &self.births {
            crate::snapshot::require!(
                self.tokens.contains_key(token_id)
                    && birth < self.next_birth
                    && births.insert(birth),
                "invalid birth of token {token_id:?}"
            );
        }
        for (token_id, entries) in &self.entries {
            let token = self.tokens.get(token_id);
            crate::snapshot::require!(
                !entries.is_empty() && token.is_some_and(|token| token.fact.is_some()),
                "entry of token {token_id:?}, which is missing or has no fact"
            );
            let mut previous = self.birth(token_id);
            for &(_, time) in entries {
                crate::snapshot::require!(
                    previous < time && time < self.next_birth && births.insert(time),
                    "invalid entry of token {token_id:?}"
                );
                previous = time;
            }
        }

        // 6. No empty sets exist in the index maps
        for (fact_id, tokens) in &self.fact_to_tokens {
            crate::snapshot::require!(
                !tokens.is_empty(),
                "fact_to_tokens has empty entry for fact {fact_id:?}"
            );
        }

        for (parent_id, children) in &self.parent_to_children {
            crate::snapshot::require!(
                !children.is_empty(),
                "parent_to_children has empty entry for parent {parent_id:?}"
            );
        }
        Ok(())
    }
}

impl Default for TokenStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
thread_local! {
    /// How many steps back through partial matches this thread has made for values.
    pub(crate) static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    // Helper to create a minimal token for testing
    fn make_token(fact: Option<FactId>, parent: Option<TokenId>, owner_node: NodeId) -> Token {
        Token {
            fact,
            values: BoundValues::new(),
            parent,
            owner_node,
        }
    }

    // Helper to create distinct FactIds for testing
    fn make_fact_ids(n: usize) -> Vec<FactId> {
        let mut temp: SlotMap<FactId, ()> = SlotMap::with_key();
        (0..n).map(|_| temp.insert(())).collect()
    }

    #[test]
    fn shared_fact_and_parent_indices_empty_and_refill_after_promotion() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(2);
        let root = store.insert(make_token(None, None, NodeId(0)));
        let mut last_birth = store.birth(root);
        for _ in 0..2 {
            let mut leaves = HashSet::default();
            let mut siblings = Vec::new();
            for _ in 0..5 {
                let child = store.insert(make_token(Some(facts[0]), Some(root), NodeId(1)));
                let leaf = store.insert(make_token(Some(facts[1]), Some(child), NodeId(2)));
                assert!(last_birth < store.birth(child) && store.birth(child) < store.birth(leaf));
                last_birth = store.birth(leaf);
                siblings.push((child, leaf));
                leaves.insert(leaf);
            }
            assert!(matches!(
                store.parent_to_children[&root],
                ReverseTokens::Many(_)
            ));
            assert!(matches!(
                store.fact_to_tokens[&facts[1]],
                ReverseTokens::Many(_)
            ));
            for index in [3, 1, 0, 4, 2] {
                let (child, leaf) = siblings[index];
                let removed = store.remove_cascade(child);
                assert_eq!(removed.len(), 2);
                assert!(store.get(leaf).is_none());
                leaves.remove(&leaf);
                assert_eq!(
                    store.tokens_containing(facts[1]).collect::<HashSet<_>>(),
                    leaves
                );
                store.debug_assert_consistency();
            }
            assert!(store.parent_to_children.is_empty());
            assert!(store.fact_to_tokens.is_empty());
        }
    }

    #[test]
    fn new_store_is_empty() {
        let store = TokenStore::new();
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn sequence_match_metadata_follows_token_lifecycle() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(1);
        let parent = store.insert(make_token(None, None, NodeId(0)));
        let first = store.insert_sequence_match(
            make_token(Some(facts[0]), Some(parent), NodeId(1)),
            smallvec::smallvec![1, 3],
        );
        let second = store.insert_sequence_match(
            make_token(Some(facts[0]), Some(parent), NodeId(1)),
            smallvec::smallvec![3, 1],
        );
        assert_eq!(store.match_lengths(first), Some([1, 3].as_slice()));
        assert_eq!(store.match_lengths(second), Some([3, 1].as_slice()));
        store.remove(first);
        assert!(store.match_lengths(first).is_none());
        assert!(store.match_lengths(second).is_some());
        store.remove_cascade(parent);
        assert!(store.sequence_matches.is_empty());
        store.debug_assert_consistency();
        let final_token = store.insert_sequence_match(
            make_token(Some(facts[0]), None, NodeId(1)),
            smallvec::smallvec![0],
        );
        store.clear();
        assert!(store.match_lengths(final_token).is_none());
    }

    /// The variables of a rule are in the order of `variable_order`, so its cursor goes
    /// through the conditions once, however many variables there are.
    #[test]
    fn a_cursor_goes_back_through_a_match_once() {
        use crate::beta::variable_order;
        use crate::binding::VarId;
        use crate::value::Value;

        let mut store = TokenStore::new();
        let mut last = None;
        for node in 0..10_u32 {
            let values = [node * 10, node * 10 + 1]
                .map(i64::from)
                .map(Value::Integer);
            let mut token = make_token(None, last, NodeId(node));
            token.values = values.map(ValueRef::new).map(Some).into_iter().collect();
            last = Some(store.insert(token));
        }
        let last = last.unwrap();
        let field = |node, index| BoundField {
            node: NodeId(node),
            index,
        };
        let holds = |value: Option<&ValueRef>, expected: u32| matches!(value.map(|it| &**it), Some(Value::Integer(it)) if *it == i64::from(expected));
        let numbered = (0..)
            .map(VarId)
            .zip((0..10).flat_map(|node| [(node, 0), (node, 1)]));
        let mut fields: Vec<_> = numbered
            .map(|(variable, (node, index))| (variable, field(node, index)))
            .collect();
        fields.sort_by_key(variable_order);

        let mut cursor = store.values_of(last).unwrap().cursor();
        let mut at = NodeId(10);
        for (_, field) in fields {
            assert!(holds(cursor.read(field), field.node.0 * 10 + field.index));
            assert!(cursor.at.owner_node.0 <= at.0, "never back to a later join");
            at = cursor.at.owner_node;
        }
        // Any other order finds the values too.
        for (node, index) in [(9, 1), (3, 0), (7, 1), (0, 0), (0, 1)] {
            assert!(holds(cursor.read(field(node, index)), node * 10 + index));
        }
        assert!(cursor.read(field(4, 2)).is_none());
        assert!(cursor.read(field(20, 0)).is_none());
        assert!(holds(cursor.read(field(9, 0)), 90));
    }

    /// However many tests a node has, and in whatever order, the values that they read of a
    /// partial match take one way through it and a few steps each.
    #[test]
    fn many_tests_go_back_through_a_match_once() {
        use crate::value::Value;

        const NODES: usize = 100;
        let node = |place: usize| NodeId(u32::try_from(2 * place).unwrap());
        let mut store = TokenStore::new();
        let mut last = None;
        for place in 0..NODES {
            let mut token = make_token(None, last, node(place));
            let value = Value::Integer(node(place).0.into());
            token.values = smallvec::smallvec![Some(ValueRef::new(value))];
            last = Some(store.insert(token));
        }
        let steps = |reads: &[usize]| {
            let before = STEPS.with(Cell::get);
            let held = store.values_for_tests(last.unwrap()).unwrap();
            for &place in reads {
                let field = |node| BoundField { node, index: 0 };
                let value = held.held(field(node(place))).map(|it| &**it);
                let expected = i64::from(node(place).0);
                assert!(matches!(value, Some(Value::Integer(it)) if *it == expected));
                // No join has a number in between.
                assert!(held.held(field(NodeId(node(place).0 + 1))).is_none());
            }
            STEPS.with(Cell::get) - before
        };
        let forward: Vec<_> = (0..NODES).collect();
        let backward: Vec<_> = (0..NODES).rev().collect();
        let mixed: Vec<_> = (0..NODES).map(|place| place * 37 % NODES).collect();
        for reads in [&forward, &backward, &mixed] {
            let near = 2 * TestValues::NEAR * reads.len();
            // The first value from far back is looked up like one from nearby.
            assert!(steps(reads) <= near + 2 * NODES);
        }
    }

    #[test]
    fn births_follow_insertion_even_if_ids_are_reused() {
        let mut store = TokenStore::new();
        let first = store.insert(make_token(None, None, NodeId(0)));
        let second = store.insert(make_token(None, None, NodeId(0)));
        store.remove(first);
        let third = store.insert(make_token(None, None, NodeId(0)));
        assert!(store.birth(second) < store.birth(third));
        store.debug_assert_consistency();

        let births = store.births.clone();
        store.births.remove(second);
        store.validate_consistency().unwrap_err();
        store.births.clone_from(&births);
        store.births[third] = store.births[second];
        store.validate_consistency().unwrap_err();
        store.births.clone_from(&births);
        for next in [store.birth(third), u64::MAX] {
            store.next_birth = next;
            store.validate_consistency().unwrap_err();
        }
    }

    #[test]
    fn insert_and_get() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(1);
        let token = make_token(Some(facts[0]), None, NodeId(0));

        let id = store.insert(token);

        assert_eq!(store.len(), 1);
        assert!(store.get(id).is_some());
    }

    #[test]
    fn insert_updates_fact_to_tokens_index() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(2);

        let id0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let id1 = store.insert(make_token(Some(facts[1]), Some(id0), NodeId(1)));

        let tokens_for_fact0: Vec<_> = store.tokens_containing(facts[0]).collect();
        assert_eq!(tokens_for_fact0.len(), 1);
        assert_eq!(tokens_for_fact0[0], id0);

        let tokens_for_fact1: Vec<_> = store.tokens_containing(facts[1]).collect();
        assert_eq!(tokens_for_fact1.len(), 1);
        assert_eq!(tokens_for_fact1[0], id1);
    }

    #[test]
    fn insert_updates_parent_to_children_index() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(2);

        let parent_token = make_token(Some(facts[0]), None, NodeId(0));
        let parent_id = store.insert(parent_token);

        let child_token = make_token(Some(facts[1]), Some(parent_id), NodeId(1));
        let child_id = store.insert(child_token);

        let children: Vec<_> = store.children(parent_id).collect();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0], child_id);
    }

    #[test]
    fn insert_passthrough_token_not_indexed() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(1);

        // Root token with a fact
        let root = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        // Pass-through token (fact = None)
        let _pt = store.insert(make_token(None, Some(root), NodeId(1)));

        // Only the root should be in the fact index
        let tokens_for_fact: Vec<_> = store.tokens_containing(facts[0]).collect();
        assert_eq!(tokens_for_fact.len(), 1);
        assert_eq!(tokens_for_fact[0], root);

        assert_eq!(store.len(), 2);
    }

    #[test]
    fn remove_single_token() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(1);
        let token = make_token(Some(facts[0]), None, NodeId(0));

        let id = store.insert(token);
        assert_eq!(store.len(), 1);

        let removed = store.remove(id);
        assert!(removed.is_some());
        assert_eq!(store.len(), 0);
        assert!(store.get(id).is_none());
    }

    #[test]
    fn remove_cleans_fact_index() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(1);
        let token = make_token(Some(facts[0]), None, NodeId(0));

        let id = store.insert(token);
        store.remove(id);

        let tokens_for_fact: Vec<_> = store.tokens_containing(facts[0]).collect();
        assert!(tokens_for_fact.is_empty());
    }

    #[test]
    fn remove_cleans_parent_index() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(2);

        let parent_token = make_token(Some(facts[0]), None, NodeId(0));
        let parent_id = store.insert(parent_token);

        let child_token = make_token(Some(facts[1]), Some(parent_id), NodeId(1));
        let child_id = store.insert(child_token);

        store.remove(child_id);

        let children: Vec<_> = store.children(parent_id).collect();
        assert!(children.is_empty());
    }

    #[test]
    fn remove_prunes_empty_entries() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(1);
        let token = make_token(Some(facts[0]), None, NodeId(0));

        let id = store.insert(token);
        assert!(store.fact_to_tokens.contains_key(&facts[0]));

        store.remove(id);

        // Empty entry should be pruned
        assert!(!store.fact_to_tokens.contains_key(&facts[0]));
    }

    #[test]
    fn remove_nonexistent_returns_none() {
        let mut store = TokenStore::new();
        let mut temp: SlotMap<TokenId, ()> = SlotMap::with_key();
        let fake_id = temp.insert(());

        let result = store.remove(fake_id);
        assert!(result.is_none());
    }

    #[test]
    fn remove_cascade_removes_subtree() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(4);

        // Build a tree:
        //     t0
        //    /  \
        //   t1   t2
        //   |
        //   t3

        let t0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let t1 = store.insert(make_token(Some(facts[1]), Some(t0), NodeId(1)));
        let t2 = store.insert(make_token(Some(facts[2]), Some(t0), NodeId(2)));
        let t3 = store.insert(make_token(Some(facts[3]), Some(t1), NodeId(3)));

        assert_eq!(store.len(), 4);

        // Cascade from t1 should remove t1 and t3, but not t0 or t2
        let removed = store.remove_cascade(t1);

        assert_eq!(removed.len(), 2);
        assert_eq!(store.len(), 2);
        assert!(store.get(t0).is_some());
        assert!(store.get(t1).is_none());
        assert!(store.get(t2).is_some());
        assert!(store.get(t3).is_none());
    }

    #[test]
    fn remove_cascade_returns_all_removed() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(3);

        let t0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let t1 = store.insert(make_token(Some(facts[1]), Some(t0), NodeId(1)));
        let t2 = store.insert(make_token(Some(facts[2]), Some(t0), NodeId(2)));

        let removed = store.remove_cascade(t0);

        assert_eq!(removed.len(), 3);

        let removed_ids: HashSet<_> = removed.iter().map(|(id, _)| *id).collect();
        assert!(removed_ids.contains(&t0));
        assert!(removed_ids.contains(&t1));
        assert!(removed_ids.contains(&t2));
    }

    #[test]
    fn remove_cascade_on_leaf_removes_just_leaf() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(2);

        let t0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let t1 = store.insert(make_token(Some(facts[1]), Some(t0), NodeId(1)));

        let removed = store.remove_cascade(t1);

        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].0, t1);
        assert!(store.get(t0).is_some());
    }

    #[test]
    fn tokens_containing_returns_correct_set() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(2);

        // Two tokens referencing the same fact
        let t0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let t1 = store.insert(make_token(Some(facts[0]), None, NodeId(1)));
        let _t2 = store.insert(make_token(Some(facts[1]), None, NodeId(2)));

        // fact[0] should be in t0 and t1
        let tokens: Vec<_> = store.tokens_containing(facts[0]).collect();
        assert_eq!(tokens.len(), 2);
        assert!(tokens.contains(&t0));
        assert!(tokens.contains(&t1));
    }

    #[test]
    fn children_returns_direct_children_only() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(3);

        // Build: t0 -> t1 -> t2
        let t0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let t1 = store.insert(make_token(Some(facts[1]), Some(t0), NodeId(1)));
        let _t2 = store.insert(make_token(Some(facts[2]), Some(t1), NodeId(2)));

        // t0's children should only be t1, not t2
        let children: Vec<_> = store.children(t0).collect();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0], t1);
    }

    #[test]
    fn retraction_roots_filters_to_minimal_set() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(4);

        // Build: t0 -> t1 -> t2, and separate t3
        let t0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let t1 = store.insert(make_token(Some(facts[1]), Some(t0), NodeId(1)));
        let t2 = store.insert(make_token(Some(facts[2]), Some(t1), NodeId(2)));
        let t3 = store.insert(make_token(Some(facts[3]), None, NodeId(3)));

        // If t0, t1, and t2 are all affected, only t0 should be a root
        // t3 is independent, so it's also a root
        let mut affected = HashSet::default();
        affected.insert(t0);
        affected.insert(t1);
        affected.insert(t2);
        affected.insert(t3);

        let roots = store.retraction_roots(&affected);

        assert_eq!(roots.len(), 2);
        assert!(roots.contains(&t0));
        assert!(roots.contains(&t3));
    }

    #[test]
    fn retraction_roots_all_independent_are_all_roots() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(3);

        let t0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let t1 = store.insert(make_token(Some(facts[1]), None, NodeId(1)));
        let t2 = store.insert(make_token(Some(facts[2]), None, NodeId(2)));

        let mut affected = HashSet::default();
        affected.insert(t0);
        affected.insert(t1);
        affected.insert(t2);

        let roots = store.retraction_roots(&affected);

        assert_eq!(roots.len(), 3);
        assert!(roots.contains(&t0));
        assert!(roots.contains(&t1));
        assert!(roots.contains(&t2));
    }

    #[test]
    fn consistency_check_passes_on_valid_store() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(3);

        let t0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let t1 = store.insert(make_token(Some(facts[1]), Some(t0), NodeId(1)));
        let _t2 = store.insert(make_token(Some(facts[2]), Some(t1), NodeId(2)));

        // Should not panic
        store.debug_assert_consistency();
    }

    #[test]
    fn consistency_check_after_insert_and_remove() {
        let mut store = TokenStore::new();
        let facts = make_fact_ids(5);

        let t0 = store.insert(make_token(Some(facts[0]), None, NodeId(0)));
        let t1 = store.insert(make_token(Some(facts[1]), Some(t0), NodeId(1)));
        let t2 = store.insert(make_token(Some(facts[2]), Some(t0), NodeId(2)));
        let _t3 = store.insert(make_token(Some(facts[3]), Some(t1), NodeId(3)));
        let _t4 = store.insert(make_token(Some(facts[4]), Some(t2), NodeId(4)));

        store.debug_assert_consistency();

        // Remove t1 (should clean up t1's references but leave t3)
        store.remove(t1);
        store.debug_assert_consistency();

        // Cascade from t2
        store.remove_cascade(t2);
        store.debug_assert_consistency();
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    // ---------------------------------------------------------------------------
    // Operation enum
    // ---------------------------------------------------------------------------

    /// One mutation step applied to both the real `TokenStore` and the shadow model.
    #[derive(Clone, Debug)]
    enum Op {
        /// Insert a root token (no parent) referencing `fact_ids[fact_idx % len]`.
        InsertRoot { fact_idx: usize },
        /// Insert a child token whose parent is `live[parent_idx % len]`.
        InsertChild { parent_idx: usize, fact_idx: usize },
        /// Non-cascading remove of `live[idx % len]`.  No-op when store is empty.
        Remove { idx: usize },
        /// Cascading remove starting from `live[idx % len]`.  No-op when store is empty.
        RemoveCascade { idx: usize },
    }

    fn op_strategy() -> impl Strategy<Value = Op> {
        prop_oneof![
            3 => any::<usize>().prop_map(|f| Op::InsertRoot { fact_idx: f }),
            3 => (any::<usize>(), any::<usize>())
                .prop_map(|(p, f)| Op::InsertChild { parent_idx: p, fact_idx: f }),
            2 => any::<usize>().prop_map(|i| Op::Remove { idx: i }),
            1 => any::<usize>().prop_map(|i| Op::RemoveCascade { idx: i }),
        ]
    }

    fn scenario_strategy() -> impl Strategy<Value = Vec<Op>> {
        prop::collection::vec(op_strategy(), 0..100)
    }

    // ---------------------------------------------------------------------------
    // Shadow model
    // ---------------------------------------------------------------------------

    /// Tracks what the `TokenStore` should contain independently of the real
    /// implementation.
    #[derive(Default)]
    struct Model {
        /// Set of currently-live token IDs.
        live: HashSet<TokenId>,
        /// `parent_of`[id] = Some(p) means `id` was inserted with parent `p`.
        parent_of: HashMap<TokenId, Option<TokenId>>,
        /// `fact_of`[id] = the single fact for that token (None for pass-through).
        fact_of: HashMap<TokenId, Option<FactId>>,
    }

    impl Model {
        fn insert(&mut self, id: TokenId, parent: Option<TokenId>, fact: Option<FactId>) {
            self.live.insert(id);
            self.parent_of.insert(id, parent);
            self.fact_of.insert(id, fact);
        }

        /// Collect `id` and all its descendants (tokens whose ancestor chain
        /// reaches `id`) from the live set.
        fn subtree(&self, root: TokenId) -> HashSet<TokenId> {
            let mut result = HashSet::default();
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                if result.insert(id) {
                    // Push all live tokens whose direct parent is `id`
                    for &candidate in &self.live {
                        if self.parent_of.get(&candidate).copied().flatten() == Some(id) {
                            stack.push(candidate);
                        }
                    }
                }
            }
            result
        }

        /// Remove a single token from the shadow model (non-cascading).
        fn remove(&mut self, id: TokenId) {
            self.live.remove(&id);
            self.parent_of.remove(&id);
            self.fact_of.remove(&id);
        }

        /// Remove `root` and all descendants from the shadow model.
        fn remove_cascade(&mut self, root: TokenId) {
            let to_remove = self.subtree(root);
            for id in to_remove {
                self.remove(id);
            }
        }
    }

    // ---------------------------------------------------------------------------
    // Scenario runner
    // ---------------------------------------------------------------------------

    /// Run a sequence of operations on both a real `TokenStore` and a `Model`.
    ///
    /// Returns the final store, the final model, and the pre-allocated pool of
    /// `FactId` values.
    fn run_scenario(ops: &[Op]) -> (TokenStore, Model) {
        // Pre-allocate a pool of 16 distinct FactIds.
        let mut fact_pool: SlotMap<FactId, ()> = SlotMap::with_key();
        let fact_ids: Vec<FactId> = (0..16).map(|_| fact_pool.insert(())).collect();

        let mut store = TokenStore::new();
        let mut model = Model::default();
        // `live_vec` gives us an ordered snapshot of live IDs so we can index
        // into it with `idx % len`.
        let mut live_vec: Vec<TokenId> = Vec::new();

        #[allow(clippy::cast_possible_truncation)]
        let mut token_count: u32 = 0;

        for op in ops {
            match *op {
                Op::InsertRoot { fact_idx } => {
                    let fid = fact_ids[fact_idx % fact_ids.len()];
                    let t = Token {
                        fact: Some(fid),
                        values: BoundValues::new(),
                        parent: None,
                        owner_node: NodeId(token_count),
                    };
                    token_count += 1;
                    let id = store.insert(t);
                    model.insert(id, None, Some(fid));
                    live_vec.push(id);
                }
                Op::InsertChild {
                    parent_idx,
                    fact_idx,
                } => {
                    if live_vec.is_empty() {
                        // No live tokens to be a parent — treat as root insert.
                        let fid = fact_ids[fact_idx % fact_ids.len()];
                        let t = Token {
                            fact: Some(fid),
                            values: BoundValues::new(),
                            parent: None,
                            owner_node: NodeId(token_count),
                        };
                        token_count += 1;
                        let id = store.insert(t);
                        model.insert(id, None, Some(fid));
                        live_vec.push(id);
                    } else {
                        let parent_id = live_vec[parent_idx % live_vec.len()];
                        let fid = fact_ids[fact_idx % fact_ids.len()];
                        let t = Token {
                            fact: Some(fid),
                            values: BoundValues::new(),
                            parent: Some(parent_id),
                            owner_node: NodeId(token_count),
                        };
                        token_count += 1;
                        let id = store.insert(t);
                        model.insert(id, Some(parent_id), Some(fid));
                        live_vec.push(id);
                    }
                }
                Op::Remove { idx } => {
                    if live_vec.is_empty() {
                        continue;
                    }
                    let pick = idx % live_vec.len();
                    let id = live_vec.swap_remove(pick);
                    store.remove(id);
                    model.remove(id);
                }
                Op::RemoveCascade { idx } => {
                    if live_vec.is_empty() {
                        continue;
                    }
                    let pick = idx % live_vec.len();
                    let root = live_vec[pick];
                    // Compute the full subtree from the model *before* mutating.
                    let subtree = model.subtree(root);
                    store.remove_cascade(root);
                    model.remove_cascade(root);
                    // Rebuild live_vec: remove all IDs that were in the subtree.
                    live_vec.retain(|id| !subtree.contains(id));
                }
            }
        }

        (store, model)
    }

    // ---------------------------------------------------------------------------
    // Property tests
    // ---------------------------------------------------------------------------

    proptest! {
        /// After every operation the internal consistency check passes.
        #[test]
        fn arbitrary_ops_maintain_consistency(ops in scenario_strategy()) {
            // Run op-by-op so we can call consistency check after each step.
            let mut fact_pool: SlotMap<FactId, ()> = SlotMap::with_key();
            // Keep the pool small to exercise promotion and shared facts frequently.
            let fact_ids: Vec<FactId> = (0..4).map(|_| fact_pool.insert(())).collect();

            let mut store = TokenStore::new();
            let mut model = Model::default();
            let mut live_vec: Vec<TokenId> = Vec::new();

            #[allow(clippy::cast_possible_truncation)]
            let mut token_count: u32 = 0;

            for op in &ops {
                match *op {
                    Op::InsertRoot { fact_idx } => {
                        let fid = fact_ids[fact_idx % fact_ids.len()];
                        let t = Token {
                            fact: Some(fid),
                            values: BoundValues::new(),
                            parent: None,
                            owner_node: NodeId(token_count),
                        };
                        token_count += 1;
                        let id = store.insert(t);
                        model.insert(id, None, Some(fid));
                        live_vec.push(id);
                    }
                    Op::InsertChild { parent_idx, fact_idx } => {
                        let fid = fact_ids[fact_idx % fact_ids.len()];
                        if live_vec.is_empty() {
                            let t = Token {
                                fact: Some(fid),
                                values: BoundValues::new(),
                                parent: None,
                                owner_node: NodeId(token_count),
                            };
                            token_count += 1;
                            let id = store.insert(t);
                            model.insert(id, None, Some(fid));
                            live_vec.push(id);
                        } else {
                            let parent_id = live_vec[parent_idx % live_vec.len()];
                            let t = Token {
                                fact: Some(fid),
                                values: BoundValues::new(),
                                parent: Some(parent_id),
                                owner_node: NodeId(token_count),
                            };
                            token_count += 1;
                            let id = store.insert(t);
                            model.insert(id, Some(parent_id), Some(fid));
                            live_vec.push(id);
                        }
                    }
                    Op::Remove { idx } => {
                        if live_vec.is_empty() { continue; }
                        let pick = idx % live_vec.len();
                        let id = live_vec.swap_remove(pick);
                        store.remove(id);
                        model.remove(id);
                    }
                    Op::RemoveCascade { idx } => {
                        if live_vec.is_empty() { continue; }
                        let pick = idx % live_vec.len();
                        let root = live_vec[pick];
                        let subtree = model.subtree(root);
                        let removed = store.remove_cascade(root);
                        prop_assert_eq!(removed.len(), subtree.len());
                        prop_assert_eq!(&removed.into_iter().map(|(id, _)| id).collect::<HashSet<_>>(), &subtree);
                        model.remove_cascade(root);
                        live_vec.retain(|id| !subtree.contains(id));
                    }
                }
                store.debug_assert_consistency();
                prop_assert_eq!(store.len(), model.live.len());
                for &fact in &fact_ids {
                    let expected = model.live.iter().copied().filter(|id| model.fact_of[id] == Some(fact));
                    prop_assert_eq!(store.tokens_containing(fact).collect::<HashSet<_>>(), expected.collect());
                }
                for &parent in &model.live {
                    let expected = model.live.iter().copied().filter(|id| model.parent_of[id] == Some(parent));
                    prop_assert_eq!(store.children(parent).collect::<HashSet<_>>(), expected.collect());
                }
            }
        }

        /// Every token we insert is immediately retrievable via `get()`.
        #[test]
        fn insert_get_roundtrip(ops in scenario_strategy()) {
            let mut fact_pool: SlotMap<FactId, ()> = SlotMap::with_key();
            let fact_ids: Vec<FactId> = (0..16).map(|_| fact_pool.insert(())).collect();

            let mut store = TokenStore::new();
            let mut live_vec: Vec<TokenId> = Vec::new();

            #[allow(clippy::cast_possible_truncation)]
            let mut token_count: u32 = 0;

            for op in &ops {
                match *op {
                    Op::InsertRoot { fact_idx } | Op::InsertChild { fact_idx, .. } => {
                        let parent = match *op {
                            Op::InsertChild { parent_idx, .. } if !live_vec.is_empty() => {
                                Some(live_vec[parent_idx % live_vec.len()])
                            }
                            _ => None,
                        };
                        let fid = fact_ids[fact_idx % fact_ids.len()];
                        let t = Token {
                            fact: Some(fid),
                            values: BoundValues::new(),
                            parent,
                            owner_node: NodeId(token_count),
                        };
                        token_count += 1;
                        let id = store.insert(t);
                        // Must be retrievable immediately after insertion.
                        prop_assert!(store.get(id).is_some(), "get() returned None right after insert");
                        live_vec.push(id);
                    }
                    Op::Remove { idx } => {
                        if live_vec.is_empty() { continue; }
                        let pick = idx % live_vec.len();
                        let id = live_vec.swap_remove(pick);
                        store.remove(id);
                        prop_assert!(store.get(id).is_none(), "get() returned Some after remove");
                    }
                    Op::RemoveCascade { idx } => {
                        if live_vec.is_empty() { continue; }
                        let pick = idx % live_vec.len();
                        let root = live_vec[pick];
                        let removed: HashSet<TokenId> = store
                            .remove_cascade(root)
                            .into_iter()
                            .map(|(id, _)| id)
                            .collect();
                        live_vec.retain(|id| !removed.contains(id));
                        for id in &removed {
                            prop_assert!(
                                store.get(*id).is_none(),
                                "get() returned Some for cascade-removed token"
                            );
                        }
                    }
                }
            }
        }

        /// `len()` always matches the number of live tokens in the shadow model.
        #[test]
        fn len_tracks_live_tokens(ops in scenario_strategy()) {
            let (store, model) = run_scenario(&ops);
            prop_assert_eq!(
                store.len(),
                model.live.len(),
                "store.len()={} but shadow model has {} live tokens",
                store.len(),
                model.live.len()
            );
        }

        /// After `remove_cascade(root)`, neither root nor any of its descendants
        /// (as computed by the shadow model) are reachable via `get()`.
        #[test]
        fn cascade_removes_all_descendants(ops in scenario_strategy()) {
            let (mut store, model) = run_scenario(&ops);

            // Pick all root tokens (no parent) from the live set, cascade each
            // one and verify the subtree disappears.
            let roots: Vec<TokenId> = model
                .live
                .iter()
                .filter(|&&id| model.parent_of.get(&id).copied().flatten().is_none())
                .copied()
                .collect();

            for root in roots {
                if store.get(root).is_none() {
                    // Already removed by a previous cascade in this test.
                    continue;
                }
                // Compute expected subtree before cascading.
                let subtree: HashSet<TokenId> = {
                    // Walk live_vec in the store to find all descendants.
                    let mut desc = HashSet::default();
                    let mut stack = vec![root];
                    while let Some(id) = stack.pop() {
                        if desc.insert(id) {
                            let children: Vec<_> = store.children(id).collect();
                            stack.extend(children);
                        }
                    }
                    desc
                };

                store.remove_cascade(root);

                for id in &subtree {
                    prop_assert!(
                        store.get(*id).is_none(),
                        "token {:?} still reachable after cascade from root {:?}",
                        id,
                        root
                    );
                }
                store.debug_assert_consistency();
            }
        }

        /// After `remove_cascade(root)`, tokens outside root's subtree remain
        /// accessible.
        #[test]
        fn cascade_preserves_unrelated_tokens(ops in scenario_strategy()) {
            let (mut store, _model) = run_scenario(&ops);

            // Only proceed if there are at least two independent root subtrees.
            let all_live: Vec<TokenId> = store
                .tokens
                .keys()
                .collect();

            if all_live.len() < 2 {
                return Ok(());
            }

            // Find a root (token with no parent still alive).
            let root = all_live.iter().find(|&&id| {
                store.get(id).and_then(|t| t.parent).is_none()
            });
            let Some(&root) = root else { return Ok(()) };

            // Compute the subtree of that root.
            let subtree: HashSet<TokenId> = {
                let mut desc = HashSet::default();
                let mut stack = vec![root];
                while let Some(id) = stack.pop() {
                    if desc.insert(id) {
                        let children: Vec<_> = store.children(id).collect();
                        stack.extend(children);
                    }
                }
                desc
            };

            // Tokens outside the subtree.
            let unrelated: Vec<TokenId> = all_live
                .iter()
                .filter(|id| !subtree.contains(id))
                .copied()
                .collect();

            store.remove_cascade(root);

            for id in unrelated {
                prop_assert!(
                    store.get(id).is_some(),
                    "token {:?} (outside subtree of {:?}) missing after cascade",
                    id,
                    root
                );
            }
            store.debug_assert_consistency();
        }

        /// For every live token with a fact, that fact maps back to the token
        /// via `tokens_containing()`.  And every entry returned by
        /// `tokens_containing(f)` has `fact == Some(f)`.
        #[test]
        fn fact_to_tokens_bidirectional(ops in scenario_strategy()) {
            let (store, _model) = run_scenario(&ops);

            // Forward: every live token's fact indexes back to it.
            for (token_id, token) in &store.tokens {
                if let Some(fid) = token.fact {
                    let indexed: Vec<_> = store.tokens_containing(fid).collect();
                    prop_assert!(
                        indexed.contains(&token_id),
                        "token {:?} has fact {:?} but tokens_containing() doesn't include it",
                        token_id,
                        fid
                    );
                }
            }

            // Reverse: every entry returned by tokens_containing(f) has fact == Some(f).
            for (&fact_id, token_ids) in &store.fact_to_tokens {
                for &tid in token_ids {
                    let token = store.get(tid).expect("index references non-existent token");
                    prop_assert_eq!(
                        token.fact,
                        Some(fact_id),
                        "tokens_containing({:?}) includes {:?} but that token has fact {:?}",
                        fact_id,
                        tid,
                        token.fact
                    );
                }
            }
        }

        /// For every live token whose parent is also alive, the parent's
        /// `children()` includes it.  And every `children(p)` entry has
        /// `parent == Some(p)`.
        #[test]
        fn parent_to_children_bidirectional(ops in scenario_strategy()) {
            let (store, _model) = run_scenario(&ops);

            // Forward: every live token with a live parent appears in the parent's children.
            for (token_id, token) in &store.tokens {
                if let Some(parent_id) = token.parent {
                    if store.get(parent_id).is_some() {
                        let children: Vec<_> = store.children(parent_id).collect();
                        prop_assert!(
                            children.contains(&token_id),
                            "token {:?} has live parent {:?} but is not in children()",
                            token_id,
                            parent_id
                        );
                    }
                }
            }

            // Reverse: every child returned by children(p) has parent == Some(p).
            for (&parent_id, child_ids) in &store.parent_to_children {
                for &cid in child_ids {
                    let child = store.get(cid).expect("index references non-existent child token");
                    prop_assert_eq!(
                        child.parent,
                        Some(parent_id),
                        "children({:?}) includes {:?} but that token's parent is {:?}",
                        parent_id,
                        cid,
                        child.parent
                    );
                }
            }
        }

        /// Every token in the affected set is either a retraction root itself or
        /// a descendant of a root in the returned set.
        #[test]
        fn retraction_roots_coverage(ops in scenario_strategy()) {
            let (store, _model) = run_scenario(&ops);

            if store.is_empty() {
                return Ok(());
            }

            let all_live: HashSet<TokenId> = store.tokens.keys().collect();
            let roots = store.retraction_roots(&all_live);
            let roots_set: HashSet<TokenId> = roots.iter().copied().collect();

            for &affected_id in &all_live {
                // Walk up to see if this token's ancestor chain hits a root.
                let mut current = affected_id;
                let mut covered = false;
                loop {
                    if roots_set.contains(&current) {
                        covered = true;
                        break;
                    }
                    match store.get(current).and_then(|t| t.parent) {
                        Some(parent_id) if store.get(parent_id).is_some() => {
                            current = parent_id;
                        }
                        _ => break,
                    }
                }
                prop_assert!(
                    covered,
                    "token {:?} is not covered by any retraction root",
                    affected_id
                );
            }
        }

        /// No root returned by `retraction_roots` has an ancestor that is also
        /// in the affected set.
        #[test]
        fn retraction_roots_minimality(ops in scenario_strategy()) {
            let (store, _model) = run_scenario(&ops);

            if store.is_empty() {
                return Ok(());
            }

            let all_live: HashSet<TokenId> = store.tokens.keys().collect();
            let roots = store.retraction_roots(&all_live);

            for &root_id in &roots {
                let mut current = root_id;
                while let Some(token) = store.get(current) {
                    match token.parent {
                        Some(parent_id) => {
                            prop_assert!(
                                !all_live.contains(&parent_id),
                                "retraction root {:?} has ancestor {:?} in the affected set",
                                root_id,
                                parent_id
                            );
                            current = parent_id;
                        }
                        None => break,
                    }
                }
            }
        }

        /// Multiple tokens sharing the same fact each appear once in the index.
        #[test]
        fn shared_fact_index(count in 1..30_usize) {
            let mut fact_pool: SlotMap<FactId, ()> = SlotMap::with_key();
            let fid = fact_pool.insert(());

            let mut store = TokenStore::new();

            #[allow(clippy::cast_possible_truncation)]
            for i in 0..count {
                let t = Token {
                    fact: Some(fid),
                    values: BoundValues::new(),
                    parent: None,
                    owner_node: NodeId(i as u32),
                };
                store.insert(t);
            }

            let indexed: Vec<_> = store.tokens_containing(fid).collect();
            prop_assert_eq!(
                indexed.len(),
                count,
                "expected {} entries in fact_to_tokens but found {}",
                count,
                indexed.len()
            );
            store.debug_assert_consistency();
        }

        /// Removing an already-removed `TokenId` returns `None`
        /// and does not change `len()`.
        #[test]
        fn remove_already_removed_is_noop(count in 1..20_usize) {
            let mut store = TokenStore::new();

            // Insert `count` tokens, then remove the first and try again.
            let mut ids = Vec::new();
            #[allow(clippy::cast_possible_truncation)]
            for i in 0..count {
                let id = store.insert(Token {
                    fact: None,
                    values: BoundValues::new(),
                    parent: None,
                    owner_node: NodeId(i as u32),
                });
                ids.push(id);
            }

            let target = ids[0];
            let first = store.remove(target);
            prop_assert!(first.is_some(), "first remove must return Some");
            store.debug_assert_consistency();

            let before_len = store.len();
            let second = store.remove(target);
            prop_assert!(second.is_none(), "second remove of same ID returned Some");
            prop_assert_eq!(store.len(), before_len, "len changed after removing already-removed ID");
            store.debug_assert_consistency();
        }

        /// When the entire store is a single chain (root → … → leaf) and we
        /// cascade from the root, the store becomes empty.
        #[test]
        fn cascade_from_root_empties_store(depth in 1..20_usize) {
            let mut fact_pool: SlotMap<FactId, ()> = SlotMap::with_key();
            let fact_ids: Vec<FactId> = (0..depth).map(|_| fact_pool.insert(())).collect();

            let mut store = TokenStore::new();
            let mut parent_id: Option<TokenId> = None;
            let mut root_id: Option<TokenId> = None;

            #[allow(clippy::cast_possible_truncation)]
            for (i, &fact_id) in fact_ids.iter().enumerate().take(depth) {
                let t = Token {
                    fact: Some(fact_id),
                    values: BoundValues::new(),
                    parent: parent_id,
                    owner_node: NodeId(i as u32),
                };
                let id = store.insert(t);
                if root_id.is_none() {
                    root_id = Some(id);
                }
                parent_id = Some(id);
            }

            prop_assert_eq!(store.len(), depth);
            store.remove_cascade(root_id.unwrap());
            prop_assert!(store.is_empty(), "store not empty after cascading from chain root");
            store.debug_assert_consistency();
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
