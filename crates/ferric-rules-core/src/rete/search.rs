//! Negative and exists nodes: which match of the pattern decides about a partial
//! match, a port of what `drive.c` and `retract.c` of CLIPS do there.
//!
//! One match decides, the first that is found, and nothing after it is tested or
//! recorded (see [`crate::match_memory`]). When its fact goes, the search goes on
//! behind it. So a partial match meets each fact once at most, whether the partial
//! match arrives, the fact arrives, or an older fact goes. Nodes that compare alike
//! find the matches [together](super::compare).
//!
//! When a match is new, the test CEs behind the condition have a say as well. CLIPS
//! evaluates them for one match after the other until one decides, and that includes all
//! ways in which the same fact matches. When a partial match is new, this holds for an
//! existential condition only.
//!
//! What an error means depends on where the search comes from. A new match or a
//! new partial match blocks a negated condition if its test is an error, but it
//! does not support an existential one. The first condition of a rule takes an
//! error for a test that fails; CLIPS also tests every new match there, although
//! one has decided already. When the match that decided goes away, an error
//! decides in its place for every kind of node.
//!
//! The test CEs after a negated condition that starts a rule are evaluated before
//! CLIPS looks for a match. If they fail as a reset comes to the rule, it leaves the
//! condition alone until the next reset, whatever facts come and go.

use super::compare::{ComparedMatches, FoundFact, FoundSplits, MoreSplits, Remaining};
use super::{
    check_join, facts_to_search, first_split, searchable_tests, AlphaMemoryId, BetaNode, Entered,
    Fact, FactId, FoundFacts, HeldValues, IndexedField, JoinTest, MatchHost, NetworkDrive, NodeId,
    OrderedSet, PatternNodeId, ReteNetwork, SequencePattern, SplitLengths, SplitMatch, TestOutcome,
    TokenId, SPLIT_BATCH,
};
use crate::match_memory::{Decision, MatchMemory, MatchMemoryId};

/// What a search needs to know about its node.
#[derive(Clone, Copy)]
pub(super) struct SearchNode {
    pub(super) id: NodeId,
    pattern: PatternNodeId,
    matches: MatchMemoryId,
    negative: bool,
    place: NodePlace,
    /// Whether the host evaluates tests on the match itself.
    asks_host: bool,
    behind: TestsBehind,
    /// Whether a match only decides for now, and [`NetworkDrive::search_left`] does what
    /// follows from that.
    entering: bool,
}

/// Where a node is in its rules.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NodePlace {
    Later,
    /// It is the first condition.
    First,
    /// It is the first condition and the host evaluates tests at it. They are evaluated for
    /// every match, although one has decided already.
    FirstTested,
}

impl SearchNode {
    fn is_leading(self) -> bool {
        self.place != NodePlace::Later
    }

    /// Whether it tests every match, although one has decided already.
    fn is_exhaustive(self) -> bool {
        self.place == NodePlace::FirstTested
    }
}

/// When the test CEs behind a node are evaluated while it searches.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TestsBehind {
    /// Not for a match, or there are none.
    Never,
    /// For each match.
    ForEach,
    /// They have been for another split of the fact, and nothing would come of evaluating
    /// them again.
    Settled,
}

/// What a split of a fact that has been offered to a partial match means for the others.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Further {
    /// The test CEs behind the node have to be evaluated for the next one that matches.
    Tested,
    /// Nothing would come of that. Only the tests of the pattern itself still count, since
    /// they can have an effect or be an error.
    Settled,
    /// The partial match is decided or gone, so nothing counts any more.
    Closed,
    /// This one does not match, or there are no such test CEs.
    Unknown,
}

/// Goes through facts of an alpha memory, oldest first.
pub(super) struct Candidates {
    memory: AlphaMemoryId,
    /// How many there are, whether or not they match.
    pub(super) count: usize,
    /// The key of a slot index that all of them have.
    entry: Option<(IndexedField, u64)>,
    next: Option<FactId>,
    /// The pattern, which may have yet to match the latest of them.
    pattern: PatternNodeId,
}

impl ReteNetwork {
    pub(super) fn search_node(&self, id: NodeId) -> Option<SearchNode> {
        let node = self.beta.get_node(id)?;
        let matches = node.match_memory_id()?;
        let (pattern, _) = self.beta.pattern_entry(id)?;
        let leading = node.parent_node()? == self.beta.root_id();
        let tests = node.match_tests();
        let passing = tests.is_some_and(|tests| tests.passing.is_some());
        Some(SearchNode {
            id,
            pattern,
            matches,
            negative: matches!(node, BetaNode::Negative { .. }),
            place: match (leading, tests) {
                (false, _) => NodePlace::Later,
                (true, None) => NodePlace::First,
                (true, Some(_)) => NodePlace::FirstTested,
            },
            asks_host: tests.is_some_and(|tests| tests.matching.is_some()),
            behind: if passing {
                TestsBehind::ForEach
            } else {
                TestsBehind::Never
            },
            entering: false,
        })
    }

    /// Whether a node tests every match, although one has decided already.
    pub(super) fn is_exhaustive(&self, node: NodeId) -> bool {
        self.search_node(node)
            .is_some_and(SearchNode::is_exhaustive)
    }

    /// Whether nothing more decides about a partial match for now: a match has done so
    /// already, or the partial match is barred.
    fn is_decided(&self, node: SearchNode, parent: TokenId) -> bool {
        let memory = self.beta.get_match_memory(node.matches);
        memory.is_some_and(|memory| memory.is_decided(parent) || memory.is_barred(parent))
    }
}

impl<H: MatchHost> NetworkDrive<H> {
    /// Let a new match decide about a partial match.
    fn decide(
        &mut self,
        node: SearchNode,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
    ) {
        self.record_decision(node, parent, fact_id, lengths);
        if node.entering {
            return;
        }
        if !node.negative {
            self.pass_on(node.id, parent);
            return;
        }
        let memory = self.beta.get_match_memory_mut(node.matches);
        if let Some(passed) = memory.and_then(|memory| memory.take_passed(parent)) {
            // This also settles what the token held as a result of a subnetwork.
            self.retract_token_cascade(passed);
        }
    }

    /// Look for the match that decides about a new partial match, and pass that on
    /// if the match supports it or if there is none that blocks it.
    pub(super) fn search_left(&mut self, node_id: NodeId, parent: TokenId, entered: &mut Entered) {
        let Some(node) = self.search_node(node_id) else {
            return;
        };
        let tested = node.is_leading() && node.negative;
        if tested && !self.may_pass(node_id, parent) {
            // Without the limit, the tests could have passed.
            if self.priming && !self.must_stop() {
                self.bar(node, parent);
            }
            return;
        }
        if node.is_leading() && self.priming {
            self.renew_decision(node, parent);
        } else {
            self.search_first(node, parent, entered);
        }
        let decided = self.is_decided(node, parent);
        // A fact that has come since the rule was built can have let it pass already.
        let passes = |memory: &MatchMemory| memory.passed(parent).is_some();
        if decided && self.beta.match_memory(node_id).is_some_and(passes) {
            return;
        }
        if decided != node.negative && (decided || tested || self.may_pass(node_id, parent)) {
            self.pass_on(node_id, parent);
        }
    }

    /// A reset comes to a leading condition after it has tested the facts that were there
    /// before, those of global initializers. What one of them has decided takes its turn
    /// only now, with what the reset does here.
    fn renew_decision(&mut self, node: SearchNode, parent: TokenId) {
        let memory = self.beta.get_match_memory(node.matches);
        let Some(mut decision) = memory.and_then(|memory| memory.decision(parent)).cloned() else {
            return;
        };
        decision.order = self.allocate_block_order();
        if let Some(memory) = self.beta.get_match_memory_mut(node.matches) {
            memory.decide(parent, decision);
        }
    }

    /// Go through the facts that are there, the oldest first, up to a match that decides.
    /// Kept out of line so that its locals do not take native stack below the propagation.
    #[inline(never)]
    fn search_first(&mut self, mut node: SearchNode, parent: TokenId, entered: &mut Entered) {
        // The test CEs of a negated condition only matter if nothing blocks it.
        if node.negative {
            node.behind = TestsBehind::Never;
        }
        // CLIPS tests all matches with the first condition of a rule one after the other,
        // and each of them goes on before the next.
        node.entering = !node.is_exhaustive();
        let mut own;
        let facts = if let Some(common) = self.facts_in_common(node.id, parent, entered) {
            common
        } else {
            let Some(candidates) = self.candidates(node.id, parent, None) else {
                return;
            };
            own = FoundFacts::new(candidates, &self.token_store);
            &mut own
        };
        for place in 0.. {
            let Some(found) = self.found_fact(node.id, parent, facts, place) else {
                return;
            };
            let fact_id = found.id;
            if let Some(first) = found.first_split() {
                if self.defer_split(node.id, parent, fact_id, first) {
                    continue;
                }
                let arriving = self.arriving.as_ref();
                if arriving.is_some_and(|arriving| arriving.fact == fact_id) {
                    self.offer_splits(node, parent, fact_id, first.clone(), None);
                } else {
                    self.offer_found_splits(node, parent, facts, place);
                }
            } else {
                let mut node = node;
                let mut index = 0;
                while let Some((lengths, compared)) =
                    self.found_match(node.id, parent, facts, (place, index))
                {
                    index += 1;
                    match self.offer(node, parent, fact_id, lengths.as_ref(), compared) {
                        Further::Closed => break,
                        Further::Settled => {
                            node.behind = TestsBehind::Settled;
                            self.compare_all_kept_splits(node.id, parent, facts, place);
                        }
                        Further::Tested | Further::Unknown => {}
                    }
                    if node.behind == TestsBehind::Settled && !node.asks_host {
                        // Only an error can still be seen.
                        let Some(error) = facts.next_error((place, index)) else {
                            break;
                        };
                        index = error;
                    }
                }
            }
            if self.must_stop() || !node.is_exhaustive() && self.is_decided(node, parent) {
                return;
            }
        }
    }

    /// Let nothing decide about a partial match any more until the next reset.
    fn bar(&mut self, node: SearchNode, parent: TokenId) {
        if let Some(memory) = self.beta.get_match_memory_mut(node.matches) {
            let decided = memory.bar(parent);
            self.release_listed_facts(usize::from(decided));
        }
    }

    /// Offer a new match to the partial matches that are not decided yet. Without
    /// `lengths`, each comes with the first split of the fact that it matches.
    pub(super) fn search_right(
        &mut self,
        node_id: NodeId,
        parents: &ComparedMatches,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
    ) {
        let Some(node) = self.search_node(node_id) else {
            return;
        };
        for &found in &parents.matches {
            if let Some(first) = parents.first_split(found) {
                self.offer_splits(node, found.token, fact_id, first.clone(), None);
            } else {
                let mut node = node;
                if node.behind == TestsBehind::ForEach && lengths.is_some() {
                    let settled = self.arriving.as_ref().map(|arriving| &arriving.settled);
                    if settled.is_some_and(|it| it.contains(&(node_id, found.token))) {
                        node.behind = TestsBehind::Settled;
                    }
                }
                self.offer(node, found.token, fact_id, lengths, found.outcome);
            }
        }
    }

    /// Offer a match, whose comparisons have an `outcome`, to a partial match that is not
    /// decided yet. CLIPS evaluates the test CEs behind the condition for each split of the
    /// fact until one decides. If they have failed, evaluating them again can only be seen if
    /// they have an effect, are an error or can change.
    pub(super) fn offer(
        &mut self,
        node: SearchNode,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        outcome: TestOutcome,
    ) -> Further {
        let settled = node.behind == TestsBehind::Settled;
        if settled && outcome.passed() && !node.asks_host {
            return Further::Settled;
        }
        // What an earlier match has led to can have removed the partial match.
        let open = |drive: &Self| {
            drive.token_store.get(parent).is_some()
                && (node.is_exhaustive() || !drive.is_decided(node, parent))
        };
        if !open(self) {
            return Further::Closed;
        }
        let outcome = self.test_match(node, parent, fact_id, lengths, outcome);
        let error_decides = node.negative && !node.is_leading();
        if settled {
            return Further::Settled;
        }
        if !(outcome.passed() || (outcome == TestOutcome::Error && error_decides)) {
            return Further::Unknown;
        }
        // A negated condition whose test CEs have failed does not look for a match that
        // would block it either.
        let tests = node.behind == TestsBehind::ForEach;
        let tested = tests.then(|| self.test_after(node.id, parent)).flatten();
        if tested.map_or(true, TestOutcome::passed) && !self.is_decided(node, parent) {
            self.decide(node, parent, fact_id, lengths);
        }
        let plan = self.beta.sequence(node.id);
        if !plan.is_some_and(SequencePattern::has_choices) {
            return Further::Unknown;
        }
        if !open(self) {
            return Further::Closed;
        }
        match tested {
            None => Further::Unknown,
            Some(TestOutcome::Error) => Further::Tested,
            Some(_) if !self.is_fixed_after(node.id) => Further::Tested,
            Some(_) => {
                // The next split of a walked pattern enters as a match of its own.
                let walked = self.is_walked(node.id);
                let arriving = self.arriving.as_mut().filter(|it| it.fact == fact_id);
                if let Some(arriving) = arriving.filter(|_| walked) {
                    arriving.settled.insert((node.id, parent));
                }
                Further::Settled
            }
        }
    }

    /// Offer one split of a fact after the other, of which `first` is the first one that
    /// passes the comparisons. A split of the arriving fact that is still to come is queued
    /// with its `arrival`.
    pub(super) fn offer_splits(
        &mut self,
        node: SearchNode,
        parent: TokenId,
        fact_id: FactId,
        first: SplitLengths,
        arrival: Option<i64>,
    ) {
        let id = node.id;
        let mut lengths = first;
        while self.offer(node, parent, fact_id, Some(&lengths), TestOutcome::Pass)
            == Further::Tested
        {
            let further = self.next_splits(id, parent, fact_id, &lengths, 1);
            let Some(next) = further.matches.into_iter().next() else {
                return;
            };
            let place = || self.coming_place(id, &next, further.places.first());
            let coming = self.enters_in_turn(id, fact_id).then(place).flatten();
            if let Some(place) = coming {
                let arrival = arrival.unwrap_or_else(|| self.next_arrival());
                self.queue_split(SplitMatch {
                    place,
                    node: id,
                    arrival,
                    parent,
                    lengths: next,
                    next_batch: 0,
                });
                return;
            }
            lengths = next;
        }
    }

    /// Whether the test CEs after a condition have the same outcome whenever they are
    /// evaluated.
    fn is_fixed_after(&self, node: NodeId) -> bool {
        let tests = self.beta.get_node(node).and_then(BetaNode::match_tests);
        let tests = tests.and_then(|tests| tests.passing.as_ref());
        tests.map_or(true, |tests| self.are_fixed(tests))
    }

    /// Whether a walk finds the matches of the pattern of a node.
    fn is_walked(&self, node: NodeId) -> bool {
        let entry = self.beta.pattern_entry(node);
        let memory = entry.and_then(|(_, memory)| self.alpha.get_memory(memory));
        memory.is_some_and(|memory| memory.walk.is_some())
    }

    /// Look for a later match to replace that of a retracted fact. Returns
    /// whether there is one, so that nothing changes for the partial match.
    fn search_next(&mut self, node: SearchNode, parent: TokenId, remaining: Remaining) -> bool {
        let (mut facts, common) = match remaining {
            Remaining::None => return false,
            Remaining::Own(facts) => (facts, None),
            Remaining::Common(key) => match self.replacing.remove(&key) {
                Some(facts) => (facts, Some(key)),
                None => return false,
            },
        };
        let mut decision = None;
        let mut place = 0;
        while let Some(found) = self.found_fact(node.id, parent, &mut facts, place) {
            let fact_id = found.id;
            let mut index = 0;
            while let Some((lengths, compared)) =
                self.found_match(node.id, parent, &mut facts, (place, index))
            {
                index += 1;
                let lengths = lengths.as_ref();
                if self.test_match(node, parent, fact_id, lengths, compared) != TestOutcome::Fail {
                    decision = Some(self.decision(node, fact_id, lengths));
                    break;
                }
            }
            if decision.is_some() {
                break;
            }
            place += 1;
        }
        if let Some(key) = common {
            self.replacing.insert(key, facts);
        }
        let found = decision.is_some();
        // It takes over at its own place in the chronology.
        let memory = self.beta.get_match_memory_mut(node.matches);
        if let Some((memory, decision)) = memory.zip(decision) {
            memory.decide(parent, decision);
        }
        found
    }

    /// The fact that decided about a partial match is gone. Look for the next one,
    /// or settle the partial match if there is none.
    pub(super) fn settle_decision(
        &mut self,
        node_id: NodeId,
        parent: TokenId,
        retracted: FactId,
        remaining: Remaining,
    ) {
        let Some(node) = self.search_node(node_id) else {
            return;
        };
        // An earlier one can have removed the partial match.
        let memory = self.beta.get_match_memory(node.matches);
        let decision = memory.and_then(|memory| memory.decision(parent));
        if decision.map(|decision| decision.fact) != Some(retracted)
            || self.search_next(node, parent, remaining)
            // A search that gave up has not found that there is no other match.
            || self.must_stop()
        {
            return;
        }
        let Some(memory) = self.beta.get_match_memory_mut(node.matches) else {
            return;
        };
        memory.release(parent);
        let passed = if node.negative {
            None
        } else {
            memory.take_passed(parent)
        };
        self.release_listed_facts(1);
        if let Some(passed) = passed {
            self.retract_token_cascade(passed);
        }
        // A leading negation that a reset has yet to prime lets nothing pass.
        if node.negative && !self.unprimed.contains(&node_id) && self.may_pass(node_id, parent) {
            self.pass_on(node_id, parent);
        }
    }

    /// The facts that may match a partial match. When the one that decided is being
    /// retracted, only later facts are left. The fact base may lack it already.
    pub(super) fn candidates(
        &self,
        node: NodeId,
        parent: TokenId,
        after: Option<(FactId, &Fact)>,
    ) -> Option<Candidates> {
        let (pattern, id) = self.beta.pattern_entry(node)?;
        let memory = self.alpha.get_memory(id)?;
        let held = self.token_store.values_of(parent)?;
        let tests = self.beta.get_node(node)?.join_tests();
        let tests = searchable_tests(tests, self.beta.sequence(node));
        let fact = |id| match after {
            Some((gone, fact)) if gone == id => Some(fact),
            _ => Some(&self.host.facts().get(id)?.fact),
        };
        let (facts, entry) = facts_to_search(memory, &tests, &held, fact);
        let next = match after {
            Some((fact, _)) => {
                // It passed the equalities, or there would be no decision.
                debug_assert!(facts.is_some_and(|facts| facts.contains(&fact)));
                facts.and_then(|facts| facts.after(&fact))
            }
            None => facts.and_then(|facts| facts.iter().next().copied()),
        };
        Some(Candidates {
            memory: id,
            count: facts.map_or(0, OrderedSet::len),
            entry,
            next,
            pattern,
        })
    }

    /// The next fact that the comparisons of a node do not rule out.
    pub(super) fn next_candidate(
        &self,
        node: NodeId,
        parent: TokenId,
        candidates: &mut Candidates,
    ) -> Option<FoundFact> {
        let memory = self.alpha.get_memory(candidates.memory)?;
        let facts = memory.facts_under(candidates.entry)?;
        let comparisons = (
            self.beta.get_node(node)?.join_tests(),
            self.beta.sequence(node),
        );
        let held = self.token_store.values_for_tests(parent)?;
        while let Some(fact) = candidates.next {
            // No other fact is newer than one that is still to come.
            if self.is_hidden(candidates.pattern, fact) {
                break;
            }
            candidates.next = facts.after(&fact);
            #[cfg(test)]
            self.note_comparison(node, parent, fact);
            let splits = self.alpha.accepted_splits(candidates.memory, fact);
            let found = if splits.is_some() {
                self.first_kept_split(node, parent, fact)
            } else {
                self.compare_unsplit(comparisons, &held, fact)
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// The first of the splits of a fact that a walk has kept for which the comparisons do
    /// not fail. Each has an outcome of its own.
    fn first_kept_split(&self, node: NodeId, parent: TokenId, id: FactId) -> Option<FoundFact> {
        let (first, next) = self.kept_splits(node, parent, id, 0)?.next()?;
        let splits = FoundSplits {
            found: smallvec::smallvec![first],
            more: MoreSplits::Kept(next),
        };
        Some(FoundFact {
            id,
            outcome: None,
            splits: Some(Box::new(splits)),
        })
    }

    /// Compare all of a fact, unless the comparisons fail. If the pattern splits it, it
    /// counts whether one split matches.
    fn compare_unsplit(
        &self,
        (tests, sequence): (&[JoinTest], Option<&SequencePattern>),
        parent: &impl HeldValues,
        id: FactId,
    ) -> Option<FoundFact> {
        let fact = &self.host.facts().get(id)?.fact;
        let Some(sequence) = sequence else {
            let outcome = check_join(fact, parent, tests);
            return (outcome != TestOutcome::Fail).then_some(FoundFact {
                id,
                outcome: Some(outcome),
                splits: None,
            });
        };
        let first = first_split(fact, parent, tests, sequence, &self.alpha.split_attempts)?;
        let more = if sequence.has_choices() {
            MoreSplits::Search(SPLIT_BATCH)
        } else {
            MoreSplits::None
        };
        let splits = FoundSplits {
            found: smallvec::smallvec![(first, TestOutcome::Pass)],
            more,
        };
        Some(FoundFact {
            id,
            outcome: Some(TestOutcome::Pass),
            splits: Some(Box::new(splits)),
        })
    }

    /// Test one match with a partial match. If the comparisons, whose `outcome` is known,
    /// pass, the conditions that the host evaluates decide.
    fn test_match(
        &mut self,
        node: SearchNode,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        outcome: TestOutcome,
    ) -> TestOutcome {
        if outcome == TestOutcome::Error {
            self.report_join_error(node.id, parent, fact_id, lengths);
        }
        if !outcome.passed() || !node.asks_host {
            return outcome;
        }
        let tested = self.test_in_host(node.id, parent, fact_id, lengths);
        tested.unwrap_or(outcome)
    }

    /// Note the match that decides about a partial match.
    fn record_decision(
        &mut self,
        node: SearchNode,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
    ) {
        if !self.admits_listed_fact() {
            return;
        }
        let decision = self.decision(node, fact_id, lengths);
        if let Some(memory) = self.beta.get_match_memory_mut(node.matches) {
            memory.decide(parent, decision);
        }
    }

    fn decision(
        &mut self,
        node: SearchNode,
        fact: FactId,
        lengths: Option<&SplitLengths>,
    ) -> Decision {
        let choices = self.beta.patterns.node(node.pattern).has_choices();
        Decision {
            fact,
            split: lengths.filter(|_| choices).map(|it| it.as_slice().into()),
            order: self.allocate_block_order(),
        }
    }
}
