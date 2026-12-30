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
harness that checks, on bounded inputs, that production code computes what a
Verus model computes, usually by running a plain-Rust copy of the model's
executable code beside it. It ties the unbounded theorems to the shipped code
only for the functions it links, and only within its bounds.

## Running the proofs

| Command | What it runs |
| --- | --- |
| `just verify-verus` | Every file under `verification/verus/` |
| `just verify-kani [crate] [filter]` | All Kani harnesses, one crate's, or those whose path contains `filter` |
| `just verify-kani-harness <crate> <harness>` | One Kani harness, e.g. `just verify-kani-harness ferric-rules-core ordered_set::kani_refinement::promotion_refines_spec` |

Each Verus file is a Bazel test, for example
`//verification/verus:match_memory_proof`. Bazel fetches the pinned Verus, and CI
runs these tests like any other. They need x86-64 Linux; Bazel skips them elsewhere.

CI does not run Kani, which uses Cargo. `scripts/install-verification-tools.sh`
installs the pinned release, and a Verus release for running `verus` by hand or on
other systems. Each tool pins its own Rust toolchain, independent of
`rust-toolchain.toml`.

Verus checks each file in seconds (about 10 s for the largest). Kani harnesses
range from under a second to roughly 20 minutes, and the heaviest need about
7 GB of memory, so the Kani recipes run
[`scripts/verify-kani.sh`](../scripts/verify-kani.sh), which runs one harness
at a time under a memory limit and a timeout and passes each harness the
flags its proof file documents: `-Z stubbing` outside the core crate,
`--features serde` in the runtime and C ABI crates, `-Z c-ffi` for the C ABI
value and C-string harnesses, and CBMC's leak check for the value harnesses.
Every harness in the runtime's `evaluator` also gets `--no-overflow-checks`.
That flag turns off CBMC's own arithmetic checks, including its NaN check,
which fails on operations such as `inf - inf` that CLIPS defines to return
NaN; Rust's overflow and division-by-zero assertions are part of the compiled
code and still fail a harness. A harness passes only if Kani reports it
verified and every `kani::cover!` in it satisfied; Kani itself does not fail
a harness for an unsatisfied cover. `scripts/verify-kani.sh --list` prints
every harness with its flags. A full run takes many hours; a single crate or
filter is the usual way to re-check a change.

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

- **Independent oracles.** Specifications and reference implementations are
  written from documentation ([`compatibility.md`](compatibility.md), module
  and function docs, and CLIPS 6.30 behaviour), never copied from the
  implementation. Refinement harnesses are the deliberate exception: they
  compare production with a copy of the Verus model, whose theorems are
  stated against such a specification.
- **Non-vacuity.** Every harness that constrains its inputs (`kani::assume`,
  `kani::any_where`) also has `kani::cover!` statements showing its
  interesting paths are reachable, and each must be reported as satisfied.
  A `should_panic` harness also places one cover after the call that must
  panic; it must be reported unreachable, showing that the call never
  returns. About half the Verus files also carry concrete witness lemmas for
  the same purpose.
- **Fidelity.** Every Verus model function cites the production function it
  follows (`file.rs:LINE`) and keeps its branch structure. The file's header
  documents every abstraction. Reviewers checked fidelity line by line and
  ran mutation tests: they planted plausible bugs in production code or model
  code and confirmed a proof failed.
- **No proof shortcuts.** Verus files use no `assume`, `admit` or
  `assume_specification`, and use `external_body` only for the two wrappers
  marked `// TRUSTED:` (see [Trusted base](#trusted-base)).

## What is verified

### Core (`ferric-rules-core`)

| Area | Kani, on production code (bounded) | Verus, on a model (unbounded) |
| --- | --- | --- |
| Values, strings, symbols, encodings | `AtomKey` equality, and `Value` equality on non-string atoms and one-element multifields, are exact per kind (float bit patterns, integer vs float, fact-address identity ignoring the public index). `AtomKey`'s `Eq` and `Hash` are consistent. `FerricString` equality and order are byte equality and lexicographic order, and its hash matches the borrowed `str`. Symbol-table resolution is exact for every id; interning is checked only for one string into an empty table. `FerricString::new` accepts exactly the strings each encoding mode allows. | `symbol_table.rs` (interning is exact and injective and enforces the encoding mode; restore undoes it exactly), `ferric_string_order.rs` (byte order is a total order and equals Unicode scalar order on UTF-8), `value_structural_eq.rs` (`Value` equality ignores only the fact-address public index, at any multifield length and nesting) |
| Fact base, tokens, `OrderedSet` | On an empty fact base, timestamp exhaustion has no side effects and retracting any id is a no-op. Equal atoms other than strings, equal lists of two integers, and equal facts with one fact address are hashed alike, on which duplicate detection and the indexes of alpha memories rely. Lifecycle and stale-ID safety of tokens without facts or parents. `OrderedSet` refines an insertion-ordered sequence while it has at most two members, and for one operation on a promoted three-member set. | `core_stores_fact_base.rs` (index invariants under every operation), `core_stores_token_store.rs` (an invariant stronger than `validate_consistency`, except for the order of insertion; removing a token with its subtree removes exactly the descendants), `core_stores_ordered_set.rs`, `ordered_set.rs` (+ refinement harnesses): `OrderedSet` refines an insertion-ordered sequence at any size |
| Alpha tests, bindings, join evaluation | Constant and slot tests other than `Any` and `Sequence` against a reference written from the docs, including NaN, `-0.0`, integer/float promotion and wrapping offsets on either operand. Each join test type, with every comparison function and offset, one test per list, against a reference. Index lemma: join equality of two non-string atoms is `AtomKey` equality, and `indexable_tests` selects exactly the indexable `Equal` tests before the first test that can be an error. `BindingSet::get` against an abstract map. | `core_matching.rs`: index lookup plus residual join tests keep exactly the facts a full scan keeps, in order, whichever equality and whichever key of its value is looked up, also for values inside multifields; alpha indexes and the alpha network's fact index stay exact; a `BindingSet` refines a map and `VarMap` numbering is exact. |
| Match memories of `not` and `exists`, NCC memories, beta memory | Operations on fresh memories and the pass-through lifecycle of a match memory. `BetaMemory` without variable indexes refines an insertion-ordered list on two tokens. Node-ID capacity checks are exact, and allocation panics instead of wrapping. | `match_memory.rs`: for any operation sequence that follows the rete's calling protocol, the first match of the oldest fact that matches decides about each partial match at a `not` or `exists`, although nothing behind it is compared; the lists of what each fact decides about follow from the decisions and are the same after a restore; and propagate/retract signals fire exactly when a condition begins or ceases to hold. `ncc_memory.rs` proves that these signals are exact for the partial matches of a group, for `not` and `exists`, and that a removed result releases the partial matches it held in the opposite order, also when the next result takes over all of them at once. What a group adds to the limit on partial matches is one for each partial match and result in it. The proofs assume that the outcome of the test CEs after a group does not change. `beta_memory.rs`: the variable index agrees with a naive scan, also after the members gain a binding while a rule is primed. |
| Rete propagation | Not tractable on production code (see [Gaps](#known-gaps)). | `rete_incremental.rs`: for one chain of joins of any length, optionally ending in a negative node, after any assert/retract sequence every beta memory holds exactly the declarative matches of its prefix of patterns. `rete_e2e.rs`: for four fixed one-rule networks (`(a ?x)` alone or followed by `(b ?x)`, `(not (b ?x))` or `(exists (b ?x))`), the agenda equals a naive oracle after any assert/retract/reset sequence. |
| Sequence (multifield) matching | `segment_extra` against a brute-force reference of every way to split the fields; test extents and the logical-to-physical field mapping are exact. The split search and `validate` ran out of memory in Kani. | `sequence_match.rs` (+ refinement harnesses for its helpers), `core_sequence_split_search.rs`: the split search reports exactly the matching splits, each once, in CLIPS order, for patterns and inputs of any length, and a search that goes on behind one of them reports the rest. `core_sequence_validate.rs`: `validate` accepts exactly the well-formed plans. |
| Agenda and conflict strategies | Every ordering type is a lawful total order. `build_key` implements Depth, Breadth, LEX and MEA exactly as documented. `add` to an empty depth agenda checks sequence overflow and the single entry’s bucket endpoints and links. | `conflict_strategy.rs` (+ refinement harnesses for key order): total orders, the documented strategy semantics, `pop` returns the maximum, and operations preserve the agenda invariant. Depth and breadth insertion and removal preserve chronological order within a level, which agrees with full-key order. The inverse map exists only in the model. Slot link mutations, the lazy focus index and snapshot conversion are outside the proof. `agenda_sequence_rebase.rs`: `add` never overflows the sequence counter, and rebasing preserves relative order, so sequence order is creation order. |
| Compiler, validation, snapshots | Limit checks are exact; validation of flat lists of up to three tests or predicates, and of sequence bindings, matches the spec. Diagnostic codes are the documented stable codes. Snapshot fact-address checks never panic on arbitrary metadata and accept exactly the indexes the runtime assigns. | `core_compiler.rs`: without fact addresses, validation accepts exactly the specified condition trees and reports the real demand, beta-node budgeting is exact and bounds every installation, alpha paths are shared exactly when their keys are equal, beta nodes exactly when their keys and sequence plans are (apart from the exception under "Not modelled"), and the snapshot's checks of both caches accept every compiled state. `pattern_restrictions.rs`: the loader's nesting validator reports E0001 exactly for patterns whose quantifier height, after directly nested negations cancel, exceeds the limit. |

### Parser (`ferric-rules-parser`)

| Area | Kani, on production code (bounded) | Verus, on a model (unbounded) |
| --- | --- | --- |
| Positions and spans | `Position::advance` adds the UTF-8 length to the offset, moves to column 1 of the next line on LF and to the next column otherwise, and saturates instead of overflowing, for every character and position. `Span::merge` takes the minimum start and maximum end, and is associative, idempotent and commutative on offsets; merging spans of different files fails a debug assertion. | — |
| Lexer | Symbol characters are exactly CLIPS's set: on ASCII every printable character but its delimiters, and every other character. String literals follow CLIPS's `ScanString` rule, where a backslash makes the next character literal, for 11 chosen characters (escaped and unescaped, multi-byte included; not backspace, which source strings keep unlike CLIPS, a [documented difference](compatibility.md#string--symbol-functions)). On templated samples, variables, globals, multifield variables, symbols and instance names read exactly their maximal source text. On whole concrete sources, token spans are in bounds, ordered and separated only by whitespace and comments, positions match an independent line/column count, the text under each span re-lexes to the same token, and `lex_at` shifts every position by any start line and column, saturating at `u32::MAX`. | — |
| Numbers | The byte classifiers equal CLIPS's for every byte. `scan_integer` returns the exact value, saturating at the `i64` limits with the overflow flag exactly when it clamps, for every integer token of up to 21 bytes. `scan_number` equals the model's executable code, and meets its documented token boundary and kind, on every input of up to 5 bytes. | `numeric_scanner.rs` (+ refinement harnesses): for input of any length, scanning never panics or overflows, the token never contains a CLIPS delimiter and, on the callers' input (valid UTF-8 starting with ASCII), ends exactly at the first one, and its kind follows CLIPS's number grammar, with integer values exact and saturating at the `i64` limits. |
| S-expressions, qualified names | `parse_atom` maps every token kind to the atom its documentation names, `skip_current_list` consumes exactly one list, and lexer errors pass through unchanged. Qualified-name parsing accepts exactly the documented grammar and rejects everything else on every string of up to 4 characters over `:`, `a`, `é`; the text form of every value built from short parts parses back to that value exactly when it is unambiguous. | — |

### Runtime (`ferric-rules-runtime`)

| Area | Kani, on production code (bounded) | Verus, on a model (unbounded) |
| --- | --- | --- |
| Arithmetic and comparison | The numeric kernels of `+ - * / div mod abs round ceiling floor integer float` against references written from CLIPS 6.30's documentation and `bmathfun.c` and from Ferric's [compatibility notes](compatibility.md), with every operand ranging over every `i64` and `f64` payload unless stated. INTEGER results wrap on overflow and never panic. Sums and differences (two operands, and three of selected types) are exact, with FLOAT results bit-exact and a mixed operation converting the exact INTEGER prefix at the first FLOAT; products are exact on sparse payloads and correctly typed on all. `/` and `div` report division by zero exactly when a divisor is zero (for `div`, when it truncates to zero), on two and three operands, as does `mod` on two INTEGERs. `div` and `mod` are exact on INTEGERs in the `i8` range, and quotients and remainders are exact for every dividend payload with chosen concrete divisors (full-width symbolic divisors are intractable). `integer` and `div` truncate FLOATs and `round`, `ceiling` and `floor` round them as documented; all saturate, with NaN giving 0. Numeric comparisons and three-operand comparison chains, `min`/`max` steps, `eq` against `=`, `evenp`/`oddp`, and the truthiness of numbers, FALSE, VOID and chosen values match their documentation. | — |
| Field scanner (`string-to-field`, `explode$`, `read`) | One `next_token` call from the start agrees with a reference transcribed from CLIPS's `GetToken` for 161 first bytes, most of them alone and followed by every non-NUL 3-byte tail (FLOAT values excepted). On every input of up to 2 bytes over a 23-byte alphabet, each call stays in bounds and makes progress, so a whole scan terminates. Blank and comment skipping, string escapes, reading back the documented `implode$` string spelling, and which short names read back as the same SYMBOL are characterized exactly. | — |
| `format` and printing | Control-string parsing agrees with a declarative reference on every modifier of up to 3 bytes and on chosen control strings, including field-size limits and the directive window. Non-finite floats and `%c` render as C does, apart from the documented unsigned NaN and U+FFFD for bytes of 128 or more; CLIPS's `.0` suffix rule is exact. Non-finite floats, chosen symbols and one instance name print as documented in every printing context; those symbols not spelled like another token, and the instance name, read back from their `implode$` spellings. | — |
| Random numbers | `next` refines glibc's `random_r` from every state with `front < 31`. Seeding is panic-free for every seed and bit-exact against glibc's `srandom_r` for ten chosen seeds. Snapshot validation accepts exactly the states with `front < 31` and a non-zero word, which include every state reachable from a seed. | — |
| Source limits | The source-size check and the load budget accept exactly within their limits and charge exactly, for every `usize`. `check_expansion` matches its specification on empty and one-node rule conditions. | `source_limits.rs`: `check_expansion` is exact for condition trees of any size and shape, never overflows, and keeps the full disjunctive expansion of every accepted rule within the per-rule limits. |
| Qualified names | Parsing matches its specification for every placement of `:` in texts of up to 5 bytes (other bytes fixed) and on 8 non-ASCII texts; the documented text form of every value with parts of up to 2 bytes parses back to it exactly when the value is canonical. | — |

### C ABI (`ferric-rules-ffi`)

| Area | Kani, on production code (bounded) |
| --- | --- |
| Values | Type, configuration and serialization-format discriminants are validated exactly for every `u32`. String constructors copy exactly the bytes before the NUL, or exactly the given bytes, succeeding only when they are well-formed UTF-8 without NUL, and never read out of bounds (every input of up to 4 bytes). `ferric_value_free` and `ferric_value_array_free` release exactly the active owned fields of one-element arrays and fixed two-level trees, with no leak or double free, and leave unknown-tag payloads alone. `ferric_value_multifield_copy` deep-copies flat and two-level arrays of up to 2 elements exactly, rejects direct cycles, ancestor overlaps and null pointers with no leak, and its recursive helper enforces the 128-level limit at its boundary. Integer and float conversions to and from engine values round-trip exactly. |
| Errors and buffers | The two helpers behind the buffer `*_copy` functions meet the documented contract (status, `*out_len`, contents, truncation) for every message of up to 3 bytes and ASCII messages of up to 16; the two last-error `_copy` exports meet it for ASCII messages of up to 3 bytes. The global and per-engine error channels refine a simple model over every sequence of three set and clear operations (ASCII messages of up to 2 bytes). A borrowed `ferric_engine_last_error` pointer survives an engine or global error write, `ferric_engine_clear_error` and a copy-size query, and repeated `ferric_last_error_global` reads return the same valid pointer while the text is unchanged (concrete scenarios with messages of up to 2 bytes). Error codes and panic sentinels have their documented values. C-string arguments of calls on an engine handle decode to exactly the bytes before the NUL when those are well-formed UTF-8 and are rejected otherwise, reading nothing past the NUL (strings of up to 4 bytes). `ferric_engine_last_error`, `ferric_engine_get_output` and their `_copy` forms reject a null engine handle with the documented diagnostic. |

## Trusted base

Results rest on:

- **The tools.** Kani 0.68 with CBMC, Verus with Z3 and `vstd`, and the Rust
  standard library and compiler. Kani treats atomic operations sequentially
  and cannot model unwinding, threads or `RandomState` seeding (`getrandom`).
- **Model fidelity** for Verus results, except where a refinement harness
  checks the model against production (only for the functions it links,
  within its bounds). The model follows the production function cited in it.
  Reviewers checked this by reading it line by line and by mutation testing,
  not mechanically.
- **Two trusted Verus wrappers.** In `sequence_match.rs`, `slice_from_ref`
  states the documented behaviour of `std::slice::from_ref`, for which `vstd`
  has no specification. In `numeric_scanner.rs`, `parse_decimal_float` stands
  for `str::from_utf8` followed by `f64::from_str`: the model proves that
  every float spelling it passes is in that function's documented grammar,
  but not the converted value.
- **Kani stubs outside the core.** Some harnesses replace a function that
  Kani cannot execute, or not within memory, with a stub documented as
  trusted in the proof file: `std::fmt::format` (so error-message text is not
  verified), `f64::from_str`, `str::from_utf8` on ASCII input, `memchr`,
  `std::panic::catch_unwind` (as `Ok(f())`), thread-local access,
  `CString::default`, and, in the C ABI value harnesses, the global error
  setter (only the number of published errors is checked). One printing
  harness replaces the float printer and `f64::from_str` with tables of
  `%.15g` spellings and their values computed with CPython.
- **Engine-handle glue in C ABI harnesses.** Kani cannot build an `Engine`,
  so harnesses for the error accessors use a handle with only its
  diagnostics and call-active flag initialized. Since Kani does not track
  initialization, they rely on the documented design that these paths touch
  only those fields. Scalar value conversions get a dangling engine
  reference, which Rust forbids but Kani does not check; any access through
  it would fail the harness.
- **Stated preconditions.** Where a harness constrains its inputs beyond its
  stated bounds, the constraint is a documented or enforced precondition, and
  the harness cites where it is documented or enforced. An example is the
  ASCII invariant of `FerricString::Ascii`, enforced by `new` and by snapshot
  loading.

## Known gaps

- **Hash-table-heavy production code is out of Kani's reach.** This covers
  `ReteNetwork` end to end, `AlphaNetwork`, populated negative, exists and
  NCC memories, beta memories of more than two tokens, and the variable
  indexes. Kani either cannot construct them (std `RandomState`) or does not
  finish once a few hash-table insertions happen: even an empty `ReteNetwork`
  built field by field fails, because CBMC loses pointer precision on hash
  tables held in heap buffers. `rete_incremental.rs`, `rete_e2e.rs`,
  and the memory models prove these algorithms
  unboundedly, but on models.
- **Anything that needs an `Engine`.** For the same reason, built-in functions
  are checked through their numeric kernels, not through operand evaluation
  and arity checking, and C ABI calls that load, run, assert or read output
  are not checked.
- **Panic containment.** That no panic crosses the C ABI is not verified:
  Kani cannot model unwinding, so only the sentinel values and the
  non-panicking path of the boundary wrappers are checked.
- **The S-expression tree builder.** `Parser::parse_all` (tree shape, list
  spans, the 64-level nesting limit) is not verified: CBMC loses track of
  tokens read back from the heap, so even one-token streams run out of memory.
  The lexer is checked on templated and concrete sources, not on arbitrary
  text.
- **Number and value text.** Decimal-to-float conversion is trusted.
  Formatting of finite floats (`%f`, `%e`, `%g`, CLIPS's `%.15g`) and of
  integers (`%d`, `%u`, `%o`, `%x`), and the printing of STRING, INTEGER and
  multifield values, are not covered.
- **Bounds.** Kani results hold only within each harness's stated bounds,
  typically up to three facts or tokens, strings of up to 2–4 bytes, and
  operation sequences of up to five steps.
- **Fact addresses in the network.** A join on the address of an earlier fact
  (`?f <- (item) (holder (ref ?f))`) is checked by tests only. `core_compiler.rs`
  covers patterns without an address (`fact_variable`), and `rete_incremental.rs` has
  no joins on addresses.
- **What tokens hold.** The models of memories and joins take the value that a token
  has for a field as given. That `TokenStore::value` finds it in the token of the join
  which binds it, and that `bind_late_values` adds what a new rule reads before a
  memory indexes it, is checked by tests only.
- **Not modelled:** the `Any` disjunction test's branch semantics, whole-fact
  `Sequence` tests inside the alpha network, the keys that tell whether two tests
  are the same (`ExpressionKey`), the exception to the sharing of beta nodes (a rule that reads no
  field of a pattern shares a node with another sequence plan), what a shared join
  binds for each of its rules,
  the priming of rules that are added over existing facts (`rete/install.rs`), the
  order in which late nodes see older matches (`LateOrder`) and retractions settle
  (`rete/retract.rs`, `rete/copies.rs`), the order that the pattern network gives to
  matches, the queue for patterns that match a fact in several ways, the walk of a fact
  through patterns with calls (`rete/walk.rs`), test CEs behind a negated or existential
  condition and tests of the host at the first condition of a rule (`rete/search.rs`),
  that several nodes share one comparison of a match (`rete/compare.rs`) and partial
  matches one copy of a value (`fact_values.rs`), errors in tests, which the
  models take for tests that fail, the limits on partial matches and split attempts
  and what the network drops when one is exceeded, and "compiled networks
  pass `validate_consistency`". Each proof file lists its own gaps in detail.

## Adding or changing a proof

- Put harnesses in the module's `kani_proofs.rs` (declare it if absent), and
  write the oracle from the documentation.
- Keep symbolic data out of hash keys and out of the lengths of strings that
  get UTF-8-validated. Use concrete lengths per harness (const generics plus a
  macro) and short operation sequences. Tight `#[kani::unwind]` bounds matter,
  because one high bound multiplies the cost of every standard-library loop.
- After changing production code that a proof covers, re-run the harnesses
  that reach it (its module's proof files and those of its callers) and every
  Verus file that cites it. A Verus model that no longer matches the code it
  cites is a stale proof: update the model in the same change.
