//! Older snapshots include a second copy of each key indexed by activation ID.
//! Keep the same slots on the wire. Materialize keys only during a save
//! for depth and breadth, and borrow the existing keys for LEX and MEA.

use serde::de::Error as _;
use serde::ser::{Error as _, SerializeStruct};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use slotmap::SecondaryMap;

use super::{
    Activation, ActivationId, ActivationSeq, Agenda, AgendaKey, BTreeMap,
    ConflictResolutionStrategy, HashMap, Order, OrderedSet, SlotMap, TokenId,
};

impl Serialize for Agenda {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let temporary;
        let ordering = match &self.ordering {
            Order::Keys(tree) => tree,
            Order::Buckets(_) => {
                temporary = self.key_tree();
                &temporary
            }
        };
        let mut id_to_key = SecondaryMap::with_capacity(self.len());
        for (key, &id) in ordering {
            // Never size a secondary map from an unchecked slot number.
            if !self.activations.contains_key(id) {
                return Err(S::Error::custom("ordering references a missing activation"));
            }
            id_to_key.insert(id, key);
        }
        let mut state = serializer.serialize_struct("Agenda", 6)?;
        state.serialize_field("ordering", &ordering.iter().collect::<Vec<_>>())?;
        state.serialize_field("activations", &self.activations)?;
        state.serialize_field("id_to_key", &id_to_key)?;
        state.serialize_field(
            "token_to_activations",
            &self.token_to_activations.iter().collect::<Vec<_>>(),
        )?;
        state.serialize_field("next_seq", &self.next_seq)?;
        state.serialize_field("strategy", &self.strategy)?;
        state.end()
    }
}

#[derive(Deserialize)]
#[serde(rename = "Agenda")]
struct SavedAgenda {
    #[serde(with = "crate::serde_helpers::btree_map")]
    ordering: BTreeMap<AgendaKey, ActivationId>,
    activations: SlotMap<ActivationId, Activation>,
    id_to_key: SecondaryMap<ActivationId, AgendaKey>,
    #[serde(with = "crate::serde_helpers::fx_hash_map")]
    token_to_activations: HashMap<TokenId, OrderedSet<ActivationId>>,
    next_seq: ActivationSeq,
    strategy: ConflictResolutionStrategy,
}

impl<'de> Deserialize<'de> for Agenda {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let saved = SavedAgenda::deserialize(deserializer)?;
        if saved.id_to_key.len() != saved.ordering.len()
            || saved
                .ordering
                .iter()
                .any(|(key, &id)| saved.id_to_key.get(id) != Some(key))
        {
            return Err(D::Error::custom(
                "agenda reverse keys disagree with ordering",
            ));
        }
        let mut agenda = Self {
            rule_ordering: None,
            ordering: Order::new(saved.strategy),
            activations: saved.activations,
            token_to_activations: saved.token_to_activations,
            next_seq: saved.next_seq,
            strategy: saved.strategy,
            created: 0,
        };
        // Use only checked live IDs as slot numbers. Preserve inconsistent
        // trees for the engine's usual InvalidState check instead of silently
        // repairing them during decoding.
        if matches!(agenda.ordering, Order::Buckets(_))
            && saved.ordering.len() == agenda.len()
            && saved.ordering.iter().all(|(key, &id)| {
                agenda
                    .activations
                    .get(id)
                    .is_some_and(|a| a.id == id && agenda.build_key(a) == *key)
            })
        {
            if let Order::Buckets(buckets) = &mut agenda.ordering {
                // The saved tree is already in firing order, so append to
                // each bucket even when the next new activation goes first.
                for (key, id) in saved.ordering {
                    buckets.push(key.salience.0, id, false);
                }
            }
        } else {
            agenda.ordering = Order::Keys(saved.ordering);
        }
        Ok(agenda)
    }
}
