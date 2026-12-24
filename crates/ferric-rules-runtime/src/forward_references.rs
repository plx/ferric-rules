//! Calls to functions that the same load defines later.
//!
//! CLIPS 6.30 rejects a construct that calls a function the source has not
//! defined yet. Ferric extends it: a deffunction, defmethod or defrule that is
//! rejected while a callable it lacks is still to come is set aside, and
//! defined right after the form that supplies the callable, as if it had been
//! written there. Until then the engine is as CLIPS leaves it after rejecting
//! the construct, and a later definition of the same deffunction, defrule or
//! method stands: the construct that waited no longer takes effect. Anything
//! evaluated during the load (assertions, deffacts, initializers, defaults,
//! salience) gets no such treatment.
//!
//! This module is the whole extension. To remove it, replace the loader's
//! `define_or_defer` calls with `define_calling_construct`, drop its
//! `start_form`, `redefine_function`, `noting_builds` and `resume_deferred`
//! calls, and drop `Engine::built`.

use std::collections::HashMap;

use ferric_rules_parser::SExpr;

use crate::engine::Engine;
use crate::loader::{
    deffunction_header, CallableDefinition, CallingConstruct, DeclaredCallable, LoadError,
    SourceLoad,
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

    /// The local name a waiting callable will have.
    fn name(&self) -> Option<&str> {
        self.callable().map(CallableDefinition::name)
    }

    /// What this construct replaces, or has replaced once it is defined.
    fn replaceable(&self, engine: &Engine) -> Option<Replaceable> {
        let (keyword, name) = match &self.construct {
            CallingConstruct::Callable(CallableDefinition::Function(function)) => {
                ("deffunction", &function.name)
            }
            CallingConstruct::Rule(rule) => ("defrule", &rule.name),
            CallingConstruct::Callable(CallableDefinition::Method(method)) => {
                let index = engine.method_to_replace(method, self.module)?;
                let name = format!("{} {index}", method.name);
                return Some(("defmethod", self.module, name));
            }
        };
        let name = Engine::template_ref_parts(name).1.to_owned();
        Some((keyword, self.module, name))
    }
}

/// A deffunction, defrule or method, by keyword, module and local name. A
/// method's name is that of its generic and its index.
pub(crate) type Replaceable = (&'static str, ModuleId, String);

pub(crate) struct ForwardReferences<'a> {
    /// The forms that define each callable name, without its module, in order.
    definitions: HashMap<&'a str, Vec<usize>>,
    /// Index of the top-level form being loaded.
    form: usize,
    /// Constructs set aside, by the form after which to try them again: the
    /// first that might supply what they lack. If they wait for each other and
    /// one of them is redefined, it can be a later form than necessary.
    waiting: HashMap<usize, Vec<Deferred>>,
    /// Where the constructs waiting for a form went when it was set aside.
    moved: HashMap<usize, usize>,
    /// The forms that waiting callables of each name wait for. An entry can be
    /// out of date: `moved` leads on from it, and `waiting` tells if it holds.
    expected: HashMap<String, Vec<usize>>,
    /// Whether the current form was set aside until a later one.
    set_aside: bool,
    /// The last form so far that defined each function, rule or method, noted
    /// only while constructs wait. A construct set aside before that form is
    /// outdated. As in CLIPS, a deffunction takes its name over even if its body
    /// is then rejected; the others do once they are defined.
    replaced_by: HashMap<Replaceable, usize>,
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
        let mut definitions: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, form) in forms.iter().enumerate() {
            if let Some(name) = defined_callable(form) {
                definitions.entry(name).or_default().push(index);
            }
        }
        Self {
            definitions,
            form: 0,
            waiting: HashMap::new(),
            moved: HashMap::new(),
            expected: HashMap::new(),
            set_aside: false,
            replaced_by: HashMap::new(),
        }
    }

    /// The modules in which a waiting deffunction or defmethod will define `name`,
    /// a deffunction or defgeneric.
    pub(crate) fn modules_awaiting<'s>(
        &'s self,
        construct: &'s str,
        name: &'s str,
    ) -> impl Iterator<Item = ModuleId> + 's {
        let defines = move |callable: &CallableDefinition| {
            let kind = match callable {
                CallableDefinition::Function(_) => "deffunction",
                CallableDefinition::Method(_) => "defgeneric",
            };
            kind == construct && Engine::template_ref_parts(callable.name()).1 == name
        };
        self.waiting
            .values()
            .flatten()
            .filter(move |deferred| deferred.callable().is_some_and(defines))
            .map(|deferred| deferred.module)
    }

    pub(crate) fn start_form(&mut self, index: usize) {
        self.form = index;
        self.set_aside = false;
    }

    fn is_outdated(&self, deferred: &Deferred, engine: &Engine) -> bool {
        !self.replaced_by.is_empty()
            && deferred
                .replaceable(engine)
                .and_then(|key| self.replaced_by.get(&key))
                .is_some_and(|form| *form > deferred.form)
    }

    /// The next form that defines `name`.
    fn next_definition(&self, name: &str) -> Option<usize> {
        let forms = self.definitions.get(name)?;
        let next = forms.partition_point(|form| *form <= self.form);
        forms.get(next).copied()
    }

    /// The first form that might supply `name`: the next one that defines it
    /// or, if a definition is waiting, the form which that one waits for.
    fn awaited(&mut self, name: &str) -> Option<usize> {
        let mut expected = self.expected.remove(name).unwrap_or_default();
        for form in &mut expected {
            *form = self.follow_moves(*form);
        }
        expected.retain(|form| self.waiting.contains_key(form));
        expected.sort_unstable();
        expected.dedup();
        let first = expected.first().copied();
        if first.is_some() {
            self.expected.insert(name.to_owned(), expected);
        }
        self.next_definition(name).into_iter().chain(first).min()
    }

    /// Where the constructs that waited for `form` are now.
    fn follow_moves(&mut self, form: usize) -> usize {
        let mut current = form;
        while let Some(next) = self.moved.get(&current) {
            current = *next;
        }
        let mut passed = form;
        while passed != current {
            passed = self.moved.insert(passed, current).unwrap_or(current);
        }
        current
    }

    fn wait(&mut self, deferred: Deferred, awaited: usize) {
        if let Some(name) = deferred.name() {
            let expected = self.expected.entry(name.to_owned()).or_default();
            expected.push(awaited);
        }
        self.waiting.entry(awaited).or_default().push(deferred);
    }

    /// Take the constructs to try after the current form, which defines `name`.
    fn take_released(&mut self, name: &str) -> Vec<Deferred> {
        let Some(mut released) = self.waiting.remove(&self.form) else {
            return Vec::new();
        };
        // If the form itself was set aside, its callers wait with it, or for the
        // next definition of the name if that comes first.
        let awaited = self.set_aside.then(|| self.awaited(name)).flatten();
        if let Some(awaited) = awaited {
            self.moved.insert(self.form, awaited);
            let waiting = self.waiting.entry(awaited).or_default();
            if waiting.len() < released.len() {
                std::mem::swap(waiting, &mut released);
            }
            waiting.append(&mut released);
        }
        released.sort_by_key(|deferred| deferred.form);
        released
    }
}

impl Engine {
    /// Whether anything waits, in this load or in the one whose assertion runs
    /// this one through `build`.
    fn constructs_wait(&self, load: &SourceLoad<'_>) -> bool {
        self.built.is_some() || !load.forward.waiting.is_empty()
    }

    fn note_replacement(&mut self, name: Replaceable, form: usize, load: &mut SourceLoad<'_>) {
        if let Some(built) = &mut self.built {
            built.push(name.clone());
        }
        load.forward.replaced_by.insert(name, form);
    }

    /// Note that the current form, written in `module`, redefines a function.
    pub(crate) fn redefine_function(
        &mut self,
        form: &SExpr,
        module: ModuleId,
        load: &mut SourceLoad<'_>,
    ) {
        if self.constructs_wait(load) {
            if let Some(function) = deffunction_header(form) {
                let name = ("deffunction", module, function.name);
                self.note_replacement(name, load.forward.form, load);
            }
        }
    }

    /// Run a top-level assertion, which can `build` a deffunction or defrule.
    pub(crate) fn noting_builds<T>(
        &mut self,
        load: &mut SourceLoad<'_>,
        assert: impl FnOnce(&mut Self, &mut SourceLoad<'_>) -> T,
    ) -> T {
        self.built = self.constructs_wait(load).then(Vec::new);
        let outcome = assert(self, load);
        for name in self.built.take().into_iter().flatten() {
            load.forward.replaced_by.insert(name, load.forward.form);
        }
        outcome
    }

    /// Define `construct`, or set it aside if a callable it lacks is still to
    /// come. The relations it names are declared, after the first `declared`
    /// declarations.
    pub(crate) fn define_or_defer(
        &mut self,
        construct: CallingConstruct,
        module: ModuleId,
        declared: usize,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let form = load.forward.form;
        self.define_deferred(
            Deferred {
                form,
                module,
                construct,
            },
            declared,
            load,
        )
    }

    fn define_deferred(
        &mut self,
        deferred: Deferred,
        declared: usize,
        load: &mut SourceLoad<'_>,
    ) -> Result<(), LoadError> {
        let budget = load.expansion_budget;
        match self.define_calling_construct(&deferred.construct, deferred.module, load) {
            Ok(()) => {
                if self.constructs_wait(load) {
                    if let Some(name) = deferred.replaceable(self) {
                        self.note_replacement(name, deferred.form, load);
                    }
                }
                Ok(())
            }
            Err(error) => {
                self.forget_unread(deferred.construct.source(), deferred.module, declared);
                self.set_aside(deferred, &mut load.forward).ok_or(error)?;
                // Its conditions are charged when it is defined.
                load.expansion_budget = budget;
                Ok(())
            }
        }
    }

    /// Keep a rejected construct if a callable it lacks is still to come.
    fn set_aside(&mut self, deferred: Deferred, forward: &mut ForwardReferences<'_>) -> Option<()> {
        let awaited = self
            .undeclared_callables(&deferred.construct, deferred.module)
            .iter()
            .filter_map(|name| forward.awaited(Self::template_ref_parts(name).1))
            .max()?;
        if deferred.form == forward.form {
            forward.set_aside = awaited != forward.form;
            if let CallingConstruct::Callable(CallableDefinition::Function(function)) =
                &deferred.construct
            {
                self.drop_previous_function(deferred.module, function);
            }
        }
        forward.wait(deferred, awaited);
        Some(())
    }

    /// Define the constructs that waited for `form`, the current one.
    pub(crate) fn resume_deferred(&mut self, form: &SExpr, load: &mut SourceLoad<'_>) {
        let Some(name) = defined_callable(form) else {
            return;
        };
        let released = load.forward.take_released(name);
        if released.is_empty() {
            return;
        }
        let (outdated, released): (Vec<_>, Vec<_>) = released
            .into_iter()
            .partition(|deferred| load.forward.is_outdated(deferred, self));

        // The callables may call each other. Declare them all, then withdraw
        // those that still lack a callee until the rest agree. Callees mostly
        // follow their callers, so checking backwards settles a chain of
        // rejections in one pass. The relations they name are declared until
        // then as well, as if they had been written here.
        let relations = self.template_declarations.len();
        let mut withdrawn = Vec::new();
        let mut declared: Vec<_> = Vec::with_capacity(released.len());
        for (index, deferred) in released.iter().enumerate() {
            let Deferred {
                construct, module, ..
            } = deferred;
            declared.push(match self.declare_relations(construct.source(), *module) {
                Ok(()) => deferred
                    .callable()
                    .and_then(|callable| self.declare_callable(callable, *module).ok()),
                // One can have become a conflict in the meantime.
                Err(error) => {
                    withdrawn.push((index, error));
                    None
                }
            });
        }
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
        self.withdraw_declarations(relations);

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
        // These no longer take effect, but still have to be valid.
        for deferred in outdated {
            let relations = self.template_declarations.len();
            let _ = self.declare_relations(deferred.construct.source(), deferred.module);
            let checked = match &deferred.construct {
                CallingConstruct::Callable(callable) => {
                    self.validate_callable(callable, deferred.module)
                }
                CallingConstruct::Rule(rule) => {
                    self.validate_rule_action_callables(rule, deferred.module)
                }
            };
            self.withdraw_declarations(relations);
            if let Err(error) = checked {
                self.resume_one(deferred, Some(error), load);
            }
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
        let outcome = match rejection {
            None => {
                let declared = self.template_declarations.len();
                let source = deferred.construct.source();
                self.reading(source, deferred.module, |_| Ok(()))
                    .and_then(|()| self.define_deferred(deferred, declared, load))
            }
            Some(error) => self.set_aside(deferred, &mut load.forward).ok_or(error),
        };
        // The previous function was dropped when this one was set aside.
        load.errors.extend(outcome.err());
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
