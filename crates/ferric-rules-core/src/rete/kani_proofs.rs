//! Kani proof harnesses for `rete` pure matching functions (see
//! docs/verification.md).
//!
//! What is proved, on the production code, against reference semantics
//! written from the documented contracts (`values_join_eq` doc, string.rs,
//! docs/compatibility.md "Predicate and return-value constraints"):
//!
//! * Index lemma: for any two scalar atoms (integers, float bit patterns,
//!   symbols, instance names, external addresses) and for two fact
//!   addresses, `values_join_eq` is `Some(key_a == key_b)` of their
//!   `AtomKey`s — the `Equal` join test passes exactly for the facts an
//!   `AtomKey` index lookup returns. Its keyless side: a `Void` or a
//!   multifield of at most one integer (which no index holds) is never
//!   join-equal to a scalar atom, in either order.
//! * `evaluate_join`, one test at a time and one copy per test type:
//!   `Equal`/`NotEqual` on scalar atoms (join equality: same type and
//!   content, cross-type values unequal), and `Compare` with each operator
//!   and any pair of offsets (the result of the CLIPS call
//!   `(op (+ field a) (+ bound b))`: integer/float promotion except for `eq`
//!   and `neq`, wrapping integer sums, every relation with NaN true except
//!   `eq`). For the `Equal` test, a missing
//!   field, an unbound or out-of-range variable, or a missing token fails;
//!   an empty list passes (the same guard for the other test types is not
//!   checked: those harnesses ran out of memory).
//! * `indexable_tests`, up to the first test that can be an error: without a
//!   plan, exactly the plain `Equal` tests in order; with a plan, exactly the
//!   `Equal` tests whose logical field has a
//!   physical selector, mapped to it, where the expected selector comes
//!   from an independent reference for `physical_selector` (so the harness
//!   also checks `physical_selector` on these plans).
//! * The capture fast path (`check_capture_join`) agrees with evaluating
//!   the test on the copied multifield for every comparison with an integer
//!   (only `neq` without an offset on the capture admits one).
//! * Corollary for the two compilations of one predicate (alpha
//!   `CompareSlot` tests, join `Compare` tests): the join comparison harnesses
//!   here and the alpha slot-comparison harnesses match the same reference,
//!   so the two forms agree for every operator. (Harnesses evaluating both
//!   forms at once ran out of memory.)
//!
//! Bounds: scalar atoms and numbers range over all payloads; the only string
//! is the empty one; multifields and captures hold at most one atom;
//! one join test per `evaluate_join` list (three per unplanned and two per
//! planned `indexable_tests` list); sequence plans of at most two ordered
//! fields or two template segments.
//!
//! Known gaps (each attempted harness ran out of memory or time in CBMC,
//! see the cost notes): `collect_candidate_facts` on a real indexed
//! `AlphaMemory` (16 facts are needed to reach the index path, and even a
//! three-fact indexed memory did not finish symbolic execution in 10
//! minutes; the candidate theorem is proved unboundedly for the model in
//! verification/verus/core_matching.rs, and its ingredients — the index
//! lemma and `indexable_tests` — are proved on production code; the alpha
//! memory's own index is not Kani-checked, see alpha::kani_proofs),
//! `Equal`/`NotEqual` join tests (through `evaluate_join`) and the capture
//! fast path for `Equal`/`NotEqual` when `Void`, multifields or strings are
//! involved, strings in the index lemma (string identity of `AtomKey` is
//! covered by alpha::kani_proofs; harnesses with symbolic strings and with
//! nine concrete string pairs ran out of memory), the index lemma for two
//! multifields (a keyless bound value makes candidate collection scan, so
//! soundness does not depend on it), multi-test lists in `evaluate_join` and
//! `evaluate_pattern` without a plan (the loop is modelled in
//! verification/verus/core_matching.rs), the soundness of sequence
//! physical selectors on real splits (proved unboundedly for the placement
//! model in the Verus file) and `evaluate_pattern`/`split_matches` with a
//! sequence plan against a naive split enumeration (both harnesses ran out
//! of memory in symbolic execution, even with two-field plans and facts).
//! Not attempted: `collect_candidate_parent_tokens` (beta-memory index) and
//! the `sequence_matches` binding extraction. Harness-built values are
//! `mem::forget`-ed instead of dropped, so drop glue is not checked.

use super::*;
use crate::comparison::{Comparison, ComparisonOp};
use crate::fact::{OrderedFact, TemplateFact, TemplateId};
use crate::sequence::{SequenceField, SequenceSegment, SequenceSource};
use crate::string::FerricString;
use crate::symbol::{InstanceName, Symbol, SymbolId};
use crate::value::{ExternalAddress, ExternalTypeId, Multifield};

// Cost notes (as in alpha::kani_proofs): harness-built values are
// `mem::forget`-ed instead of dropped, and inputs that decide the variant of
// a `Value` that production code creates and drops are case-split.

// ---------------------------------------------------------------------------
// Symbolic inputs
// ---------------------------------------------------------------------------

fn any_symbol() -> Symbol {
    if kani::any() {
        Symbol(SymbolId::Ascii(kani::any()))
    } else {
        Symbol(SymbolId::Utf8(kani::any()))
    }
}

/// A numeric value or a non-numeric atom, string or `Void`.
fn any_number_or_other() -> Value {
    match kani::any::<u8>() {
        0 => Value::Symbol(any_symbol()),
        1 => Value::Void,
        2 => Value::String(FerricString::Ascii(Box::new([]))),
        3 => Value::Float(kani::any()),
        _ => Value::Integer(kani::any()),
    }
}

/// Run `check` once per variant of an integer/float/symbol/`Void` input.
fn split_number_or_other(check: &impl Fn(Value)) {
    match kani::any::<u8>() {
        0 => check(Value::Symbol(any_symbol())),
        1 => check(Value::Void),
        2 => check(Value::Float(kani::any())),
        _ => check(Value::Integer(kani::any())),
    }
}

fn fact_id(index: u32) -> FactId {
    FactId::from(slotmap::KeyData::from_ffi(u64::from(index)))
}

fn relation() -> Symbol {
    Symbol(SymbolId::Ascii(0))
}

fn ordered_fact(fields: SmallVec<[Value; 8]>) -> Fact {
    Fact::Ordered(OrderedFact {
        relation: relation(),
        fields,
    })
}

fn template_fact(slots: Box<[Value]>) -> Fact {
    Fact::Template(TemplateFact {
        template_id: TemplateId::from(slotmap::KeyData::from_ffi(0)),
        slots,
    })
}

fn ordered1(a: Value) -> Fact {
    ordered_fact(smallvec::smallvec![a])
}

/// A binding set built directly from its vector (`BindingSet::set` is
/// verified in binding::kani_proofs; going through it here would make CBMC
/// explore the `Value` clone and drop glue in `SmallVec::resize`).
fn bindings_of(values: SmallVec<[Option<ValueRef>; 4]>) -> BindingSet {
    BindingSet {
        bindings: values,
        addresses: None,
    }
}

fn token_of(bindings: BindingSet) -> Token {
    Token {
        fact: None,
        bindings,
        parent: None,
        owner_node: NodeId(0),
    }
}

/// A token whose bindings bind `VarId(0)` to `value`.
fn token_binding(value: Value) -> Token {
    token_of(bindings_of(smallvec::smallvec![Some(ValueRef::new(value))]))
}

fn join(alpha_slot: SlotIndex, beta_var: u16, test_type: JoinTestType) -> JoinTest {
    JoinTest {
        alpha_slot,
        beta_var: VarId(beta_var),
        test_type,
    }
}

const FIRST: SlotIndex = SlotIndex::Ordered(0);

/// `evaluate_join` of one test reading field 0 of `(r field)` and `VarId(0)`
/// bound to `bound`. Inputs are forgotten afterwards.
fn join_one(field: Value, bound: Value, test_type: JoinTestType) -> bool {
    let fact = ordered1(field);
    let token = token_binding(bound);
    let result = evaluate_join(&fact, Some(&token), &[join(FIRST, 0, test_type)]);
    std::mem::forget(fact);
    std::mem::forget(token);
    result
}

// ---------------------------------------------------------------------------
// Reference semantics (from documented contracts, not the code)
// ---------------------------------------------------------------------------

/// Join equality (`values_join_eq` doc, docs/compatibility.md): values of the
/// same type compare by content — floats by bit pattern, strings by bytes,
/// multifields element-wise — values of different types are unequal, and
/// `Void` is not comparable (`None`).
fn oracle_join_eq(a: &Value, b: &Value) -> Option<bool> {
    Some(match (a, b) {
        (Value::Void, _) | (_, Value::Void) => return None,
        (Value::Multifield(a), Value::Multifield(b)) => {
            a.len() == b.len()
                && a.as_slice()
                    .iter()
                    .zip(b.as_slice())
                    .all(|(a, b)| oracle_join_eq(a, b) == Some(true))
        }
        (Value::Integer(a), Value::Integer(b)) => a == b,
        (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
        (Value::Symbol(a), Value::Symbol(b)) => a == b,
        (Value::InstanceName(a), Value::InstanceName(b)) => a.as_symbol() == b.as_symbol(),
        (Value::String(a), Value::String(b)) => a.as_bytes() == b.as_bytes(),
        (Value::ExternalAddress(a), Value::ExternalAddress(b)) => {
            a.type_id == b.type_id && a.token == b.token
        }
        (Value::FactAddress(a), Value::FactAddress(b)) => {
            a.is_dummy() == b.is_dummy()
                && a.epoch() == b.epoch()
                && a.fact_id() == b.fact_id()
                && a.timestamp() == b.timestamp()
        }
        _ => false,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cmp {
    /// `eq`
    Eq,
    /// `neq`
    Ne,
    /// `<>`
    NumericNe,
    Gt,
    Lt,
    Ge,
    Le,
}

impl Cmp {
    /// The production comparison `(op (+ field field_offset) (+ other other_offset))`.
    fn comparison(self, field_offset: i64, other_offset: i64) -> Comparison {
        let op = match self {
            Self::Eq => ComparisonOp::Equal,
            Self::Ne => ComparisonOp::NotEqual,
            Self::NumericNe => ComparisonOp::NumericNotEqual,
            Self::Gt => ComparisonOp::GreaterThan,
            Self::Lt => ComparisonOp::LessThan,
            Self::Ge => ComparisonOp::GreaterOrEqual,
            Self::Le => ComparisonOp::LessOrEqual,
        };
        Comparison::new(op, field_offset, other_offset)
    }
}

#[derive(Clone, Copy)]
enum Num {
    Int(i64),
    Float(f64),
}

fn oracle_num(value: &Value) -> Option<Num> {
    match value {
        Value::Integer(i) => Some(Num::Int(*i)),
        Value::Float(f) => Some(Num::Float(*f)),
        _ => None,
    }
}

/// Numeric comparison: integers exactly; mixed operands by converting the
/// integer to the nearest double (C/CLIPS promotion); doubles with IEEE
/// operators. CLIPS 6.30 (`prdctfun.c`) answers FALSE when the opposite
/// relation holds, so every relation with NaN is TRUE.
#[allow(clippy::cast_precision_loss, clippy::float_cmp)]
fn oracle_numeric_cmp(op: Cmp, lhs: Num, rhs: Num) -> bool {
    let (a, b) = match (lhs, rhs) {
        (Num::Int(a), Num::Int(b)) => {
            return match op {
                Cmp::Eq => a == b,
                Cmp::Ne | Cmp::NumericNe => a != b,
                Cmp::Gt => a > b,
                Cmp::Lt => a < b,
                Cmp::Ge => a >= b,
                Cmp::Le => a <= b,
            }
        }
        (Num::Int(a), Num::Float(b)) => (a as f64, b),
        (Num::Float(a), Num::Int(b)) => (a, b as f64),
        (Num::Float(a), Num::Float(b)) => (a, b),
    };
    match op {
        Cmp::Eq => a == b,
        Cmp::Ne | Cmp::NumericNe => !(a == b),
        Cmp::Gt => !(a <= b),
        Cmp::Lt => !(a >= b),
        Cmp::Ge => !(a < b),
        Cmp::Le => !(a > b),
    }
}

/// CLIPS `eq` of two numbers: the same type and the same bits.
fn oracle_same_number(lhs: Num, rhs: Num) -> bool {
    match (lhs, rhs) {
        (Num::Int(a), Num::Int(b)) => a == b,
        (Num::Float(a), Num::Float(b)) => a.to_bits() == b.to_bits(),
        _ => false,
    }
}

/// `(+ base offset)`: an integer sum wraps around `i64`; a float adds the
/// offset converted to a double.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn oracle_sum(base: Num, offset: i64) -> Num {
    match base {
        Num::Int(base) => Num::Int((i128::from(base) + i128::from(offset)) as i64),
        Num::Float(base) => Num::Float(base + offset as f64),
    }
}

/// Whether CLIPS evaluates `(op lhs rhs)` to TRUE, with an operand that has a
/// non-zero offset written `(+ operand offset)`. A sum with a non-numeric
/// operand is an error, as is a numeric function of one. `Void` is no operand,
/// and two non-numeric operands are outside this test's contract.
fn oracle_call(op: Cmp, lhs: (Option<Num>, bool, i64), rhs: (Option<Num>, bool, i64)) -> bool {
    let (lhs, lhs_void, lhs_offset) = lhs;
    let (rhs, rhs_void, rhs_offset) = rhs;
    if lhs_void || rhs_void {
        return false;
    }
    let sum = |base: Num, offset: i64| match offset {
        0 => base,
        offset => oracle_sum(base, offset),
    };
    match (lhs, rhs) {
        (Some(lhs), Some(rhs)) => {
            let (lhs, rhs) = (sum(lhs, lhs_offset), sum(rhs, rhs_offset));
            match op {
                Cmp::Eq => oracle_same_number(lhs, rhs),
                Cmp::Ne => !oracle_same_number(lhs, rhs),
                op => oracle_numeric_cmp(op, lhs, rhs),
            }
        }
        (Some(_), None) => op == Cmp::Ne && rhs_offset == 0,
        (None, Some(_)) => op == Cmp::Ne && lhs_offset == 0,
        (None, None) => false,
    }
}

// ---------------------------------------------------------------------------
// Join tests
// ---------------------------------------------------------------------------

/// A scalar atom: integer, float (any bits), symbol, instance name or
/// external address (no heap data).
fn any_scalar_atom() -> Value {
    match kani::any::<u8>() {
        0 => Value::Symbol(any_symbol()),
        1 => Value::InstanceName(InstanceName::from_symbol(any_symbol())),
        2 => Value::Float(kani::any()),
        3 => Value::ExternalAddress(ExternalAddress {
            type_id: ExternalTypeId(kani::any()),
            token: kani::any(),
        }),
        _ => Value::Integer(kani::any()),
    }
}

/// Checks the index lemma for one pair: when both values have an
/// `AtomKey`, `values_join_eq` is `Some(key_a == key_b)`; otherwise it is
/// `None` exactly when a `Void` is involved, and a multifield is involved
/// in every other keyless case. It also agrees with the reference.
fn check_index_lemma(a: &Value, b: &Value) -> Option<bool> {
    let result = values_join_eq(a, b);
    let key_a = AtomKey::from_value(a);
    let key_b = AtomKey::from_value(b);
    match (&key_a, &key_b) {
        (Some(key_a), Some(key_b)) => assert_eq!(result, Some(key_a == key_b)),
        _ => {
            let void = matches!(a, Value::Void) || matches!(b, Value::Void);
            assert_eq!(result.is_none(), void);
            assert!(void || matches!(a, Value::Multifield(_)) || matches!(b, Value::Multifield(_)));
        }
    }
    assert_eq!(result, oracle_join_eq(a, b));
    std::mem::forget((key_a, key_b));
    result
}

/// Index soundness and completeness lemma, for scalar atoms: join
/// equality holds exactly when the `AtomKey`s are equal — so an alpha-memory
/// index keyed by `AtomKey` returns a fact iff the `Equal` join test on that
/// slot passes. Integer/float twins, signed zeros, NaN payloads, symbols vs
/// instance names are all distinguished.
#[kani::proof]
#[kani::unwind(2)]
fn join_equality_is_atom_key_identity() {
    let a = any_scalar_atom();
    let b = any_scalar_atom();
    let result = check_index_lemma(&a, &b);
    kani::cover!(result == Some(true), "equal atoms");
    kani::cover!(
        matches!((&a, &b), (Value::Integer(_), Value::Float(_))),
        "integer vs float"
    );
    kani::cover!(
        matches!((&a, &b), (Value::Float(x), Value::Float(y)) if x == y && result == Some(false)),
        "numerically equal floats with different bits"
    );
    std::mem::forget((a, b));
}

/// Run `check` on a scalar atom of each variant (see `any_scalar_atom`), one
/// copy per variant so the discriminant is a constant inside `check`.
fn split_scalar_atom(check: &impl Fn(Value)) {
    match kani::any::<u8>() {
        0 => check(Value::Symbol(any_symbol())),
        1 => check(Value::InstanceName(InstanceName::from_symbol(any_symbol()))),
        2 => check(Value::Float(kani::any())),
        3 => check(Value::ExternalAddress(ExternalAddress {
            type_id: ExternalTypeId(kani::any()),
            token: kani::any(),
        })),
        _ => check(Value::Integer(kani::any())),
    }
}

/// `keyless` has no `AtomKey` (so no index holds a fact with that field
/// value), and join equality with any scalar atom, in either order, is the
/// documented `expected` (`None` for `Void`, `Some(false)` across types).
fn check_keyless_against_atoms(keyless: &Value, expected: Option<bool>) {
    assert!(AtomKey::from_value(keyless).is_none());
    split_scalar_atom(&|atom: Value| {
        assert_eq!(values_join_eq(keyless, &atom), expected);
        assert_eq!(values_join_eq(&atom, keyless), expected);
        std::mem::forget(atom);
    });
}

/// The keyless side of the index lemma: a keyless value (`Void` or a
/// multifield of at most one integer, which an `AtomKey` index never holds)
/// is never join-equal to a scalar atom, in either order, so a fact whose
/// field is keyless is rightly left out of an index lookup for a keyed
/// bound value. `Void` is incomparable (`None`), a multifield against an
/// atom is `Some(false)` (`values_join_eq` doc). One copy per keyless kind
/// and atom variant (a version with symbolic variants ran out of memory).
#[kani::proof]
#[kani::unwind(2)]
fn join_equality_keyless_against_atom_is_never_true() {
    let void: bool = kani::any();
    if void {
        check_keyless_against_atoms(&Value::Void, None);
    } else {
        let mut multifield = Multifield::new();
        let one: bool = kani::any();
        if one {
            multifield.push(Value::Integer(kani::any()));
        }
        let keyless = Value::Multifield(Box::new(multifield));
        check_keyless_against_atoms(&keyless, Some(false));
        kani::cover!(one, "a one-value multifield");
        std::mem::forget(keyless);
    }
    kani::cover!(void, "Void");
}

/// `Equal` passes iff the field and the binding are join-equal scalar atoms
/// (same type and content, floats by bits); `NotEqual` iff they are unequal
/// (including integer/float twins and symbol/instance-name twins). Scalar
/// atoms only: with `Void`, multifields or strings on either side CBMC ran
/// out of memory.
fn check_join_equality(test_type: JoinTestType, negated: bool) {
    let field = any_scalar_atom();
    let bound = any_scalar_atom();
    let expected = oracle_join_eq(&field, &bound);
    let actual = join_one(field, bound, test_type);
    assert_eq!(actual, expected == Some(!negated));
    kani::cover!(actual, "passes");
    kani::cover!(!actual, "fails");
}

/// `Equal` join test (see `check_join_equality`).
#[kani::proof]
#[kani::unwind(2)]
fn join_equal_test_matches_reference() {
    check_join_equality(JoinTestType::Equal, false);
}

/// `NotEqual` join test (see `check_join_equality`).
#[kani::proof]
#[kani::unwind(2)]
fn join_not_equal_test_matches_reference() {
    check_join_equality(JoinTestType::NotEqual, true);
}

fn is_void(value: &Value) -> bool {
    matches!(value, Value::Void)
}

/// `(op (+ field a) (+ bound b))` for one operator, checked against the
/// reference for any numeric or non-numeric operands and any offsets. One copy
/// per kind of bound value.
fn check_join_comparison(op: Cmp) {
    split_number_or_other(&|bound: Value| {
        let field = any_number_or_other();
        let (field_offset, other_offset): (i64, i64) = (kani::any(), kani::any());
        let expected = oracle_call(
            op,
            (oracle_num(&field), is_void(&field), field_offset),
            (oracle_num(&bound), is_void(&bound), other_offset),
        );
        let wraps =
            matches!(bound, Value::Integer(base) if base.checked_add(other_offset).is_none());
        let mixed = matches!(
            (&field, &bound),
            (Value::Integer(_), Value::Float(_)) | (Value::Float(_), Value::Integer(_))
        );
        let actual = join_one(
            field,
            bound,
            JoinTestType::Compare(op.comparison(field_offset, other_offset)),
        );
        assert_eq!(actual, expected);
        kani::cover!(actual && wraps, "passes with a wrapping sum");
        kani::cover!(mixed && actual == (op != Cmp::Eq), "integer/float operands");
        kani::cover!(!actual, "fails");
    });
}

/// `Compare` with `eq` (see `check_join_comparison`).
#[kani::proof]
#[kani::unwind(2)]
fn join_comparison_matches_reference_equal() {
    check_join_comparison(Cmp::Eq);
}

/// `Compare` with `neq` (see `check_join_comparison`).
#[kani::proof]
#[kani::unwind(2)]
fn join_comparison_matches_reference_not_equal() {
    check_join_comparison(Cmp::Ne);
}

/// `Compare` with `<>` (see `check_join_comparison`).
#[kani::proof]
#[kani::unwind(2)]
fn join_comparison_matches_reference_numeric_not_equal() {
    check_join_comparison(Cmp::NumericNe);
}

/// `Compare` with `>` (see `check_join_comparison`).
#[kani::proof]
#[kani::unwind(2)]
fn join_comparison_matches_reference_greater_than() {
    check_join_comparison(Cmp::Gt);
}

/// `Compare` with `<` (see `check_join_comparison`).
#[kani::proof]
#[kani::unwind(2)]
fn join_comparison_matches_reference_less_than() {
    check_join_comparison(Cmp::Lt);
}

/// `Compare` with `>=` (see `check_join_comparison`).
#[kani::proof]
#[kani::unwind(2)]
fn join_comparison_matches_reference_greater_or_equal() {
    check_join_comparison(Cmp::Ge);
}

/// `Compare` with `<=` (see `check_join_comparison`).
#[kani::proof]
#[kani::unwind(2)]
fn join_comparison_matches_reference_less_or_equal() {
    check_join_comparison(Cmp::Le);
}

/// An `Equal` join test fails when its fact field is missing (wrong kind or
/// out of range) or its variable is unbound (never set, or beyond the
/// binding vector), and every non-empty test list fails without a token. An
/// empty test list always passes. Only `Equal` is checked: one copy per test
/// type, even six types per harness with concrete operands, ran out of
/// memory in the solver.
#[kani::proof]
#[kani::unwind(2)]
fn join_tests_require_field_and_binding() {
    let ordered: bool = kani::any();
    let fact = if ordered {
        ordered1(Value::Integer(1))
    } else {
        template_fact(Box::new([Value::Integer(1)]))
    };
    // Variable 0, variable 1 or neither bound (a vector of width 0, 1 or 2).
    let choice: u8 = kani::any_where(|choice: &u8| *choice < 3);
    let bound_var: Option<u16> = [None, Some(0), Some(1)][usize::from(choice)];
    let token = token_of(bindings_of(match choice {
        0 => SmallVec::new(),
        1 => smallvec::smallvec![Some(ValueRef::new(Value::Integer(1)))],
        _ => smallvec::smallvec![None, Some(ValueRef::new(Value::Integer(1)))],
    }));
    let index: usize = kani::any_where(|index: &usize| *index <= 1);
    let slot = if kani::any() {
        SlotIndex::Ordered(index)
    } else {
        SlotIndex::Template(index)
    };
    let var: u16 = kani::any();
    let test = join(slot, var, JoinTestType::Equal);
    let field_exists = index == 0 && (ordered == matches!(slot, SlotIndex::Ordered(_)));
    let var_bound = bound_var == Some(var);
    let actual = evaluate_join(&fact, Some(&token), std::slice::from_ref(&test));
    assert_eq!(actual, field_exists && var_bound);
    assert!(!evaluate_join(&fact, None, std::slice::from_ref(&test)));
    assert!(evaluate_join(&fact, None, &[]));
    assert!(evaluate_join(&fact, Some(&token), &[]));
    kani::cover!(actual, "passes");
    kani::cover!(
        field_exists && !var_bound && var > 1,
        "variable beyond the vector"
    );
    std::mem::forget(fact);
    std::mem::forget(token);
}

// ---------------------------------------------------------------------------
// Index selection
// ---------------------------------------------------------------------------

fn any_join_test_type() -> JoinTestType {
    let op = match kani::any::<u8>() {
        0 => return JoinTestType::Equal,
        1 => return JoinTestType::NotEqual,
        2 => Cmp::Eq,
        3 => Cmp::Ne,
        4 => Cmp::NumericNe,
        5 => Cmp::Gt,
        6 => Cmp::Lt,
        7 => Cmp::Ge,
        _ => Cmp::Le,
    };
    JoinTestType::Compare(op.comparison(kani::any(), kani::any()))
}

fn any_join_test() -> JoinTest {
    let index: usize = kani::any();
    let slot = if kani::any() {
        SlotIndex::Ordered(index)
    } else {
        SlotIndex::Template(index)
    };
    join(slot, kani::any(), any_join_test_type())
}

/// Reference for `JoinTestType::can_err`: a call is an error for operands that
/// are no numbers if it compares numbers or adds to an operand.
fn oracle_can_err(test_type: JoinTestType) -> bool {
    match test_type {
        JoinTestType::Compare(comparison) => {
            !matches!(comparison.op, ComparisonOp::Equal | ComparisonOp::NotEqual)
                || comparison.field_offset != 0
                || comparison.other_offset != 0
        }
        _ => false,
    }
}

/// Without a sequence plan, `indexable_tests` yields exactly the plain
/// `Equal` tests before the first test that can be an error, in order, as
/// (field selector, variable) pairs. Every other test kind — including a
/// `Compare` with `eq`, whose matches are not determined by `AtomKey`
/// identity — is excluded.
#[kani::proof]
#[kani::unwind(5)]
fn indexable_tests_selects_exactly_plain_equality() {
    let tests = [any_join_test(), any_join_test(), any_join_test()];
    let mut actual = indexable_tests(&tests, None);
    let mut selected = 0;
    for test in &tests {
        if oracle_can_err(test.test_type) {
            break;
        }
        if matches!(test.test_type, JoinTestType::Equal) {
            assert_eq!(actual.next(), Some((test.alpha_slot, test.beta_var)));
            selected += 1;
        }
    }
    assert_eq!(actual.next(), None);
    kani::cover!(selected == 2, "two of three selected");
    kani::cover!(selected == 0, "none selected");
}

// ---------------------------------------------------------------------------
// Sequence plans
// ---------------------------------------------------------------------------

fn any_sequence_field() -> SequenceField {
    if kani::any() {
        SequenceField::Single
    } else {
        SequenceField::Multi
    }
}

/// A single-segment ordered plan with at most two logical fields.
fn any_ordered_sequence() -> SequencePattern {
    let width: usize = kani::any_where(|width: &usize| *width <= 2);
    let fields = match width {
        0 => Vec::new(),
        1 => vec![any_sequence_field()],
        _ => vec![any_sequence_field(), any_sequence_field()],
    };
    SequencePattern {
        segments: vec![SequenceSegment {
            source: SequenceSource::Ordered,
            fields,
        }],
        tests: Vec::new(),
    }
}

/// A two-segment template plan over physical slots 0 and 1, each segment a
/// scalar slot (one single field) or a multislot (one or two fields).
fn any_template_sequence() -> SequencePattern {
    let segment = |physical: usize| {
        if kani::any() {
            SequenceSegment {
                source: SequenceSource::TemplateScalar(physical),
                fields: vec![SequenceField::Single],
            }
        } else if kani::any() {
            SequenceSegment {
                source: SequenceSource::TemplateSlot(physical),
                fields: vec![any_sequence_field()],
            }
        } else {
            SequenceSegment {
                source: SequenceSource::TemplateSlot(physical),
                fields: vec![any_sequence_field(), any_sequence_field()],
            }
        }
    };
    let first = segment(0);
    let second = segment(1);
    SequencePattern {
        segments: if kani::any() {
            vec![first, second]
        } else {
            vec![second, first]
        },
        tests: Vec::new(),
    }
}

/// Reference for `SequencePattern::physical_selector`, written from its
/// documented contract (sequence.rs: "an ordered single field before the
/// first capture, or a scalar template slot"): an ordered logical field
/// `i` of the single ordered segment keeps its selector iff fields `0..=i`
/// are all single; a template logical field maps to `Template(p)` iff it
/// is projected by a `TemplateScalar(p)` segment (fields numbered across
/// the segments in written order); anything else, including a selector of
/// the other kind, has no physical selector.
fn oracle_physical_selector(sequence: &SequencePattern, slot: SlotIndex) -> Option<SlotIndex> {
    let ordered_plan =
        sequence.segments.len() == 1 && sequence.segments[0].source == SequenceSource::Ordered;
    match slot {
        SlotIndex::Ordered(index) => {
            if !ordered_plan {
                return None;
            }
            let fields = &sequence.segments[0].fields;
            let mut position = 0;
            while position <= index {
                if position >= fields.len() || fields[position] != SequenceField::Single {
                    return None;
                }
                position += 1;
            }
            Some(slot)
        }
        SlotIndex::Template(index) => {
            let mut first = 0;
            for segment in &sequence.segments {
                let end = first + segment.fields.len();
                if first <= index && index < end {
                    return match segment.source {
                        SequenceSource::TemplateScalar(physical) => {
                            Some(SlotIndex::Template(physical))
                        }
                        _ => None,
                    };
                }
                first = end;
            }
            None
        }
    }
}

/// With a sequence plan, `indexable_tests` yields, in order, exactly the plain
/// `Equal` tests whose logical field has a physical selector (per the
/// independent `oracle_physical_selector`), paired with that physical
/// selector. Selectors of the wrong kind for the plan are never indexed.
#[kani::proof]
#[kani::unwind(5)]
fn indexable_tests_maps_sequence_fields_to_physical_selectors() {
    let ordered: bool = kani::any();
    let sequence = if ordered {
        any_ordered_sequence()
    } else {
        any_template_sequence()
    };
    let test = || {
        let index: usize = kani::any_where(|index: &usize| *index <= 3);
        let slot = if ordered == kani::any::<bool>() {
            SlotIndex::Ordered(index)
        } else {
            SlotIndex::Template(index)
        };
        let test_type = if kani::any() {
            JoinTestType::Equal
        } else {
            JoinTestType::NotEqual
        };
        join(slot, kani::any(), test_type)
    };
    let tests = [test(), test()];
    let mut actual = indexable_tests(&tests, Some(&sequence));
    let mut remapped = false;
    let mut skipped = false;
    let mut kept_ordered = false;
    let mut wrong_kind = false;
    for test in &tests {
        if test.test_type == JoinTestType::Equal {
            match oracle_physical_selector(&sequence, test.alpha_slot) {
                Some(physical) => {
                    assert_eq!(actual.next(), Some((physical, test.beta_var)));
                    remapped |= physical != test.alpha_slot;
                    kept_ordered |= ordered && test.alpha_slot != SlotIndex::Ordered(0);
                }
                None => {
                    skipped = true;
                    wrong_kind |= ordered != matches!(test.alpha_slot, SlotIndex::Ordered(_));
                }
            }
        }
    }
    assert_eq!(actual.next(), None);
    drop(actual);
    kani::cover!(
        !ordered && remapped,
        "template field remapped to its physical slot"
    );
    kani::cover!(kept_ordered, "a later ordered single field is indexed");
    kani::cover!(
        skipped && !wrong_kind,
        "an equality on a capture or shifted field is not indexed"
    );
    kani::cover!(wrong_kind, "a selector of the other kind is not indexed");
    std::mem::forget(sequence);
}

/// Build an atom from a variant tag and a payload (so the same atom can be
/// built twice without cloning a symbolic `Value`).
fn atom_from(tag: u8, payload: i8) -> Value {
    match tag {
        0 => Value::Symbol(Symbol(SymbolId::Ascii(payload as u32))),
        1 => Value::Float(f64::from(payload)),
        _ => Value::Integer(payload.into()),
    }
}

/// A capture of at most one atom (`atom_from` tag and payload) and the
/// same values copied into a multifield, as `SplitView::get` would copy it.
fn any_capture() -> ([Value; 2], usize, Value) {
    let len: usize = kani::any_where(|len: &usize| *len <= 1);
    let tags: [u8; 2] = [kani::any(), kani::any()];
    let payloads: [i8; 2] = [kani::any(), kani::any()];
    let capture = [
        atom_from(tags[0], payloads[0]),
        atom_from(tags[1], payloads[1]),
    ];
    let mut copied = Multifield::new();
    if len >= 1 {
        copied.push(atom_from(tags[0], payloads[0]));
    }
    if len == 2 {
        copied.push(atom_from(tags[1], payloads[1]));
    }
    (capture, len, Value::Multifield(Box::new(copied)))
}

/// `check_capture_join` (the in-place fast path) against
/// `evaluate_join_fields` on the copied multifield, for one test type and
/// one bound value.
fn check_capture(capture: &[Value], copied: &Value, test_type: JoinTestType, bound: Value) -> bool {
    let fast = check_capture_join(capture, &bound, test_type).passed();
    let bindings = bindings_of(smallvec::smallvec![Some(ValueRef::new(bound))]);
    let slow = evaluate_join_fields(
        |_| Some(copied),
        Some(&bindings),
        &[join(FIRST, 0, test_type)],
    );
    assert_eq!(fast, slow);
    std::mem::forget(bindings);
    fast
}

/// Both paths agree on comparing a capture with an integer. A capture is no
/// number, so only `neq` holds, and only without adding to the capture.
fn check_capture_comparison(op: Cmp) {
    let (capture, len, copied) = any_capture();
    let bound = Value::Integer(kani::any::<i8>().into());
    let (field_offset, other_offset): (i8, i8) = (kani::any(), kani::any());
    let admitted = check_capture(
        &capture[..len],
        &copied,
        JoinTestType::Compare(op.comparison(field_offset.into(), other_offset.into())),
        bound,
    );
    assert_eq!(admitted, op == Cmp::Ne && field_offset == 0);
    kani::cover!(len == 1, "one-value capture");
    kani::cover!(!admitted, "rejected");
    std::mem::forget((capture, copied));
}

/// The numeric functions never admit a capture on either path (one copy per
/// function).
#[kani::proof]
#[kani::unwind(2)]
fn capture_fast_path_rejects_numeric_functions() {
    match kani::any::<u8>() {
        0 => check_capture_comparison(Cmp::NumericNe),
        1 => check_capture_comparison(Cmp::Gt),
        2 => check_capture_comparison(Cmp::Lt),
        3 => check_capture_comparison(Cmp::Ge),
        _ => check_capture_comparison(Cmp::Le),
    }
}

/// `eq` and `neq` with offsets agree on both paths.
#[kani::proof]
#[kani::unwind(2)]
fn capture_fast_path_agrees_for_eq_and_neq() {
    if kani::any() {
        check_capture_comparison(Cmp::Eq);
    } else {
        check_capture_comparison(Cmp::Ne);
    }
}

fn any_fact_address() -> crate::value::FactAddress {
    if kani::any() {
        crate::value::FactAddress::dummy()
    } else {
        crate::value::FactAddress::new(
            fact_id(kani::any::<u8>().into()),
            kani::any::<u8>().into(),
            Timestamp::new(kani::any::<u8>().into()),
            kani::any(),
        )
    }
}

/// The index lemma for fact addresses (kept apart from
/// `join_equality_is_atom_key_identity` because the `Arc` inside makes the
/// general harness much larger): join equality of two fact addresses is
/// identity of their `AtomKey`s, which ignores the cached public index.
#[kani::proof]
#[kani::unwind(2)]
fn join_equality_of_fact_addresses_is_atom_key_identity() {
    let a = Value::FactAddress(any_fact_address());
    let b = Value::FactAddress(any_fact_address());
    let key_a = AtomKey::from_value(&a).unwrap();
    let key_b = AtomKey::from_value(&b).unwrap();
    let result = values_join_eq(&a, &b);
    assert_eq!(result, Some(key_a == key_b));
    assert_eq!(result, oracle_join_eq(&a, &b));
    let index_differs = match (&a, &b) {
        (Value::FactAddress(x), Value::FactAddress(y)) => x.public_index() != y.public_index(),
        _ => false,
    };
    kani::cover!(
        result == Some(true) && index_differs,
        "public index ignored"
    );
    kani::cover!(result == Some(false), "different addresses");
    std::mem::forget((a, b, key_a, key_b));
}
