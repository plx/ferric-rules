//! Kani proof harnesses for `random` (`RandomState`, the per-engine copy of
//! glibc's 31-word additive `random` stream).
//!
//! The reference is an independent transcription of glibc's
//! `stdlib/random_r.c` for `TYPE_3` (degree 31, separation 3), the generator
//! behind `srand`/`rand` on the pinned Linux CLIPS 6.30 reference:
//! `glibc_srandom_r` (seed 0 replaced by 1; `state[0] = seed`; 30 words from
//! the Park-Miller recurrence `16807 * x mod (2^31 - 1)` computed with
//! Schrage's decomposition, `glibc_seed_step`; `fptr = &state[3]`,
//! `rptr = &state[0]`; then `10 * 31 = 310` discarded draws) and
//! `glibc_random_r` (`*fptr += (uint32_t) *rptr`, result `val >> 1`, two
//! independently wrapping pointers). It keeps glibc's state type
//! (`int32_t`), `uint32_t` sum and pointer structure; the `int32_t` seeding
//! variable is held in an `i64` with its range asserted at every store, so
//! every operation has its C value. It was not derived from random.rs, and
//! `oracle_matches_published_streams` grounds it against glibc's published
//! `rand()` stream for seed 1 and the reference-platform streams recorded in
//! random.rs's unit tests.
//!
//! What is proved, on the production code:
//!
//! - `next_refines_glibc_random_r`: for every state with `front < 31` and the
//!   glibc state related to it (`related`: the same words, `fptr = front`,
//!   `rptr = (front + 28) % 31`), one `next()` returns glibc's result,
//!   produces glibc's state and re-establishes the relation; the draw is in
//!   `[0, 2^31)`; no overflow or out-of-bounds access. By induction, from
//!   any related state every later draw agrees with glibc.
//! - `seeded_is_safe_for_every_seed`: for every `u32` seed, `seeded` (the
//!   recurrence, its `expect` and the 310 draws) has no arithmetic overflow
//!   and no panic, and ends with `front = 3`.
//! - `seeding_structure_for_every_seed` (with `next` stubbed by a counting
//!   no-op, `-Z stubbing`, so that `seeded` returns the state its discarded
//!   draws start from, random.rs:32-36): for every seed, that state has
//!   `front = 3` (glibc's pointers, under `related`), word 0 equal to the
//!   seed with 0 replaced by 1, and words 1 to 30 below `2^31 - 1`, and
//!   `next` is called exactly 310 times (glibc's discarded draws).
//! - `seeding_refines_glibc_seed_*` (`check_seeding`, unstubbed, one harness
//!   per seed): for the seeds 0, 1, 2, 42, 127773, `2^31 - 2`, `2^31 - 1`,
//!   `2^31`, `2^31 + 1` and `u32::MAX`, `seeded(seed)` is related to glibc
//!   `srandom_r(seed)` (all 31 words bit for bit after the recurrence and the
//!   310 discarded draws, and the pointers) and the next three draws agree.
//! - `seed_zero_and_default_are_seed_one`: `seeded(0)` and `Default` are
//!   exactly `seeded(1)` (glibc's documented replacement of seed 0).
//! - `oracle_matches_published_streams`: the oracle reproduces glibc's
//!   published `rand()` outputs for seed 1 (1804289383, 846930886,
//!   1681692777) and the reference-platform values for seeds 42, `u32::MAX`
//!   and `2^31`.
//! - `next_preserves_nonzero_state`: on every in-range state with a non-zero
//!   word, `next` keeps `front < 31` and a non-zero word.
//! - `validate_snapshot_exact` (only with `--features serde`, where the
//!   function exists): for every `front: usize` and every 31 words,
//!   `validate_snapshot` accepts iff `front < 31` and some word is non-zero
//!   (an independent predicate), and every accepted state draws without
//!   panicking and stays accepted. With `seeding_structure_for_every_seed`
//!   and `next_preserves_nonzero_state` it accepts every state reachable
//!   from any seed: the state `seeded` draws from has `front = 3` and a
//!   non-zero word 0, and `next` preserves both properties. It is a
//!   structural check (safe to draw from, not the all-zero stream), not a
//!   reachability check, and the code claims no more (it has no doc
//!   comment).
//! - `next_rejects_out_of_range_front` (`should_panic`): `next()` on an
//!   unvalidated state with `front >= 31` panics (bounds or overflow check);
//!   its last cover, placed after the call, is reported UNREACHABLE, which
//!   shows that no such call returns normally.
//!
//! Bounds: the seeding loops are fully unrolled (30 recurrence steps, 310
//! draws, unwind 312); the `next` harnesses are single steps on fully
//! symbolic states.
//!
//! Gaps: glibc refinement of the seeded table, and hence of the stream after
//! seeding, is proved only for the listed seeds; for an arbitrary seed only
//! its structure (above) and safety are. With a symbolic seed, comparing
//! the production table with the oracle needs the solver to prove that two
//! 64-bit divisions by 127773 of equal operands agree (CBMC encodes each
//! `/` and `%` as a separate relational divider), which exceeded the budget:
//! the 30 words compared one step at a time timed out at 1200 s (5 solver
//! runs of 8-154 s, the sixth unfinished), and so did the first word alone
//! (3 solver runs of 27-323 s, the fourth unfinished); the notes of an
//! earlier attempt report the same for comparing the whole seeded state
//! (with kissat and cadical) and for a 16-seed window. A review re-check
//! with CBMC's SMT backend (`--cbmc-args --z3`, Z3 4.16.0 from the Verus
//! distribution) on the whole stubbed table (31 words, symbolic seed) was
//! also stopped at its 900 s timeout. So a change to the recurrence that
//! keeps its results below `2^31 - 1` (e.g. a wrong Schrage constant) is
//! caught only by the per-seed harnesses, not for every seed. The
//! oracle is a transcription of glibc's algorithm, not glibc itself. The
//! `seed` builtin's `i64 -> u32` conversion (environment.rs) is not covered.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// glibc `TYPE_3`: `rand_deg`.
const DEG: usize = 31;
/// glibc `TYPE_3`: `rand_sep`.
const SEP: usize = 3;
/// glibc `kc * 10` with `kc = rand_deg`: the number of discarded draws.
#[allow(clippy::cast_possible_wrap)]
const DISCARDS: i64 = (DEG as i64) * 10;

/// glibc `struct random_data` for `TYPE_3`, with `fptr`/`rptr` as indices
/// into `state` (`end_ptr` is `state + DEG`).
#[derive(Clone)]
struct GlibcRandomData {
    state: [i32; DEG],
    fptr: usize,
    rptr: usize,
}

/// Transcription of glibc `__random_r` (`TYPE_3` branch):
/// `val = *fptr += (uint32_t) *rptr; *result = val >> 1;` then advance
/// `fptr`, wrapping it to `state` (and advancing `rptr`) at `end_ptr`, else
/// advance `rptr`, wrapping it to `state` at `end_ptr`.
#[allow(clippy::cast_sign_loss, clippy::cast_possible_wrap)]
fn glibc_random_r(buf: &mut GlibcRandomData) -> i32 {
    // `*fptr + (uint32_t) *rptr` is computed in `uint32_t` (modulo 2^32) and
    // stored back into the `int32_t` slot (GCC: modulo 2^32).
    let val: u32 = (buf.state[buf.fptr] as u32).wrapping_add(buf.state[buf.rptr] as u32);
    buf.state[buf.fptr] = val as i32;
    // `int32_t *result = val >> 1` always fits (31 bits).
    let result = (val >> 1) as i32;
    buf.fptr += 1;
    if buf.fptr >= DEG {
        buf.fptr = 0;
        buf.rptr += 1;
    } else {
        buf.rptr += 1;
        if buf.rptr >= DEG {
            buf.rptr = 0;
        }
    }
    result
}

/// Whether `x` is an `int32_t` value.
fn in_i32(x: i64) -> bool {
    x >= i64::from(i32::MIN) && x <= i64::from(i32::MAX)
}

/// One iteration of the seeding loop of glibc `__srandom_r`, from the
/// `int32_t` value `word` to the next one:
///
/// ```c
/// long int hi = word / 127773;
/// long int lo = word % 127773;
/// word = 16807 * lo - 2836 * hi;
/// if (word < 0)
///   word += 2147483647;
/// ```
///
/// glibc's comment: this computes `(16807 * state[i - 1]) % 2147483647`
/// but "avoids overflowing 31 bits" (Schrage's method, `127773 = M / 16807`,
/// `2836 = M % 16807`). The `int32_t` variable is held in an `i64` and its
/// range is asserted wherever C stores into it, so every operation has the
/// value it has in C (C and Rust `/` and `%` both truncate toward zero).
fn glibc_seed_step(word: i64) -> i64 {
    assert!(in_i32(word));
    let hi: i64 = word / 127_773;
    let lo: i64 = word % 127_773;
    let mut word = 16_807 * lo - 2_836 * hi;
    assert!(in_i32(word));
    if word < 0 {
        word += 2_147_483_647;
    }
    assert!(in_i32(word));
    word
}

/// glibc's seed: "We must make sure the seed is not 0. Take arbitrarily 1
/// in this case."
fn glibc_nonzero_seed(seed: u32) -> u32 {
    if seed == 0 {
        1
    } else {
        seed
    }
}

/// The part of glibc `__srandom_r` before the discarded draws: `state[0] =
/// seed` (`unsigned int` into `int32_t`, GCC: modulo 2^32), `state[i]` the
/// seeding step of `state[i - 1]` (`int32_t word = seed;` then
/// `*++dst = word` after each step), `fptr = &state[rand_sep]`,
/// `rptr = &state[0]`.
#[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)]
fn glibc_seed_table(seed: u32) -> GlibcRandomData {
    let seed = glibc_nonzero_seed(seed);
    let mut state = [0i32; DEG];
    state[0] = seed as i32;
    let mut word: i64 = i64::from(seed as i32);
    let mut i = 1;
    while i < DEG {
        word = glibc_seed_step(word);
        state[i] = word as i32;
        i += 1;
    }
    GlibcRandomData {
        state,
        fptr: SEP,
        rptr: 0,
    }
}

/// Transcription of glibc `__srandom_r` for `TYPE_3`: the seeded table and
/// pointers (`glibc_seed_table`), then `kc *= 10; while (--kc >= 0)
/// __random_r (buf, &discard);`.
fn glibc_srandom_r(seed: u32) -> GlibcRandomData {
    let mut buf = glibc_seed_table(seed);
    let mut kc: i64 = DISCARDS;
    loop {
        kc -= 1;
        if kc < 0 {
            break;
        }
        let _ = glibc_random_r(&mut buf);
    }
    buf
}

/// The refinement relation between a production state and a glibc state:
/// the same 31 words (as bit patterns), `fptr = front` and `rptr` 28 words
/// after it (equivalently 3 before it), modulo 31.
#[allow(clippy::cast_sign_loss)]
fn related(prod: &RandomState, glibc: &GlibcRandomData) -> bool {
    let mut i = 0;
    while i < DEG {
        if prod.words[i] != glibc.state[i] as u32 {
            return false;
        }
        i += 1;
    }
    prod.front == glibc.fptr && glibc.rptr == (prod.front + 28) % 31
}

/// The glibc state related to a production state with `front < 31`.
#[allow(clippy::cast_possible_wrap)]
fn glibc_view(prod: &RandomState) -> GlibcRandomData {
    let mut state = [0i32; DEG];
    let mut i = 0;
    while i < DEG {
        state[i] = prod.words[i] as i32;
        i += 1;
    }
    GlibcRandomData {
        state,
        fptr: prod.front,
        rptr: (prod.front + 28) % 31,
    }
}

/// Independent statement of "some word is non-zero".
fn spec_some_nonzero(words: &[u32; 31]) -> bool {
    let mut i = 0;
    while i < 31 {
        if words[i] != 0 {
            return true;
        }
        i += 1;
    }
    false
}

/// An arbitrary in-range production state.
fn any_state() -> RandomState {
    let words: [u32; 31] = kani::any();
    let front: usize = kani::any_where(|&f: &usize| f < 31);
    RandomState { words, front }
}

/// Number of calls of `next_counting_stub`.
static NEXT_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Replaces `RandomState::next` inside `seeded` (with `-Z stubbing`): leaves
/// the state as it is and counts the call, so `seeded` returns the table it
/// built before its discarded draws. `next` itself is checked, for every
/// state, by `next_refines_glibc_random_r`.
#[allow(dead_code)] // Referenced only by `#[kani::stub]`.
fn next_counting_stub(_state: &mut RandomState) -> i64 {
    NEXT_CALLS.fetch_add(1, Ordering::Relaxed);
    0
}

// ---------------------------------------------------------------------------
// `next`
// ---------------------------------------------------------------------------

/// One `next()` refines one glibc `random_r` step from any related state.
#[kani::proof]
#[kani::unwind(32)]
fn next_refines_glibc_random_r() {
    let mut prod = any_state();
    let mut glibc = glibc_view(&prod);
    assert!(related(&prod, &glibc));
    let front_before = prod.front;
    let p = prod.next();
    let g = glibc_random_r(&mut glibc);
    assert_eq!(p, i64::from(g));
    assert!((0..1i64 << 31).contains(&p));
    assert!(prod.front < 31);
    assert!(related(&prod, &glibc));

    kani::cover!(front_before == 30, "fptr wraps to state[0]");
    kani::cover!(front_before == 2, "rptr wraps to state[0]");
    kani::cover!(front_before == 10, "no wrap");
    kani::cover!(p == (1i64 << 31) - 1, "maximum draw");
}

/// Inductive step: `next()` preserves "some word is non-zero" (and
/// `front < 31`).
#[kani::proof]
#[kani::unwind(32)]
fn next_preserves_nonzero_state() {
    let mut state = any_state();
    kani::assume(spec_some_nonzero(&state.words));
    let _ = state.next();
    assert!(state.front < 31);
    assert!(spec_some_nonzero(&state.words));
    kani::cover!(
        state.words.iter().filter(|w| **w != 0).count() == 1,
        "one non-zero word left"
    );
}

/// `next()` on an unvalidated out-of-range `front` panics (index bounds or
/// overflow check) instead of reading out of bounds. The last cover is
/// expected to be reported UNREACHABLE: it is the claim that no such state
/// draws normally (`should_panic` alone only shows that some input panics).
#[kani::proof]
#[kani::should_panic]
fn next_rejects_out_of_range_front() {
    let words: [u32; 31] = kani::any();
    let front: usize = kani::any_where(|&f: &usize| f >= 31);
    kani::cover!(front == 31, "first out-of-range front");
    kani::cover!(front > usize::MAX - 28, "front whose rear index overflows");
    let mut state = RandomState { words, front };
    let _ = state.next();
    kani::cover!(
        true,
        "next returned on an out-of-range front (expected UNREACHABLE)"
    );
}

// ---------------------------------------------------------------------------
// Seeding, for every seed
// ---------------------------------------------------------------------------

/// For every seed, the structure of `seeded` around its recurrence: with
/// `next` replaced by a counting no-op, `seeded(seed)` calls `next` exactly
/// 310 times (glibc's `10 * rand_deg` discarded draws) and then returns
/// the state it drew from, whose `front` is 3 (glibc's
/// `fptr = &state[rand_sep]`, with `rptr = &state[0]` 28 words after it
/// modulo 31: the relation of `related`), whose word 0 is the seed with 0
/// replaced by 1 (glibc's seed rule, so never 0), and whose other 30 words
/// are below `2^31 - 1` (residues of the Park-Miller recurrence). The
/// recurrence's arithmetic and its `expect` are checked for every seed.
#[kani::proof]
#[kani::unwind(312)]
#[kani::stub(RandomState::next, next_counting_stub)]
fn seeding_structure_for_every_seed() {
    let seed: u32 = kani::any();
    let table = RandomState::seeded(seed);
    assert_eq!(NEXT_CALLS.load(Ordering::Relaxed), 310);
    assert_eq!(table.front, SEP);
    assert_eq!(table.words[0], glibc_nonzero_seed(seed));
    let mut i = 1;
    while i < DEG {
        assert!(table.words[i] < 0x7FFF_FFFF);
        i += 1;
    }
    kani::cover!(seed == 0, "seed 0");
    kani::cover!(seed >= 1 << 31, "negative int32_t seed");
    kani::cover!(table.words[30] == 0, "recurrence collapses to 0");
}

/// The unstubbed `seeded` is free of arithmetic overflow and panics for
/// every seed, and ends with `front = 3` (310 = 10 * 31 draws).
#[kani::proof]
#[kani::unwind(312)]
fn seeded_is_safe_for_every_seed() {
    let seed: u32 = kani::any();
    let state = RandomState::seeded(seed);
    assert_eq!(state.front, SEP);
    kani::cover!(seed == 0, "seed 0");
    kani::cover!(seed >= 1 << 31, "negative int32_t seed");
}

// ---------------------------------------------------------------------------
// Seeding, end to end on concrete seeds; grounding of the oracle
// ---------------------------------------------------------------------------

/// Seeding checks for one seed, unstubbed: `seeded(seed)` is related to
/// glibc `srandom_r(seed)` (the table and the 310 discarded draws agree) and
/// the next three draws agree.
fn check_seeding(seed: u32) {
    let mut prod = RandomState::seeded(seed);
    let mut glibc = glibc_srandom_r(seed);
    assert!(related(&prod, &glibc));
    let mut k = 0;
    while k < 3 {
        let p = prod.next();
        let g = glibc_random_r(&mut glibc);
        assert_eq!(p, i64::from(g));
        k += 1;
    }
    assert!(related(&prod, &glibc));
}

macro_rules! seeding_harnesses {
    ($($name:ident: $seed:expr;)*) => {$(
        /// `check_seeding` on one edge seed (one harness per seed keeps the
        /// number of properties within what Kani's driver can collect).
        #[kani::proof]
        #[kani::unwind(312)]
        fn $name() {
            check_seeding($seed);
        }
    )*};
}

// Edge seeds: 0 (replaced by 1), 1, 2, 42, the Schrage quotient boundary
// 127773, `2^31 - 2`, `2^31 - 1` (whose recurrence collapses to 0, as in
// glibc), `2^31` and `2^31 + 1` (negative as `int32_t`) and `u32::MAX`.
seeding_harnesses! {
    seeding_refines_glibc_seed_0: 0;
    seeding_refines_glibc_seed_1: 1;
    seeding_refines_glibc_seed_2: 2;
    seeding_refines_glibc_seed_42: 42;
    seeding_refines_glibc_seed_127773: 127_773;
    seeding_refines_glibc_seed_2_31_minus_2: 0x7FFF_FFFE;
    seeding_refines_glibc_seed_2_31_minus_1: 0x7FFF_FFFF;
    seeding_refines_glibc_seed_2_31: 0x8000_0000;
    seeding_refines_glibc_seed_2_31_plus_1: 0x8000_0001;
    seeding_refines_glibc_seed_u32_max: u32::MAX;
}

/// `seeded(0)` and `Default` are exactly `seeded(1)` (glibc's documented
/// replacement of seed 0).
#[kani::proof]
#[kani::unwind(312)]
fn seed_zero_and_default_are_seed_one() {
    let zero = RandomState::seeded(0);
    let one = RandomState::seeded(1);
    let default = RandomState::default();
    assert_eq!(zero.words, one.words);
    assert_eq!(zero.front, one.front);
    assert_eq!(default.words, one.words);
    assert_eq!(default.front, one.front);
}

/// Grounds the oracle: glibc's published `rand()` stream for the default
/// seed 1, and the reference-platform streams recorded in random.rs's unit
/// tests (seeds 42, `u32::MAX` and `2^31`).
#[kani::proof]
#[kani::unwind(312)]
fn oracle_matches_published_streams() {
    for (seed, expected) in [
        (1u32, [1_804_289_383, 846_930_886, 1_681_692_777]),
        (42, [71_876_166, 708_592_740, 1_483_128_881]),
    ] {
        let mut glibc = glibc_srandom_r(seed);
        for value in expected {
            assert_eq!(glibc_random_r(&mut glibc), value);
        }
    }
    for (seed, expected) in [
        (u32::MAX, [254_925_627, 1_205_188_300]),
        (1 << 31, [1_336_741_213, 1_210_407_648]),
    ] {
        let mut glibc = glibc_srandom_r(seed);
        for value in expected {
            assert_eq!(glibc_random_r(&mut glibc), value);
        }
    }
}

// ---------------------------------------------------------------------------
// validate_snapshot
// ---------------------------------------------------------------------------

/// `validate_snapshot` accepts exactly `front < 31` with some non-zero word;
/// accepted states draw without panicking and stay accepted.
#[cfg(feature = "serde")]
#[kani::proof]
#[kani::unwind(32)]
fn validate_snapshot_exact() {
    let words: [u32; 31] = kani::any();
    let front: usize = kani::any();
    let mut state = RandomState { words, front };
    let expected = front < 31 && spec_some_nonzero(&words);
    let accepted = state.validate_snapshot().is_ok();
    assert_eq!(accepted, expected);
    if accepted {
        let _ = state.next();
        assert!(state.validate_snapshot().is_ok());
    }
    kani::cover!(accepted, "accepted");
    kani::cover!(front >= 31 && spec_some_nonzero(&words), "rejected: front");
    kani::cover!(
        front < 31 && !spec_some_nonzero(&words),
        "rejected: all zero"
    );
}
