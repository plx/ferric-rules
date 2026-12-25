//! # Ferric Core
//!
//! Rete network, pattern matching, agenda, and related core engine internals.
//!
//! This crate is not intended for direct use by end-users; prefer the
//! `ferric-rules` facade crate instead.
//!
//! ## Architecture
//!
//! - Value/symbol/string/encoding primitives live here in `ferric-rules-core`, not in
//!   `ferric-rules-runtime`. This was an intentional cycle-breaking decision.
//! - Rete code is organized as flat modules (`alpha.rs`, `beta.rs`, `rete.rs`,
//!   `token.rs`) rather than a nested `src/rete/*` tree.
//! - Beta-memory cleanup during retraction is owner-node-directed (no all-memory
//!   scan on hot paths).
//! - Consistency checks (`debug_assert_consistency`) are available on
//!   `TokenStore`, `AlphaNetwork`, `BetaNetwork`, `Agenda`, and `ReteNetwork`.
//!
//! ## Capabilities
//!
//! - Rule compilation from interpreted constructs (ordered and template
//!   patterns) into a shared Rete network.
//! - Join, predicate, negative, NCC, and exists nodes; `forall` is compiled as
//!   an NCC over a negated subpattern.
//! - Agenda conflict strategies: Depth, Breadth, LEX, and MEA.
//! - Pattern validation (nesting depth, unsupported nesting combinations).

mod tracing_support;

mod fact_values;
mod ordered_set;
mod split_attempts;

#[cfg(feature = "serde")]
pub mod serde_helpers;

pub mod agenda;
pub mod alpha;
pub mod beta;
pub mod binding;
pub mod comparison;
pub mod compiler;
pub mod encoding;
pub mod exists;
pub mod fact;
pub mod ncc;
pub mod negative;
pub mod pattern_network;
pub mod pattern_walk;
pub mod rete;
pub mod sequence;
pub mod strategy;
pub mod string;
pub mod symbol;
pub mod token;
pub mod validation;
pub mod value;

// Re-export primary types at crate root for convenience.
pub use agenda::{
    Activation, ActivationId, ActivationSeq, Agenda, AgendaKey, RecencyTag, StrategyOrd,
};
pub use alpha::{
    AlphaEntryType, AlphaMemory, AlphaMemoryId, AlphaNetwork, AlphaNode, ConstantTest,
    ConstantTestType, SlotIndex,
};
pub use beta::{
    BetaMemory, BetaMemoryId, BetaNetwork, BetaNode, HostTests, JoinTest, JoinTestType,
    MatchSearch, RuleId, RuleVariables, Salience, TestOwner,
};
pub use binding::{BindingSet, BoundField, BoundSlots, VarId, VarMap};
pub use comparison::{Comparison, ComparisonError, ComparisonOp, TestOutcome};
pub use compiler::{
    CompilableCondition, CompilablePattern, CompilableRule, CompileError, CompileResult,
    ConditionCompilationPlan, FieldKey, JoinKey, MatchCondition, ReteCompiler,
};
pub use encoding::{EncodingError, StringEncoding};
pub use exists::{ExistsMemory, ExistsMemoryId};
pub use fact::{
    Fact, FactBase, FactEntry, FactId, FactInsertionResult, FactTimestampExhausted, OrderedFact,
    TemplateFact, TemplateId, Timestamp,
};
pub use ncc::{NccGroupKey, NccMemory, NccMemoryId};
pub use negative::{NegativeMemory, NegativeMemoryId};
pub use pattern_network::{
    ExpressionKey, ExpressionToken, FieldAccess, JoinedField, PathVariable, PatternEntry,
    PatternNodeId, PatternNodeKey, PatternPath,
};
pub use pattern_walk::{PatternExpression, PatternTest, PatternWalk, WalkedTest};
pub use rete::{
    MatchHost, MatchLimit, NetworkDrive, PredicateMatch, ReteCardinality, ReteNetwork, RulePriming,
};
pub use sequence::{SequenceField, SequencePattern, SequenceSegment, SequenceSource};
pub use snapshot::{RuleMetadata, SnapshotValidationError};
pub use strategy::ConflictResolutionStrategy;
pub use string::FerricString;
pub use symbol::{InstanceName, Symbol, SymbolTable};
pub use token::{BoundValues, NodeId, Token, TokenId, TokenStore};
pub use validation::{PatternValidationError, PatternViolation, SourceLocation, ValidationStage};
pub use value::{
    AtomKey, ExternalAddress, ExternalTypeId, FactAddress, IntoFieldValues, Multifield, Value,
};

mod snapshot;
