//! The part of a form that comes before an error in it.
//!
//! CLIPS reads a construct piece by piece, and what it has read stays even if an
//! error follows: relations are declared and globals are defined. Interpretation
//! of a form returns only the error. To get the part before it, the source is cut
//! off there and interpreted again. A special form that ends too early for this is
//! completed with a keyword, or left out if nothing in it has been read. A static
//! default that is cut off becomes a dynamic one, because CLIPS evaluates it only
//! once it has read the whole attribute.

use super::{
    interpret_action_expr_with, interpret_constructs_with, single_variable, ActionExpr, Atom,
    Construct, InterpretError, InterpretErrorKind, InterpreterConfig, SExpr, Span, Templates,
};

/// How often to look for an error before the last one. Interpretation finds errors
/// nearly in the order of the source: it looks for a few keywords first.
const MAX_CUTS: usize = 8;

/// Interpret the part of a construct before `error`, which
/// [`interpret_constructs_with`] has reported for it. Also return the offset at
/// which the part ends. The forms that enclose the error have the span that they
/// have in the source, which ends after it.
///
/// Returns `None` if there is nothing to interpret, or if the form exceeds the
/// shared nesting limit.
#[must_use]
pub fn interpret_construct_before(
    form: &SExpr,
    error: &InterpretError,
    templates: Templates<'_>,
) -> Option<(Construct, usize)> {
    interpret_before(form, error, Role::Construct, templates, |part| {
        let config = InterpreterConfig { strict: true };
        let mut result = interpret_constructs_with(std::slice::from_ref(part), &config, templates);
        match result.errors.pop() {
            Some(error) => Err(error),
            None => Ok(result.constructs.pop()),
        }
    })
    .and_then(|(construct, end)| Some((construct?, end)))
}

/// Like [`interpret_construct_before`], for an expression and an error of
/// [`interpret_action_expr_with`].
#[must_use]
pub fn interpret_action_expr_before(
    expr: &SExpr,
    error: &InterpretError,
    templates: Templates<'_>,
) -> Option<(ActionExpr, usize)> {
    interpret_before(expr, error, Role::Expression, templates, |part| {
        interpret_action_expr_with(part, templates)
    })
}

fn interpret_before<T>(
    form: &SExpr,
    error: &InterpretError,
    role: Role,
    templates: Templates<'_>,
    interpret: impl Fn(&SExpr) -> Result<T, InterpretError>,
) -> Option<(T, usize)> {
    // Cutting is recursive.
    if form.nesting_depth_violation().is_some() {
        return None;
    }
    let mut end = reading_end(error);
    for _ in 0..MAX_CUTS {
        let part = Cut { end, templates }.part(form, role)?;
        match interpret(&part) {
            Ok(part) => return Some((part, end)),
            Err(error) => {
                let earlier = reading_end(&error);
                if earlier >= end {
                    return None;
                }
                end = earlier;
            }
        }
    }
    None
}

/// The offset at which reading ends: where something is wrong, or at the end of
/// the form in which something is missing.
fn reading_end(error: &InterpretError) -> usize {
    match error.kind {
        InterpretErrorKind::MissingElement | InterpretErrorKind::ExpectedExpression => {
            error.span.end.offset.saturating_sub(1)
        }
        _ => error.span.start.offset,
    }
}

/// What a list stands for, which decides what the lists in it are and what it
/// needs to be complete.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Construct,
    Expression,
    /// A fact to assert.
    Fact,
    /// A slot of a fact: a name and values.
    Slot,
    /// A `case` or `default` of a `switch`.
    Clause,
    /// The members of a fact query.
    Members,
    /// The range or list of a loop, a member of a fact query, or a parameter of a
    /// method: a variable and expressions.
    Binding,
    /// The parameters of a method.
    Parameters,
    /// A conditional element.
    Pattern,
    /// A slot of a pattern: a name and constraints.
    PatternSlot,
    /// A `declare`, or a slot of a deftemplate.
    Attributes,
    /// An item of [`Role::Attributes`]: a name and values.
    Attribute,
    /// A list that holds no expressions.
    Other,
}

struct Cut<'a> {
    end: usize,
    templates: Templates<'a>,
}

impl Cut<'_> {
    /// The part of `expr` before the end, if it is of any use.
    fn part(&self, expr: &SExpr, role: Role) -> Option<SExpr> {
        if expr.span().end.offset <= self.end {
            return Some(expr.clone());
        }
        let SExpr::List(items, span) = expr else {
            return None;
        };
        let mut part = Vec::new();
        let mut in_body = false;
        for (index, item) in items.iter().enumerate() {
            let item_role = if in_body {
                Role::Expression
            } else {
                self.role(role, items, index)
            };
            let Some(cut) = self.part(item, item_role) else {
                break;
            };
            part.push(cut);
            in_body = in_body || role == Role::Construct && precedes_body(items, item);
        }
        complete(role, &mut part, *span).then(|| SExpr::List(part, *span))
    }

    /// The role of the item at `index` of a list, which is not in the body of a
    /// construct.
    fn role(&self, list: Role, items: &[SExpr], index: usize) -> Role {
        let head = items[0].as_symbol().unwrap_or_default();
        let starts_with_variable = |item: &SExpr| {
            let first = item.as_list().and_then(<[_]>::first);
            first.is_some_and(|first| single_variable(first).is_some())
        };
        match list {
            Role::Construct => match head {
                "defrule" => {
                    let name = items[index].as_list().and_then(<[_]>::first);
                    if name.and_then(SExpr::as_symbol) == Some("declare") {
                        Role::Attributes
                    } else {
                        Role::Pattern
                    }
                }
                "deffacts" => Role::Fact,
                "deftemplate" => Role::Attributes,
                "defglobal" => Role::Expression,
                "defmethod" => Role::Parameters,
                _ => Role::Other,
            },
            Role::Expression => match (head, index) {
                ("assert", _) => Role::Fact,
                ("modify" | "duplicate", 2..) => Role::Slot,
                ("switch", 2..) => Role::Clause,
                ("loop-for-count" | "progn$", 1) if starts_with_variable(&items[1]) => {
                    Role::Binding
                }
                (name, 1) if is_query(name) => Role::Members,
                _ => Role::Expression,
            },
            Role::Fact if (self.templates)(head) => Role::Slot,
            Role::Fact | Role::Slot | Role::Clause | Role::Binding | Role::Attribute => {
                Role::Expression
            }
            Role::Members | Role::Parameters => Role::Binding,
            Role::Pattern if is_conditional(head) => Role::Pattern,
            Role::Pattern if head == "test" => Role::Expression,
            Role::Pattern | Role::PatternSlot => {
                if index > 0 && introduces_call(&items[index - 1]) {
                    Role::Expression
                } else if list == Role::Pattern {
                    Role::PatternSlot
                } else {
                    Role::Other
                }
            }
            Role::Attributes => Role::Attribute,
            Role::Other => Role::Other,
        }
    }
}

/// Whether the actions of a construct come after `item`: the `=>` of a rule, or the
/// parameters of a callable.
fn precedes_body(construct: &[SExpr], item: &SExpr) -> bool {
    match construct[0].as_symbol() {
        Some("defrule") => item.as_symbol() == Some("=>"),
        Some("deffunction" | "defmethod") => item.as_list().is_some(),
        _ => false,
    }
}

/// Make the items of a list that has been cut off complete enough to be
/// interpreted. Returns whether that is possible.
fn complete(role: Role, items: &mut Vec<SExpr>, span: Span) -> bool {
    let symbol = |name: &str| SExpr::Atom(Atom::Symbol(name.to_owned()), span);
    let head = items.first().and_then(SExpr::as_symbol).unwrap_or_default();
    let head = head.to_owned();
    match role {
        Role::Construct => match head.as_str() {
            "defrule" => {
                if !items.iter().any(|item| item.as_symbol() == Some("=>")) {
                    drop_unfinished_address(items);
                    items.push(symbol("=>"));
                }
                true
            }
            // Each global has a name, a `=` and a value. A module may precede them.
            "defglobal" => {
                let module = items.get(1).is_some_and(|item| item.as_symbol().is_some());
                let start = 1 + usize::from(module);
                let globals = items.len().saturating_sub(start) / 3;
                items.truncate(start + 3 * globals);
                globals > 0
            }
            // These need their parameters.
            "deffunction" | "defmethod" => items.iter().any(|item| item.as_list().is_some()),
            "deffacts" | "deftemplate" => true,
            _ => false,
        },
        Role::Expression => {
            let next = match head.as_str() {
                "if" => Some("then"),
                "while" | "loop-for-count" => Some("do"),
                name if is_query(name) => Some("TRUE"),
                _ => None,
            };
            let needed = match head.as_str() {
                "foreach" => 3,
                "progn$" | "switch" | "bind" | "modify" | "duplicate" | "assert" => 2,
                _ => 1 + usize::from(next.is_some()),
            };
            if let Some(next) = next.filter(|_| items.len() == needed) {
                items.push(symbol(next));
            }
            !head.is_empty() && items.len() >= needed
        }
        Role::Clause => {
            if head == "case" && items.len() == 2 {
                items.push(symbol("then"));
            }
            head == "default" || items.len() > 2
        }
        Role::Pattern if is_conditional(&head) => {
            drop_unfinished_address(items);
            // `not` allows one pattern, and `forall` needs two.
            items[0] = symbol("and");
            items.len() > 1
        }
        Role::Fact | Role::Slot | Role::Pattern | Role::PatternSlot => {
            while items.last().is_some_and(|item| {
                introduces_call(item) || matches!(item.as_atom(), Some(Atom::Connective(_)))
            }) {
                items.pop();
            }
            items.len() > usize::from(head == "test")
        }
        Role::Members => !items.is_empty(),
        Role::Binding | Role::Attributes => items.len() > 1,
        Role::Attribute => {
            if head == "default" {
                items[0] = symbol("default-dynamic");
            }
            items.len() > 1 && matches!(&*head, "default" | "default-dynamic" | "salience")
        }
        Role::Parameters => true,
        Role::Other => false,
    }
}

/// Drop a `?variable` or `?variable <-` after which no pattern follows.
fn drop_unfinished_address(items: &mut Vec<SExpr>) {
    if items.last().and_then(SExpr::as_symbol) == Some("<-") {
        items.pop();
    }
    if items
        .last()
        .is_some_and(|item| single_variable(item).is_some())
    {
        items.pop();
    }
}

/// Whether a function call has to follow in a field.
fn introduces_call(item: &SExpr) -> bool {
    matches!(item.as_symbol(), Some("=" | ":"))
}

fn is_query(name: &str) -> bool {
    matches!(
        name,
        "do-for-fact"
            | "do-for-all-facts"
            | "delayed-do-for-all-facts"
            | "any-factp"
            | "find-fact"
            | "find-all-facts"
    )
}

fn is_conditional(name: &str) -> bool {
    matches!(name, "and" | "or" | "not" | "exists" | "forall" | "logical")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{interpret_action_expr, interpret_constructs, parse_sexprs, FileId};
    use proptest::prelude::*;

    const NONE: Templates<'static> = &|_| false;

    /// The tokens of `source` that the part of its one form before the error has.
    fn part_of(source: &str) -> Option<String> {
        let parsed = parse_sexprs(source, FileId(0));
        let [form] = &parsed.exprs[..] else {
            panic!("{source}: {parsed:?}");
        };
        let result = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
        let [error] = &result.errors[..] else {
            panic!("{source}: {result:?}");
        };
        let (_, end) = interpret_construct_before(form, error, NONE)?;
        let part = Cut {
            end,
            templates: NONE,
        }
        .part(form, Role::Construct)?;
        Some(text(&part))
    }

    fn text(expr: &SExpr) -> String {
        match expr {
            SExpr::List(items, _) => {
                let items: Vec<_> = items.iter().map(text).collect();
                format!("({})", items.join(" "))
            }
            SExpr::Atom(atom, _) => match atom {
                Atom::Symbol(name) => name.clone(),
                Atom::Integer(value) => value.to_string(),
                Atom::SingleVar(name) => format!("?{name}"),
                Atom::GlobalVar(name) => format!("?*{name}*"),
                atom => format!("{atom:?}"),
            },
        }
    }

    #[test]
    fn a_form_is_cut_off_at_the_error_and_completed() {
        for (source, part) in [
            ("(defrule r (a) => (f) (if))", "(defrule r (a) => (f))"),
            (
                "(defrule r (a) (b x (c)) (d) =>)",
                "(defrule r (a) (b x) =>)",
            ),
            ("(defrule r (a) (b))", "(defrule r (a) (b) =>)"),
            ("(defrule r (not (a) (b)) =>)", "(defrule r (and (a)) =>)"),
            (
                "(defrule r (a) ?f <- (b) ?g <- 5 =>)",
                "(defrule r (a) ?f <- (b) =>)",
            ),
            (
                "(defrule r (exists (and (a) (or))) (b) =>)",
                "(defrule r (and (and (a))) =>)",
            ),
            (
                "(defrule r (declare (salience (+ 1 (f) ()))) =>)",
                "(defrule r (declare (salience (+ 1 (f)))) =>)",
            ),
            (
                "(deffunction f (?x) (if (g) (h)))",
                "(deffunction f (?x) (if (g) then))",
            ),
            (
                "(deffunction f () (if (g) then 1 else (h) () 2))",
                "(deffunction f () (if (g) then 1 else (h)))",
            ),
            ("(deffunction f () (if))", "(deffunction f ())"),
            ("(deffunction f (?x 5) (g))", ""),
            (
                "(deffunction f () (while (g)) (h))",
                "(deffunction f () (while (g) do))",
            ),
            (
                "(deffunction f () (loop-for-count (?i 1 2 3) do (g)))",
                "(deffunction f () (loop-for-count (?i 1 2) do))",
            ),
            (
                "(deffunction f () (switch (g) (case 1 (h))))",
                "(deffunction f () (switch (g) (case 1 then)))",
            ),
            (
                "(deffunction f () (switch 1 (case 1 then (g) ()) (default 2)))",
                "(deffunction f () (switch 1 (case 1 then (g))))",
            ),
            (
                "(deffunction f () (any-factp ((?f a) (?g (h) ()))))",
                "(deffunction f () (any-factp ((?f a) (?g (h))) TRUE))",
            ),
            (
                "(deffunction f () (foreach ?i (g ()) (h)))",
                "(deffunction f () (foreach ?i (g)))",
            ),
            (
                "(deffunction f () (assert (a 1 = 2)))",
                "(deffunction f () (assert (a 1)))",
            ),
            (
                "(defmethod m ((?x INTEGER (g)) (?y FLOAT (h ())) (?z)) 1)",
                "(defmethod m ((?x INTEGER (g)) (?y FLOAT (h))))",
            ),
            (
                "(defglobal M ?*a* = 1 ?*b* = (f ()) ?*c* = 3)",
                "(defglobal M ?*a* = 1 ?*b* = (f))",
            ),
            ("(defglobal ?*a* = 1 ?*b* 2)", "(defglobal ?*a* = 1)"),
            (
                "(deffacts d (a 1) (b 1 (f) (if)) (c))",
                "(deffacts d (a 1) (b 1 (f)))",
            ),
            (
                "(deftemplate t (slot a) (slot b (default (f 1 ())) (type SYMBOL)))",
                "(deftemplate t (slot a) (slot b (default-dynamic (f 1))))",
            ),
            (
                "(deftemplate t (multislot a (default (f 1) (g) ?NONE)) (slot b))",
                "(deftemplate t (multislot a (default-dynamic (f 1) (g))))",
            ),
            (
                "(deftemplate t (slot a (default (f 1)) (range)))",
                "(deftemplate t (slot a (default (f 1))))",
            ),
            ("(defmodule M (export ?ALL) (import))", ""),
            ("(defrule)", ""),
        ] {
            assert_eq!(part_of(source).unwrap_or_default(), part, "{source}");
        }
    }

    /// The parser looks for `=>` before it reads the patterns.
    #[test]
    fn an_error_that_is_found_later_can_come_first() {
        assert_eq!(
            part_of("(defrule r (a) (b &) (c))").unwrap(),
            "(defrule r (a) (b) =>)"
        );
    }

    #[test]
    fn slots_of_known_templates_can_be_named_like_special_forms() {
        let source = "(assert (t (if (f) ())))";
        let parsed = parse_sexprs(source, FileId(0));
        let is_template: Templates<'_> = &|name| name == "t";
        let error = interpret_action_expr_with(&parsed.exprs[0], is_template).unwrap_err();
        let (part, end) =
            interpret_action_expr_before(&parsed.exprs[0], &error, is_template).unwrap();
        assert_eq!(&source[end..], "())))");
        let ActionExpr::FunctionCall(assert) = part else {
            panic!("{part:?}");
        };
        let ActionExpr::FunctionCall(fact) = &assert.args[0] else {
            panic!("{assert:?}");
        };
        assert!(
            matches!(&fact.args[..], [ActionExpr::FunctionCall(slot)] if slot.name == "if" && slot.args.len() == 1),
            "{fact:?}"
        );
    }

    /// Forms can be built in code, so the error can be that of another form.
    #[test]
    fn a_form_beyond_the_nesting_limit_has_no_part() {
        let parsed = parse_sexprs("(defrule r => (if)) (if)", FileId(0));
        let [rule, call] = &parsed.exprs[..] else {
            panic!("{parsed:?}");
        };
        let mut errors = interpret_constructs(&parsed.exprs[..1], &InterpreterConfig::default());
        let rule_error = errors.errors.remove(0);
        let call_error = interpret_action_expr(call).unwrap_err();
        assert!(interpret_construct_before(rule, &rule_error, NONE).is_some());

        let mut deep = call.clone();
        for _ in 0..100_000 {
            deep = SExpr::List(vec![deep], rule.span());
        }
        assert!(interpret_action_expr_before(&deep, &call_error, NONE).is_none());
        assert!(interpret_construct_before(&deep, &rule_error, NONE).is_none());
    }

    fn arb_form() -> impl Strategy<Value = String> {
        let atom = prop::sample::select(vec![
            "a", "1", "?x", "$?y", "?*g*", "$?*g*", "?", "=", ":", "&", "~", "<-", "=>", "then",
            "do", "else", "case", "default", "declare", "slot", "?ALL", "\"s\"",
        ]);
        let head = prop::sample::select(vec![
            "a",
            "if",
            "while",
            "loop-for-count",
            "progn$",
            "foreach",
            "switch",
            "case",
            "default",
            "any-factp",
            "do-for-fact",
            "assert",
            "modify",
            "bind",
            "and",
            "not",
            "exists",
            "test",
            "declare",
            "salience",
            "slot",
            "?x",
            "",
        ]);
        atom.prop_map(str::to_owned)
            .prop_recursive(5, 40, 5, move |inner| {
                (head.clone(), prop::collection::vec(inner, 0..5))
                    .prop_map(|(head, items)| format!("({head} {})", items.join(" ")))
            })
    }

    proptest! {
        /// Any form can be cut off, and what is left ends at the error.
        #[test]
        fn the_part_before_any_error_can_be_interpreted(
            head in prop::sample::select(vec![
                "defrule r", "deftemplate t", "deffacts d", "deffunction f (?x)",
                "defmethod m ((?x INTEGER (f)))", "defmethod m", "defglobal ?*a* =", "defmodule M",
            ]),
            items in prop::collection::vec(arb_form(), 0..6),
        ) {
            let source = format!("({head} {})", items.join(" "));
            let parsed = parse_sexprs(&source, FileId(0));
            prop_assert!(parsed.errors.is_empty());
            let form = &parsed.exprs[0];
            let result = interpret_constructs(&parsed.exprs, &InterpreterConfig::default());
            if let Some(error) = result.errors.first() {
                if let Some((_, end)) = interpret_construct_before(form, error, NONE) {
                    prop_assert!(end <= reading_end(error), "{source}");
                }
            }
            for item in form.as_list().unwrap() {
                if let Err(error) = interpret_action_expr(item) {
                    if let Some((_, end)) = interpret_action_expr_before(item, &error, NONE) {
                        prop_assert!(end <= reading_end(&error), "{source}");
                    }
                }
            }
        }
    }
}
