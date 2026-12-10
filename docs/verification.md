# Formal verification

ferric-rules uses two verifiers, starting from the Rete core and working
outward.

- **[Kani](https://model-checking.github.io/kani/)** is a bounded model
  checker that runs on the production Rust code. A Kani harness proves a
  property for *every* input within its stated bounds, such as string length,
  number of operations or loop iterations. It also checks arithmetic overflow,
  out-of-bounds access, pointer validity in `unsafe` code, and panics.
- **[Verus](https://github.com/verus-lang/verus)** is an SMT-based deductive
  verifier. Verus proofs here are *models*: transcriptions of production
  algorithms, written function by function in Verus syntax, with unbounded
  theorems about them. They hold for any number of facts, tokens, operations
  or input lengths.

The two meet in **refinement harnesses**. A refinement harness is a Kani
harness that checks a plain-Rust copy of a Verus model's executable code
against the production code on bounded inputs. Where one exists, the
unbounded theorem is tied to the shipped code, not only to the model.

## Running the proofs

Install the pinned tools with `scripts/install-verification-tools.sh`. It
installs Kani and downloads a Verus release; each tool pins its own Rust
toolchain, independent of `rust-toolchain.toml`. Then:

| Command | What it runs |
| --- | --- |
| `just verify` | Every Kani harness and every Verus proof |
| `just verify-kani [crate] [filter]` | All Kani harnesses, one crate's, or those whose path contains `filter` |
| `just verify-kani-harness <crate> <harness>` | One Kani harness, e.g. `just verify-kani-harness ferric-rules-core ordered_set::kani_refinement::promotion_refines_spec` |
| `just verify-verus` | Every file under `verification/verus/` |

Verus checks every file in a few seconds. Kani harnesses range from under a
second to roughly 20 minutes, and the heaviest need about 7 GB of memory, so
the Kani recipes run [`scripts/verify-kani.sh`](../scripts/verify-kani.sh),
which runs one harness at a time under a memory limit and a timeout and passes
each harness the flags its proof file documents: `-Z stubbing` outside the
core crate, `-Z c-ffi` and CBMC's leak check for the C ABI value harnesses,
and `--features serde`. The arithmetic harnesses in the runtime's
`evaluator` also get `--no-overflow-checks`. It turns off CBMC's own
arithmetic checks, including its NaN check, which fails on operations such as
`inf - inf` that CLIPS defines to return NaN; Rust's overflow and
division-by-zero assertions are part of the compiled code and still fail a
harness. `scripts/verify-kani.sh --list` prints every harness with its
flags. A full run takes many hours; a single crate or filter is the usual way
to re-check a change.

Ordinary builds never compile proof code. Harness modules are gated by
`#[cfg(kani)]`, and the workspace declares `cfg(kani)` as an expected
configuration, so clippy and rustc stay warning-free.

## Layout and conventions

- `src/<module>/kani_proofs.rs` holds Kani harnesses for `<module>`. Each is
  declared at the end of the production file as `#[cfg(kani)] mod
  kani_proofs;`. As a child module it can reach private items, so no
  production visibility changes for verification.
- `src/<module>/kani_refinement.rs` holds refinement harnesses linking a
  module to its Verus model.
- `verification/verus/<name>.rs` holds standalone Verus files (`use
  vstd::prelude::*; verus! { ... }`). Each is checked with `verus
  --crate-type=lib <file>`.

Every proof file opens with a module comment. It lists what is proved, the
bounds (Kani) or trusted base (Verus), and known gaps. Treat that comment as
the authoritative description of the file. The rules all proof files follow:

- **Independent oracles.** Expected results come from documentation:
  [`compatibility.md`](compatibility.md), module and function docs, and CLIPS
  6.30 behaviour. They are never copied from the implementation.
- **Non-vacuity.** Every harness that constrains its inputs (`kani::assume`,
  `kani::any_where`) also has `kani::cover!` statements, which Kani must
  report as satisfied, showing its interesting paths are reachable. Verus
  files carry concrete witness lemmas for the same purpose.
- **Fidelity.** Every Verus model function cites the production function it
  follows (`file.rs:LINE`) and keeps its branch structure. The file's header
  documents every abstraction. Reviewers checked fidelity line by line and
  ran mutation tests: they planted plausible bugs in production code or model
  code and confirmed a proof failed.
- **No proof shortcuts.** Verus files use no `assume`, `admit`,
  `external_body` or `assume_specification` for anything with proof weight.
  The few trusted wrappers are marked `// TRUSTED:` (see
  [Trusted base](#trusted-base)).

## What is verified

### Core (`ferric-rules-core`)

| Area | Kani, on production code (bounded) | Verus, on a model (unbounded) |
| --- | --- | --- |
| Values, strings, symbols, encodings | `Value`/`AtomKey` equality is exact per kind (float bit patterns, integer vs float, fact-address identity ignoring the public index). `Eq`/`Hash` are consistent. `FerricString` equality and order are byte equality and lexicographic order, and its hash matches the borrowed `str`. Symbol-table interning and resolution are exact. Encoding modes accept exactly the documented inputs. | `symbol_table.rs`, `ferric_string_order.rs` (byte order is a total order and equals Unicode scalar order on UTF-8), `value_structural_eq.rs` |
| Fact base, tokens, `OrderedSet` | Timestamp exhaustion has no side effects. Retracting a missing fact is a no-op. Structural fingerprints ignore the public index. Token lifecycle and stale-ID safety. `OrderedSet` refines an insertion-ordered sequence. | `core_stores_fact_base.rs` (index invariants under every operation), `core_stores_token_store.rs` (an invariant stronger than `validate_consistency`; cascade removal removes exactly the descendants), `core_stores_ordered_set.rs`, `ordered_set.rs` (+ refinement harnesses) |
| Alpha tests, bindings, join evaluation | Every constant and slot test against a reference written from the docs, including NaN, `-0.0`, integer/float promotion and checked offsets. Join tests and the index lemma: index lookup plus residual tests select the same facts as evaluating every test. `BindingSet`/`VarMap` against an abstract map. | `core_matching.rs` (alpha slot indexes, indexed candidate collection, bindings) |
| Negative, exists and NCC memories, beta memory | Empty-memory and lifecycle operations; `BetaMemory` refines an insertion-ordered list. | `negative_memory.rs`, `exists_memory.rs`, `ncc_memory.rs`, `beta_memory.rs`, `support_counting.rs`: incremental state equals the from-scratch value of the ground truth, and propagate/retract signals fire exactly on empty↔non-empty transitions, for any operation history |
| Rete propagation | Not tractable on production code (see [Gaps](#known-gaps)). | `rete_incremental.rs`: for any chain length and operation sequence, every beta memory holds exactly the declarative matches of its prefix of patterns, including one negative node. `rete_e2e.rs`: for single, join, `not` and `exists` rules, the agenda equals a naive oracle after any assert/retract/reset sequence. |
| Sequence (multifield) matching | `segment_extra` and the split search against a brute-force reference of every way to split the fields; `validate` characterized exactly. | `sequence_match.rs` (+ refinement harnesses), `core_sequence_split_search.rs`, `core_sequence_validate.rs`: sound and complete for patterns and inputs of any length |
| Agenda and conflict strategies | Every ordering type is a lawful total order. `build_key` implements Depth, Breadth, LEX and MEA exactly as documented. Sequence counters never overflow. | `conflict_strategy.rs` (+ refinement harnesses): total orders, the documented strategy semantics, `pop` returns the maximum, and operations preserve the agenda invariant. `agenda_sequence_rebase.rs`: rebasing preserves relative order. |
| Compiler, validation, snapshots | Limit checks are exact; condition validation accepts per spec. Diagnostic codes are the documented stable codes. Snapshot invariant checks never panic on malformed input and accept every normal state. | `core_compiler.rs`: validation accepts exactly the specified condition trees and reports the real demand, beta-node budgeting is exact and bounds every installation, and alpha/join nodes are shared exactly when their keys are equal. `pattern_restrictions.rs`: the loader's pattern-restriction validator reports E0001–E0003/E0005 exactly for the documented violations. |

### Parser (`ferric-rules-parser`)

| Area | Kani, on production code (bounded) | Verus, on a model (unbounded) |
| --- | --- | --- |
| Positions and spans | `Position::advance` adds the UTF-8 length to the offset, moves to column 1 of the next line on LF and to the next column otherwise, and saturates instead of overflowing, for every character and position. `Span::merge` takes the minimum start and maximum end, and is associative, idempotent and commutative on offsets; merging spans of different files is rejected. | — |
| Lexer | On ASCII, symbol characters are exactly CLIPS's set minus `,` `` ` `` `?` `:` plus `<` (a [documented difference](compatibility.md)). String literals follow CLIPS's `ScanString` rule, where a backslash makes the next character literal, for 11 chosen characters (escaped and unescaped, multi-byte included); a literal backspace character is kept, a [documented difference](compatibility.md). Variables, globals, multifield variables, symbols and instance names read exactly their maximal source text. On whole concrete sources, token spans are in bounds, ordered and separated only by whitespace and comments, positions match an independent line/column count, the text under each span re-lexes to the same token, and `lex_at` shifts every position by its start exactly. | — |
| Numbers | The byte classifiers equal CLIPS's for every byte. `scan_integer` returns the exact value, saturating at the `i64` limits with the overflow flag exactly when it clamps, for every integer token of up to 21 bytes. `scan_number` equals the model's executable code on every input of up to 5 bytes. | `numeric_scanner.rs` (+ refinement harnesses): for input of any length, scanning never panics or overflows, the token ends exactly at the first CLIPS delimiter, and its kind and value follow CLIPS's number grammar. |
| S-expressions, qualified names | `parse_atom` maps every token to the atom its documentation names, `skip_current_list` consumes exactly one list, and lexer errors pass through unchanged. Qualified-name parsing accepts exactly the documented grammar and rejects everything else on every string of up to 4 characters over `:`, `a`, `é`; the text form of every value built from short parts parses back to that value exactly when it is unambiguous. | — |

### Runtime (`ferric-rules-runtime`)

| Area | Kani, on production code (bounded) | Verus, on a model (unbounded) |
| --- | --- | --- |
| Arithmetic and comparison | The numeric kernels of `+ - * / div mod abs round ceiling floor integer float` against a reference written from CLIPS 6.30's documentation and `bmathfun.c`, with every operand ranging over every `i64` and `f64` payload unless stated. INTEGER results wrap on overflow and never panic. Sums and differences (two operands, and three of selected types) are exact, with FLOAT results bit-exact and a mixed operation converting the exact INTEGER prefix at the first FLOAT; products are exact on sparse payloads and correctly typed on all. Division by zero is reported exactly when a divisor is zero, on two and three operands; quotients and remainders are exact for every dividend with chosen concrete divisors (symbolic divisors are intractable). FLOAT-to-INTEGER conversion truncates and saturates, with NaN giving 0. Numeric comparisons and comparison chains, `min`/`max` steps, `eq` against `=`, `evenp`/`oddp` and truthiness match their documentation. | — |
| Field scanner (`string-to-field`, `explode$`, `read`) | One `next_token` call from the start agrees with a reference transcribed from CLIPS's `GetToken` for 161 first bytes followed by any 3-byte tail. On every input of up to 2 bytes each call stays in bounds and makes progress, so a whole scan terminates. Blank and comment skipping, string escapes, `implode$` string round trips, and which names read back as the same SYMBOL are characterized exactly. | — |
| `format` and printing | Control-string parsing agrees with a declarative reference (modifiers of up to 3 bytes, field-size limits, the directive window). Non-finite floats and `%c` render as C does; CLIPS's `.0` suffix rule is exact. Symbols, instance names and floats print correctly in every printing context, and their `implode$` spellings read back as the same value. | — |
| Random numbers | `next` refines glibc's `random_r` from every state. Seeding is panic-free for every seed and bit-exact against glibc's `srandom_r` for ten edge seeds. Snapshot validation accepts exactly the documented states. | — |
| Source limits | The source-size check and the load budget accept exactly within their limits and charge exactly, for every `usize`. `check_expansion` matches its specification on empty and one-node rule conditions. | `source_limits.rs`: `check_expansion` is exact for condition trees of any size and shape, and never overflows. |
| Qualified names | Parsing matches its specification on every text of up to 5 bytes with any placement of `:`, and on non-ASCII text; rendering then parsing returns the same value. | — |

### C ABI (`ferric-rules-ffi`)

| Area | Kani, on production code (bounded) |
| --- | --- |
| Values | Type and configuration discriminants are validated exactly for every `u32`. String constructors copy exactly the bytes before the NUL, or exactly the given bytes when they are well-formed UTF-8 without NUL (every sequence of up to 4 bytes), and never read out of bounds. `ferric_value_free` and `ferric_value_array_free` release exactly the active owned fields, with no leak or double free, and leave unknown-tag payloads alone. `ferric_value_multifield` deep-copies flat and two-level arrays exactly, rejects cycles, ancestor overlaps and null pointers with no leak, and enforces the 128-level limit at its boundary. Scalar conversions to and from engine values round-trip. |
| Errors and buffers | Every `*_copy` buffer function meets its documented contract (status, `*out_len`, contents, truncation) for every message of up to 4 bytes and ASCII messages of up to 32. The global and per-engine error channels refine a simple model over every 3-step sequence of operations. Borrowed per-engine error pointers survive every operation documented not to invalidate them; the pointer returned by `ferric_last_error_global` stays valid until the error text changes (concrete scenarios with messages of up to 2 bytes). Error codes and panic sentinels have their documented values. C strings decode to exactly the well-formed UTF-8 before the NUL, reading nothing past it. Null engine handles are rejected with the documented diagnostic. |

## Trusted base

Results rest on:

- **The tools.** Kani 0.68 with CBMC, Verus with Z3 and `vstd`, and the Rust
  standard library and compiler. Kani treats atomic operations sequentially
  and cannot model unwinding, threads or `RandomState` seeding (`getrandom`).
- **Model fidelity**, for results proved only on a Verus model with no
  refinement harness. The model follows the production function cited in it.
  Reviewers checked this by reading it line by line and by mutation testing,
  not mechanically.
- **Two trusted Verus wrappers.** In `sequence_match.rs`, `slice_from_ref`
  states the documented behaviour of `std::slice::from_ref`, for which `vstd`
  has no specification. In `numeric_scanner.rs`, `parse_decimal_float` stands
  for `f64::from_str`: the model proves that every float spelling it passes is
  in that function's documented grammar, but not the converted value.
- **Kani stubs outside the core.** Some harnesses replace a standard-library
  function that Kani cannot execute with a stub marked `TRUSTED` in the proof
  file: `std::fmt::format` (so error-message text is not verified),
  `f64::from_str`, `str::from_utf8` on ASCII input, `memchr`,
  `std::panic::catch_unwind` (as `Ok(f())`), thread-local access, and
  `CString::default`. One printing harness compares against `%.15g` spellings
  computed with CPython.
- **Engine-handle glue in C ABI harnesses.** Kani cannot build an `Engine`, so
  harnesses for the error accessors use a handle with only its diagnostic
  fields initialized, and scalar value conversions use an engine reference
  that is never read. Both rely on the documented design that these paths
  touch only those fields.
- **Stated preconditions.** Where a harness constrains its inputs, the
  constraint is a documented or enforced precondition, and the harness cites
  where it is documented or enforced. An example is the ASCII invariant of
  `FerricString::Ascii`, enforced by `new` and by snapshot loading.

## Known gaps

- **Hash-table-heavy production code is out of Kani's reach.** This covers
  `ReteNetwork` end to end, `AlphaNetwork`, populated beta, negative, exists
  and NCC memories, and the variable indexes. Kani either cannot construct
  them (std `RandomState`) or cannot finish within memory once a few
  hash-table insertions happen: even an empty `ReteNetwork` built field by
  field fails, because CBMC loses pointer precision on hash tables held in
  heap buffers. `rete_incremental.rs`, `rete_e2e.rs`, `support_counting.rs`
  and the memory models prove these algorithms unboundedly, but on models.
- **Anything that needs an `Engine`.** For the same reason, built-in functions
  are checked through their numeric kernels, not through operand evaluation
  and arity checking, and C ABI calls that load, run, assert or read output
  are not checked.
- **The S-expression tree builder.** `Parser::parse_all` (tree shape, list
  spans, the 64-level nesting limit) is not verified: CBMC loses track of
  tokens read back from the heap, so even one-token streams run out of memory.
  The lexer is checked on templated and concrete sources, not on arbitrary
  text.
- **Float text.** Decimal-to-float conversion is trusted, and formatting of
  finite floats (`%f`, `%e`, `%g` and CLIPS's `%.15g`) is not covered.
- **Bounds.** Kani results hold only within each harness's stated bounds,
  typically up to three facts or tokens, strings of up to 2–4 bytes, and
  operation sequences of up to five steps.
- **Not modelled:** the `Any` disjunction test's branch semantics, whole-fact
  `Sequence` tests inside the alpha network, NCC parent-rank insertion on
  production code, and "compiled networks pass `validate_consistency`". Each
  proof file lists its own gaps in detail.

## Adding or changing a proof

- Put harnesses in the module's `kani_proofs.rs` (declare it if absent), and
  write the oracle from the documentation.
- Keep symbolic data out of hash keys and out of the lengths of strings that
  get UTF-8-validated. Use concrete lengths per harness (const generics plus a
  macro) and short operation sequences. Tight `#[kani::unwind]` bounds matter,
  because one high bound multiplies the cost of every standard-library loop.
- After changing production code that a proof covers, re-run the harnesses in
  that module's proof files and the Verus file that cites it. A Verus model
  that no longer matches the code it cites is a stale proof: update the model
  in the same change.
