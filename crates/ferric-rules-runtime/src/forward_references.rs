//! Calls to functions that the same load defines later.
//!
//! CLIPS 6.30 rejects a construct that calls a function the source has not
//! defined yet. Ferric extends it: a deffunction, defmethod or defrule that is
//! rejected while a callable it lacks is still to come is set aside, and
//! defined right after the form that supplies the callable, as if it had been
//! written there. Anything evaluated during the load (assertions, deffacts,
//! initializers, defaults, salience) gets no such treatment.
//!
//! This module is the whole extension. To remove it, replace the loader's
//! `define_or_defer` calls with `define_calling_construct` and drop its
//! `start_form` and `resume_deferred` calls.

use std::collections::HashMap;

use ferric_rules_parser::SExpr;

use crate::engine::Engine;
use crate::loader::{
    CallableDefinition, CallingConstruct, DeclaredCallable, LoadError, SourceLoad,
};
use crate::modules::ModuleId;

struct Deferred {
    /// Index of the top-level form that wrote the construct.
    form: usize,
    module: ModuleId,
    construct: CallingConstruct,
}

impl Deferred {
    fn callable(&self) -> Option<&CallableDefinition> {
        match &self.construct {
            CallingConstruct::Callable(callable) => Some(callable),
            CallingConstruct::Rule(_) => None,
        }
    }

    fn defines(&self, name: &str) -> bool {
        self.callable()
            .is_some_and(|callable| Engine::template_ref_parts(callable.name()).1 == name)
    }
}

pub(crate) struct ForwardReferences<'a> {
    /// The last form that defines each callable name, without its module.
    definitions: HashMap<&'a str, usize>,
    /// Index of the top-level form being loaded.
    form: usize,
    /// Constructs set aside, by the later-defined name they wait for. One that
    /// lacks another deferred callable waits for the same name as that one.
    waiting: HashMap<String, Vec<Deferred>>,
    /// The name the current form was set aside for, if it was.
    deferred_to: Option<String>,
}

/// The local name a deffunction, defgeneric or defmethod form defines.
fn defined_callable(form: &SExpr) -> Option<&str> {
    let [keyword, name, ..] = form.as_list()? else {
        return None;
    };
    if !matches!(
        keyword.as_symbol()?,
        "deffunction" | "defgeneric" | "defmethod"
    ) {
        return None;
    }
    Some(Engine::template_ref_parts(name.as_symbol()?).1)
}

impl<'a> ForwardReferences<'a> {
    pub(crate) fn new(forms: &'a [SExpr]) -> Self {
        Self {
            definitions: forms
                .iter()
                .enumerate()
                .filter_map(|(index, form)| Some((defined_callable(form)?, index)))
                .collect(),
            form: 0,
            waiting: HashMap::new(),
            deferred_to: None,
        }
    }

    pub(crate) fn start_form(&mut self, index: usize) {
        self.form = index;
        self.deferred_to = None;
    }

    /// The later-defined name that a caller of `name` has to wait for: `name`
    /// itself or, when its definition is waiting too, what that one waits for.
    fn awaited(&self, name: &str) -> Option<(usize, &str)> {
        let later = self
            .definitions
            .get_key_value(name)
            .filter(|(_, form)| **form > self.form)
            .map(|(name, form)| (*form, *name));
        later.or_else(|| {
            self.waiting
                .iter()
                .filter(|(_, deferred)| deferred.iter().any(|deferred| deferred.defines(name)))
                .map(|(awaited, _)| (self.definitions[awaited.as_str()], awaited.as_str()))
                .min()
        })
    }

    /// Take the constructs that `name`, defined by the current form, releases.
    fn take_released(&mut self, name: &str) -> Vec<Deferred> {
        let mut released = self.waiting.remove(name).unwrap_or_default();
        match self.deferred_to.take() {
            // The form itself was set aside, so its callers wait with it.
            Some(awaited) if awaited != name => {
                let waiting = self.waiting.entry(awaited).or_default();
                if waiting.len() < released.len() {
                    std::mem::swap(waiting, &mut released);
                }
                waiting.append(&mut released);
            }
            _ => released.sort_by_key(|deferred| deferred.form),
        }
        released
    }
}

impl Engine {
    /// Define `construct`, or set it aside if a callable it lacks is still to
    /// come.
    pub(crate) fn define_or_defer(
        &mut self,
        construct: CallingConstruct,
        module: ModuleId,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let form = load.forward.form;
        self.define_deferred(
            Deferred {
                form,
                module,
                construct,
            },
            load,
        )
    }

    fn define_deferred(
        &mut self,
        deferred: Deferred,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let budget = load.expansion_budget;
        let defined = self.define_calling_construct(&deferred.construct, deferred.module, load);
        defined.or_else(|error| {
            self.set_aside(deferred, &mut load.forward)
                // Its conditions are charged when it is defined.
                .map(|()| load.expansion_budget = budget)
                .ok_or(error)
        })
    }

    /// Keep a rejected construct if a callable it lacks is still to come.
    fn set_aside(&self, deferred: Deferred, forward: &mut ForwardReferences<'_>) -> Option<()> {
        let (_, awaited) = self
            .undeclared_callables(&deferred.construct, deferred.module)
            .iter()
            .filter_map(|name| forward.awaited(Self::template_ref_parts(name).1))
            .max()?;
        let awaited = awaited.to_owned();
        if deferred.form == forward.form {
            forward.deferred_to = Some(awaited.clone());
        }
        forward.waiting.entry(awaited).or_default().push(deferred);
        Some(())
    }

    /// Define the constructs that waited for the callable `form` defines.
    pub(crate) fn resume_deferred(&mut self, form: &SExpr, load: &mut SourceLoad<'_>) {
        let Some(name) = defined_callable(form) else {
            return;
        };
        let released = load.forward.take_released(name);
        if released.is_empty() {
            return;
        }

        // The callables may call each other. Declare them all, then withdraw
        // those that still lack a callee until the rest agree. Callees mostly
        // follow their callers, so checking backwards settles a chain of
        // rejections in one pass.
        let mut declared: Vec<_> = released
            .iter()
            .map(|deferred| {
                self.declare_callable(deferred.callable()?, deferred.module)
                    .ok()
            })
            .collect();
        let mut withdrawn = Vec::new();
        loop {
            let settled = withdrawn.len();
            for index in (0..released.len()).rev() {
                let Some(callable) = released[index].callable() else {
                    continue;
                };
                if declared[index].is_none() {
                    continue;
                }
                if let Err(error) = self.validate_callable(callable, released[index].module) {
                    self.withdraw_released(&released, &mut declared, index);
                    withdrawn.push((index, error));
                }
            }
            if withdrawn.len() == settled {
                break;
            }
        }

        let mut released: Vec<_> = released.into_iter().map(Some).collect();
        let withdrawn: Vec<_> = withdrawn
            .into_iter()
            .filter_map(|(index, error)| Some((released[index].take()?, error)))
            .collect();
        let (callables, rules): (Vec<_>, Vec<_>) = released
            .into_iter()
            .flatten()
            .partition(|deferred| deferred.callable().is_some());
        for deferred in callables {
            self.resume_one(deferred, None, load);
        }
        // A callable was withdrawn before the callers that lacked it, so they
        // find it set aside again.
        for (deferred, error) in withdrawn {
            self.resume_one(deferred, Some(error), load);
        }
        for deferred in rules {
            self.resume_one(deferred, None, load);
        }
    }

    /// Define a released construct unless it is already known to be rejected.
    /// A rejected one is set aside again or reported.
    fn resume_one(
        &mut self,
        deferred: Deferred,
        rejection: Option<LoadError>,
        load: &mut SourceLoad<'_>,
    ) {
        let (form, module) = (deferred.form, deferred.module);
        let outcome = match rejection {
            None => self.define_deferred(deferred, load),
            Some(error) => self.set_aside(deferred, &mut load.forward).ok_or(error),
        };
        if let Err(error) = outcome {
            self.reject_construct(&load.forms[form], module, error, load);
        }
    }

    /// Withdraw one provisional declaration. A later one of the same name
    /// keeps the name declared and takes over what has to be restored.
    fn withdraw_released(
        &mut self,
        released: &[Deferred],
        declared: &mut [Option<DeclaredCallable>],
        index: usize,
    ) {
        let (module, Some(callable)) = (released[index].module, released[index].callable()) else {
            return;
        };
        let Some(declaration) = declared[index].take() else {
            return;
        };
        let successor = (index + 1..released.len()).find(|&other| {
            declared[other].is_some()
                && released[other].module == module
                && released[other]
                    .callable()
                    .is_some_and(|other| other.name() == callable.name())
        });
        match successor {
            Some(other) => declared[other] = Some(declaration),
            None => self.withdraw_callable(callable, module, declaration),
        }
    }
}
