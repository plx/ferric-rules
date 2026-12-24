//! Data-driven, reference-verified CLIPS programs. Known gaps are active
//! characterization assertions: neither a new failure nor an unexpected fix is
//! silently accepted. See `tests/clips_compat/corpus/README.md`.

mod host;

use ferric_rules::core::ConflictResolutionStrategy;
use ferric_rules::runtime::{
    Engine, EngineConfig, HaltReason, RunLimit, SerializationError, SerializationFormat,
    STANDARD_CHANNELS,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const RUN_LIMIT: usize = 1_000;
/// Restore replays snapshot the engine before its first firing. With CBOR,
/// the persistence format, and rules loaded up front, they also snapshot
/// before each later firing up to this bound, which keeps the few large
/// programs fast in debug builds.
const RESTORED_FIRINGS: usize = 12;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    reference: serde_json::Value,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // Independent manifest opt-ins.
struct Case {
    path: String,
    level: String,
    covers: Vec<String>,
    #[serde(default = "one")]
    resets: usize,
    /// Top-level commands that follow the runs.
    #[serde(default)]
    commands: Vec<String>,
    #[serde(default)]
    strategy: Option<Strategy>,
    #[serde(default)]
    error: Option<ErrorPhase>,
    #[serde(default)]
    recoverable_fact_notices: bool,
    #[serde(default)]
    recoverable_control_notices: bool,
    #[serde(default)]
    recoverable_random_notices: bool,
    #[serde(default)]
    recoverable_build_notices: bool,
    #[serde(default)]
    recoverable_introspection_notices: bool,
    #[serde(default)]
    recoverable_relation_notices: bool,
    #[serde(default)]
    gap: Option<Gap>,
}

/// A conflict resolution strategy other than CLIPS's default depth.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Strategy {
    Breadth,
    Lex,
    Mea,
}

const fn one() -> usize {
    1
}

/// Where CLIPS reports an error for this program. Diagnostic text is
/// CLIPS-specific, so Ferric's own messages are never compared with it.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum ErrorPhase {
    /// CLIPS rejects the program; the golden is its load diagnostic. Ferric
    /// must reject the program at load too.
    Load,
    /// CLIPS halts on a run-time error. Ferric must report an error and
    /// print the golden without CLIPS's diagnostic lines.
    Run,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Gap {
    issues: Vec<String>,
    summary: String,
    observed: Observation,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    phase: String,
    /// Text written to `t`.
    output: String,
    /// Text written to `wwarning` and `werror`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    notices: String,
    diagnostics: Vec<String>,
    /// Text of every standard channel in emission order. CLIPS prints them all
    /// to stdout, so this is what a golden is compared with. A gap entry
    /// records the other fields.
    #[serde(skip)]
    stream: String,
}

impl Observation {
    /// Whether this is the observation a gap entry records.
    fn is(&self, recorded: &Self) -> bool {
        self.phase == recorded.phase
            && self.output == recorded.output
            && self.notices == recorded.notices
            && self.diagnostics == recorded.diagnostics
    }

    fn failed(mut self, phase: &str, diagnostic: String) -> Self {
        self.phase = phase.into();
        self.diagnostics.push(diagnostic);
        self
    }
}

/// Split run-time error text into the program's output and the diagnostics
/// CLIPS adds to it. Bytes stay exact: a golden need not be valid UTF-8.
fn split_diagnostics(bytes: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
    // A condition's error and these parser diagnostics start with their own
    // newline even when eval or assert-string is called midway through a
    // printout. Remove exactly that newline, preserving any preceding newline
    // printed by the program.
    const PARSER_PREFIXES: &[&[u8]] = &[
        b"ERROR:\n(def",
        b"[DEFAULT1] ",
        b"[EXPRNPSR1] ",
        b"[EXPRNPSR2] ",
        b"[EXPRNPSR3] ",
        b"[CSTRCPSR3] ",
        b"[GLOBLPSR1] ",
        b"[PRCCODE3] ",
        b"[PRCDRPSR2] ",
        b"[PRNTUTIL2] ",
        b"[PRNTUTIL5] ",
        b"[FACTMCH1] ",
        b"[PRNTUTIL6] ",
        b"[TMPLTFUN2] ",
        b"[DRIVE1] ",
    ];
    let bytes: Vec<u8> = bytes
        .iter()
        .enumerate()
        .filter_map(|(index, &byte)| {
            (!(byte == b'\n'
                && PARSER_PREFIXES
                    .iter()
                    .any(|prefix| bytes[index + 1..].starts_with(prefix))))
            .then_some(byte)
        })
        .collect();
    let (mut output, mut diagnostics) = (Vec::new(), Vec::new());
    // The location of an error in a condition ends with an empty line.
    let mut in_location = false;
    // The message of these errors ends on the line after the code.
    let mut in_message = false;
    // The part of a rejected construct that CLIPS has read ends with the lines that
    // are indented.
    let mut in_construct = false;
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        if line == b"ERROR:\n" && !diagnostics.is_empty() {
            in_construct = true;
            continue;
        }
        in_construct &= line.starts_with(b"(def") || line.starts_with(b"   ");
        if in_construct {
            continue;
        }
        if in_location {
            in_location = line != b"\n";
            continue;
        }
        if std::mem::take(&mut in_message) {
            continue;
        }
        let (printed, diagnostic) = line.split_at(diagnostic_offset(line).unwrap_or(line.len()));
        output.extend_from_slice(printed);
        if !diagnostic.is_empty() {
            in_location =
                diagnostic.starts_with(b"[FACTMCH1] ") || diagnostic.starts_with(b"[DRIVE1] ");
            in_message =
                diagnostic.starts_with(b"[GLOBLPSR1] ") || diagnostic.starts_with(b"[TMPLTFUN2] ");
            diagnostics.push(diagnostic.to_vec());
        }
    }
    (output, diagnostics)
}

/// CLIPS rejects a `build` that would redefine a deftemplate, deffacts or
/// defmodule in use with CSTRCPSR4, and one whose name conflicts with an import
/// or export with CSTRCPSR3. It echoes the construct up to its name. Return the
/// block's length and its notice line.
fn build_notice(bytes: &[u8]) -> Option<(usize, Vec<u8>)> {
    const IN_USE: (&str, &str) = ("[CSTRCPSR4] Cannot redefine ", " while it is in use.\n");
    const CONFLICT: (&str, &str) = (
        "[CSTRCPSR3] Cannot define ",
        " because of an import/export conflict.\n",
    );
    const REJECTIONS: [((&str, &str), &str); 7] = [
        (IN_USE, "deftemplate"),
        (IN_USE, "deffacts"),
        (IN_USE, "defmodule"),
        (CONFLICT, "deftemplate"),
        (CONFLICT, "deffunction"),
        (CONFLICT, "defgeneric"),
        (CONFLICT, "defglobal"),
    ];
    let is_name = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    };
    if !bytes.starts_with(b"\n[CSTRCPSR") {
        return None;
    }
    let end = bytes
        .windows(9)
        .position(|window| window == b"\nERROR:\n(")?
        + 9;
    let echo_end = end + bytes[end..].iter().position(|&byte| byte == b'\n')?;
    let notice = std::str::from_utf8(&bytes[..end])
        .ok()?
        .strip_prefix('\n')?;
    let echo = std::str::from_utf8(&bytes[end..echo_end]).ok()?;
    REJECTIONS
        .into_iter()
        .find_map(|((opening, reason), kind)| {
            let message = notice.strip_prefix(opening)?.strip_prefix(kind)?;
            let name = message.strip_prefix(' ')?.split(' ').next()?;
            let line = format!("{opening}{kind} {name}{reason}");
            if !is_name(name) || notice != format!("{line}\nERROR:\n(") {
                return None;
            }
            let echo = echo.strip_prefix(kind)?.strip_prefix(' ')?;
            let module = match kind {
                "defmodule" => Some(echo).filter(|echo| *echo == name),
                "defglobal" => echo.strip_suffix(&format!(" ?*{name}* ")),
                _ => echo.strip_suffix(name)?.strip_suffix("::"),
            }?;
            is_name(module).then(|| (echo_end + 1, line.into_bytes()))
        })
}

/// The notice a recoverable build rejection is compared as.
fn build_notice_line(kind: &str, name: &[u8]) -> Vec<u8> {
    [
        format!("[CSTRCPSR4] Cannot redefine {kind} ").as_bytes(),
        name,
        b" while it is in use.\n",
    ]
    .concat()
}

/// Replace each of CLIPS's recoverable build rejections in a golden with its
/// notice line.
fn normalize_clips_build_notices(bytes: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut rest = bytes;
    while let Some((&first, tail)) = rest.split_first() {
        if let Some((length, notice)) = build_notice(rest) {
            output.extend(notice);
            rest = &rest[length..];
        } else {
            output.push(first);
            rest = tail;
        }
    }
    output
}

/// Ferric reports a rejected deftemplate with its own load error text, one line
/// per rejection. Compare each such line as CLIPS's notice for the same
/// deftemplate, so the count, order and names must still agree.
fn normalize_ferric_build_notices(output: &str) -> String {
    fn rejected_name(line: &str) -> Option<&str> {
        let rest = line.strip_prefix("compile error: ")?;
        let (rest, suffix) = match rest.strip_prefix("[CSTRCPSR4] cannot redefine template `") {
            Some(rest) => (rest, "` while it is in use by facts or constructs at line "),
            None => (
                rest.strip_prefix("cannot define template `")?,
                "` while its ordered relation is in use by facts or constructs at line ",
            ),
        };
        let (name, location) = rest.split_once(suffix)?;
        let (line, column) = location.strip_suffix('\n')?.split_once(", column ")?;
        let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        (!name.is_empty() && !name.contains(char::is_whitespace) && number(line) && number(column))
            .then_some(name)
    }
    output
        .split_inclusive('\n')
        .map(|line| {
            rejected_name(line).map_or_else(
                || line.to_owned(),
                |name| {
                    String::from_utf8(build_notice_line("deftemplate", name.as_bytes())).unwrap()
                },
            )
        })
        .collect()
}

/// CLIPS may append an error to a partially printed line. Keep the program's
/// prefix, but discard the diagnostic and its newline when comparing output.
fn diagnostic_offset(line: &[u8]) -> Option<usize> {
    // These are the runtime diagnostics in the pinned corpus. Extend this list
    // only with a newly verified CLIPS error; arbitrary bracketed text is output.
    const PREFIXES: &[&[u8]] = &[
        b"[ARGACCES4] ",
        b"[ARGACCES5] ",
        b"[EMATHFUN1] ",
        b"[EMATHFUN2] ",
        b"[EMATHFUN3] ",
        b"[MULTIFUN1] ",
        b"[STRNGFUN2] ",
        b"[EXPRNPSR1] ",
        b"[EXPRNPSR2] ",
        b"[EXPRNPSR3] ",
        b"[EXPRNPSR4] ",
        b"[CSTRCPSR3] ",
        b"[DEFAULT1] ",
        b"[PRCDRPSR2] ",
        b"[PRNTUTIL1] Unable to find deftemplate ",
        b"[PRNTUTIL1] Unable to find defmodule ",
        b"[PRNTUTIL2] ",
        b"[PRNTUTIL5] ",
        b"[PRNTUTIL6] ",
        b"[PRCCODE3] ",
        b"[PRCCODE4] ",
        b"[PRCCODE5] ",
        b"[PRCCODE7] ",
        b"[PRNTUTIL7] ",
        b"[TMPLTDEF1] ",
        b"[TMPLTFUN2] ",
        b"[GENRCEXE1] ",
        b"[GENRCEXE2] ",
        b"[GENRCEXE4] ",
        b"[GENRCPSR9] ",
        b"[GENRCPSR11] ",
        b"[GENRCPSR13] ",
        b"[GENRCPSR14] ",
        b"[GENRCPSR15] ",
        b"[GLOBLDEF1] ",
        b"[GLOBLPSR1] ",
        b"[INSFUN3] ",
        b"[IOFUN1] ",
        b"[FACTMCH1] ",
        b"[DRIVE1] ",
    ];
    line.iter().enumerate().find_map(|(offset, &byte)| {
        (byte == b'['
            && PREFIXES
                .iter()
                .any(|prefix| line[offset..].starts_with(prefix)))
        .then_some(offset)
    })
}

/// Text that starts with a CLIPS diagnostic: `[CODE123] message`.
fn is_diagnostic(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(b"[") else {
        return false;
    };
    let letters = rest.iter().take_while(|b| b.is_ascii_uppercase()).count();
    let digits = rest[letters..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    letters > 0 && digits > 0 && rest[letters + digits..].starts_with(b"] ")
}

/// Whether a golden holds a CLIPS diagnostic, at the start of a line or after
/// other text. The two scanner notices may appear in any case.
fn has_diagnostic(golden: &[u8]) -> bool {
    (0..golden.len()).any(|index| {
        let text = &golden[index..];
        is_diagnostic(text) && !text.starts_with(SCANNER_NOTICE)
    })
}

const SCANNER_NOTICE: &[u8] = b"[SCANNER1] ";

/// Frame input as CLIPS reads `stdin` lines: a CR or an LF ends each line.
fn input_lines(input: &str) -> impl Iterator<Item = &str> {
    let body = input.strip_suffix(['\r', '\n']).unwrap_or(input);
    body.split(['\r', '\n']).filter(move |_| !input.is_empty())
}

fn corpus_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/clips_compat/corpus")
}

fn manifest() -> Manifest {
    serde_json::from_str(&std::fs::read_to_string(corpus_root().join("manifest.json")).unwrap())
        .expect("valid corpus manifest")
}

/// How the engine is driven. Every mode must reproduce the CLIPS golden: an
/// engine restored before each firing must continue exactly where it left
/// off, and rules installed after reset (and after a restore) must see the
/// existing facts. CLIPS itself orders the activations of rules loaded after
/// reset differently, so a late-rule replay must print the same lines, in
/// any order.
#[derive(Clone, Copy, Debug)]
struct Mode {
    late_rules: bool,
    restore: Option<SerializationFormat>,
}

const NORMAL: Mode = Mode {
    late_rules: false,
    restore: None,
};

/// Split before the first line that starts a `defrule`. The prefix is loaded
/// and reset first; a program with deffacts after its first rule has no
/// late-rule replay.
fn split_rules(source: &str) -> Option<(&str, &str)> {
    let start = source
        .match_indices("(defrule")
        .map(|(index, _)| index)
        .find(|&index| index == 0 || source.as_bytes()[index - 1] == b'\n')?;
    let rules = &source[start..];
    (!rules.contains("(deffacts")).then(|| source.split_at(start))
}

/// Serialize and restore, or `None` when JSON cannot hold a non-finite float.
fn restored(engine: &Engine, format: SerializationFormat) -> Option<Result<Engine, String>> {
    match engine.serialize(format) {
        Ok(bytes) => Some(
            Engine::deserialize(&bytes, format)
                .map(|mut engine| {
                    engine.enable_output_events();
                    engine
                })
                .map_err(|error| error.to_string()),
        ),
        Err(SerializationError::Encode(_)) if format == SerializationFormat::Json => None,
        Err(error) => Some(Err(error.to_string())),
    }
}

/// Move printed output and diagnostics from the engine into `observation`.
fn drain(engine: &mut Engine, observation: &mut Observation) {
    for (channel, text) in engine.drain_output_events() {
        record(observation, &channel, &text);
    }
    observation
        .diagnostics
        .extend(engine.action_diagnostics().iter().map(ToString::to_string));
    engine.clear_action_diagnostics();
}

fn record(observation: &mut Observation, channel: &str, text: &str) {
    if STANDARD_CHANNELS.contains(&channel) {
        observation.stream.push_str(text);
    }
    match channel {
        "t" => observation.output.push_str(text),
        "wwarning" | "werror" => observation.notices.push_str(text),
        _ => {}
    }
}

/// Run a program, or return `None` when `mode` does not apply to it.
fn observe(case: &Case, source: &str, input: Option<&str>, mode: Mode) -> Option<Observation> {
    let (early, late) = if mode.late_rules {
        // Commands may depend on what a normal load leaves behind.
        split_rules(source).filter(|_| case.commands.is_empty())?
    } else {
        (source, "")
    };
    let strategy = match case.strategy {
        None => ConflictResolutionStrategy::Depth,
        Some(Strategy::Breadth) => ConflictResolutionStrategy::Breadth,
        Some(Strategy::Lex) => ConflictResolutionStrategy::Lex,
        Some(Strategy::Mea) => ConflictResolutionStrategy::Mea,
    };
    let mut engine = Engine::new(EngineConfig::utf8().with_strategy(strategy));
    let mut observation = Observation {
        phase: "complete".into(),
        output: String::new(),
        notices: String::new(),
        diagnostics: Vec::new(),
        stream: String::new(),
    };
    engine.enable_output_events();
    // As on CLIPS's stdin, a read during the load or the reset takes a line too.
    if let Some(input) = input {
        for line in input_lines(input) {
            engine.push_input(line);
        }
    }
    if let Err(errors) = engine.load_str(early) {
        observation.phase = "load".into();
        observation.diagnostics = errors.iter().map(ToString::to_string).collect();
        return Some(observation);
    }
    // CLIPS prints load output before the frame that the golden holds.
    engine.drain_output_events();
    for index in 0..case.resets {
        if let Err(error) = engine.reset() {
            return Some(observation.failed("reset", error.to_string()));
        }
        if index == 0 && mode.late_rules {
            // Rules also install into a restored network.
            if let Some(format) = mode.restore {
                engine = match restored(&engine, format)? {
                    Ok(engine) => engine,
                    Err(error) => return Some(observation.failed("restore", error)),
                };
            }
            if let Err(errors) = engine.load_str(late) {
                observation.phase = "load".into();
                observation.diagnostics = errors.iter().map(ToString::to_string).collect();
                return Some(observation);
            }
        }
        // The same holds for `t` output of a late load and for the notices of
        // integers clamped while it is read; any other notice from there or
        // from the reset still fails the comparison.
        for (channel, text) in engine.drain_output_events() {
            let clamped_in_late_source =
                index == 0 && mode.late_rules && text.contains("[SCANNER1]");
            if channel != "t" && !clamped_in_late_source {
                record(&mut observation, &channel, &text);
            }
        }
        let mut fired = 0;
        let outcome = loop {
            // The next run forgets the diagnostics of the one before.
            drain(&mut engine, &mut observation);
            let format = match mode.restore {
                Some(format)
                    if fired == 0
                        || (format == SerializationFormat::RECOMMENDED
                            && !mode.late_rules
                            && fired < RESTORED_FIRINGS) =>
                {
                    format
                }
                _ => break engine.run(RunLimit::Count(RUN_LIMIT - fired)),
            };
            engine = match restored(&engine, format)? {
                Ok(engine) => engine,
                Err(error) => return Some(observation.failed("restore", error)),
            };
            match engine.run(RunLimit::Count(1)) {
                Ok(step) if step.halt_reason == HaltReason::LimitReached && !engine.is_halted() => {
                    fired += step.rules_fired;
                }
                outcome => break outcome,
            }
        };
        match outcome {
            Ok(result) => {
                assert!(
                    result.halt_reason != HaltReason::LimitReached || engine.is_halted(),
                    "corpus exceeded {RUN_LIMIT} firings; refusing to bless non-quiescence"
                );
            }
            Err(error) => {
                observation.phase = "run".into();
                observation.diagnostics.push(error.to_string());
            }
        }
        drain(&mut engine, &mut observation);
        if observation.phase != "complete" {
            return Some(observation);
        }
    }
    observe_commands(engine, &case.commands, mode, observation)
}

/// Execute the top-level commands that follow the runs of a program.
fn observe_commands(
    mut engine: Engine,
    commands: &[String],
    mode: Mode,
    mut observation: Observation,
) -> Option<Observation> {
    if let (Some(format), false) = (mode.restore, commands.is_empty()) {
        engine = match restored(&engine, format)? {
            Ok(engine) => engine,
            Err(error) => return Some(observation.failed("restore", error)),
        };
    }
    for command in commands {
        let result = execute_command(&mut engine, command);
        drain(&mut engine, &mut observation);
        // Like CLIPS, go on with the next command after a failed one.
        observation.diagnostics.extend(result.err());
    }
    Some(observation)
}

/// Execute a construct or expression as a command at the CLIPS prompt.
fn execute_command(engine: &mut Engine, command: &str) -> Result<(), String> {
    const CONSTRUCTS: &[&str] = &[
        "defrule",
        "deftemplate",
        "deffacts",
        "deffunction",
        "defglobal",
        "defgeneric",
        "defmethod",
        "defmodule",
    ];
    let head = command.trim_start_matches('(').split_whitespace().next();
    if head.is_some_and(|head| CONSTRUCTS.contains(&head)) {
        engine.load_str(command).map(|_| ()).map_err(|errors| {
            let errors: Vec<_> = errors.iter().map(ToString::to_string).collect();
            errors.join("\n")
        })
    } else {
        engine
            .eval_str(command)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// Whether Ferric's observation agrees with the CLIPS golden. `ordered`
/// false compares the printed lines as a multiset.
///
/// A program that succeeds must print the golden byte for byte, including the
/// place of each recoverable notice in the program's output. After a run-time
/// error the output must be the golden without its diagnostics, whose text
/// Ferric words differently, and every notice that Ferric does print must be
/// one of them, in their order.
fn conforms(
    error: Option<ErrorPhase>,
    expected: &[u8],
    actual: &Observation,
    ordered: bool,
) -> bool {
    fn lines(bytes: &[u8]) -> Vec<&[u8]> {
        let mut lines: Vec<_> = bytes.split_inclusive(|&byte| byte == b'\n').collect();
        lines.sort_unstable();
        lines
    }
    // Compare bytes, so a golden that is not valid UTF-8 never matches.
    let printed = |expected: &[u8], actual: &[u8]| {
        if ordered {
            actual == expected
        } else {
            lines(actual) == lines(expected)
        }
    };
    let stream = actual.stream.as_bytes();
    match error {
        None => {
            actual.phase == "complete" && actual.diagnostics.is_empty() && printed(expected, stream)
        }
        Some(ErrorPhase::Load) => actual.phase == "load",
        Some(ErrorPhase::Run) => {
            let (expected, mut diagnostics) = split_diagnostics(expected);
            let (output, mut notices) = split_diagnostics(stream);
            if !ordered {
                diagnostics.sort_unstable();
                notices.sort_unstable();
            }
            let mut diagnostics = diagnostics.iter();
            matches!(actual.phase.as_str(), "complete" | "run")
                && !actual.diagnostics.is_empty()
                && printed(&expected, &output)
                && notices
                    .iter()
                    .all(|notice| diagnostics.any(|diagnostic| diagnostic == notice))
        }
    }
}

fn fixture_files(directory: &Path, root: &Path, paths: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            fixture_files(&path, root, paths);
        } else if path.extension().is_some_and(|ext| ext == "clp") {
            let relative = path.strip_prefix(root).unwrap();
            let manifest_path = relative
                .components()
                .map(|component| component.as_os_str().to_str().unwrap())
                .collect::<Vec<_>>()
                .join("/");
            paths.insert(manifest_path);
        }
    }
}

/// The runner strips only listed run-time diagnostics; an unlisted code would
/// otherwise surface as an unexplained output mismatch.
fn assert_run_diagnostics_are_listed(case: &Case, expected: &[u8]) {
    for line in expected.split(|&byte| byte == b'\n') {
        if is_diagnostic(line) && !line.starts_with(SCANNER_NOTICE) {
            let code = line.split(|&byte| byte == b' ').next().unwrap_or(line);
            assert_eq!(
                diagnostic_offset(line),
                Some(0),
                "{}: run-time diagnostic {} is not listed in diagnostic_offset",
                case.path,
                String::from_utf8_lossy(code)
            );
        }
    }
}

impl Case {
    /// Whether the reference check accepts recoverable notices in the golden.
    fn has_recoverable_notices(&self) -> bool {
        self.recoverable_fact_notices
            || self.recoverable_control_notices
            || self.recoverable_random_notices
            || self.recoverable_build_notices
            || self.recoverable_introspection_notices
            || self.recoverable_relation_notices
    }
}

#[test]
fn manifest_covers_every_program() {
    let manifest = manifest();
    assert_eq!(manifest.schema_version, 1);
    assert!(manifest.reference["version"]
        .as_str()
        .unwrap()
        .starts_with("6.30"));
    let root = corpus_root();
    let mut actual = BTreeSet::new();
    fixture_files(&root, &root, &mut actual);
    let mut registered = BTreeSet::new();
    for case in &manifest.cases {
        assert!(
            registered.insert(case.path.clone()),
            "duplicate {}",
            case.path
        );
        assert!(Path::new(&case.path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_))));
        assert!(matches!(
            case.level.as_str(),
            "basic" | "boundary" | "interaction"
        ));
        assert!(
            !case.covers.is_empty(),
            "missing coverage tags: {}",
            case.path
        );
        let fewest = usize::from(case.commands.is_empty());
        assert!((fewest..=3).contains(&case.resets), "{}", case.path);
        for command in &case.commands {
            assert!(
                command.starts_with('(')
                    && command.ends_with(')')
                    && !command.contains(['\r', '\n']),
                "{}: each command must be one parenthesized line",
                case.path
            );
        }
        assert!(
            case.commands.is_empty() || case.error != Some(ErrorPhase::Load),
            "a load error case has no commands: {}",
            case.path
        );
        let oracle = root.join(&case.path).with_extension("out");
        assert!(oracle.is_file(), "missing oracle for {}", case.path);
        let expected = std::fs::read(&oracle).unwrap();
        assert!(
            !expected.is_empty() && expected.ends_with(b"\n"),
            "empty/vacuous oracle: {}",
            case.path
        );
        assert!(
            case.error.is_none() || !case.has_recoverable_notices(),
            "recoverable notices require success: {}",
            case.path
        );
        assert_eq!(
            case.error.is_some() || case.has_recoverable_notices(),
            has_diagnostic(&expected),
            "a golden has a CLIPS diagnostic exactly when its case declares an \
             error phase or recoverable notices: {}",
            case.path
        );
        if case.error == Some(ErrorPhase::Run) {
            assert_run_diagnostics_are_listed(case, &expected);
        }
        if root.join(&case.path).with_extension("in").is_file() {
            assert_eq!(case.resets, 1, "input replay across resets is not defined");
        }
        if let Some(gap) = &case.gap {
            assert!(!gap.summary.is_empty());
            assert!(!gap.issues.is_empty(), "untracked gap: {}", case.path);
            for issue in &gap.issues {
                assert!(issue.starts_with("https://github.com/plx/ferric-rules/issues/"));
                assert!(issue.rsplit('/').next().unwrap().parse::<u64>().is_ok());
            }
        }
    }
    assert!(!registered.is_empty());
    assert_eq!(
        actual, registered,
        "every .clp must be registered exactly once"
    );
}

/// A selected corpus program with its source, input and CLIPS golden.
struct Program {
    case: Case,
    source: String,
    input: Option<String>,
    expected: Vec<u8>,
}

/// The programs `FERRIC_CORPUS_FILTER` and `FERRIC_CORPUS_LEVEL` select.
fn selected_programs() -> Vec<Program> {
    let root = corpus_root();
    let filter = std::env::var("FERRIC_CORPUS_FILTER").unwrap_or_default();
    let level = std::env::var("FERRIC_CORPUS_LEVEL").unwrap_or_default();
    assert!(
        matches!(level.as_str(), "" | "basic" | "boundary" | "interaction"),
        "unknown FERRIC_CORPUS_LEVEL: {level:?}"
    );
    let programs: Vec<_> = manifest()
        .cases
        .into_iter()
        .filter(|case| case.path.contains(&filter) && (level.is_empty() || case.level == level))
        .map(|case| {
            let input_path = root.join(&case.path).with_extension("in");
            let golden = std::fs::read(root.join(&case.path).with_extension("out")).unwrap();
            Program {
                source: std::fs::read_to_string(root.join(&case.path)).unwrap(),
                input: input_path
                    .is_file()
                    .then(|| std::fs::read_to_string(input_path).unwrap()),
                expected: if case.recoverable_build_notices {
                    normalize_clips_build_notices(&golden)
                } else {
                    golden
                },
                case,
            }
        })
        .collect();
    assert!(
        !programs.is_empty(),
        "filter {filter:?}, level {level:?} matched no cases"
    );
    programs
}

impl Program {
    fn observe(&self, mode: Mode) -> Option<Observation> {
        let mut observation = observe(&self.case, &self.source, self.input.as_deref(), mode)?;
        if self.case.recoverable_build_notices {
            observation.stream = normalize_ferric_build_notices(&observation.stream);
        }
        Some(observation)
    }

    /// Whether the program runs, and conforms, without replay.
    fn conforming(&self) -> bool {
        self.case.gap.is_none()
            && self.case.error != Some(ErrorPhase::Load)
            && conforms(
                self.case.error,
                &self.expected,
                &self.observe(NORMAL).unwrap(),
                true,
            )
    }
}

#[test]
fn characterize_corpus() {
    let mut status = CorpusStatus::start();
    let mut failures = Vec::new();
    let mut report = serde_json::Map::new();
    let (mut passing, mut gaps) = (0, 0);
    let programs = selected_programs();
    status.select(&programs);
    for program in programs {
        let case = &program.case;
        let actual = program.observe(NORMAL).unwrap();
        report.insert(case.path.clone(), serde_json::to_value(&actual).unwrap());
        let matches = conforms(case.error, &program.expected, &actual, true);
        status.record(
            &case.path,
            verdict(
                matches,
                case.gap.as_ref().map(|gap| actual.is(&gap.observed)),
            ),
        );
        if let Some(gap) = &case.gap {
            gaps += 1;
            if matches {
                failures.push(format!(
                    "{}: unexpected CLIPS match; remove/update gap {}",
                    case.path,
                    gap.issues.join(", ")
                ));
            } else if !actual.is(&gap.observed) {
                failures.push(format!(
                    "{}: characterization changed ({})\nexpected {:#?}\nactual {actual:#?}",
                    case.path,
                    gap.issues.join(", "),
                    gap.observed
                ));
            }
            continue;
        }
        passing += 1;
        if !matches {
            failures.push(format!(
                "{}: CLIPS mismatch\nexpected {:?}\nactual {actual:#?}",
                case.path,
                String::from_utf8_lossy(&program.expected),
            ));
        }
    }
    let serialized = serde_json::to_vec_pretty(&report).unwrap();
    if let Ok(path) = std::env::var("FERRIC_CORPUS_REPORT") {
        std::fs::write(path, &serialized).unwrap();
    }
    status.value["observations_sha256"] = format!("{:x}", Sha256::digest(serialized)).into();
    status.finish();
    eprintln!("corpus: {passing} conformance cases, {gaps} characterized gaps");
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Keep the historical raw observation report separate from verdict metadata.
struct CorpusStatus {
    path: Option<PathBuf>,
    value: serde_json::Value,
}

impl CorpusStatus {
    fn start() -> Self {
        let mut status = Self {
            path: std::env::var_os("FERRIC_CORPUS_STATUS").map(PathBuf::from),
            value: serde_json::json!({
                "schema": "ferric.compat-corpus-status", "version": 1,
                "run_id": std::env::var("FERRIC_CORPUS_RUN_ID").ok(),
                "revision": null, "manifest_sha256": null, "scope": "characterization",
                "selection": {
                    "filter": std::env::var("FERRIC_CORPUS_FILTER").unwrap_or_default(),
                    "level": std::env::var("FERRIC_CORPUS_LEVEL").ok().filter(|s| !s.is_empty()),
                    "paths": [],
                },
                "complete": false, "status": "incomplete", "results": {}, "failures": [],
            }),
        };
        // An early manifest/read/selection panic leaves an explicitly incomplete file.
        status.write();
        if status.path.is_some() {
            let output = std::process::Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .output()
                .expect("read corpus candidate revision");
            assert!(output.status.success(), "read corpus candidate revision");
            let revision = String::from_utf8(output.stdout).unwrap().trim().to_owned();
            status.value["revision"] = revision.clone().into();
            let bytes = std::fs::read(corpus_root().join("manifest.json")).unwrap();
            status.value["manifest_sha256"] = format!("{:x}", Sha256::digest(bytes)).into();
            let mut files = serde_json::Map::new();
            for case in manifest().cases {
                for extension in ["clp", "out", "in"] {
                    let relative = Path::new(&case.path).with_extension(extension);
                    let file = corpus_root().join(&relative);
                    let hash = if extension != "in" || file.exists() {
                        let bytes = std::fs::read(file).unwrap();
                        serde_json::Value::String(format!("{:x}", Sha256::digest(bytes)))
                    } else {
                        serde_json::Value::Null
                    };
                    files.insert(relative.to_str().unwrap().replace('\\', "/"), hash);
                }
            }
            status.value["files_sha256"] =
                format!("{:x}", Sha256::digest(serde_json::to_vec(&files).unwrap())).into();
            status.write();
            if let Ok(expected) = std::env::var("FERRIC_CORPUS_REVISION") {
                assert_eq!(
                    revision, expected,
                    "corpus checkout differs from requested revision"
                );
            }
        }
        status
    }

    fn select(&mut self, programs: &[Program]) {
        self.value["selection"]["paths"] = programs
            .iter()
            .map(|program| serde_json::Value::String(program.case.path.clone()))
            .collect();
        self.write();
    }

    fn record(&mut self, path: &str, result: serde_json::Value) {
        if result["accepted"] == false {
            self.value["failures"]
                .as_array_mut()
                .unwrap()
                .push(path.into());
        }
        self.value["results"][path] = result;
    }

    fn finish(&mut self) {
        self.value["complete"] = true.into();
        self.value["status"] = if self.value["failures"].as_array().unwrap().is_empty() {
            "passed"
        } else {
            "failed"
        }
        .into();
        self.write();
    }

    fn write(&self) {
        if let Some(path) = &self.path {
            let temporary = path.with_extension("status.tmp");
            std::fs::write(&temporary, serde_json::to_vec_pretty(&self.value).unwrap()).unwrap();
            std::fs::rename(temporary, path).unwrap();
        }
    }
}

fn verdict(conforms: bool, unchanged_gap: Option<bool>) -> serde_json::Value {
    let verdict = match (conforms, unchanged_gap) {
        (true, None) => "conformance",
        (false, None) => "mismatch",
        (true, Some(_)) => "unexpected_fix",
        (false, Some(true)) => "known_gap",
        (false, Some(false)) => "gap_changed",
    };
    serde_json::json!({
        "verdict": verdict, "conforms": conforms,
        "accepted": matches!(verdict, "conformance" | "known_gap"),
    })
}

#[test]
fn corpus_status_distinguishes_conformance_from_accepted_gaps() {
    for (conforms, gap, expected, accepted) in [
        (true, None, "conformance", true),
        (false, None, "mismatch", false),
        (true, Some(false), "unexpected_fix", false),
        (false, Some(true), "known_gap", true),
        (false, Some(false), "gap_changed", false),
    ] {
        let result = verdict(conforms, gap);
        assert_eq!(result["verdict"], expected);
        assert_eq!(result["conforms"], conforms);
        assert_eq!(result["accepted"], accepted);
    }
}

/// Replay every conforming program in the given modes. A program that does
/// not conform without replay is reported by `characterize_corpus` instead.
fn replay(modes: &[Mode]) {
    let mut failures = Vec::new();
    let mut replayed = 0;
    for program in selected_programs() {
        if !program.conforming() {
            continue;
        }
        for &mode in modes {
            let Some(replay) = program.observe(mode) else {
                continue;
            };
            replayed += 1;
            if !conforms(
                program.case.error,
                &program.expected,
                &replay,
                !mode.late_rules,
            ) {
                failures.push(format!(
                    "{}: {mode:?} replay mismatch\n{replay:#?}",
                    program.case.path
                ));
            }
        }
    }
    eprintln!("corpus: {replayed} replays");
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn replay_after_snapshot_restores() {
    let modes: Vec<_> = SerializationFormat::ALL
        .iter()
        .map(|&format| Mode {
            late_rules: false,
            restore: Some(format),
        })
        .collect();
    replay(&modes);
}

#[test]
fn replay_with_rules_loaded_after_reset() {
    let modes: Vec<_> = std::iter::once(None)
        .chain(SerializationFormat::ALL.iter().copied().map(Some))
        .map(|restore| Mode {
            late_rules: true,
            restore,
        })
        .collect();
    replay(&modes);
}

#[test]
fn run_error_split_preserves_exact_partial_output() {
    let (output, diagnostics) = split_diagnostics(
        b"ready\nprefix \xff [ARGACCES5] invalid operand\n\
          [PRCCODE4] Execution halted.\n",
    );
    assert_eq!(output, b"ready\nprefix \xff ");
    assert_eq!(
        diagnostics,
        [
            b"[ARGACCES5] invalid operand\n".as_slice(),
            b"[PRCCODE4] Execution halted.\n",
        ]
    );
}

#[test]
fn run_error_split_covers_verified_math_and_multifield_diagnostics() {
    for code in ["EMATHFUN1", "EMATHFUN2", "EMATHFUN3", "MULTIFUN1"] {
        let output = format!("prefix [{code}] runtime failure\n[PRCCODE4] Execution halted.\n");
        assert_eq!(split_diagnostics(output.as_bytes()).0, b"prefix ", "{code}");
    }
}

#[test]
fn run_error_split_preserves_other_bracket_text() {
    let scanner = "prefix [SCANNER1] WARNING: Over or underflow of long long integer.\ntail\n";
    for literal in [
        "[USER123] literal\nprefix [USER123] literal\n[USER123]\n\
         [lower1] literal\n[CODE] literal\n[CODE1]\tliteral\n",
        "[PRNTUTIL1] literal\nprefix [PRNTUTIL1] Unable to find fact f-9.\n\
         [PRNTUTIL1] Unable to find deftemplate\n",
        "prefix:\n[USER123] literal\n[EXPRNPSR3]\tliteral\n\
         [PRCDRPSR2]\ninline [PRNTUTIL2]literal\n",
        scanner,
    ] {
        assert_eq!(
            split_diagnostics(literal.as_bytes()),
            (literal.as_bytes().to_vec(), Vec::new())
        );
    }
}

#[test]
fn run_error_split_covers_query_target_errors() {
    let output = b"before[PRNTUTIL1] Unable to find deftemplate missing in function any-factp.\n\n\
        [PRNTUTIL2] Syntax Error:  Check appropriate syntax for fact-set query class restrictions.\n\
        [PRCCODE4] Execution halted during the actions of defrule query.\n";
    let (output, diagnostics) = split_diagnostics(output);
    assert_eq!(output, b"before");
    assert_eq!(diagnostics.len(), 3);
}

#[test]
fn run_error_split_covers_a_message_on_its_own_line() {
    let output =
        b"before\n\n[GLOBLPSR1] \nGlobal variable ?*x* was referenced, but is not defined.\n\
        after\n";
    let (output, diagnostics) = split_diagnostics(output);
    assert_eq!(output, b"before\nafter\n");
    assert_eq!(diagnostics, [b"[GLOBLPSR1] \n".to_vec()]);
}

#[test]
fn run_error_split_covers_the_construct_of_a_load_error() {
    let output = b"before\n\n[EXPRNPSR2] Expected a constant, variable, or expression.\n\nERROR:\n\
        (defrule MAIN::bad\n   (zork 1)\n   =>\n   (if )\nERROR:\n(after)\n   indented\n";
    let (output, diagnostics) = split_diagnostics(output);
    assert_eq!(output, b"before\n(after)\n   indented\n");
    assert_eq!(diagnostics.len(), 1);
}

#[test]
fn run_error_split_covers_the_location_of_a_condition_error() {
    let output =
        b"feed\n[ARGACCES5] Function progn$ expected argument #1 to be of type multifield\n\n\
        [DRIVE1] This error occurred in the join network\n   Problem resides in associated join\n\
        \x20     Of pattern #1 in rule looped\n\n   indented\n\
        [ARGACCES5] Function > expected argument #1 to be of type integer or float\n\n\
        [FACTMCH1] This error occurred in the fact pattern network\n\
        \x20  Currently active fact: (item b)\n   Problem resides in field #1\n\
        \x20     Of pattern #1 in rule looped\n\nfed\n";
    let (output, diagnostics) = split_diagnostics(output);
    assert_eq!(output, b"feed\n   indented\nfed\n");
    assert_eq!(diagnostics.len(), 4);
}

#[test]
fn run_error_split_removes_only_a_parser_diagnostic_leading_newline() {
    for code in ["EXPRNPSR3", "PRCDRPSR2", "PRNTUTIL2"] {
        for prefix in ["prefix:", "prefix:\n"] {
            let output = format!("{prefix}\n[{code}] parser failure\n[PRCCODE4] halted\n");
            assert_eq!(
                split_diagnostics(output.as_bytes()).0,
                prefix.as_bytes(),
                "{code}"
            );
        }
    }
}

fn completed(stream: &str, diagnostics: &[&str]) -> Observation {
    Observation {
        phase: "complete".into(),
        output: String::new(),
        notices: String::new(),
        diagnostics: diagnostics.iter().map(ToString::to_string).collect(),
        stream: stream.into(),
    }
}

/// A successful program reproduces the text, count, order and place of every
/// recoverable notice.
#[test]
fn recoverable_notices_compare_in_place() {
    const CLEAR: &str = "[CONSTRCT1] Some constructs are still in use. Clear cannot continue.\n";
    const FACT: &str = "[PRNTUTIL1] Unable to find fact f-9.\n";
    let golden = format!("a\nclear:[{CLEAR}]\nfind:[{FACT}FALSE]\n");
    let matches = |stream: &str| conforms(None, golden.as_bytes(), &completed(stream, &[]), true);
    assert!(matches(&golden));
    for (change, stream) in [
        ("missing", golden.replace(CLEAR, "")),
        ("repeated", golden.replace(CLEAR, &CLEAR.repeat(2))),
        ("reworded", golden.replace("f-9", "f-8")),
        (
            "reordered",
            format!("a\nclear:[{FACT}]\nfind:[{CLEAR}FALSE]\n"),
        ),
        ("moved", format!("a\n{CLEAR}clear:[]\nfind:[{FACT}FALSE]\n")),
    ] {
        assert!(!matches(&stream), "{change} notice was accepted");
    }
    assert!(!conforms(
        None,
        golden.as_bytes(),
        &completed(&golden, &["action error"]),
        true
    ));
}

/// After a run-time error Ferric may omit CLIPS's diagnostics, but it prints
/// the same output and no notice that CLIPS does not.
#[test]
fn run_errors_accept_only_notices_from_the_golden() {
    let golden = "a:[ARGACCES5] one\nFALSE\nb:[ARGACCES5] two\n[PRCCODE4] Execution halted.\n";
    let matches = |stream: &str, diagnostics: &[&str], ordered| {
        conforms(
            Some(ErrorPhase::Run),
            golden.as_bytes(),
            &completed(stream, diagnostics),
            ordered,
        )
    };
    for ordered in [true, false] {
        assert!(matches("a:FALSE\nb:", &["error"], ordered));
        assert!(matches("a:[ARGACCES5] one\nFALSE\nb:", &["error"], ordered));
        assert!(!matches("a:FALSE\nb:", &[], ordered), "no reported error");
        assert!(!matches("a:FALSE\n", &["error"], ordered));
        assert!(!matches(
            "a:[ARGACCES5] three\nFALSE\nb:",
            &["error"],
            ordered
        ));
        assert!(!matches(
            "a:[ARGACCES5] one\n[ARGACCES5] one\nFALSE\nb:",
            &["error"],
            ordered
        ));
    }
    let reordered = "a:[ARGACCES5] two\nFALSE\nb:[ARGACCES5] one\n";
    assert!(!matches(reordered, &["error"], true));
    assert!(matches(reordered, &["error"], false));
}

#[test]
fn only_declared_diagnostics_are_allowed_in_goldens() {
    for golden in [
        b"before:[PRNTUTIL1] Unable to find fact f-9.\nFALSE\n".as_slice(),
        b"[CONSTRCT1] Some constructs are still in use. Clear cannot continue.\n",
        b"\n[SCANNER1] Encountered End-Of-File while scanning a string\n[PRCCODE4] halted\n",
    ] {
        assert!(has_diagnostic(golden));
    }
    for golden in [
        b"plain [USER123]\n[lower1] text\n[CODE] text\n".as_slice(),
        b"x[SCANNER1] WARNING: Over or underflow of long long integer.\n",
    ] {
        assert!(!has_diagnostic(golden));
    }
}

#[test]
fn golden_build_notices_normalize_in_place() {
    let in_use = |kind| format!("[CSTRCPSR4] Cannot redefine {kind} p while it is in use.\n");
    let conflict = |kind| {
        format!("[CSTRCPSR3] Cannot define {kind} p because of an import/export conflict.\n")
    };
    for (line, echo) in [
        (in_use("deftemplate"), "deftemplate MAIN::p"),
        (in_use("deffacts"), "deffacts MAIN::p"),
        (in_use("defmodule"), "defmodule p"),
        (conflict("deftemplate"), "deftemplate MAIN::p"),
        (conflict("deffunction"), "deffunction MAIN::p"),
        (conflict("defgeneric"), "defgeneric MAIN::p"),
        (conflict("defglobal"), "defglobal MAIN ?*p* "),
    ] {
        let block = format!("\n{line}\nERROR:\n({echo}\n");
        let golden = |notice: &str| format!("before{notice}<Fact-1>\n{notice}after\n");
        assert_eq!(
            normalize_clips_build_notices(golden(&block).as_bytes()),
            golden(&line).as_bytes()
        );
    }
    for near_match in [
        b"\n[CSTRCPSR4] Cannot redefine deftemplate p while it is in use.\n\nERROR:\n(deftemplate MAIN::q\n".as_slice(),
        b"\n[CSTRCPSR4] Cannot redefine deftemplate p while it is in use.\n\nERROR:\n(deftemplate p\n",
        b"\n[CSTRCPSR4] Cannot redefine deffacts p while it is in use.\n\nERROR:\n(deftemplate MAIN::p\n",
        b"\n[CSTRCPSR4] Cannot redefine defrule p while it is in use.\n\nERROR:\n(defrule MAIN::p\n",
        b"\n[CSTRCPSR4] Cannot redefine deftemplate p while it is in use.\n",
        b"\n[CSTRCPSR4] Cannot redefine defmodule p while it is in use.\n\nERROR:\n(defmodule MAIN::p\n",
        b"\n[CSTRCPSR3] Cannot define deftemplate p because of an import/export conflict.\n\nERROR:\n(deftemplate MAIN::q\n",
        b"\n[CSTRCPSR3] Cannot define deffacts p because of an import/export conflict.\n\nERROR:\n(deffacts MAIN::p\n",
        b"\n[CSTRCPSR4] Cannot redefine deffunction p while it is in use.\n\nERROR:\n(deffunction MAIN::p\n",
    ] {
        assert_eq!(normalize_clips_build_notices(near_match), near_match);
    }
}

#[test]
fn ferric_build_rejections_normalize_to_their_clips_notice() {
    let notices = "compile error: [CSTRCPSR4] cannot redefine template `p` while it is in use by facts or constructs at line 1, column 1\n\
        compile error: cannot define template `q` while its ordered relation is in use by facts or constructs at line 1, column 1\n\
        compile error: unknown template `q` at line 1, column 1\n\
        compile error: cannot define template `q` while its ordered relation is in use by facts or constructs\n";
    assert_eq!(
        normalize_ferric_build_notices(notices),
        "[CSTRCPSR4] Cannot redefine deftemplate p while it is in use.\n\
        [CSTRCPSR4] Cannot redefine deftemplate q while it is in use.\n\
        compile error: unknown template `q` at line 1, column 1\n\
        compile error: cannot define template `q` while its ordered relation is in use by facts or constructs\n"
    );
}
