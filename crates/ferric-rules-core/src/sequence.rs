//! Sequence matching with independent zero-or-more captures in ordered facts and template slots.

use std::cell::OnceCell;
use std::ops::ControlFlow;

use smallvec::SmallVec;

use crate::alpha::{
    evaluate_field_test, get_slot_value, AlphaEntryType, ConstantTest, ConstantTestType,
    IndexedField, SlotIndex,
};
use crate::fact::Fact;
#[cfg(test)]
use crate::fact::{OrderedFact, TemplateFact};
use crate::fact_values::ValuePlace;
use crate::pattern_network::Choice;
use crate::split_attempts::{SplitAttempts, UNLIMITED};
use crate::value::Value;

/// Number of physical fields consumed by one logical pattern field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SequenceField {
    Single,
    Multi,
}

/// Physical sequence supplied to a segment, before positional matching.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SequenceSource {
    /// All fields of an ordered fact.
    Ordered,
    /// The stored multifield of a template multislot.
    TemplateSlot(usize),
    /// A single-field template slot. It projects exactly one logical field
    /// holding the physical slot value, so its selector stays indexable.
    TemplateScalar(usize),
}

impl SequenceSource {
    /// The slot that supplies the sequence. An ordered fact is slot 0.
    pub(crate) fn slot(self) -> usize {
        match self {
            Self::Ordered => 0,
            Self::TemplateSlot(index) | Self::TemplateScalar(index) => index,
        }
    }
}

/// One independently matched sequence, kept in written constraint order.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SequenceSegment {
    pub source: SequenceSource,
    pub fields: Vec<SequenceField>,
}

/// A sequence projection and the constant constraints on its flattened logical fields.
///
/// [`SlotIndex::Ordered`] selects a logical field. In a template pattern,
/// [`SlotIndex::Template`] still selects a slot of the fact itself. A slot whose
/// value does not depend on the split needs no segment, so how the fields are
/// numbered depends only on the multislots that are matched field by field.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SequencePattern {
    pub segments: Vec<SequenceSegment>,
    pub tests: Vec<ConstantTest>,
}

/// One positional match. Lengths identify captures even when none are named.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct SequenceMatch {
    pub fact: Fact,
    pub lengths: SmallVec<[usize; 2]>,
}

impl SequencePattern {
    /// Number of scalar values or multifield captures in the projected fact.
    #[must_use]
    pub fn logical_width(&self) -> usize {
        self.segments
            .iter()
            .map(|segment| segment.fields.len())
            .sum()
    }

    /// Whether this plan projects the fields of an ordered fact.
    #[must_use]
    pub fn is_ordered(&self) -> bool {
        matches!(
            self.segments.as_slice(),
            [SequenceSegment {
                source: SequenceSource::Ordered,
                ..
            }]
        )
    }

    /// Whether one fact can be split in several ways.
    pub(crate) fn has_choices(&self) -> bool {
        self.segments.iter().any(|segment| {
            let captures = segment.fields.iter();
            captures.filter(|it| **it == SequenceField::Multi).count() > 1
        })
    }

    /// The captures in the order of their lengths, each with whether it is the
    /// last one of its segment and so has no choice. An ordered fact is slot 0.
    pub(crate) fn captures(&self) -> impl Iterator<Item = (Choice, bool)> + '_ {
        self.segments.iter().flat_map(|segment| {
            let slot = segment.source.slot();
            let captures = segment.fields.iter().enumerate();
            captures
                .filter(|(_, field)| **field == SequenceField::Multi)
                .map(move |(index, _)| {
                    let field = index + 1;
                    let last = is_last_capture(&segment.fields, index);
                    (Choice { slot, field }, last)
                })
        })
    }

    /// Cache the projection width once when checking a collection of selectors.
    pub fn logical_slot_validator(&self) -> impl Fn(SlotIndex) -> bool {
        let ordered = self.is_ordered();
        let width = self.logical_width();
        move |slot| match slot {
            SlotIndex::Ordered(index) => index < width,
            SlotIndex::Template(_) => !ordered,
        }
    }

    /// Check one selector against the kind and width of the logical projection.
    /// Use `logical_slot_validator` to amortize width lookup across many selectors.
    #[must_use]
    pub fn valid_logical_slot(&self, slot: SlotIndex) -> bool {
        self.logical_slot_validator()(slot)
    }

    /// The physical fact selector for a field whose position never depends on a
    /// split: an ordered single field before the first capture, or a template slot.
    /// Such selectors can key alpha/beta indexes.
    #[must_use]
    pub fn physical_selector(&self, slot: SlotIndex) -> Option<SlotIndex> {
        match (self.segments.as_slice(), slot) {
            (
                [SequenceSegment {
                    source: SequenceSource::Ordered,
                    fields,
                }],
                SlotIndex::Ordered(index),
            ) => (index < fields.len()
                && fields[..=index]
                    .iter()
                    .all(|field| *field == SequenceField::Single))
            .then_some(slot),
            (_, SlotIndex::Template(_)) => (!self.is_ordered()).then_some(slot),
            (segments, SlotIndex::Ordered(mut index)) => {
                for segment in segments {
                    if index < segment.fields.len() {
                        return match segment.source {
                            SequenceSource::TemplateScalar(physical) => {
                                Some(SlotIndex::Template(physical))
                            }
                            _ => None,
                        };
                    }
                    index -= segment.fields.len();
                }
                None
            }
        }
    }

    /// What an index files facts under so that those with a value in a logical field
    /// can be found, along with others: the field itself, the only capture of its
    /// segment, which is as fixed, or all that the field can be in some split.
    pub(crate) fn indexed_field(&self, slot: SlotIndex) -> Option<IndexedField> {
        if let Some(physical) = self.physical_selector(slot) {
            return Some(physical.into());
        }
        let SlotIndex::Ordered(mut index) = slot else {
            return None;
        };
        for segment in &self.segments {
            if index < segment.fields.len() {
                let is_single = |field: &&SequenceField| **field == SequenceField::Single;
                let singles = segment.fields.iter().filter(is_single).count();
                if segment.fields[index] == SequenceField::Multi
                    && singles + 1 == segment.fields.len()
                {
                    return Some(IndexedField::Between {
                        source: segment.source,
                        before: index,
                        after: singles - index,
                    });
                }
                return Some(match segment.source {
                    SequenceSource::Ordered => {
                        IndexedField::From(segment.fields[..index].iter().filter(is_single).count())
                    }
                    source => IndexedField::Within(source.slot()),
                });
            }
            index -= segment.fields.len();
        }
        None
    }

    /// Rewrite a constant test to physical selectors when every field it reads
    /// has a fixed physical position, so it can filter facts in the alpha
    /// network before any split is enumerated.
    #[must_use]
    pub fn physical_test(&self, test: &ConstantTest) -> Option<ConstantTest> {
        let mut mapped = test.clone();
        mapped.slot = self.physical_selector(test.slot)?;
        match &mut mapped.test_type {
            ConstantTestType::EqualSlot(other)
            | ConstantTestType::NotEqualSlot(other)
            | ConstantTestType::CompareSlot(_, other) => {
                *other = self.physical_selector(*other)?;
            }
            ConstantTestType::Any(branches) => {
                for branch in branches {
                    for test in branch {
                        *test = self.physical_test(test)?;
                    }
                }
            }
            ConstantTestType::OrderedFieldCount { .. } | ConstantTestType::Sequence(_) => {
                return None
            }
            _ => {}
        }
        Some(mapped)
    }

    /// Check the sources and logical selectors before installing or restoring a pattern.
    pub fn validate(&self) -> Result<(), String> {
        if self.segments.is_empty() {
            return Err("sequence pattern has no source segments".to_string());
        }
        if !self.is_ordered() {
            let mut sources = rustc_hash::FxHashSet::default();
            for segment in &self.segments {
                let index = match segment.source {
                    SequenceSource::TemplateSlot(index) => index,
                    SequenceSource::TemplateScalar(index)
                        if segment.fields.as_slice() == [SequenceField::Single] =>
                    {
                        index
                    }
                    SequenceSource::TemplateScalar(_) => {
                        return Err(
                            "scalar template sequence source must project one single field"
                                .to_string(),
                        );
                    }
                    SequenceSource::Ordered => {
                        return Err("ordered sequence source must be the only segment".to_string());
                    }
                };
                if !sources.insert(index) {
                    return Err("sequence pattern repeats a template slot source".to_string());
                }
            }
        }
        if crate::alpha::constant_test_count(&self.tests) > crate::compiler::MAX_ALPHA_TESTS {
            return Err("sequence pattern exceeds 64 tests".to_string());
        }
        let valid_slot = self.logical_slot_validator();
        let mut pending: Vec<_> = self.tests.iter().collect();
        while let Some(test) = pending.pop() {
            if !valid_slot(test.slot) {
                return Err("sequence test has an invalid logical field".to_string());
            }
            match &test.test_type {
                ConstantTestType::Any(branches) => pending.extend(branches.iter().flatten()),
                ConstantTestType::OrderedFieldCount { .. } | ConstantTestType::Sequence(_) => {
                    return Err("sequence test contains a whole-fact constraint".to_string());
                }
                ConstantTestType::EqualSlot(slot)
                | ConstantTestType::NotEqualSlot(slot)
                | ConstantTestType::CompareSlot(_, slot)
                    if !valid_slot(*slot) =>
                {
                    return Err("sequence test references an invalid logical field".to_string());
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Require an alpha source of the same fact kind as the projection.
    pub fn validate_entry(&self, entry: &AlphaEntryType) -> Result<(), String> {
        self.validate()?;
        if self.is_ordered() != matches!(entry, AlphaEntryType::OrderedRelation(_)) {
            return Err("sequence plan and alpha source have different fact kinds".to_string());
        }
        Ok(())
    }

    /// Search the splits of `fact` depth first and report each one that passes
    /// every test of the plan.
    ///
    /// Captures are placed in written order, the earlier segments outermost,
    /// and each capture tries its longest length first, so splits arrive in
    /// the order CLIPS inserts them. A test runs as soon as every field it
    /// reads is placed, so a failing constant prunes every split sharing that
    /// prefix. `visit` sees [`SplitEvent::Step`] before each length a capture
    /// tries, which lets callers bound the work (a segment's last capture takes
    /// the remaining fields without a step), and [`SplitEvent::Match`] for each
    /// accepted split. Returning `Break` stops the search.
    pub(crate) fn search<'a, B>(
        &'a self,
        fact: &'a Fact,
        visit: &mut impl FnMut(SplitEvent<'_, 'a>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        self.search_with_prefix(fact, &mut |_, _, _| true, visit)
    }

    /// Search with an additional predicate over each newly placed prefix.
    ///
    /// The filter runs after the plan's ready constant tests, immediately before
    /// another capture choice or a complete match. `checked` is the number of
    /// leading fields checked in the parent prefix; fields through
    /// `split.placed_fields()` are now available. A complete split must also
    /// check selectors beyond its width, preserving invalid-selector rejection.
    pub(crate) fn search_with_prefix<'a, B>(
        &'a self,
        fact: &'a Fact,
        prefix: &mut impl FnMut(&SplitView<'a>, usize, bool) -> bool,
        visit: &mut impl FnMut(SplitEvent<'_, 'a>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        self.search_after(fact, None, prefix, visit)
    }

    /// Search only the splits behind `after`, the capture lengths of one that
    /// an earlier search with the same `prefix` accepted. Finding the place
    /// again takes `O(width)`, so a caller can stop a search, change what it
    /// must not borrow meanwhile, and go on.
    pub(crate) fn search_after<'a, B>(
        &'a self,
        fact: &'a Fact,
        after: Option<&[usize]>,
        prefix: &mut impl FnMut(&SplitView<'a>, usize, bool) -> bool,
        visit: &mut impl FnMut(SplitEvent<'_, 'a>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let mut sources = SmallVec::<[(&'a [Value], usize); 2]>::new();
        for segment in &self.segments {
            let Some(values) = segment_values(segment.source, fact) else {
                return ControlFlow::Continue(());
            };
            let Some(extra) = segment_extra(&segment.fields, values) else {
                return ControlFlow::Continue(());
            };
            sources.push((values, extra));
        }
        let Some(&(_, extra)) = sources.first() else {
            return ControlFlow::Continue(());
        };
        let width = self.logical_width();
        let mut search = SplitSearch {
            plan: self,
            prefix,
            needs: self.tests.iter().map(test_extent).collect(),
            sources,
            split: SplitView {
                fact,
                fields: SmallVec::with_capacity(width),
                lengths: SmallVec::new(),
            },
            choices: SmallVec::new(),
        };
        let mut next = None;
        if let Some(lengths) = after {
            search.choose(lengths);
        } else {
            next = Some(Position {
                segment: 0,
                field: 0,
                offset: 0,
                extra,
                checked: 0,
            });
        }
        loop {
            if let Some(position) = next {
                search.place_up_to_choice(position, visit)?;
            }
            next = search.next_choice(visit)?;
            if next.is_none() {
                return ControlFlow::Continue(());
            }
        }
    }

    /// Rebuild the view of one recorded split in `O(width)`.
    /// Returns `None` when `lengths` is not a valid split of `fact`.
    #[must_use]
    pub(crate) fn project<'a>(
        &'a self,
        fact: &'a Fact,
        lengths: &[usize],
    ) -> Option<SplitView<'a>> {
        let mut split = SplitView {
            fact,
            fields: SmallVec::with_capacity(self.logical_width()),
            lengths: SmallVec::from_slice(lengths),
        };
        let mut lengths = lengths.iter();
        for segment in &self.segments {
            let values = segment_values(segment.source, fact)?;
            let mut offset = 0_usize;
            for field in &segment.fields {
                let length = match field {
                    SequenceField::Single => 1,
                    SequenceField::Multi => *lengths.next()?,
                };
                let end = offset.checked_add(length)?;
                let values = values.get(offset..end)?;
                split.fields.push((
                    match field {
                        SequenceField::Single => FieldRef::Single(&values[0]),
                        SequenceField::Multi => FieldRef::Multi(values),
                    },
                    OnceCell::new(),
                ));
                offset = end;
            }
            if offset != values.len() {
                return None;
            }
        }
        (lengths.next().is_none() && !self.segments.is_empty()).then_some(split)
    }

    /// Where each logical field of a recorded split stands in its fact.
    pub(crate) fn places(&self, lengths: &[usize]) -> SmallVec<[ValuePlace; 8]> {
        let mut places = SmallVec::with_capacity(self.logical_width());
        let mut lengths = lengths.iter().copied();
        for segment in &self.segments {
            let slot = segment.source.slot();
            let mut first = 0;
            for field in &segment.fields {
                let count = match field {
                    SequenceField::Single => 1,
                    SequenceField::Multi => lengths.next().unwrap_or_default(),
                };
                places.push(match (segment.source, field) {
                    (_, SequenceField::Multi) => ValuePlace::Fields { slot, first, count },
                    (SequenceSource::Ordered, _) => ValuePlace::Slot(SlotIndex::Ordered(first)),
                    (SequenceSource::TemplateScalar(_), _) => {
                        ValuePlace::Slot(SlotIndex::Template(slot))
                    }
                    (SequenceSource::TemplateSlot(_), _) => {
                        ValuePlace::Field { slot, index: first }
                    }
                });
                // The lengths of a snapshot can be anything.
                first = first.saturating_add(count);
            }
        }
        places
    }

    /// Which logical field is the first of a slot, and how many the slot has. An
    /// ordered fact is slot 0.
    pub(crate) fn slot_fields(&self, slot: usize) -> Option<(usize, usize)> {
        let mut before = 0;
        for segment in &self.segments {
            if segment.source.slot() == slot {
                return Some((before, segment.fields.len()));
            }
            before += segment.fields.len();
        }
        None
    }

    /// View the first `placed` logical fields of a split. `length` gives that of
    /// the capture at a field (from 1) of a slot, or `None` if the capture takes
    /// what the single fields of the slot leave.
    pub(crate) fn project_fields<'a>(
        &'a self,
        fact: &'a Fact,
        placed: usize,
        length: impl Fn(usize, usize) -> Option<usize>,
    ) -> Option<SplitView<'a>> {
        let mut split = SplitView {
            fact,
            fields: SmallVec::with_capacity(placed),
            lengths: SmallVec::new(),
        };
        for segment in &self.segments {
            let values = segment_values(segment.source, fact)?;
            let mut offset = 0_usize;
            for (index, field) in segment.fields.iter().enumerate() {
                if split.fields.len() == placed {
                    return Some(split);
                }
                let field = match field {
                    SequenceField::Single => FieldRef::Single(values.get(offset)?),
                    SequenceField::Multi => {
                        let singles = segment.fields[index + 1..].len();
                        let taken = match length(segment.source.slot(), index + 1) {
                            Some(taken) => taken,
                            None => values.len().checked_sub(offset + singles)?,
                        };
                        split.lengths.push(taken);
                        FieldRef::Multi(values.get(offset..offset + taken)?)
                    }
                };
                offset += match field {
                    FieldRef::Single(_) => 1,
                    FieldRef::Multi(values) => values.len(),
                };
                split.fields.push((field, OnceCell::new()));
            }
        }
        Some(split)
    }

    /// Whether some split of `fact` passes every test of the plan.
    #[must_use]
    pub fn admits(&self, fact: &Fact) -> bool {
        self.admits_within(fact, &UNLIMITED)
    }

    /// Like [`Self::admits`], but also `false` if the search would exceed the
    /// limit on `attempts`.
    pub(crate) fn admits_within(&self, fact: &Fact, attempts: &SplitAttempts) -> bool {
        if attempts.exceeded() {
            return false;
        }
        let search = self.search(fact, &mut |event| match event {
            SplitEvent::Match(_) => ControlFlow::Break(true),
            SplitEvent::Step if attempts.admits(1) => ControlFlow::Continue(()),
            SplitEvent::Step => ControlFlow::Break(false),
        });
        matches!(search, ControlFlow::Break(true))
    }

    /// Evaluate constant constraints against a complete split.
    #[must_use]
    pub(crate) fn accepts(&self, split: &SplitView<'_>) -> bool {
        self.tests
            .iter()
            .all(|test| evaluate_field_test(test, |slot| split.get(slot)))
    }

    /// Every matching split, including empty and anonymous captures.
    #[cfg(test)]
    pub(crate) fn matches(&self, fact: &Fact) -> impl Iterator<Item = SequenceMatch> {
        let mut matches = Vec::new();
        let _ = self.search(fact, &mut |event| {
            if let SplitEvent::Match(split) = event {
                matches.push(split.to_match());
            }
            ControlFlow::<()>::Continue(())
        });
        matches.into_iter()
    }
}

/// What a split search reports to its visitor.
pub(crate) enum SplitEvent<'s, 'a> {
    /// A capture with a choice of lengths is about to try one.
    Step,
    /// A complete split that passes every test of the plan.
    Match(&'s SplitView<'a>),
}

/// The number of leading logical fields that must be placed to read a selector. A
/// slot of the fact itself is there from the start, which counts like the first field.
pub(crate) fn slot_extent(slot: SlotIndex) -> usize {
    match slot {
        SlotIndex::Ordered(index) => index.saturating_add(1),
        SlotIndex::Template(_) => 1,
    }
}

/// The number of leading logical fields a test reads.
fn test_extent(test: &ConstantTest) -> usize {
    let other = match &test.test_type {
        ConstantTestType::EqualSlot(slot)
        | ConstantTestType::NotEqualSlot(slot)
        | ConstantTestType::CompareSlot(_, slot) => slot_extent(*slot),
        ConstantTestType::Any(branches) => branches
            .iter()
            .flatten()
            .map(test_extent)
            .max()
            .unwrap_or(0),
        _ => 0,
    };
    slot_extent(test.slot).max(other)
}

/// The values a segment's captures share, or `None` when its single fields
/// cannot fit (or, without captures, do not fill) the source.
fn segment_extra(fields: &[SequenceField], values: &[Value]) -> Option<usize> {
    let singles = fields
        .iter()
        .filter(|field| **field == SequenceField::Single)
        .count();
    let extra = values.len().checked_sub(singles)?;
    (extra == 0 || singles < fields.len()).then_some(extra)
}

/// Whether no capture follows the one at `field`, which then takes whatever
/// the others of its segment leave.
fn is_last_capture(fields: &[SequenceField], field: usize) -> bool {
    fields[field + 1..]
        .iter()
        .all(|field| *field == SequenceField::Single)
}

/// Where the search places the next field.
#[derive(Clone, Copy)]
struct Position {
    segment: usize,
    /// The field's position in its segment.
    field: usize,
    /// Where in the segment's values it starts.
    offset: usize,
    /// The values left for the segment's captures from there on.
    extra: usize,
    /// Tests that read only this many leading logical fields have passed.
    checked: usize,
}

/// A capture that has a choice of lengths, and what is left of it.
#[derive(Clone, Copy)]
struct CaptureChoice {
    segment: usize,
    /// The capture's position among the fields of its segment.
    field: usize,
    /// Where in the segment's values it starts.
    offset: usize,
    /// The values left for it and for the later captures of its segment.
    extra: usize,
    /// The shorter lengths it has yet to try: all below this one.
    untried: usize,
    /// The logical fields before it, whose tests have passed.
    placed: usize,
    /// The captures before it.
    captures: usize,
}

/// A depth-first search over capture lengths. A pattern can have thousands of
/// captures, so their choices are kept in a list and not on the native stack.
struct SplitSearch<'p, 'a, F> {
    plan: &'p SequencePattern,
    prefix: F,
    /// Each segment's values and the length its captures share.
    sources: SmallVec<[(&'a [Value], usize); 2]>,
    /// Per test, how many leading logical fields must be placed to run it.
    needs: SmallVec<[usize; 8]>,
    split: SplitView<'a>,
    /// The choices made so far, the innermost last.
    choices: SmallVec<[CaptureChoice; 4]>,
}

impl<'a, F> SplitSearch<'_, 'a, F>
where
    F: FnMut(&SplitView<'a>, usize, bool) -> bool,
{
    /// Run the tests that became ready since `checked` fields were placed.
    /// A complete split runs every remaining test, so a selector past the
    /// projection still runs, and fails, there.
    fn ready_tests_pass(&mut self, checked: usize, complete: bool) -> bool {
        let placed = self.split.fields.len();
        let constants_pass = self
            .plan
            .tests
            .iter()
            .zip(&self.needs)
            .all(|(test, &need)| {
                need <= checked
                    || (need > placed && !complete)
                    || evaluate_field_test(test, |slot| self.split.get(slot))
            });
        constants_pass && (self.prefix)(&self.split, checked, complete)
    }

    /// Give the innermost choice its next length and return the position behind
    /// that capture, or `None` if no choice has a length left.
    fn next_choice<B>(
        &mut self,
        visit: &mut impl FnMut(SplitEvent<'_, 'a>) -> ControlFlow<B>,
    ) -> ControlFlow<B, Option<Position>> {
        while let Some(choice) = self.choices.last_mut() {
            let Some(length) = choice.untried.checked_sub(1) else {
                self.choices.pop();
                continue;
            };
            choice.untried = length;
            let choice = *choice;
            self.split.fields.truncate(choice.placed);
            self.split.lengths.truncate(choice.captures);
            visit(SplitEvent::Step)?;
            self.place_capture(choice.segment, choice.offset, length);
            return ControlFlow::Continue(Some(Position {
                segment: choice.segment,
                field: choice.field + 1,
                offset: choice.offset + length,
                extra: choice.extra - length,
                checked: choice.placed,
            }));
        }
        ControlFlow::Continue(None)
    }

    /// Place the fields from a position on. This ends at a capture with a choice
    /// of lengths, which it adds to `choices`, at a test that fails, or with a
    /// complete split.
    fn place_up_to_choice<B>(
        &mut self,
        position: Position,
        visit: &mut impl FnMut(SplitEvent<'_, 'a>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let Position {
            mut segment,
            mut field,
            mut offset,
            mut extra,
            mut checked,
        } = position;
        let plan = self.plan;
        loop {
            let fields = &plan.segments[segment].fields;
            if field == fields.len() {
                segment += 1;
                if segment < plan.segments.len() {
                    (field, offset, extra) = (0, 0, self.sources[segment].1);
                    continue;
                }
                if self.ready_tests_pass(checked, true) {
                    visit(SplitEvent::Match(&self.split))?;
                }
                return ControlFlow::Continue(());
            }
            if fields[field] == SequenceField::Single {
                self.place_single(segment, offset);
                (field, offset) = (field + 1, offset + 1);
                continue;
            }
            if !self.ready_tests_pass(checked, false) {
                return ControlFlow::Continue(());
            }
            checked = self.split.fields.len();
            if !is_last_capture(fields, field) {
                self.choices.push(CaptureChoice {
                    segment,
                    field,
                    offset,
                    extra,
                    untried: extra + 1,
                    placed: checked,
                    captures: self.split.lengths.len(),
                });
                return ControlFlow::Continue(());
            }
            // The segment's last capture takes whatever the others leave.
            self.place_capture(segment, offset, extra);
            (field, offset, extra) = (field + 1, offset + extra, 0);
        }
    }

    fn place_single(&mut self, segment: usize, offset: usize) {
        let value = &self.sources[segment].0[offset];
        let field = (FieldRef::Single(value), OnceCell::new());
        self.split.fields.push(field);
    }

    fn place_capture(&mut self, segment: usize, offset: usize, length: usize) {
        let values = &self.sources[segment].0[offset..offset + length];
        let field = (FieldRef::Multi(values), OnceCell::new());
        self.split.fields.push(field);
        self.split.lengths.push(length);
    }

    /// Make the choices that lead to a split which the search accepts, so that
    /// those behind it remain. `lengths` holds the split's capture lengths.
    fn choose(&mut self, lengths: &[usize]) {
        let mut lengths = lengths.iter();
        for (segment, plan) in self.plan.segments.iter().enumerate() {
            let mut offset = 0;
            let mut extra = self.sources[segment].1;
            for (field, kind) in plan.fields.iter().enumerate() {
                if *kind == SequenceField::Single {
                    self.place_single(segment, offset);
                    offset += 1;
                    continue;
                }
                let length = *lengths.next().expect("a split has every capture length");
                if !is_last_capture(&plan.fields, field) {
                    self.choices.push(CaptureChoice {
                        segment,
                        field,
                        offset,
                        extra,
                        untried: length,
                        placed: self.split.fields.len(),
                        captures: self.split.lengths.len(),
                    });
                }
                self.place_capture(segment, offset, length);
                (offset, extra) = (offset + length, extra - length);
            }
        }
    }
}

/// One logical field of a split, borrowed from the physical fact.
#[derive(Clone, Copy, Debug)]
enum FieldRef<'a> {
    Single(&'a Value),
    Multi(&'a [Value]),
}

/// A split that borrows the physical fact. Tests and bindings read logical
/// fields through [`SplitView::get`]; a capture is copied into a multifield
/// value only when something reads it.
#[derive(Debug)]
pub(crate) struct SplitView<'a> {
    fact: &'a Fact,
    fields: SmallVec<[(FieldRef<'a>, OnceCell<Value>); 8]>,
    /// Capture lengths, which identify this split among those of the fact.
    pub lengths: SmallVec<[usize; 2]>,
}

impl<'a> SplitView<'a> {
    /// Number of leading logical fields available to a prefix predicate.
    pub(crate) fn placed_fields(&self) -> usize {
        self.fields.len()
    }

    /// The value of a logical field, as the projected fact would hold it, or of a
    /// template slot.
    #[must_use]
    pub fn get(&self, slot: SlotIndex) -> Option<&Value> {
        let SlotIndex::Ordered(index) = slot else {
            return get_slot_value(self.fact, slot);
        };
        let (field, copy) = self.fields.get(index)?;
        Some(match *field {
            FieldRef::Single(value) => value,
            FieldRef::Multi(values) => copy.get_or_init(|| capture(values)),
        })
    }

    /// The borrowed values of a capture field, without copying them.
    /// Returns `None` for a single field or a missing field.
    pub(crate) fn capture(&self, slot: SlotIndex) -> Option<&'a [Value]> {
        let SlotIndex::Ordered(index) = slot else {
            return None;
        };
        match self.fields.get(index)?.0 {
            FieldRef::Single(_) => None,
            FieldRef::Multi(values) => Some(values),
        }
    }

    /// Whether `get` has copied any capture of this split.
    #[must_use]
    pub fn copied_capture(&self) -> bool {
        self.fields.iter().any(|(_, copy)| copy.get().is_some())
    }

    /// Materialize the projected fact.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn to_match(&self) -> SequenceMatch {
        let fields = self.fields.iter().map(|(field, copy)| match field {
            FieldRef::Single(value) => (*value).clone(),
            FieldRef::Multi(values) => copy.get().cloned().unwrap_or_else(|| capture(values)),
        });
        let fact = match self.fact {
            Fact::Ordered(original) => Fact::Ordered(OrderedFact {
                relation: original.relation,
                fields: fields.collect(),
            }),
            Fact::Template(original) => Fact::Template(TemplateFact {
                template_id: original.template_id,
                slots: fields.collect(),
            }),
        };
        SequenceMatch {
            fact,
            lengths: self.lengths.clone(),
        }
    }
}

fn capture(values: &[Value]) -> Value {
    Value::Multifield(Box::new(values.iter().cloned().collect()))
}

fn segment_values(source: SequenceSource, fact: &Fact) -> Option<&[Value]> {
    match (source, fact) {
        (SequenceSource::Ordered, Fact::Ordered(fact)) => Some(fact.fields.as_slice()),
        (SequenceSource::TemplateSlot(index), Fact::Template(fact)) => {
            Some(match fact.slots.get(index)? {
                Value::Multifield(values) => values.as_slice(),
                value => std::slice::from_ref(value),
            })
        }
        (SequenceSource::TemplateScalar(index), Fact::Template(fact)) => {
            fact.slots.get(index).map(std::slice::from_ref)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AtomKey, Comparison, ComparisonOp, StringEncoding, SymbolTable};
    use std::collections::HashSet;

    fn fact(width: usize) -> Fact {
        let mut symbols = SymbolTable::new();
        Fact::Ordered(OrderedFact {
            relation: symbols.intern_symbol("row", StringEncoding::Ascii).unwrap(),
            fields: (0..width)
                .map(|value| Value::Integer(i64::try_from(value).unwrap()))
                .collect(),
        })
    }

    #[test]
    fn sequence_splits_enumerate_every_composition_once() {
        for width in 0..=5 {
            for captures in 1..=5 {
                let pattern = SequencePattern {
                    segments: vec![SequenceSegment {
                        source: SequenceSource::Ordered,
                        fields: vec![SequenceField::Multi; captures],
                    }],
                    tests: vec![],
                };
                let source = fact(width);
                let matches: Vec<_> = pattern.matches(&source).collect();
                // Stars and bars: C(width + captures - 1, captures - 1).
                let expected = (1..captures).fold(1, |count, k| count * (width + k) / k);
                assert_eq!(
                    matches.len(),
                    expected,
                    "width={width}, captures={captures}"
                );
                let unique: HashSet<_> = matches
                    .iter()
                    .map(|matched| matched.lengths.clone())
                    .collect();
                assert_eq!(unique.len(), expected);
                for matched in &matches {
                    assert_eq!(matched.lengths.iter().sum::<usize>(), width);
                    let Fact::Ordered(projected) = &matched.fact else {
                        panic!("ordered projection");
                    };
                    let flattened: Vec<_> = projected
                        .fields
                        .iter()
                        .flat_map(|value| {
                            let Value::Multifield(values) = value else {
                                panic!("multifield capture");
                            };
                            values.iter().cloned()
                        })
                        .collect();
                    let Fact::Ordered(original) = &source else {
                        unreachable!()
                    };
                    assert!(flattened
                        .iter()
                        .zip(&original.fields)
                        .all(|(a, b)| a.structural_eq(b)));
                }
                assert!(matches
                    .windows(2)
                    .all(|pair| pair[0].lengths > pair[1].lengths));
            }
        }
    }

    /// What a search does: ask the prefix filter, try a length, report a split.
    #[derive(Clone, Debug, PartialEq)]
    enum Event {
        Prefix(Vec<usize>, usize, bool),
        Step,
        Match(Vec<usize>),
    }

    /// The search as a recursion over the captures of `shape`, which holds the
    /// captures of each segment and its number of values. The Verus proof of the
    /// search follows the same definition
    /// (`verification/verus/core_sequence_split_search.rs`).
    fn recursive_search(
        shape: &[(Vec<SequenceField>, usize)],
        (segment, field, extra): (usize, usize, usize),
        (mut placed, checked): (usize, usize),
        lengths: &mut Vec<usize>,
        accepts: &dyn Fn(&[usize]) -> bool,
        events: &mut Vec<Event>,
    ) {
        let Some((fields, _)) = shape.get(segment) else {
            events.push(Event::Prefix(lengths.clone(), checked, true));
            if accepts(lengths) {
                events.push(Event::Match(lengths.clone()));
            }
            return;
        };
        let rest = &fields[field..];
        let singles = rest.iter().position(|field| *field == SequenceField::Multi);
        placed += singles.unwrap_or(rest.len());
        let Some(singles) = singles else {
            let extra = shape.get(segment + 1).map_or(0, |(fields, width)| {
                width
                    - fields
                        .iter()
                        .filter(|it| **it == SequenceField::Single)
                        .count()
            });
            let next = (segment + 1, 0, extra);
            return recursive_search(shape, next, (placed, checked), lengths, accepts, events);
        };
        events.push(Event::Prefix(lengths.clone(), checked, false));
        if !accepts(lengths) {
            return;
        }
        let last = !rest[singles + 1..].contains(&SequenceField::Multi);
        for length in (if last { extra } else { 0 }..=extra).rev() {
            if !last {
                events.push(Event::Step);
            }
            lengths.push(length);
            let next = (segment, field + singles + 1, extra - length);
            recursive_search(shape, next, (placed + 1, placed), lengths, accepts, events);
            lengths.pop();
        }
    }

    #[test]
    fn the_search_follows_its_recursive_definition() {
        let fields = |bits: usize, count: usize| -> Vec<SequenceField> {
            let kinds = [SequenceField::Single, SequenceField::Multi];
            (0..count).map(|index| kinds[bits >> index & 1]).collect()
        };
        let mut compared = 0;
        for (count, second) in [
            (0, 0),
            (1, 0),
            (2, 0),
            (3, 0),
            (4, 0),
            (2, 2),
            (3, 2),
            (2, 3),
        ] {
            for bits in 0..1 << (count + second) {
                for widths in [[0, 0], [1, 2], [2, 1], [4, 3]] {
                    let shape = [
                        (fields(bits, count), widths[0]),
                        (fields(bits >> count, second), widths[1]),
                    ];
                    let plan = SequencePattern {
                        segments: (0..shape.len())
                            .map(|slot| SequenceSegment {
                                source: SequenceSource::TemplateSlot(slot),
                                fields: shape[slot].0.clone(),
                            })
                            .collect(),
                        tests: vec![],
                    };
                    let values = |width: &usize| capture(&vec![Value::Integer(0); *width]);
                    let fact = Fact::Template(TemplateFact {
                        template_id: crate::fact::TemplateId::default(),
                        slots: widths.iter().map(values).collect(),
                    });
                    // Without a filter, and with one that rejects some prefixes.
                    for modulus in [1, 3] {
                        let accepts = |lengths: &[usize]| {
                            let sum: usize = lengths.iter().enumerate().map(|(i, n)| i + n).sum();
                            sum % modulus != 2
                        };
                        let mut expected = Vec::new();
                        let fits = |(fields, width): &(Vec<SequenceField>, usize)| {
                            segment_extra(fields, &vec![Value::Integer(0); *width])
                        };
                        let extras: Option<Vec<_>> = shape.iter().map(fits).collect();
                        if let Some(extras) = extras {
                            let start = (0, 0, extras[0]);
                            let lengths = &mut Vec::new();
                            recursive_search(
                                &shape,
                                start,
                                (0, 0),
                                lengths,
                                &accepts,
                                &mut expected,
                            );
                        }

                        let search = |after: Option<&[usize]>| {
                            let events = std::cell::RefCell::new(Vec::new());
                            let _ = plan.search_after(
                                &fact,
                                after,
                                &mut |split, checked, complete| {
                                    let lengths = split.lengths.to_vec();
                                    let accepted = accepts(&lengths);
                                    let event = Event::Prefix(lengths, checked, complete);
                                    events.borrow_mut().push(event);
                                    accepted
                                },
                                &mut |event| {
                                    events.borrow_mut().push(match event {
                                        SplitEvent::Step => Event::Step,
                                        SplitEvent::Match(split) => {
                                            Event::Match(split.lengths.to_vec())
                                        }
                                    });
                                    ControlFlow::<()>::Continue(())
                                },
                            );
                            events.into_inner()
                        };
                        assert_eq!(search(None), expected, "{shape:?}");
                        // Behind any match, the search does what is left.
                        for (index, event) in expected.iter().enumerate() {
                            if let Event::Match(lengths) = event {
                                let rest = &expected[index + 1..];
                                assert_eq!(search(Some(lengths)), rest, "{shape:?} {lengths:?}");
                                compared += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(compared > 500, "only {compared} splits to go on from");
    }

    #[test]
    fn sequence_fixed_fields_constrain_middle_and_empty_captures() {
        let pattern = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![
                    SequenceField::Single,
                    SequenceField::Multi,
                    SequenceField::Single,
                ],
            }],
            tests: vec![
                ConstantTest {
                    slot: SlotIndex::Ordered(0),
                    test_type: ConstantTestType::Equal(AtomKey::Integer(0)),
                },
                ConstantTest {
                    slot: SlotIndex::Ordered(2),
                    test_type: ConstantTestType::Equal(AtomKey::Integer(3)),
                },
            ],
        };
        let source = fact(4);
        let matched = pattern.matches(&source).next().unwrap();
        assert_eq!(matched.lengths.as_slice(), &[2]);
        assert_eq!(pattern.matches(&fact(3)).count(), 0);
        let empty = SequencePattern {
            tests: vec![],
            ..pattern
        };
        assert_eq!(
            empty.matches(&fact(2)).next().unwrap().lengths.as_slice(),
            &[0]
        );
        assert_eq!(empty.matches(&fact(1)).count(), 0);
    }

    #[test]
    fn sequence_validation_rejects_physical_and_out_of_bounds_tests() {
        let mut pattern = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![SequenceField::Multi],
            }],
            tests: vec![],
        };
        assert!(pattern.validate().is_ok());
        pattern.tests.push(ConstantTest {
            slot: SlotIndex::Ordered(1),
            test_type: ConstantTestType::Equal(AtomKey::Integer(0)),
        });
        assert!(pattern.validate().is_err());
        pattern.tests[0].slot = SlotIndex::Ordered(0);
        pattern.tests[0].test_type = ConstantTestType::EqualSlot(SlotIndex::Ordered(1));
        assert!(pattern.validate().is_err());
        pattern.tests[0].test_type = ConstantTestType::OrderedFieldCount { min: 0, max: None };
        assert!(pattern.validate().is_err());
    }

    #[test]
    fn sequence_disjunction_waits_for_every_referenced_field() {
        let pattern = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![
                    SequenceField::Single,
                    SequenceField::Multi,
                    SequenceField::Single,
                ],
            }],
            tests: vec![ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::Any(vec![
                    vec![ConstantTest {
                        slot: SlotIndex::Ordered(0),
                        test_type: ConstantTestType::CompareSlot(
                            Comparison::new(ComparisonOp::Equal, 0, -3),
                            SlotIndex::Ordered(2),
                        ),
                    }],
                    vec![ConstantTest {
                        slot: SlotIndex::Ordered(0),
                        test_type: ConstantTestType::Equal(AtomKey::Integer(99)),
                    }],
                ]),
            }],
        };
        assert!(pattern.validate().is_ok());
        assert_eq!(
            pattern.matches(&fact(4)).next().unwrap().lengths.as_slice(),
            &[2]
        );
        assert_eq!(pattern.matches(&fact(3)).count(), 0);
        assert!(pattern.physical_test(&pattern.tests[0]).is_none());
    }

    #[test]
    fn sequence_disjunction_remaps_every_nested_selector() {
        let pattern = SequencePattern {
            segments: vec![
                SequenceSegment {
                    source: SequenceSource::TemplateScalar(3),
                    fields: vec![SequenceField::Single],
                },
                SequenceSegment {
                    source: SequenceSource::TemplateScalar(1),
                    fields: vec![SequenceField::Single],
                },
            ],
            tests: vec![],
        };
        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Any(vec![vec![ConstantTest {
                slot: SlotIndex::Ordered(1),
                test_type: ConstantTestType::CompareSlot(
                    Comparison::new(ComparisonOp::Equal, 0, 2),
                    SlotIndex::Ordered(0),
                ),
            }]]),
        };
        assert_eq!(
            pattern.physical_test(&test),
            Some(ConstantTest {
                slot: SlotIndex::Template(3),
                test_type: ConstantTestType::Any(vec![vec![ConstantTest {
                    slot: SlotIndex::Template(1),
                    test_type: ConstantTestType::CompareSlot(
                        Comparison::new(ComparisonOp::Equal, 0, 2),
                        SlotIndex::Template(3)
                    ),
                }]]),
            })
        );
    }

    #[test]
    fn sequence_disjunction_validates_nested_selectors_and_constraints() {
        let mut pattern = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![SequenceField::Single],
            }],
            tests: vec![],
        };
        for test in [
            ConstantTest {
                slot: SlotIndex::Ordered(1),
                test_type: ConstantTestType::Equal(AtomKey::Integer(0)),
            },
            ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::EqualSlot(SlotIndex::Ordered(1)),
            },
            ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::OrderedFieldCount { min: 0, max: None },
            },
        ] {
            pattern.tests = vec![ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::Any(vec![vec![test]]),
            }];
            assert!(pattern.validate().is_err());
        }
        pattern.tests = vec![ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Any(vec![vec![
                ConstantTest {
                    slot: SlotIndex::Ordered(0),
                    test_type: ConstantTestType::Equal(AtomKey::Integer(0)),
                };
                crate::compiler::MAX_ALPHA_TESTS
            ]]),
        }];
        assert!(pattern.validate().unwrap_err().contains("exceeds 64 tests"));
    }

    fn multifield(values: &[i64]) -> Value {
        Value::Multifield(Box::new(
            values.iter().copied().map(Value::Integer).collect(),
        ))
    }

    fn template(slots: Vec<Value>) -> Fact {
        let mut ids: slotmap::SlotMap<crate::fact::TemplateId, ()> = slotmap::SlotMap::with_key();
        Fact::Template(TemplateFact {
            template_id: ids.insert(()),
            slots: slots.into_boxed_slice(),
        })
    }

    #[test]
    fn template_segments_project_scalar_and_multifield_values() {
        let source = template(vec![
            Value::Integer(42),
            multifield(&[10, 20]),
            multifield(&[]),
        ]);
        let plan = SequencePattern {
            segments: vec![
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(1),
                    fields: vec![SequenceField::Single, SequenceField::Multi],
                },
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(0),
                    fields: vec![SequenceField::Single],
                },
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(2),
                    fields: vec![SequenceField::Multi],
                },
            ],
            tests: vec![ConstantTest {
                slot: SlotIndex::Ordered(2),
                test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
            }],
        };
        assert!(plan.validate().is_ok());
        assert_eq!(plan.logical_width(), 4);
        let matched = plan.matches(&source).next().unwrap();
        assert_eq!(matched.lengths.as_slice(), &[1, 0]);
        let Fact::Template(projected) = matched.fact else {
            panic!("template projection");
        };
        let expected = [
            Value::Integer(10),
            multifield(&[20]),
            Value::Integer(42),
            multifield(&[]),
        ];
        assert!(projected
            .slots
            .iter()
            .zip(expected)
            .all(|(actual, expected)| actual.structural_eq(&expected)));
    }

    /// Slots that no split concerns need no segment, so their number and order do not
    /// change how the fields of the others are numbered.
    #[test]
    fn tests_read_slots_of_a_template_beside_its_logical_fields() {
        let source = template(vec![Value::Integer(2), multifield(&[1, 2, 3])]);
        let plan = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::TemplateSlot(1),
                fields: vec![
                    SequenceField::Multi,
                    SequenceField::Single,
                    SequenceField::Multi,
                ],
            }],
            tests: vec![ConstantTest {
                slot: SlotIndex::Ordered(1),
                test_type: ConstantTestType::EqualSlot(SlotIndex::Template(0)),
            }],
        };
        assert!(plan.validate().is_ok());
        let matched: Vec<_> = plan.matches(&source).map(|it| it.lengths).collect();
        assert_eq!(matched, [SmallVec::<[usize; 2]>::from_slice(&[1, 1])]);
        assert_eq!(
            plan.physical_selector(SlotIndex::Template(0)),
            Some(SlotIndex::Template(0))
        );
        assert_eq!(plan.physical_selector(SlotIndex::Ordered(1)), None);
        let _ = plan.search(&source, &mut |event| {
            if let SplitEvent::Match(split) = event {
                let slot = split.get(SlotIndex::Template(0)).unwrap();
                assert!(slot.structural_eq(&Value::Integer(2)));
                assert!(split.get(SlotIndex::Template(2)).is_none());
                assert!(split.get(SlotIndex::Ordered(3)).is_none());
            }
            ControlFlow::<()>::Continue(())
        });
    }

    #[test]
    fn split_views_copy_captures_only_when_read() {
        let source = fact(4);
        let plan = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![
                    SequenceField::Multi,
                    SequenceField::Single,
                    SequenceField::Multi,
                ],
            }],
            tests: vec![ConstantTest {
                slot: SlotIndex::Ordered(1),
                test_type: ConstantTestType::Equal(AtomKey::Integer(2)),
            }],
        };
        let first = plan.search(&source, &mut |event| match event {
            SplitEvent::Match(split) => {
                assert_eq!(split.lengths.as_slice(), &[2, 1]);
                assert!(!split.copied_capture());
                let captured = split.get(SlotIndex::Ordered(0)).unwrap();
                assert!(captured.structural_eq(&multifield(&[0, 1])));
                assert!(split.copied_capture());
                assert!(split.get(SlotIndex::Template(0)).is_none());
                assert!(split.get(SlotIndex::Ordered(3)).is_none());
                ControlFlow::Break(())
            }
            SplitEvent::Step => ControlFlow::Continue(()),
        });
        assert!(first.is_break());
    }

    #[test]
    fn split_search_prunes_on_placed_constants() {
        // (row $? 0 $? 1 $? 2 $?) against a row with no 0 fails on the first
        // capture's lengths alone, instead of enumerating every composition.
        let plan = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: [SequenceField::Multi, SequenceField::Single]
                    .repeat(3)
                    .into_iter()
                    .chain([SequenceField::Multi])
                    .collect(),
            }],
            tests: (0..3)
                .map(|value| ConstantTest {
                    slot: SlotIndex::Ordered(2 * value + 1),
                    test_type: ConstantTestType::Equal(AtomKey::Integer(
                        i64::try_from(value).unwrap(),
                    )),
                })
                .collect(),
        };
        let count_steps = |source: &Fact| {
            let (mut steps, mut matches) = (0, 0);
            let _ = plan.search(source, &mut |event| {
                match event {
                    SplitEvent::Step => steps += 1,
                    SplitEvent::Match(_) => matches += 1,
                }
                ControlFlow::<()>::Continue(())
            });
            (steps, matches)
        };
        let Fact::Ordered(mut row) = fact(200) else {
            unreachable!()
        };
        row.fields[0] = Value::Integer(7);
        assert_eq!(count_steps(&Fact::Ordered(row)), (198, 0));
        // Fields 0, 1 and 2 are adjacent: one match, found without a full
        // enumeration of the C(200, 3) compositions.
        let (steps, matches) = count_steps(&fact(200));
        assert_eq!(matches, 1);
        assert!(steps < 1_000, "{steps} steps");
    }

    #[test]
    fn recorded_splits_project_without_enumeration() {
        let source = template(vec![multifield(&[1, 2, 3]), multifield(&[4])]);
        let plan = SequencePattern {
            segments: vec![
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(0),
                    fields: vec![
                        SequenceField::Multi,
                        SequenceField::Single,
                        SequenceField::Multi,
                    ],
                },
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(1),
                    fields: vec![SequenceField::Multi, SequenceField::Multi],
                },
            ],
            tests: vec![],
        };
        let mut count = 0;
        for matched in plan.matches(&source) {
            let projected = plan.project(&source, &matched.lengths).unwrap().to_match();
            let (Fact::Template(expected), Fact::Template(actual)) =
                (&matched.fact, &projected.fact)
            else {
                panic!("template projection");
            };
            assert_eq!(projected.lengths, matched.lengths);
            assert!(expected
                .slots
                .iter()
                .zip(actual.slots.iter())
                .all(|(expected, actual)| expected.structural_eq(actual)));
            count += 1;
        }
        assert_eq!(count, 6);
        for lengths in [
            &[][..],
            &[2, 1, 1, 0],
            &[1, 1, 1],
            &[1, 1, 1, 0, 0],
            &[usize::MAX, 3, 0, 1],
        ] {
            assert!(plan.project(&source, lengths).is_none(), "{lengths:?}");
        }
    }

    #[test]
    fn template_segments_require_independent_exact_lengths() {
        let source = template(vec![multifield(&[1, 2]), multifield(&[])]);
        let mut plan = SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::TemplateSlot(1),
                fields: vec![],
            }],
            tests: vec![],
        };
        // Unmentioned slot 0 does not affect the explicit empty slot 1.
        assert_eq!(plan.matches(&source).count(), 1);
        plan.segments[0].source = SequenceSource::TemplateSlot(0);
        assert_eq!(plan.matches(&source).count(), 0);
        plan.segments[0].fields.push(SequenceField::Single);
        assert_eq!(plan.matches(&source).count(), 0);
        plan.segments[0].fields.push(SequenceField::Single);
        assert_eq!(plan.matches(&source).count(), 1);
        plan.segments[0].source = SequenceSource::TemplateSlot(100);
        assert_eq!(plan.matches(&source).count(), 0);
    }

    #[test]
    fn template_cartesian_splits_follow_written_segment_order() {
        let source = template(vec![
            multifield(&[1, 9, 2, 9, 3]),
            multifield(&[10, 9, 20, 9, 30]),
        ]);
        let fields = vec![
            SequenceField::Multi,
            SequenceField::Single,
            SequenceField::Multi,
        ];
        let plan = SequencePattern {
            segments: vec![
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(1),
                    fields: fields.clone(),
                },
                SequenceSegment {
                    source: SequenceSource::TemplateSlot(0),
                    fields,
                },
            ],
            tests: [1, 4]
                .into_iter()
                .map(|index| ConstantTest {
                    slot: SlotIndex::Ordered(index),
                    test_type: ConstantTestType::Equal(AtomKey::Integer(9)),
                })
                .collect(),
        };
        let matches: Vec<_> = plan.matches(&source).collect();
        let cuts: Vec<_> = matches
            .iter()
            .map(|matched| matched.lengths.as_slice())
            .collect();
        assert_eq!(
            cuts,
            vec![
                &[3, 1, 3, 1][..],
                &[3, 1, 1, 3],
                &[1, 3, 3, 1],
                &[1, 3, 1, 3]
            ]
        );
        let Fact::Template(first) = &matches[0].fact else {
            panic!("template projection");
        };
        assert!(first.slots[0].structural_eq(&multifield(&[10, 9, 20])));
        assert!(first.slots[3].structural_eq(&multifield(&[1, 9, 2])));
    }

    #[test]
    fn sequence_validation_rejects_mixed_duplicate_and_wrong_kind_sources() {
        let segment = SequenceSegment {
            source: SequenceSource::TemplateSlot(0),
            fields: vec![SequenceField::Multi],
        };
        let mut plan = SequencePattern {
            segments: vec![segment.clone()],
            tests: vec![],
        };
        let Fact::Template(template) = template(vec![]) else {
            unreachable!()
        };
        assert!(plan
            .validate_entry(&AlphaEntryType::Template(template.template_id))
            .is_ok());
        plan.segments.push(segment);
        assert!(plan.validate().is_err());
        plan.segments[1].source = SequenceSource::Ordered;
        assert!(plan.validate().is_err());
        plan.segments.remove(0);
        assert!(plan
            .validate_entry(&AlphaEntryType::Template(template.template_id))
            .is_err());
        plan.segments.clear();
        assert!(plan.validate().is_err());
    }
}

#[cfg(kani)]
mod kani_proofs;

#[cfg(kani)]
mod kani_refinement;
