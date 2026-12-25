//! When CLIPS has made its copies of a partial match.
//!
//! In CLIPS each join has its own copy of every partial match that enters it (`PPDrive`
//! in `drive.c`). A retraction goes through the copies whose last match is the one that
//! goes, the last copy first, and from each copy through those that extend it, in the
//! same way (`PosEntryRetractAlpha` and `PosEntryRetractBeta` in `retract.c`). What a
//! copy blocks or supports is settled when its turn comes, so the order shows.
//!
//! Here one token stands for the copies of all nodes below its own. When each of them was
//! made mostly follows from what is known anyway:
//!
//! - A new token enters the nodes at once, the newest one first, so its birth tells when
//!   it did, and the order of the nodes tells the copies of one token apart.
//! - A node that is added later gets the tokens that are there when its rule is
//!   installed. Its [`LateOrder`](crate::beta::LateOrder) knows this time.
//!
//! The first is not enough if what follows from a match at one node holds the same match
//! once more, as with two rules that start with `(a ?) (b ?)` and one of which goes on
//! with `(b ?)`. The token of `(a ?) (b ?) (b ?)` is then younger than that of
//! `(a ?) (b ?)`, but older than the copy which the other rule gets of this one. Only in
//! this case the time is noted ([`TokenStore::entries`](crate::TokenStore)).

use std::cmp::Reverse;

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use smallvec::SmallVec;

use super::{BetaNode, FactId, MatchHost, NetworkDrive, NodeId, ReteNetwork, TokenId};

/// The time of a copy. That of the last one is the least.
///
/// The second part tells copies with the same time apart: those of one token that nodes
/// have got from the start, or those that a late node has got at once.
pub(super) type CopyTime = (Reverse<u64>, (bool, u64));

/// For each fact, the birth of the last token whose own match is one of it, among those
/// inserted since something needed to know.
pub(super) type LastMatches = Option<HashMap<FactId, u64>>;

/// The places of nodes among the children of their parents.
#[derive(Default)]
pub(super) struct ChildPlaces(HashMap<NodeId, u32>);

impl<H: MatchHost> NetworkDrive<H> {
    /// Whether what follows from a match at a join can hold the same match once more.
    /// That takes a newer node with the same pattern.
    fn can_repeat(&self, join: NodeId) -> bool {
        let entry = self.beta.pattern_entry(join);
        entry.is_some_and(|(pattern, _)| {
            let newest = self.beta.patterns.node(pattern).subscribers.last();
            newest.is_some_and(|newest| newest.0 > join.0)
        })
    }

    /// Note that a join has a new match. Returns the time from which on the nodes below
    /// it get their copies if these need one of their own.
    pub(super) fn note_match(
        &mut self,
        join: NodeId,
        nodes_below: usize,
        (token, fact): (TokenId, FactId),
    ) -> Option<u64> {
        let repeats = nodes_below > 1 && self.can_repeat(join);
        if repeats && self.last_matches.is_none() {
            self.last_matches = Some(HashMap::default());
        }
        let birth = self.token_store.birth(token);
        if let Some(last) = &mut self.last_matches {
            last.insert(fact, birth);
        }
        repeats.then_some(birth)
    }

    /// The time from which on new nodes below `parent` get copies of its matches if these
    /// need one of their own.
    pub(super) fn note_late_copies(&mut self, parent: NodeId) -> Option<u64> {
        let joined = matches!(self.beta.get_node(parent), Some(BetaNode::Join { .. }));
        let repeats = joined && self.can_repeat(parent);
        if repeats && self.last_matches.is_none() {
            self.last_matches = Some(HashMap::default());
        }
        repeats.then_some(self.token_store.next_birth)
    }

    /// Note that a token enters a node now, if one with the same match has come since its
    /// last entry, or else since the `first` node got a copy.
    pub(super) fn note_copy(&mut self, token: TokenId, node: NodeId, first: Option<u64>) {
        let Some((first, last)) = first.zip(self.last_matches.as_ref()) else {
            return;
        };
        let fact = self.token_store.get(token).and_then(|token| token.fact);
        let Some(&last) = fact.and_then(|fact| last.get(&fact)) else {
            return;
        };
        let noted = self.token_store.entries_of(token).last();
        if last > noted.map_or(first, |entry| entry.1.max(first))
            && !matches!(self.beta.get_node(node), Some(BetaNode::Terminal { .. }))
            && self.admits_listed_facts(1, |_| None)
        {
            self.token_store.note_entry(token, node);
        }
    }

    /// When a node got its copy of a token.
    pub(super) fn copy_time(
        &self,
        id: TokenId,
        node: NodeId,
        places: &mut ChildPlaces,
    ) -> CopyTime {
        let birth = self.token_store.birth(id);
        let Some(owner) = self.token_store.get(id).map(|token| token.owner_node) else {
            return (Reverse(birth), (false, 0));
        };
        let entries = self.token_store.entries_of(id);
        let late = |node| self.beta.late_copy(owner, node, birth);
        if let Some((time, place)) = late(node) {
            // A late node gets one token after another, so the next has its own entry.
            let entry = entries.iter().find(|entry| entry.0 == node);
            return entry.map_or((Reverse(time), place), |entry| (Reverse(entry.1), place));
        }
        // The oldest node has got it last.
        let place = self.child_place(owner, node, places);
        let entered = |entry: &&(NodeId, u64)| {
            late(entry.0).is_none() && self.child_place(owner, entry.0, places) >= place
        };
        let entry = entries.iter().rev().find(entered);
        let time = entry.map_or(birth, |entry| entry.1);
        (Reverse(time), (false, place.into()))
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

impl ReteNetwork {
    /// Forget when tokens entered nodes that are about to be removed. If the nodes that
    /// they entered next stay, the entry goes to the first of these.
    pub(super) fn retain_entries(&mut self, retained: &HashSet<NodeId>) {
        let changed: Vec<TokenId> = self
            .token_store
            .entries
            .iter()
            .filter(|(_, entries)| entries.iter().any(|(node, _)| !retained.contains(node)))
            .map(|(id, _)| id)
            .collect();
        for id in changed {
            let birth = self.token_store.birth(id);
            let owner = self.token_store.get(id).map(|token| token.owner_node);
            let late = |node| owner.and_then(|owner| self.beta.late_copy(owner, node, birth));
            let children = owner.and_then(|owner| self.beta.get_node(owner));
            let children = children.and_then(BetaNode::child_nodes);
            let mut kept = SmallVec::<[(NodeId, u64); 1]>::new();
            for &(node, time) in self.token_store.entries_of(id) {
                let next = if retained.contains(&node) {
                    Some(node)
                } else if late(node).is_some() {
                    None
                } else {
                    let later = children
                        .into_iter()
                        .flat_map(|children| children.iter().rev());
                    let mut later = later.skip_while(|it| **it != node).copied();
                    later.find(|it| retained.contains(it) && late(*it).is_none())
                };
                if let Some(node) = next {
                    kept.retain(|entry| entry.0 != node);
                    kept.push((node, time));
                }
            }
            if kept.is_empty() {
                self.token_store.entries.remove(id);
            } else if let Some(entries) = self.token_store.entries.get_mut(id) {
                *entries = kept;
            }
        }
    }
}
