//! Native forms of the comparisons in `:(...)` and `=(...)` field constraints.
//!
//! The loader replaces a call such as `(> (+ ?x 1) ?y)` with a [`Comparison`],
//! which an alpha or join test evaluates without the expression evaluator. A
//! comparison gives the result of the CLIPS 6.30 call, which can be an error.

use std::cmp::Ordering;

use crate::value::{AtomKey, Value};

/// What a test of a condition decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestOutcome {
    Fail,
    Pass,
    /// The test could not be evaluated. CLIPS then gives up on the whole
    /// expression that the test belongs to: later alternatives do not count.
    Error,
}

impl TestOutcome {
    #[must_use]
    pub const fn passed(self) -> bool {
        matches!(self, Self::Pass)
    }
}

impl From<bool> for TestOutcome {
    fn from(passed: bool) -> Self {
        if passed {
            Self::Pass
        } else {
            Self::Fail
        }
    }
}

/// Why a [`Comparison`] is an error: an operand of `function` is no number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComparisonError {
    pub function: &'static str,
    /// The type of the operand, as [`Value::type_name`] gives it.
    pub actual: &'static str,
}

/// The function of a [`Comparison`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ComparisonOp {
    /// `eq`: numbers of the same type and value.
    Equal,
    /// `neq`: the opposite of `eq`, so true for values of different types.
    NotEqual,
    /// `<>`: numbers of different value, whatever their types.
    NumericNotEqual,
    GreaterThan,
    LessThan,
    GreaterOrEqual,
    LessOrEqual,
}

impl ComparisonOp {
    /// The function that gives the same result with its arguments exchanged.
    #[must_use]
    pub fn swapped(self) -> Self {
        match self {
            Self::Equal | Self::NotEqual | Self::NumericNotEqual => self,
            Self::GreaterThan => Self::LessThan,
            Self::LessThan => Self::GreaterThan,
            Self::GreaterOrEqual => Self::LessOrEqual,
            Self::LessOrEqual => Self::GreaterOrEqual,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Equal => "eq",
            Self::NotEqual => "neq",
            Self::NumericNotEqual => "<>",
            Self::GreaterThan => ">",
            Self::LessThan => "<",
            Self::GreaterOrEqual => ">=",
            Self::LessOrEqual => "<=",
        }
    }
}

/// `(op (+ field field_offset) (+ other other_offset))`.
///
/// An offset of 0 stands for the operand itself, with no addition. At least one
/// operand must be a number: `eq` and `neq` of two plain operands are the
/// equality tests of [`JoinTestType`](crate::beta::JoinTestType) and
/// [`ConstantTestType`](crate::alpha::ConstantTestType).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Comparison {
    pub op: ComparisonOp,
    pub field_offset: i64,
    pub other_offset: i64,
    /// Whether the call has its arguments the other way round, with the function that
    /// [`ComparisonOp::swapped`] gives. Only errors tell the difference.
    exchanged: bool,
}

impl Comparison {
    #[must_use]
    pub const fn new(op: ComparisonOp, field_offset: i64, other_offset: i64) -> Self {
        Self {
            op,
            field_offset,
            other_offset,
            exchanged: false,
        }
    }

    /// `(op (+ other other_offset) (+ field field_offset))`.
    #[must_use]
    pub fn exchanged(op: ComparisonOp, field_offset: i64, other_offset: i64) -> Self {
        Self {
            exchanged: true,
            ..Self::new(op.swapped(), field_offset, other_offset)
        }
    }

    /// Whether the call is TRUE for these operands. `Void` is no operand.
    #[must_use]
    pub fn holds(self, field: &Value, other: &Value) -> bool {
        self.evaluate(field, other).passed()
    }

    /// The result of the call for these operands. `Void` is no operand.
    #[must_use]
    pub fn evaluate(self, field: &Value, other: &Value) -> TestOutcome {
        if matches!((field, other), (Value::Void, _) | (_, Value::Void)) {
            return TestOutcome::Fail;
        }
        self.decide(Number::of_value(field), Number::of_value(other))
    }

    /// [`Self::evaluate`] with a constant as the other operand.
    pub(crate) fn evaluate_key(self, field: &Value, other: &AtomKey) -> TestOutcome {
        if matches!(field, Value::Void) {
            return TestOutcome::Fail;
        }
        self.decide(Number::of_value(field), Number::of_key(other))
    }

    /// [`Self::evaluate`] for a field that is a multifield.
    pub(crate) fn evaluate_multifield(self, other: &Value) -> TestOutcome {
        if matches!(other, Value::Void) {
            return TestOutcome::Fail;
        }
        self.decide(None, Number::of_value(other))
    }

    /// Whether some operands make the call an error.
    pub(crate) fn can_err(self) -> bool {
        self.is_numeric() || self.field_offset != 0 || self.other_offset != 0
    }

    /// Whether the function itself accepts numbers only.
    fn is_numeric(self) -> bool {
        !matches!(self.op, ComparisonOp::Equal | ComparisonOp::NotEqual)
    }

    /// Explain an [`TestOutcome::Error`] for operands of these types; `None` is
    /// a number. An offset below 0 stands for a subtraction.
    pub(crate) fn error(
        self,
        field: Option<&'static str>,
        other: Option<&'static str>,
    ) -> Option<ComparisonError> {
        let mut operands = [(field, self.field_offset), (other, self.other_offset)];
        let mut op = self.op;
        if self.exchanged {
            operands.reverse();
            op = op.swapped();
        }
        operands.into_iter().find_map(|(actual, offset)| {
            let function = match offset.signum() {
                1 => "+",
                -1 => "-",
                _ if self.is_numeric() => op.name(),
                _ => return None,
            };
            Some(ComparisonError {
                function,
                actual: actual?,
            })
        })
    }

    /// Decide from the numbers among the operands; `None` is any other value.
    fn decide(self, field: Option<Number>, other: Option<Number>) -> TestOutcome {
        let (Some(field), Some(other)) = (field, other) else {
            // Only `eq` and `neq` accept a value that is no number, and `+`
            // does not.
            let error = self.is_numeric()
                || (field.is_none() && self.field_offset != 0)
                || (other.is_none() && self.other_offset != 0);
            return if error {
                TestOutcome::Error
            } else {
                // Two values of which neither is a number are not compared here.
                (self.op == ComparisonOp::NotEqual && field.is_some() != other.is_some()).into()
            };
        };
        let (field, other) = (field.plus(self.field_offset), other.plus(self.other_offset));
        // CLIPS returns FALSE when the opposite relation holds. No relation
        // holds for NaN, so it makes every one of these but `eq` TRUE.
        let order = field.compare(other);
        let holds = match self.op {
            ComparisonOp::Equal => field.is_same(other),
            ComparisonOp::NotEqual => !field.is_same(other),
            ComparisonOp::NumericNotEqual => order != Some(Ordering::Equal),
            ComparisonOp::GreaterThan => !matches!(order, Some(Ordering::Less | Ordering::Equal)),
            ComparisonOp::LessThan => !matches!(order, Some(Ordering::Greater | Ordering::Equal)),
            ComparisonOp::GreaterOrEqual => order != Some(Ordering::Less),
            ComparisonOp::LessOrEqual => order != Some(Ordering::Greater),
        };
        holds.into()
    }
}

/// The type of a value for [`Comparison::error`].
pub(crate) fn non_number(value: &Value) -> Option<&'static str> {
    Number::of_value(value).is_none().then(|| value.type_name())
}

#[derive(Clone, Copy)]
enum Number {
    Integer(i64),
    Float(f64),
}

impl Number {
    fn of_value(value: &Value) -> Option<Self> {
        match value {
            Value::Integer(value) => Some(Self::Integer(*value)),
            Value::Float(value) => Some(Self::Float(*value)),
            _ => None,
        }
    }

    fn of_key(key: &AtomKey) -> Option<Self> {
        match key {
            AtomKey::Integer(value) => Some(Self::Integer(*value)),
            AtomKey::FloatBits(bits) => Some(Self::Float(f64::from_bits(*bits))),
            _ => None,
        }
    }

    /// CLIPS `+` with an INTEGER literal: INTEGER sums wrap.
    #[allow(clippy::cast_precision_loss)]
    fn plus(self, offset: i64) -> Self {
        match self {
            Self::Integer(value) => Self::Integer(value.wrapping_add(offset)),
            // Adding 0.0 would turn -0.0 into 0.0.
            Self::Float(value) if offset == 0 => Self::Float(value),
            Self::Float(value) => Self::Float(value + offset as f64),
        }
    }

    /// Same type and value, as `Value::structural_eq`.
    fn is_same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Integer(left), Self::Integer(right)) => left == right,
            (Self::Float(left), Self::Float(right)) => left.to_bits() == right.to_bits(),
            (Self::Integer(_), Self::Float(_)) | (Self::Float(_), Self::Integer(_)) => false,
        }
    }

    /// `None` if either is NaN. A mixed pair compares as FLOATs.
    #[allow(clippy::cast_precision_loss)]
    fn compare(self, other: Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Integer(left), Self::Integer(right)) => Some(left.cmp(&right)),
            (Self::Integer(left), Self::Float(right)) => (left as f64).partial_cmp(&right),
            (Self::Float(left), Self::Integer(right)) => left.partial_cmp(&(right as f64)),
            (Self::Float(left), Self::Float(right)) => left.partial_cmp(&right),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comparison(field_offset: i64, op: ComparisonOp, other_offset: i64) -> Comparison {
        Comparison::new(op, field_offset, other_offset)
    }

    #[test]
    fn equality_is_strict_and_the_other_functions_are_numeric() {
        let holds =
            |op, offset, other: Value| comparison(0, op, offset).holds(&Value::Integer(2), &other);
        assert!(holds(ComparisonOp::Equal, 1, Value::Integer(1)));
        assert!(!holds(ComparisonOp::Equal, 1, Value::Float(1.0)));
        assert!(holds(ComparisonOp::NotEqual, 1, Value::Float(1.0)));
        assert!(!holds(ComparisonOp::NumericNotEqual, 0, Value::Float(2.0)));
        assert!(holds(ComparisonOp::GreaterOrEqual, 0, Value::Float(2.0)));
        assert!(!holds(ComparisonOp::GreaterThan, 0, Value::Float(2.0)));
    }

    #[test]
    fn integer_sums_wrap_and_offsets_stay_on_their_operand() {
        let (min, max) = (Value::Integer(i64::MIN), Value::Integer(i64::MAX));
        assert!(comparison(1, ComparisonOp::LessThan, 0).holds(&max, &max));
        assert!(comparison(-1, ComparisonOp::GreaterThan, 0).holds(&min, &min));
        // 1.1 - 1 is not 0.1, although 1.1 is 0.1 + 1.
        let (field, other) = (Value::Float(1.1), Value::Float(0.1));
        assert!(comparison(-1, ComparisonOp::GreaterThan, 0).holds(&field, &other));
        assert!(!comparison(0, ComparisonOp::GreaterThan, 1).holds(&field, &other));
    }

    #[test]
    fn nan_makes_everything_but_equality_true() {
        let nan = Value::Float(f64::NAN);
        for op in [
            ComparisonOp::NumericNotEqual,
            ComparisonOp::GreaterThan,
            ComparisonOp::LessThan,
            ComparisonOp::GreaterOrEqual,
            ComparisonOp::LessOrEqual,
            ComparisonOp::NotEqual,
        ] {
            assert!(
                comparison(0, op, 1).holds(&Value::Integer(1), &nan),
                "{op:?}"
            );
            assert!(
                comparison(0, op, 1).holds(&nan, &Value::Integer(1)),
                "{op:?}"
            );
        }
        assert!(!comparison(0, ComparisonOp::Equal, 1).holds(&Value::Integer(1), &nan));
    }

    #[test]
    fn a_value_that_is_no_number_is_only_unequal_to_a_sum() {
        let text = Value::String(crate::FerricString::Ascii((*b"a").into()));
        let one = Value::Integer(1);
        for (op, expected) in [
            (ComparisonOp::Equal, TestOutcome::Fail),
            (ComparisonOp::NotEqual, TestOutcome::Pass),
            (ComparisonOp::NumericNotEqual, TestOutcome::Error),
            (ComparisonOp::GreaterOrEqual, TestOutcome::Error),
        ] {
            let sum_of = |field_offset, other_offset, field: &Value, other: &Value| {
                comparison(field_offset, op, other_offset).evaluate(field, other)
            };
            assert_eq!(sum_of(0, 1, &text, &one), expected, "{op:?}");
            assert_eq!(sum_of(1, 0, &one, &text), expected, "{op:?}");
            assert_eq!(comparison(0, op, 1).evaluate_multifield(&one), expected);
            // `(+ a 1)` is an error.
            for (field_offset, other_offset, field, other) in [
                (1, 0, &text, &one),
                (0, 1, &one, &text),
                (0, 1, &text, &text),
            ] {
                let outcome = sum_of(field_offset, other_offset, field, other);
                assert_eq!(outcome, TestOutcome::Error, "{op:?}");
                let types = [field, other].map(non_number);
                let error = comparison(field_offset, op, other_offset).error(types[0], types[1]);
                assert_eq!(error.map(|error| error.actual), Some("STRING"), "{op:?}");
            }
            assert_eq!(sum_of(0, 1, &Value::Void, &one), TestOutcome::Fail);
        }
    }

    #[test]
    fn an_error_names_the_first_function_that_was_written() {
        let (symbol, string) = (Some("SYMBOL"), Some("STRING"));
        let less = ComparisonOp::LessThan;
        for (comparison, field, other, expected) in [
            (Comparison::new(less, 0, 0), symbol, string, ("<", "SYMBOL")),
            (
                Comparison::exchanged(less, 0, 0),
                symbol,
                string,
                ("<", "STRING"),
            ),
            (
                Comparison::exchanged(less, 0, 0),
                symbol,
                None,
                ("<", "SYMBOL"),
            ),
            (Comparison::new(less, 1, -1), None, string, ("-", "STRING")),
            (
                Comparison::exchanged(less, 1, 0),
                symbol,
                None,
                ("+", "SYMBOL"),
            ),
            (
                Comparison::exchanged(less, 1, 0),
                symbol,
                string,
                ("<", "STRING"),
            ),
            (
                Comparison::new(ComparisonOp::Equal, 0, 1),
                symbol,
                string,
                ("+", "STRING"),
            ),
        ] {
            let error = comparison.error(field, other).unwrap();
            assert_eq!((error.function, error.actual), expected, "{comparison:?}");
        }
        let (one, two) = (Value::Integer(1), Value::Integer(2));
        assert!(Comparison::exchanged(less, 0, 0).holds(&two, &one));
        assert!(!Comparison::exchanged(less, 1, 1).holds(&one, &two));
    }
}
