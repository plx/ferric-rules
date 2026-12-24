//! Negative and exists nodes that [search](crate::beta::MatchSearch) for one
//! match, as CLIPS does in `drive.c` and `retract.c`.
//!
//! What an error means depends on where the search comes from. A new match or a
//! new partial match blocks a negated condition if its test is an error, but it
//! does not support an existential one. The first condition of a rule takes an
//! error for a test that fails; CLIPS also tests every new match there, although
//! one has decided already. When the match that decided goes away, an error
//! decides in its place for every kind of node.

use smallvec::SmallVec;

use super::{
    check_join, indexable_tests, AlphaMemoryId, AtomKey, BetaNode, FactId, MatchHost, NetworkDrive,
    NodeId, PredicateMatch, SlotIndex, SplitLengths, TestOutcome, Token, TokenId, Withdrawal,
};

/// What a search needs to know about its node.
#[derive(Clone, Copy)]
struct SearchNode {
    id: NodeId,
    negative: bool,
    /// Whether it is the first condition of its rules.
    leading: bool,
}

/// Goes through facts of an alpha memory, oldest first.
struct Candidates {
    memory: AlphaMemoryId,
    /// The key of a slot index that all of them have.
    entry: Option<(SlotIndex, AtomKey)>,
    next: Option<FactId>,
    /// The arriving fact, if its turn at the pattern is still to come. No other
    /// fact is newer.
    awaited: Option<FactId>,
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

    /// Whether a match has decided about a partial match already.
    fn is_decided(&self, node: SearchNode, parent: TokenId) -> bool {
        match self.beta.get_node(node.id) {
            Some(BetaNode::Negative { neg_memory, .. }) => self
                .beta
                .get_neg_memory(*neg_memory)
                .is_some_and(|memory| memory.is_blocked(parent)),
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
    pub(super) fn search_left(&mut self, node_id: NodeId, parent: TokenId) {
        let Some(node) = self.search_node(node_id) else {
            return;
        };
        let error_decides = node.negative && !node.leading;
        // A reset primes a leading condition after it has tested the facts that
        // came before.
        let mut candidates = if node.leading && self.priming {
            None
        } else {
            self.candidates(node_id, parent, None)
        };
        while let Some((fact_id, compared)) = candidates
            .as_mut()
            .and_then(|candidates| self.next_candidate(node_id, parent, candidates))
        {
            for lengths in self.matches_of(node_id, fact_id) {
                let outcome = self.test_match(node_id, parent, fact_id, lengths.as_ref(), compared);
                let found = outcome.passed() || (outcome == TestOutcome::Error && error_decides);
                if found && !self.is_decided(node, parent) {
                    self.record_decision(node, parent, fact_id);
                }
                if found && !node.leading {
                    candidates = None;
                    break;
                }
            }
        }
        // A negated condition passes the partial match on if nothing blocks it,
        // an existential one if something supports it.
        if self.is_decided(node, parent) != node.negative {
            self.pass_on(node_id, parent);
        }
    }

    /// Offer a new match to the partial matches that are not decided yet.
    pub(super) fn search_right(
        &mut self,
        node_id: NodeId,
        parents: &[TokenId],
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
    ) {
        let Some(node) = self.search_node(node_id) else {
            return;
        };
        for &parent in parents {
            // Deciding about an earlier one can remove a partial match.
            let Some(token) = self.token_store.get(parent) else {
                continue;
            };
            let compared = self.compare_unsplit(node_id, token, fact_id);
            if compared == Some(TestOutcome::Fail) || !node.leading && self.is_decided(node, parent)
            {
                continue;
            }
            let outcome = self.test_match(node_id, parent, fact_id, lengths, compared);
            let error_decides = node.negative && !node.leading;
            let found = outcome.passed() || (outcome == TestOutcome::Error && error_decides);
            if found && !self.is_decided(node, parent) {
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
        let withdrawal = self
            .withdrawing
            .iter()
            .find(|withdrawal| withdrawal.memory == memory);
        let mut candidates = withdrawal.and_then(|it| self.candidates(node_id, parent, Some(it)));
        while let Some((fact_id, compared)) = candidates
            .as_mut()
            .and_then(|candidates| self.next_candidate(node_id, parent, candidates))
        {
            for lengths in self.matches_of(node_id, fact_id) {
                if self.test_match(node_id, parent, fact_id, lengths.as_ref(), compared)
                    == TestOutcome::Fail
                {
                    continue;
                }
                self.replace_decision(node, parent, retracted, fact_id);
                return true;
            }
        }
        false
    }

    /// The facts that may match a partial match. After the retraction of the one
    /// that decided, only later facts are left.
    fn candidates(
        &self,
        node: NodeId,
        parent: TokenId,
        withdrawal: Option<&Withdrawal>,
    ) -> Option<Candidates> {
        let (BetaNode::Negative {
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
        let bindings = &self.token_store.get(parent)?.bindings;
        let entry = indexable_tests(tests, sequence.as_deref())
            .next()
            .filter(|&(slot, _)| memory.is_slot_indexed(slot))
            .and_then(|(slot, variable)| {
                Some((slot, AtomKey::from_value(bindings.get(variable)?)?))
            });
        let next = match (withdrawal, &entry) {
            (None, entry) => memory.facts_under(entry.as_ref())?.iter().next().copied(),
            (Some(withdrawal), None) => withdrawal.next,
            (Some(withdrawal), Some((slot, _))) => withdrawal
                .next_in_index
                .iter()
                .find(|(indexed, _)| indexed == slot)
                .map(|&(_, fact)| fact),
        };
        let arriving = self.arriving.as_ref().map(|arriving| arriving.fact);
        let awaited = arriving.filter(|fact| self.awaits_arrival(*pattern, Some(fact)));
        Some(Candidates {
            memory: *alpha_memory,
            entry,
            next,
            awaited,
        })
    }

    /// The next fact that the comparisons of a node do not rule out, with what
    /// they say about it unless that depends on its splits.
    fn next_candidate(
        &self,
        node: NodeId,
        parent: TokenId,
        candidates: &mut Candidates,
    ) -> Option<(FactId, Option<TestOutcome>)> {
        let memory = self.alpha.get_memory(candidates.memory)?;
        let facts = memory.facts_under(candidates.entry.as_ref())?;
        let parent = self.token_store.get(parent)?;
        while let Some(fact) = candidates.next {
            if candidates.awaited == Some(fact) {
                break;
            }
            candidates.next = facts.after(&fact);
            let compared = self.compare_unsplit(node, parent, fact);
            if compared != Some(TestOutcome::Fail) {
                return Some((fact, compared));
            }
        }
        None
    }

    /// The outcome of a node's comparisons, unless it reads splits.
    fn compare_unsplit(&self, node: NodeId, parent: &Token, fact: FactId) -> Option<TestOutcome> {
        let (BetaNode::Negative {
            tests,
            sequence: None,
            ..
        }
        | BetaNode::Exists {
            tests,
            sequence: None,
            ..
        }) = self.beta.get_node(node)?
        else {
            return None;
        };
        let fact = &self.host.facts().get(fact)?.fact;
        Some(check_join(fact, Some(parent), tests))
    }

    /// The matches of a fact for the pattern of a node: its accepted splits, or
    /// the fact itself.
    fn matches_of(&self, node: NodeId, fact_id: FactId) -> SmallVec<[Option<SplitLengths>; 1]> {
        let splits = self
            .beta
            .pattern_entry(node)
            .and_then(|(_, memory)| self.alpha.accepted_splits(memory, fact_id));
        if let Some(splits) = splits {
            splits.iter().cloned().map(Some).collect()
        } else {
            smallvec::smallvec![None]
        }
    }

    /// Test one match with a partial match: comparisons first, unless their
    /// outcome is known, then the conditions that the host evaluates.
    fn test_match(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        compared: Option<TestOutcome>,
    ) -> TestOutcome {
        let outcome = compared.unwrap_or_else(|| self.check_match(node, parent, fact_id, lengths));
        if outcome == TestOutcome::Error {
            self.report_join_error(node, parent, fact_id, lengths);
        }
        if !outcome.passed() {
            return outcome;
        }
        let search = match self.beta.get_node(node).and_then(BetaNode::search) {
            Some(search) if !search.conditions.is_empty() => std::sync::Arc::clone(search),
            _ => return outcome,
        };
        let Some(bindings) = self.extend_bindings(node, parent, fact_id, lengths, &search.bindings)
        else {
            return TestOutcome::Fail;
        };
        let token = Token {
            fact: Some(fact_id),
            bindings,
            parent: Some(parent),
            owner_node: node,
        };
        for &(rule, condition_index) in &search.conditions {
            let outcome = self.host.test(PredicateMatch {
                rule,
                condition_index,
                parent_token: Some(parent),
                walked: None,
                token: &token,
            });
            if !outcome.passed() {
                return outcome;
            }
        }
        TestOutcome::Pass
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

    /// Pass a partial match on to the conditions after this one.
    fn pass_on(&mut self, node: NodeId, parent: TokenId) {
        let Some(
            BetaNode::Negative {
                memory, children, ..
            }
            | BetaNode::Exists {
                memory, children, ..
            },
        ) = self.beta.get_node(node)
        else {
            return;
        };
        let (memory, children) = (*memory, children.clone());
        let Some(token) = self.token_store.get(parent) else {
            return;
        };
        let bindings = token.bindings.clone();
        let Some(passed) = self.store_passthrough(node, memory, parent, bindings) else {
            return;
        };
        match self.beta.get_node(node) {
            Some(BetaNode::Negative { neg_memory, .. }) => {
                let memory = *neg_memory;
                if let Some(memory) = self.beta.get_neg_memory_mut(memory) {
                    memory.set_unblocked(parent, passed);
                }
            }
            Some(BetaNode::Exists { exists_memory, .. }) => {
                let memory = *exists_memory;
                if let Some(memory) = self.beta.get_exists_memory_mut(memory) {
                    memory.set_satisfied(parent, passed);
                }
            }
            _ => {}
        }
        self.propagate_token(passed, &children);
    }
}
