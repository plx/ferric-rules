//! One lazy, derived index for repeated selective queries. Rete's alpha
//! memories cover facts admitted by a pattern, which can be a proper subset
//! of the template. Their structural hashes also distinguish numeric types.
//! Here the source is the complete assertion chain of a single template.

use std::sync::Arc;

use ferric_rules_core::{Fact, FactBase, FactId, TemplateId, Value};

use super::{
    ActionQueryCursor, EvalError, Numeric, NumericComparison, QueryComparison, QueryOperand,
    SelectedFact,
};
use crate::Engine;

const MIN_ROWS: usize = 128;
const MAX_ROWS: usize = 32_768;

fn selective(hits: usize, rows: usize) -> bool {
    hits <= rows / 8
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Column {
    template: TemplateId,
    slot: usize,
}

pub(crate) struct QueryIndex {
    column: Column,
    rows: usize,
    tail: SelectedFact,
    state: State,
}

enum State {
    /// One selective scan. No rows have been indexed yet.
    Pending,
    /// A non-integer or a failed allocation. Do not retry on the same facts.
    Scan,
    Ready(Arc<Buckets>),
}

impl QueryIndex {
    fn current(&self, engine: &Engine, column: Column) -> bool {
        // Within an epoch, facts are immutable and insertions append. If
        // the old tail is still last, no newly inserted member survives.
        // Equal length then rules out any removal of an original member.
        // The tail check includes both generation and assertion timestamp.
        self.column == column
            && self.tail.still_last(engine)
            && self.rows == engine.fact_base.facts_by_template(column.template).count()
    }
}

impl QueryComparison {
    fn equality_key(&self) -> Option<(Column, i64)> {
        let (slot, key) = match (&self.left, &self.right) {
            (slot, QueryOperand::Constant(Numeric::Int(key)))
            | (QueryOperand::Constant(Numeric::Int(key)), slot) => (slot, *key),
            _ => return None,
        };
        let QueryOperand::Slot {
            member: 0,
            template,
            index,
        } = *slot
        else {
            return None;
        };
        matches!(self.op, NumericComparison::Equal).then_some((
            Column {
                template,
                slot: index,
            },
            key,
        ))
    }

    pub(super) fn remember_scan(
        &self,
        engine: &mut Engine,
        cursor: &ActionQueryCursor,
        hits: usize,
    ) {
        #[cfg(test)]
        if tests::FORCE_SCAN.get() {
            return;
        }
        let Some((column, _)) = self.equality_key() else {
            return;
        };
        let Some(tail) = cursor.scanned_tail() else {
            return;
        };
        let rows = engine.fact_base.facts_by_template(column.template).count();
        if !(MIN_ROWS..=MAX_ROWS).contains(&rows) || !selective(hits, rows) {
            return;
        }
        if engine
            .query_index
            .as_ref()
            .is_some_and(|previous| previous.current(engine, column))
        {
            return;
        }
        let pending = QueryIndex {
            column,
            rows,
            tail,
            state: State::Pending,
        };
        if let Some(previous) = &mut engine.query_index {
            **previous = pending;
        } else {
            engine.query_index = Some(Box::new(pending));
        }
    }

    /// Only after the first predicate has run normally. No other operation
    /// in this query can mutate a fact or run a nested query.
    pub(super) fn indexed_visits(
        &self,
        engine: &mut Engine,
        cursor: &ActionQueryCursor,
    ) -> Option<IndexedVisits> {
        #[cfg(test)]
        if tests::FORCE_SCAN.get() {
            return None;
        }
        let index = engine.query_index.as_deref()?;
        let (column, key) = self.equality_key()?;
        if !cursor.single_template_domains(1) || !index.current(engine, column) {
            return None;
        }
        if matches!(index.state, State::Pending) {
            // Read the whole column only if this call can reach every row.
            if engine.config.remaining_action_loop_iterations() < index.rows - 1 {
                return None;
            }
            let ready = Buckets::build(&engine.fact_base, column, index.rows);
            engine.query_index.as_deref_mut()?.state =
                ready.map_or(State::Scan, |b| State::Ready(Arc::new(b)));
        }
        let State::Ready(buckets) = &engine.query_index.as_deref()?.state else {
            return None;
        };
        buckets.visits(key)
    }
}

// Positions are one-based ordinals in assertion order. Zero ends a chain.
// A low byte is enough to separate the common small integers. Collisions
// are checked by the same NumericComparison as a scan. Skewed buckets
// simply cause a scan, even on a miss.
fn bucket(key: i64) -> usize {
    usize::from(key.to_le_bytes()[0])
}

#[derive(Clone, Copy, Default)]
struct Bucket {
    first: u16,
    len: u16,
}

struct Buckets {
    heads: Vec<Bucket>,
    ids: Vec<FactId>,
    next: Vec<u16>,
}

impl Buckets {
    fn build(facts: &FactBase, column: Column, count: usize) -> Option<Self> {
        let mut ids = Vec::new();
        ids.try_reserve_exact(count).ok()?;
        ids.extend(facts.facts_by_template(column.template));
        let mut next = Vec::new();
        next.try_reserve_exact(count).ok()?;
        next.resize(count, 0);
        let mut heads = vec![Bucket::default(); 256];
        // Prepend in reverse order so even collisions preserve chronology.
        for (i, &id) in ids.iter().enumerate().rev() {
            let Fact::Template(fact) = &facts.get(id)?.fact else {
                return None;
            };
            let Value::Integer(key) = fact.slots.get(column.slot)? else {
                return None;
            };
            let list = &mut heads[bucket(*key)];
            next[i] = list.first;
            list.first = u16::try_from(i + 1).ok()?;
            list.len += 1;
        }
        Some(Self { heads, ids, next })
    }

    fn visits(self: &Arc<Self>, key: i64) -> Option<IndexedVisits> {
        let list = self.heads[bucket(key)];
        if !selective(usize::from(list.len), self.ids.len()) {
            return None;
        }
        #[cfg(test)]
        tests::LOOKUPS.set(tests::LOOKUPS.get() + 1);
        // The ordinary cursor has already charged and tested row one.
        let next = if list.first == 1 {
            self.next[0]
        } else {
            list.first
        };
        Some(IndexedVisits {
            buckets: self.clone(),
            previous: 1,
            next,
        })
    }
}

pub(crate) struct IndexedVisits {
    buckets: Arc<Buckets>,
    previous: u16,
    next: u16,
}

impl IndexedVisits {
    /// Charge only the gap here. The normal cursor charges the candidate,
    /// selects the live address, and runs the original comparator.
    pub(crate) fn next(
        &mut self,
        engine: &Engine,
        name: &str,
    ) -> Result<Option<(FactId, u64)>, EvalError> {
        let Some(ordinal) = self.next.checked_sub(1) else {
            ActionQueryCursor::charge_visits(
                engine,
                name,
                self.buckets.ids.len() - usize::from(self.previous),
            )?;
            return Ok(None);
        };
        ActionQueryCursor::charge_visits(engine, name, usize::from(ordinal - self.previous))?;
        let index = usize::from(ordinal);
        let id = self.buckets.ids[index];
        self.previous = self.next;
        self.next = self.buckets.next[index];
        let entry = engine
            .fact_base
            .get(id)
            .expect("a pure query cannot retract an indexed fact");
        Ok(Some((id, entry.timestamp.get())))
    }
}

#[cfg(test)]
mod tests;
