//! Facts that the running evaluation has removed from working memory.
//!
//! CLIPS keeps a retracted fact for as long as something holds its address, and
//! `modify` and `duplicate` copy it like a live one. An address carries only the
//! fact's identity here, so the engine keeps the contents itself, for the rule,
//! reset or top-level form that removed the fact and as long as it runs. They are
//! never part of a snapshot.

use std::mem::size_of;

use ferric_rules_core::{Fact, FactAddress, FactBase, TemplateFact, Timestamp, Value};
use rustc_hash::FxHashMap;

/// A long loop can retract any number of facts. At least this many of the last
/// ones stay available, unless they take more than `RETAINED_BYTES`, and at most
/// twice as many are held.
const RETAINED_FACTS: usize = 32 * 1024;

/// The approximate size of the last facts that stay available. At most twice as
/// much is held, and one fact more.
const RETAINED_BYTES: usize = 16 * 1024 * 1024;

/// What `modify` and `duplicate` need of a retracted fact.
#[derive(Clone, Debug)]
pub(crate) enum RetiredFact {
    /// Neither command changes an ordered fact, so its fields do not matter.
    Ordered,
    Template(TemplateFact),
}

impl RetiredFact {
    fn bytes(&self) -> usize {
        match self {
            Self::Ordered => 0,
            Self::Template(fact) => fact.slots.iter().map(value_bytes).sum(),
        }
    }
}

/// The approximate memory that a value takes.
fn value_bytes(value: &Value) -> usize {
    size_of::<Value>()
        + match value {
            Value::String(text) => text.as_bytes().len(),
            Value::Multifield(fields) => fields.iter().map(value_bytes).sum(),
            _ => 0,
        }
}

impl From<Fact> for RetiredFact {
    fn from(fact: Fact) -> Self {
        match fact {
            Fact::Ordered(_) => Self::Ordered,
            Fact::Template(fact) => Self::Template(fact),
        }
    }
}

/// Retracted facts by working-memory epoch and assertion.
type Generation = FxHashMap<(u64, Timestamp), RetiredFact>;

#[derive(Default)]
pub(crate) struct RetiredFacts {
    recent: Generation,
    /// The approximate size of the facts in `recent`.
    recent_bytes: usize,
    /// The generation before `recent`.
    older: Generation,
    /// Working memory as the last reset found it, and its epoch.
    before_reset: Option<(u64, FactBase)>,
    /// Whether a reset or a loaded form keeps the facts for the evaluations that
    /// it still has to run (see `Engine::with_retired_facts`).
    pub(crate) held: bool,
}

impl RetiredFacts {
    /// Keep a fact that has just been retracted.
    pub(crate) fn retire(&mut self, epoch: u64, timestamp: Timestamp, fact: Fact) {
        if self.recent.len() >= RETAINED_FACTS || self.recent_bytes >= RETAINED_BYTES {
            self.older = std::mem::take(&mut self.recent);
            self.recent_bytes = 0;
        }
        let fact = RetiredFact::from(fact);
        self.recent_bytes += fact.bytes();
        self.recent.insert((epoch, timestamp), fact);
    }

    /// Keep the facts that a reset discards.
    pub(crate) fn retire_all(&mut self, epoch: u64, facts: FactBase) {
        if let Some((epoch, facts)) = self.before_reset.replace((epoch, facts)) {
            for entry in facts.into_entries() {
                self.retire(epoch, entry.timestamp, entry.fact);
            }
        }
    }

    /// The contents of the retracted fact that `address` names, if kept.
    pub(crate) fn get(&self, address: &FactAddress) -> Option<RetiredFact> {
        let (epoch, timestamp) = (address.epoch()?, address.timestamp()?);
        let key = (epoch, timestamp);
        if let Some(fact) = self.recent.get(&key).or_else(|| self.older.get(&key)) {
            return Some(fact.clone());
        }
        let (reset_epoch, facts) = self.before_reset.as_ref()?;
        let entry = facts.get(address.fact_id()?)?;
        (*reset_epoch == epoch && entry.timestamp == timestamp).then(|| entry.fact.clone().into())
    }

    /// Release the facts, unless they are held, when an activation, a root
    /// evaluation or a hold ends.
    pub(crate) fn end_evaluation(&mut self) {
        if self.held {
            return;
        }
        self.recent_bytes = 0;
        // Clearing a large table costs its capacity, so keep only small ones.
        if self.recent.capacity() > 64 {
            self.recent = Generation::default();
        } else if !self.recent.is_empty() {
            self.recent.clear();
        }
        if self.older.capacity() > 0 {
            self.older = Generation::default();
        }
        self.before_reset = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferric_rules_core::{TemplateId, Value};
    use slotmap::Key;

    fn template_fact(value: i64) -> Fact {
        Fact::Template(TemplateFact {
            template_id: TemplateId::null(),
            slots: Box::new([Value::Integer(value)]),
        })
    }

    fn value(retired: &RetiredFacts, epoch: u64, timestamp: u64) -> Option<i64> {
        let address = FactAddress::new(
            ferric_rules_core::FactId::null(),
            epoch,
            Timestamp::new(timestamp),
            0,
        );
        match retired.get(&address)? {
            RetiredFact::Template(fact) => match fact.slots[..] {
                [Value::Integer(value)] => Some(value),
                _ => panic!("unexpected slots"),
            },
            RetiredFact::Ordered => panic!("unexpected ordered fact"),
        }
    }

    #[test]
    fn a_long_evaluation_keeps_only_the_last_retracted_facts() {
        let mut retired = RetiredFacts::default();
        let count = 3 * RETAINED_FACTS as u64 + 1;
        for timestamp in 0..count {
            retired.retire(1, Timestamp::new(timestamp), template_fact(7));
        }
        assert!(retired.recent.len() + retired.older.len() <= 2 * RETAINED_FACTS);
        assert_eq!(value(&retired, 1, 0), None);
        for timestamp in [count - RETAINED_FACTS as u64, count - 1] {
            assert_eq!(value(&retired, 1, timestamp), Some(7));
            assert_eq!(value(&retired, 2, timestamp), None);
        }
        retired.held = true;
        retired.end_evaluation();
        assert_eq!(value(&retired, 1, count - 1), Some(7));
        retired.held = false;
        retired.end_evaluation();
        assert_eq!(value(&retired, 1, count - 1), None);
        assert_eq!(retired.older.capacity(), 0);
    }

    #[test]
    fn a_long_evaluation_holds_large_facts_only_up_to_a_size() {
        let text = "x".repeat(1024 * 1024);
        let text =
            ferric_rules_core::FerricString::new(&text, ferric_rules_core::StringEncoding::Utf8)
                .unwrap();
        let mut retired = RetiredFacts::default();
        for timestamp in 0..100 {
            let fact = Fact::Template(TemplateFact {
                template_id: TemplateId::null(),
                slots: Box::new([Value::String(text.clone())]),
            });
            retired.retire(1, Timestamp::new(timestamp), fact);
            assert!(retired.recent.len() + retired.older.len() <= 32);
        }
        let kept = |timestamp| {
            let key = (1, Timestamp::new(timestamp));
            retired.recent.contains_key(&key) || retired.older.contains_key(&key)
        };
        assert!((84..100).all(kept));
        assert!(!(0..68).any(kept));
    }
}
