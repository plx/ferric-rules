//! Activation creation order is separate from agenda depth/breadth ranking.
use super::test_host::{condition, TestHost};
use crate::{
    AlphaEntryType, AtomKey, CompilableCondition, CompilablePattern, ConflictResolutionStrategy,
    ConstantTest, ConstantTestType, ExpressionKey, ExpressionToken, Fact, FactId, PatternNodeKey,
    PatternPath, ReteCompiler, ReteNetwork, RuleId, Salience, SequenceField, SequencePattern,
    SequenceSegment, SequenceSource, SlotIndex, StringEncoding, SymbolTable, Value,
};

const STRATEGIES: [ConflictResolutionStrategy; 2] = [
    ConflictResolutionStrategy::Depth,
    ConflictResolutionStrategy::Breadth,
];

/// A pattern node for the `field`-th field, which must equal `value` if there
/// is one.
pub(super) fn node(field: usize, value: Option<i64>) -> PatternNodeKey {
    let test = |value| ExpressionKey::new(ExpressionToken::Constant(AtomKey::Integer(value)));
    PatternNodeKey {
        field,
        tests: value.map(test).into_iter().collect(),
        ..PatternNodeKey::relation()
    }
}

pub(super) fn path(nodes: Vec<PatternNodeKey>) -> PatternPath {
    PatternPath {
        nodes,
        variables: vec![],
        shared: true,
    }
}

pub(super) struct Network {
    pub(super) host: TestHost,
    pub(super) compiler: ReteCompiler,
    pub(super) symbols: SymbolTable,
}

impl Network {
    pub(super) fn new(strategy: ConflictResolutionStrategy) -> Self {
        Self {
            host: TestHost {
                rete: ReteNetwork::with_strategy(strategy),
                ..TestHost::default()
            },
            compiler: ReteCompiler::new(),
            symbols: SymbolTable::new(),
        }
    }

    pub(super) fn pattern(&mut self, relation: &str, bind: bool) -> CompilablePattern {
        let relation = self
            .symbols
            .intern_symbol(relation, StringEncoding::Ascii)
            .unwrap();
        let variable_slots = if bind {
            vec![(
                SlotIndex::Ordered(0),
                self.symbols
                    .intern_symbol("x", StringEncoding::Ascii)
                    .unwrap(),
            )]
        } else {
            vec![]
        };
        CompilablePattern {
            fact_variable: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            sequence: None,
            variable_slots,
            negated_variable_slots: vec![],
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
            join_key: None,
        }
    }

    /// `(item 1 $?)`, or `(item ?x $?)` without a value.
    pub(super) fn item(&mut self, value: Option<i64>) -> CompilablePattern {
        let mut pattern = self.pattern("item", value.is_none());
        pattern
            .constant_tests
            .extend(value.map(|value| ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::Equal(AtomKey::Integer(value)),
            }));
        pattern.path = Some(path(vec![node(1, value)]));
        pattern
    }

    /// `(item $? ?x $?)`, or `(item $? 1 $?)` with a value.
    pub(super) fn any_item(&mut self, value: Option<i64>) -> CompilablePattern {
        let mut pattern = self.pattern("item", false);
        let field = SlotIndex::Ordered(1);
        if value.is_none() {
            let variable = self.symbols.intern_symbol("x", StringEncoding::Ascii);
            pattern.variable_slots.push((field, variable.unwrap()));
        }
        pattern.sequence = Some(SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: vec![
                    SequenceField::Multi,
                    SequenceField::Single,
                    SequenceField::Multi,
                ],
            }],
            tests: value
                .map(|value| ConstantTest {
                    slot: field,
                    test_type: ConstantTestType::Equal(AtomKey::Integer(value)),
                })
                .into_iter()
                .collect(),
        });
        let capture = |field, ends_slot| PatternNodeKey {
            multifield: Some(1 - field / 2),
            ends_slot,
            ..node(field, None)
        };
        let mut nodes = vec![capture(1, false)];
        nodes.extend(value.map(|value| node(2, Some(value))));
        nodes.push(capture(3, true));
        pattern.path = Some(path(nodes));
        pattern
    }

    fn install(&mut self, id: u32, patterns: Vec<CompilablePattern>) {
        let conditions: Vec<_> = patterns
            .into_iter()
            .map(CompilableCondition::Pattern)
            .collect();
        self.install_conditions(id, &conditions);
    }

    pub(super) fn install_conditions(&mut self, id: u32, conditions: &[CompilableCondition]) {
        let plan = self
            .compiler
            .plan_conditions(Salience::DEFAULT, conditions.to_vec())
            .unwrap();
        let (_, priming) = self.compiler.build_condition_plan(
            &mut self.host.rete,
            &self.host.facts,
            RuleId(id),
            plan,
        );
        self.host.drive().prime_rule(&priming);
    }

    pub(super) fn assert(&mut self, relation: &str, fields: &[i64]) -> FactId {
        let relation = self
            .symbols
            .intern_symbol(relation, StringEncoding::Ascii)
            .unwrap();
        let id = self.host.facts.assert_ordered(
            relation,
            fields.iter().copied().map(Value::Integer).collect(),
        );
        self.host.assert(id);
        id
    }

    pub(super) fn retract(&mut self, id: FactId) {
        self.host.retract(id);
    }

    pub(super) fn drain(&mut self) -> Vec<(u32, Vec<i64>)> {
        let mut results = Vec::new();
        while let Some(activation) = self.host.rete.agenda.pop() {
            let fields = self
                .host
                .rete
                .token_store
                .collect_all_facts(activation.token)
                .iter()
                .flat_map(|id| {
                    let Fact::Ordered(fact) = &self.host.facts.get(*id).unwrap().fact else {
                        unreachable!()
                    };
                    fact.fields.iter().filter_map(|value| match value {
                        Value::Integer(value) => Some(*value),
                        _ => None,
                    })
                })
                .collect();
            results.push((activation.rule.0, fields));
        }
        results
    }

    /// The rules of all activations, oldest activation first.
    fn creation_order(&mut self) -> Vec<u32> {
        let mut rules = self.rules();
        if self.host.rete.agenda.strategy() == ConflictResolutionStrategy::Depth {
            rules.reverse();
        }
        rules
    }

    pub(super) fn rules(&mut self) -> Vec<u32> {
        self.drain().into_iter().map(|(rule, _)| rule).collect()
    }

    /// The rules of the auto-focus notices since the last call.
    fn auto_focus_notices(&mut self) -> Vec<u32> {
        let notices = self.host.take_notices();
        notices.into_iter().map(|rule| rule.0).collect()
    }
}

#[test]
fn shared_successors_match_depth_and_breadth_for_each_fact() {
    for strategy in [
        ConflictResolutionStrategy::Depth,
        ConflictResolutionStrategy::Breadth,
    ] {
        let mut network = Network::new(strategy);
        let pattern = network.pattern("item", true);
        for id in 1..=3 {
            network.install(id, vec![pattern.clone()]);
        }
        network.assert("item", &[1]);
        network.assert("item", &[2]);
        let expected = if strategy == ConflictResolutionStrategy::Depth {
            vec![
                (1, vec![2]),
                (2, vec![2]),
                (3, vec![2]),
                (1, vec![1]),
                (2, vec![1]),
                (3, vec![1]),
            ]
        } else {
            vec![
                (3, vec![1]),
                (2, vec![1]),
                (1, vec![1]),
                (3, vec![2]),
                (2, vec![2]),
                (1, vec![2]),
            ]
        };
        assert_eq!(network.drain(), expected);
    }
}

#[test]
fn shared_suffix_retains_parent_recency_order() {
    let mut network = Network::new(ConflictResolutionStrategy::Depth);
    let prefix = network.pattern("p", true);
    let suffix = network.pattern("item", false);
    for id in 1..=2 {
        network.install(id, vec![prefix.clone(), suffix.clone()]);
    }
    network.assert("p", &[1]);
    network.assert("p", &[2]);
    network.assert("item", &[]);
    assert_eq!(
        network.drain(),
        vec![(1, vec![1]), (2, vec![1]), (1, vec![2]), (2, vec![2])]
    );
}

#[test]
fn shared_alpha_paths_keep_each_successor_group_in_creation_order() {
    let mut network = Network::new(ConflictResolutionStrategy::Depth);
    let generic = network.pattern("item", true);
    let mut literal = network.pattern("item", false);
    literal.constant_tests.push(ConstantTest {
        slot: SlotIndex::Ordered(0),
        test_type: ConstantTestType::Equal(AtomKey::Integer(1)),
    });
    for (id, pattern) in [
        (1, generic.clone()),
        (2, literal.clone()),
        (3, generic),
        (4, literal),
    ] {
        network.install(id, vec![pattern]);
    }
    network.assert("item", &[1]);
    assert_eq!(network.rules(), vec![1, 3, 2, 4]);
}

#[test]
fn a_later_rule_joins_the_turn_of_its_older_pattern() {
    for strategy in STRATEGIES {
        let mut network = Network::new(strategy);
        let go = network.pattern("go", false);
        let (one, any) = (network.item(Some(1)), network.item(None));
        network.install(1, vec![one.clone()]);
        network.install(2, vec![any]);
        network.install(3, vec![go, one]);
        network.assert("go", &[]);
        network.assert("item", &[1]);
        // The newer pattern goes first, then the older one, newest rule first.
        assert_eq!(network.creation_order(), [2, 3, 1]);
    }
}

#[test]
fn a_pattern_without_a_path_joins_a_fact_once_beside_split_matches() {
    let mut network = Network::new(ConflictResolutionStrategy::Breadth);
    // `(item $? ? $?)` orders its matches; `(item) (item)` reads the same
    // alpha memory without a path.
    let split = network.any_item(None);
    let plain = network.pattern("item", false);
    network.install(1, vec![split]);
    network.install(2, vec![plain.clone(), plain]);
    network.assert("item", &[1]);
    network.assert("item", &[2]);
    let mut rules = network.rules();
    rules.sort_unstable();
    assert_eq!(rules, [1, 1, 2, 2, 2, 2]);
}

#[test]
fn a_pattern_does_not_see_the_fact_before_its_turn() {
    for strategy in STRATEGIES {
        let mut network = Network::new(strategy);
        let (one, any) = (network.item(Some(1)), network.item(None));
        // The first condition of rule 2 has its turn before the second one,
        // whose pattern is older. Its new match must wait for that turn.
        network.install(1, vec![one.clone()]);
        network.install(2, vec![any, one]);
        network.assert("item", &[2]);
        network.assert("item", &[1]);
        let mut expected = vec![(2, vec![1, 1]), (2, vec![2, 1]), (1, vec![1])];
        if strategy == ConflictResolutionStrategy::Depth {
            expected.reverse();
        }
        assert_eq!(network.drain(), expected);
    }
}

#[test]
fn patterns_take_turns_for_every_way_they_match_a_fact() {
    for strategy in STRATEGIES {
        let mut network = Network::new(strategy);
        let go = network.pattern("go", false);
        let (any, two) = (network.any_item(None), network.any_item(Some(2)));
        network.install(1, vec![any.clone()]);
        network.install(2, vec![go.clone(), any]);
        network.install(3, vec![go, two]);
        network.assert("go", &[]);
        network.assert("item", &[1, 2, 3]);
        // The longest first capture comes first, so ?x is 3, then 2, then 1.
        assert_eq!(network.creation_order(), [2, 1, 3, 2, 1, 2, 1]);
    }
}

#[test]
fn a_fact_matched_in_several_ways_blocks_and_supports_once() {
    for exists in [false, true] {
        let mut network = Network::new(ConflictResolutionStrategy::Breadth);
        let go = network.pattern("go", true);
        let mut condition = network.any_item(None);
        condition.variable_slots.clear();
        condition.negated = !exists;
        condition.exists = exists;
        // Rule 2 gets its second condition from the same matches as rule 1.
        network.install(1, vec![go.clone(), condition.clone()]);
        let any = network.any_item(None);
        network.install(2, vec![any, condition]);
        let matched = |network: &mut Network| network.drain().len();
        let old = network.assert("go", &[1]);
        assert_eq!(matched(&mut network), usize::from(!exists));
        let item = network.assert("item", &[1, 2, 3]);
        assert_eq!(matched(&mut network), if exists { 1 + 3 } else { 0 });
        network.assert("go", &[2]);
        assert_eq!(matched(&mut network), usize::from(exists));
        network.retract(old);
        network.retract(item);
        assert_eq!(matched(&mut network), usize::from(!exists));
    }
}

#[test]
fn retraction_reverses_the_order_in_which_patterns_matched() {
    for strategy in STRATEGIES {
        let mut network = Network::new(strategy);
        let go = network.pattern("go", false);
        let [mut one, mut any] = [network.item(Some(1)), network.item(None)];
        (one.negated, any.negated) = (true, true);
        let [mut two, mut each] = [network.any_item(Some(2)), network.any_item(None)];
        (two.negated, each.negated) = (true, true);
        for (id, condition) in (1..).zip([one, any, two, each]) {
            network.install(id, vec![go.clone(), condition]);
        }
        network.assert("go", &[]);
        assert_eq!(network.rules().len(), 4);
        let single = network.assert("item", &[1]);
        network.retract(single);
        // Rule 3 never lost its activation.
        assert_eq!(network.creation_order(), [1, 2, 4]);
        let list = network.assert("item", &[1, 2, 3]);
        network.retract(list);
        // `(item $? ?x $?)` was blocked by its first match, whose first capture
        // is longer than that of `(item $? 2 $?)`.
        assert_eq!(network.creation_order(), [1, 2, 3, 4]);
    }
}

#[test]
fn independently_compiled_or_variants_share_successor_order() {
    let mut network = Network::new(ConflictResolutionStrategy::Depth);
    let a = network.pattern("a", true);
    let b = network.pattern("b", true);
    network.install(1, vec![a.clone()]);
    network.install(2, vec![b]);
    network.install(3, vec![a]);
    network.assert("a", &[1]);
    network.assert("b", &[1]);
    assert_eq!(network.rules(), vec![2, 1, 3]);
}

#[test]
fn positive_and_exists_right_notifications_share_one_chronology() {
    for exists in [[true, false, true], [false, true, false]] {
        let mut network = Network::new(ConflictResolutionStrategy::Depth);
        for ((id, relation), exists) in [(1, "a"), (2, "b"), (3, "c")].into_iter().zip(exists) {
            let prefix = network.pattern(relation, false);
            let mut suffix = network.pattern("item", false);
            suffix.exists = exists;
            network.install(id, vec![prefix, suffix]);
        }
        for relation in ["a", "b", "c", "item"] {
            network.assert(relation, &[]);
        }
        assert_eq!(network.rules(), vec![1, 2, 3]);
    }
}

#[test]
fn reset_root_visitation_is_reversed_exactly_once() {
    for strategy in [
        ConflictResolutionStrategy::Depth,
        ConflictResolutionStrategy::Breadth,
    ] {
        let mut network = Network::new(strategy);
        for id in 1..=3 {
            network.install(id, vec![]);
        }
        network.host.reset();
        let expected = if strategy == ConflictResolutionStrategy::Depth {
            vec![1, 2, 3]
        } else {
            vec![3, 2, 1]
        };
        assert_eq!(network.rules(), expected);
        network.host.rete.debug_assert_consistency();
    }
}

#[test]
fn reset_visits_factless_rules_before_negations_and_newest_join_first() {
    for strategy in [
        ConflictResolutionStrategy::Depth,
        ConflictResolutionStrategy::Breadth,
    ] {
        let mut network = Network::new(strategy);
        let [a, b, c] = ["a", "b", "c"].map(|relation| network.pattern(relation, false));
        let test = |condition_index| CompilableCondition::Predicate {
            condition: condition(condition_index),
            own_join: false,
        };
        let rules = [
            vec![negated(&a)],
            vec![],
            vec![test(0)],
            vec![CompilableCondition::Ncc(vec![positive(&a), positive(&b)])],
            vec![test(1)],
            vec![positive(&c)],
            vec![test(0), test(1)],
            vec![negated(&a), test(0)],
            // Rules below share the first join of an earlier one in CLIPS.
            vec![negated(&a)],
            vec![test(0)],
            vec![],
            vec![CompilableCondition::Ncc(vec![positive(&a), positive(&b)])],
        ];
        for (id, conditions) in (1..).zip(&rules) {
            network.install_conditions(id, conditions);
        }
        network.host.reset();
        // Empty LHS and tests, newest join first, then negations likewise.
        let mut expected = vec![7, 5, 10, 3, 11, 2, 8, 12, 4, 9, 1];
        if strategy == ConflictResolutionStrategy::Depth {
            expected.reverse();
        }
        assert_eq!(network.rules(), expected);
        network.host.rete.debug_assert_consistency();
    }
}

#[test]
fn facts_asserted_before_priming_match_once_and_leave_factless_rules_waiting() {
    let mut network = Network::new(ConflictResolutionStrategy::Breadth);
    let [a, b, c] = ["a", "b", "c"].map(|relation| network.pattern(relation, true));
    let exists = CompilablePattern {
        exists: true,
        ..a.clone()
    };
    let rules = [
        vec![],
        vec![positive(&a)],
        vec![
            CompilableCondition::Predicate {
                condition: condition(0),
                own_join: false,
            },
            positive(&a),
        ],
        vec![negated(&a)],
        vec![negated(&c)],
        // (forall (a ?x) (b ?x))
        vec![CompilableCondition::Ncc(vec![positive(&a), negated(&b)])],
        vec![CompilableCondition::Pattern(exists)],
        // (exists (and (a ?x) (b ?x)))
        vec![CompilableCondition::Exists(vec![
            positive(&a),
            positive(&b),
        ])],
        vec![negated(&c), positive(&b)],
        // Removed before it can match.
        vec![negated(&c)],
    ];
    for (id, conditions) in (1..).zip(&rules) {
        network.install_conditions(id, conditions);
    }
    for _ in 0..2 {
        network.host.facts = crate::FactBase::new();
        network.host.drive().clear_matches();
        assert!(network.rules().is_empty());
        // The unmatched `a` blocks rule 6 until `b` follows, which does not
        // let the rule through early.
        network.assert("a", &[1]);
        let mut matched = network.rules();
        matched.sort_unstable();
        assert_eq!(matched, [2, 7]);
        network.assert("b", &[1]);
        assert_eq!(network.rules(), [8]);
        network
            .compiler
            .remove_rules(&mut network.host.rete, &[RuleId(10)]);
        let retracted = network.assert("a", &[2]);
        network.retract(retracted);
        assert!(network.rules().is_empty());
        network.host.rete.debug_assert_consistency();

        network.host.drive().prime_cleared();
        // CLIPS 6.30 also admits rule 4, whose negation does not hold.
        assert_eq!(network.rules(), [3, 1, 6, 9, 5]);
        network.host.rete.debug_assert_consistency();
        // Nothing is left to prime.
        network.host.drive().prime_cleared();
        assert!(network.rules().is_empty());
    }
}

#[test]
fn reset_groups_leading_negations_by_their_structure() {
    let mut network = Network::new(ConflictResolutionStrategy::Breadth);
    let [a, b, c] = ["a", "b", "c"].map(|relation| network.pattern(relation, false));
    // Every pattern over `a` selects its facts through the same alpha memory.
    let fields = |fields: &[SequenceField], path: PatternPath| CompilablePattern {
        path: Some(path),
        walk: None,
        conditions: Vec::new(),
        join_key: None,
        sequence: Some(SequencePattern {
            segments: vec![SequenceSegment {
                source: SequenceSource::Ordered,
                fields: fields.to_vec(),
            }],
            tests: vec![],
        }),
        ..a.clone()
    };
    let [single, multi] = [SequenceField::Single, SequenceField::Multi];
    let some = fields(&[single, multi], path(vec![node(1, None)]));
    // `(a $? ?)` accepts what `(a ? $?)` does, and CLIPS treats them alike.
    let some_reversed = fields(&[multi, single], path(vec![node(1, None)]));
    let x = network.symbols.intern_symbol("x", StringEncoding::Ascii);
    let some_named = CompilablePattern {
        variable_slots: vec![(SlotIndex::Ordered(1), x.unwrap())],
        ..some_reversed.clone()
    };
    let pair = fields(&[single, single], path(vec![node(2, None)]));
    let any = fields(
        &[multi],
        PatternPath {
            shared: false,
            ..path(vec![])
        },
    );
    let ncc = CompilableCondition::Ncc;
    let rules = [
        negated(&some),
        negated(&b),
        negated(&pair),
        // As rule 1.
        negated(&some_reversed),
        // CLIPS never shares a pattern that any fact of the relation matches.
        negated(&any),
        negated(&c),
        negated(&any),
        ncc(vec![positive(&b), negated(&c)]),
        ncc(vec![positive(&b), positive(&c)]),
        // As rule 8.
        ncc(vec![positive(&b), negated(&c)]),
        ncc(vec![positive(&b), positive(&any)]),
        ncc(vec![positive(&c), positive(&b)]),
        ncc(vec![positive(&b), positive(&any)]),
        ncc(vec![positive(&b), ncc(vec![positive(&c), negated(&pair)])]),
        ncc(vec![positive(&b), ncc(vec![positive(&c), negated(&some)])]),
        ncc(vec![positive(&b), ncc(vec![positive(&c)]), negated(&pair)]),
        // As rule 14.
        ncc(vec![positive(&b), ncc(vec![positive(&c), negated(&pair)])]),
        // As rule 1, because a negation hands no field on.
        negated(&some_named),
    ];
    for (id, condition) in (1..).zip(rules) {
        network.install_conditions(id, &[condition]);
    }
    network.host.reset();
    assert_eq!(
        network.rules(),
        [16, 15, 17, 14, 13, 12, 11, 9, 10, 8, 7, 6, 5, 3, 2, 18, 4, 1]
    );
    network.host.rete.debug_assert_consistency();
}

#[test]
fn reset_admits_an_enclosing_ncc_before_its_nested_negation() {
    for strategy in [
        ConflictResolutionStrategy::Depth,
        ConflictResolutionStrategy::Breadth,
    ] {
        let mut network = Network::new(strategy);
        let [a, b, c] = ["a", "b", "c"].map(|relation| network.pattern(relation, false));
        let mut not_c = c;
        not_c.negated = true;
        let conjunction = CompilableCondition::Ncc(vec![
            CompilableCondition::Pattern(a),
            CompilableCondition::Pattern(b),
        ]);
        let not_c = CompilableCondition::Pattern(not_c);
        // blocked: (not (and (not (and (a) (b))) (not (c))))
        // exists: (exists (not (c)) (not (and (a) (b))))
        for id in [1, 2] {
            network.host.rete.set_rule_auto_focus(RuleId(id), true);
        }
        network.install_conditions(
            1,
            &[CompilableCondition::Ncc(vec![
                conjunction.clone(),
                not_c.clone(),
            ])],
        );
        network.install_conditions(2, &[CompilableCondition::Exists(vec![not_c, conjunction])]);
        network.auto_focus_notices();
        network.host.reset();
        // As in CLIPS 6.30, the newer `exists` matches once its conjunction
        // does, and the older rule gets through before its conjunction holds.
        assert_eq!(network.auto_focus_notices(), vec![2, 1]);
        assert_eq!(network.rules(), vec![2]);
        network.host.rete.debug_assert_consistency();
    }
}

#[test]
fn reloaded_rule_uses_new_node_chronology_even_when_rule_id_is_reused() {
    let mut network = Network::new(ConflictResolutionStrategy::Depth);
    let item = network.pattern("item", true);
    network.install(1, vec![item.clone()]);
    network.install(2, vec![item.clone()]);
    let first = network.assert("item", &[1]);
    assert_eq!(network.rules(), vec![1, 2]);
    network
        .compiler
        .remove_rules(&mut network.host.rete, &[RuleId(1)]);
    network.install(1, vec![item]);
    assert_eq!(
        network.rules(),
        vec![1],
        "online install must not replay the surviving rule"
    );
    network.retract(first);
    network.assert("item", &[2]);
    assert_eq!(network.rules(), vec![2, 1]);
}

#[test]
fn unified_right_pass_keeps_prepropagation_positive_parent_capture() {
    let mut network = Network::new(ConflictResolutionStrategy::Depth);
    let item = network.pattern("item", false);
    network.install(1, vec![item.clone(), item]);
    network.assert("item", &[1]);
    assert_eq!(network.drain(), vec![(1, vec![1, 1])]);
    network.assert("item", &[2]);
    assert_eq!(
        network.drain().len(),
        3,
        "the new fact produces precisely the three new ordered pairs"
    );
}

/// Install rules with an auto-focus notice for each activation, and assert facts
/// without fields. Returns the notices and what is left on the agenda.
fn notices_and_rules(
    relations: &[&str],
    rules: impl Fn(&[CompilablePattern]) -> Vec<Vec<CompilableCondition>>,
    facts: &[&str],
    late: usize,
) -> (Vec<u32>, Vec<u32>) {
    let mut network = Network::new(ConflictResolutionStrategy::Breadth);
    let patterns: Vec<_> = relations
        .iter()
        .map(|relation| network.pattern(relation, false))
        .collect();
    let rules = rules(&patterns);
    let early = rules.len() - late;
    for (id, conditions) in (1..).zip(&rules[..early]) {
        network.host.rete.set_rule_auto_focus(RuleId(id), true);
        network.install_conditions(id, conditions);
    }
    network.host.reset();
    network.auto_focus_notices();
    for relation in facts {
        network.assert(relation, &[]);
    }
    for (id, conditions) in (1..).zip(&rules).skip(early) {
        network.host.rete.set_rule_auto_focus(RuleId(id), true);
        network.install_conditions(id, conditions);
    }
    network.host.rete.debug_assert_consistency();
    (network.auto_focus_notices(), network.rules())
}

fn positive(pattern: &CompilablePattern) -> CompilableCondition {
    CompilableCondition::Pattern(pattern.clone())
}

fn negated(pattern: &CompilablePattern) -> CompilableCondition {
    CompilableCondition::Pattern(CompilablePattern {
        negated: true,
        ..pattern.clone()
    })
}

/// A shared entry of its subnetwork comes after an NCC. It then admits a match
/// first, as in CLIPS, and takes it back once the subnetwork is complete.
#[test]
fn ncc_over_a_shared_entry_admits_a_match_for_a_moment() {
    use CompilableCondition::{Exists, Ncc};
    // (a) (b) (c), (a) (d) and (not (and (a) (not (and (b) (c)))))
    let nested = |p: &[CompilablePattern]| {
        let inner = Ncc(vec![positive(&p[1]), positive(&p[2])]);
        vec![
            vec![positive(&p[0]), positive(&p[1]), positive(&p[2])],
            vec![positive(&p[0]), positive(&p[3])],
            vec![Ncc(vec![positive(&p[0]), inner])],
        ]
    };
    assert_eq!(
        notices_and_rules(&["a", "b", "c", "d"], nested, &["b", "c", "a"], 0),
        // Rule 3 is active from the reset on. The inner group holds nothing back
        // at first, so rule 3 goes and comes back.
        (vec![3, 1], vec![3, 1])
    );

    // (p) (a) and (p) (exists (and (a) (b)))
    let existential = |p: &[CompilablePattern]| {
        vec![
            vec![positive(&p[0]), positive(&p[1])],
            vec![
                positive(&p[0]),
                Exists(vec![positive(&p[1]), positive(&p[2])]),
            ],
        ]
    };
    for (facts, expected) in [
        (vec!["p", "a"], (vec![1], vec![1])),
        (vec!["p", "a", "b"], (vec![1, 2], vec![1, 2])),
        (vec!["a", "b", "p"], (vec![1, 2], vec![1, 2])),
    ] {
        assert_eq!(
            notices_and_rules(&["p", "a", "b"], existential, &facts, 0),
            expected,
            "{facts:?}"
        );
    }

    // (p) (a), (p) (c) and (p) (not (and (a) (b)))
    let top_level = |p: &[CompilablePattern]| {
        vec![
            vec![positive(&p[0]), positive(&p[1])],
            vec![positive(&p[0]), positive(&p[3])],
            vec![positive(&p[0]), Ncc(vec![positive(&p[1]), positive(&p[2])])],
        ]
    };
    assert_eq!(
        notices_and_rules(&["p", "a", "b", "c"], top_level, &["a", "b", "p"], 0),
        (vec![3, 1], vec![1])
    );

    // (p) (not (and (not (and (a) (b))) (c)))
    let trailing = |p: &[CompilablePattern]| {
        let inner = Ncc(vec![positive(&p[1]), positive(&p[2])]);
        vec![vec![positive(&p[0]), Ncc(vec![inner, positive(&p[3])])]]
    };
    assert_eq!(
        notices_and_rules(&["p", "a", "b", "c"], trailing, &["c", "p"], 0),
        (vec![1], vec![])
    );
}

/// A late rule is primed from its last join up, before the facts go through its
/// own patterns.
#[test]
fn late_groups_see_their_partial_matches_before_new_patterns_see_the_facts() {
    use CompilableCondition::{Exists, Ncc};
    let all = ["p", "a", "b"];
    let rule = |group: fn(Vec<CompilableCondition>) -> CompilableCondition, last_negated| {
        move |p: &[CompilablePattern]| {
            let last = if last_negated {
                negated(&p[2])
            } else {
                positive(&p[2])
            };
            vec![
                vec![positive(&p[0])],
                vec![positive(&p[0]), group(vec![positive(&p[1]), last])],
            ]
        }
    };
    // The new subnetwork blocks the match that the group has admitted.
    let (notices, rules) = notices_and_rules(&all, rule(Ncc, false), &["p", "a", "b"], 1);
    assert_eq!((notices, rules), (vec![1, 2], vec![1]));
    // An existential group admits nothing before it has a result.
    for (last_negated, facts, active) in [
        (false, vec!["p"], false),
        (false, vec!["p", "a", "b"], true),
        (true, vec!["p"], false),
        (true, vec!["p", "a"], true),
    ] {
        let expected = if active { vec![1, 2] } else { vec![1] };
        assert_eq!(
            notices_and_rules(&all, rule(Exists, last_negated), &facts, 1),
            (expected.clone(), expected),
            "{facts:?}"
        );
    }
    // The last condition of a new conjunction decides in the order of the facts:
    // `(a)` completes the group until `(b)` arrives.
    let (notices, rules) = notices_and_rules(&all, rule(Exists, true), &["p", "a", "b"], 1);
    assert_eq!((notices, rules), (vec![1, 2], vec![1]));
}

/// CLIPS leaves out the results if both sides of the new join are there already.
/// The group then admits what its results should block, which is a defect.
#[test]
fn late_group_over_a_shared_subnetwork_is_blocked() {
    use CompilableCondition::{Exists, Ncc};
    for (group, expected) in [
        (
            Ncc as fn(Vec<CompilableCondition>) -> CompilableCondition,
            vec![1],
        ),
        (Exists, vec![1, 2]),
    ] {
        let rules = |p: &[CompilablePattern]| {
            let conjunction = vec![positive(&p[1]), positive(&p[2])];
            let mut plain = vec![positive(&p[0])];
            plain.extend(conjunction.clone());
            vec![plain, vec![positive(&p[0]), group(conjunction)]]
        };
        assert_eq!(
            notices_and_rules(&["p", "a", "b"], rules, &["p", "a", "b"], 1),
            (expected.clone(), expected)
        );
    }
}

/// CLIPS repeats the test CEs after a group for each result that it offers to a
/// partial match. A test that can only fail again is not worth it.
#[test]
fn a_test_after_a_group_is_repeated_unless_its_outcome_is_fixed() {
    use CompilableCondition::{Exists, Ncc};
    const TEST: (RuleId, u32) = (RuleId(1), 0);
    for (group, exists) in [
        (Ncc as fn(Vec<CompilableCondition>) -> _, false),
        (Exists, true),
    ] {
        for (fixed, erring) in [(false, false), (true, false), (true, true)] {
            let mut network = Network::new(ConflictResolutionStrategy::Depth);
            let [a, b, c] = ["a", "b", "c"].map(|relation| network.pattern(relation, false));
            let test = CompilableCondition::Predicate {
                condition: condition(0),
                own_join: false,
            };
            let conjunction = vec![positive(&b), positive(&c)];
            network.install_conditions(1, &[positive(&a), group(conjunction), test]);
            if erring {
                network.host.erring.push(TEST);
            } else {
                network.host.failing.push(TEST);
            }
            network.host.fixed.extend(fixed.then_some(TEST));

            // Two matches of `(a)` and two results for each of them, all in one
            // group. A third match comes after that.
            let mut tested = |relation: &str| {
                let fact = network.assert(relation, &[]);
                network
                    .host
                    .rete
                    .validate_snapshot(&network.host.facts, &network.symbols)
                    .unwrap();
                (fact, network.host.take_tested().len())
            };
            // A negated group asks when a match arrives with no result there.
            let arrival = usize::from(!exists);
            let first = tested("a");
            let counts = [first.1, tested("a").1, tested("b").1, tested("c").1];
            // Matches that are not barred are open to each of the results.
            let once = fixed && !erring;
            let offers = match (once, exists) {
                (true, false) => 0,
                (true, true) => 2,
                (false, _) => 4,
            };
            assert_eq!(counts, [arrival, arrival, 0, offers], "{fixed} {erring}");
            let (c, offers) = tested("c");
            assert_eq!(offers, if once { 0 } else { 4 });
            let third = tested("a").1;
            // The subnetwork comes first and adds two results.
            let third_expected = match (once, exists) {
                (true, false) => 0,
                (true, true) => 1,
                // Two more results are offered to the older matches, and a
                // negated group holds the new one.
                (false, false) => 4,
                (false, true) => 4 + 6,
            };
            assert_eq!(third, third_expected, "{fixed} {erring} {exists}");

            for fact in [first.0, c] {
                network.retract(fact);
            }
            assert!(network.rules().is_empty());
            // The outcome counts again for a match that is not barred.
            network.host.failing.clear();
            network.host.erring.clear();
            network.assert("c", &[]);
            assert_eq!(network.rules().len(), if exists && !once { 2 } else { 0 });
        }
    }
}

/// A partial match that a test CE kept back takes its place among those that a
/// new match blocks, although it had not been passed on.
#[test]
fn a_match_that_a_test_kept_back_is_blocked_in_order() {
    let mut network = Network::new(ConflictResolutionStrategy::Breadth);
    let [a, b] = ["a", "b"].map(|relation| network.pattern(relation, false));
    let test = CompilableCondition::Predicate {
        condition: condition(0),
        own_join: false,
    };
    network.install_conditions(1, &[positive(&a), negated(&b), test]);
    network.host.failing.push((RuleId(1), 0));
    for value in 1..=2 {
        network.assert("a", &[value]);
    }
    network.host.failing.clear();
    for value in 3..=4 {
        network.assert("a", &[value]);
    }
    let blocker = network.assert("b", &[]);
    network
        .host
        .rete
        .validate_snapshot(&network.host.facts, &network.symbols)
        .unwrap();
    network.retract(blocker);
    let order: Vec<_> = network.drain().into_iter().map(|it| it.1).collect();
    assert_eq!(order, [[1], [2], [3], [4]]);
}

/// Facts that a reset asserts before it primes the leading negations block those
/// in the order of assertion.
#[test]
fn leading_negations_are_blocked_in_order_before_priming() {
    let mut network = Network::new(ConflictResolutionStrategy::Breadth);
    let [a, b] = ["a", "b"].map(|relation| network.pattern(relation, false));
    network.install_conditions(1, &[negated(&a)]);
    network.install_conditions(2, &[negated(&b)]);
    network.host.facts = crate::FactBase::new();
    network.host.drive().clear_matches();
    let facts = [network.assert("b", &[]), network.assert("a", &[])];
    network.host.drive().prime_cleared();
    network
        .host
        .rete
        .validate_snapshot(&network.host.facts, &network.symbols)
        .unwrap();
    for (fact, rule) in facts.into_iter().zip([2, 1]) {
        network.retract(fact);
        assert_eq!(network.rules(), [rule]);
    }
}

/// A fact that comes before the priming blocks a leading negation at once, but in the order
/// in which it is released, the negation comes where the reset has primed it.
#[test]
fn a_leading_negation_that_is_blocked_before_priming_takes_its_turn_there() {
    let mut network = Network::new(ConflictResolutionStrategy::Breadth);
    let [a, b] = ["a", "b"].map(|relation| network.pattern(relation, false));
    network.install_conditions(1, &[negated(&a)]);
    network.install_conditions(2, &[negated(&b), negated(&a)]);
    network.host.facts = crate::FactBase::new();
    network.host.drive().clear_matches();
    let fact = network.assert("a", &[]);
    // The newest negation comes first, so the second rule is blocked before the first one.
    network.host.drive().prime_cleared();
    assert!(network.rules().is_empty());
    network.retract(fact);
    assert_eq!(network.rules(), [1, 2]);
}
