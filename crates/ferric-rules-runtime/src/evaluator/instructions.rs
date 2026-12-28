//! Private experiment for whole deffunction bodies and counted RHS loops.
//! Only a checked program can enter the dispatch loop. There is no bytecode
//! decoder or saved program.

use smallvec::SmallVec;

use super::{
    add_operands, as_numeric, boolean, is_truthy, mod_numeric, mul_operands, sub_operands,
    BodyAction, EvalContext, EvalError, NumericComparison, RuntimeExpr, SourceSpan, Value,
    MAX_EXPRESSION_DEPTH,
};

const MAX_STEPS: usize = 4096;
const MAX_SLOTS: usize = u64::BITS as usize;
const MAX_STACK: usize = 16;
type Slots = SmallVec<[Option<Value>; 2]>;

pub(crate) mod counted;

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

pub(crate) fn enabled() -> bool {
    #[cfg(test)]
    return ENTRIES.get().is_some();
    #[cfg(not(test))]
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Add,
    Subtract,
    Multiply,
    Modulo,
    Compare(NumericComparison),
}

impl Operation {
    fn parse(name: &str) -> Option<Self> {
        use NumericComparison::{Equal, Greater, GreaterOrEqual, Less, LessOrEqual, NotEqual};
        Some(match name {
            "+" => Self::Add,
            "-" => Self::Subtract,
            "*" => Self::Multiply,
            "mod" => Self::Modulo,
            ">" => Self::Compare(Greater),
            "<" => Self::Compare(Less),
            ">=" => Self::Compare(GreaterOrEqual),
            "<=" => Self::Compare(LessOrEqual),
            "=" => Self::Compare(Equal),
            "!=" | "<>" => Self::Compare(NotEqual),
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        use NumericComparison::{Equal, Greater, GreaterOrEqual, Less, LessOrEqual, NotEqual};
        match self {
            Self::Add => "+",
            Self::Subtract => "-",
            Self::Multiply => "*",
            Self::Modulo => "mod",
            Self::Compare(Greater) => ">",
            Self::Compare(Less) => "<",
            Self::Compare(GreaterOrEqual) => ">=",
            Self::Compare(LessOrEqual) => "<=",
            Self::Compare(Equal) => "=",
            Self::Compare(NotEqual) => "!=",
        }
    }

    fn apply(
        self,
        ctx: &mut EvalContext<'_>,
        left: &Value,
        right: &Value,
        span: &SourceSpan,
    ) -> Result<Value, EvalError> {
        // Use the same kernels even for two floats. The starting value of
        // each fold matters for signed zero. Never reevaluate an operand.
        let numeric = |v: &Value| as_numeric(v, self.name(), Some(span));
        let operands = [left, right].into_iter().map(numeric);
        match (self, left, right) {
            (Self::Add, Value::Integer(x), Value::Integer(y)) => {
                Ok(Value::Integer(x.wrapping_add(*y)))
            }
            (Self::Subtract, Value::Integer(x), Value::Integer(y)) => {
                Ok(Value::Integer(x.wrapping_sub(*y)))
            }
            (Self::Multiply, Value::Integer(x), Value::Integer(y)) => {
                Ok(Value::Integer(x.wrapping_mul(*y)))
            }
            (Self::Add, _, _) => add_operands(operands),
            (Self::Subtract, _, _) => sub_operands(operands),
            (Self::Multiply, _, _) => mul_operands(operands),
            (Self::Modulo, _, _) => mod_numeric(numeric(left)?, numeric(right)?, Some(span)),
            (Self::Compare(relation), _, _) => Ok(boolean(
                ctx,
                relation.matches(&numeric(left)?, &numeric(right)?),
            )),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Instruction {
    Read(u16),
    Store(u16),
    Constant(u16),
    // CLIPS checks the first operand before evaluating the second.
    CheckLeft(Operation, u16),
    Binary(Operation, u16),
    BranchFalse(u16),
    Jump(u16),
    False,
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
    locals: Vec<String>,
}

impl Builder {
    fn emit(&mut self, op: Instruction) -> Option<()> {
        if self.steps.len() == MAX_STEPS {
            return None;
        }
        self.steps.push(op);
        Some(())
    }

    fn slot(&mut self, parameters: &[String], name: &str) -> Option<u16> {
        let name = name.strip_prefix("$?").unwrap_or(name);
        // bind_callable_arguments writes aliases in declaration order.
        if let Some(index) = parameters.iter().rposition(|p| p == name) {
            return u16::try_from(index).ok();
        }
        let index = self
            .locals
            .iter()
            .position(|p| p == name)
            .unwrap_or_else(|| {
                self.locals.push(name.to_owned());
                self.locals.len() - 1
            });
        let slot = parameters.len() + index;
        if slot >= MAX_SLOTS {
            return None;
        }
        u16::try_from(slot).ok()
    }

    fn begin_sequence(&mut self, len: usize) -> Option<()> {
        // eval_progn interns FALSE before evaluating any actions. This is
        // visible in a snapshot even when a later action replaces the result.
        if len != 1 {
            self.emit(Instruction::False)?;
            if len > 1 {
                self.emit(Instruction::Discard)?;
            }
        }
        Some(())
    }

    fn arm(&mut self, parameters: &[String], body: &[BodyAction], depth: usize) -> Option<()> {
        self.begin_sequence(body.len())?;
        for (index, (_, expr)) in body.iter().enumerate() {
            if index != 0 {
                self.emit(Instruction::Discard)?;
            }
            // Leave deferred translation and its possible errors to the tree.
            self.lower(parameters, expr.as_deref()?, depth)?;
        }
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
                let slot = self.slot(parameters, name)?;
                self.emit(Instruction::Read(slot))
            }
            RuntimeExpr::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                self.lower(parameters, condition, depth + 1)?;
                let branch = self.steps.len();
                self.emit(Instruction::BranchFalse(0))?;
                self.arm(parameters, then_branch, depth + 1)?;
                let jump = self.steps.len();
                self.emit(Instruction::Jump(0))?;
                self.steps[branch] =
                    Instruction::BranchFalse(u16::try_from(self.steps.len()).ok()?);
                self.arm(parameters, else_branch, depth + 1)?;
                self.steps[jump] = Instruction::Jump(u16::try_from(self.steps.len()).ok()?);
                Some(())
            }
            RuntimeExpr::Call { name, args, .. } if name == "bind" => {
                let [RuntimeExpr::BoundVar { name, .. }, value] = args.as_slice() else {
                    return None;
                };
                self.lower(parameters, value, depth + 1)?;
                let slot = self.slot(parameters, name)?;
                self.emit(Instruction::Store(slot))
            }
            RuntimeExpr::Call {
                name,
                args,
                span: Some(span),
            } => {
                let [left, right] = args.as_slice() else {
                    return None;
                };
                let op = Operation::parse(name)?;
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

    /// Each arm has to leave one result without consuming or overwriting
    /// anything on the enclosing operand stack. The only legal jump is the
    /// one just before the else arm. Validate each instruction exactly once.
    fn block(
        &self,
        mut pc: usize,
        end: usize,
        slots: usize,
        initialized: &mut u64,
        base: usize,
        nesting: usize,
    ) -> Option<(usize, usize)> {
        use Instruction::{
            Binary, BranchFalse, CheckLeft, Constant, Discard, False, Jump, Read, Store,
        };
        if nesting >= MAX_EXPRESSION_DEPTH {
            return None;
        }
        let mut stack = SmallVec::<[(usize, Option<(Operation, u16)>); 4]>::new();
        let mut depth = 0;
        while pc < end {
            let step = self.steps[pc];
            pc += 1;
            match step {
                Read(i) if usize::from(i) < slots && *initialized & (1 << i) != 0 => {
                    stack.push((1, None));
                }
                Store(i) if usize::from(i) < slots => {
                    let (height, None) = stack.last_mut()? else {
                        return None;
                    };
                    *initialized |= 1 << i;
                    *height += 1;
                }
                False => stack.push((1, None)),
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
                BranchFalse(target) => {
                    let (condition, None) = stack.pop()? else {
                        return None;
                    };
                    let otherwise = usize::from(target);
                    if otherwise <= pc + 1 || otherwise >= end {
                        return None;
                    }
                    let Jump(join) = self.steps[otherwise - 1] else {
                        return None;
                    };
                    let join = usize::from(join);
                    if join <= otherwise || join > end {
                        return None;
                    }
                    let pending = base + stack.len();
                    let mut taken = *initialized;
                    let (yes, _) =
                        self.block(pc, otherwise - 1, slots, &mut taken, pending, nesting + 1)?;
                    let (no, _) =
                        self.block(otherwise, join, slots, initialized, pending, nesting + 1)?;
                    *initialized &= taken;
                    stack.push((condition.max(yes).max(no) + 1, None));
                    pc = join;
                }
                Discard if matches!(&stack[..], [(_, None)]) => stack.clear(),
                _ => return None,
            }
            if base + stack.len() > MAX_STACK {
                return None;
            }
            if let Some(&(height, _)) = stack.last() {
                depth = depth.max(height);
            }
        }
        let [(height, None)] = stack.as_slice() else {
            return None;
        };
        Some((depth, *height))
    }

    fn finish(self, arity: usize) -> Option<Program> {
        let slots = arity.checked_add(self.locals.len())?;
        if slots > MAX_SLOTS || self.steps.len() > MAX_STEPS {
            return None;
        }
        let (last, body) = self.steps.split_last()?;
        let Instruction::Return { explicit } = *last else {
            return None;
        };
        let mut initialized = (0..arity).fold(0_u64, |mask, index| mask | (1 << index));
        let (depth, last) = self.block(0, body.len(), slots, &mut initialized, 0, 0)?;
        let depth = depth.max(last + usize::from(explicit));
        if depth > MAX_EXPRESSION_DEPTH {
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
        if parameters.len() > MAX_SLOTS {
            return None;
        }
        let (last, prefix) = body.split_last()?;
        let mut builder = Builder::default();
        builder.begin_sequence(body.len())?;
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

    pub(super) fn execute(
        &self,
        ctx: &mut EvalContext<'_>,
        arguments: &[Value],
    ) -> Result<Value, EvalError> {
        #[cfg(test)]
        ENTRIES.set(Some(ENTRIES.get().unwrap() + 1));

        self.evaluate(ctx, arguments, &mut Slots::new())
    }

    fn evaluate(
        &self,
        ctx: &mut EvalContext<'_>,
        arguments: &[Value],
        locals: &mut Slots,
    ) -> Result<Value, EvalError> {
        let mut stack = SmallVec::<[Value; 4]>::new();
        // A read of an untouched argument borrows its original value. A
        // counted loop supplies its complete frame in locals instead.
        let mut pc = 0;
        loop {
            let step = self.steps[pc];
            pc += 1;
            match step {
                Instruction::Read(i) => {
                    let index = usize::from(i);
                    let value = locals
                        .get(index)
                        .and_then(Option::as_ref)
                        .unwrap_or_else(|| &arguments[index]);
                    stack.push(value.clone());
                }
                Instruction::Store(i) => {
                    let index = usize::from(i);
                    if index >= locals.len() {
                        locals.resize_with(index + 1, || None);
                    }
                    locals[index] = Some(stack.last().unwrap().clone());
                }
                Instruction::False => stack.push(boolean(ctx, false)),
                Instruction::BranchFalse(target) => {
                    if !is_truthy(&stack.pop().unwrap(), &ctx.engine.symbol_table) {
                        pc = usize::from(target);
                    }
                }
                Instruction::Jump(target) => pc = usize::from(target),
                Instruction::Constant(i) => stack.push(self.constants[usize::from(i)].clone()),
                Instruction::CheckLeft(op, source) => {
                    let span = &self.spans[usize::from(source)];
                    as_numeric(stack.last().unwrap(), op.name(), Some(span))?;
                }
                Instruction::Binary(op, source) => {
                    let right = stack.pop().unwrap();
                    let left = stack.last_mut().unwrap();
                    *left = op.apply(ctx, left, &right, &self.spans[usize::from(source)])?;
                }
                Instruction::Discard => {
                    stack.pop();
                }
                Instruction::Return { .. } => return Ok(stack.pop().unwrap()),
            }
        }
    }
}
