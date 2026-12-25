//! The limit on the work of matching patterns with several multifields.
//!
//! The ways to split a fact among multifields grow with a power of its length,
//! and a pattern can try all of them without a match, so no limit on what
//! matching keeps can bound the time it takes. This one counts what is tried.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Counts the attempts of one operation to split facts among multifields.
///
/// A search only reads the network, so it counts through a shared reference.
/// Nothing counts concurrently; the counter is atomic because a network can be
/// shared between threads.
#[derive(Debug, Default)]
pub(crate) struct SplitAttempts {
    limit: Option<NonZeroUsize>,
    /// How many the current operation may still make. Unused without a limit.
    left: AtomicUsize,
    /// Whether an operation needed more. What the searches have found since
    /// then is incomplete.
    exceeded: AtomicBool,
}

/// For searches that belong to no operation of a network.
pub(crate) static UNLIMITED: SplitAttempts = SplitAttempts {
    limit: None,
    left: AtomicUsize::new(0),
    exceeded: AtomicBool::new(false),
};

impl SplitAttempts {
    pub(crate) fn new(limit: Option<NonZeroUsize>) -> Self {
        Self {
            limit,
            left: AtomicUsize::new(limit.map_or(0, NonZeroUsize::get)),
            exceeded: AtomicBool::new(false),
        }
    }

    pub(crate) fn is_limited(&self) -> bool {
        self.limit.is_some()
    }

    /// Start to count anew. Returns what the operation so far had left.
    pub(crate) fn renew(&mut self) -> usize {
        let limit = self.limit.map_or(0, NonZeroUsize::get);
        std::mem::replace(self.left.get_mut(), limit)
    }

    /// Go on with an operation that had this many attempts left.
    pub(crate) fn resume(&mut self, left: usize) {
        *self.left.get_mut() = left;
    }

    /// How many attempts the current operation has made, if there is a limit.
    pub(crate) fn made(&self) -> usize {
        let limit = self.limit.map_or(0, NonZeroUsize::get);
        limit.saturating_sub(self.left.load(Ordering::Relaxed))
    }

    /// Whether the current operation may make `count` more attempts, which
    /// count from now on.
    #[inline]
    pub(crate) fn admits(&self, count: usize) -> bool {
        self.limit.is_none() || self.take(count)
    }

    /// Out of line, so that a search without a limit stays as it is.
    #[cold]
    fn take(&self, count: usize) -> bool {
        let left = self.left.load(Ordering::Relaxed).checked_sub(count);
        self.left.store(left.unwrap_or(0), Ordering::Relaxed);
        if left.is_none() {
            self.exceeded.store(true, Ordering::Relaxed);
        }
        left.is_some()
    }

    /// Whether a search has given up, so that no other has to begin.
    #[inline]
    pub(crate) fn exceeded(&self) -> bool {
        self.exceeded.load(Ordering::Relaxed)
    }

    /// Search again.
    pub(crate) fn forget_exceeded(&mut self) {
        *self.exceeded.get_mut() = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempts_run_out_once_and_come_back_with_an_operation() {
        let mut attempts = SplitAttempts::new(NonZeroUsize::new(5));
        assert!(attempts.admits(2) && attempts.admits(3));
        assert_eq!(attempts.made(), 5);
        assert!(!attempts.exceeded(), "the limit itself is allowed");
        assert!(!attempts.admits(1));
        assert!(attempts.exceeded());

        attempts.forget_exceeded();
        assert_eq!(attempts.renew(), 0);
        assert!(attempts.admits(1));
        // An operation within this one.
        let enclosing = attempts.renew();
        assert_eq!(enclosing, 4);
        assert!(!attempts.admits(6));
        assert_eq!(attempts.made(), 5);
        attempts.resume(enclosing);
        assert_eq!(attempts.made(), 1);
    }

    #[test]
    fn nothing_counts_without_a_limit() {
        for mut attempts in [SplitAttempts::default(), SplitAttempts::new(None)] {
            assert!(attempts.admits(usize::MAX) && attempts.admits(usize::MAX));
            let enclosing = attempts.renew();
            attempts.resume(enclosing);
            assert_eq!(attempts.made(), 0);
            assert!(!attempts.exceeded());
        }
    }
}
