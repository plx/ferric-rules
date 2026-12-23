//! Shared shell execution for the REPL and procedural source files.

use std::path::{Path, PathBuf};

use ferric_rules_core::Value;
use ferric_rules_runtime::{Engine, EngineConfig, RunLimit};

use super::commands::{ReplCommand, SourceForm};
use super::display;
use crate::commands::common::{emit_error, emit_warning};

pub(crate) struct ReplSession {
    pub engine: Engine,
    /// `Some` for file execution; `None` for interactive diagnostics.
    json_mode: Option<bool>,
}

impl ReplSession {
    pub fn new() -> Self {
        Self::with_engine(Engine::new(EngineConfig::default()), None)
    }

    pub fn with_engine(mut engine: Engine, json_mode: Option<bool>) -> Self {
        engine.enable_output_events();
        Self { engine, json_mode }
    }

    #[cfg(feature = "serde")]
    pub fn from_snapshot(
        path: &Path,
        format: ferric_rules_runtime::serialization::SerializationFormat,
    ) -> Result<Self, String> {
        let engine = Engine::deserialize_from_file(path, format)
            .map_err(|e| format!("failed to restore {}: {e}", path.display()))?;
        Ok(Self::with_engine(engine, None))
    }

    pub fn preload_files(&mut self, files: &[PathBuf]) {
        for path in files {
            let _ = self.cmd_load(path, false);
        }
    }

    /// Execute a parsed command. `Ok(Some(status))` ends the shell with that
    /// exit status.
    pub fn dispatch(&mut self, command: ReplCommand, echo: bool) -> Result<Option<i32>, ()> {
        match command {
            ReplCommand::Exit { status: None } => return Ok(Some(0)),
            ReplCommand::Exit {
                status: Some(status),
            } => {
                let status = self.integer(&status, "exit")?;
                // As in CLIPS, the process gets the low bits.
                #[allow(clippy::cast_possible_truncation)]
                return Ok(Some(status as i32));
            }
            ReplCommand::Run { limit } => {
                // A negative limit is none, as in CLIPS.
                let limit = match limit {
                    Some(limit) => usize::try_from(self.integer(&limit, "run")?).ok(),
                    None => None,
                };
                self.cmd_run(limit)?;
            }
            ReplCommand::Load { file } => {
                let file = self.file_name(&file)?;
                self.cmd_load(Path::new(&file), echo)?;
            }
            ReplCommand::Help => Self::cmd_help(),
            ReplCommand::Construct { source } => self.load_form(&source)?,
            ReplCommand::Eval { source } => self.cmd_eval(&source, echo)?,
            ReplCommand::Invalid { message } => {
                self.error("evaluation_error", message);
                return Err(());
            }
        }
        Ok(None)
    }

    /// Report the argument of a shell command, as CLIPS words it.
    fn argument_error(&self, argument: &SourceForm, command: &str, expected: &str) {
        self.error(
            "evaluation_error",
            format_args!(
                "[ARGACCES5] Function {command} expected argument #1 to be of type {expected} at line {}, column {}",
                argument.line, argument.column
            ),
        );
    }

    /// The argument of `command` as an INTEGER. CLIPS truncates a FLOAT.
    fn integer(&mut self, argument: &SourceForm, command: &str) -> Result<i64, ()> {
        match self.evaluate(argument)? {
            Value::Integer(value) => Ok(value),
            #[allow(clippy::cast_possible_truncation)]
            Value::Float(value) => Ok(value as i64),
            _ => {
                self.argument_error(argument, command, "integer");
                Err(())
            }
        }
    }

    fn file_name(&mut self, argument: &SourceForm) -> Result<String, ()> {
        let name = match self.evaluate(argument)? {
            Value::String(name) => Some(name.as_str().to_owned()),
            Value::Symbol(name) => self.engine.resolve_core_symbol(name).map(str::to_owned),
            _ => None,
        };
        name.ok_or_else(|| self.argument_error(argument, "load", "file name"))
    }

    pub fn error(&self, kind: &str, error: impl std::fmt::Display) {
        if let Some(json_mode) = self.json_mode {
            emit_error(json_mode, "run", kind, error);
        } else {
            eprintln!("Error: {error}");
        }
    }

    fn warning(&self, warning: impl std::fmt::Display) {
        if let Some(json_mode) = self.json_mode {
            emit_warning(json_mode, "run", "action_warning", warning);
        } else {
            eprintln!("Warning: {warning}");
        }
    }

    pub fn drain(&mut self) {
        display::print_output(&mut self.engine);
        for diagnostic in self.engine.action_diagnostics() {
            self.warning(diagnostic);
        }
        self.engine.clear_action_diagnostics();
    }

    pub fn load_source(&mut self, source: &str) -> Result<(), ()> {
        let result = self.engine.load_str(source);
        self.drain();
        self.report_load(result)
    }

    fn load_form(&mut self, form: &SourceForm) -> Result<(), ()> {
        let result = self.engine.load_str_at(&form.text, form.line, form.column);
        self.drain();
        self.report_load(result)
    }

    fn report_load(
        &self,
        result: Result<ferric_rules_runtime::LoadResult, Vec<ferric_rules_runtime::LoadError>>,
    ) -> Result<(), ()> {
        match result {
            Ok(result) => {
                for warning in result.warnings {
                    self.warning(warning);
                }
                Ok(())
            }
            Err(errors) => {
                for error in errors {
                    self.error("load_error", error);
                }
                Err(())
            }
        }
    }

    pub fn cmd_reset(&mut self) -> Result<(), ()> {
        self.drain();
        let result = self.engine.reset();
        self.drain();
        result.map_err(|error| self.error("runtime_error", format_args!("reset failed: {error}")))
    }

    pub fn cmd_run(&mut self, limit: Option<usize>) -> Result<(), ()> {
        let result = self
            .engine
            .run(limit.map_or(RunLimit::Unlimited, RunLimit::Count));
        self.drain();
        let result = result.map_err(|error| self.error("runtime_error", error))?;
        // CLIPS compares what is left of the limit with the number of rules
        // fired, so it also reports a run of half its limit.
        if limit.and_then(|limit| limit.checked_sub(result.rules_fired)) == Some(result.rules_fired)
        {
            println!("rule firing limit reached");
        }
        Ok(())
    }

    fn cmd_load(&mut self, path: &Path, echo: bool) -> Result<(), ()> {
        let result = self.engine.load_file(path);
        self.drain();
        self.report_load(result)?;
        if echo {
            println!("TRUE");
        }
        Ok(())
    }

    fn cmd_eval(&mut self, form: &SourceForm, echo: bool) -> Result<(), ()> {
        let value = self.evaluate(form)?;
        if echo && !matches!(value, Value::Void) {
            println!("{}", self.engine.format_value(&value));
        }
        Ok(())
    }

    fn evaluate(&mut self, form: &SourceForm) -> Result<Value, ()> {
        let result = self.engine.eval_str_at(&form.text, form.line, form.column);
        self.drain();
        result.map_err(|error| self.error("evaluation_error", error))
    }

    fn cmd_help() {
        println!(
            "Available commands:\n\
  (facts [module] [start [end [max]]])  List facts\n\
  (rules [module])           List rules\n\
  (agenda [module])          List activations in firing order\n\
  (list-focus-stack)         List focused modules, current one first\n\
  (run [N])                  Run rules, optionally limited to N firings\n\
  (reset) / (clear)           Reset working memory / clear constructs\n\
  (load \"file\")             Load constructs\n\
  (save-facts \"file\")       Save facts\n\
  (load-facts \"file\")       Load facts\n\
  (watch facts|rules)         Enable mutation/firing traces\n\
  (unwatch facts|rules)       Disable traces\n\
  (help) / (exit [status])    Show help / exit\n\
A module of * lists every module.\n\
Ordinary CLIPS expressions are evaluated and non-void results are printed.\n\
Keyboard: Ctrl+D exits, Ctrl+C cancels input, Tab completes commands."
        );
    }
}
