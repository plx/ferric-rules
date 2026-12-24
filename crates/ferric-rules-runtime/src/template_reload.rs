//! Template redefinition checks against live facts and construct references.
//!
//! These checks run only during loading. References are read from existing
//! state instead of maintaining another serialized reference-count registry.

use ferric_rules_core::{AlphaEntryType, RuleId, TemplateId};
use ferric_rules_parser::{ActionExpr, FunctionCall};

use crate::actions::{CompiledRuleInfo, CompiledTestCondition};
use crate::engine::{rule_index_get, Engine};
use crate::evaluator::RuntimeExpr;
use crate::fact_initializer::{PreparedFact, RuntimeExpressions};
use crate::modules::ModuleId;
use crate::query_targets::QueryTarget;

impl Engine {
    pub(crate) fn template_is_in_use(&self, id: TemplateId) -> bool {
        let local_name = Self::template_ref_parts(&self.template_defs[id].name).1;
        let rule_uses = |info: &CompiledRuleInfo, module: ModuleId| {
            info.actions
                .iter()
                .any(|action| self.call_uses_template(&action.call, module, id))
                || self
                    .salience_expression_naming(info, local_name, module)
                    .is_some_and(|salience| self.expr_uses_template(&salience, module, id))
        };
        if self.active_templates.contains(&id)
            || self
                .active_query_targets
                .contains(&QueryTarget::Template(id))
            || self.fact_base.facts_by_template(id).next().is_some()
            || self
                .rete
                .alpha
                .contains_entry(&AlphaEntryType::Template(id))
            || self.registered_deffacts.iter().any(|definition| {
                definition.facts.iter().any(|fact| {
                    matches!(fact, PreparedFact::Template { template_id, .. } if *template_id == id)
                        || fact.all_expressions().any(|expression| {
                            self.runtime_expression_uses_template(expression, definition.module, id)
                        })
                })
            })
            || self.template_defs.values().any(|template| {
                template.dynamic_defaults.iter().flatten().any(|default| {
                    self.runtime_expressions_use_template(&default.expressions, default.module, id)
                })
            })
            || self
                .initializers_and_active_expressions()
                .any(|(module, expression)| {
                    self.runtime_expressions_use_template(
                        std::slice::from_ref(expression),
                        module,
                        id,
                    )
                })
            // A rule that removed itself keeps running its actions.
            || self
                .active_rules
                .iter()
                .any(|(module, info)| rule_uses(info, *module))
        {
            return true;
        }
        self.rule_info.iter().enumerate().any(|(index, info)| {
            let Some(info) = info else { return false };
            let rule = RuleId(u32::try_from(index).expect("rule index fits its ID"));
            let module = *rule_index_get(&self.rule_modules, rule)
                .expect("compiled rule has an owning module");
            rule_uses(info, module)
                || info.test_conditions.iter().any(|condition| {
                    let CompiledTestCondition::Expr(expression) = condition;
                    RuntimeExpressions::new(expression).any(|expression| {
                        self.runtime_expression_uses_template(expression, module, id)
                    })
                })
        }) || self.functions.functions.iter().any(|(&module, functions)| {
            functions.values().any(|function| {
                function
                    .body
                    .iter()
                    .any(|expr| self.expr_uses_template(expr, module, id))
            })
        }) || self.generics.iter().any(|(module, generic)| {
            generic.methods.iter().any(|method| {
                method
                    .body
                    .iter()
                    .chain(method.parameter_queries.iter().flatten())
                    .chain(method.wildcard_query.as_ref())
                    .any(|expr| self.expr_uses_template(expr, module, id))
            })
        })
    }

    pub(crate) fn template_name_is(&self, name: &str, module: ModuleId, id: TemplateId) -> bool {
        self.resolve_template_id(name, module).ok() == Some(id)
    }

    /// Whether compiled expressions, including nested ones, assert or query `id`.
    pub(crate) fn runtime_expressions_use_template(
        &self,
        expressions: &[RuntimeExpr],
        module: ModuleId,
        id: TemplateId,
    ) -> bool {
        expressions.iter().any(|expression| {
            RuntimeExpressions::new(expression)
                .any(|expression| self.runtime_expression_uses_template(expression, module, id))
        })
    }

    fn runtime_expression_uses_template(
        &self,
        expression: &RuntimeExpr,
        module: ModuleId,
        id: TemplateId,
    ) -> bool {
        match expression {
            RuntimeExpr::QueryAction { bindings, .. } => bindings.iter()
                .flat_map(|binding| &binding.restrictions)
                .any(|restriction| matches!(restriction,
                    RuntimeExpr::Literal(ferric_rules_core::Value::Symbol(symbol))
                    if self.resolve_core_symbol(*symbol).is_some_and(|name| self.template_name_is(name, module, id)))),
            RuntimeExpr::EffectCall { call, .. } => self.call_uses_template(call, module, id),
            _ => false,
        }
    }

    fn call_uses_template(&self, call: &FunctionCall, module: ModuleId, id: TemplateId) -> bool {
        (call.name == "assert" && call.args.iter().any(|expr| {
            matches!(expr, ActionExpr::FunctionCall(fact) if self.template_name_is(&fact.name, module, id))
        })) || crate::effects::evaluated_arguments(self, module, call).iter().any(|expr| self.expr_uses_template(expr, module, id))
    }

    fn expr_uses_template(&self, expr: &ActionExpr, module: ModuleId, id: TemplateId) -> bool {
        if let ActionExpr::FunctionCall(call) = expr {
            return self.call_uses_template(call, module, id);
        }
        if let ActionExpr::QueryAction { bindings, .. } = expr {
            if bindings
                .iter()
                .flat_map(|binding| &binding.restrictions)
                .any(|restriction| {
                    matches!(restriction, ActionExpr::Literal(literal)
                    if matches!(&literal.value, ferric_rules_parser::LiteralKind::Symbol(name)
                        if self.template_name_is(name, module, id)))
                })
            {
                return true;
            }
        }
        let mut children = Vec::new();
        expr.push_children(&mut children);
        children
            .into_iter()
            .any(|child| self.expr_uses_template(child, module, id))
    }
}
