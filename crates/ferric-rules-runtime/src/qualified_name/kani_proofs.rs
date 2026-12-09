//! Kani proof harnesses for `qualified_name`.
//!
//! The runtime module adds no code of its own: it re-exports the parser's
//! `parse_qualified_name` and `QualifiedName`, which the loader and engine
//! use to resolve `MODULE::name` references. These harnesses check that
//! re-exported API, through the runtime path, against an independent
//! specification written from its doc ("`MODULE::name` ... The `::` must
//! appear exactly once. Empty module or name parts are invalid.") and the
//! documented error categories, with `"::"` occurrences found by a naive
//! byte scan (`check_parse`, `spec_round_trips`):
//!
//! - without `"::"` the result is `Ok(Unqualified(s))`; otherwise, split at
//!   the leftmost `"::"` into `module` and `name`, it is
//!   `Ok(Qualified { module, name })` iff `module` and `name` are non-empty
//!   and `name` contains no further `"::"`, and an error otherwise; the
//!   accessors (`is_qualified`, `module_name`, `local_name`) agree;
//! - parsing the rendering `name` / `module::name` gives back the same value
//!   iff the name is canonical: unqualified without `"::"`, or qualified
//!   with non-empty parts free of `"::"` and a module not ending in `:`.
//!
//! What is checked, on the production code:
//!
//! - `parse_matches_spec_len0` / `_len1`: the parse spec for every valid
//!   UTF-8 input of 0 and 1 bytes (symbolic).
//! - `parse_matches_spec_concrete`: the parse spec on 14 concrete inputs:
//!   no separator, `a:b`, valid qualified names (also non-ASCII), the
//!   leftmost-split cases `a:::b` and `a:::`, each violated condition alone
//!   and combined, the empty string.
//! - `rendering_round_trips_exactly_for_canonical_names`: the round-trip
//!   spec on 12 concrete names, canonical and not.
//! - `display_renders_documented_forms`: `Display` renders `MAIN::x`,
//!   `a:::b` (module `a:`, name `b`, which parses back as module `a`, name
//!   `:b`) and a non-ASCII unqualified name exactly; `FromStr`
//!   (`str::parse`) and `TryFrom<&str>` return what `parse_qualified_name`
//!   returns on these renderings.
//! - `error_messages_name_the_violation`: for `::a`, `a::` and `a::b::c` the
//!   error message mentions "empty module name", "empty name after" and
//!   "multiple `::` separators" respectively.
//!
//! The harnesses marked with `#[kani::stub(std::fmt::format, format_stub)]`
//! (run them with `-Z stubbing`) replace the `format!` of the error
//! messages by an empty string; they establish verdicts and values, not
//! message text, which `error_messages_name_the_violation` checks unstubbed.
//!
//! Observations (documented behaviour, not defects): "exactly once" means
//! the leftmost `"::"` splits and the rest may not contain another, so
//! `"a:::b"` parses as module `a`, name `:b`; the empty string parses as
//! `Unqualified("")`; a `Qualified` value whose module ends in `:` (which
//! `parse` never produces) does not survive `Display` then `parse`.
//!
//! Gaps: symbolic inputs of 2 bytes or more are intractable here. In
//! `FromStr`, the `name.contains("::")` of a name whose length CBMC cannot
//! bound (it comes from the `split_once` search) makes symbolic execution
//! enter `str`'s SIMD search; with 2-byte inputs CBMC ran out of memory
//! (7 GB) after 420 s even with `format!` stubbed, and the symbolic
//! round-trip harnesses hit the same path. The parse and round-trip specs
//! are therefore checked exhaustively only up to 1 byte and otherwise on the
//! concrete inputs listed; `Display` and the messages only on concrete
//! values; serde is not covered.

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

// Cover predicates for the parse harnesses.
fn unqualified(v: Verdict, _: &[u8]) -> bool {
    v.is_none()
}

/// Replaces `std::fmt::format` (behind `format!`) in the symbolic harnesses,
/// which do not inspect error messages: formatting symbolic text exhausted
/// the solver's memory. Messages are checked, unstubbed, on concrete inputs
/// in `error_messages_name_a_violation`. Requires `-Z stubbing`.
#[allow(dead_code)] // Referenced only by `#[kani::stub]`.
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
            let verdict = check_parse(text);
            $(kani::cover!($cover(verdict, &bytes));)*
        }
    };
}

parse_harness!(parse_matches_spec_len0, 0, [unqualified]);
parse_harness!(parse_matches_spec_len1, 1, [unqualified]);
/// `check_parse` on concrete inputs covering every documented case: no
/// separator, a valid qualified name, each violated condition alone and
/// combined, the leftmost-split case `a:::b`, the empty string and
/// non-ASCII text.
#[kani::proof]
#[kani::unwind(16)]
#[kani::stub(std::fmt::format, format_stub)]
fn parse_matches_spec_concrete() {
    for (input, expected_valid) in [
        ("", None),
        ("x", None),
        ("a:b", None),
        ("\u{e9}", None),
        ("MAIN::person", Some(true)),
        ("\u{e9}::\u{e8}", Some(true)),
        ("a:::b", Some(true)),
        ("a:::", Some(true)),
        ("::", Some(false)),
        ("::a", Some(false)),
        ("a::", Some(false)),
        ("a::b::c", Some(false)),
        ("::a::b", Some(false)),
        ("a::::", Some(false)),
    ] {
        let verdict = check_parse(input);
        assert!(verdict.map(SpecViolations::valid) == expected_valid);
    }
}

/// Each documented error category, on one concrete input that violates
/// only that condition: the message mentions it. (Formatting is slow under
/// Kani even on concrete text: 17 inputs through all three entry points ran
/// for 19 minutes without finishing, so this is kept minimal.)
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

/// `Display` renders `module::name` and `name` exactly, on concrete values:
/// a canonical qualified name parses back to itself; a non-canonical one
/// whose module ends in `:` renders as `a:::b`, which parses to a different
/// value (module `a`, name `:b`); an unqualified non-ASCII name.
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

/// For concrete names of every kind (canonical and not), parsing the
/// documented rendering (`name`, or `module::name`, built here) gives back
/// the same value exactly when `spec_round_trips` holds.
#[kani::proof]
#[kani::unwind(16)]
#[kani::stub(std::fmt::format, format_stub)]
fn rendering_round_trips_exactly_for_canonical_names() {
    for (module, name) in [
        (None, "x"),
        (None, ""),
        (None, "a::b"),
        (None, "\u{e9}"),
        (Some("MAIN"), "x"),
        (Some("\u{e9}"), ":b"),
        (Some("a"), "b:"),
        (Some("a:"), "b"),
        (Some(""), "b"),
        (Some("a"), ""),
        (Some("a::b"), "c"),
        (Some("a"), "b::c"),
    ] {
        let mut rendered = String::new();
        let q = match module {
            Some(module) => {
                rendered.push_str(module);
                rendered.push_str("::");
                QualifiedName::Qualified {
                    module: module.to_owned(),
                    name: name.to_owned(),
                }
            }
            None => QualifiedName::Unqualified(name.to_owned()),
        };
        rendered.push_str(name);
        let round_trips = parse_qualified_name(&rendered).as_ref().ok() == Some(&q);
        assert!(round_trips == spec_round_trips(&q));
    }
}
