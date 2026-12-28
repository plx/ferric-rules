//! Counted RHS regions. Only the outer loop enters from the action dispatcher.
//! Bounds, conditions and assignment operands share the expression interpreter.
//! Direct action `if` and `bind` evaluate their operands at the original depth.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;

use ferric_rules_parser::{Action, ActionExpr};
use smallvec::SmallVec;

use super::{
    is_truthy, BodyAction, Builder, EvalContext, Instruction, Program, RuntimeExpr, Slots,
    SourceSpan, Value, MAX_EXPRESSION_DEPTH, MAX_SLOTS, MAX_STEPS,
};
use crate::actions::{counted_bounds, ActionError};
use crate::evaluator::consume_action_loop_iteration;

/// Indexed by top-level action. A rule without an eligible loop needs no heap
/// storage for the experiment. This table lives in the derived activation layout.
#[derive(Clone, Debug)]
pub(crate) struct Plans(Option<Arc<[(usize, Region)]>>);

impl Plans {
    pub(crate) fn compile(actions: &[Action], expressions: &[Option<RuntimeExpr>]) -> Self {
        let mut plans = Vec::new();
        for (i, action) in actions.iter().enumerate() {
            if action.call.name != "loop-for-count" {
                continue;
            }
            let expr = match expressions.get(i).and_then(Option::as_ref) {
                Some(RuntimeExpr::Call { args, .. }) => args.first(),
                other => other,
            };
            if let Some(region) = expr.and_then(Compiler::compile) {
                plans.push((i, region));
            }
        }
        Self((!plans.is_empty()).then(|| Arc::from(plans)))
    }

    pub(crate) fn at(&self, index: usize) -> Option<&Region> {
        let plans = self.0.as_ref()?;
        let i = plans.binary_search_by_key(&index, |(key, _)| *key).ok()?;
        Some(&plans[i].1)
    }
}

#[derive(Debug)]
enum Step {
    Enter {
        first: Program,
        last: Program,
        index: Option<u16>,
        span: Option<SourceSpan>,
        exit: usize,
    },
    Next(usize),
    Assign(u16, Program),
    Unless(Program, usize),
    Jump(usize),
}

#[derive(Debug, Default)]
pub(crate) struct Region {
    steps: Vec<Step>,
    names: Vec<String>,
    /// Non-index reads and writes must be bound before the loop starts.
    inputs: u64,
    writes: u64,
    depth: usize,
}

#[derive(Default)]
struct Compiler {
    region: Region,
    symbols: Builder,
    active: u64,
    expression_steps: usize,
}

impl Compiler {
    fn compile(expr: &RuntimeExpr) -> Option<Region> {
        let mut compiler = Self::default();
        compiler.counted(expr, 0)?;
        compiler.region.names = compiler.symbols.locals;
        Some(compiler.region)
    }

    fn emit(&mut self, step: Step) -> Option<usize> {
        let here = self.region.steps.len();
        if here + self.expression_steps >= MAX_STEPS {
            return None;
        }
        self.region.steps.push(step);
        Some(here)
    }

    fn write(&mut self, slot: u16) -> Option<()> {
        if self.active & (1 << slot) != 0 {
            return None;
        }
        self.region.writes |= 1 << slot;
        self.region.inputs |= 1 << slot;
        Some(())
    }

    fn expression(&mut self, expr: &RuntimeExpr) -> Option<Program> {
        // All operands share one numbering. The input guard supplies the
        // external values and Enter supplies any active counter before a read.
        let mut code = std::mem::take(&mut self.symbols);
        code.lower(&[], expr, 0)?;
        code.emit(Instruction::Return { explicit: false })?;
        self.symbols.locals = std::mem::take(&mut code.locals);
        for step in &code.steps {
            match *step {
                Instruction::Read(slot) => self.region.inputs |= (1 << slot) & !self.active,
                Instruction::Store(slot) => self.write(slot)?,
                _ => {}
            }
        }
        let program = code.finish(self.symbols.locals.len())?;
        self.region.depth = self.region.depth.max(program.depth);
        self.expression_steps += program.steps.len();
        Some(program)
    }

    fn counted(&mut self, expr: &RuntimeExpr, level: usize) -> Option<()> {
        let RuntimeExpr::LoopForCount {
            var_name,
            start,
            end,
            body,
            span,
        } = expr
        else {
            return None;
        };
        // The loop's own name still means its outer binding in both bounds.
        let first = self.expression(start)?;
        let last = self.expression(end)?;
        let outer = self.active;
        let index = if let Some(name) = var_name {
            if name.starts_with("$?") {
                return None;
            }
            let slot = self.symbols.slot(&[], name)?;
            self.active |= 1 << slot;
            Some(slot)
        } else {
            None
        };
        let head = self.emit(Step::Enter {
            first,
            last,
            index,
            span: span.clone(),
            exit: 0,
        })?;
        self.body(body, level + 1)?;
        self.active = outer;
        let next = self.emit(Step::Next(head))?;
        let Step::Enter { exit, .. } = &mut self.region.steps[head] else {
            unreachable!()
        };
        *exit = next + 1;
        Some(())
    }

    fn body(&mut self, actions: &[BodyAction], level: usize) -> Option<()> {
        if level > MAX_EXPRESSION_DEPTH {
            return None;
        }
        for (source, translated) in actions {
            match (source, translated.as_deref()?) {
                (ActionExpr::FunctionCall(call), RuntimeExpr::Call { name, args, .. })
                    if call.name == "bind" && name == "bind" =>
                {
                    let [ActionExpr::Variable(target, _), value] = call.args.as_slice() else {
                        return None;
                    };
                    if crate::builtin_validation::is_expansion(value) {
                        return None;
                    }
                    let [RuntimeExpr::BoundVar { name, .. }, value] = args.as_slice() else {
                        return None;
                    };
                    if name != target {
                        return None;
                    }
                    let slot = self.symbols.slot(&[], name)?;
                    self.write(slot)?;
                    let operand = self.expression(value)?;
                    self.emit(Step::Assign(slot, operand))?;
                }
                (
                    ActionExpr::If { .. },
                    RuntimeExpr::If {
                        condition,
                        then_branch,
                        else_branch,
                        ..
                    },
                ) => {
                    let test = self.expression(condition)?;
                    let branch = self.emit(Step::Unless(test, 0))?;
                    self.body(then_branch, level + 1)?;
                    let jump = self.emit(Step::Jump(0))?;
                    let Step::Unless(_, otherwise) = &mut self.region.steps[branch] else {
                        unreachable!()
                    };
                    *otherwise = jump + 1;
                    self.body(else_branch, level + 1)?;
                    self.region.steps[jump] = Step::Jump(self.region.steps.len());
                }
                (ActionExpr::LoopForCount { .. }, nested) => self.counted(nested, level)?,
                _ => return None,
            }
        }
        Some(())
    }
}

/// The mutable state of one entry. Saved slots implement shadowing even for
/// nested loops that use the same name. An error unwinds them before writeback.
struct Counter {
    remaining: RangeInclusive<i64>,
    saved: Option<(u16, Option<Value>)>,
}

#[derive(Default)]
struct Frame {
    slots: Slots,
    counters: SmallVec<[Counter; 2]>,
}

impl Frame {
    fn leave(&mut self) {
        if let Some((slot, previous)) = self.counters.pop().unwrap().saved {
            self.slots[usize::from(slot)] = previous;
        }
    }

    fn advance(
        &mut self,
        ctx: &mut EvalContext<'_>,
        span: Option<&SourceSpan>,
    ) -> Result<bool, ActionError> {
        let counter = self.counters.last_mut().unwrap();
        let Some(value) = counter.remaining.next() else {
            self.leave();
            return Ok(false);
        };
        consume_action_loop_iteration(&ctx.engine.config, "loop-for-count", span.cloned())?;
        if let Some((slot, _)) = &counter.saved {
            self.slots[usize::from(*slot)] = Some(Value::Integer(value));
        }
        Ok(true)
    }
}

impl Region {
    /// None declines the entire region before its first operand. After entry
    /// every result, including a type miss or exhausted budget, is final.
    pub(crate) fn try_execute(
        &self,
        ctx: &mut EvalContext<'_>,
        locals: &mut HashMap<String, Value>,
    ) -> Option<Result<(), ActionError>> {
        // Leave room for all lexical names in the original VarMap. Its first
        // index beyond u16::MAX would have failed at the point of introduction.
        if ctx.expression_depth > MAX_EXPRESSION_DEPTH - self.depth
            || ctx.var_map.len() > usize::from(u16::MAX) + 1 - MAX_SLOTS
            || ctx.engine.halted_by_condition
        {
            return None;
        }
        let mut frame = Frame::default();
        for (i, name) in self.names.iter().enumerate() {
            let value = if self.inputs & (1 << i) == 0 {
                None
            } else if let Some(value) = locals.get(name) {
                Some(value.clone())
            } else if self.writes & (1 << i) != 0 {
                // This pilot only mutates preexisting RHS locals.
                return None;
            } else {
                let symbol = ctx
                    .engine
                    .symbol_table
                    .find_symbol(name, ctx.engine.config.string_encoding)?;
                let id = ctx.var_map.lookup(symbol)?;
                Some((**ctx.bindings.get(id)?).clone())
            };
            frame.slots.push(value);
        }
        #[cfg(test)]
        super::ENTRIES.set(Some(super::ENTRIES.get().unwrap() + 1));

        let result = self.run(ctx, &mut frame);
        while !frame.counters.is_empty() {
            frame.leave();
        }
        for (i, name) in self.names.iter().enumerate() {
            if self.writes & (1 << i) != 0 {
                *locals.get_mut(name).unwrap() = frame.slots[i].take().unwrap();
            }
        }
        Some(result)
    }

    fn run(&self, ctx: &mut EvalContext<'_>, frame: &mut Frame) -> Result<(), ActionError> {
        let mut pc = 0;
        while pc < self.steps.len() {
            let step = &self.steps[pc];
            pc += 1;
            match step {
                Step::Enter {
                    first,
                    last,
                    index,
                    span,
                    exit,
                } => {
                    let start = first.evaluate(ctx, &[], &mut frame.slots)?;
                    let end = last.evaluate(ctx, &[], &mut frame.slots)?;
                    let remaining = counted_bounds(&start, &end)?;
                    let saved = index.map(|i| (i, frame.slots[usize::from(i)].take()));
                    frame.counters.push(Counter { remaining, saved });
                    if !frame.advance(ctx, span.as_ref())? {
                        pc = *exit;
                    } else if let Some(i) = index {
                        // The tree first interns the index after charging the
                        // first trip. Empty and refused trips must not do so.
                        ctx.engine.symbol_table.intern_symbol(
                            &self.names[usize::from(*i)],
                            ctx.engine.config.string_encoding,
                        )?;
                    }
                }
                Step::Next(head) => {
                    let Step::Enter { span, .. } = &self.steps[*head] else {
                        unreachable!()
                    };
                    if frame.advance(ctx, span.as_ref())? {
                        pc = head + 1;
                    }
                }
                Step::Assign(slot, value) => {
                    frame.slots[usize::from(*slot)] =
                        Some(value.evaluate(ctx, &[], &mut frame.slots)?);
                }
                Step::Unless(test, otherwise) => {
                    let value = test.evaluate(ctx, &[], &mut frame.slots)?;
                    if !is_truthy(&value, &ctx.engine.symbol_table) {
                        pc = *otherwise;
                    }
                }
                Step::Jump(target) => pc = *target,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evaluator::instructions::measure_entries;
    use ferric_rules_core::binding::BindingSet;

    #[test]
    fn failed_inner_loop_restores_the_index_and_keeps_completed_assignments() {
        let mut engine = crate::Engine::with_rules(
            "(defrule failure =>
                (bind ?i 9) (bind ?n 0) (bind ?bad x)
                (loop-for-count (?i 1 2)
                  (bind ?n (+ ?n ?i))
                  (loop-for-count (?i 3 4)
                    (bind ?n (+ ?n ?i))
                    (bind ?n (+ ?n ?bad)))))",
        )
        .unwrap();
        let info = Arc::clone(engine.rule_info.iter().flatten().next().unwrap());
        let plans = Plans::compile(&info.actions, &info.runtime_actions);
        let region = plans.at(3).unwrap();
        let mut locals = HashMap::from([
            ("i".to_owned(), Value::Integer(9)),
            ("n".to_owned(), Value::Integer(0)),
            ("bad".to_owned(), Value::Void),
        ]);
        let mut ctx = EvalContext {
            current_module: engine.module_registry.main_module_id(),
            engine: &mut engine,
            bindings: &BindingSet::new(),
            var_map: &info.var_map,
            call_depth: 0,
            expression_depth: MAX_EXPRESSION_DEPTH - 1,
            callable_locals: None,
            global_module: None,
            method_chain: None,
            compact_fact_bindings: None,
            allow_engine_effects: true,
        };
        ctx.engine.config.begin_action_loop_budget();
        let (result, entries) = measure_entries(|| region.try_execute(&mut ctx, &mut locals));
        assert_eq!(entries, 0);
        assert!(result.is_none());
        assert!(matches!(locals["n"], Value::Integer(0)));
        ctx.expression_depth -= 1;
        let (result, entries) = measure_entries(|| region.try_execute(&mut ctx, &mut locals));
        assert_eq!(entries, 1);
        assert!(matches!(
            result,
            Some(Err(ActionError::Evaluator(
                crate::evaluator::EvalError::TypeError { .. }
            )))
        ));
        assert!(matches!(locals["i"], Value::Integer(9)));
        assert!(matches!(locals["n"], Value::Integer(4)));
    }
}
