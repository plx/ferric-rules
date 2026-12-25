//! Comparisons that several nodes have in common.
//!
//! As in CLIPS, a test CE belongs to the join of the pattern before it, so rules that
//! differ only in one have a node each. CLIPS then compares a new fact with every partial
//! match once for each of these nodes. Here, nodes with the same parent that compare a
//! pattern in the same way find each other's result, unless there is little to compare.
//! That includes the splits of a fact that match, which take a search if the pattern has
//! several multifields.
//!
//! That is possible because nothing they compare changes in between. The nodes that a
//! match enters in one turn come newest first, and what follows from a match concerns
//! only nodes with a greater number, so not the memory before the older ones. Facts do
//! not change while the network works.

use std::sync::Arc;

use rustc_hash::FxHashMap as HashMap;
use smallvec::SmallVec;

use super::search::{Candidates, SearchNode};
use super::{
    check_join, check_split_join, first_split, indexable_tests, indexed_parent_tokens,
    AlphaMemoryId, BetaNode, Fact, FactId, HeldValues, JoinTest, MatchHost, NetworkDrive, NodeId,
    PatternNodeId, Place, SequencePattern, SplitLengths, SplitMatches, TestOutcome, TokenId,
    TokenStore, Value,
};

/// How a node compares a fact with a partial match without the host.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Comparisons {
    tests: Arc<[JoinTest]>,
    sequence: Option<Arc<SequencePattern>>,
}

/// A partial match with the outcome of the comparisons.
#[derive(Clone, Copy)]
pub(super) struct ComparedMatch {
    pub(super) token: TokenId,
    pub(super) outcome: TestOutcome,
    /// The place of its split in [`ComparedMatches::splits`].
    split: u32,
}

/// The partial matches for which the comparisons have not failed.
#[derive(Clone, Default)]
pub(super) struct ComparedMatches {
    pub(super) matches: SmallVec<[ComparedMatch; 8]>,
    /// If the fact can be split in several ways, the first one that matches each of them.
    splits: Option<Arc<[SplitLengths]>>,
}

impl ComparedMatches {
    pub(super) fn first_split(&self, found: ComparedMatch) -> Option<SplitLengths> {
        self.splits.as_ref()?.get(found.split as usize).cloned()
    }
}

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
    /// Those that did not fail.
    found: Vec<FoundFact>,
    /// How many more splits there is room for.
    room: usize,
}

/// A fact that a partial match may match.
pub(super) struct FoundFact {
    pub(super) id: FactId,
    /// The outcome of the comparisons unless it depends on the split.
    pub(super) outcome: Option<TestOutcome>,
    pub(super) splits: Option<Box<FoundSplits>>,
}

impl FoundFact {
    /// The first of its splits, if the comparisons depend on nothing else.
    pub(super) fn first_split(&self) -> Option<SplitLengths> {
        let splits = self.splits.as_ref().filter(|_| self.outcome.is_some())?;
        splits.found.first().map(|(first, _)| first.clone())
    }
}

/// The splits of a fact that a partial match may match, as far as they have been needed.
#[derive(Clone)]
pub(super) struct FoundSplits {
    /// In the order of the search, without those that failed.
    pub(super) found: SmallVec<[(SplitLengths, TestOutcome); 1]>,
    /// How many to look for next, or zero if these are all.
    pub(super) next: usize,
}

impl FoundFacts {
    /// So many splits are kept in any case. A list with more than that is no longer than
    /// the one of the tokens.
    const ROOM: usize = 1024;

    pub(super) fn new(candidates: Candidates, tokens: &TokenStore) -> Self {
        Self {
            candidates,
            found: Vec::new(),
            room: Self::ROOM + tokens.len(),
        }
    }

    /// The matches of a fact that has been found, one for each place: the fact itself, or
    /// its splits if each of them has an outcome of its own.
    pub(super) fn match_of(
        &self,
        fact: usize,
        place: usize,
    ) -> Option<(Option<SplitLengths>, TestOutcome)> {
        let fact = self.found.get(fact)?;
        if let Some(outcome) = fact.outcome {
            return (place == 0).then_some((None, outcome));
        }
        let (lengths, outcome) = fact.splits.as_ref()?.found.get(place)?;
        Some((Some(lengths.clone()), *outcome))
    }

    /// A split of a fact that has been found, with the outcome. If there may be more than
    /// have been looked for, the last of these and how many to look for next.
    fn split(
        &self,
        fact: usize,
        place: usize,
    ) -> Option<Result<(SplitLengths, TestOutcome), (SplitLengths, usize)>> {
        let splits = self.found.get(fact)?.splits.as_ref()?;
        if let Some(split) = splits.found.get(place) {
            return Some(Ok(split.clone()));
        }
        let (last, _) = splits.found.last().filter(|_| splits.next > 0)?;
        Some(Err((last.clone(), splits.next)))
    }

    fn add_splits(&mut self, fact: usize, further: SplitMatches) {
        self.room -= further.matches.len();
        if let Some(splits) = self.found.get_mut(fact).and_then(|it| it.splits.as_mut()) {
            let further_matches = further.matches.into_iter();
            splits
                .found
                .extend(further_matches.map(|it| (it, TestOutcome::Pass)));
            splits.next = further.next;
        }
    }
}

/// What the search for further splits of the arriving fact has found last for a partial
/// match. Nodes with the same comparisons take turns for each split, so they ask for the
/// same splits before one of them goes on.
pub(super) struct FurtherSplits {
    pub(super) after: SplitLengths,
    pub(super) splits: SplitMatches,
}

pub(super) type FurtherKey = (TokenId, AlphaMemoryId, PatternNodeId, Comparisons);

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

/// How many comparisons take about as long as to find those of another node. A pattern with
/// multifields takes a view of the fact for each split, or a search for one.
fn least_to_share(sequence: Option<&Arc<SequencePattern>>) -> usize {
    if sequence.is_some() {
        1
    } else {
        4
    }
}

/// The [place](NetworkDrive::first_match_place) of the first match of a retracted fact
/// with each partial match that it blocks or supports. An error can count at a negative
/// node where it does not at an exists node.
#[derive(Default)]
pub(super) struct FirstPlaces(HashMap<(TokenId, bool, AlphaMemoryId, Comparisons), Place>);

impl FirstPlaces {
    pub(super) fn of<H: MatchHost>(
        &mut self,
        drive: &NetworkDrive<H>,
        node: NodeId,
        parent: TokenId,
        fact: &Fact,
    ) -> Place {
        let (negative, alpha_memory, tests, sequence) = match drive.beta.get_node(node) {
            Some(BetaNode::Negative {
                alpha_memory,
                tests,
                sequence,
                ..
            }) => (true, alpha_memory, tests, sequence),
            Some(BetaNode::Exists {
                alpha_memory,
                tests,
                sequence,
                ..
            }) => (false, alpha_memory, tests, sequence),
            _ => return Place::new(),
        };
        let comparisons = Comparisons {
            tests: Arc::clone(tests),
            sequence: sequence.clone(),
        };
        let key = (parent, negative, *alpha_memory, comparisons);
        let find = || drive.first_match_place(node, parent, fact);
        self.0.entry(key).or_insert_with(find).clone()
    }
}

impl<H: MatchHost> NetworkDrive<H> {
    /// Compare a fact, or one split of it, with the partial matches on the left of a
    /// pattern node, and return those that may match: newest first unless the node was
    /// [added later](crate::beta::LateOrder). Without `lengths`, a partial match of a
    /// pattern that splits the fact comes with the first split that matches it.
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
            return ComparedMatches::default();
        };
        let memory = self.find_memory_for_node(*parent);
        let Some(memory) = memory.and_then(|memory| self.beta.get_memory(memory)) else {
            return ComparedMatches::default();
        };
        let fact = &entry.fact;
        let index_tests = indexable_tests(tests, sequence.as_deref());
        let indexed = indexed_parent_tokens(memory, index_tests, fact);
        let count = indexed.map_or(memory.len(), <[_]>::len);
        if count == 0 {
            return ComparedMatches::default();
        }
        let lengths = lengths.zip(sequence.as_ref());
        let compare = || {
            let split = lengths.map(|(lengths, plan)| plan.project(fact, lengths));
            // Newest first.
            let all = indexed.is_none().then(|| memory.iter());
            let indexed = indexed.into_iter().flatten().rev().copied();
            let tokens = indexed.chain(all.into_iter().flatten());
            let mut splits = Vec::new();
            let compared = |token| {
                let held = self.token_store.values_for_tests(token)?;
                let outcome = match (&split, sequence) {
                    (Some(split), _) => check_split_join(split.as_ref()?, &held, tests),
                    (None, Some(plan)) => {
                        splits.push(first_split(fact, &held, tests, plan)?);
                        TestOutcome::Pass
                    }
                    (None, None) => check_join(fact, &held, tests),
                };
                let split = splits.len().saturating_sub(1).try_into().ok()?;
                (outcome != TestOutcome::Fail).then_some(ComparedMatch {
                    token,
                    outcome,
                    split,
                })
            };
            let matches = tokens.filter_map(compared).collect();
            ComparedMatches {
                matches,
                splits: (!splits.is_empty()).then(|| splits.into()),
            }
        };
        // An index has answered the only test, or there is none.
        let certain = sequence.is_none() && tests.len() == usize::from(indexed.is_some());
        let least = least_to_share(sequence.as_ref());
        let worth_sharing = count >= least && !certain;
        let mut compared = match turned.filter(|_| worth_sharing) {
            Some(Turned(known)) => {
                let comparisons = Comparisons {
                    tests: Arc::clone(tests),
                    sequence: sequence.clone(),
                };
                let key = (*parent, lengths.is_some(), comparisons);
                let known = known.get_or_insert_with(Box::default);
                known.entry(key).or_insert_with(compare).clone()
            }
            None => compare(),
        };
        let birth = |it: ComparedMatch| self.token_store.birth(it.token);
        compared.matches = memory.arrange((node, false), compared.matches, birth);
        compared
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
        // One fact can take a long search on its own.
        let least = least_to_share(sequence.as_ref());
        if self.alpha.get_memory(*alpha_memory)?.len() < least {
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
        if candidates.count < least {
            return None;
        }
        let comparisons = Comparisons {
            tests: Arc::clone(tests),
            sequence: sequence.clone(),
        };
        let known = known.get_or_insert_with(Box::default);
        let known = known.entry((*alpha_memory, *pattern, comparisons));
        Some(known.or_insert_with(|| FoundFacts::new(candidates, &self.token_store)))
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
        if siblings < 2 || count < least_to_share(sequence.as_ref()) {
            return None;
        }
        let comparisons = Comparisons {
            tests: Arc::clone(tests),
            sequence: sequence.clone(),
        };
        Some((parent, *alpha_memory, comparisons))
    }

    /// The fact at a place among those that a partial match may match, oldest first.
    pub(super) fn found_fact<'f>(
        &self,
        node: NodeId,
        parent: TokenId,
        facts: &'f mut FoundFacts,
        place: usize,
    ) -> Option<&'f FoundFact> {
        while facts.found.len() <= place {
            let next = self.next_candidate(node, parent, &mut facts.candidates)?;
            facts.found.push(next);
        }
        facts.found.get(place)
    }

    /// Join a partial match with the splits of a fact that has been found at a place.
    pub(super) fn join_found_splits(
        &mut self,
        node: NodeId,
        parent: TokenId,
        facts: &mut FoundFacts,
        place: usize,
    ) {
        let mut next = 0;
        while let (Some(fact), Some(split)) = (facts.found.get(place), facts.split(place, next)) {
            let fact_id = fact.id;
            match split {
                Ok((lengths, outcome)) => {
                    self.join_compared(node, parent, fact_id, Some(&lengths), outcome);
                    next += 1;
                }
                Err((last, size)) => {
                    let further = self.next_splits(node, parent, fact_id, &last, size);
                    if facts.room < further.matches.len() {
                        self.propagate_splits(node, parent, fact_id, None, further);
                        return;
                    }
                    facts.add_splits(place, further);
                }
            }
        }
    }

    /// Like [`Self::offer_splits`], for the splits of a fact that has been found at a place.
    pub(super) fn offer_found_splits(
        &mut self,
        node: SearchNode,
        parent: TokenId,
        facts: &mut FoundFacts,
        place: usize,
    ) {
        let mut next = 0;
        while let (Some(fact), Some(split)) = (facts.found.get(place), facts.split(place, next)) {
            let fact_id = fact.id;
            match split {
                Ok((_, outcome)) => {
                    if !self.offer(node, parent, fact_id, None, outcome) {
                        return;
                    }
                    next += 1;
                }
                Err((last, size)) => {
                    let further = self.next_splits(node.id, parent, fact_id, &last, size);
                    if facts.room < further.matches.len() {
                        if let Some(first) = further.matches.into_iter().next() {
                            self.offer_splits(node, parent, fact_id, first, None);
                        }
                        return;
                    }
                    facts.add_splits(place, further);
                }
            }
        }
    }

    /// What [`Self::next_splits`] has found for another node with the same comparisons as
    /// the last splits of the arriving fact, and how to remember that for further nodes.
    pub(super) fn further_splits(
        &self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        after: &[usize],
    ) -> Option<(FurtherKey, Option<SplitMatches>)> {
        let (BetaNode::Join {
            parent: before,
            alpha_memory,
            pattern,
            tests,
            sequence,
            ..
        }
        | BetaNode::Negative {
            parent: before,
            alpha_memory,
            pattern,
            tests,
            sequence,
            ..
        }
        | BetaNode::Exists {
            parent: before,
            alpha_memory,
            pattern,
            tests,
            sequence,
            ..
        }) = self.beta.get_node(node)?
        else {
            return None;
        };
        let arriving = self.arrival_at(*pattern, fact_id)?;
        if self.beta.get_node(*before)?.child_nodes()?.len() < 2 {
            return None;
        }
        let comparisons = Comparisons {
            tests: Arc::clone(tests),
            sequence: sequence.clone(),
        };
        let key = (parent, *alpha_memory, *pattern, comparisons);
        let known = arriving.further.get(&key);
        let known = known.filter(|known| known.after[..] == *after);
        let known = known.map(|known| known.splits.clone());
        Some((key, known))
    }
}

#[cfg(test)]
thread_local! {
    /// How many comparisons this thread has made.
    pub(super) static COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many places of matches it has found.
    pub(super) static PLACES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rete::activation_order_tests::Network;
    use crate::rete::test_host::{condition, TestHost};
    use crate::{
        AlphaEntryType, Comparison, ComparisonOp, CompilableCondition, CompilablePattern,
        ConflictResolutionStrategy, FactBase, JoinTestType, ReteCompiler, RuleId, Salience,
        SlotIndex, StringEncoding, Symbol, SymbolTable, Value,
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

    /// Matches of an arriving fact wait for their turn at each node, but the place of a
    /// further one is found once for all nodes that compare alike.
    #[test]
    fn rules_that_differ_in_a_test_ce_find_a_place_once() {
        let places = |rules: u32, times: usize| {
            let mut network = Network::new(ConflictResolutionStrategy::Depth);
            let limit = CompilableCondition::Pattern(network.pattern("limit", true));
            let list = CompilableCondition::Pattern(network.any_item(None));
            for rule in 1..=rules {
                let test = CompilableCondition::Predicate {
                    condition: condition(rule),
                    own_join: false,
                };
                network.install_conditions(rule, &[limit.clone(), list.clone(), test]);
            }
            network.assert("limit", &[1]);
            let before = PLACES.with(std::cell::Cell::get);
            network.assert("item", &vec![1; times]);
            let all = usize::try_from(rules).unwrap() * times;
            assert_eq!(network.host.rete.agenda.len(), all);
            PLACES.with(std::cell::Cell::get) - before
        };
        let further = |rules| places(rules, 50) - places(rules, 1);
        assert_eq!(further(RULES), further(1));
        assert_eq!(further(1), 49);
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

    /// A test CE behind a condition that fails is evaluated for the next split of the
    /// fact, but not if that cannot make a difference.
    #[test]
    fn a_test_ce_that_cannot_change_is_evaluated_once_for_a_fact() {
        let fields: Vec<i64> = (0..20).collect();
        for kind in [Kind::Negative, Kind::Exists] {
            for (fixed, expected) in [(false, 20), (true, 1)] {
                let mut network = Network::new(ConflictResolutionStrategy::Depth);
                let limit = network.pattern("limit", false);
                let mut list = network.any_item(None);
                list.variable_slots.clear();
                list.negated = kind == Kind::Negative;
                list.exists = kind == Kind::Exists;
                let test = CompilableCondition::Predicate {
                    condition: condition(1),
                    own_join: false,
                };
                let patterns = [limit, list].map(CompilableCondition::Pattern);
                let conditions: Vec<_> = patterns.into_iter().chain([test]).collect();
                network.install_conditions(1, &conditions);
                network.host.failing.push((RuleId(1), 1));
                if fixed {
                    network.host.fixed.push((RuleId(1), 1));
                }
                network.assert("limit", &[0]);
                network.host.take_tested();
                network.assert("item", &fields);
                assert_eq!(network.host.take_tested().len(), expected, "{kind:?}");
            }
        }
    }

    /// The search for the splits of a fact that match a partial match is shared as well,
    /// also if there is only one fact or partial match, since the fact can be long. That
    /// includes further splits for the case that the test CEs fail.
    #[test]
    fn rules_that_differ_in_a_test_ce_split_a_fact_once() {
        const LIMITS: i64 = 40;

        // The comparisons of all changes, and what they lead to for each rule: matches and
        // evaluations of its test CE.
        let run = |kind: Kind, fail: bool, rules: u32, limits: &[i64], lists: usize| {
            let mut network = Network::new(ConflictResolutionStrategy::Depth);
            let limit = CompilableCondition::Pattern(network.pattern("limit", true));
            let mut list = network.any_item(None);
            list.negated = kind == Kind::Negative;
            list.exists = kind == Kind::Exists;
            let list = CompilableCondition::Pattern(list);
            for rule in 1..=rules {
                let test = CompilableCondition::Predicate {
                    condition: condition(rule),
                    own_join: false,
                };
                network.install_conditions(rule, &[limit.clone(), list.clone(), test]);
                if fail {
                    network.host.failing.push((RuleId(rule), rule));
                }
            }
            // Each limit is in the list twice.
            let fields: Vec<i64> = (0..LIMITS).chain(0..LIMITS).collect();
            let mut counts = Vec::new();
            let mut change = |change: &mut dyn FnMut(&mut Network) -> FactId| {
                let mut fact = None;
                let count = comparisons(|| fact = Some(change(&mut network)));
                let of_rule = |all: usize| {
                    let rules = usize::try_from(rules).unwrap();
                    assert_eq!(all % rules, 0);
                    all / rules
                };
                let matches = of_rule(network.host.rete.agenda.len());
                let tested = of_rule(network.host.take_tested().len());
                counts.push((count, matches, tested));
                fact.unwrap()
            };
            for &limit in limits {
                change(&mut |network| network.assert("limit", &[limit]));
            }
            let mut asserted = Vec::new();
            for _ in 0..lists {
                asserted.push(change(&mut |network| network.assert("item", &fields)));
            }
            for limit in LIMITS - 2..LIMITS {
                change(&mut |network| network.assert("limit", &[limit]));
            }
            for list in asserted {
                change(&mut |network| {
                    network.retract(list);
                    list
                });
            }
            counts
        };
        let all: Vec<_> = (0..LIMITS - 2).collect();
        for kind in [Kind::Join, Kind::Negative, Kind::Exists] {
            for fail in [false, true] {
                for (limits, lists) in [(&all[..], 1), (&all[..2], 20)] {
                    let one = run(kind, fail, 1, limits, lists);
                    assert!(one.iter().any(|it| it.0 > 0), "{kind:?}");
                    // Each limit matches each list in two ways.
                    let tested = one[limits.len()].2;
                    let ways = if fail || kind == Kind::Join { 2 } else { 1 };
                    assert_eq!(tested, ways * limits.len(), "{kind:?}");
                    assert_eq!(run(kind, fail, RULES, limits, lists), one, "{kind:?}");
                }
            }
        }
    }
}
