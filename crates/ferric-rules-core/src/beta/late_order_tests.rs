//! The orders of late nodes, compared with nodes that keep a list of their own as in
//! CLIPS.

use std::collections::VecDeque;

use proptest::prelude::*;

use super::*;
use crate::token::{BoundValues, Token};

struct Node {
    /// Its ID, and whether it gets tokens from the right.
    id: (NodeId, bool),
    seen: VecDeque<TokenId>,
    /// The tokens that were there before it, in the order in which it copied them.
    copied: Vec<TokenId>,
}

/// A memory and the nodes below it.
struct Copies {
    store: TokenStore,
    memory: BetaMemory,
    nodes: Vec<Node>,
    next_node: u32,
}

impl Copies {
    fn new(from_right: bool) -> Self {
        Self {
            store: TokenStore::new(),
            memory: BetaMemory::new(BetaMemoryId(0)),
            nodes: vec![Node {
                id: (NodeId(0), from_right),
                seen: VecDeque::new(),
                copied: Vec::new(),
            }],
            next_node: 1,
        }
    }

    fn add_token(&mut self) {
        let token = self.store.insert(Token {
            fact: None,
            values: BoundValues::new(),
            parent: None,
            owner_node: NodeId(0),
        });
        self.memory.insert(token);
        for node in &mut self.nodes {
            if node.id.1 {
                node.seen.push_back(token);
            } else {
                node.seen.push_front(token);
            }
        }
    }

    fn remove_token(&mut self, index: usize) {
        let token = self.memory.tokens.iter().copied().nth(index);
        if let Some(token) = token {
            self.store.remove(token);
            self.memory.remove(token);
            for node in &mut self.nodes {
                node.seen.retain(|&it| it != token);
                node.copied.retain(|&it| it != token);
            }
        }
    }

    /// Add a node that copies the matches of another one.
    fn add_node(&mut self, sibling: usize, from_right: bool) {
        let sibling = &self.nodes[sibling];
        let mut seen = sibling.seen.clone();
        let copied = seen.iter().copied().collect();
        if !from_right {
            seen.make_contiguous().reverse();
        }
        let id = (NodeId(self.next_node), from_right);
        self.next_node += 1;
        let newest = self.memory.iter().next();
        if let Some(newest) = newest {
            let times = (self.store.birth(newest), self.store.tick());
            self.memory.copy_order(id, Some(sibling.id), times);
        }
        self.nodes.push(Node { id, seen, copied });
    }

    fn retain_nodes(&mut self, mut keep: impl FnMut(usize) -> bool) {
        let mut index = 0..;
        self.nodes.retain(|_| keep(index.next().unwrap()));
        let retained = self.nodes.iter().map(|node| node.id.0).collect();
        self.memory.retain_orders(&retained, &self.store);
    }

    /// Compare what each node sees of all tokens and of some, and when it copied them.
    fn check(&self) {
        for Node { id, seen, copied } in &self.nodes {
            let copy = |token| self.memory.late_copy(id.0, self.store.birth(token));
            let copies: Vec<_> = copied.iter().map(|&it| copy(it).unwrap()).collect();
            assert!(
                copies
                    .windows(2)
                    .all(|pair| pair[0].0 == pair[1].0 && pair[0].1 > pair[1].1),
                "{id:?}"
            );
            let later = seen.iter().filter(|token| !copied.contains(token));
            assert!(later.copied().all(|token| copy(token).is_none()), "{id:?}");
            for step in 1..4 {
                let some: Vec<_> = self.memory.iter().step_by(step).collect();
                let mut expected = seen.clone();
                expected.retain(|token| some.contains(token));
                let birth = |token| self.store.birth(token);
                let arranged = self.memory.arrange(*id, some.into(), birth);
                assert_eq!(expected, arranged.to_vec(), "{id:?}");
            }
        }
    }
}

#[test]
fn late_nodes_share_what_they_have_copied() {
    let mut copies = Copies::new(false);
    for sibling in 0..100 {
        copies.add_token();
        copies.add_node(sibling, false);
    }
    copies.check();
    let orders = &copies.memory.late_orders;
    assert_eq!(orders.len(), 100);
    // Few steps lead from the last order to the bit of the oldest token.
    let (last, _) = copies.nodes[100].id;
    let mut order = &orders[&last];
    assert_eq!(order.depth, 99);
    let mut steps = 0;
    while let Some(next) = order.skipped {
        order = &orders[&next];
        steps += 1;
    }
    assert!(steps <= 14, "{steps} steps");
    assert!(copies.memory.holder(Some(&orders[&last]), 0).is_none());

    // A copy without a token in between leads to the same orders.
    copies.add_node(100, false);
    copies.check();
    let (next, _) = copies.nodes[101].id;
    assert_eq!(copies.memory.late_orders[&next].depth, 99);

    // Each token keeps its place without the nodes in between.
    copies.retain_nodes(|index| index == 100);
    copies.check();
    assert_eq!(copies.memory.late_orders.len(), 100);
    // The orders of nodes between two of the tokens that are left are of no use.
    for _ in 0..90 {
        copies.remove_token(5);
    }
    copies.add_node(0, false);
    copies.retain_nodes(|index| index == 0);
    copies.check();
    assert_eq!(copies.memory.late_orders.len(), 10);
    copies.memory.clear();
    assert!(copies.memory.late_orders.is_empty());
}

#[derive(Clone, Debug)]
enum Step {
    AddToken,
    RemoveToken(prop::sample::Index),
    AddNode(prop::sample::Index, bool),
    RemoveNode(prop::sample::Index),
}

fn step() -> impl Strategy<Value = Step> {
    let index = any::<prop::sample::Index>;
    prop_oneof![
        3 => Just(Step::AddToken),
        1 => index().prop_map(Step::RemoveToken),
        2 => (index(), prop::bool::weighted(0.2))
            .prop_map(|(sibling, from_right)| Step::AddNode(sibling, from_right)),
        1 => index().prop_map(Step::RemoveNode),
    ]
}

proptest! {
    #[test]
    fn late_nodes_see_tokens_like_nodes_with_a_list(
        from_right: bool,
        steps in prop::collection::vec(step(), 1..60),
    ) {
        let mut copies = Copies::new(from_right);
        for step in steps {
            match step {
                Step::AddToken => copies.add_token(),
                Step::RemoveToken(index) => {
                    if !copies.memory.is_empty() {
                        copies.remove_token(index.index(copies.memory.len()));
                    }
                }
                Step::AddNode(sibling, from_right) => {
                    copies.add_node(sibling.index(copies.nodes.len()), from_right);
                }
                Step::RemoveNode(index) => {
                    if copies.nodes.len() > 1 {
                        let removed = index.index(copies.nodes.len());
                        copies.retain_nodes(|index| index != removed);
                    }
                }
            }
            copies.check();
            for order in copies.memory.late_orders.values() {
                prop_assert_eq!(
                    copies.memory.steps_from(order.copied),
                    (order.depth, order.skipped)
                );
            }
        }
    }
}
