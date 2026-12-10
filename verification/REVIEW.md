# Review instructions: `verification/`

These checks add to the root `REVIEW.md` for changes to the Verus models under
this directory. The Kani harnesses live inside the crates
(`src/**/kani_proofs.rs` and `src/**/kani_refinement.rs`), so the rules for them
are in the root file's "Formal verification" bullet under "Always check
(repo-wide)".

CI runs neither Kani nor Verus, so review is the only gate. Treat any change
that makes `docs/verification.md` (or a model's header comment) claim more than
is actually proved as Important: a false claim of formal assurance is worse than
none.

## Treat as Important

- **Unsound shortcuts.** Flag any new `assume`, `admit`, `assume_specification`,
  `external_body`, `external` or `exec_allows_no_decreases_clause`. The only
  sanctioned exceptions are the two wrappers marked `// TRUSTED:` (in
  `sequence_match.rs` and `numeric_scanner.rs`). Anything new must be justified
  and added to the trusted base in `docs/verification.md`.
- **Overclaims.** A model's header comment, its "N functions verified" count, or
  a `docs/verification.md` table that claims more than the model's protocol and
  preconditions actually establish.
- **Model drift.** A model that no longer mirrors the production code it cites.
  - Models cite production `file:line` locations in core, in runtime
    (`engine.rs`, `loader.rs`, `evaluator.rs`, `source_limits.rs`,
    `field_scanner.rs`) and in the parser (`numeric_scanner.rs`, `lexer.rs`).
  - When the cited function's branch structure changes, the model must change in
    the same PR (`docs/verification.md`, "Adding or changing a proof").
- **Broken refinement pairs.** Where a Verus exec function is paired with a Kani
  refinement harness (the `mod model` transcription in `kani_refinement.rs`),
  the two are kept line for line by inspection and must change together.
- **Changed protocol assumptions.** The "Caller protocol" preconditions of the
  `*_memory.rs` models, and the node-protocol sections of `support_counting.rs`,
  must still match what `rete.rs` does. They name the `rete.rs` call sites that
  discharge them, for example `negative_right_activate` calling
  `remove_unblocked` before `add_blocker`.
- **Vacuous or weak theorems.** A `requires` that may be unsatisfiable, or an
  `ensures` weak enough that a plausible production bug still verifies. Where a
  file has non-vacuity witnesses (`example_*` / `witness_*` lemmas), a new or
  changed theorem stays instantiated by one. Specifications are written from
  documentation, never copied from the exec code they constrain
  (`docs/verification.md`, "Independent oracles").

## Always check

- **Bookkeeping.** Each change updates whichever of these the model has:
  - a header "N functions verified" count (today only `support_counting.rs` has
    one);
  - the header's "What is proved", trusted base and known gaps;
  - the `docs/verification.md` tables.
- **Tool upgrades.** A model change made for a new Verus release comes with the
  `VERUS_RELEASE` bump in `scripts/install-verification-tools.sh` and updates
  the Verus version named in the trusted base (today in `support_counting.rs`).
- **Verification output.** Ask for `just verify-verus` output, since CI will not
  produce it.

## Evidence required

- A "stale model" finding must cite the model function, the production location
  it cites, and the production branch that now differs.
- A "vacuous" or "weak proof" finding must name a concrete mutation of the
  production code that the proof would fail to catch.
