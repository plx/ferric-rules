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

use super::compare::{FoundFact, FoundSplits};
use super::{
    check_join, check_split_join, first_split, indexable_tests, AlphaMemoryId, AtomKey, BetaNode,
    BoundValues, ComparedMatch, Entered, FactId, FoundFacts, HeldValues, MatchHost, NetworkDrive,
    NodeId, PatternNodeId, SlotIndex, SplitLengths, TestOutcome, TokenId, Withdrawal, SPLIT_BATCH,
};
use crate::ordered_set::OrderedSet;

/// What a search needs to know about its node.
#[derive(Clone, Copy)]
struct SearchNode {
    id: NodeId,
    negative: bool,
    /// Whether it is the first condition of its rules.
    leading: bool,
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
    fn search_node(&self, id: NodeId) -> Option<SearchNode> {
        let node = self.beta.get_node(id)?;
        node.search()?;
        Some(SearchNode {
            id,
            negative: matches!(node, BetaNode::Negative { .. }),
            leading: node.parent_node()? == self.beta.root_id(),
        })
    }

    /// Whether a match also passes the test CEs after an existential condition.
    /// CLIPS evaluates them for each match until it finds one that decides.
    fn supports(&mut self, node: SearchNode, parent: TokenId) -> bool {
        node.negative || self.may_pass(node.id, parent)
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
    pub(super) fn search_left(
        &mut self,
        node_id: NodeId,
        parent: TokenId,
        entered: Option<&mut Entered>,
    ) {
        let Some(node) = self.search_node(node_id) else {
            return;
        };
        let tested = node.leading && node.negative;
        if tested && !self.may_pass(node_id, parent) {
            if self.priming {
                self.bar(node, parent);
            }
            return;
        }
        let error_decides = node.negative && !node.leading;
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
            if self.defer_first_split(node_id, parent, fact_id, first) {
                continue;
            }
            let mut index = 0..;
            while let Some((lengths, compared)) = facts
                .as_ref()
                .zip(index.next())
                .and_then(|(facts, index)| facts.match_of(place, index))
            {
                let outcome = self.test_match(node_id, parent, fact_id, lengths.as_ref(), compared);
                let found = outcome.passed() || (outcome == TestOutcome::Error && error_decides);
                let found = found && self.supports(node, parent);
                if found && !self.is_decided(node, parent) {
                    self.record_decision(node, parent, fact_id);
                }
                if found && !node.leading {
                    facts = None;
                    break;
                }
            }
        }
        // A negated condition passes the partial match on if nothing blocks it,
        // an existential one if something supports it.
        let decided = self.is_decided(node, parent);
        if decided != node.negative && (decided || tested || self.may_pass(node_id, parent)) {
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
        parents: &[ComparedMatch],
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
    ) {
        let Some(node) = self.search_node(node_id) else {
            return;
        };
        for found in parents {
            let (parent, compared) = (found.token, found.outcome);
            // Deciding about an earlier one can remove a partial match.
            if self.token_store.get(parent).is_none()
                || !node.leading && self.is_decided(node, parent)
            {
                continue;
            }
            let outcome = self.test_match(node_id, parent, fact_id, lengths, compared);
            let error_decides = node.negative && !node.leading;
            let found = outcome.passed() || (outcome == TestOutcome::Error && error_decides);
            // A negated condition whose test CEs have failed does not look for a
            // match that would block it either.
            if found && self.may_pass(node_id, parent) && !self.is_decided(node, parent) {
                self.decide(node, parent, fact_id);
            }
        }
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
        let (outcome, splits) = if let Some(splits) = self.alpha.accepted_splits(*alpha_memory, id)
        {
            let outcome = |lengths: &SplitLengths| {
                let split = sequence.project(fact, lengths)?;
                let outcome = check_split_join(&split, parent, tests);
                (outcome != TestOutcome::Fail).then(|| (lengths.clone(), outcome))
            };
            let found = splits.iter().filter_map(outcome).collect();
            (None, FoundSplits { found, next: 0 })
        } else {
            let first = first_split(fact, parent, tests, sequence)?;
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
        let search = match self.beta.get_node(node).and_then(BetaNode::search) {
            Some(search) if search.matching.is_some() => std::sync::Arc::clone(search),
            _ => return outcome,
        };
        let tests = search.matching.as_ref();
        tests.map_or(TestOutcome::Pass, |tests| {
            let mut own = BoundValues::new();
            let binds = (node, &search.bindings);
            self.bind_values(binds, fact_id, lengths, Some(tests), &mut own);
            self.run_host_tests(tests, node, parent, None, &own)
        })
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
