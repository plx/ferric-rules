//! Which callables and defglobals an expression names.

use ferric_rules_parser::{
    interpret_constructs_with, parse_sexprs, ActionExpr, Atom, Construct, FileId, FunctionCall,
    InterpreterConfig, SExpr, Span,
};

use crate::actions::{CompiledRuleInfo, CompiledTestCondition};
use crate::engine::Engine;
use crate::evaluator::RuntimeExpr;
use crate::fact_initializer::RuntimeExpressions;
use crate::loader::{method_queries, CallableDefinition, CallingConstruct};
use crate::modules::ModuleId;
use crate::template_identity::rule_lhs_expressions;

impl Engine {
    /// The salience expression in the source of a rule of `module`, if it can name
    /// `name`. It is evaluated when the rule is defined and not kept anywhere else.
    pub(crate) fn salience_expression_naming(
        &self,
        rule: &CompiledRuleInfo,
        name: &str,
        module: ModuleId,
    ) -> Option<ActionExpr> {
        let definition = rule.source_definition.as_deref()?;
        if !definition.contains(name) || !definition.contains("salience") {
            return None;
        }
        let form = parse_sexprs(definition, FileId(0)).exprs.pop()?;
        let items = form.as_list()?;
        // Read only the declarations. The rest of the rule can depend on what was
        // known when it was defined.
        let is_declaration = |item: &SExpr| {
            let keyword = item.as_list().and_then(|list| list.first()?.as_symbol());
            keyword == Some("declare")
        };
        let first = items.iter().position(is_declaration)?;
        let count = items[first..]
            .iter()
            .take_while(|item| is_declaration(item))
            .count();
        let mut items = items[..first + count].to_vec();
        items.push(SExpr::Atom(Atom::Symbol("=>".to_owned()), form.span()));
        let rule = SExpr::List(items, form.span());
        let interpreted =
            interpret_constructs_with(&[rule], &InterpreterConfig::default(), &|name| {
                self.resolve_template_id(name, module).is_ok()
            });
        match interpreted.constructs.into_iter().next()? {
            Construct::Rule(rule) => rule.salience_expression,
            _ => None,
        }
    }

    /// Whether compiled source running outside any construct calls a user
    /// deffunction or defgeneric visible from its module. CLIPS binds such a
    /// call when it parses the expression, so the callable stays in use and
    /// `clear` refuses rather than leave the call without a target.
    pub(crate) fn active_expressions_name_callables(&self) -> bool {
        self.active_expressions.iter().any(|(module, expression)| {
            RuntimeExpressions::new(expression).any(|expression| match expression {
                RuntimeExpr::Call { name, .. } => self.names_user_callable(name, *module),
                RuntimeExpr::EffectCall { call, .. } => self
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

    /// Whether calls named `a` and `b`, two different names, reach the same
    /// deffunction or defgeneric from `module`: one is qualified, and names the
    /// owner of what the other is resolved to.
    pub(crate) fn same_callable(&self, module: ModuleId, a: &str, b: &str) -> bool {
        let (Ok(a), Ok(b)) = (
            crate::parse_qualified_name(a),
            crate::parse_qualified_name(b),
        ) else {
            return false;
        };
        a.local_name() == b.local_name()
            && self
                .callable_owner(module, &a)
                .is_some_and(|owner| self.callable_owner(module, &b) == Some(owner))
    }

    /// The module of the deffunction or defgeneric that `name` is resolved to in
    /// `module`. A name that several imports match has none.
    pub(crate) fn callable_owner(
        &self,
        module: ModuleId,
        name: &crate::QualifiedName,
    ) -> Option<ModuleId> {
        let local = name.local_name();
        if let Some(owner) = name.module_name() {
            return self.module_registry.get_by_name(owner);
        }
        let functions = self.functions.modules_for_name(local);
        let generics = self.generics.modules_for_name(local);
        if functions.contains(&module) || generics.contains(&module) {
            return Some(module);
        }
        let functions = functions.iter().map(|owner| (*owner, "deffunction"));
        let generics = generics.iter().map(|owner| (*owner, "defgeneric"));
        let mut visible = functions.chain(generics).filter(|(owner, kind)| {
            self.module_registry
                .is_construct_visible(module, *owner, kind, local)
        });
        let (owner, _) = visible.next()?;
        visible.next().is_none().then_some(owner)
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

    /// Whether a construct or running expression calls the deffunction `name`
    /// of `owner`. As in CLIPS, its calls to itself do not count.
    pub(crate) fn function_is_referenced(&self, owner: ModuleId, name: &str) -> bool {
        let source = |expressions: Vec<&ActionExpr>, module| {
            self.called_names(expressions, module)
                .iter()
                .any(|call| self.call_reaches(call, module, owner, name))
        };
        let compiled = |expression: &RuntimeExpr, module| match expression {
            RuntimeExpr::Call { name: call, .. } => self.call_reaches(call, module, owner, name),
            RuntimeExpr::EffectCall { call, .. } => self
                .names_called_by(call, module)
                .iter()
                .any(|call| self.call_reaches(call, module, owner, name)),
            _ => false,
        };
        let rule = |info: &CompiledRuleInfo, module| {
            info.actions.iter().any(|action| {
                self.names_called_by(&action.call, module)
                    .iter()
                    .any(|call| self.call_reaches(call, module, owner, name))
            }) || info.test_conditions.iter().any(|condition| {
                let CompiledTestCondition::Expr(expression) = condition;
                RuntimeExpressions::new(expression).any(|expression| compiled(expression, module))
            }) || self
                .salience_expression_naming(info, name, module)
                .is_some_and(|salience| source(vec![&salience], module))
        };
        self.rule_info
            .iter()
            .zip(&self.rule_modules)
            .any(|(info, module)| match (info, module) {
                (Some(info), Some(module)) => rule(info, *module),
                _ => false,
            })
            // A rule that removed itself keeps running its actions.
            || self
                .active_rules
                .iter()
                .any(|(module, info)| rule(info, *module))
            || self
                .functions
                .functions
                .iter()
                .any(|(&module, functions)| {
                    functions.iter().any(|(caller, function)| {
                        (module != owner || caller.as_ref() != name)
                            && source(function.body.iter().collect(), module)
                    })
                })
            || self.generics.iter().any(|(module, generic)| {
                generic.methods.iter().any(|method| {
                    source(
                        method
                            .body
                            .iter()
                            .chain(method.parameter_queries.iter().flatten())
                            .chain(&method.wildcard_query)
                            .collect(),
                        module,
                    )
                })
            })
            || self.registered_deffacts.iter().any(|definition| {
                definition.facts.iter().any(|fact| {
                    fact.all_expressions()
                        .any(|expression| compiled(expression, definition.module))
                })
            })
            || self.template_defs.values().any(|template| {
                template.dynamic_defaults.iter().flatten().any(|default| {
                    default.expressions.iter().any(|expression| {
                        RuntimeExpressions::new(expression)
                            .any(|expression| compiled(expression, default.module))
                    })
                })
            })
            || self
                .initializers_and_active_expressions()
                .any(|(module, expression)| {
                    RuntimeExpressions::new(expression)
                        .any(|expression| compiled(expression, module))
                })
    }

    /// The defglobal initializers and the running expressions that belong to
    /// no construct, each with the module its names resolve in.
    pub(crate) fn initializers_and_active_expressions(
        &self,
    ) -> impl Iterator<Item = (ModuleId, &RuntimeExpr)> {
        self.registered_globals
            .iter()
            .map(|global| (global.initializer_module, &*global.initializer))
            .chain(
                self.active_expressions
                    .iter()
                    .map(|(module, expression)| (*module, &**expression)),
            )
    }

    /// Whether `call`, written in `module`, names the deffunction `name` of
    /// `owner`. A local callable hides an imported one.
    pub(crate) fn call_reaches(
        &self,
        call: &str,
        module: ModuleId,
        owner: ModuleId,
        name: &str,
    ) -> bool {
        match crate::parse_qualified_name(call) {
            Ok(crate::QualifiedName::Qualified {
                module: target,
                name: local,
            }) => local == name && self.module_registry.get_by_name(&target) == Some(owner),
            Ok(crate::QualifiedName::Unqualified(local)) => {
                local == name
                    && (module == owner
                        || !self.functions.contains(module, name)
                            && !self.generics.contains(module, name)
                            && self.module_registry.is_construct_visible(
                                module,
                                owner,
                                "deffunction",
                                name,
                            ))
            }
            Err(_) => false,
        }
    }

    /// The callables other than itself that `construct` calls and that are not
    /// declared where `module` can see them.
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
                    .filter_map(|expression| self.interpret_expression(expression, module).ok())
                    .collect();
                rule.actions
                    .iter()
                    .flat_map(|action| self.names_called_by(&action.call, module))
                    .chain(self.called_names(conditions.iter().collect(), module))
                    .collect()
            }
        };
        let calls_itself = |name| match construct {
            CallingConstruct::Callable(callable) => {
                self.call_reaches(name, module, module, callable.name())
            }
            CallingConstruct::Rule(_) => false,
        };
        names.retain(|name| {
            !self.is_declared_expression_callable(name, module) && !calls_itself(name)
        });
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

    pub(crate) fn sees_global(&self, name: &str, module: ModuleId) -> bool {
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
