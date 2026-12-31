# Granular CLIPS compatibility corpus

This is a systematic discovery and characterization suite for Ferric's targeted
CLIPS subset. Its 1933 small programs progress from individual features to
boundary cases and controlled interactions. Each program has a nonempty,
CLIPS-verified output oracle. There are 1906 clean conformance cases, 509 of which
reproduce a CLIPS error, and 27 active characterizations of documented
differences: CLIPS output that is not UTF-8, malformed `format` directives,
conditions that CLIPS decides wrongly, sequence expansions that it handles wrongly,
actions that it completes in spite of an evaluation error, a focus change during a
reset, the limit of four nested quantifiers, and the order of rules that place the
`$?` of one pattern differently.

This is broad coverage, not a proof of complete CLIPS equivalence. The explicit
[coverage matrix](COVERAGE.md) records what is exercised, excluded, or still needs
another execution protocol. [GAPS.md](GAPS.md) links the 27 newly filed issues and
previously tracked defects. Those issues preserve the original discovery on
`eb24cc50`; the manifest records the refreshed observations. No engine behavior
is changed by this suite.

## Run

```sh
# All programs in Ferric; includes known-gap assertions.
bazel test //crates/ferric-rules:compat_corpus

# One feature or one program; an unmatched filter fails.
FERRIC_CORPUS_FILTER=patterns/010 bazel run //crates/ferric-rules:compat_corpus -- --nocapture

# Progress through basic, boundary, and interaction cases separately.
FERRIC_CORPUS_LEVEL=basic bazel run //crates/ferric-rules:compat_corpus -- --nocapture

# Recheck the CLIPS goldens with actual CLIPS 6.30, all of them or a few.
bazel run //tools/ferric-tools:compat-corpus-reference
bazel run //tools/ferric-tools:compat-corpus-reference -- --filter queries/ --report /tmp/clips-reference.json
bazel run //tools/ferric-tools:compat-corpus-reference -- --level boundary

# Verify both full runs, and retain the evidence for the checked-out commit.
bazel test //tests/compat:gate_test
bazel run //tests/compat:bind -- /tmp/ferric-evidence

# Capture Ferric observations for diagnosis (does not update expectations).
FERRIC_CORPUS_REPORT=/tmp/ferric-corpus.json bazel run //crates/ferric-rules:compat_corpus -- --nocapture
```

The Ferric side is
[`crates/ferric-rules/tests/compat_corpus/`](../../../crates/ferric-rules/tests/compat_corpus/main.rs),
which `cargo test -p ferric-rules --test compat_corpus` runs as well. Its
[`host.rs`](../../../crates/ferric-rules/tests/compat_corpus/host.rs) holds
a few host-driven lifecycles: top-level assertions and host fact operations
between runs.
The existing [semantic differential lane](../../examples/ferric-semantic/README.md)
and [Ferric regression suite](../../../crates/ferric-rules/tests/ferric_semantic_regressions.rs)
provide complementary coverage and retain their own execution protocols.
On Linux, the reference command starts the pinned CLIPS files directly. Elsewhere
it needs Docker and the image that `bazel run //docker/clips-reference:load`
provides. It fails instead of falling back to a Ferric-only run. Goldens are never regenerated automatically.

Standalone and PR reports lead with this corpus's declared case, conformance,
and gap counts. Verification is reported separately using the selected paths,
verdicts, command exit status, source/input/golden identity, and reference image
from that run. Filtered, missing, stale, and failed evidence cannot establish a
full verified result. The Rust observation map remains available for diagnosis;
an observation file by itself is not a passing verdict.

A gap becoming conformant changes the headline count. Reports distinguish that
declaration change from added coverage, removed cases, or changed scenarios and
goldens; verified before/after claims require matching execution evidence for
both revisions. Snapshot and late-rule replays remain separate tests, not extra
source cases. In CI, pull requests that affect the corpus and all runs on `main` do
the full reference check.

## Corpus contract

- Each `.clp` contains complete constructs, suitable for loading into a fresh
  engine. The harness supplies `load`, `reset`, and bounded `run` operations.
- The companion `.out` is exact CLIPS program output, including whitespace,
  numeric formatting, quoting, and line order. It must be nonempty and end in a
  newline. No sorting, float normalization, or whitespace trimming is applied.
  Outputs compare as bytes, so an oracle that is not UTF-8 can never match.
- Optional `.in` files supply input verbatim to CLIPS stdin, and the same lines
  through Ferric's `Engine::push_input`, where each CR or LF ends a line as it
  does for CLIPS `read`/`readline`. Input cases use exactly one reset.
- `manifest.json` registers every program exactly once, with `basic`, `boundary`,
  or `interaction` level and coverage tags. `resets: 2` repeats reset/run in the
  same engine; the golden concatenates both runs. This tests restoration of
  globals, deffacts, refraction, and derived working memory. Optional `strategy`
  selects `"breadth"`, `"lex"`, or `"mea"`; omission selects depth. The reference
  supplies CLIPS `(set-strategy ...)` before loading, while Ferric uses
  `EngineConfig::with_strategy`. Source `set-strategy` and `get-strategy` are
  also supported; [agenda/413_set_strategy_reorders_pending.clp](agenda/413_set_strategy_reorders_pending.clp)
  covers them, while `strategy` still selects the initial strategy.
- Optional `commands` are top-level commands that follow the runs, each one
  parenthesized line: `"commands": ["(facts)", "(defrule late =>)"]`. CLIPS reads
  each as a command of its own when it reaches it; Ferric evaluates an expression
  with `Engine::eval_str` and loads a construct. A command prints only what it
  writes, as neither engine echoes a value here. A failed command does not stop
  the ones after it. With commands, `resets` may be 0, so that they start from
  the loaded program. They run after a snapshot restore as well, but a case with
  commands has no replay with late rules.
- Prefer a single observable distinction per program. Use salience or phase
  facts where side-effect ordering matters, except when the case explicitly
  tests conflict-resolution ordering. Keep each problematic function or
  invalid index in its own program so an earlier error cannot conceal it.
- Mutation cases observe subsequent rule matches or query results. These are
  behavioral programs, not parser-only acceptance tests. General snapshots of
  every final fact or agenda entry are not currently part of this protocol.
- Programs must terminate well below 1,000 rule firings per reset/run, must not
  modify the statistics watch setting, and must not print CLIPS diagnostic-like
  messages (`[CODE123] message`). The reference wrapper uses unique frames and
  CLIPS statistics to distinguish complete execution from a truncated run.
- A program where CLIPS reports an error declares where. With `error: "load"`
  CLIPS rejects the program, the golden is its load diagnostic, and Ferric must
  reject the program at load. With `error: "run"` CLIPS halts on a run-time
  error; Ferric must report an error and print the golden without its CLIPS
  diagnostics. The runner strips only the run-time diagnostics listed in
  `diagnostic_offset` in
  [`compat_corpus/main.rs`](../../../crates/ferric-rules/tests/compat_corpus/main.rs),
  from the diagnostic to the end of its line, of the next line for `[GLOBLPSR1]`
  and `[TMPLTFUN2]`, or of its indented location for `[DRIVE1]` and `[FACTMCH1]`,
  together with the part of a rejected construct that CLIPS repeats after `ERROR:`;
  if it follows partially printed output, that program prefix is kept. Other
  bracketed text stays output, so a run-error
  golden with a new code needs that list extended after CLIPS verification.
  Ferric's own diagnostic text is never compared.
- A case without `error` compares everything Ferric prints on its standard
  channels, in emission order, with the golden: CLIPS prints `t`, `wwarning`
  and `werror` to the same stdout. A missing, extra, reworded, reordered or
  misplaced notice fails. A run-error case may omit CLIPS's diagnostics, but
  every notice Ferric does print there must be in the golden, in order.
- A golden may hold a CLIPS diagnostic without an `error` only when the case
  declares which recoverable notices it expects. Such a case must succeed. The
  flags tell the reference check which exact notices to accept; any other
  diagnostic fails it, and so does a declared kind that does not occur:
  - `recoverable_fact_notices`: `[PRNTUTIL1]` for a missing fact, and the
    `[ARGACCES5]` notices of `retract` and the `fact-*` functions for a
    negative or wrong-type designator.
  - `recoverable_control_notices`: the `[CONSTRCT1]` refusal of `clear` and
    `[PRNTUTIL1]` for a missing defmodule.
  - `recoverable_random_notices`: the `MISCFUN2` wrong-count and `MISCFUN3`
    reversed-bounds notices.
  - `recoverable_introspection_notices`: `[PRNTUTIL1]` for a missing
    deftemplate, the `[ARGACCES5]` notice for a first argument of a
    `deftemplate-slot-*` function or a construct list that is not a deftemplate
    or defmodule name, the `[ARGACCES5]` notices for a `funcall` name that
    reaches no visible function or names one that CLIPS parses specially, and
    those for a `sort` predicate that reaches no function or cannot take two
    arguments, and the notices for a `funcall` with the wrong number of arguments
    for a deffunction (`[ARGACCES4]` with `[MISCFUN4]`) or for `undefrule`,
    `undeffacts` and `ppdefrule`, and the `[ARGACCES5]` notice for an `expand$` operand
    that has no multifield and that the call does not evaluate. Also the notices of
    `agenda`, `rules`, `undefrule`, `undeffacts`,
    `ppdefrule` and `load`: `[ARGACCES5]` for a first argument of the wrong kind,
    `[PRNTUTIL1]` for a missing defrule or deffacts, `[PRNTUTIL4]` for one in
    use, and `[ARGACCES2]` for a file that `load` cannot open.
  - `recoverable_build_notices`: CLIPS's rejection of a `build` that would
    redefine a deftemplate, deffacts or defmodule in use, `[CSTRCPSR4] Cannot
    redefine deftemplate NAME while it is in use.`, or define a deftemplate,
    deffunction, defgeneric or defglobal in spite of an import/export conflict
    (`[CSTRCPSR3]`), with its leading newline and the `ERROR:` echo of the
    construct up to its name. Ferric prints no echo and words the rejection of a
    deftemplate in use differently, so the runner compares both as one message
    line in place: the number, order and names of rejected builds must still
    agree.
  - `recoverable_relation_notices`: what `assert-string` prints for a fact that
    it refuses: `[MODULDEF1]` and `[PATTERN1]` for a relation that has a module
    qualifier or the name of a conditional element, `[EXPRNPSR1]`,
    `[EXPRNPSR2]`, `[EXPRNPSR3]` and `[EXPRNPSR4]` for a call or an operand,
    `[ARGACCES5]` for what a `modify` or `duplicate` takes for a fact,
    `[PRCDRPSR2]` for a `return` or `break`, `[PRCDRPSR3]` for a repeated `case`, and `[TMPLTDEF1]`,
    `[TMPLTDEF2]`, `[TMPLTRHS1]` and `[PRNTUTIL5]` for the slots.
- Any golden may hold the two `[SCANNER1]` scanner notices (integer overflow,
  unterminated string) without a flag. They are compared in place too, except
  those written while the program loads, which precede the oracle's frame.

## Conformance versus characterization

A case without `gap` or `error` must load, reset, and run successfully, produce
exactly its CLIPS `.out`, and emit no Ferric action diagnostics.

Every conforming case that loads is then replayed in Ferric, in two tests of
their own. A replay from a snapshot restored before the first firing, in JSON
(unless the state holds a non-finite float) and CBOR, must reproduce the golden
exactly; CBOR replays also restore before each of the first 12 firings. A replay
with the rules loaded after the first reset (unless deffacts follow its first
rule), with and without a snapshot in between, must print the same lines in
any order: CLIPS itself orders the activations of rules loaded after reset
differently from a load, reset, run. These replays check Ferric's backfill and
persistence against the CLIPS golden.

A `gap` entry records the issue URL, a short summary, and the exact current Ferric
`phase`, `output`, and `diagnostics`. These cases run normally; they are not
ignored tests or broad expected-failure catches. A different diagnostic, changed
output, or unexpected match with CLIPS fails. After a separate engine fix,
remove the corresponding `gap` entry once the same `.out` oracle passes.

Some cases exercise different manifestations of one defect; those cases share
an issue. Diagnostic source locations intentionally form part of the current
characterization, so moving fixture code requires reviewing those locations.
Issue state on GitHub is not consulted at test time; the manifest's recorded
observation determines whether a case is a conformance check or an active gap.
The issue index also preserves discoveries that subsequent engine changes fix.

## Oracle provenance and safety

The goldens target CLIPS **6.30 (3/17/15)**. The manifest's `reference` block
records historical collection metadata; it does not prove that a current run
completed. `compat-corpus-reference` resolves its supplied image tag to an
immutable local ID once per run and records that ID, the actual version, case
selection, and completed or failed results in its report. A local image ID is
not a portable registry digest.

Goldens must not depend on the reference host's architecture: CI verifies them
on linux/amd64, local reference images are usually arm64, and the two print NaN
signs differently.

Every program gets a separate process with an empty environment, a 120-second
default deadline, and a 1,000-firing bound, and cannot change any file. For
`//tests/compat`, Bazel's sandbox also denies it the network. With `--runtime ''`,
each process is in a Docker container of its own without a network. Otherwise the
command above starts it directly on the host, with the network.
Version probes use the same configured deadline. Timed-out containers are removed
explicitly. Load success, complete output/statistics frames, diagnostics,
and the firing bound are all checked before accepting output. During source
loading, the specific warnings for redefining the built-in MAIN module or a
deffunction, defglobal, deftemplate, or defrule (with the defrule warning's
`+j`/`=j`-style suffixes), and the exact integer-overflow scanner notice are
allowed.
Other diagnostic codes fail reference verification unless the case
declares an `error`. A load-error case is loaded with `load*`, which must fail
with a diagnostic; a run-error case must print at least one run-time diagnostic.

The Rust runner has the same firing bound. These are bounded authored programs;
the runner is not a sandbox for arbitrary nonterminating procedural code.

## Extend incrementally

1. Add a focused `.clp` and proposed `.out`, plus `.in` only when necessary.
2. Register its relative path, level, and coverage tags in `manifest.json`.
3. Run the reference verifier with `--filter`; correct invalid CLIPS source or
   mistaken expectations before judging Ferric behavior.
4. Run the Rust suite with `FERRIC_CORPUS_FILTER` and optionally save a report.
5. Minimize any discrepancy and check existing issues. File a separate issue for
   each new semantic gap with source, exact outputs/diagnostics, reference
   version, Ferric revision, reproduction commands, and acceptance criteria.
6. Add an explicit `gap` observation only after confirming the discrepancy.
   Update the coverage matrix and run both corpus commands.
