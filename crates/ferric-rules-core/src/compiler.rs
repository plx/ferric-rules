//! Rule compiler: transforms pre-processed patterns into shared Rete network nodes.
//!
//! The compiler takes `CompilableRule` input (constructed by the runtime layer from
//! parsed rule AST) and builds alpha network paths, beta join chains with variable
//! binding tests, and terminal nodes.
//!
//! Rules share a beta node wherever CLIPS shares a join (`FindShareableJoin` in
//! `rulebld.c`): the node before it, what enters it from the right, its kind and
//! its tests must be the same, test CEs included. What the rules call the fields
//! that the node binds does not matter.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use smallvec::SmallVec;

use crate::alpha::{
    constant_test_count, AlphaEntryType, AlphaMemoryId, AlphaNetwork, ConstantTest,
    ConstantTestType, IndexedField, SlotIndex,
};
use crate::beta::{
    variable_order, HostTests, JoinTest, JoinTestType, RuleId, RuleVariables, Salience, TestOwner,
};
use crate::binding::{BoundField, VarId, VarMap};
use crate::fact::FactBase;
use crate::pattern_network::{
    ExpressionKey, ExpressionToken, FieldAccess, JoinedField, PatternEntry, PatternNodeId,
    PatternPath,
};
use crate::pattern_walk::{OwnedExpression, PatternTest, PatternWalk, WalkOwner, WalkPlan};
use crate::rete::{indexable_tests, searchable_tests, ReteNetwork, RulePriming, UnmatchedFacts};
use crate::sequence::SequencePattern;
use crate::symbol::Symbol;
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
    /// What CLIPS compares of the tests with earlier conditions: `variable_slots`,
    /// `negated_variable_slots` and `conditions`. Patterns with equal keys must have the
    /// same tests in the same form, since rules share them. Without a key, the tests
    /// themselves are compared, and the keys of `conditions`.
    pub join_key: Option<JoinKey>,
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
    /// What the host evaluates on each match, after the comparisons with earlier
    /// variables.
    pub conditions: Vec<MatchCondition>,
}

/// The tests that a pattern has in its join, as CLIPS builds and compares them
/// (`FieldConversion` in `generate.c`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JoinKey {
    /// The fields of the pattern in source order. Those without tests can be left out.
    pub fields: Vec<FieldKey>,
    /// The [conjuncts](ExpressionKey::conjuncts) of the test CEs after the pattern. The
    /// variables of the pattern are [`ExpressionToken::Variable`]s here too.
    pub after: Vec<ExpressionKey>,
}

/// The tests of one field in the join of its pattern.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldKey {
    /// The variable that starts the field, if it does not start an earlier one. CLIPS
    /// compares the field first if an earlier condition binds the variable.
    pub variable: Option<Symbol>,
    /// The conjuncts of the constraints that need an earlier condition or the address of
    /// the fact. Their variables are those that conditions before the pattern bind, and
    /// [`CompilablePattern::fact_variable`].
    pub tests: Vec<ExpressionKey>,
    /// These variables in the order in which CLIPS replaces them by references: one
    /// constraint after the other, but from the last variable of an expression to the
    /// first ([`ExpressionKey::variables`]). It decides which groups of conditions
    /// rules share.
    pub reads: Vec<Symbol>,
}

/// A match-time condition of a rule: a test CE, or a field constraint that needs
/// the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchCondition {
    /// Rule-local index into the runtime's compiled match conditions.
    pub index: u32,
    /// The expression as CLIPS compares it. Variables that the conditions of the
    /// rule bind are [`ExpressionToken::Variable`]s. Without a key, no other
    /// rule shares the condition.
    pub key: Option<ExpressionKey>,
    /// The variables that the host reads to evaluate it. It gets the values of
    /// these and no others.
    pub variables: Vec<Symbol>,
}

/// A compilable conditional element in rule order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)] // Most conditions are patterns, and a rule has few.
pub enum CompilableCondition {
    /// A single pattern CE (positive, not, or exists).
    Pattern(CompilablePattern),
    /// A runtime-owned predicate evaluated for each incoming partial match.
    Predicate {
        condition: MatchCondition,
        /// Whether the condition has a join of its own in CLIPS, and so an
        /// absent position in the recency of the rule's activations. Any other
        /// condition is part of the join before it, if there is one in its group.
        own_join: bool,
    },
    /// A negated conjunction CE: `(not (and ...))`.
    /// May contain nested NCCs for deeply nested `not(and(...not(and(...))))`.
    Ncc(Vec<CompilableCondition>),
    /// An existential conjunction CE: `(exists (and ...))`.
    Exists(Vec<CompilableCondition>),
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
    // An empty LHS takes a node too.
    1 + maximum_condition_nodes(conditions).max(1)
}

fn maximum_condition_nodes(conditions: &[CompilableCondition]) -> usize {
    // Structural validation bounds both condition count and NCC nesting.
    conditions
        .iter()
        .map(|condition| match condition {
            CompilableCondition::Pattern(_) | CompilableCondition::Predicate { .. } => 1,
            // The NCC node and its partner.
            CompilableCondition::Ncc(children) | CompilableCondition::Exists(children) => {
                2 + maximum_condition_nodes(children)
            }
        })
        .sum()
}

/// Errors from compilation.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    #[error("rule has no patterns")]
    EmptyRule,
    #[error("too many variables in rule (limit: 65536)")]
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

/// What rules must have in common to share a beta node. Where the `$?` of a pattern
/// stands is left out: see [`ReteCompiler::shared_node`].
#[derive(Clone, Debug, Eq)]
pub(crate) struct NodeKey {
    pub(crate) parent: NodeId,
    pub(crate) kind: NodeKind,
    /// The comparisons with earlier variables, as the first rule at the node has them.
    pub(crate) tests: Vec<JoinTest>,
    /// Whether `matching` tells what `tests` compare the fields with. If an earlier
    /// variable has several fields, another rule can read a different one of them in the
    /// same test, but that makes no difference.
    pub(crate) covered: bool,
    /// The tests on each match as CLIPS compares them. For a group of conditions,
    /// what they read of the facts before the group, in the order in which CLIPS
    /// ties the results to it (`AddNandUnification` in `generate.c`).
    pub(crate) matching: Option<TestKey>,
    /// The test CEs after a negated or existential condition.
    pub(crate) passing: Option<TestKey>,
    /// The hash of `matching` and `passing`. These hold whole expressions, and all keys
    /// are hashed again when a rule goes.
    expressions: u64,
}

impl NodeKey {
    pub(crate) fn new(
        parent: NodeId,
        kind: NodeKind,
        (tests, covered): (Vec<JoinTest>, bool),
        matching: Option<TestKey>,
        passing: Option<TestKey>,
    ) -> Self {
        let mut hasher = rustc_hash::FxHasher::default();
        (&matching, &passing).hash(&mut hasher);
        Self {
            parent,
            kind,
            tests,
            covered,
            matching,
            passing,
            expressions: hasher.finish(),
        }
    }

    /// All that has to be the same for two rules but the expressions.
    fn identity(&self) -> impl PartialEq + Hash + '_ {
        let compared = |test: &JoinTest| {
            let with = (!self.covered).then_some(test.beta_var);
            (test.alpha_slot, test.test_type, with)
        };
        let tests: SmallVec<[_; 4]> = self.tests.iter().map(compared).collect();
        let node = (self.parent, &self.kind, tests, self.covered);
        (node, self.expressions)
    }
}

/// Every node has a key in a snapshot, so its parts go without their names.
#[cfg(feature = "serde")]
impl serde::Serialize for NodeKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let tests = (&self.tests, self.covered, &self.matching, &self.passing);
        (self.parent, &self.kind, tests).serialize(serializer)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for NodeKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (parent, kind, (tests, covered, matching, passing)) =
            serde::Deserialize::deserialize(deserializer)?;
        Ok(Self::new(parent, kind, (tests, covered), matching, passing))
    }
}

impl PartialEq for NodeKey {
    fn eq(&self, other: &Self) -> bool {
        self.identity() == other.identity()
            && (&self.matching, &self.passing) == (&other.matching, &other.passing)
    }
}

impl Hash for NodeKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.identity().hash(state);
    }
}

/// The kind of a shared node and what enters it from the right.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum NodeKind {
    Join(PatternInput),
    Negative(PatternInput),
    Exists(PatternInput),
    /// The node at the bottom of the subnetwork.
    Ncc(NodeId),
    ExistsNcc(NodeId),
    Predicate,
}

/// A pattern that enters a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(
        from = "(AlphaMemoryId, PatternNodeId)",
        into = "(AlphaMemoryId, PatternNodeId)"
    )
)]
pub(crate) struct PatternInput {
    pub(crate) alpha_memory: AlphaMemoryId,
    pub(crate) pattern: PatternNodeId,
}

impl From<(AlphaMemoryId, PatternNodeId)> for PatternInput {
    fn from((alpha_memory, pattern): (AlphaMemoryId, PatternNodeId)) -> Self {
        Self {
            alpha_memory,
            pattern,
        }
    }
}

impl From<PatternInput> for (AlphaMemoryId, PatternNodeId) {
    fn from(input: PatternInput) -> Self {
        (input.alpha_memory, input.pattern)
    }
}

/// The tests that the host evaluates at one place of a node.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum TestKey {
    /// As CLIPS compares them, joined into one expression.
    Expression(ExpressionKey),
    /// Tests of one rule that cannot be compared.
    Own(RuleId, Vec<u32>),
}

impl TestKey {
    /// What another rule must have too, if there can be one.
    pub(crate) fn expression(&self) -> Option<&ExpressionKey> {
        match self {
            Self::Expression(key) => Some(key),
            Self::Own(..) => None,
        }
    }

    /// A measure of the effort to compare it.
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Expression(key) => key.0.len(),
            Self::Own(_, conditions) => conditions.len(),
        }
    }
}

/// What the conditions compiled so far have bound in their scope, by the names that
/// the rule has for it.
#[derive(Clone, Default)]
struct Scope {
    /// The variables that hold a field of an earlier fact.
    variables: HashMap<Symbol, BoundField>,
    /// The joins that match the facts whose addresses have a name.
    facts: HashMap<Symbol, NodeId>,
    /// The first and the last field that started with a variable.
    fields: HashMap<Symbol, [(NodeId, JoinedField); 2]>,
}

/// Where the reference to a variable is that several earlier conditions have.
///
/// All of their fields are equal, but tests that refer to different ones are different
/// to CLIPS. A field constraint refers to the last one before it. A test CE refers to
/// the first one, because `PropagateVariableToNodes` in `analysis.c` replaces a
/// reference only if both sides belong to patterns.
#[derive(Clone, Copy)]
enum Reader {
    Constraint,
    Test,
}

impl Scope {
    fn binds(&self, name: Symbol) -> bool {
        self.variables.contains_key(&name) || self.facts.contains_key(&name)
    }

    /// Add what a positive pattern binds. `bind` finds the place of what no earlier one
    /// has bound.
    fn add_pattern(
        &mut self,
        pattern: &CompilablePattern,
        join: NodeId,
        mut bind: impl FnMut(SlotIndex) -> BoundField,
    ) {
        let fields: HashMap<Symbol, [JoinedField; 2]> = pattern
            .path
            .iter()
            .flat_map(|path| &path.variables)
            .map(|variable| (variable.name, [variable.first, variable.last]))
            .collect();
        for &(slot, name) in &pattern.variable_slots {
            if !self.binds(name) {
                self.variables.insert(name, bind(slot));
            }
            let fields = fields.get(&name).copied();
            let [first, last] = fields.unwrap_or_else(|| [field_of(slot); 2]);
            let known = self.fields.entry(name).or_insert([(join, first); 2]);
            known[1] = (join, last);
        }
        if let Some(name) = pattern.fact_variable {
            self.facts.insert(name, join);
        }
    }

    /// What CLIPS refers to for a name that an earlier condition binds, and whether it
    /// can compare that by a primitive.
    fn reference(&self, name: Symbol, reader: Reader) -> Option<(ExpressionToken, bool)> {
        let field = match (reader, self.fields.get(&name)) {
            (Reader::Constraint, Some(&[_, last])) => Some(last),
            (Reader::Test, Some(&[first, _])) if !self.facts.contains_key(&name) => Some(first),
            _ => None,
        };
        let Some((join, field)) = field else {
            let join = *self.facts.get(&name)?;
            return Some((ExpressionToken::Bound { join, field: None }, false));
        };
        let reference = ExpressionToken::Bound {
            join,
            field: Some(field.access),
        };
        Some((reference, field.fixed))
    }
}

/// A negated or existential group whose conditions are being compiled, with the groups in
/// it that start with the same condition.
struct OpenGroup {
    /// The node before the group. Every node has a greater number than those before
    /// it, so this one tells the joins outside the group from those inside.
    parent: NodeId,
    /// How many of the groups are open.
    open: usize,
    /// What has been read so far of the facts that the conditions before the group match.
    correlated: Vec<BoundField>,
    known: HashSet<BoundField>,
    /// What CLIPS ties the results of the groups to.
    ties: Ties,
    /// Whether `ties` has those of all conditions already.
    looked_ahead: bool,
}

/// The references to earlier conditions on which the results of a group have to agree in
/// CLIPS. It keeps them with the condition that starts the group, so all groups that start
/// there have them in common, whichever of these refers to something, and each that is open
/// at the time adds the reference (`AddNandUnification` in `generate.c`).
///
/// That leaves out what an earlier group of the rule, or a group around these, has referred
/// to already. The results still have to agree on it here.
#[derive(Clone, Default)]
struct Ties {
    references: Vec<ExpressionToken>,
    /// Where the network finds these.
    fields: Vec<BoundField>,
}

impl OpenGroup {
    fn new(parent: NodeId) -> Self {
        Self {
            parent,
            open: 1,
            correlated: Vec::new(),
            known: HashSet::default(),
            ties: Ties::default(),
            looked_ahead: false,
        }
    }

    /// Whether the groups are behind a join.
    fn is_behind(&self, join: NodeId) -> bool {
        join.0 <= self.parent.0
    }
}

/// Stands for the nodes of conditions that have none yet.
const LATER: NodeId = NodeId(u32::MAX);

/// A rule whose nodes are being built.
struct RuleBuild<'a> {
    rete: &'a mut ReteNetwork,
    fact_base: &'a FactBase,
    rule: RuleId,
    var_map: &'a VarMap,
    alpha_memories: Vec<AlphaMemoryId>,
    unmatched: UnmatchedFacts,
    /// The groups around the current condition, outermost first.
    groups: Vec<OpenGroup>,
    /// What groups of the rule have referred to before them so far.
    tied: HashSet<ExpressionToken>,
}

impl RuleBuild<'_> {
    /// The rule's own number for a variable.
    fn own_variable(&self, name: Symbol) -> VarId {
        self.var_map
            .lookup(name)
            .expect("all rule variables must be prepared before node construction")
    }

    /// What an earlier condition binds under a name, for the network to read.
    fn bound_field(&mut self, name: Symbol, scope: &Scope) -> Option<BoundField> {
        match scope.facts.get(&name) {
            Some(&join) => Some(self.rete.beta.bind(join, None)),
            None => scope.variables.get(&name).copied(),
        }
    }

    /// Note that the conditions of the current group read what a name stands for. The host
    /// finds an address itself, but the results of a group have to agree with a partial
    /// match on what they read.
    fn note_read(&mut self, name: Symbol, scope: &Scope) {
        let address = scope.facts.get(&name);
        let join = address.or_else(|| Some(&scope.variables.get(&name)?.node));
        let Some(&join) = join.filter(|join| self.groups.iter().any(|it| it.is_behind(**join)))
        else {
            return;
        };
        let Some(field) = self.bound_field(name, scope) else {
            return;
        };
        for group in self.groups.iter_mut().filter(|group| group.is_behind(join)) {
            if group.known.insert(field) {
                group.correlated.push(field);
            }
        }
    }

    /// Note that an expression refers to a name that an earlier condition binds.
    fn note_reference(&mut self, name: Symbol, reader: Reader, scope: &Scope) {
        let Some((reference, _)) = scope.reference(name, reader) else {
            return;
        };
        let ExpressionToken::Bound { join, .. } = reference else {
            return;
        };
        let outside = |group: &OpenGroup| group.is_behind(join);
        if !self.groups.iter().any(outside) || !self.tied.insert(reference.clone()) {
            return;
        }
        let field = self.bound_field(name, scope);
        for group in self.groups.iter_mut().filter(|group| outside(group)) {
            if !group.looked_ahead {
                let references = std::iter::repeat(&reference).take(group.open).cloned();
                group.ties.references.extend(references);
                group.ties.fields.extend(field);
            }
        }
    }

    /// Note what a pattern and the test CEs after it read and refer to, in the order in
    /// which CLIPS does that.
    fn note_pattern(
        &mut self,
        pattern: &CompilablePattern,
        after: &[&MatchCondition],
        scope: &Scope,
    ) {
        if self.groups.is_empty() {
            return;
        }
        let compared = pattern.negated_variable_slots.iter();
        let compared = compared.map(|&(_, name, _)| name);
        let named = pattern.variable_slots.iter().map(|&(_, name)| name);
        let compared: SmallVec<[_; 8]> = named.chain(compared).collect();
        let quantified = pattern.negated || pattern.exists;
        let (after, passing) = after.split_at(if quantified { 0 } else { after.len() });
        let mut on_match: Vec<_> = pattern.conditions.iter().collect();
        on_match.extend(after);
        let own = own_references(pattern);
        let read = on_match.iter().flat_map(|condition| &condition.variables);
        let read = read.filter(|name| !own.contains_key(name));
        for &name in compared.iter().chain(read) {
            self.note_read(name, scope);
        }
        if let Some(key) = &pattern.join_key {
            on_match.drain(..pattern.conditions.len());
            for field in &key.fields {
                for &name in &field.reads {
                    self.note_reference(name, Reader::Constraint, scope);
                }
                if let Some(name) = field.variable {
                    self.note_reference(name, Reader::Constraint, scope);
                }
            }
        } else {
            for name in compared {
                self.note_reference(name, Reader::Constraint, scope);
            }
        }
        let last = on_match.iter().rev();
        let last = last.filter_map(|condition| condition.key.as_ref());
        let after = pattern
            .join_key
            .iter()
            .flat_map(|key| key.after.iter().rev());
        for name in last.chain(after).flat_map(ExpressionKey::variables) {
            self.note_reference(name, Reader::Test, scope);
        }
        self.note_tests(passing, scope);
    }

    /// Note what test CEs read and refer to that belong to no join test. CLIPS joins them
    /// into one expression and replaces its variables from the last one to the first.
    fn note_tests(&mut self, conditions: &[&MatchCondition], scope: &Scope) {
        if self.groups.is_empty() {
            return;
        }
        for &name in conditions.iter().flat_map(|condition| &condition.variables) {
            self.note_read(name, scope);
        }
        let keys = conditions.iter().rev().filter_map(|it| it.key.as_ref());
        for name in keys.flat_map(ExpressionKey::variables) {
            self.note_reference(name, Reader::Test, scope);
        }
    }

    /// Open a group. If it starts with another group, that one needs to know now what all
    /// of the conditions refer to.
    fn open_group(&mut self, parent: NodeId, conditions: &[CompilableCondition], scope: &Scope) {
        if let Some(group) = self.groups.last_mut().filter(|it| it.parent == parent) {
            group.open += 1;
            return;
        }
        let mut group = OpenGroup::new(parent);
        if matches!(
            conditions.first(),
            Some(CompilableCondition::Ncc(_) | CompilableCondition::Exists(_))
        ) {
            let tied = self.tied.clone();
            let around = std::mem::replace(&mut self.groups, vec![OpenGroup::new(parent)]);
            self.look_ahead(conditions, scope.clone(), true);
            let ahead = std::mem::replace(&mut self.groups, around).pop();
            self.tied = tied;
            group.ties = ahead.map(|it| it.ties).unwrap_or_default();
            group.looked_ahead = true;
        }
        self.groups.push(group);
    }

    /// Note what the conditions of a group read and refer to before they have nodes.
    /// `start` tells whether they start the group that has been opened.
    fn look_ahead(
        &mut self,
        mut conditions: &[CompilableCondition],
        mut scope: Scope,
        mut start: bool,
    ) {
        while let Some((condition, tests, rest)) = split_condition(conditions) {
            match condition {
                CompilableCondition::Pattern(pattern) => {
                    self.note_pattern(pattern, &tests, &scope);
                    if !pattern.negated && !pattern.exists {
                        scope.add_pattern(pattern, LATER, |_| BoundField {
                            node: LATER,
                            index: 0,
                        });
                    }
                }
                CompilableCondition::Predicate { .. } => self.note_tests(&tests, &scope),
                CompilableCondition::Ncc(group) | CompilableCondition::Exists(group) => {
                    for around in &mut self.groups {
                        around.open += usize::from(start);
                    }
                    self.look_ahead(group, scope.clone(), start);
                    for around in &mut self.groups {
                        around.open -= usize::from(start);
                    }
                    self.note_tests(&tests, &scope);
                }
            }
            conditions = rest;
            start = false;
        }
    }

    /// Close the innermost group. Returns what its results have to agree on with a partial
    /// match, the part of that which its own conditions do not read, and its references as
    /// CLIPS compares them.
    fn close_group(&mut self) -> (Vec<BoundField>, Vec<BoundField>, Vec<ExpressionToken>) {
        let Some(group) = self.groups.last_mut() else {
            return Default::default();
        };
        group.open -= 1;
        let mut correlated = group.correlated.clone();
        let mut tied = Vec::new();
        for &field in &group.ties.fields {
            if !correlated.contains(&field) {
                correlated.push(field);
                tied.push(field);
            }
        }
        let references = group.ties.references.clone();
        if group.open == 0 {
            self.groups.pop();
        }
        (correlated, tied, references)
    }

    /// Identify the tests of a pattern in its join as CLIPS does. Also tells whether that
    /// includes the comparisons.
    fn join_key(
        &self,
        pattern: &CompilablePattern,
        after: &[&MatchCondition],
        scope: &Scope,
    ) -> (Option<TestKey>, bool) {
        let conditions: Vec<_> = pattern
            .conditions
            .iter()
            .chain(after.iter().copied())
            .collect();
        let own = own_references(pattern);
        let constraint = |key: &ExpressionKey| {
            key.resolve(|name| match pattern.fact_variable {
                Some(address) if address == name => Some((ExpressionToken::Address, false)),
                _ => scope.reference(name, Reader::Constraint),
            })
        };
        // A test CE refers to the first field of the rule that starts with a variable,
        // also if the pattern has another one.
        let resolve = |key: &ExpressionKey| {
            key.resolve(|name| {
                let earlier = scope.reference(name, Reader::Test);
                earlier.or_else(|| Some((own.get(&name)?.clone(), false)))
            })
        };
        let Some(key) = &pattern.join_key else {
            return (self.conditions_key(&conditions, resolve), false);
        };
        let mut known = Some(Vec::new());
        let mut add = |key: Option<ExpressionKey>| match (&mut known, key) {
            (Some(keys), Some(key)) => keys.push(key),
            _ => known = None,
        };
        let variables = pattern.path.iter().flat_map(|path| &path.variables);
        let first: HashMap<_, _> = variables.map(|it| (it.name, it.first)).collect();
        for field in &key.fields {
            if let Some(name) = field.variable.filter(|&name| scope.binds(name)) {
                add(first
                    .get(&name)
                    .and_then(|&field| constraint(&ExpressionKey::comparison(field, name, false))));
            }
            for test in &field.tests {
                add(constraint(test));
            }
        }
        for test in &key.after {
            add(resolve(test));
        }
        for condition in after {
            match &condition.key {
                Some(key) => key
                    .clone()
                    .conjuncts()
                    .iter()
                    .for_each(|it| add(resolve(it))),
                None => add(None),
            }
        }
        match known {
            Some(keys) => (ExpressionKey::all(keys).map(TestKey::Expression), true),
            None => (Some(self.own_key(&conditions)), false),
        }
    }

    /// Identify test CEs that belong to no join test.
    fn test_key(&self, conditions: &[&MatchCondition], scope: &Scope) -> Option<TestKey> {
        self.conditions_key(conditions, |key| {
            key.resolve(|name| scope.reference(name, Reader::Test))
        })
    }

    fn conditions_key(
        &self,
        conditions: &[&MatchCondition],
        resolve: impl Fn(&ExpressionKey) -> Option<ExpressionKey>,
    ) -> Option<TestKey> {
        if conditions.is_empty() {
            return None;
        }
        // CLIPS joins the tests into one expression.
        let keys = conditions.iter().map(|it| resolve(it.key.as_ref()?));
        let key = keys.collect::<Option<Vec<_>>>();
        let key = key.and_then(ExpressionKey::conjunction);
        Some(key.map_or_else(|| self.own_key(conditions), TestKey::Expression))
    }

    fn own_key(&self, conditions: &[&MatchCondition]) -> TestKey {
        TestKey::Own(self.rule, conditions.iter().map(|it| it.index).collect())
    }

    /// Where the rule finds those of the variables that hold a field, or the address of a
    /// fact before the current group. The host finds an address itself, but the network
    /// has to know what the conditions of a group read.
    fn rule_variables(
        &mut self,
        scope: &Scope,
        variables: impl IntoIterator<Item = Symbol>,
    ) -> RuleVariables {
        let mut fields: Vec<(VarId, BoundField)> = variables
            .into_iter()
            .filter_map(|name| {
                let field = match scope.facts.get(&name) {
                    Some(&join) if self.groups.iter().any(|it| it.is_behind(join)) => {
                        self.rete.beta.bind(join, None)
                    }
                    Some(_) => return None,
                    None => *scope.variables.get(&name)?,
                };
                Some((self.own_variable(name), field))
            })
            .collect();
        fields.sort_unstable_by_key(variable_order);
        fields.dedup_by_key(|(variable, _)| *variable);
        RuleVariables {
            fields: fields.into(),
        }
    }

    /// The rule's own form of what the host evaluates at one place of a node.
    fn host_tests(&mut self, conditions: &[&MatchCondition], scope: &Scope) -> Option<HostTests> {
        let read = conditions.iter().flat_map(|it| &it.variables).copied();
        (!conditions.is_empty()).then(|| HostTests {
            owners: vec![TestOwner {
                rule: self.rule,
                conditions: conditions.iter().map(|condition| condition.index).collect(),
                variables: self.rule_variables(scope, read),
            }],
        })
    }
}

/// Compiles rule patterns into shared Rete network nodes.
///
/// The compiler maintains caches to ensure that rules with identical alpha
/// patterns share alpha network paths/memories, and rules with the same joins
/// share beta nodes. Sharing is keyed by canonical structural keys.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReteCompiler {
    /// Cache: alpha path → memory ID. Ensures identical alpha paths share memory.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) alpha_path_cache: HashMap<AlphaPathKey, AlphaMemoryId>,
    /// Cache: what identifies a beta node → the nodes that have it, oldest first.
    /// Every node but the terminals is in one list. There are several nodes only for
    /// a pattern: they divide its facts differently.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_helpers::fx_hash_map"))]
    pub(crate) shared_nodes: HashMap<NodeKey, SmallVec<[NodeId; 1]>>,
    /// Next rule ID counter.
    pub(crate) next_rule_id: u32,
}

impl ReteCompiler {
    /// Create a new compiler with an empty cache.
    pub fn new() -> Self {
        Self {
            alpha_path_cache: HashMap::default(),
            shared_nodes: HashMap::default(),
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
        self.shared_nodes.retain(|_, nodes| {
            nodes.retain(|node| rete.beta.get_node(*node).is_some());
            !nodes.is_empty()
        });
        // Only the numbers of alpha memories change in a key.
        let moved = |(old, new): (usize, &Option<AlphaMemoryId>)| {
            new.is_some_and(|memory| memory.0 as usize != old)
        };
        if !mapping.iter().enumerate().any(moved) {
            return;
        }
        let keys =
            HashMap::with_capacity_and_hasher(self.shared_nodes.len(), rustc_hash::FxBuildHasher);
        for (mut key, nodes) in std::mem::replace(&mut self.shared_nodes, keys) {
            if let NodeKind::Join(input) | NodeKind::Negative(input) | NodeKind::Exists(input) =
                &mut key.kind
            {
                input.alpha_memory = mapping[input.alpha_memory.0 as usize].unwrap();
            }
            self.shared_nodes.insert(key, nodes);
        }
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
                CompilableCondition::Ncc(subconditions)
                | CompilableCondition::Exists(subconditions) => {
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
        // The names of fact addresses go last: no join binds them under the
        // rule's own numbers.
        for condition in conditions {
            if let CompilableCondition::Pattern(CompilablePattern {
                fact_variable: Some(name),
                ..
            }) = condition
            {
                var_map
                    .get_or_create(*name)
                    .map_err(|_| CompileError::VarMapOverflow)?;
            }
        }
        Ok(var_map)
    }

    fn build_conditions(
        &mut self,
        rete: &mut ReteNetwork,
        fact_base: &FactBase,
        rule_id: RuleId,
        terminal: (Salience, u16),
        conditions: &[CompilableCondition],
        var_map: VarMap,
    ) -> (CompileResult, RulePriming) {
        let root = rete.beta.root_id();
        let first_new_node = rete.beta.next_node_id();
        let mut scope = Scope::default();
        let mut build = RuleBuild {
            rete,
            fact_base,
            rule: rule_id,
            var_map: &var_map,
            alpha_memories: Vec::new(),
            unmatched: UnmatchedFacts::default(),
            groups: Vec::new(),
            tied: HashSet::default(),
        };
        let last = if conditions.is_empty() {
            self.predicate_node(&mut build, root, &[], &scope)
        } else {
            self.build_sequence(&mut build, root, conditions, &mut scope)
        };
        let variables = build.rule_variables(&scope, scope.variables.keys().copied());
        let RuleBuild {
            alpha_memories,
            unmatched,
            ..
        } = build;
        let terminal_node = rete
            .beta
            .create_rule_node(last, rule_id, terminal, variables);
        let result = CompileResult {
            rule_id,
            terminal_node,
            alpha_memories,
            var_map,
        };
        let priming = RulePriming::new(first_new_node, terminal_node, unmatched);
        (result, priming)
    }

    /// Build the nodes for consecutive conditions of one group and return the
    /// last one. A test CE without a join of its own belongs to the condition
    /// before it.
    fn build_sequence(
        &mut self,
        build: &mut RuleBuild<'_>,
        parent: NodeId,
        conditions: &[CompilableCondition],
        scope: &mut Scope,
    ) -> NodeId {
        let mut last = parent;
        let mut remaining = conditions;
        while let Some((condition, tests, rest)) = split_condition(remaining) {
            remaining = rest;
            last = match condition {
                CompilableCondition::Pattern(pattern) => {
                    self.pattern_node(build, last, pattern, &tests, scope)
                }
                CompilableCondition::Predicate { .. } => {
                    self.predicate_node(build, last, &tests, scope)
                }
                CompilableCondition::Ncc(group) => {
                    self.group_node(build, last, group, false, &tests, scope)
                }
                CompilableCondition::Exists(group) => {
                    self.group_node(build, last, group, true, &tests, scope)
                }
            };
        }
        last
    }

    fn validate_rule_patterns(patterns: &[CompilablePattern]) -> Result<(), CompileError> {
        let mut errors = Vec::new();
        for (idx, pattern) in patterns.iter().enumerate() {
            Self::validate_pattern_structure(pattern, &format!("pattern {idx}"), &mut errors);
        }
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
            if let CompilableCondition::Ncc(children) | CompilableCondition::Exists(children) =
                condition
            {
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
                CompilableCondition::Ncc(children) | CompilableCondition::Exists(children) => {
                    pending.extend(children);
                }
                CompilableCondition::Predicate { .. } => {}
            }
        }
        let mut errors = Vec::new();
        for (condition_idx, condition) in conditions.iter().enumerate() {
            match condition {
                CompilableCondition::Pattern(pattern) => {
                    let context = format!("condition {condition_idx}");
                    Self::validate_pattern_structure(pattern, &context, &mut errors);
                }
                CompilableCondition::Predicate { .. } => {}
                CompilableCondition::Ncc(subconditions)
                | CompilableCondition::Exists(subconditions) => {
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
                    CompilableCondition::Ncc(children) | CompilableCondition::Exists(children) => {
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
                    "pattern path does not order the captures of the pattern",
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
        let Some(walk) = &pattern.walk else {
            // A quantified pattern tests one split after another.
            let quantified = pattern.negated || pattern.exists;
            if quantified && pattern.sequence.is_some() && !pattern.conditions.is_empty() {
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
                    Self::validate_pattern_structure(pattern, &context, errors);
                }
                CompilableCondition::Predicate { .. } => {}
                CompilableCondition::Ncc(inner) | CompilableCondition::Exists(inner) => {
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

    fn finish_validation(errors: Vec<PatternValidationError>) -> Result<(), CompileError> {
        if errors.is_empty() {
            Ok(())
        } else {
            Err(CompileError::Validation(errors))
        }
    }

    fn validate_pattern_structure(
        pattern: &CompilablePattern,
        context: &str,
        errors: &mut Vec<PatternValidationError>,
    ) {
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
            entry_type: pattern.entry_type,
            tests,
            walk: None,
        };

        if let Some(&mem_id) = self.alpha_path_cache.get(&key) {
            return mem_id;
        }

        // Build the path: entry node → constant test chain → memory
        let entry_node = alpha.create_entry_node(pattern.entry_type);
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
    fn ensure_walk(
        &mut self,
        build: &mut RuleBuild<'_>,
        pattern: &CompilablePattern,
        walk: &PatternWalk,
        node: PatternNodeId,
    ) -> AlphaMemoryId {
        let rete = &mut *build.rete;
        let keys = pattern.path.as_ref().map_or(&[][..], |path| &path.nodes);
        let path = &rete.beta.patterns.node(node).path;
        let plan = WalkPlan::new(node, path, keys, walk, pattern.sequence.as_ref());
        let key = AlphaPathKey {
            entry_type: pattern.entry_type,
            tests: Vec::new(),
            walk: Some(Arc::new(plan)),
        };
        let memory = if let Some(&memory) = self.alpha_path_cache.get(&key) {
            memory
        } else {
            let plan = key.walk.clone().expect("the key of a walk has its plan");
            let memory = rete.alpha.create_walk(key.entry_type, plan);
            build.unmatched.walks.push((key.entry_type, memory));
            self.alpha_path_cache.insert(key, memory);
            memory
        };
        let expressions = walk
            .expressions()
            .map(|expression| OwnedExpression {
                condition_index: expression.condition_index,
                variables: expression
                    .variables
                    .iter()
                    .map(|&(slot, name)| (slot, build.own_variable(name)))
                    .collect(),
            })
            .collect();
        let owner = WalkOwner {
            rule: build.rule,
            expressions,
        };
        build.rete.alpha.add_walk_owner(memory, owner);
        memory
    }

    /// Find or create the node for one pattern and the test CEs after it.
    fn pattern_node(
        &mut self,
        build: &mut RuleBuild<'_>,
        parent: NodeId,
        pattern: &CompilablePattern,
        after: &[&MatchCondition],
        scope: &mut Scope,
    ) -> NodeId {
        let placed = pattern.path.as_ref().map(|path| {
            let joined: SmallVec<[_; 4]> = path
                .variables
                .iter()
                .filter(|variable| scope.binds(variable.name))
                .map(|variable| variable.first.access)
                .collect();
            let patterns = &mut build.rete.beta.patterns;
            patterns.place_pattern(&pattern.entry_type, path, &joined)
        });
        let alpha_memory = match (&pattern.walk, placed) {
            (Some(walk), Some(node)) => self.ensure_walk(build, pattern, walk, node),
            _ => self.ensure_alpha_path(
                &mut build.rete.alpha,
                pattern,
                build.fact_base,
                &mut build.unmatched,
            ),
        };
        build.alpha_memories.push(alpha_memory);

        build.note_pattern(pattern, after, scope);
        let mut tests = Vec::new();
        let mut fields = SmallVec::<[(SlotIndex, Symbol); 8]>::new();
        for &(slot, name) in &pattern.variable_slots {
            if let Some(field) = build.bound_field(name, scope) {
                tests.push(JoinTest {
                    alpha_slot: slot,
                    beta_var: field,
                    test_type: JoinTestType::Equal,
                });
            } else {
                fields.push((slot, name));
            }
        }
        // Non-binding variable comparisons produce join tests.
        let root = build.rete.beta.root_id();
        for &(slot, name, test_type) in &pattern.negated_variable_slots {
            let field = build.bound_field(name, scope);
            tests.push(JoinTest {
                alpha_slot: slot,
                // Nothing is bound at the root, so the test fails.
                beta_var: field.unwrap_or(BoundField {
                    node: root,
                    index: 0,
                }),
                test_type,
            });
        }
        Self::request_indexes(build, parent, alpha_memory, &tests, pattern);

        let patterns = &mut build.rete.beta.patterns;
        let input = PatternInput {
            alpha_memory,
            pattern: placed.unwrap_or_else(|| patterns.default_node(alpha_memory)),
        };
        let kind = match (pattern.negated, pattern.exists) {
            (true, _) => NodeKind::Negative(input),
            (false, true) => NodeKind::Exists(input),
            (false, false) => NodeKind::Join(input),
        };
        let quantified = pattern.negated || pattern.exists;
        let on_match = if quantified { &[] } else { after };
        let (matching, covered) = build.join_key(pattern, on_match, scope);
        let passing = if quantified {
            build.test_key(after, scope)
        } else {
            None
        };
        let key = NodeKey::new(parent, kind, (tests.clone(), covered), matching, passing);
        let entry = PatternEntry::new(input.alpha_memory, input.pattern);
        let shared = self.shared_node(build, &key, pattern, &fields);
        let node = shared.unwrap_or_else(|| {
            let beta = &mut build.rete.beta;
            let node = if pattern.negated {
                beta.create_negative_node(parent, entry, tests).0
            } else if pattern.exists {
                beta.create_exists_node(parent, entry, tests).0
            } else {
                beta.create_join_node(parent, entry, tests, Vec::new()).0
            };
            beta.set_sequence(node, pattern.sequence.clone());
            self.shared_nodes.entry(key).or_default().push(node);
            node
        });
        if quantified {
            Self::finish_quantified(build, node, pattern, &fields, after, scope);
        } else {
            Self::finish_join(build, node, pattern, after, scope);
        }
        node
    }

    /// Index only equality selectors that identify physical fact fields. The
    /// same selection is used during left and right activation.
    fn request_indexes(
        build: &mut RuleBuild<'_>,
        parent: NodeId,
        alpha_memory: AlphaMemoryId,
        tests: &[JoinTest],
        pattern: &CompilablePattern,
    ) {
        let rete = &mut *build.rete;
        // Other indexes than those of a fixed field are for nodes that look for one match.
        // A join goes through all matches, so it gains less from the memory that they take.
        let quantified = pattern.negated || pattern.exists;
        for (field, _) in searchable_tests(tests, pattern.sequence.as_ref()) {
            if !(quantified || matches!(field, IndexedField::Slot(_))) {
                continue;
            }
            if let Some(memory) = rete.alpha.get_memory_mut(alpha_memory) {
                memory.request_index(field, build.fact_base);
            }
        }
        // Priming the rule fills the parent's indexes.
        if parent == rete.beta.root_id() {
            return;
        }
        if let Some(memory) = rete.beta.memory_id_for_node(parent) {
            let tests = indexable_tests(tests, pattern.sequence.as_ref());
            let fields = tests.map(|(_, field)| (memory, field));
            build.unmatched.indexes.extend(fields);
        }
    }

    /// Find the node of another rule for a pattern among those that suit.
    ///
    /// `(a $? ?)` is `(a ? $?)` to CLIPS. That their fields have other places does not
    /// matter to a rule that reads none of them. Only a join hands its fields on.
    fn shared_node(
        &self,
        build: &RuleBuild<'_>,
        key: &NodeKey,
        pattern: &CompilablePattern,
        fields: &[(SlotIndex, Symbol)],
    ) -> Option<NodeId> {
        let hands_on = matches!(key.kind, NodeKind::Join(_)) && !fields.is_empty();
        let reads = hands_on || !key.tests.is_empty() || key.matching.is_some();
        let nodes = self.shared_nodes.get(key)?;
        let plan = pattern.sequence.as_ref();
        let known = |node: &NodeId| build.rete.beta.sequence(*node);
        let same = nodes.iter().find(|node| known(node) == plan);
        let other = || nodes.iter().find(|node| known(node).is_some());
        let other = || other().filter(|_| plan.is_some() && !reads);
        same.or_else(other).copied()
    }

    /// Let the join of a positive pattern bind what a rule needs of it and evaluate the
    /// rule's tests.
    fn finish_join(
        build: &mut RuleBuild<'_>,
        join: NodeId,
        pattern: &CompilablePattern,
        after: &[&MatchCondition],
        scope: &mut Scope,
    ) {
        let bind = |slot| build.rete.beta.bind(join, Some(slot));
        scope.add_pattern(pattern, join, bind);
        let conditions: Vec<_> = pattern
            .conditions
            .iter()
            .chain(after.iter().copied())
            .collect();
        let tests = build.host_tests(&conditions, scope);
        build.rete.beta.add_host_tests(join, tests, None);
    }

    /// Let the node of a negated or existential pattern evaluate a rule's tests: those
    /// on each match, and the test CEs after the condition.
    fn finish_quantified(
        build: &mut RuleBuild<'_>,
        node: NodeId,
        pattern: &CompilablePattern,
        fields: &[(SlotIndex, Symbol)],
        after: &[&MatchCondition],
        scope: &Scope,
    ) {
        let conditions: Vec<_> = pattern.conditions.iter().collect();
        // Without tests of the host, a node only compares.
        let new = (!conditions.is_empty() || !after.is_empty())
            && build
                .rete
                .beta
                .get_node(node)
                .is_some_and(|node| node.match_tests().is_none());
        if new {
            build.rete.beta.set_match_tests(node);
        }

        // The tests read the fields of the pattern beside earlier variables. Another
        // rule that shares the node can have its variables on other fields.
        let matching = if conditions.is_empty() {
            None
        } else {
            let read = conditions.iter().flat_map(|it| &it.variables);
            let read: HashSet<Symbol> = read.copied().collect();
            let mut inner = scope.clone();
            for &(slot, name) in fields.iter().filter(|(_, name)| read.contains(name)) {
                let field = build.rete.beta.bind_match(node, slot);
                inner.variables.insert(name, field);
            }
            build.host_tests(&conditions, &inner)
        };
        let passing = build.host_tests(after, scope);
        build.rete.beta.add_host_tests(node, matching, passing);
    }

    /// Find or create the node for test CEs that no condition comes before.
    fn predicate_node(
        &mut self,
        build: &mut RuleBuild<'_>,
        parent: NodeId,
        tests: &[&MatchCondition],
        scope: &Scope,
    ) -> NodeId {
        build.note_tests(tests, scope);
        let matching = build.test_key(tests, scope);
        let key = NodeKey::new(
            parent,
            NodeKind::Predicate,
            (Vec::new(), true),
            matching,
            None,
        );
        let tests = build.host_tests(tests, scope);
        let nodes = self.shared_nodes.entry(key).or_default();
        if let Some(&node) = nodes.first() {
            build.rete.beta.add_host_tests(node, tests, None);
            return node;
        }
        let (node, _) = build.rete.beta.create_predicate_node(parent, tests);
        nodes.push(node);
        node
    }

    /// Find or create the nodes for a negated or existential group: first those
    /// of its conditions, then the one that watches them.
    #[allow(clippy::too_many_arguments)]
    fn group_node(
        &mut self,
        build: &mut RuleBuild<'_>,
        parent: NodeId,
        conditions: &[CompilableCondition],
        exists: bool,
        after: &[&MatchCondition],
        scope: &Scope,
    ) -> NodeId {
        debug_assert!(
            !conditions.is_empty(),
            "NCC structure must be validated before node construction"
        );
        build.open_group(parent, conditions, scope);
        let bottom = self.build_sequence(build, parent, conditions, &mut scope.clone());
        let (correlated, tied, references) = build.close_group();
        let references: Vec<_> = references.into_iter().map(ExpressionKey::new).collect();
        build.note_tests(after, scope);

        let kind = if exists {
            NodeKind::ExistsNcc
        } else {
            NodeKind::Ncc
        };
        let matching = if parent == build.rete.beta.root_id() && starts_with_test(conditions) {
            Some(build.own_key(&[]))
        } else {
            let references = (!references.is_empty()).then(|| ExpressionKey::list(references));
            references.map(TestKey::Expression)
        };
        let passing = build.test_key(after, scope);
        let key = NodeKey::new(parent, kind(bottom), (Vec::new(), true), matching, passing);
        let passing = build.host_tests(after, scope);
        let nodes = self.shared_nodes.entry(key).or_default();
        if let Some(&node) = nodes.first() {
            build.rete.beta.add_host_tests(node, None, passing);
            return node;
        }
        let beta = &mut build.rete.beta;
        let (node, _, _) = beta.create_ncc_node(parent, bottom, exists, correlated, tied, passing);
        nodes.push(node);
        node
    }
}

/// The first of some conditions and the test CEs that belong to it, and the conditions
/// after these. A test CE without a join of its own belongs to the condition before it.
#[allow(clippy::type_complexity)]
fn split_condition(
    conditions: &[CompilableCondition],
) -> Option<(
    &CompilableCondition,
    Vec<&MatchCondition>,
    &[CompilableCondition],
)> {
    let (first, after) = conditions.split_first()?;
    let own = after.iter().map_while(|condition| match condition {
        CompilableCondition::Predicate {
            condition,
            own_join: false,
        } => Some(condition),
        _ => None,
    });
    let own: Vec<_> = own.collect();
    let rest = &after[own.len()..];
    let tests = match first {
        CompilableCondition::Predicate { condition, .. } => {
            std::iter::once(condition).chain(own).collect()
        }
        _ => own,
    };
    Some((first, tests, rest))
}

/// Whether a test CE comes first in a group. At the start of a rule, CLIPS looks for the
/// join of such a group among those that need no pattern, where it cannot be
/// (`ConstructJoins` in `rulebld.c`), so rules never share it.
fn starts_with_test(mut conditions: &[CompilableCondition]) -> bool {
    loop {
        match conditions.first() {
            Some(CompilableCondition::Ncc(group) | CompilableCondition::Exists(group)) => {
                conditions = group;
            }
            Some(CompilableCondition::Predicate { .. }) => return true,
            Some(CompilableCondition::Pattern(_)) | None => return false,
        }
    }
}

/// What CLIPS refers to for the variables that a pattern itself binds, in the test CEs
/// after it.
fn own_references(pattern: &CompilablePattern) -> HashMap<Symbol, ExpressionToken> {
    let fields = pattern.variable_slots.iter();
    let mut own: HashMap<_, _> = fields
        .map(|&(slot, name)| (name, ExpressionToken::Field(field_of(slot).access)))
        .collect();
    for variable in pattern.path.iter().flat_map(|path| &path.variables) {
        if let Some(reference) = own.get_mut(&variable.name) {
            *reference = ExpressionToken::Field(variable.first.access);
        }
    }
    own.extend(
        pattern
            .fact_variable
            .map(|name| (name, ExpressionToken::Address)),
    );
    own
}

/// How CLIPS would read a slot, for a pattern without a path.
fn field_of(slot: SlotIndex) -> JoinedField {
    let access = match slot {
        SlotIndex::Ordered(field) => FieldAccess::Offset {
            slot: 0,
            begin: Some(field),
            end: None,
        },
        SlotIndex::Template(slot) => FieldAccess::Slot(slot),
    };
    JoinedField {
        access,
        fixed: true,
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
    use crate::fact::{Relation, TemplateId};
    use crate::rete::{test_host::condition, ReteNetwork};
    use crate::symbol::SymbolTable;
    use crate::value::AtomKey;
    use crate::StringEncoding;

    fn new_table() -> SymbolTable {
        SymbolTable::new()
    }

    fn intern(table: &mut SymbolTable, s: &str) -> Symbol {
        table.intern_symbol(s, StringEncoding::Utf8).unwrap()
    }

    fn intern_relation(table: &mut SymbolTable, s: &str) -> Relation {
        Relation::of_main(intern(table, s))
    }

    fn terminal_parent(rete: &ReteNetwork, terminal_id: NodeId) -> NodeId {
        let terminal_node = rete.beta.get_node(terminal_id).unwrap();
        if let BetaNode::Terminal { parent, .. } = terminal_node {
            *parent
        } else {
            panic!("Expected terminal node");
        }
    }

    /// All keys are hashed again when a rule goes, so that must not go through the test
    /// CEs of the whole rule base.
    #[test]
    fn a_node_key_is_hashed_without_its_expressions() {
        #[derive(Default)]
        struct Counting(usize);
        impl Hasher for Counting {
            fn write(&mut self, bytes: &[u8]) {
                self.0 += bytes.len();
            }
            fn finish(&self) -> u64 {
                0
            }
        }
        let key = |tokens: i64| {
            let constant = |it| ExpressionToken::Constant(AtomKey::Integer(it));
            let arguments = (0..tokens).map(|it| ExpressionKey::new(constant(it)));
            let test = TestKey::Expression(ExpressionKey::call("or", arguments.collect()));
            let tests = (Vec::new(), true);
            NodeKey::new(NodeId(1), NodeKind::Predicate, tests, Some(test), None)
        };
        let bytes = |key: &NodeKey| {
            let mut hasher = Counting::default();
            key.hash(&mut hasher);
            hasher.0
        };
        assert_eq!(bytes(&key(1)), bytes(&key(1000)));
        assert!(key(9) == key(9) && key(9) != key(10));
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
        let blocked_relation = intern_relation(&mut table, "blocked");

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
                join_key: None,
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
        let foo_relation = intern_relation(&mut table, "foo");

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
                join_key: None,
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

        let relation = intern_relation(&mut table, "person");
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
            join_key: None,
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

        let relation = intern_relation(&mut table, "person");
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
            join_key: None,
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

        let relation = intern_relation(&mut table, "person");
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
            join_key: None,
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

        let rel1 = intern_relation(&mut table, "person");
        let rel2 = intern_relation(&mut table, "age");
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
            join_key: None,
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
            join_key: None,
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

        let rel1 = intern_relation(&mut table, "person");
        let rel2 = intern_relation(&mut table, "age");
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
            join_key: None,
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
            join_key: None,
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

        let relation = intern_relation(&mut table, "person");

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
            join_key: None,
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

        let rel1 = intern_relation(&mut table, "person");
        let rel2 = intern_relation(&mut table, "animal");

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
            join_key: None,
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
            join_key: None,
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

        let rel1 = intern_relation(&mut table, "person");
        let rel2 = intern_relation(&mut table, "age");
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
            join_key: None,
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
            join_key: None,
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
    fn a_join_binds_what_any_of_its_rules_reads() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern_relation(&mut table, "person");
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
                join_key: None,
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
                join_key: None,
            }],
        };

        let result1 = compiler
            .compile_rule(&mut rete, &fact_base, &rule1)
            .unwrap();
        let result2 = compiler
            .compile_rule(&mut rete, &fact_base, &rule2)
            .unwrap();

        // As in CLIPS, what a rule calls the fields does not matter.
        assert_eq!(result1.alpha_memories[0], result2.alpha_memories[0]);

        let join_id_1 = terminal_parent(&rete, result1.terminal_node);
        let join_id_2 = terminal_parent(&rete, result2.terminal_node);
        assert_eq!(join_id_1, join_id_2);
    }

    /// However many variables a rule has, it can use a join of another one.
    #[test]
    fn rules_with_all_variables_that_there_can_be_share_a_join() {
        const ALL: usize = u16::MAX as usize + 1;
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let facts = FactBase::new();
        let mut table = new_table();
        let relations = ["a", "b"].map(|name| intern_relation(&mut table, name));
        let names: Vec<Symbol> = (0..ALL)
            .map(|name| intern(&mut table, &format!("v{name}")))
            .collect();
        let mut joins = Vec::new();
        for variables in [1, ALL, ALL] {
            let shared = CompilablePattern {
                fact_variable: None,
                sequence: None,
                entry_type: AlphaEntryType::OrderedRelation(relations[0]),
                constant_tests: vec![],
                variable_slots: vec![(SlotIndex::Ordered(joins.len()), names[0])],
                negated_variable_slots: Vec::new(),
                negated: false,
                exists: false,
                path: None,
                walk: None,
                conditions: Vec::new(),
                join_key: None,
            };
            let fields = names[..variables].iter().enumerate();
            let other = CompilablePattern {
                entry_type: AlphaEntryType::OrderedRelation(relations[1]),
                variable_slots: fields
                    .map(|(field, &name)| (SlotIndex::Ordered(field), name))
                    .skip(1)
                    .collect(),
                ..shared.clone()
            };
            let rule = CompilableRule {
                rule_id: compiler.allocate_rule_id(),
                salience: Salience::DEFAULT,
                patterns: vec![shared, other],
            };
            let result = compiler.compile_rule(&mut rete, &facts, &rule).unwrap();
            compiler.validate_snapshot(&rete, &table).unwrap();
            joins.push(terminal_parent(&rete, result.terminal_node));
        }
        assert_eq!(joins, [joins[0]; 3]);
        let first = rete.beta.get_node(joins[0]).and_then(BetaNode::parent_node);
        let Some(BetaNode::Join { bindings, .. }) = first.and_then(|it| rete.beta.get_node(it))
        else {
            panic!("a pattern has a join");
        };
        assert_eq!(bindings.len(), 3);
    }

    #[test]
    fn test_deterministic_compilation() {
        let mut compiler = ReteCompiler::new();
        let mut rete = ReteNetwork::new();
        let fact_base = FactBase::new();
        let mut table = new_table();

        let relation = intern_relation(&mut table, "person");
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
            join_key: None,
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
                    condition: condition(condition_index),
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

        let relation = intern_relation(&mut table, "person");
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
            join_key: None,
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

        let relation = intern_relation(&mut table, "person");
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
            join_key: None,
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

        let rel1 = intern_relation(&mut table, "person");
        let rel2 = intern_relation(&mut table, "age");
        let rel3 = intern_relation(&mut table, "salary");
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
            join_key: None,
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
            join_key: None,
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
            join_key: None,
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

        let relation = intern_relation(&mut table, "person");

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
            join_key: None,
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
            join_key: None,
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
            join_key: None,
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

        let item_rel = intern_relation(&mut table, "item");
        let danger_rel = intern_relation(&mut table, "danger");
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
            join_key: None,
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
            join_key: None,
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

        let item_rel = intern_relation(&mut table, "item");
        let exclude_rel = intern_relation(&mut table, "exclude");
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
            join_key: None,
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
            join_key: None,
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

        let trigger_rel = intern_relation(&mut table, "trigger");
        let person_rel = intern_relation(&mut table, "person");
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
            join_key: None,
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
            join_key: None,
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

        let a_rel = intern_relation(&mut table, "a");
        let b_rel = intern_relation(&mut table, "b");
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
            join_key: None,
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
            join_key: None,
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

        let a_rel = intern_relation(&mut table, "a");
        let b_rel = intern_relation(&mut table, "b");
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
            join_key: None,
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
            join_key: None,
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

        let item_rel = intern_relation(&mut table, "item");
        let block_rel = intern_relation(&mut table, "block");
        let reason_rel = intern_relation(&mut table, "reason");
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
            join_key: None,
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
            join_key: None,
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
            join_key: None,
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
            entry_type: AlphaEntryType::OrderedRelation(intern_relation(&mut table, "item")),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
            join_key: None,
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
                        condition: condition(3),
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
            Some(BetaNode::Join { host_tests: Some(tests), .. })
                if tests.owners[0].rule == rule_id && tests.owners[0].conditions == [3]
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
            entry_type: AlphaEntryType::OrderedRelation(intern_relation(&mut table, "item")),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
            join_key: None,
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
        let rel = intern_relation(&mut table, "checked");

        let ncc_positive = CompilablePattern {
            fact_variable: None,
            sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(intern_relation(&mut table, "item")),
            constant_tests: vec![],
            variable_slots: vec![],
            negated_variable_slots: Vec::new(),
            negated: false,
            exists: false,
            path: None,
            walk: None,
            conditions: Vec::new(),
            join_key: None,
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
            join_key: None,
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
        let rel = intern_relation(&mut table, "person");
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
            join_key: None,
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
        let person_rel = intern_relation(&mut table, "person");
        let age_rel = intern_relation(&mut table, "age");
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
            join_key: None,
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
            join_key: None,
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
        let relation = Relation::of_main(symbols[relation_idx % symbols.len()]);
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
            join_key: None,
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
                    let relation = Relation::of_main(symbols[i % symbols.len()]);
                    let var_sym = symbols[(i + n_patterns) % symbols.len()];
                    CompilablePattern {
                        fact_variable: None,
                        sequence: None,
            entry_type: AlphaEntryType::OrderedRelation(relation),
                        constant_tests: vec![],
                        variable_slots: vec![(SlotIndex::Ordered(0), var_sym)],
                        negated_variable_slots: Vec::new(),
                        negated: false,
                        exists: false,
                        path: None,
                        walk: None,
                        conditions: Vec::new(),
                        join_key: None,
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

        let person_sym = intern_relation(&mut table, "person");
        let shape_sym = intern_relation(&mut table, "shape");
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
                join_key: None,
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
                    join_key: None,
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
                    join_key: None,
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
