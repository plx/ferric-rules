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
//! group. Whatever the first result of a group says about one of its parent tokens
//! it says about all.
//!
//! ## Held and open tokens
//!
//! A parent token is either open or held by the oldest result of its group. A new
//! result is offered to the open tokens, the newest first. When the result that
//! holds tokens goes away, they are released in the opposite order: each is held
//! by the next result, or it is open again if none is left.
//!
//! ## NCC partner
//!
//! The NCC partner node sits at the bottom of the subnetwork. When a token
//! reaches the partner, it is a new result of the NCC node.

use rustc_hash::FxHashMap as HashMap;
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

/// Results and parent tokens that agree on what the conjunction reads.
#[derive(Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct NccGroup {
    /// Oldest first.
    pub(crate) results: OrderedSet<TokenId>,
    /// The parent tokens that the oldest result holds, the first held first.
    pub(crate) held: OrderedSet<TokenId>,
    /// The other parent tokens, in no order that matters.
    pub(crate) open: OrderedSet<TokenId>,
}

impl NccGroup {
    fn is_empty(&self) -> bool {
        self.results.is_empty() && self.held.is_empty() && self.open.is_empty()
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
            next_rank: 0,
        }
    }

    /// Add a parent token, which is open at first. Returns how many results its
    /// group has.
    pub fn enter(&mut self, key: NccGroupKey, parent: TokenId) -> usize {
        let rank = self.next_rank;
        self.next_rank += 1;
        let passed = None;
        self.parents.insert(parent, NccParent { rank, passed });
        let group = self.groups.entry(key).or_default();
        group.open.insert(parent);
        group.results.len()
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

    /// Let the oldest result of its group hold an open parent token.
    pub fn hold(&mut self, key: &NccGroupKey, parent: TokenId) {
        if let Some(group) = self.groups.get_mut(key) {
            if !group.results.is_empty() && group.open.remove(&parent) {
                group.held.insert(parent);
            }
        }
    }

    /// Remove a result. If it holds parent tokens, they are returned in the order
    /// in which to [release](Self::release) them. Until then they are neither
    /// held nor open.
    pub fn remove_result(&mut self, key: &NccGroupKey, result: TokenId) -> SmallVec<[TokenId; 4]> {
        let Some(group) = self.groups.get_mut(key) else {
            return SmallVec::new();
        };
        let holds = group.results.iter().next() == Some(&result);
        group.results.remove(&result);
        let mut released = SmallVec::new();
        if holds {
            released.extend(group.held.iter().rev().copied());
            group.held.clear();
        }
        if group.is_empty() {
            self.groups.remove(key);
        }
        released
    }

    /// Settle a parent token that a removed result held. Returns whether another
    /// result holds it now; otherwise it is open.
    pub fn release(&mut self, key: NccGroupKey, parent: TokenId) -> bool {
        let group = self.groups.entry(key).or_default();
        let held = !group.results.is_empty();
        if held {
            group.held.insert(parent);
        } else {
            group.open.insert(parent);
        }
        held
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
        if let Some(group) = self.groups.get_mut(key) {
            group.held.remove(&parent);
            group.open.remove(&parent);
            if group.is_empty() {
                self.groups.remove(key);
            }
        }
    }

    /// Clear all state from this NCC memory.
    pub fn clear(&mut self) {
        self.parents.clear();
        self.groups.clear();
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
        let mut ranks = rustc_hash::FxHashSet::default();
        for parent in self.parents.values() {
            crate::snapshot::require!(
                parent.rank < self.next_rank && ranks.insert(parent.rank),
                "NccMemory {id:?}: invalid rank of a parent token"
            );
        }
        let mut results = rustc_hash::FxHashSet::default();
        let mut placed = rustc_hash::FxHashSet::default();
        for group in self.groups.values() {
            crate::snapshot::require!(!group.is_empty(), "NccMemory {id:?}: empty group");
            crate::snapshot::require!(
                group.results.iter().all(|result| results.insert(*result)),
                "NccMemory {id:?}: result in several groups"
            );
            crate::snapshot::require!(
                group.held.is_empty() || !group.results.is_empty(),
                "NccMemory {id:?}: parent token held without a result"
            );
            for parent in group.held.iter().chain(&group.open) {
                crate::snapshot::require!(
                    self.parents.contains_key(parent) && placed.insert(*parent),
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

    /// Whether the memory holds a result.
    pub(crate) fn has_result(&self, key: &NccGroupKey, result: TokenId) -> bool {
        self.groups
            .get(key)
            .is_some_and(|group| group.results.contains(&result))
    }

    /// The number of parent tokens and results that the memory holds.
    pub(crate) fn listed_matches(&self) -> usize {
        let results = self.groups.values().map(|group| group.results.len());
        self.parents.len() + results.sum::<usize>()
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
            assert_eq!(memory.enter(key(group), parent), 0);
        }
        assert_eq!(memory.add_result(key(1), first).as_slice(), [new, old]);
        memory.hold(&key(1), new);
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
        memory.hold(&key(1), parent);
        assert!(memory.is_open(&key(1), parent));
        memory.add_result(key(1), result);
        memory.hold(&key(1), parent);
        assert!(!memory.is_open(&key(1), parent));
        memory.debug_assert_consistency();
    }

    #[test]
    fn tokens_leave_the_oldest_result_last_held_first() {
        let [a, b, first, second, third] = tokens();
        let mut memory = memory();
        memory.add_result(key(1), first);
        for parent in [a, b] {
            assert_eq!(memory.enter(key(1), parent), 1);
            memory.hold(&key(1), parent);
        }
        memory.add_result(key(1), second);
        memory.add_result(key(1), third);
        assert!(memory.remove_result(&key(1), third).is_empty());

        assert_eq!(memory.remove_result(&key(1), first).as_slice(), [b, a]);
        assert!(memory.release(key(1), b));
        assert!(memory.release(key(1), a));
        memory.debug_assert_consistency();

        assert_eq!(memory.remove_result(&key(1), second).as_slice(), [a, b]);
        assert!(!memory.release(key(1), a));
        assert!(memory.is_open(&key(1), a));
        memory.remove_parent(&key(1), b);
        memory.debug_assert_consistency();
        memory.remove_parent(&key(1), a);
        assert!(memory.is_empty());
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
            memory.hold(&key(1), parent);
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
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Enter(i64),
        Result(i64),
        RemoveResult(usize),
        RemoveParent(usize),
    }

    /// What each token is, in order of arrival: its group and the result that
    /// holds it, or `None` for a result itself.
    struct Model {
        parents: Vec<(TokenId, i64, Option<TokenId>)>,
        results: Vec<(TokenId, i64)>,
    }

    proptest! {
        /// Every parent token is held by the oldest result of its group exactly
        /// as long as there is one, whatever happens to the others.
        #[test]
        fn the_oldest_result_holds_all_tokens_of_its_group(
            steps in proptest::collection::vec(
                prop_oneof![
                    (0..3_i64).prop_map(Step::Enter),
                    (0..3_i64).prop_map(Step::Result),
                    (0..8_usize).prop_map(Step::RemoveResult),
                    (0..8_usize).prop_map(Step::RemoveParent),
                ],
                0..60,
            )
        ) {
            let mut ids: SlotMap<TokenId, ()> = SlotMap::with_key();
            let mut memory = memory();
            let mut model = Model { parents: Vec::new(), results: Vec::new() };
            for step in steps {
                match step {
                    Step::Enter(group) => {
                        let parent = ids.insert(());
                        let holder = model.results.iter().find(|it| it.1 == group);
                        if memory.enter(key(group), parent) > 0 {
                            memory.hold(&key(group), parent);
                        }
                        model.parents.push((parent, group, holder.map(|it| it.0)));
                    }
                    Step::Result(group) => {
                        let result = ids.insert(());
                        let open: Vec<_> = model
                            .parents
                            .iter_mut()
                            .rev()
                            .filter(|it| it.1 == group && it.2.is_none())
                            .map(|it| {
                                it.2 = Some(result);
                                it.0
                            })
                            .collect();
                        let offered = memory.add_result(key(group), result);
                        prop_assert_eq!(offered.as_slice(), open.as_slice());
                        for parent in open {
                            memory.hold(&key(group), parent);
                        }
                        model.results.push((result, group));
                    }
                    Step::RemoveResult(index) => {
                        if model.results.is_empty() {
                            continue;
                        }
                        let (result, group) = model.results.remove(index % model.results.len());
                        let next = model.results.iter().find(|it| it.1 == group);
                        for parent in memory.remove_result(&key(group), result) {
                            let held = memory.release(key(group), parent);
                            prop_assert_eq!(held, next.is_some());
                        }
                        for parent in &mut model.parents {
                            if parent.2 == Some(result) {
                                parent.2 = next.map(|it| it.0);
                            }
                        }
                    }
                    Step::RemoveParent(index) => {
                        if model.parents.is_empty() {
                            continue;
                        }
                        let (parent, group, _) = model.parents.remove(index % model.parents.len());
                        memory.remove_parent(&key(group), parent);
                    }
                }
                prop_assert!(memory.validate_consistency().is_ok());
                prop_assert_eq!(memory.parents.len(), model.parents.len());
                let listed = model.parents.len() + model.results.len();
                prop_assert_eq!(memory.listed_matches(), listed);
                for &(result, group) in &model.results {
                    prop_assert!(memory.has_result(&key(group), result));
                    prop_assert!(!memory.has_result(&key(group + 1), result));
                }
                for &(parent, group, holder) in &model.parents {
                    prop_assert_eq!(memory.is_open(&key(group), parent), holder.is_none());
                    let group = &memory.groups[&key(group)];
                    prop_assert_eq!(holder, holder.and(group.results.iter().next().copied()));
                }
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
