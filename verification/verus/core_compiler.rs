//! Verus model of the rule compiler's validation, beta-node budgeting,
//! alpha-path sharing and beta-node sharing in
//! `crates/ferric-rules-core/src/compiler.rs`, plus the compiler snapshot check of
//! both caches in `snapshot.rs`.
//!
//! Check with `verus --crate-type=lib verification/verus/core_compiler.rs`.
//!
//! # What is proved (unbounded: condition trees of any shape and depth,
//! any number of patterns, tests and compiled rules)
//!
//! * `validate_conditions` (compiler.rs:1243) — iterative limit scan and
//!   structural diagnostics, `theorem_validate_conditions_exact` and the
//!   postconditions of `validate_conditions` / `validate_conditions_accepts_exactly`:
//!   - the first worklist pass counts every condition node exactly once,
//!     nested NCC nodes and their contents included (`sizes`). A
//!     `ResourceLimit` is reported exactly for rules of more than 64 nodes,
//!     as `{ required: <the rule's node count>, limit: 64 }`, before any
//!     pattern test check. (This model found a defect: the limit used to be
//!     checked inside the scan, so every oversized rule reported
//!     `required: 65`.) At most 64 nodes and a failing pattern test check
//!     always give the pattern-test error;
//!   - it returns `Ok` exactly when the rule has at most 64 nodes, every
//!     pattern passes its test checks, and the declarative structure
//!     predicate holds: every NCC at every depth is non-empty, and no pattern
//!     binds one variable at two different slots (`top_member_ok`, `ncc_ok`,
//!     `pattern_ok`);
//!   - the error list is exactly the in-order list of per-node diagnostics
//!     (`top_errors`), all of kind E0005, and acceptance implies every NCC at
//!     every depth is non-empty (the `debug_assert!` in `group_node`,
//!     compiler.rs:1919).
//! * `validate_pattern_structure` (compiler.rs:1528): the variable-reuse loop
//!   over a hash map reports a diagnostic exactly when the most recent earlier
//!   binding of the same variable used a different slot, and reports none at
//!   all exactly when no variable is bound at two different slots
//!   (`lemma_reuse_errors_exact`).
//! * `maximum_new_beta_nodes` (compiler.rs:209) equals `demand`: the terminal, one
//!   node per condition and one partner per NCC, or one node for an empty LHS. It
//!   is at most 129 for validated rules; the modeled installation
//!   (`build_conditions` / `build_sequence` / `group_node` node allocations)
//!   allocates at most that many node IDs whichever nodes other rules have
//!   already, so after `validate_conditions` and
//!   `ensure_node_capacity(maximum_new_beta_nodes(..))` succeed the
//!   `allocate_node_id` `expect` (beta.rs:1769) can never fire: installation
//!   cannot partially fail (`compile_conditions`).
//! * Alpha-path sharing (`ensure_alpha_path`, compiler.rs:1563, over
//!   `create_entry_node` / `create_constant_test_node` / `create_memory`,
//!   alpha.rs:604/629/805): from `ReteCompiler::new()` /
//!   `AlphaNetwork::new()` every call preserves `state_wf`, which states that
//!   the cache maps distinct keys to distinct memories, has one entry per
//!   memory, and every cached memory's owner node walks back through its
//!   parents spelling the key's tests in reverse and ending at the key's
//!   entry node; children lists and parent links agree.
//!   - `theorem_alpha_sharing_exact`: two patterns receive the same alpha
//!     memory if and only if their keys (entry type and full test list) are
//!     equal;
//!   - `theorem_alpha_recompile_reuses`: compiling the same key again returns
//!     the same memory and leaves the alpha network and the cache unchanged.
//! * Snapshot acceptance (`theorem_snapshot_accepts_compiled_alpha_paths`):
//!   the model of the alpha-cache part of
//!   `ReteCompiler::validate_snapshot_checked` (snapshot.rs:3263-3317:
//!   cache size, `parents`/`owners` reconstruction, duplicate cached memory,
//!   owner lookup, test-by-test walk, entry match) returns `Ok` on every state
//!   produced by any sequence of `ensure_alpha_path` calls.
//! * Beta-node sharing (`pattern_node`, `predicate_node` and `group_node`,
//!   compiler.rs:1662/1880/1910, interleaved with the creation of nodes that are
//!   never shared): `shared_wf` states that node ids are distinct and
//!   allocated, cached keys and cached nodes are distinct, each cached node is what
//!   its key describes, and every node that can be shared is cached; it holds for
//!   `BetaNetwork::new()` / `ReteCompiler::new()` and is preserved by every step.
//!   - `theorem_sharing_exact`: two conditions get the same node if and only if
//!     their keys, which include the sequence plan here, are equal;
//!   - `theorem_snapshot_accepts_compiled_nodes`: the model of
//!     `ReteCompiler::validate_shared_nodes` (snapshot.rs:3424) returns `Ok` after
//!     any sequence of such steps.
//!
//! # Abstractions and simplifications (each also noted at its site)
//!
//! * A pattern (`CompilablePattern`, compiler.rs:56) keeps `negated`,
//!   `exists` and its variable bindings (symbol and slot as `u64` codes);
//!   `validate_pattern_tests` (compiler.rs:1343) is abstracted to its outcome
//!   `tests_ok`, and its error to `CompileErrorM::PatternTests` (Kani checks
//!   that function on production code). `join_key` and the conditions of a
//!   pattern are left out: nothing here validates them. Predicates keep their index
//!   and whether they have a join of their own. `Ncc` and `Exists` conditions are
//!   one kind, since validation and budgeting treat them alike. No
//!   pattern has a `fact_variable`, so `validate_fact_variables`, which only
//!   rejects misplaced ones, is not modeled.
//! * Diagnostic strings are abstracted to `ViolationM` tags; every one of
//!   them is built by `push_unsupported_structure_error` as an E0005
//!   `UnsupportedNestingCombination` (compiler.rs:1549). `ResourceLimit`
//!   keeps `required`/`limit` (its resource name is "rule conditions").
//! * `HashMap::insert`'s returned previous value is read with `get` just
//!   before the insert (this vstd's `insert` returns `()`), which the
//!   `HashMap` contract makes identical.
//! * The two caches are modeled by what their keys determine. Entry types and
//!   constant tests are `u64` codes compared by equality (the production keys
//!   derive `PartialEq`/`Hash`); `alpha_path_cache` is an association list
//!   with map semantics (lookup by key equality, insert only when absent);
//!   `tests` passed to `ensure_alpha_path` already includes the appended
//!   sequence test (compiler.rs:1570-1583). The fact base is empty, so
//!   `backfill_memory` (which only fills memories) is omitted.
//! * Node-allocation modeling keeps only the node-ID counter; whether a node is
//!   shared is a free input (`hits`), so the bound holds for every cache state.
//!   `prepare_var_map` (`VarMapOverflow`) is not modeled.
//! * In-place `Vec` element updates (`node_mut(..)`) are written as
//!   `Vec::remove` + `Vec::insert` at the same index, which yields the same
//!   vector. `AlphaNetwork` keeps `memory_count` for `memories.len()` /
//!   `next_memory_id` (the production asserts they agree). A ghost sequence
//!   `par` records which node's `children` received each node; it is erased
//!   and only states the invariant (it is what the snapshot check
//!   reconstructs as `parents`).
//! * The snapshot model omits the work budget (`Work::spend`, a resource
//!   limit, not a structural check) and the rule-ID checks; the 32-bit index
//!   conversion is implied by `nodes.len() == next_node_id: u32`. Its alpha
//!   and join parts are separate functions over separate state.
//! * Sharing model: production leaves the sequence plan of a pattern out of its
//!   `NodeKey`, lists all nodes with a key oldest first, and looks there for one with
//!   the plan. The model has the plan in the key instead, so that each entry of the
//!   cache has one node. The snapshot check's comparison of plans has no
//!   counterpart in production, which only finds the plan in the node, and its
//!   checks of the length and the order of a list are not modeled.
//!   The parts of a key are codes compared by equality;
//!   `BetaNetwork::nodes` (a `HashMap`) is an association list with distinct ids
//!   (map semantics; a fresh id is never present, so `insert` appends). A node keeps
//!   its parent, kind and join tests, and whether the host tests its matches and
//!   what it passes on; memories, children lists, bindings and the owners of host
//!   tests are not modeled, nor is a node that starts to have host tests with a
//!   later rule (`add_host_tests`), whose key has them from the start. Keys are
//!   free inputs: how `join_key` and `test_key` build them is not modeled. Neither is
//!   the check that what a key reads is bound before its node, and that a key which
//!   only one rule can have belongs to that rule (`validate_test_key`).
//! * Unsigned counters: `create_entry_node`/`create_constant_test_node`
//!   require `next_node_id < u32::MAX` and `create_memory` requires
//!   `memory_count < u32::MAX` (production uses unchecked `+= 1`, alpha.rs:495,
//!   516, 541); callers carry these as preconditions.
//!
//! # Trusted base
//!
//! Verus, Z3, and vstd (`Vec`, `HashMapWithView`, `HashSetWithView`
//! specifications and vstd's hash-table key-model axioms for `u32`/`u64`).
//! This file contains no `assume`, `admit`, `external_body`, `external`, or
//! `assume_specification`. `#[verifier::opaque]` only hides definitions for
//! performance; `#[verifier::rlimit(..)]` only raises the solver budget.
//!
//! # Known gaps
//!
//! * Hand transcription: fidelity rests on line-by-line comparison (each
//!   model function cites its production counterpart), not on compiling the
//!   production code. The Kani harnesses in compiler/kani_proofs.rs and
//!   snapshot/kani_proofs.rs check the production code on bounded inputs.
//! * Beta-node sharing is modeled at the level of keys and sequence plans only. Not
//!   modeled is an exception to it: `shared_node` also finds a node with another
//!   plan if the rule reads nothing of the pattern (nor hands on what it binds). Nor
//!   are the contents of beta nodes (tests, bindings, late bindings, memories,
//!   children), `remove_rules` cache remapping, backfill, memory indexes, or the
//!   runtime's `validate_pattern_tests` details.
//! * The source-level validator that emits E0001 (`validate_rule_patterns` in
//!   ferric-rules-runtime loader.rs) is modeled separately in
//!   verification/verus/pattern_restrictions.rs.
use vstd::prelude::*;
use vstd::hash_map::HashMapWithView;
use vstd::hash_set::HashSetWithView;

verus! {

/// `MAX_RULE_CONDITIONS` (compiler.rs:41).
pub const MAX_RULE_CONDITIONS: usize = 64;

/// Models `CompilablePattern` (compiler.rs:56): the flags and variable
/// bindings `(symbol, slot)` as `u64` codes; `tests_ok` is the outcome of
/// `validate_pattern_tests` (compiler.rs:1343) for this pattern.
pub struct PatternM {
    pub negated: bool,
    pub exists: bool,
    pub tests_ok: bool,
    pub variable_slots: Vec<(u64, u64)>,
}

/// Models `CompilableCondition` (compiler.rs:145). Validation and budgeting treat
/// `Ncc` and `Exists` groups alike, so both are `Ncc` here.
pub enum CondM {
    Pattern(PatternM),
    Predicate { condition_index: u32, own_join: bool },
    Ncc(Vec<CondM>),
}

/// The E0005 diagnostics built by `push_unsupported_structure_error`
/// (compiler.rs:1549), one tag per message: variable reuse (1124), empty NCC
/// (869), empty nested NCC (1094).
pub enum ViolationM {
    VariableReuse,
    EmptyNcc,
    EmptyNestedNcc,
}

/// Models `CompileError` (compiler.rs:230) as far as validation produces it.
pub enum CompileErrorM {
    ResourceLimit { required: usize, limit: usize },
    PatternTests,
    Validation(Vec<ViolationM>),
}

// ---------------------------------------------------------------------------
// Sizes
// ---------------------------------------------------------------------------

pub open spec fn size(c: CondM) -> nat
    decreases c, 1nat,
{
    match c {
        CondM::Ncc(children) => 1 + sizes(children@),
        _ => 1,
    }
}

pub open spec fn sizes(s: Seq<CondM>) -> nat
    decreases s, 0nat,
{
    if s.len() == 0 {
        0
    } else {
        sizes(s.drop_last()) + size(s.last())
    }
}

pub open spec fn tests_ok(c: CondM) -> bool
    decreases c, 1nat,
{
    match c {
        CondM::Pattern(p) => p.tests_ok,
        CondM::Predicate { .. } => true,
        CondM::Ncc(children) => all_tests_ok(children@),
    }
}

pub open spec fn all_tests_ok(s: Seq<CondM>) -> bool
    decreases s, 0nat,
{
    s.len() == 0 || (all_tests_ok(s.drop_last()) && tests_ok(s.last()))
}

proof fn lemma_append(a: Seq<CondM>, b: Seq<CondM>)
    ensures
        sizes(a + b) == sizes(a) + sizes(b),
        all_tests_ok(a + b) == (all_tests_ok(a) && all_tests_ok(b)),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        lemma_append(a, b.drop_last());
        assert((a + b).drop_last() =~= a + b.drop_last());
        assert((a + b).last() == b.last());
    }
}

pub open spec fn dv(s: Seq<&CondM>) -> Seq<CondM> {
    s.map_values(|c: &CondM| *c)
}

// ---------------------------------------------------------------------------
// Variable reuse
// ---------------------------------------------------------------------------

pub open spec fn bindings(v: Seq<(u64, u64)>) -> Map<u64, u64>
    decreases v.len(),
{
    if v.len() == 0 {
        Map::empty()
    } else {
        bindings(v.drop_last()).insert(v.last().0, v.last().1)
    }
}

pub open spec fn reuse_errors(v: Seq<(u64, u64)>) -> Seq<ViolationM>
    decreases v.len(),
{
    if v.len() == 0 {
        seq![]
    } else {
        let previous = bindings(v.drop_last());
        reuse_errors(v.drop_last()) + if previous.contains_key(v.last().0) && previous[v.last().0]
            != v.last().1 {
            seq![ViolationM::VariableReuse]
        } else {
            seq![]
        }
    }
}

pub open spec fn reuses_variable(v: Seq<(u64, u64)>) -> bool {
    exists|i: int, j: int| 0 <= i < j < v.len() && v[i].0 == v[j].0 && v[i].1 != v[j].1
}

proof fn lemma_bindings(v: Seq<(u64, u64)>, k: u64)
    ensures
        bindings(v).contains_key(k) <==> exists|i: int| 0 <= i < v.len() && v[i].0 == k,
        bindings(v).contains_key(k) ==> exists|i: int|
            0 <= i < v.len() && v[i].0 == k && v[i].1 == bindings(v)[k],
        bindings(v).contains_key(k) && !reuses_variable(v) ==> forall|i: int|
            0 <= i < v.len() && v[i].0 == k ==> v[i].1 == bindings(v)[k],
    decreases v.len(),
{
    if v.len() > 0 {
        let w = v.drop_last();
        lemma_bindings(w, k);
        if !reuses_variable(v) {
            assert(!reuses_variable(w)) by {
                if reuses_variable(w) {
                    let (i, j) = choose|i: int, j: int|
                        0 <= i < j < w.len() && w[i].0 == w[j].0 && w[i].1 != w[j].1;
                    assert(v[i] == w[i] && v[j] == w[j]);
                }
            }
        }
        if exists|i: int| 0 <= i < v.len() && v[i].0 == k {
            let i = choose|i: int| 0 <= i < v.len() && v[i].0 == k;
            if i < w.len() {
                assert(w[i] == v[i]);
            }
        }
        if exists|i: int| 0 <= i < w.len() && w[i].0 == k {
            let i = choose|i: int| 0 <= i < w.len() && w[i].0 == k;
            assert(v[i] == w[i]);
        }
        if v.last().0 == k {
            assert(v[v.len() - 1].0 == k);
            if !reuses_variable(v) {
                assert forall|i: int| 0 <= i < v.len() && v[i].0 == k implies v[i].1
                    == bindings(v)[k] by {
                    if i < v.len() - 1 {
                        assert(!(v[i].0 == v[v.len() - 1].0 && v[i].1 != v[v.len() - 1].1));
                    }
                }
            }
        } else if bindings(v).contains_key(k) {
            let i = choose|i: int| 0 <= i < w.len() && w[i].0 == k && w[i].1 == bindings(w)[k];
            assert(v[i] == w[i]);
            if !reuses_variable(v) {
                assert forall|i: int| 0 <= i < v.len() && v[i].0 == k implies v[i].1
                    == bindings(v)[k] by {
                    assert(i < w.len());
                    assert(v[i] == w[i]);
                }
            }
        }
    }
}

/// The error list of the reuse loop is empty exactly when no variable is
/// bound at two different slots.
proof fn lemma_reuse_errors_exact(v: Seq<(u64, u64)>)
    ensures
        (reuse_errors(v).len() == 0) == !reuses_variable(v),
    decreases v.len(),
{
    if v.len() > 0 {
        let w = v.drop_last();
        let (k, s) = v.last();
        lemma_reuse_errors_exact(w);
        lemma_bindings(w, k);
        let previous = bindings(w);
        let tail_error = previous.contains_key(k) && previous[k] != s;
        assert(reuse_errors(v).len() == reuse_errors(w).len() + if tail_error {
            1int
        } else {
            0int
        });
        if reuses_variable(w) {
            let (i, j) = choose|i: int, j: int|
                0 <= i < j < w.len() && w[i].0 == w[j].0 && w[i].1 != w[j].1;
            assert(v[i] == w[i] && v[j] == w[j]);
            assert(reuses_variable(v));
        } else {
            if tail_error {
                let i = choose|i: int|
                    0 <= i < w.len() && w[i].0 == k && w[i].1 == previous[k];
                assert(v[i] == w[i]);
                assert(v[v.len() - 1] == (k, s));
                assert(reuses_variable(v));
            } else {
                assert(!reuses_variable(v)) by {
                    if reuses_variable(v) {
                        let (i, j) = choose|i: int, j: int|
                            0 <= i < j < v.len() && v[i].0 == v[j].0 && v[i].1 != v[j].1;
                        if j < v.len() - 1 {
                            assert(v[i] == w[i] && v[j] == w[j]);
                        } else {
                            assert(v[j] == (k, s));
                            assert(v[i] == w[i]);
                            assert(previous.contains_key(k));
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Structural diagnostics
// ---------------------------------------------------------------------------

pub open spec fn pattern_errors(p: PatternM) -> Seq<ViolationM> {
    reuse_errors(p.variable_slots@)
}

pub open spec fn ncc_member_errors(c: CondM) -> Seq<ViolationM>
    decreases c, 1nat,
{
    match c {
        CondM::Pattern(p) => pattern_errors(p),
        CondM::Predicate { .. } => seq![],
        CondM::Ncc(inner) => if inner.len() == 0 {
            seq![ViolationM::EmptyNestedNcc]
        } else {
            ncc_errors(inner@)
        },
    }
}

pub open spec fn ncc_errors(s: Seq<CondM>) -> Seq<ViolationM>
    decreases s, 0nat,
{
    if s.len() == 0 {
        seq![]
    } else {
        ncc_errors(s.drop_last()) + ncc_member_errors(s.last())
    }
}

pub open spec fn top_member_errors(c: CondM) -> Seq<ViolationM> {
    match c {
        CondM::Pattern(p) => pattern_errors(p),
        CondM::Predicate { .. } => seq![],
        CondM::Ncc(sub) => if sub.len() == 0 {
            seq![ViolationM::EmptyNcc]
        } else {
            ncc_errors(sub@)
        },
    }
}

pub open spec fn top_errors(s: Seq<CondM>) -> Seq<ViolationM>
    decreases s.len(),
{
    if s.len() == 0 {
        seq![]
    } else {
        top_errors(s.drop_last()) + top_member_errors(s.last())
    }
}

proof fn lemma_size_member(s: Seq<CondM>, i: int)
    requires
        0 <= i < s.len(),
    ensures
        size(s[i]) <= sizes(s),
    decreases s.len(),
{
    if i < s.len() - 1 {
        lemma_size_member(s.drop_last(), i);
        assert(s.drop_last()[i] == s[i]);
    }
}

/// Models `ReteCompiler::validate_pattern_structure` (compiler.rs:1528).
fn validate_pattern_structure(pattern: &PatternM, errors: &mut Vec<ViolationM>)
    ensures
        final(errors)@ == old(errors)@ + pattern_errors(*pattern),
{
    let ghost base = errors@;
    let mut variable_bindings: HashMapWithView<u64, u64> = HashMapWithView::new();
    let mut i: usize = 0;
    let ghost v = pattern.variable_slots@;
    while i < pattern.variable_slots.len()
        invariant
            v == pattern.variable_slots@,
            i <= v.len(),
            variable_bindings@ == bindings(v.take(i as int)),
            errors@ == base + reuse_errors(v.take(i as int)),
        decreases v.len() - i,
    {
        let (var_sym, slot) = pattern.variable_slots[i];
        let ghost prefix = v.take(i as int);
        // `HashMap::insert` returns the previous value; this vstd version's
        // `insert` returns `()`, so the previous value is read just before.
        let previous = match variable_bindings.get(&var_sym) {
            Some(previous_slot) => Some(*previous_slot),
            None => None,
        };
        variable_bindings.insert(var_sym, slot);
        proof {
            assert(v.take(i + 1).drop_last() =~= prefix);
            assert(v.take(i + 1).last() == (var_sym, slot));
        }
        if let Some(previous_slot) = previous {
            if previous_slot != slot {
                errors.push(ViolationM::VariableReuse);
            }
        }
        i += 1;
        proof {
            assert(errors@ =~= base + reuse_errors(v.take(i as int)));
        }
    }
    proof {
        assert(v.take(v.len() as int) =~= v);
        assert(errors@ =~= base + pattern_errors(*pattern));
    }
}

/// Models `ReteCompiler::validate_ncc_conditions` (compiler.rs:1493).
fn validate_ncc_conditions(subconditions: &Vec<CondM>, errors: &mut Vec<ViolationM>)
    ensures
        final(errors)@ == old(errors)@ + ncc_errors(subconditions@),
    decreases sizes(subconditions@),
{
    let ghost base = errors@;
    let ghost s = subconditions@;
    let mut idx: usize = 0;
    while idx < subconditions.len()
        invariant
            s == subconditions@,
            idx <= s.len(),
            errors@ == base + ncc_errors(s.take(idx as int)),
        decreases s.len() - idx,
    {
        proof {
            assert(s.take(idx + 1).drop_last() =~= s.take(idx as int));
            assert(s.take(idx + 1).last() == s[idx as int]);
        }
        let ghost before = errors@;
        match &subconditions[idx] {
            CondM::Pattern(pattern) => {
                validate_pattern_structure(pattern, errors);
            },
            CondM::Predicate { .. } => {},
            CondM::Ncc(inner) => {
                if inner.len() == 0 {
                    errors.push(ViolationM::EmptyNestedNcc);
                } else {
                    proof {
                        lemma_size_member(s, idx as int);
                    }
                    validate_ncc_conditions(inner, errors);
                }
            },
        }
        proof {
            assert(errors@ == before + ncc_member_errors(s[idx as int]));
            assert(ncc_errors(s.take(idx + 1)) == ncc_errors(s.take(idx as int)) + ncc_member_errors(
                s[idx as int],
            ));
        }
        idx += 1;
        proof {
            assert(errors@ =~= base + ncc_errors(s.take(idx as int)));
        }
    }
    proof {
        assert(s.take(s.len() as int) =~= s);
    }
}

/// Models `ReteCompiler::finish_validation` (compiler.rs:1520).
fn finish_validation(errors: Vec<ViolationM>) -> (r: Result<(), CompileErrorM>)
    ensures
        r matches Ok(()) <==> errors@.len() == 0,
        r matches Err(CompileErrorM::Validation(e)) ==> e@ == errors@,
        !(r matches Err(CompileErrorM::ResourceLimit { .. })),
        !(r matches Err(CompileErrorM::PatternTests)),
{
    if errors.len() == 0 {
        Ok(())
    } else {
        Err(CompileErrorM::Validation(errors))
    }
}

/// Models `ReteCompiler::validate_conditions` (compiler.rs:1243).
///
/// The precondition only says the node count fits in `usize`: every node is
/// a distinct heap object, so it always holds for in-memory rules.
fn validate_conditions(conditions: &Vec<CondM>) -> (r: Result<(), CompileErrorM>)
    requires
        sizes(conditions@) <= usize::MAX,
    ensures
        r matches Ok(()) ==> sizes(conditions@) <= 64 && all_tests_ok(conditions@) && top_errors(
            conditions@,
        ).len() == 0,
        (r matches Err(CompileErrorM::ResourceLimit { .. })) <==> sizes(conditions@) > 64,
        r matches Err(CompileErrorM::ResourceLimit { required, limit }) ==> required == sizes(
            conditions@,
        ) && limit == 64,
        r matches Err(CompileErrorM::PatternTests) ==> sizes(conditions@) <= 64 && !all_tests_ok(
            conditions@,
        ),
        sizes(conditions@) <= 64 && !all_tests_ok(conditions@) ==> r matches Err(
            CompileErrorM::PatternTests,
        ),
        sizes(conditions@) <= 64 && all_tests_ok(conditions@) ==> match r {
            Ok(()) => top_errors(conditions@).len() == 0,
            Err(CompileErrorM::Validation(e)) => e@ == top_errors(conditions@) && e@.len() > 0,
            _ => false,
        },
{
    let mut pending: Vec<&CondM> = Vec::new();
    let mut i: usize = 0;
    while i < conditions.len()
        invariant
            i <= conditions.len(),
            dv(pending@) == conditions@.take(i as int),
        decreases conditions.len() - i,
    {
        pending.push(&conditions[i]);
        i += 1;
        proof {
            assert(conditions@.take(i as int) =~= conditions@.take(i - 1).push(conditions@[i - 1]));
        }
    }
    proof {
        assert(conditions@.take(conditions.len() as int) =~= conditions@);
    }
    // Pass 1: count every node (nested NCC nodes and their members).
    let mut count: usize = 0;
    while pending.len() > 0
        invariant
            count + sizes(dv(pending@)) == sizes(conditions@),
            sizes(conditions@) <= usize::MAX,
        decreases sizes(dv(pending@)),
    {
        let ghost before = dv(pending@);
        let condition = pending.pop().unwrap();
        proof {
            assert(before.drop_last() =~= dv(pending@));
            assert(before.last() == *condition);
            assert(sizes(before) == sizes(dv(pending@)) + size(*condition));
        }
        count += 1;
        if let CondM::Ncc(children) = condition {
            let ghost rest = dv(pending@);
            let mut j: usize = 0;
            while j < children.len()
                invariant
                    j <= children.len(),
                    dv(pending@) == rest + children@.take(j as int),
                decreases children.len() - j,
            {
                pending.push(&children[j]);
                j += 1;
                proof {
                    assert(rest + children@.take(j as int) =~= (rest + children@.take(j - 1)).push(
                        children@[j - 1],
                    ));
                }
            }
            proof {
                assert(children@.take(children.len() as int) =~= children@);
                lemma_append(rest, children@);
            }
        }
    }
    // `check_limit("rule conditions", count, MAX_RULE_CONDITIONS)?`
    if count > MAX_RULE_CONDITIONS {
        return Err(CompileErrorM::ResourceLimit { required: count, limit: MAX_RULE_CONDITIONS });
    }
    // Pass 2: the pattern test checks, over a fresh worklist.
    let mut pending: Vec<&CondM> = Vec::new();
    let mut i: usize = 0;
    while i < conditions.len()
        invariant
            i <= conditions.len(),
            dv(pending@) == conditions@.take(i as int),
        decreases conditions.len() - i,
    {
        pending.push(&conditions[i]);
        i += 1;
        proof {
            assert(conditions@.take(i as int) =~= conditions@.take(i - 1).push(conditions@[i - 1]));
        }
    }
    proof {
        assert(conditions@.take(conditions.len() as int) =~= conditions@);
    }
    while pending.len() > 0
        invariant
            sizes(conditions@) <= 64,
            all_tests_ok(conditions@) == all_tests_ok(dv(pending@)),
        decreases sizes(dv(pending@)),
    {

        let ghost before = dv(pending@);
        let condition = pending.pop().unwrap();
        proof {
            assert(before.drop_last() =~= dv(pending@));
            assert(before.last() == *condition);
            assert(sizes(before) == sizes(dv(pending@)) + size(*condition));
            assert(all_tests_ok(before) == (all_tests_ok(dv(pending@)) && tests_ok(*condition)));
        }
        match condition {
            CondM::Pattern(pattern) => {
                // `validate_pattern_tests(pattern)?`, abstracted to its outcome.
                if !pattern.tests_ok {
                    return Err(CompileErrorM::PatternTests);
                }
            },
            CondM::Ncc(children) => {
                let ghost rest = dv(pending@);
                let mut j: usize = 0;
                while j < children.len()
                    invariant
                        j <= children.len(),
                        dv(pending@) == rest + children@.take(j as int),
                    decreases children.len() - j,
                {
                    pending.push(&children[j]);
                    j += 1;
                    proof {
                        assert(rest + children@.take(j as int) =~= (rest + children@.take(j - 1)).push(
                            children@[j - 1],
                        ));
                    }
                }
                proof {
                    assert(children@.take(children.len() as int) =~= children@);
                    lemma_append(rest, children@);
                }
            },
            CondM::Predicate { .. } => {},
        }
    }
    let mut errors: Vec<ViolationM> = Vec::new();
    let ghost s = conditions@;
    let mut condition_idx: usize = 0;
    while condition_idx < conditions.len()
        invariant
            s == conditions@,
            condition_idx <= s.len(),
            errors@ == top_errors(s.take(condition_idx as int)),
        decreases s.len() - condition_idx,
    {
        proof {
            assert(s.take(condition_idx + 1).drop_last() =~= s.take(condition_idx as int));
            assert(s.take(condition_idx + 1).last() == s[condition_idx as int]);
        }
        match &conditions[condition_idx] {
            CondM::Pattern(pattern) => {
                validate_pattern_structure(pattern, &mut errors);
            },
            CondM::Predicate { .. } => {},
            CondM::Ncc(subconditions) => {
                if subconditions.len() == 0 {
                    errors.push(ViolationM::EmptyNcc);
                } else {
                    validate_ncc_conditions(subconditions, &mut errors);
                }
            },
        }
        condition_idx += 1;
        proof {
            assert(errors@ =~= top_errors(s.take(condition_idx as int)));
        }
    }
    proof {
        assert(s.take(s.len() as int) =~= s);
    }
    finish_validation(errors)
}


// ---------------------------------------------------------------------------
// Declarative characterization of the structural diagnostics
// ---------------------------------------------------------------------------

/// A pattern needs no diagnostic: no variable bound at two different slots.
pub open spec fn pattern_ok(p: PatternM) -> bool {
    !reuses_variable(p.variable_slots@)
}

/// Inside an NCC: nested NCCs must be non-empty and well formed themselves.
pub open spec fn ncc_member_ok(c: CondM) -> bool
    decreases c, 1nat,
{
    match c {
        CondM::Pattern(p) => pattern_ok(p),
        CondM::Predicate { .. } => true,
        CondM::Ncc(inner) => inner.len() > 0 && ncc_ok(inner@),
    }
}

pub open spec fn ncc_ok(s: Seq<CondM>) -> bool
    decreases s, 0nat,
{
    s.len() == 0 || (ncc_ok(s.drop_last()) && ncc_member_ok(s.last()))
}

/// At the top level: NCCs must be non-empty and well formed.
pub open spec fn top_member_ok(c: CondM) -> bool {
    match c {
        CondM::Pattern(p) => pattern_ok(p),
        CondM::Predicate { .. } => true,
        CondM::Ncc(sub) => sub.len() > 0 && ncc_ok(sub@),
    }
}

/// Every NCC at every depth has at least one subcondition (the
/// `debug_assert!` in `group_node`, compiler.rs:1919).
pub open spec fn nccs_nonempty(c: CondM) -> bool
    decreases c, 1nat,
{
    match c {
        CondM::Ncc(children) => children.len() > 0 && all_nccs_nonempty(children@),
        _ => true,
    }
}

pub open spec fn all_nccs_nonempty(s: Seq<CondM>) -> bool
    decreases s, 0nat,
{
    s.len() == 0 || (all_nccs_nonempty(s.drop_last()) && nccs_nonempty(s.last()))
}

proof fn lemma_pattern_errors_exact(p: PatternM)
    ensures
        (pattern_errors(p).len() == 0) == pattern_ok(p),
{
    lemma_reuse_errors_exact(p.variable_slots@);
}

proof fn lemma_ncc_errors_exact(s: Seq<CondM>)
    ensures
        (ncc_errors(s).len() == 0) == ncc_ok(s),
        ncc_ok(s) ==> all_nccs_nonempty(s),
    decreases s, 0nat,
{
    if s.len() > 0 {
        lemma_ncc_errors_exact(s.drop_last());
        lemma_ncc_member_errors_exact(s.last());
    }
}

proof fn lemma_ncc_member_errors_exact(c: CondM)
    ensures
        (ncc_member_errors(c).len() == 0) == ncc_member_ok(c),
        ncc_member_ok(c) ==> nccs_nonempty(c),
    decreases c, 1nat,
{
    match c {
        CondM::Pattern(p) => lemma_pattern_errors_exact(p),
        CondM::Predicate { .. } => {},
        CondM::Ncc(inner) => {
            if inner.len() > 0 {
                lemma_ncc_errors_exact(inner@);
            }
        },
    }
}

proof fn lemma_top_errors_exact(s: Seq<CondM>)
    ensures
        (top_errors(s).len() == 0) == (forall|i: int| 0 <= i < s.len() ==> top_member_ok(#[trigger] s[i])),
        (top_errors(s).len() == 0) ==> all_nccs_nonempty(s),
    decreases s.len(),
{
    if s.len() > 0 {
        let w = s.drop_last();
        lemma_top_errors_exact(w);
        let c = s.last();
        match c {
            CondM::Pattern(p) => lemma_pattern_errors_exact(p),
            CondM::Predicate { .. } => {},
            CondM::Ncc(sub) => {
                if sub.len() > 0 {
                    lemma_ncc_errors_exact(sub@);
                }
            },
        }
        assert(top_errors(s).len() == top_errors(w).len() + top_member_errors(c).len());
        assert((top_member_errors(c).len() == 0) == top_member_ok(c));
        if forall|i: int| 0 <= i < s.len() ==> top_member_ok(#[trigger] s[i]) {
            assert forall|i: int| 0 <= i < w.len() implies top_member_ok(#[trigger] w[i]) by {
                assert(w[i] == s[i]);
            }
            assert(top_member_ok(s[s.len() - 1]));
        }
        if (forall|i: int| 0 <= i < w.len() ==> top_member_ok(#[trigger] w[i])) && top_member_ok(c) {
            assert forall|i: int| 0 <= i < s.len() implies top_member_ok(#[trigger] s[i]) by {
                if i < w.len() {
                    assert(w[i] == s[i]);
                }
            }
        }
        if top_errors(s).len() == 0 {
            assert(top_errors(w).len() == 0);
            assert(nccs_nonempty(c)) by {
                match c {
                    CondM::Ncc(sub) => {
                        assert(sub.len() > 0);
                        assert(ncc_ok(sub@));
                    },
                    _ => {},
                }
            }
            assert(all_nccs_nonempty(s));
        }
    }
}

/// The NCC well-formedness predicate in quantified form.
proof fn lemma_ncc_ok_forall(s: Seq<CondM>)
    ensures
        ncc_ok(s) == (forall|i: int| 0 <= i < s.len() ==> ncc_member_ok(#[trigger] s[i])),
    decreases s.len(),
{
    if s.len() > 0 {
        let w = s.drop_last();
        lemma_ncc_ok_forall(w);
        if forall|i: int| 0 <= i < s.len() ==> ncc_member_ok(#[trigger] s[i]) {
            assert forall|i: int| 0 <= i < w.len() implies ncc_member_ok(#[trigger] w[i]) by {
                assert(w[i] == s[i]);
            }
            assert(ncc_member_ok(s[s.len() - 1]));
        }
        if ncc_ok(s) {
            assert forall|i: int| 0 <= i < s.len() implies ncc_member_ok(#[trigger] s[i]) by {
                if i < w.len() {
                    assert(w[i] == s[i]);
                }
            }
        }
    }
}

/// Theorem (validate_conditions accepts exactly the specified rules): the
/// modeled validator returns `Ok` exactly when the rule has at most 64
/// condition nodes (counting nested NCC nodes and their contents), every
/// pattern passes its test checks, every NCC at every depth is non-empty, and no
/// pattern binds one variable at two slots.
proof fn theorem_validate_conditions_exact(conditions: Seq<CondM>, accepted: bool)
    requires
        accepted == (sizes(conditions) <= 64 && all_tests_ok(conditions) && top_errors(
            conditions,
        ).len() == 0),
    ensures
        accepted == (sizes(conditions) <= 64 && all_tests_ok(conditions) && forall|i: int|
            0 <= i < conditions.len() ==> top_member_ok(#[trigger] conditions[i])),
        accepted ==> all_nccs_nonempty(conditions),
{
    lemma_top_errors_exact(conditions);
}

/// Exec-level wrapper: the result of the modeled `validate_conditions`.
fn validate_conditions_accepts_exactly(conditions: &Vec<CondM>) -> (r: Result<(), CompileErrorM>)
    requires
        sizes(conditions@) <= usize::MAX,
    ensures
        r is Ok == (sizes(conditions@) <= 64 && all_tests_ok(conditions@) && forall|i: int|
            0 <= i < conditions@.len() ==> top_member_ok(#[trigger] conditions@[i])),
        r is Ok ==> all_nccs_nonempty(conditions@),
{
    let r = validate_conditions(conditions);
    proof {
        lemma_top_errors_exact(conditions@);
    }
    r
}


// ---------------------------------------------------------------------------
// Beta-node demand (`maximum_new_beta_nodes`) and installation
// ---------------------------------------------------------------------------

pub open spec fn nccs(c: CondM) -> nat
    decreases c, 1nat,
{
    match c {
        CondM::Ncc(children) => 1 + nccs_s(children@),
        _ => 0,
    }
}

pub open spec fn nccs_s(s: Seq<CondM>) -> nat
    decreases s, 0nat,
{
    if s.len() == 0 {
        0
    } else {
        nccs_s(s.drop_last()) + nccs(s.last())
    }
}

proof fn lemma_nccs_le_sizes(s: Seq<CondM>)
    ensures
        nccs_s(s) <= sizes(s),
    decreases s, 0nat,
{
    if s.len() > 0 {
        lemma_nccs_le_sizes(s.drop_last());
        lemma_nccs_le_size(s.last());
    }
}

proof fn lemma_nccs_le_size(c: CondM)
    ensures
        nccs(c) <= size(c),
    decreases c, 1nat,
{
    if let CondM::Ncc(children) = c {
        lemma_nccs_le_sizes(children@);
    }
}

proof fn lemma_nccs_append(a: Seq<CondM>, b: Seq<CondM>)
    ensures
        nccs_s(a + b) == nccs_s(a) + nccs_s(b),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        lemma_nccs_append(a, b.drop_last());
        assert((a + b).drop_last() =~= a + b.drop_last());
        assert((a + b).last() == b.last());
    }
}

proof fn lemma_take_step(s: Seq<CondM>, i: int)
    requires
        0 <= i < s.len(),
    ensures
        sizes(s.take(i + 1)) == sizes(s.take(i)) + size(s[i]),
        nccs_s(s.take(i + 1)) == nccs_s(s.take(i)) + nccs(s[i]),
        sizes(s.take(i + 1)) + nccs_s(s.take(i + 1)) <= sizes(s) + nccs_s(s),
        sizes(s.take(i + 1)) <= sizes(s),
{
    assert(s.take(i + 1).drop_last() =~= s.take(i));
    assert(s.take(i + 1).last() == s[i]);
    lemma_append(s.take(i + 1), s.skip(i + 1));
    lemma_nccs_append(s.take(i + 1), s.skip(i + 1));
    assert(s.take(i + 1) + s.skip(i + 1) =~= s);
}

/// The most nodes that the rule can need: the terminal, one per condition and
/// one more per group for its partner, or one that stands for an empty LHS.
pub open spec fn demand(s: Seq<CondM>) -> int {
    let nodes = sizes(s) + nccs_s(s);
    1 + if nodes > 1 {
        nodes as int
    } else {
        1
    }
}

/// Models `maximum_new_beta_nodes` (compiler.rs:209). Every call site runs
/// after validation (compiler.rs:986-995, 1019-1022, and plans built by
/// `plan_conditions` at compiler.rs:1031), which bounds the rule at 64
/// condition nodes; the `requires` records that.
fn maximum_new_beta_nodes(conditions: &Vec<CondM>) -> (r: usize)
    requires
        sizes(conditions@) <= 64,
    ensures
        r == demand(conditions@),
        r <= 1 + 2 * 64,
{
    let nodes = maximum_condition_nodes(conditions);
    // `.max(1)`
    1 + (if nodes > 1 {
        nodes
    } else {
        1
    })
}

/// Models `maximum_condition_nodes` (compiler.rs:214).
fn maximum_condition_nodes(conditions: &Vec<CondM>) -> (r: usize)
    requires
        sizes(conditions@) <= 64,
    ensures
        r == sizes(conditions@) + nccs_s(conditions@),
        r <= 2 * 64,
    decreases sizes(conditions@),
{
    let ghost s = conditions@;
    let mut sum: usize = 0;
    let mut i: usize = 0;
    while i < conditions.len()
        invariant
            s == conditions@,
            sizes(s) <= 64,
            i <= s.len(),
            sum == sizes(s.take(i as int)) + nccs_s(s.take(i as int)),
            sizes(s.take(i as int)) <= sizes(s),
        decreases s.len() - i,
    {
        proof {
            lemma_take_step(s, i as int);
            lemma_nccs_le_sizes(s.take(i + 1));
        }
        let term: usize = match &conditions[i] {
            CondM::Pattern(_) | CondM::Predicate { .. } => 1,
            CondM::Ncc(children) => {
                proof {
                    lemma_size_member(s, i as int);
                }
                2 + maximum_condition_nodes(children)
            },
        };
        sum = sum + term;
        i += 1;
    }
    proof {
        assert(s.take(s.len() as int) =~= s);
        lemma_nccs_le_sizes(s);
    }
    sum
}

/// Models the node-ID counter of `BetaNetwork` (beta.rs:859).
pub struct BetaM {
    pub next_node_id: u32,
}

/// Models `BetaNetwork::allocate_node_id` (beta.rs:1769). Production's
/// `checked_add(1).expect(..)` panics exactly when the counter is
/// `u32::MAX`; the `requires` makes every modeled caller prove it is not.
fn allocate_node_id(beta: &mut BetaM) -> (id: u32)
    requires
        old(beta).next_node_id < u32::MAX,
    ensures
        id == old(beta).next_node_id,
        final(beta).next_node_id == old(beta).next_node_id + 1,
{
    let id = beta.next_node_id;
    beta.next_node_id = beta.next_node_id + 1;
    id
}

/// Models `BetaNetwork::ensure_node_capacity` (beta.rs:1747).
fn ensure_node_capacity(beta: &BetaM, required: usize) -> (ok: bool)
    ensures
        ok == (required <= u32::MAX - beta.next_node_id),
{
    let available = (u32::MAX - beta.next_node_id) as usize;
    !(required > available)
}

/// Models the node allocations of `pattern_node` and `predicate_node`
/// (compiler.rs:1662/1880): one node, unless another rule has it (`hit`).
fn single_node(beta: &mut BetaM, hit: bool)
    requires
        old(beta).next_node_id < u32::MAX,
    ensures
        old(beta).next_node_id <= final(beta).next_node_id <= old(beta).next_node_id + 1,
{
    if !hit {
        allocate_node_id(beta);
    }
}

/// Models the node allocations of `group_node` (compiler.rs:1910): those of the
/// subnetwork, then the NCC node and its partner, unless another rule has them.
fn group_node(beta: &mut BetaM, subconditions: &Vec<CondM>, hits: &Vec<bool>, hit: bool)
    requires
        old(beta).next_node_id as int + 2 + sizes(subconditions@) + nccs_s(subconditions@)
            <= u32::MAX,
    ensures
        old(beta).next_node_id <= final(beta).next_node_id,
        final(beta).next_node_id as int <= old(beta).next_node_id as int + 2 + sizes(
            subconditions@,
        ) + nccs_s(subconditions@),
    decreases sizes(subconditions@), 1nat,
{
    build_sequence(beta, subconditions, hits);
    if !hit {
        // `create_ncc_node` creates both.
        allocate_node_id(beta);
        allocate_node_id(beta);
    }
}

/// Models the node allocations of `build_sequence` (compiler.rs:1206): each
/// condition in order. Test CEs without a join of their own go to the condition
/// before them and need no node.
fn build_sequence(beta: &mut BetaM, conditions: &Vec<CondM>, hits: &Vec<bool>)
    requires
        old(beta).next_node_id as int + sizes(conditions@) + nccs_s(conditions@) <= u32::MAX,
    ensures
        old(beta).next_node_id <= final(beta).next_node_id,
        final(beta).next_node_id as int <= old(beta).next_node_id as int + sizes(conditions@)
            + nccs_s(conditions@),
    decreases sizes(conditions@), 0nat,
{
    let ghost start = beta.next_node_id as int;
    let ghost s = conditions@;
    let mut i: usize = 0;
    while i < conditions.len()
        invariant
            s == conditions@,
            i <= s.len(),
            start + sizes(s) + nccs_s(s) <= u32::MAX,
            start <= beta.next_node_id as int <= start + sizes(s.take(i as int)) + nccs_s(
                s.take(i as int),
            ),
        decreases s.len() - i,
    {
        proof {
            lemma_take_step(s, i as int);
        }
        let hit = i < hits.len() && hits[i];
        let ghost at = i;
        match &conditions[i] {
            CondM::Pattern(_) | CondM::Predicate { .. } => {
                single_node(beta, hit);
            },
            CondM::Ncc(subconditions) => {
                proof {
                    lemma_size_member(s, i as int);
                }
                group_node(beta, subconditions, hits, hit);
            },
        }
        i += 1;
        // `map_while` over the test CEs that the condition takes over.
        while i < conditions.len()
            invariant
                s == conditions@,
                at < i <= s.len(),
                start <= beta.next_node_id as int <= start + sizes(s.take(i as int)) + nccs_s(
                    s.take(i as int),
                ),
            decreases s.len() - i,
        {
            proof {
                lemma_take_step(s, i as int);
            }
            match &conditions[i] {
                CondM::Predicate { own_join: false, .. } => {
                    i += 1;
                },
                _ => {
                    break ;
                },
            }
        }
    }
    proof {
        assert(s.take(s.len() as int) =~= s);
    }
}

/// Models the node allocations of `build_conditions` (compiler.rs:1157): the
/// conditions or the node of an empty LHS, then the terminal.
fn build_conditions(beta: &mut BetaM, conditions: &Vec<CondM>, hits: &Vec<bool>, hit: bool)
    requires
        old(beta).next_node_id as int + demand(conditions@) <= u32::MAX,
    ensures
        old(beta).next_node_id <= final(beta).next_node_id,
        final(beta).next_node_id as int - old(beta).next_node_id as int <= demand(conditions@),
{
    if conditions.len() == 0 {
        single_node(beta, hit);
    } else {
        build_sequence(beta, conditions, hits);
    }
    let _terminal = allocate_node_id(beta);
}

/// Theorem (installation cannot partially fail): after `validate_conditions`
/// accepts a rule and `ensure_node_capacity(maximum_new_beta_nodes(..))`
/// succeeds — the sequence in `compile_conditions` (compiler.rs:1011) —
/// the modeled installation never reaches the node-ID `expect` panic,
/// whichever nodes other rules have already, and allocates at most the demand.
fn compile_conditions(beta: &mut BetaM, conditions: &Vec<CondM>, hits: &Vec<bool>, hit: bool) -> (installed: bool)
    requires
        sizes(conditions@) <= usize::MAX,
    ensures
        installed ==> final(beta).next_node_id as int - old(beta).next_node_id as int <= demand(
            conditions@,
        ) <= 1 + 2 * 64,
        !installed ==> final(beta).next_node_id == old(beta).next_node_id,
{
    if validate_conditions(conditions).is_err() {
        return false;
    }
    let demand = maximum_new_beta_nodes(conditions);
    if !ensure_node_capacity(beta, demand) {
        return false;
    }
    build_conditions(beta, conditions, hits, hit);
    true
}


// ---------------------------------------------------------------------------
// Alpha path sharing (`ensure_alpha_path`) and the snapshot cache check
// ---------------------------------------------------------------------------

/// Models `AlphaNode` (alpha.rs:142): an entry node for a fact type, or a
/// constant-test node. Entry types and tests are abstracted to `u64` codes
/// compared by equality (the production keys derive `Eq`/`Hash`).
pub enum AlphaKindM {
    Entry(u64),
    Test(u64),
}

pub struct AlphaNodeM {
    pub kind: AlphaKindM,
    pub children: Vec<u32>,
    pub memory: Option<u32>,
}

/// Models `AlphaNetwork` (alpha.rs:457): `nodes`, the number of memories
/// (`memories.len()` = `next_memory_id`), `entry_nodes`, `next_node_id`.
pub struct AlphaM {
    pub nodes: Vec<AlphaNodeM>,
    pub memory_count: u32,
    pub entry_nodes: HashMapWithView<u64, u32>,
    pub next_node_id: u32,
}

/// Models `AlphaPathKey` (compiler.rs:248).
pub struct AlphaKeyM {
    pub entry: u64,
    pub tests: Vec<u64>,
}

pub open spec fn kv(k: AlphaKeyM) -> (u64, Seq<u64>) {
    (k.entry, k.tests@)
}

/// `alpha_path_cache: HashMap<AlphaPathKey, AlphaMemoryId>` (compiler.rs:905),
/// modeled as an association list with map semantics (lookup by key
/// equality; new keys are added only when absent).
pub struct CompilerM {
    pub alpha_path_cache: Vec<(AlphaKeyM, u32)>,
}

pub open spec fn kind_of(nodes: Seq<AlphaNodeM>, i: int) -> AlphaKindM {
    nodes[i].kind
}

/// Walking from node `o` through the (ghost) parent links spells `tests`
/// backwards and ends at an entry node for `entry`: exactly what
/// `ReteCompiler::validate_snapshot_checked` checks for each cached key
/// (snapshot.rs:3294-3317: "cached alpha test mismatch", "cached alpha path
/// lacks ancestor", "cached alpha entry mismatch").
pub open spec fn spells(
    nodes: Seq<AlphaNodeM>,
    par: Seq<Option<u32>>,
    o: int,
    entry: u64,
    tests: Seq<u64>,
) -> bool
    decreases tests.len(),
{
    0 <= o < nodes.len() && o < par.len() && if tests.len() == 0 {
        nodes[o].kind == AlphaKindM::Entry(entry)
    } else {
        &&& nodes[o].kind == AlphaKindM::Test(tests.last())
        &&& par[o] is Some
        &&& spells(nodes, par, par[o]->Some_0 as int, entry, tests.drop_last())
    }
}

#[verifier::opaque]
pub open spec fn alpha_wf_parts(
    nodes: Seq<AlphaNodeM>,
    entries: Map<u64, u32>,
    memory_count: u32,
    next_node_id: int,
    par: Seq<Option<u32>>,
) -> bool {
    &&& nodes.len() == next_node_id
    &&& par.len() == nodes.len()
    &&& forall|i: int| 0 <= i < nodes.len() ==> ((#[trigger] nodes[i]).kind is Entry <==> par[i] is None)
    &&& forall|i: int|
        0 <= i < nodes.len() && (#[trigger] par[i]) is Some ==> par[i]->Some_0 < i && nodes[par[i]->Some_0 as int].children@.contains(i as u32)
    &&& forall|p: int, k: int|
        0 <= p < nodes.len() && 0 <= k < nodes[p].children@.len() ==> (#[trigger] nodes[p].children@[k]) < nodes.len()
            && par[nodes[p].children@[k] as int] == Some(p as u32)
    &&& forall|e: u64| #[trigger] entries.contains_key(e) ==> entries[e] < nodes.len()
        && nodes[entries[e] as int].kind == AlphaKindM::Entry(e)
    &&& forall|i: int| 0 <= i < nodes.len() && (#[trigger] nodes[i]).memory is Some ==> nodes[i].memory->Some_0 < memory_count
    &&& forall|i: int, j: int|
        0 <= i < nodes.len() && 0 <= j < nodes.len() && (#[trigger] nodes[i]).memory is Some && nodes[i].memory == (#[trigger] nodes[j]).memory ==> i == j
}

/// Structural invariant of the alpha network built by the compiler. `par`
/// is a ghost record of the node whose `children` list received each node;
/// it is what the snapshot check reconstructs as `parents` (snapshot.rs:3264).
pub open spec fn alpha_wf(a: AlphaM, par: Seq<Option<u32>>) -> bool {
    alpha_wf_parts(a.nodes@, a.entry_nodes@, a.memory_count, a.next_node_id as int, par)
}

#[verifier::opaque]
pub open spec fn cache_wf(c: Seq<(AlphaKeyM, u32)>, a: AlphaM, par: Seq<Option<u32>>) -> bool {
    let nodes = a.nodes@;
    &&& c.len() == a.memory_count
    &&& forall|j: int| 0 <= j < c.len() ==> (#[trigger] c[j]).1 < a.memory_count
    &&& forall|j: int, l: int| 0 <= j < l < c.len() ==> kv((#[trigger] c[j]).0) != kv((#[trigger] c[l]).0)
    &&& forall|j: int, l: int| 0 <= j < l < c.len() ==> (#[trigger] c[j]).1 != (#[trigger] c[l]).1
    &&& forall|j: int| 0 <= j < c.len() ==> #[trigger] has_owner(c, a, par, j)
    &&& forall|o: int| 0 <= o < nodes.len() && (#[trigger] nodes[o]).memory is Some ==> owned_by_cache(c, a, par, o)
}

/// Cached memory `j` has an owner node whose walk spells its key
/// ("cached alpha memory lacks owner", snapshot.rs:3288-3292).
pub open spec fn has_owner(c: Seq<(AlphaKeyM, u32)>, a: AlphaM, par: Seq<Option<u32>>, j: int) -> bool {
    exists|o: int|
        0 <= o < a.nodes@.len() && (#[trigger] a.nodes@[o]).memory == Some(c[j].1)
            && spells(a.nodes@, par, o, c[j].0.entry, c[j].0.tests@)
}

/// Every memory attached to a node is cached under the key its node spells.
pub open spec fn owned_by_cache(c: Seq<(AlphaKeyM, u32)>, a: AlphaM, par: Seq<Option<u32>>, o: int) -> bool {
    exists|j: int|
        0 <= j < c.len() && (#[trigger] c[j]).1 == a.nodes@[o].memory->Some_0
            && spells(a.nodes@, par, o, c[j].0.entry, c[j].0.tests@)
}

/// The walk from a node is deterministic, so a node spells at most one key.
proof fn lemma_spells_unique(
    nodes: Seq<AlphaNodeM>,
    par: Seq<Option<u32>>,
    o: int,
    e1: u64,
    t1: Seq<u64>,
    e2: u64,
    t2: Seq<u64>,
)
    requires
        spells(nodes, par, o, e1, t1),
        spells(nodes, par, o, e2, t2),
    ensures
        e1 == e2 && t1 == t2,
    decreases t1.len(),
{
    if t1.len() == 0 {
        if t2.len() > 0 {
            assert(nodes[o].kind == AlphaKindM::Entry(e1));
        }
    } else {
        if t2.len() == 0 {
            assert(nodes[o].kind == AlphaKindM::Test(t1.last()));
        } else {
            lemma_spells_unique(
                nodes,
                par,
                par[o]->Some_0 as int,
                e1,
                t1.drop_last(),
                e2,
                t2.drop_last(),
            );
            assert(t1 =~= t1.drop_last().push(t1.last()));
            assert(t2 =~= t2.drop_last().push(t2.last()));
        }
    }
}

/// Appending nodes and extending children lists preserves existing walks.
proof fn lemma_spells_frame(
    n1: Seq<AlphaNodeM>,
    p1: Seq<Option<u32>>,
    n2: Seq<AlphaNodeM>,
    p2: Seq<Option<u32>>,
    o: int,
    e: u64,
    t: Seq<u64>,
)
    requires
        spells(n1, p1, o, e, t),
        n1.len() <= n2.len(),
        n1.len() <= p1.len() <= p2.len(),
        forall|i: int| 0 <= i < n1.len() ==> (#[trigger] n2[i]).kind == n1[i].kind,
        forall|i: int| 0 <= i < n1.len() ==> (#[trigger] p2[i]) == p1[i],
    ensures
        spells(n2, p2, o, e, t),
    decreases t.len(),
{
    assert(n2[o].kind == n1[o].kind);
    assert(p2[o] == p1[o]);
    if t.len() > 0 {
        lemma_spells_frame(n1, p1, n2, p2, p1[o]->Some_0 as int, e, t.drop_last());
    }
}

/// Models `AlphaNetwork::create_entry_node` (alpha.rs:604).
fn create_entry_node(a: &mut AlphaM, entry_type: u64, Ghost(par): Ghost<Seq<Option<u32>>>) -> (r: (
    u32,
    Ghost<Seq<Option<u32>>>,
))
    requires
        alpha_wf(*old(a), par),
        old(a).next_node_id < u32::MAX,
    ensures
        alpha_wf(*final(a), r.1@),
        r.0 < final(a).nodes@.len(),
        final(a).nodes@[r.0 as int].kind == AlphaKindM::Entry(entry_type),
        final(a).nodes@[r.0 as int].memory is None || old(a).nodes@.len() > r.0,
        old(a).nodes@.len() <= final(a).nodes@.len() <= old(a).nodes@.len() + 1,
        final(a).next_node_id <= old(a).next_node_id + 1,
        final(a).memory_count == old(a).memory_count,
        par.len() <= r.1@.len(),
        forall|i: int| 0 <= i < old(a).nodes@.len() ==> #[trigger] final(a).nodes@[i] == old(a).nodes@[i],
        forall|i: int| 0 <= i < par.len() ==> #[trigger] r.1@[i] == par[i],
        r.0 >= old(a).nodes@.len() ==> final(a).nodes@[r.0 as int].memory is None,
        forall|k: int| old(a).nodes@.len() <= k < final(a).nodes@.len() ==> (#[trigger] final(a).nodes@[k]).memory is None && k == r.0,
        r.0 < old(a).nodes@.len() ==> final(a).nodes@ == old(a).nodes@ && r.1@ == par,
{
    proof {
        reveal(alpha_wf_parts);
    }
    if let Some(node_id) = a.entry_nodes.get(&entry_type) {
        return (*node_id, Ghost(par));
    }
    let node_id = a.next_node_id;
    a.next_node_id = a.next_node_id + 1;
    let node = AlphaNodeM { kind: AlphaKindM::Entry(entry_type), children: Vec::new(), memory: None };
    let ghost old_nodes = a.nodes@;
    a.nodes.push(node);
    a.entry_nodes.insert(entry_type, node_id);
    let ghost new_par = par.push(None);
    proof {
        let nodes = a.nodes@;
        assert(nodes == old_nodes.push(node));
        assert forall|i: int| 0 <= i < nodes.len() && (#[trigger] new_par[i]) is Some implies new_par[i]->Some_0
            < i && nodes[new_par[i]->Some_0 as int].children@.contains(i as u32) by {
            assert(i < old_nodes.len());
            assert(nodes[new_par[i]->Some_0 as int] == old_nodes[new_par[i]->Some_0 as int]);
        }
        assert forall|p: int, k: int|
            0 <= p < nodes.len() && 0 <= k < nodes[p].children@.len() implies (#[trigger] nodes[p].children@[k]) < nodes.len()
                && new_par[nodes[p].children@[k] as int] == Some(p as u32) by {
            assert(p < old_nodes.len());
            assert(nodes[p] == old_nodes[p]);
        }
        assert forall|i: int, j: int|
            0 <= i < nodes.len() && 0 <= j < nodes.len() && (#[trigger] nodes[i]).memory is Some && nodes[i].memory == (#[trigger] nodes[j]).memory implies i == j by {
            assert(i < old_nodes.len() && j < old_nodes.len());
            assert(nodes[i] == old_nodes[i] && nodes[j] == old_nodes[j]);
        }
    }
    (node_id, Ghost(new_par))
}

proof fn lemma_add_test_node(
    old_nodes: Seq<AlphaNodeM>,
    nodes: Seq<AlphaNodeM>,
    entries: Map<u64, u32>,
    memory_count: u32,
    par: Seq<Option<u32>>,
    parent: int,
    test: u64,
)
    requires
        alpha_wf_parts(old_nodes, entries, memory_count, old_nodes.len() as int, par),
        0 <= parent < old_nodes.len(),
        old_nodes.len() < u32::MAX,
        nodes.len() == old_nodes.len() + 1,
        nodes[old_nodes.len() as int].kind == AlphaKindM::Test(test),
        nodes[old_nodes.len() as int].memory is None,
        nodes[old_nodes.len() as int].children@.len() == 0,
        nodes[parent].kind == old_nodes[parent].kind,
        nodes[parent].memory == old_nodes[parent].memory,
        nodes[parent].children@ == old_nodes[parent].children@.push(old_nodes.len() as u32),
        forall|i: int| 0 <= i < old_nodes.len() && i != parent ==> #[trigger] nodes[i] == old_nodes[i],
    ensures
        alpha_wf_parts(nodes, entries, memory_count, nodes.len() as int, par.push(Some(parent as u32))),
{
    reveal(alpha_wf_parts);
    let new_par = par.push(Some(parent as u32));
    let n = old_nodes.len() as int;
    assert forall|i: int| 0 <= i < nodes.len() implies ((#[trigger] nodes[i]).kind is Entry <==> new_par[i] is None) by {
        if i < n && i != parent {
            assert(nodes[i] == old_nodes[i]);
        }
    }
    assert forall|i: int| 0 <= i < nodes.len() && (#[trigger] new_par[i]) is Some implies new_par[i]->Some_0
        < i && nodes[new_par[i]->Some_0 as int].children@.contains(i as u32) by {
        let p = new_par[i]->Some_0 as int;
        if i < n {
            assert(new_par[i] == par[i]);
            let cs = old_nodes[p].children@;
            let k = choose|k: int| 0 <= k < cs.len() && cs[k] == i as u32;
            if p == parent {
                assert(nodes[p].children@[k] == i as u32);
            } else {
                assert(nodes[p] == old_nodes[p]);
            }
        } else {
            assert(p == parent);
            assert(nodes[p].children@[nodes[p].children@.len() - 1] == i as u32);
        }
    }
    assert forall|p: int, k: int|
        0 <= p < nodes.len() && 0 <= k < nodes[p].children@.len() implies (#[trigger] nodes[p].children@[k]) < nodes.len()
            && new_par[nodes[p].children@[k] as int] == Some(p as u32) by {
        if p == parent {
            if k < old_nodes[p].children@.len() {
                assert(nodes[p].children@[k] == old_nodes[p].children@[k]);
            }
        } else if p < n {
            assert(nodes[p] == old_nodes[p]);
        }
    }
    assert forall|e: u64| #[trigger] entries.contains_key(e) implies entries[e] < nodes.len()
        && nodes[entries[e] as int].kind == AlphaKindM::Entry(e) by {
        let i = entries[e] as int;
        if i != parent {
            assert(nodes[i] == old_nodes[i]);
        }
    }
    assert forall|i: int| 0 <= i < nodes.len() && (#[trigger] nodes[i]).memory is Some implies nodes[i].memory->Some_0
        < memory_count by {
        if i != parent && i < n {
            assert(nodes[i] == old_nodes[i]);
        }
    }
    assert forall|i: int, j: int|
        0 <= i < nodes.len() && 0 <= j < nodes.len() && (#[trigger] nodes[i]).memory is Some && nodes[i].memory == (#[trigger] nodes[j]).memory implies i == j by {
        assert(i < n && j < n);
        if i != parent {
            assert(nodes[i] == old_nodes[i]);
        }
        if j != parent {
            assert(nodes[j] == old_nodes[j]);
        }
    }
}

/// Models `AlphaNetwork::create_constant_test_node` (alpha.rs:629). The
/// parent's `children.push` is done by taking the node out and putting it
/// back (`Vec::remove`/`insert`), which has the same effect on the vector as
/// production's in-place `node_mut(parent)` update.
fn create_constant_test_node(a: &mut AlphaM, parent: u32, test: u64, Ghost(par): Ghost<Seq<Option<u32>>>) -> (r: (
    u32,
    Ghost<Seq<Option<u32>>>,
))
    requires
        alpha_wf(*old(a), par),
        old(a).next_node_id < u32::MAX,
        parent < old(a).nodes@.len(),
    ensures
        alpha_wf(*final(a), r.1@),
        r.0 == old(a).nodes@.len(),
        final(a).nodes@.len() == old(a).nodes@.len() + 1,
        final(a).next_node_id == old(a).next_node_id + 1,
        final(a).memory_count == old(a).memory_count,
        final(a).nodes@[r.0 as int].kind == AlphaKindM::Test(test),
        final(a).nodes@[r.0 as int].memory is None,
        r.1@ == par.push(Some(parent)),
        final(a).entry_nodes@ == old(a).entry_nodes@,
        forall|i: int| 0 <= i < old(a).nodes@.len() ==> (#[trigger] final(a).nodes@[i]).kind == old(a).nodes@[i].kind
            && final(a).nodes@[i].memory == old(a).nodes@[i].memory,
{
    proof {
        reveal(alpha_wf_parts);
    }
    let node_id = a.next_node_id;
    a.next_node_id = a.next_node_id + 1;
    let ghost old_nodes = a.nodes@;
    a.nodes.push(AlphaNodeM { kind: AlphaKindM::Test(test), children: Vec::new(), memory: None });
    let ghost mid = a.nodes@;
    // `if let Some(parent_node) = self.node_mut(parent) { parent_node.children_mut().push(node_id) }`
    let mut parent_node = a.nodes.remove(parent as usize);
    parent_node.children.push(node_id);
    a.nodes.insert(parent as usize, parent_node);
    proof {
        let nodes = a.nodes@;
        assert(nodes =~= mid.update(parent as int, nodes[parent as int]));
        assert forall|i: int| 0 <= i < old_nodes.len() && i != parent implies #[trigger] nodes[i] == old_nodes[i] by {
            assert(nodes[i] == mid[i]);
        }
        assert(nodes[old_nodes.len() as int] == mid[old_nodes.len() as int]);
        lemma_add_test_node(old_nodes, nodes, a.entry_nodes@, a.memory_count, par, parent as int, test);
        assert forall|i: int| 0 <= i < old_nodes.len() implies (#[trigger] nodes[i]).kind == old_nodes[i].kind
            && nodes[i].memory == old_nodes[i].memory by {
            if i != parent {
                assert(nodes[i] == old_nodes[i]);
            }
        }
    }
    (node_id, Ghost(par.push(Some(parent))))
}

/// Models `AlphaNetwork::create_memory` (alpha.rs:805) on a node that has no
/// memory yet (the only way `ensure_alpha_path` calls it, proved there).
fn create_memory(a: &mut AlphaM, node_id: u32, Ghost(par): Ghost<Seq<Option<u32>>>) -> (memory_id: u32)
    requires
        alpha_wf(*old(a), par),
        old(a).memory_count < u32::MAX,
        node_id < old(a).nodes@.len(),
        old(a).nodes@[node_id as int].memory is None,
    ensures
        alpha_wf(*final(a), par),
        memory_id == old(a).memory_count,
        final(a).memory_count == old(a).memory_count + 1,
        final(a).next_node_id == old(a).next_node_id,
        final(a).entry_nodes@ == old(a).entry_nodes@,
        final(a).nodes@.len() == old(a).nodes@.len(),
        final(a).nodes@[node_id as int].memory == Some(memory_id),
        forall|i: int| 0 <= i < old(a).nodes@.len() ==> (#[trigger] final(a).nodes@[i]).kind == old(a).nodes@[i].kind,
        forall|i: int| 0 <= i < old(a).nodes@.len() && i != node_id ==> (#[trigger] final(a).nodes@[i]) == old(a).nodes@[i],
{
    proof {
        reveal(alpha_wf_parts);
    }
    let memory_id = a.memory_count;
    a.memory_count = a.memory_count + 1;
    let ghost old_nodes = a.nodes@;
    // `if let Some(node) = self.node_mut(node_id) { *node.memory_mut() = Some(memory_id) }`
    let mut node = a.nodes.remove(node_id as usize);
    node.memory = Some(memory_id);
    a.nodes.insert(node_id as usize, node);
    proof {
        let nodes = a.nodes@;
        assert(nodes =~= old_nodes.update(node_id as int, nodes[node_id as int]));
        assert forall|i: int| 0 <= i < old_nodes.len() && i != node_id implies #[trigger] nodes[i] == old_nodes[i] by {}
        assert forall|i: int| 0 <= i < nodes.len() implies ((#[trigger] nodes[i]).kind is Entry <==> par[i] is None) by {
            assert(nodes[i].kind == old_nodes[i].kind);
        }
        assert forall|i: int| 0 <= i < nodes.len() && (#[trigger] par[i]) is Some implies par[i]->Some_0
            < i && nodes[par[i]->Some_0 as int].children@.contains(i as u32) by {
            assert(nodes[par[i]->Some_0 as int].children@ == old_nodes[par[i]->Some_0 as int].children@);
        }
        assert forall|p: int, k: int|
            0 <= p < nodes.len() && 0 <= k < nodes[p].children@.len() implies (#[trigger] nodes[p].children@[k]) < nodes.len()
                && par[nodes[p].children@[k] as int] == Some(p as u32) by {
            assert(nodes[p].children@ == old_nodes[p].children@);
        }
        assert forall|e: u64| #[trigger] a.entry_nodes@.contains_key(e) implies a.entry_nodes@[e] < nodes.len()
            && nodes[a.entry_nodes@[e] as int].kind == AlphaKindM::Entry(e) by {
            assert(nodes[a.entry_nodes@[e] as int].kind == old_nodes[a.entry_nodes@[e] as int].kind);
        }
        assert forall|i: int| 0 <= i < nodes.len() && (#[trigger] nodes[i]).memory is Some implies nodes[i].memory->Some_0
            < a.memory_count by {
            if i != node_id {
                assert(nodes[i] == old_nodes[i]);
            }
        }
        assert forall|i: int, j: int|
            0 <= i < nodes.len() && 0 <= j < nodes.len() && (#[trigger] nodes[i]).memory is Some && nodes[i].memory == (#[trigger] nodes[j]).memory implies i == j by {
            if i != node_id {
                assert(nodes[i] == old_nodes[i]);
            }
            if j != node_id {
                assert(nodes[j] == old_nodes[j]);
            }
        }
    }
    memory_id
}

/// `AlphaPathKey` equality (derived `PartialEq`, compiler.rs:246).
fn key_eq(a: &AlphaKeyM, b: &AlphaKeyM) -> (r: bool)
    ensures
        r == (kv(*a) == kv(*b)),
{
    if a.entry != b.entry || a.tests.len() != b.tests.len() {
        return false;
    }
    let mut i: usize = 0;
    while i < a.tests.len()
        invariant
            a.tests.len() == b.tests.len(),
            i <= a.tests.len(),
            forall|k: int| 0 <= k < i ==> a.tests@[k] == b.tests@[k],
        decreases a.tests.len() - i,
    {
        if a.tests[i] != b.tests[i] {
            return false;
        }
        i += 1;
    }
    assert(a.tests@ =~= b.tests@);
    true
}

/// `alpha_path_cache.get(&key)` (compiler.rs:1589) under map semantics.
fn cache_get(cache: &Vec<(AlphaKeyM, u32)>, key: &AlphaKeyM) -> (r: Option<u32>)
    ensures
        r matches Some(m) ==> exists|j: int| 0 <= j < cache@.len() && kv((#[trigger] cache@[j]).0) == kv(*key) && cache@[j].1 == m,
        r is None ==> forall|j: int| 0 <= j < cache@.len() ==> kv((#[trigger] cache@[j]).0) != kv(*key),
{
    let mut j: usize = 0;
    while j < cache.len()
        invariant
            j <= cache@.len(),
            forall|l: int| 0 <= l < j ==> kv((#[trigger] cache@[l]).0) != kv(*key),
        decreases cache@.len() - j,
    {
        if key_eq(&cache[j].0, key) {
            return Some(cache[j].1);
        }
        j += 1;
    }
    None
}

/// `pattern.constant_tests.clone()` (compiler.rs:1570).
fn clone_tests(tests: &Vec<u64>) -> (r: Vec<u64>)
    ensures
        r@ == tests@,
{
    let mut r: Vec<u64> = Vec::new();
    let mut i: usize = 0;
    while i < tests.len()
        invariant
            i <= tests.len(),
            r@ == tests@.take(i as int),
        decreases tests.len() - i,
    {
        r.push(tests[i]);
        i += 1;
        proof {
            assert(tests@.take(i as int) =~= tests@.take(i - 1).push(tests@[i - 1]));
        }
    }
    assert(tests@.take(tests.len() as int) =~= tests@);
    r
}

pub open spec fn state_wf(c: CompilerM, a: AlphaM, par: Seq<Option<u32>>) -> bool {
    alpha_wf(a, par) && cache_wf(c.alpha_path_cache@, a, par)
}

/// Models `ReteCompiler::ensure_alpha_path` (compiler.rs:1563) on an empty
/// fact base (backfill does not change the network's structure). `tests`
/// is the pattern's constant tests with the sequence test already appended
/// (compiler.rs:1570-1583).
fn ensure_alpha_path(
    compiler: &mut CompilerM,
    alpha: &mut AlphaM,
    entry_type: u64,
    tests: &Vec<u64>,
    Ghost(par): Ghost<Seq<Option<u32>>>,
) -> (r: (u32, Ghost<Seq<Option<u32>>>))
    requires
        state_wf(*old(compiler), *old(alpha), par),
        old(alpha).next_node_id as int + 1 + tests@.len() <= u32::MAX,
        old(alpha).memory_count < u32::MAX,
    ensures
        state_wf(*final(compiler), *final(alpha), r.1@),
        // The returned memory is the one cached under exactly this key.
        exists|j: int| 0 <= j < final(compiler).alpha_path_cache@.len() && kv((#[trigger] final(compiler).alpha_path_cache@[j]).0) == (entry_type, tests@)
            && final(compiler).alpha_path_cache@[j].1 == r.0,
        // Growth: at most one entry node, one node per test, one memory.
        final(alpha).next_node_id as int <= old(alpha).next_node_id as int + 1 + tests@.len(),
        final(alpha).memory_count as int <= old(alpha).memory_count as int + 1,
        // The cache only grows.
        old(compiler).alpha_path_cache@.len() <= final(compiler).alpha_path_cache@.len(),
        forall|j: int| 0 <= j < old(compiler).alpha_path_cache@.len() ==> #[trigger] final(compiler).alpha_path_cache@[j] == old(compiler).alpha_path_cache@[j],
        // A cached key reuses its path: nothing in the network changes.
        (exists|j: int| 0 <= j < old(compiler).alpha_path_cache@.len() && kv((#[trigger] old(compiler).alpha_path_cache@[j]).0) == (entry_type, tests@))
            ==> final(alpha).nodes@ == old(alpha).nodes@ && final(alpha).memory_count == old(alpha).memory_count
                && final(compiler).alpha_path_cache@ == old(compiler).alpha_path_cache@,
{
    let key = AlphaKeyM { entry: entry_type, tests: clone_tests(tests) };
    if let Some(mem_id) = cache_get(&compiler.alpha_path_cache, &key) {
        return (mem_id, Ghost(par));
    }
    let ghost c0 = compiler.alpha_path_cache@;
    let ghost a0 = alpha.nodes@;
    let (entry_node, Ghost(par1)) = create_entry_node(alpha, entry_type, Ghost(par));
    proof {
        lemma_alpha_facts(*alpha, par1);
        lemma_spells_entry(alpha.nodes@, par1, entry_node as int, entry_type);
    }
    let mut current_node = entry_node;
    let ghost mut cur_par = par1;
    let mut i: usize = 0;
    while i < key.tests.len()
        invariant
            key.entry == entry_type,
            key.tests@ == tests@,
            i <= tests@.len(),
            alpha_wf(*alpha, cur_par),
            alpha.next_node_id as int + tests@.len() - i <= u32::MAX,
            alpha.next_node_id as int <= old(alpha).next_node_id as int + 1 + i,
            alpha.memory_count == old(alpha).memory_count,
            a0.len() <= alpha.nodes@.len(),
            par.len() <= cur_par.len(),
            forall|k: int| 0 <= k < a0.len() ==> (#[trigger] alpha.nodes@[k]).kind == a0[k].kind && alpha.nodes@[k].memory == a0[k].memory,
            forall|k: int| 0 <= k < par.len() ==> #[trigger] cur_par[k] == par[k],
            spells(alpha.nodes@, cur_par, current_node as int, entry_type, tests@.take(i as int)),
            forall|k: int| a0.len() <= k < alpha.nodes@.len() ==> (#[trigger] alpha.nodes@[k]).memory is None,
            current_node < a0.len() ==> i == 0 && alpha.nodes@[current_node as int].kind == AlphaKindM::Entry(entry_type),
        decreases tests@.len() - i,
    {
        proof {
            lemma_alpha_facts(*alpha, cur_par);
        }
        let ghost n_before = alpha.nodes@;
        let ghost p_before = cur_par;
        let (next, Ghost(p2)) = create_constant_test_node(alpha, current_node, key.tests[i], Ghost(cur_par));
        proof {
            let t = tests@.take(i + 1);
            assert(t.drop_last() =~= tests@.take(i as int));
            assert(t.last() == tests@[i as int]);
            lemma_alpha_facts(*alpha, p2);
            lemma_spells_frame(n_before, p_before, alpha.nodes@, p2, current_node as int, entry_type, tests@.take(i as int));
            assert(spells(alpha.nodes@, p2, next as int, entry_type, t));
            cur_par = p2;
        }
        current_node = next;
        i += 1;
    }
    proof {
        assert(tests@.take(tests@.len() as int) =~= tests@);
        // An entry node reached with no tests has no memory: otherwise its
        // memory would be cached under (entry_type, []) = this key.
        lemma_cache_facts(c0, *old(alpha), par);
        if current_node < a0.len() {
            let o = current_node as int;
            if alpha.nodes@[o].memory is Some {
                assert(a0[o].memory is Some);
                assert(owned_by_cache(c0, *old(alpha), par, o));
                let j = choose|j: int| 0 <= j < c0.len() && (#[trigger] c0[j]).1 == a0[o].memory->Some_0
                    && spells(a0, par, o, c0[j].0.entry, c0[j].0.tests@);
                lemma_spells_entry(a0, par, o, entry_type);
                lemma_spells_unique(a0, par, o, c0[j].0.entry, c0[j].0.tests@, entry_type, seq![]);
                assert(tests@ =~= seq![]);
                assert(kv(c0[j].0) == kv(key));
            }
        }
    }
    let ghost n_before = alpha.nodes@;
    let mem_id = create_memory(alpha, current_node, Ghost(cur_par));
    compiler.alpha_path_cache.push((key, mem_id));
    proof {
        let c1 = compiler.alpha_path_cache@;
        assert(c1.len() == c0.len() + 1);
        assert(forall|j: int| 0 <= j < c0.len() ==> #[trigger] c1[j] == c0[j]);
        assert(kv(c1[c0.len() as int].0) == (entry_type, tests@));
        assert(c1[c0.len() as int].1 == mem_id);
        lemma_cache_after_insert(c0, c1, *old(alpha), par, n_before, *alpha, cur_par, current_node as int, entry_type, tests@);
    }
    (mem_id, Ghost(cur_par))
}

proof fn lemma_spells_entry(nodes: Seq<AlphaNodeM>, par: Seq<Option<u32>>, o: int, e: u64)
    requires
        0 <= o < nodes.len(),
        o < par.len(),
        nodes[o].kind == AlphaKindM::Entry(e),
    ensures
        spells(nodes, par, o, e, seq![]),
{
}

#[verifier::rlimit(60)]
proof fn lemma_cache_after_insert(
    c0: Seq<(AlphaKeyM, u32)>,
    c1: Seq<(AlphaKeyM, u32)>,
    a_old: AlphaM,
    par: Seq<Option<u32>>,
    n_before: Seq<AlphaNodeM>,
    a_final: AlphaM,
    cur_par: Seq<Option<u32>>,
    cur: int,
    entry: u64,
    tests: Seq<u64>,
)
    requires
        cache_wf(c0, a_old, par),
        alpha_wf(a_old, par),
        alpha_wf(a_final, cur_par),
        c1.len() == c0.len() + 1,
        forall|j: int| 0 <= j < c0.len() ==> #[trigger] c1[j] == c0[j],
        kv(c1[c0.len() as int].0) == (entry, tests),
        c1[c0.len() as int].1 == a_old.memory_count,
        forall|j: int| 0 <= j < c0.len() ==> kv((#[trigger] c0[j]).0) != (entry, tests),
        a_final.memory_count == a_old.memory_count + 1,
        a_old.nodes@.len() <= n_before.len(),
        n_before.len() == a_final.nodes@.len(),
        forall|k: int| 0 <= k < a_old.nodes@.len() ==> (#[trigger] n_before[k]).kind == a_old.nodes@[k].kind
            && n_before[k].memory == a_old.nodes@[k].memory,
        forall|k: int| 0 <= k < n_before.len() ==> (#[trigger] a_final.nodes@[k]).kind == n_before[k].kind,
        forall|k: int| 0 <= k < n_before.len() && k != cur ==> (#[trigger] a_final.nodes@[k]) == n_before[k],
        forall|k: int| a_old.nodes@.len() <= k < n_before.len() ==> (#[trigger] n_before[k]).memory is None,
        0 <= cur < n_before.len(),
        a_final.nodes@[cur].memory == Some(a_old.memory_count),
        cur < a_old.nodes@.len() ==> a_old.nodes@[cur].memory is None,
        spells(n_before, cur_par, cur, entry, tests),
        par.len() <= cur_par.len(),
        forall|k: int| 0 <= k < par.len() ==> #[trigger] cur_par[k] == par[k],
    ensures
        cache_wf(c1, a_final, cur_par),
{
    reveal(alpha_wf_parts);
    reveal(cache_wf);
    let a0 = a_old.nodes@;
    let nf = a_final.nodes@;
    let n = c0.len() as int;
    assert forall|k: int| 0 <= k < a0.len() implies (#[trigger] nf[k]).kind == a0[k].kind by {
        assert(nf[k].kind == n_before[k].kind);
    }
    lemma_spells_frame(n_before, cur_par, nf, cur_par, cur, entry, tests);
    assert forall|j: int| 0 <= j < c1.len() implies (#[trigger] c1[j]).1 < a_final.memory_count by {
        if j < n {
            assert(c1[j] == c0[j]);
        }
    }
    assert forall|j: int, l: int| 0 <= j < l < c1.len() implies kv((#[trigger] c1[j]).0) != kv((#[trigger] c1[l]).0) by {
        assert(c1[j] == c0[j]);
        if l < n {
            assert(c1[l] == c0[l]);
        }
    }
    assert forall|j: int, l: int| 0 <= j < l < c1.len() implies (#[trigger] c1[j]).1 != (#[trigger] c1[l]).1 by {
        assert(c1[j] == c0[j]);
        if l < n {
            assert(c1[l] == c0[l]);
        }
    }
    assert forall|j: int| 0 <= j < c1.len() implies #[trigger] has_owner(c1, a_final, cur_par, j) by {
        if j < n {
            assert(c1[j] == c0[j]);
            assert(has_owner(c0, a_old, par, j));
            let o = choose|o: int|
                0 <= o < a0.len() && (#[trigger] a0[o]).memory == Some(c0[j].1)
                    && spells(a0, par, o, c0[j].0.entry, c0[j].0.tests@);
            assert(o != cur);
            assert(nf[o] == n_before[o]);
            lemma_spells_frame(a0, par, nf, cur_par, o, c0[j].0.entry, c0[j].0.tests@);
            assert(nf[o].memory == Some(c1[j].1));
        } else {
            assert(nf[cur].memory == Some(c1[j].1));
        }
    }
    assert forall|o: int| 0 <= o < nf.len() && (#[trigger] nf[o]).memory is Some implies owned_by_cache(c1, a_final, cur_par, o) by {
        if o == cur {
            assert(c1[n].1 == nf[o].memory->Some_0);
        } else {
            assert(nf[o] == n_before[o]);
            assert(o < a0.len());
            assert(a0[o].memory is Some);
            assert(owned_by_cache(c0, a_old, par, o));
            let j = choose|j: int|
                0 <= j < c0.len() && (#[trigger] c0[j]).1 == a0[o].memory->Some_0
                    && spells(a0, par, o, c0[j].0.entry, c0[j].0.tests@);
            lemma_spells_frame(a0, par, nf, cur_par, o, c0[j].0.entry, c0[j].0.tests@);
            assert(c1[j] == c0[j]);
        }
    }
}

/// The empty network and cache satisfy the invariants
/// (`AlphaNetwork::new`, alpha.rs:492; `ReteCompiler::new`, compiler.rs:917).
fn new_alpha_state() -> (r: (CompilerM, AlphaM, Ghost<Seq<Option<u32>>>))
    ensures
        state_wf(r.0, r.1, r.2@),
        r.1.next_node_id == 0,
        r.1.memory_count == 0,
{
    let compiler = CompilerM { alpha_path_cache: Vec::new() };
    let alpha = AlphaM {
        nodes: Vec::new(),
        memory_count: 0,
        entry_nodes: HashMapWithView::new(),
        next_node_id: 0,
    };
    proof {
        reveal(alpha_wf_parts);
        reveal(cache_wf);
    }
    (compiler, alpha, Ghost(Seq::empty()))
}

proof fn lemma_cache_distinct(c: Seq<(AlphaKeyM, u32)>, a: AlphaM, par: Seq<Option<u32>>)
    requires
        cache_wf(c, a, par),
    ensures
        forall|j: int, l: int| 0 <= j < l < c.len() ==> kv((#[trigger] c[j]).0) != kv((#[trigger] c[l]).0),
        forall|j: int, l: int| 0 <= j < l < c.len() ==> (#[trigger] c[j]).1 != (#[trigger] c[l]).1,
{
    reveal(cache_wf);
}

/// Facts of the invariant that the snapshot check relies on.
proof fn lemma_snapshot_facts(c: Seq<(AlphaKeyM, u32)>, a: AlphaM, par: Seq<Option<u32>>)
    requires
        alpha_wf(a, par),
        cache_wf(c, a, par),
    ensures
        par.len() == a.nodes@.len(),
        a.nodes@.len() == a.next_node_id,
        c.len() == a.memory_count,
        forall|p: int, k: int|
            0 <= p < a.nodes@.len() && 0 <= k < a.nodes@[p].children@.len() ==> (#[trigger] a.nodes@[p].children@[k]) < a.nodes@.len()
                && par[a.nodes@[p].children@[k] as int] == Some(p as u32),
        forall|i: int|
            0 <= i < a.nodes@.len() && (#[trigger] par[i]) is Some ==> par[i]->Some_0 < i && a.nodes@[par[i]->Some_0 as int].children@.contains(i as u32),
        forall|i: int| 0 <= i < a.nodes@.len() && (#[trigger] a.nodes@[i]).memory is Some ==> a.nodes@[i].memory->Some_0 < a.memory_count,
        forall|i: int, j: int|
            0 <= i < a.nodes@.len() && 0 <= j < a.nodes@.len() && (#[trigger] a.nodes@[i]).memory is Some && a.nodes@[i].memory == (#[trigger] a.nodes@[j]).memory ==> i == j,
        forall|j: int, l: int| 0 <= j < l < c.len() ==> (#[trigger] c[j]).1 != (#[trigger] c[l]).1,
        forall|j: int| 0 <= j < c.len() ==> #[trigger] has_owner(c, a, par, j),
        forall|j: int| 0 <= j < c.len() ==> (#[trigger] c[j]).1 < a.memory_count,
{
    lemma_alpha_facts(a, par);
    lemma_cache_facts(c, a, par);
}

proof fn lemma_alpha_facts(a: AlphaM, par: Seq<Option<u32>>)
    requires
        alpha_wf(a, par),
    ensures
        par.len() == a.nodes@.len(),
        a.nodes@.len() == a.next_node_id,
        forall|p: int, k: int|
            0 <= p < a.nodes@.len() && 0 <= k < a.nodes@[p].children@.len() ==> (#[trigger] a.nodes@[p].children@[k]) < a.nodes@.len()
                && par[a.nodes@[p].children@[k] as int] == Some(p as u32),
        forall|i: int|
            0 <= i < a.nodes@.len() && (#[trigger] par[i]) is Some ==> par[i]->Some_0 < i && a.nodes@[par[i]->Some_0 as int].children@.contains(i as u32),
        forall|i: int| 0 <= i < a.nodes@.len() && (#[trigger] a.nodes@[i]).memory is Some ==> a.nodes@[i].memory->Some_0 < a.memory_count,
        forall|i: int, j: int|
            0 <= i < a.nodes@.len() && 0 <= j < a.nodes@.len() && (#[trigger] a.nodes@[i]).memory is Some && a.nodes@[i].memory == (#[trigger] a.nodes@[j]).memory ==> i == j,
{
    reveal(alpha_wf_parts);
}

proof fn lemma_cache_facts(c: Seq<(AlphaKeyM, u32)>, a: AlphaM, par: Seq<Option<u32>>)
    requires
        cache_wf(c, a, par),
    ensures
        c.len() == a.memory_count,
        forall|j: int, l: int| 0 <= j < l < c.len() ==> (#[trigger] c[j]).1 != (#[trigger] c[l]).1,
        forall|j: int| 0 <= j < c.len() ==> #[trigger] has_owner(c, a, par, j),
        forall|o: int| 0 <= o < a.nodes@.len() && (#[trigger] a.nodes@[o]).memory is Some ==> owned_by_cache(c, a, par, o),
        forall|j: int| 0 <= j < c.len() ==> (#[trigger] c[j]).1 < a.memory_count,
{
    reveal(cache_wf);
}

/// Theorem (alpha sharing is exact): two patterns, compiled one after the
/// other from any reachable state, receive the same alpha memory if and only
/// if their alpha path keys (entry type and full test list) are equal.
fn theorem_alpha_sharing_exact(
    compiler: &mut CompilerM,
    alpha: &mut AlphaM,
    Ghost(par): Ghost<Seq<Option<u32>>>,
    e1: u64,
    t1: &Vec<u64>,
    e2: u64,
    t2: &Vec<u64>,
) -> (r: (u32, u32, Ghost<Seq<Option<u32>>>))
    requires
        state_wf(*old(compiler), *old(alpha), par),
        old(alpha).next_node_id as int + 2 + t1@.len() + t2@.len() <= u32::MAX,
        old(alpha).memory_count as int + 2 <= u32::MAX,
    ensures
        state_wf(*final(compiler), *final(alpha), r.2@),
        (r.0 == r.1) == ((e1, t1@) == (e2, t2@)),
{
    let (m1, Ghost(p1)) = ensure_alpha_path(compiler, alpha, e1, t1, Ghost(par));
    let ghost c1 = compiler.alpha_path_cache@;
    let (m2, Ghost(p2)) = ensure_alpha_path(compiler, alpha, e2, t2, Ghost(p1));
    proof {
        let c2 = compiler.alpha_path_cache@;
        let j1 = choose|j: int| 0 <= j < c1.len() && kv((#[trigger] c1[j]).0) == (e1, t1@) && c1[j].1 == m1;
        let j2 = choose|j: int| 0 <= j < c2.len() && kv((#[trigger] c2[j]).0) == (e2, t2@) && c2[j].1 == m2;
        lemma_cache_distinct(c2, *alpha, p2);
        assert(c2[j1] == c1[j1]);
        if j1 != j2 {
            if j1 < j2 {
                assert(kv(c2[j1].0) != kv(c2[j2].0));
                assert(c2[j1].1 != c2[j2].1);
            } else {
                assert(kv(c2[j2].0) != kv(c2[j1].0));
                assert(c2[j2].1 != c2[j1].1);
            }
        }
    }
    (m1, m2, Ghost(p2))
}

/// Theorem (recompilation reuses the alpha path): compiling the same alpha
/// key a second time returns the same memory and changes neither the alpha
/// network nor the cache.
fn theorem_alpha_recompile_reuses(
    compiler: &mut CompilerM,
    alpha: &mut AlphaM,
    Ghost(par): Ghost<Seq<Option<u32>>>,
    entry: u64,
    tests: &Vec<u64>,
) -> (r: (u32, u32, Ghost<Seq<Option<u32>>>))
    requires
        state_wf(*old(compiler), *old(alpha), par),
        old(alpha).next_node_id as int + 2 + 2 * tests@.len() <= u32::MAX,
        old(alpha).memory_count as int + 2 <= u32::MAX,
    ensures
        state_wf(*final(compiler), *final(alpha), r.2@),
        r.0 == r.1,
{
    let (m1, Ghost(p1)) = ensure_alpha_path(compiler, alpha, entry, tests, Ghost(par));
    let ghost nodes1 = alpha.nodes@;
    let ghost c1 = compiler.alpha_path_cache@;
    let (m2, Ghost(p2)) = ensure_alpha_path(compiler, alpha, entry, tests, Ghost(p1));
    proof {
        assert(alpha.nodes@ == nodes1);
        assert(compiler.alpha_path_cache@ == c1);
        let j1 = choose|j: int| 0 <= j < c1.len() && kv((#[trigger] c1[j]).0) == (entry, tests@) && c1[j].1 == m1;
        let j2 = choose|j: int| 0 <= j < c1.len() && kv((#[trigger] c1[j]).0) == (entry, tests@) && c1[j].1 == m2;
        lemma_cache_distinct(c1, *alpha, p2);
        if j1 != j2 {
            if j1 < j2 {
                assert(kv(c1[j1].0) != kv(c1[j2].0));
            } else {
                assert(kv(c1[j2].0) != kv(c1[j1].0));
            }
        }
    }
    (m1, m2, Ghost(p2))
}

// ---------------------------------------------------------------------------
// Snapshot check of the alpha path cache
// ---------------------------------------------------------------------------

pub open spec fn parents_upto(nodes: Seq<AlphaNodeM>, par: Seq<Option<u32>>, parents: Seq<Option<u32>>, index: int, k: int) -> bool {
    &&& parents.len() == nodes.len()
    &&& forall|c: int| 0 <= c < nodes.len() ==> #[trigger] parents[c] == if par[c] is Some && (par[c]->Some_0 < index
        || (par[c]->Some_0 == index && nodes[index].children@.take(k).contains(c as u32))) {
        par[c]
    } else {
        None
    }
}

pub open spec fn owners_upto(nodes: Seq<AlphaNodeM>, owners: Seq<Option<u32>>, index: int) -> bool {
    forall|m: int| 0 <= m < owners.len() ==> match #[trigger] owners[m] {
        Some(o) => o < index && nodes[o as int].memory == Some(m as u32),
        None => forall|o: int| 0 <= o < index ==> (#[trigger] nodes[o]).memory != Some(m as u32),
    }
}

/// Models the alpha-cache part of `ReteCompiler::validate_snapshot_checked`
/// (snapshot.rs:3263-3317): the cache size check, the `parents`/`owners`
/// reconstruction from children lists and memory fields, and, for every
/// cached key, the duplicate-memory check and the walk that matches the
/// key's tests backwards and ends at the key's entry node. The work budget
/// (`Work::spend`, a resource limit) is omitted. Returns `true` for `Ok`.
fn validate_alpha_cache_snapshot(
    compiler: &CompilerM,
    alpha: &AlphaM,
    Ghost(par): Ghost<Seq<Option<u32>>>,
) -> (ok: bool)
    requires
        state_wf(*compiler, *alpha, par),
    ensures
        ok,
{
    let ghost nodes = alpha.nodes@;
    let ghost cache = compiler.alpha_path_cache@;
    proof {
        lemma_snapshot_facts(cache, *alpha, par);
    }
    // require_eq!(self.alpha_path_cache.len(), rete.alpha.memories.len());
    if compiler.alpha_path_cache.len() != alpha.memory_count as usize {
        return false;
    }
    let mut parents: Vec<Option<u32>> = Vec::new();
    let mut i: usize = 0;
    while i < alpha.nodes.len()
        invariant
            i <= alpha.nodes.len(),
            parents@ == Seq::new(i as nat, |c: int| None::<u32>),
        decreases alpha.nodes.len() - i,
    {
        parents.push(None);
        i += 1;
        proof {
            assert(parents@ =~= Seq::new(i as nat, |c: int| None::<u32>));
        }
    }
    let mut owners: Vec<Option<u32>> = Vec::new();
    let mut i: usize = 0;
    while i < alpha.memory_count as usize
        invariant
            i <= alpha.memory_count,
            owners@ == Seq::new(i as nat, |m: int| None::<u32>),
        decreases alpha.memory_count - i,
    {
        owners.push(None);
        i += 1;
        proof {
            assert(owners@ =~= Seq::new(i as nat, |m: int| None::<u32>));
        }
    }
    let mut index: usize = 0;
    while index < alpha.nodes.len()
        invariant
            nodes == alpha.nodes@,
            cache == compiler.alpha_path_cache@,
            state_wf(*compiler, *alpha, par),
            index <= nodes.len(),
            parents_upto(nodes, par, parents@, index as int, 0),
            owners@.len() == alpha.memory_count,
            owners_upto(nodes, owners@, index as int),
        decreases nodes.len() - index,
    {
        proof {
            lemma_snapshot_facts(cache, *alpha, par);
        }
        let id = index as u32;
        let mut k: usize = 0;
        while k < alpha.nodes[index].children.len()
            invariant
                nodes == alpha.nodes@,
                state_wf(*compiler, *alpha, par),
                cache == compiler.alpha_path_cache@,
                index < nodes.len(),
                id == index,
                k <= nodes[index as int].children@.len(),
                parents_upto(nodes, par, parents@, index as int, k as int),
            decreases nodes[index as int].children@.len() - k,
        {
            proof {
                lemma_snapshot_facts(cache, *alpha, par);
            }
            let child = alpha.nodes[index].children[k];
            // `*parents.get_mut(child.0 as usize).ok_or("dangling alpha child")? = Some(id);`
            if child as usize >= parents.len() {
                return false;
            }
            parents.set(child as usize, Some(id));
            k += 1;
            proof {
                let cs = nodes[index as int].children@;
                assert(par[child as int] == Some(id));
                assert(cs.take(k as int) =~= cs.take(k - 1).push(child));
                assert forall|c: int| 0 <= c < nodes.len() implies #[trigger] parents@[c] == if par[c] is Some && (par[c]->Some_0 < index
                    || (par[c]->Some_0 == index && cs.take(k as int).contains(c as u32))) {
                    par[c]
                } else {
                    None
                } by {
                    if c != child as int {
                        if cs.take(k as int).contains(c as u32) {
                            let w = choose|w: int| 0 <= w < k && cs.take(k as int)[w] == c as u32;
                            assert(w < k - 1);
                            assert(cs.take(k - 1)[w] == c as u32);
                        }
                    } else {
                        assert(cs.take(k as int)[k - 1] == c as u32);
                    }
                }
            }
        }
        proof {
            let cs = nodes[index as int].children@;
            assert(cs.take(cs.len() as int) =~= cs);
            assert forall|c: int| 0 <= c < nodes.len() implies #[trigger] parents@[c] == if par[c] is Some && (par[c]->Some_0 < index + 1
                || (par[c]->Some_0 == index + 1 && nodes[index + 1].children@.take(0).contains(c as u32))) {
                par[c]
            } else {
                None
            } by {
                if par[c] is Some && par[c]->Some_0 == index {
                    assert(nodes[par[c]->Some_0 as int].children@.contains(c as u32));
                }
            }
        }
        // `if let Some(memory) = memory { *owners.get_mut(memory.0 as usize).ok_or(..)? = Some(id) }`
        if let Some(memory) = alpha.nodes[index].memory {
            if memory as usize >= owners.len() {
                return false;
            }
            owners.set(memory as usize, Some(id));
        }
        index += 1;
        proof {
            assert forall|m: int| 0 <= m < owners@.len() implies match #[trigger] owners@[m] {
                Some(o) => o < index && nodes[o as int].memory == Some(m as u32),
                None => forall|o: int| 0 <= o < index ==> (#[trigger] nodes[o]).memory != Some(m as u32),
            } by {
                if nodes[index - 1].memory == Some(m as u32) {
                    assert(owners@[m] == Some(id));
                }
            }
        }
    }
    let mut cached_memories: HashSetWithView<u32> = HashSetWithView::new();
    let mut j: usize = 0;
    while j < compiler.alpha_path_cache.len()
        invariant
            nodes == alpha.nodes@,
            cache == compiler.alpha_path_cache@,
            state_wf(*compiler, *alpha, par),
            j <= cache.len(),
            parents_upto(nodes, par, parents@, nodes.len() as int, 0),
            owners@.len() == alpha.memory_count,
            owners_upto(nodes, owners@, nodes.len() as int),
            forall|m: u32| #[trigger] cached_memories@.contains(m) <==> exists|l: int| 0 <= l < j && (#[trigger] cache[l]).1 == m,
        decreases cache.len() - j,
    {
        proof {
            lemma_snapshot_facts(cache, *alpha, par);
        }
        let memory = compiler.alpha_path_cache[j].1;
        let ghost key = cache[j as int].0;
        // require!(cached_memories.insert(*memory), "duplicate cached alpha memory");
        proof {
            if cached_memories@.contains(memory) {
                let l = choose|l: int| 0 <= l < j && (#[trigger] cache[l]).1 == memory;
                assert(cache[l].1 != cache[j as int].1);
            }
        }
        if !cached_memories.insert(memory) {
            return false;
        }
        proof {
            assert forall|m: u32| #[trigger] cached_memories@.contains(m) <==> exists|l: int| 0 <= l < j + 1 && (#[trigger] cache[l]).1 == m by {
                if m == memory {
                    assert(cache[j as int].1 == m);
                }
            }
        }
        // let mut id = owners.get(memory).copied().flatten().ok_or(..)?;
        proof {
            assert(cache[j as int].1 < alpha.memory_count);
        }
        if memory as usize >= owners.len() {
            return false;
        }
        let mut id = match owners[memory as usize] {
            Some(id) => id,
            None => {
                proof {
                    assert(has_owner(cache, *alpha, par, j as int));
                    let o = choose|o: int| 0 <= o < nodes.len() && (#[trigger] nodes[o]).memory == Some(cache[j as int].1)
                        && spells(nodes, par, o, cache[j as int].0.entry, cache[j as int].0.tests@);
                    assert(nodes[o].memory == Some(memory));
                }
                return false;
            },
        };
        proof {
            assert(has_owner(cache, *alpha, par, j as int));
            let o = choose|o: int| 0 <= o < nodes.len() && (#[trigger] nodes[o]).memory == Some(cache[j as int].1)
                && spells(nodes, par, o, cache[j as int].0.entry, cache[j as int].0.tests@);
            assert(nodes[id as int].memory == Some(memory));
            assert(id as int == o);
        }
        let tests = &compiler.alpha_path_cache[j].0.tests;
        let mut remaining: usize = tests.len();
        proof {
            assert(has_owner(cache, *alpha, par, j as int));
            let o = choose|o: int| 0 <= o < nodes.len() && (#[trigger] nodes[o]).memory == Some(cache[j as int].1)
                && spells(nodes, par, o, cache[j as int].0.entry, cache[j as int].0.tests@);
            assert(id as int == o);
            assert(tests@.take(remaining as int) =~= tests@);
        }
        // for expected in key.tests.iter().rev()
        while remaining > 0
            invariant
                nodes == alpha.nodes@,
                state_wf(*compiler, *alpha, par),
                cache == compiler.alpha_path_cache@,
                j < cache.len(),
                key == cache[j as int].0,
                tests@ == key.tests@,
                remaining <= tests@.len(),
                parents_upto(nodes, par, parents@, nodes.len() as int, 0),
                spells(nodes, par, id as int, key.entry, tests@.take(remaining as int)),
            decreases remaining,
        {
            proof {
                lemma_snapshot_facts(cache, *alpha, par);
            }
            let expected = tests[remaining - 1];
            let ghost t = tests@.take(remaining as int);
            proof {
                assert(t.last() == expected);
                assert(t.drop_last() =~= tests@.take(remaining - 1));
            }
            // require!(matches!(nodes.get(id), Some(ConstantTest { test, .. }) if test == expected))
            if id as usize >= alpha.nodes.len() {
                return false;
            }
            match &alpha.nodes[id as usize].kind {
                AlphaKindM::Test(test) => {
                    if *test != expected {
                        return false;
                    }
                },
                AlphaKindM::Entry(_) => {
                    return false;
                },
            }
            // id = parents.get(id).copied().flatten().ok_or("cached alpha path lacks ancestor")?;
            id = match parents[id as usize] {
                Some(parent) => parent,
                None => {
                    return false;
                },
            };
            remaining -= 1;
        }
        // require!(matches!(nodes.get(id), Some(Entry { entry_type, .. }) if *entry_type == key.entry_type))
        proof {
            assert(tests@.take(0) =~= Seq::<u64>::empty());
        }
        if id as usize >= alpha.nodes.len() {
            return false;
        }
        match &alpha.nodes[id as usize].kind {
            AlphaKindM::Entry(entry) => {
                if *entry != compiler.alpha_path_cache[j].0.entry {
                    return false;
                }
            },
            AlphaKindM::Test(_) => {
                return false;
            },
        }
        j += 1;
    }
    true
}

/// Theorem (snapshot accepts compiled states): from `ReteCompiler::new()`,
/// after any sequence of `ensure_alpha_path` calls, the snapshot's alpha
/// cache check succeeds. (`state_wf` holds initially and is preserved by
/// every call, and `validate_alpha_cache_snapshot` requires only it.)
fn theorem_snapshot_accepts_compiled_alpha_paths(entries: &Vec<u64>, tests: &Vec<Vec<u64>>) -> (ok: bool)
    requires
        entries.len() == tests.len(),
        entries.len() <= 1000,
        forall|i: int| 0 <= i < tests.len() ==> (#[trigger] tests@[i])@.len() <= 1000,
    ensures
        ok,
{
    let (mut compiler, mut alpha, Ghost(par)) = new_alpha_state();
    let ghost mut cur = par;
    let mut i: usize = 0;
    while i < entries.len()
        invariant
            entries.len() == tests.len(),
            entries.len() <= 1000,
            forall|k: int| 0 <= k < tests.len() ==> (#[trigger] tests@[k])@.len() <= 1000,
            i <= entries.len(),
            state_wf(compiler, alpha, cur),
            alpha.next_node_id <= i * 1001,
            alpha.memory_count <= i,
        decreases entries.len() - i,
    {
        let (_m, Ghost(next)) = ensure_alpha_path(&mut compiler, &mut alpha, entries[i], &tests[i], Ghost(cur));
        proof {
            cur = next;
        }
        i += 1;
    }
    validate_alpha_cache_snapshot(&compiler, &alpha, Ghost(cur))
}

// ---------------------------------------------------------------------------
// Beta-node sharing (`shared_nodes`) and the snapshot check of the cache
// ---------------------------------------------------------------------------

/// Models `NodeKey` (compiler.rs:257). A `NodeKind` is a `u64` code compared by
/// equality (the production types derive `PartialEq`/`Hash`): the variant, and
/// for a pattern its alpha memory, pattern node and sequence plan, which production
/// compares with those of the nodes that it lists under a key, or for a group
/// the node at the bottom of its subnetwork. The two `TestKey`s are codes too. Of
/// the join tests, `tests` has the fields and the kinds of comparison, and `read` what
/// they compare the fields with.
pub struct NodeKeyM {
    pub parent: u32,
    pub kind: u64,
    pub tests: Vec<u64>,
    pub read: Vec<u64>,
    pub covered: bool,
    pub matching: Option<u64>,
    pub passing: Option<u64>,
}

/// Models what `NodeKey` compares (`PartialEq`, compiler.rs:328): `NodeKey::identity` and the
/// two `TestKey`s. The identity also has a hash of these, which follows from them.
pub open spec fn nk(k: NodeKeyM) -> (u32, u64, Seq<u64>, Option<Seq<u64>>, bool, Option<u64>, Option<u64>) {
    (k.parent, k.kind, k.tests@, if k.covered { None } else { Some(k.read@) }, k.covered, k.matching, k.passing)
}

/// Models `BetaNode` (beta.rs) as far as the cache and its check read it. A
/// `Shared` node is a join, a negative, exists, NCC or predicate node, which keeps
/// whether the host tests its matches and what it passes on, but not the keys of
/// these tests. An `Other` node is a root, a terminal or an NCC partner.
pub enum BetaNodeM {
    Shared { parent: u32, kind: u64, tests: Vec<u64>, read: Vec<u64>, matching: bool, passing: bool },
    Other,
}

/// Whether the `matching` of a key accounts for the tests that the host has at a node,
/// and for the join tests if it says that it covers them.
pub open spec fn accounts_for_tests(k: NodeKeyM, matching: bool) -> bool {
    k.matching is Some || (!matching && (!k.covered || k.tests@.len() == 0))
}

/// Whether a node is what a key describes, as the snapshot check compares them.
pub open spec fn spells_key(n: BetaNodeM, k: NodeKeyM) -> bool {
    match n {
        BetaNodeM::Shared { parent, kind, tests, read, matching, passing } => {
            &&& parent == k.parent
            &&& kind == k.kind
            &&& tests@ == k.tests@
            &&& read@ == k.read@
            &&& accounts_for_tests(k, matching)
            &&& passing == k.passing is Some
        },
        BetaNodeM::Other => false,
    }
}

/// Models `BetaNetwork` (beta.rs:859): `nodes: HashMap<NodeId, BetaNode>`
/// as an association list with distinct keys (map semantics), and
/// `next_node_id`.
pub struct BetaNetM {
    pub nodes: Vec<(u32, BetaNodeM)>,
    pub next_node_id: u32,
}

/// `shared_nodes: HashMap<NodeKey, SmallVec<[NodeId; 1]>>` (compiler.rs:910) as an
/// association list with map semantics and one node for each key with its plan.
pub struct NodeCacheM {
    pub shared_nodes: Vec<(NodeKeyM, u32)>,
}

/// The cache and the beta network agree: node ids are distinct and allocated;
/// cached keys are distinct and so are cached nodes; each cached node spells its
/// key; every shared node is cached.
pub open spec fn shared_wf(c: Seq<(NodeKeyM, u32)>, b: BetaNetM) -> bool {
    let n = b.nodes@;
    &&& forall|i: int| 0 <= i < n.len() ==> (#[trigger] n[i]).0 < b.next_node_id
    &&& forall|i: int, j: int| 0 <= i < j < n.len() ==> (#[trigger] n[i]).0 != (#[trigger] n[j]).0
    &&& forall|j: int, l: int| 0 <= j < l < c.len() ==> nk((#[trigger] c[j]).0) != nk((#[trigger] c[l]).0)
    &&& forall|j: int, l: int| 0 <= j < l < c.len() ==> (#[trigger] c[j]).1 != (#[trigger] c[l]).1
    &&& forall|j: int| 0 <= j < c.len() ==> #[trigger] cached_node(c, b, j)
    &&& forall|i: int| 0 <= i < n.len() && (#[trigger] n[i]).1 is Shared ==> is_cached(c, n[i].0)
}

/// Cache entry `j` names a node of the network that spells its key.
pub open spec fn cached_node(c: Seq<(NodeKeyM, u32)>, b: BetaNetM, j: int) -> bool {
    exists|i: int|
        0 <= i < b.nodes@.len() && (#[trigger] b.nodes@[i]).0 == c[j].1 && spells_key(
            b.nodes@[i].1,
            c[j].0,
        )
}

pub open spec fn is_cached(c: Seq<(NodeKeyM, u32)>, id: u32) -> bool {
    exists|j: int| 0 <= j < c.len() && (#[trigger] c[j]).1 == id
}

/// `Vec<u64>` equality (derived `PartialEq` of the key's vectors).
fn vec_eq(a: &Vec<u64>, b: &Vec<u64>) -> (r: bool)
    ensures
        r == (a@ == b@),
{
    if a.len() != b.len() {
        return false;
    }
    let mut i: usize = 0;
    while i < a.len()
        invariant
            a.len() == b.len(),
            i <= a.len(),
            forall|k: int| 0 <= k < i ==> a@[k] == b@[k],
        decreases a.len() - i,
    {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    assert(a@ =~= b@);
    true
}

/// `Vec::clone`.
fn copy(v: &Vec<u64>) -> (r: Vec<u64>)
    ensures
        r@ == v@,
{
    let mut r: Vec<u64> = Vec::new();
    let mut i: usize = 0;
    while i < v.len()
        invariant
            i <= v.len(),
            r@ == v@.take(i as int),
        decreases v.len() - i,
    {
        r.push(v[i]);
        assert(r@ =~= v@.take(i + 1));
        i += 1;
    }
    assert(v@.take(i as int) =~= v@);
    r
}

/// `NodeKey` equality (`PartialEq`, compiler.rs:328).
fn node_key_eq(a: &NodeKeyM, b: &NodeKeyM) -> (r: bool)
    ensures
        r == (nk(*a) == nk(*b)),
{
    a.parent == b.parent && a.kind == b.kind && vec_eq(&a.tests, &b.tests) && a.covered == b.covered
        && (a.covered || vec_eq(&a.read, &b.read)) && a.matching == b.matching && a.passing == b.passing
}

/// `shared_nodes.entry(key)` under map semantics, in `predicate_node` and
/// `group_node`, and `shared_node` (compiler.rs:1793), which finds the node with the
/// plan in the list of the key.
fn cached(cache: &Vec<(NodeKeyM, u32)>, key: &NodeKeyM) -> (r: Option<u32>)
    ensures
        r matches Some(id) ==> exists|j: int| 0 <= j < cache@.len() && nk((#[trigger] cache@[j]).0) == nk(*key) && cache@[j].1 == id,
        r is None ==> forall|j: int| 0 <= j < cache@.len() ==> nk((#[trigger] cache@[j]).0) != nk(*key),
{
    let mut j: usize = 0;
    while j < cache.len()
        invariant
            j <= cache@.len(),
            forall|l: int| 0 <= l < j ==> nk((#[trigger] cache@[l]).0) != nk(*key),
        decreases cache@.len() - j,
    {
        if node_key_eq(&cache[j].0, key) {
            return Some(cache[j].1);
        }
        j += 1;
    }
    None
}

/// Models `BetaNetwork::allocate_node_id` (beta.rs:1769) plus
/// `self.nodes.insert(node_id, node)`: the id is fresh (every key is below the
/// counter), so the map gains one entry.
fn create_node(b: &mut BetaNetM, node: BetaNodeM) -> (id: u32)
    requires
        old(b).next_node_id < u32::MAX,
    ensures
        id == old(b).next_node_id,
        final(b).next_node_id == old(b).next_node_id + 1,
        final(b).nodes@ == old(b).nodes@.push((id, node)),
{
    let id = b.next_node_id;
    b.next_node_id = b.next_node_id + 1;
    b.nodes.push((id, node));
    id
}

/// What `create_node` leaves of the invariant.
proof fn lemma_create_node(c: Seq<(NodeKeyM, u32)>, before: BetaNetM, after: BetaNetM, x: (u32, BetaNodeM))
    requires
        shared_wf(c, before),
        x.0 == before.next_node_id,
        after.next_node_id == before.next_node_id + 1,
        after.nodes@ == before.nodes@.push(x),
    ensures
        ({
            let n = after.nodes@;
            &&& forall|i: int| 0 <= i < n.len() ==> (#[trigger] n[i]).0 < after.next_node_id
            &&& forall|i: int, j: int| 0 <= i < j < n.len() ==> (#[trigger] n[i]).0 != (#[trigger] n[j]).0
            &&& forall|j: int| 0 <= j < c.len() ==> #[trigger] cached_node(c, after, j)
        }),
{
    let n0 = before.nodes@;
    let n = after.nodes@;
    assert forall|i: int| 0 <= i < n.len() implies (#[trigger] n[i]).0 < after.next_node_id by {
        if i < n0.len() {
            assert(n[i] == n0[i]);
        }
    }
    assert forall|i: int, j: int| 0 <= i < j < n.len() implies (#[trigger] n[i]).0 != (#[trigger] n[j]).0 by {
        assert(n[i] == n0[i]);
        if j < n0.len() {
            assert(n[j] == n0[j]);
        }
    }
    assert forall|j: int| 0 <= j < c.len() implies #[trigger] cached_node(c, after, j) by {
        assert(cached_node(c, before, j));
        let i = choose|i: int|
            0 <= i < n0.len() && (#[trigger] n0[i]).0 == c[j].1 && spells_key(n0[i].1, c[j].0);
        assert(n[i] == n0[i]);
    }
}

/// A node that the cache does not list (`create_rule_node`, and the partner that
/// `create_ncc_node` adds; beta.rs).
fn create_other_node(b: &mut BetaNetM, Ghost(c): Ghost<Seq<(NodeKeyM, u32)>>) -> (id: u32)
    requires
        shared_wf(c, *old(b)),
        old(b).next_node_id < u32::MAX,
    ensures
        shared_wf(c, *final(b)),
        final(b).next_node_id == old(b).next_node_id + 1,
{
    let ghost n0 = b.nodes@;
    let id = create_node(b, BetaNodeM::Other);
    proof {
        let n = b.nodes@;
        lemma_create_node(c, *old(b), *b, (id, BetaNodeM::Other));
        assert forall|i: int| 0 <= i < n.len() && (#[trigger] n[i]).1 is Shared implies is_cached(c, n[i].0) by {
            assert(n[i] == n0[i]);
        }
    }
    id
}

/// Models what `pattern_node`, `predicate_node` and `group_node`
/// (compiler.rs:1662/1880/1910) do with the cache: the node that is cached
/// under the key, or a new one with the join tests of the key, which the cache then
/// lists. `matching` says whether this rule has tests for the host. The keys that
/// `join_key` and `test_key` make exist whenever there are such tests, and `join_key`
/// says that it covers join tests only if it makes a `matching` for them.
fn ensure_node(
    compiler: &mut NodeCacheM,
    beta: &mut BetaNetM,
    key: NodeKeyM,
    matching: bool,
) -> (id: u32)
    requires
        shared_wf(old(compiler).shared_nodes@, *old(beta)),
        old(beta).next_node_id < u32::MAX,
        accounts_for_tests(key, matching),
    ensures
        shared_wf(final(compiler).shared_nodes@, *final(beta)),
        // The returned node is the one cached under exactly this key.
        exists|j: int| 0 <= j < final(compiler).shared_nodes@.len() && nk((#[trigger] final(compiler).shared_nodes@[j]).0) == nk(key)
            && final(compiler).shared_nodes@[j].1 == id,
        final(beta).next_node_id <= old(beta).next_node_id + 1,
        // The cache only grows.
        old(compiler).shared_nodes@.len() <= final(compiler).shared_nodes@.len(),
        forall|j: int| 0 <= j < old(compiler).shared_nodes@.len() ==> #[trigger] final(compiler).shared_nodes@[j] == old(compiler).shared_nodes@[j],
        // A cached key reuses its node: nothing changes.
        (exists|j: int| 0 <= j < old(compiler).shared_nodes@.len() && nk((#[trigger] old(compiler).shared_nodes@[j]).0) == nk(key))
            ==> final(beta).nodes@ == old(beta).nodes@ && final(beta).next_node_id == old(beta).next_node_id
                && final(compiler).shared_nodes@ == old(compiler).shared_nodes@,
{
    if let Some(id) = cached(&compiler.shared_nodes, &key) {
        return id;
    }
    let ghost c0 = compiler.shared_nodes@;
    let ghost n0 = beta.nodes@;
    let node = BetaNodeM::Shared {
        parent: key.parent,
        kind: key.kind,
        tests: copy(&key.tests),
        read: copy(&key.read),
        matching,
        passing: key.passing.is_some(),
    };
    let ghost added = node;
    let id = create_node(beta, node);
    compiler.shared_nodes.push((key, id));
    proof {
        let n = beta.nodes@;
        let c = compiler.shared_nodes@;
        let last = n0.len() as int;
        lemma_create_node(c0, *old(beta), *beta, (id, added));
        assert(n[last] == (id, added));
        assert(spells_key(added, key));
        assert forall|j: int, l: int| 0 <= j < l < c.len() implies nk((#[trigger] c[j]).0) != nk((#[trigger] c[l]).0) by {
            assert(c[j] == c0[j]);
            if l < c0.len() {
                assert(c[l] == c0[l]);
            }
        }
        assert forall|j: int, l: int| 0 <= j < l < c.len() implies (#[trigger] c[j]).1 != (#[trigger] c[l]).1 by {
            assert(c[j] == c0[j]);
            if l < c0.len() {
                assert(c[l] == c0[l]);
            } else {
                assert(cached_node(c0, *old(beta), j));
                let i = choose|i: int|
                    0 <= i < n0.len() && (#[trigger] n0[i]).0 == c0[j].1 && spells_key(n0[i].1, c0[j].0);
                assert(n0[i].0 < old(beta).next_node_id);
            }
        }
        assert forall|j: int| 0 <= j < c.len() implies #[trigger] cached_node(c, *beta, j) by {
            if j < c0.len() {
                assert(c[j] == c0[j]);
                assert(cached_node(c0, *beta, j));
                let i = choose|i: int|
                    0 <= i < n.len() && (#[trigger] n[i]).0 == c0[j].1 && spells_key(n[i].1, c0[j].0);
                assert(n[i].0 == c[j].1);
            } else {
                assert(n[last].0 == c[j].1);
            }
        }
        assert forall|i: int| 0 <= i < n.len() && (#[trigger] n[i]).1 is Shared implies is_cached(c, n[i].0) by {
            if i < last {
                assert(n[i] == n0[i]);
                assert(is_cached(c0, n0[i].0));
                let j = choose|j: int| 0 <= j < c0.len() && (#[trigger] c0[j]).1 == n0[i].0;
                assert(c[j].1 == n[i].0);
            } else {
                assert(c[c0.len() as int].1 == id);
            }
        }
        assert(c[c0.len() as int].0 == key);
    }
    id
}

/// `BetaNetwork::new(root_node_id)` (beta.rs:894) holds only the root node
/// and starts its counter after it; `ReteCompiler::new` has an empty cache.
fn new_node_state(root: u32) -> (r: (NodeCacheM, BetaNetM))
    requires
        root < u32::MAX,
    ensures
        shared_wf(r.0.shared_nodes@, r.1),
        r.1.next_node_id == root + 1,
{
    let compiler = NodeCacheM { shared_nodes: Vec::new() };
    let mut nodes: Vec<(u32, BetaNodeM)> = Vec::new();
    nodes.push((root, BetaNodeM::Other));
    (compiler, BetaNetM { nodes, next_node_id: root + 1 })
}

/// Theorem (sharing is exact): two conditions compiled one after the other, from
/// any reachable state, get the same node if and only if their keys (parent, kind
/// with its pattern or subnetwork, and the join tests and the host's tests as CLIPS
/// compares them) are equal. What a join test reads is part of that unless the tests as
/// CLIPS compares them cover it.
fn theorem_sharing_exact(
    compiler: &mut NodeCacheM,
    beta: &mut BetaNetM,
    key1: NodeKeyM,
    matching1: bool,
    key2: NodeKeyM,
    matching2: bool,
) -> (r: (u32, u32))
    requires
        shared_wf(old(compiler).shared_nodes@, *old(beta)),
        old(beta).next_node_id as int + 2 <= u32::MAX,
        accounts_for_tests(key1, matching1),
        accounts_for_tests(key2, matching2),
    ensures
        shared_wf(final(compiler).shared_nodes@, *final(beta)),
        (r.0 == r.1) == (nk(key1) == nk(key2)),
{
    let ghost s1 = nk(key1);
    let ghost s2 = nk(key2);
    let id1 = ensure_node(compiler, beta, key1, matching1);
    let ghost c1 = compiler.shared_nodes@;
    let id2 = ensure_node(compiler, beta, key2, matching2);
    proof {
        let c2 = compiler.shared_nodes@;
        let j1 = choose|j: int| 0 <= j < c1.len() && nk((#[trigger] c1[j]).0) == s1 && c1[j].1 == id1;
        let j2 = choose|j: int| 0 <= j < c2.len() && nk((#[trigger] c2[j]).0) == s2 && c2[j].1 == id2;
        assert(c2[j1] == c1[j1]);
        if j1 != j2 {
            if j1 < j2 {
                assert(nk(c2[j1].0) != nk(c2[j2].0));
                assert(c2[j1].1 != c2[j2].1);
            } else {
                assert(nk(c2[j2].0) != nk(c2[j1].0));
                assert(c2[j2].1 != c2[j1].1);
            }
        }
    }
    (id1, id2)
}

/// Models `ReteCompiler::validate_shared_nodes` (snapshot.rs:3424), "duplicate
/// cached beta node", "cached node of another kind", "beta node is not cached",
/// "cached beta node mismatch" and "dangling cached beta node", with one node for
/// each key. Returns `true` for `Ok`.
fn validate_shared_nodes(compiler: &NodeCacheM, beta: &BetaNetM) -> (ok: bool)
    requires
        shared_wf(compiler.shared_nodes@, *beta),
    ensures
        ok,
{
    let ghost n = beta.nodes@;
    let ghost c = compiler.shared_nodes@;
    // `keys: HashMap<NodeId, &NodeKey>`, by the place of the key in the cache.
    let mut keys: HashMapWithView<u32, usize> = HashMapWithView::new();
    let mut j: usize = 0;
    while j < compiler.shared_nodes.len()
        invariant
            n == beta.nodes@,
            c == compiler.shared_nodes@,
            shared_wf(c, *beta),
            j <= c.len(),
            forall|id: u32| #[trigger] keys@.contains_key(id) ==> keys@[id] < j && c[keys@[id] as int].1 == id,
            forall|l: int| 0 <= l < j ==> keys@.contains_key((#[trigger] c[l]).1),
        decreases c.len() - j,
    {
        let id = compiler.shared_nodes[j].1;
        // require!(keys.insert(*id, key).is_none(), "duplicate cached beta node");
        if keys.contains_key(&id) {
            proof {
                assert(c[keys@[id] as int].1 != c[j as int].1);
            }
            return false;
        }
        keys.insert(id, j);
        j += 1;
    }
    // `for (id, node) in &rete.beta.nodes`
    let mut i: usize = 0;
    while i < beta.nodes.len()
        invariant
            n == beta.nodes@,
            c == compiler.shared_nodes@,
            shared_wf(c, *beta),
            i <= n.len(),
            forall|id: u32| #[trigger] keys@.contains_key(id) ==> keys@[id] < c.len() && c[keys@[id] as int].1 == id,
            forall|l: int, k: int| 0 <= l < c.len() && i <= k < n.len() && (#[trigger] c[l]).1 == (#[trigger] n[k]).0 ==> keys@.contains_key(c[l].1),
            forall|k: int| 0 <= k < i ==> !keys@.contains_key((#[trigger] n[k]).0),
        decreases n.len() - i,
    {
        let id = beta.nodes[i].0;
        match &beta.nodes[i].1 {
            BetaNodeM::Other => {
                // require!(!keys.contains_key(id), "cached node of another kind");
                if keys.contains_key(&id) {
                    proof {
                        lemma_cached_spells(c, *beta, keys@[id] as int, i as int);
                    }
                    return false;
                }
            },
            BetaNodeM::Shared { parent, kind, tests, read, matching, passing } => {
                proof {
                    assert(is_cached(c, n[i as int].0));
                    let l = choose|l: int| 0 <= l < c.len() && (#[trigger] c[l]).1 == n[i as int].0;
                    assert(keys@.contains_key(c[l].1));
                    lemma_cached_spells(c, *beta, keys@[id] as int, i as int);
                }
                // `keys.remove(id).ok_or("beta node is not cached")?`
                let at = match keys.get(&id) {
                    Some(at) => *at,
                    None => return false,
                };
                keys.remove(&id);
                let key = &compiler.shared_nodes[at].0;
                let compared = vec_eq(&key.tests, tests) && vec_eq(&key.read, read);
                let accounted = key.matching.is_some() || (!*matching && (!key.covered || key.tests.len()
                    == 0));
                if !(key.parent == *parent && key.kind == *kind && compared && accounted
                    && key.passing.is_some() == *passing) {
                    return false;
                }
            },
        }
        proof {
            assert forall|l: int, k: int|
                0 <= l < c.len() && i + 1 <= k < n.len() && (#[trigger] c[l]).1 == (#[trigger] n[k]).0 implies keys@.contains_key(
                c[l].1,
            ) by {
                assert(n[i as int].0 != n[k].0);
            }
            assert forall|k: int| 0 <= k < i + 1 implies !keys@.contains_key((#[trigger] n[k]).0) by {}
        }
        i += 1;
    }
    proof {
        assert forall|id: u32| !keys@.contains_key(id) by {
            if keys@.contains_key(id) {
                let l = keys@[id] as int;
                assert(cached_node(c, *beta, l));
                let k = choose|k: int| 0 <= k < n.len() && (#[trigger] n[k]).0 == c[l].1 && spells_key(n[k].1, c[l].0);
                assert(!keys@.contains_key(n[k].0));
            }
        }
        assert(keys@.dom() =~= Set::<u32>::empty());
    }
    // require!(keys.is_empty(), "dangling cached beta node");
    keys.len() == 0
}

/// The node with the id of a cache entry spells its key.
proof fn lemma_cached_spells(c: Seq<(NodeKeyM, u32)>, b: BetaNetM, j: int, i: int)
    requires
        shared_wf(c, b),
        0 <= j < c.len(),
        0 <= i < b.nodes@.len(),
        b.nodes@[i].0 == c[j].1,
    ensures
        spells_key(b.nodes@[i].1, c[j].0),
{
    let n = b.nodes@;
    assert(cached_node(c, b, j));
    let k = choose|k: int| 0 <= k < n.len() && (#[trigger] n[k]).0 == c[j].1 && spells_key(n[k].1, c[j].0);
    if k < i {
        assert(n[k].0 != n[i].0);
    } else if i < k {
        assert(n[i].0 != n[k].0);
    }
}

/// One compilation step: a node that the cache lists, or another one.
pub enum BetaStepM {
    Shared { key: NodeKeyM, matching: bool },
    Other,
}

/// Theorem (snapshot accepts compiled caches): from `BetaNetwork::new()` and
/// `ReteCompiler::new()`, after any sequence of node creations, the snapshot's check
/// of the cache succeeds.
fn theorem_snapshot_accepts_compiled_nodes(root: u32, steps: Vec<BetaStepM>) -> (ok: bool)
    requires
        root as int + steps.len() < u32::MAX,
        forall|i: int| 0 <= i < steps@.len() ==> #[trigger] has_keys(steps@[i]),
    ensures
        ok,
{
    let (mut compiler, mut beta) = new_node_state(root);
    let mut steps = steps;
    let ghost total = steps.len();
    while steps.len() > 0
        invariant
            shared_wf(compiler.shared_nodes@, beta),
            beta.next_node_id + steps.len() <= root as int + 1 + total,
            root as int + total < u32::MAX,
            forall|i: int| 0 <= i < steps@.len() ==> #[trigger] has_keys(steps@[i]),
        decreases steps.len(),
    {
        proof {
            assert(has_keys(steps@[steps@.len() - 1]));
        }
        let ghost before = steps@;
        let step = steps.pop().unwrap();
        proof {
            assert forall|i: int| 0 <= i < steps@.len() implies #[trigger] has_keys(steps@[i]) by {
                assert(steps@[i] == before[i]);
            }
        }
        match step {
            BetaStepM::Shared { key, matching } => {
                ensure_node(&mut compiler, &mut beta, key, matching);
            },
            BetaStepM::Other => {
                create_other_node(&mut beta, Ghost(compiler.shared_nodes@));
            },
        }
    }
    validate_shared_nodes(&compiler, &beta)
}

/// The keys account for all tests of a node.
pub open spec fn has_keys(step: BetaStepM) -> bool {
    step matches BetaStepM::Shared { key, matching } ==> accounts_for_tests(key, matching)
}

}
