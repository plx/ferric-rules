//! What the imports of a module lead to, and names that it would see twice,
//! through its imports and its own definitions.
//!
//! CLIPS 6.30 refuses such a definition (CSTRCPSR3) and leaves the first one in
//! place. It checks a construct when it reads its name, a defglobal at each
//! variable, and an ordered relation when a module first uses it, which creates an
//! implied deftemplate there. Any module may see the conflict: the one that
//! defines the name, one that imports it, or one that imports it from two others.
//! A defmodule is checked against the definitions that its imports reach. A
//! construct that it imports by name must be defined by then (MODULPSR1).

use std::collections::HashMap;
use std::mem::take;

use ferric_rules_parser::{ModuleConstruct, SExpr, Span};
use rustc_hash::FxHashSet;

use crate::engine::Engine;
use crate::evaluator::is_system_class;
use crate::forward_references::ForwardReferences;
use crate::loader::LoadError;
use crate::modules::ModuleId;

/// The kinds of construct that a module can import, in the order in which CLIPS
/// looks for conflicts in a defmodule.
const IMPORTABLE: [&str; 4] = ["deftemplate", "defglobal", "deffunction", "defgeneric"];

impl Engine {
    /// The modules that define `name`, an importable construct of this kind.
    fn defining_modules(&self, construct: &str, name: &str) -> Vec<ModuleId> {
        match construct {
            "deftemplate" => self
                .template_declaration_owners
                .get(name)
                .map_or_else(Vec::new, |owners| owners.to_vec()),
            "defglobal" => self.globals.modules_for_name(name),
            "deffunction" => self.functions.modules_for_name(name),
            _ => self.generics.modules_for_name(name),
        }
    }

    /// Whether some module sees two definitions of `name` once `module` has one.
    pub(crate) fn definition_conflicts(
        &self,
        construct: &str,
        module: ModuleId,
        name: &str,
    ) -> bool {
        let mut owners: FxHashSet<_> = self.defining_modules(construct, name).into_iter().collect();
        owners.insert(module);
        self.module_registry
            .any_sees_several(construct, name, &owners)
    }

    /// Refuse to define `name` in `module` if its imports or exports conflict.
    pub(crate) fn check_definition(
        &self,
        construct: &str,
        module: ModuleId,
        name: &str,
        span: &Span,
    ) -> Result<(), LoadError> {
        if self.definition_conflicts(construct, module, name) {
            return Err(Self::compile_error_at(
                span,
                &format!(
                    "[CSTRCPSR3] Cannot define {construct} {name} because of an import/export conflict."
                ),
            ));
        }
        // A deffunction and a defgeneric of one name conflict only in the module
        // that would see both, and only if the imported one is already there.
        let (code, imported) = match construct {
            "deffunction" => ("DFFNXPSR5", "defgeneric"),
            "defgeneric" => ("GENRCPSR4", "deffunction"),
            _ => return Ok(()),
        };
        let owners = self.defining_modules(imported, name);
        let mut visible = owners.into_iter().filter(|owner| {
            self.module_registry
                .is_construct_visible(module, *owner, imported, name)
        });
        let (Some(owner), None) = (visible.next(), visible.next()) else {
            return Ok(());
        };
        if owner == module {
            return Ok(());
        }
        let owner = self.module_registry.module_name(owner).unwrap_or("?");
        let label = if imported == "defgeneric" {
            "Defgeneric"
        } else {
            "Deffunction"
        };
        Err(Self::compile_error_at(
            span,
            &format!(
                "[{code}] {label} {name} imported from module {owner} conflicts with this {construct}."
            ),
        ))
    }

    /// Check the name of a construct form for the current module, before the
    /// rest of it is read. A defglobal checks each of its variables in turn.
    pub(crate) fn check_construct_name(&self, form: &[SExpr]) -> Result<(), LoadError> {
        let [keyword, name, ..] = form else {
            return Ok(());
        };
        let construct = match keyword.as_symbol() {
            Some("defmethod") => "defgeneric",
            Some(construct @ ("deftemplate" | "deffunction" | "defgeneric")) => construct,
            _ => return Ok(()),
        };
        let Some(raw) = name.as_symbol() else {
            return Ok(());
        };
        let module = self.module_registry.current_module();
        self.check_definition(
            construct,
            module,
            Self::template_ref_parts(raw).1,
            &name.span(),
        )
    }

    /// Whether `module` defines `name`, a construct of this kind, or imports it.
    /// A function or method that waits for another function counts as defined.
    fn finds_construct(
        &self,
        module: ModuleId,
        construct: &str,
        name: &str,
        forward: &ForwardReferences<'_>,
    ) -> bool {
        if construct == "defclass" {
            return is_system_class(name);
        }
        self.defining_modules(construct, name)
            .into_iter()
            .chain(forward.modules_awaiting(construct, name))
            .any(|owner| {
                self.module_registry
                    .is_construct_visible(module, owner, construct, name)
            })
    }

    /// Refuse a defmodule that imports what is not there, or whose imports reach
    /// two definitions of one name.
    pub(crate) fn check_imports(
        &mut self,
        module: &ModuleConstruct,
        forward: &ForwardReferences<'_>,
    ) -> Result<(), LoadError> {
        // Only MAIN can exist already. CLIPS reads its new lists into the module
        // itself, so that it can import what it has exported by then.
        let existing = self.module_registry.get_by_name(&module.name);
        let previous = existing
            .and_then(|id| self.module_registry.get_mut(id))
            .map(|main| (take(&mut main.exports), take(&mut main.imports)));
        let result = self
            .check_each_import(module, existing, forward)
            .and_then(|()| self.check_import_conflicts(module, existing));
        if let (Err(_), Some(previous)) = (&result, previous) {
            if let Some(main) = existing.and_then(|id| self.module_registry.get_mut(id)) {
                (main.exports, main.imports) = previous;
            }
        }
        result
    }

    /// Check each import in turn. If the module exists, first add the import and
    /// the exports before it to the module.
    fn check_each_import(
        &mut self,
        module: &ModuleConstruct,
        existing: Option<ModuleId>,
        forward: &ForwardReferences<'_>,
    ) -> Result<(), LoadError> {
        let mut exports = module.exports.iter().zip(&module.export_spans).peekable();
        for import in &module.imports {
            if let Some(main) = existing.and_then(|id| self.module_registry.get_mut(id)) {
                let start = import.span.start.offset;
                while let Some((export, _)) =
                    exports.next_if(|(_, export)| export.start.offset < start)
                {
                    main.exports.push(export.clone());
                }
                main.imports.push(import.clone());
            }
            self.module_registry
                .validate_import(import, |module, construct, name| {
                    self.finds_construct(module, construct, name, forward)
                })
                .map_err(|message| Self::compile_error_at(&import.span, &message))?;
        }
        Ok(())
    }

    fn check_import_conflicts(
        &self,
        module: &ModuleConstruct,
        importer: Option<ModuleId>,
    ) -> Result<(), LoadError> {
        let reached = self
            .module_registry
            .reachable_modules(importer, &module.imports);
        if reached.len() < 2 {
            return Ok(());
        }
        let mut owners: HashMap<(usize, &str), Vec<ModuleId>> = HashMap::new();
        for &owner in &reached {
            let functions = self.functions.functions.get(&owner);
            let generics = self.generics.generics.get(&owner);
            let globals = self.globals.values.get(&owner);
            let globals = globals.into_iter().flat_map(HashMap::keys);
            let names = globals
                .map(|name| (1, &**name))
                .chain(
                    functions
                        .into_iter()
                        .flat_map(HashMap::keys)
                        .map(|name| (2, &**name)),
                )
                .chain(
                    generics
                        .into_iter()
                        .flat_map(HashMap::keys)
                        .map(|name| (3, &**name)),
                );
            for name in names {
                owners.entry(name).or_default().push(owner);
            }
        }
        for (owner, name) in &self.template_declarations {
            if reached.contains(owner) {
                owners.entry((0, name)).or_default().push(*owner);
            }
        }
        let conflict = owners
            .iter()
            .filter(|((kind, name), owners)| {
                owners.len() > 1
                    && self.module_registry.sees_several(
                        importer,
                        &module.imports,
                        IMPORTABLE[*kind],
                        name,
                        &owners.iter().copied().collect(),
                    )
            })
            .map(|((kind, name), owners)| (owners.iter().map(|owner| owner.0).min(), *kind, *name))
            .min();
        let Some((_, kind, name)) = conflict else {
            return Ok(());
        };
        Err(Self::compile_error_at(
            &module.span,
            &format!(
                "[CSTRCPSR3] Cannot define defmodule {} because of an import/export conflict caused by the {} {name}.",
                module.name, IMPORTABLE[kind]
            ),
        ))
    }
}
