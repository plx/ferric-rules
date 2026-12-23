//! The engine as the host of its own Rete network.
//!
//! Every change to working memory or the rule set goes through
//! [`Engine::drive`]. The network then evaluates test CEs and pushes auto-focus
//! modules at the point where propagation reaches them, as CLIPS 6.30 does. A
//! match condition therefore sees the engine in the middle of that change; it
//! can read the engine but not change facts, rules or focus
//! (`allow_engine_effects` is off).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use ferric_rules_core::{
    AtomKey, FactBase, FactId, MatchHost, NetworkDrive, PredicateMatch, ReteNetwork,
};
use ferric_rules_core::{RuleId, Token};

use crate::actions::{self, ActionError, CompiledTestCondition};
use crate::engine::{rule_index_get, Engine};
use crate::evaluator::{is_builtin_callable, RuntimeExpr};
use crate::modules::ModuleId;
use crate::tracing_support::ferric_event;

pub(crate) struct EngineHost<'e>(&'e mut Engine);

impl MatchHost for EngineHost<'_> {
    fn network(&self) -> &ReteNetwork {
        &self.0.rete
    }

    fn facts(&self) -> &FactBase {
        &self.0.fact_base
    }

    fn split(&mut self) -> (&mut ReteNetwork, &FactBase) {
        (&mut self.0.rete, &self.0.fact_base)
    }

    fn test(&mut self, candidate: PredicateMatch<'_>) -> bool {
        self.0.evaluate_match_condition(&candidate)
    }

    fn test_identity(&self, rule: RuleId, condition_index: u32) -> Option<u64> {
        let info = rule_index_get(&self.0.rule_info, rule)?;
        let module = *rule_index_get(&self.0.rule_modules, rule)?;
        let CompiledTestCondition::Expr(test) =
            info.test_conditions.get(condition_index as usize)?;
        let mut state = DefaultHasher::new();
        hash_test(test, module, &mut state).then(|| state.finish())
    }

    fn auto_focus(&mut self, rule: RuleId) {
        if let Some(&module) = rule_index_get(&self.0.rule_modules, rule) {
            self.0.module_registry.push_focus(module);
        } else {
            self.0.report_invariant_violation(&format!(
                "auto-focus for rule {rule:?} has no module metadata"
            ));
        }
    }
}

/// Hash the parts of a test expression that CLIPS compares to share a join:
/// calls, globals and constants, wherever they stand in the source. Names other
/// than builtins depend on the module. Returns false for a form that is not
/// compared here, such as a query or a procedural body.
fn hash_test(expression: &RuntimeExpr, module: ModuleId, state: &mut DefaultHasher) -> bool {
    std::mem::discriminant(expression).hash(state);
    match expression {
        RuntimeExpr::Literal(value) => {
            let key = AtomKey::from_value(value);
            key.hash(state);
            key.is_some()
        }
        RuntimeExpr::GlobalVar { name, .. } => {
            (module, name).hash(state);
            true
        }
        RuntimeExpr::Call { name, args, .. } => {
            let scope = (!is_builtin_callable(name)).then_some(module);
            (scope, name, args.len()).hash(state);
            args.iter()
                .all(|argument| hash_test(argument, module, state))
        }
        _ => false,
    }
}

impl Engine {
    /// Start one operation on the network with this engine as its host.
    pub(crate) fn drive(&mut self) -> NetworkDrive<EngineHost<'_>> {
        NetworkDrive::new(EngineHost(self))
    }

    /// Remove a live fact from working memory, then from the network. CLIPS
    /// unlinks a fact before it retracts the fact's matches, so a test CE that
    /// the retraction unblocks no longer sees it. Returns whether it was live.
    pub(crate) fn retract_fact_internal(&mut self, id: FactId) -> bool {
        let Some(entry) = self.fact_base.retract(id) else {
            return false;
        };
        self.host.remove(id);
        self.drive().retract_fact(id, &entry.fact);
        true
    }

    fn report_invariant_violation(&mut self, message: &str) {
        self.action_diagnostics.push(ActionError::EvalError(format!(
            "internal invariant violation: {message}"
        )));
    }

    /// Whether a partial match passes a test CE or another match-time
    /// condition. An evaluation error is recorded and does not match.
    fn evaluate_match_condition(&mut self, candidate: &PredicateMatch<'_>) -> bool {
        let rule = candidate.rule;
        let condition_index = candidate.condition_index as usize;
        let Some(info) = rule_index_get(&self.rule_info, rule).cloned() else {
            self.report_invariant_violation(&format!(
                "predicate for rule {rule:?} has no executable metadata"
            ));
            return false;
        };
        let Some(condition) = info.test_conditions.get(condition_index) else {
            self.action_diagnostics.push(ActionError::EvalError(format!(
                "rule `{}` references missing match condition {condition_index}",
                info.name
            )));
            return false;
        };
        let Some(current_module) = rule_index_get(&self.rule_modules, rule).copied() else {
            self.report_invariant_violation(&format!(
                "predicate for rule {rule:?} has no module metadata"
            ));
            return false;
        };
        // A predicate sees only the facts already matched at its position.
        // Later pattern addresses remain unbound in this private token copy.
        // The graph retains its original pass-through bindings. Conditions
        // that cannot read an address skip the copy entirely.
        let mut bound_token: Option<Token> = None;
        if info.condition_reads_fact_addresses(
            condition_index,
            &self.symbol_table,
            self.config.string_encoding,
        ) {
            let facts = self
                .rete
                .token_store
                .collect_all_facts(candidate.parent_token);
            actions::bind_fact_addresses(
                bound_token.insert(candidate.token.clone()),
                info.as_ref(),
                &facts,
                &self.symbol_table,
                self.config.string_encoding,
                &self.fact_base,
                self.initial_fact_id,
                self.fact_epoch,
                self.fact_index_starts_at_zero,
            );
        }
        let evaluation = {
            let mut context = actions::ActionExecutionContext {
                engine: self,
                current_module,
            };
            actions::evaluate_test_condition(
                bound_token.as_ref().unwrap_or(candidate.token),
                info.as_ref(),
                condition,
                &mut context,
            )
        };
        match evaluation {
            Ok(passed) => passed,
            Err(error) => {
                ferric_event!(
                    warn,
                    rule = %info.name,
                    error = %error,
                    "match_condition_eval_error"
                );
                self.action_diagnostics.push(error);
                false
            }
        }
    }
}
