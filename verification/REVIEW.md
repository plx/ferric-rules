# Review instructions: `verification/`

These checks add to the root `REVIEW.md` for changes to the Verus models under
this directory. The Kani harnesses live inside the crates
(`src/**/kani_proofs.rs` and `src/**/kani_refinement.rs`), so the rules for
them are in the root file's "Formal verification" section.

CI runs neither Kani nor Verus, so review is the only gate. Treat any change
that makes `docs/verification.md` (or a model's header comment) claim more than
is actually proved as Important: a false claim of formal assurance is worse
than none.

## Treat as Important

- **Unsound shortcuts.** Flag any new `assume`, `admit`, `assume_specification`
  or `external_body`. The only sanctioned exceptions are the two wrappers marked
  `// TRUSTED:` (in `sequence_match.rs` and `numeric_scanner.rs`). Anything new
  must be justified and added to the trusted base in `docs/verification.md`.
- **Overclaims.** A model's header comment, its "N functions verified" count,
  or a `docs/verification.md` table that claims more than the model's protocol
  and preconditions actually establish.
- **Model drift.** A model that no longer mirrors the production code it cites.
  - Models cite production `file:line` locations, in core and also in runtime
    (`engine.rs`, `loader.rs`, `evaluator.rs`).
  - When the cited function's branch structure changes, the model must change
    in the same PR (`docs/verification.md`, "Adding or changing a proof").
- **Broken refinement pairs.** Where a Verus exec function is paired with a
  Kani refinement harness (the `mod model` transcription in
  `kani_refinement.rs`), the two are kept line for line by inspection and must
  change together.
- **Changed calling protocol.** If `rete.rs` changes how it calls a memory
  operation, recheck the protocol the models assume
  (`support_counting.rs` and the `*_memory.rs` models). For example,
  `add_blocker` callers must insert facts in assertion order.

## Always check

- **Bookkeeping.** Each change updates:
  - the header's "N functions verified" count;
  - the stated bounds and known gaps;
  - the `docs/verification.md` tables.
- **Tool upgrades.** A `VERUS_RELEASE` bump in
  `scripts/install-verification-tools.sh` updates the trusted-base wording and
  any version-specific notes.
- **Verification output.** Ask for `just verify-verus` output, since CI will
  not produce it.

## Evidence required

- A "stale model" finding must cite the model function, the production location
  it cites, and the production branch that now differs.
- A "vacuous" or "weak proof" finding must name a concrete mutation of the
  production code that the proof would fail to catch.
