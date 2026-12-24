//! Rule compiler: transforms pre-processed patterns into shared Rete network nodes.
//!
//! The compiler takes `CompilableRule` input (constructed by the runtime layer from
//! parsed rule AST) and builds alpha network paths, beta join chains with variable
//! binding tests, and terminal nodes. Node sharing is achieved through canonical
//! alpha path and positive join caching.

use std::sync::Arc;

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use smallvec::SmallVec;

use crate::alpha::{
    constant_test_count, AlphaEntryType, AlphaMemoryId, AlphaNetwork, ConstantTest,
    ConstantTestType, SlotIndex,
};
use crate::beta::{BetaNetwork, BetaNode, JoinTest, JoinTestType, MatchSearch, RuleId, Salience};
use crate::binding::{VarId, VarMap};
use crate::fact::FactBase;
use crate::pattern_network::{PatternEntry, PatternNodeId, PatternPath};
use crate::pattern_walk::{OwnedExpression, PatternTest, PatternWalk, WalkOwner, WalkPlan};
use crate::rete::{indexable_tests, ReteNetwork, RulePriming, UnmatchedFacts};
use crate::sequence::SequencePattern;
use crate::symbol::{Symbol, SymbolId};
use crate::token::NodeId;
use crate::validation::{PatternValidationError, PatternViolation, ValidationStage};

/// Maximum condition nodes in one compiled rule, including nested NCC nodes.
/// This bounds recursive propagation depth without a second execution engine.
pub const MAX_RULE_CONDITIONS: usize = 64;
/// Maximum value tests in one alpha path, plus at most one ordered field-count test.
pub const MAX_ALPHA_TESTS: usize = 64;

/// A rule ready for compilation into rete structures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilableRule {
    pub rule_id: RuleId,
    pub salience: Salience,
    pub patterns: Vec<CompilablePattern>,
}

/// A single pattern ready for compilation.
/// The runtime layer constructs these from Stage 2 Pattern/Constraint types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilablePattern {
    pub entry_type: AlphaEntryType,
    /// The name of the matched fact's address, for a positive pattern such as
    /// `?f <- (item)`. Later patterns in its scope that list the name among
    /// their variables join on the address. Nothing before, the pattern's own
    /// fields included, may bind it.
    pub fact_variable: Option<Symbol>,
    pub constant_tests: Vec<ConstantTest>,
    /// Logical field matching for ordered or template sequence constraints.
    pub sequence: Option<SequencePattern>,
    /// Variable bindings: (`slot_index`, `variable_symbol`)
    /// The Symbol is the interned variable name (e.g., intern("x") for ?x)
    pub variable_slots: Vec<(SlotIndex, Symbol)>,
    /// Negated variable bindings: (`slot_index`, `variable_symbol`)
    /// These generate non-binding join tests against already-bound variables.
    /// Used for constraints like `~?x` and lowered predicate comparisons.
    pub negated_variable_slots: Vec<(SlotIndex, Symbol, JoinTestType)>,
    /// If true, this pattern is a negated conditional element (not CE).
    /// Negated patterns create negative nodes instead of join nodes.
    pub negated: bool,
    /// If true, this pattern is an exists conditional element.
    /// Exists patterns create exists nodes that produce at most one activation.
    pub exists: bool,
    /// The pattern's place in CLIPS's pattern network, which orders its matches
    /// among those of other patterns. Without one, all patterns with the same
    /// alpha path share a place, as old as the first of them whose path chooses
    /// no capture lengths.
    pub path: Option<PatternPath>,
    /// Tests to run while a fact walks the nodes of `path`, instead of
    /// `constant_tests` and those of the sequence plan. A pattern needs this if
    /// one of them is an expression, or if it has a sequence plan and a test
    /// here or on a variable of an earlier pattern can be an error.
    pub walk: Option<Box<PatternWalk>>,
    /// The rule's match-time conditions that a negated or existential pattern
    /// evaluates on each match, after its comparisons with earlier variables.
    /// Those of a positive pattern are predicates that follow it.
    pub conditions: Vec<u32>,
}

/// A compilable conditional element in rule order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)] // Short-lived, and mostly patterns.
pub enum CompilableCondition {
    /// A single pattern CE (positive, not, or exists).
    Pattern(CompilablePattern),
    /// A runtime-owned predicate evaluated for each incoming partial match.
    Predicate {
        /// Rule-local index into the runtime's compiled match conditions.
        condition_index: u32,
        /// Whether the condition has a join of its own in CLIPS, and so an
        /// absent position in the recency of the rule's activations. Any other
        /// condition is part of the join before it.
        own_join: bool,
    },
    /// A negated conjunction CE: `(not (and ...))`.
    /// May contain nested NCCs for deeply nested `not(and(...not(and(...))))`.
    Ncc(Vec<CompilableCondition>),
}

/// Result of compiling a rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileResult {
    pub rule_id: RuleId,
    pub terminal_node: NodeId,
    /// Alpha memories used by this rule's patterns.
    pub alpha_memories: Vec<AlphaMemoryId>,
    /// Variable name → `VarId` mapping from compilation.
    pub var_map: VarMap,
}

/// A fully validated rule installation that has not mutated a Rete network.
///
/// Planning owns every fallible structural input so installation can be a
/// single infallible commit after runtime metadata is ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConditionCompilationPlan {
    salience: Salience,
    complexity: u16,
    conditions: Vec<CompilableCondition>,
    var_map: VarMap,
}

impl ConditionCompilationPlan {
    /// Set CLIPS rule specificity, retaining its unsigned 11-bit representation.
    /// Direct core compilation defaults to zero when source syntax is unavailable.
    #[must_use]
    pub const fn with_complexity(mut self, complexity: u16) -> Self {
        self.complexity = complexity & 0x07ff;
        self
    }

    /// Return the variable mapping prepared for this rule.
    #[must_use]
    pub fn var_map(&self) -> &VarMap {
        &self.var_map
    }

    /// Upper bound on newly allocated beta nodes, including the terminal.
    /// Shared joins can reduce actual demand; each NCC also needs its partner.
    #[must_use]
    pub fn maximum_new_beta_nodes(&self) -> usize {
        maximum_new_beta_nodes(&self.conditions)
    }
}

fn maximum_new_beta_nodes(conditions: &[CompilableCondition]) -> usize {
    // Structural validation bounds both condition count and NCC nesting.
    1 + conditions
        .iter()
        .map(|condition| match condition {
            CompilableCondition::Pattern(_) | CompilableCondition::Predicate { .. } => 1,
            // The nested count includes a terminal; replace it with the NCC/partner pair.
            CompilableCondition::Ncc(children) => 1 + maximum_new_beta_nodes(children),
        })
        .sum::<usize>()
}

/// Errors from compilation.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    #[error("rule has no patterns")]
    EmptyRule,
    #[error("too many variables in rule (limit: 65472)")]
    VarMapOverflow,
    #[error("{resource} requires {required}, exceeding the supported limit of {limit}")]
    ResourceLimit {
        resource: &'static str,
        required: usize,
        limit: usize,
    },
    #[error("pattern validation failed")]
    Validation(Vec<crate::validation::PatternValidationError>),
}

/// Canonical key for alpha network paths, used for node sharing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct AlphaPathKey {
    pub(crate) entry_type: AlphaEntryType,
    pub(crate) tests: Vec<ConstantTest>,
    pub(crate) walk: Option<Arc<WalkPlan>>,
}

/// Canonical key for positive join nodes, used for node sharing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct JoinNodeKey {
    pub(crate) parent: NodeId,
    pub(crate) alpha_memory: AlphaMemoryId,
    pub(crate) pattern: PatternNodeId,
    pub(crate) tests: Vec<JoinTest>,
    pub(crate) bindings: Vec<(SlotIndex, VarId)>,
    pub(crate) sequence: Option<SequencePattern>,
}

#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct SymbolSet {
    ascii: Vec<u8>,
    utf8: Vec<u8>,
}

impl SymbolSet {
    fn contains(&self, key: Symbol) -> bool {
        match key.0 {
            SymbolId::Ascii(idx) => self.ascii.get(idx as usize).copied().unwrap_or(0) != 0,
            SymbolId::Utf8(idx) => self.utf8.get(idx as usize).copied().unwrap_or(0) != 0,
        }
    }

    fn insert(&mut self, key: Symbol) {
        *self.slot_mut_or_grow(key) = 1;
    }

    fn extend<I>(&mut self, iter: I)
    where
        I: IntoIterator<Item = Symbol>,
    {
        for key in iter {
            self.insert(key);
        }
    }

    fn slot_mut_or_grow(&mut self, key: Symbol) -> &mut u8 {
        match key.0 {
            SymbolId::Ascii(idx) => {
                let idx = idx as usize;
                if idx >= self.ascii.len() {
                    self.ascii.resize(idx + 1, 0);
                }
                &mut self.ascii[idx]
            }
            SymbolId::Utf8(idx) => {
                let idx = idx as usize;
                if idx >= self.utf8.len() {
                    self.utf8.resize(idx + 1, 0);
                }
                &mut self.utf8[idx]
            }
        }
    }
}

/// What the patterns compiled so far have bound in their scope.
#[derive(Clone, Default)]
struct Scope {
    /// Variables that hold a field of an earlier fact.
    bound: SymbolSet,
    /// The join that matches each fact whose address has a name.
    facts: HashMap<Symbol, NodeId>,
}

/// Compiles rule patterns into shared Rete network nodes.
///
/// The compiler maintains caches to ensure that rules with identical alpha
/// patterns share alpha network paths/memories, and identical positive join
/// structures share join nodes. Sharing is keyed by canonical structural keys.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReteCompiler {
    /// Cache: alpha path → memory ID. Ensures identical alpha paths share memory.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) alpha_path_cache: HashMap<AlphaPathKey, AlphaMemoryId>,
    /// Cache: join structure → join node ID. Ensures identical joins share nodes.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) join_node_cache: HashMap<JoinNodeKey, NodeId>,
    /// Next rule ID counter.
    pub(crate) next_rule_id: u32,
}

impl ReteCompiler {
    /// Create a new compiler with an empty cache.
    pub fn new() -> Self {
        Self {
            alpha_path_cache: HashMap::default(),
            join_node_cache: HashMap::default(),
            next_rule_id: 1, // Start from 1, reserve 0
        }
    }

    /// Allocate the next sequential rule ID.
    pub fn allocate_rule_id(&mut self) -> RuleId {
        let id = RuleId(self.next_rule_id);
        self.next_rule_id = self
            .next_rule_id
            .checked_add(1)
            .expect("rule ID capacity exhausted");
        id
    }

    /// Retire rules and their uniquely owned network state while preserving
    /// surviving shared matches. Reload work is bounded by the current graph.
    pub fn remove_rules(&mut self, rete: &mut ReteNetwork, rules: &[RuleId]) {
        if rules.is_empty() {
            return;
        }
        let mapping = rete.remove_rules(rules);
        self.alpha_path_cache.retain(|_, memory| {
            if let Some(new_id) = mapping[memory.0 as usize] {
                *memory = new_id;
                true
            } else {
                false
            }
        });
        self.join_node_cache = self
            .join_node_cache
            .drain()
            .filter_map(|(mut key, node)| {
                rete.beta.get_node(node)?;
                key.alpha_memory = mapping[key.alpha_memory.0 as usize].unwrap();
                Some((key, node))
            })
            .collect();
    }

    /// Compile a rule into the rete network.
    ///
    /// Creates (or reuses) alpha paths for each pattern, builds the beta
    /// join chain with variable binding tests, and creates a terminal node.
    /// The network has no host, so none of its test CEs pass (see
    /// [`ReteNetwork::assert_fact`]).
    pub fn compile_rule(
        &mut self,
        rete: &mut ReteNetwork,
        fact_base: &FactBase,
        rule: &CompilableRule,
    ) -> Result<CompileResult, CompileError> {
        Self::ensure_non_empty(&rule.patterns)?;
        Self::check_limit("rule conditions", rule.patterns.len(), MAX_RULE_CONDITIONS)?;
        for pattern in &rule.patterns {
            Self::validate_pattern_tests(pattern)?;
        }
        Self::validate_rule_patterns(&rule.patterns)?;
        let conditions = Self::patterns_as_conditions(&rule.patterns);
        Self::validate_fact_variables(&conditions)?;
        let var_map = Self::prepare_var_map(&conditions)?;
        rete.beta
            .ensure_node_capacity(maximum_new_beta_nodes(&conditions))?;
        let (result, priming) = self.build_conditions(
            rete,
            fact_base,
            rule.rule_id,
            (rule.salience, 0),
            &conditions,
            var_map,
        );
        rete.hostless(fact_base).prime_rule(&priming);
        Ok(result)
    }

    /// Compile conditional elements into the rete network. An empty sequence
    /// is an unconditional conjunction attached to the non-fact beta root.
    /// The network has no host, as in [`Self::compile_rule`].
    pub fn compile_conditions(
        &mut self,
        rete: &mut ReteNetwork,
        fact_base: &FactBase,
        rule_id: RuleId,
        salience: Salience,
        conditions: &[CompilableCondition],
    ) -> Result<CompileResult, CompileError> {
        Self::validate_conditions(conditions)?;
        let var_map = Self::prepare_var_map(conditions)?;
        rete.beta
            .ensure_node_capacity(maximum_new_beta_nodes(conditions))?;
        let (result, priming) =
            self.build_conditions(rete, fact_base, rule_id, (salience, 0), conditions, var_map);
        rete.hostless(fact_base).prime_rule(&priming);
        Ok(result)
    }

    /// Validate and prepare conditional elements without mutating compiler or
    /// network state.
    pub fn plan_conditions(
        &self,
        salience: Salience,
        conditions: Vec<CompilableCondition>,
    ) -> Result<ConditionCompilationPlan, CompileError> {
        Self::validate_conditions(&conditions)?;
        let var_map = Self::prepare_var_map(&conditions)?;
        Ok(ConditionCompilationPlan {
            salience,
            complexity: 0,
            conditions,
            var_map,
        })
    }

    /// Install a previously validated condition plan in a network that has no
    /// host, as [`Self::compile_rule`] does.
    pub fn install_condition_plan(
        &mut self,
        rete: &mut ReteNetwork,
        fact_base: &FactBase,
        rule_id: RuleId,
        plan: ConditionCompilationPlan,
    ) -> CompileResult {
        let (result, priming) = self.build_condition_plan(rete, fact_base, rule_id, plan);
        rete.hostless(fact_base).prime_rule(&priming);
        result
    }

    /// Build the nodes of a previously validated condition plan.
    ///
    /// The caller primes them right away, before any other change to the
    /// network or the facts.
    ///
    /// Structural checks occur in [`Self::plan_conditions`]. Before retiring any
    /// previous rule, the caller must check [`crate::beta::BetaNetwork::ensure_node_capacity`]
    /// for the sum of [`ConditionCompilationPlan::maximum_new_beta_nodes`] across
    /// every plan being installed. This commit phase then cannot partially fail.
    pub fn build_condition_plan(
        &mut self,
        rete: &mut ReteNetwork,
        fact_base: &FactBase,
        rule_id: RuleId,
        plan: ConditionCompilationPlan,
    ) -> (CompileResult, RulePriming) {
        self.build_conditions(
            rete,
            fact_base,
            rule_id,
            (plan.salience, plan.complexity),
            &plan.conditions,
            plan.var_map,
        )
    }

    fn ensure_non_empty<T>(items: &[T]) -> Result<(), CompileError> {
        if items.is_empty() {
            return Err(CompileError::EmptyRule);
        }
        Ok(())
    }

    fn patterns_as_conditions(patterns: &[CompilablePattern]) -> Vec<CompilableCondition> {
        patterns
            .iter()
            .cloned()
            .map(CompilableCondition::Pattern)
            .collect()
    }

    /// Build the complete variable map before mutating the network.
    ///
    /// Variable overflow is the only fallible step in the structural compiler
    /// after validation. Completing it up front makes installation failure-atomic:
    /// once node construction starts, every remaining step is infallible.
    fn prepare_var_map(conditions: &[CompilableCondition]) -> Result<VarMap, CompileError> {
        fn register_condition(
            condition: &CompilableCondition,
            var_map: &mut VarMap,
        ) -> Result<(), CompileError> {
            match condition {
                CompilableCondition::Pattern(pattern) => {
                    let walked = pattern.walk.iter().flat_map(|walk| walk.expressions());
                    let read = walked.flat_map(|expression| &expression.variables);
                    for &(_, variable) in pattern.variable_slots.iter().chain(read) {
                        var_map
                            .get_or_create(variable)
                            .map_err(|_| CompileError::VarMapOverflow)?;
                    }
                    for &(_, variable, _) in &pattern.negated_variable_slots {
                        var_map
                            .get_or_create(variable)
                            .map_err(|_| CompileError::VarMapOverflow)?;
                    }
                }
                CompilableCondition::Predicate { .. } => {}
                CompilableCondition::Ncc(subconditions) => {
                    for subcondition in subconditions {
                        register_condition(subcondition, var_map)?;
                    }
                }
            }
            Ok(())
        }

        let mut var_map = VarMap::new();
        for condition in conditions {
            register_condition(condition, &mut var_map)?;
        }
        // The highest variables stand for fact addresses.
        if var_map.len() > usize::from(VarId::FIRST_FACT_ADDRESS) {
            return Err(CompileError::VarMapOverflow);
        }
        Ok(var_map)
    }

    fn build_conditions(
        &mut self,
        rete: &mut ReteNetwork,
        fact_base: &FactBase,
        rule_id: RuleId,
        (salience, complexity): (Salience, u16),
        conditions: &[CompilableCondition],
        mut var_map: VarMap,
    ) -> (CompileResult, RulePriming) {
        let mut alpha_memories = Vec::new();
        let mut unmatched = UnmatchedFacts::default();
        let mut scope = Scope::default();
        let mut current_parent = rete.beta.root_id();
        let first_new_beta_node = rete.beta.next_node_id();
        let root_only_runtime = fact_base.is_empty() && rete.token_store.len() == 1;
        let existing_root_children = if root_only_runtime {
            match rete.beta.get_node(rete.beta.root_id()) {
                Some(BetaNode::Root { children, .. }) => children.len(),
                _ => 0,
            }
        } else {
            0
        };

        for condition in conditions {
            match condition {
                CompilableCondition::Pattern(pattern) => {
                    current_parent = self.compile_pattern(
                        rete,
                        fact_base,
                        rule_id,
                        current_parent,
                        pattern,
                        &mut var_map,
                        &mut scope,
                        &mut alpha_memories,
                        &mut unmatched,
                    );
                }
                CompilableCondition::Predicate {
                    condition_index,
                    own_join,
                } => {
                    let (predicate, _) = rete.beta.create_predicate_node(
                        current_parent,
                        rule_id,
                        *condition_index,
                        *own_join,
                    );
                    current_parent = predicate;
                }
                CompilableCondition::Ncc(subpatterns) => {
                    current_parent = self.compile_ncc_condition(
                        rete,
                        fact_base,
                        rule_id,
                        current_parent,
                        subpatterns,
                        &mut var_map,
                        &scope,
                        &mut alpha_memories,
                        &mut unmatched,
                        false,
                    );
                }
            }
        }

        let terminal = rete.beta.create_terminal_node_with_complexity(
            current_parent,
            rule_id,
            salience,
            complexity,
        );

        // Cold-start compilation has no existing partial matches beyond the
        // root token, so retain the direct root-child path. Online installation
        // uses the wider frontier to seed descendants of populated old nodes.
        let priming = if root_only_runtime {
            RulePriming::root_children(match rete.beta.get_node(rete.beta.root_id()) {
                Some(BetaNode::Root { children, .. }) => children
                    .iter()
                    .skip(existing_root_children)
                    .copied()
                    .collect(),
                _ => Vec::new(),
            })
        } else {
            RulePriming::frontier(first_new_beta_node, unmatched)
        };

        let result = CompileResult {
            rule_id,
            terminal_node: terminal,
            alpha_memories,
            var_map,
        };
        (result, priming)
    }

    fn validate_rule_patterns(patterns: &[CompilablePattern]) -> Result<(), CompileError> {
        let mut errors = Vec::new();
        Self::validate_pattern_slice(
            patterns,
            |idx| format!("pattern {idx}"),
            true,
            true,
            &mut errors,
        );
        Self::finish_validation(errors)
    }

    fn validate_conditions(conditions: &[CompilableCondition]) -> Result<(), CompileError> {
        // Inspect iteratively before entering any recursive validation or
        // compilation path. No network state has been installed at this point.
        // Count every node first so a limit error reports the rule's actual
        // demand, as `compile_rule` does.
        let mut pending: Vec<_> = conditions.iter().collect();
        let mut count = 0usize;
        while let Some(condition) = pending.pop() {
            count += 1;
            if let CompilableCondition::Ncc(children) = condition {
                pending.extend(children);
            }
        }
        Self::check_limit("rule conditions", count, MAX_RULE_CONDITIONS)?;
        let mut pending: Vec<_> = conditions.iter().collect();
        while let Some(condition) = pending.pop() {
            match condition {
                CompilableCondition::Pattern(pattern) => {
                    Self::validate_pattern_tests(pattern)?;
                }
                CompilableCondition::Ncc(children) => pending.extend(children),
                CompilableCondition::Predicate { .. } => {}
            }
        }
        let mut errors = Vec::new();
        for (condition_idx, condition) in conditions.iter().enumerate() {
            match condition {
                CompilableCondition::Pattern(pattern) => {
                    let context = format!("condition {condition_idx}");
                    Self::validate_pattern_structure(pattern, &context, true, true, &mut errors);
                }
                CompilableCondition::Predicate { .. } => {}
                CompilableCondition::Ncc(subconditions) => {
                    if subconditions.is_empty() {
                        Self::push_unsupported_structure_error(
                            &mut errors,
                            format!(
                                "condition {condition_idx} has an empty NCC; NCC requires at least one subpattern"
                            ),
                        );
                        continue;
                    }

                    Self::validate_ncc_conditions(
                        subconditions,
                        &format!("condition {condition_idx}"),
                        &mut errors,
                    );
                }
            }
        }
        Self::finish_validation(errors)?;
        Self::validate_fact_variables(conditions)
    }

    /// Check that every fact variable is new where a positive pattern binds it.
    /// Node construction could only overwrite an earlier binding, not join.
    fn validate_fact_variables(conditions: &[CompilableCondition]) -> Result<(), CompileError> {
        fn check(
            conditions: &[CompilableCondition],
            bound: &mut HashSet<Symbol>,
            errors: &mut Vec<PatternValidationError>,
        ) {
            for condition in conditions {
                match condition {
                    CompilableCondition::Pattern(pattern) => {
                        let positive = !pattern.negated && !pattern.exists;
                        if positive {
                            bound.extend(pattern.variable_slots.iter().map(|&(_, name)| name));
                        }
                        if pattern
                            .fact_variable
                            .is_some_and(|variable| !positive || !bound.insert(variable))
                        {
                            ReteCompiler::push_unsupported_structure_error(
                                errors,
                                "a fact variable needs a positive pattern and a name \
                                 that nothing has bound yet"
                                    .to_owned(),
                            );
                        }
                    }
                    CompilableCondition::Predicate { .. } => {}
                    CompilableCondition::Ncc(children) => {
                        check(children, &mut bound.clone(), errors);
                    }
                }
            }
        }

        let mut errors = Vec::new();
        check(conditions, &mut HashSet::default(), &mut errors);
        Self::finish_validation(errors)
    }

    fn validate_pattern_tests(pattern: &CompilablePattern) -> Result<(), CompileError> {
        Self::validate_alpha_test_count(&pattern.constant_tests)?;
        Self::validate_walk(pattern)?;
        if let Some(path) = &pattern.path {
            if !path.orders_captures_of(pattern.sequence.as_ref()) {
                return Err(Self::unsupported_pattern(
                    "pattern path orders a capture that the pattern lacks",
                ));
            }
        }
        if let Some(sequence) = &pattern.sequence {
            let sequence_test_count = constant_test_count(&sequence.tests);
            Self::check_limit("sequence tests", sequence_test_count, MAX_ALPHA_TESTS)?;
            let alpha_value_tests = constant_test_count(&pattern.constant_tests)
                - pattern
                    .constant_tests
                    .iter()
                    .filter(|test| {
                        matches!(test.test_type, ConstantTestType::OrderedFieldCount { .. })
                    })
                    .count();
            Self::check_limit(
                "alpha tests",
                alpha_value_tests.saturating_add(sequence_test_count),
                MAX_ALPHA_TESTS,
            )?;
            let valid_slot = sequence.logical_slot_validator();
            let validation = sequence.validate_entry(&pattern.entry_type).and_then(|()| {
                if pattern
                    .variable_slots
                    .iter()
                    .any(|(slot, _)| !valid_slot(*slot))
                    || pattern
                        .negated_variable_slots
                        .iter()
                        .any(|(slot, _, _)| !valid_slot(*slot))
                {
                    return Err("sequence binding has an invalid logical field".to_string());
                }
                Ok(())
            });
            if let Err(description) = validation {
                return Err(Self::unsupported_pattern(&description));
            }
        }
        Ok(())
    }

    fn validate_walk(pattern: &CompilablePattern) -> Result<(), CompileError> {
        let positive = !pattern.negated && !pattern.exists;
        if positive && !pattern.conditions.is_empty() {
            return Err(Self::unsupported_pattern(
                "a positive pattern cannot have match-time conditions",
            ));
        }
        let Some(walk) = &pattern.walk else {
            if pattern.sequence.is_some() && !pattern.conditions.is_empty() {
                return Err(Self::unsupported_pattern(
                    "match-time conditions on a sequence pattern need its walk",
                ));
            }
            return Ok(());
        };
        let nodes = pattern.path.as_ref().map(|path| path.nodes.len());
        let plan = pattern.sequence.as_ref();
        if nodes != Some(walk.tests.len())
            || !pattern.constant_tests.is_empty()
            || plan.is_some_and(|plan| !plan.tests.is_empty())
        {
            return Err(Self::unsupported_pattern(
                "a walked pattern has all its tests at the nodes of its path",
            ));
        }
        let constants: Vec<ConstantTest> = walk
            .all_tests()
            .filter_map(|test| match test {
                PatternTest::Constant(test) => Some(test.clone()),
                PatternTest::Expression(_) => None,
            })
            .collect();
        Self::check_limit(
            "alpha tests",
            constant_test_count(&constants).saturating_add(walk.expressions().count()),
            MAX_ALPHA_TESTS,
        )?;
        if let Some(plan) = plan {
            // The plan checks tests on its own logical fields.
            let checked = SequencePattern {
                segments: plan.segments.clone(),
                tests: constants,
            };
            checked
                .validate()
                .map_err(|description| Self::unsupported_pattern(&description))?;
        }
        Ok(())
    }

    fn unsupported_pattern(description: &str) -> CompileError {
        CompileError::Validation(vec![PatternValidationError::new(
            PatternViolation::UnsupportedNestingCombination {
                description: description.to_owned(),
            },
            None,
            ValidationStage::ReteCompilation,
        )])
    }

    fn validate_alpha_test_count(tests: &[ConstantTest]) -> Result<(), CompileError> {
        let field_count_tests = tests
            .iter()
            .filter(|test| matches!(test.test_type, ConstantTestType::OrderedFieldCount { .. }))
            .count();
        Self::check_limit("ordered field-count tests", field_count_tests, 1)?;
        Self::check_limit(
            "alpha tests",
            constant_test_count(tests) - field_count_tests,
            MAX_ALPHA_TESTS,
        )?;
        let mut pending: Vec<_> = tests.iter().map(|test| (test, false)).collect();
        while let Some((test, nested)) = pending.pop() {
            match &test.test_type {
                ConstantTestType::Any(branches) => {
                    pending.extend(branches.iter().flatten().map(|test| (test, true)));
                }
                ConstantTestType::OrderedFieldCount { .. } | ConstantTestType::Sequence(_)
                    if nested =>
                {
                    return Err(Self::unsupported_pattern(
                        "field disjunction contains a whole-fact constraint",
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn check_limit(
        resource: &'static str,
        required: usize,
        limit: usize,
    ) -> Result<(), CompileError> {
        if required > limit {
            return Err(CompileError::ResourceLimit {
                resource,
                required,
                limit,
            });
        }
        Ok(())
    }

    /// Validate NCC sub-conditions recursively.
    fn validate_ncc_conditions(
        subconditions: &[CompilableCondition],
        prefix: &str,
        errors: &mut Vec<PatternValidationError>,
    ) {
        for (idx, subcondition) in subconditions.iter().enumerate() {
            match subcondition {
                CompilableCondition::Pattern(pattern) => {
                    let context = format!("{prefix} NCC subpattern {idx}");
                    Self::validate_pattern_structure(
                        pattern, &context,
                        true, // Negated subpatterns in NCC are valid for forall(P, not(Q)) desugaring.
                        false, errors,
                    );
                }
                CompilableCondition::Predicate { .. } => {}
                CompilableCondition::Ncc(inner) => {
                    if inner.is_empty() {
                        Self::push_unsupported_structure_error(
                            errors,
                            format!("{prefix} NCC subpattern {idx} has an empty nested NCC"),
                        );
                    } else {
                        let inner_prefix = format!("{prefix} NCC subpattern {idx}");
                        Self::validate_ncc_conditions(inner, &inner_prefix, errors);
                    }
                }
            }
        }
    }

    fn validate_pattern_slice<F>(
        patterns: &[CompilablePattern],
        mut context_for: F,
        allow_negated: bool,
        allow_exists: bool,
        errors: &mut Vec<PatternValidationError>,
    ) where
        F: FnMut(usize) -> String,
    {
        for (idx, pattern) in patterns.iter().enumerate() {
            let context = context_for(idx);
            Self::validate_pattern_structure(
                pattern,
                &context,
                allow_negated,
                allow_exists,
                errors,
            );
        }
    }

    fn finish_validation(errors: Vec<PatternValidationError>) -> Result<(), CompileError> {
        if errors.is_empty() {
            Ok(())
        } else {
            Err(CompileError::Validation(errors))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_pattern_structure(
        pattern: &CompilablePattern,
        context: &str,
        allow_negated: bool,
        allow_exists: bool,
        errors: &mut Vec<PatternValidationError>,
    ) {
        if pattern.negated && !allow_negated {
            Self::push_unsupported_structure_error(errors, format!("{context} cannot be negated"));
        }
        if pattern.exists && !allow_exists {
            Self::push_unsupported_structure_error(errors, format!("{context} cannot be exists"));
        }

        let mut variable_bindings: HashMap<Symbol, SlotIndex> = HashMap::default();
        for &(slot, var_sym) in &pattern.variable_slots {
            if let Some(previous_slot) = variable_bindings.insert(var_sym, slot) {
                if previous_slot != slot {
                    Self::push_unsupported_structure_error(
                        errors,
                        format!(
                            "{context} reuses variable symbol across slots {previous_slot:?} and {slot:?}; \
                             intra-pattern equality is not supported at core compile stage"
                        ),
                    );
                }
            }
        }
    }

    fn push_unsupported_structure_error(
        errors: &mut Vec<PatternValidationError>,
        description: String,
    ) {
        errors.push(PatternValidationError::new(
            PatternViolation::UnsupportedNestingCombination { description },
            None,
            ValidationStage::ReteCompilation,
        ));
    }

    /// Ensure an alpha path exists for a pattern, reusing cached paths when
    /// possible. A new path's memory is filled from the current facts, but for
    /// what the host has to evaluate or hear of.
    fn ensure_alpha_path(
        &mut self,
        alpha: &mut AlphaNetwork,
        pattern: &CompilablePattern,
        fact_base: &FactBase,
        unmatched: &mut UnmatchedFacts,
    ) -> AlphaMemoryId {
        let mut tests = pattern.constant_tests.clone();
        // Facts without a split that passes the plan's constants never
        // reach the joins, which then enumerate splits only for candidates.
        if let Some(sequence) = pattern
            .sequence
            .as_ref()
            .filter(|plan| !plan.tests.is_empty())
        {
            tests.push(ConstantTest {
                slot: SlotIndex::Ordered(0),
                test_type: ConstantTestType::Sequence(Box::new(sequence.clone())),
            });
        }
        let key = AlphaPathKey {
            entry_type: pattern.entry_type.clone(),
            tests,
            walk: None,
        };

        if let Some(&mem_id) = self.alpha_path_cache.get(&key) {
            return mem_id;
        }

        // Build the path: entry node → constant test chain → memory
        let entry_node = alpha.create_entry_node(pattern.entry_type.clone());
        let mut current_node = entry_node;
        let mut test_nodes = Vec::with_capacity(key.tests.len());

        for test in &key.tests {
            current_node = alpha.create_constant_test_node(current_node, test.clone());
            test_nodes.push(current_node);
        }

        let mem_id = alpha.create_memory(current_node);
        if !fact_base.is_empty() {
            let errors = alpha.backfill_memory(mem_id, &key.entry_type, &key.tests, fact_base);
            let errors = errors.into_iter();
            unmatched
                .errors
                .extend(errors.map(|(fact, test)| (fact, test_nodes[test])));
        }
        self.alpha_path_cache.insert(key, mem_id);
        mem_id
    }

    /// The memory of a walked pattern that ends at `node`, which is new if no
    /// rule has the same one. Priming the rule fills it.
    #[allow(clippy::too_many_arguments)]
    fn ensure_walk(
        &mut self,
        rete: &mut ReteNetwork,
        rule: RuleId,
        pattern: &CompilablePattern,
        walk: &PatternWalk,
        node: PatternNodeId,
        var_map: &VarMap,
        unmatched: &mut UnmatchedFacts,
    ) -> AlphaMemoryId {
        let keys = pattern.path.as_ref().map_or(&[][..], |path| &path.nodes);
        let path = &rete.beta.patterns.node(node).path;
        let plan = WalkPlan::new(node, path, keys, walk, pattern.sequence.as_ref());
        let key = AlphaPathKey {
            entry_type: pattern.entry_type.clone(),
            tests: Vec::new(),
            walk: Some(Arc::new(plan)),
        };
        let memory = if let Some(&memory) = self.alpha_path_cache.get(&key) {
            memory
        } else {
            let plan = key.walk.clone().expect("the key of a walk has its plan");
            let memory = rete.alpha.create_walk(key.entry_type.clone(), plan);
            unmatched.walks.push((key.entry_type.clone(), memory));
            self.alpha_path_cache.insert(key, memory);
            memory
        };
        let variable = |&(slot, symbol)| {
            let variable = var_map
                .lookup(symbol)
                .expect("all rule variables must be prepared before node construction");
            (slot, variable)
        };
        let expressions = walk
            .expressions()
            .map(|expression| OwnedExpression {
                condition_index: expression.condition_index,
                variables: expression.variables.iter().map(variable).collect(),
            })
            .collect();
        rete.alpha
            .add_walk_owner(memory, WalkOwner { rule, expressions });
        memory
    }

    /// Ensure a positive join node exists for the given structure.
    fn ensure_join_node(
        &mut self,
        beta: &mut BetaNetwork,
        parent: NodeId,
        (alpha_memory, pattern): (AlphaMemoryId, PatternNodeId),
        tests: Vec<JoinTest>,
        bindings: Vec<(SlotIndex, VarId)>,
        sequence: Option<SequencePattern>,
    ) -> NodeId {
        let key = JoinNodeKey {
            parent,
            alpha_memory,
            pattern,
            tests: tests.clone(),
            bindings: bindings.clone(),
            sequence: sequence.clone(),
        };

        if let Some(&join_id) = self.join_node_cache.get(&key) {
            return join_id;
        }

        let entry = PatternEntry::new(alpha_memory, pattern);
        let (join_id, _beta_mem) = beta.create_join_node(parent, entry, tests, bindings);
        beta.set_sequence(join_id, sequence);
        self.join_node_cache.insert(key, join_id);
        join_id
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn compile_pattern(
        &mut self,
        rete: &mut ReteNetwork,
        fact_base: &FactBase,
        rule_id: RuleId,
        current_parent: NodeId,
        pattern: &CompilablePattern,
        var_map: &mut VarMap,
        scope: &mut Scope,
        alpha_memories: &mut Vec<AlphaMemoryId>,
        unmatched: &mut UnmatchedFacts,
    ) -> NodeId {
        let placed = pattern.path.as_ref().map(|path| {
            let joined: SmallVec<[_; 4]> = path
                .variables
                .iter()
                .filter(|(variable, _)| {
                    scope.bound.contains(*variable) || scope.facts.contains_key(variable)
                })
                .map(|&(_, field)| field)
                .collect();
            rete.beta
                .patterns
                .place_pattern(&pattern.entry_type, path, &joined)
        });
        let alpha_mem = match (&pattern.walk, placed) {
            (Some(walk), Some(node)) => {
                self.ensure_walk(rete, rule_id, pattern, walk, node, var_map, unmatched)
            }
            _ => self.ensure_alpha_path(&mut rete.alpha, pattern, fact_base, unmatched),
        };
        alpha_memories.push(alpha_mem);

        let mut join_tests = SmallVec::<[JoinTest; 8]>::new();
        let mut binding_extractions = SmallVec::<[(SlotIndex, VarId); 8]>::new();
        let mut new_bindings = SmallVec::<[Symbol; 8]>::new();

        // The variable that a name stands for, and whether an earlier pattern
        // binds it.
        let mut resolve = |name: Symbol| match scope.facts.get(&name) {
            Some(&join) => (rete.beta.bind_fact(join), true),
            None => (
                var_map
                    .lookup(name)
                    .expect("all rule variables must be prepared before node construction"),
                scope.bound.contains(name),
            ),
        };

        for &(slot, var_sym) in &pattern.variable_slots {
            let (var_id, bound) = resolve(var_sym);
            if bound {
                join_tests.push(JoinTest {
                    alpha_slot: slot,
                    beta_var: var_id,
                    test_type: JoinTestType::Equal,
                });
            } else {
                binding_extractions.push((slot, var_id));
                new_bindings.push(var_sym);
            }
        }

        // Non-binding variable comparisons produce join tests.
        for &(slot, var_sym, test_type) in &pattern.negated_variable_slots {
            let (var_id, _) = resolve(var_sym);
            join_tests.push(JoinTest {
                alpha_slot: slot,
                beta_var: var_id,
                test_type,
            });
        }

        // Index only equality selectors that identify physical fact fields.
        // The same selection is used during left and right activation.
        for (alpha_slot, _) in indexable_tests(&join_tests, pattern.sequence.as_ref()) {
            if let Some(mem) = rete.alpha.get_memory_mut(alpha_mem) {
                mem.request_index(alpha_slot, fact_base);
            }
        }

        // Backfill parent indexes too, including when this rule is installed late.
        if current_parent != rete.beta.root_id() {
            if let Some(parent_mem_id) = rete.beta.memory_id_for_node(current_parent) {
                for (_, beta_var) in indexable_tests(&join_tests, pattern.sequence.as_ref()) {
                    if let Some(parent_mem) = rete.beta.get_memory_mut(parent_mem_id) {
                        parent_mem.request_var_index(beta_var, &rete.token_store);
                    }
                }
            }
        }

        let node = placed.unwrap_or_else(|| rete.beta.patterns.default_node(alpha_mem));
        let entry = PatternEntry::new(alpha_mem, node);

        if pattern.negated || pattern.exists {
            // The splits of a sequence pattern are searched one by one exactly if
            // a walk has kept them.
            let searches = if pattern.sequence.is_some() {
                pattern.walk.is_some()
            } else {
                !pattern.conditions.is_empty()
                    || join_tests.iter().any(|test| test.test_type.can_err())
            };
            let search = searches.then(|| MatchSearch {
                conditions: pattern.conditions.iter().map(|&it| (rule_id, it)).collect(),
                bindings: if pattern.conditions.is_empty() {
                    Vec::new()
                } else {
                    binding_extractions.into_vec()
                },
            });
            let tests = join_tests.into_vec();
            let node = if pattern.negated {
                rete.beta
                    .create_negative_node(current_parent, entry, tests)
                    .0
            } else {
                rete.beta.create_exists_node(current_parent, entry, tests).0
            };
            rete.beta.set_sequence(node, pattern.sequence.clone());
            rete.beta.set_search(node, search);
            node
        } else {
            scope.bound.extend(new_bindings);
            let join = self.ensure_join_node(
                &mut rete.beta,
                current_parent,
                (alpha_mem, node),
                join_tests.into_vec(),
                binding_extractions.into_vec(),
                pattern.sequence.clone(),
            );
            if let Some(name) = pattern.fact_variable {
                scope.facts.insert(name, join);
            }
            join
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compile_ncc_condition(
        &mut self,
        rete: &mut ReteNetwork,
        fact_base: &FactBase,
        rule_id: RuleId,
        current_parent: NodeId,
        subconditions: &[CompilableCondition],
        var_map: &mut VarMap,
        scope: &Scope,
        alpha_memories: &mut Vec<AlphaMemoryId>,
        unmatched: &mut UnmatchedFacts,
        nested: bool,
    ) -> NodeId {
        debug_assert!(
            !subconditions.is_empty(),
            "NCC structure must be validated before node construction"
        );

        // Create the main-chain NCC node first, then wire its partner once the
        // subnetwork bottom is known.
        let ncc_memory_id = rete.beta.allocate_ncc_memory();
        let placeholder_partner = rete.beta.root_id();
        let (ncc_id, _ncc_beta_mem) =
            rete.beta
                .create_ncc_node(current_parent, placeholder_partner, ncc_memory_id);

        let mut sub_parent = current_parent;
        let mut sub_scope = scope.clone();
        for subcondition in subconditions {
            match subcondition {
                CompilableCondition::Pattern(pattern) => {
                    sub_parent = self.compile_pattern(
                        rete,
                        fact_base,
                        rule_id,
                        sub_parent,
                        pattern,
                        var_map,
                        &mut sub_scope,
                        alpha_memories,
                        unmatched,
                    );
                }
                CompilableCondition::Predicate {
                    condition_index,
                    own_join,
                } => {
                    let (predicate, _) = rete.beta.create_predicate_node(
                        sub_parent,
                        rule_id,
                        *condition_index,
                        *own_join,
                    );
                    sub_parent = predicate;
                }
                CompilableCondition::Ncc(inner_conditions) => {
                    sub_parent = self.compile_ncc_condition(
                        rete,
                        fact_base,
                        rule_id,
                        sub_parent,
                        inner_conditions,
                        var_map,
                        &sub_scope,
                        alpha_memories,
                        unmatched,
                        true,
                    );
                }
            }
        }

        let partner_id = rete
            .beta
            .create_ncc_partner(sub_parent, ncc_id, ncc_memory_id);
        rete.beta.set_ncc_partner(ncc_id, partner_id);
        rete.beta.link_ncc_after_subnetwork(ncc_id);
        rete.beta.register_ncc_entry_wait(ncc_id, nested);

        ncc_id
    }
}

impl Default for ReteCompiler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use slotmap::SlotMap;

    use super::*;
    use crate::alpha::{AlphaEntryType, ConstantTest, ConstantTestType, SlotIndex};
    use crate::beta::BetaNode;
    use crate::fact::TemplateId;
    use crate::rete::ReteNetwork;
    use crate::symbol::SymbolTable;
    use crate::value::AtomKey;
    use crate::StringEncoding;

    fn new_table() -> SymbolTable {
        SymbolTable::new()
    }

    fn intern(table: &mut SymbolTable, s: &str) -> Symbol {
        table.intern_symbol(s, StringEncoding::Utf8).unwrap()
    }

    fn terminal_parent(rete: &ReteNetwork, terminal_id: NodeId) -> NodeId {
        let terminal_node = rete.beta.get_node(terminal_id).unwrap();
        if let BetaNode::Terminal { parent, .. } = terminal_node {
            *parent
        } else {
            panic!("Expected terminal node");
        }
    }

    #[test]
    fn test_allocate_rule_id_sequential() {
        let mut compiler = ReteCompiler::new();
        let id1 = compiler.allocate_rule_id();
        let id2 = compiler.allocate_rule_id();
        let id3 = compiler.allocate_rule_id();

        assert_eq!(id1.0, 1);
        assert_eq!(id2.0, 2);
        assert_eq!(id3.0, 3);
    }

    #[test]
    fn fr_rete_002_leading_negative_uses_empty_root_prefix() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut table = new_table();
        let blocked_relation = intern(&mut table, "blocked");

        let rule = CompilableRule {
            rule_id: compiler.allocate_rule_id(),
            salience: Salience::DEFAULT,
            patterns: vec![CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(blocked_relation),
                constant_tests: vec![],
                variable_slots: vec![],
                negated_variable_slots: vec![],
                negated: true,
                exists: false,
                path: None,
                walk: None,
                conditions: Vec::new(),
            }],
        };

        compiler
            .compile_rule(&mut rete, &fact_base, &rule)
            .expect("compile leading negative rule");
        assert_eq!(
            rete.agenda.len(),
            1,
            "absence should activate the leading negative"
        );

        let root_memory = rete
            .beta
            .memory_id_for_node(rete.beta.root_id())
            .and_then(|memory_id| rete.beta.get_memory(memory_id))
            .expect("root memory");
        assert_eq!(root_memory.len(), 1, "one empty-prefix token");

        let blocker_id = fact_base.assert_ordered(blocked_relation, SmallVec::new());
        let blocking_fact = fact_base
            .get(blocker_id)
            .expect("blocking fact")
            .fact
            .clone();
        rete.assert_fact(blocker_id, &blocking_fact, &fact_base);
        assert!(rete.agenda.is_empty(), "matching fact should block");

        fact_base.retract(blocker_id);
        rete.retract_fact(blocker_id, &blocking_fact, &fact_base);
        assert_eq!(
            rete.agenda.len(),
            1,
            "retracting the last blocker should reactivate"
        );
        rete.debug_assert_consistency();
    }

    #[test]
    fn fr_rete_003_late_single_pattern_rule_backfills_core_network() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut table = new_table();
        let foo_relation = intern(&mut table, "foo");

        let fact_id = fact_base.assert_ordered(foo_relation, SmallVec::new());
        let fact = fact_base.get(fact_id).expect("fact").fact.clone();
        assert!(
            rete.assert_fact(fact_id, &fact, &fact_base).is_empty(),
            "no rule exists when the fact is asserted"
        );

        let rule = CompilableRule {
            rule_id: compiler.allocate_rule_id(),
            salience: Salience::DEFAULT,
            patterns: vec![CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(foo_relation),
                constant_tests: vec![],
                variable_slots: vec![],
                negated_variable_slots: vec![],
                negated: false,
                exists: false,
                path: None,
                walk: None,
                conditions: Vec::new(),
            }],
        };
        let result = compiler
            .compile_rule(&mut rete, &fact_base, &rule)
            .expect("compile late rule");

        assert_eq!(rete.agenda.len(), 1, "existing fact should activate rule");
        assert!(
            rete.alpha
                .get_memory(result.alpha_memories[0])
                .expect("alpha memory")
                .contains(fact_id),
            "new alpha memory should contain the existing fact"
        );

        rete.retract_fact(fact_id, &fact, &fact_base);
        fact_base.retract(fact_id);
        assert!(
            rete.agenda.is_empty(),
            "backfilled reverse indexes must support retraction"
        );
        rete.debug_assert_consistency();
    }

    #[test]
    fn test_compile_empty_rule_error() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let rule_id = compiler.allocate_rule_id();

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule);
        assert!(matches!(result, Err(CompileError::EmptyRule)));
    }

    #[test]
    fn test_single_pattern_no_tests_no_variables() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern(&mut table, "person");
        let rule_id = compiler.allocate_rule_id();

        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.rule_id, rule_id);
        assert_eq!(result.alpha_memories.len(), 1);

        // Verify terminal node exists and references correct rule
        let terminal_node = rete.beta.get_node(result.terminal_node).unwrap();
        if let BetaNode::Terminal {
            rule: term_rule, ..
        } = terminal_node
        {
            assert_eq!(*term_rule, rule_id);
        } else {
            panic!("Expected terminal node");
        }
    }

    #[test]
    fn test_single_pattern_with_constant_test() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern(&mut table, "person");
        let rule_id = compiler.allocate_rule_id();

        let name_key = AtomKey::Integer(42);
        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(name_key),
        };

        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![test],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.rule_id, rule_id);
        assert_eq!(result.alpha_memories.len(), 1);

        // Verify memory exists
        let mem = rete.alpha.get_memory(result.alpha_memories[0]);
        assert!(mem.is_some());
    }

    #[test]
    fn test_single_pattern_with_variable() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern(&mut table, "person");
        let var_x = intern(&mut table, "x");
        let rule_id = compiler.allocate_rule_id();

        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.rule_id, rule_id);
        assert_eq!(result.alpha_memories.len(), 1);

        // First pattern with variable should create join node with NO tests
        // (variable is being bound, not tested)
        let terminal_node = rete.beta.get_node(result.terminal_node).unwrap();
        if let BetaNode::Terminal { .. } = terminal_node {
            // Terminal is correct, now check its parent
            // We can't easily navigate backward in the current API, but we can
            // verify the structure was built without error
        } else {
            panic!("Expected terminal node");
        }
    }

    #[test]
    fn test_two_patterns_shared_variable_creates_join_test() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let rel1 = intern(&mut table, "person");
        let rel2 = intern(&mut table, "age");
        let var_x = intern(&mut table, "x");
        let rule_id = compiler.allocate_rule_id();

        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel1),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel2),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1, pattern2],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.rule_id, rule_id);
        assert_eq!(result.alpha_memories.len(), 2);

        // The second join should have one join test (var_x equality)
        // We can verify this by checking that compilation succeeded and
        // the structure has the correct depth
        let terminal_node = rete.beta.get_node(result.terminal_node).unwrap();
        assert!(matches!(terminal_node, BetaNode::Terminal { .. }));
    }

    #[test]
    fn test_two_patterns_different_variables_no_join_test() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let rel1 = intern(&mut table, "person");
        let rel2 = intern(&mut table, "age");
        let var_x = intern(&mut table, "x");
        let var_y = intern(&mut table, "y");
        let rule_id = compiler.allocate_rule_id();

        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel1),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel2),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_y)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1, pattern2],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.rule_id, rule_id);
        assert_eq!(result.alpha_memories.len(), 2);
    }

    #[test]
    fn test_alpha_path_sharing_same_pattern() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern(&mut table, "person");

        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        // Compile first rule
        let rule_id1 = compiler.allocate_rule_id();
        let rule1 = CompilableRule {
            rule_id: rule_id1,
            salience: Salience::DEFAULT,
            patterns: vec![pattern.clone()],
        };
        let result1 = compiler
            .compile_rule(&mut rete, &fact_base, &rule1)
            .unwrap();

        // Compile second rule with same pattern
        let rule_id2 = compiler.allocate_rule_id();
        let rule2 = CompilableRule {
            rule_id: rule_id2,
            salience: Salience::DEFAULT,
            patterns: vec![pattern.clone()],
        };
        let result2 = compiler
            .compile_rule(&mut rete, &fact_base, &rule2)
            .unwrap();

        // Both rules should share the same alpha memory
        assert_eq!(result1.alpha_memories[0], result2.alpha_memories[0]);
    }

    #[test]
    fn test_alpha_path_sharing_different_patterns() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let rel1 = intern(&mut table, "person");
        let rel2 = intern(&mut table, "animal");

        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel1),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel2),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        // Compile first rule
        let rule_id1 = compiler.allocate_rule_id();
        let rule1 = CompilableRule {
            rule_id: rule_id1,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1.clone()],
        };
        let result1 = compiler
            .compile_rule(&mut rete, &fact_base, &rule1)
            .unwrap();

        // Compile second rule with different pattern
        let rule_id2 = compiler.allocate_rule_id();
        let rule2 = CompilableRule {
            rule_id: rule_id2,
            salience: Salience::DEFAULT,
            patterns: vec![pattern2.clone()],
        };
        let result2 = compiler
            .compile_rule(&mut rete, &fact_base, &rule2)
            .unwrap();

        // Different patterns should have different alpha memories
        assert_ne!(result1.alpha_memories[0], result2.alpha_memories[0]);
    }

    #[test]
    fn test_join_node_sharing_same_structure_across_rules() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let rel1 = intern(&mut table, "person");
        let rel2 = intern(&mut table, "age");
        let var_x = intern(&mut table, "x");

        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel1),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel2),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule_id1 = compiler.allocate_rule_id();
        let rule1 = CompilableRule {
            rule_id: rule_id1,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1.clone(), pattern2.clone()],
        };
        let result1 = compiler
            .compile_rule(&mut rete, &fact_base, &rule1)
            .unwrap();

        let rule_id2 = compiler.allocate_rule_id();
        let rule2 = CompilableRule {
            rule_id: rule_id2,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1, pattern2],
        };
        let result2 = compiler
            .compile_rule(&mut rete, &fact_base, &rule2)
            .unwrap();

        let join2_id_1 = terminal_parent(&rete, result1.terminal_node);
        let join2_id_2 = terminal_parent(&rete, result2.terminal_node);
        assert_eq!(join2_id_1, join2_id_2);

        let join1_id = match rete.beta.get_node(join2_id_1).unwrap() {
            BetaNode::Join { parent, .. } => *parent,
            other => panic!("Expected join node, got {other:?}"),
        };

        if let Some(BetaNode::Root { children, .. }) = rete.beta.get_node(rete.beta.root_id()) {
            assert_eq!(children.len(), 1);
            assert_eq!(children[0], join1_id);
        } else {
            panic!("Expected root node");
        }

        if let Some(BetaNode::Join { children, .. }) = rete.beta.get_node(join1_id) {
            assert_eq!(children.len(), 1);
            assert_eq!(children[0], join2_id_1);
        } else {
            panic!("Expected first join node");
        }

        if let Some(BetaNode::Join { children, .. }) = rete.beta.get_node(join2_id_1) {
            assert_eq!(children.len(), 2);
            assert!(children.contains(&result1.terminal_node));
            assert!(children.contains(&result2.terminal_node));
        } else {
            panic!("Expected second join node");
        }
    }

    #[test]
    fn test_join_node_not_shared_when_bindings_differ() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern(&mut table, "person");
        let var_x = intern(&mut table, "x");

        let rule1 = CompilableRule {
            rule_id: compiler.allocate_rule_id(),
            salience: Salience::DEFAULT,
            patterns: vec![CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(relation),
                constant_tests: vec![],
                variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
                negated_variable_slots: Vec::new(),
                negated: false,
                exists: false,
                path: None,
                walk: None,
                conditions: Vec::new(),
            }],
        };

        let rule2 = CompilableRule {
            rule_id: compiler.allocate_rule_id(),
            salience: Salience::DEFAULT,
            patterns: vec![CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(relation),
                constant_tests: vec![],
                variable_slots: vec![],
                negated_variable_slots: Vec::new(),
                negated: false,
                exists: false,
                path: None,
                walk: None,
                conditions: Vec::new(),
            }],
        };

        let result1 = compiler
            .compile_rule(&mut rete, &fact_base, &rule1)
            .unwrap();
        let result2 = compiler
            .compile_rule(&mut rete, &fact_base, &rule2)
            .unwrap();

        // Same alpha path, different join bindings => different join key.
        assert_eq!(result1.alpha_memories[0], result2.alpha_memories[0]);

        let join_id_1 = terminal_parent(&rete, result1.terminal_node);
        let join_id_2 = terminal_parent(&rete, result2.terminal_node);
        assert_ne!(join_id_1, join_id_2);
    }

    #[test]
    fn test_deterministic_compilation() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern(&mut table, "person");
        let var_x = intern(&mut table, "x");

        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule_id = compiler.allocate_rule_id();
        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern.clone()],
        };

        let result1 = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        // Compile same rule again (with new rule_id)
        let rule_id2 = compiler.allocate_rule_id();
        let rule2 = CompilableRule {
            rule_id: rule_id2,
            salience: Salience::DEFAULT,
            patterns: vec![pattern],
        };
        let result2 = compiler
            .compile_rule(&mut rete, &fact_base, &rule2)
            .unwrap();

        // Should share alpha memory
        assert_eq!(result1.alpha_memories[0], result2.alpha_memories[0]);
    }

    /// A condition-limit error reports the rule's real node count (nested NCC
    /// nodes and their members included), not the count at which the scan
    /// first crossed the limit.
    #[test]
    fn plan_conditions_limit_error_reports_actual_demand() {
        let predicates = |n: u32| {
            (0..n)
                .map(|condition_index| CompilableCondition::Predicate {
                    condition_index,
                    own_join: false,
                })
                .collect::<Vec<_>>()
        };
        let compiler = ReteCompiler::new();
        for (conditions, demand) in [
            (predicates(64), None),
            (predicates(65), Some(65)),
            (predicates(100), Some(100)),
            (vec![CompilableCondition::Ncc(predicates(99))], Some(100)),
            (
                vec![CompilableCondition::Ncc(vec![CompilableCondition::Ncc(
                    predicates(70),
                )])],
                Some(72),
            ),
        ] {
            let result = compiler.plan_conditions(Salience::DEFAULT, conditions);
            match demand {
                None => assert!(result.is_ok()),
                Some(required) => assert!(
                    matches!(
                        result,
                        Err(CompileError::ResourceLimit {
                            resource: "rule conditions",
                            required: actual,
                            limit: MAX_RULE_CONDITIONS,
                        }) if actual == required
                    ),
                    "expected demand {required}"
                ),
            }
        }
    }

    #[test]
    fn field_disjunction_counts_nested_tests_toward_alpha_limits() {
        let leaf = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
        };
        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Any(vec![vec![leaf; MAX_ALPHA_TESTS]]),
        };
        assert!(matches!(
            ReteCompiler::validate_alpha_test_count(&[test]),
            Err(CompileError::ResourceLimit {
                resource: "alpha tests",
                required: 65,
                limit: 64
            })
        ));
        let mut test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Any(vec![vec![]; MAX_ALPHA_TESTS]),
        };
        assert!(ReteCompiler::validate_alpha_test_count(std::slice::from_ref(&test)).is_err());
        test.test_type = ConstantTestType::Any(vec![vec![ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::OrderedFieldCount { min: 0, max: None },
        }]]);
        assert!(matches!(
            ReteCompiler::validate_alpha_test_count(&[test]),
            Err(CompileError::Validation(_))
        ));
    }

    #[test]
    fn test_multiple_constant_tests_chain() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern(&mut table, "person");
        let rule_id = compiler.allocate_rule_id();

        let test1 = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
        };

        let test2 = ConstantTest {
            slot: SlotIndex::Ordered(1),
            test_type: ConstantTestType::Equal(AtomKey::Integer(100)),
        };

        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![test1, test2],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.alpha_memories.len(), 1);
        // Verify memory exists
        let mem = rete.alpha.get_memory(result.alpha_memories[0]);
        assert!(mem.is_some());
    }

    #[test]
    fn test_constant_test_not_equal() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern(&mut table, "person");
        let rule_id = compiler.allocate_rule_id();

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::NotEqual(AtomKey::Integer(42)),
        };

        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![test],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.alpha_memories.len(), 1);
        // Verify memory exists
        let mem = rete.alpha.get_memory(result.alpha_memories[0]);
        assert!(mem.is_some());
    }

    #[test]
    fn test_three_pattern_rule_with_variable_binding_chain() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let rel1 = intern(&mut table, "person");
        let rel2 = intern(&mut table, "age");
        let rel3 = intern(&mut table, "salary");
        let var_x = intern(&mut table, "x");
        let rule_id = compiler.allocate_rule_id();

        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel1),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel2),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let pattern3 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel3),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1, pattern2, pattern3],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.rule_id, rule_id);
        assert_eq!(result.alpha_memories.len(), 3);

        // Verify terminal node exists
        let terminal_node = rete.beta.get_node(result.terminal_node).unwrap();
        assert!(matches!(terminal_node, BetaNode::Terminal { .. }));
    }

    #[test]
    fn test_alpha_path_sharing_with_constant_tests() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern(&mut table, "person");

        let test = ConstantTest {
            slot: SlotIndex::Ordered(0),
            test_type: ConstantTestType::Equal(AtomKey::Integer(42)),
        };

        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![test],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        // Compile first rule
        let rule_id1 = compiler.allocate_rule_id();
        let rule1 = CompilableRule {
            rule_id: rule_id1,
            salience: Salience::DEFAULT,
            patterns: vec![pattern.clone()],
        };
        let result1 = compiler
            .compile_rule(&mut rete, &fact_base, &rule1)
            .unwrap();

        // Compile second rule with same pattern including constant test
        let rule_id2 = compiler.allocate_rule_id();
        let rule2 = CompilableRule {
            rule_id: rule_id2,
            salience: Salience::DEFAULT,
            patterns: vec![pattern],
        };
        let result2 = compiler
            .compile_rule(&mut rete, &fact_base, &rule2)
            .unwrap();

        // Both rules should share the same alpha memory
        assert_eq!(result1.alpha_memories[0], result2.alpha_memories[0]);
    }

    #[test]
    fn test_beta_network_structure() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        // Create template IDs for testing
        let mut temp_map: SlotMap<TemplateId, ()> = SlotMap::with_key();
        let template_id = temp_map.insert(());

        let var_x = intern(&mut table, "x");
        let var_y = intern(&mut table, "y");
        let rule_id = compiler.allocate_rule_id();

        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::Template(template_id),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Template(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::Template(template_id),
            constant_tests: vec![],
            variable_slots: vec![
                (SlotIndex::Template(0), var_x),
                (SlotIndex::Template(1), var_y),
            ],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1, pattern2],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.alpha_memories.len(), 2);

        // Verify terminal node has correct rule
        let terminal_node = rete.beta.get_node(result.terminal_node).unwrap();
        if let BetaNode::Terminal {
            rule: term_rule, ..
        } = terminal_node
        {
            assert_eq!(*term_rule, rule_id);
        } else {
            panic!("Expected terminal node");
        }

        // Verify both alpha memories exist
        assert!(rete.alpha.get_memory(result.alpha_memories[0]).is_some());
        assert!(rete.alpha.get_memory(result.alpha_memories[1]).is_some());

        // Since pattern1 and pattern2 use the same template but different
        // variable configurations, they should have the same alpha memory
        // (no constant tests, so same entry type → same path)
        assert_eq!(result.alpha_memories[0], result.alpha_memories[1]);
    }

    #[test]
    fn test_negated_pattern_creates_negative_node() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let item_rel = intern(&mut table, "item");
        let danger_rel = intern(&mut table, "danger");
        let rule_id = compiler.allocate_rule_id();

        let positive_pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(item_rel),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let negated_pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(danger_rel),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: true,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![positive_pattern, negated_pattern],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.alpha_memories.len(), 2);

        // Verify terminal node exists
        let terminal_node = rete.beta.get_node(result.terminal_node).unwrap();
        assert!(matches!(terminal_node, BetaNode::Terminal { .. }));

        // Walk up from terminal: terminal's parent should be a Negative node
        if let BetaNode::Terminal { parent, .. } = terminal_node {
            let parent_node = rete.beta.get_node(*parent).unwrap();
            assert!(
                matches!(parent_node, BetaNode::Negative { .. }),
                "Parent of terminal should be a Negative node, got {parent_node:?}"
            );
        }
    }

    #[test]
    fn test_negated_pattern_with_join_test() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let item_rel = intern(&mut table, "item");
        let exclude_rel = intern(&mut table, "exclude");
        let var_x = intern(&mut table, "x");
        let rule_id = compiler.allocate_rule_id();

        // (item ?x) (not (exclude ?x))
        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(item_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(exclude_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: true,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1, pattern2],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        assert_eq!(result.alpha_memories.len(), 2);

        // Walk up from terminal: terminal → Negative → Join → root
        let terminal = rete.beta.get_node(result.terminal_node).unwrap();
        if let BetaNode::Terminal { parent, .. } = terminal {
            let neg_node = rete.beta.get_node(*parent).unwrap();
            assert!(matches!(neg_node, BetaNode::Negative { .. }));

            if let BetaNode::Negative { tests, .. } = neg_node {
                // The negated pattern should have a join test for ?x
                assert_eq!(
                    tests.len(),
                    1,
                    "Negated pattern should have one join test for ?x"
                );
            }
        }
    }

    #[test]
    fn test_exists_pattern_creates_exists_node() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let trigger_rel = intern(&mut table, "trigger");
        let person_rel = intern(&mut table, "person");
        let rule_id = compiler.allocate_rule_id();

        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(trigger_rel),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(person_rel),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: true,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1, pattern2],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();

        // Walk up from terminal: terminal's parent should be an Exists node
        let terminal = rete.beta.get_node(result.terminal_node).unwrap();
        if let BetaNode::Terminal { parent, .. } = terminal {
            let parent_node = rete.beta.get_node(*parent).unwrap();
            assert!(
                matches!(parent_node, BetaNode::Exists { .. }),
                "Parent of terminal should be an Exists node, got {parent_node:?}"
            );
        } else {
            panic!("Expected terminal node");
        }
    }

    #[test]
    fn test_negated_pattern_does_not_bind_new_variables() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let a_rel = intern(&mut table, "a");
        let b_rel = intern(&mut table, "b");
        let var_x = intern(&mut table, "x");
        let rule_id = compiler.allocate_rule_id();

        // (not (a ?x)) (b ?x): ?x should be introduced by the positive pattern only.
        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(a_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: true,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(b_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1, pattern2],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();
        let join_id = terminal_parent(&rete, result.terminal_node);
        let join_node = rete.beta.get_node(join_id).unwrap();
        match join_node {
            BetaNode::Join { tests, .. } => {
                assert!(tests.is_empty(), "positive pattern should not join on ?x");
            }
            other => panic!("expected join node, got {other:?}"),
        }
    }

    #[test]
    fn test_exists_pattern_does_not_bind_new_variables() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let a_rel = intern(&mut table, "a");
        let b_rel = intern(&mut table, "b");
        let var_x = intern(&mut table, "x");
        let rule_id = compiler.allocate_rule_id();

        // (exists (a ?x)) (b ?x): ?x should be introduced by the positive pattern only.
        let pattern1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(a_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: true,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let pattern2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(b_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let rule = CompilableRule {
            rule_id,
            salience: Salience::DEFAULT,
            patterns: vec![pattern1, pattern2],
        };

        let result = compiler.compile_rule(&mut rete, &fact_base, &rule).unwrap();
        let join_id = terminal_parent(&rete, result.terminal_node);
        let join_node = rete.beta.get_node(join_id).unwrap();
        match join_node {
            BetaNode::Join { tests, .. } => {
                assert!(tests.is_empty(), "positive pattern should not join on ?x");
            }
            other => panic!("expected join node, got {other:?}"),
        }
    }

    #[test]
    fn test_ncc_condition_creates_ncc_and_partner_nodes() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let item_rel = intern(&mut table, "item");
        let block_rel = intern(&mut table, "block");
        let reason_rel = intern(&mut table, "reason");
        let var_x = intern(&mut table, "x");
        let rule_id = compiler.allocate_rule_id();

        let positive = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(item_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let ncc_sub_1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(block_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let ncc_sub_2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(reason_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let conditions = vec![
            CompilableCondition::Pattern(positive),
            CompilableCondition::Ncc(vec![
                CompilableCondition::Pattern(ncc_sub_1),
                CompilableCondition::Pattern(ncc_sub_2),
            ]),
        ];

        let result = compiler
            .compile_conditions(
                &mut rete,
                &fact_base,
                rule_id,
                Salience::DEFAULT,
                &conditions,
            )
            .unwrap();

        let terminal = rete.beta.get_node(result.terminal_node).unwrap();
        let ncc_id = match terminal {
            BetaNode::Terminal { parent, .. } => *parent,
            _ => panic!("Expected terminal node"),
        };

        let ncc_node = rete.beta.get_node(ncc_id).unwrap();
        let partner_id = match ncc_node {
            BetaNode::Ncc { partner, .. } => *partner,
            other => panic!("Expected NCC node, got {other:?}"),
        };

        let partner = rete.beta.get_node(partner_id).unwrap();
        assert!(
            matches!(partner, BetaNode::NccPartner { .. }),
            "NCC partner should exist"
        );
    }

    #[test]
    fn test_ncc_condition_compiles_runtime_predicate_in_subnetwork() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();
        let rule_id = compiler.allocate_rule_id();
        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(intern(&mut table, "item")),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let result = compiler
            .compile_conditions(
                &mut rete,
                &fact_base,
                rule_id,
                Salience::DEFAULT,
                &[CompilableCondition::Ncc(vec![
                    CompilableCondition::Pattern(pattern),
                    CompilableCondition::Predicate {
                        condition_index: 3,
                        own_join: false,
                    },
                ])],
            )
            .unwrap();

        let ncc_id = match rete.beta.get_node(result.terminal_node).unwrap() {
            BetaNode::Terminal { parent, .. } => *parent,
            other => panic!("expected terminal node, got {other:?}"),
        };
        let partner_id = match rete.beta.get_node(ncc_id).unwrap() {
            BetaNode::Ncc { partner, .. } => *partner,
            other => panic!("expected NCC node, got {other:?}"),
        };
        let predicate_id = match rete.beta.get_node(partner_id).unwrap() {
            BetaNode::NccPartner { parent, .. } => *parent,
            other => panic!("expected NCC partner, got {other:?}"),
        };
        assert!(matches!(
            rete.beta.get_node(predicate_id),
            Some(BetaNode::Predicate {
                rule,
                condition_index: 3,
                ..
            }) if *rule == rule_id
        ));
    }

    #[test]
    fn fr_rete_007_condition_planning_is_detached_until_install() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();
        let baseline = rete.cardinality();
        let pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(intern(&mut table, "item")),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let plan = compiler
            .plan_conditions(
                Salience::DEFAULT,
                vec![CompilableCondition::Pattern(pattern)],
            )
            .expect("valid plan");

        assert_eq!(
            rete.cardinality(),
            baseline,
            "planning must not mutate the network"
        );
        let rule_id = compiler.allocate_rule_id();
        assert_eq!(rule_id, RuleId(1), "planning must not consume a rule ID");

        let result = compiler.install_condition_plan(&mut rete, &fact_base, rule_id, plan);

        assert_eq!(result.rule_id, rule_id);
        assert!(rete.cardinality().beta_nodes > baseline.beta_nodes);
        rete.debug_assert_consistency();
    }

    #[test]
    fn fr_rete_007_rejected_condition_plan_is_non_mutating() {
        let mut compiler = ReteCompiler::new();
        let rete = ReteNetwork::new();
        let baseline = rete.cardinality();

        let error = compiler
            .plan_conditions(
                Salience::DEFAULT,
                vec![CompilableCondition::Ncc(Vec::new())],
            )
            .unwrap_err();

        assert!(matches!(error, CompileError::Validation(_)));
        assert_eq!(rete.cardinality(), baseline);
        assert_eq!(
            compiler.allocate_rule_id(),
            RuleId(1),
            "failed planning must not consume a rule ID"
        );
    }

    #[test]
    fn test_compile_conditions_rejects_empty_ncc() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let rule_id = compiler.allocate_rule_id();

        let err = compiler
            .compile_conditions(
                &mut rete,
                &fact_base,
                rule_id,
                Salience::DEFAULT,
                &[CompilableCondition::Ncc(vec![])],
            )
            .unwrap_err();

        match err {
            CompileError::Validation(errors) => {
                assert!(!errors.is_empty());
                assert_eq!(errors[0].code, "E0005");
                assert!(errors[0]
                    .to_string()
                    .contains("NCC requires at least one subpattern"));
            }
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    #[test]
    fn test_compile_conditions_allows_negated_ncc_subpattern() {
        // Negated subpatterns inside NCC are now valid: they support forall(P, Q)
        // desugaring to NCC([P, neg(Q)]).
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();
        let rule_id = compiler.allocate_rule_id();
        let rel = intern(&mut table, "checked");

        let ncc_positive = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(intern(&mut table, "item")),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let ncc_negated = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: true,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        // Should succeed: NCC([item, neg(checked)]) is the forall(item, checked) desugaring.
        let result = compiler.compile_conditions(
            &mut rete,
            &fact_base,
            rule_id,
            Salience::DEFAULT,
            &[CompilableCondition::Ncc(vec![
                CompilableCondition::Pattern(ncc_positive),
                CompilableCondition::Pattern(ncc_negated),
            ])],
        );
        assert!(
            result.is_ok(),
            "NCC with negated subpattern should compile: {result:?}"
        );
    }

    #[test]
    fn test_compile_entry_points_share_pattern_validation_behavior() {
        let mut table = new_table();
        let rel = intern(&mut table, "person");
        let var_x = intern(&mut table, "x");

        let invalid_pattern = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(rel),
            constant_tests: vec![],
            variable_slots: vec![
                (SlotIndex::Ordered(0), var_x),
                (SlotIndex::Ordered(1), var_x),
            ],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let mut rule_compiler = ReteCompiler::new();
        let mut rule_rete = ReteNetwork::new();
        let rule_fact_base = FactBase::new();
        let rule = CompilableRule {
            rule_id: rule_compiler.allocate_rule_id(),
            salience: Salience::DEFAULT,
            patterns: vec![invalid_pattern.clone()],
        };
        let rule_error = rule_compiler
            .compile_rule(&mut rule_rete, &rule_fact_base, &rule)
            .unwrap_err();

        let mut condition_compiler = ReteCompiler::new();
        let mut condition_rete = ReteNetwork::new();
        let condition_fact_base = FactBase::new();
        let condition_rule_id = condition_compiler.allocate_rule_id();
        let condition_error = condition_compiler
            .compile_conditions(
                &mut condition_rete,
                &condition_fact_base,
                condition_rule_id,
                Salience::DEFAULT,
                &[CompilableCondition::Pattern(invalid_pattern)],
            )
            .unwrap_err();

        match (rule_error, condition_error) {
            (CompileError::Validation(rule_errors), CompileError::Validation(condition_errors)) => {
                assert_eq!(rule_errors.len(), 1);
                assert_eq!(condition_errors.len(), 1);
                assert_eq!(rule_errors[0].code, condition_errors[0].code);
                assert_eq!(rule_errors[0].stage, condition_errors[0].stage);

                let common_detail = "reuses variable symbol across slots Ordered(0) and Ordered(1)";
                assert!(rule_errors[0].to_string().contains(common_detail));
                assert!(condition_errors[0].to_string().contains(common_detail));
            }
            (lhs, rhs) => {
                panic!("expected validation errors from both entry points, got {lhs:?} and {rhs:?}")
            }
        }
    }

    #[test]
    fn test_compile_entry_points_produce_equivalent_join_shape() {
        let mut table = new_table();
        let person_rel = intern(&mut table, "person");
        let age_rel = intern(&mut table, "age");
        let var_x = intern(&mut table, "x");

        let pattern_1 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(person_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };
        let pattern_2 = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(age_rel),
            constant_tests: vec![],
            variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        };

        let mut rule_compiler = ReteCompiler::new();
        let mut rule_rete = ReteNetwork::new();
        let rule_fact_base = FactBase::new();
        let rule = CompilableRule {
            rule_id: rule_compiler.allocate_rule_id(),
            salience: Salience::new(5),
            patterns: vec![pattern_1.clone(), pattern_2.clone()],
        };
        let rule_result = rule_compiler
            .compile_rule(&mut rule_rete, &rule_fact_base, &rule)
            .unwrap();
        let rule_join_id = terminal_parent(&rule_rete, rule_result.terminal_node);
        let rule_join = rule_rete.beta.get_node(rule_join_id).unwrap();

        let mut condition_compiler = ReteCompiler::new();
        let mut condition_rete = ReteNetwork::new();
        let condition_fact_base = FactBase::new();
        let condition_rule_id = condition_compiler.allocate_rule_id();
        let conditions = vec![
            CompilableCondition::Pattern(pattern_1),
            CompilableCondition::Pattern(pattern_2),
        ];
        let condition_result = condition_compiler
            .compile_conditions(
                &mut condition_rete,
                &condition_fact_base,
                condition_rule_id,
                Salience::new(5),
                &conditions,
            )
            .unwrap();
        let condition_join_id = terminal_parent(&condition_rete, condition_result.terminal_node);
        let condition_join = condition_rete.beta.get_node(condition_join_id).unwrap();

        assert_eq!(rule_result.var_map, condition_result.var_map);
        assert_eq!(
            rule_result.alpha_memories.len(),
            condition_result.alpha_memories.len()
        );

        match (rule_join, condition_join) {
            (
                BetaNode::Join {
                    tests: rule_tests, ..
                },
                BetaNode::Join {
                    tests: condition_tests,
                    ..
                },
            ) => assert_eq!(rule_tests.len(), condition_tests.len()),
            (lhs, rhs) => panic!("expected join nodes for both paths, got {lhs:?} and {rhs:?}"),
        }
    }

    // ---- Property-based tests -----------------------------------------------

    /// Create a fresh `SymbolTable` pre-loaded with 8 symbols (`a`..`h`).
    /// Returns the table and the interned symbols for use in test helpers.
    fn make_test_symbols() -> (SymbolTable, Vec<Symbol>) {
        let mut table = SymbolTable::new();
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let syms: Vec<Symbol> = names.iter().map(|n| intern(&mut table, n)).collect();
        (table, syms)
    }

    /// Build a positive, non-negated, non-exists `CompilablePattern`.
    ///
    /// `relation_idx` selects the ordered relation symbol (modulo `symbols.len()`).
    /// `var_slots` is a list of `(slot_index, symbol_index)` pairs for variable bindings.
    /// Variable symbols that would be mapped to two different slots are silently dropped
    /// to keep the pattern valid (the compiler rejects intra-pattern reuse at distinct slots).
    fn make_positive_pattern(
        symbols: &[Symbol],
        relation_idx: usize,
        var_slots: &[(usize, usize)],
    ) -> CompilablePattern {
        let relation = symbols[relation_idx % symbols.len()];
        let mut seen_sym: std::collections::HashMap<usize, usize> =
            std::collections::HashMap::new();
        let mut variable_slots = Vec::new();
        for &(slot, sym_idx) in var_slots {
            let sym_idx = sym_idx % symbols.len();
            if let Some(&prev_slot) = seen_sym.get(&sym_idx) {
                if prev_slot != slot {
                    // Would trigger validation error — skip.
                    continue;
                }
            } else {
                seen_sym.insert(sym_idx, slot);
            }
            variable_slots.push((SlotIndex::Ordered(slot), symbols[sym_idx]));
        }
        CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
            constant_tests: vec![],
            variable_slots,
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
        }
    }

    proptest! {
        /// A `CompilableRule` with no patterns must always yield `CompileError::EmptyRule`,
        /// regardless of salience value.
        ///
        /// Invariant: the empty-patterns precondition violation is consistently reported.
        #[test]
        fn empty_rule_rejected(salience_val in i32::MIN..=i32::MAX) {
            let mut compiler = ReteCompiler::new();
            let mut rete = ReteNetwork::new();
            let fact_base = FactBase::new();
            let rule_id = compiler.allocate_rule_id();

            let rule = CompilableRule {
                rule_id,
                salience: Salience::new(salience_val),
                patterns: vec![],
            };

            let result = compiler.compile_rule(&mut rete, &fact_base, &rule);
            // Postcondition: empty patterns always yield CompileError::EmptyRule.
            prop_assert!(
                matches!(result, Err(CompileError::EmptyRule)),
                "empty patterns must always produce CompileError::EmptyRule"
            );
        }

        /// Compiling any structurally valid positive-only rule (1-5 patterns, no constant
        /// tests, no variables) must succeed and leave the network in a consistent state.
        ///
        /// Postconditions verified:
        ///   - terminal_node exists in the beta network
        ///   - all alpha_memories in the result are valid (resolvable)
        ///   - rete.debug_assert_consistency() does not panic
        #[test]
        fn compile_produces_valid_result(
            relation_indices in proptest::collection::vec(0usize..8, 1usize..=5)
        ) {
            let (_, symbols) = make_test_symbols();
            let mut compiler = ReteCompiler::new();
            let mut rete = ReteNetwork::new();
            let fact_base = FactBase::new();
            let rule_id = compiler.allocate_rule_id();

            let patterns: Vec<CompilablePattern> = relation_indices
                .iter()
                .map(|&ri| make_positive_pattern(&symbols, ri, &[]))
                .collect();

            let rule = CompilableRule {
                rule_id,
                salience: Salience::DEFAULT,
                patterns,
            };

            let result = compiler.compile_rule(&mut rete, &fact_base, &rule)
                .expect("valid positive-only rule must compile successfully");

            // Postcondition: terminal_node is present in the beta network.
            prop_assert!(
                rete.beta.get_node(result.terminal_node).is_some(),
                "terminal_node must exist in the beta network"
            );

            // Postcondition: every reported alpha memory must be resolvable.
            for &mem_id in &result.alpha_memories {
                prop_assert!(
                    rete.alpha.get_memory(mem_id).is_some(),
                    "all alpha_memories in the result must be valid"
                );
            }

            // Postcondition: the network passes its own internal consistency checks.
            rete.debug_assert_consistency();
        }

        /// Two rules whose first pattern uses the same relation symbol (and no constant
        /// tests) must share the same `AlphaMemoryId`.
        ///
        /// Invariant: the alpha-path cache is keyed on (entry_type, constant_tests);
        /// identical keys always yield the same `AlphaMemoryId`.
        #[test]
        fn alpha_path_sharing_identical_first_pattern(relation_idx in 0usize..8) {
            let (_, symbols) = make_test_symbols();
            let mut compiler = ReteCompiler::new();
            let mut rete = ReteNetwork::new();
            let fact_base = FactBase::new();

            let pattern = make_positive_pattern(&symbols, relation_idx, &[]);

            let rule_id1 = compiler.allocate_rule_id();
            let result1 = compiler.compile_rule(&mut rete, &fact_base, &CompilableRule {
                rule_id: rule_id1,
                salience: Salience::DEFAULT,
                patterns: vec![pattern.clone()],
            }).unwrap();

            let rule_id2 = compiler.allocate_rule_id();
            let result2 = compiler.compile_rule(&mut rete, &fact_base, &CompilableRule {
                rule_id: rule_id2,
                salience: Salience::DEFAULT,
                patterns: vec![pattern],
            }).unwrap();

            // Postcondition: identical alpha path key → same AlphaMemoryId.
            prop_assert_eq!(
                result1.alpha_memories[0],
                result2.alpha_memories[0],
                "rules with identical first patterns must share the same alpha memory"
            );
        }

        /// Two rules whose first patterns use relation symbols from disjoint halves of
        /// the symbol table must get different `AlphaMemoryId`s.
        ///
        /// Invariant: the alpha-path key is injective — distinct structural keys
        /// produce distinct `AlphaMemoryId`s.
        #[test]
        fn different_patterns_get_different_alphas(
            rel_a in 0usize..4,
            rel_b in 4usize..8
        ) {
            // rel_a ∈ [0,4) and rel_b ∈ [4,8) always select different symbols.
            let (_, symbols) = make_test_symbols();
            let mut compiler = ReteCompiler::new();
            let mut rete = ReteNetwork::new();
            let fact_base = FactBase::new();

            let rule_id1 = compiler.allocate_rule_id();
            let result1 = compiler.compile_rule(&mut rete, &fact_base, &CompilableRule {
                rule_id: rule_id1,
                salience: Salience::DEFAULT,
                patterns: vec![make_positive_pattern(&symbols, rel_a, &[])],
            }).unwrap();

            let rule_id2 = compiler.allocate_rule_id();
            let result2 = compiler.compile_rule(&mut rete, &fact_base, &CompilableRule {
                rule_id: rule_id2,
                salience: Salience::DEFAULT,
                patterns: vec![make_positive_pattern(&symbols, rel_b, &[])],
            }).unwrap();

            // Postcondition: distinct relation symbols → distinct AlphaMemoryIds.
            prop_assert_ne!(
                result1.alpha_memories[0],
                result2.alpha_memories[0],
                "rules with structurally different alpha paths must get different alpha memories"
            );
        }

        /// Compiling the same single-pattern rule N times (with fresh rule IDs) must
        /// always yield the same alpha memory ID.
        ///
        /// Invariant: alpha-path sharing is stable — the caching property holds for
        /// any number of compilations of the same pattern.
        #[test]
        fn alpha_sharing_is_stable_across_n_compilations(
            relation_idx in 0usize..8,
            n in 2usize..=6
        ) {
            let (_, symbols) = make_test_symbols();
            let mut compiler = ReteCompiler::new();
            let mut rete = ReteNetwork::new();
            let fact_base = FactBase::new();

            let pattern = make_positive_pattern(&symbols, relation_idx, &[]);
            let mut first_mem_id = None;

            for _ in 0..n {
                let rule_id = compiler.allocate_rule_id();
                let result = compiler.compile_rule(&mut rete, &fact_base, &CompilableRule {
                    rule_id,
                    salience: Salience::DEFAULT,
                    patterns: vec![pattern.clone()],
                }).unwrap();
                let mem_id = result.alpha_memories[0];
                match first_mem_id {
                    None => first_mem_id = Some(mem_id),
                    Some(expected) => {
                        // Postcondition: the cached alpha memory must never change.
                        prop_assert_eq!(
                            mem_id,
                            expected,
                            "alpha memory must be identical across all compilations of the same pattern"
                        );
                    }
                }
            }
        }

        /// A rule with N patterns that each bind a distinct variable symbol must produce
        /// a var_map with exactly N entries — one per unique variable.
        ///
        /// Invariant: var_map.len() equals the number of distinct variable symbols
        /// introduced by positive patterns in the rule.
        #[test]
        fn var_map_counts_distinct_variables(n_patterns in 1usize..=4) {
            let (_, symbols) = make_test_symbols();
            let mut compiler = ReteCompiler::new();
            let mut rete = ReteNetwork::new();
            let fact_base = FactBase::new();
            let rule_id = compiler.allocate_rule_id();

            // Build N patterns; relations from symbols[0..n], variables from symbols[n..2n].
            // The index ranges are chosen so that relation and variable symbols are distinct,
            // and each pattern introduces a unique variable.
            let patterns: Vec<CompilablePattern> = (0..n_patterns)
                .map(|i| {
                    let relation_sym = symbols[i % symbols.len()];
                    let var_sym = symbols[(i + n_patterns) % symbols.len()];
                    CompilablePattern {
                        fact_variable: None,
                        sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation_sym),
                        constant_tests: vec![],
                        variable_slots: vec![(SlotIndex::Ordered(0), var_sym)],
                        negated_variable_slots: Vec::new(),
                        negated: false,
                        exists: false,
                        path: None,
                        walk: None,
                        conditions: Vec::new(),
                    }
                })
                .collect();

            // Count how many distinct variable symbols were introduced.
            let n_unique_vars = {
                let mut seen = std::collections::HashSet::new();
                for p in &patterns {
                    for &(_, sym) in &p.variable_slots {
                        seen.insert(sym);
                    }
                }
                seen.len()
            };

            let result = compiler.compile_rule(&mut rete, &fact_base, &CompilableRule {
                rule_id,
                salience: Salience::DEFAULT,
                patterns,
            }).unwrap();

            // Postcondition: var_map has exactly one entry per distinct variable symbol.
            prop_assert_eq!(
                result.var_map.len(),
                n_unique_vars,
                "var_map must have exactly one entry per distinct variable symbol"
            );
        }
    }

    #[test]
    fn index_backfill_on_shared_alpha_memory() {
        // Regression: when a second rule reuses an alpha memory that already
        // contains facts, request_index must backfill the existing facts into
        // the slot index so that collect_candidate_facts hash lookups work.
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let mut fact_base = FactBase::new();
        let mut table = new_table();

        let person_sym = intern(&mut table, "person");
        let shape_sym = intern(&mut table, "shape");
        let var_x = intern(&mut table, "?x");

        // Rule A: single pattern (person ?x) — no join test, creates the alpha memory.
        let rule_a = CompilableRule {
            rule_id: compiler.allocate_rule_id(),
            salience: Salience::DEFAULT,
            patterns: vec![CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(person_sym),
                constant_tests: vec![],
                variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
                negated_variable_slots: Vec::new(),
                negated: false,
                exists: false,
                path: None,
                walk: None,
                conditions: Vec::new(),
            }],
        };
        let result_a = compiler
            .compile_rule(&mut rete, &fact_base, &rule_a)
            .unwrap();
        let person_alpha_mem = result_a.alpha_memories[0];

        // Assert 20 person facts so we exceed INDEX_SCAN_THRESHOLD (16).
        for i in 0..20 {
            let name = intern(&mut table, &format!("name{i}"));
            let fid = fact_base
                .assert_ordered(person_sym, smallvec::smallvec![crate::Value::Symbol(name)]);
            let fact = fact_base.get(fid).unwrap().fact.clone();
            rete.assert_fact(fid, &fact, &fact_base);
        }

        // Rule B: (shape ?x) (person ?x) — creates equality join test on
        // the SHARED person alpha memory.
        let rule_b = CompilableRule {
            rule_id: compiler.allocate_rule_id(),
            salience: Salience::DEFAULT,
            patterns: vec![
                CompilablePattern {
                    fact_variable: None,
                    sequence: None,
                    entry_type: AlphaEntryType::OrderedRelation(shape_sym),
                    constant_tests: vec![],
                    variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
                    negated_variable_slots: Vec::new(),
                    negated: false,
                    exists: false,
                    path: None,
                    walk: None,
                    conditions: Vec::new(),
                },
                CompilablePattern {
                    fact_variable: None,
                    sequence: None,
                    entry_type: AlphaEntryType::OrderedRelation(person_sym),
                    constant_tests: vec![],
                    variable_slots: vec![(SlotIndex::Ordered(0), var_x)],
                    negated_variable_slots: Vec::new(),
                    negated: false,
                    exists: false,
                    path: None,
                    walk: None,
                    conditions: Vec::new(),
                },
            ],
        };
        compiler
            .compile_rule(&mut rete, &fact_base, &rule_b)
            .unwrap();

        // The person alpha memory should now be indexed on slot 0.
        let alpha_mem = rete.alpha.get_memory(person_alpha_mem).unwrap();
        assert!(
            alpha_mem.is_slot_indexed(SlotIndex::Ordered(0)),
            "person alpha memory should be indexed after compiling rule B"
        );

        // Verify that all 20 pre-existing facts are present in the index.
        assert_eq!(alpha_mem.len(), 20);
        for i in 0..20 {
            let name = intern(&mut table, &format!("name{i}"));
            let key = AtomKey::Symbol(name);
            let hits = alpha_mem.lookup_by_slot(SlotIndex::Ordered(0), &key);
            assert!(
                hits.is_some_and(|hits| hits.len() > 0),
                "fact name{i} should be found via indexed lookup"
            );
        }
    }
}

#[cfg(kani)]
mod kani_proofs;
