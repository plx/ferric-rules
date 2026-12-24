//! Verus model of the source-level validator that limits the nesting of
//! quantified conditional elements and emits the stable code E0001 of
//! `crates/ferric-rules-core/src/validation.rs`: `validate_rule_patterns`,
//! `validate_pattern_recursive` and `without_cancelled_negations` in
//! `crates/ferric-rules-runtime/src/loader.rs`.
//!
//! Check with `verus --crate-type=lib verification/verus/pattern_restrictions.rs`.
//!
//! # What is proved (unbounded: every pattern tree, every depth limit)
//!
//! For a rule's conditional elements, compared against a bottom-up height of
//! the pattern trees defined below independently of the validator's top-down
//! walk (`theorem_validate_rule_patterns_exact`):
//!
//! * the validator reports no error exactly when every pattern's quantifier
//!   height is at most the limit. The height is the largest number of `not`,
//!   `exists` and `forall` nodes on one root-to-leaf path, where a chain of
//!   directly nested `not`s counts as one if its length is odd and as two if
//!   it is even; `and`, `or`, `logical` and `?f <-` are transparent;
//! * every reported error is E0001 `NestingTooDeep`, carries `max` equal to
//!   the limit and a `depth` above it.
//!
//! # Abstractions
//!
//! * Pattern leaves (`Ordered`, `Template`, `Test`) keep only their kind;
//!   spans, variable names and payloads are dropped (they only feed the
//!   diagnostics' locations and texts).
//! * A diagnostic is its `depth` and `max` (`NestingTooDeep`); texts and
//!   locations are dropped.
//! * `depth + usize::from(quantified)` is computed on `usize`; the model
//!   requires the starting depth plus the tree's node count to fit, which
//!   holds for the top-level call (depth 0) on any tree in memory.
//!
//! # Trusted base
//!
//! Verus, Z3 and vstd. No `assume`, `admit`, `external_body`, `external` or
//! `assume_specification`.
//!
//! # Known gaps
//!
//! * Hand transcription of runtime code (no Kani harness on it: the runtime
//!   crate's proof modules belong to another work item, and recursive
//!   heap-allocated trees are intractable for Kani here, see
//!   core/src/compiler/kani_proofs.rs).
//! * That normalization gives a pattern of height four at most eight compiled
//!   NCC levels is not modeled.
use vstd::prelude::*;

verus! {

/// Models `ferric_rules_parser::Pattern` (parser stage2.rs:25).
pub enum PatM {
    Ordered,
    Template,
    Test,
    And(Vec<PatM>),
    Not(Box<PatM>),
    Exists(Vec<PatM>),
    Forall(Vec<PatM>),
    Logical(Vec<PatM>),
    Or(Vec<PatM>),
    Assigned(Box<PatM>),
}

/// E0001 `NestingTooDeep`, the only violation the validator pushes
/// (`push_nesting_depth_error`).
pub struct NestingTooDeep {
    pub depth: usize,
    pub max: usize,
}

// ---------------------------------------------------------------------------
// Size measure (termination, and a bound on the depth)
// ---------------------------------------------------------------------------

pub open spec fn psize(p: PatM) -> nat
    decreases p, 1nat,
{
    match p {
        PatM::And(c) | PatM::Exists(c) | PatM::Forall(c) | PatM::Logical(c) | PatM::Or(c) => 1
            + psizes(c@),
        PatM::Not(inner) | PatM::Assigned(inner) => 1 + psize(*inner),
        _ => 1,
    }
}

pub open spec fn psizes(s: Seq<PatM>) -> nat
    decreases s, 0nat,
{
    if s.len() == 0 {
        0
    } else {
        psizes(s.drop_last()) + psize(s.last())
    }
}

proof fn lemma_psize_member(s: Seq<PatM>, i: int)
    requires
        0 <= i < s.len(),
    ensures
        psize(s[i]) <= psizes(s),
    decreases s.len(),
{
    if i < s.len() - 1 {
        lemma_psize_member(s.drop_last(), i);
        assert(s.drop_last()[i] == s[i]);
    }
}

// ---------------------------------------------------------------------------
// Bottom-up specification
// ---------------------------------------------------------------------------

pub open spec fn max(a: nat, b: nat) -> nat {
    if a >= b {
        a
    } else {
        b
    }
}

/// What a chain of `count` directly nested `not`s contributes: two of three
/// cancel, so an odd chain is one negation and an even one is two.
pub open spec fn chain_levels(count: nat) -> nat {
    if count == 0 {
        0
    } else if count % 2 == 1 {
        1
    } else {
        2
    }
}

/// Quantifier height of `count` directly nested `not`s around `p`.
pub open spec fn height_below(p: PatM, count: nat) -> nat
    decreases p, 1nat,
{
    match p {
        PatM::Not(inner) => height_below(*inner, count + 1),
        PatM::And(c) | PatM::Logical(c) | PatM::Or(c) => chain_levels(count) + seq_qheight(c@),
        PatM::Exists(c) | PatM::Forall(c) => chain_levels(count) + 1 + seq_qheight(c@),
        PatM::Assigned(inner) => chain_levels(count) + height_below(*inner, 0),
        _ => chain_levels(count),
    }
}

/// Largest number of quantified levels on one root-to-leaf path.
pub open spec fn qheight(p: PatM) -> nat {
    height_below(p, 0)
}

pub open spec fn seq_qheight(s: Seq<PatM>) -> nat
    decreases s, 0nat,
{
    if s.len() == 0 {
        0
    } else {
        max(seq_qheight(s.drop_last()), height_below(s.last(), 0))
    }
}

/// Two more `not`s around a negation change nothing.
proof fn lemma_two_negations_cancel(p: PatM, count: nat)
    requires
        count > 0,
    ensures
        height_below(p, count + 2) == height_below(p, count),
    decreases p,
{
    if let PatM::Not(inner) = p {
        lemma_two_negations_cancel(*inner, count + 1);
    }
}

// ---------------------------------------------------------------------------
// The validator's output, transcribed
// ---------------------------------------------------------------------------

/// `(not (not (not X)))`: `without_cancelled_negations` skips two `not`s.
pub open spec fn cancels(p: PatM) -> bool {
    p is Not && *p->Not_0 is Not && *(*p->Not_0)->Not_0 is Not
}

pub open spec fn head(quantified: bool, depth: nat, max_depth: usize) -> Seq<NestingTooDeep> {
    if quantified && depth + 1 > max_depth {
        seq![NestingTooDeep { depth: (depth + 1) as usize, max: max_depth }]
    } else {
        seq![]
    }
}

pub open spec fn rec_errors(p: PatM, depth: nat, max_depth: usize) -> Seq<NestingTooDeep>
    decreases p, 1nat,
{
    match p {
        PatM::Not(second) => match *second {
            PatM::Not(third) => if *third is Not {
                rec_errors(*third, depth, max_depth)
            } else {
                head(true, depth, max_depth) + rec_errors(*second, depth + 1, max_depth)
            },
            _ => head(true, depth, max_depth) + rec_errors(*second, depth + 1, max_depth),
        },
        PatM::Exists(c) | PatM::Forall(c) => head(true, depth, max_depth) + seq_errors(
            c@,
            depth + 1,
            max_depth,
        ),
        PatM::Assigned(inner) => rec_errors(*inner, depth, max_depth),
        PatM::And(c) | PatM::Logical(c) | PatM::Or(c) => seq_errors(c@, depth, max_depth),
        _ => seq![],
    }
}

pub open spec fn seq_errors(s: Seq<PatM>, depth: nat, max_depth: usize) -> Seq<NestingTooDeep>
    decreases s, 0nat,
{
    if s.len() == 0 {
        seq![]
    } else {
        seq_errors(s.drop_last(), depth, max_depth) + rec_errors(s.last(), depth, max_depth)
    }
}

// ---------------------------------------------------------------------------
// Exec model
// ---------------------------------------------------------------------------

/// Models `without_cancelled_negations` (loader.rs).
fn without_cancelled_negations(pattern: &PatM) -> (reduced: &PatM)
    ensures
        !cancels(*reduced),
        psize(*reduced) <= psize(*pattern),
        forall|depth: nat, max_depth: usize| #[trigger]
            rec_errors(*reduced, depth, max_depth) == rec_errors(*pattern, depth, max_depth),
{
    let mut current = pattern;
    loop
        invariant
            psize(*current) <= psize(*pattern),
            forall|depth: nat, max_depth: usize| #[trigger]
                rec_errors(*current, depth, max_depth) == rec_errors(*pattern, depth, max_depth),
        ensures
            !cancels(*current),
        decreases psize(*current),
    {
        let PatM::Not(second) = current else {
            break;
        };
        let PatM::Not(third) = &**second else {
            break;
        };
        if !matches!(**third, PatM::Not(_)) {
            break;
        }
        proof {
            assert(psize(*current) == 2 + psize(**third)) by {
                reveal_with_fuel(psize, 3);
            }
            assert forall|depth: nat, max_depth: usize| #[trigger]
                rec_errors(**third, depth, max_depth) == rec_errors(
                    *pattern,
                    depth,
                    max_depth,
                ) by {
                assert(rec_errors(*current, depth, max_depth) == rec_errors(
                    **third,
                    depth,
                    max_depth,
                ));
            }
        }
        current = &**third;
    }
    current
}

/// The child loop shared by every list-carrying arm of
/// `validate_pattern_recursive` (`for child in children { .. }`).
fn validate_children(
    children: &Vec<PatM>,
    depth: usize,
    max_depth: usize,
    errors: &mut Vec<NestingTooDeep>,
)
    requires
        depth + psizes(children@) <= usize::MAX,
    ensures
        final(errors)@ == old(errors)@ + seq_errors(children@, depth as nat, max_depth),
    decreases psizes(children@), 2nat,
{
    let ghost base = errors@;
    let ghost s = children@;
    let mut i: usize = 0;
    while i < children.len()
        invariant
            s == children@,
            i <= s.len(),
            depth + psizes(s) <= usize::MAX,
            errors@ == base + seq_errors(s.take(i as int), depth as nat, max_depth),
        decreases s.len() - i,
    {
        proof {
            assert(s.take(i + 1).drop_last() =~= s.take(i as int));
            assert(s.take(i + 1).last() == s[i as int]);
            lemma_psize_member(s, i as int);
        }
        validate_pattern_recursive(&children[i], depth, max_depth, errors);
        i += 1;
        proof {
            assert(errors@ =~= base + seq_errors(s.take(i as int), depth as nat, max_depth));
        }
    }
    proof {
        assert(s.take(s.len() as int) =~= s);
    }
}

/// Models `validate_pattern_recursive` (loader.rs).
fn validate_pattern_recursive(
    pattern: &PatM,
    depth: usize,
    max_depth: usize,
    errors: &mut Vec<NestingTooDeep>,
)
    requires
        depth + psize(*pattern) <= usize::MAX,
    ensures
        final(errors)@ == old(errors)@ + rec_errors(*pattern, depth as nat, max_depth),
    decreases psize(*pattern), 1nat,
{
    let ghost base = errors@;
    let ghost source = *pattern;
    let pattern = without_cancelled_negations(pattern);
    let quantified = match pattern {
        PatM::Not(_) | PatM::Exists(_) | PatM::Forall(_) => true,
        _ => false,
    };
    let child_depth = depth + if quantified {
        1usize
    } else {
        0usize
    };
    if quantified && child_depth > max_depth {
        // push_nesting_depth_error(errors, span, child_depth, max_depth, ..)
        errors.push(NestingTooDeep { depth: child_depth, max: max_depth });
    }
    let ghost first = head(quantified, depth as nat, max_depth);
    proof {
        assert(errors@ =~= base + first);
        assert(rec_errors(source, depth as nat, max_depth) == rec_errors(
            *pattern,
            depth as nat,
            max_depth,
        ));
    }
    match pattern {
        PatM::Not(inner) => {
            validate_pattern_recursive(inner, child_depth, max_depth, errors);
            proof {
                assert(rec_errors(*pattern, depth as nat, max_depth) == first + rec_errors(
                    **inner,
                    child_depth as nat,
                    max_depth,
                ));
            }
        },
        PatM::Assigned(inner) => {
            validate_pattern_recursive(inner, child_depth, max_depth, errors);
        },
        PatM::Exists(children)
        | PatM::Forall(children)
        | PatM::And(children)
        | PatM::Logical(children)
        | PatM::Or(children) => {
            validate_children(children, child_depth, max_depth, errors);
        },
        PatM::Ordered | PatM::Template | PatM::Test => {},
    }
    proof {
        assert(errors@ =~= base + rec_errors(source, depth as nat, max_depth));
    }
}

pub open spec fn rule_errors(patterns: Seq<PatM>, max_depth: usize) -> Seq<NestingTooDeep> {
    seq_errors(patterns, 0, max_depth)
}

/// Models `validate_rule_patterns` (loader.rs); `compile_rule_construct` calls
/// it with `max_nesting_depth = 4`.
fn validate_rule_patterns(patterns: &Vec<PatM>, max_nesting_depth: usize) -> (errors: Vec<
    NestingTooDeep,
>)
    requires
        psizes(patterns@) <= usize::MAX,
    ensures
        errors@ == rule_errors(patterns@, max_nesting_depth),
{
    let mut errors: Vec<NestingTooDeep> = Vec::new();
    validate_children(patterns, 0, max_nesting_depth, &mut errors);
    proof {
        assert(errors@ =~= rule_errors(patterns@, max_nesting_depth));
    }
    errors
}

// ---------------------------------------------------------------------------
// Characterization
// ---------------------------------------------------------------------------

/// Every error carries the configured limit and a depth above it.
pub open spec fn sound(s: Seq<NestingTooDeep>, max_depth: usize) -> bool {
    forall|i: int| 0 <= i < s.len() ==> (#[trigger] s[i]).max == max_depth && s[i].depth > max_depth
}

proof fn lemma_concat(a: Seq<NestingTooDeep>, b: Seq<NestingTooDeep>, max_depth: usize)
    requires
        sound(a, max_depth),
        sound(b, max_depth),
    ensures
        sound(a + b, max_depth),
        (a + b).len() == 0 <==> a.len() == 0 && b.len() == 0,
{
}

/// Theorem body (tree case), generalized over the validator's depth.
proof fn lemma_tree(p: PatM, depth: nat, max_depth: usize)
    requires
        depth + psize(p) <= usize::MAX,
    ensures
        rec_errors(p, depth, max_depth).len() == 0 <==> qheight(p) == 0 || depth + qheight(p)
            <= max_depth,
        sound(rec_errors(p, depth, max_depth), max_depth),
    decreases p, 1nat,
{
    match p {
        PatM::Not(second) => {
            if cancels(p) {
                let third = *(*second)->Not_0;
                assert(third is Not);
                assert(psize(p) == 2 + psize(third)) by {
                    reveal_with_fuel(psize, 3);
                }
                lemma_tree(third, depth, max_depth);
                let inner = *third->Not_0;
                lemma_two_negations_cancel(inner, 1);
                assert(qheight(p) == height_below(inner, 3)) by {
                    reveal_with_fuel(height_below, 4);
                }
                assert(qheight(third) == height_below(inner, 1)) by {
                    reveal_with_fuel(height_below, 2);
                }
            } else {
                lemma_tree(*second, depth + 1, max_depth);
                lemma_concat(
                    head(true, depth, max_depth),
                    rec_errors(*second, depth + 1, max_depth),
                    max_depth,
                );
                assert(qheight(p) == 1 + qheight(*second)) by {
                    reveal_with_fuel(height_below, 3);
                }
                assert(rec_errors(p, depth, max_depth) == head(true, depth, max_depth)
                    + rec_errors(*second, depth + 1, max_depth));
            }
        },
        PatM::Exists(c) | PatM::Forall(c) => {
            lemma_seq(c@, depth + 1, max_depth);
            lemma_concat(
                head(true, depth, max_depth),
                seq_errors(c@, depth + 1, max_depth),
                max_depth,
            );
        },
        PatM::Assigned(inner) => {
            lemma_tree(*inner, depth, max_depth);
        },
        PatM::And(c) | PatM::Logical(c) | PatM::Or(c) => {
            lemma_seq(c@, depth, max_depth);
        },
        _ => {},
    }
}

/// Theorem body (children case).
proof fn lemma_seq(s: Seq<PatM>, depth: nat, max_depth: usize)
    requires
        depth + psizes(s) <= usize::MAX,
    ensures
        seq_errors(s, depth, max_depth).len() == 0 <==> seq_qheight(s) == 0 || depth + seq_qheight(
            s,
        ) <= max_depth,
        sound(seq_errors(s, depth, max_depth), max_depth),
    decreases s, 0nat,
{
    if s.len() > 0 {
        lemma_seq(s.drop_last(), depth, max_depth);
        lemma_tree(s.last(), depth, max_depth);
        lemma_concat(
            seq_errors(s.drop_last(), depth, max_depth),
            rec_errors(s.last(), depth, max_depth),
            max_depth,
        );
    }
}

/// Theorem (the validator reports exactly the documented violation): for the
/// loader's call (`depth` 0) the error list is empty exactly when the rule's
/// quantifier height is within the limit, and every error names the limit and
/// a depth above it.
proof fn theorem_validate_rule_patterns_exact(patterns: Seq<PatM>, max_depth: usize)
    requires
        psizes(patterns) <= usize::MAX,
    ensures
        rule_errors(patterns, max_depth).len() == 0 <==> seq_qheight(patterns) <= max_depth,
        sound(rule_errors(patterns, max_depth), max_depth),
{
    lemma_seq(patterns, 0, max_depth);
}

} // verus!
