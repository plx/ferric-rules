//! Negated and existential groups, a port of what `drive.c` and `retract.c` of
//! CLIPS do at a join from the right.
//!
//! The [memory](crate::ncc) of the node says which result of the subnetwork holds
//! which partial match. A held partial match does not go on if the group is
//! negated, and goes on if it is existential.

use std::sync::Arc;

use super::{
    BetaNode, BoundField, MatchHost, NetworkDrive, NodeId, TestOutcome, TokenId, TokenStore,
};
use crate::ncc::{NccGroupKey, NccMemory, NccMemoryId};
use crate::token::TokenValues;

/// What a partial match or a result has to agree on to concern one another.
pub(crate) fn group_key(
    tokens: &TokenStore,
    token: TokenId,
    correlated: &[BoundField],
) -> NccGroupKey {
    let mut held = tokens.values_of(token).map(TokenValues::cursor);
    let values = correlated
        .iter()
        .map(|&field| held.as_mut()?.read(field).cloned());
    values.collect()
}

/// A result of the subnetwork of an NCC node.
#[derive(Clone, Copy)]
pub(super) struct NccResult {
    pub(super) node: NodeId,
    pub(super) token: TokenId,
}

impl<H: MatchHost> NetworkDrive<H> {
    /// The parts of an NCC node that decide about a token which enters it, a partial
    /// match on its left or a result.
    fn ncc_entry(&self, node: NodeId, token: TokenId) -> Option<(NccMemoryId, bool, NccGroupKey)> {
        let BetaNode::Ncc {
            exists,
            correlated,
            ncc_memory,
            ..
        } = self.beta.get_node(node)?
        else {
            return None;
        };
        self.token_store.get(token)?;
        let key = group_key(&self.token_store, token, correlated);
        Some((*ncc_memory, *exists, key))
    }

    /// Whether an NCC node is the first condition of its rules.
    fn is_leading(&self, node: NodeId) -> bool {
        let node = self.beta.get_node(node);
        node.and_then(BetaNode::parent_node) == Some(self.beta.root_id())
    }

    /// A partial match enters an NCC node from the left.
    pub(super) fn ncc_left_activate(&mut self, node: NodeId, parent: TokenId) {
        let Some((memory_id, exists, key)) = self.ncc_entry(node, parent) else {
            return;
        };
        // It takes up memory here even if it never goes on, and that for each
        // group which rules have behind the same conditions.
        if !self.admits_listed_facts(1, |_| None) {
            return;
        }
        let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) else {
            return;
        };
        let mut offered = memory.enter(key, parent);
        if !exists {
            // As for a [search](super::search), the test CEs come first at the start of
            // a rule.
            let leading = self.is_leading(node);
            let bars = leading && self.priming;
            let passes = !leading || self.group_passes(node, parent);
            let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) else {
                return;
            };
            if !passes {
                if bars {
                    memory.bar(parent);
                }
            } else if let Some(result) = offered {
                memory.hold(parent, result);
            } else if leading || self.group_passes(node, parent) {
                self.pass_on(node, parent);
            }
            return;
        }
        // CLIPS repeats the test CEs after an existential group for each result.
        while let Some(result) = offered {
            let passes = self.group_passes(node, parent);
            let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) else {
                return;
            };
            if passes {
                memory.hold(parent, result);
                self.pass_on(node, parent);
                return;
            }
            offered = memory
                .next_result(result)
                .filter(|_| memory.is_open(parent));
        }
    }

    /// Whether the test CEs after a group let it pass an open partial match on.
    ///
    /// CLIPS evaluates them again for every result that it offers to a partial
    /// match. That can be seen only if they have an effect, are an error or can
    /// change. If they do nothing but fail, no result is offered any more.
    fn group_passes(&mut self, node: NodeId, parent: TokenId) -> bool {
        let Some(BetaNode::Ncc {
            passing: Some(tests),
            ncc_memory,
            ..
        }) = self.beta.get_node(node)
        else {
            return true;
        };
        let (tests, memory) = (Arc::clone(tests), *ncc_memory);
        let outcome = self.run_host_tests(&tests, node, parent);
        if outcome == TestOutcome::Fail && self.are_fixed(&tests) {
            if let Some(memory) = self.beta.get_ncc_memory_mut(memory) {
                memory.bar(parent);
            }
        }
        outcome.passed()
    }

    /// Evaluate the test CEs after a group that starts a rule although nothing depends
    /// on them now. CLIPS does so for each result, also if one holds the group already.
    fn test_leading(&mut self, node: NodeId) {
        let Some(BetaNode::Ncc {
            passing: Some(tests),
            ..
        }) = self.beta.get_node(node)
        else {
            return;
        };
        let tests = Arc::clone(tests);
        let root = self.beta.memory_id_for_node(self.beta.root_id());
        let root = root.and_then(|memory| self.beta.get_memory(memory)?.iter().next());
        if let Some(root) = root.filter(|_| !self.are_fixed(&tests)) {
            self.run_host_tests(&tests, node, root);
        }
    }

    /// The subnetwork of an NCC node has a new result.
    pub(super) fn ncc_right_activate(&mut self, node: NodeId, result: TokenId) {
        let Some((memory_id, exists, key)) = self.ncc_entry(node, result) else {
            return;
        };
        // Groups that differ only in what follows them have one subnetwork, but
        // each lists its results.
        if !self.admits_listed_facts(1, |_| None) {
            return;
        }
        let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) else {
            return;
        };
        let parents = memory.add_result(key, result);
        if parents.is_empty() && self.is_leading(node) {
            self.test_leading(node);
        }
        for parent in parents {
            // Settling an earlier partial match can remove a later one.
            let open = |drive: &Self| {
                let memory = drive.beta.get_ncc_memory(memory_id);
                memory.is_some_and(|memory| memory.is_open(parent))
            };
            if !open(self) || !self.group_passes(node, parent) {
                continue;
            }
            let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) else {
                return;
            };
            memory.hold(parent, result);
            if exists {
                self.pass_on(node, parent);
            } else if let Some(passed) = memory.take_passed(parent) {
                self.retract_token_cascade(passed);
            }
        }
    }

    fn ncc_memory(&self, node: NodeId) -> Option<&NccMemory> {
        let BetaNode::Ncc { ncc_memory, .. } = self.beta.get_node(node)? else {
            return None;
        };
        self.beta.get_ncc_memory(*ncc_memory)
    }

    /// Whether a result holds partial matches at its NCC node.
    pub(super) fn holds_matches(&self, result: NccResult) -> bool {
        let memory = self.ncc_memory(result.node);
        memory.is_some_and(|memory| memory.is_holder(result.token))
    }

    /// Stop counting a result that is about to be removed.
    pub(super) fn unlist_result(&mut self, result: NccResult) {
        if self.partial_match_limit.is_some() {
            // A late node may not have seen it yet.
            let memory = self.ncc_memory(result.node);
            let listed = memory.is_some_and(|memory| memory.has_result(result.token));
            self.release_listed_facts(usize::from(listed));
        }
    }

    /// Take a result out of the memory of its NCC node. Returns whether it held
    /// partial matches, which are to be [settled](Self::settle_release).
    pub(super) fn withdraw_result(&mut self, result: NccResult) -> bool {
        let Some(BetaNode::Ncc { ncc_memory, .. }) = self.beta.get_node(result.node) else {
            return false;
        };
        let memory = *ncc_memory;
        let memory = self.beta.get_ncc_memory_mut(memory);
        memory.is_some_and(|memory| memory.remove_result(result.token))
    }

    /// Let the next younger result of the group hold the partial matches that a
    /// removed one held, or settle them for good if there is none.
    pub(super) fn settle_release(&mut self, result: NccResult) {
        let NccResult {
            node,
            token: result,
        } = result;
        let Some(BetaNode::Ncc {
            exists, ncc_memory, ..
        }) = self.beta.get_node(node)
        else {
            return;
        };
        let (exists, memory_id) = (*exists, *ncc_memory);
        while let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) {
            let Some(parent) = memory.release_next(result) else {
                return;
            };
            if exists {
                if let Some(passed) = memory.take_passed(parent) {
                    self.retract_token_cascade(passed);
                }
            } else if self.group_passes(node, parent) {
                self.pass_on(node, parent);
            }
        }
    }
}
