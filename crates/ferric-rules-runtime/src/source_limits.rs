//! Bounded source expansion before cloning disjunction products.
//!
//! The estimate is deliberately conservative: independent choice counts are
//! multiplied even when some alternatives would share work. It is checked
//! before normalization and again before CE expansion, since normalization
//! can duplicate constraints inside negative conjunctions.

use ferric_rules_parser::{Constraint, Pattern, RuleConstruct};
use std::io::Read;
use std::path::Path;

use crate::loader::LoadError;

pub const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;
const MAX_LOAD_PATTERN_NODES: usize = 1_048_576;
const MAX_LOAD_EXPANDED_BYTES: usize = 32 * 1024 * 1024;

/// CLIPS skips it in a file that it opens (`GenOpen` in `sysdep.c`). Anywhere
/// else, such as in the text given to `eval`, it is a symbol character.
pub(crate) const BYTE_ORDER_MARK: char = '\u{feff}';

/// Read a source or fact file without its byte order mark.
pub(crate) fn read_source_file(path: &Path) -> Result<String, LoadError> {
    let file = std::fs::File::open(path).map_err(LoadError::Io)?;
    let mut bytes = Vec::new();
    file.take((MAX_SOURCE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(LoadError::Io)?;
    check_source_size(bytes.len())?;
    let mut source = String::from_utf8(bytes).map_err(|error| {
        LoadError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    })?;
    if source.starts_with(BYTE_ORDER_MARK) {
        source.drain(..BYTE_ORDER_MARK.len_utf8());
    }
    Ok(source)
}

pub(crate) fn check_source_size(bytes: usize) -> Result<(), LoadError> {
    if bytes > MAX_SOURCE_BYTES {
        return Err(LoadError::ResourceLimit {
            rule: "<source>".to_string(),
            resource: "source bytes",
            required: bytes,
            limit: MAX_SOURCE_BYTES,
            line: 1,
            column: 1,
        });
    }
    Ok(())
}

#[derive(Clone, Copy, Default)]
pub(crate) struct LoadBudget {
    nodes: usize,
    bytes: usize,
}

impl LoadBudget {
    fn charge(
        &mut self,
        rule: &RuleConstruct,
        nodes: usize,
        bytes: usize,
    ) -> Result<(), LoadError> {
        let nodes = self.nodes.saturating_add(nodes);
        let bytes = self.bytes.saturating_add(bytes);
        check(
            rule,
            "load expansion node work",
            nodes,
            MAX_LOAD_PATTERN_NODES,
        )?;
        check(
            rule,
            "load expansion byte work",
            bytes,
            MAX_LOAD_EXPANDED_BYTES,
        )?;
        self.nodes = nodes;
        self.bytes = bytes;
        Ok(())
    }
}

pub const MAX_RULE_ALTERNATIVES: usize = 256;
pub const MAX_EXPANDED_PATTERN_NODES: usize = 16_384;
pub const MAX_EXPANDED_RULE_BYTES: usize = 8 * 1024 * 1024;

enum Input<'a> {
    Pattern(&'a Pattern),
    Constraint(&'a Constraint),
}

pub(crate) fn check_expansion(
    rule: &RuleConstruct,
    budget: &mut LoadBudget,
) -> Result<(), LoadError> {
    let mut pending: Vec<_> = rule.patterns.iter().map(Input::Pattern).collect();
    let mut nodes = 0usize;
    let mut alternatives = 1usize;
    let source_bytes = rule.span.end.offset.saturating_sub(rule.span.start.offset);
    while let Some(input) = pending.pop() {
        nodes += 1;
        let factor = match input {
            Input::Pattern(pattern) => match pattern {
                Pattern::Ordered(pattern) => {
                    pending.extend(pattern.constraints.iter().map(Input::Constraint));
                    1
                }
                Pattern::Template(pattern) => {
                    pending.extend(
                        pattern
                            .slot_constraints
                            .iter()
                            .flat_map(|slot| slot.constraints.iter().map(Input::Constraint)),
                    );
                    1
                }
                Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => {
                    pending.push(Input::Pattern(inner));
                    1
                }
                Pattern::And(children, _)
                | Pattern::Or(children, _)
                | Pattern::Logical(children, _)
                | Pattern::Exists(children, _)
                | Pattern::Forall(children, _) => {
                    pending.extend(children.iter().map(Input::Pattern));
                    if matches!(pattern, Pattern::Or(..)) {
                        children.len().max(1)
                    } else {
                        1
                    }
                }
                Pattern::Test(_, _) => 1,
            },
            Input::Constraint(constraint) => match constraint {
                Constraint::And(children, _) | Constraint::Or(children, _) => {
                    pending.extend(children.iter().map(Input::Constraint));
                    // A field disjunction is one Boolean test, not a rule product.
                    1
                }
                Constraint::Not(inner, _) => {
                    pending.push(Input::Constraint(inner));
                    1
                }
                _ => 1,
            },
        };
        // Saturation is an error-bound sentinel, never an allocation length.
        alternatives = alternatives.saturating_mul(factor);
        check(
            rule,
            "disjunction alternatives estimate",
            alternatives,
            MAX_RULE_ALTERNATIVES,
        )?;
        check(
            rule,
            "expanded pattern nodes estimate",
            nodes.saturating_mul(alternatives),
            MAX_EXPANDED_PATTERN_NODES,
        )?;
        check(
            rule,
            "expanded source bytes estimate",
            source_bytes.saturating_mul(alternatives),
            MAX_EXPANDED_RULE_BYTES,
        )?;
    }
    // Empty-LHS rules still clone their RHS during normalization/installation.
    check(
        rule,
        "expanded source bytes estimate",
        source_bytes.saturating_mul(alternatives),
        MAX_EXPANDED_RULE_BYTES,
    )?;
    budget.charge(
        rule,
        nodes.saturating_mul(alternatives),
        source_bytes.saturating_mul(alternatives),
    )
}

fn check(
    rule: &RuleConstruct,
    resource: &'static str,
    required: usize,
    limit: usize,
) -> Result<(), LoadError> {
    if required > limit {
        return Err(LoadError::ResourceLimit {
            rule: rule.name.clone(),
            resource,
            required,
            limit,
            line: rule.span.start.line,
            column: rule.span.start.column,
        });
    }
    Ok(())
}

/// A source with too many tokens is a resource limit, like one with too many
/// bytes. Every other parse error, too many syntax errors included, stays one.
pub(crate) fn source_error(error: ferric_rules_parser::ParseError) -> LoadError {
    use ferric_rules_parser::{ParseErrorKind, MAX_SOURCE_TOKENS};
    if error.kind == ParseErrorKind::TokenLimitExceeded {
        return LoadError::ResourceLimit {
            rule: "<source>".to_string(),
            resource: "source tokens",
            required: MAX_SOURCE_TOKENS + 1,
            limit: MAX_SOURCE_TOKENS,
            line: error.span.start.line,
            column: error.span.start.column,
        };
    }
    LoadError::Parse(error)
}

#[cfg(kani)]
mod kani_proofs;
