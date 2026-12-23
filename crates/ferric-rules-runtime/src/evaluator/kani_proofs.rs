//! Kani proof harnesses for the numeric core of `evaluator`: the arithmetic
//! builtins (`+ - * / div mod abs min max`), rounding (`round ceiling
//! floor`), conversions (`integer float`, `as_numeric`, `as_float`), numeric
//! comparison (`= <> != > < >= <=`, including chains), `eq`'s value test
//! against `=`, `evenp`/`oddp`, and `is_truthy`.
//!
//! Harness target. The builtins take an `EvalContext`, which needs an
//! `Engine`, and `Engine::new` reaches `std::sys::random::linux::getrandom`
//! (a std hash map with `RandomState` inside the engine), which Kani cannot
//! model. The numeric kernel of each builtin (everything after its operands
//! are evaluated and arity-checked) is therefore a private function that the
//! builtin calls: `mod_numeric`, `abs_values`, `round_values`,
//! `ceiling_values`, `floor_values`, `to_integer_value`, `to_float_value`,
//! `integer_is_even`, `integer_is_odd`; for `+ - * / div`, which, as in
//! CLIPS, evaluate each operand only when the previous ones were accepted,
//! `add_operands`, `sub_operands`, `mul_operands` (all three through
//! `fold_arithmetic`), `div_operands` and `int_div_operands`, which take an
//! iterator of converted operands (the harnesses call them through
//! `add_values` .. `int_div_values`, defined below, which read evaluated
//! values with the builtin's own conversion); and, for `min`/`max` and the
//! comparison chains, which also evaluate lazily, one loop step:
//! `extremum_step` and `cmp_chain_link`. The harnesses call these
//! production functions and `NumericComparison::matches`, `as_numeric`,
//! `as_float`, `int_div_operand`, `is_truthy` and `Value::structural_eq`
//! directly; for `min`/`max` and the chains they restate the builtin's
//! three-line loop around the production step.
//!
//! Running. `just verify-kani ferric-rules-runtime evaluator::` runs them
//! all; by hand, one at a time: `cargo kani -p ferric-rules-runtime
//! --no-overflow-checks --harness evaluator::kani_proofs::<name> --exact`
//! (no other flags or features are needed; see "NaN generation" below for
//! `--no-overflow-checks`). Most harnesses finish within a minute; the
//! slowest take about six.
//!
//! Inputs. Unless stated otherwise every operand ranges over every `i64` and
//! every `f64` bit pattern (NaNs, infinities, signed zeros, subnormals), with
//! one to three operands. Operand types are fixed per call and every
//! INTEGER/FLOAT combination is enumerated (`nums_of_pattern`): with
//! symbolic types one two-operand query ran for over ten minutes.
//! `Domain::Sparse` (INTEGERs `a << s` with `a: i8`; FLOATs whose low 44
//! fraction bits are zero, i.e. at most 8 stored fraction bits, with any
//! sign and exponent) is used for `*`, whose exact products are intractable
//! with full payloads.
//!
//! References are written from the documentation, not from the code:
//! - `+ - *`: CLIPS 6.30 Basic Programming Guide 12.5.1 and bmathfun.c
//!   (`AdditionFunction`, `SubtractionFunction`, `MultiplicationFunction`):
//!   INTEGER arithmetic until the first FLOAT operand, which is applied to
//!   the INTEGER total converted once (`(double) ltotal OP x`); after that
//!   "the function return value and integer arguments are converted to a
//!   float", each operand on its own. `-` starts from its first operand.
//! - INTEGER overflow wraps (two's complement) in `+ - * div abs` and unary
//!   `-` (docs/compatibility.md 16.10): the one unrepresentable result,
//!   2^63 (negating, taking `abs` of, or dividing by -1 the INTEGER -2^63),
//!   is -2^63 (`spec_wrap`).
//! - `/` and `div`: CLIPS 6.30 `DivisionFunction` (with auto-float-dividend
//!   on, its default) and `DivFunction`: two or more operands; the first,
//!   converted (to FLOAT for `/`, to INTEGER for `div`), starts the
//!   quotient, and each later operand, converted the same way, divides it,
//!   with a zero check per divisor.
//! - `abs`: CLIPS 6.30 `AbsFunction` (bmathfun.c) negates its operand only
//!   when it is below zero (`< 0.0` for a FLOAT), so -0.0 and NaNs are
//!   returned unchanged.
//! - `mod round ceiling floor integer float`, the comparisons and `eq`:
//!   docs/compatibility.md 16.10 and the functions' doc comments, with the
//!   CLIPS 6.30 reference corpus (tests/clips_compat/corpus/stdlib) where
//!   cited. `mod`'s FLOAT result is the documented formula
//!   `a - trunc(a / b) * b`.
//! - FLOAT to INTEGER (`div` operands, `round`, `ceiling`, `floor`,
//!   `integer`) is checked against `spec_trunc_parts`, which decodes the
//!   IEEE-754 encoding (no float-to-integer cast, `trunc`, `ceil` or
//!   `floor`); INTEGER to FLOAT (`float`, `as_float`) against
//!   `spec_is_nearest_double` (nearest, ties to even). Elsewhere the
//!   references use IEEE `+ - * /` and C's `(double)` conversion directly,
//!   since those are the specified operations, and they read their operands
//!   back from the values passed to the kernel (`operands_of`).
//!
//! What is proved:
//! - `+`, `-` (2 operands of every type combination; 3 INTEGERs; INTEGER,
//!   INTEGER, FLOAT; 3 FLOATs) and `*` (2 sparse operands of every type
//!   combination; INTEGER, INTEGER, FLOAT on sparse operands): result type
//!   (all INTEGER stays INTEGER, any FLOAT makes FLOAT), wrapping INTEGER
//!   result, bit-exact FLOAT result (any NaN for NaN), including the
//!   conversion of the exact INTEGER prefix at the first FLOAT
//!   (`(+ 9007199254740993 1 0.5)` is 9007199254740994.0, `(* 0 -5 1.0)`
//!   is 0.0). `*` on all payloads (2 operands of every type combination;
//!   3 INTEGERs, INTEGER, INTEGER, FLOAT and 3 FLOATs): result type only.
//!   `+`/`*` with no operands give 0/1.
//! - Unary `-` and `abs`: exact for every INTEGER (-2^63 wraps to itself)
//!   and every FLOAT. `-` flips the sign bit (any NaN for NaN); `abs` flips
//!   it for a FLOAT below zero and returns any other, -0.0 and every NaN
//!   included, bit for bit.
//! - `/` (all payloads): on two operands, `DivisionByZero` exactly for an
//!   INTEGER 0, 0.0 or -0.0 divisor, otherwise a FLOAT, no panic;
//!   `(/ x 1)` and `(/ x 1.0)` return x converted to FLOAT. Exact IEEE
//!   quotients for every FLOAT dividend with each of the divisors 3, -7,
//!   9223372036854775807, 0.375, -2.5, 1.5 * 2^-999 and 1.5 * 2^999, and for
//!   every INTEGER dividend with 3, -2.5, 0.375 and 9223372036854775807 (one
//!   harness per divisor). On three operands of every type combination,
//!   `DivisionByZero` exactly when the second or the third operand is a
//!   zero, otherwise a FLOAT; exact running quotients for every FLOAT
//!   dividend with the divisors 3, -2.5 and every INTEGER dividend with 2, 5.
//! - `div` (all payloads): FLOAT operands truncate toward zero (saturating,
//!   NaN to 0); on two operands, `DivisionByZero` exactly when the converted
//!   divisor is 0 (any FLOAT in (-1, 1), NaN), otherwise an INTEGER, and
//!   converted operands (-2^63, -1) give -2^63; `(div x 1)`, `(div x 1.0)`
//!   and `(div x 1.5)` return x converted. Exact quotients for INTEGERs in
//!   the `i8` range, and for every INTEGER dividend with each of the INTEGER
//!   divisors 2, 3, -3, 10, -1, 2^63 - 1 and -2^63 and the FLOAT divisors
//!   2.5, -7.9 and 1e19 (-0.5 gives `DivisionByZero`), checked against a
//!   division-free characterization of truncating division (x = q * y + r,
//!   |r| < |y|, r zero or of x's sign). On three operands of every type
//!   combination, `DivisionByZero` exactly when the second or the third
//!   operand converts to 0, otherwise an INTEGER, no panic when a step
//!   wraps; exact running quotients for every INTEGER and FLOAT dividend
//!   with the divisor sequences (2, -3), (-7.9, 10) and (-1, -1), and for
//!   the dividend -2^63 with (-1, 2), (2, -1) and (1, -1) (a step wraps).
//! - `mod`: on two INTEGERs (all payloads) `DivisionByZero` exactly for 0,
//!   otherwise an INTEGER, -2^63 mod -1 = 0, no panic; a FLOAT zero divisor
//!   of either sign is `DivisionByZero` for any dividend; exact remainders
//!   (dividend's sign) for INTEGERs in the `i8` range and for every INTEGER
//!   dividend with each INTEGER divisor listed for `div` (same
//!   characterization, jointly with `div`'s quotient); for divisor 1 or 1.0
//!   and every dividend, the documented formula (`x - trunc(x)` for a FLOAT
//!   operand, 0 for two INTEGERs); the same formula, exactly, for every
//!   finite or NaN FLOAT dividend with the divisors 2, 3, 0.375, -2.5 and
//!   1.5 * 2^-999 (covers include values where C's `fmod` differs, e.g.
//!   `(mod 1e17 3)` is 0.0, not 1.0) and for every INTEGER dividend with
//!   -2.5; an infinite dividend gives NaN.
//! - `min`/`max`: one `extremum_step` from a selection of either type and a
//!   candidate of either type keeps exactly (type and bits) the operand the
//!   reference keeps, and the tracked `Numeric` stays that operand's; this
//!   extends to any operand count by induction over the builtin's loop, and
//!   is also run end to end for one operand and for three INTEGERs or three
//!   FLOATs. Ties keep the earlier operand (`(max 1 1.0)` is 1); mixed
//!   pairs compare as doubles, INTEGER pairs exactly; NaN never replaces a
//!   selection.
//! - `NumericComparison::matches` for all six comparisons and every pair;
//!   chains of three through `cmp_chain_link` for every type combination:
//!   `=`/`<>` compare the first operand with each later one, orderings each
//!   adjacent pair; NaN makes `=` and every ordering false and `<>` true.
//! - `eq`'s value test (`Value::structural_eq`) on numbers is
//!   type-sensitive bit equality, `=` is numeric equality with promotion,
//!   and `eq` implies `=` except on NaN.
//! - `evenp`/`oddp`: exactly the two's-complement low bit, for every
//!   INTEGER.
//! - `round` (FLOAT):`ceil(x - 0.5)` exactly in range (covers include the
//!   documented `(round 2.5)` => 2, `(round -2.5)` => -3 and
//!   `(round -0.49999999999999994)` => -1); `ceiling`/`floor` (FLOAT): exact
//!   ceiling/floor in range; all three saturate out of range and map NaN to
//!   0. On INTEGERs all three are the identity, for every INTEGER.
//! - `integer`/`float`: identity on their own type; `integer` truncates
//!   (saturating, NaN to 0); `float` rounds to the nearest double.
//! - `as_numeric`/`as_float` keep INTEGER/FLOAT payloads (`as_float` rounds
//!   INTEGERs to nearest) and reject VOID, STRING, MULTIFIELD, FACT-ADDRESS
//!   and EXTERNAL-ADDRESS with a `TypeError` naming the function, "INTEGER
//!   or FLOAT", the CLIPS type name and the span; every kernel reports a
//!   VOID operand in each position (first, second, and third for `+ - * /
//!   div`) as such a `TypeError` with its own function name.
//! - `is_truthy`: false for the interned FALSE symbol and VOID; true for the
//!   INSTANCE-NAME `[FALSE]`, the STRING "FALSE", an empty multifield, and
//!   every INTEGER and FLOAT (0, -0.0 and NaN included).
//!
//! No harness reaches a panic, arithmetic overflow or out-of-bounds access.
//! No known defect remains: the harnesses found that `div` panicked on
//! -2^63 and -1, that `abs` and unary `-` overflowed on -2^63, that mixed
//! `+ - *` converted each INTEGER on its own instead of the INTEGER prefix,
//! and that `ceiling`/`floor` changed INTEGERs beyond 2^53; those were fixed
//! (regression tests in tests/builtin_compatibility.rs and the evaluator's
//! unit tests), and the harnesses that reported them now verify. The `abs`
//! reference first cleared a FLOAT's sign bit, as the kernel did; CLIPS
//! keeps it for -0.0 and NaNs, so both now follow `AbsFunction`.
//!
//! NaN generation. Kani's default checks include CBMC's NaN check, which
//! fails on a floating-point operation that produces NaN from non-NaN
//! operands (inf - inf, inf / inf, inf * 0; for a product, CBMC 6.11 flags
//! only an infinite left operand times zero, not zero times an infinite
//! right operand, as a two-harness probe showed). CLIPS defines these results
//! (docs/compatibility.md: NaN arguments "return nan.0"; corpus
//! stdlib/403b_math_nan_propagates computes `(- (exp 1000) (exp 1000))`),
//! so they are not defects. Without `--no-overflow-checks`, the harnesses
//! whose doc comments say so report exactly those NaN checks as FAILURE (in
//! the kernel and, where it performs the same operation, in the reference);
//! every other check in them, including every assertion, is SUCCESS.
//! `--no-overflow-checks` turns off CBMC's NaN check together with its other
//! arithmetic checks, and then every harness here verifies. Rust's own
//! overflow and division assertions are compiled into the code and still
//! apply: with `i64::wrapping_add` in `add_operands` replaced by `a + b`,
//! `add_two_operands_match_clips_reference` fails with "attempt to add with
//! overflow", and with `wrapping_div` in `int_div_operands` replaced by `/`,
//! `int_div_classification_matches_reference` fails with "attempt to divide
//! with overflow".
//!
//! Gaps:
//! - Exact quotients and remainders of `/`, `div` and `mod` for a symbolic
//!   divisor beyond the cases above, and exact products of `*` beyond sparse
//!   operands: CBMC encodes each division and multiplication separately, and
//!   even two identical `i64` or `f64` divisions of symbolic operands in one
//!   harness could not be proved equal within 180 s (a 16-bit integer
//!   division within 240 s, an 8-bit-mantissa float division within 400 s,
//!   a full-payload two-operand product within 400 s); FLOAT `mod` over the
//!   three FLOAT type patterns did not finish in 20 minutes. A concrete
//!   divisor with a short mantissa makes these tractable (seconds for `/`,
//!   up to four minutes for a FLOAT `mod`), hence the
//!   `*_by_concrete_divisor*` harnesses; divisors with a full 53-bit
//!   mantissa (0.1, 1e-300, 1e300) did not finish in 420 s, even for FLOAT
//!   dividends.
//! - The builtins' operand evaluation and its order, arity checks,
//!   `clips_bool` (interning TRUE/FALSE) and the `EvalContext` plumbing; the
//!   restated `min`/`max` and chain loops are not executed from the
//!   builtins. That `+ - * / div` stop reading (and so evaluating) operands
//!   at the first error follows from the kernels returning on it, which the
//!   harnesses check only through the result (tests in
//!   tests/builtin_compatibility.rs check the evaluation itself).
//! - `min`/`max` over three operands of mixed types run end to end (all six
//!   mixed patterns in one harness exhausted memory after about 250 s: the
//!   second step overwrites a selection of symbolic type and CBMC unrolls
//!   `Value`'s recursive drop glue); covered by the one-step induction.
//! - Three operands of mixed types for `+ - *`, except INTEGER, INTEGER,
//!   FLOAT: one query over all of them did not finish in 900 s per
//!   operator; two-operand mixed combinations are covered. Exact
//!   three-operand products: three sparse INTEGERs did not finish in
//!   600 s, three sparse INTEGERs or FLOATs in 900 s.
//! - More than three operands; exact three-operand quotients of `/` and
//!   `div` beyond the listed divisor sequences; the transcendental functions
//!   and `pi`; `eq` and `neq` on non-numeric values (see ferric-rules-core
//!   value/kani_proofs.rs); `as_numeric`/`as_float` on SYMBOL and
//!   INSTANCE-NAME values (same match arm as the other non-numeric kinds; a
//!   harness interning a symbol did not finish in 20 minutes);
//!   `is_truthy` on symbols other than FALSE.
//! - Out-of-range FLOAT to INTEGER conversion is characterized (saturation,
//!   NaN to 0) against docs/compatibility.md, which states it; CLIPS's C
//!   cast is undefined there, so no CLIPS behaviour is compared.
//! - INTEGER wrapping is likewise Ferric's documented choice: CLIPS's C
//!   signed arithmetic is undefined on overflow (`LLONG_MIN / -1` traps on
//!   common hardware).
//! - NaN in the orderings: the reference follows docs/compatibility.md
//!   ("satisfies the ordering"), so `(> nan 1)` is FALSE. CLIPS 6.30's
//!   comparison functions, as recalled, reject a link by testing the negated
//!   relation (`>` fails when `a <= b`), which would make every ordering
//!   with a NaN operand TRUE; this was not checked against a CLIPS binary.

use super::*;
use std::mem::ManuallyDrop;

// ---------------------------------------------------------------------------
// Kernels of `+ - * / div` on evaluated operands
// ---------------------------------------------------------------------------

// The builtins `+ - * / div` pass their kernels (`add_operands` ..
// `int_div_operands`) an iterator that evaluates each argument when it is
// read and converts it with `as_numeric`, `as_float` or `int_div_operand`
// under the builtin's name. These entry points read already evaluated values
// with the same conversion and name instead.

fn add_values(values: &[Value], span: Option<&SourceSpan>) -> Result<Value, EvalError> {
    add_operands(values.iter().map(|value| as_numeric(value, "+", span)))
}

fn sub_values(values: &[Value], span: Option<&SourceSpan>) -> Result<Value, EvalError> {
    sub_operands(values.iter().map(|value| as_numeric(value, "-", span)))
}

fn mul_values(values: &[Value], span: Option<&SourceSpan>) -> Result<Value, EvalError> {
    mul_operands(values.iter().map(|value| as_numeric(value, "*", span)))
}

fn div_values(values: &[Value], span: Option<&SourceSpan>) -> Result<Value, EvalError> {
    div_operands(values.iter().map(|value| as_float(value, "/", span)), span)
}

fn int_div_values(values: &[Value], span: Option<&SourceSpan>) -> Result<Value, EvalError> {
    int_div_operands(
        values.iter().map(|value| int_div_operand(value, span)),
        span,
    )
}

// ---------------------------------------------------------------------------
// Abstract operands
// ---------------------------------------------------------------------------

/// An abstract numeric operand: the harnesses' own description of a CLIPS
/// INTEGER or FLOAT, independent of the evaluator's `Numeric`.
#[derive(Clone, Copy)]
enum Num {
    I(i64),
    F(f64),
}

impl Num {
    fn value(self) -> Value {
        match self {
            Num::I(i) => Value::Integer(i),
            Num::F(f) => Value::Float(f),
        }
    }

    fn numeric(self) -> Numeric {
        match self {
            Num::I(i) => Numeric::Int(i),
            Num::F(f) => Numeric::Flt(f),
        }
    }

    /// C's `(double)` conversion: an INTEGER becomes the nearest double
    /// (ties to even); a FLOAT is unchanged.
    #[allow(clippy::cast_precision_loss)]
    fn to_f64(self) -> f64 {
        match self {
            Num::I(i) => i as f64,
            Num::F(f) => f,
        }
    }

    fn is_float(self) -> bool {
        matches!(self, Num::F(_))
    }
}

/// The range of operand payloads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Domain {
    /// Every `i64` and every `f64` bit pattern.
    Full,
    /// Operands with at most 8 significant bits, used where full payloads
    /// are intractable: INTEGERs `a << s` (`a: i8`, `s < 64`: every sign and
    /// magnitude, -2^63 included) and FLOATs of every sign and exponent
    /// (zeros, subnormals, infinities and NaNs included) whose low 44
    /// fraction bits are zero.
    Sparse,
}

/// Operand `k` of a type pattern: a FLOAT if bit `k` of `mask` is set,
/// otherwise an INTEGER, with a symbolic payload from `domain`.
fn num_at(mask: u32, k: u32, domain: Domain) -> Num {
    let float = (mask >> k) & 1 == 1;
    match (float, domain) {
        (true, Domain::Full) => Num::F(kani::any()),
        (false, Domain::Full) => Num::I(kani::any()),
        (true, Domain::Sparse) => {
            let f: f64 = kani::any();
            kani::assume(f.to_bits() & ((1 << 44) - 1) == 0);
            Num::F(f)
        }
        (false, Domain::Sparse) => {
            let a: i8 = kani::any();
            let s: u32 = kani::any_where(|s| *s < 64);
            Num::I(i64::from(a) << s)
        }
    }
}

fn num_of_value(value: &Value) -> Num {
    match value {
        Value::Integer(i) => Num::I(*i),
        Value::Float(f) => Num::F(*f),
        _ => unreachable!("numeric operands only"),
    }
}

/// Builds operand arrays element by element. (Arrays built with
/// `array::from_fn`/`map` lose the constant types of their elements in
/// CBMC's symbolic execution, and every query then explores all type
/// combinations again; a two-operand `/` query did not finish in 7 minutes.)
struct Operands;

trait Pattern<const N: usize> {
    /// `N` operands typed by `mask`.
    fn nums(mask: u32, domain: Domain) -> [Num; N];
    /// The operands as evaluator values.
    fn values(nums: [Num; N]) -> [Value; N];
    /// The operands read back from the values handed to a kernel.
    fn read(values: &[Value; N]) -> [Num; N];
}

impl Pattern<1> for Operands {
    fn nums(mask: u32, domain: Domain) -> [Num; 1] {
        [num_at(mask, 0, domain)]
    }
    fn values(nums: [Num; 1]) -> [Value; 1] {
        [nums[0].value()]
    }
    fn read(values: &[Value; 1]) -> [Num; 1] {
        [num_of_value(&values[0])]
    }
}

impl Pattern<2> for Operands {
    fn nums(mask: u32, domain: Domain) -> [Num; 2] {
        [num_at(mask, 0, domain), num_at(mask, 1, domain)]
    }
    fn values(nums: [Num; 2]) -> [Value; 2] {
        [nums[0].value(), nums[1].value()]
    }
    fn read(values: &[Value; 2]) -> [Num; 2] {
        [num_of_value(&values[0]), num_of_value(&values[1])]
    }
}

impl Pattern<3> for Operands {
    fn nums(mask: u32, domain: Domain) -> [Num; 3] {
        [
            num_at(mask, 0, domain),
            num_at(mask, 1, domain),
            num_at(mask, 2, domain),
        ]
    }
    fn values(nums: [Num; 3]) -> [Value; 3] {
        [nums[0].value(), nums[1].value(), nums[2].value()]
    }
    fn read(values: &[Value; 3]) -> [Num; 3] {
        [
            num_of_value(&values[0]),
            num_of_value(&values[1]),
            num_of_value(&values[2]),
        ]
    }
}

/// `N` operands with symbolic payloads whose types are fixed by `MASK`
/// (bit `k` set: operand `k` is a FLOAT). Harnesses enumerate every mask, so
/// all type combinations are covered while each solver query sees concrete
/// types (symbolic types made a single two-operand query run for more than
/// ten minutes).
fn nums_of_pattern<const N: usize, const MASK: u32>() -> [Num; N]
where
    Operands: Pattern<N>,
{
    nums_in::<N, MASK>(Domain::Full)
}

/// As `nums_of_pattern`, with payloads from `domain`.
fn nums_in<const N: usize, const MASK: u32>(domain: Domain) -> [Num; N]
where
    Operands: Pattern<N>,
{
    <Operands as Pattern<N>>::nums(MASK, domain)
}

/// The operands as evaluator values. Kept in `ManuallyDrop` so the harnesses
/// do not explore `Value`'s drop glue (the operands are plain numbers).
fn values_of<const N: usize>(nums: [Num; N]) -> ManuallyDrop<[Value; N]>
where
    Operands: Pattern<N>,
{
    ManuallyDrop::new(<Operands as Pattern<N>>::values(nums))
}

/// The operands read back from the values handed to a kernel (the inverse
/// of `values_of`). References are evaluated on these, so that the solver
/// sees the kernel's and the reference's operands as the same terms.
fn operands_of<const N: usize>(values: &[Value; N]) -> [Num; N]
where
    Operands: Pattern<N>,
{
    <Operands as Pattern<N>>::read(values)
}

/// Floats are compared by bit pattern, except that any two NaNs are accepted
/// as equal (Rust leaves the payload of a computed NaN unspecified).
fn same_float(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

/// The documented result of a numeric builtin.
#[derive(Clone, Copy)]
enum Outcome {
    Int(i64),
    Flt(f64),
    /// A FLOAT with exactly these bits, a NaN's sign and payload included:
    /// the result of an operation that returns its operand or negates it.
    FltBits(f64),
    /// `EvalError::DivisionByZero` naming the function.
    DivZero,
}

fn check(result: &Result<Value, EvalError>, function: &str, expected: Outcome) {
    match expected {
        Outcome::Int(x) => {
            assert!(matches!(result, Ok(Value::Integer(y)) if *y == x));
        }
        Outcome::Flt(x) => {
            assert!(matches!(result, Ok(Value::Float(y)) if same_float(*y, x)));
        }
        Outcome::FltBits(x) => {
            assert!(matches!(result, Ok(Value::Float(y)) if y.to_bits() == x.to_bits()));
        }
        Outcome::DivZero => {
            assert!(matches!(
                result,
                Err(EvalError::DivisionByZero { function: f, span: None }) if f == function
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// Bit-level reference for float-to-integer rounding
// ---------------------------------------------------------------------------

const SIGN_BIT: u64 = 1 << 63;
const FRACTION_BITS: u64 = (1 << 52) - 1;
/// A magnitude standing for every finite double of at least 2^64.
const HUGE: i128 = 1 << 64;

/// The truncation toward zero of a finite double and whether a nonzero
/// fraction was discarded, computed from its IEEE-754 encoding (independently
/// of Rust's float-to-integer casts and of `trunc`/`ceil`/`floor`).
/// Magnitudes of 2^64 or more are reported as `HUGE`. `None` for NaN and
/// the infinities.
fn spec_trunc_parts(f: f64) -> Option<(i128, bool)> {
    let bits = f.to_bits();
    let negative = bits & SIGN_BIT != 0;
    let biased = (bits >> 52) & 0x7ff;
    let fraction = bits & FRACTION_BITS;
    if biased == 0x7ff {
        return None;
    }
    // value = mantissa * 2^exponent
    let (mantissa, exponent): (u64, i64) = if biased == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1 << 52), i64::try_from(biased).unwrap() - 1075)
    };
    let (magnitude, inexact) = if exponent >= 0 {
        // A normal mantissa is at least 2^52, so beyond 2^11 the value is at
        // least 2^64.
        if exponent > 11 {
            (HUGE, false)
        } else {
            (i128::from(mantissa) << exponent, false)
        }
    } else {
        let shift = u32::try_from(-exponent).unwrap();
        if shift >= 64 {
            (0, mantissa != 0)
        } else {
            (
                i128::from(mantissa >> shift),
                mantissa & ((1u64 << shift) - 1) != 0,
            )
        }
    };
    Some((if negative { -magnitude } else { magnitude }, inexact))
}

/// Saturate an exact integer to the INTEGER range.
fn saturate(x: i128) -> i64 {
    if x > i128::from(i64::MAX) {
        i64::MAX
    } else if x < i128::from(i64::MIN) {
        i64::MIN
    } else {
        i64::try_from(x).unwrap()
    }
}

/// How a FLOAT becomes an INTEGER.
#[derive(Clone, Copy)]
enum Rounding {
    TowardZero,
    Up,
    Down,
}

/// The exact rounded integer of a finite double (`None` for NaN or an
/// infinity), saturated to the INTEGER range.
fn spec_round_exact(f: f64, mode: Rounding) -> Option<i128> {
    let (t, inexact) = spec_trunc_parts(f)?;
    let negative = f.to_bits() & SIGN_BIT != 0;
    Some(match mode {
        Rounding::TowardZero => t,
        Rounding::Up => t + i128::from(inexact && !negative),
        Rounding::Down => t - i128::from(inexact && negative),
    })
}

/// FLOAT to INTEGER as Ferric performs it: the exact rounded value when it
/// is in range; otherwise saturation, and NaN gives 0. (CLIPS 6.30 uses a C
/// cast here, which is undefined outside the range; no Ferric document
/// states the out-of-range result, so this part characterizes the observed
/// behaviour.)
fn spec_float_to_integer(f: f64, mode: Rounding) -> i64 {
    if f.is_nan() {
        return 0;
    }
    match spec_round_exact(f, mode) {
        Some(x) => saturate(x),
        None if f > 0.0 => i64::MAX,
        None => i64::MIN,
    }
}

/// Whether `r` is the double nearest to `n`, ties to even, checked from the
/// encoding of `r` (independently of the integer-to-float cast).
fn spec_is_nearest_double(n: i64, r: f64) -> bool {
    let Some((t, inexact)) = spec_trunc_parts(r) else {
        return false;
    };
    if inexact {
        return false;
    }
    let bits = r.to_bits();
    let biased = (bits >> 52) & 0x7ff;
    let fraction = bits & FRACTION_BITS;
    let diff = (i128::from(n) - t).abs();
    // Doubles below 2^53 in magnitude include every integer.
    if biased < 1075 + 1 {
        return diff == 0 && (n != 0 || bits == 0);
    }
    let exponent = u32::try_from(biased - 1075).unwrap();
    let spacing: i128 = 1 << exponent;
    // Below a power of two the spacing halves.
    let toward_zero = i128::from(n).abs() < t.abs();
    let gap = if fraction == 0 && toward_zero {
        spacing / 2
    } else {
        spacing
    };
    2 * diff < gap || (2 * diff == gap && bits & 1 == 0)
}

// ---------------------------------------------------------------------------
// Reference arithmetic (CLIPS 6.30 Basic Programming Guide, section 12.5.1)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArithOp {
    Add,
    Sub,
    Mul,
}

/// One step of `+`, `-` or `*` as the BPG describes mixed-mode arithmetic:
/// integer arithmetic until the first FLOAT operand; from then on "the
/// function return value and integer arguments are converted to a float".
/// INTEGER overflow wraps (two's complement); docs/compatibility.md contrasts
/// lowered join tests, which fail "instead of wrapping".
fn spec_arith_step(op: ArithOp, acc: Num, x: Num) -> Num {
    match (acc, x) {
        (Num::I(a), Num::I(b)) => Num::I(match op {
            ArithOp::Add => a.wrapping_add(b),
            ArithOp::Sub => a.wrapping_sub(b),
            ArithOp::Mul => a.wrapping_mul(b),
        }),
        _ => {
            let (a, b) = (acc.to_f64(), x.to_f64());
            Num::F(match op {
                ArithOp::Add => a + b,
                ArithOp::Sub => a - b,
                ArithOp::Mul => a * b,
            })
        }
    }
}

/// `+` and `*` start from their identities (0 and 1); `-` starts from its
/// first operand. (Unary `-` is handled separately.)
fn spec_arith(op: ArithOp, nums: &[Num]) -> Num {
    let (mut acc, rest) = match op {
        ArithOp::Add => (Num::I(0), nums),
        ArithOp::Mul => (Num::I(1), nums),
        ArithOp::Sub => (nums[0], &nums[1..]),
    };
    for &x in rest {
        acc = spec_arith_step(op, acc, x);
    }
    acc
}

fn outcome_of(n: Num) -> Outcome {
    match n {
        Num::I(i) => Outcome::Int(i),
        Num::F(f) => Outcome::Flt(f),
    }
}

/// Combine the observations of two patterns. Covers are stated over the
/// combined observations of all patterns a harness runs, because an
/// observation may be impossible for some type patterns (e.g. a NaN among
/// INTEGER operands).
fn merge<const K: usize>(a: [bool; K], b: [bool; K]) -> [bool; K] {
    std::array::from_fn(|k| a[k] || b[k])
}

/// The combined observations of several patterns (no loop over the
/// patterns, so the unwinding bound stays small).
macro_rules! observe_all {
    ($first:expr $(, $rest:expr)* $(,)?) => {{
        let seen = $first;
        $(let seen = merge(seen, $rest);)*
        seen
    }};
}

fn run_arith(op: ArithOp, values: &[Value]) -> Result<Value, EvalError> {
    match op {
        ArithOp::Add => add_values(values, None),
        ArithOp::Sub => sub_values(values, None),
        ArithOp::Mul => mul_values(values, None),
    }
}

fn arith_name(op: ArithOp) -> &'static str {
    match op {
        ArithOp::Add => "+",
        ArithOp::Sub => "-",
        ArithOp::Mul => "*",
    }
}

/// `+`, `-` or `*` on `N` operands typed by `MASK` and drawn from `domain`
/// agrees with the BPG reference: type contagion, wrapping INTEGER
/// arithmetic, and the exact FLOAT value.
///
/// Observations: [an INTEGER step overflows (and wraps) before the first
/// FLOAT, NaN result, non-NaN FLOAT result, an INTEGER of magnitude at least
/// 2^50 before the first FLOAT].
fn check_arith<const N: usize, const MASK: u32>(op: ArithOp, domain: Domain) -> [bool; 4]
where
    Operands: Pattern<N>,
{
    let nums: [Num; N] = nums_in::<N, MASK>(domain);
    let prefix = || nums.iter().take_while(|n| !n.is_float());
    let values = values_of(nums);
    let result = ManuallyDrop::new(run_arith(op, &*values));
    let expected = spec_arith(op, &operands_of(&values));
    check(&result, arith_name(op), outcome_of(expected));
    [
        integer_step_wraps(op, &nums),
        matches!(expected, Num::F(f) if f.is_nan()),
        matches!(expected, Num::F(f) if !f.is_nan()),
        prefix().any(|n| matches!(n, Num::I(i) if i.unsigned_abs() >= 1 << 50)),
    ]
}

macro_rules! arith_patterns {
    ($n:literal, $op:expr, $domain:expr, [$($mask:literal),*]) => {
        observe_all!($(check_arith::<$n, $mask>($op, $domain)),*)
    };
}

/// Whether an INTEGER step of `+`, `-` or `*` overflows (and so wraps)
/// before the first FLOAT operand.
fn integer_step_wraps(op: ArithOp, nums: &[Num]) -> bool {
    let (mut acc, rest) = match (op, nums.first()) {
        (ArithOp::Add, _) => (0i64, nums),
        (ArithOp::Mul, _) => (1i64, nums),
        (ArithOp::Sub, Some(Num::I(first))) => (*first, &nums[1..]),
        (ArithOp::Sub, _) => return false,
    };
    for n in rest {
        let Num::I(x) = *n else {
            return false;
        };
        let next = match op {
            ArithOp::Add => acc.checked_add(x),
            ArithOp::Sub => acc.checked_sub(x),
            ArithOp::Mul => acc.checked_mul(x),
        };
        match next {
            Some(value) => acc = value,
            None => return true,
        }
    }
    false
}

/// Covers for the arithmetic harnesses, over the observations of
/// `check_arith`.
fn cover_arith(seen: &[bool; 4]) {
    kani::cover!(seen[0], "an INTEGER step overflows and wraps");
    kani::cover!(seen[1], "NaN result");
    kani::cover!(seen[2], "non-NaN FLOAT result");
    kani::cover!(seen[3], "large INTEGER before the first FLOAT");
}

/// Two operands of `+`, every INTEGER/FLOAT type combination, all payloads:
/// agrees with the reference. Kani's NaN-generation check fails (inf + -inf,
/// in both the kernel and the reference); see the module doc.
#[kani::proof]
#[kani::unwind(5)]
fn add_two_operands_match_clips_reference() {
    cover_arith(&arith_patterns!(
        2,
        ArithOp::Add,
        Domain::Full,
        [0, 1, 2, 3]
    ));
}

/// As `add_two_operands_match_clips_reference`, for `-` (NaN check: inf - inf).
#[kani::proof]
#[kani::unwind(5)]
fn sub_two_operands_match_clips_reference() {
    cover_arith(&arith_patterns!(
        2,
        ArithOp::Sub,
        Domain::Full,
        [0, 1, 2, 3]
    ));
}

/// Two operands of `*`, every type combination, sparse operands (see
/// `Domain::Sparse`; with all payloads the query did not finish in 400 s):
/// agrees with the reference, including INTEGER products that wrap. Kani's
/// NaN-generation check fails (inf * 0).
#[kani::proof]
#[kani::unwind(5)]
fn mul_two_sparse_operands_match_clips_reference() {
    cover_arith(&arith_patterns!(
        2,
        ArithOp::Mul,
        Domain::Sparse,
        [0, 1, 2, 3]
    ));
}

/// Three INTEGERs or three FLOATs of `+`, all payloads: agrees with the
/// reference (wrapping INTEGER sum, FLOAT sums left to right). NaN checks
/// fail as for two operands. (With all seven type combinations other than
/// INTEGER, INTEGER, FLOAT in one harness, the query did not finish in
/// 900 s; mixed three-operand combinations are not covered.)
#[kani::proof]
#[kani::unwind(5)]
fn add_three_operands_match_clips_reference() {
    cover_arith(&arith_patterns!(3, ArithOp::Add, Domain::Full, [0, 7]));
}

/// As `add_three_operands_match_clips_reference`, for `-`.
#[kani::proof]
#[kani::unwind(5)]
fn sub_three_operands_match_clips_reference() {
    cover_arith(&arith_patterns!(3, ArithOp::Sub, Domain::Full, [0, 7]));
}

/// `*` with operands of every type and every payload yields an INTEGER
/// exactly when all operands are INTEGERs and a FLOAT otherwise, without
/// panicking (the product values are checked on sparse operands above).
/// Kani's NaN-generation check fails (inf * 0).
#[kani::proof]
#[kani::unwind(5)]
fn mul_result_types_match_clips_reference() {
    fn kind<const N: usize, const MASK: u32>() -> bool
    where
        Operands: Pattern<N>,
    {
        let nums = nums_in::<N, MASK>(Domain::Full);
        let values = values_of(nums);
        let result = ManuallyDrop::new(mul_values(&*values, None));
        if MASK == 0 {
            assert!(matches!(&*result, Ok(Value::Integer(_))));
        } else {
            assert!(matches!(&*result, Ok(Value::Float(_))));
        }
        matches!(&*result, Ok(Value::Float(f)) if f.is_nan())
    }
    let nan = kind::<2, 0>()
        | kind::<2, 1>()
        | kind::<2, 2>()
        | kind::<2, 3>()
        | kind::<3, 0>()
        | kind::<3, 4>()
        | kind::<3, 7>();
    kani::cover!(nan, "NaN product");
}

/// INTEGER, INTEGER, FLOAT operands of `+`, all payloads: agrees with the
/// reference, which accumulates the INTEGERs exactly (wrapping) and converts
/// the running total once, at the first FLOAT, as CLIPS 6.30 does. This
/// differs from converting each INTEGER on its own when the INTEGER prefix
/// is not exact as a double, e.g. `(+ 9007199254740993 1 0.5)` is
/// 9007199254740994.0 (converting each INTEGER gave 9007199254740992.0),
/// or when it wraps.
#[kani::proof]
#[kani::unwind(5)]
fn add_integer_prefix_then_float_matches_clips_reference() {
    cover_arith(&arith_patterns!(3, ArithOp::Add, Domain::Full, [4]));
}

/// As `add_integer_prefix_then_float_matches_clips_reference`, for `-`:
/// `(- 9007199254740993 1 0.5)` is 9007199254740992.0 (converting each
/// INTEGER gave 9007199254740990.0).
#[kani::proof]
#[kani::unwind(5)]
fn sub_integer_prefix_then_float_matches_clips_reference() {
    cover_arith(&arith_patterns!(3, ArithOp::Sub, Domain::Full, [4]));
}

/// As `add_integer_prefix_then_float_matches_clips_reference`, for `*`, on
/// sparse operands: an INTEGER prefix whose product wraps converts after
/// wrapping (`(* 4611686018427387904 4 1.0)` is 0.0; converting each
/// INTEGER gave 1.8446744073709552e19), and a zero INTEGER product
/// converts to 0.0 whatever the signs (`(* 0 -5 1.0)` is 0.0; converting
/// each INTEGER gave 0.0 * -5.0 = -0.0). With full payloads an inexact
/// prefix also matters: `(* 9007199254740993 3 1.0)` is
/// 27021597764222980.0 (`Engine::eval_str`; not a Kani result). Every check
/// succeeds, NaN checks included: a NaN product does occur (0 * inf), but
/// the left operand of the one FLOAT product here is the converted INTEGER
/// prefix, which is finite, and CBMC's NaN check does not flag zero times an
/// infinite right operand (see the module doc).
#[kani::proof]
#[kani::unwind(5)]
fn mul_integer_prefix_then_float_matches_clips_reference() {
    cover_arith(&arith_patterns!(3, ArithOp::Mul, Domain::Sparse, [4]));
}

/// `+` and `*` with no operands return their INTEGER identities 0 and 1
/// (the doc comments' "identity=0"/"identity=1").
#[kani::proof]
fn empty_sum_and_product_are_identities() {
    let add = ManuallyDrop::new(add_values(&[], None));
    let mul = ManuallyDrop::new(mul_values(&[], None));
    check(&add, "+", Outcome::Int(0));
    check(&mul, "*", Outcome::Int(1));
}

// ---------------------------------------------------------------------------
// Unary `-` and `abs`
// ---------------------------------------------------------------------------

/// An exact INTEGER result in [-2^63, 2^64) reduced modulo 2^64 into the
/// INTEGER range (two's-complement wrapping): results of 2^63 or more lose
/// 2^64. The only results of negation, `abs` and `div` that need this are
/// 2^63 (of -2^63), which wraps to -2^63.
fn spec_wrap(exact: i128) -> i64 {
    let wrapped = if exact > i128::from(i64::MAX) {
        exact - (1 << 64)
    } else {
        exact
    };
    i64::try_from(wrapped).unwrap()
}

/// Negation flips the sign bit of a FLOAT (including zeros and NaNs); an
/// INTEGER negates exactly, wrapping: -(-2^63) is -2^63.
fn spec_negate(n: Num) -> Outcome {
    match n {
        Num::I(i) => Outcome::Int(spec_wrap(-i128::from(i))),
        Num::F(f) => Outcome::Flt(f64::from_bits(f.to_bits() ^ SIGN_BIT)),
    }
}

/// `abs` as CLIPS 6.30's `AbsFunction` (bmathfun.c) computes it: an operand
/// below zero is negated, any other is returned unchanged. A FLOAT is below
/// zero when its sign bit is set and the rest of its encoding is a nonzero
/// magnitude no larger than infinity's; -0.0 and NaNs of either sign are
/// not, so they keep every bit, and negation flips the sign bit. An
/// INTEGER's magnitude is exact, wrapping: |-2^63| is -2^63.
fn spec_abs(n: Num) -> Outcome {
    match n {
        Num::I(i) => Outcome::Int(spec_wrap(i128::from(i).abs())),
        Num::F(f) => {
            let bits = f.to_bits();
            let magnitude = bits & !SIGN_BIT;
            let below_zero =
                bits & SIGN_BIT != 0 && magnitude != 0 && magnitude <= f64::INFINITY.to_bits();
            Outcome::FltBits(f64::from_bits(if below_zero {
                bits ^ SIGN_BIT
            } else {
                bits
            }))
        }
    }
}

type Kernel = fn(&[Value], Option<&SourceSpan>) -> Result<Value, EvalError>;

/// Observations: [negative INTEGER, the largest INTEGER, -2^63 + 1, NaN,
/// negative zero, -2^63].
fn check_unary<const MASK: u32>(kernel: Kernel, name: &str, spec: fn(Num) -> Outcome) -> [bool; 6] {
    let nums = nums_of_pattern::<1, MASK>();
    let values = values_of(nums);
    let result = ManuallyDrop::new(kernel(&*values, None));
    let [n] = operands_of(&values);
    check(&result, name, spec(n));
    [
        matches!(n, Num::I(i) if i < 0),
        matches!(n, Num::I(i64::MAX)),
        matches!(n, Num::I(i) if i == i64::MIN + 1),
        matches!(n, Num::F(f) if f.is_nan()),
        matches!(n, Num::F(f) if f.to_bits() == SIGN_BIT),
        matches!(n, Num::I(i64::MIN)),
    ]
}

fn run_unary(kernel: Kernel, name: &str, spec: fn(Num) -> Outcome) {
    let seen = observe_all!(
        check_unary::<0>(kernel, name, spec),
        check_unary::<1>(kernel, name, spec),
    );
    kani::cover!(seen[0], "negative INTEGER");
    kani::cover!(seen[1], "largest INTEGER");
    kani::cover!(seen[2], "-2^63 + 1");
    kani::cover!(seen[3], "NaN");
    kani::cover!(seen[4], "negative zero");
    kani::cover!(seen[5], "-2^63");
}

/// `abs` agrees with the reference for every INTEGER and every FLOAT bit
/// pattern: a FLOAT below zero has its sign bit flipped and any other FLOAT,
/// -0.0 and every NaN included, is returned bit for bit; an INTEGER's
/// magnitude is exact, and -2^63, the one INTEGER without a positive
/// counterpart, wraps to itself (`(abs -9223372036854775808)` panicked in
/// debug builds before `abs_values` used `wrapping_abs`).
#[kani::proof]
#[kani::unwind(7)]
fn abs_matches_reference() {
    run_unary(abs_values, "abs", spec_abs);
}

/// Unary `-` agrees with the reference for every INTEGER and every FLOAT bit
/// pattern: a FLOAT's sign bit is flipped, an INTEGER negates exactly, and
/// -2^63 wraps to itself. The path is not reachable from source: `-`
/// requires two operands at load (builtin_validation.rs `"2*n"`) and after
/// `expand$` or `funcall` (`validate_runtime_arity`).
#[kani::proof]
#[kani::unwind(7)]
fn sub_unary_matches_reference() {
    run_unary(sub_values, "-", spec_negate);
}

// ---------------------------------------------------------------------------
// `/`, `div`, `mod`
// ---------------------------------------------------------------------------
//
// The exact quotient or remainder of two symbolic operands could not be
// checked: CBMC encodes each division separately, and even two identical
// `i64` or `f64` divisions in one harness could not be proved equal within
// 180 s (nor a 16-bit integer division or an 8-bit-mantissa float division
// within 240 s). The harnesses therefore check, for all operands, how
// operands are converted and when the result is an error, an INTEGER or a
// FLOAT (`*_classification_*`); the value for a divisor of 1, which shows
// the dividend's conversion and the operand order (`*_by_one_*`); exact
// values for INTEGER operands in the `i8` range (`*_small_integers_*`); and
// exact values for every dividend with each of a set of concrete divisors
// (`*_by_concrete_divisor*`). `/` and `div` take two or more operands; the
// `*_three_operands_*` harnesses below check the running quotient.

/// `/` (CLIPS 6.30 `DivisionFunction`, with auto-float-dividend on, its
/// default): the first operand, converted to FLOAT (C's `(double)`), starts
/// the quotient; each later operand, converted to FLOAT, divides it (IEEE
/// division), and a zero divisor of either sign in any position is
/// `DivisionByZero`.
fn spec_float_div(nums: &[Num]) -> Outcome {
    let mut quotient = nums[0].to_f64();
    for divisor in &nums[1..] {
        let divisor = divisor.to_f64();
        if divisor == 0.0 {
            return Outcome::DivZero;
        }
        quotient /= divisor;
    }
    Outcome::Flt(quotient)
}

/// Like `check`, but for a FLOAT or INTEGER outcome only the result's type
/// is compared.
fn check_kind(result: &Result<Value, EvalError>, function: &str, expected: Outcome) {
    match expected {
        Outcome::Int(_) => {
            assert!(matches!(result, Ok(Value::Integer(_))));
        }
        Outcome::Flt(_) | Outcome::FltBits(_) => {
            assert!(matches!(result, Ok(Value::Float(_))));
        }
        Outcome::DivZero => check(result, function, expected),
    }
}

/// Observations: [zero divisor, nonzero divisor, negative-zero divisor].
fn check_float_div_kind<const MASK: u32>() -> [bool; 3] {
    let nums = nums_of_pattern::<2, MASK>();
    let values = values_of(nums);
    let result = ManuallyDrop::new(div_values(&*values, None));
    let [a, b] = operands_of(&values);
    let expected = spec_float_div(&[a, b]);
    check_kind(&result, "/", expected);
    [
        matches!(expected, Outcome::DivZero),
        !matches!(expected, Outcome::DivZero),
        matches!(b, Num::F(f) if f.to_bits() == SIGN_BIT),
    ]
}

/// `/` on every pair of INTEGER/FLOAT operands: `DivisionByZero` exactly when
/// the divisor is INTEGER 0, 0.0 or -0.0, and a FLOAT otherwise (NaN and
/// infinite operands included), without panicking. Kani's NaN-generation
/// check fails (inf / inf); see the module doc.
#[kani::proof]
#[kani::unwind(5)]
fn float_div_classification_matches_reference() {
    let seen = observe_all!(
        check_float_div_kind::<0>(),
        check_float_div_kind::<1>(),
        check_float_div_kind::<2>(),
        check_float_div_kind::<3>(),
    );
    kani::cover!(seen[0], "zero divisor");
    kani::cover!(seen[1], "nonzero divisor");
    kani::cover!(seen[2], "negative-zero divisor");
}

/// `(/ x 1)` and `(/ x 1.0)` return x converted to FLOAT (an INTEGER to the
/// nearest double, a FLOAT unchanged), for every INTEGER and FLOAT x: the
/// first operand is the dividend and is converted as documented.
#[kani::proof]
#[kani::unwind(3)]
fn float_div_by_one_returns_dividend() {
    fn by_one<const MASK: u32>(one: Value) -> bool {
        let [x] = nums_of_pattern::<1, MASK>();
        let values = ManuallyDrop::new([x.value(), one]);
        let result = ManuallyDrop::new(div_values(&*values, None));
        let [a, _] = operands_of(&values);
        check(&result, "/", Outcome::Flt(a.to_f64()));
        a.to_f64().is_nan()
    }
    let nan = by_one::<0>(Value::Integer(1))
        | by_one::<1>(Value::Integer(1))
        | by_one::<0>(Value::Float(1.0))
        | by_one::<1>(Value::Float(1.0));
    kani::cover!(nan, "NaN dividend");
}

/// The INTEGER an operand of `div` denotes: a FLOAT is truncated toward zero
/// (CLIPS converts with a C cast; docs/compatibility.md: `integer`
/// "truncates floats"), saturating out of range and mapping NaN to 0.
fn spec_div_operand(n: Num) -> i64 {
    match n {
        Num::I(i) => i,
        Num::F(f) => spec_float_to_integer(f, Rounding::TowardZero),
    }
}

/// `div` (CLIPS 6.30 `DivFunction`): every operand is converted
/// (`spec_div_operand`); the first starts the quotient, and each later one
/// divides it, truncating toward zero (as C's `/` does; corpus
/// stdlib/006_integer_division_signs: `(div -7 3)` is -2); a divisor that
/// converts to 0 is `DivisionByZero`. Quotients wrap like the rest of
/// INTEGER arithmetic: the one quotient that is not representable,
/// -2^63 / -1 = 2^63, is -2^63.
fn spec_int_div(nums: &[Num]) -> Outcome {
    let mut quotient = spec_div_operand(nums[0]);
    for divisor in &nums[1..] {
        let divisor = spec_div_operand(*divisor);
        if divisor == 0 {
            return Outcome::DivZero;
        }
        quotient = match quotient.checked_div(divisor) {
            Some(q) => q,
            // Only -2^63 / -1 overflows; its exact quotient is -(-2^63).
            None => spec_wrap(-i128::from(quotient)),
        };
    }
    Outcome::Int(quotient)
}

/// Whether `div` operands convert to -2^63 and -1 (exact quotient 2^63).
fn int_div_overflows(nums: [Num; 2]) -> bool {
    spec_div_operand(nums[0]) == i64::MIN && spec_div_operand(nums[1]) == -1
}

/// Observations: [zero divisor, nonzero FLOAT divisor truncating to zero,
/// INTEGER result, the quotient wraps].
fn check_int_div_kind<const MASK: u32>() -> [bool; 4] {
    let nums = nums_of_pattern::<2, MASK>();
    let values = values_of(nums);
    let [a, b] = operands_of(&values);
    let result = ManuallyDrop::new(int_div_values(&*values, None));
    let expected = spec_int_div(&[a, b]);
    let wraps = int_div_overflows([a, b]);
    if wraps {
        // The one value checked here: it needs no symbolic division.
        check(&result, "div", expected);
    } else {
        check_kind(&result, "div", expected);
    }
    [
        matches!(expected, Outcome::DivZero),
        matches!(b, Num::F(f) if f != 0.0) && spec_div_operand(b) == 0,
        matches!(expected, Outcome::Int(_)),
        wraps,
    ]
}

/// For every pair of INTEGER/FLOAT operands, `div` gives `DivisionByZero`
/// exactly when the converted divisor is 0 (including any FLOAT strictly
/// between -1 and 1, and NaN) and an INTEGER otherwise, without panicking.
/// When the converted operands are -2^63 and -1 (e.g.
/// `(div -9223372036854775808 -1)`, or `(div -1e19 -1)`, where the FLOAT
/// saturates to -2^63) the quotient wraps to -2^63; that panicked ("attempt
/// to divide with overflow", every build profile) before `div`'s kernel
/// (now `int_div_operands`) used `wrapping_div`.
#[kani::proof]
#[kani::unwind(5)]
fn int_div_classification_matches_reference() {
    let seen = observe_all!(
        check_int_div_kind::<0>(),
        check_int_div_kind::<1>(),
        check_int_div_kind::<2>(),
        check_int_div_kind::<3>(),
    );
    kani::cover!(seen[0], "zero divisor");
    kani::cover!(seen[1], "fractional FLOAT divisor truncates to zero");
    kani::cover!(seen[2], "INTEGER quotient");
    kani::cover!(seen[3], "operands converting to -2^63 and -1");
}

/// `(div x 1)`, `(div x 1.0)` and `(div x 1.5)` return x converted to an
/// INTEGER (FLOATs truncated toward zero, saturating, NaN to 0), for every
/// INTEGER and FLOAT x: the first operand is the dividend, both operands are
/// truncated, and the documented conversion is used.
#[kani::proof]
#[kani::unwind(3)]
fn int_div_by_one_returns_converted_dividend() {
    fn by_one<const MASK: u32>(one: Value) -> bool {
        let [x] = nums_of_pattern::<1, MASK>();
        let values = ManuallyDrop::new([x.value(), one]);
        let result = ManuallyDrop::new(int_div_values(&*values, None));
        let [a, _] = operands_of(&values);
        check(&result, "div", Outcome::Int(spec_div_operand(a)));
        matches!(a, Num::F(f) if f.is_nan() || f.abs() > 1.0e19)
    }
    let special = by_one::<0>(Value::Integer(1))
        | by_one::<1>(Value::Integer(1))
        | by_one::<0>(Value::Float(1.0))
        | by_one::<1>(Value::Float(1.0))
        | by_one::<1>(Value::Float(1.5));
    kani::cover!(special, "NaN or out-of-range FLOAT dividend");
}

/// `div` and `mod` on INTEGERs in the `i8` range give the exact truncated
/// quotient and the remainder with the dividend's sign (`(mod -7 3)` is -1,
/// corpus stdlib/007_modulo_signs), and `DivisionByZero` for 0.
#[kani::proof]
#[kani::unwind(5)]
fn int_div_and_mod_small_integers_match_reference() {
    let x: i8 = kani::any();
    let y: i8 = kani::any();
    let (x, y) = (i64::from(x), i64::from(y));
    let values = ManuallyDrop::new([Value::Integer(x), Value::Integer(y)]);
    let quotient = ManuallyDrop::new(int_div_values(&*values, None));
    let remainder = ManuallyDrop::new(mod_numeric(Numeric::Int(x), Numeric::Int(y), None));
    check(&quotient, "div", spec_int_div(&[Num::I(x), Num::I(y)]));
    check(&remainder, "mod", spec_mod(Num::I(x), Num::I(y)));
    kani::cover!(x == -7 && y == 3, "(div -7 3), (mod -7 3)");
    kani::cover!(y == 0, "zero divisor");
}

/// `mod` (docs/compatibility.md): a zero divisor (INTEGER 0 or a FLOAT zero
/// of either sign) is an error; two INTEGERs give the INTEGER remainder of
/// truncating division (sign of the dividend), which is 0 for -2^63 mod -1;
/// otherwise the FLOAT `a - trunc(a / b) * b` on the converted operands.
fn spec_mod(a: Num, b: Num) -> Outcome {
    let zero_divisor = match b {
        Num::I(y) => y == 0,
        Num::F(y) => y == 0.0,
    };
    if zero_divisor {
        return Outcome::DivZero;
    }
    match (a, b) {
        (Num::I(x), Num::I(y)) => Outcome::Int(match x.checked_div(y) {
            Some(q) => x - q * y,
            // Only -2^63 / -1 overflows; every integer is a multiple of -1.
            None => 0,
        }),
        _ => {
            let (x, y) = (a.to_f64(), b.to_f64());
            Outcome::Flt(x - (x / y).trunc() * y)
        }
    }
}

/// `mod` on two INTEGERs of every value: `DivisionByZero` exactly for a 0
/// divisor and otherwise an INTEGER, without panicking; -2^63 mod -1 is 0.
/// A FLOAT zero divisor of either sign (0.0, -0.0) is `DivisionByZero` for
/// every INTEGER or FLOAT dividend. (The FLOAT remainder of other operands
/// was not checkable: with all FLOAT payloads, one query over the three
/// FLOAT type patterns did not finish in 20 minutes; `mod_by_one_matches_formula`
/// covers the formula for divisor 1.)
#[kani::proof]
#[kani::unwind(5)]
fn mod_classification_matches_reference() {
    let [a, b] = nums_of_pattern::<2, 0>();
    let result = ManuallyDrop::new(mod_numeric(a.numeric(), b.numeric(), None));
    let expected = spec_mod(a, b);
    let min_by_minus_one = matches!((a, b), (Num::I(i64::MIN), Num::I(-1)));
    if min_by_minus_one {
        check(&result, "mod", expected);
    } else {
        check_kind(&result, "mod", expected);
    }
    kani::cover!(matches!(expected, Outcome::DivZero), "zero divisor");
    kani::cover!(min_by_minus_one, "-2^63 mod -1");
    kani::cover!(matches!(expected, Outcome::Int(_)), "INTEGER remainder");
    for zero in [0.0, -0.0] {
        let [x, y] = nums_of_pattern::<2, 1>();
        for dividend in [x, y] {
            let result =
                ManuallyDrop::new(mod_numeric(dividend.numeric(), Numeric::Flt(zero), None));
            check(&result, "mod", Outcome::DivZero);
        }
    }
}

/// `(mod x 1.0)` and, for a FLOAT x, `(mod x 1)` follow the documented
/// formula `a - trunc(a / b) * b` with b = 1, i.e. `x - trunc(x)` (since
/// x / 1 = x and y * 1 = y in IEEE arithmetic), for every INTEGER and FLOAT
/// x; `(mod i 1)` is 0 for every INTEGER i.
#[kani::proof]
#[kani::unwind(3)]
fn mod_by_one_matches_formula() {
    fn by_one<const MASK: u32>(one: Num) -> bool {
        let [x] = nums_of_pattern::<1, MASK>();
        let result = ManuallyDrop::new(mod_numeric(x.numeric(), one.numeric(), None));
        let expected = match (x, one) {
            (Num::I(_), Num::I(_)) => Outcome::Int(0),
            _ => {
                let f = x.to_f64();
                Outcome::Flt(f - f.trunc())
            }
        };
        check(&result, "mod", expected);
        matches!(x, Num::F(f) if f < 0.0 && f != f.trunc())
    }
    let negative_fraction = by_one::<0>(Num::I(1))
        | by_one::<1>(Num::I(1))
        | by_one::<0>(Num::F(1.0))
        | by_one::<1>(Num::F(1.0));
    kani::cover!(negative_fraction, "negative fractional FLOAT");
}

// Exact quotients and remainders for concrete divisors. With a concrete
// divisor whose mantissa is short CBMC simplifies the division circuit, and
// every dividend payload is tractable (seconds per divisor for `/`, about
// two minutes for `div`/`mod` together and for each FLOAT `mod`), so the
// values of `/`, `div` and `mod` are checked exactly for a spread of
// divisors of both types, signs and magnitudes. This is what rules out
// computing a result another way (e.g. `lhs * (1.0 / rhs)`, a Euclidean or
// floored quotient or remainder, or C's `fmod`), which the classification
// and divisor-1 harnesses above cannot distinguish (checked by mutation).

/// Observations: [a finite nonzero quotient, a finite dividend whose
/// quotient overflows to an infinity, a nonzero subnormal quotient, `(/ 10
/// 3)`, an INTEGER dividend that does not convert exactly].
fn check_float_div_by<const MASK: u32>(divisor: Value) -> [bool; 5] {
    let [x] = nums_of_pattern::<1, MASK>();
    let values = ManuallyDrop::new([x.value(), divisor]);
    let result = ManuallyDrop::new(div_values(&*values, None));
    let [a, b] = operands_of(&values);
    let expected = spec_float_div(&[a, b]);
    check(&result, "/", expected);
    let quotient = match expected {
        Outcome::Flt(q) => q,
        _ => f64::NAN,
    };
    [
        quotient.is_finite() && quotient != 0.0,
        a.to_f64().is_finite() && quotient.is_infinite(),
        quotient != 0.0 && quotient.abs() < f64::MIN_POSITIVE,
        matches!((a, b), (Num::I(10), Num::I(3))),
        matches!(a, Num::I(i) if i.unsigned_abs() > 1 << 53 && i % 2 != 0),
    ]
}

/// 1.5 * 2^-999 and 1.5 * 2^999: extreme magnitudes with a short mantissa.
/// (Divisors with a full 53-bit mantissa, such as 0.1, 1e-300 or 1e300, did
/// not finish in 420 s even with a FLOAT dividend.)
const TINY_DIVISOR: f64 = f64::from_bits(0x0188_0000_0000_0000);
const HUGE_DIVISOR: f64 = f64::from_bits(0x7e68_0000_0000_0000);

/// One harness per concrete divisor of `/`: a single query over seven
/// divisors did not finish in 900 s.
macro_rules! float_div_by_concrete_divisor {
    ($($(#[$doc:meta])* $name:ident: $mask:literal / $divisor:expr, [$($k:literal => $msg:literal),*];)*) => {$(
        $(#[$doc])*
        #[kani::proof]
        #[kani::unwind(6)]
        fn $name() {
            let seen = check_float_div_by::<$mask>($divisor);
            kani::cover!(seen[0], "finite nonzero quotient");
            $(kani::cover!(seen[$k], $msg);)*
        }
    )*};
}

float_div_by_concrete_divisor! {
    /// `/` with every FLOAT dividend and the divisor 3 returns the IEEE
    /// quotient of the operands converted to FLOAT (`spec_float_div`). The
    /// harnesses below do the same for other divisors and dividend types;
    /// together they rule out computing the quotient another way (e.g. as
    /// `lhs * (1.0 / rhs)`), which `float_div_by_one_returns_dividend`
    /// cannot distinguish. (Exact quotients for a symbolic divisor remain
    /// intractable; see the section comment above.)
    float_div_by_concrete_divisor_3: 1 / Value::Integer(3), [2 => "subnormal quotient"];
    /// As `float_div_by_concrete_divisor_3`, divisor -7.
    float_div_by_concrete_divisor_minus_7: 1 / Value::Integer(-7), [2 => "subnormal quotient"];
    /// As `float_div_by_concrete_divisor_3`, divisor 9223372036854775807 (an
    /// INTEGER that converts inexactly, to 2^63).
    float_div_by_concrete_divisor_i64_max: 1 / Value::Integer(i64::MAX), [2 => "subnormal quotient"];
    /// As `float_div_by_concrete_divisor_3`, divisor 0.375.
    float_div_by_concrete_divisor_0_375: 1 / Value::Float(0.375), [1 => "quotient overflows"];
    /// As `float_div_by_concrete_divisor_3`, divisor -2.5.
    float_div_by_concrete_divisor_minus_2_5: 1 / Value::Float(-2.5), [2 => "subnormal quotient"];
    /// As `float_div_by_concrete_divisor_3`, divisor 1.5 * 2^-999 (about
    /// 2.8e-301).
    float_div_by_concrete_divisor_tiny: 1 / Value::Float(TINY_DIVISOR), [1 => "quotient overflows"];
    /// As `float_div_by_concrete_divisor_3`, divisor 1.5 * 2^999 (about
    /// 8.0e300).
    float_div_by_concrete_divisor_huge: 1 / Value::Float(HUGE_DIVISOR), [2 => "subnormal quotient"];
    /// As `float_div_by_concrete_divisor_3`, for every INTEGER dividend
    /// (converted to the nearest double); the documented `(/ 10 3)` is a
    /// cover.
    float_div_of_integer_by_concrete_divisor_3: 0 / Value::Integer(3),
        [3 => "(/ 10 3)", 4 => "INTEGER dividend converts inexactly"];
    /// As `float_div_of_integer_by_concrete_divisor_3`, divisor -2.5.
    float_div_of_integer_by_concrete_divisor_minus_2_5: 0 / Value::Float(-2.5),
        [4 => "INTEGER dividend converts inexactly"];
    /// As `float_div_of_integer_by_concrete_divisor_3`, divisor 0.375.
    float_div_of_integer_by_concrete_divisor_0_375: 0 / Value::Float(0.375),
        [4 => "INTEGER dividend converts inexactly"];
    /// As `float_div_of_integer_by_concrete_divisor_3`, divisor
    /// 9223372036854775807 (both operands may convert inexactly).
    float_div_of_integer_by_concrete_divisor_i64_max: 0 / Value::Integer(i64::MAX),
        [4 => "INTEGER dividend converts inexactly"];
}

/// Truncating division (C's `/` and `%` on `long long`, which CLIPS's `div`
/// and `mod` use; corpus stdlib/006_integer_division_signs and
/// 007_modulo_signs), stated without dividing: `q` and `r` are the quotient
/// and remainder of `x` by `y` exactly when x = q * y + r, |r| < |y|, and r
/// is 0 or has the sign of x. These conditions determine q and r uniquely.
fn is_truncating_division(x: i64, y: i64, q: i64, r: i128) -> bool {
    let (x, y, q) = (i128::from(x), i128::from(y), i128::from(q));
    q * y + r == x && r.abs() < y.abs() && (r == 0 || (r < 0) == (x < 0))
}

/// The payload of an INTEGER result; any other result fails the harness.
fn integer_result(result: &Result<Value, EvalError>) -> i64 {
    match result {
        Ok(Value::Integer(i)) => *i,
        _ => panic!("expected an INTEGER result"),
    }
}

/// `div` and `mod` of every INTEGER by the INTEGER `y`: the quotient and the
/// remainder are those of truncating division, except that -2^63 by -1,
/// whose quotient 2^63 is not representable, gives the wrapped quotient
/// -2^63 and the remainder 0.
///
/// Observations: [negative dividend with a nonzero remainder, dividend
/// -2^63].
fn check_div_mod_by(y: i64) -> [bool; 2] {
    let x: i64 = kani::any();
    let values = ManuallyDrop::new([Value::Integer(x), Value::Integer(y)]);
    let remainder = ManuallyDrop::new(mod_numeric(Numeric::Int(x), Numeric::Int(y), None));
    let quotient = ManuallyDrop::new(int_div_values(&*values, None));
    let r = integer_result(&remainder);
    let q = integer_result(&quotient);
    if x == i64::MIN && y == -1 {
        assert_eq!(q, spec_wrap(1 << 63));
        assert_eq!(r, 0);
    } else {
        assert!(is_truncating_division(x, y, q, i128::from(r)));
    }
    [x < 0 && r != 0, x == i64::MIN]
}

/// `div` of every INTEGER by the FLOAT `d`: `d` truncates toward zero to
/// `y` (`spec_div_operand`), and the result is `DivisionByZero` if `y` is 0
/// and otherwise the truncated quotient by `y`, whose remainder is computed
/// here exactly.
fn check_div_by_float(d: f64) -> bool {
    let x: i64 = kani::any();
    let y = spec_div_operand(Num::F(d));
    let values = ManuallyDrop::new([Value::Integer(x), Value::Float(d)]);
    let result = ManuallyDrop::new(int_div_values(&*values, None));
    if y == 0 {
        check(&result, "div", Outcome::DivZero);
    } else {
        let q = integer_result(&result);
        let r = i128::from(x) - i128::from(q) * i128::from(y);
        assert!(is_truncating_division(x, y, q, r));
    }
    x < 0
}

/// `div` and `mod` on every INTEGER dividend with the INTEGER divisors 2, 3,
/// -3, 10, -1, 9223372036854775807 and -9223372036854775808 return the
/// truncating quotient and remainder (dividend's sign), characterized
/// independently of division by `is_truncating_division`, and
/// `(div -2^63 -1)` wraps to -2^63; `div` with the FLOAT divisors 2.5, -7.9
/// and 1e19 divides by the truncated divisor (2, -7 and, saturated,
/// 9223372036854775807), and -0.5 (truncating to 0) is `DivisionByZero`.
#[kani::proof]
#[kani::unwind(4)]
fn int_div_and_mod_by_concrete_divisors_match_truncating_division() {
    let seen = observe_all!(
        check_div_mod_by(2),
        check_div_mod_by(3),
        check_div_mod_by(-3),
        check_div_mod_by(10),
        check_div_mod_by(-1),
        check_div_mod_by(i64::MAX),
        check_div_mod_by(i64::MIN),
    );
    kani::cover!(seen[0], "negative dividend, nonzero remainder");
    kani::cover!(seen[1], "dividend -2^63");
    let negative = check_div_by_float(2.5)
        | check_div_by_float(-7.9)
        | check_div_by_float(1e19)
        | check_div_by_float(-0.5);
    kani::cover!(negative, "negative dividend, FLOAT divisor");
}

// `/` and `div` with three operands. CLIPS 6.30 accepts `(/ <n> <n>+)` and
// `(div <n> <n>+)`: the classification harnesses check, for all operands
// of every type pattern, where a zero divisor is reported and that the
// running quotient never panics; the `*_by_concrete_divisors_*` harnesses
// check exact values for every dividend with fixed divisor sequences (as
// for two operands, symbolic divisors are intractable).

/// Observations: [the second operand is a zero divisor, only the third is,
/// FLOAT result].
fn check_float_div_three_kind<const MASK: u32>() -> [bool; 3] {
    let nums = nums_of_pattern::<3, MASK>();
    let values = values_of(nums);
    let result = ManuallyDrop::new(div_values(&*values, None));
    let operands = operands_of(&values);
    let expected = spec_float_div(&operands);
    check_kind(&result, "/", expected);
    let zero = |n: Num| n.to_f64() == 0.0;
    [
        zero(operands[1]),
        !zero(operands[1]) && zero(operands[2]),
        matches!(expected, Outcome::Flt(_)),
    ]
}

/// `/` on three operands of every INTEGER/FLOAT type pattern and payload:
/// `DivisionByZero` exactly when the second or the third operand is
/// INTEGER 0, 0.0 or -0.0, and a FLOAT otherwise, without panicking. Kani's
/// NaN-generation check fails (inf / inf, in the kernel and the reference);
/// see the module doc.
#[kani::proof]
#[kani::unwind(5)]
fn float_div_three_operands_classification_matches_reference() {
    let seen = observe_all!(
        check_float_div_three_kind::<0>(),
        check_float_div_three_kind::<1>(),
        check_float_div_three_kind::<2>(),
        check_float_div_three_kind::<3>(),
        check_float_div_three_kind::<4>(),
        check_float_div_three_kind::<5>(),
        check_float_div_three_kind::<6>(),
        check_float_div_three_kind::<7>(),
    );
    kani::cover!(seen[0], "zero second operand");
    kani::cover!(seen[1], "zero third operand only");
    kani::cover!(seen[2], "FLOAT quotient");
}

/// Observations: [a finite nonzero quotient, `(/ 100 2 5)` => 10.0].
fn check_float_div_by_two<const MASK: u32>(first: Value, second: Value) -> [bool; 2] {
    let [x] = nums_of_pattern::<1, MASK>();
    let values = ManuallyDrop::new([x.value(), first, second]);
    let result = ManuallyDrop::new(div_values(&*values, None));
    let operands = operands_of(&values);
    let expected = spec_float_div(&operands);
    check(&result, "/", expected);
    [
        matches!(expected, Outcome::Flt(q) if q.is_finite() && q != 0.0),
        matches!(operands[0], Num::I(100))
            && matches!(expected, Outcome::Flt(q) if q.to_bits() == 10.0f64.to_bits()),
    ]
}

/// `/` with every FLOAT dividend and the divisors 3 and -2.5 returns
/// `(x / 3.0) / -2.5` exactly: the first operand starts the quotient and
/// each later one divides the running quotient, in order.
#[kani::proof]
#[kani::unwind(5)]
fn float_div_three_operands_by_concrete_divisors_3_minus_2_5() {
    let seen = check_float_div_by_two::<1>(Value::Integer(3), Value::Float(-2.5));
    kani::cover!(seen[0], "finite nonzero quotient");
}

/// As `float_div_three_operands_by_concrete_divisors_3_minus_2_5`, for
/// every INTEGER dividend (converted to the nearest double) and the
/// divisors 2 and 5; `(/ 100 2 5)` => 10.0 is a cover.
#[kani::proof]
#[kani::unwind(5)]
fn float_div_three_operands_of_integer_by_concrete_divisors_2_5() {
    let seen = check_float_div_by_two::<0>(Value::Integer(2), Value::Integer(5));
    kani::cover!(seen[0], "finite nonzero quotient");
    kani::cover!(seen[1], "(/ 100 2 5) => 10.0");
}

/// Observations: [the second operand converts to 0, only the third does,
/// INTEGER result, a quotient wraps].
fn check_int_div_three_kind<const MASK: u32>() -> [bool; 4] {
    let nums = nums_of_pattern::<3, MASK>();
    let values = values_of(nums);
    let result = ManuallyDrop::new(int_div_values(&*values, None));
    let operands = operands_of(&values);
    let expected = spec_int_div(&operands);
    check_kind(&result, "div", expected);
    let [a, b, c] = operands;
    let (x, y, z) = (
        spec_div_operand(a),
        spec_div_operand(b),
        spec_div_operand(c),
    );
    [
        y == 0,
        y != 0 && z == 0,
        matches!(expected, Outcome::Int(_)),
        (x == i64::MIN && y == -1) || (x == i64::MIN && y == 1 && z == -1),
    ]
}

/// `div` on three operands of every INTEGER/FLOAT type pattern and payload:
/// `DivisionByZero` exactly when the second or the third operand converts
/// to 0, and an INTEGER otherwise, without panicking, including when a
/// step's quotient wraps (`(div -9223372036854775808 1 -1)`).
#[kani::proof]
#[kani::unwind(5)]
fn int_div_three_operands_classification_matches_reference() {
    let seen = observe_all!(
        check_int_div_three_kind::<0>(),
        check_int_div_three_kind::<1>(),
        check_int_div_three_kind::<2>(),
        check_int_div_three_kind::<3>(),
        check_int_div_three_kind::<4>(),
        check_int_div_three_kind::<5>(),
        check_int_div_three_kind::<6>(),
        check_int_div_three_kind::<7>(),
    );
    kani::cover!(seen[0], "second operand converts to 0");
    kani::cover!(seen[1], "only the third operand converts to 0");
    kani::cover!(seen[2], "INTEGER quotient");
    kani::cover!(seen[3], "a quotient wraps");
}

/// `div` of the dividend `x` (an INTEGER or a FLOAT, by `MASK`) by the
/// concrete divisors `first` and `second`, neither converting to 0: the
/// result is the truncating quotient of the converted dividend by the
/// product of the converted divisors. Truncating x by y and then by z
/// equals truncating x by y * z (both are sign(x * y * z) * floor(|x| / |y|
/// / |z|), and floor(floor(a / b) / c) = floor(a / (b * c)) for positive
/// integers), so this is the running quotient of `DivFunction` whenever no
/// step wraps; the divisors below are chosen so that this holds for every
/// dividend (with -1, -1 the wrapped -2^63 wraps back).
///
/// Observations: [negative dividend with a nonzero remainder, converted
/// dividend -2^63].
fn check_int_div_by_two<const MASK: u32>(first: Value, second: Value) -> [bool; 2] {
    let [x] = nums_of_pattern::<1, MASK>();
    let values = ManuallyDrop::new([x.value(), first, second]);
    let result = ManuallyDrop::new(int_div_values(&*values, None));
    let [a, b, c] = operands_of(&values);
    let (x, y, z) = (
        spec_div_operand(a),
        spec_div_operand(b),
        spec_div_operand(c),
    );
    let q = integer_result(&result);
    let product = y * z;
    let r = i128::from(x) - i128::from(q) * i128::from(product);
    assert!(is_truncating_division(x, product, q, r));
    [x < 0 && r != 0, x == i64::MIN]
}

/// `div` on three operands with every INTEGER and every FLOAT dividend and
/// the divisor sequences (2, -3), (-7.9, 10) (FLOAT divisors truncate:
/// -7) and (-1, -1) returns the truncating running quotient; with -2^63
/// and -1 the quotient wraps at each step (`(div -2^63 -1 -1)` is -2^63,
/// `(div -2^63 -1 2)` is -2^62, `(div -2^63 2 -1)` is 2^62).
#[kani::proof]
#[kani::unwind(5)]
fn int_div_three_operands_by_concrete_divisors_match_truncating_division() {
    let seen = observe_all!(
        check_int_div_by_two::<0>(Value::Integer(2), Value::Integer(-3)),
        check_int_div_by_two::<0>(Value::Float(-7.9), Value::Integer(10)),
        check_int_div_by_two::<0>(Value::Integer(-1), Value::Integer(-1)),
        check_int_div_by_two::<1>(Value::Integer(2), Value::Integer(-3)),
        check_int_div_by_two::<1>(Value::Float(-7.9), Value::Integer(10)),
        check_int_div_by_two::<1>(Value::Integer(-1), Value::Integer(-1)),
    );
    kani::cover!(seen[0], "negative dividend, nonzero remainder");
    kani::cover!(seen[1], "dividend -2^63");
    for (divisors, expected) in [
        ([-1, 2], -(1 << 62)),
        ([2, -1], 1 << 62),
        ([1, -1], i64::MIN),
    ] {
        let values = ManuallyDrop::new([
            Value::Integer(i64::MIN),
            Value::Integer(divisors[0]),
            Value::Integer(divisors[1]),
        ]);
        let result = ManuallyDrop::new(int_div_values(&*values, None));
        check(&result, "div", Outcome::Int(expected));
    }
}

/// Observations: [a finite result, `(mod 7.5 2)` => 1.5
/// (docs/compatibility.md), `(mod 1e17 3)` => 0.0 (C's `fmod` gives 1.0),
/// `(mod 1e17 0.375)` => 0.0 (`fmod` gives 0.25), an infinite remainder from
/// a finite dividend (the quotient overflows)].
fn check_mod_by<const MASK: u32>(divisor: Num) -> [bool; 5] {
    let [x] = nums_of_pattern::<1, MASK>();
    // Infinite dividends: `mod_of_infinite_dividend_is_nan`.
    kani::assume(!x.to_f64().is_infinite());
    let result = ManuallyDrop::new(mod_numeric(x.numeric(), divisor.numeric(), None));
    let expected = spec_mod(x, divisor);
    check(&result, "mod", expected);
    let r = match expected {
        Outcome::Flt(r) => r,
        _ => f64::NAN,
    };
    let (a, b) = (x.to_f64(), divisor.to_f64());
    [
        r.is_finite(),
        a == 7.5 && b == 2.0 && r == 1.5,
        a == 1e17 && b == 3.0 && r.to_bits() == 0,
        a == 1e17 && b == 0.375 && r.to_bits() == 0,
        a.is_finite() && r.is_infinite(),
    ]
}

/// One harness per concrete divisor of `mod` with a FLOAT operand (as for
/// `/`, where one query over seven divisors did not finish in 900 s).
macro_rules! mod_by_concrete_divisor {
    ($($(#[$doc:meta])* $name:ident: $mask:literal mod $divisor:expr, [$($k:literal => $msg:literal),*];)*) => {$(
        $(#[$doc])*
        #[kani::proof]
        #[kani::unwind(6)]
        fn $name() {
            let seen = check_mod_by::<$mask>($divisor);
            kani::cover!(seen[0], "finite result");
            $(kani::cover!(seen[$k], $msg);)*
        }
    )*};
}

mod_by_concrete_divisor! {
    /// `mod` with every finite or NaN FLOAT dividend and the divisor 2
    /// follows the documented formula `a - trunc(a / b) * b` (not C's
    /// `fmod`) exactly; the harnesses below do the same for other divisors
    /// and INTEGER dividends, and their covers show values where the formula
    /// and `fmod` differ. Infinite dividends are excluded only because `inf -
    /// inf` trips Kani's NaN-generation check (see the module doc); they are
    /// checked in `mod_of_infinite_dividend_is_nan`.
    mod_by_concrete_divisor_2: 1 mod Num::I(2), [1 => "(mod 7.5 2) => 1.5"];
    /// As `mod_by_concrete_divisor_2`, divisor 3.
    mod_by_concrete_divisor_3: 1 mod Num::I(3), [2 => "(mod 1e17 3) => 0.0, fmod 1.0"];
    /// As `mod_by_concrete_divisor_2`, divisor 0.375.
    mod_by_concrete_divisor_0_375: 1 mod Num::F(0.375),
        [3 => "(mod 1e17 0.375) => 0.0, fmod 0.25", 4 => "quotient overflows"];
    /// As `mod_by_concrete_divisor_2`, divisor -2.5.
    mod_by_concrete_divisor_minus_2_5: 1 mod Num::F(-2.5), [];
    /// As `mod_by_concrete_divisor_2`, divisor 1.5 * 2^-999.
    mod_by_concrete_divisor_tiny: 1 mod Num::F(TINY_DIVISOR), [4 => "quotient overflows"];
    /// As `mod_by_concrete_divisor_2`, for every INTEGER dividend (converted
    /// to the nearest double) and the divisor -2.5.
    mod_of_integer_by_concrete_divisor_minus_2_5: 0 mod Num::F(-2.5), [];
}

/// `mod` of an infinite FLOAT is NaN by the documented formula (the
/// quotient and its product with the divisor are infinite), for each
/// divisor of the `mod_by_concrete_divisor_*` harnesses. Kani's
/// NaN-generation check reports `inf - inf` here, by design (see the module
/// doc); the assertions are the content.
#[kani::proof]
#[kani::unwind(6)]
fn mod_of_infinite_dividend_is_nan() {
    let x = if kani::any() {
        f64::INFINITY
    } else {
        f64::NEG_INFINITY
    };
    for divisor in [
        Numeric::Int(2),
        Numeric::Int(3),
        Numeric::Flt(0.375),
        Numeric::Flt(-2.5),
        Numeric::Flt(TINY_DIVISOR),
    ] {
        let result = ManuallyDrop::new(mod_numeric(Numeric::Flt(x), divisor, None));
        assert!(matches!(&*result, Ok(Value::Float(r)) if r.is_nan()));
    }
}

// ---------------------------------------------------------------------------
// Numeric comparison: `=`, `<>`, `>`, `<`, `>=`, `<=`, `min`, `max`
// ---------------------------------------------------------------------------

/// Numeric order as CLIPS documents it: two INTEGERs compare exactly; any
/// other pair compares as doubles (mixed pairs promote the INTEGER), with
/// IEEE semantics (NaN is unordered; -0.0 equals 0.0).
fn spec_lt(a: Num, b: Num) -> bool {
    match (a, b) {
        (Num::I(x), Num::I(y)) => x < y,
        _ => a.to_f64() < b.to_f64(),
    }
}

fn spec_le(a: Num, b: Num) -> bool {
    match (a, b) {
        (Num::I(x), Num::I(y)) => x <= y,
        _ => a.to_f64() <= b.to_f64(),
    }
}

fn spec_num_eq(a: Num, b: Num) -> bool {
    match (a, b) {
        (Num::I(x), Num::I(y)) => x == y,
        _ => a.to_f64() == b.to_f64(),
    }
}

/// One link of a comparison (docs/compatibility.md, Comparison Functions):
/// the orderings must be satisfied; `=` requires equality and `<>`/`!=`
/// its absence.
fn spec_link(comparison: NumericComparison, a: Num, b: Num) -> bool {
    match comparison {
        NumericComparison::Greater => spec_lt(b, a),
        NumericComparison::Less => spec_lt(a, b),
        NumericComparison::GreaterOrEqual => spec_le(b, a),
        NumericComparison::LessOrEqual => spec_le(a, b),
        NumericComparison::Equal => spec_num_eq(a, b),
        NumericComparison::NotEqual => !spec_num_eq(a, b),
    }
}

fn any_comparison() -> NumericComparison {
    match kani::any::<u8>() % 6 {
        0 => NumericComparison::Greater,
        1 => NumericComparison::Less,
        2 => NumericComparison::GreaterOrEqual,
        3 => NumericComparison::LessOrEqual,
        4 => NumericComparison::Equal,
        _ => NumericComparison::NotEqual,
    }
}

/// Observations: [holds, fails, NaN operand, INTEGER equal to a FLOAT only
/// after rounding (beyond 2^53)].
fn check_comparison<const MASK: u32>() -> [bool; 4] {
    let [a, b] = nums_of_pattern::<2, MASK>();
    let comparison = any_comparison();
    let holds = comparison.matches(&a.numeric(), &b.numeric());
    assert_eq!(holds, spec_link(comparison, a, b));
    let rounded_tie = match (a, b) {
        (Num::I(i), Num::F(_)) | (Num::F(_), Num::I(i)) => {
            i.unsigned_abs() > 1 << 53 && spec_num_eq(a, b) && i % 2 != 0
        }
        _ => false,
    };
    [
        holds,
        !holds,
        a.to_f64().is_nan() || b.to_f64().is_nan(),
        rounded_tie,
    ]
}

/// `NumericComparison::matches` agrees with the reference for all six
/// comparisons and every pair of INTEGER/FLOAT operands.
#[kani::proof]
#[kani::unwind(5)]
fn numeric_comparison_matches_reference() {
    let seen = observe_all!(
        check_comparison::<0>(),
        check_comparison::<1>(),
        check_comparison::<2>(),
        check_comparison::<3>(),
    );
    kani::cover!(seen[0], "comparison holds");
    kani::cover!(seen[1], "comparison fails");
    kani::cover!(seen[2], "NaN operand");
    kani::cover!(seen[3], "odd INTEGER beyond 2^53 equals a FLOAT");
}

/// A chain (docs/compatibility.md): `=` and `<>` compare the first operand
/// with every later one; the orderings compare each adjacent pair.
fn spec_chain(comparison: NumericComparison, nums: &[Num]) -> bool {
    let anchored = matches!(
        comparison,
        NumericComparison::Equal | NumericComparison::NotEqual
    );
    (1..nums.len()).all(|k| {
        let left = if anchored { nums[0] } else { nums[k - 1] };
        spec_link(comparison, left, nums[k])
    })
}

/// Observations: [chain holds, first link holds but the chain fails,
/// `<>` holds although its last two operands are equal].
fn check_chain<const MASK: u32>() -> [bool; 3] {
    let nums = nums_of_pattern::<3, MASK>();
    let comparison = any_comparison();
    // The loop of `eval_cmp_chain` over already-evaluated operands.
    let mut previous = nums[0].numeric();
    let mut holds = true;
    for next in &nums[1..] {
        if !cmp_chain_link(&mut previous, next.numeric(), comparison) {
            holds = false;
            break;
        }
    }
    assert_eq!(holds, spec_chain(comparison, &nums));
    [
        holds,
        !holds && spec_link(comparison, nums[0], nums[1]),
        holds && matches!(comparison, NumericComparison::NotEqual) && spec_num_eq(nums[1], nums[2]),
    ]
}

/// Three-operand comparison chains, through the production link kernel
/// `cmp_chain_link`, agree with the reference for all six comparisons and
/// every INTEGER/FLOAT type combination.
#[kani::proof]
#[kani::unwind(4)]
fn cmp_chain_three_operands_matches_reference() {
    let seen = observe_all!(
        check_chain::<0>(),
        check_chain::<1>(),
        check_chain::<2>(),
        check_chain::<3>(),
        check_chain::<4>(),
        check_chain::<5>(),
        check_chain::<6>(),
        check_chain::<7>(),
    );
    kani::cover!(seen[0], "chain holds");
    kani::cover!(seen[1], "first link holds, chain fails");
    kani::cover!(seen[2], "(<> a b b) holds");
}

/// The index of the operand `min`/`max` select (docs/compatibility.md: the
/// selected operand "with its own type, the first on a tie"): a later
/// operand replaces the current selection only when it is strictly smaller
/// (`min`) or larger (`max`) than the selection under the numeric order.
fn spec_extremum_index(nums: &[Num], max: bool) -> usize {
    let mut selected = 0;
    for k in 1..nums.len() {
        let better = if max {
            spec_lt(nums[selected], nums[k])
        } else {
            spec_lt(nums[k], nums[selected])
        };
        if better {
            selected = k;
        }
    }
    selected
}

fn identical(value: &Value, n: Num) -> bool {
    match (value, n) {
        (Value::Integer(x), Num::I(y)) => *x == y,
        (Value::Float(x), Num::F(y)) => x.to_bits() == y.to_bits(),
        _ => false,
    }
}

fn numeric_identical(numeric: &Numeric, n: Num) -> bool {
    match (numeric, n) {
        (Numeric::Int(x), Num::I(y)) => *x == y,
        (Numeric::Flt(x), Num::F(y)) => x.to_bits() == y.to_bits(),
        _ => false,
    }
}

/// Runs the loop of `builtin_extremum` over `N` already-evaluated operands
/// typed by `MASK`: the selection starts as the first operand and its
/// `Numeric`, and `extremum_step` is applied to each later operand in order.
/// Afterwards the selection is exactly the operand the reference selects,
/// and the tracked `Numeric` is that operand's.
///
/// Observations: [first operand kept, last operand selected, first operand
/// kept on a numeric tie with an operand of the other type].
fn check_extremum<const N: usize, const MASK: u32>() -> [bool; 3]
where
    Operands: Pattern<N>,
{
    let nums = nums_of_pattern::<N, MASK>();
    let max: bool = kani::any();
    let preferred = if max {
        Ordering::Greater
    } else {
        Ordering::Less
    };
    let mut selected = ManuallyDrop::new(nums[0].value());
    let mut selected_numeric = nums[0].numeric();
    for next in &nums[1..] {
        extremum_step(
            &mut selected,
            &mut selected_numeric,
            next.value(),
            next.numeric(),
            preferred,
        );
    }
    let index = spec_extremum_index(&nums, max);
    assert!(identical(&selected, nums[index]));
    assert!(numeric_identical(&selected_numeric, nums[index]));
    [
        index == 0,
        N > 1 && index == N - 1,
        index == 0
            && nums[1..]
                .iter()
                .any(|n| n.is_float() != nums[0].is_float() && spec_num_eq(nums[0], *n)),
    ]
}

/// One step of `min`/`max`: from a selection of either type (with its own
/// `Numeric`) and a candidate of either type, `extremum_step` leaves exactly
/// the operand the reference keeps, with that operand's `Numeric`, for both
/// `min` and `max` and all payloads. Since `builtin_extremum` starts from
/// the first operand and applies this step to each later operand in order,
/// and the reference is the same left-to-right sequence of steps, this
/// establishes `min`/`max` for any number of operands by induction.
#[kani::proof]
#[kani::unwind(4)]
fn extremum_step_matches_reference() {
    let seen = observe_all!(
        check_extremum::<2, 0>(),
        check_extremum::<2, 1>(),
        check_extremum::<2, 2>(),
        check_extremum::<2, 3>(),
    );
    kani::cover!(seen[0], "selection kept");
    kani::cover!(seen[1], "candidate selected");
    kani::cover!(seen[2], "tie with the other type keeps the selection");
}

/// `min`/`max` over one operand of either type, and over three INTEGERs or
/// three FLOATs, driven through the builtin's loop, return exactly the
/// operand the reference selects. (Three operands of mixed types follow
/// from `extremum_step_matches_reference`; run directly they exhausted
/// memory: the second step overwrites a selection whose type is then
/// symbolic, and CBMC unrolls the recursive drop glue of `Value` for it.)
#[kani::proof]
#[kani::unwind(4)]
fn extremum_homogeneous_operands_match_reference() {
    let seen = observe_all!(
        check_extremum::<1, 0>(),
        check_extremum::<1, 1>(),
        check_extremum::<3, 0>(),
        check_extremum::<3, 7>(),
    );
    kani::cover!(seen[0], "first operand kept");
    kani::cover!(seen[1], "last operand selected");
}

/// Observations: [`=` but not `eq`, `eq` but not `=`, both].
fn check_eq_versus_numeric_eq<const MASK: u32>() -> [bool; 3] {
    let [a, b] = nums_of_pattern::<2, MASK>();
    let (va, vb) = (ManuallyDrop::new(a.value()), ManuallyDrop::new(b.value()));
    // `eq`/`neq` compare operands with `Value::structural_eq`.
    let eq = va.structural_eq(&vb);
    let numeric_eq = NumericComparison::Equal.matches(&a.numeric(), &b.numeric());
    // `eq` is type-sensitive (docs/compatibility.md) and compares FLOATs by
    // bit pattern (docs/compatibility.md, structural equality).
    let spec_eq = match (a, b) {
        (Num::I(x), Num::I(y)) => x == y,
        (Num::F(x), Num::F(y)) => x.to_bits() == y.to_bits(),
        _ => false,
    };
    assert_eq!(eq, spec_eq);
    assert_eq!(numeric_eq, spec_num_eq(a, b));
    // So `eq` implies `=` except on NaN.
    assert!(!eq || numeric_eq || a.to_f64().is_nan());
    [numeric_eq && !eq, eq && !numeric_eq, eq && numeric_eq]
}

/// For every pair of INTEGER/FLOAT operands, `eq`'s value test is
/// type-sensitive bit equality while `=` is numeric equality with promotion.
#[kani::proof]
#[kani::unwind(4)]
fn eq_is_type_sensitive_and_numeric_eq_promotes() {
    let seen = observe_all!(
        check_eq_versus_numeric_eq::<0>(),
        check_eq_versus_numeric_eq::<1>(),
        check_eq_versus_numeric_eq::<2>(),
        check_eq_versus_numeric_eq::<3>(),
    );
    kani::cover!(seen[0], "(= 1 1.0) but not (eq 1 1.0)");
    kani::cover!(seen[1], "(eq nan nan) but not (= nan nan)");
    kani::cover!(seen[2], "eq and =");
}

// ---------------------------------------------------------------------------
// `evenp`, `oddp`
// ---------------------------------------------------------------------------

/// For every INTEGER, `evenp` holds exactly when the two's-complement low bit
/// is clear and `oddp` exactly when it is set (no panic, including -2^63).
#[kani::proof]
fn evenp_oddp_match_parity() {
    let n: i64 = kani::any();
    let even = integer_is_even(n);
    assert_eq!(even, n & 1 == 0);
    assert_eq!(integer_is_odd(n), n & 1 == 1);
    kani::cover!(n < 0 && !even, "negative odd");
    kani::cover!(n == i64::MIN && even, "-2^63 is even");
}

// ---------------------------------------------------------------------------
// Rounding and conversion: `round`, `ceiling`, `floor`, `integer`, `float`
// ---------------------------------------------------------------------------

/// `round` (docs/compatibility.md): an INTEGER stays exact; a FLOAT x gives
/// `ceil(x - 0.5)` (the subtraction rounded as a double, as in CLIPS).
fn spec_round(n: Num) -> Outcome {
    match n {
        Num::I(i) => Outcome::Int(i),
        Num::F(f) => Outcome::Int(spec_float_to_integer(f - 0.5, Rounding::Up)),
    }
}

/// `ceiling`/`floor` ("Round up/down to integer"; docs/compatibility.md:
/// INTEGER inputs stay exact): an INTEGER is its own ceiling and floor; a
/// FLOAT gives its mathematical ceiling or floor, saturated, NaN to 0.
fn spec_ceiling_floor(n: Num, mode: Rounding) -> Outcome {
    match n {
        Num::I(i) => Outcome::Int(i),
        Num::F(f) => Outcome::Int(spec_float_to_integer(f, mode)),
    }
}

fn check_rounding<const MASK: u32>() -> Num {
    let nums = nums_of_pattern::<1, MASK>();
    let values = values_of(nums);
    let round = ManuallyDrop::new(round_values(&*values, None));
    let ceiling = ManuallyDrop::new(ceiling_values(&*values, None));
    let floor = ManuallyDrop::new(floor_values(&*values, None));
    check(&round, "round", spec_round(nums[0]));
    check(
        &ceiling,
        "ceiling",
        spec_ceiling_floor(nums[0], Rounding::Up),
    );
    check(&floor, "floor", spec_ceiling_floor(nums[0], Rounding::Down));
    nums[0]
}

/// `round`, `ceiling` and `floor` agree with the reference for every FLOAT
/// bit pattern: exact rounding in range, saturation outside it, NaN to 0.
/// The covers include the documented examples `(round 2.5)` => 2,
/// `(round -2.5)` => -3 and `(round -0.49999999999999994)` => -1.
#[kani::proof]
#[kani::unwind(2)]
fn rounding_floats_match_reference() {
    let n = check_rounding::<1>();
    let Num::F(f) = n else { unreachable!() };
    let round = |expected: i64| matches!(spec_round(n), Outcome::Int(r) if r == expected);
    kani::cover!(f == 2.5 && round(2), "(round 2.5) => 2");
    kani::cover!(f == -2.5 && round(-3), "(round -2.5) => -3");
    kani::cover!(
        f == -0.499_999_999_999_999_94 && round(-1),
        "(round -0.49999999999999994) => -1"
    );
    kani::cover!(f.is_nan(), "NaN");
    kani::cover!(
        f.abs() > 1.0e19 && f.is_finite(),
        "FLOAT out of INTEGER range"
    );
}

/// `round`, `ceiling` and `floor` return every INTEGER unchanged, as
/// documented for `round`. (`ceiling` and `floor` used to convert an
/// INTEGER operand to FLOAT first, so INTEGERs beyond 2^53 came back
/// changed: `(ceiling 9007199254740993)` was 9007199254740992.)
#[kani::proof]
#[kani::unwind(2)]
fn rounding_integers_match_reference() {
    let n = check_rounding::<0>();
    kani::cover!(
        matches!(n, Num::I(i) if i.unsigned_abs() > 1 << 53 && i % 2 != 0),
        "odd INTEGER beyond 2^53"
    );
    kani::cover!(matches!(n, Num::I(i64::MAX)), "largest INTEGER");
    kani::cover!(
        matches!(n, Num::I(i) if i == i64::MIN + 1),
        "-9223372036854775807"
    );
}

/// `integer` returns an INTEGER unchanged and truncates a FLOAT toward zero
/// (saturating, NaN to 0); `float` returns a FLOAT unchanged (same bits) and
/// converts an INTEGER to the nearest double, ties to even.
#[kani::proof]
#[kani::unwind(2)]
fn integer_and_float_conversions_match_reference() {
    let i: i64 = kani::any();
    let f: f64 = kani::any();
    let integer_of_int = ManuallyDrop::new(to_integer_value(Value::Integer(i), None));
    let integer_of_float = ManuallyDrop::new(to_integer_value(Value::Float(f), None));
    let float_of_int = ManuallyDrop::new(to_float_value(Value::Integer(i), None));
    let float_of_float = ManuallyDrop::new(to_float_value(Value::Float(f), None));
    check(&integer_of_int, "integer", Outcome::Int(i));
    check(
        &integer_of_float,
        "integer",
        Outcome::Int(spec_float_to_integer(f, Rounding::TowardZero)),
    );
    assert!(matches!(&*float_of_int, Ok(Value::Float(r)) if spec_is_nearest_double(i, *r)));
    assert!(matches!(&*float_of_float, Ok(Value::Float(r)) if r.to_bits() == f.to_bits()));
    kani::cover!(i.unsigned_abs() > 1 << 53 && i % 2 != 0, "inexact INTEGER");
    kani::cover!(f.is_nan(), "NaN");
    kani::cover!(f > 1.0e19 && f.is_finite(), "FLOAT above INTEGER range");
    kani::cover!(f == -3.9, "(integer -3.9)");
}

// ---------------------------------------------------------------------------
// Operand extraction and type errors
// ---------------------------------------------------------------------------

/// `as_numeric` and `as_float` accept exactly INTEGER and FLOAT: payloads
/// are kept (an INTEGER converts to the nearest double in `as_float`).
#[kani::proof]
#[kani::unwind(2)]
fn as_numeric_and_as_float_accept_numbers() {
    let i: i64 = kani::any();
    let f: f64 = kani::any();
    let (vi, vf) = (
        ManuallyDrop::new(Value::Integer(i)),
        ManuallyDrop::new(Value::Float(f)),
    );
    assert!(matches!(as_numeric(&vi, "f", None), Ok(Numeric::Int(x)) if x == i));
    assert!(
        matches!(as_numeric(&vf, "f", None), Ok(Numeric::Flt(x)) if x.to_bits() == f.to_bits())
    );
    assert!(matches!(as_float(&vi, "f", None), Ok(r) if spec_is_nearest_double(i, r)));
    assert!(matches!(as_float(&vf, "f", None), Ok(r) if r.to_bits() == f.to_bits()));
    kani::cover!(i.unsigned_abs() > 1 << 53 && i % 2 != 0, "inexact INTEGER");
    kani::cover!(f.is_nan(), "NaN");
}

fn is_type_error<T>(
    result: &Result<T, EvalError>,
    function: &str,
    actual: &str,
    span: Option<&SourceSpan>,
) -> bool {
    matches!(
        result,
        Err(EvalError::TypeError { function: f, expected, actual: a, span: s })
            if f == function
                && expected == "INTEGER or FLOAT"
                && a == actual
                && s.as_ref().map(|s| (s.line, s.column)) == span.map(|s| (s.line, s.column))
    )
}

/// `as_numeric` and `as_float` reject VOID, STRING, MULTIFIELD, FACT-ADDRESS
/// and EXTERNAL-ADDRESS operands with a `TypeError` naming the function,
/// "INTEGER or FLOAT", the CLIPS type name of the operand, and the given
/// span. (SYMBOL and INSTANCE-NAME take the same match arm; a harness for
/// them, which must intern a symbol, did not finish in 20 minutes.)
#[kani::proof]
#[kani::unwind(17)]
fn as_numeric_and_as_float_reject_other_kinds() {
    let span = SourceSpan {
        line: kani::any(),
        column: kani::any(),
    };
    let string = FerricString::new("7", StringEncoding::Utf8).unwrap();
    let others = ManuallyDrop::new([
        (Value::Void, "VOID"),
        (Value::String(string), "STRING"),
        (
            Value::Multifield(Box::new(ferric_rules_core::value::Multifield::new())),
            "MULTIFIELD",
        ),
        (Value::FactAddress(FactAddress::dummy()), "FACT-ADDRESS"),
        (
            Value::ExternalAddress(ferric_rules_core::value::ExternalAddress {
                type_id: ferric_rules_core::value::ExternalTypeId(kani::any()),
                token: kani::any(),
            }),
            "EXTERNAL-ADDRESS",
        ),
    ]);
    for (value, name) in others.iter() {
        let numeric = ManuallyDrop::new(as_numeric(value, "fn", Some(&span)));
        let float = ManuallyDrop::new(as_float(value, "fn", Some(&span)));
        assert!(is_type_error(&numeric, "fn", name, Some(&span)));
        assert!(is_type_error(&float, "fn", name, Some(&span)));
    }
}

/// Every extracted kernel reports a non-numeric operand (VOID, in each
/// position) as a `TypeError` naming its own function.
#[kani::proof]
#[kani::unwind(17)]
fn kernels_reject_non_numeric_operands() {
    // Direct calls: a loop over an array of kernel pointers exhausted memory
    // (CBMC dispatches each call through the pointer to every candidate).
    fn rejects_void(kernel: Kernel, name: &str, values: &[Value]) {
        let result = ManuallyDrop::new(kernel(values, None));
        assert!(is_type_error(&result, name, "VOID", None));
    }
    let i: i64 = kani::any();
    let void_first = ManuallyDrop::new([Value::Void, Value::Integer(i)]);
    let void_second = ManuallyDrop::new([Value::Integer(i), Value::Void]);
    let void_third = ManuallyDrop::new([Value::Integer(i), Value::Integer(1), Value::Void]);
    let void_only = ManuallyDrop::new([Value::Void]);
    rejects_void(add_values, "+", &*void_first);
    rejects_void(add_values, "+", &*void_second);
    rejects_void(add_values, "+", &*void_third);
    rejects_void(sub_values, "-", &*void_first);
    rejects_void(sub_values, "-", &*void_second);
    rejects_void(sub_values, "-", &*void_third);
    rejects_void(mul_values, "*", &*void_first);
    rejects_void(mul_values, "*", &*void_second);
    rejects_void(mul_values, "*", &*void_third);
    rejects_void(div_values, "/", &*void_first);
    rejects_void(div_values, "/", &*void_second);
    rejects_void(div_values, "/", &*void_third);
    rejects_void(int_div_values, "div", &*void_first);
    rejects_void(int_div_values, "div", &*void_second);
    rejects_void(int_div_values, "div", &*void_third);
    rejects_void(sub_values, "-", &*void_only);
    rejects_void(abs_values, "abs", &*void_only);
    rejects_void(round_values, "round", &*void_only);
    rejects_void(ceiling_values, "ceiling", &*void_only);
    rejects_void(floor_values, "floor", &*void_only);
    let integer = ManuallyDrop::new(to_integer_value(Value::Void, None));
    let float = ManuallyDrop::new(to_float_value(Value::Void, None));
    assert!(is_type_error(&integer, "integer", "VOID", None));
    assert!(is_type_error(&float, "float", "VOID", None));
}

// ---------------------------------------------------------------------------
// Truth, and SYMBOL operands
// ---------------------------------------------------------------------------

/// `is_truthy` (doc comment: "Only the `FALSE` symbol is falsy; everything else
/// is truthy (including 0, empty string, `Void`, etc.)"): checked
/// for the interned FALSE symbol, the INSTANCE-NAME of the same spelling,
/// VOID, every INTEGER and FLOAT, a STRING "FALSE", and an empty multifield.
#[kani::proof]
#[kani::unwind(8)]
fn is_truthy_matches_doc() {
    let mut table = SymbolTable::new();
    let false_symbol = table.intern_symbol("FALSE", StringEncoding::Utf8).unwrap();
    let values = ManuallyDrop::new([
        (Value::Symbol(false_symbol), false),
        (
            Value::InstanceName(InstanceName::from_symbol(false_symbol)),
            true,
        ),
        (Value::Void, true),
        (Value::Integer(kani::any()), true),
        (Value::Float(kani::any()), true),
        (
            Value::String(FerricString::new("FALSE", StringEncoding::Utf8).unwrap()),
            true,
        ),
        (
            Value::Multifield(Box::new(ferric_rules_core::value::Multifield::new())),
            true,
        ),
    ]);
    for (value, truthy) in values.iter() {
        assert_eq!(is_truthy(value, &table), *truthy);
    }
    std::mem::forget(table);
}
