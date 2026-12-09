//! Kani proof harnesses for `random` (`RandomState`, the per-engine copy of
//! glibc's 31-word additive `random` stream).
//!
//! The reference is an independent transcription of glibc's
//! `stdlib/random_r.c` for `TYPE_3` (degree 31, separation 3), the generator
//! behind `srand`/`rand` on the pinned Linux CLIPS 6.30 reference:
//! `glibc_srandom_r` (seed 0 replaced by 1; `state[0] = seed`; 30 words from
//! the Park-Miller recurrence `16807 * x mod (2^31 - 1)` computed with
//! Schrage's decomposition `127773 = q`, `2836 = r`; `fptr = &state[3]`,
//! `rptr = &state[0]`; then `10 * 31 = 310` discarded draws) and
//! `glibc_random_r` (`*fptr += (uint32_t) *rptr`, result `val >> 1`, two
//! independently wrapping pointers). It keeps glibc's state type
//! (`int32_t`), `uint32_t` sum and pointer structure; the `int32_t` seeding
//! variable `word` is held in an `i64` with its range asserted at every
//! store, which gives every operation its C value. It was not derived from
//! random.rs, and `oracle_matches_published_streams` grounds it against
//! glibc's published `rand()` stream for seed 1 and the reference-platform
//! streams recorded in random.rs's unit tests.
//!
//! What is proved, on the production code:
//!
//! - `next_refines_glibc_random_r`: for every state with `front < 31` and the
//!   oracle state related to it (same words, `fptr = front`,
//!   `rptr = (front + 28) % 31`), one `next()` returns the oracle's result,
//!   produces the oracle's state and re-establishes the relation; the result
//!   is in `[0, 2^31)`; no overflow or out-of-bounds access. By induction,
//!   from any related state every later draw agrees with glibc.
//! - `seeding_refines_glibc_at_edge_seeds` (`check_seeding`): for the seeds
//!   0, 1, 2, 42, 127773, `2^31 - 2`, `2^31 - 1`, `2^31`, `2^31 + 1` and
//!   `u32::MAX`, `seeded(seed)` is related to glibc `srandom_r(seed)` (all 31
//!   words bit-for-bit after the recurrence and the 310 discarded draws), the
//!   next three draws agree, the state has an odd word, and the production
//!   recurrence neither overflows nor reaches its `expect` panic; `seeded(0)`
//!   and `Default` are exactly `seeded(1)` (glibc's documented replacement
//!   of seed 0).
//! - `oracle_matches_published_streams`: the oracle reproduces glibc's
//!   published `rand()` outputs for seed 1 (1804289383, 846930886,
//!   1681692777) and the reference-platform values for seeds 42, `u32::MAX`
//!   and `2^31`.
//! - Inductive invariants of `next` on every in-range state:
//!   `next_preserves_odd_word` (some word odd: the low bits form a GF(2)
//!   shift register) and `next_preserves_nonzero_state`.
//! - `validate_snapshot_exact` (only with `--features serde`, where the
//!   function exists): for every `front: usize` and every 31 words,
//!   `validate_snapshot` accepts iff `front < 31` and some word is non-zero
//!   (an independent predicate); every accepted state draws without
//!   panicking and stays accepted. It therefore accepts every state reachable
//!   from a seed: seeding stores `seed.max(1)` in word 0 before the discarded
//!   draws (random.rs:21-23, by inspection) and `next` preserves "not all
//!   zero". `validate_snapshot_accepts_unreachable_state`: it also accepts
//!   `[2, 0, ..., 0]` with `front = 3`, which has no odd word and so is not
//!   reachable from the checked seeds; the check is a structural one (safe to
//!   draw from, never the all-zero stream), not a reachability check, and it
//!   claims no more (it has no doc comment).
//! - `next_rejects_out_of_range_front` (`should_panic`): `next()` on an
//!   unvalidated state with `front >= 31` panics (bounds or overflow check)
//!   rather than reading out of bounds; its final cover must be reported
//!   UNSATISFIABLE (no such state draws normally).
//!
//! Bounds: the seeding loops are fully unrolled (30 recurrence steps, 310
//! discarded draws); the `next` harnesses are single steps on fully symbolic
//! states.
//!
//! Gaps: seeding is checked only for the listed seeds. With a symbolic seed
//! every formulation tried exceeded the 20-minute budget: the direct
//! comparison (solver runs of 150-330 s each, several needed because of
//! Kani's assertion-reachability checks; timed out at 1200 s with kissat and
//! with cadical), a production-only odd-word check (timed out at 1200 s), a
//! 16-seed window (killed after 4 solver runs of 60-135 s), and undoing the
//! 310 draws to compare with glibc's seeded table (killed after two runs and
//! 10 minutes). The arithmetic safety of the recurrence for every seed is
//! therefore not proved here. The oracle is a transcription of glibc's
//! algorithm, not glibc itself. The `seed` builtin's `i64 -> u32`
//! conversion (environment.rs) is not covered.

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

/// Transcription of glibc `__srandom_r` for `TYPE_3`: the seeded table and
/// pointers (`glibc_seed_table`), then the discarded draws.
fn glibc_srandom_r(seed: u32) -> GlibcRandomData {
    let mut buf = glibc_seed_table(seed);
    // `kc *= 10; while (--kc >= 0) __random_r (buf, &discard);`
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

/// glibc `kc * 10` with `kc = rand_deg`: the number of discarded draws.
#[allow(clippy::cast_possible_wrap)]
const DISCARDS: i64 = (DEG as i64) * 10;

/// The part of glibc `__srandom_r` before the discarded draws: the seeded
/// table, `fptr = &state[rand_sep]`, `rptr = &state[0]`.
#[allow(clippy::cast_possible_wrap, clippy::cast_possible_truncation)]
fn glibc_seed_table(seed: u32) -> GlibcRandomData {
    // "We must make sure the seed is not 0. Take arbitrarily 1 in this case."
    let seed = if seed == 0 { 1 } else { seed };
    let mut state = [0i32; DEG];
    // `state[0] = seed;` (`unsigned int` into `int32_t`, GCC: modulo 2^32).
    state[0] = seed as i32;
    // `int32_t word = seed;` The `int32_t` value is held in an `i64` and its
    // range is asserted wherever C stores into it, so every operation below
    // has the value it has in C (`word / 127773` and `word % 127773` are the
    // truncated quotient and remainder whatever the operand width; the
    // `long int` to `int32_t` store is lossless once the range holds).
    let in_i32 = |x: i64| x >= i64::from(i32::MIN) && x <= i64::from(i32::MAX);
    let mut word: i64 = i64::from(seed as i32);
    let mut i = 1;
    while i < DEG {
        // `long int hi = word / 127773; long int lo = word % 127773;`
        // (C division truncates toward zero, as Rust's does).
        let hi: i64 = word / 127_773;
        let lo: i64 = word % 127_773;
        // `word = 16807 * lo - 2836 * hi;` computed in `long int`, stored in
        // `int32_t`. glibc's comment: this "avoids overflowing 31 bits".
        word = 16_807 * lo - 2_836 * hi;
        assert!(in_i32(word));
        // `if (word < 0) word += 2147483647;` (in `int32_t`).
        if word < 0 {
            word += 2_147_483_647;
        }
        assert!(in_i32(word));
        // `*++dst = word;`
        state[i] = word as i32;
        i += 1;
    }
    GlibcRandomData {
        state,
        fptr: SEP,
        rptr: 0,
    }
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

/// Seeding checks for one seed: `seeded(seed)` is related to glibc
/// `srandom_r(seed)` (so the 30 recurrence words and the 310 discarded draws
/// agree), the next three draws agree, and the seeded state has an odd word
/// (the base case of the reachable-state invariant). Kani's default checks
/// cover the production recurrence's arithmetic and its `expect`.
fn check_seeding(seed: u32) {
    let mut prod = RandomState::seeded(seed);
    let mut glibc = glibc_srandom_r(seed);
    assert!(related(&prod, &glibc));
    assert!(prod.front < 31);
    assert!(spec_some_odd(&prod.words));
    let mut k = 0;
    while k < 3 {
        let p = prod.next();
        let g = glibc_random_r(&mut glibc);
        assert_eq!(p, i64::from(g));
        k += 1;
    }
    assert!(related(&prod, &glibc));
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
    kani::cover!(
        state.words.iter().filter(|w| *w & 1 == 1).count() == 1,
        "one odd word left"
    );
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
    kani::cover!(
        state.words.iter().filter(|w| **w != 0).count() == 1,
        "one non-zero word left"
    );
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
    // Must be reported UNSATISFIABLE: no out-of-range state draws without
    // panicking (`should_panic` alone only shows that some input panics).
    kani::cover!(true, "next returned on an out-of-range front");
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
    kani::cover!(
        front < 31 && !spec_some_nonzero(&words),
        "rejected: all zero"
    );
}

/// `validate_snapshot` is weaker than reachability: it accepts a state with
/// no odd word, which the seeding windows and `next_preserves_odd_word`
/// show is unreachable (from the seeds checked).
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
