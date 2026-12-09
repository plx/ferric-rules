//! Kani proof harnesses for `span` (`Position`, `Span`).
//!
//! What is proved, on the production code (all fields symbolic over their
//! whole type unless stated):
//!
//! - `position_new_is_the_start_of_a_file`: `Position::new()` and
//!   `Position::default()` are offset 0, line 1, column 1 (the documented
//!   1-indexed start).
//! - `advance_matches_spec`: `Position::advance(ch)` adds the UTF-8 length
//!   of `ch` (computed independently from the scalar value's range) to the
//!   offset; `'\n'` increments the line and resets the column to 1; every
//!   other character, `'\r'` included, increments the column and keeps the
//!   line; each addition saturates at the field's maximum (`u32::MAX` for
//!   line and column, `usize::MAX` for the offset), as documented
//!   [every `char`, every position].
//! - `advance_never_overflows`: `advance` never panics, and the line and
//!   column it returns are at least 1 whenever they were (the documented
//!   1-indexing survives every start, `u32::MAX` included) [every `char`,
//!   every position].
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

/// `a + b` capped at `max`, written without the standard library's
/// saturating arithmetic (the specification of each field of `advance`).
fn spec_capped_sum(a: u128, b: u128, max: u128) -> u128 {
    if a + b > max {
        max
    } else {
        a + b
    }
}

/// `advance` agrees with its documentation and the UTF-8 byte length, for
/// every `char` and every position: each field grows as documented and
/// stops at its maximum (`u32::MAX` for line and column, `usize::MAX` for
/// the offset) instead of overflowing. The capped sums are computed in
/// `u128`, where they cannot overflow.
#[kani::proof]
fn advance_matches_spec() {
    let before = any_position();
    let ch: char = kani::any();
    let len = spec_utf8_len(ch);

    let mut after = before;
    after.advance(ch);

    let line_max = u128::from(u32::MAX);
    let offset_max = usize::MAX as u128;
    assert_eq!(
        after.offset as u128,
        spec_capped_sum(before.offset as u128, len as u128, offset_max)
    );
    if ch == '\n' {
        assert_eq!(
            u128::from(after.line),
            spec_capped_sum(u128::from(before.line), 1, line_max)
        );
        assert_eq!(after.column, 1);
    } else {
        assert_eq!(after.line, before.line);
        assert_eq!(
            u128::from(after.column),
            spec_capped_sum(u128::from(before.column), 1, line_max)
        );
    }

    kani::cover!(ch == '\n');
    kani::cover!(ch == '\r');
    kani::cover!(len == 2);
    kani::cover!(len == 3);
    kani::cover!(len == 4 && before.column == u32::MAX - 1);
    kani::cover!(ch == '\n' && before.line == u32::MAX - 1);
    kani::cover!(ch == '\n' && before.line == u32::MAX);
    kani::cover!(ch != '\n' && before.column == u32::MAX);
    kani::cover!(len == 4 && before.offset == usize::MAX - 2);
}

/// `Position::advance` never panics, for every `char` and every position
/// (all three fields are public and nothing bounds them), and keeps a
/// 1-indexed line and column 1-indexed. Before the additions saturated, a
/// column (any character but `'\n'`) or line (`'\n'`) of `u32::MAX`, or an
/// offset within `len_utf8` of `usize::MAX`, overflowed: a panic in debug
/// builds and a wrap to column 0 in release builds. The lexer reached that
/// from the public API, since `lex_at` starts at a caller-supplied
/// line/column (see `lex_at_never_panics` in `lexer/kani_proofs.rs`):
/// `parse_sexprs_at("a", FileId(0), 1, u32::MAX)`,
/// `Engine::eval_str_at("1", 1, u32::MAX)` and `Engine::load_str_at`.
#[kani::proof]
fn advance_never_overflows() {
    let before = any_position();
    let ch: char = kani::any();
    let mut after = before;
    after.advance(ch);
    if before.line >= 1 && before.column >= 1 {
        assert!(after.line >= 1 && after.column >= 1);
    }
    kani::cover!(before.column == u32::MAX && after.column == u32::MAX);
    kani::cover!(before.line == u32::MAX && after.line == u32::MAX && ch == '\n');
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
