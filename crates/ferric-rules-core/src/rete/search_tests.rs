//! What negated and existential nodes search: each partial match meets each fact once at
//! most, and the first match decides, also if other nodes compare alike.

use std::cell::RefCell;

use smallvec::SmallVec;

use super::activation_order_tests::{node, path, Network};
use super::test_host::condition;
use super::{BetaNode, SplitLengths, INDEX_SCAN_THRESHOLD};
use crate::alpha::{index_keys, search_keys, IndexedField};
use crate::binding::ValueRef;
use crate::comparison::{Comparison, ComparisonOp};
use crate::sequence::{SequenceField, SequencePattern, SequenceSegment, SequenceSource};
use crate::{
    AlphaEntryType, CompilableCondition, CompilablePattern, ConflictResolutionStrategy, Fact,
    FactBase, FactId, JoinTestType, NodeId, PatternNodeKey, ReteNetwork, RuleId, SlotIndex,
    StringEncoding, Symbol, TemplateFact, TemplateId, TokenId, Value,
};

thread_local! {
    /// The partial matches and facts that the nodes have compared.
    static COMPARED: RefCell<Vec<(TokenId, FactId)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn note(parent: TokenId, fact: FactId) {
    COMPARED.with(|compared| compared.borrow_mut().push((parent, fact)));
}

fn take_compared() -> Vec<(TokenId, FactId)> {
    COMPARED.with(RefCell::take)
}

/// How the condition behind `(a ?k ?x)` or `(a $?x)` matches `b`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// `(b ? ?x)`
    Equal,
    /// `(b ?k ?x)`
    Both,
    /// `(b ? ~?x)`
    Unequal,
    /// `(b ? ?y&:(> ?y ?x))`
    Greater,
    /// `(b $? ?x $?)`
    Member,
    /// `(b $? ?x)`, for which an index also finds facts that have the value elsewhere
    Last,
    /// `(b ? $? ?x $?)` in the second multislot of a template
    Slot,
    /// `(b $?x)`
    Whole,
    /// `(b ? $?x)`
    Rest,
    /// `(b (slot $?x))`
    WholeSlot,
    /// `(b (slot ? $?x ?))` in the second multislot of a template
    Middle,
}

const SHAPES: [Shape; 11] = [
    Shape::Equal,
    Shape::Both,
    Shape::Unequal,
    Shape::Greater,
    Shape::Member,
    Shape::Last,
    Shape::Slot,
    Shape::Whole,
    Shape::Rest,
    Shape::WholeSlot,
    Shape::Middle,
];

fn plan(source: SequenceSource, fields: &[SequenceField]) -> SequencePattern {
    SequencePattern {
        segments: vec![SequenceSegment {
            source,
            fields: fields.to_vec(),
        }],
        tests: vec![],
    }
}

impl Shape {
    /// Whether `?x` is a multifield.
    fn is_whole(self) -> bool {
        matches!(
            self,
            Self::Whole | Self::Rest | Self::WholeSlot | Self::Middle
        )
    }

    fn has_template(self) -> bool {
        matches!(self, Self::Slot | Self::WholeSlot | Self::Middle)
    }

    /// Whether a fact can match in several ways.
    fn has_choices(self) -> bool {
        matches!(self, Self::Member | Self::Slot)
    }

    fn sequence(self) -> Option<SequencePattern> {
        use SequenceField::{Multi, Single};
        match self {
            Self::Member => Some(plan(SequenceSource::Ordered, &[Multi, Single, Multi])),
            Self::Last => Some(plan(SequenceSource::Ordered, &[Multi, Single])),
            Self::Slot => Some(plan(
                SequenceSource::TemplateSlot(1),
                &[Multi, Single, Multi],
            )),
            Self::Whole => Some(plan(SequenceSource::Ordered, &[Multi])),
            Self::Rest => Some(plan(SequenceSource::Ordered, &[Single, Multi])),
            Self::Middle => Some(plan(
                SequenceSource::TemplateSlot(1),
                &[Single, Multi, Single],
            )),
            _ => None,
        }
    }

    /// The first match of a fact with these numbers, by its capture lengths.
    fn first_match(self, k: i64, x: &[i64], fields: &[i64]) -> Option<SplitLengths> {
        let lengths = |found: bool| found.then(SplitLengths::new);
        match self {
            Self::Equal => lengths(fields[1] == x[0]),
            Self::Both => lengths(fields[..2] == [k, x[0]]),
            Self::Unequal => lengths(fields[1] != x[0]),
            Self::Greater => lengths(fields[1] > x[0]),
            // The first multifield takes as much as it can.
            Self::Member | Self::Slot => fields
                .iter()
                .rposition(|field| *field == x[0])
                .map(|at| SmallVec::from_slice(&[at, fields.len() - 1 - at])),
            Self::Last => lengths(fields.last() == Some(&x[0])),
            Self::Whole | Self::WholeSlot => lengths(fields == x),
            Self::Rest => lengths(!fields.is_empty() && fields[1..] == *x),
            Self::Middle => lengths(fields.len() >= 2 && fields[1..fields.len() - 1] == *x),
        }
    }

    /// The fields of a fact `a` and of a fact `b` that match for this number and no other.
    /// Multifields differ in the last field only.
    fn matching(self, number: i64) -> (Vec<i64>, Vec<i64>) {
        let long = [&[0; 9][..], &[number]].concat();
        let b = match self {
            Self::Rest => [&[7], &long[..]].concat(),
            Self::Middle => [&[7], &long[..], &[7]].concat(),
            _ if self.is_whole() => long.clone(),
            _ => vec![0, number],
        };
        (
            if self.is_whole() {
                long
            } else {
                vec![0, number]
            },
            b,
        )
    }
}

/// How a rule uses the condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Join,
    Negative,
    Exists,
}

/// The fact of a partial match, the match that decides about it, and whether it passes.
type Decided = (FactId, Option<(FactId, SplitLengths)>, bool);

struct Case {
    shape: Shape,
    network: Network,
    template: TemplateId,
    /// Those of `a` and of `b`.
    parents: Vec<FactId>,
    facts: Vec<(FactId, Vec<i64>)>,
    node: NodeId,
}

fn multifield(fields: &[i64]) -> Value {
    Value::Multifield(Box::new(
        fields.iter().copied().map(Value::Integer).collect(),
    ))
}

impl Case {
    /// One rule with nothing behind the condition.
    fn new(shape: Shape, exists: bool) -> Self {
        let kind = if exists { Kind::Exists } else { Kind::Negative };
        Self::with_rules(shape, &[(1, kind)], false)
    }

    /// Rules with these numbers, each with a test CE of its own if they are `tested`.
    fn with_rules(shape: Shape, rules: &[(u32, Kind)], tested: bool) -> Self {
        let mut network = Network::new(ConflictResolutionStrategy::Depth);
        let mut templates = slotmap::SlotMap::<TemplateId, ()>::with_key();
        let template = templates.insert(());
        let [k, x] = ["k", "x"].map(|name| {
            let symbol = network.symbols.intern_symbol(name, StringEncoding::Ascii);
            symbol.unwrap()
        });
        let mut first = network.pattern("a", false);
        if shape.is_whole() {
            first.sequence = Some(plan(SequenceSource::Ordered, &[SequenceField::Multi]));
            first.variable_slots = vec![(SlotIndex::Ordered(0), x)];
        } else {
            first.variable_slots = vec![(SlotIndex::Ordered(0), k), (SlotIndex::Ordered(1), x)];
        }
        let mut second = Self::condition(&mut network, shape, template, k, x);
        for &(rule, kind) in rules {
            second.negated = kind == Kind::Negative;
            second.exists = kind == Kind::Exists;
            let patterns = [&first, &second].map(|it| CompilableCondition::Pattern(it.clone()));
            let test = tested.then(|| CompilableCondition::Predicate {
                condition: condition(rule),
                own_join: false,
            });
            let conditions: Vec<_> = patterns.into_iter().chain(test).collect();
            network.install_conditions(rule, &conditions);
        }
        let node =
            network.host.rete.beta.iter_nodes().find(|(_, node)| {
                matches!(node, BetaNode::Negative { .. } | BetaNode::Exists { .. })
            });
        let node = node.map_or(network.host.rete.beta.root_id(), |(node, _)| node);
        take_compared();
        Self {
            shape,
            network,
            template,
            parents: vec![],
            facts: vec![],
            node,
        }
    }

    fn change(&mut self, change: &Change) {
        match change {
            Change::AssertA(fields) => {
                let fact = self.network.assert("a", fields);
                self.parents.push(fact);
            }
            Change::AssertB(fields) => {
                self.assert_b(fields);
            }
            &Change::RetractA(at) => {
                let fact = self.parents.swap_remove(at);
                self.network.retract(fact);
            }
            &Change::RetractB(at) => self.retract_b(at),
        }
    }

    fn condition(
        network: &mut Network,
        shape: Shape,
        template: TemplateId,
        k: Symbol,
        x: Symbol,
    ) -> CompilablePattern {
        let mut pattern = network.pattern("b", false);
        if shape.has_template() {
            pattern.entry_type = AlphaEntryType::Template(template);
        }
        pattern.sequence = shape.sequence();
        if shape.has_choices() {
            let capture = |field, ends_slot| PatternNodeKey {
                multifield: Some(1 - field / 2),
                ends_slot,
                slot: usize::from(shape.has_template()),
                ..node(field, None)
            };
            pattern.path = Some(path(vec![capture(1, false), capture(3, true)]));
        }
        let field = SlotIndex::Ordered(1);
        match shape {
            Shape::Equal | Shape::Member | Shape::Last | Shape::Slot => {
                pattern.variable_slots = vec![(field, x)];
            }
            Shape::Both => pattern.variable_slots = vec![(SlotIndex::Ordered(0), k), (field, x)],
            Shape::Unequal => {
                pattern.negated_variable_slots = vec![(field, x, JoinTestType::NotEqual)];
            }
            Shape::Greater => {
                let greater = Comparison::new(ComparisonOp::GreaterThan, 0, 0);
                pattern.negated_variable_slots = vec![(field, x, JoinTestType::Compare(greater))];
            }
            Shape::Whole => pattern.variable_slots = vec![(SlotIndex::Ordered(0), x)],
            Shape::Rest | Shape::Middle => pattern.variable_slots = vec![(field, x)],
            Shape::WholeSlot => pattern.variable_slots = vec![(SlotIndex::Template(1), x)],
        }
        pattern
    }

    fn assert_b(&mut self, fields: &[i64]) -> FactId {
        let fact = if self.shape.has_template() {
            let slots = Box::new([Value::Integer(9), multifield(fields)]);
            let host = &mut self.network.host;
            let fact = host.facts.assert_template(self.template, slots);
            host.assert(fact);
            fact
        } else {
            self.network.assert("b", fields)
        };
        self.facts.push((fact, fields.to_vec()));
        fact
    }

    fn retract_b(&mut self, at: usize) {
        let (fact, _) = self.facts.remove(at);
        self.network.retract(fact);
    }

    fn rete(&self) -> &ReteNetwork {
        &self.network.host.rete
    }

    /// The fact of each partial match instead of its token, which other networks number
    /// differently. Partial matches that are gone by now are left out.
    fn facts_of(&self, compared: Vec<(TokenId, FactId)>) -> Vec<(FactId, FactId)> {
        let tokens = &self.rete().token_store;
        let fact = |token| tokens.get(token)?.fact;
        let pairs = compared.into_iter();
        pairs
            .filter_map(|(parent, other)| Some((fact(parent)?, other)))
            .collect()
    }

    /// The decision about each partial match at a node, and whether it passes.
    fn decisions(&self, node: NodeId) -> Vec<Decided> {
        let beta = &self.rete().beta;
        let Some(memory) = beta.match_memory(node) else {
            return vec![];
        };
        let parents = beta.get_node(node).and_then(BetaNode::parent_node).unwrap();
        let parents = beta.memory_id_for_node(parents).unwrap();
        let decision = |parent| {
            let decision = memory.decision(parent)?;
            let split = decision.split.as_deref().unwrap_or_default();
            Some((decision.fact, SplitLengths::from_slice(split)))
        };
        let parents = beta.get_memory(parents).unwrap().iter();
        let decided = parents.map(|parent| {
            let fact = self.rete().token_store.get(parent).unwrap().fact.unwrap();
            (fact, decision(parent), memory.passed(parent).is_some())
        });
        decided.collect()
    }

    /// Each partial match has the decision that a naive search finds, and passes
    /// accordingly.
    fn check(&self) {
        let beta = &self.rete().beta;
        let node = beta.get_node(self.node).unwrap();
        let exists = matches!(node, BetaNode::Exists { .. });
        let memory = beta.match_memory(self.node).unwrap();
        let parents = beta
            .memory_id_for_node(node.parent_node().unwrap())
            .unwrap();
        for parent in beta.get_memory(parents).unwrap().iter() {
            let fact = self.rete().token_store.get(parent).unwrap().fact.unwrap();
            let Fact::Ordered(fact) = &self.network.host.facts.get(fact).unwrap().fact else {
                unreachable!();
            };
            let fields = fact.fields.iter().map(|value| match value {
                Value::Integer(value) => *value,
                _ => unreachable!(),
            });
            let fields: Vec<_> = fields.collect();
            let (k, x) = if self.shape.is_whole() {
                (0, &fields[..])
            } else {
                (fields[0], &fields[1..])
            };
            let expected = self
                .facts
                .iter()
                .find_map(|(fact, fields)| Some((*fact, self.shape.first_match(k, x, fields)?)));
            let found = memory.decision(parent).map(|decision| {
                assert_eq!(decision.split.is_some(), self.shape.has_choices());
                let split = decision.split.as_deref().unwrap_or_default();
                (decision.fact, SplitLengths::from_slice(split))
            });
            assert_eq!(found, expected, "{:?} {fields:?}", self.shape);
            assert_eq!(memory.passed(parent).is_some(), found.is_some() == exists);
        }
    }
}

fn random(state: &mut u64, below: usize) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    usize::try_from(*state >> 33).unwrap() % below
}

/// One step of a random program.
#[derive(Debug)]
enum Change {
    AssertA(Vec<i64>),
    AssertB(Vec<i64>),
    /// Which of the facts that are there.
    RetractA(usize),
    RetractB(usize),
}

impl Change {
    fn random(state: &mut u64, case: &Case, step: usize) -> Option<Self> {
        let shape = case.shape;
        let mut fields: Vec<_> = (0..random(state, 4))
            .map(|_| i64::try_from(random(state, 4)).unwrap())
            .collect();
        // Grow to a size at which the indexes are used, then shrink again.
        let shrinks = step > 90 && random(state, 3) > 0;
        Some(match random(state, if shrinks { 6 } else { 3 }) {
            0 => {
                if !shape.is_whole() {
                    fields.resize(2, 1);
                }
                Self::AssertA(fields)
            }
            1 | 2 => {
                if !shape.has_choices() && !shape.is_whole() {
                    fields.resize(2, 2);
                }
                Self::AssertB(fields)
            }
            3 if !case.parents.is_empty() => Self::RetractA(random(state, case.parents.len())),
            _ if !case.facts.is_empty() => Self::RetractB(random(state, case.facts.len())),
            _ => return None,
        })
    }
}

#[test]
fn a_partial_match_meets_each_fact_once_and_the_first_match_decides() {
    for (shape, exists, seed) in SHAPES
        .into_iter()
        .flat_map(|shape| [false, true].map(|exists| (shape, exists)))
        .flat_map(|(shape, exists)| (1..=3_u64).map(move |seed| (shape, exists, seed)))
    {
        let mut case = Case::new(shape, exists);
        let mut state = 0x9e37_79b9_7f4a_7c15 ^ seed;
        let mut compared = rustc_hash::FxHashSet::default();
        for step in 0..160 {
            if let Some(change) = Change::random(&mut state, &case, step) {
                case.change(&change);
            }
            case.check();
            for pair in take_compared() {
                assert!(compared.insert(pair), "{shape:?} compares {pair:?} again");
            }
        }
    }
}

/// Rules that differ only in a test CE find out together what their conditions have in
/// common. Each has the decisions that it has on its own, and tests the same matches in the
/// same order. For one change, no fact is compared with a partial match twice, and none that
/// no rule would compare alone.
#[test]
fn nodes_alike_compare_a_pair_once_and_decide_as_each_does_alone() {
    use Kind::{Exists, Join, Negative};
    let kinds = [Negative, Exists, Negative, Exists, Negative, Join];
    for ((shape, rules), seed) in SHAPES
        .into_iter()
        .flat_map(|shape| [5, 6].map(|rules| (shape, rules)))
        .flat_map(|case| [1, 2_u64].map(|seed| (case, seed)))
    {
        let rules: Vec<_> = (1..).zip(kinds).take(rules).collect();
        let mut together = Case::with_rules(shape, &rules, true);
        let mut alone = Vec::new();
        for &rule in &rules {
            alone.push(Case::with_rules(shape, &[rule], true));
        }
        // The nodes of the rules are in their order.
        let decides = |node: &BetaNode| node.match_memory_id().is_some();
        let nodes = together.rete().beta.iter_nodes();
        let mut nodes: Vec<_> = nodes.filter(|(_, it)| decides(it)).collect();
        nodes.sort_unstable_by_key(|(id, _)| id.0);
        let nodes: Vec<_> = nodes.into_iter().map(|(id, _)| id).collect();
        assert_eq!(nodes.len(), 5);

        let mut state = 0x9e37_79b9_7f4a_7c15 ^ seed;
        for step in 0..160 {
            // Now and then one more test CE fails, or all of them pass again.
            let failing = u32::try_from(random(&mut state, 24)).unwrap();
            for case in alone.iter_mut().chain([&mut together]) {
                let list = &mut case.network.host.failing;
                match failing {
                    0..=2 => list.clear(),
                    3..=8 => list.push((RuleId(failing - 2), failing - 2)),
                    _ => {}
                }
            }
            let Some(change) = Change::random(&mut state, &together, step) else {
                continue;
            };
            let context = format!("{shape:?} {} rules, seed {seed}: {change:?}", rules.len());
            // Nodes share a comparison once there is enough to compare. An index can answer
            // it for each on its own.
            let shares = shape.sequence().is_some()
                || matches!(shape, Shape::Unequal | Shape::Greater)
                    && together.parents.len() > 4
                    && together.facts.len() > 4;
            together.change(&change);
            let compared = take_compared();
            let pairs: rustc_hash::FxHashSet<_> = compared.iter().copied().collect();
            assert!(!shares || pairs.len() == compared.len(), "{context}");

            let tested = together.network.host.take_tested();
            let mut compared_alone = rustc_hash::FxHashSet::default();
            for ((case, &(rule, _)), node) in alone.iter_mut().zip(&rules).zip(&nodes) {
                case.change(&change);
                compared_alone.extend(case.facts_of(take_compared()));
                assert_eq!(
                    case.decisions(case.node),
                    together.decisions(*node),
                    "{context}"
                );
                let own = tested.iter().copied().filter(|test| test.1 == rule);
                let own: Vec<_> = own.collect();
                assert_eq!(case.network.host.take_tested(), own, "{context}: {rule}");
            }
            if rules.len() == nodes.len() {
                let pairs = together.facts_of(compared);
                assert!(
                    pairs.into_iter().all(|it| compared_alone.contains(&it)),
                    "{context}"
                );
            }
        }
    }
}

#[test]
fn a_node_compares_and_keeps_only_what_decides() {
    const COUNT: usize = 64;
    let number = |number: usize| i64::try_from(number).unwrap();
    for exists in [false, true] {
        let mut case = Case::new(Shape::Greater, exists);
        for value in 1..=COUNT {
            case.assert_b(&[0, number(value)]);
        }
        for _ in 0..COUNT {
            case.network.assert("a", &[0, 0]);
        }
        let size = |case: &Case| {
            case.rete()
                .beta
                .match_memory(case.node)
                .unwrap()
                .decisions()
        };
        assert_eq!(
            take_compared().len(),
            COUNT,
            "each stops at its first match"
        );
        assert_eq!(size(&case), COUNT);
        case.retract_b(0);
        assert_eq!(
            take_compared().len(),
            COUNT,
            "each goes on behind the old one"
        );
        assert_eq!(size(&case), COUNT);
        // Facts that decide nothing come and go.
        case.assert_b(&[0, 5]);
        case.retract_b(10);
        assert!(take_compared().is_empty());
        case.check();
    }
    for shape in [
        Shape::Equal,
        Shape::Member,
        Shape::Slot,
        Shape::Whole,
        Shape::Rest,
        Shape::WholeSlot,
        Shape::Middle,
    ] {
        let mut case = Case::new(shape, false);
        for value in 1..=COUNT {
            case.assert_b(&shape.matching(number(value)).1);
        }
        for value in 1..=COUNT {
            case.network.assert("a", &shape.matching(number(value)).0);
        }
        assert_eq!(
            take_compared().len(),
            COUNT,
            "{shape:?} finds its fact by the value"
        );
        // A search looks at every field of a few facts.
        while case.facts.len() > INDEX_SCAN_THRESHOLD {
            case.retract_b(0);
        }
        assert!(
            take_compared().is_empty(),
            "{shape:?} has no other fact to look at"
        );
        while !case.facts.is_empty() {
            case.retract_b(0);
        }
        case.check();
    }
}

/// Filing a fact under all of its fields takes longer than looking for one of them, so that
/// waits for a search that can gain from it.
#[test]
fn parts_of_multifields_are_indexed_once_a_search_needs_that() {
    for shape in [Shape::Member, Shape::Slot, Shape::Rest, Shape::Middle] {
        let mut case = Case::new(shape, false);
        let is_indexed = |case: &Case| {
            let host = &case.network.host;
            let (_, memory) = host.rete.beta.pattern_entry(case.node).unwrap();
            let memory = host.rete.alpha.get_memory(memory).unwrap();
            assert!(memory.has_exact_indexes(&host.facts));
            memory.has_part_indexes()
        };
        let mut numbers = 1..;
        let mut fields = || shape.matching(numbers.next().unwrap());
        // A list in one fact that each step replaces.
        for _ in 0..40 {
            case.network.assert("a", &fields().0);
            case.assert_b(&fields().1);
            assert!(!is_indexed(&case), "{shape:?}");
            case.retract_b(0);
        }
        // Many facts that nothing looks for.
        while case.facts.len() < 2 * INDEX_SCAN_THRESHOLD {
            case.assert_b(&fields().1);
        }
        assert!(!is_indexed(&case), "{shape:?}");
        case.network.assert("a", &fields().0);
        assert!(is_indexed(&case), "{shape:?}");
        // It follows the facts then, also if they go on changing about the size that makes it.
        for _ in 0..3 {
            while case.facts.len() > INDEX_SCAN_THRESHOLD / 2 {
                case.retract_b(0);
                assert!(is_indexed(&case), "{shape:?}");
            }
            while case.facts.len() < INDEX_SCAN_THRESHOLD {
                case.assert_b(&fields().1);
                assert!(is_indexed(&case), "{shape:?}");
            }
        }
        while !case.facts.is_empty() {
            case.retract_b(0);
        }
        assert!(!is_indexed(&case), "{shape:?}");
        case.check();
    }
}

/// The search that makes the indexes can be the one for what comes after a retracted fact,
/// which the fact base has lost by then.
#[test]
fn a_retraction_can_make_the_indexes() {
    for shape in [Shape::Member, Shape::Slot, Shape::Rest, Shape::Middle] {
        for exists in [false, true] {
            let mut case = Case::new(shape, exists);
            for number in [1, 2] {
                case.network.assert("a", &shape.matching(number).0);
            }
            // The first and the last fact have a value that one partial match looks for.
            for number in [1, 2].into_iter().chain(3..40).chain([1]) {
                case.assert_b(&shape.matching(number).1);
            }
            take_compared();
            for left in [1, 0, 0] {
                case.retract_b(0);
                case.check();
                assert_eq!(take_compared().len(), left, "{shape:?}");
            }
        }
    }
}

/// A snapshot has to name a way in which the fact matches. That is the first one, unless a
/// test CE behind the condition can have rejected others.
#[test]
fn a_restored_decision_is_the_first_match_or_one_that_a_test_ce_let_decide() {
    for kind in [Kind::Negative, Kind::Exists] {
        for tested in [false, true] {
            let mut case = Case::with_rules(Shape::Member, &[(1, kind)], tested);
            case.change(&Change::AssertA(vec![0, 7]));
            let fact = case.assert_b(&[7, 7, 8]);
            let mut check = |split: &[usize]| {
                let host = &mut case.network.host;
                let memory = host.rete.beta.match_memory_mut(case.node).unwrap();
                let (parent, decision) = memory.decided_by(fact).next().unwrap();
                let mut decision = decision.clone();
                decision.split = Some(split.into());
                memory.decide(parent, decision);
                host.rete
                    .validate_snapshot(&host.facts, &case.network.symbols)
            };
            assert_eq!(check(&[1, 1]), Ok(()), "{kind:?}");
            assert_eq!(check(&[0, 2]).is_ok(), tested, "{kind:?}");
            for wrong in [&[2, 0][..], &[1, 0], &[3, 0]] {
                assert!(check(wrong).is_err(), "{kind:?}, {tested}, {wrong:?}");
            }
        }
    }
}

/// Every fact that has a value where a pattern looks for it is filed under each key of
/// the value, so that any of them finds the fact.
#[test]
fn a_fact_is_filed_under_all_keys_of_what_it_can_match() {
    let mut templates = slotmap::SlotMap::<TemplateId, ()>::with_key();
    let template_id = templates.insert(());
    let integers = |range: std::ops::Range<i64>| range.map(Value::Integer).collect::<Vec<_>>();
    let nested = |values: Vec<Value>| Value::Multifield(Box::new(values.into_iter().collect()));
    let samples = [
        vec![],
        integers(0..1),
        [integers(0..2), integers(0..2)].concat(),
        integers(0..12),
        [integers(0..8), integers(20..22)].concat(),
        // A host can assert a multifield as one of the fields.
        vec![
            Value::Integer(1),
            nested(integers(2..4)),
            nested(vec![nested(integers(5..7)), Value::Integer(8)]),
            Value::Void,
        ],
    ];
    let filed = |fact: &Fact, field, value: &Value| {
        let keys = index_keys(fact, field);
        let value = ValueRef::new(value.clone());
        let mut searched = search_keys(field, &value);
        searched.all(|key| keys.contains(&key))
    };
    for fields in samples {
        let template = Fact::Template(TemplateFact {
            template_id,
            slots: Box::new([Value::Integer(7), nested(fields.clone())]),
        });
        let mut symbols = crate::SymbolTable::new();
        let relation = symbols.intern_symbol("b", StringEncoding::Ascii).unwrap();
        let mut facts = FactBase::new();
        let ordered = facts.assert_ordered(relation, fields.iter().cloned().collect());
        let ordered = &facts.get(ordered).unwrap().fact;
        let whole = SlotIndex::Template(1).into();
        assert!(filed(&template, whole, &nested(fields.clone())));
        for start in 0..fields.len() {
            let field = SlotIndex::Ordered(start).into();
            assert!(filed(ordered, field, &fields[start]));
            for end in start..=fields.len() {
                let between = |source| IndexedField::Between {
                    source,
                    before: start,
                    after: fields.len() - end,
                };
                let taken = nested(fields[start..end].to_vec());
                let slot = SequenceSource::TemplateSlot(1);
                assert!(filed(&template, between(slot), &taken), "{taken:?}");
                let all = SequenceSource::Ordered;
                assert!(filed(ordered, between(all), &taken), "{taken:?}");
                let mut values = vec![taken];
                if end == start + 1 {
                    values.push(fields[start].clone());
                }
                for value in values {
                    assert!(
                        filed(&template, IndexedField::Within(1), &value),
                        "{value:?}"
                    );
                    for first in 0..=start {
                        assert!(
                            filed(ordered, IndexedField::From(first), &value),
                            "{value:?}"
                        );
                    }
                }
            }
        }
    }
}
