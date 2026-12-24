//! Cases of a `switch` that CLIPS 6.30 takes for the same (PRCDRPSR3).
//!
//! CLIPS compares the values of the cases as parsed expressions. By then the
//! calls in them have been resolved, and the variables that their own loops and
//! fact queries declare are references by position. Each value is written here
//! in a form that has the same text exactly if CLIPS finds the expressions the
//! same, so that a long `switch` is checked in linear time.

use std::collections::HashSet;
use std::fmt::Write as _;

use ferric_rules_parser::{ActionExpr, FunctionCall, Span};

use crate::engine::Engine;
use crate::fact_initializer::expression_span;
use crate::modules::ModuleId;
use crate::query_identity::branch_actions;
use crate::variable_validation::variable_name;

impl Engine {
    /// Refuse a `switch`, written in `module`, at the first case whose value an
    /// earlier case has too.
    pub(crate) fn duplicate_case(
        &self,
        expression: &ActionExpr,
        module: ModuleId,
    ) -> Result<(), (Span, String)> {
        let ActionExpr::Switch { cases, .. } = expression else {
            return Ok(());
        };
        let mut seen = HashSet::with_capacity(cases.len());
        for (value, _) in cases {
            let mut identity = Identity {
                engine: self,
                module,
                locals: Vec::new(),
                text: String::new(),
            };
            match value {
                // Only here does CLIPS tell `$?x` from `?x`.
                ActionExpr::Variable(name, _) => identity.name('?', name),
                _ => identity.expression(value),
            }
            if !seen.insert(identity.text) {
                return Err((
                    expression_span(value),
                    "[PRCDRPSR3] Duplicate case found in switch function.".to_owned(),
                ));
            }
        }
        Ok(())
    }
}

/// Writes an expression so that identical ones have the same text.
struct Identity<'a> {
    engine: &'a Engine,
    module: ModuleId,
    /// The variables that the enclosing loops and fact queries of the expression
    /// declare, outermost first.
    locals: Vec<String>,
    text: String,
}

impl Identity<'_> {
    /// Source names can hold any character, so quote them.
    fn name(&mut self, kind: char, name: &str) {
        self.text.push(kind);
        let _ = write!(self.text, "{name:?}");
    }

    fn list<'e>(&mut self, expressions: impl IntoIterator<Item = &'e ActionExpr>) {
        self.text.push('(');
        for expression in expressions {
            self.expression(expression);
        }
        self.text.push(')');
    }

    /// The actions of a form that declares `variables` for them.
    fn body<'e>(
        &mut self,
        variables: impl IntoIterator<Item = String>,
        actions: impl IntoIterator<Item = &'e ActionExpr>,
    ) {
        let outer = self.locals.len();
        self.locals.extend(variables);
        self.list(actions);
        self.locals.truncate(outer);
    }

    /// The actions after a `then` or an `else`.
    fn branch(&mut self, actions: &[ActionExpr]) {
        let (grouped, actions) = branch_actions(actions);
        self.text.push(if grouped { '{' } else { '-' });
        self.list(actions);
    }

    fn call(&mut self, call: &FunctionCall) {
        let name = crate::parse_qualified_name(&call.name).ok();
        let owner = name
            .as_ref()
            .and_then(|name| self.engine.callable_owner(self.module, name));
        match (name, owner) {
            (Some(name), Some(owner)) => {
                let _ = write!(self.text, "{}::", owner.0);
                self.name('.', name.local_name());
            }
            _ => self.name('.', &call.name),
        }
        self.list(&call.args);
    }

    fn expression(&mut self, expression: &ActionExpr) {
        self.text.push(' ');
        match expression {
            ActionExpr::Literal(literal) => {
                let _ = write!(self.text, "{:?}", literal.value);
            }
            ActionExpr::Variable(name, _) => {
                let name = variable_name(name);
                match self.locals.iter().rposition(|local| local == name) {
                    Some(position) => {
                        let _ = write!(self.text, "#{position}");
                    }
                    None => self.name('?', name),
                }
            }
            ActionExpr::GlobalVariable(name, _) => self.name('*', name),
            ActionExpr::FunctionCall(call) => self.call(call),
            ActionExpr::If {
                condition,
                then_actions,
                else_actions,
                ..
            } => {
                self.text.push_str("if");
                self.expression(condition);
                self.branch(then_actions);
                if !else_actions.is_empty() {
                    self.branch(else_actions);
                }
            }
            ActionExpr::While {
                condition, body, ..
            } => {
                self.text.push_str("while");
                self.expression(condition);
                self.list(body);
            }
            ActionExpr::LoopForCount {
                var_name,
                start,
                end,
                body,
                ..
            } => {
                self.text.push_str("loop-for-count");
                self.expression(start);
                self.expression(end);
                self.body([var_name.clone().unwrap_or_default()], body);
            }
            ActionExpr::Progn {
                var_name,
                list_expr,
                body,
                foreach,
                ..
            } => {
                self.text
                    .push_str(ferric_rules_parser::field_loop_name(*foreach));
                self.expression(list_expr);
                self.body([var_name.clone(), format!("{var_name}-index")], body);
            }
            ActionExpr::QueryAction {
                name,
                bindings,
                query,
                body,
                ..
            } => {
                self.text.push_str(name);
                for binding in bindings {
                    self.list(&binding.restrictions);
                }
                let members = bindings.iter().map(|binding| binding.variable.clone());
                self.body(members, std::iter::once(&**query).chain(body));
            }
            ActionExpr::Switch {
                expr,
                cases,
                default,
                ..
            } => {
                self.text.push_str("switch");
                self.expression(expr);
                for (value, body) in cases {
                    self.expression(value);
                    self.list(body);
                }
                if let Some(body) = default {
                    self.text.push_str("default");
                    self.list(body);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Engine, EngineConfig};

    /// CLIPS 6.30 agrees with every line.
    #[test]
    fn cases_are_the_same_if_clips_parses_them_to_the_same_expression() {
        for (first, second, same) in [
            ("1", "1", true),
            ("1", "01", true),
            ("1", "1.0", false),
            ("0.0", "-0.0", false),
            ("a", "\"a\"", false),
            ("a", "[a]", false),
            ("?x", "?x", true),
            ("?x", "$?x", false),
            ("(length$ ?x)", "(length$ $?x)", true),
            ("?x", "?y", false),
            ("?*g*", "?*g*", true),
            ("(own 1)", "(MAIN::own 1)", true),
            ("(own 1)", "(own 1 1)", false),
            ("(own 1 (own))", "(own (own) 1)", false),
            ("(own (own 1))", "(own (own) 1)", false),
            ("(own \"a) (b\")", "(own a b)", false),
            ("(progn$ (?a ?x) ?a)", "(progn$ (?b ?x) ?b)", true),
            (
                "(progn$ (?a ?x) ?a-index)",
                "(progn$ (?b ?x) ?b-index)",
                true,
            ),
            ("(progn$ (?a ?x) ?a)", "(progn$ (?b ?x) ?x)", false),
            ("(progn$ (?a ?x) ?a)", "(foreach ?a ?x ?a)", false),
            (
                "(progn$ (?a ?x) (progn$ (?b ?x) ?a))",
                "(progn$ (?b ?x) (progn$ (?a ?x) ?b))",
                true,
            ),
            (
                "(progn$ (?a ?x) (progn$ (?b ?x) ?a))",
                "(progn$ (?a ?x) (progn$ (?b ?x) ?b))",
                false,
            ),
            (
                "(any-factp ((?a t)) ?a:v)",
                "(any-factp ((?b t)) ?b:v)",
                true,
            ),
            (
                "(any-factp ((?a t)) ?a:v)",
                "(find-fact ((?a t)) ?a:v)",
                false,
            ),
            ("(if 1 then 1 2)", "(if 1 then (progn 1 2))", true),
            ("(if 1 then 1)", "(if 1 then (progn 1))", false),
            ("(if 1 then 1)", "(if 1 then 1 else)", false),
            ("(assert (a 1))", "(assert (a 1))", true),
            (
                "(switch 1 (case 1 then 2))",
                "(switch 1 (case 1 then 2))",
                true,
            ),
            (
                "(switch 1 (case 1 then 2))",
                "(switch 1 (default 2))",
                false,
            ),
        ] {
            let mut engine = Engine::new(EngineConfig::default());
            engine
                .load_str(
                    "(deftemplate t (slot v)) (defglobal ?*g* = 1) (deffunction own ($?x) ?x)",
                )
                .unwrap();
            let source = format!(
                "(deffunction f (?y $?x) (switch 1 (case {first} then a) (case {second} then b)))"
            );
            let result = engine.load_str(&source);
            assert_eq!(result.is_err(), same, "{first} {second}: {result:?}");
            if let Err(errors) = result {
                assert!(errors[0].to_string().contains("[PRCDRPSR3]"), "{errors:?}");
            }
        }
    }
}
