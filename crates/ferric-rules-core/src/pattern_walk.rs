//! Patterns that a fact has to walk through as in CLIPS.
//!
//! CLIPS runs the tests of its pattern network once, when a fact is asserted or
//! a rule is built over it, and keeps the matches it finds. The constant tests
//! of the [alpha network](crate::alpha) decide the same facts in any order. A
//! pattern is walked instead if its order can be observed: if it calls on the
//! host to evaluate an expression, or if its captures can be split in several
//! ways and one of the tests on them can be an error.
//!
//! The walked patterns of a relation form a tree. It has the shape of CLIPS's
//! pattern network, so each test runs as often as there, for all the rules that
//! have it in the same place, and in the same turn among the joins that earlier
//! patterns enter. The alpha memory of a walked pattern holds the facts that got
//! to its end, and for each of them the splits that did.

use std::cmp::Reverse;
use std::sync::Arc;

use smallvec::SmallVec;

use crate::alpha::{get_slot_value, AlphaMemoryId, ConstantTest, ConstantTestType, SlotIndex};
use crate::beta::RuleId;
use crate::binding::VarId;
use crate::fact::Fact;
use crate::pattern_network::{
    Choice, ExpressionKey, ExpressionToken, PathStep, PatternNodeId, PatternNodeKey,
};
use crate::sequence::{SequencePattern, SplitView};
use crate::symbol::Symbol;
use crate::value::Value;

/// A test that CLIPS runs in its pattern network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternTest {
    Constant(ConstantTest),
    Expression(PatternExpression),
}

/// An expression over one pattern that the host evaluates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternExpression {
    /// Tests at one place with the same key are one test.
    pub key: ExpressionKey,
    /// Its index among the match-time conditions of the rule.
    pub condition_index: u32,
    /// The variables it reads, by the fields of this pattern that hold them.
    pub variables: Vec<(SlotIndex, Symbol)>,
}

/// The tests of a walked pattern. Fields are numbered as in its sequence plan,
/// if it has one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatternWalk {
    /// What runs at each node of the pattern's path, in order. The path itself
    /// tells how many fields a slot must have.
    pub tests: Vec<Vec<PatternTest>>,
    /// Tests on fields for which CLIPS has no node. They run last.
    pub remaining: Vec<PatternTest>,
}

impl PatternWalk {
    pub(crate) fn all_tests(&self) -> impl Iterator<Item = &PatternTest> {
        self.tests.iter().flatten().chain(&self.remaining)
    }

    pub(crate) fn expressions(&self) -> impl Iterator<Item = &PatternExpression> {
        self.all_tests().filter_map(|test| match test {
            PatternTest::Expression(expression) => Some(expression),
            PatternTest::Constant(_) => None,
        })
    }
}

/// A [`PatternTest`] without the rule it comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum WalkTest {
    Constant(ConstantTest),
    Expression(ExpressionKey),
}

impl WalkTest {
    /// Whether tests of two plans are one test to CLIPS, which is the case if they
    /// read the same field constraints. The plans can number these differently.
    fn all_agree(
        (tests, plan): (&[Self], Option<&SequencePattern>),
        (others, other_plan): (&[Self], Option<&SequencePattern>),
    ) -> bool {
        let same_field = |field, other_field| {
            let place = constraint_place(plan, field);
            place.is_some() && place == constraint_place(other_plan, other_field)
        };
        tests.len() == others.len()
            && tests.iter().zip(others).all(|pair| match pair {
                (Self::Constant(test), Self::Constant(other)) => {
                    is_same_test(test, other, &same_field)
                }
                (test, other) => test == other,
            })
    }
}

/// Whether two tests are the same if `same_field` pairs the fields they read.
fn is_same_test(
    test: &ConstantTest,
    other: &ConstantTest,
    same_field: &impl Fn(SlotIndex, SlotIndex) -> bool,
) -> bool {
    use ConstantTestType::{Any, CompareSlot, EqualSlot, NotEqualSlot};
    let same_branch = |branch: &[ConstantTest], other: &[ConstantTest]| {
        let mut pairs = branch.iter().zip(other);
        branch.len() == other.len() && pairs.all(|(a, b)| is_same_test(a, b, same_field))
    };
    same_field(test.slot, other.slot)
        && match (&test.test_type, &other.test_type) {
            (EqualSlot(a), EqualSlot(b)) | (NotEqualSlot(a), NotEqualSlot(b)) => same_field(*a, *b),
            (CompareSlot(comparison, a), CompareSlot(other, b)) => {
                comparison == other && same_field(*a, *b)
            }
            (Any(a), Any(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_branch(a, b))
            }
            (a, b) => a == b,
        }
}

/// The slot of the fact and the place among its constraints that a selector stands for.
fn constraint_place(plan: Option<&SequencePattern>, selector: SlotIndex) -> Option<(usize, usize)> {
    let mut index = match (selector, plan) {
        (SlotIndex::Template(slot), _) => return Some((slot, 0)),
        (SlotIndex::Ordered(field), None) => return Some((0, field)),
        (SlotIndex::Ordered(field), Some(_)) => field,
    };
    let plan = plan?;
    for segment in &plan.segments {
        if index < segment.fields.len() {
            return Some((segment.source.slot(), index));
        }
        index -= segment.fields.len();
    }
    None
}

/// The capture lengths in the plan `to` of the match that has `lengths` in the plan
/// `from` for the same pattern node. Such plans have the same captures with a choice.
pub(crate) fn translate_lengths(
    fact: &Fact,
    from: &SequencePattern,
    lengths: &[usize],
    to: &SequencePattern,
) -> Option<SmallVec<[usize; 2]>> {
    let chosen = |slot, field| {
        let mut captures = from.captures().zip(lengths);
        captures
            .find(|((choice, last), _)| !last && *choice == Choice { slot, field })
            .map(|(_, &length)| length)
    };
    let split = to.project_fields(fact, to.logical_width(), chosen)?;
    Some(split.lengths)
}

impl From<&PatternTest> for WalkTest {
    fn from(test: &PatternTest) -> Self {
        match test {
            PatternTest::Constant(test) => Self::Constant(test.clone()),
            PatternTest::Expression(expression) => Self::Expression(expression.key.clone()),
        }
    }
}

/// How many fields a node lets its slot have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct FieldCount {
    pub(crate) minimum: usize,
    pub(crate) exact: bool,
}

/// Where a node reads its fact. The fields are those of [`PatternNodeKey`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct NodeShape {
    pub(crate) number: u64,
    slot: usize,
    field: usize,
    /// How many single fields must follow a node that tries every length.
    pub(crate) choice: Option<usize>,
    /// Whether the [`Place`](crate::pattern_network::Place) of a match has the
    /// length of this node's field.
    places_length: bool,
    /// How many untested single fields follow the last node of a slot, if the
    /// lengths chosen before it have to add up.
    fills: Option<usize>,
    count: Option<FieldCount>,
    /// The logical fields that have their values once this node's has.
    placed: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct WalkStep {
    pub(crate) shape: NodeShape,
    pub(crate) tests: Vec<WalkTest>,
}

/// A walked pattern, apart from the rules that use it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct WalkPlan {
    /// The pattern node where the walk ends.
    pub(crate) pattern: PatternNodeId,
    /// The nodes on the way there. There is at least one.
    pub(crate) steps: Vec<WalkStep>,
    pub(crate) remaining: Vec<WalkTest>,
    pub(crate) sequence: Option<Arc<SequencePattern>>,
}

impl WalkPlan {
    pub(crate) fn new(
        pattern: PatternNodeId,
        path: &[PathStep],
        keys: &[PatternNodeKey],
        walk: &PatternWalk,
        sequence: Option<&SequencePattern>,
    ) -> Self {
        let relation = [PatternNodeKey::relation()];
        let keys = if keys.is_empty() { &relation } else { keys };
        let tests = |tests: &[PatternTest]| tests.iter().map(WalkTest::from).collect();
        let steps = Self::shapes(path, keys, sequence)
            .enumerate()
            .map(|(index, shape)| WalkStep {
                shape,
                tests: tests(walk.tests.get(index).map_or(&[], Vec::as_slice)),
            })
            .collect();
        Self {
            pattern,
            steps,
            remaining: tests(&walk.remaining),
            sequence: sequence.cloned().map(Arc::new),
        }
    }

    /// What the nodes of a path read, given their keys.
    pub(crate) fn shapes<'a>(
        path: &'a [PathStep],
        keys: impl IntoIterator<Item = &'a PatternNodeKey> + 'a,
        sequence: Option<&'a SequencePattern>,
    ) -> impl Iterator<Item = NodeShape> + 'a {
        let mut previous = None;
        // The logical fields of the slots before the current one, which all have
        // their values.
        let mut complete = 0;
        path.iter().zip(keys).map(move |(step, key)| {
            let place = (key.slot, key.field);
            // A constant has two nodes, of which the first takes the field.
            let taken = previous.replace(place) == Some(place);
            let captures = sequence.and_then(|plan| plan.slot_fields(key.slot));
            let placed = captures.map_or(complete, |(before, _)| before + key.field.max(1));
            complete = captures.map_or(complete, |(before, fields)| before + fields);
            NodeShape {
                number: step.number,
                slot: key.slot,
                field: key.field,
                choice: step.choice.and(key.multifield).filter(|_| !taken),
                places_length: step.choice.is_some(),
                fills: captures
                    .filter(|_| key.ends_slot && key.multifield.is_none() && !taken)
                    .map(|(_, fields)| fields.saturating_sub(key.field)),
                count: key.tests.iter().find_map(field_count),
                placed,
            }
        })
    }

    pub(crate) fn all_tests(&self) -> impl Iterator<Item = &WalkTest> {
        self.steps
            .iter()
            .flat_map(|step| &step.tests)
            .chain(&self.remaining)
    }

    /// Whether a plan for the same pattern node accepts the same matches, although it
    /// can number the fields differently. One with tests on other fields, which CLIPS
    /// drops, agrees with none.
    pub(crate) fn agrees(&self, other: &Self) -> bool {
        let (sequence, other_sequence) = (self.sequence.as_deref(), other.sequence.as_deref());
        let mut steps = self.steps.iter().zip(&other.steps);
        self.pattern == other.pattern
            && self.remaining.is_empty()
            && other.remaining.is_empty()
            && steps.all(|(step, other)| {
                WalkTest::all_agree((&step.tests, sequence), (&other.tests, other_sequence))
            })
    }

    pub(crate) fn expression_count(&self) -> usize {
        self.all_tests()
            .filter(|test| matches!(test, WalkTest::Expression(_)))
            .count()
    }
}

/// The length test that the first node of a multifield slot starts with.
fn field_count(key: &ExpressionKey) -> Option<FieldCount> {
    key.0.iter().find_map(|token| match *token {
        ExpressionToken::FieldCount { minimum, exact, .. } => Some(FieldCount { minimum, exact }),
        _ => None,
    })
}

/// What a rule lends to a walked pattern: its own copies of the expressions.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct WalkOwner {
    pub(crate) rule: RuleId,
    /// One for each expression of the plan, in the order of its tests.
    pub(crate) expressions: Vec<OwnedExpression>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct OwnedExpression {
    pub(crate) condition_index: u32,
    pub(crate) variables: Vec<(SlotIndex, VarId)>,
}

/// The number of fields that a multifield took on the way to a node. Those that
/// are not marked take what the other fields of their slot leave.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Marker {
    slot: usize,
    field: usize,
    length: usize,
}

/// The walked patterns of one relation.
#[derive(Debug, Default)]
pub(crate) struct WalkTree {
    pub(crate) roots: Vec<WalkNode>,
}

/// A node and what the walk visits after its tests have passed.
#[derive(Debug)]
pub(crate) struct WalkNode {
    pub(crate) step: WalkStep,
    pub(crate) checks: Checks,
    /// Patterns that end here, oldest first.
    pub(crate) ends: Vec<WalkEnd>,
    /// Newest first.
    pub(crate) children: Vec<WalkNode>,
}

#[derive(Debug)]
pub(crate) struct WalkEnd {
    pub(crate) memory: AlphaMemoryId,
    pub(crate) pattern: PatternNodeId,
    pub(crate) checks: Checks,
}

/// The part of a walk that a test belongs to. All patterns that go through it
/// share the test's outcome.
#[derive(Clone, Copy, Debug)]
pub struct WalkedTest<'t>(pub(crate) WalkPart<'t>);

#[derive(Clone, Copy, Debug)]
pub(crate) enum WalkPart<'t> {
    Node(&'t WalkNode),
    End(&'t WalkEnd),
}

impl<'t> WalkPart<'t> {
    pub(crate) fn checks(self) -> &'t Checks {
        match self {
            Self::Node(node) => &node.checks,
            Self::End(end) => &end.checks,
        }
    }

    /// The patterns that go through this part, with their memories.
    pub(crate) fn patterns(self) -> Vec<(PatternNodeId, AlphaMemoryId)> {
        let mut patterns = Vec::new();
        let mut pending = Vec::new();
        match self {
            Self::Node(node) => pending.push(node),
            Self::End(end) => patterns.push((end.pattern, end.memory)),
        }
        while let Some(node) = pending.pop() {
            patterns.extend(node.ends.iter().map(|end| (end.pattern, end.memory)));
            pending.extend(&node.children);
        }
        patterns
    }
}

/// Tests that run together, with what they need to read their fields.
#[derive(Debug)]
pub(crate) struct Checks {
    pub(crate) tests: Vec<Check>,
    pub(crate) sequence: Option<Arc<SequencePattern>>,
    pub(crate) placed: usize,
}

#[derive(Debug)]
pub(crate) enum Check {
    Constant(ConstantTest),
    Expression {
        rule: RuleId,
        expression: OwnedExpression,
    },
}

impl Checks {
    fn new(
        tests: &[WalkTest],
        placed: usize,
        sequence: Option<&Arc<SequencePattern>>,
        owner: &WalkOwner,
        expressions: &mut std::slice::Iter<'_, OwnedExpression>,
    ) -> Self {
        let tests = tests
            .iter()
            .filter_map(|test| match test {
                WalkTest::Constant(test) => Some(Check::Constant(test.clone())),
                WalkTest::Expression(_) => Some(Check::Expression {
                    rule: owner.rule,
                    expression: expressions.next()?.clone(),
                }),
            })
            .collect();
        Self {
            tests,
            sequence: sequence.cloned(),
            placed,
        }
    }
}

impl WalkTree {
    /// Add a pattern. Patterns are added in the order of their alpha memories,
    /// and `path` is that of the pattern node where this one ends.
    pub(crate) fn insert(&mut self, memory: AlphaMemoryId, plan: &WalkPlan, owner: &WalkOwner) {
        let sequence = plan.sequence.as_ref();
        let mut expressions = owner.expressions.iter();
        let mut level = &mut self.roots;
        for (index, step) in plan.steps.iter().enumerate() {
            let checks = Checks::new(
                &step.tests,
                step.shape.placed,
                sequence,
                owner,
                &mut expressions,
            );
            // Only patterns with tests that CLIPS drops can differ at one node.
            let start = level.partition_point(|node| node.step.shape.number > step.shape.number);
            let same = level[start..]
                .iter()
                .take_while(|node| node.step.shape.number == step.shape.number)
                .position(|node| {
                    let known = (&node.step.tests[..], node.checks.sequence.as_deref());
                    WalkTest::all_agree(known, (&step.tests, sequence.map(Arc::as_ref)))
                });
            let position = if let Some(offset) = same {
                start + offset
            } else {
                let end = level.partition_point(|node| node.step.shape.number >= step.shape.number);
                level.insert(
                    end,
                    WalkNode {
                        step: step.clone(),
                        checks,
                        ends: Vec::new(),
                        children: Vec::new(),
                    },
                );
                end
            };
            let node = &mut level[position];
            if index + 1 == plan.steps.len() {
                let checks = Checks::new(
                    &plan.remaining,
                    sequence.map_or(0, |plan| plan.logical_width()),
                    sequence,
                    owner,
                    &mut expressions,
                );
                node.ends.push(WalkEnd {
                    memory,
                    pattern: plan.pattern,
                    checks,
                });
                return;
            }
            level = &mut node.children;
        }
    }
}

/// The fields of a multifield slot.
pub(crate) fn slot_values(fact: &Fact, slot: usize) -> Option<&[Value]> {
    match fact {
        Fact::Ordered(fact) => (slot == 0).then_some(fact.fields.as_slice()),
        Fact::Template(fact) => match fact.slots.get(slot)? {
            Value::Multifield(values) => Some(values.as_slice()),
            _ => None,
        },
    }
}

impl NodeShape {
    /// The position in its slot at which this node's field starts, and the
    /// number of fields the slot has.
    fn start(&self, fact: &Fact, markers: &[Marker]) -> Option<(usize, usize)> {
        let marked = markers.iter().filter(|marker| marker.slot == self.slot);
        let (multifields, taken) = marked.fold((0, 0), |(count, taken), marker| {
            (count + 1, taken + marker.length)
        });
        let singles = self.field.checked_sub(1 + multifields)?;
        Some((singles + taken, slot_values(fact, self.slot)?.len()))
    }

    /// The most fields that this node's multifield can take.
    pub(crate) fn longest(&self, fact: &Fact, markers: &[Marker]) -> Option<usize> {
        let (start, available) = self.start(fact, markers)?;
        available.checked_sub(start + self.choice?)
    }

    pub(crate) fn marker(&self, length: usize) -> Marker {
        Marker {
            slot: self.slot,
            field: self.field,
            length,
        }
    }

    /// How many fields the multifield of this node has taken.
    pub(crate) fn length_in(&self, markers: &[Marker]) -> usize {
        let marked = |marker: &&Marker| (marker.slot, marker.field) == (self.slot, self.field);
        markers
            .iter()
            .find(marked)
            .map_or(0, |marker| marker.length)
    }

    /// Whether the slot has as many fields as the pattern needs.
    pub(crate) fn fits(&self, fact: &Fact, markers: &[Marker]) -> bool {
        let count_fits = self.count.map_or(true, |count| {
            slot_values(fact, self.slot).is_some_and(|values| {
                values.len() == count.minimum || (!count.exact && values.len() > count.minimum)
            })
        });
        let marked = || markers.iter().any(|marker| marker.slot == self.slot);
        count_fits
            && self.fills.filter(|_| marked()).map_or(true, |after| {
                self.start(fact, markers)
                    .is_some_and(|(start, available)| start + 1 + after == available)
            })
    }
}

/// The fields of a fact as the tests of one pattern number them. A view is made
/// for one step of a walk and stays on the stack.
#[allow(clippy::large_enum_variant)]
pub(crate) enum FieldView<'a> {
    Physical(&'a Fact),
    Split(SplitView<'a>),
}

impl<'a> FieldView<'a> {
    /// Read the first `placed` logical fields with the lengths chosen so far.
    pub(crate) fn new(checks: &'a Checks, fact: &'a Fact, markers: &[Marker]) -> Option<Self> {
        let Some(sequence) = &checks.sequence else {
            return Some(Self::Physical(fact));
        };
        let length = |slot, field| {
            markers
                .iter()
                .find(|marker| (marker.slot, marker.field) == (slot, field))
                .map(|marker| marker.length)
        };
        sequence
            .project_fields(fact, checks.placed, length)
            .map(Self::Split)
    }

    pub(crate) fn get(&self, slot: SlotIndex) -> Option<&Value> {
        match self {
            Self::Physical(fact) => get_slot_value(fact, slot),
            Self::Split(split) => split.get(slot),
        }
    }

    /// The capture lengths of a complete split.
    pub(crate) fn lengths(self) -> Option<SmallVec<[usize; 2]>> {
        match self {
            Self::Physical(_) => None,
            Self::Split(split) => Some(split.lengths),
        }
    }
}

/// The part of a match's [`Place`](crate::pattern_network::Place) for one node.
pub(crate) fn place_of(node: &WalkNode, length: usize) -> impl Iterator<Item = Reverse<u64>> {
    std::iter::once(Reverse(node.step.shape.number)).chain(
        node.step
            .shape
            .places_length
            .then_some(Reverse(length as u64)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fact::TemplateFact;
    use crate::sequence::{SequenceField, SequenceSegment, SequenceSource};
    use crate::value::AtomKey;

    #[test]
    fn plans_for_one_pattern_node_translate_their_lengths() {
        use SequenceField::{Multi, Single};
        let plan = |segments: &[(usize, &[SequenceField])]| SequencePattern {
            segments: segments
                .iter()
                .map(|&(slot, fields)| SequenceSegment {
                    source: SequenceSource::TemplateSlot(slot),
                    fields: fields.to_vec(),
                })
                .collect(),
            tests: vec![],
        };
        // `(s ? $?) (m $? ? $?)` and `(s $? ?) (m $? ? $?)` are one pattern to
        // CLIPS, and so are `(s $?) (m $? ? $?)` and `(m $? ? $?)`.
        let member = (1, &[Multi, Single, Multi][..]);
        let first = plan(&[(0, &[Single, Multi]), member]);
        let second = plan(&[(0, &[Multi, Single]), member]);
        let third = plan(&[(0, &[Multi]), member]);
        let fourth = plan(&[member]);
        let slot = |width| {
            let values = (0..width).map(Value::Integer);
            Value::Multifield(Box::new(values.collect()))
        };
        let fact = Fact::Template(TemplateFact {
            template_id: crate::TemplateId::default(),
            slots: [slot(2), slot(5)].into(),
        });
        let lengths = |plan: &SequencePattern| -> Vec<Vec<usize>> {
            let matches = plan.matches(&fact);
            matches.map(|matched| matched.lengths.to_vec()).collect()
        };
        assert_eq!(lengths(&third).first(), Some(&vec![2, 4, 0]));
        for from in [&first, &second, &third, &fourth] {
            for to in [&first, &second, &third, &fourth] {
                let translated = lengths(from).into_iter().map(|lengths| {
                    let lengths = translate_lengths(&fact, from, &lengths, to);
                    lengths.unwrap().to_vec()
                });
                assert_eq!(translated.collect::<Vec<_>>(), lengths(to));
            }
        }
        let place = |plan, field| constraint_place(Some(plan), SlotIndex::Ordered(field));
        assert_eq!(place(&first, 3), Some((1, 1)));
        assert_eq!(place(&third, 2), Some((1, 1)));
        assert_eq!(place(&fourth, 1), Some((1, 1)));
        assert_eq!(place(&fourth, 3), None);
        let whole = constraint_place(None, SlotIndex::Template(0));
        assert_eq!(whole, place(&third, 0));
    }

    #[test]
    fn plans_can_number_the_fields_of_one_test_differently() {
        let plan = |slots: &[usize]| SequencePattern {
            segments: slots
                .iter()
                .map(|&slot| SequenceSegment {
                    source: SequenceSource::TemplateScalar(slot),
                    fields: vec![SequenceField::Single],
                })
                .collect(),
            tests: vec![],
        };
        // Slot 2 is the second field of one plan and the third one of the other, as
        // slot 0 is the first and the second.
        let (short, long) = (plan(&[0, 2]), plan(&[1, 0, 2]));
        let agree = |build: &dyn Fn(usize, usize) -> ConstantTestType, fields: [usize; 4]| {
            let test = |slot, other| {
                WalkTest::Constant(ConstantTest {
                    slot: SlotIndex::Ordered(slot),
                    test_type: build(slot, other),
                })
            };
            let [slot, other, long_slot, long_other] = fields;
            WalkTest::all_agree(
                (&[test(slot, other)], Some(&short)),
                (&[test(long_slot, long_other)], Some(&long)),
            )
        };
        let same_slot = |_, other| ConstantTestType::EqualSlot(SlotIndex::Ordered(other));
        let either = |slot, other| {
            let test = |test_type| ConstantTest {
                slot: SlotIndex::Ordered(slot),
                test_type,
            };
            let one = ConstantTestType::Equal(AtomKey::Integer(1));
            ConstantTestType::Any(vec![vec![test(one)], vec![test(same_slot(slot, other))]])
        };
        for build in [&same_slot as &dyn Fn(usize, usize) -> _, &either] {
            assert!(agree(build, [1, 0, 2, 1]));
            assert!(!agree(build, [1, 0, 1, 0]));
            assert!(!agree(build, [1, 0, 2, 0]));
            assert!(!agree(build, [2, 0, 3, 1]), "neither plan has the field");
        }
    }
}
