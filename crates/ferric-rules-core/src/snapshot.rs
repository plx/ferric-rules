//! Fallible invariant checks shared by snapshot restoration and debug assertions.

/// A snapshot validation failure, before any runtime state is accepted.
///
/// Resource limits remain distinct from malformed graph or value metadata.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SnapshotValidationError {
    /// Persisted identities, indexes, values, or graph links are inconsistent.
    #[error("{0}")]
    InvalidState(String),
    /// Validation reached a supported resource boundary.
    #[error("snapshot exceeds the {0} limit")]
    LimitExceeded(&'static str),
}

impl From<String> for SnapshotValidationError {
    fn from(message: String) -> Self {
        Self::InvalidState(message)
    }
}

impl From<&str> for SnapshotValidationError {
    fn from(message: &str) -> Self {
        Self::InvalidState(message.to_owned())
    }
}

macro_rules! require {
    ($condition:expr $(,)?) => {
        if !$condition { return Err(stringify!($condition).to_owned().into()); }
    };
    ($condition:expr, $($message:tt)+) => {
        if !$condition { return Err(format!($($message)+).into()); }
    };
}
pub(crate) use require;

macro_rules! require_eq {
    ($left:expr, $right:expr $(,)?) => {
        crate::snapshot::require!($left == $right, "inconsistent {} and {}", stringify!($left), stringify!($right))
    };
    ($left:expr, $right:expr, $($message:tt)+) => {
        crate::snapshot::require!($left == $right, $($message)+)
    };
}
pub(crate) use require_eq;

/// The most that a counter of tokens can stand at. An engine cannot count any
/// further than from here to the largest `u64`, so a counter that passes this
/// check never overflows.
pub(crate) const MAX_TOKEN_COUNTER: u64 = u64::MAX / 2;

use std::collections::hash_map::Entry;

use crate::comparison::TestOutcome;
use crate::fact::{Fact, FactBase, FactId};
use crate::ncc::{NccGroup, NccGroupId, NccGroupKey};
use crate::ordered_set::OrderedSet;
use crate::symbol::SymbolTable;
use crate::value::{AtomKey, FactAddress, Value};

fn validate_index_key_metadata(
    actual: &AtomKey,
    expected: &AtomKey,
) -> Result<(), SnapshotValidationError> {
    // Key equality deliberately ignores an address's cached public spelling.
    // Index rebuilds must compare that metadata against the source value too.
    if let (AtomKey::FactAddress(actual), AtomKey::FactAddress(expected)) = (actual, expected) {
        require!(
            actual.public_index() == expected.public_index(),
            "inconsistent fact address index metadata"
        );
    }
    Ok(())
}

impl SymbolTable {
    #[doc(hidden)]
    pub fn validate_snapshot(&self) -> Result<(), String> {
        self.validate_snapshot_checked()
            .map_err(|error| error.to_string())
    }

    /// Validate while retaining the distinction between malformed state and resource limits.
    #[doc(hidden)]
    pub fn validate_snapshot_checked(&self) -> Result<(), SnapshotValidationError> {
        require_eq!(self.ascii_strings.len(), self.ascii_to_id.len());
        require_eq!(self.utf8_strings.len(), self.utf8_to_id.len());
        for (index, text) in self.ascii_strings.iter().enumerate() {
            require!(text.is_ascii(), "non-ASCII entry in ASCII symbol pool");
            require!(
                self.ascii_to_id
                    .get(text)
                    .is_some_and(|id| *id as usize == index),
                "invalid ASCII symbol index"
            );
        }
        for (index, text) in self.utf8_strings.iter().enumerate() {
            require!(
                self.utf8_to_id
                    .get(text)
                    .is_some_and(|id| *id as usize == index),
                "invalid UTF-8 symbol index"
            );
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn validate_snapshot_value(&self, value: &Value) -> Result<(), String> {
        self.validate_snapshot_value_checked(value)
            .map_err(|error| error.to_string())
    }

    /// Validate while retaining the distinction between malformed state and resource limits.
    #[doc(hidden)]
    pub fn validate_snapshot_value_checked(
        &self,
        value: &Value,
    ) -> Result<(), SnapshotValidationError> {
        let mut pending = vec![(value, 0_usize)];
        let mut count = 0_usize;
        while let Some((value, depth)) = pending.pop() {
            count += 1;
            snapshot_limit(count <= 1_000_000, "1,000,000-item value")?;
            snapshot_limit(depth <= 32, "32-level value")?;
            match value {
                Value::ExternalAddress(_) => {
                    return Err("snapshot contains unsupported external identity"
                        .to_owned()
                        .into())
                }
                Value::Symbol(symbol) => require!(
                    self.resolve_symbol_str(*symbol).is_some(),
                    "dangling symbol in snapshot value"
                ),
                Value::InstanceName(name) => require!(
                    self.resolve_symbol_str(name.as_symbol()).is_some(),
                    "dangling instance name in snapshot value"
                ),
                Value::String(crate::string::FerricString::Ascii(bytes)) => {
                    require!(bytes.is_ascii(), "invalid ASCII string value");
                }
                Value::Multifield(fields) => {
                    pending.extend(fields.iter().map(|item| (item, depth + 1)));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl FactBase {
    /// Check a rule-language address against persisted working-memory metadata.
    #[doc(hidden)]
    pub fn validate_snapshot_fact_address(
        &self,
        address: &FactAddress,
        epoch: u64,
        initial_fact_id: Option<crate::fact::FactId>,
        zero_based: bool,
    ) -> Result<(), String> {
        self.validate_snapshot_fact_address_checked(address, epoch, initial_fact_id, zero_based)
            .map_err(|error| error.to_string())
    }

    /// Validate while retaining the distinction between malformed state and resource limits.
    #[doc(hidden)]
    pub fn validate_snapshot_fact_address_checked(
        &self,
        address: &FactAddress,
        epoch: u64,
        initial_fact_id: Option<crate::fact::FactId>,
        zero_based: bool,
    ) -> Result<(), SnapshotValidationError> {
        use slotmap::Key;
        let Some(id) = address.fact_id() else {
            return Ok(());
        };
        let address_epoch = address.epoch().expect("real address has epoch");
        let timestamp = address.timestamp().expect("real address has timestamp");
        let index = address.public_index().expect("real address has index");
        require!(!id.is_null(), "null fact address key");
        require!(address_epoch <= epoch, "fact address has future epoch");
        require!(
            timestamp.get() < u64::MAX,
            "fact address has exhausted timestamp"
        );
        require!(
            index <= timestamp.get() + 1,
            "fact address index exceeds assertion timestamp"
        );
        require!(
            index == 0 || index == timestamp.get() || index == timestamp.get() + 1,
            "fact address has impossible historical public index"
        );
        if address_epoch == epoch {
            require!(
                timestamp < self.next_timestamp,
                "fact address has future timestamp"
            );
            let expected = if initial_fact_id == Some(id) {
                let initial = self
                    .get(id)
                    .ok_or("fact address has missing initial fact")?;
                require!(
                    initial.timestamp == timestamp,
                    "fact address has inconsistent initial timestamp"
                );
                if zero_based {
                    timestamp.get()
                } else {
                    0
                }
            } else if zero_based
                || initial_fact_id
                    .and_then(|id| self.get(id))
                    .is_some_and(|initial| initial.timestamp < timestamp)
            {
                timestamp.get()
            } else {
                timestamp.get() + 1
            };
            require!(
                index == expected,
                "fact address has inconsistent public index"
            );
            if let Some(entry) = self.get(id) {
                require!(
                    timestamp <= entry.timestamp,
                    "fact address precedes key allocation"
                );
            }
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn validate_snapshot(&self, symbols: &SymbolTable) -> Result<(), String> {
        self.validate_snapshot_checked(symbols)
            .map_err(|error| error.to_string())
    }

    /// Validate while retaining the distinction between malformed state and resource limits.
    #[doc(hidden)]
    pub fn validate_snapshot_checked(
        &self,
        symbols: &SymbolTable,
    ) -> Result<(), SnapshotValidationError> {
        // MAX is the exhausted sentinel. Checked insertion preserves this state
        // for reads, retraction, persistence, and reset instead of wrapping.
        let mut timestamps = rustc_hash::FxHashSet::default();
        let mut by_template = rustc_hash::FxHashMap::default();
        let mut by_relation = rustc_hash::FxHashMap::default();
        for (id, entry) in &self.facts {
            require_eq!(id, entry.id);
            require!(
                entry.timestamp < self.next_timestamp,
                "fact timestamp exceeds next timestamp"
            );
            require!(
                timestamps.insert(entry.timestamp),
                "duplicate fact timestamp"
            );
            let values = match &entry.fact {
                Fact::Ordered(fact) => {
                    require!(
                        symbols.resolve_symbol_str(fact.relation).is_some(),
                        "dangling ordered relation"
                    );
                    by_relation
                        .entry(fact.relation)
                        .or_insert_with(rustc_hash::FxHashSet::default)
                        .insert(id);
                    fact.fields.as_slice()
                }
                Fact::Template(fact) => {
                    by_template
                        .entry(fact.template_id)
                        .or_insert_with(rustc_hash::FxHashSet::default)
                        .insert(id);
                    fact.slots.as_ref()
                }
            };
            for value in values {
                symbols.validate_snapshot_value_checked(value)?;
            }
        }
        require!(
            by_template == self.by_template,
            "inconsistent template fact index"
        );
        let mut actual_relations = rustc_hash::FxHashMap::default();
        for (pool, ascii) in [
            (&self.by_relation.ascii, true),
            (&self.by_relation.utf8, false),
        ] {
            for (index, ids) in pool.iter().enumerate() {
                if let Some(ids) = ids {
                    let index = u32::try_from(index).map_err(|_| {
                        SnapshotValidationError::LimitExceeded("32-bit relation index")
                    })?;
                    let symbol = crate::symbol::Symbol(if ascii {
                        crate::symbol::SymbolId::Ascii(index)
                    } else {
                        crate::symbol::SymbolId::Utf8(index)
                    });
                    require!(!ids.is_empty(), "empty ordered fact index");
                    actual_relations.insert(symbol, ids.clone());
                }
            }
        }
        require!(
            by_relation == actual_relations,
            "inconsistent ordered fact index"
        );
        Ok(())
    }
}

use crate::alpha::{AlphaEntryType, AlphaMemory, AlphaMemoryId, AlphaNode, ConstantTestType};
use crate::beta::{BetaNode, JoinTest, JoinTestType, RuleId, RuleVariables};
use crate::binding::{BoundField, BoundSlots, VarId, VarMap};
use crate::fact_values::ValuePlace;
use crate::rete::ReteNetwork;
use crate::sequence::{SequencePattern, SplitEvent, SplitView};
use crate::token::{HeldValues, NodeId, TestValues, TokenId};
use std::ops::ControlFlow;

// Source compilation allows 64 total condition nodes and 64 alpha value tests,
// with one additional ordered field-count test per alpha path.
// Each condition contributes at most one node to a beta parent chain; an NCC
// partner substitutes for its wrapper on a subnetwork path. Include root and
// terminal. Partner callbacks need their own nesting/cycle bound below.
const MAX_ALPHA_DEPTH: usize = 64;
const MAX_BETA_PATH_NODES: usize = 66;
// Each of the four supported source quantifier levels can lower a
// multi-pattern exists into two NCC wrappers. This is a compiled callback
// dependency bound, separate from source syntax and the beta parent path.
const MAX_COMPILED_NCC_DEPTH: usize = 8;
const MAX_VALIDATION_WORK: usize = 10_000_000;
/// Snapshots leave out what partial matches hold of their facts. That can be much more than
/// their own size, since any number of partial matches can hold a part of the same fact.
const MAX_RESTORED_BYTES: usize = 64 * 1024 * 1024;
/// String bytes a comparison may read per operation of the validation allowance.
/// Comparing one such block takes about as long as any other operation.
const COMPARED_BYTES_PER_OPERATION: usize = 64;

fn snapshot_limit(allowed: bool, limit: &'static str) -> Result<(), SnapshotValidationError> {
    if allowed {
        Ok(())
    } else {
        Err(SnapshotValidationError::LimitExceeded(limit))
    }
}

impl VarMap {
    #[doc(hidden)]
    pub fn validate_snapshot(&self, symbols: &SymbolTable) -> Result<(), String> {
        self.validate_snapshot_checked(symbols)
            .map_err(|error| error.to_string())
    }

    /// Validate while retaining the distinction between malformed state and resource limits.
    #[doc(hidden)]
    pub fn validate_snapshot_checked(
        &self,
        symbols: &SymbolTable,
    ) -> Result<(), SnapshotValidationError> {
        require_eq!(self.by_id.len(), self.by_name.len());
        snapshot_limit(self.by_id.len() <= 65_536, "65,536 rule variables")?;
        for (index, symbol) in self.by_id.iter().enumerate() {
            require!(
                symbols.resolve_symbol_str(*symbol).is_some(),
                "invalid variable symbol"
            );
            require!(
                self.by_name
                    .get(symbol)
                    .is_some_and(|id| usize::from(id.0) == index),
                "inconsistent variable map"
            );
        }
        Ok(())
    }
}

/// Work bound for graph membership validation (including negative/exists joins).
/// A large but valid engine may exceed this supported snapshot boundary.
struct Work(usize);
impl Work {
    fn step(&mut self) -> Result<(), SnapshotValidationError> {
        self.spend(1)
    }

    fn spend(&mut self, count: usize) -> Result<(), SnapshotValidationError> {
        self.0 = self
            .0
            .checked_sub(count)
            .ok_or(SnapshotValidationError::LimitExceeded("validation work"))?;
        Ok(())
    }
}

/// The storage that restoration may take for what a snapshot leaves out, in bytes.
struct Storage(usize);
impl Storage {
    fn spend(&mut self, bytes: usize) -> Result<(), SnapshotValidationError> {
        let left = self.0.checked_sub(bytes);
        self.0 = left.ok_or(SnapshotValidationError::LimitExceeded(
            "64 MiB partial match value",
        ))?;
        Ok(())
    }

    /// Hold so many values, not counting those that need room elsewhere.
    fn hold(&mut self, count: usize) -> Result<(), SnapshotValidationError> {
        self.spend(count.saturating_mul(std::mem::size_of::<Option<crate::binding::ValueRef>>()))
    }
}

/// Work to copy every value of `fact`, counting string bytes and nested
/// multifields. It bounds copying or comparing any capture of the fact.
fn fact_value_cost(fact: &Fact, work: &mut Work) -> Result<usize, SnapshotValidationError> {
    let values = match fact {
        Fact::Ordered(fact) => fact.fields.as_slice(),
        Fact::Template(fact) => fact.slots.as_ref(),
    };
    let mut value_cost = 0_usize;
    let mut pending = vec![values];
    while let Some(values) = pending.pop() {
        for value in values {
            let cost = match value {
                Value::String(text) => text.as_bytes().len().saturating_add(1),
                Value::Multifield(fields) => {
                    pending.push(fields.as_slice());
                    1
                }
                _ => 1,
            };
            work.spend(cost)?;
            value_cost = value_cost.saturating_add(cost);
        }
    }
    Ok(value_cost)
}

/// Work to traverse a constant test, including every alternative.
fn constant_test_cost(test: &crate::alpha::ConstantTest) -> usize {
    let mut pending = vec![test];
    let mut cost = 0_usize;
    while let Some(test) = pending.pop() {
        cost = cost.saturating_add(1);
        match &test.test_type {
            ConstantTestType::EqualAny(values) => cost = cost.saturating_add(values.len()),
            ConstantTestType::Any(branches) => {
                cost = cost.saturating_add(branches.len());
                pending.extend(branches.iter().flatten());
            }
            ConstantTestType::Sequence(plan) => {
                cost = cost.saturating_add(plan.logical_width() + plan.segments.len());
                pending.extend(&plan.tests);
            }
            _ => {}
        }
    }
    cost
}

/// Work to view one split and run its tests, before any capture is copied.
fn split_cost(sequence: &SequencePattern, tests: &[JoinTest]) -> usize {
    sequence.tests.iter().fold(
        sequence.logical_width() + sequence.segments.len() + tests.len() + 1,
        |cost, test| cost.saturating_add(constant_test_cost(test)),
    )
}

/// Whether two keys of NCC groups agree, charging for the contents that this reads.
fn compare_keys(
    key: &NccGroupKey,
    other: &NccGroupKey,
    work: &mut Work,
) -> Result<bool, SnapshotValidationError> {
    work.step()?;
    if key.is(other) {
        return Ok(true);
    }
    let mut cost = key.values().len();
    let mut same = |value: &crate::binding::ValueRef, other: &crate::binding::ValueRef| {
        value.is(other)
            || compare_values(
                std::slice::from_ref(value),
                std::slice::from_ref(other),
                &mut cost,
            )
    };
    let mut pairs = key.values().iter().zip(other.values());
    let agree = pairs.all(|pair| match pair {
        (Some(value), Some(other)) => same(value, other),
        (None, None) => true,
        _ => false,
    });
    work.spend(cost)?;
    Ok(agree && key.values().len() == other.values().len())
}

/// Compare two value lists as [`Value::structural_eq`] does, adding the work to
/// `cost`. The comparison stops at the first difference, and lengths differ
/// before contents do, so only what it reads is charged.
fn compare_values(values: &[Value], others: &[Value], cost: &mut usize) -> bool {
    values.len() == others.len()
        && values.iter().zip(others).all(|(value, other)| {
            *cost = cost.saturating_add(1);
            match (value, other) {
                (Value::Multifield(value), Value::Multifield(other)) => {
                    compare_values(value.as_slice(), other.as_slice(), cost)
                }
                (Value::String(value), Value::String(other)) if value.len() == other.len() => {
                    *cost = cost.saturating_add(value.len() / COMPARED_BYTES_PER_OPERATION);
                    value == other
                }
                _ => value.structural_eq(other),
            }
        })
}

/// Work that `test` spends comparing a capture with a bound multifield in
/// place. `split_cost` counts the test itself, which is all that any other
/// comparison takes.
fn capture_join_cost(split: &SplitView<'_>, parent: &impl HeldValues, test: &JoinTest) -> usize {
    let mut cost = 0;
    if matches!(test.test_type, JoinTestType::Equal | JoinTestType::NotEqual) {
        let bound = parent.held(test.beta_var).map(|value| &**value);
        if let (Some(values), Some(Value::Multifield(bound))) =
            (split.capture(test.alpha_slot), bound)
        {
            compare_values(values, bound.as_slice(), &mut cost);
        }
    }
    cost
}

/// Whether some split of `fact` satisfies the plan and the join tests.
/// Bound join fields prune the search exactly as they do at runtime. What is
/// left is still combinatorial, so every capture length it tries is charged
/// before it runs, including those its tests reject. Each step of a plan whose
/// tests read a capture is also charged for copying and comparing one, as is a
/// split those tests copied one for. What a join reads to compare a capture with
/// a bound multifield is charged at the next event of the search, so the search
/// overruns its allowance by the comparisons of one step at most.
fn any_sequence_match(
    fact: &Fact,
    parent: &impl HeldValues,
    tests: &[JoinTest],
    sequence: &SequencePattern,
    work: &mut Work,
) -> Result<bool, SnapshotValidationError> {
    let value_cost = fact_value_cost(fact, work)?;
    let split_cost = split_cost(sequence, tests);
    let copy_cost = value_cost.saturating_mul(2);
    let step_cost = if sequence_tests_read_captures(sequence) {
        split_cost.saturating_add(copy_cost)
    } else {
        split_cost
    };
    work.spend(split_cost)?;
    // Comparison work since the last event. The filter can only reject a
    // prefix, so the visitor and the end of the search report the limit.
    let compared = std::cell::Cell::new(0_usize);
    let search = sequence.search_with_prefix(
        fact,
        &mut |split, checked, complete| {
            crate::rete::ready_join_tests(split, checked, complete, tests).all(|test| {
                let cost = capture_join_cost(split, parent, test);
                compared.set(compared.get().saturating_add(cost));
                crate::rete::split_join_test_matches(split, parent, test)
            })
        },
        &mut |event| {
            let (cost, next) = match event {
                SplitEvent::Step => (step_cost, ControlFlow::Continue(())),
                SplitEvent::Match(split) => (
                    if split.copied_capture() { copy_cost } else { 0 },
                    ControlFlow::Break(Ok(true)),
                ),
            };
            match work.spend(compared.take().saturating_add(cost)) {
                Ok(()) => next,
                Err(error) => ControlFlow::Break(Err(error)),
            }
        },
    );
    match search {
        ControlFlow::Break(result) => result,
        ControlFlow::Continue(()) => work.spend(compared.take()).map(|()| false),
    }
}

/// Whether any test of the plan reads a capture, which copies it.
fn sequence_tests_read_captures(sequence: &SequencePattern) -> bool {
    let fields: Vec<_> = sequence
        .segments
        .iter()
        .flat_map(|segment| &segment.fields)
        .collect();
    let capture = |slot: crate::alpha::SlotIndex| {
        let crate::alpha::SlotIndex::Ordered(index) = slot else {
            return false;
        };
        fields
            .get(index)
            .is_some_and(|field| **field == crate::sequence::SequenceField::Multi)
    };
    let mut pending: Vec<_> = sequence.tests.iter().collect();
    while let Some(test) = pending.pop() {
        if let ConstantTestType::Any(branches) = &test.test_type {
            pending.extend(branches.iter().flatten());
        }
        if capture(test.slot)
            || matches!(
                test.test_type,
                ConstantTestType::EqualSlot(slot)
                    | ConstantTestType::NotEqualSlot(slot)
                    | ConstantTestType::CompareSlot(_, slot)
                    if capture(slot)
            )
        {
            return true;
        }
    }
    false
}

/// The address that a join binds for the fact of one of its tokens.
fn bound_address(entry: &crate::fact::FactEntry, fact_epoch: u64) -> crate::binding::ValueRef {
    let index = entry.timestamp.get();
    let address = FactAddress::new(entry.id, fact_epoch, entry.timestamp, index);
    crate::binding::ValueRef::new(Value::FactAddress(address))
}

fn validate_sequence_plan(
    sequence: &SequencePattern,
    tests: &[JoinTest],
    bindings: Option<&BoundSlots>,
    symbols: &SymbolTable,
    work: &mut Work,
) -> Result<(), SnapshotValidationError> {
    let bound = bindings.map_or(0, BoundSlots::len);
    work.spend(split_cost(sequence, tests).saturating_add(bound))?;
    snapshot_limit(
        crate::alpha::constant_test_count(&sequence.tests) <= MAX_ALPHA_DEPTH,
        "64 tests per sequence pattern",
    )?;
    sequence.validate()?;
    let valid_slot = sequence.logical_slot_validator();
    require!(
        tests.iter().all(|test| valid_slot(test.alpha_slot))
            && bindings
                .into_iter()
                .flat_map(BoundSlots::iter)
                .flatten()
                .all(valid_slot),
        "sequence join has an invalid logical field"
    );
    for test in &sequence.tests {
        validate_constant(test, symbols)?;
    }
    Ok(())
}

fn same_members<T: Eq + std::hash::Hash>(actual: &[T], expected: &[T]) -> bool {
    let unique: rustc_hash::FxHashSet<_> = actual.iter().collect();
    actual.len() == expected.len()
        && unique.len() == actual.len()
        && expected.iter().all(|id| unique.contains(id))
}

/// What NCC nodes have in common that differ only in the test CEs after the group: the node
/// before it, its last one, and what else its results are tied to.
type GroupConditions<'n> = (NodeId, NodeId, &'n [BoundField]);

/// The partial matches and results of NCC nodes with the same conditions, by what they
/// have to agree on. Rules with other test CEs after a group have a node each, but these
/// have all tokens in common.
struct GroupMembers<'n> {
    /// What the conditions read.
    correlated: &'n std::sync::Arc<[BoundField]>,
    /// The set of tokens that agree with each other, by its number.
    sets: rustc_hash::FxHashMap<TokenId, usize>,
    keys: Vec<NccGroupKey>,
    /// The sets by the hashes of their keys.
    by_hash: rustc_hash::FxHashMap<u64, Vec<usize>>,
}

impl<'n> GroupMembers<'n> {
    fn new(correlated: &'n std::sync::Arc<[BoundField]>) -> Self {
        Self {
            correlated,
            sets: rustc_hash::FxHashMap::default(),
            keys: Vec::new(),
            by_hash: rustc_hash::FxHashMap::default(),
        }
    }

    /// Check that another node reads the same.
    fn reads_as(
        &self,
        correlated: &std::sync::Arc<[BoundField]>,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        work.step()?;
        if !std::sync::Arc::ptr_eq(self.correlated, correlated) {
            work.spend(correlated.len())?;
            require!(
                self.correlated == correlated,
                "NCC nodes with the same conditions read other values"
            );
        }
        Ok(())
    }

    /// The set that a token belongs to.
    fn set_of(
        &mut self,
        token: TokenId,
        tokens: &crate::token::TokenStore,
        work: &mut Work,
    ) -> Result<usize, SnapshotValidationError> {
        work.step()?;
        if let Some(&set) = self.sets.get(&token) {
            return Ok(set);
        }
        work.spend(MAX_BETA_PATH_NODES + self.correlated.len())?;
        let key = crate::rete::group_key(tokens, token, self.correlated);
        let alike = self.by_hash.entry(key.stored_hash()).or_default();
        for &set in &*alike {
            if compare_keys(&self.keys[set], &key, work)? {
                self.sets.insert(token, set);
                return Ok(set);
            }
        }
        let set = self.keys.len();
        alike.push(set);
        self.keys.push(key);
        self.sets.insert(token, set);
        Ok(set)
    }

    /// Whether the key of a group is that of a set. The groups of all nodes share one
    /// after [`ReteNetwork::restore`], so it takes little to ask that for each of them.
    fn has_key(
        &mut self,
        set: usize,
        key: &NccGroupKey,
        work: &mut Work,
    ) -> Result<bool, SnapshotValidationError> {
        let same = compare_keys(&self.keys[set], key, work)?;
        if same {
            self.keys[set] = key.clone();
        }
        Ok(same)
    }
}

/// How a node compares the facts of an alpha memory with the partial matches of the node
/// before it. Rules that differ only in a test CE have nodes of their own that compare
/// alike, so each pair is compared once for all of them, as in `rete/compare.rs`.
#[derive(PartialEq, Eq, Hash)]
struct Comparisons<'n> {
    parent: NodeId,
    alpha_memory: AlphaMemoryId,
    tests: &'n [JoinTest],
    sequence: Option<&'n SequencePattern>,
}

/// The nodes of a network by their place in a walk that goes through everything
/// below a node before it leaves the node.
struct NodePlaces(rustc_hash::FxHashMap<NodeId, (usize, usize)>);

impl NodePlaces {
    /// Walk a graph whose nodes and links have been checked.
    fn new(beta: &crate::beta::BetaNetwork) -> Self {
        let mut places = rustc_hash::FxHashMap::default();
        let mut entered = 0;
        let mut pending = vec![(beta.root_id, false)];
        while let Some((id, done)) = pending.pop() {
            if done {
                if let Some((_, last)) = places.get_mut(&id) {
                    *last = entered;
                }
                continue;
            }
            entered += 1;
            places.insert(id, (entered, entered));
            pending.push((id, true));
            let below = beta.nodes.get(&id).map_or(&[][..], children);
            pending.extend(below.iter().map(|&child| (child, false)));
        }
        Self(places)
    }

    /// Whether everything that reaches `node` has passed through `other`.
    fn is_behind(&self, node: NodeId, other: NodeId) -> bool {
        match (self.0.get(&node), self.0.get(&other)) {
            (Some((place, _)), Some((first, last))) => first < place && place <= last,
            _ => false,
        }
    }
}

fn validate_constant(
    test: &crate::alpha::ConstantTest,
    symbols: &SymbolTable,
) -> Result<(), SnapshotValidationError> {
    use crate::alpha::ConstantTestType as Test;
    snapshot_limit(
        crate::alpha::constant_test_count(std::slice::from_ref(test)) <= MAX_ALPHA_DEPTH,
        "64 tests per constant constraint",
    )?;
    let mut pending = vec![(test, false)];
    while let Some((test, nested)) = pending.pop() {
        match &test.test_type {
            Test::Equal(value) | Test::NotEqual(value) | Test::Compare(_, value) => {
                require!(
                    !matches!(value, crate::value::AtomKey::FactAddress(_)),
                    "fact address cannot be a source constant"
                );
                symbols.validate_snapshot_value_checked(&value.to_value())?;
            }
            Test::EqualAny(values) => {
                for value in values {
                    require!(
                        !matches!(value, crate::value::AtomKey::FactAddress(_)),
                        "fact address cannot be a source constant"
                    );
                    symbols.validate_snapshot_value_checked(&value.to_value())?;
                }
            }
            Test::Any(branches) => {
                pending.extend(branches.iter().flatten().map(|test| (test, true)));
            }
            Test::Sequence(plan) if !nested => {
                snapshot_limit(
                    crate::alpha::constant_test_count(&plan.tests) <= MAX_ALPHA_DEPTH,
                    "64 tests per sequence pattern",
                )?;
                plan.validate()?;
                pending.extend(plan.tests.iter().map(|test| (test, true)));
            }
            Test::OrderedFieldCount { .. } | Test::Sequence(_) if nested => {
                return Err("field disjunction contains a whole-fact constraint"
                    .to_string()
                    .into());
            }
            _ => {}
        }
    }
    Ok(())
}

fn children(node: &BetaNode) -> &[NodeId] {
    match node {
        BetaNode::Root { children, .. }
        | BetaNode::Join { children, .. }
        | BetaNode::Predicate { children, .. }
        | BetaNode::Negative { children, .. }
        | BetaNode::Ncc { children, .. }
        | BetaNode::Exists { children, .. } => children,
        BetaNode::Terminal { .. } | BetaNode::NccPartner { .. } => &[],
    }
}
fn parent(node: &BetaNode) -> Option<NodeId> {
    match node {
        BetaNode::Root { .. } => None,
        BetaNode::Join { parent, .. }
        | BetaNode::Predicate { parent, .. }
        | BetaNode::Terminal { parent, .. }
        | BetaNode::Negative { parent, .. }
        | BetaNode::Ncc { parent, .. }
        | BetaNode::NccPartner { parent, .. }
        | BetaNode::Exists { parent, .. } => Some(*parent),
    }
}

impl ReteNetwork {
    /// Validate persisted graph identities, runtime memberships, and reverse indexes.
    #[doc(hidden)]
    pub fn validate_snapshot(&self, facts: &FactBase, symbols: &SymbolTable) -> Result<(), String> {
        self.validate_snapshot_checked(facts, symbols)
            .map_err(|error| error.to_string())
    }

    /// Validate while retaining the distinction between malformed state and resource limits.
    /// What tokens hold of their facts is not looked at, as [`Self::restore`] finds it.
    #[doc(hidden)]
    #[allow(clippy::too_many_lines)]
    pub fn validate_snapshot_checked(
        &self,
        facts: &FactBase,
        symbols: &SymbolTable,
    ) -> Result<(), SnapshotValidationError> {
        self.validate_consistency()?;
        self.validate_block_orders()?;
        require!(
            self.beta.late_bindings.is_empty(),
            "snapshot has an unfinished rule installation"
        );
        let mut work = Work(MAX_VALIDATION_WORK);
        self.validate_alpha_snapshot(facts, symbols, &mut work)?;
        let alpha_entries = self.alpha_memory_entry_types(&mut work)?;

        // MAX is a valid exhausted sentinel; rule loading checks capacity before
        // reclaiming or installing anything. Existing graph IDs remain below it.
        let root = self.beta.root_id;
        require!(
            matches!(self.beta.nodes.get(&root), Some(BetaNode::Root { .. })),
            "missing beta root"
        );
        let mut owned_memories = rustc_hash::FxHashSet::default();
        let mut owned_negative = rustc_hash::FxHashSet::default();
        let mut owned_exists = rustc_hash::FxHashSet::default();
        let mut owned_ncc = rustc_hash::FxHashSet::default();
        for (&id, node) in &self.beta.nodes {
            work.step()?;
            require!(
                id.0 < self.beta.next_node_id,
                "beta node exceeds allocation counter"
            );
            if let Some(parent_id) = parent(node) {
                let parent_node = self
                    .beta
                    .nodes
                    .get(&parent_id)
                    .ok_or("dangling beta parent")?;
                require!(
                    children(parent_node).contains(&id),
                    "beta parent lacks reciprocal child"
                );
                let mut ancestor = Some(parent_id);
                let mut seen = rustc_hash::FxHashSet::default();
                seen.insert(id);
                while let Some(next) = ancestor {
                    work.step()?;
                    require!(seen.insert(next), "cyclic beta graph");
                    snapshot_limit(seen.len() <= MAX_BETA_PATH_NODES, "66 nodes per beta path")?;
                    ancestor = parent(self.beta.nodes.get(&next).ok_or("dangling beta ancestor")?);
                }
            } else {
                require_eq!(id, root);
            }
            require!(
                children(node)
                    .iter()
                    .collect::<rustc_hash::FxHashSet<_>>()
                    .len()
                    == children(node).len(),
                "duplicate beta child"
            );
            for child in children(node) {
                require!(
                    self.beta.nodes.get(child).and_then(parent) == Some(id),
                    "beta child has wrong parent"
                );
            }
            match node {
                BetaNode::Terminal { complexity, .. } => {
                    require!(*complexity <= 0x07ff, "invalid terminal complexity");
                }
                BetaNode::Join {
                    sequence: Some(sequence),
                    alpha_memory,
                    tests,
                    bindings,
                    ..
                } => {
                    validate_sequence_plan(sequence, tests, Some(bindings), symbols, &mut work)?;
                    let entry = alpha_entries
                        .get(alpha_memory)
                        .ok_or("sequence plan has no alpha source")?;
                    require!(
                        sequence.is_ordered()
                            == matches!(entry, AlphaEntryType::OrderedRelation(_)),
                        "sequence plan and alpha source have different fact kinds"
                    );
                }
                BetaNode::Negative {
                    sequence: Some(sequence),
                    alpha_memory,
                    tests,
                    search,
                    ..
                }
                | BetaNode::Exists {
                    sequence: Some(sequence),
                    alpha_memory,
                    tests,
                    search,
                    ..
                } => {
                    let bindings = search.as_deref().map(|search| &search.bindings);
                    validate_sequence_plan(sequence, tests, bindings, symbols, &mut work)?;
                    let entry = alpha_entries
                        .get(alpha_memory)
                        .ok_or("sequence plan has no alpha source")?;
                    require!(
                        sequence.is_ordered()
                            == matches!(entry, AlphaEntryType::OrderedRelation(_)),
                        "sequence plan and alpha source have different fact kinds"
                    );
                }
                _ => {}
            }
            if let Some(memory) = self.beta.memory_id_for_node(id) {
                require!(
                    owned_memories.insert(memory),
                    "beta memory has multiple owners"
                );
            }
            match node {
                BetaNode::Negative { neg_memory, .. } => {
                    require!(owned_negative.insert(*neg_memory), "shared negative memory");
                }
                BetaNode::Exists { exists_memory, .. } => {
                    require!(owned_exists.insert(*exists_memory), "shared exists memory");
                }
                BetaNode::Ncc { ncc_memory, .. } => {
                    require!(owned_ncc.insert(*ncc_memory), "shared NCC memory");
                }
                _ => {}
            }
        }
        self.validate_ncc_paths(&mut work)?;
        self.validate_token_paths(&mut work)?;
        let places = NodePlaces::new(&self.beta);
        work.spend(places.0.len())?;
        let mut times = self.validate_token_entries(&mut work)?;
        for (&id, node) in &self.beta.nodes {
            self.validate_variables(id, node, &places, &mut work)?;
            self.validate_beta_memory(id, &mut times, &mut work)?;
        }
        // The compiler allocates parents before descendants and never reuses
        // beta IDs. Right-assert dispatch relies on this order. Check it after
        // path validation so corrupt cycles retain their specific diagnostics.
        for (&id, node) in &self.beta.nodes {
            work.step()?;
            if let Some(parent_id) = parent(node) {
                require!(parent_id.0 < id.0, "invalid beta allocation order");
            }
        }
        require_eq!(owned_memories.len(), self.beta.memories.len());
        require_eq!(owned_negative.len(), self.beta.neg_memories.len());
        require_eq!(owned_exists.len(), self.beta.exists_memories.len());
        require_eq!(owned_ncc.len(), self.beta.ncc_memories.len());
        for (index, memory) in self.beta.memories.iter().enumerate() {
            require_eq!(memory.id.0 as usize, index);
        }
        for (index, memory) in self.beta.neg_memories.iter().enumerate() {
            require_eq!(memory.id.0 as usize, index);
            memory.validate_consistency()?;
        }
        for (index, memory) in self.beta.ncc_memories.iter().enumerate() {
            require_eq!(memory.id.0 as usize, index);
            memory.validate_consistency()?;
        }
        for (index, memory) in self.beta.exists_memories.iter().enumerate() {
            require_eq!(memory.id.0 as usize, index);
            memory.validate_consistency()?;
        }
        require_eq!(self.beta.next_memory_id as usize, self.beta.memories.len());
        require_eq!(
            self.beta.next_neg_memory_id as usize,
            self.beta.neg_memories.len()
        );
        require_eq!(
            self.beta.next_ncc_memory_id as usize,
            self.beta.ncc_memories.len()
        );
        require_eq!(
            self.beta.next_exists_memory_id as usize,
            self.beta.exists_memories.len()
        );
        self.validate_test_owners(&mut work)?;
        self.validate_pattern_nodes(facts, &alpha_entries, symbols, &mut work)?;
        self.validate_walks(&alpha_entries, symbols, &mut work)?;
        for (id, lengths) in &self.token_store.sequence_matches {
            work.spend(lengths.len() + 1)?;
            let token = self
                .token_store
                .get(id)
                .ok_or("dangling sequence match token")?;
            require!(
                token.fact.is_some()
                    && matches!(
                        self.beta.nodes.get(&token.owner_node),
                        Some(BetaNode::Join {
                            sequence: Some(_),
                            ..
                        })
                    ),
                "sequence metadata belongs to a nonsequence token"
            );
        }
        for (fact, tokens) in &self.token_store.fact_to_tokens {
            for token in tokens {
                require!(
                    self.token_store
                        .get(*token)
                        .is_some_and(|token| token.fact == Some(*fact)),
                    "incorrect token fact reverse index"
                );
            }
        }
        for (parent, children) in &self.token_store.parent_to_children {
            for child in children {
                require!(
                    self.token_store
                        .get(*child)
                        .is_some_and(|token| token.parent == Some(*parent)),
                    "incorrect token parent reverse index"
                );
            }
        }
        let root_memory = self
            .beta
            .memory_id_for_node(root)
            .and_then(|id| self.beta.get_memory(id))
            .ok_or("missing root memory")?;
        require_eq!(root_memory.len(), 1);
        let mut passthrough_parents = rustc_hash::FxHashSet::default();
        for (id, token) in &self.token_store.tokens {
            work.step()?;
            let memory = self
                .beta
                .memory_id_for_node(token.owner_node)
                .and_then(|id| self.beta.get_memory(id))
                .ok_or("token owner has no memory")?;
            require!(memory.contains(id), "token missing from owner memory");
            match (token.parent, self.beta.nodes.get(&token.owner_node)) {
                (Some(parent), Some(BetaNode::Predicate { .. })) => {
                    self.validate_passthrough(parent, id, token.owner_node)?;
                }
                (None, _) => require!(
                    token.fact.is_none() && token.values.is_empty(),
                    "invalid root token"
                ),
                _ => {}
            }
            if token.fact.is_none() {
                require!(
                    passthrough_parents.insert((token.owner_node, token.parent)),
                    "duplicate pass-through match"
                );
            }
            if let Some(fact) = token.fact {
                require!(facts.get(fact).is_some(), "dangling token fact");
            }
        }
        let mut activated_pairs = rustc_hash::FxHashSet::default();
        let terminals: rustc_hash::FxHashSet<_> = self
            .beta
            .nodes
            .values()
            .filter_map(|node| match node {
                BetaNode::Terminal {
                    parent,
                    rule,
                    salience,
                    complexity,
                    ..
                } => Some((*parent, *rule, *salience, *complexity)),
                _ => None,
            })
            .collect();
        for activation in self.agenda.iter_activations() {
            let token = self
                .token_store
                .get(activation.token)
                .ok_or("dangling activation token")?;
            require!(
                activated_pairs.insert((activation.rule, activation.token)),
                "duplicate rule/token activation"
            );
            work.spend(MAX_BETA_PATH_NODES)?;
            let expected = self
                .activation_recency(activation.token, facts)
                .ok_or("invalid activation CE basis")?;
            require!(
                activation.recency == expected
                    && activation.timestamp
                        == expected
                            .iter()
                            .filter_map(|tag| tag.timestamp())
                            .max()
                            .unwrap_or(crate::fact::Timestamp::ZERO),
                "invalid activation fact recency"
            );
            require!(
                !self.disabled_rules.contains(&activation.rule),
                "disabled rule has activation"
            );
            require!(
                terminals.contains(&(
                    token.owner_node,
                    activation.rule,
                    activation.salience,
                    activation.complexity
                )),
                "activation does not match a terminal"
            );
        }
        self.validate_join_memberships(facts, &mut work)?;
        self.validate_conditional_memories(facts, &mut work)?;
        Ok(())
    }

    /// Check that each token extends one of the node before its own. No chain of
    /// tokens is a cycle then, so the values that a token holds can be looked up.
    fn validate_token_paths(&self, work: &mut Work) -> Result<(), SnapshotValidationError> {
        for token in self.token_store.tokens.values() {
            work.step()?;
            let node = self
                .beta
                .nodes
                .get(&token.owner_node)
                .ok_or("dangling token owner")?;
            match (token.parent, parent(node)) {
                (None, None) => {}
                (Some(parent), Some(parent_node)) => {
                    let parent = self
                        .token_store
                        .get(parent)
                        .ok_or("dangling token parent")?;
                    require_eq!(parent.owner_node, parent_node);
                }
                _ => return Err("invalid token ancestry".to_owned().into()),
            }
        }
        Ok(())
    }

    /// Check that the tokens whose entries are noted could enter these nodes. Returns
    /// the times of all births and entries.
    fn validate_token_entries(
        &self,
        work: &mut Work,
    ) -> Result<rustc_hash::FxHashSet<u64>, SnapshotValidationError> {
        let store = &self.token_store;
        work.spend(store.births.len())?;
        let mut times: rustc_hash::FxHashSet<u64> = store.births.values().copied().collect();
        for (id, entries) in &store.entries {
            work.spend(entries.len())?;
            let owner = store.get(id).ok_or("entry of a missing token")?.owner_node;
            let mut entered = rustc_hash::FxHashSet::default();
            for &(node, time) in entries {
                times.insert(time);
                let below = self.beta.nodes.get(&node).and_then(parent) == Some(owner);
                require!(
                    below && entered.insert(node),
                    "token entered a node that is not below its own, or one twice"
                );
            }
        }
        Ok(times)
    }

    /// Check the memory of a node, with its index.
    fn validate_beta_memory(
        &self,
        id: NodeId,
        times: &mut rustc_hash::FxHashSet<u64>,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let Some(memory) = self.beta.memory_id_for_node(id) else {
            return Ok(());
        };
        let memory = self.beta.get_memory(memory).ok_or("missing beta memory")?;
        for token_id in &memory.tokens {
            let token = self
                .token_store
                .get(*token_id)
                .ok_or("dangling beta token")?;
            require_eq!(token.owner_node, id);
        }
        self.validate_late_orders(id, memory, times, work)?;
        let mut rebuilt = crate::beta::BetaMemory::new(memory.id);
        require!(
            memory
                .indexed_vars
                .iter()
                .collect::<rustc_hash::FxHashSet<_>>()
                .len()
                == memory.indexed_vars.len(),
            "duplicate indexed beta variable"
        );
        work.spend(
            memory
                .tokens
                .len()
                .checked_mul(memory.indexed_vars.len() + 1)
                .ok_or(SnapshotValidationError::LimitExceeded("validation work"))?,
        )?;
        for variable in &memory.indexed_vars {
            rebuilt.request_var_index_empty(*variable);
        }
        for &token in &memory.tokens {
            rebuilt.insert_indexed(token, |field| self.token_store.value(token, field));
        }
        require!(
            memory.var_indices.len() == rebuilt.var_indices.len(),
            "invalid beta variable index"
        );
        for (variable, keys) in &memory.var_indices {
            let expected = rebuilt
                .var_indices
                .get(variable)
                .ok_or("unexpected beta variable index")?;
            require_eq!(keys.len(), expected.len());
            for (key, ids) in keys {
                let (expected_key, expected) = expected
                    .get_key_value(key)
                    .ok_or("wrong beta binding key")?;
                validate_index_key_metadata(key, expected_key)?;
                require!(
                    ids == expected,
                    "inconsistent beta binding membership or order"
                );
            }
        }
        Ok(())
    }

    /// Check that what a node and its rules read is bound where they look for it: by a
    /// join before the node, or in the tests on a match by the node itself.
    fn validate_variables(
        &self,
        id: NodeId,
        node: &BetaNode,
        places: &NodePlaces,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let bound = |field: BoundField| match self.beta.nodes.get(&field.node) {
            Some(BetaNode::Join { bindings, .. }) => {
                places.is_behind(id, field.node) && bindings.has(field.index)
            }
            _ => false,
        };
        let own = match node {
            BetaNode::Join { bindings, .. } => Some(&**bindings),
            _ => node.search().map(|search| &search.bindings),
        };
        let bound_here = |field: BoundField| {
            field.node == id && own.is_some_and(|bindings| bindings.has(field.index))
                || bound(field)
        };
        let finds = |variables: &RuleVariables, bound: &dyn Fn(BoundField) -> bool| {
            let mut numbers = rustc_hash::FxHashSet::default();
            let order = crate::beta::variable_order;
            let fields = &variables.fields;
            fields
                .windows(2)
                .all(|pair| order(&pair[0]) < order(&pair[1]))
                && fields
                    .iter()
                    .all(|&(variable, field)| numbers.insert(variable) && bound(field))
        };
        match node {
            BetaNode::Join { tests, .. }
            | BetaNode::Negative { tests, .. }
            | BetaNode::Exists { tests, .. } => {
                work.spend(tests.len())?;
                require!(
                    tests.iter().all(|test| bound(test.beta_var)),
                    "join test reads what is not bound"
                );
            }
            BetaNode::Ncc { correlated, .. } => {
                work.spend(correlated.len())?;
                require!(
                    correlated.iter().all(|&field| bound(field))
                        && same_members(correlated, correlated),
                    "NCC node reads what is not bound"
                );
            }
            BetaNode::Terminal { variables, .. } => {
                work.spend(variables.fields.len())?;
                require!(
                    finds(variables, &bound),
                    "rule reads a variable that is not bound"
                );
            }
            _ => {}
        }
        for tests in node.host_tests() {
            require!(!tests.owners.is_empty(), "host tests without a rule");
            let passing = node.search().and_then(|search| search.passing.as_ref());
            let passing = passing.is_some_and(|passing| std::ptr::eq(passing, tests));
            let bound: &dyn Fn(BoundField) -> bool = if passing { &bound } else { &bound_here };
            for owner in &tests.owners {
                work.spend(1 + owner.conditions.len() + owner.variables.fields.len())?;
                require!(
                    !owner.conditions.is_empty() && finds(&owner.variables, bound),
                    "invalid host tests"
                );
            }
        }
        Ok(())
    }

    /// Check that each rule owns the tests of the nodes that it uses, and no others.
    /// Otherwise a test could go with other rules that have it.
    fn validate_test_owners(&self, work: &mut Work) -> Result<(), SnapshotValidationError> {
        let mut owners = rustc_hash::FxHashSet::default();
        for (&id, node) in &self.beta.nodes {
            for (place, tests) in node.host_tests().enumerate() {
                work.spend(tests.owners.len())?;
                for owner in &tests.owners {
                    require!(
                        owners.insert((owner.rule, id, place)),
                        "rule has the same host tests twice"
                    );
                }
            }
        }
        let mut walk_owners = rustc_hash::FxHashSet::default();
        for memory in &self.alpha.memories {
            let walk_rules = memory.walk.iter().flat_map(|walk| &walk.owners);
            walk_owners.extend(walk_rules.map(|owner| (owner.rule, memory.id)));
        }
        let mut walks = rustc_hash::FxHashSet::default();
        for (&rule, &terminal) in &self.beta.terminals {
            let nodes = self.beta.nodes_behind(vec![terminal]);
            work.spend(nodes.len())?;
            for id in nodes {
                let node = self.beta.nodes.get(&id);
                for (place, _) in node.into_iter().flat_map(BetaNode::host_tests).enumerate() {
                    require!(
                        owners.remove(&(rule, id, place)),
                        "rule uses host tests that it does not own"
                    );
                }
                let memory = self.beta.pattern_entry(id).map(|(_, memory)| memory);
                let memory = memory.and_then(|memory| self.alpha.get_memory(memory));
                if let Some(memory) = memory.filter(|memory| memory.walk.is_some()) {
                    walks.insert((rule, memory.id));
                }
            }
        }
        require!(
            owners.is_empty() && walks == walk_owners,
            "rule does not use the tests that it owns"
        );
        Ok(())
    }

    /// Check the orders in which late nodes see the matches of their parent. Each
    /// belongs to one of its children or to a removed node that another one copied,
    /// and leads to older orders in steps of the expected lengths. `times` has those of
    /// everything else so far.
    fn validate_late_orders(
        &self,
        id: NodeId,
        memory: &crate::beta::BetaMemory,
        times: &mut rustc_hash::FxHashSet<u64>,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let mut orders: Vec<_> = memory.late_orders.iter().collect();
        work.spend(orders.len())?;
        // An order is checked before those that lead to it.
        orders.sort_unstable_by_key(|(node, order)| (order.since, node.0));
        let copied: rustc_hash::FxHashSet<_> = orders
            .iter()
            .filter_map(|(_, order)| order.copied)
            .collect();
        for (node, order) in orders {
            let belongs = match self.beta.nodes.get(node) {
                Some(child) => {
                    let from_right = matches!(child, BetaNode::NccPartner { .. });
                    parent(child) == Some(id) && order.from_right == from_right
                }
                None => node.0 < self.beta.next_node_id && copied.contains(node),
            };
            require!(
                belongs && order.since < self.token_store.next_birth,
                "late order of a foreign node"
            );
            require!(
                times.insert(order.since),
                "late order with the time of something else"
            );
            let original = order.copied.map(|copied| memory.late_orders.get(&copied));
            require!(
                original.map_or(true, |it| it.is_some_and(|it| it.since < order.since))
                    && memory.steps_from(order.copied) == (order.depth, order.skipped),
                "late order without its original"
            );
        }
        Ok(())
    }

    /// Check the plans of walked patterns against the pattern nodes they end at,
    /// and the nodes that read their splits.
    #[allow(clippy::too_many_lines)]
    fn validate_walks(
        &self,
        alpha_entries: &rustc_hash::FxHashMap<AlphaMemoryId, AlphaEntryType>,
        symbols: &SymbolTable,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        use crate::pattern_network::PatternNodeKey;
        use crate::pattern_walk::{WalkPlan, WalkTest};

        let patterns = &self.beta.patterns;
        let relation = PatternNodeKey::relation();
        let mut keys = rustc_hash::FxHashMap::default();
        if self.alpha.memories.iter().any(|it| it.walk.is_some()) {
            work.spend(patterns.tree.len())?;
            keys.extend(
                patterns
                    .tree
                    .iter()
                    .map(|(edge, &number)| (number, &edge.key)),
            );
        }
        for memory in &self.alpha.memories {
            let Some(walk) = &memory.walk else { continue };
            let plan = &walk.plan;
            let node = patterns
                .nodes
                .get(&plan.pattern)
                .filter(|node| node.memories.contains(&memory.id))
                .ok_or("walked pattern ends at a foreign pattern node")?;
            let sequence = plan.sequence.as_deref();
            work.spend(node.path.len() + plan.steps.len())?;
            let path_keys = node
                .path
                .iter()
                .map(|step| keys.get(&step.number).copied().unwrap_or(&relation));
            require!(
                WalkPlan::shapes(&node.path, path_keys, sequence)
                    .eq(plan.steps.iter().map(|step| step.shape.clone())),
                "walked pattern does not follow its pattern node"
            );
            let mut constants = Vec::new();
            for test in plan.all_tests() {
                match test {
                    WalkTest::Constant(test) => {
                        validate_constant(test, symbols)?;
                        require!(
                            !matches!(
                                test.test_type,
                                ConstantTestType::OrderedFieldCount { .. }
                                    | ConstantTestType::Sequence(_)
                            ),
                            "walked pattern tests a whole fact"
                        );
                        constants.push(test.clone());
                    }
                    WalkTest::Expression(key) => {
                        work.spend(key.0.len())?;
                        for constant in key.constants() {
                            symbols.validate_snapshot_value_checked(&constant.to_value())?;
                        }
                    }
                }
            }
            snapshot_limit(
                crate::alpha::constant_test_count(&constants)
                    .saturating_add(plan.expression_count())
                    <= MAX_ALPHA_DEPTH,
                "64 tests per walked pattern",
            )?;
            let entry = alpha_entries
                .get(&memory.id)
                .ok_or("walked pattern has no alpha source")?;
            if let Some(sequence) = sequence {
                sequence.validate_entry(entry)?;
                require!(
                    sequence.tests.is_empty(),
                    "walked sequence plan has tests of its own"
                );
                SequencePattern {
                    segments: sequence.segments.clone(),
                    tests: constants,
                }
                .validate()?;
            }
            for subscriber in &node.subscribers {
                let (read, plan, searches) = match self.beta.nodes.get(subscriber) {
                    Some(BetaNode::Join {
                        alpha_memory,
                        sequence,
                        ..
                    }) => (alpha_memory, sequence, true),
                    Some(
                        BetaNode::Negative {
                            alpha_memory,
                            sequence,
                            search,
                            ..
                        }
                        | BetaNode::Exists {
                            alpha_memory,
                            sequence,
                            search,
                            ..
                        },
                    ) => (alpha_memory, sequence, search.is_some()),
                    _ => return Err("pattern node enters a foreign node".into()),
                };
                require!(
                    *read != memory.id
                        || (plan.as_deref() == sequence && (searches || plan.is_none())),
                    "node reads the splits of another walked pattern"
                );
            }
            require!(!walk.owners.is_empty(), "walked pattern has no rule");
            for (index, owner) in walk.owners.iter().enumerate() {
                work.spend(owner.expressions.len() + 1)?;
                require!(
                    owner.expressions.len() == plan.expression_count()
                        && walk.owners[..index]
                            .last()
                            .map_or(true, |other| other.rule != owner.rule),
                    "invalid rule of a walked pattern"
                );
            }
        }
        Ok(())
    }

    /// Consistency checks have matched pattern nodes with their tree and their
    /// subscribers. Check them against the facts and the captures they order.
    fn validate_pattern_nodes(
        &self,
        facts: &FactBase,
        alpha_entries: &rustc_hash::FxHashMap<AlphaMemoryId, AlphaEntryType>,
        symbols: &SymbolTable,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        use crate::pattern_network::{ExpressionKey, TreeParent};

        let patterns = &self.beta.patterns;
        let mut relations = rustc_hash::FxHashMap::default();
        for (edge, number) in &patterns.tree {
            work.spend(edge.key.tests.iter().map(|test| test.0.len()).sum())?;
            for constant in edge.key.tests.iter().flat_map(ExpressionKey::constants) {
                symbols.validate_snapshot_value_checked(&constant.to_value())?;
            }
            if let TreeParent::Relation(relation) = &edge.parent {
                relations.insert(*number, relation);
            }
        }
        for pattern in patterns.nodes.values() {
            work.spend(pattern.path.len() + pattern.memories.len())?;
            // The rule that made the node came after some facts. Others may have
            // joined it since, and that one may have gone.
            let oldest = pattern.subscribers.first();
            require!(
                pattern.late.map_or(true, |late| {
                    late.before > crate::fact::Timestamp::ZERO
                        && late.before <= facts.next_timestamp
                        && late.installation > self.beta.root_id.0
                        && oldest.is_some_and(|node| late.installation <= node.0)
                }),
                "pattern node came later than its rules or facts"
            );
            let relation = relations.get(&pattern.path[0].number);
            for memory in &pattern.memories {
                let entry = alpha_entries
                    .get(memory)
                    .ok_or("dangling beta alpha memory")?;
                require!(
                    relation.map_or(true, |relation| *relation == entry),
                    "pattern node and alpha source have different relations"
                );
            }
            for subscriber in &pattern.subscribers {
                work.spend(pattern.path.len())?;
                let sequence = match self.beta.nodes.get(subscriber) {
                    Some(
                        BetaNode::Join { sequence, .. }
                        | BetaNode::Negative { sequence, .. }
                        | BetaNode::Exists { sequence, .. },
                    ) => sequence.as_deref(),
                    _ => None,
                };
                require!(
                    pattern.orders_captures_of(sequence),
                    "pattern node does not order the captures of its match"
                );
            }
        }
        Ok(())
    }

    fn validate_ncc_paths(&self, work: &mut Work) -> Result<(), SnapshotValidationError> {
        let mut dependencies = rustc_hash::FxHashMap::<NodeId, Vec<NodeId>>::default();
        for (&id, node) in &self.beta.nodes {
            let BetaNode::Ncc {
                parent: prefix,
                partner,
                ..
            } = node
            else {
                continue;
            };
            let mut cursor = match self.beta.nodes.get(partner) {
                Some(BetaNode::NccPartner {
                    parent, ncc_node, ..
                }) if *ncc_node == id => *parent,
                _ => return Err("invalid NCC partner link".to_owned().into()),
            };
            require!(cursor != *prefix, "empty NCC partner branch");
            let nested = dependencies.entry(id).or_default();
            while cursor != *prefix {
                work.step()?;
                require!(cursor != id, "NCC partner crosses its own output");
                let ancestor = self.beta.nodes.get(&cursor).ok_or("dangling NCC branch")?;
                if matches!(ancestor, BetaNode::Ncc { .. }) {
                    nested.push(cursor);
                }
                cursor = parent(ancestor).ok_or("NCC branch does not share its declared prefix")?;
            }
        }
        // Parent paths can be short while partner callbacks form a deep chain
        // or a cycle. Check that separate dependency graph iteratively.
        let mut visiting = rustc_hash::FxHashSet::default();
        let mut depths = rustc_hash::FxHashMap::<NodeId, usize>::default();
        for &root in dependencies.keys() {
            let mut pending = vec![(root, false)];
            while let Some((id, exit)) = pending.pop() {
                work.step()?;
                if depths.contains_key(&id) {
                    continue;
                }
                let nested = dependencies.get(&id).ok_or("missing nested NCC")?;
                if exit {
                    let depth = 1 + nested.iter().map(|child| depths[child]).max().unwrap_or(0);
                    snapshot_limit(
                        depth <= MAX_COMPILED_NCC_DEPTH,
                        "8-level compiled NCC nesting",
                    )?;
                    visiting.remove(&id);
                    depths.insert(id, depth);
                } else {
                    require!(visiting.insert(id), "cyclic NCC partner dependencies");
                    pending.push((id, true));
                    pending.extend(nested.iter().map(|child| (*child, false)));
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn validate_alpha_snapshot(
        &self,
        facts: &FactBase,
        symbols: &SymbolTable,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        for memory in &self.alpha.memories {
            require!(
                memory
                    .indexed_slots
                    .iter()
                    .collect::<rustc_hash::FxHashSet<_>>()
                    .len()
                    == memory.indexed_slots.len(),
                "duplicate indexed alpha slot"
            );
        }
        require_eq!(self.alpha.next_node_id as usize, self.alpha.nodes.len());
        require_eq!(
            self.alpha.next_memory_id as usize,
            self.alpha.memories.len()
        );
        let mut entries = rustc_hash::FxHashMap::default();
        let mut owners = rustc_hash::FxHashSet::default();
        let mut incoming = vec![0_usize; self.alpha.nodes.len()];
        let mut depths = vec![0_usize; self.alpha.nodes.len()];
        let mut field_count_depths = vec![0_usize; self.alpha.nodes.len()];
        for (index, node) in self.alpha.nodes.iter().enumerate() {
            let id =
                NodeId(u32::try_from(index).map_err(|_| {
                    SnapshotValidationError::LimitExceeded("32-bit alpha node index")
                })?);
            let memory = node.memory();
            match node {
                AlphaNode::Entry { entry_type, .. } => {
                    if let AlphaEntryType::OrderedRelation(symbol) = entry_type {
                        require!(
                            symbols.resolve_symbol_str(*symbol).is_some(),
                            "dangling alpha relation"
                        );
                    }
                    require!(
                        entries.insert(entry_type.clone(), id).is_none(),
                        "duplicate alpha entry"
                    );
                }
                AlphaNode::ConstantTest { test, .. } => validate_constant(test, symbols)?,
                AlphaNode::Walk { memory } => {
                    require!(memory.is_some(), "walked pattern has no memory");
                }
            }
            let walked = memory.and_then(|id| self.alpha.get_memory(id)?.walk.as_ref());
            require!(
                walked.is_some() == matches!(node, AlphaNode::Walk { .. }),
                "alpha memory and walked pattern do not belong together"
            );
            for child in node.children() {
                require!(
                    child.0 as usize > index && (child.0 as usize) < self.alpha.nodes.len(),
                    "cyclic or dangling alpha child"
                );
                incoming[child.0 as usize] += 1;
                require!(
                    matches!(node, AlphaNode::Entry { .. })
                        || !matches!(self.alpha.nodes[child.0 as usize], AlphaNode::Walk { .. }),
                    "walked pattern is not below an alpha entry"
                );
                let field_count_test = matches!(
                    &self.alpha.nodes[child.0 as usize],
                    AlphaNode::ConstantTest { test, .. }
                        if matches!(test.test_type, ConstantTestType::OrderedFieldCount { .. })
                );
                let test_count = match &self.alpha.nodes[child.0 as usize] {
                    AlphaNode::ConstantTest { test, .. } if !field_count_test => {
                        crate::alpha::constant_test_count(std::slice::from_ref(test))
                    }
                    _ => 0,
                };
                depths[child.0 as usize] = depths[index].saturating_add(test_count);
                field_count_depths[child.0 as usize] =
                    field_count_depths[index] + usize::from(field_count_test);
                snapshot_limit(
                    depths[child.0 as usize] <= MAX_ALPHA_DEPTH,
                    "64 tests per alpha path",
                )?;
                require!(
                    field_count_depths[child.0 as usize] <= 1,
                    "snapshot alpha path exceeds one ordered field-count test"
                );
            }
            if let Some(memory) = memory {
                require!(owners.insert(memory), "alpha memory has multiple owners");
            }
        }
        require!(
            entries == self.alpha.entry_nodes,
            "inconsistent alpha entry index"
        );
        require_eq!(owners.len(), self.alpha.memories.len());
        for (index, node) in self.alpha.nodes.iter().enumerate() {
            require_eq!(
                incoming[index],
                usize::from(!matches!(node, AlphaNode::Entry { .. }))
            );
        }
        let mut expected: Vec<AlphaMemory> = self
            .alpha
            .memories
            .iter()
            .enumerate()
            .map(|(index, memory)| {
                let mut rebuilt = AlphaMemory::new(AlphaMemoryId(
                    u32::try_from(index).expect("bounded alpha memory count"),
                ));
                for slot in &memory.indexed_slots {
                    rebuilt.request_index_empty(*slot);
                }
                rebuilt
            })
            .collect();
        let mut reverse = slotmap::SparseSecondaryMap::new();
        // Slot reuse changes FactBase's storage order. Alpha traversal follows
        // assertion chronology, which is preserved by each fact's timestamp.
        let mut chronological_facts: Vec<_> = facts.iter().collect();
        let sort_factor = usize::try_from(chronological_facts.len().max(2).ilog2()).unwrap() + 1;
        work.spend(chronological_facts.len().saturating_mul(sort_factor))?;
        chronological_facts.sort_unstable_by_key(|(_, entry)| entry.timestamp);
        for (id, entry) in chronological_facts {
            let entry_type = match &entry.fact {
                Fact::Ordered(fact) => AlphaEntryType::OrderedRelation(fact.relation),
                Fact::Template(fact) => AlphaEntryType::Template(fact.template_id),
            };
            let Some(start) = entries.get(&entry_type) else {
                continue;
            };
            let mut pending = vec![*start];
            let mut memories = smallvec::SmallVec::<[AlphaMemoryId; 4]>::new();
            while let Some(node) = pending.pop() {
                work.step()?;
                if let Some(AlphaNode::ConstantTest { test, .. }) =
                    self.alpha.nodes.get(node.0 as usize)
                {
                    match &test.test_type {
                        ConstantTestType::EqualAny(_) | ConstantTestType::Any(_) => {
                            work.spend(constant_test_cost(test))?;
                        }
                        // Charge the split search the test itself repeats.
                        ConstantTestType::Sequence(plan) => {
                            any_sequence_match(&entry.fact, &(), &[], plan, work)?;
                        }
                        _ => {}
                    }
                }
                if let Some((memory, children)) = self.alpha.propagation_plan(node, &entry.fact) {
                    if let Some(memory) = memory {
                        work.spend(
                            expected
                                .get(memory.0 as usize)
                                .ok_or("dangling alpha memory")?
                                .indexed_slots
                                .len(),
                        )?;
                        expected
                            .get_mut(memory.0 as usize)
                            .ok_or("dangling alpha memory")?
                            .insert(id, &entry.fact);
                        memories.push(memory);
                    }
                    pending.extend(children);
                } else if let Some(AlphaNode::Walk {
                    memory: Some(memory),
                }) = self.alpha.nodes.get(node.0 as usize)
                {
                    // Only the host knows what an expression gave when the fact
                    // was asserted, so take the membership itself as given.
                    let index = memory.0 as usize;
                    let actual = &self.alpha.memories[index];
                    if actual.contains(id) {
                        validate_accepted_splits(actual, id, &entry.fact, work)?;
                        expected[index].insert(id, &entry.fact);
                        memories.push(*memory);
                    }
                }
            }
            if !memories.is_empty() {
                reverse.insert(id, memories);
            }
        }
        for (index, (actual, expected)) in self.alpha.memories.iter().zip(&expected).enumerate() {
            require_eq!(actual.id.0 as usize, index);
            require!(
                actual.facts.iter().eq(expected.facts.iter()),
                "inconsistent alpha fact membership or order"
            );
            require_eq!(actual.slot_indices.len(), expected.slot_indices.len());
            for (slot, keys) in &actual.slot_indices {
                let expected = expected
                    .slot_indices
                    .get(slot)
                    .ok_or("unexpected indexed alpha slot")?;
                require_eq!(keys.len(), expected.len());
                for (key, ids) in keys {
                    let (expected_key, expected) = expected
                        .get_key_value(key)
                        .ok_or("unexpected alpha binding key")?;
                    validate_index_key_metadata(key, expected_key)?;
                    require!(
                        ids.iter().eq(expected.iter()),
                        "inconsistent alpha index membership or order"
                    );
                }
            }
        }
        require_eq!(self.alpha.fact_to_memories.len(), reverse.len());
        for (fact, actual) in &self.alpha.fact_to_memories {
            let expected = reverse.get(fact).ok_or("stale alpha reverse fact")?;
            require!(
                same_members(actual, expected),
                "invalid alpha fact reverse index"
            );
        }
        Ok(())
    }

    fn validate_conditional_memories(
        &self,
        facts: &FactBase,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let mut alike = rustc_hash::FxHashMap::<Comparisons<'_>, Vec<NodeId>>::default();
        let mut groups = rustc_hash::FxHashMap::default();
        for (&node_id, node) in &self.beta.nodes {
            if let Some(search) = node.search() {
                self.validate_search(node_id, node, search, facts, work)?;
                continue;
            }
            match node {
                BetaNode::Negative {
                    parent,
                    alpha_memory,
                    tests,
                    sequence,
                    neg_memory,
                    ..
                } => {
                    if self.unprimed.contains(&node_id) {
                        let memory = self
                            .beta
                            .get_neg_memory(*neg_memory)
                            .ok_or("missing negative memory")?;
                        require!(memory.is_empty(), "unprimed negative node holds a match");
                        continue;
                    }
                    let comparisons = Comparisons {
                        parent: *parent,
                        alpha_memory: *alpha_memory,
                        tests,
                        sequence: sequence.as_deref(),
                    };
                    alike.entry(comparisons).or_default().push(node_id);
                }
                BetaNode::Exists {
                    parent,
                    alpha_memory,
                    tests,
                    sequence,
                    ..
                } => {
                    let comparisons = Comparisons {
                        parent: *parent,
                        alpha_memory: *alpha_memory,
                        tests,
                        sequence: sequence.as_deref(),
                    };
                    alike.entry(comparisons).or_default().push(node_id);
                }
                BetaNode::Ncc { .. } => {
                    let unprimed = self.unprimed.contains(&node_id);
                    self.validate_ncc(node_id, node, unprimed, &mut groups, work)?;
                }
                _ => {}
            }
        }
        for (comparisons, nodes) in alike {
            self.validate_listed_matches(&comparisons, &nodes, facts, work)?;
        }
        Ok(())
    }

    /// Check what negative and exists nodes that compare alike list for the partial
    /// matches before them.
    fn validate_listed_matches(
        &self,
        comparisons: &Comparisons<'_>,
        nodes: &[NodeId],
        facts: &FactBase,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let &Comparisons {
            parent,
            alpha_memory,
            tests,
            sequence,
        } = comparisons;
        let upstream = self
            .beta
            .memory_id_for_node(parent)
            .and_then(|id| self.beta.get_memory(id))
            .ok_or("missing conditional parent memory")?;
        let alpha = self
            .alpha
            .get_memory(alpha_memory)
            .ok_or("missing conditional alpha memory")?;
        let mut supported = 0;
        for parent in upstream.iter() {
            let held = self
                .token_store
                .values_for_tests(parent)
                .ok_or("missing conditional parent token")?;
            let mut matches = rustc_hash::FxHashSet::default();
            for fact in crate::rete::collect_candidate_facts(
                alpha,
                crate::rete::indexable_tests(tests, sequence),
                &held,
            ) {
                let fact_value = &facts.get(fact).ok_or("missing conditional fact")?.fact;
                // A fact counts once, through any matching split.
                let supports = if let Some(sequence) = sequence {
                    any_sequence_match(fact_value, &held, tests, sequence, work)?
                } else {
                    work.spend(tests.len() + 1)?;
                    crate::rete::evaluate_join(fact_value, &held, tests)
                };
                if supports {
                    matches.insert(fact);
                }
            }
            supported += usize::from(!matches.is_empty());
            for &node in nodes {
                self.validate_listed_match(node, parent, &matches, facts, work)?;
            }
        }
        for &node in nodes {
            work.step()?;
            let output = self
                .beta
                .memory_id_for_node(node)
                .and_then(|id| self.beta.get_memory(id))
                .ok_or("missing conditional output memory")?;
            match self.beta.nodes.get(&node) {
                Some(BetaNode::Negative { neg_memory, .. }) => {
                    let memory = self
                        .beta
                        .get_neg_memory(*neg_memory)
                        .ok_or("missing negative memory")?;
                    require_eq!(
                        upstream.len(),
                        memory.blocked.len() + memory.unblocked.len()
                    );
                    require!(memory.barred.is_none(), "match is barred without a test CE");
                    require_eq!(output.len(), memory.unblocked.len());
                }
                Some(BetaNode::Exists { exists_memory, .. }) => {
                    let memory = self
                        .beta
                        .get_exists_memory(*exists_memory)
                        .ok_or("missing exists memory")?;
                    require_eq!(supported, memory.support.len());
                    require_eq!(output.len(), memory.satisfied.len());
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Check what one negative or exists node lists for a partial match, which these
    /// facts match.
    fn validate_listed_match(
        &self,
        node: NodeId,
        parent: crate::token::TokenId,
        matches: &rustc_hash::FxHashSet<FactId>,
        facts: &FactBase,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        work.step()?;
        match self.beta.nodes.get(&node) {
            Some(BetaNode::Negative { neg_memory, .. }) => {
                let memory = self
                    .beta
                    .get_neg_memory(*neg_memory)
                    .ok_or("missing negative memory")?;
                if matches.is_empty() {
                    let passthrough = memory
                        .unblocked
                        .get(&parent)
                        .ok_or("negative parent missing pass-through")?;
                    require!(
                        !memory.blocked.contains_key(&parent),
                        "negative parent both blocked and unblocked"
                    );
                    self.validate_passthrough(parent, *passthrough, node)?;
                } else {
                    let blockers = memory
                        .blocked
                        .get(&parent)
                        .ok_or("incomplete negative blocker membership")?;
                    validate_listed_facts(blockers, matches, facts, work)?;
                    require!(
                        !memory.unblocked.contains_key(&parent),
                        "blocked negative parent has pass-through"
                    );
                }
            }
            Some(BetaNode::Exists { exists_memory, .. }) => {
                let memory = self
                    .beta
                    .get_exists_memory(*exists_memory)
                    .ok_or("missing exists memory")?;
                if matches.is_empty() {
                    require!(
                        !memory.support.contains_key(&parent)
                            && !memory.satisfied.contains_key(&parent),
                        "unsupported exists parent retained"
                    );
                } else {
                    let supports = memory
                        .support
                        .get(&parent)
                        .ok_or("incomplete exists support membership")?;
                    validate_listed_facts(supports, matches, facts, work)?;
                    let passthrough = memory
                        .satisfied
                        .get(&parent)
                        .ok_or("exists parent missing pass-through")?;
                    self.validate_passthrough(parent, *passthrough, node)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Check who holds whom at an NCC node. Test CEs after the condition can leave
    /// a partial match open for good, whatever its results are.
    #[allow(clippy::too_many_lines)]
    fn validate_ncc<'n>(
        &'n self,
        node_id: NodeId,
        node: &'n BetaNode,
        unprimed: bool,
        groups: &mut rustc_hash::FxHashMap<GroupConditions<'n>, GroupMembers<'n>>,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let BetaNode::Ncc {
            parent,
            partner,
            exists,
            correlated,
            tied,
            passing,
            memory: output,
            ncc_memory,
            ..
        } = node
        else {
            return Ok(());
        };
        let memory = self
            .beta
            .get_ncc_memory(*ncc_memory)
            .ok_or("dangling NCC memory")?;
        let bottom = match self.beta.get_node(*partner) {
            Some(BetaNode::NccPartner {
                parent,
                ncc_node,
                ncc_memory: partner_memory,
            }) if *ncc_node == node_id && partner_memory == ncc_memory => *parent,
            _ => return Err("inconsistent NCC partner".to_owned().into()),
        };
        let matches = |node| {
            self.beta
                .memory_id_for_node(node)
                .and_then(|id| self.beta.get_memory(id))
                .ok_or("missing input memory of an NCC node")
        };
        let members = groups
            .entry((*parent, bottom, tied))
            .or_insert_with(|| GroupMembers::new(correlated));
        members.reads_as(correlated, work)?;
        // Tokens that agree are in one group, and others in another one.
        let mut found = rustc_hash::FxHashMap::default();
        let mut belongs = |token, (id, group): (NccGroupId, &NccGroup), work: &mut Work| {
            let set = members.set_of(token, &self.token_store, work)?;
            Ok::<_, SnapshotValidationError>(match found.entry(set) {
                Entry::Occupied(entry) => *entry.get() == id,
                Entry::Vacant(entry) => {
                    entry.insert(id);
                    members.has_key(set, &group.key, work)?
                }
            })
        };
        // The order in which a side of the node has got its tokens.
        let arrivals = |memory: &crate::beta::BetaMemory, child, from_right| {
            let tokens = memory.iter().collect();
            memory.arrange((child, from_right), tokens, |token| {
                self.token_store.birth(token)
            })
        };

        let results = matches(bottom)?;
        let mut positions = rustc_hash::FxHashMap::default();
        for (position, result) in arrivals(results, *partner, true).into_iter().enumerate() {
            let group = memory.group_of(result);
            let group = group.filter(|(_, group)| group.results.contains(&result));
            let group = group.ok_or("NCC result without its group")?;
            require!(
                belongs(result, group, work)?,
                "NCC result is not in its group"
            );
            positions.insert(result, position);
        }
        let mut stored_results = 0;
        for group in memory.groups.values() {
            work.spend(group.results.len())?;
            stored_results += group.results.len();
            let positions: Option<Vec<_>> = group
                .results
                .iter()
                .map(|result| positions.get(result))
                .collect();
            require!(
                positions.is_some_and(|it| it.windows(2).all(|pair| pair[0] < pair[1])),
                "NCC results are not in the order of their arrival"
            );
        }
        require_eq!(stored_results, results.len());

        if unprimed {
            require!(memory.parents.is_empty(), "unprimed NCC has a match");
        }
        let mut holders = rustc_hash::FxHashMap::default();
        for (&result, held) in &memory.held {
            for match_id in held.iter() {
                work.step()?;
                holders.insert(match_id, result);
            }
        }
        let upstream = matches(*parent)?;
        let mut passed = 0;
        let mut previous = u64::MAX;
        for owner in arrivals(upstream, node_id, false) {
            if unprimed {
                break;
            }
            work.step()?;
            let state = memory
                .parents
                .get(&owner)
                .ok_or("match missing at its NCC")?;
            require!(
                state.rank < previous,
                "NCC matches are not in the order of their arrival"
            );
            previous = state.rank;
            if memory.is_barred(owner) {
                // Only failed test CEs can keep a match back for good.
                require!(passing.is_some(), "NCC node has a barred match");
                continue;
            }
            let (id, group) = memory
                .group_of(owner)
                .ok_or("match without its NCC group")?;
            require!(
                belongs(owner, (id, group), work)?,
                "match is in another NCC group"
            );
            let holder = holders.get(&owner);
            let held = holder.is_some();
            require!(
                holder.map_or_else(
                    || group.open.contains(&owner),
                    |holder| group.results.contains(holder)
                ),
                "match is not in its NCC group"
            );
            require!(
                holder == group.results.iter().next() || passing.is_some(),
                "match is not held by the oldest result of its NCC group"
            );
            // If the test CEs fail for a new result, a match that a negated group
            // has passed on before stays passed on, as in CLIPS.
            let goes_on = held == *exists && (held || group.results.is_empty());
            require!(
                match state.passed {
                    Some(_) => goes_on || (passing.is_some() && !held && !*exists),
                    None => !goes_on || (passing.is_some() && !held),
                },
                "match passes an NCC node against its results"
            );
            if let Some(token) = state.passed {
                passed += 1;
                self.validate_passthrough(owner, token, node_id)?;
            }
        }
        require!(
            unprimed || memory.parents.len() == upstream.len(),
            "NCC node has a foreign match"
        );
        let output = self
            .beta
            .get_memory(*output)
            .ok_or("missing NCC output memory")?;
        require_eq!(output.len(), passed);
        Ok(())
    }

    /// Find again what a decoded network lacks because it follows from the rest. The other
    /// checks need it.
    ///
    /// That is what each token holds of its fact, what each negated or existential group
    /// reads of the facts before it, and the keys of its partial matches and results.
    /// `fact_epoch` is the working-memory epoch of the addresses that joins bind.
    #[doc(hidden)]
    pub fn restore(
        &mut self,
        facts: &FactBase,
        fact_epoch: u64,
    ) -> Result<(), SnapshotValidationError> {
        let mut work = Work(MAX_VALIDATION_WORK);
        let mut storage = Storage(MAX_RESTORED_BYTES);
        self.restore_values(facts, fact_epoch, &mut work, &mut storage)?;
        self.restore_groups(&mut work, &mut storage)
    }

    fn restore_values(
        &mut self,
        facts: &FactBase,
        fact_epoch: u64,
        work: &mut Work,
        storage: &mut Storage,
    ) -> Result<(), SnapshotValidationError> {
        let sequence_matches = &self.token_store.sequence_matches;
        for (id, token) in &mut self.token_store.tokens {
            work.step()?;
            let Some(fact) = token.fact else { continue };
            let Some(BetaNode::Join {
                bindings, sequence, ..
            }) = self.beta.nodes.get(&token.owner_node)
            else {
                return Err("token with a fact belongs to no join".into());
            };
            let entry = facts.get(fact).ok_or("dangling token fact")?;
            work.spend(bindings.len())?;
            storage.hold(bindings.len())?;
            let split = match sequence.as_deref().zip(sequence_matches.get(id)) {
                Some((plan, lengths)) if !bindings.is_empty() => {
                    work.spend(plan.logical_width())?;
                    Some(plan.places(lengths))
                }
                _ => None,
            };
            token.values.clear();
            for slot in bindings.iter() {
                let value = if let Some(slot) = slot {
                    let Some(place) = ValuePlace::of(slot, split.as_deref()) else {
                        token.values.push(None);
                        continue;
                    };
                    let values = &mut self.fact_values;
                    work.step()?;
                    values.get_paid(fact, &entry.fact, place, |found| {
                        let cost = found.cost();
                        work.spend(cost.work)?;
                        storage.spend(cost.bytes)
                    })?
                } else {
                    Some(bound_address(entry, fact_epoch))
                };
                token.values.push(value);
            }
        }
        Ok(())
    }

    fn restore_groups(
        &mut self,
        work: &mut Work,
        storage: &mut Storage,
    ) -> Result<(), SnapshotValidationError> {
        if self.beta.ncc_memories.is_empty() {
            return Ok(());
        }
        // The way back through a token has to end.
        for token in self.token_store.tokens.values() {
            work.step()?;
            let Some(parent) = token.parent else { continue };
            let parent = self.token_store.get(parent);
            let parent = parent.ok_or("dangling token parent")?;
            require!(
                parent.owner_node.0 < token.owner_node.0,
                "invalid token ancestry"
            );
        }
        // Rules that have other test CEs after a group share its conditions.
        let mut alike = rustc_hash::FxHashMap::<_, Vec<_>>::default();
        for (&id, node) in &self.beta.nodes {
            let BetaNode::Ncc {
                parent,
                partner,
                tied,
                ncc_memory,
                ..
            } = node
            else {
                continue;
            };
            let bottom = self.beta.nodes.get(partner).and_then(self::parent);
            let bottom = bottom.ok_or("inconsistent NCC partner")?;
            work.spend(tied.len())?;
            let conditions = (*parent, bottom, std::sync::Arc::clone(tied));
            let nodes = alike.entry(conditions).or_default();
            nodes.push((id, *ncc_memory));
        }
        let mut reads_at = rustc_hash::FxHashMap::default();
        for ((parent, bottom, tied), nodes) in alike {
            let reads = self.group_reads(parent, bottom, &tied, &mut reads_at, work)?;
            let mut keys = rustc_hash::FxHashMap::<TokenId, NccGroupKey>::default();
            let tokens = &self.token_store;
            for (id, memory) in nodes {
                if let Some(memory) = self.beta.ncc_memories.get_mut(memory.0 as usize) {
                    let work = std::cell::RefCell::new(&mut *work);
                    memory.restore_keys(
                        |token| {
                            work.borrow_mut().step()?;
                            if let Some(key) = keys.get(&token) {
                                return Ok(key.clone());
                            }
                            work.borrow_mut().spend(MAX_BETA_PATH_NODES + reads.len())?;
                            storage.hold(reads.len())?;
                            let key = crate::rete::group_key(tokens, token, &reads);
                            keys.insert(token, key.clone());
                            Ok::<_, SnapshotValidationError>(key)
                        },
                        |key, other| compare_keys(key, other, &mut work.borrow_mut()),
                    )?;
                }
                if let Some(BetaNode::Ncc { correlated, .. }) = self.beta.nodes.get_mut(&id) {
                    *correlated = std::sync::Arc::clone(&reads);
                }
            }
        }
        Ok(())
    }

    /// What the conditions of a group read of the joins up to `parent`, and what else its
    /// results are `tied` to. The group ends at `bottom`. `reads_at` keeps what the rules
    /// read at each node, since groups can have nodes in common.
    fn group_reads(
        &self,
        parent: NodeId,
        bottom: NodeId,
        tied: &[BoundField],
        reads_at: &mut rustc_hash::FxHashMap<NodeId, Vec<BoundField>>,
        work: &mut Work,
    ) -> Result<std::sync::Arc<[BoundField]>, SnapshotValidationError> {
        let mut reads = Vec::new();
        let mut visited = rustc_hash::FxHashSet::default();
        let mut pending = vec![bottom];
        while let Some(id) = pending.pop() {
            // Every node has a greater number than those before it.
            if id.0 <= parent.0 || !visited.insert(id) {
                continue;
            }
            work.step()?;
            let node = self.beta.nodes.get(&id).ok_or("dangling beta parent")?;
            let fields = match reads_at.entry(id) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(Self::node_reads(node, work)?),
            };
            work.spend(fields.len())?;
            reads.extend(fields.iter().filter(|field| field.node.0 <= parent.0));
            pending.extend(self::parent(node));
            if let BetaNode::Ncc { partner, .. } = node {
                pending.push(*partner);
            }
        }
        reads.extend(tied);
        reads.sort_unstable_by_key(|&field| crate::beta::field_order(field));
        reads.dedup();
        Ok(reads.into())
    }

    /// What the rules read at a node of the joins before it. Rules that share a test can
    /// find an equal value at different joins, and only those that have it in a group say
    /// that they read the address of a fact.
    fn node_reads(
        node: &BetaNode,
        work: &mut Work,
    ) -> Result<Vec<BoundField>, SnapshotValidationError> {
        let mut reads: Vec<_> = node.join_tests().iter().map(|test| test.beta_var).collect();
        for owner in node.host_tests().flat_map(|tests| &tests.owners) {
            work.spend(1 + owner.variables.fields.len())?;
            reads.extend(owner.variables.fields.iter().map(|&(_, field)| field));
        }
        work.spend(reads.len())?;
        reads.sort_unstable_by_key(|&field| crate::beta::field_order(field));
        reads.dedup();
        Ok(reads)
    }

    /// A node that searches keeps one match for each partial match it blocks or
    /// supports. A condition of the host cannot be evaluated again, and where
    /// there is one, a search may have failed for any fact. The same goes for test
    /// CEs after the condition, which can also keep back a partial match that no
    /// fact decides about.
    #[allow(clippy::too_many_lines)]
    fn validate_search(
        &self,
        node_id: NodeId,
        node: &BetaNode,
        search: &crate::beta::MatchSearch,
        facts: &FactBase,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let (BetaNode::Negative {
            parent,
            alpha_memory,
            tests,
            sequence,
            ..
        }
        | BetaNode::Exists {
            parent,
            alpha_memory,
            tests,
            sequence,
            ..
        }) = node
        else {
            return Ok(());
        };
        let sequence = sequence.as_deref();
        let upstream = self
            .beta
            .memory_id_for_node(*parent)
            .and_then(|id| self.beta.get_memory(id))
            .ok_or("missing conditional parent memory")?;
        let barred = match node {
            BetaNode::Negative { neg_memory, .. } => {
                let memory = self.beta.get_neg_memory(*neg_memory);
                memory.and_then(|memory| memory.barred)
            }
            _ => None,
        };
        // Only a reset does that, to conditions that start a rule.
        require!(
            barred.map_or(true, |barred| {
                *parent == self.beta.root_id
                    && search.passing.is_some()
                    && !self.unprimed.contains(&node_id)
                    && upstream.contains(barred)
            }),
            "match is barred without a leading test CE that failed"
        );
        let alpha = self
            .alpha
            .get_memory(*alpha_memory)
            .ok_or("missing conditional alpha memory")?;
        let cost = 1 + tests.len() + sequence.map_or(0, SequencePattern::logical_width);
        // Whether a fact can decide about a partial match, and whether it must.
        let mut outcome = |held: &TestValues<'_>, id| {
            let fact = &facts.get(id).ok_or("missing conditional fact")?.fact;
            let mut errs = false;
            let splits = alpha.walk.as_ref().and_then(|walk| walk.splits.get(&id));
            for lengths in splits.into_iter().flatten() {
                work.spend(cost)?;
                let view = sequence
                    .and_then(|plan| plan.project(fact, lengths))
                    .ok_or("invalid sequence capture lengths")?;
                match crate::rete::check_split_join(&view, held, tests) {
                    TestOutcome::Pass => return Ok(TestOutcome::Pass),
                    outcome => errs |= outcome == TestOutcome::Error,
                }
            }
            if splits.is_none() {
                if let Some(plan) = sequence {
                    return Ok(any_sequence_match(fact, held, tests, plan, work)?.into());
                }
                work.spend(cost)?;
                return Ok(crate::rete::check_join(fact, held, tests));
            }
            Ok::<_, SnapshotValidationError>(if errs {
                TestOutcome::Error
            } else {
                TestOutcome::Fail
            })
        };
        let (mut decided, mut passed) = (0, 0);
        for parent in upstream.iter() {
            let held = self
                .token_store
                .values_for_tests(parent)
                .ok_or("missing conditional parent token")?;
            let (fact, passthrough) = self.search_state(node, parent)?;
            if let Some(fact) = fact {
                decided += 1;
                require!(
                    alpha.contains(fact) && outcome(&held, fact)? != TestOutcome::Fail,
                    "partial match is decided by a fact that does not match it"
                );
            }
            let goes_on = fact.is_none() == matches!(node, BetaNode::Negative { .. });
            let goes_on = goes_on && !self.unprimed.contains(&node_id);
            require!(
                passthrough.is_some() == goes_on
                    || (goes_on && fact.is_none() && search.passing.is_some()),
                "partial match passes against the match that decides about it"
            );
            if let Some(passthrough) = passthrough {
                passed += 1;
                self.validate_passthrough(parent, passthrough, node_id)?;
            }
            if fact.is_none() && search.matching.is_none() && search.passing.is_none() {
                for fact in crate::rete::collect_candidate_facts(
                    alpha,
                    crate::rete::indexable_tests(tests, sequence),
                    &held,
                ) {
                    let missed = outcome(&held, fact)?;
                    require!(
                        missed == TestOutcome::Fail
                            || (missed == TestOutcome::Error
                                && matches!(node, BetaNode::Exists { .. })),
                        "partial match lacks the match that decides about it"
                    );
                }
            }
        }
        let output = self
            .beta
            .memory_id_for_node(node_id)
            .and_then(|id| self.beta.get_memory(id))
            .ok_or("missing conditional output memory")?;
        require_eq!(output.len(), passed);
        let (all_decided, all_passed) = match node {
            BetaNode::Negative { neg_memory, .. } => self
                .beta
                .get_neg_memory(*neg_memory)
                .map(|memory| (memory.blocked.len(), memory.unblocked.len())),
            BetaNode::Exists { exists_memory, .. } => self
                .beta
                .get_exists_memory(*exists_memory)
                .map(|memory| (memory.support.len(), memory.satisfied.len())),
            _ => None,
        }
        .ok_or("missing conditional memory")?;
        require!(
            all_decided == decided && all_passed == passed,
            "conditional memory holds a foreign partial match"
        );
        Ok(())
    }

    /// The fact that decides about a partial match, and the token that passes it
    /// on.
    fn search_state(
        &self,
        node: &BetaNode,
        parent: crate::token::TokenId,
    ) -> Result<(Option<crate::fact::FactId>, Option<crate::token::TokenId>), SnapshotValidationError>
    {
        let single = |count: usize| -> Result<(), SnapshotValidationError> {
            require!(count <= 1, "partial match is decided by several facts");
            Ok(())
        };
        match node {
            BetaNode::Negative { neg_memory, .. } => {
                let memory = self
                    .beta
                    .get_neg_memory(*neg_memory)
                    .ok_or("missing negative memory")?;
                let blockers = memory.blocked.get(&parent);
                single(blockers.map_or(0, crate::ordered_set::OrderedSet::len))?;
                Ok((
                    memory.primary_blocker(parent),
                    memory.get_passthrough(parent),
                ))
            }
            BetaNode::Exists { exists_memory, .. } => {
                let memory = self
                    .beta
                    .get_exists_memory(*exists_memory)
                    .ok_or("missing exists memory")?;
                single(memory.support_count(parent))?;
                Ok((
                    memory.primary_support(parent),
                    memory.get_passthrough(parent),
                ))
            }
            _ => Ok((None, None)),
        }
    }

    fn validate_passthrough(
        &self,
        parent: crate::token::TokenId,
        token: crate::token::TokenId,
        node: NodeId,
    ) -> Result<(), SnapshotValidationError> {
        let token = self
            .token_store
            .get(token)
            .ok_or("dangling pass-through token")?;
        require!(
            token.parent == Some(parent)
                && token.fact.is_none()
                && token.values.is_empty()
                && token.owner_node == node,
            "invalid pass-through token"
        );
        Ok(())
    }

    fn validate_join_memberships(
        &self,
        facts: &FactBase,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let mut alike = rustc_hash::FxHashMap::<Comparisons<'_>, Vec<NodeId>>::default();
        for (&node_id, node) in &self.beta.nodes {
            let BetaNode::Join {
                parent,
                alpha_memory,
                tests,
                memory,
                sequence,
                ..
            } = node
            else {
                continue;
            };
            if let Some(sequence) = sequence.as_deref() {
                let memory = self.beta.get_memory(*memory).ok_or("missing join memory")?;
                let alpha = self
                    .alpha
                    .get_memory(*alpha_memory)
                    .ok_or("missing join alpha memory")?;
                self.validate_sequence_join(memory, alpha, tests, sequence, facts, work)?;
            } else {
                let comparisons = Comparisons {
                    parent: *parent,
                    alpha_memory: *alpha_memory,
                    tests,
                    sequence: None,
                };
                alike.entry(comparisons).or_default().push(node_id);
            }
        }
        for (comparisons, nodes) in alike {
            self.validate_joins(&comparisons, &nodes, facts, work)?;
        }
        Ok(())
    }

    /// Check that joins which compare alike have the pairs of partial matches and facts
    /// that match.
    fn validate_joins(
        &self,
        comparisons: &Comparisons<'_>,
        nodes: &[NodeId],
        facts: &FactBase,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let &Comparisons {
            parent,
            alpha_memory,
            tests,
            ..
        } = comparisons;
        // How many joins have each pair, and which of them came last. Those whose tests
        // the host evaluates can lack a pair, since it can have decided against that.
        let mut pairs = rustc_hash::FxHashMap::<_, (usize, NodeId)>::default();
        let mut certain = 0;
        for &node in nodes {
            work.step()?;
            let Some(BetaNode::Join {
                memory, host_tests, ..
            }) = self.beta.nodes.get(&node)
            else {
                continue;
            };
            let counted = host_tests.is_none();
            certain += usize::from(counted);
            let memory = self.beta.get_memory(*memory).ok_or("missing join memory")?;
            for id in memory.iter() {
                work.step()?;
                let token = self.token_store.get(id).ok_or("missing join token")?;
                let parent = token.parent.ok_or("join token has no parent")?;
                let fact = token.fact.ok_or("join token has no fact")?;
                let root = self.beta.root_id;
                let (count, last) = pairs.entry((parent, fact)).or_insert((0, root));
                require!(*last != node, "duplicate join match");
                *last = node;
                *count += usize::from(counted);
            }
        }
        let upstream = self
            .beta
            .memory_id_for_node(parent)
            .and_then(|id| self.beta.get_memory(id))
            .ok_or("missing join parent memory")?;
        let alpha = self
            .alpha
            .get_memory(alpha_memory)
            .ok_or("missing join alpha memory")?;
        for parent in upstream.iter() {
            let held = self
                .token_store
                .values_for_tests(parent)
                .ok_or("missing upstream token")?;
            for fact_id in crate::rete::collect_candidate_facts(
                alpha,
                crate::rete::indexable_tests(tests, None),
                &held,
            ) {
                work.spend(tests.len() + 1)?;
                let fact = &facts.get(fact_id).ok_or("missing alpha fact")?.fact;
                if crate::rete::evaluate_join(fact, &held, tests) {
                    let count = pairs
                        .remove(&(parent, fact_id))
                        .map_or(0, |(count, _)| count);
                    require!(count == certain, "missing positive join match at {nodes:?}");
                }
            }
        }
        require!(pairs.is_empty(), "unexpected positive join match");
        Ok(())
    }

    /// Sequence tokens record their split, so each one is checked for
    /// soundness by rebuilding that single split in `O(width)`.
    /// Completeness is not re-enumerated: every split of every parent and
    /// alpha fact pair is combinatorial and would not fit the work budget.
    fn validate_sequence_join(
        &self,
        memory: &crate::beta::BetaMemory,
        alpha: &AlphaMemory,
        tests: &[JoinTest],
        sequence: &SequencePattern,
        facts: &FactBase,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        let mut seen = rustc_hash::FxHashSet::default();
        let mut value_costs = rustc_hash::FxHashMap::default();
        for id in memory.iter() {
            let token = self.token_store.get(id).ok_or("missing join token")?;
            let parent_id = token.parent.ok_or("join token has no parent")?;
            let fact_id = token.fact.ok_or("join token has no fact")?;
            let lengths = self
                .token_store
                .match_lengths(id)
                .ok_or("join token has inconsistent sequence metadata")?;
            require!(
                seen.insert((parent_id, fact_id, lengths)),
                "duplicate join match"
            );
            require!(
                alpha.contains(fact_id),
                "join token fact is not in its alpha memory"
            );
            let held = self
                .token_store
                .values_for_tests(parent_id)
                .ok_or("missing join parent")?;
            let entry = facts.get(fact_id).ok_or("missing join fact")?;
            let fact = &entry.fact;
            work.spend(split_cost(sequence, tests))?;
            let split = sequence
                .project(fact, lengths)
                .ok_or("invalid sequence capture lengths")?;
            require!(
                crate::rete::split_matches(&split, &held, tests, sequence),
                "unexpected positive join match"
            );
            // Tests that read a capture copied and compared it.
            if split.copied_capture() {
                let value_cost = match value_costs.entry(fact_id) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => *entry.insert(fact_value_cost(fact, work)?),
                };
                work.spend(value_cost.saturating_mul(2))?;
            }
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn snapshot_rule_ids(&self) -> impl Iterator<Item = RuleId> + '_ {
        self.beta.terminals.keys().copied()
    }

    /// Template sequence plans paired with their original template identities.
    /// The runtime uses this after core validation to check physical sources
    /// against registered slot widths and scalar/multifield declarations.
    #[doc(hidden)]
    pub fn snapshot_template_sequence_patterns(
        &self,
    ) -> Result<Vec<(crate::fact::TemplateId, &SequencePattern)>, String> {
        self.snapshot_template_sequence_patterns_checked()
            .map_err(|error| error.to_string())
    }

    /// Validate while retaining the distinction between malformed state and resource limits.
    #[doc(hidden)]
    pub fn snapshot_template_sequence_patterns_checked(
        &self,
    ) -> Result<Vec<(crate::fact::TemplateId, &SequencePattern)>, SnapshotValidationError> {
        let mut work = Work(MAX_VALIDATION_WORK);
        let entries = self.alpha_memory_entry_types(&mut work)?;
        let mut plans = Vec::new();
        for node in self.beta.nodes.values() {
            work.step()?;
            if let BetaNode::Join {
                alpha_memory,
                sequence: Some(sequence),
                ..
            }
            | BetaNode::Negative {
                alpha_memory,
                sequence: Some(sequence),
                ..
            }
            | BetaNode::Exists {
                alpha_memory,
                sequence: Some(sequence),
                ..
            } = node
            {
                if let Some(AlphaEntryType::Template(template)) = entries.get(alpha_memory) {
                    plans.push((*template, sequence.as_ref()));
                }
            }
        }
        Ok(plans)
    }

    fn alpha_memory_entry_types(
        &self,
        work: &mut Work,
    ) -> Result<rustc_hash::FxHashMap<AlphaMemoryId, AlphaEntryType>, SnapshotValidationError> {
        let mut paths = vec![None; self.alpha.nodes.len()];
        let mut memories = rustc_hash::FxHashMap::default();
        for (index, node) in self.alpha.nodes.iter().enumerate() {
            work.step()?;
            if let AlphaNode::Entry { entry_type, .. } = node {
                paths[index] = Some(entry_type.clone());
            }
            let entry = paths[index]
                .clone()
                .ok_or("alpha path has no entry source")?;
            for child in node.children() {
                work.step()?;
                require!(child.0 as usize > index, "cyclic alpha source path");
                *paths
                    .get_mut(child.0 as usize)
                    .ok_or("dangling alpha source child")? = Some(entry.clone());
            }
            if let Some(memory) = node.memory() {
                memories.insert(memory, entry);
            }
        }
        Ok(memories)
    }

    /// The templates of the patterns, and those that their constraints query.
    #[doc(hidden)]
    pub fn snapshot_template_ids(&self) -> impl Iterator<Item = crate::fact::TemplateId> + '_ {
        let entries = self.alpha.entry_nodes.keys();
        let entries = entries.filter_map(|entry| match entry {
            AlphaEntryType::Template(id) => Some(*id),
            AlphaEntryType::OrderedRelation(_) => None,
        });
        let tests = self.beta.patterns.tree.keys().flat_map(|it| &it.key.tests);
        entries.chain(tests.flat_map(crate::pattern_network::ExpressionKey::templates))
    }

    #[doc(hidden)]
    pub fn validate_snapshot_rules(
        &self,
        metadata: impl Fn(RuleId) -> Option<RuleMetadata>,
    ) -> Result<(), String> {
        self.validate_snapshot_rules_checked(metadata, |_, _, _| Ok(()))
            .map_err(|error| error.to_string())
    }

    /// Validate while retaining the distinction between malformed state and resource limits.
    ///
    /// `finds` checks that the given variables of a rule are all that its actions read,
    /// or with indices all that these match-time conditions of it read.
    #[doc(hidden)]
    pub fn validate_snapshot_rules_checked(
        &self,
        metadata: impl Fn(RuleId) -> Option<RuleMetadata>,
        finds: impl Fn(RuleId, Option<&[u32]>, &[VarId]) -> Result<(), SnapshotValidationError>,
    ) -> Result<(), SnapshotValidationError> {
        let metadata = |rule| metadata(rule).ok_or("rule lacks runtime metadata");
        let condition = |rule, index: u32| -> Result<(), SnapshotValidationError> {
            require!(
                (index as usize) < metadata(rule)?.conditions,
                "dangling predicate condition"
            );
            Ok(())
        };
        for node in self.beta.nodes.values() {
            if let BetaNode::Terminal {
                rule,
                salience,
                complexity,
                variables,
                ..
            } = node
            {
                let expected = metadata(*rule)?;
                require_eq!(*salience, expected.salience);
                require_eq!(*complexity, expected.complexity);
                finds(*rule, None, &variables.iter().collect::<Vec<_>>())?;
            }
            for owner in node.host_tests().flat_map(|tests| &tests.owners) {
                require!(
                    same_members(&owner.conditions, &owner.conditions),
                    "rule has the same condition twice"
                );
                for &index in &owner.conditions {
                    condition(owner.rule, index)?;
                }
                let variables: Vec<_> = owner.variables.iter().collect();
                finds(owner.rule, Some(&owner.conditions), &variables)?;
            }
        }
        let walks = self.alpha.memories.iter().filter_map(|it| it.walk.as_ref());
        for owner in walks.flat_map(|walk| &walk.owners) {
            metadata(owner.rule)?;
            for expression in &owner.expressions {
                let index = expression.condition_index;
                condition(owner.rule, index)?;
                let variables = expression.variables.iter().map(|&(_, variable)| variable);
                finds(owner.rule, Some(&[index]), &variables.collect::<Vec<_>>())?;
            }
        }
        Ok(())
    }
}

/// Check the facts that a negative or exists memory lists for a partial match against
/// those that match it. Left scans and later right assertions both retain
/// oldest-first supports. Reordering identical members would change the primary
/// one after restoration.
fn validate_listed_facts(
    listed: &OrderedSet<FactId>,
    matches: &rustc_hash::FxHashSet<FactId>,
    facts: &FactBase,
    work: &mut Work,
) -> Result<(), SnapshotValidationError> {
    require!(
        listed.len() == matches.len(),
        "incomplete blocker or support membership"
    );
    let mut previous = None;
    for fact in listed {
        work.step()?;
        require!(
            matches.contains(fact),
            "incomplete blocker or support membership"
        );
        let timestamp = facts
            .get(*fact)
            .ok_or("missing blocker or support")?
            .timestamp;
        require!(
            previous.map_or(true, |earlier| earlier < timestamp),
            "blockers or supports are not in assertion order"
        );
        previous = Some(timestamp);
    }
    Ok(())
}

/// What the runtime knows about a compiled rule.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct RuleMetadata {
    pub salience: crate::beta::Salience,
    pub complexity: u16,
    /// The number of its match-time conditions.
    pub conditions: usize,
}

/// Check the recorded matches of a fact for a walked pattern as far as the
/// network can: each split divides the fact, passes the constant tests, and
/// comes after the one before it.
fn validate_accepted_splits(
    memory: &AlphaMemory,
    id: crate::fact::FactId,
    fact: &Fact,
    work: &mut Work,
) -> Result<(), SnapshotValidationError> {
    use crate::pattern_walk::{FieldView, WalkTest};

    let walk = memory.walk.as_ref().ok_or("missing walked pattern")?;
    let plan = &walk.plan;
    let splits = walk.splits.get(&id);
    require!(
        splits.is_some() == plan.sequence.is_some() && splits.map_or(true, |it| !it.is_empty()),
        "walked pattern lacks the splits of its fact"
    );
    let constants = |test: &WalkTest| match test {
        WalkTest::Constant(test) => constant_test_cost(test),
        WalkTest::Expression(_) => 0,
    };
    let width = plan.sequence.as_ref().map_or(0, |it| it.logical_width());
    let cost = 1 + width + plan.all_tests().map(constants).sum::<usize>();
    let views = if let (Some(sequence), Some(splits)) = (&plan.sequence, splits) {
        work.spend(splits.len().saturating_mul(cost))?;
        splits
            .iter()
            .map(|lengths| sequence.project(fact, lengths).map(FieldView::Split))
            .collect()
    } else {
        work.spend(cost)?;
        vec![Some(FieldView::Physical(fact))]
    };
    for view in views {
        let view = view.ok_or("invalid sequence capture lengths")?;
        let passes = plan.all_tests().all(|test| match test {
            WalkTest::Constant(test) => {
                crate::alpha::evaluate_field_test(test, |slot| view.get(slot))
            }
            WalkTest::Expression(_) => true,
        });
        require!(passes, "walked pattern holds a fact that fails its tests");
    }
    let lengths = splits.into_iter().flatten().collect::<Vec<_>>();
    // The walk tries longer captures first, the earliest capture outermost.
    require!(
        lengths.windows(2).all(|pair| pair[0] > pair[1]),
        "splits of a walked pattern are not in the order of the walk"
    );
    Ok(())
}

impl crate::compiler::ReteCompiler {
    /// Next executable ID, checked against runtime metadata's retained capacity.
    #[doc(hidden)]
    #[must_use]
    pub const fn snapshot_next_rule_id(&self) -> u32 {
        self.next_rule_id
    }

    /// The templates that the tests of shared nodes query.
    #[doc(hidden)]
    pub fn snapshot_template_ids(&self) -> impl Iterator<Item = crate::fact::TemplateId> + '_ {
        self.shared_nodes
            .keys()
            .flat_map(|key| [&key.matching, &key.passing])
            .filter_map(|tests| tests.as_ref()?.expression())
            .flat_map(crate::pattern_network::ExpressionKey::templates)
    }

    #[doc(hidden)]
    pub fn validate_snapshot(
        &self,
        rete: &ReteNetwork,
        symbols: &SymbolTable,
    ) -> Result<(), String> {
        self.validate_snapshot_checked(rete, symbols)
            .map_err(|error| error.to_string())
    }

    /// Validate while retaining the distinction between malformed state and resource limits.
    #[doc(hidden)]
    pub fn validate_snapshot_checked(
        &self,
        rete: &ReteNetwork,
        symbols: &SymbolTable,
    ) -> Result<(), SnapshotValidationError> {
        let mut work = Work(MAX_VALIDATION_WORK);
        require!(
            self.next_rule_id > 0 && self.next_rule_id < u32::MAX,
            "invalid rule allocation counter"
        );
        let rules = rete.beta.nodes.values().flat_map(|node| {
            let rule = match node {
                BetaNode::Terminal { rule, .. } => Some(*rule),
                _ => None,
            };
            let owners = node.host_tests().flat_map(|tests| &tests.owners);
            rule.into_iter().chain(owners.map(|owner| owner.rule))
        });
        for rule in rules {
            require!(
                rule.0 > 0 && rule.0 < self.next_rule_id,
                "rule exceeds compiler allocation counter"
            );
        }
        require_eq!(self.alpha_path_cache.len(), rete.alpha.memories.len());
        let mut parents = vec![None; rete.alpha.nodes.len()];
        let mut owners = vec![None; rete.alpha.memories.len()];
        for (index, node) in rete.alpha.nodes.iter().enumerate() {
            let id =
                NodeId(u32::try_from(index).map_err(|_| {
                    SnapshotValidationError::LimitExceeded("32-bit alpha node index")
                })?);
            for child in node.children() {
                *parents
                    .get_mut(child.0 as usize)
                    .ok_or("dangling alpha child")? = Some(id);
            }
            if let Some(memory) = node.memory() {
                *owners
                    .get_mut(memory.0 as usize)
                    .ok_or("dangling alpha memory")? = Some(id);
            }
        }
        let mut cached_memories = rustc_hash::FxHashSet::default();
        for (key, memory) in &self.alpha_path_cache {
            require!(
                cached_memories.insert(*memory),
                "duplicate cached alpha memory"
            );
            let mut id = owners
                .get(memory.0 as usize)
                .copied()
                .flatten()
                .ok_or("cached alpha memory lacks owner")?;
            let walk = rete.alpha.memories[memory.0 as usize].walk.as_ref();
            require!(
                walk.map(|walk| &walk.plan) == key.walk.as_ref()
                    && (walk.is_none() || key.tests.is_empty()),
                "cached walked pattern mismatch"
            );
            if walk.is_some() {
                id = parents[id.0 as usize].ok_or("cached walked pattern lacks its entry")?;
            }
            for expected in key.tests.iter().rev() {
                work.spend(constant_test_cost(expected))?;
                require!(
                    matches!(rete.alpha.nodes.get(id.0 as usize), Some(AlphaNode::ConstantTest { test, .. }) if test == expected),
                    "cached alpha test mismatch"
                );
                id = parents
                    .get(id.0 as usize)
                    .copied()
                    .flatten()
                    .ok_or("cached alpha path lacks ancestor")?;
            }
            require!(
                matches!(rete.alpha.nodes.get(id.0 as usize), Some(AlphaNode::Entry { entry_type, .. }) if *entry_type == key.entry_type),
                "cached alpha entry mismatch"
            );
        }
        self.validate_shared_nodes(rete, symbols, &mut work)
    }

    /// What identifies each node by which rules can find it.
    fn node_keys(
        &self,
        symbols: &SymbolTable,
        work: &mut Work,
    ) -> Result<rustc_hash::FxHashMap<NodeId, &crate::compiler::NodeKey>, SnapshotValidationError>
    {
        use crate::compiler::NodeKind;
        use crate::pattern_network::ExpressionKey;

        let mut keys = rustc_hash::FxHashMap::default();
        for (key, nodes) in &self.shared_nodes {
            work.spend(nodes.len())?;
            for tests in [&key.matching, &key.passing].into_iter().flatten() {
                work.spend(tests.len())?;
                let expression = tests.expression().into_iter();
                for constant in expression.flat_map(ExpressionKey::constants) {
                    symbols.validate_snapshot_value_checked(&constant.to_value())?;
                }
            }
            let of_pattern = matches!(
                key.kind,
                NodeKind::Join(_) | NodeKind::Negative(_) | NodeKind::Exists(_)
            );
            require!(
                nodes.len() == 1 || (of_pattern && !nodes.is_empty()),
                "wrong number of cached beta nodes"
            );
            // The first one that suits a rule is shared.
            require!(
                nodes.windows(2).all(|pair| pair[0].0 < pair[1].0),
                "cached beta nodes are not in the order of their creation"
            );
            for id in nodes {
                require!(
                    keys.insert(*id, key).is_none(),
                    "duplicate cached beta node"
                );
            }
        }
        Ok(keys)
    }

    /// Check that the tests in a key read what is bound before the node. Those of one rule
    /// have to belong to that rule at the node. If there are none, the key stands for a
    /// group which the rule does not share.
    fn validate_test_key(
        rete: &ReteNetwork,
        places: &NodePlaces,
        id: NodeId,
        key: &crate::compiler::TestKey,
        tests: Option<&crate::beta::HostTests>,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        use crate::compiler::TestKey;

        let is_join = |join| matches!(rete.beta.nodes.get(&join), Some(BetaNode::Join { .. }));
        let valid = match (key, tests.map(|tests| &tests.owners[..])) {
            (TestKey::Expression(key), _) => key
                .bound_joins()
                .all(|join| is_join(join) && places.is_behind(id, join)),
            (TestKey::Own(rule, conditions), Some([owner])) => {
                owner.rule == *rule && owner.conditions == *conditions
            }
            (TestKey::Own(..), Some(_)) => false,
            (TestKey::Own(rule, conditions), None) => {
                conditions.is_empty() && Self::is_only_below(rete, id, *rule, work)?
            }
        };
        require!(valid, "cached beta node reads what is not bound");
        Ok(())
    }

    /// Check that rules can find each node by what identifies it.
    /// Whether a rule has a node and shares it with no other one. The node can be in a
    /// group within others, which lead to the rule through their partners.
    fn is_only_below(
        rete: &ReteNetwork,
        node: NodeId,
        rule: crate::beta::RuleId,
        work: &mut Work,
    ) -> Result<bool, SnapshotValidationError> {
        let mut visited = rustc_hash::FxHashSet::default();
        let mut pending = vec![node];
        while let Some(id) = pending.pop() {
            work.step()?;
            if !visited.insert(id) {
                continue;
            }
            match rete.beta.nodes.get(&id) {
                Some(BetaNode::Terminal { rule: other, .. }) if *other != rule => {
                    return Ok(false);
                }
                Some(BetaNode::NccPartner { ncc_node, .. }) => pending.push(*ncc_node),
                Some(node) => pending.extend(children(node)),
                None => return Ok(false),
            }
        }
        let terminal = rete.beta.terminals.get(&rule);
        Ok(terminal.is_some_and(|terminal| visited.contains(terminal)))
    }

    fn validate_shared_nodes(
        &self,
        rete: &ReteNetwork,
        symbols: &SymbolTable,
        work: &mut Work,
    ) -> Result<(), SnapshotValidationError> {
        use crate::compiler::{NodeKey, NodeKind, PatternInput};

        let mut keys = self.node_keys(symbols, work)?;
        let places = NodePlaces::new(&rete.beta);
        let input = |id: &NodeId| {
            let (pattern, alpha_memory) = rete.beta.pattern_entry(*id)?;
            Some(PatternInput {
                alpha_memory,
                pattern,
            })
        };
        for (id, node) in &rete.beta.nodes {
            work.step()?;
            let kind = match node {
                BetaNode::Join { .. } => input(id).map(NodeKind::Join),
                BetaNode::Negative { .. } => input(id).map(NodeKind::Negative),
                BetaNode::Exists { .. } => input(id).map(NodeKind::Exists),
                BetaNode::Ncc {
                    partner, exists, ..
                } => {
                    let bottom = rete.beta.get_node(*partner).and_then(parent);
                    bottom.map(if *exists {
                        NodeKind::ExistsNcc
                    } else {
                        NodeKind::Ncc
                    })
                }
                BetaNode::Predicate { .. } => Some(NodeKind::Predicate),
                BetaNode::Root { .. } | BetaNode::Terminal { .. } | BetaNode::NccPartner { .. } => {
                    require!(!keys.contains_key(id), "cached node of another kind");
                    continue;
                }
            };
            let kind = kind.ok_or("beta node without its input")?;
            let node_parent = parent(node).ok_or("missing beta parent")?;
            let key = keys.remove(id).ok_or("beta node is not cached")?;
            let (matching, passing) = match node {
                BetaNode::Ncc { passing, .. } => (None, passing.as_deref()),
                BetaNode::Negative { search, .. } | BetaNode::Exists { search, .. } => {
                    let search = search.as_deref();
                    (
                        search.and_then(|it| it.matching.as_ref()),
                        search.and_then(|it| it.passing.as_ref()),
                    )
                }
                node => (node.host_tests().next(), None),
            };
            let NodeKey {
                parent: cached_parent,
                kind: cached_kind,
                tests: cached_tests,
                covered,
                matching: matching_key,
                passing: passing_key,
                ..
            } = key;
            work.spend(cached_tests.len())?;
            require!(
                *cached_parent == node_parent
                    && *cached_kind == kind
                    && cached_tests == node.join_tests()
                    && (matching_key.is_some()
                        || matching.is_none() && (!covered || cached_tests.is_empty()))
                    && passing_key.is_some() == passing.is_some(),
                "cached beta node mismatch"
            );
            for (key, tests) in [(matching_key, matching), (passing_key, passing)] {
                if let Some(key) = key {
                    Self::validate_test_key(rete, &places, *id, key, tests, work)?;
                }
            }
        }
        require!(keys.is_empty(), "dangling cached beta node");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_limits_remain_distinct_from_invalid_symbols_and_instances() {
        use crate::symbol::{InstanceName, Symbol, SymbolId};

        let symbols = SymbolTable::new();
        for id in [SymbolId::Ascii(u32::MAX), SymbolId::Utf8(u32::MAX)] {
            for value in [
                Value::Symbol(Symbol(id)),
                Value::InstanceName(InstanceName::from_symbol(Symbol(id))),
            ] {
                let error = symbols.validate_snapshot_value_checked(&value).unwrap_err();
                assert!(matches!(error, SnapshotValidationError::InvalidState(_)));
                assert_eq!(
                    symbols.validate_snapshot_value(&value).unwrap_err(),
                    error.to_string()
                );
            }
        }

        let mut value = Value::Integer(1);
        for _ in 0..32 {
            value = Value::Multifield(Box::new(std::iter::once(value).collect()));
        }
        symbols.validate_snapshot_value_checked(&value).unwrap();
        value = Value::Multifield(Box::new(std::iter::once(value).collect()));
        assert_eq!(
            symbols.validate_snapshot_value_checked(&value).unwrap_err(),
            SnapshotValidationError::LimitExceeded("32-level value")
        );
    }

    #[test]
    fn snapshot_work_exhaustion_is_typed_and_does_not_underflow() {
        let mut work = Work(MAX_VALIDATION_WORK);
        work.spend(MAX_VALIDATION_WORK).unwrap();
        work.spend(0).unwrap();
        assert_eq!(
            work.step().unwrap_err(),
            SnapshotValidationError::LimitExceeded("validation work")
        );
        assert_eq!(work.0, 0);
        let mut work = Work(1);
        assert_eq!(
            work.spend(usize::MAX).unwrap_err(),
            SnapshotValidationError::LimitExceeded("validation work")
        );
        assert_eq!(work.0, 1);
    }

    #[test]
    fn late_orders_are_checked_without_visiting_the_matches() {
        const ORDERS: usize = 100;
        let mut rete = ReteNetwork::new();
        let alpha = AlphaMemoryId(0);
        let root = rete.beta.root_id();
        let (join, memory) = rete.beta.create_join_node(root, alpha, vec![], vec![]);
        let mut sibling = None;
        for _ in 0..ORDERS {
            for _ in 0..10 {
                let token = rete.token_store.insert(crate::token::Token {
                    fact: None,
                    values: crate::token::BoundValues::new(),
                    parent: None,
                    owner_node: join,
                });
                rete.beta.get_memory_mut(memory).unwrap().insert(token);
            }
            let (late, _) = rete.beta.create_join_node(join, alpha, vec![], vec![]);
            let now = rete.token_store.tick();
            let matches = rete.beta.get_memory_mut(memory).unwrap();
            matches.copy_order((late, false), sibling, (now - 1, now));
            sibling = Some((late, false));
        }
        let matches = rete.beta.get_memory(memory).unwrap();
        assert_eq!(matches.late_orders.len(), ORDERS);
        let mut times = rustc_hash::FxHashSet::default();
        rete.validate_late_orders(join, matches, &mut times, &mut Work(ORDERS))
            .unwrap();
    }

    /// One rule can bind a wide fact, which others below its join must not pay for.
    #[test]
    fn variables_are_checked_without_visiting_what_other_rules_bind() {
        use crate::alpha::SlotIndex;
        use crate::binding::VarId;

        const WIDTH: usize = 500;
        const RULES: usize = 100;
        let mut rete = ReteNetwork::new();
        let root = rete.beta.root_id();
        let bound = (0..WIDTH).map(SlotIndex::Ordered).collect();
        let (join, _) = rete
            .beta
            .create_join_node(root, AlphaMemoryId(0), vec![], bound);
        let first = BoundField {
            node: join,
            index: 0,
        };
        for rule in 0..RULES {
            let variables = RuleVariables {
                fields: [(VarId(0), first)].into(),
            };
            let salience = crate::Salience::DEFAULT;
            let rule = RuleId(u32::try_from(rule + 1).unwrap());
            rete.beta
                .create_rule_node(join, rule, (salience, 0), variables);
        }
        let places = NodePlaces::new(&rete.beta);
        let mut work = Work(RULES);
        for (&id, node) in &rete.beta.nodes {
            rete.validate_variables(id, node, &places, &mut work)
                .unwrap();
        }
        assert_eq!(work.0, 0);
    }

    #[test]
    fn snapshot_sequence_test_limit_is_typed_at_both_entry_points() {
        use crate::alpha::{ConstantTest, SlotIndex};
        use crate::sequence::{SequenceField, SequenceSegment, SequenceSource};

        let mut plan = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![SequenceField::Single],
            }],
            tests: vec![
                ConstantTest {
                    slot: SlotIndex::Ordered(0),
                    test_type: ConstantTestType::Equal(AtomKey::Integer(1)),
                };
                MAX_ALPHA_DEPTH
            ],
        };
        let symbols = SymbolTable::new();
        validate_sequence_plan(&plan, &[], None, &symbols, &mut Work(10_000)).unwrap();
        plan.tests.push(plan.tests[0].clone());
        assert_eq!(
            validate_sequence_plan(&plan, &[], None, &symbols, &mut Work(10_000)).unwrap_err(),
            SnapshotValidationError::LimitExceeded("64 tests per sequence pattern")
        );
        assert_eq!(
            validate_constant(
                &ConstantTest {
                    slot: SlotIndex::Ordered(0),
                    test_type: ConstantTestType::Sequence(Box::new(plan)),
                },
                &symbols,
            )
            .unwrap_err(),
            SnapshotValidationError::LimitExceeded("64 tests per sequence pattern")
        );
    }

    #[test]
    fn snapshot_supports_eight_compiled_ncc_levels_and_rejects_nine() {
        use crate::compiler::{CompilableCondition, CompilablePattern};

        let mut symbols = SymbolTable::new();
        let relation = symbols
            .intern_symbol("leaf", crate::StringEncoding::Ascii)
            .unwrap();
        for depth in [8, 9] {
            let mut condition = CompilableCondition::Pattern(CompilablePattern {
                fact_variable: None,
                entry_type: AlphaEntryType::OrderedRelation(relation),
                constant_tests: vec![],
                sequence: None,
                variable_slots: vec![],
                negated_variable_slots: vec![],
                negated: false,
                exists: false,
                path: None,
                walk: None,
                conditions: Vec::new(),
                join_key: None,
            });
            for _ in 0..depth {
                condition = CompilableCondition::Ncc(vec![condition]);
            }
            let mut facts = FactBase::new();
            let mut rete = ReteNetwork::new();
            crate::ReteCompiler::new()
                .compile_conditions(
                    &mut rete,
                    &facts,
                    RuleId(1),
                    crate::Salience::DEFAULT,
                    &[condition],
                )
                .unwrap();
            if depth == 9 {
                assert_eq!(
                    rete.validate_snapshot_checked(&facts, &symbols)
                        .unwrap_err(),
                    SnapshotValidationError::LimitExceeded("8-level compiled NCC nesting")
                );
                continue;
            }
            rete.validate_snapshot_checked(&facts, &symbols).unwrap();
            let id = facts.assert_ordered(relation, smallvec::smallvec![]);
            rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
            rete.validate_snapshot_checked(&facts, &symbols).unwrap();
            let removed = facts.retract(id).unwrap();
            rete.retract_fact(id, &removed.fact, &facts);
            rete.validate_snapshot_checked(&facts, &symbols).unwrap();
        }
    }

    #[test]
    fn snapshot_checks_ce_recency_and_terminal_complexity_even_without_facts() {
        let symbols = SymbolTable::new();
        let facts = FactBase::new();
        let mut rete = ReteNetwork::new();
        let mut compiler = crate::ReteCompiler::new();
        let plan = compiler
            .plan_conditions(crate::Salience::DEFAULT, vec![])
            .unwrap()
            .with_complexity(17);
        let installed = compiler.install_condition_plan(&mut rete, &facts, RuleId(1), plan);
        rete.validate_snapshot(&facts, &symbols).unwrap();
        let metadata = |complexity| {
            Some(RuleMetadata {
                salience: crate::Salience::DEFAULT,
                complexity,
                conditions: 0,
            })
        };
        rete.validate_snapshot_rules(|_| metadata(17)).unwrap();
        assert!(rete.validate_snapshot_rules(|_| metadata(18)).is_err());

        let original = rete.agenda.pop().unwrap();
        let mut forged = original.clone();
        forged.recency.clear();
        rete.agenda.add(forged);
        assert!(rete
            .validate_snapshot(&facts, &symbols)
            .unwrap_err()
            .contains("activation fact recency"));
        rete.agenda.pop();
        let mut forged = original.clone();
        forged.recency[0] = crate::RecencyTag::from_timestamp(crate::Timestamp::ZERO).unwrap();
        rete.agenda.add(forged);
        assert!(rete
            .validate_snapshot(&facts, &symbols)
            .unwrap_err()
            .contains("activation fact recency"));
        rete.agenda.pop();
        let mut forged = original.clone();
        forged.complexity = 18;
        rete.agenda.add(forged);
        assert!(rete
            .validate_snapshot(&facts, &symbols)
            .unwrap_err()
            .contains("does not match a terminal"));
        rete.agenda.pop();
        rete.agenda.add(original);
        if let Some(BetaNode::Terminal { complexity, .. }) =
            rete.beta.nodes.get_mut(&installed.terminal_node)
        {
            *complexity = 2048;
        } else {
            panic!("terminal missing");
        }
        assert!(rete
            .validate_snapshot(&facts, &symbols)
            .unwrap_err()
            .contains("invalid terminal complexity"));
    }

    #[test]
    fn snapshot_rejects_reordered_supports_after_fact_slot_reuse() {
        for (activate_before_facts, exists) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let mut symbols = SymbolTable::new();
            let relation = symbols
                .intern_symbol("blocker", crate::StringEncoding::Ascii)
                .unwrap();
            let mut facts = FactBase::new();
            let mut rete = ReteNetwork::new();
            let entry = rete
                .alpha
                .create_entry_node(AlphaEntryType::OrderedRelation(relation));
            let alpha = rete.alpha.create_memory(entry);
            let root = rete.beta.root_id();
            // Each is the first memory of its kind.
            let node = if exists {
                rete.beta.create_exists_node(root, alpha, vec![]).0
            } else {
                rete.beta.create_negative_node(root, alpha, vec![]).0
            };
            let terminal =
                rete.beta
                    .create_terminal_node(node, crate::RuleId(1), crate::Salience::DEFAULT);
            let priming =
                || crate::RulePriming::new(node, terminal, crate::rete::UnmatchedFacts::default());
            if activate_before_facts {
                rete.hostless(&facts).prime_rule(&priming());
            }
            let mut asserted = Vec::new();
            for value in 0..3 {
                let id = facts.assert_ordered(relation, smallvec::smallvec![Value::Integer(value)]);
                rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
                asserted.push(id);
            }
            if !activate_before_facts {
                rete.hostless(&facts).prime_rule(&priming());
            }
            let removed = facts.retract(asserted[1]).unwrap();
            rete.retract_fact(asserted[1], &removed.fact, &facts);
            let replacement =
                facts.assert_ordered(relation, smallvec::smallvec![Value::Integer(3)]);
            rete.assert_fact(replacement, &facts.get(replacement).unwrap().fact, &facts);
            rete.validate_snapshot(&facts, &symbols).unwrap();

            let listed = if exists {
                &mut rete.beta.exists_memories[0].support
            } else {
                &mut rete.beta.neg_memories[0].blocked
            };
            let supports = listed.values_mut().next().unwrap();
            assert_eq!(
                supports.iter().copied().collect::<Vec<_>>(),
                vec![asserted[0], asserted[2], replacement]
            );
            let mut reordered = crate::ordered_set::OrderedSet::default();
            for id in [asserted[2], asserted[0], replacement] {
                reordered.insert(id);
            }
            *supports = reordered;
            // Forward/reverse membership and block positions still agree, so
            // only snapshot validation can detect the forged primary support.
            rete.validate_consistency().unwrap();
            assert!(rete
                .validate_snapshot(&facts, &symbols)
                .unwrap_err()
                .contains("blockers or supports are not in assertion order"));
        }
    }

    #[test]
    fn snapshot_rejects_impossible_public_indexes_from_older_epochs() {
        let mut symbols = SymbolTable::new();
        let relation = symbols
            .intern_symbol("item", crate::StringEncoding::Ascii)
            .unwrap();
        let mut previous = FactBase::new();
        for _ in 0..3 {
            previous.assert_ordered(relation, smallvec::smallvec![]);
        }
        let id = previous.assert_ordered(relation, smallvec::smallvec![]);
        let timestamp = previous.get(id).unwrap().timestamp;
        assert_eq!(timestamp.get(), 3);
        let current = FactBase::new();
        for index in [0, 3, 4] {
            let address = FactAddress::new(id, 1, timestamp, index);
            current
                .validate_snapshot_fact_address(&address, 2, None, false)
                .unwrap();
        }
        let malformed = FactAddress::new(id, 1, timestamp, 1);
        assert!(current
            .validate_snapshot_fact_address(&malformed, 2, None, false)
            .unwrap_err()
            .contains("impossible historical public index"));
    }

    #[test]
    fn snapshot_rejects_fact_address_metadata_in_rete_index_keys() {
        use crate::alpha::SlotIndex;
        use crate::beta::{JoinTestType, RuleId, Salience};

        for (corrupt_alpha, invalid_index) in [(true, 0), (true, 99), (false, 0), (false, 99)] {
            let mut symbols = SymbolTable::new();
            let left = symbols
                .intern_symbol("left", crate::StringEncoding::Ascii)
                .unwrap();
            let right = symbols
                .intern_symbol("right", crate::StringEncoding::Ascii)
                .unwrap();
            let target_relation = symbols
                .intern_symbol("target", crate::StringEncoding::Ascii)
                .unwrap();
            let mut facts = FactBase::new();
            let target = facts.assert_ordered(target_relation, smallvec::smallvec![]);
            let timestamp = facts.get(target).unwrap().timestamp;
            let address = FactAddress::new(target, 0, timestamp, 1);
            let valid_key = AtomKey::FactAddress(address.clone());
            let invalid_address = FactAddress::new(target, 0, timestamp, invalid_index);
            // An older epoch's zero index is individually plausible, but it is
            // still inconsistent with the address stored in facts and bindings.
            if invalid_index == 0 {
                facts
                    .validate_snapshot_fact_address(&invalid_address, 1, None, false)
                    .unwrap();
            }
            let invalid_key = AtomKey::FactAddress(invalid_address);
            assert_eq!(valid_key, invalid_key, "public spelling is not identity");

            let mut rete = ReteNetwork::new();
            let left_entry = rete
                .alpha
                .create_entry_node(AlphaEntryType::OrderedRelation(left));
            let left_memory = rete.alpha.create_memory(left_entry);
            let right_entry = rete
                .alpha
                .create_entry_node(AlphaEntryType::OrderedRelation(right));
            let right_memory = rete.alpha.create_memory(right_entry);
            let slot = SlotIndex::Ordered(0);
            let (first_join, first_memory) =
                rete.beta
                    .create_join_node(rete.beta.root_id(), left_memory, vec![], vec![slot]);
            let variable = BoundField {
                node: first_join,
                index: 0,
            };
            rete.beta
                .get_memory_mut(first_memory)
                .unwrap()
                .request_var_index_empty(variable);
            rete.alpha
                .get_memory_mut(right_memory)
                .unwrap()
                .request_index_empty(slot);
            let (last_join, _) = rete.beta.create_join_node(
                first_join,
                right_memory,
                vec![JoinTest {
                    alpha_slot: slot,
                    beta_var: variable,
                    test_type: JoinTestType::Equal,
                }],
                vec![],
            );
            rete.beta
                .create_terminal_node(last_join, RuleId(1), Salience::DEFAULT);
            for relation in [left, right] {
                let id = facts.assert_ordered(
                    relation,
                    smallvec::smallvec![Value::FactAddress(address.clone())],
                );
                rete.assert_fact(id, &facts.get(id).unwrap().fact, &facts);
            }
            rete.validate_snapshot(&facts, &symbols).unwrap();
            if corrupt_alpha {
                let keys = rete
                    .alpha
                    .get_memory_mut(right_memory)
                    .unwrap()
                    .slot_indices
                    .get_mut(&slot)
                    .unwrap();
                let members = keys.remove(&valid_key).unwrap();
                keys.insert(invalid_key, members);
            } else {
                let keys = rete
                    .beta
                    .get_memory_mut(first_memory)
                    .unwrap()
                    .var_indices
                    .get_mut(&variable)
                    .unwrap();
                let members = keys.remove(&valid_key).unwrap();
                keys.insert(invalid_key, members);
            }
            // Address identity still matches, but the persisted presentation
            // metadata must match the rebuilt key for each index family.
            assert!(rete
                .validate_snapshot(&facts, &symbols)
                .unwrap_err()
                .contains("inconsistent fact address index metadata"));
        }
    }

    #[test]
    fn snapshot_disjunction_checks_nested_constants_and_limits() {
        use crate::alpha::{ConstantTest, SlotIndex};
        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Any(vec![vec![ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::Equal(crate::value::AtomKey::String(
                    crate::string::FerricString::Ascii(Box::new([0xff])),
                )),
            }]]),
        };
        assert!(validate_constant(&test, &SymbolTable::new())
            .unwrap_err()
            .to_string()
            .contains("invalid ASCII string"));
        let mut deep = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(crate::value::AtomKey::Integer(0)),
        };
        for _ in 0..MAX_ALPHA_DEPTH {
            deep = ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::Any(vec![vec![deep]]),
            };
        }
        assert_eq!(
            validate_constant(&deep, &SymbolTable::new()).unwrap_err(),
            SnapshotValidationError::LimitExceeded("64 tests per constant constraint")
        );
    }

    #[test]
    fn snapshot_sequence_disjunction_charges_nested_alternatives() {
        use crate::alpha::{ConstantTest, SlotIndex};
        use crate::sequence::{SequenceField, SequenceSegment, SequenceSource};
        let mut symbols = SymbolTable::new();
        let fact = Fact::Ordered(crate::fact::OrderedFact {
            relation: symbols
                .intern_symbol("row", crate::StringEncoding::Ascii)
                .unwrap(),
            fields: smallvec::smallvec![Value::Integer(0)],
        });
        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::EqualAny(vec![crate::value::AtomKey::Integer(-1); 100]),
        };
        let plan = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![SequenceField::Single],
            }],
            tests: vec![ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::Any(vec![vec![test.clone()], vec![test]]),
            }],
        };
        assert_eq!(
            any_sequence_match(&fact, &(), &[], &plan, &mut Work(100)).unwrap_err(),
            SnapshotValidationError::LimitExceeded("validation work")
        );
        assert!(!any_sequence_match(&fact, &(), &[], &plan, &mut Work(1000)).unwrap());
    }

    #[test]
    fn snapshot_sequence_disjunction_detects_nested_capture_reads() {
        use crate::alpha::{ConstantTest, SlotIndex};
        use crate::sequence::{SequenceField, SequenceSegment, SequenceSource};
        let plan = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![SequenceField::Single, SequenceField::Multi],
            }],
            tests: vec![ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::Any(vec![vec![ConstantTest {
                    slot: SlotIndex::Ordered(0),
                    test_type: ConstantTestType::EqualSlot(SlotIndex::Ordered(1)),
                }]]),
            }],
        };
        assert!(sequence_tests_read_captures(&plan));
    }

    #[test]
    fn bound_captures_prune_validation_and_charge_their_comparison() {
        use crate::alpha::SlotIndex;
        use crate::beta::{JoinTest, JoinTestType};
        use crate::sequence::{SequenceField, SequenceSegment, SequenceSource};
        use crate::{Comparison, ComparisonOp};
        let mut symbols = SymbolTable::new();
        let relation = symbols
            .intern_symbol("row", crate::StringEncoding::Ascii)
            .unwrap();
        let row = |fields: Vec<Value>| {
            Fact::Ordered(crate::fact::OrderedFact {
                relation,
                fields: fields.into(),
            })
        };
        let text = |byte: u8, length: usize| {
            Value::String(crate::string::FerricString::Ascii(
                vec![byte; length].into_boxed_slice(),
            ))
        };
        let list = |fields: Vec<Value>| Value::Multifield(Box::new(fields.into_iter().collect()));
        let holding =
            |value| crate::BoundValues::from_iter([Some(crate::binding::ValueRef::new(value))]);
        // (row $?whole) against a bound multifield.
        let whole = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![SequenceField::Multi],
            }],
            tests: Vec::new(),
        };
        let tests = [JoinTest {
            alpha_slot: SlotIndex::Ordered(0),
            beta_var: crate::binding::field(0),
            test_type: JoinTestType::Equal,
        }];
        let sum = JoinTestType::Compare(Comparison::new(ComparisonOp::NotEqual, 0, 1));
        let (a, b) = (|| text(b'a', 1600), || text(b'b', 1600));
        let fact = row(vec![a(), a()]);
        // Sizing the fact and viewing its only split.
        let fixed = 2 * 1601 + 4;
        for (bound, comparison, matched) in [
            // 1,600 bytes are 25 blocks, plus one for the value.
            (vec![a(), a()], 52, true),
            (vec![a(), b()], 52, false),
            // Nothing after the first difference is read.
            (vec![b(), a()], 26, false),
            (vec![text(b'a', 1599), a()], 1, false),
            (vec![Value::Void, a()], 1, false),
            (vec![list(vec![a()]), a()], 1, false),
            // Nor anything of a list of another length.
            (vec![a()], 0, false),
        ] {
            let parent = holding(list(bound));
            for (test_type, comparison, matched) in [
                (JoinTestType::Equal, comparison, matched),
                (JoinTestType::NotEqual, comparison, !matched),
                (sum, 0, false),
            ] {
                let tests = [JoinTest {
                    test_type,
                    ..tests[0].clone()
                }];
                let run =
                    |work: &mut Work| any_sequence_match(&fact, &parent, &tests, &whole, work);
                let mut work = Work(fixed + comparison);
                assert_eq!(run(&mut work), Ok(matched));
                assert_eq!(work.0, 0);
                // A rejected comparison reports the limit too, never "no match".
                assert_eq!(
                    run(&mut Work(fixed + comparison - 1)).unwrap_err(),
                    SnapshotValidationError::LimitExceeded("validation work")
                );
            }
        }
        // Nested values are compared one by one.
        let mut cost = 0;
        let nested = |last: Value| [list(vec![a(), last]), a()];
        assert!(!compare_values(&nested(a()), &nested(b()), &mut cost));
        assert_eq!(cost, 53);
        assert!(compare_values(&nested(a()), &nested(a()), &mut cost));
        assert_eq!(cost, 53 + 79);

        // (row $? ?value $? $?): a rejected value prunes the later captures.
        let member = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![
                    SequenceField::Multi,
                    SequenceField::Single,
                    SequenceField::Multi,
                    SequenceField::Multi,
                ],
            }],
            tests: Vec::new(),
        };
        let tests = [JoinTest {
            alpha_slot: SlotIndex::Ordered(1),
            ..tests[0].clone()
        }];
        let parent = holding(Value::Integer(-1));
        let fact = row((0..200).map(Value::Integer).collect());
        assert_eq!(
            any_sequence_match(&fact, &parent, &tests, &member, &mut Work(3000)),
            Ok(false)
        );
    }

    #[test]
    fn rejected_template_cartesian_candidates_consume_snapshot_work() {
        use crate::sequence::{SequenceField, SequenceSegment, SequenceSource};
        let mut ids: slotmap::SlotMap<crate::fact::TemplateId, ()> = slotmap::SlotMap::with_key();
        let values = Value::Multifield(Box::new(vec![Value::Integer(1); 4].into_iter().collect()));
        let fact = Fact::Template(crate::fact::TemplateFact {
            template_id: ids.insert(()),
            slots: vec![values.clone(), values].into_boxed_slice(),
        });
        let plan = SequencePattern {
            segments: (0..2)
                .map(|index| SequenceSegment {
                    source: SequenceSource::TemplateSlot(index),
                    fields: vec![SequenceField::Multi; 3],
                })
                .collect(),
            // The last capture is placed last, so no split is pruned early.
            tests: vec![crate::alpha::ConstantTest {
                slot: crate::alpha::SlotIndex::Ordered(5),
                test_type: ConstantTestType::Equal(crate::value::AtomKey::Integer(99)),
            }],
        };
        // 15 x 15 splits, all rejected by the constant test.
        assert_eq!(
            any_sequence_match(&fact, &(), &[], &plan, &mut Work(100)).unwrap_err(),
            SnapshotValidationError::LimitExceeded("validation work")
        );
        assert!(!any_sequence_match(&fact, &(), &[], &plan, &mut Work(100_000)).unwrap());
    }
}

#[cfg(kani)]
mod kani_proofs;
