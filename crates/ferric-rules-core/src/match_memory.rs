//! Match memory: which match decides about which partial match at a negated or
//! existential pattern.
//!
//! A partial match is blocked by a match of the pattern, or supported by it. As in
//! CLIPS, one match decides (`marker` in `match.h`), the first one that is found, and
//! the others are neither recorded nor compared. When its fact is retracted, the node
//! looks for the next one behind it ([`crate::rete`]'s search).
//!
//! ## Lists
//!
//! The partial matches that a fact decides about are in a list, in the order in which
//! it was found to decide. When the fact goes, they are settled the last one first,
//! which is what CLIPS does with the block list of a match. A fact can be on the right
//! of several nodes, whose lists CLIPS keeps as one. The order of a [`Decision`] counts
//! for all memories of a network, so it says how these lists interleave.
//!
//! The lists follow from the decisions. Snapshots leave them out.

use rustc_hash::FxHashMap as HashMap;

use crate::fact::FactId;
use crate::ordered_set::OrderedSet;
use crate::token::TokenId;

/// Unique identifier for a match memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MatchMemoryId(pub u32);

/// The match that decides about a partial match.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Decision {
    pub fact: FactId,
    /// Which match of the fact it is, if the pattern can match a fact in several ways.
    pub split: Option<Box<[usize]>>,
    /// Greater for one that was found later, at whatever node.
    pub order: u64,
}

/// The decisions at one negated or existential pattern.
///
/// What a decision means for the token that passes a partial match on is up to the
/// node.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(from = "Stored"))]
pub struct MatchMemory {
    pub id: MatchMemoryId,
    /// The decided partial matches.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) decided: HashMap<TokenId, Decision>,
    /// The partial matches of each fact in `decided`, the first decided first.
    #[cfg_attr(feature = "serde", serde(skip))]
    lists: HashMap<FactId, OrderedSet<TokenId>>,
    /// The partial matches that go on, with the token that passes each on.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) passed: HashMap<TokenId, TokenId>,
    /// See [`Self::bar`].
    pub(crate) barred: Option<TokenId>,
}

/// What a snapshot has of a [`MatchMemory`].
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
struct Stored {
    id: MatchMemoryId,
    #[serde(with = "crate::serde_helpers::fx_hash_map")]
    decided: HashMap<TokenId, Decision>,
    #[serde(with = "crate::serde_helpers::fx_hash_map")]
    passed: HashMap<TokenId, TokenId>,
    barred: Option<TokenId>,
}

#[cfg(feature = "serde")]
impl From<Stored> for MatchMemory {
    fn from(stored: Stored) -> Self {
        let mut memory = Self {
            id: stored.id,
            decided: stored.decided,
            lists: HashMap::default(),
            passed: stored.passed,
            barred: stored.barred,
        };
        memory.lists = memory.derive_lists();
        memory
    }
}

impl MatchMemory {
    /// Create a new, empty match memory.
    #[must_use]
    pub fn new(id: MatchMemoryId) -> Self {
        Self {
            id,
            decided: HashMap::default(),
            lists: HashMap::default(),
            passed: HashMap::default(),
            barred: None,
        }
    }

    /// Take a partial match out until the memory is cleared, as CLIPS does with the only
    /// one before a negated condition that starts a rule if a reset finds that the test
    /// CEs after the condition fail. Returns whether a match decided about it.
    pub(crate) fn bar(&mut self, parent: TokenId) -> bool {
        let decided = self.remove_parent(parent);
        self.barred = Some(parent);
        decided
    }

    /// Whether a partial match was [barred](Self::bar).
    pub(crate) fn is_barred(&self, parent: TokenId) -> bool {
        self.barred == Some(parent)
    }

    /// Whether a match decides about a partial match.
    #[must_use]
    pub fn is_decided(&self, parent: TokenId) -> bool {
        self.decided.contains_key(&parent)
    }

    /// The match that decides about a partial match.
    #[must_use]
    pub fn decision(&self, parent: TokenId) -> Option<&Decision> {
        self.decided.get(&parent)
    }

    /// Let a match decide about a partial match, in place of the one before if there
    /// is one.
    pub fn decide(&mut self, parent: TokenId, decision: Decision) {
        let fact = decision.fact;
        self.release(parent);
        self.lists.entry(fact).or_default().insert(parent);
        self.decided.insert(parent, decision);
    }

    /// Let no match decide about a partial match any more. Returns whether one did.
    pub fn release(&mut self, parent: TokenId) -> bool {
        let Some(decision) = self.decided.remove(&parent) else {
            return false;
        };
        if let Some(list) = self.lists.get_mut(&decision.fact) {
            list.remove(&parent);
            if list.is_empty() {
                self.lists.remove(&decision.fact);
            }
        }
        true
    }

    /// The partial matches that a fact decides about, the last decided first.
    pub fn decided_by(&self, fact: FactId) -> impl Iterator<Item = (TokenId, &Decision)> + '_ {
        let list = self.lists.get(&fact).into_iter();
        list.flat_map(|list| list.iter().rev())
            .filter_map(|parent| Some((*parent, self.decided.get(parent)?)))
    }

    /// How many partial matches a match decides about.
    #[must_use]
    pub fn decisions(&self) -> usize {
        self.decided.len()
    }

    /// Record the token that passes a partial match on.
    pub fn set_passed(&mut self, parent: TokenId, passed: TokenId) {
        self.passed.insert(parent, passed);
    }

    /// The token that passes a partial match on.
    #[must_use]
    pub fn passed(&self, parent: TokenId) -> Option<TokenId> {
        self.passed.get(&parent).copied()
    }

    /// Forget the token that passes a partial match on, and return it.
    pub fn take_passed(&mut self, parent: TokenId) -> Option<TokenId> {
        self.passed.remove(&parent)
    }

    /// Forget a partial match that is gone. Returns whether a match decided about it.
    pub fn remove_parent(&mut self, parent: TokenId) -> bool {
        self.passed.remove(&parent);
        self.barred = self.barred.filter(|&barred| barred != parent);
        self.release(parent)
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        self.decided.clear();
        self.lists.clear();
        self.passed.clear();
        self.barred = None;
    }

    /// Whether the memory has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.decided.is_empty() && self.passed.is_empty() && self.barred.is_none()
    }

    pub(crate) fn orders(&self) -> impl Iterator<Item = u64> + '_ {
        self.decided.values().map(|decision| decision.order)
    }

    pub(crate) fn orders_mut(&mut self) -> impl Iterator<Item = &mut u64> {
        self.decided
            .values_mut()
            .map(|decision| &mut decision.order)
    }

    /// The lists that the decisions make up.
    #[cfg(feature = "serde")]
    fn derive_lists(&self) -> HashMap<FactId, OrderedSet<TokenId>> {
        let mut decided: Vec<_> = self
            .decided
            .iter()
            .map(|(&parent, decision)| (decision.order, decision.fact, parent))
            .collect();
        decided.sort_unstable_by_key(|(order, _, _)| *order);
        let mut lists = HashMap::<_, OrderedSet<_>>::default();
        for (_, fact, parent) in decided {
            lists.entry(fact).or_default().insert(parent);
        }
        lists
    }

    /// Verify internal consistency of the match memory.
    pub fn debug_assert_consistency(&self) {
        self.validate_consistency()
            .expect("inconsistent engine state");
    }

    /// Validate internal indexes without panicking.
    #[doc(hidden)]
    pub fn validate_consistency(&self) -> Result<(), String> {
        let mut listed = 0;
        for (&fact, list) in &self.lists {
            let mut previous = None;
            for parent in list {
                let decision = self.decided.get(parent).filter(|it| it.fact == fact);
                let order = decision.map(|it| it.order);
                crate::snapshot::require!(
                    order > previous,
                    "MatchMemory {:?}: {parent:?} is out of place in the list of {fact:?}",
                    self.id
                );
                previous = order;
                listed += 1;
            }
            crate::snapshot::require!(
                previous.is_some(),
                "MatchMemory {:?}: empty list of {fact:?}",
                self.id
            );
        }
        crate::snapshot::require!(
            listed == self.decided.len(),
            "MatchMemory {:?}: a decision is in no list",
            self.id
        );
        crate::snapshot::require!(
            self.barred.map_or(true, |parent| {
                !self.is_decided(parent) && !self.passed.contains_key(&parent)
            }),
            "MatchMemory {:?}: barred partial match is in use",
            self.id
        );
        Ok(())
    }
}

#[cfg(kani)]
mod kani_proofs;

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use slotmap::KeyData;

    use super::*;

    fn token(number: u64) -> TokenId {
        KeyData::from_ffi(number + 1).into()
    }

    fn fact(number: u64) -> FactId {
        KeyData::from_ffi(number + 1).into()
    }

    fn decision(number: u64, order: u64) -> Decision {
        Decision {
            fact: fact(number),
            split: None,
            order,
        }
    }

    fn decided_by(memory: &MatchMemory, number: u64) -> Vec<TokenId> {
        memory
            .decided_by(fact(number))
            .map(|(parent, _)| parent)
            .collect()
    }

    #[test]
    fn a_new_decision_replaces_the_old_one_and_comes_first() {
        let mut memory = MatchMemory::new(MatchMemoryId(0));
        for (parent, number) in [(0, 0), (1, 0), (2, 0), (3, 1)] {
            memory.decide(token(parent), decision(number, parent));
        }
        assert_eq!(decided_by(&memory, 0), [2, 1, 0].map(token));
        // The oldest of them moves on.
        memory.decide(token(0), decision(1, 4));
        assert_eq!(decided_by(&memory, 0), [2, 1].map(token));
        assert_eq!(decided_by(&memory, 1), [0, 3].map(token));
        assert_eq!(memory.decisions(), 4);
        assert_eq!(memory.decision(token(0)), Some(&decision(1, 4)));
        memory.debug_assert_consistency();
    }

    #[test]
    fn a_released_partial_match_leaves_nothing_behind() {
        let mut memory = MatchMemory::new(MatchMemoryId(0));
        memory.decide(token(0), decision(0, 0));
        memory.set_passed(token(0), token(9));
        assert!(memory.release(token(0)));
        assert!(!memory.release(token(0)));
        assert!(!memory.is_decided(token(0)));
        assert_eq!(memory.passed(token(0)), Some(token(9)));
        assert_eq!(memory.take_passed(token(0)), Some(token(9)));
        assert!(memory.is_empty() && memory.lists.is_empty());

        memory.decide(token(1), decision(0, 1));
        memory.set_passed(token(1), token(8));
        memory.set_passed(token(2), token(7));
        assert!(memory.remove_parent(token(1)));
        assert!(!memory.remove_parent(token(2)));
        assert!(memory.is_empty() && memory.lists.is_empty());
        memory.debug_assert_consistency();
    }

    #[test]
    fn a_barred_partial_match_takes_no_part_until_it_is_removed() {
        let mut memory = MatchMemory::new(MatchMemoryId(0));
        memory.decide(token(0), decision(0, 0));
        assert!(memory.bar(token(0)));
        assert!(memory.is_barred(token(0)) && !memory.is_decided(token(0)));
        assert!(memory.lists.is_empty() && !memory.is_empty());
        memory.debug_assert_consistency();
        memory.set_passed(token(0), token(9));
        assert!(memory.validate_consistency().is_err());
        assert!(!memory.remove_parent(token(1)));
        assert!(memory.is_barred(token(0)));
        assert!(!memory.remove_parent(token(0)));
        assert!(memory.is_empty());
        assert!(!memory.bar(token(1)));
        memory.clear();
        assert!(memory.is_empty());
    }

    #[test]
    fn lists_that_do_not_follow_from_the_decisions_are_refused() {
        let filled = || {
            let mut memory = MatchMemory::new(MatchMemoryId(0));
            for parent in 0..3 {
                memory.decide(token(parent), decision(0, parent));
            }
            memory.validate_consistency().unwrap();
            memory
        };
        let mut swapped = filled();
        swapped.decided.get_mut(&token(0)).unwrap().order = 9;
        let mut foreign = filled();
        foreign.decided.get_mut(&token(1)).unwrap().fact = fact(5);
        let mut unlisted = filled();
        unlisted.decided.insert(token(7), decision(0, 7));
        let mut empty = filled();
        empty.lists.insert(fact(5), OrderedSet::default());
        let mut unknown = filled();
        unknown.decided.remove(&token(2));
        for memory in [swapped, foreign, unlisted, empty, unknown] {
            assert!(memory.validate_consistency().is_err());
        }
    }

    proptest! {
        /// The memory agrees with a plain list of the decisions, the oldest first.
        #[test]
        fn lists_hold_the_decisions_by_age(
            steps in prop::collection::vec((0..4_u8, 0..6_u64, 0..4_u64), 0..80),
        ) {
            let mut memory = MatchMemory::new(MatchMemoryId(0));
            let mut model: Vec<(u64, u64)> = Vec::new();
            for (order, (step, parent, number)) in (0..).zip(steps) {
                let known = model.iter().any(|(other, _)| *other == parent);
                model.retain(|(other, _)| *other != parent);
                match step {
                    0 | 1 => {
                        memory.decide(token(parent), decision(number, order));
                        model.push((parent, number));
                    }
                    2 => prop_assert_eq!(memory.release(token(parent)), known),
                    _ => prop_assert_eq!(memory.remove_parent(token(parent)), known),
                }
                prop_assert_eq!(memory.validate_consistency(), Ok(()));
                prop_assert_eq!(memory.decisions(), model.len());
                for number in 0..4 {
                    let expected = model.iter().rev().filter(|(_, other)| *other == number);
                    let expected: Vec<_> = expected.map(|(parent, _)| token(*parent)).collect();
                    prop_assert_eq!(decided_by(&memory, number), expected);
                }
                #[cfg(feature = "serde")]
                {
                    let derived = memory.derive_lists();
                    prop_assert_eq!(derived.len(), memory.lists.len());
                    for (fact, list) in &memory.lists {
                        prop_assert!(derived[fact].iter().eq(list.iter()));
                    }
                }
            }
        }
    }
}
