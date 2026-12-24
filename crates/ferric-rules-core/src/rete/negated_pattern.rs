//! The facts that a negated pattern matches.
//!
//! A join test that is an error matches nothing, except at a negated pattern:
//! there CLIPS 6.30 takes the error for a match (`drive.c`, `retract.c`), so the
//! fact blocks the token. It has not evaluated the rest of the join by then. Only
//! the equality tests must hold as well, because CLIPS finds the fact by them.

use std::ops::ControlFlow;

use super::{
    capture_join_matches, evaluate_join_fields, evaluate_pattern, first_split, ready_join_tests,
    SplitLengths,
};
use crate::alpha::get_slot_value;
use crate::beta::{JoinTest, JoinTestType};
use crate::binding::BindingSet;
use crate::fact::Fact;
use crate::sequence::{SequencePattern, SplitEvent, SplitView};
use crate::token::Token;
use crate::value::Value;

/// The field that a join test reads.
enum Field<'v> {
    Value(&'v Value),
    Capture(&'v [Value]),
}

#[derive(PartialEq, Eq)]
enum Outcome {
    Pass,
    Fail,
    Error,
}

/// Whether some join test can be an error, so that a negated pattern does not
/// match the same facts as a positive one.
pub(crate) fn can_be_error(tests: &[JoinTest]) -> bool {
    tests
        .iter()
        .any(|test| matches!(test.test_type, JoinTestType::Compare(_)))
}

/// Whether `fact` blocks `token` at a negated pattern: [`evaluate_pattern`] with
/// the errors of join tests as matches.
#[inline]
pub(super) fn evaluate_negated_pattern(
    fact: &Fact,
    token: &Token,
    tests: &[JoinTest],
    sequence: Option<&SequencePattern>,
) -> bool {
    match sequence {
        _ if !can_be_error(tests) => evaluate_pattern(fact, token, tests, sequence),
        Some(sequence) => first_blocking_split(fact, token, tests, sequence).is_some(),
        None => evaluate_negated_join(fact, token, tests),
    }
}

/// The capture lengths of the first split of `fact` that blocks `token` at a
/// negated pattern: [`first_split`] with the errors of join tests as matches.
pub(super) fn first_blocking_split(
    fact: &Fact,
    token: &Token,
    tests: &[JoinTest],
    sequence: &SequencePattern,
) -> Option<SplitLengths> {
    if !can_be_error(tests) {
        return first_split(fact, token, tests, sequence);
    }
    let bindings = &token.bindings;
    match sequence.search_with_prefix(
        fact,
        &mut |split, checked, complete| {
            ready_join_tests(split, checked, complete, tests)
                .all(|test| negated_split_can_match(split, bindings, tests, test))
        },
        &mut |event| match event {
            SplitEvent::Match(split) if negated_split_matches(split, bindings, tests) => {
                ControlFlow::Break(split.lengths.clone())
            }
            SplitEvent::Match(_) | SplitEvent::Step => ControlFlow::Continue(()),
        },
    ) {
        ControlFlow::Break(lengths) => Some(lengths),
        ControlFlow::Continue(()) => None,
    }
}

/// [`evaluate_negated_pattern`] for a pattern without a sequence plan.
pub(crate) fn evaluate_negated_join(fact: &Fact, token: &Token, tests: &[JoinTest]) -> bool {
    all_until_error(tests, |test| {
        let field = get_slot_value(fact, test.alpha_slot).map(Field::Value);
        evaluate_test(field, &token.bindings, test)
    })
}

/// Whether a complete split blocks the token with these bindings.
pub(crate) fn negated_split_matches(
    split: &SplitView<'_>,
    bindings: &BindingSet,
    tests: &[JoinTest],
) -> bool {
    all_until_error(tests, |test| {
        evaluate_test(split_field(split, test), bindings, test)
    })
}

/// Whether a split can still block the token, given that its fields for `test`,
/// one of `tests`, have just been placed. The failure of `test` decides nothing
/// if `test` or a test before it is an error, or may turn out to be one.
pub(crate) fn negated_split_can_match(
    split: &SplitView<'_>,
    bindings: &BindingSet,
    tests: &[JoinTest],
    test: &JoinTest,
) -> bool {
    match evaluate_test(split_field(split, test), bindings, test) {
        Outcome::Pass | Outcome::Error => true,
        Outcome::Fail if test.test_type == JoinTestType::Equal => false,
        Outcome::Fail => tests
            .iter()
            .take_while(|earlier| !std::ptr::eq(*earlier, test))
            .filter(|earlier| matches!(earlier.test_type, JoinTestType::Compare(_)))
            .any(|earlier| {
                let field = split_field(split, earlier);
                field.is_none() || evaluate_test(field, bindings, earlier) == Outcome::Error
            }),
    }
}

/// Whether every test passes, or passes up to an error after which only the
/// equality tests count.
fn all_until_error(tests: &[JoinTest], evaluate: impl Fn(&JoinTest) -> Outcome) -> bool {
    let mut error = false;
    for test in tests {
        if error && test.test_type != JoinTestType::Equal {
            continue;
        }
        match evaluate(test) {
            Outcome::Pass => {}
            Outcome::Fail => return false,
            Outcome::Error => error = true,
        }
    }
    true
}

/// The field of `test`, or `None` if it has not been placed.
fn split_field<'v>(split: &'v SplitView<'_>, test: &JoinTest) -> Option<Field<'v>> {
    match split.capture(test.alpha_slot) {
        // Read a capture in place: `get` would copy it.
        Some(values) => Some(Field::Capture(values)),
        None => split.get(test.alpha_slot).map(Field::Value),
    }
}

fn evaluate_test(field: Option<Field<'_>>, bindings: &BindingSet, test: &JoinTest) -> Outcome {
    let (Some(field), Some(other)) = (field, bindings.get(test.beta_var)) else {
        return Outcome::Fail;
    };
    let (passed, field) = match field {
        Field::Value(value) => (
            evaluate_join_fields(|_| Some(value), Some(bindings), std::slice::from_ref(test)),
            Some(value),
        ),
        Field::Capture(values) => (capture_join_matches(values, other, test.test_type), None),
    };
    match test.test_type {
        _ if passed => Outcome::Pass,
        JoinTestType::Compare(comparison) if comparison.is_error(field, other) => Outcome::Error,
        _ => Outcome::Fail,
    }
}
