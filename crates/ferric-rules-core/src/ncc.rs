//! NCC (Negated Conjunctive Condition) memory: which subnetwork result holds
//! which partial match.
//!
//! In Rete, NCC implements `(not (and (pattern1) (pattern2) ...))` by building
//! a "subnetwork" of join nodes that evaluate the conjunction. An NCC node in
//! the main beta network watches the subnetwork's results. While there is one for
//! a parent token, the node does not pass the token on. `(exists (and ...))` uses
//! the same node the other way round: a result lets the token pass.
//!
//! ## Groups
//!
//! The memory follows the right memory and the block lists of CLIPS's join from
//! the right (`drive.c`, `retract.c`). There a result concerns every parent token
//! that agrees with it on the variables which the conjunction reads, not only the
//! one it extends. Parent tokens and results that agree on these variables form a
//! group.
//!
//! ## Held and open tokens
//!
//! A parent token is either open or held by one result of its group. A new parent
//! token goes to the oldest result, and a new result is offered to the open parent
//! tokens, the newest first. When a result that holds tokens goes away, they are
//! released in the opposite order: each is held by the next younger result, or it
//! is open again if there is none.
//!
//! So the oldest result holds all of them, unless test CEs follow the condition.
//! While these fail, a parent token can be open although there are results. Any of
//! them can hold it later, when the test CEs pass.
//!
//! A parent token is barred if the test CEs will never let it pass. It takes no
//! part in this any more and belongs to no group.
//!
//! ## NCC partner
//!
//! The NCC partner node sits at the bottom of the subnetwork. When a token
//! reaches the partner, it is a new result of the NCC node.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use slotmap::SlotMap;
use smallvec::SmallVec;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::binding::ValueRef;
use crate::ordered_set::OrderedSet;
use crate::token::TokenId;

/// Unique identifier for an NCC memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NccMemoryId(pub u32);

/// What the tokens of a group agree on: the value of each variable that the
/// conjunction reads from the partial match before it, or nothing if it has no value.
///
/// The values belong to the partial matches. No group copies them, and only the first
/// one hashes them.
#[derive(Clone, Debug, Default)]
pub struct NccGroupKey {
    values: KeyValues,
    hash: u64,
}

/// Most groups read one variable or none.
#[derive(Clone, Debug, Default)]
enum KeyValues {
    #[default]
    None,
    One(Option<ValueRef>),
    Many(Arc<[Option<ValueRef>]>),
}

impl NccGroupKey {
    pub(crate) fn values(&self) -> &[Option<ValueRef>] {
        match &self.values {
            KeyValues::None => &[],
            KeyValues::One(value) => std::slice::from_ref(value),
            KeyValues::Many(values) => values,
        }
    }

    pub(crate) fn stored_hash(&self) -> u64 {
        self.hash
    }

    /// Whether two keys are clones of one another.
    pub(crate) fn is(&self, other: &Self) -> bool {
        matches!(
            (&self.values, &other.values),
            (KeyValues::Many(a), KeyValues::Many(b)) if Arc::ptr_eq(a, b)
        )
    }
}

impl FromIterator<Option<ValueRef>> for NccGroupKey {
    fn from_iter<I: IntoIterator<Item = Option<ValueRef>>>(values: I) -> Self {
        let values: SmallVec<[Option<ValueRef>; 1]> = values.into_iter().collect();
        let mut state = rustc_hash::FxHasher::default();
        for value in &values {
            value
                .as_ref()
                .map(ValueRef::structural_hash)
                .hash(&mut state);
        }
        let mut values = values;
        let values = match values.len() {
            0 => KeyValues::None,
            1 => KeyValues::One(values.pop().flatten()),
            _ => KeyValues::Many(values.into_vec().into()),
        };
        Self {
            values,
            hash: state.finish(),
        }
    }
}

impl PartialEq for NccGroupKey {
    fn eq(&self, other: &Self) -> bool {
        let same = |pair: (&Option<ValueRef>, &Option<ValueRef>)| match pair {
            (Some(a), Some(b)) => a.is(b) || a.structural_eq(b),
            (None, None) => true,
            _ => false,
        };
        let (values, others) = (self.values(), other.values());
        self.hash == other.hash
            && values.len() == others.len()
            && (self.is(other) || values.iter().zip(others).all(same))
    }
}

impl Eq for NccGroupKey {}

slotmap::new_key_type! {
    /// Identifies a group within an [`NccMemory`].
    pub(crate) struct NccGroupId;
}

/// A parent token that has reached the NCC node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NccParent {
    /// Greater for a token that arrived later.
    pub(crate) rank: u64,
    /// The token that passes this one on, if there is one.
    pub(crate) passed: Option<TokenId>,
    /// Its group, unless it is barred.
    pub(crate) group: Option<NccGroupId>,
}

/// The parent tokens that a result holds.
///
/// CLIPS links a parent token in front of those that a result holds already. When
/// that result goes away, it hands them to the next one from the front on, which
/// reverses their order. To do this at once for any number of them, they are in
/// two sets: the first held first, they are `earlier` backwards and then `later`.
#[derive(Default)]
pub(crate) struct HeldTokens {
    earlier: OrderedSet<TokenId>,
    later: OrderedSet<TokenId>,
}

impl HeldTokens {
    fn is_empty(&self) -> bool {
        self.earlier.is_empty() && self.later.is_empty()
    }

    fn len(&self) -> usize {
        self.earlier.len() + self.later.len()
    }

    /// All of them, the first held first.
    pub(crate) fn iter(&self) -> impl DoubleEndedIterator<Item = TokenId> + '_ {
        self.earlier.iter().rev().chain(&self.later).copied()
    }

    fn contains(&self, parent: TokenId) -> bool {
        self.later.contains(&parent) || self.earlier.contains(&parent)
    }

    pub(crate) fn push(&mut self, parent: TokenId) {
        self.later.insert(parent);
    }

    pub(crate) fn remove(&mut self, parent: TokenId) -> bool {
        self.later.remove(&parent) || self.earlier.remove(&parent)
    }

    /// Remove the one held last.
    fn pop(&mut self) -> Option<TokenId> {
        let last = self.iter().next_back()?;
        self.remove(last);
        Some(last)
    }

    /// Take over what another result held, the one held last first. Only the
    /// shorter of the two sequences moves.
    fn take_over(&mut self, mut other: Self) {
        if self.len() < other.len() {
            std::mem::swap(&mut other.earlier, &mut other.later);
            for parent in self.iter().rev() {
                other.earlier.insert(parent);
            }
            *self = other;
        } else {
            for parent in other.iter().rev() {
                self.push(parent);
            }
        }
    }
}

/// Snapshots have one sequence.
#[cfg(feature = "serde")]
impl serde::Serialize for HeldTokens {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for HeldTokens {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self {
            earlier: OrderedSet::default(),
            later: OrderedSet::deserialize(deserializer)?,
        })
    }
}

/// Results and parent tokens that agree on what the conjunction reads.
#[derive(Default)]
pub(crate) struct NccGroup {
    pub(crate) key: NccGroupKey,
    /// Oldest first.
    pub(crate) results: OrderedSet<TokenId>,
    /// The parent tokens that no result holds, in no order that matters.
    pub(crate) open: OrderedSet<TokenId>,
}

impl NccGroup {
    fn is_empty(&self) -> bool {
        self.results.is_empty() && self.open.is_empty()
    }

    /// The oldest result, or the next one after another, that is not `gone`.
    fn next_result(&self, after: Option<TokenId>, gone: &HashSet<TokenId>) -> Option<TokenId> {
        let mut next = match after {
            Some(result) => self.results.after(&result),
            None => self.results.iter().next().copied(),
        };
        while let Some(result) = next.filter(|result| gone.contains(result)) {
            next = self.results.after(&result);
        }
        next
    }
}

/// NCC memory: the parent tokens and subnetwork results of one NCC node.
///
/// It keeps track of who holds whom. What that means for the token that passes a
/// parent token on is up to the node.
///
/// Only a token that enters needs its key. After that, the memory knows its group.
pub struct NccMemory {
    pub id: NccMemoryId,
    pub(crate) parents: HashMap<TokenId, NccParent>,
    /// All results with their groups.
    results: HashMap<TokenId, NccGroupId>,
    pub(crate) groups: SlotMap<NccGroupId, NccGroup>,
    /// The groups by the hashes of their keys.
    keys: HashMap<u64, SmallVec<[NccGroupId; 1]>>,
    /// The results that hold parent tokens.
    pub(crate) held: HashMap<TokenId, HeldTokens>,
    /// The results that are gone, but have yet to release what they held. Empty between
    /// two operations on the network.
    gone: HashSet<TokenId>,
    pub(crate) next_rank: u64,
}

impl NccMemory {
    /// Create a new, empty NCC memory.
    #[must_use]
    pub fn new(id: NccMemoryId) -> Self {
        Self {
            id,
            parents: HashMap::default(),
            results: HashMap::default(),
            groups: SlotMap::with_key(),
            keys: HashMap::default(),
            held: HashMap::default(),
            gone: HashSet::default(),
            next_rank: 0,
        }
    }

    /// The group with a key, which is new if there is none.
    fn group_with(&mut self, key: NccGroupKey) -> NccGroupId {
        let known = self.keys.entry(key.hash).or_default();
        let groups = &self.groups;
        if let Some(&group) = known.iter().find(|&&group| groups[group].key == key) {
            return group;
        }
        let group = self.groups.insert(NccGroup {
            key,
            ..NccGroup::default()
        });
        known.push(group);
        group
    }

    /// Forget a group if it has become empty.
    fn drop_if_empty(&mut self, id: NccGroupId) {
        let empty = self.groups.get(id).filter(|group| group.is_empty());
        let Some(hash) = empty.map(|group| group.key.hash) else {
            return;
        };
        self.groups.remove(id);
        if let Some(known) = self.keys.get_mut(&hash) {
            known.retain(|group| *group != id);
            if known.is_empty() {
                self.keys.remove(&hash);
            }
        }
    }

    fn group_of_parent(&self, parent: TokenId) -> Option<&NccGroup> {
        self.groups.get(self.parents.get(&parent)?.group?)
    }

    fn group_of_result(&self, result: TokenId) -> Option<&NccGroup> {
        self.groups.get(*self.results.get(&result)?)
    }

    /// Add a parent token, which is open at first. Returns the oldest result of
    /// its group.
    pub fn enter(&mut self, key: NccGroupKey, parent: TokenId) -> Option<TokenId> {
        let id = self.group_with(key);
        let entered = NccParent {
            rank: self.next_rank,
            passed: None,
            group: Some(id),
        };
        self.next_rank += 1;
        self.parents.insert(parent, entered);
        let group = &mut self.groups[id];
        group.open.insert(parent);
        group.next_result(None, &self.gone)
    }

    /// The next younger result of the same group.
    #[must_use]
    pub fn next_result(&self, result: TokenId) -> Option<TokenId> {
        self.group_of_result(result)?
            .next_result(Some(result), &self.gone)
    }

    /// Whether a parent token has reached the node.
    #[must_use]
    pub fn has_entered(&self, parent: TokenId) -> bool {
        self.parents.contains_key(&parent)
    }

    /// Add a result. Returns the open parent tokens of its group, newest first.
    pub fn add_result(&mut self, key: NccGroupKey, result: TokenId) -> SmallVec<[TokenId; 4]> {
        let id = self.group_with(key);
        self.results.insert(result, id);
        let group = &mut self.groups[id];
        group.results.insert(result);
        let mut open: SmallVec<[TokenId; 4]> = group.open.iter().copied().collect();
        if open.len() > 1 {
            open.sort_unstable_by_key(|parent| std::cmp::Reverse(self.parents[parent].rank));
        }
        open
    }

    /// Whether a parent token is open.
    #[must_use]
    pub fn is_open(&self, parent: TokenId) -> bool {
        self.group_of_parent(parent)
            .is_some_and(|group| group.open.contains(&parent))
    }

    /// Let a result of its group hold an open parent token.
    pub fn hold(&mut self, parent: TokenId, result: TokenId) {
        let id = self.parents.get(&parent).and_then(|parent| parent.group);
        if let Some(group) = id.and_then(|id| self.groups.get_mut(id)) {
            if group.results.contains(&result) && group.open.remove(&parent) {
                self.held.entry(result).or_default().push(parent);
            }
        }
    }

    /// Take an open parent token that has not passed out of its group for good.
    pub fn bar(&mut self, parent: TokenId) {
        let Some(entered) = self.parents.get_mut(&parent) else {
            return;
        };
        let Some(id) = entered.group.filter(|_| entered.passed.is_none()) else {
            return;
        };
        if self.groups[id].open.remove(&parent) {
            entered.group = None;
            self.drop_if_empty(id);
        }
    }

    /// Remove a result. Returns whether it held parent tokens. Until
    /// [`release_next`](Self::release_next) settles them, they are neither open nor
    /// held by a result that counts. Nothing changes if that is still to come for a
    /// result that has been removed before.
    pub fn remove_result(&mut self, result: TokenId) -> bool {
        let Some(&id) = self.results.get(&result) else {
            return false;
        };
        let holds = self.held.contains_key(&result) || self.gone.contains(&result);
        if holds {
            self.gone.insert(result);
        } else {
            self.forget_result(id, result);
        }
        holds
    }

    fn forget_result(&mut self, id: NccGroupId, result: TokenId) {
        self.results.remove(&result);
        self.groups[id].results.remove(&result);
        self.drop_if_empty(id);
    }

    /// Settle the parent tokens that a removed result held. The next younger result
    /// holds all of them now if there is one. Otherwise the one held last is open
    /// again and returned; the caller repeats this until none is left.
    pub fn release_next(&mut self, result: TokenId) -> Option<TokenId> {
        if !self.gone.contains(&result) {
            return None;
        }
        let id = *self.results.get(&result)?;
        let group = &mut self.groups[id];
        if let Some(next) = group.next_result(Some(result), &self.gone) {
            if let Some(held) = self.held.remove(&result) {
                self.held.entry(next).or_default().take_over(held);
            }
        } else if let Some(held) = self.held.get_mut(&result) {
            let last = held.pop();
            if held.is_empty() {
                self.held.remove(&result);
            }
            if let Some(parent) = last {
                group.open.insert(parent);
                return Some(parent);
            }
        }
        self.gone.remove(&result);
        self.forget_result(id, result);
        None
    }

    /// Whether a result holds parent tokens.
    pub(crate) fn is_holder(&self, result: TokenId) -> bool {
        self.held.contains_key(&result)
    }

    /// The result that holds a parent token, if it is gone and no other one can take over
    /// from it.
    pub(crate) fn released_by(&self, parent: TokenId) -> Option<TokenId> {
        let group = self.group_of_parent(parent)?;
        let mut results = group.results.iter().copied();
        let holds = |result: &TokenId| self.held.get(result).is_some_and(|it| it.contains(parent));
        let holder = results.find(holds)?;
        let released =
            self.gone.contains(&holder) && group.next_result(Some(holder), &self.gone).is_none();
        released.then_some(holder)
    }

    /// The parent tokens that a result holds, in the order in which it releases them.
    pub(crate) fn releases(&self, result: TokenId) -> impl Iterator<Item = TokenId> + '_ {
        let held = self.held.get(&result);
        held.into_iter().flat_map(|held| held.iter().rev())
    }

    /// Record the token that passes a parent token on.
    pub fn set_passed(&mut self, parent: TokenId, passed: TokenId) {
        if let Some(parent) = self.parents.get_mut(&parent) {
            parent.passed = Some(passed);
        }
    }

    /// The token that passes a parent token on.
    #[must_use]
    pub fn passed(&self, parent: TokenId) -> Option<TokenId> {
        self.parents.get(&parent)?.passed
    }

    /// Forget the token that passes a parent token on, and return it.
    pub fn take_passed(&mut self, parent: TokenId) -> Option<TokenId> {
        self.parents.get_mut(&parent)?.passed.take()
    }

    /// Remove all tracking for a parent token (cleanup on parent retraction).
    pub fn remove_parent(&mut self, parent: TokenId) {
        let Some(id) = self.parents.remove(&parent).and_then(|it| it.group) else {
            return;
        };
        let group = &mut self.groups[id];
        if !group.open.remove(&parent) {
            // Without test CEs the oldest result holds all tokens. With them, the
            // test CEs have failed for this one with the results that are older
            // than its own.
            let mut results = group.results.iter();
            let held = &mut self.held;
            let holder = results.find(|&it| held.get_mut(it).is_some_and(|it| it.remove(parent)));
            if let Some(result) = holder.filter(|&result| held[result].is_empty()) {
                held.remove(result);
            }
        }
        self.drop_if_empty(id);
    }

    /// Clear all state from this NCC memory.
    pub fn clear(&mut self) {
        self.parents.clear();
        self.results.clear();
        self.groups.clear();
        self.keys.clear();
        self.held.clear();
        self.gone.clear();
        self.next_rank = 0;
    }

    /// Check if the NCC memory has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.parents.is_empty() && self.groups.is_empty()
    }

    /// Verify internal consistency of the NCC memory.
    pub fn debug_assert_consistency(&self) {
        self.validate_consistency()
            .expect("inconsistent engine state");
    }

    /// Validate internal indexes without panicking.
    #[doc(hidden)]
    #[allow(clippy::too_many_lines)]
    pub fn validate_consistency(&self) -> Result<(), String> {
        let id = self.id;
        crate::snapshot::require!(
            self.next_rank <= crate::snapshot::MAX_TOKEN_COUNTER,
            "NccMemory {id:?}: ranks are out of range"
        );
        let mut ranks = HashSet::default();
        let mut barred = 0;
        for parent in self.parents.values() {
            crate::snapshot::require!(
                parent.rank < self.next_rank && ranks.insert(parent.rank),
                "NccMemory {id:?}: invalid rank of a parent token"
            );
            if parent.group.is_none() {
                barred += 1;
                crate::snapshot::require!(
                    parent.passed.is_none(),
                    "NccMemory {id:?}: barred parent token passes"
                );
            }
        }
        crate::snapshot::require!(
            self.gone.is_empty(),
            "NccMemory {id:?}: unfinished release of parent tokens"
        );
        let mut results = 0;
        let mut placed = HashSet::default();
        for (group_id, group) in &self.groups {
            crate::snapshot::require!(!group.is_empty(), "NccMemory {id:?}: empty group");
            results += group.results.len();
            crate::snapshot::require!(
                group
                    .results
                    .iter()
                    .all(|result| self.results.get(result) == Some(&group_id)),
                "NccMemory {id:?}: result in several groups"
            );
            for parent in &group.open {
                let known = self.parents.get(parent).and_then(|parent| parent.group);
                crate::snapshot::require!(
                    known == Some(group_id) && placed.insert(*parent),
                    "NccMemory {id:?}: parent token {parent:?} is unknown or in two places"
                );
            }
            let same = self.keys.get(&group.key.hash);
            crate::snapshot::require!(
                same.is_some_and(|same| same.iter().filter(|&&it| it == group_id).count() == 1),
                "NccMemory {id:?}: group cannot be found by its key"
            );
        }
        crate::snapshot::require!(
            results == self.results.len(),
            "NccMemory {id:?}: result without a group"
        );
        crate::snapshot::require!(
            self.keys.values().map(SmallVec::len).sum::<usize>() == self.groups.len(),
            "NccMemory {id:?}: key without a group"
        );
        for (result, held) in &self.held {
            let group = self.results.get(result).copied();
            crate::snapshot::require!(
                group.is_some() && !held.is_empty(),
                "NccMemory {id:?}: {result:?} is no result that holds parent tokens"
            );
            for parent in held.iter() {
                let known = self.parents.get(&parent).and_then(|parent| parent.group);
                crate::snapshot::require!(
                    known == group && placed.insert(parent),
                    "NccMemory {id:?}: parent token {parent:?} is unknown or in two places"
                );
            }
        }
        crate::snapshot::require!(
            placed.len() + barred == self.parents.len(),
            "NccMemory {id:?}: parent token without a group"
        );
        Ok(())
    }

    /// Whether the memory has a result that is not about to go.
    pub(crate) fn has_result(&self, result: TokenId) -> bool {
        self.results.contains_key(&result) && !self.gone.contains(&result)
    }

    /// The number of parent tokens and results in the memory. A parent token has one
    /// place at a time, whether it is open, held or barred, so it counts once.
    pub(crate) fn listed_matches(&self) -> usize {
        self.parents.len() + self.results.len() - self.gone.len()
    }

    /// The group of a result or, if it is not barred, of a parent token.
    pub(crate) fn group_of(&self, token: TokenId) -> Option<(NccGroupId, &NccGroup)> {
        let parent = || self.parents.get(&token)?.group;
        let id = self.results.get(&token).copied().or_else(parent)?;
        Some((id, self.groups.get(id)?))
    }

    /// Whether a parent token is barred.
    pub(crate) fn is_barred(&self, parent: TokenId) -> bool {
        let parent = self.parents.get(&parent);
        parent.is_some_and(|parent| parent.group.is_none())
    }

    /// Give the groups their keys again, which a snapshot does not store. `key` finds the
    /// one of a token, and `same` compares two of them.
    pub(crate) fn restore_keys<E: From<&'static str>>(
        &mut self,
        mut key: impl FnMut(TokenId) -> Result<NccGroupKey, E>,
        mut same: impl FnMut(&NccGroupKey, &NccGroupKey) -> Result<bool, E>,
    ) -> Result<(), E> {
        self.keys.clear();
        let ids: Vec<_> = self.groups.keys().collect();
        for id in ids {
            let group = &self.groups[id];
            let member = group.results.iter().chain(&group.open).next();
            let key = key(*member.ok_or("empty group of an NCC node")?)?;
            let known = self.keys.entry(key.hash).or_default();
            for other in &*known {
                if same(&self.groups[*other].key, &key)? {
                    return Err("two groups of an NCC node agree".into());
                }
            }
            known.push(id);
            self.groups[id].key = key;
        }
        Ok(())
    }
}

/// Snapshots have each group once, as its results and its open parent tokens. Everything
/// else about the groups follows from that and from the tokens.
#[cfg(feature = "serde")]
mod stored {
    use super::{
        Deserialize, HashMap, HeldTokens, NccGroup, NccMemory, NccMemoryId, NccParent, OrderedSet,
        Serialize, SlotMap, TokenId,
    };

    #[derive(Serialize, Deserialize)]
    struct Stored<P, G, H> {
        id: NccMemoryId,
        /// Parent tokens with their ranks and the tokens that pass them on.
        parents: P,
        groups: G,
        held: H,
        next_rank: u64,
    }

    impl Serialize for NccMemory {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let parents = self.parents.iter();
            let parents = parents.map(|(id, parent)| (id, parent.rank, parent.passed));
            let groups = self.groups.values();
            Stored {
                id: self.id,
                parents: parents.collect::<Vec<_>>(),
                groups: groups.map(|it| (&it.results, &it.open)).collect::<Vec<_>>(),
                held: self.held.iter().collect::<Vec<_>>(),
                next_rank: self.next_rank,
            }
            .serialize(serializer)
        }
    }

    /// The groups are complete once `NccMemory::restore_keys` has given them their keys.
    /// Validation finds tokens that are in several places or in none.
    impl<'de> Deserialize<'de> for NccMemory {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            type Parents = Vec<(TokenId, u64, Option<TokenId>)>;
            type Groups = Vec<(OrderedSet<TokenId>, OrderedSet<TokenId>)>;
            type Held = Vec<(TokenId, HeldTokens)>;
            let stored = Stored::<Parents, Groups, Held>::deserialize(deserializer)?;
            let counts = (stored.parents.len(), stored.held.len());
            let mut parents: HashMap<_, _> = stored
                .parents
                .into_iter()
                .map(|(id, rank, passed)| {
                    let group = None;
                    (
                        id,
                        NccParent {
                            rank,
                            passed,
                            group,
                        },
                    )
                })
                .collect();
            let mut memory = Self {
                groups: SlotMap::with_key(),
                held: stored.held.into_iter().collect(),
                next_rank: stored.next_rank,
                ..Self::new(stored.id)
            };
            if counts != (parents.len(), memory.held.len()) {
                return Err(serde::de::Error::custom("duplicate entry in an NCC memory"));
            }
            for (results, open) in stored.groups {
                let group = NccGroup {
                    results,
                    open,
                    ..NccGroup::default()
                };
                let id = memory.groups.insert_with_key(|id| {
                    for parent in &group.open {
                        if let Some(parent) = parents.get_mut(parent) {
                            parent.group = Some(id);
                        }
                    }
                    group
                });
                let results = memory.groups[id].results.iter();
                memory.results.extend(results.map(|&result| (result, id)));
            }
            for (result, held) in &memory.held {
                for parent in held.iter() {
                    if let Some(parent) = parents.get_mut(&parent) {
                        parent.group = memory.results.get(result).copied();
                    }
                }
            }
            memory.parents = parents;
            Ok(memory)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Value;
    use proptest::prelude::*;
    use slotmap::SlotMap;

    fn tokens<const N: usize>() -> [TokenId; N] {
        let mut ids: SlotMap<TokenId, ()> = SlotMap::with_key();
        [(); N].map(|()| ids.insert(()))
    }

    fn key(value: i64) -> NccGroupKey {
        NccGroupKey::from_iter([Some(ValueRef::new(Value::Integer(value)))])
    }

    fn memory() -> NccMemory {
        NccMemory::new(NccMemoryId(0))
    }

    #[test]
    fn a_result_is_offered_to_the_open_tokens_of_its_group_newest_first() {
        let [old, other, new, first, second] = tokens();
        let mut memory = memory();
        assert!(memory.is_empty());
        for (parent, group) in [(old, 1), (other, 2), (new, 1)] {
            assert_eq!(memory.enter(key(group), parent), None);
        }
        assert_eq!(memory.add_result(key(1), first).as_slice(), [new, old]);
        memory.hold(new, first);
        assert_eq!(memory.add_result(key(1), second).as_slice(), [old]);
        assert!(memory.is_open(old) && !memory.is_open(new));
        assert!(memory.is_open(other));
        memory.debug_assert_consistency();
    }

    #[test]
    fn a_token_is_held_only_by_a_result() {
        let [parent, result] = tokens();
        let mut memory = memory();
        memory.enter(key(1), parent);
        memory.hold(parent, result);
        assert!(memory.is_open(parent));
        memory.add_result(key(1), result);
        memory.hold(parent, result);
        assert!(!memory.is_open(parent));
        memory.debug_assert_consistency();
    }

    /// The parent tokens that a removed result opens again.
    fn opened(memory: &mut NccMemory, result: TokenId) -> Vec<TokenId> {
        std::iter::from_fn(|| memory.release_next(result)).collect()
    }

    #[test]
    fn tokens_leave_the_oldest_result_last_held_first() {
        let [a, b, first, second, third] = tokens();
        let mut memory = memory();
        memory.add_result(key(1), first);
        for parent in [a, b] {
            assert_eq!(memory.enter(key(1), parent), Some(first));
            memory.hold(parent, first);
        }
        memory.add_result(key(1), second);
        memory.add_result(key(1), third);
        assert!(!memory.remove_result(third));

        assert!(memory.remove_result(first));
        assert!(memory.validate_consistency().is_err(), "not settled yet");
        assert_eq!(opened(&mut memory, first), []);
        memory.debug_assert_consistency();

        assert!(memory.remove_result(second));
        assert_eq!(memory.release_next(second), Some(a));
        assert!(memory.is_open(a) && !memory.is_open(b));
        memory.remove_parent(b);
        assert_eq!(opened(&mut memory, second), []);
        memory.debug_assert_consistency();
        memory.remove_parent(a);
        assert!(memory.is_empty());
    }

    /// What a removed result held can go before it is released, and a cascade can come
    /// upon the result once more.
    #[test]
    fn a_result_can_be_removed_twice_before_its_release() {
        let [a, first, second] = tokens();
        for parent_goes in [false, true] {
            let mut memory = memory();
            memory.add_result(key(1), first);
            memory.enter(key(1), a);
            memory.hold(a, first);
            assert!(memory.remove_result(first));
            if parent_goes {
                memory.remove_parent(a);
            }
            memory.add_result(key(1), second);
            assert!(memory.remove_result(first));
            assert_eq!(opened(&mut memory, first), []);
            memory.debug_assert_consistency();
            assert_eq!(memory.remove_result(second), !parent_goes);
            assert_eq!(opened(&mut memory, second).len(), usize::from(!parent_goes));
            memory.debug_assert_consistency();
        }
    }

    #[test]
    fn a_younger_result_can_hold_tokens_beside_an_older_one() {
        let [a, b, c, first, second, third] = tokens();
        let mut memory = memory();
        memory.enter(key(1), a);
        memory.enter(key(1), b);
        memory.add_result(key(1), first);
        assert_eq!(memory.add_result(key(1), second).as_slice(), [b, a]);
        memory.hold(a, second);
        memory.add_result(key(1), third);
        assert_eq!(memory.enter(key(1), c), Some(first));
        assert_eq!(memory.next_result(first), Some(second));
        memory.hold(c, first);
        memory.debug_assert_consistency();

        // Only the results after its own take over a token. Those that go in the
        // same operation do not count.
        assert!(memory.remove_result(second));
        assert!(!memory.remove_result(third));
        assert_eq!(memory.next_result(first), None);
        assert_eq!(opened(&mut memory, second), [a]);
        assert!(memory.is_open(a) && memory.is_open(b));
        assert!(!memory.is_open(c));
        memory.debug_assert_consistency();

        memory.add_result(key(1), third);
        memory.hold(a, third);
        for parent in [a, b, c] {
            memory.remove_parent(parent);
            memory.debug_assert_consistency();
        }
        assert!(memory.held.is_empty());
        for result in [first, third] {
            assert!(!memory.remove_result(result));
        }
        assert!(memory.is_empty());
    }

    #[test]
    fn a_result_takes_over_tokens_behind_those_that_it_holds() {
        // Whichever of the two sequences is shorter.
        for held in 0..4 {
            let released = 3 - held;
            let [first, second] = tokens();
            let parents: [_; 5] = tokens();
            let parents = &parents[2..];
            let mut memory = memory();
            memory.add_result(key(1), first);
            for &parent in &parents[..released] {
                memory.enter(key(1), parent);
                memory.hold(parent, first);
            }
            memory.add_result(key(1), second);
            assert_eq!(memory.remove_result(first), released > 0);
            // Another change of the network finds the next result first.
            for &parent in &parents[released..] {
                assert_eq!(memory.enter(key(1), parent), Some(second));
                memory.hold(parent, second);
            }
            assert_eq!(memory.release_next(first), None);
            memory.debug_assert_consistency();
            assert!(memory.remove_result(second));
            let expected: Vec<_> = parents[..released]
                .iter()
                .chain(parents[released..].iter().rev())
                .copied()
                .collect();
            assert_eq!(opened(&mut memory, second), expected);
        }
    }

    #[test]
    fn barred_tokens_take_no_part_until_they_are_removed() {
        let [barred, passing, passed, first] = tokens();
        let mut memory = memory();
        for parent in [barred, passing] {
            memory.enter(key(1), parent);
        }
        memory.set_passed(passing, passed);
        memory.bar(passing);
        assert!(memory.is_open(passing), "it passes already");
        memory.bar(barred);
        assert!(memory.has_entered(barred) && !memory.is_open(barred));
        assert_eq!(memory.add_result(key(1), first).as_slice(), [passing]);
        memory.hold(barred, first);
        assert!(!memory.remove_result(first));
        memory.debug_assert_consistency();
        memory.remove_parent(barred);
        memory.remove_parent(passing);
        assert!(memory.is_empty());
        memory.debug_assert_consistency();

        memory.enter(key(1), barred);
        memory.bar(barred);
        assert!(memory.groups.is_empty() && memory.is_barred(barred));
        memory.clear();
        assert!(memory.is_empty());
        memory.debug_assert_consistency();
    }

    #[test]
    fn passed_tokens_follow_their_parent() {
        let [parent, passed] = tokens();
        let mut memory = memory();
        memory.set_passed(parent, passed);
        assert_eq!(memory.passed(parent), None);
        memory.enter(key(1), parent);
        assert!(memory.has_entered(parent));
        memory.set_passed(parent, passed);
        assert_eq!(memory.passed(parent), Some(passed));
        assert_eq!(memory.take_passed(parent), Some(passed));
        assert_eq!(memory.take_passed(parent), None);
        memory.clear();
        assert!(memory.is_empty() && !memory.has_entered(parent));
    }

    #[test]
    fn multifields_group_by_content() {
        let value = |numbers: &[i64]| {
            let fields = numbers.iter().map(|&it| Value::Integer(it));
            let value = ValueRef::new(Value::Multifield(Box::new(fields.collect())));
            NccGroupKey::from_iter([Some(value)])
        };
        assert_eq!(value(&[1, 2]), value(&[1, 2]));
        assert_ne!(value(&[1, 2]), value(&[2, 1]));
        assert_ne!(value(&[1]), key(1));
        assert_ne!(key(1), NccGroupKey::from_iter([None]));
        assert_ne!(key(1), NccGroupKey::default());

        let [parent, other, result] = tokens();
        let mut memory = memory();
        memory.enter(value(&[1, 2]), parent);
        memory.enter(value(&[2, 1]), other);
        assert_eq!(
            memory.add_result(value(&[1, 2]), result).as_slice(),
            [parent]
        );
    }

    /// Groups whose keys have the same hash are told apart all the same.
    #[test]
    fn groups_with_one_hash_stay_apart() {
        let [one, other, result] = tokens();
        let mut memory = memory();
        let colliding = NccGroupKey {
            hash: key(1).hash,
            ..key(2)
        };
        memory.enter(key(1), one);
        memory.enter(colliding.clone(), other);
        memory.debug_assert_consistency();
        assert_eq!(memory.groups.len(), 2);
        assert_eq!(memory.add_result(colliding, result).as_slice(), [other]);
        memory.remove_parent(one);
        memory.debug_assert_consistency();
        assert!(memory.is_open(other) && memory.has_result(result));
        memory.remove_result(result);
        memory.remove_parent(other);
        assert!(memory.is_empty() && memory.keys.is_empty());
    }

    fn only_group(memory: &mut NccMemory) -> &mut NccGroup {
        assert_eq!(memory.groups.len(), 1);
        memory.groups.values_mut().next().unwrap()
    }

    #[test]
    fn inconsistent_memories_are_rejected() {
        let [parent, result, unknown] = tokens();
        let corrupt = |change: &dyn Fn(&mut NccMemory)| {
            let mut memory = memory();
            memory.enter(key(1), parent);
            memory.add_result(key(1), result);
            memory.hold(parent, result);
            memory.debug_assert_consistency();
            change(&mut memory);
            memory.validate_consistency().unwrap_err()
        };
        corrupt(&|memory| memory.next_rank = 0);
        corrupt(&|memory| memory.next_rank = u64::MAX);
        corrupt(&|memory| {
            memory.groups.clear();
        });
        corrupt(&|memory| {
            memory.groups.insert(NccGroup::default());
        });
        corrupt(&|memory| {
            memory.add_result(key(2), result);
        });
        corrupt(&|memory| {
            memory.keys.clear();
        });
        corrupt(&|memory| {
            memory
                .keys
                .entry(0)
                .or_default()
                .push(NccGroupId::default());
        });
        corrupt(&|memory| {
            only_group(memory).key = key(2);
        });
        corrupt(&|memory| {
            only_group(memory).results.clear();
        });
        corrupt(&|memory| {
            only_group(memory).results.insert(unknown);
        });
        corrupt(&|memory| {
            only_group(memory).open.insert(parent);
        });
        corrupt(&|memory| {
            only_group(memory).open.insert(unknown);
        });
        corrupt(&|memory| {
            memory.held.insert(unknown, HeldTokens::default());
        });
        corrupt(&|memory| {
            memory.held.entry(result).or_default().push(unknown);
        });
        corrupt(&|memory| {
            memory.held.clear();
        });
        corrupt(&|memory| {
            memory.parents.get_mut(&parent).unwrap().group = None;
        });
        corrupt(&|memory| {
            memory.results.insert(unknown, NccGroupId::default());
        });
        corrupt(&|memory| {
            memory.enter(key(1), unknown);
            memory.bar(unknown);
            memory.set_passed(unknown, result);
        });
        corrupt(&|memory| {
            memory.remove_result(result);
        });
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Enter(i64),
        /// The bits say which offers of the result succeed.
        Result(i64, u8),
        RemoveResults(usize, usize),
        RemoveParent(usize),
        Bar(usize),
    }

    /// What CLIPS keeps: a list of the parent tokens that each result blocks, with
    /// the one linked last in front.
    #[derive(Default)]
    struct Model {
        /// All that are not barred, with their groups, in order of arrival.
        parents: Vec<(TokenId, i64)>,
        /// Oldest first.
        results: Vec<(TokenId, i64, Vec<TokenId>)>,
        barred: Vec<(TokenId, i64)>,
    }

    impl Model {
        fn is_held(&self, parent: TokenId) -> bool {
            self.results.iter().any(|it| it.2.contains(&parent))
        }
    }

    proptest! {
        /// Every parent token is on the list of the same result as in CLIPS, and at
        /// the same place, whatever happens to the others.
        #[test]
        fn results_hold_the_tokens_that_they_block_in_clips(
            steps in proptest::collection::vec(
                prop_oneof![
                    4 => (0..3_i64).prop_map(Step::Enter),
                    4 => (0..3_i64, prop_oneof![Just(u8::MAX), any::<u8>()])
                        .prop_map(|(group, passes)| Step::Result(group, passes)),
                    4 => (0..8_usize, 1..4_usize)
                        .prop_map(|(at, count)| Step::RemoveResults(at, count)),
                    2 => (0..8_usize).prop_map(Step::RemoveParent),
                    1 => (0..8_usize).prop_map(Step::Bar),
                ],
                0..60,
            )
        ) {
            let mut ids: SlotMap<TokenId, ()> = SlotMap::with_key();
            let mut memory = memory();
            let mut model = Model::default();
            for step in steps {
                match step {
                    Step::Enter(group) => {
                        let parent = ids.insert(());
                        let mut results = model.results.iter_mut();
                        let oldest = results.find(|it| it.1 == group);
                        let offered = memory.enter(key(group), parent);
                        prop_assert_eq!(offered, oldest.as_ref().map(|it| it.0));
                        if let Some((result, _, held)) = oldest {
                            memory.hold(parent, *result);
                            held.insert(0, parent);
                        }
                        model.parents.push((parent, group));
                    }
                    Step::Result(group, passes) => {
                        let result = ids.insert(());
                        let open: Vec<_> = model
                            .parents
                            .iter()
                            .rev()
                            .filter(|it| it.1 == group && !model.is_held(it.0))
                            .map(|it| it.0)
                            .collect();
                        let offered = memory.add_result(key(group), result);
                        prop_assert_eq!(offered.as_slice(), open.as_slice());
                        let mut held = Vec::new();
                        for (index, parent) in open.into_iter().enumerate() {
                            if passes & 1 << (index % 8) != 0 {
                                memory.hold(parent, result);
                                held.insert(0, parent);
                            }
                        }
                        model.results.push((result, group, held));
                    }
                    Step::RemoveResults(at, count) => {
                        // A retraction withdraws all results before it settles them,
                        // and can remove a parent token in between.
                        let mut removed = Vec::new();
                        for _ in 0..count.min(model.results.len()) {
                            let at = at % model.results.len();
                            let (result, group, held) = model.results.remove(at);
                            let holds = memory.remove_result(result);
                            prop_assert_eq!(holds, !held.is_empty());
                            // Where the younger ones start.
                            for earlier in &mut removed {
                                let (younger, ..): &mut (usize, _, _, _) = earlier;
                                *younger -= usize::from(*younger > at);
                            }
                            removed.push((at, result, group, held));
                        }
                        let listed = model.parents.len() + model.barred.len() + model.results.len();
                        prop_assert_eq!(memory.listed_matches(), listed);
                        for &(_, result, _, _) in &removed {
                            prop_assert!(!memory.has_result(result));
                        }
                        let gone = removed.iter().find_map(|it| it.3.get(at % 3).copied());
                        if let Some(gone) = gone {
                            let at = model.parents.iter().position(|it| it.0 == gone).unwrap();
                            model.parents.remove(at);
                            memory.remove_parent(gone);
                        }
                        for (younger, result, group, held) in removed {
                            let mut results = model.results[younger..].iter_mut();
                            let mut next = results.find(|it| it.1 == group);
                            for parent in held.into_iter().filter(|&it| Some(it) != gone) {
                                if let Some(next) = &mut next {
                                    next.2.insert(0, parent);
                                } else {
                                    let opened = memory.release_next(result);
                                    prop_assert_eq!(opened, Some(parent));
                                }
                            }
                            prop_assert_eq!(memory.release_next(result), None);
                        }
                    }
                    Step::RemoveParent(at) => {
                        let count = model.parents.len() + model.barred.len();
                        if count == 0 {
                            continue;
                        }
                        let at = at % count;
                        let (parent, _) = if at < model.parents.len() {
                            model.parents.remove(at)
                        } else {
                            model.barred.remove(at - model.parents.len())
                        };
                        for result in &mut model.results {
                            result.2.retain(|&held| held != parent);
                        }
                        memory.remove_parent(parent);
                    }
                    Step::Bar(at) => {
                        if model.parents.is_empty() {
                            continue;
                        }
                        let at = at % model.parents.len();
                        let (parent, _) = model.parents[at];
                        memory.bar(parent);
                        if !model.is_held(parent) {
                            model.barred.push(model.parents.remove(at));
                        }
                    }
                }
                prop_assert_eq!(memory.validate_consistency(), Ok(()));
                let parents = model.parents.len() + model.barred.len();
                prop_assert_eq!(memory.parents.len(), parents);
                prop_assert_eq!(memory.listed_matches(), parents + model.results.len());
                for &(parent, _) in &model.parents {
                    prop_assert_eq!(memory.is_open(parent), !model.is_held(parent));
                }
                for &(result, _, ref expected) in &model.results {
                    prop_assert!(memory.has_result(result));
                    let held = memory.held.get(&result).into_iter();
                    let held: Vec<_> = held.flat_map(|it| it.iter().rev()).collect();
                    prop_assert_eq!(&held, expected);
                }
                // The keys of all groups can be found again.
                let groups: HashMap<_, _> = model
                    .parents
                    .iter()
                    .copied()
                    .chain(model.results.iter().map(|it| (it.0, it.1)))
                    .collect();
                memory
                    .restore_keys::<&'static str>(
                        |token| Ok(key(groups[&token])),
                        |key, other| Ok(key == other),
                    )
                    .unwrap();
                prop_assert_eq!(memory.validate_consistency(), Ok(()));
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
