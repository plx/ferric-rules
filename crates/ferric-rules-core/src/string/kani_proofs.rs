//! Kani proof harnesses for `string` (`FerricString`).
//!
//! What is proved, on the production code (bounds in brackets; "either
//! representation" means the raw `Ascii` variant over arbitrary bytes, which
//! is public, or the `Utf8` variant when the bytes are valid UTF-8):
//!
//! - `eq_and_cmp_match_byte_spec`: `==`/`!=` is exact byte equality and
//!   `cmp`/`partial_cmp`/`<`/`<=`/`>`/`>=` is lexicographic byte order, both
//!   compared with independent specifications written from the definitions;
//!   `Eq` and `Ord` are consistent; `as_bytes`/`len`/`is_empty` are exact
//!   [all pairs of byte strings of length <= 3, either representation].
//! - `new_accepts_exactly_per_encoding_{ascii,utf8,mixed}` (one harness per
//!   mode): `FerricString::new` accepts iff the
//!   mode is not `Ascii` or every byte is < 0x80, picks the `Ascii` variant
//!   exactly in `Ascii` mode, stores the input byte-exactly (checked through
//!   `as_bytes`, `len`, `is_empty`, and for the `Utf8` variant also
//!   `as_str`, `AsRef<str>`, `Borrow<str>`), and otherwise returns
//!   `NonAsciiString(input)` [every `&str` of <= 3 bytes in `Ascii` mode,
//!   <= 4 bytes in the other two modes]. `as_str` etc. on the `Ascii`
//!   variant: `ascii_variant_as_str_is_exact_on_utf8_content`.
//! - `cmp_is_a_total_order`: reflexive, antisymmetric, transitive [triples,
//!   length <= 2, either representation].
//! - `utf8_byte_order_is_scalar_value_order`: the doc claim that byte order
//!   on UTF-8 content equals Unicode scalar-value order, per scalar [every
//!   pair of `char`s, built in `Utf8` mode].
//! - `borrow_str_eq_agrees_with_owned`: the `Eq` part of the `Borrow<str>`
//!   contract holds [`Utf8`-mode strings of 2 bytes]; see the harness doc
//!   for why the `Ord` part is only implied.
//! - `ascii_variant_as_str_is_exact_on_utf8_content` /
//!   `ascii_variant_as_str_panics_on_invalid_utf8`: `as_str` on the raw
//!   `Ascii` variant returns the content exactly iff it is valid UTF-8 and
//!   panics otherwise (values from `new` are never in the panicking case)
//!   [content of exactly 2 bytes]. The `should_panic` harness ends with a
//!   cover after the call that must be reported UNREACHABLE: Kani's
//!   `should_panic` alone only shows that *some* input panics.
//!
//! Hashing (`impl Hash`, which must hash exactly like the borrowed `str`):
//!
//! - `borrow_str_hash_agrees_with_owned_utf8_{0_chars,1_char,2_chars,
//!   3_chars}`, `..._mixed_2_chars`: the `Hash` part of the `Borrow<str>`
//!   contract, `hash(x) == hash(x.borrow())`, for the `Utf8` variant as `new`
//!   builds it in `Utf8` (and `AsciiSymbolsUtf8Strings`) mode, and both equal
//!   the hash of the source `&str` [every string of 0, 1, 2, 3 `char`s, i.e.
//!   any scalar values, up to 12 bytes; 2 `char`s in the mixed mode].
//! - `ascii_variant_hash_input_is_exact_len{0..=12}` (one harness per
//!   length): the exact hash input of the `Ascii` variant over arbitrary
//!   content. Content that is well-formed UTF-8 (per an independent oracle
//!   written from Unicode Table 3-7) hashes exactly like the `&str` with
//!   that content, which is what `x.borrow()` returns: the `Borrow<str>`
//!   hash contract for the `Ascii` variant, for content per its ASCII-only
//!   invariant and also for any other valid UTF-8 content. Other content
//!   (only a hand-built value that breaks the invariant) hashes exactly like
//!   the byte slice `[u8]`, as documented on the impl. This also shows that
//!   `from_utf8` inside `hash` accepts exactly the oracle's well-formed
//!   sequences [every content of exactly 0, 1, ..., 12 bytes].
//! - `hash_input_is_exactly_byte_content_*`: two `FerricString`s feed
//!   identical `Hasher` call sequences iff their contents are equal (checked
//!   against `==` and against an independent byte-equality spec on the
//!   harness's own source bytes): `a == b` implies equal hashes for every
//!   deterministic hasher, across representations, and unequal contents
//!   never share a hash input [raw `Ascii` x raw `Ascii`: every pair of
//!   lengths <= 2; raw `Ascii` of N bytes x `Utf8` of K chars, (N, K) in
//!   {(0,0), (0,1), (1,1), (2,1), (2,2), (3,1), (3,2), (4,1), (4,2)};
//!   `Utf8` x `Utf8` of (K1, K2) chars in {(0,1), (1,1), (1,2), (2,2)}].
//!
//! The `Borrow<str>` hash harnesses found a defect, since fixed:
//! `FerricString` used to hash as `[u8]` (`write_usize(len)`, then
//! `write(bytes)`) while `str` hashes via `write_str` (`write(bytes)`, then
//! `write_u8(0xff)`), so a lookup by `&str` missed present keys.
//!
//! Hashing is observed with `RecordingHasher`, which logs every stable
//! `Hasher` method call with its argument; equal logs imply equal hashes for
//! any deterministic hasher whose unstable `write_length_prefix`/`write_str`
//! are the default delegations (through which they reach the recorder).
//! Nothing here is about collisions of real hash functions, only about
//! identical hash inputs.
//!
//! Gaps: `Display` (the formatting machinery) and serde are not checked;
//! lengths are bounded as stated. Wherever `as_str` or `hash` validates heap
//! content of the `Ascii` variant, the content length is concrete: with a
//! symbolic length those harnesses exceeded the solver's memory (7 GB), and
//! so did validating the same symbolic bytes three times (2 bytes: a `&str`
//! validated on the stack, then `hash` and `borrow` on the heap copy).
//! `new` in `Ascii` mode is not run in the same harness as `hash`: a harness
//! that obtains the `&str` (one validation), runs `new` in `Ascii` mode (its
//! `is_ascii` check takes an SSE2 path) and hashes the result (a second
//! validation) exceeded the solver's memory even for 1 byte, and so did one
//! that builds the 1-byte input from a symbolic `char` (no validation)
//! instead. Its result is exactly the `Ascii` variant over the input
//! (`new_accepts_exactly_per_encoding_ascii`), whose hashing the
//! `ascii_variant_hash_input_is_exact_*` harnesses cover, so the
//! `Borrow<str>` hash contract for `Ascii`-mode values follows by
//! composition for inputs of <= 3 bytes. A 16-byte
//! `ascii_variant_hash_input_is_exact` (the first length at which
//! `from_utf8`'s word-at-a-time ASCII loop runs) exceeded the solver's
//! memory after 18 minutes, so that loop of the validation in `hash` is not
//! covered. The `Utf8` `Borrow<str>` harness for 4 `char`s (up to 16 bytes)
//! exceeded the solver's memory (propositional reduction, about 90 s).
//! Pairs are bounded more tightly than single values (two hashed
//! values per harness). Multi-`char` scalar order exceeded
//! the solver's memory as well. Unbounded proofs of the equality/order
//! algorithm and of the scalar-order theorem, on a model, are in
//! verification/verus/ferric_string_order.rs.

use super::*;
use std::borrow::Borrow;
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

/// Maximum byte length of the symbolic strings in the pairwise harnesses.
const MAX: usize = 3;

/// A symbolic byte string: `N` symbolic bytes and a symbolic length `<= N`.
fn any_bytes<const N: usize>() -> ([u8; N], usize) {
    let bytes: [u8; N] = kani::any();
    let len: usize = kani::any_where(|&l: &usize| l <= N);
    (bytes, len)
}

/// Independent specification of lexicographic order, written from the
/// definition: scan for the first position where the sequences differ and
/// compare there; if one sequence runs out first it is the smaller one.
fn spec_lex_cmp<T: Ord>(a: &[T], b: &[T]) -> Ordering {
    let mut i = 0;
    loop {
        match (i < a.len(), i < b.len()) {
            (false, false) => return Ordering::Equal,
            (false, true) => return Ordering::Less,
            (true, false) => return Ordering::Greater,
            (true, true) => {
                if a[i] < b[i] {
                    return Ordering::Less;
                }
                if b[i] < a[i] {
                    return Ordering::Greater;
                }
                i += 1;
            }
        }
    }
}

/// Independent specification of exact byte equality.
fn spec_bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Independent ASCII predicate: every byte is below 0x80.
fn spec_all_ascii(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] >= 0x80 {
            return false;
        }
        i += 1;
    }
    true
}

/// Independent UTF-8 well-formedness oracle, written from Table 3-7
/// ("Well-Formed UTF-8 Byte Sequences") of the Unicode Standard: the bytes
/// split into sequences, each a byte 00..7F, or a lead byte followed by the
/// listed number of continuation bytes, the first of which is restricted
/// (no overlong forms, no surrogates, nothing above U+10FFFF).
fn spec_utf8_valid(bytes: &[u8]) -> bool {
    let mut i = 0;
    while i < bytes.len() {
        // (sequence length, allowed range of the second byte)
        let (n, lo, hi): (usize, u8, u8) = match bytes[i] {
            0x00..=0x7F => (1, 0, 0),
            0xC2..=0xDF => (2, 0x80, 0xBF),
            0xE0 => (3, 0xA0, 0xBF),
            0xE1..=0xEC | 0xEE..=0xEF => (3, 0x80, 0xBF),
            0xED => (3, 0x80, 0x9F),
            0xF0 => (4, 0x90, 0xBF),
            0xF1..=0xF3 => (4, 0x80, 0xBF),
            0xF4 => (4, 0x80, 0x8F),
            _ => return false,
        };
        let mut k = 1;
        while k < n {
            if i + k >= bytes.len() {
                return false;
            }
            let (l, h) = if k == 1 { (lo, hi) } else { (0x80, 0xBF) };
            if bytes[i + k] < l || bytes[i + k] > h {
                return false;
            }
            k += 1;
        }
        i += n;
    }
    true
}

/// Any `FerricString` whose content is exactly `bytes`, in either
/// representation: the `Ascii` variant over the raw bytes (the variant is
/// public, so this includes values that violate the documented ASCII-only
/// invariant), or the `Utf8` variant when the bytes are valid UTF-8.
fn any_ferric_string(bytes: &[u8]) -> FerricString {
    if kani::any() {
        FerricString::Ascii(bytes.into())
    } else {
        match std::str::from_utf8(bytes) {
            Ok(s) => FerricString::Utf8(s.into()),
            Err(_) => FerricString::Ascii(bytes.into()),
        }
    }
}

/// Number of `Hasher` calls a `RecordingHasher` can record.
const LOG_CAP: usize = 8;
/// Longest byte slice a single recorded `write` call may carry.
const WRITE_CAP: usize = 16;

/// A `Hasher` that records every call made to it, so two values with equal
/// recordings produce equal hashes under every deterministic `Hasher` that
/// implements the stable `Hasher` methods.
///
/// Each call becomes one `u128` entry in a fixed array: the method tag in the
/// top byte and the argument below it. A `write` entry has tag 0 and carries
/// the slice length (bits 64..) and the first eight bytes (bits 0..64,
/// zero-padded); a slice of more than eight bytes is followed by one entry
/// with tag `0xff` carrying bytes 8..16. The 128-bit methods record the low
/// 64 bits under their tag, followed by a `0xff` entry with the high 64
/// bits. Slices longer than `WRITE_CAP` and logs longer than `LOG_CAP` fail
/// an assertion, so a harness can never pass by truncating a log. Entry
/// kinds are told apart by the top byte (0 for `write`, 1..=12 for the
/// integer methods, `0xff` for a continuation), and the tag and recorded
/// length fix the number of continuation entries and the padding, so the
/// encoding is injective: equal logs mean equal call sequences. Every
/// stable `Hasher` method is overridden; the unstable `write_str` and
/// `write_length_prefix` reach the recorder through their default
/// delegations (`write` then `write_u8(0xff)`; `write_usize`).
///
/// The recorder is loop-free (fixed array, unrolled packing and comparison)
/// and allocates nothing, so it adds nothing to the harnesses' unwinding
/// bounds or heap.
#[derive(Default, Debug)]
struct RecordingHasher {
    calls: [u128; LOG_CAP],
    len: usize,
}

/// Entries past `len` are never written and stay zero, so equal lengths and
/// equal arrays mean equal logs (written out to stay loop-free).
impl PartialEq for RecordingHasher {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&self.calls, &other.calls);
        self.len == other.len
            && a[0] == b[0]
            && a[1] == b[1]
            && a[2] == b[2]
            && a[3] == b[3]
            && a[4] == b[4]
            && a[5] == b[5]
            && a[6] == b[6]
            && a[7] == b[7]
    }
}

impl RecordingHasher {
    fn push(&mut self, entry: u128) {
        assert!(self.len < LOG_CAP, "RecordingHasher: log capacity exceeded");
        self.calls[self.len] = entry;
        self.len += 1;
    }

    fn record(&mut self, tag: u8, value: u64) {
        self.push((u128::from(tag) << 120) | u128::from(value));
    }

    fn record_wide(&mut self, tag: u8, value: u128) {
        self.push((u128::from(tag) << 120) | (value & u128::from(u64::MAX)));
        self.push((0xff << 120) | (value >> 64));
    }
}

/// Byte `i` of `bytes`, or 0 past the end.
fn byte_at(bytes: &[u8], i: usize) -> u128 {
    if i < bytes.len() {
        u128::from(bytes[i])
    } else {
        0
    }
}

/// Bytes `start..start + 8` of `bytes`, little-endian, zero-padded.
fn chunk_at(bytes: &[u8], start: usize) -> u128 {
    byte_at(bytes, start)
        | (byte_at(bytes, start + 1) << 8)
        | (byte_at(bytes, start + 2) << 16)
        | (byte_at(bytes, start + 3) << 24)
        | (byte_at(bytes, start + 4) << 32)
        | (byte_at(bytes, start + 5) << 40)
        | (byte_at(bytes, start + 6) << 48)
        | (byte_at(bytes, start + 7) << 56)
}

#[allow(clippy::cast_sign_loss)]
impl Hasher for RecordingHasher {
    fn finish(&self) -> u64 {
        0
    }
    fn write(&mut self, bytes: &[u8]) {
        assert!(
            bytes.len() <= WRITE_CAP,
            "RecordingHasher: write longer than WRITE_CAP"
        );
        self.push(((bytes.len() as u128) << 64) | chunk_at(bytes, 0));
        if bytes.len() > 8 {
            self.push((0xff << 120) | chunk_at(bytes, 8));
        }
    }
    fn write_u8(&mut self, i: u8) {
        self.record(1, u64::from(i));
    }
    fn write_u16(&mut self, i: u16) {
        self.record(2, u64::from(i));
    }
    fn write_u32(&mut self, i: u32) {
        self.record(3, u64::from(i));
    }
    fn write_u64(&mut self, i: u64) {
        self.record(4, i);
    }
    fn write_usize(&mut self, i: usize) {
        self.record(5, i as u64);
    }
    fn write_i8(&mut self, i: i8) {
        self.record(6, i as u64);
    }
    fn write_i16(&mut self, i: i16) {
        self.record(7, i as u64);
    }
    fn write_i32(&mut self, i: i32) {
        self.record(8, i as u64);
    }
    fn write_i64(&mut self, i: i64) {
        self.record(9, i as u64);
    }
    fn write_isize(&mut self, i: isize) {
        self.record(10, i as u64);
    }
    fn write_u128(&mut self, i: u128) {
        self.record_wide(11, i);
    }
    fn write_i128(&mut self, i: i128) {
        self.record_wide(12, i as u128);
    }
}

fn hash_record<T: Hash + ?Sized>(value: &T) -> RecordingHasher {
    let mut hasher = RecordingHasher::default();
    value.hash(&mut hasher);
    hasher
}

/// `==` on `FerricString` is exact byte equality and `cmp` is lexicographic
/// byte order, for every pair of byte strings of length <= `MAX` and every
/// representation; `partial_cmp`, `<`, `<=`, `>`, `>=` agree with `cmp`.
#[kani::proof]
#[kani::unwind(5)]
fn eq_and_cmp_match_byte_spec() {
    let (abuf, alen) = any_bytes::<MAX>();
    let (bbuf, blen) = any_bytes::<MAX>();
    let (a, b) = (&abuf[..alen], &bbuf[..blen]);
    let fa = any_ferric_string(a);
    let fb = any_ferric_string(b);

    let spec_eq = spec_bytes_eq(a, b);
    let spec_ord = spec_lex_cmp(a, b);

    assert_eq!(fa == fb, spec_eq);
    assert_eq!(fa != fb, !spec_eq);
    assert_eq!(fa.cmp(&fb), spec_ord);
    assert_eq!(fa.partial_cmp(&fb), Some(spec_ord));
    assert_eq!(fa < fb, spec_ord == Ordering::Less);
    assert_eq!(fa <= fb, spec_ord != Ordering::Greater);
    assert_eq!(fa > fb, spec_ord == Ordering::Greater);
    assert_eq!(fa >= fb, spec_ord != Ordering::Less);
    // Eq and Ord are consistent.
    assert_eq!(fa == fb, fa.cmp(&fb) == Ordering::Equal);
    // Accessors expose exactly the stored bytes.
    assert_eq!(fa.as_bytes(), a);
    assert_eq!(fa.len(), alen);
    assert_eq!(fa.is_empty(), alen == 0);

    kani::cover!(matches!(fa, FerricString::Ascii(_)) && matches!(fb, FerricString::Utf8(_)));
    kani::cover!(spec_eq && alen == MAX);
    kani::cover!(spec_ord == Ordering::Less && alen > blen);
    kani::cover!(spec_ord == Ordering::Greater && alen < blen);
    kani::cover!(spec_ord == Ordering::Less && alen < blen && alen > 0);
    kani::cover!(!spec_eq && alen == blen && alen == MAX);
}

/// Checks `FerricString::new(s, encoding)` against the documented rules for
/// every `&str` of byte length <= `N`: `Ascii` accepts iff every byte is
/// < 0x80 and stores the `Ascii` variant; `Utf8` and
/// `AsciiSymbolsUtf8Strings` accept every `&str` and store the `Utf8`
/// variant. Accepted values expose exactly the input through every accessor
/// (and `as_str` does not panic); a rejection carries the input. Returns
/// (input length, input is ASCII) for the harnesses' cover statements.
fn check_new<const N: usize>(encoding: StringEncoding) -> (usize, bool) {
    let (buf, len) = any_bytes::<N>();
    check_new_on(&buf[..len], encoding)
}

/// `check_new` on the given (symbolic) bytes.
fn check_new_on(bytes: &[u8], encoding: StringEncoding) -> (usize, bool) {
    let len = bytes.len();
    let parsed = std::str::from_utf8(bytes);
    kani::assume(parsed.is_ok());
    let s = parsed.unwrap();
    let ascii = spec_all_ascii(bytes);

    match (encoding, FerricString::new(s, encoding)) {
        (StringEncoding::Ascii, Ok(value)) => {
            assert!(ascii);
            assert!(matches!(value, FerricString::Ascii(_)));
            // `as_str`/`AsRef`/`Borrow` on the `Ascii` variant are checked in
            // `ascii_variant_as_str_is_exact_on_utf8_content` (validating
            // heap content here exceeded the solver's memory).
            assert_eq!(value.as_bytes(), s.as_bytes());
            assert_eq!(value.len(), s.len());
            assert_eq!(value.is_empty(), s.is_empty());
        }
        (StringEncoding::Ascii, Err(err)) => {
            assert!(!ascii);
            assert_eq!(err, EncodingError::NonAsciiString(s.to_string()));
        }
        (StringEncoding::Utf8 | StringEncoding::AsciiSymbolsUtf8Strings, Ok(value)) => {
            assert!(matches!(value, FerricString::Utf8(_)));
            check_content(&value, s);
        }
        (StringEncoding::Utf8 | StringEncoding::AsciiSymbolsUtf8Strings, Err(_)) => {
            panic!("UTF-8 string modes must accept every &str");
        }
    }
    (len, ascii)
}

/// `FerricString::new` in `Ascii` mode (see `check_new`), byte length <= 3.
#[kani::proof]
#[kani::unwind(5)]
fn new_accepts_exactly_per_encoding_ascii() {
    let (len, ascii) = check_new::<3>(StringEncoding::Ascii);
    kani::cover!(ascii && len == 3);
    kani::cover!(!ascii && len == 3);
    kani::cover!(!ascii && len == 2);
    kani::cover!(len == 0);
}

/// `FerricString::new` in `Utf8` mode (see `check_new`), byte length <= 4.
#[kani::proof]
#[kani::unwind(6)]
fn new_accepts_exactly_per_encoding_utf8() {
    let (len, ascii) = check_new::<4>(StringEncoding::Utf8);
    kani::cover!(!ascii && len == 3);
    kani::cover!(ascii && len == 4);
}

/// `FerricString::new` in `AsciiSymbolsUtf8Strings` mode (see `check_new`),
/// byte length <= 4.
#[kani::proof]
#[kani::unwind(6)]
fn new_accepts_exactly_per_encoding_mixed() {
    let (len, ascii) = check_new::<4>(StringEncoding::AsciiSymbolsUtf8Strings);
    kani::cover!(!ascii && len == 4);
    kani::cover!(ascii && len == 1);
}

fn check_content(value: &FerricString, s: &str) {
    assert_eq!(value.as_bytes(), s.as_bytes());
    assert_eq!(value.as_str(), s);
    let as_ref: &str = value.as_ref();
    assert_eq!(as_ref, s);
    let borrowed: &str = Borrow::borrow(value);
    assert_eq!(borrowed, s);
    assert_eq!(value.len(), s.len());
    assert_eq!(value.is_empty(), s.is_empty());
}

// ---------------------------------------------------------------------------
// Hashing
//
// `hash` runs UTF-8 validation on `Ascii` content, which is expensive for
// CBMC. The harnesses below are shaped around three measured facts: a
// value's variant must be a constant for CBMC (otherwise it explores the
// validating `Ascii` arm of `hash` for `Utf8` values too); every validated
// content must have a constant length; and the same symbolic bytes may be
// validated at most twice per harness. So `Utf8` values are built from
// symbolic `char`s with `String::push` (which encodes and never validates;
// their byte length may stay symbolic, since nothing validates it), raw
// `Ascii` values from arrays of arbitrary bytes, and each harness fixes the
// shape (variant, length or number of `char`s) of every value it hashes.
// ---------------------------------------------------------------------------

/// `K` arbitrary `char`s and the `String` they spell, built with
/// `String::push` (no UTF-8 validation). Every valid UTF-8 string of `K`
/// scalar values is reachable; its byte length is symbolic, `K..=4 * K`.
fn any_chars_string<const K: usize>() -> ([char; K], String) {
    let chars: [char; K] = kani::any();
    let mut text = String::with_capacity(4 * K);
    let mut i = 0;
    while i < K {
        text.push(chars[i]);
        i += 1;
    }
    (chars, text)
}

/// A `Utf8` value from `new` in `encoding` mode (`Utf8` or
/// `AsciiSymbolsUtf8Strings`) with the content of `any_chars_string`.
/// Callers pass a constant mode: with a symbolic mode CBMC also explores the
/// `Ascii` arm of `new` and, through the variant it would build, the
/// validation in `hash`; that harness exceeded the solver's memory for a
/// single `char`.
fn utf8_from_chars<const K: usize>(encoding: StringEncoding) -> ([char; K], String, FerricString) {
    let (chars, text) = any_chars_string::<K>();
    let value = FerricString::new(&text, encoding).unwrap();
    assert!(matches!(value, FerricString::Utf8(_)));
    (chars, text, value)
}

/// The raw `Ascii` variant over `N` arbitrary bytes (the variant is public,
/// so this includes content that breaks its ASCII-only invariant, valid or
/// not as UTF-8).
fn raw_ascii<const N: usize>() -> ([u8; N], FerricString) {
    let buf: [u8; N] = kani::any();
    let value = FerricString::Ascii(buf.as_slice().into());
    (buf, value)
}

/// The `Borrow<str>` contract requires `hash(x) == hash(x.borrow())`, so a
/// `HashSet<FerricString>`/`HashMap<FerricString, _>` can be queried with a
/// `&str`. For the `Utf8` variant, built by `new` in `encoding` mode from
/// any `K` chars: `x` feeds exactly the same `Hasher` calls as `x.borrow()`
/// and as the source `&str`.
fn check_borrow_hash_utf8<const K: usize>(encoding: StringEncoding) -> [char; K] {
    let (chars, text, owned) = utf8_from_chars::<K>(encoding);
    let record = hash_record(&owned);
    let borrowed: &str = Borrow::borrow(&owned);
    assert!(record == hash_record(borrowed));
    assert!(record == hash_record(text.as_str()));
    chars
}

/// `check_borrow_hash_utf8` for the empty string.
#[kani::proof]
#[kani::unwind(2)]
fn borrow_str_hash_agrees_with_owned_utf8_0_chars() {
    check_borrow_hash_utf8::<0>(StringEncoding::Utf8);
}

/// `check_borrow_hash_utf8` for every one-`char` string (1 to 4 bytes).
#[kani::proof]
#[kani::unwind(3)]
fn borrow_str_hash_agrees_with_owned_utf8_1_char() {
    let [c] = check_borrow_hash_utf8::<1>(StringEncoding::Utf8);
    kani::cover!(c.len_utf8() == 1);
    kani::cover!(c.len_utf8() == 2);
    kani::cover!(c.len_utf8() == 3);
    kani::cover!(c.len_utf8() == 4);
}

/// `check_borrow_hash_utf8` for every two-`char` string (2 to 8 bytes).
#[kani::proof]
#[kani::unwind(3)]
fn borrow_str_hash_agrees_with_owned_utf8_2_chars() {
    let [c, d] = check_borrow_hash_utf8::<2>(StringEncoding::Utf8);
    kani::cover!(c.len_utf8() == 4 && d.len_utf8() == 4);
    kani::cover!(c.len_utf8() == 1 && d.len_utf8() == 3);
    kani::cover!(c.len_utf8() == 2 && d.len_utf8() == 1);
}

/// `check_borrow_hash_utf8` for every three-`char` string (3 to 12 bytes,
/// so the recorded `write` spans two entries).
#[kani::proof]
#[kani::unwind(4)]
fn borrow_str_hash_agrees_with_owned_utf8_3_chars() {
    let [c, d, e] = check_borrow_hash_utf8::<3>(StringEncoding::Utf8);
    kani::cover!(c.len_utf8() == 4 && d.len_utf8() == 4 && e.len_utf8() == 4);
    kani::cover!(c.len_utf8() == 1 && d.len_utf8() == 2 && e.len_utf8() == 3);
}

/// `check_borrow_hash_utf8` in `AsciiSymbolsUtf8Strings` mode, for every
/// two-`char` string.
#[kani::proof]
#[kani::unwind(3)]
fn borrow_str_hash_agrees_with_owned_mixed_2_chars() {
    let [c, d] = check_borrow_hash_utf8::<2>(StringEncoding::AsciiSymbolsUtf8Strings);
    kani::cover!(c.len_utf8() == 3 && d.len_utf8() == 4);
    kani::cover!(c.len_utf8() == 1 && d.len_utf8() == 1);
}

/// The exact hash input of the `Ascii` variant over arbitrary content of `N`
/// bytes. When the content is well-formed UTF-8 (per the independent oracle
/// `spec_utf8_valid`) `x` hashes exactly like the `&str` with that content,
/// and `x.borrow()` is that `&str`: this is the `Borrow<str>` hash contract,
/// for content per the variant's ASCII-only invariant (as `new` stores it in
/// `Ascii` mode) and also for non-ASCII content. Otherwise (content that
/// breaks the invariant and is not UTF-8, so there is no `&str` to borrow
/// and `borrow` would panic) `x` hashes exactly like the byte slice `[u8]`,
/// as documented on the impl. Returns the content and its validity for the
/// harnesses' cover statements.
fn check_ascii_variant_hash<const N: usize>() -> ([u8; N], bool) {
    let (buf, raw) = raw_ascii::<N>();
    let record = hash_record(&raw);
    let valid = spec_utf8_valid(&buf);
    if valid {
        let borrowed: &str = Borrow::borrow(&raw);
        assert!(spec_bytes_eq(borrowed.as_bytes(), &buf));
        assert!(record == hash_record(borrowed));
    } else {
        assert!(record == hash_record(buf.as_slice()));
    }
    (buf, valid)
}

/// `check_ascii_variant_hash` for the empty content.
#[kani::proof]
#[kani::unwind(2)]
fn ascii_variant_hash_input_is_exact_len0() {
    let (_, valid) = check_ascii_variant_hash::<0>();
    assert!(valid);
}

/// `check_ascii_variant_hash` for every one-byte content.
#[kani::proof]
#[kani::unwind(3)]
fn ascii_variant_hash_input_is_exact_len1() {
    let (b, valid) = check_ascii_variant_hash::<1>();
    kani::cover!(valid && b[0] == 0x7F);
    kani::cover!(!valid && b[0] == 0x80);
    kani::cover!(!valid && b[0] == 0xC2);
}

/// `check_ascii_variant_hash` for every two-byte content.
#[kani::proof]
#[kani::unwind(4)]
fn ascii_variant_hash_input_is_exact_len2() {
    let (b, valid) = check_ascii_variant_hash::<2>();
    kani::cover!(valid && spec_all_ascii(&b));
    kani::cover!(valid && b[0] >= 0xC2);
    kani::cover!(!valid && b[0] < 0x80);
    kani::cover!(!valid && b[0] >= 0xC2);
}

/// `check_ascii_variant_hash` for every three-byte content.
#[kani::proof]
#[kani::unwind(5)]
fn ascii_variant_hash_input_is_exact_len3() {
    let (b, valid) = check_ascii_variant_hash::<3>();
    kani::cover!(valid && spec_all_ascii(&b));
    kani::cover!(valid && b[0] == 0xE0);
    kani::cover!(valid && b[0] < 0x80 && b[1] >= 0xC2);
    kani::cover!(!valid && b[0] == 0xED && b[1] >= 0xA0);
}

/// `check_ascii_variant_hash` for every four-byte content.
#[kani::proof]
#[kani::unwind(6)]
fn ascii_variant_hash_input_is_exact_len4() {
    let (b, valid) = check_ascii_variant_hash::<4>();
    kani::cover!(valid && spec_all_ascii(&b));
    kani::cover!(valid && b[0] == 0xF4);
    kani::cover!(!valid && b[0] == 0xF4 && b[1] >= 0x90);
}

/// `check_ascii_variant_hash` for longer contents, one harness per length
/// (`n >= 5`). Covers: all-ASCII content; valid content that starts with a
/// four-byte sequence; valid content that ends with U+10FFFF (F4 8F BF BF);
/// content whose only defect is its last byte.
macro_rules! ascii_variant_hash_harnesses {
    ($($name:ident: $n:literal, unwind $u:literal;)*) => {$(
        /// `check_ascii_variant_hash` for every content of this length.
        #[kani::proof]
        #[kani::unwind($u)]
        fn $name() {
            let (b, valid) = check_ascii_variant_hash::<$n>();
            kani::cover!(valid && spec_all_ascii(&b));
            kani::cover!(valid && b[0] == 0xF0);
            kani::cover!(valid && b[$n - 4] == 0xF4 && b[$n - 3] == 0x8F);
            kani::cover!(!valid && spec_all_ascii(&b[..$n - 1]));
        }
    )*};
}

ascii_variant_hash_harnesses! {
    ascii_variant_hash_input_is_exact_len5: 5, unwind 7;
    ascii_variant_hash_input_is_exact_len6: 6, unwind 8;
    ascii_variant_hash_input_is_exact_len7: 7, unwind 9;
    ascii_variant_hash_input_is_exact_len8: 8, unwind 10;
    ascii_variant_hash_input_is_exact_len9: 9, unwind 11;
    ascii_variant_hash_input_is_exact_len10: 10, unwind 12;
    ascii_variant_hash_input_is_exact_len11: 11, unwind 13;
    ascii_variant_hash_input_is_exact_len12: 12, unwind 14;
}

/// The hash input of two `FerricString`s is identical iff their contents
/// are equal: `a == b` implies identical `Hasher` call sequences (so equal
/// hashes under every deterministic hasher), across representations, and
/// unequal contents give different call sequences. Equality is checked both
/// as `==` and as the independent `spec_bytes_eq` on the harness's own
/// source bytes `a_src`/`b_src` of the two values (not on anything the code
/// under test returns). Returns whether the hash inputs are identical.
fn check_hash_input_pair(a: &FerricString, a_src: &[u8], b: &FerricString, b_src: &[u8]) -> bool {
    let same_input = hash_record(a) == hash_record(b);
    assert_eq!(spec_bytes_eq(a_src, b_src), same_input);
    assert_eq!(a == b, same_input);
    same_input
}

/// What a pair harness compared, for its cover statements: whether the hash
/// inputs were identical, and per side the byte length and whether the
/// content is valid UTF-8 and ASCII (per the independent oracles; a `Utf8`
/// side is valid by construction and ASCII iff all its `char`s are).
struct PairOutcome {
    same_input: bool,
    a_len: usize,
    b_len: usize,
    a_valid: bool,
    b_valid: bool,
    a_ascii: bool,
    b_ascii: bool,
}

/// `check_hash_input_pair` on two raw `Ascii` values of `A` and `B`
/// arbitrary bytes (valid or invalid UTF-8, ASCII or not).
fn check_hash_input_raw_raw<const A: usize, const B: usize>() -> PairOutcome {
    let (abuf, fa) = raw_ascii::<A>();
    let (bbuf, fb) = raw_ascii::<B>();
    PairOutcome {
        same_input: check_hash_input_pair(&fa, &abuf, &fb, &bbuf),
        a_len: A,
        b_len: B,
        a_valid: spec_utf8_valid(&abuf),
        b_valid: spec_utf8_valid(&bbuf),
        a_ascii: spec_all_ascii(&abuf),
        b_ascii: spec_all_ascii(&bbuf),
    }
}

/// `check_hash_input_pair` on a raw `Ascii` value of `A` arbitrary bytes
/// and a `Utf8` value of any `K` chars.
fn check_hash_input_raw_utf8<const A: usize, const K: usize>() -> PairOutcome {
    let (abuf, fa) = raw_ascii::<A>();
    let (chars, text, fb) = utf8_from_chars::<K>(StringEncoding::Utf8);
    PairOutcome {
        same_input: check_hash_input_pair(&fa, &abuf, &fb, text.as_bytes()),
        a_len: A,
        b_len: text.len(),
        a_valid: spec_utf8_valid(&abuf),
        b_valid: true,
        a_ascii: spec_all_ascii(&abuf),
        b_ascii: chars.iter().all(char::is_ascii),
    }
}

/// `check_hash_input_pair` on two `Utf8` values of any `K1` and `K2` chars.
fn check_hash_input_utf8_utf8<const K1: usize, const K2: usize>() -> PairOutcome {
    let (ca, ta, fa) = utf8_from_chars::<K1>(StringEncoding::Utf8);
    let (cb, tb, fb) = utf8_from_chars::<K2>(StringEncoding::Utf8);
    PairOutcome {
        same_input: check_hash_input_pair(&fa, ta.as_bytes(), &fb, tb.as_bytes()),
        a_len: ta.len(),
        b_len: tb.len(),
        a_valid: true,
        b_valid: true,
        a_ascii: ca.iter().all(char::is_ascii),
        b_ascii: cb.iter().all(char::is_ascii),
    }
}

/// One harness per line: `name: check::<a, b>, unwinding bound`, then the
/// harness's cover conditions over the `PairOutcome` `o` (listed per shape
/// pair, so that each is reachable and satisfiable for its shapes).
macro_rules! hash_input_harnesses {
    ($($name:ident: $check:ident::<$a:literal, $b:literal>, unwind $u:literal,
        |$o:ident| $($cover:expr),+;)*) => {$(
        #[kani::proof]
        #[kani::unwind($u)]
        fn $name() {
            let $o = $check::<$a, $b>();
            $(kani::cover!($cover);)+
        }
    )*};
}

hash_input_harnesses! {
    hash_input_is_exactly_byte_content_raw0_raw0: check_hash_input_raw_raw::<0, 0>, unwind 2,
        |o| o.same_input;
    hash_input_is_exactly_byte_content_raw0_raw1: check_hash_input_raw_raw::<0, 1>, unwind 3,
        |o| !o.same_input && o.b_valid, !o.same_input && !o.b_valid;
    hash_input_is_exactly_byte_content_raw0_raw2: check_hash_input_raw_raw::<0, 2>, unwind 4,
        |o| !o.same_input && o.b_valid && !o.b_ascii, !o.same_input && !o.b_valid;
    hash_input_is_exactly_byte_content_raw1_raw1: check_hash_input_raw_raw::<1, 1>, unwind 3,
        |o| o.same_input && o.a_valid,
            o.same_input && !o.a_valid,
            !o.same_input && o.a_valid && o.b_valid,
            !o.same_input && o.a_valid && !o.b_valid,
            !o.same_input && !o.a_valid && !o.b_valid;
    hash_input_is_exactly_byte_content_raw1_raw2: check_hash_input_raw_raw::<1, 2>, unwind 4,
        |o| !o.same_input && o.a_valid && o.b_valid && !o.b_ascii,
            !o.same_input && o.a_valid && !o.b_valid,
            !o.same_input && !o.a_valid && !o.b_valid;
    hash_input_is_exactly_byte_content_raw2_raw2: check_hash_input_raw_raw::<2, 2>, unwind 4,
        |o| o.same_input && !o.a_valid,
            o.same_input && o.a_valid && !o.a_ascii,
            !o.same_input && o.a_valid && o.b_valid && !o.a_ascii,
            !o.same_input && o.a_valid && !o.b_valid,
            !o.same_input && !o.a_valid && !o.b_valid;
    hash_input_is_exactly_byte_content_raw0_chars0: check_hash_input_raw_utf8::<0, 0>, unwind 2,
        |o| o.same_input;
    hash_input_is_exactly_byte_content_raw0_chars1: check_hash_input_raw_utf8::<0, 1>, unwind 3,
        |o| !o.same_input && o.b_len == 4;
    hash_input_is_exactly_byte_content_raw1_chars1: check_hash_input_raw_utf8::<1, 1>, unwind 3,
        |o| o.same_input,
            !o.same_input && o.a_len == o.b_len,
            !o.same_input && !o.a_valid;
    hash_input_is_exactly_byte_content_raw2_chars1: check_hash_input_raw_utf8::<2, 1>, unwind 4,
        |o| o.same_input && !o.a_ascii,
            !o.same_input && o.a_len == o.b_len && o.a_valid,
            !o.same_input && o.a_len == o.b_len && !o.a_valid;
    hash_input_is_exactly_byte_content_raw2_chars2: check_hash_input_raw_utf8::<2, 2>, unwind 4,
        |o| o.same_input && o.b_ascii,
            !o.same_input && o.a_len == o.b_len && !o.a_valid,
            !o.same_input && o.b_len == 8;
    hash_input_is_exactly_byte_content_raw3_chars1: check_hash_input_raw_utf8::<3, 1>, unwind 5,
        |o| o.same_input && !o.a_ascii,
            !o.same_input && o.a_len == o.b_len && o.a_valid;
    hash_input_is_exactly_byte_content_raw4_chars1: check_hash_input_raw_utf8::<4, 1>, unwind 6,
        |o| o.same_input && !o.a_ascii,
            !o.same_input && o.a_len == o.b_len && !o.a_valid;
    hash_input_is_exactly_byte_content_raw3_chars2: check_hash_input_raw_utf8::<3, 2>, unwind 5,
        |o| o.same_input && !o.a_ascii,
            !o.same_input && o.a_len == o.b_len && o.a_valid,
            !o.same_input && o.a_len == o.b_len && !o.a_valid;
    hash_input_is_exactly_byte_content_raw4_chars2: check_hash_input_raw_utf8::<4, 2>, unwind 6,
        |o| o.same_input && !o.a_ascii,
            !o.same_input && o.a_len == o.b_len && o.a_valid;
    hash_input_is_exactly_byte_content_chars0_chars1: check_hash_input_utf8_utf8::<0, 1>, unwind 6,
        |o| !o.same_input && !o.b_ascii;
    hash_input_is_exactly_byte_content_chars1_chars1: check_hash_input_utf8_utf8::<1, 1>, unwind 6,
        |o| o.same_input && o.a_len == 4,
            !o.same_input && o.a_len == o.b_len && !o.a_ascii;
    hash_input_is_exactly_byte_content_chars1_chars2: check_hash_input_utf8_utf8::<1, 2>, unwind 6,
        |o| !o.same_input && o.a_len == o.b_len && !o.a_ascii,
            !o.same_input && o.a_ascii && o.b_ascii;
    hash_input_is_exactly_byte_content_chars2_chars2: check_hash_input_utf8_utf8::<2, 2>, unwind 10,
        |o| o.same_input && o.a_len == 8,
            o.same_input && o.a_ascii,
            !o.same_input && o.a_len == o.b_len && !o.a_ascii;
}

/// `Ord` on `FerricString` is a total order: reflexive, antisymmetric
/// (`cmp(a, b) == cmp(b, a).reverse()`) and transitive, for all triples of
/// byte strings of length <= 2 in any representation.
#[kani::proof]
#[kani::unwind(4)]
fn cmp_is_a_total_order() {
    let (abuf, alen) = any_bytes::<2>();
    let (bbuf, blen) = any_bytes::<2>();
    let (cbuf, clen) = any_bytes::<2>();
    let fa = any_ferric_string(&abuf[..alen]);
    let fb = any_ferric_string(&bbuf[..blen]);
    let fc = any_ferric_string(&cbuf[..clen]);

    assert_eq!(fa.cmp(&fa), Ordering::Equal);
    assert!(fa == fa);
    assert_eq!(fa.cmp(&fb), fb.cmp(&fa).reverse());
    if fa <= fb && fb <= fc {
        assert!(fa <= fc);
    }
    if fa < fb && fb < fc {
        assert!(fa < fc);
    }
    if fa == fb && fb == fc {
        assert!(fa == fc);
    }

    kani::cover!(fa < fb && fb < fc);
    kani::cover!(fa == fb && fb == fc && alen == 2);
    kani::cover!(fa < fb && fb == fc);
}

/// The documented claim (string.rs, `FerricString` doc) that byte order on
/// UTF-8 content "is equivalent to ordering by Unicode scalar value", for
/// single scalars: for every pair of `char`s, the `FerricString`s built in
/// `Utf8` mode from their encodings compare exactly as the scalar values
/// do. (UTF-8 is prefix-free, so this per-scalar fact extends to sequences;
/// the sequence theorem is proved unboundedly in
/// verification/verus/ferric_string_order.rs. Two-`char` strings exceeded
/// the solver's memory here.)
#[kani::proof]
#[kani::unwind(5)]
fn utf8_byte_order_is_scalar_value_order() {
    let (c, d): (char, char) = (kani::any(), kani::any());
    let (mut cbuf, mut dbuf) = ([0u8; 4], [0u8; 4]);
    let fc = FerricString::new(c.encode_utf8(&mut cbuf), StringEncoding::Utf8).unwrap();
    let fd = FerricString::new(d.encode_utf8(&mut dbuf), StringEncoding::Utf8).unwrap();

    let scalar_order = (c as u32).cmp(&(d as u32));
    assert_eq!(fc.cmp(&fd), scalar_order);
    assert_eq!(fc == fd, c == d);

    kani::cover!(c.len_utf8() == 1 && d.len_utf8() == 4);
    kani::cover!(c.len_utf8() == 3 && d.len_utf8() == 3 && scalar_order == Ordering::Less);
    kani::cover!(c.len_utf8() == 2 && d.len_utf8() == 2 && scalar_order == Ordering::Greater);
}

/// The `Borrow<str>` contract requires `x.borrow() == y.borrow()` iff
/// `x == y`. This holds for all pairs of `Utf8`-mode strings of exactly 2
/// bytes. (The `Ord` half was not checked here: with `str::cmp` on the
/// borrowed forms, and with symbolic lengths, the harness exceeded the
/// solver's memory. It follows from `borrow()` returning exactly the
/// content, `ascii_variant_as_str_is_exact_on_utf8_content` and
/// `new_accepts_exactly_per_encoding_*`, and `cmp` being lexicographic byte
/// order, `eq_and_cmp_match_byte_spec`, given that `str::cmp` is byte order.)
#[kani::proof]
#[kani::unwind(4)]
fn borrow_str_eq_agrees_with_owned() {
    let (abuf, bbuf): ([u8; 2], [u8; 2]) = (kani::any(), kani::any());
    let ra = std::str::from_utf8(&abuf);
    let rb = std::str::from_utf8(&bbuf);
    kani::assume(ra.is_ok() && rb.is_ok());
    let fa = FerricString::new(ra.unwrap(), StringEncoding::Utf8).unwrap();
    let fb = FerricString::new(rb.unwrap(), StringEncoding::Utf8).unwrap();
    let (ba, bb): (&str, &str) = (fa.borrow(), fb.borrow());
    let owned_eq = fa == fb;
    assert_eq!(ba == bb, owned_eq);

    kani::cover!(owned_eq && abuf[0] >= 0xC2);
    kani::cover!(!owned_eq && abuf[0] == bbuf[0]);
}

/// `as_str` on the public `Ascii` variant does not depend on the
/// documented ASCII-only invariant except through UTF-8 validity: for any
/// raw content of exactly 2 bytes that is valid UTF-8 (including
/// non-ASCII content, which violates the variant's documented invariant),
/// `as_str`, `AsRef<str>` and `Borrow<str>` return exactly that content.
/// (The length is concrete: UTF-8 validation of heap content of symbolic
/// length exceeded the solver's memory.)
#[kani::proof]
#[kani::unwind(4)]
fn ascii_variant_as_str_is_exact_on_utf8_content() {
    let buf: [u8; 2] = kani::any();
    let parsed = std::str::from_utf8(&buf);
    kani::assume(parsed.is_ok());
    let raw = FerricString::Ascii(buf.as_slice().into());
    check_content(&raw, parsed.unwrap());
    kani::cover!(!spec_all_ascii(&buf));
    kani::cover!(spec_all_ascii(&buf));
}

/// Documented-invariant boundary: a raw `Ascii` variant whose content is
/// not valid UTF-8 makes `as_str` panic (its `expect`), for every such
/// 2-byte content. Such values cannot come from `FerricString::new`;
/// snapshot and host boundaries reject them (snapshot.rs:131-132,
/// ferric-rules-runtime host.rs:134).
///
/// `#[kani::should_panic]` alone only shows that *some* content panics;
/// the last cover statement, after the call, must be reported
/// UNREACHABLE, which shows that `as_str` returns for none of them.
#[kani::proof]
#[kani::should_panic]
#[kani::unwind(4)]
fn ascii_variant_as_str_panics_on_invalid_utf8() {
    let buf: [u8; 2] = kani::any();
    kani::assume(std::str::from_utf8(&buf).is_err());
    kani::cover!(buf[0] == 0xFF);
    kani::cover!(buf[0] == 0xC3 && buf[1] < 0x80);
    kani::cover!(buf[0] < 0x80 && buf[1] >= 0x80);
    let raw = FerricString::Ascii(buf.as_slice().into());
    let _ = raw.as_str();
    kani::cover!(
        true,
        "expected UNREACHABLE (every input panics): as_str returned on invalid UTF-8"
    );
}
