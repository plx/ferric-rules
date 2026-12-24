//! Verus model of `check_expansion` (with `check` and `LoadBudget::charge`)
//! from `crates/ferric-rules-runtime/src/source_limits.rs`.
//!
//! What is proved (unbounded: rule LHS trees of any size, shape and nesting,
//! every rule span and every prior load budget):
//!
//! 1. Safety: the model of `check_expansion` (with `charge` and `check`) has
//!    no arithmetic overflow and no panic, and terminates (the worklist loop
//!    decreases the number of unvisited nodes). The non-saturating
//!    `nodes += 1` cannot overflow because `nodes * alternatives <= 16384`
//!    holds after every iteration.
//! 2. Exact characterization (`check_expansion`'s `ensures`): it returns
//!    `Ok` iff `spec_accepts` holds, i.e. the documented estimates computed
//!    in unbounded arithmetic -- alternatives = the product over all
//!    pattern-level `or` CEs of max(branches, 1), nodes = all CEs and
//!    constraints, bytes = the span length (0 if inverted) -- satisfy
//!    alternatives <= 256, nodes * alternatives <= 16384,
//!    bytes * alternatives <= 8 MiB, and the budget after adding
//!    nodes * alternatives and bytes * alternatives stays within 1 Mi nodes
//!    and 32 MiB. Saturation never changes a verdict. On `Ok` the budget
//!    grows by exactly those products; on `Err` it is unchanged and the
//!    error names a resource whose unbounded estimate really exceeds its
//!    limit, with `required` a lower bound of it ("requires at least") --
//!    exactly the total saturated at `usize::MAX` for the load budget.
//! 3. Upper bound (`theorem_estimate_bounds_enumeration`,
//!    `corollary_accepted_expansion_fits`): a reference enumerator of the
//!    disjunction products (every non-empty `or`, wherever it occurs, is
//!    replaced by one of its branches; see its comment) produces between 1
//!    and `alternatives` products, whose node counts sum to at most
//!    `nodes * alternatives`; and for every weighting of the elements by
//!    their own source text and every header/RHS overhead whose total fits
//!    in the rule's span, the products' texts sum to at most
//!    `bytes * alternatives`. Hence an accepted rule expands to at most 256
//!    products, 16384 nodes and 8 MiB of text in total.
//! 4. Monotonicity in sub-results (`theorem_monotone`, from
//!    `lemma_member_le` and `lemma_child_le`): if a rule is accepted, so is
//!    the rule whose LHS is any one of its conjuncts or a direct sub-CE of
//!    one (hence, by induction, any sub-CE), given a span no longer and a
//!    prior budget no larger, and it is charged no more work.
//!
//! Model / abstractions (the trusted base besides Verus, vstd and Z3):
//!
//! * The AST is reduced to what `check_expansion` reads: spans below the
//!   rule, names, relation/template/slot names, test expressions and the
//!   RHS are dropped; the seven leaf constraint variants become
//!   `Constraint::Leaf` (production treats them alike, `_ => 1`); the rule
//!   keeps its patterns and its span's two byte offsets.
//! * `LoadError::ResourceLimit`'s `resource: &'static str` is the `Resource`
//!   enum; the rule name, line and column copied into it are not modelled
//!   (the Kani harnesses check them on the production code).
//! * `pending.extend(iter.map(..))`, the `flat_map` over template slots and
//!   the initial `collect` are explicit in-order push loops; the `matches!`
//!   and `children.len().max(1)` are an `if`.
//! * The byte weights of the enumerator are arbitrary spec functions of a
//!   subtree value (equal subtrees weigh the same); the theorem holds for
//!   every such weighting.
//!
//! No `assume`, `admit`, `external_body` or other trusted glue is used.
//!
//! Known gaps: the model's fidelity to source_limits.rs is checked by review
//! (each function cites the production lines it models and keeps their
//! structure), not mechanically. The Kani harnesses in
//! crates/ferric-rules-runtime/src/source_limits/kani_proofs.rs run the
//! production `check_expansion` only on empty LHSs and on LHSs of one
//! childless CE (with `charge`, `check` and `check_source_size` in full): on
//! every tree of two or more nodes CBMC ran out of memory, so the traversal
//! of nested CEs and constraints is verified on this model only. The
//! reference enumerator is the full disjunctive expansion, not the
//! production pipeline: `normalize_nested_or_ces` rewrites `or` under
//! negation by De Morgan, which can duplicate CEs (production re-runs
//! `check_expansion` on its output), and `expand_or_patterns` only expands
//! rule-level `or`s of that normalized form; neither is modelled.
//! `read_source_file` (I/O) and `check_source_size` are covered by Kani
//! only.

use vstd::prelude::*;

verus! {

broadcast use {vstd::std_specs::vec::group_vec_axioms, vstd::seq::group_seq_axioms};

// ---------------------------------------------------------------------------
// Constants (source_limits.rs:15-16, 86-88)
// ---------------------------------------------------------------------------

pub const MAX_LOAD_PATTERN_NODES: usize = 1_048_576;

pub const MAX_LOAD_EXPANDED_BYTES: usize = 33_554_432;

pub const MAX_RULE_ALTERNATIVES: usize = 256;

pub const MAX_EXPANDED_PATTERN_NODES: usize = 16_384;

pub const MAX_EXPANDED_RULE_BYTES: usize = 8_388_608;

// ---------------------------------------------------------------------------
// The parser AST, reduced to what `check_expansion` reads
// ---------------------------------------------------------------------------

/// `ferric_rules_parser::Constraint` (stage2.rs:83). Every variant other than
/// `Not`/`And`/`Or` is a leaf for `check_expansion` (source_limits.rs:148).
pub enum Constraint {
    Leaf,
    Not(Box<Constraint>),
    And(Vec<Constraint>),
    Or(Vec<Constraint>),
}

/// `ferric_rules_parser::SlotConstraint` (stage2.rs:70), constraints only.
pub struct SlotConstraint {
    pub constraints: Vec<Constraint>,
}

/// `ferric_rules_parser::Pattern` (stage2.rs:25), children only.
pub enum Pattern {
    Ordered(Vec<Constraint>),
    Template(Vec<SlotConstraint>),
    And(Vec<Pattern>),
    Not(Box<Pattern>),
    Test,
    Exists(Vec<Pattern>),
    Forall(Vec<Pattern>),
    Logical(Vec<Pattern>),
    Or(Vec<Pattern>),
    Assigned(Box<Pattern>),
}

/// `ferric_rules_parser::RuleConstruct` (stage2.rs:468): the LHS and the
/// byte offsets of the rule's span.
pub struct Rule {
    pub patterns: Vec<Pattern>,
    pub start_offset: usize,
    pub end_offset: usize,
}

/// `LoadBudget` (source_limits.rs:54).
pub struct LoadBudget {
    pub nodes: usize,
    pub bytes: usize,
}

/// The `resource` strings of `LoadError::ResourceLimit` raised here.
#[derive(PartialEq, Eq)]
pub enum Resource {
    LoadNodeWork,
    LoadByteWork,
    Alternatives,
    PatternNodes,
    SourceBytes,
}

/// `LoadError::ResourceLimit` (loader.rs:537) without the diagnostic fields
/// copied from the rule (name, line, column).
pub struct ResourceLimit {
    pub resource: Resource,
    pub required: usize,
    pub limit: usize,
}

/// `Input` (source_limits.rs:90).
pub enum Input<'a> {
    Pattern(&'a Pattern),
    Constraint(&'a Constraint),
}

// ---------------------------------------------------------------------------
// Specification: work measures of a tree
// ---------------------------------------------------------------------------

/// Nodes of a constraint: itself plus its nested constraints.
pub open spec fn c_nodes(c: Constraint) -> nat
    decreases c,
{
    match c {
        Constraint::Leaf => 1,
        Constraint::Not(inner) => 1 + c_nodes(*inner),
        Constraint::And(v) => 1 + cs_nodes(v@),
        Constraint::Or(v) => 1 + cs_nodes(v@),
    }
}

pub open spec fn cs_nodes(s: Seq<Constraint>) -> nat
    decreases s,
{
    if s.len() == 0 {
        0
    } else {
        cs_nodes(s.drop_last()) + c_nodes(s.last())
    }
}

pub open spec fn slots_nodes(s: Seq<SlotConstraint>) -> nat
    decreases s.len(),
{
    if s.len() == 0 {
        0
    } else {
        slots_nodes(s.drop_last()) + cs_nodes(s.last().constraints@)
    }
}

/// Nodes of a pattern: every CE and every constraint below it.
pub open spec fn p_nodes(p: Pattern) -> nat
    decreases p,
{
    match p {
        Pattern::Ordered(cs) => 1 + cs_nodes(cs@),
        Pattern::Template(slots) => 1 + slots_nodes(slots@),
        Pattern::Test => 1,
        Pattern::Not(inner) => 1 + p_nodes(*inner),
        Pattern::Assigned(inner) => 1 + p_nodes(*inner),
        Pattern::And(v) => 1 + ps_nodes(v@),
        Pattern::Exists(v) => 1 + ps_nodes(v@),
        Pattern::Forall(v) => 1 + ps_nodes(v@),
        Pattern::Logical(v) => 1 + ps_nodes(v@),
        Pattern::Or(v) => 1 + ps_nodes(v@),
    }
}

pub open spec fn ps_nodes(s: Seq<Pattern>) -> nat
    decreases s,
{
    if s.len() == 0 {
        0
    } else {
        ps_nodes(s.drop_last()) + p_nodes(s.last())
    }
}

/// Choice count of an `or` CE with `n` branches (an empty group leaves one
/// alternative: the rule is still installed once).
pub open spec fn choices(n: nat) -> nat {
    if n == 0 {
        1
    } else {
        n
    }
}

/// Alternatives estimate: the product of the choice counts of every
/// pattern-level `or` in the tree ("independent choice counts are
/// multiplied", source_limits.rs:3-4). Field disjunctions are one test.
pub open spec fn p_alt(p: Pattern) -> nat
    decreases p,
{
    match p {
        Pattern::Not(inner) => p_alt(*inner),
        Pattern::Assigned(inner) => p_alt(*inner),
        Pattern::And(v) => ps_alt(v@),
        Pattern::Exists(v) => ps_alt(v@),
        Pattern::Forall(v) => ps_alt(v@),
        Pattern::Logical(v) => ps_alt(v@),
        Pattern::Or(v) => choices(v.len() as nat) * ps_alt(v@),
        _ => 1,
    }
}

pub open spec fn ps_alt(s: Seq<Pattern>) -> nat
    decreases s,
{
    if s.len() == 0 {
        1
    } else {
        ps_alt(s.drop_last()) * p_alt(s.last())
    }
}

pub open spec fn input_nodes(i: Input) -> nat {
    match i {
        Input::Pattern(p) => p_nodes(*p),
        Input::Constraint(c) => c_nodes(*c),
    }
}

pub open spec fn input_alt(i: Input) -> nat {
    match i {
        Input::Pattern(p) => p_alt(*p),
        Input::Constraint(_) => 1,
    }
}

pub open spec fn in_nodes(s: Seq<Input>) -> nat
    decreases s.len(),
{
    if s.len() == 0 {
        0
    } else {
        in_nodes(s.drop_last()) + input_nodes(s.last())
    }
}

pub open spec fn in_alt(s: Seq<Input>) -> nat
    decreases s.len(),
{
    if s.len() == 0 {
        1
    } else {
        in_alt(s.drop_last()) * input_alt(s.last())
    }
}

/// Source bytes of the rule's span (0 for an inverted span).
pub open spec fn spec_source_bytes(rule: Rule) -> nat {
    if rule.end_offset >= rule.start_offset {
        (rule.end_offset - rule.start_offset) as nat
    } else {
        0
    }
}

/// The documented acceptance condition, in unbounded arithmetic.
pub open spec fn spec_accepts(rule: Rule, budget: LoadBudget) -> bool {
    let a = ps_alt(rule.patterns@);
    let n = ps_nodes(rule.patterns@);
    let b = spec_source_bytes(rule);
    &&& a <= MAX_RULE_ALTERNATIVES
    &&& n * a <= MAX_EXPANDED_PATTERN_NODES
    &&& b * a <= MAX_EXPANDED_RULE_BYTES
    &&& budget.nodes + n * a <= MAX_LOAD_PATTERN_NODES
    &&& budget.bytes + b * a <= MAX_LOAD_EXPANDED_BYTES
}

pub open spec fn sat(x: int) -> int {
    if x > usize::MAX {
        usize::MAX as int
    } else {
        x
    }
}

// ---------------------------------------------------------------------------
// Weighted sizes: every CE, slot and constraint has an own weight. With
// unit weights for CEs and constraints and zero for slots this is the node
// count (`lemma_p_unit`); with each element's own source text (its text
// minus its children's) it is the number of source bytes.
// ---------------------------------------------------------------------------

pub open spec fn c_size(c: Constraint, wc: spec_fn(Constraint) -> nat) -> nat
    decreases c,
{
    wc(c) + match c {
        Constraint::Leaf => 0,
        Constraint::Not(inner) => c_size(*inner, wc),
        Constraint::And(v) => cs_size(v@, wc),
        Constraint::Or(v) => cs_size(v@, wc),
    }
}

pub open spec fn cs_size(s: Seq<Constraint>, wc: spec_fn(Constraint) -> nat) -> nat
    decreases s,
{
    if s.len() == 0 {
        0
    } else {
        cs_size(s.drop_last(), wc) + c_size(s.last(), wc)
    }
}

pub open spec fn slots_size(
    s: Seq<SlotConstraint>,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
) -> nat
    decreases s.len(),
{
    if s.len() == 0 {
        0
    } else {
        slots_size(s.drop_last(), ws, wc) + ws(s.last()) + cs_size(s.last().constraints@, wc)
    }
}

pub open spec fn p_size(
    p: Pattern,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
) -> nat
    decreases p,
{
    wp(p) + match p {
        Pattern::Ordered(cs) => cs_size(cs@, wc),
        Pattern::Template(slots) => slots_size(slots@, ws, wc),
        Pattern::Test => 0,
        Pattern::Not(inner) => p_size(*inner, wp, ws, wc),
        Pattern::Assigned(inner) => p_size(*inner, wp, ws, wc),
        Pattern::And(v) => ps_size(v@, wp, ws, wc),
        Pattern::Exists(v) => ps_size(v@, wp, ws, wc),
        Pattern::Forall(v) => ps_size(v@, wp, ws, wc),
        Pattern::Logical(v) => ps_size(v@, wp, ws, wc),
        Pattern::Or(v) => ps_size(v@, wp, ws, wc),
    }
}

pub open spec fn ps_size(
    s: Seq<Pattern>,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
) -> nat
    decreases s,
{
    if s.len() == 0 {
        0
    } else {
        ps_size(s.drop_last(), wp, ws, wc) + p_size(s.last(), wp, ws, wc)
    }
}

pub open spec fn unit_p() -> spec_fn(Pattern) -> nat {
    |p: Pattern| 1nat
}

pub open spec fn zero_s() -> spec_fn(SlotConstraint) -> nat {
    |s: SlotConstraint| 0nat
}

pub open spec fn unit_c() -> spec_fn(Constraint) -> nat {
    |c: Constraint| 1nat
}

// ---------------------------------------------------------------------------
// Reference enumerator: the or-free products of the choice expansion
//
// Written from the documented meaning of `(or ...)` CEs (one rule variant
// per branch, several `or` CEs give the Cartesian product; loader.rs:2468-2470
// and 4851-4857), applied to every pattern-level `or` wherever it occurs: a
// product keeps one branch of every non-empty `or` (whose own node and
// unchosen branches disappear) and every other element. An empty `(or)` has
// nothing to choose and is kept (one product). Field disjunctions are not
// expanded. A product is represented by its weighted size.
// ---------------------------------------------------------------------------

pub open spec fn shift(s: Seq<nat>, k: nat) -> Seq<nat> {
    s.map_values(|n: nat| n + k)
}

/// All pairwise combinations (Cartesian product) of two product lists; a
/// combined product has the size of both parts.
pub open spec fn cart(a: Seq<nat>, b: Seq<nat>) -> Seq<nat>
    decreases a.len(),
{
    if a.len() == 0 {
        Seq::empty()
    } else {
        cart(a.drop_last(), b) + shift(b, a.last())
    }
}

/// The products of a pattern.
pub open spec fn p_products(
    p: Pattern,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
) -> Seq<nat>
    decreases p,
{
    match p {
        Pattern::Not(inner) => shift(p_products(*inner, wp, ws, wc), wp(p)),
        Pattern::Assigned(inner) => shift(p_products(*inner, wp, ws, wc), wp(p)),
        Pattern::And(v) => shift(ps_products(v@, wp, ws, wc), wp(p)),
        Pattern::Exists(v) => shift(ps_products(v@, wp, ws, wc), wp(p)),
        Pattern::Forall(v) => shift(ps_products(v@, wp, ws, wc), wp(p)),
        Pattern::Logical(v) => shift(ps_products(v@, wp, ws, wc), wp(p)),
        Pattern::Or(v) => if v.len() == 0 {
            seq![p_size(p, wp, ws, wc)]
        } else {
            or_products(v@, wp, ws, wc)
        },
        _ => seq![p_size(p, wp, ws, wc)],
    }
}

/// Products of a conjunction (the rule LHS or a CE's children).
pub open spec fn ps_products(
    s: Seq<Pattern>,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
) -> Seq<nat>
    decreases s,
{
    if s.len() == 0 {
        seq![0nat]
    } else {
        cart(ps_products(s.drop_last(), wp, ws, wc), p_products(s.last(), wp, ws, wc))
    }
}

/// Products of a disjunction: the union of its branches' products.
pub open spec fn or_products(
    s: Seq<Pattern>,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
) -> Seq<nat>
    decreases s,
{
    if s.len() == 0 {
        Seq::empty()
    } else {
        or_products(s.drop_last(), wp, ws, wc) + p_products(s.last(), wp, ws, wc)
    }
}

pub open spec fn all_le(s: Seq<nat>, bound: nat) -> bool {
    forall|k: int| 0 <= k < s.len() ==> #[trigger] s[k] <= bound
}

pub open spec fn seq_sum(s: Seq<nat>) -> nat
    decreases s.len(),
{
    if s.len() == 0 {
        0
    } else {
        seq_sum(s.drop_last()) + s.last()
    }
}

// ---------------------------------------------------------------------------
// Lemmas: sequences of product sizes
// ---------------------------------------------------------------------------

pub proof fn lemma_shift(s: Seq<nat>, k: nat, bound: nat)
    ensures
        shift(s, k).len() == s.len(),
        all_le(s, bound) ==> all_le(shift(s, k), bound + k),
{
    if all_le(s, bound) {
        assert forall|i: int| 0 <= i < shift(s, k).len() implies #[trigger] shift(s, k)[i]
            <= bound + k by {
            assert(s[i] <= bound);
        }
    }
}

pub proof fn lemma_le_weaken(s: Seq<nat>, b1: nat, b2: nat)
    requires
        all_le(s, b1),
        b1 <= b2,
    ensures
        all_le(s, b2),
{
}

pub proof fn lemma_concat_le(a: Seq<nat>, b: Seq<nat>, bound: nat)
    requires
        all_le(a, bound),
        all_le(b, bound),
    ensures
        all_le(a + b, bound),
{
    assert forall|i: int| 0 <= i < (a + b).len() implies #[trigger] (a + b)[i] <= bound by {
        if i < a.len() {
            assert((a + b)[i] == a[i]);
        } else {
            assert((a + b)[i] == b[i - a.len()]);
        }
    }
}

pub proof fn lemma_drop_last_le(s: Seq<nat>, bound: nat)
    requires
        all_le(s, bound),
        s.len() > 0,
    ensures
        all_le(s.drop_last(), bound),
        s.last() <= bound,
{
    assert forall|i: int| 0 <= i < s.drop_last().len() implies #[trigger] s.drop_last()[i]
        <= bound by {
        assert(s.drop_last()[i] == s[i]);
    }
}

/// `cart` has `|a| * |b|` products, each of size at most `x + y`.
pub proof fn lemma_cart(a: Seq<nat>, b: Seq<nat>, x: nat, y: nat)
    requires
        all_le(a, x),
        all_le(b, y),
    ensures
        cart(a, b).len() == a.len() * b.len(),
        all_le(cart(a, b), x + y),
    decreases a.len(),
{
    if a.len() > 0 {
        lemma_drop_last_le(a, x);
        lemma_cart(a.drop_last(), b, x, y);
        lemma_shift(b, a.last(), y);
        lemma_le_weaken(shift(b, a.last()), y + a.last(), x + y);
        lemma_concat_le(cart(a.drop_last(), b), shift(b, a.last()), x + y);
        let la = a.len() as int;
        let lb = b.len() as int;
        assert((la - 1) * lb + lb == la * lb) by (nonlinear_arith);
    }
}

/// A sum of `|s|` terms, each at most `bound`, is at most `bound * |s|`.
pub proof fn lemma_sum_le(s: Seq<nat>, bound: nat)
    requires
        all_le(s, bound),
    ensures
        seq_sum(s) <= bound * s.len(),
    decreases s.len(),
{
    if s.len() > 0 {
        lemma_drop_last_le(s, bound);
        lemma_sum_le(s.drop_last(), bound);
        let l = s.len() as int;
        assert(bound * (l - 1) + bound == bound * l) by (nonlinear_arith);
    }
}

// ---------------------------------------------------------------------------
// Lemmas: the estimate bounds the enumerated products (any tree, any weights)
// ---------------------------------------------------------------------------

/// Every pattern has at least one alternative and at least one product, its
/// products number at most its alternatives estimate, and each product is
/// at most as large as the pattern.
pub proof fn lemma_p_products(
    p: Pattern,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
)
    ensures
        p_alt(p) >= 1,
        1 <= p_products(p, wp, ws, wc).len() <= p_alt(p),
        all_le(p_products(p, wp, ws, wc), p_size(p, wp, ws, wc)),
    decreases p,
{
    let size = p_size(p, wp, ws, wc);
    match p {
        Pattern::Not(inner) => {
            lemma_p_products(*inner, wp, ws, wc);
            lemma_shift(p_products(*inner, wp, ws, wc), wp(p), p_size(*inner, wp, ws, wc));
        },
        Pattern::Assigned(inner) => {
            lemma_p_products(*inner, wp, ws, wc);
            lemma_shift(p_products(*inner, wp, ws, wc), wp(p), p_size(*inner, wp, ws, wc));
        },
        Pattern::And(v) => {
            lemma_ps_products(v@, wp, ws, wc);
            lemma_shift(ps_products(v@, wp, ws, wc), wp(p), ps_size(v@, wp, ws, wc));
        },
        Pattern::Exists(v) => {
            lemma_ps_products(v@, wp, ws, wc);
            lemma_shift(ps_products(v@, wp, ws, wc), wp(p), ps_size(v@, wp, ws, wc));
        },
        Pattern::Forall(v) => {
            lemma_ps_products(v@, wp, ws, wc);
            lemma_shift(ps_products(v@, wp, ws, wc), wp(p), ps_size(v@, wp, ws, wc));
        },
        Pattern::Logical(v) => {
            lemma_ps_products(v@, wp, ws, wc);
            lemma_shift(ps_products(v@, wp, ws, wc), wp(p), ps_size(v@, wp, ws, wc));
        },
        Pattern::Or(v) => {
            lemma_ps_products(v@, wp, ws, wc);
            let a = ps_alt(v@);
            let n = v.len() as nat;
            assert(choices(n) * a >= 1) by (nonlinear_arith)
                requires
                    choices(n) >= 1,
                    a >= 1,
            ;
            if v.len() > 0 {
                lemma_or_products(v@, wp, ws, wc);
                lemma_le_weaken(or_products(v@, wp, ws, wc), ps_size(v@, wp, ws, wc), size);
                assert(n * a == choices(n) * a);
            } else {
                assert(all_le(seq![size], size)) by {
                    assert(seq![size][0] == size);
                }
            }
        },
        _ => {
            assert(all_le(seq![size], size)) by {
                assert(seq![size][0] == size);
            }
        },
    }
}

/// The products of a conjunction: at least one, at most the product of the
/// conjuncts' estimates, each at most the conjunction's size.
pub proof fn lemma_ps_products(
    s: Seq<Pattern>,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
)
    ensures
        ps_alt(s) >= 1,
        1 <= ps_products(s, wp, ws, wc).len() <= ps_alt(s),
        all_le(ps_products(s, wp, ws, wc), ps_size(s, wp, ws, wc)),
    decreases s,
{
    if s.len() == 0 {
        assert(all_le(seq![0nat], 0)) by {
            assert(seq![0nat][0] == 0);
        }
    } else {
        let init = s.drop_last();
        let last = s.last();
        lemma_ps_products(init, wp, ws, wc);
        lemma_p_products(last, wp, ws, wc);
        lemma_cart(
            ps_products(init, wp, ws, wc),
            p_products(last, wp, ws, wc),
            ps_size(init, wp, ws, wc),
            p_size(last, wp, ws, wc),
        );
        let l1 = ps_products(init, wp, ws, wc).len();
        let l2 = p_products(last, wp, ws, wc).len();
        let a1 = ps_alt(init);
        let a2 = p_alt(last);
        assert(1 <= l1 * l2 <= a1 * a2 && a1 * a2 >= 1) by (nonlinear_arith)
            requires
                1 <= l1 <= a1,
                1 <= l2 <= a2,
        ;
    }
}

/// The products of a disjunction of `|s| >= 1` branches: at least one, at
/// most `|s| * ps_alt(s)`, each at most the branches' total size.
pub proof fn lemma_or_products(
    s: Seq<Pattern>,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
)
    ensures
        s.len() >= 1 ==> or_products(s, wp, ws, wc).len() >= 1,
        or_products(s, wp, ws, wc).len() <= s.len() * ps_alt(s),
        all_le(or_products(s, wp, ws, wc), ps_size(s, wp, ws, wc)),
    decreases s,
{
    if s.len() > 0 {
        let init = s.drop_last();
        let last = s.last();
        lemma_or_products(init, wp, ws, wc);
        lemma_ps_products(init, wp, ws, wc);
        lemma_p_products(last, wp, ws, wc);
        let bound = ps_size(s, wp, ws, wc);
        lemma_le_weaken(or_products(init, wp, ws, wc), ps_size(init, wp, ws, wc), bound);
        lemma_le_weaken(p_products(last, wp, ws, wc), p_size(last, wp, ws, wc), bound);
        lemma_concat_le(or_products(init, wp, ws, wc), p_products(last, wp, ws, wc), bound);
        let l1 = or_products(init, wp, ws, wc).len();
        let l2 = p_products(last, wp, ws, wc).len();
        let k = init.len();
        let a1 = ps_alt(init);
        let a2 = p_alt(last);
        assert(l1 + l2 <= (k + 1) * (a1 * a2)) by (nonlinear_arith)
            requires
                l1 <= k * a1,
                l2 <= a2,
                a1 >= 1,
                a2 >= 1,
        ;
    }
}

// ---------------------------------------------------------------------------
// Lemmas: unit weights count nodes
// ---------------------------------------------------------------------------

pub proof fn lemma_c_unit(c: Constraint)
    ensures
        c_size(c, unit_c()) == c_nodes(c),
    decreases c,
{
    match c {
        Constraint::Leaf => {},
        Constraint::Not(inner) => lemma_c_unit(*inner),
        Constraint::And(v) => lemma_cs_unit(v@),
        Constraint::Or(v) => lemma_cs_unit(v@),
    }
}

pub proof fn lemma_cs_unit(s: Seq<Constraint>)
    ensures
        cs_size(s, unit_c()) == cs_nodes(s),
    decreases s,
{
    if s.len() > 0 {
        lemma_cs_unit(s.drop_last());
        lemma_c_unit(s.last());
    }
}

pub proof fn lemma_slots_unit(s: Seq<SlotConstraint>)
    ensures
        slots_size(s, zero_s(), unit_c()) == slots_nodes(s),
    decreases s.len(),
{
    if s.len() > 0 {
        lemma_slots_unit(s.drop_last());
        lemma_cs_unit(s.last().constraints@);
    }
}

pub proof fn lemma_p_unit(p: Pattern)
    ensures
        p_size(p, unit_p(), zero_s(), unit_c()) == p_nodes(p),
    decreases p,
{
    match p {
        Pattern::Ordered(cs) => lemma_cs_unit(cs@),
        Pattern::Template(slots) => lemma_slots_unit(slots@),
        Pattern::Test => {},
        Pattern::Not(inner) => lemma_p_unit(*inner),
        Pattern::Assigned(inner) => lemma_p_unit(*inner),
        Pattern::And(v) => lemma_ps_unit(v@),
        Pattern::Exists(v) => lemma_ps_unit(v@),
        Pattern::Forall(v) => lemma_ps_unit(v@),
        Pattern::Logical(v) => lemma_ps_unit(v@),
        Pattern::Or(v) => lemma_ps_unit(v@),
    }
}

pub proof fn lemma_ps_unit(s: Seq<Pattern>)
    ensures
        ps_size(s, unit_p(), zero_s(), unit_c()) == ps_nodes(s),
    decreases s,
{
    if s.len() > 0 {
        lemma_ps_unit(s.drop_last());
        lemma_p_unit(s.last());
    }
}

// ---------------------------------------------------------------------------
// Lemmas: monotonicity of the estimates in sub-results
// ---------------------------------------------------------------------------

/// The direct sub-CEs of a CE.
pub open spec fn children(p: Pattern) -> Seq<Pattern> {
    match p {
        Pattern::Not(inner) => seq![*inner],
        Pattern::Assigned(inner) => seq![*inner],
        Pattern::And(v) => v@,
        Pattern::Exists(v) => v@,
        Pattern::Forall(v) => v@,
        Pattern::Logical(v) => v@,
        Pattern::Or(v) => v@,
        _ => Seq::empty(),
    }
}

/// A conjunction's estimates bound each conjunct's.
pub proof fn lemma_member_le(s: Seq<Pattern>, i: int)
    requires
        0 <= i < s.len(),
    ensures
        ps_alt(s) >= p_alt(s[i]),
        ps_nodes(s) >= p_nodes(s[i]),
    decreases s.len(),
{
    let init = s.drop_last();
    lemma_ps_products(init, unit_p(), zero_s(), unit_c());
    lemma_p_products(s.last(), unit_p(), zero_s(), unit_c());
    if i == s.len() - 1 {
        let a = ps_alt(init);
        let b = p_alt(s.last());
        assert(a * b >= b) by (nonlinear_arith)
            requires
                a >= 1,
        ;
    } else {
        lemma_member_le(init, i);
        assert(init[i] == s[i]);
        let a = ps_alt(init);
        let b = p_alt(s.last());
        assert(a * b >= a) by (nonlinear_arith)
            requires
                b >= 1,
        ;
    }
}

/// A CE's estimates bound each direct sub-CE's (and it has more nodes).
pub proof fn lemma_child_le(p: Pattern, i: int)
    requires
        0 <= i < children(p).len(),
    ensures
        p_alt(p) >= p_alt(children(p)[i]),
        p_nodes(p) > p_nodes(children(p)[i]),
{
    match p {
        Pattern::Not(inner) => {},
        Pattern::Assigned(inner) => {},
        Pattern::Or(v) => {
            lemma_member_le(v@, i);
            lemma_ps_products(v@, unit_p(), zero_s(), unit_c());
            let c = choices(v.len() as nat);
            let a = ps_alt(v@);
            assert(c * a >= a) by (nonlinear_arith)
                requires
                    c >= 1,
            ;
        },
        Pattern::And(v) => lemma_member_le(v@, i),
        Pattern::Exists(v) => lemma_member_le(v@, i),
        Pattern::Forall(v) => lemma_member_le(v@, i),
        Pattern::Logical(v) => lemma_member_le(v@, i),
        _ => {},
    }
}

// ---------------------------------------------------------------------------
// Lemmas: worklist measures
// ---------------------------------------------------------------------------

pub proof fn lemma_in_push(s: Seq<Input>, x: Input)
    ensures
        in_nodes(s.push(x)) == in_nodes(s) + input_nodes(x),
        in_alt(s.push(x)) == in_alt(s) * input_alt(x),
{
    assert(s.push(x).drop_last() =~= s);
}

pub proof fn lemma_in_alt_pos(s: Seq<Input>)
    ensures
        in_alt(s) >= 1,
    decreases s.len(),
{
    if s.len() > 0 {
        lemma_in_alt_pos(s.drop_last());
        let x = s.last();
        let a = in_alt(s.drop_last());
        let b = input_alt(x);
        match x {
            Input::Pattern(p) => lemma_p_products(*p, unit_p(), zero_s(), unit_c()),
            Input::Constraint(_) => {},
        }
        assert(a * b >= 1) by (nonlinear_arith)
            requires
                a >= 1,
                b >= 1,
        ;
    }
}

// ---------------------------------------------------------------------------
// Exec model of the production code
// ---------------------------------------------------------------------------

/// Models `fn check` (source_limits.rs:186): the diagnostic fields copied
/// from the rule (name, line, column) are omitted.
fn check(resource: Resource, required: usize, limit: usize) -> (r: Result<(), ResourceLimit>)
    ensures
        r is Ok <==> required <= limit,
        r is Err ==> r->Err_0 == (ResourceLimit { resource, required, limit }),
{
    if required > limit {
        return Err(ResourceLimit { resource, required, limit });
    }
    Ok(())
}

impl LoadBudget {
    /// Models `LoadBudget::charge` (source_limits.rs:60).
    fn charge(&mut self, nodes: usize, bytes: usize) -> (r: Result<(), ResourceLimit>)
        ensures
            r is Ok <==> old(self).nodes + nodes <= MAX_LOAD_PATTERN_NODES && old(self).bytes
                + bytes <= MAX_LOAD_EXPANDED_BYTES,
            r is Ok ==> final(self).nodes == old(self).nodes + nodes && final(self).bytes == old(
                self,
            ).bytes + bytes,
            r is Err ==> *final(self) == *old(self),
            r is Err ==> {
                ||| r->Err_0 == (ResourceLimit {
                    resource: Resource::LoadNodeWork,
                    required: sat(old(self).nodes + nodes) as usize,
                    limit: MAX_LOAD_PATTERN_NODES,
                }) && old(self).nodes + nodes > MAX_LOAD_PATTERN_NODES
                ||| r->Err_0 == (ResourceLimit {
                    resource: Resource::LoadByteWork,
                    required: sat(old(self).bytes + bytes) as usize,
                    limit: MAX_LOAD_EXPANDED_BYTES,
                }) && old(self).nodes + nodes <= MAX_LOAD_PATTERN_NODES && old(self).bytes + bytes
                    > MAX_LOAD_EXPANDED_BYTES
            },
    {
        let nodes = self.nodes.saturating_add(nodes);
        let bytes = self.bytes.saturating_add(bytes);
        match check(Resource::LoadNodeWork, nodes, MAX_LOAD_PATTERN_NODES) {
            Err(e) => return Err(e),
            Ok(()) => {},
        }
        match check(Resource::LoadByteWork, bytes, MAX_LOAD_EXPANDED_BYTES) {
            Err(e) => return Err(e),
            Ok(()) => {},
        }
        self.nodes = nodes;
        self.bytes = bytes;
        Ok(())
    }
}

/// Models `pending.extend(constraints.iter().map(Input::Constraint))`
/// (source_limits.rs:108 and 140, and the inner loop of 112-117): pushes in
/// order.
fn push_constraints<'a>(pending: &mut Vec<Input<'a>>, constraints: &'a Vec<Constraint>)
    ensures
        in_nodes(final(pending)@) == in_nodes(old(pending)@) + cs_nodes(constraints@),
        in_alt(final(pending)@) == in_alt(old(pending)@),
{
    let mut i: usize = 0;
    while i < constraints.len()
        invariant
            i <= constraints.len(),
            in_nodes(pending@) == in_nodes(old(pending)@) + cs_nodes(constraints@.take(i as int)),
            in_alt(pending@) == in_alt(old(pending)@),
        decreases constraints.len() - i,
    {
        proof {
            lemma_in_push(pending@, Input::Constraint(&constraints@[i as int]));
            assert(constraints@.take(i as int + 1).drop_last() =~= constraints@.take(i as int));
        }
        pending.push(Input::Constraint(&constraints[i]));
        i += 1;
    }
    proof {
        assert(constraints@.take(constraints@.len() as int) =~= constraints@);
    }
}

/// Models the `pending.extend(...)` of a template pattern
/// (source_limits.rs:112-117): the constraints of every slot, in order.
fn push_slot_constraints<'a>(pending: &mut Vec<Input<'a>>, slots: &'a Vec<SlotConstraint>)
    ensures
        in_nodes(final(pending)@) == in_nodes(old(pending)@) + slots_nodes(slots@),
        in_alt(final(pending)@) == in_alt(old(pending)@),
{
    let mut j: usize = 0;
    while j < slots.len()
        invariant
            j <= slots.len(),
            in_nodes(pending@) == in_nodes(old(pending)@) + slots_nodes(slots@.take(j as int)),
            in_alt(pending@) == in_alt(old(pending)@),
        decreases slots.len() - j,
    {
        proof {
            assert(slots@.take(j as int + 1).drop_last() =~= slots@.take(j as int));
        }
        push_constraints(pending, &slots[j].constraints);
        j += 1;
    }
    proof {
        assert(slots@.take(slots@.len() as int) =~= slots@);
    }
}

/// Models `pending.extend(children.iter().map(Input::Pattern))`
/// (source_limits.rs:129, and the `collect` at line 99): pushes in order.
fn push_patterns<'a>(pending: &mut Vec<Input<'a>>, children: &'a Vec<Pattern>)
    ensures
        in_nodes(final(pending)@) == in_nodes(old(pending)@) + ps_nodes(children@),
        in_alt(final(pending)@) == in_alt(old(pending)@) * ps_alt(children@),
{
    let mut i: usize = 0;
    while i < children.len()
        invariant
            i <= children.len(),
            in_nodes(pending@) == in_nodes(old(pending)@) + ps_nodes(children@.take(i as int)),
            in_alt(pending@) == in_alt(old(pending)@) * ps_alt(children@.take(i as int)),
        decreases children.len() - i,
    {
        proof {
            let x = Input::Pattern(&children@[i as int]);
            lemma_in_push(pending@, x);
            assert(children@.take(i as int + 1).drop_last() =~= children@.take(i as int));
            let a = in_alt(old(pending)@);
            let b = ps_alt(children@.take(i as int));
            let c = p_alt(children@[i as int]);
            assert(a * b * c == a * (b * c)) by (nonlinear_arith);
        }
        pending.push(Input::Pattern(&children[i]));
        i += 1;
    }
    proof {
        assert(children@.take(children@.len() as int) =~= children@);
    }
}

/// Spec of the diagnostics: a rejection names a resource whose estimate
/// (in unbounded arithmetic) really exceeds its limit, with `required` a
/// lower bound of that estimate ("requires at least", loader.rs:536).
pub open spec fn error_justified(rule: Rule, budget: LoadBudget, e: ResourceLimit) -> bool {
    let a = ps_alt(rule.patterns@);
    let n = ps_nodes(rule.patterns@);
    let b = spec_source_bytes(rule);
    let per_rule = a <= MAX_RULE_ALTERNATIVES && n * a <= MAX_EXPANDED_PATTERN_NODES && b * a
        <= MAX_EXPANDED_RULE_BYTES;
    &&& e.required > e.limit
    &&& match e.resource {
        Resource::Alternatives => e.limit == MAX_RULE_ALTERNATIVES && a > MAX_RULE_ALTERNATIVES
            && e.required <= a,
        Resource::PatternNodes => e.limit == MAX_EXPANDED_PATTERN_NODES && n * a
            > MAX_EXPANDED_PATTERN_NODES && e.required <= n * a,
        Resource::SourceBytes => e.limit == MAX_EXPANDED_RULE_BYTES && b * a
            > MAX_EXPANDED_RULE_BYTES && e.required <= b * a,
        Resource::LoadNodeWork => e.limit == MAX_LOAD_PATTERN_NODES && per_rule && budget.nodes
            + n * a > MAX_LOAD_PATTERN_NODES && e.required == sat(budget.nodes + n * a),
        Resource::LoadByteWork => e.limit == MAX_LOAD_EXPANDED_BYTES && per_rule && budget.nodes
            + n * a <= MAX_LOAD_PATTERN_NODES && budget.bytes + b * a > MAX_LOAD_EXPANDED_BYTES
            && e.required == sat(budget.bytes + b * a),
    }
}

/// Models `check_expansion` (source_limits.rs:95).
///
/// Proved for every rule (any tree size and shape) and every prior budget:
/// no arithmetic overflow and no panic; acceptance exactly when the
/// documented estimates are within their limits (`spec_accepts`); on
/// acceptance the budget grows by exactly `nodes * alternatives` and
/// `bytes * alternatives`; on rejection it is unchanged and the error is
/// justified (`error_justified`).
pub fn check_expansion(rule: &Rule, budget: &mut LoadBudget) -> (r: Result<(), ResourceLimit>)
    ensures
        r is Ok <==> spec_accepts(*rule, *old(budget)),
        r is Ok ==> final(budget).nodes == old(budget).nodes + ps_nodes(rule.patterns@) * ps_alt(
            rule.patterns@,
        ) && final(budget).bytes == old(budget).bytes + spec_source_bytes(*rule) * ps_alt(
            rule.patterns@,
        ),
        r is Err ==> *final(budget) == *old(budget),
        r is Err ==> error_justified(*rule, *old(budget), r->Err_0),
{
    let ghost total_nodes = ps_nodes(rule.patterns@);
    let ghost total_alt = ps_alt(rule.patterns@);
    // source_limits.rs:99 `rule.patterns.iter().map(Input::Pattern).collect()`
    let mut pending: Vec<Input> = Vec::new();
    let ghost empty = pending@;
    proof {
        assert(in_nodes(empty) == 0);
        assert(in_alt(empty) == 1);
    }
    push_patterns(&mut pending, &rule.patterns);
    proof {
        assert(in_nodes(pending@) == total_nodes);
        assert(in_alt(pending@) == total_alt);
    }
    let mut nodes: usize = 0;
    let mut alternatives: usize = 1;
    let source_bytes = rule.end_offset.saturating_sub(rule.start_offset);
    // source_limits.rs:103 `while let Some(input) = pending.pop()`
    loop
        invariant
            nodes + in_nodes(pending@) == total_nodes,
            alternatives * in_alt(pending@) == total_alt,
            1 <= alternatives <= MAX_RULE_ALTERNATIVES,
            nodes * alternatives <= MAX_EXPANDED_PATTERN_NODES,
            source_bytes == spec_source_bytes(*rule),
            *budget == *old(budget),
            total_nodes == ps_nodes(rule.patterns@),
            total_alt == ps_alt(rule.patterns@),
        ensures
            pending@.len() == 0,
            nodes + in_nodes(pending@) == total_nodes,
            alternatives * in_alt(pending@) == total_alt,
            1 <= alternatives <= MAX_RULE_ALTERNATIVES,
            nodes * alternatives <= MAX_EXPANDED_PATTERN_NODES,
        decreases in_nodes(pending@),
    {
        let ghost before = pending@;
        let input = match pending.pop() {
            None => break,
            Some(input) => input,
        };
        let ghost rest = pending@;
        proof {
            assert(before.drop_last() =~= rest);
            assert(in_nodes(before) == in_nodes(rest) + input_nodes(input));
            assert(in_alt(before) == in_alt(rest) * input_alt(input));
            assert(nodes <= nodes * alternatives) by (nonlinear_arith)
                requires
                    alternatives >= 1,
            ;
        }
        nodes += 1;
        // Each arm establishes, for the inputs it pushes:
        //   in_nodes(pending@) + 1 == in_nodes(rest) + input_nodes(input)
        //   in_alt(pending@) * factor == in_alt(rest) * input_alt(input)
        let factor: usize = match input {
            Input::Pattern(pattern) => match pattern {
                Pattern::Ordered(constraints) => {
                    push_constraints(&mut pending, constraints);
                    1
                },
                Pattern::Template(slots) => {
                    push_slot_constraints(&mut pending, slots);
                    1
                },
                Pattern::Not(inner) | Pattern::Assigned(inner) => {
                    proof {
                        lemma_in_push(pending@, Input::Pattern(&**inner));
                    }
                    pending.push(Input::Pattern(inner));
                    1
                },
                Pattern::And(children)
                | Pattern::Or(children)
                | Pattern::Logical(children)
                | Pattern::Exists(children)
                | Pattern::Forall(children) => {
                    push_patterns(&mut pending, children);
                    // `children.len().max(1)` for `Or`, else 1.
                    let f: usize = if matches!(pattern, Pattern::Or(..)) {
                        if children.len() >= 1 {
                            children.len()
                        } else {
                            1
                        }
                    } else {
                        1
                    };
                    proof {
                        let x = in_alt(rest);
                        let y = ps_alt(children@);
                        assert(x * y * f == x * (f * y)) by (nonlinear_arith);
                    }
                    f
                },
                Pattern::Test => 1,
            },
            Input::Constraint(constraint) => match constraint {
                Constraint::And(children) | Constraint::Or(children) => {
                    push_constraints(&mut pending, children);
                    1
                },
                Constraint::Not(inner) => {
                    proof {
                        lemma_in_push(pending@, Input::Constraint(&**inner));
                    }
                    pending.push(Input::Constraint(inner));
                    1
                },
                _ => 1,
            },
        };
        let ghost exact_alt: nat = alternatives as nat * factor as nat;
        proof {
            assert(in_nodes(pending@) + 1 == in_nodes(rest) + input_nodes(input));
            assert(in_alt(pending@) * factor == in_alt(rest) * input_alt(input));
            lemma_in_alt_pos(pending@);
            let old_alt = alternatives as nat;
            let p = in_alt(pending@);
            let r = in_alt(rest);
            let i = input_alt(input);
            assert(exact_alt * p == old_alt * (r * i)) by (nonlinear_arith)
                requires
                    exact_alt == old_alt * factor,
                    p * factor == r * i,
            ;
            assert(exact_alt * p == total_alt);
            assert(exact_alt <= total_alt) by (nonlinear_arith)
                requires
                    exact_alt * p == total_alt,
                    p >= 1,
            ;
            assert(factor >= 1);
            assert(exact_alt >= 1) by (nonlinear_arith)
                requires
                    exact_alt == old_alt * factor,
                    old_alt >= 1,
                    factor >= 1,
            ;
        }
        // Saturation is an error-bound sentinel, never an allocation length.
        alternatives = alternatives.saturating_mul(factor);
        match check(Resource::Alternatives, alternatives, MAX_RULE_ALTERNATIVES) {
            Err(e) => {
                return Err(e);
            },
            Ok(()) => {},
        }
        proof {
            assert(alternatives as nat == exact_alt);
            assert(nodes as nat <= total_nodes);
            assert(nodes * alternatives <= total_nodes * total_alt) by (nonlinear_arith)
                requires
                    nodes <= total_nodes,
                    alternatives <= total_alt,
            ;
            assert(nodes * alternatives <= 16385 * 256) by (nonlinear_arith)
                requires
                    nodes <= 16385,
                    alternatives <= 256,
            ;
        }
        match check(
            Resource::PatternNodes,
            nodes.saturating_mul(alternatives),
            MAX_EXPANDED_PATTERN_NODES,
        ) {
            Err(e) => {
                return Err(e);
            },
            Ok(()) => {},
        }
        proof {
            let b = source_bytes as nat;
            assert(b * alternatives <= b * total_alt) by (nonlinear_arith)
                requires
                    alternatives <= total_alt,
            ;
        }
        match check(
            Resource::SourceBytes,
            source_bytes.saturating_mul(alternatives),
            MAX_EXPANDED_RULE_BYTES,
        ) {
            Err(e) => {
                return Err(e);
            },
            Ok(()) => {},
        }
    }
    proof {
        assert(in_nodes(pending@) == 0);
        assert(in_alt(pending@) == 1);
        assert(nodes as nat == total_nodes);
        let a = alternatives as nat;
        let p = in_alt(pending@);
        assert(a == total_alt) by (nonlinear_arith)
            requires
                a * p == total_alt,
                p == 1,
        ;
    }
    // Empty-LHS rules still clone their RHS during normalization/installation.
    match check(
        Resource::SourceBytes,
        source_bytes.saturating_mul(alternatives),
        MAX_EXPANDED_RULE_BYTES,
    ) {
        Err(e) => {
            return Err(e);
        },
        Ok(()) => {},
    }
    budget.charge(nodes.saturating_mul(alternatives), source_bytes.saturating_mul(alternatives))
}

// ---------------------------------------------------------------------------
// Theorems: what an accepted estimate guarantees
// ---------------------------------------------------------------------------

/// The estimate bounds the reference enumeration of any LHS (any size and
/// shape): there are between 1 and `alternatives` products, their node
/// counts sum to at most `nodes * alternatives`, and, for every weighting of
/// the elements by their own source text and every rule overhead (header
/// and RHS text), if the rule's span holds all of that text then the
/// products' texts (each with the overhead) sum to at most
/// `source_bytes * alternatives`.
pub proof fn theorem_estimate_bounds_enumeration(
    patterns: Seq<Pattern>,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
    overhead: nat,
    source_bytes: nat,
)
    requires
        source_bytes >= ps_size(patterns, wp, ws, wc) + overhead,
    ensures
        1 <= ps_products(patterns, unit_p(), zero_s(), unit_c()).len() <= ps_alt(patterns),
        seq_sum(ps_products(patterns, unit_p(), zero_s(), unit_c())) <= ps_nodes(patterns)
            * ps_alt(patterns),
        1 <= ps_products(patterns, wp, ws, wc).len() <= ps_alt(patterns),
        seq_sum(shift(ps_products(patterns, wp, ws, wc), overhead)) <= source_bytes * ps_alt(
            patterns,
        ),
{
    let a = ps_alt(patterns);
    // Nodes.
    let unit = ps_products(patterns, unit_p(), zero_s(), unit_c());
    lemma_ps_products(patterns, unit_p(), zero_s(), unit_c());
    lemma_ps_unit(patterns);
    let n = ps_nodes(patterns);
    lemma_sum_le(unit, n);
    let lu = unit.len();
    assert(n * lu <= n * a) by (nonlinear_arith)
        requires
            lu <= a,
    ;
    // Bytes.
    let weighted = ps_products(patterns, wp, ws, wc);
    lemma_ps_products(patterns, wp, ws, wc);
    let size = ps_size(patterns, wp, ws, wc);
    lemma_shift(weighted, overhead, size);
    lemma_le_weaken(shift(weighted, overhead), size + overhead, source_bytes);
    lemma_sum_le(shift(weighted, overhead), source_bytes);
    let lw = weighted.len();
    assert(source_bytes * lw <= source_bytes * a) by (nonlinear_arith)
        requires
            lw <= a,
    ;
}

/// Corollary for accepted rules: whenever `check_expansion` accepts a rule
/// (`spec_accepts`, which its `ensures` shows is exactly when it returns
/// `Ok`), the reference enumeration has at most 256 products with at most
/// 16384 nodes in total and, under the conditions of
/// `theorem_estimate_bounds_enumeration`, at most 8 MiB of text in total.
pub proof fn corollary_accepted_expansion_fits(
    rule: Rule,
    budget: LoadBudget,
    wp: spec_fn(Pattern) -> nat,
    ws: spec_fn(SlotConstraint) -> nat,
    wc: spec_fn(Constraint) -> nat,
    overhead: nat,
)
    requires
        spec_accepts(rule, budget),
        spec_source_bytes(rule) >= ps_size(rule.patterns@, wp, ws, wc) + overhead,
    ensures
        ps_products(rule.patterns@, unit_p(), zero_s(), unit_c()).len() <= MAX_RULE_ALTERNATIVES,
        seq_sum(ps_products(rule.patterns@, unit_p(), zero_s(), unit_c()))
            <= MAX_EXPANDED_PATTERN_NODES,
        seq_sum(shift(ps_products(rule.patterns@, wp, ws, wc), overhead))
            <= MAX_EXPANDED_RULE_BYTES,
{
    theorem_estimate_bounds_enumeration(
        rule.patterns@,
        wp,
        ws,
        wc,
        overhead,
        spec_source_bytes(rule),
    );
}

/// Monotonicity in sub-results: if a rule is accepted, so is any rule whose
/// LHS is one of its conjuncts (`j < 0`) or a direct sub-CE of one
/// (`j >= 0`), with a span no longer and a prior budget no larger, and it is
/// charged no more node or byte work. By induction this extends to every
/// sub-CE.
pub proof fn theorem_monotone(
    big: Rule,
    small: Rule,
    big_budget: LoadBudget,
    small_budget: LoadBudget,
    i: int,
    j: int,
)
    requires
        spec_accepts(big, big_budget),
        0 <= i < big.patterns@.len(),
        j < children(big.patterns@[i]).len(),
        small.patterns@.len() == 1,
        small.patterns@[0] == if j < 0 {
            big.patterns@[i]
        } else {
            children(big.patterns@[i])[j]
        },
        spec_source_bytes(small) <= spec_source_bytes(big),
        small_budget.nodes <= big_budget.nodes,
        small_budget.bytes <= big_budget.bytes,
    ensures
        spec_accepts(small, small_budget),
        ps_nodes(small.patterns@) * ps_alt(small.patterns@) <= ps_nodes(big.patterns@) * ps_alt(
            big.patterns@,
        ),
        spec_source_bytes(small) * ps_alt(small.patterns@) <= spec_source_bytes(big) * ps_alt(
            big.patterns@,
        ),
{
    let s = small.patterns@;
    let q = s[0];
    lemma_member_le(big.patterns@, i);
    if j >= 0 {
        lemma_child_le(big.patterns@[i], j);
    }
    assert(s.drop_last() =~= Seq::<Pattern>::empty());
    assert(s.last() == q);
    assert(ps_alt(s.drop_last()) == 1);
    assert(ps_nodes(s.drop_last()) == 0);
    let one = ps_alt(s.drop_last());
    let qa = p_alt(q);
    assert(one * qa == qa) by (nonlinear_arith)
        requires
            one == 1,
    ;
    assert(ps_alt(s) == p_alt(q));
    assert(ps_nodes(s) == p_nodes(q));
    let a1 = ps_alt(s);
    let a2 = ps_alt(big.patterns@);
    let n1 = ps_nodes(s);
    let n2 = ps_nodes(big.patterns@);
    let b1 = spec_source_bytes(small);
    let b2 = spec_source_bytes(big);
    assert(n1 * a1 <= n2 * a2 && b1 * a1 <= b2 * a2) by (nonlinear_arith)
        requires
            a1 <= a2,
            n1 <= n2,
            b1 <= b2,
    ;
}

} // verus!
