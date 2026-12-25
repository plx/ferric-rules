//! Comparisons that several nodes have in common.
//!
//! As in CLIPS, a test CE belongs to the join of the pattern before it, so rules that
//! differ only in one have a node each. CLIPS then compares a new fact with every partial
//! match once for each of these nodes. Here, nodes with the same parent that compare a
//! pattern in the same way find each other's result. If there is little to compare, a node
//! only knows that of the one before it. The result includes the splits of a fact that
//! match, which take a search if the pattern has several multifields. A join that compares
//! nothing takes all that is there.
//!
//! A negative or exists node compares a partial match with nothing more once a match has
//! decided about it. What several nodes have in common is compared as long as one of them
//! needs it, and only as far.
//!
//! That is possible because nothing they compare changes in between. The nodes that a
//! match enters in one turn come newest first, and what follows from a match concerns
//! only nodes with a greater number, so not the memory before the older ones. Facts do
//! not change while the network works.

use std::hash::{BuildHasher, Hash};
use std::sync::Arc;

use rustc_hash::{FxBuildHasher, FxHashMap as HashMap};
use smallvec::SmallVec;

use super::search::{Candidates, Further, SearchNode};
use super::{
    check_join, check_split_join, first_split, indexable_tests, indexed_parent_tokens, AlphaMemory,
    AlphaMemoryId, BetaNode, Fact, FactId, HeldValues, JoinTest, MatchHost, NetworkDrive, NodeId,
    PatternNodeId, SequencePattern, SplitLengths, SplitMatches, TestOutcome, TokenId, TokenStore,
    Value,
};
use crate::match_memory::MatchMemory;

/// How a node compares a fact with a partial match without the host.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Comparisons {
    tests: Arc<[JoinTest]>,
    sequence: Option<Arc<SequencePattern>>,
}

impl Comparisons {
    fn new(tests: &Arc<[JoinTest]>, sequence: Option<&Arc<SequencePattern>>) -> Self {
        Self {
            tests: Arc::clone(tests),
            sequence: sequence.cloned(),
        }
    }

    fn are(&self, tests: &Arc<[JoinTest]>, sequence: Option<&Arc<SequencePattern>>) -> bool {
        self.tests == *tests && self.sequence.as_ref() == sequence
    }
}

/// What nodes that compare alike have in common. They mostly come one after another, so
/// what the last one has found need not be looked up.
struct Shared<K, V> {
    found: Vec<(K, V)>,
    /// The place in `found` for the last node.
    last: usize,
    /// The places by the hash of the key.
    places: HashMap<u64, SmallVec<[usize; 1]>>,
}

impl<K, V> Default for Shared<K, V> {
    fn default() -> Self {
        Self {
            found: Vec::new(),
            last: 0,
            places: HashMap::default(),
        }
    }
}

impl<K: Eq + Hash, V> Shared<K, V> {
    /// Whether the key of the last node is the wanted one.
    fn is_last(&self, wanted: impl FnOnce(&K) -> bool) -> bool {
        self.found
            .get(self.last)
            .is_some_and(|last| wanted(&last.0))
    }

    /// What the last node has found.
    fn last(&mut self) -> Option<&mut V> {
        self.found.get_mut(self.last).map(|last| &mut last.1)
    }

    /// What a node with this key has found, or finds now.
    fn find(&mut self, key: K, find: impl FnOnce(&K) -> V) -> &mut V {
        let places = self.places.entry(FxBuildHasher.hash_one(&key)).or_default();
        let known = places.iter().find(|&&place| self.found[place].0 == key);
        self.last = known.copied().unwrap_or(self.found.len());
        if self.last == self.found.len() {
            places.push(self.last);
            let found = find(&key);
            self.found.push((key, found));
        }
        &mut self.found[self.last].1
    }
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
    pub(super) fn first_split(&self, found: ComparedMatch) -> Option<&SplitLengths> {
        self.splits.as_ref()?.get(found.split as usize)
    }
}

/// The node before those that compare a match, and whether the match is one split of its
/// fact.
type TurnKey = (NodeId, bool, Comparisons);

type NodesAlike = HashMap<TurnKey, SmallVec<[NodeId; 4]>>;

/// How one match of a pattern compares with the partial matches of the nodes that it
/// enters in one turn.
pub(super) struct Turned {
    /// Whether there are several nodes.
    shared: bool,
    known: Shared<TurnKey, ComparedMatches>,
    /// The nodes with each key, once one of them does not need all partial matches.
    alike: NodesAlike,
    /// What the last node has found if there was so little to compare that it is only good
    /// for the next one. Without a key, there is none, or the next one can need more.
    little: Option<(Option<TurnKey>, ComparedMatches)>,
    /// The same as the last node sees it in an order of its own.
    own: ComparedMatches,
    /// The [only match](NetworkDrive::only_match) of the last node before one.
    only: Option<(NodeId, Option<TokenId>)>,
}

impl Turned {
    /// `nodes` is how many there are.
    pub(super) fn new(nodes: usize) -> Self {
        Self {
            shared: nodes > 1,
            known: Shared::default(),
            alike: HashMap::default(),
            little: None,
            own: ComparedMatches::default(),
            only: None,
        }
    }
}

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
    pub(super) fn first_split(&self) -> Option<&SplitLengths> {
        let splits = self.splits.as_ref().filter(|_| self.outcome.is_some())?;
        splits.found.first().map(|(first, _)| first)
    }
}

/// The splits of a fact that a partial match may match, as far as they have been needed.
#[derive(Clone)]
pub(super) struct FoundSplits {
    /// In the order of the search, without those that failed.
    pub(super) found: SmallVec<[(SplitLengths, TestOutcome); 1]>,
    pub(super) more: MoreSplits,
}

/// Where to look for more splits of a fact than have been found.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MoreSplits {
    /// These are all.
    None,
    /// Search behind the last one, for so many at first.
    Search(usize),
    /// Compare those that a walk has kept, from this one on.
    Kept(usize),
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

    fn splits(&self, fact: usize) -> Option<&FoundSplits> {
        self.found.get(fact)?.splits.as_deref()
    }

    /// The next split from a place on for which the comparisons are an error, among those
    /// of a fact that have been compared.
    pub(super) fn next_error(&self, (fact, place): (usize, usize)) -> Option<usize> {
        let found = self.splits(fact)?.found.get(place..)?;
        let next = found.iter().position(|(_, it)| *it == TestOutcome::Error)?;
        Some(place + next)
    }

    fn add_splits(&mut self, fact: usize, further: SplitMatches) {
        self.room -= further.matches.len();
        if let Some(splits) = self.found.get_mut(fact).and_then(|it| it.splits.as_mut()) {
            let further_matches = further.matches.into_iter();
            splits
                .found
                .extend(further_matches.map(|it| (it, TestOutcome::Pass)));
            splits.more = match further.next {
                0 => MoreSplits::None,
                next => MoreSplits::Search(next),
            };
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

type AllFacts = ((AlphaMemoryId, PatternNodeId), SmallVec<[FactId; 8]>);

/// The facts that each node below one partial match may match.
pub(super) struct Entered {
    /// Whether there are several nodes.
    shared: bool,
    known: Shared<EntryKey, FoundFacts>,
    /// Those of the last join that compares nothing.
    all: Option<AllFacts>,
}

impl Entered {
    /// `nodes` is how many there are.
    pub(super) fn new(nodes: usize) -> Self {
        Self {
            shared: nodes > 1,
            known: Shared::default(),
            all: None,
        }
    }
}

/// What tells which nodes look for the same facts to replace a retracted one.
pub(super) type ReplacementKey = (TokenId, AlphaMemoryId, Comparisons);

/// Like [`Entered`], for each partial match that a retracted fact has decided about at
/// several nodes: the facts behind that one.
pub(super) type Replacing = HashMap<ReplacementKey, FoundFacts>;

/// The facts behind a retracted one that a partial match may match, among which a node
/// looks for the next that decides.
pub(super) enum Remaining {
    /// There are none.
    None,
    Own(FoundFacts),
    /// Nodes that compare alike find them together ([`Replacing`]).
    Common(ReplacementKey),
}

/// How many comparisons take about as long as to find those of another node. A pattern with
/// multifields takes a view of the fact for each split, or a search for one.
fn least_to_share(has_sequence: bool) -> usize {
    if has_sequence {
        1
    } else {
        4
    }
}

impl<H: MatchHost> NetworkDrive<H> {
    /// The node before a join, if a fact or one split of it matches all of its partial
    /// matches, because the join compares nothing.
    pub(super) fn uncompared_after(
        &self,
        node: NodeId,
        lengths: Option<&SplitLengths>,
    ) -> Option<NodeId> {
        let BetaNode::Join {
            parent,
            tests,
            sequence,
            ..
        } = self.beta.get_node(node)?
        else {
            return None;
        };
        // Without lengths, the first split that matches has yet to be found. A limit on
        // attempts counts each split with each partial match, once for nodes alike, which
        // is what the comparison does.
        let counted = lengths.is_some() && self.alpha.split_attempts.is_limited();
        let compared = !tests.is_empty() || sequence.is_some() != lengths.is_some();
        (!compared && !counted).then_some(*parent)
    }

    /// The partial match of the node before those that a match enters, if there is just
    /// one, as with the first pattern of a rule.
    pub(super) fn only_match(&self, before: NodeId, turned: &mut Turned) -> Option<TokenId> {
        if let Some((_, only)) = turned.only.filter(|only| only.0 == before) {
            return only;
        }
        let memory = self.find_memory_for_node(before);
        let only = memory.and_then(|memory| self.beta.get_memory(memory)?.only());
        turned.only = Some((before, only));
        only
    }

    /// All partial matches of the node before a join, in the order of
    /// [`Self::compare_matches`].
    pub(super) fn all_matches(&self, before: NodeId, node: NodeId) -> SmallVec<[TokenId; 8]> {
        let memory = self.find_memory_for_node(before);
        let Some(memory) = memory.and_then(|memory| self.beta.get_memory(memory)) else {
            return SmallVec::new();
        };
        let birth = |token| self.token_store.birth(token);
        memory.arrange((node, false), memory.iter().collect(), birth)
    }

    /// The memory of a node that compares a partial match only as long as nothing has
    /// decided about it, or `None` if a node compares all partial matches.
    fn deciding_memory(&self, node: NodeId) -> Option<&MatchMemory> {
        let memory = self.beta.match_memory(node)?;
        (!self.is_exhaustive(node)).then_some(memory)
    }

    /// Group the children of a node that are entered from the same pattern as one of them
    /// by what they compare.
    fn find_nodes_alike(&self, parent: NodeId, node: NodeId, alike: &mut NodesAlike) {
        let pattern = self.beta.pattern_entry(node).map(|(pattern, _)| pattern);
        let children = self.beta.get_node(parent).and_then(BetaNode::child_nodes);
        for &child in children.into_iter().flat_map(|children| children.iter()) {
            let entry = self.beta.pattern_entry(child);
            let entry = entry.filter(|entry| Some(entry.0) == pattern);
            let Some(((_, memory), comparisons)) = entry.zip(self.comparisons(child)) else {
                continue;
            };
            // Each split that a walk accepts enters on its own.
            let memory = self.alpha.get_memory(memory);
            let is_split =
                comparisons.sequence.is_some() && memory.is_some_and(|it| it.walk.is_some());
            let group = alike.entry((parent, is_split, comparisons));
            group.or_default().push(child);
        }
    }

    #[cfg(test)]
    pub(super) fn note_comparison(&self, node: NodeId, parent: TokenId, fact: FactId) {
        if self.beta.match_memory(node).is_some() {
            super::search_tests::note(parent, fact);
        }
    }

    /// How a pattern node compares a fact with a partial match.
    fn comparisons(&self, node: NodeId) -> Option<Comparisons> {
        let (BetaNode::Join {
            tests, sequence, ..
        }
        | BetaNode::Negative {
            tests, sequence, ..
        }
        | BetaNode::Exists {
            tests, sequence, ..
        }) = self.beta.get_node(node)?
        else {
            return None;
        };
        Some(Comparisons::new(tests, sequence.as_ref()))
    }

    /// The memories of the nodes that share what one of them finds under a key in one turn, if
    /// each compares a partial match only as long as nothing has decided about it.
    fn deciding_alike(
        &self,
        node: NodeId,
        key: &TurnKey,
        alike: &mut NodesAlike,
    ) -> SmallVec<[&MatchMemory; 4]> {
        // What one of them has not decided about is needed anyway.
        let own = self.deciding_memory(node);
        if own.map_or(true, |own| own.decisions() == 0) {
            return SmallVec::new();
        }
        if !alike.contains_key(key) {
            self.find_nodes_alike(key.0, node, alike);
        }
        let nodes = alike.get(key).into_iter().flatten();
        let memories = nodes.map(|&node| self.deciding_memory(node));
        let mut memories: SmallVec<[_; 4]> = memories.collect::<Option<_>>().unwrap_or_default();
        // One that has decided little answers for the most.
        memories.sort_unstable_by_key(|it: &&MatchMemory| it.decisions());
        memories
    }

    /// Compare a fact, or one split of it, with the partial matches on the left of a
    /// pattern node, and return those that may match: newest first unless the node was
    /// [added later](crate::beta::LateOrder). Those about which a match has decided at the
    /// node can be missing. Without `lengths`, a partial match of a pattern that splits the
    /// fact comes with the first split that matches it.
    pub(super) fn compare_matches<'t>(
        &self,
        node: NodeId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        turned: &'t mut Turned,
    ) -> Option<&'t ComparedMatches> {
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
            return None;
        };
        let Turned {
            shared,
            known,
            alike: nodes_alike,
            little,
            own,
            ..
        } = turned;
        let lengths = lengths.filter(|_| sequence.is_some());
        let alike = |(before, by_split, comparisons): &TurnKey| {
            (before, *by_split) == (parent, lengths.is_some())
                && comparisons.are(tests, sequence.as_ref())
        };
        if known.is_last(alike) {
            let found = known.last()?;
            return Some(self.arranged((node, *parent), found, own));
        }
        let last = little.as_ref().and_then(|little| little.0.as_ref());
        if last.is_some_and(alike) {
            let (_, found) = little.as_ref()?;
            return Some(self.arranged((node, *parent), found, own));
        }
        let memory = self.beta.get_memory(self.find_memory_for_node(*parent)?)?;
        let deciding = self.deciding_memory(node);
        if deciding.is_some_and(|it| it.decisions() == memory.len()) {
            return None;
        }
        let fact = &entry.fact;
        let index_tests = indexable_tests(tests, sequence.as_deref());
        let indexed = indexed_parent_tokens(memory, index_tests, fact);
        let count = indexed.map_or(memory.len(), <[_]>::len);
        if count == 0 {
            return None;
        }
        // A partial match is left out if something has decided about it at all of the
        // `deciding` nodes.
        let compare = |deciding: &[&MatchMemory]| {
            // Newest first.
            let all = indexed.is_none().then(|| memory.iter());
            let indexed = indexed.into_iter().flatten().rev().copied();
            let tokens = indexed.chain(all.into_iter().flatten()).filter(|&token| {
                deciding.is_empty() || deciding.iter().any(|it| !it.is_decided(token))
            });
            #[cfg(test)]
            let tokens = tokens.inspect(|&token| self.note_comparison(node, token, fact_id));
            self.compare_all(fact, lengths, (tests, sequence.as_deref()), tokens)
        };
        let key = shared.then(|| {
            let comparisons = Comparisons::new(tests, sequence.as_ref());
            (*parent, lengths.is_some(), comparisons)
        });
        // An index has answered the only test, or there is none.
        let certain = sequence.is_none() && tests.len() == usize::from(indexed.is_some());
        let worth_sharing = count >= least_to_share(sequence.is_some()) && !certain;
        let found = match key {
            Some(key) if worth_sharing => known.find(key, |key| {
                compare(&self.deciding_alike(node, key, nodes_alike))
            }),
            key => {
                // The next node can need what this one does not.
                let key = key.filter(|_| deciding.map_or(true, |own| own.decisions() == 0));
                &little.insert((key, compare(deciding.as_slice()))).1
            }
        };
        Some(self.arranged((node, *parent), found, own))
    }

    /// Compare a fact, or one split of it, with partial matches and keep those that may
    /// match.
    fn compare_all(
        &self,
        fact: &Fact,
        lengths: Option<&SplitLengths>,
        (tests, sequence): (&[JoinTest], Option<&SequencePattern>),
        tokens: impl Iterator<Item = TokenId>,
    ) -> ComparedMatches {
        let split = lengths.zip(sequence);
        let split = split.map(|(lengths, plan)| plan.project(fact, lengths));
        let mut splits = Vec::new();
        let attempts = &self.alpha.split_attempts;
        let compared = |token| {
            if split.is_some() && !attempts.admits(1) {
                return None;
            }
            let held = self.token_store.values_for_tests(token)?;
            let outcome = match (&split, sequence) {
                (Some(split), _) => check_split_join(split.as_ref()?, &held, tests),
                (None, Some(plan)) => {
                    splits.push(first_split(fact, &held, tests, plan, attempts)?);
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
    }

    /// Partial matches as a node sees them. If that is not newest first, `own` gets them.
    fn arranged<'t>(
        &self,
        (node, before): (NodeId, NodeId),
        found: &'t ComparedMatches,
        own: &'t mut ComparedMatches,
    ) -> &'t ComparedMatches {
        let several = found.matches.len() > 1;
        let memory = several.then(|| self.find_memory_for_node(before)).flatten();
        let memory = memory.and_then(|memory| self.beta.get_memory(memory));
        let Some(memory) = memory.filter(|memory| !memory.is_newest_first(node)) else {
            return found;
        };
        let birth = |it: ComparedMatch| self.token_store.birth(it.token);
        own.matches = memory.arrange((node, false), found.matches.clone(), birth);
        own.splits.clone_from(&found.splits);
        own
    }

    /// The facts that match any partial match at a join, oldest first, because the join
    /// compares nothing and its pattern does not split them.
    pub(super) fn uncompared_facts<'e>(
        &self,
        node: NodeId,
        entered: &'e mut Entered,
    ) -> Option<&'e [FactId]> {
        let BetaNode::Join {
            alpha_memory,
            pattern,
            tests,
            sequence: None,
            ..
        } = self.beta.get_node(node)?
        else {
            return None;
        };
        if !tests.is_empty() {
            return None;
        }
        let key = (*alpha_memory, *pattern);
        if entered.all.as_ref().map_or(true, |all| all.0 != key) {
            let memory = self.alpha.get_memory(*alpha_memory);
            let mut facts = memory.into_iter().flat_map(AlphaMemory::iter).collect();
            self.hide_unmatched(*pattern, &mut facts);
            entered.all = Some((key, facts));
        }
        entered.all.as_ref().map(|all| &all.1[..])
    }

    /// What the nodes before this one have found for a partial match with the same
    /// comparisons, if it is worth sharing.
    pub(super) fn facts_in_common<'e>(
        &self,
        node: NodeId,
        parent: TokenId,
        entered: &'e mut Entered,
    ) -> Option<&'e mut FoundFacts> {
        if !entered.shared {
            return None;
        }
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
        let alike = |(memory, entry, comparisons): &EntryKey| {
            (memory, entry) == (alpha_memory, pattern) && comparisons.are(tests, sequence.as_ref())
        };
        if entered.known.is_last(alike) {
            return entered.known.last();
        }
        // One fact can take a long search on its own.
        let least = least_to_share(sequence.is_some());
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
        let key = (
            *alpha_memory,
            *pattern,
            Comparisons::new(tests, sequence.as_ref()),
        );
        let find = |_: &_| FoundFacts::new(candidates, &self.token_store);
        Some(entered.known.find(key, find))
    }

    /// Where a node goes on with the search for the match that decides about a partial
    /// match once a fact has gone that is still there.
    pub(super) fn remaining_facts(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact: FactId,
    ) -> Remaining {
        let key = self.replacement_key(node, parent);
        if let Some(key) = key.as_ref().filter(|key| self.replacing.contains_key(key)) {
            return Remaining::Common(key.clone());
        }
        let Some(candidates) = self.candidates(node, parent, Some(fact)) else {
            return Remaining::None;
        };
        let facts = FoundFacts::new(candidates, &self.token_store);
        if let Some(key) = key {
            self.replacing.insert(key.clone(), facts);
            Remaining::Common(key)
        } else {
            Remaining::Own(facts)
        }
    }

    /// What tells which nodes look for the same facts to replace a retracted one, if there
    /// can be several nodes and enough to compare.
    fn replacement_key(&self, node: NodeId, parent: TokenId) -> Option<ReplacementKey> {
        let before = self.beta.get_node(node)?.parent_node()?;
        let (_, memory) = self.beta.pattern_entry(node)?;
        let siblings = self.beta.get_node(before)?.child_nodes()?.len();
        let count = self.alpha.get_memory(memory)?.len();
        if siblings < 2 || count <= least_to_share(self.beta.sequence(node).is_some()) {
            return None;
        }
        Some((parent, memory, self.comparisons(node)?))
    }

    /// Whether a fact may match a partial match among those that are left, as far as the
    /// comparisons tell. What the host evaluates does not count, as it may not be asked
    /// twice.
    pub(super) fn has_remaining(
        &mut self,
        node: NodeId,
        parent: TokenId,
        remaining: &mut Remaining,
    ) -> bool {
        match remaining {
            Remaining::None => false,
            Remaining::Own(facts) => self.found_fact(node, parent, facts, 0).is_some(),
            Remaining::Common(key) => {
                let Some(mut facts) = self.replacing.remove(key) else {
                    return false;
                };
                let found = self.found_fact(node, parent, &mut facts, 0).is_some();
                self.replacing.insert(key.clone(), facts);
                found
            }
        }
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

    /// One of the matches of a fact that has been found: its splits if each of them has an
    /// outcome of its own, and otherwise the first one or the fact itself.
    pub(super) fn found_match(
        &self,
        node: NodeId,
        parent: TokenId,
        facts: &mut FoundFacts,
        (fact, place): (usize, usize),
    ) -> Option<(Option<SplitLengths>, TestOutcome)> {
        let found = facts.found.get(fact)?;
        if let Some(outcome) = found.outcome {
            return (place == 0).then(|| (found.first_split().cloned(), outcome));
        }
        self.compare_kept_splits(node, parent, facts, (fact, place));
        let (lengths, outcome) = facts.splits(fact)?.found.get(place)?;
        Some((Some(lengths.clone()), *outcome))
    }

    /// Compare the splits of a fact that a walk has kept up to the one for a place.
    fn compare_kept_splits(
        &self,
        node: NodeId,
        parent: TokenId,
        facts: &mut FoundFacts,
        (fact, place): (usize, usize),
    ) {
        let Some(fact) = facts.found.get_mut(fact) else {
            return;
        };
        let Some(splits) = &mut fact.splits else {
            return;
        };
        let MoreSplits::Kept(next) = splits.more else {
            return;
        };
        if splits.found.len() > place {
            return;
        }
        let kept = self.kept_splits(node, parent, fact.id, next);
        splits.more = MoreSplits::None;
        for (split, next) in kept.into_iter().flatten() {
            splits.found.push(split);
            if splits.found.len() > place {
                splits.more = MoreSplits::Kept(next);
                return;
            }
        }
    }

    /// Compare all splits of a fact that a walk has kept, since each of them is needed.
    pub(super) fn compare_all_kept_splits(
        &self,
        node: NodeId,
        parent: TokenId,
        facts: &mut FoundFacts,
        fact: usize,
    ) {
        self.compare_kept_splits(node, parent, facts, (fact, usize::MAX));
    }

    /// The splits of a fact that a walk has kept, from a place on, for which the comparisons
    /// do not fail, each with the place behind it. Each split is an attempt.
    pub(super) fn kept_splits(
        &self,
        node: NodeId,
        parent: TokenId,
        id: FactId,
        from: usize,
    ) -> Option<impl Iterator<Item = ((SplitLengths, TestOutcome), usize)> + '_> {
        let (_, memory) = self.beta.pattern_entry(node)?;
        let splits = self.alpha.accepted_splits(memory, id)?;
        let sequence = self.beta.sequence(node)?;
        let tests = self.beta.get_node(node)?.join_tests();
        let fact = &self.host.facts().get(id)?.fact;
        let held = self.token_store.values_for_tests(parent)?;
        let attempts = &self.alpha.split_attempts;
        let splits = splits.get(from..)?.iter().zip(from + 1..);
        let splits = splits.take_while(|_| attempts.admits(1));
        Some(splits.filter_map(move |(lengths, place)| {
            let split = sequence.project(fact, lengths)?;
            let outcome = check_split_join(&split, &held, tests);
            (outcome != TestOutcome::Fail).then(|| ((lengths.clone(), outcome), place))
        }))
    }

    /// Join a partial match with the splits of a fact that has been found at a place.
    pub(super) fn join_found_splits(
        &mut self,
        node: NodeId,
        parent: TokenId,
        facts: &mut FoundFacts,
        place: usize,
    ) {
        self.compare_all_kept_splits(node, parent, facts, place);
        let mut next = 0;
        while let Some((fact, splits)) = facts.found.get(place).zip(facts.splits(place)) {
            let fact_id = fact.id;
            if let Some((lengths, outcome)) = splits.found.get(next).cloned() {
                self.join_compared(node, parent, fact_id, Some(&lengths), outcome);
                next += 1;
                continue;
            }
            let (MoreSplits::Search(size), Some((last, _))) = (splits.more, splits.found.last())
            else {
                return;
            };
            let last = last.clone();
            let further = self.next_splits(node, parent, fact_id, &last, size);
            if facts.room < further.matches.len() {
                self.propagate_splits(node, parent, fact_id, None, further);
                return;
            }
            facts.add_splits(place, further);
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
        while let Some((fact, splits)) = facts.found.get(place).zip(facts.splits(place)) {
            let fact_id = fact.id;
            if let Some((lengths, outcome)) = splits.found.get(next).cloned() {
                if self.offer(node, parent, fact_id, Some(&lengths), outcome) != Further::Tested {
                    return;
                }
                next += 1;
                continue;
            }
            let (MoreSplits::Search(_), Some((last, _))) = (splits.more, splits.found.last())
            else {
                return;
            };
            let last = last.clone();
            // The next one can decide, and then no other is needed.
            let further = self.next_splits(node.id, parent, fact_id, &last, 1);
            if facts.room < further.matches.len() {
                if let Some(first) = further.matches.into_iter().next() {
                    self.offer_splits(node, parent, fact_id, first, None);
                }
                return;
            }
            facts.add_splits(place, further);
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
        let comparisons = Comparisons::new(tests, sequence.as_ref());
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

            // A new item against a single limit, which is not much to compare for one rule.
            let mut siblings = Siblings::new(kind);
            siblings.assert(siblings.limit, 1);
            let item = siblings.add(siblings.item, 2);
            let count = comparisons(|| drop(siblings.host.drive().assert_fact(item)));
            assert_eq!(count, 1, "{kind:?}");
            let expected = if kind == Kind::Negative { 0 } else { passing };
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
