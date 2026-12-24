//! Matching a new rule against the facts that are there, a port of
//! `IncrementalReset` in CLIPS's `incrrset.c`.
//!
//! CLIPS does this in two steps. First it primes each new join whose input is
//! there because the rule shares it: from the last join of the rule to the first,
//! and at a join from the right with the subnetwork before the joins above. Then it
//! sends every fact, the oldest first, through the patterns that no other rule has.
//! A join does not see a match of such a pattern before that.

use std::sync::Arc;

use smallvec::SmallVec;

use super::{
    AlphaEntryType, AlphaMemory, AlphaMemoryId, BetaMemory, BetaNode, FactId, MatchHost,
    NetworkDrive, NodeId, PatternNodeId, Place, SlotIndex, Timestamp, TokenId, Value, ValueRef,
};
use crate::beta::LateBinding;
use crate::pattern_network::LatePattern;
use crate::pattern_walk::WalkTree;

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

/// What building a rule leaves to the host about the facts that are there.
#[derive(Debug, Default)]
pub(crate) struct UnmatchedFacts {
    /// New walked patterns, whose memories are still empty.
    pub(crate) walks: Vec<(AlphaEntryType, AlphaMemoryId)>,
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
        self.replay_facts(&priming.unmatched);
        self.installing = None;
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

    /// Send the facts that are there through the new patterns.
    fn replay_facts(&mut self, unmatched: &UnmatchedFacts) {
        let Some(installing) = &self.installing else {
            return;
        };
        let mut arrivals = rustc_hash::FxHashMap::<FactId, Arrival>::default();
        for &pattern in &installing.patterns {
            for &memory in &self.beta.patterns.node(pattern).memories {
                let memory = self.alpha.get_memory(memory);
                for fact in memory.into_iter().flat_map(AlphaMemory::iter) {
                    arrivals.entry(fact).or_default().patterns.push(pattern);
                }
            }
        }
        for &(fact, test) in &unmatched.errors {
            arrivals.entry(fact).or_default().errors.push(test);
        }
        let walks: Vec<AlphaMemoryId> = unmatched.walks.iter().map(|it| it.1).collect();
        let mut trees: Vec<(AlphaEntryType, Arc<WalkTree>)> = Vec::new();
        for (relation, _) in &unmatched.walks {
            if trees.iter().all(|(other, _)| other != relation) {
                let tree = self.alpha.walk_tree(relation, Some(&walks));
                trees.push((relation.clone(), tree));
            }
        }
        let facts = self.host.facts();
        if !trees.is_empty() {
            for (id, entry) in facts.iter() {
                let relation = AlphaEntryType::of(&entry.fact);
                if let Some(tree) = trees.iter().position(|(other, _)| *other == relation) {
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
            let tree = arrival.tree.map(|tree| &*trees[tree].1);
            match (&arrival.patterns[..], &arrival.errors[..], tree) {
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

/// How the new patterns match a fact.
#[derive(Default)]
struct Arrival {
    /// Those whose alpha memories hold it.
    patterns: SmallVec<[PatternNodeId; 4]>,
    /// Constant tests that are errors.
    errors: SmallVec<[NodeId; 1]>,
    /// Which walk to send it on.
    tree: Option<usize>,
}
