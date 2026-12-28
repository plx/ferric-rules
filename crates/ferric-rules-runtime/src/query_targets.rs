//! Query target resolution and lifetime shared by action and expression queries.

use std::collections::HashSet;

use ferric_rules_core::{Relation, TemplateId, Value};

use crate::evaluator::{query_error, EvalError, RuntimeExpr, RuntimeQueryBinding, SourceSpan};
use crate::loader::TemplateLookupError;
use crate::modules::ModuleId;
use crate::sequence_expansion::{is_expansion, Operand, Sequence, SequenceExpansion};
use crate::Engine;

/// What the source of a query names: a deftemplate, or the ordered relation of that name
/// that belongs to a module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueryReference {
    Template(TemplateId),
    Ordered(ModuleId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueryTarget {
    Template(TemplateId),
    Ordered(Relation),
}

pub(crate) struct ResolvedQueryMember {
    pub(crate) targets: Vec<QueryTarget>,
}

impl Engine {
    /// Validate a source reference without inventing an implied template.
    pub(crate) fn query_reference(
        &self,
        name: &str,
        module: ModuleId,
    ) -> Result<QueryReference, String> {
        if name.contains("::") {
            return Err(format!(
                "qualified template `{name}` is unsupported in fact queries"
            ));
        }
        let relation = match self.resolve_template_id(name, module) {
            Ok(id) => return Ok(QueryReference::Template(id)),
            Err(TemplateLookupError::Ambiguous(_)) => None,
            // What the module sees is no deftemplate, but it can be a relation.
            Err(_) => self.relation_owner(name, module),
        };
        if let Some(owner) = relation {
            return Ok(QueryReference::Ordered(owner));
        }
        self.resolve_template_reference(name, module)
            .map(QueryReference::Template)
    }

    /// The module in which a query of `module` looks up what a restriction names: a
    /// name in its source belongs to `module`, a computed one to the current module.
    pub(crate) fn query_target_module(
        &self,
        restriction: &RuntimeExpr,
        module: ModuleId,
    ) -> ModuleId {
        if matches!(restriction, RuntimeExpr::Literal(Value::Symbol(_))) {
            module
        } else {
            self.module_registry.current_module()
        }
    }

    /// Resolve and retain each target immediately, before evaluating the next operand.
    pub(crate) fn retain_query_targets(
        &mut self,
        value: &Value,
        module: ModuleId,
        span: Option<&SourceSpan>,
    ) -> Result<Vec<QueryTarget>, EvalError> {
        let error = |actual: String| EvalError::TypeError {
            function: "fact-query".into(),
            expected: "[PRNTUTIL2] a nonempty symbol or multifield of template symbols".into(),
            actual,
            span: span.cloned(),
        };
        let values = match value {
            Value::Symbol(_) => std::slice::from_ref(value),
            Value::Multifield(values) if !values.is_empty() => values.as_slice(),
            _ => return Err(error(format!("invalid query restriction {value:?}"))),
        };
        let mut targets = Vec::with_capacity(values.len());
        for value in values {
            let Value::Symbol(symbol) = value else {
                return Err(error(format!("invalid query restriction {value:?}")));
            };
            let name = self
                .resolve_core_symbol(*symbol)
                .ok_or_else(|| error("unresolved query symbol".into()))?
                .to_owned();
            let target = match self
                .query_reference(&name, module)
                .map_err(|message| error(format!("[PRNTUTIL1] {message}")))?
            {
                QueryReference::Template(id) => QueryTarget::Template(id),
                QueryReference::Ordered(module) => QueryTarget::Ordered(Relation {
                    name: *symbol,
                    module,
                }),
            };
            self.active_query_targets.push(target);
            targets.push(target);
        }
        Ok(targets)
    }
}

/// A query with an `expand$` call among its operands, ready to run.
pub(crate) struct ExpandedQuery {
    pub(crate) predicate: RuntimeExpr,
    pub(crate) members: Vec<RuntimeQueryBinding>,
    pub(crate) expansion: SequenceExpansion,
}

pub(crate) fn has_expansion(predicate: &RuntimeExpr, members: &[RuntimeQueryBinding]) -> bool {
    is_expansion(predicate)
        || members
            .iter()
            .flat_map(|member| &member.restrictions)
            .any(is_expansion)
}

/// Expand the operands of a query. As in every call, that comes first. An `expand$`
/// call among the restrictions becomes one multifield, which may be empty here.
pub(crate) fn expand_operands<E: From<EvalError>>(
    name: &str,
    predicate: &RuntimeExpr,
    members: &[RuntimeQueryBinding],
    mut evaluate: impl FnMut(&RuntimeExpr, Option<&SourceSpan>) -> Result<Sequence, E>,
) -> Result<Option<ExpandedQuery>, E> {
    if !has_expansion(predicate, members) {
        return Ok(None);
    }
    let mut expansion = SequenceExpansion::default();
    let mut members = members.to_vec();
    let predicate = expansion.expand(predicate, &mut evaluate)?;
    for restriction in members.iter_mut().flat_map(|it| &mut it.restrictions) {
        *restriction = match expansion.expand(restriction, &mut evaluate)? {
            Operand::Fields(fields) => RuntimeExpr::Literal(Value::Multifield(fields)),
            Operand::Expression(expression) => expression,
        };
    }
    let predicate = match predicate {
        Operand::Expression(expression) => expression,
        Operand::Fields(fields) => match fields.as_slice() {
            [field] => RuntimeExpr::Literal(field.clone()),
            // Without a condition, the query finds no fact. CLIPS takes the operand
            // that follows for it, such as the first template, and queries with the
            // rest.
            [] => {
                let nothing = RuntimeExpr::Literal(Value::Multifield(Box::default()));
                for member in &mut members {
                    member.restrictions = vec![nothing.clone()];
                }
                nothing
            }
            _ => {
                let message = "the predicate of a query is one value";
                return Err(query_error(name, message, None).into());
            }
        },
    };
    Ok(Some(ExpandedQuery {
        predicate,
        members,
        expansion,
    }))
}

pub(crate) fn prepare_query_members<E: From<EvalError>>(
    bindings: &[RuntimeQueryBinding],
    mut evaluate: impl FnMut(&RuntimeExpr, Option<&SourceSpan>) -> Result<Vec<QueryTarget>, E>,
) -> Result<Vec<ResolvedQueryMember>, E> {
    let mut names = HashSet::new();
    let mut members = Vec::with_capacity(bindings.len());
    for binding in bindings {
        if !crate::evaluator::valid_query_member(&binding.variable)
            || !names.insert(&binding.variable)
            || binding.restrictions.is_empty()
        {
            return Err(EvalError::TypeError {
                function: "fact-query".into(),
                expected: "distinct named members with nonempty restrictions".into(),
                actual: binding.variable.clone(),
                span: binding.span.clone(),
            }
            .into());
        }
        let mut targets = Vec::new();
        for expression in &binding.restrictions {
            let is_nothing = matches!(expression, RuntimeExpr::Literal(Value::Multifield(fields)) if fields.is_empty());
            if !is_nothing {
                targets.extend(evaluate(expression, binding.span.as_ref())?);
            }
        }
        members.push(ResolvedQueryMember { targets });
    }
    Ok(members)
}
