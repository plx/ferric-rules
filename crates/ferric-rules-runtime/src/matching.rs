//! The engine as the host of its own Rete network.
//!
//! Every change to working memory or the rule set goes through
//! [`Engine::drive`]. The network then evaluates test CEs and pushes auto-focus
//! modules at the point where propagation reaches them, as CLIPS 6.30 does. A
//! match condition therefore sees the engine in the middle of that change; it
//! can read the engine but not change facts, rules or focus
//! (`allow_engine_effects` is off).

use ferric_rules_core::{BindingSet, RuleId};
use ferric_rules_core::{
    ComparisonError, FactAddress, FactBase, FactId, MatchHost, NetworkDrive, PredicateMatch,
    ReteNetwork, TestOutcome,
};

use crate::actions::{self, ActionError};
use crate::callable_names::is_extension;
use crate::engine::{rule_index_get, Engine};
use crate::evaluator::{has_specialized_parser, is_builtin_callable, is_fixed, EvalError};
use crate::fact_address::make_fact_address;
use crate::modules::ModuleId;
use crate::qualified_name::parse_qualified_name;
use crate::tracing_support::ferric_event;

pub(crate) struct EngineHost<'e>(&'e mut Engine);

impl Drop for EngineHost<'_> {
    /// End the operation: nothing is pending between two of them.
    fn drop(&mut self) {
        self.0.settle_activation_draws();
    }
}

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

    fn fact_address(&self, fact: FactId) -> Option<FactAddress> {
        make_fact_address(
            &self.0.fact_base,
            self.0.initial_fact_id,
            self.0.fact_epoch,
            self.0.fact_index_starts_at_zero,
            fact,
        )
    }

    fn test(&mut self, candidate: PredicateMatch<'_>) -> TestOutcome {
        match self.0.evaluate_match_condition(&candidate) {
            Ok(passed) => passed.into(),
            Err(error) => {
                let rules = self.0.rete.rules_with_condition(&candidate);
                self.0.report_condition_error(&rules, error)
            }
        }
    }

    fn is_fixed(&self, rule: RuleId, condition_index: u32) -> bool {
        rule_index_get(&self.0.rule_info, rule)
            .and_then(|info| info.test_conditions.get(condition_index as usize))
            .is_some_and(|actions::CompiledTestCondition::Expr(test)| is_fixed(test))
    }

    fn comparison_error(&mut self, error: ComparisonError, rules: &[RuleId]) {
        let error = EvalError::TypeError {
            function: error.function.to_owned(),
            expected: "INTEGER or FLOAT".to_owned(),
            actual: error.actual.to_owned(),
            span: None,
        };
        self.0.report_condition_error(rules, error.into());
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

/// How an [`ExpressionKey`] names the function that `module` calls `name`.
///
/// Rules of all modules share a test with the same key, so only a function that no
/// module can define goes by its bare name. Returns `None` if the call does not name
/// exactly one construct.
pub(crate) fn function_name(engine: &Engine, module: ModuleId, name: &str) -> Option<String> {
    if (is_builtin_callable(name) && !is_extension(name)) || has_specialized_parser(name) {
        return Some(name.to_owned());
    }
    // As when the call runs, a generic function comes before a deffunction.
    let generic = definitions(engine, module, "defgeneric", name);
    single(if generic.is_empty() {
        definitions(engine, module, "deffunction", name)
    } else {
        generic
    })
}

/// How an [`ExpressionKey`] names the global that `module` calls `name`.
pub(crate) fn global_name(engine: &Engine, module: ModuleId, name: &str) -> Option<String> {
    single(definitions(engine, module, "defglobal", name))
}

fn single(mut names: Vec<String>) -> Option<String> {
    let name = names.pop();
    name.filter(|_| names.is_empty())
}

/// The qualified names of what `name` can mean in `module`.
fn definitions(engine: &Engine, module: ModuleId, construct_type: &str, name: &str) -> Vec<String> {
    let Ok(name) = parse_qualified_name(name) else {
        return Vec::new();
    };
    let local_name = name.local_name();
    let mut owners = match construct_type {
        "defglobal" => engine.globals.modules_for_name(local_name),
        "deffunction" => engine.functions.modules_for_name(local_name),
        _ => engine.generics.modules_for_name(local_name),
    };
    let modules = &engine.module_registry;
    if let Some(qualifier) = name.module_name() {
        let owner = modules.get_by_name(qualifier);
        owners.retain(|&it| Some(it) == owner);
    } else if owners.contains(&module) {
        owners = vec![module];
    } else {
        owners.retain(|&it| modules.is_construct_visible(module, it, construct_type, local_name));
    }
    let names = owners.into_iter().filter_map(|owner| {
        let owner = modules.module_name(owner)?;
        Some(format!("{owner}::{local_name}"))
    });
    names.collect()
}

impl Engine {
    /// Start one operation on the network with this engine as its host.
    pub(crate) fn drive(&mut self) -> NetworkDrive<EngineHost<'_>> {
        NetworkDrive::new(EngineHost(self))
    }

    /// Remove a live fact from working memory, then from the network. CLIPS
    /// unlinks a fact before it retracts the fact's matches, so a test CE that
    /// the retraction unblocks no longer sees it. Returns whether it was live.
    /// The running evaluation can still copy its contents.
    pub(crate) fn retract_fact_internal(&mut self, id: FactId) -> bool {
        let Some(entry) = self.fact_base.retract(id) else {
            return false;
        };
        self.failed_target = false;
        self.host.remove(id);
        self.retracted_facts
            .unlink(self.fact_epoch, &entry, &mut self.fact_base);
        self.drive().retract_fact(&entry);
        self.retracted_facts.keep(self.fact_epoch, &entry);
        if self.config.action_loop_budget_is_active() {
            self.retired_facts
                .retire(self.fact_epoch, entry.timestamp, entry.fact);
        }
        true
    }

    /// Advance the random stream by one draw for each activation created since
    /// the last call, as CLIPS does when it creates them.
    pub(crate) fn settle_activation_draws(&mut self) {
        self.globals.random.skip(self.rete.agenda.take_created());
    }

    fn report_invariant_violation(&mut self, message: &str) {
        self.action_diagnostics.push(ActionError::EvalError(format!(
            "internal invariant violation: {message}"
        )));
    }

    /// Record an error in a condition of `rules`. As in CLIPS, it also ends the
    /// execution that has led to the match; see [`Engine::halted_by_condition`].
    /// Where CLIPS would have no error, the condition just fails.
    #[cold]
    fn report_condition_error(&mut self, rules: &[RuleId], error: ActionError) -> TestOutcome {
        // The variants of a rule with `or` have one name, but not always
        // neighbouring IDs.
        let mut seen = rustc_hash::FxHashSet::default();
        let names: Vec<_> = rules
            .iter()
            .filter_map(|&rule| Some(&rule_index_get(&self.rule_info, rule)?.name))
            .filter(|&name| seen.insert(name))
            .cloned()
            .collect();
        ferric_event!(
            warn,
            rules = ?names,
            error = %error,
            "match_condition_eval_error"
        );
        let own_limit = matches!(&error, ActionError::Evaluator(error) if error.is_own_limit());
        self.action_diagnostics.push(ActionError::Condition {
            rules: names,
            error: Box::new(error),
        });
        if own_limit {
            return TestOutcome::Fail;
        }
        self.halted_by_condition = true;
        TestOutcome::Error
    }

    /// Whether a partial match passes a test CE or another match-time
    /// condition.
    fn evaluate_match_condition(
        &mut self,
        candidate: &PredicateMatch<'_>,
    ) -> Result<bool, ActionError> {
        let rule = candidate.rule;
        let condition_index = candidate.condition_index as usize;
        let invariant = |message: String| {
            ActionError::EvalError(format!("internal invariant violation: {message}"))
        };
        let Some(info) = rule_index_get(&self.rule_info, rule).cloned() else {
            return Err(invariant(format!(
                "predicate for rule {rule:?} has no executable metadata"
            )));
        };
        let Some(condition) = info.test_conditions.get(condition_index) else {
            return Err(ActionError::EvalError(format!(
                "rule `{}` references missing match condition {condition_index}",
                info.name
            )));
        };
        let Some(current_module) = rule_index_get(&self.rule_modules, rule).copied() else {
            return Err(invariant(format!(
                "predicate for rule {rule:?} has no module metadata"
            )));
        };
        // A predicate sees only the facts already matched at its position.
        // Later pattern addresses remain unbound in this private copy.
        // The graph retains its original pass-through bindings. Conditions
        // that cannot read an address skip the copy entirely.
        let mut with_addresses: Option<BindingSet> = None;
        let matched = candidate.parent_token.filter(|_| {
            info.condition_reads_fact_addresses(
                condition_index,
                &self.symbol_table,
                self.config.string_encoding,
            )
        });
        if let Some(matched) = matched {
            let mut facts = self.rete.token_store.collect_all_facts(matched);
            facts.extend(candidate.fact);
            actions::bind_fact_addresses(
                with_addresses.insert(candidate.bindings.clone()),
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
        let mut context = actions::ActionExecutionContext {
            engine: self,
            current_module,
        };
        actions::evaluate_test_condition(
            with_addresses.as_ref().unwrap_or(candidate.bindings),
            info.as_ref(),
            condition,
            &mut context,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_conditions_that_compute_from_their_variables_are_fixed() {
        for (test, fixed) in [
            ("(> (+ ?x 1) 2)", true),
            ("(and (numberp ?x) (not (eq ?x 3)))", true),
            ("(> ?x ?*limit*)", false),
            ("(> ?x (random))", false),
            ("(or (> ?x 1) (big ?x))", false),
            ("(any-factp ((?f b)) (> ?x 1))", false),
            ("(printout t ?x)", false),
        ] {
            let mut engine = Engine::with_rules(&format!(
                "(defglobal ?*limit* = 1)
                 (deffunction big (?x) (> ?x 1))
                 (defrule r (a ?x) (not (and (b) (c))) (test {test}) =>)"
            ))
            .unwrap();
            let has_test = |it: &Option<_>| it.is_some();
            let rule = engine.rule_info.iter().position(has_test).unwrap();
            let rule = RuleId(rule.try_into().unwrap());
            let host = EngineHost(&mut engine);
            assert_eq!(host.is_fixed(rule, 0), fixed, "{test}");
            assert!(!host.is_fixed(rule, 1), "no such condition");
        }
    }
}
