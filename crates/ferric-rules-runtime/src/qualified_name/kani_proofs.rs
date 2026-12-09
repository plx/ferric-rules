//! Kani proof harnesses for `qualified_name`.
//!
//! DOC PLACEHOLDER: finalized after the measurements.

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

/// Whether `needle` occurs in `haystack` (naive scan, written from the
/// definition; `str::contains` would reach the SIMD search, whose
/// intrinsics Kani does not model, on these message lengths).
fn spec_mentions(haystack: &str, needle: &str) -> bool {
    let (haystack, needle) = (haystack.as_bytes(), needle.as_bytes());
    let mut start = 0;
    while start + needle.len() <= haystack.len() {
        let mut k = 0;
        while k < needle.len() && haystack[start + k] == needle[k] {
            k += 1;
        }
        if k == needle.len() {
            return true;
        }
        start += 1;
    }
    false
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
///   error (messages: `error_messages_name_the_violation`);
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

/// Replaces `std::fmt::format` (behind `format!`) in the harnesses that do
/// not inspect error messages (with `-Z stubbing`): executing `format!` is
/// out of reach for CBMC here (see the module doc). Messages are checked,
/// unstubbed, in `error_messages_name_the_violation`.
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
    "abcd", ":bcd", "a:cd", "::cd", "ab:d", ":b:d", "a::d", ":::d", "abc:", ":bc:", "a:c:",
    "::c:", "ab::", ":b::", "a:::", "::::",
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

/// `check_parse` on every valid UTF-8 input of 0 bytes (the empty string).
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(std::fmt::format, format_stub)]
fn parse_matches_spec_len0() {
    let bytes: [u8; 0] = kani::any();
    let Ok(text) = core::str::from_utf8(&bytes) else {
        panic!("the empty string is valid UTF-8");
    };
    assert!(check_parse(text).is_none());
}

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

/// Each documented error category, on one concrete input that violates
/// only that condition: the message mentions it.
#[kani::proof]
#[kani::unwind(64)]
fn error_messages_name_the_violation() {
    for (input, phrase) in [
        ("::a", "empty module name"),
        ("a::", "empty name after"),
        ("a::b::c", "multiple `::` separators"),
    ] {
        let Err(message) = parse_qualified_name(input) else {
            panic!("malformed name accepted");
        };
        assert!(spec_mentions(&message, phrase));
    }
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

/// For the value with module `PARTS[m]` (unqualified when `m == 7`) and name
/// `PARTS[n]`: parsing its documented rendering (`name`, or `module::name`)
/// gives back the same value iff `spec_round_trips`; the rendering is also
/// checked against the parse spec. Returns whether it round-trips.
fn check_round_trip(m: usize, n: usize) -> bool {
    let name = PARTS[n];
    let (value, text) = if m == PARTS.len() {
        (QualifiedName::Unqualified(name.to_owned()), name)
    } else {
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

/// `Display` renders `module::name` and `name` exactly, on concrete values:
/// a canonical qualified name parses back to itself; a non-canonical one
/// whose module ends in `:` renders as `a:::b`, which parses to a different
/// value (module `a`, name `:b`); an unqualified non-ASCII name. `FromStr`
/// and `TryFrom<&str>` return what `parse_qualified_name` returns.
#[kani::proof]
#[kani::unwind(16)]
fn display_renders_documented_forms() {
    let canonical = QualifiedName::Qualified {
        module: "MAIN".to_owned(),
        name: "x".to_owned(),
    };
    let rendered = canonical.to_string();
    assert!(rendered == "MAIN::x");
    assert!(parse_qualified_name(&rendered).as_ref().ok() == Some(&canonical));
    let odd = QualifiedName::Qualified {
        module: "a:".to_owned(),
        name: "b".to_owned(),
    };
    let rendered = odd.to_string();
    assert!(rendered == "a:::b");
    assert!(!spec_round_trips(&odd));
    let reparsed = QualifiedName::Qualified {
        module: "a".to_owned(),
        name: ":b".to_owned(),
    };
    assert!(parse_qualified_name(&rendered).as_ref().ok() == Some(&reparsed));
    let plain = QualifiedName::Unqualified("\u{e9}".to_owned());
    assert!(plain.to_string() == "\u{e9}");
    for text in ["MAIN::x", "a:::b", "\u{e9}"] {
        let expected = parse_qualified_name(text);
        assert!(QualifiedName::try_from(text) == expected);
        assert!(text.parse::<QualifiedName>() == expected);
    }
}
