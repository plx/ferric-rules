//! Negated and existential groups, a port of what `drive.c` and `retract.c` of
//! CLIPS do at a join from the right.
//!
//! The [memory](crate::ncc) of the node says which result of the subnetwork holds
//! which partial match. A held partial match does not go on if the group is
//! negated, and goes on if it is existential.

use smallvec::SmallVec;

use super::{BetaNode, BindingSet, MatchHost, NetworkDrive, NodeId, TokenId, VarId};
use crate::ncc::{NccGroupKey, NccGroupValue, NccMemoryId};

/// What a partial match or a result has to agree on to concern one another.
pub(crate) fn group_key(bindings: &BindingSet, correlated: &[VarId]) -> NccGroupKey {
    correlated
        .iter()
        .map(|&variable| match bindings.get(variable) {
            Some(value) => NccGroupValue::from(&**value),
            None => NccGroupValue::Nothing,
        })
        .collect()
}

/// Partial matches that have lost the result that held them.
pub(super) struct NccRelease {
    node: NodeId,
    key: NccGroupKey,
    /// In the order in which to settle them.
    parents: SmallVec<[TokenId; 4]>,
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
        let key = group_key(&self.token_store.get(token)?.bindings, correlated);
        Some((*ncc_memory, *exists, key))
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
        let results = memory.enter(key.clone(), parent);
        if !exists {
            if results > 0 {
                memory.hold(&key, parent);
            } else if self.may_pass(node, parent) {
                self.pass_on(node, parent);
            }
            return;
        }
        // CLIPS repeats the test CEs after an existential group for each result.
        for _ in 0..results {
            if self.may_pass(node, parent) {
                if let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) {
                    memory.hold(&key, parent);
                }
                self.pass_on(node, parent);
                return;
            }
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
        for parent in memory.add_result(key.clone(), result) {
            // Settling an earlier partial match can remove a later one.
            let open = |drive: &Self| {
                let memory = drive.beta.get_ncc_memory(memory_id);
                memory.is_some_and(|memory| memory.is_open(&key, parent))
            };
            if !open(self) || !self.may_pass(node, parent) {
                continue;
            }
            let Some(memory) = self.beta.get_ncc_memory_mut(memory_id) else {
                return;
            };
            memory.hold(&key, parent);
            if exists {
                self.pass_on(node, parent);
            } else if let Some(passed) = memory.take_passed(parent) {
                self.retract_token_cascade(passed);
            }
        }
    }

    /// Take a result that is about to be removed from the memory of an NCC node.
    /// Returns the partial matches it held, if there are any.
    pub(super) fn withdraw_result(&mut self, node: NodeId, result: TokenId) -> Option<NccRelease> {
        let (memory, _, key) = self.ncc_entry(node, result)?;
        let limited = self.partial_match_limit.is_some();
        let memory = self.beta.get_ncc_memory_mut(memory)?;
        // A late node may not have seen it yet.
        let listed = limited && memory.has_result(&key, result);
        let parents = memory.remove_result(&key, result);
        self.release_listed_facts(usize::from(listed));
        (!parents.is_empty()).then_some(NccRelease { node, key, parents })
    }

    /// Let the next result of the group hold the partial matches that a removed
    /// one held, or settle them for good if there is none left.
    pub(super) fn settle_release(&mut self, release: NccRelease) {
        let NccRelease { node, key, parents } = release;
        for parent in parents {
            let Some(BetaNode::Ncc {
                exists, ncc_memory, ..
            }) = self.beta.get_node(node)
            else {
                return;
            };
            let (exists, memory) = (*exists, *ncc_memory);
            let Some(memory) = self.beta.get_ncc_memory_mut(memory) else {
                return;
            };
            if !memory.has_entered(parent) || memory.release(key.clone(), parent) {
                continue;
            }
            if exists {
                if let Some(passed) = memory.take_passed(parent) {
                    self.retract_token_cascade(passed);
                }
            } else if self.may_pass(node, parent) {
                self.pass_on(node, parent);
            }
        }
    }
}
