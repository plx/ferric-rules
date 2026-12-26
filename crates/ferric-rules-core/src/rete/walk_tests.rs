//! Walked patterns, conditions that search for one match, and errors in the
//! comparisons that the network evaluates itself.

use smallvec::SmallVec;

use super::activation_order_tests::{node, path, Network};
use super::test_host::condition;
use crate::alpha::AlphaMemoryId;
use crate::SequenceField::{Multi, Single};
use crate::{
    AtomKey, Comparison, ComparisonOp, CompilableCondition, CompilablePattern,
    ConflictResolutionStrategy, ConstantTest, ConstantTestType, ExpressionKey, ExpressionToken,
    FactId, JoinTest, JoinTestType, MatchCondition, PatternExpression, PatternTest, PatternWalk,
    Relation, RuleId, SlotIndex, StringEncoding, Value,
};

const GREATER: Comparison = Comparison::new(ComparisonOp::GreaterThan, 0, 0);

fn network() -> Network {
    Network::new(ConflictResolutionStrategy::Breadth)
}

/// The expression `name` on the variable `x` in `slot`.
fn expression(network: &mut Network, name: i64, condition: u32, slot: usize) -> PatternTest {
    let x = network.symbols.intern_symbol("x", StringEncoding::Ascii);
    PatternTest::Expression(PatternExpression {
        key: ExpressionKey::new(ExpressionToken::Constant(AtomKey::Integer(name))),
        condition_index: condition,
        variables: vec![(SlotIndex::Ordered(slot), x.unwrap())],
    })
}

/// `(> ?x limit)` on a slot.
fn above(slot: usize, limit: i64) -> ConstantTest {
    ConstantTest {
        slot: SlotIndex::Ordered(slot),
        test_type: ConstantTestType::Compare(GREATER, AtomKey::Integer(limit)),
    }
}

/// `(item ?x&:<name> last)`, whose expression is the first condition.
fn tested_item(network: &mut Network, name: i64, last: i64) -> CompilablePattern {
    let mut pattern = network.pattern("item", true);
    let mut first = node(1, None);
    first.tests = vec![ExpressionKey::new(ExpressionToken::Constant(
        AtomKey::Integer(100 + name),
    ))];
    pattern.path = Some(path(vec![first, node(2, Some(last))]));
    pattern.walk = Some(Box::new(PatternWalk {
        tests: vec![
            vec![expression(network, name, 0, 0)],
            vec![PatternTest::Constant(ConstantTest {
                slot: SlotIndex::Ordered(1),
                test_type: ConstantTestType::Equal(AtomKey::Integer(last)),
            })],
        ],
        remaining: vec![],
    }));
    pattern
}

/// `(item $? ?x $?)` with tests on `?x`.
fn tested_member(network: &mut Network, tests: Vec<PatternTest>) -> CompilablePattern {
    let mut pattern = network.any_item(None);
    let path = pattern.path.as_mut().unwrap();
    let name = ExpressionKey::new(ExpressionToken::Constant(AtomKey::Integer(200)));
    let mut tested = node(2, None);
    tested.tests = vec![name];
    path.nodes.insert(1, tested);
    pattern.walk = Some(Box::new(PatternWalk {
        tests: vec![vec![], tests, vec![]],
        remaining: vec![],
    }));
    pattern
}

/// `(item ?x ? $?)`, or `(item ?x $? ?)`, which is the same pattern to CLIPS, with
/// tests on `?x`.
fn tested_first(
    network: &mut Network,
    capture_last: bool,
    tests: Vec<PatternTest>,
) -> CompilablePattern {
    let mut pattern = tested_member(network, vec![]);
    pattern.variable_slots[0].0 = SlotIndex::Ordered(0);
    let sequence = pattern.sequence.as_mut().unwrap();
    sequence.segments[0].fields = if capture_last {
        vec![Single, Single, Multi]
    } else {
        vec![Single, Multi, Single]
    };
    let mut tested = node(1, None);
    tested.ends_slot = true;
    if !tests.is_empty() {
        tested.tests = vec![ExpressionKey::new(ExpressionToken::Constant(
            AtomKey::Integer(500),
        ))];
    }
    pattern.path = Some(path(vec![tested]));
    pattern.walk = Some(Box::new(PatternWalk {
        tests: vec![tests],
        remaining: vec![],
    }));
    pattern
}

fn positive(pattern: &CompilablePattern) -> CompilableCondition {
    CompilableCondition::Pattern(pattern.clone())
}

fn negated(pattern: &CompilablePattern) -> CompilableCondition {
    positive(&CompilablePattern {
        negated: true,
        ..pattern.clone()
    })
}

fn exists(pattern: &CompilablePattern) -> CompilableCondition {
    positive(&CompilablePattern {
        exists: true,
        ..pattern.clone()
    })
}

/// `(relation ?y)`, where `?x` must be bound to a smaller number.
fn above_x(network: &mut Network, relation: &str) -> CompilablePattern {
    let mut pattern = network.pattern(relation, false);
    let x = network.symbols.intern_symbol("x", StringEncoding::Ascii);
    pattern.negated_variable_slots = vec![(
        SlotIndex::Ordered(0),
        x.unwrap(),
        JoinTestType::Compare(GREATER),
    )];
    pattern
}

fn assert_symbol(network: &mut Network, relation: &str) -> FactId {
    assert_symbol_and(network, relation, &[])
}

/// Assert a fact whose first field is a symbol.
fn assert_symbol_and(network: &mut Network, relation: &str, others: &[i64]) -> FactId {
    let [relation, value] = [relation, "a"].map(|name| {
        let symbol = network.symbols.intern_symbol(name, StringEncoding::Ascii);
        symbol.unwrap()
    });
    let others = others.iter().copied().map(Value::Integer);
    let fact = [Value::Symbol(value)].into_iter().chain(others).collect();
    let id = network
        .host
        .facts
        .assert_ordered(Relation::of_main(relation), fact);
    network.host.assert(id);
    id
}

fn take_values(network: &mut Network) -> Vec<i64> {
    let values = std::mem::take(&mut network.host.values).into_iter();
    values
        .map(|value| match value {
            Some(Value::Integer(value)) => value,
            other => panic!("unexpected binding {other:?}"),
        })
        .collect()
}

#[test]
fn rules_share_an_expression_that_runs_once_for_each_fact() {
    let mut network = network();
    let first = tested_item(&mut network, 1, 1);
    let second = tested_item(&mut network, 1, 2);
    let key = network.pattern("key", false);
    network.install_conditions(1, &[positive(&key), positive(&first)]);
    network.install_conditions(2, &[positive(&key), positive(&second)]);
    network.install_conditions(3, &[positive(&key), negated(&first)]);

    network.assert("item", &[7, 1]);
    assert_eq!(network.host.take_tested(), [(RuleId(1), 0)]);
    network.assert("key", &[0]);
    network.assert("key", &[1]);
    assert_eq!(network.host.take_tested(), []);
    assert_eq!(network.rules(), [1, 1]);

    // Another rule evaluates the expression once the first one is gone.
    let rete = &mut network.host.rete;
    network.compiler.remove_rules(rete, &[RuleId(1)]);
    network.assert("item", &[8, 2]);
    assert_eq!(network.host.take_tested(), [(RuleId(3), 0)]);
    assert_eq!(network.rules(), [2, 2]);
    let rete = &mut network.host.rete;
    network.compiler.remove_rules(rete, &[RuleId(3), RuleId(2)]);
    network.assert("item", &[9, 1]);
    assert_eq!(network.host.take_tested(), []);
}

#[test]
fn a_new_pattern_walks_the_present_facts_in_order() {
    let mut network = network();
    let item = tested_item(&mut network, 1, 1);
    for value in [3, 1, 2] {
        network.assert("item", &[value, value % 2]);
    }
    network.install_conditions(1, &[positive(&item)]);
    assert_eq!(take_values(&mut network), [3, 1, 2]);
    assert_eq!(network.rules().len(), 2);
    // The memory is filled already for another rule with the pattern.
    network.install_conditions(2, &[positive(&item)]);
    assert!(take_values(&mut network).is_empty());
    assert_eq!(network.rules().len(), 2);
}

#[test]
fn a_late_rule_tests_nothing_again_for_a_pattern_that_an_older_rule_has() {
    let mut network = network();
    let [older, newer] = [false, true].map(|capture_last| {
        let test = expression(&mut network, 1, 0, 0);
        tested_first(&mut network, capture_last, vec![test])
    });
    let key = network.pattern("key", false);
    network.install_conditions(1, &[positive(&key), positive(&older)]);
    network.assert("key", &[1]);
    network.assert("key", &[2]);
    network.host.erring = vec![(RuleId(1), 0)];
    let refused = network.assert("item", &[9, 1]);
    network.host.erring.clear();
    let item = network.assert("item", &[3, 1, 4]);
    assert_eq!(take_values(&mut network), [9, 3]);
    assert_eq!(network.host.errors.len(), 1);
    assert_eq!(network.drain().len(), 2);

    // The matches of the shared first condition find the fact, newest first.
    network.install_conditions(2, &[positive(&key), exists(&newer)]);
    network.install_conditions(3, &[positive(&key), negated(&newer)]);
    assert_eq!(network.drain(), [(2, vec![2]), (2, vec![1])]);
    assert!(take_values(&mut network).is_empty());
    assert_eq!(network.host.errors.len(), 1);
    let splits = |network: &Network, fact| {
        let accepted = |memory| {
            let alpha = &network.host.rete.alpha;
            alpha.accepted_splits(AlphaMemoryId(memory), fact).cloned()
        };
        [accepted(1), accepted(2)]
    };
    let one: SmallVec<[_; 1]> = smallvec::smallvec![smallvec::smallvec![1_usize]];
    assert_eq!(splits(&network, item), [Some(one.clone()), Some(one)]);
    assert_eq!(splits(&network, refused), [None, None]);
    network.retract(item);
    assert_eq!(network.rules(), [3, 3]);
}

#[test]
fn a_late_rule_with_a_test_finds_all_matches_of_a_known_pattern() {
    let mut network = network();
    let plain = CompilablePattern {
        walk: None,
        ..tested_first(&mut network, false, vec![])
    };
    let mut tested = tested_first(&mut network, true, vec![]);
    let variables = vec![tested.variable_slots[0].1];
    tested.conditions = vec![MatchCondition {
        variables,
        ..condition(0)
    }];
    let key = network.pattern("key", false);
    network.install_conditions(1, &[positive(&key), positive(&plain)]);
    for value in 1..=2 {
        network.assert("key", &[value]);
        network.assert("item", &[value, 0]);
    }
    network.drain();
    network.install_conditions(2, &[positive(&key), exists(&tested)]);
    assert_eq!(network.drain(), [(2, vec![2]), (2, vec![1])]);
    // Only the first fact is tested, once for each match of the first condition.
    assert_eq!(take_values(&mut network), [1, 1]);
    network.install_conditions(3, &[positive(&key), negated(&tested)]);
    assert_eq!(network.drain(), []);
    assert_eq!(take_values(&mut network), [1, 1]);
}

#[test]
fn a_match_enters_all_layouts_of_its_pattern_in_one_turn() {
    let mut network = network();
    let [first, second] = [false, true].map(|capture_last| {
        let limit = PatternTest::Constant(above(0, 1));
        tested_first(&mut network, capture_last, vec![limit])
    });
    for (rule, pattern) in [(1, &first), (2, &second), (3, &first), (4, &second)] {
        let tested = CompilablePattern {
            conditions: vec![condition(rule)],
            ..pattern.clone()
        };
        network.install_conditions(rule, &[exists(&tested)]);
    }
    // The second condition holds what the first one passes on before it can match,
    // whichever layout the walk comes to first.
    network.install_conditions(5, &[exists(&first), negated(&second)]);
    network.install_conditions(6, &[exists(&second), negated(&first)]);
    network
        .host
        .rete
        .auto_focus_rules
        .extend([RuleId(5), RuleId(6)]);
    network.host.reset();
    network.assert("item", &[2, 3]);
    assert_eq!(network.rules(), [4, 3, 2, 1]);
    assert_eq!(network.host.take_notices(), []);

    // One test, and one error for all rules.
    let relation = network.symbols.intern_symbol("item", StringEncoding::Ascii);
    let symbol = network.symbols.intern_symbol("a", StringEncoding::Ascii);
    let fields = [Value::Symbol(symbol.unwrap()), Value::Integer(1)];
    let facts = &mut network.host.facts;
    let id = facts.assert_ordered(
        Relation::of_main(relation.unwrap()),
        fields.into_iter().collect(),
    );
    network.host.assert(id);
    let [(_, rules)] = &mut network.host.errors[..] else {
        panic!("one test is one error");
    };
    rules.sort_unstable_by_key(|rule| rule.0);
    assert_eq!(*rules, [1, 2, 3, 4, 5, 6].map(RuleId));
}

#[test]
fn a_walked_pattern_keeps_the_splits_that_passed() {
    let mut network = network();
    let test = expression(&mut network, 1, 0, 1);
    let limit = PatternTest::Constant(above(1, 2));
    let member = tested_member(&mut network, vec![limit, test]);
    let key = network.pattern("key", false);
    network.install_conditions(1, &[positive(&key), positive(&member)]);
    let item = network.assert("item", &[3, 1, 4, 2, 5]);
    // The longest leading capture comes first.
    assert_eq!(take_values(&mut network), [5, 4, 3]);
    let lengths = |network: &Network| {
        let splits = network
            .host
            .rete
            .alpha
            .accepted_splits(AlphaMemoryId(1), item);
        let splits = splits.map(|splits| splits.iter().map(|it| it.to_vec()).collect::<Vec<_>>());
        splits.unwrap_or_default()
    };
    assert_eq!(lengths(&network), [vec![4, 0], vec![2, 2], vec![0, 4]]);
    network.assert("key", &[0]);
    assert!(take_values(&mut network).is_empty());
    assert_eq!(network.rules().len(), 3);
    network.retract(item);
    assert_eq!(lengths(&network), Vec::<Vec<usize>>::new());

    // Any split that passed decides for a negated or existential condition.
    network.install_conditions(2, &[positive(&key), negated(&member)]);
    network.install_conditions(3, &[positive(&key), exists(&member)]);
    assert_eq!(network.rules(), [2]);
    let item = network.assert("item", &[1, 3]);
    assert_eq!(network.rules(), [3, 1]);
    network.retract(item);
    assert_eq!(network.rules(), [2]);
}

#[test]
fn an_error_ends_a_field_but_not_the_captures_before_it() {
    let mut network = network();
    let test = expression(&mut network, 1, 0, 1);
    let member = tested_member(&mut network, vec![test]);
    network.install_conditions(1, &[positive(&member)]);
    network.host.erring = vec![(RuleId(1), 0)];
    network.assert("item", &[1, 2]);
    assert_eq!(take_values(&mut network), [2, 1], "each length of `$?`");
    assert!(network.rules().is_empty());

    // A test of the capture itself is an error for the shorter lengths too.
    let mut whole = network.any_item(None);
    let test = expression(&mut network, 2, 0, 1);
    whole.path.as_mut().unwrap().nodes[0].tests = vec![ExpressionKey::new(
        ExpressionToken::Constant(AtomKey::Integer(300)),
    )];
    whole.walk = Some(Box::new(PatternWalk {
        tests: vec![vec![test], vec![]],
        remaining: vec![],
    }));
    network.install_conditions(2, &[positive(&whole)]);
    assert_eq!(network.host.take_tested().last(), Some(&(RuleId(2), 0)));
    assert_eq!(network.rules().len(), 2);
    network.host.erring = vec![(RuleId(2), 0)];
    network.host.values.clear();
    network.assert("item", &[1, 2, 3]);
    let tested = network.host.take_tested();
    assert_eq!(tested.iter().filter(|it| it.0 == RuleId(2)).count(), 1);
}

#[test]
fn a_comparison_error_blocks_a_negated_condition_and_nothing_else() {
    let mut network = network();
    let bound = network.pattern("bound", true);
    let limited = above_x(&mut network, "item");
    network.install_conditions(1, &[positive(&bound), positive(&limited)]);
    network.install_conditions(2, &[positive(&bound), negated(&limited)]);
    network.install_conditions(3, &[positive(&bound), exists(&limited)]);

    network.assert("bound", &[0]);
    assert_eq!(network.rules(), [2]);
    let symbol = assert_symbol(&mut network, "item");
    let errors = std::mem::take(&mut network.host.errors);
    assert_eq!(errors.len(), 3);
    assert!(errors.iter().all(|(function, _)| *function == ">"));
    let mut rules: Vec<_> = errors.into_iter().flat_map(|(_, rules)| rules).collect();
    rules.sort_unstable_by_key(|rule| rule.0);
    assert_eq!(rules, [RuleId(1), RuleId(2), RuleId(3)]);
    assert!(network.rules().is_empty());

    // A new partial match finds the same.
    let second = network.assert("bound", &[1]);
    assert_eq!(network.host.errors.len(), 3);
    assert!(network.rules().is_empty());
    network.retract(second);
    // Once the deciding match goes away, no error is left to decide.
    network.retract(symbol);
    assert_eq!(network.rules(), [2]);

    // An error that comes after the match that goes away decides for `exists`
    // too, and nothing changes for the rule.
    let item = network.assert("item", &[1]);
    assert_eq!(network.rules(), [3, 1]);
    let symbol = assert_symbol(&mut network, "item");
    network.host.errors.clear();
    network.retract(item);
    assert_eq!(network.host.errors.len(), 2);
    assert!(network.rules().is_empty());
    network.retract(symbol);
    assert_eq!(network.rules(), [2]);
}

#[test]
fn an_error_does_not_block_the_first_condition_of_a_rule() {
    let mut network = network();
    let item = network.pattern("item", true);
    let search = |negated, exists| {
        positive(&CompilablePattern {
            negated,
            exists,
            conditions: vec![condition(0)],
            ..item.clone()
        })
    };
    network.install_conditions(1, &[search(true, false)]);
    network.install_conditions(2, &[search(false, true)]);
    network.host.reset();
    assert_eq!(network.rules(), [1]);
    network.host.erring = vec![(RuleId(1), 0), (RuleId(2), 0)];
    let first = network.assert("item", &[1]);
    assert!(network.rules().is_empty());
    assert_eq!(network.host.take_tested().len(), 2);
    network.host.erring.clear();
    let second = network.assert("item", &[2]);
    assert_eq!(network.rules(), [2]);
    network.assert("item", &[3]);
    assert_eq!(
        network.host.take_tested().len(),
        4,
        "every match is tested, although one has decided"
    );
    // Only later facts can replace the one that decided.
    network.retract(second);
    assert_eq!(network.host.take_tested().len(), 2);
    network.retract(first);
    assert_eq!(network.host.take_tested().len(), 0);
}

#[test]
fn an_error_in_a_constant_test_is_reported_for_the_facts_that_reach_it() {
    let mut network = network();
    let mut item = network.pattern("item", true);
    let fields = ConstantTest {
        slot: SlotIndex::Ordered(0),
        test_type: ConstantTestType::OrderedFieldCount {
            min: 1,
            max: Some(1),
        },
    };
    item.constant_tests = vec![fields, above(0, 0)];
    let mut first = node(1, None);
    first.tests = vec![ExpressionKey::new(ExpressionToken::Constant(
        AtomKey::Integer(400),
    ))];
    item.path = Some(path(vec![first]));
    network.install_conditions(1, &[positive(&item)]);
    network.install_conditions(2, &[negated(&item)]);
    network.host.reset();
    assert_eq!(network.rules(), [2]);
    assert_symbol(&mut network, "item");
    let both = (">", vec![RuleId(1), RuleId(2)]);
    assert_eq!(network.host.errors, [both], "once for both rules");
    assert!(network.rules().is_empty());
    network.assert("item", &[1, 2]);
    assert_eq!(network.host.errors.len(), 1);

    // A rule built over the fact tests it for the patterns that are new.
    network.install_conditions(3, &[positive(&item)]);
    assert_eq!(network.host.errors.len(), 1);
    let mut other = item.clone();
    other.constant_tests[1] = above(0, 5);
    network.install_conditions(4, &[positive(&other)]);
    assert_eq!(network.host.errors.len(), 2);
    assert_eq!(network.host.errors[1], (">", vec![RuleId(4)]));
}

#[test]
fn an_index_does_not_hide_the_errors_of_earlier_tests() {
    let mut network = network();
    let bound = network.pattern("bound", true);
    // The tests of a node are in source order: `?y&:(> ?y ?x)&?x`.
    let mut limited = above_x(&mut network, "item");
    let x = limited.negated_variable_slots[0].1;
    limited
        .negated_variable_slots
        .push((SlotIndex::Ordered(0), x, JoinTestType::Equal));
    network.install_conditions(1, &[positive(&bound), positive(&limited)]);
    // Enough facts for the memory to be indexed.
    for value in 0..40 {
        network.assert("item", &[value]);
    }
    assert_symbol(&mut network, "item");
    network.assert("bound", &[1]);
    assert_eq!(network.host.errors.len(), 1);

    let test = |test_type| JoinTest {
        alpha_slot: SlotIndex::Ordered(0),
        beta_var: crate::binding::field(0),
        test_type,
    };
    let tests = [
        test(JoinTestType::NotEqual),
        test(JoinTestType::Equal),
        test(JoinTestType::Compare(GREATER)),
        test(JoinTestType::Equal),
    ];
    assert_eq!(super::indexable_tests(&tests, None).count(), 1);
}

/// A test CE behind a condition is evaluated for each way in which a walk matches a fact.
/// If it has failed and cannot change, that is over after the first one, but not what the
/// pattern itself evaluates.
#[test]
fn a_test_ce_that_cannot_change_is_evaluated_once_for_a_walked_fact() {
    const KEYS: usize = 3;
    const FIELDS: usize = 20;
    for (negate, fixed) in [(false, false), (false, true), (true, false), (true, true)] {
        for asks_host in [false, true] {
            let mut network = network();
            let key = network.pattern("key", true);
            let x = key.variable_slots[0].1;
            // `(item $? ?&:(> ? ?x) $?)`, with a further call that reads `?x` or without.
            let mut member = tested_member(&mut network, vec![]);
            member.variable_slots.clear();
            let greater = JoinTestType::Compare(GREATER);
            member.negated_variable_slots = vec![(SlotIndex::Ordered(1), x, greater)];
            if asks_host {
                member.conditions = vec![condition(0)];
            }
            let member = if negate {
                negated(&member)
            } else {
                exists(&member)
            };
            let test = CompilableCondition::Predicate {
                condition: condition(1),
                own_join: false,
            };
            let conditions = [positive(&key), member, test];
            network.install_conditions(1, &conditions);
            network.host.failing.push((RuleId(1), 1));
            if fixed {
                network.host.fixed.push((RuleId(1), 1));
            }
            // The call in the pattern, the test CE and the errors of the comparison.
            let take = |network: &mut Network| {
                let tested = network.host.take_tested();
                let count = |index| tested.iter().filter(|it| it.1 == index).count();
                let errors = std::mem::take(&mut network.host.errors);
                (count(0), count(1), errors.len())
            };
            let calls = if asks_host { FIELDS } else { 0 };
            let ways = if fixed { 1 } else { FIELDS };
            let name = format!("negated: {negate}, fixed: {fixed}, host: {asks_host}");

            for _ in 0..KEYS {
                network.assert("key", &[0]);
            }
            take(&mut network);
            // The first field comes last and is no number. As an error, it blocks a negated
            // condition like a match.
            let item = assert_symbol_and(&mut network, "item", &[1; FIELDS]);
            let after_error = usize::from(negate && !fixed);
            let expected = (calls * KEYS, (ways + after_error) * KEYS, KEYS);
            assert_eq!(take(&mut network), expected, "{name}");

            // The same from the left, where a negated condition has its test CE evaluated
            // only if nothing blocks it.
            network.assert("key", &[0]);
            let expected = if negate {
                (usize::from(asks_host), 0, 0)
            } else {
                (calls, ways, 1)
            };
            assert_eq!(take(&mut network), expected, "{name}, new key");
            network.retract(item);
        }
    }
}
