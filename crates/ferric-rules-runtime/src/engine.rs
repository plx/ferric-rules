//! The Ferric rules engine.
//!
//! This module provides the main `Engine` type, which is the primary interface
//! for embedding applications, including fact assertion/retraction and
//! transferable ownership for serialized host work.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use smallvec::SmallVec;
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::Arc;
use thiserror::Error;

use ferric_rules_core::beta::RuleId;
use ferric_rules_core::{
    EncodingError, Fact, FactBase, FactId, FactInsertionResult, FerricString, MatchLimit, Relation,
    ReteCompiler, ReteNetwork, Symbol, SymbolTable, TemplateFact, TemplateId, Value,
};

use crate::actions::{self, ActionError, CompiledRuleInfo};
use crate::config::EngineConfig;
use crate::evaluator::RuntimeExpr;
use crate::execution::{FiredRule, HaltReason, RunLimit, RunResult};
use crate::functions::{
    get_module_entry, get_or_insert_module_entry_with, ActiveCallable, FunctionEnv,
    GenericRegistry, GlobalStore, ModuleNameMap,
};
use crate::host::{
    FactHandle, HostFact, HostState, HostValue, IntoHostFields, SymbolHandle, HOST_VALUE_MAX_ITEMS,
};
use crate::modules::{ModuleId, ModuleRegistry};
use crate::qualified_name::{parse_qualified_name, QualifiedName};
use crate::router::OutputRouter;
use crate::template_identity::{declaration_owners, initial_fact_declaration, DeclarationOwners};
use crate::templates::RegisteredTemplate;
use crate::tracing_support::{ferric_event, ferric_span};

fn run_result(rules_fired: usize, halt_reason: HaltReason) -> RunResult {
    RunResult {
        rules_fired,
        halt_reason,
    }
}

/// Dense indexed storage for per-rule data, keyed by `RuleId`.
///
/// This uses a `Vec<Option<T>>` instead of a `HashMap` because `RuleId`s are
/// initially allocated by `ReteCompiler` starting at 1. Retired slots are reused
/// after successful planning, so reload/undefine cycles do not accumulate holes
/// or consume new metadata slots. Rule IDs are internal executable identities,
/// not durable identities for a source rule across replacement.
///
/// Direct indexed access provides faster O(1) lookups on the execution hot
/// path (activation selection, rule firing, agenda display) compared to
/// hash-based lookup.
pub(crate) type RuleIndex<T> = Vec<Option<T>>;

/// The compiled variants of each rule, by owning module and local name and in
/// slot order. An `or` condition gives a rule several.
pub(crate) type RuleNameIndex = ModuleNameMap<SmallVec<[RuleId; 1]>>;

/// A named seed definition. Vector order is definition order; replacement
/// moves the definition to the end of its module's reset sequence.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct RegisteredDeffacts {
    pub module: ModuleId,
    pub name: String,
    /// A reset holds the definitions it started with while evaluating them
    /// against the mutable engine. Share their immutable expression trees.
    pub facts: Arc<Vec<crate::fact_initializer::PreparedFact>>,
}

/// A defglobal definition. Vector order is definition order; a redefinition
/// keeps its place.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct RegisteredGlobal {
    /// The module that owns the global.
    pub module: ModuleId,
    pub name: String,
    /// The module the initializer was written in, where its names resolve. An
    /// initializer that selects another module gives that one its global.
    pub initializer_module: ModuleId,
    pub initializer: Arc<RuntimeExpr>,
}

pub(crate) fn rule_index_get<T>(entries: &[Option<T>], rule_id: RuleId) -> Option<&T> {
    entries.get(rule_id.0 as usize)?.as_ref()
}

/// Whether a run may fire a rule while `focus` is on top of the focus stack.
/// A rule without metadata is eligible, so that firing it reports the fault.
fn focus_eligibility<'a>(
    rule_info: &'a RuleIndex<Arc<CompiledRuleInfo>>,
    rule_modules: &'a RuleIndex<ModuleId>,
    focus: ModuleId,
) -> impl Fn(RuleId) -> bool + 'a {
    move |rule| {
        rule_index_get(rule_info, rule).is_none()
            || rule_index_get(rule_modules, rule).map_or(true, |module| *module == focus)
    }
}

pub(crate) fn rule_index_insert<T>(
    entries: &mut RuleIndex<T>,
    rule_id: RuleId,
    value: T,
) -> Option<T> {
    let index = rule_id.0 as usize;
    if entries.len() <= index {
        entries.resize_with(index + 1, || None);
    }
    entries[index].replace(value)
}

/// Result of attempting to assert a fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactAssertionResult<Id = FactHandle> {
    /// A new fact was inserted and propagated through the RETE network.
    Asserted(Id),
    /// Duplication was disabled and an equivalent active fact already existed.
    Duplicate(Id),
}

impl<Id: Copy> FactAssertionResult<Id> {
    /// Return the newly asserted or existing equivalent fact ID.
    #[must_use]
    pub fn fact_id(self) -> Id {
        match self {
            Self::Asserted(fact_id) | Self::Duplicate(fact_id) => fact_id,
        }
    }

    /// Return whether this assertion created a new fact.
    #[must_use]
    pub fn was_asserted(self) -> bool {
        matches!(self, Self::Asserted(_))
    }
}

/// The construct identity a fact holds in use while it is assembled
/// (see [`Engine::with_active_fact`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum FactIdentity {
    Template(TemplateId),
    Ordered(Relation),
}

/// The Ferric rules engine.
///
/// This is the main entry point for embedding applications. The engine is
/// `Send`: ownership can move to another thread for use and destruction.
/// Mutation requires exclusive access. Use a host mutex when multiple threads
/// need to operate on one engine.
///
/// The engine is also `Sync`: shared references may be read concurrently.
/// Mutating operations still require exclusive access. Owned values and shared
/// match metadata can be cloned and used independently of an engine on other
/// threads. The C handle has its own serialized-call contract.
///
/// ```
/// use ferric_rules_runtime::Engine;
/// fn assert_send<T: Send>() {}
/// assert_send::<Engine>();
/// ```
///
/// ```
/// use ferric_rules_runtime::Engine;
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<Engine>();
/// ```
///
/// ## Capabilities
///
/// - Source loading (`load_str`, `load_file`) and rule compilation into a
///   shared Rete network; see the crate documentation for supported constructs.
/// - Fact assertion, retraction, and queries (`assert_ordered`, `assert`,
///   `retract`, `get_fact`, `facts`).
/// - Execution (`run`, `step`, `halt`, `reset`, `clear`) with Depth, Breadth,
///   LEX, and MEA conflict strategies and a module focus stack.
/// - Per-channel output capture (`get_output`) and queued input (`push_input`)
///   for `read` and `readline`.
#[allow(clippy::struct_excessive_bools)] // Independent execution, recursion, and fact-chronology state.
pub struct Engine {
    pub(crate) fact_base: FactBase,
    pub(crate) host: HostState,
    pub(crate) symbol_table: SymbolTable,
    pub(crate) config: EngineConfig,
    pub(crate) rete: ReteNetwork,
    pub(crate) compiler: ReteCompiler,
    /// Registered deffacts for re-assertion on reset.
    pub(crate) registered_deffacts: Vec<RegisteredDeffacts>,
    /// Compiled rule info for action execution.
    pub(crate) rule_info: RuleIndex<Arc<CompiledRuleInfo>>,
    /// Registered template definitions: name → `TemplateId`.
    pub(crate) template_ids: HashMap<Box<str>, TemplateId>,
    /// Template slot metadata indexed by `TemplateId`.
    // Definitions are immutable after installation. Actions and owned host facts
    // retain a cheap handle; redefinition installs a fresh allocation so captured
    // facts keep the exact shape against which they were validated.
    pub(crate) template_defs: slotmap::SlotMap<TemplateId, Arc<RegisteredTemplate>>,
    /// Persistent template names in declaration order, including implicit ordered relations.
    pub(crate) template_declarations: Vec<(ModuleId, String)>,
    /// The modules that declare each name; derived and omitted from snapshots.
    pub(crate) template_declaration_owners: DeclarationOwners,
    pub(crate) template_local_ids: crate::loader::TemplateLocalIndex,
    /// Output router for capturing `printout` and related I/O.
    pub(crate) router: OutputRouter,
    /// Registry of user-defined functions loaded via `deffunction`.
    pub(crate) functions: FunctionEnv,
    /// Runtime storage for `defglobal` variables.
    pub(crate) globals: GlobalStore,
    /// Registered defglobals, whose initializers every reset evaluates.
    pub(crate) registered_globals: Vec<RegisteredGlobal>,
    /// Registry of generic functions and methods loaded via `defgeneric`/`defmethod`.
    pub(crate) generics: GenericRegistry,
    /// Module registry: module definitions, focus stack, visibility.
    pub(crate) module_registry: ModuleRegistry,
    /// Rule-to-module association for focus-aware execution.
    pub(crate) rule_modules: RuleIndex<ModuleId>,
    /// Derived from `rule_info` and `rule_modules`; omitted from snapshots.
    pub(crate) rule_names: RuleNameIndex,
    /// No slot of `rule_info` below this one is free, apart from the unused slot
    /// zero; derived, so installing N rules does not search N slots each time.
    pub(crate) first_free_rule_slot: usize,
    /// Active source rule names in declaration order, independent of reused executable slots.
    pub(crate) rule_declarations: Vec<(ModuleId, String)>,
    /// Template-to-module association for visibility checking.
    pub(crate) template_modules: slotmap::SecondaryMap<ferric_rules_core::TemplateId, ModuleId>,
    /// Function-to-module association for consistency-check bookkeeping.
    pub(crate) function_modules: ModuleNameMap<ModuleId>,
    /// Global-to-module association for consistency-check bookkeeping.
    pub(crate) global_modules: ModuleNameMap<ModuleId>,
    /// Generic-to-module association for consistency-check bookkeeping.
    pub(crate) generic_modules: ModuleNameMap<ModuleId>,
    /// The `FactId` of the synthetic `(initial-fact)` in working memory, if present.
    ///
    /// It supports explicit `(initial-fact)` patterns. Empty/negative prefixes
    /// use the independent non-fact root. Public host queries hide this protected
    /// implementation fact, and retraction rejects its ID; only `(retract *)`
    /// removes it.
    pub(crate) initial_fact_id: Option<FactId>,
    pub(crate) fact_epoch: u64,
    /// A fact's index is its timestamp: working memory has no initial fact
    /// before the next reset (after a refused `clear`, a `(retract *)` or a
    /// reset that a defglobal initializer stopped), or defglobal initializers
    /// asserted facts before it.
    pub(crate) fact_index_starts_at_zero: bool,
    pub(crate) reset_in_progress: bool,
    pub(crate) source_load_depth: usize,
    /// What `build` defines while a top-level assertion runs in a load that has
    /// set constructs aside; transient. See `forward_references`.
    pub(crate) built: Option<Vec<crate::forward_references::Replaceable>>,
    pub(crate) active_fact_initializers: usize,
    /// Transient executing callables and their modules, retained across nested
    /// evaluator frames.
    pub(crate) active_callables: Vec<(ModuleId, ActiveCallable)>,
    /// Query schemas retained while restrictions, predicates, and bodies execute.
    pub(crate) active_query_targets: Vec<crate::query_targets::QueryTarget>,
    /// Retracted facts that running fact queries can still read; transient.
    pub(crate) retracted_facts: crate::query_cursor::RetractedFacts,
    /// At most one derived equality index, created only by selective queries.
    pub(crate) query_index: Option<Box<crate::evaluator::query_index::QueryIndex>>,
    /// Templates whose fact is being assembled or published; transient like
    /// `active_callables`. A slot expression or dynamic default cannot
    /// redefine such a template underneath its own assertion.
    pub(crate) active_templates: Vec<TemplateId>,
    /// Ordered relations whose fact is being assembled or published, held
    /// like `active_templates` so `build` cannot define an explicit template
    /// over the relation underneath its own assertion.
    pub(crate) active_ordered_relations: Vec<Relation>,
    /// Compiled source that runs outside any registered construct, held like
    /// `active_templates`: an `eval`/`assert-string` expression, or the
    /// fields of a top-level assertion. The templates and ordered relations
    /// it names stay in use until it returns.
    pub(crate) active_expressions: Vec<(ModuleId, Arc<RuntimeExpr>)>,
    /// Whether a root `clear` ran while the outermost active expression
    /// runs. It deleted the module the expression was parsed in, whose id a
    /// new module may now reuse. Scoped to the outermost active expression.
    pub(crate) root_cleared: bool,
    /// Nesting of `with_active_expressions` scopes. Unlike
    /// `active_expressions`, a source `clear` does not reset it.
    pub(crate) active_expression_scopes: usize,
    /// Contents of the facts that the running evaluation has removed;
    /// transient, and empty between evaluations.
    pub(crate) retired_facts: crate::retired_facts::RetiredFacts,
    /// Currently executing RHS definitions; transient across snapshot transfer.
    pub(crate) active_rules: Vec<(ModuleId, Arc<CompiledRuleInfo>)>,
    /// Transient host/session tracing state; never restored from snapshots.
    pub(crate) watch: crate::inspection::WatchState,
    /// Non-fatal action diagnostics captured during execution.
    pub(crate) action_diagnostics: Vec<ActionError>,
    /// How many of `action_diagnostics`, from the start, belong to the latest run
    /// or step. The next one drops those, but not what was added in between.
    pub(crate) reported_diagnostics: usize,
    /// CLIPS's `HaltExecution`. An error in a condition sets it, which ends the
    /// execution that has led to it: a reset, or the actions of a rule or callable
    /// and the run. An error in an action ends these itself, so it sets this only
    /// where the action goes on: a `retract` with further targets. Transient: it
    /// lasts until the outermost operation has ended, or until the next one if that
    /// has failed. See [`Self::begin_operation`].
    pub(crate) halted_by_condition: bool,
    /// CLIPS's `EvaluationError` while a `retract` goes on after a target that has
    /// failed. A loop or `switch` in a later target does not get its values then.
    /// A fact that comes or goes and a call to a deffunction or generic function
    /// end this, but not [`Self::halted_by_condition`].
    /// An `expand$` that has no multifield to expand ends both.
    pub(crate) failed_target: bool,
    /// Evaluator depth `(call_depth, expression_depth)` of the active engine
    /// effect. Evaluation roots that an effect opens (match conditions,
    /// deffacts and defglobal initializers) start here instead of at zero, so
    /// the evaluator limits still bound the native stack across them.
    pub(crate) eval_depth_floor: (usize, usize),
    /// The current module that the last run left before `finish_run` selected
    /// the top focus, for `continue_run`. None if that run left no focus.
    pub(crate) suspended_module: Option<ModuleId>,
    /// Whether a halt has been requested.
    pub(crate) halted: bool,
    /// Input buffer for `read`/`readline` calls from rules.
    pub(crate) input_buffer: VecDeque<String>,
    /// Transient host source that `read`/`readline` pull single lines from
    /// once `input_buffer` is empty; never serialized.
    pub(crate) input_source: Option<InputSource>,
    /// Transient host hook that receives pending output before the input
    /// source blocks; never serialized.
    pub(crate) before_input: Option<BeforeInput>,
}

/// A host-supplied line source for `read` and `readline`.
///
/// Each call returns the next line without its terminator, or `None` at end
/// of input. It is called only when a `read` or `readline` needs a line that
/// [`Engine::push_input`] has not already queued.
pub type InputSource = Box<dyn FnMut() -> Option<String> + Send + Sync>;

/// A host hook that delivers pending output before an [`InputSource`] read.
///
/// It receives the drained chronological output events (as
/// [`Engine::drain_output_events`] returns them) followed by the action
/// diagnostics recorded so far, so a prompt printed before `read` or
/// `readline` reaches the host before the source blocks.
pub type BeforeInput = Box<dyn FnMut(Vec<(String, String)>, Vec<ActionError>) + Send + Sync>;

impl Engine {
    /// Remove executable metadata and reclaim only rule-exclusive graph state.
    pub(crate) fn remove_compiled_rules(&mut self, rules: &[RuleId]) {
        if rules.is_empty() {
            return;
        }
        // The rules without a variant left.
        let mut retired = HashSet::default();
        for rule in rules {
            let slot = rule.0 as usize;
            let info = self.rule_info.get_mut(slot).and_then(Option::take);
            let module = self.rule_modules.get_mut(slot).and_then(Option::take);
            self.first_free_rule_slot = self.first_free_rule_slot.min(slot);
            let (Some(info), Some(module)) = (info, module) else {
                continue;
            };
            let name = info.local_name();
            let Some(names) = self.rule_names.get_mut(&module) else {
                continue;
            };
            if let Some(variants) = names.get_mut(name) {
                variants.retain(|variant| variant != rule);
                if variants.is_empty() {
                    names.remove(name);
                    retired.insert((module, name.to_owned()));
                }
            }
            if names.is_empty() {
                self.rule_names.remove(&module);
            }
        }
        self.rule_declarations
            .retain(|entry| !retired.contains(entry));
        self.compiler.remove_rules(&mut self.rete, rules);
    }

    /// Every compiled variant of one rule, in slot order.
    pub(crate) fn rule_variants(&self, module: ModuleId, name: &str) -> &[RuleId] {
        get_module_entry(&self.rule_names, module, name).map_or(&[], |variants| variants.as_slice())
    }

    /// Register the metadata of a rule about to enter the network, in the slot
    /// of a removed rule if there is one. Repeated reload and undefine cycles
    /// then keep metadata bounded by the maximum number of simultaneous rules.
    pub(crate) fn register_compiled_rule(
        &mut self,
        module: ModuleId,
        info: Arc<CompiledRuleInfo>,
    ) -> RuleId {
        let first = self.first_free_rule_slot;
        let free = self
            .rule_info
            .iter()
            .enumerate()
            .skip(first)
            .find_map(|(slot, info)| info.is_none().then_some(slot));
        let rule = free.map_or_else(
            || self.compiler.allocate_rule_id(),
            |slot| RuleId(u32::try_from(slot).expect("rule slots are allocated as 32-bit IDs")),
        );
        self.first_free_rule_slot = rule.0 as usize + 1;
        let variants = get_or_insert_module_entry_with(
            &mut self.rule_names,
            module,
            info.local_name(),
            SmallVec::new,
        );
        let position = variants.partition_point(|variant| variant.0 < rule.0);
        variants.insert(position, rule);
        rule_index_insert(&mut self.rule_info, rule, info);
        rule_index_insert(&mut self.rule_modules, rule, module);
        rule
    }

    /// Derive the rule name index of a restored engine.
    #[cfg(any(feature = "serde", debug_assertions))]
    pub(crate) fn build_rule_name_index(
        rule_info: &RuleIndex<Arc<CompiledRuleInfo>>,
        rule_modules: &RuleIndex<ModuleId>,
    ) -> RuleNameIndex {
        let mut names = RuleNameIndex::default();
        for (slot, (info, module)) in rule_info.iter().zip(rule_modules).enumerate() {
            if let (Some(info), Some(module), Ok(slot)) = (info, module, u32::try_from(slot)) {
                get_or_insert_module_entry_with(
                    &mut names,
                    *module,
                    info.local_name(),
                    SmallVec::new,
                )
                .push(RuleId(slot));
            }
        }
        names
    }

    /// Requested callable-depth limit, retained for configuration and snapshots.
    #[must_use]
    pub fn max_call_depth(&self) -> usize {
        self.config.max_call_depth
    }

    /// Callable-depth ceiling applied by evaluation (at most 32).
    #[must_use]
    pub fn effective_max_call_depth(&self) -> usize {
        self.config.effective_max_call_depth()
    }

    /// Limit on partial matches that this engine was created with, if any.
    #[must_use]
    pub fn max_partial_matches(&self) -> Option<NonZeroUsize> {
        self.config.max_partial_matches
    }

    /// Limit on the split attempts of one operation that this engine was created
    /// with, if any.
    #[must_use]
    pub fn max_split_attempts(&self) -> Option<NonZeroUsize> {
        self.config.max_split_attempts
    }

    /// Fail if an operation exceeded the limit on partial matches or that on
    /// split attempts, and nothing has cleared the network since.
    pub(crate) fn check_match_limits(&self) -> Result<(), EngineError> {
        let limit = |limit: Option<NonZeroUsize>| limit.map_or(0, NonZeroUsize::get);
        match self.rete.exceeded_limit() {
            None => Ok(()),
            Some(MatchLimit::PartialMatches) => Err(EngineError::PartialMatchLimit {
                limit: limit(self.config.max_partial_matches),
            }),
            Some(MatchLimit::SplitAttempts) => Err(EngineError::SplitAttemptLimit {
                limit: limit(self.config.max_split_attempts),
            }),
        }
    }

    /// Start an operation of the host. Every host call that can match or fire does
    /// this first. The split attempts of the previous operation would count
    /// otherwise, and an error in a condition would still halt the engine if that
    /// operation failed before its end. For split attempts, a rule that fires is an
    /// operation too.
    pub(crate) fn begin_operation(&mut self) {
        self.rete.renew_split_attempts();
        self.halted_by_condition = false;
        self.failed_target = false;
    }

    /// Create a new engine with the given configuration.
    #[must_use]
    pub fn new(config: EngineConfig) -> Self {
        let rete = config.new_network();
        Self {
            fact_base: FactBase::new(),
            host: HostState::new(),
            symbol_table: SymbolTable::new(),
            config,
            rete,
            compiler: ReteCompiler::new(),
            registered_deffacts: Vec::new(),
            rule_info: Vec::new(),
            template_ids: HashMap::default(),
            template_defs: slotmap::SlotMap::with_key(),
            template_declaration_owners: declaration_owners(&[initial_fact_declaration()]),
            template_declarations: vec![initial_fact_declaration()],
            template_local_ids: crate::loader::TemplateLocalIndex::default(),
            router: OutputRouter::new(),
            functions: FunctionEnv::new(),
            globals: GlobalStore::new(),
            registered_globals: Vec::new(),
            generics: GenericRegistry::new(),
            module_registry: ModuleRegistry::new(),
            rule_modules: Vec::new(),
            rule_names: RuleNameIndex::default(),
            first_free_rule_slot: 1,
            rule_declarations: Vec::new(),
            template_modules: slotmap::SecondaryMap::new(),
            function_modules: HashMap::default(),
            global_modules: HashMap::default(),
            generic_modules: HashMap::default(),
            initial_fact_id: None,
            fact_epoch: 0,
            fact_index_starts_at_zero: false,
            reset_in_progress: false,
            source_load_depth: 0,
            built: None,
            active_fact_initializers: 0,
            active_callables: Vec::new(),
            active_query_targets: Vec::new(),
            retracted_facts: crate::query_cursor::RetractedFacts::default(),
            query_index: None,
            active_templates: Vec::new(),
            active_ordered_relations: Vec::new(),
            active_expressions: Vec::new(),
            retired_facts: crate::retired_facts::RetiredFacts::default(),
            active_rules: Vec::new(),
            watch: crate::inspection::WatchState::default(),
            action_diagnostics: Vec::new(),
            reported_diagnostics: 0,
            halted_by_condition: false,
            failed_target: false,
            eval_depth_floor: (0, 0),
            suspended_module: None,
            halted: false,
            input_buffer: VecDeque::new(),
            input_source: None,
            before_input: None,
            root_cleared: false,
            active_expression_scopes: 0,
        }
    }

    /// Create an engine, load CLIPS source, and reset — all in one call.
    ///
    /// Uses the default configuration ([`EngineConfig::default()`], which is UTF-8).
    /// Equivalent to:
    /// ```ignore
    /// let mut engine = Engine::new(EngineConfig::default());
    /// engine.load_str(source)?;
    /// engine.reset()?;
    /// ```
    ///
    /// For access to the [`LoadResult`](crate::loader::LoadResult) (warnings,
    /// parsed constructs), use the three-step manual flow instead.
    ///
    /// # Errors
    ///
    /// Returns [`InitError::Load`] if parsing/loading fails, or
    /// [`InitError::Reset`] if the post-load reset fails.
    pub fn with_rules(source: &str) -> Result<Self, InitError> {
        Self::with_rules_config(source, EngineConfig::default())
    }

    /// Create an engine with explicit configuration, load CLIPS source, and reset.
    ///
    /// # Errors
    ///
    /// Returns [`InitError::Load`] if parsing/loading fails, or
    /// [`InitError::Reset`] if the post-load reset fails.
    pub fn with_rules_config(source: &str, config: EngineConfig) -> Result<Self, InitError> {
        let mut engine = Self::new(config);
        engine.load_str(source).map_err(InitError::Load)?;
        engine.reset().map_err(InitError::Reset)?;
        Ok(engine)
    }

    /// Return whether structurally equivalent facts may coexist.
    ///
    /// The CLIPS-compatible default is `false`.
    #[must_use]
    pub fn fact_duplication(&self) -> bool {
        self.config.fact_duplication()
    }

    /// Change whether structurally equivalent facts may coexist.
    ///
    /// Returns the previous setting, matching CLIPS
    /// `set-fact-duplication` semantics. Existing duplicates are not removed
    /// when duplication is disabled.
    pub fn set_fact_duplication(&mut self, enabled: bool) -> bool {
        self.config.set_fact_duplication(enabled)
    }

    /// Keep a fact's template or ordered relation in use while the fact is
    /// assembled and published. Its slot expressions, fields and dynamic
    /// defaults may run `build`; like CLIPS 6.30, a redefinition of that
    /// template, or an explicit template over that relation, is then rejected
    /// (CSTRCPSR4) instead of publishing the fact under a different layout.
    pub(crate) fn with_active_fact<T>(
        &mut self,
        identity: FactIdentity,
        assemble: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.with_active_facts([identity], assemble)
    }

    /// Hold every identity in use, as [`Engine::with_active_fact`] does for
    /// one, while `assemble` runs. A command that prepares several facts holds
    /// all of them from before the first is evaluated until the last is
    /// published, so an earlier fact's fields cannot redefine a later one.
    pub(crate) fn with_active_facts<T>(
        &mut self,
        identities: impl IntoIterator<Item = FactIdentity>,
        assemble: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let templates = self.active_templates.len();
        let relations = self.active_ordered_relations.len();
        for identity in identities {
            match identity {
                FactIdentity::Template(id) => self.active_templates.push(id),
                FactIdentity::Ordered(relation) => self.active_ordered_relations.push(relation),
            }
        }
        let result = assemble(self);
        self.active_templates.truncate(templates);
        self.active_ordered_relations.truncate(relations);
        result
    }

    /// Keep the templates and ordered relations that compiled source outside
    /// any registered construct names in use while it runs (see
    /// `active_expressions`). Nested holds unwind to their own depth.
    pub(crate) fn with_active_expressions<T>(
        &mut self,
        module: ModuleId,
        expressions: impl IntoIterator<Item = Arc<RuntimeExpr>>,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let depth = self.active_expressions.len();
        if self.active_expression_scopes == 0 {
            self.root_cleared = false;
        }
        self.active_expression_scopes += 1;
        self.active_expressions.extend(
            expressions
                .into_iter()
                .map(|expression| (module, expression)),
        );
        let result = run(self);
        self.active_expressions.truncate(depth);
        self.active_expression_scopes -= 1;
        if self.active_expression_scopes == 0 {
            self.root_cleared = false;
        }
        result
    }

    pub(crate) fn assert_fact_internal(
        &mut self,
        fact: Fact,
    ) -> Result<FactAssertionResult<FactId>, EngineError> {
        self.check_match_limits()?;
        debug_assert!(
            !matches!(&fact, Fact::Ordered(fact) if !self.has_relation(fact.relation)),
            "asserted fact of a relation that no module has: {fact:?}"
        );
        Ok(
            match self
                .fact_base
                .try_assert_fact(fact, self.fact_duplication())?
            {
                FactInsertionResult::Inserted(fact_id) => {
                    self.failed_target = false;
                    self.trace_fact(fact_id, true);
                    self.drive().assert_fact(fact_id);
                    self.check_match_limits()?;
                    FactAssertionResult::Asserted(fact_id)
                }
                FactInsertionResult::Duplicate(fact_id) => FactAssertionResult::Duplicate(fact_id),
            },
        )
    }

    /// Install the protected initial fact as a distinct system assertion.
    /// A host fact of the same relation remains a user fact with its original identity.
    pub(crate) fn ensure_initial_fact(&mut self) -> Result<(), EngineError> {
        if self.initial_fact_id.is_some() || self.fact_index_starts_at_zero {
            return Ok(());
        }
        self.assert_initial_fact()
    }

    fn assert_initial_fact(&mut self) -> Result<(), EngineError> {
        let relation = Relation {
            name: self
                .symbol_table
                .intern_symbol("initial-fact", self.config.string_encoding)?,
            module: ModuleId::MAIN,
        };
        let fact = Fact::Ordered(ferric_rules_core::OrderedFact {
            relation,
            fields: smallvec::SmallVec::new(),
        });
        let fact_id = self.fact_base.try_assert_distinct_fact(fact)?;
        // Predicates may introspect indices during propagation. Publish the
        // protected identity before any match-time expression can run.
        self.initial_fact_id = Some(fact_id);
        if self
            .fact_base
            .get(fact_id)
            .is_some_and(|entry| entry.timestamp.get() == 0)
        {
            self.fact_index_starts_at_zero = false;
        }
        self.trace_fact(fact_id, true);
        self.drive().assert_fact(fact_id);
        self.check_match_limits()
    }

    fn host_fields(
        &self,
        fields: impl IntoHostFields,
    ) -> Result<smallvec::SmallVec<[Value; 8]>, EngineError> {
        let fields = fields.into_host_fields().0;
        let mut remaining = HOST_VALUE_MAX_ITEMS;
        for value in &fields {
            value.validate(
                Some(self.host.owner),
                self.config.string_encoding,
                &mut remaining,
            )?;
        }
        Ok(fields.into_iter().map(|value| value.value).collect())
    }

    /// The relation that a host names in an assertion. Its module gets a new one if it sees
    /// none.
    ///
    /// A name without a module means what the current module sees, as in source text. A host
    /// call can change that module unnoticed, so unlike there, a name of which it sees no
    /// relation while another module has one is refused.
    fn host_relation(&mut self, raw: &str) -> Result<Relation, EngineError> {
        if raw.is_empty() {
            return Err(EngineError::InvalidHostValue(
                "malformed relation name: it is empty".to_owned(),
            ));
        }
        let qualified = raw.contains("::").then(|| parse_qualified_name(raw));
        let qualified = qualified
            .transpose()
            .map_err(EngineError::InvalidHostValue)?;
        let (name, module) = match &qualified {
            Some(QualifiedName::Qualified { module, name }) => {
                (&**name, self.named_module(module)?)
            }
            _ => (raw, self.module_registry.current_module()),
        };
        let owner = self.relation_owner(name, module);
        if let Some(owner) = owner {
            if self.defines_template(name, owner) {
                let template = format!("{}::{name}", self.module_label(owner));
                return Err(template_of_host_relation(raw, &template));
            }
            if qualified.is_some() && owner != module {
                let (module, owner) = (self.module_label(module), self.module_label(owner));
                return Err(EngineError::InvalidHostValue(format!(
                    "module `{module}` imports relation `{name}` from module `{owner}`; use `{owner}::{name}`"
                )));
            }
        } else if qualified.is_none() {
            self.check_unseen_relation(name, module)?;
        }
        let symbol = self
            .symbol_table
            .intern_symbol(name, self.config.string_encoding)?;
        let owner = if let Some(owner) = owner {
            owner
        } else {
            // An assertion that is refused leaves no declaration.
            self.check_match_limits()?;
            self.fact_base.ensure_assertion_capacity()?;
            self.declare_implicit_template(name, module)
                .map_err(EngineError::InvalidHostValue)?
        };
        Ok(Relation {
            name: symbol,
            module: owner,
        })
    }

    /// Refuse `name`, of which `module` sees no relation, if other modules have one.
    fn check_unseen_relation(&self, name: &str, module: ModuleId) -> Result<(), EngineError> {
        let Some(owners) = self.template_declaration_owners.get(name) else {
            return Ok(());
        };
        let owners: Vec<_> = owners
            .iter()
            .filter(|owner| !self.defines_template(name, **owner))
            .map(|owner| self.module_label(*owner))
            .collect();
        let (belongs, instead) = match &owners[..] {
            [] => return Ok(()),
            [owner] => (format!("module `{owner}`"), format!("`{owner}::{name}`")),
            [first @ .., last] => (
                format!("modules `{}` and `{last}`", first.join("`, `")),
                format!("a qualified name such as `{}::{name}`", first[0]),
            ),
        };
        let current = self.module_label(module);
        let new = if self.definition_conflicts("deftemplate", module, name) {
            String::new()
        } else {
            format!(", or `{current}::{name}` for a new relation")
        };
        Err(EngineError::InvalidHostValue(format!(
            "relation `{name}` belongs to {belongs} and is not visible from module `{current}`; use {instead}{new}"
        )))
    }

    fn module_label(&self, module: ModuleId) -> &str {
        self.module_registry.module_name(module).unwrap_or("?")
    }

    fn host_assertion_result(
        &mut self,
        result: FactAssertionResult<FactId>,
    ) -> FactAssertionResult {
        self.halted_by_condition = false;
        self.host.prune(&self.fact_base);
        match result {
            FactAssertionResult::Asserted(id) => {
                FactAssertionResult::Asserted(self.host.export(id))
            }
            FactAssertionResult::Duplicate(id) => {
                FactAssertionResult::Duplicate(self.host.export(id))
            }
        }
    }

    /// Assert an ordered fact into working memory.
    ///
    /// `relation` is the relation of that name which the current module has or imports, or a
    /// new one of the current module. `A::name` is the relation of module `A`, whichever
    /// module is current. [`Self::reset`] makes `MAIN` current. A load, a focus change, a run
    /// and an assertion or retraction that activates a rule with auto-focus can change that,
    /// so use qualified names in a program with several modules.
    ///
    /// Fields can be passed as a
    /// `Vec<Value>`, a single `Value`, a primitive (`i64`, `i32`, `f64`),
    /// a `SymbolHandle`, a `FerricString`, or a fixed-size array of host values.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// engine.assert_ordered("count", 42_i64)?;           // single integer
    /// engine.assert_ordered("tier", free_symbol)?;        // single SymbolHandle
    /// engine.assert_ordered("pair", vec![v1, v2])?;       // multiple values
    /// engine.assert_ordered("empty", ())?;            // no fields
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The relation name violates encoding constraints (e.g., non-ASCII in ASCII mode),
    ///   is empty or has a malformed qualifier
    /// - The module sees a deftemplate of that name
    /// - The current module sees no relation `relation`, but another module has one
    /// - `A` imports the relation from another module, whose name goes there instead
    /// - A new relation would conflict with the imports of a module
    /// - There is no module `A` ([`EngineError::ModuleNotFound`])
    pub fn assert_ordered<F: IntoHostFields>(
        &mut self,
        relation: &str,
        fields: F,
    ) -> Result<FactHandle, EngineError> {
        Ok(self.assert_ordered_with_result(relation, fields)?.fact_id())
    }

    /// Assert an ordered fact and report whether it was newly inserted.
    /// [`Self::assert_ordered`] tells which relation the name means.
    ///
    /// When fact duplication is disabled, structural equality compares the
    /// relation and every ordered field. A rejected duplicate returns
    /// [`FactAssertionResult::Duplicate`] with the oldest equivalent active
    /// fact ID and creates no new working-memory or RETE state.
    ///
    /// # Errors
    ///
    /// Returns an error if the fact cannot have the relation, as
    /// [`Self::assert_ordered`] does.
    pub fn assert_ordered_with_result<F: IntoHostFields>(
        &mut self,
        relation: &str,
        fields: F,
    ) -> Result<FactAssertionResult, EngineError> {
        ferric_span!(info_span, "engine_assert_ordered", relation);
        self.begin_operation();

        let fields_small = self.host_fields(fields)?;
        let relation = self.host_relation(relation)?;

        let result = self.assert_fact_internal(Fact::Ordered(ferric_rules_core::OrderedFact {
            relation,
            fields: fields_small,
        }))?;
        Ok(self.host_assertion_result(result))
    }

    /// Reassert a captured owned fact after checking engine ownership and template shape.
    ///
    /// An ordered fact goes back to its own relation, whichever module is current. It is
    /// refused if the name is a deftemplate of that module by now.
    pub fn assert(&mut self, fact: HostFact) -> Result<FactHandle, EngineError> {
        Ok(self.assert_with_result(fact)?.fact_id())
    }

    /// Reassert a captured owned fact and report whether it was newly inserted.
    pub fn assert_with_result(
        &mut self,
        fact: HostFact,
    ) -> Result<FactAssertionResult, EngineError> {
        ferric_span!(info_span, "engine_assert");
        self.begin_operation();

        if fact.owner != self.host.owner {
            return Err(EngineError::ForeignHandle);
        }
        if let Fact::Template(template) = &fact.fact {
            let definition = self
                .template_defs
                .get(template.template_id)
                .ok_or(EngineError::ForeignHandle)?;
            if fact
                .template
                .as_ref()
                .map_or(true, |captured| !captured.same_shape(definition))
            {
                return Err(EngineError::ForeignHandle);
            }
            definition
                .validate_slots(&template.slots)
                .map_err(EngineError::InvalidHostValue)?;
        }
        let fields: &[Value] = match &fact.fact {
            Fact::Ordered(fact) => &fact.fields,
            Fact::Template(fact) => &fact.slots,
        };
        let mut remaining = HOST_VALUE_MAX_ITEMS;
        for value in fields {
            HostValue::validate_contents(value, true, self.config.string_encoding, &mut remaining)?;
        }
        if let Fact::Ordered(ordered) = &fact.fact {
            let Relation { name, module } = ordered.relation;
            let name = self
                .resolve_core_symbol(name)
                .ok_or(EngineError::ForeignHandle)?;
            if !self.declares_relation(name, module) {
                let name = format!("{}::{name}", self.module_label(module));
                return Err(template_of_host_relation(&name, &name));
            }
        }
        let result = self.assert_fact_internal(fact.fact)?;
        Ok(self.host_assertion_result(result))
    }

    /// The template that `name` means to a host. The name of a declaration, as
    /// [`Self::templates`] lists it, always means that template.
    fn host_template_id(&self, name: &str) -> Option<TemplateId> {
        if let Some(id) = self.template_ids.get(name) {
            return Some(*id);
        }
        match Self::template_ref_parts(name) {
            (Some(module), local) => {
                self.template_defined_in(self.module_registry.get_by_name(module)?, local)
            }
            (None, _) => self
                .resolve_template_id(name, self.module_registry.current_module())
                .ok(),
        }
    }

    /// Assert a template fact by template name and named slot values.
    ///
    /// The name of the template can be
    /// - `MODULE::name`, for the template of that module, whether or not its
    ///   declaration has the qualifier and the current module sees it;
    /// - the name of its declaration, as [`Self::templates`] lists it;
    /// - any other plain name, for the template that the current module sees.
    ///
    /// Looks up the template definition, resolves each slot name to its
    /// positional index, fills in defaults for any unspecified slots, and
    /// asserts the resulting fact into working memory.
    ///
    /// `slot_names` and `slot_values` must have the same length. Each
    /// `slot_names[i]` is matched to the corresponding `slot_values[i]`.
    /// Prefer [`Self::assert_template_slots`] when constructing new callers.
    /// Single-field slots require scalar values. A scalar supplied for a
    /// multislot becomes a one-element multifield; multifields retain all items.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The name means no template
    /// - A slot name does not exist in the template
    pub fn assert_template(
        &mut self,
        template_name: &str,
        slot_names: &[&str],
        slot_values: impl IntoHostFields,
    ) -> Result<FactHandle, EngineError> {
        Ok(self
            .assert_template_with_result(template_name, slot_names, slot_values)?
            .fact_id())
    }

    /// Assert a template fact and report whether it was newly inserted.
    ///
    /// When fact duplication is disabled, structural equality compares the
    /// template identity and every positional slot value after defaults and
    /// named overrides have been applied.
    ///
    /// Omitted slots with a `default-dynamic` attribute are evaluated, in
    /// slot declaration order, after every supplied value has been validated.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown template or slot, a duplicate slot, or
    /// a mismatched name/value count. A supplied value that violates its
    /// slot's type or constraints, an omitted `?NONE` slot, and an evaluated
    /// `default-dynamic` slot whose expression fails or whose result violates
    /// the slot's constraints all return [`EngineError::InvalidSlotValue`]
    /// naming that slot.
    pub fn assert_template_with_result(
        &mut self,
        template_name: &str,
        slot_names: &[&str],
        slot_values: impl IntoHostFields,
    ) -> Result<FactAssertionResult, EngineError> {
        self.begin_operation();
        let slot_values = self.host_fields(slot_values)?;
        if slot_names.len() != slot_values.len() {
            return Err(EngineError::SlotCountMismatch {
                names: slot_names.len(),
                values: slot_values.len(),
            });
        }

        let tid = self
            .host_template_id(template_name)
            .ok_or_else(|| EngineError::TemplateNotFound(template_name.to_string()))?;

        let def = self
            .template_defs
            .get(tid)
            .ok_or_else(|| EngineError::TemplateNotFound(template_name.to_string()))?;

        // Start with default values for all slots.
        let mut slots = def.defaults.clone();

        // Validate every override before mutating working memory.
        let mut seen = vec![false; slots.len()];
        for (name, value) in slot_names.iter().zip(slot_values) {
            let idx = def
                .slot_index(name)
                .ok_or_else(|| EngineError::SlotNotFound {
                    template: template_name.to_string(),
                    slot: (*name).to_string(),
                })?;
            if std::mem::replace(&mut seen[idx], true) {
                return Err(EngineError::DuplicateSlot {
                    template: template_name.to_owned(),
                    slot: (*name).to_owned(),
                });
            }
            let invalid = |reason: &str| EngineError::InvalidSlotValue {
                template: template_name.to_owned(),
                slot: (*name).to_owned(),
                reason: reason.to_owned(),
            };
            if matches!(value, Value::Void) {
                return Err(invalid("a void value cannot be stored in a fact"));
            }
            let value = match (def.slot_types[idx], value) {
                (ferric_rules_parser::SlotType::Single, Value::Multifield(_)) => {
                    return Err(invalid("a single-field slot requires one scalar value"));
                }
                (ferric_rules_parser::SlotType::Multi, value @ Value::Multifield(_)) => value,
                (ferric_rules_parser::SlotType::Multi, scalar) => {
                    Value::Multifield(Box::new(std::iter::once(scalar).collect()))
                }
                (_, scalar) => scalar,
            };
            def.validate_slot(idx, &value)
                .map_err(|reason| invalid(&reason))?;
            slots[idx] = value;
        }
        // Omitted static defaults (including `?NONE`) are checked before any
        // dynamic default runs, so a rejected assertion has no side effects.
        let mut dynamic = false;
        for (index, value) in slots.iter().enumerate() {
            if seen[index] {
                continue;
            }
            if def.dynamic_defaults[index].is_some() {
                dynamic = true;
                continue;
            }
            def.validate_slot(index, value)
                .map_err(|reason| EngineError::InvalidSlotValue {
                    template: template_name.to_owned(),
                    slot: def.slot_names[index].clone(),
                    reason,
                })?;
        }
        let def = std::sync::Arc::clone(def);
        // Dynamic defaults may run `build`; hold the template until published.
        self.with_active_fact(FactIdentity::Template(tid), |engine| {
            engine.assert_template_slots_with_defaults(
                template_name,
                tid,
                &def,
                slots,
                &seen,
                dynamic,
            )
        })
    }

    fn assert_template_slots_with_defaults(
        &mut self,
        template_name: &str,
        tid: TemplateId,
        def: &std::sync::Arc<crate::templates::RegisteredTemplate>,
        slots: Vec<Value>,
        seen: &[bool],
        dynamic: bool,
    ) -> Result<FactAssertionResult, EngineError> {
        let slots = if dynamic {
            let sources = slots
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    if seen[index] || def.dynamic_defaults[index].is_none() {
                        crate::template_defaults::SlotSource::Supplied(value)
                    } else {
                        crate::template_defaults::SlotSource::Default
                    }
                })
                .collect();
            self.evaluate_template_defaults(def, sources, self.module_registry.current_module())
                .map_err(|error| EngineError::InvalidSlotValue {
                    template: template_name.to_owned(),
                    slot: def.slot_names[error.index].clone(),
                    reason: match error.failure {
                        crate::template_defaults::SlotFailure::Invalid(reason) => reason,
                        crate::template_defaults::SlotFailure::Eval(error) => error.to_string(),
                    },
                })?
        } else {
            slots
        }
        .into_boxed_slice();

        let fact = Fact::Template(TemplateFact {
            template_id: tid,
            slots,
        });

        let result = self.assert_fact_internal(fact)?;
        Ok(self.host_assertion_result(result))
    }

    /// Assert named template slot/value pairs, applying defaults to omitted slots.
    ///
    /// This form keeps each name with its value; unlike parallel collections it
    /// cannot contain mismatched counts. Duplicate/unknown slots and invalid
    /// single-field values are rejected before working memory changes.
    ///
    /// # Errors
    /// Returns the same slot, template and encoding errors as [`Self::assert_template`].
    pub fn assert_template_slots<'a, V: Into<HostValue>>(
        &mut self,
        template_name: &str,
        slots: impl IntoIterator<Item = (&'a str, V)>,
    ) -> Result<FactHandle, EngineError> {
        let (names, values): (Vec<_>, Vec<_>) = slots.into_iter().unzip();
        self.assert_template(template_name, &names, values)
    }

    /// Get the value of a template fact's slot by name.
    ///
    /// Returns the slot value for the given fact and slot name. The fact must
    /// be a template fact; ordered facts produce an error.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The fact ID does not exist
    /// - The ID identifies the protected internal `(initial-fact)`
    /// - The fact is not a template fact
    /// - The slot name does not exist in the template
    pub fn get_fact_slot_by_name(
        &self,
        fact_id: FactHandle,
        slot_name: &str,
    ) -> Result<&Value, EngineError> {
        let handle = fact_id;
        let fact_id = self
            .host
            .resolve(handle)
            .ok_or(EngineError::FactNotFound(handle))?;
        if Some(fact_id) == self.initial_fact_id {
            return Err(EngineError::FactNotFound(handle));
        }

        let fact = self
            .fact_base
            .get(fact_id)
            .ok_or(EngineError::FactNotFound(handle))?;

        match &fact.fact {
            Fact::Template(t) => {
                let def = self
                    .template_defs
                    .get(t.template_id)
                    .ok_or(EngineError::FactNotFound(handle))?;

                let idx = def
                    .slot_index(slot_name)
                    .ok_or_else(|| EngineError::SlotNotFound {
                        template: def.name.clone(),
                        slot: slot_name.to_string(),
                    })?;

                t.slots.get(idx).ok_or(EngineError::FactNotFound(handle))
            }
            Fact::Ordered(_) => Err(EngineError::NotATemplateFact(handle)),
        }
    }

    /// Retract a fact from working memory.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The fact ID does not exist
    /// - Matching what the fact releases exceeds the limit on partial matches or
    ///   that on split attempts. The fact is gone nevertheless.
    pub fn retract(&mut self, fact_id: FactHandle) -> Result<(), EngineError> {
        let handle = fact_id;
        let fact_id = self
            .host
            .resolve(handle)
            .ok_or(EngineError::FactNotFound(handle))?;
        ferric_span!(info_span, "engine_retract", fact_id = ?fact_id);

        if Some(fact_id) == self.initial_fact_id {
            return Err(EngineError::ProtectedInitialFact);
        }
        self.check_match_limits()?;
        self.begin_operation();
        self.trace_fact(fact_id, false);
        let retracted = self.retract_fact_internal(fact_id);
        self.halted_by_condition = false;
        if retracted {
            self.check_match_limits()
        } else {
            Err(EngineError::FactNotFound(handle))
        }
    }

    /// Get a user-visible fact by ID.
    ///
    /// Returns `None` for the protected internal `(initial-fact)`, consistently
    /// with `facts()` and `find_facts()`.
    ///
    /// The `Result` return type is retained for API compatibility.
    pub fn get_fact(&self, fact_id: FactHandle) -> Result<Option<&Fact>, EngineError> {
        let handle = fact_id;
        let Some(fact_id) = self.host.resolve(handle) else {
            return Ok(None);
        };
        if Some(fact_id) == self.initial_fact_id {
            return Ok(None);
        }
        Ok(self.fact_base.get(fact_id).map(|entry| &entry.fact))
    }

    /// Count user-visible facts without allocating or exporting host handles.
    #[must_use]
    pub fn fact_count(&self) -> usize {
        self.fact_base.len() - usize::from(self.initial_fact_id.is_some())
    }

    /// Iterate over all user-visible facts in working memory.
    ///
    /// Returns an iterator of `(FactHandle, &Fact)` pairs. The synthetic
    /// protected `(initial-fact)` used by explicit initial-fact patterns is excluded
    /// from the results.
    ///
    /// The `Result` return type is retained for API compatibility.
    pub fn facts(&self) -> Result<impl Iterator<Item = (FactHandle, &Fact)>, EngineError> {
        let exclude_id = self.initial_fact_id;
        Ok(self
            .fact_base
            .iter()
            .filter(move |(id, _)| Some(*id) != exclude_id)
            .map(|(id, entry)| (self.host.export(id), &entry.fact)))
    }

    /// Find ordered facts by relation name.
    ///
    /// Returns a vector of `(FactHandle, &Fact)` pairs for the facts of the relations
    /// `relation` of all modules, or with `A::name` for those of the relation of module `A`.
    /// The order is unspecified. The vector is empty if there is no such module, relation or
    /// fact. [`Self::relation_module_name`] tells which module the relation of a fact
    /// belongs to.
    ///
    /// The `Result` return type is retained for API compatibility.
    pub fn find_facts(&self, relation: &str) -> Result<Vec<(FactHandle, &Fact)>, EngineError> {
        // The name of a relation has no `::`, so a malformed name finds nothing.
        let qualified = relation.split_once("::");
        let (owners, name): (SmallVec<[ModuleId; 1]>, _) = if let Some((module, name)) = qualified {
            let module = self.module_registry.get_by_name(module);
            (module.into_iter().collect(), name)
        } else {
            let owners = self.template_declaration_owners.get(relation);
            (owners.cloned().unwrap_or_default(), relation)
        };
        // Do not intern the name (read-only query).
        let Some(name) = self
            .symbol_table
            .find_symbol(name, self.config.string_encoding)
        else {
            return Ok(Vec::new());
        };

        Ok(owners
            .into_iter()
            .flat_map(|module| self.fact_base.facts_by_relation(Relation { name, module }))
            .filter_map(|fid| {
                if Some(fid) == self.initial_fact_id {
                    return None;
                }
                let entry = self.fact_base.get(fid)?;
                Some((self.host.export(fid), &entry.fact))
            })
            .collect())
    }

    /// Intern a symbol.
    ///
    /// Symbols are interned strings that are cheap to copy and compare.
    /// The same symbol name always returns the same `Symbol` value within
    /// this engine.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The string violates encoding constraints
    pub fn intern_symbol(&mut self, s: &str) -> Result<SymbolHandle, EngineError> {
        Ok(SymbolHandle {
            owner: self.host.owner,
            symbol: self
                .symbol_table
                .intern_symbol(s, self.config.string_encoding)?,
        })
    }

    /// Create a `FerricString` from a string slice.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The string violates encoding constraints
    pub fn create_string(&self, s: &str) -> Result<FerricString, EngineError> {
        Ok(FerricString::new(s, self.config.string_encoding)?)
    }

    /// Intern a symbol as a host value retaining this engine's ownership.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The string violates encoding constraints
    pub fn symbol_value(&mut self, s: &str) -> Result<HostValue, EngineError> {
        Ok(self.intern_symbol(s)?.into())
    }

    /// Intern an instance name (spelled without brackets) as a host value
    /// retaining this engine's ownership. Read one back with
    /// [`Engine::resolve_core_symbol`] on [`InstanceName::as_symbol`].
    ///
    /// [`InstanceName::as_symbol`]: ferric_rules_core::InstanceName::as_symbol
    ///
    /// # Errors
    ///
    /// Returns an error if the name violates encoding constraints.
    pub fn instance_name_value(&mut self, name: &str) -> Result<HostValue, EngineError> {
        let symbol = self.intern_symbol(name)?;
        Ok(HostValue {
            owner: Some(symbol.owner),
            value: Value::InstanceName(ferric_rules_core::InstanceName::from_symbol(symbol.symbol)),
        })
    }

    /// Assert a single-field ordered fact whose value is a symbol.
    ///
    /// Combines symbol interning and fact assertion into one call. Equivalent to:
    /// ```ignore
    /// let sym = engine.intern_symbol(symbol_name)?;
    /// engine.assert_ordered(relation, sym)?;
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error if the fact cannot have the relation, as [`Self::assert_ordered`]
    /// does, or if `symbol_name` violates encoding constraints.
    pub fn assert_ordered_symbol(
        &mut self,
        relation: &str,
        symbol_name: &str,
    ) -> Result<FactHandle, EngineError> {
        let value = self.symbol_value(symbol_name)?;
        self.assert_ordered(relation, value)
    }

    /// Return the CLIPS `TRUE` symbol as an owned host value.
    ///
    /// The symbol is interned on first use and cached thereafter.
    pub fn clips_true(&mut self) -> Result<HostValue, EngineError> {
        self.symbol_value("TRUE")
    }

    /// Return the CLIPS `FALSE` symbol as an owned host value.
    ///
    /// The symbol is interned on first use and cached thereafter.
    pub fn clips_false(&mut self) -> Result<HostValue, EngineError> {
        self.symbol_value("FALSE")
    }

    /// Resolve a [`Symbol`] to its string representation.
    ///
    /// Returns `None` if the symbol is not in this engine's symbol table.
    /// Symbol table contents are immutable once interned.
    #[must_use]
    pub fn resolve_symbol(&self, sym: SymbolHandle) -> Option<&str> {
        (sym.owner == self.host.owner)
            .then(|| self.symbol_table.resolve_symbol_str(sym.symbol))
            .flatten()
    }

    /// Inspect a core symbol taken from this engine's borrowed RETE/fact state.
    /// Core keys have no provenance; use `resolve_symbol` with a `SymbolHandle`
    /// in ordinary host code. Do not pass a key extracted from another engine.
    #[must_use]
    pub fn resolve_core_symbol(&self, symbol: Symbol) -> Option<&str> {
        self.symbol_table.resolve_symbol_str(symbol)
    }

    /// Clone an engine-owned fact for checked reassertion or owned value access.
    ///
    /// # Errors
    /// Returns an error for an unknown, stale or foreign fact handle.
    pub fn get_fact_owned(&self, handle: FactHandle) -> Result<Option<HostFact>, EngineError> {
        let Some(fact) = self.get_fact(handle)? else {
            return Ok(None);
        };
        let template = if let Fact::Template(fact) = fact {
            let definition = self
                .template_defs
                .get(fact.template_id)
                .ok_or(EngineError::FactNotFound(handle))?;
            Some(definition.clone())
        } else {
            None
        };
        Ok(Some(HostFact {
            owner: self.host.owner,
            fact: fact.clone(),
            template,
        }))
    }

    /// Access the engine's Rete network for inspection.
    #[must_use]
    pub fn rete(&self) -> &ReteNetwork {
        &self.rete
    }

    /// List the names and salience values of all registered rules.
    ///
    /// Returns a vector of `(name, salience)` pairs for every rule
    /// that has been compiled into the Rete network.
    pub fn rules(&self) -> Vec<(&str, i32)> {
        let mut rules = Vec::with_capacity(self.rule_info.len().saturating_sub(1));
        for info in self.rule_info.iter().skip(1).flatten() {
            rules.push((info.name.as_str(), info.salience.get()));
        }
        rules
    }

    /// List the names of all registered templates, each as its declaration has it:
    /// with a module qualifier or without one.
    pub fn templates(&self) -> Vec<&str> {
        self.template_ids.keys().map(Box::as_ref).collect()
    }

    /// Return the slot names for a named template, or `None` if the template
    /// does not exist. The name means what it means to [`Self::assert_template`].
    pub fn template_slot_names(&self, name: &str) -> Option<Vec<&str>> {
        let def = self.template_defs.get(self.host_template_id(name)?)?;
        Some(def.slot_names.iter().map(String::as_str).collect())
    }

    /// Return the slot names for a template by its `TemplateId`, or `None`
    /// if the ID is not registered.
    pub fn template_slot_names_by_id(&self, tid: TemplateId) -> Option<Vec<&str>> {
        let def = self.template_defs.get(tid)?;
        Some(def.slot_names.iter().map(String::as_str).collect())
    }

    /// Return the template name for a `TemplateId`, or `None` if the ID
    /// is not registered.
    pub fn template_name_by_id(&self, tid: TemplateId) -> Option<&str> {
        self.template_defs.get(tid).map(|def| def.name.as_str())
    }

    /// Return the owning module name for a `TemplateId`, or `None` if the ID
    /// or its recorded module is not registered.
    pub fn template_module_name_by_id(&self, tid: TemplateId) -> Option<&str> {
        let module_id = self.template_modules.get(tid)?;
        self.module_registry.module_name(*module_id)
    }

    /// Return the name of the module that an ordered relation belongs to, or `None` if
    /// that module is not registered.
    pub fn relation_module_name(&self, relation: Relation) -> Option<&str> {
        self.module_registry.module_name(relation.module)
    }

    /// Return the names of all registered modules.
    pub fn modules(&self) -> Vec<&str> {
        self.module_registry.module_names()
    }

    /// Look up a rule name by its internal ID.
    ///
    /// Returns `None` if the ID does not correspond to a known rule.
    pub fn rule_name(&self, rule_id: RuleId) -> Option<&str> {
        rule_index_get(&self.rule_info, rule_id).map(|info| info.name.as_str())
    }

    /// Execute RHS actions for a rule activation.
    ///
    /// Returns `(logically_fired, action_error)`.
    /// - `logically_fired` is `true` if the already-matched activation executed.
    /// - `action_error` is `true` if evaluation produced an action diagnostic.
    fn execute_activation_actions(
        &mut self,
        rule_id: RuleId,
        token_id: ferric_rules_core::token::TokenId,
    ) -> (bool, bool) {
        ferric_span!(debug_span, "fire_rule", rule = rule_id.0);
        let Some(mut matched) = self.rete.rule_match(rule_id, token_id) else {
            ferric_event!(debug, rule = rule_id.0, token = ?token_id, "activation_missing_token");
            self.action_diagnostics.push(ActionError::EvalError(format!(
                "internal invariant violation: activation for rule {rule_id:?} references missing token {token_id:?}"
            )));
            return (false, true);
        };

        // Clone the handle so we can pass both this rule and the full map to
        // action helpers without deep-cloning `CompiledRuleInfo`.
        let Some(info) = rule_index_get(&self.rule_info, rule_id).cloned() else {
            ferric_event!(debug, rule = rule_id.0, "activation_missing_rule_info");
            self.action_diagnostics.push(ActionError::EvalError(format!(
                "internal invariant violation: activation for rule {rule_id:?} has no executable metadata"
            )));
            return (false, true);
        };

        let Some(current_module) = rule_index_get(&self.rule_modules, rule_id).copied() else {
            self.action_diagnostics.push(ActionError::EvalError(format!(
                "internal invariant violation: activation for rule {rule_id:?} has no module metadata"
            )));
            return (false, true);
        };

        let collected_facts = self.rete.token_store.collect_all_facts(token_id);
        actions::bind_fact_addresses(
            &mut matched,
            &info,
            &collected_facts,
            &self.symbol_table,
            self.config.string_encoding,
            &self.fact_base,
            self.initial_fact_id,
            self.fact_epoch,
            self.fact_index_starts_at_zero,
        );

        // As in CLIPS, the actions start in the rule's module, may select others,
        // and restore the current module when they end. A clear that deletes
        // modules refuses while a rule fires, so the caller's still exists.
        let caller_module = self.module_registry.current_module();
        self.module_registry.set_current_module(current_module);
        self.active_rules.push((current_module, Arc::clone(&info)));
        let enclosing_operation = self.rete.renew_split_attempts();
        let (returned, mut errors) = {
            let mut action_context = actions::ActionExecutionContext {
                engine: self,
                current_module,
            };
            actions::execute_actions(
                &matched,
                info.as_ref(),
                &mut action_context,
                &collected_facts,
            )
        };
        self.active_rules.pop();
        self.rete.resume_split_attempts(enclosing_operation);
        // The run must stop even if an action went on after such an error.
        if errors.is_empty() {
            let exceeded = crate::effects::check_match_limits(self, None);
            errors.extend(exceeded.err().map(ActionError::from));
        }

        ferric_event!(
            debug,
            rule = rule_id.0,
            returned,
            diagnostics = errors.len(),
            "activation_actions_complete"
        );
        self.module_registry.set_current_module(caller_module);
        if returned {
            self.module_registry.remove_focus(current_module);
        }
        // CLIPS looks for the next activation after each firing, and focuses on
        // MAIN if the actions left no focus.
        self.ensure_focus();
        let action_error = !errors.is_empty();
        self.action_diagnostics.extend(errors);
        (true, action_error)
    }

    /// Pop the next activation eligible under current focus semantics.
    ///
    /// Selection is module-aware: only activations whose rule belongs to the
    /// current focus module are eligible. If the current focus module has no
    /// eligible activations, the top focus is popped and selection continues,
    /// including the last focus. A new run defaults to MAIN when the stack is empty.
    fn pop_next_focus_activation(&mut self) -> Option<ferric_rules_core::Activation> {
        loop {
            let focus_module = self.module_registry.current_focus()?;
            let eligible = focus_eligibility(&self.rule_info, &self.rule_modules, focus_module);
            if let Some(activation) = self.rete.agenda.pop_matching_rule(eligible) {
                return Some(activation);
            }

            self.module_registry.pop_focus();
        }
    }

    /// End a run as CLIPS does: pop the focuses that have nothing left to fire
    /// and make the module of the remaining top focus current.
    pub(crate) fn finish_run(&mut self) {
        let main = self.module_registry.main_module_id();
        let mut popped_main = false;
        while let Some(focus_module) = self.module_registry.current_focus() {
            let eligible = focus_eligibility(&self.rule_info, &self.rule_modules, focus_module);
            if self.rete.agenda.has_matching_rule(eligible) {
                break;
            }
            self.module_registry.pop_focus();
            popped_main |= focus_module == main;
        }
        let current_module = self.module_registry.current_module();
        let focus = self.module_registry.current_focus();
        // If a rule had taken MAIN off the stack too, the run is over.
        self.suspended_module = (popped_main || focus.is_some()).then_some(current_module);
        if let Some(focus_module) = focus {
            self.module_registry.set_current_module(focus_module);
        }
    }

    /// Default the focus of a run to MAIN when the focus stack is empty.
    fn ensure_focus(&mut self) {
        if self.module_registry.current_focus().is_none() {
            self.module_registry
                .push_focus(self.module_registry.main_module_id());
        }
    }

    /// Fire a single rule activation from the agenda.
    ///
    /// Returns `None` when no activation is eligible under current focus
    /// semantics. Otherwise pops the highest-priority eligible activation and
    /// fires its already-matched RHS actions.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::PartialMatchLimit`] or
    /// [`EngineError::SplitAttemptLimit`] if an earlier operation exceeded that
    /// limit.
    pub fn step(&mut self) -> Result<Option<FiredRule>, EngineError> {
        ferric_span!(info_span, "engine_step");
        self.check_match_limits()?;
        self.begin_operation();
        self.drop_reported_diagnostics();
        self.ensure_focus();

        let Some(activation) = self.pop_next_focus_activation() else {
            ferric_event!(debug, "engine_step_no_activation");
            self.reported_diagnostics = self.action_diagnostics.len();
            return Ok(None);
        };

        let fired = FiredRule {
            rule_id: activation.rule,
            token_id: activation.token,
        };

        self.watch.firing_ordinal = 0;
        self.trace_rule_firing(&activation);

        // Execute actions. Diagnostics remain available through
        // action_diagnostics(), while step() returns Some(fired) to indicate
        // that the activation was processed even when action evaluation fails.
        let (logically_fired, action_error) =
            self.execute_activation_actions(activation.rule, activation.token);
        #[cfg(not(feature = "tracing"))]
        let _ = (logically_fired, action_error);
        ferric_event!(
            debug,
            rule = activation.rule.0,
            token = ?activation.token,
            logically_fired,
            action_error,
            "engine_step_activation_processed"
        );
        self.end_host_run();
        Ok(Some(fired))
    }

    /// Run the engine, firing rules until the agenda is empty, the limit is
    /// reached, halt is requested, or an activation reports an action error.
    ///
    /// Clears any previous halt request, and the diagnostics of the previous run
    /// or step, before starting.
    ///
    /// Rule selection is focus-aware: only activations belonging to the module
    /// at the top of the focus stack are eligible to fire. When no eligible
    /// activations remain for the current focus module, the focus stack is
    /// popped and the next module is tried, leaving an empty focus stack on
    /// quiescence. A new run defaults to MAIN if the stack starts empty. A run
    /// that stops earlier leaves the next module to fire focused and current.
    ///
    /// # Errors
    ///
    /// Returns [`EngineError::PartialMatchLimit`] or
    /// [`EngineError::SplitAttemptLimit`] if an earlier operation exceeded that
    /// limit. A run that does so itself ends with [`HaltReason::ActionError`].
    pub fn run(&mut self, limit: RunLimit) -> Result<RunResult, EngineError> {
        self.check_match_limits()?;
        self.begin_operation();
        let result = self.run_inner(limit, true);
        self.end_host_run();
        Ok(result)
    }

    /// Continue a count-limited run without clearing its halt flag or action
    /// diagnostics.
    ///
    /// This is an internal integration hook for hosts that split one logical
    /// run into bounded chunks. Call it only after [`Self::run`] or another
    /// continuation returned [`HaltReason::LimitReached`].
    ///
    /// # Errors
    ///
    /// Returns the same error as [`Self::run`].
    #[doc(hidden)]
    pub fn continue_run(&mut self, limit: RunLimit) -> Result<RunResult, EngineError> {
        self.check_match_limits()?;
        self.begin_operation();
        // The previous chunk ended like a run. Undo what one longer run would
        // not have done: it keeps the current module, and facts that the host
        // asserted in between can still fire MAIN's rules.
        if let Some(module) = self.suspended_module.take() {
            self.ensure_focus();
            self.module_registry.set_current_module(module);
        }
        let result = self.run_inner(limit, false);
        self.end_host_run();
        Ok(result)
    }

    /// End a run or step of the host.
    fn end_host_run(&mut self) {
        self.finish_run();
        self.halted_by_condition = false;
        self.host.prune(&self.fact_base);
        self.reported_diagnostics = self.action_diagnostics.len();
    }

    /// Forget the diagnostics of the previous run or step. Those that a reset,
    /// an assertion or a load has added since then are the only sign of a
    /// condition that could not be evaluated, so the next run reports them too.
    fn drop_reported_diagnostics(&mut self) {
        let reported = self.reported_diagnostics.min(self.action_diagnostics.len());
        self.action_diagnostics.drain(..reported);
        self.reported_diagnostics = 0;
    }

    /// Start a logical run: forget an earlier halt and default the focus to MAIN.
    pub(crate) fn begin_run(&mut self) {
        self.watch.firing_ordinal = 0;
        self.halted = false;
        self.ensure_focus();
    }

    pub(crate) fn run_inner(&mut self, limit: RunLimit, clear_execution_state: bool) -> RunResult {
        ferric_span!(info_span, "engine_run", limit = ?limit);
        if clear_execution_state {
            self.drop_reported_diagnostics();
            self.begin_run();
        }

        let max_fires = match limit {
            RunLimit::Unlimited => usize::MAX,
            RunLimit::Count(n) => n,
        };

        let mut rules_fired = 0;

        while rules_fired < max_fires {
            if self.halted {
                ferric_event!(
                    info,
                    rules_fired,
                    halt_reason = "halt_requested",
                    "engine_run_complete"
                );
                return run_result(rules_fired, HaltReason::HaltRequested);
            }

            // Exhausted focuses are popped until a matching activation is
            // found or the complete focus stack has drained.
            let Some(activation) = self.pop_next_focus_activation() else {
                ferric_event!(
                    info,
                    rules_fired,
                    halt_reason = "agenda_empty",
                    "engine_run_complete"
                );
                return run_result(rules_fired, HaltReason::AgendaEmpty);
            };

            self.trace_rule_firing(&activation);
            let (logically_fired, action_error) =
                self.execute_activation_actions(activation.rule, activation.token);

            if logically_fired {
                rules_fired += 1;
            }
            ferric_event!(
                debug,
                rule = activation.rule.0,
                token = ?activation.token,
                logically_fired,
                action_error,
                rules_fired,
                "engine_run_activation_processed"
            );

            if action_error {
                ferric_event!(
                    info,
                    rules_fired,
                    halt_reason = "action_error",
                    "engine_run_complete"
                );
                return run_result(rules_fired, HaltReason::ActionError);
            }
        }

        ferric_event!(
            info,
            rules_fired,
            halt_reason = "limit_reached",
            "engine_run_complete"
        );
        run_result(rules_fired, HaltReason::LimitReached)
    }

    /// Request that the engine stop execution after the current rule completes.
    ///
    /// This sets a flag that is checked between rule firings during `run`.
    /// Has no effect if the engine is not currently running.
    pub fn halt(&mut self) {
        ferric_event!(info, "engine_halt");
        self.halted = true;
    }

    /// Reset the engine: clear all facts, tokens, and activations, evaluate
    /// every defglobal initializer again, then assert the protected initial
    /// fact and all registered deffacts.
    ///
    /// Initializers run module by module in creation order, then in definition
    /// order within each module. Output they print is captured after that of
    /// earlier runs has been cleared.
    ///
    /// Loading deffacts only registers seeds. Reset asserts them in module
    /// creation order, then definition order within each module. Replacing a
    /// named definition moves it to the end of that module's definition order.
    ///
    /// The compiled rule network is preserved — only runtime state is cleared.
    ///
    /// Evaluation errors stop reset before publishing the failing fact. The
    /// global whose initializer failed becomes `FALSE`, later ones keep their
    /// current values, and neither the initial fact nor any deffacts are
    /// asserted.
    ///
    /// A condition that cannot be evaluated also stops the reset, after the fact
    /// or the rules that led to it. That is no error of the reset, whose facts
    /// remain valid: it is reported by [`Self::action_diagnostics`].
    ///
    /// A reset that exceeds the limit on partial matches or that on split
    /// attempts stops there with [`EngineError::PartialMatchLimit`] or
    /// [`EngineError::SplitAttemptLimit`]. One that succeeds makes an engine
    /// usable again that had exceeded a limit.
    pub fn reset(&mut self) -> Result<(), EngineError> {
        self.begin_operation();
        let result = self.reset_with_output(false, true);
        self.halted_by_condition = false;
        result
    }

    /// A source `reset` keeps output and a pending halt: CLIPS 6.30 finishes
    /// the current RHS after `(halt)` and stops the run even when an RHS or a
    /// callable resets afterwards.
    pub(crate) fn reset_for_evaluation(&mut self) -> Result<(), EngineError> {
        self.flush_expression_output();
        if self.halted_by_condition && !self.reset_in_progress {
            if !self.active_rules.is_empty() || !self.active_callables.is_empty() {
                let main = self.module_registry.main_module_id();
                self.module_registry.set_current_module(main);
                return Ok(());
            }
            // Only a reset at the top level starts over after an error.
            self.halted_by_condition = false;
        }
        self.reset_with_output(true, false)
    }

    fn reset_with_output(
        &mut self,
        preserve_output: bool,
        clear_halt: bool,
    ) -> Result<(), EngineError> {
        // CLIPS ignores a reset invoked by a reset-time initializer. Do not
        // create a fresh evaluation root that could evade the recursion limit.
        if self.reset_in_progress {
            return Ok(());
        }
        self.reset_in_progress = true;
        let result =
            self.with_retired_facts(|engine| engine.reset_state(preserve_output, clear_halt));
        self.module_registry
            .set_current_module(self.module_registry.main_module_id());
        self.reset_in_progress = false;
        // Name the limit rather than the initializer that ran into it.
        self.check_match_limits().and(result)
    }

    fn reset_state(&mut self, preserve_output: bool, clear_halt: bool) -> Result<(), EngineError> {
        let previous_epoch = self.fact_epoch;
        self.fact_epoch = previous_epoch
            .checked_add(1)
            .ok_or(EngineError::FactEpochExhausted)?;
        self.host.clear_facts();
        ferric_span!(info_span, "engine_reset");

        self.flush_expression_output();
        if !preserve_output {
            self.router.clear();
            self.clear_action_diagnostics();
        }
        self.trace_fact_removals();

        // Clear all runtime state
        self.retracted_facts
            .keep_all(previous_epoch, &self.fact_base);
        // Only a capacity hint. Globals may still change the definitions
        // before the initial fact and deffacts are actually asserted.
        let expected = self
            .registered_deffacts
            .iter()
            .fold(1usize, |n, definition| {
                n.saturating_add(definition.facts.len())
            });
        let empty = self.fact_base.empty_for_reset(expected);
        let facts = std::mem::replace(&mut self.fact_base, empty);
        self.query_index = None;
        self.retired_facts.retire_all(previous_epoch, facts);
        self.initial_fact_id = None;
        self.fact_index_starts_at_zero = true;
        if clear_halt {
            self.halted = false;
        }
        // Note: input_buffer is intentionally NOT cleared on reset.
        // Input is live I/O state that should persist across resets.

        // The initializers may push focuses and assert facts, which rules that
        // start with a pattern match at once.
        self.module_registry.reset_focus();
        self.drive().clear_matches();
        self.initialize_globals()?;
        if self.halted_by_condition {
            return Ok(());
        }

        // Rules that can match without a fact do so now, after the globals and
        // before the deffacts. Their leading test CEs may read the globals.
        self.drive().prime_cleared();
        self.check_match_limits()?;
        if self.halted_by_condition {
            return Ok(());
        }

        // Establish the built-in initial fact before any application seed. In CLIPS it is the
        // first deffacts of MAIN.
        // Unconditional/leading-negative matches already use the non-fact root.
        self.module_registry.set_current_module(ModuleId::MAIN);
        self.assert_initial_fact()?;
        if self.halted_by_condition {
            return Ok(());
        }

        // CLIPS traverses modules in creation order, then each module's current
        // deffacts definitions in definition order. Stable sort preserves both.
        let mut definitions = self.registered_deffacts.clone();
        definitions.sort_by_key(|definition| definition.module.0);
        let mut module = Some(ModuleId::MAIN);
        for definition in definitions {
            // As in CLIPS, each module is current while its deffacts are
            // asserted, until an auto-focus push selects another one.
            if module != Some(definition.module) {
                module = Some(definition.module);
                self.module_registry.set_current_module(definition.module);
            }
            for initializer in definition.facts.iter() {
                self.with_active_fact(initializer.identity(), |engine| {
                    let fact = engine
                        .evaluate_prepared_fact(initializer, definition.module)
                        .map_err(|reason| EngineError::FactInitialization {
                            definition: definition.name.clone(),
                            reason,
                        })?;
                    engine.assert_fact_internal(fact)
                })?;
                if self.halted_by_condition {
                    return Ok(());
                }
            }
        }

        Ok(())
    }

    /// Evaluate every defglobal initializer for a reset.
    ///
    /// CLIPS traverses modules in creation order, then each module's globals in
    /// definition order, with that module current until an initializer selects
    /// another. Initializers share the local variables they bind.
    fn initialize_globals(&mut self) -> Result<(), EngineError> {
        let caller_module = self.module_registry.current_module();
        let mut positions: Vec<_> = (0..self.registered_globals.len()).collect();
        positions.sort_by_key(|&position| self.registered_globals[position].module.0);
        let mut locals = crate::evaluator::CallableLocals::default();
        let mut module = None;
        for position in positions {
            // An earlier initializer may have redefined this global.
            let global = self.registered_globals[position].clone();
            if module != Some(global.module) {
                module = Some(global.module);
                self.module_registry.set_current_module(global.module);
            }
            let value = self.evaluate_global_initializer(
                &global.initializer,
                global.initializer_module,
                &mut locals,
            );
            let (value, failure) = match value {
                Ok(value) => (value, None),
                Err(reason) => {
                    let encoding = self.config.string_encoding;
                    let value = crate::evaluator::clips_false(&mut self.symbol_table, encoding);
                    (value, Some(reason))
                }
            };
            self.globals.set(global.module, &global.name, value);
            if let Some(reason) = failure {
                return Err(EngineError::GlobalInitialization {
                    global: global.name,
                    reason: reason.to_string(),
                });
            }
            if self.halted_by_condition {
                break;
            }
        }
        self.module_registry.set_current_module(caller_module);
        Ok(())
    }

    /// Evaluate a defglobal initializer written in `module` and write what it
    /// prints.
    pub(crate) fn evaluate_global_initializer(
        &mut self,
        initializer: &RuntimeExpr,
        module: ModuleId,
        locals: &mut crate::evaluator::CallableLocals,
    ) -> Result<Value, crate::evaluator::EvalError> {
        let bindings = ferric_rules_core::binding::BindingSet::new();
        let var_map = ferric_rules_core::binding::VarMap::new();
        // An engine effect that loads or resets continues its caller's depth.
        let (call_depth, expression_depth) = self.eval_depth_floor;
        let result = crate::evaluator::eval(
            &mut crate::evaluator::EvalContext {
                engine: self,
                bindings: &bindings,
                var_map: &var_map,
                callable_locals: Some(locals),
                call_depth,
                expression_depth,
                current_module: module,
                global_module: None,
                method_chain: None,
                compact_fact_bindings: None,
                allow_engine_effects: true,
            },
            initializer,
        );
        self.flush_expression_output();
        result
    }

    /// Push a line of input for `read`/`readline` to consume.
    ///
    /// Lines are consumed in FIFO order. Each call to `(read)` or `(readline)`
    /// in a rule RHS pops one entry from this buffer.
    pub fn push_input(&mut self, line: &str) {
        self.input_buffer.push_back(line.to_string());
    }

    /// Install (or remove, with `None`) a lazy line source for `read` and
    /// `readline`.
    ///
    /// Lines queued with [`push_input`](Self::push_input) are consumed first;
    /// the source is asked for exactly one line each time the queue is empty.
    /// The source is transient host state: snapshots do not record it, and
    /// `clear` keeps it in place.
    pub fn set_input_source(&mut self, source: Option<InputSource>) {
        self.input_source = source;
    }

    /// Install (or remove, with `None`) a hook that receives pending output
    /// and action diagnostics each time the input source is about to be asked
    /// for a line.
    ///
    /// Without a hook, output stays queued until the host drains it. The hook
    /// is transient host state: snapshots do not record it, and `clear` keeps
    /// it in place.
    pub fn set_before_input(&mut self, hook: Option<BeforeInput>) {
        self.before_input = hook;
    }

    /// Take the next input line: the queued input first, then the source.
    pub(crate) fn next_input_line(&mut self) -> Option<String> {
        if let Some(line) = self.input_buffer.pop_front() {
            return Some(line);
        }
        self.input_source.as_ref()?;
        if self.before_input.is_some() {
            let events = self.drain_output_events();
            let diagnostics = std::mem::take(&mut self.action_diagnostics);
            self.reported_diagnostics = 0;
            if let Some(hook) = self.before_input.as_mut() {
                hook(events, diagnostics);
            }
        }
        let mut line = (self.input_source.as_mut()?)()?;
        if line.ends_with('\n') {
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
        }
        Some(line)
    }

    /// Clear the engine: remove all rules, facts, templates, functions, globals,
    /// and module definitions. Returns the engine to its initial empty state.
    ///
    /// Unlike `reset()`, which preserves compiled rules and templates,
    /// `clear()` removes everything.
    pub fn clear(&mut self) {
        self.clear_internal(false);
    }

    fn clear_internal(&mut self, preserve_io: bool) {
        if !preserve_io {
            self.trace_fact_removals();
        }
        // Clear discards every internal address carrier, including registered
        // globals. Host assertions reject retained addresses, so epoch reuse
        // here cannot revive one. Reset preserves carriers and must not wrap.
        self.fact_epoch = self.fact_epoch.wrapping_add(1);
        self.fact_index_starts_at_zero = false;
        self.reset_in_progress = false;
        self.host = HostState::new();
        ferric_span!(info_span, "engine_clear");
        self.fact_base = FactBase::new();
        // An expression that clears goes on with the split attempts it has left.
        let split_attempts = self.rete.renew_split_attempts();
        self.rete = self.config.new_network();
        self.rete.resume_split_attempts(split_attempts);
        self.compiler = ReteCompiler::new();
        self.registered_deffacts.clear();
        self.rule_info.clear();
        self.template_ids.clear();
        self.template_defs = slotmap::SlotMap::with_key();
        self.template_local_ids.clear();
        self.template_declarations = vec![initial_fact_declaration()];
        self.template_declaration_owners = declaration_owners(&self.template_declarations);
        self.active_templates.clear();
        self.active_ordered_relations.clear();
        self.active_expressions.clear();
        // A contained panic can skip the scoped truncation of these markers;
        // clear recreates template keys, so stale entries would alias new ones.
        self.active_query_targets.clear();
        self.retracted_facts = crate::query_cursor::RetractedFacts::default();
        self.query_index = None;
        self.active_callables.clear();
        self.retired_facts = crate::retired_facts::RetiredFacts::default();
        if !preserve_io {
            self.router.clear();
        }
        self.functions = FunctionEnv::new();
        // Clear removes constructs and bindings, but does not reseed the
        // environment's random stream (nor affect another engine's stream).
        let random = std::mem::take(&mut self.globals.random);
        self.globals = GlobalStore::new();
        self.globals.random = random;
        self.registered_globals.clear();
        self.generics = GenericRegistry::new();
        self.module_registry = ModuleRegistry::new();
        self.rule_modules.clear();
        self.rule_names.clear();
        self.first_free_rule_slot = 1;
        self.rule_declarations.clear();
        self.template_modules = slotmap::SecondaryMap::new();
        self.function_modules.clear();
        self.global_modules.clear();
        self.generic_modules.clear();
        self.initial_fact_id = None;
        self.clear_action_diagnostics();
        self.eval_depth_floor = (0, 0);
        self.suspended_module = None;
        self.halted = false;
        if !preserve_io {
            self.input_buffer.clear();
            // A host clear runs outside every evaluation; recover the scope
            // count that a contained panic may have left behind.
            self.active_expression_scopes = 0;
            self.root_cleared = false;
        }
    }

    /// End an activation or a root evaluation that owns the loop budget.
    pub(crate) fn end_evaluation(&mut self) {
        self.config.end_action_loop_budget();
        self.retired_facts.end_evaluation();
    }

    /// Keep the facts that the evaluations of `run` remove until all of them are
    /// done, or longer if an enclosing evaluation still needs them.
    pub(crate) fn with_retired_facts<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let held = std::mem::replace(&mut self.retired_facts.held, true);
        let result = run(self);
        self.retired_facts.held = held;
        if !self.config.action_loop_budget_is_active() {
            self.retired_facts.end_evaluation();
        }
        result
    }

    /// Drain expression output before an effect can clear or replace globals.
    pub(crate) fn flush_expression_output(&mut self) {
        for (channel, text) in self.globals.take_printout_events() {
            self.router.write(&channel, &text);
        }
    }

    /// Clear constructs only when no active evaluation frame depends on them.
    /// Returns whether constructs were removed, so the caller can reset its
    /// module context. In-use constructs retain their existing refraction state.
    pub(crate) fn clear_for_evaluation(&mut self) -> Result<bool, EngineError> {
        self.flush_expression_output();
        // Nor does CLIPS clear anything after an error.
        if self.halted_by_condition
            || self.active_fact_initializers != 0
            || !self.active_templates.is_empty()
            || !self.active_ordered_relations.is_empty()
            || self.active_expressions_name_facts()
            || self.active_expressions_name_callables()
            // Outside a rule, CLIPS keeps facts while a callable runs.
            || (self.active_rules.is_empty() && !self.active_callables.is_empty())
        {
            self.router.write(
                "werror",
                "[CONSTRCT1] Some constructs are still in use. Clear cannot continue.\n",
            );
            return Ok(false);
        }
        let epoch = self
            .fact_epoch
            .checked_add(1)
            .ok_or(EngineError::FactEpochExhausted)?;
        if self.active_rules.is_empty()
            && self.active_callables.is_empty()
            && self.active_query_targets.is_empty()
            && self.source_load_depth == 0
            && !self.reset_in_progress
        {
            // clear_internal preserves the symbol pool: the compiled outer
            // expression and its locals may still contain interned literals.
            self.clear_internal(true);
            self.fact_epoch = epoch;
            self.fact_index_starts_at_zero = false;
            self.ensure_initial_fact()?;
            return Ok(true);
        }
        let mut facts: Vec<_> = self
            .fact_base
            .iter()
            .map(|(id, entry)| (entry.timestamp, id))
            .collect();
        facts.sort_by_key(|(timestamp, _)| *timestamp);
        // CLIPS removes the facts silently here: no `<==` traces.
        for (_, id) in facts {
            if self.initial_fact_id == Some(id) {
                // The remaining facts keep the indices they were given.
                self.initial_fact_id = None;
                self.fact_index_starts_at_zero = true;
            }
            self.retract_fact_internal(id);
        }
        self.fact_base = FactBase::new();
        self.initial_fact_id = None;
        self.query_index = None;
        self.fact_epoch = epoch;
        self.fact_index_starts_at_zero = true;
        self.host.clear_facts();
        self.router.write(
            "werror",
            "[CONSTRCT1] Some constructs are still in use. Clear cannot continue.\n",
        );
        self.check_match_limits()?;
        Ok(false)
    }

    /// Check whether the engine is currently halted.
    #[must_use]
    pub fn is_halted(&self) -> bool {
        self.halted
    }

    /// Get the number of activations currently on the agenda.
    #[must_use]
    pub fn agenda_len(&self) -> usize {
        self.rete.agenda.len()
    }

    /// Get captured output for a named `printout` channel.
    ///
    /// Returns `None` if nothing has been written to that channel.
    #[must_use]
    pub fn get_output(&self, channel: &str) -> Option<&str> {
        self.router.get_output(channel)
    }

    /// Clear captured output for a named `printout` channel.
    pub fn clear_output_channel(&mut self, channel: &str) {
        self.router.clear_channel(channel);
    }

    /// Get the non-fatal diagnostics of the most recent run or step and of the
    /// operations since the one before it.
    ///
    /// An error in a condition is reported only here, also when it has cut a
    /// reset short. A run or step therefore keeps what a reset, an assertion, a
    /// retraction or a load has recorded before it. The next reset, run or step
    /// drops what a run or step has reported.
    #[must_use]
    pub fn action_diagnostics(&self) -> &[ActionError] {
        &self.action_diagnostics
    }

    /// Clear accumulated action diagnostics.
    pub fn clear_action_diagnostics(&mut self) {
        self.action_diagnostics.clear();
        self.reported_diagnostics = 0;
    }

    /// Get the current value of a global variable by name.
    ///
    /// Returns `None` if the variable has not been set.
    #[must_use]
    pub fn get_global(&self, name: &str) -> Option<&Value> {
        let current_module = self.module_registry.current_module();
        if let Some(value) = self.globals.get(current_module, name) {
            return Some(value);
        }

        let mut visible_module = None;
        for module_id in self.globals.modules_for_name(name) {
            if !self.module_registry.is_construct_visible(
                current_module,
                module_id,
                "defglobal",
                name,
            ) {
                continue;
            }

            match visible_module {
                None => visible_module = Some(module_id),
                Some(existing) if existing == module_id => {}
                Some(_) => return None,
            }
        }

        visible_module.and_then(|module_id| self.globals.get(module_id, name))
    }

    /// Get the name of the current module: the one that constructs loaded
    /// without a module belong to and that unqualified names resolve in.
    ///
    /// It follows `defmodule` forms, the focus stack, `reset` and `clear`, as in
    /// CLIPS.
    #[must_use]
    pub fn current_module(&self) -> &str {
        self.module_registry
            .module_name(self.module_registry.current_module())
            .unwrap_or("MAIN")
    }

    /// Get the current focus module name (top of focus stack).
    #[must_use]
    pub fn get_focus(&self) -> Option<&str> {
        self.module_registry
            .current_focus()
            .and_then(|id| self.module_registry.module_name(id))
    }

    /// Get the full focus stack as module names (bottom to top).
    #[must_use]
    pub fn get_focus_stack(&self) -> Vec<&str> {
        self.module_registry
            .focus_stack()
            .iter()
            .filter_map(|id| self.module_registry.module_name(*id))
            .collect()
    }

    /// Set focus to exactly one module, replacing the previous focus stack, and
    /// make it the current module.
    ///
    /// # Errors
    ///
    /// Returns `ModuleNotFound` if the module has not been registered.
    pub fn set_focus(&mut self, module_name: &str) -> Result<(), EngineError> {
        let module_id = self.named_module(module_name)?;
        self.module_registry.set_focus(module_id);
        Ok(())
    }

    /// Push a module onto the focus stack by name and make it the current
    /// module.
    ///
    /// Pushing the module already at the top leaves the stack unchanged; a
    /// module deeper in the stack may be pushed again.
    ///
    /// # Errors
    ///
    /// Returns `ModuleNotFound` if the module has not been registered.
    pub fn push_focus(&mut self, module_name: &str) -> Result<(), EngineError> {
        let module_id = self.named_module(module_name)?;
        self.module_registry.push_focus(module_id);
        Ok(())
    }

    fn named_module(&self, module_name: &str) -> Result<ModuleId, EngineError> {
        self.module_registry
            .get_by_name(module_name)
            .ok_or_else(|| EngineError::ModuleNotFound(module_name.to_string()))
    }

    /// Verify engine-level structural consistency.
    ///
    /// This extends rete consistency checks with the construct registries
    /// (modules/focus, functions, globals, generics).
    #[cfg(any(test, debug_assertions))]
    #[allow(clippy::too_many_lines)]
    pub fn debug_assert_consistency(&self) {
        use std::collections::HashSet;
        self.rete
            .validate_consistency()
            .expect("RETE consistency violation");
        self.module_registry.debug_assert_consistency();
        self.functions.debug_assert_consistency();
        self.globals.debug_assert_consistency();
        self.generics.debug_assert_consistency();

        self.validate_relations(usize::MAX)
            .expect("relation of another module");
        let mut seed_names = HashSet::new();
        for definition in &self.registered_deffacts {
            assert!(self.module_registry.get(definition.module).is_some());
            assert!(
                seed_names.insert((definition.module, definition.name.as_str())),
                "duplicate deffacts identity"
            );
        }

        let rule_slot_count = self.rule_info.len().max(self.rule_modules.len());
        for index in 0..rule_slot_count {
            let info = self.rule_info.get(index).and_then(Option::as_ref);
            let module = self.rule_modules.get(index).and_then(Option::as_ref);
            assert_eq!(
                info.is_some(),
                module.is_some(),
                "rule metadata/module presence differs at rule slot {index}"
            );
        }

        for (index, maybe_module_id) in self.rule_modules.iter().enumerate() {
            let Some(module_id) = maybe_module_id else {
                continue;
            };
            #[allow(clippy::cast_possible_truncation)]
            let rule_id = RuleId(index as u32);
            assert!(
                self.module_registry.get(*module_id).is_some(),
                "rule {rule_id:?} points to unknown module {module_id:?}"
            );
        }

        assert_eq!(
            self.rule_names,
            Self::build_rule_name_index(&self.rule_info, &self.rule_modules),
            "rule name index differs from the rule metadata"
        );
        assert!(
            (1..self.first_free_rule_slot).all(|slot| self.rule_info[slot].is_some()),
            "free rule slot below slot {}",
            self.first_free_rule_slot
        );

        let mut rules_with_terminals = HashSet::new();
        for (node_id, node) in self.rete.beta.iter_nodes() {
            let mut owners = Vec::new();
            if let ferric_rules_core::BetaNode::Terminal { rule, .. } = node {
                rules_with_terminals.insert(*rule);
                owners.push((*rule, &[][..]));
            }
            let tests = node
                .host_tests()
                .flat_map(ferric_rules_core::HostTests::owners);
            owners.extend(tests.map(|owner| (owner.rule, owner.conditions.as_slice())));
            for (rule_id, conditions) in owners {
                if self.rete.is_rule_disabled(rule_id) {
                    continue;
                }
                let info = rule_index_get(&self.rule_info, rule_id).unwrap_or_else(|| {
                    panic!(
                        "active beta node {node_id:?} references rule {rule_id:?} without metadata"
                    )
                });
                assert!(
                    rule_index_get(&self.rule_modules, rule_id).is_some(),
                    "active beta node {node_id:?} references rule {rule_id:?} without module metadata"
                );
                for &condition in conditions {
                    assert!(
                        info.test_conditions.get(condition as usize).is_some(),
                        "beta node {node_id:?} references missing condition {condition} for rule {rule_id:?}"
                    );
                }
            }
        }

        for (index, maybe_info) in self.rule_info.iter().enumerate() {
            if maybe_info.is_none() {
                continue;
            }
            #[allow(clippy::cast_possible_truncation)]
            let rule_id = RuleId(index as u32);
            assert!(
                rules_with_terminals.contains(&rule_id),
                "live rule {rule_id:?} has no terminal node"
            );
        }

        for activation in self.rete.agenda.iter_activations() {
            assert!(
                self.rete.token_store.get(activation.token).is_some(),
                "activation {:?} references missing token {:?}",
                activation.id,
                activation.token
            );
            assert!(
                rule_index_get(&self.rule_info, activation.rule).is_some(),
                "activation {:?} references rule {:?} without executable metadata",
                activation.id,
                activation.rule
            );
            assert!(
                rule_index_get(&self.rule_modules, activation.rule).is_some(),
                "activation {:?} references rule {:?} without module metadata",
                activation.id,
                activation.rule
            );
        }

        let expected = Self::build_template_local_index(&self.template_defs);
        assert_eq!(self.template_local_ids.len(), expected.len());
        for (name, ids) in &self.template_local_ids {
            let expected_ids = &expected[name];
            assert_eq!(ids.len(), expected_ids.len());
            assert!(expected_ids.iter().all(|id| ids.contains(id)));
        }

        for (template_id, module_id) in &self.template_modules {
            assert!(
                self.template_defs.contains_key(template_id),
                "template_modules contains unknown template id {template_id:?}"
            );
            assert!(
                self.module_registry.get(*module_id).is_some(),
                "template {template_id:?} points to unknown module {module_id:?}"
            );
        }

        let mut seen_globals = HashSet::new();
        for global in &self.registered_globals {
            let (module_id, name) = (&global.module, &global.name);
            assert!(
                seen_globals.insert((*module_id, name.as_str())),
                "duplicate registered global definition `{name}` in module {module_id:?}"
            );
            assert!(
                self.globals.contains(*module_id, name),
                "registered global `{name}` in module {module_id:?} missing from runtime global store"
            );
        }

        // Verify function module associations
        for (&module_id, local_names) in &self.functions.functions {
            for name in local_names.keys() {
                assert!(
                    crate::functions::contains_module_entry(
                        &self.function_modules,
                        module_id,
                        name
                    ),
                    "function `{name}` in module {module_id:?} missing from function_modules"
                );
            }
        }
        for (&module_id, local_names) in &self.function_modules {
            for (name, &owner_module) in local_names {
                assert!(
                    self.functions.contains(module_id, name),
                    "function_modules contains `{name}` in module {module_id:?} but function not registered"
                );
                assert!(
                    self.module_registry.get(owner_module).is_some(),
                    "function `{name}` points to unknown module {owner_module:?}"
                );
            }
        }

        // Verify global module associations
        for (&module_id, local_names) in &self.global_modules {
            for (name, &owner_module) in local_names {
                assert!(
                    self.globals.contains(module_id, name),
                    "global_modules contains `{name}` in module {module_id:?} but global not registered"
                );
                assert!(
                    self.module_registry.get(owner_module).is_some(),
                    "global `{name}` points to unknown module {owner_module:?}"
                );
            }
        }

        // Verify generic module associations
        for (&module_id, local_names) in &self.generic_modules {
            for (name, &owner_module) in local_names {
                assert!(
                    self.generics.contains(module_id, name),
                    "generic_modules contains `{name}` in module {module_id:?} but generic not registered"
                );
                assert!(
                    self.module_registry.get(owner_module).is_some(),
                    "generic `{name}` points to unknown module {owner_module:?}"
                );
            }
        }
    }
}

/// Refuse an ordered fact whose relation `name` is the deftemplate `template`, a qualified name.
fn template_of_host_relation(name: &str, template: &str) -> EngineError {
    EngineError::InvalidHostValue(format!(
        "ordered relation `{name}` conflicts with the deftemplate `{template}`; use assert_template_slots with that name"
    ))
}

/// Errors that can occur during engine operations.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("deffacts `{definition}` initializer failed: {reason}")]
    FactInitialization { definition: String, reason: String },

    /// A defglobal initializer failed during a reset, which stopped there.
    #[error("defglobal `{global}` initializer failed: {reason}")]
    GlobalInitialization { global: String, reason: String },

    #[error("handle belongs to a different or cleared engine, or its template has changed")]
    ForeignHandle,

    #[error("invalid host value: {0}")]
    InvalidHostValue(String),

    #[error("encoding error: {0}")]
    Encoding(#[from] EncodingError),

    #[error(transparent)]
    FactTimestampExhausted(#[from] ferric_rules_core::FactTimestampExhausted),

    #[error("fact epoch capacity exhausted")]
    FactEpochExhausted,

    /// This or an earlier operation needed more partial matches than
    /// [`EngineConfig::max_partial_matches`] allows. The engine has discarded
    /// all of them, and refuses to match or run until a reset succeeds or it is
    /// cleared.
    #[error("the limit of {limit} partial matches was exceeded; reset or clear the engine to use it again")]
    PartialMatchLimit { limit: usize },

    /// This or an earlier operation needed more attempts to split facts among
    /// the multifields of patterns than [`EngineConfig::max_split_attempts`]
    /// allows. The engine is in the same state as after
    /// [`Self::PartialMatchLimit`].
    #[error("the limit of {limit} split attempts was exceeded; reset or clear the engine to use it again")]
    SplitAttemptLimit { limit: usize },

    #[error("fact not found: {0:?}")]
    FactNotFound(FactHandle),

    #[error("the internal initial-fact is protected and cannot be retracted")]
    ProtectedInitialFact,

    #[error("module not found: {0}")]
    ModuleNotFound(String),

    #[error("template not found: {0}")]
    TemplateNotFound(String),

    #[error("fact {0:?} is not a template fact")]
    NotATemplateFact(FactHandle),

    #[error("slot not found: template \"{template}\" has no slot \"{slot}\"")]
    SlotNotFound { template: String, slot: String },

    #[error("template slot count mismatch: {names} names but {values} values")]
    SlotCountMismatch { names: usize, values: usize },

    #[error("duplicate slot \"{slot}\" in template \"{template}\"")]
    DuplicateSlot { template: String, slot: String },

    #[error("invalid value for slot \"{slot}\" in template \"{template}\": {reason}")]
    InvalidSlotValue {
        template: String,
        slot: String,
        reason: String,
    },
}

/// Errors that can occur when initializing an engine via
/// [`Engine::with_rules`] or [`Engine::with_rules_config`].
///
/// This preserves full error granularity from both the loading phase
/// (parsing, compilation) and the reset phase.
#[derive(Debug, Error)]
pub enum InitError {
    /// One or more errors occurred while parsing or loading source code.
    ///
    /// The vector may contain multiple errors (e.g., several parse errors
    /// collected from the same source).
    #[error("load errors: {}", format_load_errors(.0))]
    Load(Vec<crate::loader::LoadError>),

    /// An error occurred during the post-load `reset()` call.
    #[error("reset error: {0}")]
    Reset(EngineError),
}

impl From<Vec<crate::loader::LoadError>> for InitError {
    fn from(errors: Vec<crate::loader::LoadError>) -> Self {
        InitError::Load(errors)
    }
}

impl From<EngineError> for InitError {
    fn from(error: EngineError) -> Self {
        InitError::Reset(error)
    }
}

fn format_load_errors(errors: &[crate::loader::LoadError]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferric_rules_core::StringEncoding;

    #[test]
    fn new_engine_has_utf8_encoding_by_default() {
        let engine = Engine::new(EngineConfig::default());
        assert_eq!(engine.config.string_encoding, StringEncoding::Utf8);
    }

    #[test]
    fn clear_releases_stale_query_target_markers() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(deftemplate a (slot x))").unwrap();
        let id = engine
            .resolve_template_id("a", engine.module_registry.current_module())
            .unwrap();
        // As if a panic unwound past the scoped release of a query target.
        engine
            .active_query_targets
            .push(crate::query_targets::QueryTarget::Template(id));
        let generic = crate::functions::GenericFunction::new("f".to_owned());
        engine.active_callables.push((
            engine.module_registry.current_module(),
            ActiveCallable::Generic(Arc::new(generic)),
        ));
        engine.clear();
        // The new template reuses the cleared key; redefinition stays legal.
        engine.load_str("(deftemplate b (slot x))").unwrap();
        engine.load_str("(deftemplate b (slot y))").unwrap();
        assert!(engine.active_query_targets.is_empty());
        assert!(engine.active_callables.is_empty());
    }

    #[test]
    fn assert_ordered_fact() {
        let mut engine = Engine::new(EngineConfig::utf8());
        let fields = vec![Value::Integer(42)];

        let id = engine.assert_ordered("person", fields).unwrap();

        let fact = engine.get_fact(id).unwrap().unwrap();
        if let Fact::Ordered(ordered) = fact {
            let relation_str = engine
                .symbol_table
                .resolve_symbol_str(ordered.relation.name)
                .unwrap();
            assert_eq!(relation_str, "person");
            assert_eq!(ordered.fields.len(), 1);
        } else {
            panic!("Expected ordered fact");
        }
    }

    #[test]
    fn fr_rete_001_default_rejects_duplicate_ordered_fact() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str("(defrule r (x) => (printout t fired crlf))")
            .unwrap();
        engine.reset().unwrap();

        let first = engine.assert_ordered_with_result("x", ()).unwrap();
        let duplicate = engine.assert_ordered_with_result("x", ()).unwrap();

        assert!(matches!(first, FactAssertionResult::Asserted(_)));
        assert_eq!(duplicate, FactAssertionResult::Duplicate(first.fact_id()));
        assert_eq!(engine.facts().unwrap().count(), 1);
        assert_eq!(engine.agenda_len(), 1);

        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("fired\n"));
    }

    #[test]
    fn fr_rete_001_default_rejects_duplicate_template_fact() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(
                r"
                (deftemplate person (slot name) (slot age (default 0)))
                (defrule r (person (name Alice)) => (printout t fired crlf))
                ",
            )
            .unwrap();
        engine.reset().unwrap();
        let alice = engine.intern_symbol("Alice").unwrap();

        let first = engine
            .assert_template_with_result("person", &["name"], vec![HostValue::from(alice)])
            .unwrap();
        let duplicate = engine
            .assert_template_with_result(
                "person",
                &["age", "name"],
                vec![HostValue::from(0_i64), HostValue::from(alice)],
            )
            .unwrap();

        assert!(matches!(first, FactAssertionResult::Asserted(_)));
        assert_eq!(duplicate, FactAssertionResult::Duplicate(first.fact_id()));
        assert_eq!(engine.facts().unwrap().count(), 1);
        assert_eq!(engine.agenda_len(), 1);

        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 1);
    }

    #[test]
    fn fr_rete_001_toggle_allows_duplicates() {
        let mut engine = Engine::new(EngineConfig::utf8());

        let first = engine.assert_ordered_with_result("x", 1_i64).unwrap();
        let rejected = engine.assert_ordered_with_result("x", 1_i64).unwrap();
        assert_eq!(rejected, FactAssertionResult::Duplicate(first.fact_id()));

        assert!(!engine.set_fact_duplication(true));
        let second = engine.assert_ordered_with_result("x", 1_i64).unwrap();
        assert!(matches!(second, FactAssertionResult::Asserted(_)));
        assert_ne!(first.fact_id(), second.fact_id());
        assert_eq!(
            engine
                .fact_base
                .get(engine.host.resolve(second.fact_id()).unwrap())
                .expect("second fact exists")
                .timestamp,
            ferric_rules_core::Timestamp::new(1),
            "rejected duplicates must not consume assertion timestamps"
        );

        assert!(engine.set_fact_duplication(false));
        let rejected_again = engine.assert_ordered_with_result("x", 1_i64).unwrap();
        assert_eq!(
            rejected_again,
            FactAssertionResult::Duplicate(first.fact_id())
        );

        engine.retract(first.fact_id()).unwrap();
        let rejected_after_retract = engine.assert_ordered_with_result("x", 1_i64).unwrap();
        assert_eq!(
            rejected_after_retract,
            FactAssertionResult::Duplicate(second.fact_id())
        );
        assert_eq!(engine.facts().unwrap().count(), 1);
    }

    #[test]
    fn fr_rete_001_getter_setter_return_semantics() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(
                r#"
                (defrule observe
                    (go)
                    =>
                    (printout t
                        (get-fact-duplication) " "
                        (set-fact-duplication TRUE) " "
                        (get-fact-duplication) " "
                        (set-fact-duplication FALSE) " "
                        (get-fact-duplication)
                        crlf))
                "#,
            )
            .unwrap();
        engine.reset().unwrap();
        engine.assert_ordered("go", ()).unwrap();

        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 1);
        assert_eq!(
            engine.get_output("t"),
            Some("FALSE FALSE TRUE TRUE FALSE\n")
        );
        assert!(!engine.fact_duplication());
    }

    #[test]
    fn fr_rete_001_reset_preserves_policy_and_duplicate_index() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.set_fact_duplication(true);
        engine
            .load_str(
                r"
                (deffacts duplicates
                    (item 1)
                    (item 1))
                ",
            )
            .unwrap();

        engine.reset().unwrap();
        assert!(engine.fact_duplication());
        assert_eq!(engine.find_facts("item").unwrap().len(), 2);

        engine.set_fact_duplication(false);
        let result = engine.assert_ordered_with_result("item", 1_i64).unwrap();
        assert!(matches!(result, FactAssertionResult::Duplicate(_)));
        assert_eq!(engine.find_facts("item").unwrap().len(), 2);
    }

    #[test]
    fn fr_rete_001_clear_preserves_policy() {
        let mut engine = Engine::new(EngineConfig::utf8());
        assert!(!engine.fact_duplication());

        engine.set_fact_duplication(true);
        engine.clear();
        assert!(engine.fact_duplication());

        engine.set_fact_duplication(false);
        engine.clear();
        assert!(!engine.fact_duplication());
    }

    fn assert_single_root_prefix_token(engine: &Engine) {
        let root = engine.rete.beta.root_id();
        let root_memory = engine
            .rete
            .beta
            .memory_id_for_node(root)
            .and_then(|memory_id| engine.rete.beta.get_memory(memory_id))
            .expect("root beta memory");
        assert_eq!(
            root_memory.len(),
            1,
            "root memory must contain exactly one empty-prefix token"
        );
        let root_token = engine
            .rete
            .token_store
            .get(root_memory.iter().next().expect("root token"))
            .expect("stored root token");
        assert_eq!(root_token.owner_node, root);
        assert!(root_token.fact.is_none());
        assert!(root_token.parent.is_none());
    }

    #[test]
    fn fr_rete_002_leading_not_activates_when_empty() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(
                r#"
                (defrule absent
                    (not (blocked))
                    =>
                    (printout t "unblocked" crlf))
                "#,
            )
            .unwrap();
        engine.reset().unwrap();

        assert_eq!(engine.agenda_len(), 1);
        assert_single_root_prefix_token(&engine);
        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("unblocked\n"));
    }

    #[test]
    fn fr_rete_002_leading_not_blocks_on_assert() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str("(defrule absent (not (blocked)) => (assert (unexpected)))")
            .unwrap();
        engine.reset().unwrap();
        assert_eq!(engine.agenda_len(), 1);

        engine.assert_ordered("blocked", ()).unwrap();

        assert_eq!(engine.agenda_len(), 0);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
        assert!(engine.find_facts("unexpected").unwrap().is_empty());
        assert_single_root_prefix_token(&engine);
    }

    #[test]
    fn fr_rete_002_leading_not_reactivates_on_retract() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(
                r#"
                (defrule absent
                    (not (blocked))
                    =>
                    (printout t "unblocked" crlf))
                "#,
            )
            .unwrap();
        engine.reset().unwrap();

        let blocker = engine.assert_ordered("blocked", ()).unwrap();
        assert_eq!(engine.agenda_len(), 0);
        engine.retract(blocker).unwrap();

        assert_eq!(engine.agenda_len(), 1);
        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("unblocked\n"));
        assert_single_root_prefix_token(&engine);
    }

    #[test]
    fn fr_rete_002_leading_not_two_rule_isolation_and_reset() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(
                r#"
                (defrule absent-a
                    (not (blocked-a))
                    =>
                    (printout t "A" crlf))
                (defrule absent-b
                    (not (blocked-b))
                    =>
                    (printout t "B" crlf))
                "#,
            )
            .unwrap();

        for _ in 0..3 {
            engine.reset().unwrap();
            assert_eq!(engine.agenda_len(), 2);
            assert_single_root_prefix_token(&engine);
        }

        let blocker_a = engine.assert_ordered("blocked-a", ()).unwrap();
        assert_eq!(engine.agenda_len(), 1, "rule B remains independent");
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("B\n"));

        engine.retract(blocker_a).unwrap();
        assert_eq!(engine.agenda_len(), 1, "rule A reactivates alone");
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("B\nA\n"));
        assert_single_root_prefix_token(&engine);
    }

    fn activation_count_for_rule(engine: &Engine, rule_name: &str) -> usize {
        engine
            .rete
            .agenda
            .iter_activations()
            .filter(|activation| engine.rule_name(activation.rule) == Some(rule_name))
            .count()
    }

    #[test]
    fn fr_rete_003_late_single_pattern_rule_backfills() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.assert_ordered("foo", ()).unwrap();

        engine
            .load_str(
                r#"
                (defrule late
                    (foo)
                    =>
                    (printout t "late" crlf))
                "#,
            )
            .unwrap();

        assert_eq!(engine.agenda_len(), 1);
        assert_eq!(activation_count_for_rule(&engine, "late"), 1);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("late\n"));
    }

    #[test]
    fn fr_rete_003_late_join_backfills() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule prefix (left ?x) =>)").unwrap();
        engine.load_str("(assert (left 1) (right 1 old))").unwrap();
        assert_eq!(activation_count_for_rule(&engine, "prefix"), 1);

        engine
            .load_str(
                r#"
                (defrule late-join
                    (left ?x)
                    (right ?x ?tag)
                    =>
                    (printout t "late " ?tag crlf))
                "#,
            )
            .unwrap();

        assert_eq!(
            activation_count_for_rule(&engine, "prefix"),
            1,
            "initialization must not replay into the old terminal"
        );
        assert_eq!(activation_count_for_rule(&engine, "late-join"), 1);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
        assert_eq!(engine.get_output("t"), Some("late old\n"));

        engine.load_str("(assert (right 1 new))").unwrap();
        assert_eq!(
            activation_count_for_rule(&engine, "late-join"),
            1,
            "the populated parent memory's equality index must serve future facts"
        );
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("late old\nlate new\n"));
    }

    #[test]
    fn fr_rete_003_late_negative_and_exists_backfill() {
        let mut engine = Engine::new(EngineConfig::utf8());
        let blocker = engine.assert_ordered("blocked", ()).unwrap();
        engine.assert_ordered("seed", ()).unwrap();
        engine.assert_ordered("ready", ()).unwrap();

        engine
            .load_str(
                r#"
                (defrule late-negative
                    (seed)
                    (not (blocked))
                    =>
                    (printout t "negative" crlf))
                (defrule late-exists
                    (seed)
                    (exists (ready))
                    =>
                    (printout t "exists" crlf))
                "#,
            )
            .unwrap();

        assert_eq!(activation_count_for_rule(&engine, "late-negative"), 0);
        assert_eq!(activation_count_for_rule(&engine, "late-exists"), 1);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("exists\n"));

        engine.retract(blocker).unwrap();
        assert_eq!(activation_count_for_rule(&engine, "late-negative"), 1);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("exists\nnegative\n"));
    }

    #[test]
    fn fr_rete_003_backfill_does_not_duplicate_old_activations() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule old-rule (item ?x) =>)").unwrap();
        engine.load_str("(assert (item 1))").unwrap();
        assert_eq!(activation_count_for_rule(&engine, "old-rule"), 1);

        engine.load_str("(defrule new-rule (item ?x) =>)").unwrap();

        assert_eq!(activation_count_for_rule(&engine, "old-rule"), 1);
        assert_eq!(activation_count_for_rule(&engine, "new-rule"), 1);
        assert_eq!(engine.agenda_len(), 2);
    }

    #[test]
    fn fr_rete_003_rule_loaded_after_retractions_sees_current_state() {
        let mut engine = Engine::new(EngineConfig::utf8());
        let stale = engine.assert_ordered_symbol("item", "stale").unwrap();
        engine.assert_ordered_symbol("item", "current").unwrap();
        engine.retract(stale).unwrap();

        engine
            .load_str(
                r"
                (defrule late-current
                    (item ?value)
                    =>
                    (printout t ?value crlf))
                ",
            )
            .unwrap();

        assert_eq!(activation_count_for_rule(&engine, "late-current"), 1);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("current\n"));
    }

    #[test]
    fn fr_rete_003_late_ncc_and_empty_prefix_rules_backfill() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str("(assert (item 1) (block 1) (reason 1) (item 2))")
            .unwrap();

        engine
            .load_str(
                r#"
                (defrule late-ncc
                    (item ?x)
                    (not (and (block ?x) (reason ?x)))
                    =>
                    (printout t "item " ?x crlf))
                (defrule late-empty
                    =>
                    (printout t "empty" crlf))
                (defrule late-test-only
                    (test (> 2 1))
                    =>
                    (printout t "test" crlf))
                "#,
            )
            .unwrap();

        assert_eq!(activation_count_for_rule(&engine, "late-ncc"), 1);
        assert_eq!(activation_count_for_rule(&engine, "late-empty"), 1);
        assert_eq!(activation_count_for_rule(&engine, "late-test-only"), 1);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 3);
        let output = engine.get_output("t").unwrap_or_default();
        assert!(output.contains("item 2\n"));
        assert!(output.contains("empty\n"));
        assert!(output.contains("test\n"));
    }

    #[test]
    fn fr_rete_003_failed_installation_leaves_no_terminal_or_activation() {
        let mut engine = Engine::new(EngineConfig::ascii());
        engine.load_str("(assert (foo 1))").unwrap();
        let baseline_tokens = engine.rete.token_store.len();

        let result = engine.load_str(
            r#"
            (defrule broken
                (foo ?x)
                =>
                (printout t "é" crlf))
            "#,
        );
        assert!(result.is_err(), "non-ASCII RHS must fail in ASCII mode");
        assert!(engine.rules().is_empty());
        assert_eq!(engine.agenda_len(), 0);
        assert_eq!(engine.rete.token_store.len(), baseline_tokens);

        engine.load_str("(assert (foo 2))").unwrap();
        assert_eq!(
            engine.agenda_len(),
            0,
            "future facts must not reach a failed rule installation"
        );
        assert_eq!(engine.rete.token_store.len(), baseline_tokens);
    }

    fn rule_install_state(
        engine: &Engine,
    ) -> (ferric_rules_core::ReteCardinality, usize, usize, usize) {
        (
            engine.rete.cardinality(),
            engine.rule_info.len(),
            engine.rule_modules.len(),
            engine.symbol_table.len(),
        )
    }

    const LATE_OR_FAILURE: &str = r"
        (defrule broken-or
            (or
                (candidate ?x)
                (missing-template (value ?x)))
            =>
            (assert (accepted ?x)))
    ";

    #[test]
    fn fr_rete_007_bad_rhs_leaves_no_terminal() {
        let mut engine = Engine::new(EngineConfig::ascii());
        engine
            .assert_ordered("initial-fact", Vec::<Value>::new())
            .unwrap();
        let baseline = rule_install_state(&engine);

        let result = engine.load_str(
            r#"
            (defrule broken-rhs
                (trigger ?x)
                =>
                (printout t "é" ?x crlf))
            "#,
        );

        assert!(result.is_err(), "non-ASCII RHS must fail in ASCII mode");
        assert_eq!(engine.rules(), Vec::<(&str, i32)>::new());
        assert_eq!(
            rule_install_state(&engine),
            baseline,
            "a rejected RHS must not expose any rule installation state"
        );
        engine.debug_assert_consistency();
    }

    #[test]
    fn fr_rete_007_bad_rhs_cannot_create_activation_later() {
        let mut engine = Engine::new(EngineConfig::ascii());
        engine
            .assert_ordered("initial-fact", Vec::<Value>::new())
            .unwrap();
        let result = engine.load_str(
            r#"
            (defrule broken-rhs
                (trigger ?x)
                =>
                (printout t "é" ?x crlf))
            "#,
        );
        assert!(result.is_err());
        let baseline = engine.rete.cardinality();

        engine.assert_ordered("trigger", 1_i64).unwrap();

        let after_assert = engine.rete.cardinality();
        assert_eq!(after_assert.beta_nodes, baseline.beta_nodes);
        assert_eq!(after_assert.beta_memories, baseline.beta_memories);
        assert_eq!(after_assert.tokens, baseline.tokens);
        assert_eq!(after_assert.activations, 0);
        let run = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(run.rules_fired, 0);
        assert_eq!(run.halt_reason, HaltReason::AgendaEmpty);
        engine.debug_assert_consistency();
    }

    #[test]
    fn fr_rete_007_failed_compile_preserves_existing_rules() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(
                r"
                (defrule existing
                    (good ?x)
                    =>
                    (assert (preserved ?x)))
                ",
            )
            .unwrap();
        let baseline = rule_install_state(&engine);
        let existing_rules: Vec<(String, i32)> = engine
            .rules()
            .into_iter()
            .map(|(name, salience)| (name.to_string(), salience))
            .collect();

        let result = engine.load_str(LATE_OR_FAILURE);

        assert!(
            result.is_err(),
            "the second expanded branch must reject its unknown template"
        );
        assert_eq!(
            engine.rules(),
            existing_rules
                .iter()
                .map(|(name, salience)| (name.as_str(), *salience))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            rule_install_state(&engine),
            baseline,
            "failure in a later expansion must roll back the whole source rule"
        );

        engine.assert_ordered("good", 7_i64).unwrap();
        let run = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(run.rules_fired, 1);
        assert!(engine
            .facts()
            .unwrap()
            .any(|(_, fact)| matches!(fact, Fact::Ordered(ordered) if engine
                .resolve_core_symbol(ordered.relation.name) == Some("preserved"))));
        engine.debug_assert_consistency();
    }

    #[test]
    fn fr_rete_007_repeated_failure_has_constant_network_size() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .assert_ordered("initial-fact", Vec::<Value>::new())
            .unwrap();
        let baseline = rule_install_state(&engine);

        for attempt in 0..32 {
            assert!(
                engine.load_str(LATE_OR_FAILURE).is_err(),
                "attempt {attempt} must fail"
            );
            assert_eq!(
                rule_install_state(&engine),
                baseline,
                "attempt {attempt} leaked rule installation state"
            );
        }

        engine.assert_ordered("candidate", 42_i64).unwrap();
        assert_eq!(engine.agenda_len(), 0);
        engine.debug_assert_consistency();
    }

    #[test]
    fn fr_rete_007_failures_before_each_commit_phase_are_non_mutating() {
        let mut engine = Engine::new(EngineConfig::ascii());
        engine
            .assert_ordered("initial-fact", Vec::<Value>::new())
            .unwrap();
        let baseline = rule_install_state(&engine);
        let failures = [
            // Action callable validation.
            "(defrule bad-callable (x) => (missing-function))",
            // LHS translation/template resolution.
            "(defrule bad-lhs (missing-template (value ?x)) => (assert (x ?x)))",
            // RHS translation/encoding.
            "(defrule bad-rhs (x) => (printout t \"é\" crlf))",
            // A late expanded variant after an earlier variant plans cleanly.
            LATE_OR_FAILURE,
        ];

        for source in failures {
            assert!(engine.load_str(source).is_err(), "{source} must fail");
            assert_eq!(
                rule_install_state(&engine),
                baseline,
                "failed phase leaked installation state for {source}"
            );
        }
        engine.debug_assert_consistency();
    }

    #[test]
    fn fr_rete_007_missing_activation_metadata_is_action_error() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(
                r"
                (defmodule OTHER)
                (defrule doomed (trigger) => (assert (should-not-run)))
                ",
            )
            .unwrap();
        engine
            .assert_ordered("trigger", Vec::<Value>::new())
            .unwrap();
        let rule_id = engine
            .rete
            .agenda
            .iter_activations()
            .next()
            .expect("activation")
            .rule;
        engine.rule_info[rule_id.0 as usize] = None;
        assert_ne!(
            engine.rule_modules[rule_id.0 as usize],
            Some(engine.module_registry.current_focus().unwrap()),
            "test requires an invalid activation outside the active focus"
        );

        let run = engine.run(RunLimit::Unlimited).unwrap();

        assert_eq!(run.rules_fired, 0);
        assert_eq!(run.halt_reason, HaltReason::ActionError);
        assert_eq!(
            engine.agenda_len(),
            0,
            "invalid activation must be consumed"
        );
        assert!(engine.action_diagnostics().iter().any(
            |error| matches!(error, ActionError::EvalError(message)
                if message.contains("internal invariant violation")
                    && message.contains("no executable metadata"))
        ));
    }

    #[test]
    fn retract_fact() {
        let mut engine = Engine::new(EngineConfig::utf8());
        let id = engine.assert_ordered("test", ()).unwrap();

        let result = engine.retract(id);
        assert!(result.is_ok());

        assert!(engine.get_fact(id).unwrap().is_none());
    }

    #[test]
    fn retract_nonexistent_fact_returns_error() {
        let mut engine = Engine::new(EngineConfig::utf8());
        let id = engine.assert_ordered("test", ()).unwrap();

        engine.retract(id).unwrap();
        let result = engine.retract(id);

        assert!(matches!(result, Err(EngineError::FactNotFound(_))));
    }

    #[test]
    fn assert_structured_ordered_fact() {
        let mut engine = Engine::new(EngineConfig::utf8());
        let original = engine.assert_ordered("person", 42_i64).unwrap();
        let fact = engine.get_fact_owned(original).unwrap().unwrap();
        engine.retract(original).unwrap();
        let id = engine.assert(fact).unwrap();
        let stored = engine.get_fact(id).unwrap().unwrap();

        match stored {
            Fact::Ordered(ordered) => assert_eq!(ordered.fields.len(), 1),
            Fact::Template(_) => panic!("expected ordered fact"),
        }
    }

    #[test]
    fn intern_symbol_is_idempotent() {
        let mut engine = Engine::new(EngineConfig::utf8());

        let sym1 = engine.intern_symbol("test").unwrap();
        let sym2 = engine.intern_symbol("test").unwrap();

        assert_eq!(sym1, sym2);
    }

    #[test]
    fn intern_symbol_respects_encoding() {
        let mut engine = Engine::new(EngineConfig::ascii());

        let result = engine.intern_symbol("héllo");
        assert!(matches!(result, Err(EngineError::Encoding(_))));
    }

    #[test]
    fn create_string() {
        let engine = Engine::new(EngineConfig::utf8());
        let s = engine.create_string("hello world").unwrap();
        assert_eq!(s.as_str(), "hello world");
    }

    #[test]
    fn create_string_respects_encoding() {
        let engine = Engine::new(EngineConfig::ascii());
        let result = engine.create_string("héllo");
        assert!(matches!(result, Err(EngineError::Encoding(_))));
    }

    #[test]
    fn iterate_facts() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.set_fact_duplication(true);

        let id1 = engine.assert_ordered("test", ()).unwrap();
        let id2 = engine.assert_ordered("test", ()).unwrap();

        let all: Vec<_> = engine.facts().unwrap().map(|(id, _)| id).collect();
        assert_eq!(all.len(), 2);
        assert!(all.contains(&id1));
        assert!(all.contains(&id2));
    }

    // --- Execution loop tests ---

    #[test]
    fn step_on_empty_agenda_returns_none() {
        let mut engine = Engine::new(EngineConfig::utf8());
        let result = engine.step().unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn step_fires_one_activation() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine.load_str("(assert (person Alice))").unwrap();
        assert_eq!(engine.rete.agenda.len(), 1);

        let result = engine.step().unwrap();
        assert!(result.is_some());
        assert_eq!(engine.rete.agenda.len(), 0);
    }

    #[test]
    fn step_returns_fired_rule_info() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine.load_str("(assert (person Alice))").unwrap();

        let fired = engine.step().unwrap().unwrap();
        assert_eq!(fired.rule_id, ferric_rules_core::beta::RuleId(1));
    }

    #[test]
    fn run_fires_all_activations() {
        use crate::execution::RunLimit;
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine.load_str("(assert (person Alice))").unwrap();
        engine.load_str("(assert (person Bob))").unwrap();
        assert_eq!(engine.rete.agenda.len(), 2);

        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 2);
        assert_eq!(
            result.halt_reason,
            crate::execution::HaltReason::AgendaEmpty
        );
        assert!(engine.rete.agenda.is_empty());
    }

    #[test]
    fn run_with_limit() {
        use crate::execution::RunLimit;
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine.load_str("(assert (person Alice))").unwrap();
        engine.load_str("(assert (person Bob))").unwrap();
        engine.load_str("(assert (person Charlie))").unwrap();
        assert_eq!(engine.rete.agenda.len(), 3);

        let result = engine.run(RunLimit::Count(2)).unwrap();
        assert_eq!(result.rules_fired, 2);
        assert_eq!(
            result.halt_reason,
            crate::execution::HaltReason::LimitReached
        );
        assert_eq!(engine.rete.agenda.len(), 1);
    }

    #[test]
    fn run_on_empty_agenda() {
        use crate::execution::RunLimit;
        let mut engine = Engine::new(EngineConfig::utf8());
        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 0);
        assert_eq!(
            result.halt_reason,
            crate::execution::HaltReason::AgendaEmpty
        );
    }

    #[test]
    fn run_with_zero_limit() {
        use crate::execution::RunLimit;
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine.load_str("(assert (person Alice))").unwrap();

        let result = engine.run(RunLimit::Count(0)).unwrap();
        assert_eq!(result.rules_fired, 0);
        assert_eq!(
            result.halt_reason,
            crate::execution::HaltReason::LimitReached
        );
        assert_eq!(engine.rete.agenda.len(), 1);
    }

    #[test]
    fn halt_stops_execution() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.halt();
        assert!(engine.is_halted());

        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine.load_str("(assert (person Alice))").unwrap();

        // run() clears halt before starting
        let result = engine.run(crate::execution::RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 1);
    }

    #[test]
    fn reset_clears_facts_and_agenda() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine.load_str("(assert (person Alice))").unwrap();

        assert_eq!(engine.rete.agenda.len(), 1);
        assert!(engine.facts().unwrap().count() > 0);

        engine.reset().unwrap();

        assert!(engine.rete.agenda.is_empty());
        assert_eq!(engine.facts().unwrap().count(), 0);
    }

    #[test]
    fn reset_preserves_compiled_rules() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine.reset().unwrap();

        // Rules still compiled — asserting a matching fact produces activation
        engine.load_str("(assert (person Alice))").unwrap();
        assert_eq!(engine.rete.agenda.len(), 1);
    }

    #[test]
    fn reset_reasserts_deffacts() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine
            .load_str("(deffacts startup (person Alice) (person Bob))")
            .unwrap();

        engine.reset().unwrap();
        // Reset creates 2 activations from deffacts.
        assert_eq!(engine.rete.agenda.len(), 2);

        // Run to clear agenda
        engine.run(crate::execution::RunLimit::Unlimited).unwrap();
        assert!(engine.rete.agenda.is_empty());

        // Reset should re-assert deffacts
        engine.reset().unwrap();
        assert_eq!(engine.facts().unwrap().count(), 2);
        assert_eq!(engine.rete.agenda.len(), 2);
    }

    #[test]
    fn reset_clears_halt_flag() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.halt();
        assert!(engine.is_halted());

        engine.reset().unwrap();
        assert!(!engine.is_halted());
    }

    #[test]
    fn step_is_equivalent_to_run_count_1() {
        use crate::execution::RunLimit;
        let mut engine1 = Engine::new(EngineConfig::utf8());
        engine1.load_str("(defrule test (person ?x) =>)").unwrap();
        engine1.load_str("(assert (person Alice))").unwrap();
        engine1.load_str("(assert (person Bob))").unwrap();

        let mut engine2 = Engine::new(EngineConfig::utf8());
        engine2.load_str("(defrule test (person ?x) =>)").unwrap();
        engine2.load_str("(assert (person Alice))").unwrap();
        engine2.load_str("(assert (person Bob))").unwrap();

        let step_result = engine1.step().unwrap();
        let run_result = engine2.run(RunLimit::Count(1)).unwrap();

        assert!(step_result.is_some());
        assert_eq!(run_result.rules_fired, 1);
        assert_eq!(engine1.rete.agenda.len(), engine2.rete.agenda.len());
    }

    #[test]
    fn step_respects_focus_filter_like_run_count_1() {
        use crate::execution::RunLimit;

        let program = r"
            (defmodule MAIN (export ?ALL))
            (defrule main-high
                (declare (salience 10))
                (go)
                =>
                (assert (main-fired)))

            (defmodule SENSOR (import MAIN ?ALL))
            (defrule sensor-low
                (go)
                =>
                (assert (sensor-fired)))
        ";

        let mut step_engine = Engine::new(EngineConfig::utf8());
        step_engine.load_str(program).unwrap();
        step_engine.load_str("(assert (go))").unwrap();
        step_engine.push_focus("SENSOR").unwrap();

        let mut run_engine = Engine::new(EngineConfig::utf8());
        run_engine.load_str(program).unwrap();
        run_engine.load_str("(assert (go))").unwrap();
        run_engine.push_focus("SENSOR").unwrap();

        let step_result = step_engine.step().unwrap();
        let run_result = run_engine.run(RunLimit::Count(1)).unwrap();

        let has_relation = |engine: &Engine, relation: &str| {
            engine.facts().unwrap().any(|(_, fact)| match fact {
                Fact::Ordered(ordered) => engine
                    .symbol_table
                    .resolve_symbol_str(ordered.relation.name)
                    .is_some_and(|name| name == relation),
                Fact::Template(_) => false,
            })
        };

        assert!(step_result.is_some());
        assert_eq!(run_result.rules_fired, 1);
        assert!(has_relation(&step_engine, "sensor-fired"));
        assert!(!has_relation(&step_engine, "main-fired"));
        assert!(has_relation(&run_engine, "sensor-fired"));
        assert!(!has_relation(&run_engine, "main-fired"));
    }

    #[test]
    fn multiple_resets_reassert_deffacts_each_time() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();
        engine
            .load_str("(deffacts startup (person Alice))")
            .unwrap();

        for _ in 0..3 {
            engine.reset().unwrap();
            assert_eq!(engine.facts().unwrap().count(), 1);
            assert_eq!(engine.rete.agenda.len(), 1);

            let result = engine.run(crate::execution::RunLimit::Unlimited).unwrap();
            assert_eq!(result.rules_fired, 1);
        }
    }

    #[test]
    fn assert_propagates_through_rete() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();

        // assert_ordered should automatically propagate through rete
        let alice_sym = engine.intern_symbol("Alice").unwrap();
        engine
            .assert_ordered("person", vec![HostValue::from(alice_sym)])
            .unwrap();
        assert_eq!(engine.rete.agenda.len(), 1);
    }

    #[test]
    fn retract_removes_from_rete() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(defrule test (person ?x) =>)").unwrap();

        let alice_sym = engine.intern_symbol("Alice").unwrap();
        let fid = engine
            .assert_ordered("person", vec![HostValue::from(alice_sym)])
            .unwrap();
        assert_eq!(engine.rete.agenda.len(), 1);

        engine.retract(fid).unwrap();
        assert!(engine.rete.agenda.is_empty());
    }

    // -----------------------------------------------------------------------
    // Property-based tests
    // -----------------------------------------------------------------------

    use proptest::prelude::*;

    /// Operations exercised in the fact-lifecycle shadow-model test.
    #[derive(Debug, Clone)]
    enum FactOp {
        /// Assert an ordered fact using a relation from the pre-interned pool.
        AssertOrdered(usize),
        /// Retract a fact selected from the live set by index.
        Retract(usize),
        /// Query a fact selected from the ever-asserted set by index.
        GetFact(usize),
    }

    fn arb_fact_op() -> impl Strategy<Value = FactOp> {
        prop_oneof![
            (0usize..3).prop_map(FactOp::AssertOrdered),
            // Indices into live/all-asserted lists — clamped at use time.
            any::<usize>().prop_map(FactOp::Retract),
            any::<usize>().prop_map(FactOp::GetFact),
        ]
    }

    proptest! {
        /// Shadow-model verification for ordered fact assertion and retraction.
        ///
        /// Invariants verified after each operation:
        /// - `get_fact(id)` returns `Some` iff the fact is in the live set.
        /// - `get_fact(id)` returns `None` for retracted (but previously asserted) facts.
        /// - Engine structural consistency holds throughout the sequence.
        #[test]
        fn fact_lifecycle_shadow_model(ops in proptest::collection::vec(arb_fact_op(), 0..40)) {
            let mut engine = Engine::new(EngineConfig::default());
            engine.set_fact_duplication(true);

            // Pre-intern a small pool of relation symbols so we can refer to
            // them by index in the operation stream.
            let relation_pool: Vec<&str> = vec!["rel0", "rel1", "rel2"];

            // Shadow model: track which FactIds are currently live.
            let mut live: Vec<FactHandle> = Vec::new();
            // All FactIds ever successfully asserted (live or retracted).
            let mut all_asserted: Vec<FactHandle> = Vec::new();

            for op in &ops {
                match op {
                    FactOp::AssertOrdered(name_idx) => {
                        let relation = relation_pool[name_idx % relation_pool.len()];
                        let fid = engine.assert_ordered(relation, ()).unwrap();
                        // Postcondition: newly asserted fact must be immediately retrievable.
                        let retrieved = engine.get_fact(fid).unwrap();
                        prop_assert!(
                            retrieved.is_some(),
                            "newly asserted fact must be retrievable via get_fact"
                        );
                        live.push(fid);
                        all_asserted.push(fid);
                    }
                    FactOp::Retract(idx) => {
                        if live.is_empty() {
                            // No live facts — skip retract.
                            continue;
                        }
                        let pick = idx % live.len();
                        let fid = live.remove(pick);
                        engine.retract(fid).unwrap();
                        // Postcondition: retracted fact must no longer be retrievable.
                        let after = engine.get_fact(fid).unwrap();
                        prop_assert!(
                            after.is_none(),
                            "retracted fact must not be retrievable via get_fact"
                        );
                    }
                    FactOp::GetFact(idx) => {
                        if all_asserted.is_empty() {
                            continue;
                        }
                        let pick = idx % all_asserted.len();
                        let fid = all_asserted[pick];
                        let result = engine.get_fact(fid).unwrap();
                        let is_live = live.contains(&fid);
                        // Invariant: presence in get_fact matches live-set membership.
                        prop_assert_eq!(
                            result.is_some(),
                            is_live,
                            "get_fact liveness mismatch for fact {:?}: shadow says live={}, engine returned {}",
                            fid,
                            is_live,
                            if result.is_some() { "Some" } else { "None" }
                        );
                    }
                }

                // Structural consistency must hold after every operation.
                engine.debug_assert_consistency();
            }

            // Final cross-check: every ID in `live` must be retrievable.
            for &fid in &live {
                prop_assert!(
                    engine.get_fact(fid).unwrap().is_some(),
                    "live fact {:?} must still be retrievable at end of sequence",
                    fid
                );
            }
            // Every retracted ID (in all_asserted but not live) must be absent.
            for &fid in &all_asserted {
                if !live.contains(&fid) {
                    prop_assert!(
                        engine.get_fact(fid).unwrap().is_none(),
                        "retracted fact {:?} must not be retrievable at end of sequence",
                        fid
                    );
                }
            }
        }

        /// Property: assert N facts then retract them all in arbitrary order;
        /// the user-visible fact count must return to zero.
        ///
        /// Invariants:
        /// - After retracting every asserted fact, `facts().count() == 0`.
        /// - `agenda_len() == 0` (no pending activations).
        /// - Structural consistency holds after the final retraction.
        #[test]
        fn assert_retract_idempotent_cleanup(
            n in 0usize..20,
            shuffle in proptest::collection::vec(any::<usize>(), 0..20),
        ) {
            let mut engine = Engine::new(EngineConfig::default());
            engine.set_fact_duplication(true);

            // Assert N ordered facts and collect their IDs.
            let mut live: Vec<FactHandle> = (0..n)
                .map(|i| {
                    let relation = if i % 2 == 0 { "even" } else { "odd" };
                    engine.assert_ordered(relation, ()).unwrap()
                })
                .collect();

            // Retract them in the order prescribed by the `shuffle` indices
            // (clamped to the shrinking live list).
            let mut shuffle_iter = shuffle.into_iter();
            while !live.is_empty() {
                let pick = shuffle_iter.next().unwrap_or(0) % live.len();
                let fid = live.remove(pick);
                engine.retract(fid).unwrap();
            }

            // Invariant: no user-visible facts remain.
            let remaining = engine.facts().unwrap().count();
            prop_assert_eq!(
                remaining,
                0,
                "all facts retracted but {} user-visible facts remain",
                remaining
            );
            // Invariant: agenda is empty (no rules loaded, so trivially satisfied,
            // but the check still exercises agenda_len consistency).
            prop_assert_eq!(
                engine.agenda_len(),
                0,
                "agenda must be empty after retracting all facts with no rules loaded"
            );

            engine.debug_assert_consistency();
        }

        /// Property: sequences of push_focus / set_focus keep get_focus consistent.
        ///
        /// Invariants:
        /// - After set_focus(name), get_focus() == Some(name).
        /// - After push_focus(name), get_focus() == Some(name) (it's on top).
        /// - Structural consistency holds after every focus operation.
        #[test]
        fn focus_stack_operations(
            ops in proptest::collection::vec(
                prop_oneof![
                    // 0 = push MAIN, 1 = push SENSOR, 2 = push DATA
                    (0usize..3usize).prop_map(|i| (false, i)),
                    // set_focus
                    (0usize..3usize).prop_map(|i| (true, i)),
                ],
                1..30,
            )
        ) {
            let mut engine = Engine::new(EngineConfig::default());

            // Register two extra modules so we have a pool of three
            // (MAIN is always present).
            engine.load_str("(defmodule SENSOR)").unwrap();
            engine.load_str("(defmodule DATA)").unwrap();

            let module_names = ["MAIN", "SENSOR", "DATA"];

            for (is_set, idx) in &ops {
                let name = module_names[idx % module_names.len()];
                if *is_set {
                    engine.set_focus(name).unwrap();
                    // Postcondition: set_focus makes `name` the unique focus.
                    prop_assert_eq!(
                        engine.get_focus(),
                        Some(name),
                        "after set_focus({}) get_focus must return Some({})",
                        name, name
                    );
                    // After set_focus, the stack has exactly one element.
                    prop_assert_eq!(
                        engine.get_focus_stack().len(),
                        1,
                        "set_focus must leave stack with exactly 1 element"
                    );
                } else {
                    engine.push_focus(name).unwrap();
                    // Postcondition: push_focus makes `name` the new top.
                    prop_assert_eq!(
                        engine.get_focus(),
                        Some(name),
                        "after push_focus({}) get_focus must return Some({})",
                        name, name
                    );
                    // Stack must be non-empty.
                    prop_assert!(
                        !engine.get_focus_stack().is_empty(),
                        "focus stack must be non-empty after push_focus"
                    );
                }

                engine.debug_assert_consistency();
            }
        }

        /// Property: halt/reset sequences keep the halted flag and consistency invariant.
        ///
        /// Invariants:
        /// - `halt()` always sets `is_halted()` to true.
        /// - `reset()` always clears `is_halted()` to false.
        /// - After reset, agenda is empty and fact count is 0 (no deffacts loaded).
        /// - Structural consistency holds after every state transition.
        #[test]
        fn halt_reset_state_machine(
            ops in proptest::collection::vec(
                prop_oneof![
                    Just(0u8), // halt
                    Just(1u8), // reset
                    Just(2u8), // step (no-op on empty agenda)
                ],
                1..40,
            )
        ) {
            let mut engine = Engine::new(EngineConfig::default());
            let mut expected_halted = false;

            for op in &ops {
                match op {
                    0 => {
                        // halt: sets the flag unconditionally.
                        engine.halt();
                        expected_halted = true;
                        prop_assert!(
                            engine.is_halted(),
                            "after halt(), is_halted() must be true"
                        );
                    }
                    1 => {
                        // reset: clears the flag and runtime state.
                        engine.reset().unwrap();
                        expected_halted = false;
                        prop_assert!(
                            !engine.is_halted(),
                            "after reset(), is_halted() must be false"
                        );
                        // Invariant: reset leaves an empty agenda and no user facts.
                        prop_assert_eq!(
                            engine.agenda_len(),
                            0,
                            "agenda must be empty after reset with no rules/deffacts"
                        );
                        prop_assert_eq!(
                            engine.facts().unwrap().count(),
                            0,
                            "fact count must be 0 after reset with no deffacts"
                        );
                    }
                    _ => {
                        // step on empty agenda returns None.
                        let result = engine.step().unwrap();
                        prop_assert!(
                            result.is_none(),
                            "step on empty agenda must return None"
                        );
                        // step() does not affect the halted flag.
                        prop_assert_eq!(
                            engine.is_halted(),
                            expected_halted,
                            "step must not alter the halted flag"
                        );
                    }
                }

                engine.debug_assert_consistency();
            }
        }

        /// Property: clear() removes all facts and empties the input buffer.
        ///
        /// Invariants:
        /// - After clear(), `facts().count() == 0`.
        /// - After clear(), `agenda_len() == 0`.
        /// - After clear(), `is_halted() == false`.
        /// - After clear(), input_buffer is empty (clear resets I/O state).
        /// - Structural consistency holds after clear.
        #[test]
        fn clear_resets_all_state(
            n_facts in 0usize..15,
            n_inputs in 0usize..10,
        ) {
            let mut engine = Engine::new(EngineConfig::default());

            // Assert some facts.
            for i in 0..n_facts {
                let relation = if i % 2 == 0 { "alpha" } else { "beta" };
                engine.assert_ordered(relation, ()).unwrap();
            }
            // Push some input lines.
            for i in 0..n_inputs {
                engine.push_input(&format!("line{i}"));
            }
            // Set halt flag.
            engine.halt();

            engine.clear();

            // Invariants after clear:
            prop_assert_eq!(
                engine.facts().unwrap().count(),
                0,
                "clear must remove all facts"
            );
            prop_assert_eq!(
                engine.agenda_len(),
                0,
                "clear must empty the agenda"
            );
            prop_assert!(
                !engine.is_halted(),
                "clear must reset the halted flag"
            );
            // Input buffer must be empty — push a sentinel then verify buffer
            // holds exactly one item (the sentinel), not any stale lines.
            engine.push_input("sentinel");
            prop_assert_eq!(
                engine.input_buffer.len(),
                1,
                "after clear, input buffer must contain only the sentinel (1 item)"
            );

            engine.debug_assert_consistency();
        }
    }
}

#[cfg(test)]
mod initial_fact_contract_tests {
    use super::*;

    #[test]
    fn initial_fact_host_visibility_and_retraction_are_consistent() {
        let mut engine =
            Engine::with_rules("(defrule explicit (initial-fact) =>) (defrule empty =>)").unwrap();
        let id = engine.host.export(engine.initial_fact_id.unwrap());
        assert!(engine.get_fact(id).unwrap().is_none());
        assert!(engine.find_facts("initial-fact").unwrap().is_empty());
        assert_eq!(engine.facts().unwrap().count(), 0);
        assert!(matches!(
            engine.get_fact_slot_by_name(id, "x"),
            Err(EngineError::FactNotFound(_))
        ));
        assert!(matches!(
            engine.retract(id),
            Err(EngineError::ProtectedInitialFact)
        ));
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
        engine.reset().unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
        engine.debug_assert_consistency();
        engine.clear();
        engine.debug_assert_consistency();
        engine.load_str("(defrule empty =>)").unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    }

    #[test]
    fn initial_fact_rhs_mutation_is_rejected_without_corrupting_root_state() {
        for action in [
            "(retract ?f)",
            "(modify ?f (slot broken))",
            "(duplicate ?f)",
        ] {
            let mut engine = Engine::with_rules(&format!(
                "(defrule mutate ?f <- (initial-fact) => {action})"
            ))
            .unwrap();
            assert_eq!(
                engine.run(RunLimit::Unlimited).unwrap().halt_reason,
                HaltReason::ActionError
            );
            assert!(engine
                .action_diagnostics()
                .iter()
                .any(|error| error.to_string().contains("protected")));
            engine.debug_assert_consistency();
            engine.load_str("(defrule empty =>)").unwrap();
            assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn restored_initial_fact_retains_protection_and_root_order() {
        let engine =
            Engine::with_rules("(defrule explicit (initial-fact) =>) (deffacts seed (item 1))")
                .unwrap();
        for &format in crate::serialization::SerializationFormat::ALL {
            let mut restored =
                Engine::deserialize(&engine.serialize(format).unwrap(), format).unwrap();
            let id = restored.host.export(restored.initial_fact_id.unwrap());
            assert!(restored.get_fact(id).unwrap().is_none());
            assert!(matches!(
                restored.retract(id),
                Err(EngineError::ProtectedInitialFact)
            ));
            restored.reset().unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            restored.debug_assert_consistency();
        }
    }
}
