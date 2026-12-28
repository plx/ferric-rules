use super::Arithmetic::{Add, Subtract};
use super::Instruction::{Argument, Binary, CheckLeft, Constant, Discard, Return};
use super::{
    Builder, Instruction, Program, SourceSpan, MAX_EXPRESSION_DEPTH, MAX_STACK, MAX_STEPS,
};
use crate::Value;

const DONE: Instruction = Return { explicit: false };

fn plan(steps: Vec<Instruction>) -> Builder {
    Builder {
        steps,
        constants: vec![Value::Integer(1)],
        spans: vec![SourceSpan {
            line: 1,
            column: 29,
        }],
    }
}

#[test]
fn the_verifier_rejects_invalid_references_and_uninitialized_inputs() {
    for steps in [
        vec![],
        vec![DONE],
        vec![Argument(0)],
        vec![Argument(0), DONE, DONE],
        vec![Argument(1), DONE],
        vec![Constant(1), DONE],
        vec![Discard, Argument(0), DONE],
        vec![Argument(0), Constant(0), DONE],
        vec![CheckLeft(Add, 0), Constant(0), Binary(Add, 0), DONE],
        vec![Argument(0), CheckLeft(Add, 0), Binary(Add, 0), DONE],
        vec![Argument(0), CheckLeft(Add, 0), DONE],
        vec![Argument(0), Constant(0), Binary(Add, 0), DONE],
        vec![
            Argument(0),
            CheckLeft(Add, 1),
            Constant(0),
            Binary(Add, 1),
            DONE,
        ],
        vec![
            Argument(0),
            CheckLeft(Add, 0),
            Constant(0),
            Binary(Subtract, 0),
            DONE,
        ],
    ] {
        assert!(plan(steps).finish(1).is_none());
    }
    let mut code = plan(vec![
        Argument(0),
        CheckLeft(Add, 0),
        Constant(0),
        Binary(Add, 0),
        DONE,
    ]);
    code.spans[0].line = 0;
    assert!(code.finish(1).is_none());
}

#[test]
fn stack_space_and_logical_depth_have_independent_limits() {
    let left_associative = |count, tail| {
        let mut steps = vec![Argument(0)];
        for _ in 1..count {
            steps.extend([CheckLeft(Add, 0), Constant(0), Binary(Add, 0)]);
        }
        steps.push(tail);
        plan(steps).finish(1)
    };
    let program = left_associative(MAX_EXPRESSION_DEPTH, DONE).unwrap();
    assert!(program.fits(0));
    assert!(!program.fits(1));
    assert!(left_associative(MAX_EXPRESSION_DEPTH, Return { explicit: true }).is_none());
    assert!(left_associative(MAX_EXPRESSION_DEPTH + 1, DONE).is_none());

    for n in [MAX_STACK, MAX_STACK + 1] {
        let mut steps = [Argument(0), CheckLeft(Add, 0)].repeat(n - 1);
        steps.push(Constant(0));
        steps.extend(std::iter::repeat_n(Binary(Add, 0), n - 1));
        steps.push(DONE);
        assert_eq!(plan(steps).finish(1).is_some(), n == MAX_STACK);
    }
    let mut steps = [Argument(0), Discard].repeat(MAX_STEPS / 2);
    steps.extend([Constant(0), DONE]);
    assert!(plan(steps).finish(1).is_none());
}

#[test]
fn the_definition_shares_one_program_across_resets() {
    let mut engine = crate::Engine::with_rules("(deffunction increment (?x) (+ ?x 1))").unwrap();
    let main = engine.module_registry.main_module_id();
    let entry = std::sync::Arc::clone(engine.functions.entry(main, "increment").unwrap());
    let program = entry.instructions(&mut engine).unwrap().unwrap();
    engine.reset().unwrap();
    assert!(std::ptr::eq(
        program,
        engine
            .functions
            .entry(main, "increment")
            .cloned()
            .unwrap()
            .instructions(&mut engine)
            .unwrap()
            .unwrap()
    ));
    assert_eq!(program.depth, 2);
    eprintln!(
        "{} steps, {} B instructions, {} B constants, {} B locations, {} B program header",
        program.steps.len(),
        std::mem::size_of_val(&*program.steps),
        std::mem::size_of_val(&*program.constants),
        std::mem::size_of_val(&*program.spans),
        std::mem::size_of::<Program>()
    );
}
