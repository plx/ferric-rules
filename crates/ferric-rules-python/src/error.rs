//! Exception hierarchy for ferric Python bindings.

use pyo3::create_exception;
use pyo3::exceptions::PyException;
use pyo3::prelude::*;

use ferric_rules_runtime::engine::EngineError;
use ferric_rules_runtime::loader::LoadError;
use ferric_rules_runtime::InitError;

// Exception hierarchy: FerricError (base) with specific subtypes.
create_exception!(
    ferric,
    FerricError,
    PyException,
    "Base exception for all ferric errors."
);
create_exception!(
    ferric,
    FerricParseError,
    FerricError,
    "Error parsing CLIPS source."
);
create_exception!(
    ferric,
    FerricCompileError,
    FerricError,
    "Error compiling a rule."
);
create_exception!(
    ferric,
    FerricRuntimeError,
    FerricError,
    "Runtime engine error."
);
create_exception!(
    ferric,
    FerricFactNotFoundError,
    FerricError,
    "Requested fact does not exist."
);
create_exception!(
    ferric,
    FerricModuleNotFoundError,
    FerricError,
    "Requested module does not exist."
);
create_exception!(
    ferric,
    FerricEncodingError,
    FerricError,
    "String encoding constraint violated."
);
create_exception!(
    ferric,
    FerricTemplateNotFoundError,
    FerricError,
    "Requested template does not exist."
);
create_exception!(
    ferric,
    FerricSlotNotFoundError,
    FerricError,
    "Requested slot does not exist in template."
);

create_exception!(
    ferric,
    FerricSerializationError,
    FerricError,
    "Invalid, unsupported, corrupt, or unrepresentable engine snapshot."
);

create_exception!(
    ferric,
    FerricResourceLimitError,
    FerricError,
    "max_partial_matches or max_split_attempts was exceeded, now or earlier. The engine matches and runs again after a successful reset() or clear()."
);

/// Convert an `EngineError` into a Python exception.
pub fn engine_error_to_pyerr(err: EngineError) -> PyErr {
    match err {
        EngineError::FactTimestampExhausted(_)
        | EngineError::FactEpochExhausted
        | EngineError::FactInitialization { .. }
        | EngineError::GlobalInitialization { .. }
        | EngineError::ForeignHandle
        | EngineError::InvalidHostValue(_)
        | EngineError::NotATemplateFact(_)
        | EngineError::SlotCountMismatch { .. }
        | EngineError::DuplicateSlot { .. }
        | EngineError::InvalidSlotValue { .. }
        | EngineError::ProtectedInitialFact => FerricRuntimeError::new_err(err.to_string()),
        EngineError::FactNotFound(_) => FerricFactNotFoundError::new_err(err.to_string()),
        EngineError::Encoding(_) => FerricEncodingError::new_err(err.to_string()),
        EngineError::ModuleNotFound(_) => FerricModuleNotFoundError::new_err(err.to_string()),
        EngineError::TemplateNotFound(_) => FerricTemplateNotFoundError::new_err(err.to_string()),
        EngineError::SlotNotFound { .. } => FerricSlotNotFoundError::new_err(err.to_string()),
        EngineError::PartialMatchLimit { .. } | EngineError::SplitAttemptLimit { .. } => {
            FerricResourceLimitError::new_err(err.to_string())
        }
    }
}

/// Convert a `Vec<LoadError>` into a single Python exception.
///
/// All error messages are joined into the exception message so no
/// diagnostics are lost.  The exception *type* is that of an exceeded limit on
/// matching if there is one, as it stops the engine, and otherwise of the first
/// parse or compile error encountered (parse takes precedence).
pub fn load_errors_to_pyerr(errors: Vec<LoadError>) -> PyErr {
    let msg = errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");

    // Classify exhaustively so adding a native error requires an explicit
    // binding decision. Preserve every message while a limit on matching takes
    // precedence over parse errors and those over compile errors, then use the
    // first remaining error's family.
    let classification = |error: &LoadError| match error {
        LoadError::PartialMatchLimit { .. }
        | LoadError::SplitAttemptLimit { .. }
        | LoadError::Engine(
            EngineError::PartialMatchLimit { .. } | EngineError::SplitAttemptLimit { .. },
        ) => 0,
        LoadError::Parse(_) | LoadError::Interpret(_) => 1,
        LoadError::UnsupportedForm { .. }
        | LoadError::InvalidAssert(_)
        | LoadError::InvalidDefrule(_)
        | LoadError::Compile(_)
        | LoadError::Validation(_)
        | LoadError::ResourceLimit { .. } => 2,
        LoadError::Engine(_) | LoadError::Io(_) => 3,
    };
    match errors.iter().map(classification).min() {
        Some(0) => FerricResourceLimitError::new_err(msg),
        Some(1) => FerricParseError::new_err(msg),
        Some(2) => FerricCompileError::new_err(msg),
        _ => match errors.into_iter().next() {
            Some(LoadError::Io(_)) => pyo3::exceptions::PyIOError::new_err(msg),
            Some(LoadError::Engine(error)) => {
                // Preserve the selected concrete exception type and attach the
                // full diagnostic list, including later failures.
                Python::attach(|py| {
                    let kind = engine_error_to_pyerr(error).get_type(py);
                    PyErr::from_type(kind, (msg,))
                })
            }
            _ => FerricError::new_err(msg),
        },
    }
}

/// Convert an `InitError` into a Python exception.
pub fn init_error_to_pyerr(err: InitError) -> PyErr {
    match err {
        InitError::Load(errors) => load_errors_to_pyerr(errors),
        InitError::Reset(engine_err) => engine_error_to_pyerr(engine_err),
    }
}

/// Register exception types on the module.
pub fn register_exceptions(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("FerricError", m.py().get_type::<FerricError>())?;
    m.add(
        "FerricSerializationError",
        m.py().get_type::<FerricSerializationError>(),
    )?;
    m.add(
        "FerricResourceLimitError",
        m.py().get_type::<FerricResourceLimitError>(),
    )?;
    m.add("FerricParseError", m.py().get_type::<FerricParseError>())?;
    m.add(
        "FerricCompileError",
        m.py().get_type::<FerricCompileError>(),
    )?;
    m.add(
        "FerricRuntimeError",
        m.py().get_type::<FerricRuntimeError>(),
    )?;
    m.add(
        "FerricFactNotFoundError",
        m.py().get_type::<FerricFactNotFoundError>(),
    )?;
    m.add(
        "FerricModuleNotFoundError",
        m.py().get_type::<FerricModuleNotFoundError>(),
    )?;
    m.add(
        "FerricEncodingError",
        m.py().get_type::<FerricEncodingError>(),
    )?;
    m.add(
        "FerricTemplateNotFoundError",
        m.py().get_type::<FerricTemplateNotFoundError>(),
    )?;
    m.add(
        "FerricSlotNotFoundError",
        m.py().get_type::<FerricSlotNotFoundError>(),
    )?;
    Ok(())
}
