//! Names that a deffunction, defgeneric or defmethod may take.
//!
//! CLIPS 6.30 does not let a deffunction replace a construct type or a system
//! function, and lets methods overload only some system functions.

use ferric_rules_parser::Span;

use crate::loader::LoadError;
use crate::modules::ModuleId;
use crate::Engine;

/// A construct type of CLIPS 6.30, including those Ferric does not implement.
fn is_construct_type(name: &str) -> bool {
    matches!(
        name,
        "defrule"
            | "deftemplate"
            | "deffacts"
            | "deffunction"
            | "defglobal"
            | "defmodule"
            | "defgeneric"
            | "defmethod"
            | "defclass"
            | "definstances"
            | "defmessage-handler"
    )
}

/// A function that Ferric adds to those of CLIPS 6.30. CLIPS programs define
/// their own under these names, so a visible user definition replaces it.
pub(crate) fn is_extension(name: &str) -> bool {
    matches!(name, "atan2" | "ceiling" | "floor" | "println")
}

/// A CLIPS 6.30 system function that Ferric implements. A deffunction may still
/// take the name of any other, such as `get-current-module`: CLIPS rejects it,
/// but here it can supply the missing function.
fn is_system_function(name: &str) -> bool {
    (name == "call-next-method"
        || crate::evaluator::is_builtin_callable(name)
        || Engine::is_rule_action_builtin(name))
        && name != crate::evaluator::COMPACT_FACT_SLOT_REF
        && !is_extension(name)
}

/// Whether CLIPS lets methods extend the system function `name`.
fn is_overloadable(name: &str) -> bool {
    !matches!(
        name,
        "any-factp"
            | "assert"
            | "bind"
            | "break"
            | "call-next-method"
            | "call-specific-method"
            | "delayed-do-for-all-facts"
            | "do-for-all-facts"
            | "do-for-fact"
            | "duplicate"
            | "expand$"
            | "find-all-facts"
            | "find-fact"
            | "foreach"
            | "if"
            | "loop-for-count"
            | "modify"
            | "next-methodp"
            | "override-next-method"
            | "progn"
            | "progn$"
            | "return"
            | "switch"
            | "while"
    )
}

pub(crate) fn validate_deffunction_name(name: &str, span: &Span) -> Result<(), LoadError> {
    let detail = if is_construct_type(name) {
        "[DFFNXPSR1] Deffunctions are not allowed to replace constructs"
    } else if is_system_function(name) {
        "[DFFNXPSR2] Deffunctions are not allowed to replace external functions"
    } else {
        return Ok(());
    };
    Err(Engine::compile_error_at(
        span,
        &format!("{detail}: `{name}`"),
    ))
}

pub(crate) fn validate_defgeneric_name(name: &str, span: &Span) -> Result<(), LoadError> {
    let detail = if is_construct_type(name) {
        format!("[GENRCPSR3] Defgenerics are not allowed to replace constructs: `{name}`")
    } else if is_system_function(name) && !is_overloadable(name) {
        format!("[GENRCPSR16] The system function {name} cannot be overloaded")
    } else {
        return Ok(());
    };
    Err(Engine::compile_error_at(span, &detail))
}

/// A method can only extend a generic function of its own. CLIPS would run one
/// on an overloadable system function, where Ferric would silently ignore it.
pub(crate) fn validate_defmethod_name(name: &str, span: &Span) -> Result<(), LoadError> {
    validate_defgeneric_name(name, span)?;
    if is_system_function(name) {
        return Err(Engine::compile_error_at(
            span,
            &format!("defining methods for the system function `{name}` is not supported"),
        ));
    }
    Ok(())
}

impl Engine {
    /// Whether `name`, called from `module`, is an extension that a visible
    /// deffunction or defgeneric replaces.
    pub(crate) fn replaces_extension(&self, module: ModuleId, name: &str) -> bool {
        is_extension(name) && {
            let visible = |owners: Vec<ModuleId>, construct| {
                owners.into_iter().any(|owner| {
                    self.module_registry
                        .is_construct_visible(module, owner, construct, name)
                })
            };
            visible(self.functions.modules_for_name(name), "deffunction")
                || visible(self.generics.modules_for_name(name), "defgeneric")
        }
    }

    /// Check a call's arguments against the built-in it names, if it names one.
    pub(crate) fn validate_builtin_call(
        &self,
        call: &ferric_rules_parser::FunctionCall,
        module: ModuleId,
    ) -> Result<(), LoadError> {
        if self.replaces_extension(module, &call.name) {
            return Ok(());
        }
        crate::builtin_validation::validate_call(call)
            .map_err(|message| Self::compile_error_at(&call.span, &message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_and_overloads_name_functions_that_exist() {
        for name in ["atan2", "ceiling", "floor", "println"] {
            assert!(is_extension(name) && !is_system_function(name), "{name}");
        }
        for name in [
            "+",
            "call-next-method",
            "do-for-fact",
            "if",
            "progn$",
            "time",
            "undeffacts",
        ] {
            assert!(is_system_function(name), "{name}");
        }
        for name in ["get-current-module", "my-function", "else", "defrule"] {
            assert!(!is_system_function(name), "{name}");
        }
    }
}
