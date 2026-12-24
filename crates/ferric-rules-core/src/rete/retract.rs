//! Retraction of facts and of the partial matches that build on others.
//!
//! CLIPS removes the matches of a fact one at a time, the last one found first.
//! With each match go the partial matches that contain it, the newest first and
//! what extends a partial match before the partial match itself. Whatever one of
//! them blocks or supports is settled when its turn comes (`retract.c`). Here all
//! of them are removed at once and what they held is settled afterwards, in the
//! order of these turns. That is the same because CLIPS ignores a partial match
//! that waits for its removal.

use std::cmp::Reverse;

use smallvec::SmallVec;

use super::ncc::NccRelease;
use super::{
    ferric_span, Activation, BetaNode, Fact, FactEntry, FactId, MatchHost, NetworkDrive, NodeId,
    Place, Timestamp, TokenId,
};

/// What a retraction releases.
pub(super) enum Transition {
    Negative(NodeId, TokenId),
    Ncc(NccRelease),
    Exists(NodeId, TokenId),
}

/// The turn of a transition: first the last match of the fact, then for each match
/// what its partial matches hold and then what it holds itself, the newest first.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TransitionKey(Reverse<MatchTurn>, u8, SmallVec<[Turn; 2]>);

/// Orders the matches of a fact by when they were found: first by the
/// installation of the rule that did not have the pattern before.
pub(super) type MatchTurn = (u32, Place);

/// The turn of a partial match among those that extend the same one, by age and by
/// the node that it has entered. CLIPS gives each node a copy of its own.
type Turn = (Reverse<u64>, u32);

impl TransitionKey {
    /// The turn of what a match of the fact blocks or supports since `order`.
    pub(super) fn block(found: MatchTurn, kind: u8, order: u64) -> Self {
        Self(
            Reverse(found),
            kind,
            smallvec::smallvec![(Reverse(order), 0)],
        )
    }
}

/// The places of nodes among the children of their parents.
#[derive(Default)]
struct ChildPlaces(rustc_hash::FxHashMap<NodeId, u32>);

impl<H: MatchHost> NetworkDrive<H> {
    /// Retract a fact that the host has just removed from its facts.
    ///
    /// Removes all tokens containing this fact (cascading), cleans up beta memories
    /// and the agenda, and removes the fact from alpha memories.
    ///
    /// Returns the list of activations that were removed.
    pub fn retract_fact(self, entry: &FactEntry) -> Vec<Activation> {
        self.withdraw_fact(entry.id, &entry.fact, Some(entry.timestamp))
    }

    /// Retract a fact. Without its timestamp, all patterns count as older.
    pub(super) fn withdraw_fact(
        mut self,
        fact_id: FactId,
        fact: &Fact,
        timestamp: Option<Timestamp>,
    ) -> Vec<Activation> {
        ferric_span!(trace_span, "rete_retract", fact_id = ?fact_id);

        // Find all tokens containing this fact, with those that extend them.
        let affected: rustc_hash::FxHashSet<TokenId> =
            self.token_store.tokens_containing(fact_id).collect();
        let mut removed = Vec::with_capacity(affected.len());
        for root in self.token_store.retraction_roots(&affected) {
            self.token_store.collect_subtree(root, &mut removed);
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
        self.fact_values.remove(fact_id);

        let mut transitions = Vec::new();
        let releases = self.withdraw_results(&removed);
        self.collect_match_retractions(
            fact_id,
            fact,
            timestamp,
            &affected_alpha_mems,
            &mut transitions,
        );
        let single = releases.len() + transitions.len() < 2;
        let mut places = ChildPlaces::default();
        for (result, partner, release) in releases {
            let key = if single {
                TransitionKey::block(MatchTurn::default(), 0, 0)
            } else {
                self.result_turn(result, partner, (fact_id, timestamp), &mut places)
            };
            transitions.push((key, Transition::Ncc(release)));
        }
        transitions.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));

        // Remove stale memory references before newly unblocked paths propagate.
        let mut removed_activations = Vec::with_capacity(4);
        self.remove_tokens(removed, &mut removed_activations);
        for (_, transition) in transitions {
            match transition {
                Transition::Negative(node, parent) => {
                    self.apply_negative_retraction(node, parent, fact_id);
                }
                Transition::Ncc(release) => self.settle_release(release),
                Transition::Exists(node, parent) => {
                    self.apply_exists_retraction(node, parent, fact_id);
                }
            }
        }

        removed_activations
    }

    /// Cascade-retract a token that passes a partial match on, with all its
    /// descendants, and settle what those held as subnetwork results.
    pub(super) fn retract_token_cascade(&mut self, token_id: TokenId) {
        let mut removed = Vec::new();
        self.token_store.collect_subtree(token_id, &mut removed);
        let mut releases = self.withdraw_results(&removed);
        if releases.len() > 1 {
            let mut places = ChildPlaces::default();
            let above = self
                .token_store
                .get(token_id)
                .and_then(|token| token.parent);
            releases.sort_by_cached_key(|&(result, partner, _)| {
                self.turns_below(above, result, partner, &mut places)
            });
        }
        self.remove_tokens(removed, &mut Vec::new());
        for (_, _, release) in releases {
            self.settle_release(release);
        }
    }

    /// Remove tokens from their memories, the agenda and the store.
    fn remove_tokens(&mut self, tokens: Vec<TokenId>, activations: &mut Vec<Activation>) {
        // A token leaves the store last, because the others can read its values.
        for &id in &tokens {
            let Some(owner) = self.token_store.get(id).map(|token| token.owner_node) else {
                continue;
            };
            activations.extend(self.agenda.remove_activations_for_token(id));
            if let Some(memory) = self.find_memory_for_node(owner) {
                let rete = &mut **self;
                if let Some(memory) = rete.beta.get_memory_mut(memory) {
                    memory.remove_indexed(id, |field| rete.token_store.value(id, field));
                }
            }
            self.cleanup_negative_memories_for_token(id, owner);
        }
        for id in tokens {
            self.token_store.remove(id);
        }
    }

    /// Take tokens that are about to be removed from the NCC nodes which they are
    /// results of. Returns what those that held something release, with the result
    /// and the partner node that it has entered.
    fn withdraw_results(&mut self, tokens: &[TokenId]) -> Vec<(TokenId, NodeId, NccRelease)> {
        let mut releases = Vec::new();
        if self.beta.ncc_memories.is_empty() {
            return releases;
        }
        for &result in tokens {
            let Some(children) = self
                .token_store
                .get(result)
                .and_then(|token| self.beta.get_node(token.owner_node))
                .and_then(BetaNode::child_nodes)
                .cloned()
            else {
                continue;
            };
            for &child in children.iter() {
                let Some(BetaNode::NccPartner { ncc_node, .. }) = self.beta.get_node(child) else {
                    continue;
                };
                let release = self.withdraw_result(*ncc_node, result);
                releases.extend(release.map(|release| (result, child, release)));
            }
        }
        releases
    }

    /// The turn of a subnetwork result that a retracted fact takes with it.
    fn result_turn(
        &self,
        result: TokenId,
        partner: NodeId,
        (fact_id, timestamp): (FactId, Option<Timestamp>),
        places: &mut ChildPlaces,
    ) -> TransitionKey {
        // The result goes with the last match of the fact that it contains.
        let mut last: Option<(MatchTurn, Option<TokenId>)> = None;
        let mut current = Some(result);
        while let Some((id, token)) = current.and_then(|id| Some((id, self.token_store.get(id)?))) {
            if token.fact == Some(fact_id) {
                if let Some(BetaNode::Join {
                    pattern, sequence, ..
                }) = self.beta.get_node(token.owner_node)
                {
                    let lengths = self.token_store.match_lengths(id).unwrap_or_default();
                    let place = self.match_place(*pattern, sequence.as_deref(), lengths);
                    let pattern = self.beta.patterns.node(*pattern);
                    let found = (pattern.installation_for(timestamp), place);
                    if last.as_ref().map_or(true, |(other, _)| found > *other) {
                        last = Some((found, token.parent));
                    }
                }
            }
            current = token.parent;
        }
        let (found, above) = last.unwrap_or_default();
        let turns = self.turns_below(above, result, partner, places);
        TransitionKey(Reverse(found), 0, turns)
    }

    /// The turns of the partial matches from the one below `above` to the result
    /// that has entered `partner`.
    fn turns_below(
        &self,
        above: Option<TokenId>,
        result: TokenId,
        partner: NodeId,
        places: &mut ChildPlaces,
    ) -> SmallVec<[Turn; 2]> {
        let mut turns = SmallVec::new();
        let mut entered = partner;
        let mut current = Some(result);
        while let Some((id, token)) = current
            .filter(|id| Some(*id) != above)
            .and_then(|id| Some((id, self.token_store.get(id)?)))
        {
            // The copies of one partial match go in the order opposite to that in
            // which their nodes saw it, which is the order of the children.
            let place = self.child_place(token.owner_node, entered, places);
            turns.push((Reverse(self.token_store.birth(id)), place));
            entered = token.owner_node;
            current = token.parent;
        }
        turns.reverse();
        turns
    }

    fn child_place(&self, parent: NodeId, child: NodeId, places: &mut ChildPlaces) -> u32 {
        if let Some(&place) = places.0.get(&child) {
            return place;
        }
        let children = self.beta.get_node(parent).and_then(BetaNode::child_nodes);
        let children = children.into_iter().flat_map(|children| children.iter());
        places
            .0
            .extend((0..).zip(children).map(|(place, &child)| (child, place)));
        places.0.get(&child).copied().unwrap_or_default()
    }
}
