//! Native forms of the comparisons in `:(...)` and `=(...)` field constraints.
//!
//! The loader replaces a call such as `(> (+ ?x 1) ?y)` with a [`Comparison`],
//! which an alpha or join test evaluates without the expression evaluator. A
//! comparison gives the result of the CLIPS 6.30 call and fails where the call
//! is an error.

use std::cmp::Ordering;

use crate::value::{AtomKey, Value};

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
}

impl Comparison {
    #[must_use]
    pub const fn new(op: ComparisonOp, field_offset: i64, other_offset: i64) -> Self {
        Self {
            op,
            field_offset,
            other_offset,
        }
    }

    /// Whether the call is TRUE for these operands. `Void` is no operand.
    #[must_use]
    pub fn holds(self, field: &Value, other: &Value) -> bool {
        !matches!((field, other), (Value::Void, _) | (_, Value::Void))
            && self.decide(Number::of_value(field), Number::of_value(other))
    }

    /// [`Self::holds`] with a constant as the other operand.
    pub(crate) fn holds_for_key(self, field: &Value, other: &AtomKey) -> bool {
        !matches!(field, Value::Void) && self.decide(Number::of_value(field), Number::of_key(other))
    }

    /// [`Self::holds`] for a field that is a multifield.
    pub(crate) fn holds_for_multifield(self, other: &Value) -> bool {
        !matches!(other, Value::Void) && self.decide(None, Number::of_value(other))
    }

    /// Whether the call is an error for these operands: `+` and every function but
    /// `eq` and `neq` require numbers. `None` is a field that is a multifield.
    pub(crate) fn is_error(self, field: Option<&Value>, other: &Value) -> bool {
        if matches!((field, other), (Some(Value::Void), _) | (_, Value::Void)) {
            return false;
        }
        let numeric = !matches!(self.op, ComparisonOp::Equal | ComparisonOp::NotEqual);
        (numeric || self.field_offset != 0) && field.and_then(Number::of_value).is_none()
            || (numeric || self.other_offset != 0) && Number::of_value(other).is_none()
    }

    /// Decide from the numbers among the operands; `None` is any other value.
    fn decide(self, field: Option<Number>, other: Option<Number>) -> bool {
        let (field, other) = match (field, other) {
            (Some(field), Some(other)) => {
                (field.plus(self.field_offset), other.plus(self.other_offset))
            }
            // Only `neq` accepts a value that is no number, and `+` does not.
            (Some(_), None) => return self.op == ComparisonOp::NotEqual && self.other_offset == 0,
            (None, Some(_)) => return self.op == ComparisonOp::NotEqual && self.field_offset == 0,
            (None, None) => return false,
        };
        // CLIPS returns FALSE when the opposite relation holds. No relation
        // holds for NaN, so it makes every one of these but `eq` TRUE.
        let order = field.compare(other);
        match self.op {
            ComparisonOp::Equal => field.is_same(other),
            ComparisonOp::NotEqual => !field.is_same(other),
            ComparisonOp::NumericNotEqual => order != Some(Ordering::Equal),
            ComparisonOp::GreaterThan => !matches!(order, Some(Ordering::Less | Ordering::Equal)),
            ComparisonOp::LessThan => !matches!(order, Some(Ordering::Greater | Ordering::Equal)),
            ComparisonOp::GreaterOrEqual => order != Some(Ordering::Less),
            ComparisonOp::LessOrEqual => order != Some(Ordering::Greater),
        }
    }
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
            (ComparisonOp::Equal, false),
            (ComparisonOp::NotEqual, true),
            (ComparisonOp::NumericNotEqual, false),
            (ComparisonOp::GreaterOrEqual, false),
        ] {
            assert_eq!(comparison(0, op, 1).holds(&text, &one), expected, "{op:?}");
            assert_eq!(comparison(1, op, 0).holds(&one, &text), expected, "{op:?}");
            assert_eq!(comparison(0, op, 1).holds_for_multifield(&one), expected);
            // `(+ a 1)` is an error.
            assert!(!comparison(1, op, 0).holds(&text, &one), "{op:?}");
            assert!(!comparison(0, op, 1).holds(&one, &text), "{op:?}");
            assert!(!comparison(0, op, 1).holds(&text, &text), "{op:?}");
            assert!(!comparison(0, op, 1).holds(&Value::Void, &one), "{op:?}");
        }
    }

    #[test]
    fn sums_and_numeric_functions_of_other_values_are_errors() {
        let text = Value::String(crate::FerricString::Ascii((*b"a").into()));
        let one = Value::Integer(1);
        for (op, numeric) in [
            (ComparisonOp::Equal, false),
            (ComparisonOp::NotEqual, false),
            (ComparisonOp::NumericNotEqual, true),
            (ComparisonOp::GreaterThan, true),
            (ComparisonOp::LessThan, true),
            (ComparisonOp::GreaterOrEqual, true),
            (ComparisonOp::LessOrEqual, true),
        ] {
            let error = |offset, other_offset, field: Option<&Value>, other| -> bool {
                comparison(offset, op, other_offset).is_error(field, other)
            };
            assert!(!error(1, 1, Some(&one), &Value::Float(1.0)), "{op:?}");
            assert_eq!(error(0, 1, Some(&text), &one), numeric, "{op:?}");
            assert_eq!(error(0, 1, None, &one), numeric, "{op:?}");
            assert_eq!(error(1, 0, Some(&one), &text), numeric, "{op:?}");
            assert!(error(1, 0, Some(&text), &one), "{op:?}");
            assert!(error(1, 0, None, &one), "{op:?}");
            assert!(error(0, 1, Some(&one), &text), "{op:?}");
            assert!(!error(1, 1, Some(&Value::Void), &text), "{op:?}");
            assert!(!error(1, 1, Some(&text), &Value::Void), "{op:?}");
        }
    }
}
