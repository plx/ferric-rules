//! Private experiment for whole deffunction bodies. Only a checked program
//! can enter the dispatch loop. There is no bytecode decoder or saved program.

use smallvec::SmallVec;

use super::{
    add_operands, as_numeric, mul_operands, sub_operands, EvalError, RuntimeExpr, SourceSpan,
    Value, MAX_EXPRESSION_DEPTH,
};

const MAX_STEPS: usize = 4096;
const MAX_STACK: usize = 16;

#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    // Select the candidate for one host operation on this thread. Count
    // execution, including failed execution, independently from compilation.
    static ENTRIES: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn measure_entries<T>(f: impl FnOnce() -> T) -> (T, usize) {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ENTRIES.set(self.0);
        }
    }
    let _restore = Restore(ENTRIES.replace(Some(0)));
    (f(), ENTRIES.get().unwrap())
}

pub(super) fn enabled() -> bool {
    #[cfg(test)]
    return ENTRIES.get().is_some();
    #[cfg(not(test))]
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arithmetic {
    Add,
    Subtract,
    Multiply,
}

impl Arithmetic {
    fn name(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Subtract => "-",
            Self::Multiply => "*",
        }
    }

    fn apply(self, left: &Value, right: &Value, span: &SourceSpan) -> Result<Value, EvalError> {
        if let (Value::Integer(x), Value::Integer(y)) = (left, right) {
            return Ok(Value::Integer(match self {
                Self::Add => x.wrapping_add(*y),
                Self::Subtract => x.wrapping_sub(*y),
                Self::Multiply => x.wrapping_mul(*y),
            }));
        }
        // Use the same kernels even for two floats. The starting value of
        // each fold matters for signed zero. Never reevaluate an operand.
        let operands = [left, right]
            .into_iter()
            .map(|v| as_numeric(v, self.name(), Some(span)));
        match self {
            Self::Add => add_operands(operands),
            Self::Subtract => sub_operands(operands),
            Self::Multiply => mul_operands(operands),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Instruction {
    Argument(u16),
    Constant(u16),
    // CLIPS checks the first operand before evaluating the second.
    CheckLeft(Arithmetic, u16),
    Binary(Arithmetic, u16),
    Discard,
    Return { explicit: bool },
}

#[derive(Debug)]
pub(crate) struct Program {
    steps: Box<[Instruction]>,
    constants: Box<[Value]>,
    spans: Box<[SourceSpan]>,
    depth: usize,
}

#[derive(Default)]
struct Builder {
    steps: Vec<Instruction>,
    constants: Vec<Value>,
    spans: Vec<SourceSpan>,
}

impl Builder {
    fn emit(&mut self, op: Instruction) -> Option<()> {
        if self.steps.len() == MAX_STEPS {
            return None;
        }
        self.steps.push(op);
        Some(())
    }

    fn lower(&mut self, parameters: &[String], expr: &RuntimeExpr, depth: usize) -> Option<()> {
        if depth >= MAX_EXPRESSION_DEPTH {
            return None;
        }
        match expr {
            RuntimeExpr::Literal(value) => {
                let index = u16::try_from(self.constants.len()).ok()?;
                self.constants.push(value.clone());
                self.emit(Instruction::Constant(index))
            }
            RuntimeExpr::BoundVar { name, .. } => {
                let name = name.strip_prefix("$?").unwrap_or(name);
                // bind_callable_arguments writes aliases in declaration order.
                let index = parameters.iter().rposition(|p| p == name)?;
                self.emit(Instruction::Argument(u16::try_from(index).ok()?))
            }
            RuntimeExpr::Call {
                name,
                args,
                span: Some(span),
            } => {
                let [left, right] = args.as_slice() else {
                    return None;
                };
                let op = match name.as_str() {
                    "+" => Arithmetic::Add,
                    "-" => Arithmetic::Subtract,
                    "*" => Arithmetic::Multiply,
                    _ => return None,
                };
                let source = u16::try_from(self.spans.len()).ok()?;
                self.spans.push(span.clone());
                self.lower(parameters, left, depth + 1)?;
                self.emit(Instruction::CheckLeft(op, source))?;
                self.lower(parameters, right, depth + 1)?;
                self.emit(Instruction::Binary(op, source))
            }
            _ => None,
        }
    }

    /// Verify stack inputs, guarding order and table references before
    /// publishing code. Derive logical depth independently of stack usage.
    fn finish(self, arity: usize) -> Option<Program> {
        use Instruction::{Argument, Binary, CheckLeft, Constant, Discard, Return};
        let mut stack = SmallVec::<[(usize, Option<(Arithmetic, u16)>); 4]>::new();
        let mut depth = 0;
        let (last, body) = self.steps.split_last()?;
        let Return { explicit } = *last else {
            return None;
        };
        for &step in body {
            match step {
                Argument(index) if usize::from(index) < arity => stack.push((1, None)),
                Constant(index) if usize::from(index) < self.constants.len() => {
                    stack.push((1, None));
                }
                CheckLeft(op, source) => {
                    let span = self.spans.get(usize::from(source))?;
                    let (_, guard) = stack.last_mut()?;
                    if guard.is_some() || span.line == 0 || span.column == 0 {
                        return None;
                    }
                    *guard = Some((op, source));
                }
                Binary(op, source) => {
                    let (right, None) = stack.pop()? else {
                        return None;
                    };
                    let (left, guard) = stack.pop()?;
                    if guard != Some((op, source)) {
                        return None;
                    }
                    stack.push((left.max(right) + 1, None));
                }
                Discard if matches!(&stack[..], [(_, None)]) => stack.clear(),
                _ => return None,
            }
            if stack.len() > MAX_STACK {
                return None;
            }
            if let Some(&(height, _)) = stack.last() {
                depth = depth.max(height);
            }
        }
        let [(height, None)] = stack.as_slice() else {
            return None;
        };
        depth = depth.max(*height + usize::from(explicit));
        if depth > MAX_EXPRESSION_DEPTH || self.steps.len() > MAX_STEPS {
            return None;
        }
        Some(Program {
            steps: self.steps.into_boxed_slice(),
            constants: self.constants.into_boxed_slice(),
            spans: self.spans.into_boxed_slice(),
            depth,
        })
    }
}

impl Program {
    pub(crate) fn compile(parameters: &[String], body: &[RuntimeExpr]) -> Option<Self> {
        let (last, prefix) = body.split_last()?;
        let mut builder = Builder::default();
        for expression in prefix {
            builder.lower(parameters, expression, 0)?;
            builder.emit(Instruction::Discard)?;
        }
        // Only an explicit tail return is local to the program. Control
        // transfers inside an operand or earlier expression use the tree.
        let tail = match last {
            RuntimeExpr::Call { name, args, .. } if name == "return" => {
                let [value] = args.as_slice() else {
                    return None;
                };
                Some(value)
            }
            _ => None,
        };
        builder.lower(
            parameters,
            tail.unwrap_or(last),
            usize::from(tail.is_some()),
        )?;
        builder.emit(Instruction::Return {
            explicit: tail.is_some(),
        })?;
        builder.finish(parameters.len())
    }

    pub(super) fn fits(&self, caller_depth: usize) -> bool {
        caller_depth <= MAX_EXPRESSION_DEPTH - self.depth
    }

    pub(super) fn execute(&self, arguments: &[Value]) -> Result<Value, EvalError> {
        #[cfg(test)]
        ENTRIES.set(Some(ENTRIES.get().unwrap() + 1));

        let mut stack = SmallVec::<[Value; 4]>::new();
        for &step in &self.steps {
            match step {
                Instruction::Argument(i) => stack.push(arguments[usize::from(i)].clone()),
                Instruction::Constant(i) => stack.push(self.constants[usize::from(i)].clone()),
                Instruction::CheckLeft(op, source) => {
                    let span = &self.spans[usize::from(source)];
                    as_numeric(stack.last().unwrap(), op.name(), Some(span))?;
                }
                Instruction::Binary(op, source) => {
                    let right = stack.pop().unwrap();
                    let left = stack.last_mut().unwrap();
                    *left = op.apply(left, &right, &self.spans[usize::from(source)])?;
                }
                Instruction::Discard => {
                    stack.pop();
                }
                Instruction::Return { .. } => return Ok(stack.pop().unwrap()),
            }
        }
        unreachable!("only validated programs execute")
    }
}
