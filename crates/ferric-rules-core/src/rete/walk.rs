//! The walk of a fact through the [walked patterns](crate::pattern_walk) of its
//! relation, a port of `FactPatternMatch` in CLIPS's `factmch.c`.
//!
//! CLIPS goes through the pattern network depth first, newest sibling first. A
//! node that matches any number of fields tries every length, longest first, and
//! goes on to the nodes below it with each. A match enters the joins as soon as
//! the walk gets to the end of its pattern, before the next test is evaluated.

use smallvec::SmallVec;

use super::{
    check_join_fields, check_split_join_test, get_slot_value, AlphaMemoryId, BetaNode, BindingSet,
    ComparisonError, FactId, JoinTest, JoinTestType, MatchHost, NetworkDrive, NodeId,
    PatternNodeId, Place, PredicateMatch, SlotIndex, SplitLengths, TestOutcome, Token, TokenId,
    UnmatchedFacts, ValueRef, VarId,
};
use crate::alpha::{check_field_test, field_test_error, AlphaEntryType, AlphaNode};
use crate::comparison::non_number;
use crate::pattern_walk::{
    place_of, Check, Checks, FieldView, Marker, WalkEnd, WalkNode, WalkTree,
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
    /// Walk a fact through a tree and keep the matches it finds. With `enter`,
    /// they enter the joins in turn with those of other patterns.
    pub(super) fn walk_patterns(&mut self, tree: &WalkTree, fact_id: FactId, enter: bool) {
        let mut markers = SmallVec::<[Marker; 4]>::new();
        let mut place = Place::new();
        let mut levels = vec![Level {
            nodes: &tree.roots,
            length: None,
            markers: 0,
            place: 0,
        }];
        while let Some(level) = levels.last_mut() {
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
            if enter {
                self.advance(Some(&place), fact_id);
            }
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
            for end in &node.ends {
                self.end_pattern(end, fact_id, &markers, enter.then_some(&place));
            }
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

    /// Match the facts that are there before a rule against its new patterns.
    pub(super) fn match_present_facts(&mut self, unmatched: &UnmatchedFacts) {
        let UnmatchedFacts { walks, errors } = unmatched;
        if walks.is_empty() && errors.is_empty() {
            return;
        }
        let mut trees: Vec<(AlphaEntryType, _)> = Vec::new();
        let memories: Vec<_> = walks.iter().map(|(_, memory)| *memory).collect();
        for (relation, _) in walks {
            if trees.iter().all(|(other, _)| other != relation) {
                let tree = self.alpha.walk_tree(relation, Some(&memories));
                trees.push((relation.clone(), tree));
            }
        }
        let mut facts: Vec<_> = self
            .host
            .facts()
            .iter()
            .map(|(id, entry)| {
                let relation = AlphaEntryType::of(&entry.fact);
                let tree = trees.iter().find(|(other, _)| *other == relation);
                (entry.timestamp, id, tree.map(|(_, tree)| tree))
            })
            .collect();
        facts.sort_unstable_by_key(|(timestamp, _, _)| *timestamp);
        let mut erring = rustc_hash::FxHashMap::<FactId, Vec<NodeId>>::default();
        for &(fact, test) in errors {
            erring.entry(fact).or_default().push(test);
        }
        for (_, fact, tree) in facts {
            for test in erring.remove(&fact).into_iter().flatten() {
                self.report_constant_error(test, fact);
            }
            if let Some(tree) = tree {
                self.walk_patterns(tree, fact, false);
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
        let (outcome, error) = self.run_checks(&node.checks, fact_id, markers);
        if let Some(error) = error {
            let mut ends = Vec::new();
            let mut pending = vec![node];
            while let Some(node) = pending.pop() {
                ends.extend(node.ends.iter().map(|end| (end.pattern, end.memory)));
                pending.extend(&node.children);
            }
            self.report_pattern_error(error, &ends);
        }
        outcome
    }

    /// Run tests in order up to the first one that does not pass. The host has
    /// taken note of its own errors; that of a comparison is returned.
    fn run_checks(
        &mut self,
        checks: &Checks,
        fact_id: FactId,
        markers: &[Marker],
    ) -> (TestOutcome, Option<ComparisonError>) {
        for check in &checks.tests {
            // Only a host call ends the borrow of the fact, so each test looks
            // at its fields anew.
            let Some(entry) = self.host.facts().get(fact_id) else {
                return (TestOutcome::Fail, None);
            };
            let Some(view) = FieldView::new(checks, &entry.fact, markers) else {
                return (TestOutcome::Fail, None);
            };
            let field = |slot| view.get(slot);
            let outcome = match check {
                Check::Constant(test) => {
                    let outcome = check_field_test(test, &field);
                    if outcome == TestOutcome::Error {
                        return (outcome, field_test_error(test, &field));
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
                        parent_token: None,
                        token: &token,
                    })
                }
            };
            if !outcome.passed() {
                return (outcome, None);
            }
        }
        (TestOutcome::Pass, None)
    }

    /// Keep a match of a pattern and let it enter the joins in its `place`.
    fn end_pattern(
        &mut self,
        end: &WalkEnd,
        fact_id: FactId,
        markers: &[Marker],
        place: Option<&Place>,
    ) {
        let &WalkEnd {
            memory, pattern, ..
        } = end;
        let (outcome, error) = self.run_checks(&end.checks, fact_id, markers);
        if let Some(error) = error {
            self.report_pattern_error(error, &[(pattern, memory)]);
        }
        if !outcome.passed() {
            return;
        }
        let (rete, facts) = self.host.split();
        let Some(entry) = facts.get(fact_id) else {
            return;
        };
        let Some(view) = FieldView::new(&end.checks, &entry.fact, markers) else {
            return;
        };
        let lengths = view.lengths();
        rete.alpha
            .accept(memory, fact_id, &entry.fact, lengths.clone());
        let Some(place) = place else { return };
        if let Some(arriving) = &mut self.arriving {
            arriving.place.clone_from(place);
        }
        let mut index = self.beta.patterns.node(pattern).subscribers.len();
        while index > 0 {
            index -= 1;
            let node = self.beta.patterns.node(pattern).subscribers[index];
            if self.beta.pattern_entry(node) == Some((pattern, memory)) {
                match &lengths {
                    Some(lengths) => self.right_activate_split(node, fact_id, lengths),
                    None => self.right_activate(node, fact_id),
                }
            }
        }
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
                let owns_batch = self.begin_ncc_result_batch();
                for parent in parents {
                    self.join_split(node, parent, fact_id, lengths);
                }
                if owns_batch {
                    self.flush_ncc_result_batch();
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
    fn view(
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
        self.report_pattern_error(error, &ends);
    }

    #[cold]
    fn report_pattern_error(
        &mut self,
        error: ComparisonError,
        ends: &[(PatternNodeId, AlphaMemoryId)],
    ) {
        let beta = &self.beta;
        let nodes = ends.iter().flat_map(|&(pattern, memory)| {
            let subscribers = beta.patterns.node(pattern).subscribers.iter().copied();
            subscribers.filter(move |&node| beta.pattern_entry(node) == Some((pattern, memory)))
        });
        let rules = beta.rules_below(nodes);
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
