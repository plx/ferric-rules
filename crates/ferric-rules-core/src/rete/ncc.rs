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
use crate::ncc::{NccGroupKey, NccGroupValue, NccMemoryId};

/// What a partial match or a result has to agree on to concern one another.
pub(crate) fn group_key(
    tokens: &TokenStore,
    token: TokenId,
    correlated: &[BoundField],
) -> NccGroupKey {
    correlated
        .iter()
        .map(|&field| match tokens.value(token, field) {
            Some(value) => NccGroupValue::from(&**value),
            None => NccGroupValue::Nothing,
        })
        .collect()
}

/// A result that is gone and has left the partial matches it held.
pub(super) struct NccRelease {
    node: NodeId,
    key: NccGroupKey,
    result: TokenId,
}

impl<H: MatchHost> NetworkDrive<H> {
    /// The parts of an NCC node that decide about a token, which can be a partial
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
        let mut offered = memory.enter(key.clone(), parent);
        if !exists {
            // As for a [search](super::search), the test CEs come first at the start of
            // a rule.
            let leading = self.is_leading(node);
            let bars = leading && self.priming;
            let passes = !leading || self.group_passes(node, &key, parent);
            let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) else {
                return;
            };
            if !passes {
                if bars {
                    memory.bar(&key, parent);
                }
            } else if let Some(result) = offered {
                memory.hold(&key, parent, result);
            } else if leading || self.group_passes(node, &key, parent) {
                self.pass_on(node, parent);
            }
            return;
        }
        // CLIPS repeats the test CEs after an existential group for each result.
        while let Some(result) = offered {
            let passes = self.group_passes(node, &key, parent);
            let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) else {
                return;
            };
            if passes {
                memory.hold(&key, parent, result);
                self.pass_on(node, parent);
                return;
            }
            offered = memory
                .next_result(&key, result)
                .filter(|_| memory.is_open(&key, parent));
        }
    }

    /// Whether the test CEs after a group let it pass an open partial match on.
    ///
    /// CLIPS evaluates them again for every result that it offers to a partial
    /// match. That can be seen only if they have an effect, are an error or can
    /// change. If they do nothing but fail, no result is offered any more.
    fn group_passes(&mut self, node: NodeId, key: &NccGroupKey, parent: TokenId) -> bool {
        let Some(BetaNode::Ncc {
            passing: Some(tests),
            ncc_memory,
            ..
        }) = self.beta.get_node(node)
        else {
            return true;
        };
        let (tests, memory) = (Arc::clone(tests), *ncc_memory);
        let outcome = self.test_passing(&tests, node, parent);
        if outcome == TestOutcome::Fail && self.are_fixed(&tests) {
            if let Some(memory) = self.beta.get_ncc_memory_mut(memory) {
                memory.bar(key, parent);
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
            self.test_passing(&tests, node, root);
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
        let parents = memory.add_result(key.clone(), result);
        if parents.is_empty() && self.is_leading(node) {
            self.test_leading(node);
        }
        for parent in parents {
            // Settling an earlier partial match can remove a later one.
            let open = |drive: &Self| {
                let memory = drive.beta.get_ncc_memory(memory_id);
                memory.is_some_and(|memory| memory.is_open(&key, parent))
            };
            if !open(self) || !self.group_passes(node, &key, parent) {
                continue;
            }
            let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) else {
                return;
            };
            memory.hold(&key, parent, result);
            if exists {
                self.pass_on(node, parent);
            } else if let Some(passed) = memory.take_passed(parent) {
                self.retract_token_cascade(passed);
            }
        }
    }

    /// Take a result that is about to be removed from the memory of an NCC node.
    /// Returns what it releases if it held partial matches.
    pub(super) fn withdraw_result(&mut self, node: NodeId, result: TokenId) -> Option<NccRelease> {
        let (memory, _, key) = self.ncc_entry(node, result)?;
        let limited = self.partial_match_limit.is_some();
        let memory = self.beta.get_ncc_memory_mut(memory)?;
        // A late node may not have seen it yet.
        let listed = limited && memory.has_result(&key, result);
        let held = memory.remove_result(&key, result);
        self.release_listed_facts(usize::from(listed));
        held.then_some(NccRelease { node, key, result })
    }

    /// Let the next younger result of the group hold the partial matches that a
    /// removed one held, or settle them for good if there is none.
    pub(super) fn settle_release(&mut self, release: NccRelease) {
        let NccRelease { node, key, result } = release;
        let Some(BetaNode::Ncc {
            exists, ncc_memory, ..
        }) = self.beta.get_node(node)
        else {
            return;
        };
        let (exists, memory_id) = (*exists, *ncc_memory);
        while let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) {
            let Some(parent) = memory.release_next(&key, result) else {
                return;
            };
            if exists {
                if let Some(passed) = memory.take_passed(parent) {
                    self.retract_token_cascade(passed);
                }
            } else if self.group_passes(node, &key, parent) {
                self.pass_on(node, parent);
            }
        }
    }
}
