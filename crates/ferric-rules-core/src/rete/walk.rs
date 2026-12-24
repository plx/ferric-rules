//! The walk of a fact through the [walked patterns](crate::pattern_walk) of its
//! relation, a port of `FactPatternMatch` in CLIPS's `factmch.c`.
//!
//! CLIPS goes through the pattern network depth first, newest sibling first. A
//! node that matches any number of fields tries every length, longest first, and
//! goes on to the nodes below it with each. A match enters the joins as soon as
//! the walk gets to the end of its pattern, before the next test is evaluated.

use smallvec::SmallVec;

use super::{
    check_join_fields, check_split_join_test, get_slot_value, BetaNode, BindingSet, FactId,
    JoinTest, JoinTestType, MatchHost, NetworkDrive, NodeId, PatternNodeId, Place, PredicateMatch,
    SlotIndex, SplitLengths, TestOutcome, Token, TokenId, ValueRef, VarId,
};
use crate::alpha::{check_field_test, field_test_error, AlphaMemoryId, AlphaNode};
use crate::comparison::non_number;
use crate::pattern_walk::{
    place_of, Check, FieldView, Marker, WalkEnd, WalkNode, WalkPart, WalkTree, WalkedTest,
};

/// Siblings that the walk still has to visit.
struct Level<'t> {
    nodes: &'t [WalkNode],
    /// The length that the first of them took last, if it tries several.
    length: Option<usize>,
    /// How much of the way here is common to all of them.
    markers: usize,
    place: usize,
}

impl<H: MatchHost> NetworkDrive<H> {
    /// Walk a fact through a tree and keep the matches it finds. Those of the
    /// arriving fact enter the joins in turn with those of other patterns.
    pub(super) fn walk_patterns(&mut self, tree: &WalkTree, fact_id: FactId) {
        let mut markers = SmallVec::<[Marker; 4]>::new();
        let mut place = Place::new();
        let mut levels = vec![Level {
            nodes: &tree.roots,
            length: None,
            markers: 0,
            place: 0,
        }];
        while let Some(level) = levels.last_mut() {
            if self.partial_match_limit_exceeded {
                return;
            }
            let Some((node, later)) = level.nodes.split_first() else {
                levels.pop();
                continue;
            };
            markers.truncate(level.markers);
            place.truncate(level.place);
            if node.step.shape.choice.is_some() {
                let length = match level.length {
                    Some(length) => length.checked_sub(1),
                    None => self
                        .host
                        .facts()
                        .get(fact_id)
                        .and_then(|entry| node.step.shape.longest(&entry.fact, &markers)),
                };
                level.length = length;
                let Some(length) = length else {
                    level.nodes = later;
                    continue;
                };
                markers.push(node.step.shape.marker(length));
            } else {
                level.nodes = later;
            }
            place.extend(place_of(node, node.step.shape.length_in(&markers)));
            self.advance(Some(&place), fact_id);
            match self.check_node(node, fact_id, &markers) {
                TestOutcome::Pass => {}
                TestOutcome::Fail => continue,
                TestOutcome::Error => {
                    // CLIPS keeps its error flag while the node tries shorter
                    // lengths, so none of them passes.
                    if node.step.shape.choice.is_some() {
                        if let Some(level) = levels.last_mut() {
                            level.nodes = later;
                            level.length = None;
                        }
                    }
                    continue;
                }
            }
            self.end_patterns(&node.ends, fact_id, &markers, &place);
            if !node.children.is_empty() {
                levels.push(Level {
                    nodes: &node.children,
                    length: None,
                    markers: markers.len(),
                    place: place.len(),
                });
            }
        }
    }

    /// Run the tests of a node, the field count of its slot first.
    fn check_node(&mut self, node: &WalkNode, fact_id: FactId, markers: &[Marker]) -> TestOutcome {
        let fits = self
            .host
            .facts()
            .get(fact_id)
            .is_some_and(|entry| node.step.shape.fits(&entry.fact, markers));
        if !fits {
            return TestOutcome::Fail;
        }
        self.run_checks(WalkPart::Node(node), fact_id, markers)
    }

    /// Run the tests of a part of the walk in order up to the first one that
    /// does not pass. The host takes note of an error.
    fn run_checks(
        &mut self,
        part: WalkPart<'_>,
        fact_id: FactId,
        markers: &[Marker],
    ) -> TestOutcome {
        let checks = part.checks();
        for check in &checks.tests {
            // Only a host call ends the borrow of the fact, so each test looks
            // at its fields anew.
            let Some(entry) = self.host.facts().get(fact_id) else {
                return TestOutcome::Fail;
            };
            let Some(view) = FieldView::new(checks, &entry.fact, markers) else {
                return TestOutcome::Fail;
            };
            let field = |slot| view.get(slot);
            let outcome = match check {
                Check::Constant(test) => {
                    let outcome = check_field_test(test, &field);
                    if outcome == TestOutcome::Error {
                        let error = field_test_error(test, &field);
                        drop(view);
                        if let Some(error) = error {
                            let rules = self.beta.rules_with(&part.patterns());
                            self.host.comparison_error(error, &rules);
                        }
                    }
                    outcome
                }
                Check::Expression { rule, expression } => {
                    let mut bindings = BindingSet::new();
                    for &(slot, variable) in &expression.variables {
                        if let Some(value) = field(slot) {
                            bindings.set(variable, ValueRef::new(value.clone()));
                        }
                    }
                    drop(view);
                    let token = Token {
                        fact: Some(fact_id),
                        bindings,
                        parent: None,
                        owner_node: self.beta.root_id(),
                    };
                    self.host.test(PredicateMatch {
                        rule: *rule,
                        condition_index: expression.condition_index,
                        node: None,
                        parent_token: None,
                        walked: Some(WalkedTest(part)),
                        fact: Some(fact_id),
                        token: &token,
                    })
                }
            };
            if !outcome.passed() {
                return outcome;
            }
        }
        TestOutcome::Pass
    }

    /// Keep a match of the patterns that end at one node and let it enter the joins
    /// in its `place`. Without an arriving fact, only keep it.
    ///
    /// These are one pattern to CLIPS, but each has a memory of its own, because
    /// their fields have other places or they have tests that CLIPS drops.
    fn end_patterns(
        &mut self,
        ends: &[WalkEnd],
        fact_id: FactId,
        markers: &[Marker],
        place: &Place,
    ) {
        let mut accepted = SmallVec::<[(AlphaMemoryId, Option<SplitLengths>); 1]>::new();
        for end in ends {
            let outcome = self.run_checks(WalkPart::End(end), fact_id, markers);
            if !outcome.passed() {
                continue;
            }
            if end.checks.sequence.is_some() && !self.admits_listed_facts(1, |_| None) {
                return;
            }
            let (rete, facts) = self.host.split();
            let Some(entry) = facts.get(fact_id) else {
                return;
            };
            let Some(view) = FieldView::new(&end.checks, &entry.fact, markers) else {
                continue;
            };
            let lengths = view.lengths();
            rete.alpha
                .accept(end.memory, fact_id, &entry.fact, lengths.clone());
            accepted.push((end.memory, lengths));
        }
        let (Some(arriving), Some(end), false) =
            (&mut self.arriving, ends.first(), accepted.is_empty())
        else {
            return;
        };
        arriving.place.clone_from(place);
        // Nodes that need no walk can be entered from the same pattern. They read
        // another memory, but take the match here too, in the order of all nodes.
        let pattern = end.pattern;
        let turn = self.take_turn(pattern, place);
        let mut index = self.beta.patterns.node(pattern).subscribers.len();
        while index > 0 {
            index -= 1;
            let node = self.beta.patterns.node(pattern).subscribers[index];
            let memory = self.beta.pattern_entry(node).map(|(_, memory)| memory);
            if let Some((_, lengths)) = accepted.iter().find(|it| Some(it.0) == memory) {
                match lengths {
                    Some(lengths) => self.right_activate_split(node, fact_id, lengths),
                    None => self.right_activate(node, fact_id),
                }
            } else if turn {
                if let Some(node) = self.pattern_subscriber(pattern, index, fact_id) {
                    self.right_activate(node, fact_id);
                }
            } else {
                while let Some(split) =
                    self.next_split(|split| split.node == node && split.place == *place)
                {
                    self.enter_split(split, fact_id);
                }
            }
        }
    }

    /// Take the turn of a pattern with one match, which comes at `place`, if it is
    /// still to come.
    fn take_turn(&mut self, pattern: PatternNodeId, place: &Place) -> bool {
        let Some(arriving) = &mut self.arriving else {
            return false;
        };
        // Those before it are over, so it is among the next ones.
        let turns = &mut arriving.turns;
        let next = turns.iter().rev().take_while(|turn| turn.place == *place);
        let mut own = next.map(|turn| turn.pattern == pattern && turn.error.is_none());
        let Some(before) = own.position(|own| own) else {
            return false;
        };
        turns.remove(turns.len() - 1 - before);
        true
    }

    /// Offer one split of a new fact to the partial matches on the left of a
    /// pattern node, newest first.
    fn right_activate_split(&mut self, node: NodeId, fact_id: FactId, lengths: &SplitLengths) {
        let (rete, facts) = self.host.split();
        let Some(entry) = facts.get(fact_id) else {
            return;
        };
        let parents = rete.right_parent_candidates(node, &entry.fact);
        match rete.beta.get_node(node) {
            Some(BetaNode::Join { .. }) => {
                for parent in parents {
                    self.join_split(node, parent, fact_id, lengths);
                }
            }
            Some(searching) if searching.search().is_some() => {
                self.search_right(node, &parents, fact_id, Some(lengths));
            }
            _ => {}
        }
    }

    /// Join one accepted split of a fact with a partial match.
    pub(super) fn join_split(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: &SplitLengths,
    ) {
        // An earlier split's propagation can remove the partial match.
        match self.check_match(node, parent, fact_id, Some(lengths)) {
            TestOutcome::Pass => {}
            TestOutcome::Fail => return,
            TestOutcome::Error => {
                self.report_join_error(node, parent, fact_id, Some(lengths));
                return;
            }
        }
        let Some(BetaNode::Join {
            bindings,
            fact_binding,
            ..
        }) = self.beta.get_node(node)
        else {
            return;
        };
        let (bindings, address) = (bindings.clone(), self.bound_address(*fact_binding, fact_id));
        if let Some(mut extracted) =
            self.extend_bindings(node, parent, fact_id, Some(lengths), &bindings)
        {
            if let Some((variable, address)) = address {
                extracted.set(variable, address);
            }
            self.emit_join_match(node, parent, fact_id, extracted, Some(lengths.clone()));
        }
    }

    /// Read a fact, or one split of it, as the tests of a pattern node number
    /// its fields.
    pub(super) fn view(
        &self,
        node: NodeId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
    ) -> Option<FieldView<'_>> {
        let (BetaNode::Join { sequence, .. }
        | BetaNode::Negative { sequence, .. }
        | BetaNode::Exists { sequence, .. }) = self.beta.get_node(node)?
        else {
            return None;
        };
        let fact = &self.host.facts().get(fact_id)?.fact;
        Some(match (sequence, lengths) {
            (Some(sequence), Some(lengths)) => FieldView::Split(sequence.project(fact, lengths)?),
            _ => FieldView::Physical(fact),
        })
    }

    /// Evaluate the join tests of a node for one match.
    pub(super) fn check_match(
        &self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
    ) -> TestOutcome {
        let Some(
            BetaNode::Join { tests, .. }
            | BetaNode::Negative { tests, .. }
            | BetaNode::Exists { tests, .. },
        ) = self.beta.get_node(node)
        else {
            return TestOutcome::Fail;
        };
        let (Some(token), Some(view)) = (
            self.token_store.get(parent),
            self.view(node, fact_id, lengths),
        ) else {
            return TestOutcome::Fail;
        };
        tests
            .iter()
            .map(|test| check_view(&view, &token.bindings, test))
            .find(|outcome| !outcome.passed())
            .unwrap_or(TestOutcome::Pass)
    }

    /// The bindings of a partial match with the given fields of a fact.
    pub(super) fn extend_bindings(
        &self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
        fields: &[(SlotIndex, VarId)],
    ) -> Option<BindingSet> {
        let mut bindings = self.token_store.get(parent)?.bindings.clone();
        let view = self.view(node, fact_id, lengths)?;
        for &(slot, variable) in fields {
            if let Some(value) = view.get(slot) {
                bindings.set(variable, ValueRef::new(value.clone()));
            }
        }
        Some(bindings)
    }

    /// Report a constant test of the alpha network that is an error.
    #[cold]
    pub(super) fn report_constant_error(&mut self, node: NodeId, fact_id: FactId) {
        let Some(entry) = self.host.facts().get(fact_id) else {
            return;
        };
        let Some(AlphaNode::ConstantTest { test, .. }) = self.alpha.get_node(node) else {
            return;
        };
        let field = |slot| get_slot_value(&entry.fact, slot);
        let (Some(error), Some(memory)) = (
            field_test_error(test, &field),
            self.alpha.erring_memory(node, &entry.fact),
        ) else {
            return;
        };
        let patterns = self.beta.patterns.nodes_for_memory(memory);
        let ends: Vec<_> = patterns.iter().map(|&pattern| (pattern, memory)).collect();
        let rules = self.beta.rules_with(&ends);
        self.host.comparison_error(error, &rules);
    }

    /// Report a join test that is an error for one match.
    #[cold]
    pub(super) fn report_join_error(
        &mut self,
        node: NodeId,
        parent: TokenId,
        fact_id: FactId,
        lengths: Option<&SplitLengths>,
    ) {
        let Some(
            BetaNode::Join { tests, .. }
            | BetaNode::Negative { tests, .. }
            | BetaNode::Exists { tests, .. },
        ) = self.beta.get_node(node)
        else {
            return;
        };
        let (Some(token), Some(view)) = (
            self.token_store.get(parent),
            self.view(node, fact_id, lengths),
        ) else {
            return;
        };
        let error = tests.iter().find_map(|test| {
            let JoinTestType::Compare(comparison) = test.test_type else {
                return None;
            };
            let erring = check_view(&view, &token.bindings, test) == TestOutcome::Error;
            let bound = token.bindings.get(test.beta_var);
            erring.then(|| {
                comparison.error(
                    view.get(test.alpha_slot).and_then(non_number),
                    bound.and_then(|value| non_number(value)),
                )
            })?
        });
        drop(view);
        if let Some(error) = error {
            let rules = self.beta.rules_below([node]);
            self.host.comparison_error(error, &rules);
        }
    }
}

/// Evaluate a join test on a fact or on one split of it.
fn check_view(view: &FieldView<'_>, bindings: &BindingSet, test: &JoinTest) -> TestOutcome {
    match view {
        FieldView::Physical(fact) => check_join_fields(
            |slot| get_slot_value(fact, slot),
            Some(bindings),
            std::slice::from_ref(test),
        ),
        FieldView::Split(split) => check_split_join_test(split, bindings, test),
    }
}
