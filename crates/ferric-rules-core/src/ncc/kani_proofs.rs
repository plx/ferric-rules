//! Kani proof harnesses for `ncc` (see docs/verification.md).
//!
//! What is proved, on the production code:
//!
//! * `ncc_empty_memory_removals_are_noops`: on a fresh memory, `remove_result` and
//!   `release_next` release nothing, `hold`, `bar`, `set_passed` and
//!   `remove_parent` are no-ops, no
//!   token has entered, is open or has a pass-through, and
//!   `validate_consistency` holds.
//!
//! Bounds: concrete token identities, one group without variables, no hash-table
//! insertion.
//!
//! Known gaps: nothing that enters a populated memory is covered. Even
//! `validate_consistency` on a memory with one group, inserted directly, did not
//! finish within 7 minutes (see negative/kani_proofs.rs). Who holds whom, the order
//! of release, invariant preservation, parent cleanup and the signals of the node
//! are proved without bounds on a model of this module in
//! verification/verus/ncc_memory.rs.

use super::*;

fn tok(n: u32) -> TokenId {
    TokenId::from(slotmap::KeyData::from_ffi(u64::from(n)))
}

/// Nothing changes a fresh memory but a token that enters or a result.
#[kani::proof]
#[kani::unwind(5)]
fn ncc_empty_memory_removals_are_noops() {
    let mut mem = NccMemory::new(NccMemoryId(0));
    let key = NccGroupKey::new();
    assert!(!mem.remove_result(&key, tok(1)));
    assert_eq!(mem.release_next(&key, tok(1)), None);
    mem.hold(&key, tok(2), tok(1));
    mem.bar(&key, tok(2));
    mem.set_passed(tok(2), tok(3));
    mem.remove_parent(&key, tok(2));
    assert_eq!(mem.take_passed(tok(2)), None);
    assert_eq!(mem.passed(tok(2)), None);
    assert!(!mem.has_entered(tok(2)));
    assert!(!mem.is_open(&key, tok(2)));
    assert!(mem.is_empty());
    assert!(mem.validate_consistency().is_ok());
}
