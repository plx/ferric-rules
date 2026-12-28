//! Complete a pure two-template any-factp after the first tuple missed.
//! Until the caller charges the visits, the cursor and engine are untouched.
//! Any failed guard resumes ordinary evaluation at exactly the next tuple.

use std::collections::HashMap;

use ferric_rules_core::{Fact, FactBase, TemplateId, Value};

use super::{ActionQueryCursor, NumericComparison, QueryComparison, QueryOperand};
use crate::Engine;

const MIN_DOMAIN: usize = 8;
const MAX_INNER: usize = 4096;

pub(super) struct Answer {
    pub(super) found: bool,
    /// Prefixes after the outer and inner already charged by the cursor.
    pub(super) visits: usize,
}

#[derive(Clone, Copy)]
struct Column {
    template: TemplateId,
    slot: usize,
}

impl Column {
    fn keys(self, facts: &FactBase) -> impl Iterator<Item = Option<i64>> + '_ {
        facts.facts_by_template(self.template).map(move |id| {
            let Fact::Template(fact) = &facts.get(id)?.fact else {
                return None;
            };
            if fact.template_id != self.template {
                return None;
            }
            let Value::Integer(key) = fact.slots.get(self.slot)? else {
                // In particular, mixing in a float changes numeric equality.
                return None;
            };
            Some(*key)
        })
    }
}

impl QueryComparison {
    /// Only equality between one direct slot from each member is a join.
    fn equality_columns(&self) -> Option<(Column, Column)> {
        let column = |operand: &QueryOperand| {
            let QueryOperand::Slot {
                member,
                template,
                index,
            } = *operand
            else {
                return None;
            };
            Some((
                member,
                Column {
                    template,
                    slot: index,
                },
            ))
        };
        match (self.op, column(&self.left)?, column(&self.right)?) {
            (NumericComparison::Equal, (0, outer), (1, inner))
            | (NumericComparison::Equal, (1, inner), (0, outer)) => Some((outer, inner)),
            _ => None,
        }
    }

    pub(super) fn probe_product(
        &self,
        engine: &Engine,
        cursor: &ActionQueryCursor,
    ) -> Option<Answer> {
        #[cfg(test)]
        if tests::FORCE_NESTED.get() {
            return None;
        }
        let (outer, inner) = self.equality_columns()?;
        if !cursor.single_template_domains(2) {
            return None;
        }
        let facts = &engine.fact_base;
        let width = facts.facts_by_template(inner.template).count();
        let budget = engine.config.remaining_action_loop_iterations();
        if !(MIN_DOMAIN..=MAX_INNER).contains(&width)
            || facts.facts_by_template(outer.template).count() < MIN_DOMAIN
            || budget < width - 1
        {
            return None;
        }

        // Complete the first row in order. All these keys are reachable
        // before the budget runs out. A hit here needs no table and must
        // never inspect the suffix (which could even have a bad type).
        let mut outer_keys = outer.keys(facts);
        let first = outer_keys.next()??;
        for (offset, key) in inner.keys(facts).enumerate() {
            if first == key? {
                return Some(Answer {
                    found: true,
                    visits: offset,
                });
            }
        }
        let mut visits = width - 1;
        // These keys have all been reached and checked. Store the first
        // one-based ordinal so equal inner keys preserve short-circuiting.
        let mut earliest = HashMap::new();
        earliest.try_reserve(width).ok()?;
        for (offset, key) in inner.keys(facts).enumerate() {
            earliest.entry(key?).or_insert(offset + 1);
            #[cfg(test)]
            tests::BUILT.set(tests::BUILT.get() + 1);
        }

        // Before reading another outer slot we must reach both its outer
        // selection and its first inner selection. An exhausted budget takes
        // precedence over that slot's value, just as it does in the cursor.
        for _ in 1..facts.facts_by_template(outer.template).count() {
            let first_visit = visits.checked_add(2)?;
            if first_visit > budget {
                return Some(Answer {
                    found: false,
                    visits: first_visit,
                });
            }
            let key = outer_keys.next()??;
            #[cfg(test)]
            tests::PROBED.set(tests::PROBED.get() + 1);
            if let Some(&ordinal) = earliest.get(&key) {
                return Some(Answer {
                    found: true,
                    visits: first_visit.checked_add(ordinal - 1)?,
                });
            }
            visits = first_visit.checked_add(width - 1)?;
        }
        Some(Answer {
            found: false,
            visits,
        })
    }
}

#[cfg(test)]
mod tests;
