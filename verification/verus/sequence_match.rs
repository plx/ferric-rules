//! Verus model of the sequence (multifield) split search of
//! crates/ferric-rules-core/src/sequence.rs, with its constant-test pruning.
//!
//! # What is proved (unbounded: any number of segments, fields, values, tests)
//!
//! Declarative spec (`is_match`): a vector `lens` of capture lengths is a
//! match of a pattern against a fact when splitting every segment's source
//! values into consecutive runs, one run per pattern field (exactly one value
//! for a single field, `lens[k]` values for the k-th capture, the whole source
//! consumed, segments split independently and their capture lengths
//! concatenated in written order), yields a projection on which every
//! constant test holds (`project`, `all_pass`). No part of the spec mentions
//! the search, its offsets, `extra` budgets, `needs` or `checked`.
//!
//! * `search_all` (the exec transcription of `search` with a visitor that
//!   records every match) — soundness: every reported vector is a match;
//!   completeness: every match is reported; order: reports are strictly
//!   decreasing lexicographically (the CLIPS order), hence duplicate-free
//!   (`lemma_sorted_distinct`).
//! * `admits` returns `true` exactly when some match exists
//!   (`exists |lens| is_match(..)`).
//! * `search` with an arbitrary visitor of the modelled kind (`visit_ok`):
//!   reports only matches, each once, in decreasing order; when the visitor
//!   never breaks, all of them; when it does break, the break came from the
//!   visitor (a match with `stop_on_match`, or an exhausted step budget).
//! * Pruning soundness: a test evaluated on a placed prefix gives the same
//!   result on every completion (`lemma_eval_local`, from `extent` being one
//!   past the largest selector a test reads, including nested `Any`
//!   branches); so tests that pass at a capture never need re-checking
//!   (`lemma_checked_advance`), a failing ready test excludes every
//!   completion (`lemma_prune`), and the final check accepts exactly the
//!   splits passing all tests (`lemma_complete_check`).
//! * Work bound (`search`, `place_up_to_choice`): the search runs at most
//!   `(Step events + 1) * (logical width + segments)` iterations of
//!   `place_up_to_choice`'s loop, over all calls. An iteration places one
//!   single field, moves to the next segment, or runs the ready tests once
//!   (at a capture, before placing it or trying its lengths, or at a complete
//!   split), so this bounds all placements and test runs, but for the one
//!   capture that `next_choice` places per `Step`. Its other passes, which
//!   are not counted, each drop a choice that one call added. This is the
//!   premise of callers that bound the search by charging a fixed cost per
//!   `Step` (snapshot.rs `any_sequence_match` charges `split_cost`, which
//!   includes `logical_width() + segments.len()`, up front and per step).
//!   "Step events" counts the steps the visitor accepted (`Visitor::steps`;
//!   a step that breaks the search is not counted). Equality
//!   holds for a one-capture pattern over no values (2 iterations, no
//!   step), and the bound is false if a capture that is not its segment's
//!   last stops emitting `Step`, or if only the last one emits it.
//! * Termination of every exec function (Verus `decreases` checks), and
//!   absence of arithmetic overflow and out-of-bounds indexing in the model
//!   (Verus checks every exec operation).
//!
//! # Fidelity
//!
//! Each exec function cites the production function it transcribes and
//! keeps its control structure (same loops, branches, early exits, the list
//! of capture choices, longest length first).
//! crates/ferric-rules-core/src/sequence/kani_refinement.rs holds a
//! plain-Rust copy of this exec code and Kani harnesses comparing parts of it
//! with the production code on bounded inputs: `segment_extra`, `test_extent`
//! (`Equal`/`EqualSlot`) and production `evaluate_field_test` for `Equal`
//! over the values `SplitView::get` is documented to return (supplied by an
//! oracle closure there, not by production `SplitView::get`).
//! The search itself (`search`, `place_up_to_choice`, `next_choice`,
//! `ready_tests_pass`) is beyond the Kani budget there (measurements in that
//! file), so it is linked to production only by the line-by-line fidelity of
//! this transcription.
//!
//! Abstractions and simplifications:
//! * Values are integers (`Val::Atom`, for `Value::Integer`) and multifields
//!   (`Val::Mf`); other `Value` variants are not modelled. Tests are
//!   `Equal(k)` (for `ConstantTestType::Equal(AtomKey::Integer(k))`),
//!   `EqualSlot` (for `ConstantTestType::EqualSlot`, standing for the
//!   two-selector family), `Any` (arbitrarily nested) and `WholeFact` (for
//!   `OrderedFieldCount`/`Sequence`, which never match as field tests).
//!   Ordering and offset comparisons are not modelled; they read the same
//!   selectors as `EqualSlot`.
//! * `SplitView::get` returns the borrowed field instead of a copied
//!   multifield `Value`; `field_eq` gives the `structural_eq` result for the
//!   copy. The `OnceCell` copy cache is omitted (it only memoizes `get`).
//! * The `prefix` filter of `search_with_prefix` is fixed to "always true",
//!   i.e. this models `search` (and `admits`). Join-level prefix filters
//!   (rete.rs `sequence_join_prefix_matches`, and the same tests in snapshot.rs
//!   `any_sequence_match`) are not modelled. By inspection, not by proof, the
//!   work bound carries over: a filter that rejects ends that call of
//!   `place_up_to_choice` where a failing constant test would.
//! * `search_after` is modelled only without a split to go on behind;
//!   core_sequence_split_search.rs covers the rest, with `choose`.
//! * The `visit` callback is a concrete `Visitor` that records matches and
//!   step positions, breaking on a match when `stop_on_match` and on a step
//!   once `step_budget` steps were taken; `ControlFlow<B>` is a `bool`.
//! * A single lifetime replaces production's `'p`/`'a`;
//!   `untried.checked_sub(1)` is a comparison with zero and a subtraction;
//!   the facts' relation and template id are omitted (the search never reads
//!   them).
//! * Ghost instrumentation with no production counterpart (erased, and
//!   dropped from the Kani copy): `SplitSearch::work` counts the iterations
//!   of `place_up_to_choice`'s loop, and `search` returns it as the `Ghost`
//!   second component of its result, next to production's `is_break()`.
//! * Precondition `width(..) < usize::MAX`: the logical width
//!   (`logical_width`, sequence.rs:81) is a sum of in-memory `Vec` lengths;
//!   it bounds every placed prefix so a saturated `test_extent` is exact
//!   whenever a test is evaluated early.
//! * Precondition `short_sources`: a source has fewer than `usize::MAX`
//!   values, so that one more than a capture can take does not overflow
//!   (`untried`). Every Rust slice of a type that is not zero-sized does.
//!
//! # Trusted base
//!
//! Verus, Z3 and vstd (including its specifications of `Vec`, slices,
//! `slice_subrange`, `saturating_add` and `checked_sub`), plus one item marked
//! `TRUSTED` below: `slice_from_ref`, a specification of
//! `core::slice::from_ref`, which vstd lacks. No `assume`, `admit` or other
//! `external_body` is used.
//!
//! # Known gaps
//!
//! * This is a model: no theorem here is about the production code. The Kani
//!   refinement in kani_refinement.rs links only the helpers listed above,
//!   on bounded inputs; the search loop itself is not machine-linked.
//! * `validate`, `project` (sequence.rs:368), `physical_selector`/
//!   `physical_test` and the copy-on-read capture cache are not modelled.
//! * `Step` events are specified only through the work bound, not by their
//!   exact positions; when the visitor breaks, the matches already reported
//!   are sound and ordered but are not proved to be the greatest ones.
use vstd::prelude::*;
use vstd::slice::slice_subrange;

verus! {

// ===================================================================
// Data model
// ===================================================================

#[derive(PartialEq, Eq, Structural, Clone, Copy)]
pub enum Field {
    Single,
    Multi,
}

pub enum Source {
    Ordered,
    TemplateSlot(usize),
    TemplateScalar(usize),
}

pub struct Segment {
    pub source: Source,
    pub fields: Vec<Field>,
}

pub enum Slot {
    Ordered(usize),
    Template(usize),
}

pub enum Val {
    Atom(i64),
    Mf(Vec<Val>),
}

pub enum Fact {
    Ordered(Vec<Val>),
    Template(Vec<Val>),
}

pub enum TestType {
    Equal(i64),
    EqualSlot(Slot),
    Any(Vec<Vec<Test>>),
    WholeFact,
}

pub struct Test {
    pub slot: Slot,
    pub test_type: TestType,
}

pub struct Pattern {
    pub segments: Vec<Segment>,
    pub tests: Vec<Test>,
}

// ===================================================================
// Spec: logical fields, value equality, test semantics
// ===================================================================

pub ghost enum LVal {
    One(Val),
    Many(Seq<Val>),
}

pub open spec fn val_eq(a: Val, b: Val) -> bool
    decreases a,
{
    match (a, b) {
        (Val::Atom(x), Val::Atom(y)) => x == y,
        (Val::Mf(xs), Val::Mf(ys)) => xs@.len() == ys@.len() && forall|i: int|
            0 <= i < xs@.len() ==> val_eq(#[trigger] xs@[i], ys@[i]),
        _ => false,
    }
}

pub open spec fn seq_eq(xs: Seq<Val>, ys: Seq<Val>) -> bool {
    xs.len() == ys.len() && forall|i: int| 0 <= i < xs.len() ==> val_eq(#[trigger] xs[i], ys[i])
}

pub open spec fn lval_eq(a: LVal, b: LVal) -> bool {
    match (a, b) {
        (LVal::One(x), LVal::One(y)) => val_eq(x, y),
        (LVal::Many(xs), LVal::Many(ys)) => seq_eq(xs, ys),
        (LVal::One(Val::Mf(xs)), LVal::Many(ys)) => seq_eq(xs@, ys),
        (LVal::Many(xs), LVal::One(Val::Mf(ys))) => seq_eq(xs, ys@),
        _ => false,
    }
}

/// The number of leading logical fields that must be placed to read a selector. A
/// slot of the fact itself is always there, which counts like the first field.
pub open spec fn slot_extent(slot: Slot) -> nat {
    match slot {
        Slot::Ordered(i) => (i + 1) as nat,
        Slot::Template(_) => 1,
    }
}

/// The slots of a template fact, which selectors read beside the logical fields.
pub open spec fn fact_slots(fact: Fact) -> Seq<Val> {
    match fact {
        Fact::Ordered(_) => Seq::empty(),
        Fact::Template(ss) => ss@,
    }
}

pub open spec fn field_at(slots: Seq<Val>, p: Seq<LVal>, slot: Slot) -> Option<LVal> {
    match slot {
        Slot::Ordered(i) => if i < p.len() {
            Some(p[i as int])
        } else {
            None
        },
        Slot::Template(i) => if i < slots.len() {
            Some(LVal::One(slots[i as int]))
        } else {
            None
        },
    }
}

pub open spec fn eval(t: Test, slots: Seq<Val>, p: Seq<LVal>) -> bool
    decreases t,
{
    match field_at(slots, p, t.slot) {
        None => false,
        Some(v) => match t.test_type {
            TestType::WholeFact => false,
            TestType::Any(bs) => exists|i: int|
                0 <= i < bs@.len() && #[trigger] trigger_branch(bs@[i]) && forall|j: int|
                    0 <= j < bs@[i]@.len() ==> eval(#[trigger] bs@[i]@[j], slots, p),
            TestType::Equal(k) => v == LVal::One(Val::Atom(k)),
            TestType::EqualSlot(other) => match field_at(slots, p, other) {
                Some(w) => lval_eq(v, w),
                None => false,
            },
        },
    }
}

pub open spec fn trigger_branch(b: Vec<Test>) -> bool {
    true
}

pub open spec fn branch_passes(b: Seq<Test>, slots: Seq<Val>, p: Seq<LVal>) -> bool {
    forall|j: int| 0 <= j < b.len() ==> eval(#[trigger] b[j], slots, p)
}

pub open spec fn max_nat(a: nat, b: nat) -> nat {
    if a >= b {
        a
    } else {
        b
    }
}

pub open spec fn extent(t: Test) -> nat
    decreases t,
{
    let own = slot_extent(t.slot);
    let other: nat = match t.test_type {
        TestType::EqualSlot(s) => slot_extent(s),
        TestType::Any(bs) => ext_branches(bs@, bs@.len() as int),
        _ => 0,
    };
    max_nat(own, other)
}

pub open spec fn ext_branches(bs: Seq<Vec<Test>>, n: int) -> nat
    decreases bs, n,
{
    if n <= 0 || n > bs.len() {
        0
    } else {
        max_nat(ext_branches(bs, n - 1), ext_tests(bs[n - 1]@, bs[n - 1]@.len() as int))
    }
}

pub open spec fn ext_tests(ts: Seq<Test>, n: int) -> nat
    decreases ts, n,
{
    if n <= 0 || n > ts.len() {
        0
    } else {
        max_nat(ext_tests(ts, n - 1), extent(ts[n - 1]))
    }
}

pub open spec fn sat(n: nat) -> usize {
    if n > usize::MAX {
        usize::MAX
    } else {
        n as usize
    }
}

// ===================================================================
// Locality of test evaluation
// ===================================================================

proof fn lemma_ext_tests_ge(ts: Seq<Test>, n: int, j: int)
    requires
        0 <= j < n <= ts.len(),
    ensures
        extent(ts[j]) <= ext_tests(ts, n),
    decreases n,
{
    if j < n - 1 {
        lemma_ext_tests_ge(ts, n - 1, j);
    }
}

proof fn lemma_ext_branches_ge(bs: Seq<Vec<Test>>, n: int, i: int, j: int)
    requires
        0 <= i < n <= bs.len(),
        0 <= j < bs[i]@.len(),
    ensures
        extent(bs[i]@[j]) <= ext_branches(bs, n),
    decreases n,
{
    if i < n - 1 {
        lemma_ext_branches_ge(bs, n - 1, i, j);
    } else {
        lemma_ext_tests_ge(bs[i]@, bs[i]@.len() as int, j);
    }
}

pub open spec fn agree(a: Seq<LVal>, b: Seq<LVal>, n: int) -> bool {
    &&& 0 <= n <= a.len()
    &&& n <= b.len()
    &&& forall|i: int| 0 <= i < n ==> a[i] == b[i]
}

/// The pruning premise: a test reads only fields below its extent.
proof fn lemma_eval_local(t: Test, slots: Seq<Val>, a: Seq<LVal>, b: Seq<LVal>, n: int)
    requires
        extent(t) <= n,
        agree(a, b, n),
    ensures
        eval(t, slots, a) == eval(t, slots, b),
    decreases t,
{
    assert(field_at(slots, a, t.slot) == field_at(slots, b, t.slot));
    match t.test_type {
        TestType::Any(bs) => {
            assert forall|i: int, j: int|
                0 <= i < bs@.len() && 0 <= j < bs@[i]@.len() implies eval(
                #[trigger] bs@[i]@[j],
                slots,
                a,
            ) == eval(bs@[i]@[j], slots, b) by {
                lemma_ext_branches_ge(bs@, bs@.len() as int, i, j);
                assert(decreases_to!(t => t.test_type));
                assert(decreases_to!(t.test_type => t.test_type->Any_0));
                assert(decreases_to!(bs => bs@));
                assert(decreases_to!(bs@ => bs@[i]));
                assert(decreases_to!(bs@[i] => bs@[i]@));
                assert(decreases_to!(bs@[i]@ => bs@[i]@[j]));
                lemma_eval_local(bs@[i]@[j], slots, a, b, n);
            }
            if eval(t, slots, a) {
                let i = choose|i: int|
                    0 <= i < bs@.len() && #[trigger] trigger_branch(bs@[i]) && forall|j: int|
                        0 <= j < bs@[i]@.len() ==> eval(#[trigger] bs@[i]@[j], slots, a);
                assert(trigger_branch(bs@[i]));
            }
            if eval(t, slots, b) {
                let i = choose|i: int|
                    0 <= i < bs@.len() && #[trigger] trigger_branch(bs@[i]) && forall|j: int|
                        0 <= j < bs@[i]@.len() ==> eval(#[trigger] bs@[i]@[j], slots, b);
                assert(trigger_branch(bs@[i]));
            }
        },
        TestType::EqualSlot(other) => {
            assert(field_at(slots, a, other) == field_at(slots, b, other));
        },
        _ => {},
    }
}

// ===================================================================
// Exec: split view, field equality and test evaluation
// ===================================================================

#[derive(Clone, Copy)]
pub enum FieldRef<'a> {
    Single(&'a Val),
    Multi(&'a [Val]),
}

impl<'a> FieldRef<'a> {
    pub open spec fn lval(self) -> LVal {
        match self {
            FieldRef::Single(v) => LVal::One(*v),
            FieldRef::Multi(s) => LVal::Many(s@),
        }
    }
}

pub struct SplitView<'a> {
    pub fact: &'a Fact,
    pub fields: Vec<FieldRef<'a>>,
    pub lengths: Vec<usize>,
}

pub open spec fn lvals<'a>(fields: Seq<FieldRef<'a>>) -> Seq<LVal> {
    fields.map_values(|f: FieldRef<'a>| f.lval())
}

impl<'a> SplitView<'a> {
    pub open spec fn slots(&self) -> Seq<Val> {
        fact_slots(*self.fact)
    }

    pub open spec fn view_fields(&self) -> Seq<LVal> {
        lvals(self.fields@)
    }

    // Models crates/ferric-rules-core/src/sequence.rs:799 fn get (minus the
    // capture copy: the borrowed field is returned and compared in place).
    pub fn get(&self, slot: &Slot) -> (r: Option<FieldRef<'a>>)
        ensures
            r is None ==> field_at(self.slots(), self.view_fields(), *slot) is None,
            r matches Some(f) ==> field_at(self.slots(), self.view_fields(), *slot) == Some(
                f.lval(),
            ),
    {
        let index = match (slot, self.fact) {
            (Slot::Ordered(index), _) => *index,
            // `get_slot_value` (alpha.rs)
            (Slot::Template(index), Fact::Template(slots)) => return if *index < slots.len() {
                Some(FieldRef::Single(&slots[*index]))
            } else {
                None
            },
            _ => return None,
        };
        if index < self.fields.len() {
            Some(self.fields[index])
        } else {
            None
        }
    }
}

// Models crates/ferric-rules-core/src/value.rs:310 fn structural_eq, on
// integers and multifields.
fn value_eq(a: &Val, b: &Val) -> (r: bool)
    ensures
        r == val_eq(*a, *b),
    decreases *a,
{
    match a {
        Val::Atom(x) => match b {
            Val::Atom(y) => *x == *y,
            _ => false,
        },
        Val::Mf(xs) => match b {
            Val::Mf(ys) => {
                if xs.len() != ys.len() {
                    return false;
                }
                let mut i = 0;
                while i < xs.len()
                    invariant
                        0 <= i <= xs.len(),
                        xs.len() == ys.len(),
                        *a == Val::Mf(*xs),
                        *b == Val::Mf(*ys),
                        forall|k: int| 0 <= k < i ==> val_eq(#[trigger] xs@[k], ys@[k]),
                    decreases xs.len() - i,
                {
                    proof {
                        assert(decreases_to!(*a => (*a)->Mf_0));
                        assert(decreases_to!(*xs => xs@));
                        assert(decreases_to!(xs@ => xs@[i as int]));
                    }
                    if !value_eq(&xs[i], &ys[i]) {
                        assert(!val_eq(xs@[i as int], ys@[i as int]));
                        return false;
                    }
                    i += 1;
                }
                true
            },
            _ => false,
        },
    }
}

// Models crates/ferric-rules-core/src/value.rs:260 fn eq (`impl PartialEq for
// Multifield`): equal lengths and pairwise `structural_eq`.
fn values_eq(xs: &[Val], ys: &[Val]) -> (r: bool)
    ensures
        r == seq_eq(xs@, ys@),
{
    if xs.len() != ys.len() {
        return false;
    }
    let mut i = 0;
    while i < xs.len()
        invariant
            0 <= i <= xs.len(),
            xs.len() == ys.len(),
            forall|k: int| 0 <= k < i ==> val_eq(#[trigger] xs@[k], ys@[k]),
        decreases xs.len() - i,
    {
        if !value_eq(&xs[i], &ys[i]) {
            return false;
        }
        i += 1;
    }
    true
}

// Models the `slot_value.structural_eq(other_value)` comparison of the
// `EqualSlot` arm, crates/ferric-rules-core/src/alpha.rs:882 (in fn
// evaluate_field_test_inner), on the values crates/ferric-rules-core/src/
// sequence.rs:799 fn get returns: a capture reads as the multifield of its
// values (sequence.rs:812 fn capture).
fn field_eq(a: FieldRef, b: FieldRef) -> (r: bool)
    ensures
        r == lval_eq(a.lval(), b.lval()),
{
    match (a, b) {
        (FieldRef::Single(x), FieldRef::Single(y)) => value_eq(x, y),
        (FieldRef::Multi(xs), FieldRef::Multi(ys)) => values_eq(xs, ys),
        (FieldRef::Single(Val::Mf(xs)), FieldRef::Multi(ys)) => values_eq(xs.as_slice(), ys),
        (FieldRef::Multi(xs), FieldRef::Single(Val::Mf(ys))) => values_eq(xs, ys.as_slice()),
        _ => false,
    }
}

// Models crates/ferric-rules-core/src/alpha.rs:845 fn evaluate_field_test_inner
// for the modelled test types, with `field` = `split.get`.
fn evaluate_field_test(test: &Test, split: &SplitView) -> (r: bool)
    ensures
        r == eval(*test, split.slots(), split.view_fields()),
    decreases test,
{
    let value = match split.get(&test.slot) {
        Some(value) => value,
        None => return false,
    };
    match &test.test_type {
        TestType::WholeFact => false,
        TestType::Any(branches) => {
            let ghost p = split.view_fields();
            let ghost slots = split.slots();
            let mut i = 0;
            while i < branches.len()
                invariant
                    0 <= i <= branches.len(),
                    test.test_type == TestType::Any(*branches),
                    field_at(slots, p, test.slot) is Some,
                    p == split.view_fields(),
                    slots == split.slots(),
                    forall|i0: int|
                        0 <= i0 < i ==> !branch_passes(#[trigger] branches@[i0]@, slots, p),
                decreases branches.len() - i,
            {
                let branch = &branches[i];
                let mut all = true;
                let mut j = 0;
                while j < branch.len()
                    invariant_except_break
                        all,
                    invariant
                        0 <= j <= branch.len(),
                        *branch == branches@[i as int],
                        test.test_type == TestType::Any(*branches),
                        0 <= i < branches.len(),
                        field_at(slots, p, test.slot) is Some,
                        forall|i0: int|
                            0 <= i0 < i ==> !branch_passes(#[trigger] branches@[i0]@, slots, p),
                        p == split.view_fields(),
                        slots == split.slots(),
                        forall|j0: int| 0 <= j0 < j ==> eval(#[trigger] branch@[j0], slots, p),
                    ensures
                        all ==> forall|j0: int|
                            0 <= j0 < branch@.len() ==> eval(#[trigger] branch@[j0], slots, p),
                        !all ==> !eval(branch@[j as int], slots, p) && j < branch.len(),
                    decreases branch.len() - j,
                {
                    proof {
                        assert(decreases_to!(*test => test.test_type));
                        assert(decreases_to!(test.test_type => test.test_type->Any_0));
                        assert(decreases_to!(*branches => branches@));
                        assert(decreases_to!(branches@ => branches@[i as int]));
                        assert(decreases_to!(branches@[i as int] => branches@[i as int]@));
                        assert(decreases_to!(branches@[i as int]@ => branches@[i as int]@[j as int]));
                    }
                    if !evaluate_field_test(&branch[j], split) {
                        all = false;
                        break;
                    }
                    j += 1;
                }
                if all {
                    assert(trigger_branch(branches@[i as int]));
                    assert(forall|j: int|
                        0 <= j < branches@[i as int]@.len() ==> eval(
                            #[trigger] branches@[i as int]@[j],
                            slots,
                            p,
                        ));
                    assert(field_at(slots, p, test.slot) is Some);
                    assert(test.test_type->Any_0 == *branches);
                    assert(0 <= i < branches@.len());
                    assert(exists|i0: int|
                        0 <= i0 < branches@.len() && #[trigger] trigger_branch(branches@[i0]) && forall|j: int|
                            0 <= j < branches@[i0]@.len() ==> eval(#[trigger] branches@[i0]@[j], slots, p));
                    assert(eval(*test, slots, p));
                    return true;
                }
                assert(!eval(branches@[i as int]@[j as int], slots, p));
                assert(!branch_passes(branches@[i as int]@, slots, p));
                i += 1;
            }
            proof {
                if eval(*test, slots, p) {
                    let i0 = choose|i0: int|
                        0 <= i0 < branches@.len() && #[trigger] trigger_branch(branches@[i0])
                            && forall|j: int|
                            0 <= j < branches@[i0]@.len() ==> eval(
                                #[trigger] branches@[i0]@[j],
                                slots,
                                p,
                            );
                    assert(false);
                }
            }
            false
        },
        TestType::Equal(key) => match value {
            FieldRef::Single(Val::Atom(x)) => *x == *key,
            _ => false,
        },
        TestType::EqualSlot(other) => match split.get(other) {
            Some(other_value) => field_eq(value, other_value),
            None => false,
        },
    }
}

// Models crates/ferric-rules-core/src/sequence.rs:532 fn slot_extent.
fn extent_of(slot: &Slot) -> (r: usize)
    ensures
        r == sat(slot_extent(*slot)),
{
    match slot {
        Slot::Ordered(index) => index.saturating_add(1),
        Slot::Template(_) => 1,
    }
}

// Models crates/ferric-rules-core/src/sequence.rs:540 fn test_extent.
fn test_extent(test: &Test) -> (r: usize)
    ensures
        r == sat(extent(*test)),
    decreases test,
{
    let other = match &test.test_type {
        TestType::EqualSlot(slot) => extent_of(slot),
        TestType::Any(branches) => {
            let mut best: usize = 0;
            let mut i = 0;
            while i < branches.len()
                invariant
                    0 <= i <= branches.len(),
                    test.test_type == TestType::Any(*branches),
                    best == sat(ext_branches(branches@, i as int)),
                decreases branches.len() - i,
            {
                let branch = &branches[i];
                let mut j = 0;
                while j < branch.len()
                    invariant
                        0 <= j <= branch.len(),
                        0 <= i < branches.len(),
                        *branch == branches@[i as int],
                        test.test_type == TestType::Any(*branches),
                        best == sat(
                            max_nat(
                                ext_branches(branches@, i as int),
                                ext_tests(branch@, j as int),
                            ),
                        ),
                    decreases branch.len() - j,
                {
                    proof {
                        assert(decreases_to!(*test => test.test_type));
                        assert(decreases_to!(test.test_type => test.test_type->Any_0));
                        assert(decreases_to!(*branches => branches@));
                        assert(decreases_to!(branches@ => branches@[i as int]));
                        assert(decreases_to!(branches@[i as int] => branches@[i as int]@));
                        assert(decreases_to!(branches@[i as int]@ => branches@[i as int]@[j as int]));
                    }
                    let extent = test_extent(&branch[j]);
                    if extent > best {
                        best = extent;
                    }
                    j += 1;
                }
                i += 1;
            }
            best
        },
        _ => 0,
    };
    let own = extent_of(&test.slot);
    if own >= other {
        own
    } else {
        other
    }
}


// ===================================================================
// Spec: the declarative meaning of a split
// ===================================================================

// What `segment_values` (sequence.rs:857) yields for a source.
pub open spec fn seg_values(source: Source, fact: Fact) -> Option<Seq<Val>> {
    match source {
        Source::Ordered => match fact {
            Fact::Ordered(fs) => Some(fs@),
            Fact::Template(_) => None,
        },
        Source::TemplateSlot(i) => match fact {
            Fact::Template(ss) => if i < ss@.len() {
                match ss@[i as int] {
                    Val::Mf(vs) => Some(vs@),
                    Val::Atom(_) => Some(seq![ss@[i as int]]),
                }
            } else {
                None
            },
            Fact::Ordered(_) => None,
        },
        Source::TemplateScalar(i) => match fact {
            Fact::Template(ss) => if i < ss@.len() {
                Some(seq![ss@[i as int]])
            } else {
                None
            },
            Fact::Ordered(_) => None,
        },
    }
}

pub open spec fn singles_from(fields: Seq<Field>, f: int) -> nat
    decreases fields.len() - f,
{
    if f < 0 || f >= fields.len() {
        0
    } else {
        (if fields[f] == Field::Single {
            1nat
        } else {
            0nat
        }) + singles_from(fields, f + 1)
    }
}

pub open spec fn multis_from(fields: Seq<Field>, f: int) -> nat
    decreases fields.len() - f,
{
    if f < 0 || f >= fields.len() {
        0
    } else {
        (if fields[f] == Field::Multi {
            1nat
        } else {
            0nat
        }) + multis_from(fields, f + 1)
    }
}

/// Logical fields `fields[f..]` of one segment, read consecutively from
/// `vals[o..]`: a single field takes exactly one value, a capture takes the
/// next `lens[0]` values. All of `vals` must be consumed. Returns the
/// projected fields and the unconsumed capture lengths.
pub open spec fn proj_seg_from(fields: Seq<Field>, vals: Seq<Val>, f: int, o: int, lens: Seq<usize>) -> Option<
    (Seq<LVal>, Seq<usize>),
>
    decreases fields.len() - f,
{
    if f < 0 || o < 0 {
        None
    } else if f >= fields.len() {
        if o == vals.len() {
            Some((Seq::empty(), lens))
        } else {
            None
        }
    } else if fields[f] == Field::Single {
        if o < vals.len() {
            match proj_seg_from(fields, vals, f + 1, o + 1, lens) {
                Some(pr) => Some((seq![LVal::One(vals[o])] + pr.0, pr.1)),
                None => None,
            }
        } else {
            None
        }
    } else {
        if lens.len() > 0 && o + lens[0] <= vals.len() {
            match proj_seg_from(fields, vals, f + 1, o + lens[0], lens.drop_first()) {
                Some(pr) => Some((seq![LVal::Many(vals.subrange(o, o + lens[0]))] + pr.0, pr.1)),
                None => None,
            }
        } else {
            None
        }
    }
}

/// Segments `segs[s..]`, each split independently, consuming `lens` exactly.
pub open spec fn proj_segs_from(segs: Seq<Segment>, fact: Fact, s: int, lens: Seq<usize>) -> Option<
    Seq<LVal>,
>
    decreases segs.len() - s,
{
    if s < 0 {
        None
    } else if s >= segs.len() {
        if lens.len() == 0 {
            Some(Seq::empty())
        } else {
            None
        }
    } else {
        match seg_values(segs[s].source, fact) {
            None => None,
            Some(vals) => match proj_seg_from(segs[s].fields@, vals, 0, 0, lens) {
                None => None,
                Some(pr) => match proj_segs_from(segs, fact, s + 1, pr.1) {
                    None => None,
                    Some(q) => Some(pr.0 + q),
                },
            },
        }
    }
}

/// The logical projection of `fact` under the capture lengths `lens`, or
/// `None` when `lens` is not a split of `fact` (the meaning of
/// sequence.rs:368 fn project).
pub open spec fn project(pat: Pattern, fact: Fact, lens: Seq<usize>) -> Option<Seq<LVal>> {
    if pat.segments@.len() == 0 {
        None
    } else {
        proj_segs_from(pat.segments@, fact, 0, lens)
    }
}

pub open spec fn all_pass(tests: Seq<Test>, slots: Seq<Val>, p: Seq<LVal>) -> bool {
    forall|i: int| 0 <= i < tests.len() ==> #[trigger] eval(tests[i], slots, p)
}

/// THE SPEC: `lens` splits every segment of `fact` into consecutive runs,
/// one per pattern field (one value per single field, `lens[k]` values for
/// the k-th capture), and the projected fields pass every test.
pub open spec fn is_match(pat: Pattern, fact: Fact, lens: Seq<usize>) -> bool {
    match project(pat, fact, lens) {
        Some(p) => all_pass(pat.tests@, fact_slots(fact), p),
        None => false,
    }
}

/// The rest of the projection from segment `s`, field `f`, offset `o`.
pub open spec fn proj_state(segs: Seq<Segment>, fact: Fact, s: int, f: int, o: int, rest: Seq<usize>) -> Option<
    Seq<LVal>,
> {
    if 0 <= s < segs.len() {
        match seg_values(segs[s].source, fact) {
            None => None,
            Some(vals) => match proj_seg_from(segs[s].fields@, vals, f, o, rest) {
                None => None,
                Some(pr) => match proj_segs_from(segs, fact, s + 1, pr.1) {
                    None => None,
                    Some(q) => Some(pr.0 + q),
                },
            },
        }
    } else {
        None
    }
}

pub open spec fn prepend(p: Seq<LVal>, o: Option<Seq<LVal>>) -> Option<Seq<LVal>> {
    match o {
        Some(q) => Some(p + q),
        None => None,
    }
}

/// The search invariant tying the placed prefix to the declarative
/// projection: with capture lengths `lens` chosen and fields `p` placed,
/// the projection of every extension `lens + rest` is `p` followed by the
/// rest of the projection from the current position.
pub open spec fn linked(pat: Pattern, fact: Fact, lens: Seq<usize>, p: Seq<LVal>, s: int, f: int, o: int) -> bool {
    forall|rest: Seq<usize>|
        #![trigger project(pat, fact, lens + rest)]
        #![trigger proj_state(pat.segments@, fact, s, f, o, rest)]
        project(pat, fact, lens + rest) == prepend(p, proj_state(pat.segments@, fact, s, f, o, rest))
}

pub open spec fn fields_upto(segs: Seq<Segment>, n: int) -> nat
    decreases n,
{
    if n <= 0 || n > segs.len() {
        0
    } else {
        fields_upto(segs, n - 1) + segs[n - 1].fields@.len()
    }
}

/// `SequencePattern::logical_width` (sequence.rs:81).
pub open spec fn width(segs: Seq<Segment>) -> nat {
    fields_upto(segs, segs.len() as int)
}

pub open spec fn lex_at(a: Seq<usize>, b: Seq<usize>, k: int) -> bool {
    &&& 0 <= k < a.len()
    &&& k < b.len()
    &&& a.take(k) == b.take(k)
    &&& a[k] > b[k]
}

/// Strict lexicographic order on capture-length vectors.
pub open spec fn lex_gt(a: Seq<usize>, b: Seq<usize>) -> bool {
    exists|k: int| #[trigger] lex_at(a, b, k)
}

pub open spec fn sorted_desc(m: Seq<Vec<usize>>, lo: int, hi: int) -> bool {
    forall|j1: int, j2: int| lo <= j1 < j2 < hi ==> #[trigger] lex_gt(m[j1]@, m[j2]@)
}

pub open spec fn emitted(m: Seq<Vec<usize>>, lo: int, hi: int, x: Seq<usize>) -> bool {
    exists|j: int| lo <= j < hi && #[trigger] m[j]@ == x
}

pub open spec fn has_prefix(x: Seq<usize>, lens: Seq<usize>) -> bool {
    x.len() >= lens.len() && x.take(lens.len() as int) == lens
}

pub open spec fn sound_from(pat: Pattern, fact: Fact, m: Seq<Vec<usize>>, lo: int, hi: int, lens: Seq<usize>) -> bool {
    forall|j: int| #![trigger m[j]] lo <= j < hi ==> has_prefix(m[j]@, lens) && is_match(pat, fact, m[j]@)
}

pub open spec fn complete_from(pat: Pattern, fact: Fact, m: Seq<Vec<usize>>, lo: int, hi: int, lens: Seq<usize>) -> bool {
    forall|rest: Seq<usize>| #[trigger] is_match(pat, fact, lens + rest) ==> emitted(m, lo, hi, lens + rest)
}

// ===================================================================
// Lemmas about the declarative projection
// ===================================================================

proof fn lemma_counts(fields: Seq<Field>, f: int)
    requires
        0 <= f <= fields.len(),
    ensures
        singles_from(fields, f) + multis_from(fields, f) == fields.len() - f,
    decreases fields.len() - f,
{
    if f < fields.len() {
        lemma_counts(fields, f + 1);
    }
}

/// A segment split consumes exactly the values its fields can hold.
proof fn lemma_budget(fields: Seq<Field>, vals: Seq<Val>, f: int, o: int, lens: Seq<usize>)
    requires
        proj_seg_from(fields, vals, f, o, lens) is Some,
    ensures
        o + singles_from(fields, f) <= vals.len(),
        multis_from(fields, f) == 0 ==> o + singles_from(fields, f) == vals.len(),
    decreases fields.len() - f,
{
    if f < fields.len() {
        if fields[f] == Field::Single {
            lemma_budget(fields, vals, f + 1, o + 1, lens);
        } else {
            lemma_budget(fields, vals, f + 1, o + lens[0], lens.drop_first());
        }
    }
}

proof fn lemma_fields_upto_mono(segs: Seq<Segment>, a: int, b: int)
    requires
        0 <= a <= b <= segs.len(),
    ensures
        fields_upto(segs, a) <= fields_upto(segs, b),
    decreases b - a,
{
    if a < b {
        lemma_fields_upto_mono(segs, a, b - 1);
    }
}

/// A segment with no source, or whose single fields cannot fit (or, without
/// captures, do not fill) its source, admits no split of the whole fact.
proof fn lemma_bad_segment(segs: Seq<Segment>, fact: Fact, s: int, k: int, lens: Seq<usize>)
    requires
        0 <= s <= k < segs.len(),
        seg_values(segs[k].source, fact) is None || ({
            let n = seg_values(segs[k].source, fact).unwrap().len();
            let singles = singles_from(segs[k].fields@, 0);
            n < singles || (n > singles && multis_from(segs[k].fields@, 0) == 0)
        }),
    ensures
        proj_segs_from(segs, fact, s, lens) is None,
    decreases k - s,
{
    if s == k {
        if seg_values(segs[k].source, fact) is Some {
            let vals = seg_values(segs[k].source, fact).unwrap();
            if proj_seg_from(segs[k].fields@, vals, 0, 0, lens) is Some {
                lemma_budget(segs[k].fields@, vals, 0, 0, lens);
            }
        }
    } else {
        if seg_values(segs[s].source, fact) is Some {
            let vals = seg_values(segs[s].source, fact).unwrap();
            if proj_seg_from(segs[s].fields@, vals, 0, 0, lens) is Some {
                let pr = proj_seg_from(segs[s].fields@, vals, 0, 0, lens).unwrap();
                lemma_bad_segment(segs, fact, s + 1, k, pr.1);
            }
        }
    }
}

proof fn lemma_link_start(pat: Pattern, fact: Fact)
    requires
        pat.segments@.len() > 0,
    ensures
        linked(pat, fact, Seq::empty(), Seq::empty(), 0, 0, 0),
{
    assert forall|rest: Seq<usize>|
        project(pat, fact, Seq::<usize>::empty() + rest) == prepend(
            Seq::empty(),
            proj_state(pat.segments@, fact, 0, 0, 0, rest),
        ) by {
        assert(Seq::<usize>::empty() + rest =~= rest);
        match proj_state(pat.segments@, fact, 0, 0, 0, rest) {
            Some(q) => {
                assert(Seq::<LVal>::empty() + q =~= q);
            },
            None => {},
        }
    }
}

proof fn lemma_link_single(pat: Pattern, fact: Fact, lens: Seq<usize>, p: Seq<LVal>, s: int, f: int, o: int)
    requires
        linked(pat, fact, lens, p, s, f, o),
        0 <= s < pat.segments@.len(),
        seg_values(pat.segments@[s].source, fact) is Some,
        0 <= f < pat.segments@[s].fields@.len(),
        pat.segments@[s].fields@[f] == Field::Single,
        0 <= o < seg_values(pat.segments@[s].source, fact).unwrap().len(),
    ensures
        linked(
            pat,
            fact,
            lens,
            p.push(LVal::One(seg_values(pat.segments@[s].source, fact).unwrap()[o])),
            s,
            f + 1,
            o + 1,
        ),
{
    let segs = pat.segments@;
    let fields = segs[s].fields@;
    let vals = seg_values(segs[s].source, fact).unwrap();
    let x = LVal::One(vals[o]);
    assert forall|rest: Seq<usize>|
        project(pat, fact, lens + rest) == prepend(
            p.push(x),
            proj_state(segs, fact, s, f + 1, o + 1, rest),
        ) by {
        assert(project(pat, fact, lens + rest) == prepend(p, proj_state(segs, fact, s, f, o, rest)));
        match proj_seg_from(fields, vals, f + 1, o + 1, rest) {
            Some(pr) => {
                assert(proj_seg_from(fields, vals, f, o, rest) == Some((seq![x] + pr.0, pr.1)));
                match proj_segs_from(segs, fact, s + 1, pr.1) {
                    Some(q) => {
                        assert(p + ((seq![x] + pr.0) + q) =~= p.push(x) + (pr.0 + q));
                    },
                    None => {},
                }
            },
            None => {
                assert(proj_seg_from(fields, vals, f, o, rest) is None);
            },
        }
    }
}

proof fn lemma_link_multi(
    pat: Pattern,
    fact: Fact,
    lens: Seq<usize>,
    p: Seq<LVal>,
    s: int,
    f: int,
    o: int,
    len: usize,
)
    requires
        linked(pat, fact, lens, p, s, f, o),
        0 <= s < pat.segments@.len(),
        seg_values(pat.segments@[s].source, fact) is Some,
        0 <= f < pat.segments@[s].fields@.len(),
        pat.segments@[s].fields@[f] == Field::Multi,
        0 <= o,
        o + len <= seg_values(pat.segments@[s].source, fact).unwrap().len(),
    ensures
        linked(
            pat,
            fact,
            lens.push(len),
            p.push(
                LVal::Many(seg_values(pat.segments@[s].source, fact).unwrap().subrange(o, o + len)),
            ),
            s,
            f + 1,
            o + len,
        ),
{
    let segs = pat.segments@;
    let fields = segs[s].fields@;
    let vals = seg_values(segs[s].source, fact).unwrap();
    let x = LVal::Many(vals.subrange(o, o + len));
    assert forall|rest: Seq<usize>|
        project(pat, fact, lens.push(len) + rest) == prepend(
            p.push(x),
            proj_state(segs, fact, s, f + 1, o + len, rest),
        ) by {
        let rest0 = seq![len] + rest;
        assert(lens.push(len) + rest =~= lens + rest0);
        assert(project(pat, fact, lens + rest0) == prepend(p, proj_state(segs, fact, s, f, o, rest0)));
        assert(rest0.drop_first() =~= rest);
        assert(rest0[0] == len);
        match proj_seg_from(fields, vals, f + 1, o + len, rest) {
            Some(pr) => {
                assert(proj_seg_from(fields, vals, f, o, rest0) == Some((seq![x] + pr.0, pr.1)));
                match proj_segs_from(segs, fact, s + 1, pr.1) {
                    Some(q) => {
                        assert(p + ((seq![x] + pr.0) + q) =~= p.push(x) + (pr.0 + q));
                    },
                    None => {},
                }
            },
            None => {
                assert(proj_seg_from(fields, vals, f, o, rest0) is None);
            },
        }
    }
}

proof fn lemma_link_advance(pat: Pattern, fact: Fact, lens: Seq<usize>, p: Seq<LVal>, s: int)
    requires
        0 <= s,
        s + 1 < pat.segments@.len(),
        seg_values(pat.segments@[s].source, fact) is Some,
        linked(
            pat,
            fact,
            lens,
            p,
            s,
            pat.segments@[s].fields@.len() as int,
            seg_values(pat.segments@[s].source, fact).unwrap().len() as int,
        ),
    ensures
        linked(pat, fact, lens, p, s + 1, 0, 0),
{
    let segs = pat.segments@;
    let n = segs[s].fields@.len() as int;
    let vals = seg_values(segs[s].source, fact).unwrap();
    assert forall|rest: Seq<usize>|
        project(pat, fact, lens + rest) == prepend(p, proj_state(segs, fact, s + 1, 0, 0, rest)) by {
        assert(project(pat, fact, lens + rest) == prepend(
            p,
            proj_state(segs, fact, s, n, vals.len() as int, rest),
        ));
        assert(proj_seg_from(segs[s].fields@, vals, n, vals.len() as int, rest) == Some(
            (Seq::<LVal>::empty(), rest),
        ));
        match proj_segs_from(segs, fact, s + 1, rest) {
            Some(q) => {
                assert(Seq::<LVal>::empty() + q =~= q);
            },
            None => {},
        }
    }
}

proof fn lemma_link_end(pat: Pattern, fact: Fact, lens: Seq<usize>, p: Seq<LVal>, s: int)
    requires
        0 <= s,
        s + 1 == pat.segments@.len(),
        seg_values(pat.segments@[s].source, fact) is Some,
        linked(
            pat,
            fact,
            lens,
            p,
            s,
            pat.segments@[s].fields@.len() as int,
            seg_values(pat.segments@[s].source, fact).unwrap().len() as int,
        ),
    ensures
        forall|rest: Seq<usize>| #[trigger]
            project(pat, fact, lens + rest) == if rest.len() == 0 {
                Some(p)
            } else {
                None
            },
{
    let segs = pat.segments@;
    let n = segs[s].fields@.len() as int;
    let vals = seg_values(segs[s].source, fact).unwrap();
    assert forall|rest: Seq<usize>|
        #[trigger] project(pat, fact, lens + rest) == if rest.len() == 0 {
            Some(p)
        } else {
            None
        } by {
        assert(project(pat, fact, lens + rest) == prepend(
            p,
            proj_state(segs, fact, s, n, vals.len() as int, rest),
        ));
        assert(proj_seg_from(segs[s].fields@, vals, n, vals.len() as int, rest) == Some(
            (Seq::<LVal>::empty(), rest),
        ));
        assert(p + (Seq::<LVal>::empty() + Seq::<LVal>::empty()) =~= p);
    }
}

/// Every split extending the capture state at a capture of field `f` gives
/// that capture a length in `[shortest, e]`, where the segment's last
/// capture (no captures after it) must take exactly `e`.
proof fn lemma_capture_range(
    pat: Pattern,
    fact: Fact,
    lens: Seq<usize>,
    p: Seq<LVal>,
    s: int,
    f: int,
    o: int,
    e: int,
    rest: Seq<usize>,
)
    requires
        linked(pat, fact, lens, p, s, f, o),
        0 <= s < pat.segments@.len(),
        seg_values(pat.segments@[s].source, fact) is Some,
        0 <= f < pat.segments@[s].fields@.len(),
        pat.segments@[s].fields@[f] == Field::Multi,
        0 <= o,
        e + o + singles_from(pat.segments@[s].fields@, f) == seg_values(
            pat.segments@[s].source,
            fact,
        ).unwrap().len(),
        project(pat, fact, lens + rest) is Some,
    ensures
        rest.len() > 0,
        rest[0] <= e,
        multis_from(pat.segments@[s].fields@, f + 1) == 0 ==> rest[0] == e,
{
    let segs = pat.segments@;
    let fields = segs[s].fields@;
    let vals = seg_values(segs[s].source, fact).unwrap();
    assert(project(pat, fact, lens + rest) == prepend(p, proj_state(segs, fact, s, f, o, rest)));
    assert(proj_seg_from(fields, vals, f, o, rest) is Some);
    assert(rest.len() > 0);
    assert(proj_seg_from(fields, vals, f + 1, o + rest[0], rest.drop_first()) is Some);
    lemma_budget(fields, vals, f + 1, o + rest[0], rest.drop_first());
}

/// A test that already passed on the checked prefix passes on every
/// sequence that agrees with it there.
proof fn lemma_checked_passes(
    tests: Seq<Test>,
    needs: Seq<usize>,
    slots: Seq<Val>,
    p: Seq<LVal>,
    c: int,
    q: Seq<LVal>,
    i: int,
)
    requires
        checked_ok(tests, needs, slots, p, c),
        0 <= i < tests.len(),
        needs.len() == tests.len(),
        needs[i] == sat(extent(tests[i])),
        needs[i] <= c,
        c < usize::MAX,
        c <= p.len(),
        agree(p, q, c),
    ensures
        eval(tests[i], slots, q),
{
    assert(eval(tests[i], slots, p.take(c)));
    lemma_eval_local(tests[i], slots, p.take(c), q, c);
}

pub open spec fn checked_ok(tests: Seq<Test>, needs: Seq<usize>, slots: Seq<Val>, p: Seq<LVal>, c: int) -> bool {
    forall|i: int|
        0 <= i < tests.len() && needs[i] <= c ==> #[trigger] eval(tests[i], slots, p.take(c))
}

pub open spec fn ready_ok(
    t: Test,
    need: usize,
    checked: int,
    placed: int,
    complete: bool,
    slots: Seq<Val>,
    p: Seq<LVal>,
) -> bool {
    need <= checked || (need > placed && !complete) || eval(t, slots, p)
}

pub open spec fn all_ready(
    tests: Seq<Test>,
    needs: Seq<usize>,
    checked: int,
    complete: bool,
    slots: Seq<Val>,
    p: Seq<LVal>,
) -> bool {
    forall|i: int|
        0 <= i < tests.len() ==> #[trigger] ready_ok(
            tests[i],
            needs[i],
            checked,
            p.len() as int,
            complete,
            slots,
            p,
        )
}

pub open spec fn needs_ok(tests: Seq<Test>, needs: Seq<usize>) -> bool {
    &&& needs.len() == tests.len()
    &&& forall|i: int| 0 <= i < tests.len() ==> #[trigger] needs[i] == sat(extent(tests[i]))
}

/// After the tests ready at a capture pass, every test whose fields are all
/// placed has passed on the placed prefix.
proof fn lemma_checked_advance(tests: Seq<Test>, needs: Seq<usize>, slots: Seq<Val>, p: Seq<LVal>, c: int)
    requires
        checked_ok(tests, needs, slots, p, c),
        needs_ok(tests, needs),
        all_ready(tests, needs, c, false, slots, p),
        0 <= c <= p.len(),
        p.len() < usize::MAX,
    ensures
        checked_ok(tests, needs, slots, p, p.len() as int),
{
    assert(p.take(p.len() as int) =~= p);
    assert forall|i: int| 0 <= i < tests.len() && needs[i] <= p.len() implies #[trigger] eval(
        tests[i],
        slots,
        p.take(p.len() as int),
    ) by {
        assert(ready_ok(tests[i], needs[i], c, p.len() as int, false, slots, p));
        if needs[i] <= c {
            lemma_checked_passes(tests, needs, slots, p, c, p, i);
        }
    }
}

/// At a complete split the ready check accepts exactly when every test passes.
proof fn lemma_complete_check(tests: Seq<Test>, needs: Seq<usize>, slots: Seq<Val>, p: Seq<LVal>, c: int)
    requires
        checked_ok(tests, needs, slots, p, c),
        needs_ok(tests, needs),
        0 <= c <= p.len(),
        p.len() < usize::MAX,
    ensures
        all_ready(tests, needs, c, true, slots, p) == all_pass(tests, slots, p),
{
    if all_ready(tests, needs, c, true, slots, p) {
        assert forall|i: int| 0 <= i < tests.len() implies #[trigger] eval(tests[i], slots, p) by {
            assert(ready_ok(tests[i], needs[i], c, p.len() as int, true, slots, p));
            if needs[i] <= c {
                lemma_checked_passes(tests, needs, slots, p, c, p, i);
            }
        }
    }
    if all_pass(tests, slots, p) {
        assert forall|i: int| 0 <= i < tests.len() implies #[trigger] ready_ok(
            tests[i],
            needs[i],
            c,
            p.len() as int,
            true,
            slots,
            p,
        ) by {
            assert(eval(tests[i], slots, p));
        }
    }
}

/// A ready test that fails on the placed prefix fails on every extension.
proof fn lemma_prune(tests: Seq<Test>, needs: Seq<usize>, slots: Seq<Val>, p: Seq<LVal>, c: int, q: Seq<LVal>)
    requires
        needs_ok(tests, needs),
        !all_ready(tests, needs, c, false, slots, p),
        p.len() < usize::MAX,
        agree(p, q, p.len() as int),
    ensures
        !all_pass(tests, slots, q),
{
    let i = choose|i: int|
        0 <= i < tests.len() && !#[trigger] ready_ok(
            tests[i],
            needs[i],
            c,
            p.len() as int,
            false,
            slots,
            p,
        );
    assert(extent(tests[i]) == needs[i]);
    lemma_eval_local(tests[i], slots, p, q, p.len() as int);
}

// ===================================================================
// Exec: segment sources, visitor, and the split search
// ===================================================================

// TRUSTED: vstd has no specification for `core::slice::from_ref`. This
// wrapper only states its documented std behaviour (a one-element slice
// aliasing `value`); production uses it at sequence.rs:863 and :858.
#[verifier::external_body]
fn slice_from_ref<'a>(value: &'a Val) -> (r: &'a [Val])
    ensures
        r@ == seq![*value],
{
    std::slice::from_ref(value)
}

// Models crates/ferric-rules-core/src/sequence.rs:857 fn segment_values.
fn segment_values<'a>(source: &Source, fact: &'a Fact) -> (r: Option<&'a [Val]>)
    ensures
        r matches Some(values) ==> seg_values(*source, *fact) == Some(values@),
        r is None ==> seg_values(*source, *fact) is None,
{
    match (source, fact) {
        (Source::Ordered, Fact::Ordered(fields)) => Some(fields.as_slice()),
        (Source::TemplateSlot(index), Fact::Template(slots)) => {
            if *index >= slots.len() {
                return None;
            }
            let value = &slots[*index];
            Some(
                match value {
                    Val::Mf(values) => values.as_slice(),
                    _ => slice_from_ref(value),
                },
            )
        },
        (Source::TemplateScalar(index), Fact::Template(slots)) => {
            if *index >= slots.len() {
                return None;
            }
            Some(slice_from_ref(&slots[*index]))
        },
        _ => None,
    }
}

// Models crates/ferric-rules-core/src/sequence.rs:558 fn segment_extra.
fn segment_extra(fields: &Vec<Field>, values: &[Val]) -> (r: Option<usize>)
    ensures
        r matches Some(e) ==> e + singles_from(fields@, 0) == values@.len() && (multis_from(
            fields@,
            0,
        ) == 0 ==> e == 0),
        r is None ==> values@.len() < singles_from(fields@, 0) || (values@.len() > singles_from(
            fields@,
            0,
        ) && multis_from(fields@, 0) == 0),
{
    let mut singles: usize = 0;
    let mut k: usize = 0;
    while k < fields.len()
        invariant
            0 <= k <= fields.len(),
            singles <= k,
            singles + singles_from(fields@, k as int) == singles_from(fields@, 0),
        decreases fields.len() - k,
    {
        if fields[k] == Field::Single {
            singles += 1;
        }
        k += 1;
    }
    proof {
        lemma_counts(fields@, 0);
    }
    let extra = match values.len().checked_sub(singles) {
        Some(extra) => extra,
        None => return None,
    };
    if extra == 0 || singles < fields.len() {
        Some(extra)
    } else {
        None
    }
}

// Models crates/ferric-rules-core/src/sequence.rs:569 fn is_last_capture:
// `fields[field + 1..].iter().all(|field| *field == Single)`.
fn is_last_capture(fields: &Vec<Field>, field: usize) -> (r: bool)
    requires
        field < fields@.len(),
    ensures
        r == (multis_from(fields@, field + 1) == 0),
{
    let count = fields.len();
    let mut k = field + 1;
    while k < count
        invariant
            count == fields@.len(),
            field < k <= count,
            multis_from(fields@, field + 1) == multis_from(fields@, k as int),
        decreases count - k,
    {
        if fields[k] != Field::Single {
            return false;
        }
        k += 1;
    }
    true
}

// Models the `split.lengths.clone()` a recording visitor makes (e.g.
// crates/ferric-rules-core/src/rete.rs:2928, in fn sequence_matches).
fn copy_lengths(lengths: &Vec<usize>) -> (r: Vec<usize>)
    ensures
        r@ == lengths@,
{
    let mut out: Vec<usize> = Vec::new();
    let mut k = 0;
    while k < lengths.len()
        invariant
            0 <= k <= lengths.len(),
            out@ == lengths@.take(k as int),
        decreases lengths.len() - k,
    {
        out.push(lengths[k]);
        k += 1;
        assert(out@ =~= lengths@.take(k as int));
    }
    assert(out@ =~= lengths@);
    out
}

/// A concrete `visit` callback (the `visit` argument of sequence.rs:291
/// fn search_with_prefix): records every match's capture lengths and, at
/// every `Step`, how many matches preceded it. It breaks on a match when
/// `stop_on_match` (as `admits` does) and on a step once `step_budget`
/// steps were taken (as a work budget does).
pub struct Visitor {
    pub matches: Vec<Vec<usize>>,
    pub steps: Vec<usize>,
    pub stop_on_match: bool,
    pub step_budget: Option<usize>,
}

pub open spec fn budget_hit(v: Visitor) -> bool {
    match v.step_budget {
        Some(b) => v.steps@.len() >= b,
        None => false,
    }
}

pub open spec fn visit_ok(pat: Pattern, fact: Fact, v0: Visitor, v1: Visitor, lens: Seq<usize>, broke: bool) -> bool {
    let lo = v0.matches@.len() as int;
    let hi = v1.matches@.len() as int;
    &&& lo <= hi
    &&& forall|j: int| 0 <= j < lo ==> #[trigger] v1.matches@[j] == v0.matches@[j]
    &&& v1.stop_on_match == v0.stop_on_match
    &&& v1.step_budget == v0.step_budget
    &&& sound_from(pat, fact, v1.matches@, lo, hi, lens)
    &&& sorted_desc(v1.matches@, lo, hi)
    &&& (!broke ==> complete_from(pat, fact, v1.matches@, lo, hi, lens))
    &&& (broke ==> (v1.stop_on_match && lo < hi) || budget_hit(v1))
    &&& (!broke && v1.stop_on_match ==> lo == hi)
}

impl Visitor {
    // Models the `SplitEvent::Match` arm of a caller's `visit` closure, e.g.
    // crates/ferric-rules-core/src/sequence.rs:444 (in fn admits) and
    // crates/ferric-rules-core/src/rete.rs:2928 (in fn sequence_matches).
    pub fn on_match(&mut self, lengths: &Vec<usize>) -> (stop: bool)
        ensures
            final(self).matches@.len() == old(self).matches@.len() + 1,
            forall|j: int|
                0 <= j < old(self).matches@.len() ==> #[trigger] final(self).matches@[j] == old(
                    self,
                ).matches@[j],
            final(self).matches@[old(self).matches@.len() as int]@ == lengths@,
            final(self).stop_on_match == old(self).stop_on_match,
            final(self).step_budget == old(self).step_budget,
            final(self).steps@ == old(self).steps@,
            stop == old(self).stop_on_match,
    {
        let copy = copy_lengths(lengths);
        self.matches.push(copy);
        self.stop_on_match
    }

    // Models the `SplitEvent::Step` arm of a caller's `visit` closure, e.g.
    // the work budget of crates/ferric-rules-core/src/snapshot.rs:562.
    pub fn on_step(&mut self) -> (stop: bool)
        ensures
            final(self).matches@ == old(self).matches@,
            final(self).stop_on_match == old(self).stop_on_match,
            final(self).step_budget == old(self).step_budget,
            stop ==> budget_hit(*final(self)),
            stop ==> final(self).steps@.len() == old(self).steps@.len(),
            !stop ==> final(self).steps@.len() == old(self).steps@.len() + 1,
    {
        if let Some(budget) = self.step_budget {
            if self.steps.len() >= budget {
                return true;
            }
        }
        let marker = self.matches.len();
        self.steps.push(marker);
        false
    }
}

pub open spec fn source_ok<'a>(seg: Segment, fact: Fact, src: (&'a [Val], usize)) -> bool {
    &&& seg_values(seg.source, fact) == Some(src.0@)
    &&& src.1 + singles_from(seg.fields@, 0) == src.0@.len()
    &&& (multis_from(seg.fields@, 0) == 0 ==> src.1 == 0)
}

pub open spec fn measure(segs: Seq<Segment>, s: int, f: int) -> int {
    width(segs) - fields_upto(segs, s) - f + segs.len() - s
}

// Models crates/ferric-rules-core/src/sequence.rs:510 struct Position.
pub struct Position {
    pub segment: usize,
    pub field: usize,
    pub offset: usize,
    pub extra: usize,
    pub checked: usize,
}

// Models crates/ferric-rules-core/src/sequence.rs:524 struct CaptureChoice.
#[derive(Clone, Copy)]
pub struct CaptureChoice {
    pub segment: usize,
    pub field: usize,
    pub offset: usize,
    pub extra: usize,
    pub untried: usize,
    pub placed: usize,
    pub captures: usize,
}

// Models crates/ferric-rules-core/src/sequence.rs:548 struct SplitSearch
// (without the `prefix` filter, i.e. as used by `search`). `work` is ghost
// instrumentation with no production counterpart: it counts the iterations
// of `place_up_to_choice`'s loop, i.e. the search effort that the work-bound
// theorem relates to the number of `Step` events.
pub struct SplitSearch<'a> {
    pub plan: &'a Pattern,
    pub sources: Vec<(&'a [Val], usize)>,
    pub needs: Vec<usize>,
    pub split: SplitView<'a>,
    pub choices: Vec<CaptureChoice>,
    pub work: Ghost<nat>,
}

/// What the search knows of a position when the fields `p` are placed and the
/// capture lengths `lens` chosen before it.
pub open spec fn state_at<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    p: Seq<LVal>,
    lens: Seq<usize>,
    s: int,
    f: int,
    o: int,
    e: int,
    c: int,
) -> bool {
    let segs = pat.segments@;
    &&& 0 <= s < segs.len()
    &&& 0 <= f <= segs[s].fields@.len()
    &&& 0 <= o
    &&& 0 <= e
    &&& e + o + singles_from(segs[s].fields@, f) == sources[s].0@.len()
    &&& (multis_from(segs[s].fields@, f) == 0 ==> e == 0)
    &&& 0 <= c <= p.len()
    &&& p.len() == fields_upto(segs, s) + f
    &&& checked_ok(pat.tests@, needs, fact_slots(fact), p, c)
    &&& linked(pat, fact, lens, p, s, f, o)
}

/// A choice is a capture before the last one of its segment, and the split still
/// holds what was placed before it.
pub open spec fn choice_ok<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    choice: CaptureChoice,
    p: Seq<LVal>,
    lens: Seq<usize>,
) -> bool {
    let fields = pat.segments@[choice.segment as int].fields@;
    &&& choice.placed <= p.len()
    &&& choice.captures <= lens.len()
    &&& state_at(
        pat, fact, sources, needs, p.take(choice.placed as int), lens.take(choice.captures as int),
        choice.segment as int, choice.field as int, choice.offset as int, choice.extra as int,
        choice.placed as int,
    )
    &&& choice.field < fields.len()
    &&& fields[choice.field as int] == Field::Multi
    &&& multis_from(fields, choice.field + 1) > 0
    &&& choice.untried <= choice.extra + 1
}

/// Every choice is valid, they are in written order, and each has yet to try only
/// lengths below the one that the split holds for it.
pub open spec fn choices_ok<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    choices: Seq<CaptureChoice>,
    p: Seq<LVal>,
    lens: Seq<usize>,
) -> bool {
    &&& forall|k: int|
        0 <= k < choices.len() ==> choice_ok(
            pat, fact, sources, needs,
            #[trigger] choices[k],
            p,
            lens,
        )
    &&& forall|j: int, k: int|
        0 <= j < k < choices.len() ==> (#[trigger] choices[j]).placed < (#[trigger] choices[k]).placed
            && choices[j].captures < choices[k].captures
    &&& forall|k: int|
        0 <= k < choices.len() && (#[trigger] choices[k]).captures < lens.len()
            ==> choices[k].untried <= lens[choices[k].captures as int]
}

/// Whether the split `x` takes a length that `choice` has yet to try.
pub open spec fn under(choice: CaptureChoice, lens: Seq<usize>, x: Seq<usize>) -> bool {
    &&& has_prefix(x, lens.take(choice.captures as int))
    &&& choice.captures < x.len()
    &&& x[choice.captures as int] < choice.untried
}

/// Whether the search has yet to look for `x`: behind a choice or, if a position
/// is `open`, among the splits that go on from the lengths `lens` there.
pub open spec fn remaining(
    choices: Seq<CaptureChoice>,
    lens: Seq<usize>,
    open: bool,
    x: Seq<usize>,
) -> bool {
    (open && has_prefix(x, lens)) || exists|k: int|
        0 <= k < choices.len() && under(#[trigger] choices[k], lens, x)
}

/// The visitor has seen every match that does not remain, in order, and all of
/// them come before those that do.
pub open spec fn progress(
    pat: Pattern,
    fact: Fact,
    v0: Visitor,
    v: Visitor,
    choices: Seq<CaptureChoice>,
    lens: Seq<usize>,
    open: bool,
) -> bool {
    let lo = v0.matches@.len() as int;
    let hi = v.matches@.len() as int;
    &&& reported(pat, fact, v0, v)
    &&& (v.stop_on_match ==> lo == hi)
    &&& forall|x: Seq<usize>| #[trigger]
        is_match(pat, fact, x) ==> emitted(v.matches@, lo, hi, x) || remaining(choices, lens, open, x)
    &&& forall|j: int, x: Seq<usize>|
        lo <= j < hi && #[trigger] remaining(choices, lens, open, x) ==> lex_gt(
            (#[trigger] v.matches@[j])@,
            x,
        )
}

/// The visitor has only seen matches, in order.
pub open spec fn reported(pat: Pattern, fact: Fact, v0: Visitor, v: Visitor) -> bool {
    let lo = v0.matches@.len() as int;
    let hi = v.matches@.len() as int;
    &&& lo <= hi
    &&& forall|j: int| 0 <= j < lo ==> #[trigger] v.matches@[j] == v0.matches@[j]
    &&& v.stop_on_match == v0.stop_on_match
    &&& v.step_budget == v0.step_budget
    &&& forall|j: int| lo <= j < hi ==> is_match(pat, fact, (#[trigger] v.matches@[j])@)
    &&& sorted_desc(v.matches@, lo, hi)
    &&& v0.steps@.len() <= v.steps@.len()
}

impl<'a> SplitSearch<'a> {
    pub open spec fn segs(&self) -> Seq<Segment> {
        self.plan.segments@
    }

    pub open spec fn tests(&self) -> Seq<Test> {
        self.plan.tests@
    }

    pub open spec fn wf(&self) -> bool {
        &&& self.segs().len() > 0
        &&& self.sources@.len() == self.segs().len()
        &&& forall|k: int|
            0 <= k < self.segs().len() ==> #[trigger] source_ok(
                self.segs()[k],
                *self.split.fact,
                self.sources@[k],
            )
        &&& forall|k: int|
            0 <= k < self.sources@.len() ==> (#[trigger] self.sources@[k]).0@.len() < usize::MAX
        &&& needs_ok(self.tests(), self.needs@)
        &&& width(self.segs()) < usize::MAX
    }

    pub open spec fn same_frame(&self, other: &Self) -> bool {
        &&& self.plan == other.plan
        &&& self.sources@ == other.sources@
        &&& self.needs@ == other.needs@
        &&& self.split.fact == other.split.fact
    }

    pub open spec fn position_ok(&self, position: Position) -> bool {
        &&& state_at(
            *self.plan, *self.split.fact, self.sources@, self.needs@, self.split.view_fields(),
            self.split.lengths@, position.segment as int, position.field as int,
            position.offset as int, position.extra as int, position.checked as int,
        )
        // The choices are among the captures before the position.
        &&& forall|k: int|
            0 <= k < self.choices@.len() ==> (#[trigger] self.choices@[k]).captures
                < self.split.lengths@.len() && self.choices@[k].placed
                < self.split.view_fields().len()
    }

    pub open spec fn choices_wf(&self) -> bool {
        choices_ok(
            *self.plan, *self.split.fact, self.sources@, self.needs@, self.choices@,
            self.split.view_fields(), self.split.lengths@,
        )
    }

    /// See `progress`.
    pub open spec fn has_seen(&self, v0: Visitor, v: Visitor, open: bool) -> bool {
        progress(
            *self.plan, *self.split.fact, v0, v, self.choices@, self.split.lengths@, open,
        )
    }

    // Models crates/ferric-rules-core/src/sequence.rs:628 fn ready_tests_pass
    // (the `prefix` filter is absent, i.e. always true, as in `search`).
    fn ready_tests_pass(&self, checked: usize, complete: bool) -> (r: bool)
        requires
            self.needs@.len() == self.tests().len(),
        ensures
            r == all_ready(
                self.tests(),
                self.needs@,
                checked as int,
                complete,
                self.split.slots(),
                self.split.view_fields(),
            ),
    {
        let placed = self.split.fields.len();
        let ghost p = self.split.view_fields();
        let mut i = 0;
        while i < self.plan.tests.len()
            invariant
                0 <= i <= self.tests().len(),
                self.needs@.len() == self.tests().len(),
                placed == p.len(),
                p == self.split.view_fields(),
                forall|i0: int|
                    0 <= i0 < i ==> #[trigger] ready_ok(
                        self.tests()[i0],
                        self.needs@[i0],
                        checked as int,
                        placed as int,
                        complete,
                        self.split.slots(),
                        p,
                    ),
            decreases self.tests().len() - i,
        {
            let need = self.needs[i];
            if !(need <= checked || (need > placed && !complete) || evaluate_field_test(
                &self.plan.tests[i],
                &self.split,
            )) {
                assert(!ready_ok(
                    self.tests()[i as int],
                    self.needs@[i as int],
                    checked as int,
                    placed as int,
                    complete,
                    self.split.slots(),
                    p,
                ));
                return false;
            }
            i += 1;
        }
        true
    }
}

// ===================================================================
// Lemmas about the choices that are left
// ===================================================================

/// Choices see only what was placed before them, which other fields and lengths
/// can follow.
proof fn lemma_choices_carry<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    choices: Seq<CaptureChoice>,
    p1: Seq<LVal>,
    lens1: Seq<usize>,
    p2: Seq<LVal>,
    lens2: Seq<usize>,
    placed: int,
    captures: int,
)
    requires
        choices_ok(pat, fact, sources, needs, choices, p1, lens1),
        forall|k: int|
            0 <= k < choices.len() ==> (#[trigger] choices[k]).placed <= placed
                && choices[k].captures < captures,
        0 <= placed <= p1.len(),
        placed <= p2.len(),
        0 <= captures <= lens1.len(),
        captures <= lens2.len(),
        p1.take(placed) == p2.take(placed),
        lens1.take(captures) == lens2.take(captures),
    ensures
        choices_ok(pat, fact, sources, needs, choices, p2, lens2),
        forall|x: Seq<usize>| #[trigger]
            remaining(choices, lens1, false, x) == remaining(choices, lens2, false, x),
{
    assert forall|k: int| 0 <= k < choices.len() implies {
        &&& choice_ok(pat, fact, sources, needs, #[trigger] choices[k], p2, lens2)
        &&& lens1.take(choices[k].captures as int) == lens2.take(choices[k].captures as int)
        &&& choices[k].untried <= lens2[choices[k].captures as int]
    } by {
        let choice = choices[k];
        let (n, m) = (choice.placed as int, choice.captures as int);
        assert(choice_ok(pat, fact, sources, needs, choice, p1, lens1));
        assert(p1.take(n) =~= p1.take(placed).take(n));
        assert(p2.take(n) =~= p2.take(placed).take(n));
        assert(lens1.take(m) =~= lens1.take(captures).take(m));
        assert(lens2.take(m) =~= lens2.take(captures).take(m));
        assert(lens1[m] == lens1.take(captures)[m]);
        assert(lens2[m] == lens2.take(captures)[m]);
    }
    assert forall|x: Seq<usize>| #[trigger]
        remaining(choices, lens1, false, x) == remaining(choices, lens2, false, x) by {
        if remaining(choices, lens1, false, x) {
            let k = choose|k: int| 0 <= k < choices.len() && under(#[trigger] choices[k], lens1, x);
            assert(under(choices[k], lens2, x));
        }
        if remaining(choices, lens2, false, x) {
            let k = choose|k: int| 0 <= k < choices.len() && under(#[trigger] choices[k], lens2, x);
            assert(under(choices[k], lens1, x));
        }
    }
}

/// A choice without a length left stands for nothing.
proof fn lemma_drop_finished<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    before: Seq<CaptureChoice>,
    p: Seq<LVal>,
    lens: Seq<usize>,
)
    requires
        before.len() > 0,
        before.last().untried == 0,
        choices_ok(pat, fact, sources, needs, before, p, lens),
    ensures
        choices_ok(pat, fact, sources, needs, before.drop_last(), p, lens),
        forall|x: Seq<usize>| #[trigger]
            remaining(before.drop_last(), lens, false, x) == remaining(before, lens, false, x),
{
    let outer = before.drop_last();
    assert forall|k: int| 0 <= k < outer.len() implies #[trigger] outer[k] == before[k] by {}
    assert forall|x: Seq<usize>| #[trigger]
        remaining(outer, lens, false, x) == remaining(before, lens, false, x) by {
        if remaining(outer, lens, false, x) {
            let k = choose|k: int| 0 <= k < outer.len() && under(#[trigger] outer[k], lens, x);
            assert(under(before[k], lens, x));
        }
        if remaining(before, lens, false, x) {
            let k = choose|k: int| 0 <= k < before.len() && under(#[trigger] before[k], lens, x);
            assert(k < outer.len());
            assert(under(outer[k], lens, x));
        }
    }
}

/// The splits that remain are the same when the innermost choice takes its next
/// length: those with this length go on from there.
proof fn lemma_try_shorter<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    before: Seq<CaptureChoice>,
    choice: CaptureChoice,
    p0: Seq<LVal>,
    lens0: Seq<usize>,
    field: LVal,
)
    requires
        before.len() > 0,
        choices_ok(pat, fact, sources, needs, before, p0, lens0),
        before.last().untried > 0,
        choice == (CaptureChoice { untried: (before.last().untried - 1) as usize, ..before.last() }),
    ensures
        ({
            let choices = before.drop_last().push(choice);
            let p2 = p0.take(choice.placed as int).push(field);
            let lens2 = lens0.take(choice.captures as int).push(choice.untried);
            &&& choices_ok(pat, fact, sources, needs, choices, p2, lens2)
            &&& forall|k: int|
                0 <= k < choices.len() ==> (#[trigger] choices[k]).captures < lens2.len()
                    && choices[k].placed < p2.len()
            &&& forall|x: Seq<usize>| #[trigger]
                remaining(choices, lens2, true, x) == remaining(before, lens0, false, x)
        }),
{
    let outer = before.drop_last();
    let choices = outer.push(choice);
    let last = outer.len() as int;
    let length = choice.untried;
    let n = choice.placed as int;
    let m = choice.captures as int;
    let p1 = p0.take(n);
    let lens1 = lens0.take(m);
    let p2 = p1.push(field);
    let lens2 = lens1.push(length);
    assert(choice_ok(pat, fact, sources, needs, before[last], p0, lens0));
    assert(p2.take(n) =~= p1);
    assert(lens2.take(m) =~= lens1);
    assert(lens2[m] == length);
    assert forall|k: int| 0 <= k < outer.len() implies #[trigger] outer[k] == before[k]
        && outer[k].placed < n && outer[k].captures < m by {
        assert(before[k].placed < before[last].placed);
    }
    assert(choices_ok(pat, fact, sources, needs, outer, p0, lens0));
    lemma_choices_carry(pat, fact, sources, needs, outer, p0, lens0, p2, lens2, n, m);
    assert(choice_ok(pat, fact, sources, needs, choice, p2, lens2));
    assert forall|k: int| 0 <= k < choices.len() implies (#[trigger] choices[k]) == if k < last {
        outer[k]
    } else {
        choice
    } by {}
    assert forall|j: int, k: int| 0 <= j < k < choices.len() implies (#[trigger] choices[j]).placed
        < (#[trigger] choices[k]).placed && choices[j].captures < choices[k].captures by {
        assert(before[j].placed < before[k].placed);
        assert(before[j].captures < before[k].captures);
    }
    assert forall|x: Seq<usize>| #[trigger]
        remaining(choices, lens2, true, x) == remaining(before, lens0, false, x) by {
        if has_prefix(x, lens2) {
            assert(x.take(m) =~= x.take(m + 1).take(m));
            assert(x[m] == x.take(m + 1)[m]);
            assert(under(before[last], lens0, x));
        } else if remaining(choices, lens2, true, x) {
            let k = choose|k: int| 0 <= k < choices.len() && under(#[trigger] choices[k], lens2, x);
            if k < last {
                assert(under(outer[k], lens2, x));
                assert(remaining(outer, lens2, false, x));
                assert(remaining(outer, lens0, false, x));
                let k = choose|k: int| 0 <= k < outer.len() && under(#[trigger] outer[k], lens0, x);
                assert(under(before[k], lens0, x));
            } else {
                assert(under(before[last], lens0, x));
            }
        }
        if remaining(before, lens0, false, x) {
            let k = choose|k: int| 0 <= k < before.len() && under(#[trigger] before[k], lens0, x);
            if k < last {
                assert(under(outer[k], lens0, x));
                assert(remaining(outer, lens0, false, x));
                assert(remaining(outer, lens2, false, x));
                let k = choose|k: int| 0 <= k < outer.len() && under(#[trigger] outer[k], lens2, x);
                assert(under(choices[k], lens2, x));
            } else if x[m] == length {
                assert(x.take(m + 1) =~= x.take(m).push(length));
                assert(has_prefix(x, lens2));
            } else {
                assert(under(choices[last], lens2, x));
            }
        }
    }
}

/// `lens` comes before everything behind the choices.
proof fn lemma_choices_follow<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    choices: Seq<CaptureChoice>,
    p: Seq<LVal>,
    lens: Seq<usize>,
    x: Seq<usize>,
)
    requires
        choices_ok(pat, fact, sources, needs, choices, p, lens),
        forall|k: int| 0 <= k < choices.len() ==> (#[trigger] choices[k]).captures < lens.len(),
        remaining(choices, lens, false, x),
    ensures
        lex_gt(lens, x),
{
    let k = choose|k: int| 0 <= k < choices.len() && under(#[trigger] choices[k], lens, x);
    let n = choices[k].captures as int;
    assert(lens.take(n).len() == n);
    assert(lex_at(lens, x, n));
}

/// `rank` decreases with every length that the search tries, whatever choices it
/// adds behind it: those count as the lower digits of a number.
pub open spec fn digit(n: nat) -> nat
    decreases n,
{
    if n == 0 {
        1
    } else {
        (usize::MAX as nat + 1) * digit((n - 1) as nat)
    }
}

pub open spec fn rank(choices: Seq<CaptureChoice>, room: nat) -> nat
    decreases choices.len(),
{
    if choices.len() == 0 {
        0
    } else {
        rank(choices.drop_last(), room) + choices.last().untried as nat * digit(
            (room - choices.len()) as nat,
        )
    }
}

proof fn lemma_digit_pos(n: nat)
    ensures
        digit(n) >= 1,
    decreases n,
{
    if n > 0 {
        lemma_digit_pos((n - 1) as nat);
        assert((usize::MAX as nat + 1) * digit((n - 1) as nat) >= 1) by (nonlinear_arith)
            requires
                digit((n - 1) as nat) >= 1,
        ;
    }
}

/// One more choice adds less than the digit before it.
proof fn lemma_rank_push(choices: Seq<CaptureChoice>, choice: CaptureChoice, room: nat)
    requires
        choices.len() < room,
    ensures
        rank(choices.push(choice), room) < rank(choices, room) + digit(
            (room - choices.len()) as nat,
        ),
{
    let n = (room - choices.len()) as nat;
    let d = digit((n - 1) as nat);
    lemma_digit_pos((n - 1) as nat);
    assert(choices.push(choice).drop_last() =~= choices);
    assert(choice.untried * d < (usize::MAX + 1) * d) by (nonlinear_arith)
        requires
            choice.untried <= usize::MAX,
            d >= 1,
    ;
}

/// A shorter length takes one from the digit of its choice.
proof fn lemma_rank_try(choices: Seq<CaptureChoice>, shorter: CaptureChoice, room: nat)
    requires
        0 < choices.len() <= room,
        shorter.untried + 1 == choices.last().untried,
    ensures
        rank(choices.drop_last().push(shorter), room) + digit((room - choices.len()) as nat)
            == rank(choices, room),
{
    let d = digit((room - choices.len()) as nat);
    assert(choices.drop_last().push(shorter).drop_last() =~= choices.drop_last());
    assert((shorter.untried + 1) * d == shorter.untried * d + d) by (nonlinear_arith);
}

/// There is a field for each choice.
proof fn lemma_choices_fit<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    choices: Seq<CaptureChoice>,
    p: Seq<LVal>,
    lens: Seq<usize>,
    k: int,
)
    requires
        choices_ok(pat, fact, sources, needs, choices, p, lens),
        0 <= k < choices.len(),
    ensures
        k <= choices[k].placed < width(pat.segments@),
    decreases k,
{
    let choice = choices[k];
    let segs = pat.segments@;
    assert(choice_ok(pat, fact, sources, needs, choice, p, lens));
    lemma_fields_upto_mono(segs, choice.segment + 1, segs.len() as int);
    assert(fields_upto(segs, choice.segment + 1) == fields_upto(segs, choice.segment as int)
        + segs[choice.segment as int].fields@.len());
    if k > 0 {
        lemma_choices_fit(pat, fact, sources, needs, choices, p, lens, k - 1);
        assert(choices[k - 1].placed < choices[k].placed);
    }
}

/// Splits that remain can be described in another way, which may leave out some
/// that are no matches.
proof fn lemma_progress_narrow(
    pat: Pattern,
    fact: Fact,
    v0: Visitor,
    v: Visitor,
    choices1: Seq<CaptureChoice>,
    lens1: Seq<usize>,
    choices2: Seq<CaptureChoice>,
    lens2: Seq<usize>,
    open2: bool,
)
    requires
        progress(pat, fact, v0, v, choices1, lens1, true),
        forall|x: Seq<usize>| #[trigger]
            remaining(choices2, lens2, open2, x) ==> remaining(choices1, lens1, true, x),
        forall|x: Seq<usize>| #[trigger]
            is_match(pat, fact, x) && remaining(choices1, lens1, true, x) ==> remaining(
                choices2, lens2, open2, x,
            ),
    ensures
        progress(pat, fact, v0, v, choices2, lens2, open2),
{
}

/// A complete split that passes its tests is reported behind the matches before
/// it and before those behind the choices.
proof fn lemma_report<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    choices: Seq<CaptureChoice>,
    p: Seq<LVal>,
    lens: Seq<usize>,
    v0: Visitor,
    before: Visitor,
    after: Visitor,
)
    requires
        progress(pat, fact, v0, before, choices, lens, true),
        choices_ok(pat, fact, sources, needs, choices, p, lens),
        forall|k: int| 0 <= k < choices.len() ==> (#[trigger] choices[k]).captures < lens.len(),
        is_match(pat, fact, lens),
        forall|x: Seq<usize>| #[trigger] is_match(pat, fact, x) && has_prefix(x, lens) ==> x == lens,
        after.matches@.len() == before.matches@.len() + 1,
        forall|j: int|
            0 <= j < before.matches@.len() ==> #[trigger] after.matches@[j] == before.matches@[j],
        after.matches@[before.matches@.len() as int]@ == lens,
        after.stop_on_match == before.stop_on_match,
        after.step_budget == before.step_budget,
        after.steps@ == before.steps@,
    ensures
        reported(pat, fact, v0, after),
        !after.stop_on_match ==> progress(pat, fact, v0, after, choices, lens, false),
{
    let lo = v0.matches@.len() as int;
    let hi = before.matches@.len() as int;
    let m = after.matches@;
    assert(lens.take(lens.len() as int) =~= lens);
    assert(remaining(choices, lens, true, lens));
    assert forall|j1: int, j2: int| lo <= j1 < j2 < hi + 1 implies #[trigger] lex_gt(
        m[j1]@,
        m[j2]@,
    ) by {
        assert(m[j1] == before.matches@[j1]);
        if j2 < hi {
            assert(m[j2] == before.matches@[j2]);
        }
    }
    assert forall|j: int, x: Seq<usize>|
        lo <= j < hi + 1 && #[trigger] remaining(choices, lens, false, x) implies lex_gt(
        (#[trigger] m[j])@,
        x,
    ) by {
        if j == hi {
            lemma_choices_follow(pat, fact, sources, needs, choices, p, lens, x);
        } else {
            assert(remaining(choices, lens, true, x));
            assert(m[j] == before.matches@[j]);
        }
    }
    assert forall|x: Seq<usize>| #[trigger] is_match(pat, fact, x) implies emitted(m, lo, hi + 1, x)
        || remaining(choices, lens, false, x) by {
        if emitted(before.matches@, lo, hi, x) {
            let j = choose|j: int| lo <= j < hi && #[trigger] before.matches@[j]@ == x;
            assert(m[j]@ == x);
        } else if has_prefix(x, lens) {
            assert(m[hi]@ == x);
        }
    }
}

/// A capture that has a choice joins the list with all of its lengths.
proof fn lemma_push_choice<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    choices: Seq<CaptureChoice>,
    choice: CaptureChoice,
    p: Seq<LVal>,
    lens: Seq<usize>,
)
    requires
        choices_ok(pat, fact, sources, needs, choices, p, lens),
        forall|k: int|
            0 <= k < choices.len() ==> (#[trigger] choices[k]).captures < lens.len()
                && choices[k].placed < p.len(),
        choice_ok(pat, fact, sources, needs, choice, p, lens),
        choice.placed == p.len(),
        choice.captures == lens.len(),
        choice.untried == choice.extra + 1,
        forall|x: Seq<usize>| #[trigger]
            is_match(pat, fact, x) && has_prefix(x, lens) ==> lens.len() < x.len()
                && x[lens.len() as int] <= choice.extra,
    ensures
        ({
            let after = choices.push(choice);
            let room = width(pat.segments@);
            &&& choices_ok(pat, fact, sources, needs, after, p, lens)
            &&& rank(after, room) < rank(choices, room) + digit((room - choices.len()) as nat)
            &&& forall|x: Seq<usize>| #[trigger]
                remaining(after, lens, false, x) ==> remaining(choices, lens, true, x)
            &&& forall|x: Seq<usize>| #[trigger]
                is_match(pat, fact, x) && remaining(choices, lens, true, x) ==> remaining(
                    after, lens, false, x,
                )
        }),
{
    let after = choices.push(choice);
    let last = choices.len() as int;
    assert(lens.take(lens.len() as int) =~= lens);
    assert forall|k: int| 0 <= k < after.len() implies (#[trigger] after[k]) == if k < last {
        choices[k]
    } else {
        choice
    } by {}
    assert(choices_ok(pat, fact, sources, needs, after, p, lens));
    lemma_choices_fit(pat, fact, sources, needs, after, p, lens, last);
    lemma_rank_push(choices, choice, width(pat.segments@));
    assert forall|x: Seq<usize>| #[trigger] remaining(after, lens, false, x) implies remaining(
        choices, lens, true, x,
    ) by {
        let k = choose|k: int| 0 <= k < after.len() && under(#[trigger] after[k], lens, x);
        if k < last {
            assert(under(choices[k], lens, x));
        }
    }
    assert forall|x: Seq<usize>| #[trigger]
        is_match(pat, fact, x) && remaining(choices, lens, true, x) implies remaining(
        after, lens, false, x,
    ) by {
        if has_prefix(x, lens) {
            assert(under(after[last], lens, x));
        } else {
            let k = choose|k: int| 0 <= k < choices.len() && under(#[trigger] choices[k], lens, x);
            assert(under(after[k], lens, x));
        }
    }
}

/// The last capture of a segment goes on with the only length it can take.
proof fn lemma_only_length(
    pat: Pattern,
    fact: Fact,
    choices: Seq<CaptureChoice>,
    lens: Seq<usize>,
    length: usize,
)
    requires
        forall|x: Seq<usize>| #[trigger]
            remaining(choices, lens, false, x) == remaining(choices, lens.push(length), false, x),
        forall|x: Seq<usize>| #[trigger]
            is_match(pat, fact, x) && has_prefix(x, lens) ==> lens.len() < x.len()
                && x[lens.len() as int] == length,
    ensures
        forall|x: Seq<usize>| #[trigger]
            remaining(choices, lens.push(length), true, x) ==> remaining(choices, lens, true, x),
        forall|x: Seq<usize>| #[trigger]
            is_match(pat, fact, x) && remaining(choices, lens, true, x) ==> remaining(
                choices, lens.push(length), true, x,
            ),
{
    let lens2 = lens.push(length);
    let m = lens.len() as int;
    assert forall|x: Seq<usize>| #[trigger] remaining(choices, lens2, true, x) implies remaining(
        choices, lens, true, x,
    ) by {
        if has_prefix(x, lens2) {
            assert(x.take(m) =~= x.take(m + 1).take(m));
            assert(lens2.take(m) =~= lens);
        } else {
            assert(remaining(choices, lens2, false, x));
            assert(remaining(choices, lens, false, x));
        }
    }
    assert forall|x: Seq<usize>| #[trigger]
        is_match(pat, fact, x) && remaining(choices, lens, true, x) implies remaining(
        choices, lens2, true, x,
    ) by {
        if has_prefix(x, lens) {
            assert(x.take(m + 1) =~= x.take(m).push(length));
        } else {
            assert(remaining(choices, lens, false, x));
            assert(remaining(choices, lens2, false, x));
        }
    }
}

/// Behind the last segment, the only split that goes on is the one placed, and it
/// matches when every test passes.
proof fn lemma_at_end<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    p: Seq<LVal>,
    lens: Seq<usize>,
    s: int,
    o: int,
    e: int,
    c: int,
)
    requires
        s + 1 == pat.segments@.len(),
        source_ok(pat.segments@[s], fact, sources[s]),
        needs_ok(pat.tests@, needs),
        p.len() < usize::MAX,
        state_at(
            pat, fact, sources, needs, p, lens, s, pat.segments@[s].fields@.len() as int, o, e, c,
        ),
    ensures
        is_match(pat, fact, lens) == all_ready(pat.tests@, needs, c, true, fact_slots(fact), p),
        forall|x: Seq<usize>| #[trigger] is_match(pat, fact, x) && has_prefix(x, lens) ==> x == lens,
{
    lemma_link_end(pat, fact, lens, p, s);
    lemma_complete_check(pat.tests@, needs, fact_slots(fact), p, c);
    assert(lens + Seq::<usize>::empty() =~= lens);
    assert(project(pat, fact, lens + Seq::<usize>::empty()) == Some(p));
    assert forall|x: Seq<usize>| #[trigger]
        is_match(pat, fact, x) && has_prefix(x, lens) implies x == lens by {
        let rest = x.skip(lens.len() as int);
        assert(x =~= lens + rest);
        assert(project(pat, fact, lens + rest) is Some);
        assert(rest.len() == 0);
        assert(x =~= lens);
    }
}

/// No split goes on to a match from where a ready test fails.
proof fn lemma_dead_end<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    p: Seq<LVal>,
    lens: Seq<usize>,
    s: int,
    f: int,
    o: int,
    e: int,
    c: int,
)
    requires
        needs_ok(pat.tests@, needs),
        p.len() < usize::MAX,
        state_at(pat, fact, sources, needs, p, lens, s, f, o, e, c),
        !all_ready(pat.tests@, needs, c, false, fact_slots(fact), p),
    ensures
        forall|x: Seq<usize>| #[trigger] is_match(pat, fact, x) ==> !has_prefix(x, lens),
{
    assert forall|x: Seq<usize>| #[trigger] is_match(pat, fact, x) implies !has_prefix(x, lens) by {
        if has_prefix(x, lens) {
            let rest = x.skip(lens.len() as int);
            assert(x =~= lens + rest);
            let q = proj_state(pat.segments@, fact, s, f, o, rest).unwrap();
            assert(project(pat, fact, lens + rest) == Some(p + q));
            assert(agree(p, p + q, p.len() as int));
            lemma_prune(pat.tests@, needs, fact_slots(fact), p, c, p + q);
        }
    }
}

/// Every split that goes on from a capture gives it a length that it can take.
proof fn lemma_at_capture<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    p: Seq<LVal>,
    lens: Seq<usize>,
    s: int,
    f: int,
    o: int,
    e: int,
    c: int,
)
    requires
        state_at(pat, fact, sources, needs, p, lens, s, f, o, e, c),
        source_ok(pat.segments@[s], fact, sources[s]),
        f < pat.segments@[s].fields@.len(),
        pat.segments@[s].fields@[f] == Field::Multi,
    ensures
        forall|x: Seq<usize>| #[trigger]
            is_match(pat, fact, x) && has_prefix(x, lens) ==> {
                &&& lens.len() < x.len()
                &&& x[lens.len() as int] <= e
                &&& (multis_from(pat.segments@[s].fields@, f + 1) == 0 ==> x[lens.len() as int]
                    == e)
            },
{
    assert forall|x: Seq<usize>| #[trigger] is_match(pat, fact, x) && has_prefix(x, lens) implies {
        &&& lens.len() < x.len()
        &&& x[lens.len() as int] <= e
        &&& (multis_from(pat.segments@[s].fields@, f + 1) == 0 ==> x[lens.len() as int] == e)
    } by {
        let rest = x.skip(lens.len() as int);
        assert(x =~= lens + rest);
        lemma_capture_range(pat, fact, lens, p, s, f, o, e, rest);
        assert(x[lens.len() as int] == rest[0]);
    }
}

/// Placing a single field leads to the next position.
proof fn lemma_after_single<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    choices: Seq<CaptureChoice>,
    p: Seq<LVal>,
    lens: Seq<usize>,
    s: int,
    f: int,
    o: int,
    e: int,
    c: int,
)
    requires
        choices_ok(pat, fact, sources, needs, choices, p, lens),
        forall|k: int|
            0 <= k < choices.len() ==> (#[trigger] choices[k]).captures < lens.len()
                && choices[k].placed < p.len(),
        state_at(pat, fact, sources, needs, p, lens, s, f, o, e, c),
        source_ok(pat.segments@[s], fact, sources[s]),
        f < pat.segments@[s].fields@.len(),
        pat.segments@[s].fields@[f] == Field::Single,
    ensures
        o < sources[s].0@.len(),
        ({
            let p2 = p.push(LVal::One(sources[s].0@[o]));
            &&& state_at(pat, fact, sources, needs, p2, lens, s, f + 1, o + 1, e, c)
            &&& choices_ok(pat, fact, sources, needs, choices, p2, lens)
        }),
{
    let p2 = p.push(LVal::One(sources[s].0@[o]));
    lemma_link_single(pat, fact, lens, p, s, f, o);
    assert(p.take(p.len() as int) =~= p);
    assert(p2.take(p.len() as int) =~= p);
    assert(p2.take(c) =~= p.take(c));
    lemma_choices_carry(
        pat, fact, sources, needs, choices, p, lens, p2, lens, p.len() as int, lens.len() as int,
    );
}

/// So does the last capture of a segment, which takes what the others leave.
proof fn lemma_after_last<'a>(
    pat: Pattern,
    fact: Fact,
    sources: Seq<(&'a [Val], usize)>,
    needs: Seq<usize>,
    choices: Seq<CaptureChoice>,
    p: Seq<LVal>,
    lens: Seq<usize>,
    s: int,
    f: int,
    o: int,
    extra: usize,
)
    requires
        choices_ok(pat, fact, sources, needs, choices, p, lens),
        forall|k: int|
            0 <= k < choices.len() ==> (#[trigger] choices[k]).captures < lens.len()
                && choices[k].placed < p.len(),
        state_at(pat, fact, sources, needs, p, lens, s, f, o, extra as int, p.len() as int),
        source_ok(pat.segments@[s], fact, sources[s]),
        f < pat.segments@[s].fields@.len(),
        pat.segments@[s].fields@[f] == Field::Multi,
        multis_from(pat.segments@[s].fields@, f + 1) == 0,
    ensures
        o + extra <= sources[s].0@.len(),
        ({
            let p2 = p.push(LVal::Many(sources[s].0@.subrange(o, o + extra)));
            let lens2 = lens.push(extra);
            &&& state_at(
                pat, fact, sources, needs, p2, lens2, s, f + 1, o + extra, 0, p.len() as int,
            )
            &&& choices_ok(pat, fact, sources, needs, choices, p2, lens2)
            &&& forall|x: Seq<usize>| #[trigger]
                remaining(choices, lens2, true, x) ==> remaining(choices, lens, true, x)
            &&& forall|x: Seq<usize>| #[trigger]
                is_match(pat, fact, x) && remaining(choices, lens, true, x) ==> remaining(
                    choices, lens2, true, x,
                )
        }),
{
    let fields = pat.segments@[s].fields@;
    let p2 = p.push(LVal::Many(sources[s].0@.subrange(o, o + extra)));
    let lens2 = lens.push(extra);
    let m = lens.len() as int;
    assert(singles_from(fields, f) == singles_from(fields, f + 1));
    lemma_link_multi(pat, fact, lens, p, s, f, o, extra);
    assert(p.take(p.len() as int) =~= p);
    assert(p2.take(p.len() as int) =~= p);
    assert(lens.take(m) =~= lens);
    assert(lens2.take(m) =~= lens);
    lemma_choices_carry(
        pat, fact, sources, needs, choices, p, lens, p2, lens2, p.len() as int, m,
    );
    lemma_at_capture(pat, fact, sources, needs, p, lens, s, f, o, extra as int, p.len() as int);
    lemma_only_length(pat, fact, choices, lens, extra);
}

/// A measure is at least 1 at every valid search position.
proof fn lemma_measure_pos(segs: Seq<Segment>, s: int, f: int)
    requires
        0 <= s < segs.len(),
        0 <= f <= segs[s].fields@.len(),
    ensures
        measure(segs, s, f) >= 1,
{
    lemma_fields_upto_mono(segs, s + 1, segs.len() as int);
    assert(fields_upto(segs, s + 1) == fields_upto(segs, s) + segs[s].fields@.len());
}

// ===================================================================
// Exec: the split search
// ===================================================================

impl<'a> SplitSearch<'a> {
    // Models crates/ferric-rules-core/src/sequence.rs:727 fn place_single.
    fn place_single(&mut self, segment: usize, offset: usize)
        requires
            segment < old(self).sources@.len(),
            offset < old(self).sources@[segment as int].0@.len(),
        ensures
            final(self).same_frame(old(self)),
            final(self).choices@ == old(self).choices@,
            final(self).work@ == old(self).work@,
            final(self).split.lengths@ == old(self).split.lengths@,
            final(self).split.view_fields() == old(self).split.view_fields().push(
                LVal::One(old(self).sources@[segment as int].0@[offset as int]),
            ),
    {
        let value = &self.sources[segment].0[offset];
        self.split.fields.push(FieldRef::Single(value));
        assert(self.split.view_fields() =~= old(self).split.view_fields().push(LVal::One(*value)));
    }

    // Models crates/ferric-rules-core/src/sequence.rs:733 fn place_capture.
    fn place_capture(&mut self, segment: usize, offset: usize, length: usize)
        requires
            segment < old(self).sources@.len(),
            offset + length <= old(self).sources@[segment as int].0@.len(),
        ensures
            final(self).same_frame(old(self)),
            final(self).choices@ == old(self).choices@,
            final(self).work@ == old(self).work@,
            final(self).split.lengths@ == old(self).split.lengths@.push(length),
            final(self).split.view_fields() == old(self).split.view_fields().push(
                LVal::Many(
                    old(self).sources@[segment as int].0@.subrange(
                        offset as int,
                        offset + length,
                    ),
                ),
            ),
    {
        let source = self.sources[segment].0;
        assert(source@.len() == source.len());
        let values = slice_subrange(source, offset, offset + length);
        self.split.fields.push(FieldRef::Multi(values));
        self.split.lengths.push(length);
        assert(self.split.view_fields() =~= old(self).split.view_fields().push(LVal::Many(values@)));
    }

    // Models crates/ferric-rules-core/src/sequence.rs:645 fn next_choice. The
    // `bool` is production's `is_break()`.
    fn next_choice(
        &mut self,
        visitor: &mut Visitor,
        Ghost(v0): Ghost<Visitor>,
    ) -> (r: (bool, Option<Position>))
        requires
            old(self).wf(),
            old(self).choices_wf(),
            old(self).has_seen(v0, *old(visitor), false),
        ensures
            final(self).same_frame(old(self)),
            final(self).work@ == old(self).work@,
            reported(*old(self).plan, *old(self).split.fact, v0, *final(visitor)),
            old(visitor).steps@.len() <= final(visitor).steps@.len(),
            r.0 ==> budget_hit(*final(visitor)),
            !r.0 ==> final(self).choices_wf(),
            !r.0 ==> match r.1 {
                None => {
                    &&& final(self).choices@.len() == 0
                    &&& final(self).has_seen(v0, *final(visitor), false)
                },
                Some(position) => {
                    let room = width(old(self).segs());
                    &&& final(self).position_ok(position)
                    &&& final(self).has_seen(v0, *final(visitor), true)
                    &&& final(visitor).steps@.len() == old(visitor).steps@.len() + 1
                    &&& final(self).choices@.len() <= room
                    &&& rank(final(self).choices@, room) + digit(
                        (room - final(self).choices@.len()) as nat,
                    ) == rank(old(self).choices@, room)
                },
            },
    {
        let ghost pat = *self.plan;
        let ghost fact = *self.split.fact;
        let ghost room = width(self.segs());
        let ghost p0 = self.split.view_fields();
        let ghost lens0 = self.split.lengths@;
        while self.choices.len() > 0
            invariant
                self.same_frame(old(self)),
                self.wf(),
                self.work@ == old(self).work@,
                self.choices_wf(),
                self.has_seen(v0, *visitor, false),
                *visitor == *old(visitor),
                pat == *self.plan,
                fact == *self.split.fact,
                room == width(self.segs()),
                room == width(old(self).segs()),
                p0 == self.split.view_fields(),
                lens0 == self.split.lengths@,
                rank(self.choices@, room) == rank(old(self).choices@, room),
            decreases self.choices.len(),
        {
            let last = self.choices.len() - 1;
            let mut choice = self.choices[last];
            let ghost before = self.choices@;
            let ghost outer = before.drop_last();
            let ghost old_choice = choice;
            proof {
                assert(before.last() == choice);
                assert(outer.push(choice) =~= before);
            }
            // `choice.untried.checked_sub(1)`
            if choice.untried == 0 {
                self.choices.pop();
                proof {
                    assert(self.choices@ == outer);
                    lemma_drop_finished(
                        pat, fact, self.sources@, self.needs@, before, p0, lens0,
                    );
                    assert(0 * digit((room - before.len()) as nat) == 0);
                }
                continue;
            }
            let length = choice.untried - 1;
            choice.untried = length;
            self.choices.set(last, choice);
            self.split.fields.truncate(choice.placed);
            self.split.lengths.truncate(choice.captures);
            let ghost n = choice.placed as int;
            let ghost m = choice.captures as int;
            let ghost p1 = p0.take(n);
            let ghost lens1 = lens0.take(m);
            proof {
                assert(choice_ok(pat, fact, self.sources@, self.needs@, old_choice, p0, lens0));
                assert(self.split.view_fields() =~= p1);
                assert(self.split.lengths@ =~= lens1);
                assert(self.choices@ =~= outer.push(choice));
                lemma_choices_fit(
                    pat, fact, self.sources@, self.needs@, before, p0, lens0, last as int,
                );
                lemma_rank_try(before, choice, room);
            }
            if visitor.on_step() {
                return (true, None);
            }
            let ghost vals = self.sources@[choice.segment as int].0@;
            proof {
                assert(source_ok(
                    self.segs()[choice.segment as int],
                    fact,
                    self.sources@[choice.segment as int],
                ));
                let fields = self.segs()[choice.segment as int].fields@;
                assert(singles_from(fields, choice.field as int) == singles_from(
                    fields,
                    choice.field + 1,
                ));
                lemma_link_multi(
                    pat, fact, lens1, p1, choice.segment as int, choice.field as int,
                    choice.offset as int, length,
                );
            }
            self.place_capture(choice.segment, choice.offset, length);
            assert(choice.field < self.plan.segments[choice.segment as int].fields.len());
            let position = Position {
                segment: choice.segment,
                field: choice.field + 1,
                offset: choice.offset + length,
                extra: choice.extra - length,
                checked: choice.placed,
            };
            proof {
                let p2 = self.split.view_fields();
                let placed = LVal::Many(
                    vals.subrange(choice.offset as int, choice.offset + length),
                );
                assert(p2 == p1.push(placed));
                assert(p2.take(n) =~= p1);
                assert(p1.take(n) =~= p1);
                lemma_try_shorter(
                    pat, fact, self.sources@, self.needs@, before, choice, p0, lens0, placed,
                );
                assert(self.position_ok(position));
            }
            return (false, Some(position));
        }
        (false, None)
    }

    // Models crates/ferric-rules-core/src/sequence.rs:613 fn
    // place_up_to_choice. The result is production's `is_break()`.
    fn place_up_to_choice(
        &mut self,
        position: Position,
        visitor: &mut Visitor,
        Ghost(v0): Ghost<Visitor>,
    ) -> (broke: bool)
        requires
            old(self).wf(), old(self).choices_wf(), old(self).position_ok(position),
            old(self).has_seen(v0, *old(visitor), true),
        ensures
            final(self).same_frame(old(self)),
            final(visitor).steps@ == old(visitor).steps@,
            reported(*old(self).plan, *old(self).split.fact, v0, *final(visitor)),
            broke ==> final(visitor).stop_on_match && v0.matches@.len()
                < final(visitor).matches@.len(),
            !broke ==> final(self).choices_wf(),
            !broke ==> final(self).has_seen(v0, *final(visitor), false),
            // Work: an iteration for each field and segment that is left.
            final(self).work@ - old(self).work@ <= measure(
                old(self).segs(),
                position.segment as int,
                position.field as int,
            ),
            // At most one choice is added.
            !broke ==> ({
                let room = width(old(self).segs());
                rank(final(self).choices@, room) < rank(old(self).choices@, room) + digit(
                    (room - old(self).choices@.len()) as nat,
                )
            }),
    {
        let ghost pat = *self.plan;
        let ghost fact = *self.split.fact;
        let ghost slots = self.split.slots();
        let ghost segs = self.segs();
        let ghost sources = self.sources@;
        let ghost needs = self.needs@;
        let ghost choices = self.choices@;
        let ghost room = width(segs);
        let plan = self.plan;
        let Position { mut segment, mut field, mut offset, mut extra, mut checked } = position;
        proof {
            lemma_digit_pos((room - choices.len()) as nat);
        }
        loop
            invariant
                self.wf(),
                self.same_frame(old(self)),
                self.choices@ == choices,
                choices == old(self).choices@,
                self.choices_wf(),
                self.position_ok(Position { segment, field, offset, extra, checked }),
                self.has_seen(v0, *visitor, true),
                *visitor == *old(visitor),
                plan == self.plan,
                pat == *self.plan,
                fact == *self.split.fact,
                slots == self.split.slots(),
                segs == self.segs(),
                segs == old(self).segs(),
                pat == *old(self).plan,
                fact == *old(self).split.fact,
                sources == self.sources@,
                needs == self.needs@,
                room == width(segs),
                digit((room - choices.len()) as nat) >= 1,
                self.work@ - old(self).work@ + measure(segs, segment as int, field as int)
                    <= measure(segs, position.segment as int, position.field as int),
            decreases measure(segs, segment as int, field as int),
        {
            proof {
                lemma_measure_pos(segs, segment as int, field as int);
            }
            self.work = Ghost(self.work@ + 1);
            let fields = &plan.segments[segment].fields;
            let segment_count = plan.segments.len();
            let field_count = fields.len();
            let ghost s = segment as int;
            let ghost f = field as int;
            let ghost p = self.split.view_fields();
            let ghost lens = self.split.lengths@;
            let ghost vals = sources[s].0@;
            proof {
                assert(source_ok(segs[s], fact, sources[s]));
                assert(seg_values(segs[s].source, fact) == Some(vals));
                assert(fields_upto(segs, s + 1) == fields_upto(segs, s) + fields@.len());
                lemma_fields_upto_mono(segs, s + 1, segs.len() as int);
                assert(p.take(p.len() as int) =~= p);
                assert(lens.take(lens.len() as int) =~= lens);
            }
            if field == field_count {
                segment += 1;
                if segment < segment_count {
                    proof {
                        lemma_link_advance(pat, fact, lens, p, s);
                        assert(source_ok(segs[segment as int], fact, sources[segment as int]));
                    }
                    field = 0;
                    offset = 0;
                    extra = self.sources[segment].1;
                    continue;
                }
                let ok = self.ready_tests_pass(checked, true);
                proof {
                    lemma_at_end(
                        pat, fact, sources, needs, p, lens, s, offset as int, extra as int,
                        checked as int,
                    );
                }
                if ok {
                    let stop = visitor.on_match(&self.split.lengths);
                    proof {
                        lemma_report(
                            pat, fact, sources, needs, choices, p, lens, v0, *old(visitor),
                            *visitor,
                        );
                    }
                    return stop;
                }
                proof {
                    lemma_progress_narrow(
                        pat, fact, v0, *visitor, choices, lens, choices, lens, false,
                    );
                }
                return false;
            }
            if fields[field] == Field::Single {
                proof {
                    lemma_after_single(
                        pat, fact, sources, needs, choices, p, lens, s, f, offset as int,
                        extra as int, checked as int,
                    );
                }
                self.place_single(segment, offset);
                field += 1;
                offset += 1;
                continue;
            }
            if !self.ready_tests_pass(checked, false) {
                proof {
                    lemma_dead_end(
                        pat, fact, sources, needs, p, lens, s, f, offset as int, extra as int,
                        checked as int,
                    );
                    lemma_progress_narrow(
                        pat, fact, v0, *visitor, choices, lens, choices, lens, false,
                    );
                }
                return false;
            }
            proof {
                lemma_checked_advance(self.tests(), needs, slots, p, checked as int);
                lemma_at_capture(
                    pat, fact, sources, needs, p, lens, s, f, offset as int, extra as int,
                    checked as int,
                );
            }
            checked = self.split.fields.len();
            if !is_last_capture(fields, field) {
                // Only a source of `usize::MAX` values would overflow this.
                assert(extra < usize::MAX);
                let choice = CaptureChoice {
                    segment, field, offset, extra,
                    untried: extra + 1,
                    placed: checked,
                    captures: self.split.lengths.len(),
                };
                self.choices.push(choice);
                proof {
                    lemma_push_choice(pat, fact, sources, needs, choices, choice, p, lens);
                    lemma_progress_narrow(
                        pat, fact, v0, *visitor, choices, lens, self.choices@, lens, false,
                    );
                }
                return false;
            }
            // The segment's last capture takes whatever the others leave.
            proof {
                lemma_after_last(
                    pat, fact, sources, needs, choices, p, lens, s, f, offset as int, extra,
                );
            }
            self.place_capture(segment, offset, extra);
            proof {
                lemma_progress_narrow(
                    pat, fact, v0, *visitor, choices, lens, choices, self.split.lengths@, true,
                );
            }
            field += 1;
            offset += extra;
            extra = 0;
        }
    }
}

// ===================================================================
// Entry points and theorems
// ===================================================================

/// A Rust slice of a type that is not zero-sized takes at most `isize::MAX`
/// bytes, so its length is below `usize::MAX`.
pub open spec fn short_sources(pat: Pattern, fact: Fact) -> bool {
    forall|k: int|
        0 <= k < pat.segments@.len() ==> match seg_values((#[trigger] pat.segments@[k]).source, fact) {
            Some(values) => values.len() < usize::MAX,
            None => true,
        }
}

// Models crates/ferric-rules-core/src/sequence.rs:296 fn search_with_prefix
// with the always-true prefix filter, i.e. sequence.rs:281 fn search. The
// result is production's `ControlFlow::is_break()` paired with a ghost
// component (erased; no production counterpart): the number of iterations of
// `place_up_to_choice`'s loop that the search ran.
pub fn search(plan: &Pattern, fact: &Fact, visitor: &mut Visitor) -> (r: (bool, Ghost<nat>))
    requires
        width(plan.segments@) < usize::MAX,
        short_sources(*plan, *fact),
    ensures
        visit_ok(*plan, *fact, *old(visitor), *final(visitor), Seq::empty(), r.0),
        // Work bound: the search runs at most (Step events + 1) * (logical
        // width + segments) loop iterations, so a caller charging a fixed
        // cost per `Step` (snapshot.rs `any_sequence_match`) bounds it.
        old(visitor).steps@.len() <= final(visitor).steps@.len(),
        r.1@ <= (final(visitor).steps@.len() - old(visitor).steps@.len() + 1) * (width(
            plan.segments@,
        ) + plan.segments@.len()),
{
    let ghost v0 = *visitor;
    let mut sources: Vec<(&[Val], usize)> = Vec::new();
    let mut k: usize = 0;
    while k < plan.segments.len()
        invariant
            0 <= k <= plan.segments@.len(),
            sources@.len() == k,
            forall|k0: int|
                0 <= k0 < k ==> #[trigger] source_ok(plan.segments@[k0], *fact, sources@[k0]),
            short_sources(*plan, *fact),
            forall|k0: int| 0 <= k0 < k ==> (#[trigger] sources@[k0]).0@.len() < usize::MAX,
            *visitor == v0,
        decreases plan.segments@.len() - k,
    {
        let segment = &plan.segments[k];
        let values = match segment_values(&segment.source, fact) {
            Some(values) => values,
            None => {
                proof {
                    assert forall|rest: Seq<usize>| #[trigger]
                        is_match(*plan, *fact, Seq::<usize>::empty() + rest) implies emitted(
                        visitor.matches@,
                        v0.matches@.len() as int,
                        v0.matches@.len() as int,
                        Seq::<usize>::empty() + rest,
                    ) by {
                        lemma_bad_segment(plan.segments@, *fact, 0, k as int, Seq::<usize>::empty() + rest);
                    }
                }
                return (false, Ghost(0));
            },
        };
        let extra = match segment_extra(&segment.fields, values) {
            Some(extra) => extra,
            None => {
                proof {
                    assert forall|rest: Seq<usize>| #[trigger]
                        is_match(*plan, *fact, Seq::<usize>::empty() + rest) implies emitted(
                        visitor.matches@,
                        v0.matches@.len() as int,
                        v0.matches@.len() as int,
                        Seq::<usize>::empty() + rest,
                    ) by {
                        lemma_bad_segment(plan.segments@, *fact, 0, k as int, Seq::<usize>::empty() + rest);
                    }
                }
                return (false, Ghost(0));
            },
        };
        assert(seg_values(plan.segments@[k as int].source, *fact) == Some(values@));
        sources.push((values, extra));
        k += 1;
    }
    if sources.len() == 0 {
        return (false, Ghost(0));
    }
    let extra = sources[0].1;
    let mut needs: Vec<usize> = Vec::new();
    let mut i: usize = 0;
    while i < plan.tests.len()
        invariant
            0 <= i <= plan.tests@.len(),
            needs@.len() == i,
            forall|i0: int|
                0 <= i0 < i ==> #[trigger] needs@[i0] == sat(extent(plan.tests@[i0])),
        decreases plan.tests@.len() - i,
    {
        needs.push(test_extent(&plan.tests[i]));
        i += 1;
    }
    let mut search = SplitSearch {
        plan,
        sources,
        needs,
        split: SplitView { fact, fields: Vec::new(), lengths: Vec::new() },
        choices: Vec::new(),
        work: Ghost(0),
    };
    let first = Position { segment: 0, field: 0, offset: 0, extra, checked: 0 };
    let ghost none = Seq::<usize>::empty();
    let ghost room = width(plan.segments@);
    let ghost total = measure(plan.segments@, 0, 0);
    proof {
        lemma_link_start(*plan, *fact);
        assert(search.split.view_fields() =~= Seq::<LVal>::empty());
        assert(search.split.lengths@ =~= none);
        assert(source_ok(plan.segments@[0], *fact, search.sources@[0]));
        assert forall|i0: int|
            0 <= i0 < search.tests().len() && search.needs@[i0] <= 0 implies #[trigger] eval(
            search.tests()[i0],
            search.split.slots(),
            search.split.view_fields().take(0),
        ) by {
            assert(search.needs@[i0] == sat(extent(search.tests()[i0])));
        }
        assert(fields_upto(plan.segments@, 0) == 0);
        assert(total == width(plan.segments@) + plan.segments@.len());
        assert(search.position_ok(first));
        assert forall|x: Seq<usize>| #[trigger] is_match(*plan, *fact, x) implies remaining(
            search.choices@, none, true, x,
        ) by {
            assert(x.take(0) =~= none);
        }
        assert(search.has_seen(v0, *visitor, true));
        assert(0 <= 0 * total) by (nonlinear_arith);
    }
    let mut next = Some(first);
    loop
        invariant
            search.wf(),
            search.choices_wf(),
            search.plan == plan,
            search.split.fact == fact,
            none == Seq::<usize>::empty(),
            room == width(plan.segments@),
            total == measure(plan.segments@, 0, 0),
            total == width(plan.segments@) + plan.segments@.len(),
            next matches Some(position) && search.position_ok(position),
            search.has_seen(v0, *visitor, true),
            search.choices@.len() <= room,
            v0 == *old(visitor),
            v0.steps@.len() <= visitor.steps@.len(),
            search.work@ <= (visitor.steps@.len() - v0.steps@.len()) * total,
        decreases
                rank(search.choices@, room) + digit((room - search.choices@.len()) as nat),
    {
        let ghost steps = visitor.steps@.len() - v0.steps@.len();
        if let Some(position) = next {
            let ghost before = search.work@;
            let broke = search.place_up_to_choice(position, visitor, Ghost(v0));
            proof {
                let (s, f) = (position.segment as int, position.field as int);
                assert(measure(plan.segments@, s, f) <= total);
                assert((steps + 1) * total == steps * total + total) by (nonlinear_arith);
                lemma_seen_is_visited(*plan, *fact, v0, *visitor);
            }
            if broke {
                return (true, Ghost(search.work@));
            }
        }
        let (broke, following) = search.next_choice(visitor, Ghost(v0));
        proof {
            lemma_seen_is_visited(*plan, *fact, v0, *visitor);
            let taken = visitor.steps@.len() - v0.steps@.len();
            assert((steps + 1) * total <= (taken + 1) * total) by (nonlinear_arith)
                requires
                    steps <= taken,
                    0 <= total,
            ;
        }
        if broke {
            return (true, Ghost(search.work@));
        }
        next = following;
        if next.is_none() {
            proof {
                assert forall|rest: Seq<usize>| #[trigger]
                    is_match(*plan, *fact, none + rest) implies emitted(
                    visitor.matches@, v0.matches@.len() as int, visitor.matches@.len() as int,
                    none + rest,
                ) by {
                    assert(!remaining(
                        search.choices@, search.split.lengths@, false, none + rest,
                    ));
                }
            }
            return (false, Ghost(search.work@));
        }
    }
}

/// What the visitor has reported is sound and in order, wherever it stops.
proof fn lemma_seen_is_visited(pat: Pattern, fact: Fact, v0: Visitor, v: Visitor)
    requires
        reported(pat, fact, v0, v),
    ensures
        sound_from(
            pat, fact, v.matches@, v0.matches@.len() as int, v.matches@.len() as int,
            Seq::empty(),
        ),
{
    assert forall|j: int|
        #![trigger v.matches@[j]]
        v0.matches@.len() <= j < v.matches@.len() implies has_prefix(
        v.matches@[j]@,
        Seq::empty(),
    ) && is_match(pat, fact, v.matches@[j]@) by {
        assert(v.matches@[j]@.take(0) =~= Seq::<usize>::empty());
    }
}

/// Every matching split, in the order the search reports them.
// Models crates/ferric-rules-core/src/sequence.rs:510 fn matches (the
// collect-everything visitor over `search`).
pub fn search_all(plan: &Pattern, fact: &Fact) -> (r: Vec<Vec<usize>>)
    requires
        width(plan.segments@) < usize::MAX,
        short_sources(*plan, *fact),
    ensures
// Soundness: every reported vector is a split that passes every test.

        forall|j: int| 0 <= j < r@.len() ==> #[trigger] is_match(*plan, *fact, r@[j]@),
        // Completeness: every split that passes every test is reported.
        forall|lens: Seq<usize>| #[trigger]
            is_match(*plan, *fact, lens) ==> exists|j: int| 0 <= j < r@.len() && r@[j]@ == lens,
        // Order: strictly descending lexicographically (CLIPS order), so no
        // split is reported twice.
        forall|j1: int, j2: int| 0 <= j1 < j2 < r@.len() ==> #[trigger] lex_gt(r@[j1]@, r@[j2]@),
{
    let mut visitor = Visitor {
        matches: Vec::new(),
        steps: Vec::new(),
        stop_on_match: false,
        step_budget: None,
    };
    let (broke, _work) = search(plan, fact, &mut visitor);
    proof {
        assert(!broke);
        assert forall|lens: Seq<usize>| #[trigger]
            is_match(*plan, *fact, lens) implies exists|j: int|
            0 <= j < visitor.matches@.len() && visitor.matches@[j]@ == lens by {
            assert(Seq::<usize>::empty() + lens =~= lens);
            assert(emitted(visitor.matches@, 0, visitor.matches@.len() as int, Seq::<usize>::empty() + lens));
        }
    }
    visitor.matches
}

// Models crates/ferric-rules-core/src/sequence.rs:492 fn admits.
pub fn admits(plan: &Pattern, fact: &Fact) -> (r: bool)
    requires
        width(plan.segments@) < usize::MAX,
        short_sources(*plan, *fact),
    ensures
        r == exists|lens: Seq<usize>| is_match(*plan, *fact, lens),
{
    let mut visitor = Visitor {
        matches: Vec::new(),
        steps: Vec::new(),
        stop_on_match: true,
        step_budget: None,
    };
    let (broke, _work) = search(plan, fact, &mut visitor);
    proof {
        if broke {
            assert(is_match(*plan, *fact, visitor.matches@[0]@));
        } else {
            assert forall|lens: Seq<usize>| !is_match(*plan, *fact, lens) by {
                assert(Seq::<usize>::empty() + lens =~= lens);
                if is_match(*plan, *fact, Seq::<usize>::empty() + lens) {
                    assert(emitted(visitor.matches@, 0, 0, Seq::<usize>::empty() + lens));
                }
            }
        }
    }
    broke
}

/// Strict lexicographic order is irreflexive, so a descending run has no
/// duplicate splits.
proof fn lemma_sorted_distinct(m: Seq<Vec<usize>>, lo: int, hi: int)
    requires
        sorted_desc(m, lo, hi),
    ensures
        forall|j1: int, j2: int| lo <= j1 < j2 < hi ==> m[j1]@ != m[j2]@,
{
    assert forall|j1: int, j2: int| lo <= j1 < j2 < hi implies m[j1]@ != m[j2]@ by {
        assert(lex_gt(m[j1]@, m[j2]@));
        let k = choose|k: int| #[trigger] lex_at(m[j1]@, m[j2]@, k);
    }
}


// ===================================================================
// Non-vacuity: the spec and the exec search accept and reject real input
// ===================================================================

/// The pattern `(row 7 $?)`: a single field that must equal 7, then a
/// capture. `admits` accepts `(row 7 8)` (the split `[1]`) and rejects
/// `(row 9 8)`, so neither the spec nor the theorems are vacuous.
fn example_admits() {
    let mut fields: Vec<Field> = Vec::new();
    fields.push(Field::Single);
    fields.push(Field::Multi);
    let mut segments: Vec<Segment> = Vec::new();
    segments.push(Segment { source: Source::Ordered, fields });
    let mut tests: Vec<Test> = Vec::new();
    tests.push(Test { slot: Slot::Ordered(0), test_type: TestType::Equal(7) });
    let pat = Pattern { segments, tests };
    let mut values: Vec<Val> = Vec::new();
    values.push(Val::Atom(7));
    values.push(Val::Atom(8));
    let fact = Fact::Ordered(values);
    let ghost segs = pat.segments@;
    let ghost fs = segs[0].fields@;
    let ghost vals = values@;
    proof {
        assert(fields_upto(segs, 0) == 0);
        assert(fields_upto(segs, 1) == 2);
        assert(width(segs) == 2);
        let lens = seq![1usize];
        assert(lens.drop_first() =~= Seq::<usize>::empty());
        assert(seg_values(segs[0].source, fact) == Some(vals));
        assert(proj_seg_from(fs, vals, 2, 2, Seq::empty()) == Some(
            (Seq::<LVal>::empty(), Seq::<usize>::empty()),
        ));
        let many = LVal::Many(vals.subrange(1, 2));
        assert(proj_seg_from(fs, vals, 1, 1, lens) == Some(
            (seq![many] + Seq::<LVal>::empty(), Seq::<usize>::empty()),
        ));
        let p = seq![LVal::One(vals[0])] + (seq![many] + Seq::<LVal>::empty());
        assert(proj_seg_from(fs, vals, 0, 0, lens) == Some((p, Seq::<usize>::empty())));
        assert(proj_segs_from(segs, fact, 1, Seq::empty()) == Some(Seq::<LVal>::empty()));
        assert(project(pat, fact, lens) == Some(p + Seq::<LVal>::empty()));
        assert((p + Seq::<LVal>::empty())[0] == LVal::One(Val::Atom(7)));
        assert(eval(pat.tests@[0], Seq::empty(), p + Seq::<LVal>::empty()));
        assert(is_match(pat, fact, lens));
    }
    assert(short_sources(pat, fact));
    let accepted = admits(&pat, &fact);
    assert(accepted);

    let mut other: Vec<Val> = Vec::new();
    other.push(Val::Atom(9));
    other.push(Val::Atom(8));
    let rejected = Fact::Ordered(other);
    let ghost others = other@;
    proof {
        assert forall|lens: Seq<usize>| !is_match(pat, rejected, lens) by {
            assert(seg_values(segs[0].source, rejected) == Some(others));
            if proj_seg_from(fs, others, 0, 0, lens) is Some {
                let tail = proj_seg_from(fs, others, 1, 1, lens).unwrap();
                assert(proj_seg_from(fs, others, 0, 0, lens).unwrap().0 == seq![
                    LVal::One(others[0]),
                ] + tail.0);
                if project(pat, rejected, lens) is Some {
                    let q = proj_segs_from(segs, rejected, 1, tail.1).unwrap();
                    let p = (seq![LVal::One(others[0])] + tail.0) + q;
                    assert(project(pat, rejected, lens) == Some(p));
                    assert(p[0] == LVal::One(Val::Atom(9)));
                    assert(!eval(pat.tests@[0], Seq::empty(), p));
                }
            }
        }
    }
    assert(short_sources(pat, rejected));
    let admitted = admits(&pat, &rejected);
    assert(!admitted);
}

} // verus!
