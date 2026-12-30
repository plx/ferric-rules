//! End-to-end shell behavior, including process streams and real fact files.

mod program;

use std::fmt::Write as _;
use std::io::Write;
use std::process::{Command, Output, Stdio};

use program::ferric_program;

fn invoke(args: &[&str], input: &str, directory: &std::path::Path) -> Output {
    invoke_with(
        Command::new(ferric_program())
            .args(args)
            .env_remove("HOME")
            // rustyline prompts on piped stdin when TERM is dumb, cons25 or
            // emacs; keep the asserted output independent of the caller's
            // terminal.
            .env_remove("TERM"),
        input.as_bytes(),
        directory,
    )
}

/// Run `command` with `input` on a pipe. `ferric run` reads stdin only on
/// demand, so a program that never reads may exit and close the pipe before
/// the write completes.
fn invoke_with(command: &mut Command, input: &[u8], directory: &std::path::Path) -> Output {
    let mut child = command
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(input) {
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error}");
    }
    child.wait_with_output().unwrap()
}

/// Spawn `ferric run program.clp` with piped stdio; the caller owns stdin.
fn spawn_run(directory: &std::path::Path, source: &str) -> std::process::Child {
    spawn_run_with(directory, source, &["run", "program.clp"])
}

/// Spawn `ferric` with `args` after writing `source` to `program.clp`.
fn spawn_run_with(directory: &std::path::Path, source: &str, args: &[&str]) -> std::process::Child {
    std::fs::write(directory.join("program.clp"), source).unwrap();
    Command::new(ferric_program())
        .args(args)
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn run(source: &str, input: &str, json: bool) -> Output {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("program.clp"), source).unwrap();
    let args = if json {
        vec!["run", "--json", "program.clp"]
    } else {
        vec!["run", "program.clp"]
    };
    invoke(&args, input, directory.path())
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn successful(output: &Output) {
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn run_reads_stdin_on_demand_and_preserves_lines_and_eof() {
    let output = run(
        r#"(defglobal ?*first* = (read))
        (defrule ask =>
          (printout t "first=" ?*first* ";n=" (read) ";line=[" (readline)
            "];last=[" (readline) "];eof=" (read) crlf))"#,
        // The initializer reads at load and again at the reset.
        "1 discarded\r\n17 discarded\r\n42 discarded\r\n\r\nlast line",
        false,
    );
    successful(&output);
    assert_eq!(
        stdout(&output),
        "first=17;n=42;line=[];last=[last line];eof=EOF\n"
    );
}

#[test]
fn run_without_reads_finishes_while_the_stdin_pipe_stays_open() {
    let directory = tempfile::tempdir().unwrap();
    let mut child = spawn_run(
        directory.path(),
        "(defrule hello => (printout t \"hello\" crlf))",
    );
    // Hold the write end open: nothing ever sends EOF.
    let stdin = child.stdin.take().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("ferric run waited for stdin although the program never reads");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(status.success(), "{output:?}");
    assert_eq!(stdout(&output), "hello\n");
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// Drive a prompt-then-read program as an interactive caller would: wait for
/// the prompt before supplying the line it asks for. CLIPS 6.30 writes the
/// prompt to a piped stdout before it blocks on the read.
fn prompt_reaches_stdout_before_the_read_blocks(args: &[&str]) {
    use std::io::BufRead;

    let directory = tempfile::tempdir().unwrap();
    let mut child = spawn_run_with(
        directory.path(),
        r#"(defrule go
             => (printout t "ready" crlf)
                (bind ?x (readline))
                (printout t "got " ?x crlf))"#,
        args,
    );
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines() {
            if sender.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let timeout = std::time::Duration::from_secs(10);
    let Ok(prompt) = receiver.recv_timeout(timeout) else {
        child.kill().unwrap();
        child.wait().unwrap();
        panic!("ferric run held back its prompt while waiting for stdin");
    };
    assert_eq!(prompt, "ready");
    stdin.write_all(b"hello\n").unwrap();
    drop(stdin);
    assert_eq!(receiver.recv_timeout(timeout).unwrap(), "got hello");
    let output = child.wait_with_output().unwrap();
    reader.join().unwrap();
    assert!(receiver.try_recv().is_err(), "output was delivered twice");
    successful(&output);
}

#[test]
fn run_prints_a_prompt_before_blocking_on_stdin() {
    prompt_reaches_stdout_before_the_read_blocks(&["run", "program.clp"]);
}

#[test]
fn json_run_prints_a_prompt_before_blocking_on_stdin() {
    prompt_reaches_stdout_before_the_read_blocks(&["run", "--json", "program.clp"]);
}

#[cfg(unix)]
#[test]
fn run_leaves_unread_stdin_for_the_next_reader() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("noread.clp"),
        "(defrule hello => (printout t \"ran\" crlf))",
    )
    .unwrap();
    let output = invoke_with(
        Command::new("sh").args([
            "-c",
            "\"$0\" run noread.clp; cat",
            ferric_program().to_str().unwrap(),
        ]),
        b"a\nb\n",
        directory.path(),
    );
    successful(&output);
    assert_eq!(stdout(&output), "ran\na\nb\n");
}

#[test]
fn invalid_utf8_stdin_fails_neither_unread_runs_nor_reads() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("program.clp"),
        "(defrule hello => (printout t \"ran\" crlf))",
    )
    .unwrap();
    let mut command = Command::new(ferric_program());
    command.args(["run", "program.clp"]);
    let output = invoke_with(&mut command, b"\xff\xfe\n", directory.path());
    successful(&output);
    assert_eq!(stdout(&output), "ran\n");

    // A read reaching invalid input warns once and then sees end of input.
    std::fs::write(
        directory.path().join("program.clp"),
        "(defrule ask => (printout t (readline) \"|\" (read) crlf))",
    )
    .unwrap();
    let output = invoke_with(&mut command, b"\xff\xfe\nlater\n", directory.path());
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stdout(&output), "EOF|EOF\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.matches("reading stdin").count(), 1, "{stderr}");
}

#[test]
fn all_standard_channels_keep_source_order_and_json_stderr_stays_clean() {
    let channels = [
        "t", "stdin", "stdout", "stderr", "wclips", "wdialog", "wdisplay", "werror", "wtrace",
        "wwarning",
    ];
    let mut source = String::from("(defrule emit =>");
    let mut expected = String::new();
    for channel in channels {
        write!(
            source,
            " (printout {channel} \"{channel}|\") (printout t \"t|\")"
        )
        .unwrap();
        write!(expected, "{channel}|t|").unwrap();
    }
    source.push(')');
    for json in [false, true] {
        let output = run(&source, "", json);
        successful(&output);
        assert_eq!(stdout(&output), expected);
    }
}

#[test]
fn run_accepts_batch_preamble_watch_items_that_produce_no_trace() {
    // Manners-style batch files open with these CLIPS watch items.
    let output = run(
        "(unwatch compilations) (watch statistics) (defrule r => (printout t ok crlf)) (reset) (run)",
        "",
        false,
    );
    successful(&output);
    assert_eq!(stdout(&output), "ok\n");
}

#[test]
fn procedural_files_execute_once_and_assertions_survive_without_implicit_reset() {
    let output = run(
        r"(defrule r (p ?x) => (printout t ?x crlf))
        (reset) (assert (p 7)) (run)",
        "",
        false,
    );
    successful(&output);
    assert_eq!(stdout(&output), "7\n");
    let output = run(
        r#"(defrule r => (printout t "unexpected")) (reset)"#,
        "",
        false,
    );
    successful(&output);
    assert_eq!(stdout(&output), "");
    let output = run(
        r#"(defrule r => (printout t "(reset) is only text"))"#,
        "",
        false,
    );
    successful(&output);
    assert_eq!(stdout(&output), "(reset) is only text");
}

#[test]
fn output_survives_reset_load_failure_and_evaluation_failure() {
    let output = run(
        r#"(printout stdout "before|") (reset) (printout werror "after")"#,
        "",
        false,
    );
    successful(&output);
    assert_eq!(stdout(&output), "before|after");
    let output = run(r#"(progn (printout wwarning "prefix") (/ 1 0))"#, "", true);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(stdout(&output), "prefix");
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        let diagnostic: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(diagnostic["command"], "run");
    }
    let output = run(
        r#"(defglobal ?*x* = (progn (printout stdout "loaded") 1)) (deftemplate broken (unknown x))"#,
        "",
        false,
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(stdout(&output), "loaded");
}

/// As in CLIPS 6.30, whether the shell or the engine handles the command.
#[test]
fn top_level_commands_write_one_notice_for_each_saturated_integer() {
    let notice = "[SCANNER1] WARNING: Over or underflow of long long integer.\n";
    let output = run(
        "(defrule r => (printout t fired crlf))
         (reset) (run 99999999999999999999) (run 9223372036854775807)
         (printout t 99999999999999999999 crlf)",
        "",
        false,
    );
    successful(&output);
    assert_eq!(
        stdout(&output),
        format!("{notice}fired\n{notice}9223372036854775807\n")
    );
}

#[test]
fn script_syntax_is_checked_before_effects_and_runtime_locations_are_preserved() {
    let output = run("(printout t prefix)\n(", "", false);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(stdout(&output), "");
    let output = run("(printout t prefix)\n\n  (missing-function)", "", false);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(stdout(&output), "prefix");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("line 3, column 3"),
        "{output:?}"
    );
}

#[test]
fn repl_evaluates_expressions_echoes_values_and_recovers_after_errors() {
    let directory = tempfile::tempdir().unwrap();
    let output = invoke(&["repl"],
        "(printout t \"hi\" crlf)\n(bind ?x 3)\n(+ 1 2)\n(progn (bind ?x 4) (+ ?x 1))\n?x\n(reset)\n(assert (p 9))\n(create$ a \"b\")\ncrlf\n(progn (printout stdout \"partial\") (/ 1 0))\n(+ 5 6)\n( exit ; done\n)\n",
        directory.path());
    assert!(output.status.success(), "{output:?}");
    let out = stdout(&output);
    assert!(out.contains("hi\n3\n3\n5\n"), "{out}");
    assert!(
        out.contains("<Fact-1>\n(a \"b\")\ncrlf\npartial11\n"),
        "{out}"
    );
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(err.contains('x') && err.contains("zero"), "{err}");
}

#[test]
fn watch_observes_transient_facts_and_agenda_inspection_preserves_firing_order() {
    let directory = tempfile::tempdir().unwrap();
    let output = invoke(
        &["repl"],
        r#"
(deftemplate person (slot name) (slot age))
(deffacts init (person (name alice) (age 30)))
(defrule birthday (declare (salience 10)) ?p <- (person (age 30)) => (printout t "before|") (modify ?p (age 31)) (printout stdout "after|"))
(defrule transient => (bind ?f (assert (tmp))) (assert (tmp)) (retract ?f))
(watch facts)
(watch rules)
(reset)
(agenda)
(run)
(facts)
(exit)
"#,
        directory.path(),
    );
    successful(&output);
    let out = stdout(&output);
    assert!(
        !out.contains("template-fact") && !out.contains("922337"),
        "{out}"
    );
    assert!(out.contains("birthday: f-1"), "{out}");
    assert!(out.contains("transient: *"), "{out}");
    assert_eq!(out.matches("==> f-3").count(), 1, "{out}");
    let markers = [
        "FIRE",
        "birthday:",
        "before|",
        "<== f-1",
        "(person (name alice) (age 30))",
        "==> f-2",
        "(person (name alice) (age 31))",
        "after|",
        "FIRE",
        "transient:",
        "==> f-3",
        "(tmp)",
        "<== f-3",
        "(tmp)",
    ];
    let mut rest = out.as_str();
    for marker in markers {
        let index = rest
            .find(marker)
            .unwrap_or_else(|| panic!("missing {marker:?} in {rest:?}"));
        rest = &rest[index + marker.len()..];
    }
    assert!(
        rest.contains("f-2") && rest.contains("(person (name alice) (age 31))"),
        "{rest}"
    );
}

#[test]
fn save_and_load_facts_round_trip_named_slots_escapes_and_multislots() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("facts with spaces.fct");
    let quoted = serde_json::to_string(path.to_str().unwrap()).unwrap();
    let source = format!(
        r#"
(deftemplate person (slot name) (multislot tags))
(reset)
(assert (person (name "a\"b\\c") (tags x "y")))
(assert (person (name empty)))
(assert (ordered 1e20 -0.0 "quote\"slash\\"))
(save-facts {quoted})
(clear)
(deftemplate person (slot name) (multislot tags))
(defrule verified (person (name "a\"b\\c") (tags x "y")) (person (name empty) (tags)) (ordered 1e20 -0.0 "quote\"slash\\") => (printout t "roundtrip verified" crlf))
(load-facts {quoted})
(facts)
(run)
(exit)
"#
    );
    let output = invoke(&["repl"], &source, directory.path());
    successful(&output);
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(
        saved.contains("(person (name \"a\\\"b\\\\c\") (tags x \"y\"))"),
        "{saved}"
    );
    assert!(saved.contains("(person (name empty) (tags))"), "{saved}");
    assert!(
        !saved.contains("(assert") && !saved.contains("template-fact"),
        "{saved}"
    );
    let out = stdout(&output);
    assert!(out.contains("TRUE\nTRUE\n"), "{out}");
    assert!(out.contains("roundtrip verified\n"), "{out}");
    assert!(out.contains("(ordered 1e+20 -0.0"), "{out}");
    assert!(
        out.contains("(person (name") && out.contains("(ordered"),
        "{out}"
    );
}

/// The prompt reads the same tokens as a file. CLIPS 6.30 prints the same values.
#[test]
fn repl_reads_connective_characters_as_symbols() {
    let directory = tempfile::tempdir().unwrap();
    let output = invoke(
        &["repl"],
        "(create$ = : <- => a:b)\n:\n=\n(assert (b =?x : <- 1))\n(assert (m =(+ 1 2)))\n\
         (defrule = (b =?x $?y) => (printout t \"rule \" ?y crlf))\n(run)\n(facts)\n(exit)\n",
        directory.path(),
    );
    successful(&output);
    let out = stdout(&output);
    assert!(
        out.contains(
            "(= : <- => a:b)\n:\n=\n<Fact-1>\n<Fact-2>\nrule (: <- 1)\n\
             f-0     (initial-fact)\nf-1     (b =?x : <- 1)\nf-2     (m 3)\n"
        ),
        "{out}"
    );
}

#[test]
fn repl_reports_load_facts_content_errors_and_keeps_the_loaded_prefix() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("bad.fct"),
        "(p 1) (q 2) (r ?x) (s 3)\n",
    )
    .unwrap();
    let output = invoke(
        &["repl"],
        "(load-facts \"bad.fct\")\n(facts)\n(load-facts \"absent.fct\")\n(+ 1 2)\n(exit)\n",
        directory.path(),
    );
    assert!(output.status.success(), "{output:?}");
    let out = stdout(&output);
    assert!(
        out.contains("f-1     (p 1)\nf-2     (q 2)\nFor a total of 2 facts.\n"),
        "{out}"
    );
    assert!(
        out.contains("unable to open file absent.fct.\nFALSE\n"),
        "{out}"
    );
    assert!(out.contains("3\n"), "{out}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Function load-facts encountered an error"),
        "{stderr}"
    );
}

#[test]
fn repl_routes_whitespace_and_escaped_paths_without_ignoring_extra_arguments() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a\"b\\c.clp");
    std::fs::write(&path, "(deffacts d (loaded))").unwrap();
    let quoted = serde_json::to_string(path.to_str().unwrap()).unwrap();
    let source = format!(
        "( load\n {quoted} )\n( reset ) ( facts )\n(load {quoted} extra)\n(+ 2 3)\n(quit)\n"
    );
    let output = invoke(&["repl"], &source, directory.path());
    assert!(output.status.success(), "{output:?}");
    let out = stdout(&output);
    assert!(out.contains("(loaded)") && out.contains("5\n"), "{out}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("[ARGACCES4] Function load expected exactly 1 argument(s)"),
        "{output:?}"
    );
}

#[test]
fn agenda_lists_module_groups_and_changing_strategy_reorders_pending_activations() {
    let output = run(
        r#"(defrule first => (printout t "first|"))
        (defrule second => (printout t "second|"))
        (defmodule EXTRA)
        (defrule extra =>)
        (reset)
        (printout t "old=" (set-strategy breadth) ";now=" (get-strategy) crlf)
        (agenda *)
        (run)"#,
        "",
        false,
    );
    successful(&output);
    let out = stdout(&output);
    assert!(out.starts_with("old=depth;now=breadth\nMAIN:\n"), "{out}");
    assert!(
        out.contains("EXTRA:\n   0      extra: *\nFor a total of 3 activations.\n"),
        "{out}"
    );
    assert!(out.ends_with("second|first|"), "{out}");
}

#[test]
fn strategy_commands_echo_the_old_and_current_strategy_at_the_prompt() {
    let directory = tempfile::tempdir().unwrap();
    let output = invoke(
        &["repl"],
        "(set-strategy breadth)\n(get-strategy)\n(exit)\n",
        directory.path(),
    );
    successful(&output);
    assert!(stdout(&output).contains("depth\nbreadth\n"), "{output:?}");
}

#[test]
fn source_reset_selects_main_for_the_default_agenda_view() {
    let output = run(
        "(defrule main =>) (defmodule A) (defrule other =>) (reset) (agenda)",
        "",
        false,
    );
    successful(&output);
    assert_eq!(
        stdout(&output),
        "0      main: *\nFor a total of 1 activation.\n"
    );
}

#[test]
fn facts_include_initial_fact_and_rules_list_the_current_module() {
    let directory = tempfile::tempdir().unwrap();
    let output = invoke(
        &["repl"],
        "(defrule first =>)\n(defrule second =>)\n(defmodule EXTRA)\n(defrule third =>)\n\
         (rules)\n(reset)\n(facts)\n(rules)\n(assert (a))\n(facts)\n\
         (clear)\n(facts)\n(rules)\n(defrule only =>)\n(rules)\n(exit)\n",
        directory.path(),
    );
    successful(&output);
    // Each listing's text was taken from CLIPS 6.30 given the same input.
    let expected = "third\nFor a total of 1 defrule.\n\
        f-0     (initial-fact)\nFor a total of 1 fact.\n\
        first\nsecond\nFor a total of 2 defrules.\n\
        <Fact-1>\n\
        f-0     (initial-fact)\nf-1     (a)\nFor a total of 2 facts.\n\
        f-0     (initial-fact)\nFor a total of 1 fact.\n\
        only\nFor a total of 1 defrule.\n";
    let out = stdout(&output);
    assert!(out.ends_with(expected), "{out}");
}

/// The commands of `script` after a common prelude, which ends with a reset.
fn shell_commands(script: &str) -> Output {
    let prelude = r#"
        (defmodule MAIN (export ?ALL))
        (defglobal ?*n* = 1 ?*m* = M ?*x* = 1.5 ?*s* = "str")
        (defglobal ?*one* = (create$ 1) ?*none* = (create$))
        (deffacts d (a) (b))
        (defrule r1 (a) => (printout t "r1" crlf))
        (defrule r2 (b) => (printout t "r2" crlf))
        (defmodule M (import MAIN ?ALL))
        (deftemplate mt (slot x))
        (deffacts md (mt (x 1)))
        (defrule mr (mt) => (printout t "mr" crlf))
        (defmodule EMPTY)
        (reset)
    "#;
    run(&format!("{prelude}{script}"), "", false)
}

/// CLIPS 6.30 prints each expected text for the same commands.
#[test]
fn shell_commands_evaluate_their_arguments() {
    let facts = "f-1     (a)\nf-2     (b)\nf-3     (mt (x 1))\n";
    for (script, expected) in [
        ("(run ?*n*)", "r2\n".to_owned()),
        ("(run (+ 0 1))", "r2\n".to_owned()),
        ("(run ?*x*)", "r2\n".to_owned()),
        ("(run (expand$ (create$ 1)))", "r2\n".to_owned()),
        ("(run (expand$ (create$)))", "r2\nr1\n".to_owned()),
        ("(run $?*one*)", "r2\n".to_owned()),
        ("(run $?*none*)", "r2\nr1\n".to_owned()),
        ("(run -5)", "r2\nr1\n".to_owned()),
        ("(run 0)", "rule firing limit reached\n".to_owned()),
        ("(run 4)", "r2\nr1\nrule firing limit reached\n".to_owned()),
        ("(progn (run 1) (printout t x crlf))", "r2\nx\n".to_owned()),
        (
            "(facts M)",
            format!("f-0     (initial-fact)\n{facts}For a total of 4 facts.\n"),
        ),
        (
            "(facts M 1 9 1)",
            "f-1     (a)\nFor a total of 1 fact.\n".to_owned(),
        ),
        ("(facts * 1)", format!("{facts}For a total of 3 facts.\n")),
        ("(facts EMPTY) (facts 9) (facts 2 1)", String::new()),
        (
            "(agenda ?*m*)",
            "0      mr: f-3\nFor a total of 1 activation.\n".to_owned(),
        ),
        (
            "(run) (agenda *)",
            "r2\nr1\nMAIN:\nM:\n   0      mr: f-3\nEMPTY:\nFor a total of 1 activation.\n"
                .to_owned(),
        ),
        (
            "(rules ?*m*) (rules *)",
            "mr\nFor a total of 1 defrule.\nMAIN:\n   r1\n   r2\nM:\n   mr\nEMPTY:\n\
             For a total of 3 defrules.\n"
                .to_owned(),
        ),
        (
            "(rules nope) (agenda ?*n*) (undefrule nope)",
            "[ARGACCES5] Function list-defrules expected argument #1 to be of type defmodule name\n\
             [ARGACCES5] Function agenda expected argument #1 to be of type defmodule name\n\
             [PRNTUTIL1] Unable to find defrule nope.\n"
                .to_owned(),
        ),
        ("(undefrule r1) (run)", "r2\n".to_owned()),
    ] {
        let output = shell_commands(script);
        successful(&output);
        assert_eq!(stdout(&output), expected, "{script}");
    }
}

/// An unusable command fails when it is reached. CLIPS reports it and reads
/// the next command; `ferric run` stops there.
#[test]
fn unusable_shell_commands_fail_after_the_commands_before_them() {
    for (command, expected) in [
        (
            "(run bad)",
            "[ARGACCES5] Function run expected argument #1 to be of type integer",
        ),
        (
            "(run 1.5)",
            "[ARGACCES5] Function run expected argument #1 to be of type integer",
        ),
        (
            "(run ?*s*)",
            "[ARGACCES5] Function run expected argument #1 to be of type integer",
        ),
        ("(run 1 2)", "[ARGACCES4] Function run expected"),
        ("(facts 1 2 3 4 5)", "[ARGACCES4] Function facts expected"),
        ("(facts -1)", "symbol or positive number"),
        ("(load ?*n*)", "to be of type file name"),
        ("(load \"a\" \"b\")", "[ARGACCES4] Function load expected"),
        ("(exit 1 2)", "too many arguments for exit"),
        ("(exit bad)", "to be of type integer"),
        (
            "(run (expand$ (create$ 1 2)))",
            "[ARGACCES4] Function run expected no more than 1 argument(s)",
        ),
        ("(run (expand$ (create$ a)))", "to be of type integer"),
        ("(run $?*one* 2)", "[ARGACCES4] Function run expected"),
        ("(run $?*n*)", "type error in `expand$`"),
        (
            "(load (expand$ (create$)))",
            "[ARGACCES4] Function load expected exactly 1 argument(s)",
        ),
        (
            "(exit (expand$ (create$ 1 2)))",
            "[ARGACCES4] Function exit expected no more than 1 argument(s)",
        ),
        ("(help me)", "too many arguments for help"),
    ] {
        let output = shell_commands(&format!("(run 1) {command} (run)"));
        assert_eq!(output.status.code(), Some(1), "{command}");
        assert_eq!(stdout(&output), "r2\n", "{command}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{command}: {stderr}");
    }
    let output = shell_commands("(facts nope)");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        "[PRNTUTIL1] Unable to find defmodule nope.\n"
    );
}

#[test]
fn load_evaluates_its_file_name() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("rules.clp"),
        "(defrule loaded => (printout t loaded crlf))",
    )
    .unwrap();
    for file in [
        "(str-cat \"rules\" \".clp\")",
        "(expand$ (create$ \"rules.clp\"))",
    ] {
        let source = format!("(load {file}) (reset) (run)");
        std::fs::write(directory.path().join("program.clp"), source).unwrap();
        let output = invoke(&["run", "program.clp"], "", directory.path());
        successful(&output);
        assert_eq!(stdout(&output), "loaded\n", "{file}");
    }
}

#[test]
fn exit_ends_the_process_with_its_status() {
    for (command, status) in [
        ("(exit)", 0),
        ("(quit)", 0),
        ("(exit 3)", 3),
        ("(exit (+ ?*n* 3))", 4),
        ("(exit ?*x*)", 1),
        ("(exit (expand$ (create$ 3)))", 3),
        ("(exit (expand$ (create$)))", 0),
        ("(exit $?*one*)", 1),
        ("(exit $?*none*)", 0),
    ] {
        let output = shell_commands(&format!("{command} (run)"));
        assert_eq!(output.status.code(), Some(status), "{command}");
        assert_eq!(stdout(&output), "", "{command}");
    }
    let directory = tempfile::tempdir().unwrap();
    let output = invoke(&["repl"], "(+ 1 1)\n(exit 7)\n(+ 1 2)\n", directory.path());
    assert_eq!(output.status.code(), Some(7));
    assert!(stdout(&output).ends_with("2\n"), "{output:?}");
}
