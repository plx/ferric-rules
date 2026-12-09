//! Kani proof harnesses for `random` (`RandomState`, the per-engine copy of
//! glibc's 31-word additive `random` stream).
//!
//! DOC PLACEHOLDER: finalized after the measurements.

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

/// Whether `words` is glibc's seed table for `seed`, stated word by word:
/// `words[0]` is the (non-zero) seed and every later word is the seeding
/// step of the one before. By induction on `i` this holds iff
/// `words[i] == glibc_seed_table(seed).state[i]` for every `i` (both are
/// defined by the same first word and the same step); the per-word form
/// keeps each solver query to one step (see
/// `seed_table_matches_glibc_for_every_seed`).
#[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)]
fn is_glibc_seed_table(words: &[u32; DEG], seed: u32) -> bool {
    if words[0] != glibc_nonzero_seed(seed) {
        return false;
    }
    let mut i = 1;
    while i < DEG {
        let previous = i64::from(words[i - 1] as i32);
        if words[i] as i32 != glibc_seed_step(previous) as i32 {
            return false;
        }
        i += 1;
    }
    true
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
/// overflow check) instead of reading out of bounds. The last cover must be
/// reported UNSATISFIABLE: it is the claim that no such state draws
/// normally (`should_panic` alone only shows that some input panics).
#[kani::proof]
#[kani::should_panic]
fn next_rejects_out_of_range_front() {
    let words: [u32; 31] = kani::any();
    let front: usize = kani::any_where(|&f: &usize| f >= 31);
    kani::cover!(front == 31, "first out-of-range front");
    kani::cover!(front > usize::MAX - 28, "front whose rear index overflows");
    let mut state = RandomState { words, front };
    let _ = state.next();
    kani::cover!(true, "next returned on an out-of-range front (must be UNSATISFIABLE)");
}

// ---------------------------------------------------------------------------
// Seeding, for every seed
// ---------------------------------------------------------------------------

/// For every `u32` seed, `seeded` builds glibc's seed table: with `next`
/// replaced by a counting no-op, `seeded(seed)` returns the 31 words of
/// glibc `srandom_r(seed)` before its discarded draws
/// (`is_glibc_seed_table`), with `front = rand_sep = 3` (which, with
/// `rptr = 0 = (3 + 28) % 31`, is the relation of `related`), after calling
/// `next` exactly 310 times (glibc's `10 * rand_deg` discarded draws). Its
/// arithmetic does not overflow and its `expect` never fires, for every
/// seed (Kani's default checks).
#[kani::proof]
#[kani::unwind(312)]
#[kani::stub(RandomState::next, next_counting_stub)]
fn seed_table_matches_glibc_for_every_seed() {
    let seed: u32 = kani::any();
    let table = RandomState::seeded(seed);
    assert_eq!(NEXT_CALLS.load(Ordering::Relaxed), 310);
    assert_eq!(table.front, SEP);
    assert!(is_glibc_seed_table(&table.words, seed));
    assert!(table.words[0] != 0);
    kani::cover!(seed == 0, "seed 0");
    kani::cover!(seed >= 1 << 31, "negative int32_t seed");
    kani::cover!(table.words[30] == 0, "recurrence collapses to 0");
}

/// The same as `seed_table_matches_glibc_for_every_seed`, compared with the
/// whole oracle table at once (`related` against `glibc_seed_table(seed)`).
#[kani::proof]
#[kani::unwind(312)]
#[kani::stub(RandomState::next, next_counting_stub)]
fn seed_table_equals_glibc_table_for_every_seed() {
    let seed: u32 = kani::any();
    let table = RandomState::seeded(seed);
    assert_eq!(NEXT_CALLS.load(Ordering::Relaxed), 310);
    assert!(related(&table, &glibc_seed_table(seed)));
    kani::cover!(seed == 0, "seed 0");
    kani::cover!(seed >= 1 << 31, "negative int32_t seed");
}

/// For every seed, the first seeding step of `seeded` (the loop body of
/// random.rs:26-30 applied to `previous = seed as i32`) gives glibc's first
/// seeding step, and word 0 is glibc's `state[0]`.
#[kani::proof]
#[kani::unwind(312)]
#[kani::stub(RandomState::next, next_counting_stub)]
#[allow(clippy::cast_possible_wrap)]
fn first_seed_step_matches_glibc_for_every_seed() {
    let seed: u32 = kani::any();
    let table = RandomState::seeded(seed);
    assert_eq!(NEXT_CALLS.load(Ordering::Relaxed), 310);
    assert_eq!(table.front, SEP);
    assert_eq!(table.words[0], glibc_nonzero_seed(seed));
    let expected = glibc_seed_step(i64::from(glibc_nonzero_seed(seed) as i32));
    assert!(i64::from(table.words[1]) == expected);
    kani::cover!(seed == 0, "seed 0");
    kani::cover!(seed >= 1 << 31, "negative int32_t seed");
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
/// the next three draws agree. Also checks, on this seed, that the per-word
/// form `is_glibc_seed_table` holds of glibc's own table.
#[allow(clippy::cast_sign_loss)]
fn check_seeding(seed: u32) {
    let mut prod = RandomState::seeded(seed);
    let mut glibc = glibc_srandom_r(seed);
    assert!(related(&prod, &glibc));
    let table = glibc_seed_table(seed).state.map(|w| w as u32);
    assert!(is_glibc_seed_table(&table, seed));
    let mut k = 0;
    while k < 3 {
        let p = prod.next();
        let g = glibc_random_r(&mut glibc);
        assert_eq!(p, i64::from(g));
        k += 1;
    }
    assert!(related(&prod, &glibc));
}

/// `check_seeding` on edge seeds: 0 (replaced by 1), 1, 2, 42, the Schrage
/// quotient boundary 127773, `2^31 - 2`, `2^31 - 1` (whose recurrence
/// collapses to 0, as in glibc), `2^31` and `2^31 + 1` (negative as
/// `int32_t`) and `u32::MAX`; and `seeded(0)` and `Default` are exactly
/// `seeded(1)`.
#[kani::proof]
#[kani::unwind(312)]
fn seeding_refines_glibc_at_edge_seeds() {
    for seed in [
        0u32,
        1,
        2,
        42,
        127_773,
        0x7FFF_FFFE,
        0x7FFF_FFFF,
        0x8000_0000,
        0x8000_0001,
        u32::MAX,
    ] {
        check_seeding(seed);
    }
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
