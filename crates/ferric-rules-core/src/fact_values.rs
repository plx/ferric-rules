//! What partial matches hold of facts, with one copy of each large value.
//!
//! A partial match holds the values that its joins bind. Any number of joins can bind the
//! same field of a fact, since rules that differ only in a test CE have joins of their
//! own, and each of them can match the fact with any number of partial matches. CLIPS
//! reads the fact instead of copying it. Here, all of these partial matches share one copy
//! of a string or a multifield, unless it is small.

use std::sync::{Arc, Weak};

use rustc_hash::FxHashMap as HashMap;

use crate::alpha::{get_slot_value, SlotIndex};
use crate::binding::{SharedValue, ValueRef};
use crate::fact::{Fact, FactId};
use crate::value::Value;

/// Where a value stands in a fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ValuePlace {
    /// A slot of a template fact or a field of an ordered one.
    Slot(SlotIndex),
    /// A field of a multislot.
    Field { slot: usize, index: usize },
    /// What a `$?x` takes of the fields of a multislot. An ordered fact is slot 0.
    Fields {
        slot: usize,
        first: usize,
        count: usize,
    },
}

/// What a [`ValuePlace`] finds in a fact.
#[derive(Clone, Copy)]
enum Found<'f> {
    One(&'f Value),
    Several(&'f [Value]),
}

impl ValuePlace {
    /// Where a node finds a slot. If its pattern splits the fact, `split` has the places
    /// of the fields.
    pub(crate) fn of(slot: SlotIndex, split: Option<&[Self]>) -> Option<Self> {
        match (slot, split) {
            (SlotIndex::Ordered(field), Some(split)) => split.get(field).copied(),
            (slot, _) => Some(Self::Slot(slot)),
        }
    }

    fn find(self, fact: &Fact) -> Option<Found<'_>> {
        let fields = |slot| match fact {
            Fact::Ordered(fact) => (slot == 0).then_some(&fact.fields[..]),
            Fact::Template(fact) => Some(match fact.slots.get(slot)? {
                Value::Multifield(fields) => fields.as_slice(),
                value => std::slice::from_ref(value),
            }),
        };
        match self {
            Self::Slot(slot) => get_slot_value(fact, slot).map(Found::One),
            Self::Field { slot, index } => fields(slot)?.get(index).map(Found::One),
            Self::Fields { slot, first, count } => {
                let end = first.checked_add(count)?;
                fields(slot)?.get(first..end).map(Found::Several)
            }
        }
    }
}

impl Found<'_> {
    /// Fields that a [`Multifield`](crate::value::Multifield) has room for anyway, and as
    /// much text as takes about the same.
    const SMALL_FIELDS: usize = 8;
    const SMALL_TEXT: usize = 64;

    /// Whether a copy takes much more room than the partial match that holds it.
    fn is_large(self) -> bool {
        let text =
            |value: &Value| matches!(value, Value::String(it) if it.len() > Self::SMALL_TEXT);
        let fields = match self {
            Self::One(Value::Multifield(fields)) => fields.as_slice(),
            Self::One(value) => return text(value),
            Self::Several(fields) => fields,
        };
        fields.len() > Self::SMALL_FIELDS || fields.iter().any(text)
    }

    fn copy(self) -> Value {
        match self {
            Self::One(value) => value.clone(),
            Self::Several(fields) => Value::Multifield(Box::new(fields.iter().cloned().collect())),
        }
    }

    /// The work that a copy takes: one step for each value, and for some text.
    fn cost(self) -> usize {
        let mut cost = 0_usize;
        let mut pending = vec![match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Several(fields) => fields,
        }];
        while let Some(values) = pending.pop() {
            cost = cost.saturating_add(values.len() + 1);
            for value in values {
                match value {
                    Value::Multifield(fields) => pending.push(fields.as_slice()),
                    Value::String(text) => cost = cost.saturating_add(text.len() / 64),
                    _ => {}
                }
            }
        }
        cost
    }
}

/// The large values that partial matches hold, by the fact and the place in it.
///
/// They belong to the partial matches alone. This only knows where to find them, so a
/// value goes with the last partial match that holds it, and one that is not here is
/// copied once more. The entries of a fact go with the fact, or when no more than half of
/// them are of use.
#[derive(Default)]
pub(crate) struct FactValues {
    facts: HashMap<FactId, KnownValues>,
}

#[derive(Default)]
struct KnownValues {
    places: HashMap<ValuePlace, Weak<SharedValue>>,
    /// How many entries there can be before the useless ones go.
    limit: usize,
}

impl FactValues {
    /// The value at a place of a fact, if it has one there.
    pub(crate) fn get(&mut self, id: FactId, fact: &Fact, place: ValuePlace) -> Option<ValueRef> {
        self.find(id, fact, place).map(|(value, _)| value)
    }

    /// Like [`Self::get`], with the work that it takes if the value has to be copied.
    pub(crate) fn get_counted(
        &mut self,
        id: FactId,
        fact: &Fact,
        place: ValuePlace,
    ) -> Option<(ValueRef, usize)> {
        let (value, copied) = self.find(id, fact, place)?;
        Some((value, copied.map_or(1, Found::cost)))
    }

    /// A value, with what has been copied to get it.
    fn find<'f>(
        &mut self,
        id: FactId,
        fact: &'f Fact,
        place: ValuePlace,
    ) -> Option<(ValueRef, Option<Found<'f>>)> {
        let found = place.find(fact)?;
        if !found.is_large() {
            return Some((ValueRef::new(found.copy()), Some(found)));
        }
        let known = self.facts.entry(id).or_default();
        if let Some(value) = known.places.get(&place).and_then(Weak::upgrade) {
            return Some((ValueRef::Shared(value), None));
        }
        if known.places.len() >= known.limit {
            known.places.retain(|_, value| value.strong_count() > 0);
            known.limit = 4.max(2 * known.places.len());
        }
        let value = Arc::new(SharedValue::new(found.copy()));
        known.places.insert(place, Arc::downgrade(&value));
        Some((ValueRef::Shared(value), Some(found)))
    }

    /// Forget a fact that is about to go.
    pub(crate) fn remove(&mut self, id: FactId) {
        self.facts.remove(&id);
    }

    /// Forget the facts that no pattern matches any more, now that rules have gone.
    pub(crate) fn retain_facts(&mut self, matches: impl Fn(FactId) -> bool) {
        self.facts.retain(|&fact, _| matches(fact));
    }

    pub(crate) fn clear(&mut self) {
        self.facts.clear();
    }

    /// The facts of which something is known.
    pub(crate) fn facts(&self) -> impl Iterator<Item = FactId> + '_ {
        self.facts.keys().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fact::OrderedFact;
    use crate::{FerricString, StringEncoding, SymbolTable};

    fn fact(fields: impl IntoIterator<Item = Value>) -> Fact {
        let mut symbols = SymbolTable::new();
        Fact::Ordered(OrderedFact {
            relation: symbols.intern_symbol("row", StringEncoding::Ascii).unwrap(),
            fields: fields.into_iter().collect(),
        })
    }

    fn string(length: usize) -> Value {
        let text = "x".repeat(length);
        Value::String(FerricString::new(&text, StringEncoding::Ascii).unwrap())
    }

    fn id(ids: &mut slotmap::SlotMap<FactId, ()>) -> FactId {
        ids.insert(())
    }

    fn same(a: &ValueRef, b: &ValueRef) -> bool {
        matches!((a, b), (ValueRef::Shared(a), ValueRef::Shared(b)) if Arc::ptr_eq(a, b))
    }

    #[test]
    fn large_values_are_copied_once_for_each_place_of_a_fact() {
        let mut ids = slotmap::SlotMap::with_key();
        let (one, other) = (id(&mut ids), id(&mut ids));
        let fields = (0..20).map(Value::Integer).chain([string(65), string(64)]);
        let fact = fact(fields);
        let mut values = FactValues::default();
        let place = |first, count| ValuePlace::Fields {
            slot: 0,
            first,
            count,
        };
        let field = |index| ValuePlace::Slot(SlotIndex::Ordered(index));
        for (place, large) in [
            (place(0, 9), true),
            (place(0, 8), false),
            (place(19, 2), true),
            (field(20), true),
            (field(21), false),
            (field(3), false),
        ] {
            let first = values.get(one, &fact, place).unwrap();
            assert!(first.structural_eq(&place.find(&fact).unwrap().copy()));
            let second = values.get(one, &fact, place).unwrap();
            assert!(second.structural_eq(&first));
            assert_eq!(same(&first, &second), large, "{place:?}");
            assert!(!same(&first, &values.get(other, &fact, place).unwrap()));
        }
        assert!(values.get(one, &fact, field(22)).is_none());
        assert!(values.get(one, &fact, place(20, 3)).is_none());
        values.remove(one);
        assert_eq!(values.facts().collect::<Vec<_>>(), [other]);
        values.clear();
        assert_eq!(values.facts().count(), 0);
    }

    #[test]
    fn values_that_nothing_holds_do_not_pile_up() {
        let mut ids = slotmap::SlotMap::with_key();
        let id = id(&mut ids);
        let fact = fact((0..1000).map(Value::Integer));
        let mut values = FactValues::default();
        let mut held = Vec::new();
        for first in 0..900 {
            let place = ValuePlace::Fields {
                slot: 0,
                first,
                count: 100,
            };
            let value = values.get(id, &fact, place).unwrap();
            if first % 100 == 0 {
                held.push((place, value));
            }
            assert!(values.facts[&id].places.len() <= 4.max(2 * held.len() + 1));
        }
        for (place, value) in &held {
            assert!(same(value, &values.get(id, &fact, *place).unwrap()));
        }
    }
}
