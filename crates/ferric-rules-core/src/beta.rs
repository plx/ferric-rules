//! Beta network and beta memory.
//!
//! The beta network is the second stage of the Rete algorithm. It performs
//! joins between alpha memories (facts) and beta memories (partial matches/tokens).

use crate::ordered_set::OrderedSet;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use smallvec::SmallVec;
use std::cmp::Reverse;
use std::sync::Arc;

use crate::alpha::{AlphaMemoryId, SlotIndex};
use crate::binding::{BindingSet, BoundField, BoundSlots, ValueRef, VarId};
use crate::comparison::Comparison;
use crate::exists::{ExistsMemory, ExistsMemoryId};
use crate::ncc::{NccMemory, NccMemoryId};
use crate::negative::{NegativeMemory, NegativeMemoryId};
use crate::pattern_network::{PatternEntry, PatternNetwork, PatternNodeId};
use crate::sequence::SequencePattern;
use crate::token::{NodeId, TokenId, TokenStore};
use crate::value::AtomKey;

fn compact_memories<T>(
    memories: &mut Vec<T>,
    retained: &[bool],
    mut set_id: impl FnMut(&mut T, u32),
) -> Vec<Option<u32>> {
    let mut mapping = vec![None; memories.len()];
    let mut live = Vec::new();
    for (old, mut memory) in memories.drain(..).enumerate() {
        if retained[old] {
            let id = u32::try_from(live.len()).expect("compaction cannot increase memory count");
            mapping[old] = Some(id);
            set_id(&mut memory, id);
            live.push(memory);
        }
    }
    *memories = live;
    mapping
}

/// Rule priority in CLIPS.
///
/// Higher salience values indicate higher priority. The default salience is 0.
/// This newtype prevents accidental mixing with other `i32` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Salience(i32);

impl Salience {
    pub const DEFAULT: Self = Self(0);

    #[must_use]
    pub const fn new(val: i32) -> Self {
        Self(val)
    }

    #[must_use]
    pub const fn get(self) -> i32 {
        self.0
    }
}

/// A join test compares what the partial match on the left (token) holds with
/// a slot value from the right (fact).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JoinTest {
    pub alpha_slot: SlotIndex,
    pub beta_var: BoundField,
    pub test_type: JoinTestType,
}

/// The type of join test to perform.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum JoinTestType {
    /// Same type and value. The only test that a hash index can answer.
    Equal,
    NotEqual,
    /// The fact field compared with the bound value.
    Compare(Comparison),
}

impl JoinTestType {
    /// Whether the test is an error for some values.
    #[must_use]
    pub fn can_err(self) -> bool {
        matches!(self, Self::Compare(comparison) if comparison.can_err())
    }
}

/// Unique identifier for a beta memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BetaMemoryId(pub u32);

/// When a node got the matches of its parent that were there before it, and the order
/// in which it sees them.
///
/// CLIPS keeps a copy of the matches for each node. New ones go to the front, or
/// to the end if they enter a join from the right. A node that is added later
/// starts with a copy of what another node has, and keeps its order or the opposite
/// one. Whatever the order, a match comes before all older ones or after all of
/// them, so one bit for each match describes it.
///
/// A copy agrees with the original on all these bits, or on none. Each order
/// therefore only has the bit of the matches that came after the copy, and leads to
/// the original for those of the others. The bits are those of the first original,
/// which had all its matches newest first; [`Self::reversed`] turns them round.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct LateOrder {
    /// The time of the copy, which no [birth](TokenStore::birth) has.
    pub(crate) since: u64,
    /// Whether the node gets new tokens from the right, that is at the end.
    pub(crate) from_right: bool,
    /// Whether the node sees all tokens the other way round than the bits say.
    pub(crate) reversed: bool,
    /// The node with the original. None if the bits of all older tokens say that they
    /// are in front. The node itself may have been removed.
    pub(crate) copied: Option<NodeId>,
    /// How many originals there are one behind another.
    pub(crate) depth: u32,
    /// One of them behind [`Self::copied`], which makes the number of steps to the
    /// bit of an old token logarithmic in `depth`.
    pub(crate) skipped: Option<NodeId>,
}

impl LateOrder {
    /// Whether the node sees all tokens as if they had come after it. Nothing is copied
    /// from such an order, which only tells the time.
    fn is_plain(&self) -> bool {
        self.copied.is_none() && self.reversed == self.from_right
    }

    /// Whether the node sees a token after all older ones, not before them. `holder` has
    /// the bit of the token.
    fn trails(&self, holder: Option<&Self>) -> bool {
        holder.map_or(true, |it| it.from_right == it.reversed) == self.reversed
    }
}

/// Beta memory: stores tokens (partial matches).
///
/// Each beta memory is associated with a join node or other beta node
/// and holds the tokens that have successfully matched up to that point.
///
/// Optionally maintains variable-binding indices for O(1) right-activation
/// lookups, mirroring the alpha memory's slot-based indexing.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BetaMemory {
    pub id: BetaMemoryId,
    pub(crate) tokens: OrderedSet<TokenId>,
    /// Variable indices: `BoundField` → `AtomKey` → set of `TokenId`s with that value.
    /// Enables O(1) lookup during right activation instead of full parent-token scans.
    #[cfg_attr(
        feature = "serde",
        serde(with = "crate::serde_helpers::fx_hash_map_of_fx_hash_map")
    )]
    pub(crate) var_indices: HashMap<BoundField, HashMap<AtomKey, SmallVec<[TokenId; 4]>>>,
    /// Which variables are currently indexed. Survives `clear()` (like alpha memory's
    /// `indexed_slots`), since the index configuration is a compile-time decision.
    pub(crate) indexed_vars: SmallVec<[BoundField; 2]>,
    /// The orders of the nodes that came after some tokens, and those of removed nodes
    /// that others were copied from.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) late_orders: HashMap<NodeId, LateOrder>,
}

impl BetaMemory {
    /// Create a new, empty beta memory.
    #[must_use]
    pub fn new(id: BetaMemoryId) -> Self {
        Self {
            id,
            tokens: OrderedSet::default(),
            var_indices: HashMap::default(),
            indexed_vars: SmallVec::new(),
            late_orders: HashMap::default(),
        }
    }

    /// Request indexing on a particular variable binding and backfill existing tokens.
    ///
    /// Called during online rule compilation when a new child join may be
    /// attached to an already-populated beta memory. Idempotent — duplicate
    /// requests are ignored.
    pub fn request_var_index(&mut self, var_id: BoundField, token_store: &TokenStore) {
        if self.indexed_vars.contains(&var_id) {
            return;
        }

        self.indexed_vars.push(var_id);

        for token_id in self.tokens.iter().copied() {
            let Some(value) = token_store.value(token_id, var_id) else {
                continue;
            };
            let Some(key) = AtomKey::from_value(value) else {
                continue;
            };
            self.var_indices
                .entry(var_id)
                .or_default()
                .entry(key)
                .or_default()
                .push(token_id);
        }
    }

    /// Request indexing when the beta memory is known to be empty.
    pub fn request_var_index_empty(&mut self, var_id: BoundField) {
        assert!(
            self.tokens.is_empty(),
            "request_var_index_empty called on non-empty beta memory; use request_var_index() to backfill"
        );
        if !self.indexed_vars.contains(&var_id) {
            self.indexed_vars.push(var_id);
        }
    }

    /// Returns `true` if the given variable has been requested for indexing.
    #[must_use]
    pub fn is_var_indexed(&self, var_id: BoundField) -> bool {
        self.indexed_vars.contains(&var_id)
    }

    /// Lookup tokens by variable binding value.
    ///
    /// Returns the set of tokens whose binding for `var_id` matches `key`,
    /// or `None` if no tokens match (or the variable is not indexed).
    #[must_use]
    pub fn lookup_by_var(
        &self,
        var_id: BoundField,
        key: &AtomKey,
    ) -> Option<&SmallVec<[TokenId; 4]>> {
        self.var_indices.get(&var_id)?.get(key)
    }

    /// Insert a token into the memory.
    ///
    /// If the token is already present, this is a no-op.
    pub fn insert(&mut self, token_id: TokenId) {
        self.tokens.insert(token_id);
    }

    /// Insert a token, updating variable indices.
    ///
    /// If the memory has indexed variables, looks up their values with `value` and
    /// adds the token to the appropriate index entries.
    pub fn insert_indexed<'v>(
        &mut self,
        token_id: TokenId,
        value: impl Fn(BoundField) -> Option<&'v ValueRef>,
    ) {
        if !self.tokens.insert(token_id) {
            return;
        }
        for &var_id in &self.indexed_vars {
            if let Some(value) = value(var_id) {
                if let Some(key) = AtomKey::from_value(value) {
                    self.var_indices
                        .entry(var_id)
                        .or_default()
                        .entry(key)
                        .or_default()
                        .push(token_id);
                }
            }
        }
    }

    /// Remove a token from the memory.
    ///
    /// If the token is not present, this is a no-op.
    pub fn remove(&mut self, token_id: TokenId) {
        self.tokens.remove(&token_id);
    }

    /// Remove a token, updating variable indices.
    ///
    /// Mirrors `insert_indexed`: removes the token from all variable index entries
    /// that correspond to its values.
    pub fn remove_indexed<'v>(
        &mut self,
        token_id: TokenId,
        value: impl Fn(BoundField) -> Option<&'v ValueRef>,
    ) {
        self.remove(token_id);
        for &var_id in &self.indexed_vars {
            if let Some(value) = value(var_id) {
                if let Some(key) = AtomKey::from_value(value) {
                    if let Some(key_map) = self.var_indices.get_mut(&var_id) {
                        if let Some(token_vec) = key_map.get_mut(&key) {
                            token_vec.retain(|tid| *tid != token_id);
                            if token_vec.is_empty() {
                                key_map.remove(&key);
                            }
                        }
                        // Keep the sparse index canonical when its last token is
                        // removed, as alpha memory does. Snapshot validation
                        // rebuilds the index from the surviving tokens.
                        if key_map.is_empty() {
                            self.var_indices.remove(&var_id);
                        }
                    }
                }
            }
        }
    }

    /// Put tokens of this memory, sorted from newest to oldest, in the order in which
    /// a node below it sees them. The node comes with whether it gets them from the
    /// right.
    pub(crate) fn arrange<T: Copy>(
        &self,
        (node, from_right): (NodeId, bool),
        mut tokens: SmallVec<[T; 8]>,
        birth: impl Fn(T) -> u64,
    ) -> SmallVec<[T; 8]> {
        let order = self.late_orders.get(&node);
        let Some(order) = order.filter(|order| !order.is_plain()) else {
            if from_right {
                tokens.reverse();
            }
            return tokens;
        };
        // One match has no place of its own among others.
        if tokens.len() < 2 {
            return tokens;
        }
        let mut last = SmallVec::<[T; 8]>::new();
        let mut holder = Some(order);
        tokens.retain(|token| {
            holder = self.holder(holder, birth(*token));
            let trails = order.trails(holder);
            if trails {
                last.push(*token);
            }
            !trails
        });
        tokens.extend(last.into_iter().rev());
        tokens
    }

    /// Whether a node that gets tokens from the left sees them from newest to oldest.
    pub(crate) fn is_newest_first(&self, node: NodeId) -> bool {
        self.late_orders
            .get(&node)
            .map_or(true, LateOrder::is_plain)
    }

    /// When a node got its copy of a token that was there before it. That is the time
    /// of all its copies with a place among them, which is least for the last one.
    pub(crate) fn late_copy(&self, node: NodeId, birth: u64) -> Option<(u64, (bool, u64))> {
        let order = self.late_orders.get(&node);
        let order = order.filter(|order| order.since > birth)?;
        // From the left, the node sees the last copy first, and from the right last.
        let trails = order.trails(self.holder(Some(order), birth)) != order.from_right;
        Some((
            order.since,
            (trails, if trails { birth } else { u64::MAX - birth }),
        ))
    }

    /// Which of an order and its originals has the bit of the tokens with a birth.
    fn holder<'m>(&'m self, mut order: Option<&'m LateOrder>, birth: u64) -> Option<&'m LateOrder> {
        while let Some(newer) = order.filter(|order| order.since > birth) {
            let next = |node: Option<NodeId>| self.late_orders.get(&node?);
            let far = next(newer.skipped).filter(|far| far.since > birth);
            order = far.or_else(|| next(newer.copied));
        }
        order
    }

    /// Let a new node start with the order in which `sibling` sees the tokens that
    /// are there, or with the opposite one if it does not get new ones from the
    /// right. `now` is the time, and `newest` the birth of the last token here.
    pub(crate) fn copy_order(
        &mut self,
        (node, from_right): (NodeId, bool),
        sibling: Option<(NodeId, bool)>,
        (newest, now): (u64, u64),
    ) {
        let (copied, sibling_reversed) = match sibling {
            Some((sibling, from_right)) => match self.late_orders.get(&sibling) {
                // Nothing has come since the sibling was new.
                Some(order) if newest < order.since => (order.copied, order.reversed),
                Some(order) if order.is_plain() => (None, order.reversed),
                Some(order) => (Some(sibling), order.reversed),
                None => (None, from_right),
            },
            None => (None, false),
        };
        let reversed = sibling_reversed == from_right;
        let (depth, skipped) = self.steps_from(copied);
        let order = LateOrder {
            since: now,
            from_right,
            reversed,
            copied,
            depth,
            skipped,
        };
        self.late_orders.insert(node, order);
    }

    /// What an order that was copied from the one of a node has as
    /// [`LateOrder::depth`] and [`LateOrder::skipped`]. The distances that are skipped
    /// are those of a skew binary number system (Myers, "An applicative random-access
    /// stack").
    pub(crate) fn steps_from(&self, copied: Option<NodeId>) -> (u32, Option<NodeId>) {
        let order = |node: Option<NodeId>| self.late_orders.get(&node?);
        let depth = |node| order(node).map_or(0, |order| order.depth + 1);
        let skipped = |node| order(node).and_then(|order| order.skipped);
        let far = skipped(copied);
        let next = skipped(far);
        let same = depth(copied) - depth(far) == depth(far) - depth(next);
        (depth(copied), if same { next } else { copied })
    }

    /// Forget the orders of removed nodes that the others can do without: those that
    /// nothing was copied from, or that no token has its place in any longer.
    fn retain_orders(&mut self, retained: &HashSet<NodeId>, token_store: &TokenStore) {
        if self.late_orders.keys().all(|node| retained.contains(node)) {
            return;
        }
        let births: Vec<u64> = self
            .tokens
            .iter()
            .map(|&token| token_store.birth(token))
            .collect();
        let before = |bound: u64| births.partition_point(|&birth| birth < bound);
        // An order leads to older ones only.
        let mut nodes: Vec<_> = self
            .late_orders
            .iter()
            .map(|(&node, order)| (order.since, node.0))
            .collect();
        nodes.sort_unstable();
        for &(since, node) in &nodes {
            let copied = self.late_orders[&NodeId(node)].copied;
            let copied = copied.and_then(|it| self.late_orders.get(&it));
            if let Some(further) = copied
                .filter(|copied| before(copied.since) == before(since))
                .map(|copied| copied.copied)
            {
                if let Some(order) = self.late_orders.get_mut(&NodeId(node)) {
                    order.copied = further;
                }
            }
        }
        let mut needed = HashSet::default();
        for &(_, node) in nodes.iter().rev() {
            let node = NodeId(node);
            if retained.contains(&node) || needed.contains(&node) {
                needed.extend(self.late_orders[&node].copied);
            } else {
                self.late_orders.remove(&node);
            }
        }
        for (_, node) in nodes {
            let copied = self.late_orders.get(&NodeId(node)).map(|it| it.copied);
            if let Some((depth, skipped)) = copied.map(|copied| self.steps_from(copied)) {
                if let Some(order) = self.late_orders.get_mut(&NodeId(node)) {
                    order.depth = depth;
                    order.skipped = skipped;
                }
            }
        }
    }

    /// Check if the memory contains a specific token.
    #[must_use]
    pub fn contains(&self, token_id: TokenId) -> bool {
        self.tokens.contains(&token_id)
    }

    /// Iterate over tokens in reverse insertion order (newest first).
    /// This is the CLIPS beta traversal order when a new right fact arrives.
    pub fn iter(&self) -> impl Iterator<Item = TokenId> + '_ {
        self.tokens.iter().rev().copied()
    }

    /// The only token, if there is just one.
    pub(crate) fn only(&self) -> Option<TokenId> {
        self.tokens.only().copied()
    }

    /// Check if the memory is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// Return the number of tokens in the memory.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    /// Clear all tokens and index entries from this memory.
    ///
    /// Preserves `indexed_vars` (the index configuration), since that is a
    /// compile-time decision. Only runtime data is cleared.
    pub fn clear(&mut self) {
        self.tokens.clear();
        self.var_indices.clear();
        self.late_orders.clear();
    }
}

/// Simple identifier for rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RuleId(pub u32);

/// Where a rule finds its variables in a partial match.
///
/// A rule numbers its variables from 0, and other rules that share its joins have
/// numbers of their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RuleVariables {
    /// The rule's number of each variable that it can read, and what it stands for. What
    /// the latest join binds comes first, so that one pass through a partial match finds
    /// all of it.
    pub(crate) fields: Box<[(VarId, BoundField)]>,
}

/// Fields in the order in which a way back through a partial match finds them.
pub(crate) fn field_order(field: BoundField) -> (Reverse<u32>, u32) {
    (Reverse(field.node.0), field.index)
}

/// The order of [`RuleVariables::fields`].
pub(crate) fn variable_order(&(variable, field): &(VarId, BoundField)) -> (Reverse<u32>, u16) {
    (Reverse(field.node.0), variable.0)
}

impl RuleVariables {
    /// The variables, by the rule's numbers.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = VarId> + '_ {
        self.fields.iter().map(|&(variable, _)| variable)
    }

    /// Number what a partial match holds as the rule does. `value` is asked for the
    /// fields of the latest join first.
    #[must_use]
    pub fn view<'v>(
        &self,
        mut value: impl FnMut(BoundField) -> Option<&'v ValueRef>,
    ) -> BindingSet {
        let mut view = BindingSet::new();
        for &(variable, field) in self.fields.iter() {
            if let Some(value) = value(field) {
                view.set(variable, value.clone());
            }
        }
        view
    }
}

/// Tests that the host evaluates at a node, one after another until one does not
/// pass. Rules that share the node have the same tests, but each has its own
/// compiled form of them. Those of the first rule are used.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct HostTests {
    /// The rules that have these tests, one at least.
    pub(crate) owners: Vec<TestOwner>,
}

/// A rule's own form of the tests at a node.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TestOwner {
    pub rule: RuleId,
    /// The tests, as indices into the rule's match-time conditions.
    pub conditions: Vec<u32>,
    pub variables: RuleVariables,
}

impl HostTests {
    /// The rules that have these tests, with their own forms of them.
    #[must_use]
    pub fn owners(&self) -> &[TestOwner] {
        &self.owners
    }
}

/// How a negative or exists node finds matches if a test on them can be an error
/// or needs the host.
///
/// Such a node works as CLIPS does: it evaluates one match after another until
/// one decides, keeps that one alone, and goes on from there when its fact is
/// retracted. A test that CLIPS does not reach is not evaluated. Other nodes
/// record every match, which gives the same result for tests that only compare.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MatchSearch {
    /// What the host evaluates for each match, after the join tests.
    pub matching: Option<HostTests>,
    /// What the pattern binds for these tests.
    pub bindings: BoundSlots,
    /// The test CEs that follow the condition. They read the partial match
    /// before it, and it only passes that on if they pass.
    pub passing: Option<HostTests>,
}

/// A node in the beta network.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BetaNode {
    /// Root node: entry point for all matches.
    ///
    /// Its memory contains exactly one dummy token representing the empty LHS
    /// prefix. Every first conditional element is left-activated from that
    /// token, just like later conditional elements are activated from their
    /// parent beta memories.
    Root {
        memory: BetaMemoryId,
        children: Arc<[NodeId]>,
    },
    /// Join node: combines left (parent beta memory) with right (alpha memory).
    Join {
        parent: NodeId,
        alpha_memory: AlphaMemoryId,
        /// Decides when a fact in the alpha memory arrives here.
        pattern: PatternNodeId,
        tests: Arc<[JoinTest]>,
        sequence: Option<Arc<SequencePattern>>,
        /// What the rules read here or further down. That includes the address of the
        /// matched fact once a rule has a later pattern that joins on it.
        bindings: Arc<BoundSlots>,
        /// What the host evaluates for each match, after the join tests: the
        /// field constraints that need it and the test CEs after the pattern.
        host_tests: Option<Arc<HostTests>>,
        memory: BetaMemoryId,
        children: Arc<[NodeId]>,
    },
    /// Predicate node: a join with nothing on its right.
    ///
    /// It filters partial matches with test CEs that no condition comes before,
    /// or stands for the empty LHS and passes everything.
    Predicate {
        parent: NodeId,
        host_tests: Option<Arc<HostTests>>,
        memory: BetaMemoryId,
        children: Arc<[NodeId]>,
    },
    /// Terminal node: produces activations for a rule.
    Terminal {
        parent: NodeId,
        rule: RuleId,
        salience: Salience,
        complexity: u16,
        variables: RuleVariables,
    },
    /// Negative node: blocks parent tokens when a matching fact exists.
    Negative {
        parent: NodeId,
        alpha_memory: AlphaMemoryId,
        /// Decides when a fact in the alpha memory arrives here.
        pattern: PatternNodeId,
        tests: Arc<[JoinTest]>,
        sequence: Option<Arc<SequencePattern>>,
        search: Option<Arc<MatchSearch>>,
        memory: BetaMemoryId,
        neg_memory: NegativeMemoryId,
        children: Arc<[NodeId]>,
    },
    /// NCC node: blocks parent tokens when a subnetwork conjunction has results.
    ///
    /// For `(exists (and ...))` it works the other way round and passes them on
    /// while there are results.
    Ncc {
        parent: NodeId,
        /// The NCC partner node ID (at bottom of subnetwork).
        partner: NodeId,
        exists: bool,
        /// What the conditions of the conjunction read of the facts matched before it, that
        /// of the latest join first. A result concerns every parent token that agrees with
        /// it on these. Snapshots leave it out, as the subnetwork tells it
        /// ([`ReteNetwork::restore`](crate::ReteNetwork::restore)).
        #[cfg_attr(feature = "serde", serde(skip, default = "read_nothing"))]
        correlated: Arc<[BoundField]>,
        /// The part of it that these conditions do not read, but that the rest of a group
        /// reads which starts with this one.
        tied: Arc<[BoundField]>,
        /// The test CEs that follow the condition, see [`MatchSearch::passing`].
        passing: Option<Arc<HostTests>>,
        memory: BetaMemoryId,
        ncc_memory: NccMemoryId,
        children: Arc<[NodeId]>,
    },
    /// NCC partner node: sits at bottom of subnetwork, reports results to NCC node.
    NccPartner {
        parent: NodeId,
        /// The NCC node this partner reports to.
        ncc_node: NodeId,
        ncc_memory: NccMemoryId,
    },
    /// Exists node: propagates when at least one supporting fact exists.
    Exists {
        parent: NodeId,
        alpha_memory: AlphaMemoryId,
        /// Decides when a fact in the alpha memory arrives here.
        pattern: PatternNodeId,
        tests: Arc<[JoinTest]>,
        sequence: Option<Arc<SequencePattern>>,
        search: Option<Arc<MatchSearch>>,
        memory: BetaMemoryId,
        exists_memory: ExistsMemoryId,
        children: Arc<[NodeId]>,
    },
}

#[cfg(feature = "serde")]
fn read_nothing() -> Arc<[BoundField]> {
    Arc::from([])
}

impl BetaNode {
    /// The comparisons of a pattern with what earlier conditions bind.
    pub(crate) fn join_tests(&self) -> &[JoinTest] {
        match self {
            Self::Join { tests, .. }
            | Self::Negative { tests, .. }
            | Self::Exists { tests, .. } => tests,
            _ => &[],
        }
    }

    pub(crate) fn child_nodes(&self) -> Option<&Arc<[NodeId]>> {
        match self {
            Self::Root { children, .. }
            | Self::Join { children, .. }
            | Self::Predicate { children, .. }
            | Self::Negative { children, .. }
            | Self::Ncc { children, .. }
            | Self::Exists { children, .. } => Some(children),
            Self::Terminal { .. } | Self::NccPartner { .. } => None,
        }
    }

    fn children_mut(&mut self) -> Option<&mut Arc<[NodeId]>> {
        match self {
            Self::Root { children, .. }
            | Self::Join { children, .. }
            | Self::Predicate { children, .. }
            | Self::Negative { children, .. }
            | Self::Ncc { children, .. }
            | Self::Exists { children, .. } => Some(children),
            Self::Terminal { .. } | Self::NccPartner { .. } => None,
        }
    }

    pub(crate) fn parent_node(&self) -> Option<NodeId> {
        match self {
            Self::Root { .. } => None,
            Self::Join { parent, .. }
            | Self::Predicate { parent, .. }
            | Self::Terminal { parent, .. }
            | Self::Negative { parent, .. }
            | Self::Ncc { parent, .. }
            | Self::NccPartner { parent, .. }
            | Self::Exists { parent, .. } => Some(*parent),
        }
    }

    /// How a negated or existential node looks for one match at a time, if it
    /// does.
    pub(crate) fn search(&self) -> Option<&Arc<MatchSearch>> {
        match self {
            Self::Negative { search, .. } | Self::Exists { search, .. } => search.as_ref(),
            _ => None,
        }
    }

    /// What a pattern node binds of a match, how its pattern splits the fact if it does,
    /// and the tests that the host evaluates on the match.
    #[inline]
    pub(crate) fn matched(
        &self,
    ) -> Option<(&BoundSlots, Option<&SequencePattern>, Option<&HostTests>)> {
        match self {
            Self::Join {
                bindings,
                sequence,
                host_tests,
                ..
            } => Some((bindings, sequence.as_deref(), host_tests.as_deref())),
            Self::Negative {
                search, sequence, ..
            }
            | Self::Exists {
                search, sequence, ..
            } => {
                let search = search.as_deref()?;
                let tests = search.matching.as_ref();
                Some((&search.bindings, sequence.as_deref(), tests))
            }
            _ => None,
        }
    }

    /// The tests that the host evaluates here: on each match, then before a
    /// partial match is passed on.
    #[doc(hidden)]
    pub fn host_tests(&self) -> impl Iterator<Item = &HostTests> {
        let (matching, passing) = match self {
            Self::Join { host_tests, .. } | Self::Predicate { host_tests, .. } => {
                (host_tests.as_deref(), None)
            }
            Self::Ncc { passing, .. } => (None, passing.as_deref()),
            Self::Negative { search, .. } | Self::Exists { search, .. } => {
                search.as_deref().map_or((None, None), |search| {
                    (search.matching.as_ref(), search.passing.as_ref())
                })
            }
            Self::Root { .. } | Self::Terminal { .. } | Self::NccPartner { .. } => (None, None),
        };
        matching.into_iter().chain(passing)
    }

    fn for_each_host_tests(&mut self, mut change: impl FnMut(&mut HostTests)) {
        match self {
            Self::Join { host_tests, .. }
            | Self::Predicate { host_tests, .. }
            | Self::Ncc {
                passing: host_tests,
                ..
            } => {
                if let Some(tests) = host_tests {
                    change(Arc::make_mut(tests));
                }
            }
            Self::Negative { search, .. } | Self::Exists { search, .. } => {
                if let Some(search) = search {
                    let MatchSearch {
                        matching, passing, ..
                    } = Arc::make_mut(search);
                    matching.iter_mut().chain(passing).for_each(change);
                }
            }
            Self::Root { .. } | Self::Terminal { .. } | Self::NccPartner { .. } => {}
        }
    }
}

/// The beta network.
///
/// Manages beta nodes and beta memories. Coordinates with the alpha network
/// to perform joins and produce activations.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BetaNetwork {
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) nodes: HashMap<NodeId, BetaNode>,
    /// The terminal node of each rule.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) terminals: HashMap<RuleId, NodeId>,
    pub(crate) memories: Vec<BetaMemory>,
    pub(crate) neg_memories: Vec<NegativeMemory>,
    pub(crate) ncc_memories: Vec<NccMemory>,
    pub(crate) exists_memories: Vec<ExistsMemory>,
    pub(crate) root_id: NodeId,
    pub(crate) next_node_id: u32,
    pub(crate) next_memory_id: u32,
    pub(crate) next_neg_memory_id: u32,
    pub(crate) next_ncc_memory_id: u32,
    pub(crate) next_exists_memory_id: u32,
    /// The nodes that each alpha memory feeds, by the pattern that enters them.
    pub(crate) patterns: PatternNetwork,
    /// The joins that a rule being installed made bind more although they have matches
    /// already. Priming the rule adds the values and empties the list.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) late_bindings: Vec<NodeId>,
}

impl BetaNetwork {
    /// Create a new beta network with a root node.
    ///
    /// The root node ID is provided by the caller to coordinate with alpha network
    /// node ID allocation.
    ///
    /// # Panics
    ///
    /// Panics if `root_node_id` is `NodeId(u32::MAX)`: beta node IDs are
    /// allocated after the root, so the root must leave room for them.
    #[must_use]
    pub fn new(root_node_id: NodeId) -> Self {
        let mut nodes = HashMap::default();
        let root_memory_id = BetaMemoryId(0);
        nodes.insert(
            root_node_id,
            BetaNode::Root {
                memory: root_memory_id,
                children: Arc::from([]),
            },
        );

        // Start beta's internal node counter after the root
        let next_node_id = root_node_id
            .0
            .checked_add(1)
            .expect("beta root node ID must leave room for beta node IDs");

        Self {
            nodes,
            terminals: HashMap::default(),
            memories: vec![BetaMemory::new(root_memory_id)],
            neg_memories: Vec::new(),
            ncc_memories: Vec::new(),
            exists_memories: Vec::new(),
            root_id: root_node_id,
            next_node_id,
            next_memory_id: 1,
            next_neg_memory_id: 0,
            next_ncc_memory_id: 0,
            next_exists_memory_id: 0,
            patterns: PatternNetwork::default(),
            late_bindings: Vec::new(),
        }
    }

    pub(crate) fn structural_counts(&self) -> (usize, usize, usize, usize, usize) {
        (
            self.nodes.len(),
            self.memories.len(),
            self.neg_memories.len(),
            self.ncc_memories.len(),
            self.exists_memories.len(),
        )
    }

    /// Iterate over all beta nodes and their IDs.
    #[doc(hidden)]
    pub fn iter_nodes(&self) -> impl Iterator<Item = (NodeId, &BetaNode)> {
        self.nodes.iter().map(|(node_id, node)| (*node_id, node))
    }

    /// Find the graph still needed by surviving terminals.
    pub(crate) fn retained_nodes(&self, removed_rules: &HashSet<RuleId>) -> HashSet<NodeId> {
        let mut pending: Vec<_> = self
            .terminals
            .iter()
            .filter(|(rule, _)| !removed_rules.contains(rule))
            .map(|(_, &terminal)| terminal)
            .collect();
        pending.push(self.root_id);
        self.nodes_behind(pending)
    }

    /// Some nodes with all that they get their matches from, including NCC
    /// partner subnetworks which are not ordinary ancestors.
    pub(crate) fn nodes_behind(&self, mut pending: Vec<NodeId>) -> HashSet<NodeId> {
        let mut found = HashSet::default();
        while let Some(id) = pending.pop() {
            if !found.insert(id) {
                continue;
            }
            match &self.nodes[&id] {
                BetaNode::Root { .. } => {}
                BetaNode::Ncc {
                    parent, partner, ..
                } => {
                    pending.push(*parent);
                    pending.push(*partner);
                }
                BetaNode::Join { parent, .. }
                | BetaNode::Predicate { parent, .. }
                | BetaNode::Terminal { parent, .. }
                | BetaNode::Negative { parent, .. }
                | BetaNode::NccPartner { parent, .. }
                | BetaNode::Exists { parent, .. } => pending.push(*parent),
            }
        }
        found
    }

    /// Retain live nodes and compact only memory IDs. Node and token identities
    /// stay stable, so surviving matches and their agenda chronology are intact.
    /// A node that some rule still uses goes on with that rule's tests.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn retain_nodes(
        &mut self,
        retained: &HashSet<NodeId>,
        removed_rules: &HashSet<RuleId>,
        token_store: &TokenStore,
    ) -> HashSet<AlphaMemoryId> {
        self.nodes.retain(|id, _| retained.contains(id));
        self.terminals.retain(|_, id| retained.contains(id));
        for node in self.nodes.values_mut() {
            node.for_each_host_tests(|tests| {
                tests
                    .owners
                    .retain(|owner| !removed_rules.contains(&owner.rule));
            });
        }
        for memory in &mut self.memories {
            memory.retain_orders(retained, token_store);
        }
        let mut memory_ids = vec![false; self.memories.len()];
        let mut negative_ids = vec![false; self.neg_memories.len()];
        let mut ncc_ids = vec![false; self.ncc_memories.len()];
        let mut exists_ids = vec![false; self.exists_memories.len()];
        let mut alpha_ids = HashSet::default();
        for node in self.nodes.values_mut() {
            match node {
                BetaNode::Root { memory, children }
                | BetaNode::Join {
                    memory, children, ..
                }
                | BetaNode::Predicate {
                    memory, children, ..
                }
                | BetaNode::Negative {
                    memory, children, ..
                }
                | BetaNode::Ncc {
                    memory, children, ..
                }
                | BetaNode::Exists {
                    memory, children, ..
                } => {
                    memory_ids[memory.0 as usize] = true;
                    *children = children
                        .iter()
                        .copied()
                        .filter(|id| retained.contains(id))
                        .collect::<Vec<_>>()
                        .into();
                }
                BetaNode::Terminal { .. } | BetaNode::NccPartner { .. } => {}
            }
            match node {
                BetaNode::Join { alpha_memory, .. }
                | BetaNode::Negative { alpha_memory, .. }
                | BetaNode::Exists { alpha_memory, .. } => {
                    alpha_ids.insert(*alpha_memory);
                }
                _ => {}
            }
            match node {
                BetaNode::Negative { neg_memory, .. } => negative_ids[neg_memory.0 as usize] = true,
                BetaNode::Ncc { ncc_memory, .. } | BetaNode::NccPartner { ncc_memory, .. } => {
                    ncc_ids[ncc_memory.0 as usize] = true;
                }
                BetaNode::Exists { exists_memory, .. } => {
                    exists_ids[exists_memory.0 as usize] = true;
                }
                _ => {}
            }
        }
        let memories = compact_memories(&mut self.memories, &memory_ids, |memory, id| {
            memory.id = BetaMemoryId(id);
        });
        let negatives = compact_memories(&mut self.neg_memories, &negative_ids, |memory, id| {
            memory.id = NegativeMemoryId(id);
        });
        let nccs = compact_memories(&mut self.ncc_memories, &ncc_ids, |memory, id| {
            memory.id = NccMemoryId(id);
        });
        let exists = compact_memories(&mut self.exists_memories, &exists_ids, |memory, id| {
            memory.id = ExistsMemoryId(id);
        });
        for node in self.nodes.values_mut() {
            match node {
                BetaNode::Root { memory, .. }
                | BetaNode::Join { memory, .. }
                | BetaNode::Predicate { memory, .. }
                | BetaNode::Negative { memory, .. }
                | BetaNode::Ncc { memory, .. }
                | BetaNode::Exists { memory, .. } => {
                    *memory = BetaMemoryId(memories[memory.0 as usize].unwrap());
                }
                _ => {}
            }
            match node {
                BetaNode::Negative { neg_memory, .. } => {
                    *neg_memory = NegativeMemoryId(negatives[neg_memory.0 as usize].unwrap());
                }
                BetaNode::Ncc { ncc_memory, .. } | BetaNode::NccPartner { ncc_memory, .. } => {
                    *ncc_memory = NccMemoryId(nccs[ncc_memory.0 as usize].unwrap());
                }
                BetaNode::Exists { exists_memory, .. } => {
                    *exists_memory = ExistsMemoryId(exists[exists_memory.0 as usize].unwrap());
                }
                _ => {}
            }
        }
        self.next_memory_id = u32::try_from(self.memories.len()).unwrap();
        self.next_neg_memory_id = u32::try_from(self.neg_memories.len()).unwrap();
        self.next_ncc_memory_id = u32::try_from(self.ncc_memories.len()).unwrap();
        self.next_exists_memory_id = u32::try_from(self.exists_memories.len()).unwrap();
        alpha_ids
    }

    /// The rules that have one of the given patterns, by ID.
    pub(crate) fn rules_with(&self, patterns: &[(PatternNodeId, AlphaMemoryId)]) -> Vec<RuleId> {
        self.rules_below(patterns.iter().flat_map(|&(pattern, memory)| {
            let subscribers = self.patterns.node(pattern).subscribers.iter().copied();
            subscribers.filter(move |&node| self.pattern_entry(node) == Some((pattern, memory)))
        }))
    }

    /// The rules that depend on some of the given nodes, by ID.
    pub(crate) fn rules_below(&self, nodes: impl IntoIterator<Item = NodeId>) -> Vec<RuleId> {
        let mut rules = Vec::new();
        let mut visited = HashSet::default();
        let mut pending: Vec<_> = nodes.into_iter().collect();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            match self.nodes.get(&id) {
                Some(BetaNode::Terminal { rule, .. }) => rules.push(*rule),
                Some(BetaNode::NccPartner { ncc_node, .. }) => pending.push(*ncc_node),
                Some(node) => pending.extend(node.child_nodes().into_iter().flat_map(|it| &**it)),
                None => {}
            }
        }
        rules.sort_unstable_by_key(|rule| rule.0);
        rules.dedup();
        rules
    }

    /// Update the compacted alpha memory references and the pattern nodes that
    /// enter the surviving nodes.
    pub(crate) fn remap_alpha_memories(&mut self, mapping: &[Option<AlphaMemoryId>]) {
        let mut subscribers = Vec::new();
        for (&id, node) in &mut self.nodes {
            if let BetaNode::Join {
                alpha_memory,
                pattern,
                ..
            }
            | BetaNode::Negative {
                alpha_memory,
                pattern,
                ..
            }
            | BetaNode::Exists {
                alpha_memory,
                pattern,
                ..
            } = node
            {
                *alpha_memory = mapping[alpha_memory.0 as usize].unwrap();
                subscribers.push((id, *pattern, *alpha_memory));
            }
        }
        subscribers.sort_unstable_by_key(|(id, _, _)| id.0);
        self.patterns.retain(subscribers);
    }

    /// Create a join node as a child of the given parent.
    ///
    /// Returns the new join node's ID and the ID of its associated beta memory.
    #[allow(clippy::cast_possible_truncation)] // Node/memory counts will never reach u32::MAX in practice.
    pub fn create_join_node(
        &mut self,
        parent: NodeId,
        entry: impl Into<PatternEntry>,
        tests: Vec<JoinTest>,
        bindings: Vec<SlotIndex>,
    ) -> (NodeId, BetaMemoryId) {
        let entry = entry.into();
        let node_id = self.allocate_node_id();
        let pattern = self.patterns.subscribe(entry, node_id);

        let memory_id = BetaMemoryId(self.next_memory_id);
        self.next_memory_id += 1;

        let node = BetaNode::Join {
            parent,
            alpha_memory: entry.memory,
            pattern,
            tests: tests.into(),
            sequence: None,
            bindings: Arc::new(bindings.into_iter().map(Some).collect()),
            host_tests: None,
            memory: memory_id,
            children: Arc::from([]),
        };

        self.nodes.insert(node_id, node);
        debug_assert_eq!(self.memories.len(), memory_id.0 as usize);
        self.memories.push(BetaMemory::new(memory_id));

        self.attach_child_to_parent(parent, node_id);

        (node_id, memory_id)
    }

    /// Install a validated sequence plan before activating a new pattern node.
    pub(crate) fn set_sequence(&mut self, node: NodeId, pattern: Option<SequencePattern>) {
        match self.nodes.get_mut(&node) {
            Some(
                BetaNode::Join { sequence, .. }
                | BetaNode::Negative { sequence, .. }
                | BetaNode::Exists { sequence, .. },
            ) => *sequence = pattern.map(Arc::new),
            _ => panic!("sequence plans require a fact pattern node"),
        }
    }

    /// How a pattern node divides a fact among the fields of its pattern, if there is
    /// a choice.
    pub(crate) fn sequence(&self, node: NodeId) -> Option<&SequencePattern> {
        match self.nodes.get(&node)? {
            BetaNode::Join { sequence, .. }
            | BetaNode::Negative { sequence, .. }
            | BetaNode::Exists { sequence, .. } => sequence.as_deref(),
            _ => None,
        }
    }

    /// Make a join bind a slot of each fact that it matches, or with `None` the
    /// address of the fact, if it does not do so already. Matches that the join has
    /// by now get the value when the rule that needs it is primed.
    pub(crate) fn bind(&mut self, join: NodeId, slot: Option<SlotIndex>) -> BoundField {
        let Some(BetaNode::Join {
            bindings, memory, ..
        }) = self.nodes.get_mut(&join)
        else {
            panic!("only a join binds what it matches");
        };
        let (index, new) = match bindings.place(slot) {
            Some(index) => (index, false),
            None => Arc::make_mut(bindings).add(slot),
        };
        if new
            && self.late_bindings.last() != Some(&join)
            && !self.memories[memory.0 as usize].is_empty()
        {
            self.late_bindings.push(join);
        }
        BoundField { node: join, index }
    }

    /// Let a new negative or exists node look for one match at a time.
    pub(crate) fn set_search(&mut self, node: NodeId) {
        match self.nodes.get_mut(&node) {
            Some(BetaNode::Negative { search, .. } | BetaNode::Exists { search, .. }) => {
                *search = Some(Arc::default());
            }
            _ => panic!("only negative and exists nodes search for a match"),
        }
    }

    /// Make a node that searches bind a slot of each match for the tests on it, if it
    /// does not do so already. No match keeps such a value.
    pub(crate) fn bind_search(&mut self, node: NodeId, slot: SlotIndex) -> BoundField {
        let Some(
            BetaNode::Negative {
                search: Some(search),
                ..
            }
            | BetaNode::Exists {
                search: Some(search),
                ..
            },
        ) = self.nodes.get_mut(&node)
        else {
            panic!("only a search binds what it tests");
        };
        let slot = Some(slot);
        let index = search.bindings.place(slot);
        let index = index.unwrap_or_else(|| Arc::make_mut(search).bindings.add(slot).0);
        BoundField { node, index }
    }

    /// Let the host evaluate a rule's tests at a node: those on each match, and those
    /// before a partial match is passed on. If other rules share the node already,
    /// they have the same tests.
    pub(crate) fn add_host_tests(
        &mut self,
        node: NodeId,
        matching: Option<HostTests>,
        passing: Option<HostTests>,
    ) {
        fn add(tests: &mut Option<HostTests>, new: Option<HostTests>) {
            match (tests, new) {
                (Some(shared), Some(new)) => shared.owners.extend(new.owners),
                (tests @ None, new) => *tests = new,
                (Some(_), None) => {}
            }
        }
        let shared = match self.nodes.get_mut(&node) {
            Some(BetaNode::Negative { search, .. } | BetaNode::Exists { search, .. }) => {
                if let Some(search) = search.as_mut().map(Arc::make_mut) {
                    add(&mut search.matching, matching);
                    add(&mut search.passing, passing);
                }
                return;
            }
            Some(
                BetaNode::Join { host_tests, .. }
                | BetaNode::Predicate { host_tests, .. }
                | BetaNode::Ncc {
                    passing: host_tests,
                    ..
                },
            ) => host_tests,
            _ => return,
        };
        let mut new = matching.or(passing);
        if let Some(shared) = shared {
            let shared = Arc::make_mut(shared);
            shared
                .owners
                .extend(new.into_iter().flat_map(|new| new.owners));
        } else {
            *shared = new.take().map(Arc::new);
        }
    }

    /// Create a predicate node as a child of the given parent. Without tests it
    /// passes everything on.
    ///
    /// Returns the new node and its pass-through beta memory.
    #[allow(clippy::cast_possible_truncation)]
    pub fn create_predicate_node(
        &mut self,
        parent: NodeId,
        host_tests: Option<HostTests>,
    ) -> (NodeId, BetaMemoryId) {
        let node_id = self.allocate_node_id();

        let memory_id = BetaMemoryId(self.next_memory_id);
        self.next_memory_id += 1;

        let node = BetaNode::Predicate {
            parent,
            host_tests: host_tests.map(Arc::new),
            memory: memory_id,
            children: Arc::from([]),
        };

        self.nodes.insert(node_id, node);
        debug_assert_eq!(self.memories.len(), memory_id.0 as usize);
        self.memories.push(BetaMemory::new(memory_id));
        self.attach_child_to_parent(parent, node_id);

        (node_id, memory_id)
    }

    /// Create the terminal node of a rule as a child of the given parent. A rule has
    /// only one.
    ///
    /// Returns the new terminal node's ID.
    pub fn create_terminal_node(
        &mut self,
        parent: NodeId,
        rule: RuleId,
        salience: Salience,
    ) -> NodeId {
        self.create_rule_node(parent, rule, (salience, 0), RuleVariables::default())
    }

    /// Create a terminal with CLIPS unsigned 11-bit rule specificity.
    pub(crate) fn create_rule_node(
        &mut self,
        parent: NodeId,
        rule: RuleId,
        (salience, complexity): (Salience, u16),
        variables: RuleVariables,
    ) -> NodeId {
        let node_id = self.allocate_node_id();

        let node = BetaNode::Terminal {
            parent,
            rule,
            salience,
            complexity: complexity & 0x07ff,
            variables,
        };

        self.nodes.insert(node_id, node);
        self.terminals.insert(rule, node_id);

        self.attach_child_to_parent(parent, node_id);

        node_id
    }

    /// Where a rule finds its variables in its matches.
    pub(crate) fn rule_variables(&self, rule: RuleId) -> Option<&RuleVariables> {
        match self.nodes.get(self.terminals.get(&rule)?)? {
            BetaNode::Terminal { variables, .. } => Some(variables),
            _ => None,
        }
    }

    /// Create a negative node as a child of the given parent.
    ///
    /// A negative node blocks parent tokens when matching facts exist in the
    /// alpha memory. Returns the node ID, beta memory ID (for unblocked tokens),
    /// and negative memory ID (for blocker tracking).
    #[allow(clippy::cast_possible_truncation)]
    pub fn create_negative_node(
        &mut self,
        parent: NodeId,
        entry: impl Into<PatternEntry>,
        tests: Vec<JoinTest>,
    ) -> (NodeId, BetaMemoryId, NegativeMemoryId) {
        let entry = entry.into();
        let node_id = self.allocate_node_id();
        let pattern = self.patterns.subscribe(entry, node_id);

        let memory_id = BetaMemoryId(self.next_memory_id);
        self.next_memory_id += 1;

        let neg_memory_id = NegativeMemoryId(self.next_neg_memory_id);
        self.next_neg_memory_id += 1;

        let node = BetaNode::Negative {
            parent,
            alpha_memory: entry.memory,
            pattern,
            tests: tests.into(),
            sequence: None,
            search: None,
            memory: memory_id,
            neg_memory: neg_memory_id,
            children: Arc::from([]),
        };

        self.nodes.insert(node_id, node);
        debug_assert_eq!(self.memories.len(), memory_id.0 as usize);
        self.memories.push(BetaMemory::new(memory_id));
        debug_assert_eq!(self.neg_memories.len(), neg_memory_id.0 as usize);
        self.neg_memories.push(NegativeMemory::new(neg_memory_id));

        self.attach_child_to_parent(parent, node_id);

        (node_id, memory_id, neg_memory_id)
    }

    /// Create the NCC node and its partner for a subnetwork that starts below
    /// `parent` and ends at `bottom`. `correlated` is what results have to agree on with
    /// a token, and `tied` the part of it that the subnetwork does not read.
    ///
    /// Returns the NCC node, which passes tokens of `parent` on, as described at
    /// [`BetaNode::Ncc`].
    #[allow(clippy::cast_possible_truncation)]
    pub fn create_ncc_node(
        &mut self,
        parent: NodeId,
        bottom: NodeId,
        exists: bool,
        mut correlated: Vec<BoundField>,
        tied: Vec<BoundField>,
        passing: Option<HostTests>,
    ) -> (NodeId, BetaMemoryId, NccMemoryId) {
        correlated.sort_unstable_by_key(|&field| field_order(field));
        let ncc_memory = NccMemoryId(self.ncc_memories.len() as u32);
        self.ncc_memories.push(NccMemory::new(ncc_memory));
        self.next_ncc_memory_id += 1;
        let memory = BetaMemoryId(self.next_memory_id);
        self.next_memory_id += 1;
        debug_assert_eq!(self.memories.len(), memory.0 as usize);
        self.memories.push(BetaMemory::new(memory));

        let ncc_node = self.allocate_node_id();
        let partner = self.allocate_node_id();
        self.nodes.insert(
            ncc_node,
            BetaNode::Ncc {
                parent,
                partner,
                exists,
                correlated: correlated.into(),
                tied: tied.into(),
                passing: passing.map(Arc::new),
                memory,
                ncc_memory,
                children: Arc::from([]),
            },
        );
        self.nodes.insert(
            partner,
            BetaNode::NccPartner {
                parent: bottom,
                ncc_node,
                ncc_memory,
            },
        );
        self.attach_ncc_to_parent(parent, ncc_node);
        self.attach_child_to_parent(bottom, partner);
        (ncc_node, memory, ncc_memory)
    }

    /// Link an NCC node second in its parent's newest-first visit order.
    ///
    /// CLIPS builds a not/and subnetwork before its join from the right, then
    /// links that join just behind its parent's newest successor (`rulebld.c`
    /// `CreateNewJoin`). A newly built subnetwork entry is that successor, so it
    /// sees each parent token before the NCC decides. When the entry is shared
    /// with an older rule, the NCC lands behind whichever successor was newest
    /// instead and admits a token before the entry has seen it.
    fn attach_ncc_to_parent(&mut self, parent: NodeId, ncc_node: NodeId) {
        let children = self.nodes.get_mut(&parent).and_then(BetaNode::children_mut);
        if let Some(children) = children {
            let mut linked = children.to_vec();
            linked.insert(linked.len().saturating_sub(1), ncc_node);
            *children = linked.into();
        }
    }

    /// Create an exists node as a child of the given parent.
    ///
    /// An exists node propagates when at least one supporting fact exists in the
    /// alpha memory. Returns the node ID, beta memory ID (for pass-through tokens),
    /// and exists memory ID (for support tracking).
    #[allow(clippy::cast_possible_truncation)]
    pub fn create_exists_node(
        &mut self,
        parent: NodeId,
        entry: impl Into<PatternEntry>,
        tests: Vec<JoinTest>,
    ) -> (NodeId, BetaMemoryId, ExistsMemoryId) {
        let entry = entry.into();
        let node_id = self.allocate_node_id();
        let pattern = self.patterns.subscribe(entry, node_id);

        let memory_id = BetaMemoryId(self.next_memory_id);
        self.next_memory_id += 1;

        let exists_memory_id = ExistsMemoryId(self.next_exists_memory_id);
        self.next_exists_memory_id += 1;

        let node = BetaNode::Exists {
            parent,
            alpha_memory: entry.memory,
            pattern,
            tests: tests.into(),
            sequence: None,
            search: None,
            memory: memory_id,
            exists_memory: exists_memory_id,
            children: Arc::from([]),
        };

        self.nodes.insert(node_id, node);
        debug_assert_eq!(self.memories.len(), memory_id.0 as usize);
        self.memories.push(BetaMemory::new(memory_id));
        debug_assert_eq!(self.exists_memories.len(), exists_memory_id.0 as usize);
        self.exists_memories
            .push(ExistsMemory::new(exists_memory_id));

        self.attach_child_to_parent(parent, node_id);

        (node_id, memory_id, exists_memory_id)
    }

    /// Get a beta node by ID.
    #[must_use]
    pub fn get_node(&self, id: NodeId) -> Option<&BetaNode> {
        self.nodes.get(&id)
    }

    /// Get a beta memory by ID.
    #[must_use]
    pub fn get_memory(&self, id: BetaMemoryId) -> Option<&BetaMemory> {
        self.memory(id)
    }

    /// Get a mutable reference to a beta memory by ID.
    pub fn get_memory_mut(&mut self, id: BetaMemoryId) -> Option<&mut BetaMemory> {
        self.memory_mut(id)
    }

    /// Get the root node ID.
    #[must_use]
    pub fn root_id(&self) -> NodeId {
        self.root_id
    }

    /// Return the first node ID that has not yet been allocated.
    ///
    /// The compiler records this boundary before installing a rule so the
    /// initialization phase can identify only edges added by that installation.
    #[must_use]
    pub(crate) fn next_node_id(&self) -> NodeId {
        NodeId(self.next_node_id)
    }

    /// Get the beta memory ID associated with a node.
    ///
    /// Returns `None` for nodes without a beta memory.
    #[must_use]
    pub fn memory_id_for_node(&self, node_id: NodeId) -> Option<BetaMemoryId> {
        match self.get_node(node_id)? {
            BetaNode::Root { memory, .. }
            | BetaNode::Join { memory, .. }
            | BetaNode::Predicate { memory, .. }
            | BetaNode::Negative { memory, .. }
            | BetaNode::Ncc { memory, .. }
            | BetaNode::Exists { memory, .. } => Some(*memory),
            _ => None,
        }
    }

    /// Get a negative memory by ID.
    #[must_use]
    pub fn get_neg_memory(&self, id: NegativeMemoryId) -> Option<&NegativeMemory> {
        self.neg_memory(id)
    }

    /// Get a mutable reference to a negative memory by ID.
    pub fn get_neg_memory_mut(&mut self, id: NegativeMemoryId) -> Option<&mut NegativeMemory> {
        self.neg_memory_mut(id)
    }

    /// Get an NCC memory by ID.
    #[must_use]
    pub fn get_ncc_memory(&self, id: NccMemoryId) -> Option<&NccMemory> {
        self.ncc_memory(id)
    }

    /// Get a mutable reference to an NCC memory by ID.
    pub fn get_ncc_memory_mut(&mut self, id: NccMemoryId) -> Option<&mut NccMemory> {
        self.ncc_memory_mut(id)
    }

    /// Get an exists memory by ID.
    #[must_use]
    pub fn get_exists_memory(&self, id: ExistsMemoryId) -> Option<&ExistsMemory> {
        self.exists_memory(id)
    }

    /// Get a mutable reference to an exists memory by ID.
    pub fn get_exists_memory_mut(&mut self, id: ExistsMemoryId) -> Option<&mut ExistsMemory> {
        self.exists_memory_mut(id)
    }

    /// The nodes that facts in an alpha memory enter, grouped by pattern node
    /// and oldest first within each group.
    pub fn subscribers_for_alpha(
        &self,
        alpha_mem: AlphaMemoryId,
    ) -> impl Iterator<Item = NodeId> + '_ {
        self.patterns
            .nodes_for_memory(alpha_mem)
            .iter()
            .flat_map(|&pattern| self.patterns.node(pattern).subscribers.iter().copied())
            .filter(move |&node| {
                self.pattern_entry(node)
                    .is_some_and(|(_, memory)| memory == alpha_mem)
            })
    }

    /// The pattern node that enters a node and the alpha memory it reads.
    pub(crate) fn pattern_entry(&self, node: NodeId) -> Option<(PatternNodeId, AlphaMemoryId)> {
        match self.get_node(node)? {
            BetaNode::Join {
                pattern,
                alpha_memory,
                ..
            }
            | BetaNode::Negative {
                pattern,
                alpha_memory,
                ..
            }
            | BetaNode::Exists {
                pattern,
                alpha_memory,
                ..
            } => Some((*pattern, *alpha_memory)),
            _ => None,
        }
    }

    /// When a node got its copy of a token of the node before it, if the token was there
    /// already (see [`BetaMemory::late_copy`]).
    pub(crate) fn late_copy(
        &self,
        parent: NodeId,
        node: NodeId,
        birth: u64,
    ) -> Option<(u64, (bool, u64))> {
        let memory = self.memory_id_for_node(parent)?;
        self.get_memory(memory)?.late_copy(node, birth)
    }

    /// The facts that the negative and exists memories list for their tokens, and
    /// the partial matches and results that the NCC memories hold.
    pub(crate) fn listed_facts(&self) -> usize {
        let blockers = self.neg_memories.iter().map(NegativeMemory::listed_facts);
        let supports = self.exists_memories.iter().map(ExistsMemory::listed_facts);
        let grouped = self.ncc_memories.iter().map(NccMemory::listed_matches);
        blockers.chain(supports).chain(grouped).sum()
    }

    /// Those of [`Self::listed_facts`] at nodes that are not `retained`.
    pub(crate) fn listed_facts_outside(&self, retained: &HashSet<NodeId>) -> usize {
        self.nodes
            .iter()
            .filter(|(id, _)| !retained.contains(id))
            .map(|(_, node)| match node {
                BetaNode::Negative { neg_memory, .. } => self
                    .get_neg_memory(*neg_memory)
                    .map_or(0, NegativeMemory::listed_facts),
                BetaNode::Exists { exists_memory, .. } => self
                    .get_exists_memory(*exists_memory)
                    .map_or(0, ExistsMemory::listed_facts),
                BetaNode::Ncc { ncc_memory, .. } => self
                    .get_ncc_memory(*ncc_memory)
                    .map_or(0, NccMemory::listed_matches),
                _ => 0,
            })
            .sum()
    }

    /// Clear all runtime state from beta and negative memories, preserving network structure.
    pub fn clear_all_runtime(&mut self) {
        self.patterns.forget_facts();
        for memory in &mut self.memories {
            memory.clear();
        }
        for neg_memory in &mut self.neg_memories {
            neg_memory.clear();
        }
        for ncc_memory in &mut self.ncc_memories {
            ncc_memory.clear();
        }
        for exists_memory in &mut self.exists_memories {
            exists_memory.clear();
        }
    }

    /// Whether no memory holds a partial match, or anything about one.
    pub(crate) fn is_cleared(&self) -> bool {
        self.memories.iter().all(BetaMemory::is_empty)
            && self.neg_memories.iter().all(NegativeMemory::is_empty)
            && self.ncc_memories.iter().all(NccMemory::is_empty)
            && self.exists_memories.iter().all(ExistsMemory::is_empty)
    }

    /// Check a rule installation's conservative node demand before any graph mutation.
    pub fn ensure_node_capacity(
        &self,
        required: usize,
    ) -> Result<(), crate::compiler::CompileError> {
        let available = (u32::MAX - self.next_node_id) as usize;
        if required > available {
            return Err(crate::compiler::CompileError::ResourceLimit {
                resource: "remaining beta node IDs",
                required,
                limit: available,
            });
        }
        Ok(())
    }

    /// Allocate a new node ID without creating a node.
    ///
    /// This is exposed for coordination with other ID allocation (e.g., `ReteNetwork`).
    ///
    /// # Panics
    /// Panics if node IDs are exhausted. Rule loaders must first call
    /// [`Self::ensure_node_capacity`] with the complete installation demand.
    pub fn allocate_node_id(&mut self) -> NodeId {
        let id = NodeId(self.next_node_id);
        self.next_node_id = self
            .next_node_id
            .checked_add(1)
            .expect("beta node ID capacity exhausted");
        id
    }

    /// Iterate over all beta memory IDs.
    pub fn memory_ids(&self) -> impl Iterator<Item = BetaMemoryId> + '_ {
        self.memories.iter().map(|memory| memory.id)
    }

    /// Iterate over all negative memory IDs.
    pub fn neg_memory_ids(&self) -> impl Iterator<Item = NegativeMemoryId> + '_ {
        self.neg_memories.iter().map(|memory| memory.id)
    }

    /// Iterate over all NCC memory IDs.
    pub fn ncc_memory_ids(&self) -> impl Iterator<Item = NccMemoryId> + '_ {
        self.ncc_memories.iter().map(|memory| memory.id)
    }

    /// Find the NCC node that owns the given NCC memory.
    #[must_use]
    pub fn ncc_node_for_memory(&self, ncc_memory_id: NccMemoryId) -> Option<NodeId> {
        self.nodes.iter().find_map(|(node_id, node)| match node {
            BetaNode::Ncc { ncc_memory, .. } if *ncc_memory == ncc_memory_id => Some(*node_id),
            _ => None,
        })
    }

    /// Iterate over all exists memory IDs.
    pub fn exists_memory_ids(&self) -> impl Iterator<Item = ExistsMemoryId> + '_ {
        self.exists_memories.iter().map(|memory| memory.id)
    }

    fn attach_child_to_parent(&mut self, parent: NodeId, child_id: NodeId) {
        let children = self.nodes.get_mut(&parent).and_then(BetaNode::children_mut);
        if let Some(children) = children {
            *children = children.iter().copied().chain([child_id]).collect();
        }
    }

    /// Verify internal consistency of the beta network.
    ///
    /// Panics if any inconsistencies are detected, in any build profile.
    #[allow(clippy::too_many_lines)]
    pub fn debug_assert_consistency(&self) {
        self.validate_consistency()
            .expect("inconsistent engine state");
    }

    /// Validate internal indexes without panicking.
    #[doc(hidden)]
    #[allow(clippy::too_many_lines)]
    pub fn validate_consistency(&self) -> Result<(), String> {
        // Check 1: All node IDs in children fields exist in nodes map
        for (node_id, node) in &self.nodes {
            let children = match node {
                BetaNode::Root { children, .. }
                | BetaNode::Join { children, .. }
                | BetaNode::Predicate { children, .. }
                | BetaNode::Negative { children, .. }
                | BetaNode::Ncc { children, .. }
                | BetaNode::Exists { children, .. } => children,
                BetaNode::Terminal { .. } | BetaNode::NccPartner { .. } => continue,
            };

            for child_id in children.iter() {
                crate::snapshot::require!(
                    self.nodes.contains_key(child_id),
                    "Node {node_id:?} has non-existent child {child_id:?}"
                );
            }
        }

        // Check 2: All parent references point to existing nodes
        for (node_id, node) in &self.nodes {
            let parent = match node {
                BetaNode::Join { parent, .. }
                | BetaNode::Predicate { parent, .. }
                | BetaNode::Terminal { parent, .. }
                | BetaNode::Negative { parent, .. }
                | BetaNode::Ncc { parent, .. }
                | BetaNode::NccPartner { parent, .. }
                | BetaNode::Exists { parent, .. } => *parent,
                BetaNode::Root { .. } => continue,
            };

            crate::snapshot::require!(
                self.nodes.contains_key(&parent),
                "Node {node_id:?} has non-existent parent {parent:?}"
            );
        }

        // Check 3: All node-owned memory IDs exist.
        for (node_id, node) in &self.nodes {
            match node {
                BetaNode::Join { memory, .. } => {
                    crate::snapshot::require!(
                        self.memory(*memory).is_some(),
                        "Join node {node_id:?} references non-existent memory {memory:?}"
                    );
                }
                BetaNode::Predicate { memory, .. } => {
                    crate::snapshot::require!(
                        self.memory(*memory).is_some(),
                        "Predicate node {node_id:?} references non-existent memory {memory:?}"
                    );
                }
                BetaNode::Negative {
                    memory, neg_memory, ..
                } => {
                    crate::snapshot::require!(
                        self.memory(*memory).is_some(),
                        "Negative node {node_id:?} references non-existent beta memory {memory:?}"
                    );
                    crate::snapshot::require!(
                        self.neg_memory(*neg_memory).is_some(),
                        "Negative node {node_id:?} references non-existent negative memory {neg_memory:?}"
                    );
                }
                BetaNode::Ncc {
                    memory,
                    ncc_memory,
                    partner,
                    ..
                } => {
                    crate::snapshot::require!(
                        self.memory(*memory).is_some(),
                        "NCC node {node_id:?} references non-existent beta memory {memory:?}"
                    );
                    crate::snapshot::require!(
                        self.ncc_memory(*ncc_memory).is_some(),
                        "NCC node {node_id:?} references non-existent NCC memory {ncc_memory:?}"
                    );
                    crate::snapshot::require!(
                        self.nodes.contains_key(partner),
                        "NCC node {node_id:?} references non-existent partner node {partner:?}"
                    );
                }
                BetaNode::NccPartner {
                    ncc_node,
                    ncc_memory,
                    ..
                } => {
                    crate::snapshot::require!(
                        self.nodes.contains_key(ncc_node),
                        "NCC partner node {node_id:?} references non-existent NCC node {ncc_node:?}"
                    );
                    crate::snapshot::require!(
                        self.ncc_memory(*ncc_memory).is_some(),
                        "NCC partner node {node_id:?} references non-existent NCC memory {ncc_memory:?}"
                    );
                }
                BetaNode::Exists {
                    memory,
                    exists_memory,
                    ..
                } => {
                    crate::snapshot::require!(
                        self.memory(*memory).is_some(),
                        "Exists node {node_id:?} references non-existent beta memory {memory:?}"
                    );
                    crate::snapshot::require!(
                        self.exists_memory(*exists_memory).is_some(),
                        "Exists node {node_id:?} references non-existent exists memory {exists_memory:?}"
                    );
                }
                _ => {}
            }
        }

        // Check 4: Every terminal is that of its rule
        let mut terminals = 0;
        for (&node_id, node) in &self.nodes {
            if let BetaNode::Terminal { rule, .. } = node {
                terminals += 1;
                crate::snapshot::require!(
                    self.terminals.get(rule) == Some(&node_id),
                    "{rule:?} does not know its terminal {node_id:?}"
                );
            }
        }
        crate::snapshot::require_eq!(terminals, self.terminals.len());

        // Check 5: Pattern nodes list exactly the nodes that facts enter
        let mut entered: Vec<_> = self
            .nodes
            .keys()
            .filter_map(|&id| {
                self.pattern_entry(id)
                    .map(|(node, memory)| (id, node, memory))
            })
            .collect();
        entered.sort_unstable_by_key(|(id, _, _)| id.0);
        self.patterns.validate(&entered)?;

        // Check 6: Root node exists and is actually a Root variant
        crate::snapshot::require!(
            self.nodes.contains_key(&self.root_id),
            "Root node {:?} does not exist in nodes map",
            self.root_id
        );

        let Some(BetaNode::Root { memory, .. }) = self.nodes.get(&self.root_id) else {
            return Err(format!(
                "Root node {:?} is not a Root variant",
                self.root_id
            ));
        };
        crate::snapshot::require!(
            self.memory(*memory).is_some(),
            "Root node {:?} references non-existent beta memory {memory:?}",
            self.root_id
        );

        // Check 7: All negative memories are internally consistent
        for neg_mem in &self.neg_memories {
            neg_mem.validate_consistency()?;
        }

        // Check 8: All NCC memories are internally consistent
        for ncc_mem in &self.ncc_memories {
            ncc_mem.validate_consistency()?;
        }

        // Check 9: All exists memories are internally consistent
        for exists_mem in &self.exists_memories {
            exists_mem.validate_consistency()?;
        }
        Ok(())
    }

    fn memory(&self, id: BetaMemoryId) -> Option<&BetaMemory> {
        self.memories.get(id.0 as usize)
    }

    fn memory_mut(&mut self, id: BetaMemoryId) -> Option<&mut BetaMemory> {
        self.memories.get_mut(id.0 as usize)
    }

    fn neg_memory(&self, id: NegativeMemoryId) -> Option<&NegativeMemory> {
        self.neg_memories.get(id.0 as usize)
    }

    fn neg_memory_mut(&mut self, id: NegativeMemoryId) -> Option<&mut NegativeMemory> {
        self.neg_memories.get_mut(id.0 as usize)
    }

    fn ncc_memory(&self, id: NccMemoryId) -> Option<&NccMemory> {
        self.ncc_memories.get(id.0 as usize)
    }

    fn ncc_memory_mut(&mut self, id: NccMemoryId) -> Option<&mut NccMemory> {
        self.ncc_memories.get_mut(id.0 as usize)
    }

    fn exists_memory(&self, id: ExistsMemoryId) -> Option<&ExistsMemory> {
        self.exists_memories.get(id.0 as usize)
    }

    fn exists_memory_mut(&mut self, id: ExistsMemoryId) -> Option<&mut ExistsMemory> {
        self.exists_memories.get_mut(id.0 as usize)
    }
}

#[cfg(test)]
mod late_order_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binding::field;
    use crate::value::Value;

    #[test]
    fn new_near_id_limit_allocates_after_root() {
        let beta = BetaNetwork::new(NodeId(u32::MAX - 1));
        assert!(beta.ensure_node_capacity(0).is_ok());
        assert!(beta.ensure_node_capacity(1).is_err());

        let mut beta = BetaNetwork::new(NodeId(u32::MAX - 2));
        assert!(beta.ensure_node_capacity(1).is_ok());
        assert!(beta.ensure_node_capacity(2).is_err());
        assert_eq!(beta.allocate_node_id(), NodeId(u32::MAX - 1));
    }

    #[test]
    #[should_panic(expected = "beta root node ID must leave room")]
    fn new_rejects_maximal_root_id() {
        let _ = BetaNetwork::new(NodeId(u32::MAX));
    }

    #[test]
    fn rules_read_a_match_by_their_own_numbers() {
        let values = [10, 11, 12, 13].map(|value| ValueRef::new(Value::Integer(value)));
        let variables = RuleVariables {
            fields: [(VarId(1), field(3)), (VarId(2), field(7))].into(),
        };
        let view = variables.view(|field| values.get(field.index as usize));
        let read = |variable| view.get(VarId(variable)).map(|value| (**value).clone());
        assert!(matches!(read(1), Some(Value::Integer(13))));
        assert!(read(0).is_none() && read(2).is_none() && read(3).is_none());
    }

    #[test]
    fn beta_memory_new_is_empty() {
        let mem = BetaMemory::new(BetaMemoryId(0));
        assert!(mem.is_empty());
        assert_eq!(mem.len(), 0);
    }

    #[test]
    fn beta_memory_insert_and_contains() {
        use slotmap::SlotMap;

        let mut mem = BetaMemory::new(BetaMemoryId(0));
        let mut temp_map: SlotMap<TokenId, ()> = SlotMap::with_key();
        let t1 = temp_map.insert(());
        let t2 = temp_map.insert(());

        mem.insert(t1);
        assert!(mem.contains(t1));
        assert!(!mem.contains(t2));
        assert_eq!(mem.len(), 1);

        mem.insert(t2);
        assert!(mem.contains(t1));
        assert!(mem.contains(t2));
        assert_eq!(mem.len(), 2);

        // Insert duplicate
        mem.insert(t1);
        assert_eq!(mem.len(), 2);
    }

    #[test]
    fn beta_memory_remove() {
        use slotmap::SlotMap;

        let mut mem = BetaMemory::new(BetaMemoryId(0));
        let mut temp_map: SlotMap<TokenId, ()> = SlotMap::with_key();
        let t1 = temp_map.insert(());

        mem.insert(t1);
        assert!(mem.contains(t1));

        mem.remove(t1);
        assert!(!mem.contains(t1));
        assert!(mem.is_empty());

        // Remove non-existent
        mem.remove(t1);
        assert!(mem.is_empty());
    }

    #[test]
    fn beta_network_create_join_and_terminal() {
        let root = NodeId(100);
        let mut net = BetaNetwork::new(root);

        assert_eq!(net.root_id(), root);
        assert!(net.get_node(root).is_some());

        // Create a join node
        let alpha_mem = AlphaMemoryId(5);
        let tests = vec![JoinTest {
            alpha_slot: SlotIndex::Ordered(0),
            beta_var: field(0),
            test_type: JoinTestType::Equal,
        }];

        let (join_id, mem_id) = net.create_join_node(root, alpha_mem, tests.clone(), vec![]);

        // Verify join node was created
        let join_node = net.get_node(join_id).expect("Join node should exist");
        if let BetaNode::Join {
            parent,
            alpha_memory,
            tests: node_tests,
            bindings,
            memory,
            children,
            ..
        } = join_node
        {
            assert_eq!(*parent, root);
            assert_eq!(*alpha_memory, alpha_mem);
            assert_eq!(&**node_tests, &tests[..]);
            assert!(bindings.is_empty(), "No bindings in this test");
            assert_eq!(*memory, mem_id);
            assert!(children.is_empty());
        } else {
            panic!("Expected Join node");
        }

        // Verify memory was created
        let memory = net.get_memory(mem_id).expect("Memory should exist");
        assert!(memory.is_empty());
        assert_eq!(memory.id, mem_id);

        // Verify root has join as child
        if let Some(BetaNode::Root { children, .. }) = net.get_node(root) {
            assert_eq!(children.len(), 1);
            assert_eq!(children[0], join_id);
        } else {
            panic!("Expected Root node");
        }

        // Verify the alpha memory feeds the join
        assert!(net.subscribers_for_alpha(alpha_mem).eq([join_id]));

        // Create a terminal node
        let rule = RuleId(42);
        let terminal_id = net.create_terminal_node(join_id, rule, Salience::DEFAULT);

        let terminal_node = net
            .get_node(terminal_id)
            .expect("Terminal node should exist");
        if let BetaNode::Terminal {
            parent,
            rule: node_rule,
            salience,
            complexity,
            ..
        } = terminal_node
        {
            assert_eq!(*parent, join_id);
            assert_eq!(*node_rule, rule);
            assert_eq!(*salience, Salience::DEFAULT);
            assert_eq!(*complexity, 0);
        } else {
            panic!("Expected Terminal node");
        }

        // Verify join has terminal as child
        if let Some(BetaNode::Join { children, .. }) = net.get_node(join_id) {
            assert_eq!(children.len(), 1);
            assert_eq!(children[0], terminal_id);
        } else {
            panic!("Expected Join node");
        }
    }

    #[test]
    fn an_ncc_is_visited_second_and_its_partner_first() {
        let root = NodeId(100);
        let mut net = BetaNetwork::new(root);
        let join = |net: &mut BetaNetwork, parent, memory| {
            let memory = AlphaMemoryId(memory);
            net.create_join_node(parent, memory, Vec::new(), Vec::new())
                .0
        };
        let above = join(&mut net, root, 0);
        let (first, second) = (join(&mut net, above, 1), join(&mut net, above, 2));
        let bottom = join(&mut net, first, 3);
        let (ncc, _, _) = net.create_ncc_node(above, bottom, false, vec![], vec![], None);
        let children = |net: &BetaNetwork, node| {
            let children = net.get_node(node).and_then(BetaNode::child_nodes);
            children.unwrap().to_vec()
        };
        // Children are visited from the last one to the first.
        assert_eq!(children(&net, above), [first, ncc, second]);
        let (exists, _, _) = net.create_ncc_node(above, bottom, true, vec![], vec![], None);
        assert_eq!(children(&net, above), [first, ncc, exists, second]);
        let partners =
            children(&net, bottom)
                .into_iter()
                .map(|partner| match net.get_node(partner) {
                    Some(BetaNode::NccPartner { ncc_node, .. }) => *ncc_node,
                    other => panic!("expected an NCC partner, got {other:?}"),
                });
        assert_eq!(partners.collect::<Vec<_>>(), [ncc, exists]);
        net.debug_assert_consistency();
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use proptest::prelude::*;
    use slotmap::SlotMap;

    // ===========================================================================
    // BetaMemory property tests
    // ===========================================================================

    /// Shadow model for `BetaMemory`: a `HashSet` of token indices (0..5).
    #[derive(Default)]
    struct BetaModel {
        tokens: std::collections::HashSet<usize>,
    }

    impl BetaModel {
        fn insert(&mut self, idx: usize) {
            self.tokens.insert(idx);
        }

        fn remove(&mut self, idx: usize) {
            self.tokens.remove(&idx);
        }

        fn contains(&self, idx: usize) -> bool {
            self.tokens.contains(&idx)
        }

        fn len(&self) -> usize {
            self.tokens.len()
        }

        fn is_empty(&self) -> bool {
            self.tokens.is_empty()
        }
    }

    /// An operation that can be applied to a `BetaMemory`.
    #[derive(Clone, Debug)]
    enum BetaOp {
        Insert(usize),
        Remove(usize),
    }

    fn beta_op_strategy() -> impl Strategy<Value = BetaOp> {
        prop_oneof![
            (0..5_usize).prop_map(BetaOp::Insert),
            (0..5_usize).prop_map(BetaOp::Remove),
        ]
    }

    fn apply_beta_op(op: &BetaOp, mem: &mut BetaMemory, model: &mut BetaModel, tokens: &[TokenId]) {
        match *op {
            BetaOp::Insert(idx) => {
                mem.insert(tokens[idx]);
                model.insert(idx);
            }
            BetaOp::Remove(idx) => {
                mem.remove(tokens[idx]);
                model.remove(idx);
            }
        }
    }

    proptest! {
        /// After arbitrary insert/remove ops, `contains`, `len`, and `is_empty`
        /// all match the shadow model (a plain `HashSet`).
        #[test]
        fn beta_memory_model_matches_implementation(
            ops in proptest::collection::vec(beta_op_strategy(), 0..100)
        ) {
            let mut token_map: SlotMap<TokenId, ()> = SlotMap::with_key();
            let tokens: Vec<TokenId> = (0..5).map(|_| token_map.insert(())).collect();

            let mut mem = BetaMemory::new(BetaMemoryId(0));
            let mut model = BetaModel::default();

            for op in &ops {
                apply_beta_op(op, &mut mem, &mut model, &tokens);
            }

            // contains matches for every token in the pool
            for (idx, &tok) in tokens.iter().enumerate() {
                prop_assert_eq!(
                    mem.contains(tok),
                    model.contains(idx),
                    "contains mismatch for token index {}",
                    idx
                );
            }

            // len and is_empty are consistent
            prop_assert_eq!(mem.len(), model.len(), "len mismatch");
            prop_assert_eq!(mem.is_empty(), model.is_empty(), "is_empty mismatch");
        }

        /// Inserting the same token twice is idempotent: `len` does not increase.
        #[test]
        fn beta_memory_insert_idempotent(token_idx in 0..5_usize) {
            let mut token_map: SlotMap<TokenId, ()> = SlotMap::with_key();
            let tokens: Vec<TokenId> = (0..5).map(|_| token_map.insert(())).collect();

            let mut mem = BetaMemory::new(BetaMemoryId(0));
            mem.insert(tokens[token_idx]);
            let len_after_first = mem.len();

            mem.insert(tokens[token_idx]);
            let len_after_second = mem.len();

            prop_assert_eq!(len_after_first, len_after_second,
                "duplicate insert must not increase len");
            prop_assert!(mem.contains(tokens[token_idx]),
                "token must be present after insert");
        }

        /// Removing a token that is not present is a no-op: `len` is unchanged.
        #[test]
        fn beta_memory_remove_missing_is_noop(
            present_idx in 0..4_usize,
            absent_idx in 4..5_usize,
        ) {
            let mut token_map: SlotMap<TokenId, ()> = SlotMap::with_key();
            let tokens: Vec<TokenId> = (0..5).map(|_| token_map.insert(())).collect();

            let mut mem = BetaMemory::new(BetaMemoryId(0));
            mem.insert(tokens[present_idx]);

            let len_before = mem.len();
            mem.remove(tokens[absent_idx]); // absent_idx not inserted
            let len_after = mem.len();

            prop_assert_eq!(len_before, len_after,
                "removing absent token must not change len");
        }

        /// After `clear()`, the memory is always empty.
        #[test]
        fn beta_memory_clear_resets_everything(
            ops in proptest::collection::vec(beta_op_strategy(), 0..50)
        ) {
            let mut token_map: SlotMap<TokenId, ()> = SlotMap::with_key();
            let tokens: Vec<TokenId> = (0..5).map(|_| token_map.insert(())).collect();

            let mut mem = BetaMemory::new(BetaMemoryId(0));
            let mut model = BetaModel::default();

            for op in &ops {
                apply_beta_op(op, &mut mem, &mut model, &tokens);
            }

            mem.clear();

            prop_assert!(mem.is_empty(), "is_empty must be true after clear()");
            prop_assert_eq!(mem.len(), 0, "len must be 0 after clear()");
        }
    }

    // ===========================================================================
    // BetaMemory variable-index property tests
    // ===========================================================================

    use crate::binding::{field, ValueRef};
    use crate::value::{AtomKey, Value};

    /// Shadow model for indexed `BetaMemory`: tracks both the token set and a
    /// per-variable, per-key set of token IDs.
    #[derive(Default)]
    struct IndexedBetaModel {
        tokens: std::collections::HashSet<usize>,
        /// `var_idx` -> `key_idx` -> set of token indices
        var_index: std::collections::HashMap<
            usize,
            std::collections::HashMap<i64, std::collections::HashSet<usize>>,
        >,
    }

    impl IndexedBetaModel {
        fn insert(&mut self, idx: usize, key_val: i64, indexed_var: usize) {
            self.tokens.insert(idx);
            self.var_index
                .entry(indexed_var)
                .or_default()
                .entry(key_val)
                .or_default()
                .insert(idx);
        }

        fn remove(&mut self, idx: usize, key_val: i64, indexed_var: usize) {
            self.tokens.remove(&idx);
            if let Some(key_map) = self.var_index.get_mut(&indexed_var) {
                if let Some(set) = key_map.get_mut(&key_val) {
                    set.remove(&idx);
                    if set.is_empty() {
                        key_map.remove(&key_val);
                    }
                }
            }
        }

        fn lookup(&self, var_idx: usize, key_val: i64) -> std::collections::HashSet<usize> {
            self.var_index
                .get(&var_idx)
                .and_then(|m| m.get(&key_val))
                .cloned()
                .unwrap_or_default()
        }
    }

    /// An operation for the indexed beta memory tests.
    #[derive(Clone, Debug)]
    enum IndexedBetaOp {
        Insert { token_idx: usize, key_val: i64 },
        Remove { token_idx: usize },
    }

    fn indexed_beta_op_strategy() -> impl Strategy<Value = IndexedBetaOp> {
        prop_oneof![
            (0..5_usize, 0..4_i64).prop_map(|(t, k)| IndexedBetaOp::Insert {
                token_idx: t,
                key_val: k,
            }),
            (0..5_usize).prop_map(|t| IndexedBetaOp::Remove { token_idx: t }),
        ]
    }

    /// The one field that these tests index.
    const INDEXED: BoundField = field(0);

    /// The value of a token that holds an integer in the indexed field.
    fn holding<'v>(value: &'v ValueRef) -> impl Fn(BoundField) -> Option<&'v ValueRef> {
        move |field| (field == INDEXED).then_some(value)
    }

    fn integer(value: i64) -> ValueRef {
        ValueRef::new(Value::Integer(value))
    }

    proptest! {
        /// After arbitrary insert_indexed/remove_indexed ops, the variable index
        /// matches a shadow model. Every token in the index is also in the main
        /// token set, and every token in the main set with a matching binding
        /// appears in the index.
        #[test]
        fn beta_memory_var_index_tracks_tokens(
            ops in proptest::collection::vec(indexed_beta_op_strategy(), 0..80)
        ) {
            let mut token_map: SlotMap<TokenId, ()> = SlotMap::with_key();
            let tokens: Vec<TokenId> = (0..5).map(|_| token_map.insert(())).collect();

            let indexed_var = INDEXED;
            let mut mem = BetaMemory::new(BetaMemoryId(0));
            mem.request_var_index_empty(indexed_var);

            let mut model = IndexedBetaModel::default();

            // Track the last key value each token was inserted with (for removal)
            let mut token_keys: std::collections::HashMap<usize, i64> = std::collections::HashMap::new();

            for op in &ops {
                match *op {
                    IndexedBetaOp::Insert { token_idx, key_val } => {
                        // If already present with a different key, remove first
                        if let Some(&old_key) = token_keys.get(&token_idx) {
                            if model.tokens.contains(&token_idx) {
                                let old_value = integer(old_key);
                                mem.remove_indexed(tokens[token_idx], holding(&old_value));
                                model.remove(token_idx, old_key, 0);
                            }
                        }
                        let value = integer(key_val);
                        mem.insert_indexed(tokens[token_idx], holding(&value));
                        model.insert(token_idx, key_val, 0);
                        token_keys.insert(token_idx, key_val);
                    }
                    IndexedBetaOp::Remove { token_idx } => {
                        if let Some(&stored_key) = token_keys.get(&token_idx) {
                            if model.tokens.contains(&token_idx) {
                                let value = integer(stored_key);
                                mem.remove_indexed(tokens[token_idx], holding(&value));
                                model.remove(token_idx, stored_key, 0);
                                token_keys.remove(&token_idx);
                            }
                        }
                    }
                }
            }

            // Verify: for each key value, lookup matches model
            for key_val in 0..4_i64 {
                let atom_key = AtomKey::Integer(key_val);
                let actual: std::collections::HashSet<TokenId> = mem
                    .lookup_by_var(indexed_var, &atom_key)
                    .map(|sv| sv.iter().copied().collect())
                    .unwrap_or_default();
                let expected_indices = model.lookup(0, key_val);
                let expected: std::collections::HashSet<TokenId> =
                    expected_indices.iter().map(|&idx| tokens[idx]).collect();
                prop_assert_eq!(
                    actual, expected,
                    "lookup_by_var mismatch for key_val={}",
                    key_val
                );
            }

            // Verify: every token in the index is in the main set
            for key_val in 0..4_i64 {
                let atom_key = AtomKey::Integer(key_val);
                if let Some(indexed_tokens) = mem.lookup_by_var(indexed_var, &atom_key) {
                    for &tid in indexed_tokens {
                        prop_assert!(
                            mem.contains(tid),
                            "indexed token {:?} not in main token set (key={})",
                            tid,
                            key_val
                        );
                    }
                }
            }
        }

        /// `lookup_by_var` returns the same result as a full scan+filter.
        #[test]
        fn beta_memory_lookup_matches_scan(
            key_vals in proptest::collection::vec(0..4_i64, 5..=5)
        ) {
            let mut token_map: SlotMap<TokenId, ()> = SlotMap::with_key();
            let tokens: Vec<TokenId> = (0..5).map(|_| token_map.insert(())).collect();

            let indexed_var = INDEXED;
            let mut mem = BetaMemory::new(BetaMemoryId(0));
            mem.request_var_index_empty(indexed_var);

            // Build a map from TokenId -> key_val for brute-force scanning
            let mut tid_to_key: std::collections::HashMap<TokenId, i64> =
                std::collections::HashMap::new();

            // Insert 5 tokens with potentially overlapping keys
            for (i, &kv) in key_vals.iter().enumerate() {
                let value = integer(kv);
                mem.insert_indexed(tokens[i], holding(&value));
                tid_to_key.insert(tokens[i], kv);
            }

            // For each possible key, verify lookup matches a brute-force scan
            for query_key in 0..4_i64 {
                let atom_key = AtomKey::Integer(query_key);

                // Indexed lookup
                let indexed_result: std::collections::HashSet<TokenId> = mem
                    .lookup_by_var(indexed_var, &atom_key)
                    .map(|sv| sv.iter().copied().collect())
                    .unwrap_or_default();

                // Brute-force scan using tid_to_key map
                let scan_result: std::collections::HashSet<TokenId> = mem
                    .iter()
                    .filter(|tid| tid_to_key.get(tid) == Some(&query_key))
                    .collect();

                prop_assert_eq!(
                    indexed_result, scan_result,
                    "index lookup vs scan mismatch for key={}",
                    query_key
                );
            }
        }

        /// After `clear()`, `indexed_vars` is preserved but lookups return empty.
        #[test]
        fn beta_memory_clear_preserves_indexed_vars(
            key_vals in proptest::collection::vec(0..4_i64, 1..5)
        ) {
            let mut token_map: SlotMap<TokenId, ()> = SlotMap::with_key();
            let tokens: Vec<TokenId> = (0..5).map(|_| token_map.insert(())).collect();

            let indexed_var = INDEXED;
            let mut mem = BetaMemory::new(BetaMemoryId(0));
            mem.request_var_index_empty(indexed_var);

            for (i, &kv) in key_vals.iter().enumerate() {
                let value = integer(kv);
                mem.insert_indexed(tokens[i], holding(&value));
            }

            mem.clear();

            // Index config preserved
            prop_assert!(mem.is_var_indexed(indexed_var),
                "indexed_vars must survive clear()");

            // Lookups return empty
            for kv in 0..4_i64 {
                let atom_key = AtomKey::Integer(kv);
                let result = mem.lookup_by_var(indexed_var, &atom_key);
                prop_assert!(
                    result.is_none() || result.unwrap().is_empty(),
                    "lookup must return empty after clear() for key={}",
                    kv
                );
            }
        }

        /// `request_var_index` is idempotent: calling it twice doesn't duplicate.
        #[test]
        fn beta_memory_request_var_index_idempotent(index in 0..10_u32) {
            let mut mem = BetaMemory::new(BetaMemoryId(0));
            let vid = field(index);

            mem.request_var_index_empty(vid);
            prop_assert!(mem.is_var_indexed(vid));

            mem.request_var_index_empty(vid);
            prop_assert!(mem.is_var_indexed(vid));

            // indexed_vars should have exactly one entry for this var
            let count = mem.indexed_vars.iter().filter(|&&v| v == vid).count();
            prop_assert_eq!(count, 1, "duplicate entry in indexed_vars after double request");
        }
    }

    // ===========================================================================
    // BetaNetwork property tests
    // ===========================================================================

    /// An operation that creates a new node in the `BetaNetwork`.
    ///
    /// All parents are drawn from `created_node_ids` (already-created nodes)
    /// or the root. Alpha memories are drawn from a pre-allocated pool.
    #[allow(clippy::enum_variant_names)] // All variants are "make X node" operations; the prefix is intentional
    #[derive(Clone, Debug)]
    enum NetOp {
        /// Create a join node attached to parent at `parent_slot` in `created_nodes`.
        MakeJoin {
            alpha_idx: usize,
            parent_slot: usize,
        },
        /// Create a terminal node attached to the parent at `parent_slot`.
        MakeTerminal { parent_slot: usize },
        /// Create a negative node attached to parent at `parent_slot`.
        MakeNegative {
            alpha_idx: usize,
            parent_slot: usize,
        },
        /// Create an exists node attached to parent at `parent_slot`.
        MakeExists {
            alpha_idx: usize,
            parent_slot: usize,
        },
    }

    fn net_op_strategy() -> impl Strategy<Value = NetOp> {
        prop_oneof![
            3 => (0..4_usize, 0..8_usize).prop_map(|(a, p)| NetOp::MakeJoin { alpha_idx: a, parent_slot: p }),
            2 => (0..8_usize).prop_map(|p| NetOp::MakeTerminal { parent_slot: p }),
            2 => (0..4_usize, 0..8_usize).prop_map(|(a, p)| NetOp::MakeNegative { alpha_idx: a, parent_slot: p }),
            2 => (0..4_usize, 0..8_usize).prop_map(|(a, p)| NetOp::MakeExists { alpha_idx: a, parent_slot: p }),
        ]
    }

    proptest! {
        /// Arbitrary sequences of node-creation operations maintain the structural
        /// consistency invariants verified by `debug_assert_consistency`.
        ///
        /// This verifies: parent/child references are valid, memory IDs are valid,
        /// alpha reverse indices are accurate, and the root node is always present.
        #[test]
        fn beta_network_arbitrary_ops_maintain_consistency(
            ops in proptest::collection::vec(net_op_strategy(), 0..30)
        ) {
            // Pre-allocate a small pool of alpha memory IDs.
            // The real alpha network isn't involved here; we only test structural
            // consistency of the beta network itself.
            let alpha_mems = [
                AlphaMemoryId(0),
                AlphaMemoryId(1),
                AlphaMemoryId(2),
                AlphaMemoryId(3),
            ];

            let root = NodeId(0);
            let mut net = BetaNetwork::new(root);

            // Track all created node IDs so we can use them as parents.
            // The root is always a valid parent.
            let mut created_nodes: Vec<NodeId> = vec![root];

            for op in &ops {
                // Resolve the parent slot modulo current length (always >= 1 because
                // root is always present).
                let num_nodes = created_nodes.len();

                match *op {
                    NetOp::MakeJoin { alpha_idx, parent_slot } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        let alpha = alpha_mems[alpha_idx];
                        let (node_id, _mem_id) =
                            net.create_join_node(parent, alpha, vec![], vec![]);
                        // Verify the new node immediately exists in the network
                        prop_assert!(net.get_node(node_id).is_some(),
                            "newly created join node must exist");
                        // Verify the alpha memory feeds it
                        prop_assert!(
                            net.subscribers_for_alpha(alpha).any(|node| node == node_id),
                            "alpha memory must feed the join node"
                        );
                        created_nodes.push(node_id);
                    }
                    NetOp::MakeTerminal { parent_slot } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        // Each rule has one terminal.
                        let rule = RuleId(net.next_node_id);
                        let node_id = net.create_terminal_node(parent, rule, Salience::DEFAULT);
                        prop_assert!(net.get_node(node_id).is_some(),
                            "newly created terminal node must exist");
                        // Terminal nodes are not added to created_nodes as parents
                        // because they cannot have children (attach_child_to_parent
                        // is a no-op for Terminal/NccPartner nodes).
                    }
                    NetOp::MakeNegative { alpha_idx, parent_slot } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        let alpha = alpha_mems[alpha_idx];
                        let (node_id, _mem_id, _neg_mem_id) =
                            net.create_negative_node(parent, alpha, vec![]);
                        prop_assert!(net.get_node(node_id).is_some(),
                            "newly created negative node must exist");
                        // Verify the alpha memory feeds it
                        prop_assert!(
                            net.subscribers_for_alpha(alpha).any(|node| node == node_id),
                            "alpha memory must feed the negative node"
                        );
                        created_nodes.push(node_id);
                    }
                    NetOp::MakeExists { alpha_idx, parent_slot } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        let alpha = alpha_mems[alpha_idx];
                        let (node_id, _mem_id, _exists_mem_id) =
                            net.create_exists_node(parent, alpha, vec![]);
                        prop_assert!(net.get_node(node_id).is_some(),
                            "newly created exists node must exist");
                        // Verify the alpha memory feeds it
                        prop_assert!(
                            net.subscribers_for_alpha(alpha).any(|node| node == node_id),
                            "alpha memory must feed the exists node"
                        );
                        created_nodes.push(node_id);
                    }
                }

                // Full structural consistency check after every operation.
                net.debug_assert_consistency();
            }

            // All created nodes must still be present in the network.
            for &node_id in &created_nodes {
                prop_assert!(net.get_node(node_id).is_some(),
                    "node {node_id:?} must still exist after all ops");
            }
        }

        /// Every join, negative and exists node created for an alpha memory is
        /// among its subscribers exactly once, oldest first.
        #[test]
        fn subscribers_for_alpha_tracks_every_pattern_node(
            nodes in proptest::collection::vec((0..4_u32, 0..3_u8), 1..20)
        ) {
            let root = NodeId(0);
            let mut net = BetaNetwork::new(root);
            let mut expected: [Vec<NodeId>; 4] = Default::default();

            for &(memory, kind) in &nodes {
                let alpha = AlphaMemoryId(memory);
                let node = match kind {
                    0 => net.create_join_node(root, alpha, vec![], vec![]).0,
                    1 => net.create_negative_node(root, alpha, vec![]).0,
                    _ => net.create_exists_node(root, alpha, vec![]).0,
                };
                expected[memory as usize].push(node);
            }

            for (memory, expected) in (0..).zip(&expected) {
                let actual: Vec<_> = net.subscribers_for_alpha(AlphaMemoryId(memory)).collect();
                prop_assert_eq!(&actual, expected);
            }
            net.debug_assert_consistency();
        }

        /// Parent-child relationships are always bi-directional: a node listed as
        /// the parent of a child should list that child in its `children` vec.
        #[test]
        fn parent_child_relationship_bidirectional(
            ops in proptest::collection::vec(net_op_strategy(), 0..20)
        ) {
            let alpha_mems = [
                AlphaMemoryId(0),
                AlphaMemoryId(1),
                AlphaMemoryId(2),
                AlphaMemoryId(3),
            ];

            let root = NodeId(0);
            let mut net = BetaNetwork::new(root);
            let mut created_nodes: Vec<NodeId> = vec![root];

            for op in &ops {
                let num_nodes = created_nodes.len();
                let (node_id_opt, parent_id) = match *op {
                    NetOp::MakeJoin { alpha_idx, parent_slot } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        let (node_id, _) =
                            net.create_join_node(parent, alpha_mems[alpha_idx], vec![], vec![]);
                        created_nodes.push(node_id);
                        (Some(node_id), parent)
                    }
                    NetOp::MakeTerminal { parent_slot } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        // Each rule has one terminal.
                        let rule = RuleId(net.next_node_id);
                        let node_id = net.create_terminal_node(parent, rule, Salience::DEFAULT);
                        (Some(node_id), parent)
                    }
                    NetOp::MakeNegative { alpha_idx, parent_slot } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        let (node_id, _, _) =
                            net.create_negative_node(parent, alpha_mems[alpha_idx], vec![]);
                        created_nodes.push(node_id);
                        (Some(node_id), parent)
                    }
                    NetOp::MakeExists { alpha_idx, parent_slot } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        let (node_id, _, _) =
                            net.create_exists_node(parent, alpha_mems[alpha_idx], vec![]);
                        created_nodes.push(node_id);
                        (Some(node_id), parent)
                    }
                };

                // If a node was created, verify the parent's children list contains it.
                // (Terminal nodes don't get added as children of Terminal/NccPartner parents,
                //  but attach_child_to_parent is always called — it just silently skips
                //  those node types. We only assert for non-terminal parents.)
                if let Some(node_id) = node_id_opt {
                    if let Some(parent_node) = net.get_node(parent_id) {
                        let children: Option<&Arc<[NodeId]>> = match parent_node {
                            BetaNode::Root { children, .. }
                            | BetaNode::Join { children, .. }
                            | BetaNode::Negative { children, .. }
                            | BetaNode::Ncc { children, .. }
                            | BetaNode::Exists { children, .. }
                            | BetaNode::Predicate { children, .. } => Some(children),
                            BetaNode::Terminal { .. } | BetaNode::NccPartner { .. } => None,
                        };
                        if let Some(children) = children {
                            prop_assert!(
                                children.contains(&node_id),
                                "parent {parent_id:?} children list does not contain child {node_id:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
