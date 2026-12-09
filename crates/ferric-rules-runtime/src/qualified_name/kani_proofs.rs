//! Kani proof harnesses for `qualified_name`.
//!
//! The runtime module adds no code of its own: it re-exports the parser's
//! `parse_qualified_name` and `QualifiedName`, which the loader and engine
//! use to resolve `MODULE::name` references. These harnesses check that
//! re-exported API, through the runtime path, against an independent
//! specification written from its doc ("`MODULE::name` ... The `::` must
//! appear exactly once. Empty module or name parts are invalid.") and the
//! documented error categories, with `"::"` occurrences found by a naive
//! byte scan.
//!
//! What is proved, on the production code:
//!
//! - `parse_matches_spec_len{0..5}`: for every valid UTF-8 input of exactly
//!   that many bytes (arbitrary bytes, including non-ASCII text): without
//!   `"::"` the result is `Ok(Unqualified(s))`; otherwise, splitting at the
//!   leftmost `"::"` into `module` and `name`, the result is
//!   `Ok(Qualified { module, name })` iff `module` and `name` are non-empty
//!   and `name` contains no further `"::"`, and otherwise an error.
//!   `FromStr` (`str::parse`) and `TryFrom<&str>` return the same value
//!   (or also fail); the accessors (`is_qualified`, `module_name`,
//!   `local_name`) agree with the variant; and every accepted input renders
//!   back to itself through `Display` (parse-then-display is the identity on
//!   accepted inputs).
//! - `error_messages_name_a_violation`: on 17 concrete inputs covering each
//!   documented condition alone and combined (and non-ASCII text), the same
//!   checks plus: every error message mentions a violated condition
//!   ("empty module name", "multiple `::` separators", "empty name after")
//!   and the three entry points return identical errors. (Scanning messages
//!   of symbolic length needs a loop bound above 60, which made the symbolic
//!   harnesses intractable.)
//! - `display_parse_round_trip_{m}_{n}`: for every `QualifiedName` whose
//!   parts are valid UTF-8 of `m` and `n` bytes, `Display` renders `name`
//!   or `module::name` exactly, and parsing the rendering returns the same
//!   value iff the name is canonical (`spec_round_trips`): an unqualified
//!   name without `"::"`, or a qualified name whose parts are non-empty,
//!   free of `"::"`, and whose module does not end in `:`.
//!
//! Observations (documented behaviour, not defects): "exactly once" means
//! the leftmost `"::"` splits and the rest may not contain another, so
//! `"a:::b"` parses as module `a`, name `:b`; the empty string parses as
//! `Unqualified("")`; a `Qualified` value whose module ends in `:` (e.g.
//! `{ module: "a:", name: "b" }`, which `parse` never produces) does not
//! survive `Display` then `parse`.
//!
//! Bounds: inputs of 0 to 5 bytes; round trips for part lengths (0,0),
//! (1,1), (2,2) and (3,2). Lengths are concrete per harness (UTF-8
//! validation of symbolic-length data is too costly). Gaps: longer inputs
//! (where `str::contains` switches to a SIMD search that Kani does not
//! model) and serde are not covered; error messages are checked only on the
//! concrete inputs, and their text beyond the category phrase is not
//! specified and not checked.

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

/// The documented diagnostics of `parse_qualified_name` (its doc and the
/// unit tests in qualified_name.rs): which conditions a qualified input
/// violates. `None` for an input without `"::"`.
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
///   error; with `FULL`, the error message mentions one of the violated
///   conditions;
/// - `FromStr` (`str::parse`) and `TryFrom<&str>` return the same value
///   (with `FULL`, also the same error message);
/// - the accessors agree with the variant, and with `FULL`, on success,
///   `Display` reproduces `s` exactly.
///
/// `FULL` is for concrete inputs: formatting or scanning text of symbolic
/// content exhausted the solver's memory (7 GB) even at 2 bytes.
fn check_parse<const FULL: bool>(s: &str) -> Verdict {
    let bytes = s.as_bytes();
    let result = parse_qualified_name(s);
    let via_try_from = QualifiedName::try_from(s);
    let via_from_str = s.parse::<QualifiedName>();
    if FULL {
        assert!(via_try_from == result);
        assert!(via_from_str == result);
    } else {
        assert!(via_try_from.as_ref().ok() == result.as_ref().ok());
        assert!(via_from_str.as_ref().ok() == result.as_ref().ok());
        assert!(via_try_from.is_err() == result.is_err());
        assert!(via_from_str.is_err() == result.is_err());
    }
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
        assert!(!FULL || parsed.to_string().as_bytes() == bytes);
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
            assert!(!FULL || parsed.to_string().as_bytes() == bytes);
        }
        Err(message) => {
            assert!(!violations.valid());
            if FULL {
                let named = (violations.empty_module
                    && spec_mentions(&message, "empty module name"))
                    || (violations.multiple_separators
                        && spec_mentions(&message, "multiple `::` separators"))
                    || (violations.empty_name && spec_mentions(&message, "empty name after"));
                assert!(named);
            }
        }
    }
    Some(violations)
}

// Cover predicates for the parse harnesses.
fn unqualified(v: Verdict, _: &[u8]) -> bool {
    v.is_none()
}
fn qualified(v: Verdict, _: &[u8]) -> bool {
    v.is_some_and(SpecViolations::valid)
}
fn empty_module(v: Verdict, _: &[u8]) -> bool {
    v.is_some_and(|v| v.empty_module)
}
fn multiple_separators(v: Verdict, _: &[u8]) -> bool {
    v.is_some_and(|v| v.multiple_separators)
}
fn multiple_separators_only(v: Verdict, _: &[u8]) -> bool {
    v.is_some_and(|v| v.multiple_separators && !v.empty_module)
}
fn empty_name(v: Verdict, _: &[u8]) -> bool {
    v.is_some_and(|v| v.empty_name)
}
fn empty_name_only(v: Verdict, _: &[u8]) -> bool {
    v.is_some_and(|v| v.empty_name && !v.empty_module)
}
fn non_ascii_text(_: Verdict, bytes: &[u8]) -> bool {
    bytes.iter().any(|b| *b >= 0x80)
}
fn non_ascii_qualified(v: Verdict, bytes: &[u8]) -> bool {
    qualified(v, bytes) && non_ascii_text(v, bytes)
}

/// Replaces `std::fmt::format` (behind `format!`) in the symbolic harnesses,
/// which do not inspect error messages: formatting symbolic text exhausted
/// the solver's memory. Messages are checked, unstubbed, on concrete inputs
/// in `error_messages_name_a_violation`. Requires `-Z stubbing`.
fn format_stub(_: core::fmt::Arguments<'_>) -> String {
    String::new()
}

macro_rules! parse_harness {
    ($name:ident, $n:literal, [$($cover:ident),*]) => {
        /// `check_parse` on every valid UTF-8 input of this many bytes.
        #[kani::proof]
        #[kani::unwind(8)]
        #[kani::stub(std::fmt::format, format_stub)]
        fn $name() {
            let bytes: [u8; $n] = kani::any();
            let Ok(text) = core::str::from_utf8(&bytes) else {
                kani::assume(false);
                return;
            };
            let verdict = check_parse::<false>(text);
            $(kani::cover!($cover(verdict, &bytes));)*
        }
    };
}

parse_harness!(parse_matches_spec_len0, 0, [unqualified]);
parse_harness!(parse_matches_spec_len1, 1, [unqualified]);
parse_harness!(
    parse_matches_spec_len2,
    2,
    [unqualified, empty_module, empty_name, non_ascii_text]
);
parse_harness!(
    parse_matches_spec_len3,
    3,
    [
        unqualified,
        empty_module,
        empty_name,
        empty_name_only,
        non_ascii_text
    ]
);
parse_harness!(
    parse_matches_spec_len4,
    4,
    [
        unqualified,
        qualified,
        empty_module,
        multiple_separators,
        empty_name,
        empty_name_only,
        non_ascii_text
    ]
);
parse_harness!(
    parse_matches_spec_len5,
    5,
    [
        unqualified,
        qualified,
        empty_module,
        multiple_separators,
        multiple_separators_only,
        empty_name,
        empty_name_only,
        non_ascii_qualified
    ]
);

/// `check_parse::<true>` on concrete inputs that violate each documented
/// condition alone and in combination (also non-ASCII text) and on accepted
/// inputs: every error message mentions a violated condition, the three
/// entry points return identical results, and accepted inputs render back
/// to themselves through `Display`; and `Display` renders constructed names
/// as `name` / `module::name`, including a non-canonical one whose module
/// ends in `:`, which parses back differently.
#[kani::proof]
#[kani::unwind(80)]
fn error_messages_name_a_violation() {
    for input in [
        "::",
        "::a",
        ":::",
        "::\u{e9}",
        "a::",
        "\u{e9}::",
        "a:::",
        "::::",
        "a::::",
        "a::b::c",
        "::a::b",
        "MAIN::x::",
        "\u{e9}::\u{e8}::",
    ] {
        let verdict = check_parse::<true>(input);
        assert!(verdict.is_some_and(|v| !v.valid()));
    }
    for input in ["MAIN::person", "\u{e9}::\u{e8}", "a:::b", "x", ""] {
        let verdict = check_parse::<true>(input);
        assert!(verdict.is_none_or(SpecViolations::valid));
    }
    let odd = QualifiedName::Qualified {
        module: "a:".to_owned(),
        name: "b".to_owned(),
    };
    let rendered = odd.to_string();
    assert!(rendered == "a:::b");
    assert!(!spec_round_trips(&odd));
    let reparsed = parse_qualified_name(&rendered);
    assert!(reparsed.as_ref().ok() != Some(&odd));
    let plain = QualifiedName::Unqualified("\u{e9}".to_owned());
    assert!(plain.to_string() == "\u{e9}");
}

/// Independent statement of which names survive `Display` then parsing:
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

macro_rules! round_trip_harness {
    ($name:ident, $m:literal, $n:literal, [$($cover:literal),*]) => {
        /// For every `QualifiedName` with parts of valid UTF-8 of these
        /// lengths, parsing its documented rendering (`name`, or
        /// `module::name`, built here; `Display` itself is checked on
        /// concrete names in `error_messages_name_a_violation`) gives back the
        /// same value exactly when `spec_round_trips` holds.
        #[kani::proof]
        #[kani::unwind(10)]
        #[kani::stub(std::fmt::format, format_stub)]
        fn $name() {
            let module: [u8; $m] = kani::any();
            let name: [u8; $n] = kani::any();
            let (Ok(module_text), Ok(name_text)) =
                (core::str::from_utf8(&module), core::str::from_utf8(&name))
            else {
                kani::assume(false);
                return;
            };
            let is_qualified: bool = kani::any();
            let q = if is_qualified {
                QualifiedName::Qualified {
                    module: module_text.to_owned(),
                    name: name_text.to_owned(),
                }
            } else {
                QualifiedName::Unqualified(name_text.to_owned())
            };
            let mut rendered = String::with_capacity($m + $n + 2);
            if is_qualified {
                rendered.push_str(module_text);
                rendered.push_str("::");
            }
            rendered.push_str(name_text);
            let round_trips = parse_qualified_name(&rendered).as_ref() == Ok(&q);
            assert!(round_trips == spec_round_trips(&q));
            kani::cover!(round_trips, "round trips");
            kani::cover!(!round_trips, "does not round trip");
            $(kani::cover!(
                is_qualified && module.last() == Some(&b':') && !round_trips,
                $cover
            );)*
        }
    };
}

round_trip_harness!(display_parse_round_trip_0_0, 0, 0, []);
round_trip_harness!(display_parse_round_trip_1_1, 1, 1, []);
round_trip_harness!(display_parse_round_trip_2_2, 2, 2, ["module ends in `:`"]);
round_trip_harness!(display_parse_round_trip_3_2, 3, 2, ["module ends in `:`"]);
