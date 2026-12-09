//! Kani proof harnesses for `source_limits`.
//!
//! The specification is written independently from the module doc ("the
//! estimate is deliberately conservative: independent choice counts are
//! multiplied"), the constants' names, the `ResourceLimit` message
//! ("{resource} requires at least {required}", loader.rs:536) and the
//! comments of `check_expansion`; see the block comment below. Spec
//! arithmetic is unbounded (`u128` on these small trees).
//!
//! What is proved, on the production code:
//!
//! - `check_source_size_exact`: for every `usize`, accepts iff it is at most
//!   16 MiB, and otherwise reports rule `<source>`, resource `source bytes`,
//!   `required` = the size, limit 16 MiB, line and column 1.
//! - `charge_exact`: for every prior budget and charge, `LoadBudget::charge`
//!   accepts iff both unbounded totals stay within 1 Mi nodes and 32 MiB,
//!   then adds exactly; on failure the budget is unchanged, the node limit
//!   is reported first and `required` is the total saturated at
//!   `usize::MAX` (covers reach both saturations).
//! - `check_expansion_matches_spec` (`check_against_spec`): exact
//!   characterization. `check_expansion` accepts iff alternatives <= 256,
//!   nodes * alternatives <= 16384, bytes * alternatives <= 8 MiB and the
//!   budget totals stay within their limits; on success it charges exactly
//!   nodes * alternatives and bytes * alternatives; on failure the budget is
//!   unchanged and the error names a resource whose unbounded estimate
//!   really exceeds its limit, with `required` a lower bound of it (the
//!   exact saturated total for the budget), and the rule's name, start line
//!   and column. [every LHS of at most 2 CEs of depth <= 1, i.e. `or`/`and`
//!   /`not`/`exists`/`forall`/`logical`/assigned CEs over at most 2 ordered,
//!   template or test CEs, each fact pattern with at most one constraint of
//!   depth <= 1 (`&`, `|`, `~`); every span (including inverted and
//!   saturating ones) and every prior budget.] Resource names are told
//!   apart by length and one byte here (see `classify`).
//! - `check_expansion_matches_spec_at_the_limits`: the same, with full
//!   resource names, on the trees that reach the per-rule alternatives and
//!   node limits: `k <= 9` binary `or` CEs and one ordered pattern with
//!   `c <= 41` constraints, every span and prior budget.
//! - `estimate_bounds_reference_enumeration`: a reference enumerator of the
//!   disjunction products (below) yields at least one and at most
//!   `alternatives` products, exactly `alternatives` for normalized shapes
//!   (every `or` a direct conjunct with `or`-free branches); their node
//!   counts sum to at most the charged node work and their texts (own text
//!   of the kept elements plus the header/RHS overhead, with the rule's span
//!   holding exactly all text) to at most the charged byte work. [an
//!   optional CE of depth <= 2 and an optional CE of depth <= 1,
//!   constraint-free fact patterns, own widths 0..=3, overhead 1..=256.]
//! - `check_expansion_is_monotone`: if `check_expansion` accepts a rule
//!   whose LHS wraps a CE `p` (in `not`, an assignment, `and`/`or`/`exists`/
//!   `forall`/`logical`, alone or with a sibling, or beside a sibling
//!   conjunct) with a span at least as long and a prior budget at least as
//!   large, it accepts the rule whose LHS is `p` and charges it no more.
//!   [`p` of depth <= 1 with constraint depth <= 1, sibling of depth 0,
//!   every span and budget pair.]
//!
//! The absence of arithmetic overflow and panics in `check_source_size`,
//! `charge`, `check_expansion` and `check` on these inputs (including the
//! saturating products at `usize::MAX`) is covered by Kani's default checks
//! in every harness.
//!
//! Gaps: tree sizes are bounded as stated; the unbounded versions of the
//! characterization, safety, enumeration bound and monotonicity are proved
//! on a model in verification/verus/source_limits.rs. The reference
//! enumerator expands every `or` wherever it occurs (the full disjunctive
//! expansion); the production pipeline (`normalize_nested_or_ces` then
//! `expand_or_patterns`, loader.rs) is not run here: it is private to the
//! loader, and its normalization can duplicate CEs under negation, which is
//! why the loader re-runs `check_expansion` on its output. `read_source_file`
//! (file I/O) is not covered.

use super::*;
use ferric_rules_parser::{
    FileId, LiteralKind, LiteralValue, OrderedPattern, Position, SExpr, SlotConstraint, Span,
    TemplatePattern,
};

const MIB: u128 = 1024 * 1024;

// ---------------------------------------------------------------------------
// Independent specification (from the module doc, the constants' names, the
// `ResourceLimit` message "requires at least {required}" (loader.rs:536) and
// the comments of `check_expansion`):
//
// * every pattern CE and every constraint is one node of work;
// * a pattern-level `(or ...)` with `n` branches multiplies the number of
//   alternatives by its choice count (`n`, or 1 for an empty group, which
//   `expand_or_patterns` leaves as one variant); every other CE multiplies
//   by 1; field disjunctions (`a|b`) are one Boolean test and do not
//   multiply ("independent choice counts are multiplied even when some
//   alternatives would share work");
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

/// A point span (spans below the rule are not read by `check_expansion`).
fn sp() -> Span {
    Span::point(Position::new(), FileId(0))
}

/// A span `[0, w)` with a symbolic width `w <= 3`: the node's own source
/// text in the enumeration harness (its text minus its children's).
fn any_span() -> Span {
    let width = usize::from(kani::any::<u8>() & 3);
    let start = Position::new();
    let end = Position {
        offset: width,
        line: 1,
        column: 1,
    };
    Span::new(start, end, FileId(0))
}

/// Byte width of a span as generated by `any_span`.
fn width(span: &Span) -> u128 {
    (span.end.offset - span.start.offset) as u128
}

/// A leaf constraint (every non-`&`/`|`/`~` constraint is handled alike).
fn any_leaf_constraint() -> Constraint {
    if kani::any() {
        Constraint::Wildcard(any_span())
    } else {
        Constraint::Literal(LiteralValue {
            value: LiteralKind::Integer(0),
            span: any_span(),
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
                return (Constraint::Not(Box::new(inner), any_span()), m);
            }
            1 => {
                let (children, m) = any_constraints::<2>(depth - 1);
                return (
                    Constraint::And(children, any_span()),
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
                    Constraint::Or(children, any_span()),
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

/// A pattern CE of nesting depth <= `depth` whose fact patterns hold at most
/// one constraint of depth <= `cdepth`, with its spec measures.
fn any_pattern(depth: u32, cdepth: u32) -> (Pattern, Measures) {
    let tag: u8 = kani::any();
    if depth > 0 {
        match tag {
            0 => {
                let (inner, m) = any_pattern(depth - 1, cdepth);
                return (
                    Pattern::Not(Box::new(inner), any_span()),
                    Measures {
                        nodes: m.nodes + 1,
                        choices: m.choices,
                    },
                );
            }
            1 => {
                let (inner, m) = any_pattern(depth - 1, cdepth);
                return (
                    Pattern::Assigned {
                        variable: String::new(),
                        pattern: Box::new(inner),
                        span: any_span(),
                    },
                    Measures {
                        nodes: m.nodes + 1,
                        choices: m.choices,
                    },
                );
            }
            2..=6 => {
                let (children, m) = any_patterns::<2>(depth - 1, cdepth);
                let n = children.len() as u128;
                let span = any_span();
                let (pattern, own_choices) = match tag {
                    2 => (Pattern::And(children, span), 1),
                    3 => (Pattern::Or(children, span), n.max(1)),
                    4 => (Pattern::Exists(children, span), 1),
                    5 => (Pattern::Forall(children, span), 1),
                    _ => (Pattern::Logical(children, span), 1),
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
            let (constraints, m) = any_constraints::<1>(cdepth);
            (
                Pattern::Ordered(OrderedPattern {
                    relation: String::new(),
                    constraints,
                    span: any_span(),
                }),
                Measures {
                    nodes: m.nodes + 1,
                    choices: 1,
                },
            )
        }
        1 => {
            let (constraints, m) = any_constraints::<1>(cdepth);
            (
                Pattern::Template(TemplatePattern {
                    template: String::new(),
                    slot_constraints: vec![SlotConstraint {
                        slot_name: String::new(),
                        constraints,
                        span: any_span(),
                    }],
                    span: any_span(),
                }),
                Measures {
                    nodes: m.nodes + 1,
                    choices: 1,
                },
            )
        }
        _ => (
            Pattern::Test(SExpr::List(Vec::new(), sp()), any_span()),
            Measures {
                nodes: 1,
                choices: 1,
            },
        ),
    }
}

/// Up to `W` patterns of depth <= `depth`.
fn any_patterns<const W: usize>(depth: u32, cdepth: u32) -> (Vec<Pattern>, Measures) {
    let n: usize = kani::any_where(|&n: &usize| n <= W);
    let mut out = Vec::with_capacity(W);
    let mut m = Measures::EMPTY;
    let mut i = 0;
    while i < n {
        let (p, pm) = any_pattern(depth, cdepth);
        out.push(p);
        m = m.join(pm);
        i += 1;
    }
    (out, m)
}

/// A rule with the given LHS and the given span offsets; line and column
/// are symbolic (they are only copied into diagnostics).
fn rule_with(patterns: Vec<Pattern>, start: usize, end: usize) -> RuleConstruct {
    let start = Position {
        offset: start,
        line: kani::any(),
        column: kani::any(),
    };
    let end = Position {
        offset: end,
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

/// The spec verdict and estimates for a rule whose LHS has measures `m`.
struct SpecVerdict {
    alternatives: u128,
    node_work: u128,
    byte_work: u128,
    per_rule_ok: bool,
    budget_nodes_ok: bool,
    budget_bytes_ok: bool,
}

impl SpecVerdict {
    fn new(m: Measures, rule: &RuleConstruct, prior: (usize, usize)) -> Self {
        let alternatives = m.choices;
        let node_work = m.nodes * alternatives;
        let byte_work = spec_source_bytes(rule) * alternatives;
        let per_rule_ok = alternatives <= 256 && node_work <= 16_384 && byte_work <= 8 * MIB;
        Self {
            alternatives,
            node_work,
            byte_work,
            per_rule_ok,
            budget_nodes_ok: prior.0 as u128 + node_work <= MIB,
            budget_bytes_ok: prior.1 as u128 + byte_work <= 32 * MIB,
        }
    }

    fn ok(&self) -> bool {
        self.per_rule_ok && self.budget_nodes_ok && self.budget_bytes_ok
    }
}

/// The five resources `check_expansion` (with `charge`) can report.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Resource {
    Alternatives,
    PatternNodes,
    SourceBytes,
    LoadNodes,
    LoadBytes,
}

/// Identifies a reported resource name by its length and its 16th byte,
/// which tell the five documented names apart without a byte-by-byte
/// comparison (whose loop needs an unwinding bound of 34, more than the
/// tree harnesses can afford); with `FULL`, also checks the whole name.
fn classify<const FULL: bool>(resource: &str) -> Resource {
    let (kind, name) = match (resource.len(), resource.as_bytes()[15]) {
        (33, _) => (Resource::Alternatives, "disjunction alternatives estimate"),
        (31, _) => (Resource::PatternNodes, "expanded pattern nodes estimate"),
        (30, _) => (Resource::SourceBytes, "expanded source bytes estimate"),
        (24, b'n') => (Resource::LoadNodes, "load expansion node work"),
        (24, b'b') => (Resource::LoadBytes, "load expansion byte work"),
        _ => panic!("unexpected resource"),
    };
    if FULL {
        assert!(resource == name);
    }
    kind
}

/// Runs `check_expansion` on `rule` from the prior budget `prior` and checks
/// it against the spec verdict: on success it charges exactly the spec
/// estimates; on failure the budget is unchanged and the error names a
/// resource whose spec estimate really exceeds its limit, with `required`
/// a lower bound of that estimate (exactly the saturated total for the load
/// budget), and the rule's name and start line/column.
fn check_against_spec<const FULL: bool>(
    rule: &RuleConstruct,
    m: Measures,
    prior: (usize, usize),
) -> SpecVerdict {
    let spec = SpecVerdict::new(m, rule, prior);
    let mut budget = LoadBudget {
        nodes: prior.0,
        bytes: prior.1,
    };
    match check_expansion(rule, &mut budget) {
        Ok(()) => {
            assert!(spec.ok());
            assert_eq!(budget.nodes as u128, prior.0 as u128 + spec.node_work);
            assert_eq!(budget.bytes as u128, prior.1 as u128 + spec.byte_work);
        }
        Err(LoadError::ResourceLimit {
            rule: name,
            resource,
            required,
            limit,
            line,
            column,
        }) => {
            assert!(!spec.ok());
            assert_eq!(budget.nodes, prior.0);
            assert_eq!(budget.bytes, prior.1);
            assert!(name == "r");
            assert_eq!(line, rule.span.start.line);
            assert_eq!(column, rule.span.start.column);
            assert!(required > limit);
            let required = required as u128;
            match classify::<FULL>(resource) {
                Resource::Alternatives => {
                    assert_eq!(limit, MAX_RULE_ALTERNATIVES);
                    assert!(spec.alternatives > 256 && required <= spec.alternatives);
                }
                Resource::PatternNodes => {
                    assert_eq!(limit, MAX_EXPANDED_PATTERN_NODES);
                    assert!(spec.node_work > 16_384 && required <= spec.node_work);
                }
                Resource::SourceBytes => {
                    assert_eq!(limit, MAX_EXPANDED_RULE_BYTES);
                    assert!(spec.byte_work > 8 * MIB && required <= spec.byte_work);
                }
                Resource::LoadNodes => {
                    assert_eq!(limit, MAX_LOAD_PATTERN_NODES);
                    assert!(spec.per_rule_ok && !spec.budget_nodes_ok);
                    let total = prior.0 as u128 + spec.node_work;
                    assert_eq!(required, total.min(usize::MAX as u128));
                }
                Resource::LoadBytes => {
                    assert_eq!(limit, MAX_LOAD_EXPANDED_BYTES);
                    assert!(spec.per_rule_ok && spec.budget_nodes_ok && !spec.budget_bytes_ok);
                    let total = prior.1 as u128 + spec.byte_work;
                    assert_eq!(required, total.min(usize::MAX as u128));
                }
            }
        }
        Err(_) => panic!("unexpected error kind"),
    }
    spec
}

// ---------------------------------------------------------------------------
// check_source_size and LoadBudget::charge
// ---------------------------------------------------------------------------

/// `check_source_size` accepts exactly the sizes `<= 16 MiB` and reports the
/// documented diagnostic otherwise, for every `usize`.
#[kani::proof]
#[kani::unwind(16)]
fn check_source_size_exact() {
    let bytes: usize = kani::any();
    match check_source_size(bytes) {
        Ok(()) => {
            assert!(bytes as u128 <= 16 * MIB);
        }
        Err(LoadError::ResourceLimit {
            rule,
            resource,
            required,
            limit,
            line,
            column,
        }) => {
            assert!(bytes as u128 > 16 * MIB);
            assert!(rule == "<source>");
            assert!(resource == "source bytes");
            assert_eq!(required, bytes);
            assert_eq!(limit, MAX_SOURCE_BYTES);
            assert_eq!(MAX_SOURCE_BYTES as u128, 16 * MIB);
            assert_eq!((line, column), (1, 1));
        }
        Err(_) => panic!("unexpected error kind"),
    }
}

/// `LoadBudget::charge` accepts iff both running totals (in unbounded
/// arithmetic) stay within 1 Mi nodes and 32 MiB, adds exactly on success,
/// and on failure leaves the budget unchanged and reports the node total
/// first, saturated at `usize::MAX`, for every prior budget and charge.
#[kani::proof]
#[kani::unwind(34)]
fn charge_exact() {
    let prior = (kani::any::<usize>(), kani::any::<usize>());
    let charge = (kani::any::<usize>(), kani::any::<usize>());
    let rule = rule_with(Vec::new(), 0, 0);
    let mut budget = LoadBudget {
        nodes: prior.0,
        bytes: prior.1,
    };
    let nodes_total = prior.0 as u128 + charge.0 as u128;
    let bytes_total = prior.1 as u128 + charge.1 as u128;
    let nodes_ok = nodes_total <= MIB;
    let bytes_ok = bytes_total <= 32 * MIB;
    match budget.charge(&rule, charge.0, charge.1) {
        Ok(()) => {
            assert!(nodes_ok && bytes_ok);
            assert_eq!(budget.nodes as u128, nodes_total);
            assert_eq!(budget.bytes as u128, bytes_total);
        }
        Err(LoadError::ResourceLimit {
            rule: name,
            resource,
            required,
            limit,
            line,
            column,
        }) => {
            assert_eq!((budget.nodes, budget.bytes), prior);
            assert!(name == "r");
            assert_eq!(line, rule.span.start.line);
            assert_eq!(column, rule.span.start.column);
            if nodes_ok {
                assert!(!bytes_ok);
                assert!(classify::<true>(resource) == Resource::LoadBytes);
                assert_eq!(limit, MAX_LOAD_EXPANDED_BYTES);
                assert_eq!(required as u128, bytes_total.min(usize::MAX as u128));
            } else {
                assert!(classify::<true>(resource) == Resource::LoadNodes);
                assert_eq!(limit, MAX_LOAD_PATTERN_NODES);
                assert_eq!(required as u128, nodes_total.min(usize::MAX as u128));
            }
        }
        Err(_) => panic!("unexpected error kind"),
    }
    kani::cover!(nodes_ok && bytes_ok, "accepted");
    kani::cover!(!nodes_ok && !bytes_ok, "both over: nodes reported");
    kani::cover!(nodes_ok && !bytes_ok, "bytes over");
    kani::cover!(nodes_total > usize::MAX as u128, "node total saturates");
    kani::cover!(bytes_total > usize::MAX as u128, "byte total saturates");
}

// ---------------------------------------------------------------------------
// check_expansion: exact characterization
// ---------------------------------------------------------------------------

/// `check_expansion` agrees with the spec verdict (`check_against_spec`) on
/// every LHS of at most 2 top-level CEs of depth <= 1 (so `or` groups of up
/// to 2 branches) whose fact patterns hold at most one leaf constraint, for
/// every span and every prior budget. (With constraints of depth 1 inside
/// these trees CBMC ran out of memory; nested constraints are covered by
/// `check_expansion_matches_spec_constraints`.)
#[kani::proof]
#[kani::unwind(4)]
fn check_expansion_matches_spec() {
    let (patterns, m) = any_patterns::<2>(1, 0);
    let rule = rule_with(patterns, kani::any(), kani::any());
    let prior = (kani::any::<usize>(), kani::any::<usize>());
    let spec = check_against_spec::<false>(&rule, m, prior);

    kani::cover!(spec.ok() && spec.alternatives == 4, "accepted, two `or`s");
    kani::cover!(!spec.per_rule_ok, "rejected by a per-rule estimate");
    kani::cover!(
        spec.byte_work > usize::MAX as u128,
        "byte estimate saturates usize"
    );
    kani::cover!(
        spec.per_rule_ok && !spec.budget_nodes_ok,
        "rejected by the node budget"
    );
    kani::cover!(
        spec.per_rule_ok && spec.budget_nodes_ok && !spec.budget_bytes_ok,
        "rejected by the byte budget"
    );
    kani::cover!(spec.ok() && m.nodes >= 9, "accepted, nine nodes");
    kani::cover!(
        spec.ok() && spec_source_bytes(&rule) == 0 && rule.span.end.offset < rule.span.start.offset,
        "accepted, inverted span"
    );
}

/// `check_expansion` agrees with the spec verdict on every LHS made of one
/// ordered or template pattern holding at most 2 constraints of depth <= 1
/// (`&`, `|`, `~` over leaves: field disjunctions must not multiply the
/// alternatives), for every span and every prior budget.
#[kani::proof]
#[kani::unwind(4)]
fn check_expansion_matches_spec_constraints() {
    let (constraints, cm) = any_constraints::<2>(1);
    let pattern = if kani::any() {
        Pattern::Ordered(OrderedPattern {
            relation: String::new(),
            constraints,
            span: sp(),
        })
    } else {
        Pattern::Template(TemplatePattern {
            template: String::new(),
            slot_constraints: vec![SlotConstraint {
                slot_name: String::new(),
                constraints,
                span: sp(),
            }],
            span: sp(),
        })
    };
    let m = Measures {
        nodes: cm.nodes + 1,
        choices: 1,
    };
    let rule = rule_with(vec![pattern], kani::any(), kani::any());
    let prior = (kani::any::<usize>(), kani::any::<usize>());
    let spec = check_against_spec::<false>(&rule, m, prior);

    kani::cover!(spec.ok() && m.nodes == 7, "accepted, seven nodes");
    kani::cover!(!spec.per_rule_ok, "rejected by a per-rule estimate");
    kani::cover!(
        spec.per_rule_ok && !spec.budget_nodes_ok,
        "rejected by the node budget"
    );
}

/// The per-rule alternatives and node limits are only reachable with larger
/// trees: `k <= 9` binary `or` CEs followed by one ordered pattern with
/// `c <= 41` wildcard constraints (`3k + c + 1` nodes, `2^k` alternatives).
/// `check_expansion` agrees with the spec verdict on all of them, for every
/// span and every prior budget.
#[kani::proof]
#[kani::unwind(72)]
fn check_expansion_matches_spec_at_the_limits() {
    let k: usize = kani::any_where(|&k: &usize| k <= 9);
    let c: usize = kani::any_where(|&c: &usize| c <= 41);
    let leaf = || {
        Pattern::Ordered(OrderedPattern {
            relation: String::new(),
            constraints: Vec::new(),
            span: sp(),
        })
    };
    let mut patterns = Vec::with_capacity(10);
    let mut i = 0;
    while i < k {
        patterns.push(Pattern::Or(vec![leaf(), leaf()], sp()));
        i += 1;
    }
    let mut constraints = Vec::with_capacity(41);
    let mut j = 0;
    while j < c {
        constraints.push(Constraint::Wildcard(sp()));
        j += 1;
    }
    patterns.push(Pattern::Ordered(OrderedPattern {
        relation: String::new(),
        constraints,
        span: sp(),
    }));
    let m = Measures {
        nodes: 3 * k as u128 + c as u128 + 1,
        choices: 1u128 << k,
    };
    let rule = rule_with(patterns, kani::any(), kani::any());
    let prior = (kani::any::<usize>(), kani::any::<usize>());
    let spec = check_against_spec::<true>(&rule, m, prior);

    kani::cover!(spec.alternatives > 256, "alternatives over the limit");
    kani::cover!(
        spec.alternatives == 256 && spec.node_work > 16_384,
        "nodes over the limit"
    );
    kani::cover!(
        spec.ok() && spec.alternatives == 256 && spec.node_work == 16_384,
        "accepted at both limits"
    );
}

// ---------------------------------------------------------------------------
// Reference enumerator: the disjunction products
// ---------------------------------------------------------------------------
//
// Written from the documented semantics of `(or ...)` CEs (a rule with
// `(or P1 P2)` stands for one rule per branch; several `or` CEs give the
// Cartesian product, loader.rs `compile_rule_construct`), applied to every
// pattern-level `or` wherever it occurs (the estimate does not distinguish
// positions): a product is an `or`-free copy of the LHS that keeps one
// branch of every non-empty `or`. An empty `(or)` has no branch to choose
// and is kept as is (one product). Field disjunctions are not expanded.

/// The products of one CE.
fn expand_ce(pattern: &Pattern) -> Vec<Pattern> {
    match pattern {
        Pattern::Or(branches, _) if !branches.is_empty() => {
            let mut out = Vec::new();
            for branch in branches {
                out.extend(expand_ce(branch));
            }
            out
        }
        Pattern::Not(inner, span) => expand_ce(inner)
            .into_iter()
            .map(|p| Pattern::Not(Box::new(p), *span))
            .collect(),
        Pattern::Assigned {
            variable,
            pattern: inner,
            span,
        } => expand_ce(inner)
            .into_iter()
            .map(|p| Pattern::Assigned {
                variable: variable.clone(),
                pattern: Box::new(p),
                span: *span,
            })
            .collect(),
        Pattern::And(children, span) => expand_conjunction(children)
            .into_iter()
            .map(|c| Pattern::And(c, *span))
            .collect(),
        Pattern::Exists(children, span) => expand_conjunction(children)
            .into_iter()
            .map(|c| Pattern::Exists(c, *span))
            .collect(),
        Pattern::Forall(children, span) => expand_conjunction(children)
            .into_iter()
            .map(|c| Pattern::Forall(c, *span))
            .collect(),
        Pattern::Logical(children, span) => expand_conjunction(children)
            .into_iter()
            .map(|c| Pattern::Logical(c, *span))
            .collect(),
        _ => vec![pattern.clone()],
    }
}

/// The products of a conjunction (the LHS or a CE's children): every
/// combination of one product per conjunct.
fn expand_conjunction(patterns: &[Pattern]) -> Vec<Vec<Pattern>> {
    let mut products: Vec<Vec<Pattern>> = vec![Vec::new()];
    for pattern in patterns {
        let options = expand_ce(pattern);
        let mut next = Vec::new();
        for prefix in &products {
            for option in &options {
                let mut product = prefix.clone();
                product.push(option.clone());
                next.push(product);
            }
        }
        products = next;
    }
    products
}

/// Nodes and own source bytes of a constraint tree.
fn constraint_size(constraint: &Constraint) -> (u128, u128) {
    match constraint {
        Constraint::Not(inner, span) => {
            let (n, b) = constraint_size(inner);
            (n + 1, b + width(span))
        }
        Constraint::And(children, span) | Constraint::Or(children, span) => {
            let (n, b) = constraints_size(children);
            (n + 1, b + width(span))
        }
        Constraint::Wildcard(span) => (1, width(span)),
        Constraint::Literal(literal) => (1, width(&literal.span)),
        _ => panic!("not generated"),
    }
}

fn constraints_size(constraints: &[Constraint]) -> (u128, u128) {
    let mut total = (0, 0);
    for constraint in constraints {
        let (n, b) = constraint_size(constraint);
        total = (total.0 + n, total.1 + b);
    }
    total
}

/// Nodes (CEs and constraints) and own source bytes (the widths of its CEs,
/// slots and constraints) of a CE tree.
fn ce_size(pattern: &Pattern) -> (u128, u128) {
    match pattern {
        Pattern::Ordered(p) => {
            let (n, b) = constraints_size(&p.constraints);
            (n + 1, b + width(&p.span))
        }
        Pattern::Template(p) => {
            let mut total = (1, width(&p.span));
            for slot in &p.slot_constraints {
                let (n, b) = constraints_size(&slot.constraints);
                total = (total.0 + n, total.1 + b + width(&slot.span));
            }
            total
        }
        Pattern::Test(_, span) => (1, width(span)),
        Pattern::Not(inner, span)
        | Pattern::Assigned {
            pattern: inner,
            span,
            ..
        } => {
            let (n, b) = ce_size(inner);
            (n + 1, b + width(span))
        }
        Pattern::And(children, span)
        | Pattern::Or(children, span)
        | Pattern::Exists(children, span)
        | Pattern::Forall(children, span)
        | Pattern::Logical(children, span) => {
            let (n, b) = ces_size(children);
            (n + 1, b + width(span))
        }
    }
}

fn ces_size(patterns: &[Pattern]) -> (u128, u128) {
    let mut total = (0, 0);
    for pattern in patterns {
        let (n, b) = ce_size(pattern);
        total = (total.0 + n, total.1 + b);
    }
    total
}

/// Whether a CE tree contains a non-empty `or` CE.
fn has_choice(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Or(branches, _) => !branches.is_empty(),
        Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => has_choice(inner),
        Pattern::And(children, _)
        | Pattern::Exists(children, _)
        | Pattern::Forall(children, _)
        | Pattern::Logical(children, _) => children.iter().any(has_choice),
        _ => false,
    }
}

/// Every product the estimate admits is covered: for every LHS made of an
/// optional CE of depth <= 2 (so `or` groups nested in any CE, including
/// `not`/`exists` and other `or`s) followed by an optional CE of depth <= 1,
/// with constraint-free fact patterns, every own-width assignment and every
/// RHS size, `check_expansion` accepts from an empty budget, and the
/// reference enumeration has
///
/// - at most `alternatives` products (`products * source_bytes <= charged
///   bytes`, with `source_bytes >= 1`), exactly as many when every `or` is a
///   direct conjunct of the LHS whose branches contain no `or` (the shape
///   `normalize_nested_or_ces` produces before `expand_or_patterns`);
/// - in total at most the charged node work (`nodes * alternatives`); and
/// - in total at most the charged byte work (`source_bytes * alternatives`),
///   where a product's text is its kept CEs' and constraints' own text plus
///   the rule's header and RHS (`overhead`), and the rule's span is exactly
///   all of its text.
#[kani::proof]
#[kani::unwind(9)]
fn estimate_bounds_reference_enumeration() {
    let mut patterns = Vec::with_capacity(2);
    if kani::any() {
        patterns.push(any_pattern(2, 0).0);
    }
    if kani::any() {
        patterns.push(any_pattern(1, 0).0);
    }
    let (_, lhs_bytes) = ces_size(&patterns);
    let overhead = usize::from(kani::any::<u8>()) + 1;
    let start: usize = kani::any_where(|&s: &usize| s <= 1 << 40);
    let end = start + lhs_bytes as usize + overhead;
    let rule = rule_with(patterns, start, end);
    let source_bytes = (end - start) as u128;

    let mut budget = LoadBudget::default();
    assert!(check_expansion(&rule, &mut budget).is_ok());
    let charged_nodes = budget.nodes as u128;
    let charged_bytes = budget.bytes as u128;

    let products = expand_conjunction(&rule.patterns);
    let count = products.len() as u128;
    let mut total_nodes = 0u128;
    let mut total_bytes = 0u128;
    for product in &products {
        assert!(!product.iter().any(has_choice));
        let (n, b) = ces_size(product);
        total_nodes += n;
        total_bytes += b + overhead as u128;
    }
    assert!(count >= 1);
    assert!(count * source_bytes <= charged_bytes);
    assert!(total_nodes <= charged_nodes);
    assert!(total_bytes <= charged_bytes);

    let normalized = rule.patterns.iter().all(|p| match p {
        Pattern::Or(branches, _) => !branches.iter().any(has_choice),
        p => !has_choice(p),
    });
    if normalized {
        assert_eq!(count * source_bytes, charged_bytes);
    }

    kani::cover!(count == 4, "four products");
    kani::cover!(
        count == 2 && !normalized,
        "`or` below another CE: estimate strict"
    );
    kani::cover!(count == 4 && normalized, "two top-level `or`s: exact");
    kani::cover!(
        total_nodes == charged_nodes && count > 1,
        "node bound tight with several products"
    );
}

// ---------------------------------------------------------------------------
// Monotonicity
// ---------------------------------------------------------------------------

/// The estimate is monotone in its sub-results: if `check_expansion`
/// accepts a rule whose LHS is `C[p]` — `p` wrapped by any CE (`not`, a fact
/// assignment, `and`/`or`/`exists`/`forall`/`logical` with a sibling or
/// alone) or with a sibling conjunct — with a span at least as long and a
/// prior budget at least as large, then it accepts the rule whose LHS is
/// `p` and charges it no more node or byte work, for every `p` of depth
/// <= 1 (fact patterns with at most one leaf constraint), sibling of depth
/// 0, span pair and budget pair.
#[kani::proof]
#[kani::unwind(4)]
fn check_expansion_is_monotone() {
    let (p, _) = any_pattern(1, 0);
    let (q, _) = any_pattern(0, 0);
    let wrap: u8 = kani::any_where(|&w: &u8| w <= 8);
    let inner = p.clone();
    let pair = |p: Pattern, q: Pattern| {
        if kani::any() {
            vec![p, q]
        } else {
            vec![q, p]
        }
    };
    let big_lhs = match wrap {
        0 => vec![Pattern::Not(Box::new(inner), sp())],
        1 => vec![Pattern::Assigned {
            variable: String::new(),
            pattern: Box::new(inner),
            span: sp(),
        }],
        2 => vec![Pattern::And(pair(inner, q), sp())],
        3 => vec![Pattern::Or(pair(inner, q), sp())],
        4 => vec![Pattern::Or(vec![inner], sp())],
        5 => vec![Pattern::Exists(pair(inner, q), sp())],
        6 => vec![Pattern::Forall(pair(inner, q), sp())],
        7 => vec![Pattern::Logical(vec![inner], sp())],
        _ => pair(inner, q),
    };
    let small_bytes: usize = kani::any();
    let big_bytes: usize = kani::any_where(|&b: &usize| b >= small_bytes);
    let small = rule_with(vec![p], 0, small_bytes);
    let big = rule_with(big_lhs, 0, big_bytes);
    let mut small_budget = LoadBudget {
        nodes: kani::any(),
        bytes: kani::any(),
    };
    let mut big_budget = LoadBudget {
        nodes: kani::any_where(|&n: &usize| n >= small_budget.nodes),
        bytes: kani::any_where(|&b: &usize| b >= small_budget.bytes),
    };
    let small_prior = (small_budget.nodes, small_budget.bytes);
    let big_prior = (big_budget.nodes, big_budget.bytes);
    let big_ok = check_expansion(&big, &mut big_budget).is_ok();
    let small_ok = check_expansion(&small, &mut small_budget).is_ok();
    if big_ok {
        assert!(small_ok);
        assert!(small_budget.nodes - small_prior.0 <= big_budget.nodes - big_prior.0);
        assert!(small_budget.bytes - small_prior.1 <= big_budget.bytes - big_prior.1);
    }

    kani::cover!(big_ok && wrap == 3, "`or` with a sibling branch accepted");
    kani::cover!(!big_ok && small_ok, "wrapping crosses a limit");
    kani::cover!(big_ok && wrap == 8, "extra conjunct accepted");
}
