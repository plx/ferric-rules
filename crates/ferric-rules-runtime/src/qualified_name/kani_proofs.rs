//! Kani proof harnesses for `qualified_name`.
//!
//! The runtime module adds no code of its own: it re-exports the parser's
//! `parse_qualified_name` and `QualifiedName`, which the loader and engine
//! use to resolve `MODULE::name` references. These harnesses run that API
//! through the runtime re-export: exact accept/reject verdicts and parsed
//! parts (with `format!` stubbed, see below) and the round trip of the
//! documented text form of a value. The specification is written
//! from the documentation ("`MODULE::name` ... The `::` must appear exactly
//! once. Empty module or name parts are invalid.", and the three documented
//! error categories), with `"::"` occurrences found by a naive byte scan:
//!
//! - `check_parse`: without `"::"` the result is `Ok(Unqualified(s))`;
//!   otherwise, split at the leftmost `"::"` into `module` and `name`, it is
//!   `Ok(Qualified { module, name })` iff `module` and `name` are non-empty
//!   and `name` contains no further `"::"`, and an error otherwise; the
//!   accessors (`is_qualified`, `module_name`, `local_name`) agree.
//! - `check_round_trip`: parsing the documented rendering (`name`, or
//!   `module::name`) of a value gives back the same value iff the value is
//!   canonical: unqualified without `"::"`, or qualified with non-empty parts
//!   free of `"::"` and a module not ending in `:` (`spec_round_trips`).
//!
//! What is checked, on the production code (all with
//! `#[kani::stub(std::fmt::format, format_stub)]`, run with `-Z stubbing`):
//!
//! - `parse_matches_spec_colon_texts_{up_to_3,4,5}`: `check_parse` on every
//!   text of at most 5 bytes whose bytes are `:` or a letter that differs
//!   at each position (63 texts: every placement of `:`, so every split,
//!   leftmost-split and violation pattern up to that length; 32
//!   unqualified, 9 qualified, 22 rejected, among them `a:::` as module `a`,
//!   name `:`), with the class counts from an independent enumeration.
//! - `parse_matches_spec_non_ascii`: the same on 8 texts with 2-byte
//!   characters around and between separators (the split is a byte offset).
//! - `round_trip_*` (8 harnesses): `check_round_trip` for every value whose
//!   module (or no module) and name are strings of at most 2 bytes over
//!   `{':', 'a'}` (56 values, 21 round-trip), with the count of values that
//!   round-trip from an independent enumeration; renderings are static
//!   literals (`JOINED`), checked byte for byte against `module`, `"::"`,
//!   `name` (`is_rendering`) and with `check_parse`. `Display` itself is not
//!   run (see below), so these harnesses verify the parse side of the round
//!   trip against the documented text form, not the `Display` impl.
//!
//! `parse_qualified_name` is `s.parse()` (the `FromStr` impl) and
//! `TryFrom<&str>` is `value.parse()` (parser qualified_name.rs:93, 109), so
//! these results hold for all three entry points; a harness comparing the
//! three on five texts ran out of memory (7 GB) after 475 s, even with
//! `format!` stubbed.
//!
//! Observations (documented behaviour, not defects): "exactly once" means
//! the leftmost `"::"` splits and the rest may not contain another, so
//! `"a:::b"` parses as module `a`, name `:b`; the empty string parses as
//! `Unqualified("")`; a `Qualified` value whose module ends in `:` (which
//! `parse` never produces) does not survive rendering then parsing.
//!
//! Not covered, and why:
//!
//! - Error messages and `Display`. Both go through `format!`/`write!`,
//!   which CBMC cannot execute here (formatting resolves the formatter's
//!   function pointers to every candidate): a harness checking the three
//!   messages was stopped after 11 minutes of CBMC time still in symbolic
//!   execution, and one rendering three values with `Display` after 8
//!   minutes. The stub (TRUSTED harness glue) replaces `std::fmt::format`
//!   by an empty string; production calls `format!` only to build the text
//!   of an `Err` after deciding to reject, so the harnesses establish
//!   verdicts and values, not message text.
//! - Symbolic contents. With a symbolic 1-byte input CBMC ran out of memory
//!   (7 GB) after 394 s: the position found by `split_once` is symbolic, so
//!   the length of `name` is too, which makes `str::contains` reach its
//!   SIMD search. The specs are therefore checked on the literal tables
//!   above; the class of texts is exhaustive only in where `:` occurs, the
//!   other bytes being fixed letters. serde is not covered.

use super::*;

/// Index of the leftmost `"::"` in `bytes`, written from the definition.
/// (`:` is ASCII, so it never occurs inside a multi-byte UTF-8 sequence and
/// a byte-level search finds exactly the `str`-level occurrences.)
fn spec_first_separator(bytes: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b':' && bytes[i + 1] == b':' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn spec_contains_separator(bytes: &[u8]) -> bool {
    spec_first_separator(bytes).is_some()
}

/// The spec verdict of a text: which of the documented conditions a
/// qualified text violates; `None` for a text without `"::"`.
type Verdict = Option<SpecViolations>;

#[derive(Clone, Copy)]
struct SpecViolations {
    empty_module: bool,
    multiple_separators: bool,
    empty_name: bool,
}

impl SpecViolations {
    fn valid(self) -> bool {
        !self.empty_module && !self.multiple_separators && !self.empty_name
    }
}

/// `parse_qualified_name` on one `&str`, checked against the spec:
///
/// - no `"::"` in `s`: `Ok(Unqualified(s))`;
/// - otherwise split at the leftmost `"::"` into `module` and `name`: the
///   result is `Ok(Qualified { module, name })` iff `module` is non-empty,
///   `name` is non-empty and `name` contains no further `"::"`, else an
///   error (whose message is not inspected);
/// - the accessors agree with the variant.
fn check_parse(s: &str) -> Verdict {
    let bytes = s.as_bytes();
    let result = parse_qualified_name(s);
    let Some(at) = spec_first_separator(bytes) else {
        // Unqualified names are accepted. (`match`, not `expect`: the
        // panic path would format the error with `Debug`.)
        let Ok(parsed) = result else {
            panic!("unqualified name rejected");
        };
        assert!(parsed == QualifiedName::Unqualified(s.to_owned()));
        assert!(!parsed.is_qualified());
        assert!(parsed.module_name().is_none());
        assert!(parsed.local_name().as_bytes() == bytes);
        return None;
    };
    let module = &bytes[..at];
    let name = &bytes[at + 2..];
    let violations = SpecViolations {
        empty_module: module.is_empty(),
        multiple_separators: spec_contains_separator(name),
        empty_name: name.is_empty(),
    };
    match result {
        Ok(parsed) => {
            assert!(violations.valid());
            assert!(parsed.is_qualified());
            assert!(parsed.module_name().map(str::as_bytes) == Some(module));
            assert!(parsed.local_name().as_bytes() == name);
        }
        Err(_) => {
            assert!(!violations.valid());
        }
    }
    Some(violations)
}

/// Replaces `std::fmt::format` (behind `format!`, which builds the error
/// messages) with `-Z stubbing`: executing `format!` is out of reach for
/// CBMC here (see the module doc), and the messages are not inspected.
#[allow(dead_code)] // Referenced only by `#[kani::stub]`.
fn format_stub(_: core::fmt::Arguments<'_>) -> String {
    String::new()
}

/// Counts of the three spec classes over a table of texts.
#[derive(PartialEq, Eq, Debug)]
struct Classes {
    unqualified: usize,
    qualified: usize,
    rejected: usize,
}

/// `check_parse` on every text of `texts`; returns the class counts.
fn check_table(texts: &[&'static str]) -> Classes {
    let mut classes = Classes {
        unqualified: 0,
        qualified: 0,
        rejected: 0,
    };
    let mut i = 0;
    while i < texts.len() {
        match check_parse(texts[i]) {
            None => classes.unqualified += 1,
            Some(v) if v.valid() => classes.qualified += 1,
            Some(_) => classes.rejected += 1,
        }
        i += 1;
    }
    classes
}

// ---------------------------------------------------------------------------
// Accepted and rejected inputs
// ---------------------------------------------------------------------------

/// Every text of at most 3 bytes whose byte `i` is `:` or the letter
/// `'a' + i` (every placement of `:`; distinct letters make a misplaced
/// split visible).
const COLON_TEXTS_UP_TO_3: [&str; 15] = [
    "", "a", ":", "ab", ":b", "a:", "::", "abc", ":bc", "a:c", "::c", "ab:", ":b:", "a::", ":::",
];

/// The same for exactly 4 bytes.
const COLON_TEXTS_4: [&str; 16] = [
    "abcd", ":bcd", "a:cd", "::cd", "ab:d", ":b:d", "a::d", ":::d", "abc:", ":bc:", "a:c:", "::c:",
    "ab::", ":b::", "a:::", "::::",
];

/// The same for exactly 5 bytes.
const COLON_TEXTS_5: [&str; 32] = [
    "abcde", ":bcde", "a:cde", "::cde", "ab:de", ":b:de", "a::de", ":::de", "abc:e", ":bc:e",
    "a:c:e", "::c:e", "ab::e", ":b::e", "a:::e", "::::e", "abcd:", ":bcd:", "a:cd:", "::cd:",
    "ab:d:", ":b:d:", "a::d:", ":::d:", "abc::", ":bc::", "a:c::", "::c::", "ab:::", ":b:::",
    "a::::", ":::::",
];

/// Texts with multi-byte characters around and between separators (the
/// split is at a byte offset, and `:` never occurs inside a multi-byte
/// character).
const NON_ASCII_TEXTS: [&str; 8] = [
    "\u{e9}",
    "\u{e9}:\u{e8}",
    "\u{e9}::\u{e8}",
    "\u{e9}:::",
    "::\u{e9}",
    "\u{e9}::",
    "\u{e9}::\u{e8}::\u{ea}",
    "MAIN::\u{e9}t\u{e9}",
];

/// `check_parse` on every text of `COLON_TEXTS_UP_TO_3` (exact accept and
/// reject verdicts; counts from an independent enumeration).
#[kani::proof]
#[kani::unwind(17)]
#[kani::stub(std::fmt::format, format_stub)]
fn parse_matches_spec_colon_texts_up_to_3() {
    let classes = check_table(&COLON_TEXTS_UP_TO_3);
    assert_eq!(
        classes,
        Classes {
            unqualified: 11,
            qualified: 0,
            rejected: 4
        }
    );
}

/// `check_parse` on every text of `COLON_TEXTS_4`.
#[kani::proof]
#[kani::unwind(17)]
#[kani::stub(std::fmt::format, format_stub)]
fn parse_matches_spec_colon_texts_4() {
    let classes = check_table(&COLON_TEXTS_4);
    assert_eq!(
        classes,
        Classes {
            unqualified: 8,
            qualified: 2,
            rejected: 6
        }
    );
}

/// `check_parse` on every text of `COLON_TEXTS_5`.
#[kani::proof]
#[kani::unwind(33)]
#[kani::stub(std::fmt::format, format_stub)]
fn parse_matches_spec_colon_texts_5() {
    let classes = check_table(&COLON_TEXTS_5);
    assert_eq!(
        classes,
        Classes {
            unqualified: 13,
            qualified: 7,
            rejected: 12
        }
    );
}

/// `check_parse` on every text of `NON_ASCII_TEXTS`.
#[kani::proof]
#[kani::unwind(17)]
#[kani::stub(std::fmt::format, format_stub)]
fn parse_matches_spec_non_ascii() {
    let classes = check_table(&NON_ASCII_TEXTS);
    assert_eq!(
        classes,
        Classes {
            unqualified: 2,
            qualified: 3,
            rejected: 3
        }
    );
}

// ---------------------------------------------------------------------------
// Round trips
// ---------------------------------------------------------------------------

/// Independent statement of which names survive rendering then parsing:
/// an unqualified name without `"::"`, or a qualified name whose parts are
/// non-empty and free of `"::"` and whose module does not end in `:` (else
/// the rendered `module::name` has an earlier `"::"`).
fn spec_round_trips(q: &QualifiedName) -> bool {
    match q {
        QualifiedName::Unqualified(name) => !spec_contains_separator(name.as_bytes()),
        QualifiedName::Qualified { module, name } => {
            !module.is_empty()
                && !name.is_empty()
                && !spec_contains_separator(module.as_bytes())
                && !spec_contains_separator(name.as_bytes())
                && module.as_bytes().last() != Some(&b':')
        }
    }
}

/// Every string of at most 2 bytes over `{':', 'a'}`.
const PARTS: [&str; 7] = ["", ":", "a", "::", ":a", "a:", "aa"];

/// `JOINED[m][n]` is the documented rendering `PARTS[m]::PARTS[n]`.
const JOINED: [[&str; 7]; 7] = [
    ["::", ":::", "::a", "::::", ":::a", "::a:", "::aa"],
    [":::", "::::", ":::a", ":::::", "::::a", ":::a:", ":::aa"],
    ["a::", "a:::", "a::a", "a::::", "a:::a", "a::a:", "a::aa"],
    [
        "::::", ":::::", "::::a", "::::::", ":::::a", "::::a:", "::::aa",
    ],
    [
        ":a::", ":a:::", ":a::a", ":a::::", ":a:::a", ":a::a:", ":a::aa",
    ],
    [
        "a:::", "a::::", "a:::a", "a:::::", "a::::a", "a:::a:", "a:::aa",
    ],
    [
        "aa::", "aa:::", "aa::a", "aa::::", "aa:::a", "aa::a:", "aa::aa",
    ],
];

/// Whether `text` is, byte for byte, `module` followed by `"::"` and `name`
/// (the documented text form of a qualified name).
fn is_rendering(text: &str, module: &str, name: &str) -> bool {
    let (t, m, n) = (text.as_bytes(), module.as_bytes(), name.as_bytes());
    if t.len() != m.len() + 2 + n.len() {
        return false;
    }
    let mut i = 0;
    while i < m.len() {
        if t[i] != m[i] {
            return false;
        }
        i += 1;
    }
    if t[m.len()] != b':' || t[m.len() + 1] != b':' {
        return false;
    }
    let mut j = 0;
    while j < n.len() {
        if t[m.len() + 2 + j] != n[j] {
            return false;
        }
        j += 1;
    }
    true
}

/// For the value with module `PARTS[m]` (unqualified when `m == 7`) and name
/// `PARTS[n]`: parsing its documented rendering (`name`, or `module::name`,
/// checked with `is_rendering`) gives back the same value iff
/// `spec_round_trips`; the rendering is also checked against the parse spec.
/// Returns whether it round-trips.
fn check_round_trip(m: usize, n: usize) -> bool {
    let name = PARTS[n];
    let (value, text) = if m == PARTS.len() {
        (QualifiedName::Unqualified(name.to_owned()), name)
    } else {
        assert!(is_rendering(JOINED[m][n], PARTS[m], name));
        (
            QualifiedName::Qualified {
                module: PARTS[m].to_owned(),
                name: name.to_owned(),
            },
            JOINED[m][n],
        )
    };
    let _ = check_parse(text);
    let round_trips = parse_qualified_name(text).as_ref().ok() == Some(&value);
    assert!(round_trips == spec_round_trips(&value));
    round_trips
}

macro_rules! round_trip_harnesses {
    ($($name:ident: $m:literal => $count:literal;)*) => {$(
        /// `check_round_trip` for one module part (`7`: unqualified) and
        /// every name part of `PARTS`; the number of values that round-trip
        /// is from an independent enumeration.
        #[kani::proof]
        #[kani::unwind(9)]
        #[kani::stub(std::fmt::format, format_stub)]
        fn $name() {
            let mut count = 0;
            let mut n = 0;
            while n < PARTS.len() {
                count += usize::from(check_round_trip($m, n));
                n += 1;
            }
            assert_eq!(count, $count);
        }
    )*};
}

round_trip_harnesses! {
    round_trip_module_empty: 0 => 0;
    round_trip_module_colon: 1 => 0;
    round_trip_module_a: 2 => 5;
    round_trip_module_separator: 3 => 0;
    round_trip_module_colon_a: 4 => 5;
    round_trip_module_a_colon: 5 => 0;
    round_trip_module_aa: 6 => 5;
    round_trip_unqualified: 7 => 6;
}
