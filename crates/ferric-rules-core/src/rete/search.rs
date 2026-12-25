//! Negative and exists nodes that [search](crate::beta::MatchSearch) for one
//! match, as CLIPS does in `drive.c` and `retract.c`.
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

use super::compare::{ComparedMatches, FoundFact, FoundSplits};
use super::{
    check_join, check_split_join, first_split, indexable_tests, AlphaMemoryId, AtomKey, BetaNode,
    Entered, FactId, FoundFacts, HeldValues, MatchHost, NetworkDrive, NodeId, PatternNodeId,
    SequencePattern, SlotIndex, SplitLengths, SplitMatch, TestOutcome, TokenId, Withdrawal,
    SPLIT_BATCH,
};
use crate::ordered_set::OrderedSet;

/// What a search needs to know about its node.
#[derive(Clone, Copy)]
pub(super) struct SearchNode {
    pub(super) id: NodeId,
    negative: bool,
    /// Whether it is the first condition of its rules.
    leading: bool,
    /// Whether the host evaluates tests on the match itself.
    asks_host: bool,
    behind: TestsBehind,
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
    entry: Option<(SlotIndex, AtomKey)>,
    next: Option<FactId>,
    /// The pattern, which may have yet to match the latest of them.
    pattern: PatternNodeId,
}

impl<H: MatchHost> NetworkDrive<H> {
    pub(super) fn search_node(&self, id: NodeId) -> Option<SearchNode> {
        let node = self.beta.get_node(id)?;
        let search = node.search()?;
        Some(SearchNode {
            id,
            negative: matches!(node, BetaNode::Negative { .. }),
            leading: node.parent_node()? == self.beta.root_id(),
            asks_host: search.matching.is_some(),
            behind: if search.passing.is_some() {
                TestsBehind::ForEach
            } else {
                TestsBehind::Never
            },
        })
    }

    /// Whether a match has decided about a partial match already.
    fn is_decided(&self, node: SearchNode, parent: TokenId) -> bool {
        match self.beta.get_node(node.id) {
            Some(BetaNode::Negative { neg_memory, .. }) => self
                .beta
                .get_neg_memory(*neg_memory)
                .is_some_and(|memory| memory.is_blocked(parent) || memory.is_barred(parent)),
            Some(BetaNode::Exists { exists_memory, .. }) => self
                .beta
                .get_exists_memory(*exists_memory)
                .is_some_and(|memory| memory.support_count(parent) > 0),
            _ => false,
        }
    }

    /// Let a new match decide about a partial match.
    fn decide(&mut self, node: SearchNode, parent: TokenId, fact_id: FactId) {
        if !node.negative {
            self.record_decision(node, parent, fact_id);
            self.pass_on(node.id, parent);
        } else if self.unprimed.contains(&node.id) {
            self.record_decision(node, parent, fact_id);
        } else {
            self.block_parent(node.id, parent, fact_id);
        }
    }

    /// Look for the match that decides about a new partial match.
    pub(super) fn search_left(&mut self, node_id: NodeId, parent: TokenId, entered: &mut Entered) {
        let Some(mut node) = self.search_node(node_id) else {
            return;
        };
        let tested = node.leading && node.negative;
        if tested && !self.may_pass(node_id, parent) {
            // Without the limit, the tests could have passed.
            if self.priming && !self.must_stop() {
                self.bar(node, parent);
            }
            return;
        }
        // The test CEs of a negated condition only matter if nothing blocks it.
        if node.negative {
            node.behind = TestsBehind::Never;
        }
        // A reset primes a leading condition after it has tested the facts that
        // came before.
        let mut own;
        let mut facts = if node.leading && self.priming {
            None
        } else if let Some(common) = self.facts_in_common(node_id, parent, entered) {
            Some(common)
        } else {
            own = self
                .candidates(node_id, parent, None)
                .map(|candidates| FoundFacts::new(candidates, &self.token_store));
            own.as_mut()
        };
        for place in 0.. {
            let found = facts.as_mut();
            let found = found.and_then(|it| self.found_fact(node_id, parent, it, place));
            let Some((fact_id, first)) = found.map(|it| (it.id, it.first_split())) else {
                break;
            };
            if self.defer_first_split(node_id, parent, fact_id, first.clone()) {
                continue;
            }
            if let Some(first) = first {
                let arriving = self.arriving.as_ref();
                if arriving.is_some_and(|arriving| arriving.fact == fact_id) {
                    self.offer_splits(node, parent, fact_id, first, None);
                } else if let Some(facts) = &mut facts {
                    self.offer_found_splits(node, parent, facts, place);
                }
            } else {
                let mut index = 0..;
                let mut node = node;
                while let Some((lengths, compared)) = facts
                    .as_ref()
                    .zip(index.next())
                    .and_then(|(facts, index)| facts.match_of(place, index))
                {
                    match self.offer(node, parent, fact_id, lengths.as_ref(), compared) {
                        Further::Closed => break,
                        Further::Settled => node.behind = TestsBehind::Settled,
                        Further::Tested | Further::Unknown => {}
                    }
                }
            }
            if !node.leading && self.is_decided(node, parent) {
                return;
            }
        }
        // A negated condition passes the partial match on if nothing blocks it. An
        // existential one has done so as soon as a match supported it.
        if node.negative
            && !self.is_decided(node, parent)
            && (tested || self.may_pass(node_id, parent))
        {
            self.pass_on(node_id, parent);
        }
    }

    /// Let nothing decide about a partial match any more until the next reset.
    fn bar(&mut self, node: SearchNode, parent: TokenId) {
        let Some(BetaNode::Negative { neg_memory, .. }) = self.beta.get_node(node.id) else {
            return;
        };
        let memory = *neg_memory;
        if let Some(memory) = self.beta.get_neg_memory_mut(memory) {
            let blockers = memory.blocker_count(parent);
            memory.bar(parent);
            self.release_listed_facts(blockers);
        }
    }

    /// Offer a new match to the partial matches that are not decided yet.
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
                self.offer_splits(node, found.token, fact_id, first, None);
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
                && (node.leading || !drive.is_decided(node, parent))
        };
        if !open(self) {
            return Further::Closed;
        }
        let outcome = self.test_match(node.id, parent, fact_id, lengths, outcome);
        let error_decides = node.negative && !node.leading;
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
            self.decide(node, parent, fact_id);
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
                let arriving = self.arriving.as_mut().filter(|it| it.fact == fact_id);
                if let Some(arriving) = arriving.filter(|_| lengths.is_some()) {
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
        while self.offer(node, parent, fact_id, None, TestOutcome::Pass) == Further::Tested {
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
        let search = self.beta.get_node(node).and_then(BetaNode::search);
        let tests = search.and_then(|search| search.passing.as_ref());
        tests.map_or(true, |tests| self.are_fixed(tests))
    }

    /// Look for a later match to replace that of a retracted fact. Returns
    /// whether there is one, so that nothing changes for the partial match.
    pub(super) fn search_next(
        &mut self,
        node_id: NodeId,
        parent: TokenId,
        retracted: FactId,
    ) -> bool {
        let Some(node) = self.search_node(node_id) else {
            return false;
        };
        let Some((_, memory)) = self.beta.pattern_entry(node_id) else {
            return false;
        };
        let common = self.replacement_key(node_id, parent);
        let known = common.as_ref().and_then(|key| self.replacing.take(key));
        let facts = known.or_else(|| {
            let mut withdrawals = self.withdrawing.iter();
            let withdrawal = withdrawals.find(|withdrawal| withdrawal.memory == memory)?;
            self.candidates(node_id, parent, Some(withdrawal))
                .map(|candidates| FoundFacts::new(candidates, &self.token_store))
        });
        let Some(mut facts) = facts else {
            return false;
        };
        let mut place = 0;
        let mut found = None;
        while let Some(fact) = self.found_fact(node_id, parent, &mut facts, place) {
            let fact_id = fact.id;
            let mut matches = (0..).map_while(|index| facts.match_of(place, index));
            let decides = matches.any(|(lengths, compared)| {
                let lengths = lengths.as_ref();
                let outcome = self.test_match(node_id, parent, fact_id, lengths, compared);
                outcome != TestOutcome::Fail
            });
            if decides {
                found = Some(fact_id);
                break;
            }
            place += 1;
        }
        if let Some(key) = common {
            self.replacing.put(key, facts);
        }
        if let Some(fact_id) = found {
            self.replace_decision(node, parent, retracted, fact_id);
        }
        found.is_some()
    }

    /// Whether there are facts among which [`Self::search_next`] can find one. Only the
    /// comparisons count, as the host may not be asked twice.
    pub(super) fn can_search_next(&self, node_id: NodeId, parent: TokenId) -> bool {
        let entry = self
            .search_node(node_id)
            .zip(self.beta.pattern_entry(node_id));
        let Some((_, (_, memory))) = entry else {
            return false;
        };
        let mut withdrawals = self.withdrawing.iter();
        let withdrawal = withdrawals.find(|withdrawal| withdrawal.memory == memory);
        let candidates = withdrawal.and_then(|it| self.candidates(node_id, parent, Some(it)));
        candidates.is_some_and(|mut candidates| {
            self.next_candidate(node_id, parent, &mut candidates)
                .is_some()
        })
    }

    /// The facts that may match a partial match. After the retraction of the one
    /// that decided, only later facts are left.
    pub(super) fn candidates(
        &self,
        node: NodeId,
        parent: TokenId,
        withdrawal: Option<&Withdrawal>,
    ) -> Option<Candidates> {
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
        let memory = self.alpha.get_memory(*alpha_memory)?;
        let held = self.token_store.values_of(parent)?;
        let entry = indexable_tests(tests, sequence.as_deref())
            .next()
            .filter(|&(slot, _)| memory.is_slot_indexed(slot))
            .and_then(|(slot, field)| Some((slot, AtomKey::from_value(held.held(field)?)?)));
        let next = match (withdrawal, &entry) {
            (None, entry) => memory.facts_under(entry.as_ref())?.iter().next().copied(),
            (Some(withdrawal), None) => withdrawal.next,
            (Some(withdrawal), Some((slot, _))) => withdrawal
                .next_in_index
                .iter()
                .find(|(indexed, _)| indexed == slot)
                .map(|&(_, fact)| fact),
        };
        let count = memory
            .facts_under(entry.as_ref())
            .map_or(0, OrderedSet::len);
        Some(Candidates {
            memory: *alpha_memory,
            count,
            entry,
            next,
            pattern: *pattern,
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
        let facts = memory.facts_under(candidates.entry.as_ref())?;
        let held = self.token_store.values_for_tests(parent)?;
        while let Some(fact) = candidates.next {
            // No other fact is newer than one that is still to come.
            if self.is_hidden(candidates.pattern, fact) {
                break;
            }
            candidates.next = facts.after(&fact);
            let found = self.compare_unsplit(node, &held, fact);
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// Compare all of a fact, unless the comparisons fail. If a walk has kept its splits,
    /// each has an outcome of its own, and otherwise it counts whether one matches.
    fn compare_unsplit(
        &self,
        node: NodeId,
        parent: &impl HeldValues,
        id: FactId,
    ) -> Option<FoundFact> {
        let (BetaNode::Join {
            alpha_memory,
            tests,
            sequence,
            ..
        }
        | BetaNode::Negative {
            alpha_memory,
            tests,
            sequence,
            ..
        }
        | BetaNode::Exists {
            alpha_memory,
            tests,
            sequence,
            ..
        }) = self.beta.get_node(node)?
        else {
            return None;
        };
        let fact = &self.host.facts().get(id)?.fact;
        let Some(sequence) = sequence else {
            let outcome = check_join(fact, parent, tests);
            return (outcome != TestOutcome::Fail).then_some(FoundFact {
                id,
                outcome: Some(outcome),
                splits: None,
            });
        };
        let attempts = &self.alpha.split_attempts;
        let (outcome, splits) = if let Some(splits) = self.alpha.accepted_splits(*alpha_memory, id)
        {
            // Each of them is an attempt with this partial match.
            let outcome = |lengths: &SplitLengths| {
                if !attempts.admits(1) {
                    return None;
                }
                let split = sequence.project(fact, lengths)?;
                let outcome = check_split_join(&split, parent, tests);
                (outcome != TestOutcome::Fail).then(|| (lengths.clone(), outcome))
            };
            let found = splits.iter().filter_map(outcome).collect();
            (None, FoundSplits { found, next: 0 })
        } else {
            let first = first_split(fact, parent, tests, sequence, attempts)?;
            let next = if sequence.has_choices() {
                SPLIT_BATCH
            } else {
                0
            };
            let splits = FoundSplits {
                found: smallvec::smallvec![(first, TestOutcome::Pass)],
                next,
            };
            (Some(TestOutcome::Pass), splits)
        };
        (!splits.found.is_empty()).then(|| FoundFact {
            id,
            outcome,
            splits: Some(Box::new(splits)),
        })
    }

    /// Test one match with a partial match. If the comparisons, whose `outcome` is known,
    /// pass, the conditions that the host evaluates decide.
    fn test_match(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        outcome: TestOutcome,
    ) -> TestOutcome {
        if outcome == TestOutcome::Error {
            self.report_join_error(node, parent, fact_id, lengths);
        }
        if !outcome.passed() {
            return outcome;
        }
        let tested = self.test_in_host(node, parent, fact_id, lengths);
        tested.unwrap_or(outcome)
    }

    /// Note the match that decides about a partial match not passed on yet.
    fn record_decision(&mut self, node: SearchNode, parent: TokenId, fact_id: FactId) {
        if !self.admits_listed_facts(1, |_| None) {
            return;
        }
        let order = self.allocate_block_order();
        match self.beta.get_node(node.id) {
            Some(BetaNode::Negative { neg_memory, .. }) => {
                let memory = *neg_memory;
                if let Some(memory) = self.beta.get_neg_memory_mut(memory) {
                    memory.add_blocker(parent, fact_id, order);
                }
            }
            Some(BetaNode::Exists { exists_memory, .. }) => {
                let memory = *exists_memory;
                if let Some(memory) = self.beta.get_exists_memory_mut(memory) {
                    memory.set_support(parent, fact_id, order);
                }
            }
            _ => {}
        }
    }

    fn replace_decision(
        &mut self,
        node: SearchNode,
        parent: TokenId,
        retracted: FactId,
        next: FactId,
    ) {
        let order = self.allocate_block_order();
        match self.beta.get_node(node.id) {
            Some(BetaNode::Negative { neg_memory, .. }) => {
                let memory = *neg_memory;
                if let Some(memory) = self.beta.get_neg_memory_mut(memory) {
                    // The new blocker takes over at its own place in the
                    // chronology.
                    memory.add_blocker(parent, next, order);
                    memory.remove_blocker(parent, retracted, order);
                }
            }
            Some(BetaNode::Exists { exists_memory, .. }) => {
                let memory = *exists_memory;
                if let Some(memory) = self.beta.get_exists_memory_mut(memory) {
                    memory.set_support(parent, next, order);
                }
            }
            _ => {}
        }
    }
}
