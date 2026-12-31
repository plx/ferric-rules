//! Joins on the address of a fact that an earlier pattern matched.

use super::test_host::TestHost;
use super::MatchHost;
use crate::beta::{BetaNetwork, BetaNode, JoinTestType};
use crate::{
    AlphaEntryType, BoundField, BoundSlots, CompilableCondition, CompilablePattern, CompileError,
    FactId, NodeId, Relation, ReteCompiler, RuleId, Salience, SlotIndex, StringEncoding, Symbol,
    SymbolTable, Value,
};

#[derive(Default)]
struct Network {
    host: TestHost,
    compiler: ReteCompiler,
    symbols: SymbolTable,
}

impl Network {
    fn symbol(&mut self, name: &str) -> Symbol {
        self.symbols
            .intern_symbol(name, StringEncoding::Ascii)
            .unwrap()
    }

    fn relation(&mut self, name: &str) -> Relation {
        Relation::of_main(self.symbol(name))
    }

    /// `(relation ?v ...)`, or `?address <- (relation ?v ...)`.
    fn pattern(
        &mut self,
        address: Option<&str>,
        relation: &str,
        variables: &[&str],
    ) -> CompilablePattern {
        CompilablePattern {
            path: None,
            walk: None,
            conditions: vec![],
            join_key: None,
            entry_type: AlphaEntryType::OrderedRelation(self.relation(relation)),
            fact_variable: address.map(|name| self.symbol(name)),
            constant_tests: vec![],
            sequence: None,
            variable_slots: variables
                .iter()
                .enumerate()
                .map(|(field, name)| (SlotIndex::Ordered(field), self.symbol(name)))
                .collect(),
            negated_variable_slots: vec![],
            negated: false,
            exists: false,
        }
    }

    /// Install a rule and return its ID and the node above its terminal.
    fn install(&mut self, conditions: Vec<CompilableCondition>) -> (RuleId, NodeId) {
        let rule = self.compiler.allocate_rule_id();
        let plan = self
            .compiler
            .plan_conditions(Salience::DEFAULT, conditions)
            .unwrap();
        let (result, priming) =
            self.compiler
                .build_condition_plan(&mut self.host.rete, &self.host.facts, rule, plan);
        self.host.drive().prime_rule(&priming);
        self.validate();
        let terminal = self.host.rete.beta.get_node(result.terminal_node).unwrap();
        (rule, terminal.parent_node().unwrap())
    }

    fn assert(&mut self, relation: &str, fields: &[Value]) -> FactId {
        let relation = self.relation(relation);
        let fact = self
            .host
            .facts
            .assert_ordered(relation, fields.iter().cloned().collect());
        self.host.assert(fact);
        fact
    }

    fn address(&self, fact: FactId) -> Value {
        Value::FactAddress(self.host.fact_address(fact).unwrap())
    }

    /// Find again what a decoded network lacks.
    fn restore(&mut self) {
        let mut rete = std::mem::take(&mut self.host.rete);
        rete.restore(&self.host.facts, |fact| self.host.fact_address(fact))
            .unwrap();
        self.host.rete = rete;
    }

    /// The facts of each match of `rule`.
    fn matches(&self, rule: RuleId) -> Vec<Vec<FactId>> {
        let rete = &self.host.rete;
        let activations = rete.agenda.iter_ordered();
        activations
            .filter(|activation| activation.rule == rule)
            .map(|activation| {
                rete.token_store
                    .collect_all_facts(activation.token)
                    .to_vec()
            })
            .collect()
    }

    fn validate(&self) {
        self.host.rete.debug_assert_consistency();
        self.host
            .rete
            .validate_snapshot_checked(&self.host.facts, &self.symbols)
            .unwrap();
        self.compiler
            .validate_snapshot_checked(&self.host.rete, &self.symbols)
            .unwrap();
    }
}

/// Where a join binds the address of its fact.
fn address_of(beta: &BetaNetwork, join: NodeId) -> BoundField {
    let Some(BetaNode::Join { bindings, .. }) = beta.get_node(join) else {
        panic!("a positive pattern has a join");
    };
    let index = bindings.place(None).expect("a later pattern reads it");
    BoundField { node: join, index }
}

fn positive(pattern: CompilablePattern) -> CompilableCondition {
    CompilableCondition::Pattern(pattern)
}

fn negated(pattern: CompilablePattern) -> CompilableCondition {
    CompilableCondition::Pattern(CompilablePattern {
        negated: true,
        ..pattern
    })
}

#[test]
fn rules_share_a_join_whatever_they_do_with_the_address() {
    let mut network = Network::default();
    let plain = network.pattern(None, "item", &["x"]);
    let (_, item) = network.install(vec![positive(plain)]);

    let first = network.pattern(Some("f"), "item", &["x"]);
    let second = network.pattern(None, "holder", &["f"]);
    let (_, holder) = network.install(vec![positive(first), positive(second)]);

    // Neither the name of the address nor a field variable before it matters.
    let first = network.pattern(Some("g"), "item", &["y"]);
    let second = network.pattern(None, "holder", &["g"]);
    let third = network.pattern(None, "holder", &["g", "z"]);
    let (_, last) = network.install(vec![positive(first), positive(second), positive(third)]);

    let beta = &network.host.rete.beta;
    let parent = |node: NodeId| beta.get_node(node).unwrap().parent_node().unwrap();
    assert_eq!(parent(holder), item);
    assert_eq!(parent(last), holder);
    let BetaNode::Join { tests, .. } = beta.get_node(holder).unwrap() else {
        panic!("a positive pattern has a join");
    };
    assert_eq!(tests.len(), 1);
    assert_eq!(tests[0].beta_var, address_of(beta, item));
    assert_eq!(tests[0].test_type, JoinTestType::Equal);
}

#[test]
fn a_late_rule_gets_the_addresses_of_facts_that_are_already_matched() {
    let mut network = Network::default();
    let item = network.pattern(None, "item", &["x"]);
    let link = network.pattern(None, "link", &["x", "y"]);
    let (pairs, linked) = network.install(vec![positive(item), positive(link)]);
    // Enough matches for the joins to look them up in an index.
    let items: Vec<_> = (0..20)
        .map(|n| {
            network.assert("link", &[Value::Integer(n), Value::Integer(-n)]);
            network.assert("item", &[Value::Integer(n)])
        })
        .collect();
    let address = network.address(items[3]);
    network.assert("holder", &[address]);

    let item = network.pattern(Some("f"), "item", &["x"]);
    let link = network.pattern(Some("g"), "link", &["x", "y"]);
    let holder = network.pattern(None, "holder", &["f"]);
    let free = network.pattern(None, "holder", &["g"]);
    let (joined, _) = network.install(vec![
        positive(item.clone()),
        positive(link.clone()),
        positive(holder.clone()),
    ]);
    let (unheld, _) = network.install(vec![
        positive(item),
        positive(link),
        negated(holder),
        negated(free),
    ]);
    assert_eq!(network.matches(pairs).len(), 20);
    assert_eq!(network.matches(joined)[0][0], items[3]);
    assert_eq!(network.matches(joined).len(), 1);
    assert_eq!(network.matches(unheld).len(), 19);

    // The new holder finds the old match through its address.
    let beta = &network.host.rete.beta;
    let memory = beta.memory_id_for_node(linked).unwrap();
    let source = beta.get_node(linked).unwrap().parent_node().unwrap();
    let variable = address_of(beta, source);
    let memory = beta.get_memory(memory).unwrap();
    assert!(memory.is_var_indexed(variable));
    let address = network.address(items[7]);
    let key = crate::AtomKey::from_value(&address).unwrap();
    assert_eq!(memory.lookup_by_var(variable, &key).unwrap().len(), 1);
    network.assert("holder", &[address]);
    assert_eq!(network.matches(joined).len(), 2);
    assert_eq!(network.matches(unheld).len(), 18);

    network.host.retract(items[7]);
    assert_eq!(network.matches(joined).len(), 1);
    assert_eq!(network.matches(unheld).len(), 18);
    network.validate();
}

#[test]
fn only_the_address_of_the_matched_fact_joins() {
    let mut network = Network::default();
    let item = network.pattern(Some("f"), "item", &["x"]);
    let holder = network.pattern(None, "holder", &["f"]);
    let (joined, _) = network.install(vec![positive(item), positive(holder)]);

    let old = network.assert("item", &[Value::Integer(1)]);
    let of_old = network.address(old);
    network.host.retract(old);
    let item = network.assert("item", &[Value::Integer(1)]);
    network.host.epoch = 1;
    let of_later_epoch = network.address(item);
    network.host.epoch = 0;
    for stale in [of_old, of_later_epoch, Value::Integer(2)] {
        network.assert("holder", &[stale]);
        assert!(network.matches(joined).is_empty());
    }
    let address = network.address(item);
    network.assert("holder", &[address]);
    assert_eq!(network.matches(joined).len(), 1);
    network.validate();

    network.host.reset();
    network.host.epoch = 1;
    network.validate();
    let item = network.assert("item", &[Value::Integer(1)]);
    let address = network.address(item);
    network.assert("holder", &[address]);
    assert_eq!(network.matches(joined).len(), 1);
    network.validate();
}

/// A snapshot does not hold what tokens bind, so there is nothing to forge.
#[test]
fn restored_tokens_bind_the_addresses_of_their_facts() {
    let (mut network, item, join) = {
        let mut network = Network::default();
        let item = network.pattern(Some("f"), "item", &["x"]);
        // Without an index, which would report the binding first.
        let mut holder = network.pattern(None, "holder", &["f"]);
        let (field, name) = holder.variable_slots.pop().unwrap();
        holder
            .negated_variable_slots
            .push((field, name, JoinTestType::NotEqual));
        let (_, holder) = network.install(vec![positive(item), positive(holder)]);
        let item = network.assert("item", &[Value::Integer(1)]);
        let holder = network.host.rete.beta.get_node(holder).unwrap();
        let join = holder.parent_node().unwrap();
        (network, item, join)
    };
    let rejection = |network: &Network| {
        network
            .host
            .rete
            .validate_snapshot(&network.host.facts, &network.symbols)
            .unwrap_err()
    };

    let address_place = address_of(&network.host.rete.beta, join).index as usize;
    let token = network.host.rete.token_store.tokens_containing(item);
    let token = token.collect::<Vec<_>>()[0];
    let bind = |network: &mut Network, value: Option<Value>| {
        let tokens = &mut network.host.rete.token_store.tokens;
        let values = &mut tokens.get_mut(token).unwrap().values;
        values[address_place] = value.map(crate::binding::ValueRef::new);
    };
    let bound = |network: &Network| {
        let token = network.host.rete.token_store.get(token).unwrap();
        token.values[address_place].clone().map(|it| (*it).clone())
    };
    let is = |value: Option<Value>, address: &Value| {
        value.is_some_and(|value| value.structural_eq(address))
    };
    let address = network.address(item);
    for forged in [None, Some(Value::Integer(1))] {
        bind(&mut network, forged);
        network.restore();
        assert!(is(bound(&network), &address));
        network.validate();
    }
    // The address belongs to the epoch in which the snapshot was taken.
    network.host.epoch = 1;
    let of_other_epoch = network.address(item);
    network.restore();
    assert!(is(bound(&network), &of_other_epoch));

    // A test on the address reads what its join binds.
    let Some(BetaNode::Join { bindings, .. }) = network.host.rete.beta.nodes.get_mut(&join) else {
        panic!("a positive pattern has a join");
    };
    *bindings = bindings
        .iter()
        .flatten()
        .map(Some)
        .collect::<BoundSlots>()
        .into();
    assert_eq!(rejection(&network), "join test reads what is not bound");
}

#[test]
fn a_fact_variable_needs_a_positive_pattern_and_a_new_name() {
    let mut network = Network::default();
    let named = network.pattern(Some("f"), "item", &[]);
    let own_field = network.pattern(Some("f"), "item", &["f"]);
    let field = network.pattern(None, "item", &["f"]);
    let other = network.pattern(None, "other", &["x"]);
    let ncc = |conditions| CompilableCondition::Ncc(conditions);
    for rejected in [
        vec![positive(own_field)],
        vec![positive(field.clone()), positive(named.clone())],
        vec![positive(named.clone()), positive(named.clone())],
        vec![negated(named.clone())],
        vec![positive(field.clone()), ncc(vec![positive(named.clone())])],
    ] {
        let plan = network
            .compiler
            .plan_conditions(Salience::DEFAULT, rejected.clone());
        assert!(
            matches!(plan, Err(CompileError::Validation(_))),
            "{rejected:?}"
        );
    }
    // A name bound within a negation is free after it.
    for accepted in [
        vec![negated(field.clone()), positive(named.clone())],
        vec![
            ncc(vec![positive(field.clone()), positive(other)]),
            positive(named.clone()),
            positive(field),
        ],
    ] {
        network.install(accepted);
    }
}
