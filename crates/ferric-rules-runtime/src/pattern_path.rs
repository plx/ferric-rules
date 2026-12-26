//! Where a source pattern belongs in CLIPS's pattern network.
//!
//! CLIPS 6.30 turns each field constraint into the expression that its pattern
//! network evaluates and drops the fields that need none (`analysis.c`,
//! `generate.c`, `factgen.c` and `RemoveUnneededSlots` in `factbld.c`). Two
//! patterns share the nodes for which these expressions are the same. The path
//! built here repeats that for the source constraints: it decides the order in
//! which patterns match a fact, not what they match, so it follows CLIPS even
//! where CLIPS ignores part of a constraint.
//!
//! The key of a test CE, or of a constraint that calls a function, decides more:
//! rules with equal keys share one evaluation of the test. Two tests that can have
//! different outcomes must never have the same key.

use std::collections::HashMap;

use ferric_rules_core::{
    AtomKey, ExpressionKey, ExpressionToken, FieldAccess, JoinedField, PathVariable,
    PatternNodeKey, PatternPath, Relation, Symbol,
};
use ferric_rules_parser::{Atom, Constraint, LiteralKind, SExpr};

use crate::engine::Engine;
use crate::loader::LoadError;
use crate::matching::{function_name, global_name};
use crate::modules::ModuleId;
use crate::query_targets::QueryReference;

/// One slot of a pattern. An ordered pattern is a single multifield slot.
pub(crate) struct PatternSlot<'a> {
    pub(crate) index: usize,
    pub(crate) multifield: bool,
    pub(crate) constraints: &'a [Constraint],
}

/// What the path of a pattern says about one of its constraints.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FieldPlacement {
    /// The position on the path of the node that tests the field. CLIPS drops a
    /// field that needs no test.
    pub(crate) node: Option<usize>,
    /// How CLIPS tests each part of the constraint between `&`. A `|` is one
    /// part.
    pub(crate) parts: Vec<PartTest>,
}

/// Where a part of a field constraint is tested, and what makes the test the same
/// as another.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PartTest {
    /// It binds a variable or accepts everything.
    None,
    Pattern(ExpressionKey),
    /// With the partial match of the earlier patterns that it refers to, or because it
    /// reads the address of the fact.
    Join(JoinedTest),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct JoinedTest {
    pub(crate) key: ExpressionKey,
    /// See [`ferric_rules_core::FieldKey::reads`].
    pub(crate) reads: Vec<Symbol>,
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

/// A constraint's place in its slot.
#[derive(Clone, Copy)]
struct Field {
    slot: usize,
    /// From 1, or 0 for a single-field slot.
    number: usize,
    /// How CLIPS reads the value that the constraint matches.
    access: FieldAccess,
    /// Whether no multifield comes before it in its slot, or none after it.
    at_end: bool,
}

impl Field {
    /// How CLIPS compares the field with one of an earlier pattern.
    fn compared(self, is_multifield: bool) -> JoinedField {
        let fixed = !matches!(self.access, FieldAccess::Constraint { .. });
        JoinedField {
            access: self.access,
            fixed: fixed && !is_multifield,
        }
    }

    /// How CLIPS compares a field of a later pattern with this one.
    fn referred(self, is_multifield: bool) -> JoinedField {
        JoinedField {
            access: self.access,
            fixed: self.at_end && !is_multifield,
        }
    }
}

/// A variable that a query or loop binds.
struct Local {
    /// A loop may have an unnamed one.
    name: Option<String>,
    /// Whether it is a member of a query, so that `?name:slot` reads a slot of it.
    is_member: bool,
}

impl Local {
    fn of_loop(name: Option<String>) -> Self {
        Self {
            name,
            is_member: false,
        }
    }
}

struct PathBuilder<'e> {
    engine: &'e mut Engine,
    module: ModuleId,
    /// The latest field to bind each variable of the pattern.
    bound: HashMap<String, FieldAccess>,
    /// Where each variable is among [`PatternPath::variables`].
    places: HashMap<Symbol, usize>,
    /// The variables of the queries and loops around the current part of an
    /// expression, outermost first.
    locals: Vec<Local>,
    /// Whether the current expression refers to a variable that neither the
    /// pattern nor the expression binds, so an earlier pattern must.
    joined: bool,
    address: Option<Symbol>,
    path: PatternPath,
}

impl JoinedTest {
    fn new(key: ExpressionKey, reads: Vec<Symbol>) -> Self {
        // CLIPS tests this one without the join, so no test there is the same.
        let key = if reads.is_empty() {
            ExpressionKey::list(vec![key])
        } else {
            key
        };
        Self { key, reads }
    }
}

impl Engine {
    /// Identify the expression of a test CE. The variables that conditions of the
    /// rule bind keep their names.
    pub(crate) fn test_key(&mut self, expression: &SExpr) -> Result<ExpressionKey, LoadError> {
        PathBuilder::new(self).expression(expression)
    }

    /// Build the path of a pattern from its slots in source order, and place the
    /// constraints of each slot on it.
    /// `address` is the name for the address of the fact.
    pub(crate) fn pattern_path(
        &mut self,
        slots: &[PatternSlot<'_>],
        ordered: bool,
        address: Option<Symbol>,
    ) -> Result<(PatternPath, Vec<Vec<FieldPlacement>>), LoadError> {
        let mut builder = PathBuilder::new(self);
        builder.address = address;
        let mut nodes_before_last_multislot = 0;
        let mut placements = Vec::with_capacity(slots.len());
        for slot in slots {
            if slot.multifield {
                nodes_before_last_multislot = builder.path.nodes.len();
            }
            placements.push(builder.slot(slot)?);
        }
        // An empty multislot makes CLIPS analyse the single-field slots after
        // it twice. The second time, a variable is compared with itself.
        if let Some(last) = slots.iter().rposition(|slot| slot.multifield) {
            if slots[last].constraints.is_empty() {
                builder.path.nodes.truncate(nodes_before_last_multislot + 1);
                for (index, slot) in slots.iter().enumerate().skip(last + 1) {
                    placements[index] = builder.slot(slot)?;
                }
            }
        }
        let mut path = builder.path;
        path.shared = !(ordered && path.nodes.is_empty());
        Ok((path, placements))
    }
}

impl<'e> PathBuilder<'e> {
    fn new(engine: &'e mut Engine) -> Self {
        Self {
            module: engine.module_registry.current_module(),
            engine,
            bound: HashMap::new(),
            places: HashMap::new(),
            locals: Vec::new(),
            joined: false,
            address: None,
            path: PatternPath {
                nodes: Vec::new(),
                variables: Vec::new(),
                shared: true,
            },
        }
    }

    fn slot(&mut self, slot: &PatternSlot<'_>) -> Result<Vec<FieldPlacement>, LoadError> {
        let index = slot.index;
        let mut placements = Vec::with_capacity(slot.constraints.len());
        if !slot.multifield {
            let field = Field {
                slot: index,
                number: 0,
                access: FieldAccess::Slot(index),
                at_end: true,
            };
            if let Some(constraint) = slot.constraints.first() {
                let (tests, parts) = self.field_tests(constraint, field)?;
                let node = self.push(field, None, tests, None);
                placements.push(FieldPlacement { node, parts });
            }
            return Ok(placements);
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
                at_end: from_start || from_end,
            };

            let (tests, parts) = self.field_tests(constraint, field)?;
            // The first field checks that the slot has enough fields.
            let minimum = singles_after + usize::from(!is_multifield);
            let length = (position == 0 && minimum > 0)
                .then(|| field_count(minimum, !is_multifield && !others));
            // A multifield that takes whatever the single fields leave is
            // tested like a single field.
            let multifield = (is_multifield && others).then_some(singles_after);
            let node = self.push(field, multifield, tests, length);
            placements.push(FieldPlacement { node, parts });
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
                at_end: true,
            };
            self.push(field, None, FieldTests::Nothing, Some(field_count(0, true)));
        } else if let Some(last) = self.path.nodes[first_node..].last().map(|node| node.field) {
            for node in &mut self.path.nodes[first_node..] {
                node.ends_slot = node.field == last;
            }
        }
        Ok(placements)
    }

    /// Add the nodes of one field and return the position of the last. There are
    /// none if every fact passes, unless it is a multifield whose length other
    /// fields depend on.
    fn push(
        &mut self,
        field: Field,
        multifield: Option<usize>,
        tests: FieldTests,
        length: Option<ExpressionKey>,
    ) -> Option<usize> {
        let before = self.path.nodes.len();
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
                let tests = length.into_iter().chain([test]);
                node(ExpressionKey::conjunction(tests).into_iter().collect());
            }
            FieldTests::Lookup { field, constant } => {
                node(std::iter::once(field).chain(length).collect());
                node(vec![constant]);
            }
        }
        let after = self.path.nodes.len();
        (after > before).then(|| after - 1)
    }

    /// The tests of a field, and the keys of a [`FieldPlacement`].
    fn field_tests(
        &mut self,
        constraint: &Constraint,
        field: Field,
    ) -> Result<(FieldTests, Vec<PartTest>), LoadError> {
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
        let mut constants = Vec::new();
        let mut placed = vec![PartTest::None; usize::from(binding.is_some())];
        let mut identity = Vec::new();
        let mut reads = Vec::new();
        for conjuncts in alternatives {
            let mut tests = Vec::with_capacity(conjuncts.len());
            for part in conjuncts {
                let test = self.constraint_test(part, field)?;
                if single {
                    placed.push(test.clone());
                }
                match test {
                    PartTest::None => {}
                    PartTest::Pattern(key) => tests.push(key),
                    // Alternatives are tested together, a conjunct alone.
                    PartTest::Join(test) => {
                        if !single {
                            in_pattern = false;
                            tests.push(test.key);
                            reads.extend(test.reads);
                        }
                    }
                }
                if let Constraint::Literal(literal) = part {
                    let value = ExpressionToken::Constant(self.constant(&literal.value)?);
                    constants.push(ExpressionKey::new(value));
                }
            }
            let test = ExpressionKey::conjunction(tests);
            // CLIPS forgets an alternative that accepts everything.
            let anything = || ExpressionKey::list(Vec::new());
            identity.push(test.clone().unwrap_or_else(anything));
            disjuncts.extend(test);
        }
        if !in_pattern {
            disjuncts.clear();
        }
        if !single {
            let key = ExpressionKey::call("or", identity);
            placed.push(if in_pattern {
                PartTest::Pattern(key)
            } else {
                PartTest::Join(JoinedTest::new(key, reads))
            });
        }
        let mut test = match disjuncts.len() {
            0 | 1 => disjuncts.pop(),
            _ => Some(ExpressionKey::call("or", disjuncts)),
        };

        if let Some(previous) = previous {
            let same = comparison(field.access, previous, false);
            test = ExpressionKey::conjunction([same].into_iter().chain(test));
        }
        if let Some(name) = binding {
            self.bind(&name, field, Engine::constraint_is_multifield(constraint))?;
        }
        let constant = ExpressionKey::conjunction(constants).filter(|_| single);
        let tests = match (constant, test) {
            (Some(constant), _) => FieldTests::Lookup {
                field: ExpressionKey::new(ExpressionToken::Field(field.access)),
                constant,
            },
            (None, Some(test)) => FieldTests::Expression(test),
            (None, None) => FieldTests::Nothing,
        };
        Ok((tests, placed))
    }

    /// Note that a field starts with a variable.
    fn bind(&mut self, name: &str, field: Field, is_multifield: bool) -> Result<(), LoadError> {
        let name = self.symbol(name)?;
        let last = field.referred(is_multifield);
        let variables = &mut self.path.variables;
        let place = *self.places.entry(name).or_insert(variables.len());
        if let Some(known) = variables.get_mut(place) {
            known.last = last;
        } else {
            variables.push(PathVariable {
                name,
                first: field.compared(is_multifield),
                last,
            });
        }
        Ok(())
    }

    fn constraint_test(
        &mut self,
        constraint: &Constraint,
        field: Field,
    ) -> Result<PartTest, LoadError> {
        let (constraint, negated) = match constraint {
            Constraint::Not(inner, _) => (inner.as_ref(), true),
            other => (other, false),
        };
        let equality = if negated { "neq" } else { "eq" };
        self.joined = false;
        let key = match constraint {
            Constraint::Literal(literal) => {
                let constant = self.constant(&literal.value)?;
                match field.access {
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
                }
            }
            Constraint::Variable(name, _) | Constraint::MultiVariable(name, _) => {
                if let Some(&other) = self.bound.get(name) {
                    comparison(field.access, other, negated)
                } else {
                    self.joined = true;
                    let is_multifield = matches!(constraint, Constraint::MultiVariable(..));
                    let variable = self.symbol(name)?;
                    let field = field.compared(is_multifield);
                    let key = ExpressionKey::comparison(field, variable, negated);
                    if self.address == Some(variable) {
                        // CLIPS looks for it among the earlier facts, unlike a call.
                        ExpressionKey::list(vec![key])
                    } else {
                        key
                    }
                }
            }
            Constraint::Predicate(expression, _) => {
                let test = self.expression(expression)?;
                if negated {
                    ExpressionKey::call("not", vec![test])
                } else {
                    test
                }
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
                let value = self.expression(expression)?;
                let field = ExpressionKey::new(ExpressionToken::Field(access));
                ExpressionKey::call(equality, vec![field, value])
            }
            _ => return Ok(PartTest::None),
        };
        Ok(if self.joined {
            let earlier = key.variables().filter(|&name| self.address != Some(name));
            let reads = earlier.collect();
            PartTest::Join(JoinedTest::new(key, reads))
        } else {
            PartTest::Pattern(key)
        })
    }

    fn expression(&mut self, expression: &SExpr) -> Result<ExpressionKey, LoadError> {
        let items = match expression {
            SExpr::List(items, _) => items.as_slice(),
            SExpr::Atom(atom, _) => {
                return match self.member_slot(expression)? {
                    Some(key) => Ok(key),
                    None => self.atom(atom),
                };
            }
        };
        let function = match items.first() {
            Some(SExpr::Atom(Atom::Symbol(name), _)) => name.clone(),
            _ => return Ok(ExpressionKey::list(self.expressions(items)?)),
        };
        let outer_locals = self.locals.len();
        let arguments = self.arguments(&function, &items[1..])?;
        self.locals.truncate(outer_locals);
        let name = function_name(self.engine, self.module, &function)
            .unwrap_or_else(|| self.unresolved(&function));
        Ok(ExpressionKey::call(&name, arguments))
    }

    fn expressions(&mut self, expressions: &[SExpr]) -> Result<Vec<ExpressionKey>, LoadError> {
        let keys = expressions.iter().map(|it| self.expression(it));
        keys.collect()
    }

    /// The arguments of a call as CLIPS's parsers keep them: without the names
    /// of the variables that a query or loop binds and without the word `do`.
    fn arguments(
        &mut self,
        function: &str,
        arguments: &[SExpr],
    ) -> Result<Vec<ExpressionKey>, LoadError> {
        let mut keys = Vec::with_capacity(arguments.len() + 1);
        // The variables are visible in the body only.
        let mut locals = Vec::new();
        let body = match (function, arguments) {
            (
                "any-factp"
                | "find-fact"
                | "find-all-facts"
                | "do-for-fact"
                | "do-for-all-facts"
                | "delayed-do-for-all-facts",
                [SExpr::List(members, _), body @ ..],
            ) => {
                let mut templates = Vec::with_capacity(members.len());
                for member in members {
                    let member = member.as_list().unwrap_or_default();
                    locals.push(Local {
                        name: member.first().and_then(variable).map(str::to_owned),
                        is_member: true,
                    });
                    let restrictions = member.iter().skip(1).map(|it| self.restriction(it));
                    templates.push(ExpressionKey::list(restrictions.collect::<Result<_, _>>()?));
                }
                keys.push(ExpressionKey::list(templates));
                body
            }
            ("progn$", [SExpr::List(binding, _), body @ ..]) => {
                locals.extend(element_locals(binding.first()));
                keys.extend(self.expressions(binding.get(1..).unwrap_or_default())?);
                body
            }
            ("foreach", [element, list, body @ ..]) => {
                locals.extend(element_locals(Some(element)));
                keys.push(self.expression(list)?);
                body
            }
            ("loop-for-count", [range, body @ ..]) => {
                let (counter, bounds) = match range.as_list().and_then(<[_]>::split_first) {
                    Some((first, bounds)) if variable(first).is_some() => (variable(first), bounds),
                    _ => (None, std::slice::from_ref(range)),
                };
                locals.push(Local::of_loop(counter.map(str::to_owned)));
                if let [_] = bounds {
                    let start = ExpressionToken::Constant(AtomKey::Integer(1));
                    keys.push(ExpressionKey::new(start));
                }
                keys.extend(self.expressions(bounds)?);
                without_do(body)
            }
            ("while", [condition, body @ ..]) => {
                keys.push(self.expression(condition)?);
                without_do(body)
            }
            // CLIPS keeps the name here, but never finds the variable.
            (
                "bind",
                [SExpr::Atom(Atom::SingleVar(name) | Atom::MultiVar(name), _), values @ ..],
            ) => {
                let name = self.constant(&LiteralKind::Symbol(name.clone()))?;
                keys.push(ExpressionKey::new(ExpressionToken::Constant(name)));
                values
            }
            _ => arguments,
        };
        self.locals.extend(locals);
        keys.extend(self.expressions(body)?);
        Ok(keys)
    }

    /// A template or relation that restricts a query member, or an expression for its
    /// name.
    fn restriction(&mut self, restriction: &SExpr) -> Result<ExpressionKey, LoadError> {
        let named = restriction.as_symbol().and_then(|name| {
            let reference = self.engine.query_reference(name, self.module);
            Some((name, reference.ok()?))
        });
        let token = match named {
            Some((_, QueryReference::Template(id))) => ExpressionToken::Template(id),
            Some((name, QueryReference::Ordered(module))) => ExpressionToken::Relation(Relation {
                name: self.symbol(name)?,
                module,
            }),
            None => return self.expression(restriction),
        };
        Ok(ExpressionKey::new(token))
    }

    /// The slot that `?member:slot` reads in a query of `?member`, unless a loop
    /// inside the query binds the whole name.
    fn member_slot(&mut self, expression: &SExpr) -> Result<Option<ExpressionKey>, LoadError> {
        let Some(name) = variable(expression) else {
            return Ok(None);
        };
        let parts = name.split_once(':');
        let Some((member, slot)) = parts.filter(|(_, slot)| !slot.is_empty()) else {
            return Ok(None);
        };
        let innermost = |name, is_member| {
            let mut locals = self.locals.iter();
            locals.rposition(|it| it.is_member == is_member && it.name.as_deref() == Some(name))
        };
        let index = innermost(member, true).filter(|&index| innermost(name, false) < Some(index));
        let Some(index) = index else {
            return Ok(None);
        };
        let slot = self.constant(&LiteralKind::Symbol(slot.to_owned()))?;
        let operands = [
            ExpressionToken::Local(index),
            ExpressionToken::Constant(slot),
        ];
        Ok(Some(ExpressionKey::call(
            crate::evaluator::COMPACT_FACT_SLOT_REF,
            operands.map(ExpressionKey::new).into(),
        )))
    }

    fn atom(&mut self, atom: &Atom) -> Result<ExpressionKey, LoadError> {
        let literal = match atom {
            Atom::SingleVar(name) | Atom::MultiVar(name) => {
                let local = |local: &Local| local.name.as_ref() == Some(name);
                if let Some(index) = self.locals.iter().rposition(local) {
                    return Ok(ExpressionKey::new(ExpressionToken::Local(index)));
                }
                if let Some(&field) = self.bound.get(name) {
                    return Ok(ExpressionKey::new(ExpressionToken::Field(field)));
                }
                self.joined = true;
                return Ok(ExpressionKey::new(ExpressionToken::Variable(
                    self.symbol(name)?,
                )));
            }
            Atom::GlobalVar(name) => return Ok(self.global(name)),
            // CLIPS turns this into the call.
            Atom::MultiGlobalVar(name) => {
                return Ok(ExpressionKey::call("expand$", vec![self.global(name)]));
            }
            Atom::Integer(value) => LiteralKind::Integer(*value),
            Atom::Float(value) => LiteralKind::Float(*value),
            Atom::String(value) => LiteralKind::String(value.clone()),
            Atom::Symbol(value) => LiteralKind::Symbol(value.clone()),
            Atom::InstanceName(value) => LiteralKind::InstanceName(value.clone()),
            Atom::Connective(connective) => LiteralKind::Symbol(connective.to_string()),
        };
        Ok(ExpressionKey::new(ExpressionToken::Constant(
            self.constant(&literal)?,
        )))
    }

    fn global(&self, name: &str) -> ExpressionKey {
        let name =
            global_name(self.engine, self.module, name).unwrap_or_else(|| self.unresolved(name));
        ExpressionKey::new(ExpressionToken::Global(name))
    }

    /// The name of a construct that is not defined yet, as if it will be in
    /// the rule's module. A function that Ferric adds to those of CLIPS counts as
    /// such, because a definition can replace it there.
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

fn variable(expression: &SExpr) -> Option<&str> {
    match expression.as_atom()? {
        Atom::SingleVar(name) | Atom::MultiVar(name) => Some(name),
        _ => None,
    }
}

/// The variables for the elements that `progn$` and `foreach` visit and for
/// their positions.
fn element_locals(element: Option<&SExpr>) -> [Local; 2] {
    let name = element.and_then(variable);
    [
        name.map(str::to_owned),
        name.map(|name| format!("{name}-index")),
    ]
    .map(Local::of_loop)
}

fn without_do(body: &[SExpr]) -> &[SExpr] {
    let has_do = body.first().and_then(SExpr::as_symbol) == Some("do");
    &body[usize::from(has_do)..]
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
         (deftemplate u (slot a))
         (deffunction positive (?v) (> ?v 0))
         (defglobal ?*limit* = 1)";

    fn engine() -> Engine {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str(TEMPLATE).unwrap();
        engine
    }

    fn path(engine: &mut Engine, pattern: &str) -> PatternPath {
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
            Pattern::Ordered(ordered) if ordered.relation == "t" => {
                engine.pattern_path(&[], false, None)
            }
            Pattern::Ordered(ordered) => {
                engine.pattern_path(&[slot(0, true, &ordered.constraints)], true, None)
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
                engine.pattern_path(&slots, false, None)
            }
            other => panic!("unexpected pattern {other:?}"),
        }
        .unwrap()
        .0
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
            // The names of query members and loop variables do not count.
            (
                "(r ?x&:(any-factp ((?f t) (?g u)) (= ?g:a ?x)))",
                "(r ?y&:(any-factp ((?g t) (?f u)) (= ?f:a ?y)))",
            ),
            (
                "(r ?x&:(any-factp ((?f t)) (any-factp ((?f t)) (= ?f:a ?x))))",
                "(r ?x&:(any-factp ((?f t)) (any-factp ((?g t)) (= ?g:a ?x))))",
            ),
            (
                "(r ?x&:(progn$ (?e (create$ ?x 2)) (> ?e ?e-index)))",
                "(r ?x&:(progn$ (?x (create$ ?x 2)) (> ?x ?x-index)))",
            ),
            (
                "(r ?x&:(foreach ?e (create$ 1 2) (> ?e ?x)))",
                "(r ?x&:(foreach ?q (create$ 1 2) (> ?q ?x)))",
            ),
            (
                "(r =(progn$ (?e (create$ 1 2)) (- ?e 1)))",
                "(r =(progn$ (?q (create$ 1 2)) (- ?q 1)))",
            ),
            // `?f:a` is the variable of a loop inside the query of `?f`, and the
            // slot of the member of a query inside the loop.
            (
                "(r ?x&:(any-factp ((?f t)) (progn$ (?f:a (create$ 1 2)) (> ?f:a ?x))))",
                "(r ?x&:(any-factp ((?f t)) (progn$ (?e (create$ 1 2)) (> ?e ?x))))",
            ),
            (
                "(r ?x&:(progn$ (?f:a (create$ 1 2)) (any-factp ((?f t)) (> ?f:a ?x))))",
                "(r ?x&:(progn$ (?e (create$ 1 2)) (any-factp ((?f t)) (> ?f:a ?x))))",
            ),
            (
                "(r ?x&:(not (loop-for-count (?i 1 2) do (> ?i ?x))))",
                "(r ?x&:(not (loop-for-count (?j 2) (> ?j ?x))))",
            ),
            (
                "(r ?x&:(not (loop-for-count 2 (> 3 ?x))))",
                "(r ?x&:(not (loop-for-count (?i 1 2) do (> 3 ?x))))",
            ),
            (
                "(r ?x&:(not (while (> ?x 5) do (> 3 ?x))))",
                "(r ?x&:(not (while (> ?x 5) (> 3 ?x))))",
            ),
            ("(r ?x&:(bind ?e ?x))", "(r ?y&:(bind $?e ?y))"),
        ] {
            let engine = &mut engine();
            let [first, second] = [one, other].map(|pattern| path(engine, pattern).nodes);
            assert_eq!(first, second, "{one} and {other}");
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
            (
                "(r ?x&:(any-factp ((?f t)) (= ?f:a ?x)))",
                "(r ?x&:(any-factp ((?f u)) (= ?f:a ?x)))",
            ),
            (
                "(r ?x&:(any-factp ((?f t) (?g t)) (= ?f:a ?x)))",
                "(r ?x&:(any-factp ((?f t) (?g t)) (= ?g:a ?x)))",
            ),
            (
                "(r ?x&:(progn$ (?e (create$ 1 2)) (> ?e ?x)))",
                "(r ?x&:(progn$ (?e (create$ 1 2)) (> ?e-index ?x)))",
            ),
            (
                "(r ?x&:(progn$ (?a (create$ 1 2)) (progn$ (?b (create$ 1 2)) (> ?a ?x))))",
                "(r ?x&:(progn$ (?a (create$ 1 2)) (progn$ (?b (create$ 1 2)) (> ?b ?x))))",
            ),
            (
                "(r ?x&:(any-factp ((?f t)) (progn$ (?f:a (create$ 1 2)) (> ?f:a ?x))))",
                "(r ?x&:(any-factp ((?f t)) (progn$ (?f:b (create$ 1 2)) (> ?f:a ?x))))",
            ),
            // A loop over `?f` does not hide the slot of a query member `?f`.
            (
                "(r ?f:a&:(any-factp ((?f t)) (progn$ (?f (create$ 1)) (= ?f:a 1))))",
                "(r ?f:a&:(any-factp ((?g t)) (progn$ (?f (create$ 1)) (= ?f:a 1))))",
            ),
            (
                "(r ?x&:(foreach ?e (create$ 1 2) (> ?e ?x)))",
                "(r ?x&:(progn$ (?e (create$ 1 2)) (> ?e ?x)))",
            ),
            (
                "(r ?x&:(progn$ (?e (create$ 1 2)) (neq ?e ?x)))",
                "(r ?x&:(progn$ (?e (create$ 1 2)) (neq e ?x)))",
            ),
            (
                "(r ?x&:(not (loop-for-count (?i 1 2) do (> ?i ?x))))",
                "(r ?x&:(not (loop-for-count (?i 0 2) do (> ?i ?x))))",
            ),
            ("(r ?x&:(bind ?e ?x))", "(r ?x&:(bind ?q ?x))"),
        ] {
            let engine = &mut engine();
            let [first, second] = [one, other].map(|pattern| path(engine, pattern).nodes);
            assert_ne!(first, second, "{one} and {other}");
        }
    }

    #[test]
    fn variables_of_earlier_patterns_leave_the_path_but_hash_the_match() {
        // `?k` is bound nowhere in these patterns, as if by an earlier one.
        for (joined, plain) in [
            ("(r ?x&~?k)", "(r ?x)"),
            ("(r ?x&:(> ?x ?k)&~1)", "(r ?x&~1)"),
            // Loop variables are not visible in the list or after the loop.
            ("(r ?x&:(progn$ (?k (create$ ?k)) (> ?k ?x)))", "(r ?x)"),
            (
                "(r ?x&:(and (progn$ (?k (create$ 1)) ?k) (> ?x ?k)))",
                "(r ?x)",
            ),
            // Alternatives are tested in one place.
            ("(r ?x&~?k|1)", "(r ?x)"),
        ] {
            let engine = &mut engine();
            let [joined_nodes, nodes] = [joined, plain].map(|it| path(engine, it).nodes);
            assert_eq!(joined_nodes, nodes, "{joined}");
        }
        let fields = |pattern| {
            let path = path(&mut engine(), pattern);
            let variables = path.variables.into_iter();
            let fields = variables.map(|variable| variable.first.access);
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
            let path = path(&mut engine(), pattern);
            assert_eq!(path.shared, shared, "{pattern}");
        }
    }
}
