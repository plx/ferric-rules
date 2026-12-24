//! Where a source pattern belongs in CLIPS's pattern network.
//!
//! CLIPS 6.30 turns each field constraint into the expression that its pattern
//! network evaluates and drops the fields that need none (`analysis.c`,
//! `generate.c`, `factgen.c` and `RemoveUnneededSlots` in `factbld.c`). Two
//! patterns share the nodes for which these expressions are the same. The path
//! built here repeats that for the source constraints: it decides the order in
//! which patterns match a fact, not what they match, so it follows CLIPS even
//! where CLIPS ignores part of a constraint.

use std::collections::HashMap;

use ferric_rules_core::{
    AtomKey, ExpressionKey, ExpressionToken, FieldAccess, PatternNodeKey, PatternPath, Symbol,
};
use ferric_rules_parser::{Atom, Constraint, LiteralKind, SExpr};

use crate::engine::Engine;
use crate::loader::LoadError;
use crate::matching::{function_name, global_name};
use crate::modules::ModuleId;

/// One slot of a pattern. An ordered pattern is a single multifield slot.
pub(crate) struct PatternSlot<'a> {
    pub(crate) index: usize,
    pub(crate) multifield: bool,
    pub(crate) constraints: &'a [Constraint],
}

/// What the pattern network tests on one field.
enum FieldTests {
    Nothing,
    Expression(ExpressionKey),
    /// A constant that CLIPS finds by hashing the field. It then ignores any
    /// other constraint on the field.
    Lookup {
        field: ExpressionKey,
        constant: ExpressionKey,
    },
}

/// Where a connected constraint is tested.
enum ConstraintTest {
    Nowhere,
    Pattern(ExpressionKey),
    /// With the partial match of the earlier patterns that it refers to.
    Join,
}

/// A constraint's place in its slot.
#[derive(Clone, Copy)]
struct Field {
    slot: usize,
    /// From 1, or 0 for a single-field slot.
    number: usize,
    /// How CLIPS reads the value that the constraint matches.
    access: FieldAccess,
}

struct PathBuilder<'e> {
    engine: &'e mut Engine,
    module: ModuleId,
    /// The latest field to bind each variable of the pattern.
    bound: HashMap<String, FieldAccess>,
    path: PatternPath,
}

impl Engine {
    /// Build the path of a pattern from its slots in source order.
    pub(crate) fn pattern_path(
        &mut self,
        slots: &[PatternSlot<'_>],
        ordered: bool,
    ) -> Result<PatternPath, LoadError> {
        let module = self.module_registry.current_module();
        let mut builder = PathBuilder {
            engine: self,
            module,
            bound: HashMap::new(),
            path: PatternPath {
                nodes: Vec::new(),
                variables: Vec::new(),
                shared: true,
            },
        };
        let mut nodes_before_last_multislot = 0;
        for slot in slots {
            if slot.multifield {
                nodes_before_last_multislot = builder.path.nodes.len();
            }
            builder.slot(slot)?;
        }
        // An empty multislot makes CLIPS analyse the single-field slots after
        // it twice. The second time, a variable is compared with itself.
        if let Some(last) = slots.iter().rposition(|slot| slot.multifield) {
            if slots[last].constraints.is_empty() {
                builder.path.nodes.truncate(nodes_before_last_multislot + 1);
                for slot in &slots[last + 1..] {
                    builder.slot(slot)?;
                }
            }
        }
        let mut path = builder.path;
        path.shared = !(ordered && path.nodes.is_empty());
        Ok(path)
    }
}

impl PathBuilder<'_> {
    fn slot(&mut self, slot: &PatternSlot<'_>) -> Result<(), LoadError> {
        let index = slot.index;
        if !slot.multifield {
            let field = Field {
                slot: index,
                number: 0,
                access: FieldAccess::Slot(index),
            };
            if let Some(constraint) = slot.constraints.first() {
                let tests = self.field_tests(constraint, field)?;
                self.push(field, None, tests, None);
            }
            return Ok(());
        }

        let field_count = |minimum, exact| {
            ExpressionKey::new(ExpressionToken::FieldCount {
                slot: index,
                minimum,
                exact,
            })
        };
        let first_node = self.path.nodes.len();
        let multifields = slot
            .constraints
            .iter()
            .filter(|constraint| Engine::constraint_is_multifield(constraint))
            .count();
        let singles = slot.constraints.len() - multifields;
        let (mut multifields_before, mut singles_before) = (0, 0);
        for (position, constraint) in slot.constraints.iter().enumerate() {
            let is_multifield = Engine::constraint_is_multifield(constraint);
            let multifields_after = multifields - multifields_before - usize::from(is_multifield);
            let singles_after = singles - singles_before - usize::from(!is_multifield);
            let others = multifields_before + multifields_after > 0;

            let number = position + 1;
            // A field at a fixed distance from one end needs no capture.
            let from_start = multifields_before == 0;
            let from_end = multifields_after == 0;
            let fixed = if is_multifield {
                from_start && from_end
            } else {
                from_start || (from_end && multifields_before == 1)
            };
            let access = if fixed {
                FieldAccess::Offset {
                    slot: index,
                    begin: from_start.then_some(singles_before),
                    end: (is_multifield || !from_start).then_some(singles_after),
                }
            } else {
                FieldAccess::Constraint {
                    slot: index,
                    field: number,
                }
            };
            let field = Field {
                slot: index,
                number,
                access,
            };

            let tests = self.field_tests(constraint, field)?;
            // The first field checks that the slot has enough fields.
            let minimum = singles_after + usize::from(!is_multifield);
            let length = (position == 0 && minimum > 0)
                .then(|| field_count(minimum, !is_multifield && !others));
            // A multifield that takes whatever the single fields leave is
            // tested like a single field.
            let multifield = (is_multifield && others).then_some(singles_after);
            self.push(field, multifield, tests, length);
            if is_multifield {
                multifields_before += 1;
            } else {
                singles_before += 1;
            }
        }
        if slot.constraints.is_empty() {
            let field = Field {
                slot: index,
                number: 1,
                access: FieldAccess::Slot(index),
            };
            self.push(field, None, FieldTests::Nothing, Some(field_count(0, true)));
        } else if let Some(last) = self.path.nodes[first_node..].last().map(|node| node.field) {
            for node in &mut self.path.nodes[first_node..] {
                node.ends_slot = node.field == last;
            }
        }
        Ok(())
    }

    /// Add the nodes of one field. There are none if every fact passes, unless
    /// it is a multifield whose length other fields depend on.
    fn push(
        &mut self,
        field: Field,
        multifield: Option<usize>,
        tests: FieldTests,
        length: Option<ExpressionKey>,
    ) {
        let mut node = |tests| {
            self.path.nodes.push(PatternNodeKey {
                slot: field.slot,
                field: field.number,
                multifield,
                ends_slot: false,
                tests,
                joined: Vec::new(),
            });
        };
        match tests {
            FieldTests::Nothing => {
                if multifield.is_some() || length.is_some() {
                    node(length.into_iter().collect());
                }
            }
            FieldTests::Expression(test) => {
                node(vec![match length {
                    Some(length) => length.and(test),
                    None => test,
                }]);
            }
            FieldTests::Lookup { field, constant } => {
                node(std::iter::once(field).chain(length).collect());
                node(vec![constant]);
            }
        }
    }

    fn field_tests(
        &mut self,
        constraint: &Constraint,
        field: Field,
    ) -> Result<FieldTests, LoadError> {
        // Only a variable that starts the field binds it; the constraints that
        // it is connected to then refer to this field.
        let variable = |constraint: &Constraint| match constraint {
            Constraint::Variable(name, _) | Constraint::MultiVariable(name, _) => {
                Some(name.clone())
            }
            _ => None,
        };
        let parts = match constraint {
            Constraint::And(parts, _) => parts.as_slice(),
            other => std::slice::from_ref(other),
        };
        let binding = parts.first().and_then(variable);
        let parts = &parts[usize::from(binding.is_some())..];
        let previous = binding
            .as_ref()
            .and_then(|name| self.bound.insert(name.clone(), field.access));

        let alternatives: Vec<&[Constraint]> = match parts {
            [Constraint::Or(alternatives, _)] => alternatives
                .iter()
                .map(|alternative| match alternative {
                    Constraint::And(parts, _) => parts.as_slice(),
                    other => std::slice::from_ref(other),
                })
                .collect(),
            parts => vec![parts],
        };
        let single = alternatives.len() == 1;
        let mut in_pattern = true;
        let mut disjuncts = Vec::new();
        let mut constant: Option<ExpressionKey> = None;
        for conjuncts in alternatives {
            let mut test = None;
            for part in conjuncts {
                match self.constraint_test(part, field)? {
                    ConstraintTest::Nowhere => {}
                    ConstraintTest::Pattern(key) => add_conjunct(&mut test, key),
                    // Alternatives are tested together, a conjunct alone.
                    ConstraintTest::Join => in_pattern &= single,
                }
                if let Constraint::Literal(literal) = part {
                    let value = ExpressionToken::Constant(self.constant(&literal.value)?);
                    add_conjunct(&mut constant, ExpressionKey::new(value));
                }
            }
            disjuncts.extend(test);
        }
        if !in_pattern {
            disjuncts.clear();
        }
        let mut test = match disjuncts.len() {
            0 | 1 => disjuncts.pop(),
            _ => Some(ExpressionKey::call("or", disjuncts)),
        };

        if let Some(previous) = previous {
            let same = comparison(field.access, previous, false);
            test = Some(match test {
                Some(test) => same.and(test),
                None => same,
            });
        } else if let Some(name) = binding {
            let symbol = self.symbol(&name)?;
            self.path.variables.push((symbol, field.access));
        }
        Ok(match (constant.filter(|_| single), test) {
            (Some(constant), _) => FieldTests::Lookup {
                field: ExpressionKey::new(ExpressionToken::Field(field.access)),
                constant,
            },
            (None, Some(test)) => FieldTests::Expression(test),
            (None, None) => FieldTests::Nothing,
        })
    }

    fn constraint_test(
        &mut self,
        constraint: &Constraint,
        field: Field,
    ) -> Result<ConstraintTest, LoadError> {
        let (constraint, negated) = match constraint {
            Constraint::Not(inner, _) => (inner.as_ref(), true),
            other => (other, false),
        };
        let equality = if negated { "neq" } else { "eq" };
        let key = match constraint {
            Constraint::Literal(literal) => {
                let constant = self.constant(&literal.value)?;
                Some(match field.access {
                    FieldAccess::Constraint { .. } => ExpressionKey::call(
                        equality,
                        vec![
                            ExpressionKey::new(ExpressionToken::Field(field.access)),
                            ExpressionKey::new(ExpressionToken::Constant(constant)),
                        ],
                    ),
                    _ => ExpressionKey::new(ExpressionToken::FieldConstant {
                        field: field.access,
                        constant,
                        negated,
                    }),
                })
            }
            Constraint::Variable(name, _) | Constraint::MultiVariable(name, _) => self
                .bound
                .get(name)
                .map(|&other| comparison(field.access, other, negated)),
            Constraint::Predicate(expression, _) => {
                let test = self.expression(expression, &mut Vec::new())?;
                test.map(|test| {
                    if negated {
                        ExpressionKey::call("not", vec![test])
                    } else {
                        test
                    }
                })
            }
            Constraint::ReturnValue(expression, _) => {
                // CLIPS reads this field through its captures even if its
                // position is fixed.
                let access = match field.access {
                    FieldAccess::Slot(slot) => FieldAccess::Slot(slot),
                    _ => FieldAccess::Constraint {
                        slot: field.slot,
                        field: field.number,
                    },
                };
                let value = self.expression(expression, &mut Vec::new())?;
                value.map(|value| {
                    let field = ExpressionKey::new(ExpressionToken::Field(access));
                    ExpressionKey::call(equality, vec![field, value])
                })
            }
            _ => return Ok(ConstraintTest::Nowhere),
        };
        Ok(key.map_or(ConstraintTest::Join, ConstraintTest::Pattern))
    }

    /// Identify an expression, or return `None` if it refers to a variable of
    /// an earlier pattern. `locals` are the variables that the expression binds
    /// around this part of it.
    fn expression(
        &mut self,
        expression: &SExpr,
        locals: &mut Vec<String>,
    ) -> Result<Option<ExpressionKey>, LoadError> {
        let items = match expression {
            SExpr::List(items, _) => items.as_slice(),
            SExpr::Atom(atom, _) => {
                let Some(token) = self.atom(atom, locals)? else {
                    return Ok(None);
                };
                return Ok(Some(ExpressionKey::new(token)));
            }
        };
        let function = match items.first() {
            Some(SExpr::Atom(Atom::Symbol(name), _)) => Some(name.clone()),
            Some(SExpr::Atom(Atom::Connective(connective), _)) => Some(connective.to_string()),
            _ => None,
        };
        let arguments = &items[usize::from(function.is_some())..];
        let outer_locals = locals.len();
        if let Some(function) = &function {
            collect_locals(function, arguments, locals);
        }
        let mut keys = Vec::with_capacity(arguments.len());
        for argument in arguments {
            let Some(key) = self.expression(argument, locals)? else {
                return Ok(None);
            };
            keys.push(key);
        }
        Ok(Some(if let Some(function) = function {
            // What `bind` sets stays visible after the call.
            if function != "bind" {
                locals.truncate(outer_locals);
            }
            let name = function_name(self.engine, self.module, &function)
                .unwrap_or_else(|| self.unresolved(&function));
            ExpressionKey::call(&name, keys)
        } else {
            ExpressionKey::list(keys)
        }))
    }

    fn atom(
        &mut self,
        atom: &Atom,
        locals: &[String],
    ) -> Result<Option<ExpressionToken>, LoadError> {
        let literal = match atom {
            Atom::SingleVar(name) | Atom::MultiVar(name) => {
                return Ok(if locals.contains(name) {
                    Some(ExpressionToken::Local(name.clone()))
                } else {
                    self.bound.get(name).copied().map(ExpressionToken::Field)
                });
            }
            Atom::GlobalVar(name) => {
                let name = global_name(self.engine, self.module, name)
                    .unwrap_or_else(|| self.unresolved(name));
                return Ok(Some(ExpressionToken::Global(name)));
            }
            Atom::Integer(value) => LiteralKind::Integer(*value),
            Atom::Float(value) => LiteralKind::Float(*value),
            Atom::String(value) => LiteralKind::String(value.clone()),
            Atom::Symbol(value) => LiteralKind::Symbol(value.clone()),
            Atom::InstanceName(value) => LiteralKind::InstanceName(value.clone()),
            Atom::Connective(connective) => LiteralKind::Symbol(connective.to_string()),
        };
        Ok(Some(ExpressionToken::Constant(self.constant(&literal)?)))
    }

    /// The name of a construct that is not defined yet, as if it will be in
    /// the rule's module.
    fn unresolved(&self, name: &str) -> String {
        let module = self.engine.module_registry.module_name(self.module);
        format!("{}::{name}", module.unwrap_or_default())
    }

    fn constant(&mut self, literal: &LiteralKind) -> Result<AtomKey, LoadError> {
        self.engine
            .literal_to_atom_key(literal)?
            .ok_or_else(|| LoadError::Compile("a constraint constant must be an atom".to_string()))
    }

    fn symbol(&mut self, name: &str) -> Result<Symbol, LoadError> {
        self.engine.compile_symbol(name)
    }
}

fn add_conjunct(conjunction: &mut Option<ExpressionKey>, conjunct: ExpressionKey) {
    *conjunction = Some(match conjunction.take() {
        Some(others) => others.and(conjunct),
        None => conjunct,
    });
}

fn comparison(field: FieldAccess, other: FieldAccess, negated: bool) -> ExpressionKey {
    if let (FieldAccess::Slot(slot), FieldAccess::Slot(other)) = (field, other) {
        return ExpressionKey::new(ExpressionToken::SlotComparison {
            slot,
            other,
            negated,
        });
    }
    let function = if negated { "neq" } else { "eq" };
    let fields = [field, other].map(|field| ExpressionKey::new(ExpressionToken::Field(field)));
    ExpressionKey::call(function, fields.into())
}

/// Collect the variables that a query, loop or `bind` call binds itself.
fn collect_locals(function: &str, arguments: &[SExpr], locals: &mut Vec<String>) {
    let mut bind = |expression: Option<&SExpr>| {
        if let Some(SExpr::Atom(Atom::SingleVar(name) | Atom::MultiVar(name), _)) = expression {
            locals.push(name.clone());
            // `progn$` and `foreach` count their elements too.
            locals.push(format!("{name}-index"));
        }
    };
    let Some(first) = arguments.first() else {
        return;
    };
    match function {
        "any-factp"
        | "find-fact"
        | "find-all-facts"
        | "do-for-fact"
        | "do-for-all-facts"
        | "delayed-do-for-all-facts" => {
            for set in first.as_list().unwrap_or_default() {
                bind(set.as_list().and_then(<[_]>::first));
            }
        }
        "loop-for-count" | "progn$" | "foreach" | "bind" => {
            bind(first.as_list().map_or(Some(first), <[_]>::first));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use ferric_rules_parser::{
        interpret_constructs, parse_sexprs, Construct, FileId, InterpreterConfig, Pattern,
    };

    /// `t` has the single-field slots 0 and 2 and the multislot 1.
    const TEMPLATE: &str = "(deftemplate t (slot a) (multislot m) (slot b))
         (deffunction positive (?v) (> ?v 0))
         (defglobal ?*limit* = 1)";

    fn path(pattern: &str) -> PatternPath {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str(TEMPLATE).unwrap();
        let parsed = parse_sexprs(&format!("(defrule r {pattern} =>)"), FileId(0));
        let interpreted = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        let Construct::Rule(rule) = &interpreted.constructs[0] else {
            panic!("expected a rule");
        };
        let slot = |index, multifield, constraints| PatternSlot {
            index,
            multifield,
            constraints,
        };
        match &rule.patterns[0] {
            // The parser takes `(t)` for an ordered pattern.
            Pattern::Ordered(ordered) if ordered.relation == "t" => engine.pattern_path(&[], false),
            Pattern::Ordered(ordered) => {
                engine.pattern_path(&[slot(0, true, &ordered.constraints)], true)
            }
            Pattern::Template(template) => {
                let index = |name: &str| ["a", "m", "b"].iter().position(|slot| *slot == name);
                let slots: Vec<_> = template
                    .slot_constraints
                    .iter()
                    .map(|it| {
                        slot(
                            index(&it.slot_name).unwrap(),
                            it.slot_name == "m",
                            it.constraints.as_slice(),
                        )
                    })
                    .collect();
                engine.pattern_path(&slots, false)
            }
            other => panic!("unexpected pattern {other:?}"),
        }
        .unwrap()
    }

    // CLIPS 6.30 confirms every pair below and in the next test: on reset, two
    // rules that start with `(not PATTERN)` are visited together if it shares
    // the pattern.
    #[test]
    fn patterns_written_alike_take_the_same_path() {
        for (one, other) in [
            ("(r ?x 1)", "(r ?y 1)"),
            ("(r ? 1)", "(r ?y 1)"),
            ("(r ? $?)", "(r $?rest ?last)"),
            ("(r $? ?)", "(r ? $?)"),
            ("(r ?x&~1)", "(r ~1)"),
            ("(r ?x&:(positive ?x))", "(r ?y&:(positive ?y))"),
            ("(r ?x&:(> ?x ?*limit*))", "(r ?y&:(> ?y ?*limit*))"),
            ("(r ?x&~1&~2)", "(r ?y&~1&~2)"),
            (
                "(r ?x&:(> ?x 1)&:(< ?x 9))",
                "(r ?x&:(and (> ?x 1) (< ?x 9)))",
            ),
            // CLIPS ignores what else restricts a field that equals a constant.
            ("(r 1)", "(r ?x&1&~2)"),
            ("(t (a 1))", "(t (m $?) (a 1) (b ?))"),
            ("(t)", "(t (a ?x) (b ?) (m $?all))"),
            (
                "(r ?x&:(any-factp ((?f t)) (= ?f:a ?x)))",
                "(r ?y&:(any-factp ((?f t)) (= ?f:a ?y)))",
            ),
        ] {
            assert_eq!(path(one).nodes, path(other).nodes, "{one} and {other}");
        }
    }

    #[test]
    fn differences_that_clips_sees_take_separate_paths() {
        for (one, other) in [
            ("(r 1)", "(r 1.0)"),
            ("(r 1)", "(r =(+ 0 1))"),
            ("(r 1)", "(r 1|1)"),
            ("(r ~1)", "(r ?x&:(neq ?x 1))"),
            ("(r 1)", "(r 1 $?)"),
            ("(r ?)", "(r ? $?)"),
            ("(r $? 1 $?)", "(r ? 1 $?)"),
            ("(r $? ?)", "(r $? ? ?)"),
            ("(r ?x&:(positive ?x))", "(r ?x&:(> ?x 0))"),
            ("(r ?x ?y&:(> ?x ?y))", "(r ?x ?y&:(> ?y ?x))"),
            ("(r ?x ?x)", "(r ?x ?y)"),
            ("(r)", "(r $?)"),
            ("(t (a 1) (b 2))", "(t (b 2) (a 1))"),
            ("(t (a ?x) (b ?x))", "(t (a ?x) (b ?y&:(eq ?y ?x)))"),
            ("(t (m))", "(t (m $?))"),
            // The slots after an empty multislot are analysed twice.
            ("(t (m) (b ?x))", "(t (m) (b ?))"),
            ("(t (m) (b ?x))", "(t (b ?x) (m))"),
        ] {
            assert_ne!(path(one).nodes, path(other).nodes, "{one} and {other}");
        }
    }

    #[test]
    fn variables_of_earlier_patterns_leave_the_path_but_hash_the_match() {
        // `?k` is bound nowhere in these patterns, as if by an earlier one.
        for (joined, plain) in [
            ("(r ?x&~?k)", "(r ?x)"),
            ("(r ?x&:(> ?x ?k)&~1)", "(r ?x&~1)"),
            // Alternatives are tested in one place.
            ("(r ?x&~?k|1)", "(r ?x)"),
        ] {
            assert_eq!(path(joined).nodes, path(plain).nodes, "{joined}");
        }
        let fields = |pattern| {
            let path = path(pattern);
            let fields = path.variables.into_iter().map(|(_, field)| field);
            fields.collect::<Vec<_>>()
        };
        let offset = |begin, end| FieldAccess::Offset {
            slot: 0,
            begin,
            end,
        };
        assert_eq!(
            fields("(r ?x $?y ?x ?z)"),
            [
                offset(Some(0), None),
                offset(Some(1), Some(2)),
                offset(None, Some(0)),
            ]
        );
        assert_eq!(
            fields("(r $? ?x&~1 $? 2)"),
            [FieldAccess::Constraint { slot: 0, field: 2 }]
        );
        assert_eq!(fields("(r 1&?x ~?y)"), []);
    }

    #[test]
    fn only_an_ordered_pattern_for_any_fact_is_not_shared() {
        for (pattern, shared) in [
            ("(r $?)", false),
            ("(r $?all)", false),
            ("(r)", true),
            ("(r ? $?)", true),
            ("(r $? $?)", true),
            ("(t)", true),
            ("(t (m $?))", true),
        ] {
            assert_eq!(path(pattern).shared, shared, "{pattern}");
        }
    }
}
