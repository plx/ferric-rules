//! What CLIPS checks of each pattern of a rule by itself when it loads the rule:
//! the name of its relation, and whether the constraints of a field agree.

use std::collections::HashSet;

use ferric_rules_core::Value;
use ferric_rules_parser::{
    Constraint, LiteralKind, Pattern, RuleConstruct, SlotType, SlotValueType,
};

use crate::builtin_validation::{expression_types, ValueTypes};
use crate::engine::Engine;
use crate::loader::LoadError;
use crate::modules::ModuleId;
use crate::slot_constraints::{literal_equals_value, literal_kind};
use crate::templates::RegisteredTemplate;

/// Check every pattern of `rule`, before anything else looks at its variables.
pub(crate) fn validate_patterns(
    engine: &Engine,
    module: ModuleId,
    rule: &RuleConstruct,
) -> Result<(), LoadError> {
    let check_field = |field: &Constraint| {
        if mixes_single_and_multifield(engine, module, field)? {
            return Err(Engine::compile_error_at(
                &field.span(),
                "[PATTERN2] Single and multifield constraints cannot be mixed in a field constraint",
            ));
        }
        Ok(())
    };
    let mut pending: Vec<_> = rule.patterns.iter().rev().collect();
    while let Some(pattern) = pending.pop() {
        match pattern {
            Pattern::Ordered(pattern) => {
                let has_fields = !pattern.constraints.is_empty();
                engine.check_relation(&pattern.relation, has_fields, module, &pattern.span)?;
                pattern.constraints.iter().try_for_each(check_field)?;
            }
            Pattern::Template(pattern) => {
                engine.check_relation(&pattern.template, true, module, &pattern.span)?;
                let slots = pattern.slot_constraints.iter();
                slots
                    .flat_map(|slot| &slot.constraints)
                    .try_for_each(check_field)?;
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

/// Refuse `rule` if the constraints of a field leave it no value. `rule` is one of
/// the rules that the branches of its `or` conditions make, because CLIPS looks at
/// each of them by itself.
pub(crate) fn validate_constraints(
    engine: &Engine,
    module: ModuleId,
    rule: &RuleConstruct,
) -> Result<(), LoadError> {
    ConstraintChecks {
        engine,
        module,
        multifields: HashSet::new(),
        bound: Vec::new(),
    }
    .patterns(&rule.patterns)
}

struct ConstraintChecks<'a> {
    engine: &'a Engine,
    module: ModuleId,
    /// The `$?` variables in scope that a multislot has bound.
    multifields: HashSet<&'a str>,
    /// The same variables, in the order in which they were bound.
    bound: Vec<&'a str>,
}

impl<'a> ConstraintChecks<'a> {
    fn patterns(&mut self, patterns: &'a [Pattern]) -> Result<(), LoadError> {
        patterns
            .iter()
            .try_for_each(|pattern| self.pattern(pattern))
    }

    /// Check conditions whose variables no other condition sees.
    fn local_patterns(&mut self, patterns: &'a [Pattern]) -> Result<(), LoadError> {
        let outer = self.bound.len();
        self.patterns(patterns)?;
        for name in self.bound.drain(outer..) {
            self.multifields.remove(name);
        }
        Ok(())
    }

    fn pattern(&mut self, pattern: &'a Pattern) -> Result<(), LoadError> {
        match pattern {
            Pattern::Ordered(pattern) => pattern
                .constraints
                .iter()
                .try_for_each(|field| self.field(field, None)),
            Pattern::Template(pattern) => {
                let engine = self.engine;
                let template = engine.resolve_template_id(&pattern.template, self.module);
                let template = template.ok().map(|id| engine.template_defs[id].as_ref());
                for slot in &pattern.slot_constraints {
                    let declared = template.and_then(|template| {
                        Some((template, template.slot_index(&slot.slot_name)?))
                    });
                    for field in &slot.constraints {
                        self.field(field, declared)?;
                        if let Some(name) = bound_multifield(field) {
                            if self.multifields.insert(name) {
                                self.bound.push(name);
                            }
                        }
                    }
                }
                Ok(())
            }
            Pattern::Test(..) => Ok(()),
            Pattern::Assigned { pattern, .. } => self.pattern(pattern),
            Pattern::And(children, _) | Pattern::Logical(children, _) => self.patterns(children),
            Pattern::Not(inner, _) => self.local_patterns(std::slice::from_ref(inner)),
            Pattern::Exists(children, _) | Pattern::Forall(children, _) => {
                self.local_patterns(children)
            }
            Pattern::Or(branches, _) => branches
                .iter()
                .try_for_each(|branch| self.local_patterns(std::slice::from_ref(branch))),
        }
    }

    fn field(
        &self,
        field: &Constraint,
        slot: Option<(&RegisteredTemplate, usize)>,
    ) -> Result<(), LoadError> {
        let declared = slot.map(|(template, index)| DeclaredValues {
            engine: self.engine,
            template,
            index,
        });
        // A single-field slot never holds a multifield.
        let single =
            slot.is_some_and(|(template, index)| template.slot_types[index] == SlotType::Single);
        let conflict = alternatives(field).iter().all(|terms| {
            literals_conflict(terms, declared.as_ref())
                || single && terms.iter().any(|term| self.equals_multifield(term))
        });
        if conflict {
            return Err(Engine::compile_error_at(
                &field.span(),
                "[RULECSTR1] The field has constraint conflicts which make the pattern unmatchable",
            ));
        }
        Ok(())
    }

    /// Whether CLIPS knows that a term is a multifield: the value of a variable
    /// that a multislot binds, but not one that only an ordered pattern does, or
    /// of a function that is declared as returning one.
    fn equals_multifield(&self, term: &Constraint) -> bool {
        match term {
            Constraint::MultiVariable(name, _) => self.multifields.contains(name.as_str()),
            Constraint::ReturnValue(call, _) => self
                .engine
                .interpret_expression(call, self.module)
                .is_ok_and(|call| expression_types(&call) == Some(ValueTypes::MULTIFIELD)),
            _ => false,
        }
    }
}

/// Whether a field needs both one field and a multifield, negated or not. A
/// return value counts as what its function declares, and not at all if that is
/// unknown: CLIPS reads something arbitrary for a deffunction or generic.
pub(crate) fn mixes_single_and_multifield(
    engine: &Engine,
    module: ModuleId,
    field: &Constraint,
) -> Result<bool, LoadError> {
    let (mut single, mut multiple) = (false, false);
    let mut pending = vec![field];
    while let Some(constraint) = pending.pop() {
        match constraint {
            Constraint::Literal(_) | Constraint::Variable(..) => single = true,
            Constraint::MultiVariable(..) => multiple = true,
            Constraint::ReturnValue(call, _) => {
                let call = engine
                    .interpret_expression(call, module)
                    .map_err(LoadError::Interpret)?;
                match expression_types(&call) {
                    Some(ValueTypes::MULTIFIELD) => multiple = true,
                    Some(_) => single = true,
                    None => {}
                }
            }
            Constraint::Not(inner, _) => pending.push(inner),
            Constraint::And(terms, _) | Constraint::Or(terms, _) => pending.extend(terms),
            Constraint::Wildcard(_) | Constraint::MultiWildcard(_) | Constraint::Predicate(..) => {}
        }
    }
    Ok(single && multiple)
}

/// The terms of each alternative of a field, without the variable that the field
/// binds.
fn alternatives(field: &Constraint) -> Vec<&[Constraint]> {
    fn terms(constraint: &Constraint) -> &[Constraint] {
        match constraint {
            Constraint::And(terms, _) => terms,
            other => std::slice::from_ref(other),
        }
    }
    let terms_of_field = terms(field);
    let rest = match terms_of_field {
        [Constraint::Variable(..) | Constraint::MultiVariable(..), rest @ ..] => rest,
        terms => terms,
    };
    match rest {
        [Constraint::Or(alternatives, _)] => alternatives.iter().map(terms).collect(),
        rest => vec![rest],
    }
}

/// What a slot declares about its values.
struct DeclaredValues<'a> {
    engine: &'a Engine,
    template: &'a RegisteredTemplate,
    index: usize,
}

impl DeclaredValues<'_> {
    /// The values of `kind` that the slot lists, or `None` if it allows any.
    fn listed(&self, kind: SlotValueType) -> Option<&[Value]> {
        let sets = &self.template.constraints[self.index].allowed_values;
        let set = sets.iter().find(|set| set.kind == kind)?;
        Some(&set.values)
    }

    /// Whether the slot has `allowed-values`, whose list covers every kind.
    fn lists_every_kind(&self) -> bool {
        CONSTANT_KINDS
            .iter()
            .all(|&kind| self.listed(kind).is_some())
    }

    fn all_excluded(&self, values: &[Value], excluded: &[&LiteralKind]) -> bool {
        let symbols = &self.engine.symbol_table;
        values.iter().all(|value| {
            excluded
                .iter()
                .any(|literal| literal_equals_value(literal, value, symbols))
        })
    }

    /// Whether `excluded` leaves the slot no value. The field of a multislot can
    /// always be another multifield to CLIPS.
    fn exhausted_by(&self, excluded: &[&LiteralKind]) -> bool {
        if self.template.slot_types[self.index] == SlotType::Multi {
            return false;
        }
        let kinds = match &self.template.allowed_types[self.index] {
            _ if self.lists_every_kind() => CONSTANT_KINDS.as_slice(),
            Some(kinds) => kinds,
            None => return false,
        };
        kinds.iter().all(|&kind| {
            self.listed(kind)
                .is_some_and(|values| self.all_excluded(values, excluded))
        })
    }

    /// Whether a field that equals and excludes a literal of kind `required` still
    /// has a value to CLIPS. It does not drop the values of the other kinds from
    /// the list of an `allowed-values`, and only an empty list is a conflict.
    fn keeps_other_kinds(&self, required: SlotValueType, excluded: &[&LiteralKind]) -> bool {
        self.lists_every_kind()
            && CONSTANT_KINDS
                .iter()
                .filter(|kind| **kind != required)
                .filter_map(|kind| self.listed(*kind))
                .any(|values| !self.all_excluded(values, excluded))
    }
}

/// The kinds of the values that a literal can have.
const CONSTANT_KINDS: [SlotValueType; 5] = [
    SlotValueType::Symbol,
    SlotValueType::String,
    SlotValueType::Integer,
    SlotValueType::Float,
    SlotValueType::InstanceName,
];

/// The `$?` variable that a field starts with.
fn bound_multifield(field: &Constraint) -> Option<&str> {
    match field {
        Constraint::MultiVariable(name, _) => Some(name),
        Constraint::And(terms, _) => bound_multifield(terms.first()?),
        _ => None,
    }
}

/// Whether the literals among connected terms leave the field no value. As in
/// CLIPS, what a predicate or variable would exclude does not count.
fn literals_conflict(terms: &[Constraint], declared: Option<&DeclaredValues<'_>>) -> bool {
    let mut required: Option<&LiteralKind> = None;
    let mut excluded = Vec::new();
    for term in terms {
        match term {
            Constraint::Literal(literal) => {
                if required.is_some_and(|other| !same_literal(other, &literal.value)) {
                    return true;
                }
                required = Some(&literal.value);
            }
            Constraint::Not(inner, _) => {
                if let Constraint::Literal(literal) = inner.as_ref() {
                    excluded.push(&literal.value);
                }
            }
            _ => {}
        }
    }
    let Some(required) = required else {
        return declared.is_some_and(|declared| declared.exhausted_by(&excluded));
    };
    excluded.iter().any(|value| same_literal(required, value))
        && !declared
            .is_some_and(|declared| declared.keeps_other_kinds(literal_kind(required), &excluded))
}

/// Whether two literals are one value to CLIPS, for which `0.0` is not `-0.0`.
fn same_literal(one: &LiteralKind, other: &LiteralKind) -> bool {
    match (one, other) {
        (LiteralKind::Integer(one), LiteralKind::Integer(other)) => one == other,
        (LiteralKind::Float(one), LiteralKind::Float(other)) => one.to_bits() == other.to_bits(),
        (LiteralKind::String(one), LiteralKind::String(other))
        | (LiteralKind::Symbol(one), LiteralKind::Symbol(other))
        | (LiteralKind::InstanceName(one), LiteralKind::InstanceName(other)) => one == other,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::{Engine, EngineConfig};

    /// Load a rule with one pattern after `(go ?g $?m)`, which binds two variables.
    /// CLIPS 6.30 agrees with every verdict below, except that it reads something
    /// arbitrary for the result types of the user functions `f` and `g`.
    fn load(slot: &str, pattern: &str) -> Result<(), String> {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(&format!(
                "(deftemplate t {slot} (multislot m))
                 (deffunction f (?x) ?x)
                 (defgeneric g)
                 (defmethod g (?x) ?x)"
            ))
            .unwrap();
        engine
            .load_str(&format!("(defrule r (go ?g $?m) {pattern} =>)"))
            .map(|_| ())
            .map_err(|errors| errors[0].to_string())
    }

    fn assert_code(slot: &str, pattern: &str, code: Option<&str>) {
        match (load(slot, pattern), code) {
            (Ok(()), None) => {}
            (Err(error), Some(code)) => {
                assert!(error.contains(code), "{slot} {pattern}: {error}");
                assert!(error.contains(" at line 1, column "), "{error}");
            }
            (result, _) => panic!("{slot} {pattern}: {result:?}"),
        }
    }

    #[test]
    fn a_field_is_one_value_or_a_multifield() {
        for (field, mixed) in [
            ("$?x&1", true),
            ("$?x&~1", true),
            ("$?x&~?g", true),
            ("?x&$?m", true),
            ("?x&$?unbound", true),
            ("?x&1|$?m", true),
            ("1|=(create$ 1)", true),
            ("?x&=(create$ 1)", true),
            ("?x&~=(first$ ?m)", true),
            ("$?x&=(+ 1 2)", true),
            ("$?x&:(> 1 0)&=(length$ ?x)", true),
            ("=(+ 1 2)|=(rest$ ?m)", true),
            ("?x&=(find-all-facts ((?f t)) TRUE)", true),
            ("$?x&=(any-factp ((?f t)) TRUE)", true),
            ("$?x&~$?m", false),
            ("$?x&:(> (length$ ?x) 0)", false),
            ("$?x&=(create$ 1)", false),
            ("$?x&=(f 1)|=(g 1)", false),
            ("?x&=(f 1)|=(g 1)", false),
            ("$?x&=(nth$ 1 ?m)", false),
            ("?x&=(nth$ 1 ?m)", false),
            ("$?x&=(if TRUE then 1 else 2)", false),
            ("$?x&=(progn 1)", false),
            ("$?x&=(eval \"1\")", false),
            ("?x&=(+ 1 2)&~?g", false),
        ] {
            let code = mixed.then_some("[PATTERN2]");
            for pattern in [
                format!("(r {field})"),
                format!("(r ? {field} $?)"),
                format!("(t (m a {field}))"),
                format!("(not (r {field}))"),
                format!("(exists (r {field}) (r 1))"),
                format!("(or (r 1) (r {field}))"),
                format!("?a <- (r {field})"),
            ] {
                assert_code("(slot s)", &pattern, code);
            }
        }
        for field in ["?x&$?m", "1&~$?m", "?x&=(create$ 1)"] {
            assert_code("(slot s)", &format!("(t (s {field}))"), Some("[PATTERN2]"));
        }
    }

    #[test]
    fn literals_that_leave_no_value_reject_the_pattern() {
        const ANY: &str = "(slot s)";
        const TWO: &str = "(slot s (type SYMBOL) (allowed-symbols a b))";
        for (slot, field, conflict) in [
            (ANY, "1&2", true),
            (ANY, "1&1.0", true),
            (ANY, "0.0&-0.0", true),
            (ANY, "a&\"a\"", true),
            (ANY, "a&[a]", true),
            (ANY, "a&~a", true),
            (ANY, "~a&a", true),
            (ANY, "?x&1&~1", true),
            (ANY, "?x&:(> 1 0)&a&~=(f 1)&b", true),
            (ANY, "1&2|1&3", true),
            (ANY, "?x&1&2|a&~a", true),
            (ANY, "a&b|c", false),
            (ANY, "c|a&b", false),
            (ANY, "1&2|?g", false),
            (ANY, "1&2|~1", false),
            (ANY, "1&1", false),
            (ANY, "-0.0&~0.0", false),
            (ANY, "1&~1.0", false),
            (ANY, "~1&~1", false),
            (ANY, "~a&~b", false),
            (ANY, "?x&:(integerp ?x)&a", false),
            (ANY, "?x&?g&~?x", false),
            (TWO, "~a&~b", true),
            (TWO, "?x&~b&~a", true),
            (TWO, "~a&~b|a&~a", true),
            (TWO, "~a&~b|a", false),
            (TWO, "~a", false),
            (TWO, "~a&:(neq ?g b)", false),
            // The slot takes values of other types.
            ("(slot s (allowed-symbols a b))", "~a&~b", false),
            ("(slot s (type SYMBOL) (allowed-symbols a))", "~a", true),
            ("(slot s (allowed-values a))", "~a", true),
            ("(slot s (allowed-values a 1))", "~a", false),
            ("(slot s (allowed-values a 1))", "~a&~1", true),
            // CLIPS overlooks these.
            ("(slot s (allowed-values a 1))", "a&~a", false),
            ("(slot s (allowed-values a 1))", "a&~a&~1", true),
            (
                "(multislot s (type SYMBOL) (allowed-symbols a))",
                "~a",
                false,
            ),
            (
                "(multislot s (type SYMBOL) (allowed-symbols a))",
                "a&~a",
                true,
            ),
        ] {
            let code = conflict.then_some("[RULECSTR1]");
            assert_code(slot, &format!("(t (s {field}))"), code);
            assert_code(slot, &format!("(not (t (s {field})))"), code);
            if slot == ANY {
                assert_code(slot, &format!("(r 1 {field} $?)"), code);
                assert_code(slot, &format!("(t (m $? {field}))"), code);
                assert_code(slot, &format!("(forall (r) (r {field}))"), code);
            }
        }
    }

    /// A multislot binds `$?m` in `BIND`, and a single-valued slot has to equal it in
    /// `USE`, which is a conflict only if it sees that `$?m`. CLIPS 6.30 agrees with
    /// every verdict.
    #[test]
    fn a_multifield_is_known_only_where_its_variable_is_in_scope() {
        const BIND: &str = "(t (m $?m))";
        const USE: &str = "(t (s :(eq 1 1)&$?m))";
        for (conditions, conflict) in [
            ("BIND USE", true),
            ("USE BIND", false),
            ("BIND (not USE)", true),
            ("BIND (or (r 1) (not (and (r 2) USE)))", true),
            ("(and (r 1) (and BIND (r 2))) USE", true),
            // Each branch of an `or` makes a rule of its own.
            ("(or BIND USE)", false),
            ("(or USE BIND)", false),
            ("(or BIND (r 1)) USE", true),
            ("(or (r 1) BIND) USE", true),
            ("(or BIND (and (r $?m) USE))", false),
            ("(exists (or BIND USE))", false),
            ("(or (r 1) (not (or BIND (r 2)))) USE", false),
            (
                "(r $?z) (or BIND (t (m $?z))) (t (s :(eq 1 1)&$?m|:(eq 1 1)&$?z))",
                false,
            ),
            (
                "(r $?z) BIND (or (r 1) (t (m $?z))) (t (s :(eq 1 1)&$?m|:(eq 1 1)&$?z))",
                true,
            ),
            // The variables of these are local to them.
            ("(not BIND) USE", false),
            ("(not (not BIND)) USE", false),
            ("(exists BIND) USE", false),
            ("(exists BIND (r 1)) USE", false),
            ("(forall (r $?m) BIND) USE", false),
            ("(not (and BIND (r 1))) USE", false),
            ("(not (and (r 1) (exists BIND) USE))", false),
            ("(not (and BIND USE))", true),
            ("(exists BIND USE)", true),
            ("(forall BIND USE)", true),
            ("(forall (r $?m) BIND USE)", true),
            ("(not (and (or (r 1) BIND) (r 2 $?m) USE))", true),
            ("(not (t (m $?m) (s :(eq 1 1)&$?m)))", true),
        ] {
            let conditions = conditions.replace("BIND", BIND).replace("USE", USE);
            assert_code("(slot s)", &conditions, conflict.then_some("[RULECSTR1]"));
        }
    }
}
