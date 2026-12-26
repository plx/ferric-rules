//! Kani proof harnesses for `match_memory` (see docs/verification.md).
//!
//! What is proved, on the production code:
//!
//! * `match_empty_memory_removals_are_noops`: on a fresh memory, `release` and
//!   `remove_parent` report that no match decided, `take_passed` returns `None`, all
//!   queries report an undecided parent, and `validate_consistency` holds.
//! * `match_passthrough_lifecycle`: after `set_passed(p, t)` the memory is consistent
//!   and reports `t` for `p`. Both ways to remove it (`take_passed`, `remove_parent`)
//!   leave an empty, consistent memory.
//!
//! Bounds: concrete token and fact identities; at most one hash-table
//! insertion per harness.
//!
//! Known gaps: `decide`, and `release` on a populated memory, are not covered here. One
//! `decide` performs four hash-table insertions, one of them inside a map value;
//! symbolic execution of as many in the memory for negations that this one replaces did
//! not finish within 20 minutes, and one insertion with a choice of two removals took
//! about 11. That the lists hold the decisions by their order, which partial matches a
//! fact releases and in which turn, and which match decides after any sequence of
//! operations is proved without bounds on a model of this module in
//! verification/verus/match_memory.rs.

use super::*;

fn tok(n: u32) -> TokenId {
    TokenId::from(slotmap::KeyData::from_ffi(u64::from(n)))
}

fn fact(n: u32) -> FactId {
    FactId::from(slotmap::KeyData::from_ffi(u64::from(n)))
}

/// Nothing changes a fresh memory but a decision or a pass-through.
#[kani::proof]
#[kani::unwind(5)]
fn match_empty_memory_removals_are_noops() {
    let mut mem = MatchMemory::new(MatchMemoryId(0));
    assert!(!mem.release(tok(1)));
    assert!(!mem.remove_parent(tok(1)));
    assert_eq!(mem.take_passed(tok(1)), None);
    assert!(!mem.is_decided(tok(1)));
    assert!(mem.decision(tok(1)).is_none());
    assert!(mem.decided_by(fact(1)).next().is_none());
    assert_eq!(mem.decisions(), 0);
    assert!(mem.is_empty());
    assert!(mem.validate_consistency().is_ok());
}

/// Recording a pass-through for one parent keeps the memory consistent, and either way
/// to remove it leaves nothing behind.
#[kani::proof]
#[kani::unwind(5)]
fn match_passthrough_lifecycle() {
    let mut mem = MatchMemory::new(MatchMemoryId(0));
    mem.set_passed(tok(1), tok(2));
    assert!(mem.validate_consistency().is_ok());
    assert_eq!(mem.passed(tok(1)), Some(tok(2)));
    assert!(!mem.is_decided(tok(1)));
    if kani::any() {
        assert_eq!(mem.take_passed(tok(1)), Some(tok(2)));
    } else {
        assert!(!mem.remove_parent(tok(1)));
    }
    assert_eq!(mem.passed(tok(1)), None);
    assert!(mem.is_empty());
    assert!(mem.validate_consistency().is_ok());
}
