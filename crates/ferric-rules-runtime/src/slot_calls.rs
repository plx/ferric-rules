//! The `=` that may introduce a call in a slot of an asserted template fact.
//!
//! CLIPS reads `(assert (t (v =(f))))` as the slot `v` with the value of `(f)` if
//! `t` is a template, and otherwise as an ordered fact with the value that `v`
//! returns for the arguments `=` and `(f)`. The parser does not know the
//! templates and keeps the symbol, so a construct drops it when it is loaded.
//! Wherever a list can only be a slot, the parser has dropped it already.

use std::borrow::Cow;

use ferric_rules_parser::{ActionExpr, FunctionCall, LiteralKind, Span};

use crate::engine::Engine;
use crate::evaluator::COMPACT_FACT_SLOT_REF;
use crate::loader::LoadError;
use crate::modules::ModuleId;

impl Engine {
    /// Drop the `=` before each call that supplies a slot, in `expression` and
    /// everything it contains.
    pub(crate) fn without_slot_equals<'a>(
        &self,
        expression: &'a ActionExpr,
        module: ModuleId,
    ) -> Result<Cow<'a, ActionExpr>, LoadError> {
        let mut pending = vec![expression];
        while let Some(next) = pending.pop() {
            if equals_sign(next).is_some() {
                let mut owned = expression.clone();
                self.drop_slot_equals(std::iter::once(&mut owned), module)?;
                return Ok(Cow::Owned(owned));
            }
            next.push_children(&mut pending);
        }
        Ok(Cow::Borrowed(expression))
    }

    /// [`Self::without_slot_equals`] for the body of a callable.
    pub(crate) fn drop_slot_equals<'a>(
        &self,
        expressions: impl Iterator<Item = &'a mut ActionExpr>,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        let mut pending: Vec<_> = expressions.collect();
        while let Some(expression) = pending.pop() {
            if let ActionExpr::FunctionCall(call) = expression {
                self.drop_asserted_equals(call, module)?;
            }
            expression.push_children_mut(&mut pending);
        }
        Ok(())
    }

    /// [`Self::without_slot_equals`] for an action of a rule.
    pub(crate) fn drop_action_equals(
        &self,
        call: &mut FunctionCall,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        self.drop_asserted_equals(call, module)?;
        self.drop_slot_equals(call.args.iter_mut(), module)
    }

    fn drop_asserted_equals(
        &self,
        call: &mut FunctionCall,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        if call.name != "assert" {
            return Ok(());
        }
        for fact in &mut call.args {
            let ActionExpr::FunctionCall(fact) = fact else {
                continue;
            };
            if self.resolve_template_id(&fact.name, module).is_err() {
                continue;
            }
            for slot in &mut fact.args {
                if let ActionExpr::FunctionCall(slot) = slot {
                    drop_equals(&mut slot.args)?;
                }
            }
        }
        Ok(())
    }
}

/// Drop each `=` in the values of a slot. Only a call may follow one.
fn drop_equals(values: &mut Vec<ActionExpr>) -> Result<(), LoadError> {
    let misplaced = values.iter().enumerate().find_map(|(index, value)| {
        let span = equals_sign(value)?;
        (!values.get(index + 1).is_some_and(is_call)).then_some(span)
    });
    if let Some(span) = misplaced {
        return Err(Engine::compile_error_at(
            &span,
            "[PRNTUTIL2] Syntax Error: Check appropriate syntax for function calls: `=` in a slot must introduce one",
        ));
    }
    values.retain(|value| equals_sign(value).is_none());
    Ok(())
}

/// The location of an expression that is the symbol `=`.
fn equals_sign(expression: &ActionExpr) -> Option<Span> {
    match expression {
        ActionExpr::Literal(literal) => {
            matches!(&literal.value, LiteralKind::Symbol(symbol) if symbol == "=")
                .then_some(literal.span)
        }
        _ => None,
    }
}

/// Whether the source of an expression is a call or a special form.
fn is_call(expression: &ActionExpr) -> bool {
    match expression {
        ActionExpr::Literal(_) | ActionExpr::Variable(..) | ActionExpr::GlobalVariable(..) => false,
        ActionExpr::FunctionCall(call) => call.name != COMPACT_FACT_SLOT_REF,
        _ => true,
    }
}
