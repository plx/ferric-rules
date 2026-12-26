//! Which deftemplate or ordered relation a name means, and what uses a relation.
//!
//! As in CLIPS, an ordered relation is a deftemplate of the module that first names it. A
//! later explicit deftemplate of that name and module would change what the facts and
//! constructs that name the relation mean, so it is refused while there are any.

use crate::actions::{CompiledRuleInfo, CompiledTestCondition};
use crate::engine::Engine;
use crate::evaluator::RuntimeExpr;
use crate::fact_initializer::{PreparedFact, RuntimeExpressions};
use crate::modules::ModuleId;
use crate::query_targets::QueryTarget;
use crate::templates::DynamicSlotDefault;
use ferric_rules_core::{AlphaEntryType, Relation, Value};
use ferric_rules_parser::{ActionExpr, FunctionCall, LiteralKind, Pattern, RuleConstruct};
use rustc_hash::FxHashMap as HashMap;
use smallvec::SmallVec;

/// The relation `name` of the module `owner`, whether or not the name is interned.
#[derive(Clone, Copy)]
pub(crate) struct OwnedRelation<'a> {
    pub(crate) name: &'a str,
    pub(crate) owner: ModuleId,
}

impl Engine {
    /// Whether compiled source running outside any construct (see
    /// `active_expressions`) names a template or ordered relation: a fact
    /// assertion or a fact query with a literal restriction. Like CLIPS's
    /// installed top-level command, such an expression keeps those constructs
    /// in use, so `clear` refuses. A computed restriction names nothing until
    /// it runs.
    pub(crate) fn active_expressions_name_facts(&self) -> bool {
        self.active_expressions.iter().any(|(module, expression)| {
            RuntimeExpressions::new(expression).any(|expression| match expression {
                RuntimeExpr::QueryAction { bindings, .. } => bindings
                    .iter()
                    .flat_map(|binding| &binding.restrictions)
                    .any(|restriction| {
                        matches!(restriction, RuntimeExpr::Literal(Value::Symbol(_)))
                    }),
                RuntimeExpr::EffectCall { call, .. } => self.call_names_facts(call, *module),
                _ => false,
            })
        })
    }

    fn call_names_facts(&self, call: &FunctionCall, module: ModuleId) -> bool {
        (call.name == "assert"
            && call
                .args
                .iter()
                .any(|expr| matches!(expr, ActionExpr::FunctionCall(_))))
            || crate::effects::evaluated_arguments(self, module, call)
                .iter()
                .any(|expr| self.expr_names_facts(expr, module))
    }

    fn expr_names_facts(&self, expr: &ActionExpr, module: ModuleId) -> bool {
        match expr {
            ActionExpr::FunctionCall(call) => self.call_names_facts(call, module),
            ActionExpr::QueryAction { bindings, .. }
                if bindings
                    .iter()
                    .flat_map(|binding| &binding.restrictions)
                    .any(|restriction| {
                        matches!(restriction, ActionExpr::Literal(literal)
                            if matches!(literal.value, LiteralKind::Symbol(_)))
                    }) =>
            {
                true
            }
            _ => {
                let mut children = Vec::new();
                expr.push_children(&mut children);
                children
                    .into_iter()
                    .any(|child| self.expr_names_facts(child, module))
            }
        }
    }

    /// Whether a fact, a construct or a running expression means `relation`, in its module
    /// or in one that imports it. The relation `initial-fact` of `MAIN` always counts.
    pub(crate) fn relation_is_in_use(&self, relation: OwnedRelation<'_>) -> bool {
        let OwnedRelation { name, owner } = relation;
        if !self.declares_relation(name, owner) {
            return false;
        }
        if owner == ModuleId::MAIN && name == "initial-fact" {
            return true;
        }
        // Nothing holds a relation whose name is not interned.
        let encoding = self.config.string_encoding;
        let interned = self.symbol_table.find_symbol(name, encoding);
        let interned = interned.map(|name| Relation {
            name,
            module: owner,
        });
        if interned.is_some_and(|interned| self.holds_relation(interned)) {
            return true;
        }
        let rule_uses = |info: &CompiledRuleInfo, module: ModuleId| {
            info.actions
                .iter()
                .any(|action| self.call_uses_relation(&action.call, module, relation))
                || self
                    .salience_expression_naming(info, name, module)
                    .is_some_and(|salience| self.expr_uses_relation(&salience, module, relation))
        };
        self.registered_deffacts.iter().any(|seed| {
            seed.facts
                .iter()
                .flat_map(PreparedFact::all_expressions)
                .any(|expression| {
                    self.runtime_expression_uses_relation(expression, seed.module, relation)
                })
        }) || self.template_defs.values().any(|template| {
            template
                .dynamic_defaults
                .iter()
                .flatten()
                .any(|default| self.dynamic_default_uses_relation(default, relation))
        }) || self
            .initializers_and_active_expressions()
            .any(|(module, expression)| {
                self.runtime_expressions_use_relation(
                    std::slice::from_ref(expression),
                    module,
                    relation,
                )
            })
            // A rule that removed itself keeps running its actions.
            || self
                .active_rules
                .iter()
                .any(|(module, info)| rule_uses(info, *module))
            || self
                .rule_info
                .iter()
                .zip(&self.rule_modules)
                .any(|(info, module)| {
                    let (Some(info), Some(module)) = (info, module) else {
                        return false;
                    };
                    rule_uses(info, *module)
                        || info.test_conditions.iter().any(|condition| {
                            let CompiledTestCondition::Expr(expression) = condition;
                            RuntimeExpressions::new(expression).any(|expression| {
                                self.runtime_expression_uses_relation(expression, *module, relation)
                            })
                        })
                })
            || self.functions.functions.iter().any(|(&module, functions)| {
                functions.values().any(|function| {
                    function
                        .body
                        .iter()
                        .any(|expr| self.expr_uses_relation(expr, module, relation))
                })
            })
            || self.generics.iter().any(|(module, generic)| {
                generic.methods.iter().any(|method| {
                    method
                        .body
                        .iter()
                        .chain(method.parameter_queries.iter().flatten())
                        .chain(method.wildcard_query.as_ref())
                        .any(|expr| self.expr_uses_relation(expr, module, relation))
                })
            })
    }

    /// Whether `relation` has a fact, or a pattern, a fact of a `deffacts` or a running
    /// assertion or query holds it.
    fn holds_relation(&self, relation: Relation) -> bool {
        self.fact_base.facts_by_relation(relation).next().is_some()
            || self.active_ordered_relations.contains(&relation)
            || self
                .active_query_targets
                .contains(&QueryTarget::Ordered(relation))
            || self
                .rete
                .alpha
                .contains_entry(&AlphaEntryType::OrderedRelation(relation))
            || self
                .registered_deffacts
                .iter()
                .flat_map(|seed| &seed.facts)
                .any(|fact| matches!(fact, PreparedFact::Ordered { relation: it, .. } if *it == relation))
    }

    /// Whether a dynamic default asserts or queries `relation`.
    pub(crate) fn dynamic_default_uses_relation(
        &self,
        default: &DynamicSlotDefault,
        relation: OwnedRelation<'_>,
    ) -> bool {
        self.runtime_expressions_use_relation(&default.expressions, default.module, relation)
    }

    /// Whether compiled expressions of `module`, including nested ones, assert or query
    /// `relation`.
    fn runtime_expressions_use_relation(
        &self,
        expressions: &[RuntimeExpr],
        module: ModuleId,
        relation: OwnedRelation<'_>,
    ) -> bool {
        expressions.iter().any(|expression| {
            RuntimeExpressions::new(expression).any(|expression| {
                self.runtime_expression_uses_relation(expression, module, relation)
            })
        })
    }

    /// Whether `raw`, written in `module`, means `relation`. A module can import it.
    fn name_means_relation(
        &self,
        raw: &str,
        module: ModuleId,
        relation: OwnedRelation<'_>,
    ) -> bool {
        raw == relation.name && self.relation_owner(raw, module) == Some(relation.owner)
    }

    fn call_uses_relation(
        &self,
        call: &FunctionCall,
        module: ModuleId,
        relation: OwnedRelation<'_>,
    ) -> bool {
        (call.name == "assert"
            && call.args.iter().any(|expr| {
                matches!(expr, ActionExpr::FunctionCall(fact)
                    if self.name_means_relation(&fact.name, module, relation))
            }))
            || crate::effects::evaluated_arguments(self, module, call)
                .iter()
                .any(|expr| self.expr_uses_relation(expr, module, relation))
    }

    fn runtime_expression_uses_relation(
        &self,
        expression: &RuntimeExpr,
        module: ModuleId,
        relation: OwnedRelation<'_>,
    ) -> bool {
        match expression {
            RuntimeExpr::QueryAction { bindings, .. } => bindings
                .iter()
                .flat_map(|binding| &binding.restrictions)
                .any(|restriction| {
                    let RuntimeExpr::Literal(Value::Symbol(symbol)) = restriction else {
                        return false;
                    };
                    self.resolve_core_symbol(*symbol)
                        .is_some_and(|raw| self.name_means_relation(raw, module, relation))
                }),
            RuntimeExpr::EffectCall { call, .. } => self.call_uses_relation(call, module, relation),
            _ => false,
        }
    }

    fn expr_uses_relation(
        &self,
        expr: &ActionExpr,
        module: ModuleId,
        relation: OwnedRelation<'_>,
    ) -> bool {
        if let ActionExpr::FunctionCall(call) = expr {
            return self.call_uses_relation(call, module, relation);
        }
        if let ActionExpr::QueryAction { bindings, .. } = expr {
            let mut restrictions = bindings.iter().flat_map(|binding| &binding.restrictions);
            if restrictions.any(|restriction| {
                matches!(restriction, ActionExpr::Literal(literal)
                    if matches!(&literal.value, LiteralKind::Symbol(raw)
                        if self.name_means_relation(raw, module, relation)))
            }) {
                return true;
            }
        }
        let mut children = Vec::new();
        expr.push_children(&mut children);
        children
            .into_iter()
            .any(|child| self.expr_uses_relation(child, module, relation))
    }
}

/// Raw match expressions also carry literal query dependencies before a rule is compiled.
pub(crate) fn rule_lhs_expressions(rule: &RuleConstruct) -> Vec<&ferric_rules_parser::SExpr> {
    use ferric_rules_parser::Constraint;
    let mut expressions = Vec::new();
    let mut patterns: Vec<_> = rule.patterns.iter().collect();
    let mut constraints = Vec::new();
    while let Some(pattern) = patterns.pop() {
        match pattern {
            Pattern::Ordered(pattern) => constraints.extend(&pattern.constraints),
            Pattern::Template(pattern) => constraints.extend(
                pattern
                    .slot_constraints
                    .iter()
                    .flat_map(|slot| &slot.constraints),
            ),
            Pattern::Test(expression, _) => expressions.push(expression),
            Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => {
                patterns.push(inner);
            }
            Pattern::And(children, _)
            | Pattern::Or(children, _)
            | Pattern::Exists(children, _)
            | Pattern::Forall(children, _)
            | Pattern::Logical(children, _) => patterns.extend(children),
        }
    }
    while let Some(constraint) = constraints.pop() {
        match constraint {
            Constraint::Predicate(expression, _) | Constraint::ReturnValue(expression, _) => {
                expressions.push(expression);
            }
            Constraint::Not(inner, _) => constraints.push(inner),
            Constraint::And(children, _) | Constraint::Or(children, _) => {
                constraints.extend(children);
            }
            _ => {}
        }
    }
    expressions
}

/// The modules that declare each template or ordered relation, by local name.
pub(crate) type DeclarationOwners = HashMap<String, SmallVec<[ModuleId; 1]>>;

/// Index declarations by name.
pub(crate) fn declaration_owners(declarations: &[(ModuleId, String)]) -> DeclarationOwners {
    let mut owners = DeclarationOwners::default();
    for (module, name) in declarations {
        owners.entry(name.clone()).or_default().push(*module);
    }
    owners
}

/// The deftemplate that MAIN has from the start.
pub(crate) fn initial_fact_declaration() -> (ModuleId, String) {
    (ModuleId::MAIN, "initial-fact".to_owned())
}

impl Engine {
    /// The module whose deftemplate or ordered relation `name` is the one that `module`
    /// sees: its own comes first, then the one that it imports.
    ///
    /// A construct finds the same owner whenever it runs as when it was loaded, so nobody has
    /// to keep the answer:
    /// - The declaration stays while a construct names it, and a source `clear` is refused
    ///   while one runs that does.
    /// - A module that imports the name cannot get one of its own or see a second one.
    /// - Imports and exports are fixed. Only `MAIN` can be defined again, and only while it
    ///   has none. Until then it sees only its own names, and those come first afterwards.
    pub(crate) fn relation_owner(&self, name: &str, module: ModuleId) -> Option<ModuleId> {
        let owners = self.template_declaration_owners.get(name)?;
        self.module_registry
            .sources(module, "deftemplate", name)
            .find(|source| owners.contains(source))
    }

    /// The module whose deftemplate or relation a pattern or fact in `module` names. As in
    /// CLIPS, the module gets a new relation if it sees none, unless the name conflicts with
    /// an import or export.
    ///
    /// A caller that needs the relation knows that it is no explicit deftemplate in
    /// `module`. Source text never leads to a name that is empty or has a qualifier, but a
    /// stored `assert` can.
    pub(crate) fn declare_implicit_template(
        &mut self,
        name: &str,
        module: ModuleId,
    ) -> Result<ModuleId, String> {
        if let Some(owner) = self.relation_owner(name, module) {
            return Ok(owner);
        }
        if name.is_empty() || name.contains("::") {
            return Err(format!("`{name}` is no name of an ordered relation"));
        }
        if self.definition_conflicts("deftemplate", module, name) {
            return Err(format!(
                "[CSTRCPSR3] Cannot define implied deftemplate {name} because of an import/export conflict."
            ));
        }
        self.add_template_declaration(module, name);
        Ok(module)
    }

    pub(crate) fn declare_explicit_template(&mut self, raw: &str, module: ModuleId) {
        let local = raw.rsplit("::").next().unwrap_or(raw);
        if let Some(owners) = self.template_declaration_owners.get_mut(local) {
            if owners.contains(&module) {
                owners.retain(|owner| *owner != module);
                self.template_declarations
                    .retain(|(owner, name)| *owner != module || name != local);
            }
        }
        self.add_template_declaration(module, local);
    }

    fn add_template_declaration(&mut self, module: ModuleId, local: &str) {
        self.template_declaration_owners
            .entry(local.to_owned())
            .or_default()
            .push(module);
        self.template_declarations.push((module, local.to_owned()));
    }

    /// Take back all declarations after the first `kept`.
    pub(crate) fn withdraw_declarations(&mut self, kept: usize) {
        for (module, name) in self.template_declarations.drain(kept..) {
            if let Some(owners) = self.template_declaration_owners.get_mut(&name) {
                owners.retain(|owner| *owner != module);
                if owners.is_empty() {
                    self.template_declaration_owners.remove(&name);
                }
            }
        }
    }

    /// The module of the ordered relation that `raw`, with or without a qualifier, names in
    /// `module`.
    pub(crate) fn implicit_template_owner(&self, raw: &str, module: ModuleId) -> Option<ModuleId> {
        let parsed = crate::qualified_name::parse_qualified_name(raw).ok()?;
        let local = parsed.local_name();
        let owner = match parsed.module_name() {
            Some(owner) => self.module_registry.get_by_name(owner)?,
            None => self.relation_owner(local, module)?,
        };
        self.declares_relation(local, owner).then_some(owner)
    }

    /// Whether `relation` is declared by its module and is no explicit deftemplate there.
    pub(crate) fn has_relation(&self, relation: Relation) -> bool {
        self.resolve_core_symbol(relation.name)
            .is_some_and(|name| self.declares_relation(name, relation.module))
    }

    /// Whether `module` has an ordered relation `name` of its own.
    pub(crate) fn declares_relation(&self, name: &str, module: ModuleId) -> bool {
        self.template_declaration_owners
            .get(name)
            .is_some_and(|owners| owners.contains(&module))
            && !self.defines_template(name, module)
    }

    /// Whether `module` has an explicit deftemplate `name` of its own.
    pub(crate) fn defines_template(&self, name: &str, module: ModuleId) -> bool {
        self.template_local_ids.get(name).is_some_and(|ids| {
            ids.iter()
                .any(|id| self.template_modules.get(*id) == Some(&module))
        })
    }

    /// Check that each relation of a fact, a pattern, a query of a pattern or a `deffacts`
    /// is one that its module has, that the module of a `deffacts` sees its relations, and
    /// that the initial fact is the one of `MAIN`. `work` limits the search through imports.
    #[cfg(any(feature = "serde", test, debug_assertions))]
    pub(crate) fn validate_relations(
        &self,
        mut work: usize,
    ) -> Result<(), ferric_rules_core::SnapshotValidationError> {
        use ferric_rules_core::SnapshotValidationError::LimitExceeded;
        use rustc_hash::FxHashSet as HashSet;

        let network = self.rete.snapshot_entry_types();
        let network = network.chain(self.compiler.snapshot_entry_types());
        let relations = network.filter_map(|entry| match entry {
            AlphaEntryType::OrderedRelation(relation) => Some(relation),
            AlphaEntryType::Template(_) => None,
        });
        let seeds: HashSet<_> = self
            .registered_deffacts
            .iter()
            .flat_map(|seed| seed.facts.iter().map(|fact| (fact, seed.module)))
            .filter_map(|(fact, module)| match fact {
                PreparedFact::Ordered { relation, .. } => Some((*relation, module)),
                PreparedFact::Template { .. } => None,
            })
            .collect();
        let relations: HashSet<_> = relations
            .chain(self.fact_base.relations())
            .chain(seeds.iter().map(|(relation, _)| *relation))
            .collect();
        // By module and name at once, since any number of modules can have one of that name.
        let declared = self.template_declarations.iter();
        let mut own: HashSet<_> = declared.map(|(owner, name)| (*owner, &**name)).collect();
        for (name, ids) in &self.template_local_ids {
            for owner in ids.iter().filter_map(|id| self.template_modules.get(*id)) {
                own.remove(&(*owner, &**name));
            }
        }
        if !relations.into_iter().all(|it| {
            self.resolve_core_symbol(it.name)
                .is_some_and(|name| own.contains(&(it.module, name)))
        }) {
            return Err("ordered relation does not belong to its module".into());
        }
        let modules = &self.module_registry;
        for (relation, module) in seeds {
            let name = self.resolve_core_symbol(relation.name).unwrap_or_default();
            let mut sources = modules.sources(module, "deftemplate", name);
            loop {
                let source = sources
                    .next()
                    .ok_or("deffacts has a relation that its module does not see")?;
                if source == relation.module {
                    break;
                }
                work = work
                    .checked_sub(modules.import_steps(source))
                    .ok_or(LimitExceeded("validation work"))?;
            }
        }
        let is_initial_fact = |id| {
            self.fact_base.get(id).is_some_and(|entry| {
                matches!(&entry.fact, ferric_rules_core::Fact::Ordered(fact) if fact.fields.is_empty()
                    && fact.relation.module == ModuleId::MAIN
                    && self.resolve_core_symbol(fact.relation.name) == Some("initial-fact"))
            })
        };
        // No deftemplate can take the place of the relation, although a new engine does not
        // have the fact yet.
        if own.contains(&(ModuleId::MAIN, "initial-fact"))
            && self.initial_fact_id.map_or(true, is_initial_fact)
        {
            Ok(())
        } else {
            Err("invalid initial-fact identity".into())
        }
    }
}
