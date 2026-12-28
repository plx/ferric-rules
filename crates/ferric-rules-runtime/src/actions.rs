//! RHS action execution for rule firings.
//!
//! - `GlobalVariable` reads and writes via `GlobalStore`.
//! - `modify`/`duplicate` support template-aware slot overrides.
//! - `printout` with per-channel output capture via `OutputRouter`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use ferric_rules_core::beta::Salience;
use ferric_rules_core::binding::{BindingSet, ValueRef, VarId, VarMap};
use ferric_rules_core::{EncodingError, FactBase, FactId, SymbolTable, Value};
use ferric_rules_parser::{Action, ActionExpr, FunctionCall, LiteralKind, LiteralValue};

use crate::builtin_validation::is_expansion;
use crate::evaluator::{CompactFactBinding, EvalError};
use crate::query_cursor::{ActionQueryCursor, QueryCandidate};
use crate::sequence_expansion::Sequence;
use crate::tracing_support::{ferric_event, ferric_span};
use crate::Engine;

type RuntimeBindingEnv = HashMap<String, Value>;

pub(crate) struct ActionExecutionContext<'a> {
    pub engine: &'a mut Engine,
    pub current_module: crate::modules::ModuleId,
}

struct ActionEvalEnv {
    allow_engine_effects: bool,
    /// Whether the actions reached a `return`, even one whose value failed.
    returned: bool,
    /// Query membership has lexical scope independent of ordinary loop values.
    compact_facts: crate::evaluator::CompactFactBindings,
    runtime_bindings: RuntimeBindingEnv,
    /// `NAME-index` of the enclosing `progn$` and `foreach` loops. A read takes
    /// the loop's value, while a `bind` assigns the rule's local of that name.
    index_names: HashSet<String>,
    /// Reused storage for the merged frame built while RHS locals exist.
    merged_frame: RuntimeFrame,
}

impl Default for ActionEvalEnv {
    fn default() -> Self {
        Self {
            allow_engine_effects: true,
            returned: false,
            compact_facts: HashMap::default(),
            runtime_bindings: HashMap::default(),
            index_names: HashSet::default(),
            merged_frame: Default::default(),
        }
    }
}

/// An evaluation frame: its bindings and the names they are keyed by.
type RuntimeFrame = (BindingSet, VarMap);

fn flush_deferred_printout(context: &mut ActionExecutionContext<'_>) {
    for (channel, text) in context.engine.globals.take_printout_events() {
        context.engine.router.write(&channel, &text);
    }
}

/// Write action output directly to the router, after any output that
/// evaluation has queued, so a direct write never overtakes earlier text.
fn write_output(context: &mut ActionExecutionContext<'_>, channel: &str, text: &str) {
    flush_deferred_printout(context);
    context.engine.router.write(channel, text);
}

impl ActionEvalEnv {
    /// Mask outer RHS locals while query/loop bindings are in scope, then
    /// restore them even when the body returns an error or a rule return.
    fn with_local_scope<'a, T>(
        &mut self,
        names: impl IntoIterator<Item = &'a str>,
        execute: impl FnOnce(&mut Self) -> Result<T, ActionError>,
    ) -> Result<T, ActionError> {
        // Scopes hold a few names and are entered once per query candidate,
        // so a small list beats a map here.
        let mut saved = smallvec::SmallVec::<[(&str, Option<Value>); 4]>::new();
        for name in names {
            let name = name.strip_prefix("$?").unwrap_or(name);
            if saved.iter().all(|(seen, _)| *seen != name) {
                saved.push((name, self.runtime_bindings.remove(name)));
            }
        }
        let result = execute(self);
        for (name, previous) in saved {
            if let Some(value) = previous {
                self.runtime_bindings.insert(name.to_string(), value);
            } else {
                self.runtime_bindings.remove(name);
            }
        }
        result
    }

    /// Mask the field variable of a `progn$` or `foreach` as
    /// [`Self::with_local_scope`] does, and shadow reads of its index.
    fn with_field_scope<T>(
        &mut self,
        field: &str,
        index: &str,
        execute: impl FnOnce(&mut Self) -> Result<T, ActionError>,
    ) -> Result<T, ActionError> {
        let entered = self.index_names.insert(index.to_owned());
        let result = self.with_local_scope([field], execute);
        if entered {
            self.index_names.remove(index);
        }
        result
    }

    /// Compact references follow query membership even when a loop reuses the
    /// ordinary variable name. A nested query replaces members of the same name
    /// with its own while it runs, and they are restored however it ends.
    fn with_compact_scope<'a, T>(
        &mut self,
        members: impl IntoIterator<Item = &'a str>,
        execute: impl FnOnce(&mut Self) -> Result<T, ActionError>,
    ) -> Result<T, ActionError> {
        let saved: smallvec::SmallVec<[(&str, Option<CompactFactBinding>); 4]> = members
            .into_iter()
            .map(|name| (name, self.compact_facts.remove(name)))
            .collect();
        let result = execute(self);
        for (name, previous) in saved {
            if let Some(binding) = previous {
                self.compact_facts.insert(name.to_string(), binding);
            } else {
                self.compact_facts.remove(name);
            }
        }
        result
    }

    fn make_eval_context<'ctx>(
        matched: &'ctx BindingSet,
        rule_info: &'ctx CompiledRuleInfo,
        context: &'ctx mut ActionExecutionContext<'_>,
        compact_facts: &'ctx crate::evaluator::CompactFactBindings,
        allow_engine_effects: bool,
    ) -> crate::evaluator::EvalContext<'ctx> {
        let engine = &mut *context.engine;
        let (call_depth, expression_depth) = engine.eval_depth_floor;
        crate::evaluator::EvalContext {
            // A condition is bound to its rule's globals even when a root
            // `reset` matches it.
            global_module: (!allow_engine_effects).then_some(context.current_module),
            engine,
            bindings: matched,
            var_map: &rule_info.var_map,
            call_depth,
            expression_depth,
            callable_locals: None,
            current_module: context.current_module,
            method_chain: None,
            compact_fact_bindings: Some(compact_facts),
            allow_engine_effects,
        }
    }

    /// Evaluate an expression. In an action, it is an error if the engine is
    /// halted afterwards.
    fn eval_runtime_expr(
        &mut self,
        matched: &BindingSet,
        rule_info: &CompiledRuleInfo,
        runtime_expr: &crate::evaluator::RuntimeExpr,
        context: &mut ActionExecutionContext<'_>,
    ) -> Result<Value, ActionError> {
        let value = self.eval_even_if_halting(matched, rule_info, runtime_expr, context)?;
        if self.allow_engine_effects && context.engine.halted_by_condition {
            return Err(EvalError::HaltedByCondition.into());
        }
        Ok(value)
    }

    /// Read a small integer expression without moving the RHS locals into a
    /// callable frame. Only side-effect-free reads are allowed. On a miss the
    /// evaluator must still see every operand in its original order.
    fn integer_expression(
        &self,
        expr: &crate::evaluator::RuntimeExpr,
        matched: &BindingSet,
        names: &VarMap,
        engine: &Engine,
        levels: usize,
    ) -> Option<i64> {
        use crate::evaluator::RuntimeExpr;
        let value: &Value = match expr {
            RuntimeExpr::Literal(value) => value,
            RuntimeExpr::BoundVar { name, .. } => {
                let name = name.strip_prefix("$?").unwrap_or(name);
                // As in ordinary_binding, lexical field indexes shadow locals.
                let local = self
                    .runtime_bindings
                    .get(name)
                    .filter(|_| !self.index_names.contains(name));
                if let Some(local) = local {
                    local
                } else {
                    let symbol = engine
                        .symbol_table
                        .find_symbol(name, engine.config.string_encoding)?;
                    matched.get(names.lookup(symbol)?)?
                }
            }
            RuntimeExpr::Call { name, args, .. } if levels > 0 => {
                let [left, right] = args.as_slice() else {
                    return None;
                };
                // The integer kernels in fold_arithmetic wrap at each step.
                let operation = match name.as_str() {
                    "+" => i64::wrapping_add,
                    "-" => i64::wrapping_sub,
                    "*" => i64::wrapping_mul,
                    _ => return None,
                };
                let left = self.integer_expression(left, matched, names, engine, levels - 1)?;
                let right = self.integer_expression(right, matched, names, engine, levels - 1)?;
                return Some(operation(left, right));
            }
            _ => return None,
        };
        match value {
            Value::Integer(value) => Some(*value),
            _ => None,
        }
    }

    fn eval_even_if_halting(
        &mut self,
        matched: &BindingSet,
        rule_info: &CompiledRuleInfo,
        runtime_expr: &crate::evaluator::RuntimeExpr,
        context: &mut ActionExecutionContext<'_>,
    ) -> Result<Value, ActionError> {
        let merge = !self.runtime_bindings.is_empty()
            && !canonical_frame(matched, &rule_info.var_map, context.engine);
        // At depth zero, two binary operations and their leaves always
        // fit the expression depth limit. Preserve per-call tracing and
        // let the evaluator handle aliases, conditions and nested calls.
        if !cfg!(feature = "tracing")
            && !merge
            && self.allow_engine_effects
            && !self.runtime_bindings.is_empty()
            && context.engine.eval_depth_floor.1 == 0
            && matches!(runtime_expr, crate::evaluator::RuntimeExpr::Call { .. })
        {
            if let Some(value) = self.integer_expression(
                runtime_expr,
                matched,
                &rule_info.var_map,
                context.engine,
                2,
            ) {
                return Ok(Value::Integer(value));
            }
        }
        if merge {
            // Canonicalize activation aliases, but leave mutable RHS names in
            // CallableLocals alone: unbind must not resurrect a stale overlay.
            build_runtime_eval_bindings(
                matched,
                rule_info,
                &RuntimeBindingEnv::new(),
                context,
                &mut self.merged_frame,
            )?;
        }
        // Expressions may bind RHS locals too. Restore the shared map on both
        // success and error so completed nested effects retain their bindings.
        let mut locals = if self.allow_engine_effects {
            crate::evaluator::CallableLocals::new(
                std::mem::take(&mut self.runtime_bindings),
                std::mem::take(&mut self.index_names),
            )
        } else {
            crate::evaluator::CallableLocals::for_condition()
        };
        let result = if merge {
            let (bindings, var_map) = &self.merged_frame;
            Self::eval_runtime_expr_with_bindings(
                runtime_expr,
                bindings,
                var_map,
                context,
                &self.compact_facts,
                self.allow_engine_effects,
                &mut locals,
            )
        } else {
            let mut ctx = Self::make_eval_context(
                matched,
                rule_info,
                context,
                &self.compact_facts,
                self.allow_engine_effects,
            );
            ctx.callable_locals = Some(&mut locals);
            crate::evaluator::eval_action_expression(&mut ctx, runtime_expr)
                .map_err(ActionError::from_action_evaluation)
        };
        (self.runtime_bindings, self.index_names) = locals.into_parts();
        if merge {
            self.merged_frame.0.clear();
        }
        result
    }

    fn eval_expr(
        &mut self,
        matched: &BindingSet,
        rule_info: &CompiledRuleInfo,
        expr: &ActionExpr,
        context: &mut ActionExecutionContext<'_>,
        _collected_facts: &[FactId],
    ) -> Result<Value, ActionError> {
        let runtime_expr = crate::evaluator::from_action_expr(
            expr,
            &mut context.engine.symbol_table,
            &context.engine.config,
        )
        .map_err(ActionError::from)?;
        self.eval_runtime_expr(matched, rule_info, &runtime_expr, context)
    }

    fn eval_runtime_expr_with_bindings(
        runtime_expr: &crate::evaluator::RuntimeExpr,
        bindings: &BindingSet,
        var_map: &VarMap,
        context: &mut ActionExecutionContext<'_>,
        compact_facts: &crate::evaluator::CompactFactBindings,
        allow_engine_effects: bool,
        locals: &mut crate::evaluator::CallableLocals,
    ) -> Result<Value, ActionError> {
        let engine = &mut *context.engine;
        let (call_depth, expression_depth) = engine.eval_depth_floor;
        let mut ctx = crate::evaluator::EvalContext {
            global_module: None,
            engine,
            bindings,
            var_map,
            call_depth,
            expression_depth,
            callable_locals: Some(locals),
            current_module: context.current_module,
            method_chain: None,
            compact_fact_bindings: Some(compact_facts),
            allow_engine_effects,
        };
        crate::evaluator::eval_action_expression(&mut ctx, runtime_expr)
            .map_err(ActionError::from_action_evaluation)
    }
}

/// A compiled condition evaluated when a partial match reaches its predicate node.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum CompiledTestCondition {
    Expr(crate::evaluator::RuntimeExpr),
}

/// Compiled rule metadata stored for action execution.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct CompiledRuleInfo {
    /// The rule name.
    #[allow(dead_code)] // May be used in future for debugging/logging
    pub name: String,
    /// Source-level rule definition captured at load time (when available).
    pub source_definition: Option<String>,
    /// The RHS actions to execute when the rule fires.
    pub actions: Vec<Action>,
    /// Variable name → `VarId` mapping from compilation.
    pub var_map: VarMap,
    /// Maps fact-address variable names to their index in the collected facts list.
    /// e.g., "f" (for ?f <- pattern) → 0 means `collected_facts[0]` is the fact.
    pub fact_address_vars: HashMap<String, usize>,
    /// Rule salience (stored for informational purposes).
    #[allow(dead_code)] // May be used in future for debugging/logging
    pub salience: Salience,
    /// CLIPS rule specificity, retained in its unsigned eleven-bit range.
    pub complexity: u16,
    /// Push the owning module whenever a new activation is created.
    pub auto_focus: bool,
    /// Pre-translated match conditions referenced by predicate-node indexes.
    pub test_conditions: Vec<CompiledTestCondition>,
    /// Pre-translated RHS action call expressions.
    pub runtime_actions: Vec<Option<crate::evaluator::RuntimeExpr>>,
    /// Derived from the fields above on first activation; never serialized.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub activation_layout: OnceLock<ActivationLayout>,
}

/// Per-rule facts about activations that would otherwise be recomputed from
/// names on every firing.
#[derive(Clone, Debug)]
pub(crate) struct ActivationLayout {
    #[cfg(all(
        any(test, ferric_expression_pilot),
        not(feature = "tracing"),
        not(kani)
    ))]
    counted: crate::evaluator::instructions::counted::Plans,
    /// Frame slot and collected-fact index for each pattern fact address.
    fact_address_slots: Vec<(VarId, usize)>,
    /// Whether any RHS expression uses the compact `?fact:slot` form.
    compact_slot_refs: bool,
    /// Indexed like `test_conditions`: whether a match condition can read a
    /// pattern fact address, so only those conditions pay for binding them.
    condition_reads_fact_addresses: Vec<bool>,
}

impl CompiledRuleInfo {
    /// The rule name without its module. It can start with a colon, so the first
    /// separator counts, as in [`crate::parse_qualified_name`].
    pub(crate) fn local_name(&self) -> &str {
        self.name
            .split_once("::")
            .map_or(self.name.as_str(), |(_, local)| local)
    }

    pub(crate) fn activation_layout(
        &self,
        symbol_table: &SymbolTable,
        encoding: ferric_rules_core::StringEncoding,
    ) -> &ActivationLayout {
        self.activation_layout.get_or_init(|| ActivationLayout {
            #[cfg(all(
                any(test, ferric_expression_pilot),
                not(feature = "tracing"),
                not(kani)
            ))]
            counted: crate::evaluator::instructions::counted::Plans::compile(
                &self.actions,
                &self.runtime_actions,
            ),
            fact_address_slots: self
                .fact_address_vars
                .iter()
                .filter_map(|(name, &index)| {
                    let symbol = symbol_table.find_symbol(name, encoding)?;
                    Some((self.var_map.lookup(symbol)?, index))
                })
                .collect(),
            compact_slot_refs: self
                .actions
                .iter()
                .any(|action| call_uses_compact_slot_refs(&action.call)),
            condition_reads_fact_addresses: self
                .test_conditions
                .iter()
                .map(|CompiledTestCondition::Expr(expr)| {
                    runtime_expr_reads_fact_addresses(expr, &self.fact_address_vars)
                })
                .collect(),
        })
    }

    /// Whether the match condition at `index` can read a pattern fact address.
    /// Unknown indexes answer `true`, which keeps the binding path conservative.
    pub(crate) fn condition_reads_fact_addresses(
        &self,
        index: usize,
        symbol_table: &SymbolTable,
        encoding: ferric_rules_core::StringEncoding,
    ) -> bool {
        if self.fact_address_vars.is_empty() {
            return false;
        }
        self.activation_layout(symbol_table, encoding)
            .condition_reads_fact_addresses
            .get(index)
            .copied()
            .unwrap_or(true)
    }
}

fn is_fact_address_name(name: &str, addresses: &HashMap<String, usize>) -> bool {
    let name = name.strip_prefix("$?").unwrap_or(name);
    addresses
        .keys()
        .any(|address| address.strip_prefix("$?").unwrap_or(address) == name)
}

fn runtime_expr_reads_fact_addresses(
    root: &crate::evaluator::RuntimeExpr,
    addresses: &HashMap<String, usize>,
) -> bool {
    !addresses.is_empty() && runtime_expr_reads(root, |name| is_fact_address_name(name, addresses))
}

/// Whether a compiled match condition reads a variable of a wanted name. The scan
/// is conservative: query members and loop variables that shadow such a name
/// still answer `true`.
pub(crate) fn runtime_expr_reads(
    root: &crate::evaluator::RuntimeExpr,
    wanted: impl Fn(&str) -> bool,
) -> bool {
    use crate::evaluator::RuntimeExpr;
    let raw_reads = |entries: &[(ActionExpr, Option<Box<RuntimeExpr>>)]| {
        entries
            .iter()
            .any(|(raw, runtime)| runtime.is_none() && action_expr_reads(raw, &wanted))
    };
    crate::fact_initializer::RuntimeExpressions::new(root).any(|expr| match expr {
        RuntimeExpr::BoundVar { name, .. } => wanted(name),
        RuntimeExpr::EffectCall { call, .. } => {
            call.args.iter().any(|arg| action_expr_reads(arg, &wanted))
        }
        RuntimeExpr::If {
            then_branch,
            else_branch,
            ..
        } => raw_reads(then_branch) || raw_reads(else_branch),
        RuntimeExpr::While { body, .. }
        | RuntimeExpr::LoopForCount { body, .. }
        | RuntimeExpr::Progn { body, .. }
        | RuntimeExpr::QueryAction { body, .. } => raw_reads(body),
        RuntimeExpr::Switch { cases, default, .. } => {
            cases.iter().any(|(_, body)| raw_reads(body))
                || default.as_deref().is_some_and(raw_reads)
        }
        RuntimeExpr::Literal(_)
        | RuntimeExpr::GlobalVar { .. }
        | RuntimeExpr::Call { .. }
        | RuntimeExpr::FailedExpansion(_) => false,
    })
}

fn action_expr_reads(root: &ActionExpr, wanted: &impl Fn(&str) -> bool) -> bool {
    let mut pending = vec![root];
    while let Some(expr) = pending.pop() {
        if let ActionExpr::Variable(name, _) = expr {
            if wanted(name) {
                return true;
            }
        }
        expr.push_children(&mut pending);
    }
    false
}

fn call_uses_compact_slot_refs(call: &FunctionCall) -> bool {
    call.name == crate::evaluator::COMPACT_FACT_SLOT_REF
        || call.args.iter().any(expr_uses_compact_slot_refs)
}

fn expr_uses_compact_slot_refs(expr: &ActionExpr) -> bool {
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        if matches!(expr, ActionExpr::FunctionCall(call) if call.name == crate::evaluator::COMPACT_FACT_SLOT_REF)
        {
            return true;
        }
        expr.push_children(&mut pending);
    }
    false
}

/// Errors that can occur during action execution.
#[derive(Clone, Debug, thiserror::Error)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ActionError {
    #[error("unknown action: {0}")]
    UnknownAction(String),
    #[error("unbound variable: ?{0}")]
    UnboundVariable(String),
    #[error("fact not found: {0:?}")]
    FactNotFound(FactId),
    #[error("invalid assert: expected fact pattern argument")]
    InvalidAssert,
    #[error("invalid retract: expected variable argument")]
    InvalidRetract,
    #[error("encoding error: {0}")]
    Encoding(#[from] EncodingError),
    #[error("expression evaluation error: {0}")]
    EvalError(String),
    #[error("expression evaluation error: {0}")]
    Evaluator(#[from] crate::evaluator::EvalError),
    /// A test CE or field constraint of these rules could not be evaluated.
    #[error("condition of {}: {error}", rule_list(rules))]
    Condition {
        rules: Vec<String>,
        error: Box<ActionError>,
    },
    /// Internal non-error signal used to unwind the current rule RHS.
    #[doc(hidden)]
    #[error("internal rule return control escaped the action sequence")]
    RuleReturn,
    /// Internal non-error signal consumed by the nearest action loop.
    #[doc(hidden)]
    #[error("internal loop break control escaped the action sequence")]
    LoopBreak,
}

fn rule_list(rules: &[String]) -> String {
    let names: Vec<_> = rules.iter().map(|name| format!("`{name}`")).collect();
    let noun = if names.len() == 1 { "rule" } else { "rules" };
    format!("{noun} {}", names.join(", "))
}

impl ActionError {
    fn from_action_evaluation(error: crate::evaluator::EvalError) -> Self {
        match error {
            crate::evaluator::EvalError::BreakControl { .. } => Self::LoopBreak,
            error => Self::Evaluator(error),
        }
    }
}

/// Execute actions for a fired rule.
///
/// This is called with all the data needed pre-extracted to avoid borrow issues.
///
/// Returns `(returned, errors)` where:
/// - `returned` tells whether a `return` of the RHS itself ended the actions.
/// - `errors` is a list of non-fatal action errors that occurred during execution.
#[allow(clippy::too_many_lines)] // Sequential action/test evaluation flow with explicit error branches.
pub(crate) fn execute_actions(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    context: &mut ActionExecutionContext<'_>,
    collected_facts: &[FactId],
) -> (bool, Vec<ActionError>) {
    context.engine.config.begin_action_loop_budget();
    ferric_span!(
        debug_span,
        "execute_actions",
        rule = %rule_info.name,
        action_count = rule_info.actions.len(),
        test_count = rule_info.test_conditions.len()
    );
    let mut errors = Vec::new();
    let mut eval_env = ActionEvalEnv::default();
    // Every evaluation boundary writes what it printed; keep the order if one
    // has not.
    context.engine.flush_expression_output();
    let layout = rule_info.activation_layout(
        &context.engine.symbol_table,
        context.engine.config.string_encoding,
    );
    if layout.compact_slot_refs {
        seed_compact_fact_addresses(
            collected_facts,
            &rule_info.fact_address_vars,
            &context.engine.fact_base,
            context.engine.initial_fact_id,
            context.engine.fact_epoch,
            context.engine.fact_index_starts_at_zero,
            &mut eval_env.compact_facts,
        );
    }

    for (index, action) in rule_info.actions.iter().enumerate() {
        let runtime_call = rule_info
            .runtime_actions
            .get(index)
            .and_then(Option::as_ref);
        #[cfg(all(
            any(test, ferric_expression_pilot),
            not(feature = "tracing"),
            not(kani)
        ))]
        let compiled = layout.counted.at(index).and_then(|region| {
            if !crate::evaluator::instructions::enabled()
                || !canonical_frame(matched, &rule_info.var_map, context.engine)
            {
                return None;
            }
            let mut ctx = ActionEvalEnv::make_eval_context(
                matched,
                rule_info,
                context,
                &eval_env.compact_facts,
                true,
            );
            region.try_execute(&mut ctx, &mut eval_env.runtime_bindings)
        });
        #[cfg(not(all(
            any(test, ferric_expression_pilot),
            not(feature = "tracing"),
            not(kani)
        )))]
        let compiled = None;
        let action_result = match compiled {
            Some(result) => result,
            None => execute_single_action(
                matched,
                rule_info,
                &action.call,
                runtime_call,
                context,
                &mut eval_env,
                collected_facts,
            ),
        };
        let action_result = match action_result {
            Err(ActionError::RuleReturn) if context.engine.halted_by_condition => {
                Err(EvalError::HaltedByCondition.into())
            }
            result => result,
        };
        match action_result {
            Ok(()) => {}
            Err(ActionError::RuleReturn) => {
                ferric_event!(
                    debug,
                    rule = %rule_info.name,
                    action_index = index,
                    "rule_action_return"
                );
                flush_deferred_printout(context);
                break;
            }
            Err(e) => {
                ferric_event!(
                    warn,
                    rule = %rule_info.name,
                    action_index = index,
                    action_name = %action.call.name,
                    error = %e,
                    "rule_action_error"
                );
                errors.push(e);
                flush_deferred_printout(context);
                break;
            }
        }
        flush_deferred_printout(context);
    }

    ferric_event!(
        debug,
        rule = %rule_info.name,
        error_count = errors.len(),
        "execute_actions_complete"
    );
    context.engine.end_evaluation();
    (eval_env.returned, errors)
}

/// Evaluate one rule-local predicate for an incoming partial match.
pub(crate) fn evaluate_test_condition(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    test_condition: &CompiledTestCondition,
    context: &mut ActionExecutionContext<'_>,
) -> Result<bool, ActionError> {
    let mut eval_env = ActionEvalEnv {
        allow_engine_effects: false,
        ..Default::default()
    };

    let CompiledTestCondition::Expr(test_expr) = test_condition;
    let result = eval_env
        .eval_runtime_expr(matched, rule_info, test_expr, context)
        .map(|value| crate::evaluator::is_truthy(&value, &context.engine.symbol_table));
    flush_deferred_printout(context);
    result
}

/// Bind pattern fact addresses (`?f <- (...)`) into the variables of a match or an
/// activation, so expressions read them through the ordinary binding frame.
/// A same-named pattern variable keeps precedence.
#[allow(clippy::too_many_arguments)] // Captures engine identity alongside activation bindings.
pub(crate) fn bind_fact_addresses(
    matched: &mut BindingSet,
    rule_info: &CompiledRuleInfo,
    collected_facts: &[FactId],
    symbol_table: &SymbolTable,
    encoding: ferric_rules_core::StringEncoding,
    fact_base: &FactBase,
    initial_fact_id: Option<FactId>,
    fact_epoch: u64,
    fact_index_starts_at_zero: bool,
) {
    let layout = rule_info.activation_layout(symbol_table, encoding);
    for &(id, index) in &layout.fact_address_slots {
        let Some(fact_id) = collected_facts.get(index) else {
            continue;
        };
        if matched.get(id).is_none() {
            if let Some(address) = crate::fact_address::make_fact_address(
                fact_base,
                initial_fact_id,
                fact_epoch,
                fact_index_starts_at_zero,
                *fact_id,
            ) {
                matched.set(id, ValueRef::new(Value::FactAddress(address)));
            }
        }
    }
}

/// Bind pattern addresses for the compact `?f:slot` references of a rule from
/// an older snapshot; see [`CompactFactBinding::pattern`].
fn seed_compact_fact_addresses(
    collected_facts: &[FactId],
    addresses: &HashMap<String, usize>,
    fact_base: &FactBase,
    initial_fact_id: Option<FactId>,
    fact_epoch: u64,
    fact_index_starts_at_zero: bool,
    compact_facts: &mut crate::evaluator::CompactFactBindings,
) {
    for (name, &index) in addresses {
        if let Some(address) = collected_facts.get(index).and_then(|fact_id| {
            crate::fact_address::make_fact_address(
                fact_base,
                initial_fact_id,
                fact_epoch,
                fact_index_starts_at_zero,
                *fact_id,
            )
        }) {
            compact_facts.insert(
                name.strip_prefix("$?").unwrap_or(name).to_string(),
                CompactFactBinding::pattern(address),
            );
        }
    }
}

fn insert_runtime_binding(env: &mut RuntimeBindingEnv, name: &str, value: Value) {
    // Both spellings share one current value, including after an RHS bind.
    let name = name.strip_prefix("$?").unwrap_or(name);
    if let Some(previous) = env.get_mut(name) {
        *previous = value;
    } else {
        env.insert(name.to_owned(), value);
    }
}

/// Locals already live in `CallableLocals`. If every name is its own
/// canonical symbol, the original frame gives exactly the same lookup as
/// copying its bound entries into a new map. Keep the merge for multifield
/// aliases and for symbols interned under another encoding.
fn canonical_frame(matched: &BindingSet, names: &VarMap, engine: &Engine) -> bool {
    let symbols = &engine.symbol_table;
    (0..names.len()).all(|index| {
        #[allow(clippy::cast_possible_truncation)] // VarMap limits IDs to u16.
        let id = VarId(index as u16);
        // A nested query or loop can add variables. An unbound name
        // would have been omitted by the merge, leaving room for one more.
        if matched.get(id).is_none() {
            return false;
        }
        let symbol = names.name(id);
        symbols.resolve_symbol_str(symbol).is_some_and(|name| {
            !name.starts_with("$?")
                && symbols.find_symbol(name, engine.config.string_encoding) == Some(symbol)
        })
    })
}

/// Build the frame that RHS expressions see while RHS locals exist, reusing
/// `frame`'s storage.
fn build_runtime_eval_bindings(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    env: &RuntimeBindingEnv,
    context: &mut ActionExecutionContext<'_>,
    frame: &mut RuntimeFrame,
) -> Result<(), ActionError> {
    let (bindings, var_map) = frame;
    bindings.clear();
    var_map.clear();

    // Preserve outer VarId order: when both spellings exist, the later
    // `$?name`/`name` alias wins, just as in the former merged map.
    for index in 0..rule_info.var_map.len() {
        #[allow(clippy::cast_possible_truncation)] // VarMap limits IDs to u16.
        let outer_id = VarId(index as u16);
        let Some(value) = matched.get(outer_id) else {
            continue;
        };
        let original = rule_info.var_map.name(outer_id);
        let Some(name) = context.engine.symbol_table.resolve_symbol_str(original) else {
            continue;
        };
        let name = name.strip_prefix("$?").unwrap_or(name);
        // Reuse the interned canonical name when present, while retaining the
        // current encoding's lookup/intern behavior for aliases and mixed tables.
        let symbol = if let Some(symbol) = context
            .engine
            .symbol_table
            .find_symbol(name, context.engine.config.string_encoding)
        {
            symbol
        } else {
            let name = name.to_owned();
            context
                .engine
                .symbol_table
                .intern_symbol(&name, context.engine.config.string_encoding)
                .map_err(ActionError::Encoding)?
        };
        let id = var_map
            .get_or_create(symbol)
            .map_err(|error| ActionError::EvalError(error.to_string()))?;
        bindings.set(id, value.clone());
    }
    // Runtime locals override outer aliases. Clone their values once, directly
    // into the evaluation frame, without an intermediate owned-value map.
    for (name, value) in env {
        let name = name.strip_prefix("$?").unwrap_or(name);
        let symbol = context
            .engine
            .symbol_table
            .intern_symbol(name, context.engine.config.string_encoding)
            .map_err(ActionError::Encoding)?;
        let id = var_map
            .get_or_create(symbol)
            .map_err(|error| ActionError::EvalError(error.to_string()))?;
        bindings.set(id, ValueRef::new(value.clone()));
    }
    Ok(())
}

/// Execute an action. It is always an error if the engine is halted afterwards, so
/// that neither the rule nor the run goes on. A `break` or `return` unwinds first.
fn execute_single_action(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    call: &FunctionCall,
    runtime_call: Option<&crate::evaluator::RuntimeExpr>,
    context: &mut ActionExecutionContext<'_>,
    eval_env: &mut ActionEvalEnv,
    collected_facts: &[FactId],
) -> Result<(), ActionError> {
    // The condition of an `if` or the list of a loop may have halted the engine
    // already. Only the evaluator knows what most actions still do then, but it
    // cannot `return` from a rule.
    let in_evaluator = context.engine.halted_by_condition
        && !matches!(
            call.name.as_str(),
            "break" | "return" | "if" | "progn$" | "foreach"
        );
    let result = match runtime_call {
        Some(action) if in_evaluator => eval_env
            .eval_runtime_expr(matched, rule_info, action, context)
            .map(|_| ()),
        _ => dispatch_action(
            matched,
            rule_info,
            call,
            runtime_call,
            context,
            eval_env,
            collected_facts,
        ),
    };
    if result.is_ok() && context.engine.halted_by_condition {
        return Err(EvalError::HaltedByCondition.into());
    }
    result
}

#[allow(clippy::too_many_lines)] // if-branch execution adds necessary verbosity
fn dispatch_action(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    call: &FunctionCall,
    runtime_call: Option<&crate::evaluator::RuntimeExpr>,
    context: &mut ActionExecutionContext<'_>,
    eval_env: &mut ActionEvalEnv,
    collected_facts: &[FactId],
) -> Result<(), ActionError> {
    match call.name.as_str() {
        "printout" if !call.args.iter().any(is_expansion) => {
            execute_printout(matched, rule_info, call, context, eval_env, collected_facts)
        }
        "println"
            if !context
                .engine
                .replaces_extension(context.current_module, "println") =>
        {
            execute_println(
                matched,
                rule_info,
                &call.args,
                context,
                eval_env,
                collected_facts,
            )
        }
        "break" => {
            if call.args.is_empty() {
                Err(ActionError::LoopBreak)
            } else {
                Err(ActionError::Evaluator(
                    crate::evaluator::EvalError::ArityMismatch {
                        name: "break".to_string(),
                        expected: "0".to_string(),
                        actual: call.args.len(),
                        span: Some(crate::evaluator::SourceSpan {
                            line: call.span.start.line,
                            column: call.span.start.column,
                        }),
                    },
                ))
            }
        }
        "return" => match call.args.as_slice() {
            [] => {
                eval_env.returned = true;
                Err(ActionError::RuleReturn)
            }
            [value_expr] => {
                eval_env.returned = true;
                let _ =
                    eval_env.eval_expr(matched, rule_info, value_expr, context, collected_facts)?;
                Err(ActionError::RuleReturn)
            }
            _ => Err(ActionError::Evaluator(
                crate::evaluator::EvalError::ArityMismatch {
                    name: "return".to_string(),
                    expected: "0 or 1".to_string(),
                    actual: call.args.len(),
                    span: Some(crate::evaluator::SourceSpan {
                        line: call.span.start.line,
                        column: call.span.start.column,
                    }),
                },
            )),
        },
        "bind" if !call.args.iter().any(is_expansion) => {
            if let [ActionExpr::Variable(name, _), value_expr] = call.args.as_slice() {
                // The loader translates the whole call, including nested loop
                // bodies. Evaluate just the value at the usual expression depth.
                // A body whose translation was deferred still has its source.
                let compiled = match runtime_call {
                    Some(crate::evaluator::RuntimeExpr::Call {
                        name: function,
                        args,
                        ..
                    }) if function == "bind" => args.get(1),
                    _ => None,
                };
                let value = if let Some(value) = compiled {
                    eval_env.eval_runtime_expr(matched, rule_info, value, context)?
                } else {
                    eval_env.eval_expr(matched, rule_info, value_expr, context, collected_facts)?
                };
                insert_runtime_binding(&mut eval_env.runtime_bindings, name, value);
                Ok(())
            } else {
                // Global bind (or malformed local bind) stays on evaluator semantics.
                let eval_result = if let Some(runtime_expr) = runtime_call {
                    eval_env.eval_runtime_expr(matched, rule_info, runtime_expr, context)
                } else {
                    let action_expr = ActionExpr::FunctionCall(call.clone());
                    eval_env.eval_expr(matched, rule_info, &action_expr, context, collected_facts)
                };
                eval_result.map(|_| ())
            }
        }
        "progn" => {
            let compiled_args = match runtime_call {
                Some(crate::evaluator::RuntimeExpr::Call { args, .. }) => Some(args),
                _ => None,
            };
            let body: Vec<_> = call
                .args
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    let compiled = compiled_args
                        .and_then(|args| args.get(index))
                        .cloned()
                        .map(Box::new);
                    (source.clone(), compiled)
                })
                .collect();
            execute_loop_body(
                matched,
                rule_info,
                &body,
                context,
                eval_env,
                collected_facts,
            )
        }
        "if" => {
            // `(if <cond> then <action>* [else <action>*])` special form.
            //
            // Two cases for `runtime_call`:
            //
            // 1. Top-level `if` action: the loader wraps the `if` as the sole
            //    arg of a `RuntimeExpr::Call { name: "if", args: [RuntimeExpr::If{...}] }`.
            //    We unwrap one level to get the `RuntimeExpr::If`.
            //
            // 2. Nested `if` in a branch: recursive `execute_single_action` is
            //    called with `runtime_call = Some(RuntimeExpr::If{...})` directly
            //    (since the branch item's `rt_expr` is already the `RuntimeExpr::If`).
            let if_runtime: Option<&crate::evaluator::RuntimeExpr> = match runtime_call {
                Some(crate::evaluator::RuntimeExpr::Call { args, .. }) => {
                    // Top-level path: unwrap the wrapper call.
                    args.first().map(|a| a as &crate::evaluator::RuntimeExpr)
                }
                Some(rt @ crate::evaluator::RuntimeExpr::If { .. }) => {
                    // Nested path: already the RuntimeExpr::If directly.
                    Some(rt)
                }
                _ => None,
            };

            if let Some(crate::evaluator::RuntimeExpr::If {
                condition,
                then_branch,
                else_branch,
                ..
            }) = if_runtime
            {
                let cond_value =
                    eval_env.eval_even_if_halting(matched, rule_info, condition, context)?;
                let branch =
                    if crate::evaluator::is_truthy(&cond_value, &context.engine.symbol_table) {
                        then_branch
                    } else {
                        else_branch
                    };
                // Like the evaluator, CLIPS runs a single action even if the
                // condition has halted the engine.
                if branch.len() == 1 || !context.engine.halted_by_condition {
                    execute_loop_body(
                        matched,
                        rule_info,
                        branch,
                        context,
                        eval_env,
                        collected_facts,
                    )?;
                }
                Ok(())
            } else {
                // Fallback: evaluate as expression (no-op if void).
                if let Some(runtime_expr) = runtime_call {
                    eval_env
                        .eval_runtime_expr(matched, rule_info, runtime_expr, context)
                        .map(|_| ())
                } else {
                    Ok(())
                }
            }
        }
        "while" => {
            // `(while <cond> do <action>*)` loop form.
            let while_runtime: Option<&crate::evaluator::RuntimeExpr> = match runtime_call {
                Some(crate::evaluator::RuntimeExpr::Call { args, .. }) => {
                    args.first().map(|a| a as &crate::evaluator::RuntimeExpr)
                }
                Some(rt @ crate::evaluator::RuntimeExpr::While { .. }) => Some(rt),
                _ => None,
            };

            if let Some(crate::evaluator::RuntimeExpr::While {
                condition,
                body,
                span,
            }) = while_runtime
            {
                loop {
                    // Evaluate condition.
                    let cond_value =
                        eval_env.eval_runtime_expr(matched, rule_info, condition, context)?;
                    if !crate::evaluator::is_truthy(&cond_value, &context.engine.symbol_table) {
                        break;
                    }
                    crate::evaluator::consume_action_loop_iteration(
                        &context.engine.config,
                        "while",
                        span.clone(),
                    )
                    .map_err(ActionError::from)?;
                    // Execute body items.
                    match execute_loop_body(
                        matched,
                        rule_info,
                        body,
                        context,
                        eval_env,
                        collected_facts,
                    ) {
                        Ok(()) => {}
                        Err(ActionError::LoopBreak) => break,
                        // Like the evaluator, CLIPS looks at the condition once
                        // more before it stops.
                        Err(error @ ActionError::Evaluator(EvalError::HaltedByCondition)) => {
                            eval_env
                                .eval_even_if_halting(matched, rule_info, condition, context)?;
                            return Err(error);
                        }
                        Err(error) => return Err(error),
                    }
                }
                Ok(())
            } else if let Some(runtime_expr) = runtime_call {
                eval_env
                    .eval_runtime_expr(matched, rule_info, runtime_expr, context)
                    .map(|_| ())
            } else {
                Ok(())
            }
        }

        "loop-for-count" => {
            // `(loop-for-count (?var start end) do <action>*)` loop form.
            let lfc_runtime: Option<&crate::evaluator::RuntimeExpr> = match runtime_call {
                Some(crate::evaluator::RuntimeExpr::Call { args, .. }) => {
                    args.first().map(|a| a as &crate::evaluator::RuntimeExpr)
                }
                Some(rt @ crate::evaluator::RuntimeExpr::LoopForCount { .. }) => Some(rt),
                _ => None,
            };

            if let Some(crate::evaluator::RuntimeExpr::LoopForCount {
                var_name,
                start,
                end,
                body,
                span,
            }) = lfc_runtime
            {
                let sv = eval_env.eval_even_if_halting(matched, rule_info, start, context)?;
                let ev = eval_env.eval_even_if_halting(matched, rule_info, end, context)?;
                let range = counted_bounds(&sv, &ev)?;
                // Like the evaluator, CLIPS evaluates both even if one has halted the
                // engine.
                if context.engine.halted_by_condition {
                    return Ok(());
                }

                // A loop owns one lexical scope; RHS overrides survive its iterations.
                eval_env.with_local_scope(var_name.as_deref(), |eval_env| {
                    let mut loop_frame: Option<(BindingSet, CompiledRuleInfo, VarId)> = None;
                    for counter in range {
                        crate::evaluator::consume_action_loop_iteration(
                            &context.engine.config,
                            "loop-for-count",
                            span.clone(),
                        )
                        .map_err(ActionError::from)?;
                        // Initialize after the first budget check: empty ranges and
                        // exhausted budgets must not introduce a variable early.
                        let (loop_bindings, loop_rule_info) = if let Some(var) = var_name {
                            if let Some((frame_bindings, _, id)) = &mut loop_frame {
                                frame_bindings.set(*id, ValueRef::new(Value::Integer(counter)));
                            } else {
                                loop_frame = Some(augment_bindings_with_var(
                                    matched,
                                    rule_info,
                                    var,
                                    Value::Integer(counter),
                                    &mut context.engine.symbol_table,
                                    &context.engine.config,
                                )?);
                            }
                            let (frame_bindings, frame_info, _) = loop_frame.as_ref().unwrap();
                            (frame_bindings, frame_info)
                        } else {
                            (matched, rule_info)
                        };

                        match execute_loop_body(
                            loop_bindings,
                            loop_rule_info,
                            body,
                            context,
                            eval_env,
                            collected_facts,
                        ) {
                            Ok(()) => {}
                            Err(ActionError::LoopBreak) => break,
                            Err(error) => return Err(error),
                        }
                    }
                    Ok(())
                })
            } else if let Some(runtime_expr) = runtime_call {
                eval_env
                    .eval_runtime_expr(matched, rule_info, runtime_expr, context)
                    .map(|_| ())
            } else {
                Ok(())
            }
        }

        "switch" => {
            // `(switch <expr> (case <val> then <action>*) ... [(default <action>*)])` form.
            let switch_runtime: Option<&crate::evaluator::RuntimeExpr> = match runtime_call {
                Some(crate::evaluator::RuntimeExpr::Call { args, .. }) => {
                    args.first().map(|a| a as &crate::evaluator::RuntimeExpr)
                }
                Some(rt @ crate::evaluator::RuntimeExpr::Switch { .. }) => Some(rt),
                _ => None,
            };

            if let Some(crate::evaluator::RuntimeExpr::Switch {
                expr,
                cases,
                default,
                ..
            }) = switch_runtime
            {
                // Evaluate the discriminant expression.
                let disc_value =
                    eval_env.eval_even_if_halting(matched, rule_info, expr, context)?;

                // Find first matching case.
                let mut matched_body = None;
                for (test_val_expr, case_body) in cases {
                    let test_value = eval_env.eval_even_if_halting(
                        matched,
                        rule_info,
                        test_val_expr,
                        context,
                    )?;
                    if disc_value.structural_eq(&test_value) {
                        matched_body = Some(case_body);
                        break;
                    }
                }

                // Fall to default if no case matched.
                if matched_body.is_none() {
                    if let Some(default_body) = default {
                        matched_body = Some(default_body);
                    }
                }

                // Execute matched body, unless one of these values has halted the
                // engine.
                if let Some(body) = matched_body.filter(|_| !context.engine.halted_by_condition) {
                    execute_loop_body(
                        matched,
                        rule_info,
                        body,
                        context,
                        eval_env,
                        collected_facts,
                    )?;
                }
                Ok(())
            } else if let Some(runtime_expr) = runtime_call {
                eval_env
                    .eval_runtime_expr(matched, rule_info, runtime_expr, context)
                    .map(|_| ())
            } else {
                Ok(())
            }
        }

        "progn$" | "foreach" => {
            // `(progn$ (?var <expr>) <action>*)` / `(foreach ?var <expr> <action>*)` loop.
            let progn_runtime: Option<&crate::evaluator::RuntimeExpr> = match runtime_call {
                Some(crate::evaluator::RuntimeExpr::Call { args, .. }) => {
                    args.first().map(|a| a as &crate::evaluator::RuntimeExpr)
                }
                Some(rt @ crate::evaluator::RuntimeExpr::Progn { .. }) => Some(rt),
                _ => None,
            };

            if let Some(crate::evaluator::RuntimeExpr::Progn {
                var_name,
                list_expr,
                body,
                span,
                foreach,
            }) = progn_runtime
            {
                // Keep the evaluated list owned locally while iterating borrowed fields.
                let list_value =
                    eval_env.eval_even_if_halting(matched, rule_info, list_expr, context)?;
                let elements = crate::evaluator::loop_fields(
                    &list_value,
                    ferric_rules_parser::field_loop_name(*foreach),
                    span.as_ref(),
                )?;

                let index_var_name = format!("{var_name}-index");
                eval_env.with_field_scope(var_name, &index_var_name, |eval_env| {
                    let mut loop_frame: Option<(BindingSet, CompiledRuleInfo, VarId, VarId)> = None;
                    for (idx, element) in elements.iter().enumerate() {
                        #[allow(clippy::cast_possible_wrap)]
                        // usize→i64: element counts can't exceed i64
                        let one_based = idx as i64 + 1;

                        if let Some((frame_bindings, _, value_id, index_id)) = &mut loop_frame {
                            frame_bindings.set(*value_id, ValueRef::new(element.clone()));
                            frame_bindings.set(*index_id, ValueRef::new(Value::Integer(one_based)));
                        } else {
                            let (token1, info1, value_id) = augment_bindings_with_var(
                                matched,
                                rule_info,
                                var_name,
                                element.clone(),
                                &mut context.engine.symbol_table,
                                &context.engine.config,
                            )?;
                            let (frame_bindings, frame_info, index_id) = augment_bindings_with_var(
                                &token1,
                                &info1,
                                &index_var_name,
                                Value::Integer(one_based),
                                &mut context.engine.symbol_table,
                                &context.engine.config,
                            )?;
                            loop_frame = Some((frame_bindings, frame_info, value_id, index_id));
                        }
                        let (loop_bindings, loop_rule_info, _, _) = loop_frame.as_ref().unwrap();

                        // Like the evaluator, CLIPS still runs the first action if the list
                        // has halted the engine, and stops after it.
                        match execute_loop_body(
                            loop_bindings,
                            loop_rule_info,
                            body,
                            context,
                            eval_env,
                            collected_facts,
                        ) {
                            Ok(()) => {}
                            Err(ActionError::LoopBreak) => break,
                            Err(error) => return Err(error),
                        }
                    }
                    Ok(())
                })
            } else if let Some(runtime_expr) = runtime_call {
                eval_env
                    .eval_runtime_expr(matched, rule_info, runtime_expr, context)
                    .map(|_| ())
            } else {
                Ok(())
            }
        }

        // Fact-query macro forms.
        "do-for-fact"
        | "do-for-all-facts"
        | "delayed-do-for-all-facts"
        | "any-factp"
        | "find-fact"
        | "find-all-facts" => {
            // Unwrap the pre-compiled `RuntimeExpr::QueryAction` from the
            // wrapper call that the loader places around it.
            let query_runtime: Option<&crate::evaluator::RuntimeExpr> = match runtime_call {
                Some(crate::evaluator::RuntimeExpr::Call { args, .. }) => {
                    args.first().map(|a| a as &crate::evaluator::RuntimeExpr)
                }
                Some(rt @ crate::evaluator::RuntimeExpr::QueryAction { .. }) => Some(rt),
                _ => None,
            };

            // Result forms retain their evaluation and early-stop semantics
            // even when the enclosing action discards the returned value.
            if let Some(rt @ crate::evaluator::RuntimeExpr::QueryAction { name, .. }) =
                query_runtime
            {
                if matches!(name.as_str(), "any-factp" | "find-fact" | "find-all-facts") {
                    return eval_env
                        .eval_runtime_expr(matched, rule_info, rt, context)
                        .map(|_| ());
                }
            }

            if let Some(crate::evaluator::RuntimeExpr::QueryAction {
                name,
                bindings,
                query,
                body,
                ..
            }) = query_runtime
            {
                execute_query_action(
                    matched,
                    rule_info,
                    name,
                    bindings,
                    query,
                    body,
                    context,
                    eval_env,
                    collected_facts,
                )
            } else if let Some(runtime_expr) = runtime_call {
                eval_env
                    .eval_runtime_expr(matched, rule_info, runtime_expr, context)
                    .map(|_| ())
            } else {
                Ok(())
            }
        }

        // Every other call is an ordinary expression.
        _ => {
            let eval_result = if let Some(runtime_expr) = runtime_call {
                eval_env.eval_runtime_expr(matched, rule_info, runtime_expr, context)
            } else {
                let action_expr = ActionExpr::FunctionCall(call.clone());
                eval_env.eval_expr(matched, rule_info, &action_expr, context, collected_facts)
            };
            eval_result.map(|_| ())
        }
    }
}

/// Both bounds are evaluated before either value is converted.
pub(crate) fn counted_bounds(
    start: &Value,
    end: &Value,
) -> Result<std::ops::RangeInclusive<i64>, ActionError> {
    let bound = |value: &Value, which: &str| {
        crate::evaluator::integer_argument(value).ok_or_else(|| {
            ActionError::EvalError(format!("loop-for-count: {which} value must be an integer"))
        })
    };
    Ok(bound(start, "start")?..=bound(end, "end")?)
}

/// Clone the metadata used by temporary action binding frames.
///
/// Clones the parts needed for loop body execution.  `runtime_actions` is
/// intentionally left empty because the loop body items are dispatched via
/// `execute_loop_body`, which constructs `runtime_call` from the `RuntimeExpr`
/// body entries directly rather than from a `runtime_actions` index.
fn rule_info_clone_light(rule_info: &CompiledRuleInfo) -> CompiledRuleInfo {
    CompiledRuleInfo {
        name: rule_info.name.clone(),
        // Introspection reads the registered rule in Engine, not this frame.
        source_definition: None,
        actions: Vec::new(),
        var_map: rule_info.var_map.clone(),
        fact_address_vars: rule_info.fact_address_vars.clone(),
        salience: rule_info.salience,
        complexity: rule_info.complexity,
        auto_focus: rule_info.auto_focus,
        test_conditions: Vec::new(),
        runtime_actions: Vec::new(),
        // Loop bodies never start an activation.
        activation_layout: OnceLock::new(),
    }
}

/// Clone a `BindingSet` and `CompiledRuleInfo` and augment them with an additional
/// loop variable binding.
///
/// This allows loop body items to reference the loop variable via the normal
/// `eval_expr(matched, rule_info, ...)` path without modifying the originals.
fn augment_bindings_with_var(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    var_name: &str,
    value: Value,
    symbol_table: &mut SymbolTable,
    config: &crate::config::EngineConfig,
) -> Result<(BindingSet, CompiledRuleInfo, VarId), ActionError> {
    let sym = symbol_table
        .intern_symbol(var_name, config.string_encoding)
        .map_err(ActionError::from)?;

    let mut new_rule_info = rule_info_clone_light(rule_info);
    let var_id = new_rule_info
        .var_map
        .get_or_create(sym)
        .map_err(|_| ActionError::EvalError(format!("loop: too many variables for {var_name}")))?;

    let mut new_bindings = matched.clone();
    new_bindings.set(var_id, ValueRef::new(value));

    Ok((new_bindings, new_rule_info, var_id))
}

/// Execute a slice of loop body items.
///
/// Each body item is a `(ActionExpr, Option<RuntimeExpr>)` pair.  Items with
/// pre-compiled `RuntimeExpr`s use them directly; others are dispatched via
/// the standard action executor path.
///
/// This mirrors the branch-execution logic in the `if` handler but is factored
/// out so the three loop forms can share it.
#[allow(clippy::too_many_arguments)]
fn execute_loop_body(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    body: &[(
        ferric_rules_parser::ActionExpr,
        Option<Box<crate::evaluator::RuntimeExpr>>,
    )],
    context: &mut ActionExecutionContext<'_>,
    eval_env: &mut ActionEvalEnv,
    collected_facts: &[FactId],
) -> Result<(), ActionError> {
    for (action_expr, rt_expr) in body {
        let (branch_call, branch_runtime): (
            Cow<'_, ferric_rules_parser::FunctionCall>,
            Option<&crate::evaluator::RuntimeExpr>,
        ) = match action_expr {
            ActionExpr::FunctionCall(fc) => {
                let rt: Option<&crate::evaluator::RuntimeExpr> = rt_expr.as_deref();
                (Cow::Borrowed(fc), rt)
            }
            ActionExpr::If { span, .. } => {
                let synthetic = ferric_rules_parser::FunctionCall {
                    name: "if".to_string(),
                    args: vec![],
                    span: *span,
                };
                let rt: Option<&crate::evaluator::RuntimeExpr> = rt_expr.as_deref();
                (Cow::Owned(synthetic), rt)
            }
            ActionExpr::While { span, .. } => {
                let synthetic = ferric_rules_parser::FunctionCall {
                    name: "while".to_string(),
                    args: vec![],
                    span: *span,
                };
                let rt: Option<&crate::evaluator::RuntimeExpr> = rt_expr.as_deref();
                (Cow::Owned(synthetic), rt)
            }
            ActionExpr::LoopForCount { span, .. } => {
                let synthetic = ferric_rules_parser::FunctionCall {
                    name: "loop-for-count".to_string(),
                    args: vec![],
                    span: *span,
                };
                let rt: Option<&crate::evaluator::RuntimeExpr> = rt_expr.as_deref();
                (Cow::Owned(synthetic), rt)
            }
            ActionExpr::Progn { span, foreach, .. } => {
                let synthetic = ferric_rules_parser::FunctionCall {
                    name: ferric_rules_parser::field_loop_name(*foreach).to_string(),
                    args: vec![],
                    span: *span,
                };
                let rt: Option<&crate::evaluator::RuntimeExpr> = rt_expr.as_deref();
                (Cow::Owned(synthetic), rt)
            }
            ActionExpr::QueryAction { name, span, .. } => {
                let synthetic = ferric_rules_parser::FunctionCall {
                    name: name.clone(),
                    args: vec![],
                    span: *span,
                };
                let rt: Option<&crate::evaluator::RuntimeExpr> = rt_expr.as_deref();
                (Cow::Owned(synthetic), rt)
            }
            ActionExpr::Switch { span, .. } => {
                let synthetic = ferric_rules_parser::FunctionCall {
                    name: "switch".to_string(),
                    args: vec![],
                    span: *span,
                };
                let rt: Option<&crate::evaluator::RuntimeExpr> = rt_expr.as_deref();
                (Cow::Owned(synthetic), rt)
            }
            _ => {
                // Literal/variable — evaluate as expression; result is discarded.
                if let Some(rt) = rt_expr {
                    eval_env.eval_runtime_expr(matched, rule_info, rt, context)?;
                } else {
                    eval_env.eval_expr(
                        matched,
                        rule_info,
                        action_expr,
                        context,
                        collected_facts,
                    )?;
                }
                flush_deferred_printout(context);
                continue;
            }
        };
        execute_single_action(
            matched,
            rule_info,
            &branch_call,
            branch_runtime,
            context,
            eval_env,
            collected_facts,
        )?;
        // Queued output belongs to this item, not the enclosing action.
        flush_deferred_printout(context);
    }
    Ok(())
}

/// The frame that a query's predicate and body run in: the rule's, with the
/// members bound to the selected facts.
struct QueryFrame<'a> {
    /// Each member with the variable that holds its fact address.
    members: Vec<(&'a str, VarId)>,
    selected: QueryCandidate,
    matched: BindingSet,
    rule_info: CompiledRuleInfo,
}

impl<'a> QueryFrame<'a> {
    fn new(
        members: &'a [crate::evaluator::RuntimeQueryBinding],
        matched: &BindingSet,
        rule_info: &CompiledRuleInfo,
        engine: &mut Engine,
    ) -> Result<Self, ActionError> {
        let mut rule_info = rule_info_clone_light(rule_info);
        let members = members
            .iter()
            .map(|member| {
                let name = member.variable.as_str();
                let symbol = engine
                    .symbol_table
                    .intern_symbol(name, engine.config.string_encoding)
                    .map_err(ActionError::from)?;
                let variable = rule_info.var_map.get_or_create(symbol).map_err(|_| {
                    ActionError::EvalError(format!("query: too many variables for {name}"))
                })?;
                Ok((name, variable))
            })
            .collect::<Result<_, ActionError>>()?;
        Ok(Self {
            members,
            selected: QueryCandidate::new(),
            matched: matched.clone(),
            rule_info,
        })
    }

    /// Bind the members to `candidate`, in the query's local and compact scopes.
    fn select(&mut self, candidate: &QueryCandidate, eval_env: &mut ActionEvalEnv) {
        for (position, address) in candidate.iter().enumerate() {
            // The outer members mostly stay while the inner ones advance.
            if self.selected.get(position) == Some(address) {
                continue;
            }
            let (name, variable) = self.members[position];
            let value = ValueRef::new(Value::FactAddress(address.clone()));
            self.matched.set(variable, value);
            crate::evaluator::set_compact_member(&mut eval_env.compact_facts, name, address);
        }
        self.selected.clone_from(candidate);
    }
}

/// Delayed queries select every matching tuple before their first body.
/// Immediate queries resume their chronological cursor after each body.
#[allow(clippy::too_many_arguments)]
fn execute_query_action(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    name: &str,
    bindings: &[crate::evaluator::RuntimeQueryBinding],
    query: &crate::evaluator::RuntimeExpr,
    body: &[(ActionExpr, Option<Box<crate::evaluator::RuntimeExpr>>)],
    context: &mut ActionExecutionContext<'_>,
    eval_env: &mut ActionEvalEnv,
    collected_facts: &[FactId],
) -> Result<(), ActionError> {
    let retained = context.engine.active_query_targets.len();
    let result = execute_query_action_inner(
        matched,
        rule_info,
        name,
        bindings,
        query,
        body,
        context,
        eval_env,
        collected_facts,
    );
    context.engine.active_query_targets.truncate(retained);
    result
}

#[allow(clippy::too_many_arguments)]
fn execute_query_action_inner(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    name: &str,
    bindings: &[crate::evaluator::RuntimeQueryBinding],
    query: &crate::evaluator::RuntimeExpr,
    body: &[(ActionExpr, Option<Box<crate::evaluator::RuntimeExpr>>)],
    context: &mut ActionExecutionContext<'_>,
    eval_env: &mut ActionEvalEnv,
    collected_facts: &[FactId],
) -> Result<(), ActionError> {
    if !matches!(
        name,
        "do-for-fact" | "do-for-all-facts" | "delayed-do-for-all-facts"
    ) {
        return Err(ActionError::UnknownAction(name.into()));
    }
    crate::evaluator::validate_query_predicate(
        &mut ActionEvalEnv::make_eval_context(
            matched,
            rule_info,
            context,
            &eval_env.compact_facts,
            eval_env.allow_engine_effects,
        ),
        query,
        name,
        None,
        0,
    )
    .map_err(ActionError::from)?;
    let expanded =
        crate::query_targets::expand_operands(name, query, bindings, |operand, span| {
            let value = match eval_env.eval_even_if_halting(matched, rule_info, operand, context) {
                Ok(value) => Ok(value),
                Err(ActionError::Evaluator(error)) => Err(error),
                Err(error) => return Err(error),
            };
            Sequence::new(value, span, context.engine).map_err(ActionError::Evaluator)
        })?;
    let Some(expanded) = expanded else {
        return execute_expanded_query(
            matched,
            rule_info,
            name,
            bindings,
            query,
            body,
            context,
            eval_env,
            collected_facts,
        );
    };
    let result = execute_expanded_query(
        matched,
        rule_info,
        name,
        &expanded.members,
        &expanded.predicate,
        body,
        context,
        eval_env,
        collected_facts,
    );
    expanded.expansion.end_call(context.engine);
    result
}

/// Execute a query whose operands need no expansion any more.
#[allow(clippy::too_many_arguments)]
fn execute_expanded_query(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    name: &str,
    bindings: &[crate::evaluator::RuntimeQueryBinding],
    query: &crate::evaluator::RuntimeExpr,
    body: &[(ActionExpr, Option<Box<crate::evaluator::RuntimeExpr>>)],
    context: &mut ActionExecutionContext<'_>,
    eval_env: &mut ActionEvalEnv,
    collected_facts: &[FactId],
) -> Result<(), ActionError> {
    let delayed = name == "delayed-do-for-all-facts";
    let stop_after_first = name == "do-for-fact";
    let members = crate::query_targets::prepare_query_members(bindings, |expression, span| {
        // Like the evaluator, CLIPS gets as far as the first condition even if a
        // restriction has halted the engine.
        let value = eval_env.eval_even_if_halting(matched, rule_info, expression, context)?;
        let engine = &mut *context.engine;
        let module = engine.query_target_module(expression, context.current_module);
        engine
            .retain_query_targets(&value, module, span)
            .map_err(ActionError::from)
    })?;
    let mut cursor = ActionQueryCursor::new(members, context.engine)?;
    let mut frame = QueryFrame::new(bindings, matched, rule_info, context.engine)?;
    let names = || bindings.iter().map(|member| member.variable.as_str());
    context.engine.retracted_facts.begin_query();
    let result = eval_env.with_local_scope(names(), |eval_env| {
        eval_env.with_compact_scope(names(), |eval_env| {
            let mut selected = Vec::new();
            while let Some(candidate) = cursor.next(context.engine, name)? {
                frame.select(candidate, eval_env);
                let QueryFrame {
                    matched, rule_info, ..
                } = &frame;
                let value = eval_env.eval_runtime_expr(matched, rule_info, query, context)?;
                if !crate::evaluator::is_truthy(&value, &context.engine.symbol_table) {
                    if matches!(query, crate::evaluator::RuntimeExpr::Literal(_)) {
                        cursor.reject_remaining(context.engine, name)?;
                        break;
                    }
                    continue;
                }
                if delayed {
                    selected.push(candidate.clone());
                    continue;
                }
                execute_loop_body(matched, rule_info, body, context, eval_env, collected_facts)?;
                if stop_after_first {
                    break;
                }
            }
            for candidate in &selected {
                crate::evaluator::consume_action_loop_iteration(&context.engine.config, name, None)
                    .map_err(ActionError::from)?;
                frame.select(candidate, eval_env);
                let QueryFrame {
                    matched, rule_info, ..
                } = &frame;
                execute_loop_body(matched, rule_info, body, context, eval_env, collected_facts)?;
            }
            Ok(())
        })
    });
    context.engine.retracted_facts.end_query();
    match result {
        Err(ActionError::LoopBreak) => Ok(()),
        result => result,
    }
}

fn runtime_value_type_name(value: &Value) -> &'static str {
    match value {
        Value::Integer(_) => "INTEGER",
        Value::Float(_) => "FLOAT",
        Value::Symbol(_) => "SYMBOL",
        Value::String(_) => "STRING",
        Value::InstanceName(_) => "INSTANCE-NAME",
        Value::Multifield(_) => "MULTIFIELD",
        Value::ExternalAddress(_) => "EXTERNAL-ADDRESS",
        Value::FactAddress(_) => "FACT-ADDRESS",
        Value::Void => "VOID",
    }
}

/// Execute a `printout` action.
///
/// The first argument names the channel (typically `t`) and may be any
/// expression. Remaining arguments are evaluated and formatted, with the special symbols
/// `crlf`, `tab`, `vtab`, and `ff` producing `\n`, `\t`, `\x0B`, and `\x0C` respectively.
#[allow(clippy::too_many_arguments)] // Context requires all these parameters
fn execute_printout(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    call: &FunctionCall,
    context: &mut ActionExecutionContext<'_>,
    eval_env: &mut ActionEvalEnv,
    collected_facts: &[FactId],
) -> Result<(), ActionError> {
    let args = call.args.as_slice();
    if args.is_empty() {
        return Err(ActionError::EvalError(
            "printout requires at least a channel argument".to_string(),
        ));
    }

    // Almost every channel is a literal name, which needs no evaluation.
    let computed;
    let channel = if let ActionExpr::Literal(LiteralValue {
        value:
            LiteralKind::Symbol(name) | LiteralKind::String(name) | LiteralKind::InstanceName(name),
        ..
    }) = &args[0]
    {
        crate::evaluator::output_channel(name)
    } else {
        let value = eval_env.eval_expr(matched, rule_info, &args[0], context, collected_facts)?;
        computed = crate::evaluator::output_channel_name(
            &value,
            &context.engine.symbol_table,
            "printout",
            Some(&crate::evaluator::SourceSpan {
                line: call.span.start.line,
                column: call.span.start.column,
            }),
        )
        .map_err(ActionError::Evaluator)?;
        &computed
    };

    // CLIPS suppresses both output and operand evaluation for the nil router.
    if channel == "nil" {
        return Ok(());
    }

    // Write each argument before evaluating the next, so nested output and
    // errors retain the output order and any successfully written prefix.
    let mut output = String::new();
    for arg in &args[1..] {
        let value = eval_env.eval_expr(matched, rule_info, arg, context, collected_facts)?;
        crate::value_print::append_printout_value(
            &value,
            &context.engine.symbol_table,
            &mut output,
        );
        write_output(context, channel, &output);
        output.clear();
    }
    Ok(())
}

/// Execute a `println` action.
///
/// Behaves like `(printout t <args> crlf)`: arguments are evaluated and
/// formatted using the same rules as `printout`, output is written to `t`,
/// and a trailing newline is appended.
#[allow(clippy::too_many_arguments)] // Context requires all these parameters
fn execute_println(
    matched: &BindingSet,
    rule_info: &CompiledRuleInfo,
    args: &[ActionExpr],
    context: &mut ActionExecutionContext<'_>,
    eval_env: &mut ActionEvalEnv,
    collected_facts: &[FactId],
) -> Result<(), ActionError> {
    let mut output = String::new();
    for arg in args {
        let value = match arg {
            ActionExpr::FunctionCall(expansion) if expansion.name == "expand$" => {
                let span = Some(crate::evaluator::SourceSpan {
                    line: expansion.span.start.line,
                    column: expansion.span.start.column,
                });
                let [operand] = expansion.args.as_slice() else {
                    return Err(ActionError::Evaluator(EvalError::ArityMismatch {
                        name: "expand$".into(),
                        expected: "1".into(),
                        actual: expansion.args.len(),
                        span,
                    }));
                };
                let value =
                    eval_env.eval_expr(matched, rule_info, operand, context, collected_facts)?;
                let Value::Multifield(fields) = value else {
                    return Err(ActionError::Evaluator(EvalError::TypeError {
                        function: "expand$".into(),
                        expected: "MULTIFIELD".into(),
                        actual: runtime_value_type_name(&value).into(),
                        span,
                    }));
                };
                // Each expanded field is its own println argument.
                for field in fields.iter() {
                    crate::value_print::append_printout_value(
                        field,
                        &context.engine.symbol_table,
                        &mut output,
                    );
                    write_output(context, "t", &output);
                    output.clear();
                }
                continue;
            }
            _ => eval_env.eval_expr(matched, rule_info, arg, context, collected_facts)?,
        };
        crate::value_print::append_printout_value(
            &value,
            &context.engine.symbol_table,
            &mut output,
        );
        write_output(context, "t", &output);
        output.clear();
    }
    write_output(context, "t", "\n");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn temporary_bindings_preserve_alias_precedence_and_values(
            first in any::<i64>(),
            second in any::<i64>(),
            local in prop::option::of(any::<i64>()),
            reverse in any::<bool>(),
            mixed_encoding in any::<bool>(),
            fields in prop::collection::vec(any::<i64>(), 0..32),
        ) {
            let mut engine = Engine::new(crate::EngineConfig::utf8());
            engine.load_str("(defrule frame =>)").unwrap();
            let mut info = rule_info_clone_light(engine.rule_info.iter().flatten().next().unwrap());
            let mut matched = BindingSet::new();
            let encoding = if mixed_encoding {
                ferric_rules_core::StringEncoding::Ascii
            } else {
                ferric_rules_core::StringEncoding::Utf8
            };
            let names = if reverse { ["$?x", "x"] } else { ["x", "$?x"] };
            for (name, value) in names.into_iter().zip([first, second]) {
                let symbol = engine.symbol_table.intern_symbol(name, encoding).unwrap();
                let id = info.var_map.get_or_create(symbol).unwrap();
                matched.set(id, ValueRef::new(Value::Integer(value)));
            }
            let mut multifield = ferric_rules_core::Multifield::new();
            multifield.extend(fields.into_iter().map(Value::Integer));
            let expected_tail = Value::Multifield(Box::new(multifield));
            let symbol = engine.symbol_table.intern_symbol("$?tail", encoding).unwrap();
            let id = info.var_map.get_or_create(symbol).unwrap();
            matched.set(id, ValueRef::new(expected_tail.clone()));
            let symbol = engine.symbol_table.intern_symbol("unbound", encoding).unwrap();
            info.var_map.get_or_create(symbol).unwrap();

            let mut locals = RuntimeBindingEnv::from([("local".to_owned(), Value::Integer(0))]);
            if let Some(value) = local {
                locals.insert("$?x".to_owned(), Value::Integer(value));
            }
            let module = engine.module_registry.current_module();
            let mut frame = RuntimeFrame::default();
            build_runtime_eval_bindings(
                &matched, &info, &locals,
                &mut ActionExecutionContext { engine: &mut engine, current_module: module },
                &mut frame,
            ).unwrap();
            let (bindings, names) = frame;
            prop_assert_eq!(names.len(), 3);
            for (name, expected) in [
                ("x", Value::Integer(local.unwrap_or(second))),
                ("tail", expected_tail),
                ("local", Value::Integer(0)),
            ] {
                let symbol = engine.symbol_table.find_symbol(name, engine.config.string_encoding).unwrap();
                let id = names.lookup(symbol).unwrap();
                prop_assert!(bindings.get(id).unwrap().structural_eq(&expected));
            }
        }
    }

    #[test]
    fn action_error_display() {
        let err = ActionError::UnknownAction("foo".to_string());
        assert!(format!("{err}").contains("foo"));
    }

    #[test]
    fn action_error_unbound_variable() {
        let err = ActionError::UnboundVariable("x".to_string());
        assert!(format!("{err}").contains('x'));
    }

    #[test]
    fn local_scope_restores_bindings_after_error_and_rule_return() {
        for error in [
            ActionError::EvalError("stopped".into()),
            ActionError::RuleReturn,
        ] {
            let mut env = ActionEvalEnv::default();
            insert_runtime_binding(&mut env.runtime_bindings, "f", Value::Integer(42));
            insert_runtime_binding(&mut env.runtime_bindings, "outside", Value::Integer(5));

            let result: Result<(), ActionError> =
                env.with_local_scope(["$?f", "f", "temporary"], |inner| {
                    assert!(!inner.runtime_bindings.contains_key("f"));
                    assert!(!inner.runtime_bindings.contains_key("temporary"));
                    insert_runtime_binding(&mut inner.runtime_bindings, "f", Value::Integer(7));
                    insert_runtime_binding(
                        &mut inner.runtime_bindings,
                        "temporary",
                        Value::Integer(8),
                    );
                    insert_runtime_binding(
                        &mut inner.runtime_bindings,
                        "outside",
                        Value::Integer(6),
                    );
                    Err(error.clone())
                });

            assert_eq!(result.unwrap_err().to_string(), error.to_string());
            assert!(matches!(
                env.runtime_bindings.get("f"),
                Some(Value::Integer(42))
            ));
            assert!(!env.runtime_bindings.contains_key("temporary"));
            assert!(matches!(
                env.runtime_bindings.get("outside"),
                Some(Value::Integer(6))
            ));
        }
    }

    fn test_address(low: u64) -> ferric_rules_core::FactAddress {
        let fact = FactId::from(slotmap::KeyData::from_ffi(0x0000_0001_0000_0000 | low));
        ferric_rules_core::FactAddress::new(fact, 1, ferric_rules_core::Timestamp::ZERO, 1)
    }

    fn compact_address(env: &ActionEvalEnv, name: &str) -> Option<ferric_rules_core::FactAddress> {
        env.compact_facts
            .get(name)
            .map(|member| member.address().clone())
    }

    #[test]
    fn field_scope_masks_the_field_and_only_shadows_reads_of_the_index() {
        for error in [
            ActionError::LoopBreak,
            ActionError::EvalError("stopped".into()),
            ActionError::RuleReturn,
        ] {
            let mut env = ActionEvalEnv::default();
            insert_runtime_binding(&mut env.runtime_bindings, "f", Value::Integer(42));
            insert_runtime_binding(&mut env.runtime_bindings, "f-index", Value::Integer(5));
            let result: Result<(), ActionError> = env.with_field_scope("f", "f-index", |env| {
                assert!(!env.runtime_bindings.contains_key("f"));
                let nested: Result<(), ActionError> =
                    env.with_field_scope("f", "f-index", |_| Err(error.clone()));
                assert!(nested.is_err());
                assert!(env.index_names.contains("f-index"));
                insert_runtime_binding(&mut env.runtime_bindings, "f-index", Value::Integer(6));
                Err(error.clone())
            });
            assert_eq!(result.unwrap_err().to_string(), error.to_string());
            assert!(env.index_names.is_empty());
            assert!(matches!(env.runtime_bindings["f"], Value::Integer(42)));
            assert!(matches!(env.runtime_bindings["f-index"], Value::Integer(6)));
        }
    }

    #[test]
    fn compact_query_scope_restores_after_nested_error_and_rule_return() {
        let [outer, inner, nested] = [1, 2, 3].map(test_address);
        for error in [
            ActionError::EvalError("stopped".into()),
            ActionError::RuleReturn,
        ] {
            let mut env = ActionEvalEnv::default();
            env.compact_facts
                .insert("f".into(), CompactFactBinding::query_member(outer.clone()));
            insert_runtime_binding(&mut env.runtime_bindings, "f", Value::Integer(42));
            let result: Result<(), ActionError> =
                env.with_compact_scope(["f", "temporary"], |env| {
                    assert!(env.compact_facts.is_empty());
                    for name in ["f", "temporary"] {
                        crate::evaluator::set_compact_member(&mut env.compact_facts, name, &inner);
                    }
                    env.with_local_scope(["f"], |env| {
                        insert_runtime_binding(&mut env.runtime_bindings, "f", Value::Integer(7));
                        assert_eq!(compact_address(env, "f").as_ref(), Some(&inner));
                        Ok(())
                    })?;
                    assert!(matches!(
                        env.runtime_bindings.get("f"),
                        Some(Value::Integer(42))
                    ));
                    let nested_result: Result<(), ActionError> =
                        env.with_compact_scope(["f"], |env| {
                            let members = &mut env.compact_facts;
                            crate::evaluator::set_compact_member(members, "f", &nested);
                            assert_eq!(compact_address(env, "f").as_ref(), Some(&nested));
                            Err(error.clone())
                        });
                    assert_eq!(compact_address(env, "f").as_ref(), Some(&inner));
                    nested_result
                });
            assert_eq!(result.unwrap_err().to_string(), error.to_string());
            assert_eq!(compact_address(&env, "f").as_ref(), Some(&outer));
            assert!(!env.compact_facts.contains_key("temporary"));
        }
    }

    #[test]
    fn compact_query_scope_does_not_leak_into_the_next_query() {
        let mut env = ActionEvalEnv::default();
        for name in ["f", "g"] {
            env.with_compact_scope([name], |env| {
                let members = &mut env.compact_facts;
                crate::evaluator::set_compact_member(members, name, &test_address(1));
                assert_eq!(env.compact_facts.len(), 1);
                Ok(())
            })
            .unwrap();
            assert!(env.compact_facts.is_empty());
        }
    }

    #[test]
    fn runtime_eval_bindings_share_values_and_let_locals_win() {
        let mut engine = Engine::new(crate::EngineConfig::utf8());
        let mut rule_info = CompiledRuleInfo {
            name: "binding-test".into(),
            source_definition: None,
            actions: Vec::new(),
            var_map: VarMap::new(),
            fact_address_vars: HashMap::new(),
            salience: Salience::new(0),
            complexity: 0,
            auto_focus: false,
            test_conditions: Vec::new(),
            runtime_actions: Vec::new(),
            activation_layout: OnceLock::new(),
        };
        let mut multifield = ferric_rules_core::Multifield::new();
        multifield.push(Value::Integer(7));
        multifield.push(Value::Integer(8));
        let shared = Value::Multifield(Box::new(multifield));
        let shared = Arc::new(ferric_rules_core::binding::SharedValue::new(shared));
        let mut matched = BindingSet::new();
        for (name, value) in [
            ("ordinary", ValueRef::Shared(Arc::clone(&shared))),
            ("local", ValueRef::new(Value::Integer(20))),
        ] {
            let symbol = engine
                .symbol_table
                .intern_symbol(name, engine.config.string_encoding)
                .unwrap();
            let id = rule_info.var_map.get_or_create(symbol).unwrap();
            matched.set(id, value);
        }
        let runtime_bindings = HashMap::from([("local".into(), Value::Integer(30))]);
        let current_module = engine.module_registry.current_module();
        let mut frame = RuntimeFrame::default();
        build_runtime_eval_bindings(
            &matched,
            &rule_info,
            &runtime_bindings,
            &mut ActionExecutionContext {
                engine: &mut engine,
                current_module,
            },
            &mut frame,
        )
        .unwrap();
        let (bindings, var_map) = frame;

        let lookup = |engine: &mut Engine, name: &str| {
            let symbol = engine
                .symbol_table
                .intern_symbol(name, engine.config.string_encoding)
                .unwrap();
            var_map.lookup(symbol).unwrap()
        };
        let local = lookup(&mut engine, "local");
        assert!(bindings
            .get(local)
            .unwrap()
            .structural_eq(&Value::Integer(30)));
        let ordinary = lookup(&mut engine, "ordinary");
        let ValueRef::Shared(merged) = bindings.get(ordinary).unwrap() else {
            panic!("ordinary multifield must retain shared storage");
        };
        assert!(Arc::ptr_eq(&shared, merged));
        // The activation frame itself is unchanged.
        assert_eq!(matched.bound_count(), 2);
    }

    #[test]
    fn only_conditions_that_can_read_fact_addresses_bind_them() {
        let mut engine = Engine::new(crate::EngineConfig::utf8());
        engine
            .load_str(
                "(deftemplate p (slot x))
                 (deftemplate count (slot n))
                 (defrule plain ?c <- (count (n ?n)) (a ?a) (b ?b) (test (< ?a ?b 9)) =>)
                 (defrule query ?f <- (p (x ?)) (test (any-factp ((?x p)) (eq ?x ?f))) =>)
                 (defrule pair ?f <- (p (x ?)) ?g <- (count (n ?)) (test (eq ?f ?g)) =>)
                 (defrule branch ?f <- (p (x ?))
                   (test (if (eq 1 1) then (progn$ (?v (create$ 1)) (eq ?v ?f)) else FALSE))
                   =>)",
            )
            .unwrap();
        let expectations = [
            ("plain", false),
            ("query", true),
            ("pair", true),
            ("branch", true),
        ];
        for (name, expected) in expectations {
            let info = engine
                .rule_info
                .iter()
                .flatten()
                .find(|info| info.name == name)
                .unwrap();
            assert!(!info.fact_address_vars.is_empty(), "{name}");
            assert!(!info.test_conditions.is_empty(), "{name}");
            for index in 0..info.test_conditions.len() {
                assert_eq!(
                    info.condition_reads_fact_addresses(
                        index,
                        &engine.symbol_table,
                        engine.config.string_encoding,
                    ),
                    expected,
                    "{name} condition {index}"
                );
            }
        }
    }

    #[test]
    fn untranslated_branches_and_effect_calls_are_scanned_for_fact_addresses() {
        use crate::evaluator::RuntimeExpr;
        use ferric_rules_parser::{FileId, Position, Span};
        let span = Span::new(Position::new(), Position::new(), FileId(0));
        let addresses = HashMap::from([("f".to_owned(), 0)]);
        let raw_if = |name: &str| RuntimeExpr::If {
            condition: Box::new(RuntimeExpr::Literal(Value::Integer(1))),
            then_branch: vec![(ActionExpr::Variable(name.to_owned(), span), None)],
            else_branch: Vec::new(),
            span: None,
        };
        assert!(runtime_expr_reads_fact_addresses(&raw_if("f"), &addresses));
        assert!(!runtime_expr_reads_fact_addresses(&raw_if("g"), &addresses));
        let effect = |name: &str| RuntimeExpr::EffectCall {
            call: Box::new(FunctionCall {
                name: "retract".to_owned(),
                args: vec![ActionExpr::Variable(name.to_owned(), span)],
                span,
            }),
            operands: crate::effects::EffectOperands::default(),
        };
        assert!(runtime_expr_reads_fact_addresses(&effect("f"), &addresses));
        assert!(!runtime_expr_reads_fact_addresses(&effect("g"), &addresses));
        // Only a rule from an older snapshot has a slot reference to a pattern
        // address in a condition.
        let slot = |name: &str| RuntimeExpr::Call {
            name: crate::evaluator::COMPACT_FACT_SLOT_REF.to_owned(),
            args: vec![RuntimeExpr::BoundVar {
                name: name.to_owned(),
                span: None,
            }],
            span: None,
        };
        assert!(runtime_expr_reads_fact_addresses(&slot("f"), &addresses));
        assert!(!runtime_expr_reads_fact_addresses(&slot("g"), &addresses));
        assert!(!runtime_expr_reads_fact_addresses(
            &raw_if("f"),
            &HashMap::new()
        ));
    }

    #[test]
    fn fact_addresses_bind_into_the_activation_token() {
        let mut engine = Engine::new(crate::EngineConfig::utf8());
        engine
            .load_str("(defrule r ?f <- (a ?x) ?g <- (b ?x) => (printout t (fact-index ?f) crlf))")
            .unwrap();
        let info = rule_info_clone_light(engine.rule_info.iter().flatten().next().unwrap());
        let mut matched = BindingSet::new();
        let lookup = |engine: &Engine, name: &str| {
            let symbol = engine
                .symbol_table
                .find_symbol(name, engine.config.string_encoding)
                .unwrap();
            info.var_map.lookup(symbol).unwrap()
        };
        let (f, g) = (lookup(&engine, "f"), lookup(&engine, "g"));
        // A pattern binding of the same name keeps precedence.
        matched.set(g, ValueRef::new(Value::Integer(-1)));
        let relation = crate::test_helpers::main_relation(&mut engine, "a");
        let fact_id = engine
            .fact_base
            .assert_ordered(relation, smallvec::smallvec![Value::Integer(1)]);
        bind_fact_addresses(
            &mut matched,
            &info,
            &[fact_id, fact_id],
            &engine.symbol_table,
            engine.config.string_encoding,
            &engine.fact_base,
            engine.initial_fact_id,
            engine.fact_epoch,
            engine.fact_index_starts_at_zero,
        );
        let address = crate::fact_address::make_fact_address(
            &engine.fact_base,
            engine.initial_fact_id,
            engine.fact_epoch,
            engine.fact_index_starts_at_zero,
            fact_id,
        )
        .unwrap();
        assert!(matched
            .get(f)
            .unwrap()
            .structural_eq(&Value::FactAddress(address)));
        assert!(matched.get(g).unwrap().structural_eq(&Value::Integer(-1)));

        // Missing collected facts leave the variable unbound.
        let mut empty = BindingSet::new();
        bind_fact_addresses(
            &mut empty,
            &info,
            &[],
            &engine.symbol_table,
            engine.config.string_encoding,
            &engine.fact_base,
            engine.initial_fact_id,
            engine.fact_epoch,
            engine.fact_index_starts_at_zero,
        );
        assert_eq!(empty.bound_count(), 0);
    }
}

#[cfg(test)]
mod action_query_validation_tests {
    use super::*;
    use crate::evaluator::RuntimeExpr;
    use ferric_rules_parser::{FileId, Position, Span};

    fn query(name: &str, bindings: Vec<(String, String)>, predicate: RuntimeExpr) -> RuntimeExpr {
        let span = Span::new(Position::new(), Position::new(), FileId(0));
        RuntimeExpr::QueryAction {
            name: name.into(),
            bindings: bindings
                .into_iter()
                .map(
                    |(variable, template)| crate::evaluator::RuntimeQueryBinding {
                        variable,
                        restrictions: vec![RuntimeExpr::Call {
                            name: "sym-cat".into(),
                            args: vec![RuntimeExpr::Literal(Value::String(
                                ferric_rules_core::FerricString::new(
                                    &template,
                                    ferric_rules_core::StringEncoding::Utf8,
                                )
                                .unwrap(),
                            ))],
                            span: None,
                        }],
                        span: None,
                    },
                )
                .collect(),
            query: Box::new(predicate),
            body: vec![(
                ActionExpr::FunctionCall(FunctionCall {
                    name: "assert".into(),
                    args: vec![ActionExpr::FunctionCall(FunctionCall {
                        name: "leaked".into(),
                        args: Vec::new(),
                        span,
                    })],
                    span,
                }),
                None,
            )],
            span: None,
        }
    }

    fn run_empty_query(runtime: &RuntimeExpr) -> Result<(), ActionError> {
        let mut engine = Engine::new(crate::EngineConfig::utf8());
        engine
            .load_str("(deftemplate item (slot value)) (defglobal ?*hits* = 0)")
            .unwrap();
        engine.config.max_action_loop_iterations = 0;
        let initial_count = engine.fact_base.len();
        let matched = BindingSet::new();
        let info = CompiledRuleInfo {
            name: "saved-query".into(),
            source_definition: None,
            actions: Vec::new(),
            var_map: VarMap::new(),
            fact_address_vars: HashMap::new(),
            salience: Salience::new(0),
            complexity: 0,
            auto_focus: false,
            test_conditions: Vec::new(),
            runtime_actions: Vec::new(),
            activation_layout: OnceLock::new(),
        };
        let mut env = ActionEvalEnv::default();
        insert_runtime_binding(&mut env.runtime_bindings, "outside", Value::Integer(7));
        let mut context = ActionExecutionContext {
            current_module: engine.module_registry.current_module(),
            engine: &mut engine,
        };
        let action = FunctionCall {
            name: "do-for-all-facts".into(),
            args: Vec::new(),
            span: Span::new(Position::new(), Position::new(), FileId(0)),
        };
        context.engine.config.begin_action_loop_budget();
        let result = execute_single_action(
            &matched,
            &info,
            &action,
            Some(runtime),
            &mut context,
            &mut env,
            &[],
        );
        context.engine.end_evaluation();
        assert_eq!(context.engine.fact_base.len(), initial_count);
        assert!(matches!(
            context.engine.globals.get(context.current_module, "hits"),
            Some(Value::Integer(0))
        ));
        assert!(context.engine.get_output("t").is_none());
        assert!(env.compact_facts.is_empty());
        assert_eq!(env.runtime_bindings.len(), 1);
        assert!(matches!(env.runtime_bindings["outside"], Value::Integer(7)));
        result
    }

    #[test]
    fn restored_empty_action_queries_reject_malformed_headers_before_effects() {
        let mut bindings = vec![
            Vec::new(),
            vec![("f".into(), "item".into()), ("f".into(), "item".into())],
            vec![("f".into(), "item".into()), ("g".into(), "missing".into())],
        ];
        for member in ["", "?f", "$?f", "f:slot", "bad member"] {
            bindings.push(vec![(member.into(), "item".into())]);
        }
        for members in bindings {
            let expr = query(
                "do-for-all-facts",
                members,
                RuntimeExpr::Literal(Value::Integer(1)),
            );
            assert!(run_empty_query(&expr).is_err(), "{expr:?}");
        }
        let unknown = query(
            "forged-query",
            vec![("f".into(), "item".into())],
            RuntimeExpr::Literal(Value::Integer(1)),
        );
        assert!(matches!(
            run_empty_query(&unknown),
            Err(ActionError::UnknownAction(_))
        ));
    }

    #[test]
    fn restored_empty_action_queries_reject_invalid_predicates_before_effects() {
        let predicates = [
            RuntimeExpr::Call {
                name: "bind".into(),
                args: vec![
                    RuntimeExpr::BoundVar {
                        name: "temporary".into(),
                        span: None,
                    },
                    RuntimeExpr::Literal(Value::Integer(1)),
                ],
                span: None,
            },
            RuntimeExpr::Call {
                name: "and".into(),
                args: vec![
                    RuntimeExpr::Call {
                        name: "bind".into(),
                        args: vec![
                            RuntimeExpr::GlobalVar {
                                name: "hits".into(),
                                span: None,
                            },
                            RuntimeExpr::Literal(Value::Integer(1)),
                        ],
                        span: None,
                    },
                    RuntimeExpr::Call {
                        name: "absent-predicate".into(),
                        args: Vec::new(),
                        span: None,
                    },
                ],
                span: None,
            },
        ];
        for predicate in predicates {
            let expr = query(
                "delayed-do-for-all-facts",
                vec![("f".into(), "item".into())],
                predicate,
            );
            let error = run_empty_query(&expr).unwrap_err();
            assert!(
                error.to_string().contains("FACTQPSR2")
                    || error.to_string().contains("absent-predicate")
            );
        }
    }

    #[test]
    fn valid_empty_action_queries_need_no_iteration_budget_or_body_effects() {
        for name in [
            "do-for-fact",
            "do-for-all-facts",
            "delayed-do-for-all-facts",
        ] {
            let expr = query(
                name,
                vec![("f".into(), "item".into())],
                RuntimeExpr::Literal(Value::Integer(1)),
            );
            run_empty_query(&expr).unwrap();
        }
    }
}
