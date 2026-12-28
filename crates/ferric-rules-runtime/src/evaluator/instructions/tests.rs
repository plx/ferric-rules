use super::Instruction::{
    Binary, BranchFalse, CheckLeft, Constant, Discard, Jump, Read, Return, Store,
};
use super::Operation::{Add, Subtract};
use super::{
    Builder, Instruction, Program, SourceSpan, MAX_EXPRESSION_DEPTH, MAX_STACK, MAX_STEPS,
};
use crate::Value;

const DONE: Instruction = Return { explicit: false };

fn plan(steps: Vec<Instruction>) -> Builder {
    Builder {
        steps,
        locals: Vec::new(),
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
        vec![Read(0)],
        vec![Read(0), DONE, DONE],
        vec![Read(1), DONE],
        vec![Constant(1), DONE],
        vec![Discard, Read(0), DONE],
        vec![Read(0), Constant(0), DONE],
        vec![CheckLeft(Add, 0), Constant(0), Binary(Add, 0), DONE],
        vec![Read(0), CheckLeft(Add, 0), Binary(Add, 0), DONE],
        vec![Read(0), CheckLeft(Add, 0), DONE],
        vec![Read(0), Constant(0), Binary(Add, 0), DONE],
        vec![
            Read(0),
            CheckLeft(Add, 1),
            Constant(0),
            Binary(Add, 1),
            DONE,
        ],
        vec![
            Read(0),
            CheckLeft(Add, 0),
            Constant(0),
            Binary(Subtract, 0),
            DONE,
        ],
    ] {
        assert!(plan(steps).finish(1).is_none());
    }
    let mut code = plan(vec![
        Read(0),
        CheckLeft(Add, 0),
        Constant(0),
        Binary(Add, 0),
        DONE,
    ]);
    code.spans[0].line = 0;
    assert!(code.finish(1).is_none());
}

#[test]
fn only_forward_structured_branches_with_one_result_can_execute() {
    let valid = vec![Read(0), BranchFalse(4), Read(0), Jump(5), Constant(0), DONE];
    assert_eq!(plan(valid.clone()).finish(1).unwrap().depth, 2);
    for (i, op) in [
        (1, BranchFalse(0)),
        (1, BranchFalse(1)),
        (1, BranchFalse(3)),
        (1, BranchFalse(5)),
        (1, BranchFalse(u16::MAX)),
        (2, Discard),
        (3, Read(0)),
        (3, Jump(0)),
        (3, Jump(4)),
        (3, Jump(6)),
        (3, Jump(u16::MAX)),
        (4, Jump(5)),
        (4, Store(0)),
        (4, Read(1)),
    ] {
        let mut bad = valid.clone();
        bad[i] = op;
        assert!(plan(bad).finish(1).is_none(), "{i} {op:?}");
    }
}

#[test]
fn a_local_must_be_initialized_on_every_incoming_path() {
    let mut code = plan(vec![
        Read(0),
        BranchFalse(5),
        Constant(0),
        Store(1),
        Jump(7),
        Read(0),
        Store(1),
        Discard,
        Read(1),
        DONE,
    ]);
    code.locals.push("x".to_owned());
    for (then_slot, else_slot) in [(1, 0), (0, 1), (1, 2), (2, 1)] {
        let mut other = plan(code.steps.clone());
        other.locals.clone_from(&code.locals);
        other.steps[3] = Store(then_slot);
        other.steps[6] = Store(else_slot);
        assert!(other.finish(1).is_none());
    }
    assert_eq!(code.finish(1).unwrap().depth, 3);
    assert!(plan(vec![Read(63), DONE]).finish(64).is_some());
    assert!(plan(vec![Read(64), DONE]).finish(65).is_none());
}

#[test]
fn branches_preserve_enclosing_stack_and_discarded_expression_limits() {
    for n in [MAX_STACK, MAX_STACK + 1] {
        let mut steps = [Read(0), CheckLeft(Add, 0)].repeat(n - 1);
        let pc = u16::try_from(steps.len()).unwrap();
        steps.extend([
            Read(0),
            BranchFalse(pc + 4),
            Read(0),
            Jump(pc + 5),
            Constant(0),
        ]);
        steps.extend(std::iter::repeat_n(Binary(Add, 0), n - 1));
        steps.push(DONE);
        assert_eq!(plan(steps).finish(1).is_some(), n == MAX_STACK);
    }
    for n in [MAX_EXPRESSION_DEPTH - 2, MAX_EXPRESSION_DEPTH - 1] {
        let mut steps = vec![Read(0), BranchFalse(0), Constant(0)];
        steps.extend(std::iter::repeat_n(Store(0), n));
        steps.extend([Discard, Read(0)]);
        let pc = u16::try_from(steps.len()).unwrap();
        steps[1] = BranchFalse(pc + 1);
        steps.extend([Jump(pc + 2), Read(0), DONE]);
        assert_eq!(
            plan(steps).finish(1).is_some(),
            n + 2 == MAX_EXPRESSION_DEPTH
        );
    }
}

#[test]
fn stack_space_and_logical_depth_have_independent_limits() {
    let left_associative = |count, tail| {
        let mut steps = vec![Read(0)];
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
        let mut steps = [Read(0), CheckLeft(Add, 0)].repeat(n - 1);
        steps.push(Constant(0));
        steps.extend(std::iter::repeat_n(Binary(Add, 0), n - 1));
        steps.push(DONE);
        assert_eq!(plan(steps).finish(1).is_some(), n == MAX_STACK);
    }
    let mut steps = [Read(0), Discard].repeat(MAX_STEPS / 2);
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
