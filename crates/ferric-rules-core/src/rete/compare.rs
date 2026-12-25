//! Comparisons that several nodes have in common.
//!
//! As in CLIPS, a test CE belongs to the join of the pattern before it, so rules that
//! differ only in one have a node each. CLIPS then compares a new fact with every partial
//! match once for each of these nodes. Here, nodes with the same parent that compare a
//! pattern in the same way find each other's result, unless there is little to compare.
//!
//! That is possible because nothing they compare changes in between. The nodes that a
//! match enters in one turn come newest first, and what follows from a match concerns
//! only nodes with a greater number, so not the memory before the older ones. Facts do
//! not change while the network works.

use std::sync::Arc;

use rustc_hash::FxHashMap as HashMap;
use smallvec::SmallVec;

use super::search::Candidates;
use super::{
    any_split_matches, check_join, check_split_join, indexable_tests, indexed_parent_tokens,
    AlphaMemoryId, BetaNode, FactId, HeldValues, JoinTest, MatchHost, NetworkDrive, NodeId,
    PatternNodeId, SequencePattern, SplitLengths, TestOutcome, TokenId, Value,
    INDEX_SCAN_THRESHOLD,
};

/// How a node compares a fact with a partial match without the host.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Comparisons {
    tests: Arc<[JoinTest]>,
    sequence: Option<Arc<SequencePattern>>,
}

/// Partial matches with the outcome of the comparisons, without those that failed.
pub(super) type ComparedMatches = SmallVec<[(TokenId, TestOutcome); 8]>;

/// The node before those that compare a match, and whether the match is one split of its
/// fact.
type TurnKey = (NodeId, bool, Comparisons);

/// How one match of a pattern compares with the partial matches of the nodes that it
/// enters in one turn.
#[derive(Default)]
pub(super) struct Turned(Option<Box<HashMap<TurnKey, ComparedMatches>>>);

/// The facts that nodes below one partial match have found for it so far, and where to
/// go on.
pub(super) struct FoundFacts {
    candidates: Candidates,
    /// Those that did not fail, with the outcome unless it depends on the split.
    found: Vec<(FactId, Option<TestOutcome>)>,
}

impl FoundFacts {
    pub(super) fn new(candidates: Candidates) -> Self {
        Self {
            candidates,
            found: Vec::new(),
        }
    }
}

type EntryKey = (AlphaMemoryId, PatternNodeId, Comparisons);

/// The facts that each node below one partial match may match.
#[derive(Default)]
pub(super) struct Entered(Option<Box<HashMap<EntryKey, FoundFacts>>>);

pub(super) type ReplacementKey = (TokenId, AlphaMemoryId, Comparisons);

/// Like [`Entered`], for each partial match whose blocking or supporting fact is being
/// retracted.
#[derive(Default)]
pub(super) struct Replacing(HashMap<ReplacementKey, FoundFacts>);

impl Replacing {
    pub(super) fn take(&mut self, key: &ReplacementKey) -> Option<FoundFacts> {
        self.0.remove(key)
    }

    pub(super) fn put(&mut self, key: ReplacementKey, facts: FoundFacts) {
        self.0.insert(key, facts);
    }
}

impl<H: MatchHost> NetworkDrive<H> {
    /// Compare a fact, or one split of it, with the partial matches on the left of a
    /// pattern node, and return those that may match: newest first unless the node was
    /// [added later](crate::beta::LateOrder). Without `lengths`, a pattern that splits the
    /// fact only counts whether some split matches.
    pub(super) fn compare_matches(
        &self,
        node: NodeId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        turned: Option<&mut Turned>,
    ) -> ComparedMatches {
        let (
            Some(
                BetaNode::Join {
                    parent,
                    tests,
                    sequence,
                    ..
                }
                | BetaNode::Negative {
                    parent,
                    tests,
                    sequence,
                    ..
                }
                | BetaNode::Exists {
                    parent,
                    tests,
                    sequence,
                    ..
                },
            ),
            Some(entry),
        ) = (self.beta.get_node(node), self.host.facts().get(fact_id))
        else {
            return ComparedMatches::new();
        };
        let memory = self.find_memory_for_node(*parent);
        let Some(memory) = memory.and_then(|memory| self.beta.get_memory(memory)) else {
            return ComparedMatches::new();
        };
        let fact = &entry.fact;
        let split = match (sequence, lengths) {
            (Some(sequence), Some(lengths)) => match sequence.project(fact, lengths) {
                None => return ComparedMatches::new(),
                split => split,
            },
            _ => None,
        };
        let index_tests = indexable_tests(tests, sequence.as_deref());
        let indexed = indexed_parent_tokens(memory, index_tests, fact);
        let count = indexed.map_or(memory.len(), <[_]>::len);
        let compare = || {
            // Newest first.
            let all = indexed.is_none().then(|| memory.iter());
            let indexed = indexed.into_iter().flatten().rev().copied();
            let tokens = indexed.chain(all.into_iter().flatten());
            let outcome = |token| {
                let held = self.token_store.values_for_tests(token)?;
                let outcome = match (&split, sequence) {
                    (Some(split), _) => check_split_join(split, &held, tests),
                    (None, Some(plan)) => any_split_matches(fact, &held, tests, plan).into(),
                    (None, None) => check_join(fact, &held, tests),
                };
                (outcome != TestOutcome::Fail).then_some((token, outcome))
            };
            tokens.filter_map(outcome).collect::<ComparedMatches>()
        };
        // An index has answered the only test, or there is none.
        let certain = sequence.is_none() && tests.len() == usize::from(indexed.is_some());
        let compared = match turned.filter(|_| count >= INDEX_SCAN_THRESHOLD && !certain) {
            Some(Turned(known)) => {
                let comparisons = Comparisons {
                    tests: Arc::clone(tests),
                    sequence: sequence.clone(),
                };
                let key = (*parent, split.is_some(), comparisons);
                let known = known.get_or_insert_with(Box::default);
                known.entry(key).or_insert_with(compare).clone()
            }
            None => compare(),
        };
        let birth = |(token, _)| self.token_store.birth(token);
        memory.arrange((node, false), compared, birth)
    }

    /// What the nodes before this one have found for a partial match with the same
    /// comparisons, if it is worth sharing.
    pub(super) fn facts_in_common<'e>(
        &self,
        node: NodeId,
        parent: TokenId,
        entered: Option<&'e mut Entered>,
    ) -> Option<&'e mut FoundFacts> {
        let Entered(known) = entered?;
        let (BetaNode::Join {
            alpha_memory,
            pattern,
            tests,
            sequence,
            ..
        }
        | BetaNode::Negative {
            alpha_memory,
            pattern,
            tests,
            sequence,
            ..
        }
        | BetaNode::Exists {
            alpha_memory,
            pattern,
            tests,
            sequence,
            ..
        }) = self.beta.get_node(node)?
        else {
            return None;
        };
        if self.alpha.get_memory(*alpha_memory)?.len() < INDEX_SCAN_THRESHOLD {
            return None;
        }
        // An index cannot find a multifield.
        let held = self.token_store.values_of(parent)?;
        let is_atom = |field| {
            let value = held.held(field);
            value.is_some_and(|value| !matches!(**value, Value::Multifield(_)))
        };
        let mut index_tests = indexable_tests(tests, sequence.as_deref());
        let indexed = index_tests.next().is_some_and(|(_, field)| is_atom(field));
        if sequence.is_none() && tests.len() == usize::from(indexed) {
            return None;
        }
        let candidates = self.candidates(node, parent, None)?;
        if candidates.count < INDEX_SCAN_THRESHOLD {
            return None;
        }
        let comparisons = Comparisons {
            tests: Arc::clone(tests),
            sequence: sequence.clone(),
        };
        let known = known.get_or_insert_with(Box::default);
        let known = known.entry((*alpha_memory, *pattern, comparisons));
        Some(known.or_insert_with(|| FoundFacts::new(candidates)))
    }

    /// What tells which nodes look for the same facts to replace a retracted one, if there
    /// can be several nodes and enough to compare.
    pub(super) fn replacement_key(&self, node: NodeId, parent: TokenId) -> Option<ReplacementKey> {
        let (BetaNode::Negative {
            parent: before,
            alpha_memory,
            tests,
            sequence,
            ..
        }
        | BetaNode::Exists {
            parent: before,
            alpha_memory,
            tests,
            sequence,
            ..
        }) = self.beta.get_node(node)?
        else {
            return None;
        };
        let siblings = self.beta.get_node(*before)?.child_nodes()?.len();
        let count = self.alpha.get_memory(*alpha_memory)?.len();
        if siblings < 2 || count < INDEX_SCAN_THRESHOLD {
            return None;
        }
        let comparisons = Comparisons {
            tests: Arc::clone(tests),
            sequence: sequence.clone(),
        };
        Some((parent, *alpha_memory, comparisons))
    }

    /// The fact at a place among those that a partial match may match, oldest first.
    pub(super) fn found_fact(
        &self,
        node: NodeId,
        parent: TokenId,
        facts: &mut FoundFacts,
        place: usize,
    ) -> Option<(FactId, Option<TestOutcome>)> {
        while facts.found.len() <= place {
            let next = self.next_candidate(node, parent, &mut facts.candidates)?;
            facts.found.push(next);
        }
        Some(facts.found[place])
    }
}

#[cfg(test)]
thread_local! {
    /// How many comparisons this thread has made.
    pub(super) static COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rete::test_host::{condition, TestHost};
    use crate::{
        AlphaEntryType, Comparison, ComparisonOp, CompilableCondition, CompilablePattern, FactBase,
        JoinTestType, ReteCompiler, RuleId, Salience, SlotIndex, StringEncoding, Symbol,
        SymbolTable, Value,
    };

    const RULES: u32 = 30;
    const FACTS: u32 = 100;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Kind {
        Join,
        Negative,
        Exists,
    }

    /// Rules `(limit ?x) (item ?y&:(> ?y ?x)) (test ...)`, or with the second pattern
    /// negated or existential, that differ only in the test CE. The one in each odd rule
    /// fails.
    struct Siblings {
        host: TestHost,
        limit: Symbol,
        item: Symbol,
    }

    impl Siblings {
        fn new(kind: Kind) -> Self {
            let mut symbols = SymbolTable::new();
            let mut intern = |name| symbols.intern_symbol(name, StringEncoding::Ascii).unwrap();
            let [limit, item, x, y] = ["limit", "item", "x", "y"].map(&mut intern);
            let pattern = |relation, variable| CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(relation),
                constant_tests: vec![],
                variable_slots: vec![(SlotIndex::Ordered(0), variable)],
                negated_variable_slots: vec![],
                join_key: None,
                negated: false,
                exists: false,
                path: None,
                walk: None,
                conditions: vec![],
            };
            let greater = JoinTestType::Compare(Comparison::new(ComparisonOp::GreaterThan, 0, 0));
            let mut second = pattern(item, y);
            second.negated_variable_slots = vec![(SlotIndex::Ordered(0), x, greater)];
            second.negated = kind == Kind::Negative;
            second.exists = kind == Kind::Exists;
            let mut host = TestHost::default();
            let mut compiler = ReteCompiler::new();
            for rule in 1..=RULES {
                let conditions = [
                    CompilableCondition::Pattern(pattern(limit, x)),
                    CompilableCondition::Pattern(second.clone()),
                    CompilableCondition::Predicate {
                        condition: condition(rule),
                        own_join: false,
                    },
                ];
                if rule % 2 == 1 {
                    host.failing.push((RuleId(rule), rule));
                }
                let plan = compiler.plan_conditions(Salience::DEFAULT, conditions.into());
                let (_, priming) = compiler.build_condition_plan(
                    &mut host.rete,
                    &FactBase::new(),
                    RuleId(rule),
                    plan.unwrap(),
                );
                host.drive().prime_rule(&priming);
            }
            Self { host, limit, item }
        }

        fn add(&mut self, relation: Symbol, value: i64) -> FactId {
            let fields = smallvec::smallvec![Value::Integer(value)];
            self.host.facts.assert_ordered(relation, fields)
        }

        fn assert(&mut self, relation: Symbol, value: i64) -> FactId {
            let fact = self.add(relation, value);
            self.host.assert(fact);
            fact
        }
    }

    /// The comparisons that a change takes.
    fn comparisons(change: impl FnOnce()) -> usize {
        let before = COMPARISONS.with(std::cell::Cell::get);
        change();
        COMPARISONS.with(std::cell::Cell::get) - before
    }

    /// Whichever side a match comes from, what the rules have in common is compared once
    /// for all of them, and not once for each.
    #[test]
    fn rules_that_differ_in_a_test_ce_compare_a_match_once() {
        let [once, passing] = [FACTS, RULES / 2].map(|it| usize::try_from(it).unwrap());
        let last = i64::from(FACTS) - 1;
        for kind in [Kind::Join, Kind::Negative, Kind::Exists] {
            // A new item against many limits, of which it exceeds two.
            let mut siblings = Siblings::new(kind);
            for limit in 0..=last {
                siblings.assert(siblings.limit, limit);
            }
            let agenda = |siblings: &Siblings| siblings.host.rete.agenda.len();
            let free = if kind == Kind::Negative {
                once * passing
            } else {
                0
            };
            assert_eq!(agenda(&siblings), free, "{kind:?}");
            let item = siblings.add(siblings.item, 2);
            let count = comparisons(|| drop(siblings.host.drive().assert_fact(item)));
            assert_eq!(count, once, "{kind:?}");
            let matched = 2 * passing;
            let expected = if kind == Kind::Negative {
                free - matched
            } else {
                matched
            };
            assert_eq!(agenda(&siblings), expected, "{kind:?}");

            // A new limit against many items, of which two exceed it.
            let mut siblings = Siblings::new(kind);
            for item in (0..=last).rev() {
                siblings.assert(siblings.item, item);
            }
            let limit = siblings.add(siblings.limit, last - 2);
            let count = comparisons(|| drop(siblings.host.drive().assert_fact(limit)));
            assert!(count <= once, "{kind:?}: {count}");
            let expected = match kind {
                Kind::Join => 2 * passing,
                Kind::Negative => 0,
                Kind::Exists => passing,
            };
            assert_eq!(agenda(&siblings), expected, "{kind:?}");
            if kind == Kind::Join {
                continue;
            }
            // The item that decides goes, and the last one takes its place.
            let first = siblings.host.facts.iter().find(|(_, entry)| {
                let crate::Fact::Ordered(fact) = &entry.fact else {
                    return false;
                };
                matches!(fact.fields[0], Value::Integer(value) if value == last)
            });
            let entry = siblings.host.facts.retract(first.unwrap().0).unwrap();
            let count = comparisons(|| drop(siblings.host.drive().retract_fact(&entry)));
            assert!(count <= once, "{kind:?}: {count}");
            assert_eq!(agenda(&siblings), expected, "{kind:?}");
            siblings.host.rete.debug_assert_consistency();
        }
    }
}
