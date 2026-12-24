//! What CLIPS checks of each pattern of a rule by itself when it loads the rule.

use ferric_rules_parser::{Pattern, RuleConstruct};

use crate::engine::Engine;
use crate::loader::LoadError;
use crate::modules::ModuleId;

/// Check every pattern of `rule`, before anything else looks at its variables.
pub(crate) fn validate_patterns(
    engine: &Engine,
    module: ModuleId,
    rule: &RuleConstruct,
) -> Result<(), LoadError> {
    let mut pending: Vec<_> = rule.patterns.iter().rev().collect();
    while let Some(pattern) = pending.pop() {
        match pattern {
            Pattern::Ordered(pattern) => {
                engine.check_relation_qualifier(&pattern.relation, module, &pattern.span)?;
            }
            Pattern::Template(pattern) => {
                engine.check_relation_qualifier(&pattern.template, module, &pattern.span)?;
            }
            Pattern::Test(..) => {}
            Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => {
                pending.push(inner);
            }
            Pattern::And(children, _)
            | Pattern::Or(children, _)
            | Pattern::Exists(children, _)
            | Pattern::Forall(children, _)
            | Pattern::Logical(children, _) => pending.extend(children.iter().rev()),
        }
    }
    Ok(())
}
