//! Kani proof harnesses for `span` (`Position`, `Span`).
//!
//! What is proved, on the production code (all fields symbolic over their
//! whole type unless stated):
//!
//! - `position_new_is_the_start_of_a_file`: `Position::new()` and
//!   `Position::default()` are offset 0, line 1, column 1 (the documented
//!   1-indexed start).
//! - `advance_matches_spec`: `Position::advance(ch)` adds exactly the UTF-8
//!   length of `ch` (computed independently from the scalar value's range) to
//!   the offset; `'\n'` increments the line and resets the column to 1; every
//!   other character, `'\r'` included, increments the column and keeps the
//!   line [every `char`, every position for which the result is
//!   representable].
//! - `advance_never_overflows`: **expected to fail** (a defect, see its
//!   doc): `advance` has no saturation, so a column or line of `u32::MAX`
//!   (or an offset within 4 of `usize::MAX`) overflows.
//! - `span_constructors_store_their_arguments`: `Span::new` and
//!   `Span::point` store exactly their arguments; a point is zero-width.
//! - `merge_takes_min_start_and_max_end`: `merge` returns the start with the
//!   smaller offset and the end with the larger offset (on equal offsets,
//!   those of the argument), keeps the receiver's file, covers both inputs,
//!   and keeps two well-formed spans (`start.offset <= end.offset`)
//!   well-formed.
//! - `merge_is_associative_and_idempotent`: full structural equality
//!   (offsets, lines, columns and file) for every triple of same-file spans.
//! - `merge_is_commutative_on_offsets`: offsets always commute; the whole
//!   span commutes when equal offsets imply equal positions (true of
//!   positions taken from one source text); a cover shows that without that
//!   hypothesis the tie-breaking can pick different line/column data.
//! - `merge_rejects_spans_from_different_files`: the documented same-file
//!   precondition of `merge` is enforced by its `debug_assert_eq!` (debug
//!   builds, which is how Kani compiles).
//!
//! `Span` has no `contains` method and neither type implements `Ord`, so the
//! "ordering laws" proved are those of `merge`, the only combining
//! operation: it is the (min, max) join on offsets.
//!
//! Gaps: `Display` is not checked: even with concrete `u32::MAX` values,
//! symbolic execution of the formatting machinery (`to_string`) ran for over
//! 6 minutes and 2 GB without finishing, so the harness was dropped. serde
//! derives are not checked.

use super::*;

/// A position with every field symbolic.
fn any_position() -> Position {
    Position {
        offset: kani::any(),
        line: kani::any(),
        column: kani::any(),
    }
}

/// A span with symbolic positions in the given file.
fn any_span_in(file_id: FileId) -> Span {
    Span {
        start: any_position(),
        end: any_position(),
        file_id,
    }
}

/// UTF-8 encoded length of a scalar value, from the encoding's ranges
/// (RFC 3629): one byte below U+0080, two below U+0800, three below
/// U+10000, four otherwise.
fn spec_utf8_len(ch: char) -> usize {
    let value = u32::from(ch);
    if value < 0x80 {
        1
    } else if value < 0x800 {
        2
    } else if value < 0x1_0000 {
        3
    } else {
        4
    }
}

/// `Position::new()` and `Position::default()` are the documented start of a
/// file: byte offset 0, line 1, column 1.
#[kani::proof]
fn position_new_is_the_start_of_a_file() {
    let start = Position {
        offset: 0,
        line: 1,
        column: 1,
    };
    assert_eq!(Position::new(), start);
    assert_eq!(Position::default(), start);
}

/// `advance` agrees with its documentation and the UTF-8 byte length, for
/// every `char` and every position where the advanced position is
/// representable (the complementary inputs are the overflow defect shown by
/// `advance_never_overflows`).
#[kani::proof]
fn advance_matches_spec() {
    let before = any_position();
    let ch: char = kani::any();
    let len = spec_utf8_len(ch);
    // Exactly the representable results; not a documented precondition.
    if ch == '\n' {
        kani::assume(before.line < u32::MAX && before.offset < usize::MAX);
    } else {
        kani::assume(before.column < u32::MAX && before.offset <= usize::MAX - len);
    }

    let mut after = before;
    after.advance(ch);

    assert_eq!(after.offset, before.offset + len);
    if ch == '\n' {
        assert_eq!(after.line, before.line + 1);
        assert_eq!(after.column, 1);
    } else {
        assert_eq!(after.line, before.line);
        assert_eq!(after.column, before.column + 1);
    }

    kani::cover!(ch == '\n');
    kani::cover!(ch == '\r');
    kani::cover!(len == 2);
    kani::cover!(len == 3);
    kani::cover!(len == 4 && before.column == u32::MAX - 1);
    kani::cover!(ch == '\n' && before.line == u32::MAX - 1);
}

/// **Expected to fail.** `Position::advance` uses unchecked `+=` on all three
/// fields, so advancing a position whose column (any character but `'\n'`)
/// or line (`'\n'`) is `u32::MAX`, or whose offset is within `len_utf8` of
/// `usize::MAX`, overflows: a panic in debug builds and a silent wrap (to
/// column 0, violating the documented 1-indexing) in release builds.
///
/// The fields are public and nothing documents a bound, and the lexer
/// reaches it from the public API: `lex_at` starts at a caller-supplied
/// line/column (see `lex_at_never_panics` in `lexer/kani_proofs.rs`), so
/// `ferric_rules_parser::parse_sexprs_at("a", FileId(0), 1, u32::MAX)` and
/// `Engine::eval_str_at("1", 1, u32::MAX)` /
/// `Engine::load_str_at(..)` panic with "attempt to add with overflow" in
/// debug builds. A source line of `u32::MAX` characters (or that many
/// lines) would do the same from `lex`.
#[kani::proof]
fn advance_never_overflows() {
    let mut position = any_position();
    let ch: char = kani::any();
    position.advance(ch);
}

/// `Span::new` and `Span::point` store their arguments; a point span is
/// zero-width and equals `Span::new(p, p, f)`.
#[kani::proof]
fn span_constructors_store_their_arguments() {
    let start = any_position();
    let end = any_position();
    let file_id = FileId(kani::any());
    let span = Span::new(start, end, file_id);
    assert_eq!(span.start, start);
    assert_eq!(span.end, end);
    assert_eq!(span.file_id, file_id);

    let point = Span::point(start, file_id);
    assert_eq!(point.start, start);
    assert_eq!(point.end, start);
    assert_eq!(point.file_id, file_id);
    assert_eq!(point, Span::new(start, start, file_id));
}

/// `a.merge(b)` (same file, as documented) starts at the start with the
/// smaller offset and ends at the end with the larger offset, choosing the
/// argument's position when the offsets are equal; it keeps `a`'s file,
/// covers both spans, and is well-formed when both inputs are.
#[kani::proof]
fn merge_takes_min_start_and_max_end() {
    let file_id = FileId(kani::any());
    let a = any_span_in(file_id);
    let b = any_span_in(file_id);
    let merged = a.merge(b);

    let expected_start = if a.start.offset < b.start.offset {
        a.start
    } else {
        b.start
    };
    let expected_end = if a.end.offset > b.end.offset {
        a.end
    } else {
        b.end
    };
    assert_eq!(merged.start, expected_start);
    assert_eq!(merged.end, expected_end);
    assert_eq!(merged.file_id, file_id);

    // Offsets are exactly the min / max (the join on offsets).
    assert_eq!(merged.start.offset, a.start.offset.min(b.start.offset));
    assert_eq!(merged.end.offset, a.end.offset.max(b.end.offset));
    // The merged span covers both inputs.
    assert!(merged.start.offset <= a.start.offset && merged.start.offset <= b.start.offset);
    assert!(merged.end.offset >= a.end.offset && merged.end.offset >= b.end.offset);
    // Well-formed inputs give a well-formed result.
    if a.start.offset <= a.end.offset && b.start.offset <= b.end.offset {
        assert!(merged.start.offset <= merged.end.offset);
    }

    kani::cover!(a.start.offset < b.start.offset && a.end.offset > b.end.offset);
    kani::cover!(a.start.offset > b.start.offset && a.end.offset < b.end.offset);
    kani::cover!(a.start.offset == b.start.offset && a.start != b.start);
    kani::cover!(a.end.offset == b.end.offset && a.end != b.end);
}

/// `merge` is associative and idempotent as whole structures (offsets,
/// lines, columns and file), for every triple of spans of one file.
#[kani::proof]
fn merge_is_associative_and_idempotent() {
    let file_id = FileId(kani::any());
    let a = any_span_in(file_id);
    let b = any_span_in(file_id);
    let c = any_span_in(file_id);

    assert_eq!(a.merge(b).merge(c), a.merge(b.merge(c)));
    assert_eq!(a.merge(a), a);

    kani::cover!(a.start.offset == b.start.offset && b.start.offset == c.start.offset);
    kani::cover!(a.start.offset > b.start.offset && b.start.offset > c.start.offset);
    kani::cover!(a.end.offset < c.end.offset && b.end.offset < c.end.offset);
}

/// `merge` commutes on offsets for every pair of same-file spans, and commutes
/// as a whole structure whenever equal offsets imply equal positions (true
/// for positions taken from one source text, where the offset determines
/// line and column) for the two start positions and the two end positions.
/// The last cover shows the hypothesis is needed.
#[kani::proof]
fn merge_is_commutative_on_offsets() {
    let file_id = FileId(kani::any());
    let a = any_span_in(file_id);
    let b = any_span_in(file_id);
    let ab = a.merge(b);
    let ba = b.merge(a);

    assert_eq!(ab.start.offset, ba.start.offset);
    assert_eq!(ab.end.offset, ba.end.offset);

    // Equal offsets imply equal positions, for the two pairs merge compares.
    let consistent = |p: Position, q: Position| p.offset != q.offset || p == q;
    let all_consistent = consistent(a.start, b.start) && consistent(a.end, b.end);
    if all_consistent {
        assert_eq!(ab, ba);
    }

    kani::cover!(all_consistent && a.start.offset == b.start.offset);
    kani::cover!(all_consistent && a.start.offset != b.start.offset);
    kani::cover!(!all_consistent && ab != ba);
}

/// `merge` documents that both spans come from the same file and enforces it
/// with `debug_assert_eq!`; Kani compiles with debug assertions, so merging
/// spans of different files panics. The cover after the call must be
/// reported UNREACHABLE (`should_panic` alone only shows that some input
/// panics).
#[kani::proof]
#[kani::should_panic]
fn merge_rejects_spans_from_different_files() {
    let a = any_span_in(FileId(kani::any()));
    let b = any_span_in(FileId(kani::any()));
    kani::assume(a.file_id != b.file_id);
    kani::cover!(
        a.file_id != b.file_id,
        "spans of different files reach merge"
    );
    let _ = a.merge(b);
    kani::cover!(true, "merge returned for spans of different files");
}
