//! Snapshots store membership, never links. Older writers enumerated the
//! members of each group in hash order, even after slot reuse.

use super::{Fact, FactBase, FactId, FactList, FactSlot, Members, Relation, TemplateId, Timestamp};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};
use slotmap::SlotMap;
use std::hash::Hash;

/// Decode before conversion so the runtime can distinguish malformed fields
/// from an inconsistent graph of otherwise well-formed keys.
#[doc(hidden)]
#[derive(Deserialize)]
pub struct FactBaseSnapshot {
    facts: SlotMap<FactId, FactSlot>,
    #[serde(with = "crate::serde_helpers::fx_hash_map_of_fx_hash_set")]
    by_template: HashMap<TemplateId, HashSet<FactId>>,
    #[serde(with = "crate::serde_helpers::fx_hash_map_of_fx_hash_set")]
    by_relation: HashMap<Relation, HashSet<FactId>>,
    next_timestamp: Timestamp,
}

fn take_member<K: Eq + Hash>(index: &mut HashMap<K, HashSet<FactId>>, key: K, id: FactId) -> bool {
    let std::collections::hash_map::Entry::Occupied(mut ids) = index.entry(key) else {
        return false;
    };
    if !ids.get_mut().remove(&id) {
        return false;
    }
    if ids.get().is_empty() {
        ids.remove();
    }
    true
}

impl TryFrom<FactBaseSnapshot> for FactBase {
    type Error = String;

    fn try_from(mut saved: FactBaseSnapshot) -> Result<Self, Self::Error> {
        let mut order = Vec::with_capacity(saved.facts.len());
        for (id, slot) in &saved.facts {
            let entry = &slot.entry;
            if entry.id != id {
                return Err("inconsistent fact key".into());
            }
            if entry.timestamp >= saved.next_timestamp {
                return Err("fact timestamp exceeds next timestamp".into());
            }
            match &entry.fact {
                Fact::Ordered(fact) => {
                    if !take_member(&mut saved.by_relation, fact.relation, id) {
                        return Err("inconsistent ordered fact index".into());
                    }
                }
                Fact::Template(fact) => {
                    if !take_member(&mut saved.by_template, fact.template_id, id) {
                        return Err("inconsistent template fact index".into());
                    }
                }
            }
            order.push((entry.timestamp, id));
        }
        // Duplicate members were rejected by the decoder. Any leftover key,
        // including an empty list, could not have come from a live fact.
        if !saved.by_template.is_empty() {
            return Err("inconsistent template fact index".into());
        }
        if !saved.by_relation.is_empty() {
            return Err("inconsistent ordered fact index".into());
        }
        order.sort_unstable_by_key(|&(timestamp, _)| timestamp);
        if order.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err("duplicate fact timestamp".into());
        }
        let mut base = Self {
            facts: saved.facts,
            next_timestamp: saved.next_timestamp,
            by_structural_fingerprint: None,
            ..Self::new()
        };
        for (_, id) in order {
            base.append_member(id);
        }
        Ok(base)
    }
}

// Preserve the existing sequence of (key, sequence of IDs) pairs. Stream
// each list directly from the slots without building a second index.
struct Index<'a, K>(&'a SlotMap<FactId, FactSlot>, &'a HashMap<K, FactList>);

impl<K: Serialize> Serialize for Index<'_, K> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        struct Ids<'a>(&'a SlotMap<FactId, FactSlot>, &'a FactList);
        impl Serialize for Ids<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_seq(Members::new(self.0, Some(self.1)))
            }
        }
        serializer.collect_seq(self.1.iter().map(|(key, list)| (key, Ids(self.0, list))))
    }
}

impl Serialize for FactBase {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("FactBase", 4)?;
        state.serialize_field("facts", &self.facts)?;
        state.serialize_field("by_template", &Index(&self.facts, &self.by_template))?;
        state.serialize_field("by_relation", &Index(&self.facts, &self.by_relation))?;
        state.serialize_field("next_timestamp", &self.next_timestamp)?;
        state.end()
    }
}
