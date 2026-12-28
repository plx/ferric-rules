//! Unordered memberships of a fact or a parent token.

use std::collections::hash_map::Entry;
use std::hash::Hash;

use rustc_hash::{FxHashMap, FxHashSet};

use super::TokenId;

/// Most reverse sets have only one or two members. Box the uncommon table
/// to keep each entry small. Once promoted, keep it until the owner prunes
/// the empty entry, even if removals take it back below three members.
#[derive(Default)]
pub(crate) enum ReverseTokens {
    #[default]
    Empty,
    One(TokenId),
    Two([TokenId; 2]),
    Many(Box<FxHashSet<TokenId>>),
}

impl ReverseTokens {
    pub(super) fn insert(&mut self, id: TokenId) -> bool {
        *self = match *self {
            Self::Empty => Self::One(id),
            Self::One(first) if first != id => Self::Two([first, id]),
            Self::Two([a, b]) if a != id && b != id => {
                Self::Many(Box::new([a, b, id].into_iter().collect()))
            }
            Self::Many(ref mut set) => return set.insert(id),
            _ => return false,
        };
        true
    }

    /// Return whether the owner can now prune this entry.
    fn remove_and_check_empty(&mut self, id: TokenId) -> bool {
        *self = match *self {
            Self::Many(ref mut set) => {
                set.remove(&id);
                return set.is_empty();
            }
            Self::One(only) if only == id => Self::Empty,
            Self::Two([a, b]) if a == id => Self::One(b),
            Self::Two([a, b]) if b == id => Self::One(a),
            _ => return self.is_empty(),
        };
        matches!(self, Self::Empty)
    }

    pub(super) fn contains(&self, id: TokenId) -> bool {
        match self {
            Self::Empty => false,
            Self::One(only) => *only == id,
            Self::Two(pair) => pair.contains(&id),
            Self::Many(set) => set.contains(&id),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty) || matches!(self, Self::Many(set) if set.is_empty())
    }
}

/// Removing a singleton also removes its map entry in the same lookup.
pub(super) fn unlink<K: Eq + Hash>(index: &mut FxHashMap<K, ReverseTokens>, key: K, id: TokenId) {
    if let Entry::Occupied(mut entry) = index.entry(key) {
        if entry.get_mut().remove_and_check_empty(id) {
            entry.remove();
        }
    }
}

pub(crate) enum Iter<'a> {
    Inline(std::slice::Iter<'a, TokenId>),
    Hashed(std::collections::hash_set::Iter<'a, TokenId>),
}

impl<'a> Iterator for Iter<'a> {
    type Item = &'a TokenId;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Inline(ids) => ids.next(),
            Self::Hashed(ids) => ids.next(),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Inline(ids) => ids.size_hint(),
            Self::Hashed(ids) => ids.size_hint(),
        }
    }
}

impl<'a> IntoIterator for &'a ReverseTokens {
    type Item = &'a TokenId;
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        match self {
            ReverseTokens::Empty => Iter::Inline([].iter()),
            ReverseTokens::One(id) => Iter::Inline(std::slice::from_ref(id).iter()),
            ReverseTokens::Two(ids) => Iter::Inline(ids.iter()),
            ReverseTokens::Many(set) => Iter::Hashed(set.iter()),
        }
    }
}

// Keep the same sequence of IDs on the wire as an FxHashSet. Neither the
// inline capacity nor the history of promotions belongs in a snapshot.
#[cfg(feature = "serde")]
impl serde::Serialize for ReverseTokens {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ReverseTokens {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut set = Self::default();
        for id in Vec::<TokenId>::deserialize(deserializer)? {
            if !set.insert(id) {
                return Err(serde::de::Error::custom(
                    "duplicate persisted map/set entry",
                ));
            }
        }
        Ok(set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use slotmap::SlotMap;

    proptest! {
        #[test]
        fn matches_a_set(ops in prop::collection::vec((any::<bool>(), 0..8usize), 1..128)) {
            let mut pool = SlotMap::<TokenId, ()>::with_key();
            let ids: Vec<_> = (0..8).map(|_| pool.insert(())).collect();
            let mut actual = ReverseTokens::default();
            let mut expected = FxHashSet::default();
            for (insert, index) in ops {
                let id = ids[index];
                if insert {
                    prop_assert_eq!(actual.insert(id), expected.insert(id));
                } else {
                    expected.remove(&id);
                    prop_assert_eq!(actual.remove_and_check_empty(id), expected.is_empty());
                }
                prop_assert_eq!(actual.is_empty(), expected.is_empty());
                prop_assert_eq!(actual.contains(id), expected.contains(&id));
                let iter = (&actual).into_iter();
                prop_assert_eq!(iter.size_hint(), (expected.len(), Some(expected.len())));
                prop_assert_eq!(&iter.copied().collect::<FxHashSet<_>>(), &expected);
            }
        }
    }
}
