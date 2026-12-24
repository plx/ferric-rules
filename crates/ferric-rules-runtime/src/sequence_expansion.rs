//! The `expand$` calls among the operands of a call, which run before it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ferric_rules_core::{Multifield, Value};

use crate::effects::unwinds;
use crate::evaluator::{check_arity_exact, generic_value_type_name, EvalError, RuntimeExpr};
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
    /// How much output was queued before the failure.
    output: usize,
}

impl FailedExpansion {
    pub(crate) fn raise(&self) -> EvalError {
        self.raised.store(true, Ordering::Relaxed);
        self.error.clone()
    }
}

/// The value of what an `expand$` call expands.
pub(crate) struct Sequence {
    value: Result<Value, EvalError>,
    output: usize,
}

impl Sequence {
    /// A control signal, a limit of the engine or a halt ends the evaluation at once.
    pub(crate) fn new(value: Result<Value, EvalError>, engine: &Engine) -> Result<Self, EvalError> {
        match value {
            Err(error)
                if unwinds(&error)
                    || error.is_own_limit()
                    || matches!(error, EvalError::HaltedByCondition) =>
            {
                Err(error)
            }
            value => Ok(Self {
                value,
                output: engine.globals.queued_output(),
            }),
        }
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
        evaluate: impl FnOnce(&RuntimeExpr) -> Result<Sequence, E>,
    ) -> Result<Operand, E> {
        let expression = match operand {
            RuntimeExpr::Call { args, span, .. } if is_expansion(operand) => {
                check_arity_exact("expand$", args, 1, span.as_ref())?;
                let Sequence { value, output } = evaluate(&args[0])?;
                let error = match value {
                    Ok(Value::Multifield(fields)) => return Ok(Operand::Fields(fields)),
                    Ok(value) => EvalError::TypeError {
                        function: "expand$".into(),
                        expected: "MULTIFIELD".into(),
                        actual: generic_value_type_name(&value).into(),
                        span: span.clone(),
                    },
                    Err(error) => error,
                };
                let failed = Arc::new(FailedExpansion {
                    error,
                    raised: AtomicBool::new(false),
                    output,
                });
                self.failed.push(Arc::clone(&failed));
                RuntimeExpr::FailedExpansion(failed)
            }
            other => other.clone(),
        };
        Ok(Operand::Expression(expression))
    }

    /// Report the failures that the call has not raised. CLIPS prints them where
    /// they happen, before the output of the call.
    pub(crate) fn end_call(self, engine: &mut Engine) {
        let mut inserted = 0;
        for failed in self.failed {
            if failed.raised.load(Ordering::Relaxed) {
                continue;
            }
            match &failed.error {
                EvalError::TypeError { function, .. } if function == "expand$" => {
                    engine.globals.insert_printout_event(
                        failed.output + inserted,
                        "werror".into(),
                        "[ARGACCES5] Function expand$ expected argument #1 to be of type multifield\n"
                            .into(),
                    );
                    inserted += 1;
                }
                error => engine
                    .action_diagnostics
                    .push(ActionError::Evaluator(error.clone())),
            }
        }
    }
}
