//! Load-time checks that every variable a construct reads is defined.
//!
//! CLIPS 6.30 resolves variables when it parses a construct. Parameters, the
//! variables of a rule's conditions and every name the construct binds are
//! visible in its whole body, wherever the `bind` is written: a read that runs
//! before its `bind` is a run-time error. Loop variables and fact-query members
//! are visible only inside their form. Conditions read only what an earlier
//! condition of the same scope binds.
//!
//! The same scopes decide whether a `modify` or `duplicate` changes a fact that
//! a rule's pattern matched, whose template CLIPS then checks at load too.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use ferric_rules_core::{SymbolTable, TemplateId, Value};
use ferric_rules_parser::{
    Action, ActionExpr, Constraint, FunctionCall, LiteralKind, Pattern, RuleConstruct, SExpr, Span,
};

use crate::evaluator::RuntimeExpr;
use crate::loader::LoadError;
use crate::modules::ModuleId;
use crate::Engine;

/// A name without the `$?` of a multifield spelling, which names the same
/// variable.
pub(crate) fn variable_name(name: &str) -> &str {
    name.strip_prefix("$?").unwrap_or(name)
}

/// The variable that a `bind` call assigns, unless it assigns a global.
fn bound_variable(call: &FunctionCall) -> Option<&str> {
    match call.args.first() {
        Some(ActionExpr::Variable(name, _)) if call.name == "bind" => Some(variable_name(name)),
        _ => None,
    }
}

/// Every variable that `expressions` bind, in any branch or position.
fn bound_variables<'a>(
    engine: &Engine,
    module: ModuleId,
    mut pending: Vec<&'a ActionExpr>,
) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    while let Some(expression) = pending.pop() {
        if let ActionExpr::FunctionCall(call) = expression {
            names.extend(bound_variable(call));
            pending.extend(crate::effects::evaluated_arguments(engine, module, call));
        } else {
            expression.push_children(&mut pending);
        }
    }
    names
}

/// A read of a variable that its construct does not define.
pub(crate) struct UndefinedVariable {
    /// `member:slot` for a compact slot reference outside a query of `member`.
    pub name: String,
    pub span: Span,
}

impl UndefinedVariable {
    pub(crate) fn into_error(self, construct: &str) -> LoadError {
        Engine::compile_error_at(
            &self.span,
            &format!(
                "[PRCCODE3] Undefined variable {} referenced in {construct}",
                self.name
            ),
        )
    }
}

/// What makes a body invalid.
pub(crate) enum InvalidBody {
    Undefined(UndefinedVariable),
    /// A `modify` or `duplicate` that cannot suit the template of its target.
    Slots(LoadError),
}

impl InvalidBody {
    pub(crate) fn into_error(self, construct: &str) -> LoadError {
        match self {
            Self::Undefined(undefined) => undefined.into_error(construct),
            Self::Slots(error) => error,
        }
    }
}

/// The member and slot of a compact `?member:slot` reference, which the parser
/// keeps as a call on the member's name, and the location of the reference.
fn slot_reference(call: &FunctionCall) -> Option<(&str, &str, Span)> {
    match call.args.as_slice() {
        [ActionExpr::Variable(member, span), ActionExpr::Literal(slot)]
            if call.name == crate::evaluator::COMPACT_FACT_SLOT_REF =>
        {
            match &slot.value {
                LiteralKind::Symbol(slot) => Some((member, slot, *span)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Replace each `?member:slot` of a rule's actions that no query of `member`
/// encloses by the ordinary variable that CLIPS takes it for. The references
/// that remain never read the address of a pattern with the member's name.
pub(crate) fn resolve_slot_references(actions: &mut [Action]) {
    for action in actions {
        resolve_all(&mut action.call.args, &mut Vec::new());
    }
}

fn resolve_all(expressions: &mut [ActionExpr], members: &mut Vec<String>) {
    for expression in expressions {
        resolve(expression, members);
    }
}

fn resolve(expression: &mut ActionExpr, members: &mut Vec<String>) {
    match expression {
        ActionExpr::FunctionCall(call) => {
            let Some((member, slot, _)) = slot_reference(call) else {
                return resolve_all(&mut call.args, members);
            };
            if !members.iter().any(|name| name == member) {
                *expression = ActionExpr::Variable(format!("{member}:{slot}"), call.span);
            }
        }
        ActionExpr::If {
            condition,
            then_actions,
            else_actions,
            ..
        } => {
            resolve(condition, members);
            resolve_all(then_actions, members);
            resolve_all(else_actions, members);
        }
        ActionExpr::While {
            condition, body, ..
        } => {
            resolve(condition, members);
            resolve_all(body, members);
        }
        ActionExpr::LoopForCount {
            start, end, body, ..
        } => {
            resolve(start, members);
            resolve(end, members);
            resolve_all(body, members);
        }
        ActionExpr::Progn {
            list_expr, body, ..
        } => {
            resolve(list_expr, members);
            resolve_all(body, members);
        }
        ActionExpr::QueryAction {
            bindings,
            query,
            body,
            ..
        } => {
            for binding in bindings.iter_mut() {
                resolve_all(&mut binding.restrictions, members);
            }
            let outer = members.len();
            members.extend(bindings.iter().map(|binding| binding.variable.clone()));
            resolve(query, members);
            resolve_all(body, members);
            members.truncate(outer);
        }
        ActionExpr::Switch {
            expr,
            cases,
            default,
            ..
        } => {
            resolve(expr, members);
            for (value, body) in cases {
                resolve(value, members);
                resolve_all(body, members);
            }
            resolve_all(default.as_deref_mut().unwrap_or_default(), members);
        }
        ActionExpr::Literal(_) | ActionExpr::Variable(..) | ActionExpr::GlobalVariable(..) => {}
    }
}

type BodyResult = Result<(), InvalidBody>;

/// Which reads [`Body`] reports.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckedReads {
    All,
    /// Only those in the predicates of `any-factp`, `find-fact` and
    /// `find-all-facts`: a root expression resolves its other reads as it runs.
    ResultQueries,
}

/// A variable visible only inside the form that introduces it.
enum Lexical<'a> {
    LoopCount(&'a str),
    /// The field of a `progn$` or `foreach`, which also defines `NAME-index`.
    Field(&'a str),
    Member(&'a str),
}

impl Lexical<'_> {
    fn defines(&self, read: &str) -> bool {
        match self {
            Self::LoopCount(name) | Self::Member(name) => *name == read,
            Self::Field(name) => *name == read || read.strip_suffix("-index") == Some(name),
        }
    }
}

struct Body<'a> {
    engine: &'a Engine,
    module: ModuleId,
    /// The templates of the facts that a rule's pattern addresses name.
    fact_templates: HashMap<&'a str, TemplateId>,
    /// Names defined outside the checked expressions.
    names: &'a HashSet<String>,
    /// Names that the checked expressions themselves bind.
    bound: HashSet<&'a str>,
    lexical: Vec<Lexical<'a>>,
}

/// Find a read of a variable that a callable's body does not define. `names`
/// are its parameters.
pub(crate) fn check_body<'a>(
    engine: &'a Engine,
    module: ModuleId,
    body: impl Iterator<Item = &'a ActionExpr> + Clone,
    names: &'a HashSet<String>,
    checked: CheckedReads,
) -> BodyResult {
    let bound = bound_variables(engine, module, body.clone().collect());
    Body::new(engine, module, names, bound).check_all(body, checked)
}

/// Like [`check_body`], for the actions of a rule without disjunctions, whose
/// conditions define `names`. As CLIPS does, also check the slots that a
/// `modify` or `duplicate` supplies to a fact that `patterns` matched.
pub(crate) fn check_actions<'a>(
    engine: &'a Engine,
    module: ModuleId,
    actions: &'a [Action],
    patterns: &[&'a Pattern],
    names: &'a HashSet<String>,
) -> BodyResult {
    let arguments = actions
        .iter()
        .flat_map(|action| crate::effects::evaluated_arguments(engine, module, &action.call));
    let mut bound = bound_variables(engine, module, arguments.collect());
    bound.extend(
        actions
            .iter()
            .filter_map(|action| bound_variable(&action.call)),
    );
    let mut body = Body::new(engine, module, names, bound);
    for pattern in patterns {
        let Pattern::Assigned {
            variable, pattern, ..
        } = pattern
        else {
            continue;
        };
        let relation = match pattern.as_ref() {
            Pattern::Ordered(ordered) => &ordered.relation,
            Pattern::Template(template) => &template.template,
            _ => continue,
        };
        if let Ok(template) = engine.resolve_template_id(relation, module) {
            body.fact_templates.entry(variable).or_insert(template);
        }
    }
    actions
        .iter()
        .try_for_each(|action| body.check_call(&action.call, CheckedReads::All))
}

/// Find a read of a variable outside `names` in an expression that cannot read
/// what it binds: a condition, a deffacts field or a slot default.
pub(crate) fn check_closed_expression<'a>(
    engine: &'a Engine,
    module: ModuleId,
    expression: &'a ActionExpr,
    names: &'a HashSet<String>,
) -> BodyResult {
    Body::new(engine, module, names, HashSet::new()).check(expression, CheckedReads::All)
}

impl<'a> Body<'a> {
    fn new(
        engine: &'a Engine,
        module: ModuleId,
        names: &'a HashSet<String>,
        bound: HashSet<&'a str>,
    ) -> Self {
        Self {
            engine,
            module,
            fact_templates: HashMap::new(),
            names,
            bound,
            lexical: Vec::new(),
        }
    }

    fn defines(&self, name: &str) -> bool {
        self.names.contains(name) || self.bound.contains(name)
    }

    fn check_all(
        &mut self,
        expressions: impl IntoIterator<Item = &'a ActionExpr>,
        checked: CheckedReads,
    ) -> BodyResult {
        expressions
            .into_iter()
            .try_for_each(|expression| self.check(expression, checked))
    }

    fn within(
        &mut self,
        lexical: impl IntoIterator<Item = Lexical<'a>>,
        check: impl FnOnce(&mut Self) -> BodyResult,
    ) -> BodyResult {
        let outer = self.lexical.len();
        self.lexical.extend(lexical);
        let result = check(self);
        self.lexical.truncate(outer);
        result
    }

    fn check(&mut self, expression: &'a ActionExpr, checked: CheckedReads) -> BodyResult {
        match expression {
            ActionExpr::Variable(name, span) => {
                let name = variable_name(name);
                let defined = checked == CheckedReads::ResultQueries
                    || self.defines(name)
                    || self.lexical.iter().any(|lexical| lexical.defines(name));
                if defined {
                    Ok(())
                } else {
                    Err(InvalidBody::Undefined(UndefinedVariable {
                        name: name.to_owned(),
                        span: *span,
                    }))
                }
            }
            ActionExpr::FunctionCall(call) => self.check_call(call, checked),
            ActionExpr::LoopForCount {
                var_name,
                start,
                end,
                body,
                ..
            } => {
                self.check(start, checked)?;
                self.check(end, checked)?;
                let count = var_name.as_deref().map(Lexical::LoopCount);
                self.within(count, |scope| scope.check_all(body, checked))
            }
            ActionExpr::Progn {
                var_name,
                list_expr,
                body,
                ..
            } => {
                self.check(list_expr, checked)?;
                self.within([Lexical::Field(var_name)], |scope| {
                    scope.check_all(body, checked)
                })
            }
            ActionExpr::QueryAction {
                name,
                bindings,
                query,
                body,
                ..
            } => {
                self.check_all(
                    bindings.iter().flat_map(|binding| &binding.restrictions),
                    checked,
                )?;
                let predicate = match name.as_str() {
                    "any-factp" | "find-fact" | "find-all-facts" => CheckedReads::All,
                    _ => checked,
                };
                let members = bindings
                    .iter()
                    .map(|binding| Lexical::Member(&binding.variable));
                self.within(members, |scope| {
                    scope.check(query, predicate)?;
                    scope.check_all(body, checked)
                })
            }
            ActionExpr::If { .. } | ActionExpr::While { .. } | ActionExpr::Switch { .. } => {
                let mut children = Vec::new();
                expression.push_children(&mut children);
                self.check_all(children, checked)
            }
            ActionExpr::Literal(_) | ActionExpr::GlobalVariable(..) => Ok(()),
        }
    }

    fn check_call(&mut self, call: &'a FunctionCall, checked: CheckedReads) -> BodyResult {
        // `?member:slot` is a slot reference only inside a query of that
        // member, even if a loop in between binds `?member`, and otherwise an
        // ordinary variable. The parser has made it one inside a loop that
        // binds the whole name.
        if let Some((member, slot, span)) = slot_reference(call) {
            let in_query = self
                .lexical
                .iter()
                .any(|lexical| matches!(lexical, Lexical::Member(name) if *name == member));
            if in_query || checked == CheckedReads::ResultQueries {
                return Ok(());
            }
            let name = format!("{member}:{slot}");
            if self.defines(&name) || self.lexical.iter().any(|lexical| lexical.defines(&name)) {
                return Ok(());
            }
            return Err(InvalidBody::Undefined(UndefinedVariable { name, span }));
        }
        self.check_slots(call)?;
        let target = usize::from(bound_variable(call).is_some());
        let arguments = crate::effects::evaluated_arguments(self.engine, self.module, call);
        self.check_all(arguments.into_iter().skip(target), checked)
    }

    /// Check a `modify` or `duplicate` of a pattern's address. The name decides,
    /// even after a `bind` to something else, unless a loop variable or query
    /// member of that name hides it.
    fn check_slots(&self, call: &'a FunctionCall) -> BodyResult {
        let ("modify" | "duplicate", Some((ActionExpr::Variable(target, _), slots))) =
            (call.name.as_str(), call.args.split_first())
        else {
            return Ok(());
        };
        let Some(template) = self.fact_templates.get(target.as_str()) else {
            return Ok(());
        };
        if self.lexical.iter().any(|lexical| lexical.defines(target)) {
            return Ok(());
        }
        self.engine
            .validate_replaced_slots(&self.engine.template_defs[*template], slots, &call.span)
            .map_err(InvalidBody::Slots)
    }
}

/// The variables that a compiled expression reads but those that its own loops and
/// queries define: the ones that its construct has to bind. A name can occur
/// several times, and some may be bound by the expression itself.
pub(crate) fn variables_read<'a>(
    symbols: &'a SymbolTable,
    expression: &'a RuntimeExpr,
) -> Vec<Cow<'a, str>> {
    let mut free = FreeVariables {
        symbols,
        lexical: Vec::new(),
        names: Vec::new(),
    };
    free.runtime(expression);
    free.names
}

struct FreeVariables<'a> {
    symbols: &'a SymbolTable,
    lexical: Vec<Lexical<'a>>,
    names: Vec<Cow<'a, str>>,
}

impl<'a> FreeVariables<'a> {
    fn read(&mut self, name: &'a str) {
        self.read_name(Cow::Borrowed(variable_name(name)));
    }

    fn read_name(&mut self, name: Cow<'a, str>) {
        if !self.lexical.iter().any(|lexical| lexical.defines(&name)) {
            self.names.push(name);
        }
    }

    /// `?member:slot`, which is an ordinary variable outside a query of the member.
    fn slot_reference(&mut self, member: &str, slot: &str) {
        let query =
            |lexical: &Lexical<'_>| matches!(lexical, Lexical::Member(name) if *name == member);
        if !self.lexical.iter().any(query) {
            self.read_name(Cow::Owned(format!("{member}:{slot}")));
        }
    }

    fn within(
        &mut self,
        lexical: impl IntoIterator<Item = Lexical<'a>>,
        read: impl FnOnce(&mut Self),
    ) {
        let outer = self.lexical.len();
        self.lexical.extend(lexical);
        read(self);
        self.lexical.truncate(outer);
    }

    /// A branch or loop body. The source of each entry is always there.
    fn body(&mut self, body: &'a [(ActionExpr, Option<Box<RuntimeExpr>>)]) {
        self.actions(body.iter().map(|(expression, _)| expression));
    }

    fn runtimes(&mut self, expressions: impl IntoIterator<Item = &'a RuntimeExpr>) {
        for expression in expressions {
            self.runtime(expression);
        }
    }

    fn actions(&mut self, expressions: impl IntoIterator<Item = &'a ActionExpr>) {
        for expression in expressions {
            self.action(expression);
        }
    }

    fn runtime(&mut self, expression: &'a RuntimeExpr) {
        match expression {
            RuntimeExpr::BoundVar { name, .. } => self.read(name),
            RuntimeExpr::Literal(_)
            | RuntimeExpr::GlobalVar { .. }
            | RuntimeExpr::FailedExpansion(_) => {}
            RuntimeExpr::Call { name, args, .. } => {
                if let (
                    crate::evaluator::COMPACT_FACT_SLOT_REF,
                    [RuntimeExpr::BoundVar { name, .. }, RuntimeExpr::Literal(Value::Symbol(slot))],
                ) = (name.as_str(), args.as_slice())
                {
                    let slot = self.symbols.resolve_symbol_str(*slot);
                    return self.slot_reference(name, slot.unwrap_or_default());
                }
                let target = matches!(args.first(), Some(RuntimeExpr::BoundVar { .. }));
                let target = usize::from(target && name == "bind");
                self.runtimes(&args[target..]);
            }
            RuntimeExpr::EffectCall { call, .. } => self.actions(&call.args),
            RuntimeExpr::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                self.runtime(condition);
                self.body(then_branch);
                self.body(else_branch);
            }
            RuntimeExpr::While {
                condition, body, ..
            } => {
                self.runtime(condition);
                self.body(body);
            }
            RuntimeExpr::LoopForCount {
                var_name,
                start,
                end,
                body,
                ..
            } => {
                self.runtime(start);
                self.runtime(end);
                let count = var_name.as_deref().map(Lexical::LoopCount);
                self.within(count, |scope| scope.body(body));
            }
            RuntimeExpr::Progn {
                var_name,
                list_expr,
                body,
                ..
            } => {
                self.runtime(list_expr);
                self.within([Lexical::Field(var_name)], |scope| scope.body(body));
            }
            RuntimeExpr::QueryAction {
                bindings,
                query,
                body,
                ..
            } => {
                let restrictions = bindings.iter().flat_map(|binding| &binding.restrictions);
                self.runtimes(restrictions);
                let members = bindings
                    .iter()
                    .map(|binding| Lexical::Member(&binding.variable));
                self.within(members, |scope| {
                    scope.runtime(query);
                    scope.body(body);
                });
            }
            RuntimeExpr::Switch {
                expr,
                cases,
                default,
                ..
            } => {
                self.runtime(expr);
                for (value, body) in cases {
                    self.runtime(value);
                    self.body(body);
                }
                self.body(default.as_deref().unwrap_or_default());
            }
        }
    }

    fn action(&mut self, expression: &'a ActionExpr) {
        match expression {
            ActionExpr::Variable(name, _) => self.read(name),
            ActionExpr::LoopForCount {
                var_name,
                start,
                end,
                body,
                ..
            } => {
                self.action(start);
                self.action(end);
                let count = var_name.as_deref().map(Lexical::LoopCount);
                self.within(count, |scope| scope.actions(body));
            }
            ActionExpr::Progn {
                var_name,
                list_expr,
                body,
                ..
            } => {
                self.action(list_expr);
                self.within([Lexical::Field(var_name)], |scope| {
                    scope.actions(body);
                });
            }
            ActionExpr::QueryAction {
                bindings,
                query,
                body,
                ..
            } => {
                let restrictions = bindings.iter().flat_map(|binding| &binding.restrictions);
                self.actions(restrictions);
                let members = bindings
                    .iter()
                    .map(|binding| Lexical::Member(&binding.variable));
                self.within(members, |scope| {
                    scope.action(query);
                    scope.actions(body);
                });
            }
            ActionExpr::FunctionCall(call) if bound_variable(call).is_some() => {
                self.actions(&call.args[1..]);
            }
            ActionExpr::FunctionCall(call) if slot_reference(call).is_some() => {
                if let Some((member, slot, _)) = slot_reference(call) {
                    self.slot_reference(member, slot);
                }
            }
            expression => {
                let mut children = Vec::new();
                expression.push_children(&mut children);
                self.actions(children);
            }
        }
    }
}

/// CLIPS rejects a rule whose conditions read a variable that no earlier
/// condition in the same scope binds (`[ANALYSIS4]`), in a `test` CE, a
/// predicate or return-value constraint, or a connected field constraint. It
/// also rejects a pattern address whose name is taken (`[ANALYSIS1]`,
/// `[ANALYSIS2]`) and fields that spell one variable both `?x` and `$?x`
/// (`[ANALYSIS3]`). Walk the source conditions in order, before normalization
/// rewrites their scopes, so that none becomes a silent match failure.
pub(crate) fn validate_conditions(
    engine: &Engine,
    module: ModuleId,
    rule: &RuleConstruct,
) -> Result<(), LoadError> {
    let mut conditions = Conditions {
        engine,
        module,
        rule: &rule.name,
        quantified: HashSet::new(),
    };
    conditions.check_all(&rule.patterns, &mut Scope::default())
}

/// What the conditions of one scope have bound so far.
#[derive(Clone, Default)]
struct Scope {
    /// Names that a condition can read.
    bound: HashSet<String>,
    /// How each name is bound. CLIPS analyses every alternative of an `or` as a
    /// rule of its own, so this includes what only some alternatives bind.
    kinds: HashMap<String, Kinds>,
}

/// The ways in which the alternatives of a rule bind one name.
#[derive(Clone, Copy, Default)]
struct Kinds {
    /// `?f <- (...)`.
    address: bool,
    /// `?x` in a field.
    single: bool,
    /// `$?x` in a field.
    multi: bool,
}

impl Scope {
    /// Bind `name` in every alternative, in place of an earlier binding.
    fn bind(&mut self, name: &str, kind: Kinds) {
        self.bound.insert(name.to_owned());
        self.kinds.insert(name.to_owned(), kind);
    }

    fn kinds(&self, name: &str) -> Kinds {
        self.kinds.get(name).copied().unwrap_or_default()
    }

    /// Continue after an `or` whose alternatives end in `branches`.
    fn join(branches: Vec<Self>) -> Option<Self> {
        branches.into_iter().reduce(|mut joined, branch| {
            joined.bound.retain(|name| branch.bound.contains(name));
            for (name, kinds) in branch.kinds {
                let all = joined.kinds.entry(name).or_default();
                all.address |= kinds.address;
                all.single |= kinds.single;
                all.multi |= kinds.multi;
            }
            joined
        })
    }
}

struct Conditions<'a> {
    engine: &'a Engine,
    module: ModuleId,
    rule: &'a str,
    /// Names bound beneath any earlier negation or quantifier, which never
    /// leave it, so that reads of them say why they are undefined.
    quantified: HashSet<String>,
}

impl Conditions<'_> {
    /// Check conditions that share one scope.
    fn check_all(&mut self, patterns: &[Pattern], scope: &mut Scope) -> Result<(), LoadError> {
        patterns
            .iter()
            .try_for_each(|pattern| self.check(pattern, scope))
    }

    fn check(&mut self, pattern: &Pattern, scope: &mut Scope) -> Result<(), LoadError> {
        match pattern {
            Pattern::Ordered(ordered) => ordered
                .constraints
                .iter()
                .try_for_each(|field| self.check_field(field, scope)),
            Pattern::Template(template) => template
                .slot_constraints
                .iter()
                .flat_map(|slot| &slot.constraints)
                .try_for_each(|field| self.check_field(field, scope)),
            // The pattern's own fields can read its address.
            Pattern::Assigned {
                variable,
                pattern,
                span,
            } => {
                self.bind_address(variable, span, scope)?;
                self.check(pattern, scope)
            }
            Pattern::And(children, _) | Pattern::Logical(children, _) => {
                self.check_all(children, scope)
            }
            // A later condition sees only the names every alternative binds.
            Pattern::Or(children, _) => {
                let mut branches = Vec::with_capacity(children.len());
                for child in children {
                    let mut branch = scope.clone();
                    self.check(child, &mut branch)?;
                    branches.push(branch);
                }
                if let Some(joined) = Scope::join(branches) {
                    *scope = joined;
                }
                Ok(())
            }
            Pattern::Not(inner, _) => {
                self.check_quantified(std::slice::from_ref(inner.as_ref()), scope)
            }
            // A forall consequent sees the antecedent, so its children share
            // one scope, as `exists` children do.
            Pattern::Exists(children, _) | Pattern::Forall(children, _) => {
                self.check_quantified(children, scope)
            }
            Pattern::Test(expression, _) => {
                self.check_expression(expression, &scope.bound, "is unbound in test")
            }
        }
    }

    fn check_quantified(&mut self, patterns: &[Pattern], outer: &Scope) -> Result<(), LoadError> {
        let mut scope = outer.clone();
        self.check_all(patterns, &mut scope)?;
        self.quantified
            .extend(scope.bound.difference(&outer.bound).cloned());
        Ok(())
    }

    /// Unlike a field variable, an address never joins on an earlier binding.
    fn bind_address(&self, name: &str, span: &Span, scope: &mut Scope) -> Result<(), LoadError> {
        let taken = scope.kinds(name);
        if taken.multi {
            return Err(self.mixed(name, span));
        }
        if taken.single {
            let reason = "is a pattern-address that an earlier pattern field binds";
            return Err(self.invalid("ANALYSIS2", name, span, reason));
        }
        if taken.address {
            let reason = "is the pattern-address of two patterns";
            return Err(self.invalid("ANALYSIS1", name, span, reason));
        }
        let kind = Kinds {
            address: true,
            ..Kinds::default()
        };
        scope.bind(name, kind);
        Ok(())
    }

    /// Only a variable that starts its field, and is not an alternative of a
    /// `|`, binds. Every other constraint of the field reads.
    fn check_field(&mut self, field: &Constraint, scope: &mut Scope) -> Result<(), LoadError> {
        let constraints = match field {
            Constraint::And(constraints, _) => constraints.as_slice(),
            field => std::slice::from_ref(field),
        };
        let (
            Some(
                binding
                @ (Constraint::Variable(name, span) | Constraint::MultiVariable(name, span)),
            ),
            rest,
        ) = (
            constraints.first(),
            constraints.get(1..).unwrap_or_default(),
        )
        else {
            return self.check_constraints(constraints, scope);
        };
        let multi = matches!(binding, Constraint::MultiVariable(..));
        self.check_spelling(name, multi, span, scope)?;
        let kind = Kinds {
            single: !multi,
            multi,
            address: false,
        };
        scope.bind(name, kind);
        self.check_constraints(rest, scope)
    }

    /// A field spells a variable as the condition that binds it does. An
    /// address counts as `?f`. Expressions may use either spelling.
    fn check_spelling(
        &self,
        name: &str,
        multi: bool,
        span: &Span,
        scope: &Scope,
    ) -> Result<(), LoadError> {
        let bound = scope.kinds(name);
        let mixed = if multi {
            bound.single || bound.address
        } else {
            bound.multi
        };
        if mixed {
            Err(self.mixed(name, span))
        } else {
            Ok(())
        }
    }

    fn check_constraints(
        &self,
        constraints: &[Constraint],
        scope: &Scope,
    ) -> Result<(), LoadError> {
        const REASON: &str = "is referenced before being bound";
        constraints
            .iter()
            .try_for_each(|constraint| match constraint {
                Constraint::Variable(name, span) | Constraint::MultiVariable(name, span) => {
                    let multi = matches!(constraint, Constraint::MultiVariable(..));
                    self.check_spelling(name, multi, span, scope)?;
                    if scope.bound.contains(name) {
                        Ok(())
                    } else {
                        Err(self.unbound(name, span, REASON))
                    }
                }
                Constraint::Not(inner, _) => {
                    self.check_constraints(std::slice::from_ref(inner), scope)
                }
                Constraint::And(parts, _) | Constraint::Or(parts, _) => {
                    self.check_constraints(parts, scope)
                }
                Constraint::Predicate(expression, _) | Constraint::ReturnValue(expression, _) => {
                    self.check_expression(expression, &scope.bound, REASON)
                }
                Constraint::Literal(_) | Constraint::Wildcard(_) | Constraint::MultiWildcard(_) => {
                    Ok(())
                }
            })
    }

    fn check_expression(
        &self,
        expression: &SExpr,
        bound: &HashSet<String>,
        reason: &str,
    ) -> Result<(), LoadError> {
        // Expressions the action interpreter cannot read keep their
        // translation diagnostics.
        let Ok(action) = self.engine.interpret_expression(expression, self.module) else {
            return Ok(());
        };
        check_closed_expression(self.engine, self.module, &action, bound).map_err(|invalid| {
            match invalid {
                InvalidBody::Undefined(undefined) => {
                    self.unbound(&undefined.name, &expression.span(), reason)
                }
                InvalidBody::Slots(error) => error,
            }
        })
    }

    fn unbound(&self, name: &str, span: &Span, reason: &str) -> LoadError {
        let reason = if self.quantified.contains(name) {
            "is not exported by existential or negated conditional element"
        } else {
            reason
        };
        self.invalid("ANALYSIS4", name, span, reason)
    }

    fn mixed(&self, name: &str, span: &Span) -> LoadError {
        let reason = "is used as both a single and a multifield variable";
        self.invalid("ANALYSIS3", name, span, reason)
    }

    fn invalid(&self, code: &str, name: &str, span: &Span, reason: &str) -> LoadError {
        Engine::compile_error_at(
            span,
            &format!("[{code}] rule `{}` variable ?{name} {reason}", self.rule),
        )
    }
}
