//! Kani proof harnesses for `source_limits`.
//!
//! WIP header (rewritten below once measured).

use super::*;
use ferric_rules_parser::{
    FileId, LiteralKind, LiteralValue, OrderedPattern, Position, SExpr, SlotConstraint, Span,
    TemplatePattern,
};

const MIB: u128 = 1024 * 1024;

// ---------------------------------------------------------------------------
// Independent specification (from the module doc, the constants' names and
// the comments of `check_expansion`):
//
// * every pattern CE and every constraint is one node of work;
// * a pattern-level `(or ...)` with `n` branches multiplies the number of
//   alternatives by its choice count (`n`, or 1 for an empty group, which
//   still leaves the rule installed once); every other CE multiplies by 1;
//   field disjunctions (`a|b`) are one Boolean test and do not multiply;
// * the rule's source text is `span.end.offset - span.start.offset` bytes
//   (0 for an inverted span);
// * a rule is accepted iff alternatives <= 256, nodes * alternatives <=
//   16384 and bytes * alternatives <= 8 MiB, and the load budget after
//   adding (nodes * alternatives, bytes * alternatives) stays within
//   1 Mi nodes and 32 MiB. All of this is computed here in `u128`, without
//   saturation.
// ---------------------------------------------------------------------------

/// Spec measures of a generated subtree.
#[derive(Clone, Copy)]
struct Measures {
    nodes: u128,
    choices: u128,
}

impl Measures {
    const EMPTY: Self = Self {
        nodes: 0,
        choices: 1,
    };

    fn join(self, other: Self) -> Self {
        Self {
            nodes: self.nodes + other.nodes,
            choices: self.choices * other.choices,
        }
    }
}

fn sp() -> Span {
    Span::point(Position::new(), FileId(0))
}

/// A leaf constraint (every non-`&`/`|`/`~` constraint is handled alike).
fn any_leaf_constraint() -> Constraint {
    if kani::any() {
        Constraint::Wildcard(sp())
    } else {
        Constraint::Literal(LiteralValue {
            value: LiteralKind::Integer(0),
            span: sp(),
        })
    }
}

/// A constraint of nesting depth <= `depth`, with its spec measures.
fn any_constraint(depth: u32) -> (Constraint, Measures) {
    if depth > 0 {
        match kani::any::<u8>() {
            0 => {
                let (inner, m) = any_constraint(depth - 1);
                let m = Measures {
                    nodes: m.nodes + 1,
                    choices: 1,
                };
                return (Constraint::Not(Box::new(inner), sp()), m);
            }
            1 => {
                let (children, m) = any_constraints::<2>(depth - 1);
                return (
                    Constraint::And(children, sp()),
                    Measures {
                        nodes: m.nodes + 1,
                        choices: 1,
                    },
                );
            }
            2 => {
                let (children, m) = any_constraints::<2>(depth - 1);
                // A field disjunction is one test: no choices.
                return (
                    Constraint::Or(children, sp()),
                    Measures {
                        nodes: m.nodes + 1,
                        choices: 1,
                    },
                );
            }
            _ => {}
        }
    }
    (
        any_leaf_constraint(),
        Measures {
            nodes: 1,
            choices: 1,
        },
    )
}

/// Up to `W` constraints of depth <= `depth`.
fn any_constraints<const W: usize>(depth: u32) -> (Vec<Constraint>, Measures) {
    let n: usize = kani::any_where(|&n: &usize| n <= W);
    let mut out = Vec::with_capacity(W);
    let mut m = Measures::EMPTY;
    let mut i = 0;
    while i < n {
        let (c, cm) = any_constraint(depth);
        out.push(c);
        m = m.join(cm);
        i += 1;
    }
    (out, m)
}

/// A pattern CE of nesting depth <= `depth`, with its spec measures.
fn any_pattern(depth: u32) -> (Pattern, Measures) {
    let tag: u8 = kani::any();
    if depth > 0 {
        match tag {
            0 => {
                let (inner, m) = any_pattern(depth - 1);
                return (
                    Pattern::Not(Box::new(inner), sp()),
                    Measures {
                        nodes: m.nodes + 1,
                        choices: m.choices,
                    },
                );
            }
            1 => {
                let (inner, m) = any_pattern(depth - 1);
                return (
                    Pattern::Assigned {
                        variable: String::new(),
                        pattern: Box::new(inner),
                        span: sp(),
                    },
                    Measures {
                        nodes: m.nodes + 1,
                        choices: m.choices,
                    },
                );
            }
            2..=6 => {
                let (children, m) = any_patterns::<2>(depth - 1);
                let n = children.len() as u128;
                let (pattern, own_choices) = match tag {
                    2 => (Pattern::And(children, sp()), 1),
                    3 => (Pattern::Or(children, sp()), n.max(1)),
                    4 => (Pattern::Exists(children, sp()), 1),
                    5 => (Pattern::Forall(children, sp()), 1),
                    _ => (Pattern::Logical(children, sp()), 1),
                };
                return (
                    pattern,
                    Measures {
                        nodes: m.nodes + 1,
                        choices: m.choices * own_choices,
                    },
                );
            }
            _ => {}
        }
    }
    match tag % 3 {
        0 => {
            let (constraints, m) = any_constraints::<1>(1);
            (
                Pattern::Ordered(OrderedPattern {
                    relation: String::new(),
                    constraints,
                    span: sp(),
                }),
                Measures {
                    nodes: m.nodes + 1,
                    choices: 1,
                },
            )
        }
        1 => {
            let (constraints, m) = any_constraints::<1>(1);
            (
                Pattern::Template(TemplatePattern {
                    template: String::new(),
                    slot_constraints: vec![SlotConstraint {
                        slot_name: String::new(),
                        constraints,
                        span: sp(),
                    }],
                    span: sp(),
                }),
                Measures {
                    nodes: m.nodes + 1,
                    choices: 1,
                },
            )
        }
        _ => (
            Pattern::Test(SExpr::List(Vec::new(), sp()), sp()),
            Measures {
                nodes: 1,
                choices: 1,
            },
        ),
    }
}

/// Up to `W` patterns of depth <= `depth`.
fn any_patterns<const W: usize>(depth: u32) -> (Vec<Pattern>, Measures) {
    let n: usize = kani::any_where(|&n: &usize| n <= W);
    let mut out = Vec::with_capacity(W);
    let mut m = Measures::EMPTY;
    let mut i = 0;
    while i < n {
        let (p, pm) = any_pattern(depth);
        out.push(p);
        m = m.join(pm);
        i += 1;
    }
    (out, m)
}

/// A rule with the given LHS and a symbolic span.
fn rule_with(patterns: Vec<Pattern>) -> RuleConstruct {
    let start = Position {
        offset: kani::any(),
        line: kani::any(),
        column: kani::any(),
    };
    let end = Position {
        offset: kani::any(),
        line: kani::any(),
        column: kani::any(),
    };
    RuleConstruct {
        name: String::from("r"),
        span: Span::new(start, end, FileId(0)),
        comment: None,
        salience: 0,
        salience_expression: None,
        auto_focus: false,
        patterns,
        actions: Vec::new(),
    }
}

/// Spec source size of a rule (0 for an inverted span).
fn spec_source_bytes(rule: &RuleConstruct) -> u128 {
    let (s, e) = (rule.span.start.offset as u128, rule.span.end.offset as u128);
    if e > s {
        e - s
    } else {
        0
    }
}

/// `check_expansion` agrees with the spec verdict on every small LHS, every
/// span and every prior budget; on success it charges exactly the spec
/// estimate, on failure it leaves the budget unchanged and names a resource
/// whose spec estimate really exceeds its limit, reporting a lower bound of
/// that estimate.
#[kani::proof]
#[kani::unwind(10)]
fn check_expansion_matches_spec() {
    let (patterns, m) = any_patterns::<2>(1);
    let rule = rule_with(patterns);
    let prior_nodes: usize = kani::any();
    let prior_bytes: usize = kani::any();
    let mut budget = LoadBudget {
        nodes: prior_nodes,
        bytes: prior_bytes,
    };

    let alternatives = m.choices;
    let node_work = m.nodes * alternatives;
    let byte_work = spec_source_bytes(&rule) * alternatives;
    let per_rule_ok = alternatives <= 256 && node_work <= 16_384 && byte_work <= 8 * MIB;
    let budget_nodes_ok = prior_nodes as u128 + node_work <= MIB;
    let budget_bytes_ok = prior_bytes as u128 + byte_work <= 32 * MIB;
    let spec_ok = per_rule_ok && budget_nodes_ok && budget_bytes_ok;

    match check_expansion(&rule, &mut budget) {
        Ok(()) => {
            assert!(spec_ok);
            assert_eq!(budget.nodes as u128, prior_nodes as u128 + node_work);
            assert_eq!(budget.bytes as u128, prior_bytes as u128 + byte_work);
        }
        Err(LoadError::ResourceLimit {
            rule: name,
            resource,
            required,
            limit,
            line,
            column,
        }) => {
            assert!(!spec_ok);
            assert_eq!(budget.nodes, prior_nodes);
            assert_eq!(budget.bytes, prior_bytes);
            assert_eq!(name, "r");
            assert_eq!(line, rule.span.start.line);
            assert_eq!(column, rule.span.start.column);
            assert!(required > limit);
            let required = required as u128;
            match resource {
                "disjunction alternatives estimate" => {
                    assert_eq!(limit, MAX_RULE_ALTERNATIVES);
                    assert!(alternatives > 256 && required <= alternatives);
                }
                "expanded pattern nodes estimate" => {
                    assert_eq!(limit, MAX_EXPANDED_PATTERN_NODES);
                    assert!(node_work > 16_384 && required <= node_work);
                }
                "expanded source bytes estimate" => {
                    assert_eq!(limit, MAX_EXPANDED_RULE_BYTES);
                    assert!(byte_work > 8 * MIB && required <= byte_work);
                }
                "load expansion node work" => {
                    assert_eq!(limit, MAX_LOAD_PATTERN_NODES);
                    assert!(per_rule_ok && !budget_nodes_ok);
                    let total = prior_nodes as u128 + node_work;
                    assert_eq!(required, total.min(usize::MAX as u128));
                }
                "load expansion byte work" => {
                    assert_eq!(limit, MAX_LOAD_EXPANDED_BYTES);
                    assert!(per_rule_ok && budget_nodes_ok && !budget_bytes_ok);
                    let total = prior_bytes as u128 + byte_work;
                    assert_eq!(required, total.min(usize::MAX as u128));
                }
                _ => panic!("unexpected resource"),
            }
        }
        Err(_) => panic!("unexpected error kind"),
    }

    kani::cover!(spec_ok && alternatives > 1, "accepted with disjunctions");
    kani::cover!(!per_rule_ok, "rejected by a per-rule estimate");
    kani::cover!(per_rule_ok && !budget_nodes_ok, "rejected by the node budget");
    kani::cover!(
        per_rule_ok && budget_nodes_ok && !budget_bytes_ok,
        "rejected by the byte budget"
    );
}
