//! What CLIPS checks of the facts that the expressions of a construct assert.
//!
//! **Module qualifiers.** CLIPS refuses every `(assert (M::r ...))`. Ferric accepts
//! one that names a deftemplate. An ordered relation has no module, so that no
//! rule could match a fact named `M::r`.
//!
//! **The `=` before a value.** It introduces a call. The parser has dropped it if
//! a call follows. One that is left in the fact of a template stands where only a
//! slot can, or before something else than a call.

use ferric_rules_parser::{ActionExpr, FunctionCall, LiteralKind, Span};

use crate::effects::evaluated_arguments;
use crate::engine::Engine;
use crate::loader::{LoadError, TemplateLookupError};
use crate::modules::ModuleId;

impl Engine {
    /// Check the facts that `expression` asserts.
    pub(crate) fn check_asserted_facts(
        &self,
        expression: &ActionExpr,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        self.check_facts_of_body(std::iter::once(expression), module)
    }

    /// [`Self::check_asserted_facts`] for the body of a callable.
    pub(crate) fn check_facts_of_body<'a>(
        &self,
        expressions: impl Iterator<Item = &'a ActionExpr>,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        let mut pending: Vec<_> = expressions.collect();
        while let Some(next) = pending.pop() {
            if let ActionExpr::FunctionCall(call) = next {
                self.check_facts_of_call(call, module)?;
                pending.extend(evaluated_arguments(self, module, call));
            } else {
                next.push_children(&mut pending);
            }
        }
        Ok(())
    }

    /// [`Self::check_asserted_facts`] for an action of a rule.
    pub(crate) fn check_facts_of_action(
        &self,
        call: &FunctionCall,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        self.check_facts_of_call(call, module)?;
        let arguments = evaluated_arguments(self, module, call);
        self.check_facts_of_body(arguments.into_iter(), module)
    }

    fn check_facts_of_call(&self, call: &FunctionCall, module: ModuleId) -> Result<(), LoadError> {
        match (call.name.as_str(), &call.args[..]) {
            ("assert", _) => asserted_facts(call).try_for_each(|fact| {
                self.check_relation_qualifier(&fact.name, module, &fact.span)?;
                match self.resolve_template_id(&fact.name, module) {
                    Ok(_) => check_slots(&fact.args),
                    Err(_) => Ok(()),
                }
            }),
            ("modify" | "duplicate", [_, slots @ ..]) => check_slots(slots),
            _ => Ok(()),
        }
    }

    /// Whether `name` has a module qualifier and names no visible template.
    pub(crate) fn refuses_qualifier(&self, name: &str, module: ModuleId) -> bool {
        name.contains("::") && self.resolve_template_id(name, module).is_err()
    }

    /// Whether `expression` asserts a fact of a relation that
    /// [`Self::refuses_qualifier`] refuses.
    pub(crate) fn asserts_refused_qualifier(
        &self,
        expression: &ActionExpr,
        module: ModuleId,
    ) -> bool {
        let mut pending = vec![expression];
        while let Some(next) = pending.pop() {
            if let ActionExpr::FunctionCall(call) = next {
                if asserted_facts(call).any(|fact| self.refuses_qualifier(&fact.name, module)) {
                    return true;
                }
                pending.extend(evaluated_arguments(self, module, call));
            } else {
                next.push_children(&mut pending);
            }
        }
        false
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

/// Refuse a `=` among the slots of a fact or left in the values of one.
fn check_slots(slots: &[ActionExpr]) -> Result<(), LoadError> {
    let refuse = |span: Span, reason| {
        let message = format!("[PRNTUTIL2] Syntax Error: Check appropriate syntax for {reason}");
        Err(Engine::compile_error_at(&span, &message))
    };
    for slot in slots {
        if let Some(span) = equals_sign(slot) {
            return refuse(
                span,
                "deftemplate pattern: `=` introduces a value, not a slot",
            );
        }
        let ActionExpr::FunctionCall(slot) = slot else {
            continue;
        };
        if let Some(span) = misplaced_equals(&slot.args) {
            return refuse(span, "function calls: `=` in a slot must introduce one");
        }
    }
    Ok(())
}

/// The location of the first `=` left in the values of a slot.
pub(crate) fn misplaced_equals(values: &[ActionExpr]) -> Option<Span> {
    values.iter().find_map(equals_sign)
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
