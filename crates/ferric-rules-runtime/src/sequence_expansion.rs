//! The `expand$` calls among the operands of a call, which run before it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ferric_rules_core::{Multifield, Value};

use crate::effects::unwinds;
use crate::evaluator::{
    check_arity_exact, generic_value_type_name, EvalError, RuntimeExpr, SourceSpan,
};
use crate::{ActionError, Engine};

/// Whether `operand` is an `expand$` call, which supplies its fields one by one.
pub(crate) fn is_expansion(operand: &RuntimeExpr) -> bool {
    matches!(operand, RuntimeExpr::Call { name, .. } if name == "expand$")
}

/// Why an `expand$` call has no fields to supply. As in CLIPS, the call around it
/// still runs, and ends with this error only if it evaluates the argument.
#[derive(Debug)]
pub struct FailedExpansion {
    error: EvalError,
    raised: AtomicBool,
}

impl FailedExpansion {
    pub(crate) fn raise(&self) -> EvalError {
        self.raised.store(true, Ordering::Relaxed);
        self.error.clone()
    }

    /// Whether CLIPS words this error. Others become an action diagnostic.
    fn has_notice(&self) -> bool {
        matches!(&self.error, EvalError::TypeError { function, .. } if function == "expand$")
    }

    /// Whether another error has led to this one.
    fn is_reported(&self) -> bool {
        matches!(&self.error, EvalError::HaltedByCondition)
    }

    /// Whether the call has ended with this error, which then needs no notice.
    pub(crate) fn is_raised(&self) -> bool {
        self.raised.load(Ordering::Relaxed)
    }
}

/// What CLIPS prints for an operand of `expand$` that is no multifield.
pub(crate) const NO_MULTIFIELD: &str =
    "[ARGACCES5] Function expand$ expected argument #1 to be of type multifield\n";

/// The value of what an `expand$` call expands.
pub(crate) enum Sequence {
    Fields(Box<Multifield>),
    Failed(Arc<FailedExpansion>),
}

impl Sequence {
    /// A control signal or a limit of the engine ends the evaluation at once.
    pub(crate) fn new(
        value: Result<Value, EvalError>,
        span: Option<&SourceSpan>,
        engine: &mut Engine,
    ) -> Result<Self, EvalError> {
        let error = match value {
            // CLIPS does not look at the value after an earlier error of a `retract`,
            // which has been reported.
            Ok(_) if engine.failed_target => EvalError::HaltedByCondition,
            Ok(Value::Multifield(fields)) => return Ok(Self::Fields(fields)),
            Ok(value) => EvalError::TypeError {
                function: "expand$".into(),
                expected: "MULTIFIELD".into(),
                actual: generic_value_type_name(&value).into(),
                span: span.cloned(),
            },
            Err(error) if unwinds(&error) || error.is_own_limit() => return Err(error),
            Err(error) => error,
        };
        let failed = Arc::new(FailedExpansion {
            error,
            raised: AtomicBool::new(false),
        });
        // CLIPS lowers the flags of an earlier error here, and only an evaluation of the
        // argument raises them again.
        engine.halted_by_condition = false;
        engine.failed_target = false;
        // CLIPS prints the notice here, before the call runs.
        if failed.has_notice() {
            engine.globals.push_expansion_notice(Arc::clone(&failed));
        }
        Ok(Self::Failed(failed))
    }
}

/// What stands in the place of an operand when the call runs.
pub(crate) enum Operand {
    Fields(Box<Multifield>),
    Expression(RuntimeExpr),
}

/// The expansion of the operands of one call.
#[derive(Default)]
pub(crate) struct SequenceExpansion {
    failed: Vec<Arc<FailedExpansion>>,
}

impl SequenceExpansion {
    pub(crate) fn expand<E: From<EvalError>>(
        &mut self,
        operand: &RuntimeExpr,
        evaluate: impl FnOnce(&RuntimeExpr, Option<&SourceSpan>) -> Result<Sequence, E>,
    ) -> Result<Operand, E> {
        let expression = match operand {
            RuntimeExpr::Call { args, span, .. } if is_expansion(operand) => {
                check_arity_exact("expand$", args, 1, span.as_ref())?;
                let failed = match evaluate(&args[0], span.as_ref())? {
                    Sequence::Fields(fields) => return Ok(Operand::Fields(fields)),
                    Sequence::Failed(failed) => failed,
                };
                self.failed.push(Arc::clone(&failed));
                RuntimeExpr::FailedExpansion(failed)
            }
            other => other.clone(),
        };
        Ok(Operand::Expression(expression))
    }

    /// Report the errors that the call has not raised and that have no notice.
    pub(crate) fn end_call(self, engine: &mut Engine) {
        for failed in self.failed {
            if !(failed.is_raised() || failed.has_notice() || failed.is_reported()) {
                engine
                    .action_diagnostics
                    .push(ActionError::Evaluator(failed.error.clone()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_comes_out_where_the_expansion_failed_unless_its_error_was_raised() {
        let mut engine = Engine::new(crate::EngineConfig::default());
        let fail = |engine: &mut Engine| {
            let value = Ok(Value::Integer(1));
            match Sequence::new(value, None, engine).unwrap() {
                Sequence::Failed(failed) => failed,
                Sequence::Fields(_) => panic!("an integer has no fields"),
            }
        };
        let say = |engine: &mut Engine, text: &str| {
            engine
                .globals
                .push_printout_event("t".to_owned(), text.to_owned());
        };
        fail(&mut engine);
        say(&mut engine, "a");
        fail(&mut engine).raise();
        say(&mut engine, "b");
        fail(&mut engine);
        fail(&mut engine);
        say(&mut engine, "c");
        let texts: Vec<_> = engine.globals.take_printout_events();
        let texts: Vec<_> = texts.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(
            texts,
            [NO_MULTIFIELD, "a", "b", NO_MULTIFIELD, NO_MULTIFIELD, "c"]
        );
        // The positions start again after the output has been taken.
        fail(&mut engine);
        say(&mut engine, "d");
        assert_eq!(engine.globals.take_printout_events()[1].1, "d");
        assert!(engine.globals.take_printout_events().is_empty());
    }
}
