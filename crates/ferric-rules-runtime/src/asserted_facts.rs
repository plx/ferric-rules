//! What CLIPS checks of the facts that the expressions of a construct assert.
//!
//! **Relations.** CLIPS refuses every module qualifier there. Ferric accepts one
//! that names a deftemplate, but none for an ordered relation, which is always the
//! one that the module of the construct sees.
//!
//! The relation `initial-fact` of MAIN is a deftemplate without slots in CLIPS.
//! Ferric keeps it as an ordered relation, but accepts no field either.
//!
//! **The `=` before a value.** It introduces a call. The parser has dropped it if
//! a call follows. One that is left in the fact of a template stands where only a
//! slot can, or before something else than a call.

use ferric_rules_core::TemplateId;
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

    /// [`Self::check_asserted_facts`] for several expressions.
    fn check_facts_of_body<'a>(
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
            ("assert", facts) => facts.iter().try_for_each(|fact| {
                let ActionExpr::FunctionCall(fact) = fact else {
                    return Ok(());
                };
                self.check_relation(&fact.name, !fact.args.is_empty(), module, &fact.span)?;
                match self.resolve_template_id(&fact.name, module) {
                    Ok(_) => check_slots(&fact.args),
                    Err(_) => Ok(()),
                }
            }),
            ("modify" | "duplicate", [_, slots @ ..]) => check_slots(slots),
            _ => Ok(()),
        }
    }

    /// Whether `name` is the built-in `initial-fact` in `module`. A module that
    /// does not import it can have an ordered relation of that name.
    pub(crate) fn is_initial_fact(&self, name: &str, module: ModuleId) -> bool {
        name == "initial-fact"
            && self.module_registry.is_construct_visible(
                module,
                self.module_registry.main_module_id(),
                "deftemplate",
                name,
            )
    }

    /// Refuse the relation of a fact or pattern if it has a module qualifier and
    /// names no visible template, or has fields and is `initial-fact`.
    pub(crate) fn check_relation(
        &self,
        name: &str,
        has_fields: bool,
        module: ModuleId,
        span: &Span,
    ) -> Result<(), LoadError> {
        if has_fields && self.is_initial_fact(name, module) {
            return Err(Self::compile_error_at(
                span,
                "[PRNTUTIL2] Syntax Error: Check appropriate syntax for deftemplate pattern: initial-fact has no slots",
            ));
        }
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

    /// The deftemplate of a fact that is asserted in `module`, or `None` for an
    /// ordered fact. As in CLIPS, a deftemplate that the module does not see
    /// leaves the name free for a relation.
    pub(crate) fn asserted_template(
        &self,
        name: &str,
        module: ModuleId,
    ) -> Result<Option<TemplateId>, TemplateLookupError> {
        match self.resolve_template_id(name, module) {
            Ok(id) => Ok(Some(id)),
            Err(TemplateLookupError::Unknown) => Ok(None),
            Err(TemplateLookupError::NotVisible) if !name.contains("::") => Ok(None),
            Err(error) => Err(error),
        }
    }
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
