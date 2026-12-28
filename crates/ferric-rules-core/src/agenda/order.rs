//! Depth and breadth keep just the two ends of each salience level.
//! A slot's neighbors make unlinking an interior activation independent of
//! the number of activations and of the number of salience levels.

use super::{
    Activation, ActivationId, AgendaKey, BTreeMap, ConflictResolutionStrategy, Salience, SlotMap,
};
use slotmap::SecondaryMap;

pub(super) enum Order {
    Buckets(Buckets),
    Keys(BTreeMap<AgendaKey, ActivationId>),
}

impl Order {
    pub(super) fn new(strategy: ConflictResolutionStrategy) -> Self {
        match strategy {
            ConflictResolutionStrategy::Depth | ConflictResolutionStrategy::Breadth => {
                Self::Buckets(Buckets::default())
            }
            ConflictResolutionStrategy::Lex | ConflictResolutionStrategy::Mea => {
                Self::Keys(BTreeMap::new())
            }
        }
    }

    pub(super) fn first(&self) -> Option<ActivationId> {
        match self {
            Self::Buckets(buckets) => buckets.levels.last_key_value().map(|(_, ends)| ends.first),
            Self::Keys(tree) => tree.first_key_value().map(|(_, &id)| id),
        }
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = ActivationId> + '_ {
        let (buckets, keys) = match self {
            Self::Buckets(buckets) => (Some(buckets), None),
            Self::Keys(tree) => (None, Some(tree)),
        };
        buckets
            .into_iter()
            .flat_map(Buckets::ids)
            .chain(keys.into_iter().flat_map(|tree| tree.values().copied()))
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Buckets(buckets) => {
                buckets.levels.clear();
                buckets.links.clear();
            }
            Self::Keys(tree) => tree.clear(),
        }
    }
}

#[cfg(kani)]
impl Order {
    /// White-box checks for the one-entry depth harnesses.
    pub(super) fn assert_only_bucket_entry(&self, id: ActivationId, salience: Salience) {
        let Self::Buckets(buckets) = self else {
            panic!("depth must use salience buckets");
        };
        assert_eq!(buckets.levels.len(), 1);
        let (&key, ends) = buckets.levels.last_key_value().unwrap();
        assert_eq!(key, salience);
        assert_eq!(ends.first, id);
        assert_eq!(ends.last, id);
        assert_eq!(buckets.links.len(), 1);
        assert!(buckets.links[id].previous.is_none());
        assert!(buckets.links[id].next.is_none());
        assert_eq!(self.first(), Some(id));
    }

    pub(super) fn assert_empty_buckets(&self) {
        let Self::Buckets(buckets) = self else {
            panic!("depth must use salience buckets");
        };
        assert!(buckets.levels.is_empty());
        assert!(buckets.links.is_empty());
    }
}

#[derive(Default)]
pub(super) struct Buckets {
    levels: BTreeMap<Salience, Ends>,
    links: SecondaryMap<ActivationId, Links>,
}

struct Ends {
    first: ActivationId,
    last: ActivationId,
}

#[derive(Default)]
struct Links {
    previous: Option<ActivationId>,
    next: Option<ActivationId>,
}

impl Buckets {
    /// Insert in creation order. Depth puts a new entry at the front,
    /// breadth at the back. Only the two endpoints can move.
    pub(super) fn push(&mut self, salience: Salience, id: ActivationId, newest_first: bool) {
        let mut links = Links::default();
        self.levels
            .entry(salience)
            .and_modify(|ends| {
                if newest_first {
                    self.links[ends.first].previous = Some(id);
                    links.next = Some(ends.first);
                    ends.first = id;
                } else {
                    self.links[ends.last].next = Some(id);
                    links.previous = Some(ends.last);
                    ends.last = id;
                }
            })
            .or_insert(Ends {
                first: id,
                last: id,
            });
        self.links.insert(id, links);
    }

    pub(super) fn unlink(&mut self, id: ActivationId, salience: Salience) {
        let links = self.links.remove(id).expect("queued activation has links");
        if let Some(previous) = links.previous {
            self.links[previous].next = links.next;
        }
        if let Some(next) = links.next {
            self.links[next].previous = links.previous;
        }
        match (links.previous, links.next) {
            (Some(_), Some(_)) => {}
            (None, Some(next)) => self.levels.get_mut(&salience).unwrap().first = next,
            (Some(previous), None) => self.levels.get_mut(&salience).unwrap().last = previous,
            (None, None) => {
                self.levels.remove(&salience);
            }
        }
    }

    fn ids(&self) -> impl Iterator<Item = ActivationId> + '_ {
        self.levels
            .values()
            .rev()
            .flat_map(|ends| std::iter::successors(Some(ends.first), |&id| self.links[id].next))
    }

    /// Check both directions, membership, priority and strict chronology.
    /// A repeated visit cannot pass the back-link and chronology checks.
    pub(super) fn validate(
        &self,
        activations: &SlotMap<ActivationId, Activation>,
        newest_first: bool,
    ) -> Result<(), String> {
        crate::snapshot::require_eq!(self.links.len(), activations.len());
        let mut visited = 0;
        for (&salience, ends) in &self.levels {
            let mut previous = None;
            let mut current = Some(ends.first);
            while let Some(id) = current {
                let Some(links) = self.links.get(id) else {
                    return Err(format!("missing agenda links for {id:?}"));
                };
                let Some(activation) = activations.get(id) else {
                    return Err(format!("missing queued activation {id:?}"));
                };
                crate::snapshot::require_eq!(activation.salience, salience);
                crate::snapshot::require_eq!(links.previous, previous);
                if let Some(before) = previous {
                    let before_seq = activations[before].activation_seq;
                    let seq = activation.activation_seq;
                    crate::snapshot::require!(
                        if newest_first {
                            before_seq > seq
                        } else {
                            before_seq < seq
                        },
                        "agenda bucket out of order"
                    );
                }
                visited += 1;
                previous = current;
                current = links.next;
            }
            crate::snapshot::require_eq!(previous, Some(ends.last));
        }
        crate::snapshot::require_eq!(visited, activations.len());
        Ok(())
    }
}
