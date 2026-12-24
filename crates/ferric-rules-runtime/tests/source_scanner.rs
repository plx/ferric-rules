//! Source text and the runtime field scanner share CLIPS numeric tokenization
//! and string escapes.

use ferric_rules_core::Fact;
use ferric_rules_runtime::{
    Engine, EngineConfig, HaltReason, LoadError, RunLimit, RunResult, Value,
};

/// What CLIPS 6.30 writes for each source integer outside the 64-bit range.
const RANGE_NOTICE: &str = "[SCANNER1] WARNING: Over or underflow of long long integer.\n";

fn single_field(engine: &Engine, relation: &str) -> Value {
    let facts = engine.find_facts(relation).unwrap();
    assert_eq!(facts.len(), 1, "{relation}");
    let Fact::Ordered(fact) = facts[0].1 else {
        panic!("{relation} must be an ordered fact");
    };
    assert_eq!(fact.fields.len(), 1, "{relation}: {:?}", fact.fields);
    fact.fields[0].clone()
}

fn source_and_explode(lexeme: &str) -> (Engine, Value) {
    let mut engine = Engine::new(EngineConfig::utf8());
    engine
        .load_str(&format!(
            "(deffacts seed (source {lexeme}))
             (defrule scan => (assert (scanned (explode$ \"{lexeme}\"))))"
        ))
        .unwrap();
    engine.reset().unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.rules_fired, 1, "{lexeme}");
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty(), "{lexeme}");
    let source = single_field(&engine, "source");
    let scanned = single_field(&engine, "scanned");
    assert!(
        source.structural_eq(&scanned),
        "{lexeme}: {source:?} != {scanned:?}"
    );
    (engine, source)
}

#[test]
fn source_numbers_match_explode_with_integer_boundaries_and_saturation() {
    for (lexeme, expected) in [
        ("1.", Value::Float(1.0)),
        ("1.e3", Value::Float(1000.0)),
        (".5", Value::Float(0.5)),
        ("+.5", Value::Float(0.5)),
        ("-.5", Value::Float(-0.5)),
        ("-.5e1", Value::Float(-5.0)),
        ("1000000.", Value::Float(1_000_000.0)),
        (".9", Value::Float(0.9)),
        ("9223372036854775807", Value::Integer(i64::MAX)),
        ("-9223372036854775808", Value::Integer(i64::MIN)),
        ("9223372036854775808", Value::Integer(i64::MAX)),
        ("-9223372036854775809", Value::Integer(i64::MIN)),
        ("99999999999999999999", Value::Integer(i64::MAX)),
        ("+99999999999999999999", Value::Integer(i64::MAX)),
        ("-99999999999999999999", Value::Integer(i64::MIN)),
    ] {
        let (_, actual) = source_and_explode(lexeme);
        assert!(actual.structural_eq(&expected), "{lexeme}: {actual:?}");
    }
}

#[test]
fn number_like_symbols_remain_single_fields_in_source_and_explode() {
    for lexeme in [
        "1st", "5th", "2nd", "0x10", "12abc", "1.abc", "3.14.15", "1-2", "1e5x", "1e5.5", "5f",
        "5e", "1.5e", "1e+", "1e-", "12é", "-.5λ", "1e漢字",
    ] {
        let (engine, actual) = source_and_explode(lexeme);
        let Value::Symbol(symbol) = actual else {
            panic!("{lexeme} must be a symbol, got {actual:?}");
        };
        assert_eq!(engine.resolve_core_symbol(symbol), Some(lexeme));
    }
}

#[test]
fn loading_source_writes_a_notice_for_each_saturated_integer() {
    let mut engine = Engine::new(EngineConfig::default());
    let loaded = engine
        .load_str(
            "(deffacts seed
               (positive 99999999999999999999)
               (negative -99999999999999999999))",
        )
        .unwrap();
    assert!(loaded.warnings.is_empty());
    assert_eq!(
        engine.get_output("wwarning"),
        Some(RANGE_NOTICE.repeat(2).as_str())
    );
    for channel in ["t", "werror"] {
        assert!(engine.get_output(channel).unwrap_or_default().is_empty());
    }
    engine.reset().unwrap();
    assert!(single_field(&engine, "positive").structural_eq(&Value::Integer(i64::MAX)));
    assert!(single_field(&engine, "negative").structural_eq(&Value::Integer(i64::MIN)));

    // A rejected source is read to its end too, before its error is reported.
    engine.clear_output_channel("wwarning");
    engine
        .load_str("(defglobal ?*g* = 99999999999999999999) (deffacts f (x 88888888888888888888)")
        .unwrap_err();
    assert_eq!(
        engine.get_output("wwarning"),
        Some(RANGE_NOTICE.repeat(2).as_str())
    );
}

/// Each case's notices, success and asserted ordered relations are those of
/// CLIPS 6.30. CLIPS stops reading at the token or fact that ends the file.
#[test]
fn load_facts_writes_a_notice_for_each_saturated_integer_it_reads() {
    let big = "99999999999999999999";
    let max = i64::MAX;
    for (contents, notices, loaded, relations) in [
        (format!("(positive {big})"), 1, true, "positive"),
        (
            format!("(a 1)(b {big} -{big} {max} 9223372036854775808 1e400 {big}.0)(c 2) {big} (d {big})"),
            4,
            true,
            "a b c",
        ),
        (format!("(a {big})(b {big} \"open {big}"), 2, false, "a"),
        (format!("(a {big})(b {big}"), 2, false, "a"),
        (
            format!("(a \"{big}\" s{big} {big}x) ; {big}\n(b 1)"),
            0,
            true,
            "a b",
        ),
        (
            format!("(p (x {big}))(p (x 1) (y {big}) (z 1))(p (x {big}))"),
            2,
            false,
            "",
        ),
        (format!("(a {big}) ) {big} (b {big})"), 1, true, "a"),
        (format!("(a {big}) ) {big} (b {big}) \"open"), 1, true, "a"),
        (format!("(a {big}) stop {big} (b {big}) \"open"), 1, true, "a"),
        (format!("(a {big}) (b {big} \u{1} {big})"), 2, false, "a"),
    ] {
        let (engine, _) = run_load_facts(&contents, "(deftemplate p (slot x) (slot y))");
        assert_eq!(
            engine.get_output("wwarning").unwrap_or_default(),
            RANGE_NOTICE.repeat(notices),
            "{contents:?}"
        );
        assert_eq!(engine.action_diagnostics().is_empty(), loaded, "{contents:?}");
        if loaded {
            assert_eq!(engine.get_output("t"), Some("TRUE\n"), "{contents:?}");
        }
        for relation in ["positive", "a", "b", "c", "d"] {
            assert_eq!(
                engine.find_facts(relation).map_or(0, |facts| facts.len()),
                usize::from(relations.split(' ').any(|name| name == relation)),
                "{relation} in {contents:?}"
            );
        }
    }
}

/// CLIPS checks a fact as it reads it and reads nothing after the token it
/// refuses, or after the slot whose value it refuses. All counts are those of
/// CLIPS 6.30, which keeps `(a 1)` and fails for every file.
#[test]
fn load_facts_writes_no_notice_past_the_error_in_a_rejected_fact() {
    let big = "99999999999999999999";
    for (rejected, notices) in [
        (format!("(b 2\n{}", format!("(c {big})\n").repeat(50)), 0),
        (format!("(b {big}\n(c {big}) \"open"), 1),
        (format!("(b {big} ?x {big}) (c {big})"), 1),
        (format!("(b {big} (+ {big}) {big})"), 1),
        (format!("(b {big} & {big})"), 1),
        (format!("(b {big} =(+ 1 {big}))"), 1),
        (format!("(b {big} = {big})"), 1),
        (format!("(p (x = {big}))"), 0),
        (format!("(b {big} {}{big}", "(".repeat(70)), 1),
        (format!("({big} {big})"), 1),
        (format!("(undefined (x {big}))"), 0),
        (format!("(p {big} {big})"), 1),
        (format!("(p ({big} {big}))"), 1),
        (format!("(p () {big})"), 0),
        (format!("(p (x 1) (z 1) {big}) (b {big})"), 0),
        (format!("(p (x 1) (x {big}))"), 0),
        (format!("(p (x) (y {big}))"), 0),
        (format!("(p (x {big} 2 {big}) (y {big}))"), 1),
        (format!("(p (x 1 {big} {big}) (y {big}))"), 1),
        (format!("(p (x ?v {big}))"), 0),
        (format!("(p (m {big} 2 ?v {big}) (y {big}))"), 1),
        (format!("(p (i a) (y {big}))"), 0),
        (format!("(p (i a) (y {big}"), 0),
        (format!("(p (m) (x {big} ) (i {big}.0) (y {big}))"), 1),
        (format!("(p (x 1) (y {big}\n(p (x {big}))"), 1),
        (format!("(p (m {big} {big}) (y {big}"), 3),
        (format!("(q (m {big}))"), 1),
    ] {
        let (engine, _) = run_load_facts(
            &format!("(a 1) {rejected}"),
            "(deftemplate p (slot x) (slot y) (slot i (type INTEGER)) (multislot m))
             (deftemplate q (slot n (default ?NONE)) (multislot m))",
        );
        assert_eq!(
            engine.get_output("wwarning").unwrap_or_default(),
            RANGE_NOTICE.repeat(notices),
            "{rejected:?}"
        );
        assert!(!engine.action_diagnostics().is_empty(), "{rejected:?}");
        assert_eq!(engine.find_facts("a").unwrap().len(), 1, "{rejected:?}");
        for relation in ["b", "c", "p", "q"] {
            assert_eq!(
                engine.find_facts(relation).map_or(0, |facts| facts.len()),
                0,
                "{relation} in {rejected:?}"
            );
        }
    }
}

/// A token that starts no fact ends the file quietly, also one with a lexical
/// error. Within a fact the error stops the evaluation. All results are those of
/// CLIPS 6.30, which keeps `(a 1)` for every file.
#[test]
fn load_facts_ends_the_file_at_a_lexical_error_between_facts() {
    let open = "\n[SCANNER1] Encountered End-Of-File while scanning a string\n";
    for (rest, notices) in [
        ("\"open (b 2)", open),
        ("\u{1} (b 2)", ""),
        ("; \"comment\n\u{7f} (b \"open", ""),
        ("99999999999999999999 \"open", ""),
        ("word \"open", ""),
        (") \"open", ""),
    ] {
        let (engine, _) = run_load_facts(&format!("(a 1) {rest}"), "");
        assert_eq!(engine.get_output("t"), Some("TRUE\n"), "{rest:?}");
        assert_eq!(
            engine.get_output("werror").unwrap_or_default(),
            notices,
            "{rest:?}"
        );
        assert!(engine.action_diagnostics().is_empty(), "{rest:?}");
        assert_eq!(engine.find_facts("a").unwrap().len(), 1, "{rest:?}");
        assert!(engine
            .find_facts("b")
            .map_or(true, |facts| facts.is_empty()));
    }
    // An unclosed fact at the very start is an error as well.
    for contents in ["(a 1", "(a \"open"] {
        let (engine, _) = run_load_facts(contents, "");
        assert_eq!(engine.action_diagnostics().len(), 1, "{contents:?}");
    }
    for rest in ["(b \"open", "(b \u{1} 2) (c 3)", "(b 1 (\"open"] {
        let (engine, _) = run_load_facts(&format!("(a 1) {rest}"), "");
        assert_eq!(engine.action_diagnostics().len(), 1, "{rest:?}");
        assert_eq!(engine.find_facts("a").unwrap().len(), 1, "{rest:?}");
    }
}

/// The notice precedes everything else the form writes, and text that the
/// function does not read has none. All counts are those of CLIPS 6.30.
#[test]
fn dynamic_source_writes_a_notice_for_each_saturated_integer_it_reads() {
    let big = "99999999999999999999";
    for (call, notices) in [
        (format!("(eval \"(+ 0 {big} -{big})\")"), 2),
        (format!("(eval \"{big} {big}\")"), 1),
        (format!("(eval \"(+ 1 1) {big}\")"), 0),
        (format!("(eval \"(printout wwarning {big} crlf)\")"), 1),
        (format!("(eval \"(+ 1 {big}\")"), 1),
        (format!("(assert-string \"(x {big} -{big}) {big}\")"), 2),
        (
            format!("(build \"(deffacts f (x {big}) (y {big})) {big}\")"),
            2,
        ),
        (
            format!("(build \"(defrule bad (x {big}) => (nofn 1))\")"),
            1,
        ),
        (format!("(build \"(defrule bad (x {big})\")"), 1),
        (format!("(build \"(foo {big})\")"), 0),
        (format!("(build \"(foo {big}\")"), 0),
        (format!(r#"(build "(foo {big} \"open {big}")"#), 0),
        (format!(r#"(build "({big} \"open {big}")"#), 1),
        (
            format!(r#"(build "(defrule bad (x {big} \"open {big}")"#),
            1,
        ),
        (format!("(build \"({big} foo {big})\")"), 1),
        (format!("(build \"{big}\")"), 1),
    ] {
        let mut engine =
            Engine::with_rules(&format!("(defrule r => (bind ?result {call}))")).unwrap();
        engine.run(RunLimit::Unlimited).unwrap();
        let written = engine.get_output("wwarning").unwrap_or_default();
        let rest = written.replacen(RANGE_NOTICE, "", notices);
        assert_eq!(
            written.len() - rest.len(),
            notices * RANGE_NOTICE.len(),
            "{call}"
        );
        assert!(!rest.contains("SCANNER1"), "{call}: {written:?}");
        assert!(written.starts_with(&RANGE_NOTICE.repeat(notices)), "{call}");
    }

    let mut engine = Engine::new(EngineConfig::utf8());
    let value = engine.eval_str(&format!("(+ 0 {big})")).unwrap();
    assert!(value.structural_eq(&Value::Integer(i64::MAX)));
    assert_eq!(engine.get_output("wwarning"), Some(RANGE_NOTICE));
    engine.eval_str(&format!("(nofn {big})")).unwrap_err();
    assert_eq!(
        engine.get_output("wwarning"),
        Some(RANGE_NOTICE.repeat(2).as_str())
    );
}

/// Runs `rules` and a rule that prints the result of `load-facts` on a file
/// holding `contents`.
fn run_load_facts(contents: &str, rules: &str) -> (Engine, RunResult) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("facts.fct");
    std::fs::write(&path, contents).unwrap();
    let escaped = path
        .to_str()
        .unwrap()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let mut engine = Engine::with_rules_config(
        &format!("{rules} (defrule read => (printout t (load-facts \"{escaped}\") crlf))"),
        EngineConfig::utf8(),
    )
    .unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    (engine, result)
}

#[test]
fn load_facts_uses_the_same_scanner_for_ordered_and_template_fields() {
    let (engine, result) = run_load_facts(
        "; CR-only facts\r(ordered 1st .5 5e 99999999999999999999 12é)\r\
         ; template follows\r(item (n 1.e3) (tags 0x10 -.5e1 1e+))\r",
        "(deftemplate item (slot n) (multislot tags))
         (defrule check (ordered $?fields) (item (n ?n) (tags $?tags))
           => (printout t ?fields crlf ?n \" \" ?tags crlf))",
    );
    assert_eq!(result.rules_fired, 2);
    assert_eq!(result.halt_reason, HaltReason::AgendaEmpty);
    assert!(engine.action_diagnostics().is_empty());
    assert_eq!(
        engine.get_output("t"),
        Some("TRUE\n(1st 0.5 5e 9223372036854775807 12é)\n1000.0 (0x10 -5.0 1e+)\n")
    );
}

/// As in CLIPS 6.30, form feed separates tokens in every kind of source text,
/// and NUL or ETX between tokens ends it.
#[test]
fn every_source_entry_reads_form_feed_and_end_of_source_characters() {
    for end in ['\0', '\x03'] {
        let facts = format!("\x0c(a\x0c1\x0c2)\x0c(b 3){end} (c 4) (");
        let (engine, _) = run_load_facts(&facts, "");
        assert_eq!(engine.get_output("t"), Some("TRUE\n"), "{end:?}");
        assert!(engine.action_diagnostics().is_empty(), "{end:?}");
        for (relation, count) in [("a", 1), ("b", 1), ("c", 0)] {
            assert_eq!(engine.find_facts(relation).unwrap().len(), count);
        }

        let mut engine = Engine::new(EngineConfig::utf8());
        engine
            .load_str(&format!(
                "(defrule\x0cr => (printout t (eval \"(+\x0c1\x0c2)\")\x0c\" \"
                   (build \"(defrule\x0cb\x0c=>)\") \" \" (assert-string \"(x\x0c1)\") crlf))
                 {end} (defrule unread => (printout t unread crlf)) ("
            ))
            .unwrap();
        engine.reset().unwrap();
        engine.run(RunLimit::Unlimited).unwrap();
        assert_eq!(engine.get_output("t"), Some("3 TRUE <Fact-1>\n"));
        assert!(matches!(
            engine
                .eval_str(&format!("\x0c(+ 1\x0c2)\x0c{end} ("))
                .unwrap(),
            Value::Integer(3)
        ));
    }
}

#[test]
fn cr_comments_end_and_diagnostic_lines_match_other_line_endings() {
    for newline in ["\r", "\n", "\r\n"] {
        let mut engine = Engine::with_rules(&format!(
            "; leading comment{newline}\
             (defrule r => (printout t \"fired\" crlf)); trailing comment{newline}"
        ))
        .unwrap();
        assert_eq!(engine.run(RunLimit::Unlimited).unwrap().rules_fired, 1);
        assert_eq!(engine.get_output("t"), Some("fired\n"));

        let errors = engine
            .load_str(&format!("; first{newline}; second{newline}){newline}"))
            .expect_err("an unmatched parenthesis after the comments must be diagnosed");
        let LoadError::Parse(error) = &errors[0] else {
            panic!("expected a parse error: {errors:?}");
        };
        assert_eq!(error.span.start.line, 3, "{newline:?}");
        assert_eq!(error.span.start.column, 1, "{newline:?}");
    }
}

fn is_true(engine: &Engine, value: &Value) -> bool {
    matches!(value, Value::Symbol(symbol) if engine.resolve_core_symbol(*symbol) == Some("TRUE"))
}

/// In source strings, as in CLIPS 6.30 and in the field scanner behind
/// `string-to-field`, `explode$` and `read`, a backslash makes the next
/// character literal: `"a\nb"` is `anb` (there is no newline escape; use
/// `crlf`) and `"\q"` is `q`.
#[test]
fn source_strings_follow_the_field_scanner_backslash_rule() {
    let mut engine = Engine::new(EngineConfig::utf8());
    let same = engine
        .eval_str(r#"(eq "a\nb" (string-to-field "\"a\\nb\""))"#)
        .unwrap();
    assert!(is_true(&engine, &same), "{same:?}");
    let same = engine.eval_str(r#"(eq "a\nb" "anb")"#).unwrap();
    assert!(is_true(&engine, &same), "{same:?}");
    assert!(matches!(
        engine.eval_str(r#"(str-length "\q")"#).unwrap(),
        Value::Integer(1)
    ));
    assert!(matches!(
        engine.eval_str(r#"(str-length "\t\r\\\"")"#).unwrap(),
        Value::Integer(4)
    ));
}

/// CLIPS 6.30 loads the same facts from this file. `save-facts` writes these
/// symbols as they are, so it must be able to read its own files.
#[test]
fn load_facts_reads_operator_symbols_and_save_facts_round_trips_them() {
    let contents = "(b x : 1)\n(b y <- =?x)\n(<- M:: ::n a:b a?b a,b `)\n(p (x :) (y a<b))\n";
    let (mut engine, _) = run_load_facts(contents, "(deftemplate p (slot x) (multislot y))");
    assert_eq!(engine.get_output("t"), Some("TRUE\n"));
    assert!(engine.action_diagnostics().is_empty());
    let directory = tempfile::tempdir().unwrap();
    let saved = directory.path().join("saved.fct");
    let quoted = saved.to_str().unwrap().replace('\\', "/");
    for _ in 0..2 {
        engine
            .eval_str(&format!("(save-facts \"{quoted}\")"))
            .unwrap();
        // The slot is two symbols, which are written apart.
        assert_eq!(
            std::fs::read_to_string(&saved).unwrap(),
            format!("(initial-fact)\n{}", contents.replace("a<b", "a <b"))
        );
        engine.reset().unwrap();
        engine
            .eval_str(&format!("(load-facts \"{quoted}\")"))
            .unwrap();
    }
}

/// CLIPS skips the byte order mark of a file that it opens. A host may pass the
/// content of one to `load_str`.
#[test]
fn a_byte_order_mark_before_a_file_or_a_host_source_is_skipped() {
    let (engine, _) = run_load_facts("\u{feff}(a 1)", "");
    assert_eq!(engine.find_facts("a").unwrap().len(), 1);
    let mut engine = Engine::new(EngineConfig::utf8());
    let loaded = engine.load_str("\u{feff}(deffacts seed (a 1))").unwrap();
    assert!(loaded.warnings.is_empty());
    let errors = engine.load_str("\u{feff}(deffacts)").unwrap_err();
    assert!(
        errors[0].to_string().contains("line 1, column 1"),
        "{errors:?}"
    );

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("marked.clp");
    std::fs::write(&path, "\u{feff}(deffacts seed (a 1))").unwrap();
    let quoted = path.to_str().unwrap().replace('\\', "/");
    let loaded = engine.eval_str(&format!("(if (load \"{quoted}\") then 1 else 0)"));
    assert!(matches!(loaded, Ok(Value::Integer(1))), "{loaded:?}");
    assert!(engine.load_file(&path).unwrap().warnings.is_empty());
    // A second one is a symbol, as in CLIPS.
    std::fs::write(&path, "\u{feff}\u{feff}(deffacts seed (a 1))").unwrap();
    assert_eq!(engine.load_file(&path).unwrap().warnings.len(), 1);
}

/// CLIPS 6.30 reads U+FEFF in a string as a part of a symbol, at its start too.
#[test]
fn a_byte_order_mark_in_dynamic_source_is_a_symbol_character() {
    let source = "(defrule run =>
        (printout t (eq (eval \"\u{feff}abc\") abc) (str-length (eval \"\u{feff}abc\"))
          (eq (string-to-field \"\u{feff}abc\") (eval \"\u{feff}abc\"))
          (build \"\u{feff}(deffacts more (b))\"))
        (assert-string \"\u{feff}(a 1)\")
        (printout t after))";
    let mut engine = Engine::with_rules_config(source, EngineConfig::utf8()).unwrap();
    let result = engine.run(RunLimit::Unlimited).unwrap();
    assert_eq!(result.halt_reason, HaltReason::ActionError);
    assert_eq!(engine.get_output("t"), Some("FALSE4TRUEFALSE"));
    assert_eq!(engine.find_facts("a").unwrap().len(), 0);
}
