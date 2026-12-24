//! Matching a new rule against the facts that are there, a port of
//! `IncrementalReset` in CLIPS's `incrrset.c`.
//!
//! CLIPS does this in two steps. First it primes each new join whose input is
//! there because the rule shares it: from the last join of the rule to the first,
//! and at a join from the right with the subnetwork before the joins above. Then it
//! sends every fact, the oldest first, through the patterns that no other rule has.
//! A join does not see a match of such a pattern before that, but it finds all
//! matches of a pattern that an older rule has too. If the new rule keeps those in a
//! memory of its own, that is filled before anything else.

use std::sync::Arc;

use smallvec::SmallVec;

use super::{
    AlphaEntryType, AlphaMemory, AlphaMemoryId, BetaMemory, BetaNode, Fact, FactId, MatchHost,
    NetworkDrive, NodeId, PatternNodeId, Place, SlotIndex, Timestamp, TokenId, Value, ValueRef,
};
use crate::beta::LateBinding;
use crate::pattern_network::LatePattern;
use crate::pattern_walk::{translate_lengths, WalkPlan, WalkTree};

/// The matching a newly built rule still needs.
///
/// Building a rule's nodes and matching them against existing facts are
/// separate steps: matching can evaluate test CEs, so it runs through
/// [`NetworkDrive::prime_rule`] once the compiler has let go of the network.
#[must_use = "a rule matches nothing until it is primed"]
#[derive(Debug)]
pub struct RulePriming {
    /// The first node of the rule that no other rule had before.
    first_new_node: NodeId,
    /// The terminal of each variant of the rule.
    terminals: SmallVec<[NodeId; 1]>,
    unmatched: UnmatchedFacts,
}

/// A walked pattern: its relation and the memory that holds its matches.
type Walk = (AlphaEntryType, AlphaMemoryId);

/// What building a rule leaves to the host about the facts that are there.
#[derive(Debug, Default)]
pub(crate) struct UnmatchedFacts {
    /// New walked patterns, whose memories are still empty.
    pub(crate) walks: Vec<Walk>,
    /// Facts for which a constant test of a new pattern is an error.
    pub(crate) errors: Vec<(FactId, NodeId)>,
}

impl RulePriming {
    pub(crate) fn new(first_new_node: NodeId, terminal: NodeId, unmatched: UnmatchedFacts) -> Self {
        Self {
            first_new_node,
            terminals: smallvec::smallvec![terminal],
            unmatched,
        }
    }

    /// Add what the next variant of the same rule needs, so that all of them are
    /// primed together.
    pub fn append(&mut self, next: Self) {
        self.terminals.extend(next.terminals);
        self.unmatched.walks.extend(next.unmatched.walks);
        self.unmatched.errors.extend(next.unmatched.errors);
    }
}

/// How far the installation of a rule has come.
pub(super) struct Installation {
    /// The patterns that only the new rule has.
    patterns: rustc_hash::FxHashSet<PatternNodeId>,
    /// The latest fact that has been sent through them.
    latest: Option<Timestamp>,
}

impl Installation {
    /// Whether only the new rule has a pattern.
    pub(super) fn is_new(&self, pattern: PatternNodeId) -> bool {
        self.patterns.contains(&pattern)
    }
}

impl<H: MatchHost> NetworkDrive<H> {
    /// Match a rule that [`ReteCompiler`](crate::ReteCompiler) has just added
    /// to the network against the facts already present.
    pub fn prime_rule(mut self, priming: &RulePriming) {
        self.bind_late_values();
        let patterns = self.new_patterns(priming.first_new_node);
        let (new, known): (Vec<_>, Vec<_>) =
            priming.unmatched.walks.iter().cloned().partition(|walk| {
                let pattern = self.walked_plan(walk.1).map(|plan| plan.pattern);
                pattern.is_some_and(|pattern| patterns.contains(&pattern))
            });
        self.fill_known_patterns(known);
        let facts = self.host.facts();
        let before = facts.next_timestamp;
        if !facts.is_empty() {
            let installation = priming.first_new_node.0;
            for pattern in &patterns {
                if let Some(node) = self.beta.patterns.nodes.get_mut(pattern) {
                    node.late = Some(LatePattern {
                        before,
                        installation,
                    });
                }
            }
        }
        self.installing = Some(Installation {
            patterns,
            latest: None,
        });
        let mut primed = rustc_hash::FxHashSet::default();
        for &terminal in &priming.terminals {
            self.prime_upward(terminal, priming.first_new_node, &mut primed);
        }
        self.replay_facts(&new, &priming.unmatched.errors);
        self.installing = None;
    }

    fn walked_plan(&self, memory: AlphaMemoryId) -> Option<&Arc<WalkPlan>> {
        let walk = self.alpha.get_memory(memory)?.walk.as_ref()?;
        Some(&walk.plan)
    }

    /// Fill new memories of walked patterns that an older rule has too.
    ///
    /// CLIPS tests nothing again there. If the older rule needs a walk as well, the
    /// matches come from its memory, and otherwise there is no test whose evaluation
    /// can be observed, except those that CLIPS drops.
    fn fill_known_patterns(&mut self, mut walks: Vec<Walk>) {
        let new: SmallVec<[AlphaMemoryId; 4]> = walks.iter().map(|walk| walk.1).collect();
        walks.retain(|walk| !self.take_over_splits(walk.1, &new));
        let trees = self.walk_trees(&walks);
        if trees.is_empty() {
            return;
        }
        let facts = self.host.facts().iter();
        let mut facts: Vec<_> = facts
            .filter_map(|(id, entry)| Some((entry.timestamp, id, trees.of(&entry.fact)?)))
            .collect();
        facts.sort_unstable_by_key(|(timestamp, _, _)| *timestamp);
        for (_, fact, tree) in facts {
            self.walk_patterns(tree, fact);
        }
    }

    /// Fill a memory from an older one with the same matches, whose plan can number
    /// their fields differently. Returns whether there is one.
    fn take_over_splits(&mut self, memory: AlphaMemoryId, new: &[AlphaMemoryId]) -> bool {
        let source = self.walked_plan(memory).and_then(|plan| {
            let known = &self.beta.patterns.node(plan.pattern).memories;
            let mut known = known.iter().filter(|other| !new.contains(other));
            known.find_map(|&other| {
                let known = self.walked_plan(other).filter(|known| known.agrees(plan))?;
                Some((other, known.sequence.clone()?, plan.sequence.clone()?))
            })
        });
        let Some((source, from, to)) = source else {
            return false;
        };
        let facts: Vec<FactId> = self
            .alpha
            .get_memory(source)
            .map_or_else(Vec::new, |memory| memory.iter().collect());
        for fact in facts {
            let splits = self.alpha.accepted_splits(source, fact).cloned();
            for lengths in splits.into_iter().flatten() {
                if !self.admits_listed_facts(1, |_| None) {
                    return true;
                }
                let (rete, facts) = self.host.split();
                let entry = facts.get(fact);
                let split = entry.and_then(|it| translate_lengths(&it.fact, &from, &lengths, &to));
                if let (Some(entry), Some(split)) = (entry, split) {
                    rete.alpha.accept(memory, fact, &entry.fact, Some(split));
                }
            }
        }
        true
    }

    /// The walks that fill some memories.
    fn walk_trees(&mut self, walks: &[Walk]) -> WalkTrees {
        let memories: Vec<AlphaMemoryId> = walks.iter().map(|walk| walk.1).collect();
        let mut trees = WalkTrees::default();
        for (relation, _) in walks {
            if trees.0.iter().all(|(other, _)| other != relation) {
                let tree = self.alpha.walk_tree(relation, Some(&memories));
                trees.0.push((relation.clone(), tree));
            }
        }
        trees
    }

    /// Add what the new rule reads to the existing matches of the joins that did
    /// not bind it before, and to all matches that extend those. Joins that bind a
    /// variable already do this as they match.
    fn bind_late_values(&mut self) {
        for LateBinding {
            join,
            slot,
            variable,
        } in std::mem::take(&mut self.beta.late_bindings)
        {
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
                    let value = if node == join {
                        self.late_value(join, slot, token_id)
                    } else {
                        let token = self.token_store.get(token_id);
                        let parent = token.and_then(|token| token.parent);
                        let parent = parent.and_then(|parent| self.token_store.get(parent));
                        parent.and_then(|parent| parent.bindings.get(variable).cloned())
                    };
                    let Some(value) = value else {
                        continue;
                    };
                    let rete = &mut **self;
                    if let Some(memory) = rete.beta.get_memory_mut(memory_id) {
                        memory.index_late_binding(token_id, variable, &value);
                    }
                    if let Some(token) = rete.token_store.tokens.get_mut(token_id) {
                        token.bindings.set(variable, value);
                    }
                }
            }
        }
    }

    /// The field that a match of a join binds, or the address of its fact.
    fn late_value(
        &self,
        join: NodeId,
        slot: Option<SlotIndex>,
        token: TokenId,
    ) -> Option<ValueRef> {
        let fact = self.token_store.get(token)?.fact?;
        let Some(slot) = slot else {
            let address = self.host.fact_address(fact)?;
            return Some(ValueRef::new(Value::FactAddress(address)));
        };
        let lengths = self.token_store.sequence_matches.get(token);
        let view = self.view(join, fact, lengths)?;
        Some(ValueRef::new(view.get(slot)?.clone()))
    }

    /// The pattern nodes that only nodes from `first_new_node` on are entered from.
    fn new_patterns(&self, first_new_node: NodeId) -> rustc_hash::FxHashSet<PatternNodeId> {
        let new_nodes = (first_new_node.0..self.beta.next_node_id().0).map(NodeId);
        new_nodes
            .filter_map(|node| self.beta.pattern_entry(node))
            .map(|(pattern, _)| pattern)
            .filter(|&pattern| {
                let oldest = self.beta.patterns.node(pattern).subscribers.first();
                oldest.is_some_and(|node| node.0 >= first_new_node.0)
            })
            .collect()
    }

    /// Whether a new pattern has yet to be matched against a fact.
    pub(super) fn is_awaited(&self, pattern: PatternNodeId, fact: FactId) -> bool {
        self.installing.as_ref().is_some_and(|installing| {
            let entry = self.host.facts().get(fact);
            installing.is_new(pattern) && entry.map(|entry| entry.timestamp) > installing.latest
        })
    }
    /// Prime the new joins from `last` up to the first condition of its rule.
    fn prime_upward(
        &mut self,
        last: NodeId,
        first_new_node: NodeId,
        primed: &mut rustc_hash::FxHashSet<NodeId>,
    ) {
        let mut current = last;
        // Everything above an old node, and its subnetwork, is old too.
        while current.0 >= first_new_node.0 {
            let Some(node) = self.beta.get_node(current) else {
                return;
            };
            let Some(parent) = node.parent_node() else {
                return;
            };
            let bottom = match node {
                BetaNode::Ncc { partner, .. } => {
                    let partner = self.beta.get_node(*partner);
                    partner.and_then(BetaNode::parent_node)
                }
                _ => None,
            };
            if parent.0 < first_new_node.0 && primed.insert(current) {
                self.prime_node(current, parent, bottom, first_new_node);
            }
            if let Some(bottom) = bottom {
                self.prime_upward(bottom, first_new_node, primed);
            }
            current = parent;
        }
    }

    /// Send the existing partial matches of `parent` to a new node below it.
    ///
    /// A new join from the right can also find its whole subnetwork there. CLIPS
    /// then leaves out the results and passes on a partial match that they should
    /// hold. This is a defect, so they come first here.
    fn prime_node(
        &mut self,
        node: NodeId,
        parent: NodeId,
        bottom: Option<NodeId>,
        first_new_node: NodeId,
    ) {
        if let Some((bottom, BetaNode::Ncc { partner, .. })) = bottom
            .filter(|bottom| bottom.0 < first_new_node.0)
            .zip(self.beta.get_node(node))
        {
            for result in self.take_over_matches(bottom, *partner, first_new_node) {
                self.ncc_right_activate(node, result);
            }
        }
        for token in self.take_over_matches(parent, node, first_new_node) {
            if self.token_store.get(token).is_some() {
                self.propagate_to_child(token, node);
            }
        }
    }

    /// The matches that a new node finds at its parent, in the order in which it
    /// sees them.
    ///
    /// CLIPS copies them from the memory of the newest join that is already there.
    /// A new match goes to the front of a memory on the left of a join, so the copy
    /// has the opposite order, and the new join keeps visiting them that way.
    fn take_over_matches(
        &mut self,
        parent: NodeId,
        node: NodeId,
        first_new_node: NodeId,
    ) -> SmallVec<[TokenId; 8]> {
        let now = self.token_store.next_birth;
        let children = self.beta.get_node(parent).and_then(BetaNode::child_nodes);
        let sibling = children
            .into_iter()
            .flat_map(|children| children.iter().rev())
            .copied()
            .find(|child| child.0 < first_new_node.0);
        let from_right =
            |node| matches!(self.beta.get_node(node), Some(BetaNode::NccPartner { .. }));
        let (sibling_is_right, is_right) = (sibling.is_some_and(from_right), from_right(node));
        let Some(memory) = self
            .find_memory_for_node(parent)
            .and_then(|memory| self.beta.get_memory(memory))
        else {
            return SmallVec::new();
        };
        let matches: SmallVec<[TokenId; 8]> = memory.iter().collect();
        if parent == self.beta.root_id() || matches.is_empty() {
            return matches;
        }
        let birth = |token| self.token_store.birth(token);
        let seen = sibling
            .and_then(|sibling| memory.late_order(sibling))
            .cloned()
            .unwrap_or_default()
            .extended(now, sibling_is_right);
        let births: Vec<u64> = matches.iter().map(|&token| birth(token)).collect();
        let order = seen.arrange(matches, birth);
        let taken_over = if is_right { seen } else { seen.reversed() };
        let id = memory.id;
        if let Some(memory) = self.beta.get_memory_mut(id) {
            memory.set_late_order(node, taken_over, &births, is_right);
        }
        order
    }

    /// Send the facts that are there through the new patterns, of which `walks` are
    /// walked.
    fn replay_facts(&mut self, walks: &[Walk], errors: &[(FactId, NodeId)]) {
        let Some(installing) = &self.installing else {
            return;
        };
        let mut arrivals = rustc_hash::FxHashMap::<FactId, Arrival<'_>>::default();
        for &pattern in &installing.patterns {
            for &memory in &self.beta.patterns.node(pattern).memories {
                let memory = self.alpha.get_memory(memory);
                for fact in memory.into_iter().flat_map(AlphaMemory::iter) {
                    arrivals.entry(fact).or_default().patterns.push(pattern);
                }
            }
        }
        for &(fact, test) in errors {
            arrivals.entry(fact).or_default().errors.push(test);
        }
        let trees = self.walk_trees(walks);
        let facts = self.host.facts();
        if !trees.is_empty() {
            for (id, entry) in facts.iter() {
                if let Some(tree) = trees.of(&entry.fact) {
                    arrivals.entry(id).or_default().tree = Some(tree);
                }
            }
        }
        let mut arrivals: Vec<_> = arrivals
            .into_iter()
            .filter_map(|(id, arrival)| Some((facts.get(id)?.timestamp, id, arrival)))
            .collect();
        arrivals.sort_unstable_by_key(|(timestamp, _, _)| *timestamp);

        for (timestamp, fact, mut arrival) in arrivals {
            if self.partial_match_limit_exceeded {
                return;
            }
            if let Some(installing) = &mut self.installing {
                installing.latest = Some(timestamp);
            }
            arrival.patterns.sort_unstable();
            arrival.patterns.dedup();
            match (&arrival.patterns[..], &arrival.errors[..], arrival.tree) {
                ([pattern], [], None) if !self.beta.patterns.node(*pattern).has_choices() => {
                    self.enter_pattern(*pattern, Place::new(), fact);
                }
                (_, errors, tree) => {
                    self.enter_matches(fact, arrival.patterns.clone(), errors, tree);
                }
            }
        }
    }
}

/// The trees for the walked patterns of some relations.
#[derive(Default)]
struct WalkTrees(Vec<(AlphaEntryType, Arc<WalkTree>)>);

impl WalkTrees {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Which walk to send a fact on.
    fn of(&self, fact: &Fact) -> Option<&WalkTree> {
        let relation = AlphaEntryType::of(fact);
        let tree = self.0.iter().find(|(other, _)| *other == relation);
        tree.map(|(_, tree)| &**tree)
    }
}

/// How the new patterns match a fact.
#[derive(Default)]
struct Arrival<'t> {
    /// Those whose alpha memories hold it.
    patterns: SmallVec<[PatternNodeId; 4]>,
    /// Constant tests that are errors.
    errors: SmallVec<[NodeId; 1]>,
    tree: Option<&'t WalkTree>,
}
