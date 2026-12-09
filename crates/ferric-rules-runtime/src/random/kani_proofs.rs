//! Kani proof harnesses for `random` (`RandomState`, the per-engine copy of
//! glibc's 31-word additive `random` stream).
//!
//! The reference is an independent transcription of glibc's
//! `stdlib/random_r.c` for `TYPE_3` (degree 31, separation 3), the generator
//! behind `srand`/`rand` on the pinned Linux CLIPS 6.30 reference:
//! `glibc_srandom_r` (seed 0 replaced by 1; `state[0] = seed`; 30 words from
//! the Park-Miller recurrence `16807 * x mod (2^31 - 1)` computed with
//! Schrage's decomposition `127773 = q`, `2836 = r` on a signed 32-bit
//! `word`; `fptr = &state[3]`, `rptr = &state[0]`; then `10 * 31 = 310`
//! discarded draws) and `glibc_random_r` (`*fptr += (uint32_t) *rptr`,
//! result `val >> 1`, two independently wrapping pointers). It keeps glibc's
//! C types (`int32_t` state, `long int` hi/lo, `uint32_t` sum) and pointer
//! structure, and was not derived from `random.rs`; it is grounded by the
//! published glibc `rand()` stream for the default seed 1.
//!
//! What is proved, on the production code:
//!
//! - `seeded_refines_glibc_srandom_r`: for every `u32` seed, `seeded(seed)`
//!   equals the oracle state after `srandom_r` (all 31 words bit-for-bit,
//!   `front == fptr`, `(front + 28) % 31 == rptr`), and the first three
//!   draws are equal. The production recurrence never overflows `i64` and
//!   its `u32::try_from(..).expect(..)` never panics (Kani's default overflow
//!   and panic checks); the oracle's own claim that Schrage's method stays
//!   within `int32_t` is asserted. Seed 0 behaves exactly as seed 1 (glibc's
//!   documented replacement); covers show seed 0, seeds whose `int32_t`
//!   reading is negative, and seeds `2^31 - 1`/`2^31 + 1` (whose recurrence
//!   collapses to 0, as in glibc) are reached.
//! - `next_refines_glibc_random_r`: for every state with `front < 31` and the
//!   oracle state related to it (same words, `fptr = front`,
//!   `rptr = (front + 28) % 31`), one `next()` returns the oracle's result,
//!   produces the oracle's state and re-establishes the relation; the result
//!   is in `[0, 2^31)`. With the previous harness this gives refinement of
//!   the whole stream, for every number of draws, by induction.
//! - `published_glibc_streams`: concrete grounding of the oracle against the
//!   published glibc `rand()` outputs for seed 1 (1804289383, 846930886,
//!   1681692777) and of both oracle and production on edge seeds
//!   (0, 1, 42, 2^31 - 1, 2^31, 2^31 + 1, u32::MAX), with `seeded(0)` equal
//!   to `seeded(1)` as a whole state and `Default` equal to `seeded(1)`.
//! - Invariants of reachable states (seeding is the base case, `next` the
//!   inductive step, so they hold after any number of draws):
//!   `seeded_state_has_odd_word` (some word is odd after seeding, for every
//!   seed) and `next_preserves_odd_word`; `next_preserves_nonzero_state`
//!   (a state that is not all zero stays not all zero).
//! - `validate_snapshot_exact` (only with `--features serde`, where the
//!   function exists): for every `front: usize` and every 31 words,
//!   `validate_snapshot` accepts iff `front < 31` and some word is non-zero
//!   (an independent predicate); every accepted state can draw without
//!   panicking and stays accepted. `validate_snapshot_accepts_seeded`: it
//!   accepts `seeded(seed)` for every seed, so (with the inductive harnesses)
//!   every reachable state. `validate_snapshot_accepts_unreachable_state`:
//!   it also accepts `[2, 0, ..., 0]` with `front = 3`, which has no odd word
//!   and is therefore unreachable; the check is a structural sanity check
//!   (safe to draw from, never degenerates to the all-zero stream), not a
//!   reachability check, and it does not claim more.
//! - `next_rejects_out_of_range_front` (`should_panic`): `next()` on an
//!   unvalidated state with `front >= 31` panics (bounds or overflow check)
//!   rather than reading out of bounds, which is why snapshots are validated.
//!
//! Bounds: the seeding loops are fully unrolled (30 recurrence steps and 310
//! discarded draws); all other harnesses are single-step on fully symbolic
//! states. No input is bounded except as stated.
//!
//! Gaps: the oracle is a transcription of glibc's algorithm, not glibc
//! itself; its agreement with the real library is grounded only on the
//! seed-1 published stream (plus the production unit tests' seed-42 and
//! high-bit seeds, which came from the reference platform). The `seed`
//! builtin's `i64 -> u32` conversion (environment.rs) is not covered here.

use super::*;

/// glibc `TYPE_3`: `rand_deg`.
const DEG: usize = 31;
/// glibc `TYPE_3`: `rand_sep`.
const SEP: usize = 3;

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

/// Transcription of glibc `__srandom_r` for `TYPE_3`.
#[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)]
fn glibc_srandom_r(seed: u32) -> GlibcRandomData {
    // "We must make sure the seed is not 0. Take arbitrarily 1 in this case."
    let seed = if seed == 0 { 1 } else { seed };
    let mut state = [0i32; DEG];
    // `state[0] = seed;` (`unsigned int` into `int32_t`, GCC: modulo 2^32).
    state[0] = seed as i32;
    // `int32_t word = seed;`
    let mut word: i32 = seed as i32;
    let mut i = 1;
    while i < DEG {
        // `long int hi = word / 127773; long int lo = word % 127773;`
        // (C division truncates toward zero, as Rust's does).
        let hi: i64 = i64::from(word / 127_773);
        let lo: i64 = i64::from(word % 127_773);
        // `word = 16807 * lo - 2836 * hi;` computed in `long int`, stored in
        // `int32_t`. glibc's comment: this "avoids overflowing 31 bits".
        let wide: i64 = 16_807 * lo - 2_836 * hi;
        assert!(wide >= i64::from(i32::MIN) && wide <= i64::from(i32::MAX));
        word = wide as i32;
        if word < 0 {
            word += 2_147_483_647;
        }
        state[i] = word;
        i += 1;
    }
    let mut buf = GlibcRandomData {
        state,
        fptr: SEP,
        rptr: 0,
    };
    // `kc *= 10; while (--kc >= 0) __random_r (buf, &discard);`
    let mut kc: i64 = (DEG as i64) * 10;
    loop {
        kc -= 1;
        if kc < 0 {
            break;
        }
        let _ = glibc_random_r(&mut buf);
    }
    buf
}

/// The refinement relation between a production state and a glibc state.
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

/// "Some word is odd": the low bits of the words form a GF(2) shift register
/// that the additive update maps bijectively, so this is invariant.
fn spec_some_odd(words: &[u32; 31]) -> bool {
    let mut i = 0;
    while i < 31 {
        if words[i] & 1 == 1 {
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

/// `seeded` refines glibc `srandom_r` for every seed, including the first
/// three draws.
#[kani::proof]
#[kani::unwind(312)]
#[kani::solver(kissat)]
#[allow(clippy::cast_sign_loss)]
fn seeded_refines_glibc_srandom_r() {
    let seed: u32 = kani::any();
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

    kani::cover!(seed == 0, "seed 0");
    kani::cover!(seed >= 1 << 31, "seed negative as int32_t");
    kani::cover!(seed == 0x7FFF_FFFF, "seed 2^31 - 1");
    kani::cover!(seed == 0x8000_0001, "seed 2^31 + 1");
}

/// One `next()` refines one glibc `random_r` step from any related state.
#[kani::proof]
#[kani::unwind(32)]
#[allow(clippy::cast_possible_wrap)]
fn next_refines_glibc_random_r() {
    let mut prod = any_state();
    let mut state = [0i32; DEG];
    let mut i = 0;
    while i < DEG {
        state[i] = prod.words[i] as i32;
        i += 1;
    }
    let mut glibc = GlibcRandomData {
        state,
        fptr: prod.front,
        rptr: (prod.front + 28) % 31,
    };
    assert!(related(&prod, &glibc));
    let front_before = prod.front;
    let p = prod.next();
    let g = glibc_random_r(&mut glibc);
    assert_eq!(p, i64::from(g));
    assert!((0..1i64 << 31).contains(&p));
    assert!(related(&prod, &glibc));

    kani::cover!(front_before == 30, "fptr wraps to state[0]");
    kani::cover!(front_before == 2, "rptr wraps to state[0]");
    kani::cover!(front_before == 10, "no wrap");
    kani::cover!(p == (1i64 << 31) - 1, "maximum draw");
}

/// Concrete grounding against the published glibc stream, and edge seeds.
#[kani::proof]
#[kani::unwind(312)]
fn published_glibc_streams() {
    // glibc `srand(1)` / default-state `rand()` stream.
    let mut glibc = glibc_srandom_r(1);
    assert_eq!(glibc_random_r(&mut glibc), 1_804_289_383);
    assert_eq!(glibc_random_r(&mut glibc), 846_930_886);
    assert_eq!(glibc_random_r(&mut glibc), 1_681_692_777);

    for seed in [0u32, 1, 42, 0x7FFF_FFFF, 0x8000_0000, 0x8000_0001, u32::MAX] {
        let mut prod = RandomState::seeded(seed);
        let mut glibc = glibc_srandom_r(seed);
        assert!(related(&prod, &glibc));
        assert_eq!(prod.next(), i64::from(glibc_random_r(&mut glibc)));
    }

    let zero = RandomState::seeded(0);
    let one = RandomState::seeded(1);
    let default = RandomState::default();
    assert_eq!(zero.words, one.words);
    assert_eq!(zero.front, one.front);
    assert_eq!(default.words, one.words);
    assert_eq!(default.front, one.front);
}

/// Base case: every seeded state has an odd word (hence is not all zero).
#[kani::proof]
#[kani::unwind(312)]
#[kani::solver(kissat)]
fn seeded_state_has_odd_word() {
    let seed: u32 = kani::any();
    let state = RandomState::seeded(seed);
    assert!(state.front < 31);
    assert!(spec_some_odd(&state.words));
    assert!(spec_some_nonzero(&state.words));
    kani::cover!(seed & 1 == 0, "even seed");
}

/// Inductive step: `next()` preserves "some word is odd".
#[kani::proof]
#[kani::unwind(32)]
fn next_preserves_odd_word() {
    let mut state = any_state();
    let before = spec_some_odd(&state.words);
    kani::assume(before);
    let _ = state.next();
    assert!(state.front < 31);
    assert!(spec_some_odd(&state.words));
    kani::cover!(state.words.iter().filter(|w| *w & 1 == 1).count() == 1, "one odd word left");
}

/// Inductive step: `next()` preserves "some word is non-zero".
#[kani::proof]
#[kani::unwind(32)]
fn next_preserves_nonzero_state() {
    let mut state = any_state();
    kani::assume(spec_some_nonzero(&state.words));
    let _ = state.next();
    assert!(state.front < 31);
    assert!(spec_some_nonzero(&state.words));
    kani::cover!(state.words.iter().filter(|w| **w != 0).count() == 1, "one non-zero word left");
}

/// `next()` on an unvalidated out-of-range `front` panics (index bounds or
/// overflow check) instead of reading out of bounds.
#[kani::proof]
#[kani::should_panic]
fn next_rejects_out_of_range_front() {
    let words: [u32; 31] = kani::any();
    let front: usize = kani::any_where(|&f: &usize| f >= 31);
    kani::cover!(front == 31, "first out-of-range front");
    kani::cover!(front > usize::MAX - 28, "front whose rear index overflows");
    let mut state = RandomState { words, front };
    let _ = state.next();
}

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
    kani::cover!(front < 31 && !spec_some_nonzero(&words), "rejected: all zero");
}

/// `validate_snapshot` accepts every seeded state (base case of "accepts
/// every reachable state").
#[cfg(feature = "serde")]
#[kani::proof]
#[kani::unwind(312)]
#[kani::solver(kissat)]
fn validate_snapshot_accepts_seeded() {
    let seed: u32 = kani::any();
    let state = RandomState::seeded(seed);
    assert!(state.validate_snapshot().is_ok());
}

/// `validate_snapshot` is weaker than reachability: it accepts a state with
/// no odd word, which `seeded_state_has_odd_word` and
/// `next_preserves_odd_word` show is unreachable.
#[cfg(feature = "serde")]
#[kani::proof]
#[kani::unwind(32)]
fn validate_snapshot_accepts_unreachable_state() {
    let mut words = [0u32; 31];
    words[0] = 2;
    let state = RandomState { words, front: 3 };
    assert!(!spec_some_odd(&state.words));
    assert!(state.validate_snapshot().is_ok());
}
