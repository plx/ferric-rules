//! Read a stopped engine. No counters are installed in the matcher.
//!
//! These workloads only withdraw old matches and then build new ones. Check
//! that assumption against both allocation clocks on *every* step. A token
//! born and withdrawn in one operation, an extra copy entry on the token
//! clock, or an activation that disappeared before observation invalidates
//! the sample instead of silently reducing the reported work.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;

use ferric_rules::core::{
    Activation, ActivationId, BetaNode, NodeId, RecencyTag, ReteNetwork, RuleId, Salience, Token,
    TokenId,
};

#[derive(Default)]
pub(super) struct History {
    parents: HashMap<TokenId, (Option<TokenId>, NodeId)>,
    pending: HashSet<ActivationId>,
    births: usize,
    pub created: usize,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Step {
    pub born: usize,
    pub removed: usize,
    pub descendants: usize,
    pub created: usize,
    pub cancelled: usize,
    pub fired: usize,
    pub tokens: usize,
    pub pending: usize,
    pub payload: usize,
    pub widths: Vec<usize>,
    pub withdrawn_widths: Vec<usize>,
    pub repeated_births: usize,
    pub token_bytes: usize,
    pub terminal_repeats: usize,
    pub terminal_bytes: usize,
    pub negative: usize,
}

// Read the existing snapshot counters without taking the agenda's count
// of new activations. The engine owns that count for its random stream.
fn clock(store: &impl serde::Serialize, field: &str) -> usize {
    let state = serde_json::to_value(store).unwrap();
    usize::try_from(state[field].as_u64().unwrap()).unwrap()
}

impl History {
    pub fn observe(&mut self, net: &ReteNetwork, fired: Option<ActivationId>) -> Step {
        let mut step = Step::default();
        let mut parents = HashMap::new();
        // Only children in the same join under the very same nonempty
        // prefix share a header. Do not group by depth, fact or rule alone.
        let root = net.beta.root_id();
        let mut groups = HashMap::<_, (usize, usize)>::new();
        for (node, _) in net.beta.iter_nodes() {
            let Some(memory) = net.beta.memory_id_for_node(node) else {
                continue;
            };
            for id in net.beta.get_memory(memory).unwrap().iter() {
                let token = net.token_store.get(id).unwrap();
                assert_eq!(token.owner_node, node);
                assert!(parents.insert(id, (token.parent, node)).is_none());
                let new = usize::from(!self.parents.contains_key(&id));
                step.born += new;
                step.payload += size_of::<Token>();
                // The programs bind at most two scalar fields per join.
                assert!(!token.values.spilled());
                if let Some(parent) = token.parent {
                    if net.token_store.get(parent).unwrap().owner_node != root {
                        let group = groups.entry((parent, node)).or_default();
                        group.0 += 1;
                        group.1 += new;
                    }
                }
            }
        }
        step.tokens = parents.len();
        assert_eq!(step.tokens, net.token_store.len());
        self.births += step.born;
        assert_eq!(
            self.births,
            clock(&net.token_store, "next_birth"),
            "unobserved token activity"
        );
        for (width, new) in groups.into_values().filter(|(width, _)| *width > 1) {
            step.widths.push(width);
            step.repeated_births += new.min(width - 1);
            step.token_bytes += (width - 1) * (size_of::<Option<TokenId>>() + size_of::<NodeId>());
        }
        step.widths.sort_unstable();

        // The highest removed token in each subtree is a root. Every
        // descendant also lost its direct parent in this withdrawal.
        let mut withdrawn = HashMap::<_, usize>::new();
        for (id, &(parent, node)) in &self.parents {
            if !parents.contains_key(id) {
                step.removed += 1;
                if let Some(p) = parent.filter(|p| !parents.contains_key(p)) {
                    step.descendants += 1;
                    *withdrawn.entry((p, node)).or_default() += 1;
                }
            }
        }
        step.withdrawn_widths = withdrawn.into_values().filter(|&w| w > 1).collect();
        step.withdrawn_widths.sort_unstable();
        self.parents = parents;
        self.observe_agenda(net, fired, &mut step);
        step
    }

    fn observe_agenda(&mut self, net: &ReteNetwork, fired: Option<ActivationId>, step: &mut Step) {
        let mut pending = HashSet::new();
        let mut first = HashMap::new();
        for a in net.agenda.iter_ordered() {
            assert!(pending.insert(a.id));
            step.payload += size_of::<Activation>();
            if a.recency.spilled() {
                step.payload += a.recency.capacity() * size_of::<RecencyTag>();
            }
            let token = net.token_store.get(a.token).unwrap();
            if matches!(
                net.beta.get_node(token.owner_node),
                Some(BetaNode::Negative { .. })
            ) {
                step.negative += 1;
            }
            if !positive_path(net, a.token) {
                continue;
            }
            let parent = token.parent.unwrap();
            if net.token_store.get(parent).unwrap().parent.is_none() {
                continue;
            }
            // A positive terminal sibling can also repeat the rule fields
            // and prefix recency. Identity, last fact, sequence and ordering
            // work remain per activation. Do not count the token fields twice.
            let prefix = &a.recency[..a.recency.len() - 1];
            let common = (a.salience, a.complexity, prefix);
            if let Some(previous) = first.insert((parent, token.owner_node, a.rule), common) {
                assert_eq!(common, previous);
                step.terminal_repeats += 1;
                step.terminal_bytes += size_of::<RuleId>()
                    + size_of::<Salience>()
                    + size_of::<u16>()
                    + std::mem::size_of_val(prefix);
            }
        }
        step.pending = pending.len();
        assert_eq!(step.pending, net.agenda.len());
        if let Some(id) = fired {
            assert!(self.pending.remove(&id));
            assert!(!pending.contains(&id));
            step.fired = 1;
        }
        step.cancelled = self.pending.difference(&pending).count();
        step.created = pending.difference(&self.pending).count();
        self.created += step.created;
        assert_eq!(
            self.created,
            clock(&net.agenda, "next_seq"),
            "unobserved activation"
        );
        self.pending = pending;
    }
}

fn positive_path(net: &ReteNetwork, mut id: TokenId) -> bool {
    loop {
        let token = net.token_store.get(id).unwrap();
        let Some(parent) = token.parent else {
            return token.owner_node == net.beta.root_id();
        };
        if !matches!(
            net.beta.get_node(token.owner_node),
            Some(BetaNode::Join {
                sequence: None,
                host_tests: None,
                ..
            })
        ) {
            return false;
        }
        id = parent;
    }
}
