//! Owned fact-query selection shared by RHS actions and expression evaluation.

use std::collections::BTreeMap;

use ferric_rules_core::{Fact, FactAddress, FactBase, FactEntry, FactId, Timestamp};

use crate::evaluator::query_index::IndexedVisits;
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

/// A completed tuple. Only the cursor knows when a new outer visit began.
/// Repeated target alternatives may select the same outer fact twice in a row.
pub(crate) struct QueryVisit<'a> {
    pub(crate) facts: &'a [SelectedFact],
    pub(crate) starts_outer: bool,
}

/// The identity and spelling of a fact at selection time, without an owned
/// address. A comparison can inspect a live slot before the address escapes.
#[derive(Clone, Copy)]
pub(crate) struct SelectedFact {
    id: FactId,
    epoch: u64,
    timestamp: Timestamp,
    index: u64,
}

impl SelectedFact {
    pub(crate) fn live(self, engine: &Engine) -> Option<&Fact> {
        if self.epoch != engine.fact_epoch {
            return None;
        }
        let entry = engine.fact_base.get(self.id)?;
        (entry.timestamp == self.timestamp).then_some(&entry.fact)
    }

    fn address(self) -> FactAddress {
        FactAddress::new(self.id, self.epoch, self.timestamp, self.index)
    }

    pub(crate) fn still_last(self, engine: &Engine) -> bool {
        self.live(engine).is_some() && engine.fact_base.fact_successor(self.id).is_none()
    }
}

/// Where a query member continues after the fact it visits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    /// Read the successor when advancing so a later append is visible.
    Visiting(FactId),
    /// Retraction fixed the next position. A removed tail stays at the end.
    Next(Option<FactId>),
}

/// The place of a selected query member among the facts of its target.
#[derive(Clone, Copy, Debug)]
struct Position {
    epoch: u64,
    link: Link,
}

#[derive(Default)]
struct RunningQuery {
    /// The epoch and assertion of the latest fact that this query or one around
    /// it has selected. They cannot read a later fact, which needs no retention.
    selected: Option<(u64, u64)>,
    /// The places of its selected members, the outermost first.
    positions: smallvec::SmallVec<[Position; 2]>,
}

/// What running fact queries still need of facts that are retracted.
///
/// As in CLIPS, a query's predicate and body can read the slots of a selected
/// fact (`?f:slot`) after it is retracted. Retraction copies such a fact here, so
/// selecting a fact does not. It also fixes which fact follows it.
#[derive(Default)]
pub(crate) struct RetractedFacts {
    /// The running fact queries, the outermost first.
    running: Vec<RunningQuery>,
    /// The facts by epoch and assertion. Those that only the innermost query can
    /// read are the last ones.
    facts: BTreeMap<(u64, u64), Fact>,
}

impl RetractedFacts {
    pub(crate) fn begin_query(&mut self) {
        self.running.push(RunningQuery {
            selected: self.latest_selected(),
            ..RunningQuery::default()
        });
    }

    /// End the innermost query, and drop the facts that only it could read.
    pub(crate) fn end_query(&mut self) {
        self.running.pop();
        self.drop_unselected();
    }

    fn drop_unselected(&mut self) {
        let selected = self.latest_selected();
        while let Some(latest) = self.facts.last_entry() {
            if Some(*latest.key()) <= selected {
                break;
            }
            latest.remove();
        }
    }

    fn latest_selected(&self) -> Option<(u64, u64)> {
        self.running.last()?.selected
    }

    /// Note that the innermost query selects this fact.
    pub(crate) fn select(&mut self, epoch: u64, timestamp: u64) {
        if let Some(query) = self.running.last_mut() {
            query.selected = query.selected.max(Some((epoch, timestamp)));
        }
    }

    /// Drop the facts that only the innermost query has selected so far.
    fn deselect(&mut self) {
        if !self.facts.is_empty() {
            let outer = self.running.len().checked_sub(2);
            let selected = outer.and_then(|outer| self.running[outer].selected);
            if let Some(query) = self.running.last_mut() {
                query.selected = selected;
            }
            self.drop_unselected();
        }
    }

    /// A reset ends a visited target's old chain. The next alternative starts
    /// fresh once the cursor leaves this position, including after a reset.
    fn next(
        &self,
        level: usize,
        target: QueryTarget,
        epoch: u64,
        facts: &FactBase,
    ) -> Option<(FactId, u64)> {
        let Some(position) = self.running.last()?.positions.get(level) else {
            return first_fact(facts, target);
        };
        if position.epoch != epoch {
            return None;
        }
        match position.link {
            Link::Visiting(id) => facts.fact_successor(id),
            Link::Next(Some(id)) => Some((id, facts.get(id)?.timestamp.get())),
            Link::Next(None) => None,
        }
    }

    /// Note the fact that member `level` of the innermost query visits. The
    /// members after it start over.
    fn visit(&mut self, level: usize, epoch: u64, id: FactId) {
        self.leave(level);
        if let Some(query) = self.running.last_mut() {
            query.positions.push(Position {
                epoch,
                link: Link::Visiting(id),
            });
        }
    }

    /// Forget the places of member `level` of the innermost query and of those
    /// after it.
    fn leave(&mut self, level: usize) {
        if let Some(query) = self.running.last_mut() {
            query.positions.truncate(level);
        }
    }

    /// Capture the successor just before the fact is unlinked. A second
    /// retraction can remove that successor before any of the queries resume.
    ///
    /// A fact of CLIPS keeps its link to the next fact of its template when it is
    /// retracted. A query that visited the last one therefore ends, even if its
    /// body then asserts more.
    pub(crate) fn before_retract(&mut self, epoch: u64, id: FactId, facts: &FactBase) {
        for query in &mut self.running {
            for position in &mut query.positions {
                if position.epoch == epoch
                    && matches!(position.link, Link::Visiting(at) | Link::Next(Some(at)) if at == id)
                {
                    position.link = Link::Next(facts.fact_successor(id).map(|(next, _)| next));
                }
            }
        }
    }

    /// Keep a fact that was just retracted in `epoch` if a query may read it.
    pub(crate) fn keep(&mut self, epoch: u64, entry: &FactEntry) {
        let key = (epoch, entry.timestamp.get());
        if Some(key) <= self.latest_selected() {
            self.facts.insert(key, entry.fact.clone());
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

/// A live, iterative nested-loop cursor for the innermost running query.
/// [`RetractedFacts`] tracks each position by epoch and generational ID. Outer
/// members remain selected while their inner levels advance.
pub(crate) struct ActionQueryCursor {
    members: Vec<ResolvedQueryMember>,
    target_index: Vec<usize>,
    /// The members selected so far, from the outermost level.
    current: smallvec::SmallVec<[SelectedFact; 2]>,
    /// Already materialized prefix of `current`, reused across inner visits.
    addresses: QueryCandidate,
    pub(crate) indexed: Option<IndexedVisits>,
    level: usize,
    finished: bool,
}

impl ActionQueryCursor {
    /// An ordinary one-member scan leaves its last selection in place.
    pub(crate) fn scanned_tail(&self) -> Option<SelectedFact> {
        if self.finished && self.indexed.is_none() && self.single_template_domains(1) {
            self.current.first().copied()
        } else {
            None
        }
    }

    /// Each member covers one complete template, with no repeated alternatives.
    pub(crate) fn single_template_domains(&self, arity: usize) -> bool {
        self.members.len() == arity
            && self
                .members
                .iter()
                .all(|member| matches!(member.targets.as_slice(), [QueryTarget::Template(_)]))
    }

    /// A slot position derived from one selected fact is stable across the
    /// member's alternatives only if they all name that retained template.
    pub(crate) fn has_only_template(
        &self,
        member: usize,
        template: ferric_rules_core::TemplateId,
    ) -> bool {
        self.members[member]
            .targets
            .iter()
            .all(|target| *target == QueryTarget::Template(template))
    }

    pub(crate) fn new(
        members: Vec<ResolvedQueryMember>,
        engine: &Engine,
    ) -> Result<Self, EvalError> {
        if members.is_empty() {
            return Err(invalid_query("query requires nonempty members"));
        }
        // Restrictions were all resolved before checking whether the product is empty.
        let finished = members.iter().any(|member| {
            member
                .targets
                .iter()
                .all(|target| first_fact(&engine.fact_base, *target).is_none())
        });
        Ok(Self {
            target_index: vec![0; members.len()],
            current: smallvec::SmallVec::new(),
            addresses: QueryCandidate::new(),
            indexed: None,
            members,
            level: 0,
            finished,
        })
    }

    /// A literal predicate rejected the first tuple. There can be no body
    /// effects or changes to the product. Charge each remaining prefix just
    /// as `next` would, including repeated alternatives. The first visit at
    /// every level has already been charged, so even a saturated product
    /// exceeds the remaining budget if it overflowed.
    pub(crate) fn reject_remaining(&self, engine: &Engine, name: &str) -> Result<(), EvalError> {
        let mut prefixes = 1_usize;
        let mut remaining = 0_usize;
        for member in &self.members {
            let count = member.targets.iter().fold(0_usize, |total, target| {
                total.saturating_add(match *target {
                    QueryTarget::Template(id) => engine.fact_base.facts_by_template(id).count(),
                    QueryTarget::Ordered(relation) => {
                        engine.fact_base.facts_by_relation(relation).count()
                    }
                })
            });
            debug_assert!(count > 0);
            prefixes = prefixes.saturating_mul(count);
            remaining = remaining.saturating_add(prefixes - 1);
        }
        Self::charge_visits(engine, name, remaining)
    }

    /// Equivalent to advancing through this many prefixes with no effects.
    pub(crate) fn charge_visits(
        engine: &Engine,
        name: &str,
        count: usize,
    ) -> Result<(), EvalError> {
        if engine.config.take_action_loop_iterations(count) {
            Ok(())
        } else {
            Err(EvalError::ActionIterationLimit {
                function: name.to_owned(),
                limit: engine.config.max_action_loop_iterations,
                span: None,
            })
        }
    }

    pub(crate) fn next(
        &mut self,
        engine: &mut Engine,
        query_name: &str,
    ) -> Result<Option<&QueryCandidate>, EvalError> {
        if self.advance(engine, query_name)?.is_none() {
            return Ok(None);
        }
        Ok(Some(self.addresses()))
    }

    /// Materialize before entering the ordinary evaluator, running effects
    /// or retaining a tuple. Never look up a possibly retracted member here.
    pub(crate) fn addresses(&mut self) -> &QueryCandidate {
        let suffix = &self.current[self.addresses.len()..];
        self.addresses
            .extend(suffix.iter().copied().map(SelectedFact::address));
        &self.addresses
    }

    pub(crate) fn advance(
        &mut self,
        engine: &mut Engine,
        query_name: &str,
    ) -> Result<Option<QueryVisit<'_>>, EvalError> {
        let mut starts_outer = false;
        while !self.finished {
            let target = self.members[self.level].targets[self.target_index[self.level]];
            let next = if let Some(indexed) = &mut self.indexed {
                indexed.next(engine, query_name)?
            } else {
                engine.retracted_facts.next(
                    self.level,
                    target,
                    engine.fact_epoch,
                    &engine.fact_base,
                )
            };
            // Charge traversal as well as predicates: mutation can empty an
            // inner set while many outer prefixes remain to be visited.
            if let Some((fact_id, timestamp)) = next {
                crate::evaluator::consume_action_loop_iteration(&engine.config, query_name, None)?;
                let index = crate::fact_address::public_fact_index(
                    &engine.fact_base,
                    engine.initial_fact_id,
                    engine.fact_index_starts_at_zero,
                    fact_id,
                )
                .ok_or_else(|| invalid_query("invalid fact in chronological index"))?;
                if self.level == 0 {
                    starts_outer = true;
                    // Every member moves on, and only a delayed query comes
                    // back to the facts it has selected.
                    if query_name != "delayed-do-for-all-facts" {
                        engine.retracted_facts.deselect();
                    }
                }
                let epoch = engine.fact_epoch;
                engine.retracted_facts.select(epoch, timestamp);
                engine.retracted_facts.visit(self.level, epoch, fact_id);
                self.current.truncate(self.level);
                self.addresses.truncate(self.level);
                self.current.push(SelectedFact {
                    id: fact_id,
                    epoch,
                    timestamp: Timestamp::new(timestamp),
                    index,
                });
                if self.level + 1 == self.members.len() {
                    return Ok(Some(QueryVisit {
                        facts: &self.current,
                        starts_outer,
                    }));
                }
                self.level += 1;
                self.target_index[self.level] = 0;
            } else if self.target_index[self.level] + 1 < self.members[self.level].targets.len() {
                self.target_index[self.level] += 1;
                engine.retracted_facts.leave(self.level);
            } else if self.level == 0 {
                self.finished = true;
            } else {
                self.level -= 1;
            }
        }
        Ok(None)
    }
}

fn first_fact(facts: &FactBase, target: QueryTarget) -> Option<(FactId, u64)> {
    match target {
        QueryTarget::Template(id) => facts.first_template_fact(id),
        QueryTarget::Ordered(relation) => facts.first_relation_fact(relation),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferric_rules_core::Value;

    fn fact_base(count: i64) -> (FactBase, Vec<ferric_rules_core::FactId>) {
        let mut symbols = ferric_rules_core::SymbolTable::new();
        let relation = ferric_rules_core::Relation {
            name: symbols
                .intern_symbol("item", ferric_rules_core::StringEncoding::Utf8)
                .unwrap(),
            module: crate::ModuleId::MAIN,
        };
        let mut facts = FactBase::new();
        let ids = (0..count)
            .map(|value| facts.assert_ordered(relation, smallvec::smallvec![Value::Integer(value)]))
            .collect();
        (facts, ids)
    }

    #[test]
    fn only_requested_tuples_materialize_their_missing_prefix() {
        let mut engine = Engine::new(crate::EngineConfig::utf8());
        let relation = crate::test_helpers::main_relation(&mut engine, "item");
        let ids: Vec<_> = (0..3)
            .map(|i| {
                engine
                    .fact_base
                    .assert_ordered(relation, smallvec::smallvec![Value::Integer(i)])
            })
            .collect();
        let members = (0..2)
            .map(|_| ResolvedQueryMember {
                targets: vec![QueryTarget::Ordered(relation)],
            })
            .collect();
        let mut cursor = ActionQueryCursor::new(members, &engine).unwrap();
        engine.retracted_facts.begin_query();
        assert!(engine.config.begin_action_loop_budget_if_inactive());
        let name = "find-all-facts";
        // The first tuple is evaluated normally. Reject the next four via
        // slot reads, including a change to a new outer member.
        let first = cursor.next(&mut engine, name).unwrap().unwrap().clone();
        assert_eq!(first.len(), 2);
        for retained in [1, 1, 0, 0] {
            let selected = cursor.advance(&mut engine, name).unwrap().unwrap();
            assert!(selected
                .facts
                .iter()
                .all(|fact| fact.live(&engine).is_some()));
            assert_eq!(cursor.addresses.len(), retained);
        }
        cursor.advance(&mut engine, name).unwrap().unwrap();
        let hit = cursor.addresses();
        assert_eq!(hit[0].fact_id(), Some(ids[1]));
        assert_eq!(hit[1].fact_id(), Some(ids[2]));
        assert_eq!(first[0].fact_id(), Some(ids[0]));
        engine.retracted_facts.end_query();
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
                retracted.keep(1, facts.get(*id).unwrap());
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
    fn a_retracted_member_keeps_the_place_of_the_fact_that_followed_it() {
        let mut engine = Engine::new(crate::EngineConfig::utf8());
        let relation = crate::test_helpers::main_relation(&mut engine, "item");
        let assert = |engine: &mut Engine, value| {
            engine
                .fact_base
                .assert_ordered(relation, smallvec::smallvec![Value::Integer(value)])
        };
        let ids: Vec<_> = (0..4).map(|value| assert(&mut engine, value)).collect();
        let cursor = |engine: &mut Engine| {
            let members = vec![ResolvedQueryMember {
                targets: vec![QueryTarget::Ordered(relation)],
            }];
            engine.retracted_facts.begin_query();
            ActionQueryCursor::new(members, engine).unwrap()
        };
        let next = |cursor: &mut ActionQueryCursor, engine: &mut Engine| {
            let candidate = cursor.next(engine, "do-for-all-facts").unwrap();
            candidate.map(|candidate| candidate[0].fact_id().unwrap())
        };
        assert!(engine.config.begin_action_loop_budget_if_inactive());

        // An outer query and an inner one hold places of their own.
        let mut outer = cursor(&mut engine);
        assert_eq!(next(&mut outer, &mut engine), Some(ids[0]));
        let mut inner = cursor(&mut engine);
        assert_eq!(next(&mut inner, &mut engine), Some(ids[0]));
        // The fact after the visited one, and the one after that, go as well.
        for id in &ids[..3] {
            engine.retract_fact_internal(*id);
        }
        assert_eq!(next(&mut inner, &mut engine), Some(ids[3]));
        let later = assert(&mut engine, 4);
        assert_eq!(next(&mut inner, &mut engine), Some(later));
        engine.retracted_facts.end_query();

        assert_eq!(next(&mut outer, &mut engine), Some(ids[3]));
        // Nothing follows once the rest is gone, whatever is asserted next.
        engine.retract_fact_internal(ids[3]);
        engine.retract_fact_internal(later);
        assert(&mut engine, 5);
        assert_eq!(next(&mut outer, &mut engine), None);
        engine.retracted_facts.end_query();
    }

    #[test]
    fn only_a_delayed_query_keeps_the_retracted_facts_it_has_moved_past() {
        for (query, expected) in [("do-for-all-facts", 1), ("delayed-do-for-all-facts", 3)] {
            let mut engine = Engine::new(crate::EngineConfig::utf8());
            let relation = crate::test_helpers::main_relation(&mut engine, "item");
            for value in 0..3 {
                engine
                    .fact_base
                    .assert_ordered(relation, smallvec::smallvec![Value::Integer(value)]);
            }
            let members = vec![ResolvedQueryMember {
                targets: vec![QueryTarget::Ordered(relation)],
            }];
            let mut cursor = ActionQueryCursor::new(members, &engine).unwrap();
            assert!(engine.config.begin_action_loop_budget_if_inactive());
            let mut most_kept = 0;
            engine.retracted_facts.begin_query();
            while let Some(candidate) = cursor.next(&mut engine, query).unwrap() {
                let id = candidate[0].fact_id().unwrap();
                assert!(engine.retract_fact_internal(id));
                most_kept = most_kept.max(engine.retracted_facts.facts.len());
            }
            assert_eq!(most_kept, expected, "{query}");
        }
    }
}
