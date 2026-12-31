//! Engine serialization and deserialization.
//!
//! Provides [`Engine::serialize`] and [`Engine::deserialize`] for converting a
//! fully loaded engine to/from bytes. This enables workflows where a canonical
//! rule set is loaded and compiled once, serialized, and then deserialized many
//! times to create fresh ready-to-run engines — skipping the parse/compile
//! pipeline entirely.
//!
//! ## Supported formats
//!
//! | Format | Crate | Status |
//! | --- | --- | --- |
//! | CBOR | `ciborium` | Recommended persistence format |
//! | JSON | `serde_json` | Human-readable debugging/inspection payload |
//!
//! Every codec payload is wrapped in the same versioned binary envelope.
//!
//! ## Limitations
//!
//! - `ExternalAddress` values cannot be serialized. If any are present in the
//!   engine state, [`Engine::serialize`] rejects the snapshot, including
//!   nested external identities in facts and globals, with
//!   [`SerializationError::ExternalAddressPresent`].

#[cfg(test)]
mod acceptance_tests;
mod limited;
mod validation;

use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::Arc;

use ferric_rules_core::{
    Fact, FactBase, MatchLimit, ReteCompiler, ReteNetwork, SymbolTable, TemplateId, Value,
};

use crate::actions::{ActionError, CompiledRuleInfo};
use crate::config::EngineConfig;
use crate::engine::{Engine, RuleIndex};
use crate::functions::{FunctionEnv, GenericRegistry, GlobalStore, ModuleNameMap};
use crate::modules::{ModuleId, ModuleRegistry};
use crate::router::OutputRouter;
use crate::templates::RegisteredTemplate;

/// Supported serialization formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SerializationFormat {
    /// JSON via `serde_json`. Human-readable, larger output; useful for
    /// debugging and inspection.
    /// Note: JSON does not support `NaN` or `Infinity` float values.
    Json,
    /// Recommended CBOR persistence format via `ciborium`.
    Cbor,
}

impl SerializationFormat {
    /// Returns a human-readable name for this format.
    pub fn name(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Cbor => "cbor",
        }
    }

    /// Recommended persistence format for new applications.
    pub const RECOMMENDED: Self = Self::Cbor;

    /// All supported formats, in declaration order.
    pub const ALL: &'static [SerializationFormat] = &[Self::Json, Self::Cbor];
}

/// Errors from serialization and deserialization.
#[derive(Debug, thiserror::Error)]
pub enum SerializationError {
    #[error("engine contains ExternalAddress values which cannot be serialized")]
    ExternalAddressPresent,

    #[error("legacy raw snapshots are unsupported; use the producing Ferric version to export application data")]
    LegacySnapshot,

    #[error("unsupported snapshot schema version {0}; this build supports version {supported}", supported = SCHEMA_VERSION)]
    UnsupportedVersion(u16),

    #[error("snapshot format does not match requested {0}")]
    WrongFormat(&'static str),

    #[error("snapshot has unsupported capability flags {0:#x}")]
    UnsupportedCapabilities(u8),

    #[error("snapshot exceeds the {0} limit")]
    LimitExceeded(&'static str),

    #[error("snapshot integrity checksum does not match")]
    ChecksumMismatch,

    #[error("invalid restored engine state: {0}")]
    InvalidState(String),

    #[error("serialization failed: {0}")]
    Encode(String),

    #[error("deserialization failed: {0}")]
    Decode(String),
}

/// A snapshot file could not be read or did not contain a valid snapshot.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotFileError {
    #[error("snapshot file I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Serialization(#[from] SerializationError),
}

/// Maximum complete snapshot size (16 MiB), checked before codec work.
pub const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"FERRIC\0S";
const HEADER_LEN: usize = 52;
const SCHEMA_VERSION: u16 = 26;

/// Envelope codec byte. IDs 0 (bincode), 3 (`MessagePack`) and 4 (Postcard)
/// belonged to removed codecs and must not be reused.
fn format_id(format: SerializationFormat) -> u8 {
    match format {
        SerializationFormat::Json => 1,
        SerializationFormat::Cbor => 2,
    }
}

fn envelope(payload: Vec<u8>, format: SerializationFormat) -> Result<Vec<u8>, SerializationError> {
    if payload.len() > MAX_SNAPSHOT_BYTES - HEADER_LEN {
        return Err(SerializationError::LimitExceeded("16 MiB byte"));
    }
    let mut bytes = Vec::with_capacity(HEADER_LEN + payload.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&SCHEMA_VERSION.to_le_bytes());
    bytes.push(format_id(format));
    bytes.push(0); // No optional capabilities in the current schema.
    bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    let mut checksum = Sha256::new();
    checksum.update(&bytes);
    checksum.update(&payload);
    bytes.extend_from_slice(&checksum.finalize());
    bytes.extend(payload);
    Ok(bytes)
}

fn open_envelope(data: &[u8], format: SerializationFormat) -> Result<&[u8], SerializationError> {
    if data.len() > MAX_SNAPSHOT_BYTES {
        return Err(SerializationError::LimitExceeded("16 MiB byte"));
    }
    if !data.starts_with(MAGIC) {
        return Err(SerializationError::LegacySnapshot);
    }
    if data.len() < HEADER_LEN {
        return Err(SerializationError::Decode(
            "truncated snapshot header".to_owned(),
        ));
    }
    let version = u16::from_le_bytes([data[8], data[9]]);
    if version != SCHEMA_VERSION {
        return Err(SerializationError::UnsupportedVersion(version));
    }
    if data[10] != format_id(format) {
        return Err(SerializationError::WrongFormat(format.name()));
    }
    if data[11] != 0 {
        return Err(SerializationError::UnsupportedCapabilities(data[11]));
    }
    let length = u64::from_le_bytes(data[12..20].try_into().expect("fixed header slice"));
    if length != (data.len() - HEADER_LEN) as u64 {
        return Err(SerializationError::Decode(
            "snapshot payload length mismatch".to_owned(),
        ));
    }
    let mut checksum = Sha256::new();
    checksum.update(&data[..20]);
    checksum.update(&data[HEADER_LEN..]);
    if checksum.finalize().as_slice() != &data[20..HEADER_LEN] {
        return Err(SerializationError::ChecksumMismatch);
    }
    Ok(&data[HEADER_LEN..])
}

/// Borrowed snapshot of engine state — used for serialization (avoids cloning).
#[derive(serde::Serialize)]
struct EngineSnapshotRef<'a> {
    fact_base: &'a FactBase,
    symbol_table: &'a SymbolTable,
    config: &'a EngineConfig,
    rete: &'a ReteNetwork,
    compiler: &'a ReteCompiler,
    registered_deffacts: &'a Vec<crate::engine::RegisteredDeffacts>,
    rule_info: &'a RuleIndex<Arc<CompiledRuleInfo>>,
    #[serde(with = "ferric_rules_core::serde_helpers::fx_hash_map")]
    template_ids: &'a rustc_hash::FxHashMap<Box<str>, TemplateId>,
    template_defs: &'a slotmap::SlotMap<TemplateId, Arc<RegisteredTemplate>>,
    router: &'a OutputRouter,
    functions: &'a FunctionEnv,
    globals: &'a GlobalStore,
    registered_globals: &'a Vec<crate::engine::RegisteredGlobal>,
    generics: &'a GenericRegistry,
    module_registry: &'a ModuleRegistry,
    rule_modules: &'a RuleIndex<ModuleId>,
    template_modules: &'a slotmap::SecondaryMap<TemplateId, ModuleId>,
    template_declarations: &'a Vec<(ModuleId, String)>,
    rule_declarations: &'a Vec<(ModuleId, String)>,
    #[serde(with = "ferric_rules_core::serde_helpers::fx_hash_map_of_fx_hash_map")]
    function_modules: &'a ModuleNameMap<ModuleId>,
    #[serde(with = "ferric_rules_core::serde_helpers::fx_hash_map_of_fx_hash_map")]
    global_modules: &'a ModuleNameMap<ModuleId>,
    #[serde(with = "ferric_rules_core::serde_helpers::fx_hash_map_of_fx_hash_map")]
    generic_modules: &'a ModuleNameMap<ModuleId>,
    initial_fact_id: &'a Option<ferric_rules_core::FactId>,
    fact_epoch: u64,
    fact_index_starts_at_zero: bool,
    suspended_module: Option<ModuleId>,
    action_diagnostics: &'a Vec<ActionError>,
    reported_diagnostics: usize,
    halted: bool,
    input_buffer: &'a VecDeque<String>,
}

/// Owned snapshot of engine state — used for deserialization.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineSnapshotOwned {
    fact_base: ferric_rules_core::fact::FactBaseSnapshot,
    symbol_table: SymbolTable,
    config: EngineConfig,
    rete: ReteNetwork,
    compiler: ReteCompiler,
    registered_deffacts: Vec<crate::engine::RegisteredDeffacts>,
    rule_info: RuleIndex<Arc<CompiledRuleInfo>>,
    #[serde(with = "ferric_rules_core::serde_helpers::fx_hash_map")]
    template_ids: rustc_hash::FxHashMap<Box<str>, TemplateId>,
    template_defs: slotmap::SlotMap<TemplateId, Arc<RegisteredTemplate>>,
    router: OutputRouter,
    functions: FunctionEnv,
    globals: GlobalStore,
    registered_globals: Vec<crate::engine::RegisteredGlobal>,
    generics: GenericRegistry,
    module_registry: ModuleRegistry,
    rule_modules: RuleIndex<ModuleId>,
    template_modules: slotmap::SecondaryMap<TemplateId, ModuleId>,
    template_declarations: Vec<(ModuleId, String)>,
    rule_declarations: Vec<(ModuleId, String)>,
    #[serde(with = "ferric_rules_core::serde_helpers::fx_hash_map_of_fx_hash_map")]
    function_modules: ModuleNameMap<ModuleId>,
    #[serde(with = "ferric_rules_core::serde_helpers::fx_hash_map_of_fx_hash_map")]
    global_modules: ModuleNameMap<ModuleId>,
    #[serde(with = "ferric_rules_core::serde_helpers::fx_hash_map_of_fx_hash_map")]
    generic_modules: ModuleNameMap<ModuleId>,
    initial_fact_id: Option<ferric_rules_core::FactId>,
    fact_epoch: u64,
    fact_index_starts_at_zero: bool,
    suspended_module: Option<ModuleId>,
    action_diagnostics: Vec<ActionError>,
    reported_diagnostics: usize,
    halted: bool,
    input_buffer: VecDeque<String>,
}

impl EngineSnapshotOwned {
    fn into_engine(self) -> Result<Engine, SerializationError> {
        let mut engine = Engine {
            fact_base: FactBase::try_from(self.fact_base)
                .map_err(SerializationError::InvalidState)?,
            watch: crate::inspection::WatchState::default(),
            host: crate::host::HostState::new(),
            reset_in_progress: false,
            source_load_depth: 0,
            active_fact_initializers: 0,
            retired_facts: crate::retired_facts::RetiredFacts::default(),
            active_rules: Vec::new(),
            active_callables: Vec::new(),
            active_query_targets: Vec::new(),
            retracted_facts: crate::query_cursor::RetractedFacts::default(),
            query_index: None,
            active_templates: Vec::new(),
            active_ordered_relations: Vec::new(),
            active_expressions: Vec::new(),
            symbol_table: self.symbol_table,
            config: self.config,
            rete: self.rete,
            compiler: self.compiler,
            registered_deffacts: self.registered_deffacts,
            rule_names: Engine::build_rule_name_index(&self.rule_info, &self.rule_modules),
            first_free_rule_slot: 1,
            rule_info: self.rule_info,
            template_ids: self.template_ids,
            template_local_ids: Engine::build_template_local_index(&self.template_defs),
            template_defs: self.template_defs,
            router: self.router,
            functions: self.functions,
            globals: self.globals,
            registered_globals: self.registered_globals,
            generics: self.generics,
            module_registry: self.module_registry,
            rule_modules: self.rule_modules,
            template_modules: self.template_modules,
            template_declaration_owners: crate::template_identity::declaration_owners(
                &self.template_declarations,
            ),
            template_declarations: self.template_declarations,
            rule_declarations: self.rule_declarations,
            function_modules: self.function_modules,
            global_modules: self.global_modules,
            generic_modules: self.generic_modules,
            initial_fact_id: self.initial_fact_id,
            fact_epoch: self.fact_epoch,
            fact_index_starts_at_zero: self.fact_index_starts_at_zero,
            action_diagnostics: self.action_diagnostics,
            reported_diagnostics: self.reported_diagnostics,
            halted_by_condition: false,
            failed_target: false,
            eval_depth_floor: (0, 0),
            suspended_module: self.suspended_module,
            halted: self.halted,
            input_buffer: self.input_buffer,
            input_source: None,
            before_input: None,
            root_cleared: false,
            active_expression_scopes: 0,
        };
        engine.config.limit_network(&mut engine.rete);
        // The registry is derived; restoring existing activations must not
        // synthesize focus notices or alter the saved focus stack.
        for (index, info) in engine.rule_info.iter().enumerate() {
            if let (Some(info), Ok(index)) = (info, u32::try_from(index)) {
                engine
                    .rete
                    .set_rule_auto_focus(ferric_rules_core::RuleId(index), info.auto_focus);
            }
        }
        Ok(engine)
    }
}

/// Check values including nested multifields without recursing on the stack.
fn values_contain_external_address(mut values: &[Value]) -> bool {
    let mut pending = Vec::new();
    loop {
        for value in values {
            match value {
                Value::ExternalAddress(_) => return true,
                Value::Multifield(fields) => pending.push(fields.as_slice()),
                _ => {}
            }
        }
        let Some(nested) = pending.pop() else {
            return false;
        };
        values = nested;
    }
}

/// Scan compiled initializers without evaluating snapshot-controlled code.
fn expression_contains_external_address(root: &crate::evaluator::RuntimeExpr) -> bool {
    crate::fact_initializer::RuntimeExpressions::new(root).any(|expression| {
        matches!(expression, crate::evaluator::RuntimeExpr::Literal(value)
            if values_contain_external_address(std::slice::from_ref(value)))
    })
}

impl Engine {
    /// Serialize this engine to bytes in the given format.
    ///
    /// The returned bytes can be passed to [`Engine::deserialize`] (with the
    /// same format) to reconstruct an equivalent engine.
    ///
    /// # Errors
    ///
    /// Returns [`SerializationError::ExternalAddressPresent`] if the engine
    /// contains any `ExternalAddress` values (which cannot be serialized).
    /// Invalid engine invariants, persistence limits, and unsupported codec
    /// values also produce errors. So does an engine that has discarded its
    /// partial matches because an operation exceeded a limit on matching, as
    /// there is nothing to resume. Successful writes satisfy the read limits.
    pub fn serialize(&self, format: SerializationFormat) -> Result<Vec<u8>, SerializationError> {
        if let Some(limit) = self.rete.exceeded_limit() {
            return Err(SerializationError::LimitExceeded(match limit {
                MatchLimit::PartialMatches => "partial match",
                MatchLimit::SplitAttempts => "split attempt",
            }));
        }
        self.validate_serializable()?;

        let snapshot = EngineSnapshotRef {
            fact_base: &self.fact_base,
            symbol_table: &self.symbol_table,
            config: &self.config,
            rete: &self.rete,
            compiler: &self.compiler,
            registered_deffacts: &self.registered_deffacts,
            rule_info: &self.rule_info,
            template_ids: &self.template_ids,
            template_defs: &self.template_defs,
            router: &self.router,
            functions: &self.functions,
            globals: &self.globals,
            registered_globals: &self.registered_globals,
            generics: &self.generics,
            module_registry: &self.module_registry,
            rule_modules: &self.rule_modules,
            template_modules: &self.template_modules,
            template_declarations: &self.template_declarations,
            rule_declarations: &self.rule_declarations,
            function_modules: &self.function_modules,
            global_modules: &self.global_modules,
            generic_modules: &self.generic_modules,
            initial_fact_id: &self.initial_fact_id,
            fact_epoch: self.fact_epoch,
            fact_index_starts_at_zero: self.fact_index_starts_at_zero,
            suspended_module: self.suspended_module,
            action_diagnostics: &self.action_diagnostics,
            reported_diagnostics: self.reported_diagnostics,
            halted: self.halted,
            input_buffer: &self.input_buffer,
        };

        let payload = encode(&snapshot, format)?;
        // Never return bytes that this build cannot read, be it for a limit or for
        // JSON's inability to represent NaN. What a restored engine shares or has to
        // find again differs from this one, so only reading them tells.
        let restored = decode(&payload, format).map_err(|error| match error {
            SerializationError::LimitExceeded(_) => error,
            _ => SerializationError::Encode(error.to_string()),
        })?;
        Self::restore(restored)?;
        envelope(payload, format)
    }

    /// Deserialize an engine from bytes previously produced by
    /// [`Engine::serialize`] with the same format.
    ///
    /// The returned engine is ready for [`Engine::run`]. Ownership may be moved
    /// to another thread before further use or destruction.
    ///
    /// # Errors
    ///
    /// Returns an error for legacy raw data, unknown versions or capabilities,
    /// a mismatched codec, corruption, exceeded persistence limits, or invalid
    /// restored state. A failed decode never installs a partial engine.
    pub fn deserialize(
        data: &[u8],
        format: SerializationFormat,
    ) -> Result<Self, SerializationError> {
        Self::restore(decode(open_envelope(data, format)?, format)?)
    }

    fn restore(snapshot: EngineSnapshotOwned) -> Result<Self, SerializationError> {
        let mut engine = snapshot.into_engine()?;
        engine.complete_restored_state()?;
        engine.validate_restored_state()?;
        Ok(engine)
    }

    /// Restore a snapshot without reading more than the supported byte limit.
    ///
    /// File reads stop after [`MAX_SNAPSHOT_BYTES`] plus one byte, including for
    /// files whose size is unavailable or changes while being read. The same
    /// envelope, codec, and restored-state checks as [`Self::deserialize`] apply.
    ///
    /// # Errors
    ///
    /// Returns [`SnapshotFileError::Io`] for file read failures, or
    /// [`SnapshotFileError::Serialization`] for oversized or invalid snapshots.
    pub fn deserialize_from_file(
        path: &std::path::Path,
        format: SerializationFormat,
    ) -> Result<Self, SnapshotFileError> {
        use std::io::Read;

        let file = std::fs::File::open(path)?;
        let mut bytes = Vec::new();
        file.take((MAX_SNAPSHOT_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        Ok(Self::deserialize(&bytes, format)?)
    }

    /// Pre-flight check: ensure no `ExternalAddress` values exist in the
    /// fact base, globals and their initializers, or registered deffacts.
    fn validate_serializable(&self) -> Result<(), SerializationError> {
        for values in self.globals.values.values() {
            for value in values.values() {
                if values_contain_external_address(std::slice::from_ref(value)) {
                    return Err(SerializationError::ExternalAddressPresent);
                }
            }
        }
        // Check fact base
        for (_id, entry) in self.fact_base.iter() {
            let has_external = match &entry.fact {
                Fact::Ordered(of) => values_contain_external_address(&of.fields),
                Fact::Template(tf) => values_contain_external_address(&tf.slots),
            };
            if has_external {
                return Err(SerializationError::ExternalAddressPresent);
            }
        }

        if self
            .registered_globals
            .iter()
            .any(|global| expression_contains_external_address(&global.initializer))
        {
            return Err(SerializationError::ExternalAddressPresent);
        }

        // Check registered deffacts
        for deffacts in &self.registered_deffacts {
            for fact in deffacts.facts.iter() {
                let has_external = fact.expressions().any(expression_contains_external_address);
                if has_external {
                    return Err(SerializationError::ExternalAddressPresent);
                }
            }
        }

        for (_, template) in &self.template_defs {
            let values = template.defaults.iter().chain(
                template
                    .constraints
                    .iter()
                    .flat_map(|constraints| &constraints.allowed_values)
                    .flat_map(|set| &set.values)
                    .chain(
                        template
                            .constraints
                            .iter()
                            .flat_map(|constraints| &constraints.allowed_values_in_order),
                    ),
            );
            if values
                .into_iter()
                .any(|value| values_contain_external_address(std::slice::from_ref(value)))
                || template
                    .dynamic_defaults
                    .iter()
                    .flatten()
                    .flat_map(|default| &default.expressions)
                    .any(expression_contains_external_address)
            {
                return Err(SerializationError::ExternalAddressPresent);
            }
        }

        Ok(())
    }
}

#[derive(Default)]
struct BoundedWriter {
    bytes: Vec<u8>,
    limit_exceeded: bool,
}

impl std::io::Write for BoundedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > (MAX_SNAPSHOT_BYTES - HEADER_LEN).saturating_sub(self.bytes.len()) {
            self.limit_exceeded = true;
            return Err(std::io::Error::other(
                "snapshot exceeds the 16 MiB byte limit",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Encode a snapshot to bytes in the given format.
fn encode<T: serde::Serialize>(
    value: &T,
    format: SerializationFormat,
) -> Result<Vec<u8>, SerializationError> {
    let mut writer = BoundedWriter::default();
    let result = match format {
        SerializationFormat::Json => serde_json::to_writer(&mut writer, value)
            .map_err(|error| SerializationError::Encode(error.to_string())),
        SerializationFormat::Cbor => ciborium::ser::into_writer(value, &mut writer)
            .map_err(|error| SerializationError::Encode(error.to_string())),
    };
    if writer.limit_exceeded {
        return Err(SerializationError::LimitExceeded("16 MiB byte"));
    }
    result?;
    Ok(writer.bytes)
}

/// Decode a snapshot from bytes in the given format.
fn decode<T: serde::de::DeserializeOwned>(
    data: &[u8],
    format: SerializationFormat,
) -> Result<T, SerializationError> {
    decode_with_limits::<T, { limited::MAX_STEPS }, { limited::MAX_DEPTH }>(data, format)
}

fn decode_with_limits<T: serde::de::DeserializeOwned, const STEPS: usize, const DEPTH: usize>(
    data: &[u8],
    format: SerializationFormat,
) -> Result<T, SerializationError> {
    use serde::Deserialize;

    match format {
        SerializationFormat::Json => {
            let mut decoder = serde_json::Deserializer::from_slice(data);
            // Every descent, including ignored fields, is guarded by Limited.
            // JSON's opaque native recursion error cannot preserve a limit kind.
            decoder.disable_recursion_limit();
            let value = limited::Limited::<T, STEPS, DEPTH>::deserialize(&mut decoder)
                .map_err(|error| SerializationError::Decode(error.to_string()))?
                .0
                .map_err(|kind| SerializationError::LimitExceeded(kind.description()))?;
            decoder
                .end()
                .map_err(|error| SerializationError::Decode(error.to_string()))?;
            Ok(value)
        }
        SerializationFormat::Cbor => {
            let mut reader = data;
            let value = ciborium::de::from_reader_with_recursion_limit::<
                limited::Limited<T, STEPS, DEPTH>,
                _,
            >(&mut reader, DEPTH)
            .map_err(|error| match error {
                ciborium::de::Error::RecursionLimitExceeded => {
                    SerializationError::LimitExceeded(limited::LimitKind::Depth.description())
                }
                _ => SerializationError::Decode(error.to_string()),
            })?
            .0
            .map_err(|kind| SerializationError::LimitExceeded(kind.description()))?;
            if !reader.is_empty() {
                return Err(SerializationError::Decode("trailing CBOR data".to_owned()));
            }
            Ok(value)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::execution::RunLimit;
    use crate::test_helpers::main_relation;
    use ferric_rules_core::{FerricString, StringEncoding};
    use std::num::NonZeroUsize;

    fn alter_state(
        engine: &Engine,
        change: impl FnOnce(&mut serde_json::Value),
    ) -> Result<Engine, SerializationError> {
        let bytes = engine.serialize(SerializationFormat::Json).unwrap();
        let mut state: serde_json::Value = serde_json::from_slice(&bytes[HEADER_LEN..]).unwrap();
        change(&mut state);
        let bytes = envelope(
            serde_json::to_vec(&state).unwrap(),
            SerializationFormat::Json,
        )
        .unwrap();
        Engine::deserialize(&bytes, SerializationFormat::Json)
    }

    #[test]
    fn restored_members_follow_timestamps_even_when_slots_and_saved_sets_disagree() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(deftemplate row (slot id))").unwrap();
        engine.reset().unwrap();
        engine
            .eval_str("(assert (item 1) (row (id 1)) (item 2) (row (id 2)))")
            .unwrap();
        engine.eval_str("(retract 1 2)").unwrap();
        engine
            .eval_str("(assert (item 3) (row (id 3)) (item 4) (row (id 4)))")
            .unwrap();
        let relation = main_relation(&mut engine, "item");
        let template = engine.template_ids["row"];
        let mut restored = alter_state(&engine, |state| {
            for key in ["by_relation", "by_template"] {
                let sets = state["fact_base"][key].as_array_mut().unwrap();
                let group = sets
                    .iter_mut()
                    .find(|pair| pair[1].as_array().unwrap().len() == 3)
                    .unwrap();
                group[1].as_array_mut().unwrap().reverse();
            }
        })
        .unwrap();
        restored.eval_str("(retract 5 6)").unwrap();
        restored.eval_str("(assert (item 5) (row (id 5)))").unwrap();
        let facts = &mut restored.fact_base;
        for (mut member, expected) in [
            (facts.first_relation_fact(relation), [3, 7, 9]),
            (facts.first_template_fact(template), [4, 8, 10]),
        ] {
            for timestamp in expected {
                let (id, actual) = member.unwrap();
                assert_eq!(actual, timestamp);
                member = facts.fact_successor(id);
            }
            assert_eq!(member, None);
        }
        assert_eq!(
            facts.next_relation_fact_after(relation, Some(5)).unwrap().1,
            7
        );
        assert_eq!(
            facts.next_template_fact_after(template, Some(6)).unwrap().1,
            8
        );
    }

    #[test]
    fn restore_rejects_wrong_membership_before_rebuilding_links() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine.load_str("(deftemplate row (slot id))").unwrap();
        engine.reset().unwrap();
        engine.eval_str("(assert (item 1) (row (id 1)))").unwrap();
        for change in 0..4 {
            let result = alter_state(&engine, |state| {
                let facts = &mut state["fact_base"];
                match change {
                    0 => facts["by_template"][0][1] = serde_json::json!([]),
                    1 => facts["by_template"][0][1] = facts["by_relation"][0][1].clone(),
                    2 => facts["by_relation"][0][1] = facts["by_template"][0][1].clone(),
                    _ => facts["facts"][2]["value"]["timestamp"] = serde_json::json!(0),
                }
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{:?}",
                result.err()
            );
        }
    }

    fn template_metadata(state: &mut serde_json::Value) -> Option<&mut serde_json::Value> {
        if state.get("dynamic_defaults").is_some() {
            return Some(state);
        }
        match state {
            serde_json::Value::Array(entries) => entries.iter_mut().find_map(template_metadata),
            serde_json::Value::Object(entries) => entries.values_mut().find_map(template_metadata),
            _ => None,
        }
    }

    #[test]
    fn template_defaults_roundtrip_without_evaluation_or_losing_literal_aggregation() {
        for &format in SerializationFormat::ALL {
            let mut engine = Engine::new(EngineConfig::default());
            engine
                .load_str(
                    "(deftemplate deferred
                (slot x (type INTEGER) (default-dynamic ?*late*))
                (multislot pair (type INTEGER) (cardinality 2 2)))
                (deffacts seed (deferred (pair (create$ 1) (+ 1 1))))",
                )
                .unwrap();
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert!(restored.reset().is_err());
            restored.load_str("(defglobal ?*late* = 7)").unwrap();
            restored.reset().unwrap();
            let facts: Vec<_> = restored
                .facts()
                .unwrap()
                .filter_map(|(_, fact)| {
                    if let Fact::Template(fact) = fact {
                        Some(fact)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(facts.len(), 1);
            assert!(facts[0].slots[0].structural_eq(&Value::Integer(7)));
            assert!(matches!(&facts[0].slots[1], Value::Multifield(fields)
                if fields.len() == 2 && fields[0].structural_eq(&Value::Integer(1))
                  && fields[1].structural_eq(&Value::Integer(2))));
        }
    }

    #[test]
    fn snapshots_reject_malformed_template_constraints_and_dynamic_defaults() {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(
                "(deftemplate guarded
            (slot choice (allowed-symbols red green))
            (multislot pair (type INTEGER) (cardinality 2 3))
            (slot late (type INTEGER) (range 0 10) (default-dynamic (+ 1 1))))
            (defmodule OTHER)",
            )
            .unwrap();
        let other = engine.module_registry.get_by_name("OTHER").unwrap();
        let changes = [
            ("/constraints", serde_json::json!([]), "slot vectors"),
            ("/dynamic_defaults", serde_json::json!([]), "slot vectors"),
            (
                "/constraints/0/allowed_values_in_order",
                serde_json::json!([]),
                "source order",
            ),
            (
                "/constraints/0/allowed_values_in_order/0",
                serde_json::json!({"Integer": 1}),
                "source order",
            ),
            (
                "/constraints/0/allowed_values/0/values/0",
                serde_json::json!({"Integer": 1}),
                "allowed-values",
            ),
            (
                "/constraints/1/cardinality/min",
                serde_json::json!(u64::MAX),
                "cardinality",
            ),
            (
                "/constraints/2/range/min",
                serde_json::json!({"Integer": 11}),
                "range",
            ),
            (
                "/constraints/2/allowed_values",
                serde_json::json!([{"kind": "Integer", "values": []}]),
                "numeric range conflicts",
            ),
            (
                "/dynamic_defaults/2/module",
                serde_json::to_value(other).unwrap(),
                "owner module",
            ),
            (
                "/dynamic_defaults/2/module",
                serde_json::json!(u32::MAX),
                "owner module",
            ),
            (
                "/dynamic_defaults/2/expressions",
                serde_json::json!([]),
                "exactly one expression",
            ),
            (
                "/defaults/2",
                serde_json::json!({"Integer": 2}),
                "static default value",
            ),
            (
                "/dynamic_defaults/2/expressions/0",
                serde_json::json!({"Literal": {"Integer": 20}}),
                "allowed numeric range",
            ),
        ];
        for (pointer, value, expected) in changes {
            let result = alter_state(&engine, |state| {
                *template_metadata(state)
                    .unwrap()
                    .pointer_mut(pointer)
                    .unwrap() = value;
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(message)) if message.contains(expected)),
                "{pointer}: {expected}"
            );
        }
    }

    #[test]
    fn snapshots_check_dynamic_default_expression_depth_and_value_encoding() {
        let engine =
            Engine::with_rules("(deftemplate guarded (slot x (default-dynamic red)))").unwrap();
        let result = alter_state(&engine, |state| {
            let expression =
                &mut template_metadata(state).unwrap()["dynamic_defaults"][0]["expressions"][0];
            let mut nested = expression.clone();
            for _ in 0..16 {
                nested = serde_json::json!({"Call": {"name": "create$", "args": [nested], "span": null}});
            }
            *expression = nested;
        });
        assert!(matches!(
            result,
            Err(SerializationError::LimitExceeded(
                "16-level expression-depth"
            ))
        ));

        let ascii = |text: &str| {
            alter_state(&engine, |state| {
                template_metadata(state).unwrap()["dynamic_defaults"][0]["expressions"][0] =
                    serde_json::json!({"Literal": {"String": {"Ascii": text}}});
            })
        };
        assert!(ascii("e").is_ok());
        assert!(
            matches!(ascii("\u{e9}"), Err(SerializationError::Decode(message)) if message.contains("ASCII"))
        );
    }

    #[test]
    fn snapshots_reject_inline_return_in_dormant_dynamic_defaults() {
        let engine =
            Engine::with_rules("(deftemplate guarded (slot x (default-dynamic (+ 1 1))))").unwrap();
        let result = alter_state(&engine, |state| {
            template_metadata(state).unwrap()["dynamic_defaults"][0]["expressions"][0]["Call"]
                ["name"] = serde_json::json!("return");
        });
        assert!(
            matches!(result, Err(SerializationError::InvalidState(message)) if message.contains("return"))
        );
    }

    #[test]
    fn snapshot_initializer_cardinality_uses_complete_literal_aggregate() {
        let engine = Engine::with_rules(
            "(deftemplate pair (multislot values (type INTEGER) (cardinality 2 2)))
            (deffacts seed (pair (values (create$ 1) 2)))",
        )
        .unwrap();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            restored.reset().unwrap();
        }
        let result = alter_state(&engine, |state| {
            state["registered_deffacts"][0]["facts"][0]["Template"]["slots"][0][1] =
                serde_json::json!([{"Literal":{"Integer":1}}]);
        });
        assert!(
            matches!(result, Err(SerializationError::InvalidState(message)) if message.contains("cardinality"))
        );
    }

    /// Loading leaves the fields that a call supplies to the run-time check, so
    /// a snapshot of the definition must restore as well.
    #[test]
    fn snapshots_keep_initializers_whose_calls_supply_invalid_fields() {
        let engine = Engine::with_rules(
            "(deftemplate item (multislot tags (allowed-symbols a) (cardinality 0 1)
                (default-dynamic (create$ z z))))
             (defrule show (item (tags $?t)) => (printout t ?t crlf))
             (deffacts seed (item (tags a)))",
        )
        .unwrap();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            restored
                .load_str("(deffacts bad (item (tags (create$ z z))))")
                .unwrap();
            let bytes = restored.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert!(restored.reset().is_err());
        }
    }

    #[test]
    fn serialization_rejects_external_values_in_template_defaults_and_constraints() {
        use crate::evaluator::RuntimeExpr;
        for corruption in 0..3 {
            let mut engine = Engine::with_rules(
                "(deftemplate guarded (slot x (allowed-symbols red)
                (default-dynamic (if FALSE then red else red))))",
            )
            .unwrap();
            let (_, template) = engine.template_defs.iter_mut().next().unwrap();
            let template = Arc::make_mut(template);
            let external = Value::ExternalAddress(ferric_rules_core::ExternalAddress {
                type_id: ferric_rules_core::ExternalTypeId(1),
                token: 42,
            });
            match corruption {
                0 => template.defaults[0] = external,
                1 => template.constraints[0].allowed_values[0].values[0] = external,
                _ => {
                    let RuntimeExpr::If { then_branch, .. } =
                        &mut template.dynamic_defaults[0].as_mut().unwrap().expressions[0]
                    else {
                        panic!("expected if")
                    };
                    then_branch[0].1 = Some(Box::new(RuntimeExpr::Literal(external)));
                }
            }
            for &format in SerializationFormat::ALL {
                assert!(matches!(
                    engine.serialize(format),
                    Err(SerializationError::ExternalAddressPresent)
                ));
            }
        }
    }

    #[test]
    fn snapshots_validate_method_query_metadata_and_dormant_control_flow() {
        fn method(value: &mut serde_json::Value) -> Option<&mut serde_json::Value> {
            if value.get("parameter_queries").is_some() {
                return Some(value);
            }
            match value {
                serde_json::Value::Array(entries) => entries.iter_mut().find_map(method),
                serde_json::Value::Object(entries) => entries.values_mut().find_map(method),
                _ => None,
            }
        }
        let engine = Engine::with_rules("(defmethod choose ((?x INTEGER (eq ?x 1))) ?x)").unwrap();
        for corruption in 0..7 {
            let result = alter_state(&engine, |state| {
                let method = method(state).unwrap();
                match corruption {
                    0 => method["parameter_queries"] = serde_json::json!([]),
                    1 => method["wildcard_type_restrictions"] = serde_json::json!(["SYMBOL"]),
                    2 => method["wildcard_query"] = method["parameter_queries"][0].clone(),
                    4 => {
                        method["parameter_queries"][0]["FunctionCall"]["name"] =
                            serde_json::json!("bind");
                    }
                    5 => {
                        method["parameter_queries"][0]["FunctionCall"]["args"][0]["Variable"][0] =
                            serde_json::json!("missing");
                    }
                    6 => {
                        let call = &mut method["parameter_queries"][0]["FunctionCall"];
                        call["name"] = serde_json::json!("return");
                        call["args"] = serde_json::json!([]);
                    }
                    _ => {
                        let call = &mut method["parameter_queries"][0]["FunctionCall"];
                        call["name"] = serde_json::json!("break");
                        call["args"] = serde_json::json!([]);
                    }
                }
            });
            let expected = match corruption {
                0 => "inconsistent method queries",
                1 | 2 => "wildcard restrictions without a wildcard parameter",
                4 => "GENRCPSR12",
                5 => "PRCCODE3",
                6 => "[PRCDRPSR2] The return function",
                _ => "PRCDRPSR2",
            };
            assert!(
                matches!(result, Err(SerializationError::InvalidState(message)) if message.contains(expected)),
                "corruption {corruption}"
            );
        }
    }

    #[test]
    fn snapshots_reject_method_indices_that_are_not_unique_or_can_be_assigned_again() {
        let engine =
            Engine::with_rules("(defmethod f 2 ((?x INTEGER)) 1) (defmethod f 1 ((?x FLOAT)) 2)")
                .unwrap();
        for (first, next_index, valid) in [
            (2, 3, true),
            (2, i32::MAX, true),
            (i32::MAX, i32::MAX, true),
            (1, 3, false),
            (0, 3, false),
            (2, 2, false),
            (2, 0, false),
        ] {
            let result = alter_state(&engine, |state| {
                let generic = &mut state["generics"]["generics"][0][1][0][1];
                assert_eq!(generic["methods"][0]["index"], 2);
                generic["methods"][0]["index"] = serde_json::json!(first);
                generic["next_index"] = serde_json::json!(next_index);
            });
            assert_eq!(result.is_ok(), valid, "{first} {next_index}");
        }
    }

    #[test]
    fn snapshots_reject_iterator_binds_even_in_unexecuted_callable_bodies() {
        fn replace_bind_target(value: &mut serde_json::Value) -> usize {
            if let Some(call) = value.get_mut("FunctionCall") {
                if call["name"] == "bind" {
                    assert_eq!(call["args"][0]["Variable"][0], "scratch");
                    call["args"][0]["Variable"][0] = serde_json::json!("i");
                    return 1;
                }
            }
            match value {
                serde_json::Value::Array(entries) => {
                    entries.iter_mut().map(replace_bind_target).sum()
                }
                serde_json::Value::Object(entries) => {
                    entries.values_mut().map(replace_bind_target).sum()
                }
                _ => 0,
            }
        }

        for definition in ["deffunction keep", "defmethod keep 1"] {
            for (body, diagnostic) in [
                ("(loop-for-count (?i 2 1) (bind ?scratch 9))", "PRCDRPSR1"),
                ("(progn$ (?i (create$)) (bind ?scratch 9))", "MULTIFUN2"),
                ("(foreach ?i (create$) (bind ?scratch 9))", "MULTIFUN2"),
            ] {
                let engine = Engine::with_rules(&format!("({definition} () {body} 7)")).unwrap();
                // These empty loops never reach the evaluator's runtime guard.
                // A checksummed payload must still obey source-time protection.
                let result = alter_state(&engine, |state| {
                    assert_eq!(replace_bind_target(state), 1);
                });
                assert!(
                    matches!(result, Err(SerializationError::InvalidState(message)) if message.contains(diagnostic)),
                    "{definition}: {body}"
                );
            }
        }
    }

    /// Whether a loop was written as `foreach` only matters to its errors, and a
    /// snapshot has no place for it: the restored loop is a `progn$`.
    #[test]
    fn a_snapshot_does_not_say_that_a_loop_is_a_foreach() {
        fn has_name(value: &serde_json::Value) -> bool {
            match value {
                serde_json::Value::Array(entries) => entries.iter().any(has_name),
                serde_json::Value::Object(entries) => {
                    entries.contains_key("foreach") || entries.values().any(has_name)
                }
                _ => false,
            }
        }
        // One loop is stored as an action and one as an expression.
        let mut engine = Engine::with_rules(
            "(deffunction each (?list) (foreach ?x ?list ?x))
             (defrule r (list $?l) (test (foreach ?x ?l ?x)) => (foreach ?x ?l ?x))",
        )
        .unwrap();
        let error = |engine: &mut Engine| engine.eval_str("(each 1)").unwrap_err().to_string();
        assert!(error(&mut engine).contains("`foreach`"));
        let mut restored = alter_state(&engine, |state| assert!(!has_name(state))).unwrap();
        assert!(error(&mut restored).contains("`progn$`"));
        let last = restored.eval_str("(each (create$ 1 2))");
        assert!(matches!(last, Ok(Value::Integer(2))), "{last:?}");
    }

    #[test]
    fn snapshot_rejects_nonroot_root_without_panicking() {
        let engine = Engine::with_rules("(defrule ready (ready) =>)").unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            alter_state(&engine, |state| {
                let nonroot = state["rete"]["beta"]["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|entry| entry[1].get("Root").is_none())
                    .unwrap()[0]
                    .clone();
                state["rete"]["beta"]["root_id"] = nonroot;
            })
        }));
        assert!(
            result.is_ok(),
            "invalid root must return an error, not unwind"
        );
        assert!(matches!(
            result.unwrap(),
            Err(SerializationError::InvalidState(_))
        ));
    }

    #[test]
    fn blocked_negative_cannot_retain_output_token() {
        let mut engine =
            Engine::with_rules("(defrule choose (not (blocker)) => (assert (selected)))").unwrap();
        let bytes = engine.serialize(SerializationFormat::Json).unwrap();
        let mut unblocked: serde_json::Value =
            serde_json::from_slice(&bytes[HEADER_LEN..]).unwrap();
        engine
            .assert_ordered("blocker", Vec::<Value>::new())
            .unwrap();
        let bytes = engine.serialize(SerializationFormat::Json).unwrap();
        let blocked: serde_json::Value = serde_json::from_slice(&bytes[HEADER_LEN..]).unwrap();
        // Retain the earlier pass-through token/activation, but supply the real
        // blocker and its complete alpha/negative reverse memberships.
        unblocked["fact_base"] = blocked["fact_base"].clone();
        unblocked["symbol_table"] = blocked["symbol_table"].clone();
        unblocked["rete"]["alpha"] = blocked["rete"]["alpha"].clone();
        unblocked["rete"]["beta"]["match_memories"] =
            blocked["rete"]["beta"]["match_memories"].clone();
        let bytes = envelope(
            serde_json::to_vec(&unblocked).unwrap(),
            SerializationFormat::Json,
        )
        .unwrap();
        match Engine::deserialize(&bytes, SerializationFormat::Json) {
            Err(SerializationError::InvalidState(_)) => {}
            Ok(mut restored) => panic!(
                "blocked negative snapshot accepted; incorrect firings: {}",
                restored.run(RunLimit::Unlimited).unwrap().rules_fired
            ),
            Err(error) => panic!("expected invalid state error, got {error}"),
        }
    }

    /// Only a reset bars a match, and only the one before a leading negation with a test
    /// CE that failed.
    #[test]
    fn a_match_is_barred_only_before_a_leading_negation_with_a_test() {
        type Change = fn(&mut serde_json::Value);
        fn barred(state: &mut serde_json::Value, memory: usize) -> &mut serde_json::Value {
            &mut state["rete"]["beta"]["match_memories"][memory]["barred"]
        }
        let engine = Engine::with_rules(
            "(defglobal ?*on* = 0)
             (defrule left-alone (not (a)) (test (> ?*on* 0)) =>)
             (defrule untested (not (b)) =>)
             (defrule tested (c) (not (a)) (test (> ?*on* 0)) =>)
             (deffacts d (c))",
        )
        .unwrap();
        let restored = alter_state(&engine, |state| {
            assert!(!barred(state, 0).is_null());
            assert!(barred(state, 1).is_null() && barred(state, 2).is_null());
        });
        assert!(restored.is_ok());
        let changes: &[Change] = &[
            |state| *barred(state, 1) = barred(state, 0).clone(),
            |state| *barred(state, 2) = barred(state, 0).clone(),
            |state| {
                let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
                let tested = |it: &&mut serde_json::Value| it[1]["Negative"]["matches"] == 2;
                let parent =
                    nodes.iter_mut().find(tested).unwrap()[1]["Negative"]["parent"].clone();
                let owned = |it: &&serde_json::Value| it["value"]["owner_node"] == parent;
                let tokens = state["rete"]["token_store"]["tokens"].as_array().unwrap();
                let index = tokens.iter().position(|it| owned(&it)).unwrap();
                let version = tokens[index]["version"].clone();
                *barred(state, 2) = serde_json::json!({"idx": index, "version": version});
            },
            |state| {
                let unprimed = &state["rete"]["beta"]["match_memories"][0]["id"];
                assert_eq!(*unprimed, 0);
                let nodes = state["rete"]["beta"]["nodes"].as_array().unwrap();
                let first = nodes.iter().find(|it| it[1]["Negative"]["matches"] == 0);
                let first = first.unwrap()[0].clone();
                state["rete"]["unprimed"] = serde_json::json!([first]);
            },
        ];
        for (index, change) in changes.iter().enumerate() {
            let result = alter_state(&engine, change);
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "change {index}: {:?}",
                result.err()
            );
        }
    }

    #[test]
    fn compiler_allocator_must_match_runtime_rule_capacity() {
        for source in ["", "(defrule ready (ready) =>)"] {
            let engine = Engine::with_rules(source).unwrap();
            for next in [1000, u32::MAX - 1] {
                let result = alter_state(&engine, |state| {
                    state["compiler"]["next_rule_id"] = serde_json::json!(next);
                });
                assert!(matches!(result, Err(SerializationError::InvalidState(_))), "forged allocator {next} must not make the next load allocate a huge sparse index");
            }
        }
    }

    #[test]
    fn timestamp_exhaustion_is_fallible_and_remains_persistable() {
        let engine = Engine::with_rules("").unwrap();
        let mut restored = alter_state(&engine, |state| {
            state["fact_base"]["next_timestamp"] = serde_json::json!(u64::MAX - 1);
        })
        .unwrap();
        let last = restored
            .assert_ordered("last", Vec::<Value>::new())
            .unwrap();
        let failure = restored
            .assert_ordered("overflow", Vec::<Value>::new())
            .unwrap_err();
        assert!(matches!(
            failure,
            crate::EngineError::FactTimestampExhausted(_)
        ));
        assert!(failure.to_string().contains("reset the engine"));
        assert!(restored.find_facts("overflow").unwrap().is_empty());
        assert!(!restored.declares_relation("overflow", ModuleId::MAIN));
        assert!(restored.get_fact(last).unwrap().is_some());
        // Existing duplicates require no new timestamp.
        restored.set_fact_duplication(false);
        assert_eq!(
            restored
                .assert_ordered("last", Vec::<Value>::new())
                .unwrap(),
            last
        );
        for &format in SerializationFormat::ALL {
            let bytes = restored.serialize(format).unwrap();
            let mut again = Engine::deserialize(&bytes, format).unwrap();
            assert!(again
                .assert_ordered("overflow", Vec::<Value>::new())
                .is_err());
            // Host handles belong to their restored engine; resolve afresh.
            let restored_last = again.find_facts("last").unwrap()[0].0;
            again.retract(restored_last).unwrap();
            again.reset().unwrap();
            again
                .assert_ordered("after-reset", Vec::<Value>::new())
                .unwrap();
        }
    }

    #[test]
    fn public_fact_indices_preserve_wide_snapshot_chronology() {
        let engine = Engine::with_rules(
            "(deftemplate item (slot value))
             (defrule index =>
               (do-for-fact ((?f item)) TRUE (printout t (fact-index ?f) crlf)))",
        )
        .unwrap();
        let maximum = u64::try_from(i64::MAX).unwrap();
        for timestamp in [maximum - 1, maximum, maximum + 1, u64::MAX - 1] {
            let mut wide = alter_state(&engine, |state| {
                state["fact_base"]["next_timestamp"] = serde_json::json!(timestamp);
            })
            .unwrap();
            wide.assert_template("item", &["value"], [7_i64]).unwrap();

            for &format in SerializationFormat::ALL {
                let mut restored =
                    Engine::deserialize(&wide.serialize(format).unwrap(), format).unwrap();
                assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
                if timestamp <= maximum {
                    assert!(restored.action_diagnostics().is_empty());
                    assert_eq!(restored.get_output("t").unwrap(), format!("{timestamp}\n"));
                } else {
                    assert!(matches!(restored.action_diagnostics(),
                        [crate::ActionError::Evaluator(crate::evaluator::EvalError::UnsupportedOperation {
                            operation, reason, ..
                        })] if operation == "fact-index" && reason.contains("signed 64-bit")));
                    assert_eq!(restored.get_output("t").unwrap_or(""), "");
                }
                // Introspection overflow does not corrupt or invalidate the
                // supported u64 chronology, even at assertion exhaustion.
                let mut again =
                    Engine::deserialize(&restored.serialize(format).unwrap(), format).unwrap();
                let handle = again.facts().unwrap().next().unwrap().0;
                again.retract(handle).unwrap();
                again.reset().unwrap();
                again.assert_template("item", &["value"], [8_i64]).unwrap();
                assert_eq!(again.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
                assert!(again.action_diagnostics().is_empty());
                assert_eq!(again.get_output("t").unwrap(), "1\n");
            }
        }
    }

    #[test]
    fn exhausted_initial_fact_installation_does_not_adopt_a_user_fact() {
        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .assert_ordered("initial-fact", Vec::<Value>::new())
            .unwrap();
        let mut restored = alter_state(&engine, |state| {
            state["fact_base"]["next_timestamp"] = serde_json::json!(u64::MAX);
        })
        .unwrap();
        assert!(matches!(
            restored.ensure_initial_fact(),
            Err(crate::EngineError::FactTimestampExhausted(_))
        ));
        assert!(restored.initial_fact_id.is_none());
        assert_eq!(restored.fact_count(), 1);
        assert_eq!(restored.facts().unwrap().count(), 1);
        for &format in SerializationFormat::ALL {
            let again = Engine::deserialize(&restored.serialize(format).unwrap(), format).unwrap();
            assert!(again.initial_fact_id.is_none());
            assert_eq!(again.fact_count(), 1);
        }
    }

    #[test]
    fn rhs_assertion_stops_at_timestamp_exhaustion_without_wrapping() {
        for (definition, first, second) in [
            ("", "(first 1)", "(second 2)"),
            (
                "(deftemplate item (slot value))",
                "(item (value 1))",
                "(item (value 2))",
            ),
        ] {
            let source = format!("{definition} (defrule create => (assert {first}) (assert {second}) (printout t after crlf))");
            let engine = Engine::with_rules(&source).unwrap();
            let mut restored = alter_state(&engine, |state| {
                state["fact_base"]["next_timestamp"] = serde_json::json!(u64::MAX - 1);
            })
            .unwrap();
            let before = restored.facts().unwrap().count();
            let run = restored.run(RunLimit::Unlimited).unwrap();
            assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
            assert_eq!(restored.facts().unwrap().count(), before + 1);
            assert!(restored.action_diagnostics()[0]
                .to_string()
                .contains("timestamp capacity exhausted"));
            assert!(restored.get_output("t").map_or(true, str::is_empty));
            let bytes = restored.serialize(SerializationFormat::Cbor).unwrap();
            Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
        }
    }

    #[test]
    fn exhausted_modify_keeps_original_fact_and_stops_rhs() {
        for (definition, seed, pattern, replacement) in [
            ("", "(item 1)", "(item ?value)", ""),
            (
                "(deftemplate item (slot value))",
                "(item (value 1))",
                "(item (value ?value))",
                "(value 2)",
            ),
        ] {
            let source = format!("{definition} (deffacts seed {seed}) (defrule change ?fact <- {pattern} => (modify ?fact {replacement}) (assert (after)))");
            let engine = Engine::with_rules(&source).unwrap();
            let mut restored = alter_state(&engine, |state| {
                state["fact_base"]["next_timestamp"] = serde_json::json!(u64::MAX);
            })
            .unwrap();
            let before: Vec<_> = restored
                .facts()
                .unwrap()
                .map(|(id, fact)| (id, fact.clone()))
                .collect();
            let run = restored.run(RunLimit::Unlimited).unwrap();
            assert_eq!(run.halt_reason, crate::HaltReason::ActionError);
            assert_eq!(run.rules_fired, 1);
            assert!(restored.action_diagnostics()[0]
                .to_string()
                .contains("timestamp capacity exhausted"));
            let after: Vec<_> = restored.facts().unwrap().collect();
            assert_eq!(after.len(), before.len());
            for (id, fact) in before {
                assert!(restored.get_fact(id).unwrap().unwrap().structural_eq(&fact));
            }
            assert!(restored.find_facts("after").unwrap().is_empty());
            let bytes = restored.serialize(SerializationFormat::Cbor).unwrap();
            Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
        }
    }

    #[test]
    fn beta_node_exhaustion_preserves_old_rule_and_all_or_variants() {
        let engine = Engine::with_rules(
            "(deffacts seed (ready)) (defrule choose (ready) => (printout t old crlf))",
        )
        .unwrap();
        for (next, replacement) in [
            (
                u32::MAX - 1,
                "(defrule choose (different) => (printout t new crlf))",
            ),
            // Each arm fits separately; the complete replacement does not.
            (
                u32::MAX - 3,
                "(defrule choose (or (different) (another)) => (printout t new crlf))",
            ),
            (u32::MAX, "(defrule choose => (printout t new crlf))"),
            (
                u32::MAX - 4,
                "(defrule choose (not (and (different) (another))) => (printout t new crlf))",
            ),
        ] {
            let mut restored = alter_state(&engine, |state| {
                state["rete"]["beta"]["next_node_id"] = serde_json::json!(next);
            })
            .unwrap();
            let errors = restored.load_str(replacement).unwrap_err();
            assert!(
                errors
                    .iter()
                    .any(|error| error.to_string().contains("remaining beta node IDs")),
                "{errors:?}"
            );
            assert_eq!(restored.rules().len(), 1);
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            assert_eq!(restored.get_output("t"), Some("old\n"));
            let bytes = restored.serialize(SerializationFormat::Cbor).unwrap();
            Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
        }
        // The last ID can be allocated once; a subsequent load fails without
        // wrapping onto an existing node. The first unconditional rule needs a
        // node for its empty LHS beside its terminal.
        let mut restored = alter_state(&engine, |state| {
            state["rete"]["beta"]["next_node_id"] = serde_json::json!(u32::MAX - 2);
        })
        .unwrap();
        restored
            .load_str("(defrule final => (printout t final crlf))")
            .unwrap();
        assert!(restored.load_str("(defrule overflow =>)").is_err());
        assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
        let bytes = restored.serialize(SerializationFormat::Cbor).unwrap();
        Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
    }

    #[test]
    fn module_allocator_must_match_dense_registry() {
        let engine = Engine::with_rules("(defmodule A) (defmodule B)").unwrap();
        for next in [1, 1000, u32::MAX - 1, u32::MAX] {
            let result = alter_state(&engine, |state| {
                state["module_registry"]["next_id"] = serde_json::json!(next);
            });
            assert!(matches!(result, Err(SerializationError::InvalidState(_))));
        }
        let bytes = engine.serialize(SerializationFormat::Cbor).unwrap();
        let mut restored = Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
        restored.load_str("(defmodule C)").unwrap();
    }

    #[test]
    fn versioned_envelope_rejects_unknown_corrupt_and_mismatched_inputs() {
        let engine = Engine::new(EngineConfig::default());
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut changed = bytes.clone();
            changed[8..10].copy_from_slice(&(SCHEMA_VERSION + 1).to_le_bytes());
            assert!(matches!(
                Engine::deserialize(&changed, format),
                Err(SerializationError::UnsupportedVersion(version)) if version == SCHEMA_VERSION + 1
            ));
            changed = bytes.clone();
            changed[11] = 1;
            assert!(matches!(
                Engine::deserialize(&changed, format),
                Err(SerializationError::UnsupportedCapabilities(1))
            ));
            // The other supported codec, and the IDs of removed codecs.
            for codec in [3 - bytes[10], 0, 3, 4] {
                changed = bytes.clone();
                changed[10] = codec;
                assert!(matches!(
                    Engine::deserialize(&changed, format),
                    Err(SerializationError::WrongFormat(_))
                ));
            }
            changed = bytes.clone();
            *changed.last_mut().unwrap() ^= 1;
            assert!(matches!(
                Engine::deserialize(&changed, format),
                Err(SerializationError::ChecksumMismatch)
            ));
            changed = bytes.clone();
            changed.push(0);
            assert!(matches!(
                Engine::deserialize(&changed, format),
                Err(SerializationError::Decode(_))
            ));
            assert!(matches!(
                Engine::deserialize(&bytes[..HEADER_LEN - 1], format),
                Err(SerializationError::Decode(_))
            ));
            let mut payload = bytes[HEADER_LEN..].to_vec();
            payload.push(0);
            let changed = envelope(payload, format).unwrap();
            assert!(
                matches!(
                    Engine::deserialize(&changed, format),
                    Err(SerializationError::Decode(_))
                ),
                "codec must reject trailing data: {format:?}"
            );
        }
        assert!(matches!(
            Engine::deserialize(&vec![0; MAX_SNAPSHOT_BYTES + 1], SerializationFormat::Cbor),
            Err(SerializationError::LimitExceeded(_))
        ));
    }

    #[test]
    fn legacy_raw_fixture_has_an_explicit_rejection_path() {
        #[derive(serde::Deserialize)]
        struct LegacyData {
            fact_base: serde_json::Value,
            symbol_table: SymbolTable,
        }
        let raw = include_bytes!("../tests/fixtures/snapshots/legacy-raw.cbor");
        // Verify this is a meaningful old payload, not arbitrary garbage.
        let legacy: LegacyData = decode(raw, SerializationFormat::Cbor).unwrap();
        // The relation of a fact was only a symbol.
        let slots = legacy.fact_base["facts"].as_array().unwrap().iter();
        let relations = slots
            .filter_map(|slot| slot.pointer("/value/fact/Ordered/relation"))
            .map(|relation| serde_json::from_value(relation.clone()).unwrap());
        assert_eq!(
            relations
                .filter(|&name| legacy.symbol_table.resolve_symbol_str(name) == Some("durable"))
                .count(),
            1
        );
        assert!(matches!(
            Engine::deserialize(raw, SerializationFormat::Cbor),
            Err(SerializationError::LegacySnapshot)
        ));
    }

    #[test]
    fn limits_apply_before_collection_allocation_and_recursive_decode() {
        // Hostile lengths with almost no payload must fail without reserving them.
        let mut cbor = vec![0x9b];
        cbor.extend(u64::MAX.to_be_bytes());
        assert!(matches!(
            decode::<Vec<Value>>(&cbor, SerializationFormat::Cbor),
            Err(SerializationError::LimitExceeded(_))
        ));
        for &format in SerializationFormat::ALL {
            let mut nested = Value::Integer(7);
            for _ in 0..8 {
                nested = Value::Multifield(Box::new(vec![nested].into_iter().collect()));
            }
            let valid = encode(&nested, format).unwrap();
            assert!(decode::<Value>(&valid, format)
                .unwrap()
                .structural_eq(&nested));
            for _ in 8..60 {
                nested = Value::Multifield(Box::new(vec![nested].into_iter().collect()));
            }
            let deep = encode(&nested, format).unwrap();
            assert!(
                matches!(
                    decode::<Value>(&deep, format),
                    Err(SerializationError::LimitExceeded(_))
                ),
                "{format:?}: recursive decode must retain its limit error family"
            );
        }
        // Small-budget decoder tests cover definite and indefinite collection
        // exhaustion without allocating a production-budget-sized array.
    }

    #[test]
    fn checksum_valid_but_inconsistent_graphs_are_rejected() {
        let mut engine = Engine::with_rules(
            "(defrule pick (item ?n) (not (block ?n ?reason)) => (assert (picked ?n)))",
        )
        .unwrap();
        engine
            .load_str("(assert (item 7) (block 7 a) (block 7 b))")
            .unwrap();
        for pointer in [
            "/fact_base/by_relation",
            "/rete/alpha/fact_to_memories",
            "/rete/token_store/fact_to_tokens",
        ] {
            let result = alter_state(&engine, |state| {
                *state.pointer_mut(pointer).unwrap() = if pointer.ends_with("fact_to_memories") {
                    serde_json::json!([{ "version": 0, "value": null }])
                } else {
                    serde_json::json!([])
                }
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{pointer}: {:?}",
                result.err()
            );
        }
        let result = alter_state(&engine, |state| {
            state["rete"]["beta"]["next_node_id"] = serde_json::json!(0);
        });
        assert!(matches!(result, Err(SerializationError::InvalidState(_))));
        let result = alter_state(&engine, |state| {
            state["compiler"]["shared_nodes"][0][1][0] = serde_json::json!(42);
        });
        assert!(matches!(result, Err(SerializationError::InvalidState(_))));
        // Let the second blocker decide. Only semantic validation can tell that the
        // first one is older.
        let result = alter_state(&engine, |state| {
            let second = state["rete"]["alpha"]["memories"][1]["facts"][1].clone();
            state["rete"]["beta"]["match_memories"][0]["decided"][0][1]["fact"] = second;
        });
        assert!(
            matches!(result, Err(SerializationError::InvalidState(message)) if message.contains("decides"))
        );
    }

    #[test]
    fn resume_preserves_refraction_globals_output_and_negative_transitions() {
        for &format in SerializationFormat::ALL {
            let mut original = Engine::with_rules("(defglobal ?*count* = 0) (defrule pick (item ?n) (not (block ?n ?reason)) => (bind ?*count* (+ ?*count* 1)) (assert (picked ?n)) (printout t ?n crlf))").unwrap();
            original
                .load_str("(assert (item 7) (item 8) (block 7 a) (block 7 b))")
                .unwrap();
            assert_eq!(original.run(RunLimit::Count(1)).unwrap().rules_fired, 1);
            let bytes = original.serialize(format).unwrap();
            let mut resumed = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(resumed.get_output("t"), Some("8\n"));
            assert_eq!(
                resumed.run(RunLimit::Unlimited).unwrap().rules_fired,
                0,
                "a fired activation must not reappear after restore"
            );
            let blockers: Vec<_> = resumed
                .find_facts("block")
                .unwrap()
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            resumed.retract(blockers[0]).unwrap();
            assert_eq!(resumed.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
            resumed.retract(blockers[1]).unwrap();
            assert_eq!(resumed.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            assert_eq!(resumed.get_output("t"), Some("8\n7\n"));
            assert_eq!(resumed.find_facts("picked").unwrap().len(), 2);
            assert!(matches!(
                resumed
                    .globals
                    .get(resumed.module_registry.main_module_id(), "count"),
                Some(Value::Integer(2))
            ));
            // Future compilation must use the retained, validated sharing cache.
            resumed
                .load_str("(defrule later (picked ?n) => (assert (observed ?n)))")
                .unwrap();
            assert_eq!(resumed.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
            assert_eq!(resumed.find_facts("observed").unwrap().len(), 2);
        }
    }

    #[test]
    fn nested_exists_serialize_through_the_source_nesting_limit() {
        // Each `exists` is a double negation: four source levels compile to
        // eight NCC layers, the snapshot validator's compiled bound.
        for (name, condition) in [
            ("two", "(exists (exists (a)))"),
            ("three", "(exists (exists (exists (a))))"),
            ("four", "(exists (exists (exists (exists (a)))))"),
            (
                "four-or",
                "(exists (exists (exists (exists (or (a) (b))))))",
            ),
        ] {
            let mut engine = Engine::with_rules(&format!(
                "(deffacts seed (a))
                 (defrule {name} {condition} => (printout t {name} crlf))"
            ))
            .unwrap();
            engine.reset().unwrap();
            for format in [SerializationFormat::Cbor, SerializationFormat::Json] {
                let snapshot = engine.serialize(format).unwrap();
                let mut restored = Engine::deserialize(&snapshot, format).unwrap();
                assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
                assert_eq!(
                    restored.get_output("t"),
                    Some(format!("{name}\n").as_str()),
                    "{format:?}"
                );
            }
        }
    }

    #[test]
    fn resume_preserves_exists_and_ncc_support_transitions() {
        for condition in [
            "(exists (support ?n ?reason))",
            "(not (and (support ?n ?reason) (confirmed ?reason)))",
        ] {
            let mut engine = Engine::with_rules(&format!(
                "(defrule choose (item ?n) {condition} => (assert (picked ?n)))"
            ))
            .unwrap();
            engine
                .load_str(
                    "(assert (item 7) (support 7 a) (support 7 b) (confirmed a) (confirmed b))",
                )
                .unwrap();
            let snapshot = engine.serialize(SerializationFormat::Cbor).unwrap();
            let mut restored = Engine::deserialize(&snapshot, SerializationFormat::Cbor).unwrap();
            let expected = usize::from(condition.starts_with("(exists"));
            assert_eq!(
                restored.run(RunLimit::Unlimited).unwrap().rules_fired,
                expected
            );
            let support: Vec<_> = restored
                .find_facts("support")
                .unwrap()
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            restored.retract(support[0]).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
            restored.retract(support[1]).unwrap();
            assert_eq!(
                restored.run(RunLimit::Unlimited).unwrap().rules_fired,
                1 - expected
            );
            assert_eq!(restored.find_facts("picked").unwrap().len(), 1);
        }
    }

    #[test]
    fn snapshots_preserve_float_identity_including_nan_payloads() {
        let fields = vec![
            Value::Float(f64::from_bits(0x7ff8_0000_0000_1234)),
            Value::Float(-0.0),
            Value::Float(f64::INFINITY),
        ];
        let mut engine = Engine::new(EngineConfig::default());
        let id = engine
            .assert_ordered("measurement", fields.clone())
            .unwrap();
        assert!(
            matches!(
                engine.serialize(SerializationFormat::Json),
                Err(SerializationError::Encode(_))
            ),
            "JSON must reject non-finite values explicitly"
        );
        let bytes = engine.serialize(SerializationFormat::Cbor).unwrap();
        let restored = Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
        assert!(
            restored.get_fact(id).unwrap().is_none(),
            "host handles do not survive restore"
        );
        let facts = restored.find_facts("measurement").unwrap();
        let Fact::Ordered(fact) = facts[0].1 else {
            panic!("ordered measurement");
        };
        assert!(
            fields
                .iter()
                .zip(&fact.fields)
                .all(|(expected, actual)| expected.structural_eq(actual)),
            "float bits changed in CBOR"
        );
    }

    #[test]
    fn promoted_token_indices_resume_in_birth_order_after_retraction() {
        let mut engine = Engine::with_rules(
            "(defrule pair (left ?n) (right ?v) => (printout t ?n ?v crlf) (assert (saw ?n ?v)))",
        )
        .unwrap();
        engine
            .eval_str("(assert (left 1) (left 2) (left 3) (left 4) (right a) (right b) (right c) (right d))")
            .unwrap();
        assert_eq!(engine.run(RunLimit::Count(1)).unwrap().rules_fired, 1);

        for index in ["fact_to_tokens", "parent_to_children"] {
            let result = alter_state(&engine, |state| {
                let entries = state["rete"]["token_store"][index].as_array_mut().unwrap();
                let promoted = entries
                    .iter_mut()
                    .find(|entry| entry[1].as_array().unwrap().len() >= 3)
                    .unwrap();
                promoted[1].as_array_mut().unwrap().pop();
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{index}"
            );
        }

        let mut copies: Vec<_> = SerializationFormat::ALL
            .iter()
            .map(|&format| Engine::deserialize(&engine.serialize(format).unwrap(), format).unwrap())
            .collect();
        copies.push(
            alter_state(&engine, |state| {
                for index in ["fact_to_tokens", "parent_to_children"] {
                    for entry in state["rete"]["token_store"][index].as_array_mut().unwrap() {
                        entry[1].as_array_mut().unwrap().reverse();
                    }
                }
            })
            .unwrap(),
        );
        let mut expected = None;
        for current in std::iter::once(&mut engine).chain(&mut copies) {
            current.eval_str("(retract 2 6)").unwrap();
            current.eval_str("(assert (left 5) (right e))").unwrap();
            let run = current.run(RunLimit::Unlimited).unwrap();
            assert_eq!(run.halt_reason, crate::execution::HaltReason::AgendaEmpty);
            assert_eq!(run.rules_fired, 15);
            assert!(current.action_diagnostics().is_empty());
            let ordered: Vec<_> = current
                .fact_listing()
                .into_iter()
                .map(|(id, fact)| (id, current.format_fact(fact).unwrap()))
                .collect();
            let result = (current.get_output("t").unwrap().to_owned(), ordered);
            assert_eq!(&result, expected.get_or_insert_with(|| result.clone()));
            assert_eq!(current.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
        }
    }

    #[test]
    fn duplicate_persisted_entries_are_rejected_instead_of_overwritten() {
        let mut engine = Engine::with_rules(
            "(defrule pick (item ?n) (not (block ?n ?reason)) => (assert (picked ?n)))",
        )
        .unwrap();
        engine
            .load_str("(assert (item 7) (item 8) (block 7 a) (block 7 b))")
            .unwrap();
        for pointer in [
            "/compiler/shared_nodes",
            "/rete/beta/memories/0/tokens",
            "/rete/beta/match_memories/0/decided",
            "/rete/beta/memories/1/var_indices",
            "/rete/agenda/ordering",
            "/rete/token_store/fact_to_tokens",
            "/rete/token_store/fact_to_tokens/0/1",
            "/rete/token_store/parent_to_children",
            "/rete/token_store/parent_to_children/0/1",
        ] {
            let result = alter_state(&engine, |state| {
                let entries = state.pointer_mut(pointer).unwrap().as_array_mut().unwrap();
                let duplicate = entries[0].clone();
                entries.push(duplicate);
            });
            assert!(
                matches!(result, Err(SerializationError::Decode(message)) if message.contains("duplicate")),
                "{pointer}"
            );
        }
    }

    #[test]
    fn saved_reverse_keys_must_match_the_agenda_before_they_are_discarded() {
        let mut engine = Engine::with_rules("(defrule each (item ?) =>)").unwrap();
        engine.assert_ordered("item", 1_i64).unwrap();
        engine.assert_ordered("item", 2_i64).unwrap();
        for change in 0..3 {
            let result = alter_state(&engine, |state| {
                let keys = state["rete"]["agenda"]["id_to_key"].as_array_mut().unwrap();
                assert_eq!(keys.len(), 3); // sentinel and two live slots
                match change {
                    0 => {
                        keys.pop();
                    }
                    1 => keys.swap(1, 2),
                    _ => keys.push(keys[1].clone()),
                }
            });
            assert!(matches!(
                result,
                Err(SerializationError::Decode(message)) if message.contains("agenda reverse keys")
            ));
        }
    }

    #[test]
    fn corrupt_runtime_metadata_and_ordering_are_rejected() {
        let mut engine = Engine::with_rules("(deftemplate item (slot value)) (defglobal ?*count* = 0) (defrule pick (item (value ?n)) => (bind ?*count* (+ ?*count* 1)))").unwrap();
        engine
            .load_str("(assert (item (value 1)) (item (value 2)))")
            .unwrap();
        for (pointer, value) in [
            ("/module_registry/next_id", serde_json::json!(0)),
            ("/module_registry/current_module", serde_json::json!(99)),
            ("/global_modules", serde_json::json!([])),
            ("/template_defs/1/value/defaults", serde_json::json!([])),
            ("/rete/agenda/strategy", serde_json::json!("Breadth")),
            ("/config/strategy", serde_json::json!("Breadth")),
        ] {
            let result = alter_state(&engine, |state| {
                *state.pointer_mut(pointer).expect(pointer) = value;
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{pointer}: {:?}",
                result.err()
            );
        }
        let result = alter_state(&engine, |state| {
            state["unknown_application_state"] = serde_json::json!("must not disappear");
        });
        assert!(
            matches!(result, Err(SerializationError::Decode(message)) if message.contains("unknown field"))
        );
    }

    #[test]
    fn malformed_template_type_metadata_and_defaults_are_rejected() {
        let engine = Engine::with_rules("(deftemplate item (slot n (type NUMBER)))").unwrap();
        for allowed in [
            serde_json::json!([]),
            serde_json::json!([[]]),
            serde_json::json!([["Integer", "Integer"]]),
            serde_json::json!([["Float", "Integer"]]),
        ] {
            let result = alter_state(&engine, |state| {
                state["template_defs"][1]["value"]["allowed_types"] = allowed.clone();
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "accepted {allowed}: {:?}",
                result.err()
            );
        }
        let result = alter_state(&engine, |state| {
            state["template_defs"][1]["value"]["defaults"][0] =
                serde_json::to_value(Value::String(
                    ferric_rules_core::FerricString::new(
                        "wrong",
                        ferric_rules_core::StringEncoding::Utf8,
                    )
                    .unwrap(),
                ))
                .unwrap();
        });
        assert!(
            matches!(result, Err(SerializationError::InvalidState(message)) if message.contains("allowed types"))
        );
    }

    #[test]
    fn restored_live_and_dormant_template_facts_obey_declared_types() {
        for reset in [false, true] {
            for (slots, values) in [
                ("(slot n (type NUMBER) (default ?NONE))", "(n 2.5)"),
                ("(multislot n (type NUMBER) (default ?NONE))", "(n 1 2.5)"),
            ] {
                let mut engine = Engine::new(EngineConfig::default());
                engine
                    .load_str(&format!(
                        "(deftemplate item {slots}) (deffacts seed (item {values}))"
                    ))
                    .unwrap();
                if reset {
                    engine.reset().unwrap();
                }
                let result = alter_state(&engine, |state| {
                    state["template_defs"][1]["value"]["allowed_types"] =
                        serde_json::json!([["Integer"]]);
                });
                assert!(
                    matches!(result, Err(SerializationError::InvalidState(message)) if message.contains("allowed types")),
                    "{slots}, reset={reset}"
                );
            }
        }
    }

    #[test]
    fn writes_reject_unsupported_values_and_limits_before_returning_bytes() {
        let mut engine = Engine::new(EngineConfig::default());
        // Deliberately corrupt internal state: the public host boundary now
        // rejects this value before assertion, independently of persistence.
        let relation = main_relation(&mut engine, "broken");
        engine
            .declare_implicit_template("broken", ModuleId::MAIN)
            .unwrap();
        engine
            .assert_fact_internal(Fact::Ordered(ferric_rules_core::OrderedFact {
                relation,
                fields: smallvec::smallvec![Value::String(ferric_rules_core::FerricString::Ascii(
                    vec![0xff].into_boxed_slice()
                ))],
            }))
            .unwrap();
        assert!(
            matches!(engine.serialize(SerializationFormat::Cbor), Err(SerializationError::Encode(message)) if message.contains("ASCII"))
        );
        let mut engine = Engine::new(EngineConfig::default());
        let mut value = Value::Integer(7);
        for _ in 0..33 {
            value = Value::Multifield(Box::new(vec![value].into_iter().collect()));
        }
        let relation = main_relation(&mut engine, "deep");
        engine
            .declare_implicit_template("deep", ModuleId::MAIN)
            .unwrap();
        engine
            .assert_fact_internal(Fact::Ordered(ferric_rules_core::OrderedFact {
                relation,
                fields: smallvec::smallvec![value],
            }))
            .unwrap();
        assert!(matches!(
            engine.serialize(SerializationFormat::Cbor),
            Err(SerializationError::LimitExceeded("32-level value"))
        ));
        let mut engine = Engine::with_rules("(defglobal ?*value* = 0)").unwrap();
        engine.globals.set(
            engine.module_registry.main_module_id(),
            "value",
            Value::Multifield(Box::new(
                vec![Value::ExternalAddress(ferric_rules_core::ExternalAddress {
                    type_id: ferric_rules_core::ExternalTypeId(1),
                    token: 42,
                })]
                .into_iter()
                .collect(),
            )),
        );
        assert!(matches!(
            engine.serialize(SerializationFormat::Cbor),
            Err(SerializationError::ExternalAddressPresent)
        ));
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .assert_ordered(
                "large",
                vec![Value::String(ferric_rules_core::FerricString::Utf8(
                    "x".repeat(MAX_SNAPSHOT_BYTES).into_boxed_str(),
                ))],
            )
            .unwrap();
        assert!(matches!(
            engine.serialize(SerializationFormat::Cbor),
            Err(SerializationError::LimitExceeded("16 MiB byte"))
        ));
    }

    #[test]
    fn complete_compiler_caches_preserve_distinct_paths_with_shared_prefixes() {
        let mut engine = Engine::with_rules("(defrule first (edge 1 ?x) => (assert (first ?x))) (defrule second (edge 1 2) => (assert (second)))").unwrap();
        engine.load_str("(assert (edge 1 2))").unwrap();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
            restored
                .load_str("(defrule third (edge 1 ?x) => (assert (third ?x))) (assert (edge 1 3))")
                .unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 3);
            assert_eq!(restored.find_facts("first").unwrap().len(), 2);
            assert_eq!(restored.find_facts("second").unwrap().len(), 1);
            assert_eq!(restored.find_facts("third").unwrap().len(), 2);
        }
        for pointer in ["/compiler/alpha_path_cache", "/compiler/shared_nodes"] {
            let result = alter_state(&engine, |state| {
                state
                    .pointer_mut(pointer)
                    .unwrap()
                    .as_array_mut()
                    .unwrap()
                    .pop()
                    .unwrap();
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{pointer}"
            );
        }
    }

    #[test]
    fn source_rule_or_variants_resume_and_are_replaced_together() {
        let mut engine = Engine::with_rules(
            "(defrule select (or (candidate a ?n) (candidate b ?n)) => (assert (selected old ?n)))",
        )
        .unwrap();
        engine
            .load_str("(assert (candidate a 1) (candidate b 2))")
            .unwrap();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
            assert_eq!(restored.find_facts("selected").unwrap().len(), 2);
            restored
                .load_str("(defrule select (candidate c ?n) => (assert (selected new ?n)))")
                .unwrap();
            restored
                .load_str("(assert (candidate a 3) (candidate b 4) (candidate c 5))")
                .unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            assert_eq!(restored.find_facts("selected").unwrap().len(), 3);
            let bytes = restored.serialize(format).unwrap();
            let mut resumed = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(resumed.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
        }
    }

    #[test]
    fn distinct_terminals_cannot_share_an_executable_rule_id() {
        let engine = Engine::with_rules("(defrule select (or (a) (b)) =>)").unwrap();
        let result = alter_state(&engine, |state| {
            let nodes = state
                .pointer_mut("/rete/beta/nodes")
                .unwrap()
                .as_array_mut()
                .unwrap();
            let mut terminals = nodes
                .iter_mut()
                .filter_map(|entry| entry[1].get_mut("Terminal"));
            let first_rule = terminals.next().unwrap()["rule"].clone();
            terminals.next().unwrap()["rule"] = first_rule;
        });
        assert!(
            matches!(result, Err(SerializationError::InvalidState(message)) if message.contains("terminal"))
        );
    }

    fn schema_one_fixture_engine() -> Engine {
        let mut engine =
            Engine::with_rules(include_str!("../tests/fixtures/snapshots/schema-1.clp")).unwrap();
        engine.set_focus("WORK").unwrap();
        assert_eq!(engine.run(RunLimit::Count(1)).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("done 3\n"));
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(1))));
        engine
    }

    fn verify_schema_one_resume(mut engine: Engine) {
        assert_eq!(engine.facts().unwrap().count(), 4);
        assert_eq!(engine.get_output("t"), Some("done 3\n"));
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(1))));
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("done 3\ndone 1\n"));
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(2))));
        let blocker = engine.find_facts("blocked").unwrap()[0].0;
        engine.retract(blocker).unwrap();
        engine.set_focus("WORK").unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("done 3\ndone 1\ndone 2\n"));
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(3))));
        assert_eq!(engine.facts().unwrap().count(), 3);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
        for (id, _) in engine.facts().unwrap() {
            let state = engine.get_fact_slot_by_name(id, "state").unwrap();
            let Value::Symbol(state) = state else {
                panic!("item state must be a symbol")
            };
            assert_eq!(engine.symbol_table.resolve_symbol_str(*state), Some("done"));
        }
        engine.reset().unwrap();
        engine.set_focus("WORK").unwrap();
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(0))));
        assert_eq!(engine.facts().unwrap().count(), 4);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(2))));
    }

    #[test]
    fn committed_schema_one_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-1.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(1))
        ));
    }

    #[test]
    fn schema_one_fixture_source_has_expected_resume_behavior() {
        let engine = schema_one_fixture_engine();
        let bytes = engine.serialize(SerializationFormat::Cbor).unwrap();
        let restored = Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
        verify_schema_one_resume(restored);
    }

    fn verify_cardinality_resume(mut engine: Engine) {
        assert_eq!(engine.get_output("t"), Some("one field\n"));
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(2))));
        // Restored compiled paths must reject new facts of the wrong width.
        engine.load_str("(assert (row) (row c d))").unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
        engine.load_str("(assert (row c))").unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(3))));
        // Later compilation also preserves the guard while backfilling facts.
        engine
            .load_str("(defrule later (row ?x&~z) => (printout t later crlf))")
            .unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 3);
        engine.load_str("(assert (row d e f))").unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
        engine.reset().unwrap();
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(0))));
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 4);
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(2))));
        assert!(engine.action_diagnostics().is_empty());
    }

    #[test]
    fn ordered_cardinality_roundtrips_in_all_snapshot_formats() {
        let mut engine = Engine::with_rules(
            r#"(defglobal ?*seen* = 0)
            (deffacts rows (row a) (row b) (row a b))
            (defrule observe
              (row ?)
              =>
              (bind ?*seen* (+ ?*seen* 1))
              (printout t "one field" crlf))"#,
        )
        .unwrap();
        assert_eq!(engine.run(RunLimit::Count(1)).unwrap().rules_fired, 1);
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            verify_cardinality_resume(Engine::deserialize(&bytes, format).unwrap());
        }
    }

    /// Source of the committed schema-26 fixture: ordered and template splits,
    /// one fired, dormant field disjunctions, and executable seed initializers.
    /// The engine keeps the default UTF-8 encoding, like most stored snapshots.
    fn split_fixture_engine() -> Engine {
        let mut config = EngineConfig::default();
        config.max_partial_matches = NonZeroUsize::new(300);
        config.max_split_attempts = NonZeroUsize::new(400);
        let source = include_str!("../tests/fixtures/snapshots/schema-26.clp");
        let mut engine = Engine::with_rules_config(source, config).unwrap();
        // The limited run suspends in this module and leaves MAIN current.
        engine.load_str("(defmodule FIXTURE-SUSPENDED)").unwrap();
        assert_eq!(engine.run(RunLimit::Count(1)).unwrap().rules_fired, 1);
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(1))));
        // The second and third of these have joins that see the older matches in an
        // order of their own, the last one in an order copied from the second.
        engine
            .load_str(
                "(defrule fixture-share-late
                   (fixture-share ?late ?) (fixture-share-go ?)
                   => (printout t \"late \" ?late crlf))
                 (defrule fixture-share-turned
                   (fixture-share ?late ?) (fixture-share-turned)
                   => (printout t \"turned \" ?late crlf))
                 (assert (fixture-share 4 5))
                 (defrule fixture-share-again
                   (fixture-share ?late ?) (fixture-share-again)
                   => (printout t \"again \" ?late crlf))",
            )
            .unwrap();
        engine
    }

    /// Source of the second committed schema-26 fixture, for the text that only
    /// an ASCII-mode engine stores.
    fn ascii_fixture_engine() -> Engine {
        Engine::with_rules_config(
            include_str!("../tests/fixtures/snapshots/schema-26-ascii.clp"),
            EngineConfig::ascii(),
        )
        .unwrap()
    }

    fn integer_rows(engine: &Engine, relation: &str) -> Vec<Vec<i64>> {
        let mut rows: Vec<Vec<i64>> = engine
            .find_facts(relation)
            .unwrap()
            .into_iter()
            .map(|(_, fact)| match fact {
                Fact::Ordered(fact) => fact
                    .fields
                    .iter()
                    .map(|value| match value {
                        Value::Integer(value) => *value,
                        _ => panic!("{relation} fields must be integers"),
                    })
                    .collect(),
                Fact::Template(_) => panic!("{relation} must be ordered"),
            })
            .collect();
        rows.sort_unstable();
        rows
    }

    fn verify_split_resume(mut engine: Engine) {
        // Each pending activation keeps its capture identity: together with
        // the fired one they cover every split exactly once.
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 8);
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(9))));
        assert_eq!(
            integer_rows(&engine, "row-widths"),
            [[0, 2], [1, 1], [2, 0]]
        );
        assert_eq!(
            integer_rows(&engine, "bag-widths"),
            [
                [0, 2, 0, 1],
                [0, 2, 1, 0],
                [1, 1, 0, 1],
                [1, 1, 1, 0],
                [2, 0, 0, 1],
                [2, 0, 1, 0]
            ]
        );
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
        let row = engine.find_facts("row").unwrap()[0].0;
        engine.retract(row).unwrap();
        let bag = engine
            .facts()
            .unwrap()
            .find_map(|(id, fact)| matches!(fact, Fact::Template(_)).then_some(id))
            .unwrap();
        engine.retract(bag).unwrap();
        // Replacements: 2 + 2 x 3 splits, plus one match of two empty slots.
        engine
            .load_str(
                "(assert (row c) (bag (tag next) (left d) (right e f)) (bag (tag empty) (left) (right)))",
            )
            .unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 9);
        assert!(matches!(
            engine.get_global("seen"),
            Some(Value::Integer(18))
        ));
        // Rules with other variable names share the restored sequence joins.
        engine
            .load_str(
                "(defrule observe-row (row $?a $?b) =>)
                 (defrule observe-bag (bag (tag ?t) (left $?a $?b) (right $?c $?d)) =>)",
            )
            .unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 9);
        engine.reset().unwrap();
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(0))));
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 18);
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(9))));
        // The committed graph retains disjunctions in scalar and sequence
        // constraints. Overlapping alternatives admit y once in either rule.
        engine
            .load_str("(assert (choice x) (choice y) (choice z) (choices x y z))")
            .unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 4);
        assert_eq!(engine.find_facts("accepted").unwrap().len(), 2);
        assert_eq!(engine.find_facts("accepted-sequence").unwrap().len(), 2);
        // Replacing a supporting sequence fact recreates only its two matches.
        let choices = engine.find_facts("choices").unwrap()[0].0;
        engine.retract(choices).unwrap();
        engine.load_str("(assert (choices x y z))").unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
        // New rules can share both kinds of restored disjunctive paths.
        engine
            .load_str(
                "(defrule later-choice (choice ?v&~x|y) =>)
                 (defrule later-choices (choices $? ?v&~x|y $?) =>)",
            )
            .unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 4);
        assert!(engine.action_diagnostics().is_empty());
    }

    #[test]
    fn a_restored_engine_knows_which_diagnostics_a_run_has_reported() {
        let mut engine = Engine::with_rules(
            "(deffacts facts (item a))
             (defrule positive (item ?x&:(> ?x 0)) =>)",
        )
        .unwrap();
        for &format in SerializationFormat::ALL {
            engine.reset().unwrap();
            for expected in [1, 0] {
                engine = Engine::deserialize(&engine.serialize(format).unwrap(), format).unwrap();
                engine.run(RunLimit::Unlimited).unwrap();
                assert_eq!(engine.action_diagnostics().len(), expected);
            }
        }
        let invalid = alter_state(&engine, |state| {
            state["reported_diagnostics"] = serde_json::json!(1);
        });
        assert!(matches!(invalid, Err(SerializationError::InvalidState(_))));
    }

    #[test]
    fn committed_schema_two_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-2.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(2))
        ));
    }

    #[test]
    fn committed_schema_three_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-3.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(3))
        ));
    }

    #[test]
    fn committed_schema_four_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-4.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(4))
        ));
    }

    #[test]
    fn committed_schema_five_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-5.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(5))
        ));
    }

    #[test]
    fn committed_schema_six_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-6.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(6))
        ));
    }

    #[test]
    fn committed_schema_seven_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-7.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(7))
        ));
    }

    #[test]
    fn committed_schema_eight_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-8.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(8))
        ));
    }

    #[test]
    fn committed_schema_nine_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-9.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(9))
        ));
    }

    #[test]
    fn committed_schema_ten_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-10.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(10))
        ));
    }

    #[test]
    fn committed_schema_eleven_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-11.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(11))
        ));
    }

    #[test]
    fn committed_schema_twelve_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-12.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(12))
        ));
    }

    #[test]
    fn committed_schema_thirteen_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-13.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(13))
        ));
    }

    #[test]
    fn committed_schema_fourteen_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-14.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(14))
        ));
    }

    #[test]
    fn committed_schema_fifteen_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-15.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(15))
        ));
    }

    #[test]
    fn committed_schema_sixteen_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-16.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(16))
        ));
    }

    #[test]
    fn committed_schema_seventeen_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-17.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(17))
        ));
    }

    #[test]
    fn committed_schema_eighteen_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-18.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(18))
        ));
    }

    #[test]
    fn committed_schema_nineteen_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-19.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(19))
        ));
    }

    #[test]
    fn committed_schema_twenty_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-20.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(20))
        ));
    }

    #[test]
    fn a_restored_engine_keeps_its_limit_on_partial_matches() {
        let exceeded = |errors: &[crate::LoadError]| {
            matches!(
                errors,
                [crate::LoadError::Engine(
                    crate::EngineError::PartialMatchLimit { limit: 300 }
                )]
            )
        };
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        let original = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        let live = original.rete.partial_matches();
        for &format in SerializationFormat::ALL {
            let bytes = original.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(restored.max_partial_matches(), NonZeroUsize::new(300));
            // 201 splits, each a token and an activation.
            let row = format!("(assert (row {}))", "x ".repeat(200));
            assert!(exceeded(&restored.load_str(&row).unwrap_err()));
            assert!(matches!(
                restored.serialize(format),
                Err(SerializationError::LimitExceeded("partial match"))
            ));
            restored.reset().unwrap();
            let bytes = restored.serialize(format).unwrap();
            verify_split_resume_after_reset(Engine::deserialize(&bytes, format).unwrap());
        }

        let with_limit = |limit: serde_json::Value| {
            alter_state(&original, |state| {
                state["config"]["max_partial_matches"] = limit;
            })
        };
        assert!(with_limit(serde_json::json!(live)).is_ok());
        assert!(matches!(
            with_limit(serde_json::json!(live - 1)),
            Err(SerializationError::InvalidState(_))
        ));
        assert!(matches!(
            with_limit(serde_json::json!(0)),
            Err(SerializationError::Decode(_))
        ));
        let mut unlimited = with_limit(serde_json::Value::Null).unwrap();
        assert_eq!(unlimited.max_partial_matches(), None);
        let row = format!("(assert (row {}))", "x ".repeat(200));
        unlimited.load_str(&row).unwrap();
    }

    #[test]
    fn a_restored_engine_keeps_its_limit_on_split_attempts() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        let mut original = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        // No field of such a fact passes the constraint of a pattern.
        let choices = |count: usize| format!("(assert (choices {}))", "x ".repeat(count));
        let mut restored: Vec<_> = SerializationFormat::ALL
            .iter()
            .map(|&format| {
                let bytes = original.serialize(format).unwrap();
                (format, Engine::deserialize(&bytes, format).unwrap())
            })
            .collect();
        original.load_str(&choices(100)).unwrap();
        let made = original.rete.split_attempts();
        assert!((100..=400).contains(&made), "{made}");
        for (format, engine) in &mut restored {
            assert_eq!(engine.max_split_attempts(), NonZeroUsize::new(400));
            engine.load_str(&choices(100)).unwrap();
            assert_eq!(engine.rete.split_attempts(), made);
            let errors = engine.load_str(&choices(500)).unwrap_err();
            assert!(matches!(
                errors[..],
                [crate::LoadError::Engine(
                    crate::EngineError::SplitAttemptLimit { limit: 400 }
                )]
            ));
            assert!(matches!(
                engine.serialize(*format),
                Err(SerializationError::LimitExceeded("split attempt"))
            ));
            engine.reset().unwrap();
            let bytes = engine.serialize(*format).unwrap();
            verify_split_resume_after_reset(Engine::deserialize(&bytes, *format).unwrap());
        }

        let with_limit = |limit: serde_json::Value| {
            alter_state(&original, |state| {
                state["config"]["max_split_attempts"] = limit;
            })
        };
        assert!(matches!(
            with_limit(serde_json::json!(0)),
            Err(SerializationError::Decode(_))
        ));
        let mut unlimited = with_limit(serde_json::Value::Null).unwrap();
        assert_eq!(unlimited.max_split_attempts(), None);
        unlimited.load_str(&choices(500)).unwrap();
    }

    #[test]
    fn a_restored_engine_counts_the_facts_that_block_or_support_a_match() {
        let mut config = EngineConfig::utf8();
        config.max_partial_matches = NonZeroUsize::new(16);
        let mut original = Engine::with_rules_config(
            "(defrule blocked (a ?) (not (b ?)) =>)
             (defrule supported (exists (b ?)) (never) =>)
             (deffacts d (b 1) (b 2) (b 3) (a 1) (a 2) (a 3))",
            config,
        )
        .unwrap();
        // Three tokens, one behind the exists, and the fact that decides for each of
        // these and for the start of the second rule.
        assert_eq!(original.rete.partial_matches(), 8);
        for &format in SerializationFormat::ALL {
            let bytes = original.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(restored.rete.partial_matches(), 8);
            restored
                .load_str("(assert (b 4) (b 5) (a 4) (a 5) (a 6) (a 7))")
                .unwrap();
            assert_eq!(restored.rete.partial_matches(), 16);
            restored.debug_assert_consistency();
            restored.load_str("(assert (a 8))").unwrap_err();
            restored.reset().unwrap();
            assert_eq!(restored.rete.partial_matches(), 8);
        }
        original.eval_str("(retract 1)").unwrap();
        assert_eq!(original.rete.partial_matches(), 8, "the next facts decide");
        original.eval_str("(retract 4)").unwrap();
        assert_eq!(original.rete.partial_matches(), 6);
        let too_many = alter_state(&original, |state| {
            state["config"]["max_partial_matches"] = serde_json::json!(5);
        });
        assert!(matches!(too_many, Err(SerializationError::InvalidState(_))));
    }

    /// Each decision must be the one that a search from the start would find, so that the
    /// restored engine goes on like the saved one.
    #[test]
    fn snapshots_reject_decisions_that_a_search_would_not_find() {
        type Change = fn(&mut serde_json::Value);
        fn decided(state: &mut serde_json::Value, memory: usize) -> &mut serde_json::Value {
            &mut state["rete"]["beta"]["match_memories"][memory]["decided"]
        }
        fn fact(state: &serde_json::Value, relation: usize, index: usize) -> serde_json::Value {
            let memories = state["rete"]["alpha"]["memories"].as_array().unwrap();
            memories[relation]["facts"][index].clone()
        }
        let mut engine = Engine::with_rules(
            "(defrule compared (a ?x) (not (b ?y&~?x)) =>)
             (defrule member (a ?x) (not (c $? ?x $?)) =>)
             (defrule some (a ?x) (exists (b ?x)) =>)
             (deffacts d (b 1) (b 2) (b 3) (c 7) (c 2 1 1 2) (c 1 2) (a 1) (a 2))",
        )
        .unwrap();
        let undecided = alter_state(&engine, |state| {
            // The memories are those of `a`, `b` and `c`, and of the three conditions.
            let memories = state["rete"]["alpha"]["memories"].as_array().unwrap();
            assert_eq!(memories.len(), 3);
            for (memory, decisions) in [2, 2, 2].into_iter().enumerate() {
                let list = decided(state, memory).as_array().unwrap();
                assert_eq!(list.len(), decisions);
            }
            assert_eq!(
                decided(state, 1)[0][1]["split"].as_array().unwrap().len(),
                2
            );
        });
        undecided.unwrap().rete.debug_assert_consistency();
        let changes: &[(&str, Change)] = &[
            ("a later fact than the first that matches", |state| {
                let later = fact(state, 1, 2);
                decided(state, 0)[0][1]["fact"] = later;
            }),
            ("a fact that does not match", |state| {
                let other = fact(state, 2, 0);
                decided(state, 1)[0][1]["fact"] = other;
            }),
            ("a fact of another pattern", |state| {
                let other = fact(state, 2, 1);
                decided(state, 0)[0][1]["fact"] = other;
            }),
            ("a later split than the first that matches", |state| {
                let split = decided(state, 1)[0][1]["split"].clone();
                let other = if split == serde_json::json!([2, 1]) {
                    [1, 2]
                } else {
                    [0, 3]
                };
                decided(state, 1)[0][1]["split"] = serde_json::json!(other);
            }),
            ("a missing split", |state| {
                decided(state, 1)[0][1]["split"] = serde_json::Value::Null;
            }),
            ("a split of a pattern that has none", |state| {
                decided(state, 0)[0][1]["split"] = serde_json::json!([]);
            }),
            ("a repeated order", |state| {
                let order = decided(state, 0)[0][1]["order"].clone();
                decided(state, 0)[1][1]["order"] = order;
            }),
            ("an order that is still to come", |state| {
                decided(state, 0)[0][1]["order"] = serde_json::json!(1_000);
            }),
            ("a blocked partial match without its blocker", |state| {
                decided(state, 0).as_array_mut().unwrap().pop();
            }),
            ("a blocked partial match that passes", |state| {
                let memories = &mut state["rete"]["beta"]["match_memories"];
                let passed = memories[2]["passed"].clone();
                memories[0]["passed"] = passed;
            }),
            ("a supported partial match that does not pass", |state| {
                state["rete"]["beta"]["match_memories"][2]["passed"] = serde_json::json!([]);
            }),
        ];
        for (change, alter) in changes {
            let result = alter_state(&engine, alter);
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{change}: {:?}",
                result.err()
            );
        }
        // After the first fact is gone, a decision for a later one is what a search finds.
        engine.eval_str("(retract 2)").unwrap();
        assert!(alter_state(&engine, |_| ()).is_ok());
    }

    /// A `not` indexes every field of the lists that it searches. That follows from the
    /// facts, so a snapshot is as large as that of a join, which has no such index.
    #[test]
    fn snapshots_leave_out_the_indexes_of_facts() {
        const FACTS: i64 = 100;
        const FIELDS: i64 = 40;
        let engine = |rules: &str| {
            let mut engine = Engine::with_rules(rules).unwrap();
            engine.assert_ordered("a", -1).unwrap();
            for fact in 0..FACTS {
                let fields = (0..FIELDS).map(|field| (fact * FIELDS + field).into());
                let fields = fields.collect::<Vec<ferric_rules_core::Value>>();
                engine.assert_ordered("b", fields).unwrap();
            }
            engine
        };
        let conditions = ["(b $? ?x $?)", "(b ? $? ?x $?)", "(b $? ?x ?)", "(b ? $?x)"];
        let rules = |form: &str| {
            let rules = conditions.iter().enumerate();
            let rules = rules.map(|(number, condition)| {
                let first = if condition.contains("$?x") {
                    "$?x"
                } else {
                    "?x"
                };
                let condition = form.replace('_', condition);
                format!("(defrule r{number} (a {first}) {condition} =>)")
            });
            rules.collect::<String>()
        };
        let join = engine(&rules("_"));
        let mut negation = engine(&rules("(not _)"));
        for format in [SerializationFormat::Cbor, SerializationFormat::Json] {
            let size = |engine: &Engine| engine.serialize(format).unwrap().len();
            let (joined, negated) = (size(&join), size(&negation));
            assert!(
                negated < joined + joined / 10,
                "{negated} bytes with a `not`, {joined} with a join"
            );
        }

        // A restored engine has the indexes again. Saving it compares them with the facts.
        assert_eq!(negation.agenda_len(), conditions.len());
        negation
            .load_str("(assert (a -2) (b 9 -2 8) (b 9 -2 7))")
            .unwrap();
        for format in [SerializationFormat::Cbor, SerializationFormat::Json] {
            let bytes = negation.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(restored.serialize(format).unwrap().len(), bytes.len());
            // Two facts block the new partial match of all rules but the last.
            for blocked in [3, 3, 0] {
                assert_eq!(restored.agenda_len(), 2 * conditions.len() - blocked);
                restored
                    .eval_str("(do-for-fact ((?f b)) (member$ -2 ?f:implied) (retract ?f))")
                    .unwrap();
                restored.serialize(format).unwrap();
            }
        }
    }

    /// The facts of the alpha memories are needed to make the indexes, before the validation
    /// has looked at them.
    #[test]
    fn snapshots_reject_alpha_memories_with_a_missing_fact() {
        let engine = Engine::with_rules(
            "(defrule join (a ?x) (b ?x) =>) (defrule member (a ?x) (not (c $? ?x $?)) =>)
             (deffacts d (a 1) (b 1) (c 1 2))",
        )
        .unwrap();
        for memory in 0..3 {
            let result = alter_state(&engine, |state| {
                let memories = state["rete"]["alpha"]["memories"].as_array_mut().unwrap();
                assert_eq!(memories.len(), 3);
                memories[memory]["facts"][0]["idx"] = serde_json::json!(999);
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{memory}: {:?}",
                result.err()
            );
        }
    }

    /// The outputs are those of CLIPS 6.30. Each partial match moves from one fact to the
    /// next at the turn of the split that decided about it.
    #[test]
    fn committed_snapshot_keeps_which_match_decides() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        for &format in SerializationFormat::ALL {
            for (first, expected) in [
                (0, "lost 2,denied 2,lost 1,denied 1,lost 3,denied 3,"),
                (1, "lost 1,denied 1,lost 3,denied 3,lost 2,denied 2,"),
            ] {
                let mut engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
                engine.run(RunLimit::Unlimited).unwrap();
                engine.clear_output_channel("t");
                let mut chosen = engine.find_facts("fixture-chosen").unwrap();
                chosen.sort_by_key(|(fact, _)| engine.public_fact_index(*fact));
                let first = chosen[first].0;
                engine.retract(first).unwrap();
                assert_eq!(engine.agenda_len(), 0);
                let bytes = engine.serialize(format).unwrap();
                let mut restored = Engine::deserialize(&bytes, format).unwrap();
                let last = restored.find_facts("fixture-chosen").unwrap()[0].0;
                restored.retract(last).unwrap();
                restored.run(RunLimit::Unlimited).unwrap();
                let output = restored.get_output("t").unwrap_or_default();
                assert_eq!(output.replace('\n', ","), expected);
                restored.debug_assert_consistency();
            }
        }
    }

    fn verify_split_resume_after_reset(mut engine: Engine) {
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 9);
        assert!(matches!(engine.get_global("seen"), Some(Value::Integer(9))));
    }

    #[test]
    fn committed_schema_twenty_one_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-21.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(21))
        ));
    }

    #[test]
    fn committed_schema_twenty_two_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-22.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(22))
        ));
    }

    #[test]
    fn committed_schema_twenty_three_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-23.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(23))
        ));
    }

    #[test]
    fn committed_schema_twenty_four_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-24.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(24))
        ));
    }

    #[test]
    fn committed_schema_twenty_five_snapshot_is_explicitly_rejected() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-25.cbor");
        assert!(matches!(
            Engine::deserialize(bytes, SerializationFormat::Cbor),
            Err(SerializationError::UnsupportedVersion(25))
        ));
    }

    #[test]
    fn restored_groups_and_shared_joins_fire_in_the_order_of_clips() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        let restored = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        let mut engines = vec![restored];
        for &format in SerializationFormat::ALL {
            let again = engines[0].serialize(format).unwrap();
            engines.push(Engine::deserialize(&again, format).unwrap());
        }
        for mut engine in engines {
            engine.run(RunLimit::Unlimited).unwrap();
            engine.clear_output_channel("t");
            // `-a` retracts the fact `(fixture-lid a)`.
            let mut output = |source: &str| {
                if let Some(lid) = source.strip_prefix('-') {
                    let lids = engine.find_facts("fixture-lid").unwrap();
                    let has_name = |fact: &Fact| {
                        let Fact::Ordered(fact) = fact else {
                            return false;
                        };
                        matches!(fact.fields[..], [Value::Symbol(name)]
                            if engine.resolve_core_symbol(name) == Some(lid))
                    };
                    let lid = lids.iter().find(|(_, fact)| has_name(fact)).unwrap().0;
                    engine.retract(lid).unwrap();
                } else {
                    engine.load_str(source).unwrap();
                }
                engine.run(RunLimit::Unlimited).unwrap();
                let output = engine.get_output("t").unwrap_or_default().to_owned();
                engine.clear_output_channel("t");
                engine.rete().debug_assert_consistency();
                output.replace('\n', ",")
            };
            // The outputs are those of CLIPS 6.30.
            assert_eq!(
                output("(assert (fixture-share 3 9)) (assert (fixture-share-go z))"),
                "first 1 z,third 7 z,late 1,first 2 z,third 8 z,late 2,\
                 first 4 z,third 5 z,late 4,first 3 z,third 9 z,late 3,\
                 second 1 7 z,fourth 1 7,second 2 8 z,fourth 2 8,\
                 second 4 5 z,fourth 4 5,second 3 9 z,fourth 3 9,\
                 some 2,some 1,some 4,some 3,"
            );
            assert_eq!(output("-a"), "");
            assert_eq!(output("-b"), "none 3,none 4,none 1,none 2,");
            assert_eq!(
                output("(assert (fixture-lid b))"),
                "some 1,some 2,some 4,some 3,"
            );
            assert_eq!(
                output("(assert (fixture-share-turned)) (assert (fixture-share-again))"),
                "again 4,again 1,again 2,again 3,turned 2,turned 1,turned 4,turned 3,"
            );
            let twice = engine.find_facts("fixture-twice").unwrap()[0].0;
            engine.retract(twice).unwrap();
            engine.run(RunLimit::Unlimited).unwrap();
            assert_eq!(engine.get_output("t"), Some("supported\ntwo\none\n"));
        }
    }

    /// Every state of these programs can be saved, and the restored engine goes on
    /// as CLIPS 6.30 does, whose output they expect.
    #[test]
    fn matches_kept_back_by_test_ces_survive_restore() {
        // Rules, the commands after them, and the output.
        let programs = [
            // A fact blocks matches that a test CE has kept back until then.
            [
                "(defglobal ?*limit* = 0)
                 (defrule r (a ?x) (not (b)) (test (< ?x ?*limit*)) =>
                   (printout t \"r \" ?x \",\"))",
                "(assert (a 1) (a 2) (a 3)); (bind ?*limit* 3); (assert (a 1.5));
                 (bind ?*limit* 10); (assert (b)); (assert (a 4)); (retract 5); (run)",
                "r 1.5,r 3,r 2,r 1,r 4,",
            ],
            // A result does not hold a match while the test CE after the group
            // fails, and a younger one does later.
            [
                "(defglobal ?*g* = 2)
                 (defrule r (a ?x) (not (and (d ?) (e))) (test (> ?*g* 1)) =>
                   (printout t \"r \" ?x \",\"))",
                "(assert (e)); (assert (a 1)); (bind ?*g* 0); (assert (a 2)); (assert (d 1));
                 (assert (a 3)); (run); (bind ?*g* 2); (assert (d 2)); (assert (a 4));
                 (retract 4); (run); (retract 6); (run)",
                "r 1,r 2,r 1,r 4,r 3,",
            ],
            [
                "(defglobal ?*g* = 0)
                 (defrule r (a ?x) (exists (d ?) (e)) (test (> ?*g* 1)) =>
                   (printout t \"r \" ?x \",\"))",
                "(assert (e)); (assert (a 1)); (assert (d 1)); (assert (a 2)); (run);
                 (bind ?*g* 2); (assert (d 2)); (assert (a 3)); (bind ?*g* 0); (run);
                 (assert (a 4)); (retract 3); (retract 5); (run); (bind ?*g* 2);
                 (assert (d 3)); (run)",
                "r 3,r 1,r 2,r 1,r 2,r 3,r 4,",
            ],
            // The matches of a group go from one result to the next, and matches
            // that a test CE rules out for good stay out of it.
            [
                "(defrule none (a ?x) (not (and (b ?) (c))) (test (<> ?x 0)) =>
                   (printout t \"none \" ?x \",\"))
                 (defrule some (a ?x) (exists (b ?) (c)) (test (<> ?x 0)) =>
                   (printout t \"some \" ?x \",\"))",
                "(set-strategy breadth); (assert (a 0)); (assert (c)); (assert (b 1));
                 (assert (a 1) (a 2)); (assert (b 2)); (assert (a 3)); (assert (b 3));
                 (retract 3); (assert (a 4)); (retract 6); (assert (a 5)); (run);
                 (retract 8); (run); (assert (b 4)); (run)",
                "some 1,some 2,some 3,some 4,some 5,none 5,none 3,none 2,none 1,none 4,\
                 some 5,some 4,some 3,some 2,some 1,",
            ],
            // The first match is decided by a later way in which the list matches than the
            // two that come after the list, and goes in the turn of that way.
            [
                "(defglobal ?*turn* = 0 ?*free* = FALSE)
                 (deffunction is-turn (?x)
                   (bind ?*turn* (+ ?*turn* 1))
                   (or ?*free* (= ?*turn* ?x)))
                 (defrule none (a ?x) (not (l $? ? $?)) (test (is-turn ?x)) =>
                   (printout t \"none \" ?x \",\"))
                 (defrule some (b ?x) (exists (l $? ? $?)) (test (is-turn ?x)) =>
                   (printout t \"some \" ?x \",\"))",
                "(assert (a 4)); (assert (l 1 2 3 4 5)); (assert (a 1) (a 2)); (assert (b 9));
                 (run); (bind ?*free* TRUE); (retract 2); (run)",
                "some 9,none 1,none 2,none 4,",
            ],
        ];
        for [rules, commands, expected] in programs {
            for format in SerializationFormat::ALL {
                let mut engine = Engine::with_rules(rules).unwrap();
                let mut output = String::new();
                for command in commands.split(';').map(str::trim) {
                    if command == "(run)" {
                        engine.run(RunLimit::Unlimited).unwrap();
                        output += engine.get_output("t").unwrap_or_default();
                        engine.clear_output_channel("t");
                    } else {
                        engine.eval_str(command).unwrap();
                    }
                    engine.rete().debug_assert_consistency();
                    let saved = engine.serialize(*format).unwrap_or_else(|error| {
                        panic!("{rules} cannot be saved after {command}: {error}")
                    });
                    engine = Engine::deserialize(&saved, *format).unwrap();
                }
                assert_eq!(output, expected, "{format:?} {rules}");
            }
        }
    }

    #[test]
    fn a_run_continued_after_restore_keeps_its_module() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        let mut original = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        for &format in SerializationFormat::ALL {
            let mut restored =
                Engine::deserialize(&original.serialize(format).unwrap(), format).unwrap();
            assert_eq!(restored.current_module(), "MAIN");
            let result = restored.continue_run(RunLimit::Unlimited).unwrap();
            assert_eq!(result.rules_fired, 8);
            assert_eq!(restored.current_module(), "FIXTURE-SUSPENDED");
            restored
                .load_str("(deffunction in-suspended () 1)")
                .unwrap();
            assert!(matches!(
                restored.eval_str("(FIXTURE-SUSPENDED::in-suspended)"),
                Ok(Value::Integer(1))
            ));
        }
        original.continue_run(RunLimit::Unlimited).unwrap();
        assert_eq!(original.current_module(), "FIXTURE-SUSPENDED");
        let invalid = alter_state(&original, |state| {
            state["suspended_module"] = serde_json::json!(99);
        });
        assert!(matches!(invalid, Err(SerializationError::InvalidState(_))));
    }

    #[test]
    fn committed_schema_twenty_six_snapshot_resumes_matches_initializers_methods_addresses_and_defaults(
    ) {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        let engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        assert_eq!(integer_rows(&engine, "seed-number"), [[8]]);
        assert_eq!(integer_rows(&engine, "random-first"), [[71_876_166]]);
        let mut random = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        random
            .load_str("(assert (random-resume (fixture-random)))")
            .unwrap();
        assert_eq!(integer_rows(&random, "random-resume"), [[708_592_740]]);
        let address = engine.get_global("fixture-address").unwrap();
        assert!(
            matches!(address, Value::FactAddress(address) if address.public_index().is_some_and(|index| index > 0))
        );
        verify_split_resume(engine);

        let mut methods = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        methods.load_str("(assert (method-result 0 (fixture-method special a b)) (method-result 1 (fixture-method ordinary a b)) (method-result 2 (fixture-method special 7)))").unwrap();
        assert_eq!(
            integer_rows(&methods, "method-result"),
            [[0, 2], [1, -1], [2, -1]]
        );
        // The first of two unranked methods runs. A definition with its
        // restrictions still replaces it in place.
        methods
            .load_str(
                "(assert (placed-method 0 (fixture-placed-method 5)))
                 (defmethod fixture-placed-method ((?y INTEGER SYMBOL)) 22)
                 (assert (placed-method 1 (fixture-placed-method 5))
                         (placed-method 2 (call-specific-method fixture-placed-method 2 5)))",
            )
            .unwrap();
        assert_eq!(
            integer_rows(&methods, "placed-method"),
            [[0, 2], [1, 22], [2, 22]]
        );

        let mut effects = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        effects.load_str("(assert (fixture-effect 41))").unwrap();
        effects.run(RunLimit::Unlimited).unwrap();
        assert_eq!(effects.get_output("t"), Some("TRUE|TRUE|2\n"));
        assert!(effects.find_facts("effect-created").unwrap().is_empty());
        assert_eq!(integer_rows(&effects, "effect-method"), [[41]]);
        assert!(effects.action_diagnostics().is_empty());

        let mut defaults = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        assert!(matches!(
            defaults.get_global("default-calls"),
            Some(Value::Integer(1))
        ));
        defaults
            .load_str(
                "(deffunction fixture-weight () 8)
            (assert (default-results
              (fact-slot-value (assert (constrained)) weight)
              (fact-slot-value (assert (constrained (serial 77))) serial)))",
            )
            .unwrap();
        assert_eq!(integer_rows(&defaults, "default-results"), [[3, 77]]);
        assert!(matches!(
            defaults.get_global("default-calls"),
            Some(Value::Integer(2))
        ));
        for invalid in [
            "(constrained (color blue))",
            "(constrained (weight (+ 9 1)))",
            "(constrained (labels label))",
        ] {
            assert!(defaults.load_str(&format!("(assert {invalid})")).is_err());
        }
        defaults
            .load_str(
                "(deffunction fixture-next () 99)
            (assert (replaced-default (fact-slot-value (assert (constrained)) serial)))",
            )
            .unwrap();
        assert_eq!(integer_rows(&defaults, "replaced-default"), [[99]]);

        // Persisted initializers resolve a replaced function instead of
        // replaying values computed before the snapshot was saved.
        let mut engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        engine
            .load_str("(deffunction seed-fields () (create$ x y z))")
            .unwrap();
        engine.reset().unwrap();
        assert_eq!(integer_rows(&engine, "seed-number"), [[8]]);
        let rows = engine.find_facts("row").unwrap();
        assert_eq!(rows.len(), 1);
        let Fact::Ordered(row) = rows[0].1 else {
            panic!("expected ordered row");
        };
        let fields: Vec<_> = row
            .fields
            .iter()
            .map(|value| {
                let Value::Symbol(symbol) = value else {
                    panic!("expected symbol seed field");
                };
                engine.resolve_core_symbol(*symbol).unwrap()
            })
            .collect();
        assert_eq!(fields, ["x", "y", "z"]);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 10);
        assert!(engine.action_diagnostics().is_empty());
    }

    #[test]
    fn committed_snapshot_evaluates_global_initializers_only_on_reset() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        let symbol = |engine: &Engine, name: &str| match engine.get_global(name) {
            Some(Value::Symbol(symbol)) => engine.resolve_core_symbol(*symbol).unwrap().to_owned(),
            other => panic!("expected a symbol in {name}: {other:?}"),
        };
        for &format in SerializationFormat::ALL {
            let engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
            let bytes = engine.serialize(format).unwrap();
            let mut engine = Engine::deserialize(&bytes, format).unwrap();
            // The load and the fixture's reset evaluated the initializer.
            assert_eq!(symbol(&engine, "fixture-tag"), "gen2");
            assert_eq!(integer_rows(&engine, "fixture-marker"), [[5]]);
            engine.load_str("(deffunction fixture-start () 6)").unwrap();
            for tag in ["gen3", "gen4"] {
                engine.reset().unwrap();
                assert_eq!(symbol(&engine, "fixture-tag"), tag);
                assert_eq!(integer_rows(&engine, "fixture-marker"), [[6]]);
                assert!(matches!(
                    engine.get_global("fixture-markers"),
                    Some(Value::Integer(1))
                ));
                let marker = engine.find_facts("fixture-marker").unwrap()[0].0;
                assert_eq!(engine.public_fact_index(marker), Some(0));
                assert!(matches!(
                    engine.get_global("fixture-marker"),
                    Some(Value::FactAddress(address)) if address.public_index() == Some(0)
                ));
                let listing = engine.fact_listing();
                assert_eq!(listing[1].0, 1);
                assert!(matches!(listing[1].1, Fact::Ordered(fact)
                    if engine.resolve_core_symbol(fact.relation.name) == Some("initial-fact")));
            }
        }
    }

    #[test]
    fn sequence_splits_roundtrip_in_all_snapshot_formats() {
        let engine = split_fixture_engine();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            verify_split_resume(Engine::deserialize(&bytes, format).unwrap());
        }
    }

    #[test]
    fn builtin_state_resumes_in_every_snapshot_format() {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(
                r#"
            (deftemplate z (slot x))
            (deftemplate a (slot value (allowed-values z 7 "a" 2.5)))
            (deftemplate z (slot y))
            (defrule first (never) =>)
            (defrule second (never) =>)
            (defrule first (never) =>)
            (assert (draw (progn (seed 42) (random))))
            (defrule report (resume) =>
              (printout t (get-deftemplate-list) "|" (get-defrule-list) "|"
                (deftemplate-slot-allowed-values a value) "|" (random) crlf))
        "#,
            )
            .unwrap();
        // The activation of `report` takes the second draw, and `random` the third.
        let expected = "(initial-fact a z never draw resume)|(second first report)|(z 7 \"a\" 2.5)|1483128881\n";
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            restored.load_str("(assert (resume))").unwrap();
            restored.run(RunLimit::Unlimited).unwrap();
            assert_eq!(restored.get_output("t"), Some(expected));
            assert!(restored.action_diagnostics().is_empty());
        }
    }

    #[test]
    fn snapshots_reject_invalid_random_state_and_construct_declarations() {
        let engine = Engine::with_rules(
            "(deftemplate item (slot value (allowed-values a 7))) (defrule r (never) =>)",
        )
        .unwrap();
        for field in ["template_declarations", "rule_declarations"] {
            for operation in ["duplicate", "missing", "module", "qualified"] {
                let invalid = alter_state(&engine, |state| {
                    let entries = state[field].as_array_mut().unwrap();
                    match operation {
                        "duplicate" => entries.push(entries[0].clone()),
                        "missing" => entries.clear(),
                        "module" => entries[0][0] = serde_json::json!(999),
                        "qualified" => entries[0][1] = serde_json::json!("MAIN::name"),
                        _ => unreachable!(),
                    }
                });
                assert!(
                    matches!(invalid, Err(SerializationError::InvalidState(_))),
                    "{field}: {operation}"
                );
            }
        }
        for front in [31, usize::MAX] {
            let invalid = alter_state(&engine, |state| {
                state["globals"]["random"]["front"] = serde_json::json!(front);
            });
            assert!(matches!(invalid, Err(SerializationError::InvalidState(_))));
        }
        let invalid = alter_state(&engine, |state| {
            state["globals"]["random"]["words"] = serde_json::json!(vec![0; 31]);
        });
        assert!(matches!(invalid, Err(SerializationError::InvalidState(_))));
    }

    #[test]
    fn committed_snapshot_preserves_blocker_migration_order() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        for format in SerializationFormat::ALL {
            for (relation, prefix) in [
                ("fixture-blocker", "negative"),
                ("fixture-ncc-blocker", "ncc"),
            ] {
                let mut engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
                // Drain the unrelated split activations retained by the fixture.
                engine.run(RunLimit::Unlimited).unwrap();
                let mut blockers: Vec<_> = engine
                    .find_facts(relation)
                    .unwrap()
                    .into_iter()
                    .map(|(handle, _)| handle)
                    .collect();
                assert_eq!(blockers.len(), 2);
                // Every match is attached to the older blocker.
                blockers.sort_by_key(|&handle| engine.public_fact_index(handle));
                engine.retract(blockers[0]).unwrap();
                let migrated = engine.serialize(*format).unwrap();
                let mut restored = Engine::deserialize(&migrated, *format).unwrap();
                let last = restored.find_facts(relation).unwrap()[0].0;
                restored.retract(last).unwrap();
                assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 3);
                assert_eq!(
                    restored.get_output("t"),
                    Some(format!("{prefix} 3\n{prefix} 2\n{prefix} 1\n").as_str())
                );
            }
        }
    }

    #[test]
    fn committed_snapshot_keeps_the_order_of_patterns_and_their_matches() {
        // CLIPS 6.30 prints both parts. The rule that the restored engine adds
        // shares its pattern with `fixture-pattern-positive`.
        let expected = [
            "exact\nlater exact\nsplit 1\nlater split 1\nsplit 2\nlater split 2\npositive\n",
            "newest\nsplit 1\nlater split 1\nsplit 2\nlater split 2\nsplit 3\nlater split 3\n",
        ]
        .concat();
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        for &format in SerializationFormat::ALL {
            let mut engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
            engine.run(RunLimit::Unlimited).unwrap();
            engine.assert_ordered("fixture-pattern-ready", ()).unwrap();
            engine
                .assert_ordered("fixture-pattern", vec![1_i64, 2])
                .unwrap();
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 7);
            restored
                .load_str(
                    r#"(defrule newest
                         (fixture-pattern-ready) (fixture-pattern ?x&:(> ?x 0) ?)
                         => (printout t "newest" crlf))"#,
                )
                .unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            restored
                .assert_ordered("fixture-pattern", vec![1_i64, 2, 3])
                .unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 6);
            assert_eq!(restored.get_output("t"), Some(expected.as_str()));
        }
    }

    /// `(a $? ?x $?)` chooses a length at its first pattern node.
    fn pattern_node_engine() -> Engine {
        Engine::with_rules(
            "(defrule split (a $? ?x $?) =>)
             (defrule exact (go) (a 1 2) =>)
             (defrule other (b ?x) =>)",
        )
        .unwrap()
    }

    #[test]
    fn snapshots_reject_inconsistent_pattern_nodes() {
        type Corruption = fn(&mut serde_json::Value);

        fn split_node(patterns: &mut serde_json::Value) -> &mut serde_json::Value {
            patterns["nodes"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .map(|entry| &mut entry[1])
                .find(|node| !node["path"][0]["choice"].is_null())
                .unwrap()
        }

        let engine = pattern_node_engine();
        let cases: [(&str, Corruption); 9] = [
            ("path ends at another node", |patterns| {
                let path = split_node(patterns)["path"].as_array_mut().unwrap();
                path.pop();
            }),
            ("path does not follow the tree", |patterns| {
                split_node(patterns)["path"][0]["choice"] = serde_json::json!(null);
            }),
            ("path does not follow the tree", |patterns| {
                let edges = patterns["tree"].as_array_mut().unwrap();
                let edge = edges
                    .iter_mut()
                    .find(|edge| edge[0]["parent"].get("Node").is_some())
                    .unwrap();
                edge[0]["parent"]["Node"] = serde_json::json!(999);
            }),
            ("allocation order", |patterns| {
                patterns["next_number"] = serde_json::json!(1);
            }),
            ("nearly exhausted", |patterns| {
                patterns["next_number"] = serde_json::json!(u64::MAX);
            }),
            ("two pattern nodes have one number", |patterns| {
                let edges = patterns["tree"].as_array_mut().unwrap();
                edges[0][1] = edges[1][1].clone();
            }),
            ("unused pattern tree node", |patterns| {
                let edges = patterns["tree"].as_array_mut().unwrap();
                let mut unused = edges[0].clone();
                unused[0]["key"]["slot"] = serde_json::json!(7);
                unused[1] = serde_json::json!(999);
                edges.push(unused);
            }),
            ("subscriptions do not match", |patterns| {
                split_node(patterns)["subscribers"] = serde_json::json!([]);
            }),
            ("missing pattern node", |patterns| {
                patterns["nodes"].as_array_mut().unwrap().pop();
            }),
        ];
        for (expected_error, corrupt) in cases {
            let result = alter_state(&engine, |state| {
                corrupt(&mut state["rete"]["beta"]["patterns"]);
            });
            assert!(
                matches!(&result, Err(SerializationError::InvalidState(message))
                    if message.contains(expected_error)),
                "{expected_error}: {:?}",
                result.err()
            );
        }
    }

    #[test]
    fn snapshots_reject_pattern_nodes_that_do_not_fit_their_matches() {
        let engine = pattern_node_engine();
        // Swap the relations of the two one-step trees.
        let result = alter_state(&engine, |state| {
            let edges = state["rete"]["beta"]["patterns"]["tree"]
                .as_array_mut()
                .unwrap();
            let relations: Vec<_> = edges
                .iter()
                .filter_map(|edge| edge[0]["parent"].get("Relation").cloned())
                .collect();
            for edge in edges {
                if let Some(relation) = edge[0]["parent"].get_mut("Relation") {
                    let other = relations.iter().find(|other| *other != relation);
                    *relation = other.unwrap().clone();
                }
            }
        });
        assert!(
            matches!(&result, Err(SerializationError::InvalidState(message))
                if message.contains("different relations")),
            "{:?}",
            result.err()
        );

        // A plan without the capture that the path orders.
        let result = alter_state(&engine, |state| {
            let shorten = |sequence: &mut serde_json::Value| {
                if let Some(segments) = sequence.get_mut("segments") {
                    segments[0]["fields"] = serde_json::json!(["Single", "Single", "Multi"]);
                }
            };
            for entry in state["rete"]["beta"]["nodes"].as_array_mut().unwrap() {
                if let Some(join) = entry[1].get_mut("Join") {
                    shorten(&mut join["sequence"]);
                }
            }
        });
        assert!(
            matches!(&result, Err(SerializationError::InvalidState(message))
                if message.contains("does not order the captures")),
            "{:?}",
            result.err()
        );
    }

    #[test]
    fn committed_snapshot_restores_auto_focus_and_resolved_salience() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        let mut engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        engine.run(RunLimit::Unlimited).unwrap();
        assert!(engine.get_focus_stack().is_empty());
        let main = engine.module_registry.main_module_id();
        engine
            .globals
            .set(main, "fixture-priority", Value::Integer(-12));
        engine.assert_ordered("fixture-focus", 42_i64).unwrap();
        assert_eq!(engine.get_focus_stack(), ["MAIN"]);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
        assert_eq!(
            engine.get_output("t"),
            Some("focus high 42\nfocus low 42\n")
        );
    }

    #[test]
    fn committed_snapshot_retains_specificity_and_absent_recency_positions() {
        use ferric_rules_core::{Agenda, ConflictResolutionStrategy};

        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        for (strategy, expected) in [
            (
                ConflictResolutionStrategy::Lex,
                "own-join\nabsent-first\nspecific\ngeneral\n",
            ),
            (
                ConflictResolutionStrategy::Mea,
                "specific\ngeneral\nown-join\nabsent-first\n",
            ),
        ] {
            let mut engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
            assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 8);
            // The committed checkpoint uses Depth. Reconfigure only the empty
            // agenda, retaining the restored rules and their stored specificity.
            engine.config.strategy = strategy;
            engine.rete.agenda = Agenda::with_strategy(strategy);
            engine.assert_ordered("fixture-order", 42_i64).unwrap();
            for &format in SerializationFormat::ALL {
                let pending = engine.serialize(format).unwrap();
                let mut restored = Engine::deserialize(&pending, format).unwrap();
                assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 4);
                assert_eq!(restored.get_output("t"), Some(expected));
                assert!(restored.action_diagnostics().is_empty());
            }
        }
    }

    #[test]
    fn committed_snapshot_retains_the_functions_and_offsets_of_native_comparisons() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        for &format in SerializationFormat::ALL {
            let engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            restored.run(RunLimit::Unlimited).unwrap();
            restored
                .load_str(
                    "(assert (fixture-left 0.1) (fixture-right 1.1) (fixture-right 9.0)
                             (fixture-pair 1 2.0) (fixture-pair 1 2))",
                )
                .unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
            assert_eq!(restored.get_output("t"), Some("pair 1 2.0\njoin 0.1 1.1\n"));
        }
    }

    #[test]
    fn committed_snapshot_retains_the_addresses_that_later_patterns_join_on() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        for &format in SerializationFormat::ALL {
            let engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            restored.run(RunLimit::Unlimited).unwrap();
            // One holder names a fact that the snapshot had matched, the other
            // one a new fact.
            restored
                .load_str(
                    "(assert (fixture-address-holder
                       (nth$ 1 (find-fact ((?f fixture-address-item)) TRUE))))
                     (assert (fixture-address-holder (assert (fixture-address-item 3))))
                     (assert (fixture-address-go))",
                )
                .unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 3);
            assert_eq!(
                restored.get_output("t"),
                Some("holds 1\nholds 3\nlacks 2\n")
            );
            assert!(restored.action_diagnostics().is_empty());
        }
    }

    /// Resumes a fixture that saved one `fixture-text` fact, and returns the
    /// string of that fact as it was restored in the last format.
    fn verify_text_resume(bytes: &[u8], text: &str, symbol: &str) -> FerricString {
        let mut stored = None;
        for &format in SerializationFormat::ALL {
            let engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            let rows = restored.find_facts("fixture-text").unwrap();
            let [(_, Fact::Ordered(row))] = rows[..] else {
                panic!("expected one saved text fact");
            };
            let [Value::String(saved_text), Value::Symbol(saved_symbol)] = row.fields.as_slice()
            else {
                panic!("expected a string and a symbol: {:?}", row.fields);
            };
            assert_eq!(saved_text.as_str(), text);
            assert_eq!(restored.resolve_core_symbol(*saved_symbol), Some(symbol));
            stored = Some(saved_text.clone());

            restored.run(RunLimit::Unlimited).unwrap();
            let quoted = text.replace('"', "\\\"");
            restored
                .load_str(&format!("(assert (fixture-text-go \"{quoted}\" {symbol}))"))
                .unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            assert_eq!(
                restored.get_output("t"),
                Some(format!("text {text} {symbol}\n").as_str())
            );
        }
        stored.unwrap()
    }

    // One committed fixture for each string encoding: the bytes of the other
    // one would not show a changed layout.
    #[test]
    fn committed_utf8_snapshot_retains_strings_and_symbols() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        let engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        assert_eq!(engine.config.string_encoding, StringEncoding::Utf8);
        assert!(engine.create_string("\u{e9}").is_ok());
        let stored = verify_text_resume(bytes, "saved \"caf\u{e9}\"", "saved-caf\u{e9}");
        assert!(matches!(stored, FerricString::Utf8(_)));
    }

    #[test]
    fn committed_ascii_snapshot_retains_strings_and_symbols() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26-ascii.cbor");
        let engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
        assert_eq!(engine.config.string_encoding, StringEncoding::Ascii);
        assert!(engine.create_string("\u{e9}").is_err());
        let stored = verify_text_resume(bytes, "saved \"text\"", "saved-symbol");
        assert!(matches!(stored, FerricString::Ascii(_)));
    }

    #[test]
    fn ascii_engines_store_strings_and_symbols_as_text() {
        const LENGTH: usize = 10_000;
        let source = format!(
            "(deffacts seed (text \"{}\" {}))",
            "x".repeat(LENGTH),
            "y".repeat(LENGTH)
        );
        for &format in SerializationFormat::ALL {
            let size = |config| {
                let engine = Engine::with_rules_config(&source, config).unwrap();
                engine.serialize(format).unwrap().len()
            };
            let utf8 = size(EngineConfig::utf8());
            // Only the names of the encodings differ in length.
            for ascii in [
                size(EngineConfig::ascii()),
                size(EngineConfig::ascii_symbols_utf8_strings()),
            ] {
                assert!(
                    ascii.abs_diff(utf8) < LENGTH / 20,
                    "{format:?}: {ascii} bytes in ASCII mode, {utf8} in UTF-8 mode"
                );
            }
        }
        let engine =
            Engine::with_rules_config("(deffacts seed (text \"xxxxx\"))", EngineConfig::ascii())
                .unwrap();
        let json = engine.serialize(SerializationFormat::Json).unwrap();
        let json = std::str::from_utf8(&json[HEADER_LEN..]).unwrap();
        assert!(json.contains(r#"{"String":{"Ascii":"xxxxx"}}"#));
    }

    #[test]
    fn snapshots_reject_non_ascii_entries_in_the_ascii_symbol_pool() {
        let engine =
            Engine::with_rules_config("(deffacts seed (name))", EngineConfig::ascii()).unwrap();
        for pool in ["ascii_strings", "ascii_to_id"] {
            let result = alter_state(&engine, |state| {
                let entry = &mut state["symbol_table"][pool][0];
                let text = if entry.is_array() {
                    &mut entry[0]
                } else {
                    entry
                };
                assert!(text.is_string(), "{pool} must hold text");
                *text = "\u{e9}".into();
            });
            assert!(
                matches!(result, Err(SerializationError::Decode(ref message)) if message.contains("ASCII")),
                "{pool}"
            );
        }
    }

    #[test]
    fn committed_snapshot_keeps_what_the_pattern_network_found() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        for &format in SerializationFormat::ALL {
            let engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            restored.run(RunLimit::Unlimited).unwrap();
            // The limit was 1 when the values 1, 2 and 3 were tested.
            restored.eval_str("(bind ?*fixture-limit* 0)").unwrap();
            restored.load_str("(assert (fixture-walk-ready))").unwrap();
            restored.load_str("(assert (fixture-walk 1))").unwrap();
            restored.run(RunLimit::Unlimited).unwrap();
            assert_eq!(
                restored.get_output("t"),
                Some("above 1\nabove 2\nabove 3\nsome above 2\n")
            );
            restored.clear_output_channel("t");
            // Each of these takes the deciding match away. An error decides in
            // its place, unless its fact is older.
            let limited = |engine: &Engine, value: i64| {
                let facts = engine.find_facts("fixture-limited").unwrap();
                let has_value = |fact: &Fact| match fact {
                    Fact::Ordered(fact) => {
                        matches!(fact.fields[0], Value::Integer(it) if it == value)
                    }
                    Fact::Template(_) => false,
                };
                facts.iter().find(|(_, fact)| has_value(fact)).unwrap().0
            };
            let symbol = restored.symbol_value("a").unwrap();
            let symbol = restored.assert_ordered("fixture-limited", symbol).unwrap();
            assert!(restored.action_diagnostics().is_empty(), "both are decided");
            for (value, errors) in [(4, 0), (5, 2)] {
                restored.retract(limited(&restored, value)).unwrap();
                assert_eq!(restored.action_diagnostics().len(), errors);
                assert_eq!(restored.agenda_len(), 0);
            }
            restored.retract(symbol).unwrap();
            restored.run(RunLimit::Unlimited).unwrap();
            assert_eq!(restored.get_output("t"), Some("none above 2\n"));
        }
    }

    #[test]
    fn committed_snapshot_keeps_the_relations_of_modules_apart() {
        // CLIPS 6.30 prints the same. The conditions of the rules differ only in the
        // relation that `fixture-own` means in their modules.
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        for &format in SerializationFormat::ALL {
            let resume = |engine: &Engine| {
                let bytes = engine.serialize(format).unwrap();
                let mut restored = Engine::deserialize(&bytes, format).unwrap();
                restored.clear_output_channel("t");
                restored
            };
            let engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
            let mut engine = resume(&engine);
            engine.run(RunLimit::Unlimited).unwrap();
            let tick = "FIXTURE-OWNER::fixture-tick";
            engine.assert_ordered(tick, 3_i64).unwrap();
            engine.run(RunLimit::Unlimited).unwrap();
            assert_eq!(engine.get_output("t"), Some("owner 3 5\nimporter 3 5\n"));

            let mut engine = resume(&engine);
            engine.assert_ordered(tick, 0_i64).unwrap();
            engine.run(RunLimit::Unlimited).unwrap();
            assert_eq!(
                engine.get_output("t"),
                Some("owner 0 5\nimporter 0 5\nother 0 1\n")
            );

            engine.clear_output_channel("t");
            engine
                .load_str(
                    "(defrule FIXTURE-OTHER::late
                       (fixture-tick ?n)
                       (test (any-factp ((?own fixture-own)) (> (nth$ 1 ?own:implied) ?n)))
                       => (printout t \"late \" ?n crlf))",
                )
                .unwrap();
            engine.set_focus("FIXTURE-OTHER").unwrap();
            engine.run(RunLimit::Unlimited).unwrap();
            assert_eq!(engine.get_output("t"), Some("late 0\n"));

            assert_eq!(integer_rows(&engine, "fixture-own"), [[1], [5]]);
            assert_eq!(integer_rows(&engine, "FIXTURE-OTHER::fixture-own"), [[1]]);
            assert!(engine.action_diagnostics().is_empty());
        }
    }

    /// Forge a snapshot of three modules, and expect an error that contains `expected`.
    fn reject_forged_relation(
        forged: &str,
        expected: &str,
        change: impl FnOnce(&mut serde_json::Value),
    ) {
        // MAIN = 0, A = 1, B = 2 and C = 3. A and C have a relation and B a deftemplate
        // `item`.
        let engine = Engine::with_rules(
            "(defmodule A) (deffacts A::seed (item 1))
             (defrule A::see (other) (test (any-factp ((?f item)) TRUE)) =>)
             (defrule A::walk (other ?x&:(any-factp ((?f item)) TRUE)) =>)
             (defmodule B) (deftemplate B::item (slot x)) (deffacts B::seed (own 1))
             (defmodule C) (deffacts C::seed (item 1))",
        )
        .unwrap();
        assert!(alter_state(&engine, |_| {}).is_ok());
        let result = alter_state(&engine, change);
        assert!(
            matches!(&result, Err(SerializationError::InvalidState(message))
                if message.contains(expected)),
            "{forged}: {:?}",
            result.err()
        );
    }

    #[test]
    fn snapshots_reject_facts_of_relations_that_their_modules_do_not_have() {
        for (forged, module) in [
            ("a fact of a relation that no module declares", 0),
            (
                "a fact of a relation that is a deftemplate in its module",
                2,
            ),
            ("a fact of a relation of a missing module", 9),
        ] {
            // Change the module of the only fact of A.
            reject_forged_relation(forged, "does not belong", |state| {
                let facts = &mut state["fact_base"];
                for slot in facts["facts"].as_array_mut().unwrap() {
                    if let Some(owner) = slot.pointer_mut("/value/fact/Ordered/relation/1") {
                        if *owner == 1 {
                            *owner = module.into();
                        }
                    }
                }
                for entry in facts["by_relation"].as_array_mut().unwrap() {
                    if entry[0][1] == 1 {
                        entry[0][1] = module.into();
                    }
                }
            });
        }
        for (forged, module, expected) in [
            (
                "a deffacts with a relation that is a deftemplate",
                2,
                "does not belong",
            ),
            (
                "a deffacts with a relation that its module does not see",
                3,
                "does not see",
            ),
        ] {
            reject_forged_relation(forged, expected, |state| {
                let fact = &mut state["registered_deffacts"][0]["facts"][0];
                fact["Ordered"]["relation"][1] = module.into();
            });
        }
        reject_forged_relation("a relation without an owner", "does not belong", |state| {
            let declared = state["template_declarations"].as_array_mut().unwrap();
            declared.retain(|it| it[1] != "own");
        });
    }

    fn change_each(value: &mut serde_json::Value, change: &dyn Fn(&mut serde_json::Value)) {
        change(value);
        match value {
            serde_json::Value::Array(items) => {
                for item in items {
                    change_each(item, change);
                }
            }
            serde_json::Value::Object(fields) => {
                for field in fields.values_mut() {
                    change_each(field, change);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn snapshots_reject_patterns_and_queries_of_relations_that_their_modules_do_not_have() {
        fn change_queries(value: &mut serde_json::Value) {
            change_each(value, &|it| {
                // The stored form of `ExpressionToken::Relation`.
                if it.as_array().is_some_and(|it| it.len() == 3 && it[0] == 14) {
                    it[2] = 0.into();
                }
            });
        }
        reject_forged_relation("a pattern", "does not belong", |state| {
            change_each(state, &|it| {
                if let Some(relation) = it.get_mut("OrderedRelation") {
                    relation[1] = 0.into();
                }
            });
        });
        reject_forged_relation("a query", "does not belong", change_queries);
        reject_forged_relation("a query of a walked pattern", "does not belong", |state| {
            // The copy among the pattern nodes stays as it is.
            change_queries(&mut state["rete"]["alpha"]);
            change_queries(&mut state["compiler"]["alpha_path_cache"]);
        });
    }

    #[test]
    fn snapshots_limit_the_search_for_the_relations_of_deffacts() {
        // Each of the last modules looks for `p` in the list of `HUB`.
        let mut names = vec!["x".to_owned(); 10_000];
        names.push("p".to_owned());
        let hub = format!("(defmodule HUB (export deftemplate {}))", names.join(" "));
        let source = "(deffacts HUB::seed (p 1)) (defmodule USER (import HUB ?ALL))
             (deffacts USER::seed (p 2))";
        let mut engine = Engine::with_rules(&format!("{hub}{source}")).unwrap();
        assert!(engine.serialize(SerializationFormat::Cbor).is_ok());

        let user = engine.module_registry.get_by_name("USER").unwrap();
        let imports = engine.module_registry.get(user).unwrap().imports.clone();
        let seed = engine.registered_deffacts[1].clone();
        for number in 0..1_000 {
            let modules = &mut engine.module_registry;
            let module = modules.register(&format!("M{number}"), Vec::new(), imports.clone());
            let seed = seed.clone();
            engine
                .registered_deffacts
                .push(crate::engine::RegisteredDeffacts { module, ..seed });
        }
        engine.debug_assert_consistency();
        assert!(matches!(
            engine.serialize(SerializationFormat::Cbor),
            Err(SerializationError::LimitExceeded("validation work"))
        ));
    }

    #[test]
    fn snapshots_reject_symbols_of_another_encoding() {
        // Otherwise `item` could be two symbols and so two relations.
        for (encoding, unused) in [
            (StringEncoding::Utf8, "ascii"),
            (StringEncoding::Ascii, "utf8"),
            (StringEncoding::AsciiSymbolsUtf8Strings, "utf8"),
        ] {
            let mut config = EngineConfig::default();
            config.string_encoding = encoding;
            let engine = Engine::with_rules_config("(deffacts seed (item a))", config).unwrap();
            assert!(alter_state(&engine, |_| {}).is_ok());
            let result = alter_state(&engine, |state| {
                let symbols = &mut state["symbol_table"];
                symbols[format!("{unused}_strings")] = serde_json::json!(["item"]);
                symbols[format!("{unused}_to_id")] = serde_json::json!([["item", 0]]);
            });
            assert!(
                matches!(&result, Err(SerializationError::InvalidState(message))
                    if message.contains("symbol of another encoding")),
                "{encoding:?}: {:?}",
                result.err()
            );
        }
    }

    #[test]
    fn stored_assertions_with_an_invalid_relation_name_fail_without_a_trace() {
        // Source text refuses such names.
        let engine = Engine::with_rules(
            "(defmodule A (export ?ALL)) (deffacts A::seed (p 1))
             (deffunction MAIN::add () (assert (placeholder 1)))",
        )
        .unwrap();
        for name in ["A::p", "NONE::p", "A::", ""] {
            let mut restored = alter_state(&engine, |state| {
                change_each(&mut state["functions"], &|it| {
                    if *it == "placeholder" {
                        *it = name.into();
                    }
                });
            })
            .unwrap();
            let result = restored.eval_str("(add)");
            assert!(result.is_err(), "`{name}`: {result:?}");
            assert_eq!(restored.find_facts("p").unwrap().len(), 1);
            restored.debug_assert_consistency();
            assert!(restored.serialize(SerializationFormat::Json).is_ok());
        }
    }

    #[test]
    fn snapshots_reject_a_deftemplate_in_place_of_the_initial_fact() {
        let engine = Engine::with_rules("(deftemplate own (slot x))").unwrap();
        let empty = Engine::new(EngineConfig::default());
        let forge = |rename: bool| {
            alter_state(&engine, |state| {
                // An engine that has loaded nothing does not have the fact yet.
                state["fact_base"] = serde_json::to_value(&empty.fact_base).unwrap();
                state["initial_fact_id"] = serde_json::Value::Null;
                if rename {
                    let declared = state["template_declarations"].as_array_mut().unwrap();
                    declared.retain(|it| it[1] != "own");
                    change_each(state, &|it| {
                        if *it == "own" {
                            *it = "initial-fact".into();
                        }
                    });
                }
            })
        };
        forge(false).unwrap().debug_assert_consistency();
        let result = forge(true);
        assert!(
            matches!(&result, Err(SerializationError::InvalidState(message))
                if message.contains("invalid initial-fact identity")),
            "{:?}",
            result.err()
        );
    }

    #[test]
    fn snapshots_reject_an_initial_fact_of_another_module() {
        // A has an ordinary relation `initial-fact` with a fact like the protected one.
        let mut engine = Engine::with_rules("(defmodule A)").unwrap();
        engine.assert_ordered("A::initial-fact", ()).unwrap();
        let result = alter_state(&engine, |state| {
            let facts = state["fact_base"]["facts"].as_array().unwrap();
            let own = facts.iter().find_map(|slot| {
                let entry = &slot["value"];
                let of_a = entry["fact"]["Ordered"]["relation"][1] == 1;
                of_a.then(|| entry["id"].clone())
            });
            state["initial_fact_id"] = own.unwrap();
        });
        assert!(
            matches!(&result, Err(SerializationError::InvalidState(message))
                if message.contains("invalid initial-fact identity")),
            "{:?}",
            result.err()
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn snapshots_reject_groups_and_shared_joins_that_do_not_fit_the_matches() {
        type Change = fn(&mut serde_json::Value);

        fn node<'a>(state: &'a mut serde_json::Value, kind: &str) -> &'a mut serde_json::Value {
            let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
            let found = nodes.iter_mut().find(|it| !it[1][kind].is_null());
            &mut found.unwrap()[1][kind]
        }
        /// The results of a group that has some, and its open matches.
        fn group(state: &mut serde_json::Value) -> &mut serde_json::Value {
            let groups = &mut state["rete"]["beta"]["ncc_memories"][0]["groups"];
            let has_results = |it: &&mut serde_json::Value| !it[0].as_array().unwrap().is_empty();
            let groups = groups.as_array_mut().unwrap();
            groups.iter_mut().find(has_results).unwrap()
        }
        /// The result that holds matches, and those matches.
        fn held(state: &mut serde_json::Value) -> &mut serde_json::Value {
            &mut state["rete"]["beta"]["ncc_memories"][0]["held"][0]
        }
        /// The order in which a late rule sees the matches of a shared join.
        fn late(state: &mut serde_json::Value) -> &mut serde_json::Value {
            let memories = state["rete"]["beta"]["memories"].as_array_mut().unwrap();
            let is_late = |it: &&mut serde_json::Value| {
                it["late_orders"]
                    .as_array()
                    .is_some_and(|it| !it.is_empty())
            };
            &mut memories.iter_mut().find(is_late).unwrap()["late_orders"][0][1]
        }
        /// Where the rule `third` finds its variables, which its actions read.
        fn variables(state: &mut serde_json::Value) -> &mut Vec<serde_json::Value> {
            let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
            let third = |it: &&mut serde_json::Value| it[1]["Terminal"]["rule"] == 3;
            let terminal = &mut nodes.iter_mut().find(third).unwrap()[1]["Terminal"];
            terminal["variables"]["fields"].as_array_mut().unwrap()
        }

        let mut engine = Engine::with_rules(
            "(defrule first (item ?x ?y) (test (< (+ ?x 0) ?y)) (go) =>)
             (defrule second (item ? ?b) (key ?b) =>)
             (defrule third (item ?a ?b) (test (< (+ ?a 0) ?b)) (key ?a)
               => (printout t ?a ?b))
             (defrule group (item ? ?y) (not (and (part ?y ?p) (lid ?p))) =>)",
        )
        .unwrap();
        for fact in [
            "part 9 a", "part 9 b", "lid a", "lid b", "item 1 9", "item 2 9", "item 3 8",
        ] {
            engine.load_str(&format!("(assert ({fact}))")).unwrap();
        }
        engine
            .load_str("(defrule late (item ?x ?y) (go) =>)")
            .unwrap();
        engine.debug_assert_consistency();
        assert!(alter_state(&engine, |_| ()).is_ok());

        let changes: &[(&str, Change)] = &[
            ("a group whose result is gone", |state| {
                group(state)[0].as_array_mut().unwrap().remove(0);
            }),
            ("results in another order", |state| {
                group(state)[0].as_array_mut().unwrap().reverse();
            }),
            ("a result in a group of its own", |state| {
                let result = group(state)[0].as_array_mut().unwrap().pop();
                let groups = &mut state["rete"]["beta"]["ncc_memories"][0]["groups"];
                let groups = groups.as_array_mut().unwrap();
                groups.push(serde_json::json!([[result], []]));
            }),
            ("a result in two groups", |state| {
                let results = group(state)[0].clone();
                let groups = &mut state["rete"]["beta"]["ncc_memories"][0]["groups"];
                let mut groups = groups.as_array_mut().unwrap().iter_mut();
                let other = groups.find(|it| it[0].as_array().unwrap().is_empty());
                other.unwrap()[0] = results;
            }),
            ("an empty group", |state| {
                let groups = &mut state["rete"]["beta"]["ncc_memories"][0]["groups"];
                let groups = groups.as_array_mut().unwrap();
                groups.push(serde_json::json!([[], []]));
            }),
            ("a match that no result holds", |state| {
                let held = held(state)[1].as_array_mut().unwrap().remove(0);
                group(state)[1] = serde_json::json!([held]);
            }),
            ("a match that is held and open", |state| {
                let held = held(state)[1][0].clone();
                group(state)[1] = serde_json::json!([held]);
            }),
            ("a match without its group", |state| {
                held(state)[1].as_array_mut().unwrap().remove(0);
            }),
            ("a younger result that holds matches", |state| {
                held(state)[0] = group(state)[0][1].clone();
            }),
            ("a match that holds others", |state| {
                held(state)[0] = held(state)[1][0].clone();
            }),
            ("a rank that repeats", |state| {
                let parents = &mut state["rete"]["beta"]["ncc_memories"][0]["parents"];
                parents[1][1] = parents[0][1].clone();
            }),
            ("ranks without room", |state| {
                state["rete"]["beta"]["ncc_memories"][0]["next_rank"] = serde_json::json!(u64::MAX);
            }),
            ("a held match that goes on", |state| {
                let held = held(state)[1][0].clone();
                let parents = &mut state["rete"]["beta"]["ncc_memories"][0]["parents"];
                let parents = parents.as_array_mut().unwrap();
                let held_parent = parents.iter_mut().find(|it| it[0] == held);
                held_parent.unwrap()[2] = held;
            }),
            ("an existential group", |state| {
                node(state, "Ncc")["exists"] = serde_json::json!(true);
            }),
            ("a group that ends before it starts", |state| {
                let parent = node(state, "Ncc")["parent"].clone();
                node(state, "NccPartner")["parent"] = parent;
            }),
            ("a join that binds a field twice", |state| {
                let bindings = node(state, "Join")["bindings"].as_array_mut().unwrap();
                bindings.push(bindings[0].clone());
            }),
            ("a rule that reads an unbound variable", |state| {
                variables(state)[0][1][1] = serde_json::json!(40);
            }),
            ("a rule with one variable twice", |state| {
                let again = variables(state)[1].clone();
                variables(state).push(again);
            }),
            ("a rule that lacks a variable of its actions", |state| {
                assert_eq!(variables(state).len(), 2);
                variables(state).pop();
            }),
            ("a rule without its terminal", |state| {
                let terminals = &mut state["rete"]["beta"]["terminals"];
                terminals.as_array_mut().unwrap().pop();
            }),
            ("a rule with the terminal of another", |state| {
                let terminals = &mut state["rete"]["beta"]["terminals"];
                let other = terminals[0][1].clone();
                terminals[0][1] = terminals[1][1].clone();
                terminals[1][1] = other;
            }),
            ("a birth that repeats", |state| {
                let births = &mut state["rete"]["token_store"]["births"];
                let live: Vec<_> = (0..births.as_array().unwrap().len())
                    .filter(|&it| !births[it]["value"].is_null())
                    .collect();
                births[live[0]]["value"] = births[live[1]]["value"].clone();
            }),
            ("births without room", |state| {
                state["rete"]["token_store"]["next_birth"] = serde_json::json!(u64::MAX);
            }),
            ("a late order without its original", |state| {
                late(state)["copied"] = serde_json::json!(1000);
            }),
            ("a late order that is its own original", |state| {
                let memories = state["rete"]["beta"]["memories"].as_array_mut().unwrap();
                for memory in memories {
                    for order in memory["late_orders"].as_array_mut().unwrap() {
                        order[1]["copied"] = order[0].clone();
                    }
                }
            }),
            ("a late order with a step to nowhere", |state| {
                late(state)["skipped"] = serde_json::json!(1000);
            }),
            ("a late order with a wrong number of originals", |state| {
                late(state)["depth"] = serde_json::json!(7);
            }),
            ("a late order from the wrong side", |state| {
                late(state)["from_right"] = serde_json::json!(true);
            }),
            (
                "a late order of a removed node that nothing copied",
                |state| {
                    let beta = &mut state["rete"]["beta"];
                    let removed = beta["next_node_id"].as_u64().unwrap();
                    beta["next_node_id"] = serde_json::json!(removed + 1);
                    let memories = beta["memories"].as_array_mut().unwrap();
                    for memory in memories {
                        let orders = memory["late_orders"].as_array_mut().unwrap();
                        if let Some(mut order) = orders.first().cloned() {
                            order[0] = serde_json::json!(removed);
                            orders.push(order);
                        }
                    }
                },
            ),
            ("a late order from the future", |state| {
                late(state)["since"] = serde_json::json!(u64::MAX);
            }),
            ("a late order with the time of a birth", |state| {
                let births = &state["rete"]["token_store"]["births"];
                let births = births.as_array().unwrap().iter();
                let last = births.filter_map(|it| it["value"].as_u64()).max();
                late(state)["since"] = serde_json::json!(last);
            }),
            ("a late order of a foreign node", |state| {
                let memories = state["rete"]["beta"]["memories"].as_array_mut().unwrap();
                for memory in memories {
                    for order in memory["late_orders"].as_array_mut().unwrap() {
                        order[0] = serde_json::json!(0);
                    }
                }
            }),
        ];
        for (change, alter) in changes {
            let result = alter_state(&engine, alter);
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_)))
                    || (*change == "a join that binds a field twice"
                        && matches!(result, Err(SerializationError::Decode(_)))),
                "{change}: {:?}",
                result.err()
            );
        }
    }

    #[test]
    fn snapshots_reject_entries_of_tokens_that_do_not_fit_the_network() {
        type Change = fn(&mut serde_json::Value);

        /// The one entry of a token, as the node and the time.
        fn entry(state: &mut serde_json::Value) -> &mut serde_json::Value {
            let entries = state["rete"]["token_store"]["entries"].as_array_mut();
            let mut entries = entries.unwrap().iter_mut().map(|it| &mut it["value"]);
            let entry = entries.find(|it| !it.is_null()).unwrap();
            assert_eq!(entry.as_array().unwrap().len(), 1);
            entry
        }

        let mut engine = Engine::with_rules(
            "(defrule one (not (and (a ?) (b ?))) =>)
             (defrule two (not (and (a ?) (b ?) (b ?))) =>)",
        )
        .unwrap();
        engine.load_str("(assert (a 3) (b 3))").unwrap();
        assert!(alter_state(&engine, |_| ()).is_ok());
        let changes: &[(&str, Change)] = &[
            ("an entry of a node elsewhere", |state| {
                entry(state)[0][0] = state["rete"]["beta"]["root_id"].clone();
            }),
            ("an entry before the birth of the token", |state| {
                entry(state)[0][1] = serde_json::json!(0);
            }),
            ("an entry from the future", |state| {
                entry(state)[0][1] = state["rete"]["token_store"]["next_birth"].clone();
            }),
            ("an entry with the time of a birth", |state| {
                let time = entry(state)[0][1].as_u64().unwrap();
                entry(state)[0][1] = serde_json::json!(time - 1);
            }),
            ("two entries of one node", |state| {
                let mut again = entry(state)[0].clone();
                let next = &mut state["rete"]["token_store"]["next_birth"];
                again[1] = next.clone();
                *next = serde_json::json!(next.as_u64().unwrap() + 1);
                entry(state).as_array_mut().unwrap().push(again);
            }),
            ("no entry", |state| {
                entry(state).as_array_mut().unwrap().clear();
            }),
        ];
        for (change, alter) in changes {
            let result = alter_state(&engine, alter);
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{change}: {:?}",
                result.err()
            );
        }
        // Without the rule, no token enters its node.
        engine.eval_str("(undefrule one)").unwrap();
        assert!(alter_state(&engine, |state| {
            let entries = state["rete"]["token_store"]["entries"].as_array();
            let none = |it: &serde_json::Value| it["value"].is_null();
            assert!(entries.unwrap().iter().all(none));
        })
        .is_ok());
    }

    /// A snapshot does not store what a group reads of the facts before it. A restored
    /// engine finds it in the conditions of the group, also before there is any match.
    #[test]
    fn restored_groups_know_which_matches_they_concern() {
        let conditions = [
            "(a ?x) (not (and (b ?x) (c ?x)))",
            "(a ?x) (exists (b ?y) (c ?z) (test (eq (+ ?y ?z) (* 2 ?x))))",
            "(a ?x) (not (and (b ?) (not (and (b ?x) (c ?x)))))",
            "(a ?x) (not (and (b ?y) (not (and (b ?y) (c ?z&:(evenp (- ?z ?x)))))))",
            "?f <- (a ?x) (not (and (b ?) (r ?g&:(eq (fact-index ?g) (fact-index ?f)))))",
            "?f <- (a ?x) (not (and (b ?) (r ?f)))",
            "(a ?x) (not (and (b ?) (not (c ?x)) (test (> (abs ?x) 1))))",
            "(a $?m) (not (and (b ?y) (c ?y) (test (member$ ?y ?m))))",
            "(a $? ?x $?) (b ?x) (not (and (c ?y) (d ?z&:(eq (+ ?y ?z) (+ ?x 0)))))",
        ];
        let facts = [
            "(a 1)", "(a 2)", "(b 1)", "(c 1)", "(b 3)", "(c 3)", "(c 2)", "(d 0)", "(b 2)",
            "(a 3)",
        ];
        for conditions in conditions {
            let rules = |engine: &mut Engine, names: &[&str]| {
                for name in names {
                    // The second one has the same conditions under other names.
                    let conditions = if *name == "other" {
                        conditions.replace("?x", "?u").replace("?y", "?v")
                    } else {
                        conditions.to_owned()
                    };
                    let rule = format!(
                        "(defrule {name} ?first <- {conditions} =>
                           (printout t {name} (fact-index ?first) crlf))"
                    );
                    let rule = rule.replace("?first <- ?f <- ", "?f <- ");
                    let rule = if conditions.starts_with("?f") {
                        rule.replace("?first", "?f")
                    } else {
                        rule
                    };
                    engine.load_str(&rule).unwrap();
                }
            };
            let act = |mut engine: Engine, save: bool| {
                for fact in facts {
                    if save {
                        engine = alter_state(&engine, |_| ()).unwrap();
                    }
                    engine.load_str(&format!("(assert {fact})")).unwrap();
                }
                engine
                    .eval_str(
                        "(do-for-all-facts ((?a a)) (neq ?a:implied (create$ 2)) (assert (r ?a)))",
                    )
                    .unwrap();
                engine.debug_assert_consistency();
                engine.run(RunLimit::Unlimited).unwrap();
                engine
                    .eval_str("(do-for-fact ((?c c)) TRUE (retract ?c))")
                    .unwrap();
                engine.run(RunLimit::Unlimited).unwrap();
                engine.get_output("t").unwrap_or_default().to_owned()
            };
            let engine = |removed: bool| {
                let mut engine = Engine::new(EngineConfig::utf8());
                // This one has a test of a group outside of any, so it comes first there.
                let path = "?f <- (a ?x) (b ?) (r ?g&:(eq (fact-index ?g) (fact-index ?f)))";
                engine
                    .load_str(&format!("(defrule path {path} =>)"))
                    .unwrap();
                rules(&mut engine, &["one", "other"]);
                if removed {
                    engine.eval_str("(undefrule one)").unwrap();
                }
                engine
            };
            for removed in [false, true] {
                let expected = act(engine(removed), false);
                assert!(expected.contains("other"), "{conditions}: {expected}");
                assert_eq!(act(engine(removed), true), expected, "{conditions}");
            }
        }
    }

    /// What tells which rules share a test, and who runs it, decides about matches only
    /// when rules or facts come and go. A snapshot has to be right about it all the same.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn snapshots_reject_tests_and_patterns_that_do_not_belong_to_their_rules() {
        type Change = fn(&mut serde_json::Value);

        /// The rules that own a test at the first node or memory that has one.
        fn owners(entries: &mut serde_json::Value) -> Option<&mut Vec<serde_json::Value>> {
            match entries {
                serde_json::Value::Object(fields) => {
                    if fields.contains_key("owners") {
                        return fields["owners"].as_array_mut();
                    }
                    fields.values_mut().find_map(owners)
                }
                serde_json::Value::Array(entries) => entries.iter_mut().find_map(owners),
                _ => None,
            }
        }
        fn test_owners(state: &mut serde_json::Value) -> &mut Vec<serde_json::Value> {
            owners(&mut state["rete"]["beta"]["nodes"]).unwrap()
        }
        fn walk_owners(state: &mut serde_json::Value) -> &mut Vec<serde_json::Value> {
            owners(&mut state["rete"]["alpha"]["memories"]).unwrap()
        }
        /// What a pattern node keeps about the facts before it.
        fn late(state: &mut serde_json::Value) -> &mut serde_json::Value {
            let nodes = state["rete"]["beta"]["patterns"]["nodes"].as_array_mut();
            let mut nodes = nodes.unwrap().iter_mut().map(|node| &mut node[1]["late"]);
            nodes.find(|late| !late.is_null()).unwrap()
        }
        /// Let the first template in the keys of tests be an unknown one.
        fn forget_template(keys: &mut serde_json::Value) -> bool {
            if keys[0] == 9 && !keys[1]["idx"].is_null() {
                keys[1]["idx"] = serde_json::json!(9);
                return true;
            }
            match keys {
                serde_json::Value::Object(fields) => fields.values_mut().any(forget_template),
                serde_json::Value::Array(items) => items.iter_mut().any(forget_template),
                _ => false,
            }
        }
        /// Change the first value under a name in the keys of tests.
        fn change(keys: &mut serde_json::Value, name: &str, new: &serde_json::Value) -> bool {
            match keys {
                serde_json::Value::Object(fields) => {
                    if let Some(value) = fields.get_mut(name) {
                        *value = new.clone();
                        return true;
                    }
                    fields.values_mut().any(|field| change(field, name, new))
                }
                serde_json::Value::Array(items) => {
                    items.iter_mut().any(|item| change(item, name, new))
                }
                _ => false,
            }
        }

        let mut engine = Engine::with_rules(
            "(deftemplate t (slot s))
             (defrule one (a ?x) (test (or (neq ?x foo) (any-factp ((?f t)) (eq ?f:s ?x)))) =>)
             (defrule two (a ?y) (test (or (neq ?y foo) (any-factp ((?f t)) (eq ?f:s ?y)))) =>)
             (defrule split-one (l $? ?x&:(any-factp ((?f t)) (eq ?f:s ?x)) $?) =>)
             (defrule split-two (l $? ?y&:(any-factp ((?f t)) (eq ?f:s ?y)) $?) (a ?) =>)
             (defrule plain (a ?) (c) =>)",
        )
        .unwrap();
        engine.load_str("(assert (a 1))").unwrap();
        engine.load_str("(defrule late (a ?x) (b ?x) =>)").unwrap();
        engine.debug_assert_consistency();
        assert!(alter_state(&engine, |_| ()).is_ok());

        let changes: &[(&str, Change)] = &[
            ("a rule that does not own its test", |state| {
                assert_eq!(test_owners(state).len(), 2);
                test_owners(state).pop();
            }),
            ("a rule that owns the test of others", |state| {
                let mut foreign = test_owners(state)[0].clone();
                foreign["rule"] = serde_json::json!(5);
                foreign["variables"]["fields"] = serde_json::json!([]);
                test_owners(state).push(foreign);
            }),
            ("a rule that owns a test twice", |state| {
                let again = test_owners(state)[1].clone();
                test_owners(state).push(again);
            }),
            ("a test that lacks one of its variables", |state| {
                assert_eq!(test_owners(state).len(), 2);
                test_owners(state)[1]["variables"]["fields"] = serde_json::json!([]);
            }),
            ("a pattern test that lacks one of its variables", |state| {
                let test = &mut walk_owners(state)[1]["expressions"][0];
                assert_eq!(test["variables"].as_array().unwrap().len(), 1);
                test["variables"] = serde_json::json!([]);
            }),
            ("a rule that does not own its pattern", |state| {
                assert_eq!(walk_owners(state).len(), 2);
                walk_owners(state).pop();
            }),
            ("a rule that owns the pattern of others", |state| {
                let mut foreign = walk_owners(state)[0].clone();
                foreign["rule"] = serde_json::json!(5);
                walk_owners(state).push(foreign);
            }),
            ("a pattern that waits for later facts", |state| {
                late(state)["before"] = serde_json::json!(3);
            }),
            ("a late pattern without earlier facts", |state| {
                late(state)["before"] = serde_json::json!(0);
            }),
            ("a pattern that came after its rule", |state| {
                late(state)["installation"] = serde_json::json!(u32::MAX);
            }),
            ("a pattern that came before all rules", |state| {
                late(state)["installation"] = serde_json::json!(0);
            }),
            ("a join test with an unknown symbol", |state| {
                let keys = &mut state["compiler"]["shared_nodes"];
                assert!(change(keys, "Symbol", &serde_json::json!({"Utf8": 999})));
            }),
            ("a join test with an unknown template", |state| {
                let keys = &mut state["compiler"]["shared_nodes"];
                assert!(forget_template(keys));
            }),
            ("a pattern test with an unknown template", |state| {
                let keys = &mut state["rete"]["beta"]["patterns"]["tree"];
                let keys = keys.as_array_mut().unwrap().iter_mut();
                let mut tests = keys.map(|edge| &mut edge[0]["key"]["tests"]);
                assert!(tests.any(forget_template));
            }),
        ];
        for (change, alter) in changes {
            let result = alter_state(&engine, alter);
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{change}: {:?}",
                result.err()
            );
        }
    }

    /// A rule can have thousands of test CEs at one join. The check of what they read goes
    /// through the variables there once for all of them, and none can be listed twice.
    #[test]
    fn the_tests_of_a_join_are_checked_together() {
        let variables: Vec<_> = (0..300).map(|it| format!(" ?v{it}")).collect();
        let tests: Vec<_> = (0..300)
            .map(|it| format!("(test (evenp ?v{it}))"))
            .collect();
        let (variables, tests) = (variables.concat(), tests.concat());
        let engine = Engine::with_rules(&format!("(defrule r (a{variables}) {tests} =>)")).unwrap();
        let checks = std::cell::Cell::new(0);
        let info = engine.rule_info.iter().flatten().next().unwrap();
        engine
            .rete
            .validate_snapshot_rules_checked(
                |_| {
                    Some(ferric_rules_core::RuleMetadata {
                        salience: info.salience,
                        complexity: info.complexity,
                        conditions: info.test_conditions.len(),
                    })
                },
                |_, conditions, variables| {
                    checks.set(checks.get() + 1);
                    assert_eq!(variables.len(), 300);
                    assert!(conditions.map_or(true, |it| it.len() == 300));
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(checks.get(), 2, "one for the actions and one for the tests");

        let result = alter_state(&engine, |state| {
            let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
            let join = nodes.iter_mut().find(|it| !it[1]["Join"].is_null());
            let owner = &mut join.unwrap()[1]["Join"]["host_tests"]["owners"][0];
            owner["conditions"] = serde_json::json!(vec![0; 1000]);
        });
        assert!(matches!(result, Err(SerializationError::InvalidState(_))));
    }

    /// Snapshots hold the tests of all nodes that rules can share as lists without names.
    #[test]
    fn every_part_of_a_test_is_read_back() {
        use ferric_rules_core::{
            AtomKey, ExpressionToken, FieldAccess, ModuleId, NodeId, Relation, StringEncoding,
            SymbolTable, TemplateId,
        };

        let mut symbols = SymbolTable::new();
        let name = symbols.intern_symbol("x", StringEncoding::Ascii).unwrap();
        let template = slotmap::SlotMap::<TemplateId, ()>::with_key().insert(());
        let fields = [
            FieldAccess::Slot(3),
            FieldAccess::Offset {
                slot: 1,
                begin: Some(2),
                end: None,
            },
            FieldAccess::Constraint { slot: 4, field: 5 },
        ];
        let mut tokens = vec![
            ExpressionToken::Constant(AtomKey::Integer(-7)),
            ExpressionToken::Constant(AtomKey::FloatBits(7)),
            ExpressionToken::Variable(name),
            ExpressionToken::Address,
            ExpressionToken::Global("M::g".to_owned()),
            ExpressionToken::Local(2),
            ExpressionToken::Call {
                function: "+".to_owned(),
                arguments: 3,
            },
            ExpressionToken::List(2),
            ExpressionToken::Template(template),
            ExpressionToken::Relation(Relation {
                name,
                module: ModuleId(3),
            }),
            ExpressionToken::SlotComparison {
                slot: 1,
                other: 2,
                negated: true,
            },
            ExpressionToken::FieldCount {
                slot: 1,
                minimum: 2,
                exact: false,
            },
            ExpressionToken::Bound {
                join: NodeId(100_001),
                field: None,
            },
        ];
        for field in fields {
            tokens.push(ExpressionToken::Field(field));
            tokens.push(ExpressionToken::Bound {
                join: NodeId(100_002),
                field: Some(field),
            });
            tokens.push(ExpressionToken::FieldConstant {
                field,
                constant: AtomKey::Integer(1),
                negated: false,
            });
        }
        for token in tokens {
            let text = serde_json::to_string(&token).unwrap();
            let read: ExpressionToken = serde_json::from_str(&text).unwrap();
            assert_eq!(read, token, "{text}");
        }
        for wrong in [
            "[]",
            "[13]",
            "[14,1]",
            "[15,1]",
            "[4,0]",
            "[7,\"+\"]",
            "[1,[3,0]]",
            "[1,[0]]",
            "{}",
        ] {
            serde_json::from_str::<ExpressionToken>(wrong).unwrap_err();
        }
    }

    /// The form in which rules compare their tests takes no more than two thirds of the
    /// room in a snapshot that the rules with the form that they evaluate take.
    #[test]
    fn the_tests_that_rules_compare_take_little_room() {
        let rules: Vec<_> = (0..50)
            .map(|it| {
                format!(
                    "(defrule r{it} (order ?id ?t&:(or (evenp (+ ?t {it})) (oddp (+ ?t 1))))
                       (test (and (> (+ ?t {it}) 100) (< (- ?t {it}) 900))) =>)"
                )
            })
            .collect();
        let engine = Engine::with_rules(&rules.concat()).unwrap();
        for &format in SerializationFormat::ALL {
            let compared = encode(&engine.compiler, format).unwrap().len();
            let evaluated = encode(&engine.rule_info, format).unwrap().len();
            assert!(
                3 * compared < 2 * evaluated,
                "{compared} and {evaluated} bytes"
            );
        }
    }

    /// The key of a node tells which rules can share it. A node that tests something else,
    /// or a key that depends on other rules, would show only when rules come or go.
    #[test]
    fn snapshots_reject_nodes_that_do_not_fit_their_keys() {
        type Change = fn(&mut serde_json::Value);

        /// The second join of the rule `r`, which compares its field with that of the
        /// first one.
        fn join(state: &mut serde_json::Value) -> &mut serde_json::Value {
            let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
            let compares = |it: &&mut serde_json::Value| {
                it[1]["Join"]["tests"]
                    .as_array()
                    .is_some_and(|it| !it.is_empty())
            };
            &mut nodes.iter_mut().find(compares).unwrap()[1]["Join"]
        }
        fn replace(
            value: &mut serde_json::Value,
            old: &serde_json::Value,
            new: &serde_json::Value,
        ) {
            if value == old {
                *value = new.clone();
                return;
            }
            if let Some(fields) = value.as_object_mut() {
                for field in fields.values_mut() {
                    replace(field, old, new);
                }
            }
            for item in value.as_array_mut().into_iter().flatten() {
                replace(item, old, new);
            }
        }

        let engine = Engine::with_rules(
            "(defglobal ?*on* = 1)
             (defrule other (z ?w) =>)
             (defrule r (p ?x ?z) (q ?y&:(> ?y ?x)) =>)
             (defrule own (not (and (test (> ?*on* 0)) (q ?))) =>)
             (deffacts d (p 5 0))",
        )
        .unwrap();
        assert!(alter_state(&engine, |_| ()).is_ok());
        let changes: &[(&str, Change)] = &[
            ("a join without its comparison", |state| {
                join(state)["tests"] = serde_json::json!([]);
            }),
            ("a join with another comparison", |state| {
                let test = &mut join(state)["tests"][0]["test_type"];
                assert_eq!(test["Compare"]["op"], "GreaterThan");
                test["Compare"]["op"] = serde_json::json!("LessThan");
            }),
            ("a join that compares another value", |state| {
                // The rule reads the second field of `p` nowhere, so let the join bind it.
                let parent = join(state)["parent"].clone();
                let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
                let first = nodes.iter_mut().find(|it| it[0] == parent).unwrap();
                let bindings = first[1]["Join"]["bindings"].as_array_mut().unwrap();
                assert_eq!(bindings.len(), 2);
                join(state)["tests"][0]["beta_var"][1] = serde_json::json!(1);
            }),
            ("a key that reads a join of another rule", |state| {
                let parent = join(state)["parent"].clone();
                let mut nodes = state["rete"]["beta"]["nodes"].as_array().unwrap().iter();
                let other = nodes.find(|it| !it[1]["Join"].is_null() && it[0] != parent);
                let other = other.unwrap()[0].clone();
                let nodes = state["compiler"]["shared_nodes"].as_array_mut().unwrap();
                let key = nodes.iter_mut().find(|it| it[0][0] == parent).unwrap();
                replace(&mut key[0][2][2], &parent, &other);
            }),
            ("a group that another rule does not share", |state| {
                let nodes = state["compiler"]["shared_nodes"].as_array_mut().unwrap();
                let own = |it: &&mut serde_json::Value| !it[0][2][2]["Own"].is_null();
                let key = nodes.iter_mut().find(own).unwrap();
                assert_eq!(key[0][2][2]["Own"], serde_json::json!([3, []]));
                key[0][2][2]["Own"][0] = serde_json::json!(2);
            }),
        ];
        for (change, alter) in changes {
            let result = alter_state(&engine, alter);
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{change}: {:?}",
                result.err()
            );
        }
    }

    /// Rules that differ only in a test CE have nodes of their own, but the checks of a
    /// snapshot compare matches and look at the values of groups once for all of them.
    /// Otherwise engines such as these exceed the limit on this work, when they are saved
    /// or, if the checks differ, only when they are read.
    #[test]
    fn engines_with_many_rules_that_differ_in_a_test_ce_can_be_saved() {
        fn numbered(range: std::ops::Range<usize>, text: impl Fn(usize) -> String) -> String {
            range.map(text).collect()
        }
        let wide = numbered(0..1000, |it| format!(" {it}"));
        let [slots, ones] = [
            numbered(0..200, |it| format!(" ?v{it}")),
            numbered(0..200, |_| " 1".to_owned()),
        ];
        let programs = [
            // Many matches to compare, of which there is none.
            (
                numbered(0..20, |rule| {
                    format!(
                        "(defrule j{rule} (a ?x) (b ?y&:(> ?y ?x)) (test (< (+ ?y {rule}) 0)) =>)
                         (defrule n{rule} (a ?x) (not (b ?y&:(> ?y ?x))) (test (< (+ ?x {rule}) 0)) =>)"
                    )
                }),
                numbered(0..500, |it| format!("(a {}) (b {it})", 1000 + it)),
            ),
            // Groups that read a long list from many matches of one fact.
            (
                numbered(0..100, |rule| {
                    format!(
                        "(defrule r{rule} (item ?i) (data 1 $?x) (not (and (bad) (worse 1 $?x)))
                           (test (<> ?i {rule})) =>)"
                    )
                }),
                numbered(0..100, |it| format!("(item {it})"))
                    + &format!("(data 1{wide}) (worse 1{wide}) (bad)"),
            ),
            // Groups that read many fields.
            (
                numbered(0..100, |rule| {
                    format!(
                        "(defrule r{rule} (a ?x{slots}) (not (and (b ?x{slots}) (c)))
                           (test (<> ?x {rule})) =>)"
                    )
                }),
                numbered(0..150, |it| format!("(a {it}{ones}) (b {it}{ones})")) + "(c)",
            ),
        ];
        for (rules, facts) in programs {
            let mut engine = Engine::with_rules(&rules).unwrap();
            engine.load_str(&format!("(assert {facts})")).unwrap();
            let format = SerializationFormat::Cbor;
            let saved = engine.serialize(format).unwrap();
            let restored = Engine::deserialize(&saved, format).unwrap();
            assert_eq!(restored.agenda_len(), engine.agenda_len());
            assert_eq!(restored.serialize(format).unwrap().len(), saved.len());
        }
    }

    /// What partial matches hold of their facts is not in a snapshot, so a small one could
    /// stand for any amount of it. Here each way to split a list has parts of its own.
    #[test]
    fn restored_partial_matches_hold_a_limited_amount() {
        for (fields, length, fits) in [
            // Short strings, which each part has once more.
            (600, 60, true),
            (1000, 60, false),
            // Long ones, whose parts take little work.
            (30, 50_000, true),
            (60, 50_000, false),
        ] {
            let mut engine = Engine::with_rules("(defrule r (l $?a ?x $?b) =>)").unwrap();
            let string = Value::String(engine.create_string(&"x".repeat(length)).unwrap());
            engine.assert_ordered("l", vec![string; fields]).unwrap();
            for &format in SerializationFormat::ALL {
                let saved = engine.serialize(format);
                if fits {
                    let restored = Engine::deserialize(&saved.unwrap(), format).unwrap();
                    assert_eq!(restored.agenda_len(), fields);
                } else {
                    assert!(
                        matches!(
                            saved,
                            Err(SerializationError::LimitExceeded(
                                "64 MiB partial match value"
                            ))
                        ),
                        "{fields} strings of {length}: {:?}",
                        saved.err()
                    );
                }
            }
        }
    }

    /// Each partial match has found its fact when that came, but a search from the oldest fact
    /// on takes half as many comparisons as there are pairs. To repeat all of them would
    /// exceed the allowance of the validation.
    #[test]
    fn saving_does_not_repeat_all_searches() {
        const COUNT: usize = 1_600;
        // Each comparison counts for all of its tests.
        let (fields, others) = ("?a ?b ?c ?d ?e ?f ?g", "~?a ~?b ~?c ~?d ~?e ~?f ~?g");
        for (condition, active, left) in [("not", 1, 1), ("exists", COUNT - 1, COUNT - 2)] {
            let condition = format!("({condition} (a ?y&:(> ?y ?x) {others}))");
            let rule = format!("(defrule r (a ?x {fields}) {condition} =>)");
            let mut engine = Engine::with_rules(&rule).unwrap();
            for number in 1..=COUNT {
                let number = ferric_rules_core::Value::from(i64::try_from(number).unwrap());
                engine.assert_ordered("a", vec![number; 8]).unwrap();
            }
            let format = SerializationFormat::Cbor;
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            for engine in [&mut engine, &mut restored] {
                assert_eq!(engine.agenda_len(), active);
                // The fact with the greatest number was the only one to decide by.
                engine.eval_str(&format!("(retract {COUNT})")).unwrap();
                assert_eq!(engine.agenda_len(), left);
            }
        }
    }

    /// A pattern with a comparison can keep thousands of ways to split a fact. The one that
    /// decided is mostly the first, and only those up to it count for the validation.
    #[test]
    fn saving_passes_over_no_splits_behind_the_decision() {
        const FIELDS: i64 = 100;
        const PARTIAL_MATCHES: i64 = 2_500;
        for (condition, active) in [("not", 0), ("exists", PARTIAL_MATCHES)] {
            let condition = format!("({condition} (l $? ?y&:(> ?y 0) $? ?z $?))");
            let rule = format!("(defrule r (a ?x) {condition} =>)");
            let mut engine = Engine::with_rules(&rule).unwrap();
            let fields = (1..=FIELDS).map(ferric_rules_core::Value::from);
            engine
                .assert_ordered("l", fields.collect::<Vec<_>>())
                .unwrap();
            for number in 0..PARTIAL_MATCHES {
                engine.assert_ordered("a", number).unwrap();
            }
            let format = SerializationFormat::Cbor;
            let bytes = engine.serialize(format).unwrap();
            let restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(i64::try_from(restored.agenda_len()), Ok(active));
        }
    }

    /// The indexes of facts are not in a snapshot either, and each condition can have one of
    /// its own for every field of a list.
    #[test]
    fn restored_indexes_hold_a_limited_amount() {
        const FIELDS: i64 = 50_000;
        // They count before a search has made them, but not if there are so few facts that
        // none would.
        for (rules, facts, fits) in [(8, 20, true), (32, 20, false), (32, 10, true)] {
            let rule = |number: usize| {
                let before = " ?".repeat(number);
                format!("(defrule r{number} (a ?x) (not (b{before} $? ?x $?)) =>)")
            };
            let mut engine = Engine::with_rules(&(0..rules).map(rule).collect::<String>()).unwrap();
            for fact in 0..facts {
                let fields = FIELDS / facts * fact..FIELDS / facts * (fact + 1);
                let fields: Vec<ferric_rules_core::Value> = fields.map(Into::into).collect();
                engine.assert_ordered("b", fields).unwrap();
            }
            let format = SerializationFormat::Cbor;
            let saved = engine.serialize(format);
            if fits {
                let mut restored = Engine::deserialize(&saved.unwrap(), format).unwrap();
                restored.assert_ordered("a", -1).unwrap();
                assert_eq!(restored.agenda_len(), rules);
            } else {
                assert!(
                    matches!(
                        saved,
                        Err(SerializationError::LimitExceeded("64 MiB fact index"))
                    ),
                    "{:?}",
                    saved.err()
                );
            }
        }
    }

    /// The results of a group that starts another group can have to agree on what only the
    /// rest of the outer one reads. A snapshot cannot claim that for anything else.
    #[test]
    fn a_group_that_starts_a_group_keeps_what_it_is_tied_to() {
        let mut engine = Engine::with_rules(
            "(defrule r (a ?x ?y) (exists (exists (t ?) (c ?y)) (b ?x)) =>)
             (deffacts seed (a 1 1) (a 2 1) (t 1) (c 1) (b 1))",
        )
        .unwrap();
        engine.reset().unwrap();
        // The outer group reads both fields itself, the inner one only the second.
        let alter = |change: &dyn Fn(&mut serde_json::Value)| {
            alter_state(&engine, |state| {
                let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
                let groups = nodes.iter_mut().filter_map(|node| {
                    let tied = node[1].get_mut("Ncc")?.get_mut("tied")?;
                    (*tied != serde_json::json!([])).then_some(tied)
                });
                groups.for_each(change);
            })
        };
        let tied = std::cell::RefCell::new(Vec::new());
        let same = alter(&|field| tied.borrow_mut().push(field.clone()));
        assert!(same.is_ok());
        let tied = tied.into_inner();
        assert!(!tied.is_empty() && tied.iter().all(|it| *it == tied[0]));
        let field = &tied[0][0];
        assert_eq!(tied[0], serde_json::json!([field]));
        let unbound = serde_json::json!([field[0], 2]);
        let result = alter(&|tied| *tied = serde_json::json!([field, unbound]));
        assert!(matches!(result, Err(SerializationError::InvalidState(_))));
    }

    /// A group that starts a rule with a test CE belongs to this rule alone, also if it is
    /// the first condition of other groups.
    #[test]
    fn groups_that_start_with_a_test_can_be_saved_within_others() {
        for conditions in [
            "(not (and (test (> ?*on* 0)) (a ?)))",
            "(not (and (not (and (test (> ?*on* 0)) (a ?))) (b ?)))",
            "(exists (and (not (and (exists (and (test (> ?*on* 0)) (a ?))) (b ?))) (c ?)))
             (not (and (test (> ?*on* 0)) (not (and (a ?) (test (> ?*on* 0)) (b ?)))))",
        ] {
            let mut engine = Engine::with_rules(&format!(
                "(defglobal ?*on* = 1) (deffacts seed (a 1) (b 1) (c 1))
                 (defrule one {conditions} =>) (defrule two {conditions} (c ?) =>)"
            ))
            .unwrap();
            for &format in SerializationFormat::ALL {
                engine.reset().unwrap();
                let saved = engine.serialize(format).unwrap();
                let agenda = engine.agenda_len();
                engine = Engine::deserialize(&saved, format).unwrap();
                engine.debug_assert_consistency();
                assert_eq!(engine.agenda_len(), agenda);
            }
        }
    }

    /// A rule that is added behind a shared join keeps the order in which it saw the
    /// matches there. That must not repeat what the rules before it keep.
    #[test]
    fn late_rules_take_space_in_proportion_to_their_number() {
        let size = |rules: usize| {
            let mut engine = Engine::with_rules("(defrule first (item ?x) (go) =>)").unwrap();
            for rule in 0..rules {
                let source = format!("(defrule late{rule} (item ?x) (k{rule} ?x) =>)");
                engine.load_str(&source).unwrap();
                engine.load_str(&format!("(assert (item {rule}))")).unwrap();
            }
            engine.serialize(SerializationFormat::Cbor).unwrap().len()
        };
        let [small, medium, large] = [50, 100, 200].map(size);
        assert!(
            large - medium <= (medium - small) * 5 / 2,
            "{small}, {medium}, {large} bytes"
        );
    }

    /// Rules that read different slots share the join of the template, and so do rules
    /// with one variable and with hundreds. What the join binds for one of them must not
    /// be repeated in the matches of the others.
    #[test]
    fn matches_take_no_space_for_what_other_rules_read() {
        let size = |source: &str, facts: &mut dyn Iterator<Item = String>| {
            let mut engine = Engine::with_rules(source).unwrap();
            for fact in facts {
                engine.load_str(&format!("(assert ({fact}))")).unwrap();
            }
            engine.debug_assert_consistency();
            engine.serialize(SerializationFormat::Cbor).unwrap().len()
        };

        let rules_and_slots = |count: usize| {
            let slots = (0..count).map(|slot| format!("(slot s{slot} (default {slot}))"));
            let rules = (0..count)
                .map(|it| format!("(defrule r{it} (item (s{it} ?x)) (limit {it} ?x) =>)"));
            let source = format!(
                "(deftemplate item (slot id) {}) {}",
                slots.collect::<String>(),
                rules.collect::<String>()
            );
            let limits = (0..count).map(|it| format!("limit {it} {it}"));
            let items = (0..10).map(|id| format!("item (id {id})"));
            size(&source, &mut limits.chain(items))
        };
        let [small, medium, large] = [30, 60, 120].map(rules_and_slots);
        assert!(
            large - medium <= (medium - small) * 5 / 2,
            "{small}, {medium}, {large} bytes"
        );

        let facts = |facts: usize, variables: usize| {
            let names = (0..variables).map(|name| format!(" ?c{name}"));
            let source = format!(
                "(defrule wide (item ?id ?) (config{}) =>)
                 (defrule narrow (item ? ?v) (key ?v) =>)",
                names.collect::<String>()
            );
            size(&source, &mut (0..facts).map(|it| format!("item {it} {it}")))
        };
        let [narrow, wide] = [1, 500].map(|names| facts(120, names) - facts(20, names));
        assert_eq!(narrow, wide);
    }

    #[test]
    fn snapshots_reject_matches_that_the_pattern_network_cannot_have_found() {
        type Change = fn(&mut serde_json::Value);

        fn walk(state: &mut serde_json::Value) -> &mut serde_json::Value {
            let memories = state["rete"]["alpha"]["memories"].as_array_mut().unwrap();
            let walked = memories.iter_mut().find(|it| !it["walk"].is_null());
            &mut walked.unwrap()["walk"]
        }
        fn node<'a>(state: &'a mut serde_json::Value, kind: &str) -> &'a mut serde_json::Value {
            let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
            let found = nodes.iter_mut().find(|it| !it[1][kind].is_null());
            &mut found.unwrap()[1][kind]
        }
        let source = "
            (deffunction positive (?x) (> ?x 0))
            (defrule split (key) (item $? ?x&~2&:(positive ?x) $?) =>)
            (defrule none (bound ?y) (not (limited ?x&:(> ?x ?y))) =>)
            (defrule some (bound ?y) (exists (limited ?x) (test (positive (- ?x ?y)))) =>)";
        let mut engine = Engine::with_rules(source).unwrap();
        for fact in [
            "item 1 2 3",
            "bound 4",
            "limited 3",
            "limited 5",
            "limited 6",
        ] {
            engine.load_str(&format!("(assert ({fact}))")).unwrap();
        }
        engine.debug_assert_consistency();
        assert!(alter_state(&engine, |_| ()).is_ok());

        let changes: &[(&str, Change)] = &[
            ("a split that a constant test rejects", |state| {
                walk(state)["splits"][0][1][1] = serde_json::json!([1, 1]);
            }),
            ("a split of another fact", |state| {
                walk(state)["splits"][0][1][1] = serde_json::json!([0, 3]);
            }),
            ("splits in another order", |state| {
                walk(state)["splits"][0][1]
                    .as_array_mut()
                    .unwrap()
                    .reverse();
            }),
            ("a match without its splits", |state| {
                walk(state)["splits"] = serde_json::json!([]);
            }),
            ("a missing owner", |state| {
                walk(state)["owners"] = serde_json::json!([]);
            }),
            ("a foreign owner", |state| {
                walk(state)["owners"][0]["rule"] = serde_json::json!(2);
            }),
            ("a foreign condition", |state| {
                walk(state)["owners"][0]["expressions"][0]["condition_index"] =
                    serde_json::json!(7);
            }),
            ("a missing expression", |state| {
                walk(state)["owners"][0]["expressions"] = serde_json::json!([]);
            }),
            ("a test that moved to another node", |state| {
                let steps = &mut walk(state)["plan"]["steps"];
                steps[0]["shape"]["field"] = serde_json::json!(2);
            }),
            ("a node without its tests", |state| {
                node(state, "Exists")["match_tests"] = serde_json::Value::Null;
            }),
            ("a node prepared for tests that it does not have", |state| {
                let tests = node(state, "Exists")["match_tests"].clone();
                node(state, "Negative")["match_tests"] = tests;
                node(state, "Negative")["match_tests"]["matching"] = serde_json::Value::Null;
            }),
            ("a foreign condition of a node", |state| {
                let owner = &mut node(state, "Exists")["match_tests"]["matching"]["owners"][0];
                owner["conditions"][0] = serde_json::json!(9);
            }),
            ("a repeated chronology", |state| {
                let memories = &mut state["rete"]["beta"]["match_memories"];
                let order = memories[0]["decided"][0][1]["order"].clone();
                memories[1]["decided"][0][1]["order"] = order;
            }),
            ("a decision by a fact that does not match", |state| {
                let limited = state["rete"]["alpha"]["memories"]
                    .as_array()
                    .unwrap()
                    .last();
                let first = limited.unwrap()["facts"][0].clone();
                state["rete"]["beta"]["match_memories"][0]["decided"][0][1]["fact"] = first;
            }),
        ];
        for (change, alter) in changes {
            let result = alter_state(&engine, alter);
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{change}: {:?}",
                result.err()
            );
        }
    }

    #[test]
    fn snapshots_reject_inconsistent_and_out_of_range_rule_complexity() {
        let engine = Engine::with_rules(
            "(deffacts seed (item 7))
             (defrule choose (or (item ?) (item ?x&:(> ?x 0))) =>)",
        )
        .unwrap();
        for complexity in [0, 2_048, u16::MAX] {
            let result = alter_state(&engine, |state| {
                let info = state["rule_info"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|info| info.is_object())
                    .unwrap();
                info["complexity"] = serde_json::json!(complexity);
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(message))
                    if message.contains("complexity")),
                "accepted invalid complexity {complexity}"
            );
        }
    }

    #[test]
    fn committed_snapshot_resumes_dynamic_queries_and_typed_lhs_without_evaluation_on_restore() {
        let bytes = include_bytes!("../tests/fixtures/snapshots/schema-26.cbor");
        for &format in SerializationFormat::ALL {
            let mut engine = Engine::deserialize(bytes, SerializationFormat::Cbor).unwrap();
            assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 8);
            engine.assert_ordered("fixture-query-trigger", ()).unwrap();
            let pending = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&pending, format).unwrap();
            assert!(restored.active_query_targets.is_empty());
            assert!(matches!(
                restored.get_global("fixture-query-calls"),
                Some(Value::Integer(0))
            ));
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            assert_eq!(restored.get_output("t"), Some("query 3\n"));
            assert!(matches!(
                restored.get_global("fixture-query-calls"),
                Some(Value::Integer(1))
            ));
            assert!(restored.active_query_targets.is_empty());
            restored
                .load_str(
                    "(deffunction fixture-query-targets ()
                       (create$ fixture-query-row fixture-query-row fixture-query-record))",
                )
                .unwrap();
            let trigger = restored.find_facts("fixture-query-trigger").unwrap()[0].0;
            restored.retract(trigger).unwrap();
            restored
                .assert_ordered("fixture-query-trigger", ())
                .unwrap();
            let pending = restored.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&pending, format).unwrap();
            restored.clear_output_channel("t");
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            assert_eq!(restored.get_output("t"), Some("query 5\n"));
            assert!(restored.action_diagnostics().is_empty());
            assert!(restored.active_query_targets.is_empty());
        }
    }

    #[test]
    fn snapshots_validate_query_member_shape_restrictions_and_static_targets() {
        fn query(value: &mut serde_json::Value) -> Option<&mut serde_json::Value> {
            match value {
                serde_json::Value::Object(entries) => {
                    if entries.contains_key("QueryAction") {
                        entries.get_mut("QueryAction")
                    } else {
                        entries.values_mut().find_map(query)
                    }
                }
                serde_json::Value::Array(entries) => entries.iter_mut().find_map(query),
                _ => None,
            }
        }

        let engine = Engine::with_rules(
            "(deftemplate p (slot x))
             (defrule check (go) (test (any-factp ((?f p) (?g p)) TRUE)) =>)",
        )
        .unwrap();
        for corruption in 0..7 {
            let result = alter_state(&engine, |state| {
                let rule = state["rule_info"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|rule| rule.is_object())
                    .unwrap();
                let query = query(&mut rule["test_conditions"]).unwrap();
                match corruption {
                    0 => query["name"] = serde_json::json!("unknown-query"),
                    1 => query["bindings"] = serde_json::json!([]),
                    2 => query["bindings"][0]["variable"] = serde_json::json!(""),
                    3 => {
                        query["bindings"][1]["variable"] = query["bindings"][0]["variable"].clone();
                    }
                    4 => query["bindings"][0]["restrictions"] = serde_json::json!([]),
                    // TRUE is a live symbol, but has no template declaration.
                    5 => query["bindings"][0]["restrictions"][0] = query["query"].clone(),
                    _ => {
                        let mut expression = query["bindings"][0]["restrictions"][0].clone();
                        // Conditions can have more levels than other expressions.
                        for _ in 0..16 + Engine::MAX_CONSTRAINT_CALLS {
                            expression = serde_json::json!({"Call": {
                                "name": "create$", "args": [expression], "span": null
                            }});
                        }
                        query["bindings"][0]["restrictions"][0] = expression;
                    }
                }
            });
            let expected_error = if corruption == 6 {
                matches!(
                    result,
                    Err(SerializationError::LimitExceeded(
                        "16-level expression-depth"
                    ))
                )
            } else {
                matches!(result, Err(SerializationError::InvalidState(_)))
            };
            assert!(
                expected_error,
                "wrong error for query corruption {corruption}: {:?}",
                result.err()
            );
        }
    }

    #[test]
    fn snapshots_preserve_query_restriction_type_errors_for_runtime() {
        let engine =
            Engine::with_rules("(defrule check (go) (test (any-factp ((?f 7)) TRUE)) =>)").unwrap();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            restored.assert_ordered("go", ()).unwrap();
            assert_eq!(restored.agenda_len(), 0);
            assert!(!restored.action_diagnostics().is_empty());
            assert!(restored.active_query_targets.is_empty());
        }
    }

    #[test]
    #[ignore = "regenerates the committed schema-26 fixtures; run explicitly after a schema change"]
    fn regenerate_schema_twenty_six_fixtures() {
        let directory =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/snapshots");
        for (name, engine) in [
            ("schema-26.cbor", split_fixture_engine()),
            ("schema-26-ascii.cbor", ascii_fixture_engine()),
        ] {
            let bytes = engine.serialize(SerializationFormat::Cbor).unwrap();
            std::fs::write(directory.join(name), bytes).unwrap();
        }
    }

    #[test]
    fn refused_clear_preserves_zero_based_fact_indices_and_refraction_after_restore() {
        let mut engine = Engine::with_rules(
            r#"
          (defglobal ?*address* = FALSE)
          (defrule clear-once =>
            (clear)
            (bind ?*address* (assert (retained 42)))
            (printout t (fact-index ?*address*) crlf))
          (defrule later (continue) =>
            (printout t (fact-index ?*address*) "|"
              (fact-index (assert (next 43))) crlf))
        "#,
        )
        .unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("0\n"));
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
            restored.load_str("(assert (continue))").unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            assert_eq!(restored.get_output("t"), Some("0\n0|2\n"));
            assert!(restored.action_diagnostics().is_empty());
        }
        let invalid = alter_state(&engine, |state| {
            state["fact_index_starts_at_zero"] = serde_json::json!(false);
        });
        assert!(matches!(invalid, Err(SerializationError::InvalidState(_))));
    }

    #[test]
    fn snapshot_rejects_unknown_raw_effect_calls() {
        let engine = Engine::with_rules(
            "(deffacts seed (value (if FALSE then (assert (nested 1)) else 0)))",
        )
        .unwrap();
        let invalid = alter_state(&engine, |state| {
            fn corrupt(value: &mut serde_json::Value) -> usize {
                match value {
                    serde_json::Value::Object(fields) => {
                        let mut count = 0;
                        if let Some(effect) = fields.get_mut("EffectCall") {
                            effect["call"]["name"] = serde_json::json!("printout");
                            count += 1;
                        }
                        count + fields.values_mut().map(corrupt).sum::<usize>()
                    }
                    serde_json::Value::Array(values) => values.iter_mut().map(corrupt).sum(),
                    _ => 0,
                }
            }
            assert!(corrupt(state) > 0);
        });
        assert!(matches!(invalid, Err(SerializationError::InvalidState(_))));
    }

    #[test]
    fn fact_addresses_preserve_live_stale_and_dummy_identity_across_snapshots_and_reset() {
        let mut engine = Engine::with_rules(
            "(deftemplate item (slot n))
             (deftemplate holder (slot address (type FACT-ADDRESS)))
             (deffacts seed (item (n 1)) (item (n 2)))
             (defrule hold (declare (salience 1)) => (assert (holder)))",
        )
        .unwrap();
        engine
            .load_str(
                "(defglobal ?*live* = FALSE ?*stale* = FALSE)
          (defrule capture =>
            (bind ?*live* (nth$ 1 (find-all-facts ((?f item)) (= ?f:n 1))))
            (bind ?*stale* (nth$ 1 (find-all-facts ((?f item)) (= ?f:n 2))))
            (retract ?*stale*))",
            )
            .unwrap();
        engine.run(RunLimit::Unlimited).unwrap();
        // The second initializers keep what the globals hold when a reset
        // evaluates them.
        engine
            .load_str(
                "(defglobal ?*saved-live* = ?*live* ?*saved-stale* = ?*stale*)
                 (defglobal ?*saved-live* = ?*saved-live* ?*saved-stale* = ?*saved-stale*)",
            )
            .unwrap();
        engine
            .load_str(
                r#"(defrule inspect =>
           (printout t ?*saved-live* " " (fact-index ?*saved-live*) " " ?*saved-stale* " " (fact-index ?*saved-stale*) crlf)
           (do-for-fact ((?h holder)) TRUE (printout t ?h:address crlf)))"#,
            )
            .unwrap();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            restored.run(RunLimit::Unlimited).unwrap();
            assert_eq!(
                restored.get_output("t"),
                Some("<Fact-1> 1 <Fact-2> -1\n<Dummy Fact>\n")
            );
            restored.reset().unwrap();
            restored.run(RunLimit::Unlimited).unwrap();
            // Addresses that survive the reset retain their old identities even
            // though the new fact base reuses keys, timestamps, and indices.
            assert_eq!(
                restored.get_output("t"),
                Some("<Fact-1> -1 <Fact-2> -1\n<Dummy Fact>\n")
            );
            assert!(restored.action_diagnostics().is_empty());
            let again = restored.serialize(format).unwrap();
            let mut again = Engine::deserialize(&again, format).unwrap();
            again.load_str("(defrule compare => (printout t (eq ?*saved-live* (nth$ 1 (find-all-facts ((?f item)) (= ?f:n 1)))) crlf))").unwrap();
            again.run(RunLimit::Unlimited).unwrap();
            assert!(again.get_output("t").unwrap().ends_with("FALSE\n"));
        }
    }

    #[test]
    fn forged_fact_address_metadata_is_rejected() {
        let mut engine = Engine::with_rules(
            "(deftemplate item (slot n))
          (deffacts seed (item (n 1)))
          (defglobal ?*address* = FALSE)
          (defrule capture ?f <- (item) => (bind ?*address* ?f))",
        )
        .unwrap();
        engine.run(RunLimit::Unlimited).unwrap();
        for (field, value) in [
            ("epoch", serde_json::json!(engine.fact_epoch + 1)),
            ("timestamp", serde_json::json!(99)),
            ("public_index", serde_json::json!(99)),
            (
                "fact_id",
                serde_json::to_value(<ferric_rules_core::FactId as slotmap::Key>::null()).unwrap(),
            ),
        ] {
            let result = alter_state(&engine, |state| {
                fn replace(
                    value: &mut serde_json::Value,
                    field: &str,
                    replacement: &serde_json::Value,
                ) -> usize {
                    match value {
                        serde_json::Value::Object(fields) => {
                            let mut count = 0;
                            if let Some(serde_json::Value::Object(address)) =
                                fields.get_mut("FactAddress")
                            {
                                address.insert(field.to_owned(), replacement.clone());
                                count += 1;
                            }
                            count
                                + fields
                                    .values_mut()
                                    .map(|value| replace(value, field, replacement))
                                    .sum::<usize>()
                        }
                        serde_json::Value::Array(values) => values
                            .iter_mut()
                            .map(|value| replace(value, field, replacement))
                            .sum(),
                        _ => 0,
                    }
                }
                assert!(replace(state, field, &value) > 0);
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{field}"
            );
        }
    }

    #[test]
    fn exhausted_fact_epochs_remain_readable_and_clearable() {
        let engine = Engine::with_rules("(deffacts seed (item 1))").unwrap();
        let mut restored = alter_state(&engine, |state| {
            state["fact_epoch"] = serde_json::json!(u64::MAX);
        })
        .unwrap();
        let before = restored.fact_count();
        assert!(matches!(
            restored.reset(),
            Err(crate::EngineError::FactEpochExhausted)
        ));
        assert_eq!(restored.fact_count(), before);
        for &format in SerializationFormat::ALL {
            let bytes = restored.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            restored.clear();
            restored.load_str("(deffacts seed (fresh 2))").unwrap();
            restored.reset().unwrap();
            assert_eq!(restored.find_facts("fresh").unwrap().len(), 1);
        }
    }

    #[test]
    fn wide_sequence_joins_restore_within_the_validation_budget() {
        // Split enumeration for every key x list pair would exceed the work
        // budget; recorded splits are validated per token instead. Checking
        // the existential support tries splits without copying captures.
        let values: Vec<String> = (0..300).map(|value| value.to_string()).collect();
        let keys: Vec<String> = values.iter().map(|key| format!("(key {key})")).collect();
        let mut engine = Engine::with_rules(&format!(
            "(deffacts seed {} (lst {}))
             (defrule member (key ?k) (lst $? ?k $?) =>)
             (defrule present (key ?k) (exists (lst $? ?k $?)) =>)",
            keys.join(" "),
            values.join(" ")
        ))
        .unwrap();
        assert_eq!(engine.agenda_len(), 600);
        let bytes = engine.serialize(SerializationFormat::Cbor).unwrap();
        let mut restored = Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
        assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 600);
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 600);
    }

    #[test]
    fn bound_join_fields_prune_negated_split_validation() {
        // Each program has more splits per parent token than the budget allows
        // without pruning on the bound fields.
        let numbers = |range: std::ops::Range<i32>| {
            range
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let wide = numbers(0..2000);
        // Of these nine pairs, only 500 before 1500 is in the list.
        let pairs = "(key 500) (key 1500) (key 9999)";
        // The bound capture is compared with every same-length slice.
        let list = numbers(0..300);
        for (program, fired) in [
            (
                format!(
                    "(deffacts seed {pairs} (lst {wide}))
                     (defrule absent (key ?a) (key ?b) (not (lst $? ?a $? ?b $?))
                        => (printout t ?a \" \" ?b crlf))"
                ),
                8,
            ),
            (
                format!(
                    "(deffacts seed {pairs} (lst {wide}))
                     (defrule present (key ?a) (key ?b) (exists (lst $? ?a $? ?b $?))
                        => (printout t ?a \" \" ?b crlf))"
                ),
                1,
            ),
            (
                format!(
                    "(deffacts seed (seq 7 9) (seq 298 299) (seq) (lst {list}))
                     (defrule absent (seq $?p) (not (lst $? ?first $?p $?))
                        => (printout t $?p crlf))"
                ),
                1,
            ),
        ] {
            let mut engine = Engine::with_rules(&program).unwrap();
            assert_eq!(engine.agenda_len(), fired, "{program:.200}");
            let mut restored: Vec<_> = [SerializationFormat::Cbor, SerializationFormat::Json]
                .into_iter()
                .map(|format| {
                    let bytes = engine.serialize(format).unwrap();
                    Engine::deserialize(&bytes, format).unwrap()
                })
                .collect();
            assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, fired);
            for restored in &mut restored {
                assert_eq!(restored.agenda_len(), fired);
                assert_eq!(
                    restored.run(RunLimit::Unlimited).unwrap().rules_fired,
                    fired
                );
                assert_eq!(restored.get_output("t"), engine.get_output("t"));
            }
        }
    }

    #[test]
    fn bound_capture_comparisons_stay_within_the_validation_budget() {
        // `$?p` is as long as 26 slices of the list, and the constant after it
        // rejects them all. Charging every byte of these slices would exceed
        // the budget: matching stops at the first difference, whether that is
        // in the first of 25 long strings or in the last.
        let line = |number: usize| format!("\"{number:0>2000}\"");
        let different: Vec<_> = (0..50).map(line).collect();
        let same = vec![line(0); 50];
        for (list, difference) in [(different, 0), (same, 24)] {
            let seqs = (100..108).map(|token| {
                let mut seq = list[..25].to_vec();
                seq[difference] = line(token);
                format!("(seq {})", seq.join(" "))
            });
            let (seqs, list) = (seqs.collect::<Vec<_>>().join(" "), list.join(" "));
            let engine = Engine::with_rules(&format!(
                "(deffacts seed {seqs} (lst END {list}))
                 (defrule absent (seq $?p) (not (lst $? $?p $? END $?)) =>)"
            ))
            .unwrap();
            assert_eq!(engine.agenda_len(), 8);
            for format in [SerializationFormat::Cbor, SerializationFormat::Json] {
                let bytes = engine.serialize(format).unwrap();
                let mut restored = Engine::deserialize(&bytes, format).unwrap();
                assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 8);
            }
        }
    }

    #[test]
    fn malformed_sequence_match_metadata_is_rejected() {
        let engine = split_fixture_engine();
        for corruption in 0..3 {
            let result = alter_state(&engine, |state| {
                let slots = state["rete"]["token_store"]["sequence_matches"]
                    .as_array_mut()
                    .unwrap();
                let occupied: Vec<_> = slots
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| slot["value"].is_array())
                    .map(|(index, _)| index)
                    .collect();
                assert_eq!(occupied.len(), 9);
                match corruption {
                    0 => slots[occupied[0]]["value"] = serde_json::json!([usize::MAX, 0]),
                    1 => slots[occupied[1]]["value"] = slots[occupied[0]]["value"].clone(),
                    _ => {
                        slots[occupied[0]]["value"] = serde_json::Value::Null;
                        slots[occupied[0]]["version"] = serde_json::json!(0);
                    }
                }
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "capture metadata corruption {corruption} was accepted"
            );
        }
    }

    /// A snapshot leaves out what tokens hold of their facts. A restored engine finds the
    /// fields, the splits of multifields and the addresses again, and shares one copy of a
    /// large value among all tokens like the engine that was saved.
    #[test]
    fn restored_matches_hold_the_values_of_their_facts() {
        use ferric_rules_core::binding::ValueRef;

        fn values(engine: &Engine) -> Vec<ValueRef> {
            let rete = engine.rete();
            let memories = rete.beta.memory_ids();
            let memories = memories.filter_map(|id| rete.beta.get_memory(id));
            let tokens = memories.flat_map(ferric_rules_core::BetaMemory::iter);
            let tokens = tokens.filter_map(|id| rete.token_store.get(id));
            tokens
                .flat_map(|token| token.values.iter().flatten().cloned())
                .collect()
        }
        fn copies(values: &[ValueRef]) -> usize {
            let shared = values.iter().filter_map(|value| match value {
                ValueRef::Shared(shared) => Some(Arc::as_ptr(shared)),
                ValueRef::Inline(_) => None,
            });
            shared.collect::<std::collections::HashSet<_>>().len()
        }

        let wide = " 7".repeat(100);
        let mut engine = Engine::with_rules(
            "(deftemplate t (slot a) (multislot b))
             (defrule one ?f <- (item ?x $?y) (test (<> ?x 1)) (t (a ?x) (b $? ?z $?w)) =>
               (printout t ?f ?y ?z ?w))
             (defrule two ?f <- (item ?x $?y) (test (<> ?x 2)) (holder ?f) =>
               (printout t ?y))",
        )
        .unwrap();
        engine
            .load_str(&format!(
                "(assert (item 3{wide}) (item 4 a b) (t (a 3) (b 7{wide})))"
            ))
            .unwrap();
        let expected = values(&engine);
        assert!(expected.len() > 200);
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            if format == SerializationFormat::Json {
                let state: serde_json::Value =
                    serde_json::from_slice(&bytes[HEADER_LEN..]).unwrap();
                let tokens = state["rete"]["token_store"]["tokens"].as_array().unwrap();
                assert!(tokens.iter().all(|it| it["value"]["values"].is_null()));
            }
            let restored = values(&Engine::deserialize(&bytes, format).unwrap());
            assert_eq!(restored.len(), expected.len());
            let mut pairs = restored.iter().zip(&expected);
            assert!(pairs.all(|(a, b)| a.structural_eq(b)));
            assert_eq!(copies(&restored), copies(&expected));
        }
    }

    #[test]
    fn sequence_metadata_cannot_be_attached_to_a_root_token() {
        let engine = split_fixture_engine();
        let result = alter_state(&engine, |state| {
            let root_slot = state["rete"]["token_store"]["tokens"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .find(|(_, slot)| slot["value"].is_object() && slot["value"]["parent"].is_null())
                .map(|(index, slot)| (index, slot["version"].clone()))
                .unwrap();
            state["rete"]["token_store"]["sequence_matches"][root_slot.0] =
                serde_json::json!({"value": [], "version": root_slot.1});
        });
        assert!(
            matches!(result, Err(SerializationError::InvalidState(message))
            if message.contains("sequence match metadata") || message.contains("nonsequence token"))
        );
    }

    #[test]
    fn sequence_conditionals_preserve_fact_support_through_restore() {
        let mut engine = Engine::with_rules(r"
            (deffacts rows (row a b) (enabled))
            (defrule absent (not (row $?left mark $?right)) => (printout t absent crlf))
            (defrule present (exists (row $?left mark $?right)) => (printout t present crlf))
            (defrule clear (not (and (row $?left mark $?right) (enabled))) => (printout t clear crlf))
        ").unwrap();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
            restored
                .load_str("(assert (row mark mark) (row mark x mark))")
                .unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            let bytes = restored.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            let rows: Vec<_> = restored
                .find_facts("row")
                .unwrap()
                .into_iter()
                .filter_map(|(id, fact)| match fact {
                    Fact::Ordered(fact)
                        if matches!(fact.fields.first(), Some(Value::Symbol(symbol))
                        if restored.symbol_table.resolve_symbol_str(*symbol) == Some("mark")) =>
                    {
                        Some(id)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(rows.len(), 2);
            // The original row never supports the condition. Each marked row
            // has two cuts, but is still one independently retractable support.
            restored.retract(rows[0]).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
            restored.retract(rows[1]).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
            assert!(restored.action_diagnostics().is_empty());
        }
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
    }

    #[test]
    fn sequence_plan_and_compilation_cache_are_validated_after_restore() {
        let engine = Engine::with_rules(
            "(defrule capture (row $?left pivot $?right) =>) (assert (row pivot))",
        )
        .unwrap();
        let invalid_selector = alter_state(&engine, |state| {
            let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
            let join = nodes
                .iter_mut()
                .find_map(|entry| entry[1].get_mut("Join"))
                .unwrap();
            join["sequence"]["tests"][0]["slot"]["Ordered"] = serde_json::json!(999);
        });
        assert!(
            matches!(invalid_selector, Err(SerializationError::InvalidState(message))
            if message.contains("invalid logical field"))
        );
        let invalid_cache = alter_state(&engine, |state| {
            state["compiler"]["shared_nodes"][0][0][1]["Join"][1] = serde_json::json!(99);
        });
        assert!(
            matches!(invalid_cache, Err(SerializationError::InvalidState(message))
            if message.contains("cached beta node mismatch"))
        );
    }

    #[test]
    fn template_multislot_conditional_support_survives_restore() {
        let engine = Engine::with_rules(
            r"
            (deftemplate bag (multislot left) (multislot right))
            (deffacts rows (bag (left skip) (right anchor)) (enabled))
            (defrule absent
              (not (bag (left $?a mark $?b) (right $?c anchor $?d)))
              => (printout t absent crlf))
            (defrule present
              (exists (bag (left $?a mark $?b) (right $?c anchor $?d)))
              => (printout t present crlf))
            (defrule clear
              (not (and (bag (left $?a mark $?b) (right $?c anchor $?d)) (enabled)))
              => (printout t clear crlf))
        ",
        )
        .unwrap();
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
            restored.load_str("(assert (bag (left mark mark) (right anchor anchor)) (bag (left mark x mark) (right anchor z anchor)))").unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
            let bytes = restored.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            let support: Vec<_> = restored
                .facts()
                .unwrap()
                .filter_map(|(id, fact)| {
                    let Fact::Template(fact) = fact else {
                        return None;
                    };
                    let Value::Multifield(left) = &fact.slots[0] else {
                        return None;
                    };
                    matches!(left.first(), Some(Value::Symbol(symbol))
                    if restored.symbol_table.resolve_symbol_str(*symbol) == Some("mark"))
                    .then_some(id)
                })
                .collect();
            assert_eq!(support.len(), 2);
            // Each fact contributes four independent segment-cut combinations,
            // but negative/exists support remains fact based after restoration.
            restored.retract(support[0]).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 0);
            restored.retract(support[1]).unwrap();
            assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
            assert!(restored.action_diagnostics().is_empty());
        }
    }

    #[test]
    fn template_sequence_sources_are_checked_against_slot_definitions() {
        let engine = Engine::with_rules(
            "(deftemplate bag (slot tag) (multislot items)) (defrule observe (bag (items ?first $?rest)) =>)"
        ).unwrap();
        for (source, expected_error) in [
            (999, "invalid physical template slot"),
            (0, "does not match its slot kind"),
        ] {
            let result = alter_state(&engine, |state| {
                let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
                let join = nodes
                    .iter_mut()
                    .find_map(|entry| entry[1].get_mut("Join"))
                    .unwrap();
                join["sequence"]["segments"][0]["source"]["TemplateSlot"] =
                    serde_json::json!(source);
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(message))
                if message.contains(expected_error)),
                "{expected_error}"
            );
        }
    }

    #[test]
    fn capture_lengths_cannot_cross_template_slot_boundaries() {
        let engine = split_fixture_engine();
        let result = alter_state(&engine, |state| {
            let slots = state["rete"]["token_store"]["sequence_matches"]
                .as_array_mut()
                .unwrap();
            let slot = slots
                .iter_mut()
                .find(|slot| {
                    slot["value"]
                        .as_array()
                        .is_some_and(|value| value.len() == 4)
                })
                .unwrap();
            // Preserve the total captured width while moving one field from
            // the two-field left slot into the one-field right slot.
            slot["value"] = serde_json::json!([0, 1, 0, 2]);
        });
        assert!(matches!(result, Err(SerializationError::InvalidState(_))));
    }

    #[test]
    fn restored_named_seeds_require_valid_unique_module_identities() {
        let engine = schema_one_fixture_engine();
        for (pointer, value) in [
            ("/registered_deffacts/0/module", serde_json::json!(99)),
            ("/registered_deffacts/0/name", serde_json::json!("")),
        ] {
            let result = alter_state(&engine, |state| {
                *state.pointer_mut(pointer).unwrap() = value;
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{pointer}"
            );
        }
        let result = alter_state(&engine, |state| {
            let seeds = state["registered_deffacts"].as_array_mut().unwrap();
            seeds.push(seeds[0].clone());
        });
        assert!(
            matches!(result, Err(SerializationError::InvalidState(message)) if message.contains("duplicate named deffacts"))
        );
    }

    #[test]
    fn restored_fact_initializers_validate_template_identity_slots_and_cardinality() {
        let engine = Engine::with_rules(
            "(deftemplate item (slot n (type INTEGER) (default ?NONE)) (multislot tags))
             (deffacts seed (item (n (+ 1 2)) (tags a)))",
        )
        .unwrap();
        for (pointer, value, expected) in [
            (
                "/registered_deffacts/0/facts/0/Template/template_id",
                serde_json::to_value(<ferric_rules_core::TemplateId as slotmap::Key>::null())
                    .unwrap(),
                "dangling template",
            ),
            (
                "/registered_deffacts/0/facts/0/Template/slots/0/0",
                serde_json::json!(99),
                "invalid slot index",
            ),
            (
                "/registered_deffacts/0/facts/0/Template/slots/0/1",
                serde_json::json!([]),
                "exactly one expression",
            ),
            (
                "/registered_deffacts/0/facts/0/Template/slots/0/1",
                serde_json::json!([{ "Literal": { "Integer": 1 } }, { "Literal": { "Integer": 2 } }]),
                "exactly one expression",
            ),
            (
                "/registered_deffacts/0/facts/0/Template/slots/0/1",
                serde_json::to_value(vec![crate::evaluator::RuntimeExpr::Literal(
                    Value::Multifield(Box::new(std::iter::once(Value::Integer(1)).collect())),
                )])
                .unwrap(),
                "one scalar value",
            ),
            (
                "/registered_deffacts/0/facts/0/Template/slots/0/1",
                serde_json::to_value(vec![crate::evaluator::RuntimeExpr::Literal(Value::Float(
                    1.5,
                ))])
                .unwrap(),
                "allowed types",
            ),
            (
                "/registered_deffacts/0/facts/0/Template/slots",
                serde_json::json!([]),
                "requires a value",
            ),
        ] {
            let result = alter_state(&engine, |state| {
                *state.pointer_mut(pointer).unwrap() = value;
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(message)) if message.contains(expected)),
                "{pointer}: {expected}"
            );
        }
        let duplicate = alter_state(&engine, |state| {
            let slots = state
                .pointer_mut("/registered_deffacts/0/facts/0/Template/slots")
                .unwrap()
                .as_array_mut()
                .unwrap();
            slots.push(slots[0].clone());
        });
        assert!(
            matches!(duplicate, Err(SerializationError::InvalidState(message)) if message.contains("duplicate slot"))
        );
    }

    #[test]
    fn restored_fact_initializers_validate_expression_depth_without_evaluation() {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str("(deffacts seed (pending ?*later*))")
            .unwrap();
        for format in [SerializationFormat::Json, SerializationFormat::Cbor] {
            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert!(
                restored.reset().is_err(),
                "undefined globals fail when evaluated"
            );
            assert!(restored.find_facts("pending").unwrap().is_empty());
            restored.load_str("(defglobal ?*later* = 7)").unwrap();
            restored.reset().unwrap();
            assert_eq!(restored.find_facts("pending").unwrap().len(), 1);
        }
        let too_deep = alter_state(&engine, |state| {
            let field = state
                .pointer_mut("/registered_deffacts/0/facts/0/Ordered/fields/0")
                .unwrap();
            let mut expression = field.clone();
            for _ in 0..16 {
                expression = serde_json::json!({ "Call": { "name": "+", "args": [expression], "span": null } });
            }
            *field = expression;
        });
        assert!(matches!(
            too_deep,
            Err(SerializationError::LimitExceeded(
                "16-level expression-depth"
            ))
        ));
    }

    #[test]
    fn serialization_rejects_external_identities_in_dormant_initializer_branches() {
        use crate::evaluator::RuntimeExpr;
        use crate::fact_initializer::PreparedFact;
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str("(deffacts seed (pending (if FALSE then 1 else 2)))")
            .unwrap();
        let PreparedFact::Ordered { fields, .. } =
            &mut std::sync::Arc::make_mut(&mut engine.registered_deffacts[0].facts)[0]
        else {
            panic!("ordered initializer required");
        };
        let RuntimeExpr::If { then_branch, .. } = &mut fields[0] else {
            panic!("if required")
        };
        then_branch[0].1 = Some(Box::new(RuntimeExpr::Literal(Value::ExternalAddress(
            ferric_rules_core::ExternalAddress {
                type_id: ferric_rules_core::ExternalTypeId(1),
                token: 42,
            },
        ))));
        for format in [SerializationFormat::Json, SerializationFormat::Cbor] {
            assert!(matches!(
                engine.serialize(format),
                Err(SerializationError::ExternalAddressPresent)
            ));
        }
    }

    #[test]
    fn restored_global_initializers_keep_their_registered_identities() {
        let mut engine =
            Engine::with_rules("(defglobal ?*count* = 7) (defrule update => (bind ?*count* 9))")
                .unwrap();
        engine.run(RunLimit::Unlimited).unwrap();
        assert!(matches!(
            engine.get_global("count"),
            Some(Value::Integer(9))
        ));
        let snapshot = engine.serialize(SerializationFormat::Cbor).unwrap();
        let mut restored = Engine::deserialize(&snapshot, SerializationFormat::Cbor).unwrap();
        restored.reset().unwrap();
        assert!(matches!(
            restored.get_global("count"),
            Some(Value::Integer(7))
        ));
        restored
            .load_str("(defglobal ?*count* = (+ ?*count* 100))")
            .unwrap();
        let snapshot = restored.serialize(SerializationFormat::Cbor).unwrap();
        let mut restored = Engine::deserialize(&snapshot, SerializationFormat::Cbor).unwrap();
        assert!(matches!(
            restored.get_global("count"),
            Some(Value::Integer(107))
        ));
        restored.reset().unwrap();
        assert!(matches!(
            restored.get_global("count"),
            Some(Value::Integer(207))
        ));

        for (change, expected) in [
            ("duplicate", "duplicate registered global"),
            ("name", "registered global missing"),
            ("module", "dangling module"),
            ("initializer_module", "dangling module"),
        ] {
            let invalid = alter_state(&engine, |state| {
                let globals = state["registered_globals"].as_array_mut().unwrap();
                match change {
                    "duplicate" => globals.push(globals[0].clone()),
                    "name" => globals[0]["name"] = serde_json::json!("missing"),
                    field => globals[0][field] = serde_json::json!(999),
                }
            });
            assert!(
                matches!(invalid, Err(SerializationError::InvalidState(message)) if message.contains(expected)),
                "{change}"
            );
        }
        let too_deep = alter_state(&engine, |state| {
            let initializer = &mut state["registered_globals"][0]["initializer"];
            for _ in 0..17 {
                *initializer = serde_json::json!({
                    "Call": { "name": "+", "args": [initializer.clone()], "span": null }
                });
            }
        });
        assert!(matches!(
            too_deep,
            Err(SerializationError::LimitExceeded(
                "16-level expression-depth"
            ))
        ));
    }

    #[test]
    fn restore_rejects_an_initial_fact_that_starts_a_zero_based_chronology() {
        let engine =
            Engine::with_rules("(defglobal ?*first* = (assert (first))) (deffacts d (last))")
                .unwrap();
        let first = engine.find_facts("first").unwrap()[0].0;
        assert_eq!(engine.public_fact_index(first), Some(0));
        for &format in SerializationFormat::ALL {
            let bytes = engine.serialize(format).unwrap();
            let restored = Engine::deserialize(&bytes, format).unwrap();
            let last = restored.find_facts("last").unwrap()[0].0;
            assert_eq!(restored.public_fact_index(last), Some(2));
        }
        let renumbered = alter_state(&engine, |state| {
            state["fact_index_starts_at_zero"] = serde_json::json!(false);
        });
        assert!(matches!(
            renumbered,
            Err(SerializationError::InvalidState(_))
        ));
        let plain = Engine::with_rules("(deffacts d (last))").unwrap();
        let renumbered = alter_state(&plain, |state| {
            state["fact_index_starts_at_zero"] = serde_json::json!(true);
        });
        assert!(
            matches!(renumbered, Err(SerializationError::InvalidState(message)) if message.contains("zero-based"))
        );
    }

    #[test]
    fn restored_graph_paths_have_the_source_depth_limits() {
        use std::fmt::Write;
        let fields = (1..=64)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let mut alpha = Engine::with_rules(&format!(
            "(defrule match (wide {fields}) => (assert (matched)))"
        ))
        .unwrap();
        let bytes = alpha.serialize(SerializationFormat::Cbor).unwrap();
        let mut restored = Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
        restored
            .load_str(&format!("(assert (wide {fields}))"))
            .unwrap();
        assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(restored.find_facts("matched").unwrap().len(), 1);
        let result = alter_state(&alpha, |state| {
            let nodes = state["rete"]["alpha"]["nodes"].as_array_mut().unwrap();
            let id = nodes.len();
            // The path ends with its field-count test; append a 65th value test.
            let mut appended = nodes[id - 2].clone();
            let previous = nodes.last_mut().unwrap().get_mut("ConstantTest").unwrap();
            appended["ConstantTest"]["memory"] = previous["memory"].take();
            appended["ConstantTest"]["children"] = serde_json::json!([]);
            previous["children"] = serde_json::json!([id]);
            nodes.push(appended);
            state["rete"]["alpha"]["next_node_id"] = serde_json::json!(id + 1);
        });
        assert!(matches!(
            result,
            Err(SerializationError::LimitExceeded("64 tests per alpha path"))
        ));
        // Removing an accepted fact must also stay within the bounded path.
        alpha
            .load_str(&format!("(assert (wide {fields}))"))
            .unwrap();
        let fact = alpha.find_facts("wide").unwrap()[0].0;
        alpha.retract(fact).unwrap();
        assert_eq!(alpha.run(RunLimit::Unlimited).unwrap().rules_fired, 0);

        let mut source = String::from("(defrule deep");
        for index in 0..64 {
            write!(source, " (p{index} ?x)").unwrap();
        }
        source.push_str(" => (assert (matched)))");
        let engine = Engine::with_rules(&source).unwrap();
        let bytes = engine.serialize(SerializationFormat::Cbor).unwrap();
        let mut restored = Engine::deserialize(&bytes, SerializationFormat::Cbor).unwrap();
        for index in 0..64 {
            restored
                .load_str(&format!("(assert (p{index} 7))"))
                .unwrap();
        }
        assert_eq!(restored.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(restored.find_facts("matched").unwrap().len(), 1);
        let result = alter_state(&engine, |state| {
            let beta = &mut state["rete"]["beta"];
            let id = beta["next_node_id"].as_u64().unwrap();
            let memory = beta["next_memory_id"].as_u64().unwrap();
            let nodes = beta["nodes"].as_array_mut().unwrap();
            let terminal = nodes
                .iter()
                .find(|node| node[1].get("Terminal").is_some())
                .unwrap();
            let terminal_id = terminal[0].as_u64().unwrap();
            let parent = terminal[1]["Terminal"]["parent"].as_u64().unwrap();
            beta_body_mut(nodes, terminal_id)["parent"] = serde_json::json!(id);
            let children = beta_body_mut(nodes, parent)["children"]
                .as_array_mut()
                .unwrap();
            *children
                .iter_mut()
                .find(|child| child.as_u64() == Some(terminal_id))
                .unwrap() = serde_json::json!(id);
            nodes.push(serde_json::json!([id, {"Predicate": {"parent": parent, "host_tests": null, "memory": memory, "children": [terminal_id]}}]));
            let memories = beta["memories"].as_array_mut().unwrap();
            let mut empty = memories.last().unwrap().clone();
            empty["id"] = serde_json::json!(memory);
            memories.push(empty);
            beta["next_node_id"] = serde_json::json!(id + 1);
            beta["next_memory_id"] = serde_json::json!(memory + 1);
        });
        assert!(matches!(
            result,
            Err(SerializationError::LimitExceeded("66 nodes per beta path"))
        ));
    }

    fn beta_body_mut(nodes: &mut [serde_json::Value], id: u64) -> &mut serde_json::Value {
        nodes
            .iter_mut()
            .find(|node| node[0].as_u64() == Some(id))
            .unwrap()[1]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap()
    }

    #[test]
    fn short_beta_paths_cannot_hide_deep_or_cyclic_ncc_callbacks() {
        use std::fmt::Write;
        for (count, cycle, expected) in [
            (2, true, "cyclic NCC"),
            (9, false, "8-level compiled NCC nesting"),
        ] {
            let mut source = String::new();
            for index in 0..count {
                write!(
                    source,
                    "(defrule r{index} (not (and (a{index}) (b{index}))) =>)"
                )
                .unwrap();
            }
            let engine = Engine::with_rules(&source).unwrap();
            let result = alter_state(&engine, |state| {
                let nodes = state["rete"]["beta"]["nodes"].as_array_mut().unwrap();
                let nccs = nodes
                    .iter()
                    .filter_map(|node| {
                        node[1].get("Ncc").map(|body| {
                            (node[0].as_u64().unwrap(), body["partner"].as_u64().unwrap())
                        })
                    })
                    .collect::<Vec<_>>();
                for index in 0..(if cycle { count } else { count - 1 }) {
                    let (_, partner) = nccs[index];
                    let next = nccs[(index + 1) % count].0;
                    let old_parent = beta_body_mut(nodes, partner)["parent"].as_u64().unwrap();
                    beta_body_mut(nodes, old_parent)["children"]
                        .as_array_mut()
                        .unwrap()
                        .retain(|child| child.as_u64() != Some(partner));
                    beta_body_mut(nodes, next)["children"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!(partner));
                    beta_body_mut(nodes, partner)["parent"] = serde_json::json!(next);
                }
            });
            match result {
                Err(SerializationError::InvalidState(message)) if cycle => {
                    assert!(message.contains(expected), "{message}");
                }
                Err(SerializationError::LimitExceeded(limit)) if !cycle => {
                    assert_eq!(limit, expected);
                }
                _ => panic!("{expected}: wrong error family"),
            }
        }
    }

    #[test]
    fn corrupted_join_memory_and_index_order_is_rejected() {
        let mut engine =
            Engine::with_rules("(defrule joined (item ?key ?id) (gate ?key) =>) (defrule reversed (gate ?key) (item ?key ?id) =>)").unwrap();
        for id in 0..20 {
            engine
                .assert_ordered(
                    "item",
                    vec![
                        ferric_rules_core::Value::Integer(1),
                        ferric_rules_core::Value::Integer(id),
                    ],
                )
                .unwrap();
        }
        for (network, field) in [("alpha", "facts"), ("beta", "var_indices")] {
            let result = alter_state(&engine, |state| {
                let mut changed = false;
                for memory in state["rete"][network]["memories"].as_array_mut().unwrap() {
                    if field == "facts" {
                        let ids = memory[field].as_array_mut().unwrap();
                        if ids.len() > 1 {
                            ids.reverse();
                            changed = true;
                            break;
                        }
                    } else {
                        for entry in memory[field].as_array_mut().unwrap() {
                            for bucket in entry[1].as_array_mut().unwrap() {
                                let ids = bucket[1].as_array_mut().unwrap();
                                if ids.len() > 1 {
                                    ids.reverse();
                                    changed = true;
                                    break;
                                }
                            }
                            if changed {
                                break;
                            }
                        }
                        if changed {
                            break;
                        }
                    }
                }
                assert!(changed, "missing multi-entry {network}/{field}");
            });
            assert!(
                matches!(result, Err(SerializationError::InvalidState(_))),
                "{network}/{field}: {:?}",
                result.err()
            );
        }
    }

    #[test]
    fn otherwise_consistent_beta_relabeling_cannot_change_dispatch_order() {
        let engine = Engine::with_rules("(defrule joined (a ?x) (b ?y) =>)").unwrap();
        let result = alter_state(&engine, |state| {
            let mut joins: Vec<_> = state["rete"]["beta"]["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|entry| entry[1].get("Join").is_some())
                .map(|entry| entry[0].as_u64().unwrap())
                .collect();
            joins.sort_unstable();
            assert_eq!(joins.len(), 2);
            let swap = |value: &mut serde_json::Value| {
                if let Some(id) = value.as_u64() {
                    if id == joins[0] {
                        *value = serde_json::json!(joins[1]);
                    } else if id == joins[1] {
                        *value = serde_json::json!(joins[0]);
                    }
                }
            };
            for entry in state["rete"]["beta"]["nodes"].as_array_mut().unwrap() {
                swap(&mut entry[0]);
                let body = entry[1]
                    .as_object_mut()
                    .unwrap()
                    .values_mut()
                    .next()
                    .unwrap();
                if let Some(parent) = body.get_mut("parent") {
                    swap(parent);
                }
                if let Some(children) = body.get_mut("children") {
                    for child in children.as_array_mut().unwrap() {
                        swap(child);
                    }
                }
            }
            for entry in state["rete"]["beta"]["patterns"]["nodes"]
                .as_array_mut()
                .unwrap()
            {
                for node in entry[1]["subscribers"].as_array_mut().unwrap() {
                    swap(node);
                }
            }
            for entry in state["compiler"]["shared_nodes"].as_array_mut().unwrap() {
                swap(&mut entry[0][0]);
                entry[1].as_array_mut().unwrap().iter_mut().for_each(swap);
            }
        });
        assert!(
            matches!(result, Err(SerializationError::InvalidState(ref message)) if message.contains("beta allocation order")),
            "{:?}",
            result.err()
        );
    }

    /// Test roundtrip for a given format with an empty engine.
    fn roundtrip_empty(format: SerializationFormat) {
        let engine = Engine::new(EngineConfig::default());
        let bytes = engine.serialize(format).unwrap();
        assert!(
            !bytes.is_empty(),
            "serialized {format:?} should be non-empty"
        );

        let engine2 = Engine::deserialize(&bytes, format).unwrap();
        assert_eq!(
            engine.facts().unwrap().count(),
            engine2.facts().unwrap().count()
        );
    }

    /// Test roundtrip for a given format with rules and facts.
    fn roundtrip_with_rules(format: SerializationFormat) {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(
                r#"
                (deftemplate person (slot name) (slot age))
                (defrule greet
                    (person (name ?n))
                    =>
                    (printout t "Hello " ?n crlf))
                (deffacts people
                    (person (name "Alice") (age 30))
                    (person (name "Bob") (age 25)))
            "#,
            )
            .unwrap();
        engine.reset().unwrap();

        let bytes = engine.serialize(format).unwrap();
        let mut engine2 = Engine::deserialize(&bytes, format).unwrap();

        let result1 = engine.run(RunLimit::Unlimited).unwrap();
        let result2 = engine2.run(RunLimit::Unlimited).unwrap();

        assert_eq!(result1.rules_fired, result2.rules_fired);
        assert_eq!(result1.rules_fired, 2);
    }

    /// Test roundtrip for a given format with globals and functions.
    fn roundtrip_with_globals(format: SerializationFormat) {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(
                r"
                (defglobal ?*counter* = 0)
                (deffunction increment (?x) (+ ?x 1))
                (defrule count-up
                    (trigger)
                    =>
                    (bind ?*counter* (increment ?*counter*)))
            ",
            )
            .unwrap();
        engine.reset().unwrap();

        let bytes = engine.serialize(format).unwrap();
        let mut engine2 = Engine::deserialize(&bytes, format).unwrap();

        engine2.load_str("(assert (trigger))").unwrap();
        let result = engine2.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.rules_fired, 1);
    }

    /// Test that an engine with multiple modules roundtrips correctly.
    fn roundtrip_modules(format: SerializationFormat) {
        let mut engine = Engine::new(EngineConfig::default());
        engine
            .load_str(
                r#"
                (defmodule A (export ?ALL))
                (defrule A::rule-a (fact-a) => (printout t "A fired" crlf))
                (defmodule B (import A ?ALL))
                (defrule B::rule-b (fact-b) => (printout t "B fired" crlf))
            "#,
            )
            .unwrap();
        engine.reset().unwrap();

        let bytes = engine.serialize(format).unwrap();
        let engine2 = Engine::deserialize(&bytes, format).unwrap();
        let mut modules = engine2.modules();
        modules.sort_unstable();
        assert_eq!(modules, ["A", "B", "MAIN"]);
    }

    // ── Per-format tests ─────────────────────────────────────────────────

    macro_rules! format_tests {
        ($format:ident, $mod_name:ident) => {
            mod $mod_name {
                use super::*;

                #[test]
                fn roundtrip_empty_engine() {
                    roundtrip_empty(SerializationFormat::$format);
                }

                #[test]
                fn roundtrip_with_rules_and_facts() {
                    roundtrip_with_rules(SerializationFormat::$format);
                }

                #[test]
                fn roundtrip_with_globals_and_functions() {
                    roundtrip_with_globals(SerializationFormat::$format);
                }

                #[test]
                fn roundtrip_preserves_multiple_modules() {
                    roundtrip_modules(SerializationFormat::$format);
                }
            }
        };
    }

    format_tests!(Json, json_tests);
    format_tests!(Cbor, cbor_tests);

    // ── Cross-format and error tests ─────────────────────────────────────

    #[test]
    fn reject_wrong_format() {
        let engine = Engine::new(EngineConfig::default());
        let cbor_bytes = engine.serialize(SerializationFormat::Cbor).unwrap();

        // Trying to decode CBOR data as JSON should fail.
        let result = Engine::deserialize(&cbor_bytes, SerializationFormat::Json);
        assert!(result.is_err());
    }

    #[test]
    fn reject_corrupt_data() {
        for &format in SerializationFormat::ALL {
            let result = Engine::deserialize(b"not valid data at all", format);
            assert!(
                result.is_err(),
                "format {format:?} should reject corrupt data"
            );
        }
    }

    #[test]
    fn reject_empty_data() {
        for &format in SerializationFormat::ALL {
            let result = Engine::deserialize(b"", format);
            assert!(
                result.is_err(),
                "format {format:?} should reject empty data"
            );
        }
    }

    #[test]
    fn fr_rete_001_snapshot_preserves_policy_and_duplicate_index() {
        for &format in SerializationFormat::ALL {
            let mut engine = Engine::new(EngineConfig::default());
            engine.set_fact_duplication(true);
            let first = engine.assert_ordered("item", 1_i64).unwrap();
            let second = engine.assert_ordered("item", 1_i64).unwrap();
            assert_ne!(first, second);

            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            assert!(
                restored.fact_duplication(),
                "format {format:?} lost duplication policy"
            );

            assert!(restored.set_fact_duplication(false));
            let rejected = restored.assert_ordered_with_result("item", 1_i64).unwrap();
            assert!(
                matches!(rejected, crate::FactAssertionResult::Duplicate(_)),
                "format {format:?} lost the structural duplicate index"
            );
            assert_eq!(restored.facts().unwrap().count(), 2);
        }
    }

    #[test]
    fn fr_rete_004_snapshot_preserves_predicate_nodes() {
        let source = r"
            (defrule positive
                (value ?x)
                (test (> ?x 0))
                =>
                (printout t ?x crlf))
        ";

        for &format in SerializationFormat::ALL {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(source).unwrap();
            engine.reset().unwrap();
            engine.assert_ordered("value", -1_i64).unwrap();
            engine.assert_ordered("value", 1_i64).unwrap();
            assert_eq!(engine.agenda_len(), 1);

            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();
            let result = restored.run(RunLimit::Unlimited).unwrap();

            assert_eq!(
                result.rules_fired, 1,
                "format {format:?} lost the passing predicate token"
            );
            assert_eq!(restored.get_output("t"), Some("1\n"));
        }
    }

    #[test]
    fn format_name() {
        assert_eq!(SerializationFormat::Json.name(), "json");
        assert_eq!(SerializationFormat::Cbor.name(), "cbor");
    }

    #[test]
    fn all_formats_list() {
        assert_eq!(SerializationFormat::ALL.len(), 2);
    }

    /// Regression: asserting a template fact (via `load_str`) into a
    /// deserialized engine must propagate through the Rete network.
    #[test]
    fn assert_template_after_deserialize_fires_rule() {
        let source = r#"
(deftemplate sensor (slot id (type INTEGER)) (slot value (type FLOAT)))
(defrule alert
    (sensor (id ?id) (value ?v&:(> ?v 100.0)))
    =>
    (printout t "ALERT " ?id crlf))
"#;
        for &format in SerializationFormat::ALL {
            let mut engine = Engine::new(EngineConfig::utf8());
            engine.load_str(source).unwrap();
            engine.reset().unwrap();

            let bytes = engine.serialize(format).unwrap();
            let mut restored = Engine::deserialize(&bytes, format).unwrap();

            restored
                .load_str("(assert (sensor (id 7) (value 200.0)))")
                .unwrap();
            let result = restored.run(RunLimit::Unlimited).unwrap();
            assert_eq!(
                result.rules_fired, 1,
                "format {format:?}: expected 1 rule to fire"
            );
        }
    }
}
