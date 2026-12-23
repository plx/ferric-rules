//! Which callables and defglobals an expression names.

use ferric_rules_parser::{interpret_action_expr, ActionExpr, FunctionCall, Span};

use crate::engine::Engine;
use crate::evaluator::RuntimeExpr;
use crate::fact_initializer::RuntimeExpressions;
use crate::loader::{method_queries, CallableDefinition, CallingConstruct};
use crate::modules::ModuleId;
use crate::template_identity::rule_lhs_expressions;

impl Engine {
    /// Whether compiled source running outside any construct calls a user
    /// deffunction or defgeneric visible from its module. CLIPS binds such a
    /// call when it parses the expression, so the callable stays in use and
    /// `clear` refuses rather than leave the call without a target.
    pub(crate) fn active_expressions_name_callables(&self) -> bool {
        self.active_expressions.iter().any(|(module, expression)| {
            RuntimeExpressions::new(expression).any(|expression| match expression {
                RuntimeExpr::Call { name, .. } => self.names_user_callable(name, *module),
                RuntimeExpr::EffectCall { call } => self
                    .names_called_by(call, *module)
                    .iter()
                    .any(|name| self.names_user_callable(name, *module)),
                _ => false,
            })
        })
    }

    /// Whether `name`, called from `module`, names a registered deffunction or
    /// defgeneric there or one that module can see.
    fn names_user_callable(&self, name: &str, module: ModuleId) -> bool {
        if let Ok(crate::QualifiedName::Qualified { module, name }) =
            crate::parse_qualified_name(name)
        {
            return self
                .module_registry
                .get_by_name(&module)
                .is_some_and(|owner| {
                    self.functions.contains(owner, &name) || self.generics.contains(owner, &name)
                });
        }
        let visible = |owner: &ModuleId, construct_type| {
            self.module_registry
                .is_construct_visible(module, *owner, construct_type, name)
        };
        self.functions
            .modules_for_name(name)
            .iter()
            .any(|owner| visible(owner, "deffunction"))
            || self
                .generics
                .modules_for_name(name)
                .iter()
                .any(|owner| visible(owner, "defgeneric"))
    }

    /// The names `call` and the calls in its arguments use.
    fn names_called_by<'a>(&self, call: &'a FunctionCall, module: ModuleId) -> Vec<&'a str> {
        let mut names = vec![call.name.as_str()];
        names.extend(self.called_names(
            crate::effects::evaluated_arguments(self, module, call),
            module,
        ));
        names
    }

    /// The names of every call in `expressions`, written in `module`. Fact,
    /// template and slot names share call syntax but are not calls.
    fn called_names<'a>(
        &self,
        mut expressions: Vec<&'a ActionExpr>,
        module: ModuleId,
    ) -> Vec<&'a str> {
        let mut names = Vec::new();
        while let Some(expression) = expressions.pop() {
            if let ActionExpr::FunctionCall(call) = expression {
                names.push(call.name.as_str());
                expressions.extend(crate::effects::evaluated_arguments(self, module, call));
            } else {
                expression.push_children(&mut expressions);
            }
        }
        names
    }

    /// The callables `construct` calls that are not declared where `module`
    /// can see them.
    pub(crate) fn undeclared_callables(
        &self,
        construct: &CallingConstruct,
        module: ModuleId,
    ) -> Vec<String> {
        let conditions: Vec<ActionExpr>;
        let mut names = match construct {
            CallingConstruct::Callable(CallableDefinition::Function(function)) => {
                self.called_names(function.body.iter().collect(), module)
            }
            CallingConstruct::Callable(CallableDefinition::Method(method)) => self.called_names(
                method.body.iter().chain(method_queries(method)).collect(),
                module,
            ),
            CallingConstruct::Rule(rule) => {
                conditions = rule_lhs_expressions(rule)
                    .into_iter()
                    .filter_map(|expression| interpret_action_expr(expression).ok())
                    .collect();
                rule.actions
                    .iter()
                    .flat_map(|action| self.names_called_by(&action.call, module))
                    .chain(self.called_names(conditions.iter().collect(), module))
                    .collect()
            }
        };
        names.retain(|name| !self.is_declared_expression_callable(name, module));
        names.into_iter().map(ToOwned::to_owned).collect()
    }

    /// The first defglobal that `expressions`, written in `module`, reads or
    /// binds although none of that name is visible there. With `reads` false,
    /// only `bind` targets count.
    pub(crate) fn undefined_global<'a>(
        &self,
        mut expressions: Vec<&'a ActionExpr>,
        module: ModuleId,
        reads: bool,
    ) -> Option<(&'a str, Span)> {
        let mut undefined = Vec::new();
        let mut check = |expression: &'a ActionExpr| {
            if let ActionExpr::GlobalVariable(name, span) = expression {
                if !self.sees_global(name, module) {
                    undefined.push((name.as_str(), *span));
                }
            }
        };
        while let Some(expression) = expressions.pop() {
            if let ActionExpr::FunctionCall(call) = expression {
                if call.name == "bind" {
                    call.args.first().into_iter().for_each(&mut check);
                }
                expressions.extend(crate::effects::evaluated_arguments(self, module, call));
            } else {
                if reads {
                    check(expression);
                }
                expression.push_children(&mut expressions);
            }
        }
        undefined
            .into_iter()
            .min_by_key(|(_, span)| span.start.offset)
    }

    fn sees_global(&self, name: &str, module: ModuleId) -> bool {
        let visible = |owner: ModuleId, name: &str| {
            self.module_registry
                .is_construct_visible(module, owner, "defglobal", name)
        };
        match crate::parse_qualified_name(name) {
            Ok(crate::QualifiedName::Qualified {
                module: owner,
                name,
            }) => self
                .module_registry
                .get_by_name(&owner)
                .is_some_and(|owner| self.globals.contains(owner, &name) && visible(owner, &name)),
            _ => self
                .globals
                .modules_for_name(name)
                .into_iter()
                .any(|owner| visible(owner, name)),
        }
    }
}
