//! What the host evaluates for a match, and the copies of values that a match needs.
//!
//! Rules that differ only in a test CE have a join each, and a match enters one after
//! another. Their tests mostly read the same values, so these are copied for the first
//! join only. What a join binds is copied only after its tests have passed.

use std::sync::Arc;

use smallvec::SmallVec;

use super::{
    BetaMemoryId, BetaNode, BindingSet, BoundField, BoundValues, FactId, HostTests, MatchHost,
    NetworkDrive, NodeId, PredicateMatch, RuleId, SequencePattern, SlotIndex, SplitLengths,
    TestOutcome, TokenId, Value, ValuePlace, ValueRef,
};
use crate::binding::VarId;
use crate::token::TokenValues;

/// What a variable of a rule stands for in tests on a match. That does not change, so
/// neither does the value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    /// A value of the matched fact.
    Matched(FactId, ValuePlace),
    /// The address of the matched fact.
    Address(FactId),
    /// A value that the partial match holds.
    Held(TokenId, BoundField),
    Nothing,
}

type Reads = SmallVec<[(VarId, Read); 2]>;

/// The values that tests have read last, numbered as their rule does.
#[derive(Default)]
pub(super) struct Viewed {
    reads: Reads,
    values: BindingSet,
}

impl Viewed {
    fn holds(&self, reads: impl ExactSizeIterator<Item = (VarId, Read)>) -> bool {
        self.reads.len() == reads.len() && reads.zip(&self.reads).all(|(a, b)| a == *b)
    }

    fn read(&mut self, reads: Reads, mut value: impl FnMut(Read) -> Option<ValueRef>) {
        #[cfg(test)]
        VIEWS.with(|count| count.set(count.get() + 1));
        self.values.clear();
        for &(variable, read) in &reads {
            if let Some(value) = value(read) {
                self.values.set(variable, value);
            }
        }
        self.reads = reads;
    }
}

/// Finds in a fact what a pattern matches.
struct MatchPlaces<'n> {
    /// How the pattern splits the fact, if it does.
    split: Option<(&'n SplitLengths, &'n SequencePattern)>,
    /// Whether several places are wanted, so that finding all of them at once is cheaper.
    several: bool,
    /// All fields of the split, once they are needed.
    fields: Option<SmallVec<[ValuePlace; 8]>>,
}

impl<'n> MatchPlaces<'n> {
    /// `wanted` is how many places are looked for, or a greater number.
    fn new(
        lengths: Option<&'n SplitLengths>,
        sequence: Option<&'n SequencePattern>,
        wanted: usize,
    ) -> Self {
        Self {
            split: lengths.zip(sequence),
            several: wanted > 1,
            fields: None,
        }
    }

    fn find(&mut self, slot: SlotIndex) -> Option<ValuePlace> {
        let Some((lengths, plan)) = self.split else {
            return Some(ValuePlace::Slot(slot));
        };
        if !self.several {
            // One place that does not depend on the split is found without the others.
            if let Some(slot) = plan.physical_selector(slot) {
                return Some(ValuePlace::Slot(slot));
            }
        }
        let fields = self.fields.get_or_insert_with(|| plan.places(lengths));
        ValuePlace::of(slot, Some(fields))
    }
}

/// Tests as a rule has them: indices into its match-time conditions.
type RuleTests = (RuleId, SmallVec<[u32; 4]>);

impl<H: MatchHost> NetworkDrive<H> {
    /// Let the host evaluate the tests of a pattern node on a match with a partial match, if
    /// the node has some. They fail if the partial match has gone. Kept out of line so that
    /// its locals do not take native stack below every propagation step.
    #[inline(never)]
    pub(super) fn test_in_host(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
    ) -> Option<TestOutcome> {
        if self.must_stop() {
            return Some(TestOutcome::Fail);
        }
        let Self { host, viewed, .. } = self;
        let pattern = host.network().beta.get_node(node)?;
        let (bindings, sequence, tests) = pattern.matched()?;
        // The rules that share the node have the same tests.
        let owner = tests?.owners.first();
        let Some(owner) = owner.filter(|_| host.network().token_store.get(parent).is_some()) else {
            return Some(TestOutcome::Fail);
        };
        let fields = &owner.variables.fields;
        let mut places = MatchPlaces::new(lengths, sequence, fields.len());
        let mut read = |field: BoundField| {
            if field.node != node {
                return Read::Held(parent, field);
            }
            match bindings.iter().nth(field.index as usize) {
                Some(Some(slot)) => {
                    let place = places.find(slot);
                    place.map_or(Read::Nothing, |place| Read::Matched(fact_id, place))
                }
                Some(None) => Read::Address(fact_id),
                None => Read::Nothing,
            }
        };
        let viewed = viewed.get_or_insert_with(Box::default);
        let known = viewed.holds(fields.iter().map(|&(it, field)| (it, read(field))));
        let tests: RuleTests = (owner.rule, SmallVec::from_slice(&owner.conditions));
        let joins = matches!(pattern, BetaNode::Join { .. });
        if !known {
            let fields = fields.iter();
            let reads: Reads = fields.map(|&(it, field)| (it, read(field))).collect();
            let address = reads
                .iter()
                .any(|(_, read)| *read == Read::Address(fact_id));
            let address = address.then(|| host.fact_address(fact_id)).flatten();
            let (rete, facts) = host.split();
            let fact = facts.get(fact_id).map(|entry| &entry.fact);
            let mut held = rete.token_store.values_of(parent).map(TokenValues::cursor);
            viewed.read(reads, |read| match read {
                Read::Matched(_, place) => rete.fact_values.get(fact_id, fact?, place),
                Read::Address(_) => address.clone().map(Value::FactAddress).map(ValueRef::new),
                Read::Held(_, field) => held.as_mut()?.read(field).cloned(),
                Read::Nothing => None,
            });
        }
        Some(self.run_tests((tests.0, &tests.1), node, parent, joins.then_some(fact_id)))
    }

    /// Let the host evaluate the tests of a node on a partial match alone. Kept out of line
    /// like [`Self::test_in_host`].
    #[inline(never)]
    pub(super) fn run_host_tests(
        &mut self,
        tests: &HostTests,
        node: NodeId,
        parent: TokenId,
    ) -> TestOutcome {
        if self.must_stop() {
            return TestOutcome::Fail;
        }
        let Self { host, viewed, .. } = self;
        let held = host.network().token_store.values_of(parent);
        // The rules that share the node have the same tests.
        let (Some(owner), Some(held)) = (tests.owners.first(), held) else {
            return TestOutcome::Fail;
        };
        let fields = owner.variables.fields.iter();
        let reads = fields.map(|&(it, field)| (it, Read::Held(parent, field)));
        let viewed = viewed.get_or_insert_with(Box::default);
        if !viewed.holds(reads.clone()) {
            let mut held = held.cursor();
            viewed.read(reads.collect(), |read| match read {
                Read::Held(_, field) => held.read(field).cloned(),
                _ => None,
            });
        }
        self.run_tests((owner.rule, &owner.conditions), node, parent, None)
    }

    /// Let the host evaluate tests that read what [`Viewed`] holds, one after another until
    /// one does not pass. `fact` is what a positive pattern adds to the partial match.
    fn run_tests(
        &mut self,
        (rule, conditions): (RuleId, &[u32]),
        node: NodeId,
        parent: TokenId,
        fact: Option<FactId>,
    ) -> TestOutcome {
        let Self {
            host,
            viewed: Some(viewed),
            ..
        } = self
        else {
            return TestOutcome::Fail;
        };
        for &condition_index in conditions {
            let outcome = host.test(PredicateMatch {
                rule,
                condition_index,
                node: Some(node),
                parent_token: Some(parent),
                walked: None,
                fact,
                bindings: &viewed.values,
            });
            if !outcome.passed() {
                return outcome;
            }
        }
        TestOutcome::Pass
    }

    /// What a join binds of a match, as far as its own tests, which have just been
    /// evaluated for the match, have read it.
    pub(super) fn viewed_values(&self, join: NodeId) -> BoundValues {
        let mut values = BoundValues::new();
        let Some(BetaNode::Join {
            host_tests: Some(tests),
            bindings,
            ..
        }) = self.beta.get_node(join)
        else {
            return values;
        };
        values.resize(bindings.len(), None);
        if let (Some(owner), Some(viewed)) = (tests.owners.first(), &self.viewed) {
            for &(variable, field) in owner.variables.fields.iter() {
                if field.node == join {
                    if let Some(value) = values.get_mut(field.index as usize) {
                        *value = viewed.values.get(variable).cloned();
                    }
                }
            }
        }
        values
    }

    /// Fill in what a join binds of a match, as far as it is not there yet. Returns the
    /// memory that keeps the match and the nodes that it goes on to.
    pub(super) fn bind_values(
        &mut self,
        join: NodeId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        values: &mut BoundValues,
    ) -> Option<(BetaMemoryId, Arc<[NodeId]>)> {
        let (rete, facts) = self.host.split();
        let BetaNode::Join {
            bindings,
            sequence,
            memory,
            children,
            ..
        } = rete.beta.get_node(join)?
        else {
            return None;
        };
        let fact = &facts.get(fact_id)?.fact;
        let after = (*memory, Arc::clone(children));
        let mut places = MatchPlaces::new(lengths, sequence.as_deref(), bindings.len());
        values.resize(bindings.len(), None);
        for (value, slot) in values.iter_mut().zip(bindings.iter()) {
            if let (None, Some(slot)) = (&value, slot) {
                let place = places.find(slot);
                *value = place.and_then(|place| rete.fact_values.get(fact_id, fact, place));
            }
        }
        let address = bindings.place(None);
        let address = address.and_then(|place| values.get_mut(place as usize));
        if let Some(address) = address.filter(|address| address.is_none()) {
            let known = self.host.fact_address(fact_id);
            *address = known.map(Value::FactAddress).map(ValueRef::new);
        }
        Some(after)
    }
}

#[cfg(test)]
thread_local! {
    /// How often this thread has read values for tests.
    pub(super) static VIEWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rete::activation_order_tests::Network;
    use crate::rete::test_host::condition;
    use crate::{
        CompilableCondition, ConflictResolutionStrategy, MatchCondition, SequenceField,
        SequenceSegment, SequenceSource, StringEncoding, Symbol,
    };

    fn symbol(network: &mut Network, name: &str) -> Symbol {
        let symbol = network.symbols.intern_symbol(name, StringEncoding::Ascii);
        symbol.unwrap()
    }

    /// A test CE that reads some variables.
    fn test(index: u32, variables: Vec<Symbol>) -> CompilableCondition {
        CompilableCondition::Predicate {
            condition: MatchCondition {
                variables,
                ..condition(index)
            },
            own_join: false,
        }
    }

    /// The first variable that each test read since the last call, and how often some
    /// were copied for that.
    fn take_read(network: &mut Network) -> (Vec<Option<i64>>, usize) {
        let values = std::mem::take(&mut network.host.values).into_iter();
        let values = values.map(|value| match value? {
            Value::Integer(value) => Some(value),
            other => panic!("unexpected value {other:?}"),
        });
        (values.collect(), VIEWS.with(std::cell::Cell::take))
    }

    /// The tests of rules that differ in nothing else get one copy of what they read,
    /// whichever side a match comes from.
    #[test]
    fn rules_that_differ_in_a_test_ce_read_a_match_once() {
        const RULES: usize = 20;
        // The condition that comes last, and what matches it.
        for (last, facts) in [
            (0, &["item"][..]),
            (1, &["limit", "item"]),
            (1, &["item", "limit"]),
        ] {
            let mut network = Network::new(ConflictResolutionStrategy::Depth);
            let x = symbol(&mut network, "x");
            let item = network.pattern("item", true);
            let limit = network.pattern("limit", false);
            let patterns = [item, limit].map(CompilableCondition::Pattern);
            for rule in 1..=20 {
                let mut conditions = patterns[..=last].to_vec();
                conditions.push(test(rule, vec![x]));
                network.install_conditions(rule, &conditions);
                if rule % 2 == 0 {
                    network.host.failing.push((RuleId(rule), rule));
                }
            }
            for (place, relation) in facts.iter().enumerate() {
                take_read(&mut network);
                network.assert(relation, &[7]);
                let read = (vec![Some(7); RULES], 1);
                let expected = if place == last { read } else { (vec![], 0) };
                assert_eq!(take_read(&mut network), expected, "{facts:?}");
            }
            assert_eq!(network.rules().len(), RULES / 2);
        }
    }

    /// Whatever a join's own tests have read, and in which order, a match gets all values
    /// that the join binds, each at its place.
    #[test]
    fn a_match_binds_values_that_its_tests_have_read_or_not() {
        let mut network = Network::new(ConflictResolutionStrategy::Depth);
        let names = ["a", "b", "c", "d"].map(|name| symbol(&mut network, name));
        let mut item = network.pattern("item", false);
        item.variable_slots = (0..).map(SlotIndex::Ordered).zip(names).collect();
        // `(item ?a ?b ?c $?d)`
        let mut fields = vec![SequenceField::Single; 3];
        fields.push(SequenceField::Multi);
        item.sequence = Some(SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields,
            }],
            tests: vec![],
        });
        let [a, b, c, d] = names;
        let reads = [vec![], vec![c], vec![d, b], vec![d, c, b, a]];
        for (rule, read) in (1..).zip(reads.clone()) {
            let item = CompilableCondition::Pattern(item.clone());
            network.install_conditions(rule, &[item, test(rule, read)]);
        }
        network.assert("item", &[1, 2, 3, 4, 5]);
        let store = &network.host.rete.token_store;
        let bound: Vec<_> = store
            .tokens
            .values()
            .filter(|token| token.fact.is_some())
            .map(|token| {
                let values = token.values.iter();
                let values = values.map(|value| match &**value.as_ref().unwrap() {
                    Value::Integer(value) => vec![*value],
                    Value::Multifield(values) => values
                        .as_slice()
                        .iter()
                        .map(|value| match value {
                            Value::Integer(value) => *value,
                            other => panic!("unexpected value {other:?}"),
                        })
                        .collect(),
                    other => panic!("unexpected value {other:?}"),
                });
                values.collect::<Vec<_>>()
            })
            .collect();
        let expected = vec![vec![1], vec![2], vec![3], vec![4, 5]];
        assert_eq!(bound, vec![expected; reads.len()]);
    }

    /// Nodes that a match enters one after another read what their own rule wants.
    #[test]
    fn tests_read_the_variables_of_their_own_rule_and_match() {
        let mut network = Network::new(ConflictResolutionStrategy::Depth);
        let [x, y] = ["x", "y"].map(|name| symbol(&mut network, name));
        let limit = CompilableCondition::Pattern(network.pattern("limit", true));
        for rule in 0..6 {
            // `(item ?y ?)` or `(item ? ?y)`
            let mut item = network.pattern("item", false);
            let slot = SlotIndex::Ordered(rule as usize % 2);
            item.variable_slots = vec![(slot, y)];
            let variable = if rule % 3 == 2 { x } else { y };
            let test = test(rule, vec![variable]);
            network.install_conditions(
                rule,
                &[limit.clone(), CompilableCondition::Pattern(item), test],
            );
        }
        network.assert("limit", &[1]);
        network.assert("limit", &[2]);
        // The newest rule and the newest limit come first. A rule numbers the variable of
        // its first condition with 0, and one test in three reads that.
        network.host.values.clear();
        network.assert("item", &[3, 4]);
        let values = network.host.values.iter();
        let read: Vec<_> = values.map(|value| value.as_ref().map(|_| ())).collect();
        let [none, some] = [None, Some(())];
        assert_eq!(
            read,
            [some, some, none, none, none, none, some, some, none, none, none, none]
        );
        let limits = network.host.values.iter().flatten();
        let limits: Vec<_> = limits
            .map(|value| match value {
                Value::Integer(value) => *value,
                other => panic!("unexpected value {other:?}"),
            })
            .collect();
        assert_eq!(limits, [2, 1, 2, 1]);
    }
}
