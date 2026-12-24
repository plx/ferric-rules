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
//! part in this any more.
//!
//! ## NCC partner
//!
//! The NCC partner node sits at the bottom of the subnetwork. When a token
//! reaches the partner, it is a new result of the NCC node.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use smallvec::SmallVec;

use crate::ordered_set::OrderedSet;
use crate::token::TokenId;
use crate::value::{AtomKey, Value};

/// Unique identifier for an NCC memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NccMemoryId(pub u32);

/// What the tokens of a group agree on: the value of each variable that the
/// conjunction reads from the partial match before it.
pub type NccGroupKey = SmallVec<[NccGroupValue; 1]>;

/// A value in an [`NccGroupKey`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum NccGroupValue {
    Atom(AtomKey),
    Multifield(Vec<NccGroupValue>),
    /// No value that a test could compare.
    Nothing,
}

impl From<&Value> for NccGroupValue {
    fn from(value: &Value) -> Self {
        match value {
            Value::Multifield(fields) => Self::Multifield(fields.iter().map(Self::from).collect()),
            value => AtomKey::from_value(value).map_or(Self::Nothing, Self::Atom),
        }
    }
}

/// A parent token that has reached the NCC node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct NccParent {
    /// Greater for a token that arrived later.
    pub(crate) rank: u64,
    /// The token that passes this one on, if there is one.
    pub(crate) passed: Option<TokenId>,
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
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct NccGroup {
    /// Oldest first.
    pub(crate) results: OrderedSet<TokenId>,
    /// The parent tokens that no result holds, in no order that matters.
    pub(crate) open: OrderedSet<TokenId>,
    /// Those of `results` that are gone, but have yet to release what they held.
    /// Empty between two operations on the network.
    #[cfg_attr(feature = "serde", serde(skip))]
    gone: SmallVec<[TokenId; 1]>,
}

impl NccGroup {
    fn is_empty(&self) -> bool {
        self.results.is_empty() && self.open.is_empty()
    }

    /// The oldest result, or the next one after another.
    fn next_result(&self, after: Option<TokenId>) -> Option<TokenId> {
        let mut next = match after {
            Some(result) => self.results.after(&result),
            None => self.results.iter().next().copied(),
        };
        while let Some(result) = next.filter(|result| self.gone.contains(result)) {
            next = self.results.after(&result);
        }
        next
    }
}

/// NCC memory: the parent tokens and subnetwork results of one NCC node.
///
/// It keeps track of who holds whom. What that means for the token that passes a
/// parent token on is up to the node.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NccMemory {
    pub id: NccMemoryId,
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) parents: HashMap<TokenId, NccParent>,
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) groups: HashMap<NccGroupKey, NccGroup>,
    /// The results that hold parent tokens.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) held: HashMap<TokenId, HeldTokens>,
    /// Parent tokens that will never pass. They are in no group.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_set"))]
    pub(crate) barred: HashSet<TokenId>,
    pub(crate) next_rank: u64,
}

impl NccMemory {
    /// Create a new, empty NCC memory.
    #[must_use]
    pub fn new(id: NccMemoryId) -> Self {
        Self {
            id,
            parents: HashMap::default(),
            groups: HashMap::default(),
            held: HashMap::default(),
            barred: HashSet::default(),
            next_rank: 0,
        }
    }

    /// Add a parent token, which is open at first. Returns the oldest result of
    /// its group.
    pub fn enter(&mut self, key: NccGroupKey, parent: TokenId) -> Option<TokenId> {
        let rank = self.next_rank;
        self.next_rank += 1;
        let passed = None;
        self.parents.insert(parent, NccParent { rank, passed });
        let group = self.groups.entry(key).or_default();
        group.open.insert(parent);
        group.next_result(None)
    }

    /// The next younger result of a group.
    #[must_use]
    pub fn next_result(&self, key: &NccGroupKey, result: TokenId) -> Option<TokenId> {
        self.groups.get(key)?.next_result(Some(result))
    }

    /// Whether a parent token has reached the node.
    #[must_use]
    pub fn has_entered(&self, parent: TokenId) -> bool {
        self.parents.contains_key(&parent)
    }

    /// Add a result. Returns the open parent tokens of its group, newest first.
    pub fn add_result(&mut self, key: NccGroupKey, result: TokenId) -> SmallVec<[TokenId; 4]> {
        let group = self.groups.entry(key).or_default();
        group.results.insert(result);
        let mut open: SmallVec<[TokenId; 4]> = group.open.iter().copied().collect();
        if open.len() > 1 {
            open.sort_unstable_by_key(|parent| std::cmp::Reverse(self.parents[parent].rank));
        }
        open
    }

    /// Whether a parent token is open.
    #[must_use]
    pub fn is_open(&self, key: &NccGroupKey, parent: TokenId) -> bool {
        self.groups
            .get(key)
            .is_some_and(|group| group.open.contains(&parent))
    }

    /// Let a result of its group hold an open parent token.
    pub fn hold(&mut self, key: &NccGroupKey, parent: TokenId, result: TokenId) {
        if let Some(group) = self.groups.get_mut(key) {
            if group.results.contains(&result) && group.open.remove(&parent) {
                self.held.entry(result).or_default().push(parent);
            }
        }
    }

    /// Take an open parent token that has not passed out of its group for good.
    pub fn bar(&mut self, key: &NccGroupKey, parent: TokenId) {
        if self.passed(parent).is_some() {
            return;
        }
        if let Some(group) = self.groups.get_mut(key) {
            if group.open.remove(&parent) {
                self.barred.insert(parent);
                if group.is_empty() {
                    self.groups.remove(key);
                }
            }
        }
    }

    /// Remove a result. Returns whether it held parent tokens. Until
    /// [`release_next`](Self::release_next) settles them, they are neither open nor
    /// held by a result that counts.
    pub fn remove_result(&mut self, key: &NccGroupKey, result: TokenId) -> bool {
        let Some(group) = self.groups.get_mut(key) else {
            return false;
        };
        let holds = self.held.contains_key(&result);
        if holds {
            group.gone.push(result);
        } else {
            group.results.remove(&result);
            if group.is_empty() {
                self.groups.remove(key);
            }
        }
        holds
    }

    /// Settle the parent tokens that a removed result held. The next younger result
    /// holds all of them now if there is one. Otherwise the one held last is open
    /// again and returned; the caller repeats this until none is left.
    pub fn release_next(&mut self, key: &NccGroupKey, result: TokenId) -> Option<TokenId> {
        let group = self.groups.get_mut(key)?;
        let gone = group.gone.iter().position(|it| *it == result)?;
        if let Some(next) = group.next_result(Some(result)) {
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
        group.gone.swap_remove(gone);
        group.results.remove(&result);
        if group.is_empty() {
            self.groups.remove(key);
        }
        None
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
    pub fn remove_parent(&mut self, key: &NccGroupKey, parent: TokenId) {
        if self.parents.remove(&parent).is_none() {
            return;
        }
        if self.barred.remove(&parent) {
            return;
        }
        let Some(group) = self.groups.get_mut(key) else {
            return;
        };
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
        if group.is_empty() {
            self.groups.remove(key);
        }
    }

    /// Clear all state from this NCC memory.
    pub fn clear(&mut self) {
        self.parents.clear();
        self.groups.clear();
        self.held.clear();
        self.barred.clear();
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
    pub fn validate_consistency(&self) -> Result<(), String> {
        let id = self.id;
        crate::snapshot::require!(
            self.next_rank <= crate::snapshot::MAX_TOKEN_COUNTER,
            "NccMemory {id:?}: ranks are out of range"
        );
        let mut ranks = HashSet::default();
        for parent in self.parents.values() {
            crate::snapshot::require!(
                parent.rank < self.next_rank && ranks.insert(parent.rank),
                "NccMemory {id:?}: invalid rank of a parent token"
            );
        }
        let mut results = HashSet::default();
        let mut placed = HashSet::default();
        for parent in &self.barred {
            let known = self.parents.get(parent);
            crate::snapshot::require!(
                known.is_some_and(|it| it.passed.is_none()) && placed.insert(*parent),
                "NccMemory {id:?}: barred parent token {parent:?} is unknown or passes"
            );
        }
        for group in self.groups.values() {
            crate::snapshot::require!(!group.is_empty(), "NccMemory {id:?}: empty group");
            crate::snapshot::require!(
                group.results.iter().all(|result| results.insert(*result)),
                "NccMemory {id:?}: result in several groups"
            );
            crate::snapshot::require!(
                group.gone.is_empty(),
                "NccMemory {id:?}: unfinished release of parent tokens"
            );
            for parent in &group.open {
                crate::snapshot::require!(
                    self.parents.contains_key(parent) && placed.insert(*parent),
                    "NccMemory {id:?}: parent token {parent:?} is unknown or in two places"
                );
            }
        }
        for (result, held) in &self.held {
            crate::snapshot::require!(
                results.contains(result) && !held.is_empty(),
                "NccMemory {id:?}: {result:?} is no result that holds parent tokens"
            );
            for parent in held.iter() {
                crate::snapshot::require!(
                    self.parents.contains_key(&parent) && placed.insert(parent),
                    "NccMemory {id:?}: parent token {parent:?} is unknown or in two places"
                );
            }
        }
        crate::snapshot::require!(
            placed.len() == self.parents.len(),
            "NccMemory {id:?}: parent token without a group"
        );
        Ok(())
    }

    /// Whether the memory has a result that is not about to go.
    pub(crate) fn has_result(&self, key: &NccGroupKey, result: TokenId) -> bool {
        self.groups
            .get(key)
            .is_some_and(|group| group.results.contains(&result) && !group.gone.contains(&result))
    }

    /// The number of parent tokens and results in the memory. A parent token has one
    /// place at a time, whether it is open, held or barred, so it counts once.
    pub(crate) fn listed_matches(&self) -> usize {
        let results = |group: &NccGroup| group.results.len() - group.gone.len();
        self.parents.len() + self.groups.values().map(results).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use slotmap::SlotMap;

    fn tokens<const N: usize>() -> [TokenId; N] {
        let mut ids: SlotMap<TokenId, ()> = SlotMap::with_key();
        [(); N].map(|()| ids.insert(()))
    }

    fn key(value: i64) -> NccGroupKey {
        NccGroupKey::from_iter([NccGroupValue::from(&Value::Integer(value))])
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
        memory.hold(&key(1), new, first);
        assert_eq!(memory.add_result(key(1), second).as_slice(), [old]);
        assert!(memory.is_open(&key(1), old) && !memory.is_open(&key(1), new));
        assert!(memory.is_open(&key(2), other));
        memory.debug_assert_consistency();
    }

    #[test]
    fn a_token_is_held_only_by_a_result() {
        let [parent, result] = tokens();
        let mut memory = memory();
        memory.enter(key(1), parent);
        memory.hold(&key(1), parent, result);
        assert!(memory.is_open(&key(1), parent));
        memory.add_result(key(1), result);
        memory.hold(&key(1), parent, result);
        assert!(!memory.is_open(&key(1), parent));
        memory.debug_assert_consistency();
    }

    /// The parent tokens that a removed result opens again.
    fn opened(memory: &mut NccMemory, key: &NccGroupKey, result: TokenId) -> Vec<TokenId> {
        std::iter::from_fn(|| memory.release_next(key, result)).collect()
    }

    #[test]
    fn tokens_leave_the_oldest_result_last_held_first() {
        let [a, b, first, second, third] = tokens();
        let mut memory = memory();
        memory.add_result(key(1), first);
        for parent in [a, b] {
            assert_eq!(memory.enter(key(1), parent), Some(first));
            memory.hold(&key(1), parent, first);
        }
        memory.add_result(key(1), second);
        memory.add_result(key(1), third);
        assert!(!memory.remove_result(&key(1), third));

        assert!(memory.remove_result(&key(1), first));
        assert!(memory.validate_consistency().is_err(), "not settled yet");
        assert_eq!(opened(&mut memory, &key(1), first), []);
        memory.debug_assert_consistency();

        assert!(memory.remove_result(&key(1), second));
        assert_eq!(memory.release_next(&key(1), second), Some(a));
        assert!(memory.is_open(&key(1), a) && !memory.is_open(&key(1), b));
        memory.remove_parent(&key(1), b);
        assert_eq!(opened(&mut memory, &key(1), second), []);
        memory.debug_assert_consistency();
        memory.remove_parent(&key(1), a);
        assert!(memory.is_empty());
    }

    #[test]
    fn a_younger_result_can_hold_tokens_beside_an_older_one() {
        let [a, b, c, first, second, third] = tokens();
        let mut memory = memory();
        memory.enter(key(1), a);
        memory.enter(key(1), b);
        memory.add_result(key(1), first);
        assert_eq!(memory.add_result(key(1), second).as_slice(), [b, a]);
        memory.hold(&key(1), a, second);
        memory.add_result(key(1), third);
        assert_eq!(memory.enter(key(1), c), Some(first));
        assert_eq!(memory.next_result(&key(1), first), Some(second));
        memory.hold(&key(1), c, first);
        memory.debug_assert_consistency();

        // Only the results after its own take over a token. Those that go in the
        // same operation do not count.
        assert!(memory.remove_result(&key(1), second));
        assert!(!memory.remove_result(&key(1), third));
        assert_eq!(memory.next_result(&key(1), first), None);
        assert_eq!(opened(&mut memory, &key(1), second), [a]);
        assert!(memory.is_open(&key(1), a) && memory.is_open(&key(1), b));
        assert!(!memory.is_open(&key(1), c));
        memory.debug_assert_consistency();

        memory.add_result(key(1), third);
        memory.hold(&key(1), a, third);
        for parent in [a, b, c] {
            memory.remove_parent(&key(1), parent);
            memory.debug_assert_consistency();
        }
        assert!(memory.held.is_empty());
        for result in [first, third] {
            assert!(!memory.remove_result(&key(1), result));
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
                memory.hold(&key(1), parent, first);
            }
            memory.add_result(key(1), second);
            assert_eq!(memory.remove_result(&key(1), first), released > 0);
            // Another change of the network finds the next result first.
            for &parent in &parents[released..] {
                assert_eq!(memory.enter(key(1), parent), Some(second));
                memory.hold(&key(1), parent, second);
            }
            assert_eq!(memory.release_next(&key(1), first), None);
            memory.debug_assert_consistency();
            assert!(memory.remove_result(&key(1), second));
            let expected: Vec<_> = parents[..released]
                .iter()
                .chain(parents[released..].iter().rev())
                .copied()
                .collect();
            assert_eq!(opened(&mut memory, &key(1), second), expected);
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
        memory.bar(&key(1), passing);
        assert!(memory.is_open(&key(1), passing), "it passes already");
        memory.bar(&key(1), barred);
        assert!(memory.has_entered(barred) && !memory.is_open(&key(1), barred));
        assert_eq!(memory.add_result(key(1), first).as_slice(), [passing]);
        memory.hold(&key(1), barred, first);
        assert!(!memory.remove_result(&key(1), first));
        memory.debug_assert_consistency();
        memory.remove_parent(&key(1), barred);
        memory.remove_parent(&key(1), passing);
        assert!(memory.is_empty());
        memory.debug_assert_consistency();

        memory.enter(key(1), barred);
        memory.bar(&key(1), barred);
        assert!(memory.groups.is_empty());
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
            NccGroupValue::from(&Value::Multifield(Box::new(fields.collect())))
        };
        assert_eq!(value(&[1, 2]), value(&[1, 2]));
        assert_ne!(value(&[1, 2]), value(&[2, 1]));
        assert_ne!(value(&[1]), NccGroupValue::from(&Value::Integer(1)));
        assert_eq!(NccGroupValue::from(&Value::Void), NccGroupValue::Nothing);
    }

    #[test]
    fn inconsistent_memories_are_rejected() {
        let [parent, result, unknown] = tokens();
        let corrupt = |change: &dyn Fn(&mut NccMemory)| {
            let mut memory = memory();
            memory.enter(key(1), parent);
            memory.add_result(key(1), result);
            memory.hold(&key(1), parent, result);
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
            memory.groups.insert(key(2), NccGroup::default());
        });
        corrupt(&|memory| {
            memory.add_result(key(2), result);
        });
        corrupt(&|memory| {
            memory.groups.get_mut(&key(1)).unwrap().results.clear();
        });
        corrupt(&|memory| {
            memory.groups.get_mut(&key(1)).unwrap().open.insert(parent);
        });
        corrupt(&|memory| {
            memory.groups.get_mut(&key(1)).unwrap().open.insert(unknown);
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
            memory.barred.insert(parent);
        });
        corrupt(&|memory| {
            memory.barred.insert(unknown);
        });
        corrupt(&|memory| {
            memory.enter(key(1), unknown);
            memory.bar(&key(1), unknown);
            memory.set_passed(unknown, result);
        });
        corrupt(&|memory| {
            memory.remove_result(&key(1), result);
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
                            memory.hold(&key(group), parent, *result);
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
                                memory.hold(&key(group), parent, result);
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
                            let holds = memory.remove_result(&key(group), result);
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
                        for &(_, result, group, _) in &removed {
                            prop_assert!(!memory.has_result(&key(group), result));
                        }
                        let gone = removed.iter().find_map(|it| it.3.get(at % 3).copied());
                        if let Some(gone) = gone {
                            let at = model.parents.iter().position(|it| it.0 == gone).unwrap();
                            let (_, group) = model.parents.remove(at);
                            memory.remove_parent(&key(group), gone);
                        }
                        for (younger, result, group, held) in removed {
                            let mut results = model.results[younger..].iter_mut();
                            let mut next = results.find(|it| it.1 == group);
                            for parent in held.into_iter().filter(|&it| Some(it) != gone) {
                                if let Some(next) = &mut next {
                                    next.2.insert(0, parent);
                                } else {
                                    let opened = memory.release_next(&key(group), result);
                                    prop_assert_eq!(opened, Some(parent));
                                }
                            }
                            prop_assert_eq!(memory.release_next(&key(group), result), None);
                        }
                    }
                    Step::RemoveParent(at) => {
                        let count = model.parents.len() + model.barred.len();
                        if count == 0 {
                            continue;
                        }
                        let at = at % count;
                        let (parent, group) = if at < model.parents.len() {
                            model.parents.remove(at)
                        } else {
                            model.barred.remove(at - model.parents.len())
                        };
                        for result in &mut model.results {
                            result.2.retain(|&held| held != parent);
                        }
                        memory.remove_parent(&key(group), parent);
                    }
                    Step::Bar(at) => {
                        if model.parents.is_empty() {
                            continue;
                        }
                        let at = at % model.parents.len();
                        let (parent, group) = model.parents[at];
                        memory.bar(&key(group), parent);
                        if !model.is_held(parent) {
                            model.barred.push(model.parents.remove(at));
                        }
                    }
                }
                prop_assert_eq!(memory.validate_consistency(), Ok(()));
                let parents = model.parents.len() + model.barred.len();
                prop_assert_eq!(memory.parents.len(), parents);
                prop_assert_eq!(memory.listed_matches(), parents + model.results.len());
                for &(parent, group) in &model.parents {
                    prop_assert_eq!(memory.is_open(&key(group), parent), !model.is_held(parent));
                }
                for &(result, group, ref expected) in &model.results {
                    prop_assert!(memory.has_result(&key(group), result));
                    prop_assert!(!memory.has_result(&key(group + 1), result));
                    let held = memory.held.get(&result).into_iter();
                    let held: Vec<_> = held.flat_map(|it| it.iter().rev()).collect();
                    prop_assert_eq!(&held, expected);
                }
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
