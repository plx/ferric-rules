//! Checks of the member restrictions of fact queries.

use std::collections::HashSet;

use ferric_rules_parser::{ActionExpr, Span};

use crate::modules::ModuleId;
use crate::variable_validation::variable_name;
use crate::Engine;

struct ScopeContext<'a> {
    engine: &'a Engine,
    module: ModuleId,
}

type ScopeResult = Result<(), (Span, String)>;

/// Query members have no fact address while their target expressions run.
/// CLIPS 6.30 dereferences invalid query state for such reads. Reject them while
/// preserving real inner lexical shadows and ordinary bind destinations.
pub(crate) fn validate_restriction_members(
    expression: &ActionExpr,
    bindings: &[ferric_rules_parser::QueryBinding],
    engine: &Engine,
    module: ModuleId,
) -> ScopeResult {
    let forbidden: HashSet<_> = bindings
        .iter()
        .map(|binding| binding.variable.as_str())
        .collect();
    restriction_reads(
        expression,
        &forbidden,
        &HashSet::new(),
        &ScopeContext { engine, module },
    )
}

fn restriction_reads(
    expression: &ActionExpr,
    forbidden: &HashSet<&str>,
    lexical: &HashSet<String>,
    context: &ScopeContext<'_>,
) -> ScopeResult {
    match expression {
        ActionExpr::Variable(name, span) => {
            let name = variable_name(name);
            if forbidden.contains(name) && !lexical.contains(name) {
                return Err((*span, format!("query member ?{name} cannot be read in its restriction before a fact is selected")));
            }
        }
        ActionExpr::FunctionCall(call) => {
            for (index, argument) in
                crate::effects::evaluated_arguments(context.engine, context.module, call)
                    .into_iter()
                    .enumerate()
            {
                if call.name == "bind" && index == 0 {
                    continue;
                }
                restriction_reads(argument, forbidden, lexical, context)?;
            }
        }
        ActionExpr::LoopForCount {
            var_name,
            start,
            end,
            body,
            ..
        } => {
            restriction_reads(start, forbidden, lexical, context)?;
            restriction_reads(end, forbidden, lexical, context)?;
            let mut inner = lexical.clone();
            inner.extend(var_name.iter().cloned());
            for action in body {
                restriction_reads(action, forbidden, &inner, context)?;
            }
        }
        ActionExpr::Progn {
            var_name,
            list_expr,
            body,
            ..
        } => {
            restriction_reads(list_expr, forbidden, lexical, context)?;
            let mut inner = lexical.clone();
            inner.extend([var_name.clone(), format!("{var_name}-index")]);
            for action in body {
                restriction_reads(action, forbidden, &inner, context)?;
            }
        }
        ActionExpr::QueryAction {
            bindings,
            query,
            body,
            ..
        } => {
            for restriction in bindings.iter().flat_map(|binding| &binding.restrictions) {
                restriction_reads(restriction, forbidden, lexical, context)?;
            }
            let mut inner = lexical.clone();
            inner.extend(bindings.iter().map(|binding| binding.variable.clone()));
            restriction_reads(query, forbidden, &inner, context)?;
            for action in body {
                restriction_reads(action, forbidden, &inner, context)?;
            }
        }
        _ => {
            let mut children = Vec::new();
            expression.push_children(&mut children);
            for child in children {
                restriction_reads(child, forbidden, lexical, context)?;
            }
        }
    }
    Ok(())
}
