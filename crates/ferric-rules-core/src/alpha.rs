//! Alpha network and alpha memory.
//!
//! The alpha network is the first stage of the Rete algorithm. It discriminates
//! facts by type (template or ordered relation) and applies constant tests.

use std::sync::{Arc, OnceLock};

use crate::ordered_set::OrderedSet;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use slotmap::SparseSecondaryMap;
use smallvec::SmallVec;

use crate::beta::RuleId;
use crate::binding::ValueRef;
use crate::comparison::{non_number, Comparison, ComparisonError, TestOutcome};
use crate::fact::{fields_hash, value_hash, Fact, FactBase, FactId, Relation, TemplateId};
use crate::pattern_walk::{WalkOwner, WalkPlan, WalkTree};
use crate::rete::INDEX_SCAN_THRESHOLD;
use crate::sequence::SequenceSource;
use crate::split_attempts::{SplitAttempts, UNLIMITED};
use crate::token::NodeId;
use crate::tracing_support::ferric_span;
use crate::value::{AtomKey, Value};

/// A simple way to reference a field in a fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SlotIndex {
    /// Ordered fact field by position (0-based). In a pattern with a
    /// [`SequencePattern`](crate::SequencePattern), the logical field of that plan, for
    /// a template as well.
    Ordered(usize),
    /// Template fact slot by position (0-based).
    Template(usize),
}

/// Which part of its facts an alpha memory indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum IndexedField {
    /// The value of a slot or an ordered field, to find equal ones.
    Slot(SlotIndex),
    /// The fields of an ordered fact or a multislot without the first `before` and the
    /// last `after`, to find equal multifields. The only multifield of a pattern has them.
    Between {
        source: SequenceSource,
        before: usize,
        after: usize,
    },
    /// The fields of a multislot, to find facts that have a value anywhere among them.
    Within(usize),
    /// The fields of an ordered fact from this one on, in the same way.
    From(usize),
}

impl IndexedField {
    /// Whether this is a multifield or a part of one, so that looking at it takes time for
    /// each field.
    pub(crate) fn is_part(self) -> bool {
        !matches!(self, Self::Slot(_))
    }
}

impl From<SlotIndex> for IndexedField {
    fn from(slot: SlotIndex) -> Self {
        Self::Slot(slot)
    }
}

/// Alpha entry type: identifies facts by their type (template or ordered relation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AlphaEntryType {
    Template(TemplateId),
    OrderedRelation(Relation),
}

impl AlphaEntryType {
    pub(crate) fn of(fact: &Fact) -> Self {
        match fact {
            Fact::Ordered(ordered) => Self::OrderedRelation(ordered.relation),
            Fact::Template(template) => Self::Template(template.template_id),
        }
    }
}

/// Unique identifier for an alpha memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AlphaMemoryId(pub u32);

/// A constant test applied to a fact or one of its slots.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ConstantTest {
    /// Slot inspected by value tests; ignored by ordered field-count tests.
    pub slot: SlotIndex,
    pub test_type: ConstantTestType,
}

/// The type of constant test to perform.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ConstantTestType {
    Equal(AtomKey),
    NotEqual(AtomKey),
    /// Disjunctive equality: slot value must equal any one of the keys.
    EqualAny(Vec<AtomKey>),
    /// The slot value compared with an atom key.
    Compare(Comparison, AtomKey),
    /// Slot equality: current slot value must equal another slot value.
    EqualSlot(SlotIndex),
    /// Slot inequality: current slot value must not equal another slot value.
    NotEqualSlot(SlotIndex),
    /// The slot value compared with another slot value.
    CompareSlot(Comparison, SlotIndex),
    /// Ordered fact cardinality, independent of any individual slot.
    /// An absent maximum permits a variable-length multifield match.
    OrderedFieldCount {
        min: usize,
        max: Option<usize>,
    },
    /// Some split of the fact passes the sequence plan's constant tests.
    /// The compiler ends the alpha path of a sequence pattern with this, so
    /// joins only enumerate the splits of facts that can match.
    Sequence(Box<crate::sequence::SequencePattern>),
    /// Disjunction of conjunctions of field tests. An empty branch accepts any
    /// existing field; an empty disjunction never matches.
    Any(Vec<Vec<ConstantTest>>),
}

impl ConstantTest {
    /// Whether the test is an error for some values.
    #[must_use]
    pub fn can_err(&self) -> bool {
        let mut pending = vec![self];
        while let Some(test) = pending.pop() {
            match &test.test_type {
                ConstantTestType::Compare(comparison, _)
                | ConstantTestType::CompareSlot(comparison, _)
                    if comparison.can_err() =>
                {
                    return true;
                }
                ConstantTestType::Any(branches) => pending.extend(branches.iter().flatten()),
                _ => {}
            }
        }
        false
    }
}

/// Number of test nodes, including nested disjunctions and empty branches.
/// Count iteratively so validation can reject deeply nested input safely.
#[must_use]
pub fn constant_test_count(tests: &[ConstantTest]) -> usize {
    let mut pending: Vec<_> = tests.iter().collect();
    let mut count = 0_usize;
    while let Some(test) = pending.pop() {
        count = count.saturating_add(1);
        if let ConstantTestType::Any(branches) = &test.test_type {
            for branch in branches {
                count = count.saturating_add(usize::from(branch.is_empty()));
                pending.extend(branch);
            }
        }
    }
    count
}

/// An alpha network node.
///
/// Entry nodes discriminate by fact type; constant test nodes apply tests to slots.
/// Nodes may have an attached alpha memory that stores matching facts.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AlphaNode {
    Entry {
        entry_type: AlphaEntryType,
        children: Vec<NodeId>,
        memory: Option<AlphaMemoryId>,
    },
    ConstantTest {
        test: ConstantTest,
        children: Vec<NodeId>,
        memory: Option<AlphaMemoryId>,
    },
    /// A [walked pattern](crate::pattern_walk), below the entry of its relation.
    /// The walk fills its memory, not propagation.
    Walk { memory: Option<AlphaMemoryId> },
}

/// What an alpha memory knows about the walked pattern that fills it.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct WalkedPattern {
    pub(crate) plan: Arc<WalkPlan>,
    /// The rules that use the pattern. The first one evaluates its expressions.
    pub(crate) owners: Vec<WalkOwner>,
    /// The splits of each fact that a sequence pattern has accepted, in the
    /// order of the walk.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) splits: HashMap<FactId, AcceptedSplits>,
}

/// The capture lengths of several splits of one fact.
pub(crate) type AcceptedSplits = SmallVec<[SmallVec<[usize; 2]>; 1]>;

impl AlphaNode {
    #[must_use]
    pub(crate) fn memory(&self) -> Option<AlphaMemoryId> {
        match self {
            Self::Entry { memory, .. }
            | Self::ConstantTest { memory, .. }
            | Self::Walk { memory } => *memory,
        }
    }

    fn memory_mut(&mut self) -> &mut Option<AlphaMemoryId> {
        match self {
            Self::Entry { memory, .. }
            | Self::ConstantTest { memory, .. }
            | Self::Walk { memory } => memory,
        }
    }

    #[must_use]
    pub(crate) fn children(&self) -> &[NodeId] {
        match self {
            Self::Entry { children, .. } | Self::ConstantTest { children, .. } => children,
            Self::Walk { .. } => &[],
        }
    }

    fn children_mut(&mut self) -> Option<&mut Vec<NodeId>> {
        match self {
            Self::Entry { children, .. } | Self::ConstantTest { children, .. } => Some(children),
            Self::Walk { .. } => None,
        }
    }
}

/// An index of an alpha memory: the facts by the hash of a value that they have.
pub(crate) type FactsByHash = HashMap<u64, OrderedSet<FactId>>;

type Indexes = HashMap<IndexedField, FactsByHash>;

/// Alpha memory: stores facts that match a particular alpha network path.
///
/// Maintains a set of facts and optional slot indices for efficient lookup
/// by slot value.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AlphaMemory {
    pub id: AlphaMemoryId,
    pub(crate) facts: OrderedSet<FactId>,
    /// The facts filed for each slot or field of `indexed_slots`. A fact is under the hash
    /// of its value and not under the value, so whoever takes a fact from here has to
    /// compare it.
    ///
    /// The index follows from the facts and can take more room than they do. Snapshots
    /// leave it out, and [`ReteNetwork::restore`](crate::ReteNetwork::restore) makes it anew.
    #[cfg_attr(feature = "serde", serde(skip))]
    slot_indices: Indexes,
    /// The same for the parts of multifields in `indexed_slots`. To file a fact takes as
    /// long as to look through it. So the first search that would look through many facts
    /// makes these indexes, and they go when few facts are left.
    #[cfg_attr(feature = "serde", serde(skip))]
    part_indices: OnceLock<Indexes>,
    /// Which slots are currently indexed.
    pub(crate) indexed_slots: SmallVec<[IndexedField; 4]>,
    /// Set if the memory belongs to a walked pattern.
    pub(crate) walk: Option<Box<WalkedPattern>>,
}

impl AlphaMemory {
    /// Create a new, empty alpha memory.
    #[must_use]
    pub fn new(id: AlphaMemoryId) -> Self {
        Self {
            id,
            facts: OrderedSet::default(),
            slot_indices: HashMap::default(),
            part_indices: OnceLock::new(),
            indexed_slots: SmallVec::new(),
            walk: None,
        }
    }

    /// Insert a fact into the memory.
    ///
    /// If the fact is already present, this is a no-op.
    /// Updates all indexes that there are.
    pub fn insert(&mut self, fact_id: FactId, fact: &Fact) {
        if !self.facts.insert(fact_id) {
            // Fact already present, no-op
            return;
        }

        for &slot in &self.indexed_slots {
            if let Some(indexes) = indexes_for(slot, &mut self.slot_indices, &mut self.part_indices)
            {
                file_fact(indexes, slot, fact_id, fact);
            }
        }
    }

    /// The indexes of parts, or those of slots, that these facts have to have.
    fn file_all<'f>(&self, parts: bool, fact: impl Fn(FactId) -> Option<&'f Fact>) -> Indexes {
        let mut indexes = HashMap::default();
        for &fact_id in &self.facts {
            let fact = fact(fact_id);
            debug_assert!(fact.is_some(), "a fact in an alpha memory is missing");
            for &slot in &self.indexed_slots {
                if let Some(fact) = fact.filter(|_| slot.is_part() == parts) {
                    file_fact(&mut indexes, slot, fact_id, fact);
                }
            }
        }
        indexes
    }

    /// Make the indexes of parts, unless they are there. `fact` has to know all facts of the
    /// memory, including one that is about to leave it.
    pub(crate) fn index_parts<'f>(&self, fact: impl Fn(FactId) -> Option<&'f Fact>) {
        self.part_indices.get_or_init(|| self.file_all(true, fact));
    }

    #[cfg(test)]
    pub(crate) fn has_part_indexes(&self) -> bool {
        self.part_indices.get().is_some()
    }

    /// Make the indexes that a snapshot leaves out, except for those that a search makes.
    pub(crate) fn rebuild_indexes(&mut self, fact_base: &FactBase) {
        self.slot_indices = self.file_all(false, |id| Some(&fact_base.get(id)?.fact));
    }

    /// Whether each index has the facts that it should have, in the order of the memory.
    pub(crate) fn has_exact_indexes(&self, fact_base: &FactBase) -> bool {
        let are_exact = |parts, actual: &Indexes| {
            let expected = self.file_all(parts, |id| Some(&fact_base.get(id)?.fact));
            actual.len() == expected.len()
                && actual.iter().all(|(slot, keys)| {
                    expected.get(slot).is_some_and(|expected| {
                        keys.len() == expected.len()
                            && keys.iter().all(|(key, facts)| {
                                let expected = expected.get(key);
                                expected.is_some_and(|expected| facts.iter().eq(expected.iter()))
                            })
                    })
                })
        };
        let parts = self.part_indices.get();
        are_exact(false, &self.slot_indices) && parts.map_or(true, |parts| are_exact(true, parts))
    }

    /// Remove a fact from the memory.
    ///
    /// Updates all slot indices and prunes empty entries eagerly.
    pub fn remove(&mut self, fact_id: FactId, fact: &Fact) {
        if !self.facts.remove(&fact_id) {
            // Fact not present, no-op
            return;
        }
        if let Some(walk) = &mut self.walk {
            walk.splits.remove(&fact_id);
        }

        // They have to be fewer than a search makes the indexes for, or these could go and
        // come with every fact.
        if self.facts.len() < INDEX_SCAN_THRESHOLD / 2 {
            self.part_indices.take();
        }
        // Update all indexed slots
        for &slot in &self.indexed_slots {
            if let Some(indexes) = indexes_for(slot, &mut self.slot_indices, &mut self.part_indices)
            {
                for key in index_keys(fact, slot) {
                    remove_from_slot_index(indexes, slot, key, fact_id);
                }
            }
        }
    }

    /// The facts under one key of an index, or all facts, oldest first. If the index has
    /// gone since the key was found, that is all facts as well.
    pub(crate) fn facts_under(
        &self,
        entry: Option<(IndexedField, u64)>,
    ) -> Option<&OrderedSet<FactId>> {
        let Some((slot, key)) = entry else {
            return Some(&self.facts);
        };
        let indexes = if slot.is_part() {
            self.part_indices.get()
        } else {
            Some(&self.slot_indices)
        };
        match indexes {
            Some(indexes) => indexes.get(&slot)?.get(&key),
            None => Some(&self.facts),
        }
    }

    /// Request indexing on a particular slot.
    ///
    /// Backfills existing facts into the index.
    pub fn request_index(&mut self, slot: impl Into<IndexedField>, fact_base: &FactBase) {
        let slot = slot.into();
        if self.indexed_slots.contains(&slot) {
            // Already indexed
            return;
        }

        self.indexed_slots.push(slot);

        // Backfill existing facts
        if let Some(indexes) = indexes_for(slot, &mut self.slot_indices, &mut self.part_indices) {
            for &fact_id in &self.facts {
                if let Some(entry) = fact_base.get(fact_id) {
                    file_fact(indexes, slot, fact_id, &entry.fact);
                }
            }
        }
    }

    /// Request indexing on a particular slot without backfilling.
    ///
    /// Use this at compile time when the alpha memory is known to be empty.
    /// The slot will be indexed for all future `insert()` calls.
    pub fn request_index_empty(&mut self, slot: impl Into<IndexedField>) {
        let slot = slot.into();
        assert!(
            self.facts.is_empty(),
            "request_index_empty called on non-empty alpha memory; use request_index() to backfill"
        );
        if !self.indexed_slots.contains(&slot) {
            self.indexed_slots.push(slot);
        }
    }

    /// Returns `true` if the given slot has been requested for indexing.
    #[must_use]
    pub fn is_slot_indexed(&self, slot: SlotIndex) -> bool {
        self.is_indexed(slot.into())
    }

    pub(crate) fn is_indexed(&self, field: IndexedField) -> bool {
        self.indexed_slots.contains(&field)
    }

    /// Lookup facts by slot value. The index knows the values by their hashes, so a fact
    /// with another value can be among them.
    ///
    /// Returns `None` if the slot is not indexed or the key is not present.
    #[must_use]
    pub fn lookup_by_slot(
        &self,
        slot: SlotIndex,
        key: &AtomKey,
    ) -> Option<impl ExactSizeIterator<Item = FactId> + '_> {
        Some(
            self.slot_indices
                .get(&slot.into())?
                .get(&value_hash(&key.to_value()))?
                .iter()
                .copied(),
        )
    }

    /// Clear all facts and indices from this memory, preserving its ID and structure.
    pub fn clear(&mut self) {
        self.facts.clear();
        self.slot_indices.clear();
        self.part_indices.take();
        if let Some(walk) = &mut self.walk {
            walk.splits.clear();
        }
        // indexed_slots stays — it tracks which slots SHOULD be indexed
    }

    /// Iterate over fact IDs in insertion order (oldest first).
    pub fn iter(&self) -> impl Iterator<Item = FactId> + '_ {
        self.facts.iter().copied()
    }

    /// Check if a fact is in this memory.
    #[must_use]
    pub fn contains(&self, fact_id: FactId) -> bool {
        self.facts.contains(&fact_id)
    }

    /// Returns `true` if this memory contains no facts.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    /// Returns the number of facts in this memory.
    #[must_use]
    pub fn len(&self) -> usize {
        self.facts.len()
    }
}

/// Helper: extract a value from a fact by slot index.
///
/// Returns `None` if the slot index is out of bounds.
#[must_use]
pub fn get_slot_value(fact: &Fact, slot: SlotIndex) -> Option<&Value> {
    match (fact, slot) {
        (Fact::Ordered(ordered), SlotIndex::Ordered(i)) => ordered.fields.get(i),
        (Fact::Template(template), SlotIndex::Template(i)) => template.slots.get(i),
        _ => None,
    }
}

/// How many fields of a multifield a search looks at to find it inside another one.
const SEARCH_KEYS: usize = 8;

/// The keys that an index files a fact under. One can come twice.
///
/// A fact is filed under all [`search_keys`] of any value `?x` that it has in the indexed
/// field, or anywhere in an indexed part, as one field or as several in a row.
pub(crate) fn index_keys(fact: &Fact, field: IndexedField) -> SmallVec<[u64; 1]> {
    let part = indexed_part(fact, field).into_iter();
    match field {
        IndexedField::Slot(_) => part.flatten().map(value_hash).collect(),
        IndexedField::Between { .. } => part.map(fields_hash).collect(),
        // A host can assert a multifield as one of the fields.
        IndexedField::Within(_) | IndexedField::From(_) => {
            let fields = part.flatten().flat_map(fields_of);
            fields.filter(|it| is_atom(it)).map(value_hash).collect()
        }
    }
}

/// The keys to look for a value under, any of which will do. A value anywhere in an
/// indexed part has one for each of its first fields, and an empty multifield has none.
pub(crate) fn search_keys(field: IndexedField, value: &ValueRef) -> impl Iterator<Item = u64> + '_ {
    let whole = matches!(field, IndexedField::Slot(_) | IndexedField::Between { .. });
    let fields = if whole { &[] } else { fields_of(value) };
    let fields = fields.iter().filter(|it| is_atom(it)).take(SEARCH_KEYS);
    let whole = whole.then(|| value.structural_hash());
    whole.into_iter().chain(fields.map(value_hash))
}

/// The fields of a fact that an index looks at.
pub(crate) fn indexed_part(fact: &Fact, field: IndexedField) -> Option<&[Value]> {
    let slot = |index: usize| match fact {
        Fact::Template(fact) => fact.slots.get(index).map(fields_of),
        Fact::Ordered(_) => None,
    };
    let fields = |first: usize| match fact {
        Fact::Ordered(fact) => fact.fields.get(first..),
        Fact::Template(_) => None,
    };
    match field {
        IndexedField::Slot(slot) => get_slot_value(fact, slot).map(std::slice::from_ref),
        IndexedField::Within(index) => slot(index),
        IndexedField::From(first) => fields(first),
        IndexedField::Between {
            source,
            before,
            after,
        } => {
            let all = match source {
                SequenceSource::Ordered => fields(0),
                source => slot(source.slot()),
            }?;
            all.get(before..all.len().checked_sub(after)?)
        }
    }
}

/// An estimate of what an index takes for a fact with this part, in bytes. Its keys may have
/// no other facts.
pub(crate) fn index_size(part: &[Value], field: IndexedField) -> usize {
    let keys = match field {
        IndexedField::Slot(_) | IndexedField::Between { .. } => 1,
        IndexedField::Within(_) | IndexedField::From(_) => {
            part.iter().map(|value| fields_of(value).len()).sum()
        }
    };
    keys.saturating_mul(std::mem::size_of::<(u64, OrderedSet<FactId>)>())
}

fn fields_of(value: &Value) -> &[Value] {
    match value {
        Value::Multifield(values) => values.as_slice(),
        value => std::slice::from_ref(value),
    }
}

fn is_atom(value: &Value) -> bool {
    !matches!(value, Value::Multifield(_))
}

/// Where the facts are filed for a slot or a part, unless no search has needed that yet.
fn indexes_for<'i>(
    slot: IndexedField,
    slot_indices: &'i mut Indexes,
    part_indices: &'i mut OnceLock<Indexes>,
) -> Option<&'i mut Indexes> {
    if slot.is_part() {
        part_indices.get_mut()
    } else {
        Some(slot_indices)
    }
}

fn file_fact(slot_indices: &mut Indexes, slot: IndexedField, fact_id: FactId, fact: &Fact) {
    for key in index_keys(fact, slot) {
        let facts = slot_indices.entry(slot).or_default();
        facts.entry(key).or_default().insert(fact_id);
    }
}

fn remove_from_slot_index(
    slot_indices: &mut Indexes,
    slot: IndexedField,
    key: u64,
    fact_id: FactId,
) {
    let mut remove_slot = false;
    if let Some(key_map) = slot_indices.get_mut(&slot) {
        if let Some(fact_set) = key_map.get_mut(&key) {
            fact_set.remove(&fact_id);
            if fact_set.is_empty() {
                key_map.remove(&key);
            }
        }
        remove_slot = key_map.is_empty();
    }

    if remove_slot {
        slot_indices.remove(&slot);
    }
}

/// The alpha network.
///
/// Stores all alpha nodes and memories, and provides methods to propagate facts
/// through the network.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AlphaNetwork {
    pub(crate) nodes: Vec<AlphaNode>,
    pub(crate) memories: Vec<AlphaMemory>,
    /// Entry points: `AlphaEntryType` -> `NodeId`.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) entry_nodes: HashMap<AlphaEntryType, NodeId>,
    /// Reverse index: which alpha memories contain each fact.
    /// Populated on assertion, pruned on retraction. Eliminates the full
    /// alpha-memory scan in `memories_containing_fact`.
    pub(crate) fact_to_memories: SparseSecondaryMap<FactId, SmallVec<[AlphaMemoryId; 4]>>,
    pub(crate) next_node_id: u32,
    pub(crate) next_memory_id: u32,
    /// The trees of the walked patterns, built when a fact first needs them.
    #[cfg_attr(feature = "serde", serde(skip, default))]
    walks: HashMap<AlphaEntryType, Arc<WalkTree>>,
    /// Limits the searches for splits in the whole network, of which the alpha
    /// network makes the first ones.
    #[cfg_attr(feature = "serde", serde(skip, default))]
    pub(crate) split_attempts: SplitAttempts,
}

/// What asserting a fact did in the alpha network.
#[derive(Default)]
pub(crate) struct Admission {
    /// The memories that accepted the fact.
    pub(crate) memories: Vec<AlphaMemoryId>,
    /// Tests of patterns that are errors for the fact.
    pub(crate) errors: SmallVec<[NodeId; 1]>,
    /// Whether some patterns still have to be walked.
    pub(crate) walks: bool,
}

impl AlphaNetwork {
    /// Create a new, empty alpha network.
    #[must_use]
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            memories: Vec::new(),
            entry_nodes: HashMap::default(),
            fact_to_memories: SparseSecondaryMap::new(),
            next_node_id: 0,
            next_memory_id: 0,
            walks: HashMap::default(),
            split_attempts: SplitAttempts::default(),
        }
    }

    pub(crate) fn structural_counts(&self) -> (usize, usize) {
        (self.nodes.len(), self.memories.len())
    }

    /// Fact identities referenced by compiled alpha paths.
    pub fn entry_types(&self) -> impl Iterator<Item = &AlphaEntryType> {
        self.entry_nodes.keys()
    }

    /// Reclaim paths no longer consumed by a live beta node and let go of the
    /// `removed` rules. Compaction preserves fact membership and returns the
    /// old-to-new memory mapping.
    pub(crate) fn retain_memories(
        &mut self,
        retained: &HashSet<AlphaMemoryId>,
        removed: &HashSet<RuleId>,
    ) -> Vec<Option<AlphaMemoryId>> {
        self.walks.clear();
        let mut memory_map = vec![None; self.memories.len()];
        let mut memories = Vec::with_capacity(retained.len());
        for mut memory in self.memories.drain(..) {
            if retained.contains(&memory.id) {
                let new_id = AlphaMemoryId(u32::try_from(memories.len()).unwrap());
                memory_map[memory.id.0 as usize] = Some(new_id);
                memory.id = new_id;
                if let Some(walk) = &mut memory.walk {
                    walk.owners.retain(|owner| !removed.contains(&owner.rule));
                }
                memories.push(memory);
            }
        }
        self.memories = memories;

        // Alpha paths are created parent-first. Keep a node if it owns a live
        // memory or leads to one; no historical rule ownership table is needed.
        let mut keep = vec![false; self.nodes.len()];
        for (index, node) in self.nodes.iter().enumerate().rev() {
            keep[index] = node.memory().is_some_and(|id| retained.contains(&id))
                || node.children().iter().any(|id| keep[id.0 as usize]);
        }
        let mut node_map = vec![None; self.nodes.len()];
        let mut next = 0;
        for (index, &live) in keep.iter().enumerate() {
            if live {
                node_map[index] = Some(NodeId(next));
                next += 1;
            }
        }
        self.nodes = self
            .nodes
            .drain(..)
            .enumerate()
            .filter_map(|(index, mut node)| {
                if !keep[index] {
                    return None;
                }
                if let Some(children) = node.children_mut() {
                    children.retain_mut(|id| match node_map[id.0 as usize] {
                        Some(new_id) => {
                            *id = new_id;
                            true
                        }
                        None => false,
                    });
                }
                *node.memory_mut() = node.memory().and_then(|id| memory_map[id.0 as usize]);
                Some(node)
            })
            .collect();
        self.entry_nodes.retain(|_, id| {
            if let Some(new_id) = node_map[id.0 as usize] {
                *id = new_id;
                true
            } else {
                false
            }
        });
        self.fact_to_memories.retain(|_, ids| {
            *ids = ids
                .iter()
                .filter_map(|id| memory_map[id.0 as usize])
                .collect();
            !ids.is_empty()
        });
        self.next_node_id = next;
        self.next_memory_id = u32::try_from(self.memories.len()).unwrap();
        memory_map
    }

    /// Whether a compiled alpha path references this fact type.
    #[must_use]
    pub fn contains_entry(&self, entry_type: &AlphaEntryType) -> bool {
        self.entry_nodes.contains_key(entry_type)
    }

    /// Get or create an entry node for a given entry type.
    ///
    /// Entry nodes are unique per entry type (idempotent).
    #[allow(clippy::cast_possible_truncation)] // Node count will never reach u32::MAX in practice.
    pub fn create_entry_node(&mut self, entry_type: AlphaEntryType) -> NodeId {
        if let Some(&node_id) = self.entry_nodes.get(&entry_type) {
            return node_id;
        }

        let node_id = NodeId(self.next_node_id);
        self.next_node_id += 1;

        let node = AlphaNode::Entry {
            entry_type,
            children: Vec::new(),
            memory: None,
        };

        debug_assert_eq!(self.nodes.len(), node_id.0 as usize);
        self.nodes.push(node);
        self.entry_nodes.insert(entry_type, node_id);

        node_id
    }

    /// Create a constant test node as a child of the given parent node.
    ///
    /// Returns the new node's ID.
    #[allow(clippy::cast_possible_truncation)] // Node count will never reach u32::MAX in practice.
    pub fn create_constant_test_node(&mut self, parent: NodeId, test: ConstantTest) -> NodeId {
        let node_id = NodeId(self.next_node_id);
        self.next_node_id += 1;

        let node = AlphaNode::ConstantTest {
            test,
            children: Vec::new(),
            memory: None,
        };

        debug_assert_eq!(self.nodes.len(), node_id.0 as usize);
        self.nodes.push(node);

        // Add this node as a child of the parent
        if let Some(children) = self.node_mut(parent).and_then(AlphaNode::children_mut) {
            children.push(node_id);
        }

        node_id
    }

    /// Create a node for a walked pattern of a relation, with its memory.
    pub(crate) fn create_walk(
        &mut self,
        entry_type: AlphaEntryType,
        plan: Arc<WalkPlan>,
    ) -> AlphaMemoryId {
        let entry = self.create_entry_node(entry_type);
        let node_id = NodeId(self.next_node_id);
        self.next_node_id += 1;
        debug_assert_eq!(self.nodes.len(), node_id.0 as usize);
        self.nodes.push(AlphaNode::Walk { memory: None });
        if let Some(children) = self.node_mut(entry).and_then(AlphaNode::children_mut) {
            children.push(node_id);
        }
        let memory_id = self.create_memory(node_id);
        if let Some(memory) = self.memory_mut(memory_id) {
            memory.walk = Some(Box::new(WalkedPattern {
                plan,
                owners: Vec::new(),
                splits: HashMap::default(),
            }));
        }
        memory_id
    }

    /// Let a rule use the walked pattern that fills `memory`.
    pub(crate) fn add_walk_owner(&mut self, memory: AlphaMemoryId, owner: WalkOwner) {
        self.walks.clear();
        if let Some(walk) = self.memory_mut(memory).and_then(|it| it.walk.as_mut()) {
            // A rule that repeats a pattern needs to evaluate it once only.
            if walk.owners.last().map(|other| other.rule) != Some(owner.rule) {
                walk.owners.push(owner);
            }
        }
    }

    /// The tree of the walked patterns of a relation. Only those that fill one
    /// of the memories `among`, if it is given.
    pub(crate) fn walk_tree(
        &mut self,
        entry_type: &AlphaEntryType,
        among: Option<&[AlphaMemoryId]>,
    ) -> Arc<WalkTree> {
        if among.is_none() {
            if let Some(tree) = self.walks.get(entry_type) {
                return Arc::clone(tree);
            }
        }
        let mut tree = WalkTree::default();
        let entry = self
            .entry_nodes
            .get(entry_type)
            .and_then(|id| self.node(*id));
        for child in entry.into_iter().flat_map(AlphaNode::children) {
            let Some(AlphaNode::Walk {
                memory: Some(memory),
            }) = self.node(*child)
            else {
                continue;
            };
            let walk = self.memory(*memory).and_then(|it| it.walk.as_ref());
            if let Some((plan, owner)) = walk
                .filter(|_| among.map_or(true, |memories| memories.contains(memory)))
                .and_then(|walk| Some((&walk.plan, walk.owners.first()?)))
            {
                tree.insert(*memory, plan, owner);
            }
        }
        let tree = Arc::new(tree);
        if among.is_none() {
            self.walks.insert(*entry_type, Arc::clone(&tree));
        }
        tree
    }

    /// Add a fact that the walk of a pattern has accepted to its memory, with
    /// the split for a sequence pattern.
    pub(crate) fn accept(
        &mut self,
        memory_id: AlphaMemoryId,
        fact_id: FactId,
        fact: &Fact,
        lengths: Option<SmallVec<[usize; 2]>>,
    ) {
        let Some(memory) = self.memory_mut(memory_id) else {
            return;
        };
        memory.insert(fact_id, fact);
        if let (Some(lengths), Some(walk)) = (lengths, &mut memory.walk) {
            walk.splits.entry(fact_id).or_default().push(lengths);
        }
        self.record_membership(fact_id, memory_id);
    }

    fn record_membership(&mut self, fact_id: FactId, memory_id: AlphaMemoryId) {
        if let Some(memories) = self.fact_to_memories.get_mut(fact_id) {
            if !memories.contains(&memory_id) {
                memories.push(memory_id);
            }
        } else {
            self.fact_to_memories
                .insert(fact_id, SmallVec::from_slice(&[memory_id]));
        }
    }

    /// How many splits walked sequence patterns keep, for all facts.
    pub(crate) fn kept_splits(&self) -> usize {
        self.memories
            .iter()
            .filter_map(|memory| memory.walk.as_ref())
            .flat_map(|walk| walk.splits.values())
            .map(SmallVec::len)
            .sum()
    }

    /// Forget the splits of walked sequence patterns, but not the facts.
    pub(crate) fn drop_splits(&mut self) {
        for walk in self.memories.iter_mut().filter_map(|it| it.walk.as_mut()) {
            walk.splits = HashMap::default();
        }
    }

    /// The splits of a fact that a walked sequence pattern has accepted, or
    /// `None` if the memory belongs to any other pattern.
    pub(crate) fn accepted_splits(
        &self,
        memory: AlphaMemoryId,
        fact: FactId,
    ) -> Option<&AcceptedSplits> {
        self.memory(memory)?.walk.as_ref()?.splits.get(&fact)
    }

    /// The memory at the end of the path that a test belongs to, or `None` if
    /// the fact has the wrong number of fields for the pattern. CLIPS counts
    /// them first and then has no reason to run the test.
    pub(crate) fn erring_memory(&self, test: NodeId, fact: &Fact) -> Option<AlphaMemoryId> {
        let mut node = self.node(test)?;
        loop {
            if let AlphaNode::ConstantTest { test, .. } = node {
                let counts = matches!(test.test_type, ConstantTestType::OrderedFieldCount { .. });
                if counts && !evaluate_test(fact, test) {
                    return None;
                }
            }
            if let Some(memory) = node.memory() {
                return Some(memory);
            }
            node = self.node(*node.children().first()?)?;
        }
    }

    /// Create and attach a memory to a node.
    ///
    /// Returns the memory ID.
    #[allow(clippy::cast_possible_truncation)] // Memory count will never reach u32::MAX in practice.
    pub fn create_memory(&mut self, node_id: NodeId) -> AlphaMemoryId {
        let memory_id = AlphaMemoryId(self.next_memory_id);
        self.next_memory_id += 1;

        let memory = AlphaMemory::new(memory_id);
        debug_assert_eq!(self.memories.len(), memory_id.0 as usize);
        self.memories.push(memory);

        // Attach to node
        if let Some(node) = self.node_mut(node_id) {
            *node.memory_mut() = Some(memory_id);
        }

        memory_id
    }

    /// Populate a newly created alpha memory from the current working memory.
    ///
    /// This is used when rules are compiled after facts have already been
    /// asserted. It updates both the memory and the fact-to-memory reverse
    /// index without replaying facts through pre-existing alpha descendants.
    /// Returns the facts for which a test is an error, with that test.
    pub(crate) fn backfill_memory(
        &mut self,
        memory_id: AlphaMemoryId,
        entry_type: &AlphaEntryType,
        tests: &[ConstantTest],
        fact_base: &FactBase,
    ) -> Vec<(FactId, usize)> {
        debug_assert!(
            self.memory(memory_id).is_some_and(AlphaMemory::is_empty),
            "only newly created alpha memories may be backfilled"
        );

        let mut errors = Vec::new();
        let mut matching_facts: Vec<(FactId, crate::fact::Timestamp)> = fact_base
            .iter()
            .filter(|(fact_id, entry)| {
                fact_matches_entry_type(&entry.fact, entry_type) && {
                    let failed = tests
                        .iter()
                        .map(|test| check_test(&entry.fact, test, &self.split_attempts))
                        .enumerate()
                        .find(|(_, outcome)| !outcome.passed());
                    if let Some((index, TestOutcome::Error)) = failed {
                        errors.push((*fact_id, index));
                    }
                    failed.is_none()
                }
            })
            .map(|(fact_id, entry)| (fact_id, entry.timestamp))
            .collect();
        matching_facts.sort_unstable_by_key(|(_, timestamp)| *timestamp);

        for (fact_id, _) in matching_facts {
            let entry = fact_base
                .get(fact_id)
                .expect("backfill candidate must remain in the fact base");
            self.memory_mut(memory_id)
                .expect("new alpha memory must exist")
                .insert(fact_id, &entry.fact);
            self.record_membership(fact_id, memory_id);
        }
        errors
    }

    /// Get a reference to a memory.
    #[must_use]
    pub fn get_memory(&self, id: AlphaMemoryId) -> Option<&AlphaMemory> {
        self.memory(id)
    }

    /// Get a mutable reference to a memory.
    pub fn get_memory_mut(&mut self, id: AlphaMemoryId) -> Option<&mut AlphaMemory> {
        self.memory_mut(id)
    }

    /// Assert a fact into the alpha network.
    ///
    /// Propagates the fact through the network and returns all memories that accepted it.
    pub fn assert_fact(&mut self, fact_id: FactId, fact: &Fact) -> Vec<AlphaMemoryId> {
        self.admit_fact(fact_id, fact).memories
    }

    /// Propagate a fact as [`Self::assert_fact`] does and report what is left to
    /// the caller: errors, and patterns that have to be walked.
    pub(crate) fn admit_fact(&mut self, fact_id: FactId, fact: &Fact) -> Admission {
        ferric_span!(trace_span, "alpha_assert", fact_id = ?fact_id);
        let mut admission = Admission::default();
        let Some(&entry_node) = self.entry_nodes.get(&AlphaEntryType::of(fact)) else {
            // No rules match this fact type
            return admission;
        };

        self.propagate(entry_node, fact_id, fact, &mut admission);
        // Populate reverse index for O(1) retraction lookup
        if !admission.memories.is_empty() {
            self.fact_to_memories
                .insert(fact_id, SmallVec::from_slice(&admission.memories));
        }
        admission
    }

    /// Retract a fact from the alpha network.
    ///
    /// Removes the fact from all alpha memories.
    pub fn retract_fact(&mut self, fact_id: FactId, fact: &Fact) {
        ferric_span!(trace_span, "alpha_retract", fact_id = ?fact_id);
        // Assertion and online backfill record every accepting memory. Removing
        // only those memberships avoids walking unrelated constant-test branches.
        let Some(memories) = self.fact_to_memories.remove(fact_id) else {
            return;
        };
        for memory_id in memories {
            if let Some(memory) = self.memory_mut(memory_id) {
                memory.remove(fact_id, fact);
            }
        }
    }

    /// Get a reference to a node.
    #[must_use]
    pub fn get_node(&self, id: NodeId) -> Option<&AlphaNode> {
        self.node(id)
    }

    /// Return all alpha memory IDs that currently contain the given fact.
    ///
    /// Uses a reverse index populated during assertion for O(1) lookup
    /// rather than scanning all memories.
    pub fn memories_containing_fact(&self, fact_id: FactId) -> Vec<AlphaMemoryId> {
        self.memberships(fact_id).to_vec()
    }

    /// Borrow the membership list while preparing a withdrawal, before
    /// the alpha memories release the fact.
    pub(crate) fn memberships(&self, fact_id: FactId) -> &[AlphaMemoryId] {
        self.fact_to_memories
            .get(fact_id)
            .map_or(&[], SmallVec::as_slice)
    }

    /// Whether any alpha memory holds a fact.
    pub(crate) fn contains_fact(&self, fact_id: FactId) -> bool {
        self.fact_to_memories.contains_key(fact_id)
    }

    /// Clear all facts from all alpha memories, preserving network structure.
    pub fn clear_all_memories(&mut self) {
        for memory in &mut self.memories {
            memory.clear();
        }
        self.fact_to_memories.clear();
    }

    /// Verify internal consistency of the alpha network.
    ///
    /// Panics if any inconsistencies are detected, in any build profile.
    pub fn debug_assert_consistency(&self) {
        self.validate_consistency()
            .expect("inconsistent engine state");
    }

    /// Validate internal indexes without panicking.
    #[doc(hidden)]
    #[allow(clippy::too_many_lines)]
    pub fn validate_consistency(&self) -> Result<(), String> {
        // Check 1: All alpha memory IDs referenced by nodes exist in memories map
        for node in &self.nodes {
            if let Some(mem_id) = node.memory() {
                crate::snapshot::require!(
                    self.memory(mem_id).is_some(),
                    "Node references non-existent memory {mem_id:?}"
                );
            }
        }

        // Check 2: All node IDs in children fields exist in nodes map
        for (index, node) in self.nodes.iter().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            let node_id = NodeId(index as u32);
            for child_id in node.children() {
                crate::snapshot::require!(
                    self.node(*child_id).is_some(),
                    "Node {node_id:?} has non-existent child {child_id:?}"
                );
            }
        }

        // Check 3: No duplicate children in any node
        for (index, node) in self.nodes.iter().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            let node_id = NodeId(index as u32);
            let mut seen = HashSet::default();
            for child_id in node.children() {
                crate::snapshot::require!(
                    seen.insert(child_id),
                    "Node {node_id:?} has duplicate child {child_id:?}"
                );
            }
        }

        // Check 4: All facts in the indexes are also in main facts set of memory
        for memory in &self.memories {
            let mem_id = memory.id;
            let parts = memory.part_indices.get().into_iter().flatten();
            for (_, key_map) in memory.slot_indices.iter().chain(parts) {
                for fact_set in key_map.values() {
                    for fact_id in fact_set {
                        crate::snapshot::require!(
                            memory.facts.contains(fact_id),
                            "Memory {mem_id:?} has fact {fact_id:?} in index but not in main facts set"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Recursively propagate a fact through the network starting at a node.
    fn propagate(
        &mut self,
        node_id: NodeId,
        fact_id: FactId,
        fact: &Fact,
        admission: &mut Admission,
    ) {
        let Some(node) = self.node(node_id) else {
            return;
        };
        match node {
            AlphaNode::Entry { .. } => {}
            AlphaNode::ConstantTest { test, .. } => {
                match check_test(fact, test, &self.split_attempts) {
                    TestOutcome::Pass => {}
                    TestOutcome::Fail => return,
                    TestOutcome::Error => {
                        admission.errors.push(node_id);
                        return;
                    }
                }
            }
            AlphaNode::Walk { .. } => {
                admission.walks = true;
                return;
            }
        }

        // If this node has a memory, insert the fact
        if let Some(mem_id) = node.memory() {
            if let Some(memory) = self.memory_mut(mem_id) {
                memory.insert(fact_id, fact);
                admission.memories.push(mem_id);
            }
        }

        // Propagation only fills memories and never changes the node graph,
        // so children are visited by position rather than copied per node.
        let mut index = 0;
        while let Some(&child_id) = self
            .node(node_id)
            .and_then(|node| node.children().get(index))
        {
            self.propagate(child_id, fact_id, fact, admission);
            index += 1;
        }
    }

    pub(crate) fn propagation_plan(
        &self,
        node_id: NodeId,
        fact: &Fact,
    ) -> Option<(Option<AlphaMemoryId>, Vec<NodeId>)> {
        let node = self.node(node_id)?;
        match node {
            AlphaNode::Entry { .. } => {}
            AlphaNode::ConstantTest { test, .. } => evaluate_test(fact, test).then_some(())?,
            // The memory of a walked pattern is checked on its own.
            AlphaNode::Walk { .. } => return None,
        }
        Some((node.memory(), node.children().to_vec()))
    }

    fn node(&self, id: NodeId) -> Option<&AlphaNode> {
        self.nodes.get(id.0 as usize)
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut AlphaNode> {
        self.nodes.get_mut(id.0 as usize)
    }

    fn memory(&self, id: AlphaMemoryId) -> Option<&AlphaMemory> {
        self.memories.get(id.0 as usize)
    }

    fn memory_mut(&mut self, id: AlphaMemoryId) -> Option<&mut AlphaMemory> {
        self.memories.get_mut(id.0 as usize)
    }
}

impl Default for AlphaNetwork {
    fn default() -> Self {
        Self::new()
    }
}

fn fact_matches_entry_type(fact: &Fact, entry_type: &AlphaEntryType) -> bool {
    matches!(
        (fact, entry_type),
        (Fact::Ordered(ordered), AlphaEntryType::OrderedRelation(relation))
            if ordered.relation == *relation
    ) || matches!(
        (fact, entry_type),
        (Fact::Template(template), AlphaEntryType::Template(template_id))
            if template.template_id == *template_id
    )
}

/// Whether a constant test accepts a fact.
pub(crate) fn evaluate_test(fact: &Fact, test: &ConstantTest) -> bool {
    check_test(fact, test, &UNLIMITED).passed()
}

/// Evaluate a constant test against a fact. A test that needs more than the
/// limit on `attempts` allows fails.
pub(crate) fn check_test(
    fact: &Fact,
    test: &ConstantTest,
    attempts: &SplitAttempts,
) -> TestOutcome {
    match &test.test_type {
        ConstantTestType::OrderedFieldCount { min, max } => {
            return matches!(fact, Fact::Ordered(ordered)
                if ordered.fields.len() >= *min
                    && max.map_or(true, |max| ordered.fields.len() <= max))
            .into();
        }
        ConstantTestType::Sequence(plan) => return plan.admits_within(fact, attempts).into(),
        _ => {}
    }
    check_field_test(test, &|slot| get_slot_value(fact, slot))
}

/// Whether a field test passes, reading each selected field through `field`.
/// Field-count tests need the whole fact and never match here.
pub(crate) fn evaluate_field_test<'v>(
    test: &ConstantTest,
    field: impl Fn(SlotIndex) -> Option<&'v Value>,
) -> bool {
    check_field_test(test, &field).passed()
}

/// Evaluate a field test as [`evaluate_field_test`] does, telling an error from
/// a test that fails.
pub(crate) fn check_field_test<'v>(
    test: &ConstantTest,
    field: &impl Fn(SlotIndex) -> Option<&'v Value>,
) -> TestOutcome {
    match (&test.test_type, field(test.slot)) {
        (ConstantTestType::OrderedFieldCount { .. } | ConstantTestType::Sequence(_), _)
        | (_, None) => TestOutcome::Fail,
        // CLIPS evaluates one `or` of `and` calls, from left to right.
        (ConstantTestType::Any(branches), Some(_)) => branches
            .iter()
            .map(|branch| {
                branch
                    .iter()
                    .map(|test| check_field_test(test, field))
                    .find(|outcome| !outcome.passed())
                    .unwrap_or(TestOutcome::Pass)
            })
            .find(|outcome| *outcome != TestOutcome::Fail)
            .unwrap_or(TestOutcome::Fail),
        (ConstantTestType::Equal(test_key), Some(slot_value)) => {
            atom_key_matches(slot_value, |slot_key| slot_key == test_key).into()
        }
        (ConstantTestType::NotEqual(test_key), Some(slot_value)) => {
            atom_key_matches(slot_value, |slot_key| slot_key != test_key).into()
        }
        (ConstantTestType::EqualAny(keys), Some(slot_value)) => {
            atom_key_matches(slot_value, |slot_key| keys.contains(slot_key)).into()
        }
        (ConstantTestType::Compare(comparison, test_key), Some(slot_value)) => {
            comparison.evaluate_key(slot_value, test_key)
        }
        (ConstantTestType::EqualSlot(other_slot), Some(slot_value)) => {
            compare_other_slot(field, *other_slot, |other_value| {
                slot_value.structural_eq(other_value).into()
            })
        }
        (ConstantTestType::NotEqualSlot(other_slot), Some(slot_value)) => {
            compare_other_slot(field, *other_slot, |other_value| {
                (!slot_value.structural_eq(other_value)).into()
            })
        }
        (ConstantTestType::CompareSlot(comparison, other_slot), Some(slot_value)) => {
            compare_other_slot(field, *other_slot, |other_value| {
                comparison.evaluate(slot_value, other_value)
            })
        }
    }
}

/// Why a field test is an error: its first comparison that is one.
pub(crate) fn field_test_error<'v>(
    test: &ConstantTest,
    field: &impl Fn(SlotIndex) -> Option<&'v Value>,
) -> Option<ComparisonError> {
    let mut pending = vec![test];
    while let Some(test) = pending.pop() {
        if check_field_test(test, field) != TestOutcome::Error {
            continue;
        }
        let non_number = |slot| field(slot).and_then(non_number);
        match &test.test_type {
            ConstantTestType::Any(branches) => pending.extend(branches.iter().flatten().rev()),
            ConstantTestType::Compare(comparison, key) => {
                let key = crate::comparison::non_number(&key.to_value());
                return comparison.error(non_number(test.slot), key);
            }
            ConstantTestType::CompareSlot(comparison, other) => {
                return comparison.error(non_number(test.slot), non_number(*other));
            }
            _ => {}
        }
    }
    None
}

fn atom_key_matches<F>(value: &Value, predicate: F) -> bool
where
    F: FnOnce(&AtomKey) -> bool,
{
    let Some(slot_key) = AtomKey::from_value(value) else {
        return false;
    };
    predicate(&slot_key)
}

fn compare_other_slot<'v, F>(
    field: &impl Fn(SlotIndex) -> Option<&'v Value>,
    other_slot: SlotIndex,
    predicate: F,
) -> TestOutcome
where
    F: FnOnce(&Value) -> TestOutcome,
{
    field(other_slot).map_or(TestOutcome::Fail, predicate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparison::ComparisonOp;
    use crate::fact::{ModuleId, OrderedFact};
    use crate::string::FerricString;
    use crate::symbol::SymbolTable;
    use crate::StringEncoding;
    use slotmap::SlotMap;
    use smallvec::smallvec;

    fn compare(op: ComparisonOp, key: i64) -> ConstantTestType {
        ConstantTestType::Compare(Comparison::new(op, 0, 0), AtomKey::Integer(key))
    }

    fn compare_slot(op: ComparisonOp, other: usize, offset: i64) -> ConstantTestType {
        ConstantTestType::CompareSlot(Comparison::new(op, 0, offset), SlotIndex::Ordered(other))
    }

    // --- AlphaMemory tests ---

    #[test]
    fn alpha_memory_new_is_empty() {
        let mem = AlphaMemory::new(AlphaMemoryId(0));
        assert!(mem.is_empty());
        assert_eq!(mem.len(), 0);
    }

    #[test]
    fn alpha_memory_insert_and_contains() {
        let mut mem = AlphaMemory::new(AlphaMemoryId(0));
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "test");
        let fact_id = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact = fact_base.get(fact_id).unwrap();

        mem.insert(fact_id, &fact.fact);

        assert_eq!(mem.len(), 1);
        assert!(mem.contains(fact_id));
    }

    #[test]
    fn alpha_memory_remove() {
        let mut mem = AlphaMemory::new(AlphaMemoryId(0));
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "test");
        let fact_id = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact = fact_base.get(fact_id).unwrap();

        mem.insert(fact_id, &fact.fact);
        assert_eq!(mem.len(), 1);

        mem.remove(fact_id, &fact.fact);
        assert_eq!(mem.len(), 0);
        assert!(!mem.contains(fact_id));
    }

    #[test]
    fn alpha_memory_remove_prunes_empty_indices() {
        let mut mem = AlphaMemory::new(AlphaMemoryId(0));
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "test");
        let fact_id = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact = fact_base.get(fact_id).unwrap();

        // Request index on slot 0
        mem.request_index(SlotIndex::Ordered(0), &fact_base);
        mem.insert(fact_id, &fact.fact);

        // Verify index exists
        assert!(mem.slot_indices.contains_key(&SlotIndex::Ordered(0).into()));

        // Remove fact
        mem.remove(fact_id, &fact.fact);

        // Index should be pruned
        assert!(!mem.slot_indices.contains_key(&SlotIndex::Ordered(0).into()));
    }

    #[test]
    fn alpha_memory_request_index_backfills_existing() {
        let mut mem = AlphaMemory::new(AlphaMemoryId(0));
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "test");
        let fact_id1 = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact_id2 = fact_base.assert_ordered(rel, smallvec![Value::Integer(99)]);

        let fact1 = fact_base.get(fact_id1).unwrap();
        let fact2 = fact_base.get(fact_id2).unwrap();

        // Insert facts before indexing
        mem.insert(fact_id1, &fact1.fact);
        mem.insert(fact_id2, &fact2.fact);

        // Request index - should backfill
        mem.request_index(SlotIndex::Ordered(0), &fact_base);

        // Both facts should be indexed
        let key_42 = AtomKey::Integer(42);
        let key_99 = AtomKey::Integer(99);

        assert!(mem.lookup_by_slot(SlotIndex::Ordered(0), &key_42).is_some());
        assert!(mem.lookup_by_slot(SlotIndex::Ordered(0), &key_99).is_some());
    }

    #[test]
    fn alpha_memory_lookup_by_slot() {
        let mut mem = AlphaMemory::new(AlphaMemoryId(0));
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "test");

        // Request index first
        mem.request_index(SlotIndex::Ordered(0), &fact_base);

        let fact_id1 = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact_id2 = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact_id3 = fact_base.assert_ordered(rel, smallvec![Value::Integer(99)]);

        let fact1 = fact_base.get(fact_id1).unwrap();
        let fact2 = fact_base.get(fact_id2).unwrap();
        let fact3 = fact_base.get(fact_id3).unwrap();

        mem.insert(fact_id1, &fact1.fact);
        mem.insert(fact_id2, &fact2.fact);
        mem.insert(fact_id3, &fact3.fact);

        let key_42 = AtomKey::Integer(42);
        let matching_facts: Vec<_> = mem
            .lookup_by_slot(SlotIndex::Ordered(0), &key_42)
            .unwrap()
            .collect();

        assert_eq!(matching_facts.len(), 2);
        assert!(matching_facts.contains(&fact_id1));
        assert!(matching_facts.contains(&fact_id2));
    }

    #[test]
    fn alpha_memory_lookup_nonexistent_slot_returns_none() {
        let mem = AlphaMemory::new(AlphaMemoryId(0));
        let key = AtomKey::Integer(42);

        assert!(mem.lookup_by_slot(SlotIndex::Ordered(0), &key).is_none());
    }

    // --- AlphaNetwork tests ---

    #[test]
    fn alpha_network_create_entry_node() {
        let mut network = AlphaNetwork::new();
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");

        let entry_type = AlphaEntryType::OrderedRelation(rel);
        let node_id = network.create_entry_node(entry_type);

        assert!(network.get_node(node_id).is_some());
        assert_eq!(network.entry_nodes.get(&entry_type), Some(&node_id));
    }

    #[test]
    fn alpha_network_create_entry_node_is_idempotent() {
        let mut network = AlphaNetwork::new();
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");

        let entry_type = AlphaEntryType::OrderedRelation(rel);
        let node_id1 = network.create_entry_node(entry_type);
        let node_id2 = network.create_entry_node(entry_type);

        assert_eq!(node_id1, node_id2);
    }

    #[test]
    fn relations_of_one_name_in_two_modules_have_separate_entries() {
        let main = Relation::intern(&mut SymbolTable::new(), "test");
        let other = Relation {
            module: ModuleId(1),
            ..main
        };
        let mut network = AlphaNetwork::new();
        let memories = [main, other].map(|relation| {
            let entry = network.create_entry_node(AlphaEntryType::OrderedRelation(relation));
            network.create_memory(entry)
        });
        assert_ne!(memories[0], memories[1]);
        let mut facts = FactBase::new();
        for (relation, memory) in [main, other].into_iter().zip(memories) {
            let id = facts.assert_ordered(relation, smallvec![]);
            let accepted = network.assert_fact(id, &facts.get(id).unwrap().fact);
            assert_eq!(accepted.as_slice(), [memory]);
        }
    }

    #[test]
    fn alpha_network_create_constant_test() {
        let mut network = AlphaNetwork::new();
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");

        let entry_type = AlphaEntryType::OrderedRelation(rel);
        let entry_node = network.create_entry_node(entry_type);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
        };

        let test_node = network.create_constant_test_node(entry_node, test);

        assert!(network.get_node(test_node).is_some());

        // Verify it's a child of the entry node
        if let Some(AlphaNode::Entry { children, .. }) = network.get_node(entry_node) {
            assert_eq!(children.len(), 1);
            assert_eq!(children[0], test_node);
        } else {
            panic!("Expected Entry node");
        }
    }

    #[test]
    fn alpha_network_assert_fact_reaches_memory() {
        let mut network = AlphaNetwork::new();
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "person");
        let entry_type = AlphaEntryType::OrderedRelation(rel);

        let entry_node = network.create_entry_node(entry_type);
        let mem_id = network.create_memory(entry_node);

        let fact_id = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact = fact_base.get(fact_id).unwrap();

        let accepted = network.assert_fact(fact_id, &fact.fact);

        assert_eq!(accepted.len(), 1);
        assert_eq!(accepted[0], mem_id);

        let memory = network.get_memory(mem_id).unwrap();
        assert!(memory.contains(fact_id));
    }

    #[test]
    fn alpha_network_assert_fact_constant_test_filters() {
        let mut network = AlphaNetwork::new();
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "person");
        let entry_type = AlphaEntryType::OrderedRelation(rel);

        let entry_node = network.create_entry_node(entry_type);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
        };

        let test_node = network.create_constant_test_node(entry_node, test);
        let mem_id = network.create_memory(test_node);

        // Fact that matches the test
        let fact_id1 = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact1 = fact_base.get(fact_id1).unwrap();

        let accepted1 = network.assert_fact(fact_id1, &fact1.fact);
        assert_eq!(accepted1.len(), 1);
        assert_eq!(accepted1[0], mem_id);

        // Fact that doesn't match the test
        let fact_id2 = fact_base.assert_ordered(rel, smallvec![Value::Integer(99)]);
        let fact2 = fact_base.get(fact_id2).unwrap();

        let accepted2 = network.assert_fact(fact_id2, &fact2.fact);
        assert!(accepted2.is_empty());

        let memory = network.get_memory(mem_id).unwrap();
        assert!(memory.contains(fact_id1));
        assert!(!memory.contains(fact_id2));
    }

    #[test]
    fn alpha_network_assert_fact_no_matching_entry_returns_empty() {
        let mut network = AlphaNetwork::new();
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "person");
        let fact_id = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact = fact_base.get(fact_id).unwrap();

        // No entry node created, so no memories should accept the fact
        let accepted = network.assert_fact(fact_id, &fact.fact);
        assert!(accepted.is_empty());
    }

    #[test]
    fn alpha_network_retract_fact_removes_from_memories() {
        let mut network = AlphaNetwork::new();
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "person");
        let entry_type = AlphaEntryType::OrderedRelation(rel);

        let entry_node = network.create_entry_node(entry_type);
        let mem_id = network.create_memory(entry_node);

        let fact_id = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact = fact_base.get(fact_id).unwrap();

        network.assert_fact(fact_id, &fact.fact);

        let memory = network.get_memory(mem_id).unwrap();
        assert!(memory.contains(fact_id));

        network.retract_fact(fact_id, &fact.fact);

        let memory = network.get_memory(mem_id).unwrap();
        assert!(!memory.contains(fact_id));
    }

    #[test]
    fn alpha_network_multiple_memories_with_different_tests() {
        let mut network = AlphaNetwork::new();
        let mut fact_base = FactBase::new();
        let mut table = SymbolTable::new();

        let rel = Relation::intern(&mut table, "person");
        let entry_type = AlphaEntryType::OrderedRelation(rel);

        let entry_node = network.create_entry_node(entry_type);

        // First test: slot 0 == 42
        let test1 = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
        };
        let test_node1 = network.create_constant_test_node(entry_node, test1);
        let mem_id1 = network.create_memory(test_node1);

        // Second test: slot 0 == 99
        let test2 = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(99)),
        };
        let test_node2 = network.create_constant_test_node(entry_node, test2);
        let mem_id2 = network.create_memory(test_node2);

        // Assert fact with slot 0 = 42
        let fact_id = fact_base.assert_ordered(rel, smallvec![Value::Integer(42)]);
        let fact = fact_base.get(fact_id).unwrap();

        let accepted = network.assert_fact(fact_id, &fact.fact);

        // Should only reach mem1, not mem2
        assert_eq!(accepted.len(), 1);
        assert_eq!(accepted[0], mem_id1);

        let mem1 = network.get_memory(mem_id1).unwrap();
        let mem2 = network.get_memory(mem_id2).unwrap();

        assert!(mem1.contains(fact_id));
        assert!(!mem2.contains(fact_id));
    }

    // --- Test helpers for get_slot_value ---

    #[test]
    fn get_slot_value_ordered_fact() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(42), Value::Integer(99)],
        };
        let fact = Fact::Ordered(ordered);

        assert!(matches!(
            get_slot_value(&fact, SlotIndex::Ordered(0)),
            Some(Value::Integer(42))
        ));
        assert!(matches!(
            get_slot_value(&fact, SlotIndex::Ordered(1)),
            Some(Value::Integer(99))
        ));
        assert!(get_slot_value(&fact, SlotIndex::Ordered(2)).is_none());
    }

    #[test]
    fn get_slot_value_template_fact() {
        let mut temp: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template_id = temp.insert(());

        let template = crate::fact::TemplateFact {
            template_id,
            slots: Box::new([Value::Integer(42), Value::Integer(99)]),
        };
        let fact = Fact::Template(template);

        assert!(matches!(
            get_slot_value(&fact, SlotIndex::Template(0)),
            Some(Value::Integer(42))
        ));
        assert!(matches!(
            get_slot_value(&fact, SlotIndex::Template(1)),
            Some(Value::Integer(99))
        ));
        assert!(get_slot_value(&fact, SlotIndex::Template(2)).is_none());
    }

    #[test]
    fn get_slot_value_mismatched_slot_type_returns_none() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(42)],
        };
        let fact = Fact::Ordered(ordered);

        // Try to access with Template slot index
        assert!(get_slot_value(&fact, SlotIndex::Template(0)).is_none());
    }

    // --- Test constant test evaluation ---

    #[test]
    fn ordered_field_count_tests_enforce_exact_and_minimum_cardinality() {
        let mut table = SymbolTable::new();
        let relation = Relation::intern(&mut table, "test");
        for field_count in 0..=3 {
            let fact = Fact::Ordered(OrderedFact {
                relation,
                fields: (0..field_count).map(|_| Value::Integer(42)).collect(),
            });
            for min in 0..=3 {
                for max in [Some(min), None] {
                    let test = ConstantTest {
                        slot: SlotIndex::Ordered(0),
                        test_type: ConstantTestType::OrderedFieldCount { min, max },
                    };
                    let expected = if max.is_some() {
                        field_count == min
                    } else {
                        field_count >= min
                    };
                    assert_eq!(
                        evaluate_test(&fact, &test),
                        expected,
                        "field count {field_count}, bounds {min}..={max:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn ordered_field_count_tests_reject_template_facts() {
        let mut templates: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let fact = Fact::Template(crate::fact::TemplateFact {
            template_id: templates.insert(()),
            slots: Box::new([Value::Integer(42)]),
        });
        let test = ConstantTest {
            slot: SlotIndex::Template(0),
            test_type: ConstantTestType::OrderedFieldCount { min: 1, max: None },
        };
        assert!(!evaluate_test(&fact, &test));
    }

    #[test]
    fn field_disjunction_preserves_conjunctions_and_requires_existing_fields() {
        let mut table = SymbolTable::new();
        let relation = Relation::intern(&mut table, "test");
        let field = |test_type| ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type,
        };
        let test = field(ConstantTestType::Any(vec![
            vec![field(ConstantTestType::Equal(AtomKey::Integer(10)))],
            vec![
                field(compare(ComparisonOp::GreaterThan, 20)),
                field(compare(ComparisonOp::LessThan, 30)),
            ],
            vec![
                field(ConstantTestType::NotEqual(AtomKey::Integer(-1))),
                field(compare(ComparisonOp::LessThan, 0)),
            ],
        ]));
        for (value, expected) in [(10, true), (25, true), (-2, true), (-1, false), (30, false)] {
            let fact = Fact::Ordered(OrderedFact {
                relation,
                fields: smallvec![Value::Integer(value)],
            });
            assert_eq!(evaluate_test(&fact, &test), expected, "value {value}");
        }
        let empty = Fact::Ordered(OrderedFact {
            relation,
            fields: smallvec![],
        });
        assert!(!evaluate_test(&empty, &test));
        let unconditional = field(ConstantTestType::Any(vec![vec![]]));
        assert!(!evaluate_test(&empty, &unconditional));
        let fact = Fact::Ordered(OrderedFact {
            relation,
            fields: smallvec![Value::Integer(0)],
        });
        assert!(evaluate_test(&fact, &unconditional));
        assert!(!evaluate_test(&fact, &field(ConstantTestType::Any(vec![]))));
    }

    #[test]
    fn constant_test_equal_passes() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(42)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
        };

        assert!(evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_equal_fails() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(99)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
        };

        assert!(!evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_not_equal_passes() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(99)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::NotEqual(AtomKey::Integer(42)),
        };

        assert!(evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_not_equal_fails() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(42)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::NotEqual(AtomKey::Integer(42)),
        };

        assert!(!evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_on_void_fails() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Void],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
        };

        // Void can't be converted to AtomKey, so test should fail
        assert!(!evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_on_string() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let s = FerricString::new("hello", StringEncoding::Ascii).unwrap();
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::String(s.clone())],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::String(s)),
        };

        assert!(evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_equal_slot_passes() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "pair");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(7), Value::Integer(7)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(1),
            test_type: ConstantTestType::EqualSlot(SlotIndex::Ordered(0)),
        };

        assert!(evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_not_equal_slot_passes() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "pair");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(7), Value::Integer(8)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(1),
            test_type: ConstantTestType::NotEqualSlot(SlotIndex::Ordered(0)),
        };

        assert!(evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_equal_slot_offset_passes() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "pair");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(7), Value::Integer(8)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(1),
            test_type: compare_slot(ComparisonOp::Equal, 0, 1),
        };

        assert!(evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_greater_than_slot_offset_passes() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "pair");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(10), Value::Integer(8)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: compare_slot(ComparisonOp::GreaterThan, 1, 1),
        };

        assert!(evaluate_test(&fact, &test));
    }

    /// `(neq ?y (+ ?x 1))`: the sum wraps, a value of another type is unequal
    /// to it, and an operand that `+` cannot add fails the test.
    #[test]
    fn constant_test_not_equal_slot_offset_follows_neq_and_plus() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "pair");
        let word = table.intern_symbol("abc", StringEncoding::Ascii).unwrap();
        let passes = |first: Value, second: Value| {
            let fact = Fact::Ordered(OrderedFact {
                relation: rel,
                fields: smallvec![first, second],
            });
            let test = ConstantTest {
                slot: SlotIndex::Ordered(1),
                test_type: compare_slot(ComparisonOp::NotEqual, 0, 1),
            };
            evaluate_test(&fact, &test)
        };

        assert!(passes(Value::Integer(7), Value::Integer(9)));
        assert!(!passes(Value::Integer(7), Value::Integer(8)));
        assert!(passes(Value::Integer(7), Value::Float(8.0)));
        assert!(!passes(Value::Float(7.0), Value::Float(8.0)));
        assert!(!passes(Value::Integer(i64::MAX), Value::Integer(i64::MIN)));
        assert!(passes(Value::Integer(5), Value::Symbol(word)));
        assert!(!passes(Value::Symbol(word), Value::Integer(5)));
        assert!(passes(Value::Integer(5), Value::Float(f64::NAN)));
    }

    #[test]
    fn constant_test_greater_than_numeric_passes() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Integer(7)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: compare(ComparisonOp::GreaterThan, 5),
        };

        assert!(evaluate_test(&fact, &test));
    }

    #[test]
    fn constant_test_less_or_equal_numeric_fails_on_non_numeric() {
        let mut table = SymbolTable::new();
        let rel = Relation::intern(&mut table, "test");
        let sym = table.intern_symbol("alpha", StringEncoding::Ascii).unwrap();
        let ordered = OrderedFact {
            relation: rel,
            fields: smallvec![Value::Symbol(sym)],
        };
        let fact = Fact::Ordered(ordered);

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: compare(ComparisonOp::LessOrEqual, 5),
        };

        assert!(!evaluate_test(&fact, &test));
    }
}

#[cfg(test)]
mod proptests {
    use super::*;
    use crate::symbol::SymbolTable;
    use proptest::prelude::*;
    use smallvec::smallvec;

    proptest! {
        #[test]
        fn insert_and_remove_n_facts_leaves_memory_empty(count in 1..50_usize) {
            let mut mem = AlphaMemory::new(AlphaMemoryId(0));
            let mut fact_base = FactBase::new();
            let mut table = SymbolTable::new();

            let rel = Relation::intern(&mut table, "test");
            let mut fact_ids = Vec::new();

            // Insert N facts
            #[allow(clippy::cast_possible_wrap)] // count is always < 50 in this test
            for i in 0..count {
                let fact_id = fact_base.assert_ordered(rel, smallvec![Value::Integer(i as i64)]);
                let fact = fact_base.get(fact_id).unwrap();
                mem.insert(fact_id, &fact.fact);
                fact_ids.push(fact_id);
            }

            prop_assert_eq!(mem.len(), count);

            // Remove all facts
            for fact_id in fact_ids {
                let fact = fact_base.get(fact_id).unwrap();
                mem.remove(fact_id, &fact.fact);
            }

            prop_assert!(mem.is_empty());
        }

        #[test]
        fn assert_fact_always_reaches_matching_entry_memory(values in prop::collection::vec(any::<i64>(), 1..20)) {
            let mut network = AlphaNetwork::new();
            let mut fact_base = FactBase::new();
            let mut table = SymbolTable::new();

            let rel = Relation::intern(&mut table, "test");
            let entry_type = AlphaEntryType::OrderedRelation(rel);

            let entry_node = network.create_entry_node(entry_type);
            let mem_id = network.create_memory(entry_node);

            for value in values {
                let fact_id = fact_base.assert_ordered(rel, smallvec![Value::Integer(value)]);
                let fact = fact_base.get(fact_id).unwrap();

                let accepted = network.assert_fact(fact_id, &fact.fact);

                // Should always reach the entry memory
                prop_assert_eq!(accepted.len(), 1);
                prop_assert_eq!(accepted[0], mem_id);

                let memory = network.get_memory(mem_id).unwrap();
                prop_assert!(memory.contains(fact_id));
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
