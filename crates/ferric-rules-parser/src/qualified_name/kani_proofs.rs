//! Kani proof harnesses for `qualified_name` (see docs/verification.md).
//!
//! What is proved, on the production code (inputs are the static literal
//! tables below; every string in them is checked):
//!
//! - `parse_accepts_documented_grammar_{0,1,2,3}`: for every string of at
//!   most 4 characters over `{':', 'a', 'é'}` (121 strings) that the
//!   documented grammar accepts (`spec_parse`: no `::` gives
//!   `Unqualified(s)`, the empty string included; exactly one `::`, counted
//!   without overlap, with non-empty text on both sides gives
//!   `Qualified { module, name }` split there), `parse_qualified_name`
//!   returns exactly the grammar's value and the accessors agree with it
//!   (100 strings accepted, 6 of them qualified). This pins down the
//!   separator rules on this domain: a `:` next to the separator belongs to
//!   the local name (`a:::` is `Qualified { module: "a", name: ":" }`,
//!   because "`::` must appear exactly once" holds with non-overlapping
//!   counting), and the split is at a byte offset (`é::é`).
//! - `text_round_trip_{qualified_M_N,unqualified_N}` (56 harnesses): the
//!   documented text form of a value (`name`, or `MODULE::name`) parses
//!   back to the same value exactly when the value is unambiguous: an
//!   unqualified name without `::`, or non-empty module and name parts
//!   without `::` whose module does not end with `:`. Checked for every
//!   value whose parts are strings of `PARTS` (at most 2 characters over
//!   `{':', 'a'}`): 21 values round-trip; 4 parse to a different value
//!   (for example module `a:` and name `a`, text `a:::a`, parse as module
//!   `a` and name `:a`), so formatting is not injective on values built
//!   directly; for the other 31 the grammar rejects the text. (By the
//!   grammar, every value the parser returns is unambiguous and its text
//!   form is the input, so parsed names round-trip.)
//!
//! `parse_qualified_name` is `s.parse()` (the `FromStr` impl) and
//! `TryFrom<&str>` is `value.parse()` (qualified_name.rs:93, 109), so these
//! results hold for all three entry points. (A harness comparing the three
//! on two names in a loop ran out of memory after 480 s: the loop merges
//! the results, which makes the error path and its `format!` reachable.)
//!
//! Not proved:
//!
//! - Rejection. Production builds its error messages with `format!`, and
//!   Kani 0.68 cannot execute `format!` here: `parse_qualified_name("::")`
//!   alone ran out of memory (7 GB) after 351 s at unwind 5 (446 s at
//!   unwind 8), exploring every formatting function reachable through the
//!   formatter's function pointers. So the 21 strings of `NAMES` and the 31
//!   texts of `JOINED` that the grammar rejects are not run through
//!   production, and neither that malformed names are rejected nor which
//!   message they get is proved.
//! - `Display`. Kani reports a counterexample to
//!   `Qualified { module: "a:", name: "a" }.to_string() == "a:::a"` whose
//!   concrete-playback test takes no inputs, while running the same code
//!   natively yields `a:::a` (and every value of `PARTS` formats as
//!   documented natively); the counterexample is spurious, so `Display`
//!   assertions are not used and `Display` is not proved (the round trip
//!   above is stated on the documented text form).
//! - Strings built at run time: CBMC does not resolve bytes read back from
//!   heap strings, so with run-time-built inputs the error branches (and
//!   `format!`) become reachable; an enumeration over such strings did not
//!   finish within 10 minutes. Hence the generated literal tables, and no
//!   symbolic contents or lengths.

use super::*;

/// Text every `format!` produces under the formatting stub.
const FORMATTED: &str = "#";

/// TRUSTED stub for `std::fmt::format` (the function behind `format!`):
/// returns `FORMATTED`. In `FromStr for QualifiedName`, `format!` only
/// builds the text of an `Err` (qualified_name.rs:67, 71-73, 77-79), after
/// the decision to reject is made, so which inputs are accepted, the
/// accepted values and the `Ok`/`Err` outcome are unaffected; the error
/// text is what is not checked (see the module doc). Without the stub,
/// `parse_qualified_name("::")` alone ran out of memory (see the module
/// doc).
#[allow(dead_code)] // named only in `#[kani::stub]` attributes
fn stub_format(_args: std::fmt::Arguments<'_>) -> String {
    String::from(FORMATTED)
}

/// Every string of at most 4 characters over `{':', 'a', 'é'}`, as
/// static literals (see the module doc for why they are not built at run
/// time).
const NAMES: [&str; 121] = [
    "",
    ":",
    "a",
    "\u{e9}",
    "::",
    ":a",
    ":\u{e9}",
    "a:",
    "aa",
    "a\u{e9}",
    "\u{e9}:",
    "\u{e9}a",
    "\u{e9}\u{e9}",
    ":::",
    "::a",
    "::\u{e9}",
    ":a:",
    ":aa",
    ":a\u{e9}",
    ":\u{e9}:",
    ":\u{e9}a",
    ":\u{e9}\u{e9}",
    "a::",
    "a:a",
    "a:\u{e9}",
    "aa:",
    "aaa",
    "aa\u{e9}",
    "a\u{e9}:",
    "a\u{e9}a",
    "a\u{e9}\u{e9}",
    "\u{e9}::",
    "\u{e9}:a",
    "\u{e9}:\u{e9}",
    "\u{e9}a:",
    "\u{e9}aa",
    "\u{e9}a\u{e9}",
    "\u{e9}\u{e9}:",
    "\u{e9}\u{e9}a",
    "\u{e9}\u{e9}\u{e9}",
    "::::",
    ":::a",
    ":::\u{e9}",
    "::a:",
    "::aa",
    "::a\u{e9}",
    "::\u{e9}:",
    "::\u{e9}a",
    "::\u{e9}\u{e9}",
    ":a::",
    ":a:a",
    ":a:\u{e9}",
    ":aa:",
    ":aaa",
    ":aa\u{e9}",
    ":a\u{e9}:",
    ":a\u{e9}a",
    ":a\u{e9}\u{e9}",
    ":\u{e9}::",
    ":\u{e9}:a",
    ":\u{e9}:\u{e9}",
    ":\u{e9}a:",
    ":\u{e9}aa",
    ":\u{e9}a\u{e9}",
    ":\u{e9}\u{e9}:",
    ":\u{e9}\u{e9}a",
    ":\u{e9}\u{e9}\u{e9}",
    "a:::",
    "a::a",
    "a::\u{e9}",
    "a:a:",
    "a:aa",
    "a:a\u{e9}",
    "a:\u{e9}:",
    "a:\u{e9}a",
    "a:\u{e9}\u{e9}",
    "aa::",
    "aa:a",
    "aa:\u{e9}",
    "aaa:",
    "aaaa",
    "aaa\u{e9}",
    "aa\u{e9}:",
    "aa\u{e9}a",
    "aa\u{e9}\u{e9}",
    "a\u{e9}::",
    "a\u{e9}:a",
    "a\u{e9}:\u{e9}",
    "a\u{e9}a:",
    "a\u{e9}aa",
    "a\u{e9}a\u{e9}",
    "a\u{e9}\u{e9}:",
    "a\u{e9}\u{e9}a",
    "a\u{e9}\u{e9}\u{e9}",
    "\u{e9}:::",
    "\u{e9}::a",
    "\u{e9}::\u{e9}",
    "\u{e9}:a:",
    "\u{e9}:aa",
    "\u{e9}:a\u{e9}",
    "\u{e9}:\u{e9}:",
    "\u{e9}:\u{e9}a",
    "\u{e9}:\u{e9}\u{e9}",
    "\u{e9}a::",
    "\u{e9}a:a",
    "\u{e9}a:\u{e9}",
    "\u{e9}aa:",
    "\u{e9}aaa",
    "\u{e9}aa\u{e9}",
    "\u{e9}a\u{e9}:",
    "\u{e9}a\u{e9}a",
    "\u{e9}a\u{e9}\u{e9}",
    "\u{e9}\u{e9}::",
    "\u{e9}\u{e9}:a",
    "\u{e9}\u{e9}:\u{e9}",
    "\u{e9}\u{e9}a:",
    "\u{e9}\u{e9}aa",
    "\u{e9}\u{e9}a\u{e9}",
    "\u{e9}\u{e9}\u{e9}:",
    "\u{e9}\u{e9}\u{e9}a",
    "\u{e9}\u{e9}\u{e9}\u{e9}",
];

/// Every string of at most 2 characters over `{':', 'a'}`.
const PARTS: [&str; 7] = ["", ":", "a", "::", ":a", "a:", "aa"];

/// `JOINED[m][n]` is `PARTS[m]`, then `::`, then `PARTS[n]`.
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

/// Non-overlapping, left-to-right occurrences of the two-byte separator
/// `::`, as the documented rule "`::` must appear exactly once" counts
/// them: returns (number of occurrences, start of the first one).
fn spec_separators(bytes: &[u8]) -> (usize, Option<usize>) {
    let mut count = 0;
    let mut first = None;
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b':' && bytes[i + 1] == b':' {
            if first.is_none() {
                first = Some(i);
            }
            count += 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    (count, first)
}

/// What the documented grammar (module doc and the doc of
/// `parse_qualified_name`) makes of a text.
#[derive(Clone, Copy, PartialEq)]
enum Spec {
    /// No `::`: the whole text is an unqualified name (the empty text
    /// included).
    Unqualified,
    /// Exactly one `::` (non-overlapping count), starting at byte `at`, with
    /// non-empty text on both sides: `MODULE::name` split there.
    Qualified { at: usize },
    /// An empty module part, an empty local part, or more than one `::`.
    Rejected,
}

fn spec_parse(bytes: &[u8]) -> Spec {
    match spec_separators(bytes) {
        (_, None) => Spec::Unqualified,
        (1, Some(at)) if at > 0 && at + 2 < bytes.len() => Spec::Qualified { at },
        _ => Spec::Rejected,
    }
}

/// Checks that `parse_qualified_name(s)` returns exactly what the grammar
/// accepts `s` as (`spec`, not `Rejected`), and that the accessors agree
/// with the variant.
fn check_accepted(s: &'static str, spec: Spec) {
    let parsed = parse_qualified_name(s);
    let Ok(value) = &parsed else {
        panic!("a name the grammar accepts must parse");
    };
    match (value, spec) {
        (QualifiedName::Unqualified(name), Spec::Unqualified) => {
            assert!(name == s);
            assert!(!value.is_qualified() && value.module_name().is_none());
            assert!(std::ptr::eq(value.local_name(), name.as_str()));
        }
        (QualifiedName::Qualified { module, name }, Spec::Qualified { at }) => {
            assert!(module == &s[..at]);
            assert!(name == &s[at + 2..]);
            assert!(value.is_qualified());
            assert!(value
                .module_name()
                .is_some_and(|m| std::ptr::eq(m, module.as_str())));
            assert!(std::ptr::eq(value.local_name(), name.as_str()));
        }
        _ => panic!("the parse must have the variant the grammar gives"),
    }
}

/// Checks that `parse_qualified_name(s)` rejects `s` (the grammar's
/// `Rejected`). The error text is built by `format!`, stubbed to
/// `FORMATTED` (see the module doc), so only the `Err` is checked.
fn check_rejected(s: &'static str) {
    let parsed = parse_qualified_name(s);
    assert!(parsed.is_err());
    std::mem::forget(parsed);
}

/// Checks every string of `NAMES[from..to]`: those the grammar accepts with
/// `check_accepted`, those it rejects with `check_rejected`. Returns
/// (accepted, qualified).
fn check_grammar_range(from: usize, to: usize) -> (usize, usize) {
    let mut accepted = 0;
    let mut qualified = 0;
    let mut i = from;
    while i < to {
        let spec = spec_parse(NAMES[i].as_bytes());
        if spec == Spec::Rejected {
            check_rejected(NAMES[i]);
        } else {
            check_accepted(NAMES[i], spec);
            accepted += 1;
            qualified += usize::from(matches!(spec, Spec::Qualified { .. }));
        }
        i += 1;
    }
    (accepted, qualified)
}

macro_rules! grammar_harnesses {
    ($($name:ident: $from:literal .. $to:literal => $accepted:literal, $qualified:literal;)*) => {$(
        /// `check_grammar_range` on one quarter of `NAMES`: every string the
        /// documented grammar accepts parses to exactly the grammar's value,
        /// and every string it rejects is rejected. The four harnesses
        /// together cover all 121 strings (100 accepted, 6 of them
        /// qualified, 21 rejected; among them `a:::` is `Qualified { module:
        /// "a", name: ":" }`, a `:` adjacent to the separator belonging to
        /// the local name, `é::é` splits at byte 2, not at character 1, the
        /// empty string is `Unqualified("")`, and `::`, `::a`, `a::`,
        /// `:::a` and `::::` are rejected).
        #[kani::proof]
        #[kani::unwind(33)]
        #[kani::stub(std::fmt::format, stub_format)]
        fn $name() {
            let (accepted, qualified) = check_grammar_range($from, $to);
            assert!(accepted == $accepted && qualified == $qualified);
        }
    )*};
}

grammar_harnesses! {
    parse_accepts_documented_grammar_0: 0..31 => 26, 0;
    parse_accepts_documented_grammar_1: 31..61 => 18, 0;
    parse_accepts_documented_grammar_2: 61..91 => 28, 3;
    parse_accepts_documented_grammar_3: 91..121 => 28, 3;
}

/// `parse_qualified_name` on a symbolic string of exactly `N` bytes over
/// `{':', 'a'}` returns exactly what `spec_parse` gives: `Unqualified` of
/// the whole text, `Qualified` split at the grammar's separator, or an
/// error. Returns the grammar's verdict (for covers).
fn check_symbolic<const N: usize>() -> Spec {
    let bytes: [u8; N] = kani::any();
    let mut i = 0;
    while i < N {
        kani::assume(bytes[i] == b':' || bytes[i] == b'a');
        i += 1;
    }
    let text = std::str::from_utf8(&bytes).expect("ASCII is UTF-8");
    let spec = spec_parse(&bytes);
    let parsed = parse_qualified_name(text);
    match (&parsed, spec) {
        (Ok(QualifiedName::Unqualified(name)), Spec::Unqualified) => {
            assert!(name.as_bytes() == bytes.as_slice());
        }
        (Ok(QualifiedName::Qualified { module, name }), Spec::Qualified { at }) => {
            assert!(module.as_bytes() == &bytes[..at]);
            assert!(name.as_bytes() == &bytes[at + 2..]);
        }
        (Err(_), Spec::Rejected) => {}
        _ => panic!("the parse must be what the grammar gives"),
    }
    std::mem::forget(parsed);
    spec
}

macro_rules! symbolic_harnesses {
    ($($name:ident: $n:literal;)*) => {$(
        /// `check_symbolic` on every string of exactly this many bytes over
        /// `{':', 'a'}`.
        #[kani::proof]
        #[kani::unwind(9)]
        #[kani::stub(std::fmt::format, stub_format)]
        fn $name() {
            let spec = check_symbolic::<$n>();
            kani::cover!(spec == Spec::Unqualified);
            kani::cover!(matches!(spec, Spec::Qualified { at } if at + 3 == $n));
            kani::cover!(matches!(spec, Spec::Qualified { at: 1 }));
            kani::cover!(spec == Spec::Rejected);
        }
    )*};
}

symbolic_harnesses! {
    parse_matches_grammar_symbolic_5: 5;
}

/// Whether `s` contains `::` anywhere.
fn has_separator(s: &str) -> bool {
    spec_separators(s.as_bytes()).0 > 0
}

/// The documented text form of a value (`name`, or `MODULE::name`, which is
/// what `Display` writes) parses back to the same value exactly when the
/// value is unambiguous:
///
/// - `Unqualified(name)`: `name` contains no `::`;
/// - `Qualified { module, name }`: both parts are non-empty, neither
///   contains `::`, and `module` does not end with `:` (otherwise the first
///   `::` of `module:::name` lies inside the text of `module`).
///
/// `module` is `PARTS[m]`, or the value is unqualified when `m` is
/// `PARTS.len()`; the local name is `PARTS[n]`. When the grammar accepts the
/// text, production parses it to the grammar's value (`check_accepted`),
/// which equals the original exactly when unambiguous; when the grammar
/// rejects the text, production rejects it (`check_rejected`), so the value
/// does not round-trip. Returns whether the text was accepted and whether
/// the value round-tripped.
fn check_text_round_trip(m: usize, n: usize) -> (bool, bool) {
    let name = PARTS[n];
    let (value, text, unambiguous) = if m == PARTS.len() {
        let value = QualifiedName::Unqualified(name.to_string());
        (value, name, !has_separator(name))
    } else {
        let module = PARTS[m];
        let unambiguous = !module.is_empty()
            && !name.is_empty()
            && !has_separator(module)
            && !has_separator(name)
            && module.as_bytes()[module.len() - 1] != b':';
        let value = QualifiedName::Qualified {
            module: module.to_string(),
            name: name.to_string(),
        };
        (value, JOINED[m][n], unambiguous)
    };
    let spec = spec_parse(text.as_bytes());
    if spec == Spec::Rejected {
        assert!(!unambiguous);
        check_rejected(text);
        std::mem::forget(value);
        return (false, false);
    }
    check_accepted(text, spec);
    let same = parse_qualified_name(text).as_ref() == Ok(&value);
    assert!(same == unambiguous);
    (true, same)
}

macro_rules! text_round_trip_harnesses {
    ($($name:ident: $m:literal, $n:literal => $parsed:literal, $same:literal;)*) => {$(
        /// `check_text_round_trip` for one value.
        #[kani::proof]
        #[kani::unwind(8)]
        #[kani::stub(std::fmt::format, stub_format)]
        fn $name() {
            assert!(check_text_round_trip($m, $n) == ($parsed, $same));
        }
    )*};
}

text_round_trip_harnesses! {
    text_round_trip_qualified_0_0: 0, 0 => false, false;
    text_round_trip_qualified_1_0: 1, 0 => false, false;
    text_round_trip_qualified_2_0: 2, 0 => false, false;
    text_round_trip_qualified_3_0: 3, 0 => false, false;
    text_round_trip_qualified_4_0: 4, 0 => false, false;
    text_round_trip_qualified_5_0: 5, 0 => true, false;
    text_round_trip_qualified_6_0: 6, 0 => false, false;
    text_round_trip_unqualified_0: 7, 0 => true, true;
    text_round_trip_qualified_0_1: 0, 1 => false, false;
    text_round_trip_qualified_1_1: 1, 1 => false, false;
    text_round_trip_qualified_2_1: 2, 1 => true, true;
    text_round_trip_qualified_3_1: 3, 1 => false, false;
    text_round_trip_qualified_4_1: 4, 1 => true, true;
    text_round_trip_qualified_5_1: 5, 1 => false, false;
    text_round_trip_qualified_6_1: 6, 1 => true, true;
    text_round_trip_unqualified_1: 7, 1 => true, true;
    text_round_trip_qualified_0_2: 0, 2 => false, false;
    text_round_trip_qualified_1_2: 1, 2 => false, false;
    text_round_trip_qualified_2_2: 2, 2 => true, true;
    text_round_trip_qualified_3_2: 3, 2 => false, false;
    text_round_trip_qualified_4_2: 4, 2 => true, true;
    text_round_trip_qualified_5_2: 5, 2 => true, false;
    text_round_trip_qualified_6_2: 6, 2 => true, true;
    text_round_trip_unqualified_2: 7, 2 => true, true;
    text_round_trip_qualified_0_3: 0, 3 => false, false;
    text_round_trip_qualified_1_3: 1, 3 => false, false;
    text_round_trip_qualified_2_3: 2, 3 => false, false;
    text_round_trip_qualified_3_3: 3, 3 => false, false;
    text_round_trip_qualified_4_3: 4, 3 => false, false;
    text_round_trip_qualified_5_3: 5, 3 => false, false;
    text_round_trip_qualified_6_3: 6, 3 => false, false;
    text_round_trip_unqualified_3: 7, 3 => false, false;
    text_round_trip_qualified_0_4: 0, 4 => false, false;
    text_round_trip_qualified_1_4: 1, 4 => false, false;
    text_round_trip_qualified_2_4: 2, 4 => true, true;
    text_round_trip_qualified_3_4: 3, 4 => false, false;
    text_round_trip_qualified_4_4: 4, 4 => true, true;
    text_round_trip_qualified_5_4: 5, 4 => false, false;
    text_round_trip_qualified_6_4: 6, 4 => true, true;
    text_round_trip_unqualified_4: 7, 4 => true, true;
    text_round_trip_qualified_0_5: 0, 5 => false, false;
    text_round_trip_qualified_1_5: 1, 5 => false, false;
    text_round_trip_qualified_2_5: 2, 5 => true, true;
    text_round_trip_qualified_3_5: 3, 5 => false, false;
    text_round_trip_qualified_4_5: 4, 5 => true, true;
    text_round_trip_qualified_5_5: 5, 5 => true, false;
    text_round_trip_qualified_6_5: 6, 5 => true, true;
    text_round_trip_unqualified_5: 7, 5 => true, true;
    text_round_trip_qualified_0_6: 0, 6 => false, false;
    text_round_trip_qualified_1_6: 1, 6 => false, false;
    text_round_trip_qualified_2_6: 2, 6 => true, true;
    text_round_trip_qualified_3_6: 3, 6 => false, false;
    text_round_trip_qualified_4_6: 4, 6 => true, true;
    text_round_trip_qualified_5_6: 5, 6 => true, false;
    text_round_trip_qualified_6_6: 6, 6 => true, true;
    text_round_trip_unqualified_6: 7, 6 => true, true;
}
