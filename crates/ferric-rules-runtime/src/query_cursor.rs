//! Owned fact-query selection shared by RHS actions and expression evaluation.

use ferric_rules_core::{Fact, FactAddress, FactBase, FactEntry};
use rustc_hash::FxHashMap;

use crate::evaluator::EvalError;
use crate::query_targets::{QueryTarget, ResolvedQueryMember};
use crate::Engine;

fn invalid_query(message: impl Into<String>) -> EvalError {
    EvalError::TypeError {
        function: "fact-query".into(),
        expected: "valid query members and visible templates".into(),
        actual: message.into(),
        span: None,
    }
}

/// One fact for each query member, in the order of the members.
pub(crate) type QueryCandidate = smallvec::SmallVec<[FactAddress; 2]>;

/// Facts that were retracted while fact queries run.
///
/// As in CLIPS, a query's predicate and body can read the slots of a selected
/// fact (`?f:slot`) after it is retracted, until the query ends. Retraction
/// moves such a fact here, so selecting a fact does not copy it.
#[derive(Default)]
pub(crate) struct RetractedFacts {
    /// Fact queries that are running, nested ones included.
    queries: usize,
    /// The latest epoch and assertion that a running query has visited. No
    /// query has selected a later fact, which needs no retention.
    visited: Option<(u64, u64)>,
    facts: FxHashMap<(u64, u64), Fact>,
}

impl RetractedFacts {
    pub(crate) fn begin_query(&mut self) {
        self.queries += 1;
    }

    pub(crate) fn end_query(&mut self) {
        self.queries -= 1;
        if self.queries == 0 {
            *self = Self::default();
        }
    }

    /// Note that a running query selects this fact.
    pub(crate) fn visit(&mut self, epoch: u64, timestamp: u64) {
        self.visited = self.visited.max(Some((epoch, timestamp)));
    }

    /// Keep a fact that was just retracted in `epoch` if a query may read it.
    pub(crate) fn keep(&mut self, epoch: u64, entry: FactEntry) {
        let key = (epoch, entry.timestamp.get());
        if Some(key) <= self.visited {
            self.facts.insert(key, entry.fact);
        }
    }

    /// Keep what a query may read of a fact base that a reset discards.
    pub(crate) fn keep_all(&mut self, epoch: u64, facts: &FactBase) {
        let Some(visited) = self.visited else {
            return;
        };
        for (_, entry) in facts.iter() {
            let key = (epoch, entry.timestamp.get());
            if key <= visited {
                self.facts.insert(key, entry.fact.clone());
            }
        }
    }

    pub(crate) fn get(&self, address: &FactAddress) -> Option<&Fact> {
        self.facts
            .get(&(address.epoch()?, address.timestamp()?.get()))
    }
}

/// A live, iterative nested-loop cursor. Each level remembers chronology,
/// rather than an arena slot, so removal/reuse cannot revive an old member.
/// Outer members remain selected while their inner levels advance.
pub(crate) struct ActionQueryCursor {
    members: Vec<ResolvedQueryMember>,
    target_index: Vec<usize>,
    target_epoch: Vec<u64>,
    after: Vec<Option<u64>>,
    /// The members selected so far, from the outermost level.
    current: QueryCandidate,
    level: usize,
    finished: bool,
}

impl ActionQueryCursor {
    pub(crate) fn new(
        members: Vec<ResolvedQueryMember>,
        engine: &mut Engine,
    ) -> Result<Self, EvalError> {
        if members.is_empty() || members.iter().any(|member| member.targets.is_empty()) {
            return Err(invalid_query("query requires nonempty members and targets"));
        }
        // Restrictions were all resolved before checking whether the product is empty.
        let finished = members.iter().any(|member| {
            member
                .targets
                .iter()
                .all(|target| next_fact(engine, *target, None).is_none())
        });
        Ok(Self {
            after: vec![None; members.len()],
            target_index: vec![0; members.len()],
            target_epoch: vec![engine.fact_epoch; members.len()],
            current: QueryCandidate::new(),
            members,
            level: 0,
            finished,
        })
    }

    pub(crate) fn next(
        &mut self,
        engine: &mut Engine,
        query_name: &str,
    ) -> Result<Option<&QueryCandidate>, EvalError> {
        while !self.finished {
            let target = self.members[self.level].targets[self.target_index[self.level]];
            // Reset ends the old target's fact chain, but later alternatives
            // start against the new fact base. Selected outer members survive.
            let next = if self.target_epoch[self.level] == engine.fact_epoch {
                next_fact(engine, target, self.after[self.level])
            } else {
                None
            };
            // Charge traversal as well as predicates: mutation can empty an
            // inner set while many outer prefixes remain to be visited.
            if let Some((fact_id, timestamp)) = next {
                crate::evaluator::consume_action_loop_iteration(&engine.config, query_name, None)?;
                self.after[self.level] = Some(timestamp);
                let address = crate::fact_address::make_fact_address(
                    &engine.fact_base,
                    engine.initial_fact_id,
                    engine.fact_epoch,
                    engine.fact_index_starts_at_zero,
                    fact_id,
                )
                .expect("chronological index only yields live facts");
                engine.retracted_facts.visit(engine.fact_epoch, timestamp);
                self.current.truncate(self.level);
                self.current.push(address);
                if self.level + 1 == self.members.len() {
                    return Ok(Some(&self.current));
                }
                self.level += 1;
                self.after[self.level] = None;
                self.target_index[self.level] = 0;
                self.target_epoch[self.level] = engine.fact_epoch;
            } else if self.target_index[self.level] + 1 < self.members[self.level].targets.len() {
                self.target_index[self.level] += 1;
                self.after[self.level] = None;
                self.target_epoch[self.level] = engine.fact_epoch;
            } else if self.level == 0 {
                self.finished = true;
            } else {
                self.after[self.level] = None;
                self.level -= 1;
            }
        }
        Ok(None)
    }
}

fn next_fact(
    engine: &mut Engine,
    target: QueryTarget,
    after: Option<u64>,
) -> Option<(ferric_rules_core::FactId, u64)> {
    match target {
        QueryTarget::Template(id) => engine.fact_base.next_template_fact_after(id, after),
        QueryTarget::Ordered(relation) => {
            engine.fact_base.next_relation_fact_after(relation, after)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferric_rules_core::Value;

    fn fact_base(count: i64) -> (FactBase, Vec<ferric_rules_core::FactId>) {
        let mut symbols = ferric_rules_core::SymbolTable::new();
        let relation = symbols
            .intern_symbol("item", ferric_rules_core::StringEncoding::Utf8)
            .unwrap();
        let mut facts = FactBase::new();
        let ids = (0..count)
            .map(|value| facts.assert_ordered(relation, smallvec::smallvec![Value::Integer(value)]))
            .collect();
        (facts, ids)
    }

    #[test]
    fn retracted_facts_are_kept_only_while_a_query_may_read_them() {
        let (mut facts, ids) = fact_base(3);
        let addresses: Vec<_> = ids
            .iter()
            .map(|id| crate::fact_address::make_fact_address(&facts, None, 1, false, *id).unwrap())
            .collect();
        let mut retracted = RetractedFacts::default();
        let kept = |retracted: &RetractedFacts| {
            let addresses = addresses.iter();
            addresses
                .map(|address| retracted.get(address).is_some())
                .collect::<Vec<_>>()
        };

        retracted.keep(1, facts.get(ids[0]).unwrap().clone());
        assert_eq!(kept(&retracted), [false; 3], "no query runs");

        retracted.begin_query();
        retracted.visit(1, addresses[1].timestamp().unwrap().get());
        for id in &ids {
            retracted.keep(1, facts.retract(*id).unwrap());
        }
        assert_eq!(
            kept(&retracted),
            [true, true, false],
            "no query saw the last"
        );

        // An inner query that ends does not release them.
        retracted.begin_query();
        retracted.end_query();
        assert_eq!(kept(&retracted), [true, true, false]);

        // The first fact after a reset is not the one with its timestamp before.
        let (next, _) = fact_base(1);
        retracted.keep_all(2, &next);
        assert_eq!(retracted.facts.len(), 2);

        retracted.end_query();
        assert_eq!(kept(&retracted), [false; 3]);
    }
}
