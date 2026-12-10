# Review instructions: `crates/ferric-rules-parser`

These checks add to the root `REVIEW.md` for changes under this directory. The
parser takes untrusted source text: lexer → S-expressions → Stage 2 typed
constructs.

## Treat as Important

- **Panics on source text.** Any `unwrap`, index or slice that source text can
  reach from `parse_sexprs`, `parse_sexprs_at`, `interpret_constructs` or
  `interpret_action_expr(s)` is Important. These entry points must return
  located `ParseError` / `InterpretError` values. The no-panic proptests only
  generate ASCII, so non-ASCII paths need explicit reasoning.
- **Stack safety.**
  - S-expression parsing and `SExpr`'s `Drop` are iterative.
  - Stage 2 recursion is safe only because every public entry point first calls
    `nesting_depth_violation()`. Trees can be built in code or deserialized, so
    the check cannot rely on the parser alone.

  Flag a new public Stage 2 entry point without that check, a raised
  `MAX_SEXPR_NESTING_DEPTH`, or a new deeply recursive type that relies on a
  derived `Drop`.
- **Span contract** (`span.rs`, `lexer.rs`).
  - `Position.offset` is a UTF-8 byte offset on a char boundary, and the
    column counts chars.
  - CR, LF and CRLF each end exactly one line, and positions saturate.
  - Consumers slice the source directly with span offsets: the CLI does this in
    its REPL, and `lex_at` promises it works. An offset off a char boundary
    therefore panics downstream.
- **Linear complexity.** Parsing is documented as O(source bytes + tokens).
  Flag re-lexing a prefix per form or cloning the source per token. This
  pattern once made the CLI O(N²).
- **No silent acceptance.** Malformed or unsupported syntax is rejected at its
  keyword with a located error. It is never accepted and dropped, or passed to
  the loader to produce a misleading diagnostic later. `defclass`,
  `definstances`, `defmessage-handler` and `logical` stay rejected unless
  implemented end to end.
- **Compact `?f:slot` references** are three lexer atoms. Operand lists go
  through `interpret_action_exprs` or the sequence helpers, never through a
  per-item `interpret_action_expr`.
- **AST serde shape is snapshot format.** `ActionExpr` (which embeds `Span`)
  and `LiteralValue` are stored in snapshots, inside deffunction and method
  bodies and queries. Renaming or removing a variant or field under
  `cfg_attr(feature = "serde")` needs the snapshot schema bump checklist in
  `crates/ferric-rules-runtime/REVIEW.md`.
- **CLIPS 6.30 numeric grammar.** Malformed number-like text is a SYMBOL, and
  out-of-range integers saturate. The numeric scanner is shared with the
  runtime's field scanner, so changing one side alone is a compatibility
  regression.

## Always check

- **Proof files.** Edits to `lexer.rs`, `numeric_scanner.rs`, `sexpr.rs`,
  `qualified_name.rs` or `span.rs` must keep the sibling `kani_proofs.rs` /
  `kani_refinement.rs` files and `verification/verus/numeric_scanner.rs` in
  step (see the root file's formal-verification rules).
- **Accept/reject changes.** Any change to what is accepted or rejected updates
  `docs/compatibility.md`: the pattern nesting restrictions, §16.11
  (Unsupported) and the lexer notes. It also updates the corpus `gap` entries.
  A gap that starts matching CLIPS fails the corpus test until its entry is
  removed.
- **Error message or span changes.** Gap observations store Ferric's exact
  located load errors, so expect `just compat-corpus` to need updates.
- **Re-exports.** Removing or renaming a re-export in `src/lib.rs` breaks
  `ferric_rules::parser`.

## Evidence required

- A stack-overflow or panic finding needs a concrete input that gets past the
  nesting-depth check and the entry-point validation.
