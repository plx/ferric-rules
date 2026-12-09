//! Verus model of `check_expansion` (with `check` and `LoadBudget::charge`)
//! from `crates/ferric-rules-runtime/src/source_limits.rs`.
//!
//! WIP header.

use vstd::prelude::*;

verus! {

broadcast use {vstd::std_specs::vec::group_vec_axioms, vstd::seq::group_seq_axioms};

// ---------------------------------------------------------------------------
// Constants (source_limits.rs:15-16, 76-78)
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
/// `Not`/`And`/`Or` is a leaf for `check_expansion` (source_limits.rs:138).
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

/// `LoadBudget` (source_limits.rs:44).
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

/// `Input` (source_limits.rs:80).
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

pub open spec fn sat(x: nat) -> nat {
    if x > usize::MAX {
        usize::MAX as nat
    } else {
        x
    }
}

// ---------------------------------------------------------------------------
// Reference enumerator: the or-free products of the choice expansion
// ---------------------------------------------------------------------------

pub open spec fn shift(s: Seq<nat>, k: nat) -> Seq<nat> {
    s.map_values(|n: nat| n + k)
}

/// All pairwise combinations (Cartesian product) of two product lists; a
/// combined product has the nodes of both parts.
pub open spec fn cart(a: Seq<nat>, b: Seq<nat>) -> Seq<nat>
    decreases a.len(),
{
    if a.len() == 0 {
        Seq::empty()
    } else {
        cart(a.drop_last(), b) + shift(b, a.last())
    }
}

/// The products of a pattern, each given by its node count: an `or` with
/// branches is replaced by each branch's products in turn; an empty `or`
/// is kept as is (one product of one node); every other CE keeps its own
/// node and combines the products of its children.
pub open spec fn p_products(p: Pattern) -> Seq<nat>
    decreases p,
{
    match p {
        Pattern::Not(inner) => shift(p_products(*inner), 1),
        Pattern::Assigned(inner) => shift(p_products(*inner), 1),
        Pattern::And(v) => shift(ps_products(v@), 1),
        Pattern::Exists(v) => shift(ps_products(v@), 1),
        Pattern::Forall(v) => shift(ps_products(v@), 1),
        Pattern::Logical(v) => shift(ps_products(v@), 1),
        Pattern::Or(v) => if v.len() == 0 {
            seq![1nat]
        } else {
            or_products(v@)
        },
        _ => seq![p_nodes(p)],
    }
}

/// Products of a conjunction (the rule LHS or a CE's children).
pub open spec fn ps_products(s: Seq<Pattern>) -> Seq<nat>
    decreases s,
{
    if s.len() == 0 {
        seq![0nat]
    } else {
        cart(ps_products(s.drop_last()), p_products(s.last()))
    }
}

/// Products of a disjunction: the union of its branches' products.
pub open spec fn or_products(s: Seq<Pattern>) -> Seq<nat>
    decreases s,
{
    if s.len() == 0 {
        Seq::empty()
    } else {
        or_products(s.drop_last()) + p_products(s.last())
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

/// `cart` has `|a| * |b|` products, each with at most `x + y` nodes.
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
// Lemmas: the estimate bounds the enumerated products (any tree)
// ---------------------------------------------------------------------------

/// Every pattern has at least one alternative, its products number at most
/// its alternatives estimate, and each product has at most as many nodes as
/// the pattern.
pub proof fn lemma_p_products(p: Pattern)
    ensures
        p_alt(p) >= 1,
        p_products(p).len() <= p_alt(p),
        all_le(p_products(p), p_nodes(p)),
    decreases p,
{
    match p {
        Pattern::Not(inner) => {
            lemma_p_products(*inner);
            lemma_shift(p_products(*inner), 1, p_nodes(*inner));
        },
        Pattern::Assigned(inner) => {
            lemma_p_products(*inner);
            lemma_shift(p_products(*inner), 1, p_nodes(*inner));
        },
        Pattern::And(v) => {
            lemma_ps_products(v@);
            lemma_shift(ps_products(v@), 1, ps_nodes(v@));
        },
        Pattern::Exists(v) => {
            lemma_ps_products(v@);
            lemma_shift(ps_products(v@), 1, ps_nodes(v@));
        },
        Pattern::Forall(v) => {
            lemma_ps_products(v@);
            lemma_shift(ps_products(v@), 1, ps_nodes(v@));
        },
        Pattern::Logical(v) => {
            lemma_ps_products(v@);
            lemma_shift(ps_products(v@), 1, ps_nodes(v@));
        },
        Pattern::Or(v) => {
            lemma_ps_products(v@);
            let a = ps_alt(v@);
            let n = v.len() as nat;
            assert(choices(n) * a >= 1) by (nonlinear_arith)
                requires
                    choices(n) >= 1,
                    a >= 1,
            ;
            if v.len() > 0 {
                lemma_or_products(v@);
                lemma_le_weaken(or_products(v@), ps_nodes(v@), p_nodes(p));
            } else {
                assert(all_le(seq![1nat], p_nodes(p))) by {
                    assert(seq![1nat][0] == 1);
                }
            }
        },
        _ => {
            assert(all_le(seq![p_nodes(p)], p_nodes(p))) by {
                assert(seq![p_nodes(p)][0] == p_nodes(p));
            }
        },
    }
}

/// The products of a conjunction: their number is at most the product of
/// the conjuncts' estimates, and each has at most the conjunction's nodes.
pub proof fn lemma_ps_products(s: Seq<Pattern>)
    ensures
        ps_alt(s) >= 1,
        ps_products(s).len() <= ps_alt(s),
        all_le(ps_products(s), ps_nodes(s)),
    decreases s,
{
    if s.len() == 0 {
        assert(all_le(seq![0nat], 0)) by {
            assert(seq![0nat][0] == 0);
        }
    } else {
        let init = s.drop_last();
        let last = s.last();
        lemma_ps_products(init);
        lemma_p_products(last);
        lemma_cart(ps_products(init), p_products(last), ps_nodes(init), p_nodes(last));
        let l1 = ps_products(init).len();
        let l2 = p_products(last).len();
        let a1 = ps_alt(init);
        let a2 = p_alt(last);
        assert(l1 * l2 <= a1 * a2 && a1 * a2 >= 1) by (nonlinear_arith)
            requires
                l1 <= a1,
                l2 <= a2,
                a1 >= 1,
                a2 >= 1,
        ;
    }
}

/// The products of a disjunction of `|s|` branches number at most
/// `|s| * ps_alt(s)`, each with at most the branches' total nodes.
pub proof fn lemma_or_products(s: Seq<Pattern>)
    ensures
        or_products(s).len() <= s.len() * ps_alt(s),
        all_le(or_products(s), ps_nodes(s)),
    decreases s,
{
    if s.len() > 0 {
        let init = s.drop_last();
        let last = s.last();
        lemma_or_products(init);
        lemma_ps_products(init);
        lemma_p_products(last);
        lemma_le_weaken(or_products(init), ps_nodes(init), ps_nodes(s));
        lemma_le_weaken(p_products(last), p_nodes(last), ps_nodes(s));
        lemma_concat_le(or_products(init), p_products(last), ps_nodes(s));
        let l1 = or_products(init).len();
        let l2 = p_products(last).len();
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
            Input::Pattern(p) => lemma_p_products(*p),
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

/// Models `fn check` (source_limits.rs:176): the diagnostic fields copied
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
    /// Models `LoadBudget::charge` (source_limits.rs:50).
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
/// (source_limits.rs:98 and 130, and the inner loop of 102-107): pushes in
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
/// (source_limits.rs:102-107): the constraints of every slot, in order.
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
/// (source_limits.rs:119, and the `collect` at line 89): pushes in order.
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

/// Models `check_expansion` (source_limits.rs:85).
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
    // source_limits.rs:89 `rule.patterns.iter().map(Input::Pattern).collect()`
    let mut pending: Vec<Input> = Vec::new();
    push_patterns(&mut pending, &rule.patterns);
    proof {
        lemma_in_push(Seq::empty(), Input::Constraint(&Constraint::Leaf));
        assert(in_nodes(Seq::<Input>::empty()) == 0);
        assert(in_alt(Seq::<Input>::empty()) == 1);
    }
    let mut nodes: usize = 0;
    let mut alternatives: usize = 1;
    let source_bytes = rule.end_offset.saturating_sub(rule.start_offset);
    // source_limits.rs:93 `while let Some(input) = pending.pop()`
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
        assert(nodes as nat == total_nodes);
        assert(alternatives as nat == total_alt);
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

} // verus!
