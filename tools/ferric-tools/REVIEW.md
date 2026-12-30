# Review instructions: `tools/ferric-tools`

These checks add to the root `REVIEW.md` for changes under this directory. This
package implements the compatibility gates described in
`docs/compatibility-assessment.md`, and that document is the contract.

The organizing rule: **any change that lets a gate pass when it should fail is
Important**, even if every test still passes.

## Treat as Important

- **Oracle evaluation fails closed.** `evaluate_oracle` (`compat/oracle.py`)
  runs two comparisons: each engine against the declaration (`_compare_engine`),
  and the two engines against each other (`_compare_engines`). Equivalence
  requires `VALID` evidence on both sides and zero mismatches. Flag any change
  that drops a comparison scope or a compared field, or that maps `MISSING` or
  `INVALID` evidence to anything other than unassessed or evidence-failure.
- **Normalizers stay narrow.** The only normalizers are `fact-ids`, `fact-order`
  and `float-format`. Each applies only to a declaration that names it, never
  globally. Flag a new or broadened normalizer. Float normalization must never
  drop significant digits; an earlier bug turned `10.0001` into `10.`.
- **No vacuous passes.** A declaration needs at least one fixture-specific
  effect. The empty-output control must prove both its effect and zero fixture
  firings (`compat/ci_gate.py`).
- **Semantic gate** (`compat/semantic_gate.py`).
  - The policy's case IDs must equal `REQUIRED_CASE_ISSUES` exactly, sorted,
    with matching issue URLs.
  - A divergent case needs a reason, exact mismatch pins and a Ferric
    fingerprint, and its `tracking_issue` must equal the case's `issue`.
  - A divergence that starts matching CLIPS must fail the gate, so the policy
    gets updated.
  - Reference provenance and per-platform binary digests stay validated.
- **CI gate** (`compat/ci_gate.py`).
  - The oracle registry must exactly match the claimed fixtures.
  - The manifest summary is recomputed rather than trusted.
  - The candidate commit SHA and binary digest are required.
- **Corpus contract mirror.** `CASE_FIELDS` and `NOTICE_FLAGS` in
  `compat/corpus_summary.py` mirror the `deny_unknown_fields` `Case` struct in
  `crates/ferric-rules/tests/compat_corpus/`.
  - Every flag that changes how output is compared must be hashed into the
    scenario contract. Missing flags once let a dropped gap read as a fix.
  - The notice allowlists in `compat/corpus.py` are exact, and each opt-in must
    match at least once. Broadening a regex or the preamble stripping loosens
    the reference check.
- **Regression classification** (`compat/diff.py`). These must keep counting as
  regressions:
  - evidence failure;
  - `equivalent` becoming `divergent`;
  - an executed fixture becoming unassessed or absent.

  Removing a gap case is never a "fix".

- **Fixture isolation** (`compat/reference.py`). Everything that starts CLIPS goes
  through its two runtimes, except the timing runs of `perf/collect.py`.
  - `DockerRuntime` keeps
    `--network none --read-only --cap-drop ALL --security-opt no-new-privileges`
    and the `:ro` workspace, and force-removes its named container on timeout.
  - `NativeRuntime` keeps the empty environment, `--inhibit-cache` and the exact
    library path, and starts everything through `ferric-clips-confine`, which
    denies writes. Bazel's sandbox denies the network: the evidence actions keep
    `block-network`, and their commands refuse to run where that had no effect.
  - The nonce and the authentication key reach the observer on stdin only, never
    in an argument list or the environment: a native fixture can read `/proc`.
- **Evidence is not a verdict** (`compat/evidence.py`).
  - The commands that run engines record every exit code and never turn a failure into a
    missing field. `verify` rejects failed, missing and unfinished steps alike.
  - Flag a change that drops one of these steps or options, or makes it conditional:
    - `plan-examples` runs the harness generator again with `--check`, which compares
      the written harnesses with the plan;
    - `collect-examples` runs `compat.run` with `--all --require-selected`, for which
      an empty selection is an error;
    - it then runs `compat.ci_gate` with `--expected-commit-sha`, also after a failed
      run.
  - An action must fail, not record, when the result says something about the
    machine instead of an engine: Bazel would cache it.
  - Evidence from Bazel holds the all-zero commit. Only `bind` replaces it, after
    it compared the corpus digests and the program's digest with the checkout, and
    found no fixture that is a symlink.
  - `compare` accepts a base only when all its engines ran. Otherwise a head could
    lose an outcome that the base evidence does not have.
- **Other revisions' evidence must stay readable.** `compare` reads what the base
  revision's own tools wrote, and `perf-compare.yml` runs this package from the PR
  head against the base revision. Hard-coded crate names, paths or manifest schemas
  that break on an older base are Important. `perf/collect.py` handles both crate
  layouts, and both v3 and v4 manifests must still parse.
- **Paths and records.**
  - Files that CLIPS loads are regular files inside the workspace; composed inputs
    stay under `.ferric-compat/`. The evidence commands copy Bazel's inputs into
    such a workspace instead of relaxing the symlink checks.
  - Relative `--ferric-bin` paths are resolved before any change of working
    directory.
  - A run killed by timeout or signal before the observer finished any
    authenticated record (empty lifecycle, only the issues in
    `_EMPTY_INTERRUPTION_PROTOCOL_ISSUES` such as `truncated-native-record`) is
    recorded as that interruption, not as a harness failure. Do not extend that
    allowance to runs that produced authenticated evidence.
- **Scanner** (`compat/scan.py`, using `scan_features` in `_clips_parser.py`).
  Strings, comments and symbol substrings never create detections, and
  tokenization follows CLIPS 6.30 `ScanSymbol` terminators. Scanner findings
  never count as execution results.
- **Bindings-conformance runner** (`bindings_conformance.py`).
  - Keep `REQUIRED_BINDINGS` and `REQUIRED_SEMANTICS`.
  - A default run may leave out only a binding that `PLATFORM_BINDINGS` ties to
    another platform. The output names every binding that did not run, and a
    missing adapter stays an error.
  - Omitted, duplicate or unknown case IDs stay errors.
  - A recorded deviation whose binding now matches canonical must fail.

## Always check

- **Negative tests.** Every gate change comes with a test showing the gate
  rejects the bad input it is meant to catch.
- **Observation protocol.** It has three implementations, and a change to one
  must be mirrored in the others:
  - `docker/clips-reference/ferric-clips-observer.c`;
  - `crates/ferric-rules-cli/src/commands/compat_observe.rs`;
  - `compat/clips_oracle.py` (native record parsing and HMAC checks),
    `compat/oracle.py`, `compat/run.py` and `compat/projection.py`.

  Scenario size limits must also stay identical across the three.

- **Lockfile.** `uv.lock` stays current; `//tools/dependency-policy:ferric_tools_lock_test`
  fails when it is not.
- **New modules and programs.** A new package below `src/ferric_tools/` needs its
  `py_library`, and a new program its `py_binary`, in `BUILD.bazel`; tests in a
  subdirectory of `tests/` have no target, and only the ones directly in `tests/` are
  reported when they lack one.
- **What ran.** `gate_test` prints how many cases and outcomes it accepted. They
  equal the cases of the corpus manifest and of the policies.

## Evidence required

- A "weakens the gate" finding must name a concrete manifest, observation or
  policy input that is accepted after the change but was rejected before, and
  cite the condition that changed.
