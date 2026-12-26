# Review instructions: `crates/ferric-rules-core`

These checks add to the root `REVIEW.md` for changes under this directory. This
crate is the Rete network. Its bugs surface as wrong firings, wrong firing
order, state that diverges after a snapshot restore, or complexity-class
regressions, and they rarely show up in a small test.

## Treat as Important

- **Observable order comes from recorded chronology.** Firing, propagation and
  focus order must never depend on any of these:
  - `FxHashMap` / `FxHashSet` / `SlotMap` iteration order;
  - raw `TokenId` / `FactId` comparisons.

  Use timestamps, `ActivationSeq`, `Decision::order`, `TokenStore::birth`, beta
  `NodeId` or `OrderedSet`. A birth alone does not tell when a node below the token has
  got it, which decides about the order of a retraction (`rete/copies.rs`).
  FxHash is stable run to run, so this does not show up as flakiness. It shows
  up after a snapshot restore, which rebuilds maps, and after slot reuse. Both
  break the `docs/snapshots.md` promise that a restore preserves later rule
  behaviour. The established pattern: `collect_subtree` may list tokens in any
  order, and `rete/retract.rs` then sorts what they release by explicit keys
  (`TransitionKey`).

- **Indexed and scan paths agree.** `collect_candidate_facts` and
  `indexed_parent_tokens` (`rete.rs`) switch to a hash index at
  `INDEX_SCAN_THRESHOLD` (16). A search of a negative or exists node uses one from two
  facts on (`facts_to_search`), but one of a part of multifields only if it would look at
  16 facts. All paths must find the same matches in the same order: alpha oldest-first,
  beta newest-first or in the node's `LateOrder`. With several equalities, the shortest
  bucket is taken. Beta memories index by `AtomKey` and alpha memories by `value_hash`
  (`fact.rs`). A change to `values_join_eq`, `AtomKey`, `AtomKey::from_value` or
  `value_hash` must keep "join `Equal` ⇔ equal `AtomKey`" and "join `Equal` ⇒ equal
  `value_hash`" true; Kani harnesses in `rete/kani_proofs.rs` and `fact/kani_proofs.rs`
  state them. Otherwise results change only once a memory holds 16 or more entries.
  Other values can have the same hash, so a path that takes the facts of an alpha index
  for matches, without the join tests, is wrong.
- **Index maintenance.** Flag any of these:
  - writing to an indexed beta memory with plain `BetaMemory::insert` instead of
    `insert_indexed`;
  - calling `request_index_empty` / `request_var_index_empty` on a memory that
    may already be populated (online rule installation reuses populated
    memories);
  - a new matching path that bypasses `indexable_tests`, `searchable_tests` and the
    indexes, which silently becomes Θ(N²);
  - filing facts under every field of a multifield before a search needs that. It takes
    longer than to look through the fact, whenever one comes or goes, and rule bases keep
    long lists in one fact that they replace all the time. The first search that would
    look at many facts makes these indexes (`index_parts`). A fact that is being retracted
    belongs there too, although the fact base has lost it;
  - a search that goes another way if these indexes are not there yet. A restored engine
    makes them anew, and its count of split attempts has to be the same;
  - a change to `index_keys` or `search_keys` (`alpha.rs`) after which a fact that
    matches a value in an indexed field is not filed under every search key of the
    value. A `not` would then pass on a partial match that the fact blocks.

  The compiler (`compiler.rs`) and activation (`rete.rs`) must pick tests
  through the same selection: `searchable_tests` for alpha memories, and
  `indexable_tests` for beta memories.

- **Nodes that compare alike share the result.** Rules that differ only in a test CE have
  nodes of their own, but the same comparisons. `rete/compare.rs` makes these once for all
  nodes that a match enters in one turn, that a partial match enters, or that look for a
  replacement of a retracted match. If a fact can be split in several ways, that goes for
  each split that matches (`ComparedMatches`, `FoundSplits`, `FurtherSplits`), because
  finding them takes a search. What a match has decided about at all of these nodes is
  left out, and a search goes on only as far as one of them needs. A path that compares
  for each node on its own takes
  facts x rules. The results are only good as long as neither the facts nor the memory
  before the nodes change, which depends on the order in which nodes are entered.
  The tests of these nodes mostly read the same values too, so `Viewed`
  (`rete/host_tests.rs`) keeps those of the last ones. Each `Read` names the fact or the
  partial match that its value is from, and a new kind of read has to do so as well.

- **Native comparisons.** A `Comparison` (`comparison.rs`) must give the result of
  the CLIPS call it replaces, in the alpha form (`ConstantTestType::Compare` and
  `CompareSlot`) and in the join form (`JoinTestType::Compare`):
  - `eq` and `neq` are type-sensitive, and the other functions numeric;
  - INTEGER sums wrap, and an offset stays on its own operand, because moving it
    changes how FLOATs round;
  - every function but `eq` is true for NaN;
  - an error names the function in the source, and the first of its arguments that is
    no number. A comparison with the field on the right is `Comparison::exchanged`;
  - `NotEqual` is not `!Equal`: a call that is an error, such as a sum with a
    non-numeric operand, is `TestOutcome::Error` for both, and `Void` operands
    fail both.

  `field_comparison_tests.rs` in the runtime compares every lowered shape with
  the evaluator. A new shape belongs there.

- **An error is not a test that fails.** A test that can be an error is
  evaluated when CLIPS evaluates it, and its error reaches the host once:
  - A path that asks only whether a match `passed()` drops the error. It is right
    for a test without `can_err()`, and for facts that were tested before.
  - An index, a reordered test or a test that is skipped must not hide an error
    of an earlier test. `indexable_tests` therefore stops at the first test that
    can be one, and a pattern whose tests depend on their order is walked
    (`pattern_walk.rs`).
  - What an error decides depends on the condition and on what led to it. Only
    `rete/search.rs` decides that for negated and existential nodes.

- **Scoping in negated groups.** Variables bound only inside `not` / `exists` /
  NCC subnetworks must not become visible to later patterns. Only `Scope::add_pattern`
  extends the `Scope` in `compiler.rs`, for a positive pattern, and groups work on a
  clone of it.
- **What a group is tied to.** `note_pattern` and `note_tests` note all that conditions
  read and refer to, in the order of CLIPS. If a group starts with another group, they
  go through the whole outer one before it has nodes (`look_ahead`), because CLIPS
  compares the inner one on that too, so nothing else may note a read.
- **Which rules use a node.** No rule ends inside a group, so the terminals below a node
  are not all of its rules. Code that needs them follows an NCC partner to its node
  (`rules_below`).
- **A token holds only what its own join binds** (`Token::values`). Rules share joins,
  so a join can bind what any number of them read. A token that copied what the
  tokens before it hold, or what other rules bind, would make memory, snapshots and
  the assertion of a fact quadratic in the number of rules. Tests and hosts look the
  rest up through `TokenStore::value`, and a rule gets the values that it reads by
  its own numbers (`RuleVariables`).
- **One copy of a large value.** Rules that differ only in a test CE have joins of
  their own, so a value that each token copied would take facts x width x rules. Tokens
  get what they bind from `FactValues` (`fact_values.rs`), through `bind_values`. A copy
  that a test needs is only made if that test reads the value. `FactValues` keeps
  nothing alive, but it must forget a fact before the fact's ID can mean something else,
  and when rules go, the facts that no pattern matches any more.
- **Failure-atomic rule installation.** Every fallible step (validation,
  variable map, node budget) runs before the network is mutated. A new `?` or
  early error return after node construction has started can leave a half-built
  network behind.
- **No counter wraparound.** `ActivationSeq`, `allocate_block_order`, timestamps and node
  IDs use checked arithmetic. On exhaustion each one either rebases every live
  holder, suspended ones included, or panics with a documented message. The clock of the
  tokens (`TokenStore::tick`) and the ranks of `NccMemory` count up from 0 in steps of
  one, and restore validation keeps them below `MAX_TOKEN_COUNTER`.
  - Beta `NodeId`s are never recycled: they are the creation chronology behind
    "newest subscriber first" and the priming of late rules. Neither are the
    numbers in `pattern_network.rs`, which order patterns.
  - User-input and restore paths use the `try_*` forms (for example
    `FactBase::try_assert_fact`, because `assert_fact` panics).
- **Complete cleanup.** Any new structure that holds a `TokenId`, `FactId`,
  `NodeId` or `RuleId` must be cleaned up in all three of `retract_fact`,
  `remove_rules` (including alpha-memory remapping) and `clear_working_memory`.
  It must also be covered by `validate_consistency`. Existing holders show the
  scale: agenda indexes, the terminals of the rules, beta variable indexes,
  `late_orders`, token births and entries,
  the decisions, lists and pass-throughs of match memories (`match_memory.rs`), and
  the parents, groups and holding results of NCC memories.
- **Snapshot state is untrusted input** (`snapshot.rs`).
  - A new field that is not derived, marked `serde(skip)` or given a silent
    `serde(default)`, loses data on restore.
  - A new persisted field without validation lets crafted bytes panic or corrupt
    the engine.
  - What tokens hold of their facts, what the groups of an NCC node read, and their keys
    are not persisted. `ReteNetwork::restore` finds them in the facts, the subnetwork and
    the tokens before anything else is checked. It has to find every read of a condition,
    so a node that starts to read something in a new way has to be known there, and it
    has to share what the live network shares, or a restored engine needs more memory.
    What it copies can be much larger than the snapshot, so it is charged by its size
    (`Storage`) as well as by the work.
  - A check that looks at each node on its own takes rules x matches, since rules that
    differ in a test CE have nodes of their own. What these nodes have in common is
    checked once (`Comparisons`, `GroupMembers`).
  - Persisted derived indexes must equal a from-scratch rebuild exactly
    (membership, order, no empty buckets). Otherwise `Engine::serialize`, which
    restores an engine from its bytes before it returns them, fails,
    and a live engine cannot be saved at all.
  - A derived index can be much larger than what it follows from, such as that of all
    fields of multifields. Leave it out of the snapshot and make it again before the
    validation, as `ReteNetwork::restore` does, within limits on the work and on the
    size (`index_size`), which saving checks as well. At that point nothing has been
    checked yet, so an entry that names a missing fact is an error and no broken
    invariant.
  - Matching spreads its work over the life of an engine, so repeating it can take far more
    than the allowance, and then the engine cannot be saved. Where each partial match
    waits for a greater value than its own, the search up to the match that decides takes
    N²/2 comparisons. So a decision has to be a match, but whether it is the first one is
    only checked as far as `MAX_FIRST_MATCH_WORK` reaches.
- **`AgendaKey` / `StrategyOrd` field order is semantics** (`agenda.rs`, derived
  `Ord`). Reordering fields, inserting one before `seq`, or ending the key on
  anything but the unique `seq` changes firing order. These types are also
  serialized.
- **Eq / Hash / Borrow consistency.**
  - `FerricString` hashes exactly like `str`.
  - `FactAddress` equality and hashing ignore the public index.
  - Floats compare by bit pattern, so `-0.0 ≠ 0.0`.
  - Structural fingerprints used for duplicate detection stay consistent with
    `structural_eq`.
- **Bounded recursion.** Recursion over network structure stays within the
  validated limits: `MAX_RULE_CONDITIONS` and `MAX_ALPHA_TESTS` in
  `compiler.rs`, plus the NCC depth and beta-path limits in `docs/snapshots.md`.
  Anything unbounded overflows the stack on user rules or crafted snapshots.
  The split search in `sequence.rs` goes by captures, of which a pattern can have
  thousands, so it keeps its place in a list. A list of matches that waits to
  enter the network, such as `Arriving::splits`, stays in proportion to the
  tokens, and so do the splits that nodes keep for each other (`FoundFacts`).
- **The limit on partial matches.** Tokens and activations are only created after
  `admits_partial_match`, in `store_token` and at terminals. Any number of rules can
  share the parent of a node, so whatever the node keeps for the parent's tokens has
  to count as well: the decisions of a `MatchMemory`, one for a token, and the
  partial matches and results in an `NccMemory`. A partial match counts once there,
  whether it is open, held or barred, so a result that takes over what another one
  held changes nothing, and neither does a fact that takes over a decision. These are
  only added after `admits_listed_fact`, and
  `release_listed_facts` follows every way in which they go; `validate_consistency`
  compares the count. A `LateOrder` does not count. It has a fixed size, and only the
  installation of a rule adds one. When either check refuses, the network drops all
  its matches, so whatever is still propagating must find its token gone and end:
  nothing may create or index state for a token it no longer finds. Without a limit
  the check is one branch.
- **The limit on split attempts.** Every length that a search or a walk tries for
  a capture, and every kept split that a partial match goes through, asks
  `SplitAttempts` first. A new loop over splits that does not lets a pattern run
  without bound. A search only reads the network, so when it gives up it seems to
  have found nothing, which is false: a `not` would let its token through. What
  follows from a search must therefore pass `admits_partial_match` or `must_stop`
  before it stores anything or has the host evaluate a condition (`run_checks`,
  `test_in_host` and `run_host_tests` ask for all conditions). `settle_decision` asks
  between the search for the next match and the release of the partial match. Every
  operation of `NetworkDrive` that can search ends with `must_stop`. A join that compares
  nothing takes all partial matches without a loop that asks, so while there is a limit a
  kept split is compared nevertheless (`uncompared_after`). The count must not depend on
  time, addresses or hash order. Without a limit each attempt costs one branch.
- **Equal keys mean equal tests.** Rules share a node by its `NodeKey` (`compiler.rs`),
  whose `matching` holds the tests of a join as CLIPS builds them
  (`CompilablePattern::join_key`). That does not say how a test runs, so its form,
  native or evaluated, must follow from it alone: not from whether a rule writes it as a
  constraint or a test CE, on which field, or with which slots beside it. The key holds
  the native tests as well, and restoring a snapshot compares them with those of the
  node. A rule with other native tests therefore gets a join of its own, which changes
  the order of ties. `tests/shared_joins.rs` in the runtime lists conditions that CLIPS
  shares or not; get new rows from `(watch compilations)` in CLIPS. A key can hold long
  expressions, and removing a rule can move all keys, so hashing one must not go
  through these.
- **Late nodes share what they copied.** The node of a rule that is added later has
  an order of its own for the matches that were there. It leads to the order that it
  was copied from (`LateOrder::copied`), also if that node has been removed. No node
  may keep something for each rule or match before it, in memory or in a snapshot,
  and a fact that enters it must not go through all the orders behind it
  (`BetaMemory::arrange`): with one fact and one rule after another, either is
  quadratic.
- **The beta root token.** The beta root memory holds exactly one permanent
  empty-prefix token (`seed_root_token`), and `validate_consistency` requires
  it, unless a limit on matching was exceeded. Nothing may retract or
  cascade-remove it. A leading `not`, `exists`, `test` or NCC, and an empty-LHS
  rule, start matching only from a left activation by that token:
  `prime_rule` at installation and `prime_cleared` on reset. A path that skips
  either leaves those rules silently never firing. Between `clear_matches` and
  `prime_cleared`, `unprimed` lists the root's children that wait for it. Whatever
  happens to their blockers until then, a negation among them passes nothing on. If its
  test CEs fail when it is primed, it is `barred`: as in CLIPS, no fact changes that
  before the next reset.

## Always check

- **Serde-derived types.** A change to the fields, variants or field order of a
  serde-derived type needs the full snapshot schema bump, because these types
  are reachable from the engine snapshot. The checklist is in
  `crates/ferric-rules-runtime/REVIEW.md`; restore validation goes in
  `snapshot.rs`.
- **Activation or blocker order changes** need all of:
  - CLIPS-verified corpus cases under `tests/clips_compat/corpus/`;
  - updated `gap` entries in its `manifest.json`. A gap records Ferric's exact
    current output, so fixing one means editing or removing it;
  - an update to the "Activation Ordering Contract" in `docs/compatibility.md`.
- **Online installation.** New node kinds or memories must be populated when
  facts already exist (`request_index`, `request_var_index`, `rete/install.rs`).
  `replay_facts` sends the facts through the new pattern nodes one by one, and no
  join may see a match of a new pattern before that, although its alpha memory
  can hold the fact already. The opposite goes for a pattern node that an older
  rule has: whatever memory the new rule reads there, `prime_upward` must find all
  matches in it, and no test of the pattern may run again. Tests should assert
  facts _before_ loading the rule.
- **One turn for a pattern node.** A match enters all nodes below a pattern node in
  one turn, newest first, whichever of the node's alpha memories they read
  (`end_patterns`, `enter_pattern`). Every memory must hold it before the first
  node is entered.
- **Per-fact or per-token loops.** Check new loops against
  `crates/ferric-rules/tests/scaling_tests.rs`. Those tests are `#[ignore]`, but
  the `scaling.yml` workflow runs `just scaling-check` on PRs to `main` that
  touch `crates/**`, so do not ask for local output there. A stacked PR gets no
  CI, so ask for its output.
- **Proof obligations.** If the PR changes a function that a Verus model cites
  or a Kani harness exercises, the root file's formal-verification rules apply.
  Run `grep -n '<file>.rs' verification/verus/*.rs` to find the models.
- **One match decides.** A negative or exists node finds the first match and nothing
  more, on whichever side something arrives (`rete/search.rs`). A new path that
  compares facts behind it, or that compares a decided partial match with a new fact
  although no node that compares alike needs it, evaluates tests that CLIPS does not and
  makes the work quadratic. When the fact goes,
  the search goes on behind it: `Candidates` are read before the fact leaves the alpha
  memory and its indexes. `rete/search_tests.rs` checks that no pair is compared twice.
- **Memory caller protocol.** The Verus memory models assume preconditions that
  `rete.rs` enforces, not the memories themselves. They are listed under "Caller
  protocol" in `verification/verus/match_memory.rs` and
  `ncc_memory.rs`, and in the abstractions of `beta_memory.rs`. For example:
  a decision is recorded before the partial match is passed on, and before
  `take_passed` and the cascade that follows it; a fresh `allocate_block_order` value
  for each `Decision`, also for one that replaces another; a token's
  own group key when it enters an `NccMemory`, `release_next` for every
  result that held matches, until it returns none, and what the token store holds for
  a token passed to `insert_indexed` / `remove_indexed`, so a token leaves the store
  after its memories. Only `bind_late_values` may add a value to stored tokens, before
  any memory is asked to index it. A new or
  changed call to a memory operation must keep them, even when no function a
  model cites changes.
