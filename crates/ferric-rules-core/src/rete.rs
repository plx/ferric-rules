//! Rete network: integration of alpha, beta, token store, and agenda.
//!
//! The Rete network combines all components of the pattern matcher to efficiently
//! propagate facts through the network and produce rule activations.

#[cfg(test)]
mod activation_order_tests;
#[cfg(test)]
mod fact_address_tests;
mod search;
#[cfg(test)]
mod sequence_prefix_tests;
#[cfg(test)]
mod test_host;
mod walk;
#[cfg(test)]
mod walk_tests;

use smallvec::SmallVec;
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Deref, DerefMut};
use std::sync::Arc;

use crate::tracing_support::ferric_span;

use crate::agenda::{Activation, ActivationId, ActivationSeq, Agenda, RecencyTag};
use crate::alpha::{
    get_slot_value, AlphaEntryType, AlphaMemory, AlphaMemoryId, AlphaNetwork, SlotIndex, Withdrawal,
};
use crate::beta::{
    BetaMemory, BetaMemoryId, BetaNetwork, BetaNode, JoinTest, JoinTestType, RuleId,
};
use crate::binding::{BindingSet, ValueRef, VarId};
use crate::comparison::{ComparisonError, TestOutcome};
use crate::fact::{Fact, FactBase, FactId, Timestamp};
use crate::ordered_set::OrderedSet;
use crate::pattern_network::{ExpressionKey, PatternNodeId, Place};
use crate::pattern_walk::WalkedTest;
use crate::sequence::{SequencePattern, SplitEvent, SplitView};
use crate::strategy::ConflictResolutionStrategy;
use crate::token::{NodeId, Token, TokenId, TokenStore};
use crate::value::{AtomKey, FactAddress, Value};

/// A partial match that has reached a match-time condition: a test CE, or a
/// field constraint that needs the host.
#[derive(Clone, Copy, Debug)]
pub struct PredicateMatch<'t> {
    /// The rule that owns the condition.
    pub rule: RuleId,
    /// Its index among that rule's match-time conditions.
    pub condition_index: u32,
    /// The latest partial match in the network's token store that the condition
    /// can read, or `None` if it reads a single fact alone.
    pub parent_token: Option<TokenId>,
    /// The part of a pattern that a condition on a single fact belongs to. Other
    /// rules can share it; see [`ReteNetwork::rules_with_condition`].
    pub walked: Option<WalkedTest<'t>>,
    /// A copy of the bindings to evaluate with, so the host can stay mutably
    /// borrowed.
    pub token: &'t Token,
}

/// The owner of a network, its facts and its match-time conditions.
///
/// A [`NetworkDrive`] works through the host rather than on a borrowed network
/// because a test CE can read anything the host owns, the network and the facts
/// included, while the drive is still in progress.
pub trait MatchHost {
    /// The network being driven.
    fn network(&self) -> &ReteNetwork;

    /// Working memory as of this operation: it holds a fact being asserted and
    /// no longer holds one being retracted.
    fn facts(&self) -> &FactBase;

    /// The network for mutation, alongside the facts it reads.
    fn split(&mut self) -> (&mut ReteNetwork, &FactBase);

    /// The address of a fact in [`Self::facts`], which a pattern binds with
    /// `?f <-`. It must equal every other address that this host gives the
    /// fact, and no address of another fact, a retracted one included.
    fn fact_address(&self, fact: FactId) -> Option<FactAddress>;

    /// Evaluate a match-time condition for one partial match.
    ///
    /// The drive waits for the answer and continues depth first from it, as
    /// CLIPS does. The host must not change the network or the facts here. It
    /// takes note of an error itself and answers [`TestOutcome::Error`]. The
    /// error concerns all of [`ReteNetwork::rules_with_condition`].
    fn test(&mut self, candidate: PredicateMatch<'_>) -> TestOutcome;

    /// A comparison in a condition of `rules`, which the network evaluates
    /// itself, was an error.
    fn comparison_error(&mut self, error: ComparisonError, rules: &[RuleId]);

    /// Identify the one expression that CLIPS compiles a rule's consecutive
    /// test CEs into, so rules that have the same one can be recognized.
    /// Return `None` for an expression that is not comparable.
    fn test_identity(&self, rule: RuleId, condition_indices: &[u32]) -> Option<ExpressionKey>;

    /// A rule registered with [`ReteNetwork::set_rule_auto_focus`] created an
    /// activation. The notice stands even if the activation is later removed.
    fn auto_focus(&mut self, rule: RuleId);
}

impl<H: MatchHost + ?Sized> MatchHost for &mut H {
    fn network(&self) -> &ReteNetwork {
        (**self).network()
    }

    fn facts(&self) -> &FactBase {
        (**self).facts()
    }

    fn split(&mut self) -> (&mut ReteNetwork, &FactBase) {
        (**self).split()
    }

    fn fact_address(&self, fact: FactId) -> Option<FactAddress> {
        (**self).fact_address(fact)
    }

    fn test(&mut self, candidate: PredicateMatch<'_>) -> TestOutcome {
        (**self).test(candidate)
    }

    fn comparison_error(&mut self, error: ComparisonError, rules: &[RuleId]) {
        (**self).comparison_error(error, rules);
    }

    fn test_identity(&self, rule: RuleId, condition_indices: &[u32]) -> Option<ExpressionKey> {
        (**self).test_identity(rule, condition_indices)
    }

    fn auto_focus(&mut self, rule: RuleId) {
        (**self).auto_focus(rule);
    }
}

/// The matching a newly built rule still needs.
///
/// Building a rule's nodes and matching them against existing facts are
/// separate steps: matching can evaluate test CEs, so it runs through
/// [`NetworkDrive::prime_rule`] once the compiler has let go of the network.
#[must_use = "a rule matches nothing until it is primed"]
#[derive(Debug)]
pub struct RulePriming(Priming);

#[derive(Debug)]
enum Priming {
    /// New children of the beta root, in a network that holds no facts.
    RootChildren(Vec<NodeId>),
    /// Every node from this ID on, in a network that already holds matches.
    Frontier(NodeId, UnmatchedFacts),
}

/// What building a rule leaves to the host about the facts that are there.
#[derive(Debug, Default)]
pub(crate) struct UnmatchedFacts {
    /// New walked patterns, whose memories are still empty.
    pub(crate) walks: Vec<(AlphaEntryType, AlphaMemoryId)>,
    /// Facts for which a constant test of a new pattern is an error.
    pub(crate) errors: Vec<(FactId, NodeId)>,
}

impl RulePriming {
    pub(crate) fn root_children(children: Vec<NodeId>) -> Self {
        Self(Priming::RootChildren(children))
    }

    pub(crate) fn frontier(first_new_node: NodeId, unmatched: UnmatchedFacts) -> Self {
        Self(Priming::Frontier(first_new_node, unmatched))
    }
}

/// The host of a network that has no match-time conditions.
struct Hostless<'a> {
    rete: &'a mut ReteNetwork,
    facts: &'a FactBase,
}

impl MatchHost for Hostless<'_> {
    fn network(&self) -> &ReteNetwork {
        self.rete
    }

    fn facts(&self) -> &FactBase {
        self.facts
    }

    fn split(&mut self) -> (&mut ReteNetwork, &FactBase) {
        (self.rete, self.facts)
    }

    /// Without a host there is one working memory, so one epoch.
    fn fact_address(&self, fact: FactId) -> Option<FactAddress> {
        let timestamp = self.facts.get(fact)?.timestamp;
        Some(FactAddress::new(fact, 0, timestamp, timestamp.get()))
    }

    fn test(&mut self, _candidate: PredicateMatch<'_>) -> TestOutcome {
        TestOutcome::Fail
    }

    fn comparison_error(&mut self, _error: ComparisonError, _rules: &[RuleId]) {}

    fn test_identity(&self, _rule: RuleId, _condition_indices: &[u32]) -> Option<ExpressionKey> {
        None
    }

    fn auto_focus(&mut self, _rule: RuleId) {}
}

/// A removed primary NCC result awaiting chronological migration or unblocking.
#[derive(Clone, Copy)]
pub(crate) struct NccResultRetraction {
    pub(crate) order: u64,
    memory: crate::ncc::NccMemoryId,
    node: NodeId,
    parent: TokenId,
    result: TokenId,
}

#[derive(Clone, Copy)]
struct PendingNccResult {
    partner: NodeId,
    result: TokenId,
    ncc: NodeId,
    parent: TokenId,
}

#[derive(Default)]
struct PendingNccParent {
    results: usize,
    deferred_left: bool,
}

#[derive(Default)]
pub(crate) struct NccResultBatch {
    results: Vec<PendingNccResult>,
    parents: rustc_hash::FxHashMap<(NodeId, TokenId), PendingNccParent>,
    reserved_orders: rustc_hash::FxHashMap<(NodeId, TokenId), u64>,
    /// Reservations of enclosing drains, set aside while a nested drain runs.
    /// They stay live, so counter rebasing must renumber them too.
    suspended_reserved: Vec<rustc_hash::FxHashMap<(NodeId, TokenId), u64>>,
}

/// Capture lengths, which identify one of several matches of a fact.
type SplitLengths = SmallVec<[usize; 2]>;

/// How many matches of a fact with one partial match the network holds at a time
/// before it lets them enter the join network. A pattern with several captures
/// can have more matches than would fit in memory.
const SPLIT_BATCH: usize = 64;

/// The fact being asserted. It is in all its alpha memories from the start, but
/// a pattern that has not matched it yet must not see it: CLIPS adds a match to
/// a pattern's memory just before it enters the pattern's joins.
struct Arriving {
    fact: FactId,
    /// The latest match of the fact. Any later one is still to come.
    place: Place,
    /// Patterns whose turn is still to come, the next one last.
    turns: SmallVec<[Turn; 4]>,
    /// Matches still to come for patterns that match the fact in several ways.
    /// Those with one partial match come in the order in which the split search
    /// finds them, so it is enough to have the next few here.
    splits: BinaryHeap<SplitMatch>,
    /// Orders partial matches by age for `splits`.
    arrivals: i64,
}

/// What a pattern with constant tests does with the arriving fact.
struct Turn {
    place: Place,
    pattern: PatternNodeId,
    /// The test that is an error. Without one, the fact matches.
    error: Option<NodeId>,
}

/// A coming match of the arriving fact with a partial match on the left of a
/// node. The greatest one enters the join network first.
struct SplitMatch {
    place: Place,
    node: NodeId,
    /// Greater for a newer partial match.
    arrival: i64,
    parent: TokenId,
    /// What a join adds to the partial match. A negative or exists node only
    /// needs to know that there is a match, so it gets its first one alone.
    extension: Option<(BindingSet, SplitLengths)>,
    /// How many further matches with the same partial match to queue when this
    /// one enters. Zero if there are no more or they are queued already.
    next_batch: usize,
}

impl SplitMatch {
    fn rank(&self) -> (Reverse<&Place>, u32, i64) {
        (Reverse(&self.place), self.node.0, self.arrival)
    }
}

impl PartialEq for SplitMatch {
    fn eq(&self, other: &Self) -> bool {
        self.rank() == other.rank()
    }
}

impl Eq for SplitMatch {}

impl PartialOrd for SplitMatch {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SplitMatch {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank().cmp(&other.rank())
    }
}

/// What a retraction releases. The place is that of the match which held it.
enum Transition {
    Negative(NodeId, TokenId),
    Ncc(NccResultRetraction),
    Exists(NodeId, TokenId),
}

/// Transitions run from the last match of the fact to its first, and those of
/// one match by kind and then from the newest block to the oldest.
type TransitionKey = (Reverse<Place>, u8, Reverse<u64>);

/// The two lists of first joins that CLIPS primes on reset, in that order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PrimeList {
    /// Joins with nothing on their right: an empty LHS or leading test CEs.
    Right,
    /// Leading negations.
    Left,
}

/// What rules have in common when CLIPS lets them share a primed first join.
#[derive(PartialEq, Eq, Hash)]
struct FirstJoin<'a> {
    /// The leading negation, empty for a join with nothing on its right.
    negation: SmallVec<[NegatedCondition<'a>; 1]>,
    /// The test CEs that start the LHS or follow the negation, if there are any.
    tests: Option<ExpressionKey>,
}

/// A part of a leading negation. Parts are compared by structure because each
/// rule has negative and NCC nodes of its own.
#[derive(PartialEq, Eq, Hash)]
enum NegatedCondition<'a> {
    Pattern {
        node_kind: std::mem::Discriminant<BetaNode>,
        pattern: PatternNodeId,
        alpha_memory: AlphaMemoryId,
        tests: &'a [JoinTest],
        bindings: &'a [(SlotIndex, VarId)],
        /// What the tests and bindings select fields from.
        sequence: Option<&'a SequencePattern>,
        /// What the host evaluates for each match.
        evaluated: Option<ExpressionKey>,
    },
    /// The conditions up to the matching start form a negated conjunction.
    NccEnd,
    NccStart,
}

/// The child of a node that has exactly one.
fn only_child(children: &[NodeId]) -> Option<NodeId> {
    match children {
        [child] => Some(*child),
        _ => None,
    }
}

/// Structural and runtime cardinalities used to verify atomic Rete changes.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReteCardinality {
    pub alpha_nodes: usize,
    pub alpha_memories: usize,
    pub beta_nodes: usize,
    pub beta_memories: usize,
    pub negative_memories: usize,
    pub ncc_memories: usize,
    pub exists_memories: usize,
    pub tokens: usize,
    pub activations: usize,
    pub disabled_rules: usize,
}

/// The complete Rete network.
///
/// Combines alpha network (fact discrimination), beta network (joins),
/// token store (partial matches), and agenda (activations).
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReteNetwork {
    pub alpha: AlphaNetwork,
    pub beta: BetaNetwork,
    pub token_store: TokenStore,
    pub agenda: Agenda,
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::std_hash_set"))]
    pub(crate) disabled_rules: std::collections::HashSet<crate::beta::RuleId>,
    #[cfg_attr(feature = "serde", serde(skip, default))]
    pub(crate) auto_focus_rules: rustc_hash::FxHashSet<RuleId>,
    #[cfg_attr(feature = "serde", serde(skip, default))]
    pub(crate) pending_ncc_results: Option<NccResultBatch>,
    pub(crate) next_block_order: u64,
    /// The beta root's children that can match without a fact and that a reset
    /// has yet to visit, in its order. Empty except between
    /// [`NetworkDrive::clear_matches`] and [`NetworkDrive::prime_cleared`], or
    /// after a reset that stopped there.
    pub(crate) unprimed: OrderedSet<NodeId>,
    /// See [`Self::set_partial_match_limit`].
    #[cfg_attr(feature = "serde", serde(skip, default))]
    partial_match_limit: Option<NonZeroUsize>,
    /// See [`Self::partial_match_limit_exceeded`].
    #[cfg_attr(feature = "serde", serde(skip, default))]
    partial_match_limit_exceeded: bool,
    /// How many facts the negative and exists memories list for their partial
    /// matches, and how many splits the alpha memories keep. Only counted while
    /// there is a limit.
    #[cfg_attr(feature = "serde", serde(skip, default))]
    listed_facts: usize,
}

impl ReteNetwork {
    /// Create a new, empty Rete network with the default (Depth) strategy.
    #[must_use]
    pub fn new() -> Self {
        Self::with_strategy(ConflictResolutionStrategy::default())
    }

    /// Create a new, empty Rete network with the given conflict resolution strategy.
    #[must_use]
    pub fn with_strategy(strategy: ConflictResolutionStrategy) -> Self {
        let alpha = AlphaNetwork::new();

        // Allocate a node ID for the beta root
        // Use a high offset to avoid conflicts with alpha node IDs
        let beta_root_id = NodeId(100_000);

        let beta = BetaNetwork::new(beta_root_id);
        let token_store = TokenStore::new();
        let agenda = Agenda::with_strategy(strategy);

        let mut rete = Self {
            alpha,
            beta,
            token_store,
            agenda,
            disabled_rules: std::collections::HashSet::new(),
            auto_focus_rules: rustc_hash::FxHashSet::default(),
            pending_ncc_results: None,
            next_block_order: 0,
            unprimed: OrderedSet::default(),
            partial_match_limit: None,
            partial_match_limit_exceeded: false,
            listed_facts: 0,
        };
        rete.seed_root_token();
        rete
    }

    /// Bound the partial matches that the network holds at a time: its tokens,
    /// without the one that stands for the empty LHS prefix, and activations.
    /// A negative or exists node lists facts that match a token, and a pattern
    /// with a call keeps every split of a fact that it accepts. Both can take as
    /// much memory as a join would, so each of those counts as well.
    /// `None` lifts the bound.
    ///
    /// An operation that would exceed the limit does not say so. Ask
    /// [`Self::partial_match_limit_exceeded`] after each one.
    ///
    /// The limit is transient: hosts must set it again after deserializing a
    /// core network.
    pub fn set_partial_match_limit(&mut self, limit: Option<NonZeroUsize>) {
        self.partial_match_limit = limit;
        self.listed_facts = match limit {
            Some(_) => self.beta.listed_facts() + self.alpha.kept_splits(),
            None => 0,
        };
    }

    /// Whether an operation needed more partial matches than the limit allows.
    ///
    /// The network then dropped all of them, activations included, and it
    /// matches nothing until its working memory is cleared.
    #[must_use]
    pub fn partial_match_limit_exceeded(&self) -> bool {
        self.partial_match_limit_exceeded
    }

    /// What counts towards the limit: tokens, activations and, while there is a
    /// limit, the facts that negative and exists nodes list for a token and the
    /// splits that patterns keep.
    #[must_use]
    pub fn partial_matches(&self) -> usize {
        // The token of the empty LHS prefix is always there.
        (self.token_store.len() + self.agenda.len() + self.listed_facts).saturating_sub(1)
    }

    /// Whether there is room for one more token or activation.
    #[inline]
    fn admits_partial_match(&mut self) -> bool {
        self.partial_match_limit.is_none() || self.admits_under_limit(1)
    }

    /// Whether a negative or exists node may list `count` facts for a token, of
    /// which it lists `known` already: those that reached a node before it was
    /// primed. If so, the new ones count from now on.
    #[inline]
    fn admits_listed_facts(
        &mut self,
        count: usize,
        known: impl FnOnce(&BetaNetwork) -> Option<usize>,
    ) -> bool {
        if self.partial_match_limit.is_none() {
            return true;
        }
        let added = count.saturating_sub(known(&self.beta).unwrap_or(0));
        let admitted = self.admits_under_limit(added);
        if admitted {
            self.listed_facts += added;
        }
        admitted
    }

    fn admits_under_limit(&mut self, count: usize) -> bool {
        let room = self
            .partial_match_limit
            .map_or(usize::MAX, NonZeroUsize::get)
            .saturating_sub(self.partial_matches());
        let admitted = !self.partial_match_limit_exceeded && count <= room;
        if !admitted {
            self.drop_partial_matches();
        }
        admitted
    }

    /// Stop counting facts that a negative or exists node no longer lists.
    #[inline]
    fn release_listed_facts(&mut self, count: usize) {
        if self.partial_match_limit.is_some() {
            self.listed_facts = self.listed_facts.saturating_sub(count);
        }
    }

    /// Give up matching and free the tokens. Whatever is still propagating
    /// finds them gone and ends.
    #[cold]
    fn drop_partial_matches(&mut self) {
        if self.partial_match_limit_exceeded {
            return;
        }
        self.partial_match_limit_exceeded = true;
        self.token_store = TokenStore::new();
        self.beta.clear_all_runtime();
        self.alpha.drop_splits();
        self.agenda.renew();
        self.listed_facts = 0;
        self.next_block_order = 0;
    }

    /// Allocate a primary-blocker sequence without wrapping restored state.
    pub(crate) fn allocate_block_order(&mut self) -> u64 {
        if self.next_block_order == u64::MAX {
            let mut orders: Vec<_> = self
                .beta
                .neg_memories
                .iter_mut()
                .flat_map(crate::negative::NegativeMemory::block_orders_mut)
                .chain(
                    self.beta
                        .ncc_memories
                        .iter_mut()
                        .flat_map(crate::ncc::NccMemory::block_orders_mut),
                )
                .chain(
                    self.beta
                        .exists_memories
                        .iter_mut()
                        .flat_map(crate::exists::ExistsMemory::support_orders_mut),
                )
                .chain(self.pending_ncc_results.iter_mut().flat_map(|batch| {
                    batch.reserved_orders.values_mut().chain(
                        batch
                            .suspended_reserved
                            .iter_mut()
                            .flat_map(|reserved| reserved.values_mut()),
                    )
                }))
                .collect();
            orders.sort_unstable_by_key(|order| **order);
            for (index, order) in orders.iter_mut().enumerate() {
                **order = u64::try_from(index).expect("live blockers fit sequence space");
            }
            self.next_block_order =
                u64::try_from(orders.len()).expect("live blockers fit sequence space");
        }
        let order = self.next_block_order;
        self.next_block_order = order
            .checked_add(1)
            .expect("live blockers fit sequence space");
        order
    }

    pub(crate) fn validate_block_orders(&self) -> Result<(), String> {
        let mut seen = rustc_hash::FxHashSet::default();
        for &order in self
            .beta
            .neg_memories
            .iter()
            .flat_map(crate::negative::NegativeMemory::block_orders)
            .chain(
                self.beta
                    .ncc_memories
                    .iter()
                    .flat_map(crate::ncc::NccMemory::block_orders),
            )
            .chain(
                self.beta
                    .exists_memories
                    .iter()
                    .flat_map(crate::exists::ExistsMemory::support_orders),
            )
        {
            crate::snapshot::require!(
                order < self.next_block_order,
                "block chronology exceeds allocation counter"
            );
            crate::snapshot::require!(seen.insert(order), "duplicate block chronology");
        }
        Ok(())
    }

    /// Capture all network cardinalities affected by rule installation.
    #[must_use]
    pub fn cardinality(&self) -> ReteCardinality {
        let (alpha_nodes, alpha_memories) = self.alpha.structural_counts();
        let (beta_nodes, beta_memories, negative_memories, ncc_memories, exists_memories) =
            self.beta.structural_counts();
        ReteCardinality {
            alpha_nodes,
            alpha_memories,
            beta_nodes,
            beta_memories,
            negative_memories,
            ncc_memories,
            exists_memories,
            tokens: self.token_store.len(),
            activations: self.agenda.len(),
            disabled_rules: self.disabled_rules.len(),
        }
    }

    /// Order frontier edges so an NCC decides after the parts of its
    /// subnetwork that stand for already-populated CLIPS joins. A subnetwork's
    /// node IDs follow its NCC's and end at its partner. A frontier edge into
    /// a predicate or partner there extends an existing (shared) subnetwork
    /// node: CLIPS attaches a test to the preceding join, so its results exist
    /// before the NCC is primed and CLIPS never passes the NCC through. Other
    /// subnetwork edges keep their position after the NCC, as CLIPS primes the
    /// NCC's left input before computing a fresh right subnetwork.
    ///
    /// A pure double negation over a positive conjunction (`(exists (and
    /// ...))` without a negation inside) is instead primed after every
    /// frontier edge of its subnetwork, so the nested NCC and its conjunction
    /// have produced the result that blocks it before it admits a token.
    /// CLIPS makes no transient activation (or focus push) for that shape at
    /// installation. A conjunction holding a negation keeps the order above:
    /// CLIPS pushes there for some shapes and not others (tracked in #480).
    fn ncc_shared_results_first(&self, first_new_node: NodeId) -> Vec<(NodeId, NodeId)> {
        let edges = self.beta.installation_frontier(first_new_node);
        let mut emitted = vec![false; edges.len()];
        let mut ordered = Vec::with_capacity(edges.len());
        for (index, &edge) in edges.iter().enumerate() {
            if emitted[index] {
                continue;
            }
            if let Some(BetaNode::Ncc { partner, .. }) = self.beta.get_node(edge.1) {
                let subnetwork = edge.1 .0 + 1..=partner.0;
                for (later, &candidate) in edges.iter().enumerate().skip(index + 1) {
                    if !emitted[later]
                        && subnetwork.contains(&candidate.1 .0)
                        && matches!(
                            self.beta.get_node(candidate.1),
                            Some(BetaNode::Predicate { .. } | BetaNode::NccPartner { .. })
                        )
                    {
                        emitted[later] = true;
                        ordered.push(candidate);
                    }
                }
            }
            emitted[index] = true;
            ordered.push(edge);
        }
        self.prime_positive_double_negations_last(&mut ordered);
        ordered
    }

    /// Move each pure positive double-negation NCC edge behind the last
    /// frontier edge inside its subnetwork (see `ncc_shared_results_first`).
    fn prime_positive_double_negations_last(&self, edges: &mut Vec<(NodeId, NodeId)>) {
        let deferred: SmallVec<[NodeId; 2]> = edges
            .iter()
            .map(|&(_, child)| child)
            .filter(|&child| self.is_positive_double_negation(child))
            .collect();
        for ncc in deferred {
            let Some(BetaNode::Ncc { partner, .. }) = self.beta.get_node(ncc) else {
                continue;
            };
            let subnetwork = ncc.0 + 1..=partner.0;
            let Some(from) = edges.iter().position(|&(_, child)| child == ncc) else {
                continue;
            };
            let Some(last) = edges
                .iter()
                .rposition(|&(_, child)| subnetwork.contains(&child.0))
            else {
                continue;
            };
            if last > from {
                let edge = edges.remove(from);
                edges.insert(last, edge);
            }
        }
    }

    /// Whether an NCC is a pure double negation whose nested NCC's
    /// subnetwork holds no negation: no negative, exists or further NCC
    /// node between the nested NCC's parent and its partner.
    fn is_positive_double_negation(&self, ncc: NodeId) -> bool {
        if !self.beta.ncc_is_pure_double_negation(ncc) {
            return false;
        }
        let Some(inner) = self.beta.ncc_subnetwork_entry(ncc) else {
            return false;
        };
        let Some(BetaNode::Ncc {
            parent, partner, ..
        }) = self.beta.get_node(inner)
        else {
            return false;
        };
        let mut current = self.beta.get_node(*partner).and_then(BetaNode::parent_node);
        while let Some(node_id) = current {
            if node_id == *parent {
                return true;
            }
            let Some(node) = self.beta.get_node(node_id) else {
                return false;
            };
            if matches!(
                node,
                BetaNode::Negative { .. } | BetaNode::Exists { .. } | BetaNode::Ncc { .. }
            ) {
                return false;
            }
            current = node.parent_node();
        }
        false
    }

    /// Ensure the root beta memory contains its single empty-prefix token.
    fn seed_root_token(&mut self) -> TokenId {
        let root_id = self.beta.root_id();
        let root_memory_id = self
            .beta
            .memory_id_for_node(root_id)
            .expect("beta root must own a memory");

        if let Some(token_id) = self
            .beta
            .get_memory(root_memory_id)
            .and_then(|memory| memory.iter().next())
        {
            debug_assert_eq!(
                self.beta
                    .get_memory(root_memory_id)
                    .map_or(0, BetaMemory::len),
                1,
                "beta root memory must contain exactly one token"
            );
            return token_id;
        }

        let root_token = Token {
            fact: None,
            bindings: BindingSet::new(),
            parent: None,
            owner_node: root_id,
        };
        let token_id = self.token_store.insert(root_token);
        self.beta
            .get_memory_mut(root_memory_id)
            .expect("beta root memory must exist")
            .insert(token_id);
        token_id
    }

    /// Disable a compiled rule at runtime.
    ///
    /// Disabling a rule removes its activations and prevents new activations
    /// from being created for future token propagations.
    pub fn disable_rule(&mut self, rule_id: crate::beta::RuleId) {
        self.disabled_rules.insert(rule_id);
        let _ = self.agenda.remove_activations_for_rule(rule_id);
    }

    /// Reclaim rule-exclusive state without replaying facts into live siblings.
    /// The compiler must remap its caches using the returned alpha memory map.
    pub(crate) fn remove_rules(&mut self, rules: &[RuleId]) -> Vec<Option<AlphaMemoryId>> {
        use rustc_hash::FxHashSet as HashSet;
        let removed: HashSet<_> = rules.iter().copied().collect();
        let retained = self.beta.retained_nodes(&removed);
        let dead_tokens: HashSet<_> = self
            .beta
            .iter_nodes()
            .filter(|(id, _)| !retained.contains(id))
            .filter_map(|(id, _)| self.beta.memory_id_for_node(id))
            .filter_map(|memory| self.beta.get_memory(memory))
            .flat_map(BetaMemory::iter)
            .collect();
        // No live node descends from a removed node: retained ancestors include
        // every NCC partner path. Removed token cascades therefore cannot alter
        // a surviving rule's support or agenda entry.
        for root in self.token_store.retraction_roots(&dead_tokens) {
            for (token, _) in self.token_store.remove_cascade(root) {
                self.agenda.remove_activations_for_token(token);
            }
        }
        for rule in rules {
            self.agenda.remove_activations_for_rule(*rule);
            self.disabled_rules.remove(rule);
            self.auto_focus_rules.remove(rule);
        }
        let stale: SmallVec<[NodeId; 4]> = self
            .unprimed
            .iter()
            .filter(|node| !retained.contains(node))
            .copied()
            .collect();
        for node in &stale {
            self.unprimed.remove(node);
        }
        if self.partial_match_limit.is_some() {
            let dropped = self.beta.listed_facts_outside(&retained);
            self.release_listed_facts(dropped);
        }
        let alpha_memories = self.beta.retain_nodes(&retained);
        if self.partial_match_limit.is_some() {
            let kept = self.alpha.kept_splits();
            let mapping = self.alpha.retain_memories(&alpha_memories, &removed);
            self.release_listed_facts(kept - self.alpha.kept_splits());
            self.beta.remap_alpha_memories(&mapping);
            return mapping;
        }
        let mapping = self.alpha.retain_memories(&alpha_memories, &removed);
        self.beta.remap_alpha_memories(&mapping);
        mapping
    }

    /// The rules that a condition decides about: its owner, or all that share its
    /// evaluation.
    #[must_use]
    pub fn rules_with_condition(&self, condition: &PredicateMatch<'_>) -> Vec<RuleId> {
        match condition.walked {
            Some(WalkedTest(part)) => self.beta.rules_with(&part.patterns()),
            None => vec![condition.rule],
        }
    }

    /// Return whether a rule's retained network nodes have been disabled.
    #[must_use]
    #[doc(hidden)]
    pub fn is_rule_disabled(&self, rule_id: crate::beta::RuleId) -> bool {
        self.disabled_rules.contains(&rule_id)
    }

    /// Register whether future activations of a rule request auto-focus.
    ///
    /// Register before installing the rule. Changing this flag never creates
    /// notices for existing activations. Each new activation of a registered
    /// rule calls [`MatchHost::auto_focus`] as soon as it is created.
    /// Registrations are transient: hosts must re-register flagged rules after
    /// deserializing a core network, before performing further network work.
    pub fn set_rule_auto_focus(&mut self, rule: RuleId, enabled: bool) {
        if enabled {
            self.auto_focus_rules.insert(rule);
        } else {
            self.auto_focus_rules.remove(&rule);
        }
    }

    /// Return whether future activations of a rule request auto-focus.
    #[must_use]
    pub fn rule_auto_focus(&self, rule: RuleId) -> bool {
        self.auto_focus_rules.contains(&rule)
    }

    /// Add a token to the store and to its owner's (indexed) beta memory.
    /// Returns `None` if it exceeds the limit on partial matches.
    fn store_token(
        &mut self,
        memory: BetaMemoryId,
        token: Token,
        lengths: Option<SmallVec<[usize; 2]>>,
    ) -> Option<TokenId> {
        if !self.admits_partial_match() {
            return None;
        }
        let token_id = if let Some(lengths) = lengths {
            self.token_store.insert_sequence_match(token, lengths)
        } else {
            self.token_store.insert(token)
        };
        if let Some(memory) = self.beta.get_memory_mut(memory) {
            let bindings = &self
                .token_store
                .get(token_id)
                .expect("stored token must exist")
                .bindings;
            memory.insert_indexed(token_id, bindings);
        }
        Some(token_id)
    }

    /// Store the factless token with which a filtering node (test, negative,
    /// NCC or exists) passes a parent match on.
    fn store_passthrough(
        &mut self,
        node: NodeId,
        memory: BetaMemoryId,
        parent: TokenId,
        bindings: BindingSet,
    ) -> Option<TokenId> {
        self.store_token(
            memory,
            Token {
                fact: None,
                bindings,
                parent: Some(parent),
                owner_node: node,
            },
            None,
        )
    }

    /// The partial matches on the left of a pattern node that `fact` may match,
    /// newest first. Uses the same indexed lookup as left activation, including
    /// the fallback for non-indexable keys.
    fn right_parent_candidates(&self, node: NodeId, fact: &Fact) -> SmallVec<[TokenId; 8]> {
        let Some(
            BetaNode::Join {
                parent,
                tests,
                sequence,
                ..
            }
            | BetaNode::Negative {
                parent,
                tests,
                sequence,
                ..
            }
            | BetaNode::Exists {
                parent,
                tests,
                sequence,
                ..
            },
        ) = self.beta.get_node(node)
        else {
            return SmallVec::new();
        };
        self.find_memory_for_node(*parent)
            .and_then(|memory| self.beta.get_memory(memory))
            .map(|memory| {
                collect_candidate_parent_tokens(
                    memory,
                    indexable_tests(tests, sequence.as_deref()),
                    fact,
                )
            })
            .unwrap_or_default()
    }

    /// Whether a node searches an alpha memory for one match at a time.
    fn is_searched(&self, memory: AlphaMemoryId) -> bool {
        let patterns = &self.beta.patterns;
        let mut nodes = patterns
            .nodes_for_memory(memory)
            .iter()
            .flat_map(|&pattern| &patterns.node(pattern).subscribers);
        nodes.any(|&node| {
            let node = self.beta.get_node(node);
            node.is_some_and(|node| node.search().is_some())
        })
    }

    /// The turns of the patterns that constant tests are errors for.
    fn erring_turns(&self, tests: &[NodeId], fact: &Fact) -> SmallVec<[Turn; 4]> {
        tests
            .iter()
            .filter_map(|&test| {
                let memory = self.alpha.erring_memory(test, fact)?;
                let pattern = *self.beta.patterns.nodes_for_memory(memory).first()?;
                Some(Turn {
                    place: self.match_place(pattern, None, &[]),
                    pattern,
                    error: Some(test),
                })
            })
            .collect()
    }

    /// The pattern nodes whose memories hold a fact in `memories`.
    fn pattern_nodes(&self, memories: &[AlphaMemoryId]) -> SmallVec<[PatternNodeId; 4]> {
        let patterns = &self.beta.patterns;
        let mut nodes: SmallVec<[_; 4]> = memories
            .iter()
            .flat_map(|&memory| patterns.nodes_for_memory(memory))
            .copied()
            .collect();
        // Only a node that reads several memories can occur more than once.
        if nodes
            .iter()
            .any(|&node| patterns.node(node).memories.len() > 1)
        {
            nodes.sort_unstable();
            nodes.dedup();
        }
        nodes
    }

    /// Where a match of `fact` through a pattern node comes among all matches
    /// of the fact.
    fn match_place(
        &self,
        pattern: PatternNodeId,
        sequence: Option<&SequencePattern>,
        lengths: &[usize],
    ) -> Place {
        self.beta
            .patterns
            .node(pattern)
            .place(sequence, lengths)
            .collect()
    }

    /// Find the beta memory associated with a node.
    ///
    /// Returns the node's own beta memory, including the root memory.
    fn find_memory_for_node(&self, node_id: NodeId) -> Option<BetaMemoryId> {
        self.beta.memory_id_for_node(node_id)
    }

    /// Preserve the outer CE basis without changing positive-only fact binding indices.
    pub(crate) fn activation_recency(
        &self,
        mut token_id: TokenId,
        facts: &FactBase,
    ) -> Option<SmallVec<[RecencyTag; 4]>> {
        let mut recency = SmallVec::new();
        loop {
            let token = self.token_store.get(token_id)?;
            match self.beta.get_node(token.owner_node)? {
                BetaNode::Join { .. } => {
                    let timestamp = facts.get(token.fact?)?.timestamp;
                    recency.push(RecencyTag::from_timestamp(timestamp)?);
                }
                BetaNode::Negative { .. } | BetaNode::Ncc { .. } | BetaNode::Exists { .. } => {
                    recency.push(RecencyTag::ABSENT);
                }
                BetaNode::Predicate { own_join, .. } => {
                    if *own_join {
                        recency.push(RecencyTag::ABSENT);
                    }
                }
                BetaNode::Root { .. } => {
                    if recency.is_empty() {
                        recency.push(RecencyTag::ABSENT);
                    }
                }
                BetaNode::Terminal { .. } | BetaNode::NccPartner { .. } => return None,
            }
            let Some(parent) = token.parent else { break };
            token_id = parent;
        }
        recency.reverse();
        Some(recency)
    }

    /// Verify cross-structure consistency for the full rete network.
    /// Available in all profiles so dependent crates can run release tests.
    pub fn debug_assert_consistency(&self) {
        self.validate_consistency()
            .expect("RETE consistency violation");
    }

    /// Assert a fact into a network that has no host.
    ///
    /// Without a [`MatchHost`] no test CE passes and auto-focus is not
    /// reported. Networks that need either use [`NetworkDrive::assert_fact`].
    /// `fact` is the fact that `fact_base` holds under `fact_id`.
    ///
    /// Returns the list of activation IDs created.
    pub fn assert_fact(
        &mut self,
        fact_id: FactId,
        fact: &Fact,
        fact_base: &FactBase,
    ) -> Vec<ActivationId> {
        debug_assert!(
            fact_base
                .get(fact_id)
                .is_some_and(|entry| entry.fact.structural_eq(fact)),
            "an asserted fact must be in the fact base"
        );
        self.hostless(fact_base).assert_fact(fact_id)
    }

    /// Retract a fact from a network that has no host (see
    /// [`Self::assert_fact`]).
    ///
    /// Returns the list of activations that were removed.
    pub fn retract_fact(
        &mut self,
        fact_id: FactId,
        fact: &Fact,
        fact_base: &FactBase,
    ) -> Vec<Activation> {
        self.hostless(fact_base).retract_fact(fact_id, fact)
    }

    /// Clear the working memory of a network that has no host (see
    /// [`Self::assert_fact`]).
    pub fn clear_working_memory(&mut self) {
        self.hostless(&FactBase::new()).clear_working_memory();
    }

    pub(crate) fn hostless<'a>(
        &'a mut self,
        facts: &'a FactBase,
    ) -> NetworkDrive<impl MatchHost + 'a> {
        NetworkDrive::new(Hostless { rete: self, facts })
    }

    /// Fallible consistency checks, also available to release-built consumers.
    #[doc(hidden)]
    pub fn validate_consistency(&self) -> Result<(), String> {
        // --- Substructure checks ---
        self.token_store.validate_consistency()?;
        self.alpha.validate_consistency()?;
        self.beta.validate_consistency()?;
        self.agenda.validate_consistency()?;

        // Cross-check: every token referenced by beta memories exists in TokenStore.
        for memory_id in self.beta.memory_ids() {
            if let Some(memory) = self.beta.get_memory(memory_id) {
                for token_id in memory.iter() {
                    crate::snapshot::require!(
                        self.token_store.get(token_id).is_some(),
                        "beta memory {memory_id:?} references non-existent token {token_id:?}"
                    );
                }
            }
        }

        crate::snapshot::require!(
            self.partial_match_limit.is_none()
                || self.listed_facts == self.beta.listed_facts() + self.alpha.kept_splits(),
            "miscounted the facts at negative and exists nodes, or the splits"
        );
        if self.partial_match_limit_exceeded {
            crate::snapshot::require!(
                self.token_store.is_empty() && self.agenda.is_empty(),
                "a network over its limit holds partial matches"
            );
            return Ok(());
        }

        // The root memory is the canonical empty LHS prefix and must contain
        // exactly one factless, parentless token.
        let root_id = self.beta.root_id();
        let root_memory = self
            .beta
            .memory_id_for_node(root_id)
            .and_then(|memory_id| self.beta.get_memory(memory_id))
            .ok_or("beta root memory must exist")?;
        crate::snapshot::require_eq!(
            root_memory.len(),
            1,
            "beta root memory must contain exactly one token"
        );
        let root_token = self
            .token_store
            .get(
                root_memory
                    .iter()
                    .next()
                    .ok_or("beta root token must exist")?,
            )
            .ok_or("beta root token must be present in the token store")?;
        crate::snapshot::require_eq!(root_token.owner_node, root_id);
        crate::snapshot::require!(root_token.fact.is_none());
        crate::snapshot::require!(root_token.parent.is_none());
        crate::snapshot::require_eq!(root_token.bindings.bound_count(), 0);

        for &node in &self.unprimed {
            crate::snapshot::require!(
                matches!(
                    self.beta.get_node(node),
                    Some(
                        BetaNode::Terminal { parent, .. }
                            | BetaNode::Predicate { parent, .. }
                            | BetaNode::Negative { parent, .. }
                            | BetaNode::Ncc { parent, .. }
                    ) if *parent == self.beta.root_id()
                ),
                "unprimed node cannot match without a fact"
            );
        }

        // Cross-check: every token referenced by an agenda activation exists.
        for activation in self.agenda.iter_activations() {
            crate::snapshot::require!(
                self.token_store.get(activation.token).is_some(),
                "activation for rule {:?} references non-existent token {:?}",
                activation.rule,
                activation.token
            );
        }

        Ok(())
    }
}

/// One operation on a host's network, propagated depth first.
///
/// Dereferences to the host's network, so propagation reads like the network's
/// own methods. Nothing borrowed from the network or the facts can be held
/// across a propagation step, because that step may call [`MatchHost::test`].
pub struct NetworkDrive<H: MatchHost> {
    host: H,
    new_activations: Vec<ActivationId>,
    arriving: Option<Arriving>,
    /// What the memories of the fact being retracted knew about it.
    withdrawing: SmallVec<[Withdrawal; 4]>,
    /// Whether the leading conditions of a reset are being matched.
    priming: bool,
}

impl<H: MatchHost> Deref for NetworkDrive<H> {
    type Target = ReteNetwork;

    fn deref(&self) -> &ReteNetwork {
        self.host.network()
    }
}

impl<H: MatchHost> DerefMut for NetworkDrive<H> {
    fn deref_mut(&mut self) -> &mut ReteNetwork {
        self.host.split().0
    }
}

impl<H: MatchHost> NetworkDrive<H> {
    #[must_use]
    pub fn new(host: H) -> Self {
        Self {
            host,
            new_activations: Vec::new(),
            arriving: None,
            withdrawing: SmallVec::new(),
            priming: false,
        }
    }

    /// Propagate a fact that the host has just added to its facts.
    ///
    /// The fact's matches enter the join network one at a time, in the order in
    /// which CLIPS finds them: pattern by pattern as the
    /// [pattern network](crate::pattern_network) says, and at each pattern the
    /// newest join first. A partial match that reaches a pattern which has not
    /// matched the fact yet does not see it; the fact's own turn there combines
    /// the two, so each pair is joined once.
    ///
    /// Returns the list of activation IDs created.
    ///
    /// # Panics
    ///
    /// Panics if the host's facts do not hold `fact_id`.
    pub fn assert_fact(mut self, fact_id: FactId) -> Vec<ActivationId> {
        ferric_span!(trace_span, "rete_assert", fact_id = ?fact_id);
        let (rete, facts) = self.host.split();
        let fact = &facts
            .get(fact_id)
            .expect("an asserted fact must be in the host's facts")
            .fact;
        let admission = rete.alpha.admit_fact(fact_id, fact);
        let mut patterns = rete.pattern_nodes(&admission.memories);
        let place = Place::new();
        // The only match of a fact has no other to wait for.
        if let ([pattern], [], false) = (&patterns[..], &admission.errors[..], admission.walks) {
            let pattern = *pattern;
            if !rete.beta.patterns.node(pattern).has_choices() {
                self.enter_pattern(pattern, place, fact_id);
                return self.new_activations;
            }
        }
        let tree = admission
            .walks
            .then(|| rete.alpha.walk_tree(&AlphaEntryType::of(fact), None));
        let mut turns = rete.erring_turns(&admission.errors, fact);
        self.arriving = Some(Arriving {
            fact: fact_id,
            place,
            turns: SmallVec::new(),
            splits: BinaryHeap::new(),
            arrivals: 0,
        });

        // The matches of a pattern that matches the fact in several ways can
        // lie on both sides of another pattern's, so they queue one by one.
        patterns.retain(|pattern| {
            let one_match = !self.beta.patterns.node(*pattern).has_choices();
            if !one_match {
                self.queue_splits(*pattern, fact_id);
            }
            one_match
        });
        turns.extend(patterns.into_iter().map(|pattern| Turn {
            place: self.match_place(pattern, None, &[]),
            pattern,
            error: None,
        }));
        turns.sort_unstable_by(|a, b| b.place.cmp(&a.place));
        if let Some(arriving) = &mut self.arriving {
            arriving.turns = turns;
        }
        if let Some(tree) = tree {
            self.walk_patterns(&tree, fact_id, true);
        }
        self.advance(None, fact_id);
        self.new_activations
    }

    /// Let the matches that come before `limit` enter the join network.
    fn advance(&mut self, limit: Option<&Place>, fact_id: FactId) {
        while let Some(turn) = self.next_turn(limit) {
            self.enter_splits(Some(&turn.place), fact_id);
            match turn.error {
                Some(test) => self.report_constant_error(test, fact_id),
                None => self.enter_pattern(turn.pattern, turn.place, fact_id),
            }
        }
        self.enter_splits(limit, fact_id);
    }

    fn next_turn(&mut self, limit: Option<&Place>) -> Option<Turn> {
        let turns = &mut self.arriving.as_mut()?.turns;
        let next = turns.last()?;
        limit
            .map_or(true, |limit| next.place < *limit)
            .then(|| turns.pop())?
    }

    /// Let the only match of the arriving fact for a pattern enter the join
    /// network.
    fn enter_pattern(&mut self, pattern: PatternNodeId, place: Place, fact_id: FactId) {
        if let Some(arriving) = &mut self.arriving {
            arriving.place = place;
        }
        let mut index = self.beta.patterns.node(pattern).subscribers.len();
        while index > 0 {
            index -= 1;
            if let Some(node) = self.pattern_subscriber(pattern, index, fact_id) {
                self.right_activate(node, fact_id);
            }
        }
    }

    /// A node that a pattern enters, unless its alpha memory is one that did
    /// not accept the fact or that a walk fills.
    fn pattern_subscriber(
        &self,
        pattern: PatternNodeId,
        index: usize,
        fact_id: FactId,
    ) -> Option<NodeId> {
        let pattern = self.beta.patterns.node(pattern);
        let node = pattern.subscribers[index];
        let accepted = pattern.memories.len() == 1
            || self
                .beta
                .pattern_entry(node)
                .and_then(|(_, memory)| self.alpha.get_memory(memory))
                .is_some_and(|memory| memory.walk.is_none() && memory.contains(fact_id));
        accepted.then_some(node)
    }

    /// Queue every match of the arriving fact through a pattern with choices
    /// for the partial matches that are already there.
    fn queue_splits(&mut self, pattern: PatternNodeId, fact_id: FactId) {
        for index in 0..self.beta.patterns.node(pattern).subscribers.len() {
            let Some(node) = self.pattern_subscriber(pattern, index, fact_id) else {
                continue;
            };
            let (rete, facts) = self.host.split();
            let Some(entry) = facts.get(fact_id) else {
                return;
            };
            let joins = matches!(rete.beta.get_node(node), Some(BetaNode::Join { .. }));
            for parent in rete.right_parent_candidates(node, &entry.fact) {
                if joins {
                    self.propagate_join_fact(node, parent, fact_id);
                } else {
                    self.defer_first_split(node, parent, fact_id);
                }
            }
        }
    }

    /// Rank a partial match for `Arriving::splits`.
    fn next_arrival(&mut self) -> i64 {
        let Some(arriving) = &mut self.arriving else {
            return 0;
        };
        // Partial matches that were there before the fact come newest first;
        // later ones arrive in their own order.
        arriving.arrivals = if arriving.place.is_empty() {
            arriving.arrivals - 1
        } else {
            arriving.arrivals.max(0) + 1
        };
        arriving.arrivals
    }

    fn queue_split(&mut self, split: SplitMatch) {
        if let Some(arriving) = &mut self.arriving {
            arriving.splits.push(split);
        }
    }

    /// Take the next queued match if it is a wanted one.
    fn next_split(&mut self, wanted: impl FnOnce(&SplitMatch) -> bool) -> Option<SplitMatch> {
        let splits = &mut self.arriving.as_mut()?.splits;
        splits.peek().is_some_and(wanted).then(|| splits.pop())?
    }

    /// Let the queued matches that come before `limit` enter the join network.
    fn enter_splits(&mut self, limit: Option<&Place>, fact_id: FactId) {
        while let Some(first) =
            self.next_split(|split| limit.map_or(true, |limit| split.place < *limit))
        {
            let node = first.node;
            let place = first.place.clone();
            if let Some(arriving) = &mut self.arriving {
                arriving.place.clone_from(&place);
            }
            // One match with all partial matches at one node is what a right
            // activation is for other patterns.
            let owns_batch = first.extension.is_some() && self.begin_ncc_result_batch();
            let mut next = Some(first);
            while let Some(split) = next {
                self.enter_split(split, fact_id);
                next = self.next_split(|split| split.node == node && split.place == place);
            }
            if owns_batch {
                self.flush_ncc_result_batch();
            }
        }
    }

    fn enter_split(&mut self, split: SplitMatch, fact_id: FactId) {
        let SplitMatch { node, parent, .. } = split;
        if self.token_store.get(parent).is_none() {
            return;
        }
        if let Some((bindings, lengths)) = split.extension {
            if split.next_batch > 0 {
                let batch = self.next_splits(node, parent, fact_id, &lengths, split.next_batch);
                self.propagate_splits(node, parent, fact_id, Some(split.arrival), batch);
            }
            self.emit_join_match(node, parent, fact_id, bindings, Some(lengths));
        } else if matches!(self.beta.get_node(node), Some(BetaNode::Negative { .. })) {
            self.block_parent(node, parent, fact_id);
        } else {
            self.support_parent(node, parent, fact_id);
        }
    }

    /// Whether the newest candidate is the arriving fact and `pattern`, which
    /// matches it once, has not done so yet.
    fn awaits_arrival(&self, pattern: PatternNodeId, newest: Option<&FactId>) -> bool {
        self.arriving.as_ref().is_some_and(|arriving| {
            newest == Some(&arriving.fact) && {
                let pattern = self.beta.patterns.node(pattern);
                !pattern.has_choices()
                    && pattern.place(None, &[]).gt(arriving.place.iter().copied())
            }
        })
    }

    /// Queue the first match of the arriving fact with `parent` at a negative
    /// or exists node if it is still to come. Returns whether it is.
    fn defer_first_split(&mut self, node: NodeId, parent: TokenId, fact_id: FactId) -> bool {
        let Some(arriving) = self.arriving.as_ref().filter(|it| it.fact == fact_id) else {
            return false;
        };
        let Some(
            BetaNode::Negative {
                pattern,
                tests,
                sequence: Some(sequence),
                ..
            }
            | BetaNode::Exists {
                pattern,
                tests,
                sequence: Some(sequence),
                ..
            },
        ) = self.beta.get_node(node)
        else {
            return false;
        };
        if !self.beta.patterns.node(*pattern).has_choices() {
            return false;
        }
        let place = self
            .token_store
            .get(parent)
            .zip(self.host.facts().get(fact_id))
            .and_then(|(parent, entry)| first_split(&entry.fact, parent, tests, sequence))
            .map(|lengths| self.match_place(*pattern, Some(sequence), &lengths));
        match place {
            Some(place) if place > arriving.place => {
                let arrival = self.next_arrival();
                self.queue_split(SplitMatch {
                    place,
                    node,
                    arrival,
                    parent,
                    extension: None,
                    next_batch: 0,
                });
                true
            }
            _ => false,
        }
    }

    /// Retract a fact that the host has just removed from its facts.
    ///
    /// Removes all tokens containing this fact (cascading), cleans up beta memories
    /// and the agenda, and removes the fact from alpha memories.
    ///
    /// Returns the list of activations that were removed.
    pub fn retract_fact(mut self, fact_id: FactId, fact: &Fact) -> Vec<Activation> {
        use rustc_hash::FxHashSet as HashSet;
        ferric_span!(trace_span, "rete_retract", fact_id = ?fact_id);

        let mut removed_activations = Vec::with_capacity(4);

        // 1. Find all tokens containing this fact
        let affected: HashSet<TokenId> = self.token_store.tokens_containing(fact_id).collect();
        // Which match of the fact each of them holds matters to NCC results.
        let match_lengths: rustc_hash::FxHashMap<TokenId, SplitLengths> =
            if self.beta.ncc_memories.is_empty() || self.token_store.sequence_matches.is_empty() {
                rustc_hash::FxHashMap::default()
            } else {
                affected
                    .iter()
                    .filter_map(|&token| {
                        let lengths = self.token_store.match_lengths(token)?;
                        Some((token, SmallVec::from_slice(lengths)))
                    })
                    .collect()
            };

        // 2. Compute retraction roots
        let roots = self.token_store.retraction_roots(&affected);

        // 3. For each root, cascade remove and collect removed tokens
        let mut all_removed_tokens = Vec::with_capacity(affected.len());
        for root_id in roots {
            let removed = self.token_store.remove_cascade(root_id);
            all_removed_tokens.extend(removed);
        }

        // A replacement match must never see the fact being withdrawn.
        let affected_alpha_mems = self.alpha.memories_containing_fact(fact_id);
        if !(self.beta.neg_memories.is_empty() && self.beta.exists_memories.is_empty()) {
            self.withdrawing = affected_alpha_mems
                .iter()
                .filter_map(|&id| self.alpha.get_memory(id))
                .filter(|memory| memory.walk.is_some() || self.is_searched(memory.id))
                .map(|memory| memory.withdraw(fact_id, fact))
                .collect();
        }
        if self.partial_match_limit.is_some() {
            let splits = affected_alpha_mems
                .iter()
                .filter_map(|&memory| self.alpha.accepted_splits(memory, fact_id))
                .map(SmallVec::len)
                .sum();
            self.release_listed_facts(splits);
        }
        self.alpha.retract_fact(fact_id, fact);

        // CLIPS retracts the fact's pattern matches one at a time, the last one
        // found first. Each match's positive cascade unblocks NCC parents
        // before the match's own LIFO block list releases what it blocks.
        let ncc_events = self.collect_ncc_result_retractions(&all_removed_tokens);
        let removed_by_id: rustc_hash::FxHashMap<_, _> = if ncc_events.is_empty() {
            rustc_hash::FxHashMap::default()
        } else {
            all_removed_tokens
                .iter()
                .map(|(id, token)| (*id, token))
                .collect()
        };
        let mut transitions: Vec<_> = ncc_events
            .into_iter()
            .map(|event| {
                let place =
                    self.last_removed_match(&removed_by_id, &match_lengths, event.result, fact_id);
                (
                    (Reverse(place), 0, Reverse(event.order)),
                    Transition::Ncc(event),
                )
            })
            .collect();
        self.collect_match_retractions(fact_id, fact, &affected_alpha_mems, &mut transitions);

        // Remove stale memory references before newly unblocked paths propagate.
        for (token_id, token) in &all_removed_tokens {
            removed_activations.extend(self.agenda.remove_activations_for_token(*token_id));
            if let Some(memory) = self.find_memory_for_node(token.owner_node) {
                if let Some(memory) = self.beta.get_memory_mut(memory) {
                    memory.remove_indexed(*token_id, &token.bindings);
                }
            }
            self.cleanup_negative_memories_for_token(*token_id, token.owner_node);
        }
        transitions.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        for (_, transition) in transitions {
            match transition {
                Transition::Negative(node, parent) => {
                    self.apply_negative_retraction(node, parent, fact_id);
                }
                Transition::Ncc(event) => self.apply_ncc_result_retraction(event),
                Transition::Exists(node, parent) => {
                    self.apply_exists_retraction(node, parent, fact_id);
                }
            }
        }

        removed_activations
    }

    /// The last match of the retracted fact in a removed NCC result. CLIPS
    /// retracts that match first, and the result goes with it.
    fn last_removed_match(
        &self,
        removed: &rustc_hash::FxHashMap<TokenId, &Token>,
        match_lengths: &rustc_hash::FxHashMap<TokenId, SplitLengths>,
        result: TokenId,
        fact_id: FactId,
    ) -> Place {
        let mut last = Place::new();
        let mut current = Some(result);
        // Only removed tokens contain the fact, so the walk stops at the
        // first surviving ancestor.
        while let Some((id, token)) = current.and_then(|id| Some((id, removed.get(&id)?))) {
            if token.fact == Some(fact_id) {
                if let Some(BetaNode::Join {
                    pattern, sequence, ..
                }) = self.beta.get_node(token.owner_node)
                {
                    let lengths = match_lengths.get(&id).map_or(&[][..], |it| it.as_slice());
                    let place = self.match_place(*pattern, sequence.as_deref(), lengths);
                    last = last.max(place);
                }
            }
            current = token.parent;
        }
        last
    }

    /// Clear all runtime state (tokens, activations) while preserving the
    /// compiled network structure, then match every rule whose LHS can start
    /// without a fact. The host clears its facts first.
    pub fn clear_working_memory(mut self) {
        self.clear_all_matches();
        self.prime_all_cleared();
    }

    /// The first half of [`Self::clear_working_memory`]. A rule whose LHS is
    /// empty or starts with a negation or a test CE matches nothing until
    /// [`Self::prime_cleared`]; facts asserted before then reach the others.
    pub fn clear_matches(mut self) {
        self.clear_all_matches();
    }

    /// The second half of [`Self::clear_working_memory`]: match the rules that
    /// [`Self::clear_matches`] left out, against the facts asserted since.
    pub fn prime_cleared(mut self) {
        self.prime_all_cleared();
    }

    fn prime_all_cleared(&mut self) {
        if self.partial_match_limit_exceeded {
            return;
        }
        self.priming = true;
        let children = std::mem::take(&mut self.unprimed);
        let root_token = self.seed_root_token();
        for &child in &children {
            self.propagate_to_child(root_token, child);
        }
    }

    fn clear_all_matches(&mut self) {
        self.partial_match_limit_exceeded = false;
        self.alpha.clear_all_memories();
        self.token_store.clear();
        self.beta.clear_all_runtime();
        self.listed_facts = 0;
        self.next_block_order = 0;
        // Only a host that panicked during a drive leaves a batch behind.
        self.pending_ncc_results = None;
        self.agenda.renew();

        let root_token = self.seed_root_token();
        let root_children: SmallVec<[NodeId; 8]> = match self.beta.get_node(self.beta.root_id()) {
            Some(BetaNode::Root { children, .. }) => SmallVec::from_slice(children),
            _ => SmallVec::new(),
        };
        let (leading, others) = self.reset_order(&root_children);
        // Patterns match nothing until facts arrive, and neither does an
        // `exists` that starts with one, but both must know the root token by
        // then.
        self.propagate_token(root_token, &others);
        self.unprimed = leading;
    }

    /// Split the root's children into those that can match without a fact, in
    /// the order CLIPS primes them on reset, and the others.
    ///
    /// CLIPS keeps the first joins that need no fact in two lists and walks one
    /// after the other, each newest join first. Rules that share such a join
    /// take its place in the list and are visited newest first there, so their
    /// place is that of the oldest among them.
    fn reset_order(&self, children: &[NodeId]) -> (OrderedSet<NodeId>, SmallVec<[NodeId; 8]>) {
        // `(exists (and ...))` lowers to a pure double negation. CLIPS has one
        // join for it, on neither list, which matches as soon as its
        // conjunction does. Both NCCs therefore decide right after the first
        // condition of that conjunction, the nested one first.
        let mut decides_after = rustc_hash::FxHashMap::default();
        let mut existential = rustc_hash::FxHashSet::default();
        for &outer in children {
            if !self.beta.ncc_is_pure_double_negation(outer) {
                continue;
            }
            let Some(nested) = self.beta.ncc_subnetwork_entry(outer) else {
                continue;
            };
            decides_after.insert(nested, outer);
            existential.extend([outer, nested]);
            if let Some(first_condition) = self.beta.ncc_subnetwork_entry(nested) {
                decides_after.insert(first_condition, nested);
            }
        }

        let mut groups = rustc_hash::FxHashMap::default();
        let mut group_ages: Vec<u32> = Vec::new();
        let mut leading = Vec::new();
        let mut others: SmallVec<[NodeId; 8]> = SmallVec::new();
        for &child in children {
            let first_join = if existential.contains(&child) {
                None
            } else {
                self.first_join(child)
            };
            let Some((list, age, join)) = first_join else {
                others.push(child);
                continue;
            };
            let next_group = group_ages.len();
            let group = join.map_or(next_group, |join| *groups.entry(join).or_insert(next_group));
            if group == next_group {
                group_ages.push(age);
            } else {
                group_ages[group] = age.min(group_ages[group]);
            }
            leading.push((list, group, age, child));
        }
        leading.sort_unstable_by_key(|&(list, group, age, _)| {
            (
                list,
                std::cmp::Reverse(group_ages[group]),
                std::cmp::Reverse(age),
            )
        });

        let mut order = OrderedSet::default();
        for (_, _, _, child) in leading {
            order.insert(child);
            let mut last = child;
            while let Some(&ncc) = decides_after.get(&last) {
                order.insert(ncc);
                last = ncc;
            }
        }
        others.retain(|child| !order.contains(child));
        (order, others)
    }

    /// The first join behind a root child that can match without a fact: which
    /// of CLIPS's lists holds it, its age, and what identifies it across rules.
    fn first_join(&self, child: NodeId) -> Option<(PrimeList, u32, Option<FirstJoin<'_>>)> {
        let (list, age) = match self.beta.get_node(child)? {
            BetaNode::Terminal { .. } | BetaNode::Predicate { .. } => (PrimeList::Right, child.0),
            BetaNode::Negative { .. } => (PrimeList::Left, child.0),
            // CLIPS links the subnetwork's joins before the NCC's own.
            BetaNode::Ncc { partner, .. } => (PrimeList::Left, partner.0),
            _ => return None,
        };
        Some((list, age, self.shareable_first_join(child)))
    }

    /// Identify the first join behind `child`, or return `None` if CLIPS would
    /// not share it or if it holds an expression that cannot be compared.
    fn shareable_first_join(&self, child: NodeId) -> Option<FirstJoin<'_>> {
        let mut negation = SmallVec::new();
        let first_test = match self.beta.get_node(child)? {
            BetaNode::Negative { children, .. } | BetaNode::Ncc { children, .. } => {
                self.collect_negation(child, self.beta.root_id(), &mut negation)?;
                only_child(children)
            }
            _ => Some(child),
        };
        let tests = match self.consecutive_tests(first_test) {
            Some((rule, indices)) => Some(self.host.test_identity(rule, &indices)?),
            None => None,
        };
        Some(FirstJoin { negation, tests })
    }

    /// Collect the conditions from `last` up to, but not including, `above`.
    /// Returns `None` if no other rule can share them.
    fn collect_negation<'a>(
        &'a self,
        last: NodeId,
        above: NodeId,
        conditions: &mut SmallVec<[NegatedCondition<'a>; 1]>,
    ) -> Option<()> {
        let mut current = last;
        while current != above {
            let node = self.beta.get_node(current)?;
            let (tests, sequence, bindings) = match node {
                BetaNode::Join {
                    tests,
                    sequence,
                    bindings,
                    ..
                } => (tests, sequence, &**bindings),
                BetaNode::Negative {
                    tests, sequence, ..
                }
                | BetaNode::Exists {
                    tests, sequence, ..
                } => (tests, sequence, &[][..]),
                BetaNode::Ncc {
                    parent, partner, ..
                } => {
                    conditions.push(NegatedCondition::NccEnd);
                    let nested_last = self.beta.get_node(*partner)?.parent_node()?;
                    self.collect_negation(nested_last, *parent, conditions)?;
                    conditions.push(NegatedCondition::NccStart);
                    current = *parent;
                    continue;
                }
                _ => return None,
            };
            let (pattern, alpha_memory) = self.beta.pattern_entry(current)?;
            let selects_fields = !tests.is_empty() || !bindings.is_empty();
            let evaluated = match node.search() {
                Some(search) if !search.conditions.is_empty() => {
                    let rule = search.conditions[0].0;
                    let indices: SmallVec<[u32; 4]> =
                        search.conditions.iter().map(|&(_, index)| index).collect();
                    Some(self.host.test_identity(rule, &indices)?)
                }
                _ => None,
            };
            conditions.push(NegatedCondition::Pattern {
                node_kind: std::mem::discriminant(node),
                pattern,
                alpha_memory,
                tests,
                bindings,
                sequence: sequence.as_deref().filter(|_| selects_fields),
                evaluated,
            });
            current = node.parent_node()?;
        }
        Some(())
    }

    /// The consecutive test CEs from `node` on and the rule they belong to.
    fn consecutive_tests(&self, mut node: Option<NodeId>) -> Option<(RuleId, SmallVec<[u32; 4]>)> {
        let mut tests: Option<(RuleId, SmallVec<[u32; 4]>)> = None;
        while let Some(BetaNode::Predicate {
            rule,
            condition_index,
            children,
            ..
        }) = node.and_then(|node| self.beta.get_node(node))
        {
            tests
                .get_or_insert_with(|| (*rule, SmallVec::new()))
                .1
                .push(*condition_index);
            node = only_child(children);
        }
        tests
    }

    /// Match a rule that [`ReteCompiler`](crate::ReteCompiler) has just added
    /// to the network against the facts already present.
    pub fn prime_rule(mut self, priming: &RulePriming) {
        self.bind_matched_facts();
        match &priming.0 {
            Priming::RootChildren(children) => self.activate_root_children(children),
            Priming::Frontier(first_new_node, unmatched) => {
                self.match_present_facts(unmatched);
                self.initialize_beta_frontier(*first_new_node);
            }
        }
    }

    /// Add the address of the matched fact to the existing matches of each join
    /// that a new rule is the first to need it from, and to all matches that
    /// extend those. Joins that bind the address already do this as they match.
    fn bind_matched_facts(&mut self) {
        for join in std::mem::take(&mut self.beta.late_fact_bindings) {
            let Some(variable) = self.beta.fact_variable(join) else {
                continue;
            };
            // Every node follows its parent, so a match can copy the binding of
            // the match that it extends.
            let mut nodes = vec![join];
            while let Some(node) = nodes.pop() {
                let Some(memory_id) = self.find_memory_for_node(node) else {
                    continue;
                };
                let children = self.beta.get_node(node).and_then(BetaNode::child_nodes);
                nodes.extend(children.into_iter().flat_map(|children| children.iter()));
                let memory = self.beta.get_memory(memory_id);
                let mut tokens: Vec<TokenId> =
                    memory.into_iter().flat_map(BetaMemory::iter).collect();
                tokens.reverse();
                for token_id in tokens {
                    let Some(token) = self.token_store.get(token_id) else {
                        continue;
                    };
                    let address = if node == join {
                        token
                            .fact
                            .and_then(|fact| self.bound_address(Some(variable), fact))
                            .map(|(_, address)| address)
                    } else {
                        token
                            .parent
                            .and_then(|parent| self.token_store.get(parent))
                            .and_then(|parent| parent.bindings.get(variable))
                            .cloned()
                    };
                    let Some(address) = address else {
                        continue;
                    };
                    let rete = &mut **self;
                    if let Some(memory) = rete.beta.get_memory_mut(memory_id) {
                        memory.index_late_binding(token_id, variable, &address);
                    }
                    if let Some(token) = rete.token_store.tokens.get_mut(token_id) {
                        token.bindings.set(variable, address);
                    }
                }
            }
        }
    }

    /// Activate newly compiled children of the beta root from the empty LHS
    /// prefix token.
    fn activate_root_children(&mut self, children: &[NodeId]) {
        if children.is_empty() || self.partial_match_limit_exceeded {
            return;
        }

        let root_token = self.seed_root_token();
        self.propagate_token(root_token, children);
    }

    /// Populate the beta frontier added by an online rule installation.
    ///
    /// Each frontier edge has a parent that existed before compilation and a
    /// child created by this installation. Left-activating those children from
    /// the parent's current tokens recursively fills every new descendant
    /// without replaying into old siblings or terminals.
    fn initialize_beta_frontier(&mut self, first_new_node: NodeId) {
        let root_id = self.beta.root_id();
        // Existing shared results must reach a new NCC partner before its left
        // frontier is admitted. Otherwise a blocked match transiently activates
        // and emits an incorrect historical auto-focus notice. Fresh subnetworks
        // retain their original order: CLIPS emits that transient notice when
        // the right results are first computed during installation.
        let mut frontier = self.ncc_shared_results_first(first_new_node);
        frontier.sort_by_key(|(_, child)| {
            !matches!(
                self.beta.get_node(*child),
                Some(BetaNode::NccPartner { .. })
            )
        });

        for (parent_id, new_child) in frontier {
            if parent_id == root_id {
                self.activate_root_children(&[new_child]);
                continue;
            }

            let Some(parent_memory_id) = self.beta.memory_id_for_node(parent_id) else {
                continue;
            };
            let mut parent_tokens: SmallVec<[TokenId; 8]> = self
                .beta
                .get_memory(parent_memory_id)
                .map(|memory| memory.iter().collect())
                .unwrap_or_default();

            let partner_backfill = matches!(
                self.beta.get_node(new_child),
                Some(BetaNode::NccPartner { .. })
            );
            if partner_backfill {
                // Existing right-subnetwork supports keep their original
                // oldest-first chronology when a new partner subscribes.
                parent_tokens.reverse();
            }
            let owns_batch = partner_backfill && self.pending_ncc_results.is_none();
            if owns_batch {
                self.pending_ncc_results = Some(NccResultBatch::default());
            }
            for parent_token in parent_tokens {
                self.propagate_token(parent_token, &[new_child]);
            }
            if owns_batch {
                self.flush_ncc_result_batch();
            }
        }
    }

    /// Offer a new fact to the partial matches on the left of a pattern node,
    /// newest first.
    fn right_activate(&mut self, node: NodeId, fact_id: FactId) {
        ferric_span!(trace_span, "rete_right_activate", node = ?node);
        let (rete, facts) = self.host.split();
        let Some(entry) = facts.get(fact_id) else {
            return;
        };
        let parents = rete.right_parent_candidates(node, &entry.fact);
        match rete.beta.get_node(node) {
            Some(searching) if searching.search().is_some() => {
                self.search_right(node, &parents, fact_id, None);
            }
            Some(BetaNode::Join { .. }) => {
                let owns_batch = self.begin_ncc_result_batch();
                for parent in parents {
                    self.propagate_join_fact(node, parent, fact_id);
                }
                if owns_batch {
                    self.flush_ncc_result_batch();
                }
            }
            Some(BetaNode::Negative { .. }) => {
                self.negative_right_activate(node, &parents, fact_id);
            }
            Some(BetaNode::Exists { .. }) => self.exists_right_activate(node, &parents, fact_id),
            _ => {}
        }
    }

    /// Settle NCC results together until the batch is flushed, unless that is
    /// already so. A CLIPS NCC subnetwork completes independently of its outer
    /// matches. Our embedded subnetwork can visit those matches in a different
    /// order after several joins.
    fn begin_ncc_result_batch(&mut self) -> bool {
        let begins = !self.beta.ncc_memories.is_empty() && self.pending_ncc_results.is_none();
        if begins {
            self.pending_ncc_results = Some(NccResultBatch::default());
        }
        begins
    }

    /// Emit one positive token for each positional match of the same fact. Those
    /// of the arriving fact that are still to come are queued instead.
    fn propagate_join_fact(&mut self, node: NodeId, parent: TokenId, fact_id: FactId) {
        let Some(BetaNode::Join {
            alpha_memory,
            pattern,
            tests,
            bindings,
            fact_binding,
            sequence,
            ..
        }) = self.beta.get_node(node)
        else {
            return;
        };
        let fact_binding = *fact_binding;
        let Some(parent_token) = self.token_store.get(parent) else {
            return;
        };
        let Some(entry) = self.host.facts().get(fact_id) else {
            return;
        };
        let fact = &entry.fact;
        let Some(sequence) = sequence else {
            // Ordinary joins reject before copying bindings and copy exactly
            // once for a successful match, as in the scalar-only network.
            match check_join(fact, Some(parent_token), tests) {
                TestOutcome::Pass => {}
                TestOutcome::Fail => return,
                TestOutcome::Error => {
                    self.report_join_error(node, parent, fact_id, None);
                    return;
                }
            }
            let mut extracted = parent_token.bindings.clone();
            for &(slot, variable) in bindings.iter() {
                if let Some(value) = get_slot_value(fact, slot) {
                    extracted.set(variable, ValueRef::new(value.clone()));
                }
            }
            if let Some((variable, address)) = self.bound_address(fact_binding, fact_id) {
                extracted.set(variable, address);
            }
            self.emit_join_match(node, parent, fact_id, extracted, None);
            return;
        };
        if let Some(accepted) = self.alpha.accepted_splits(*alpha_memory, fact_id) {
            for lengths in accepted.clone() {
                self.join_split(node, parent, fact_id, &lengths);
            }
            return;
        }
        // Whether the matches enter in turn with those of other patterns.
        let in_turn = self.arriving.as_ref().is_some_and(|it| it.fact == fact_id)
            && self.beta.patterns.node(*pattern).has_choices();
        let size = if in_turn { 1 } else { SPLIT_BATCH };
        let parent_bindings = &parent_token.bindings;
        let first = sequence_matches(fact, parent_bindings, tests, bindings, sequence, None, size);
        if !first.matches.is_empty() {
            // A parent takes its turn when it arrives, before those that its
            // own matches bring in.
            let arrival = in_turn.then(|| self.next_arrival());
            self.propagate_splits(node, parent, fact_id, arrival, first);
        }
    }

    /// Emit the matches of `batch` and those that the search finds behind them.
    /// With an `arrival`, queue the ones that are still to come instead.
    ///
    /// The search reads the fact and the parent, which emission must be free to
    /// change, so it stops after some matches and goes on behind the last one.
    fn propagate_splits(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        arrival: Option<i64>,
        mut batch: SplitMatches,
    ) {
        let address = match self.beta.get_node(node) {
            Some(BetaNode::Join { fact_binding, .. }) => self.bound_address(*fact_binding, fact_id),
            _ => None,
        };
        loop {
            let SplitMatches {
                mut matches,
                mut next,
            } = batch;
            if let Some((variable, address)) = &address {
                for (bindings, _) in &mut matches {
                    bindings.set(*variable, address.clone());
                }
            }
            let Some(last) = matches.len().checked_sub(1) else {
                return;
            };
            let after = (next > 0).then(|| matches[last].1.clone());
            for (index, (bindings, lengths)) in matches.into_iter().enumerate() {
                let coming =
                    arrival.and_then(|arrival| Some((arrival, self.coming_place(node, &lengths)?)));
                if let Some((arrival, place)) = coming {
                    // The search goes on from the last match when it enters: all
                    // further ones are still to come too.
                    let next_batch = if index == last {
                        std::mem::take(&mut next)
                    } else {
                        0
                    };
                    self.queue_split(SplitMatch {
                        place,
                        node,
                        arrival,
                        parent,
                        extension: Some((bindings, lengths)),
                        next_batch,
                    });
                } else if self.token_store.get(parent).is_some() {
                    self.emit_join_match(node, parent, fact_id, bindings, Some(lengths));
                } else {
                    return;
                }
            }
            let Some(after) = after.filter(|_| next > 0) else {
                return;
            };
            batch = self.next_splits(node, parent, fact_id, &after, next);
        }
    }

    /// The place of a match of the arriving fact at a join with a sequence plan
    /// if it is still to come.
    fn coming_place(&self, node: NodeId, lengths: &[usize]) -> Option<Place> {
        let arriving = self.arriving.as_ref()?;
        let BetaNode::Join {
            pattern, sequence, ..
        } = self.beta.get_node(node)?
        else {
            return None;
        };
        let place = self.match_place(*pattern, sequence.as_deref(), lengths);
        (place > arriving.place).then_some(place)
    }

    /// Up to `size` matches of a fact with `parent` at a join with a sequence
    /// plan, behind the one with the capture lengths `after`.
    fn next_splits(
        &self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        after: &[usize],
        size: usize,
    ) -> SplitMatches {
        let (
            Some(BetaNode::Join {
                tests,
                bindings,
                sequence: Some(sequence),
                ..
            }),
            Some(parent),
            Some(entry),
        ) = (
            self.beta.get_node(node),
            self.token_store.get(parent),
            self.host.facts().get(fact_id),
        )
        else {
            return SplitMatches::default();
        };
        let (fact, parent, after) = (&entry.fact, &parent.bindings, Some(after));
        sequence_matches(fact, parent, tests, bindings, sequence, after, size)
    }

    /// What a join with this `fact_binding` binds for a matched fact.
    fn bound_address(&self, variable: Option<VarId>, fact: FactId) -> Option<(VarId, ValueRef)> {
        let variable = variable?;
        let address = self.host.fact_address(fact)?;
        Some((variable, ValueRef::new(Value::FactAddress(address))))
    }

    fn emit_join_match(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        bindings: BindingSet,
        lengths: Option<SmallVec<[usize; 2]>>,
    ) {
        let Some(BetaNode::Join {
            memory, children, ..
        }) = self.beta.get_node(node)
        else {
            return;
        };
        let (memory, children) = (*memory, children.clone());
        let token = Token {
            fact: Some(fact_id),
            bindings,
            parent: Some(parent),
            owner_node: node,
        };
        if let Some(token_id) = self.store_token(memory, token, lengths) {
            self.propagate_token(token_id, &children);
        }
    }

    /// Perform a left activation on a join node.
    ///
    /// When a new token enters a join node's parent memory, this function:
    /// 1. Gets all facts from the join's alpha memory
    /// 2. For each fact, evaluates join tests against the parent token
    /// 3. If tests pass, creates a new child token and propagates it
    fn left_activate(&mut self, join_node_id: NodeId, parent_token_id: TokenId) {
        ferric_span!(trace_span, "rete_left_activate", node = ?join_node_id);
        let Some(BetaNode::Join {
            alpha_memory,
            pattern,
            tests,
            sequence,
            ..
        }) = self.beta.get_node(join_node_id)
        else {
            return;
        };
        let Some(parent_token) = self.token_store.get(parent_token_id) else {
            return;
        };
        let Some(alpha_memory) = self.alpha.get_memory(*alpha_memory) else {
            return;
        };
        let mut fact_ids = collect_candidate_facts(
            alpha_memory,
            indexable_tests(tests, sequence.as_deref()),
            &parent_token.bindings,
        );
        if self.awaits_arrival(*pattern, fact_ids.last()) {
            fact_ids.pop();
        }
        for fact_id in fact_ids {
            self.propagate_join_fact(join_node_id, parent_token_id, fact_id);
        }
    }

    /// Perform a left activation on a negative node.
    ///
    /// When a new parent token arrives at a negative node:
    /// 1. Check all facts in the alpha memory using join tests
    /// 2. If ANY fact matches, the token is blocked (stored in negative memory)
    /// 3. If NO facts match, create a pass-through token and propagate downstream
    fn negative_left_activate(&mut self, neg_node_id: NodeId, parent_token_id: TokenId) {
        let Some(neg_node) = self.beta.get_node(neg_node_id) else {
            return;
        };
        if neg_node.search().is_some() {
            self.search_left(neg_node_id, parent_token_id);
            return;
        }

        let (sequence, pattern) = match neg_node {
            BetaNode::Negative {
                sequence, pattern, ..
            } => (sequence.clone(), *pattern),
            _ => return,
        };

        let (alpha_memory_id, tests, beta_memory_id, neg_memory_id, children) = match neg_node {
            BetaNode::Negative {
                alpha_memory,
                tests,
                memory,
                neg_memory,
                children,
                ..
            } => (
                *alpha_memory,
                tests.clone(),
                *memory,
                *neg_memory,
                children.clone(),
            ),
            _ => return,
        };

        // Get parent token for join test evaluation
        let Some(parent_token) = self.token_store.get(parent_token_id) else {
            return;
        };
        let parent_bindings = parent_token.bindings.clone();

        // Check candidate facts in the alpha memory for matches (indexed when possible)
        let Some(alpha_memory) = self.alpha.get_memory(alpha_memory_id) else {
            return;
        };
        let mut fact_ids = collect_candidate_facts(
            alpha_memory,
            indexable_tests(&tests, sequence.as_deref()),
            &parent_bindings,
        );

        if self.awaits_arrival(pattern, fact_ids.last()) {
            fact_ids.pop();
        }

        let mut blocking_facts = Vec::new();
        for fact_id in fact_ids {
            let Some(fact_entry) = self.host.facts().get(fact_id) else {
                continue;
            };
            let fact = &fact_entry.fact;

            // Re-get parent token (it shouldn't change, but be safe with borrows)
            let Some(parent_token) = self.token_store.get(parent_token_id) else {
                return;
            };

            if evaluate_pattern(fact, parent_token, &tests, sequence.as_deref())
                && !self.defer_first_split(neg_node_id, parent_token_id, fact_id)
            {
                blocking_facts.push(fact_id);
            }
        }

        if blocking_facts.is_empty() {
            // No matching facts → unblocked. Create pass-through token and propagate.
            let Some(pt_id) = self.store_passthrough(
                neg_node_id,
                beta_memory_id,
                parent_token_id,
                parent_bindings,
            ) else {
                return;
            };

            // Track as unblocked
            if let Some(neg_mem) = self.beta.get_neg_memory_mut(neg_memory_id) {
                neg_mem.set_unblocked(parent_token_id, pt_id);
            }

            // Propagate to children
            self.propagate_token(pt_id, &children);
        } else if self.admits_listed_facts(blocking_facts.len(), |beta| {
            Some(
                beta.get_neg_memory(neg_memory_id)?
                    .blocker_count(parent_token_id),
            )
        }) {
            // Candidate facts are oldest first. Only the chosen first support
            // owns a block-list position; later supports remain for migration.
            let order = self.allocate_block_order();
            if let Some(neg_mem) = self.beta.get_neg_memory_mut(neg_memory_id) {
                for fact_id in blocking_facts {
                    neg_mem.add_blocker(parent_token_id, fact_id, order);
                }
            }
        }
    }

    /// Perform a right activation on a negative node: block every parent that
    /// the new fact matches.
    fn negative_right_activate(
        &mut self,
        neg_node_id: NodeId,
        parents: &[TokenId],
        fact_id: FactId,
    ) {
        for parent_token_id in self.matching_parents(neg_node_id, parents, fact_id) {
            self.block_parent(neg_node_id, parent_token_id, fact_id);
        }
    }

    /// The parents of a negative or exists node that the fact matches. Blocking
    /// or supporting one of them does not change whether it matches another.
    fn matching_parents(
        &self,
        node: NodeId,
        parents: &[TokenId],
        fact_id: FactId,
    ) -> SmallVec<[TokenId; 8]> {
        let Some(
            BetaNode::Negative {
                tests, sequence, ..
            }
            | BetaNode::Exists {
                tests, sequence, ..
            },
        ) = self.beta.get_node(node)
        else {
            return SmallVec::new();
        };
        let Some(entry) = self.host.facts().get(fact_id) else {
            return SmallVec::new();
        };
        parents
            .iter()
            .copied()
            .filter(|&parent| {
                self.token_store.get(parent).is_some_and(|parent| {
                    evaluate_pattern(&entry.fact, parent, tests, sequence.as_deref())
                })
            })
            .collect()
    }

    /// Record a matching fact as a blocker of a parent.
    ///
    /// An unblocked parent attaches to the fact's block list and loses its
    /// pass-through token with everything downstream. A blocked parent keeps
    /// its place on the block list of its first blocker, but still needs every
    /// later matching fact recorded: otherwise retracting that blocker would
    /// let it through while another one remains in working memory.
    fn block_parent(&mut self, neg_node_id: NodeId, parent_token_id: TokenId, fact_id: FactId) {
        // The token has yet to reach this node, which will look for blockers then.
        if self.unprimed.contains(&neg_node_id) {
            return;
        }
        let Some(BetaNode::Negative {
            memory, neg_memory, ..
        }) = self.beta.get_node(neg_node_id)
        else {
            return;
        };
        let (beta_memory_id, neg_memory_id) = (*memory, *neg_memory);
        // Unblocking elsewhere while an earlier parent is blocked can remove
        // a later one.
        if self.token_store.get(parent_token_id).is_none() || !self.admits_listed_facts(1, |_| None)
        {
            return;
        }
        let passthrough_id = self
            .beta
            .get_neg_memory(neg_memory_id)
            .and_then(|memory| memory.get_passthrough(parent_token_id));
        let Some(passthrough_id) = passthrough_id else {
            if let Some(neg_mem) = self.beta.get_neg_memory_mut(neg_memory_id) {
                neg_mem.add_blocker(parent_token_id, fact_id, 0);
            }
            return;
        };
        let order = self.allocate_block_order();
        if let Some(neg_mem) = self.beta.get_neg_memory_mut(neg_memory_id) {
            neg_mem.remove_unblocked(parent_token_id);
            neg_mem.add_blocker(parent_token_id, fact_id, order);
        }
        // Cascade-retract the pass-through token (removes from beta memory, cleans downstream).
        // If the pass-through was an NCC subnetwork result, retract_token_cascade also
        // decrements the NCC result count and potentially unblocks the NCC parent.
        self.retract_token_cascade(passthrough_id, beta_memory_id);
    }

    /// Remove nonprimary blockers immediately and capture the place and the
    /// chronology of primary links before any migration or unblock changes
    /// their positions. Exists supports are only collected: withdrawing the last
    /// one at its own place is what CLIPS does.
    fn collect_match_retractions(
        &mut self,
        fact_id: FactId,
        fact: &Fact,
        affected_alpha_mems: &[AlphaMemoryId],
        transitions: &mut Vec<(TransitionKey, Transition)>,
    ) {
        if self.beta.neg_memories.is_empty() && self.beta.exists_memories.is_empty() {
            return;
        }
        for pattern in self.pattern_nodes(affected_alpha_mems) {
            let entered = self.beta.patterns.node(pattern);
            let only_place: Option<Place> =
                (!entered.has_choices()).then(|| entered.place(None, &[]).collect());
            let place = |drive: &Self, node, parent| {
                only_place
                    .clone()
                    .unwrap_or_else(|| drive.first_match_place(node, parent, fact))
            };
            for index in 0..entered.subscribers.len() {
                let node = self.beta.patterns.node(pattern).subscribers[index];
                match self.beta.get_node(node) {
                    Some(BetaNode::Negative { neg_memory, .. }) => {
                        let memory_id = *neg_memory;
                        let Some(memory) = self.beta.get_neg_memory_mut(memory_id) else {
                            continue;
                        };
                        for parent in memory.tokens_blocked_by(fact_id) {
                            let Some(memory) = self.beta.get_neg_memory_mut(memory_id) else {
                                continue;
                            };
                            if memory.primary_blocker(parent) == Some(fact_id) {
                                let order = memory
                                    .block_order(parent)
                                    .expect("blocked parent has chronology");
                                transitions.push((
                                    (Reverse(place(self, node, parent)), 1, Reverse(order)),
                                    Transition::Negative(node, parent),
                                ));
                            } else {
                                // Nonprimary removal leaves its current block-list position intact.
                                memory.remove_blocker(parent, fact_id, 0);
                                self.release_listed_facts(1);
                            }
                        }
                    }
                    Some(BetaNode::Exists { exists_memory, .. }) => {
                        let Some(memory) = self.beta.get_exists_memory(*exists_memory) else {
                            continue;
                        };
                        for parent in memory.parents_supported_by(fact_id) {
                            // The one match that a search has found is on the
                            // same list as those that block.
                            let (kind, order) =
                                memory.support_order(parent).map_or((2, 0), |it| (1, it));
                            transitions.push((
                                (Reverse(place(self, node, parent)), kind, Reverse(order)),
                                Transition::Exists(node, parent),
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// The place of the first match of `fact` with a parent of a negative or
    /// exists node, which is the one that blocks or supports it. Only a pattern
    /// with choices has to look for it.
    fn first_match_place(&self, node: NodeId, parent: TokenId, fact: &Fact) -> Place {
        let Some(
            BetaNode::Negative {
                alpha_memory,
                pattern,
                tests,
                sequence,
                ..
            }
            | BetaNode::Exists {
                alpha_memory,
                pattern,
                tests,
                sequence,
                ..
            },
        ) = self.beta.get_node(node)
        else {
            return Place::new();
        };
        let accepted = self.withdrawing.iter().find_map(|withdrawal| {
            let splits = withdrawal.splits.as_ref()?;
            (withdrawal.memory == *alpha_memory).then_some(splits)
        });
        let lengths = sequence
            .as_deref()
            .zip(self.token_store.get(parent))
            .and_then(|(sequence, parent)| {
                let Some(splits) = accepted else {
                    return first_split(fact, parent, tests, sequence);
                };
                let outcome = |lengths: &SplitLengths| {
                    sequence
                        .project(fact, lengths)
                        .map_or(TestOutcome::Fail, |split| {
                            check_split_join(&split, &parent.bindings, tests)
                        })
                };
                // An error blocks like a match, but supports only where no
                // match is left.
                let negative = matches!(self.beta.get_node(node), Some(BetaNode::Negative { .. }));
                let decides = |lengths: &&SplitLengths| match outcome(lengths) {
                    TestOutcome::Error => negative,
                    outcome => outcome.passed(),
                };
                let errs = |lengths: &&SplitLengths| outcome(lengths) == TestOutcome::Error;
                splits
                    .iter()
                    .find(decides)
                    .or_else(|| splits.iter().find(errs))
                    .cloned()
            })
            .unwrap_or_default();
        self.match_place(*pattern, sequence.as_deref(), &lengths)
    }

    fn apply_negative_retraction(&mut self, node: NodeId, parent: TokenId, fact_id: FactId) {
        if self.token_store.get(parent).is_none() {
            return;
        }
        let Some(BetaNode::Negative {
            neg_memory,
            memory,
            children,
            ..
        }) = self.beta.get_node(node)
        else {
            return;
        };
        let (neg_memory, memory, children) = (*neg_memory, *memory, children.clone());
        let Some(negative) = self.beta.get_neg_memory(neg_memory) else {
            return;
        };
        if negative.primary_blocker(parent) != Some(fact_id) {
            return;
        }
        if self.search_next(node, parent, fact_id) {
            return;
        }
        let order = self.allocate_block_order();
        let unblocked = self
            .beta
            .get_neg_memory_mut(neg_memory)
            .expect("existing negative memory")
            .remove_blocker(parent, fact_id, order);
        self.release_listed_facts(1);
        if !unblocked {
            return;
        }
        let parent_bindings = self
            .token_store
            .get(parent)
            .expect("live parent")
            .bindings
            .clone();
        let Some(pt) = self.store_passthrough(node, memory, parent, parent_bindings) else {
            return;
        };
        self.beta
            .get_neg_memory_mut(neg_memory)
            .expect("existing negative memory")
            .set_unblocked(parent, pt);
        self.propagate_token(pt, &children);
    }

    /// Cascade-retract a single token and all its descendants.
    ///
    /// Removes tokens from the token store, cleans up beta memories and agenda.
    /// Handles NCC result retraction: if a removed token was tracked as an NCC
    /// subnetwork result, decrements the result count and re-unblocks the NCC
    /// parent token if the count reaches zero.
    ///
    /// Used by negative node blocking and NCC partner blocking to retract pass-through tokens.
    fn retract_token_cascade(&mut self, token_id: TokenId, _owner_memory: BetaMemoryId) {
        let removed = self.token_store.remove_cascade(token_id);

        let mut transitions = self.collect_ncc_result_retractions(&removed);
        transitions.sort_unstable_by_key(|event| std::cmp::Reverse(event.order));
        for (tid, token) in removed {
            // Remove activations for this token
            self.agenda.remove_activations_for_token(tid);

            // Remove token from the owning beta memory
            if let Some(mem_id) = self.find_memory_for_node(token.owner_node) {
                if let Some(memory) = self.beta.get_memory_mut(mem_id) {
                    memory.remove_indexed(tid, &token.bindings);
                }
            }

            // Clean up negative memory entries if this token was tracked as a parent
            self.cleanup_negative_memories_for_token(tid, token.owner_node);
        }
        for transition in transitions {
            self.apply_ncc_result_retraction(transition);
        }
    }

    /// Remove parent bookkeeping only from children of the token's owner.
    /// Other nodes cannot track this token as their left parent. This cleanup
    /// has no propagation side effects; NCC result retraction is handled separately.
    fn cleanup_negative_memories_for_token(&mut self, token_id: TokenId, owner: NodeId) {
        if self.beta.neg_memories.is_empty()
            && self.beta.ncc_memories.is_empty()
            && self.beta.exists_memories.is_empty()
        {
            return;
        }
        let limited = self.partial_match_limit.is_some();
        let Some(children) = self
            .beta
            .get_node(owner)
            .and_then(BetaNode::child_nodes)
            .cloned()
        else {
            return;
        };
        for &child in children.iter() {
            match self.beta.get_node(child) {
                Some(BetaNode::Negative { neg_memory, .. }) => {
                    let memory = *neg_memory;
                    if let Some(memory) = self.beta.get_neg_memory_mut(memory) {
                        let blockers = if limited {
                            memory.blocker_count(token_id)
                        } else {
                            0
                        };
                        memory.remove_parent_token(token_id);
                        self.release_listed_facts(blockers);
                    }
                }
                Some(BetaNode::Ncc { ncc_memory, .. }) => {
                    let memory = *ncc_memory;
                    if let Some(memory) = self.beta.get_ncc_memory_mut(memory) {
                        memory.remove_parent_token(token_id);
                    }
                }
                Some(BetaNode::Exists { exists_memory, .. }) => {
                    let memory = *exists_memory;
                    if let Some(memory) = self.beta.get_exists_memory_mut(memory) {
                        let supports = if limited {
                            memory.support_count(token_id)
                        } else {
                            0
                        };
                        memory.remove_parent_token(token_id);
                        self.release_listed_facts(supports);
                    }
                }
                _ => {}
            }
        }
    }

    /// Perform an NCC left activation.
    ///
    /// When a parent token enters an NCC node, check the subnetwork result count.
    /// If the count is 0 (no conjunction matches), create a pass-through token and propagate.
    /// If the count > 0, the token is blocked (do nothing).
    fn ncc_left_activate(&mut self, ncc_node_id: NodeId, parent_token_id: TokenId) {
        let Some(ncc_node) = self.beta.get_node(ncc_node_id) else {
            return;
        };

        let (beta_memory_id, ncc_memory_id, children) = match ncc_node {
            BetaNode::Ncc {
                memory,
                ncc_memory,
                children,
                ..
            } => (*memory, *ncc_memory, children.clone()),
            _ => return,
        };

        // A completed queued result already prevents this new left match.
        // Deferring the pass-through avoids activations that CLIPS never makes.
        if let Some(pending) = self
            .pending_ncc_results
            .as_mut()
            .and_then(|batch| batch.parents.get_mut(&(ncc_node_id, parent_token_id)))
        {
            pending.deferred_left = true;
            return;
        }
        // Check result count for this parent token
        let Some(ncc_mem) = self.beta.get_ncc_memory(ncc_memory_id) else {
            return;
        };

        let result_count = ncc_mem.result_count(parent_token_id);

        if result_count == 0 && ncc_mem.get_passthrough(parent_token_id).is_none() {
            // No subnetwork results → unblocked. Create pass-through and propagate.
            let Some(parent_token) = self.token_store.get(parent_token_id) else {
                return;
            };
            let parent_bindings = parent_token.bindings.clone();

            let Some(pt_id) = self.store_passthrough(
                ncc_node_id,
                beta_memory_id,
                parent_token_id,
                parent_bindings,
            ) else {
                return;
            };

            // Track as unblocked
            if let Some(ncc_mem) = self.beta.get_ncc_memory_mut(ncc_memory_id) {
                ncc_mem.set_unblocked(parent_token_id, pt_id);
            }

            // Propagate to children
            self.propagate_token(pt_id, &children);
        }
        // If result_count > 0, the token is blocked (no action needed)
    }

    /// Handle a subnetwork result reaching the NCC partner.
    ///
    /// Increment the result count for the corresponding owner token.
    /// If count went from 0→1, retract the NCC node's pass-through.
    fn ncc_partner_receive_result(&mut self, partner_node_id: NodeId, result_token_id: TokenId) {
        if self.pending_ncc_results.is_some() {
            let Some(BetaNode::NccPartner { ncc_node, .. }) = self.beta.get_node(partner_node_id)
            else {
                return;
            };
            let ncc = *ncc_node;
            let Some(parent) = self.find_ncc_owner_parent_token(ncc, result_token_id) else {
                return;
            };
            if let Some(pending) = self.pending_ncc_results.as_mut() {
                pending.results.push(PendingNccResult {
                    partner: partner_node_id,
                    result: result_token_id,
                    ncc,
                    parent,
                });
                pending.parents.entry((ncc, parent)).or_default().results += 1;
            }
            return;
        }
        self.ncc_partner_apply_result(partner_node_id, result_token_id, None);
    }

    fn flush_ncc_result_batch(&mut self) {
        self.drain_ncc_results();
        debug_assert!(self
            .pending_ncc_results
            .as_ref()
            .unwrap()
            .parents
            .is_empty());
        self.pending_ncc_results = None;
    }

    fn drain_ncc_results(&mut self) {
        loop {
            let pending = std::mem::take(
                &mut self
                    .pending_ncc_results
                    .as_mut()
                    .expect("active NCC batch")
                    .results,
            );
            if pending.is_empty() {
                return;
            }
            let mut groups = rustc_hash::FxHashMap::default();
            let mut ordered = Vec::with_capacity(pending.len());
            for &event in &pending {
                let rank = match self.beta.get_node(event.ncc) {
                    Some(BetaNode::Ncc { parent: owner, .. }) => self
                        .find_memory_for_node(*owner)
                        .and_then(|memory| self.beta.get_memory(memory))
                        .and_then(|memory| memory.ncc_parent_rank(event.parent)),
                    _ => None,
                };
                let next_group = groups.len();
                let group = *groups.entry(event.partner).or_insert(next_group);
                ordered.push((group, std::cmp::Reverse(rank), event));
            }
            // Only blocker attachment follows outer-memory order. Preserve
            // result delivery itself: nested double negation also emits positive
            // existential matches, whose activation chronology is independent.
            ordered.sort_by_key(|&(group, rank, _)| (group, rank));
            for (_, rank, event) in ordered {
                let key = (event.ncc, event.parent);
                let unblocked = match self.beta.get_node(event.ncc) {
                    Some(BetaNode::Ncc { ncc_memory, .. }) => self
                        .beta
                        .get_ncc_memory(*ncc_memory)
                        .is_some_and(|memory| memory.result_count(event.parent) == 0),
                    _ => false,
                };
                if rank.0.is_some()
                    && unblocked
                    && !self
                        .pending_ncc_results
                        .as_ref()
                        .unwrap()
                        .reserved_orders
                        .contains_key(&key)
                {
                    let order = self.allocate_block_order();
                    self.pending_ncc_results
                        .as_mut()
                        .unwrap()
                        .reserved_orders
                        .insert(key, order);
                }
            }
            for event in pending {
                // Earlier notifications can retract a later result or owner.
                if self.token_store.get(event.result).is_some() {
                    // Consume once: a nested unblock/reblock needs fresh
                    // chronology rather than reusing the first attachment.
                    let order = self
                        .pending_ncc_results
                        .as_mut()
                        .unwrap()
                        .reserved_orders
                        .remove(&(event.ncc, event.parent));
                    self.ncc_partner_apply_result(event.partner, event.result, order);
                }
                let key = (event.ncc, event.parent);
                let parents = &mut self
                    .pending_ncc_results
                    .as_mut()
                    .expect("active NCC batch")
                    .parents;
                let parent = parents.get_mut(&key).expect("queued NCC parent");
                parent.results -= 1;
                if parent.results == 0 {
                    let deferred = parents.remove(&key).unwrap().deferred_left;
                    if deferred {
                        self.ncc_left_activate(event.ncc, event.parent);
                    }
                }
                // Blocking a nested NCC may complete another subnetwork. Like
                // CLIPS's depth-first propagation, settle those notifications
                // as their own batch before this batch's next event, so a
                // shallower sibling chain cannot overtake a deeper one.
                let batch = self.pending_ncc_results.as_mut().expect("active NCC batch");
                if !batch.results.is_empty() {
                    let reserved = std::mem::take(&mut batch.reserved_orders);
                    batch.suspended_reserved.push(reserved);
                    self.drain_ncc_results();
                    let batch = self.pending_ncc_results.as_mut().expect("active NCC batch");
                    batch.reserved_orders = batch
                        .suspended_reserved
                        .pop()
                        .expect("suspended NCC reservations");
                }
            }
            self.pending_ncc_results
                .as_mut()
                .unwrap()
                .reserved_orders
                .clear();
        }
    }

    fn ncc_partner_apply_result(
        &mut self,
        partner_node_id: NodeId,
        result_token_id: TokenId,
        reserved_order: Option<u64>,
    ) {
        let Some(partner_node) = self.beta.get_node(partner_node_id) else {
            return;
        };

        let (ncc_node_id, ncc_memory_id) = match partner_node {
            BetaNode::NccPartner {
                ncc_node,
                ncc_memory,
                ..
            } => (*ncc_node, *ncc_memory),
            _ => return,
        };

        // Find the NCC parent token traced through the subnetwork token chain.
        let Some(parent_token_id) = self.find_ncc_owner_parent_token(ncc_node_id, result_token_id)
        else {
            return;
        };

        let order = if self
            .beta
            .get_ncc_memory(ncc_memory_id)
            .is_some_and(|memory| memory.result_count(parent_token_id) == 0)
        {
            reserved_order.unwrap_or_else(|| self.allocate_block_order())
        } else {
            0
        };
        let (old_count, new_count) = {
            let Some(ncc_mem) = self.beta.get_ncc_memory_mut(ncc_memory_id) else {
                return;
            };
            ncc_mem.add_result(parent_token_id, result_token_id, order)
        };

        if old_count == 0 && new_count == 1 {
            // First subnetwork result for this parent: block by retracting pass-through.
            let beta_memory_id = match self.beta.get_node(ncc_node_id) {
                Some(BetaNode::Ncc { memory, .. }) => *memory,
                _ => return,
            };

            let passthrough_id = self
                .beta
                .get_ncc_memory_mut(ncc_memory_id)
                .and_then(|mem| mem.remove_unblocked(parent_token_id));
            if let Some(pt_id) = passthrough_id {
                // The NCC's own pass-through is not tracked as an NCC subnetwork result,
                // so cascade cleanup finds no corresponding result support here.
                self.retract_token_cascade(pt_id, beta_memory_id);
            }
        }
    }

    /// Walk a subnetwork result token's ancestry to find the NCC parent token.
    ///
    /// The sought token is the first ancestor whose owner node is the NCC node's parent.
    fn find_ncc_owner_parent_token(
        &self,
        ncc_node_id: NodeId,
        result_token_id: TokenId,
    ) -> Option<TokenId> {
        let ncc_parent_node = match self.beta.get_node(ncc_node_id)? {
            BetaNode::Ncc { parent, .. } => *parent,
            _ => return None,
        };

        let mut current = result_token_id;
        loop {
            let token = self.token_store.get(current)?;
            let parent_token_id = token.parent?;
            let parent_token = self.token_store.get(parent_token_id)?;
            if parent_token.owner_node == ncc_parent_node {
                return Some(parent_token_id);
            }
            current = parent_token_id;
        }
    }

    /// Remove every affected result support before settling primary blockers.
    /// Shared subnetwork results notify all their partner memories.
    pub(crate) fn collect_ncc_result_retractions(
        &mut self,
        removed: &[(TokenId, Token)],
    ) -> Vec<NccResultRetraction> {
        let mut transitions = Vec::new();
        if self.beta.ncc_memories.is_empty() {
            return transitions;
        }
        for (result, token) in removed {
            let partners: SmallVec<[_; 2]> = self
                .beta
                .get_node(token.owner_node)
                .and_then(BetaNode::child_nodes)
                .into_iter()
                .flat_map(|children| children.iter())
                .filter_map(|child| match self.beta.get_node(*child) {
                    Some(BetaNode::NccPartner {
                        ncc_memory,
                        ncc_node,
                        ..
                    }) => Some((*ncc_memory, *ncc_node)),
                    _ => None,
                })
                .collect();
            for (memory, node) in partners {
                let Some(ncc) = self.beta.get_ncc_memory_mut(memory) else {
                    continue;
                };
                let Some(parent) = ncc.result_owner.get(result).copied() else {
                    continue;
                };
                if ncc.primary_result.get(&parent) == Some(result) {
                    transitions.push(NccResultRetraction {
                        order: ncc.block_order[&parent],
                        memory,
                        node,
                        parent,
                        result: *result,
                    });
                }
                ncc.remove_result_support(*result);
            }
        }
        transitions
    }

    /// Migrate a removed primary onto its oldest surviving result, or unblock.
    pub(crate) fn apply_ncc_result_retraction(&mut self, transition: NccResultRetraction) {
        let NccResultRetraction {
            memory: ncc_memory_id,
            node: ncc_node_id,
            parent: parent_token_id,
            result,
            ..
        } = transition;
        let Some(ncc) = self.beta.get_ncc_memory(ncc_memory_id) else {
            return;
        };
        // Earlier transitions may delete this parent or establish new support.
        if ncc.primary_result.get(&parent_token_id) != Some(&result) {
            return;
        }
        if self.token_store.get(parent_token_id).is_none() {
            self.beta
                .get_ncc_memory_mut(ncc_memory_id)
                .unwrap()
                .remove_parent_token(parent_token_id);
            return;
        }
        let order = if ncc.result_count(parent_token_id) > 0 {
            self.allocate_block_order()
        } else {
            0
        };
        if self
            .beta
            .get_ncc_memory_mut(ncc_memory_id)
            .unwrap()
            .reassign_primary(parent_token_id, order)
        {
            return;
        }
        // The token has yet to reach this NCC, which will decide then.
        if self.unprimed.contains(&ncc_node_id) {
            return;
        }
        // Pending replacement results suppress pass-through creation here too,
        // including when a nested NCC removes the current primary mid-batch.
        self.ncc_left_activate(ncc_node_id, parent_token_id);
    }

    /// Perform an exists left activation.
    ///
    /// When a parent token enters an exists node, check all facts in the alpha memory
    /// for support. If any match (count > 0), create a pass-through token and propagate.
    fn exists_left_activate(&mut self, exists_node_id: NodeId, parent_token_id: TokenId) {
        let Some(exists_node) = self.beta.get_node(exists_node_id) else {
            return;
        };
        if exists_node.search().is_some() {
            self.search_left(exists_node_id, parent_token_id);
            return;
        }

        let (sequence, pattern) = match exists_node {
            BetaNode::Exists {
                sequence, pattern, ..
            } => (sequence.clone(), *pattern),
            _ => return,
        };

        let (alpha_memory_id, tests, beta_memory_id, exists_memory_id, children) = match exists_node
        {
            BetaNode::Exists {
                alpha_memory,
                tests,
                memory,
                exists_memory,
                children,
                ..
            } => (
                *alpha_memory,
                tests.clone(),
                *memory,
                *exists_memory,
                children.clone(),
            ),
            _ => return,
        };

        // Get parent token for join test evaluation
        let Some(parent_token) = self.token_store.get(parent_token_id) else {
            return;
        };
        let parent_bindings = parent_token.bindings.clone();

        // Check candidate facts in the alpha memory for support (indexed when possible)
        let Some(alpha_memory) = self.alpha.get_memory(alpha_memory_id) else {
            return;
        };
        let mut fact_ids = collect_candidate_facts(
            alpha_memory,
            indexable_tests(&tests, sequence.as_deref()),
            &parent_bindings,
        );

        if self.awaits_arrival(pattern, fact_ids.last()) {
            fact_ids.pop();
        }

        let mut supporting_facts = Vec::new();
        for fact_id in fact_ids {
            let Some(fact_entry) = self.host.facts().get(fact_id) else {
                continue;
            };
            let fact = &fact_entry.fact;

            // Re-get parent token (for borrow checker safety)
            let Some(parent_token) = self.token_store.get(parent_token_id) else {
                return;
            };

            if evaluate_pattern(fact, parent_token, &tests, sequence.as_deref())
                && !self.defer_first_split(exists_node_id, parent_token_id, fact_id)
            {
                supporting_facts.push(fact_id);
            }
        }

        // Record support in exists memory
        if !self.admits_listed_facts(supporting_facts.len(), |beta| {
            Some(
                beta.get_exists_memory(exists_memory_id)?
                    .support_count(parent_token_id),
            )
        }) {
            return;
        }
        if let Some(exists_mem) = self.beta.get_exists_memory_mut(exists_memory_id) {
            for &fact_id in &supporting_facts {
                exists_mem.add_support(parent_token_id, fact_id);
            }
        }

        if !supporting_facts.is_empty() {
            // Has support → satisfied. Create pass-through token and propagate.
            let Some(pt_id) = self.store_passthrough(
                exists_node_id,
                beta_memory_id,
                parent_token_id,
                parent_bindings,
            ) else {
                return;
            };

            // Track as satisfied
            if let Some(exists_mem) = self.beta.get_exists_memory_mut(exists_memory_id) {
                exists_mem.set_satisfied(parent_token_id, pt_id);
            }

            // Propagate to children
            self.propagate_token(pt_id, &children);
        }
        // If no supporting facts, the token is not propagated
    }

    /// Perform an exists right activation: every parent that the new fact
    /// matches gains its support.
    fn exists_right_activate(
        &mut self,
        exists_node_id: NodeId,
        parents: &[TokenId],
        fact_id: FactId,
    ) {
        for parent_token_id in self.matching_parents(exists_node_id, parents, fact_id) {
            self.support_parent(exists_node_id, parent_token_id, fact_id);
        }
    }

    /// Add the support of a matching fact to a parent. The first support
    /// creates the parent's pass-through token and propagates it.
    fn support_parent(
        &mut self,
        exists_node_id: NodeId,
        parent_token_id: TokenId,
        fact_id: FactId,
    ) {
        let Some(BetaNode::Exists { exists_memory, .. }) = self.beta.get_node(exists_node_id)
        else {
            return;
        };
        let exists_memory_id = *exists_memory;
        // An earlier parent's propagation can remove a later one.
        if self.token_store.get(parent_token_id).is_none() || !self.admits_listed_facts(1, |_| None)
        {
            return;
        }
        let Some(exists_mem) = self.beta.get_exists_memory_mut(exists_memory_id) else {
            return;
        };
        let old_count = exists_mem.support_count(parent_token_id);
        let new_count = exists_mem.add_support(parent_token_id, fact_id);
        if old_count > 0 || new_count == 0 {
            return;
        }

        // Support count went 0→1: create pass-through and propagate
        let Some(BetaNode::Exists {
            memory, children, ..
        }) = self.beta.get_node(exists_node_id)
        else {
            return;
        };
        let (beta_memory_id, children) = (*memory, children.clone());
        let Some(parent_token) = self.token_store.get(parent_token_id) else {
            return;
        };
        let parent_bindings = parent_token.bindings.clone();
        let Some(pt_id) = self.store_passthrough(
            exists_node_id,
            beta_memory_id,
            parent_token_id,
            parent_bindings,
        ) else {
            return;
        };

        // Track as satisfied
        if let Some(exists_mem) = self.beta.get_exists_memory_mut(exists_memory_id) {
            exists_mem.set_satisfied(parent_token_id, pt_id);
        }

        // Propagate to children
        self.propagate_token(pt_id, &children);
    }

    /// Withdraw a retracted fact's support for a parent. Without any support
    /// left, the parent's pass-through token goes too.
    fn apply_exists_retraction(
        &mut self,
        exists_node_id: NodeId,
        parent_token_id: TokenId,
        fact_id: FactId,
    ) {
        let Some(BetaNode::Exists {
            exists_memory,
            memory,
            ..
        }) = self.beta.get_node(exists_node_id)
        else {
            return;
        };
        let (exists_memory_id, beta_memory_id) = (*exists_memory, *memory);
        if self.search_next(exists_node_id, parent_token_id, fact_id) {
            return;
        }
        let Some(exists_mem) = self.beta.get_exists_memory_mut(exists_memory_id) else {
            return;
        };
        let (new_count, was_removed) = exists_mem.remove_support(parent_token_id, fact_id);
        if !was_removed {
            return;
        }
        // Support count went N→0: retract pass-through
        let passthrough = (new_count == 0)
            .then(|| exists_mem.remove_satisfied(parent_token_id))
            .flatten();
        self.release_listed_facts(1);
        if let Some(passthrough_id) = passthrough {
            self.retract_token_cascade(passthrough_id, beta_memory_id);
        }
    }

    /// Propagate a token to child nodes, depth first.
    ///
    /// For terminal nodes, creates activations.
    /// For join nodes, stores the token in the join's memory (already done in `right_activate`).
    /// For test CEs, asks the host and continues with a passing match at once.
    fn propagate_token(&mut self, token_id: TokenId, children: &[NodeId]) {
        ferric_span!(trace_span, "rete_propagate", token = ?token_id);
        self.beta.ensure_ncc_entry_wait_index();
        // Child arrays retain attachment order; CLIPS links new successors at
        // the head, so every propagation visits them newest first.
        //
        // CLIPS visits an NCC behind its parent's newest successor when
        // linked, which precedes a shared subnetwork entry from an older rule.
        // A top-level NCC keeps that position: a transient pass-through there
        // only adds and removes new activations. A nested NCC's pass-through is
        // a result for the enclosing NCC, so deciding before its own subnetwork
        // has seen the token would retract and recreate the enclosing match,
        // refiring it. Such an NCC waits until its not-yet-visited entry has
        // run. A pure double negation whose nested NCC is waiting, as
        // `(exists (and ...))` over a shared entry lowers, waits for that
        // nested NCC: admitting the token first would make a transient
        // activation (and auto-focus push) that CLIPS never makes. An NCC with
        // more conditions after its nested NCC keeps CLIPS's transient
        // admission and does not wait.
        // The maps are built only once such an NCC is met, keeping each child
        // visit O(1).
        let mut positions: Option<rustc_hash::FxHashMap<NodeId, usize>> = None;
        let mut postponed: Option<rustc_hash::FxHashMap<NodeId, SmallVec<[NodeId; 2]>>> = None;
        let mut waiting: Option<rustc_hash::FxHashSet<NodeId>> = None;
        for (index, &child_id) in children.iter().enumerate().rev() {
            if let Some(wait) = self.beta.ncc_entry_wait_for(child_id) {
                let entry_waiting = waiting.as_ref().is_some_and(|w| w.contains(&wait.entry));
                let entry_unvisited = wait.nested
                    && positions
                        .get_or_insert_with(|| {
                            children
                                .iter()
                                .enumerate()
                                .map(|(position, &child)| (child, position))
                                .collect()
                        })
                        .get(&wait.entry)
                        .is_some_and(|&position| position < index);
                if entry_waiting || entry_unvisited {
                    postponed
                        .get_or_insert_with(rustc_hash::FxHashMap::default)
                        .entry(wait.entry)
                        .or_default()
                        .push(child_id);
                    waiting
                        .get_or_insert_with(rustc_hash::FxHashSet::default)
                        .insert(child_id);
                    continue;
                }
            }
            self.propagate_to_child(token_id, child_id);
            // A released NCC can itself be the entry another NCC waits for
            // (`(exists (exists ...))`, `(exists (and ...))`), so release
            // transitively, depth first, keeping each waiting list's order.
            // Every entry is removed once, so the extra work stays
            // proportional to the postponed NCCs.
            if let Some(released) = postponed.as_mut().and_then(|p| p.remove(&child_id)) {
                let mut ready: SmallVec<[NodeId; 4]> = released.into_iter().rev().collect();
                while let Some(ncc) = ready.pop() {
                    if let Some(waiting) = waiting.as_mut() {
                        waiting.remove(&ncc);
                    }
                    self.propagate_to_child(token_id, ncc);
                    if let Some(next) = postponed.as_mut().and_then(|p| p.remove(&ncc)) {
                        ready.extend(next.into_iter().rev());
                    }
                }
            }
        }
        debug_assert!(
            !postponed.as_ref().is_some_and(|p| !p.is_empty()),
            "every postponed NCC must be released after its entry"
        );
    }

    /// Evaluate a test CE for one partial match.
    ///
    /// A passing match gets a factless pass-through token owned by the
    /// predicate node, returned with the node's children. A failing one leaves
    /// nothing behind. Kept out of line so that the evaluation's locals do not
    /// take native stack below every propagation step.
    #[inline(never)]
    fn evaluate_predicate(
        &mut self,
        node: NodeId,
        parent_token: TokenId,
    ) -> Option<(TokenId, Arc<[NodeId]>)> {
        let BetaNode::Predicate {
            rule,
            condition_index,
            memory,
            children,
            ..
        } = self.beta.get_node(node)?
        else {
            return None;
        };
        let (rule, condition_index, memory) = (*rule, *condition_index, *memory);
        let children = children.clone();
        let token = self.token_store.get(parent_token)?.clone();
        let outcome = self.host.test(PredicateMatch {
            rule,
            condition_index,
            parent_token: Some(parent_token),
            walked: None,
            token: &token,
        });
        if !outcome.passed() {
            return None;
        }
        let token = self.store_passthrough(node, memory, parent_token, token.bindings)?;
        Some((token, children))
    }

    fn propagate_to_child(&mut self, token_id: TokenId, child_id: NodeId) {
        let Some(child_node) = self.beta.get_node(child_id) else {
            return;
        };

        match child_node {
            BetaNode::Terminal {
                rule,
                salience,
                complexity,
                ..
            } => {
                let (rule, salience, complexity) = (*rule, *salience, *complexity);
                if self.disabled_rules.contains(&rule) {
                    return;
                }
                // Create activation (guard: skip if the token was concurrently removed)
                if self.token_store.get(token_id).is_none() || !self.admits_partial_match() {
                    return;
                }

                let recency = self
                    .activation_recency(token_id, self.host.facts())
                    .expect("live terminal token has a valid outer CE basis");
                let timestamp = recency
                    .iter()
                    .filter_map(|tag| tag.timestamp())
                    .max()
                    .unwrap_or(Timestamp::ZERO);

                let activation = Activation {
                    id: ActivationId::default(), // Will be set by agenda.add()
                    rule,
                    token: token_id,
                    salience,
                    complexity,
                    timestamp,
                    activation_seq: ActivationSeq::ZERO, // Will be set by agenda.add()
                    recency,
                };

                let act_id = self.agenda.add(activation);
                self.new_activations.push(act_id);
                if !self.auto_focus_rules.is_empty() && self.auto_focus_rules.contains(&rule) {
                    self.host.auto_focus(rule);
                }
            }
            BetaNode::Join { .. } => {
                // Perform left activation: token enters as parent for this join
                self.left_activate(child_id, token_id);
            }
            BetaNode::Predicate { .. } => {
                // Evaluate the test CE now: a passing match continues before
                // any later sibling sees this token.
                if let Some((passed, children)) = self.evaluate_predicate(child_id, token_id) {
                    self.propagate_token(passed, &children);
                }
            }
            BetaNode::Negative { .. } => {
                // Perform negative left activation: token enters as parent for
                // this negative node. It will be blocked or allowed through.
                self.negative_left_activate(child_id, token_id);
            }
            BetaNode::Ncc { .. } => {
                // Perform NCC left activation: token enters as parent for
                // this NCC node. If the subnetwork has no results, it propagates.
                self.ncc_left_activate(child_id, token_id);
            }
            BetaNode::NccPartner { .. } => {
                // NCC partner nodes receive tokens from subnetwork joins.
                // Signal the NCC node about this result.
                self.ncc_partner_receive_result(child_id, token_id);
            }
            BetaNode::Exists { .. } => {
                // Perform exists left activation: token enters as parent for
                // this exists node. If alpha memory has supporting facts, it propagates.
                self.exists_left_activate(child_id, token_id);
            }
            BetaNode::Root { .. } => {
                // Root nodes shouldn't be children.
            }
        }
    }
}

impl Default for ReteNetwork {
    fn default() -> Self {
        Self::new()
    }
}

/// Collect fact IDs from alpha memory, using an indexed lookup when possible.
///
/// If the join tests include an equality test and the parent token has a bound
/// value for the corresponding variable, performs an O(1) hash lookup instead
/// of scanning all facts. Falls back to a full scan otherwise.
/// Minimum alpha memory size before indexed lookup beats a linear scan.
/// Below this threshold, the hash computation overhead exceeds the savings.
const INDEX_SCAN_THRESHOLD: usize = 16;

pub(crate) fn collect_candidate_facts(
    alpha_memory: &AlphaMemory,
    mut index_tests: impl Iterator<Item = (SlotIndex, VarId)>,
    parent_bindings: &BindingSet,
) -> SmallVec<[FactId; 8]> {
    if alpha_memory.len() >= INDEX_SCAN_THRESHOLD {
        if let Some((alpha_slot, beta_var)) = index_tests.next() {
            if alpha_memory.is_slot_indexed(alpha_slot) {
                if let Some(bound_value) = parent_bindings.get(beta_var) {
                    if let Some(key) = AtomKey::from_value(bound_value) {
                        return alpha_memory
                            .lookup_by_slot(alpha_slot, &key)
                            .map(Iterator::collect)
                            .unwrap_or_default();
                    }
                }
            }
        }
    }
    alpha_memory.iter().collect()
}

/// Collect parent token IDs from beta memory, using an indexed lookup when possible.
///
/// Mirror of `collect_candidate_facts` for the beta (token) side. If the join tests
/// include an equality test on a variable that is indexed in the parent beta memory,
/// and the incoming fact has a value for the corresponding alpha slot, performs an
/// O(1) hash lookup instead of scanning all parent tokens.
fn collect_candidate_parent_tokens(
    parent_memory: &BetaMemory,
    mut index_tests: impl Iterator<Item = (SlotIndex, VarId)>,
    fact: &Fact,
) -> SmallVec<[TokenId; 8]> {
    if parent_memory.len() >= INDEX_SCAN_THRESHOLD {
        if let Some((alpha_slot, beta_var)) = index_tests.next() {
            if parent_memory.is_var_indexed(beta_var) {
                if let Some(fact_value) = get_slot_value(fact, alpha_slot) {
                    if let Some(key) = AtomKey::from_value(fact_value) {
                        return parent_memory
                            .lookup_by_var(beta_var, &key)
                            .map(|tokens| tokens.iter().rev().copied().collect())
                            .unwrap_or_default();
                    }
                }
            }
        }
    }
    parent_memory.iter().collect()
}

/// Returns `true` if all tests pass, `false` otherwise.
///
/// If `token` is `None`, treats this as a root-level match (no bindings to check).
pub(crate) fn evaluate_join(fact: &Fact, token: Option<&Token>, tests: &[JoinTest]) -> bool {
    check_join(fact, token, tests).passed()
}

/// Evaluate join tests as [`evaluate_join`] does, telling an error from a test
/// that fails.
pub(crate) fn check_join(fact: &Fact, token: Option<&Token>, tests: &[JoinTest]) -> TestOutcome {
    check_join_fields(
        |slot| get_slot_value(fact, slot),
        token.map(|token| &token.bindings),
        tests,
    )
}

/// Join tests against fields read through `field`, such as a split view.
pub(crate) fn evaluate_join_fields<'v>(
    field: impl Fn(SlotIndex) -> Option<&'v Value>,
    bindings: Option<&BindingSet>,
    tests: &[JoinTest],
) -> bool {
    check_join_fields(field, bindings, tests).passed()
}

/// The outcome of the first join test that does not pass.
fn check_join_fields<'v>(
    field: impl Fn(SlotIndex) -> Option<&'v Value>,
    bindings: Option<&BindingSet>,
    tests: &[JoinTest],
) -> TestOutcome {
    for test in tests {
        let Some(fact_value) = field(test.alpha_slot) else {
            return TestOutcome::Fail;
        };

        let Some(token_value) = bindings.and_then(|bindings| bindings.get(test.beta_var)) else {
            return TestOutcome::Fail;
        };

        let outcome = match test.test_type {
            JoinTestType::Equal => values_join_eq(fact_value, token_value)
                .unwrap_or(false)
                .into(),
            JoinTestType::NotEqual => values_join_eq(fact_value, token_value)
                .is_some_and(|eq| !eq)
                .into(),
            JoinTestType::Compare(comparison) => comparison.evaluate(fact_value, token_value),
        };

        if !outcome.passed() {
            return outcome;
        }
    }

    TestOutcome::Pass
}

/// Equality keys as physical fact selectors paired with their beta variables.
/// In a sequence pattern only fields with a fixed physical position qualify:
/// ordered single fields before the first capture and scalar template slots
/// (see `SequencePattern::physical_selector`). Captures and shifted fields
/// are evaluated against each projected match instead. So are tests after one
/// that can be an error, which an index must not hide.
/// Use this same selection when requesting indexes and collecting candidates.
pub(crate) fn indexable_tests<'a>(
    tests: &'a [JoinTest],
    sequence: Option<&'a SequencePattern>,
) -> impl Iterator<Item = (SlotIndex, VarId)> + 'a {
    let certain = tests.iter().take_while(|test| !test.test_type.can_err());
    certain.filter_map(move |test| {
        if test.test_type != JoinTestType::Equal {
            return None;
        }
        let physical = sequence.map_or(Some(test.alpha_slot), |sequence| {
            sequence.physical_selector(test.alpha_slot)
        })?;
        Some((physical, test.beta_var))
    })
}

/// Whether `fact` matches `token` through the join tests, or through some
/// split when the pattern has a sequence plan. Inlined so that the scans of
/// negative and exists nodes over scalar patterns stay a direct join test.
#[inline]
pub(crate) fn evaluate_pattern(
    fact: &Fact,
    token: &Token,
    tests: &[JoinTest],
    sequence: Option<&SequencePattern>,
) -> bool {
    match sequence {
        Some(sequence) => any_split_matches(fact, token, tests, sequence),
        None => evaluate_join(fact, Some(token), tests),
    }
}

/// Join predicates read one logical field and an immutable parent binding.
/// Select the tests of fields placed since the previous readiness boundary; the
/// complete fallback includes invalid selectors, so that they still fail.
#[inline]
pub(crate) fn ready_join_tests<'t>(
    split: &SplitView<'_>,
    checked: usize,
    complete: bool,
    tests: &'t [JoinTest],
) -> impl Iterator<Item = &'t JoinTest> {
    let placed = split.placed_fields();
    tests.iter().filter(move |test| {
        let (SlotIndex::Ordered(index) | SlotIndex::Template(index)) = test.alpha_slot;
        let need = index.saturating_add(1);
        need > checked && (need <= placed || complete)
    })
}

/// Whether the join tests that became ready accept this prefix of a split.
fn sequence_join_prefix_matches(
    split: &SplitView<'_>,
    checked: usize,
    complete: bool,
    bindings: &BindingSet,
    tests: &[JoinTest],
) -> bool {
    ready_join_tests(split, checked, complete, tests)
        .all(|test| split_join_test_matches(split, bindings, test))
}

/// Whether one ready join test accepts a split. Snapshot validation prunes with
/// the same ready tests, one at a time, to charge for each.
#[inline]
pub(crate) fn split_join_test_matches(
    split: &SplitView<'_>,
    bindings: &BindingSet,
    test: &JoinTest,
) -> bool {
    check_split_join_test(split, bindings, test).passed()
}

/// Evaluate join tests on a split up to the first one that does not pass.
pub(crate) fn check_split_join(
    split: &SplitView<'_>,
    bindings: &BindingSet,
    tests: &[JoinTest],
) -> TestOutcome {
    tests
        .iter()
        .map(|test| check_split_join_test(split, bindings, test))
        .find(|outcome| !outcome.passed())
        .unwrap_or(TestOutcome::Pass)
}

fn check_split_join_test(
    split: &SplitView<'_>,
    bindings: &BindingSet,
    test: &JoinTest,
) -> TestOutcome {
    // Compare a capture in place: copying every candidate capture would
    // make a search that later rejects the split quadratic in its length.
    if let Some(values) = split.capture(test.alpha_slot) {
        return bindings
            .get(test.beta_var)
            .map_or(TestOutcome::Fail, |token| {
                check_capture_join(values, token, test.test_type)
            });
    }
    check_join_fields(
        |slot| split.get(slot),
        Some(bindings),
        std::slice::from_ref(test),
    )
}

#[inline(never)]
fn any_split_matches(
    fact: &Fact,
    token: &Token,
    tests: &[JoinTest],
    sequence: &SequencePattern,
) -> bool {
    first_split(fact, token, tests, sequence).is_some()
}

/// The capture lengths of the first split of `fact` that matches `token`.
fn first_split(
    fact: &Fact,
    token: &Token,
    tests: &[JoinTest],
    sequence: &SequencePattern,
) -> Option<SplitLengths> {
    match sequence.search_with_prefix(
        fact,
        &mut |split, checked, complete| {
            sequence_join_prefix_matches(split, checked, complete, &token.bindings, tests)
        },
        &mut |event| match event {
            SplitEvent::Match(split) => ControlFlow::Break(split.lengths.clone()),
            SplitEvent::Step => ControlFlow::Continue(()),
        },
    ) {
        ControlFlow::Break(lengths) => Some(lengths),
        ControlFlow::Continue(()) => None,
    }
}

/// Whether a candidate split passes the plan's constant tests and the join tests.
pub(crate) fn split_matches(
    split: &SplitView<'_>,
    parent_bindings: &BindingSet,
    tests: &[JoinTest],
    sequence: &SequencePattern,
) -> bool {
    sequence.accepts(split)
        && evaluate_join_fields(|slot| split.get(slot), Some(parent_bindings), tests)
}

/// Some of the splits of a fact that match.
#[derive(Default)]
struct SplitMatches {
    /// Bindings and capture lengths, in the order of the search.
    matches: SmallVec<[(BindingSet, SplitLengths); 2]>,
    /// How many to ask for next, or zero if the search found all.
    next: usize,
}

/// Up to `size` of the splits of `fact` that match, behind the match with the
/// capture lengths `after`.
fn sequence_matches(
    fact: &Fact,
    parent_bindings: &BindingSet,
    tests: &[JoinTest],
    bindings: &[(SlotIndex, VarId)],
    sequence: &SequencePattern,
    after: Option<&[usize]>,
    size: usize,
) -> SplitMatches {
    let mut matches = SmallVec::new();
    let search = sequence.search_after(
        fact,
        after,
        &mut |split, checked, complete| {
            sequence_join_prefix_matches(split, checked, complete, parent_bindings, tests)
        },
        &mut |event| {
            if let SplitEvent::Match(split) = event {
                let mut extracted = parent_bindings.clone();
                for &(slot, variable) in bindings {
                    if let Some(value) = split.get(slot) {
                        extracted.set(variable, ValueRef::new(value.clone()));
                    }
                }
                matches.push((extracted, split.lengths.clone()));
                if matches.len() >= size {
                    return ControlFlow::Break(());
                }
            }
            ControlFlow::Continue(())
        },
    );
    // Queued matches stay in proportion to those that entered already.
    let next = if search.is_break() {
        (size * 2).min(SPLIT_BATCH)
    } else {
        0
    };
    SplitMatches { matches, next }
}

/// Equality for join values, including complete multifield slot values.
///
/// Returns `Some(true)` for equal values of the same type, `Some(false)` for
/// unequal values (including cross-type comparisons), and `None` for `Void`.
///
/// Multifields use the same recursive, typed equality as same-fact constraints
/// and the evaluator's `eq`. They are not atom-indexed, so candidate collection
/// falls back to scanning when an equality key is a multifield.
fn values_join_eq(a: &Value, b: &Value) -> Option<bool> {
    match (a, b) {
        (Value::Symbol(a), Value::Symbol(b)) => Some(a == b),
        (Value::InstanceName(a), Value::InstanceName(b)) => Some(a == b),
        (Value::Integer(a), Value::Integer(b)) => Some(a == b),
        (Value::Float(a), Value::Float(b)) => Some(a.to_bits() == b.to_bits()),
        (Value::String(a), Value::String(b)) => Some(a == b),
        (Value::ExternalAddress(a), Value::ExternalAddress(b)) => Some(a == b),
        (Value::FactAddress(a), Value::FactAddress(b)) => Some(a == b),
        (Value::Multifield(_), Value::Multifield(_)) => Some(a.structural_eq(b)),
        // Void is an internal placeholder, not a comparable join value.
        (Value::Void, _) | (_, Value::Void) => None,
        // Cross-type comparisons → definitively not equal
        _ => Some(false),
    }
}

/// A join test against the borrowed values of a capture, with the result
/// `evaluate_join_fields` gives for the copied multifield: equality is
/// [`values_join_eq`] on multifields, and a [`Comparison`](crate::Comparison)
/// takes a multifield for a value that is no number.
fn check_capture_join(values: &[Value], token: &Value, test_type: JoinTestType) -> TestOutcome {
    let same = || match token {
        Value::Multifield(bound) => {
            values.len() == bound.len()
                && values
                    .iter()
                    .zip(bound.iter())
                    .all(|(value, bound)| value.structural_eq(bound))
        }
        _ => false,
    };
    match test_type {
        JoinTestType::Equal => same().into(),
        JoinTestType::NotEqual => (!matches!(token, Value::Void) && !same()).into(),
        JoinTestType::Compare(comparison) => comparison.evaluate_multifield(token),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alpha::{AlphaEntryType, ConstantTest, ConstantTestType, SlotIndex};
    use crate::beta::{RuleId, Salience};
    use crate::comparison::{Comparison, ComparisonOp};
    use crate::string::FerricString;
    use crate::symbol::{Symbol, SymbolTable};
    use crate::value::Value;
    use proptest::prelude::*;
    use smallvec::smallvec;

    fn make_symbol(table: &mut SymbolTable, s: &str) -> Symbol {
        use crate::encoding::StringEncoding;
        table
            .intern_symbol(s, StringEncoding::Ascii)
            .expect("Failed to intern symbol")
    }

    fn assert_only_root_token(rete: &ReteNetwork) {
        let root = rete.beta.root_id();
        let root_memory = rete
            .beta
            .memory_id_for_node(root)
            .and_then(|memory_id| rete.beta.get_memory(memory_id))
            .expect("root beta memory must exist");
        assert_eq!(root_memory.len(), 1, "root memory must have one token");
        assert_eq!(
            rete.token_store.len(),
            1,
            "only the root token should remain"
        );
        let root_token = rete
            .token_store
            .get(root_memory.iter().next().expect("root token must exist"))
            .expect("root memory token must be stored");
        assert_eq!(root_token.owner_node, root);
        assert!(root_token.fact.is_none());
        assert!(root_token.parent.is_none());
        assert_eq!(root_token.bindings.bound_count(), 0);
    }

    #[test]
    fn rete_assert_simple_fact_no_rules() {
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");
        let fact_id = fact_base.assert_ordered(person, SmallVec::new());
        let fact = fact_base.get(fact_id).expect("Fact should exist");

        let activations = rete.assert_fact(fact_id, &fact.fact, &fact_base);

        assert!(activations.is_empty(), "No rules, so no activations");
        assert!(rete.agenda.is_empty());
    }

    #[test]
    fn rete_simple_single_pattern_rule() {
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");

        // Build a simple rule: (person) => activation
        // Alpha: entry node for (person)
        let entry_type = AlphaEntryType::OrderedRelation(person);
        let entry_node = rete.alpha.create_entry_node(entry_type);
        let alpha_mem_id = rete.alpha.create_memory(entry_node);

        // Beta: root -> join (no tests) -> terminal
        let root_id = rete.beta.root_id();
        let (join_id, _join_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem_id, vec![], vec![]);

        let rule_id = RuleId(1);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join_id, rule_id, Salience::DEFAULT);

        // Assert a person fact
        let fact_id = fact_base.assert_ordered(person, SmallVec::new());
        let fact = fact_base.get(fact_id).expect("Fact should exist");

        let activations = rete.assert_fact(fact_id, &fact.fact, &fact_base);

        assert_eq!(activations.len(), 1, "Should produce one activation");
        assert_eq!(rete.agenda.len(), 1);

        let act = rete.agenda.pop().expect("Should have activation");
        assert_eq!(act.rule, rule_id);
    }

    #[test]
    fn predicate_node_filters_before_terminal_and_tracks_parent_lifecycle() {
        let mut host = test_host::TestHost::default();
        let mut symbol_table = SymbolTable::new();
        let candidate = make_symbol(&mut symbol_table, "candidate");

        let rete = &mut host.rete;
        let entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(candidate));
        let alpha_memory = rete.alpha.create_memory(entry);
        let root = rete.beta.root_id();
        let (join, _) = rete
            .beta
            .create_join_node(root, alpha_memory, vec![], vec![]);
        let rule = RuleId(1);
        let (predicate, predicate_memory) = rete.beta.create_predicate_node(join, rule, 0, false);
        rete.beta
            .create_terminal_node(predicate, rule, Salience::DEFAULT);
        let matches = |host: &test_host::TestHost| {
            host.rete
                .beta
                .get_memory(predicate_memory)
                .expect("predicate memory should exist")
                .len()
        };

        host.failing = vec![(rule, 0)];
        let rejected = host.facts.assert_ordered(candidate, SmallVec::new());
        host.assert(rejected);
        assert_eq!(host.take_tested(), vec![(rule, 0)]);
        assert!(host.rete.agenda.is_empty());
        assert_eq!(matches(&host), 0, "a failing predicate retains no token");
        host.retract(rejected);
        assert_only_root_token(&host.rete);

        host.failing.clear();
        let accepted = host.facts.assert_ordered(candidate, SmallVec::new());
        let activations = host.drive().assert_fact(accepted);
        assert_eq!(host.take_tested(), vec![(rule, 0)], "evaluated again");
        assert_eq!(activations.len(), 1);
        assert_eq!(host.rete.agenda.len(), 1);
        assert_eq!(matches(&host), 1);

        host.retract(accepted);
        assert!(host.rete.agenda.is_empty());
        assert_only_root_token(&host.rete);
    }

    #[test]
    fn predicate_never_passes_without_a_host() {
        let mut rete = ReteNetwork::new();
        let root = rete.beta.root_id();
        let (predicate, _) = rete.beta.create_predicate_node(root, RuleId(1), 0, true);
        rete.beta
            .create_terminal_node(predicate, RuleId(1), Salience::DEFAULT);
        rete.clear_working_memory();
        assert!(rete.agenda.is_empty());
        assert_only_root_token(&rete);
    }

    #[test]
    fn rete_two_pattern_join() {
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");
        let age = make_symbol(&mut symbol_table, "age");
        let alice_val = Value::Symbol(make_symbol(&mut symbol_table, "alice"));

        // Shape of the rule: (person ?x) (age ?x 30) => activation.
        // The hand-built joins carry no join tests and bind no variables, so this
        // test only checks that a two-join chain yields one activation once both
        // facts are present. Variable-binding joins are covered by the compiled
        // pipeline tests in ferric-rules-runtime.

        // Alpha network:
        // Entry for (person ...) -> alpha_mem1
        let entry1 = AlphaEntryType::OrderedRelation(person);
        let entry_node1 = rete.alpha.create_entry_node(entry1);
        let alpha_mem1 = rete.alpha.create_memory(entry_node1);

        // Entry for (age ...) -> constant test (field 1 = 30) -> alpha_mem2
        let entry2 = AlphaEntryType::OrderedRelation(age);
        let entry_node2 = rete.alpha.create_entry_node(entry2);
        let const_test = ConstantTest {
            slot: SlotIndex::Ordered(1),
            test_type: ConstantTestType::Equal(AtomKey::Integer(30)),
        };
        let test_node = rete
            .alpha
            .create_constant_test_node(entry_node2, const_test);
        let alpha_mem2 = rete.alpha.create_memory(test_node);

        // Beta network:
        // root -> join1 (person, no tests) -> join2 (age, test field 0 = ?x) -> terminal

        let root_id = rete.beta.root_id();

        // Join1: (person ...), no join tests.
        let (join1_id, join1_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem1, vec![], vec![]);

        // Join2: (age ... 30), no join tests (the constant test lives in the alpha net).
        let (join2_id, _join2_mem_id) =
            rete.beta
                .create_join_node(join1_id, alpha_mem2, vec![], vec![]);

        let rule_id = RuleId(2);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join2_id, rule_id, Salience::DEFAULT);

        // Assert facts
        let mut person_fields = SmallVec::new();
        person_fields.push(alice_val.clone());
        let person_fact_id = fact_base.assert_ordered(person, person_fields);
        let person_fact = fact_base
            .get(person_fact_id)
            .expect("Fact should exist")
            .fact
            .clone();

        let mut age_fields = SmallVec::new();
        age_fields.push(alice_val.clone());
        age_fields.push(Value::Integer(30));
        let age_fact_id = fact_base.assert_ordered(age, age_fields);
        let age_fact = fact_base
            .get(age_fact_id)
            .expect("Fact should exist")
            .fact
            .clone();

        // Assert person fact — should create token in join1's memory
        let acts1 = rete.assert_fact(person_fact_id, &person_fact, &fact_base);
        assert_eq!(acts1.len(), 0, "No activation yet, waiting for age fact");

        // Verify join1's memory has a token
        if let Some(mem) = rete.beta.get_memory(join1_mem_id) {
            assert_eq!(mem.len(), 1, "Join1 should have one token");
        }

        // Assert age fact — joins with the person token and creates the activation.
        let activations = rete.assert_fact(age_fact_id, &age_fact, &fact_base);

        // With no join tests, the join should succeed and create an activation
        assert_eq!(
            activations.len(),
            1,
            "Should produce one activation after both facts asserted"
        );
    }

    #[test]
    fn rete_retract_removes_activation() {
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");

        // Build a simple rule: (person) => activation
        let entry_type = AlphaEntryType::OrderedRelation(person);
        let entry_node = rete.alpha.create_entry_node(entry_type);
        let alpha_mem_id = rete.alpha.create_memory(entry_node);

        let root_id = rete.beta.root_id();
        let (join_id, _join_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem_id, vec![], vec![]);

        let rule_id = RuleId(1);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join_id, rule_id, Salience::DEFAULT);

        // Assert a fact
        let fact_id = fact_base.assert_ordered(person, SmallVec::new());
        let fact = fact_base.get(fact_id).expect("Fact should exist");

        let activations = rete.assert_fact(fact_id, &fact.fact, &fact_base);
        assert_eq!(activations.len(), 1);
        assert_eq!(rete.agenda.len(), 1);

        // Retract the fact
        let removed = rete.retract_fact(fact_id, &fact.fact, &fact_base);
        assert_eq!(removed.len(), 1, "Should remove one activation");
        assert!(
            rete.agenda.is_empty(),
            "Agenda should be empty after retract"
        );
    }

    #[test]
    fn rete_constant_test_filters() {
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");
        let alice = make_symbol(&mut symbol_table, "alice");
        let bob = make_symbol(&mut symbol_table, "bob");

        // Build rule: (person alice) => activation
        // Only facts with alice in field 0 should match

        let entry_type = AlphaEntryType::OrderedRelation(person);
        let entry_node = rete.alpha.create_entry_node(entry_type);

        let alice_key = AtomKey::Symbol(alice);
        let const_test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(alice_key),
        };
        let test_node = rete.alpha.create_constant_test_node(entry_node, const_test);
        let alpha_mem_id = rete.alpha.create_memory(test_node);

        let root_id = rete.beta.root_id();
        let (join_id, _join_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem_id, vec![], vec![]);

        let rule_id = RuleId(1);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join_id, rule_id, Salience::DEFAULT);

        // Assert (person alice) — should match
        let mut alice_fields = SmallVec::new();
        alice_fields.push(Value::Symbol(alice));
        let alice_fact_id = fact_base.assert_ordered(person, alice_fields);
        let alice_fact = fact_base.get(alice_fact_id).expect("Fact should exist");

        let acts1 = rete.assert_fact(alice_fact_id, &alice_fact.fact, &fact_base);
        assert_eq!(acts1.len(), 1, "Alice fact should produce activation");

        // Assert (person bob) — should not match
        let mut bob_fields = SmallVec::new();
        bob_fields.push(Value::Symbol(bob));
        let bob_fact_id = fact_base.assert_ordered(person, bob_fields);
        let bob_fact = fact_base.get(bob_fact_id).expect("Fact should exist");

        let acts2 = rete.assert_fact(bob_fact_id, &bob_fact.fact, &fact_base);
        assert_eq!(acts2.len(), 0, "Bob fact should not produce activation");

        assert_eq!(rete.agenda.len(), 1, "Only one activation total");
    }

    #[test]
    fn retraction_invariants_after_assert_retract_cycle() {
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");

        // Build a simple rule: (person) => activation
        let entry_type = AlphaEntryType::OrderedRelation(person);
        let entry_node = rete.alpha.create_entry_node(entry_type);
        let alpha_mem_id = rete.alpha.create_memory(entry_node);

        let root_id = rete.beta.root_id();
        let (join_id, _join_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem_id, vec![], vec![]);

        let rule_id = RuleId(1);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join_id, rule_id, Salience::DEFAULT);

        // Assert 3 facts, checking consistency after each
        let mut fact_ids = Vec::new();
        for i in 0..3 {
            let fact_id = fact_base.assert_ordered(person, smallvec![Value::Integer(i)]);
            let fact = fact_base.get(fact_id).expect("Fact should exist");

            rete.assert_fact(fact_id, &fact.fact, &fact_base);
            fact_ids.push(fact_id);

            rete.debug_assert_consistency();
        }

        assert_eq!(rete.agenda.len(), 3);

        // Retract 1 fact
        let retract_id = fact_ids[1];
        let retract_fact = fact_base
            .get(retract_id)
            .expect("Fact should exist")
            .fact
            .clone();
        fact_base.retract(retract_id);
        rete.retract_fact(retract_id, &retract_fact, &fact_base);

        rete.debug_assert_consistency();
        assert_eq!(rete.agenda.len(), 2);

        // Assert 1 more fact
        let fact_id = fact_base.assert_ordered(person, smallvec![Value::Integer(99)]);
        let fact = fact_base.get(fact_id).expect("Fact should exist");
        rete.assert_fact(fact_id, &fact.fact, &fact_base);
        fact_ids.push(fact_id);

        rete.debug_assert_consistency();
        assert_eq!(rete.agenda.len(), 3);

        // Retract all remaining
        for fact_id in fact_ids {
            if let Some(entry) = fact_base.get(fact_id) {
                let fact = entry.fact.clone();
                fact_base.retract(fact_id);
                rete.retract_fact(fact_id, &fact, &fact_base);
            }
        }

        // Verify everything is clean
        rete.debug_assert_consistency();
        assert!(rete.agenda.is_empty());
        assert_only_root_token(&rete);
    }

    #[test]
    fn retraction_invariants_with_constant_tests() {
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");
        let alice = make_symbol(&mut symbol_table, "alice");
        let bob = make_symbol(&mut symbol_table, "bob");

        // Build rule: (person alice) => activation
        let entry_type = AlphaEntryType::OrderedRelation(person);
        let entry_node = rete.alpha.create_entry_node(entry_type);

        let alice_key = AtomKey::Symbol(alice);
        let const_test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(alice_key),
        };
        let test_node = rete.alpha.create_constant_test_node(entry_node, const_test);
        let alpha_mem_id = rete.alpha.create_memory(test_node);

        let root_id = rete.beta.root_id();
        let (join_id, _join_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem_id, vec![], vec![]);

        let rule_id = RuleId(1);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join_id, rule_id, Salience::DEFAULT);

        // Assert 5 facts (some matching, some not)
        let mut fact_ids = Vec::new();

        // Matching facts
        for i in 0..3 {
            let fact_id = fact_base
                .assert_ordered(person, smallvec![Value::Symbol(alice), Value::Integer(i)]);
            let fact = fact_base.get(fact_id).expect("Fact should exist");
            rete.assert_fact(fact_id, &fact.fact, &fact_base);
            fact_ids.push(fact_id);

            rete.debug_assert_consistency();
        }

        // Non-matching facts
        for i in 0..2 {
            let fact_id =
                fact_base.assert_ordered(person, smallvec![Value::Symbol(bob), Value::Integer(i)]);
            let fact = fact_base.get(fact_id).expect("Fact should exist");
            rete.assert_fact(fact_id, &fact.fact, &fact_base);
            fact_ids.push(fact_id);

            rete.debug_assert_consistency();
        }

        // Should have 3 activations (only alice facts matched)
        assert_eq!(rete.agenda.len(), 3);

        // Retract all
        for fact_id in fact_ids {
            if let Some(entry) = fact_base.get(fact_id) {
                let fact = entry.fact.clone();
                fact_base.retract(fact_id);
                rete.retract_fact(fact_id, &fact, &fact_base);

                rete.debug_assert_consistency();
            }
        }

        // Verify clean state
        assert!(rete.agenda.is_empty());
        assert_only_root_token(&rete);
    }

    #[test]
    fn two_pattern_rule_with_variable_binding() {
        use crate::binding::VarId;

        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");
        let age = make_symbol(&mut symbol_table, "age");
        let alice_val = Value::Symbol(make_symbol(&mut symbol_table, "alice"));
        let bob_val = Value::Symbol(make_symbol(&mut symbol_table, "bob"));

        // Build rule: (person ?x) (age ?x 30) => activation
        // Pattern 1: (person ?x) — binds ?x to field 0
        // Pattern 2: (age ?x 30) — field 0 must match ?x (join test), field 1 must equal 30 (constant test)

        // Alpha network:
        let entry1 = AlphaEntryType::OrderedRelation(person);
        let entry_node1 = rete.alpha.create_entry_node(entry1);
        let alpha_mem1 = rete.alpha.create_memory(entry_node1);

        let entry2 = AlphaEntryType::OrderedRelation(age);
        let entry_node2 = rete.alpha.create_entry_node(entry2);
        let const_test = ConstantTest {
            slot: SlotIndex::Ordered(1),
            test_type: ConstantTestType::Equal(AtomKey::Integer(30)),
        };
        let test_node = rete
            .alpha
            .create_constant_test_node(entry_node2, const_test);
        let alpha_mem2 = rete.alpha.create_memory(test_node);

        // Beta network:
        let root_id = rete.beta.root_id();

        // Join1: match (person ?x) — bind ?x from field 0
        let var_x = VarId(0);
        let join1_bindings = vec![(SlotIndex::Ordered(0), var_x)];
        let (join1_id, _join1_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem1, vec![], join1_bindings);

        // Join2: match (age ?x 30) — test that age's field 0 equals ?x
        let join2_tests = vec![JoinTest {
            alpha_slot: SlotIndex::Ordered(0),
            beta_var: var_x,
            test_type: JoinTestType::Equal,
        }];
        let (join2_id, _join2_mem_id) =
            rete.beta
                .create_join_node(join1_id, alpha_mem2, join2_tests, vec![]);

        let rule_id = RuleId(42);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join2_id, rule_id, Salience::DEFAULT);

        // Assert facts
        // (person alice) — should bind ?x to alice
        let mut person_fields = SmallVec::new();
        person_fields.push(alice_val.clone());
        let person_fact_id = fact_base.assert_ordered(person, person_fields);
        let person_fact = fact_base
            .get(person_fact_id)
            .expect("Fact should exist")
            .fact
            .clone();

        // (age alice 30) — should match ?x = alice
        let mut age_alice_fields = SmallVec::new();
        age_alice_fields.push(alice_val.clone());
        age_alice_fields.push(Value::Integer(30));
        let age_alice_fact_id = fact_base.assert_ordered(age, age_alice_fields);
        let age_alice_fact = fact_base
            .get(age_alice_fact_id)
            .expect("Fact should exist")
            .fact
            .clone();

        // (age bob 30) — should NOT match because ?x is bound to alice
        let mut age_bob_fields = SmallVec::new();
        age_bob_fields.push(bob_val.clone());
        age_bob_fields.push(Value::Integer(30));
        let age_bob_fact_id = fact_base.assert_ordered(age, age_bob_fields);
        let age_bob_fact = fact_base
            .get(age_bob_fact_id)
            .expect("Fact should exist")
            .fact
            .clone();

        // Assert person fact — should create token in join1's memory with ?x = alice
        let acts1 = rete.assert_fact(person_fact_id, &person_fact, &fact_base);
        assert_eq!(acts1.len(), 0, "No activation yet, waiting for age fact");

        // Assert age alice fact — should join with person token and create activation
        let acts2 = rete.assert_fact(age_alice_fact_id, &age_alice_fact, &fact_base);
        assert_eq!(
            acts2.len(),
            1,
            "Should produce one activation for matching age"
        );

        // Assert age bob fact — should NOT produce activation (different ?x)
        let acts3 = rete.assert_fact(age_bob_fact_id, &age_bob_fact, &fact_base);
        assert_eq!(
            acts3.len(),
            0,
            "Should not produce activation for non-matching age"
        );

        assert_eq!(rete.agenda.len(), 1, "Only one activation total");
    }

    #[test]
    fn join_test_greater_than_filters_numeric_matches() {
        use crate::binding::VarId;

        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let threshold = make_symbol(&mut symbol_table, "threshold");
        let value_rel = make_symbol(&mut symbol_table, "value");

        let threshold_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(threshold));
        let threshold_alpha = rete.alpha.create_memory(threshold_entry);
        let value_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(value_rel));
        let value_alpha = rete.alpha.create_memory(value_entry);

        let root = rete.beta.root_id();
        let var_x = VarId(0);
        let (join1, _) = rete.beta.create_join_node(
            root,
            threshold_alpha,
            vec![],
            vec![(SlotIndex::Ordered(0), var_x)],
        );
        let (join2, _) = rete.beta.create_join_node(
            join1,
            value_alpha,
            vec![JoinTest {
                alpha_slot: SlotIndex::Ordered(0),
                beta_var: var_x,
                test_type: JoinTestType::Compare(Comparison::new(ComparisonOp::GreaterThan, 0, 0)),
            }],
            vec![],
        );
        let _terminal = rete
            .beta
            .create_terminal_node(join2, RuleId(300), Salience::DEFAULT);

        let threshold_id = fact_base.assert_ordered(threshold, smallvec![Value::Integer(5)]);
        let threshold_fact = fact_base.get(threshold_id).unwrap().fact.clone();
        rete.assert_fact(threshold_id, &threshold_fact, &fact_base);

        let lower_id = fact_base.assert_ordered(value_rel, smallvec![Value::Integer(3)]);
        let lower_fact = fact_base.get(lower_id).unwrap().fact.clone();
        let lower_acts = rete.assert_fact(lower_id, &lower_fact, &fact_base);
        assert_eq!(lower_acts.len(), 0, "3 is not greater than threshold 5");

        let higher_id = fact_base.assert_ordered(value_rel, smallvec![Value::Integer(7)]);
        let higher_fact = fact_base.get(higher_id).unwrap().fact.clone();
        let higher_acts = rete.assert_fact(higher_id, &higher_fact, &fact_base);
        assert_eq!(higher_acts.len(), 1, "7 should pass greater-than join test");
    }

    #[test]
    fn join_test_equal_offset_matches_shifted_value() {
        use crate::binding::VarId;

        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let base_rel = make_symbol(&mut symbol_table, "base");
        let target_rel = make_symbol(&mut symbol_table, "target");

        let base_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(base_rel));
        let base_alpha = rete.alpha.create_memory(base_entry);
        let target_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(target_rel));
        let target_alpha = rete.alpha.create_memory(target_entry);

        let root = rete.beta.root_id();
        let var_x = VarId(0);
        let (join1, _) = rete.beta.create_join_node(
            root,
            base_alpha,
            vec![],
            vec![(SlotIndex::Ordered(0), var_x)],
        );
        let (join2, _) = rete.beta.create_join_node(
            join1,
            target_alpha,
            vec![JoinTest {
                alpha_slot: SlotIndex::Ordered(0),
                beta_var: var_x,
                test_type: JoinTestType::Compare(Comparison::new(ComparisonOp::Equal, 0, 1)),
            }],
            vec![],
        );
        let _terminal = rete
            .beta
            .create_terminal_node(join2, RuleId(301), Salience::DEFAULT);

        let base_id = fact_base.assert_ordered(base_rel, smallvec![Value::Integer(5)]);
        let base_fact = fact_base.get(base_id).unwrap().fact.clone();
        rete.assert_fact(base_id, &base_fact, &fact_base);

        let mismatch_id = fact_base.assert_ordered(target_rel, smallvec![Value::Integer(5)]);
        let mismatch_fact = fact_base.get(mismatch_id).unwrap().fact.clone();
        let mismatch_acts = rete.assert_fact(mismatch_id, &mismatch_fact, &fact_base);
        assert_eq!(mismatch_acts.len(), 0, "5 should not match base+1");

        let match_id = fact_base.assert_ordered(target_rel, smallvec![Value::Integer(6)]);
        let match_fact = fact_base.get(match_id).unwrap().fact.clone();
        let match_acts = rete.assert_fact(match_id, &match_fact, &fact_base);
        assert_eq!(match_acts.len(), 1, "6 should match base+1");
    }

    #[test]
    fn left_activation_with_reverse_assertion_order() {
        use crate::binding::VarId;

        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");
        let age = make_symbol(&mut symbol_table, "age");
        let alice_val = Value::Symbol(make_symbol(&mut symbol_table, "alice"));

        // Build rule: (person ?x) (age ?x 30) => activation

        // Alpha network:
        let entry1 = AlphaEntryType::OrderedRelation(person);
        let entry_node1 = rete.alpha.create_entry_node(entry1);
        let alpha_mem1 = rete.alpha.create_memory(entry_node1);

        let entry2 = AlphaEntryType::OrderedRelation(age);
        let entry_node2 = rete.alpha.create_entry_node(entry2);
        let const_test = ConstantTest {
            slot: SlotIndex::Ordered(1),
            test_type: ConstantTestType::Equal(AtomKey::Integer(30)),
        };
        let test_node = rete
            .alpha
            .create_constant_test_node(entry_node2, const_test);
        let alpha_mem2 = rete.alpha.create_memory(test_node);

        // Beta network:
        let root_id = rete.beta.root_id();

        let var_x = VarId(0);
        let join1_bindings = vec![(SlotIndex::Ordered(0), var_x)];
        let (join1_id, _join1_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem1, vec![], join1_bindings);

        let join2_tests = vec![JoinTest {
            alpha_slot: SlotIndex::Ordered(0),
            beta_var: var_x,
            test_type: JoinTestType::Equal,
        }];
        let (join2_id, _join2_mem_id) =
            rete.beta
                .create_join_node(join1_id, alpha_mem2, join2_tests, vec![]);

        let rule_id = RuleId(42);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join2_id, rule_id, Salience::DEFAULT);

        // Assert facts IN REVERSE ORDER: age fact first, then person fact

        // (age alice 30) — enters alpha memory, no parent tokens yet, no join
        let mut age_fields = SmallVec::new();
        age_fields.push(alice_val.clone());
        age_fields.push(Value::Integer(30));
        let age_fact_id = fact_base.assert_ordered(age, age_fields);
        let age_fact = fact_base.get(age_fact_id).expect("Fact should exist");

        let acts1 = rete.assert_fact(age_fact_id, &age_fact.fact, &fact_base);
        assert_eq!(acts1.len(), 0, "No activation yet, age fact waiting");

        // (person alice) — should create token in join1, then left-activate join2
        let mut person_fields = SmallVec::new();
        person_fields.push(alice_val.clone());
        let person_fact_id = fact_base.assert_ordered(person, person_fields);
        let person_fact = fact_base.get(person_fact_id).expect("Fact should exist");

        let acts2 = rete.assert_fact(person_fact_id, &person_fact.fact, &fact_base);
        assert_eq!(
            acts2.len(),
            1,
            "Should produce activation via left activation"
        );

        assert_eq!(rete.agenda.len(), 1);
    }

    #[test]
    fn binding_extraction_stores_correct_values() {
        use crate::binding::VarId;

        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");
        let alice_val = Value::Symbol(make_symbol(&mut symbol_table, "alice"));

        // Build simple rule: (person ?x ?y) => activation
        // Should bind ?x from field 0, ?y from field 1

        let entry1 = AlphaEntryType::OrderedRelation(person);
        let entry_node1 = rete.alpha.create_entry_node(entry1);
        let alpha_mem1 = rete.alpha.create_memory(entry_node1);

        let root_id = rete.beta.root_id();

        let var_x = VarId(0);
        let var_y = VarId(1);
        let join1_bindings = vec![
            (SlotIndex::Ordered(0), var_x),
            (SlotIndex::Ordered(1), var_y),
        ];
        let (join1_id, join1_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem1, vec![], join1_bindings);

        let rule_id = RuleId(1);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join1_id, rule_id, Salience::DEFAULT);

        // Assert (person alice 42)
        let mut fields = SmallVec::new();
        fields.push(alice_val.clone());
        fields.push(Value::Integer(42));
        let fact_id = fact_base.assert_ordered(person, fields);
        let fact = fact_base.get(fact_id).expect("Fact should exist");

        let acts = rete.assert_fact(fact_id, &fact.fact, &fact_base);
        assert_eq!(acts.len(), 1);

        // Get the token from join1's memory
        let join1_memory = rete.beta.get_memory(join1_mem_id).expect("Memory exists");
        assert_eq!(join1_memory.len(), 1);

        let token_id = join1_memory.iter().next().expect("Token exists");
        let token = rete.token_store.get(token_id).expect("Token should exist");

        // Verify bindings
        let x_binding = token.bindings.get(var_x).expect("?x should be bound");
        let y_binding = token.bindings.get(var_y).expect("?y should be bound");

        assert!(
            matches!(**x_binding, Value::Symbol(_)),
            "?x should be alice symbol"
        );
        assert!(matches!(**y_binding, Value::Integer(42)), "?y should be 42");
    }

    #[test]
    fn retraction_with_variable_bindings() {
        use crate::binding::VarId;

        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut symbol_table = SymbolTable::new();

        let person = make_symbol(&mut symbol_table, "person");
        let age = make_symbol(&mut symbol_table, "age");
        let alice_val = Value::Symbol(make_symbol(&mut symbol_table, "alice"));

        // Build rule: (person ?x) (age ?x 30) => activation

        let entry1 = AlphaEntryType::OrderedRelation(person);
        let entry_node1 = rete.alpha.create_entry_node(entry1);
        let alpha_mem1 = rete.alpha.create_memory(entry_node1);

        let entry2 = AlphaEntryType::OrderedRelation(age);
        let entry_node2 = rete.alpha.create_entry_node(entry2);
        let const_test = ConstantTest {
            slot: SlotIndex::Ordered(1),
            test_type: ConstantTestType::Equal(AtomKey::Integer(30)),
        };
        let test_node = rete
            .alpha
            .create_constant_test_node(entry_node2, const_test);
        let alpha_mem2 = rete.alpha.create_memory(test_node);

        let root_id = rete.beta.root_id();

        let var_x = VarId(0);
        let join1_bindings = vec![(SlotIndex::Ordered(0), var_x)];
        let (join1_id, _join1_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem1, vec![], join1_bindings);

        let join2_tests = vec![JoinTest {
            alpha_slot: SlotIndex::Ordered(0),
            beta_var: var_x,
            test_type: JoinTestType::Equal,
        }];
        let (join2_id, _join2_mem_id) =
            rete.beta
                .create_join_node(join1_id, alpha_mem2, join2_tests, vec![]);

        let rule_id = RuleId(1);
        let _terminal_id = rete
            .beta
            .create_terminal_node(join2_id, rule_id, Salience::DEFAULT);

        // Assert facts
        let mut person_fields = SmallVec::new();
        person_fields.push(alice_val.clone());
        let person_fact_id = fact_base.assert_ordered(person, person_fields);
        let person_fact = fact_base
            .get(person_fact_id)
            .expect("Fact should exist")
            .fact
            .clone();

        let mut age_fields = SmallVec::new();
        age_fields.push(alice_val.clone());
        age_fields.push(Value::Integer(30));
        let age_fact_id = fact_base.assert_ordered(age, age_fields);
        let age_fact = fact_base
            .get(age_fact_id)
            .expect("Fact should exist")
            .fact
            .clone();

        rete.assert_fact(person_fact_id, &person_fact, &fact_base);
        rete.assert_fact(age_fact_id, &age_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();

        // Retract person fact
        let removed = rete.retract_fact(person_fact_id, &person_fact, &fact_base);
        assert_eq!(removed.len(), 1, "Should remove one activation");
        assert!(rete.agenda.is_empty());
        assert_only_root_token(&rete);
        rete.debug_assert_consistency();
    }

    // -----------------------------------------------------------------------
    // Negative node tests
    // -----------------------------------------------------------------------

    /// Build a rule: (positive-relation) (not (negative-relation)) => activation.
    ///
    /// Returns (rete, `positive_alpha_mem`, `negative_alpha_mem`, `rule_id`).
    fn build_positive_then_negative_rule(
        symbol_table: &mut SymbolTable,
    ) -> (ReteNetwork, AlphaMemoryId, AlphaMemoryId, RuleId) {
        let mut rete = ReteNetwork::new();

        let pos_sym = make_symbol(symbol_table, "item");
        let neg_sym = make_symbol(symbol_table, "exclude");

        // Alpha path for positive pattern
        let pos_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(pos_sym));
        let pos_alpha = rete.alpha.create_memory(pos_entry);

        // Alpha path for negative pattern
        let neg_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(neg_sym));
        let neg_alpha = rete.alpha.create_memory(neg_entry);

        let root = rete.beta.root_id();

        // Join node for positive pattern (no tests, no bindings)
        let (join_id, _join_mem) = rete.beta.create_join_node(root, pos_alpha, vec![], vec![]);

        // Negative node for negated pattern
        let (neg_id, _neg_beta_mem, _neg_mem_id) =
            rete.beta.create_negative_node(join_id, neg_alpha, vec![]);

        // Terminal
        let rule_id = RuleId(1);
        let _terminal = rete
            .beta
            .create_terminal_node(neg_id, rule_id, Salience::DEFAULT);

        (rete, pos_alpha, neg_alpha, rule_id)
    }

    #[test]
    fn negative_node_no_blocking_fact_produces_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _pos_alpha, _neg_alpha, _rule_id) =
            build_positive_then_negative_rule(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");

        // Assert positive fact. No exclude facts exist, so the negative node
        // should be unblocked and produce an activation.
        let fact_id = fact_base.assert_ordered(item_sym, SmallVec::new());
        let fact = fact_base.get(fact_id).unwrap();
        let acts = rete.assert_fact(fact_id, &fact.fact, &fact_base);

        assert_eq!(
            acts.len(),
            1,
            "Should produce activation with no blocking facts"
        );
        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();
    }

    #[test]
    fn negative_node_blocking_fact_suppresses_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _pos_alpha, _neg_alpha, _rule_id) =
            build_positive_then_negative_rule(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");
        let exclude_sym = make_symbol(&mut symbol_table, "exclude");

        // Assert the blocking fact first
        let block_id = fact_base.assert_ordered(exclude_sym, SmallVec::new());
        let block_fact = fact_base.get(block_id).unwrap();
        rete.assert_fact(block_id, &block_fact.fact, &fact_base);

        // Now assert positive fact — should be blocked, no activation
        let item_id = fact_base.assert_ordered(item_sym, SmallVec::new());
        let item_fact = fact_base.get(item_id).unwrap();
        let acts = rete.assert_fact(item_id, &item_fact.fact, &fact_base);

        assert_eq!(
            acts.len(),
            0,
            "Should produce no activation when blocking fact exists"
        );
        assert_eq!(rete.agenda.len(), 0);
        rete.debug_assert_consistency();
    }

    #[test]
    fn negative_node_retract_blocker_unblocks_and_produces_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _pos_alpha, _neg_alpha, _rule_id) =
            build_positive_then_negative_rule(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");
        let exclude_sym = make_symbol(&mut symbol_table, "exclude");

        // Assert blocking fact first
        let block_id = fact_base.assert_ordered(exclude_sym, SmallVec::new());
        let block_fact = fact_base.get(block_id).unwrap().fact.clone();
        rete.assert_fact(block_id, &block_fact, &fact_base);

        // Assert positive fact — should be blocked
        let item_id = fact_base.assert_ordered(item_sym, SmallVec::new());
        let item_fact = fact_base.get(item_id).unwrap().fact.clone();
        rete.assert_fact(item_id, &item_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0, "Blocked, so no activation");
        rete.debug_assert_consistency();

        // Retract the blocking fact — should unblock and produce activation
        fact_base.retract(block_id);
        rete.retract_fact(block_id, &block_fact, &fact_base);

        assert_eq!(
            rete.agenda.len(),
            1,
            "Should have activation after unblocking"
        );
        rete.debug_assert_consistency();
    }

    #[test]
    fn negative_node_assert_blocker_after_unblocked_retracts_passthrough() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _pos_alpha, _neg_alpha, _rule_id) =
            build_positive_then_negative_rule(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");
        let exclude_sym = make_symbol(&mut symbol_table, "exclude");

        // Assert positive fact — no blockers, should produce activation
        let item_id = fact_base.assert_ordered(item_sym, SmallVec::new());
        let item_fact = fact_base.get(item_id).unwrap().fact.clone();
        rete.assert_fact(item_id, &item_fact, &fact_base);

        assert_eq!(
            rete.agenda.len(),
            1,
            "Should have activation before any blockers"
        );
        rete.debug_assert_consistency();

        // Assert blocking fact — should block and remove activation
        let block_id = fact_base.assert_ordered(exclude_sym, SmallVec::new());
        let block_fact = fact_base.get(block_id).unwrap().fact.clone();
        rete.assert_fact(block_id, &block_fact, &fact_base);

        assert_eq!(
            rete.agenda.len(),
            0,
            "Activation should be removed after blocking fact asserted"
        );
        rete.debug_assert_consistency();
    }

    #[test]
    fn negative_node_block_unblock_cycle() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _pos_alpha, _neg_alpha, _rule_id) =
            build_positive_then_negative_rule(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");
        let exclude_sym = make_symbol(&mut symbol_table, "exclude");

        // Assert positive fact — produces activation
        let item_id = fact_base.assert_ordered(item_sym, SmallVec::new());
        let item_fact = fact_base.get(item_id).unwrap().fact.clone();
        rete.assert_fact(item_id, &item_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();

        // Block it
        let block1_id = fact_base.assert_ordered(exclude_sym, SmallVec::new());
        let block1_fact = fact_base.get(block1_id).unwrap().fact.clone();
        rete.assert_fact(block1_id, &block1_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0);
        rete.debug_assert_consistency();

        // Unblock it
        fact_base.retract(block1_id);
        rete.retract_fact(block1_id, &block1_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();

        // Block again with new fact
        let block2_id = fact_base.assert_ordered(exclude_sym, SmallVec::new());
        let block2_fact = fact_base.get(block2_id).unwrap().fact.clone();
        rete.assert_fact(block2_id, &block2_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0);
        rete.debug_assert_consistency();

        // Unblock again
        fact_base.retract(block2_id);
        rete.retract_fact(block2_id, &block2_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();
    }

    #[test]
    fn negative_node_multiple_blockers_require_all_removed() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _pos_alpha, _neg_alpha, _rule_id) =
            build_positive_then_negative_rule(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");
        let exclude_sym = make_symbol(&mut symbol_table, "exclude");

        // Assert two blocking facts
        let block1_id = fact_base.assert_ordered(exclude_sym, smallvec![Value::Integer(1)]);
        let block1_fact = fact_base.get(block1_id).unwrap().fact.clone();
        rete.assert_fact(block1_id, &block1_fact, &fact_base);

        let block2_id = fact_base.assert_ordered(exclude_sym, smallvec![Value::Integer(2)]);
        let block2_fact = fact_base.get(block2_id).unwrap().fact.clone();
        rete.assert_fact(block2_id, &block2_fact, &fact_base);

        // Assert positive fact — blocked by both
        let item_id = fact_base.assert_ordered(item_sym, SmallVec::new());
        let item_fact = fact_base.get(item_id).unwrap().fact.clone();
        rete.assert_fact(item_id, &item_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0);
        rete.debug_assert_consistency();

        // Remove one blocker — still blocked
        fact_base.retract(block1_id);
        rete.retract_fact(block1_id, &block1_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0, "Still blocked by second blocker");
        rete.debug_assert_consistency();

        // Remove second blocker — now unblocked
        fact_base.retract(block2_id);
        rete.retract_fact(block2_id, &block2_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1, "Now unblocked");
        rete.debug_assert_consistency();
    }

    #[test]
    fn negative_node_retract_positive_fact_cleans_up() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _pos_alpha, _neg_alpha, _rule_id) =
            build_positive_then_negative_rule(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");

        // Assert positive fact — produces activation
        let item_id = fact_base.assert_ordered(item_sym, SmallVec::new());
        let item_fact = fact_base.get(item_id).unwrap().fact.clone();
        rete.assert_fact(item_id, &item_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();

        // Retract the positive fact
        fact_base.retract(item_id);
        rete.retract_fact(item_id, &item_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0);
        assert_only_root_token(&rete);
        rete.debug_assert_consistency();
    }

    #[test]
    fn negative_node_multiple_positive_facts_independent_blocking() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _pos_alpha, _neg_alpha, _rule_id) =
            build_positive_then_negative_rule(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");
        let exclude_sym = make_symbol(&mut symbol_table, "exclude");

        // Assert two positive facts — both should produce activations
        let item1_id = fact_base.assert_ordered(item_sym, smallvec![Value::Integer(1)]);
        let item1_fact = fact_base.get(item1_id).unwrap().fact.clone();
        rete.assert_fact(item1_id, &item1_fact, &fact_base);

        let item2_id = fact_base.assert_ordered(item_sym, smallvec![Value::Integer(2)]);
        let item2_fact = fact_base.get(item2_id).unwrap().fact.clone();
        rete.assert_fact(item2_id, &item2_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 2, "Two positive facts, two activations");
        rete.debug_assert_consistency();

        // Assert blocking fact — blocks ALL tokens through negative node
        let block_id = fact_base.assert_ordered(exclude_sym, SmallVec::new());
        let block_fact = fact_base.get(block_id).unwrap().fact.clone();
        rete.assert_fact(block_id, &block_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0, "Both should be blocked");
        rete.debug_assert_consistency();

        // Retract blocking fact — both should unblock
        fact_base.retract(block_id);
        rete.retract_fact(block_id, &block_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 2, "Both should be unblocked");
        rete.debug_assert_consistency();
    }

    /// Build a rule with a shared variable across positive and negative patterns:
    /// (item ?x) (not (exclude ?x)) => activation.
    fn build_negative_with_variable_binding(
        symbol_table: &mut SymbolTable,
    ) -> (ReteNetwork, AlphaMemoryId, AlphaMemoryId, RuleId) {
        let mut rete = ReteNetwork::new();

        let item_sym = make_symbol(symbol_table, "item");
        let exclude_sym = make_symbol(symbol_table, "exclude");

        // Alpha paths
        let item_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(item_sym));
        let item_alpha = rete.alpha.create_memory(item_entry);

        let exclude_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(exclude_sym));
        let exclude_alpha = rete.alpha.create_memory(exclude_entry);

        let root = rete.beta.root_id();

        // Join node for (item ?x): binds ?x from slot 0
        let var_x = VarId(0);
        let (join_id, _) = rete.beta.create_join_node(
            root,
            item_alpha,
            vec![],
            vec![(SlotIndex::Ordered(0), var_x)],
        );

        // Negative node for (not (exclude ?x)): tests ?x = slot 0
        let neg_tests = vec![JoinTest {
            alpha_slot: SlotIndex::Ordered(0),
            beta_var: var_x,
            test_type: JoinTestType::Equal,
        }];
        let (neg_id, _, _) = rete
            .beta
            .create_negative_node(join_id, exclude_alpha, neg_tests);

        let rule_id = RuleId(1);
        let _terminal = rete
            .beta
            .create_terminal_node(neg_id, rule_id, Salience::DEFAULT);

        (rete, item_alpha, exclude_alpha, rule_id)
    }

    #[test]
    fn negative_node_with_variable_selective_blocking() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _item_alpha, _exclude_alpha, _rule_id) =
            build_negative_with_variable_binding(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");
        let exclude_sym = make_symbol(&mut symbol_table, "exclude");
        let alice_val = Value::Symbol(make_symbol(&mut symbol_table, "alice"));
        let bob_val = Value::Symbol(make_symbol(&mut symbol_table, "bob"));

        // Assert (item alice) and (item bob)
        let alice_id = fact_base.assert_ordered(item_sym, smallvec![alice_val.clone()]);
        let alice_fact = fact_base.get(alice_id).unwrap().fact.clone();
        rete.assert_fact(alice_id, &alice_fact, &fact_base);

        let bob_id = fact_base.assert_ordered(item_sym, smallvec![bob_val.clone()]);
        let bob_fact = fact_base.get(bob_id).unwrap().fact.clone();
        rete.assert_fact(bob_id, &bob_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 2, "Both should be active (no excludes)");
        rete.debug_assert_consistency();

        // Assert (exclude alice) — should only block alice, not bob
        let exc_alice_id = fact_base.assert_ordered(exclude_sym, smallvec![alice_val.clone()]);
        let exc_alice_fact = fact_base.get(exc_alice_id).unwrap().fact.clone();
        rete.assert_fact(exc_alice_id, &exc_alice_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 1, "Only bob should remain active");
        rete.debug_assert_consistency();

        // A distinct later fact must be remembered even though alice is already
        // blocked. This exercises right activation, unlike blockers that arrive
        // before the parent and are all discovered during left activation.
        let later_id =
            fact_base.assert_ordered(exclude_sym, smallvec![alice_val.clone(), Value::Integer(2)]);
        let later_fact = fact_base.get(later_id).unwrap().fact.clone();
        rete.assert_fact(later_id, &later_fact, &fact_base);

        // Retract the first blocker — alice remains blocked by the later fact.
        fact_base.retract(exc_alice_id);
        rete.retract_fact(exc_alice_id, &exc_alice_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1, "Alice still has a matching blocker");
        rete.debug_assert_consistency();

        fact_base.retract(later_id);
        rete.retract_fact(later_id, &later_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 2, "Both should be active again");
        rete.debug_assert_consistency();
    }

    #[test]
    fn negative_node_with_variable_non_matching_exclude_doesnt_block() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _item_alpha, _exclude_alpha, _rule_id) =
            build_negative_with_variable_binding(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");
        let exclude_sym = make_symbol(&mut symbol_table, "exclude");
        let alice_val = Value::Symbol(make_symbol(&mut symbol_table, "alice"));
        let charlie_val = Value::Symbol(make_symbol(&mut symbol_table, "charlie"));

        // Assert (item alice)
        let alice_id = fact_base.assert_ordered(item_sym, smallvec![alice_val.clone()]);
        let alice_fact = fact_base.get(alice_id).unwrap().fact.clone();
        rete.assert_fact(alice_id, &alice_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 1);

        // Assert (exclude charlie) — shouldn't block alice
        let exc_id = fact_base.assert_ordered(exclude_sym, smallvec![charlie_val]);
        let exc_fact = fact_base.get(exc_id).unwrap().fact.clone();
        rete.assert_fact(exc_id, &exc_fact, &fact_base);

        assert_eq!(
            rete.agenda.len(),
            1,
            "Non-matching exclude should not block"
        );
        rete.debug_assert_consistency();
    }

    #[test]
    fn negative_node_full_lifecycle_with_cleanup() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _pos_alpha, _neg_alpha, _rule_id) =
            build_positive_then_negative_rule(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let item_sym = make_symbol(&mut symbol_table, "item");
        let exclude_sym = make_symbol(&mut symbol_table, "exclude");

        // Assert positive, then block, then retract positive
        let item_id = fact_base.assert_ordered(item_sym, SmallVec::new());
        let item_fact = fact_base.get(item_id).unwrap().fact.clone();
        rete.assert_fact(item_id, &item_fact, &fact_base);

        let block_id = fact_base.assert_ordered(exclude_sym, SmallVec::new());
        let block_fact = fact_base.get(block_id).unwrap().fact.clone();
        rete.assert_fact(block_id, &block_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0);
        rete.debug_assert_consistency();

        // Retract positive fact while blocked
        fact_base.retract(item_id);
        rete.retract_fact(item_id, &item_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0);
        rete.debug_assert_consistency();

        // Retract blocking fact — nothing to unblock
        fact_base.retract(block_id);
        rete.retract_fact(block_id, &block_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0);
        assert_only_root_token(&rete);
        rete.debug_assert_consistency();
    }

    // -----------------------------------------------------------------------
    // Exists node tests
    // -----------------------------------------------------------------------

    /// Build a rule: (trigger) (exists (person)) => activation.
    fn build_trigger_with_exists_person(
        symbol_table: &mut SymbolTable,
    ) -> (ReteNetwork, AlphaMemoryId, AlphaMemoryId, RuleId) {
        let mut rete = ReteNetwork::new();

        let trigger_sym = make_symbol(symbol_table, "trigger");
        let person_sym = make_symbol(symbol_table, "person");

        let trigger_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(trigger_sym));
        let trigger_alpha = rete.alpha.create_memory(trigger_entry);

        let person_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(person_sym));
        let person_alpha = rete.alpha.create_memory(person_entry);

        let root = rete.beta.root_id();
        let (join_id, _) = rete
            .beta
            .create_join_node(root, trigger_alpha, vec![], vec![]);
        let (exists_id, _, _) = rete.beta.create_exists_node(join_id, person_alpha, vec![]);

        let rule_id = RuleId(1);
        let _terminal = rete
            .beta
            .create_terminal_node(exists_id, rule_id, Salience::DEFAULT);

        (rete, trigger_alpha, person_alpha, rule_id)
    }

    /// Build a rule: (exists (person)) => activation.
    fn build_root_exists_person(
        symbol_table: &mut SymbolTable,
    ) -> (ReteNetwork, AlphaMemoryId, RuleId) {
        let mut rete = ReteNetwork::new();

        let person_sym = make_symbol(symbol_table, "person");
        let person_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(person_sym));
        let person_alpha = rete.alpha.create_memory(person_entry);

        let root = rete.beta.root_id();
        let (exists_id, _, _) = rete.beta.create_exists_node(root, person_alpha, vec![]);

        let rule_id = RuleId(1);
        let _terminal = rete
            .beta
            .create_terminal_node(exists_id, rule_id, Salience::DEFAULT);

        (rete, person_alpha, rule_id)
    }

    #[test]
    fn exists_node_first_match_produces_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _, _) = build_trigger_with_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let trigger_sym = make_symbol(&mut symbol_table, "trigger");
        let person_sym = make_symbol(&mut symbol_table, "person");

        // Assert trigger (creates parent token for exists node)
        let trigger_id = fact_base.assert_ordered(trigger_sym, SmallVec::new());
        let trigger_fact = fact_base.get(trigger_id).unwrap().fact.clone();
        rete.assert_fact(trigger_id, &trigger_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0, "No person yet, no activation");

        // Assert first person — should trigger exists (0→1 support transition)
        let person_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person_fact = fact_base.get(person_id).unwrap().fact.clone();
        rete.assert_fact(person_id, &person_fact, &fact_base);
        assert_eq!(
            rete.agenda.len(),
            1,
            "First person should produce activation"
        );
        rete.debug_assert_consistency();
    }

    #[test]
    fn exists_node_root_parent_first_match_produces_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _) = build_root_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();
        let person_sym = make_symbol(&mut symbol_table, "person");

        let person_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person_fact = fact_base.get(person_id).unwrap().fact.clone();
        rete.assert_fact(person_id, &person_fact, &fact_base);

        assert_eq!(
            rete.agenda.len(),
            1,
            "Root exists should activate on first support"
        );
        rete.debug_assert_consistency();
    }

    #[test]
    fn exists_node_root_parent_retract_last_support_removes_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _) = build_root_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();
        let person_sym = make_symbol(&mut symbol_table, "person");

        let person_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person_fact = fact_base.get(person_id).unwrap().fact.clone();
        rete.assert_fact(person_id, &person_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);

        fact_base.retract(person_id);
        rete.retract_fact(person_id, &person_fact, &fact_base);
        assert_eq!(
            rete.agenda.len(),
            0,
            "Root exists activation should retract when last support disappears"
        );
        rete.debug_assert_consistency();
    }

    #[test]
    fn exists_node_second_match_no_new_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _, _) = build_trigger_with_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let trigger_sym = make_symbol(&mut symbol_table, "trigger");
        let person_sym = make_symbol(&mut symbol_table, "person");

        let trigger_id = fact_base.assert_ordered(trigger_sym, SmallVec::new());
        let trigger_fact = fact_base.get(trigger_id).unwrap().fact.clone();
        rete.assert_fact(trigger_id, &trigger_fact, &fact_base);

        // Assert first person
        let person1_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person1_fact = fact_base.get(person1_id).unwrap().fact.clone();
        rete.assert_fact(person1_id, &person1_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);

        // Assert second person — should NOT create additional activation
        let person2_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(2)]);
        let person2_fact = fact_base.get(person2_id).unwrap().fact.clone();
        rete.assert_fact(person2_id, &person2_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1, "Still just one activation");
        rete.debug_assert_consistency();
    }

    #[test]
    fn exists_node_retract_one_of_two_keeps_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _, _) = build_trigger_with_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let trigger_sym = make_symbol(&mut symbol_table, "trigger");
        let person_sym = make_symbol(&mut symbol_table, "person");

        let trigger_id = fact_base.assert_ordered(trigger_sym, SmallVec::new());
        let trigger_fact = fact_base.get(trigger_id).unwrap().fact.clone();
        rete.assert_fact(trigger_id, &trigger_fact, &fact_base);

        let person1_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person1_fact = fact_base.get(person1_id).unwrap().fact.clone();
        rete.assert_fact(person1_id, &person1_fact, &fact_base);

        let person2_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(2)]);
        let person2_fact = fact_base.get(person2_id).unwrap().fact.clone();
        rete.assert_fact(person2_id, &person2_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 1);

        // Retract one — still has support
        fact_base.retract(person1_id);
        rete.retract_fact(person1_id, &person1_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1, "Still has support from person2");
        rete.debug_assert_consistency();
    }

    #[test]
    fn exists_node_retract_last_support_removes_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _, _) = build_trigger_with_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let trigger_sym = make_symbol(&mut symbol_table, "trigger");
        let person_sym = make_symbol(&mut symbol_table, "person");

        let trigger_id = fact_base.assert_ordered(trigger_sym, SmallVec::new());
        let trigger_fact = fact_base.get(trigger_id).unwrap().fact.clone();
        rete.assert_fact(trigger_id, &trigger_fact, &fact_base);

        let person_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person_fact = fact_base.get(person_id).unwrap().fact.clone();
        rete.assert_fact(person_id, &person_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 1);

        // Retract only support
        fact_base.retract(person_id);
        rete.retract_fact(person_id, &person_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0, "No more support");
        rete.debug_assert_consistency();
    }

    #[test]
    fn exists_node_no_parent_no_activation() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _, _) = build_trigger_with_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let person_sym = make_symbol(&mut symbol_table, "person");

        // Assert person WITHOUT trigger — exists node has no parent token to propagate
        let person_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person_fact = fact_base.get(person_id).unwrap().fact.clone();
        rete.assert_fact(person_id, &person_fact, &fact_base);

        assert_eq!(
            rete.agenda.len(),
            0,
            "No trigger, no parent token, no activation"
        );
        rete.debug_assert_consistency();
    }

    #[test]
    fn exists_node_support_add_then_retract_then_readd() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _, _) = build_trigger_with_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let trigger_sym = make_symbol(&mut symbol_table, "trigger");
        let person_sym = make_symbol(&mut symbol_table, "person");

        let trigger_id = fact_base.assert_ordered(trigger_sym, SmallVec::new());
        let trigger_fact = fact_base.get(trigger_id).unwrap().fact.clone();
        rete.assert_fact(trigger_id, &trigger_fact, &fact_base);

        // Add support
        let person1_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person1_fact = fact_base.get(person1_id).unwrap().fact.clone();
        rete.assert_fact(person1_id, &person1_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);

        // Remove support
        fact_base.retract(person1_id);
        rete.retract_fact(person1_id, &person1_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0);

        // Re-add support
        let person2_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(2)]);
        let person2_fact = fact_base.get(person2_id).unwrap().fact.clone();
        rete.assert_fact(person2_id, &person2_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1, "Re-added support should re-activate");
        rete.debug_assert_consistency();
    }

    #[test]
    fn exists_node_retract_parent_cleans_up() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _, _) = build_trigger_with_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let trigger_sym = make_symbol(&mut symbol_table, "trigger");
        let person_sym = make_symbol(&mut symbol_table, "person");

        let trigger_id = fact_base.assert_ordered(trigger_sym, SmallVec::new());
        let trigger_fact = fact_base.get(trigger_id).unwrap().fact.clone();
        rete.assert_fact(trigger_id, &trigger_fact, &fact_base);

        let person_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person_fact = fact_base.get(person_id).unwrap().fact.clone();
        rete.assert_fact(person_id, &person_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 1);

        // Retract trigger — parent token gone, activation should be removed
        fact_base.retract(trigger_id);
        rete.retract_fact(trigger_id, &trigger_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0);
        rete.debug_assert_consistency();
    }

    #[test]
    fn exists_node_multiple_parents_independent() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, _, _, _) = build_trigger_with_exists_person(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let trigger_sym = make_symbol(&mut symbol_table, "trigger");
        let person_sym = make_symbol(&mut symbol_table, "person");

        // Assert two triggers (creates two parent tokens)
        let trigger1_id = fact_base.assert_ordered(trigger_sym, smallvec![Value::Integer(1)]);
        let trigger1_fact = fact_base.get(trigger1_id).unwrap().fact.clone();
        rete.assert_fact(trigger1_id, &trigger1_fact, &fact_base);

        let trigger2_id = fact_base.assert_ordered(trigger_sym, smallvec![Value::Integer(2)]);
        let trigger2_fact = fact_base.get(trigger2_id).unwrap().fact.clone();
        rete.assert_fact(trigger2_id, &trigger2_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0, "No person yet");

        // Assert one person — both parents should be satisfied
        let person_id = fact_base.assert_ordered(person_sym, smallvec![Value::Integer(1)]);
        let person_fact = fact_base.get(person_id).unwrap().fact.clone();
        rete.assert_fact(person_id, &person_fact, &fact_base);

        assert_eq!(
            rete.agenda.len(),
            2,
            "Both parent tokens should have activation"
        );
        rete.debug_assert_consistency();

        // Retract person — both activations should be removed
        fact_base.retract(person_id);
        rete.retract_fact(person_id, &person_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0, "Both parents lost support");
        rete.debug_assert_consistency();
    }

    fn build_ncc_rule_item_not_and_block_reason(
        symbol_table: &mut SymbolTable,
    ) -> (ReteNetwork, Symbol, Symbol, Symbol) {
        use crate::compiler::{CompilableCondition, CompilablePattern, ReteCompiler};

        let mut rete = ReteNetwork::new();
        let mut compiler = ReteCompiler::new();
        let rule_id = compiler.allocate_rule_id();

        let item_sym = make_symbol(symbol_table, "item");
        let block_sym = make_symbol(symbol_table, "block");
        let reason_sym = make_symbol(symbol_table, "reason");
        let var_x = make_symbol(symbol_table, "x");

        let positive = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(item_sym),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let ncc_sub_1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(block_sym),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let ncc_sub_2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(reason_sym),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let conditions = vec![
            CompilableCondition::Pattern(positive),
            CompilableCondition::Ncc(vec![
                CompilableCondition::Pattern(ncc_sub_1),
                CompilableCondition::Pattern(ncc_sub_2),
            ]),
        ];
        let fact_base = FactBase::new();
        compiler
            .compile_conditions(
                &mut rete,
                &fact_base,
                rule_id,
                Salience::DEFAULT,
                &conditions,
            )
            .expect("NCC rule should compile");

        (rete, item_sym, block_sym, reason_sym)
    }

    #[test]
    fn exhausted_block_order_rebases_negative_and_ncc_chronology_together() {
        use crate::ncc::{NccMemory, NccMemoryId};
        use crate::negative::{NegativeMemory, NegativeMemoryId};
        let mut rete = ReteNetwork::new();
        let mut tokens: slotmap::SlotMap<TokenId, ()> = slotmap::SlotMap::with_key();
        let older_parent = tokens.insert(());
        let newer_parent = tokens.insert(());
        let result = tokens.insert(());
        let mut facts: slotmap::SlotMap<FactId, ()> = slotmap::SlotMap::with_key();
        let blocker = facts.insert(());
        let mut negative = NegativeMemory::new(NegativeMemoryId(0));
        negative.add_blocker(newer_parent, blocker, u64::MAX - 1);
        let mut ncc = NccMemory::new(NccMemoryId(0));
        ncc.add_result(older_parent, result, u64::MAX - 3);
        rete.beta.neg_memories.push(negative);
        rete.beta.ncc_memories.push(ncc);
        rete.next_block_order = u64::MAX;
        rete.validate_block_orders().unwrap();

        assert_eq!(rete.allocate_block_order(), 2);
        assert_eq!(rete.beta.ncc_memories[0].block_order[&older_parent], 0);
        assert_eq!(rete.beta.neg_memories[0].block_order(newer_parent), Some(1));
        assert_eq!(rete.allocate_block_order(), 3);
        rete.validate_block_orders().unwrap();
    }

    #[test]
    fn ncc_snapshot_rejects_forged_primary_and_chronology_metadata() {
        for corruption in 0..6 {
            let mut symbols = SymbolTable::new();
            let (mut rete, item, blocker, reason) =
                build_ncc_rule_item_not_and_block_reason(&mut symbols);
            let mut facts = FactBase::new();
            for value in [1, 2] {
                for relation in [item, blocker, reason, reason] {
                    let id = facts.assert_ordered(relation, smallvec![Value::Integer(value)]);
                    rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
                }
            }
            rete.validate_snapshot(&facts, &symbols).unwrap();
            let ncc = &mut rete.beta.ncc_memories[0];
            let parents: Vec<_> = ncc.result_count.keys().copied().collect();
            let first = parents[0];
            let second = parents[1];
            match corruption {
                0 => {
                    ncc.block_order.remove(&first);
                }
                1 => {
                    ncc.primary_result
                        .insert(first, ncc.primary_result[&second]);
                }
                2 => {
                    rete.next_block_order = 0;
                }
                3 => {
                    ncc.block_order.insert(first, ncc.block_order[&second]);
                }
                4 => {
                    ncc.parent_results.remove(&first);
                }
                5 => {
                    let reversed: Vec<_> =
                        ncc.parent_results[&first].iter().rev().copied().collect();
                    let mut supports = crate::ordered_set::OrderedSet::default();
                    for result in &reversed {
                        supports.insert(*result);
                    }
                    ncc.primary_result.insert(first, reversed[0]);
                    ncc.parent_results.insert(first, supports);
                }
                _ => unreachable!(),
            }
            assert!(
                rete.validate_snapshot(&facts, &symbols).is_err(),
                "corruption {corruption}"
            );
        }
    }

    #[test]
    fn ncc_batch_reservations_survive_counter_rebasing() {
        let mut symbols = SymbolTable::new();
        let (mut rete, item, blocker, reason) =
            build_ncc_rule_item_not_and_block_reason(&mut symbols);
        let mut facts = FactBase::new();
        for relation in [item, item, item, blocker] {
            let id = facts.assert_ordered(relation, smallvec![Value::Integer(1)]);
            rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
        }
        rete.next_block_order = u64::MAX - 1;
        let id = facts.assert_ordered(reason, smallvec![Value::Integer(1)]);
        rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
        assert!(rete.agenda.is_empty());
        assert!(rete.next_block_order < u64::MAX - 1);
        assert!(rete.pending_ncc_results.is_none());
        rete.validate_snapshot(&facts, &symbols).unwrap();
    }

    #[test]
    fn nested_ncc_drain_rebases_suspended_outer_reservations() {
        use crate::compiler::{CompilableCondition, CompilablePattern, ReteCompiler};

        let mut symbols = SymbolTable::new();
        let mut rete = ReteNetwork::new();
        let mut compiler = ReteCompiler::new();
        let rule_id = compiler.allocate_rule_id();
        let [seed, a, b] = ["s", "a", "b"].map(|name| make_symbol(&mut symbols, name));
        let var_x = make_symbol(&mut symbols, "x");
        let pattern = |relation, variable_slots| CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            variable_slots,
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let exists = |inner| CompilableCondition::Ncc(vec![CompilableCondition::Ncc(inner)]);
        // (s ?x) (exists (exists (a) (b)))
        let conditions = vec![
            CompilableCondition::Pattern(pattern(seed, vec![(SlotIndex::Ordered(0), var_x)])),
            exists(vec![exists(vec![
                CompilableCondition::Pattern(pattern(a, vec![])),
                CompilableCondition::Pattern(pattern(b, vec![])),
            ])]),
        ];
        let mut facts = FactBase::new();
        compiler
            .compile_conditions(&mut rete, &facts, rule_id, Salience::DEFAULT, &conditions)
            .expect("nested exists rule should compile");
        for value in 1..=3 {
            let id = facts.assert_ordered(seed, smallvec![Value::Integer(value)]);
            rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
        }
        let id = facts.assert_ordered(a, smallvec![]);
        rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
        assert!(rete.agenda.is_empty());

        // The inner NCC's blocking drains as a nested batch while the outer
        // batch still holds reservations; the counter exhausts inside it.
        rete.next_block_order = u64::MAX - 3;
        let id = facts.assert_ordered(b, smallvec![]);
        rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
        assert_eq!(rete.agenda.len(), 3);
        assert!(rete.next_block_order < u64::MAX - 3);
        assert!(rete.pending_ncc_results.is_none());
        rete.validate_block_orders().unwrap();
        rete.validate_snapshot(&facts, &symbols).unwrap();
    }

    #[test]
    fn ncc_queued_replacement_suppresses_mid_batch_unblocking() {
        let mut symbols = SymbolTable::new();
        let (mut rete, item, blocker, reason) =
            build_ncc_rule_item_not_and_block_reason(&mut symbols);
        let mut facts = FactBase::new();
        for relation in [item, blocker] {
            let id = facts.assert_ordered(relation, smallvec![Value::Integer(1)]);
            rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
        }
        let original = facts.assert_ordered(reason, smallvec![Value::Integer(1)]);
        rete.assert_fact(original, &facts.get(original).unwrap().fact, &facts);
        assert!(rete.agenda.is_empty());

        // Stage the state encountered when one nested result disappears while
        // its replacement is queued in the surrounding right notification.
        rete.pending_ncc_results = Some(NccResultBatch::default());
        let replacement = facts.assert_ordered(reason, smallvec![Value::Integer(1)]);
        let created = rete.assert_fact(replacement, &facts.get(replacement).unwrap().fact, &facts);
        assert!(created.is_empty());
        let original_fact = facts.get(original).unwrap().fact.clone();
        facts.retract(original);
        rete.retract_fact(original, &original_fact, &facts);
        assert!(
            rete.agenda.is_empty(),
            "queued support prevents a transient pass-through"
        );
        let mut drive = rete.hostless(&facts);
        drive.flush_ncc_result_batch();
        assert!(drive.new_activations.is_empty());
        drop(drive);
        assert!(rete.agenda.is_empty());
        rete.validate_snapshot(&facts, &symbols).unwrap();
    }

    #[test]
    fn ncc_queued_support_does_not_create_a_transient_activation() {
        let mut symbols = SymbolTable::new();
        let (mut rete, item, blocker, reason) =
            build_ncc_rule_item_not_and_block_reason(&mut symbols);
        let mut facts = FactBase::new();
        for relation in [blocker, reason, item] {
            let id = facts.assert_ordered(relation, smallvec![Value::Integer(1)]);
            // The final item creates a fresh outer parent with an already
            // matching conjunction. No activation event may escape, even one
            // immediately canceled before the final agenda is inspected.
            let created = rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
            assert!(created.is_empty());
        }
        assert!(rete.agenda.is_empty());
        assert!(rete.pending_ncc_results.is_none());
        rete.validate_snapshot(&facts, &symbols).unwrap();
    }

    #[test]
    fn ncc_node_block_unblock_cycle_on_result_assert_and_retract() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, item_sym, block_sym, reason_sym) =
            build_ncc_rule_item_not_and_block_reason(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let x = Value::Integer(1);

        // (item 1) => no conjunction result yet, so NCC passes through
        let item_id = fact_base.assert_ordered(item_sym, smallvec![x.clone()]);
        let item_fact = fact_base.get(item_id).unwrap().fact.clone();
        rete.assert_fact(item_id, &item_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();

        // (block 1) alone is not enough for conjunction; still unblocked
        let block_id = fact_base.assert_ordered(block_sym, smallvec![x.clone()]);
        let block_fact = fact_base.get(block_id).unwrap().fact.clone();
        rete.assert_fact(block_id, &block_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();

        // (reason 1) completes conjunction => NCC result count 0->1, pass-through retracted
        let reason_id = fact_base.assert_ordered(reason_sym, smallvec![x.clone()]);
        let reason_fact = fact_base.get(reason_id).unwrap().fact.clone();
        rete.assert_fact(reason_id, &reason_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0);
        rete.debug_assert_consistency();

        // Retract (reason 1) => NCC result count 1->0, pass-through restored
        fact_base.retract(reason_id);
        rete.retract_fact(reason_id, &reason_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();

        // Re-assert reason => blocked again
        let reason_reasserted_id = fact_base.assert_ordered(reason_sym, smallvec![x.clone()]);
        let reason_reasserted_fact = fact_base.get(reason_reasserted_id).unwrap().fact.clone();
        rete.assert_fact(reason_reasserted_id, &reason_reasserted_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 0);
        rete.debug_assert_consistency();

        // Retract block this time => conjunction breaks, unblocked again
        fact_base.retract(block_id);
        rete.retract_fact(block_id, &block_fact, &fact_base);
        assert_eq!(rete.agenda.len(), 1);
        rete.debug_assert_consistency();
    }

    #[test]
    fn ncc_node_retract_parent_cleans_up_subnetwork_state() {
        let mut symbol_table = SymbolTable::new();
        let (mut rete, item_sym, block_sym, reason_sym) =
            build_ncc_rule_item_not_and_block_reason(&mut symbol_table);
        let mut fact_base = FactBase::new();

        let x = Value::Integer(1);

        let item_id = fact_base.assert_ordered(item_sym, smallvec![x.clone()]);
        let item_fact = fact_base.get(item_id).unwrap().fact.clone();
        rete.assert_fact(item_id, &item_fact, &fact_base);

        let block_id = fact_base.assert_ordered(block_sym, smallvec![x.clone()]);
        let block_fact = fact_base.get(block_id).unwrap().fact.clone();
        rete.assert_fact(block_id, &block_fact, &fact_base);

        let reason_id = fact_base.assert_ordered(reason_sym, smallvec![x]);
        let reason_fact = fact_base.get(reason_id).unwrap().fact.clone();
        rete.assert_fact(reason_id, &reason_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0, "blocked before parent retract");

        fact_base.retract(item_id);
        rete.retract_fact(item_id, &item_fact, &fact_base);

        assert_eq!(rete.agenda.len(), 0);
        assert_only_root_token(&rete);
        rete.debug_assert_consistency();
    }

    #[test]
    fn disable_rule_removes_existing_activations_and_blocks_new_ones() {
        use crate::compiler::{CompilableCondition, CompilablePattern, ReteCompiler};

        let mut symbol_table = SymbolTable::new();
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();

        let relation = symbol_table
            .intern_symbol("go", crate::encoding::StringEncoding::Utf8)
            .expect("symbol intern");
        let var_x = symbol_table
            .intern_symbol("?x", crate::encoding::StringEncoding::Utf8)
            .expect("var symbol");

        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let rule_id = compiler.allocate_rule_id();
        compiler
            .compile_conditions(
                &mut rete,
                &fact_base,
                rule_id,
                Salience::DEFAULT,
                &[CompilableCondition::Pattern(pattern)],
            )
            .expect("compile");

        let fact_id = fact_base.assert_ordered(relation, smallvec![Value::Integer(1)]);
        let fact = fact_base.get(fact_id).unwrap().fact.clone();
        rete.assert_fact(fact_id, &fact, &fact_base);
        assert_eq!(
            rete.agenda.len(),
            1,
            "activation should exist before disable"
        );

        rete.disable_rule(rule_id);
        assert_eq!(
            rete.agenda.len(),
            0,
            "existing activation should be removed"
        );

        let fact_id2 = fact_base.assert_ordered(relation, smallvec![Value::Integer(2)]);
        let fact2 = fact_base.get(fact_id2).unwrap().fact.clone();
        rete.assert_fact(fact_id2, &fact2, &fact_base);
        assert_eq!(
            rete.agenda.len(),
            0,
            "disabled rule should not create new activations"
        );
    }

    // -----------------------------------------------------------------------
    // Property-based tests
    // -----------------------------------------------------------------------

    /// Build a single-pattern rule `(person) => activation`. Returns the fully wired
    /// `(person_symbol, rule_id)`. Callers supply their own `SymbolTable`/`FactBase`.
    fn build_single_pattern_rule(
        rete: &mut ReteNetwork,
        symbol_table: &mut SymbolTable,
    ) -> (Symbol, RuleId) {
        let person = make_symbol(symbol_table, "person");
        let entry_type = AlphaEntryType::OrderedRelation(person);
        let entry_node = rete.alpha.create_entry_node(entry_type);
        let alpha_mem_id = rete.alpha.create_memory(entry_node);
        let root_id = rete.beta.root_id();
        let (join_id, _) = rete
            .beta
            .create_join_node(root_id, alpha_mem_id, vec![], vec![]);
        let rule_id = RuleId(1);
        rete.beta
            .create_terminal_node(join_id, rule_id, Salience::DEFAULT);
        (person, rule_id)
    }

    proptest! {
        /// Invariant: arbitrary sequences of assert/retract operations on a single-pattern
        /// rule network must leave the Rete in a consistent state after every operation.
        ///
        /// This exercises the core lifecycle: `assert_fact` followed later by `retract_fact`,
        /// with `debug_assert_consistency()` as the structural oracle after each step.
        #[test]
        fn assert_retract_cycles_maintain_consistency(
            ops in proptest::collection::vec(0u8..2u8, 0..30usize),
        ) {
            let mut rete = ReteNetwork::new();
            let mut fact_base = FactBase::new();
            let mut symbol_table = SymbolTable::new();

            let (person, _rule_id) = build_single_pattern_rule(&mut rete, &mut symbol_table);

            // Track live (fact_id, fact) pairs so we can retract them
            let mut live_facts: Vec<(FactId, Fact)> = Vec::new();

            for op in ops {
                if op == 0 || live_facts.is_empty() {
                    // Assert a new fact with a distinguishing integer field.
                    // live_facts.len() stays <= 30 (bounded by ops.len()), so no wrap.
                    #[allow(clippy::cast_possible_wrap)]
                    let discriminant = live_facts.len() as i64;
                    let fact_id = fact_base.assert_ordered(person, smallvec![Value::Integer(discriminant)]);
                    let fact = fact_base.get(fact_id).expect("just asserted").fact.clone();
                    rete.assert_fact(fact_id, &fact, &fact_base);
                    live_facts.push((fact_id, fact));
                } else {
                    // Retract the first live fact (deterministic pick for reproducibility)
                    let (fact_id, fact) = live_facts.remove(0);
                    fact_base.retract(fact_id);
                    rete.retract_fact(fact_id, &fact, &fact_base);
                }

                // Structural oracle: must hold after every single operation
                rete.debug_assert_consistency();
            }
        }
    }

    proptest! {
        /// Invariant: assert N facts then retract them all must produce a completely
        /// clean network (empty agenda, empty token store).
        ///
        /// This verifies the "full drain" postcondition: after every fact is removed
        /// the network returns to its initial runtime state.
        #[test]
        fn assert_retract_is_clean(
            n in 1usize..20usize,
        ) {
            let mut rete = ReteNetwork::new();
            let mut fact_base = FactBase::new();
            let mut symbol_table = SymbolTable::new();

            let (person, _rule_id) = build_single_pattern_rule(&mut rete, &mut symbol_table);

            // Assert N facts (n bounded to < 20, so i64::try_from is infallible)
            let mut live: Vec<(FactId, Fact)> = (0..n)
                .map(|i| {
                    let discriminant = i64::try_from(i).unwrap_or(0);
                    let fid =
                        fact_base.assert_ordered(person, smallvec![Value::Integer(discriminant)]);
                    let fact = fact_base.get(fid).unwrap().fact.clone();
                    rete.assert_fact(fid, &fact, &fact_base);
                    (fid, fact)
                })
                .collect();

            // Each assert should produce one activation
            prop_assert_eq!(rete.agenda.len(), n,
                "expected {} activations after asserting {} facts", n, n);

            // Retract all in order
            for (fid, fact) in live.drain(..) {
                fact_base.retract(fid);
                rete.retract_fact(fid, &fact, &fact_base);
            }

            // Postcondition: only the permanent empty-prefix token remains.
            prop_assert!(rete.agenda.is_empty(),
                "agenda must be empty after all facts retracted");
            prop_assert_eq!(rete.token_store.len(), 1,
                "only the root token may remain after all facts are retracted");

            // Structural oracle must still pass
            rete.debug_assert_consistency();
        }
    }

    proptest! {
        /// Invariant: a disabled rule must never produce activations regardless of
        /// how many matching facts are asserted.
        ///
        /// `disable_rule` must (a) drain any existing activations for that rule and
        /// (b) prevent new activations from being created for future asserts.
        #[test]
        fn disabled_rule_produces_no_activations(
            n in 0usize..15usize,
        ) {
            let mut rete = ReteNetwork::new();
            let mut fact_base = FactBase::new();
            let mut symbol_table = SymbolTable::new();

            let (person, rule_id) = build_single_pattern_rule(&mut rete, &mut symbol_table);

            // Disable the rule before asserting any facts
            rete.disable_rule(rule_id);

            // Assert N matching facts; none should reach the agenda
            // n bounded to < 15, so i64::try_from is infallible
            for i in 0..n {
                let discriminant = i64::try_from(i).unwrap_or(0);
                let fid =
                    fact_base.assert_ordered(person, smallvec![Value::Integer(discriminant)]);
                let fact = fact_base.get(fid).unwrap().fact.clone();
                let acts = rete.assert_fact(fid, &fact, &fact_base);

                // Postcondition: disabled rule produces zero activations per assert
                prop_assert!(acts.is_empty(),
                    "disabled rule must not produce activations on assert");
                // Structural oracle after each operation
                rete.debug_assert_consistency();
            }

            // Postcondition: agenda must remain empty throughout
            prop_assert!(rete.agenda.is_empty(),
                "agenda must stay empty when rule is disabled");
        }
    }

    proptest! {
        /// Invariant: `clear_working_memory` resets all runtime state while preserving
        /// the compiled network structure. After clearing, newly asserted matching facts
        /// must still produce activations (network is structurally intact).
        #[test]
        fn clear_working_memory_preserves_structure(
            pre_count in 1usize..10usize,
            post_count in 1usize..10usize,
        ) {
            let mut rete = ReteNetwork::new();
            let mut fact_base_pre = FactBase::new();
            let mut symbol_table = SymbolTable::new();

            let (person, _rule_id) = build_single_pattern_rule(&mut rete, &mut symbol_table);

            // Assert some facts to populate runtime state (pre_count bounded to < 10)
            for i in 0..pre_count {
                let discriminant = i64::try_from(i).unwrap_or(0);
                let fid =
                    fact_base_pre.assert_ordered(person, smallvec![Value::Integer(discriminant)]);
                let fact = fact_base_pre.get(fid).unwrap().fact.clone();
                rete.assert_fact(fid, &fact, &fact_base_pre);
            }

            prop_assert_eq!(rete.agenda.len(), pre_count,
                "should have {} activations before clear", pre_count);

            // Clear all working memory
            rete.clear_working_memory();

            // Postcondition: agenda is empty after clear
            prop_assert!(rete.agenda.is_empty(),
                "agenda must be empty after clear_working_memory");

            // Structural oracle: network structure still consistent
            rete.debug_assert_consistency();

            // Postcondition: asserting new facts into a fresh FactBase still
            // produces activations — the compiled network is intact
            let mut fact_base_post = FactBase::new();
            // post_count bounded to < 10, so i64::try_from is infallible
            for i in 0..post_count {
                let discriminant = i64::try_from(i).unwrap_or(0);
                let fid = fact_base_post
                    .assert_ordered(person, smallvec![Value::Integer(discriminant)]);
                let fact = fact_base_post.get(fid).unwrap().fact.clone();
                let acts = rete.assert_fact(fid, &fact, &fact_base_post);

                prop_assert_eq!(acts.len(), 1,
                    "each new fact must still produce one activation post-clear");
                rete.debug_assert_consistency();
            }

            prop_assert_eq!(rete.agenda.len(), post_count,
                "should have {} activations from post-clear asserts", post_count);
        }
    }

    proptest! {
        /// Invariant: join test evaluation is consistent — for a two-pattern rule
        /// (base ?x)(target ?x), only facts with matching first-field values produce
        /// activations. Facts with distinct values from ?x must not match.
        ///
        /// This exercises `evaluate_join` through the full `assert_fact` path.
        #[test]
        fn join_test_evaluation_consistency(
            base_val in proptest::num::i64::ANY,
            matching_count in 1usize..5usize,
            nonmatching_count in 1usize..5usize,
        ) {
            use crate::binding::VarId;

            let mut rete = ReteNetwork::new();
            let mut fact_base = FactBase::new();
            let mut symbol_table = SymbolTable::new();

            let base_rel = make_symbol(&mut symbol_table, "base");
            let target_rel = make_symbol(&mut symbol_table, "target");

            // Build rule: (base ?x) (target ?x) — join test: target field 0 == ?x
            let base_entry = rete
                .alpha
                .create_entry_node(AlphaEntryType::OrderedRelation(base_rel));
            let base_alpha = rete.alpha.create_memory(base_entry);

            let target_entry = rete
                .alpha
                .create_entry_node(AlphaEntryType::OrderedRelation(target_rel));
            let target_alpha = rete.alpha.create_memory(target_entry);

            let root = rete.beta.root_id();
            let var_x = VarId(0);
            let (join1, _) = rete.beta.create_join_node(
                root,
                base_alpha,
                vec![],
                vec![(SlotIndex::Ordered(0), var_x)],
            );
            let (join2, _) = rete.beta.create_join_node(
                join1,
                target_alpha,
                vec![JoinTest {
                    alpha_slot: SlotIndex::Ordered(0),
                    beta_var: var_x,
                    test_type: JoinTestType::Equal,
                }],
                vec![],
            );
            rete.beta.create_terminal_node(join2, RuleId(99), Salience::DEFAULT);

            // Assert the base fact binding ?x = base_val
            let base_fid = fact_base.assert_ordered(base_rel, smallvec![Value::Integer(base_val)]);
            let base_fact = fact_base.get(base_fid).unwrap().fact.clone();
            let base_acts = rete.assert_fact(base_fid, &base_fact, &fact_base);

            // No target facts yet — no activations
            prop_assert!(base_acts.is_empty(),
                "no activations expected before any target facts");

            // Assert `matching_count` target facts with value == base_val
            // Each should produce exactly one activation (joined with the base token)
            let mut total_activations = 0usize;
            for _ in 0..matching_count {
                let fid = fact_base.assert_ordered(target_rel, smallvec![Value::Integer(base_val)]);
                let fact = fact_base.get(fid).unwrap().fact.clone();
                let acts = rete.assert_fact(fid, &fact, &fact_base);
                // Postcondition: each matching target produces exactly one activation
                prop_assert_eq!(acts.len(), 1,
                    "matching target value must produce one activation per assert");
                total_activations += 1;
            }

            // Assert `nonmatching_count` target facts with value != base_val (use base_val+1)
            let other_val = base_val.wrapping_add(1);
            for _ in 0..nonmatching_count {
                let fid = fact_base.assert_ordered(target_rel, smallvec![Value::Integer(other_val)]);
                let fact = fact_base.get(fid).unwrap().fact.clone();
                let acts = rete.assert_fact(fid, &fact, &fact_base);
                // Postcondition: non-matching targets must not activate the rule
                prop_assert!(acts.is_empty(),
                    "non-matching target value must produce zero activations");
            }

            // Postcondition: total agenda activations == only the matching ones
            prop_assert_eq!(rete.agenda.len(), total_activations,
                "agenda should contain only activations from matching targets");

            // Structural oracle
            rete.debug_assert_consistency();
        }

        /// After asserting then retracting all facts through a multi-join network,
        /// beta memory variable indices are empty (no stale entries).
        #[test]
        fn beta_var_indices_empty_after_full_retraction(
            n_facts in 1..20_usize,
        ) {
            use crate::binding::VarId;

            let mut symbol_table = SymbolTable::new();
            let mut fact_base = FactBase::new();
            let mut rete = ReteNetwork::new();

            let rel_a = make_symbol(&mut symbol_table, "a");
            let rel_b = make_symbol(&mut symbol_table, "b");

            // Alpha path for relation "a"
            let a_entry = rete.alpha
                .create_entry_node(AlphaEntryType::OrderedRelation(rel_a));
            let a_mem = rete.alpha.create_memory(a_entry);

            // Alpha path for relation "b"
            let b_entry = rete.alpha
                .create_entry_node(AlphaEntryType::OrderedRelation(rel_b));
            let b_mem = rete.alpha.create_memory(b_entry);

            // Join node 1: matches (a ?x) — parent is root
            let var_x = VarId(0);
            let root = rete.beta.root_id();
            let (join1, join1_mem_id) = rete.beta.create_join_node(
                root,
                a_mem,
                vec![],
                vec![(SlotIndex::Ordered(0), var_x)],
            );

            // Request var index on join1's memory for var_x
            // (this simulates what the compiler does for the child join's equality test)
            if let Some(mem) = rete.beta.get_memory_mut(join1_mem_id) {
                mem.request_var_index_empty(var_x);
            }

            // Request alpha memory indexing
            if let Some(mem) = rete.alpha.get_memory_mut(b_mem) {
                mem.request_index(SlotIndex::Ordered(0), &fact_base);
            }

            // Join node 2: matches (b ?x) — joins on ?x
            let (join2, _join2_mem_id) = rete.beta.create_join_node(
                join1,
                b_mem,
                vec![JoinTest {
                    alpha_slot: SlotIndex::Ordered(0),
                    beta_var: var_x,
                    test_type: JoinTestType::Equal,
                }],
                vec![],
            );
            rete.beta.create_terminal_node(join2, RuleId(99), Salience::DEFAULT);

            // Assert n_facts for each relation with matching values
            let mut fact_ids = Vec::new();
            for i in 0..n_facts {
                let val = Value::Integer(i64::try_from(i).unwrap());
                let fid_a = fact_base.assert_ordered(rel_a, smallvec![val.clone()]);
                let fact_a = fact_base.get(fid_a).unwrap().fact.clone();
                rete.assert_fact(fid_a, &fact_a, &fact_base);
                fact_ids.push(fid_a);

                let fid_b = fact_base.assert_ordered(rel_b, smallvec![val]);
                let fact_b = fact_base.get(fid_b).unwrap().fact.clone();
                rete.assert_fact(fid_b, &fact_b, &fact_base);
                fact_ids.push(fid_b);
            }

            // Should have n_facts activations
            prop_assert_eq!(rete.agenda.len(), n_facts,
                "should have one activation per matching pair");
            rete.debug_assert_consistency();

            // Retract all facts
            for fid in &fact_ids {
                let fact = fact_base.get(*fid).unwrap().fact.clone();
                rete.retract_fact(*fid, &fact, &fact_base);
                fact_base.retract(*fid);
            }

            // After full retraction: agenda empty, only root token remains.
            prop_assert!(rete.agenda.is_empty(), "agenda must be empty after full retraction");
            prop_assert_eq!(rete.token_store.len(), 1,
                "only the root token may remain after full retraction");

            // Beta memory var indices must also be empty
            if let Some(mem) = rete.beta.get_memory(join1_mem_id) {
                prop_assert!(mem.is_empty(), "join1 beta memory must be empty");
                // Check that index has no entries
                for key_val in 0..i64::try_from(n_facts).unwrap() {
                    let atom_key = AtomKey::Integer(key_val);
                    let result = mem.lookup_by_var(var_x, &atom_key);
                    prop_assert!(
                        result.is_none() || result.unwrap().is_empty(),
                        "beta var index should be empty for key={} after full retraction",
                        key_val
                    );
                }
            }

            rete.debug_assert_consistency();
        }
    }

    // -----------------------------------------------------------------------
    // Unit tests for `values_join_eq`
    // -----------------------------------------------------------------------

    #[test]
    fn values_join_eq_same_type_equal() {
        use crate::encoding::StringEncoding;
        let mut symbol_table = SymbolTable::new();
        let sym = make_symbol(&mut symbol_table, "abc");

        assert_eq!(
            values_join_eq(&Value::Symbol(sym), &Value::Symbol(sym)),
            Some(true)
        );
        assert_eq!(
            values_join_eq(&Value::Integer(42), &Value::Integer(42)),
            Some(true)
        );
        assert_eq!(
            values_join_eq(&Value::Float(2.72), &Value::Float(2.72)),
            Some(true)
        );
        let s = FerricString::new("hello", StringEncoding::Ascii).unwrap();
        assert_eq!(
            values_join_eq(&Value::String(s.clone()), &Value::String(s)),
            Some(true)
        );
    }

    #[test]
    fn values_join_eq_same_type_unequal() {
        use crate::encoding::StringEncoding;
        let mut symbol_table = SymbolTable::new();
        let sym_a = make_symbol(&mut symbol_table, "abc");
        let sym_b = make_symbol(&mut symbol_table, "xyz");

        assert_eq!(
            values_join_eq(&Value::Symbol(sym_a), &Value::Symbol(sym_b)),
            Some(false)
        );
        assert_eq!(
            values_join_eq(&Value::Integer(1), &Value::Integer(2)),
            Some(false)
        );
        assert_eq!(
            values_join_eq(&Value::Float(1.0), &Value::Float(2.0)),
            Some(false)
        );
        let s1 = FerricString::new("hello", StringEncoding::Ascii).unwrap();
        let s2 = FerricString::new("world", StringEncoding::Ascii).unwrap();
        assert_eq!(
            values_join_eq(&Value::String(s1), &Value::String(s2)),
            Some(false)
        );
    }

    #[test]
    fn values_join_eq_cross_type_atomic_returns_some_false() {
        use crate::encoding::StringEncoding;
        let mut symbol_table = SymbolTable::new();
        let sym = make_symbol(&mut symbol_table, "abc");
        let s = FerricString::new("hello", StringEncoding::Ascii).unwrap();

        // Integer vs Symbol
        assert_eq!(
            values_join_eq(&Value::Integer(1), &Value::Symbol(sym)),
            Some(false)
        );
        assert_eq!(
            values_join_eq(&Value::Symbol(sym), &Value::Integer(1)),
            Some(false)
        );
        // Float vs String
        assert_eq!(
            values_join_eq(&Value::Float(1.0), &Value::String(s.clone())),
            Some(false)
        );
        assert_eq!(
            values_join_eq(&Value::String(s), &Value::Float(1.0)),
            Some(false)
        );
        // Integer vs Float (cross-type in the atom sense)
        assert_eq!(
            values_join_eq(&Value::Integer(1), &Value::Float(1.0)),
            Some(false)
        );
        assert_eq!(
            values_join_eq(&Value::Float(1.0), &Value::Integer(1)),
            Some(false)
        );
    }

    #[test]
    fn join_equality_compares_multifields_and_preserves_void_rejection() {
        let mf = Value::Multifield(Box::default());

        // Multifield vs atomic
        assert_eq!(values_join_eq(&mf, &Value::Integer(1)), Some(false));
        assert_eq!(values_join_eq(&Value::Integer(1), &mf), Some(false));
        // Multifield vs Multifield
        assert_eq!(
            values_join_eq(&mf, &Value::Multifield(Box::default())),
            Some(true)
        );
        let populated = Value::Multifield(Box::new([Value::Integer(1)].into_iter().collect()));
        assert_eq!(values_join_eq(&mf, &populated), Some(false));
        // Void vs atomic
        assert_eq!(values_join_eq(&Value::Void, &Value::Integer(1)), None);
        assert_eq!(values_join_eq(&Value::Integer(1), &Value::Void), None);
        // Void vs Void
        assert_eq!(values_join_eq(&Value::Void, &Value::Void), None);
        // Multifield vs Void
        assert_eq!(values_join_eq(&mf, &Value::Void), None);
        assert_eq!(values_join_eq(&Value::Void, &mf), None);
    }

    // -----------------------------------------------------------------------
    // Helper for integration tests
    // -----------------------------------------------------------------------

    /// Build a two-pattern rule: `(base ?x) (target <join_test> ?x)` => activation.
    fn build_two_pattern_rule_with_join_test(
        symbol_table: &mut SymbolTable,
        test_type: JoinTestType,
    ) -> (ReteNetwork, FactBase, Symbol, Symbol) {
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();

        let base_rel = make_symbol(symbol_table, "base");
        let target_rel = make_symbol(symbol_table, "target");

        let base_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(base_rel));
        let base_alpha = rete.alpha.create_memory(base_entry);
        let target_entry = rete
            .alpha
            .create_entry_node(AlphaEntryType::OrderedRelation(target_rel));
        let target_alpha = rete.alpha.create_memory(target_entry);

        let root = rete.beta.root_id();
        let var_x = VarId(0);
        let (join1, _) = rete.beta.create_join_node(
            root,
            base_alpha,
            vec![],
            vec![(SlotIndex::Ordered(0), var_x)],
        );
        let (join2, _) = rete.beta.create_join_node(
            join1,
            target_alpha,
            vec![JoinTest {
                alpha_slot: SlotIndex::Ordered(0),
                beta_var: var_x,
                test_type,
            }],
            vec![],
        );
        rete.beta
            .create_terminal_node(join2, RuleId(100), Salience::DEFAULT);

        (rete, fact_base, base_rel, target_rel)
    }

    // -----------------------------------------------------------------------
    // Integration tests: NotEqual join
    // -----------------------------------------------------------------------

    #[test]
    fn not_equal_join_same_type_equal_no_activation() {
        let mut st = SymbolTable::new();
        let (mut rete, mut fb, base_rel, target_rel) =
            build_two_pattern_rule_with_join_test(&mut st, JoinTestType::NotEqual);

        let base_id = fb.assert_ordered(base_rel, smallvec![Value::Integer(42)]);
        let base_fact = fb.get(base_id).unwrap().fact.clone();
        rete.assert_fact(base_id, &base_fact, &fb);

        let target_id = fb.assert_ordered(target_rel, smallvec![Value::Integer(42)]);
        let target_fact = fb.get(target_id).unwrap().fact.clone();
        let acts = rete.assert_fact(target_id, &target_fact, &fb);
        assert_eq!(
            acts.len(),
            0,
            "NotEqual with equal same-type values should not activate"
        );
    }

    #[test]
    fn not_equal_join_same_type_unequal_activates() {
        let mut st = SymbolTable::new();
        let (mut rete, mut fb, base_rel, target_rel) =
            build_two_pattern_rule_with_join_test(&mut st, JoinTestType::NotEqual);

        let base_id = fb.assert_ordered(base_rel, smallvec![Value::Integer(42)]);
        let base_fact = fb.get(base_id).unwrap().fact.clone();
        rete.assert_fact(base_id, &base_fact, &fb);

        let target_id = fb.assert_ordered(target_rel, smallvec![Value::Integer(99)]);
        let target_fact = fb.get(target_id).unwrap().fact.clone();
        let acts = rete.assert_fact(target_id, &target_fact, &fb);
        assert_eq!(
            acts.len(),
            1,
            "NotEqual with unequal same-type values should activate"
        );
    }

    #[test]
    fn not_equal_join_cross_type_activates() {
        let mut st = SymbolTable::new();
        let (mut rete, mut fb, base_rel, target_rel) =
            build_two_pattern_rule_with_join_test(&mut st, JoinTestType::NotEqual);

        // Base binds ?x to an integer
        let base_id = fb.assert_ordered(base_rel, smallvec![Value::Integer(42)]);
        let base_fact = fb.get(base_id).unwrap().fact.clone();
        rete.assert_fact(base_id, &base_fact, &fb);

        // Target has a symbol — cross-type, so NotEqual should pass (CLIPS: neq 42 abc → TRUE)
        let sym = make_symbol(&mut st, "abc");
        let target_id = fb.assert_ordered(target_rel, smallvec![Value::Symbol(sym)]);
        let target_fact = fb.get(target_id).unwrap().fact.clone();
        let acts = rete.assert_fact(target_id, &target_fact, &fb);
        assert_eq!(
            acts.len(),
            1,
            "NotEqual with cross-type values should activate (regression test)"
        );
    }

    // -----------------------------------------------------------------------
    // Integration tests: `neq` with an integer offset
    // -----------------------------------------------------------------------

    #[test]
    fn not_equal_offset_matching_offset_no_activation() {
        let mut st = SymbolTable::new();
        let (mut rete, mut fb, base_rel, target_rel) = build_two_pattern_rule_with_join_test(
            &mut st,
            JoinTestType::Compare(Comparison::new(ComparisonOp::NotEqual, 0, 1)),
        );

        // Base: (base 5), offset +1 → adjusted = 6
        let base_id = fb.assert_ordered(base_rel, smallvec![Value::Integer(5)]);
        let base_fact = fb.get(base_id).unwrap().fact.clone();
        rete.assert_fact(base_id, &base_fact, &fb);

        // Target: (target 6), fact_value=6, adjusted=6, equal → no activation
        let target_id = fb.assert_ordered(target_rel, smallvec![Value::Integer(6)]);
        let target_fact = fb.get(target_id).unwrap().fact.clone();
        let acts = rete.assert_fact(target_id, &target_fact, &fb);
        assert_eq!(acts.len(), 0, "an equal sum should not activate");
    }

    #[test]
    fn not_equal_offset_nonmatching_offset_activates() {
        let mut st = SymbolTable::new();
        let (mut rete, mut fb, base_rel, target_rel) = build_two_pattern_rule_with_join_test(
            &mut st,
            JoinTestType::Compare(Comparison::new(ComparisonOp::NotEqual, 0, 1)),
        );

        let base_id = fb.assert_ordered(base_rel, smallvec![Value::Integer(5)]);
        let base_fact = fb.get(base_id).unwrap().fact.clone();
        rete.assert_fact(base_id, &base_fact, &fb);

        // Target: (target 7), fact_value=7, adjusted=6, not equal → activation
        let target_id = fb.assert_ordered(target_rel, smallvec![Value::Integer(7)]);
        let target_fact = fb.get(target_id).unwrap().fact.clone();
        let acts = rete.assert_fact(target_id, &target_fact, &fb);
        assert_eq!(acts.len(), 1, "an unequal sum should activate");
    }

    #[test]
    fn not_equal_offset_non_numeric_no_activation() {
        let mut st = SymbolTable::new();
        let (mut rete, mut fb, base_rel, target_rel) = build_two_pattern_rule_with_join_test(
            &mut st,
            JoinTestType::Compare(Comparison::new(ComparisonOp::NotEqual, 0, 1)),
        );

        // Base has a symbol — can't compute integer offset
        let sym = make_symbol(&mut st, "abc");
        let base_id = fb.assert_ordered(base_rel, smallvec![Value::Symbol(sym)]);
        let base_fact = fb.get(base_id).unwrap().fact.clone();
        rete.assert_fact(base_id, &base_fact, &fb);

        let target_id = fb.assert_ordered(target_rel, smallvec![Value::Integer(7)]);
        let target_fact = fb.get(target_id).unwrap().fact.clone();
        let acts = rete.assert_fact(target_id, &target_fact, &fb);
        assert_eq!(
            acts.len(),
            0,
            "`(+ abc 1)` is an error, so nothing should activate"
        );
    }

    // -----------------------------------------------------------------------
    // Property tests for values_join_eq and negated join semantics
    // -----------------------------------------------------------------------

    proptest! {
        /// Reflexivity: values_join_eq(v, v) is Some(true) for all integer/float values.
        #[test]
        fn values_join_eq_reflexive_for_atomics(
            i in proptest::num::i64::ANY,
            f in proptest::num::f64::ANY,
        ) {
            prop_assert_eq!(
                values_join_eq(&Value::Integer(i), &Value::Integer(i)),
                Some(true),
                "integer reflexivity"
            );
            prop_assert_eq!(
                values_join_eq(&Value::Float(f), &Value::Float(f)),
                Some(true),
                "float reflexivity (bitwise)"
            );
        }

        /// Symmetry: values_join_eq(a, b) == values_join_eq(b, a) for cross-type pairs.
        #[test]
        fn values_join_eq_symmetric(
            a_int in proptest::num::i64::ANY,
            b_float in proptest::num::f64::ANY,
        ) {
            let a = Value::Integer(a_int);
            let b = Value::Float(b_float);
            prop_assert_eq!(
                values_join_eq(&a, &b),
                values_join_eq(&b, &a),
                "symmetry for Integer vs Float"
            );
        }

        /// For same-type integer values, NotEqual is the logical negation of Equal.
        #[test]
        fn not_equal_is_negation_of_equal_for_integers(
            base_val in proptest::num::i64::ANY,
            target_val in proptest::num::i64::ANY,
        ) {
            let base = Value::Integer(base_val);
            let target = Value::Integer(target_val);

            let eq_result = values_join_eq(&base, &target).unwrap_or(false);
            let neq_result = values_join_eq(&base, &target).is_some_and(|eq| !eq);

            prop_assert_eq!(eq_result, !neq_result,
                "for same-type atomics, NotEqual must be the negation of Equal");
        }

        /// Cross-type atomic comparisons: Equal is always false, NotEqual is always true.
        #[test]
        fn cross_type_atomic_not_equal_always_true(
            i in proptest::num::i64::ANY,
            f in proptest::num::f64::ANY,
        ) {
            let int_val = Value::Integer(i);
            let float_val = Value::Float(f);

            let eq_result = values_join_eq(&int_val, &float_val).unwrap_or(false);
            prop_assert!(!eq_result, "cross-type Equal must be false");

            let neq_result = values_join_eq(&int_val, &float_val).is_some_and(|eq| !eq);
            prop_assert!(neq_result, "cross-type NotEqual must be true");
        }
    }

    use crate::compiler::{CompilablePattern, CompilableRule, CompileResult, ReteCompiler};
    use crate::sequence::{SequenceField, SequenceSegment, SequenceSource};
    use crate::value::Multifield;

    struct PrefixIndexFixture {
        symbols: SymbolTable,
        compiler: ReteCompiler,
        rete: ReteNetwork,
        facts: FactBase,
        key_relation: Symbol,
        row_relation: Symbol,
        variable: Symbol,
        key_pattern: CompilablePattern,
        row_pattern: CompilablePattern,
    }

    impl PrefixIndexFixture {
        fn new(prefix: usize) -> Self {
            let mut symbols = SymbolTable::new();
            let key_relation = make_symbol(&mut symbols, "prefix-key");
            let row_relation = make_symbol(&mut symbols, "prefix-row");
            let variable = make_symbol(&mut symbols, "x");
            let key_pattern = CompilablePattern {
                fact_variable: None,
                entry_type: AlphaEntryType::OrderedRelation(key_relation),
                constant_tests: vec![],
                sequence: None,
                variable_slots: vec![(SlotIndex::Ordered(0), variable)],
                negated_variable_slots: vec![],
                negated: false,
                exists: false,
                path: None,
                walk: None,
                conditions: Vec::new(),
            };
            let mut fields = vec![SequenceField::Single; prefix + 1];
            fields.push(SequenceField::Multi);
            let row_pattern = CompilablePattern {
                fact_variable: None,
                entry_type: AlphaEntryType::OrderedRelation(row_relation),
                constant_tests: vec![],
                sequence: Some(SequencePattern {
                    segments: vec![SequenceSegment {
                        source: SequenceSource::Ordered,
                        fields,
                    }],
                    tests: vec![],
                }),
                variable_slots: vec![(SlotIndex::Ordered(prefix), variable)],
                negated_variable_slots: vec![],
                negated: false,
                exists: false,
                path: None,
                walk: None,
                conditions: Vec::new(),
            };
            Self {
                symbols,
                compiler: ReteCompiler::new(),
                rete: ReteNetwork::new(),
                facts: FactBase::new(),
                key_relation,
                row_relation,
                variable,
                key_pattern,
                row_pattern,
            }
        }

        fn compile(&mut self, patterns: Vec<CompilablePattern>) -> CompileResult {
            let rule = CompilableRule {
                rule_id: self.compiler.allocate_rule_id(),
                salience: Salience::DEFAULT,
                patterns,
            };
            self.compiler
                .compile_rule(&mut self.rete, &self.facts, &rule)
                .unwrap()
        }

        fn compile_pair(&mut self) -> CompileResult {
            self.compile(vec![self.key_pattern.clone(), self.row_pattern.clone()])
        }

        fn assert(&mut self, relation: Symbol, fields: Vec<Value>) -> FactId {
            let id = self
                .facts
                .assert_ordered(relation, fields.into_iter().collect());
            let fact = self.facts.get(id).unwrap().fact.clone();
            self.rete.assert_fact(id, &fact, &self.facts);
            id
        }

        fn retract(&mut self, id: FactId) {
            let fact = self.facts.get(id).unwrap().fact.clone();
            self.rete.retract_fact(id, &fact, &self.facts);
            self.facts.retract(id).unwrap();
        }

        fn firing_count(&self, result: &CompileResult) -> usize {
            self.rete
                .agenda
                .iter_activations()
                .filter(|activation| activation.rule == result.rule_id)
                .count()
        }
    }

    fn prefix_join(rete: &ReteNetwork, result: &CompileResult) -> NodeId {
        let BetaNode::Terminal { parent, .. } = rete.beta.get_node(result.terminal_node).unwrap()
        else {
            panic!("expected terminal")
        };
        *parent
    }

    fn prefix_parent_memory(rete: &ReteNetwork, join: NodeId) -> &BetaMemory {
        let BetaNode::Join { parent, .. } = rete.beta.get_node(join).unwrap() else {
            panic!("expected join")
        };
        let memory = rete.beta.memory_id_for_node(*parent).unwrap();
        rete.beta.get_memory(memory).unwrap()
    }

    fn prefix_parent_token(rete: &ReteNetwork, join: NodeId, key: FactId) -> TokenId {
        prefix_parent_memory(rete, join)
            .iter()
            .find(|id| rete.token_store.get(*id).unwrap().fact == Some(key))
            .unwrap()
    }

    fn prefix_left_candidates(
        rete: &ReteNetwork,
        join: NodeId,
        parent: TokenId,
    ) -> SmallVec<[FactId; 8]> {
        let BetaNode::Join {
            alpha_memory,
            tests,
            sequence,
            ..
        } = rete.beta.get_node(join).unwrap()
        else {
            panic!("expected join")
        };
        collect_candidate_facts(
            rete.alpha.get_memory(*alpha_memory).unwrap(),
            indexable_tests(tests, sequence.as_deref()),
            &rete.token_store.get(parent).unwrap().bindings,
        )
    }

    fn prefix_assert_narrowed(
        fixture: &PrefixIndexFixture,
        result: &CompileResult,
        key: FactId,
        row: FactId,
    ) {
        let join = prefix_join(&fixture.rete, result);
        let parent = prefix_parent_token(&fixture.rete, join, key);
        assert_eq!(
            prefix_left_candidates(&fixture.rete, join, parent).as_slice(),
            &[row]
        );
        let row_fact = &fixture.facts.get(row).unwrap().fact;
        assert_eq!(
            fixture
                .rete
                .right_parent_candidates(join, row_fact)
                .as_slice(),
            &[parent]
        );
    }

    fn prefix_row_fields(prefix: usize, key: Value, tail: bool) -> Vec<Value> {
        let mut fields = vec![Value::Integer(-1); prefix];
        fields.push(key);
        if tail {
            fields.extend([Value::Integer(100), Value::Integer(200)]);
        }
        fields
    }

    #[test]
    fn ordered_prefix_indexes_narrow_both_arrival_directions() {
        for prefix in [0, 1] {
            for rows_first in [false, true] {
                let mut fixture = PrefixIndexFixture::new(prefix);
                let result = fixture.compile_pair();
                let join = prefix_join(&fixture.rete, &result);
                let variable = result.var_map.lookup(fixture.variable).unwrap();
                assert!(fixture
                    .rete
                    .alpha
                    .get_memory(result.alpha_memories[1])
                    .unwrap()
                    .is_slot_indexed(SlotIndex::Ordered(prefix)));
                assert!(prefix_parent_memory(&fixture.rete, join).is_var_indexed(variable));

                let mut keys = Vec::new();
                let mut rows = Vec::new();
                for side in [rows_first, !rows_first] {
                    for key in 0..24 {
                        let value = Value::Integer(key);
                        if side {
                            let fields = prefix_row_fields(prefix, value, key % 2 == 0);
                            rows.push(fixture.assert(fixture.row_relation, fields));
                        } else {
                            keys.push(fixture.assert(fixture.key_relation, vec![value]));
                        }
                    }
                }
                assert_eq!(fixture.firing_count(&result), 24);
                for (&key, &row) in keys.iter().zip(&rows) {
                    prefix_assert_narrowed(&fixture, &result, key, row);
                }

                let removed_row = rows[7];
                fixture.retract(removed_row);
                let parent = prefix_parent_token(&fixture.rete, join, keys[7]);
                assert!(prefix_left_candidates(&fixture.rete, join, parent).is_empty());
                assert_eq!(fixture.firing_count(&result), 23);
                fixture.retract(keys[7]);
                assert!(prefix_parent_memory(&fixture.rete, join)
                    .lookup_by_var(variable, &AtomKey::Integer(7))
                    .map_or(true, SmallVec::is_empty));
                let key = fixture.assert(fixture.key_relation, vec![Value::Integer(7)]);
                let row = fixture.assert(
                    fixture.row_relation,
                    prefix_row_fields(prefix, Value::Integer(7), true),
                );
                assert_ne!(row, removed_row);
                prefix_assert_narrowed(&fixture, &result, key, row);
                assert_eq!(fixture.firing_count(&result), 24);
                fixture.rete.debug_assert_consistency();
            }
        }
    }

    #[test]
    fn ordered_prefix_indexes_backfill_shared_memories() {
        let mut fixture = PrefixIndexFixture::new(1);
        let key_seed = fixture.compile(vec![fixture.key_pattern.clone()]);
        let row_seed = fixture.compile(vec![fixture.row_pattern.clone()]);
        let mut pairs = Vec::new();
        for key in 0..24 {
            let key_id = fixture.assert(fixture.key_relation, vec![Value::Integer(key)]);
            let row_id = fixture.assert(
                fixture.row_relation,
                prefix_row_fields(1, Value::Integer(key), true),
            );
            pairs.push((key_id, row_id));
        }
        assert!(!fixture
            .rete
            .alpha
            .get_memory(row_seed.alpha_memories[0])
            .unwrap()
            .is_slot_indexed(SlotIndex::Ordered(1)));
        let result = fixture.compile_pair();
        assert_eq!(result.alpha_memories[0], key_seed.alpha_memories[0]);
        assert_eq!(result.alpha_memories[1], row_seed.alpha_memories[0]);
        let join = prefix_join(&fixture.rete, &result);
        let BetaNode::Join { parent, .. } = fixture.rete.beta.get_node(join).unwrap() else {
            panic!("expected join")
        };
        assert_eq!(*parent, prefix_join(&fixture.rete, &key_seed));
        assert_eq!(prefix_parent_memory(&fixture.rete, join).len(), 24);
        let variable = result.var_map.lookup(fixture.variable).unwrap();
        assert!(prefix_parent_memory(&fixture.rete, join).is_var_indexed(variable));
        assert!(fixture
            .rete
            .alpha
            .get_memory(result.alpha_memories[1])
            .unwrap()
            .is_slot_indexed(SlotIndex::Ordered(1)));
        for (key, row) in pairs {
            prefix_assert_narrowed(&fixture, &result, key, row);
        }
        assert_eq!(fixture.firing_count(&result), 24);
        fixture.rete.debug_assert_consistency();
    }

    #[test]
    fn ordered_prefix_index_skips_earlier_shifted_equality() {
        let mut fixture = PrefixIndexFixture::new(0);
        let y = make_symbol(&mut fixture.symbols, "y");
        fixture
            .key_pattern
            .variable_slots
            .push((SlotIndex::Ordered(1), y));
        fixture.row_pattern.sequence.as_mut().unwrap().segments[0].fields = vec![
            SequenceField::Single,
            SequenceField::Multi,
            SequenceField::Single,
        ];
        fixture.row_pattern.variable_slots = vec![
            (SlotIndex::Ordered(2), y),
            (SlotIndex::Ordered(0), fixture.variable),
        ];
        let result = fixture.compile_pair();
        let join = prefix_join(&fixture.rete, &result);
        let BetaNode::Join {
            tests, sequence, ..
        } = fixture.rete.beta.get_node(join).unwrap()
        else {
            panic!("expected join")
        };
        assert_eq!(tests[0].alpha_slot, SlotIndex::Ordered(2));
        assert_eq!(
            indexable_tests(tests, sequence.as_deref()).collect::<Vec<_>>(),
            vec![(
                SlotIndex::Ordered(0),
                result.var_map.lookup(fixture.variable).unwrap()
            )]
        );
        let memory = fixture
            .rete
            .alpha
            .get_memory(result.alpha_memories[1])
            .unwrap();
        assert!(memory.is_slot_indexed(SlotIndex::Ordered(0)));
        assert!(!memory.is_slot_indexed(SlotIndex::Ordered(2)));
        let mut pairs = Vec::new();
        for key in 0..24 {
            let key_id = fixture.assert(
                fixture.key_relation,
                vec![Value::Integer(key), Value::Integer(42)],
            );
            // Physical slot 2 is 200; logical slot 2 is the final value 42.
            let row_id = fixture.assert(
                fixture.row_relation,
                vec![
                    Value::Integer(key),
                    Value::Integer(100),
                    Value::Integer(200),
                    Value::Integer(42),
                ],
            );
            pairs.push((key_id, row_id));
        }
        for &(key, row) in &pairs {
            prefix_assert_narrowed(&fixture, &result, key, row);
        }
        assert_eq!(fixture.firing_count(&result), 24);
        let bad = fixture.assert(
            fixture.row_relation,
            vec![
                Value::Integer(7),
                Value::Integer(100),
                Value::Integer(200),
                Value::Integer(43),
            ],
        );
        assert_eq!(
            fixture
                .rete
                .right_parent_candidates(join, &fixture.facts.get(bad).unwrap().fact)
                .len(),
            1
        );
        assert_eq!(
            fixture.firing_count(&result),
            24,
            "remaining projected equality must reject"
        );
        fixture.rete.debug_assert_consistency();
    }

    #[test]
    fn ordered_prefix_non_atomic_keys_keep_scan_fallback() {
        let mut fixture = PrefixIndexFixture::new(0);
        let result = fixture.compile_pair();
        for key in 0..24 {
            fixture.assert(fixture.key_relation, vec![Value::Integer(key)]);
            fixture.assert(
                fixture.row_relation,
                prefix_row_fields(0, Value::Integer(key), true),
            );
        }
        let value = Value::Multifield(Box::new(
            [Value::Integer(8), Value::Integer(9)]
                .into_iter()
                .collect::<Multifield>(),
        ));
        let key = fixture.assert(fixture.key_relation, vec![value.clone()]);
        let row = fixture.assert(fixture.row_relation, prefix_row_fields(0, value, false));
        let join = prefix_join(&fixture.rete, &result);
        let parent = prefix_parent_token(&fixture.rete, join, key);
        let left = prefix_left_candidates(&fixture.rete, join, parent);
        assert_eq!(left.len(), 25);
        assert!(left.contains(&row));
        let right = fixture
            .rete
            .right_parent_candidates(join, &fixture.facts.get(row).unwrap().fact);
        assert_eq!(right.len(), 25);
        assert!(right.contains(&parent));
        assert_eq!(fixture.firing_count(&result), 25);
        fixture.rete.debug_assert_consistency();
    }

    #[test]
    fn ordered_prefix_index_preserves_multiple_split_tokens() {
        let mut fixture = PrefixIndexFixture::new(0);
        let sequence = fixture.row_pattern.sequence.as_mut().unwrap();
        sequence.segments[0].fields = vec![
            SequenceField::Single,
            SequenceField::Multi,
            SequenceField::Single,
            SequenceField::Multi,
        ];
        sequence.tests.push(ConstantTest {
            slot: SlotIndex::Ordered(2),
            test_type: ConstantTestType::Equal(AtomKey::Integer(99)),
        });
        let result = fixture.compile_pair();
        let mut pairs = Vec::new();
        for key in 0..24 {
            let key_id = fixture.assert(fixture.key_relation, vec![Value::Integer(key)]);
            let row_id = fixture.assert(
                fixture.row_relation,
                vec![
                    Value::Integer(key),
                    Value::Integer(10),
                    Value::Integer(99),
                    Value::Integer(20),
                    Value::Integer(99),
                    Value::Integer(30),
                ],
            );
            pairs.push((key_id, row_id));
        }
        for &(key, row) in &pairs {
            prefix_assert_narrowed(&fixture, &result, key, row);
        }
        assert_eq!(fixture.firing_count(&result), 48);
        fixture.retract(pairs[7].1);
        assert_eq!(fixture.firing_count(&result), 46);
        fixture.rete.debug_assert_consistency();
    }

    #[test]
    fn ordered_prefix_index_filters_capture_shifted_and_non_equality_tests() {
        let tests = [
            JoinTest {
                alpha_slot: SlotIndex::Ordered(0),
                beta_var: VarId(0),
                test_type: JoinTestType::NotEqual,
            },
            JoinTest {
                alpha_slot: SlotIndex::Ordered(1),
                beta_var: VarId(1),
                test_type: JoinTestType::Equal,
            },
            JoinTest {
                alpha_slot: SlotIndex::Ordered(2),
                beta_var: VarId(2),
                test_type: JoinTestType::Equal,
            },
        ];
        let sequence = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![
                    SequenceField::Single,
                    SequenceField::Multi,
                    SequenceField::Single,
                ],
            }],
            tests: vec![],
        };
        assert!(indexable_tests(&tests, Some(&sequence)).next().is_none());
        assert_eq!(
            indexable_tests(&tests, None).collect::<Vec<_>>(),
            vec![
                (SlotIndex::Ordered(1), VarId(1)),
                (SlotIndex::Ordered(2), VarId(2)),
            ]
        );
    }

    #[test]
    fn template_single_element_multislot_is_not_a_physical_index_key() {
        let sequence = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::TemplateSlot(0),
                fields: vec![SequenceField::Single],
            }],
            tests: vec![],
        };
        sequence.validate().unwrap();
        let tests = [JoinTest {
            alpha_slot: SlotIndex::Template(0),
            beta_var: VarId(0),
            test_type: JoinTestType::Equal,
        }];

        // The projection is one scalar; the physical slot can hold [scalar].
        assert!(indexable_tests(&tests, Some(&sequence)).next().is_none());
        assert_eq!(
            indexable_tests(&tests, None).collect::<Vec<_>>(),
            vec![(SlotIndex::Template(0), VarId(0))]
        );
    }

    #[test]
    fn template_written_order_prefix_is_not_a_physical_index_key() {
        let sequence = SequencePattern {
            segments: vec![
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(1),
                    fields: vec![SequenceField::Single],
                },
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(2),
                    fields: vec![SequenceField::Multi],
                },
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(0),
                    fields: vec![SequenceField::Single],
                },
            ],
            tests: vec![],
        };
        sequence.validate().unwrap();
        let tests = [JoinTest {
            alpha_slot: SlotIndex::Template(0),
            beta_var: VarId(0),
            test_type: JoinTestType::Equal,
        }];

        // Logical slot 0 precedes the Multi but comes from physical slot 1.
        assert!(indexable_tests(&tests, Some(&sequence)).next().is_none());
    }

    #[test]
    fn template_scalar_slot_keys_the_physical_index() {
        let sequence = SequencePattern {
            segments: vec![
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(2),
                    fields: vec![SequenceField::Multi, SequenceField::Single],
                },
                SequenceSegment {
                    source: SequenceSource::TemplateScalar(0),
                    fields: vec![SequenceField::Single],
                },
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(1),
                    fields: vec![SequenceField::Multi],
                },
            ],
            tests: vec![],
        };
        sequence.validate().unwrap();
        let tests: Vec<_> = (0..4)
            .map(|index| JoinTest {
                alpha_slot: SlotIndex::Template(index),
                beta_var: VarId(u16::try_from(index).unwrap()),
                test_type: JoinTestType::Equal,
            })
            .collect();

        // Only the scalar slot, written third, has a split-independent position.
        assert_eq!(
            indexable_tests(&tests, Some(&sequence)).collect::<Vec<_>>(),
            vec![(SlotIndex::Template(0), VarId(2))]
        );
    }
}

#[cfg(test)]
mod predicate_and_auto_focus_tests {
    use super::test_host::TestHost;
    use super::*;
    use crate::compiler::{CompilableCondition, CompilablePattern, ReteCompiler};
    use crate::{AlphaEntryType, Salience, StringEncoding, Symbol, SymbolTable};

    fn pattern(relation: Symbol) -> CompilableCondition {
        CompilableCondition::Pattern(CompilablePattern {
            fact_variable: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            sequence: None,
            variable_slots: vec![],
            negated_variable_slots: vec![],
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        })
    }

    fn assert_relation(host: &mut TestHost, relation: Symbol) -> FactId {
        let id = host.facts.assert_ordered(relation, SmallVec::new());
        host.assert(id);
        id
    }

    /// Build and prime a rule in a hosted network, as the runtime does.
    fn install(
        host: &mut TestHost,
        compiler: &mut ReteCompiler,
        rule: u32,
        conditions: &[CompilableCondition],
    ) {
        let plan = compiler
            .plan_conditions(Salience::DEFAULT, conditions.to_vec())
            .unwrap();
        let (_, priming) =
            compiler.build_condition_plan(&mut host.rete, &host.facts, RuleId(rule), plan);
        host.drive().prime_rule(&priming);
        host.rete.debug_assert_consistency();
    }

    struct Fixture {
        host: TestHost,
        symbols: SymbolTable,
        relation: Symbol,
        join: NodeId,
    }

    impl Fixture {
        fn new() -> Self {
            let mut symbols = SymbolTable::new();
            let relation = symbols
                .intern_symbol("item", StringEncoding::Ascii)
                .unwrap();
            // Breadth lists activations in creation order.
            let mut host = TestHost {
                rete: ReteNetwork::with_strategy(ConflictResolutionStrategy::Breadth),
                ..TestHost::default()
            };
            let entry = host
                .rete
                .alpha
                .create_entry_node(AlphaEntryType::OrderedRelation(relation));
            let alpha = host.rete.alpha.create_memory(entry);
            let root = host.rete.beta.root_id();
            let (join, _) = host.rete.beta.create_join_node(root, alpha, vec![], vec![]);
            Self {
                host,
                symbols,
                relation,
                join,
            }
        }

        fn rule(&mut self, rule: u32, predicates: u32, auto_focus: bool) {
            let rule = RuleId(rule);
            let rete = &mut self.host.rete;
            rete.set_rule_auto_focus(rule, auto_focus);
            let mut parent = self.join;
            for condition in 0..predicates {
                parent = rete
                    .beta
                    .create_predicate_node(parent, rule, condition, false)
                    .0;
            }
            rete.beta
                .create_terminal_node(parent, rule, Salience::DEFAULT);
        }

        fn relation_memory(&mut self, name: &str) -> (Symbol, AlphaMemoryId) {
            let relation = self
                .symbols
                .intern_symbol(name, StringEncoding::Ascii)
                .unwrap();
            let entry = self
                .host
                .rete
                .alpha
                .create_entry_node(AlphaEntryType::OrderedRelation(relation));
            (relation, self.host.rete.alpha.create_memory(entry))
        }

        fn ncc_rule(&mut self, predicates: u32) -> Symbol {
            let (blocker, alpha) = self.relation_memory("blocker");
            let rete = &mut self.host.rete;
            let memory = rete.beta.allocate_ncc_memory();
            let (ncc, _) = rete
                .beta
                .create_ncc_node(self.join, rete.beta.root_id(), memory);
            let (mut parent, _) = rete.beta.create_join_node(self.join, alpha, vec![], vec![]);
            for condition in 0..predicates {
                parent = rete
                    .beta
                    .create_predicate_node(parent, RuleId(1), condition, false)
                    .0;
            }
            let partner = rete.beta.create_ncc_partner(parent, ncc, memory);
            rete.beta.set_ncc_partner(ncc, partner);
            rete.beta
                .create_terminal_node(ncc, RuleId(1), Salience::DEFAULT);
            rete.set_rule_auto_focus(RuleId(1), true);
            blocker
        }

        fn assert(&mut self) -> FactId {
            assert_relation(&mut self.host, self.relation)
        }
    }

    #[test]
    fn auto_focus_notices_follow_traversal_order_through_predicates() {
        let mut fixture = Fixture::new();
        fixture.rule(1, 0, true);
        fixture.rule(2, 1, true);
        fixture.rule(3, 2, true);
        fixture.assert();
        assert_eq!(
            fixture.host.take_notices(),
            vec![RuleId(3), RuleId(2), RuleId(1)]
        );
    }

    #[test]
    fn auto_focus_failed_predicate_does_not_emit_a_notice() {
        let mut fixture = Fixture::new();
        fixture.rule(1, 0, true);
        fixture.rule(2, 1, true);
        fixture.host.failing = vec![(RuleId(2), 0)];
        fixture.assert();
        assert_eq!(fixture.host.take_notices(), vec![RuleId(1)]);
        assert_eq!(fixture.host.agenda_rules(), vec![RuleId(1)]);
    }

    #[test]
    fn auto_focus_disable_silences_later_activations_only() {
        let mut fixture = Fixture::new();
        fixture.rule(1, 0, true);
        fixture.rule(2, 1, true);
        fixture.assert();
        fixture.host.rete.disable_rule(RuleId(1));
        fixture.host.rete.disable_rule(RuleId(2));
        assert!(fixture.host.rete.agenda.is_empty());
        assert_eq!(fixture.host.take_notices(), vec![RuleId(2), RuleId(1)]);
        fixture.assert();
        assert!(fixture.host.take_notices().is_empty());
    }

    #[test]
    fn auto_focus_removal_unregisters_rule_and_rule_id_reuse_needs_registration() {
        let mut fixture = Fixture::new();
        fixture.rule(1, 0, true);
        fixture.assert();
        assert_eq!(fixture.host.take_notices(), vec![RuleId(1)]);
        fixture.host.rete.remove_rules(&[RuleId(1)]);
        assert!(!fixture.host.rete.rule_auto_focus(RuleId(1)));

        let root = fixture.host.rete.beta.root_id();
        let terminal =
            fixture
                .host
                .rete
                .beta
                .create_terminal_node(root, RuleId(1), Salience::DEFAULT);
        fixture.host.drive().activate_root_children(&[terminal]);
        assert!(fixture.host.take_notices().is_empty());
        fixture.host.rete.set_rule_auto_focus(RuleId(1), true);
        assert!(
            fixture.host.take_notices().is_empty(),
            "registration does not replay the agenda"
        );
        fixture.host.reset();
        assert_eq!(fixture.host.take_notices(), vec![RuleId(1)]);
    }

    #[test]
    fn auto_focus_reset_emits_flagged_root_activations() {
        let mut fixture = Fixture::new();
        fixture.rule(1, 0, true);
        fixture.rule(2, 1, true);
        let root_rule = RuleId(3);
        fixture.host.rete.set_rule_auto_focus(root_rule, true);
        let root = fixture.host.rete.beta.root_id();
        fixture
            .host
            .rete
            .beta
            .create_terminal_node(root, root_rule, Salience::DEFAULT);
        fixture.assert();
        assert_eq!(fixture.host.take_notices(), vec![RuleId(2), RuleId(1)]);
        fixture.host.reset();
        assert_eq!(fixture.host.take_notices(), vec![root_rule]);
        assert_eq!(fixture.host.agenda_rules(), vec![root_rule]);
    }

    #[test]
    fn auto_focus_retraction_unblocking_emits_a_notice_and_removal_keeps_it() {
        let mut fixture = Fixture::new();
        let (blocker, alpha) = fixture.relation_memory("blocker");
        let rete = &mut fixture.host.rete;
        let (negative, _, _) = rete.beta.create_negative_node(fixture.join, alpha, vec![]);
        rete.beta
            .create_terminal_node(negative, RuleId(1), Salience::DEFAULT);
        rete.set_rule_auto_focus(RuleId(1), true);
        let block = assert_relation(&mut fixture.host, blocker);
        let item = fixture.assert();
        assert!(fixture.host.take_notices().is_empty());
        fixture.host.retract(block);
        fixture.host.retract(item);
        assert!(fixture.host.rete.agenda.is_empty());
        assert_eq!(fixture.host.take_notices(), vec![RuleId(1)]);
    }

    #[test]
    fn auto_focus_late_ncc_distinguishes_fresh_and_existing_shared_results() {
        for shared_results in [false, true] {
            // A test CE after the NCC changes neither the match nor the push.
            for trailing_test in [false, true] {
                let mut symbols = SymbolTable::new();
                let [item, blocker, other] = ["item", "blocker", "other"]
                    .map(|name| symbols.intern_symbol(name, StringEncoding::Ascii).unwrap());
                let mut conditions = vec![
                    pattern(item),
                    CompilableCondition::Ncc(vec![pattern(blocker), pattern(other)]),
                ];
                let mut host = TestHost::default();
                let mut compiler = ReteCompiler::new();
                // Exercise both an already populated shared result memory and a
                // fresh right subnetwork below a populated shared left prefix.
                let early_conditions = if shared_results {
                    &conditions[..]
                } else {
                    &conditions[..1]
                };
                install(&mut host, &mut compiler, 1, early_conditions);
                assert_relation(&mut host, item);
                let block = assert_relation(&mut host, blocker);
                assert_relation(&mut host, other);
                if trailing_test {
                    conditions.push(CompilableCondition::Predicate {
                        condition_index: 0,
                        own_join: false,
                    });
                }
                host.rete.set_rule_auto_focus(RuleId(2), true);
                install(&mut host, &mut compiler, 2, &conditions);
                assert_eq!(
                    host.take_notices(),
                    if shared_results {
                        vec![]
                    } else {
                        vec![RuleId(2)]
                    },
                    "shared results: {shared_results}, trailing test: {trailing_test}"
                );
                host.rete.validate_snapshot(&host.facts, &symbols).unwrap();

                // A later real unblock still emits its historical focus event.
                host.retract(block);
                assert_eq!(host.take_notices(), vec![RuleId(2)]);
                host.rete.validate_snapshot(&host.facts, &symbols).unwrap();
            }
        }
    }

    #[test]
    fn ncc_decides_after_the_predicates_of_its_subnetwork() {
        for predicates in [1, 2] {
            for passed in [false, true] {
                let mut fixture = Fixture::new();
                fixture.rule(2, 0, true);
                let blocker = fixture.ncc_rule(predicates);
                if !passed {
                    fixture.host.failing = vec![(RuleId(1), predicates - 1)];
                }
                assert_relation(&mut fixture.host, blocker);
                fixture.assert();
                let expected = if passed {
                    vec![RuleId(2)]
                } else {
                    vec![RuleId(1), RuleId(2)]
                };
                assert_eq!(fixture.host.agenda_rules(), expected);
                assert_eq!(fixture.host.take_notices(), expected, "no transient match");
                fixture
                    .host
                    .rete
                    .validate_snapshot(&fixture.host.facts, &fixture.symbols)
                    .unwrap();
            }
        }
    }

    #[test]
    fn predicates_expand_in_place_between_their_siblings() {
        let mut fixture = Fixture::new();
        fixture.rule(1, 0, false);
        fixture.rule(2, 1, false);
        fixture.rule(3, 2, false);
        fixture.rule(4, 0, false);
        fixture.assert();
        assert_eq!(
            fixture.host.take_tested(),
            vec![(RuleId(3), 0), (RuleId(3), 1), (RuleId(2), 0)],
            "depth first, newest sibling first"
        );
        assert_eq!(
            fixture.host.agenda_rules(),
            vec![RuleId(4), RuleId(3), RuleId(2), RuleId(1)],
            "a test CE does not move its rule behind the others"
        );
        assert!(fixture.host.take_notices().is_empty());
    }

    #[test]
    fn auto_focus_flag_does_not_reorder_unrelated_ncc_admissions() {
        let mut orders = Vec::new();
        for flagged in [false, true] {
            let mut symbols = SymbolTable::new();
            let [item, blocker, other] = ["item", "blocker", "other"]
                .map(|name| symbols.intern_symbol(name, StringEncoding::Ascii).unwrap());
            let mut host = TestHost::default();
            let mut compiler = ReteCompiler::new();
            host.rete.set_rule_auto_focus(RuleId(3), flagged);
            let rules = [
                vec![pattern(item)],
                vec![
                    pattern(item),
                    CompilableCondition::Ncc(vec![pattern(blocker), pattern(other)]),
                ],
                vec![pattern(item)],
            ];
            for (id, conditions) in (1..).zip(&rules) {
                install(&mut host, &mut compiler, id, conditions);
            }
            assert_relation(&mut host, item);
            assert_eq!(host.take_notices().len(), usize::from(flagged));
            orders.push(host.agenda_rules());
        }
        assert_eq!(orders[0], vec![RuleId(1), RuleId(2), RuleId(3)]);
        assert_eq!(orders[0], orders[1], "an auto-focus flag elsewhere");
    }

    #[test]
    fn auto_focus_exists_conjunction_creates_no_transient_activation() {
        let mut symbols = SymbolTable::new();
        let [item, blocker, other] = ["item", "blocker", "other"]
            .map(|name| symbols.intern_symbol(name, StringEncoding::Ascii).unwrap());
        let mut host = TestHost::default();
        host.rete.set_rule_auto_focus(RuleId(1), true);
        // `(exists (and (blocker) (other)))` lowers to an NCC whose
        // subnetwork begins with a nested NCC.
        let conditions = vec![
            pattern(item),
            CompilableCondition::Ncc(vec![CompilableCondition::Ncc(vec![
                pattern(blocker),
                pattern(other),
            ])]),
        ];
        install(&mut host, &mut ReteCompiler::new(), 1, &conditions);
        assert_relation(&mut host, item);
        assert!(host.take_notices().is_empty());
        assert!(host.rete.agenda.is_empty());
        host.rete.validate_snapshot(&host.facts, &symbols).unwrap();
    }
}

#[cfg(test)]
mod activation_basis_tests {
    use super::*;
    use crate::compiler::{CompilableCondition, CompilablePattern, ReteCompiler};
    use crate::{AlphaEntryType, RuleId, Salience, StringEncoding, Symbol, SymbolTable};

    fn pattern(relation: Symbol, negated: bool, exists: bool) -> CompilableCondition {
        CompilableCondition::Pattern(CompilablePattern {
            fact_variable: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            sequence: None,
            variable_slots: vec![],
            negated_variable_slots: vec![],
            negated,
            exists,
            path: None,
            walk: None,
            conditions: Vec::new(),
        })
    }

    #[test]
    fn outer_ce_recency_preserves_absence_and_omits_predicate_and_ncc_internal_facts() {
        let mut symbols = SymbolTable::new();
        let item = symbols
            .intern_symbol("item", StringEncoding::Ascii)
            .unwrap();
        let missing = symbols
            .intern_symbol("missing", StringEncoding::Ascii)
            .unwrap();
        let positive = pattern(item, false, false);
        let negative = pattern(missing, true, false);
        let exists = pattern(item, false, true);
        let test = |own_join| CompilableCondition::Predicate {
            condition_index: 0,
            own_join,
        };
        let (own_join, predicate) = (test(true), test(false));
        let absent = RecencyTag::ABSENT;
        let first_fact = RecencyTag::from_timestamp(Timestamp::ZERO).unwrap();
        let cases = [
            (vec![], vec![absent]),
            (vec![positive.clone()], vec![first_fact]),
            (vec![own_join.clone()], vec![absent]),
            (
                vec![own_join.clone(), predicate.clone(), positive.clone()],
                vec![absent, first_fact],
            ),
            // CLIPS keeps some tests after a negated group as joins.
            (
                vec![
                    negative.clone(),
                    own_join,
                    predicate.clone(),
                    positive.clone(),
                ],
                vec![absent, absent, first_fact],
            ),
            (vec![positive.clone(), predicate.clone()], vec![first_fact]),
            (vec![negative.clone()], vec![absent]),
            (vec![exists.clone()], vec![absent]),
            (
                vec![positive.clone(), negative, exists, predicate],
                vec![first_fact, absent, absent],
            ),
            (
                vec![CompilableCondition::Ncc(vec![
                    pattern(missing, false, false),
                    positive.clone(),
                ])],
                vec![absent],
            ),
            // forall(P, test) is a negated counterexample subnetwork, not a rule-level test.
            (
                vec![CompilableCondition::Ncc(vec![
                    positive.clone(),
                    CompilableCondition::Predicate {
                        condition_index: 99,
                        own_join: false,
                    },
                ])],
                vec![absent],
            ),
            // Multi-pattern exists is represented by nested NCCs. Only its outer CE counts.
            (
                vec![CompilableCondition::Ncc(vec![CompilableCondition::Ncc(
                    vec![positive],
                )])],
                vec![absent],
            ),
        ];
        for (conditions, expected) in cases {
            let mut host = super::test_host::TestHost {
                failing: vec![(RuleId(1), 99)],
                ..Default::default()
            };
            let first = host.facts.assert_ordered(item, SmallVec::new());
            assert_eq!(host.facts.get(first).unwrap().timestamp, Timestamp::ZERO);
            let mut compiler = ReteCompiler::new();
            let plan = compiler
                .plan_conditions(Salience::DEFAULT, conditions.clone())
                .unwrap()
                .with_complexity(2050);
            let (_, priming) =
                compiler.build_condition_plan(&mut host.rete, &host.facts, RuleId(1), plan);
            host.drive().prime_rule(&priming);
            let rete = &mut host.rete;
            rete.validate_snapshot(&host.facts, &symbols).unwrap();
            assert_eq!(rete.agenda.len(), 1, "{conditions:?}");
            let activation = rete.agenda.pop().unwrap();
            assert_eq!(activation.recency.as_slice(), expected, "{conditions:?}");
            assert_eq!(activation.complexity, 2);
            // The existing fact-address binding contract still contains only actual facts.
            let actual_facts = rete.token_store.collect_all_facts(activation.token);
            assert_eq!(
                actual_facts.len(),
                expected
                    .iter()
                    .filter(|tag| tag.timestamp().is_some())
                    .count()
            );
        }
    }

    #[test]
    fn lex_reassertion_ties_follow_fresh_terminal_activation_chronology() {
        let mut symbols = SymbolTable::new();
        let item = symbols
            .intern_symbol("item", StringEncoding::Ascii)
            .unwrap();
        let mut facts = FactBase::new();
        let old = facts.assert_ordered(item, SmallVec::new());
        let mut rete = ReteNetwork::with_strategy(crate::ConflictResolutionStrategy::Lex);
        let mut compiler = ReteCompiler::new();
        for rule in [1, 2] {
            let plan = compiler
                .plan_conditions(Salience::DEFAULT, vec![pattern(item, false, false)])
                .unwrap()
                .with_complexity(1);
            compiler.install_condition_plan(&mut rete, &facts, RuleId(rule), plan);
        }
        assert_eq!(rete.agenda.pop().unwrap().rule, RuleId(1));
        let removed = facts.retract(old).unwrap();
        rete.retract_fact(old, &removed.fact, &facts);
        assert!(rete.agenda.is_empty());
        let new = facts.assert_ordered(item, SmallVec::new());
        rete.assert_fact(new, &facts.get(new).unwrap().fact, &facts);
        rete.validate_snapshot(&facts, &symbols).unwrap();
        // New successors receive the fact first; oldest equal activations now favor rule2.
        assert_eq!(rete.agenda.pop().unwrap().rule, RuleId(2));
        assert_eq!(rete.agenda.pop().unwrap().rule, RuleId(1));
    }
}

#[cfg(kani)]
mod kani_proofs;
