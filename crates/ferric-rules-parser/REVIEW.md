# Review instructions: `crates/ferric-rules-parser`

These checks add to the root `REVIEW.md` for changes under this directory. The
parser takes untrusted source text: lexer → S-expressions → Stage 2 typed
constructs.

## Treat as Important

- **Panics on source text.** Any `unwrap`, index or slice that source text can
  reach from `lex`, `parse_sexprs`, `parse_sexprs_at`, `parse_first_sexpr` (used
  by runtime `eval` / `build`), `parse_qualified_name`, `interpret_constructs`
  or `interpret_action_expr(s)` is Important. These entry points return errors
  instead of panicking, and the parse and interpret ones return located
  `ParseError` / `InterpretError` values. The no-panic proptests only generate
  ASCII, so non-ASCII paths need explicit reasoning.
- **Stack safety.**
  - S-expression parsing and `SExpr`'s `Drop` are iterative.
  - Stage 2 recursion is safe only because every public entry point first calls
    `nesting_depth_violation()`. Trees can be built in code or deserialized, so
    the check cannot rely on the parser alone.

  Flag a new public Stage 2 entry point without that check, a raised
  `MAX_SEXPR_NESTING_DEPTH`, or a new deeply recursive type that relies on a
  derived `Drop`.

- **Span contract** (`span.rs`, `lexer.rs`).
  - `Position.offset` is a UTF-8 byte offset on a char boundary, and the column
    counts chars.
  - CR, LF and CRLF each end exactly one line, and positions saturate.
  - Consumers slice the source directly with span offsets: the CLI does this in
    its REPL, and `lex_at` promises it works. An offset off a char boundary
    therefore panics downstream.
- **Linear complexity.** Parsing is documented as O(source bytes + tokens). Flag
  re-lexing a prefix per form or cloning the source per token. This pattern once
  made the CLI O(N²).
- **No silent acceptance.** Malformed or unsupported syntax is rejected at its
  keyword with a located error. It is never accepted and dropped, or passed to
  the loader to produce a misleading diagnostic later. `defclass`,
  `definstances` and `defmessage-handler` stay rejected in Stage 2 unless
  implemented end to end. `logical` is the exception: Stage 2 builds
  `Pattern::Logical` and the runtime loader rejects it
  (`reject_logical_conditions`). Without that loader check, `logical` would
  compile as a plain conjunction.
- **`=`, `:`, `<-` and `=>` are symbols.** The lexer follows CLIPS's `GetToken` and
  gives them no token of their own. Stage 2 gives them their meaning only where
  CLIPS does (`introduced_call`, `asserted_values`, `interpret_sequence`), and
  elsewhere they are values and names.
- **Compact `?f:slot` references** are one variable atom, which
  `interpret_variable_read` splits at its first colon. A place that names a
  variable, such as a `bind` target, uses the whole name. A loop over a variable
  named like that reads it by the whole name in its body (`bind_loop_variable`).
- **AST serde shape is snapshot format.** `ActionExpr` (which embeds `Span`) and
  `LiteralValue` are stored in snapshots, inside deffunction and method bodies
  and queries. Adding a field, or removing, renaming or retyping a variant or
  field, under `cfg_attr(feature = "serde")` needs the snapshot schema bump
  checklist in `crates/ferric-rules-runtime/REVIEW.md`.
- **CLIPS 6.30 numeric grammar.** Malformed number-like text is a SYMBOL, and
  out-of-range integers saturate. The numeric scanner is shared with the
  runtime's field scanner, so changing one side alone is a compatibility
  regression.
- **List spans enclose their items.** Every list, closed or left unclosed at end
  of input, starts at its `(` and ends at its `)`, at its last item's end, or
  right after an empty `(` (the `lists_enclose_their_items` proptest in
  `sexpr.rs`). The CLI's `located_source` slices each form's text by its span,
  so a span that stops short truncates the form handed to the engine.

## Always check

- **Proof files.** Edits to `lexer.rs`, `numeric_scanner.rs`, `sexpr.rs`,
  `qualified_name.rs` or `span.rs` must keep the sibling `kani_proofs.rs` /
  `kani_refinement.rs` files, `verification/verus/numeric_scanner.rs`, and the
  runtime harnesses that run parser code
  (`crates/ferric-rules-runtime/src/field_scanner/kani_proofs.rs` and
  `crates/ferric-rules-runtime/src/qualified_name/kani_proofs.rs`) in step (see
  the root file's formal-verification rules).
- **Accept/reject changes.** Any change to what is accepted or rejected updates
  the matching part of `docs/compatibility.md` ("Pattern Nesting Restrictions",
  §16.11 "Unsupported Features", or the source-lexer paragraphs under "String /
  Symbol Functions") and any affected `gap` entry in
  `tests/clips_compat/corpus/manifest.json`. A gap that starts matching CLIPS
  fails the corpus test until its entry is removed.
- **Error message or span changes.** Gap observations store Ferric's exact
  located load errors, so `//crates/ferric-rules:compat_corpus` fails until the affected
  `observed` entries in `tests/clips_compat/corpus/manifest.json` are updated by
  hand.
- **Re-exports.** Removing or renaming a re-export in `src/lib.rs` breaks
  `ferric_rules::parser`.

## Evidence required

- A stack-overflow or panic finding needs a concrete input that gets past the
  nesting-depth check and the entry-point validation.
