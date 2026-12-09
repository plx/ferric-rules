//! Kani proof harnesses for `source_limits`.
//!
//! The specification is written independently from the module doc ("the
//! estimate is deliberately conservative: independent choice counts are
//! multiplied"), the constants' names, the `ResourceLimit` message
//! ("{resource} requires at least {required}", loader.rs:536) and the
//! comments of `check_expansion`; see the block comment below. Spec
//! arithmetic is unbounded (`u128`), and the spec measures of a tree are
//! computed recursively (`spec_measures`), not by a worklist.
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
//!   and column. [the 13 LHS shapes of `lhs_shape`: every CE kind and
//!   wrapper, `or` nested under `not`, an assignment and another `or`,
//!   sibling `or`s (8 alternatives), empty and one-branch groups, test CEs,
//!   `&`/`|`/`~` field constraints; every span, including inverted ones and
//!   ones whose byte estimate saturates, and every prior budget.] Resource
//!   names are told apart by length and one byte here (`classify`).
//! - `check_expansion_matches_spec_at_the_limits`: the same, with full
//!   resource names, on the trees that reach the per-rule alternatives and
//!   node limits: `k` binary `or` CEs and one ordered pattern with `c`
//!   constraints for (k, c) = (9, 0), (8, 39), (8, 40), (7, 41); every span
//!   and prior budget.
//! - `estimate_bounds_reference_enumeration`: a reference enumerator of the
//!   disjunction products (below) yields at least one and at most
//!   `alternatives` products, exactly `alternatives` for normalized shapes
//!   (every `or` a direct conjunct with `or`-free branches); their node
//!   counts sum to at most the charged node work and their texts (own text
//!   of the kept elements plus the header/RHS overhead, with the rule's span
//!   holding exactly all text) to at most the charged byte work. [the shapes
//!   of `lhs_shape`, own widths 0..=3, overhead 1..=256.]
//! - `check_expansion_is_monotone`: if `check_expansion` accepts a rule
//!   whose LHS puts a CE `p` in a context (under `not` or an assignment, in
//!   any group alone or with a sibling, or beside a sibling conjunct) with a
//!   span at least as long and a prior budget at least as large, it accepts
//!   the rule whose LHS is `p` and charges it no more. [3 CEs `p`, 12
//!   contexts, every span and budget pair.]
//!
//! The absence of arithmetic overflow and panics in `check_source_size`,
//! `charge`, `check_expansion` and `check` on these inputs (including the
//! saturating products at `usize::MAX`) is covered by Kani's default checks
//! in every harness.
//!
//! Gaps: the trees are the listed concrete shapes (only spans, widths and
//! budgets are symbolic). Symbolic tree shapes ran CBMC out of memory (7 GB)
//! already for LHSs of two CEs of depth 1, and so did symbolic CE kinds on a
//! fixed skeleton; the unbounded characterization, safety, enumeration bound
//! and monotonicity, for every tree, are proved on a model in
//! verification/verus/source_limits.rs. The reference enumerator expands
//! every `or` wherever it occurs (the full disjunctive expansion); the
//! production pipeline (`normalize_nested_or_ces` then `expand_or_patterns`,
//! loader.rs) is not run here: it is private to the loader, and its
//! normalization can duplicate CEs under negation, which is why the loader
//! re-runs `check_expansion` on its output. `read_source_file` (file I/O)
//! is not covered.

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

// The trees are concrete (only the numbers around them are symbolic):
// symbolic tree shapes, and even symbolic CE kinds on fixed skeletons, made
// CBMC run out of memory (7 GB): every worklist entry then points into a
// symbolic set of heap objects. Each node gets its own span, whose width is
// symbolic (it is only read by the enumeration harness).

fn wild() -> Constraint {
    Constraint::Wildcard(any_span())
}

fn lit() -> Constraint {
    Constraint::Literal(LiteralValue {
        value: LiteralKind::Integer(0),
        span: any_span(),
    })
}

fn cnot(c: Constraint) -> Constraint {
    Constraint::Not(Box::new(c), any_span())
}

fn cand(cs: Vec<Constraint>) -> Constraint {
    Constraint::And(cs, any_span())
}

fn cor(cs: Vec<Constraint>) -> Constraint {
    Constraint::Or(cs, any_span())
}

fn ordered(constraints: Vec<Constraint>) -> Pattern {
    Pattern::Ordered(OrderedPattern {
        relation: String::new(),
        constraints,
        span: any_span(),
    })
}

fn template(constraints: Vec<Constraint>) -> Pattern {
    Pattern::Template(TemplatePattern {
        template: String::new(),
        slot_constraints: vec![SlotConstraint {
            slot_name: String::new(),
            constraints,
            span: any_span(),
        }],
        span: any_span(),
    })
}

fn fact() -> Pattern {
    ordered(Vec::new())
}

fn test_ce() -> Pattern {
    Pattern::Test(SExpr::List(Vec::new(), sp()), any_span())
}

fn not(p: Pattern) -> Pattern {
    Pattern::Not(Box::new(p), any_span())
}

fn assigned(p: Pattern) -> Pattern {
    Pattern::Assigned {
        variable: String::new(),
        pattern: Box::new(p),
        span: any_span(),
    }
}

fn and(ps: Vec<Pattern>) -> Pattern {
    Pattern::And(ps, any_span())
}

fn or(ps: Vec<Pattern>) -> Pattern {
    Pattern::Or(ps, any_span())
}

fn exists(ps: Vec<Pattern>) -> Pattern {
    Pattern::Exists(ps, any_span())
}

fn forall(ps: Vec<Pattern>) -> Pattern {
    Pattern::Forall(ps, any_span())
}

fn logical(ps: Vec<Pattern>) -> Pattern {
    Pattern::Logical(ps, any_span())
}

/// Spec alternatives of a CE: the product of the choice counts of the
/// pattern-level `or` CEs in it (an empty group is one choice); field
/// disjunctions do not count. Written recursively, from the spec above.
fn spec_choices(pattern: &Pattern) -> u128 {
    match pattern {
        Pattern::Or(branches, _) => {
            (branches.len() as u128).max(1) * branches.iter().map(spec_choices).product::<u128>()
        }
        Pattern::Not(inner, _) | Pattern::Assigned { pattern: inner, .. } => spec_choices(inner),
        Pattern::And(children, _)
        | Pattern::Exists(children, _)
        | Pattern::Forall(children, _)
        | Pattern::Logical(children, _) => children.iter().map(spec_choices).product(),
        Pattern::Ordered(_) | Pattern::Template(_) | Pattern::Test(..) => 1,
    }
}

/// Spec measures of an LHS: nodes (every CE and constraint, `ces_size`) and
/// alternatives (`spec_choices`).
fn spec_measures(patterns: &[Pattern]) -> Measures {
    Measures {
        nodes: ces_size(patterns).0,
        choices: patterns.iter().map(spec_choices).product(),
    }
}

/// Number of `lhs_shape`s.
const SHAPES: u8 = 13;

/// The LHS shapes the characterization harnesses run on: every CE kind and
/// wrapper, nested and sibling `or`s (also under `not`, an assignment and
/// another `or`), empty and one-branch groups, test CEs, and field
/// constraints with `&`, `|` and `~` (which must not multiply). Each shape
/// is built fresh where it is used (keeping trees in a `Vec` of trees made
/// CBMC lose track of their pointers).
fn lhs_shape(i: u8) -> Vec<Pattern> {
    match i {
        0 => vec![],
        1 => vec![ordered(vec![wild(), lit()])],
        2 => vec![template(vec![cnot(wild()), cor(vec![lit(), wild()])])],
        3 => vec![test_ce(), ordered(vec![cand(vec![wild(), cnot(lit())])])],
        4 => vec![or(vec![fact(), template(vec![])])],
        5 => vec![or(vec![])],
        6 => vec![or(vec![fact()])],
        7 => vec![not(or(vec![fact(), fact()]))],
        8 => vec![assigned(or(vec![fact(), template(vec![wild()])]))],
        9 => vec![and(vec![
            or(vec![fact(), fact()]),
            or(vec![fact(), fact(), fact()]),
        ])],
        10 => vec![
            exists(vec![or(vec![fact(), fact()])]),
            forall(vec![fact(), fact()]),
            logical(vec![fact()]),
        ],
        11 => vec![or(vec![or(vec![fact(), fact()]), fact()])],
        _ => vec![
            or(vec![fact(), fact()]),
            or(vec![fact(), fact()]),
            or(vec![fact(), fact()]),
        ],
    }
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
/// every LHS of `lhs_shape` (13 shapes of up to 9 nodes and 8
/// alternatives), for every span (including inverted ones and ones whose
/// byte estimate saturates `usize`) and every prior budget.
#[kani::proof]
#[kani::unwind(16)]
fn check_expansion_matches_spec() {
    let mut accepted_eight = false;
    let mut per_rule = false;
    let mut saturating = false;
    let mut node_budget = false;
    let mut byte_budget = false;
    let mut inverted = false;
    for i in 0..SHAPES {
        let patterns = lhs_shape(i);
        let m = spec_measures(&patterns);
        let rule = rule_with(patterns, kani::any(), kani::any());
        let prior = (kani::any::<usize>(), kani::any::<usize>());
        let spec = check_against_spec::<false>(&rule, m, prior);
        accepted_eight |= spec.ok() && spec.alternatives == 8;
        per_rule |= !spec.per_rule_ok;
        saturating |= spec.byte_work > usize::MAX as u128;
        node_budget |= spec.per_rule_ok && !spec.budget_nodes_ok;
        byte_budget |= spec.per_rule_ok && spec.budget_nodes_ok && !spec.budget_bytes_ok;
        inverted |= spec.ok() && rule.span.end.offset < rule.span.start.offset;
    }
    kani::cover!(accepted_eight, "accepted, eight alternatives");
    kani::cover!(per_rule, "rejected by a per-rule estimate");
    kani::cover!(saturating, "byte estimate saturates usize");
    kani::cover!(node_budget, "rejected by the node budget");
    kani::cover!(byte_budget, "rejected by the byte budget");
    kani::cover!(inverted, "accepted, inverted span");
}

/// The per-rule alternatives and node limits are only reachable with larger
/// trees: `k` binary `or` CEs followed by one ordered pattern with `c`
/// wildcard constraints (`3k + c + 1` nodes, `2^k` alternatives), for
/// `(k, c)` = (9, 0) (alternatives over), (8, 39) (both exactly at their
/// limits), (8, 40) (nodes over) and (7, 41). `check_expansion` agrees with
/// the spec verdict, comparing the full resource names, for every span and
/// every prior budget.
#[kani::proof]
#[kani::unwind(72)]
fn check_expansion_matches_spec_at_the_limits() {
    let leaf = || {
        Pattern::Ordered(OrderedPattern {
            relation: String::new(),
            constraints: Vec::new(),
            span: sp(),
        })
    };
    let mut over_alternatives = false;
    let mut over_nodes = false;
    let mut at_limits = false;
    for (k, c) in [(9usize, 0usize), (8, 39), (8, 40), (7, 41)] {
        let mut patterns = Vec::with_capacity(k + 1);
        for _ in 0..k {
            patterns.push(Pattern::Or(vec![leaf(), leaf()], sp()));
        }
        let mut constraints = Vec::with_capacity(c);
        for _ in 0..c {
            constraints.push(Constraint::Wildcard(sp()));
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
        over_alternatives |= spec.alternatives > 256;
        over_nodes |= spec.alternatives == 256 && spec.node_work > 16_384;
        at_limits |= spec.ok() && spec.alternatives == 256 && spec.node_work == 16_384;
    }
    kani::cover!(over_alternatives, "alternatives over the limit");
    kani::cover!(over_nodes, "nodes over the limit");
    kani::cover!(at_limits, "accepted at both limits");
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

/// Every product the estimate admits is covered: for every LHS of
/// `lhs_shape` (so `or` groups nested in `not`, an assignment, other groups
/// and other `or`s), every own width (0..=3 bytes per element) and every
/// header/RHS overhead (1..=256 bytes), `check_expansion` accepts from an
/// empty budget, and the reference enumeration has
///
/// - at least one and at most `alternatives` products
///   (`products * source_bytes <= charged bytes`, with `source_bytes >= 1`),
///   exactly as many when every `or` is a direct conjunct of the LHS whose
///   branches contain no `or` (the shape `normalize_nested_or_ces` produces
///   before `expand_or_patterns`);
/// - in total at most the charged node work (`nodes * alternatives`); and
/// - in total at most the charged byte work (`source_bytes * alternatives`),
///   where a product's text is its kept CEs' and constraints' own text plus
///   the rule's header and RHS (`overhead`), and the rule's span is exactly
///   all of its text.
#[kani::proof]
#[kani::unwind(16)]
fn estimate_bounds_reference_enumeration() {
    let mut eight = false;
    let mut strict = false;
    let mut below = false;
    let mut tight = false;
    for i in 0..SHAPES {
        let patterns = lhs_shape(i);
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
            assert!(count * source_bytes == charged_bytes);
        }
        eight |= count == 8 && normalized;
        strict |= count * source_bytes < charged_bytes;
        below |= !normalized && count > 1;
        tight |= total_bytes == charged_bytes && count > 1;
    }
    kani::cover!(eight, "three top-level `or`s: eight products, exact");
    kani::cover!(strict, "nested `or`: estimate above the product count");
    kani::cover!(below, "`or` below another CE");
    kani::cover!(tight, "byte bound tight with several products");
}

// ---------------------------------------------------------------------------
// Monotonicity
// ---------------------------------------------------------------------------

/// The estimate is monotone in its sub-results: if `check_expansion`
/// accepts a rule whose LHS is `C[p]` -- `p` under `not` or a fact
/// assignment, in an `and`/`or`/`exists`/`forall`/`logical` group alone or
/// with a sibling (either order), or beside a sibling conjunct -- with a
/// span at least as long and a prior budget at least as large, then it
/// accepts the rule whose LHS is `p` and charges it no more node or byte
/// work. For `p` in {ordered pattern with a constraint, `(or F T)`,
/// `(not (and F F))`}, sibling `F`, every one of the 12 contexts, every
/// span pair and every budget pair.
#[kani::proof]
#[kani::unwind(40)]
fn check_expansion_is_monotone() {
    let mut crossed = false;
    let mut accepted_or = false;
    for base in 0..3u8 {
        for context in 0..12u8 {
            let p = match base {
                0 => ordered(vec![wild()]),
                1 => or(vec![fact(), template(vec![])]),
                _ => not(and(vec![fact(), fact()])),
            };
            let inner = p.clone();
            let q = fact();
            let big_lhs = match context {
                0 => vec![not(inner)],
                1 => vec![assigned(inner)],
                2 => vec![and(vec![inner, q])],
                3 => vec![and(vec![q, inner])],
                4 => vec![or(vec![inner, q])],
                5 => vec![or(vec![q, inner])],
                6 => vec![or(vec![inner])],
                7 => vec![exists(vec![inner, q])],
                8 => vec![forall(vec![q, inner])],
                9 => vec![logical(vec![inner])],
                10 => vec![inner, q],
                _ => vec![q, inner],
            };
            let small_bytes: usize = kani::any();
            let big_bytes: usize = kani::any_where(|&b: &usize| b >= small_bytes);
            let small = rule_with(vec![p], 0, small_bytes);
            let big = rule_with(big_lhs, 0, big_bytes);
            let small_prior: (usize, usize) = (kani::any(), kani::any());
            let big_prior: (usize, usize) = (
                kani::any_where(|&n: &usize| n >= small_prior.0),
                kani::any_where(|&b: &usize| b >= small_prior.1),
            );
            let mut small_budget = LoadBudget {
                nodes: small_prior.0,
                bytes: small_prior.1,
            };
            let mut big_budget = LoadBudget {
                nodes: big_prior.0,
                bytes: big_prior.1,
            };
            let big_ok = check_expansion(&big, &mut big_budget).is_ok();
            let small_ok = check_expansion(&small, &mut small_budget).is_ok();
            if big_ok {
                assert!(small_ok);
                assert!(small_budget.nodes - small_prior.0 <= big_budget.nodes - big_prior.0);
                assert!(small_budget.bytes - small_prior.1 <= big_budget.bytes - big_prior.1);
            }
            crossed |= !big_ok && small_ok;
            accepted_or |= big_ok && base == 1 && context == 4;
        }
    }
    kani::cover!(crossed, "wrapping crosses a limit");
    kani::cover!(accepted_or, "`or` inside an `or` with a sibling accepted");
}
