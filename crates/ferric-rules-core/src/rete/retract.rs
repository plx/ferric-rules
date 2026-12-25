//! Retraction of facts and of the partial matches that build on others.
//!
//! CLIPS removes the matches of a fact one at a time, the last one found first.
//! With each match go the partial matches that contain it, the [last copy](super::copies)
//! first and what extends a partial match before the partial match itself. Whatever one
//! of them blocks or supports is settled when its turn comes (`retract.c`). Here all
//! of them are removed at once and what they held is settled afterwards, in the
//! order of these turns. That is the same because CLIPS ignores a partial match
//! with the fact that waits for its removal. What is settled can also take a partial match
//! that these extend, and then their turns come at once ([`PendingReleases`]).
//!
//! CLIPS does not ignore a partial match that goes for another reason, because a condition
//! has lost its support or is blocked. Until its turn comes, a group can still pass it on,
//! and a rule is activated once more ([`NetworkDrive::retract_token_cascade`]).

use std::cmp::Reverse;

use rustc_hash::FxHashMap as HashMap;
use smallvec::SmallVec;

use super::copies::{ChildPlaces, CopyTime};
use super::ncc::NccResult;
use super::{
    ferric_span, Activation, BetaNode, Fact, FactEntry, FactId, MatchHost, NetworkDrive, NodeId,
    Place, Timestamp, Token, TokenId,
};

/// What a retraction releases.
pub(super) enum Transition {
    Negative(NodeId, TokenId),
    Ncc(NccResult),
    Exists(NodeId, TokenId),
}

/// A copy of a partial match that has to do with a group.
enum Copied {
    /// It is a result.
    Result(NccResult),
    /// It has entered the node of a group from the left.
    Entry(NodeId, TokenId),
}

/// The turn of a transition: first the last match of the fact, then for each match
/// what its partial matches hold and then what it holds itself, the newest first. A
/// turn that takes place during another one starts with the times of that one.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TransitionKey(Reverse<MatchTurn>, Holder, SmallVec<[CopyTime; 2]>);

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Holder {
    PartialMatch,
    Match,
}

/// Orders the matches of a fact by when they were found: first by the
/// installation of the rule that did not have the pattern before.
pub(super) type MatchTurn = (u32, Place);

impl TransitionKey {
    /// The turn of what a match of the fact blocks or supports since `order`.
    pub(super) fn block(found: MatchTurn, order: u64) -> Self {
        let time = (Reverse(order), (false, 0));
        Self(Reverse(found), Holder::Match, smallvec::smallvec![time])
    }
}

/// A fact that goes. Without its timestamp, all patterns count as older.
#[derive(Clone, Copy)]
struct Retracted<'f> {
    id: FactId,
    fact: &'f Fact,
    timestamp: Option<Timestamp>,
}

/// The turns of the results that a retraction takes, as far as they have been asked for.
#[derive(Default)]
struct ResultTurns {
    places: ChildPlaces,
    /// By result and the partner node that it has entered.
    known: HashMap<(TokenId, NodeId), TransitionKey>,
    /// The place of each partial match among those that a result releases at a node.
    released: HashMap<(NodeId, TokenId), HashMap<TokenId, u64>>,
}

/// What the results that a retracted fact takes with it have yet to release, by each
/// partial match that has passed a negated or existential condition, does not have the
/// fact itself and is part of the result. Each comes with its turns from there on.
pub(super) type PendingReleases = HashMap<TokenId, Vec<(SmallVec<[CopyTime; 2]>, NccResult)>>;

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
        let mut releases = self.results_among(&removed);
        releases.retain(|&(result, _)| {
            self.unlist_result(result);
            self.withdraw_result(result)
        });
        self.collect_match_retractions(
            fact_id,
            fact,
            timestamp,
            &affected_alpha_mems,
            &mut transitions,
        );
        let single = releases.len() + transitions.len() < 2;
        let mut turns = ResultTurns::default();
        let retracted = Retracted {
            id: fact_id,
            fact,
            timestamp,
        };
        for (result, partner) in releases {
            let key = if single {
                TransitionKey::block(MatchTurn::default(), 0)
            } else {
                self.expect_release(result, partner, fact_id, &mut turns.places);
                self.result_turn(result.token, partner, retracted, &mut turns)
            };
            transitions.push((key, Transition::Ncc(result)));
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
                Transition::Ncc(result) => self.settle_release(result),
                Transition::Exists(node, parent) => {
                    self.apply_exists_retraction(node, parent, fact_id);
                }
            }
        }
        self.must_stop();

        removed_activations
    }

    /// Cascade-retract a token that passes a partial match on, with all its
    /// descendants, and settle what those held as subnetwork results.
    ///
    /// Unlike a partial match with the retracted fact, one of these can still take what a
    /// result releases or what follows from that, until its own turn comes. If some of them
    /// have entered the node of a group, all tokens therefore stay for so long.
    pub(super) fn retract_token_cascade(&mut self, token_id: TokenId) {
        let mut removed = Vec::new();
        self.token_store.collect_subtree(token_id, &mut removed);
        let results = self.results_among(&removed);
        let pending = self.pending_releases.remove(&token_id).unwrap_or_default();
        // Nothing depends on the order if no result holds anything.
        let releases = !pending.is_empty()
            || results
                .iter()
                .any(|&(result, _)| self.holds_matches(result));
        let entries = if releases {
            self.group_entries(&removed)
        } else {
            Vec::new()
        };
        let at_once = entries.is_empty();
        let ordered = releases && results.len() + pending.len() + entries.len() > 1;
        let mut places = ChildPlaces::default();
        let token = self.token_store.get(token_id);
        let above = token.and_then(|token| token.parent);
        let mut turns = |token, node| {
            if ordered {
                self.turns_below(above, token, node, &mut places)
            } else {
                SmallVec::new()
            }
        };
        let mut copies = Vec::with_capacity(results.len() + pending.len() + entries.len());
        for &(result, partner) in &results {
            copies.push((turns(result.token, partner), Copied::Result(result)));
        }
        for (node, token) in entries {
            let mut turns = turns(token, node);
            // It goes after all that extends it.
            turns.push((Reverse(0), (true, u64::MAX)));
            copies.push((turns, Copied::Entry(node, token)));
        }
        if at_once {
            for (result, _) in results {
                self.unlist_result(result);
            }
            self.remove_tokens(std::mem::take(&mut removed), &mut Vec::new());
        }
        let pending = pending.into_iter();
        copies.extend(pending.map(|(turns, result)| (turns, Copied::Result(result))));
        copies.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        for (_, copy) in copies {
            match copy {
                Copied::Result(result) => {
                    if !at_once {
                        self.unlist_result(result);
                    }
                    self.withdraw_result(result);
                    self.settle_release(result);
                }
                Copied::Entry(node, token) => self.withdraw_entry(node, token),
            }
        }
        if !at_once && self.token_store.get(token_id).is_some() {
            removed.clear();
            self.token_store.collect_subtree(token_id, &mut removed);
            self.remove_tokens(removed, &mut Vec::new());
        }
    }

    /// Take a partial match out of the node of a group, with what the node has passed on.
    fn withdraw_entry(&mut self, node: NodeId, token: TokenId) {
        let Some(BetaNode::Ncc { ncc_memory, .. }) = self.beta.get_node(node) else {
            return;
        };
        let memory_id = *ncc_memory;
        let memory = self.beta.get_ncc_memory_mut(memory_id);
        if let Some(passed) = memory.and_then(|memory| memory.take_passed(token)) {
            self.retract_token_cascade(passed);
        }
        if let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) {
            let listed = memory.has_entered(token);
            memory.remove_parent(token);
            self.release_listed_facts(usize::from(listed));
        }
    }

    /// The nodes of groups that some tokens have entered as partial matches.
    fn group_entries(&self, tokens: &[TokenId]) -> Vec<(NodeId, TokenId)> {
        let mut entries = Vec::new();
        for &token in tokens {
            let owner = self.token_store.get(token).map(|token| token.owner_node);
            let owner = owner.and_then(|owner| self.beta.get_node(owner));
            let children = owner.and_then(BetaNode::child_nodes);
            for &node in children.into_iter().flat_map(|children| children.iter()) {
                if matches!(self.beta.get_node(node), Some(BetaNode::Ncc { .. })) {
                    entries.push((node, token));
                }
            }
        }
        entries
    }

    /// Remember what a result of a retracted fact releases for the case that a partial
    /// match before the fact goes first.
    fn expect_release(
        &mut self,
        result: NccResult,
        partner: NodeId,
        fact_id: FactId,
        places: &mut ChildPlaces,
    ) {
        let mut chain = SmallVec::<[(TokenId, NodeId, bool); 8]>::new();
        let mut before = 0;
        let mut entered = partner;
        let mut current = Some(result.token);
        while let Some((id, token)) = current.and_then(|id| Some((id, self.token_store.get(id)?))) {
            let passed = matches!(
                self.beta.get_node(token.owner_node),
                Some(BetaNode::Ncc { .. } | BetaNode::Exists { .. })
            );
            chain.push((id, entered, passed));
            if token.fact == Some(fact_id) {
                before = chain.len();
            }
            entered = token.owner_node;
            current = token.parent;
        }
        for index in before..chain.len() {
            let (above, _, passed) = chain[index];
            if passed {
                let turns = chain[..=index].iter().rev();
                let turns = turns.map(|&(id, entered, _)| self.copy_time(id, entered, places));
                let turns = turns.collect();
                let pending = self.pending_releases.entry(above).or_default();
                pending.push((turns, result));
            }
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
            let entries = self.token_store.entries_of(id).len();
            self.release_listed_facts(entries);
            self.token_store.remove(id);
        }
    }

    /// The subnetwork results among some tokens, with the partner node that each has
    /// entered.
    fn results_among(&self, tokens: &[TokenId]) -> Vec<(NccResult, NodeId)> {
        let mut results = Vec::new();
        if self.beta.ncc_memories.is_empty() {
            return results;
        }
        for &token in tokens {
            let owner = self.token_store.get(token).map(|token| token.owner_node);
            let owner = owner.and_then(|owner| self.beta.get_node(owner));
            let children = owner.and_then(BetaNode::child_nodes);
            for &partner in children.into_iter().flat_map(|children| children.iter()) {
                if let Some(&BetaNode::NccPartner { ncc_node: node, .. }) =
                    self.beta.get_node(partner)
                {
                    results.push((NccResult { node, token }, partner));
                }
            }
        }
        results
    }

    /// The turn of a subnetwork result that a retracted fact takes with it. It goes with
    /// the last match of the fact that it contains, unless an existential condition in it
    /// has lost its support by then.
    fn result_turn(
        &self,
        result: TokenId,
        partner: NodeId,
        retracted: Retracted<'_>,
        turns: &mut ResultTurns,
    ) -> TransitionKey {
        if let Some(known) = turns.known.get(&(result, partner)) {
            return known.clone();
        }
        let mut first: Option<TransitionKey> = None;
        let mut below = SmallVec::<[CopyTime; 4]>::new();
        let mut entered = partner;
        let mut current = Some(result);
        while let Some((id, token)) = current.and_then(|id| Some((id, self.token_store.get(id)?))) {
            below.push(self.copy_time(id, entered, &mut turns.places));
            let turn = if token.fact == Some(retracted.id) {
                let turn = self.match_turn(token.owner_node, id, retracted);
                Some(TransitionKey(
                    Reverse(turn),
                    Holder::PartialMatch,
                    SmallVec::new(),
                ))
            } else {
                self.support_turn(token, retracted, turns)
            };
            if let Some(mut turn) = turn {
                turn.2.extend(below.iter().rev().copied());
                first = Some(first.map_or(turn.clone(), |first| first.min(turn)));
            }
            entered = token.owner_node;
            current = token.parent;
        }
        let first = first.unwrap_or_else(|| TransitionKey::block(MatchTurn::default(), 0));
        turns.known.insert((result, partner), first.clone());
        first
    }

    /// The turn of the match of a retracted fact in a token of a join.
    fn match_turn(&self, join: NodeId, token: TokenId, retracted: Retracted<'_>) -> MatchTurn {
        let Some(BetaNode::Join {
            pattern, sequence, ..
        }) = self.beta.get_node(join)
        else {
            return MatchTurn::default();
        };
        let lengths = self.token_store.match_lengths(token).unwrap_or_default();
        let place = self.match_place(*pattern, sequence.as_deref(), lengths);
        let pattern = self.beta.patterns.node(*pattern);
        (pattern.installation_for(retracted.timestamp), place)
    }

    /// When the support of a token goes that has passed an existential condition, if the
    /// retraction leaves none.
    fn support_turn(
        &self,
        token: &Token,
        retracted: Retracted<'_>,
        turns: &mut ResultTurns,
    ) -> Option<TransitionKey> {
        let node = token.owner_node;
        let parent = token.parent?;
        match self.beta.get_node(node)? {
            BetaNode::Exists {
                exists_memory,
                pattern,
                ..
            } => {
                let memory = self.beta.get_exists_memory(*exists_memory)?;
                if memory.primary_support(parent) != Some(retracted.id)
                    || memory.support_count(parent) > 1
                    || self.can_search_next(node, parent)
                {
                    return None;
                }
                let place = self.first_match_place(node, parent, retracted.fact);
                let pattern = self.beta.patterns.node(*pattern);
                let found = (pattern.installation_for(retracted.timestamp), place);
                Some(TransitionKey::block(found, memory.support_order(parent)?))
            }
            BetaNode::Ncc {
                exists: true,
                partner,
                ncc_memory,
                ..
            } => {
                let memory = self.beta.get_ncc_memory(*ncc_memory)?;
                let holder = memory.released_by(parent)?;
                let mut turn = self.result_turn(holder, *partner, retracted, turns);
                let released = turns
                    .released
                    .entry((node, holder))
                    .or_insert_with(|| memory.releases(holder).zip(0..).collect());
                let place = released.get(&parent).copied().unwrap_or_default();
                turn.2.push((Reverse(0), (false, place)));
                Some(turn)
            }
            _ => None,
        }
    }

    /// The turns of the partial matches from the one below `above` to the result
    /// that has entered `partner`.
    fn turns_below(
        &self,
        above: Option<TokenId>,
        result: TokenId,
        partner: NodeId,
        places: &mut ChildPlaces,
    ) -> SmallVec<[CopyTime; 2]> {
        let mut turns = SmallVec::new();
        let mut entered = partner;
        let mut current = Some(result);
        while let Some((id, token)) = current
            .filter(|id| Some(*id) != above)
            .and_then(|id| Some((id, self.token_store.get(id)?)))
        {
            turns.push(self.copy_time(id, entered, places));
            entered = token.owner_node;
            current = token.parent;
        }
        turns.reverse();
        turns
    }
}
