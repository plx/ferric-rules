//! Kani proof harnesses for `source_limits`.
//!
//! The specification is written independently from the module doc ("the
//! estimate is deliberately conservative: independent choice counts are
//! multiplied"), the constants' names, the `ResourceLimit` message
//! ("{resource} requires at least {required}", loader.rs:536) and the
//! comments of `check_expansion`: a rule is accepted iff alternatives <=
//! 256, nodes * alternatives <= 16384 and bytes * alternatives <= 8 MiB
//! (bytes: `span.end.offset - span.start.offset`, 0 for an inverted span),
//! and the load budget after adding nodes * alternatives and bytes *
//! alternatives stays within 1 Mi nodes and 32 MiB; all computed here in
//! `u128`, without saturation (`SpecVerdict`, `check_against_spec`).
//!
//! What is proved, on the production code:
//!
//! - `check_source_size_exact`: for every `usize`, accepts iff it is at most
//!   16 MiB, and otherwise reports rule `<source>`, resource `source bytes`,
//!   `required` = the size, limit 16 MiB, line and column 1.
//! - `charge_exact`: for every prior budget and charge, `LoadBudget::charge`
//!   accepts iff both unbounded totals stay within 1 Mi nodes and 32 MiB,
//!   then adds exactly; on failure the budget is unchanged, the node limit
//!   is reported first, and `required` is the total saturated at
//!   `usize::MAX` (covers reach both saturations).
//! - `check_expansion_empty_lhs_matches_spec`: on a rule with an empty LHS,
//!   for every span (inverted ones included) and every prior budget,
//!   `check_expansion` accepts iff the spec does, charges exactly
//!   (0 nodes, the span's bytes) on success, and on failure leaves the
//!   budget unchanged and names a resource whose unbounded estimate really
//!   exceeds its limit (full resource name compared), with `required` a lower
//!   bound of it (the exact saturated total for the budget), and the rule's
//!   name, start line and column.
//! - `check_expansion_empty_lhs_is_monotone`: on empty LHSs, acceptance of a
//!   rule with a span at least as long from a budget at least as large
//!   implies acceptance of the smaller one, which is charged no more.
//! - `check_expansion_lhs_{empty_or,empty_and,ordered,template,test}_matches_spec`
//!   (`one_node_harnesses`): the same characterization as for the empty LHS
//!   (`check_against_spec`, every span and every prior budget) on the LHS
//!   made of one childless CE of each kind whose `check_expansion` arm can
//!   run without pushing anything: `(or)` (its factor
//!   `children.len().max(1)` is 1, source_limits.rs:121), `(and)` (the arm
//!   shared with `exists`, `forall` and `logical`), an ordered pattern
//!   without constraints, a template pattern without slots and a `test`
//!   CE. The worklist loop runs exactly once (spec: one node, one
//!   alternative, so one node of work and the span's bytes are charged).
//!   These are the only non-empty trees covered on the production code;
//!   the tree itself is leaked with `mem::forget` (its drop glue is not
//!   under test).
//!
//! The absence of arithmetic overflow and panics in `check_source_size`,
//! `charge`, `check` and `check_expansion` (including the saturating
//! products at `usize::MAX`) on these inputs is covered by Kani's default
//! checks. Resource and rule names are compared with `same_text`, a
//! loop-free byte comparison, because `==` on `str` is a `memcmp` loop that
//! the one-node harnesses' `unwind(2)` would cut short.
//!
//! Gaps: `check_expansion` on an LHS of two or more nodes is not covered
//! here; its characterization, safety, monotonicity in sub-results and the
//! bound on a reference enumeration of the disjunction products are proved,
//! for trees of every size and shape, on the model in
//! verification/verus/source_limits.rs, whose fidelity to this code is
//! checked by review only. On the production code CBMC does not tell which
//! `Pattern`/`Constraint` variant a worklist entry refers to: for the LHS
//! `(or)` it unwinds the template-slot `flat_map` and constraint `extend`
//! loops of arms an `or` never takes. Every extra node needs one more
//! unwinding, and one more unwinding makes even a one-node tree too large:
//! with `unwind(3)` the LHS `(or)` (concrete span and budget, tree and
//! result leaked) ran out of memory in propositional reduction after
//! 102 s (976436 steps), while with `unwind(2)` the same harness verified
//! in 67 s; the two-node LHS `(or (fact))`, which needs
//! `unwind(3)`, ran out of memory after 129 s. Earlier attempts: the LHS
//! `(or)` alone at `unwind(3)` ran out of memory (7 GB) after 483 s in
//! symbolic execution, and, with the tree not dropped, in propositional
//! reduction after 108 s; a 3-node ordered pattern was stopped after 10
//! minutes in symbolic execution (twice, also with concrete spans in the
//! tree); the harnesses over 13 trees (characterization, reference
//! enumeration, monotonicity) and at the alternatives and node limits
//! either ran out of memory (620 s) or were stopped after 12 minutes in
//! symbolic execution. Consequently a change to how the production code
//! walks nested CEs or constraints (what it pushes, or the factor of a
//! non-empty `or`) is caught only through the Verus model, not by these
//! harnesses. `read_source_file` (file I/O) is not covered.

use super::*;
use ferric_rules_parser::{FileId, OrderedPattern, Position, SExpr, Span, TemplatePattern};

const MIB: u128 = 1024 * 1024;

/// Spec measures of an LHS: nodes (CEs and constraints) and the product of
/// the `or` choice counts.
#[derive(Clone, Copy)]
struct Measures {
    nodes: u128,
    choices: u128,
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

/// Whether `a` and `b` are the same text of at most 33 bytes, compared
/// byte for byte without a loop (`==` on `str` is a `memcmp` loop, which
/// the one-node harnesses' `unwind(2)` would cut short).
fn same_text(a: &str, b: &str) -> bool {
    macro_rules! same_bytes {
        ($a:ident, $b:ident, $($i:literal)*) => {
            $a.len() == $b.len() && $a.len() <= 33 $(&& ($i >= $a.len() || $a[$i] == $b[$i]))*
        };
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    same_bytes!(
        a, b,
        0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16
        17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32
    )
}

/// Identifies a reported resource name: one of the five documented names
/// (compared in full), told apart by length and its 16th byte.
fn classify(resource: &str) -> Resource {
    let (kind, name) = match (resource.len(), resource.as_bytes()[15]) {
        (33, _) => (Resource::Alternatives, "disjunction alternatives estimate"),
        (31, _) => (Resource::PatternNodes, "expanded pattern nodes estimate"),
        (30, _) => (Resource::SourceBytes, "expanded source bytes estimate"),
        (24, b'n') => (Resource::LoadNodes, "load expansion node work"),
        (24, b'b') => (Resource::LoadBytes, "load expansion byte work"),
        _ => panic!("unexpected resource"),
    };
    assert!(same_text(resource, name));
    kind
}

/// Runs `check_expansion` on `rule` from the prior budget `prior` and checks
/// it against the spec verdict: on success it charges exactly the spec
/// estimates; on failure the budget is unchanged and the error names a
/// resource whose spec estimate really exceeds its limit, with `required`
/// a lower bound of that estimate (exactly the saturated total for the load
/// budget), and the rule's name and start line/column.
fn check_against_spec(rule: &RuleConstruct, m: Measures, prior: (usize, usize)) -> SpecVerdict {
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
            assert!(same_text(&name, "r"));
            assert_eq!(line, rule.span.start.line);
            assert_eq!(column, rule.span.start.column);
            assert!(required > limit);
            let required = required as u128;
            match classify(resource) {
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
            assert!(same_text(&name, "r"));
            assert_eq!(line, rule.span.start.line);
            assert_eq!(column, rule.span.start.column);
            if nodes_ok {
                assert!(!bytes_ok);
                assert!(classify(resource) == Resource::LoadBytes);
                assert_eq!(limit, MAX_LOAD_EXPANDED_BYTES);
                assert_eq!(required as u128, bytes_total.min(usize::MAX as u128));
            } else {
                assert!(classify(resource) == Resource::LoadNodes);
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
// check_expansion on the empty LHS
// ---------------------------------------------------------------------------

/// The spec measures of the empty LHS: no node, one alternative.
const EMPTY_LHS: Measures = Measures {
    nodes: 0,
    choices: 1,
};

/// `check_expansion` on a rule with an empty LHS agrees with the spec
/// verdict (`check_against_spec`), for
/// every span (including inverted ones) and every prior budget: an empty
/// LHS is still charged its source bytes ("Empty-LHS rules still clone
/// their RHS", source_limits.rs:162).
#[kani::proof]
#[kani::unwind(34)]
fn check_expansion_empty_lhs_matches_spec() {
    let rule = rule_with(Vec::new(), kani::any(), kani::any());
    let prior = (kani::any::<usize>(), kani::any::<usize>());
    let spec = check_against_spec(&rule, EMPTY_LHS, prior);
    let inverted = rule.span.end.offset < rule.span.start.offset;
    kani::cover!(spec.ok(), "accepted");
    kani::cover!(spec.ok() && inverted, "accepted, inverted span");
    kani::cover!(!spec.per_rule_ok, "rejected: source bytes over 8 MiB");
    kani::cover!(
        spec.per_rule_ok && !spec.budget_nodes_ok,
        "rejected by the node budget"
    );
    kani::cover!(
        spec.per_rule_ok && spec.budget_nodes_ok && !spec.budget_bytes_ok,
        "rejected by the byte budget"
    );
}

/// On the empty LHS the estimate is monotone in its numeric inputs: if
/// `check_expansion` accepts a rule whose span is at least as long, from a
/// prior budget at least as large, it accepts the shorter rule from the
/// smaller budget and charges it no more, for every pair of spans and
/// budgets.
#[kani::proof]
#[kani::unwind(4)]
fn check_expansion_empty_lhs_is_monotone() {
    let small_bytes: usize = kani::any();
    let big_bytes: usize = kani::any_where(|&b: &usize| b >= small_bytes);
    let small = rule_with(Vec::new(), 0, small_bytes);
    let big = rule_with(Vec::new(), 0, big_bytes);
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
    kani::cover!(big_ok, "both accepted");
    kani::cover!(!big_ok && small_ok, "only the smaller rule accepted");
    kani::cover!(!small_ok, "both rejected");
}

// ---------------------------------------------------------------------------
// check_expansion on one-node LHSs (one pass through the worklist loop)
// ---------------------------------------------------------------------------

/// The spec measures of an LHS made of one CE without children: one node,
/// one alternative (an empty `(or)` still leaves one alternative: its
/// choice count is `max(branches, 1)`).
const ONE_NODE_LHS: Measures = Measures {
    nodes: 1,
    choices: 1,
};

/// The span of the CE itself (never read by `check_expansion`).
fn ce_span() -> Span {
    let at = Position {
        offset: 0,
        line: 1,
        column: 1,
    };
    Span::new(at, at, FileId(0))
}

macro_rules! one_node_harnesses {
    ($($name:ident: $pattern:expr;)*) => {$(
        /// `check_expansion` on a rule whose LHS is one CE without children
        /// agrees with the spec verdict (`check_against_spec`) for every
        /// span and every prior budget: the worklist loop runs once, through
        /// this CE kind's arm. The tree (and only the tree) is leaked
        /// (`mem::forget`): its drop glue is not production logic under test.
        #[kani::proof]
        #[kani::unwind(2)]
        fn $name() {
            let rule = rule_with(vec![$pattern], kani::any(), kani::any());
            let prior = (kani::any::<usize>(), kani::any::<usize>());
            let spec = check_against_spec(&rule, ONE_NODE_LHS, prior);
            kani::cover!(spec.ok(), "accepted");
            kani::cover!(!spec.per_rule_ok, "rejected: source bytes over 8 MiB");
            kani::cover!(
                spec.per_rule_ok && !spec.budget_nodes_ok,
                "rejected by the node budget"
            );
            kani::cover!(
                spec.per_rule_ok && spec.budget_nodes_ok && !spec.budget_bytes_ok,
                "rejected by the byte budget"
            );
            core::mem::forget(rule);
        }
    )*};
}

// One harness per arm of `check_expansion` that a childless CE reaches:
// `or` (the factor `children.len().max(1)`, source_limits.rs:121), the other
// groups (`and`; `exists`, `forall` and `logical` share its arm), ordered
// and template patterns (no constraints, no slots) and `test`.
one_node_harnesses! {
    check_expansion_lhs_empty_or_matches_spec: Pattern::Or(Vec::new(), ce_span());
    check_expansion_lhs_empty_and_matches_spec: Pattern::And(Vec::new(), ce_span());
    check_expansion_lhs_ordered_matches_spec: Pattern::Ordered(OrderedPattern {
        relation: String::new(),
        constraints: Vec::new(),
        span: ce_span(),
    });
    check_expansion_lhs_template_matches_spec: Pattern::Template(TemplatePattern {
        template: String::new(),
        slot_constraints: Vec::new(),
        span: ce_span(),
    });
    check_expansion_lhs_test_matches_spec: Pattern::Test(SExpr::List(Vec::new(), ce_span()), ce_span());
}
