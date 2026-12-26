//! Module registry and focus stack for the CLIPS module system.
//!
//! Modules scope rule execution via the focus stack, and decide which constructs
//! are visible across module boundaries. A fact belongs to the module of its
//! deftemplate or ordered relation, and patterns match it where that is visible.

use ferric_rules_parser::{ImportSpec, ModuleSpec};
use rustc_hash::{FxHashMap as HashMap, FxHashSet};
use smallvec::{smallvec, SmallVec};
use std::collections::HashSet;

pub use ferric_rules_core::ModuleId;

/// A registered module in the engine.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RuntimeModule {
    /// Module name (e.g., "MAIN", "SENSOR").
    pub name: String,
    /// Export specifications.
    pub exports: Vec<ModuleSpec>,
    /// Import specifications.
    pub imports: Vec<ImportSpec>,
}

/// The well-known MAIN module name.
pub const MAIN_MODULE_NAME: &str = "MAIN";

/// Module registry with focus stack.
///
/// Manages module definitions, import/export visibility, and the focus
/// stack that controls which module's rules fire during execution.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ModuleRegistry {
    #[cfg_attr(
        feature = "serde",
        serde(with = "ferric_rules_core::serde_helpers::fx_hash_map")
    )]
    modules: HashMap<ModuleId, RuntimeModule>,
    #[cfg_attr(
        feature = "serde",
        serde(with = "ferric_rules_core::serde_helpers::fx_hash_map")
    )]
    name_to_id: HashMap<Box<str>, ModuleId>,
    next_id: u32,
    /// The module that new constructs belong to.
    current_module: ModuleId,
    /// Focus stack for execution ordering (top = last element).
    focus_stack: Vec<ModuleId>,
    /// The MAIN module ID (stored for convenience).
    main_module_id: ModuleId,
}

impl ModuleRegistry {
    /// Create a new registry with the default MAIN module.
    ///
    /// MAIN exports and imports nothing until explicitly configured.
    #[must_use]
    pub fn new() -> Self {
        let main_id = ModuleId::MAIN;
        let main_module = RuntimeModule {
            name: MAIN_MODULE_NAME.to_string(),
            exports: vec![],
            imports: vec![],
        };
        let mut modules = HashMap::default();
        modules.insert(main_id, main_module);
        let mut name_to_id = HashMap::default();
        name_to_id.insert(MAIN_MODULE_NAME.into(), main_id);

        Self {
            modules,
            name_to_id,
            next_id: 1,
            current_module: main_id,
            focus_stack: vec![main_id],
            main_module_id: main_id,
        }
    }

    /// Whether a `defmodule` may define `name`. CLIPS refuses an existing
    /// module, except that `MAIN` can be redefined until it has an import or
    /// export list.
    pub(crate) fn can_define(&self, name: &str) -> bool {
        let empty = |spec: &ModuleSpec| match spec {
            ModuleSpec::All => false,
            ModuleSpec::None => true,
            ModuleSpec::Specific { names, .. } => names.iter().any(|name| name == "?NONE"),
        };
        self.get_by_name(name).map_or(true, |id| {
            let module = &self.modules[&id];
            id == self.main_module_id
                && module.exports.iter().all(empty)
                && module.imports.iter().all(|import| empty(&import.spec))
        })
    }

    /// Register a new module, or replace the exports and imports of an existing
    /// one. Source can replace only those of `MAIN`, and only once.
    ///
    /// Returns the module's ID.
    pub fn register(
        &mut self,
        name: &str,
        exports: Vec<ModuleSpec>,
        imports: Vec<ImportSpec>,
    ) -> ModuleId {
        if let Some(&existing_id) = self.name_to_id.get(name) {
            if let Some(module) = self.modules.get_mut(&existing_id) {
                module.exports = exports;
                module.imports = imports;
            }
            return existing_id;
        }

        let id = ModuleId(self.next_id);
        self.next_id += 1;
        let name_owned = name.to_string();
        let module = RuntimeModule {
            name: name_owned.clone(),
            exports,
            imports,
        };
        self.modules.insert(id, module);
        self.name_to_id.insert(name_owned.into_boxed_str(), id);
        id
    }

    /// Check what an import takes from another module, which `finds` tells
    /// whether it has or imports a construct.
    ///
    /// CLIPS 6.30 compares only the last name of a list with the exports of the
    /// module (MODULPSR1), but looks there for each construct.
    pub(crate) fn validate_import(
        &self,
        import: &ImportSpec,
        finds: impl Fn(ModuleId, &str, &str) -> bool,
    ) -> Result<(), String> {
        let Some(module_id) = self.get_by_name(&import.module_name) else {
            return Err(format!(
                "[PRNTUTIL1] Unable to find defmodule {}.",
                import.module_name
            ));
        };
        let module = &self.modules[&module_id];
        let refuse = |what: String| {
            Err(format!(
                "[MODULPSR1] Module {} does not export {what}.",
                module.name
            ))
        };
        let exports_type = |requested_type: Option<&str>| {
            module.exports.iter().any(|spec| match spec {
                ModuleSpec::All => true,
                ModuleSpec::None => false,
                ModuleSpec::Specific {
                    construct_type,
                    names,
                } => {
                    requested_type.map_or(true, |requested| requested == construct_type)
                        && names.iter().any(|name| name != "?NONE")
                }
            })
        };
        if !exports_type(None) {
            return refuse("any constructs".to_owned());
        }
        let ModuleSpec::Specific {
            construct_type,
            names,
        } = &import.spec
        else {
            return Ok(());
        };
        let missing = match names.last().map(String::as_str) {
            None | Some("?NONE") => None,
            Some("?ALL") if exports_type(Some(construct_type)) => None,
            Some("?ALL") => return refuse(format!("any {construct_type} constructs")),
            Some(last) if !self.module_exports_construct(module_id, construct_type, last) => {
                Some(last)
            }
            Some(_) => names
                .iter()
                .map(String::as_str)
                .find(|name| !finds(module_id, construct_type, name)),
        };
        match missing {
            None => Ok(()),
            Some(name) => refuse(format!("the {construct_type} {name}")),
        }
    }

    /// Get a module by ID.
    #[must_use]
    pub fn get(&self, id: ModuleId) -> Option<&RuntimeModule> {
        self.modules.get(&id)
    }

    pub(crate) fn get_mut(&mut self, id: ModuleId) -> Option<&mut RuntimeModule> {
        self.modules.get_mut(&id)
    }

    /// Get a module's ID by name.
    #[must_use]
    pub fn get_by_name(&self, name: &str) -> Option<ModuleId> {
        self.name_to_id.get(name).copied()
    }

    /// Get the MAIN module ID.
    #[must_use]
    pub fn main_module_id(&self) -> ModuleId {
        self.main_module_id
    }

    /// Get the current module (constructs defined now belong to this module).
    #[must_use]
    pub fn current_module(&self) -> ModuleId {
        self.current_module
    }

    /// Set the current module.
    pub fn set_current_module(&mut self, id: ModuleId) {
        self.current_module = id;
    }

    /// Push a module onto the focus stack and make it the current module.
    /// The stack does not change if the module is already on top.
    pub fn push_focus(&mut self, id: ModuleId) {
        self.current_module = id;
        if self.current_focus() != Some(id) {
            self.focus_stack.push(id);
        }
    }

    /// Replace the focus stack with a single module and make it current.
    pub fn set_focus(&mut self, id: ModuleId) {
        self.focus_stack.clear();
        self.push_focus(id);
    }

    /// Pop the top module from the focus stack. The new top, if there is one,
    /// becomes the current module.
    pub fn pop_focus(&mut self) -> Option<ModuleId> {
        let popped = self.focus_stack.pop();
        if let Some(focus) = self.current_focus() {
            self.current_module = focus;
        }
        popped
    }

    /// Remove the topmost entry of `id` from the focus stack, if there is one.
    /// If it was on top, the new top, if there is one, becomes the current
    /// module.
    pub(crate) fn remove_focus(&mut self, id: ModuleId) {
        if self.current_focus() == Some(id) {
            self.pop_focus();
        } else if let Some(position) = self.focus_stack.iter().rposition(|entry| *entry == id) {
            self.focus_stack.remove(position);
        }
    }

    /// Get the module at the top of the focus stack.
    #[must_use]
    pub fn current_focus(&self) -> Option<ModuleId> {
        self.focus_stack.last().copied()
    }

    /// Get the full focus stack (bottom to top).
    #[must_use]
    pub fn focus_stack(&self) -> &[ModuleId] {
        &self.focus_stack
    }

    /// Reset the focus stack to contain only MAIN and set current module to MAIN.
    pub fn reset_focus(&mut self) {
        self.set_focus(self.main_module_id);
    }

    /// Get a module's name by ID.
    #[must_use]
    pub fn module_name(&self, id: ModuleId) -> Option<&str> {
        self.modules.get(&id).map(|m| m.name.as_str())
    }

    /// The registered modules in creation order.
    pub(crate) fn ids(&self) -> impl Iterator<Item = ModuleId> {
        (0..self.next_id).map(ModuleId)
    }

    /// Return the names of all registered modules.
    pub fn module_names(&self) -> Vec<&str> {
        self.modules.values().map(|m| m.name.as_str()).collect()
    }

    fn specific_spec_matches(
        spec_construct_type: &str,
        names: &[String],
        construct_type: &str,
        construct_name: &str,
    ) -> bool {
        if spec_construct_type != construct_type {
            return false;
        }
        let mut has_none = false;
        let mut has_name_match = false;
        for name in names {
            match name.as_str() {
                "?ALL" => return true,
                "?NONE" => has_none = true,
                _ if name == construct_name => has_name_match = true,
                _ => {}
            }
        }
        if has_none {
            return false;
        }
        has_name_match
    }

    fn spec_matches(spec: &ModuleSpec, construct_type: &str, construct_name: &str) -> bool {
        match spec {
            ModuleSpec::All => true,
            ModuleSpec::None => false,
            ModuleSpec::Specific {
                construct_type: ct,
                names,
            } => Self::specific_spec_matches(ct, names, construct_type, construct_name),
        }
    }

    /// Whether a module exports a construct, whether or not it has one of that
    /// name.
    fn module_exports_construct(
        &self,
        module_id: ModuleId,
        construct_type: &str,
        construct_name: &str,
    ) -> bool {
        let Some(module) = self.modules.get(&module_id) else {
            return false;
        };

        module
            .exports
            .iter()
            .any(|spec| Self::spec_matches(spec, construct_type, construct_name))
    }

    /// Whether `importer`, with these `imports`, sees more than one of `owners`,
    /// the modules that define a construct. Like CLIPS, this counts each module
    /// once, whatever leads to it.
    pub(crate) fn sees_several(
        &self,
        importer: Option<ModuleId>,
        imports: &[ImportSpec],
        construct_type: &str,
        construct_name: &str,
        owners: &FxHashSet<ModuleId>,
    ) -> bool {
        if imports.is_empty() {
            return false;
        }
        let mut visited: FxHashSet<_> = importer.into_iter().collect();
        let mut count = visited.intersection(owners).count();
        let mut pending: Vec<_> = imports.iter().collect();
        while let Some(import) = pending.pop() {
            if !Self::spec_matches(&import.spec, construct_type, construct_name) {
                continue;
            }
            let Some(module) = self.get_by_name(&import.module_name) else {
                continue;
            };
            if visited.contains(&module)
                || !self.module_exports_construct(module, construct_type, construct_name)
            {
                continue;
            }
            visited.insert(module);
            count += usize::from(owners.contains(&module));
            if count > 1 {
                return true;
            }
            pending.extend(&self.modules[&module].imports);
        }
        false
    }

    /// The modules that `imports` lead to, whatever they name.
    pub(crate) fn reachable_modules(
        &self,
        importer: Option<ModuleId>,
        imports: &[ImportSpec],
    ) -> HashSet<ModuleId> {
        let mut reached = HashSet::new();
        let mut pending: Vec<_> = imports.iter().collect();
        while let Some(import) = pending.pop() {
            let module = self.get_by_name(&import.module_name);
            if let Some(module) = module.filter(|module| Some(*module) != importer) {
                if reached.insert(module) {
                    pending.extend(&self.modules[&module].imports);
                }
            }
        }
        reached
    }

    /// Whether any module sees more than one of `owners`, the modules that
    /// define a construct.
    pub(crate) fn any_sees_several(
        &self,
        construct_type: &str,
        construct_name: &str,
        owners: &FxHashSet<ModuleId>,
    ) -> bool {
        owners.len() > 1
            && self.modules.iter().any(|(id, module)| {
                self.sees_several(
                    Some(*id),
                    &module.imports,
                    construct_type,
                    construct_name,
                    owners,
                )
            })
    }

    /// Whether `MODULE::name`, written in `from_module`, may name a deffunction
    /// or defgeneric of `owning_module`. As in CLIPS, the export is enough.
    pub(crate) fn is_callable_by_qualified_name(
        &self,
        from_module: ModuleId,
        owning_module: ModuleId,
        construct_type: &str,
        construct_name: &str,
    ) -> bool {
        from_module == owning_module
            || self.module_exports_construct(owning_module, construct_type, construct_name)
    }

    /// Check if a construct is visible from `from_module`.
    ///
    /// A construct is visible if:
    /// 1. It belongs to `from_module` (always visible within own module), OR
    /// 2. The owning module exports it AND `from_module` imports it, from there or
    ///    from a module that imports and exports it in turn.
    #[must_use]
    pub fn is_construct_visible(
        &self,
        from_module: ModuleId,
        owning_module: ModuleId,
        construct_type: &str,
        construct_name: &str,
    ) -> bool {
        self.sources(from_module, construct_type, construct_name)
            .any(|module| module == owning_module)
    }

    /// The modules of which `from_module` sees a construct with this name if they have one:
    /// itself first, then each that its imports lead to, once.
    pub(crate) fn sources<'a>(
        &'a self,
        from_module: ModuleId,
        construct_type: &'a str,
        construct_name: &'a str,
    ) -> impl Iterator<Item = ModuleId> + 'a {
        // An assertion looks for its relation here, so do not allocate for a few modules.
        // `many` has the same ones, and those that do not export the name, once there are more.
        let mut reached: SmallVec<[ModuleId; 8]> = smallvec![from_module];
        let mut many = FxHashSet::default();
        let mut next = 0;
        let mut last = None;
        std::iter::from_fn(move || {
            if let Some(importer) = last.and_then(|module| self.modules.get(&module)) {
                for import in &importer.imports {
                    if !Self::spec_matches(&import.spec, construct_type, construct_name) {
                        continue;
                    }
                    let Some(exporter) = self.get_by_name(&import.module_name) else {
                        continue;
                    };
                    let is_new = if reached.spilled() {
                        if many.is_empty() {
                            many.extend(reached.iter().copied());
                        }
                        many.insert(exporter)
                    } else {
                        !reached.contains(&exporter)
                    };
                    if is_new
                        && self.module_exports_construct(exporter, construct_type, construct_name)
                    {
                        reached.push(exporter);
                    }
                }
            }
            last = reached.get(next).copied();
            next += 1;
            last
        })
    }

    /// The work of [`Self::sources`] to go on from `module`: a step for each import, and one
    /// for each entry of the lists that this compares.
    #[cfg(any(feature = "serde", test, debug_assertions))]
    pub(crate) fn import_steps(&self, module: ModuleId) -> usize {
        let entries = |spec: &ModuleSpec| match spec {
            ModuleSpec::Specific { names, .. } => 1 + names.len(),
            ModuleSpec::All | ModuleSpec::None => 1,
        };
        let imports = self.modules.get(&module).map_or(&[][..], |it| &it.imports);
        let steps = imports.iter().map(|import| {
            let exporter = self.get_by_name(&import.module_name);
            let exporter = exporter.and_then(|it| self.modules.get(&it));
            let exports = exporter.map_or(&[][..], |it| &it.exports);
            entries(&import.spec) + exports.iter().map(entries).sum::<usize>()
        });
        steps.sum()
    }

    /// Fallible structural checks used before installing snapshot state.
    #[cfg(any(feature = "serde", test, debug_assertions))]
    pub(crate) fn validate_snapshot(&self) -> Result<(), String> {
        // Modules are never removed and redefinition preserves the ID, so the
        // allocator is dense. Reject forged high counters before later loads.
        if self.next_id == 0 || self.next_id as usize != self.modules.len() {
            return Err("invalid module allocation counter".to_owned());
        }
        if self.modules.len() != self.name_to_id.len()
            || self.main_module_id != ModuleId::MAIN
            || self.name_to_id.get(MAIN_MODULE_NAME) != Some(&self.main_module_id)
            || !self.modules.contains_key(&self.current_module)
        {
            return Err("inconsistent module identity indexes".to_owned());
        }
        // An empty stack is the normal state after a run drains all focuses.
        for id in &self.focus_stack {
            if !self.modules.contains_key(id) {
                return Err("dangling focus module".to_owned());
            }
        }
        for (id, module) in &self.modules {
            if id.0 >= self.next_id || self.name_to_id.get(module.name.as_str()) != Some(id) {
                return Err("inconsistent module name or allocation index".to_owned());
            }
        }
        Ok(())
    }

    /// Debug-only structural checks for module/focus bookkeeping.
    #[cfg(any(test, debug_assertions))]
    pub fn debug_assert_consistency(&self) {
        self.validate_snapshot()
            .expect("inconsistent module registry");
    }
}

impl Default for ModuleRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_span() -> ferric_rules_parser::Span {
        ferric_rules_parser::Span::new(
            ferric_rules_parser::Position {
                offset: 0,
                line: 1,
                column: 1,
            },
            ferric_rules_parser::Position {
                offset: 0,
                line: 1,
                column: 1,
            },
            ferric_rules_parser::FileId(0),
        )
    }

    #[test]
    fn new_registry_has_main_module() {
        let registry = ModuleRegistry::new();
        let main_id = registry.main_module_id();
        let main = registry.get(main_id).unwrap();
        assert_eq!(main.name, "MAIN");
        assert_eq!(registry.current_module(), main_id);
        assert_eq!(registry.current_focus(), Some(main_id));
    }

    #[test]
    fn register_new_module() {
        let mut registry = ModuleRegistry::new();
        let id = registry.register("SENSOR", vec![ModuleSpec::All], vec![]);
        assert_ne!(id, registry.main_module_id());
        assert_eq!(registry.module_name(id), Some("SENSOR"));
        assert_eq!(registry.get_by_name("SENSOR"), Some(id));
    }

    #[test]
    fn register_existing_module_updates() {
        let mut registry = ModuleRegistry::new();
        let main = registry.main_module_id();
        assert_eq!(
            registry.register("MAIN", vec![ModuleSpec::All], vec![]),
            main
        );
        let module = registry.get(main).unwrap();
        assert!(matches!(module.exports[..], [ModuleSpec::All]));
    }

    #[test]
    fn remove_focus_takes_the_topmost_entry_of_a_module() {
        let mut registry = ModuleRegistry::new();
        let main = registry.main_module_id();
        let [a, b] = ["A", "B"].map(|name| registry.register(name, vec![], vec![]));
        for module in [b, a, b, a] {
            registry.push_focus(module);
        }
        registry.remove_focus(b);
        assert_eq!(registry.focus_stack(), [main, b, a, a]);
        assert_eq!(registry.current_module(), a, "the top did not change");
        registry.set_current_module(main);
        registry.remove_focus(a);
        assert_eq!(registry.focus_stack(), [main, b, a]);
        assert_eq!(registry.current_module(), a);
        registry.remove_focus(a);
        registry.remove_focus(a);
        assert_eq!(registry.focus_stack(), [main, b]);
        assert_eq!(registry.current_module(), b);
    }

    #[test]
    fn only_main_without_ports_can_be_defined_again() {
        let mut registry = ModuleRegistry::new();
        assert!(registry.can_define("SENSOR"));
        registry.register("SENSOR", vec![], vec![]);
        assert!(!registry.can_define("SENSOR"));

        let none = |construct_type: &str| ModuleSpec::Specific {
            construct_type: construct_type.to_owned(),
            names: vec!["?NONE".to_owned()],
        };
        assert!(registry.can_define("MAIN"));
        registry.register("MAIN", vec![ModuleSpec::None, none("deftemplate")], vec![]);
        assert!(registry.can_define("MAIN"), "?NONE adds nothing to a list");
        registry.register("MAIN", vec![ModuleSpec::All], vec![]);
        assert!(!registry.can_define("MAIN"));
    }

    #[test]
    fn focus_stack_push_pop() {
        let mut registry = ModuleRegistry::new();
        let main_id = registry.main_module_id();
        let sensor_id = registry.register("SENSOR", vec![], vec![]);

        assert_eq!(registry.current_focus(), Some(main_id));

        registry.push_focus(sensor_id);
        assert_eq!(registry.current_focus(), Some(sensor_id));

        let popped = registry.pop_focus();
        assert_eq!(popped, Some(sensor_id));
        assert_eq!(registry.current_focus(), Some(main_id));
    }

    #[test]
    fn reset_focus_restores_main() {
        let mut registry = ModuleRegistry::new();
        let sensor_id = registry.register("SENSOR", vec![], vec![]);
        registry.set_current_module(sensor_id);
        registry.push_focus(sensor_id);

        registry.reset_focus();
        assert_eq!(registry.current_module(), registry.main_module_id());
        assert_eq!(registry.current_focus(), Some(registry.main_module_id()));
    }

    #[test]
    fn set_focus_replaces_stack() {
        let mut registry = ModuleRegistry::new();
        let sensor_id = registry.register("SENSOR", vec![], vec![]);
        registry.push_focus(sensor_id);
        registry.set_focus(sensor_id);
        assert_eq!(registry.focus_stack(), &[sensor_id]);
        assert_eq!(registry.current_focus(), Some(sensor_id));
    }

    #[test]
    fn visibility_same_module_always_visible() {
        let registry = ModuleRegistry::new();
        let main = registry.main_module_id();
        assert!(registry.is_construct_visible(main, main, "deftemplate", "person"));
    }

    #[test]
    fn visibility_exported_and_imported() {
        let mut registry = ModuleRegistry::new();
        let sensor_id = registry.register(
            "SENSOR",
            vec![ModuleSpec::Specific {
                construct_type: "deftemplate".to_string(),
                names: vec!["reading".to_string()],
            }],
            vec![],
        );

        // Register MAIN with import from SENSOR
        registry.register(
            "MAIN",
            vec![ModuleSpec::All],
            vec![ImportSpec {
                module_name: "SENSOR".to_string(),
                spec: ModuleSpec::All,
                span: dummy_span(),
            }],
        );

        let main = registry.main_module_id();
        assert!(registry.is_construct_visible(main, sensor_id, "deftemplate", "reading"));
    }

    #[test]
    fn visibility_defaults_to_export_none_when_unspecified() {
        let mut registry = ModuleRegistry::new();
        let source_id = registry.register("SOURCE", vec![], vec![]);
        registry.register(
            "MAIN",
            vec![ModuleSpec::All],
            vec![ImportSpec {
                module_name: "SOURCE".to_string(),
                spec: ModuleSpec::All,
                span: dummy_span(),
            }],
        );

        let main = registry.main_module_id();
        assert!(!registry.is_construct_visible(main, source_id, "deftemplate", "reading"));
    }

    #[test]
    fn visibility_supports_transitive_reexports() {
        let mut registry = ModuleRegistry::new();
        let source_id = registry.register(
            "SOURCE",
            vec![ModuleSpec::Specific {
                construct_type: "deftemplate".to_string(),
                names: vec!["reading".to_string()],
            }],
            vec![],
        );

        registry.register(
            "MID",
            vec![ModuleSpec::All],
            vec![ImportSpec {
                module_name: "SOURCE".to_string(),
                spec: ModuleSpec::All,
                span: dummy_span(),
            }],
        );

        let leaf_id = registry.register(
            "LEAF",
            vec![],
            vec![ImportSpec {
                module_name: "MID".to_string(),
                spec: ModuleSpec::All,
                span: dummy_span(),
            }],
        );

        assert!(registry.is_construct_visible(leaf_id, source_id, "deftemplate", "reading"));
    }

    #[test]
    fn visibility_not_exported_not_visible() {
        let mut registry = ModuleRegistry::new();
        let sensor_id = registry.register("SENSOR", vec![ModuleSpec::None], vec![]);
        let main = registry.main_module_id();
        assert!(!registry.is_construct_visible(main, sensor_id, "deftemplate", "reading"));
    }

    #[test]
    fn visibility_exported_but_not_imported() {
        let mut registry = ModuleRegistry::new();
        let sensor_id = registry.register("SENSOR", vec![ModuleSpec::All], vec![]);
        let main = registry.main_module_id();
        // MAIN has no imports from SENSOR
        assert!(!registry.is_construct_visible(main, sensor_id, "deftemplate", "reading"));
    }

    #[test]
    fn visibility_typed_export_all_matches_construct_type() {
        let mut registry = ModuleRegistry::new();
        let sensor_id = registry.register(
            "SENSOR",
            vec![ModuleSpec::Specific {
                construct_type: "deftemplate".to_string(),
                names: vec!["?ALL".to_string()],
            }],
            vec![],
        );
        registry.register(
            "MAIN",
            vec![ModuleSpec::All],
            vec![ImportSpec {
                module_name: "SENSOR".to_string(),
                spec: ModuleSpec::All,
                span: dummy_span(),
            }],
        );

        let main = registry.main_module_id();
        assert!(registry.is_construct_visible(main, sensor_id, "deftemplate", "reading"));
        assert!(!registry.is_construct_visible(main, sensor_id, "defrule", "reading"));
    }

    #[test]
    fn visibility_typed_import_all_matches_construct_type() {
        let mut registry = ModuleRegistry::new();
        let sensor_id = registry.register(
            "SENSOR",
            vec![ModuleSpec::Specific {
                construct_type: "deftemplate".to_string(),
                names: vec!["reading".to_string()],
            }],
            vec![],
        );
        registry.register(
            "MAIN",
            vec![ModuleSpec::All],
            vec![ImportSpec {
                module_name: "SENSOR".to_string(),
                spec: ModuleSpec::Specific {
                    construct_type: "deftemplate".to_string(),
                    names: vec!["?ALL".to_string()],
                },
                span: dummy_span(),
            }],
        );

        let main = registry.main_module_id();
        assert!(registry.is_construct_visible(main, sensor_id, "deftemplate", "reading"));
        assert!(!registry.is_construct_visible(main, sensor_id, "defrule", "reading"));
    }

    #[test]
    fn visibility_typed_none_blocks_visibility() {
        let mut registry = ModuleRegistry::new();
        let sensor_id = registry.register(
            "SENSOR",
            vec![ModuleSpec::Specific {
                construct_type: "deftemplate".to_string(),
                names: vec!["?NONE".to_string()],
            }],
            vec![],
        );
        registry.register(
            "MAIN",
            vec![ModuleSpec::All],
            vec![ImportSpec {
                module_name: "SENSOR".to_string(),
                spec: ModuleSpec::Specific {
                    construct_type: "deftemplate".to_string(),
                    names: vec!["?ALL".to_string()],
                },
                span: dummy_span(),
            }],
        );

        let main = registry.main_module_id();
        assert!(!registry.is_construct_visible(main, sensor_id, "deftemplate", "reading"));
    }

    #[test]
    fn visibility_visits_a_module_once_however_many_imports_lead_to_it() {
        let import = |module_name: &str| ImportSpec {
            module_name: module_name.to_string(),
            spec: ModuleSpec::All,
            span: dummy_span(),
        };
        let mut registry = ModuleRegistry::new();
        let first = registry.register("M0", vec![ModuleSpec::All], vec![]);
        let hidden = registry.register("M1", vec![ModuleSpec::None], vec![import("M0")]);
        let mut last = registry.register("M2", vec![ModuleSpec::All], vec![import("M0")]);
        // The number of ways from the last module to the first one doubles with each.
        for index in 3..60 {
            let imports = (index.max(4) - 2..index).map(|it| import(&format!("M{it}")));
            let imports = imports.chain([import("M1")]).collect();
            last = registry.register(&format!("M{index}"), vec![ModuleSpec::All], imports);
        }
        // A cycle through MAIN, which can be defined again.
        registry.register("MAIN", vec![ModuleSpec::All], vec![import("M59")]);
        registry.register(
            "M2",
            vec![ModuleSpec::All],
            vec![import("MAIN"), import("M0")],
        );

        let main = registry.main_module_id();
        for module in [last, main] {
            assert!(registry.is_construct_visible(module, first, "deftemplate", "reading"));
            assert!(!registry.is_construct_visible(module, hidden, "deftemplate", "reading"));
            // All but the hidden one.
            let sources = registry.sources(module, "deftemplate", "reading");
            assert_eq!(sources.count(), 60);
        }
        assert!(registry.is_construct_visible(hidden, first, "deftemplate", "reading"));
        assert!(!registry.is_construct_visible(first, last, "deftemplate", "reading"));
    }

    #[test]
    fn main_is_always_the_first_module() {
        let mut registry = ModuleRegistry::new();
        assert_eq!(registry.main_module_id(), ModuleId::MAIN);
        let other = registry.register("A", vec![], vec![]);
        registry.validate_snapshot().unwrap();
        // The same state with the numbers of both modules exchanged.
        let renumbered = |id| if id == other { ModuleId::MAIN } else { other };
        for id in [
            &mut registry.main_module_id,
            &mut registry.current_module,
            &mut registry.focus_stack[0],
        ] {
            *id = renumbered(*id);
        }
        let modules = std::mem::take(&mut registry.modules).into_iter();
        registry.modules = modules.map(|(id, it)| (renumbered(id), it)).collect();
        for id in registry.name_to_id.values_mut() {
            *id = renumbered(*id);
        }
        registry.validate_snapshot().unwrap_err();
    }

    #[test]
    fn debug_consistency_passes_on_valid_registry() {
        let mut registry = ModuleRegistry::new();
        let sensor_id = registry.register("SENSOR", vec![ModuleSpec::All], vec![]);
        registry.push_focus(sensor_id);
        registry.debug_assert_consistency();
    }

    // -----------------------------------------------------------------------
    // Property-based tests
    // -----------------------------------------------------------------------

    #[cfg(test)]
    mod proptests {
        use super::*;
        use proptest::prelude::*;

        /// Pre-defined module name pool — operations index into this pool so we
        /// avoid open-ended string generation while still covering multi-module
        /// interactions.
        const MODULE_NAMES: &[&str] = &["MOD_A", "MOD_B", "MOD_C", "MOD_D", "MOD_E"];

        /// A single operation applied to both the real `ModuleRegistry` and the
        /// shadow model.
        #[derive(Clone, Debug)]
        enum Op {
            /// Register the module at `MODULE_NAMES[name_idx % len]`.
            Register { name_idx: usize },
            /// Push a previously-registered module onto the focus stack.
            /// Skipped if no modules have been registered beyond MAIN.
            PushFocus { module_idx: usize },
            /// Pop the top of the focus stack.
            PopFocus,
            /// Replace the focus stack with a single previously-registered module.
            SetFocus { module_idx: usize },
            /// Reset focus back to MAIN and set current module to MAIN.
            ResetFocus,
            /// Change the current (construct-owning) module to a registered one.
            SetCurrentModule { module_idx: usize },
        }

        fn op_strategy() -> impl Strategy<Value = Op> {
            prop_oneof![
                3 => any::<usize>().prop_map(|n| Op::Register { name_idx: n }),
                2 => any::<usize>().prop_map(|m| Op::PushFocus { module_idx: m }),
                1 => Just(Op::PopFocus),
                2 => any::<usize>().prop_map(|m| Op::SetFocus { module_idx: m }),
                1 => Just(Op::ResetFocus),
                2 => any::<usize>().prop_map(|m| Op::SetCurrentModule { module_idx: m }),
            ]
        }

        fn scenario_strategy() -> impl Strategy<Value = Vec<Op>> {
            prop::collection::vec(op_strategy(), 0..60)
        }

        /// Shadow model for `ModuleRegistry`: tracks what state we expect the
        /// real implementation to be in.
        struct Model {
            /// Maps module name → assigned `ModuleId`.  MAIN is always pre-populated.
            name_to_id: std::collections::HashMap<String, ModuleId>,
            /// Currently-registered module IDs in registration order.
            registered_ids: Vec<ModuleId>,
            /// Focus stack (last element = top).
            focus_stack: Vec<ModuleId>,
            /// Current module.
            current_module: ModuleId,
        }

        impl Model {
            fn new(main_id: ModuleId) -> Self {
                let mut name_to_id = std::collections::HashMap::new();
                name_to_id.insert("MAIN".to_string(), main_id);
                Self {
                    name_to_id,
                    registered_ids: vec![main_id],
                    focus_stack: vec![main_id],
                    current_module: main_id,
                }
            }

            /// Return the model's focus-top.
            fn current_focus(&self) -> Option<ModuleId> {
                self.focus_stack.last().copied()
            }

            /// Pick a registered module by index (wrapping).
            fn pick_registered(&self, idx: usize) -> Option<ModuleId> {
                if self.registered_ids.is_empty() {
                    return None;
                }
                Some(self.registered_ids[idx % self.registered_ids.len()])
            }
        }

        /// Apply one `Op` to both the real registry and the shadow model.
        ///
        /// Returns `true` if the op was applied and `false` if it was a no-op
        /// (e.g., a focus-manipulation op when no extra modules are registered).
        fn apply_op(reg: &mut ModuleRegistry, model: &mut Model, op: &Op) -> bool {
            match *op {
                Op::Register { name_idx } => {
                    let name = MODULE_NAMES[name_idx % MODULE_NAMES.len()];
                    let id = reg.register(name, vec![], vec![]);
                    // Mirror: if not yet seen, add to model.
                    model.name_to_id.entry(name.to_string()).or_insert_with(|| {
                        model.registered_ids.push(id);
                        id
                    });
                    true
                }
                Op::PushFocus { module_idx } => {
                    let Some(id) = model.pick_registered(module_idx) else {
                        return false;
                    };
                    reg.push_focus(id);
                    if model.focus_stack.last() != Some(&id) {
                        model.focus_stack.push(id);
                    }
                    model.current_module = id;
                    true
                }
                Op::PopFocus => {
                    assert_eq!(reg.pop_focus(), model.focus_stack.pop());
                    // An emptied stack leaves the current module alone.
                    if let Some(focus) = model.current_focus() {
                        model.current_module = focus;
                    }
                    true
                }
                Op::SetFocus { module_idx } => {
                    let Some(id) = model.pick_registered(module_idx) else {
                        return false;
                    };
                    reg.set_focus(id);
                    model.focus_stack.clear();
                    model.focus_stack.push(id);
                    model.current_module = id;
                    true
                }
                Op::ResetFocus => {
                    let main_id = reg.main_module_id();
                    reg.reset_focus();
                    model.focus_stack.clear();
                    model.focus_stack.push(main_id);
                    model.current_module = main_id;
                    true
                }
                Op::SetCurrentModule { module_idx } => {
                    let Some(id) = model.pick_registered(module_idx) else {
                        return false;
                    };
                    reg.set_current_module(id);
                    model.current_module = id;
                    true
                }
            }
        }

        proptest! {
            /// After every operation the internal consistency check passes.
            ///
            /// Invariant: `debug_assert_consistency` must never panic for any
            /// sequence of valid operations.
            #[test]
            fn arbitrary_ops_maintain_consistency(ops in scenario_strategy()) {
                let mut reg = ModuleRegistry::new();
                let main_id = reg.main_module_id();
                let mut model = Model::new(main_id);

                for op in &ops {
                    apply_op(&mut reg, &mut model, op);
                    // After every step the registry must be internally consistent.
                    reg.debug_assert_consistency();
                }
            }

            /// The shadow model stays in sync with the real implementation.
            ///
            /// Invariants verified after each step:
            /// - Every name in the model maps to the correct ModuleId in the registry.
            /// - The model's focus stack top matches `current_focus()`.
            /// - The model's current module matches `current_module()`.
            /// - MAIN always exists and is retrievable by name.
            #[test]
            fn model_matches_implementation(ops in scenario_strategy()) {
                let mut reg = ModuleRegistry::new();
                let main_id = reg.main_module_id();
                let mut model = Model::new(main_id);

                for op in &ops {
                    apply_op(&mut reg, &mut model, op);

                    // Name→ID and ID→name are bidirectional for all registered modules.
                    for (name, &expected_id) in &model.name_to_id {
                        let actual_id = reg.get_by_name(name);
                        prop_assert_eq!(
                            actual_id,
                            Some(expected_id),
                            "get_by_name({}) mismatch", name
                        );
                        let actual_name = reg.module_name(expected_id);
                        prop_assert_eq!(
                            actual_name,
                            Some(name.as_str()),
                            "module_name({:?}) mismatch", expected_id
                        );
                    }

                    // Focus stack top matches the model's expectation.
                    prop_assert_eq!(
                        reg.current_focus(),
                        model.current_focus(),
                        "current_focus mismatch"
                    );

                    // Current module matches the model.
                    prop_assert_eq!(
                        reg.current_module(),
                        model.current_module,
                        "current_module mismatch"
                    );

                    // MAIN always remains present and reachable by name.
                    prop_assert_eq!(
                        reg.get_by_name("MAIN"),
                        Some(main_id),
                        "MAIN must always exist"
                    );
                }
            }
        }
    }
}
