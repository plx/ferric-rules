//! The facts that the expressions of a construct assert, once the templates are
//! known.
//!
//! **The `=` before a call in a slot.** CLIPS reads `(assert (t (v =(f))))` as the
//! slot `v` with the value of `(f)` if `t` is a template, and otherwise as an
//! ordered fact with the value that `v` returns for the arguments `=` and `(f)`.
//! The parser keeps the symbol, and it is dropped here. So is one before a field of
//! an ordered fact, which no slot can have. Wherever a list can only be a slot,
//! the parser has dropped it already.
//!
//! **Module qualifiers.** CLIPS refuses every `(assert (M::r ...))`. Ferric accepts
//! one that names a deftemplate. An ordered relation has no module, so that no
//! rule could match a fact named `M::r`.

use std::borrow::Cow;

use ferric_rules_parser::{
    check_asserted_relation, ActionExpr, FunctionCall, InterpretError, LiteralKind, Span,
};

use crate::effects::evaluated_arguments;
use crate::engine::Engine;
use crate::evaluator::COMPACT_FACT_SLOT_REF;
use crate::fact_initializer::expression_span;
use crate::loader::{LoadError, TemplateLookupError};
use crate::modules::ModuleId;

/// Why CLIPS refuses the relation of an asserted fact.
pub(crate) enum RefusedRelation {
    /// It has a module qualifier.
    Qualified,
    /// It is the name of a conditional element.
    Reserved(InterpretError),
}

impl Engine {
    /// Check the facts that `expression` asserts, and drop the `=` before each
    /// call that supplies a value of one.
    pub(crate) fn read_asserted_facts<'a>(
        &self,
        expression: &'a ActionExpr,
        module: ModuleId,
    ) -> Result<Cow<'a, ActionExpr>, LoadError> {
        let mut has_equals = false;
        let mut pending = vec![expression];
        while let Some(next) = pending.pop() {
            has_equals |= equals_sign(next).is_some();
            if let ActionExpr::FunctionCall(call) = next {
                self.check_asserted_relations(call, module)?;
                pending.extend(evaluated_arguments(self, module, call));
            } else {
                next.push_children(&mut pending);
            }
        }
        if !has_equals {
            return Ok(Cow::Borrowed(expression));
        }
        let mut owned = expression.clone();
        self.read_facts_of_body(std::iter::once(&mut owned), module)?;
        Ok(Cow::Owned(owned))
    }

    /// [`Self::read_asserted_facts`] for the body of a callable.
    pub(crate) fn read_facts_of_body<'a>(
        &self,
        expressions: impl Iterator<Item = &'a mut ActionExpr>,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        let mut pending: Vec<_> = expressions.collect();
        while let Some(expression) = pending.pop() {
            if let ActionExpr::FunctionCall(call) = expression {
                self.read_facts_of_call(call, module)?;
                self.push_evaluated_arguments(call, module, &mut pending);
            } else {
                expression.push_children_mut(&mut pending);
            }
        }
        Ok(())
    }

    /// Append what [`evaluated_arguments`] finds, to change it.
    fn push_evaluated_arguments<'a>(
        &self,
        call: &'a mut FunctionCall,
        module: ModuleId,
        pending: &mut Vec<&'a mut ActionExpr>,
    ) {
        fn push_slots<'a>(slots: &'a mut [ActionExpr], pending: &mut Vec<&'a mut ActionExpr>) {
            for slot in slots {
                match slot {
                    ActionExpr::FunctionCall(slot) => pending.extend(&mut slot.args),
                    other => pending.push(other),
                }
            }
        }
        match call.name.as_str() {
            "assert" => {
                for fact in &mut call.args {
                    let ActionExpr::FunctionCall(fact) = fact else {
                        pending.push(fact);
                        continue;
                    };
                    if self.resolve_template_id(&fact.name, module).is_ok() {
                        push_slots(&mut fact.args, pending);
                    } else {
                        pending.extend(&mut fact.args);
                    }
                }
            }
            "modify" | "duplicate" => {
                if let Some((target, slots)) = call.args.split_first_mut() {
                    pending.push(target);
                    push_slots(slots, pending);
                }
            }
            _ => pending.extend(&mut call.args),
        }
    }

    /// [`Self::read_asserted_facts`] for an action of a rule.
    pub(crate) fn read_facts_of_action(
        &self,
        call: &mut FunctionCall,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        self.read_facts_of_call(call, module)?;
        let mut arguments = Vec::new();
        self.push_evaluated_arguments(call, module, &mut arguments);
        self.read_facts_of_body(arguments.into_iter(), module)
    }

    /// Whether `name` has a module qualifier and names no visible template.
    pub(crate) fn refuses_qualifier(&self, name: &str, module: ModuleId) -> bool {
        name.contains("::") && self.resolve_template_id(name, module).is_err()
    }

    /// A relation of a fact that `expression` asserts and CLIPS refuses, if any.
    pub(crate) fn refused_relation(
        &self,
        expression: &ActionExpr,
        module: ModuleId,
    ) -> Option<RefusedRelation> {
        let mut pending = vec![expression];
        while let Some(next) = pending.pop() {
            let ActionExpr::FunctionCall(call) = next else {
                next.push_children(&mut pending);
                continue;
            };
            for fact in asserted_facts(call) {
                if let Err(error) = check_asserted_relation(&fact.name, fact.span) {
                    return Some(RefusedRelation::Reserved(error));
                }
                if self.refuses_qualifier(&fact.name, module) {
                    return Some(RefusedRelation::Qualified);
                }
            }
            pending.extend(evaluated_arguments(self, module, call));
        }
        None
    }

    /// Refuse a module qualifier on a relation that names no visible template.
    pub(crate) fn check_relation_qualifier(
        &self,
        name: &str,
        module: ModuleId,
        span: &Span,
    ) -> Result<(), LoadError> {
        if !name.contains("::") {
            return Ok(());
        }
        match self.resolve_template_id(name, module) {
            Ok(_) => Ok(()),
            Err(TemplateLookupError::Unknown) => Err(Self::compile_error_at(
                span,
                "[MODULDEF1] Illegal use of the module specifier.",
            )),
            Err(_) => self
                .resolve_template_reference(name, module)
                .map(|_| ())
                .map_err(|error| Self::compile_error_at(span, &error)),
        }
    }

    fn check_asserted_relations(
        &self,
        call: &FunctionCall,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        if call.name != "assert" {
            return Ok(());
        }
        // The parser leaves an `assert` in the fields of a fact unchecked if it can
        // only be a slot. Here it is known to be a call.
        call.args.iter().try_for_each(|fact| match fact {
            ActionExpr::FunctionCall(fact) if fact.name != COMPACT_FACT_SLOT_REF => {
                check_asserted_relation(&fact.name, fact.span).map_err(LoadError::Interpret)?;
                self.check_relation_qualifier(&fact.name, module, &fact.span)
            }
            other => Err(Self::compile_error_at(
                &expression_span(other),
                "[PRNTUTIL2] Syntax Error: Check appropriate syntax for RHS patterns: expected fact (list)",
            )),
        })
    }

    fn read_facts_of_call(
        &self,
        call: &mut FunctionCall,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        self.check_asserted_relations(call, module)?;
        if call.name != "assert" {
            return Ok(());
        }
        for fact in &mut call.args {
            let ActionExpr::FunctionCall(fact) = fact else {
                continue;
            };
            if self.resolve_template_id(&fact.name, module).is_err() {
                drop_equals(&mut fact.args)?;
                continue;
            }
            if let Some(span) = fact.args.iter().find_map(equals_sign) {
                return Err(Self::compile_error_at(
                    &span,
                    "[PRNTUTIL2] Syntax Error: Check appropriate syntax for deftemplate pattern: template facts require named slots",
                ));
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

/// The facts that `call` asserts.
fn asserted_facts(call: &FunctionCall) -> impl Iterator<Item = &FunctionCall> {
    let is_assert = call.name == "assert";
    let facts = if is_assert { &call.args[..] } else { &[] };
    facts.iter().filter_map(|fact| match fact {
        ActionExpr::FunctionCall(fact) => Some(fact),
        _ => None,
    })
}

/// Drop each `=` in the values of an ordered fact or slot. Only a call may follow
/// one.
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
