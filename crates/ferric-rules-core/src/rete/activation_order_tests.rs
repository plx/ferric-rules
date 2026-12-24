//! Activation creation order is separate from agenda depth/breadth ranking.
use super::test_host::TestHost;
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

    fn assert_with_activations(&mut self, relation: &str, fields: &[i64]) -> usize {
        let relation = self
            .symbols
            .intern_symbol(relation, StringEncoding::Ascii)
            .unwrap();
        let id = self.host.facts.assert_ordered(
            relation,
            fields.iter().copied().map(Value::Integer).collect(),
        );
        let created = self.host.drive().assert_fact(id).len();
        self.host.rete.debug_assert_consistency();
        created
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
        let negated = |pattern: &CompilablePattern| {
            CompilableCondition::Pattern(CompilablePattern {
                negated: true,
                ..pattern.clone()
            })
        };
        let positive = |pattern: &CompilablePattern| CompilableCondition::Pattern(pattern.clone());
        let test = |condition_index| CompilableCondition::Predicate {
            condition_index,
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
    let positive = |pattern: &CompilablePattern| CompilableCondition::Pattern(pattern.clone());
    let negated = |pattern: &CompilablePattern| {
        CompilableCondition::Pattern(CompilablePattern {
            negated: true,
            ..pattern.clone()
        })
    };
    let exists = CompilablePattern {
        exists: true,
        ..a.clone()
    };
    let rules = [
        vec![],
        vec![positive(&a)],
        vec![
            CompilableCondition::Predicate {
                condition_index: 0,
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
        vec![CompilableCondition::Ncc(vec![CompilableCondition::Ncc(
            vec![positive(&a), positive(&b)],
        )])],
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
        assert_eq!(network.rules(), []);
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
        assert_eq!(network.rules(), []);
        network.host.rete.debug_assert_consistency();

        network.host.drive().prime_cleared();
        // CLIPS 6.30 also admits rule 4, whose negation does not hold.
        assert_eq!(network.rules(), [3, 1, 6, 9, 5]);
        network.host.rete.debug_assert_consistency();
        // Nothing is left to prime.
        network.host.drive().prime_cleared();
        assert_eq!(network.rules(), []);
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
    let pair = fields(&[single, single], path(vec![node(2, None)]));
    let any = fields(
        &[multi],
        PatternPath {
            shared: false,
            ..path(vec![])
        },
    );
    let positive = |pattern: &CompilablePattern| CompilableCondition::Pattern(pattern.clone());
    let negated = |pattern: &CompilablePattern| {
        CompilableCondition::Pattern(CompilablePattern {
            negated: true,
            ..pattern.clone()
        })
    };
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
    ];
    for (id, condition) in (1..).zip(rules) {
        network.install_conditions(id, &[condition]);
    }
    network.host.reset();
    assert_eq!(
        network.rules(),
        [16, 15, 17, 14, 13, 12, 11, 9, 10, 8, 7, 6, 5, 3, 2, 4, 1]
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
        network.install_conditions(
            2,
            &[CompilableCondition::Ncc(vec![CompilableCondition::Ncc(
                vec![not_c, conjunction],
            )])],
        );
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

#[test]
fn nested_ncc_waits_for_shared_subnetwork_entry() {
    for (strategy, rebuild_index) in [
        (ConflictResolutionStrategy::Depth, false),
        (ConflictResolutionStrategy::Breadth, false),
        (ConflictResolutionStrategy::Depth, true),
        (ConflictResolutionStrategy::Breadth, true),
    ] {
        let mut network = Network::new(strategy);
        let [a, b, c] = ["a", "b", "c"].map(|relation| network.pattern(relation, false));
        // helper: (a) (b) (c); nested: (not (and (a) (not (and (b) (c))))).
        network.install(1, vec![a.clone(), b.clone(), c.clone()]);
        network.install_conditions(
            2,
            &[CompilableCondition::Ncc(vec![
                CompilableCondition::Pattern(a),
                CompilableCondition::Ncc(vec![
                    CompilableCondition::Pattern(b),
                    CompilableCondition::Pattern(c),
                ]),
            ])],
        );
        // Only the inner NCC is nested, and the outer subnetwork begins with
        // a join. The compiler's registration must match the graph-derived
        // index that snapshot restore rebuilds.
        let compiled = network.host.rete.beta.ncc_entry_waits.clone().unwrap();
        assert_eq!(compiled.len(), 1);
        network.host.rete.beta.ncc_entry_waits = None;
        network.host.rete.beta.ensure_ncc_entry_wait_index();
        assert_eq!(network.host.rete.beta.ncc_entry_waits, Some(compiled));
        if rebuild_index {
            // Exercise propagation's own rebuild of a dropped index.
            network.host.rete.beta.ncc_entry_waits = None;
        }

        network.host.reset();
        network.assert("b", &[]);
        network.assert("c", &[]);
        assert_eq!(network.rules(), vec![2]);

        // The inner subnetwork shares helper's (b) join, so (a) must reach
        // it before the inner NCC decides. Otherwise a transient inner
        // pass-through retracts and recreates the fired outer match.
        assert_eq!(
            network.assert_with_activations("a", &[]),
            1,
            "only helper is activated; nested is neither added nor removed"
        );
        assert_eq!(network.rules(), vec![1]);
    }
}

#[test]
fn exists_conjunction_waits_for_nested_ncc_over_shared_entry() {
    for (strategy, rebuild_index) in [
        (ConflictResolutionStrategy::Depth, false),
        (ConflictResolutionStrategy::Breadth, false),
        (ConflictResolutionStrategy::Depth, true),
    ] {
        let mut network = Network::new(strategy);
        let [p, a, b] = ["p", "a", "b"].map(|relation| network.pattern(relation, false));
        // older: (p) (a); watched: (p) (exists (and (a) (b))), which lowers to
        // (not (not (and (a) (b)))). The nested NCC's entry is older's
        // (p)(a) join, visited after both NCCs.
        network.install(1, vec![p.clone(), a.clone()]);
        network.host.rete.set_rule_auto_focus(RuleId(2), true);
        network.install_conditions(
            2,
            &[
                CompilableCondition::Pattern(p),
                CompilableCondition::Ncc(vec![CompilableCondition::Ncc(vec![
                    CompilableCondition::Pattern(a),
                    CompilableCondition::Pattern(b),
                ])]),
            ],
        );
        // Both NCCs wait: the nested one for the shared join, the outer one
        // for the nested NCC its subnetwork begins with.
        let compiled = network.host.rete.beta.ncc_entry_waits.clone().unwrap();
        assert_eq!(compiled.len(), 2);
        network.host.rete.beta.ncc_entry_waits = None;
        network.host.rete.beta.ensure_ncc_entry_wait_index();
        assert_eq!(network.host.rete.beta.ncc_entry_waits, Some(compiled));
        if rebuild_index {
            network.host.rete.beta.ncc_entry_waits = None;
        }

        // The outer NCC must not admit (p) before the nested NCC has blocked
        // it: no transient activation and no focus notice.
        assert_eq!(network.assert_with_activations("p", &[]), 0);
        assert!(network.auto_focus_notices().is_empty());
        assert!(network.host.rete.agenda.is_empty());

        network.assert("a", &[]);
        assert!(network.auto_focus_notices().is_empty());
        assert_eq!(network.rules(), vec![1]);

        network.assert("b", &[]);
        assert_eq!(network.auto_focus_notices(), vec![2]);
        assert_eq!(network.rules(), vec![2]);
    }
}

#[test]
fn top_level_ncc_over_shared_entry_keeps_transient_admission() {
    for strategy in [
        ConflictResolutionStrategy::Depth,
        ConflictResolutionStrategy::Breadth,
    ] {
        let mut network = Network::new(strategy);
        let [p, a, b, c] = ["p", "a", "b", "c"].map(|relation| network.pattern(relation, false));
        // older: (p) (a); older2: (p) (c); watched: (p) (not (and (a) (b))).
        network.install(1, vec![p.clone(), a.clone()]);
        network.install(2, vec![p.clone(), c]);
        network.host.rete.set_rule_auto_focus(RuleId(3), true);
        network.install_conditions(
            3,
            &[
                CompilableCondition::Pattern(p),
                CompilableCondition::Ncc(vec![
                    CompilableCondition::Pattern(a),
                    CompilableCondition::Pattern(b),
                ]),
            ],
        );
        assert!(
            network
                .host
                .rete
                .beta
                .ncc_entry_waits
                .as_ref()
                .unwrap()
                .is_empty(),
            "a top-level NCC over a join never waits"
        );
        network.assert("a", &[]);
        network.assert("b", &[]);

        // CLIPS 6.30 visits this NCC before the shared (p)(a) join, so it
        // admits (p) and pushes the focus before the join blocks it.
        network.assert("p", &[]);
        assert_eq!(network.auto_focus_notices(), vec![3]);
        assert_eq!(network.rules(), vec![1]);
    }
}

/// The outer NCC of `(p) (not (and <nested> <trailer>))` for rule `id`.
fn outer_ncc(network: &Network, id: u32) -> crate::NodeId {
    use crate::beta::BetaNode;
    let terminal = network
        .host
        .rete
        .beta
        .iter_nodes()
        .find_map(|(node_id, node)| match node {
            BetaNode::Terminal { rule, .. } if rule.0 == id => Some(node_id),
            _ => None,
        })
        .unwrap();
    network
        .host
        .rete
        .beta
        .get_node(terminal)
        .unwrap()
        .parent_node()
        .unwrap()
}

#[test]
fn only_a_nested_ncc_feeding_the_partner_is_a_pure_double_negation() {
    let mut network = Network::new(ConflictResolutionStrategy::Depth);
    let [item, first, second, third, fourth] =
        ["p", "a", "b", "c", "d"].map(|relation| network.pattern(relation, false));
    let nested = || {
        CompilableCondition::Ncc(vec![
            CompilableCondition::Pattern(first.clone()),
            CompilableCondition::Pattern(second.clone()),
        ])
    };
    let mut negated = fourth.clone();
    negated.negated = true;
    // `exists` is rejected inside an NCC, so it needs no shape here.
    let shapes: [(Vec<CompilableCondition>, bool); 5] = [
        (vec![nested()], true),
        (
            vec![nested(), CompilableCondition::Pattern(third.clone())],
            false,
        ),
        (
            vec![
                nested(),
                CompilableCondition::Predicate {
                    condition_index: 0,
                    own_join: false,
                },
            ],
            false,
        ),
        (vec![nested(), CompilableCondition::Pattern(negated)], false),
        (
            vec![
                nested(),
                CompilableCondition::Ncc(vec![
                    CompilableCondition::Pattern(third),
                    CompilableCondition::Pattern(fourth),
                ]),
            ],
            false,
        ),
    ];
    for (id, (subconditions, pure)) in (1..).zip(shapes) {
        network.install_conditions(
            id,
            &[
                CompilableCondition::Pattern(item.clone()),
                CompilableCondition::Ncc(subconditions),
            ],
        );
        let outer = outer_ncc(&network, id);
        assert_eq!(
            network.host.rete.beta.ncc_is_pure_double_negation(outer),
            pure,
            "shape {id}"
        );
        // Only a pure double negation waits for its nested NCC.
        assert_eq!(
            network.host.rete.beta.ncc_entry_wait_for(outer).is_some(),
            pure,
            "shape {id}"
        );
    }
    let compiled = network.host.rete.beta.ncc_entry_waits.clone().unwrap();
    network.host.rete.beta.ncc_entry_waits = None;
    network.host.rete.beta.ensure_ncc_entry_wait_index();
    assert_eq!(network.host.rete.beta.ncc_entry_waits, Some(compiled));
}

#[test]
fn ncc_with_conditions_after_its_nested_ncc_keeps_transient_admission() {
    for strategy in [
        ConflictResolutionStrategy::Depth,
        ConflictResolutionStrategy::Breadth,
    ] {
        let mut network = Network::new(strategy);
        let [p, a, b, c] = ["p", "a", "b", "c"].map(|relation| network.pattern(relation, false));
        // watched: (p) (not (and (not (and (a) (b))) (c))).
        network.host.rete.set_rule_auto_focus(RuleId(1), true);
        network.install_conditions(
            1,
            &[
                CompilableCondition::Pattern(p),
                CompilableCondition::Ncc(vec![
                    CompilableCondition::Ncc(vec![
                        CompilableCondition::Pattern(a),
                        CompilableCondition::Pattern(b),
                    ]),
                    CompilableCondition::Pattern(c),
                ]),
            ],
        );
        network.assert("c", &[]);
        // CLIPS 6.30 admits (p) before the nested NCC reaches (c), so the
        // focus push survives the cancelled activation.
        network.assert("p", &[]);
        assert_eq!(network.auto_focus_notices(), vec![1]);
        assert!(network.host.rete.agenda.is_empty());
    }
}

#[test]
fn online_positive_double_negation_is_primed_after_its_subnetwork() {
    let mut network = Network::new(ConflictResolutionStrategy::Depth);
    let [p, a, b] = ["p", "a", "b"].map(|relation| network.pattern(relation, false));
    network.install(1, vec![p.clone()]);
    network.assert("p", &[]);
    assert_eq!(network.rules(), vec![1]);

    // watched: (p) (exists (and (a) (b))), installed while (p) exists.
    let first_new = network.host.rete.beta.next_node_id();
    network.host.rete.set_rule_auto_focus(RuleId(2), true);
    network.install_conditions(
        2,
        &[
            CompilableCondition::Pattern(p.clone()),
            CompilableCondition::Ncc(vec![CompilableCondition::Ncc(vec![
                CompilableCondition::Pattern(a.clone()),
                CompilableCondition::Pattern(b.clone()),
            ])]),
        ],
    );
    let outer = outer_ncc(&network, 2);
    let frontier = network.host.rete.beta.installation_frontier(first_new);
    assert_eq!(frontier.first().map(|edge| edge.1), Some(outer));
    let ordered = network.host.rete.ncc_shared_results_first(first_new);
    assert_eq!(ordered.len(), frontier.len());
    assert_eq!(
        ordered.last().map(|edge| edge.1),
        Some(outer),
        "the outer NCC is primed after the nested NCC and its conjunction"
    );
    assert!(network.auto_focus_notices().is_empty());
    assert!(network.host.rete.agenda.is_empty());

    // A negation inside the conjunction keeps the original frontier order.
    let mut negated = b;
    negated.negated = true;
    let first_new = network.host.rete.beta.next_node_id();
    network.install_conditions(
        3,
        &[
            CompilableCondition::Pattern(p),
            CompilableCondition::Ncc(vec![CompilableCondition::Ncc(vec![
                CompilableCondition::Pattern(a),
                CompilableCondition::Pattern(negated),
            ])]),
        ],
    );
    assert_eq!(
        network.host.rete.ncc_shared_results_first(first_new),
        network.host.rete.beta.installation_frontier(first_new)
    );
}
