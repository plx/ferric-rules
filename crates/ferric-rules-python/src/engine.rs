//! Python Engine wrapper.
//!
//! An engine may be called from any Python thread. Native work is serialized by
//! its ownership mutex; waiting for that mutex never holds the GIL. Long native
//! phases acquire and release the mutex entirely while detached from Python.

use std::cell::RefCell;
use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyInt, PyList, PyTuple};

use ferric_rules_runtime::config::EngineConfig;
use ferric_rules_runtime::execution::RunLimit;
use ferric_rules_runtime::FactHandle;
use ferric_rules_runtime::{
    Engine, EngineError, HaltReason as NativeHaltReason, RunResult as NativeRunResult,
};

use crate::config::{Encoding, Strategy};
use crate::error::{
    engine_error_to_pyerr, init_error_to_pyerr, load_errors_to_pyerr, FerricRuntimeError,
};
use crate::fact::{fact_to_python, Fact};
use crate::result::{FiredRule, RunResult};
use crate::value::{value_to_python, PythonValueBudget};

/// Global counter for assigning unique engine IDs.
static NEXT_ENGINE_ID: AtomicU64 = AtomicU64::new(1);

/// Maximum native rule firings between external cancellation checks.
const RUN_CANCEL_CHUNK_SIZE: usize = 64;

/// Live engine instance count (testing instrumentation only).
#[cfg(feature = "testing")]
static ENGINE_INSTANCE_COUNT: AtomicU64 = AtomicU64::new(0);

/// Owned native state and optional destruction accounting. Transferability
/// comes from Engine's fields; this wrapper requires no unsafe trait assertion.
struct OwnedEngine {
    // Rust drops struct fields in declaration order. Keep the native engine
    // before the testing guard so the live count changes only after Engine's
    // destructor has completed.
    engine: Engine,
    #[cfg(feature = "testing")]
    _instance_count: EngineInstanceCount,
}

#[cfg(feature = "testing")]
struct EngineInstanceCount;

#[cfg(feature = "testing")]
impl EngineInstanceCount {
    fn new() -> Self {
        ENGINE_INSTANCE_COUNT.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

#[cfg(feature = "testing")]
impl Drop for EngineInstanceCount {
    fn drop(&mut self) {
        ENGINE_INSTANCE_COUNT.fetch_sub(1, Ordering::Relaxed);
    }
}

impl OwnedEngine {
    fn new(engine: Engine) -> Self {
        Self {
            engine,
            #[cfg(feature = "testing")]
            _instance_count: EngineInstanceCount::new(),
        }
    }

    fn get_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }
}

thread_local! {
    // Python conversion can run user code while the reservation is held: an
    // unsupported-value error formats the type's `__name__`, which may be a str
    // subclass with `__str__`. Reject same-engine reentry on this native thread
    // instead of waiting for our own reservation.
    static ACTIVE_ENGINES: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
}

struct EngineOperationGuard(u64);

impl EngineOperationGuard {
    fn enter(engine_id: u64) -> PyResult<Self> {
        let inserted = ACTIVE_ENGINES.with(|active| active.borrow_mut().insert(engine_id));
        if inserted {
            Ok(Self(engine_id))
        } else {
            Err(Self::error())
        }
    }

    fn check(engine_id: u64) -> PyResult<()> {
        if ACTIVE_ENGINES.with(|active| active.borrow().contains(&engine_id)) {
            Err(Self::error())
        } else {
            Ok(())
        }
    }

    fn error() -> PyErr {
        FerricRuntimeError::new_err("reentrant access to the same engine is not supported")
    }
}

impl Drop for EngineOperationGuard {
    fn drop(&mut self) {
        ACTIVE_ENGINES.with(|active| {
            active.borrow_mut().remove(&self.0);
        });
    }
}

/// A per-run cancellation token published only while a run is active.
#[derive(Default)]
struct ActiveRunControl {
    active: Mutex<Option<Arc<AtomicBool>>>,
}

impl ActiveRunControl {
    fn publish<'a>(&'a self, closing: &AtomicBool) -> ActiveRunGuard<'a> {
        let token = Arc::new(AtomicBool::new(false));
        let mut active = lock_unpoisoned(&self.active);
        *active = Some(Arc::clone(&token));

        // Close stores `closing` before taking this mutex. Publishing under
        // the same mutex and then rechecking closes the opposite race: either
        // close observes this token or the run observes closing.
        if closing.load(Ordering::Acquire) {
            token.store(true, Ordering::Release);
        }
        drop(active);

        ActiveRunGuard {
            control: self,
            token,
        }
    }

    fn cancel_active(&self) {
        if let Some(token) = lock_unpoisoned(&self.active).as_ref() {
            token.store(true, Ordering::Release);
        }
    }
}

struct ActiveRunGuard<'a> {
    control: &'a ActiveRunControl,
    token: Arc<AtomicBool>,
}

impl ActiveRunGuard<'_> {
    fn token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.token)
    }
}

impl Drop for ActiveRunGuard<'_> {
    fn drop(&mut self) {
        let mut active = lock_unpoisoned(&self.control.active);
        if active
            .as_ref()
            .is_some_and(|token| Arc::ptr_eq(token, &self.token))
        {
            active.take();
        }
    }
}

#[cfg(feature = "serde")]
use ferric_rules_runtime::SnapshotFileError;

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Read a limit that must be an integer between `minimum` and 4294967295.
fn limit_argument(name: &str, value: &Bound<'_, PyAny>, minimum: u32) -> PyResult<u32> {
    if value.is_instance_of::<PyBool>() || !value.is_instance_of::<PyInt>() {
        return Err(pyo3::exceptions::PyTypeError::new_err(format!(
            "{name} must be an integer between {minimum} and 4294967295"
        )));
    }
    value
        .extract::<u32>()
        .ok()
        .filter(|limit| *limit >= minimum)
        .ok_or_else(|| {
            pyo3::exceptions::PyValueError::new_err(format!(
                "{name} must be between {minimum} and 4294967295"
            ))
        })
}

/// Build an `EngineConfig` from optional Python args.
fn make_config(
    strategy: Option<Strategy>,
    encoding: Option<Encoding>,
    max_call_depth: Option<&Bound<'_, PyAny>>,
    max_partial_matches: Option<&Bound<'_, PyAny>>,
    max_split_attempts: Option<&Bound<'_, PyAny>>,
) -> PyResult<EngineConfig> {
    let mut config = EngineConfig::default();
    if let Some(s) = strategy {
        config.strategy = s.into();
    }
    if let Some(e) = encoding {
        config.string_encoding = e.into();
    }
    if let Some(value) = max_call_depth {
        config.max_call_depth = limit_argument("max_call_depth", value, 0)? as usize;
    }
    if let Some(value) = max_partial_matches {
        let limit = limit_argument("max_partial_matches", value, 1)?;
        config.max_partial_matches = NonZeroUsize::new(limit as usize);
    }
    if let Some(value) = max_split_attempts {
        let limit = limit_argument("max_split_attempts", value, 1)?;
        config.max_split_attempts = NonZeroUsize::new(limit as usize);
    }
    Ok(config)
}

/// Run one logical run in chunks, polling `stop_requested` before each of them.
fn run_with_external_cancel(
    engine: &mut Engine,
    limit: RunLimit,
    stop_requested: impl Fn() -> bool,
) -> Result<NativeRunResult, EngineError> {
    // Every accepted logical run enters the native fresh-run path exactly
    // once, even when its limit is zero or external control is already set.
    // Count(0) fires nothing while clearing prior halt and diagnostic state.
    let entry_result = engine.run(RunLimit::Count(0))?;
    let mut total = 0usize;
    let mut ran_positive_chunk = false;
    let mut remaining = match limit {
        RunLimit::Unlimited => usize::MAX,
        RunLimit::Count(count) => count,
    };

    loop {
        // A completed caller limit fixes the result, including the native
        // result of a zero-limit run, so it wins over a late stop request and
        // over a `(halt)` in the last firing, as in one native run. Every other
        // binding uses the same precedence (a zero limit is unlimited in Go).
        if remaining == 0 {
            return if ran_positive_chunk {
                Ok(NativeRunResult {
                    rules_fired: total,
                    halt_reason: NativeHaltReason::LimitReached,
                })
            } else {
                Ok(entry_result)
            };
        }
        // Cancellation precedes every positive firing chunk. A terminal result
        // from an already-started chunk is handled below before control
        // reaches this check again.
        if stop_requested() {
            return Ok(NativeRunResult {
                rules_fired: total,
                halt_reason: NativeHaltReason::HaltRequested,
            });
        }

        let chunk = remaining.min(RUN_CANCEL_CHUNK_SIZE);
        ran_positive_chunk = true;
        let result = engine.continue_run(RunLimit::Count(chunk))?;
        total = total.saturating_add(result.rules_fired);
        remaining = remaining.saturating_sub(result.rules_fired);

        // Preserve every native terminal from the chunk which already
        // started. Only the LimitReached of an inner chunk needs repair: when
        // its last firing requested a rule-side halt and the caller's limit
        // allows more firings, the engine's flag ends the run here.
        if matches!(
            result.halt_reason,
            NativeHaltReason::AgendaEmpty
                | NativeHaltReason::HaltRequested
                | NativeHaltReason::ActionError
        ) {
            return Ok(NativeRunResult {
                rules_fired: total,
                halt_reason: result.halt_reason,
            });
        }
        if remaining > 0 && engine.is_halted() {
            return Ok(NativeRunResult {
                rules_fired: total,
                halt_reason: NativeHaltReason::HaltRequested,
            });
        }
    }
}

#[cfg(feature = "serde")]
fn snapshot_file_error_to_pyerr(error: SnapshotFileError) -> PyErr {
    match error {
        SnapshotFileError::Io(error) => pyo3::exceptions::PyIOError::new_err(error.to_string()),
        SnapshotFileError::Serialization(error) => {
            crate::error::FerricSerializationError::new_err(error.to_string())
        }
    }
}

/// The Ferric rules engine.
///
/// Operations from different threads are serialized. Waiting callers release
/// the GIL, and owned fact/value snapshots remain valid after the engine closes.
/// Calls that reenter the same engine during Python conversion are rejected.
#[pyclass(name = "Engine", module = "ferric")]
pub struct PyEngine {
    engine_id: u64,
    closing: AtomicBool,
    active_run: ActiveRunControl,
    engine: Mutex<Option<OwnedEngine>>,
}

impl PyEngine {
    fn from_engine(engine: Engine) -> Self {
        Self::from_owned_engine(OwnedEngine::new(engine))
    }

    fn from_owned_engine(engine: OwnedEngine) -> Self {
        Self {
            engine_id: NEXT_ENGINE_ID.fetch_add(1, Ordering::Relaxed),
            closing: AtomicBool::new(false),
            active_run: ActiveRunControl::default(),
            engine: Mutex::new(Some(engine)),
        }
    }

    fn closed_error() -> PyErr {
        FerricRuntimeError::new_err("engine has been closed")
    }

    /// Short operations may build Python values while holding the reservation.
    /// Acquire it without ever blocking an attached Python thread: if busy,
    /// detach, wait for availability, drop that temporary guard, and retry.
    /// No `MutexGuard` or Python-bound value crosses the detached closure.
    fn with_engine<F, R>(&self, f: F) -> PyResult<R>
    where
        F: FnOnce(&mut Engine) -> PyResult<R>,
    {
        Python::attach(|py| {
            EngineOperationGuard::check(self.engine_id)?;
            let mut state = loop {
                if self.closing.load(Ordering::Acquire) {
                    return Err(Self::closed_error());
                }
                match self.engine.try_lock() {
                    Ok(state) => break state,
                    Err(TryLockError::Poisoned(error)) => break error.into_inner(),
                    Err(TryLockError::WouldBlock) => {
                        py.detach(|| drop(lock_unpoisoned(&self.engine)));
                    }
                }
            };
            let _operation = EngineOperationGuard::enter(self.engine_id)?;
            if self.closing.load(Ordering::Acquire) {
                return Err(Self::closed_error());
            }
            let engine = state.as_mut().ok_or_else(Self::closed_error)?;
            f(engine.get_mut())
        })
    }

    /// Both admission and release happen while detached, before reacquiring
    /// the GIL. This prevents a waiting Python reader from deadlocking a run.
    fn with_engine_allow_threads<F, R>(&self, py: Python<'_>, operation: F) -> PyResult<R>
    where
        F: FnOnce(&mut Engine) -> R + Send,
        R: Send,
    {
        EngineOperationGuard::check(self.engine_id)?;
        py.detach(move || {
            let _operation = EngineOperationGuard::enter(self.engine_id)?;
            let mut state = lock_unpoisoned(&self.engine);
            if self.closing.load(Ordering::Acquire) {
                return Err(Self::closed_error());
            }
            let engine = state.as_mut().ok_or_else(Self::closed_error)?.get_mut();
            Ok(operation(engine))
        })
    }

    fn run_allow_threads(
        &self,
        py: Python<'_>,
        limit: RunLimit,
    ) -> PyResult<Result<NativeRunResult, EngineError>> {
        self.with_engine_allow_threads(py, |engine| {
            // Publish only after admission. Close's cancellation race is
            // closed by publish's recheck of the closing flag.
            let active_run = self.active_run.publish(&self.closing);
            let cancel = active_run.token();
            run_with_external_cancel(engine, limit, || {
                cancel.load(Ordering::Acquire) || self.closing.load(Ordering::Acquire)
            })
        })
    }

    fn begin_close(&self) {
        self.closing.store(true, Ordering::Release);
        self.active_run.cancel_active();
    }

    /// Destroy the engine exactly once while holding the state mutex so every
    /// concurrent close observes completion only after native destruction.
    fn destroy_engine(&self) {
        let mut state = lock_unpoisoned(&self.engine);
        let engine = state.take();
        drop(engine);
        drop(state);
    }
}

impl Drop for PyEngine {
    fn drop(&mut self) {
        self.begin_close();
        self.destroy_engine();
    }
}

#[pymethods]
impl PyEngine {
    /// Create a new engine.
    ///
    /// # Arguments
    ///
    /// * `strategy` -- Conflict resolution strategy (default: `Strategy.DEPTH`).
    /// * `encoding` -- String encoding mode (default: `Encoding.UTF8`).
    /// * `max_call_depth` -- Nested user-function calls (default: 64).
    /// * `max_partial_matches` -- Partial matches held at a time
    ///   (default: no limit).
    /// * `max_split_attempts` -- Lengths that one operation tries for the
    ///   multifields of patterns (default: no limit).
    #[new]
    #[pyo3(signature = (*, strategy=None, encoding=None, max_call_depth=None, max_partial_matches=None, max_split_attempts=None))]
    fn new(
        strategy: Option<Strategy>,
        encoding: Option<Encoding>,
        max_call_depth: Option<&Bound<'_, PyAny>>,
        max_partial_matches: Option<&Bound<'_, PyAny>>,
        max_split_attempts: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let config = make_config(
            strategy,
            encoding,
            max_call_depth,
            max_partial_matches,
            max_split_attempts,
        )?;
        Ok(Self::from_engine(Engine::new(config)))
    }

    /// Create an engine from CLIPS source, loading and resetting in one step.
    #[staticmethod]
    #[pyo3(signature = (source, *, strategy=None, encoding=None, max_call_depth=None, max_partial_matches=None, max_split_attempts=None))]
    fn from_source(
        py: Python<'_>,
        source: &str,
        strategy: Option<Strategy>,
        encoding: Option<Encoding>,
        max_call_depth: Option<&Bound<'_, PyAny>>,
        max_partial_matches: Option<&Bound<'_, PyAny>>,
        max_split_attempts: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let config = make_config(
            strategy,
            encoding,
            max_call_depth,
            max_partial_matches,
            max_split_attempts,
        )?;
        let source = source.to_owned();
        let engine =
            py.detach(move || Engine::with_rules_config(&source, config).map(OwnedEngine::new));
        engine
            .map(Self::from_owned_engine)
            .map_err(init_error_to_pyerr)
    }

    /// Maximum nested user-function calls. Zero disallows user-function calls.
    #[getter]
    fn max_call_depth(&self) -> PyResult<usize> {
        self.with_engine(|engine| Ok(engine.max_call_depth()))
    }

    /// Effective callable-depth ceiling, capped at 32 in every build profile.
    #[getter]
    fn effective_max_call_depth(&self) -> PyResult<usize> {
        self.with_engine(|engine| Ok(engine.effective_max_call_depth()))
    }

    /// Partial matches the engine holds at a time at most, or None.
    #[getter]
    fn max_partial_matches(&self) -> PyResult<Option<usize>> {
        self.with_engine(|engine| Ok(engine.max_partial_matches().map(NonZeroUsize::get)))
    }

    /// Attempts to split facts among multifields that one operation may make at
    /// most, or None.
    #[getter]
    fn max_split_attempts(&self) -> PyResult<Option<usize>> {
        self.with_engine(|engine| Ok(engine.max_split_attempts().map(NonZeroUsize::get)))
    }

    // -- Context manager --

    fn __enter__(slf: Py<Self>, py: Python<'_>) -> PyResult<Py<Self>> {
        slf.bind(py).borrow().with_engine(|_| Ok(()))?;
        Ok(slf)
    }

    #[pyo3(signature = (_exc_type=None, _exc_val=None, _exc_tb=None))]
    fn __exit__(
        &self,
        py: Python<'_>,
        _exc_type: Option<&Bound<'_, PyAny>>,
        _exc_val: Option<&Bound<'_, PyAny>>,
        _exc_tb: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<bool> {
        self.close(py)?;
        Ok(false) // don't suppress exceptions
    }

    /// Explicitly close and destroy this engine from any supported Python thread.
    ///
    /// Closing requests cancellation of an active run, releases the GIL while
    /// waiting for admitted native work, and returns after native destruction.
    /// After calling `close()`, later ordinary engine operations raise
    /// `FerricRuntimeError`; close and context-manager exit remain idempotent.
    fn close(&self, py: Python<'_>) -> PyResult<()> {
        EngineOperationGuard::check(self.engine_id)?;
        self.begin_close();
        py.detach(|| self.destroy_engine());
        Ok(())
    }

    // -- Loading --

    /// Load CLIPS source into the engine.
    fn load(&self, py: Python<'_>, source: &str) -> PyResult<()> {
        let source = source.to_owned();
        let result =
            self.with_engine_allow_threads(py, move |engine| engine.load_str(&source).map(|_| ()))?;
        result.map_err(load_errors_to_pyerr)
    }

    /// Load CLIPS source from a file path (str or os.PathLike).
    fn load_file(&self, py: Python<'_>, path: PathBuf) -> PyResult<()> {
        let result =
            self.with_engine_allow_threads(py, move |engine| engine.load_file(&path).map(|_| ()))?;
        result.map_err(load_errors_to_pyerr)
    }

    // -- Fact operations --

    /// Assert one or more facts from CLIPS syntax, e.g. `"(color red)"`.
    ///
    /// Returns a list of fact IDs for all asserted facts.
    ///
    /// # Example
    ///
    /// ```python
    /// ids = engine.assert_string("(color red) (color blue)")
    /// assert len(ids) == 2
    /// ```
    fn assert_string(&self, source: &str) -> PyResult<Vec<u64>> {
        self.with_engine(|engine| {
            let wrapped = format!("(assert {source})");
            let result = engine.load_str(&wrapped).map_err(load_errors_to_pyerr)?;
            if result.asserted_facts.is_empty() {
                return Err(crate::error::FerricError::new_err(
                    "assert_string did not produce any facts",
                ));
            }
            Ok(result
                .asserted_facts
                .iter()
                .map(|fid| fid.as_raw())
                .collect())
        })
    }

    /// Assert a structured ordered fact.
    ///
    /// Raises `FerricRuntimeError` for the name of a deftemplate that the module sees, and
    /// for a plain name of which the current module sees no relation while another module has
    /// one. Raises `FerricModuleNotFoundError` for an unknown module. `reset()` makes `MAIN`
    /// current.
    ///
    /// # Arguments
    ///
    /// * `relation` -- The relation of that name which the current module has or imports, or
    ///   a new one of the current module. `A::name` is the relation of module `A`.
    /// * `args` -- The field values.
    #[pyo3(signature = (relation, *args))]
    fn assert_fact(
        &self,
        py: Python<'_>,
        relation: &str,
        args: &Bound<'_, PyTuple>,
    ) -> PyResult<u64> {
        let _ = py;
        self.with_engine(|engine| {
            let mut budget = PythonValueBudget::default();
            let mut values = Vec::with_capacity(args.len());
            for item in args.iter() {
                values.push(budget.convert(&item, engine)?);
            }
            let fid = engine
                .assert_ordered(relation, values)
                .map_err(engine_error_to_pyerr)?;
            Ok(fid.as_raw())
        })
    }

    /// Assert a structured template fact.
    ///
    /// # Arguments
    ///
    /// * `template_name` -- The deftemplate name. `A::name` is the template of module `A`,
    ///   however it was declared. A plain name is the template that was declared with it, or
    ///   else the one that the current module sees (see `docs/host-api.md`).
    /// * `kwargs` -- Slot name/value pairs.
    ///
    /// # Example
    ///
    /// ```python
    /// engine.assert_template("person", name="Alice", age=30)
    /// ```
    #[pyo3(signature = (template_name, **kwargs))]
    fn assert_template(
        &self,
        template_name: &str,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<u64> {
        self.with_engine(|engine| {
            let (names, values) = match kwargs {
                Some(dict) => {
                    let mut budget = PythonValueBudget::default();
                    let mut names = Vec::with_capacity(dict.len());
                    let mut values = Vec::with_capacity(dict.len());
                    for (key, val) in dict.iter() {
                        let name: String = key.extract()?;
                        names.push(name);
                        values.push(budget.convert(&val, engine)?);
                    }
                    (names, values)
                }
                None => (Vec::new(), Vec::new()),
            };

            let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let fid = engine
                .assert_template(template_name, &name_refs, values)
                .map_err(engine_error_to_pyerr)?;
            Ok(fid.as_raw())
        })
    }

    /// Retract a fact by its ID.
    fn retract(&self, fact_id: u64) -> PyResult<()> {
        self.with_engine(|engine| {
            let fid = FactHandle::from_raw(fact_id);
            engine.retract(fid).map_err(engine_error_to_pyerr)
        })
    }

    /// Get a fact by its ID, or `None` if it does not exist.
    fn get_fact(&self, py: Python<'_>, fact_id: u64) -> PyResult<Option<Fact>> {
        let eid = self.engine_id;
        self.with_engine(|engine| {
            let fid = FactHandle::from_raw(fact_id);
            let fact = engine.get_fact(fid).map_err(engine_error_to_pyerr)?;
            match fact {
                Some(f) => Ok(Some(fact_to_python(py, fid, f, engine, eid)?)),
                None => Ok(None),
            }
        })
    }

    /// Return all facts currently in working memory.
    fn facts(&self, py: Python<'_>) -> PyResult<Vec<Fact>> {
        let eid = self.engine_id;
        self.with_engine(|engine| {
            let iter = engine.facts().map_err(engine_error_to_pyerr)?;
            let mut result = Vec::new();
            for (fid, fact) in iter {
                result.push(fact_to_python(py, fid, fact, engine, eid)?);
            }
            Ok(result)
        })
    }

    /// Find the ordered facts with a relation name in all modules, or for `A::name` in module
    /// `A`. The order is unspecified.
    fn find_facts(&self, py: Python<'_>, relation: &str) -> PyResult<Vec<Fact>> {
        let eid = self.engine_id;
        self.with_engine(|engine| {
            let facts = engine.find_facts(relation).map_err(engine_error_to_pyerr)?;
            let mut result = Vec::new();
            for (fid, fact) in facts {
                result.push(fact_to_python(py, fid, fact, engine, eid)?);
            }
            Ok(result)
        })
    }

    // -- Execution --

    /// Run the engine.
    ///
    /// # Arguments
    ///
    /// * `limit` -- Maximum number of rule firings (default: unlimited). A
    ///   completed limit takes precedence over a concurrent `halt()` or
    ///   `close()`, and over a rule's `(halt)` in the last firing.
    #[pyo3(signature = (*, limit=None))]
    fn run(&self, py: Python<'_>, limit: Option<usize>) -> PyResult<RunResult> {
        let run_limit = match limit {
            Some(count) => RunLimit::Count(count),
            None => RunLimit::Unlimited,
        };
        let result = self.run_allow_threads(py, run_limit)?;
        result.map(Into::into).map_err(engine_error_to_pyerr)
    }

    /// Fire a single rule activation. Returns `FiredRule` or `None`.
    fn step(&self) -> PyResult<Option<FiredRule>> {
        self.with_engine(|engine| {
            let result = engine.step().map_err(engine_error_to_pyerr)?;
            Ok(result.map(|fr| {
                let name = engine
                    .rule_name(fr.rule_id)
                    .unwrap_or("<unknown>")
                    .to_string();
                FiredRule { rule_name: name }
            }))
        })
    }

    /// Promptly request cancellation of the currently active run from any
    /// supported Python thread.
    ///
    /// This operation is idempotent and does not latch onto a future run when
    /// the engine is idle or already closed.
    fn halt(&self) {
        self.active_run.cancel_active();
    }

    /// Reset the engine: clear facts and re-assert deffacts.
    fn reset(&self) -> PyResult<()> {
        self.with_engine(|engine| engine.reset().map_err(engine_error_to_pyerr))
    }

    /// Clear the engine: remove all rules, facts, templates, etc.
    fn clear(&self) -> PyResult<()> {
        self.with_engine(|engine| {
            engine.clear();
            Ok(())
        })
    }

    // -- Properties --

    /// Number of user-visible facts.
    #[getter]
    fn fact_count(&self) -> PyResult<usize> {
        self.with_engine(|engine| Ok(engine.fact_count()))
    }

    /// Whether the engine is currently halted.
    #[getter]
    fn is_halted(&self) -> PyResult<bool> {
        self.with_engine(|engine| Ok(engine.is_halted()))
    }

    /// Number of pending activations on the agenda.
    #[getter]
    fn agenda_size(&self) -> PyResult<usize> {
        self.with_engine(|engine| Ok(engine.agenda_len()))
    }

    /// Name of the current module.
    #[getter]
    fn current_module(&self) -> PyResult<String> {
        self.with_engine(|engine| Ok(engine.current_module().to_owned()))
    }

    /// Top of the focus stack, or `None`.
    #[getter]
    fn focus(&self) -> PyResult<Option<String>> {
        self.with_engine(|engine| Ok(engine.get_focus().map(str::to_owned)))
    }

    /// Full focus stack as a list of module names (bottom to top).
    #[getter]
    fn focus_stack(&self) -> PyResult<Vec<String>> {
        self.with_engine(|engine| {
            Ok(engine
                .get_focus_stack()
                .into_iter()
                .map(String::from)
                .collect())
        })
    }

    /// Action evaluation diagnostics from the most recent run/step, and from the
    /// resets, loads, assertions and retractions since the one before it, which
    /// report only here that a condition could not be evaluated.
    #[getter]
    fn diagnostics(&self) -> PyResult<Vec<String>> {
        self.with_engine(|engine| {
            Ok(engine
                .action_diagnostics()
                .iter()
                .map(ToString::to_string)
                .collect())
        })
    }

    /// Set focus to exactly one module, replacing the previous focus stack.
    fn set_focus(&self, module_name: &str) -> PyResult<()> {
        self.with_engine(|engine| engine.set_focus(module_name).map_err(engine_error_to_pyerr))
    }

    /// Push a module onto the focus stack.
    ///
    /// Pushing the module already at the top leaves the stack unchanged; a
    /// module deeper in the stack may be pushed again.
    fn push_focus(&self, module_name: &str) -> PyResult<()> {
        self.with_engine(|engine| {
            engine
                .push_focus(module_name)
                .map_err(engine_error_to_pyerr)
        })
    }

    /// Return a list of registered module names.
    fn modules(&self) -> PyResult<Vec<String>> {
        self.with_engine(|engine| Ok(engine.modules().into_iter().map(String::from).collect()))
    }

    /// Clear accumulated action diagnostics.
    fn clear_diagnostics(&self) -> PyResult<()> {
        self.with_engine(|engine| {
            engine.clear_action_diagnostics();
            Ok(())
        })
    }

    /// Get the value of a template fact slot by name.
    fn get_fact_slot(&self, py: Python<'_>, fact_id: u64, slot_name: &str) -> PyResult<Py<PyAny>> {
        self.with_engine(|engine| {
            let fid = FactHandle::from_raw(fact_id);
            let val = engine
                .get_fact_slot_by_name(fid, slot_name)
                .map_err(engine_error_to_pyerr)?;
            value_to_python(py, val, engine)
        })
    }

    // -- Introspection --

    /// Return a list of `(name, salience)` tuples for all rules.
    fn rules(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        self.with_engine(|engine| {
            let rules = engine.rules();
            let list = PyList::empty(py);
            for (name, salience) in rules {
                let tuple = PyTuple::new(
                    py,
                    [
                        name.into_pyobject(py)?.into_any(),
                        salience.into_pyobject(py)?.into_any(),
                    ],
                )?;
                list.append(tuple)?;
            }
            Ok(list.into_any().unbind())
        })
    }

    /// Return a list of template names.
    fn templates(&self) -> PyResult<Vec<String>> {
        self.with_engine(|engine| Ok(engine.templates().into_iter().map(String::from).collect()))
    }

    /// Get the value of a global variable, or `None`.
    fn get_global(&self, py: Python<'_>, name: &str) -> PyResult<Option<Py<PyAny>>> {
        self.with_engine(|engine| {
            engine
                .get_global(name)
                .map(|v| value_to_python(py, v, engine))
                .transpose()
        })
    }

    // -- I/O --

    /// Get captured output for a channel (e.g. "stdout").
    fn get_output(&self, channel: &str) -> PyResult<Option<String>> {
        self.with_engine(|engine| Ok(engine.get_output(channel).map(String::from)))
    }

    /// Clear captured output for a channel.
    fn clear_output(&self, channel: &str) -> PyResult<()> {
        self.with_engine(|engine| {
            engine.clear_output_channel(channel);
            Ok(())
        })
    }

    /// Push a line of input for `read`/`readline`.
    fn push_input(&self, line: &str) -> PyResult<()> {
        self.with_engine(|engine| {
            engine.push_input(line);
            Ok(())
        })
    }

    // -- Serialization --

    /// Serialize the engine state to bytes in the given format.
    ///
    /// # Arguments
    ///
    /// * `format` -- Serialization format (default: `Format.CBOR`).
    ///
    /// Returns `bytes` containing the serialized engine state.
    #[cfg(feature = "serde")]
    #[pyo3(signature = (format=None))]
    fn serialize<'py>(
        &self,
        py: Python<'py>,
        format: Option<crate::config::Format>,
    ) -> PyResult<Bound<'py, pyo3::types::PyBytes>> {
        let format = format.unwrap_or(crate::config::Format::Cbor).into();
        let bytes = self.with_engine_allow_threads(py, move |engine| engine.serialize(format))?;
        let bytes = bytes
            .map_err(|error| crate::error::FerricSerializationError::new_err(error.to_string()))?;
        Ok(pyo3::types::PyBytes::new(py, &bytes))
    }

    /// Create an engine by deserializing a snapshot.
    ///
    /// # Arguments
    ///
    /// * `data` -- Serialized engine state (bytes).
    /// * `format` -- Serialization format (default: `Format.CBOR`).
    #[staticmethod]
    #[cfg(feature = "serde")]
    #[pyo3(signature = (data, *, format=None))]
    fn from_snapshot(
        py: Python<'_>,
        data: &[u8],
        format: Option<crate::config::Format>,
    ) -> PyResult<Self> {
        if data.len() > ferric_rules_runtime::MAX_SNAPSHOT_BYTES {
            return Err(crate::error::FerricSerializationError::new_err(
                "snapshot exceeds the 16 MiB byte limit",
            ));
        }
        let data = data.to_vec();
        let format = format.unwrap_or(crate::config::Format::Cbor).into();
        let engine = py.detach(move || Engine::deserialize(&data, format).map(OwnedEngine::new));
        engine
            .map(Self::from_owned_engine)
            .map_err(|error| crate::error::FerricSerializationError::new_err(error.to_string()))
    }

    /// Save a serialized engine snapshot to a file.
    ///
    /// # Arguments
    ///
    /// * `path` -- File path (str or os.PathLike).
    /// * `format` -- Serialization format (default: `Format.CBOR`).
    #[cfg(feature = "serde")]
    #[pyo3(signature = (path, *, format=None))]
    fn save_snapshot(
        &self,
        py: Python<'_>,
        path: PathBuf,
        format: Option<crate::config::Format>,
    ) -> PyResult<()> {
        let format = format.unwrap_or(crate::config::Format::Cbor).into();
        let result = self.with_engine_allow_threads(py, move |engine| {
            let bytes = engine
                .serialize(format)
                .map_err(SnapshotFileError::Serialization)?;
            std::fs::write(path, bytes).map_err(SnapshotFileError::Io)
        })?;
        result.map_err(snapshot_file_error_to_pyerr)
    }

    /// Create an engine by deserializing a snapshot from a file.
    ///
    /// # Arguments
    ///
    /// * `path` -- File path (str or os.PathLike).
    /// * `format` -- Serialization format (default: `Format.CBOR`).
    #[staticmethod]
    #[cfg(feature = "serde")]
    #[pyo3(signature = (path, *, format=None))]
    fn from_snapshot_file(
        py: Python<'_>,
        path: PathBuf,
        format: Option<crate::config::Format>,
    ) -> PyResult<Self> {
        let format = format.unwrap_or(crate::config::Format::Cbor).into();
        let engine =
            py.detach(move || Engine::deserialize_from_file(&path, format).map(OwnedEngine::new));
        engine
            .map(Self::from_owned_engine)
            .map_err(snapshot_file_error_to_pyerr)
    }

    // -- Python protocols --

    fn __repr__(&self) -> PyResult<String> {
        self.with_engine(|engine| {
            let fact_count = engine.fact_count();
            let rule_count = engine.rules().len();
            let halted = engine.is_halted();
            Ok(format!(
                "Engine(facts={fact_count}, rules={rule_count}, halted={halted})"
            ))
        })
    }

    fn __len__(&self) -> PyResult<usize> {
        self.with_engine(|engine| Ok(engine.fact_count()))
    }

    fn __contains__(&self, fact_id: u64) -> PyResult<bool> {
        self.with_engine(|engine| {
            let fid = FactHandle::from_raw(fact_id);
            let fact = engine.get_fact(fid).map_err(engine_error_to_pyerr)?;
            Ok(fact.is_some())
        })
    }
}

/// Return the number of live engine instances (testing instrumentation).
#[cfg(feature = "testing")]
#[pyfunction]
pub fn engine_instance_count() -> u64 {
    ENGINE_INSTANCE_COUNT.load(Ordering::Relaxed)
}

/// Observe native run admission without acquiring its engine reservation.
/// Used only to synchronize lifecycle regressions with the testing feature.
#[cfg(feature = "testing")]
#[pyfunction]
pub fn engine_run_active(engine: &PyEngine) -> bool {
    lock_unpoisoned(&engine.active_run.active).is_some()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// 200 activations, one per counted fact.
    fn counting_engine() -> Engine {
        let mut engine = Engine::with_rules("(defrule consume ?f <- (item ?) => (retract ?f))")
            .expect("valid rules");
        for value in 0..200_i64 {
            engine.assert_ordered("item", value).expect("valid fact");
        }
        engine
    }

    #[test]
    fn a_completed_limit_wins_over_a_stop_request() {
        // The request arrives during the first chunk: it is absent at the first
        // poll and present at every later one.
        for (limit, fired, reason) in [
            (64, 64, NativeHaltReason::LimitReached),
            (65, 64, NativeHaltReason::HaltRequested),
        ] {
            let mut engine = counting_engine();
            let polled = Cell::new(false);
            let result = run_with_external_cancel(&mut engine, RunLimit::Count(limit), || {
                polled.replace(true)
            })
            .expect("run succeeds");
            assert_eq!((result.rules_fired, result.halt_reason), (fired, reason));
            assert!(!engine.is_halted());
        }
    }

    #[test]
    fn a_rule_side_halt_in_the_last_allowed_firing_reports_the_limit() {
        // The rule halts on its 64th firing, the last one of the first chunk.
        let source = "(deffacts d (counter 0))
            (defrule count ?f <- (counter ?n) =>
              (retract ?f)
              (assert (counter (+ ?n 1)))
              (if (= ?n 63) then (halt)))";
        for (limit, reason) in [
            (RunLimit::Count(64), NativeHaltReason::LimitReached),
            (RunLimit::Count(65), NativeHaltReason::HaltRequested),
            (RunLimit::Unlimited, NativeHaltReason::HaltRequested),
        ] {
            let mut chunked = Engine::with_rules(source).expect("valid rules");
            let result =
                run_with_external_cancel(&mut chunked, limit, || false).expect("run succeeds");
            assert_eq!((result.rules_fired, result.halt_reason), (64, reason));
            assert!(chunked.is_halted());

            // One native run gives the same result.
            let mut native = Engine::with_rules(source).expect("valid rules");
            let expected = native.run(limit).expect("run succeeds");
            assert_eq!(
                (result.rules_fired, result.halt_reason),
                (expected.rules_fired, expected.halt_reason)
            );
        }
    }

    #[test]
    fn a_stopped_zero_limit_run_returns_the_native_result() {
        let mut engine =
            Engine::with_rules("(defrule fault => (halt) (/ 1 0))").expect("valid rules");
        engine.run(RunLimit::Unlimited).expect("run succeeds");
        assert!(engine.is_halted());

        let result = run_with_external_cancel(&mut engine, RunLimit::Count(0), || true)
            .expect("run succeeds");
        assert_eq!(result.rules_fired, 0);
        assert_eq!(result.halt_reason, NativeHaltReason::LimitReached);
        assert!(!engine.is_halted(), "a zero-limit run is still a fresh run");
        assert!(engine.action_diagnostics().is_empty());
    }

    #[test]
    fn a_request_before_a_positive_run_fires_nothing() {
        for limit in [RunLimit::Count(64), RunLimit::Unlimited] {
            let mut engine = counting_engine();
            let result =
                run_with_external_cancel(&mut engine, limit, || true).expect("run succeeds");
            assert_eq!(result.rules_fired, 0);
            assert_eq!(result.halt_reason, NativeHaltReason::HaltRequested);
        }
    }
}
