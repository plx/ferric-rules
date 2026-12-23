//! Parse shell commands using the same syntax as ordinary CLIPS expressions.

use ferric_rules_parser::{parse_sexprs, Atom, FileId, SExpr, Span};
use ferric_rules_runtime::MAX_SOURCE_BYTES;

#[derive(Debug)]
pub(crate) enum ReplCommand {
    Exit,
    Run {
        limit: Option<usize>,
        /// An argument outside the 64-bit range, for which the engine has to
        /// write the scanner's notice.
        clamped: Option<SourceForm>,
    },
    Facts,
    Agenda {
        module: Option<String>,
    },
    Rules,
    Load {
        path: String,
    },
    Help,
    Construct {
        source: SourceForm,
    },
    Eval {
        source: SourceForm,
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

pub(crate) fn parse_commands(source: &str) -> Result<Vec<ReplCommand>, String> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!("source exceeds the {MAX_SOURCE_BYTES}-byte limit"));
    }
    let mut parsed = parse_sexprs(source, FileId(0));
    let integer_overflows = std::mem::take(&mut parsed.integer_overflows);
    let expressions = parsed.into_result().map_err(|errors| {
        errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    expressions
        .iter()
        .map(|expr| parse_command(source, expr, &integer_overflows))
        .collect()
}

/// `integer_overflows` are the spans, in source order, of the integers of
/// `source` outside the 64-bit range.
fn parse_command(
    source: &str,
    expr: &SExpr,
    integer_overflows: &[Span],
) -> Result<ReplCommand, String> {
    if is_construct(expr) {
        return Ok(ReplCommand::Construct {
            source: located_source(source, expr),
        });
    }
    let Some(items) = expr.as_list() else {
        return Ok(ReplCommand::Eval {
            source: located_source(source, expr),
        });
    };
    let Some(name) = items.first().and_then(SExpr::as_symbol) else {
        return Ok(ReplCommand::Eval {
            source: located_source(source, expr),
        });
    };
    let args = &items[1..];
    let command = match (name, args) {
        ("exit" | "quit", []) => ReplCommand::Exit,
        ("run", [] | [SExpr::Atom(Atom::Integer(-1), _)]) => ReplCommand::Run {
            limit: None,
            clamped: None,
        },
        ("run", [argument @ SExpr::Atom(Atom::Integer(value), span)]) if *value >= 0 => {
            ReplCommand::Run {
                limit: Some(usize::try_from(*value).map_err(|_| "run limit is too large")?),
                clamped: integer_overflows
                    .binary_search_by_key(&span.start.offset, |span| span.start.offset)
                    .is_ok()
                    .then(|| located_source(source, argument)),
            }
        }
        ("facts", []) => ReplCommand::Facts,
        ("agenda", []) => ReplCommand::Agenda { module: None },
        ("agenda", [SExpr::Atom(Atom::Symbol(module), _)]) => ReplCommand::Agenda {
            module: Some(module.clone()),
        },
        ("rules", []) => ReplCommand::Rules,
        ("help", []) => ReplCommand::Help,
        ("load", [SExpr::Atom(Atom::String(path) | Atom::Symbol(path), _)]) => {
            ReplCommand::Load { path: path.clone() }
        }
        ("exit" | "quit" | "run" | "facts" | "agenda" | "rules" | "help" | "load", _) => {
            return Err(format!(
                "{}: invalid arguments for {name}",
                expr.span().start
            ));
        }
        _ => ReplCommand::Eval {
            source: located_source(source, expr),
        },
    };
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_commands_use_parser_whitespace_comments_and_escaping() {
        let commands =
            parse_commands("; comment\n( run\n 3 ) (load \"a\\\"b\\\\c.clp\") (exit ; done\n)")
                .unwrap();
        assert!(matches!(
            commands[0],
            ReplCommand::Run {
                limit: Some(3),
                clamped: None
            }
        ));
        assert!(matches!(&commands[1], ReplCommand::Load { path } if path == "a\"b\\c.clp"));
        assert!(matches!(commands[2], ReplCommand::Exit));
    }

    #[test]
    fn malformed_shell_commands_do_not_fall_through_or_ignore_arguments() {
        for source in [
            "(run bad)",
            "(run 1 2)",
            "(load \"x\" extra)",
            "(exit 1)",
            "(facts MAIN)",
        ] {
            assert!(parse_commands(source).is_err(), "{source}");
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
