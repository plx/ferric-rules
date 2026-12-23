//! Parse shell commands using the same syntax as ordinary CLIPS expressions.

use ferric_rules_parser::{parse_sexprs, Atom, FileId, SExpr};
use ferric_rules_runtime::MAX_SOURCE_BYTES;

/// Commands that act on the session itself. The engine evaluates everything
/// else, including the arguments of these.
#[derive(Debug)]
pub(crate) enum ReplCommand {
    Exit {
        status: Option<Argument>,
    },
    Run {
        limit: Option<Argument>,
    },
    Load {
        file: Argument,
    },
    Help,
    Construct {
        source: SourceForm,
    },
    Eval {
        source: SourceForm,
    },
    /// Fails when it is reached, so that earlier commands still execute.
    Invalid {
        message: String,
    },
}

pub(crate) fn is_construct(expr: &SExpr) -> bool {
    matches!(
        expr.as_list()
            .and_then(|items| items.first())
            .and_then(SExpr::as_symbol),
        Some(
            "defrule"
                | "deffacts"
                | "deftemplate"
                | "defglobal"
                | "defmodule"
                | "deffunction"
                | "defgeneric"
                | "defmethod"
        )
    )
}

/// One form's text and where it starts in its source. The engine parses the
/// text from that origin, so diagnostics stay located without re-lexing the
/// preceding source for every form.
#[derive(Debug)]
pub(crate) struct SourceForm {
    pub text: String,
    pub line: u32,
    pub column: u32,
}

fn located_source(source: &str, expr: &SExpr) -> SourceForm {
    let span = expr.span();
    SourceForm {
        text: source[span.start.offset..span.end.offset].to_owned(),
        line: span.start.line,
        column: span.start.column,
    }
}

/// The argument expression of a command.
#[derive(Debug)]
pub(crate) struct Argument {
    pub form: SourceForm,
    /// Whether `form` returns the fields of an `expand$` argument, each of
    /// which is an argument of the command.
    pub expanded: bool,
}

fn argument(source: &str, expr: &SExpr) -> Argument {
    // `expand$` needs a call around it. The added text shifts the columns of
    // that call's own diagnostics on its first line.
    let expanded = expr
        .as_list()
        .and_then(|items| items.first())
        .and_then(SExpr::as_symbol)
        == Some("expand$");
    let mut form = located_source(source, expr);
    if expanded {
        form.text = format!("(create$ {})", form.text);
    }
    Argument { form, expanded }
}

pub(crate) fn parse_commands(source: &str) -> Result<Vec<ReplCommand>, String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!("source exceeds the {MAX_SOURCE_BYTES}-byte limit"));
    }
    let expressions = parse_sexprs(source, FileId(0))
        .into_result()
        .map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
    Ok(expressions
        .iter()
        .map(|expr| parse_command(source, expr))
        .collect())
}

/// CLIPS rejects such an argument of an integer parameter when it reads the
/// command, although it converts a computed FLOAT.
fn is_literal_without_integer(atom: &Atom) -> bool {
    matches!(
        atom,
        Atom::Float(_) | Atom::String(_) | Atom::Symbol(_) | Atom::InstanceName(_)
    )
}

fn parse_command(source: &str, expr: &SExpr) -> ReplCommand {
    if is_construct(expr) {
        return ReplCommand::Construct {
            source: located_source(source, expr),
        };
    }
    let items = expr.as_list().unwrap_or_default();
    let name = items.first().and_then(SExpr::as_symbol).unwrap_or("");
    let start = expr.span().start;
    match (name, items.get(1..).unwrap_or_default()) {
        ("exit" | "quit", []) => ReplCommand::Exit { status: None },
        ("exit", [SExpr::Atom(status, _)]) if is_literal_without_integer(status) => {
            ReplCommand::Invalid {
                message: format!(
                    "[ARGACCES5] Function exit expected argument #1 to be of type integer at line {}, column {}",
                    start.line, start.column
                ),
            }
        }
        ("exit", [status]) => ReplCommand::Exit {
            status: Some(argument(source, status)),
        },
        ("run", []) => ReplCommand::Run { limit: None },
        // The engine rejects the literals that CLIPS does.
        ("run", [limit]) if !matches!(limit, SExpr::Atom(limit, _) if is_literal_without_integer(limit)) => {
            ReplCommand::Run {
                limit: Some(argument(source, limit)),
            }
        }
        ("load", [file]) => ReplCommand::Load {
            file: argument(source, file),
        },
        ("help", []) => ReplCommand::Help,
        ("exit" | "quit" | "help", _) => ReplCommand::Invalid {
            message: format!(
                "too many arguments for {name} at line {}, column {}",
                start.line, start.column
            ),
        },
        _ => ReplCommand::Eval {
            source: located_source(source, expr),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_commands_use_parser_whitespace_comments_and_escaping() {
        let commands =
            parse_commands("; comment\n( run\n 3 ) (load \"a\\\"b\\\\c.clp\") (exit ; done\n)")
                .unwrap();
        assert!(
            matches!(&commands[0], ReplCommand::Run { limit: Some(limit) } if limit.form.text == "3")
        );
        assert!(
            matches!(&commands[1], ReplCommand::Load { file } if file.form.text == r#""a\"b\\c.clp""#)
        );
        assert!(matches!(commands[2], ReplCommand::Exit { status: None }));
    }

    #[test]
    fn unusable_commands_parse_and_fail_when_they_are_reached() {
        for source in ["(exit 1 2)", "(exit 1.5)", "(quit 1)", "(help x)"] {
            let commands = parse_commands(source).unwrap();
            assert!(
                matches!(commands[0], ReplCommand::Invalid { .. }),
                "{source}"
            );
        }
        // The engine reports the argument count of its own commands.
        for source in [
            "(run 1 2)",
            "(run bad)",
            "(run 1.5)",
            "(load \"x\" extra)",
            "(facts MAIN)",
        ] {
            let commands = parse_commands(source).unwrap();
            assert!(matches!(commands[0], ReplCommand::Eval { .. }), "{source}");
        }
        assert!(parse_commands("(+ 1 2) (").is_err());
    }

    #[test]
    fn expressions_and_constructs_are_distinct_and_keep_locations() {
        let commands = parse_commands("\n(defrule r =>)\n  (assert (p))\n(+ 1 2)").unwrap();
        assert!(matches!(commands[0], ReplCommand::Construct { .. }));
        assert!(matches!(
            &commands[1],
            ReplCommand::Eval { source }
                if source.text == "(assert (p))" && (source.line, source.column) == (3, 3)
        ));
        assert!(matches!(commands[2], ReplCommand::Eval { .. }));
        assert!(parse_commands("; empty").unwrap().is_empty());
    }
}
