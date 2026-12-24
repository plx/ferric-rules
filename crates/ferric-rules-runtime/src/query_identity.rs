//! Whether two methods have the same parameter queries, as CLIPS 6.30's
//! `IdenticalExpression` finds.

use std::borrow::Cow;

use ferric_rules_parser::{ActionExpr, FunctionCall, LiteralKind};
use rustc_hash::FxHashMap;

use crate::functions::RegisteredMethod;

/// What names in the queries of a generic stand for.
#[derive(Clone, Copy)]
pub(crate) struct QueryNames<'a> {
    /// Whether two different names, both called, name one deffunction or
    /// defgeneric.
    pub(crate) same_callable: &'a dyn Fn(&str, &str) -> bool,
    /// Whether the relation of an asserted fact is a deftemplate, whose slots
    /// look like calls.
    pub(crate) is_template: &'a dyn Fn(&str) -> bool,
}

impl QueryNames<'_> {
    /// Take every name as written, without an engine to ask.
    pub(crate) const AS_WRITTEN: QueryNames<'static> = QueryNames {
        same_callable: &|_, _| false,
        is_template: &|_| false,
    };
}

/// The queries of a new method, to compare with those of existing methods.
pub(crate) struct MethodQueries<'a> {
    method: &'a RegisteredMethod,
    /// The position of each parameter of `method`.
    positions: FxHashMap<&'a str, usize>,
    names: QueryNames<'a>,
}

impl<'a> MethodQueries<'a> {
    pub(crate) fn new(method: &'a RegisteredMethod, names: QueryNames<'a>) -> Self {
        let parameters = parameters(method).enumerate();
        Self {
            method,
            positions: parameters.map(|(i, name)| (name, i)).collect(),
            names,
        }
    }

    /// Whether `existing` has the same queries, given that the two methods have
    /// as many parameters and queries on the same ones.
    ///
    /// Parameters and the variables that loops and fact queries declare are
    /// compared by what they refer to, and their names do not matter.
    pub(crate) fn are_those_of(&self, existing: &RegisteredMethod) -> bool {
        let mut comparison = Comparison {
            new: self,
            existing,
            new_locals: Locals::default(),
            existing_locals: Locals::default(),
        };
        (0..=existing.parameters.len()).all(|position| {
            match (query(self.method, position), query(existing, position)) {
                (Some(new), Some(existing)) => comparison.same(new, existing),
                (new, existing) => new.is_none() && existing.is_none(),
            }
        })
    }
}

fn parameters(method: &RegisteredMethod) -> impl Iterator<Item = &str> {
    let names = method.parameters.iter().chain(&method.wildcard_parameter);
    names.map(String::as_str)
}

/// The name of the parameter at `position`, the wildcard being the last one.
fn parameter(method: &RegisteredMethod, position: usize) -> Option<&str> {
    if position == method.parameters.len() {
        method.wildcard_parameter.as_deref()
    } else {
        method.parameters.get(position).map(String::as_str)
    }
}

/// The query of the parameter at `position`, the wildcard being the last one.
fn query(method: &RegisteredMethod, position: usize) -> Option<&ActionExpr> {
    if position == method.parameters.len() {
        method.wildcard_query.as_ref()
    } else {
        method.parameter_queries.get(position)?.as_ref()
    }
}

/// The variables that the enclosing loops and fact queries of an expression
/// declare, numbered from the outermost.
#[derive(Default)]
struct Locals<'a> {
    numbers: FxHashMap<Cow<'a, str>, usize>,
    /// Each declaration, and the number of the one it hides.
    declared: Vec<(Cow<'a, str>, Option<usize>)>,
}

impl<'a> Locals<'a> {
    fn declare(&mut self, name: impl Into<Cow<'a, str>>) {
        let name = name.into();
        let hidden = self.numbers.insert(name.clone(), self.declared.len());
        self.declared.push((name, hidden));
    }

    /// Drop all but the outermost `count` declarations.
    fn truncate(&mut self, count: usize) {
        while self.declared.len() > count {
            match self.declared.pop() {
                Some((name, Some(hidden))) => self.numbers.insert(name, hidden),
                Some((name, None)) => self.numbers.remove(&name),
                None => return,
            };
        }
    }
}

struct Comparison<'a> {
    new: &'a MethodQueries<'a>,
    existing: &'a RegisteredMethod,
    new_locals: Locals<'a>,
    existing_locals: Locals<'a>,
}

impl<'a> Comparison<'a> {
    /// Compare an expression of the new method with one of the existing method.
    #[allow(clippy::too_many_lines)] // One arm for each kind of expression.
    fn same(&mut self, new: &'a ActionExpr, existing: &'a ActionExpr) -> bool {
        match (new, existing) {
            (ActionExpr::Literal(new), ActionExpr::Literal(existing)) => {
                same_literal(&new.value, &existing.value)
            }
            (ActionExpr::Variable(new, _), ActionExpr::Variable(existing, _)) => {
                self.same_variable(new, existing)
            }
            (ActionExpr::GlobalVariable(new, _), ActionExpr::GlobalVariable(existing, _)) => {
                new == existing
            }
            (ActionExpr::FunctionCall(new), ActionExpr::FunctionCall(existing)) => {
                self.same_call(new, existing)
            }
            (
                ActionExpr::If {
                    condition: new_condition,
                    then_actions: new_then,
                    else_actions: new_else,
                    ..
                },
                ActionExpr::If {
                    condition,
                    then_actions,
                    else_actions,
                    ..
                },
            ) => {
                self.same(new_condition, condition)
                    && self.same_branch(new_then, then_actions)
                    && new_else.is_empty() == else_actions.is_empty()
                    && self.same_branch(new_else, else_actions)
            }
            (
                ActionExpr::While {
                    condition: new_condition,
                    body: new_body,
                    ..
                },
                ActionExpr::While {
                    condition, body, ..
                },
            ) => self.same(new_condition, condition) && self.same_all(new_body, body),
            (
                ActionExpr::LoopForCount {
                    var_name: new_variable,
                    start: new_start,
                    end: new_end,
                    body: new_body,
                    ..
                },
                ActionExpr::LoopForCount {
                    var_name,
                    start,
                    end,
                    body,
                    ..
                },
            ) => {
                self.same(new_start, start)
                    && self.same(new_end, end)
                    && self.in_scope(|scope| {
                        // The two match when neither body reads the counter,
                        // whether or not it has a name.
                        scope
                            .new_locals
                            .declare(new_variable.as_deref().unwrap_or_default());
                        scope
                            .existing_locals
                            .declare(var_name.as_deref().unwrap_or_default());
                        scope.same_all(new_body, body)
                    })
            }
            (
                ActionExpr::Progn {
                    var_name: new_variable,
                    list_expr: new_list,
                    body: new_body,
                    ..
                },
                ActionExpr::Progn {
                    var_name,
                    list_expr,
                    body,
                    ..
                },
            ) => {
                self.same(new_list, list_expr)
                    && self.in_scope(|scope| {
                        for (locals, name) in [
                            (&mut scope.new_locals, new_variable),
                            (&mut scope.existing_locals, var_name),
                        ] {
                            locals.declare(name.as_str());
                            locals.declare(format!("{name}-index"));
                        }
                        scope.same_all(new_body, body)
                    })
            }
            (
                ActionExpr::QueryAction {
                    name: new_name,
                    bindings: new_members,
                    query: new_query,
                    body: new_body,
                    ..
                },
                ActionExpr::QueryAction {
                    name,
                    bindings,
                    query,
                    body,
                    ..
                },
            ) => {
                new_name == name
                    && new_members.len() == bindings.len()
                    && new_members
                        .iter()
                        .zip(bindings)
                        .all(|(new, member)| self.same_all(&new.restrictions, &member.restrictions))
                    && self.in_scope(|scope| {
                        for (new, member) in new_members.iter().zip(bindings) {
                            scope.new_locals.declare(new.variable.as_str());
                            scope.existing_locals.declare(member.variable.as_str());
                        }
                        scope.same(new_query, query) && scope.same_all(new_body, body)
                    })
            }
            (
                ActionExpr::Switch {
                    expr: new_expr,
                    cases: new_cases,
                    default: new_default,
                    ..
                },
                ActionExpr::Switch {
                    expr,
                    cases,
                    default,
                    ..
                },
            ) => {
                self.same(new_expr, expr)
                    && new_cases.len() == cases.len()
                    && new_cases
                        .iter()
                        .zip(cases)
                        .all(|((new_value, new_body), (value, body))| {
                            self.same(new_value, value) && self.same_all(new_body, body)
                        })
                    && match (new_default, default) {
                        (Some(new), Some(existing)) => self.same_all(new, existing),
                        (new, existing) => new.is_none() && existing.is_none(),
                    }
            }
            _ => false,
        }
    }

    fn same_all(&mut self, new: &'a [ActionExpr], existing: &'a [ActionExpr]) -> bool {
        self.each(new, existing, Self::same)
    }

    fn each(
        &mut self,
        new: &'a [ActionExpr],
        existing: &'a [ActionExpr],
        same: fn(&mut Self, &'a ActionExpr, &'a ActionExpr) -> bool,
    ) -> bool {
        new.len() == existing.len()
            && new
                .iter()
                .zip(existing)
                .all(|(new, existing)| same(self, new, existing))
    }

    fn same_call(&mut self, new: &'a FunctionCall, existing: &'a FunctionCall) -> bool {
        if new.name != existing.name {
            return (self.new.names.same_callable)(&new.name, &existing.name)
                && self.same_all(&new.args, &existing.args);
        }
        match new.name.as_str() {
            "assert" => self.each(&new.args, &existing.args, Self::same_fact),
            "modify" | "duplicate" => match (new.args.split_first(), existing.args.split_first()) {
                (Some((new, new_slots)), Some((existing, slots))) => {
                    self.same(new, existing) && self.each(new_slots, slots, Self::same_slot)
                }
                (new, existing) => new.is_none() && existing.is_none(),
            },
            _ => self.same_all(&new.args, &existing.args),
        }
    }

    /// Compare what `assert` takes, where a relation and slots are no calls.
    fn same_fact(&mut self, new: &'a ActionExpr, existing: &'a ActionExpr) -> bool {
        let (ActionExpr::FunctionCall(new), ActionExpr::FunctionCall(existing)) = (new, existing)
        else {
            return self.same(new, existing);
        };
        let field = if (self.new.names.is_template)(&new.name) {
            Self::same_slot
        } else {
            Self::same
        };
        new.name == existing.name && self.each(&new.args, &existing.args, field)
    }

    fn same_slot(&mut self, new: &'a ActionExpr, existing: &'a ActionExpr) -> bool {
        let (ActionExpr::FunctionCall(new), ActionExpr::FunctionCall(existing)) = (new, existing)
        else {
            return self.same(new, existing);
        };
        new.name == existing.name && self.same_all(&new.args, &existing.args)
    }

    /// Compare the actions after a `then` or an `else`.
    fn same_branch(&mut self, new: &'a [ActionExpr], existing: &'a [ActionExpr]) -> bool {
        let (new_grouped, new) = branch_actions(new);
        let (existing_grouped, existing) = branch_actions(existing);
        new_grouped == existing_grouped && self.same_all(new, existing)
    }

    fn same_variable(&self, new: &str, existing: &str) -> bool {
        // CLIPS reads `$?x` in an expression as `?x`.
        let [new, existing] = [new, existing].map(|name| name.strip_prefix("$?").unwrap_or(name));
        match (
            self.new_locals.numbers.get(new),
            self.existing_locals.numbers.get(existing),
        ) {
            (Some(new), Some(existing)) => new == existing,
            (None, None) => match self.new.positions.get(new) {
                Some(&position) => parameter(self.existing, position) == Some(existing),
                None => new == existing && !parameters(self.existing).any(|name| name == existing),
            },
            _ => false,
        }
    }

    /// Run `compare` and drop the variables that it declares.
    fn in_scope(&mut self, compare: impl FnOnce(&mut Self) -> bool) -> bool {
        let outer = self.new_locals.declared.len();
        let same = compare(self);
        self.new_locals.truncate(outer);
        self.existing_locals.truncate(outer);
        same
    }
}

/// The actions of a `then` or an `else`, and whether CLIPS groups them in a
/// `progn`: it does unless there is just one, so a single `(progn ...)` is the
/// same as writing out its actions.
pub(crate) fn branch_actions(actions: &[ActionExpr]) -> (bool, &[ActionExpr]) {
    match actions {
        [ActionExpr::FunctionCall(call)] if call.name == "progn" => (true, &call.args),
        [_] => (false, actions),
        _ => (true, actions),
    }
}

fn same_literal(new: &LiteralKind, existing: &LiteralKind) -> bool {
    match (new, existing) {
        (LiteralKind::Integer(new), LiteralKind::Integer(existing)) => new == existing,
        (LiteralKind::Float(new), LiteralKind::Float(existing)) => {
            new.to_bits() == existing.to_bits()
        }
        (LiteralKind::String(new), LiteralKind::String(existing))
        | (LiteralKind::Symbol(new), LiteralKind::Symbol(existing))
        | (LiteralKind::InstanceName(new), LiteralKind::InstanceName(existing)) => new == existing,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::functions::GenericFunction;

    /// A method with parameters `p0`, `p1`, ... that have these queries.
    fn method(queries: &[&str]) -> RegisteredMethod {
        let parse = |query: &&str| {
            let parsed = ferric_rules_parser::parse_sexprs(query, ferric_rules_parser::FileId(0));
            Some(ferric_rules_parser::interpret_action_expr(&parsed.exprs[0]).unwrap())
        };
        RegisteredMethod {
            index: 0,
            parameters: (0..queries.len()).map(|i| format!("p{i}")).collect(),
            type_restrictions: vec![Vec::new(); queries.len()],
            parameter_queries: queries.iter().map(parse).collect(),
            wildcard_parameter: None,
            wildcard_type_restrictions: Vec::new(),
            wildcard_query: None,
            body: Vec::new(),
        }
    }

    /// A long query costs a later method no more than what the two share.
    #[test]
    fn comparing_queries_stops_at_the_first_difference() {
        let mut generic = GenericFunction::new("g".into());
        generic
            .define_method(None, method(&["(a ?p0)", "(b ?p1)", "(c ?p2)"]))
            .unwrap();
        for (queries, compared) in [
            (&["(a ?p0)", "(b ?p1)", "(z ?p2)"][..], 1),
            (&["(a ?p0)", "(y ?p1)", "(z ?p2)"], 1),
            (&["(a ?p1)", "(y ?p1)", "(z ?p2)"], 0),
            (&["(x ?p0)", "(y ?p1)"], 0),
        ] {
            let names_compared = Cell::new(0);
            let same_callable = |_: &str, _: &str| {
                names_compared.set(names_compared.get() + 1);
                false
            };
            let names = QueryNames {
                same_callable: &same_callable,
                ..QueryNames::AS_WRITTEN
            };
            generic.placement(None, &method(queries), names);
            assert_eq!(names_compared.get(), compared, "{queries:?}");
        }
    }
}
