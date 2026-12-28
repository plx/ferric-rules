//! Fact storage and indexing.
//!
//! Facts are the working memory of the rules engine. This module provides
//! ordered facts, template facts, and the fact base that stores and indexes them.

use rustc_hash::{FxHashMap as HashMap, FxHasher};
use slotmap::SlotMap;
use smallvec::SmallVec;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::ops::Bound::{Excluded, Unbounded};

use crate::symbol::Symbol;
use crate::value::Value;

#[cfg(feature = "serde")]
mod snapshot;
#[cfg(feature = "serde")]
pub use snapshot::FactBaseSnapshot;

/// Monotonically increasing timestamp assigned to facts as they enter working memory.
///
/// Timestamps flow from `FactBase` through `FactEntry` → `Token` (via recency
/// vectors) → `Activation` → `AgendaKey` → `StrategyOrd`. Wrapping them in a
/// newtype prevents accidental confusion with other `u64` values such as
/// `ActivationSeq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Timestamp(u64);

impl Timestamp {
    pub const ZERO: Self = Self(0);

    #[must_use]
    pub const fn new(val: u64) -> Self {
        Self(val)
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// # Panics
    /// Panics when no subsequent timestamp is representable.
    #[must_use]
    pub fn next(self) -> Self {
        Self(
            self.0
                .checked_add(1)
                .expect("fact timestamp capacity exhausted"),
        )
    }
}

fn remove_from_candidate_index(
    index: &mut HashMap<u64, SmallVec<[FactId; 1]>>,
    fingerprint: u64,
    id: FactId,
) {
    let mut remove_fingerprint = false;
    if let Some(candidates) = index.get_mut(&fingerprint) {
        candidates.retain(|candidate| *candidate != id);
        remove_fingerprint = candidates.is_empty();
    }

    if remove_fingerprint {
        index.remove(&fingerprint);
    }
}

slotmap::new_key_type! {
    /// Unique identifier for a fact within a fact base.
    pub struct FactId;
}

slotmap::new_key_type! {
    /// Unique identifier for a template definition.
    pub struct TemplateId;
}

/// A module, by the order in which modules were defined.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ModuleId(pub u32);

impl ModuleId {
    /// The module `MAIN`, which every engine has.
    pub const MAIN: Self = Self(0);
}

/// An ordered relation: its name and the module that it belongs to. CLIPS calls this an
/// implied deftemplate. Each stored fact has one, so a snapshot leaves out the field names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(from = "(Symbol, ModuleId)", into = "(Symbol, ModuleId)")
)]
pub struct Relation {
    pub name: Symbol,
    pub module: ModuleId,
}

#[cfg(feature = "serde")]
impl From<(Symbol, ModuleId)> for Relation {
    fn from((name, module): (Symbol, ModuleId)) -> Self {
        Self { name, module }
    }
}

#[cfg(feature = "serde")]
impl From<Relation> for (Symbol, ModuleId) {
    fn from(relation: Relation) -> Self {
        (relation.name, relation.module)
    }
}

#[cfg(any(test, kani))]
impl Relation {
    /// The relation `name` of `MAIN`.
    pub(crate) const fn of_main(name: Symbol) -> Self {
        Self {
            name,
            module: ModuleId::MAIN,
        }
    }

    /// The relation `name` of `MAIN`, with its name interned.
    #[cfg(test)]
    pub(crate) fn intern(symbols: &mut crate::SymbolTable, name: &str) -> Self {
        let name = symbols.intern_symbol(name, crate::StringEncoding::Ascii);
        Self::of_main(name.unwrap())
    }
}

/// An ordered fact: relation + field values.
///
/// Example: `(person "Alice" 30)` is a fact of a relation `person` and has two fields.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OrderedFact {
    pub relation: Relation,
    pub fields: SmallVec<[Value; 8]>,
}

impl AsRef<[Value]> for OrderedFact {
    fn as_ref(&self) -> &[Value] {
        self.fields.as_slice()
    }
}

impl AsMut<[Value]> for OrderedFact {
    fn as_mut(&mut self) -> &mut [Value] {
        self.fields.as_mut_slice()
    }
}

impl OrderedFact {
    /// Compare ordered facts by relation and field contents.
    ///
    /// Fact identity and assertion timestamp are intentionally not part of
    /// structural equality. Float fields use their bit representation, and
    /// multifields are compared recursively through [`Value::structural_eq`].
    #[must_use]
    pub fn structural_eq(&self, other: &Self) -> bool {
        self.relation == other.relation && values_structural_eq(&self.fields, &other.fields)
    }
}

/// A template fact: template ID + slot values.
///
/// The template defines the slot names and types; this fact holds the values.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TemplateFact {
    pub template_id: TemplateId,
    pub slots: Box<[Value]>,
}

impl AsRef<[Value]> for TemplateFact {
    fn as_ref(&self) -> &[Value] {
        self.slots.as_ref()
    }
}

impl AsMut<[Value]> for TemplateFact {
    fn as_mut(&mut self) -> &mut [Value] {
        self.slots.as_mut()
    }
}

impl TemplateFact {
    /// Compare template facts by template identity and positional slot values.
    ///
    /// Slot order is the canonical order from the template definition. Fact
    /// identity and assertion timestamp are intentionally ignored.
    #[must_use]
    pub fn structural_eq(&self, other: &Self) -> bool {
        self.template_id == other.template_id && values_structural_eq(&self.slots, &other.slots)
    }
}

/// A fact: either ordered or template-based.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Fact {
    Ordered(OrderedFact),
    Template(TemplateFact),
}

impl Fact {
    /// Compare facts by their CLIPS-visible structure.
    ///
    /// Ordered facts compare relation plus ordered fields. Template facts
    /// compare template identity plus positional slot values. Facts of
    /// different kinds are never structurally equal.
    #[must_use]
    pub fn structural_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ordered(lhs), Self::Ordered(rhs)) => lhs.structural_eq(rhs),
            (Self::Template(lhs), Self::Template(rhs)) => lhs.structural_eq(rhs),
            _ => false,
        }
    }
}

fn values_structural_eq(lhs: &[Value], rhs: &[Value]) -> bool {
    lhs.len() == rhs.len() && lhs.iter().zip(rhs).all(|(lhs, rhs)| lhs.structural_eq(rhs))
}

fn hash_value_structurally<H: Hasher>(value: &Value, hasher: &mut H) {
    match value {
        Value::Symbol(symbol) => {
            0_u8.hash(hasher);
            symbol.hash(hasher);
        }
        Value::String(string) => {
            1_u8.hash(hasher);
            string.hash(hasher);
        }
        Value::Integer(integer) => {
            2_u8.hash(hasher);
            integer.hash(hasher);
        }
        Value::Float(float) => {
            3_u8.hash(hasher);
            float.to_bits().hash(hasher);
        }
        Value::Multifield(multifield) => hash_multifield(multifield, hasher),
        Value::ExternalAddress(address) => {
            5_u8.hash(hasher);
            address.type_id.hash(hasher);
            address.token.hash(hasher);
        }
        Value::Void => {
            6_u8.hash(hasher);
        }
        Value::FactAddress(address) => {
            8_u8.hash(hasher);
            address.hash(hasher);
        }
        Value::InstanceName(name) => {
            7_u8.hash(hasher);
            name.hash(hasher);
        }
    }
}

fn hash_multifield<H: Hasher>(fields: &[Value], hasher: &mut H) {
    4_u8.hash(hasher);
    fields.len().hash(hasher);
    for value in fields {
        hash_value_structurally(value, hasher);
    }
}

/// The hash of a value for an index. Values that are equal by [`Value::structural_eq`]
/// have the same one, but so can others.
pub(crate) fn value_hash(value: &Value) -> u64 {
    let mut hasher = FxHasher::default();
    hash_value_structurally(value, &mut hasher);
    hasher.finish()
}

/// The [`value_hash`] of a multifield with these fields.
pub(crate) fn fields_hash(fields: &[Value]) -> u64 {
    let mut hasher = FxHasher::default();
    hash_multifield(fields, &mut hasher);
    hasher.finish()
}

fn structural_fingerprint(fact: &Fact) -> u64 {
    let mut hasher = FxHasher::default();
    hash_fact(fact, &mut hasher);
    hasher.finish()
}

fn hash_fact<H: Hasher>(fact: &Fact, hasher: &mut H) {
    match fact {
        Fact::Ordered(ordered) => {
            0_u8.hash(hasher);
            ordered.relation.hash(hasher);
            ordered.fields.len().hash(hasher);
            for value in &ordered.fields {
                hash_value_structurally(value, hasher);
            }
        }
        Fact::Template(template) => {
            1_u8.hash(hasher);
            template.template_id.hash(hasher);
            template.slots.len().hash(hasher);
            for value in template.slots.iter() {
                hash_value_structurally(value, hasher);
            }
        }
    }
}

/// A fact entry: the fact itself plus metadata.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FactEntry {
    pub fact: Fact,
    pub id: FactId,
    pub timestamp: Timestamp,
}

// A fact belongs to exactly one list. Store the links with the arena slot so
// following one also checks the key's generation. Neither links nor list
// endpoints are accepted from a snapshot.
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(transparent)
)]
struct FactSlot {
    entry: FactEntry,
    #[cfg_attr(feature = "serde", serde(skip))]
    previous: Option<FactId>,
    #[cfg_attr(feature = "serde", serde(skip))]
    next: Option<FactId>,
}

#[derive(Default)]
struct FactList {
    first: Option<FactId>,
    last: Option<FactId>,
    len: usize,
}

impl FactList {
    fn append(&mut self, facts: &mut SlotMap<FactId, FactSlot>, id: FactId) {
        if let Some(previous) = self.last {
            facts[previous].next = Some(id);
            facts[id].previous = Some(previous);
        } else {
            self.first = Some(id);
        }
        self.last = Some(id);
        self.len += 1;
    }

    fn remove<K: Eq + Hash>(
        lists: &mut HashMap<K, Self>,
        key: K,
        facts: &mut SlotMap<FactId, FactSlot>,
        removed: &FactSlot,
    ) {
        let std::collections::hash_map::Entry::Occupied(mut list) = lists.entry(key) else {
            unreachable!("every live fact belongs to its relation or template");
        };
        if let Some(previous) = removed.previous {
            facts[previous].next = removed.next;
        } else {
            list.get_mut().first = removed.next;
        }
        if let Some(next) = removed.next {
            facts[next].previous = removed.previous;
        } else {
            list.get_mut().last = removed.previous;
        }
        list.get_mut().len -= 1;
        if list.get().len == 0 {
            list.remove();
        }
    }
}

struct Members<'a> {
    facts: &'a SlotMap<FactId, FactSlot>,
    next: Option<FactId>,
    remaining: usize,
}

impl<'a> Members<'a> {
    fn new(facts: &'a SlotMap<FactId, FactSlot>, list: Option<&FactList>) -> Self {
        Self {
            facts,
            next: list.and_then(|list| list.first),
            remaining: list.map_or(0, |list| list.len),
        }
    }
}

impl Iterator for Members<'_> {
    type Item = FactId;

    fn next(&mut self) -> Option<FactId> {
        let id = self.next?;
        self.next = self.facts.get(id)?.next;
        self.remaining -= 1;
        Some(id)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }

    fn count(self) -> usize {
        self.remaining
    }
}

/// Result of inserting a fact through [`FactBase::assert_fact`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactInsertionResult {
    /// A new fact was inserted.
    Inserted(FactId),
    /// Duplicate rejection was requested and an equivalent fact exists.
    Duplicate(FactId),
}

/// Fact base: storage and indexing for all facts in working memory.
///
/// Maintains indices for fast lookup by relation and template.
#[cfg_attr(
    feature = "serde",
    derive(serde::Deserialize),
    serde(try_from = "FactBaseSnapshot")
)]
pub struct FactBase {
    facts: SlotMap<FactId, FactSlot>,
    by_template: HashMap<TemplateId, FactList>,
    by_relation: HashMap<Relation, FactList>,
    /// Structural fingerprint → candidate fact IDs.
    ///
    /// Fingerprints are only an accelerator. Every lookup confirms the full
    /// structural equality contract, so hash collisions cannot cause a valid
    /// assertion to be rejected.
    ///
    /// The index is derived state, so snapshots omit it and rebuild it lazily.
    /// It is also invalidated while duplicates are allowed, avoiding any
    /// duplicate-checking cost until the policy is disabled again. The common
    /// no-duplicate case keeps its sole candidate inline without a heap
    /// allocation.
    pub(crate) by_structural_fingerprint: Option<HashMap<u64, SmallVec<[FactId; 1]>>>,
    /// Assertion chronology for templates whose live cursor has been used.
    ///
    /// Each tree is built once on demand, then maintained during insertion and
    /// retraction. Empty trees remain initialized so later assertions become
    /// visible without rebuilding. This derived index is omitted from snapshots.
    by_template_chronology: HashMap<TemplateId, BTreeMap<Timestamp, FactId>>,
    /// Sparse, derived chronology for ordered relations whose cursor has been used.
    /// Like template chronology, empty initialized trees survive retraction.
    by_relation_chronology: HashMap<Relation, BTreeMap<Timestamp, FactId>>,
    pub(crate) next_timestamp: Timestamp,
}

/// Fact chronology has used every representable timestamp. Resetting the engine
/// starts a fresh fact base; existing facts remain readable and retractable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("fact timestamp capacity exhausted; reset the engine before asserting more facts")]
pub struct FactTimestampExhausted;

impl FactBase {
    /// Create a new, empty fact base.
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacities(0, 0)
    }

    /// Start an independent epoch while this one is still readable. Limit the
    /// hint to the previous live set and the number of expected assertions.
    /// Neither a high-water mark nor spare capacity carries over to the next reset.
    #[doc(hidden)]
    #[must_use]
    pub fn empty_for_reset(&self, expected: usize) -> Self {
        // Bound speculative storage even when a global initializer fails or
        // replaces the deffacts. More facts can be inserted as usual.
        const MAX_PREALLOCATED: usize = 1024;
        let facts = self.len().min(expected).min(MAX_PREALLOCATED);
        let fingerprints = self
            .by_structural_fingerprint
            .as_ref()
            .map_or(0, HashMap::len)
            .min(facts);
        Self::with_capacities(facts, fingerprints)
    }

    fn with_capacities(facts: usize, fingerprints: usize) -> Self {
        Self {
            facts: SlotMap::with_capacity_and_key(facts),
            by_template: HashMap::default(),
            by_relation: HashMap::default(),
            by_structural_fingerprint: Some(HashMap::with_capacity_and_hasher(
                fingerprints,
                rustc_hash::FxBuildHasher,
            )),
            by_template_chronology: HashMap::default(),
            by_relation_chronology: HashMap::default(),
            next_timestamp: Timestamp::ZERO,
        }
    }

    fn insert_fact(
        &mut self,
        fact: Fact,
        fingerprint: Option<u64>,
    ) -> Result<FactId, FactTimestampExhausted> {
        let timestamp = self.next_timestamp;
        self.next_timestamp = Timestamp(
            self.next_timestamp
                .0
                .checked_add(1)
                .ok_or(FactTimestampExhausted)?,
        );

        let id = self.facts.insert_with_key(|id| FactSlot {
            entry: FactEntry {
                fact,
                id,
                timestamp,
            },
            previous: None,
            next: None,
        });
        if let (Some(index), Some(fingerprint)) = (&mut self.by_structural_fingerprint, fingerprint)
        {
            index.entry(fingerprint).or_default().push(id);
        }
        Ok(id)
    }

    /// Check insertion capacity before a destructive replacement of an existing fact.
    pub fn ensure_assertion_capacity(&self) -> Result<(), FactTimestampExhausted> {
        self.next_timestamp
            .0
            .checked_add(1)
            .map(|_| ())
            .ok_or(FactTimestampExhausted)
    }

    fn ensure_structural_index(&mut self) {
        if self.by_structural_fingerprint.is_some() {
            return;
        }

        let mut index: HashMap<u64, SmallVec<[FactId; 1]>> = HashMap::default();
        for (id, entry) in self.iter() {
            index
                .entry(structural_fingerprint(&entry.fact))
                .or_default()
                .push(id);
        }

        // SlotMap iteration follows slot order, which may differ from assertion
        // order after slot reuse. Keep candidates oldest-first so lookups remain
        // deterministic after lazy rebuilds and snapshot restoration.
        for candidates in index.values_mut() {
            if candidates.len() > 1 {
                candidates.sort_unstable_by_key(|id| {
                    self.get(*id)
                        .expect("structural index only contains active facts")
                        .timestamp
                });
            }
        }

        self.by_structural_fingerprint = Some(index);
    }

    fn find_equivalent_with_fingerprint(&self, fact: &Fact, fingerprint: u64) -> Option<FactId> {
        self.by_structural_fingerprint
            .as_ref()
            .expect("structural index must be initialized before lookup")
            .get(&fingerprint)?
            .iter()
            .copied()
            .find(|id| {
                self.get(*id)
                    .is_some_and(|entry| entry.fact.structural_eq(fact))
            })
    }

    /// Find the oldest active fact structurally equivalent to `fact`.
    ///
    /// The structural fingerprint narrows candidates, then full equality
    /// resolves collisions. Choosing the oldest assertion makes the returned
    /// existing ID deterministic when duplicates were previously enabled.
    #[must_use]
    pub fn find_equivalent(&mut self, fact: &Fact) -> Option<FactId> {
        self.ensure_structural_index();
        let fingerprint = structural_fingerprint(fact);
        self.find_equivalent_with_fingerprint(fact, fingerprint)
    }

    /// Insert `fact`, optionally rejecting an equivalent active fact.
    ///
    /// When `allow_duplicates` is `false`, lookup and insertion share one
    /// structural fingerprint calculation. When it is `true`, the derived
    /// duplicate index is invalidated and no structural hashing is performed.
    ///
    /// # Panics
    /// Panics when timestamps are exhausted. Use [`Self::try_assert_fact`] for
    /// restored state or other callers that need to handle exhaustion.
    pub fn assert_fact(&mut self, fact: Fact, allow_duplicates: bool) -> FactInsertionResult {
        self.try_assert_fact(fact, allow_duplicates)
            .expect("fact timestamp capacity exhausted")
    }

    /// Insert a fact without overflowing its chronology counter. Duplicate
    /// suppression remains available even when no new timestamp can be allocated.
    pub fn try_assert_fact(
        &mut self,
        fact: Fact,
        allow_duplicates: bool,
    ) -> Result<FactInsertionResult, FactTimestampExhausted> {
        let fingerprint = if allow_duplicates {
            self.by_structural_fingerprint = None;
            None
        } else {
            self.ensure_structural_index();
            let fingerprint = structural_fingerprint(&fact);
            if let Some(existing) = self.find_equivalent_with_fingerprint(&fact, fingerprint) {
                return Ok(FactInsertionResult::Duplicate(existing));
            }
            Some(fingerprint)
        };
        Ok(FactInsertionResult::Inserted(
            self.insert_indexed(fact, fingerprint)?,
        ))
    }

    /// Insert a fact without looking for an equivalent one, keeping the
    /// duplicate index current when it exists.
    ///
    /// The protected initial fact must stay distinct from a same-named host
    /// fact, but later duplicate checks should still see it. Unlike
    /// `try_assert_fact(fact, true)`, this does not discard the index, so the
    /// next checked assertion does not rebuild it.
    pub fn try_assert_distinct_fact(
        &mut self,
        fact: Fact,
    ) -> Result<FactId, FactTimestampExhausted> {
        let fingerprint = self
            .by_structural_fingerprint
            .as_ref()
            .map(|_| structural_fingerprint(&fact));
        self.insert_indexed(fact, fingerprint)
    }

    fn insert_indexed(
        &mut self,
        fact: Fact,
        fingerprint: Option<u64>,
    ) -> Result<FactId, FactTimestampExhausted> {
        let id = self.insert_fact(fact, fingerprint)?;
        self.append_member(id);
        Ok(id)
    }

    fn append_member(&mut self, id: FactId) {
        let entry = &self.facts[id].entry;
        let timestamp = entry.timestamp;
        match &entry.fact {
            Fact::Ordered(ordered) => {
                let relation = ordered.relation;
                self.by_relation
                    .entry(relation)
                    .or_default()
                    .append(&mut self.facts, id);
                if let Some(chronology) = self.by_relation_chronology.get_mut(&relation) {
                    chronology.insert(timestamp, id);
                }
            }
            Fact::Template(template) => {
                let template_id = template.template_id;
                self.by_template
                    .entry(template_id)
                    .or_default()
                    .append(&mut self.facts, id);
                if let Some(chronology) = self.by_template_chronology.get_mut(&template_id) {
                    chronology.insert(timestamp, id);
                }
            }
        }
    }

    /// Assert an ordered fact into working memory.
    ///
    /// Returns the unique `FactId` assigned to the fact.
    pub fn assert_ordered(&mut self, relation: Relation, fields: SmallVec<[Value; 8]>) -> FactId {
        match self.assert_fact(Fact::Ordered(OrderedFact { relation, fields }), true) {
            FactInsertionResult::Inserted(id) => id,
            FactInsertionResult::Duplicate(_) => {
                unreachable!("allowing duplicates always inserts the fact")
            }
        }
    }

    /// Assert a template fact into working memory.
    ///
    /// Returns the unique `FactId` assigned to the fact.
    pub fn assert_template(&mut self, template_id: TemplateId, slots: Box<[Value]>) -> FactId {
        match self.assert_fact(Fact::Template(TemplateFact { template_id, slots }), true) {
            FactInsertionResult::Inserted(id) => id,
            FactInsertionResult::Duplicate(_) => {
                unreachable!("allowing duplicates always inserts the fact")
            }
        }
    }

    /// Retract a fact from working memory.
    ///
    /// Returns the removed fact entry if it existed, or `None` if not found.
    pub fn retract(&mut self, id: FactId) -> Option<FactEntry> {
        let slot = self.facts.remove(id)?;
        let entry = &slot.entry;
        let fingerprint = self
            .by_structural_fingerprint
            .as_ref()
            .map(|_| structural_fingerprint(&entry.fact));

        // Clean up indices
        match &entry.fact {
            Fact::Ordered(ordered) => {
                FactList::remove(
                    &mut self.by_relation,
                    ordered.relation,
                    &mut self.facts,
                    &slot,
                );
                if let Some(chronology) = self.by_relation_chronology.get_mut(&ordered.relation) {
                    chronology.remove(&entry.timestamp);
                }
            }
            Fact::Template(template) => {
                FactList::remove(
                    &mut self.by_template,
                    template.template_id,
                    &mut self.facts,
                    &slot,
                );
                if let Some(chronology) = self.by_template_chronology.get_mut(&template.template_id)
                {
                    chronology.remove(&entry.timestamp);
                }
            }
        }
        if let (Some(index), Some(fingerprint)) = (&mut self.by_structural_fingerprint, fingerprint)
        {
            remove_from_candidate_index(index, fingerprint, id);
        }

        Some(slot.entry)
    }

    /// Lookup a fact by ID.
    #[must_use]
    pub fn get(&self, id: FactId) -> Option<&FactEntry> {
        Some(&self.facts.get(id)?.entry)
    }

    /// Iterate over all facts.
    pub fn iter(&self) -> impl Iterator<Item = (FactId, &FactEntry)> {
        self.facts.iter().map(|(id, slot)| (id, &slot.entry))
    }

    /// Take the facts out of a working memory that is no longer used.
    pub fn into_entries(self) -> impl Iterator<Item = FactEntry> {
        self.facts.into_iter().map(|(_, slot)| slot.entry)
    }

    /// The relations that have a fact, in no particular order.
    pub fn relations(&self) -> impl Iterator<Item = Relation> + '_ {
        self.by_relation.keys().copied()
    }

    /// Query ordered facts of a relation in assertion order.
    pub fn facts_by_relation(&self, relation: Relation) -> impl Iterator<Item = FactId> + '_ {
        Members::new(&self.facts, self.by_relation.get(&relation))
    }

    /// Query facts of a template in assertion order.
    pub fn facts_by_template(&self, template_id: TemplateId) -> impl Iterator<Item = FactId> + '_ {
        Members::new(&self.facts, self.by_template.get(&template_id))
    }

    /// The first live member of this template and its assertion timestamp.
    #[must_use]
    pub fn first_template_fact(&self, template: TemplateId) -> Option<(FactId, u64)> {
        let id = self.by_template.get(&template)?.first?;
        Some((id, self.get(id)?.timestamp.get()))
    }

    /// The first live member of this ordered relation and its assertion timestamp.
    #[must_use]
    pub fn first_relation_fact(&self, relation: Relation) -> Option<(FactId, u64)> {
        let id = self.by_relation.get(&relation)?.first?;
        Some((id, self.get(id)?.timestamp.get()))
    }

    /// The next live member of the same template or relation in assertion order.
    /// Returns `None` for a retracted key, including after slot reuse. Like the
    /// key itself this position is local to one fact base, never across reset.
    #[must_use]
    pub fn fact_successor(&self, id: FactId) -> Option<(FactId, u64)> {
        let next = self.facts.get(id)?.next?;
        Some((next, self.get(next)?.timestamp.get()))
    }

    /// Find the next live template fact in assertion order.
    ///
    /// `None` starts at the oldest assertion; `Some(timestamp)` selects the
    /// oldest live fact strictly after that timestamp. Keeping the returned
    /// timestamp as a cursor observes subsequent assertions and skips retracted
    /// facts, including when their storage slots have been reused.
    ///
    /// The first lookup for a template builds a derived index in O(n log n)
    /// time. Later lookups, assertions, and retractions use O(log n) tree
    /// operations. Templates that have never been queried incur no tree cost.
    /// Snapshots omit the index and rebuild it on the first lookup after restore.
    /// A cursor belongs to this fact base's lifetime; reset starts a new chronology.
    pub fn next_template_fact_after(
        &mut self,
        template_id: TemplateId,
        after: Option<u64>,
    ) -> Option<(FactId, u64)> {
        let chronology = self
            .by_template_chronology
            .entry(template_id)
            .or_insert_with(|| {
                Members::new(&self.facts, self.by_template.get(&template_id))
                    .map(|id| (self.facts[id].entry.timestamp, id))
                    .collect()
            });
        let next = match after {
            Some(timestamp) => chronology
                .range((Excluded(Timestamp::new(timestamp)), Unbounded))
                .next(),
            None => chronology.first_key_value(),
        };
        next.map(|(timestamp, id)| (*id, timestamp.get()))
    }

    /// Find the next live ordered fact of a relation in assertion order.
    ///
    /// `None` includes the oldest assertion, even timestamp zero. `Some(timestamp)`
    /// selects the oldest live fact strictly after it, skipping retracted facts
    /// and observing later assertions even when arena slots have been reused.
    ///
    /// The first query builds a derived O(n log n) index over this relation alone.
    /// Later queries, insertions, and retractions use O(log n) tree operations.
    /// Unqueried relations incur no tree cost. Empty initialized trees are retained.
    /// Snapshots omit this cache and rebuild it lazily after restore. A cursor
    /// belongs to this fact base's lifetime; reset starts a new chronology.
    pub fn next_relation_fact_after(
        &mut self,
        relation: Relation,
        after: Option<u64>,
    ) -> Option<(FactId, u64)> {
        let chronology = self
            .by_relation_chronology
            .entry(relation)
            .or_insert_with(|| {
                Members::new(&self.facts, self.by_relation.get(&relation))
                    .map(|id| (self.facts[id].entry.timestamp, id))
                    .collect()
            });
        let next = match after {
            Some(timestamp) => chronology
                .range((Excluded(Timestamp::new(timestamp)), Unbounded))
                .next(),
            None => chronology.first_key_value(),
        };
        next.map(|(timestamp, id)| (*id, timestamp.get()))
    }

    /// Returns the number of facts in working memory.
    #[must_use]
    pub fn len(&self) -> usize {
        self.facts.len()
    }

    /// Returns `true` if there are no facts in working memory.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }
}

impl Default for FactBase {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::string::FerricString;
    use crate::symbol::SymbolTable;
    use crate::value::FactAddress;
    use crate::StringEncoding;

    #[test]
    fn equal_values_have_the_same_hash() {
        let string = |text| Value::String(FerricString::new(text, StringEncoding::Utf8).unwrap());
        let ascii = |text| Value::String(FerricString::new(text, StringEncoding::Ascii).unwrap());
        let id = slotmap::KeyData::from_ffi(1).into();
        let address = |index| Value::FactAddress(FactAddress::new(id, 0, Timestamp::ZERO, index));
        let list = |values: &[Value]| Value::Multifield(Box::new(values.iter().cloned().collect()));
        let left = [ascii("abc"), address(0), Value::Float(f64::NAN)];
        let right = [string("abc"), address(1), Value::Float(f64::NAN)];
        for (left, right) in left.iter().zip(&right) {
            assert!(left.structural_eq(right));
            assert_eq!(value_hash(left), value_hash(right));
        }
        assert_eq!(value_hash(&list(&left)), value_hash(&list(&right)));
        assert_eq!(value_hash(&list(&left)), fields_hash(&right));
        let nested = [list(&left), Value::Void];
        assert_eq!(value_hash(&list(&nested)), fields_hash(&nested));
    }

    #[test]
    fn new_fact_base_is_empty() {
        let fb = FactBase::new();
        assert!(fb.is_empty());
        assert_eq!(fb.len(), 0);
    }

    #[test]
    fn reset_reservations_follow_live_counts_and_leave_the_previous_epoch_readable() {
        let mut table = SymbolTable::new();
        let relation = Relation::intern(&mut table, "record");
        let mut previous = FactBase::new();
        for n in 0..4096 {
            previous
                .try_assert_distinct_fact(Fact::Ordered(OrderedFact {
                    relation,
                    fields: smallvec::smallvec![Value::Integer(n)],
                }))
                .unwrap();
        }
        let mut next = previous.empty_for_reset(usize::MAX);
        assert_eq!(next.facts.capacity(), 1024);
        assert!(next.by_structural_fingerprint.as_ref().unwrap().capacity() < previous.len());
        assert!(next.is_empty());
        assert_eq!(next.facts_by_relation(relation).count(), 0);
        let fact = previous.iter().next().unwrap().1.fact.clone();
        assert!(next.find_equivalent(&fact).is_none());
        let id = next.try_assert_distinct_fact(fact).unwrap();
        assert_eq!(next.get(id).unwrap().timestamp, Timestamp::ZERO);
        assert_eq!(previous.facts_by_relation(relation).count(), 4096);
        assert_eq!(next.empty_for_reset(usize::MAX).facts.capacity(), 1);
        assert_eq!(previous.empty_for_reset(4).facts.capacity(), 4);
    }

    #[test]
    fn assert_ordered_fact() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let rel = Relation::intern(&mut table, "person");
        let fields = smallvec::smallvec![Value::Integer(42)];

        let id = fb.assert_ordered(rel, fields.clone());

        assert_eq!(fb.len(), 1);
        let entry = fb.get(id).unwrap();
        assert_eq!(entry.id, id);
        assert_eq!(entry.timestamp, Timestamp::ZERO);

        if let Fact::Ordered(ordered) = &entry.fact {
            assert_eq!(ordered.relation, rel);
            assert_eq!(ordered.fields.len(), 1);
        } else {
            panic!("Expected ordered fact");
        }
    }

    #[test]
    fn assert_multiple_facts_increments_timestamp() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let rel = Relation::intern(&mut table, "test");

        let id1 = fb.assert_ordered(rel, smallvec::smallvec![]);
        let id2 = fb.assert_ordered(rel, smallvec::smallvec![]);

        assert_eq!(fb.get(id1).unwrap().timestamp, Timestamp::new(0));
        assert_eq!(fb.get(id2).unwrap().timestamp, Timestamp::new(1));
    }

    #[test]
    fn structural_lookup_distinguishes_ordered_field_contents() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let relation = Relation::intern(&mut table, "item");
        let first = fb.assert_ordered(relation, smallvec::smallvec![Value::Integer(1)]);
        let equivalent = Fact::Ordered(OrderedFact {
            relation,
            fields: smallvec::smallvec![Value::Integer(1)],
        });
        let different = Fact::Ordered(OrderedFact {
            relation,
            fields: smallvec::smallvec![Value::Integer(2)],
        });

        assert_eq!(fb.find_equivalent(&equivalent), Some(first));
        assert_eq!(fb.find_equivalent(&different), None);
    }

    #[test]
    fn relations_of_one_name_in_two_modules_share_nothing() {
        let mut symbols = SymbolTable::new();
        let main = Relation::intern(&mut symbols, "item");
        let other = Relation {
            module: ModuleId(1),
            ..main
        };
        let fact = |relation| {
            Fact::Ordered(OrderedFact {
                relation,
                fields: smallvec::smallvec![Value::Integer(1)],
            })
        };
        let mut facts = FactBase::new();
        let [first, second] = [main, other].map(|relation| {
            let FactInsertionResult::Inserted(id) = facts.assert_fact(fact(relation), false) else {
                panic!("the fact of the other relation is no duplicate");
            };
            id
        });
        for (relation, id) in [(main, first), (other, second)] {
            assert_eq!(
                facts.assert_fact(fact(relation), false),
                FactInsertionResult::Duplicate(id)
            );
            assert_eq!(facts.facts_by_relation(relation).collect::<Vec<_>>(), [id]);
            let next = facts.next_relation_fact_after(relation, None).unwrap();
            assert_eq!(next.0, id);
            assert_eq!(facts.next_relation_fact_after(relation, Some(next.1)), None);
        }

        facts.retract(first).unwrap();
        assert_eq!(facts.find_equivalent(&fact(main)), None);
        assert_eq!(facts.facts_by_relation(main).count(), 0);
        assert_eq!(facts.next_relation_fact_after(main, None), None);
        assert_eq!(facts.find_equivalent(&fact(other)), Some(second));
        assert_eq!(facts.facts_by_relation(other).count(), 1);
    }

    #[test]
    fn structural_lookup_tracks_duplicate_retraction() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let relation = Relation::intern(&mut table, "item");
        let fields = smallvec::smallvec![Value::Integer(1)];
        let first = fb.assert_ordered(relation, fields.clone());
        let second = fb.assert_ordered(relation, fields.clone());
        let equivalent = Fact::Ordered(OrderedFact { relation, fields });

        assert_eq!(fb.find_equivalent(&equivalent), Some(first));
        fb.retract(first).unwrap();
        assert_eq!(fb.find_equivalent(&equivalent), Some(second));
        fb.retract(second).unwrap();
        assert_eq!(fb.find_equivalent(&equivalent), None);
    }

    #[test]
    fn structural_lookup_rebuild_keeps_oldest_duplicate_after_slot_reuse() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let relation = Relation::intern(&mut table, "item");
        let filler = fb.assert_ordered(relation, smallvec::smallvec![Value::Integer(0)]);
        let oldest = fb.assert_ordered(relation, smallvec::smallvec![Value::Integer(1)]);
        fb.retract(filler).unwrap();
        let newest = fb.assert_ordered(relation, smallvec::smallvec![Value::Integer(1)]);
        let equivalent = Fact::Ordered(OrderedFact {
            relation,
            fields: smallvec::smallvec![Value::Integer(1)],
        });

        assert_ne!(oldest, newest);
        assert_eq!(fb.find_equivalent(&equivalent), Some(oldest));
    }

    #[test]
    fn retract_fact() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let rel = Relation::intern(&mut table, "test");
        let id = fb.assert_ordered(rel, smallvec::smallvec![]);

        assert_eq!(fb.len(), 1);
        let removed = fb.retract(id);
        assert!(removed.is_some());
        assert_eq!(fb.len(), 0);
        assert!(fb.get(id).is_none());
    }

    #[test]
    fn retract_nonexistent_fact_returns_none() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let rel = Relation::intern(&mut table, "test");
        let id = fb.assert_ordered(rel, smallvec::smallvec![]);

        // Retract once
        fb.retract(id);
        // Retract again
        let result = fb.retract(id);
        assert!(result.is_none());
    }

    #[test]
    fn facts_by_relation() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let person = Relation::intern(&mut table, "person");
        let car = Relation::intern(&mut table, "car");

        let id1 = fb.assert_ordered(person, smallvec::smallvec![]);
        let id2 = fb.assert_ordered(car, smallvec::smallvec![]);
        let id3 = fb.assert_ordered(person, smallvec::smallvec![]);

        let person_facts: Vec<_> = fb.facts_by_relation(person).collect();
        assert_eq!(person_facts.len(), 2);
        assert!(person_facts.contains(&id1));
        assert!(person_facts.contains(&id3));

        let car_facts: Vec<_> = fb.facts_by_relation(car).collect();
        assert_eq!(car_facts.len(), 1);
        assert!(car_facts.contains(&id2));
    }

    #[test]
    fn facts_by_relation_after_retraction() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let rel = Relation::intern(&mut table, "test");

        let id1 = fb.assert_ordered(rel, smallvec::smallvec![]);
        let id2 = fb.assert_ordered(rel, smallvec::smallvec![]);

        fb.retract(id1);

        let facts: Vec<_> = fb.facts_by_relation(rel).collect();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0], id2);
    }

    #[test]
    fn relation_index_cleaned_up_when_empty() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let rel = Relation::intern(&mut table, "test");

        let id = fb.assert_ordered(rel, smallvec::smallvec![]);
        assert!(fb.by_relation.contains_key(&rel));

        fb.retract(id);
        assert!(!fb.by_relation.contains_key(&rel));
    }

    #[test]
    fn assert_template_fact() {
        // Create a distinct template ID using a temporary SlotMap
        let mut temp: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template_id = temp.insert(());

        let mut fb = FactBase::new();
        let slots = Box::new([Value::Integer(42)]);

        let id = fb.assert_template(template_id, slots);

        assert_eq!(fb.len(), 1);
        let entry = fb.get(id).unwrap();

        if let Fact::Template(template) = &entry.fact {
            assert_eq!(template.template_id, template_id);
            assert_eq!(template.slots.len(), 1);
        } else {
            panic!("Expected template fact");
        }
    }

    #[test]
    fn facts_by_template() {
        // Create distinct template IDs using a temporary SlotMap
        let mut temp: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let t1 = temp.insert(());
        let t2 = temp.insert(());

        let mut fb = FactBase::new();

        let id1 = fb.assert_template(t1, Box::new([]));
        let id2 = fb.assert_template(t2, Box::new([]));
        let id3 = fb.assert_template(t1, Box::new([]));

        let t1_facts: Vec<_> = fb.facts_by_template(t1).collect();
        assert_eq!(t1_facts.len(), 2);
        assert!(t1_facts.contains(&id1));
        assert!(t1_facts.contains(&id3));

        let t2_facts: Vec<_> = fb.facts_by_template(t2).collect();
        assert_eq!(t2_facts.len(), 1);
        assert!(t2_facts.contains(&id2));
    }

    #[test]
    fn template_index_cleaned_up_when_empty() {
        // Create a distinct template ID using a temporary SlotMap
        let mut temp: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template_id = temp.insert(());

        let mut fb = FactBase::new();

        let id = fb.assert_template(template_id, Box::new([]));
        assert!(fb.by_template.contains_key(&template_id));

        fb.retract(id);
        assert!(!fb.by_template.contains_key(&template_id));
    }

    #[test]
    fn relation_chronology_tracks_zero_retraction_slot_reuse_and_new_assertions() {
        use slotmap::Key;
        let mut symbols = SymbolTable::new();
        let relation = Relation::intern(&mut symbols, "item");
        let other_relation = Relation::intern(&mut symbols, "other");
        let mut facts = FactBase::new();
        let first = facts.assert_ordered(relation, smallvec::smallvec![Value::Integer(1)]);
        let removed = facts.assert_ordered(relation, smallvec::smallvec![Value::Integer(2)]);
        let third = facts.assert_ordered(relation, smallvec::smallvec![Value::Integer(3)]);
        let other = facts.assert_ordered(other_relation, SmallVec::new());
        assert_eq!(facts.first_relation_fact(relation), Some((first, 0)));
        assert_eq!(facts.fact_successor(first), Some((removed, 1)));
        assert_eq!(facts.fact_successor(removed), Some((third, 2)));
        assert_eq!(facts.fact_successor(third), None);
        assert!(facts.by_relation_chronology.is_empty());
        assert_eq!(
            facts.next_relation_fact_after(relation, None),
            Some((first, 0))
        );
        assert!(!facts.by_relation_chronology.contains_key(&other_relation));
        facts.retract(removed).unwrap();
        let replacement = facts.assert_ordered(relation, smallvec::smallvec![Value::Integer(2)]);
        assert_ne!(replacement, removed);
        assert_eq!(facts.fact_successor(removed), None);
        assert_eq!(facts.fact_successor(first), Some((third, 2)));
        assert_eq!(facts.fact_successor(third), Some((replacement, 4)));
        assert_eq!(facts.fact_successor(replacement), None);
        assert_eq!(
            removed.data().as_ffi() & u64::from(u32::MAX),
            replacement.data().as_ffi() & u64::from(u32::MAX)
        );
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(0)),
            Some((third, 2))
        );
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(2)),
            Some((replacement, 4))
        );
        assert_eq!(facts.next_relation_fact_after(relation, Some(4)), None);
        let appended = facts.assert_ordered(relation, SmallVec::new());
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(4)),
            Some((appended, 5))
        );
        assert_eq!(
            facts.next_relation_fact_after(other_relation, None),
            Some((other, 3))
        );
    }

    #[test]
    fn relation_chronology_keeps_empty_cache_and_rebuilds_after_restore_or_reset() {
        let mut symbols = SymbolTable::new();
        let relation = Relation::intern(&mut symbols, "item");
        let mut facts = FactBase::new();
        assert_eq!(facts.next_relation_fact_after(relation, None), None);
        assert!(facts.by_relation_chronology[&relation].is_empty());
        let first = facts.assert_ordered(relation, SmallVec::new());
        facts.retract(first).unwrap();
        assert!(facts.by_relation_chronology[&relation].is_empty());
        let second = facts.assert_ordered(relation, SmallVec::new());
        let third = facts.assert_ordered(relation, smallvec::smallvec![Value::Integer(1)]);
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(0)),
            Some((second, 1))
        );
        // Serde omits this derived cache; the primary relation index rebuilds it.
        facts.by_relation_chronology.clear();
        assert_eq!(
            facts.next_relation_fact_after(relation, None),
            Some((second, 1))
        );
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(1)),
            Some((third, 2))
        );
        facts.retract(second).unwrap();
        let fourth = facts.assert_ordered(relation, SmallVec::new());
        assert_eq!(
            facts.next_relation_fact_after(relation, None),
            Some((third, 2))
        );
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(2)),
            Some((fourth, 3))
        );
        facts = FactBase::new();
        assert!(facts.by_relation_chronology.is_empty());
        let reset = facts.assert_ordered(relation, SmallVec::new());
        assert_eq!(
            facts.next_relation_fact_after(relation, None),
            Some((reset, 0))
        );
    }

    #[test]
    fn relation_chronology_is_sparse_and_separates_symbol_pools() {
        let mut symbols = SymbolTable::new();
        for index in 0..1000 {
            symbols
                .intern_symbol(&format!("unrelated-{index}"), StringEncoding::Ascii)
                .unwrap();
        }
        let ascii = Relation::intern(&mut symbols, "ascii");
        let unicode = Relation::of_main(
            symbols
                .intern_symbol("élément", StringEncoding::Utf8)
                .unwrap(),
        );
        let mut facts = FactBase::new();
        let first = facts.assert_ordered(ascii, SmallVec::new());
        let second = facts.assert_ordered(unicode, SmallVec::new());
        assert_eq!(
            facts.next_relation_fact_after(ascii, None),
            Some((first, 0))
        );
        assert_eq!(facts.by_relation_chronology.len(), 1);
        assert_eq!(
            facts.next_relation_fact_after(unicode, None),
            Some((second, 1))
        );
        assert_eq!(facts.by_relation_chronology.len(), 2);
    }

    #[test]
    fn relation_chronology_duplicate_suppression_and_timestamp_exhaustion_are_stable() {
        let mut symbols = SymbolTable::new();
        let relation = Relation::intern(&mut symbols, "item");
        let mut facts = FactBase::new();
        let fact = Fact::Ordered(OrderedFact {
            relation,
            fields: SmallVec::new(),
        });
        let FactInsertionResult::Inserted(first) = facts.assert_fact(fact.clone(), false) else {
            panic!("first insert");
        };
        assert_eq!(
            facts.next_relation_fact_after(relation, None),
            Some((first, 0))
        );
        assert_eq!(
            facts.assert_fact(fact.clone(), false),
            FactInsertionResult::Duplicate(first)
        );
        assert_eq!(facts.next_relation_fact_after(relation, Some(0)), None);
        facts.next_timestamp = Timestamp::new(u64::MAX - 1);
        let last = facts.try_assert_distinct_fact(fact.clone()).unwrap();
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(0)),
            Some((last, u64::MAX - 1))
        );
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(u64::MAX - 1)),
            None
        );
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(u64::MAX)),
            None
        );
        assert!(facts.try_assert_fact(fact, true).is_err());
        facts.retract(first).unwrap();
        assert_eq!(
            facts.next_relation_fact_after(relation, None),
            Some((last, u64::MAX - 1))
        );
        facts.retract(last).unwrap();
        assert_eq!(facts.next_relation_fact_after(relation, None), None);
    }

    #[test]
    fn template_chronology_skips_retractions_and_observes_reused_slots_and_appends() {
        use slotmap::Key;

        let mut templates: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template = templates.insert(());
        let other_template = templates.insert(());
        let mut fb = FactBase::new();
        let first = fb.assert_template(template, Box::new([Value::Integer(10)]));
        let removed = fb.assert_template(template, Box::new([Value::Integer(20)]));
        let third = fb.assert_template(template, Box::new([Value::Integer(30)]));
        let other = fb.assert_template(other_template, Box::new([]));

        assert!(fb.by_template_chronology.is_empty());
        assert_eq!(
            fb.next_template_fact_after(template, None),
            Some((first, 0))
        );
        assert!(!fb.by_template_chronology.contains_key(&other_template));
        assert_eq!(fb.retract(removed).unwrap().id, removed);
        let replacement = fb.assert_template(template, Box::new([Value::Integer(20)]));
        assert_ne!(removed, replacement);
        // The low word is the storage slot; the generation in the high word
        // must not make a replacement inherit its predecessor's chronology.
        assert_eq!(
            removed.data().as_ffi() & u64::from(u32::MAX),
            replacement.data().as_ffi() & u64::from(u32::MAX)
        );
        assert_eq!(
            fb.next_template_fact_after(template, Some(0)),
            Some((third, 2))
        );
        assert_eq!(
            fb.next_template_fact_after(template, Some(2)),
            Some((replacement, 4))
        );
        assert_eq!(fb.next_template_fact_after(template, Some(4)), None);

        let appended = fb.assert_template(template, Box::new([Value::Integer(40)]));
        assert_eq!(
            fb.next_template_fact_after(template, Some(4)),
            Some((appended, 5))
        );
        assert_eq!(
            fb.next_template_fact_after(other_template, None),
            Some((other, 3))
        );
        assert!(fb.get(removed).is_none());
    }

    #[test]
    fn empty_template_chronology_stays_initialized_across_retraction_and_append() {
        let mut templates: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template = templates.insert(());
        let mut fb = FactBase::new();

        assert_eq!(fb.next_template_fact_after(template, None), None);
        assert!(fb.by_template_chronology[&template].is_empty());
        let first = fb.assert_template(template, Box::new([]));
        assert_eq!(fb.by_template_chronology[&template].len(), 1);
        assert_eq!(
            fb.next_template_fact_after(template, None),
            Some((first, 0))
        );
        fb.retract(first).unwrap();
        assert!(fb.by_template_chronology[&template].is_empty());
        assert_eq!(fb.next_template_fact_after(template, Some(0)), None);
        let second = fb.assert_template(template, Box::new([]));
        assert_eq!(fb.by_template_chronology[&template].len(), 1);
        assert_eq!(
            fb.next_template_fact_after(template, Some(0)),
            Some((second, 1))
        );
    }

    #[test]
    fn template_chronology_rebuilds_from_live_assertion_order_after_slot_reuse() {
        let mut templates: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template = templates.insert(());
        let mut fb = FactBase::new();
        let removed = fb.assert_template(template, Box::new([]));
        let survivor = fb.assert_template(template, Box::new([]));
        fb.retract(removed).unwrap();
        let replacement = fb.assert_template(template, Box::new([]));
        assert_eq!(
            fb.next_template_fact_after(template, None),
            Some((survivor, 1))
        );
        assert_eq!(
            fb.next_template_fact_after(template, Some(1)),
            Some((replacement, 2))
        );

        // Deserialization omits this cache. Exercise the same rebuild path
        // after the cache has already seen additional assertions and removals.
        let appended = fb.assert_template(template, Box::new([]));
        fb.retract(replacement).unwrap();
        fb.by_template_chronology.clear();
        assert_eq!(
            fb.next_template_fact_after(template, None),
            Some((survivor, 1))
        );
        assert_eq!(
            fb.next_template_fact_after(template, Some(1)),
            Some((appended, 3))
        );
        assert_eq!(fb.next_template_fact_after(template, Some(3)), None);
        let after_rebuild = fb.assert_template(template, Box::new([]));
        fb.retract(survivor).unwrap();
        assert_eq!(
            fb.next_template_fact_after(template, None),
            Some((appended, 3))
        );
        assert_eq!(
            fb.next_template_fact_after(template, Some(3)),
            Some((after_rebuild, 4))
        );
    }

    #[test]
    fn template_chronology_keeps_template_generations_separate() {
        let mut templates: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let old_template = templates.insert(());
        let mut fb = FactBase::new();
        let old_fact = fb.assert_template(old_template, Box::new([]));
        assert_eq!(
            fb.next_template_fact_after(old_template, None),
            Some((old_fact, 0))
        );
        fb.retract(old_fact).unwrap();
        templates.remove(old_template).unwrap();
        let new_template = templates.insert(());
        assert_ne!(old_template, new_template);
        let new_fact = fb.assert_template(new_template, Box::new([]));

        assert_eq!(fb.next_template_fact_after(old_template, None), None);
        assert_eq!(
            fb.next_template_fact_after(new_template, None),
            Some((new_fact, 1))
        );

        // Engine reset replaces the fact base; no derived index or cursor can
        // preserve assertions from the preceding chronology.
        fb = FactBase::new();
        assert_eq!(fb.next_template_fact_after(new_template, None), None);
        let reset_fact = fb.assert_template(new_template, Box::new([]));
        assert_eq!(
            fb.next_template_fact_after(new_template, None),
            Some((reset_fact, 0))
        );
    }

    #[test]
    fn distinct_insert_stays_separate_and_keeps_the_duplicate_index() {
        let mut templates: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template = templates.insert(());
        let mut fb = FactBase::new();
        let fact = Fact::Template(TemplateFact {
            template_id: template,
            slots: Box::new([]),
        });
        let FactInsertionResult::Inserted(host) = fb.assert_fact(fact.clone(), false) else {
            panic!("first assertion must insert");
        };
        let distinct = fb.try_assert_distinct_fact(fact.clone()).unwrap();
        assert_ne!(host, distinct);
        assert!(fb.by_structural_fingerprint.is_some());
        assert_eq!(
            fb.assert_fact(fact.clone(), false),
            FactInsertionResult::Duplicate(host)
        );
        fb.retract(host).unwrap();
        assert_eq!(
            fb.assert_fact(fact, false),
            FactInsertionResult::Duplicate(distinct)
        );
    }

    #[test]
    fn template_chronology_duplicate_rejection_does_not_advance_the_cursor() {
        let mut templates: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template = templates.insert(());
        let mut fb = FactBase::new();
        let fact = Fact::Template(TemplateFact {
            template_id: template,
            slots: Box::new([Value::Integer(10)]),
        });
        let FactInsertionResult::Inserted(first) = fb.assert_fact(fact.clone(), false) else {
            panic!("first assertion must insert");
        };
        assert_eq!(
            fb.next_template_fact_after(template, None),
            Some((first, 0))
        );
        assert_eq!(
            fb.assert_fact(fact.clone(), false),
            FactInsertionResult::Duplicate(first)
        );
        assert_eq!(fb.next_template_fact_after(template, Some(0)), None);
        let FactInsertionResult::Inserted(second) = fb.assert_fact(fact, true) else {
            panic!("duplicates are enabled");
        };
        assert_eq!(
            fb.next_template_fact_after(template, Some(0)),
            Some((second, 1))
        );
        fb.retract(first).unwrap();
        assert_eq!(
            fb.next_template_fact_after(template, None),
            Some((second, 1))
        );
    }

    #[test]
    fn template_chronology_handles_exhausted_timestamps_without_wrapping() {
        let mut templates: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template = templates.insert(());
        let mut fb = FactBase::new();
        assert_eq!(fb.next_template_fact_after(template, Some(u64::MAX)), None);
        fb.next_timestamp = Timestamp::new(u64::MAX - 1);
        let last = fb.assert_template(template, Box::new([]));
        assert_eq!(
            fb.next_template_fact_after(template, None),
            Some((last, u64::MAX - 1))
        );
        assert_eq!(
            fb.next_template_fact_after(template, Some(u64::MAX - 1)),
            None
        );
        assert_eq!(fb.next_template_fact_after(template, Some(u64::MAX)), None);
        assert!(fb
            .try_assert_fact(
                Fact::Template(TemplateFact {
                    template_id: template,
                    slots: Box::new([]),
                }),
                true
            )
            .is_err());
        assert_eq!(
            fb.next_template_fact_after(template, None),
            Some((last, u64::MAX - 1))
        );
        fb.retract(last).unwrap();
        assert_eq!(fb.next_template_fact_after(template, None), None);
    }

    #[test]
    fn iter_all_facts() {
        let mut table = SymbolTable::new();
        let mut fb = FactBase::new();
        let rel = Relation::intern(&mut table, "test");

        let id1 = fb.assert_ordered(rel, smallvec::smallvec![]);
        let id2 = fb.assert_ordered(rel, smallvec::smallvec![]);

        let all: Vec<_> = fb.iter().map(|(id, _)| id).collect();
        assert_eq!(all.len(), 2);
        assert!(all.contains(&id1));
        assert!(all.contains(&id2));
    }

    #[test]
    fn query_nonexistent_relation_returns_empty() {
        let mut table = SymbolTable::new();
        let fb = FactBase::new();
        let rel = Relation::intern(&mut table, "nonexistent");
        let facts: Vec<_> = fb.facts_by_relation(rel).collect();
        assert!(facts.is_empty());
    }

    #[test]
    fn query_nonexistent_template_returns_empty() {
        // Create a distinct template ID using a temporary SlotMap
        let mut temp: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template_id = temp.insert(());

        let fb = FactBase::new();
        let facts: Vec<_> = fb.facts_by_template(template_id).collect();
        assert!(facts.is_empty());
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use crate::symbol::SymbolTable;
    use crate::StringEncoding;
    use proptest::prelude::*;
    use rustc_hash::FxHashSet as HashSet;

    // Operation model for generating arbitrary sequences of FactBase mutations.
    #[derive(Clone, Debug)]
    enum Op {
        AssertOrdered {
            relation_idx: usize,
            field_count: usize,
        },
        AssertTemplate {
            template_idx: usize,
        },
        Retract {
            idx: usize,
        },
    }

    fn op_strategy(n_relations: usize, n_templates: usize) -> impl Strategy<Value = Op> {
        prop_oneof![
            (0..n_relations, 0usize..=4).prop_map(|(r, f)| Op::AssertOrdered {
                relation_idx: r,
                field_count: f,
            }),
            (0..n_templates).prop_map(|t| Op::AssertTemplate { template_idx: t }),
            any::<usize>().prop_map(|idx| Op::Retract { idx }),
        ]
    }

    fn scenario_strategy() -> impl Strategy<Value = (usize, usize, Vec<Op>)> {
        (3usize..=5, 2usize..=3).prop_flat_map(|(n_rel, n_tmpl)| {
            let ops = prop::collection::vec(op_strategy(n_rel, n_tmpl), 0..200);
            (Just(n_rel), Just(n_tmpl), ops)
        })
    }

    // Shadow model tracking expected state independently of FactBase.
    #[derive(Clone, Debug)]
    enum FactKind {
        Ordered { relation_idx: usize },
        Template { template_idx: usize },
    }

    struct Model {
        live: HashMap<FactId, FactKind>,
        timestamps: Vec<Timestamp>,
    }

    impl Model {
        fn new() -> Self {
            Self {
                live: HashMap::default(),
                timestamps: Vec::new(),
            }
        }

        fn ids_for_relation(&self, rel_idx: usize) -> HashSet<FactId> {
            self.live
                .iter()
                .filter_map(|(id, kind)| match kind {
                    FactKind::Ordered { relation_idx } if *relation_idx == rel_idx => Some(*id),
                    _ => None,
                })
                .collect()
        }

        fn ids_for_template(&self, tmpl_idx: usize) -> HashSet<FactId> {
            self.live
                .iter()
                .filter_map(|(id, kind)| match kind {
                    FactKind::Template { template_idx } if *template_idx == tmpl_idx => Some(*id),
                    _ => None,
                })
                .collect()
        }
    }

    /// Every two of them have one name, in two modules.
    fn relations(table: &mut SymbolTable, count: usize) -> Vec<Relation> {
        let relation = |index: usize| Relation {
            name: table
                .intern_symbol(&format!("rel{}", index / 2), StringEncoding::Ascii)
                .unwrap(),
            module: ModuleId(u32::from(index % 2 == 1)),
        };
        (0..count).map(relation).collect()
    }

    fn run_scenario(
        n_relations: usize,
        n_templates: usize,
        ops: &[Op],
    ) -> (FactBase, Model, Vec<Relation>, Vec<TemplateId>, Vec<FactId>) {
        let mut table = SymbolTable::new();
        let relations = relations(&mut table, n_relations);
        let mut tmpl_map: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template_ids: Vec<TemplateId> = (0..n_templates).map(|_| tmpl_map.insert(())).collect();

        let mut fb = FactBase::new();
        let mut model = Model::new();
        let mut live_ids: Vec<FactId> = Vec::new();

        for op in ops {
            match op {
                Op::AssertOrdered {
                    relation_idx,
                    field_count,
                } => {
                    let rel = relations[*relation_idx];
                    let fields: smallvec::SmallVec<[Value; 8]> = (0..*field_count)
                        .map(|i| {
                            #[allow(clippy::cast_possible_wrap)]
                            Value::Integer(i as i64)
                        })
                        .collect();
                    let id = fb.assert_ordered(rel, fields);
                    let ts = fb.get(id).unwrap().timestamp;
                    model.live.insert(
                        id,
                        FactKind::Ordered {
                            relation_idx: *relation_idx,
                        },
                    );
                    model.timestamps.push(ts);
                    live_ids.push(id);
                }
                Op::AssertTemplate { template_idx } => {
                    let tid = template_ids[*template_idx];
                    let id = fb.assert_template(tid, Box::new([]));
                    let ts = fb.get(id).unwrap().timestamp;
                    model.live.insert(
                        id,
                        FactKind::Template {
                            template_idx: *template_idx,
                        },
                    );
                    model.timestamps.push(ts);
                    live_ids.push(id);
                }
                Op::Retract { idx } => {
                    if live_ids.is_empty() {
                        continue;
                    }
                    let pick = idx % live_ids.len();
                    let id = live_ids.swap_remove(pick);
                    fb.retract(id);
                    model.live.remove(&id);
                }
            }
        }

        (fb, model, relations, template_ids, live_ids)
    }

    proptest! {
        #[test]
        fn member_walks_follow_timestamps_after_each_edit(
            ops in prop::collection::vec((0_u8..8, 0_usize..4, any::<usize>()), 1..100)
        ) {
            let mut table = SymbolTable::new();
            let relations = relations(&mut table, 2);
            let mut templates: SlotMap<TemplateId, ()> = SlotMap::with_key();
            let templates = [templates.insert(()), templates.insert(())];
            let mut facts = FactBase::new();
            let mut live = Vec::new();
            let mut removed = None;
            for (op, target, choice) in ops {
                if op < 5 {
                    let value = Value::Integer(i64::try_from(choice % 3).unwrap());
                    let fact = if target < 2 {
                        Fact::Ordered(OrderedFact {
                            relation: relations[target],
                            fields: smallvec::smallvec![value],
                        })
                    } else {
                        Fact::Template(TemplateFact {
                            template_id: templates[target - 2],
                            slots: Box::new([value]),
                        })
                    };
                    let duplicates = op < 2;
                    let before = facts.len();
                    match facts.assert_fact(fact, duplicates) {
                        FactInsertionResult::Inserted(id) => live.push(id),
                        FactInsertionResult::Duplicate(id) => {
                            prop_assert!(!duplicates && live.contains(&id));
                            prop_assert_eq!(before, facts.len());
                        }
                    }
                } else if !live.is_empty() {
                    let count = if op == 7 { live.len() } else { 1 };
                    for _ in 0..count {
                        let id = live.swap_remove(choice % live.len());
                        prop_assert_eq!(facts.retract(id).unwrap().id, id);
                        removed = Some(id);
                    }
                }
                if let Some(id) = removed {
                    prop_assert!(facts.fact_successor(id).is_none());
                }
                for group in 0..4 {
                    let mut expected: Vec<_> = facts.iter().filter_map(|(id, entry)| {
                        let matches = match &entry.fact {
                            Fact::Ordered(fact) => group < 2 && fact.relation == relations[group],
                            Fact::Template(fact) => group >= 2 && fact.template_id == templates[group - 2],
                        };
                        matches.then_some((id, entry.timestamp.get()))
                    }).collect();
                    expected.sort_unstable_by_key(|&(_, timestamp)| timestamp);
                    let (mut next, members) = if group < 2 {
                        let key = relations[group];
                        (facts.first_relation_fact(key), facts.facts_by_relation(key).collect::<Vec<_>>())
                    } else {
                        let key = templates[group - 2];
                        (facts.first_template_fact(key), facts.facts_by_template(key).collect::<Vec<_>>())
                    };
                    prop_assert_eq!(members.len(), expected.len());
                    for (id, (expected_id, timestamp)) in members.into_iter().zip(expected) {
                        prop_assert_eq!(id, expected_id);
                        prop_assert_eq!(next, Some((id, timestamp)));
                        next = facts.fact_successor(id);
                    }
                    prop_assert!(next.is_none());
                }
            }
            prop_assert!(facts.by_template_chronology.is_empty());
            prop_assert!(facts.by_relation_chronology.is_empty());
        }

        // Invariant 1: Timestamps are strictly monotonic across assertions,
        // even when retractions occur between them.
        #[test]
        fn timestamps_are_strictly_monotonic_across_retractions(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let mut table = SymbolTable::new();
            let relations = relations(&mut table, n_relations);
            let mut tmpl_map: SlotMap<TemplateId, ()> = SlotMap::with_key();
            let template_ids: Vec<TemplateId> =
                (0..n_templates).map(|_| tmpl_map.insert(())).collect();

            let mut fb = FactBase::new();
            let mut live_ids: Vec<FactId> = Vec::new();
            let mut last_ts: Option<Timestamp> = None;

            for op in &ops {
                match op {
                    Op::AssertOrdered { relation_idx, field_count } => {
                        let fields: smallvec::SmallVec<[Value; 8]> =
                            (0..*field_count).map(|i| {
                                #[allow(clippy::cast_possible_wrap)]
                                Value::Integer(i as i64)
                            }).collect();
                        let id = fb.assert_ordered(relations[*relation_idx], fields);
                        let ts = fb.get(id).unwrap().timestamp;
                        if let Some(prev) = last_ts {
                            prop_assert!(ts > prev, "timestamp did not advance: prev={prev:?}, current={ts:?}");
                        }
                        last_ts = Some(ts);
                        live_ids.push(id);
                    }
                    Op::AssertTemplate { template_idx } => {
                        let id = fb.assert_template(template_ids[*template_idx], Box::new([]));
                        let ts = fb.get(id).unwrap().timestamp;
                        if let Some(prev) = last_ts {
                            prop_assert!(ts > prev, "timestamp did not advance: prev={prev:?}, current={ts:?}");
                        }
                        last_ts = Some(ts);
                        live_ids.push(id);
                    }
                    Op::Retract { idx } => {
                        if live_ids.is_empty() { continue; }
                        let pick = idx % live_ids.len();
                        let id = live_ids.swap_remove(pick);
                        fb.retract(id);
                    }
                }
            }
        }

        // Invariant 2: Relation index consistency across multiple relations.
        #[test]
        fn relation_index_consistent_across_multiple_relations(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let (fb, model, relations, _tmpl, _live) =
                run_scenario(n_relations, n_templates, &ops);

            for (rel_idx, &rel) in relations.iter().enumerate() {
                let actual: HashSet<FactId> = fb.iter()
                    .filter_map(|(id, entry)| match &entry.fact {
                        Fact::Ordered(o) if o.relation == rel => Some(id),
                        _ => None,
                    })
                    .collect();
                let indexed: HashSet<FactId> = fb.facts_by_relation(rel).collect();
                let expected = model.ids_for_relation(rel_idx);

                prop_assert_eq!(&indexed, &actual,
                    "relation index for rel{} disagrees with primary storage", rel_idx);
                prop_assert_eq!(&actual, &expected,
                    "primary storage for rel{} disagrees with shadow model", rel_idx);
            }
        }

        // Invariant 3: Template index consistency across multiple templates.
        #[test]
        fn template_index_consistent_across_multiple_templates(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let (fb, model, _rels, template_ids, _live) =
                run_scenario(n_relations, n_templates, &ops);

            for (tmpl_idx, &tid) in template_ids.iter().enumerate() {
                let actual: HashSet<FactId> = fb.iter()
                    .filter_map(|(id, entry)| match &entry.fact {
                        Fact::Template(t) if t.template_id == tid => Some(id),
                        _ => None,
                    })
                    .collect();
                let indexed: HashSet<FactId> = fb.facts_by_template(tid).collect();
                let expected = model.ids_for_template(tmpl_idx);

                prop_assert_eq!(&indexed, &actual,
                    "template index for template{} disagrees with primary storage", tmpl_idx);
                prop_assert_eq!(&actual, &expected,
                    "primary storage for template{} disagrees with shadow model", tmpl_idx);
            }
        }

        // Invariant 4: len() == iter().count() after every operation.
        #[test]
        fn len_consistent_with_iter_after_every_operation(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let mut table = SymbolTable::new();
            let relations = relations(&mut table, n_relations);
            let mut tmpl_map: SlotMap<TemplateId, ()> = SlotMap::with_key();
            let template_ids: Vec<TemplateId> =
                (0..n_templates).map(|_| tmpl_map.insert(())).collect();

            let mut fb = FactBase::new();
            let mut live_ids: Vec<FactId> = Vec::new();

            for op in &ops {
                match op {
                    Op::AssertOrdered { relation_idx, field_count } => {
                        let fields: smallvec::SmallVec<[Value; 8]> =
                            (0..*field_count).map(|i| {
                                #[allow(clippy::cast_possible_wrap)]
                                Value::Integer(i as i64)
                            }).collect();
                        let id = fb.assert_ordered(relations[*relation_idx], fields);
                        live_ids.push(id);
                    }
                    Op::AssertTemplate { template_idx } => {
                        let id = fb.assert_template(template_ids[*template_idx], Box::new([]));
                        live_ids.push(id);
                    }
                    Op::Retract { idx } => {
                        if live_ids.is_empty() { continue; }
                        let pick = idx % live_ids.len();
                        let id = live_ids.swap_remove(pick);
                        fb.retract(id);
                    }
                }
                let iter_count = fb.iter().count();
                prop_assert_eq!(fb.len(), iter_count,
                    "len()={} but iter().count()={}", fb.len(), iter_count);
            }
        }

        // Invariant 5: get() roundtrip for every asserted fact, and retracted
        // facts become unreachable.
        #[test]
        fn get_roundtrip_for_every_asserted_fact(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let mut table = SymbolTable::new();
            let relations = relations(&mut table, n_relations);
            let mut tmpl_map: SlotMap<TemplateId, ()> = SlotMap::with_key();
            let template_ids: Vec<TemplateId> =
                (0..n_templates).map(|_| tmpl_map.insert(())).collect();

            let mut fb = FactBase::new();
            let mut live_ids: Vec<FactId> = Vec::new();
            let mut retracted_ids: Vec<FactId> = Vec::new();

            for op in &ops {
                match op {
                    Op::AssertOrdered { relation_idx, field_count } => {
                        let fields: smallvec::SmallVec<[Value; 8]> =
                            (0..*field_count).map(|i| {
                                #[allow(clippy::cast_possible_wrap)]
                                Value::Integer(i as i64)
                            }).collect();
                        let id = fb.assert_ordered(relations[*relation_idx], fields);
                        let entry = fb.get(id);
                        prop_assert!(entry.is_some(), "get() returned None right after assert_ordered");
                        prop_assert_eq!(entry.unwrap().id, id);
                        live_ids.push(id);
                    }
                    Op::AssertTemplate { template_idx } => {
                        let id = fb.assert_template(template_ids[*template_idx], Box::new([]));
                        let entry = fb.get(id);
                        prop_assert!(entry.is_some(), "get() returned None right after assert_template");
                        prop_assert_eq!(entry.unwrap().id, id);
                        live_ids.push(id);
                    }
                    Op::Retract { idx } => {
                        if live_ids.is_empty() { continue; }
                        let pick = idx % live_ids.len();
                        let id = live_ids.swap_remove(pick);
                        fb.retract(id);
                        retracted_ids.push(id);
                    }
                }
            }

            for id in &retracted_ids {
                prop_assert!(fb.get(*id).is_none(), "get() returned Some for a retracted FactId");
            }
            for id in &live_ids {
                let entry = fb.get(*id);
                prop_assert!(entry.is_some(), "get() returned None for a live FactId");
                prop_assert_eq!(entry.unwrap().id, *id);
            }
        }

        // Invariant 6: Retract idempotency — retracting a non-existent ID
        // returns None and doesn't change len().
        #[test]
        fn retract_idempotent_on_already_retracted_ids(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let (mut fb, _model, _rels, _tmpl, live_ids) =
                run_scenario(n_relations, n_templates, &ops);

            for &id in &live_ids {
                let before_len = fb.len();
                let first = fb.retract(id);
                prop_assert!(first.is_some());
                prop_assert_eq!(fb.len(), before_len - 1);

                let second = fb.retract(id);
                prop_assert!(second.is_none(), "second retract returned Some");
                prop_assert_eq!(fb.len(), before_len - 1, "len changed after idempotent retract");
            }
        }

        // Invariant 7: Empty index pruning — when all facts for a relation/template
        // are retracted, the index entry is removed.
        #[test]
        fn index_entries_pruned_when_all_facts_retracted(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let (fb, model, relations, template_ids, _live) =
                run_scenario(n_relations, n_templates, &ops);

            for (rel_idx, &rel) in relations.iter().enumerate() {
                let model_set = model.ids_for_relation(rel_idx);
                if model_set.is_empty() {
                    prop_assert!(!fb.by_relation.contains_key(&rel),
                        "by_relation still has entry for rel{rel_idx} with no live facts");
                } else {
                    prop_assert!(fb.by_relation.contains_key(&rel),
                        "by_relation missing entry for rel{rel_idx} that has live facts");
                }
            }

            for (tmpl_idx, &tid) in template_ids.iter().enumerate() {
                let model_set = model.ids_for_template(tmpl_idx);
                if model_set.is_empty() {
                    prop_assert!(!fb.by_template.contains_key(&tid),
                        "by_template still has entry for template{tmpl_idx} with no live facts");
                } else {
                    prop_assert!(fb.by_template.contains_key(&tid),
                        "by_template missing entry for template{tmpl_idx} that has live facts");
                }
            }
        }

        // Invariant 8: Mixed ordered/template operations never cause
        // cross-contamination between the two index types.
        #[test]
        fn mixed_operations_keep_both_indices_consistent(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let (fb, _model, _rels, _tmpl, _live) =
                run_scenario(n_relations, n_templates, &ops);

            for (id, entry) in fb.iter() {
                match &entry.fact {
                    Fact::Ordered(o) => {
                        let in_rel = fb.facts_by_relation(o.relation).any(|key| key == id);
                        prop_assert!(in_rel, "ordered fact {id:?} absent from by_relation");
                        let in_tmpl = fb.by_template.keys().any(|&t| fb.facts_by_template(t).any(|key| key == id));
                        prop_assert!(!in_tmpl, "ordered fact {id:?} incorrectly in by_template");
                    }
                    Fact::Template(t) => {
                        let in_tmpl = fb.facts_by_template(t.template_id).any(|key| key == id);
                        prop_assert!(in_tmpl, "template fact {id:?} absent from by_template");
                        let in_rel = fb.by_relation.keys().any(|&r| fb.facts_by_relation(r).any(|key| key == id));
                        prop_assert!(!in_rel, "template fact {id:?} incorrectly in by_relation");
                    }
                }
            }
        }

        // Invariant 9: All timestamps across live facts are unique.
        #[test]
        fn timestamps_are_unique_across_all_live_facts(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let (fb, _model, _rels, _tmpl, _live) =
                run_scenario(n_relations, n_templates, &ops);

            let mut seen: HashSet<u64> = HashSet::default();
            for (_id, entry) in fb.iter() {
                let raw = entry.timestamp.get();
                prop_assert!(seen.insert(raw), "duplicate timestamp {raw} found");
            }
        }

        // Invariant: Total index cardinality equals len().
        #[test]
        fn total_index_cardinality_equals_len(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let (fb, _model, _rels, _tmpl, _live) =
                run_scenario(n_relations, n_templates, &ops);

            let mut from_rel: HashSet<FactId> = HashSet::default();
            for &relation in fb.by_relation.keys() {
                from_rel.extend(fb.facts_by_relation(relation));
            }
            let mut from_tmpl: HashSet<FactId> = HashSet::default();
            for &template in fb.by_template.keys() {
                from_tmpl.extend(fb.facts_by_template(template));
            }

            let cross: HashSet<_> = from_rel.intersection(&from_tmpl).collect();
            prop_assert!(cross.is_empty(), "same FactId in both by_relation and by_template");

            let all_indexed: HashSet<FactId> = from_rel.union(&from_tmpl).copied().collect();
            let all_live: HashSet<FactId> = fb.iter().map(|(id, _)| id).collect();
            let live_len = all_live.len();
            prop_assert_eq!(all_indexed, all_live);
            prop_assert_eq!(live_len, fb.len());
        }

        // Assert-then-retract is a net no-op on len.
        #[test]
        fn assert_then_retract_is_net_noop_on_len(
            (n_relations, n_templates, ops) in scenario_strategy()
        ) {
            let (mut fb, _model, relations, template_ids, _live) =
                run_scenario(n_relations, n_templates, &ops);

            let baseline_len = fb.len();
            let rel = relations[0];
            let oid = fb.assert_ordered(rel, smallvec::smallvec![]);
            prop_assert_eq!(fb.len(), baseline_len + 1);
            fb.retract(oid);
            prop_assert_eq!(fb.len(), baseline_len);

            let tid = template_ids[0];
            let tmpl_id = fb.assert_template(tid, Box::new([]));
            prop_assert_eq!(fb.len(), baseline_len + 1);
            fb.retract(tmpl_id);
            prop_assert_eq!(fb.len(), baseline_len);
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
