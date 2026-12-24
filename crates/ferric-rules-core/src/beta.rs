//! Beta network and beta memory.
//!
//! The beta network is the second stage of the Rete algorithm. It performs
//! joins between alpha memories (facts) and beta memories (partial matches/tokens).

use crate::ordered_set::OrderedSet;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use smallvec::SmallVec;
use std::sync::Arc;

use crate::alpha::{AlphaMemoryId, SlotIndex};
use crate::binding::{BindingSet, VarId};
use crate::comparison::Comparison;
use crate::exists::{ExistsMemory, ExistsMemoryId};
use crate::ncc::{NccMemory, NccMemoryId};
use crate::negative::{NegativeMemory, NegativeMemoryId};
use crate::pattern_network::{PatternEntry, PatternNetwork, PatternNodeId};
use crate::sequence::SequencePattern;
use crate::token::{NodeId, TokenId, TokenStore};
use crate::value::{AtomKey, Value};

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

/// A join test compares a variable binding from the left (token) with
/// a slot value from the right (fact).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct JoinTest {
    pub alpha_slot: SlotIndex,
    pub beta_var: VarId,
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

/// Allocated only for memories whose children need NCC parent chronology.
#[derive(Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct NccParentRanks {
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    ranks: HashMap<TokenId, u64>,
    next: u64,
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
    /// Variable indices: `VarId` → `AtomKey` → set of `TokenId`s with that binding value.
    /// Enables O(1) lookup during right activation instead of full parent-token scans.
    #[cfg_attr(
        feature = "serde",
        serde(with = "crate::serde_helpers::fx_hash_map_of_fx_hash_map")
    )]
    pub(crate) var_indices: HashMap<VarId, HashMap<AtomKey, SmallVec<[TokenId; 4]>>>,
    /// Which variables are currently indexed. Survives `clear()` (like alpha memory's
    /// `indexed_slots`), since the index configuration is a compile-time decision.
    pub(crate) indexed_vars: SmallVec<[VarId; 4]>,
    ncc_parent_ranks: Option<Box<NccParentRanks>>,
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
            ncc_parent_ranks: None,
        }
    }

    /// Enable constant-time NCC parent chronology lookup, including online
    /// compilation onto an already populated memory.
    fn enable_ncc_parent_ranks(&mut self) {
        if self.ncc_parent_ranks.is_none() {
            let mut ranks = Box::<NccParentRanks>::default();
            for (index, &token) in self.tokens.iter().enumerate() {
                ranks
                    .ranks
                    .insert(token, u64::try_from(index).expect("tokens fit rank space"));
            }
            ranks.next = u64::try_from(self.tokens.len()).expect("tokens fit rank space");
            self.ncc_parent_ranks = Some(ranks);
        }
    }

    /// Higher ranks identify newer tokens. Callers obtain ranks at batch flush
    /// time, because an exhausted counter may rebase them during insertion.
    pub(crate) fn ncc_parent_rank(&self, token: TokenId) -> Option<u64> {
        self.ncc_parent_ranks.as_ref()?.ranks.get(&token).copied()
    }

    fn record_ncc_parent_rank(&mut self, token: TokenId) {
        let Some(ranks) = &mut self.ncc_parent_ranks else {
            return;
        };
        if ranks.next == u64::MAX {
            // The newly inserted token is already the last ordered member.
            // Rebase once at exhaustion without relying on recyclable TokenIds.
            ranks.ranks.clear();
            for (index, &member) in self.tokens.iter().enumerate() {
                ranks
                    .ranks
                    .insert(member, u64::try_from(index).expect("tokens fit rank space"));
            }
            ranks.next = u64::try_from(self.tokens.len()).expect("tokens fit rank space");
        } else {
            ranks.ranks.insert(token, ranks.next);
            ranks.next += 1;
        }
    }

    fn validate_ncc_parent_ranks(&self) -> Result<(), String> {
        let Some(ranks) = &self.ncc_parent_ranks else {
            return Ok(());
        };
        crate::snapshot::require_eq!(
            ranks.ranks.len(),
            self.tokens.len(),
            "NCC parent rank membership mismatch"
        );
        let mut previous = None;
        for token in &self.tokens {
            let rank = *ranks.ranks.get(token).ok_or("missing NCC parent rank")?;
            crate::snapshot::require!(rank < ranks.next, "NCC parent rank exceeds counter");
            crate::snapshot::require!(
                previous.map_or(true, |earlier| earlier < rank),
                "NCC parent ranks are not in insertion order"
            );
            previous = Some(rank);
        }
        Ok(())
    }

    /// Request indexing on a particular variable binding and backfill existing tokens.
    ///
    /// Called during online rule compilation when a new child join may be
    /// attached to an already-populated beta memory. Idempotent — duplicate
    /// requests are ignored.
    pub fn request_var_index(&mut self, var_id: VarId, token_store: &TokenStore) {
        if self.indexed_vars.contains(&var_id) {
            return;
        }

        self.indexed_vars.push(var_id);

        for token_id in self.tokens.iter().copied() {
            let Some(value) = token_store
                .get(token_id)
                .and_then(|token| token.bindings.get(var_id))
            else {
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
    pub fn request_var_index_empty(&mut self, var_id: VarId) {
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
    pub fn is_var_indexed(&self, var_id: VarId) -> bool {
        self.indexed_vars.contains(&var_id)
    }

    /// Lookup tokens by variable binding value.
    ///
    /// Returns the set of tokens whose binding for `var_id` matches `key`,
    /// or `None` if no tokens match (or the variable is not indexed).
    #[must_use]
    pub fn lookup_by_var(&self, var_id: VarId, key: &AtomKey) -> Option<&SmallVec<[TokenId; 4]>> {
        self.var_indices.get(&var_id)?.get(key)
    }

    /// Insert a token into the memory.
    ///
    /// If the token is already present, this is a no-op.
    pub fn insert(&mut self, token_id: TokenId) {
        if self.tokens.insert(token_id) {
            self.record_ncc_parent_rank(token_id);
        }
    }

    /// Insert a token with its bindings, updating variable indices.
    ///
    /// If the memory has indexed variables, extracts the corresponding binding
    /// values and adds the token to the appropriate index entries.
    pub fn insert_indexed(&mut self, token_id: TokenId, bindings: &BindingSet) {
        if !self.tokens.insert(token_id) {
            return;
        }
        self.record_ncc_parent_rank(token_id);
        for &var_id in &self.indexed_vars {
            if let Some(value) = bindings.get(var_id) {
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

    /// Index a binding that a token gains after its insertion. The caller
    /// covers all tokens of the memory, oldest first, and none of them may bind
    /// the variable yet.
    pub(crate) fn index_late_binding(&mut self, token_id: TokenId, var_id: VarId, value: &Value) {
        if !self.is_var_indexed(var_id) {
            return;
        }
        if let Some(key) = AtomKey::from_value(value) {
            self.var_indices
                .entry(var_id)
                .or_default()
                .entry(key)
                .or_default()
                .push(token_id);
        }
    }

    /// Remove a token from the memory.
    ///
    /// If the token is not present, this is a no-op.
    pub fn remove(&mut self, token_id: TokenId) {
        self.tokens.remove(&token_id);
        if let Some(ranks) = &mut self.ncc_parent_ranks {
            ranks.ranks.remove(&token_id);
        }
    }

    /// Remove a token with its bindings, updating variable indices.
    ///
    /// Mirrors `insert_indexed`: removes the token from all variable index entries
    /// that correspond to its binding values.
    pub fn remove_indexed(&mut self, token_id: TokenId, bindings: &BindingSet) {
        self.remove(token_id);
        for &var_id in &self.indexed_vars {
            if let Some(value) = bindings.get(var_id) {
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
        if let Some(ranks) = &mut self.ncc_parent_ranks {
            ranks.ranks.clear();
            ranks.next = 0;
        }
    }
}

/// Simple identifier for rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RuleId(pub u32);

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
    /// The rule's match-time conditions to evaluate after the join tests.
    pub conditions: Vec<(RuleId, u32)>,
    /// The variables that the pattern binds for these conditions.
    pub bindings: Vec<(SlotIndex, VarId)>,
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
        bindings: Arc<[(SlotIndex, VarId)]>,
        /// The variable that holds the address of the matched fact, once a
        /// rule has a later pattern that joins on it. Always the join's own
        /// [`BetaNetwork::fact_variable`].
        fact_binding: Option<VarId>,
        memory: BetaMemoryId,
        children: Arc<[NodeId]>,
    },
    /// Predicate node: filters a partial match using a runtime-owned condition.
    ///
    /// Core stores only the condition's rule-local index. The runtime evaluates
    /// the expression when the parent token arrives, then tells the network
    /// whether to create this node's pass-through token.
    Predicate {
        parent: NodeId,
        rule: RuleId,
        condition_index: u32,
        /// Whether matches gain an absent recency position here.
        own_join: bool,
        memory: BetaMemoryId,
        children: Arc<[NodeId]>,
    },
    /// Terminal node: produces activations for a rule.
    Terminal {
        parent: NodeId,
        rule: RuleId,
        salience: Salience,
        complexity: u16,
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
    Ncc {
        parent: NodeId,
        /// The NCC partner node ID (at bottom of subnetwork).
        partner: NodeId,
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

impl BetaNode {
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
}

/// The beta network.
///
/// Manages beta nodes and beta memories. Coordinates with the alpha network
/// to perform joins and produce activations.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BetaNetwork {
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) nodes: HashMap<NodeId, BetaNode>,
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
    /// NCCs that may wait for their subnetwork entry during propagation.
    ///
    /// This holds every NCC nested inside an enclosing NCC's subnetwork, and
    /// every pure double negation (`(exists (and ...))`; see
    /// `ncc_is_pure_double_negation`). Other top-level NCCs never pay for the
    /// check. The compiler
    /// registers NCCs as it builds them. This derived index is omitted from
    /// snapshots and dropped by rule removal; `None` is rebuilt from the
    /// graph on demand.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) ncc_entry_waits: Option<HashMap<NodeId, NccEntryWait>>,
    /// Joins that a rule being installed made bind their fact, but whose
    /// matches still lack the address. Priming the rule empties the list.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) late_fact_bindings: Vec<NodeId>,
}

/// How an NCC may wait for its subnetwork entry under the same parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NccEntryWait {
    /// The child of the NCC's parent that begins its subnetwork.
    pub(crate) entry: NodeId,
    /// Whether the NCC's pass-through tokens are results for an enclosing
    /// NCC, so it waits for an entry that is visited after it.
    pub(crate) nested: bool,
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
            ncc_entry_waits: Some(HashMap::default()),
            late_fact_bindings: Vec::new(),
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

    /// Find the graph still needed by surviving terminals, including NCC
    /// partner subnetworks which are not ordinary ancestors of the terminal.
    pub(crate) fn retained_nodes(&self, removed_rules: &HashSet<RuleId>) -> HashSet<NodeId> {
        let mut pending: Vec<_> = self
            .nodes
            .iter()
            .filter_map(|(&id, node)| {
                matches!(node, BetaNode::Terminal { rule, .. } if !removed_rules.contains(rule))
                    .then_some(id)
            })
            .collect();
        pending.push(self.root_id);
        let mut retained = HashSet::default();
        while let Some(id) = pending.pop() {
            if !retained.insert(id) {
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
        retained
    }

    /// Retain live nodes and compact only memory IDs. Node and token identities
    /// stay stable, so surviving matches and their agenda chronology are intact.
    pub(crate) fn retain_nodes(&mut self, retained: &HashSet<NodeId>) -> HashSet<AlphaMemoryId> {
        self.nodes.retain(|id, _| retained.contains(id));
        if let Some(waits) = &mut self.ncc_entry_waits {
            waits.retain(|id, _| retained.contains(id));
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
        bindings: Vec<(SlotIndex, VarId)>,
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
            bindings: bindings.into(),
            fact_binding: None,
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

    /// The variable for the address of the fact that a join matches, whether or
    /// not the join binds it. Only a malformed network has joins without one.
    pub(crate) fn fact_variable(&self, join: NodeId) -> Option<VarId> {
        let mut position = 0;
        let mut node = self.nodes.get(&join);
        while let Some(parent) = node
            .and_then(BetaNode::parent_node)
            .and_then(|parent| self.nodes.get(&parent))
        {
            position += u16::from(matches!(parent, BetaNode::Join { .. }));
            node = Some(parent);
        }
        VarId::fact_address(position)
    }

    /// Make a join bind the address of each fact that it matches, so that new
    /// nodes below it can join on it. Matches that the join already has get the
    /// address when the new rule is primed.
    pub(crate) fn bind_fact(&mut self, join: NodeId) -> VarId {
        let variable = self
            .fact_variable(join)
            .expect("a rule has no more patterns than fact addresses");
        let Some(BetaNode::Join {
            fact_binding,
            memory,
            ..
        }) = self.nodes.get_mut(&join)
        else {
            panic!("only a join matches a fact that later patterns can name");
        };
        if fact_binding.replace(variable).is_none() && !self.memories[memory.0 as usize].is_empty()
        {
            self.late_fact_bindings.push(join);
        }
        variable
    }

    /// Let a new negative or exists node look for one match at a time.
    pub(crate) fn set_search(&mut self, node: NodeId, new: Option<MatchSearch>) {
        match self.nodes.get_mut(&node) {
            Some(BetaNode::Negative { search, .. } | BetaNode::Exists { search, .. }) => {
                *search = new.map(Arc::new);
            }
            _ => panic!("only negative and exists nodes search for a match"),
        }
    }

    /// Create a predicate node as a child of the given parent.
    ///
    /// Returns the new node and its pass-through beta memory.
    #[allow(clippy::cast_possible_truncation)]
    pub fn create_predicate_node(
        &mut self,
        parent: NodeId,
        rule: RuleId,
        condition_index: u32,
        own_join: bool,
    ) -> (NodeId, BetaMemoryId) {
        let node_id = self.allocate_node_id();

        let memory_id = BetaMemoryId(self.next_memory_id);
        self.next_memory_id += 1;

        let node = BetaNode::Predicate {
            parent,
            rule,
            condition_index,
            own_join,
            memory: memory_id,
            children: Arc::from([]),
        };

        self.nodes.insert(node_id, node);
        debug_assert_eq!(self.memories.len(), memory_id.0 as usize);
        self.memories.push(BetaMemory::new(memory_id));
        self.attach_child_to_parent(parent, node_id);

        (node_id, memory_id)
    }

    /// Create a terminal node as a child of the given parent.
    ///
    /// Returns the new terminal node's ID.
    pub fn create_terminal_node(
        &mut self,
        parent: NodeId,
        rule: RuleId,
        salience: Salience,
    ) -> NodeId {
        self.create_terminal_node_with_complexity(parent, rule, salience, 0)
    }

    /// Create a terminal with CLIPS unsigned 11-bit rule specificity.
    pub fn create_terminal_node_with_complexity(
        &mut self,
        parent: NodeId,
        rule: RuleId,
        salience: Salience,
        complexity: u16,
    ) -> NodeId {
        let node_id = self.allocate_node_id();

        let node = BetaNode::Terminal {
            parent,
            rule,
            salience,
            complexity: complexity & 0x07ff,
        };

        self.nodes.insert(node_id, node);

        self.attach_child_to_parent(parent, node_id);

        node_id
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

    /// Allocate a new NCC memory without creating a node.
    ///
    /// This is used for coordination between NCC nodes and their partners.
    #[allow(clippy::cast_possible_truncation)]
    pub fn allocate_ncc_memory(&mut self) -> NccMemoryId {
        let id = NccMemoryId(self.next_ncc_memory_id);
        self.next_ncc_memory_id += 1;
        debug_assert_eq!(self.ncc_memories.len(), id.0 as usize);
        self.ncc_memories.push(NccMemory::new(id));
        id
    }

    /// Create an NCC node as a child of the given parent.
    ///
    /// An NCC node blocks parent tokens when the subnetwork (ending at the partner)
    /// produces any results. Returns the node ID, beta memory ID (for unblocked tokens),
    /// and NCC memory ID (for result tracking).
    ///
    /// The NCC memory must be allocated separately using `allocate_ncc_memory()`.
    #[allow(clippy::cast_possible_truncation)]
    pub fn create_ncc_node(
        &mut self,
        parent: NodeId,
        partner: NodeId,
        ncc_memory_id: NccMemoryId,
    ) -> (NodeId, BetaMemoryId) {
        let parent_memory = self
            .memory_id_for_node(parent)
            .expect("NCC parent owns memory");
        self.get_memory_mut(parent_memory)
            .expect("NCC parent memory exists")
            .enable_ncc_parent_ranks();
        let node_id = self.allocate_node_id();

        let memory_id = BetaMemoryId(self.next_memory_id);
        self.next_memory_id += 1;

        let node = BetaNode::Ncc {
            parent,
            partner,
            memory: memory_id,
            ncc_memory: ncc_memory_id,
            children: Arc::from([]),
        };

        self.nodes.insert(node_id, node);
        debug_assert_eq!(self.memories.len(), memory_id.0 as usize);
        self.memories.push(BetaMemory::new(memory_id));

        self.attach_child_to_parent(parent, node_id);

        (node_id, memory_id)
    }

    /// Create an NCC partner node as a child of the given parent.
    ///
    /// The NCC partner sits at the bottom of the subnetwork and reports results
    /// to the NCC node. It has no children and no beta memory (it doesn't propagate
    /// downstream in the normal sense).
    ///
    /// Returns the partner node ID.
    #[allow(clippy::cast_possible_truncation)]
    pub fn create_ncc_partner(
        &mut self,
        parent: NodeId,
        ncc_node_id: NodeId,
        ncc_memory_id: NccMemoryId,
    ) -> NodeId {
        let node_id = self.allocate_node_id();

        let node = BetaNode::NccPartner {
            parent,
            ncc_node: ncc_node_id,
            ncc_memory: ncc_memory_id,
        };

        self.nodes.insert(node_id, node);

        self.attach_child_to_parent(parent, node_id);

        node_id
    }

    /// Relink a completed NCC node second in its parent's newest-first visit order.
    ///
    /// CLIPS builds a not/and subnetwork before its join from the right, then
    /// links that join just behind its parent's newest successor
    /// (`rulebld.c` `CreateNewJoin`). A newly built subnetwork entry is that
    /// successor, so it sees each parent token before the NCC decides. When the
    /// entry is shared with an older rule, the NCC lands behind whichever
    /// successor was newest instead. Beta-root NCCs are primed like CLIPS's
    /// left-prime joins, newest first, and keep their attachment position.
    ///
    /// A pure double negation (`(exists (and ...))` as lowered, or an
    /// explicit `(not (and (not (and ...))))`) is instead linked just before
    /// the oldest of its own subnetwork's children of the parent, so the
    /// nested NCC and its own entry, both newer children, see a parent token
    /// before the outer NCC decides. Linking second would let the outer NCC
    /// admit a token before the nested NCC produced the result that blocks
    /// it, creating a transient activation CLIPS never makes. The subnetwork
    /// is identified by node ID: `compile_ncc_condition` allocates the NCC
    /// before its subnetwork and the partner last, so its fresh nodes are
    /// exactly the IDs in `ncc + 1..=partner`. A subnetwork whose entry is
    /// shared with an older rule has no child in that range and keeps the
    /// second-in-visit-order position. When the nested NCC's own entry is
    /// shared and visited later, propagation postpones both NCCs behind it
    /// (see `NccEntryWait`). A subnetwork with more conditions after its
    /// nested NCC keeps the second position: CLIPS admits the token there
    /// transiently, and keeps the focus push that admission makes.
    pub fn link_ncc_after_subnetwork(&mut self, ncc_node_id: NodeId) {
        let Some(BetaNode::Ncc {
            parent, partner, ..
        }) = self.nodes.get(&ncc_node_id)
        else {
            return;
        };
        let parent = *parent;
        let subnetwork = ncc_node_id.0 + 1..=partner.0;
        if parent == self.root_id {
            return;
        }
        let pure_double_negation = self.ncc_is_pure_double_negation(ncc_node_id);
        if let Some(
            BetaNode::Join { children, .. }
            | BetaNode::Predicate { children, .. }
            | BetaNode::Negative { children, .. }
            | BetaNode::Ncc { children, .. }
            | BetaNode::Exists { children, .. },
        ) = self.nodes.get_mut(&parent)
        {
            let mut linked: Vec<NodeId> = children
                .iter()
                .copied()
                .filter(|&child| child != ncc_node_id)
                .collect();
            // Children are stored oldest first and visited in reverse, so the
            // slot before the last element is second in visit order.
            let second = linked.len().saturating_sub(1);
            let slot = if pure_double_negation {
                linked
                    .iter()
                    .position(|child| subnetwork.contains(&child.0))
                    .unwrap_or(second)
            } else {
                second
            };
            linked.insert(slot, ncc_node_id);
            *children = linked.into();
        }
    }

    /// The child of an NCC's parent that begins the NCC's subnetwork.
    pub(crate) fn ncc_subnetwork_entry(&self, ncc_node_id: NodeId) -> Option<NodeId> {
        let BetaNode::Ncc {
            parent, partner, ..
        } = self.get_node(ncc_node_id)?
        else {
            return None;
        };
        let mut current = *partner;
        loop {
            let above = self.get_node(current)?.parent_node()?;
            if above == *parent {
                return Some(current);
            }
            current = above;
        }
    }

    /// Whether an NCC is a pure double negation: its subnetwork is a single
    /// nested NCC under the same parent, whose pass-through feeds the outer
    /// partner directly. `(exists (and ...))` lowers to this shape, and an
    /// explicit `(not (and (not (and ...))))` has it too. A subnetwork with
    /// any join, test, negation or further NCC after its nested NCC is not
    /// one.
    pub(crate) fn ncc_is_pure_double_negation(&self, ncc_node_id: NodeId) -> bool {
        let Some(BetaNode::Ncc { partner, .. }) = self.get_node(ncc_node_id) else {
            return false;
        };
        let Some(entry) = self.ncc_subnetwork_entry(ncc_node_id) else {
            return false;
        };
        matches!(self.get_node(entry), Some(BetaNode::Ncc { .. }))
            && self
                .get_node(*partner)
                .and_then(BetaNode::parent_node)
                .is_some_and(|above| above == entry)
    }

    /// Whether an NCC's pass-through tokens are results for an enclosing NCC.
    ///
    /// Every node an NCC's compilation creates, including any nested NCC and
    /// its descendants, is allocated between that NCC and its partner.
    pub(crate) fn ncc_feeds_enclosing_subnetwork(&self, ncc_node_id: NodeId) -> bool {
        let mut pending = vec![ncc_node_id];
        while let Some(node_id) = pending.pop() {
            match self.get_node(node_id) {
                Some(BetaNode::NccPartner { ncc_node, .. }) if ncc_node.0 < ncc_node_id.0 => {
                    return true;
                }
                Some(node) => pending.extend(
                    node.child_nodes()
                        .into_iter()
                        .flat_map(|children| children.iter())
                        .filter(|child| child.0 > ncc_node_id.0),
                ),
                None => {}
            }
        }
        false
    }

    /// How an NCC may wait for its subnetwork entry, or `None` when it never
    /// waits: a top-level NCC that is not a pure double negation.
    fn ncc_entry_wait(&self, ncc_node_id: NodeId, nested: bool) -> Option<NccEntryWait> {
        let entry = self.ncc_subnetwork_entry(ncc_node_id)?;
        (nested || self.ncc_is_pure_double_negation(ncc_node_id))
            .then_some(NccEntryWait { entry, nested })
    }

    /// Record a completed NCC, caching the subnetwork entry it may wait for.
    ///
    /// `nested` says whether the compiler built it inside an enclosing NCC's
    /// subnetwork.
    pub(crate) fn register_ncc_entry_wait(&mut self, ncc_node_id: NodeId, nested: bool) {
        let Some(wait) = self.ncc_entry_wait(ncc_node_id, nested) else {
            return;
        };
        // A missing index is rebuilt from the graph, which includes this NCC.
        if let Some(waits) = &mut self.ncc_entry_waits {
            waits.insert(ncc_node_id, wait);
        }
    }

    /// Rebuild the NCC entry-wait index from the graph if it was dropped.
    pub(crate) fn ensure_ncc_entry_wait_index(&mut self) {
        if self.ncc_entry_waits.is_some() {
            return;
        }
        let waits = self
            .nodes
            .iter()
            .filter(|(_, node)| matches!(node, BetaNode::Ncc { .. }))
            .filter_map(|(&id, _)| {
                let nested = self.ncc_feeds_enclosing_subnetwork(id);
                Some((id, self.ncc_entry_wait(id, nested)?))
            })
            .collect();
        self.ncc_entry_waits = Some(waits);
    }

    /// The subnetwork entry an NCC may wait for; `None` for every other
    /// node, including top-level NCCs whose subnetwork begins with a join.
    #[inline]
    pub(crate) fn ncc_entry_wait_for(&self, node_id: NodeId) -> Option<NccEntryWait> {
        match &self.ncc_entry_waits {
            Some(waits) if waits.is_empty() => None,
            Some(waits) => waits.get(&node_id).copied(),
            None => {
                debug_assert!(false, "NCC entry-wait index must be built before lookup");
                None
            }
        }
    }

    /// Update the partner pointer of an existing NCC node.
    ///
    /// This is used when the NCC node is created before the subnetwork bottom
    /// (and thus partner node) is known.
    pub fn set_ncc_partner(&mut self, ncc_node_id: NodeId, partner_id: NodeId) {
        if let Some(BetaNode::Ncc { partner, .. }) = self.nodes.get_mut(&ncc_node_id) {
            *partner = partner_id;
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

    /// Find newly attached children whose parents predate an installation boundary.
    ///
    /// Initializing only this frontier populates every new descendant through
    /// normal propagation while leaving pre-existing children and terminals
    /// untouched.
    pub(crate) fn installation_frontier(&self, first_new_node: NodeId) -> Vec<(NodeId, NodeId)> {
        // Node IDs are allocated monotonically, so inspect only nodes created by
        // this installation. Reading each new node's parent avoids an O(total
        // network size) scan after every rule in a cold-start rule set. Direct
        // edges also preserve allocation order without a temporary hash map.
        (first_new_node.0..self.next_node_id)
            .filter_map(|raw_node_id| {
                let child_id = NodeId(raw_node_id);
                let child = self.nodes.get(&child_id)?;
                let parent_id = match child {
                    BetaNode::Join { parent, .. }
                    | BetaNode::Predicate { parent, .. }
                    | BetaNode::Terminal { parent, .. }
                    | BetaNode::Negative { parent, .. }
                    | BetaNode::Ncc { parent, .. }
                    | BetaNode::NccPartner { parent, .. }
                    | BetaNode::Exists { parent, .. } => *parent,
                    BetaNode::Root { .. } => return None,
                };
                (parent_id.0 < first_new_node.0).then_some((parent_id, child_id))
            })
            .collect()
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

    /// The facts that the negative and exists memories list for their tokens.
    pub(crate) fn listed_facts(&self) -> usize {
        let blockers = self.neg_memories.iter().map(NegativeMemory::listed_facts);
        let supports = self.exists_memories.iter().map(ExistsMemory::listed_facts);
        blockers.chain(supports).sum()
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
                _ => 0,
            })
            .sum()
    }

    /// Clear all runtime state from beta and negative memories, preserving network structure.
    pub fn clear_all_runtime(&mut self) {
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
        if let Some(parent_node) = self.nodes.get_mut(&parent) {
            match parent_node {
                BetaNode::Root { children, .. }
                | BetaNode::Join { children, .. }
                | BetaNode::Predicate { children, .. }
                | BetaNode::Negative { children, .. }
                | BetaNode::Ncc { children, .. }
                | BetaNode::Exists { children, .. } => {
                    let mut v: Vec<NodeId> = children.to_vec();
                    v.push(child_id);
                    *children = v.into();
                }
                BetaNode::Terminal { .. } | BetaNode::NccPartner { .. } => {
                    // Terminal and NccPartner nodes cannot have children
                }
            }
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
        for memory in &self.memories {
            memory.validate_ncc_parent_ranks()?;
        }
        for node in self.nodes.values() {
            if let BetaNode::Ncc { parent, .. } = node {
                let memory = self
                    .memory_id_for_node(*parent)
                    .and_then(|id| self.get_memory(id))
                    .ok_or("missing NCC parent memory")?;
                crate::snapshot::require!(
                    memory.ncc_parent_ranks.is_some(),
                    "missing NCC parent rank index"
                );
            }
        }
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

        // Check 4: Pattern nodes list exactly the nodes that facts enter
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

        // Check 5: Root node exists and is actually a Root variant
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

        // Check 6: All negative memories are internally consistent
        for neg_mem in &self.neg_memories {
            neg_mem.validate_consistency()?;
        }

        // Check 7: All NCC memories are internally consistent
        for ncc_mem in &self.ncc_memories {
            ncc_mem.validate_consistency()?;
        }

        // Check 8: All exists memories are internally consistent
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
mod tests {
    use super::*;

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
    fn ncc_parent_ranks_backfill_late_attachment_and_track_reused_token_slots() {
        let mut tokens = slotmap::SlotMap::<TokenId, ()>::with_key();
        let old = tokens.insert(());
        let surviving = tokens.insert(());
        let mut beta = BetaNetwork::new(NodeId(100));
        let root_memory = beta.memory_id_for_node(beta.root_id()).unwrap();
        let memory = beta.get_memory_mut(root_memory).unwrap();
        memory.insert(old);
        memory.insert(surviving);
        assert_eq!(memory.ncc_parent_rank(old), None);
        memory.remove(old);
        tokens.remove(old);
        let replacement = tokens.insert(());
        memory.insert(replacement);

        let ncc_memory = beta.allocate_ncc_memory();
        // The compiler patches the partner after constructing its subnetwork.
        beta.create_ncc_node(beta.root_id(), NodeId(0), ncc_memory);
        let memory = beta.get_memory_mut(root_memory).unwrap();
        assert_eq!(memory.ncc_parent_rank(old), None);
        assert_eq!(memory.ncc_parent_rank(surviving), Some(0));
        assert_eq!(memory.ncc_parent_rank(replacement), Some(1));
        memory.insert(replacement);
        memory.enable_ncc_parent_ranks();
        assert_eq!(memory.ncc_parent_rank(replacement), Some(1));

        let newest = tokens.insert(());
        memory.insert_indexed(newest, &BindingSet::new());
        assert_eq!(memory.ncc_parent_rank(newest), Some(2));
        memory.remove_indexed(surviving, &BindingSet::new());
        assert_eq!(memory.ncc_parent_rank(surviving), None);
        memory.validate_ncc_parent_ranks().unwrap();
        memory.clear();
        assert!(memory.ncc_parent_ranks.is_some());
        assert_eq!(memory.ncc_parent_rank(newest), None);
        memory.insert(newest);
        assert_eq!(memory.ncc_parent_rank(newest), Some(0));
        memory.validate_ncc_parent_ranks().unwrap();
    }

    #[test]
    fn exhausted_ncc_parent_rank_counter_rebases_in_memory_order() {
        let mut tokens = slotmap::SlotMap::<TokenId, ()>::with_key();
        let oldest = tokens.insert(());
        let newer = tokens.insert(());
        let newest = tokens.insert(());
        let mut memory = BetaMemory::new(BetaMemoryId(0));
        memory.enable_ncc_parent_ranks();
        memory.insert(oldest);
        memory.insert(newer);
        let ranks = memory.ncc_parent_ranks.as_mut().unwrap();
        ranks.ranks.insert(oldest, u64::MAX - 2);
        ranks.ranks.insert(newer, u64::MAX - 1);
        ranks.next = u64::MAX;
        memory.validate_ncc_parent_ranks().unwrap();
        memory.insert_indexed(newest, &BindingSet::new());
        assert_eq!(memory.ncc_parent_rank(oldest), Some(0));
        assert_eq!(memory.ncc_parent_rank(newer), Some(1));
        assert_eq!(memory.ncc_parent_rank(newest), Some(2));
        memory.validate_ncc_parent_ranks().unwrap();
    }

    #[test]
    fn ncc_parent_rank_metadata_rejects_missing_stale_reordered_and_future_entries() {
        for corruption in 0..5 {
            let mut tokens = slotmap::SlotMap::<TokenId, ()>::with_key();
            let first = tokens.insert(());
            let second = tokens.insert(());
            let absent = tokens.insert(());
            let mut memory = BetaMemory::new(BetaMemoryId(0));
            memory.insert(first);
            memory.insert(second);
            memory.enable_ncc_parent_ranks();
            let ranks = memory.ncc_parent_ranks.as_mut().unwrap();
            match corruption {
                0 => {
                    ranks.ranks.remove(&first);
                }
                1 => {
                    ranks.ranks.remove(&first);
                    ranks.ranks.insert(absent, 0);
                }
                2 => {
                    ranks.ranks.insert(first, 1);
                    ranks.ranks.insert(second, 0);
                }
                3 => {
                    ranks.ranks.insert(second, 0);
                }
                _ => {
                    ranks.next = 1;
                }
            }
            assert!(
                memory.validate_ncc_parent_ranks().is_err(),
                "corruption {corruption}"
            );
        }
    }

    #[test]
    fn ncc_node_requires_its_parent_rank_index() {
        let mut beta = BetaNetwork::new(NodeId(100));
        let ncc_memory = beta.allocate_ncc_memory();
        beta.create_ncc_node(beta.root_id(), NodeId(0), ncc_memory);
        let parent_memory = beta.memory_id_for_node(beta.root_id()).unwrap();
        beta.get_memory_mut(parent_memory).unwrap().ncc_parent_ranks = None;
        assert!(beta
            .validate_consistency()
            .unwrap_err()
            .contains("missing NCC parent rank index"));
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
            beta_var: VarId(0),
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
    fn installation_frontier_contains_only_new_children_of_old_parents() {
        let root = NodeId(100);
        let mut net = BetaNetwork::new(root);
        let (old_join, _) = net.create_join_node(root, AlphaMemoryId(1), Vec::new(), Vec::new());
        net.create_terminal_node(old_join, RuleId(1), Salience::DEFAULT);

        let first_new_node = net.next_node_id();
        let new_terminal = net.create_terminal_node(old_join, RuleId(2), Salience::DEFAULT);
        let (new_join, _) = net.create_join_node(root, AlphaMemoryId(2), Vec::new(), Vec::new());
        net.create_terminal_node(new_join, RuleId(3), Salience::DEFAULT);

        assert_eq!(
            net.installation_frontier(first_new_node),
            vec![(old_join, new_terminal), (root, new_join)]
        );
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

    use crate::binding::{BindingSet, ValueRef};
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

    /// Create a `BindingSet` with a single integer binding at `VarId(var_idx)`.
    fn make_bindings(var_idx: u16, key_val: i64) -> BindingSet {
        let mut bs = BindingSet::new();
        bs.set(VarId(var_idx), ValueRef::new(Value::Integer(key_val)));
        bs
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

            let indexed_var = VarId(0);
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
                                let old_bindings = make_bindings(0, old_key);
                                mem.remove_indexed(tokens[token_idx], &old_bindings);
                                model.remove(token_idx, old_key, 0);
                            }
                        }
                        let bindings = make_bindings(0, key_val);
                        mem.insert_indexed(tokens[token_idx], &bindings);
                        model.insert(token_idx, key_val, 0);
                        token_keys.insert(token_idx, key_val);
                    }
                    IndexedBetaOp::Remove { token_idx } => {
                        if let Some(&stored_key) = token_keys.get(&token_idx) {
                            if model.tokens.contains(&token_idx) {
                                let bindings = make_bindings(0, stored_key);
                                mem.remove_indexed(tokens[token_idx], &bindings);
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

            let indexed_var = VarId(0);
            let mut mem = BetaMemory::new(BetaMemoryId(0));
            mem.request_var_index_empty(indexed_var);

            // Build a map from TokenId -> key_val for brute-force scanning
            let mut tid_to_key: std::collections::HashMap<TokenId, i64> =
                std::collections::HashMap::new();

            // Insert 5 tokens with potentially overlapping keys
            for (i, &kv) in key_vals.iter().enumerate() {
                let bindings = make_bindings(0, kv);
                mem.insert_indexed(tokens[i], &bindings);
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

            let indexed_var = VarId(0);
            let mut mem = BetaMemory::new(BetaMemoryId(0));
            mem.request_var_index_empty(indexed_var);

            for (i, &kv) in key_vals.iter().enumerate() {
                let bindings = make_bindings(0, kv);
                mem.insert_indexed(tokens[i], &bindings);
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
        fn beta_memory_request_var_index_idempotent(var_id in 0..10_u16) {
            let mut mem = BetaMemory::new(BetaMemoryId(0));
            let vid = VarId(var_id);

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
        MakeTerminal { parent_slot: usize, rule_id: u32 },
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
            2 => (0..8_usize, 0..100_u32).prop_map(|(p, r)| NetOp::MakeTerminal { parent_slot: p, rule_id: r }),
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
                    NetOp::MakeTerminal { parent_slot, rule_id } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        let node_id =
                            net.create_terminal_node(parent, RuleId(rule_id), Salience::DEFAULT);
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
                    NetOp::MakeTerminal { parent_slot, rule_id } => {
                        let parent = created_nodes[parent_slot % num_nodes];
                        let node_id =
                            net.create_terminal_node(parent, RuleId(rule_id), Salience::DEFAULT);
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
