//! Rete network: integration of alpha, beta, token store, and agenda.
//!
//! The Rete network combines all components of the pattern matcher to efficiently
//! propagate facts through the network and produce rule activations.

#[cfg(test)]
mod activation_order_tests;
mod compare;
mod copies;
#[cfg(test)]
mod fact_address_tests;
mod host_tests;
mod install;
mod ncc;
mod retract;
mod search;
#[cfg(test)]
mod sequence_prefix_tests;
#[cfg(test)]
pub(crate) mod test_host;
mod walk;
#[cfg(test)]
mod walk_tests;

use rustc_hash::FxHashMap as HashMap;
use smallvec::SmallVec;
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::num::NonZeroUsize;
use std::ops::{ControlFlow, Deref, DerefMut};
use std::sync::Arc;

use crate::tracing_support::ferric_span;

use compare::{Entered, FirstPlaces, FoundFacts, FurtherKey, FurtherSplits, Replacing, Turned};
use copies::LastMatches;
use host_tests::Viewed;
use install::Installation;
pub use install::RulePriming;
pub(crate) use install::UnmatchedFacts;
pub(crate) use ncc::group_key;
use retract::{PendingReleases, Transition, TransitionKey};

use crate::agenda::{Activation, ActivationId, ActivationSeq, Agenda, RecencyTag};
use crate::alpha::{
    get_slot_value, AlphaEntryType, AlphaMemory, AlphaMemoryId, AlphaNetwork, SlotIndex, Withdrawal,
};
use crate::beta::{
    BetaMemory, BetaMemoryId, BetaNetwork, BetaNode, HostTests, JoinTest, JoinTestType, RuleId,
};
use crate::binding::{BindingSet, BoundField, ValueRef};
use crate::comparison::{ComparisonError, TestOutcome};
use crate::fact::{Fact, FactBase, FactEntry, FactId, Timestamp};
use crate::fact_values::{FactValues, ValuePlace};
use crate::ordered_set::OrderedSet;
use crate::pattern_network::{PatternNodeId, Place};
use crate::pattern_walk::{WalkTree, WalkedTest};
use crate::sequence::{slot_extent, SequencePattern, SplitEvent, SplitView};
use crate::split_attempts::SplitAttempts;
use crate::strategy::ConflictResolutionStrategy;
use crate::token::{BoundValues, HeldValues, NodeId, Token, TokenId, TokenStore};
use crate::value::{AtomKey, FactAddress, Value};

/// A partial match that has reached a match-time condition: a test CE, or a
/// field constraint that needs the host.
#[derive(Clone, Copy, Debug)]
pub struct PredicateMatch<'t> {
    /// The rule whose form of the condition to evaluate. Others can share it.
    pub rule: RuleId,
    /// Its index among that rule's match-time conditions.
    pub condition_index: u32,
    /// The beta node that evaluates the condition, or `None` if it reads a single
    /// fact alone.
    pub node: Option<NodeId>,
    /// The latest partial match in the network's token store that the condition
    /// can read, or `None` if it reads a single fact alone.
    pub parent_token: Option<TokenId>,
    /// The part of a pattern that a condition on a single fact belongs to.
    pub walked: Option<WalkedTest<'t>>,
    /// The fact that a positive pattern adds to this partial match if the
    /// condition passes.
    pub fact: Option<FactId>,
    /// Copies of the values that the condition reads, numbered as the rule does, so
    /// the host can stay mutably borrowed.
    pub bindings: &'t BindingSet,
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

    /// Whether a match-time condition of a rule depends on nothing but the partial
    /// match and has no effect that can be seen, so that its outcome for one partial
    /// match never changes. The network then need not evaluate it again. A host
    /// that does not know answers `false`.
    fn is_fixed(&self, _rule: RuleId, _condition_index: u32) -> bool {
        false
    }

    /// A comparison in a condition of `rules`, which the network evaluates
    /// itself, was an error.
    fn comparison_error(&mut self, error: ComparisonError, rules: &[RuleId]);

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

    fn is_fixed(&self, rule: RuleId, condition_index: u32) -> bool {
        (**self).is_fixed(rule, condition_index)
    }

    fn comparison_error(&mut self, error: ComparisonError, rules: &[RuleId]) {
        (**self).comparison_error(error, rules);
    }

    fn auto_focus(&mut self, rule: RuleId) {
        (**self).auto_focus(rule);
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

    fn auto_focus(&mut self, _rule: RuleId) {}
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
    /// The splits that nodes have looked for last, for others that compare alike.
    further: HashMap<FurtherKey, FurtherSplits>,
    /// Where a walk has found a split and nothing comes of evaluating the test CEs behind
    /// the node for the partial match once more.
    settled: rustc_hash::FxHashSet<(NodeId, TokenId)>,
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
    /// Nodes that compare alike have the same one, not only an equal one.
    place: Arc<Place>,
    node: NodeId,
    /// Greater for a newer partial match.
    arrival: i64,
    parent: TokenId,
    /// How it splits the fact. A negative or exists node gets the first match, and a
    /// further one only if the test CEs behind the node do not let that one decide.
    lengths: SplitLengths,
    /// How many further matches with the same partial match a join is to queue when
    /// this one enters. Zero if there are no more or they are queued already.
    next_batch: usize,
}

impl PartialEq for SplitMatch {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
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
        let place = if Arc::ptr_eq(&self.place, &other.place) {
            Ordering::Equal
        } else {
            other.place.cmp(&self.place)
        };
        let node = |split: &Self| (split.node.0, split.arrival);
        place.then_with(|| node(self).cmp(&node(other)))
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

/// The limits of a network that an operation can exceed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchLimit {
    /// See [`ReteNetwork::set_partial_match_limit`].
    PartialMatches,
    /// See [`ReteNetwork::set_split_attempt_limit`].
    SplitAttempts,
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
    pub(crate) next_block_order: u64,
    /// The beta root's children that can match without a fact and that a reset
    /// has yet to visit, in its order. Empty except between
    /// [`NetworkDrive::clear_matches`] and [`NetworkDrive::prime_cleared`], or
    /// after a reset that stopped there.
    pub(crate) unprimed: OrderedSet<NodeId>,
    /// See [`Self::set_partial_match_limit`].
    #[cfg_attr(feature = "serde", serde(skip, default))]
    partial_match_limit: Option<NonZeroUsize>,
    /// Whether there is a limit, on partial matches or on split attempts.
    #[cfg_attr(feature = "serde", serde(skip, default))]
    is_limited: bool,
    /// See [`Self::exceeded_limit`].
    #[cfg_attr(feature = "serde", serde(skip, default))]
    exceeded_limit: Option<MatchLimit>,
    /// How many facts the negative and exists memories list for their partial
    /// matches, how many partial matches and results the NCC memories hold,
    /// how many splits the alpha memories keep, and how many
    /// [entries](TokenStore::entries) the tokens have. Only counted while there is a
    /// limit.
    #[cfg_attr(feature = "serde", serde(skip, default))]
    listed_facts: usize,
    /// Where to find the large values that tokens hold. A value that this does not know
    /// is copied once more.
    #[cfg_attr(feature = "serde", serde(skip, default))]
    pub(crate) fact_values: FactValues,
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
            next_block_order: 0,
            unprimed: OrderedSet::default(),
            partial_match_limit: None,
            is_limited: false,
            exceeded_limit: None,
            listed_facts: 0,
            fact_values: FactValues::default(),
        };
        rete.seed_root_token();
        rete
    }

    /// Bound the partial matches that the network holds at a time: its tokens,
    /// without the one that stands for the empty LHS prefix, and activations.
    /// A negative or exists node lists facts that match a token, an NCC node lists
    /// the tokens and results that reach it, and a walked pattern keeps every split
    /// of a fact that it accepts. A token can also have to know when it entered some
    /// nodes. All of these can take as much memory as a
    /// join would, so each of them counts as well.
    /// `None` lifts the bound.
    ///
    /// An operation that would exceed the limit does not say so. Ask
    /// [`Self::exceeded_limit`] after each one.
    ///
    /// The limit is transient: hosts must set it again after deserializing a
    /// core network.
    pub fn set_partial_match_limit(&mut self, limit: Option<NonZeroUsize>) {
        self.partial_match_limit = limit;
        self.is_limited = limit.is_some() || self.alpha.split_attempts.is_limited();
        self.listed_facts = match limit {
            Some(_) => self.listed_matches(),
            None => 0,
        };
    }

    /// Bound the work of one operation for patterns with several multifields:
    /// each length that a multifield tries is an attempt to split a fact, and so
    /// is each split that a pattern with a call keeps whenever a partial match
    /// tries it. `None` lifts the bound.
    ///
    /// The host says what one operation is with
    /// [`Self::renew_split_attempts`]. Exceeding this limit does what exceeding
    /// [that on partial matches](Self::set_partial_match_limit) does, and it is
    /// transient too.
    pub fn set_split_attempt_limit(&mut self, limit: Option<NonZeroUsize>) {
        self.alpha.split_attempts = SplitAttempts::new(limit);
        self.is_limited = limit.is_some() || self.partial_match_limit.is_some();
    }

    /// Begin an operation, which may make as many split attempts as the limit
    /// allows. Returns how many the previous one had left, with which
    /// [`Self::resume_split_attempts`] can go on.
    pub fn renew_split_attempts(&mut self) -> usize {
        self.alpha.split_attempts.renew()
    }

    /// Return to an operation that has this many split attempts left.
    pub fn resume_split_attempts(&mut self, left: usize) {
        self.alpha.split_attempts.resume(left);
    }

    /// How many split attempts the current operation has made. They only count
    /// while there is a limit.
    #[must_use]
    pub fn split_attempts(&self) -> usize {
        self.alpha.split_attempts.made()
    }

    /// The limit that an operation has exceeded, if any.
    ///
    /// The network then dropped all its partial matches, activations included,
    /// and it matches nothing until its working memory is cleared.
    #[must_use]
    pub fn exceeded_limit(&self) -> Option<MatchLimit> {
        self.exceeded_limit
    }

    /// What [`Self::listed_facts`] counts.
    fn listed_matches(&self) -> usize {
        self.beta.listed_facts() + self.alpha.kept_splits() + self.token_store.noted_entries()
    }

    /// What counts towards the limit: tokens, activations and, while there is a
    /// limit, the facts that negative and exists nodes list for a token, the tokens
    /// and results that NCC nodes list, the splits that patterns keep, and the times that
    /// tokens keep.
    #[must_use]
    pub fn partial_matches(&self) -> usize {
        // The token of the empty LHS prefix is always there.
        (self.token_store.len() + self.agenda.len() + self.listed_facts).saturating_sub(1)
    }

    /// Whether there is room for one more token or activation.
    #[inline]
    fn admits_partial_match(&mut self) -> bool {
        !self.is_limited || self.admits_under_limit(1)
    }

    /// Whether a negative or exists node may list `count` facts for a token, of
    /// which it lists `known` already: those that reached a node before it was
    /// primed. If so, the new ones count from now on. An NCC node asks the same for
    /// a token or a result, and a walked pattern for a split.
    #[inline]
    fn admits_listed_facts(
        &mut self,
        count: usize,
        known: impl FnOnce(&BetaNetwork) -> Option<usize>,
    ) -> bool {
        if !self.is_limited {
            return true;
        }
        let added = count.saturating_sub(known(&self.beta).unwrap_or(0));
        let admitted = self.admits_under_limit(added);
        if admitted && self.partial_match_limit.is_some() {
            self.listed_facts += added;
        }
        admitted
    }

    fn admits_under_limit(&mut self, count: usize) -> bool {
        if self.must_stop() {
            return false;
        }
        let room = self
            .partial_match_limit
            .map_or(usize::MAX, NonZeroUsize::get)
            .saturating_sub(self.partial_matches());
        let admitted = count <= room;
        if !admitted {
            self.drop_partial_matches(MatchLimit::PartialMatches);
        }
        admitted
    }

    /// Whether the operation may make one more attempt to split a fact.
    #[inline]
    fn admits_split_attempt(&mut self) -> bool {
        self.alpha.split_attempts.admits(1) || !self.must_stop()
    }

    /// Whether matching has to end because the operation exceeded a limit.
    ///
    /// A search for splits only reads the network, so it gives up and leaves it
    /// to this method to drop the partial matches. Until then, it looks as if
    /// the search had found nothing. Whatever follows from that asks here, or in
    /// [`Self::admits_partial_match`], before it stores a token or activation or
    /// has the host evaluate a condition.
    #[inline]
    fn must_stop(&mut self) -> bool {
        self.is_limited && self.stops_at_limit()
    }

    #[cold]
    fn stops_at_limit(&mut self) -> bool {
        if self.alpha.split_attempts.exceeded() {
            self.drop_partial_matches(MatchLimit::SplitAttempts);
        }
        self.exceeded_limit.is_some()
    }

    /// Stop counting what a node no longer lists.
    #[inline]
    fn release_listed_facts(&mut self, count: usize) {
        if self.partial_match_limit.is_some() {
            self.listed_facts = self.listed_facts.saturating_sub(count);
        }
    }

    /// Give up matching and free the tokens. Whatever is still propagating
    /// finds them gone and ends.
    #[cold]
    fn drop_partial_matches(&mut self, exceeded: MatchLimit) {
        if self.exceeded_limit.is_some() {
            return;
        }
        self.exceeded_limit = Some(exceeded);
        self.token_store = TokenStore::new();
        self.fact_values.clear();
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
                        .exists_memories
                        .iter_mut()
                        .flat_map(crate::exists::ExistsMemory::support_orders_mut),
                )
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
            values: BoundValues::new(),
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
        let noted = self.token_store.noted_entries();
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
        self.retain_entries(&retained);
        self.release_listed_facts(noted - self.token_store.noted_entries());
        let alpha_memories = self
            .beta
            .retain_nodes(&retained, &removed, &self.token_store);
        let limited = self.partial_match_limit.is_some();
        let kept = limited.then(|| self.alpha.kept_splits());
        let mapping = self.alpha.retain_memories(&alpha_memories, &removed);
        if let Some(kept) = kept {
            self.release_listed_facts(kept - self.alpha.kept_splits());
        }
        self.fact_values
            .retain_facts(|fact| self.alpha.contains_fact(fact));
        self.beta.remap_alpha_memories(&mapping);
        mapping
    }

    /// The rules that a condition decides about: all that share its evaluation,
    /// by ID.
    #[must_use]
    pub fn rules_with_condition(&self, condition: &PredicateMatch<'_>) -> Vec<RuleId> {
        match (condition.walked, condition.node) {
            (Some(WalkedTest(part)), _) => self.beta.rules_with(&part.patterns()),
            (None, Some(node)) => self.beta.rules_below([node]),
            (None, None) => vec![condition.rule],
        }
    }

    /// What the match of an activation binds, numbered as its rule does. Any number of
    /// rules can end at the node of the match.
    #[must_use]
    #[doc(hidden)]
    pub fn rule_match(&self, rule: RuleId, token: TokenId) -> Option<BindingSet> {
        let mut held = self.token_store.values_of(token)?.cursor();
        let variables = self.beta.rule_variables(rule)?;
        Some(variables.view(|field| held.read(field)))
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
            let held = |field| self.token_store.value(token_id, field);
            memory.insert_indexed(token_id, held);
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
    ) -> Option<TokenId> {
        self.store_token(
            memory,
            Token {
                fact: None,
                values: BoundValues::new(),
                parent: Some(parent),
                owner_node: node,
            },
            None,
        )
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
        #[cfg(test)]
        compare::PLACES.with(|count| count.set(count.get() + 1));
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
                BetaNode::Predicate { .. }
                | BetaNode::Negative { .. }
                | BetaNode::Ncc { .. }
                | BetaNode::Exists { .. } => {
                    recency.push(RecencyTag::ABSENT);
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
        self.hostless(fact_base).withdraw_fact(fact_id, fact, None)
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
            self.partial_match_limit.is_none() || self.listed_facts == self.listed_matches(),
            "miscounted what negative, exists and NCC nodes list, the splits or the entries"
        );
        crate::snapshot::require!(
            self.fact_values
                .facts()
                .all(|fact| self.alpha.contains_fact(fact)),
            "values of a fact that is in no alpha memory"
        );
        if self.exceeded_limit.is_some() {
            crate::snapshot::require!(
                self.token_store.is_empty() && self.agenda.is_empty() && self.beta.is_cleared(),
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
        crate::snapshot::require!(root_token.values.is_empty(), "beta root binds something");

        for &node in &self.unprimed {
            crate::snapshot::require!(
                matches!(
                    self.beta.get_node(node),
                    Some(
                        BetaNode::Predicate { parent, .. }
                            | BetaNode::Negative { parent, .. }
                            | BetaNode::Ncc {
                                parent,
                                exists: false,
                                ..
                            }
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
    /// The rule that is being installed, if there is one.
    installing: Option<Installation>,
    /// What partial matches have found in place of the match that was retracted.
    replacing: Replacing,
    last_matches: LastMatches,
    pending_releases: PendingReleases,
    /// What the host has tested last, if anything.
    viewed: Option<Box<Viewed>>,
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
            installing: None,
            replacing: Replacing::default(),
            last_matches: None,
            pending_releases: PendingReleases::default(),
            viewed: None,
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
        let patterns = rete.pattern_nodes(&admission.memories);
        // The only match of a fact has no other to wait for.
        if let ([pattern], [], false) = (&patterns[..], &admission.errors[..], admission.walks) {
            let pattern = *pattern;
            if !rete.beta.patterns.node(pattern).has_choices() {
                self.enter_pattern(pattern, Place::new(), fact_id);
                self.must_stop();
                return self.new_activations;
            }
        }
        let tree = admission
            .walks
            .then(|| rete.alpha.walk_tree(&AlphaEntryType::of(fact), None));
        self.enter_matches(fact_id, patterns, &admission.errors, tree.as_deref());
        self.must_stop();
        self.new_activations
    }

    /// Let the matches of a fact enter the join network in order: those of
    /// `patterns`, which the alpha network has found, and those that the walk of
    /// `tree` finds.
    fn enter_matches(
        &mut self,
        fact_id: FactId,
        mut patterns: SmallVec<[PatternNodeId; 4]>,
        errors: &[NodeId],
        tree: Option<&WalkTree>,
    ) {
        let (rete, facts) = self.host.split();
        let Some(entry) = facts.get(fact_id) else {
            return;
        };
        let mut turns = rete.erring_turns(errors, &entry.fact);
        self.arriving = Some(Arriving {
            fact: fact_id,
            place: Place::new(),
            turns: SmallVec::new(),
            splits: BinaryHeap::new(),
            arrivals: 0,
            further: HashMap::default(),
            settled: rustc_hash::FxHashSet::default(),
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
            self.walk_patterns(tree, fact_id);
        }
        self.advance(None, fact_id);
        self.arriving = None;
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
        let nodes = self.entered_nodes(pattern, fact_id);
        let mut turned = Turned::new(nodes.len());
        for node in nodes.into_iter().rev() {
            self.right_activate(node, fact_id, None, &mut turned);
        }
    }

    /// The nodes that a fact enters from a pattern, oldest first.
    fn entered_nodes(&self, pattern: PatternNodeId, fact_id: FactId) -> SmallVec<[NodeId; 16]> {
        let entered = self.beta.patterns.node(pattern);
        let mut nodes = SmallVec::from_slice(&entered.subscribers);
        if entered.memories.len() > 1 {
            nodes.retain(|&mut node| self.is_entered(node, fact_id));
        }
        nodes
    }

    /// Whether a fact enters a node from the pattern of the node, unless its alpha memory
    /// did not accept the fact or is filled by a walk.
    fn is_entered(&self, node: NodeId, fact_id: FactId) -> bool {
        let entry = self.beta.pattern_entry(node);
        entry
            .and_then(|(_, memory)| self.alpha.get_memory(memory))
            .is_some_and(|memory| memory.walk.is_none() && memory.contains(fact_id))
    }

    /// Queue every match of the arriving fact through a pattern with choices
    /// for the partial matches that are already there.
    fn queue_splits(&mut self, pattern: PatternNodeId, fact_id: FactId) {
        let nodes = self.entered_nodes(pattern, fact_id);
        let mut turned = Turned::new(nodes.len());
        for node in nodes {
            let joins = matches!(self.beta.get_node(node), Some(BetaNode::Join { .. }));
            let Some(compared) = self.compare_matches(node, fact_id, None, &mut turned) else {
                continue;
            };
            for &found in &compared.matches {
                let Some(first) = compared.first_split(found) else {
                    continue;
                };
                if joins {
                    self.join_splits(node, found.token, fact_id, first);
                } else {
                    self.defer_first_split(node, found.token, fact_id, Some(first));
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
            self.next_split(|split| limit.map_or(true, |limit| *split.place < *limit))
        {
            let node = first.node;
            let place = Arc::clone(&first.place);
            if let Some(arriving) = &mut self.arriving {
                arriving.place.clone_from(&place);
            }
            // One match with all partial matches at one node is what a right
            // activation is for other patterns.
            let mut next = Some(first);
            while let Some(split) = next {
                self.enter_split(split, fact_id);
                next = self.next_split(|split| split.node == node && split.place == place);
            }
        }
    }

    fn enter_split(&mut self, split: SplitMatch, fact_id: FactId) {
        let SplitMatch { node, parent, .. } = split;
        if self.token_store.get(parent).is_none() {
            return;
        }
        let lengths = split.lengths;
        match self.beta.get_node(node) {
            Some(BetaNode::Join { .. }) => {
                if split.next_batch > 0 {
                    let batch = self.next_splits(node, parent, fact_id, &lengths, split.next_batch);
                    self.propagate_splits(node, parent, fact_id, Some(split.arrival), batch);
                }
                self.emit_join_match(node, parent, fact_id, Some(lengths));
            }
            Some(BetaNode::Negative { search: None, .. }) => {
                self.block_parent(node, parent, fact_id);
            }
            Some(BetaNode::Exists { search: None, .. }) => {
                self.support_parent(node, parent, fact_id);
            }
            _ => {
                if let Some(node) = self.search_node(node) {
                    self.offer_splits(node, parent, fact_id, lengths, Some(split.arrival));
                }
            }
        }
    }

    /// Whether a pattern has yet to match a fact of its alpha memory: `fact` is
    /// the arriving one, and its turn at the pattern is still to come, or a new
    /// pattern is being matched against older facts first.
    fn is_hidden(&self, pattern: PatternNodeId, fact: FactId) -> bool {
        if self.is_awaited(pattern, fact) {
            return true;
        }
        self.arrival_at(pattern, fact).is_some_and(|arriving| {
            let pattern = self.beta.patterns.node(pattern);
            !pattern.has_choices() && pattern.place(None, &[]).gt(arriving.place.iter().copied())
        })
    }

    /// The arrival of a fact if it can still have matches to come at a pattern.
    fn arrival_at(&self, pattern: PatternNodeId, fact: FactId) -> Option<&Arriving> {
        let installing = self.installing.as_ref();
        self.arriving.as_ref().filter(|arriving| {
            arriving.fact == fact
                && installing.map_or(true, |installing| installing.is_new(pattern))
        })
    }

    /// Drop the facts that a pattern has yet to match from candidates in the
    /// order of assertion.
    fn hide_unmatched(&self, pattern: PatternNodeId, candidates: &mut SmallVec<[FactId; 8]>) {
        if self.installing.is_some() {
            let matched = candidates.partition_point(|&fact| !self.is_awaited(pattern, fact));
            candidates.truncate(matched);
        }
        if let Some(&newest) = candidates.last() {
            if self.is_hidden(pattern, newest) {
                candidates.pop();
            }
        }
    }

    /// Queue the first match of the arriving fact with `parent` at a negative
    /// or exists node if it is still to come. Returns whether it is. `first` is the split
    /// of this match, if it is known.
    fn defer_first_split(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        first: Option<SplitLengths>,
    ) -> bool {
        let Some(
            BetaNode::Negative {
                alpha_memory,
                pattern,
                tests,
                sequence: Some(sequence),
                ..
            }
            | BetaNode::Exists {
                alpha_memory,
                pattern,
                tests,
                sequence: Some(sequence),
                ..
            },
        ) = self.beta.get_node(node)
        else {
            return false;
        };
        // A walk offers its splits as it accepts them, and the memory holds those that
        // have come.
        if !self.beta.patterns.node(*pattern).has_choices()
            || self.alpha.accepted_splits(*alpha_memory, fact_id).is_some()
        {
            return false;
        }
        let Some(arriving) = self.arrival_at(*pattern, fact_id) else {
            return false;
        };
        let search = || {
            let held = self.token_store.values_for_tests(parent)?;
            let entry = self.host.facts().get(fact_id)?;
            first_split(
                &entry.fact,
                &held,
                tests,
                sequence,
                &self.alpha.split_attempts,
            )
        };
        let first = first.or_else(search).map(|lengths| {
            let place = self.match_place(*pattern, Some(sequence), &lengths);
            (place, lengths)
        });
        match first {
            Some((place, lengths)) if place > arriving.place => {
                let arrival = self.next_arrival();
                self.queue_split(SplitMatch {
                    place: Arc::new(place),
                    node,
                    arrival,
                    parent,
                    lengths,
                    next_batch: 0,
                });
                true
            }
            _ => false,
        }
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

    /// A leading negation whose test CEs fail now takes no part in the matching before
    /// the next reset (`ResetDefrulesPrime` in `rulebsc.c`).
    fn prime_all_cleared(&mut self) {
        if self.must_stop() {
            return;
        }
        self.priming = true;
        let children = std::mem::take(&mut self.unprimed);
        let root_token = self.seed_root_token();
        for &child in &children {
            self.propagate_to_child(root_token, child, &mut Entered::new(1));
        }
        self.must_stop();
    }

    fn clear_all_matches(&mut self) {
        self.exceeded_limit = None;
        self.alpha.split_attempts.forget_exceeded();
        self.alpha.clear_all_memories();
        self.token_store.clear();
        self.fact_values.clear();
        self.beta.clear_all_runtime();
        self.listed_facts = 0;
        self.next_block_order = 0;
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
    /// after the other, each newest join first: those with nothing on their right,
    /// then the leading negations.
    fn reset_order(&self, children: &[NodeId]) -> (OrderedSet<NodeId>, SmallVec<[NodeId; 8]>) {
        let mut leading: SmallVec<[(bool, Reverse<NodeId>); 8]> = SmallVec::new();
        let mut others = SmallVec::new();
        for &child in children {
            match self.beta.get_node(child) {
                Some(BetaNode::Predicate { .. }) => leading.push((false, Reverse(child))),
                Some(BetaNode::Negative { .. } | BetaNode::Ncc { exists: false, .. }) => {
                    leading.push((true, Reverse(child)));
                }
                _ => others.push(child),
            }
        }
        leading.sort_unstable_by_key(|&(negated, Reverse(child))| (negated, Reverse(child.0)));
        let mut order = OrderedSet::default();
        for (_, Reverse(child)) in leading {
            order.insert(child);
        }
        (order, others)
    }

    /// Offer a new fact, or one split of it, to the partial matches on the left of a
    /// pattern node, newest first.
    fn right_activate(
        &mut self,
        node: NodeId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        turned: &mut Turned,
    ) {
        ferric_span!(trace_span, "rete_right_activate", node = ?node);
        // Many rules can have the same first pattern and one test CE each.
        if let Some(before) = self.uncompared_after(node, lengths) {
            if let Some(parent) = self.only_match(before, turned) {
                self.emit_join_match(node, parent, fact_id, lengths.cloned());
                return;
            }
            for parent in self.all_matches(before, node) {
                self.emit_join_match(node, parent, fact_id, lengths.cloned());
            }
            return;
        }
        let Some(compared) = self.compare_matches(node, fact_id, lengths, turned) else {
            return;
        };
        match self.beta.get_node(node) {
            Some(searching) if searching.search().is_some() => {
                self.search_right(node, compared, fact_id, lengths);
            }
            Some(BetaNode::Join { sequence, .. }) => {
                let plan = sequence.as_deref().filter(|_| lengths.is_none());
                let has_choices = plan.is_some_and(SequencePattern::has_choices);
                for &found in &compared.matches {
                    match compared.first_split(found) {
                        Some(first) if has_choices => {
                            self.join_splits(node, found.token, fact_id, first);
                        }
                        Some(only) => self.emit_join_match(node, found.token, fact_id, Some(only)),
                        None => {
                            self.join_compared(node, found.token, fact_id, lengths, found.outcome);
                        }
                    }
                }
            }
            Some(BetaNode::Negative { .. }) => {
                for found in &compared.matches {
                    self.block_parent(node, found.token, fact_id);
                }
            }
            Some(BetaNode::Exists { .. }) => {
                for found in &compared.matches {
                    self.support_parent(node, found.token, fact_id);
                }
            }
            _ => {}
        }
    }

    /// Join a match with a partial match after they have been compared.
    fn join_compared(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        outcome: TestOutcome,
    ) {
        match outcome {
            TestOutcome::Pass => self.emit_join_match(node, parent, fact_id, lengths.cloned()),
            TestOutcome::Fail => {}
            TestOutcome::Error => self.report_join_error(node, parent, fact_id, lengths),
        }
    }

    /// Compare a fact with a partial match, and join them for each way in which they match.
    fn propagate_join_fact(&mut self, node: NodeId, parent: TokenId, fact_id: FactId) {
        let Some(BetaNode::Join {
            alpha_memory,
            tests,
            sequence,
            ..
        }) = self.beta.get_node(node)
        else {
            return;
        };
        let Some(held) = self.token_store.values_for_tests(parent) else {
            return;
        };
        let Some(entry) = self.host.facts().get(fact_id) else {
            return;
        };
        let fact = &entry.fact;
        let Some(sequence) = sequence else {
            let outcome = check_join(fact, &held, tests);
            drop(held);
            self.join_compared(node, parent, fact_id, None, outcome);
            return;
        };
        if let Some(accepted) = self.alpha.accepted_splits(*alpha_memory, fact_id) {
            drop(held);
            for lengths in accepted.clone() {
                self.join_split(node, parent, fact_id, &lengths);
            }
            return;
        }
        let first = first_split(fact, &held, tests, sequence, &self.alpha.split_attempts);
        drop(held);
        if let Some(first) = first {
            self.join_splits(node, parent, fact_id, first);
        }
    }

    /// Emit one positive token for each positional match of the same fact, of which the
    /// first is known. Those of the arriving fact that are still to come are queued
    /// instead.
    fn join_splits(&mut self, node: NodeId, parent: TokenId, fact_id: FactId, first: SplitLengths) {
        let Some(plan) = self.beta.sequence(node) else {
            return;
        };
        let in_turn = self.enters_in_turn(node, fact_id);
        let next = match (plan.has_choices(), in_turn) {
            (false, _) => 0,
            (true, true) => 2,
            (true, false) => SPLIT_BATCH,
        };
        // A parent takes its turn when it arrives, before those that its
        // own matches bring in.
        let arrival = in_turn.then(|| self.next_arrival());
        let first = SplitMatches {
            matches: smallvec::smallvec![first],
            places: SmallVec::new(),
            next,
        };
        self.propagate_splits(node, parent, fact_id, arrival, first);
    }

    /// Whether the matches of a fact enter a node in turn with those of other patterns,
    /// because the fact is arriving and can have several.
    fn enters_in_turn(&self, node: NodeId, fact_id: FactId) -> bool {
        self.beta.pattern_entry(node).is_some_and(|(pattern, _)| {
            self.arrival_at(pattern, fact_id).is_some()
                && self.beta.patterns.node(pattern).has_choices()
        })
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
        loop {
            let SplitMatches {
                matches,
                places,
                mut next,
            } = batch;
            let Some(last) = matches.len().checked_sub(1) else {
                return;
            };
            let after = (next > 0).then(|| matches[last].clone());
            for (index, lengths) in matches.into_iter().enumerate() {
                let known = places.get(index);
                let place = |_| self.coming_place(node, &lengths, known);
                let coming = arrival.and_then(|arrival| Some((arrival, place(arrival)?)));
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
                        lengths,
                        next_batch,
                    });
                } else if self.token_store.get(parent).is_some() {
                    self.emit_join_match(node, parent, fact_id, Some(lengths));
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

    /// The place of a match of the arriving fact at a node with a sequence plan
    /// if it is still to come. It can be `known` already.
    fn coming_place(
        &self,
        node: NodeId,
        lengths: &[usize],
        known: Option<&Arc<Place>>,
    ) -> Option<Arc<Place>> {
        let arriving = self.arriving.as_ref()?;
        let place = if let Some(known) = known {
            Arc::clone(known)
        } else {
            let (pattern, _) = self.beta.pattern_entry(node)?;
            Arc::new(self.match_place(pattern, self.beta.sequence(node), lengths))
        };
        (*place > arriving.place).then_some(place)
    }

    /// Up to `size` matches of a fact with `parent` at a node with a sequence
    /// plan, behind the one with the capture lengths `after`.
    fn next_splits(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        after: &SplitLengths,
        size: usize,
    ) -> SplitMatches {
        let shared = self.further_splits(node, parent, fact_id, after);
        let key = match shared {
            Some((_, Some(known))) => return known,
            Some((key, None)) => Some(key),
            None => None,
        };
        let mut splits = self.find_splits(node, parent, fact_id, after, size);
        if key.is_some() && self.enters_in_turn(node, fact_id) {
            let place = |lengths: &SplitLengths| self.coming_place(node, lengths, None);
            let places: Option<_> = splits.matches.iter().map(place).collect();
            splits.places = places.unwrap_or_default();
        }
        if let Some((key, arriving)) = key.zip(self.arriving.as_mut()) {
            let further = FurtherSplits {
                after: after.clone(),
                splits: splits.clone(),
            };
            arriving.further.insert(key, further);
        }
        splits
    }

    fn find_splits(
        &self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        after: &[usize],
        size: usize,
    ) -> SplitMatches {
        let (Some(sequence), Some(entry)) =
            (self.beta.sequence(node), self.host.facts().get(fact_id))
        else {
            return SplitMatches::default();
        };
        let tests = self
            .beta
            .get_node(node)
            .map_or(&[][..], BetaNode::join_tests);
        let Some(held) = self.token_store.values_for_tests(parent) else {
            return SplitMatches::default();
        };
        let attempts = &self.alpha.split_attempts;
        let after = Some(after);
        sequence_matches(&entry.fact, &held, tests, sequence, after, size, attempts)
    }

    /// Extend a partial match with a match that has passed the join tests, unless
    /// the host decides against it.
    fn emit_join_match(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<SplitLengths>,
    ) {
        if let Some((token, children)) = self.extend_match(node, parent, fact_id, lengths) {
            let copying = self.note_match(node, children.len(), (token, fact_id));
            self.propagate_match(token, &children, copying);
        }
    }

    /// The part of [`Self::emit_join_match`] before the propagation. Kept out of line so
    /// that its locals do not take native stack below every step of that.
    #[inline(never)]
    fn extend_match(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<SplitLengths>,
    ) -> Option<(TokenId, Arc<[NodeId]>)> {
        let tested = self.test_in_host(node, parent, fact_id, lengths.as_ref());
        // What an earlier match has led to can have removed the partial match.
        let is_live = || self.token_store.get(parent).is_some();
        if !tested.map_or_else(is_live, TestOutcome::passed) {
            return None;
        }
        let mut values = self.viewed_values(node);
        let after = self.bind_values(node, fact_id, lengths.as_ref(), &mut values);
        let (memory, children) = after?;
        let token = Token {
            fact: Some(fact_id),
            values,
            parent: Some(parent),
            owner_node: node,
        };
        Some((self.store_token(memory, token, lengths)?, children))
    }

    /// Perform a left activation on a join node.
    ///
    /// When a new token enters a join node's parent memory, this function:
    /// 1. Gets all facts from the join's alpha memory
    /// 2. For each fact, evaluates join tests against the parent token
    /// 3. If tests pass, creates a new child token and propagates it
    fn left_activate(
        &mut self,
        join_node_id: NodeId,
        parent_token_id: TokenId,
        entered: &mut Entered,
    ) {
        ferric_span!(trace_span, "rete_left_activate", node = ?join_node_id);
        if let Some(facts) = self.uncompared_facts(join_node_id, entered) {
            for &fact_id in facts {
                self.emit_join_match(join_node_id, parent_token_id, fact_id, None);
            }
            return;
        }
        if let Some(facts) = self.facts_in_common(join_node_id, parent_token_id, entered) {
            let mut place = 0;
            while let Some(found) = self.found_fact(join_node_id, parent_token_id, facts, place) {
                let fact_id = found.id;
                let first = found
                    .splits
                    .as_ref()
                    .and_then(|splits| splits.found.first());
                let arriving = self.arriving.as_ref().map(|arriving| arriving.fact);
                match (found.outcome, first) {
                    // Further splits of the arriving fact can still be to come.
                    (Some(_), Some((first, _))) if arriving == Some(fact_id) => {
                        let first = first.clone();
                        self.join_splits(join_node_id, parent_token_id, fact_id, first);
                    }
                    (Some(outcome), None) => {
                        self.join_compared(join_node_id, parent_token_id, fact_id, None, outcome);
                    }
                    _ => self.join_found_splits(join_node_id, parent_token_id, facts, place),
                }
                place += 1;
            }
            return;
        }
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
        let Some(held) = self.token_store.values_for_tests(parent_token_id) else {
            return;
        };
        let Some(alpha_memory) = self.alpha.get_memory(*alpha_memory) else {
            return;
        };
        let mut fact_ids = collect_candidate_facts(
            alpha_memory,
            indexable_tests(tests, sequence.as_deref()),
            &held,
        );
        drop(held);
        self.hide_unmatched(*pattern, &mut fact_ids);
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
    fn negative_left_activate(
        &mut self,
        neg_node_id: NodeId,
        parent_token_id: TokenId,
        entered: &mut Entered,
    ) {
        let Some(BetaNode::Negative {
            search, neg_memory, ..
        }) = self.beta.get_node(neg_node_id)
        else {
            return;
        };
        if search.is_some() {
            self.search_left(neg_node_id, parent_token_id, entered);
            return;
        }
        let neg_memory_id = *neg_memory;
        let blocking_facts = self.matching_facts(neg_node_id, parent_token_id, entered);

        if blocking_facts.is_empty() {
            // No matching facts → unblocked. Create pass-through token and propagate.
            self.pass_on(neg_node_id, parent_token_id);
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

    /// The facts that match a new partial match at a negative or exists node, oldest
    /// first, without those whose turn is still to come.
    fn matching_facts(
        &mut self,
        node: NodeId,
        parent: TokenId,
        entered: &mut Entered,
    ) -> SmallVec<[FactId; 4]> {
        let mut matching = SmallVec::new();
        let mut last_split = None;
        if let Some(facts) = self.facts_in_common(node, parent, entered) {
            let mut place = 0;
            while let Some(found) = self.found_fact(node, parent, facts, place) {
                matching.push(found.id);
                last_split = found.first_split();
                place += 1;
            }
        } else {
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
                return matching;
            };
            let Some(held) = self.token_store.values_for_tests(parent) else {
                return matching;
            };
            let sequence = sequence.as_deref();
            let Some(alpha_memory) = self.alpha.get_memory(*alpha_memory) else {
                return matching;
            };
            let mut facts =
                collect_candidate_facts(alpha_memory, indexable_tests(tests, sequence), &held);
            self.hide_unmatched(*pattern, &mut facts);
            let attempts = &self.alpha.split_attempts;
            let matches = |fact: &FactId| {
                let entry = self.host.facts().get(*fact);
                entry.is_some_and(|it| evaluate_pattern(&it.fact, &held, tests, sequence, attempts))
            };
            matching.extend(facts.into_iter().filter(matches));
        }
        // No fact is newer than one that is still to come.
        if let Some(&last) = matching.last() {
            if self.defer_first_split(node, parent, last, last_split) {
                matching.pop();
            }
        }
        matching
    }

    /// Record a matching fact as a blocker of a parent.
    ///
    /// A parent that is not blocked yet attaches to the fact's block list, and
    /// loses its pass-through token with everything downstream if it has one. It
    /// has none if a test CE after the condition failed. A blocked parent keeps
    /// its place on the block list of its first blocker, but still needs every
    /// later matching fact recorded: otherwise retracting that blocker would let
    /// it through while another one remains in working memory.
    fn block_parent(&mut self, neg_node_id: NodeId, parent_token_id: TokenId, fact_id: FactId) {
        // The token has yet to reach this node, which will look for blockers then.
        if self.unprimed.contains(&neg_node_id) {
            return;
        }
        let Some(BetaNode::Negative { neg_memory, .. }) = self.beta.get_node(neg_node_id) else {
            return;
        };
        let neg_memory_id = *neg_memory;
        // Unblocking elsewhere while an earlier parent is blocked can remove
        // a later one.
        if self.token_store.get(parent_token_id).is_none() || !self.admits_listed_facts(1, |_| None)
        {
            return;
        }
        let blocked = self
            .beta
            .get_neg_memory(neg_memory_id)
            .is_some_and(|memory| memory.is_blocked(parent_token_id));
        let order = if blocked {
            0
        } else {
            self.allocate_block_order()
        };
        let Some(neg_mem) = self.beta.get_neg_memory_mut(neg_memory_id) else {
            return;
        };
        let passthrough_id = neg_mem.remove_unblocked(parent_token_id);
        neg_mem.add_blocker(parent_token_id, fact_id, order);
        if let Some(passthrough_id) = passthrough_id {
            // This also settles what the token held as a result of a subnetwork.
            self.retract_token_cascade(passthrough_id);
        }
    }

    /// Remove nonprimary blockers and supports immediately and capture the place and
    /// the chronology of primary links before any migration or unblock changes
    /// their positions.
    fn collect_match_retractions(
        &mut self,
        fact_id: FactId,
        fact: &Fact,
        timestamp: Option<Timestamp>,
        affected_alpha_mems: &[AlphaMemoryId],
        transitions: &mut Vec<(TransitionKey, Transition)>,
    ) {
        if self.beta.neg_memories.is_empty() && self.beta.exists_memories.is_empty() {
            return;
        }
        for pattern in self.pattern_nodes(affected_alpha_mems) {
            let entered = self.beta.patterns.node(pattern);
            let installation = entered.installation_for(timestamp);
            let only_place: Option<Place> =
                (!entered.has_choices()).then(|| entered.place(None, &[]).collect());
            let mut found = FirstPlaces::default();
            let mut place = |drive: &Self, node, parent| {
                let place = only_place
                    .clone()
                    .unwrap_or_else(|| found.of(drive, node, parent, fact));
                (installation, place)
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
                                    TransitionKey::block(place(self, node, parent), order),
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
                        let memory_id = *exists_memory;
                        let Some(memory) = self.beta.get_exists_memory(memory_id) else {
                            continue;
                        };
                        for parent in memory.parents_supported_by(fact_id) {
                            let Some(memory) = self.beta.get_exists_memory_mut(memory_id) else {
                                continue;
                            };
                            if memory.primary_support(parent) == Some(fact_id) {
                                let order = memory
                                    .support_order(parent)
                                    .expect("supported parent has chronology");
                                transitions.push((
                                    TransitionKey::block(place(self, node, parent), order),
                                    Transition::Exists(node, parent),
                                ));
                            } else {
                                memory.remove_support(parent, fact_id, 0);
                                self.release_listed_facts(1);
                            }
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
            .zip(self.token_store.values_for_tests(parent))
            .and_then(|(sequence, held)| {
                let attempts = &self.alpha.split_attempts;
                let Some(splits) = accepted else {
                    return first_split(fact, &held, tests, sequence, attempts);
                };
                let outcome = |lengths: &SplitLengths| {
                    if !attempts.admits(1) {
                        return TestOutcome::Fail;
                    }
                    sequence
                        .project(fact, lengths)
                        .map_or(TestOutcome::Fail, |split| {
                            check_split_join(&split, &held, tests)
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
        let Some(BetaNode::Negative { neg_memory, .. }) = self.beta.get_node(node) else {
            return;
        };
        let neg_memory = *neg_memory;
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
        // A leading negation that a reset has yet to prime lets nothing pass.
        if unblocked && !self.unprimed.contains(&node) && self.may_pass(node, parent) {
            self.pass_on(node, parent);
        }
    }

    /// Whether the test CEs after a negated or existential pattern let it pass a
    /// partial match on.
    fn may_pass(&mut self, node: NodeId, parent: TokenId) -> bool {
        let outcome = self.test_after(node, parent);
        outcome.map_or(true, TestOutcome::passed)
    }

    /// Evaluate the test CEs after a negated or existential pattern, if it has some.
    fn test_after(&mut self, node: NodeId, parent: TokenId) -> Option<TestOutcome> {
        let search = self.beta.get_node(node).and_then(BetaNode::search)?;
        let search = search.passing.is_some().then(|| Arc::clone(search))?;
        let tests = search.passing.as_ref()?;
        Some(self.run_host_tests(tests, node, parent))
    }

    /// Whether tests have the same outcome whenever they are evaluated.
    fn are_fixed(&self, tests: &HostTests) -> bool {
        tests.owners.first().is_some_and(|owner| {
            let mut conditions = owner.conditions.iter();
            conditions.all(|&condition| self.host.is_fixed(owner.rule, condition))
        })
    }

    /// Pass a partial match on to the conditions after a negated or existential
    /// one.
    fn pass_on(&mut self, node: NodeId, parent: TokenId) {
        let Some(
            BetaNode::Negative {
                memory, children, ..
            }
            | BetaNode::Exists {
                memory, children, ..
            }
            | BetaNode::Ncc {
                memory, children, ..
            },
        ) = self.beta.get_node(node)
        else {
            return;
        };
        let (memory, children) = (*memory, children.clone());
        if self.token_store.get(parent).is_none() {
            return;
        }
        let Some(passed) = self.store_passthrough(node, memory, parent) else {
            return;
        };
        match self.beta.get_node(node) {
            Some(BetaNode::Negative { neg_memory, .. }) => {
                let memory = *neg_memory;
                if let Some(memory) = self.beta.get_neg_memory_mut(memory) {
                    memory.set_unblocked(parent, passed);
                }
            }
            Some(BetaNode::Exists { exists_memory, .. }) => {
                let memory = *exists_memory;
                if let Some(memory) = self.beta.get_exists_memory_mut(memory) {
                    memory.set_satisfied(parent, passed);
                }
            }
            Some(BetaNode::Ncc { ncc_memory, .. }) => {
                let memory = *ncc_memory;
                if let Some(memory) = self.beta.get_ncc_memory_mut(memory) {
                    memory.set_passed(parent, passed);
                }
            }
            _ => {}
        }
        self.propagate_token(passed, &children);
    }

    /// Remove parent bookkeeping only from children of the token's owner.
    /// Other nodes cannot track this token as their left parent. This cleanup
    /// has no propagation side effects; NCC result retraction is handled separately.
    fn cleanup_negative_memories_for_token(&mut self, token_id: TokenId, owner_node: NodeId) {
        if self.beta.neg_memories.is_empty()
            && self.beta.ncc_memories.is_empty()
            && self.beta.exists_memories.is_empty()
        {
            return;
        }
        let limited = self.partial_match_limit.is_some();
        let Some(children) = self
            .beta
            .get_node(owner_node)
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
                        let listed = limited && memory.has_entered(token_id);
                        memory.remove_parent(token_id);
                        self.release_listed_facts(usize::from(listed));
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

    /// Perform an exists left activation.
    ///
    /// When a parent token enters an exists node, check all facts in the alpha memory
    /// for support. If any match (count > 0), create a pass-through token and propagate.
    fn exists_left_activate(
        &mut self,
        exists_node_id: NodeId,
        parent_token_id: TokenId,
        entered: &mut Entered,
    ) {
        let Some(BetaNode::Exists {
            search,
            exists_memory,
            ..
        }) = self.beta.get_node(exists_node_id)
        else {
            return;
        };
        if search.is_some() {
            self.search_left(exists_node_id, parent_token_id, entered);
            return;
        }
        let exists_memory_id = *exists_memory;
        let supporting_facts = self.matching_facts(exists_node_id, parent_token_id, entered);

        // Record support in exists memory
        if !self.admits_listed_facts(supporting_facts.len(), |beta| {
            Some(
                beta.get_exists_memory(exists_memory_id)?
                    .support_count(parent_token_id),
            )
        }) {
            return;
        }
        if !supporting_facts.is_empty() {
            let order = self.allocate_block_order();
            if let Some(exists_mem) = self.beta.get_exists_memory_mut(exists_memory_id) {
                for fact_id in supporting_facts {
                    exists_mem.add_support(parent_token_id, fact_id, order);
                }
            }
            // Has support → satisfied. Create pass-through token and propagate.
            self.pass_on(exists_node_id, parent_token_id);
        }
        // If no supporting facts, the token is not propagated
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
        let supported = self
            .beta
            .get_exists_memory(exists_memory_id)
            .is_some_and(|memory| memory.support_count(parent_token_id) > 0);
        let order = if supported {
            0
        } else {
            self.allocate_block_order()
        };
        let Some(exists_mem) = self.beta.get_exists_memory_mut(exists_memory_id) else {
            return;
        };
        let old_count = exists_mem.support_count(parent_token_id);
        let new_count = exists_mem.add_support(parent_token_id, fact_id, order);
        if old_count > 0 || new_count == 0 {
            return;
        }

        // Support count went 0→1: create pass-through and propagate
        self.pass_on(exists_node_id, parent_token_id);
    }

    /// Withdraw a retracted fact's support for a parent. Without any support
    /// left, the parent's pass-through token goes too.
    fn apply_exists_retraction(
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
        if self.search_next(exists_node_id, parent_token_id, fact_id) {
            return;
        }
        let order = self.allocate_block_order();
        let Some(exists_mem) = self.beta.get_exists_memory_mut(exists_memory_id) else {
            return;
        };
        let (new_count, was_removed) = exists_mem.remove_support(parent_token_id, fact_id, order);
        if !was_removed {
            return;
        }
        // Support count went N→0: retract pass-through
        let passthrough = (new_count == 0)
            .then(|| exists_mem.remove_satisfied(parent_token_id))
            .flatten();
        self.release_listed_facts(1);
        if let Some(passthrough_id) = passthrough {
            self.retract_token_cascade(passthrough_id);
        }
    }

    /// Propagate a token to child nodes, depth first.
    ///
    /// For terminal nodes, creates activations.
    /// For join nodes, stores the token in the join's memory (already done in `right_activate`).
    /// For test CEs, asks the host and continues with a passing match at once.
    ///
    /// Child arrays retain attachment order; CLIPS links new successors at the
    /// head, so every propagation visits them newest first. An NCC visits a token
    /// before its subnetwork does if it was linked in front of a shared entry
    /// ([`BetaNetwork::create_ncc_node`]). It then passes the token on and takes it
    /// back when the subnetwork completes, as CLIPS does.
    fn propagate_token(&mut self, token_id: TokenId, children: &[NodeId]) {
        self.propagate_match(token_id, children, None);
    }

    /// Propagate a token with a match of its own. `copying` is what
    /// [`Self::note_match`] says about it.
    fn propagate_match(&mut self, token_id: TokenId, children: &[NodeId], copying: Option<u64>) {
        ferric_span!(trace_span, "rete_propagate", token = ?token_id);
        let mut entered = Entered::new(children.len());
        for &child_id in children.iter().rev() {
            self.note_copy(token_id, child_id, copying);
            self.propagate_to_child(token_id, child_id, &mut entered);
        }
    }

    /// Pass a partial match on from a join with nothing on its right, unless its
    /// test CEs decide against it.
    fn evaluate_predicate(
        &mut self,
        node: NodeId,
        parent_token: TokenId,
    ) -> Option<(TokenId, Arc<[NodeId]>)> {
        let BetaNode::Predicate {
            host_tests,
            memory,
            children,
            ..
        } = self.beta.get_node(node)?
        else {
            return None;
        };
        let (memory, children, host_tests) = (*memory, children.clone(), host_tests.clone());
        self.token_store.get(parent_token)?;
        if let Some(tests) = &host_tests {
            let outcome = self.run_host_tests(tests, node, parent_token);
            if !outcome.passed() {
                return None;
            }
        }
        let passed = self.store_passthrough(node, memory, parent_token)?;
        Some((passed, children))
    }

    /// Let one node have a partial match. `entered` keeps what the nodes that have had it
    /// before found out.
    fn propagate_to_child(&mut self, token_id: TokenId, child_id: NodeId, entered: &mut Entered) {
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
                self.left_activate(child_id, token_id, entered);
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
                self.negative_left_activate(child_id, token_id, entered);
            }
            BetaNode::Ncc { .. } => {
                // Perform NCC left activation: token enters as parent for
                // this NCC node. If the subnetwork has no results, it propagates.
                self.ncc_left_activate(child_id, token_id);
            }
            BetaNode::NccPartner { ncc_node, .. } => {
                // NCC partner nodes receive tokens from subnetwork joins.
                // Signal the NCC node about this result.
                self.ncc_right_activate(*ncc_node, token_id);
            }
            BetaNode::Exists { .. } => {
                // Perform exists left activation: token enters as parent for
                // this exists node. If alpha memory has supporting facts, it propagates.
                self.exists_left_activate(child_id, token_id, entered);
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
    mut index_tests: impl Iterator<Item = (SlotIndex, BoundField)>,
    parent: &impl HeldValues,
) -> SmallVec<[FactId; 8]> {
    if alpha_memory.len() >= INDEX_SCAN_THRESHOLD {
        if let Some((alpha_slot, beta_var)) = index_tests.next() {
            if alpha_memory.is_slot_indexed(alpha_slot) {
                if let Some(bound_value) = parent.held(beta_var) {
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

/// The parent tokens that an index finds for a fact, oldest first. Without one, any token
/// of the memory may match.
///
/// Mirror of `collect_candidate_facts` for the beta (token) side. If the join tests
/// include an equality test on a variable that is indexed in the parent beta memory,
/// and the incoming fact has a value for the corresponding alpha slot, performs an
/// O(1) hash lookup instead of scanning all parent tokens.
fn indexed_parent_tokens<'m>(
    parent_memory: &'m BetaMemory,
    mut index_tests: impl Iterator<Item = (SlotIndex, BoundField)>,
    fact: &Fact,
) -> Option<&'m [TokenId]> {
    if parent_memory.len() < INDEX_SCAN_THRESHOLD {
        return None;
    }
    let (alpha_slot, beta_var) = index_tests.next()?;
    if !parent_memory.is_var_indexed(beta_var) {
        return None;
    }
    let key = AtomKey::from_value(get_slot_value(fact, alpha_slot)?)?;
    let tokens = parent_memory.lookup_by_var(beta_var, &key);
    Some(tokens.map_or(&[], SmallVec::as_slice))
}

/// Returns `true` if all tests pass, `false` otherwise.
pub(crate) fn evaluate_join(fact: &Fact, parent: &impl HeldValues, tests: &[JoinTest]) -> bool {
    check_join(fact, parent, tests).passed()
}

/// Evaluate join tests as [`evaluate_join`] does, telling an error from a test
/// that fails.
pub(crate) fn check_join(fact: &Fact, parent: &impl HeldValues, tests: &[JoinTest]) -> TestOutcome {
    check_join_fields(|slot| get_slot_value(fact, slot), parent, tests)
}

/// Join tests against fields read through `field`, such as a split view.
pub(crate) fn evaluate_join_fields<'v>(
    field: impl Fn(SlotIndex) -> Option<&'v Value>,
    parent: &impl HeldValues,
    tests: &[JoinTest],
) -> bool {
    check_join_fields(field, parent, tests).passed()
}

/// The outcome of the first join test that does not pass.
fn check_join_fields<'v>(
    field: impl Fn(SlotIndex) -> Option<&'v Value>,
    parent: &impl HeldValues,
    tests: &[JoinTest],
) -> TestOutcome {
    for test in tests {
        #[cfg(test)]
        compare::COMPARISONS.with(|count| count.set(count.get() + 1));
        let Some(fact_value) = field(test.alpha_slot) else {
            return TestOutcome::Fail;
        };

        let Some(token_value) = parent.held(test.beta_var) else {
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

/// Equality keys as physical fact selectors paired with what they are compared with.
/// In a sequence pattern only fields with a fixed physical position qualify:
/// ordered single fields before the first capture and scalar template slots
/// (see `SequencePattern::physical_selector`). Captures and shifted fields
/// are evaluated against each projected match instead. So are tests after one
/// that can be an error, which an index must not hide.
/// Use this same selection when requesting indexes and collecting candidates.
pub(crate) fn indexable_tests<'a>(
    tests: &'a [JoinTest],
    sequence: Option<&'a SequencePattern>,
) -> impl Iterator<Item = (SlotIndex, BoundField)> + 'a {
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

/// Whether `fact` matches `parent` through the join tests, or through some
/// split when the pattern has a sequence plan. None does if the search for one
/// would exceed the limit on `attempts`. Inlined so that the scans of negative
/// and exists nodes over scalar patterns stay a direct join test.
#[inline]
pub(crate) fn evaluate_pattern(
    fact: &Fact,
    parent: &impl HeldValues,
    tests: &[JoinTest],
    sequence: Option<&SequencePattern>,
    attempts: &SplitAttempts,
) -> bool {
    match sequence {
        Some(sequence) => any_split_matches(fact, parent, tests, sequence, attempts),
        None => evaluate_join(fact, parent, tests),
    }
}

/// Join predicates read one logical field and an immutable value of the parent.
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
        let need = slot_extent(test.alpha_slot);
        need > checked && (need <= placed || complete)
    })
}

/// Whether the join tests that became ready accept this prefix of a split.
fn sequence_join_prefix_matches(
    split: &SplitView<'_>,
    checked: usize,
    complete: bool,
    parent: &impl HeldValues,
    tests: &[JoinTest],
) -> bool {
    ready_join_tests(split, checked, complete, tests)
        .all(|test| split_join_test_matches(split, parent, test))
}

/// Whether one ready join test accepts a split. Snapshot validation prunes with
/// the same ready tests, one at a time, to charge for each.
#[inline]
pub(crate) fn split_join_test_matches(
    split: &SplitView<'_>,
    parent: &impl HeldValues,
    test: &JoinTest,
) -> bool {
    check_split_join_test(split, parent, test).passed()
}

/// Evaluate join tests on a split up to the first one that does not pass.
pub(crate) fn check_split_join(
    split: &SplitView<'_>,
    parent: &impl HeldValues,
    tests: &[JoinTest],
) -> TestOutcome {
    tests
        .iter()
        .map(|test| check_split_join_test(split, parent, test))
        .find(|outcome| !outcome.passed())
        .unwrap_or(TestOutcome::Pass)
}

fn check_split_join_test(
    split: &SplitView<'_>,
    parent: &impl HeldValues,
    test: &JoinTest,
) -> TestOutcome {
    // Compare a capture in place: copying every candidate capture would
    // make a search that later rejects the split quadratic in its length.
    if let Some(values) = split.capture(test.alpha_slot) {
        return parent
            .held(test.beta_var)
            .map_or(TestOutcome::Fail, |token| {
                check_capture_join(values, token, test.test_type)
            });
    }
    check_join_fields(|slot| split.get(slot), parent, std::slice::from_ref(test))
}

#[inline(never)]
fn any_split_matches(
    fact: &Fact,
    parent: &impl HeldValues,
    tests: &[JoinTest],
    sequence: &SequencePattern,
    attempts: &SplitAttempts,
) -> bool {
    first_split(fact, parent, tests, sequence, attempts).is_some()
}

/// The capture lengths of the first split of `fact` that matches `parent`, or
/// `None` if there is none within the limit on `attempts`.
fn first_split(
    fact: &Fact,
    parent: &impl HeldValues,
    tests: &[JoinTest],
    sequence: &SequencePattern,
    attempts: &SplitAttempts,
) -> Option<SplitLengths> {
    if attempts.exceeded() {
        return None;
    }
    match sequence.search_with_prefix(
        fact,
        &mut |split, checked, complete| {
            sequence_join_prefix_matches(split, checked, complete, parent, tests)
        },
        &mut |event| match event {
            SplitEvent::Match(split) => ControlFlow::Break(Some(split.lengths.clone())),
            SplitEvent::Step if attempts.admits(1) => ControlFlow::Continue(()),
            SplitEvent::Step => ControlFlow::Break(None),
        },
    ) {
        ControlFlow::Break(lengths) => lengths,
        ControlFlow::Continue(()) => None,
    }
}

/// Whether a candidate split passes the plan's constant tests and the join tests.
pub(crate) fn split_matches(
    split: &SplitView<'_>,
    parent: &impl HeldValues,
    tests: &[JoinTest],
    sequence: &SequencePattern,
) -> bool {
    sequence.accepts(split) && evaluate_join_fields(|slot| split.get(slot), parent, tests)
}

/// Some of the splits of a fact that match.
#[derive(Clone, Default)]
struct SplitMatches {
    /// Their capture lengths, in the order of the search.
    matches: SmallVec<[SplitLengths; 2]>,
    /// Their places, if other nodes have the same ones and all are still to come.
    places: SmallVec<[Arc<Place>; 2]>,
    /// How many to ask for next, or zero if the search found all.
    next: usize,
}

/// Up to `size` of the splits of `fact` that match, behind the match with the
/// capture lengths `after`, or none if the search would exceed the limit on `attempts`.
fn sequence_matches(
    fact: &Fact,
    parent: &impl HeldValues,
    tests: &[JoinTest],
    sequence: &SequencePattern,
    after: Option<&[usize]>,
    size: usize,
    attempts: &SplitAttempts,
) -> SplitMatches {
    if attempts.exceeded() {
        return SplitMatches::default();
    }
    let mut matches = SmallVec::new();
    let search = sequence.search_after(
        fact,
        after,
        &mut |split, checked, complete| {
            sequence_join_prefix_matches(split, checked, complete, parent, tests)
        },
        &mut |event| {
            match event {
                SplitEvent::Match(split) => {
                    matches.push(split.lengths.clone());
                    if matches.len() >= size {
                        return ControlFlow::Break(());
                    }
                }
                SplitEvent::Step if attempts.admits(1) => {}
                SplitEvent::Step => {
                    matches.clear();
                    return ControlFlow::Break(());
                }
            }
            ControlFlow::Continue(())
        },
    );
    // Queued matches stay in proportion to those that entered already.
    let next = if search.is_break() && !matches.is_empty() {
        (size * 2).min(SPLIT_BATCH)
    } else {
        0
    };
    SplitMatches {
        matches,
        places: SmallVec::new(),
        next,
    }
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
    use crate::binding::field;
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
        assert!(root_token.values.is_empty());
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
        let tests = test_host::tests_of(rule, 0);
        let (predicate, predicate_memory) = rete.beta.create_predicate_node(join, Some(tests));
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
        let tests = test_host::tests_of(RuleId(1), 0);
        let (predicate, _) = rete.beta.create_predicate_node(root, Some(tests));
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
        let join1_bindings = vec![SlotIndex::Ordered(0)];
        let (join1_id, _join1_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem1, vec![], join1_bindings);
        let var_x = BoundField {
            node: join1_id,
            index: 0,
        };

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
        let (join1, _) =
            rete.beta
                .create_join_node(root, threshold_alpha, vec![], vec![SlotIndex::Ordered(0)]);
        let var_x = BoundField {
            node: join1,
            index: 0,
        };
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
        let (join1, _) =
            rete.beta
                .create_join_node(root, base_alpha, vec![], vec![SlotIndex::Ordered(0)]);
        let var_x = BoundField {
            node: join1,
            index: 0,
        };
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

        let join1_bindings = vec![SlotIndex::Ordered(0)];
        let (join1_id, _join1_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem1, vec![], join1_bindings);
        let var_x = BoundField {
            node: join1_id,
            index: 0,
        };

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

        let join1_bindings = vec![SlotIndex::Ordered(0), SlotIndex::Ordered(1)];
        let (join1_id, join1_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem1, vec![], join1_bindings);
        let var_x = BoundField {
            node: join1_id,
            index: 0,
        };
        let var_y = BoundField {
            node: join1_id,
            index: 1,
        };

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

        // Verify bindings
        let x_binding = rete
            .token_store
            .value(token_id, var_x)
            .expect("?x should be bound");
        let y_binding = rete
            .token_store
            .value(token_id, var_y)
            .expect("?y should be bound");

        assert!(
            matches!(**x_binding, Value::Symbol(_)),
            "?x should be alice symbol"
        );
        assert!(matches!(**y_binding, Value::Integer(42)), "?y should be 42");
    }

    #[test]
    fn retraction_with_variable_bindings() {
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

        let join1_bindings = vec![SlotIndex::Ordered(0)];
        let (join1_id, _join1_mem_id) =
            rete.beta
                .create_join_node(root_id, alpha_mem1, vec![], join1_bindings);
        let var_x = BoundField {
            node: join1_id,
            index: 0,
        };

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
        let (join_id, _) =
            rete.beta
                .create_join_node(root, item_alpha, vec![], vec![SlotIndex::Ordered(0)]);
        let var_x = BoundField {
            node: join_id,
            index: 0,
        };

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
            join_key: None,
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
            join_key: None,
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
            join_key: None,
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
    fn exhausted_block_order_rebases_all_chronology_together() {
        use crate::exists::{ExistsMemory, ExistsMemoryId};
        use crate::negative::{NegativeMemory, NegativeMemoryId};
        let mut rete = ReteNetwork::new();
        let mut tokens: slotmap::SlotMap<TokenId, ()> = slotmap::SlotMap::with_key();
        let older_parent = tokens.insert(());
        let newer_parent = tokens.insert(());
        let mut facts: slotmap::SlotMap<FactId, ()> = slotmap::SlotMap::with_key();
        let blocker = facts.insert(());
        let mut negative = NegativeMemory::new(NegativeMemoryId(0));
        negative.add_blocker(newer_parent, blocker, u64::MAX - 1);
        let mut exists = ExistsMemory::new(ExistsMemoryId(0));
        exists.set_support(older_parent, blocker, u64::MAX - 3);
        rete.beta.neg_memories.push(negative);
        rete.beta.exists_memories.push(exists);
        rete.next_block_order = u64::MAX;
        rete.validate_block_orders().unwrap();

        assert_eq!(rete.allocate_block_order(), 2);
        let exists = &rete.beta.exists_memories[0];
        assert_eq!(exists.support_order(older_parent), Some(0));
        assert_eq!(rete.beta.neg_memories[0].block_order(newer_parent), Some(1));
        assert_eq!(rete.allocate_block_order(), 3);
        rete.validate_block_orders().unwrap();
    }

    #[test]
    fn ncc_snapshot_rejects_forged_holders_and_groups() {
        for corruption in 0..11 {
            let mut symbols = SymbolTable::new();
            let (mut rete, item, blocker, reason) =
                build_ncc_rule_item_not_and_block_reason(&mut symbols);
            let mut facts = FactBase::new();
            for value in [1, 2] {
                for relation in [item, item, blocker, reason, reason] {
                    let id = facts.assert_ordered(relation, smallvec![Value::Integer(value)]);
                    rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
                }
            }
            rete.validate_snapshot(&facts, &symbols).unwrap();
            let ncc = &mut rete.beta.ncc_memories[0];
            assert_eq!(ncc.groups.len(), 2);
            let ids: Vec<_> = ncc.groups.keys().collect();
            let group = ncc.groups.get_mut(ids[0]).unwrap();
            let mut results = group.results.iter().copied();
            let [result, younger] = [0, 1].map(|_| results.next().unwrap());
            drop(results);
            let held = ncc.held.get_mut(&result).unwrap();
            let parents: Vec<_> = held.iter().collect();
            match corruption {
                // Members of one group in another.
                0 => {
                    let keys = [0, 1].map(|index| ncc.groups[ids[index]].key.clone());
                    let first: Vec<_> = ncc.groups[ids[0]].results.iter().copied().collect();
                    ncc.restore_keys::<&'static str>(
                        |member| Ok(keys[usize::from(first.contains(&member))].clone()),
                        |key, other| Ok(key == other),
                    )
                    .unwrap();
                }
                // A match that no result holds.
                1 => {
                    held.remove(parents[0]);
                    group.open.insert(parents[0]);
                }
                // Another first result.
                2 => {
                    group.results.remove(&result);
                    group.results.insert(result);
                }
                3 => {
                    group.results.remove(&result);
                }
                // The matches in another order.
                4 => {
                    let rank = ncc.parents[&parents[0]].rank;
                    ncc.parents.get_mut(&parents[0]).unwrap().rank = ncc.parents[&parents[1]].rank;
                    ncc.parents.get_mut(&parents[1]).unwrap().rank = rank;
                }
                5 => {
                    ncc.parents.remove(&parents[0]);
                    held.remove(parents[0]);
                }
                // A held match that is passed on.
                6 => ncc.set_passed(parents[0], parents[1]),
                7 => ncc.next_rank = 1,
                // A match kept back although there are no test CEs.
                8 => {
                    held.remove(parents[0]);
                    ncc.parents.get_mut(&parents[0]).unwrap().group = None;
                }
                // A match held by a younger result of its group.
                9 => {
                    let held = ncc.held.remove(&result).unwrap();
                    ncc.held.insert(younger, held);
                }
                // A match held by a result of another group.
                10 => {
                    held.remove(parents[0]);
                    let other = ncc.groups[ids[1]].results.iter().next().unwrap();
                    ncc.held.get_mut(other).unwrap().push(parents[0]);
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
    fn a_result_that_is_there_already_holds_a_new_match_at_once() {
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
            join_key: None,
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
            let (join1, _) = rete.beta.create_join_node(
                root,
                base_alpha,
                vec![],
                vec![SlotIndex::Ordered(0)],
            );
            let var_x = BoundField {
                node: join1,
                index: 0,
            };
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
            let root = rete.beta.root_id();
            let (join1, join1_mem_id) = rete.beta.create_join_node(
                root,
                a_mem,
                vec![],
                vec![SlotIndex::Ordered(0)],
            );
            let var_x = BoundField {
                node: join1,
                index: 0,
            };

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
        let (join1, _) =
            rete.beta
                .create_join_node(root, base_alpha, vec![], vec![SlotIndex::Ordered(0)]);
        let var_x = BoundField {
            node: join1,
            index: 0,
        };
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
                join_key: None,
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
                join_key: None,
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

    /// What the join before this one binds.
    fn prefix_variable(rete: &ReteNetwork, join: NodeId) -> BoundField {
        let parent = rete.beta.get_node(join).and_then(BetaNode::parent_node);
        BoundField {
            node: parent.unwrap(),
            index: 0,
        }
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
            &rete.token_store.values_of(parent).unwrap(),
        )
    }

    /// What an index of the partial matches finds for a fact.
    fn prefix_right_candidates(
        rete: &ReteNetwork,
        join: NodeId,
        fact: &Fact,
    ) -> Option<Vec<TokenId>> {
        let Some(BetaNode::Join {
            parent,
            tests,
            sequence,
            ..
        }) = rete.beta.get_node(join)
        else {
            panic!("a join");
        };
        let memory = rete.beta.memory_id_for_node(*parent).unwrap();
        let memory = rete.beta.get_memory(memory).unwrap();
        let tests = indexable_tests(tests, sequence.as_deref());
        indexed_parent_tokens(memory, tests, fact).map(<[_]>::to_vec)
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
            prefix_right_candidates(&fixture.rete, join, row_fact),
            Some(vec![parent])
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
                let variable = prefix_variable(&fixture.rete, join);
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
        let variable = prefix_variable(&fixture.rete, join);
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
            vec![(SlotIndex::Ordered(0), prefix_variable(&fixture.rete, join))]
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
        let bad = &fixture.facts.get(bad).unwrap().fact;
        let candidates = prefix_right_candidates(&fixture.rete, join, bad).unwrap();
        assert_eq!(candidates.len(), 1);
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
        let row = &fixture.facts.get(row).unwrap().fact;
        assert!(prefix_right_candidates(&fixture.rete, join, row).is_none());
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
                beta_var: field(0),
                test_type: JoinTestType::NotEqual,
            },
            JoinTest {
                alpha_slot: SlotIndex::Ordered(1),
                beta_var: field(1),
                test_type: JoinTestType::Equal,
            },
            JoinTest {
                alpha_slot: SlotIndex::Ordered(2),
                beta_var: field(2),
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
                (SlotIndex::Ordered(1), field(1)),
                (SlotIndex::Ordered(2), field(2)),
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
            alpha_slot: SlotIndex::Ordered(0),
            beta_var: field(0),
            test_type: JoinTestType::Equal,
        }];

        // The projection is one scalar; the physical slot can hold [scalar].
        assert!(indexable_tests(&tests, Some(&sequence)).next().is_none());
        let whole = [JoinTest {
            alpha_slot: SlotIndex::Template(0),
            ..tests[0].clone()
        }];
        assert_eq!(
            indexable_tests(&whole, Some(&sequence)).collect::<Vec<_>>(),
            vec![(SlotIndex::Template(0), field(0))]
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
            alpha_slot: SlotIndex::Ordered(0),
            beta_var: field(0),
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
                alpha_slot: SlotIndex::Ordered(index),
                beta_var: field(u32::try_from(index).unwrap()),
                test_type: JoinTestType::Equal,
            })
            .collect();

        // Only the scalar slot, written third, has a split-independent position.
        assert_eq!(
            indexable_tests(&tests, Some(&sequence)).collect::<Vec<_>>(),
            vec![(SlotIndex::Template(0), field(2))]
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
            join_key: None,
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
            let parent = Self::predicates(rete, self.join, rule, predicates);
            rete.beta
                .create_terminal_node(parent, rule, Salience::DEFAULT);
        }

        fn predicates(
            rete: &mut ReteNetwork,
            parent: NodeId,
            rule: RuleId,
            predicates: u32,
        ) -> NodeId {
            (0..predicates).fold(parent, |parent, condition| {
                let tests = test_host::tests_of(rule, condition);
                rete.beta.create_predicate_node(parent, Some(tests)).0
            })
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
            let (first, _) = rete.beta.create_join_node(self.join, alpha, vec![], vec![]);
            let bottom = Self::predicates(rete, first, RuleId(1), predicates);
            let (ncc, _, _) =
                rete.beta
                    .create_ncc_node(self.join, bottom, false, vec![], vec![], None);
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
        let beta = &mut fixture.host.rete.beta;
        let (empty, _) = beta.create_predicate_node(root, None);
        let terminal = beta.create_terminal_node(empty, RuleId(1), Salience::DEFAULT);
        let priming = RulePriming::new(empty, terminal, UnmatchedFacts::default());
        fixture.host.drive().prime_rule(&priming);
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
                        condition: test_host::condition(0),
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
        let conditions = vec![
            pattern(item),
            CompilableCondition::Exists(vec![pattern(blocker), pattern(other)]),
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
            join_key: None,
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
            condition: test_host::condition(0),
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
                        condition: test_host::condition(99),
                        own_join: false,
                    },
                ])],
                vec![absent],
            ),
            (
                vec![CompilableCondition::Exists(vec![
                    positive.clone(),
                    positive,
                ])],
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
