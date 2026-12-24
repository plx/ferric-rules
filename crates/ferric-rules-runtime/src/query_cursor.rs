//! Owned fact-query selection shared by RHS actions and expression evaluation.

use std::collections::BTreeMap;

use ferric_rules_core::{Fact, FactAddress, FactBase, FactEntry};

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
/// fact (`?f:slot`) after it is retracted. Retraction moves such a fact here, so
/// selecting a fact does not copy it.
#[derive(Default)]
pub(crate) struct RetractedFacts {
    /// For each running fact query, the outermost first, the epoch and
    /// assertion of the latest fact that it or a query around it has selected.
    /// They cannot read a later fact, which needs no retention.
    selected: Vec<Option<(u64, u64)>>,
    /// The facts by epoch and assertion. Those that only the innermost query can
    /// read are the last ones.
    facts: BTreeMap<(u64, u64), Fact>,
}

impl RetractedFacts {
    pub(crate) fn begin_query(&mut self) {
        self.selected.push(self.latest_selected());
    }

    /// End the innermost query, and drop the facts that only it could read.
    pub(crate) fn end_query(&mut self) {
        self.selected.pop();
        let selected = self.latest_selected();
        while let Some(latest) = self.facts.last_entry() {
            if Some(*latest.key()) <= selected {
                break;
            }
            latest.remove();
        }
    }

    fn latest_selected(&self) -> Option<(u64, u64)> {
        self.selected.last().copied().flatten()
    }

    /// Note that the innermost query selects this fact.
    pub(crate) fn select(&mut self, epoch: u64, timestamp: u64) {
        if let Some(selected) = self.selected.last_mut() {
            *selected = (*selected).max(Some((epoch, timestamp)));
        }
    }

    /// Drop the facts that only the innermost query has selected so far.
    fn deselect(&mut self) {
        if !self.facts.is_empty() {
            self.end_query();
            self.begin_query();
        }
    }

    /// Keep a fact that was just retracted in `epoch` if a query may read it.
    pub(crate) fn keep(&mut self, epoch: u64, entry: FactEntry) {
        let key = (epoch, entry.timestamp.get());
        if Some(key) <= self.latest_selected() {
            self.facts.insert(key, entry.fact);
        }
    }

    /// Keep what a query may read of a fact base that a reset discards.
    pub(crate) fn keep_all(&mut self, epoch: u64, facts: &FactBase) {
        let Some(selected) = self.latest_selected() else {
            return;
        };
        for (_, entry) in facts.iter() {
            let key = (epoch, entry.timestamp.get());
            if key <= selected {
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
                if self.level == 0 && query_name != "delayed-do-for-all-facts" {
                    // Every member moves on, and only a delayed query comes
                    // back to the facts it has selected.
                    engine.retracted_facts.deselect();
                }
                engine.retracted_facts.select(engine.fact_epoch, timestamp);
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
        let (facts, ids) = fact_base(3);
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

        let select = |retracted: &mut RetractedFacts, fact: usize| {
            retracted.select(1, addresses[fact].timestamp().unwrap().get());
        };
        let retract_all = |retracted: &mut RetractedFacts| {
            for id in &ids {
                retracted.keep(1, facts.get(*id).unwrap().clone());
            }
        };

        retract_all(&mut retracted);
        assert_eq!(kept(&retracted), [false; 3], "no query runs");

        retracted.begin_query();
        select(&mut retracted, 1);
        retract_all(&mut retracted);
        assert_eq!(
            kept(&retracted),
            [true, true, false],
            "no query selected the last"
        );

        // An inner query releases what only it has selected when it ends, so a
        // loop around it does not collect those facts.
        retracted.begin_query();
        retract_all(&mut retracted);
        assert_eq!(kept(&retracted), [true, true, false]);
        select(&mut retracted, 2);
        retract_all(&mut retracted);
        assert_eq!(kept(&retracted), [true; 3]);
        retracted.end_query();
        assert_eq!(kept(&retracted), [true, true, false]);

        // The first fact after a reset is not the one with its timestamp before.
        let (next, _) = fact_base(1);
        retracted.keep_all(2, &next);
        assert_eq!(retracted.facts.len(), 2);

        retracted.end_query();
        assert_eq!(kept(&retracted), [false; 3]);
    }

    #[test]
    fn only_a_delayed_query_keeps_the_retracted_facts_it_has_moved_past() {
        for (query, expected) in [("do-for-all-facts", 1), ("delayed-do-for-all-facts", 3)] {
            let mut engine = Engine::new(crate::EngineConfig::utf8());
            let relation = engine
                .symbol_table
                .intern_symbol("item", ferric_rules_core::StringEncoding::Utf8)
                .unwrap();
            for value in 0..3 {
                engine
                    .fact_base
                    .assert_ordered(relation, smallvec::smallvec![Value::Integer(value)]);
            }
            let members = vec![ResolvedQueryMember {
                targets: vec![QueryTarget::Ordered(relation)],
            }];
            let mut cursor = ActionQueryCursor::new(members, &mut engine).unwrap();
            assert!(engine.config.begin_action_loop_budget_if_inactive());
            let mut most_kept = 0;
            engine.retracted_facts.begin_query();
            while let Some(candidate) = cursor.next(&mut engine, query).unwrap() {
                let id = candidate[0].fact_id().unwrap();
                let entry = engine.fact_base.retract(id).unwrap();
                engine.retracted_facts.keep(engine.fact_epoch, entry);
                most_kept = most_kept.max(engine.retracted_facts.facts.len());
            }
            assert_eq!(most_kept, expected, "{query}");
        }
    }
}
