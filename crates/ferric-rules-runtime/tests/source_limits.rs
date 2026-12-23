use ferric_rules_parser::{ParseErrorKind, MAX_SOURCE_TOKENS, MAX_SYNTAX_ERRORS};
use ferric_rules_runtime::{
    Engine, EngineConfig, EvalStrError, HaltReason, LoadError, RunLimit, Value,
};
use std::fmt::Write;

fn binary_groups(count: usize) -> String {
    (0..count).fold(String::new(), |mut source, n| {
        write!(source, "(or (left {n}) (right {n})) ").unwrap();
        source
    })
}

#[test]
fn excessive_ce_products_fail_before_installation() {
    for lhs in [
        binary_groups(9),
        binary_groups(80), // mathematical product exceeds usize; must never wrap
        format!("(not (and (seed) {}))", binary_groups(9)),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        let errors = engine
            .load_str(&format!("(defrule excessive {lhs} =>)"))
            .unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| matches!(error, LoadError::ResourceLimit {
            rule, resource, required, limit: 256, line: 1, ..
        } if rule == "excessive" && resource.contains("alternatives") && *required > 256)),
            "{errors:?}"
        );
        assert!(engine.rules().is_empty());
        assert_eq!(engine.agenda_len(), 0);
        #[cfg(debug_assertions)]
        engine.debug_assert_consistency();
    }
}

#[test]
fn supported_product_preserves_matching_and_failed_replacement_is_atomic() {
    let mut engine = Engine::new(EngineConfig::default());
    engine
        .load_str(&format!(
            "(defrule choose {} => (assert (selected)))",
            binary_groups(8)
        ))
        .unwrap();
    for n in 0..8 {
        engine.assert_ordered("left", Value::Integer(n)).unwrap();
    }
    assert_eq!(engine.agenda_len(), 1);
    assert!(engine
        .load_str(&format!(
            "(defrule choose {} => (assert (wrong)))",
            binary_groups(9)
        ))
        .is_err());
    assert_eq!(engine.agenda_len(), 1);
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.find_facts("selected").unwrap().len(), 1);
    assert!(engine.find_facts("wrong").unwrap().is_empty());
}

#[test]
fn excessive_network_depth_is_rejected_without_replacing_existing_work() {
    for lhs in [
        (0..65).fold(String::new(), |mut source, n| {
            write!(source, "(r{n}) ").unwrap();
            source
        }),
        format!(
            "(wide {})",
            std::iter::repeat("1")
                .take(65)
                .collect::<Vec<_>>()
                .join(" ")
        ),
    ] {
        let mut engine = Engine::with_rules("(defrule keep => (assert (kept)))").unwrap();
        let errors = engine
            .load_str(&format!("(defrule keep {lhs} =>)"))
            .unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains("supported limit of 64")),
            "{errors:?}"
        );
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.find_facts("kept").unwrap().len(), 1);
    }
}

#[test]
fn supported_network_depth_runs_and_retracts_on_a_small_native_stack() {
    const CHILD: &str = "FERRIC_SOURCE_LIMIT_STACK_CHILD";
    const NAME: &str = "supported_network_depth_runs_and_retracts_on_a_small_native_stack";
    if std::env::var_os(CHILD).is_some() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let lhs = (0..64).fold(String::new(), |mut source, n| {
                    write!(source, "(r{n} ?v{n}) ").unwrap();
                    source
                });
                let mut engine =
                    Engine::with_rules(&format!("(defrule deep {lhs} => (assert (matched)))"))
                        .unwrap();
                let mut ids = Vec::new();
                for n in (0..64).rev() {
                    ids.push(
                        engine
                            .assert_ordered(&format!("r{n}"), Value::Integer(n))
                            .unwrap(),
                    );
                }
                assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
                engine.retract(*ids.last().unwrap()).unwrap();
                assert_eq!(engine.agenda_len(), 0);
                engine.reset().unwrap();
                assert_eq!(engine.facts().unwrap().count(), 0);

                let fields = std::iter::repeat("1")
                    .take(64)
                    .collect::<Vec<_>>()
                    .join(" ");
                let mut engine =
                    Engine::with_rules(&format!("(defrule alpha (wide {fields}) =>)")).unwrap();
                let id = engine
                    .assert_ordered("wide", vec![Value::Integer(1); 64])
                    .unwrap();
                assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
                engine.retract(id).unwrap();

                // Exercise both bounds in one propagation using distinct relations.
                let lhs = (0..64).fold(String::new(), |mut source, n| {
                    write!(source, "(combined{n} {fields} ?v{n}) ").unwrap();
                    source
                });
                let mut engine =
                    Engine::with_rules(&format!("(defrule combined {lhs} =>)")).unwrap();
                let mut ids = Vec::new();
                for n in (0..64).rev() {
                    ids.push(
                        engine
                            .assert_ordered(&format!("combined{n}"), vec![Value::Integer(1); 65])
                            .unwrap(),
                    );
                }
                assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
                engine.retract(*ids.last().unwrap()).unwrap();
            })
            .unwrap()
            .join()
            .unwrap();
        return;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture"])
        .env(CHILD, "1")
        .status()
        .unwrap();
    assert!(
        status.success(),
        "bounded network aborted its isolated small-stack process: {status}"
    );
}

#[test]
fn source_size_is_checked_before_parsing_and_preserves_existing_state() {
    let mut engine = Engine::with_rules("(defrule keep => (assert (kept)))").unwrap();
    let source = " ".repeat(16 * 1024 * 1024 + 1);
    let errors = engine.load_str(&source).unwrap_err();
    assert!(matches!(
        &errors[0],
        LoadError::ResourceLimit {
            resource: "source bytes",
            ..
        }
    ));
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.find_facts("kept").unwrap().len(), 1);
}

#[test]
fn source_files_are_bounded_before_reading_and_keep_io_errors_distinct() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large.clp");
    // A sparse file proves file size is not used to preallocate the whole input.
    std::fs::File::create(&path)
        .unwrap()
        .set_len(1024 * 1024 * 1024)
        .unwrap();
    let mut engine = Engine::with_rules("(defrule keep => (assert (kept)))").unwrap();
    let errors = engine.load_file(&path).unwrap_err();
    assert!(matches!(
        &errors[0],
        LoadError::ResourceLimit {
            resource: "source bytes",
            required: 16_777_217,
            ..
        }
    ));
    std::fs::write(&path, [0xff]).unwrap();
    assert!(matches!(
        &engine.load_file(&path).unwrap_err()[0],
        LoadError::Io(error) if error.kind() == std::io::ErrorKind::InvalidData
    ));
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(
        &engine.load_file(&path).unwrap_err()[0],
        LoadError::Io(error) if error.kind() == std::io::ErrorKind::NotFound
    ));
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.find_facts("kept").unwrap().len(), 1);
    std::fs::write(&path, "(defrule loaded => (assert (from-file)))").unwrap();
    engine.load_file(&path).unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.find_facts("from-file").unwrap().len(), 1);
}

/// CLIPS reads source and fact files byte for byte; Ferric keeps UTF-8 text
/// (#394), so it refuses a file that is not UTF-8. A nested `load-facts`
/// reports that it cannot open the file and returns FALSE; a `load` rule
/// action reports an action error and skips the rest of that rule's actions.
#[test]
fn load_and_load_facts_refuse_files_that_are_not_utf8() {
    let directory = tempfile::tempdir().unwrap();
    let facts = directory.path().join("facts.fct");
    let rules = directory.path().join("rules.clp");
    let valid_rules = directory.path().join("valid.clp");
    std::fs::write(&facts, b"(caf\xe9 1)").unwrap();
    std::fs::write(&rules, b"(defrule extra => (assert (loaded \"caf\xe9\")))").unwrap();
    std::fs::write(&valid_rules, "(defrule extra => (assert (loaded)))").unwrap();
    let escape = |path: &std::path::Path| path.to_string_lossy().replace('\\', "\\\\");
    let loading_rule = |path: &std::path::Path| {
        format!(
            "(defrule go
               => (printout t \"facts:\" (load-facts \"{}\") crlf)
                  (load \"{}\")
                  (printout t \"after\" crlf))",
            escape(&facts),
            escape(path)
        )
    };
    let rule_names = |engine: &Engine| {
        engine
            .rules()
            .iter()
            .map(|(name, _)| (*name).to_string())
            .collect::<Vec<_>>()
    };

    let mut engine = Engine::with_rules(&loading_rule(&rules)).unwrap();
    engine.reset().unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.get_output("t"), Some("facts:FALSE\n"));
    let notice = engine.get_output("werror").unwrap_or_default();
    assert!(
        notice.contains("[ARGACCES2] Function load-facts was unable to open file"),
        "{notice}"
    );
    let diagnostics = engine.action_diagnostics();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
        diagnostics[0].to_string().contains("invalid utf-8"),
        "{diagnostics:?}"
    );
    assert_eq!(rule_names(&engine), ["go"]);
    assert!(engine.find_facts("caf\u{e9}").unwrap().is_empty());
    assert!(engine.find_facts("caf\u{fffd}").unwrap().is_empty());
    assert!(engine.find_facts("loaded").unwrap().is_empty());

    // The same rule loads a valid UTF-8 file, so the refusal above is not a
    // no-op `load`.
    let mut control = Engine::with_rules(&loading_rule(&valid_rules)).unwrap();
    control.reset().unwrap();
    assert_eq!(control.run(RunLimit::Unlimited).unwrap().rules_fired, 2);
    assert_eq!(control.get_output("t"), Some("facts:FALSE\nafter\n"));
    assert!(control.action_diagnostics().is_empty());
    let mut names = rule_names(&control);
    names.sort();
    assert_eq!(names, ["extra", "go"]);
    assert_eq!(control.find_facts("loaded").unwrap().len(), 1);
}

#[test]
fn empty_lhs_rules_still_obey_the_per_rule_byte_limit() {
    let mut engine = Engine::with_rules("(defrule keep => (assert (kept)))").unwrap();
    let payload = "a".repeat(8 * 1024 * 1024);
    let errors = engine
        .load_str(&format!("(defrule keep => (printout t \"{payload}\"))"))
        .unwrap_err();
    assert!(
        errors.iter().any(|error| matches!(
            error,
            LoadError::ResourceLimit {
                resource: "expanded source bytes estimate",
                ..
            }
        )),
        "{errors:?}"
    );
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert_eq!(engine.find_facts("kept").unwrap().len(), 1);
}

#[test]
fn load_facts_bounds_file_reads_and_reports_resource_limits() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large.fct");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(1024 * 1024 * 1024)
        .unwrap();
    let escaped = path.to_string_lossy().replace('\\', "\\\\");
    let mut engine = Engine::with_rules(&format!(
        "(deffacts seeds (retained 7))
         (defrule read => (load-facts \"{escaped}\") (printout t continued))"
    ))
    .unwrap();
    engine.reset().unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    let diagnostics = engine.action_diagnostics();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let diagnostic = diagnostics[0].to_string();
    assert_eq!(engine.get_output("t"), None);
    assert!(diagnostic.contains("load-facts"), "{diagnostic}");
    assert!(diagnostic.contains("source bytes"), "{diagnostic}");
    assert!(diagnostic.contains("16777217"), "{diagnostic}");
    assert_eq!(engine.facts().unwrap().count(), 1);
    assert_eq!(engine.find_facts("retained").unwrap().len(), 1);

    std::fs::write(&path, "(loaded 42)").unwrap();
    engine.reset().unwrap();
    assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(engine.get_output("t"), Some("continued"));
    assert_eq!(engine.find_facts("loaded").unwrap().len(), 1);
    assert_eq!(engine.find_facts("retained").unwrap().len(), 1);
}

#[test]
fn per_load_expansion_budget_preserves_already_installed_constructs() {
    let payload = "a".repeat(3 * 1024 * 1024);
    let source = (0..3).fold(String::new(), |mut source, n| {
        writeln!(
            source,
            "(defrule large{n} (or (left) (right)) => (printout t \"{payload}\"))"
        )
        .unwrap();
        source
    });
    let mut engine = Engine::new(EngineConfig::default());
    let errors = engine.load_str(&source).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| matches!(error, LoadError::ResourceLimit {
        rule, resource: "load expansion byte work", ..
    } if rule == "large2")),
        "{errors:?}"
    );
    // Loading is incremental across constructs. The third rule must not be
    // installed partially, while the first two remain usable.
    engine.assert_ordered("left", ()).unwrap();
    assert_eq!(engine.agenda_len(), 2);
}

#[test]
fn compiled_condition_limit_names_the_rule_and_its_location() {
    let patterns = (0..65).fold(String::new(), |mut source, n| {
        write!(source, "(p{n}) ").unwrap();
        source
    });
    let branches = (0..64).fold(String::new(), |mut source, n| {
        write!(source, "(b{n}) ").unwrap();
        source
    });
    for (name, lhs) in [
        ("wide", patterns),
        // One NCC whose negated branches exceed the compiled condition budget.
        ("any-branch", format!("(exists (or {branches}))")),
    ] {
        let mut engine = Engine::new(EngineConfig::default());
        let source = format!("(defrule ok (seed) =>)\n  (defrule {name} {lhs} =>)");
        let errors = engine.load_str(&source).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|error| matches!(error, LoadError::ResourceLimit {
                rule, resource: "rule conditions", required, limit: 64, line: 2, column: 3,
            } if rule == name && *required > 64)),
            "{errors:?}"
        );
        assert!(
            errors[0]
                .to_string()
                .starts_with(&format!("rule `{name}` at line 2, column 3:")),
            "{errors:?}"
        );
        assert_eq!(engine.rules().len(), 1);
    }
}

/// The resource-limit error of a source whose first token past the limit is
/// at `column` of line 1.
fn assert_token_limit(errors: &[LoadError], first_column: usize) {
    assert!(
        matches!(errors, [LoadError::ResourceLimit {
            rule, resource: "source tokens", required, limit: MAX_SOURCE_TOKENS, line: 1, column,
        }] if rule == "<source>"
            && *required == MAX_SOURCE_TOKENS + 1
            && *column as usize == first_column),
        "{errors:?}"
    );
}

/// A source far below the byte limit can hold too many tokens. Every entry
/// point refuses it before it installs or asserts anything.
#[test]
fn excessive_tokens_are_rejected_before_any_construct_or_fact() {
    let filler = "&".repeat(MAX_SOURCE_TOKENS);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("dense.clp");
    let mut engine = Engine::new(EngineConfig::default());

    // `(defrule r =>)` has five tokens, `(+ 1` three, and the filler one per
    // byte, so the limit falls inside the filler.
    let rules = format!("(defrule r =>) {filler}");
    let past_limit = "(defrule r =>) ".len() + MAX_SOURCE_TOKENS - 5 + 1;
    assert_token_limit(&engine.load_str(&rules).unwrap_err(), past_limit);
    std::fs::write(&path, &rules).unwrap();
    assert_token_limit(&engine.load_file(&path).unwrap_err(), past_limit);
    match engine.eval_str(&format!("(+ 1 {filler})")) {
        Err(EvalStrError::Source(errors)) => {
            assert_token_limit(&errors, "(+ 1 ".len() + MAX_SOURCE_TOKENS - 3 + 1);
        }
        other => panic!("expected a source error: {other:?}"),
    }
    assert!(engine.rules().is_empty());

    std::fs::write(&path, format!("(a 1) {filler}")).unwrap();
    let escaped = path.to_str().unwrap().replace('\\', "\\\\");
    for (call, reason) in [
        (
            format!("(load-facts \"{escaped}\")"),
            "source tokens requires at least 2097153",
        ),
        (
            format!("(eval \"(assert (a 1 {filler}))\")"),
            "source exceeds the 2097152-token limit",
        ),
    ] {
        let mut engine = Engine::with_rules(&format!("(defrule r => {call})")).unwrap();
        let result = engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(result.halt_reason, HaltReason::ActionError);
        let diagnostic = engine.action_diagnostics()[0].to_string();
        assert!(diagnostic.contains(reason), "{diagnostic}");
        assert!(engine.find_facts("a").unwrap().is_empty());
    }
}

/// The errors reported for one source are bounded, and nothing in it loads.
#[test]
fn excessive_syntax_errors_end_with_one_final_error() {
    let mut engine = Engine::new(EngineConfig::default());
    for invalid in ["\u{1}", ")"] {
        let source = format!("(defrule r =>) {}", invalid.repeat(5 * MAX_SYNTAX_ERRORS));
        let errors = engine.load_str(&source).unwrap_err();
        assert_eq!(errors.len(), MAX_SYNTAX_ERRORS + 1);
        assert!(
            matches!(errors.last(), Some(LoadError::Parse(error))
                if error.kind == ParseErrorKind::ErrorLimitExceeded),
            "{:?}",
            errors.last()
        );
        assert!(engine.rules().is_empty());
    }
}
