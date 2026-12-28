//! User-defined function environment and global variable storage.
//!
//! This module provides:
//! - [`UserFunction`]: A registered user-defined function from `deffunction`.
//! - [`FunctionEnv`]: A registry of all user-defined functions.
//! - [`GlobalStore`]: Runtime storage for `defglobal` values.

use std::ops::Deref;
use std::sync::{Arc, OnceLock};

use ferric_rules_core::binding::{VarId, VarMap};
use ferric_rules_core::Value;
use ferric_rules_parser::ActionExpr;
use rustc_hash::FxHashMap as HashMap;
use smallvec::SmallVec;

use crate::evaluator::{from_action_expr, EvalError, RuntimeExpr, SourceSpan};
use crate::modules::ModuleId;
use crate::query_identity::{MethodQueries, QueryNames};
use crate::sequence_expansion::{FailedExpansion, NO_MULTIFIELD};

pub(crate) type LocalNameMap<T> = HashMap<Box<str>, T>;
pub(crate) type ModuleNameMap<T> = HashMap<ModuleId, LocalNameMap<T>>;

fn modules_for_name_from_keys<T>(entries: &ModuleNameMap<T>, name: &str) -> Vec<ModuleId> {
    entries
        .iter()
        .filter_map(|(&module_id, local_names)| local_names.contains_key(name).then_some(module_id))
        .collect()
}

pub(crate) fn get_module_entry<'a, T>(
    entries: &'a ModuleNameMap<T>,
    module: ModuleId,
    name: &str,
) -> Option<&'a T> {
    entries.get(&module)?.get(name)
}

pub(crate) fn contains_module_entry<T>(
    entries: &ModuleNameMap<T>,
    module: ModuleId,
    name: &str,
) -> bool {
    get_module_entry(entries, module, name).is_some()
}

pub(crate) fn insert_module_entry<T>(
    entries: &mut ModuleNameMap<T>,
    module: ModuleId,
    name: impl Into<Box<str>>,
    value: T,
) -> Option<T> {
    entries
        .entry(module)
        .or_default()
        .insert(name.into(), value)
}

pub(crate) fn remove_module_entry<T>(
    entries: &mut ModuleNameMap<T>,
    module: ModuleId,
    name: &str,
) -> Option<T> {
    entries.get_mut(&module)?.remove(name)
}

pub(crate) fn get_or_insert_module_entry_with<'a, T, F>(
    entries: &'a mut ModuleNameMap<T>,
    module: ModuleId,
    name: &str,
    init: F,
) -> &'a mut T
where
    F: FnOnce() -> T,
{
    let local_names = entries.entry(module).or_default();
    if !local_names.contains_key(name) {
        local_names.insert(name.into(), init());
    }
    local_names
        .get_mut(name)
        .expect("module entry should exist after insertion check")
}

// ---------------------------------------------------------------------------
// Registered callables
// ---------------------------------------------------------------------------

/// A deffunction or method in its registry, with the translation of its
/// expressions. Calls share it, so that they copy neither.
#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub(crate) struct CallableEntry<T> {
    definition: T,
    #[cfg_attr(feature = "serde", serde(skip))]
    code: CallableCode,
}

/// A callable's expressions, translated when they are first needed: the engine
/// that owns the callable has the symbol table that they refer to, and a
/// snapshot stores only the definition.
#[derive(Debug, Default)]
struct CallableCode {
    /// Shared by restriction queries and the body, even for recursive calls.
    parameters: OnceLock<Arc<ParameterLayout>>,
    body: OnceLock<Vec<RuntimeExpr>>,
    #[cfg(all(
        any(test, ferric_expression_pilot),
        not(feature = "tracing"),
        not(kani)
    ))]
    instructions: OnceLock<Option<Box<crate::evaluator::instructions::Program>>>,
    /// The queries of a method's fixed parameters, then that of its wildcard.
    queries: OnceLock<Vec<Option<MethodQuery>>>,
}

/// Only the names and destinations are common to successive invocations.
/// Keep the slots returned by `VarMap` so aliases bind in declaration order.
#[derive(Debug)]
pub(crate) struct ParameterLayout {
    pub(crate) variables: VarMap,
    pub(crate) fixed: SmallVec<[VarId; 4]>,
    pub(crate) wildcard: Option<VarId>,
}

impl CallableCode {
    fn parameters(
        &self,
        engine: &mut crate::Engine,
        name: &str,
        fixed: &[String],
        wildcard: Option<&str>,
        span: Option<&SourceSpan>,
    ) -> Result<&Arc<ParameterLayout>, EvalError> {
        // Resolve names only at the first actual bind. In particular, an
        // arity error or a rejected method can precede name resolution.
        get_or_translate(&self.parameters, || {
            let mut variables = VarMap::new();
            let mut slot = |parameter: &str| {
                let invalid = |expected: &str| EvalError::TypeError {
                    function: name.to_owned(),
                    expected: expected.to_owned(),
                    actual: parameter.to_owned(),
                    span: span.cloned(),
                };
                let symbol = engine
                    .symbol_table
                    .intern_symbol(parameter, engine.config.string_encoding)
                    .map_err(|_| invalid("valid parameter name"))?;
                variables
                    .get_or_create(symbol)
                    .map_err(|_| invalid("bindable variable"))
            };
            let fixed = fixed.iter().map(|p| slot(p)).collect::<Result<_, _>>()?;
            let wildcard = wildcard.map(slot).transpose()?;
            Ok(Arc::new(ParameterLayout {
                variables,
                fixed,
                wildcard,
            }))
        })
    }
}

/// The variable that names the argument under test in the query of a method
/// parameter. It has no meaning elsewhere.
pub(crate) const CURRENT_ARGUMENT: &str = "current-argument";

/// A translated query of a method parameter.
#[derive(Debug)]
pub(crate) struct MethodQuery {
    pub(crate) expression: RuntimeExpr,
    /// Whether it reads [`CURRENT_ARGUMENT`].
    pub(crate) reads_argument: bool,
}

impl MethodQuery {
    fn translate(query: &ActionExpr, engine: &mut crate::Engine) -> Result<Self, EvalError> {
        let mut reads_argument = false;
        let mut pending = vec![query];
        while let Some(expression) = pending.pop() {
            reads_argument |= matches!(expression, ActionExpr::Variable(name, _)
                if name.strip_prefix("$?").unwrap_or(name) == CURRENT_ARGUMENT);
            expression.push_children(&mut pending);
        }
        Ok(Self {
            expression: from_action_expr(query, &mut engine.symbol_table, &engine.config)?,
            reads_argument,
        })
    }
}

impl<T> CallableEntry<T> {
    pub(crate) fn new(definition: T) -> Arc<Self> {
        Arc::new(Self {
            definition,
            code: CallableCode::default(),
        })
    }
}

impl<T> Deref for CallableEntry<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.definition
    }
}

/// The value of `cell`, computed if this is its first use.
fn get_or_translate<T>(
    cell: &OnceLock<T>,
    translate: impl FnOnce() -> Result<T, EvalError>,
) -> Result<&T, EvalError> {
    if let Some(translated) = cell.get() {
        return Ok(translated);
    }
    let translated = translate()?;
    Ok(cell.get_or_init(|| translated))
}

fn translate_body<'a>(
    code: &'a CallableCode,
    body: &[ActionExpr],
    engine: &mut crate::Engine,
) -> Result<&'a [RuntimeExpr], EvalError> {
    get_or_translate(&code.body, || {
        body.iter()
            .map(|expression| {
                from_action_expr(expression, &mut engine.symbol_table, &engine.config)
            })
            .collect()
    })
    .map(Vec::as_slice)
}

impl CallableEntry<UserFunction> {
    /// Cache ineligibility as well as successful lowering. Replacement and
    /// restore both construct a fresh entry with empty derived caches.
    #[cfg(all(
        any(test, ferric_expression_pilot),
        not(feature = "tracing"),
        not(kani)
    ))]
    pub(crate) fn instructions(
        &self,
        engine: &mut crate::Engine,
    ) -> Result<Option<&crate::evaluator::instructions::Program>, EvalError> {
        get_or_translate(&self.code.instructions, || {
            if self.wildcard_parameter.is_some() {
                return Ok(None);
            }
            let body = self.translated_body(engine)?;
            Ok(
                crate::evaluator::instructions::Program::compile(&self.parameters, body)
                    .map(Box::new),
            )
        })
        .map(Option::as_deref)
    }

    pub(crate) fn parameter_layout(
        &self,
        engine: &mut crate::Engine,
        span: Option<&SourceSpan>,
    ) -> Result<&ParameterLayout, EvalError> {
        self.code
            .parameters(
                engine,
                &self.name,
                &self.parameters,
                self.wildcard_parameter.as_deref(),
                span,
            )
            .map(Arc::as_ref)
    }

    pub(crate) fn translated_body(
        &self,
        engine: &mut crate::Engine,
    ) -> Result<&[RuntimeExpr], EvalError> {
        translate_body(&self.code, &self.body, engine)
    }
}

impl CallableEntry<RegisteredMethod> {
    pub(crate) fn parameter_layout(
        &self,
        engine: &mut crate::Engine,
        name: &str,
        span: Option<&SourceSpan>,
    ) -> Result<&Arc<ParameterLayout>, EvalError> {
        self.code.parameters(
            engine,
            name,
            &self.parameters,
            self.wildcard_parameter.as_deref(),
            span,
        )
    }

    pub(crate) fn translated_body(
        &self,
        engine: &mut crate::Engine,
    ) -> Result<&[RuntimeExpr], EvalError> {
        translate_body(&self.code, &self.body, engine)
    }

    /// The query of a fixed parameter or, at any later position, the wildcard.
    pub(crate) fn translated_query(
        &self,
        parameter: usize,
        engine: &mut crate::Engine,
    ) -> Result<Option<&MethodQuery>, EvalError> {
        let queries = get_or_translate(&self.code.queries, || {
            self.parameter_queries
                .iter()
                .chain(std::iter::once(&self.wildcard_query))
                .map(|query| {
                    query
                        .as_ref()
                        .map(|query| MethodQuery::translate(query, engine))
                        .transpose()
                })
                .collect()
        })?;
        Ok(queries[parameter.min(queries.len() - 1)].as_ref())
    }
}

// ---------------------------------------------------------------------------
// User-defined functions
// ---------------------------------------------------------------------------

/// A registered user-defined function from a `deffunction` form.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct UserFunction {
    /// The function name.
    pub name: String,
    /// Regular parameter names (without `?` prefix).
    pub parameters: Vec<String>,
    /// Optional wildcard parameter name (without `$?` prefix), for variadic functions.
    pub wildcard_parameter: Option<String>,
    /// Function body expressions, evaluated in sequence; last value is returned.
    pub body: Vec<ActionExpr>,
}

impl UserFunction {
    /// How many arguments a call takes, in the words of CLIPS, unless it takes
    /// `count`.
    pub(crate) fn count_mismatch(&self, count: usize) -> Option<String> {
        count_mismatch(&self.parameters, self.wildcard_parameter.is_some(), count)
    }
}

/// [`UserFunction::count_mismatch`] for the parameters of a definition.
pub(crate) fn count_mismatch(
    parameters: &[String],
    wildcard: bool,
    count: usize,
) -> Option<String> {
    let required = parameters.len();
    if wildcard {
        (count < required).then(|| format!("at least {required}"))
    } else {
        (count != required).then(|| format!("exactly {required}"))
    }
}

/// Registry of all user-defined functions loaded into the engine.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FunctionEnv {
    #[cfg_attr(
        feature = "serde",
        serde(with = "ferric_rules_core::serde_helpers::fx_hash_map_of_fx_hash_map")
    )]
    pub(crate) functions: ModuleNameMap<Arc<CallableEntry<UserFunction>>>,
}

impl FunctionEnv {
    /// Create a new, empty function environment.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a user-defined function in a module, replacing any existing
    /// definition in that same module with the same local name.
    pub fn register(&mut self, module: ModuleId, func: UserFunction) {
        self.register_entry(module, CallableEntry::new(func));
    }

    /// Register an existing entry, and return the one it replaces.
    pub(crate) fn register_entry(
        &mut self,
        module: ModuleId,
        entry: Arc<CallableEntry<UserFunction>>,
    ) -> Option<Arc<CallableEntry<UserFunction>>> {
        insert_module_entry(&mut self.functions, module, entry.name.clone(), entry)
    }

    /// Look up a user-defined function by module and local name.
    #[must_use]
    pub fn get(&self, module: ModuleId, name: &str) -> Option<&UserFunction> {
        self.entry(module, name).map(|entry| &***entry)
    }

    pub(crate) fn entry(
        &self,
        module: ModuleId,
        name: &str,
    ) -> Option<&Arc<CallableEntry<UserFunction>>> {
        get_module_entry(&self.functions, module, name)
    }

    /// Check whether a function with this local name exists in the given module.
    #[must_use]
    pub fn contains(&self, module: ModuleId, name: &str) -> bool {
        contains_module_entry(&self.functions, module, name)
    }

    /// Return all module IDs that define a function with this local name.
    #[must_use]
    pub fn modules_for_name(&self, name: &str) -> Vec<ModuleId> {
        modules_for_name_from_keys(&self.functions, name)
    }

    /// Debug-only structural checks for function registry bookkeeping.
    #[cfg(any(test, debug_assertions))]
    pub fn debug_assert_consistency(&self) {
        for local_names in self.functions.values() {
            for (name, func) in local_names {
                assert_eq!(
                    func.name.as_str(),
                    name.as_ref(),
                    "function registry key `{name}` does not match function.name `{}`",
                    func.name
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Global variable storage
// ---------------------------------------------------------------------------

/// Runtime storage for `defglobal` values.
///
/// Maps global variable names (without the `?*` and `*` delimiters) to their
/// current runtime values.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GlobalStore {
    #[cfg_attr(
        feature = "serde",
        serde(with = "ferric_rules_core::serde_helpers::fx_hash_map_of_fx_hash_map")
    )]
    pub(crate) values: ModuleNameMap<Value>,
    pub(crate) gensym_counter: i64,
    pub(crate) random: crate::random::RandomState,
    printout_events: Vec<(String, String)>,
    /// Failed `expand$` calls, each with the number of events queued before it.
    /// Whether one needs its notice shows only when the call around it has run.
    #[cfg_attr(feature = "serde", serde(skip))]
    expansion_notices: Vec<(usize, Arc<FailedExpansion>)>,
}

impl Default for GlobalStore {
    fn default() -> Self {
        Self {
            values: HashMap::default(),
            gensym_counter: 1,
            random: crate::random::RandomState::default(),
            printout_events: Vec::new(),
            expansion_notices: Vec::new(),
        }
    }
}

impl GlobalStore {
    /// Create a new, empty global store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Get the current value of a global variable by module and local name.
    ///
    /// Returns `None` if the variable has not been set.
    #[must_use]
    pub fn get(&self, module: ModuleId, name: &str) -> Option<&Value> {
        get_module_entry(&self.values, module, name)
    }

    /// Check whether a global has a value in the given module.
    #[must_use]
    pub fn contains(&self, module: ModuleId, name: &str) -> bool {
        contains_module_entry(&self.values, module, name)
    }

    /// Return all module IDs that define a global with this local name.
    #[must_use]
    pub fn modules_for_name(&self, name: &str) -> Vec<ModuleId> {
        modules_for_name_from_keys(&self.values, name)
    }

    /// Set the value of a global variable.
    ///
    /// If the variable was previously set, its value is replaced.
    pub fn set(&mut self, module: ModuleId, name: &str, value: Value) {
        insert_module_entry(&mut self.values, module, name, value);
    }

    /// Return the next `gensym` sequence number and increment internal state.
    pub fn next_gensym_counter(&mut self) -> i64 {
        let current = self.gensym_counter;
        self.gensym_counter = self.gensym_counter.saturating_add(1);
        current
    }

    /// Set the next value returned by `gensym`.
    pub fn set_gensym_counter(&mut self, value: i64) {
        self.gensym_counter = value.max(1);
    }

    /// Queue a deferred `printout` event emitted from expression evaluation.
    pub fn push_printout_event(&mut self, channel: String, text: String) {
        self.printout_events.push((channel, text));
    }

    /// Queue the notice of a failed `expand$` call. It is left out if the call around
    /// it has raised the error by the time the output is written.
    pub(crate) fn push_expansion_notice(&mut self, failed: Arc<FailedExpansion>) {
        let position = self.printout_events.len();
        self.expansion_notices.push((position, failed));
    }

    /// Drain queued deferred `printout` events in FIFO order.
    pub fn take_printout_events(&mut self) -> Vec<(String, String)> {
        let events = std::mem::take(&mut self.printout_events);
        if self.expansion_notices.is_empty() {
            return events;
        }
        let mut merged = Vec::with_capacity(events.len() + self.expansion_notices.len());
        let mut events = events.into_iter();
        let mut before = 0;
        for (position, failed) in self.expansion_notices.drain(..) {
            merged.extend(events.by_ref().take(position - before));
            before = position;
            if !failed.is_raised() {
                merged.push(("werror".to_owned(), NO_MULTIFIELD.to_owned()));
            }
        }
        merged.extend(events);
        merged
    }

    /// Clear all global variables and queued output.
    pub fn clear(&mut self) {
        self.values.clear();
        self.printout_events.clear();
        self.expansion_notices.clear();
    }

    /// Debug-only structural checks for global store bookkeeping.
    #[cfg(any(test, debug_assertions))]
    pub fn debug_assert_consistency(&self) {
        for local_names in self.values.values() {
            for name in local_names.keys() {
                assert!(
                    !name.is_empty(),
                    "global store contains an empty-name entry"
                );
            }
        }
        assert!(
            self.gensym_counter >= 1,
            "gensym counter must remain positive"
        );
    }
}

// ---------------------------------------------------------------------------
// Generic function and method dispatch
// ---------------------------------------------------------------------------

/// A registered method for a generic function.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RegisteredMethod {
    /// The number that `call-specific-method` finds the method by. It does not
    /// affect the dispatch order.
    pub index: i32,
    /// Regular parameter names (without `?` prefix).
    pub parameters: Vec<String>,
    /// Type restrictions per parameter (same length as `parameters`).
    /// Empty vec for a parameter means "any type".
    pub type_restrictions: Vec<Vec<String>>,
    /// Optional applicability query for each fixed parameter.
    pub parameter_queries: Vec<Option<ActionExpr>>,
    /// Optional wildcard parameter name.
    pub wildcard_parameter: Option<String>,
    /// Restrictions applied to each original excess argument.
    pub wildcard_type_restrictions: Vec<String>,
    /// Query evaluated with all parameter bindings in scope.
    pub wildcard_query: Option<ActionExpr>,
    /// Method body expressions.
    pub body: Vec<ferric_rules_parser::ActionExpr>,
}

impl RegisteredMethod {
    pub(crate) fn has_queries(&self) -> bool {
        self.wildcard_query.is_some() || self.parameter_queries.iter().any(Option::is_some)
    }

    /// Only a single concrete class on the first parameter can use an exact
    /// type bucket. Queried methods must pass the arity-only precheck even
    /// when an argument has the wrong type (including at the recursion limit).
    fn exact_first_type(&self) -> Option<&'static str> {
        let [kind] = self.type_restrictions.first()?.as_slice() else {
            return None;
        };
        if self.has_queries() {
            return None;
        }
        [
            "INTEGER",
            "FLOAT",
            "STRING",
            "SYMBOL",
            "INSTANCE-NAME",
            "MULTIFIELD",
            "FACT-ADDRESS",
            "EXTERNAL-ADDRESS",
        ]
        .into_iter()
        .find(|&name| name == kind)
    }
}

/// Disjoint lists of original dispatch positions. Each method occurs once.
/// A wildcard can match many arities, so it retains a separate ordered list.
#[derive(Debug, Default)]
struct MethodIndex {
    fixed: HashMap<(usize, Option<&'static str>), Vec<usize>>,
    wildcard: Vec<usize>,
}

impl MethodIndex {
    fn new(generic: &GenericFunction) -> Self {
        let mut index = Self::default();
        for (position, method) in generic.methods().enumerate() {
            if method.wildcard_parameter.is_some() {
                index.wildcard.push(position);
            } else {
                let key = (method.parameters.len(), method.exact_first_type());
                index.fixed.entry(key).or_default().push(position);
            }
        }
        index
    }

    fn lists(&self, args: &[Value], start: usize) -> [&[usize]; 3] {
        let fixed = |kind| {
            self.fixed
                .get(&(args.len(), kind))
                .map_or(&[][..], Vec::as_slice)
        };
        [
            args.first()
                .map_or(&[][..], |arg| fixed(Some(arg.type_name()))),
            fixed(None),
            self.wildcard.as_slice(),
        ]
        .map(|list| &list[list.partition_point(|&i| i < start)..])
    }
}

/// A generic function with its collection of methods.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GenericFunction {
    /// Generic function name.
    pub name: String,
    /// Methods in dispatch order: the first applicable one runs.
    pub(crate) methods: Vec<Arc<CallableEntry<RegisteredMethod>>>,
    /// One more than the highest index used, or `i32::MAX` if that is too high
    /// to assign the next index from.
    pub(crate) next_index: i32,
    /// Derived solely from this version's method order and restrictions.
    #[cfg_attr(feature = "serde", serde(skip))]
    candidates: OnceLock<Arc<MethodIndex>>,
}

/// The error for a new method that has an explicit index and the restrictions
/// of a method with another index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("[GENRCPSR2] New method #{index} would be indistinguishable from method #{existing}.")]
pub struct IndistinguishableMethod {
    /// The new method's index.
    pub index: i32,
    /// The index of the method with the same restrictions.
    pub existing: i32,
}

/// Where a new method goes among a generic's methods.
#[derive(Clone, Copy)]
pub(crate) enum MethodPlacement {
    /// In place of the method at this position, which has the same restrictions.
    Replace(usize),
    /// Before the method now at this position. The method that has the new
    /// one's index, if any, is removed.
    Insert {
        position: usize,
        replaced: Option<usize>,
    },
}

impl MethodPlacement {
    /// The place of a generic's first method.
    pub(crate) const FIRST: Self = Self::Insert {
        position: 0,
        replaced: None,
    };
}

impl GenericFunction {
    /// Create a new empty generic function.
    pub fn new(name: String) -> Self {
        Self {
            name,
            methods: Vec::new(),
            next_index: 1,
            candidates: OnceLock::new(),
        }
    }

    /// The methods in dispatch order: the first applicable one runs.
    pub fn methods(&self) -> impl ExactSizeIterator<Item = &RegisteredMethod> {
        self.methods.iter().map(|method| &***method)
    }

    /// Try the next position directly. A first hit needs no index, and a
    /// short chain costs less to walk than to hash. After a miss, merge the
    /// eligible lists in the original order, always using the current args.
    pub(crate) fn candidate_positions<'a>(
        &'a self,
        args: &'a [Value],
        start: usize,
    ) -> impl Iterator<Item = usize> + 'a {
        let mut range = start..self.methods.len();
        let first = range.next();
        let mut positions = None;
        first.into_iter().chain(std::iter::from_fn(move || {
            if self.methods.len() <= 8 || range.is_empty() {
                return range.next();
            }
            let lists = positions.get_or_insert_with(|| {
                self.candidates
                    .get_or_init(|| Arc::new(MethodIndex::new(self)))
                    .lists(args, range.start)
            });
            let next = lists
                .iter_mut()
                .filter(|list| !list.is_empty())
                .min_by_key(|list| list.first())?;
            let (&position, rest) = next.split_first()?;
            *next = rest;
            Some(position)
        }))
    }

    /// Define a method as CLIPS 6.30 does, and return its index.
    ///
    /// The methods are searched in order. The first one with the restrictions of
    /// `method` is replaced, keeping its index and position, unless `method`
    /// outranks an earlier one: then it goes before that one, and otherwise
    /// last. This does not sort the methods. The slot-wise ranking is not
    /// transitive, so their order depends on the order of definition.
    ///
    /// An explicit `index` that another method has is taken over from that
    /// method, which is removed. `method.index` is ignored.
    ///
    /// Calls in parameter queries are compared by the name as written. Loading a
    /// `defmethod` also finds that `f` and `MAIN::f` are the same function.
    ///
    /// # Errors
    ///
    /// Fails if `index` differs from that of the method to replace.
    pub fn define_method(
        &mut self,
        index: Option<i32>,
        method: RegisteredMethod,
    ) -> Result<i32, IndistinguishableMethod> {
        let placement = self.placement(index, &method, QueryNames::AS_WRITTEN);
        self.place_method(placement, index, method)
    }

    /// Define a method at the place that [`Self::placement`] found for it.
    pub(crate) fn place_method(
        &mut self,
        placement: MethodPlacement,
        index: Option<i32>,
        mut method: RegisteredMethod,
    ) -> Result<i32, IndistinguishableMethod> {
        match placement {
            MethodPlacement::Replace(position) => {
                let existing = self.methods[position].index;
                if let Some(index) = index.filter(|index| *index != existing) {
                    return Err(IndistinguishableMethod { index, existing });
                }
                method.index = existing;
                self.candidates.take();
                self.methods[position] = CallableEntry::new(method);
                Ok(existing)
            }
            MethodPlacement::Insert { position, replaced } => {
                let index = index.unwrap_or_else(|| self.next_auto_index());
                self.next_index = self.next_index.max(index.saturating_add(1));
                method.index = index;
                self.candidates.take();
                self.methods.insert(position, CallableEntry::new(method));
                if let Some(replaced) = replaced {
                    self.methods
                        .remove(replaced + usize::from(position <= replaced));
                }
                Ok(index)
            }
        }
    }

    /// The index of the method that `method` would replace if defined with this
    /// explicit `index`.
    pub(crate) fn method_to_replace(
        &self,
        index: Option<i32>,
        method: &RegisteredMethod,
        names: QueryNames<'_>,
    ) -> Option<i32> {
        let position = match self.placement(index, method, names) {
            MethodPlacement::Replace(position) => Some(position),
            MethodPlacement::Insert { replaced, .. } => replaced,
        };
        position.map(|position| self.methods[position].index)
    }

    pub(crate) fn placement(
        &self,
        index: Option<i32>,
        method: &RegisteredMethod,
        names: QueryNames<'_>,
    ) -> MethodPlacement {
        use crate::evaluator::{compare_method_restrictions, RestrictionPrecedence};

        let queries = MethodQueries::new(method, names);
        let mut position = self.methods.len();
        for (candidate, existing) in self.methods.iter().enumerate() {
            match compare_method_restrictions(method, existing) {
                RestrictionPrecedence::Identical if queries.are_those_of(existing) => {
                    return MethodPlacement::Replace(candidate);
                }
                RestrictionPrecedence::Higher => {
                    position = candidate;
                    break;
                }
                RestrictionPrecedence::Identical | RestrictionPrecedence::Lower => {}
            }
        }
        MethodPlacement::Insert {
            position,
            replaced: index.and_then(|index| self.methods.iter().position(|m| m.index == index)),
        }
    }

    /// The next auto index: one more than the highest used so far.
    ///
    /// When that runs out, auto indices start over from the lowest unused one.
    /// CLIPS 6.30 also gives #1 and #2 to the methods after #2147483647.
    fn next_auto_index(&self) -> i32 {
        if self.next_index < i32::MAX {
            return self.next_index;
        }
        let used: std::collections::HashSet<_> = self.methods.iter().map(|m| m.index).collect();
        (1..i32::MAX)
            .find(|index| !used.contains(index))
            .unwrap_or(i32::MAX)
    }
}

/// A deffunction or generic that is executing.
#[derive(Debug)]
pub(crate) enum ActiveCallable {
    Function(Arc<CallableEntry<UserFunction>>),
    Generic(Arc<GenericFunction>),
}

impl ActiveCallable {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Function(function) => &function.name,
            Self::Generic(generic) => &generic.name,
        }
    }
}

/// Registry of generic functions and their methods.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GenericRegistry {
    #[cfg_attr(
        feature = "serde",
        serde(with = "ferric_rules_core::serde_helpers::fx_hash_map_of_fx_hash_map")
    )]
    pub(crate) generics: ModuleNameMap<Arc<GenericFunction>>,
}

impl GenericRegistry {
    /// Create a new, empty generic registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a generic function declaration. If already exists, this is a no-op.
    pub fn register_generic(&mut self, module: ModuleId, name: &str) {
        let _ = self.generic_mut(module, name);
    }

    /// Define a method (see [`GenericFunction::define_method`]), and the
    /// generic if it doesn't exist.
    ///
    /// # Errors
    ///
    /// Fails if `index` differs from that of a method with the same
    /// restrictions.
    pub fn define_method(
        &mut self,
        module: ModuleId,
        name: &str,
        index: Option<i32>,
        method: RegisteredMethod,
    ) -> Result<i32, IndistinguishableMethod> {
        Arc::make_mut(self.generic_mut(module, name)).define_method(index, method)
    }

    pub(crate) fn generic_mut(
        &mut self,
        module: ModuleId,
        name: &str,
    ) -> &mut Arc<GenericFunction> {
        get_or_insert_module_entry_with(&mut self.generics, module, name, || {
            Arc::new(GenericFunction::new(name.to_string()))
        })
    }

    /// Look up a generic function by name.
    #[must_use]
    pub fn get(&self, module: ModuleId, name: &str) -> Option<&GenericFunction> {
        self.entry(module, name).map(|generic| &**generic)
    }

    pub(crate) fn entry(&self, module: ModuleId, name: &str) -> Option<&Arc<GenericFunction>> {
        get_module_entry(&self.generics, module, name)
    }

    /// Check whether a generic with this local name exists in the given module.
    #[must_use]
    pub fn contains(&self, module: ModuleId, name: &str) -> bool {
        contains_module_entry(&self.generics, module, name)
    }

    /// Return all module IDs that define a generic with this local name.
    #[must_use]
    pub fn modules_for_name(&self, name: &str) -> Vec<ModuleId> {
        modules_for_name_from_keys(&self.generics, name)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (ModuleId, &GenericFunction)> {
        self.generics
            .iter()
            .flat_map(|(&module, names)| names.values().map(move |generic| (module, &**generic)))
    }

    /// Check whether a generic already has a method with the given index.
    #[must_use]
    pub fn has_method_index(&self, module: ModuleId, name: &str, index: i32) -> bool {
        self.get(module, name)
            .is_some_and(|g| g.methods().any(|m| m.index == index))
    }

    /// Debug-only structural checks for generic/method bookkeeping.
    #[cfg(any(test, debug_assertions))]
    pub fn debug_assert_consistency(&self) {
        for local_names in self.generics.values() {
            for (name, generic) in local_names {
                assert_eq!(
                    generic.name.as_str(),
                    name.as_ref(),
                    "generic registry key `{name}` does not match generic.name `{}`",
                    generic.name
                );
                let mut indices = std::collections::HashSet::new();
                for method in &generic.methods {
                    assert!(
                        method.index >= 1 && indices.insert(method.index),
                        "generic `{name}` has an invalid or duplicate method index {}",
                        method.index
                    );
                    assert!(
                        method.index < generic.next_index || generic.next_index == i32::MAX,
                        "generic `{name}` can assign the used method index {} again",
                        method.index
                    );
                }
            }
        }
    }
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn main_module() -> ModuleId {
        ModuleId(0)
    }

    // -----------------------------------------------------------------------
    // FunctionEnv tests
    // -----------------------------------------------------------------------

    #[test]
    fn function_env_register_and_get() {
        let mut env = FunctionEnv::new();
        let func = UserFunction {
            name: "double".to_string(),
            parameters: vec!["x".to_string()],
            wildcard_parameter: None,
            body: vec![],
        };
        env.register(main_module(), func);

        let retrieved = env.get(main_module(), "double");
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap().name, "double");
        assert_eq!(retrieved.unwrap().parameters, vec!["x"]);
    }

    #[test]
    fn function_env_get_missing_returns_none() {
        let env = FunctionEnv::new();
        assert!(env.get(main_module(), "nonexistent").is_none());
    }

    #[test]
    fn function_env_contains_reports_presence() {
        let mut env = FunctionEnv::new();
        env.register(
            main_module(),
            UserFunction {
                name: "f".to_string(),
                parameters: vec![],
                wildcard_parameter: None,
                body: vec![],
            },
        );
        assert!(env.contains(main_module(), "f"));
        assert!(!env.contains(main_module(), "missing"));
    }

    #[test]
    fn function_env_register_overwrites_existing() {
        let mut env = FunctionEnv::new();
        let func1 = UserFunction {
            name: "f".to_string(),
            parameters: vec!["a".to_string()],
            wildcard_parameter: None,
            body: vec![],
        };
        let func2 = UserFunction {
            name: "f".to_string(),
            parameters: vec!["b".to_string(), "c".to_string()],
            wildcard_parameter: None,
            body: vec![],
        };
        env.register(main_module(), func1);
        env.register(main_module(), func2);

        let retrieved = env.get(main_module(), "f").unwrap();
        assert_eq!(retrieved.parameters, vec!["b", "c"]);
    }

    #[test]
    fn function_env_same_local_name_in_different_modules() {
        let mut env = FunctionEnv::new();
        let module_a = ModuleId(1);
        let module_b = ModuleId(2);
        env.register(
            module_a,
            UserFunction {
                name: "f".to_string(),
                parameters: vec![],
                wildcard_parameter: None,
                body: vec![],
            },
        );
        env.register(
            module_b,
            UserFunction {
                name: "f".to_string(),
                parameters: vec!["x".to_string()],
                wildcard_parameter: None,
                body: vec![],
            },
        );

        assert!(env.contains(module_a, "f"));
        assert!(env.contains(module_b, "f"));
        assert_eq!(env.get(module_a, "f").unwrap().parameters.len(), 0);
        assert_eq!(env.get(module_b, "f").unwrap().parameters.len(), 1);
    }

    #[test]
    fn function_env_wildcard_parameter_stored() {
        let mut env = FunctionEnv::new();
        let func = UserFunction {
            name: "variadic".to_string(),
            parameters: vec!["first".to_string()],
            wildcard_parameter: Some("rest".to_string()),
            body: vec![],
        };
        env.register(main_module(), func);

        let retrieved = env.get(main_module(), "variadic").unwrap();
        assert_eq!(retrieved.wildcard_parameter, Some("rest".to_string()));
    }

    // -----------------------------------------------------------------------
    // GlobalStore tests
    // -----------------------------------------------------------------------

    #[test]
    fn global_store_set_and_get() {
        let mut store = GlobalStore::new();
        store.set(main_module(), "count", Value::Integer(42));

        let val = store.get(main_module(), "count");
        assert!(val.is_some());
        assert!(val.unwrap().structural_eq(&Value::Integer(42)));
    }

    #[test]
    fn global_store_get_missing_returns_none() {
        let store = GlobalStore::new();
        assert!(store.get(main_module(), "missing").is_none());
    }

    #[test]
    fn global_store_set_overwrites_existing() {
        let mut store = GlobalStore::new();
        store.set(main_module(), "x", Value::Integer(1));
        store.set(main_module(), "x", Value::Integer(2));

        assert!(store
            .get(main_module(), "x")
            .unwrap()
            .structural_eq(&Value::Integer(2)));
    }

    #[test]
    fn global_store_clear_removes_all() {
        let mut store = GlobalStore::new();
        store.set(main_module(), "a", Value::Integer(1));
        store.set(main_module(), "b", Value::Integer(2));
        let _ = store.next_gensym_counter();
        store.clear();

        assert!(store.get(main_module(), "a").is_none());
        assert!(store.get(main_module(), "b").is_none());
        assert_eq!(store.next_gensym_counter(), 2);
    }

    #[test]
    fn global_store_multiple_variables() {
        let mut store = GlobalStore::new();
        store.set(main_module(), "threshold", Value::Integer(50));
        store.set(main_module(), "counter", Value::Integer(0));

        assert!(store
            .get(main_module(), "threshold")
            .unwrap()
            .structural_eq(&Value::Integer(50)));
        assert!(store
            .get(main_module(), "counter")
            .unwrap()
            .structural_eq(&Value::Integer(0)));
    }

    #[test]
    fn global_store_contains_reports_presence() {
        let mut store = GlobalStore::new();
        store.set(main_module(), "x", Value::Integer(1));
        assert!(store.contains(main_module(), "x"));
        assert!(!store.contains(main_module(), "missing"));
    }

    #[test]
    fn global_store_same_local_name_in_different_modules() {
        let mut store = GlobalStore::new();
        let module_a = ModuleId(1);
        let module_b = ModuleId(2);
        store.set(module_a, "g", Value::Integer(1));
        store.set(module_b, "g", Value::Integer(2));
        assert!(store
            .get(module_a, "g")
            .unwrap()
            .structural_eq(&Value::Integer(1)));
        assert!(store
            .get(module_b, "g")
            .unwrap()
            .structural_eq(&Value::Integer(2)));
    }

    #[test]
    fn global_store_gensym_counter_increments() {
        let mut store = GlobalStore::new();
        assert_eq!(store.next_gensym_counter(), 1);
        assert_eq!(store.next_gensym_counter(), 2);
        assert_eq!(store.next_gensym_counter(), 3);
    }

    #[test]
    fn global_store_set_gensym_counter_changes_next_value() {
        let mut store = GlobalStore::new();
        store.set_gensym_counter(10);
        assert_eq!(store.next_gensym_counter(), 10);
        assert_eq!(store.next_gensym_counter(), 11);
    }

    #[test]
    fn global_store_printout_events_roundtrip_and_drain() {
        let mut store = GlobalStore::new();
        store.push_printout_event("t".to_string(), "hello".to_string());
        store.push_printout_event("wtrace".to_string(), "trace".to_string());

        let events = store.take_printout_events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], ("t".to_string(), "hello".to_string()));
        assert_eq!(events[1], ("wtrace".to_string(), "trace".to_string()));
        assert!(store.take_printout_events().is_empty());
    }

    // -----------------------------------------------------------------------
    // GenericRegistry tests
    // -----------------------------------------------------------------------

    #[test]
    fn generic_registry_register_and_get() {
        let mut reg = GenericRegistry::new();
        reg.register_generic(main_module(), "display");
        assert!(reg.get(main_module(), "display").is_some());
        assert_eq!(reg.get(main_module(), "display").unwrap().name, "display");
    }

    #[test]
    fn generic_registry_get_missing_returns_none() {
        let reg = GenericRegistry::new();
        assert!(reg.get(main_module(), "nonexistent").is_none());
    }

    #[test]
    fn generic_registry_contains_reports_presence() {
        let mut reg = GenericRegistry::new();
        reg.register_generic(main_module(), "display");
        assert!(reg.contains(main_module(), "display"));
        assert!(!reg.contains(main_module(), "missing"));
    }

    /// A method of one parameter with these type restrictions.
    fn typed_method(types: &[&str]) -> RegisteredMethod {
        RegisteredMethod {
            index: 0,
            parameters: vec!["x".into()],
            type_restrictions: vec![types.iter().map(|&kind| kind.into()).collect()],
            parameter_queries: vec![None],
            wildcard_parameter: None,
            wildcard_type_restrictions: vec![],
            wildcard_query: None,
            body: vec![],
        }
    }

    fn symbol(name: &str) -> ActionExpr {
        ActionExpr::Literal(ferric_rules_parser::LiteralValue {
            value: ferric_rules_parser::LiteralKind::Symbol(name.into()),
            span: ferric_rules_parser::Span::point(
                ferric_rules_parser::Position {
                    offset: 0,
                    line: 1,
                    column: 1,
                },
                ferric_rules_parser::FileId(0),
            ),
        })
    }

    fn labeled(mut method: RegisteredMethod, label: &str) -> RegisteredMethod {
        method.body = vec![symbol(label)];
        method
    }

    /// Each method's index and label, in dispatch order.
    fn dispatch_order(generic: &GenericFunction) -> Vec<(i32, String)> {
        let label = |method: &RegisteredMethod| match &method.body[..] {
            [ActionExpr::Literal(literal)] => match &literal.value {
                ferric_rules_parser::LiteralKind::Symbol(label) => label.clone(),
                other => panic!("unexpected label {other:?}"),
            },
            other => panic!("unexpected body {other:?}"),
        };
        let methods = generic.methods.iter();
        methods
            .map(|method| (method.index, label(method)))
            .collect()
    }

    fn labels(generic: &GenericFunction) -> Vec<String> {
        let methods = dispatch_order(generic).into_iter();
        methods.map(|(_, label)| label).collect()
    }

    #[test]
    fn generic_registry_method_auto_creates_generic() {
        let mut reg = GenericRegistry::new();
        let index = reg.define_method(main_module(), "format", None, typed_method(&["INTEGER"]));
        assert_eq!(index, Ok(1));
        assert_eq!(reg.get(main_module(), "format").unwrap().methods.len(), 1);
        reg.debug_assert_consistency();
    }

    /// The cyclic set A=(($?x INTEGER)), B=((?x NUMBER) $?y), C=(?x):
    /// A outranks B, B outranks C, and C outranks A.
    fn cyclic_method(label: &str) -> RegisteredMethod {
        let mut method = typed_method(if label == "B" { &["NUMBER"] } else { &[] });
        match label {
            "A" => {
                method.parameters.clear();
                method.type_restrictions.clear();
                method.parameter_queries.clear();
                method.wildcard_parameter = Some("x".into());
                method.wildcard_type_restrictions = vec!["INTEGER".into()];
            }
            "B" => method.wildcard_parameter = Some("y".into()),
            _ => {}
        }
        labeled(method, label)
    }

    #[test]
    fn methods_are_inserted_in_definition_order_whatever_their_indices() {
        for (definitions, expected) in [
            ([(1, "A"), (2, "B"), (3, "C")], ["C", "A", "B"]),
            ([(1, "C"), (2, "A"), (3, "B")], ["B", "C", "A"]),
            ([(3, "C"), (1, "A"), (2, "B")], ["B", "C", "A"]),
        ] {
            let mut generic = GenericFunction::new("g".into());
            for (index, label) in definitions {
                let defined = generic.define_method(Some(index), cyclic_method(label));
                assert_eq!(defined, Ok(index));
            }
            assert_eq!(labels(&generic), expected);
        }
    }

    #[test]
    fn unranked_methods_keep_their_definition_order() {
        // CLIPS: ((?x INTEGER SYMBOL)) and ((?x INTEGER STRING (eq ?x 1)))
        // differ without either outranking, so the query does not promote
        // the later method.
        let mut generic = GenericFunction::new("g".into());
        let first = labeled(typed_method(&["INTEGER", "SYMBOL"]), "first");
        let mut second = labeled(typed_method(&["INTEGER", "STRING"]), "second");
        second.parameter_queries = vec![Some(symbol("TRUE"))];
        assert_eq!(generic.define_method(None, first), Ok(1));
        assert_eq!(generic.define_method(None, second), Ok(2));
        assert_eq!(labels(&generic), ["first", "second"]);
    }

    #[test]
    fn a_method_with_the_same_restrictions_is_replaced_in_place() {
        let mut generic = GenericFunction::new("g".into());
        for (index, types, label) in [
            (None, "NUMBER", "number"),
            (None, "INTEGER", "integer"),
            (None, "FLOAT", "float"),
            (None, "INTEGER", "integer again"),
            (Some(1), "NUMBER", "number again"),
        ] {
            let method = labeled(typed_method(&[types]), label);
            generic.define_method(index, method).unwrap();
        }
        let expected = [(2, "integer again"), (3, "float"), (1, "number again")];
        assert_eq!(
            dispatch_order(&generic),
            expected.map(|(index, label)| (index, label.to_string()))
        );
        // A replacement does not use up an index.
        assert_eq!(generic.define_method(None, typed_method(&[])), Ok(4));
    }

    #[test]
    fn another_index_for_the_same_restrictions_is_rejected() {
        let mut generic = GenericFunction::new("g".into());
        let original = labeled(typed_method(&["INTEGER"]), "original");
        generic.define_method(Some(1), original).unwrap();
        let error = generic
            .define_method(Some(2), typed_method(&["INTEGER"]))
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "[GENRCPSR2] New method #2 would be indistinguishable from method #1."
        );
        assert_eq!(dispatch_order(&generic), [(1, "original".to_string())]);
        assert_eq!(generic.next_index, 2);
    }

    #[test]
    fn a_reused_index_moves_to_the_position_of_the_new_method() {
        let unranked = |second: &str| typed_method(&["INTEGER", second]);
        // The old method with the index comes before, or after, the new one.
        for (replaced, method, expected) in [
            (1, unranked("STRING"), ["B", "new", "C"]),
            (3, typed_method(&["INTEGER"]), ["new", "A", "B"]),
            (2, typed_method(&["INTEGER"]), ["new", "A", "C"]),
        ] {
            let mut generic = GenericFunction::new("g".into());
            for (kind, label) in [("SYMBOL", "A"), ("FLOAT", "B"), ("LEXEME", "C")] {
                let method = labeled(unranked(kind), label);
                generic.define_method(None, method).unwrap();
            }
            assert_eq!(labels(&generic), ["A", "B", "C"]);
            let defined = generic.define_method(Some(replaced), labeled(method, "new"));
            assert_eq!(defined, Ok(replaced));
            assert_eq!(labels(&generic), expected);
        }
    }

    #[test]
    fn auto_indices_follow_the_highest_index() {
        let mut generic = GenericFunction::new("f".into());
        assert_eq!(
            generic.define_method(None, typed_method(&["INTEGER"])),
            Ok(1)
        );
        assert_eq!(generic.define_method(None, typed_method(&["FLOAT"])), Ok(2));
        assert_eq!(
            generic.define_method(Some(10), typed_method(&["SYMBOL"])),
            Ok(10)
        );
        assert_eq!(
            generic.define_method(Some(5), typed_method(&["STRING"])),
            Ok(5)
        );
        assert_eq!(generic.define_method(None, typed_method(&[])), Ok(11));
    }

    #[test]
    fn auto_indices_after_the_highest_index_start_over_from_the_lowest_unused() {
        for highest in [i32::MAX - 1, i32::MAX] {
            let mut reg = GenericRegistry::new();
            let mut assign = |index, kind: &str| {
                reg.define_method(main_module(), "f", index, typed_method(&[kind]))
                    .unwrap()
            };
            assert_eq!(assign(Some(2), "INTEGER"), 2);
            assert_eq!(assign(Some(highest), "FLOAT"), highest);
            assert_eq!(assign(None, "SYMBOL"), 1);
            assert_eq!(assign(None, "STRING"), 3);
            assert_eq!(assign(None, "MULTIFIELD"), 4);
            reg.debug_assert_consistency();
        }
    }

    /// Addresses of both pieces of code for the callables exercised below.
    fn translation<T>(
        entry: &Arc<CallableEntry<T>>,
    ) -> Option<(*const ParameterLayout, *const RuntimeExpr)> {
        assert_eq!(
            Arc::strong_count(entry),
            1,
            "a finished call kept the entry"
        );
        let parameters = entry.code.parameters.get();
        let body = entry.code.body.get();
        assert_eq!(parameters.is_some(), body.is_some());
        Some((Arc::as_ptr(parameters?), body?.as_ptr()))
    }

    #[test]
    fn calls_share_one_translation_of_a_callable() {
        let mut engine = crate::Engine::new(crate::EngineConfig::utf8());
        engine
            .load_str(
                "(deffunction f (?x) (+ ?x 1))
                 (defmethod g ((?x INTEGER (> ?x 0))) (+ 1 (call-next-method)))
                 (defmethod g (?x) ?x)",
            )
            .unwrap();
        let main = engine.module_registry.main_module_id();
        let translations = |engine: &crate::Engine| {
            let generic = engine.generics.entry(main, "g").unwrap();
            assert_eq!(Arc::strong_count(generic), 1);
            let methods = generic.methods.iter().map(translation);
            std::iter::once(translation(engine.functions.entry(main, "f").unwrap()))
                .chain(methods)
                .collect::<Vec<_>>()
        };
        assert_eq!(translations(&engine), [None; 3]);
        assert!(engine.eval_str("(f)").is_err());
        assert!(engine.eval_str("(g)").is_err());
        assert_eq!(translations(&engine), [None; 3]);
        let calls = "(+ (f 1) (g 1) (funcall f 1) (call-specific-method g 1 1))";
        engine.eval_str(calls).unwrap();
        let first = translations(&engine);
        assert!(first.iter().all(Option::is_some));
        engine.eval_str(calls).unwrap();
        assert_eq!(translations(&engine), first);
        // A new definition has its own translation.
        engine
            .load_str("(deffunction f (?x) (+ ?x 2)) (defmethod g (?y) 7)")
            .unwrap();
        assert_eq!(translations(&engine), [None, first[1], None]);
        assert!(matches!(engine.eval_str(calls), Ok(Value::Integer(22))));
    }

    #[test]
    fn restriction_can_prepare_parameters_without_translating_the_body() {
        let mut engine = crate::Engine::new(crate::EngineConfig::utf8());
        engine
            .load_str(
                "(defmethod g ((?x INTEGER (= ?x (length$ ?rest))) $?rest) (+ ?x (length$ ?rest)))",
            )
            .unwrap();
        let main = engine.module_registry.main_module_id();
        let method = Arc::clone(&engine.generics.entry(main, "g").unwrap().methods[0]);
        assert!(engine.eval_str("(g word)").is_err());
        assert!(method.code.parameters.get().is_none());
        assert!(engine.eval_str("(g 2 a)").is_err());
        let layout = method.code.parameters.get().unwrap();
        assert!(method.code.body.get().is_none());
        assert!(matches!(
            engine.eval_str("(g 2 (create$ a b))"),
            Ok(Value::Integer(4))
        ));
        assert!(matches!(
            engine.eval_str("(call-specific-method g 1 0)"),
            Ok(Value::Integer(0))
        ));
        assert!(Arc::ptr_eq(layout, method.code.parameters.get().unwrap()));
    }

    #[cfg(feature = "serde")]
    #[test]
    fn only_definitions_cross_the_snapshot_boundary() {
        let mut engine = crate::Engine::new(crate::EngineConfig::utf8());
        engine
            .load_str(
                "(deffunction f (?a ?b) (- ?a ?b))
             (defmethod g ((?b INTEGER (> ?b 0)) ?a) (f ?a ?b))",
            )
            .unwrap();
        assert!(matches!(engine.eval_str("(g 3 8)"), Ok(Value::Integer(5))));
        let main = engine.module_registry.main_module_id();
        for &format in crate::SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = crate::Engine::deserialize(&bytes, format).unwrap();
            assert!(restored
                .functions
                .entry(main, "f")
                .unwrap()
                .code
                .parameters
                .get()
                .is_none());
            assert!(restored.generics.entry(main, "g").unwrap().methods[0]
                .code
                .parameters
                .get()
                .is_none());
            assert!(matches!(
                restored.eval_str("(funcall g 5 1)"),
                Ok(Value::Integer(-4))
            ));
        }
    }

    #[test]
    fn generic_registry_has_method_index() {
        let mut reg = GenericRegistry::new();
        reg.define_method(main_module(), "f", Some(3), typed_method(&[]))
            .unwrap();
        assert!(reg.has_method_index(main_module(), "f", 3));
        assert!(!reg.has_method_index(main_module(), "f", 2));
        assert!(!reg.has_method_index(main_module(), "missing", 3));
    }

    #[test]
    fn generic_registry_same_local_name_in_different_modules() {
        let mut reg = GenericRegistry::new();
        let module_a = ModuleId(1);
        let module_b = ModuleId(2);
        reg.register_generic(module_a, "g");
        reg.register_generic(module_b, "g");
        assert!(reg.get(module_a, "g").is_some());
        assert!(reg.get(module_b, "g").is_some());
    }

    #[test]
    fn debug_consistency_checks_pass_for_valid_state() {
        let mut fenv = FunctionEnv::new();
        fenv.register(
            main_module(),
            UserFunction {
                name: "f".to_string(),
                parameters: vec![],
                wildcard_parameter: None,
                body: vec![],
            },
        );
        fenv.debug_assert_consistency();

        let mut globals = GlobalStore::new();
        globals.set(main_module(), "g", Value::Integer(1));
        globals.debug_assert_consistency();

        let mut reg = GenericRegistry::new();
        for kind in ["INTEGER", "FLOAT"] {
            reg.define_method(main_module(), "m", None, typed_method(&[kind]))
                .unwrap();
        }
        reg.debug_assert_consistency();
    }

    // -----------------------------------------------------------------------
    // Property tests: FunctionEnv & GlobalStore
    // -----------------------------------------------------------------------

    use proptest::prelude::*;

    /// Pre-defined pool of `ModuleId`s for property tests.
    fn prop_module_pool() -> [ModuleId; 3] {
        [ModuleId(0), ModuleId(1), ModuleId(2)]
    }

    /// Pre-defined pool of function/global names for property tests.
    const PROP_NAME_POOL: &[&str] = &["alpha", "beta", "gamma", "delta", "epsilon"];

    /// Build a minimal `UserFunction` with a given name and no body.
    fn make_user_func(name: &str) -> UserFunction {
        UserFunction {
            name: name.to_string(),
            parameters: vec![],
            wildcard_parameter: None,
            body: vec![],
        }
    }

    /// A single operation applied to `FunctionEnv` and the shadow model.
    #[derive(Clone, Debug)]
    enum FnOp {
        /// Register a user function at `modules[module_idx]` / `PROP_NAME_POOL[name_idx]`.
        Register { module_idx: usize, name_idx: usize },
        /// Query `get()` at `modules[module_idx]` / `PROP_NAME_POOL[name_idx]`.
        Get { module_idx: usize, name_idx: usize },
        /// Query `contains()` at `modules[module_idx]` / `PROP_NAME_POOL[name_idx]`.
        Contains { module_idx: usize, name_idx: usize },
    }

    fn fn_op_strategy() -> impl Strategy<Value = FnOp> {
        prop_oneof![
            3 => (any::<usize>(), any::<usize>())
                .prop_map(|(m, n)| FnOp::Register { module_idx: m, name_idx: n }),
            2 => (any::<usize>(), any::<usize>())
                .prop_map(|(m, n)| FnOp::Get { module_idx: m, name_idx: n }),
            2 => (any::<usize>(), any::<usize>())
                .prop_map(|(m, n)| FnOp::Contains { module_idx: m, name_idx: n }),
        ]
    }

    proptest! {
        /// Registering a function and retrieving it returns the same function.
        ///
        /// Invariants:
        /// - `get(module, name)` after `register` returns Some with the correct name.
        /// - `contains(module, name)` agrees with the shadow model's record.
        /// - `debug_assert_consistency` passes after every operation.
        #[test]
        fn function_env_register_get_contains_consistent(
            ops in prop::collection::vec(fn_op_strategy(), 0..60)
        ) {
            let modules = prop_module_pool();
            let mut env = FunctionEnv::new();
            // Shadow model: (module_id, name) → registered.
            let mut model: std::collections::HashMap<(ModuleId, String), bool> =
                std::collections::HashMap::new();

            for op in &ops {
                match *op {
                    FnOp::Register { module_idx, name_idx } => {
                        let module = modules[module_idx % modules.len()];
                        let name = PROP_NAME_POOL[name_idx % PROP_NAME_POOL.len()];
                        env.register(module, make_user_func(name));
                        model.insert((module, name.to_string()), true);
                    }
                    FnOp::Get { module_idx, name_idx } => {
                        let module = modules[module_idx % modules.len()];
                        let name = PROP_NAME_POOL[name_idx % PROP_NAME_POOL.len()];
                        let result = env.get(module, name);
                        let expected_present = model.contains_key(&(module, name.to_string()));
                        if expected_present {
                            // A registered function must be retrievable.
                            prop_assert!(
                                result.is_some(),
                                "get({module:?}, {name}) should return Some after register"
                            );
                            // The returned name must match the registration key.
                            prop_assert_eq!(
                                result.unwrap().name.as_str(),
                                name,
                                "retrieved function name must match registered name"
                            );
                        } else {
                            // An unregistered entry must return None.
                            prop_assert!(
                                result.is_none(),
                                "get({module:?}, {name}) should return None if not registered"
                            );
                        }
                    }
                    FnOp::Contains { module_idx, name_idx } => {
                        let module = modules[module_idx % modules.len()];
                        let name = PROP_NAME_POOL[name_idx % PROP_NAME_POOL.len()];
                        let actual = env.contains(module, name);
                        let expected = model.contains_key(&(module, name.to_string()));
                        // `contains` must agree with the shadow model.
                        prop_assert_eq!(
                            actual,
                            expected,
                            "contains({:?}, {}) mismatch",
                            module,
                            name
                        );
                    }
                }

                // After every step the registry must be internally consistent.
                env.debug_assert_consistency();
            }
        }

        /// Re-registering the same (module, name) pair replaces the old definition.
        ///
        /// Postcondition: the most-recently-registered function is the one retrieved.
        #[test]
        fn function_env_register_overwrites(
            module_idx in 0usize..3,
            name_idx in 0usize..5,
        ) {
            let modules = prop_module_pool();
            let module = modules[module_idx % modules.len()];
            let name = PROP_NAME_POOL[name_idx % PROP_NAME_POOL.len()];

            let mut env = FunctionEnv::new();
            // Register with one parameter.
            let mut first = make_user_func(name);
            first.parameters = vec!["x".to_string()];
            env.register(module, first);

            // Re-register with two parameters.
            let mut second = make_user_func(name);
            second.parameters = vec!["a".to_string(), "b".to_string()];
            env.register(module, second);

            // The latest registration must win.
            let retrieved = env.get(module, name).unwrap();
            prop_assert_eq!(
                retrieved.parameters.len(),
                2,
                "re-registered function must have the new parameter list"
            );

            env.debug_assert_consistency();
        }
    }

    // -----------------------------------------------------------------------
    // Property tests: GlobalStore
    // -----------------------------------------------------------------------

    /// A single operation applied to `GlobalStore` and the shadow model.
    #[derive(Clone, Debug)]
    enum GlobalOp {
        /// Set an integer value at `modules[module_idx]` / `PROP_NAME_POOL[name_idx]`.
        Set {
            module_idx: usize,
            name_idx: usize,
            value: i64,
        },
        /// Query `get()` for presence and value.
        Get { module_idx: usize, name_idx: usize },
        /// Advance gensym counter by one step.
        NextGensym,
        /// Set gensym counter to an arbitrary value (may be ≤ 0 to exercise floor).
        SetGensymCounter { value: i64 },
        /// Push a printout event drawn from small channel/text pools.
        PushPrintoutEvent { channel_idx: usize, text_idx: usize },
        /// Drain all queued printout events.
        TakePrintoutEvents,
        /// Clear the store.
        Clear,
    }

    const PROP_CHANNELS: &[&str] = &["t", "trace", "wdialog"];
    const PROP_TEXTS: &[&str] = &["hello", "world", "foo", "bar"];

    fn global_op_strategy() -> impl Strategy<Value = GlobalOp> {
        prop_oneof![
            3 => (any::<usize>(), any::<usize>(), any::<i64>())
                .prop_map(|(m, n, v)| GlobalOp::Set { module_idx: m, name_idx: n, value: v }),
            2 => (any::<usize>(), any::<usize>())
                .prop_map(|(m, n)| GlobalOp::Get { module_idx: m, name_idx: n }),
            2 => Just(GlobalOp::NextGensym),
            1 => any::<i64>().prop_map(|v| GlobalOp::SetGensymCounter { value: v }),
            2 => (any::<usize>(), any::<usize>())
                .prop_map(|(c, t)| GlobalOp::PushPrintoutEvent {
                    channel_idx: c,
                    text_idx: t,
                }),
            1 => Just(GlobalOp::TakePrintoutEvents),
            1 => Just(GlobalOp::Clear),
        ]
    }

    proptest! {
        /// Full shadow-model test for GlobalStore.
        ///
        /// Invariants verified after each step:
        /// - get after set returns the set integer value.
        /// - Unset keys return None from get().
        /// - next_gensym_counter returns the expected monotonically-advancing value.
        /// - set_gensym_counter floors at 1.
        /// - Printout events are drained in FIFO order; second drain returns empty.
        /// - clear removes values and events but preserves the gensym counter.
        /// - debug_assert_consistency passes at every step.
        #[test]
        fn global_store_shadow_model(
            ops in prop::collection::vec(global_op_strategy(), 0..80)
        ) {
            let modules = prop_module_pool();
            let mut store = GlobalStore::new();

            // Shadow model state.
            let mut model_values: std::collections::HashMap<(ModuleId, String), i64> =
                std::collections::HashMap::new();
            let mut model_gensym: i64 = 1;
            let mut model_events: std::collections::VecDeque<(String, String)> =
                std::collections::VecDeque::new();

            for op in &ops {
                match *op {
                    GlobalOp::Set { module_idx, name_idx, value } => {
                        let module = modules[module_idx % modules.len()];
                        let name = PROP_NAME_POOL[name_idx % PROP_NAME_POOL.len()];
                        store.set(module, name, Value::Integer(value));
                        model_values.insert((module, name.to_string()), value);
                    }
                    GlobalOp::Get { module_idx, name_idx } => {
                        let module = modules[module_idx % modules.len()];
                        let name = PROP_NAME_POOL[name_idx % PROP_NAME_POOL.len()];
                        let actual = store.get(module, name);
                        if let Some(&expected_val) =
                            model_values.get(&(module, name.to_string()))
                        {
                            // Key must be present and return the correct integer.
                            let val =
                                actual.expect("get should return Some for a set key");
                            prop_assert!(
                                val.structural_eq(&Value::Integer(expected_val)),
                                "get({module:?}, {name}) returned wrong value"
                            );
                        } else {
                            // Key must be absent.
                            prop_assert!(
                                actual.is_none(),
                                "get({module:?}, {name}) should return None for unset key"
                            );
                        }
                    }
                    GlobalOp::NextGensym => {
                        let returned = store.next_gensym_counter();
                        // Must return the model's expected counter value.
                        prop_assert_eq!(
                            returned,
                            model_gensym,
                            "next_gensym_counter must return model counter"
                        );
                        // Saturating-add mirrors the implementation.
                        model_gensym = model_gensym.saturating_add(1);
                    }
                    GlobalOp::SetGensymCounter { value } => {
                        store.set_gensym_counter(value);
                        // Implementation floors at 1.
                        model_gensym = value.max(1);
                    }
                    GlobalOp::PushPrintoutEvent { channel_idx, text_idx } => {
                        let channel =
                            PROP_CHANNELS[channel_idx % PROP_CHANNELS.len()].to_string();
                        let text = PROP_TEXTS[text_idx % PROP_TEXTS.len()].to_string();
                        store.push_printout_event(channel.clone(), text.clone());
                        model_events.push_back((channel, text));
                    }
                    GlobalOp::TakePrintoutEvents => {
                        let actual_events = store.take_printout_events();
                        // Must match the model queue in FIFO order.
                        let expected: Vec<_> = model_events.drain(..).collect();
                        prop_assert_eq!(
                            actual_events,
                            expected,
                            "take_printout_events must return events in FIFO order"
                        );
                        // After draining, a second take must return empty.
                        let again = store.take_printout_events();
                        prop_assert!(
                            again.is_empty(),
                            "second take_printout_events must return empty vec"
                        );
                    }
                    GlobalOp::Clear => {
                        store.clear();
                        // Values and events are removed; gensym counter is preserved.
                        model_values.clear();
                        model_events.clear();
                        // model_gensym intentionally NOT reset — clear preserves it.
                    }
                }

                // After every step the store must be internally consistent.
                store.debug_assert_consistency();
            }
        }

        /// Gensym counter increments strictly.
        ///
        /// Invariant: each successive call to `next_gensym_counter` returns a value
        /// strictly greater than the one before it.
        #[test]
        fn gensym_counter_strictly_increasing(n_steps in 1usize..50) {
            let mut store = GlobalStore::new();
            let mut prev = store.next_gensym_counter();
            for _ in 1..n_steps {
                let next = store.next_gensym_counter();
                prop_assert!(
                    next > prev,
                    "gensym counter must be strictly increasing: {prev} then {next}"
                );
                prev = next;
            }
        }

        /// `set_gensym_counter` floors at 1 for any non-positive input.
        ///
        /// Invariant: calling `set_gensym_counter(v)` with v ≤ 0 causes
        /// `next_gensym_counter()` to return 1.
        #[test]
        fn set_gensym_counter_floors_at_one(v in i64::MIN..=0i64) {
            let mut store = GlobalStore::new();
            store.set_gensym_counter(v);
            let result = store.next_gensym_counter();
            prop_assert_eq!(
                result,
                1,
                "set_gensym_counter({}) must floor at 1",
                v
            );
        }

        /// `clear` preserves the gensym counter.
        ///
        /// Invariant: the gensym counter value in effect just before `clear()`
        /// is returned correctly immediately after.
        #[test]
        fn clear_preserves_gensym_counter(advance in 1usize..20) {
            let mut store = GlobalStore::new();
            let mut expected_next: i64 = 1;
            for _ in 0..advance {
                store.next_gensym_counter();
                expected_next = expected_next.saturating_add(1);
            }
            store.clear();
            let after_clear = store.next_gensym_counter();
            prop_assert_eq!(
                after_clear,
                expected_next,
                "clear must not reset the gensym counter"
            );
        }
    }

    // -----------------------------------------------------------------------
    // Property tests: GenericFunction & GenericRegistry
    // -----------------------------------------------------------------------

    /// Distinct restrictions. With single types, a repeated definition always
    /// finds the first one: whatever it outranks comes later.
    const METHOD_TYPES: [&[&str]; 6] = [
        &[],
        &["NUMBER"],
        &["INTEGER"],
        &["FLOAT"],
        &["LEXEME"],
        &["SYMBOL"],
    ];

    /// Operations for the `GenericRegistry` shadow-model property test.
    #[derive(Clone, Debug)]
    enum GenericOp {
        /// Register a generic by (`module_idx`, `name_idx`) — no-op if already present.
        Generic(usize, usize),
        /// Define a method with the restrictions `METHOD_TYPES[types_idx]`.
        Method(usize, usize, usize, Option<i32>),
    }

    fn generic_op_strategy() -> impl Strategy<Value = GenericOp> {
        prop_oneof![
            2 => (0usize..3, 0usize..5).prop_map(|(m, n)| GenericOp::Generic(m, n)),
            6 => (0usize..3, 0usize..5, 0..METHOD_TYPES.len(), prop::option::of(1i32..12))
                .prop_map(|(m, n, types, index)| GenericOp::Method(m, n, types, index)),
        ]
    }

    /// The `METHOD_TYPES` index of each method, by method index.
    type ShadowMethods = std::collections::BTreeMap<i32, usize>;

    proptest! {
        /// Shadow-model invariant test for GenericRegistry.
        ///
        /// We execute a random sequence of register_generic / define_method
        /// operations against both a `GenericRegistry` and a shadow model that
        /// maps each method index to its restrictions, then verify at every
        /// step that:
        ///   - the same restrictions keep their index, and reject another one
        ///   - other methods get the index asked for, or the next one
        ///   - has_method_index agrees with the shadow model
        ///   - debug_assert_consistency() passes (unique indices, names)
        #[test]
        fn generic_registry_shadow_model(
            ops in prop::collection::vec(generic_op_strategy(), 1..40)
        ) {
            let modules = [ModuleId(0), ModuleId(1), ModuleId(2)];
            let names = ["alpha", "beta", "gamma", "delta", "epsilon"];
            // The generics' methods, and the highest index each has used.
            let mut shadow = std::collections::HashMap::<(usize, usize), (ShadowMethods, i32)>::new();
            let mut reg = GenericRegistry::new();

            for op in &ops {
                match *op {
                    GenericOp::Generic(mi, ni) => {
                        reg.register_generic(modules[mi], names[ni]);
                        shadow.entry((mi, ni)).or_default();
                    }
                    GenericOp::Method(mi, ni, types, index) => {
                        let (methods, highest) = shadow.entry((mi, ni)).or_default();
                        let same = methods.iter().find(|(_, other)| **other == types);
                        let expected = match (same.map(|(existing, _)| *existing), index) {
                            (Some(existing), Some(index)) if index != existing => {
                                Err(IndistinguishableMethod { index, existing })
                            }
                            (Some(existing), _) => Ok(existing),
                            (None, index) => Ok(index.unwrap_or(*highest + 1)),
                        };
                        if let Ok(index) = expected {
                            methods.insert(index, types);
                            *highest = (*highest).max(index);
                        }
                        let method = typed_method(METHOD_TYPES[types]);
                        prop_assert_eq!(
                            reg.define_method(modules[mi], names[ni], index, method),
                            expected
                        );
                    }
                }

                reg.debug_assert_consistency();
                for (&(mi, ni), (methods, highest)) in &shadow {
                    let generic = reg.get(modules[mi], names[ni]).unwrap();
                    prop_assert_eq!(&generic.name, names[ni]);
                    prop_assert_eq!(generic.methods.len(), methods.len());
                    for index in 1..=*highest {
                        prop_assert_eq!(
                            reg.has_method_index(modules[mi], names[ni], index),
                            methods.contains_key(&index)
                        );
                    }
                }
            }
        }
    }
}
