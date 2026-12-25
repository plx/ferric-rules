//! A [`MatchHost`] for core tests: scripted test CEs and a log of the calls.

use super::{MatchHost, NetworkDrive, PredicateMatch, ReteNetwork};
use crate::{
    AtomKey, ComparisonError, ExpressionKey, ExpressionToken, FactAddress, FactBase, FactId,
    HostTests, MatchCondition, RuleId, RuleVariables, TestOutcome, TestOwner, Value, VarId,
};

/// A match-time condition that is the same expression in all rules that have it.
pub(crate) fn condition(index: u32) -> MatchCondition {
    let key = ExpressionToken::Constant(AtomKey::Integer(i64::from(index)));
    MatchCondition {
        index,
        key: Some(ExpressionKey::new(key)),
        variables: Vec::new(),
    }
}

/// One such condition of a rule as a node evaluates it.
pub(crate) fn tests_of(rule: RuleId, condition: u32) -> HostTests {
    HostTests {
        owners: vec![TestOwner {
            rule,
            conditions: vec![condition],
            variables: RuleVariables::default(),
        }],
    }
}

/// Owns a network and its facts. A match-time condition passes unless its rule
/// and condition index are listed in `failing` or `erring`.
#[derive(Default)]
pub(crate) struct TestHost {
    pub(crate) rete: ReteNetwork,
    pub(crate) facts: FactBase,
    pub(crate) failing: Vec<(RuleId, u32)>,
    pub(crate) erring: Vec<(RuleId, u32)>,
    /// Conditions whose outcome never changes.
    pub(crate) fixed: Vec<(RuleId, u32)>,
    /// Conditions in evaluation order.
    pub(crate) tested: Vec<(RuleId, u32)>,
    /// The first variable that each of them was evaluated with.
    pub(crate) values: Vec<Option<Value>>,
    /// Comparisons that were errors, with the rules they were reported for.
    pub(crate) errors: Vec<(&'static str, Vec<RuleId>)>,
    /// Auto-focus notices in emission order.
    pub(crate) notices: Vec<RuleId>,
    /// The epoch of the addresses it gives facts.
    pub(crate) epoch: u64,
}

impl TestHost {
    pub(crate) fn drive(&mut self) -> NetworkDrive<&mut Self> {
        NetworkDrive::new(self)
    }

    /// Propagate a fact already added to `facts`.
    pub(crate) fn assert(&mut self, fact: FactId) {
        self.drive().assert_fact(fact);
        self.rete.debug_assert_consistency();
    }

    pub(crate) fn retract(&mut self, fact: FactId) {
        let entry = self.facts.retract(fact).unwrap();
        self.drive().retract_fact(&entry);
        self.rete.debug_assert_consistency();
    }

    pub(crate) fn reset(&mut self) {
        self.facts = FactBase::new();
        self.drive().clear_working_memory();
        self.rete.debug_assert_consistency();
    }

    pub(crate) fn take_notices(&mut self) -> Vec<RuleId> {
        std::mem::take(&mut self.notices)
    }

    pub(crate) fn take_tested(&mut self) -> Vec<(RuleId, u32)> {
        std::mem::take(&mut self.tested)
    }

    /// The rules of all activations, in agenda order.
    pub(crate) fn agenda_rules(&self) -> Vec<RuleId> {
        self.rete
            .agenda
            .iter_ordered()
            .map(|activation| activation.rule)
            .collect()
    }
}

impl MatchHost for TestHost {
    fn network(&self) -> &ReteNetwork {
        &self.rete
    }

    fn facts(&self) -> &FactBase {
        &self.facts
    }

    fn split(&mut self) -> (&mut ReteNetwork, &FactBase) {
        (&mut self.rete, &self.facts)
    }

    fn fact_address(&self, fact: FactId) -> Option<FactAddress> {
        let timestamp = self.facts.get(fact)?.timestamp;
        Some(FactAddress::new(
            fact,
            self.epoch,
            timestamp,
            timestamp.get(),
        ))
    }

    fn test(&mut self, candidate: PredicateMatch<'_>) -> TestOutcome {
        assert!(
            candidate
                .parent_token
                .map_or(true, |token| self.rete.token_store.get(token).is_some()),
            "a condition sees a live partial match"
        );
        let condition = (candidate.rule, candidate.condition_index);
        self.tested.push(condition);
        let value = candidate.bindings.get(VarId(0));
        self.values.push(value.map(|value| (**value).clone()));
        if self.erring.contains(&condition) {
            let rules = self.rete.rules_with_condition(&candidate);
            self.errors.push(("condition", rules));
            TestOutcome::Error
        } else {
            (!self.failing.contains(&condition)).into()
        }
    }

    fn is_fixed(&self, rule: RuleId, condition_index: u32) -> bool {
        self.fixed.contains(&(rule, condition_index))
    }

    fn comparison_error(&mut self, error: ComparisonError, rules: &[RuleId]) {
        self.errors.push((error.function, rules.to_vec()));
    }

    fn auto_focus(&mut self, rule: RuleId) {
        self.notices.push(rule);
    }
}
