//! Runtime template registry types.
//!
//! This module defines the `RegisteredTemplate` type, which holds the runtime
//! metadata for a `deftemplate` construct after it has been registered with the
//! engine. Both `loader.rs` and `actions.rs` need access to this type.

use ferric_rules_core::{SymbolTable, Value};
use ferric_rules_parser::{ActionExpr, FunctionCall, LiteralKind, SlotType, SlotValueType};
use rustc_hash::FxHashMap as HashMap;

use crate::builtin_validation::{supplied_fields, SuppliedFields, ValueTypes};
use crate::evaluator::RuntimeExpr;
use crate::modules::ModuleId;
use crate::sequence_expansion::is_expansion;
pub(crate) use crate::slot_constraints::RuntimeSlotConstraints;

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct DynamicSlotDefault {
    pub module: ModuleId,
    pub expressions: Vec<RuntimeExpr>,
}

/// Runtime representation of a registered template.
///
/// Stores the slot names, their positional indices, and default values so that
/// fact assertions, pattern compilation, and `modify`/`duplicate` actions can
/// resolve slot names to positions and fill in defaults.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct RegisteredTemplate {
    /// The name as its declaration has it (e.g. `"person"`, `"A::person"`).
    pub name: String,
    /// Slot names in declaration order.
    pub slot_names: Vec<String>,
    /// Single-field versus multifield cardinality for each slot position.
    pub slot_types: Vec<SlotType>,
    /// Canonical primitive type union for each slot; None is unconstrained.
    pub allowed_types: Vec<Option<Vec<SlotValueType>>>,
    pub constraints: Vec<RuntimeSlotConstraints>,
    /// Slot name → positional index mapping.
    #[cfg_attr(
        feature = "serde",
        serde(with = "ferric_rules_core::serde_helpers::fx_hash_map")
    )]
    pub slot_index: HashMap<String, usize>,
    /// Default values for each slot position (`Value::Void` marks `?NONE`).
    pub defaults: Vec<Value>,
    /// A dynamic expression replaces the corresponding Void placeholder in defaults.
    pub dynamic_defaults: Vec<Option<DynamicSlotDefault>>,
}

impl RegisteredTemplate {
    /// The name without a module qualifier, which is the one that a program sees.
    pub(crate) fn local_name(&self) -> &str {
        crate::engine::Engine::template_ref_parts(&self.name).1
    }

    #[must_use]
    pub fn slot_index(&self, name: &str) -> Option<usize> {
        self.slot_index.get(name).copied()
    }

    /// Whether a slot that is not `supplied` has a static default with a fact
    /// address in it.
    pub(crate) fn defaults_to_address(&self, supplied: impl Fn(usize) -> bool) -> bool {
        let is_address = |value: &Value| matches!(value, Value::FactAddress(_));
        self.defaults.iter().enumerate().any(|(index, default)| {
            let holds_address = match default {
                Value::Multifield(fields) => fields.iter().any(is_address),
                default => is_address(default),
            };
            holds_address && self.dynamic_defaults[index].is_none() && !supplied(index)
        })
    }

    /// Resolve named slot syntax before any value expression is evaluated.
    pub fn slot_overrides<'a>(
        &self,
        overrides: &'a [ActionExpr],
    ) -> Result<Vec<(usize, &'a FunctionCall)>, String> {
        let mut seen = vec![false; self.slot_names.len()];
        overrides
            .iter()
            .map(|expression| {
                let ActionExpr::FunctionCall(call) = expression else {
                    return Err(format!(
                        "expected named slot list in template `{}`",
                        self.local_name()
                    ));
                };
                let index = self.slot_index(&call.name).ok_or_else(|| {
                    format!("[TMPLTDEF1] unknown slot `{}` in template `{}`", call.name, self.local_name())
                })?;
                if std::mem::replace(&mut seen[index], true) {
                    return Err(format!(
                        "duplicate slot `{}` in template `{}`",
                        call.name, self.local_name()
                    ));
                }
                if self.slot_types[index] == SlotType::Single && call.args.len() != 1 {
                    return Err(format!(
                        "[TMPLTDEF2] single-field slot `{}` in template `{}` requires exactly one value",
                        call.name, self.local_name()
                    ));
                }
                Ok((index, call))
            })
            .collect()
    }

    /// Definition identity relevant to an already complete, owned fact.
    #[allow(dead_code)] // Used by the coordinated owned-host-fact boundary.
    pub fn same_shape(&self, other: &Self) -> bool {
        self.name == other.name
            && self.slot_names == other.slot_names
            && self.slot_types == other.slot_types
            && self.allowed_types == other.allowed_types
            && self.constraints == other.constraints
    }

    pub fn requires_value(&self, index: usize) -> bool {
        matches!(self.defaults[index], Value::Void) && self.dynamic_defaults[index].is_none()
    }

    /// Whether an `expand$` call is part of the dynamic default of a slot. CLIPS
    /// loads the template, but refuses an `assert` that needs this default.
    pub fn defaults_to_expansion(&self, index: usize) -> bool {
        self.dynamic_defaults[index]
            .as_ref()
            .is_some_and(|default| default.expressions.iter().any(is_expansion))
    }

    /// Check the expressions that supply a slot as CLIPS does when it parses
    /// them. Only constants and declared result types are known then: a call
    /// that returns a multifield, such as `create$`, may supply any number of
    /// fields of any value. The complete value is checked again at run time.
    pub fn validate_supplied_slot(
        &self,
        index: usize,
        expressions: &[ActionExpr],
        symbols: &SymbolTable,
    ) -> Result<(), String> {
        let single = self.slot_types[index] == SlotType::Single;
        let mut minimum = 0;
        let mut complete = true;
        for expression in expressions {
            match supplied_fields(expression) {
                SuppliedFields::One(_) => minimum += 1,
                SuppliedFields::Multifield if single => {
                    return Err(self.not_scalar(index));
                }
                SuppliedFields::Multifield | SuppliedFields::Unknown => complete = false,
            }
        }
        if !single {
            self.constraints[index]
                .validate_field_count(minimum, complete)
                .map_err(|reason| self.load_constraint_error(index, &reason))?;
        }
        for expression in expressions {
            if let ActionExpr::Literal(literal) = expression {
                self.validate_literal(index, &literal.value, symbols)
                    .map_err(|error| format!("[CSTRNCHK1] {error}"))?;
            } else if let SuppliedFields::One(Some(types)) = supplied_fields(expression) {
                let allowed = self.allowed_types[index].as_ref();
                if allowed.is_some_and(|allowed| {
                    !allowed
                        .iter()
                        .any(|kind| types.intersects(ValueTypes::of_slot(*kind)))
                }) {
                    return Err(self.load_constraint_error(
                        index,
                        "function return value does not match the allowed types",
                    ));
                }
            }
        }
        Ok(())
    }

    /// [`Self::validate_supplied_slot`] for an assertion or a deffacts. CLIPS
    /// also refuses a `$?` variable there in a single-field slot; `modify` and
    /// `duplicate` read it like the `?` spelling.
    pub fn validate_asserted_slot(
        &self,
        index: usize,
        expressions: &[ActionExpr],
        symbols: &SymbolTable,
    ) -> Result<(), String> {
        let multifield = |expression: &ActionExpr| matches!(expression, ActionExpr::Variable(name, _) if name.starts_with("$?"));
        if self.slot_types[index] == SlotType::Single && expressions.iter().any(multifield) {
            return Err(self.not_scalar(index));
        }
        self.validate_supplied_slot(index, expressions, symbols)
    }

    fn not_scalar(&self, index: usize) -> String {
        format!(
            "[TMPLTDEF2] single-field slot `{}` in template `{}` requires one scalar value",
            self.slot_names[index],
            self.local_name()
        )
    }

    fn constraint_error(&self, index: usize, reason: &str) -> String {
        format!(
            "{reason} for slot `{}` in template `{}`",
            self.slot_names[index],
            self.local_name()
        )
    }

    fn load_constraint_error(&self, index: usize, reason: &str) -> String {
        format!("[CSTRNCHK1] {}", self.constraint_error(index, reason))
    }

    pub fn validate_literal(
        &self,
        index: usize,
        literal: &LiteralKind,
        symbols: &SymbolTable,
    ) -> Result<(), String> {
        self.validate_kind(index, crate::slot_constraints::literal_kind(literal))?;
        self.constraints[index]
            .validate_literal(literal, symbols)
            .map_err(|reason| self.constraint_error(index, &reason))
    }

    fn validate_kind(&self, index: usize, kind: SlotValueType) -> Result<(), String> {
        if self.allowed_types[index]
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(&kind))
        {
            return Err(format!(
                "value does not match allowed types for slot `{}` in template `{}`",
                self.slot_names[index],
                self.local_name()
            ));
        }
        Ok(())
    }

    /// Validate one field without treating it as a complete multislot value.
    pub(crate) fn validate_field(&self, index: usize, field: &Value) -> Result<(), String> {
        let Some(kind) = crate::slot_constraints::value_kind(field) else {
            if matches!(field, Value::Multifield(_)) && self.allowed_types[index].is_none() {
                return Ok(());
            }
            return Err(self.constraint_error(index, "value does not match allowed types"));
        };
        self.validate_kind(index, kind)?;
        self.constraints[index]
            .validate_field(field)
            .map_err(|reason| self.constraint_error(index, &reason))
    }

    pub fn validate_slot(&self, index: usize, value: &Value) -> Result<(), String> {
        if matches!(value, Value::Void) {
            return Err(format!(
                "slot `{}` in template `{}` requires a value because of its (default ?NONE) attribute",
                self.slot_names[index], self.local_name()
            ));
        }
        let fields = match (self.slot_types[index], value) {
            (SlotType::Single, Value::Multifield(_)) => {
                return Err(format!(
                    "single-field slot `{}` in template `{}` requires one scalar value",
                    self.slot_names[index],
                    self.local_name()
                ))
            }
            (SlotType::Single, value) => std::slice::from_ref(value),
            (SlotType::Multi, Value::Multifield(fields)) => fields.as_slice(),
            (SlotType::Multi, _) => {
                return Err(format!(
                    "multifield slot `{}` in template `{}` requires a multifield value",
                    self.slot_names[index],
                    self.local_name()
                ))
            }
        };
        if self.slot_types[index] == SlotType::Multi {
            self.constraints[index]
                .validate_cardinality(fields.len())
                .map_err(|reason| self.constraint_error(index, &reason))?;
        }
        for field in fields {
            self.validate_field(index, field)?;
        }
        Ok(())
    }

    pub fn validate_slots(&self, slots: &[Value]) -> Result<(), String> {
        if slots.len() != self.slot_names.len() {
            return Err(format!(
                "wrong number of slots for template `{}`",
                self.local_name()
            ));
        }
        for (index, value) in slots.iter().enumerate() {
            self.validate_slot(index, value)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferric_rules_parser::{interpret_action_expr, parse_sexprs, Cardinality, FileId};
    use proptest::prelude::*;

    /// Build a well-formed `RegisteredTemplate` from a list of unique slot names.
    fn make_template(name: &str, slot_names: Vec<String>) -> RegisteredTemplate {
        let slot_index: HashMap<String, usize> = slot_names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.clone(), i))
            .collect();
        let defaults = vec![Value::Void; slot_names.len()];
        RegisteredTemplate {
            name: name.to_string(),
            slot_types: vec![SlotType::Single; slot_names.len()],
            allowed_types: vec![None; slot_names.len()],
            constraints: vec![RuntimeSlotConstraints::default(); slot_names.len()],
            dynamic_defaults: vec![None; slot_names.len()],
            slot_names,
            slot_index,
            defaults,
        }
    }

    fn expressions(source: &str) -> Vec<ActionExpr> {
        let parsed = parse_sexprs(source, FileId(0));
        assert!(parsed.errors.is_empty());
        parsed
            .exprs
            .iter()
            .map(|expression| interpret_action_expr(expression).unwrap())
            .collect()
    }

    /// Which of these slot values CLIPS 6.30 accepts at load.
    fn accepted<'a>(template: &RegisteredTemplate, values: &[&'a str]) -> Vec<&'a str> {
        values
            .iter()
            .copied()
            .filter(|value| {
                template
                    .validate_supplied_slot(0, &expressions(value), &SymbolTable::new())
                    .is_ok()
            })
            .collect()
    }

    #[test]
    fn load_time_cardinality_counts_only_fields_that_clips_knows() {
        let mut template = make_template("sample", vec!["items".to_owned()]);
        template.slot_types[0] = SlotType::Multi;
        template.constraints[0].cardinality = Some(Cardinality {
            min: 2,
            max: Some(2),
        });
        assert_eq!(
            accepted(
                &template,
                &[
                    "a",
                    "a b",
                    "a b c",
                    "(+ 1 2)",
                    "(+ 1 2) (printout t x)",
                    "a b c ?x",
                    "a $?x",
                    "?x",
                    "(nth$ 1 ?x)",
                    "(user-function)",
                    "(create$ a)",
                    "(create$ a (create$ b c))",
                    "(create$ a) b c d",
                ],
            ),
            [
                "a b",
                "(+ 1 2) (printout t x)",
                "a $?x",
                "?x",
                "(nth$ 1 ?x)",
                "(user-function)",
                "(create$ a)",
                "(create$ a (create$ b c))",
            ]
        );
    }

    #[test]
    fn load_time_types_check_constants_and_declared_results() {
        let mut template = make_template("sample", vec!["items".to_owned()]);
        template.allowed_types[0] = Some(vec![SlotValueType::Integer]);
        let single = ["(create$ 1)", "(explode$ ?x)"];
        let either = [
            "1",
            "a",
            "1.5",
            "(+ 1 2)",
            "(sqrt 2)",
            "(str-cat a)",
            "(> 1 2)",
            "(printout t x)",
            "(if ?x then a)",
            "?x",
            "$?x",
        ];
        let known = [
            "1",
            "(+ 1 2)",
            "(printout t x)",
            "(if ?x then a)",
            "?x",
            "$?x",
        ];
        assert_eq!(accepted(&template, &single), [""; 0]);
        assert_eq!(accepted(&template, &either), known);
        let asserted = |template: &RegisteredTemplate| {
            template
                .validate_asserted_slot(0, &expressions("$?x"), &SymbolTable::new())
                .is_ok()
        };
        assert!(!asserted(&template));
        template.slot_types[0] = SlotType::Multi;
        assert!(asserted(&template));
        assert_eq!(accepted(&template, &single), single);
        assert_eq!(accepted(&template, &either), known);
        assert_eq!(accepted(&template, &["?x a", "(create$ a) a"]), [""; 0]);
        // CLIPS's slot check overlooks functions that return an INTEGER.
        template.allowed_types[0] = Some(vec![SlotValueType::Symbol]);
        assert_eq!(
            accepted(&template, &["(+ 1 2)", "(str-length a)"]),
            ["(str-length a)"]
        );
    }

    #[test]
    fn dynamic_default_void_placeholder_is_not_a_required_slot() {
        let mut template = make_template("sample", vec!["value".to_owned()]);
        assert!(template.requires_value(0));
        template.dynamic_defaults[0] = Some(DynamicSlotDefault {
            module: ModuleId(0),
            expressions: vec![RuntimeExpr::Literal(Value::Integer(1))],
        });
        assert!(!template.requires_value(0));
    }

    #[test]
    fn complete_owned_fact_shape_includes_value_constraints() {
        let first = make_template("sample", vec!["value".to_owned()]);
        let mut second = first.clone();
        assert!(first.same_shape(&second));
        second.constraints[0].range = Some(ferric_rules_parser::NumericRange {
            min: Some(ferric_rules_parser::NumericBound::Integer(2)),
            max: None,
        });
        assert!(!first.same_shape(&second));
    }

    proptest! {
        /// `slot_index` keys always match `slot_names` entries.
        #[test]
        fn slot_index_keys_match_names(
            slots in proptest::collection::hash_set("[a-z][a-z0-9]{0,8}", 1..8)
        ) {
            let names: Vec<String> = slots.into_iter().collect();
            let tmpl = make_template("test", names.clone());
            for name in &names {
                prop_assert!(
                    tmpl.slot_index.contains_key(name),
                    "slot_index missing key: {}",
                    name
                );
            }
            prop_assert_eq!(tmpl.slot_index.len(), names.len());
        }

        /// All `slot_index` values are valid indices into `defaults`.
        #[test]
        fn slot_index_values_within_bounds(
            slots in proptest::collection::hash_set("[a-z][a-z0-9]{0,8}", 1..8)
        ) {
            let names: Vec<String> = slots.into_iter().collect();
            let tmpl = make_template("test", names);
            for (slot_name, &idx) in &tmpl.slot_index {
                prop_assert!(
                    idx < tmpl.defaults.len(),
                    "slot {} index {} out of bounds (defaults len {})",
                    slot_name, idx, tmpl.defaults.len()
                );
            }
        }

        /// `defaults` length matches `slot_names` length.
        #[test]
        fn defaults_len_matches_slots(
            slots in proptest::collection::hash_set("[a-z][a-z0-9]{0,8}", 0..10)
        ) {
            let names: Vec<String> = slots.into_iter().collect();
            let tmpl = make_template("test", names.clone());
            prop_assert_eq!(tmpl.defaults.len(), names.len());
        }

        /// `slot_index` maps each name to a unique position, and the inverse
        /// mapping back to `slot_names` is consistent.
        #[test]
        fn slot_index_inverse_consistent(
            slots in proptest::collection::hash_set("[a-z][a-z0-9]{0,8}", 1..8)
        ) {
            let names: Vec<String> = slots.into_iter().collect();
            let tmpl = make_template("test", names.clone());
            for (name, &idx) in &tmpl.slot_index {
                prop_assert_eq!(
                    &tmpl.slot_names[idx],
                    name,
                    "inverse mapping broken: slot_names[{}] = '{}', expected '{}'",
                    idx, tmpl.slot_names[idx], name
                );
            }
        }
    }
}
