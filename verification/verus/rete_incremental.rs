//! Verus model: incremental Rete maintenance equals declarative matching.
//!
//! Models the join chain of `ReteNetwork` (crates/ferric-rules-core/src/rete.rs:
//! `assert_fact`, `enter_pattern`, `right_activate`, `propagate_join_fact`,
//! `emit_join_match`, `left_activate`, `hide_unmatched`, `retract_fact`),
//! optionally followed by one negative node (`negative_left_activate`,
//! `block_parent`, `collect_match_retractions` /
//! `apply_negative_retraction`, `cleanup_negative_memories_for_token`),
//! together with the `TokenStore` tree of tokens (token.rs), beta memories
//! (beta.rs), the negative memory (negative.rs) and the facts that each pattern
//! node has matched (pattern_network.rs over alpha.rs). Each model function
//! cites the production function it follows.
//!
//! What is proved (unbounded: any chain length `n`, any number of facts and
//! tokens, any alpha predicates and join tests, any iteration orders, any
//! fresh-key supply, any finite operation sequence):
//!
//! * `theorem_incremental_equals_declarative`: starting from the state after
//!   `seed_root_token`, after any sequence of assertions and retractions:
//!   - the working memory is the one the operation sequence defines
//!     (`wm_run`, a network-independent map semantics), so no operation can
//!     silently be dropped;
//!   - for every level `k <= n`, the fact tuples (`collect_all_facts`) of the
//!     tokens in beta memory `k` are exactly the declarative matches of the
//!     first `k` patterns over that working memory: tuples `x` of
//!     present facts where each `x[j]` passes the pattern predicate of join
//!     `j+1` and its join test against the data of `x[..j]`
//!     (`beta_tuples == matches_k`); no two tokens in one memory have the same
//!     tuple; every token in memory `k >= 1` has its parent in memory `k-1`;
//!     every token's bindings (`Tok.data`) are the data of its tuple's facts;
//!   - with a negative node (`declarative_neg_ok`): its memory holds exactly
//!     one pass-through per full-chain match that no present fact blocks
//!     (`neg_tuples == neg_matches`), each pass-through's parent is in memory
//!     `n` and it carries that parent's bindings; every parent in memory `n`
//!     is `blocked` iff some fact blocks it, and then its blocker set is
//!     exactly the set of blocking facts, and is `unblocked` iff none does.
//!     Without one, memory `n + 1` stays empty.
//! * `theorem_assert_delta`: an assertion keeps every existing join token
//!   (same id, contents and tuple) and the new join tokens are exactly those
//!   whose tuple mentions the asserted fact.
//! * `theorem_retract_delta`: a retraction (`tokens_containing`, then
//!   `retraction_roots`, then `collect_subtree` per root) removes exactly the
//!   join tokens whose tuple mentions the retracted fact and leaves all other
//!   join tokens unchanged.
//! * The invariant `inv` (pattern nodes' facts exact; join tokens form a
//!   level-indexed tree; each token locally sound; siblings have distinct
//!   facts; every (token, matching fact) pair has a child; negative memory
//!   exact) holds after every operation (`lemma_step`). Inside an assertion it
//!   holds between the turns of the pattern nodes for the network in which
//!   the nodes that are still to come do not match the fact (`waiting`,
//!   `lemma_enter_pattern`), whatever the order of the nodes. The state after
//!   every `join_fact`, every left/right-loop iteration and every negative
//!   left activation satisfies `inv_core` (`grows`); the transient state
//!   between inserting a level-`n` token and its `negative_left_activate`, and
//!   the retraction state before unblocking, satisfy it with those parents
//!   untracked (`inv_neg_except`). Covered subtleties: a token created during
//!   an assertion reaches a join whose pattern node has matched the asserted
//!   fact already (it joins the fact on arrival) or has not yet (it does not,
//!   and the fact's turn at that node adds the pair); joins that share a
//!   pattern node, where the right activations go from the deepest join up, so
//!   that no pair is joined twice; a fact that both extends the chain and
//!   blocks at the negative node.
//! * Non-vacuity: `lemma_sched_satisfiable` exhibits oracles meeting the
//!   scheduler hypothesis; from the main theorem, `example_shared_alpha_self_join`
//!   derives that `(a ?x) (a ?y)` holds `[7, 7]` exactly once, with bindings
//!   `[v, v]`, after asserting `7`;
//!   `example_negation` that `(a ?x) (not (a ?y&:(= ?y (+ ?x 1))))` over
//!   facts `10`, `11` passes `[11]` and blocks `[10]` by exactly fact `11`;
//!   and `example_negation_retract` that retracting `11` again unblocks
//!   `[10]` and leaves no token for `[11]`.
//!
//! Abstractions and simplifications (fidelity gaps):
//!
//! * Facts are `nat` ids with data of an arbitrary type `V`; the `FactBase`
//!   is a map. Join and negative-node tests are arbitrary predicates over
//!   (parent data, fact data); what a token and those above it bind is
//!   abstracted as the sequence of the data of the facts on the token's chain
//!   (`Tok.data`), which determines it except for fact addresses. Joins on
//!   these are not modelled. Neither are sequence (multifield) patterns nor the queue
//!   of their matches (`queue_splits`, `enter_splits`, `defer_first_split`).
//! * The alpha network and the pattern network are abstracted together by a
//!   predicate per pattern node (`Net.alpha`); every join that a pattern node
//!   enters reads the same alpha memory (in production a node can enter joins
//!   of several memories, `PatternNode.memories`). `St.amem` holds the facts
//!   that a node has matched so far. Production puts an asserted fact into its
//!   alpha memories at once and hides it from the nodes that are still to come
//!   (`hide_unmatched`, which looks only at the newest candidate); that this
//!   gives a left activation the same candidates is not proved.
//! * Every iteration order (matched facts, beta memory tokens, the order in
//!   which a fact enters the pattern nodes, the order of unblocking transitions)
//!   is chosen by an oracle `ord(clock, set)` that returns any duplicate-free
//!   enumeration; the clock advances on each use, so any production order is
//!   one instance. Token keys come from an oracle `fresh(clock, live keys)`
//!   returning a non-live key (`SlotMap::insert`). Within the turn of one
//!   pattern node the right activations go from the negative node to the
//!   deepest join and up: production goes through the node's `subscribers`,
//!   which are in creation order, from the last one, and a node is newer than
//!   every node that it descends from. The CLIPS order that `Place` gives to
//!   pattern nodes and to unblocking transitions is not modelled: it orders
//!   activations but does not change memory contents.
//! * Index narrowing (`collect_candidate_facts` /
//!   `indexed_parent_tokens`, rete.rs:2691/2794) is modelled by the
//!   full-scan fallback. The indexed path gives the same result only if an
//!   index lookup returns every entry that passes the indexed equality test;
//!   that index property is not proved here. Nor is it modelled that production
//!   compares a fact and a partial match once for several nodes with the same
//!   tests (`Turned` and `Entered`, rete/compare.rs).
//! * `collect_subtree` and the removal of the tokens that it lists are modelled
//!   by their effect (the root and all of its descendants, including
//!   pass-throughs of removed parents); the loop and the reverse indexes
//!   `fact_to_tokens`, `parent_to_children` and `fact_to_blocked` are modelled by
//!   the sets they index, not as data.
//!   At this level the ancestor filter of `retraction_roots` is not load
//!   bearing (starting from every affected token removes the same set), so the
//!   model does not check that production lists each token once
//!   (`core_stores_token_store.rs` does). Retraction is modelled by its final
//!   state; the negative node's per-parent loops are modelled by their aggregate
//!   effect (they touch distinct parents independently). Block-order chronology (primary
//!   blockers, `allocate_block_order`) is not modelled: it orders
//!   transitions and activations but does not change memory contents.
//! * The token store is split by owner into join tokens (`tokens`) and
//!   pass-through tokens (`pts`), with keys fresh across both.
//! * Scope: one chain of joins with at most one negative node, placed last
//!   and below at least one join (`net_wf`). Not modelled: a negative node
//!   with descendants or directly under the root, terminal nodes and the
//!   agenda (activations), predicate/NCC/exists nodes, tests that the host
//!   evaluates (`host_tests`, `search`), nodes with several children, rule
//!   installation/removal, `clear_working_memory`.
//! * Ghost state: `St.root` and `St.clock`.
//!
//! Trusted base: Verus, Z3 and vstd. No `assume`, `admit`,
//! `external_body` or other trusted glue.
use vstd::prelude::*;

verus! {

broadcast use {
    vstd::set::group_set_lemmas,
    vstd::map::group_map_lemmas,
    vstd::seq::group_seq_axioms,
    vstd::set_lib::range_set_properties,
    vstd::seq_lib::lemma_seq_contains_after_push,
    vstd::seq_lib::lemma_seq_empty_contains_nothing,
    vstd::iset::group_iset_lemmas,
};

/// `FactId` (crates/ferric-rules-core/src/fact.rs:174, a SlotMap key).
pub type FactId = nat;

/// `TokenId` (crates/ferric-rules-core/src/token.rs:22, a SlotMap key).
pub type TokenId = nat;

/// Compiled network shape: the root (level 0) followed by joins `1..=n`,
/// each the only child of the previous one (`BetaNode::Root` / `BetaNode::Join`,
/// crates/ferric-rules-core/src/beta.rs:623). Join `k` is entered from
/// pattern node `alpha_of(k)` (`BetaNode::Join.pattern`); several joins may be
/// entered from the same one (`PatternNode.subscribers`).
#[verifier::reject_recursive_types(V)]
pub struct Net<V> {
    pub n: nat,
    /// `PatternNetwork.nodes` ids.
    pub alphas: Set<nat>,
    pub alpha_of: spec_fn(nat) -> nat,
    /// Whether the constant-test path into the alpha memory of pattern node `a`
    /// accepts a fact with this id and data (`AlphaNetwork::assert_fact`,
    /// crates/ferric-rules-core/src/alpha.rs:885). Production tests the data only;
    /// the proofs use the id for a fact that a node does not see yet.
    pub alpha: spec_fn(nat, FactId, V) -> bool,
    /// `evaluate_join(fact, Some(parent), tests)` of join `k`
    /// (crates/ferric-rules-core/src/rete.rs:2738), over the parent token's
    /// data (abstracting its bindings) and the fact's data.
    pub test: spec_fn(nat, Seq<V>, V) -> bool,
    /// Whether a negative node (`BetaNode::Negative`, beta.rs:663) follows
    /// join `n` as level `n + 1`, as in `(a ?x) ... (not (c ?x))`.
    pub neg: bool,
    /// The negative node's `pattern`.
    pub neg_alpha: nat,
    /// The negative node's join tests (`evaluate_pattern`, rete.rs:2820,
    /// non-sequence branch) over the parent's data and the fact's data.
    pub neg_test: spec_fn(Seq<V>, V) -> bool,
}

pub open spec fn net_wf<V>(net: Net<V>) -> bool {
    &&& forall|k: nat| 1 <= k <= net.n ==> net.alphas.contains(#[trigger] (net.alpha_of)(k))
    &&& net.neg ==> net.n >= 1 && net.alphas.contains(net.neg_alpha)
}

/// Scheduler oracles: every iteration order (`ord`) and every fresh token key
/// (`fresh`), indexed by a clock that advances on each use.
pub struct Sched {
    pub ord: spec_fn(nat, Set<nat>) -> Seq<nat>,
    pub fresh: spec_fn(nat, Set<nat>) -> nat,
}

/// `ord` enumerates its set exactly once (HashSet / OrderedSet iteration);
/// `fresh` never returns a live key (`SlotMap::insert`).
pub open spec fn sched_ok(sc: Sched) -> bool {
    &&& forall|c: nat, s: Set<nat>| #[trigger] (sc.ord)(c, s).no_duplicates()
    &&& forall|c: nat, s: Set<nat>, x: nat| #[trigger] (sc.ord)(c, s).contains(x) <==> s.contains(x)
    &&& forall|c: nat, s: Set<nat>| !s.contains(#[trigger] (sc.fresh)(c, s))
}

/// `Token` (crates/ferric-rules-core/src/token.rs:35); `data` abstracts
/// `bindings` (the data of every fact on the token's chain), `owner` is the
/// level of `owner_node`.
pub struct Tok<V> {
    pub fact: Option<FactId>,
    pub data: Seq<V>,
    pub parent: Option<TokenId>,
    pub owner: nat,
}

/// Runtime state: `FactBase` contents (`wm`), the facts that each pattern node
/// has matched (`amem`, `AlphaMemory.facts` less a fact that awaits its turn), `BetaMemory.tokens` per level (`mem`; level `n + 1` is
/// the negative node's memory). `TokenStore.tokens` is split by owner into
/// join/root tokens (`tokens`) and the negative node's pass-through tokens
/// (`pts`); keys are fresh across both, as in the single production store.
/// `blocked` / `unblocked` are `NegativeMemory.blocked` / `.unblocked`
/// (crates/ferric-rules-core/src/negative.rs:41). Ghost: `root` (the token
/// made by `seed_root_token`, crates/ferric-rules-core/src/rete.rs:635) and
/// `clock` (scheduler time).
pub struct St<V> {
    pub wm: Map<FactId, V>,
    pub amem: Map<nat, Set<FactId>>,
    pub tokens: Map<TokenId, Tok<V>>,
    pub mem: Map<nat, Set<TokenId>>,
    pub pts: Map<TokenId, Tok<V>>,
    pub blocked: Map<TokenId, Set<FactId>>,
    pub unblocked: Map<TokenId, TokenId>,
    pub root: TokenId,
    pub clock: nat,
}

// ---------------------------------------------------------------------------
// Production algorithm (positive join chain)
// ---------------------------------------------------------------------------
/// Models `NetworkDrive::propagate_join_fact` (crates/ferric-rules-core/src/rete.rs:1644),
/// non-sequence branch: skip a parent that is gone, reject when the join
/// tests fail, otherwise emit one token.
pub open spec fn join_fact<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    p: TokenId,
    g: FactId,
) -> St<V>
    decreases net.n - k, 3nat, 0nat,
{
    if !(1 <= k <= net.n) {
        s
    } else if !s.tokens.contains_key(p) {
        s
    } else if !(net.test)(k, s.tokens[p].data, s.wm[g]) {
        s
    } else {
        emit(net, sc, s, k, p, g)
    }
}

/// Models `NetworkDrive::emit_join_match` (crates/ferric-rules-core/src/rete.rs:1847):
/// build the child token (with what the join binds of the fact), insert it in
/// the token store (`TokenStore::insert`, token.rs:249) and in the join's beta
/// memory (`BetaMemory::insert_indexed`, beta.rs:253), then
/// `propagate_token` (rete.rs:2546) to the only child: the next join is
/// left-activated (`propagate_to_child`, rete.rs:2591); after the last join
/// the child is the negative node (`negative_left_activate`) when there is
/// one, else the terminal node (activations are not modelled).
pub open spec fn emit<V>(net: Net<V>, sc: Sched, s: St<V>, k: nat, p: TokenId, g: FactId) -> St<V>
    decreases net.n - k, 2nat, 0nat,
{
    if !(1 <= k <= net.n) {
        s
    } else {
        let t = (sc.fresh)(s.clock, s.tokens.dom() + s.pts.dom());
        let tok = Tok {
            fact: Some(g),
            data: s.tokens[p].data.push(s.wm[g]),
            parent: Some(p),
            owner: k,
        };
        let s1 = St {
            tokens: s.tokens.insert(t, tok),
            mem: s.mem.insert(k, s.mem[k].insert(t)),
            clock: s.clock + 1,
            ..s
        };
        if k < net.n {
            left_activate(net, sc, s1, k + 1, t)
        } else if net.neg {
            neg_left(net, sc, s1, t)
        } else {
            s1
        }
    }
}

/// A pass-through token of the negative node: no fact, the parent's
/// bindings (`store_passthrough`, crates/ferric-rules-core/src/rete.rs:812).
pub open spec fn pt_tok<V>(net: Net<V>, d: Seq<V>, p: TokenId) -> Tok<V> {
    Tok { fact: None, data: d, parent: Some(p), owner: net.n + 1 }
}

/// Models `NetworkDrive::negative_left_activate` (crates/ferric-rules-core/src/rete.rs:1965):
/// collect the facts of the negative node's alpha memory that pass its tests
/// (full-scan path of `collect_candidate_facts`); with none, insert a
/// pass-through token into the token store and the node's beta memory and
/// record it with `set_unblocked` (negative.rs:184); otherwise record every
/// blocking fact with `add_blocker` (negative.rs:93). Block-order
/// chronology is not modelled.
pub open spec fn neg_left<V>(net: Net<V>, sc: Sched, s: St<V>, t: TokenId) -> St<V> {
    let d = s.tokens[t].data;
    let bl = s.amem[net.neg_alpha].filter(
        |g: FactId| s.wm.contains_key(g) && (net.neg_test)(d, s.wm[g]),
    );
    if bl == Set::<FactId>::empty() {
        let pt = (sc.fresh)(s.clock, s.tokens.dom() + s.pts.dom());
        St {
            pts: s.pts.insert(pt, pt_tok(net, d, t)),
            mem: s.mem.insert(net.n + 1, s.mem[net.n + 1].insert(pt)),
            unblocked: s.unblocked.insert(t, pt),
            clock: s.clock + 1,
            ..s
        }
    } else {
        St { blocked: s.blocked.insert(t, bl), ..s }
    }
}

/// Models the negative arm of `NetworkDrive::right_activate`
/// (crates/ferric-rules-core/src/rete.rs:1572) for fact `f`, with `block_parent` for
/// every parent whose test passes (`compare_matches`): a blocked one records `f` as a further blocker; an
/// unblocked one, which has the same data as its pass-through, becomes blocked
/// by `f` (`remove_unblocked` + `add_blocker`) and its pass-through is removed
/// from the token store and the node's beta memory (`retract_token_cascade`;
/// the pass-through has no descendants besides activations). The per-parent
/// steps act on distinct parents independently and are modelled by their
/// aggregate effect.
pub open spec fn neg_right<V>(net: Net<V>, s: St<V>, f: FactId) -> St<V> {
    let v = s.wm[f];
    let newly = s.unblocked.dom().filter(
        |p: TokenId| s.mem[net.n].contains(p) && (net.neg_test)(s.pts[s.unblocked[p]].data, v),
    );
    let gone = s.pts.dom().filter(
        |pt: TokenId| exists|p: TokenId| #[trigger] newly.contains(p) && s.unblocked[p] == pt,
    );
    St {
        blocked: Map::new(
            s.blocked.dom() + newly,
            |p: TokenId|
                if s.blocked.contains_key(p) {
                    if (net.neg_test)(s.tokens[p].data, v) {
                        s.blocked[p].insert(f)
                    } else {
                        s.blocked[p]
                    }
                } else {
                    Set::<FactId>::empty().insert(f)
                },
        ),
        unblocked: s.unblocked.remove_keys(newly),
        pts: s.pts.remove_keys(gone),
        mem: s.mem.insert(net.n + 1, s.mem[net.n + 1].difference(gone)),
        ..s
    }
}

/// Models `NetworkDrive::left_activate` (crates/ferric-rules-core/src/rete.rs:1894):
/// a missing parent token returns early; otherwise the candidate facts of the
/// join's alpha memory (`collect_candidate_facts`, rete.rs:2691, full-scan
/// path, without a fact that `hide_unmatched` hides from the join's pattern
/// node) are enumerated in scheduler order and each is offered to
/// `propagate_join_fact`. Those of a join without tests are all of them
/// (`uncompared_facts`), and go to `emit_join_match` at once.
pub open spec fn left_activate<V>(net: Net<V>, sc: Sched, s: St<V>, k: nat, t: TokenId) -> St<V>
    decreases net.n - k, 5nat, 0nat,
{
    if !(1 <= k <= net.n) {
        s
    } else if !s.tokens.contains_key(t) {
        s
    } else {
        let fs = (sc.ord)(s.clock, s.amem[(net.alpha_of)(k)]);
        left_loop(net, sc, St { clock: s.clock + 1, ..s }, k, t, fs)
    }
}

/// The `for fact_id in fact_ids` loop of `left_activate`
/// (crates/ferric-rules-core/src/rete.rs:1894), including the
/// `fact_base.get(fact_id) else continue` guard.
pub open spec fn left_loop<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    t: TokenId,
    fs: Seq<FactId>,
) -> St<V>
    decreases net.n - k, 4nat, fs.len(),
{
    if !(1 <= k <= net.n) || fs.len() == 0 {
        s
    } else {
        let s1 = if s.wm.contains_key(fs[0]) {
            join_fact(net, sc, s, k, t, fs[0])
        } else {
            s
        };
        left_loop(net, sc, s1, k, t, fs.drop_first())
    }
}

/// Models the loop of `NetworkDrive::right_activate`
/// (crates/ferric-rules-core/src/rete.rs:1572) over parent tokens, join arm.
/// Production goes over those only that match (`compare_matches`, or `only_match`
/// and `all_matches` for a join without tests); here the comparison with each is a
/// part of the loop, which skips the others.
pub open spec fn right_loop<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    ps: Seq<TokenId>,
    f: FactId,
) -> St<V>
    decreases ps.len(),
{
    if ps.len() == 0 {
        s
    } else {
        right_loop(net, sc, join_fact(net, sc, s, k, ps[0], f), k, ps.drop_first(), f)
    }
}

/// Models the join arm of `NetworkDrive::enter_pattern`
/// (crates/ferric-rules-core/src/rete.rs:1255) from join `k` on: the
/// joins entered from pattern node `a`, newest first, each with the parent
/// tokens that its parent memory holds by then. A join is newer than the joins
/// it descends from, so the levels go down.
pub open spec fn enter_joins<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    a: nat,
    f: FactId,
) -> St<V>
    decreases k,
{
    if k == 0 {
        s
    } else {
        let s1 = if (net.alpha_of)(k) == a {
            let ps = (sc.ord)(s.clock, s.mem[(k - 1) as nat]);
            right_loop(net, sc, St { clock: s.clock + 1, ..s }, k, ps, f)
        } else {
            s
        };
        enter_joins(net, sc, s1, (k - 1) as nat, a, f)
    }
}

/// Pattern node `a` starts to see fact `f`: `Arriving::place` reaches its place
/// (crates/ferric-rules-core/src/rete.rs:1255), so that
/// `hide_unmatched` no longer hides the fact in its alpha memory.
pub open spec fn admit<V>(s: St<V>, a: nat, f: FactId) -> St<V> {
    St { amem: s.amem.insert(a, s.amem[a].insert(f)), ..s }
}

/// Models `NetworkDrive::enter_pattern`
/// (crates/ferric-rules-core/src/rete.rs:1255) for pattern node `a`.
/// The negative node is created after every join of its chain (its ancestors),
/// so it is right-activated first.
pub open spec fn enter_pattern<V>(net: Net<V>, sc: Sched, s: St<V>, a: nat, f: FactId) -> St<V> {
    let s1 = admit(s, a, f);
    let s2 = if net.neg && net.neg_alpha == a {
        neg_right(net, s1, f)
    } else {
        s1
    };
    enter_joins(net, sc, s2, net.n, a, f)
}

/// The `for pattern in patterns` loop of `NetworkDrive::assert_fact`.
pub open spec fn enter_patterns<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    ps: Seq<nat>,
    f: FactId,
) -> St<V>
    decreases ps.len(),
{
    if ps.len() == 0 {
        s
    } else {
        enter_patterns(net, sc, enter_pattern(net, sc, s, ps[0], f), ps.drop_first(), f)
    }
}

/// The pattern nodes whose alpha memory accepts fact `f` with data `v`
/// (`AlphaNetwork::assert_fact`, crates/ferric-rules-core/src/alpha.rs:885, then
/// `ReteNetwork::pattern_nodes`, crates/ferric-rules-core/src/rete.rs:860).
pub open spec fn accepting<V>(net: Net<V>, f: FactId, v: V) -> Set<nat> {
    net.alphas.filter(|a: nat| (net.alpha)(a, f, v))
}

/// Models `NetworkDrive::assert_fact` (crates/ferric-rules-core/src/rete.rs:1157)
/// for a chain of joins without sequence patterns. `s.wm` already holds `f` (the
/// engine inserts the fact into the `FactBase` first:
/// crates/ferric-rules-runtime/src/engine.rs:702). The order among the pattern
/// nodes is a scheduler choice (any order is covered, including production's).
pub open spec fn assert_fact<V>(net: Net<V>, sc: Sched, s: St<V>, f: FactId) -> St<V> {
    let ps = (sc.ord)(s.clock, accepting(net, f, s.wm[f]));
    enter_patterns(net, sc, St { clock: s.clock + 1, ..s }, ps, f)
}

/// The ancestor `d` parent links above `t` (the walk of
/// `TokenStore::retraction_roots`, crates/ferric-rules-core/src/token.rs:503).
pub open spec fn anc<V>(toks: Map<TokenId, Tok<V>>, t: TokenId, d: nat) -> TokenId
    decreases d,
{
    if d == 0 {
        t
    } else {
        anc(toks, toks[t].parent->0, (d - 1) as nat)
    }
}

/// Models `TokenStore::tokens_containing` (crates/ferric-rules-core/src/token.rs:483):
/// the `fact_to_tokens` index lists the tokens whose own fact is `f`.
pub open spec fn tokens_containing<V>(toks: Map<TokenId, Tok<V>>, f: FactId) -> Set<TokenId> {
    toks.dom().filter(|t: TokenId| toks[t].fact == Some(f))
}

/// Models the per-token test of `TokenStore::retraction_roots`
/// (crates/ferric-rules-core/src/token.rs:503): no ancestor on the parent
/// chain is affected.
pub open spec fn is_retraction_root<V>(
    toks: Map<TokenId, Tok<V>>,
    affected: Set<TokenId>,
    t: TokenId,
) -> bool {
    &&& affected.contains(t)
    &&& forall|d: nat| 1 <= d <= toks[t].owner ==> !affected.contains(#[trigger] anc(toks, t, d))
}

/// Models `TokenStore::retraction_roots` (crates/ferric-rules-core/src/token.rs:503).
pub open spec fn retraction_roots<V>(toks: Map<TokenId, Tok<V>>, affected: Set<TokenId>) -> Set<
    TokenId,
> {
    affected.filter(|t: TokenId| is_retraction_root(toks, affected, t))
}

/// The tokens that `TokenStore::collect_subtree(root)` lists for every root
/// (crates/ferric-rules-core/src/token.rs:388; loop at rete/retract.rs:114),
/// specified by its effect: each root and all of its descendants.
pub open spec fn cascade<V>(toks: Map<TokenId, Tok<V>>, roots: Set<TokenId>) -> Set<TokenId> {
    toks.dom().filter(
        |t: TokenId| exists|d: nat| d <= toks[t].owner && #[trigger] roots.contains(anc(toks, t, d)),
    )
}

pub open spec fn removed_by<V>(toks: Map<TokenId, Tok<V>>, f: FactId) -> Set<TokenId> {
    cascade(toks, retraction_roots(toks, tokens_containing(toks, f)))
}

/// Models `NetworkDrive::retract_fact` (crates/ferric-rules-core/src/rete/retract.rs:97)
/// for a chain of joins, together with the engine's `FactBase::retract`
/// (crates/ferric-rules-runtime/src/matching.rs:160, which runs first; the
/// drive receives the removed fact): steps 1-3 (tokens
/// containing the fact, retraction roots, cascades), removal of each removed
/// token from its owner's beta memory (`remove_indexed`, rete/retract.rs:338), and
/// `AlphaNetwork::retract_fact` (alpha.rs:911; removing `f` from a memory
/// that does not hold it is a no-op).
///
/// With a negative node: the cascades also remove the pass-throughs of
/// removed parents; `cleanup_negative_memories_for_token` (rete.rs:2359)
/// drops the negative-memory entries of removed parents; if the fact was in
/// the negative node's alpha memory, `collect_match_retractions`
/// (rete.rs:2113) and `apply_negative_retraction` (rete.rs:2255) remove it
/// from every surviving parent's blocker set, and every parent left with no
/// blocker gets a new pass-through (`unblock_loop`, in scheduler order).
/// Primary-blocker chronology is not modelled; it only orders transitions.
pub open spec fn retract_fact<V>(net: Net<V>, sc: Sched, s: St<V>, f: FactId) -> St<V> {
    let rm = removed_by(s.tokens, f);
    let gone = s.pts.dom().filter(|pt: TokenId| rm.contains(s.pts[pt].parent->0));
    let blocked1 = s.blocked.remove_keys(rm);
    let negr = net.neg && s.amem[net.neg_alpha].contains(f);
    let freed = if negr {
        blocked1.dom().filter(|p: TokenId| blocked1[p] == Set::<FactId>::empty().insert(f))
    } else {
        Set::<TokenId>::empty()
    };
    let blocked2 = if negr {
        Map::new(blocked1.dom() - freed, |p: TokenId| blocked1[p].remove(f))
    } else {
        blocked1
    };
    let s_mid = St {
        tokens: s.tokens.remove_keys(rm),
        mem: Map::new(
            s.mem.dom(),
            |k: nat|
                if k == net.n + 1 {
                    s.mem[k].difference(gone)
                } else {
                    s.mem[k].difference(rm)
                },
        ),
        pts: s.pts.remove_keys(gone),
        blocked: blocked2,
        unblocked: s.unblocked.remove_keys(rm),
        amem: Map::new(s.amem.dom(), |a: nat| s.amem[a].remove(f)),
        wm: s.wm.remove(f),
        clock: s.clock + 1,
        ..s
    };
    unblock_loop(net, sc, s_mid, (sc.ord)(s.clock, freed))
}

/// The negative transitions of `retract_fact` (rete/retract.rs:97), each
/// handled by `apply_negative_retraction` (rete.rs:2255): a parent that is
/// still live and has no blocker left gets a pass-through token, recorded
/// with `set_unblocked`.
pub open spec fn unblock_loop<V>(net: Net<V>, sc: Sched, s: St<V>, ps: Seq<TokenId>) -> St<V>
    decreases ps.len(),
{
    if ps.len() == 0 {
        s
    } else {
        let p = ps[0];
        let s1 = if s.tokens.contains_key(p) {
            let pt = (sc.fresh)(s.clock, s.tokens.dom() + s.pts.dom());
            St {
                pts: s.pts.insert(pt, pt_tok(net, s.tokens[p].data, p)),
                mem: s.mem.insert(net.n + 1, s.mem[net.n + 1].insert(pt)),
                unblocked: s.unblocked.insert(p, pt),
                clock: s.clock + 1,
                ..s
            }
        } else {
            s
        };
        unblock_loop(net, sc, s1, ps.drop_first())
    }
}

/// Models `TokenStore::collect_all_facts` (crates/ferric-rules-core/src/token.rs:417)
/// for a token `k` levels deep: the facts on its parent chain, root first.
pub open spec fn facts<V>(toks: Map<TokenId, Tok<V>>, t: TokenId, k: nat) -> Seq<FactId>
    decreases k,
{
    if k == 0 {
        Seq::empty()
    } else {
        facts(toks, toks[t].parent->0, (k - 1) as nat).push(toks[t].fact->0)
    }
}

pub open spec fn tuple<V>(toks: Map<TokenId, Tok<V>>, t: TokenId) -> Seq<FactId> {
    facts(toks, t, toks[t].owner)
}

// ---------------------------------------------------------------------------
// Invariants
// ---------------------------------------------------------------------------
pub open spec fn jmatch<V>(net: Net<V>, wm: Map<FactId, V>, k: nat, d: Seq<V>, g: FactId) -> bool {
    &&& wm.contains_key(g)
    &&& (net.alpha)((net.alpha_of)(k), g, wm[g])
    &&& (net.test)(k, d, wm[g])
}

pub open spec fn is_child<V>(toks: Map<TokenId, Tok<V>>, c: TokenId, p: TokenId, g: FactId) -> bool {
    &&& toks.contains_key(c)
    &&& toks[c].parent == Some(p)
    &&& toks[c].fact == Some(g)
}

pub open spec fn has_child<V>(toks: Map<TokenId, Tok<V>>, p: TokenId, g: FactId) -> bool {
    exists|c: TokenId| #[trigger] is_child(toks, c, p, g)
}

pub open spec fn root_tok<V>() -> Tok<V> {
    Tok { fact: None, data: Seq::empty(), parent: None, owner: 0 }
}

pub open spec fn inv_struct<V>(net: Net<V>, s: St<V>) -> bool {
    &&& forall|k: nat| k <= net.n ==> #[trigger] s.mem.contains_key(k)
    &&& forall|k: nat, t: TokenId|
        k <= net.n && #[trigger] s.mem[k].contains(t) ==> s.tokens.contains_key(t)
            && s.tokens[t].owner == k
    &&& forall|t: TokenId| #[trigger]
        s.tokens.contains_key(t) ==> s.tokens[t].owner <= net.n && s.mem[s.tokens[t].owner].contains(
            t,
        )
    &&& s.tokens.contains_key(s.root)
    &&& s.tokens[s.root] == root_tok::<V>()
    &&& forall|t: TokenId| #[trigger]
        s.tokens.contains_key(t) && s.tokens[t].owner == 0 ==> t == s.root
    &&& forall|t: TokenId| #[trigger]
        s.tokens.contains_key(t) && s.tokens[t].owner > 0 ==> s.tokens[t].fact is Some
    // Triggered on `.parent` (not on liveness) so that the parent chain is not
    // followed by the solver without bound.
    &&& forall|t: TokenId|
        #![trigger s.tokens[t].parent]
        s.tokens.contains_key(t) && s.tokens[t].owner > 0 ==> {
            &&& s.tokens[t].parent is Some
            &&& s.tokens.contains_key(s.tokens[t].parent->0)
            &&& s.tokens[s.tokens[t].parent->0].owner + 1 == s.tokens[t].owner
        }
}

pub open spec fn inv_sound<V>(net: Net<V>, s: St<V>) -> bool {
    forall|t: TokenId|
        #![trigger s.tokens[t].parent]
        s.tokens.contains_key(t) && s.tokens[t].owner > 0 ==> {
            &&& jmatch(
                net,
                s.wm,
                s.tokens[t].owner,
                s.tokens[s.tokens[t].parent->0].data,
                s.tokens[t].fact->0,
            )
            &&& s.tokens[t].data == s.tokens[s.tokens[t].parent->0].data.push(
                s.wm[s.tokens[t].fact->0],
            )
        }
}

pub open spec fn inv_unique<V>(s: St<V>) -> bool {
    forall|c1: TokenId, c2: TokenId, p: TokenId, g: FactId|
        #[trigger] is_child(s.tokens, c1, p, g) && #[trigger] is_child(s.tokens, c2, p, g) ==> c1
            == c2
}

pub open spec fn inv_alpha<V>(net: Net<V>, s: St<V>) -> bool {
    &&& forall|a: nat|
        #![trigger net.alphas.contains(a)]
        #![trigger s.amem.contains_key(a)]
        net.alphas.contains(a) <==> s.amem.contains_key(a)
    &&& forall|a: nat, g: FactId|
        s.amem.contains_key(a) ==> (#[trigger] s.amem[a].contains(g) <==> (s.wm.contains_key(g)
            && (net.alpha)(a, g, s.wm[g])))
}

pub open spec fn inv_pos<V>(net: Net<V>, s: St<V>) -> bool {
    &&& inv_struct(net, s)
    &&& inv_sound(net, s)
    &&& inv_unique(s)
    &&& inv_alpha(net, s)
}

/// Fact `g` would block a parent with data `d` at the negative node.
pub open spec fn nmatch<V>(net: Net<V>, wm: Map<FactId, V>, d: Seq<V>, g: FactId) -> bool {
    &&& wm.contains_key(g)
    &&& (net.alpha)(net.neg_alpha, g, wm[g])
    &&& (net.neg_test)(d, wm[g])
}

pub open spec fn no_blocker<V>(net: Net<V>, wm: Map<FactId, V>, d: Seq<V>) -> bool {
    forall|g: FactId| !#[trigger] nmatch(net, wm, d, g)
}

/// `b` is exactly the (non-empty) set of facts that block data `d`.
pub open spec fn exact_blockers<V>(net: Net<V>, wm: Map<FactId, V>, d: Seq<V>, b: Set<FactId>) -> bool {
    &&& forall|g: FactId|
        #![trigger b.contains(g)]
        #![trigger nmatch(net, wm, d, g)]
        b.contains(g) <==> nmatch(net, wm, d, g)
    &&& exists|g: FactId| #[trigger] b.contains(g)
}

/// Negative-memory invariant, except that the level-`n` parents in `free`
/// are not tracked yet (they await `negative_left_activate` or an unblock).
pub open spec fn inv_neg_except<V>(net: Net<V>, s: St<V>, free: Set<TokenId>) -> bool {
    &&& !net.neg ==> s.pts.dom() == Set::<TokenId>::empty() && s.blocked.dom() == Set::<
        TokenId,
    >::empty() && s.unblocked.dom() == Set::<TokenId>::empty()
    &&& s.mem.contains_key(net.n + 1)
    &&& forall|pt: TokenId| #[trigger] s.mem[net.n + 1].contains(pt) <==> s.pts.contains_key(pt)
    &&& forall|pt: TokenId| #[trigger]
        s.pts.contains_key(pt) ==> {
            &&& !s.tokens.contains_key(pt)
            &&& s.pts[pt] == pt_tok(
                net,
                s.tokens[s.pts[pt].parent->0].data,
                s.pts[pt].parent->0,
            )
            &&& s.unblocked.contains_key(s.pts[pt].parent->0)
            &&& s.unblocked[s.pts[pt].parent->0] == pt
        }
    &&& forall|p: TokenId| #[trigger]
        s.unblocked.contains_key(p) ==> {
            &&& s.tokens.contains_key(p)
            &&& s.tokens[p].owner == net.n
            &&& s.pts.contains_key(s.unblocked[p])
            &&& s.pts[s.unblocked[p]].parent == Some(p)
            &&& !s.blocked.contains_key(p)
            &&& !free.contains(p)
            &&& no_blocker(net, s.wm, s.tokens[p].data)
        }
    &&& forall|p: TokenId| #[trigger]
        s.blocked.contains_key(p) ==> {
            &&& s.tokens.contains_key(p)
            &&& s.tokens[p].owner == net.n
            &&& !free.contains(p)
            &&& exact_blockers(net, s.wm, s.tokens[p].data, s.blocked[p])
        }
    &&& forall|p: TokenId| #[trigger]
        free.contains(p) ==> s.tokens.contains_key(p) && s.tokens[p].owner == net.n
    &&& net.neg ==> forall|p: TokenId| #[trigger]
        s.tokens.contains_key(p) && s.tokens[p].owner == net.n ==> s.blocked.contains_key(p)
            || s.unblocked.contains_key(p) || free.contains(p)
}

pub open spec fn inv_neg<V>(net: Net<V>, s: St<V>) -> bool {
    inv_neg_except(net, s, Set::<TokenId>::empty())
}

pub open spec fn inv_core<V>(net: Net<V>, s: St<V>) -> bool {
    &&& inv_pos(net, s)
    &&& inv_neg(net, s)
}

pub open spec fn complete_node<V>(
    net: Net<V>,
    wm: Map<FactId, V>,
    toks: Map<TokenId, Tok<V>>,
    u: TokenId,
) -> bool {
    toks[u].owner < net.n ==> forall|g: FactId|
        #![trigger has_child(toks, u, g)]
        jmatch(net, wm, toks[u].owner + 1, toks[u].data, g) ==> has_child(toks, u, g)
}

pub open spec fn inv_complete<V>(net: Net<V>, s: St<V>) -> bool {
    forall|u: TokenId| #[trigger] s.tokens.contains_key(u) ==> complete_node(net, s.wm, s.tokens, u)
}

pub open spec fn inv<V>(net: Net<V>, s: St<V>) -> bool {
    inv_core(net, s) && inv_complete(net, s)
}

pub open spec fn tok_ext<V>(a: Map<TokenId, Tok<V>>, b: Map<TokenId, Tok<V>>) -> bool {
    forall|t: TokenId| #[trigger] a.contains_key(t) ==> b.contains_key(t) && b[t] == a[t]
}

pub open spec fn extends<V>(s: St<V>, s2: St<V>) -> bool {
    &&& s2.wm == s.wm
    &&& s2.amem == s.amem
    &&& s2.root == s.root
    &&& tok_ext(s.tokens, s2.tokens)
}

pub open spec fn grows<V>(net: Net<V>, s: St<V>, s2: St<V>) -> bool {
    &&& inv_core(net, s2)
    &&& extends(s, s2)
    &&& forall|u: TokenId| #[trigger]
        s2.tokens.contains_key(u) && !s.tokens.contains_key(u) ==> complete_node(
            net,
            s2.wm,
            s2.tokens,
            u,
        )
}

pub open spec fn no_children<V>(s: St<V>, t: TokenId) -> bool {
    forall|c: TokenId|
        #![trigger s.tokens[c].parent]
        s.tokens.contains_key(c) ==> s.tokens[c].parent != Some(t)
}

// ---------------------------------------------------------------------------
// Monotonicity
// ---------------------------------------------------------------------------
pub proof fn lemma_has_child_mono<V>(s: St<V>, s2: St<V>)
    requires
        tok_ext(s.tokens, s2.tokens),
    ensures
        forall|p: TokenId, g: FactId| #[trigger] has_child(s.tokens, p, g) ==> has_child(s2.tokens, p, g),
{
    assert forall|p: TokenId, g: FactId| #[trigger] has_child(s.tokens, p, g) implies has_child(
        s2.tokens,
        p,
        g,
    ) by {
        let c = choose|c: TokenId| #[trigger] is_child(s.tokens, c, p, g);
        assert(is_child(s2.tokens, c, p, g));
    }
}

pub proof fn lemma_complete_mono<V>(net: Net<V>, s: St<V>, s2: St<V>, u: TokenId)
    requires
        extends(s, s2),
        s.tokens.contains_key(u),
        complete_node(net, s.wm, s.tokens, u),
    ensures
        complete_node(net, s2.wm, s2.tokens, u),
{
    lemma_has_child_mono(s, s2);
    if s2.tokens[u].owner < net.n {
        assert forall|g: FactId| jmatch(net, s2.wm, s2.tokens[u].owner + 1, s2.tokens[u].data, g) implies has_child(
            s2.tokens,
            u,
            g,
        ) by {
            assert(jmatch(net, s.wm, s.tokens[u].owner + 1, s.tokens[u].data, g));
            assert(has_child(s.tokens, u, g));
        }
    }
}

pub proof fn lemma_grows_trans<V>(net: Net<V>, s: St<V>, s1: St<V>, s2: St<V>)
    requires
        grows(net, s, s1),
        grows(net, s1, s2),
    ensures
        grows(net, s, s2),
{
    assert forall|u: TokenId| #[trigger]
        s2.tokens.contains_key(u) && !s.tokens.contains_key(u) implies complete_node(
        net,
        s2.wm,
        s2.tokens,
        u,
    ) by {
        if s1.tokens.contains_key(u) {
            lemma_complete_mono(net, s1, s2, u);
        }
    }
}

pub proof fn lemma_grows_refl<V>(net: Net<V>, s: St<V>)
    requires
        inv_core(net, s),
    ensures
        grows(net, s, s),
{
}

// ---------------------------------------------------------------------------
// Left activation (mutually recursive with join_fact / emit)
// ---------------------------------------------------------------------------
pub proof fn lemma_join_fact<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    p: TokenId,
    g: FactId,
)
    requires
        net_wf(net),
        sched_ok(sc),
        inv_core(net, s),
        1 <= k <= net.n,
        s.tokens.contains_key(p),
        s.tokens[p].owner + 1 == k,
        s.amem[(net.alpha_of)(k)].contains(g),
        !has_child(s.tokens, p, g),
    ensures
        grows(net, s, join_fact(net, sc, s, k, p, g)),
        jmatch(net, s.wm, k, s.tokens[p].data, g) ==> has_child(join_fact(net, sc, s, k, p, g).tokens, p, g),
        forall|q: TokenId, h: FactId|
            s.tokens.contains_key(q) && #[trigger] has_child(join_fact(net, sc, s, k, p, g).tokens, q, h)
                ==> has_child(s.tokens, q, h) || (q == p && h == g),
    decreases net.n - k, 3nat, 0nat,
{
    if !(net.test)(k, s.tokens[p].data, s.wm[g]) {
        lemma_grows_refl(net, s);
    } else {
        lemma_emit(net, sc, s, k, p, g);
    }
}

pub proof fn lemma_emit<V>(net: Net<V>, sc: Sched, s: St<V>, k: nat, p: TokenId, g: FactId)
    requires
        net_wf(net),
        sched_ok(sc),
        inv_core(net, s),
        1 <= k <= net.n,
        s.tokens.contains_key(p),
        s.tokens[p].owner + 1 == k,
        s.amem[(net.alpha_of)(k)].contains(g),
        !has_child(s.tokens, p, g),
        (net.test)(k, s.tokens[p].data, s.wm[g]),
    ensures
        grows(net, s, emit(net, sc, s, k, p, g)),
        has_child(emit(net, sc, s, k, p, g).tokens, p, g),
        forall|q: TokenId, h: FactId|
            s.tokens.contains_key(q) && #[trigger] has_child(emit(net, sc, s, k, p, g).tokens, q, h)
                ==> has_child(s.tokens, q, h) || (q == p && h == g),
    decreases net.n - k, 2nat, 0nat,
{
    let t = (sc.fresh)(s.clock, s.tokens.dom() + s.pts.dom());
    let tok = Tok { fact: Some(g), data: s.tokens[p].data.push(s.wm[g]), parent: Some(p), owner: k };
    let s1 = St {
        tokens: s.tokens.insert(t, tok),
        mem: s.mem.insert(k, s.mem[k].insert(t)),
        clock: s.clock + 1,
        ..s
    };
    assert(!(s.tokens.dom() + s.pts.dom()).contains(t));
    assert(!s.tokens.contains_key(t));
    assert(!s.pts.contains_key(t));
    assert(net.alphas.contains((net.alpha_of)(k)));
    let free1 = if k == net.n && net.neg {
        Set::<TokenId>::empty().insert(t)
    } else {
        Set::<TokenId>::empty()
    };
    assert(inv_neg_except(net, s1, free1)) by {
        assert forall|pt: TokenId| #[trigger] s1.pts.contains_key(pt) implies {
            &&& !s1.tokens.contains_key(pt)
            &&& s1.pts[pt] == pt_tok(
                net,
                s1.tokens[s1.pts[pt].parent->0].data,
                s1.pts[pt].parent->0,
            )
            &&& s1.unblocked.contains_key(s1.pts[pt].parent->0)
            &&& s1.unblocked[s1.pts[pt].parent->0] == pt
        } by {
            assert(s.tokens.contains_key(s.pts[pt].parent->0));
        }
        assert forall|q: TokenId| #[trigger] s1.unblocked.contains_key(q) implies {
            &&& s1.tokens.contains_key(q)
            &&& s1.tokens[q].owner == net.n
            &&& s1.pts.contains_key(s1.unblocked[q])
            &&& s1.pts[s1.unblocked[q]].parent == Some(q)
            &&& !s1.blocked.contains_key(q)
            &&& !free1.contains(q)
            &&& no_blocker(net, s1.wm, s1.tokens[q].data)
        } by {
            assert(s.tokens.contains_key(q));
        }
        assert forall|q: TokenId| #[trigger] s1.blocked.contains_key(q) implies {
            &&& s1.tokens.contains_key(q)
            &&& s1.tokens[q].owner == net.n
            &&& !free1.contains(q)
            &&& exact_blockers(net, s1.wm, s1.tokens[q].data, s1.blocked[q])
        } by {
            assert(s.tokens.contains_key(q));
        }
    }
    // s1 satisfies the core invariant
    assert(inv_struct(net, s1)) by {
        assert forall|k2: nat, t2: TokenId|
            k2 <= net.n && #[trigger] s1.mem[k2].contains(t2) implies s1.tokens.contains_key(t2)
            && s1.tokens[t2].owner == k2 by {
            if k2 != k {
                assert(s.mem[k2].contains(t2));
            } else if t2 != t {
                assert(s.mem[k].contains(t2));
            }
        }
    }
    assert(inv_sound(net, s1));
    assert(inv_unique(s1)) by {
        assert forall|c1: TokenId, c2: TokenId, q: TokenId, h: FactId|
            #[trigger] is_child(s1.tokens, c1, q, h) && #[trigger] is_child(s1.tokens, c2, q, h) implies c1
            == c2 by {
            if c1 == t && c2 != t {
                assert(is_child(s.tokens, c2, p, g));
            } else if c2 == t && c1 != t {
                assert(is_child(s.tokens, c1, p, g));
            } else if c1 != t && c2 != t {
                assert(is_child(s.tokens, c1, q, h));
                assert(is_child(s.tokens, c2, q, h));
            }
        }
    }
    assert(inv_alpha(net, s1));
    assert(extends(s, s1));
    assert(is_child(s1.tokens, t, p, g));
    assert(has_child(s1.tokens, p, g));
    assert forall|q: TokenId, h: FactId|
        s.tokens.contains_key(q) && #[trigger] has_child(s1.tokens, q, h) implies has_child(s.tokens, q, h) || (q
        == p && h == g) by {
        let c = choose|c: TokenId| #[trigger] is_child(s1.tokens, c, q, h);
        if c != t {
            assert(is_child(s.tokens, c, q, h));
        }
    }
    if k < net.n {
        assert(no_children(s1, t));
        lemma_left_activate(net, sc, s1, k + 1, t);
        let s3 = left_activate(net, sc, s1, k + 1, t);
        assert(s3 == emit(net, sc, s, k, p, g));
        lemma_has_child_mono(s1, s3);
        assert forall|u: TokenId| #[trigger]
            s3.tokens.contains_key(u) && !s.tokens.contains_key(u) implies complete_node(
            net,
            s3.wm,
            s3.tokens,
            u,
        ) by {
            if s1.tokens.contains_key(u) {
                assert(u == t);
            }
        }
        assert forall|q: TokenId, h: FactId|
            s.tokens.contains_key(q) && #[trigger] has_child(s3.tokens, q, h) implies has_child(s.tokens, q, h)
            || (q == p && h == g) by {
            assert(s1.tokens.contains_key(q));
            assert(has_child(s1.tokens, q, h) || q == t);
        }
    } else if net.neg {
        lemma_neg_left(net, sc, s1, t);
        let s3 = neg_left(net, sc, s1, t);
        assert(s3 == emit(net, sc, s, k, p, g));
        assert(s3.tokens == s1.tokens);
        assert forall|u: TokenId| #[trigger]
            s3.tokens.contains_key(u) && !s.tokens.contains_key(u) implies complete_node(
            net,
            s3.wm,
            s3.tokens,
            u,
        ) by {
            assert(u == t);
        }
    } else {
        assert(s1 == emit(net, sc, s, k, p, g));
        assert forall|u: TokenId| #[trigger]
            s1.tokens.contains_key(u) && !s.tokens.contains_key(u) implies complete_node(
            net,
            s1.wm,
            s1.tokens,
            u,
        ) by {
            assert(u == t);
        }
    }
}

pub proof fn lemma_neg_left<V>(net: Net<V>, sc: Sched, s: St<V>, t: TokenId)
    requires
        net_wf(net),
        sched_ok(sc),
        net.neg,
        inv_pos(net, s),
        inv_neg_except(net, s, Set::<TokenId>::empty().insert(t)),
        s.tokens.contains_key(t),
        s.tokens[t].owner == net.n,
    ensures
        ({
            let s2 = neg_left(net, sc, s, t);
            &&& inv_core(net, s2)
            &&& s2.tokens == s.tokens
            &&& s2.wm == s.wm
            &&& s2.amem == s.amem
            &&& s2.root == s.root
            &&& forall|k: nat| k <= net.n ==> #[trigger] s2.mem[k] == s.mem[k]
        }),
{
    let d = s.tokens[t].data;
    let a = net.neg_alpha;
    let bl = s.amem[a].filter(|g: FactId| s.wm.contains_key(g) && (net.neg_test)(d, s.wm[g]));
    assert(s.amem.contains_key(a));
    let s2 = neg_left(net, sc, s, t);
    assert(!s.blocked.contains_key(t));
    assert(!s.unblocked.contains_key(t));
    assert forall|g: FactId| #[trigger] bl.contains(g) <==> nmatch(net, s.wm, d, g) by {
        if nmatch(net, s.wm, d, g) {
            assert(s.amem[a].contains(g));
        }
    }
    if bl == Set::<FactId>::empty() {
        let pt = (sc.fresh)(s.clock, s.tokens.dom() + s.pts.dom());
        assert(!(s.tokens.dom() + s.pts.dom()).contains(pt));
        assert(no_blocker(net, s.wm, d)) by {
            assert forall|g: FactId| !#[trigger] nmatch(net, s.wm, d, g) by {
                if nmatch(net, s.wm, d, g) {
                    assert(bl.contains(g));
                }
            }
        }
        assert(inv_neg(net, s2)) by {
            assert forall|pt2: TokenId| #[trigger] s2.pts.contains_key(pt2) implies {
                &&& !s2.tokens.contains_key(pt2)
                &&& s2.pts[pt2] == pt_tok(
                    net,
                    s2.tokens[s2.pts[pt2].parent->0].data,
                    s2.pts[pt2].parent->0,
                )
                &&& s2.unblocked.contains_key(s2.pts[pt2].parent->0)
                &&& s2.unblocked[s2.pts[pt2].parent->0] == pt2
            } by {
                if pt2 != pt {
                    assert(s.pts.contains_key(pt2));
                    assert(s.pts[pt2].parent->0 != t);
                }
            }
            assert forall|q: TokenId| #[trigger] s2.unblocked.contains_key(q) implies {
                &&& s2.tokens.contains_key(q)
                &&& s2.tokens[q].owner == net.n
                &&& s2.pts.contains_key(s2.unblocked[q])
                &&& s2.pts[s2.unblocked[q]].parent == Some(q)
                &&& !s2.blocked.contains_key(q)
                &&& !Set::<TokenId>::empty().contains(q)
                &&& no_blocker(net, s2.wm, s2.tokens[q].data)
            } by {
                if q != t {
                    assert(s.unblocked.contains_key(q));
                }
            }
            assert forall|q: TokenId| #[trigger] s2.blocked.contains_key(q) implies {
                &&& s2.tokens.contains_key(q)
                &&& s2.tokens[q].owner == net.n
                &&& !Set::<TokenId>::empty().contains(q)
                &&& exact_blockers(net, s2.wm, s2.tokens[q].data, s2.blocked[q])
            } by {
                assert(q != t);
            }
            assert forall|q: TokenId| #[trigger]
                s2.tokens.contains_key(q) && s2.tokens[q].owner == net.n implies s2.blocked.contains_key(
                q,
            ) || s2.unblocked.contains_key(q) || Set::<TokenId>::empty().contains(q) by {
                if q != t {
                    assert(s.blocked.contains_key(q) || s.unblocked.contains_key(q) || Set::<
                        TokenId,
                    >::empty().insert(t).contains(q));
                }
            }
        }
    } else {
        assert(exists|g: FactId| #[trigger] bl.contains(g)) by {
            if !exists|g: FactId| #[trigger] bl.contains(g) {
                assert(bl =~= Set::<FactId>::empty());
            }
        }
        assert(exact_blockers(net, s.wm, d, bl));
        assert(inv_neg(net, s2)) by {
            assert forall|q: TokenId| #[trigger] s2.blocked.contains_key(q) implies {
                &&& s2.tokens.contains_key(q)
                &&& s2.tokens[q].owner == net.n
                &&& !Set::<TokenId>::empty().contains(q)
                &&& exact_blockers(net, s2.wm, s2.tokens[q].data, s2.blocked[q])
            } by {
                if q != t {
                    assert(s.blocked.contains_key(q));
                }
            }
            assert forall|q: TokenId| #[trigger]
                s2.tokens.contains_key(q) && s2.tokens[q].owner == net.n implies s2.blocked.contains_key(
                q,
            ) || s2.unblocked.contains_key(q) || Set::<TokenId>::empty().contains(q) by {
                if q != t {
                    assert(s.blocked.contains_key(q) || s.unblocked.contains_key(q) || Set::<
                        TokenId,
                    >::empty().insert(t).contains(q));
                }
            }
        }
    }
    assert(inv_pos(net, s2)) by {
        assert(inv_struct(net, s2));
    }
}

pub proof fn lemma_left_activate<V>(net: Net<V>, sc: Sched, s: St<V>, k: nat, t: TokenId)
    requires
        net_wf(net),
        sched_ok(sc),
        inv_core(net, s),
        1 <= k <= net.n,
        s.tokens.contains_key(t),
        s.tokens[t].owner + 1 == k,
        no_children(s, t),
    ensures
        grows(net, s, left_activate(net, sc, s, k, t)),
        complete_node(net, left_activate(net, sc, s, k, t).wm, left_activate(net, sc, s, k, t).tokens, t),
        forall|q: TokenId, h: FactId|
            s.tokens.contains_key(q) && #[trigger] has_child(left_activate(net, sc, s, k, t).tokens, q, h)
                ==> has_child(s.tokens, q, h) || q == t,
    decreases net.n - k, 5nat, 0nat,
{
    let a = (net.alpha_of)(k);
    let fs = (sc.ord)(s.clock, s.amem[a]);
    let s0 = St { clock: s.clock + 1, ..s };
    assert(s0.tokens == s.tokens && s0.mem == s.mem && s0.wm == s.wm && s0.amem == s.amem
        && s0.root == s.root);
    assert(inv_core(net, s0));
    assert(net.alphas.contains(a));
    assert forall|g: FactId| #[trigger] fs.contains(g) implies !has_child(s0.tokens, t, g) by {
        if has_child(s0.tokens, t, g) {
            let c = choose|c: TokenId| #[trigger] is_child(s0.tokens, c, t, g);
            assert(s.tokens.contains_key(c));
        }
    }
    lemma_left_loop(net, sc, s0, k, t, fs);
    let s2 = left_loop(net, sc, s0, k, t, fs);
    assert(s2 == left_activate(net, sc, s, k, t));
    assert forall|g: FactId|
        #![trigger has_child(s2.tokens, t, g)]
        jmatch(net, s2.wm, s2.tokens[t].owner + 1, s2.tokens[t].data, g) implies has_child(s2.tokens, t, g) by {
        assert(s.amem[a].contains(g));
        assert(fs.contains(g));
    }
}

pub proof fn lemma_left_loop<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    t: TokenId,
    fs: Seq<FactId>,
)
    requires
        net_wf(net),
        sched_ok(sc),
        inv_core(net, s),
        1 <= k <= net.n,
        s.tokens.contains_key(t),
        s.tokens[t].owner + 1 == k,
        fs.no_duplicates(),
        forall|g: FactId| #[trigger] fs.contains(g) ==> s.amem[(net.alpha_of)(k)].contains(g),
        forall|g: FactId| #[trigger] fs.contains(g) ==> !has_child(s.tokens, t, g),
    ensures
        grows(net, s, left_loop(net, sc, s, k, t, fs)),
        forall|g: FactId|
            #![trigger fs.contains(g)]
            fs.contains(g) && jmatch(net, s.wm, k, s.tokens[t].data, g) ==> has_child(
                left_loop(net, sc, s, k, t, fs).tokens,
                t,
                g,
            ),
        forall|q: TokenId, h: FactId|
            s.tokens.contains_key(q) && #[trigger] has_child(left_loop(net, sc, s, k, t, fs).tokens, q, h)
                ==> has_child(s.tokens, q, h) || (q == t && fs.contains(h)),
    decreases net.n - k, 4nat, fs.len(),
{
    if fs.len() == 0 {
        lemma_grows_refl(net, s);
    } else {
        let g0 = fs[0];
        let rest = fs.drop_first();
        assert(fs.contains(g0));
        let s1 = if s.wm.contains_key(g0) {
            join_fact(net, sc, s, k, t, g0)
        } else {
            s
        };
        assert(s.amem[(net.alpha_of)(k)].contains(g0));
        assert(s.wm.contains_key(g0));
        lemma_join_fact(net, sc, s, k, t, g0);
        assert forall|g: FactId| #[trigger] rest.contains(g) implies s1.amem[(
        net.alpha_of)(k)].contains(g) && !has_child(s1.tokens, t, g) by {
            let i = choose|i: int| 0 <= i < rest.len() && rest[i] == g;
            assert(fs[i + 1] == g);
            assert(fs.contains(g));
            assert(g != g0);
        }
        assert(rest.no_duplicates()) by {
            assert forall|i: int, j: int|
                0 <= i < rest.len() && 0 <= j < rest.len() && i != j implies rest[i] != rest[j] by {
                assert(fs[i + 1] != fs[j + 1]);
            }
        }
        lemma_left_loop(net, sc, s1, k, t, rest);
        let s2 = left_loop(net, sc, s1, k, t, rest);
        assert(s2 == left_loop(net, sc, s, k, t, fs));
        lemma_grows_trans(net, s, s1, s2);
        lemma_has_child_mono(s1, s2);
        assert forall|g: FactId|
            #![trigger fs.contains(g)]
            fs.contains(g) && jmatch(net, s.wm, k, s.tokens[t].data, g) implies has_child(s2.tokens, t, g) by {
            if g != g0 {
                let i = choose|i: int| 0 <= i < fs.len() && fs[i] == g;
                assert(rest[i - 1] == g);
                assert(rest.contains(g));
                assert(jmatch(net, s1.wm, k, s1.tokens[t].data, g));
            }
        }
        assert forall|q: TokenId, h: FactId|
            s.tokens.contains_key(q) && #[trigger] has_child(s2.tokens, q, h) implies has_child(s.tokens, q, h)
            || (q == t && fs.contains(h)) by {
            assert(s1.tokens.contains_key(q));
            if has_child(s1.tokens, q, h) {
            } else {
                assert(q == t && rest.contains(h));
                let i = choose|i: int| 0 <= i < rest.len() && rest[i] == h;
                assert(fs[i + 1] == h);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Right activation and assertion
// ---------------------------------------------------------------------------
pub proof fn lemma_right_loop<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    ps: Seq<TokenId>,
    f: FactId,
)
    requires
        net_wf(net),
        sched_ok(sc),
        inv_core(net, s),
        1 <= k <= net.n,
        ps.no_duplicates(),
        s.amem[(net.alpha_of)(k)].contains(f),
        forall|p: TokenId| #[trigger]
            ps.contains(p) ==> s.tokens.contains_key(p) && s.tokens[p].owner + 1 == k
                && !has_child(s.tokens, p, f),
    ensures
        grows(net, s, right_loop(net, sc, s, k, ps, f)),
        forall|p: TokenId|
            #![trigger ps.contains(p)]
            ps.contains(p) && jmatch(net, s.wm, k, s.tokens[p].data, f) ==> has_child(
                right_loop(net, sc, s, k, ps, f).tokens,
                p,
                f,
            ),
        forall|q: TokenId, h: FactId|
            s.tokens.contains_key(q) && #[trigger] has_child(
                right_loop(net, sc, s, k, ps, f).tokens,
                q,
                h,
            ) ==> has_child(s.tokens, q, h) || (h == f && ps.contains(q)),
    decreases ps.len(),
{
    if ps.len() == 0 {
        lemma_grows_refl(net, s);
    } else {
        let p0 = ps[0];
        let rest = ps.drop_first();
        assert(ps.contains(p0));
        lemma_join_fact(net, sc, s, k, p0, f);
        let s1 = join_fact(net, sc, s, k, p0, f);
        assert forall|p: TokenId| #[trigger] rest.contains(p) implies s1.tokens.contains_key(p)
            && s1.tokens[p].owner + 1 == k && !has_child(s1.tokens, p, f) by {
            let i = choose|i: int| 0 <= i < rest.len() && rest[i] == p;
            assert(ps[i + 1] == p);
            assert(ps.contains(p));
            assert(p != p0);
        }
        assert(rest.no_duplicates()) by {
            assert forall|i: int, j: int|
                0 <= i < rest.len() && 0 <= j < rest.len() && i != j implies rest[i] != rest[j] by {
                assert(ps[i + 1] != ps[j + 1]);
            }
        }
        lemma_right_loop(net, sc, s1, k, rest, f);
        let s2 = right_loop(net, sc, s1, k, rest, f);
        assert(s2 == right_loop(net, sc, s, k, ps, f));
        lemma_grows_trans(net, s, s1, s2);
        lemma_has_child_mono(s1, s2);
        assert forall|p: TokenId|
            #![trigger ps.contains(p)]
            ps.contains(p) && jmatch(net, s.wm, k, s.tokens[p].data, f) implies has_child(
            s2.tokens,
            p,
            f,
        ) by {
            if p != p0 {
                let i = choose|i: int| 0 <= i < ps.len() && ps[i] == p;
                assert(rest[i - 1] == p);
                assert(rest.contains(p));
            }
        }
        assert forall|q: TokenId, h: FactId|
            s.tokens.contains_key(q) && #[trigger] has_child(s2.tokens, q, h) implies has_child(
            s.tokens,
            q,
            h,
        ) || (h == f && ps.contains(q)) by {
            assert(s1.tokens.contains_key(q));
            if has_child(s1.tokens, q, h) {
            } else {
                assert(h == f && rest.contains(q));
                let i = choose|i: int| 0 <= i < rest.len() && rest[i] == q;
                assert(ps[i + 1] == q);
            }
        }
    }
}

/// `net` as it matches while the pattern nodes in `w` have not seen fact `f`:
/// what `hide_unmatched` hides from them is not in their alpha memories.
pub open spec fn waiting<V>(net: Net<V>, f: FactId, w: Set<nat>) -> Net<V> {
    Net {
        alpha: |a: nat, g: FactId, v: V| (net.alpha)(a, g, v) && !(g == f && w.contains(a)),
        ..net
    }
}

/// The nets differ at most in their alpha tests.
pub open spec fn same_chain<V>(net: Net<V>, net2: Net<V>) -> bool {
    net2 == (Net { alpha: net2.alpha, ..net })
}

// Propagation reads the alpha memories, never the tests in front of them.
pub proof fn lemma_same_join_fact<V>(
    net: Net<V>,
    net2: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    p: TokenId,
    g: FactId,
)
    requires
        same_chain(net, net2),
    ensures
        join_fact(net2, sc, s, k, p, g) == join_fact(net, sc, s, k, p, g),
    decreases net.n - k, 3nat, 0nat,
{
    if 1 <= k <= net.n && s.tokens.contains_key(p) && (net.test)(k, s.tokens[p].data, s.wm[g]) {
        lemma_same_emit(net, net2, sc, s, k, p, g);
    }
}

pub proof fn lemma_same_emit<V>(
    net: Net<V>,
    net2: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    p: TokenId,
    g: FactId,
)
    requires
        same_chain(net, net2),
    ensures
        emit(net2, sc, s, k, p, g) == emit(net, sc, s, k, p, g),
    decreases net.n - k, 2nat, 0nat,
{
    if 1 <= k < net.n {
        let t = (sc.fresh)(s.clock, s.tokens.dom() + s.pts.dom());
        let tok = Tok {
            fact: Some(g),
            data: s.tokens[p].data.push(s.wm[g]),
            parent: Some(p),
            owner: k,
        };
        let s1 = St {
            tokens: s.tokens.insert(t, tok),
            mem: s.mem.insert(k, s.mem[k].insert(t)),
            clock: s.clock + 1,
            ..s
        };
        lemma_same_left_activate(net, net2, sc, s1, k + 1, t);
    }
}

pub proof fn lemma_same_left_activate<V>(
    net: Net<V>,
    net2: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    t: TokenId,
)
    requires
        same_chain(net, net2),
    ensures
        left_activate(net2, sc, s, k, t) == left_activate(net, sc, s, k, t),
    decreases net.n - k, 5nat, 0nat,
{
    if 1 <= k <= net.n && s.tokens.contains_key(t) {
        let fs = (sc.ord)(s.clock, s.amem[(net.alpha_of)(k)]);
        lemma_same_left_loop(net, net2, sc, St { clock: s.clock + 1, ..s }, k, t, fs);
    }
}

pub proof fn lemma_same_left_loop<V>(
    net: Net<V>,
    net2: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    t: TokenId,
    fs: Seq<FactId>,
)
    requires
        same_chain(net, net2),
    ensures
        left_loop(net2, sc, s, k, t, fs) == left_loop(net, sc, s, k, t, fs),
    decreases net.n - k, 4nat, fs.len(),
{
    if 1 <= k <= net.n && fs.len() > 0 {
        lemma_same_join_fact(net, net2, sc, s, k, t, fs[0]);
        let s1 = if s.wm.contains_key(fs[0]) {
            join_fact(net, sc, s, k, t, fs[0])
        } else {
            s
        };
        lemma_same_left_loop(net, net2, sc, s1, k, t, fs.drop_first());
    }
}

pub proof fn lemma_same_right_loop<V>(
    net: Net<V>,
    net2: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    ps: Seq<TokenId>,
    f: FactId,
)
    requires
        same_chain(net, net2),
    ensures
        right_loop(net2, sc, s, k, ps, f) == right_loop(net, sc, s, k, ps, f),
    decreases ps.len(),
{
    if ps.len() > 0 {
        lemma_same_join_fact(net, net2, sc, s, k, ps[0], f);
        let s1 = join_fact(net, sc, s, k, ps[0], f);
        lemma_same_right_loop(net, net2, sc, s1, k, ps.drop_first(), f);
    }
}

pub proof fn lemma_same_enter_joins<V>(
    net: Net<V>,
    net2: Net<V>,
    sc: Sched,
    s: St<V>,
    k: nat,
    a: nat,
    f: FactId,
)
    requires
        same_chain(net, net2),
    ensures
        enter_joins(net2, sc, s, k, a, f) == enter_joins(net, sc, s, k, a, f),
    decreases k,
{
    if k > 0 {
        let s1 = if (net.alpha_of)(k) == a {
            let ps = (sc.ord)(s.clock, s.mem[(k - 1) as nat]);
            let s0 = St { clock: s.clock + 1, ..s };
            lemma_same_right_loop(net, net2, sc, s0, k, ps, f);
            right_loop(net, sc, s0, k, ps, f)
        } else {
            s
        };
        lemma_same_enter_joins(net, net2, sc, s1, (k - 1) as nat, a, f);
    }
}

/// The right activations of join `k` create tokens at levels `k` and up only:
/// the first new token on a chain is a child of one of the offered parents.
pub proof fn lemma_new_levels<V>(
    net: Net<V>,
    s: St<V>,
    s2: St<V>,
    k: nat,
    ps: Seq<TokenId>,
    f: FactId,
    u: TokenId,
)
    requires
        inv_core(net, s),
        grows(net, s, s2),
        forall|p: TokenId| #[trigger] ps.contains(p) ==> s.tokens[p].owner + 1 == k,
        forall|q: TokenId, h: FactId|
            s.tokens.contains_key(q) && #[trigger] has_child(s2.tokens, q, h) ==> has_child(
                s.tokens,
                q,
                h,
            ) || (h == f && ps.contains(q)),
        s2.tokens.contains_key(u),
        !s.tokens.contains_key(u),
    ensures
        s2.tokens[u].owner >= k,
    decreases s2.tokens[u].owner,
{
    assert(s2.tokens[u].owner > 0);
    let p = s2.tokens[u].parent->0;
    let h = s2.tokens[u].fact->0;
    assert(s2.tokens.contains_key(p) && s2.tokens[p].owner + 1 == s2.tokens[u].owner);
    assert(is_child(s2.tokens, u, p, h));
    if s.tokens.contains_key(p) {
        assert(has_child(s2.tokens, p, h));
        if has_child(s.tokens, p, h) {
            let c = choose|c: TokenId| #[trigger] is_child(s.tokens, c, p, h);
            assert(s2.tokens.contains_key(c) && s2.tokens[c] == s.tokens[c]);
            assert(is_child(s2.tokens, c, p, h));
            assert(c == u);
        }
    } else {
        lemma_new_levels(net, s, s2, k, ps, f, p);
    }
}

/// The joins of pattern node `a` from level `k` down combine `f` with every
/// token above them, once: no such pair exists yet, and a deeper join never
/// adds a token above a join that is still to come.
pub proof fn lemma_enter_joins<V>(net: Net<V>, sc: Sched, s: St<V>, k: nat, a: nat, f: FactId)
    requires
        net_wf(net),
        sched_ok(sc),
        inv_core(net, s),
        k <= net.n,
        s.amem[a].contains(f),
        forall|p: TokenId| #[trigger]
            s.tokens.contains_key(p) && s.tokens[p].owner < k && (net.alpha_of)(
                s.tokens[p].owner + 1,
            ) == a ==> !has_child(s.tokens, p, f),
    ensures
        grows(net, s, enter_joins(net, sc, s, k, a, f)),
        forall|p: TokenId| #[trigger]
            s.tokens.contains_key(p) && s.tokens[p].owner < k && (net.alpha_of)(
                s.tokens[p].owner + 1,
            ) == a && jmatch(net, s.wm, s.tokens[p].owner + 1, s.tokens[p].data, f) ==> has_child(
                enter_joins(net, sc, s, k, a, f).tokens,
                p,
                f,
            ),
    decreases k,
{
    let s2 = enter_joins(net, sc, s, k, a, f);
    if k == 0 {
        lemma_grows_refl(net, s);
    } else if (net.alpha_of)(k) == a {
        let j = (k - 1) as nat;
        let ps = (sc.ord)(s.clock, s.mem[j]);
        let s0 = St { clock: s.clock + 1, ..s };
        assert(s0.tokens == s.tokens && s0.mem == s.mem && s0.wm == s.wm && s0.amem == s.amem);
        assert(inv_core(net, s0));
        assert forall|p: TokenId| #[trigger] ps.contains(p) implies s0.tokens.contains_key(p)
            && s0.tokens[p].owner + 1 == k && !has_child(s0.tokens, p, f) by {
            assert(s.mem[j].contains(p));
            assert(s.tokens.contains_key(p));
        }
        lemma_right_loop(net, sc, s0, k, ps, f);
        let s1 = right_loop(net, sc, s0, k, ps, f);
        assert forall|p: TokenId| #[trigger]
            s1.tokens.contains_key(p) && s1.tokens[p].owner < j && (net.alpha_of)(
                s1.tokens[p].owner + 1,
            ) == a implies !has_child(s1.tokens, p, f) by {
            if !s0.tokens.contains_key(p) {
                lemma_new_levels(net, s0, s1, k, ps, f, p);
            } else {
                assert(s1.tokens[p] == s.tokens[p]);
                assert(!has_child(s0.tokens, p, f));
                if ps.contains(p) {
                    assert(s0.tokens[p].owner + 1 == k);
                }
            }
        }
        lemma_enter_joins(net, sc, s1, j, a, f);
        assert(s2 == enter_joins(net, sc, s1, j, a, f));
        assert(grows(net, s, s1));
        lemma_grows_trans(net, s, s1, s2);
        lemma_has_child_mono(s1, s2);
        assert forall|p: TokenId| #[trigger]
            s.tokens.contains_key(p) && s.tokens[p].owner < k && (net.alpha_of)(
                s.tokens[p].owner + 1,
            ) == a && jmatch(
                net,
                s.wm,
                s.tokens[p].owner + 1,
                s.tokens[p].data,
                f,
            ) implies has_child(s2.tokens, p, f) by {
            assert(s1.tokens.contains_key(p) && s1.tokens[p] == s.tokens[p]);
            if s.tokens[p].owner == j {
                assert(s.mem[j].contains(p));
                assert(ps.contains(p));
                assert(has_child(s1.tokens, p, f));
            }
        }
    } else {
        lemma_enter_joins(net, sc, s, (k - 1) as nat, a, f);
    }
}

/// The negative node is not entered from a pattern node that starts to see
/// `f`: its memory stays exact.
pub proof fn lemma_neg_skip<V>(n0: Net<V>, net: Net<V>, s: St<V>, s1: St<V>)
    requires
        same_chain(n0, net),
        inv_core(n0, s),
        s1 == (St { wm: s1.wm, amem: s1.amem, clock: s1.clock, ..s }),
        inv_pos(net, s1),
        net.neg ==> forall|d: Seq<V>, g: FactId| #[trigger]
            nmatch(net, s1.wm, d, g) <==> nmatch(n0, s.wm, d, g),
    ensures
        inv_core(net, s1),
{
    if net.neg {
        assert forall|q: TokenId| #[trigger] s1.unblocked.contains_key(q) implies {
            &&& s1.tokens.contains_key(q)
            &&& s1.tokens[q].owner == net.n
            &&& s1.pts.contains_key(s1.unblocked[q])
            &&& s1.pts[s1.unblocked[q]].parent == Some(q)
            &&& !s1.blocked.contains_key(q)
            &&& !Set::<TokenId>::empty().contains(q)
            &&& no_blocker(net, s1.wm, s1.tokens[q].data)
        } by {
            assert(no_blocker(n0, s.wm, s.tokens[q].data));
            assert forall|g: FactId| !#[trigger] nmatch(net, s1.wm, s1.tokens[q].data, g) by {
                assert(!nmatch(n0, s.wm, s.tokens[q].data, g));
            }
        }
        assert forall|q: TokenId| #[trigger] s1.blocked.contains_key(q) implies {
            &&& s1.tokens.contains_key(q)
            &&& s1.tokens[q].owner == net.n
            &&& !Set::<TokenId>::empty().contains(q)
            &&& exact_blockers(net, s1.wm, s1.tokens[q].data, s1.blocked[q])
        } by {
            let d = s.tokens[q].data;
            let b = s.blocked[q];
            assert(exact_blockers(n0, s.wm, d, b));
            assert forall|g: FactId|
                #![trigger b.contains(g)]
                #![trigger nmatch(net, s1.wm, d, g)]
                b.contains(g) <==> nmatch(net, s1.wm, d, g) by {
                assert(b.contains(g) <==> nmatch(n0, s.wm, d, g));
            }
        }
    }
}

/// The negative node's right activation for `f` (run first, before the
/// joins) makes its memory exact for the working memory that includes `f`.
pub proof fn lemma_neg_right<V>(n0: Net<V>, net: Net<V>, s: St<V>, s1: St<V>, f: FactId)
    requires
        same_chain(n0, net),
        net.neg,
        inv_core(n0, s),
        s.wm.contains_key(f),
        !(n0.alpha)(net.neg_alpha, f, s.wm[f]),
        (net.alpha)(net.neg_alpha, f, s.wm[f]),
        forall|g: FactId, v: V|
            g != f ==> (#[trigger] (net.alpha)(net.neg_alpha, g, v) <==> (n0.alpha)(
                net.neg_alpha,
                g,
                v,
            )),
        s1 == admit(s, net.neg_alpha, f),
        inv_pos(net, s1),
    ensures
        ({
            let s2 = neg_right(net, s1, f);
            &&& inv_core(net, s2)
            &&& s2.tokens == s1.tokens
            &&& s2.wm == s1.wm
            &&& s2.amem == s1.amem
            &&& s2.root == s1.root
        }),
{
    let s2 = neg_right(net, s1, f);
    let n = net.n;
    let v = s.wm[f];
    let newly = s1.unblocked.dom().filter(
        |p: TokenId| s1.mem[n].contains(p) && (net.neg_test)(s1.pts[s1.unblocked[p]].data, v),
    );
    let gone = s1.pts.dom().filter(
        |pt: TokenId| exists|p: TokenId| #[trigger] newly.contains(p) && s1.unblocked[p] == pt,
    );
    assert forall|d: Seq<V>, g: FactId| g != f implies (#[trigger] nmatch(net, s1.wm, d, g)
        <==> nmatch(n0, s.wm, d, g)) by {}
    // An unblocked parent is newly blocked exactly when `f` blocks it.
    assert forall|p: TokenId| #[trigger] s1.unblocked.contains_key(p) implies (newly.contains(p)
        <==> nmatch(net, s1.wm, s1.tokens[p].data, f)) by {
        assert(s.pts.contains_key(s.unblocked[p]));
        assert(s.pts[s.unblocked[p]] == pt_tok(net, s.tokens[p].data, p));
        assert(s.mem[n].contains(p));
    }
    // A pass-through goes exactly when its parent is newly blocked.
    assert forall|pt: TokenId| #[trigger] s1.pts.contains_key(pt) implies (gone.contains(pt)
        <==> newly.contains(s1.pts[pt].parent->0)) by {
        let q = s1.pts[pt].parent->0;
        assert(s.unblocked.contains_key(q) && s.unblocked[q] == pt);
        if gone.contains(pt) {
            let p = choose|p: TokenId| #[trigger] newly.contains(p) && s1.unblocked[p] == pt;
            assert(s.pts[s.unblocked[p]].parent == Some(p));
        }
        if newly.contains(q) {
            assert(newly.contains(q) && s1.unblocked[q] == pt);
        }
    }
    assert(inv_neg(net, s2)) by {
        assert forall|pt: TokenId| #[trigger] s2.mem[n + 1].contains(pt) <==> s2.pts.contains_key(
            pt,
        ) by {}
        assert forall|pt: TokenId| #[trigger] s2.pts.contains_key(pt) implies {
            &&& !s2.tokens.contains_key(pt)
            &&& s2.pts[pt] == pt_tok(
                net,
                s2.tokens[s2.pts[pt].parent->0].data,
                s2.pts[pt].parent->0,
            )
            &&& s2.unblocked.contains_key(s2.pts[pt].parent->0)
            &&& s2.unblocked[s2.pts[pt].parent->0] == pt
        } by {
            assert(s1.pts.contains_key(pt));
            assert(!gone.contains(pt));
        }
        assert forall|q: TokenId| #[trigger] s2.unblocked.contains_key(q) implies {
            &&& s2.tokens.contains_key(q)
            &&& s2.tokens[q].owner == net.n
            &&& s2.pts.contains_key(s2.unblocked[q])
            &&& s2.pts[s2.unblocked[q]].parent == Some(q)
            &&& !s2.blocked.contains_key(q)
            &&& !Set::<TokenId>::empty().contains(q)
            &&& no_blocker(net, s2.wm, s2.tokens[q].data)
        } by {
            assert(s1.unblocked.contains_key(q) && !newly.contains(q));
            let pt = s1.unblocked[q];
            assert(s1.pts.contains_key(pt));
            assert(s1.pts[pt].parent->0 == q);
            assert(!gone.contains(pt));
            assert(no_blocker(n0, s.wm, s.tokens[q].data));
            assert forall|g: FactId| !#[trigger] nmatch(net, s2.wm, s2.tokens[q].data, g) by {
                if g != f {
                    assert(!nmatch(n0, s.wm, s.tokens[q].data, g));
                }
            }
        }
        assert forall|q: TokenId| #[trigger] s2.blocked.contains_key(q) implies {
            &&& s2.tokens.contains_key(q)
            &&& s2.tokens[q].owner == net.n
            &&& !Set::<TokenId>::empty().contains(q)
            &&& exact_blockers(net, s2.wm, s2.tokens[q].data, s2.blocked[q])
        } by {
            let d = s1.tokens[q].data;
            let b2 = s2.blocked[q];
            if s1.blocked.contains_key(q) {
                let b = s.blocked[q];
                assert(exact_blockers(n0, s.wm, d, b));
                assert(!nmatch(n0, s.wm, d, f));
                assert forall|g: FactId|
                    #![trigger b2.contains(g)]
                    #![trigger nmatch(net, s2.wm, d, g)]
                    b2.contains(g) <==> nmatch(net, s2.wm, d, g) by {
                    if g != f {
                        assert(b.contains(g) <==> nmatch(n0, s.wm, d, g));
                    }
                }
                let g0 = choose|g: FactId| #[trigger] b.contains(g);
                assert(b2.contains(g0));
            } else {
                assert(newly.contains(q));
                assert(s1.unblocked.contains_key(q));
                assert(no_blocker(n0, s.wm, s.tokens[q].data));
                assert forall|g: FactId|
                    #![trigger b2.contains(g)]
                    #![trigger nmatch(net, s2.wm, d, g)]
                    b2.contains(g) <==> nmatch(net, s2.wm, d, g) by {
                    if g != f {
                        assert(!nmatch(n0, s.wm, d, g));
                    }
                }
                assert(b2.contains(f));
            }
        }
        assert forall|q: TokenId| #[trigger]
            s2.tokens.contains_key(q) && s2.tokens[q].owner == net.n implies s2.blocked.contains_key(
            q,
        ) || s2.unblocked.contains_key(q) || Set::<TokenId>::empty().contains(q) by {
            assert(s.blocked.contains_key(q) || s.unblocked.contains_key(q));
        }
    }
    assert(inv_pos(net, s2)) by {
        assert(inv_struct(net, s2));
    }
}

/// The turn of pattern node `a`: afterwards the network matches `f` there as if
/// it had never waited, while the other waiting nodes still do not see it.
pub proof fn lemma_enter_pattern<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    a: nat,
    f: FactId,
    w: Set<nat>,
)
    requires
        net_wf(net),
        sched_ok(sc),
        s.wm.contains_key(f),
        w.contains(a),
        net.alphas.contains(a),
        (net.alpha)(a, f, s.wm[f]),
        inv(waiting(net, f, w), s),
    ensures
        inv(waiting(net, f, w.remove(a)), enter_pattern(net, sc, s, a, f)),
        extends(admit(s, a, f), enter_pattern(net, sc, s, a, f)),
{
    let n0 = waiting(net, f, w);
    let n1 = waiting(net, f, w.remove(a));
    let s1 = admit(s, a, f);
    assert(n0.alphas.contains(a));
    assert forall|b: nat|
        #![trigger n1.alphas.contains(b)]
        #![trigger s1.amem.contains_key(b)]
        n1.alphas.contains(b) <==> s1.amem.contains_key(b) by {
        assert(n0.alphas.contains(b) <==> s.amem.contains_key(b));
    }
    assert forall|k: nat, d: Seq<V>, g: FactId| #[trigger] jmatch(n0, s.wm, k, d, g) implies jmatch(
        n1,
        s1.wm,
        k,
        d,
        g,
    ) by {}
    assert(inv_pos(n1, s1)) by {
        assert(inv_struct(n1, s1));
        assert(inv_sound(n1, s1)) by {
            assert forall|t: TokenId|
                #![trigger s1.tokens[t].parent]
                s1.tokens.contains_key(t) && s1.tokens[t].owner > 0 implies {
                &&& jmatch(
                    n1,
                    s1.wm,
                    s1.tokens[t].owner,
                    s1.tokens[s1.tokens[t].parent->0].data,
                    s1.tokens[t].fact->0,
                )
                &&& s1.tokens[t].data == s1.tokens[s1.tokens[t].parent->0].data.push(
                    s1.wm[s1.tokens[t].fact->0],
                )
            } by {
                assert(jmatch(
                    n0,
                    s.wm,
                    s.tokens[t].owner,
                    s.tokens[s.tokens[t].parent->0].data,
                    s.tokens[t].fact->0,
                ));
            }
        }
        assert(inv_unique(s1));
        assert forall|b: nat, g: FactId| s1.amem.contains_key(b) implies (
        #[trigger] s1.amem[b].contains(g) <==> (s1.wm.contains_key(g) && (n1.alpha)(
            b,
            g,
            s1.wm[g],
        ))) by {
            assert(s.amem.contains_key(b));
            assert(s.amem[b].contains(g) <==> (s.wm.contains_key(g) && (n0.alpha)(b, g, s.wm[g])));
        }
        assert(inv_alpha(n1, s1));
    }
    let s2 = if net.neg && net.neg_alpha == a {
        neg_right(net, s1, f)
    } else {
        s1
    };
    if net.neg && net.neg_alpha == a {
        lemma_neg_right(n0, n1, s, s1, f);
        assert(neg_right(n1, s1, f) == s2);
    } else {
        lemma_neg_skip(n0, n1, s, s1);
    }
    assert(inv_core(n1, s2) && s2.tokens == s.tokens && s2.wm == s.wm && s2.amem == s1.amem
        && s2.root == s.root);
    // The joins of `a` have not combined anything with `f` while it waited.
    assert forall|p: TokenId| #[trigger]
        s2.tokens.contains_key(p) && s2.tokens[p].owner < net.n && (net.alpha_of)(
            s2.tokens[p].owner + 1,
        ) == a implies !has_child(s2.tokens, p, f) by {
        if has_child(s2.tokens, p, f) {
            let c = choose|c: TokenId| #[trigger] is_child(s2.tokens, c, p, f);
            assert(s.tokens[c].parent == Some(p));
            assert(s.tokens.contains_key(c) && s.tokens[c].owner > 0);
            assert(jmatch(n0, s.wm, s.tokens[c].owner, s.tokens[p].data, f));
        }
    }
    lemma_enter_joins(n1, sc, s2, net.n, a, f);
    lemma_same_enter_joins(net, n1, sc, s2, net.n, a, f);
    let s3 = enter_joins(net, sc, s2, net.n, a, f);
    assert(s3 == enter_pattern(net, sc, s, a, f));
    lemma_has_child_mono(s, s3);
    assert forall|u: TokenId| #[trigger] s3.tokens.contains_key(u) implies complete_node(
        n1,
        s3.wm,
        s3.tokens,
        u,
    ) by {
        if s.tokens.contains_key(u) && s3.tokens[u].owner < net.n {
            let j = s.tokens[u].owner;
            assert(complete_node(n0, s.wm, s.tokens, u));
            assert forall|g: FactId|
                #![trigger has_child(s3.tokens, u, g)]
                jmatch(n1, s3.wm, j + 1, s3.tokens[u].data, g) implies has_child(
                s3.tokens,
                u,
                g,
            ) by {
                if g != f || (net.alpha_of)(j + 1) != a {
                    assert(jmatch(n0, s.wm, j + 1, s.tokens[u].data, g));
                    assert(has_child(s.tokens, u, g));
                } else {
                    assert(s2.tokens.contains_key(u));
                }
            }
        }
    }
}

pub proof fn lemma_enter_patterns<V>(net: Net<V>, sc: Sched, s: St<V>, ps: Seq<nat>, f: FactId)
    requires
        net_wf(net),
        sched_ok(sc),
        s.wm.contains_key(f),
        ps.no_duplicates(),
        forall|a: nat| #[trigger]
            ps.contains(a) ==> net.alphas.contains(a) && (net.alpha)(a, f, s.wm[f]),
        inv(waiting(net, f, ps.to_set()), s),
    ensures
        ({
            let s2 = enter_patterns(net, sc, s, ps, f);
            &&& inv(waiting(net, f, Set::<nat>::empty()), s2)
            &&& s2.wm == s.wm
            &&& s2.root == s.root
            &&& tok_ext(s.tokens, s2.tokens)
        }),
    decreases ps.len(),
{
    if ps.len() == 0 {
        assert(ps.to_set() =~= Set::<nat>::empty());
    } else {
        let a = ps[0];
        let rest = ps.drop_first();
        assert(ps.contains(a));
        assert(ps.to_set().contains(a));
        lemma_enter_pattern(net, sc, s, a, f, ps.to_set());
        let s1 = enter_pattern(net, sc, s, a, f);
        assert(ps.to_set().remove(a) =~= rest.to_set()) by {
            assert forall|b: nat| #[trigger] ps.to_set().remove(a).contains(b) <==> rest.to_set().contains(b) by {
                if ps.contains(b) && b != a {
                    let i = choose|i: int| 0 <= i < ps.len() && ps[i] == b;
                    assert(rest[i - 1] == b);
                }
                if rest.contains(b) {
                    let i = choose|i: int| 0 <= i < rest.len() && rest[i] == b;
                    assert(ps[i + 1] == b);
                    assert(ps[0] != ps[i + 1]);
                }
            }
        }
        assert forall|b: nat| #[trigger] rest.contains(b) implies net.alphas.contains(b) && (
        net.alpha)(b, f, s1.wm[f]) by {
            let i = choose|i: int| 0 <= i < rest.len() && rest[i] == b;
            assert(ps[i + 1] == b);
            assert(ps.contains(b));
        }
        assert(rest.no_duplicates()) by {
            assert forall|i: int, j: int|
                0 <= i < rest.len() && 0 <= j < rest.len() && i != j implies rest[i] != rest[j] by {
                assert(ps[i + 1] != ps[j + 1]);
            }
        }
        lemma_enter_patterns(net, sc, s1, rest, f);
    }
}

pub proof fn lemma_assert_fact<V>(net: Net<V>, sc: Sched, s: St<V>, f: FactId, v: V)
    requires
        net_wf(net),
        sched_ok(sc),
        inv(net, s),
        !s.wm.contains_key(f),
    ensures
        ({
            let s2 = assert_fact(net, sc, St { wm: s.wm.insert(f, v), ..s }, f);
            &&& inv(net, s2)
            &&& s2.wm == s.wm.insert(f, v)
            &&& s2.root == s.root
            &&& forall|t: TokenId| #[trigger]
                s.tokens.contains_key(t) ==> s2.tokens.contains_key(t) && s2.tokens[t]
                    == s.tokens[t]
        }),
{
    let sa = St { wm: s.wm.insert(f, v), ..s };
    let s1 = St { clock: s.clock + 1, ..sa };
    let ps = (sc.ord)(s.clock, accepting(net, f, v));
    assert(ps.to_set() =~= accepting(net, f, v));
    // Every pattern that accepts `f` waits, so nothing sees it yet.
    let nw = waiting(net, f, ps.to_set());
    assert(s1.wm[f] == v);
    assert forall|t: TokenId| #[trigger]
        s.tokens.contains_key(t) && s.tokens[t].owner > 0 implies s.tokens[t].fact->0 != f by {
        assert(s.tokens.contains_key(s.tokens[t].parent->0));
        assert(s.wm.contains_key(s.tokens[t].fact->0));
    }
    assert(inv_pos(nw, s1)) by {
        assert(inv_struct(nw, s1));
        assert forall|t: TokenId|
            #![trigger s1.tokens[t].parent]
            s1.tokens.contains_key(t) && s1.tokens[t].owner > 0 implies {
            &&& jmatch(
                nw,
                s1.wm,
                s1.tokens[t].owner,
                s1.tokens[s1.tokens[t].parent->0].data,
                s1.tokens[t].fact->0,
            )
            &&& s1.tokens[t].data == s1.tokens[s1.tokens[t].parent->0].data.push(
                s1.wm[s1.tokens[t].fact->0],
            )
        } by {
            assert(s.tokens[t].fact->0 != f);
            assert(jmatch(
                net,
                s.wm,
                s.tokens[t].owner,
                s.tokens[s.tokens[t].parent->0].data,
                s.tokens[t].fact->0,
            ));
        }
        assert(inv_sound(nw, s1));
        assert(inv_unique(s1));
        assert forall|a: nat, g: FactId| s1.amem.contains_key(a) implies (
        #[trigger] s1.amem[a].contains(g) <==> (s1.wm.contains_key(g) && (nw.alpha)(
            a,
            g,
            s1.wm[g],
        ))) by {
            assert(s.amem.contains_key(a));
            assert(s.amem[a].contains(g) <==> (s.wm.contains_key(g) && (net.alpha)(a, g, s.wm[g])));
        }
        assert(inv_alpha(nw, s1));
    }
    lemma_neg_skip(net, nw, s, s1);
    assert forall|u: TokenId| #[trigger] s1.tokens.contains_key(u) implies complete_node(
        nw,
        s1.wm,
        s1.tokens,
        u,
    ) by {
        assert(complete_node(net, s.wm, s.tokens, u));
        if s1.tokens[u].owner < net.n {
            let j = s.tokens[u].owner;
            assert(net.alphas.contains((net.alpha_of)(j + 1)));
            assert forall|g: FactId|
                #![trigger has_child(s1.tokens, u, g)]
                jmatch(nw, s1.wm, j + 1, s1.tokens[u].data, g) implies has_child(
                s1.tokens,
                u,
                g,
            ) by {
                assert(g != f);
                assert(jmatch(net, s.wm, j + 1, s.tokens[u].data, g));
            }
        }
    }
    lemma_enter_patterns(net, sc, s1, ps, f);
    let s2 = enter_patterns(net, sc, s1, ps, f);
    assert(s2 == assert_fact(net, sc, sa, f));
    assert(waiting(net, f, Set::<nat>::empty()).alpha =~= net.alpha);
    assert(waiting(net, f, Set::<nat>::empty()) == net);
}

// ---------------------------------------------------------------------------
// Token tuples, ancestors, retraction
// ---------------------------------------------------------------------------
pub proof fn lemma_parent<V>(net: Net<V>, s: St<V>, t: TokenId)
    requires
        inv_struct(net, s),
        s.tokens.contains_key(t),
        s.tokens[t].owner > 0,
    ensures
        s.tokens[t].parent is Some,
        s.tokens[t].fact is Some,
        s.tokens.contains_key(s.tokens[t].parent->0),
        s.tokens[s.tokens[t].parent->0].owner + 1 == s.tokens[t].owner,
        tuple(s.tokens, t) == tuple(s.tokens, s.tokens[t].parent->0).push(s.tokens[t].fact->0),
{
    assert(s.tokens[t].parent is Some);
}

pub proof fn lemma_facts_len<V>(toks: Map<TokenId, Tok<V>>, t: TokenId, k: nat)
    ensures
        facts(toks, t, k).len() == k,
    decreases k,
{
    if k > 0 {
        lemma_facts_len(toks, toks[t].parent->0, (k - 1) as nat);
    }
}

pub proof fn lemma_anc<V>(net: Net<V>, s: St<V>, t: TokenId, d: nat)
    requires
        inv_struct(net, s),
        s.tokens.contains_key(t),
        d <= s.tokens[t].owner,
    ensures
        s.tokens.contains_key(anc(s.tokens, t, d)),
        s.tokens[anc(s.tokens, t, d)].owner + d == s.tokens[t].owner,
    decreases d,
{
    if d > 0 {
        lemma_parent(net, s, t);
        lemma_anc(net, s, s.tokens[t].parent->0, (d - 1) as nat);
    }
}

pub proof fn lemma_tuple_index<V>(net: Net<V>, s: St<V>, t: TokenId, j: int)
    requires
        inv_struct(net, s),
        s.tokens.contains_key(t),
        0 <= j < s.tokens[t].owner,
    ensures
        tuple(s.tokens, t)[j] == s.tokens[anc(
            s.tokens,
            t,
            (s.tokens[t].owner - 1 - j) as nat,
        )].fact->0,
    decreases s.tokens[t].owner,
{
    lemma_parent(net, s, t);
    let p = s.tokens[t].parent->0;
    lemma_facts_len(s.tokens, p, s.tokens[p].owner);
    if j < s.tokens[p].owner {
        lemma_tuple_index(net, s, p, j);
        let d = (s.tokens[t].owner - 1 - j) as nat;
        assert(anc(s.tokens, t, d) == anc(s.tokens, p, (d - 1) as nat));
    }
}

pub proof fn lemma_removed_iff<V>(net: Net<V>, s: St<V>, f: FactId, t: TokenId)
    requires
        inv_struct(net, s),
        s.tokens.contains_key(t),
    ensures
        removed_by(s.tokens, f).contains(t) <==> tuple(s.tokens, t).contains(f),
    decreases s.tokens[t].owner,
{
    let toks = s.tokens;
    let aff = tokens_containing(toks, f);
    let roots = retraction_roots(toks, aff);
    lemma_facts_len(toks, t, toks[t].owner);
    if removed_by(toks, f).contains(t) {
        let d = choose|d: nat| d <= toks[t].owner && #[trigger] roots.contains(anc(toks, t, d));
        let r = anc(toks, t, d);
        lemma_anc(net, s, t, d);
        assert(aff.contains(r));
        if toks[r].owner == 0 {
            assert(r == s.root);
        }
        let j = toks[t].owner - 1 - d;
        lemma_tuple_index(net, s, t, j);
        assert(tuple(toks, t)[j] == f);
    }
    if tuple(toks, t).contains(f) {
        if toks[t].owner == 0 {
            assert(tuple(toks, t) =~= Seq::<FactId>::empty());
        }
        lemma_parent(net, s, t);
        let p = toks[t].parent->0;
        if tuple(toks, p).contains(f) {
            lemma_removed_iff(net, s, f, p);
            let d = choose|d: nat| d <= toks[p].owner && #[trigger] roots.contains(anc(toks, p, d));
            assert(anc(toks, t, d + 1) == anc(toks, p, d));
            assert(roots.contains(anc(toks, t, d + 1)));
        } else {
            assert(toks[t].fact == Some(f));
            assert(aff.contains(t));
            assert forall|d: nat| 1 <= d <= toks[t].owner implies !aff.contains(
                #[trigger] anc(toks, t, d),
            ) by {
                assert(anc(toks, t, d) == anc(toks, p, (d - 1) as nat));
                lemma_anc(net, s, p, (d - 1) as nat);
                let a = anc(toks, p, (d - 1) as nat);
                if d == toks[t].owner {
                    assert(a == s.root);
                } else {
                    let j = toks[p].owner - d;
                    lemma_tuple_index(net, s, p, j);
                    lemma_facts_len(toks, p, toks[p].owner);
                    assert(tuple(toks, p)[j] == toks[a].fact->0);
                    if toks[a].fact == Some(f) {
                        assert(tuple(toks, p).contains(f));
                    }
                }
            }
            assert(is_retraction_root(toks, aff, t));
            assert(roots.contains(t));
            assert(anc(toks, t, 0) == t);
            assert(roots.contains(anc(toks, t, 0)));
        }
    }
}

pub proof fn lemma_retract_fact<V>(net: Net<V>, sc: Sched, s: St<V>, f: FactId)
    requires
        net_wf(net),
        sched_ok(sc),
        inv(net, s),
        s.wm.contains_key(f),
    ensures
        ({
            let s2 = retract_fact(net, sc, s, f);
            &&& inv(net, s2)
            &&& s2.wm == s.wm.remove(f)
            &&& s2.root == s.root
            &&& forall|t: TokenId| #[trigger]
                s2.tokens.contains_key(t) <==> (s.tokens.contains_key(t) && !tuple(
                    s.tokens,
                    t,
                ).contains(f))
            &&& forall|t: TokenId| #[trigger]
                s2.tokens.contains_key(t) ==> s2.tokens[t] == s.tokens[t]
        }),
{
    let n = net.n;
    let rm = removed_by(s.tokens, f);
    let gone = s.pts.dom().filter(|pt: TokenId| rm.contains(s.pts[pt].parent->0));
    let blocked1 = s.blocked.remove_keys(rm);
    let negr = net.neg && s.amem[net.neg_alpha].contains(f);
    let freed = if negr {
        blocked1.dom().filter(|p: TokenId| blocked1[p] == Set::<FactId>::empty().insert(f))
    } else {
        Set::<TokenId>::empty()
    };
    let blocked2 = if negr {
        Map::new(blocked1.dom() - freed, |p: TokenId| blocked1[p].remove(f))
    } else {
        blocked1
    };
    let sm = St {
        tokens: s.tokens.remove_keys(rm),
        mem: Map::new(
            s.mem.dom(),
            |k: nat|
                if k == net.n + 1 {
                    s.mem[k].difference(gone)
                } else {
                    s.mem[k].difference(rm)
                },
        ),
        pts: s.pts.remove_keys(gone),
        blocked: blocked2,
        unblocked: s.unblocked.remove_keys(rm),
        amem: Map::new(s.amem.dom(), |a: nat| s.amem[a].remove(f)),
        wm: s.wm.remove(f),
        clock: s.clock + 1,
        ..s
    };
    let ps = (sc.ord)(s.clock, freed);
    let s2 = unblock_loop(net, sc, sm, ps);
    assert(s2 == retract_fact(net, sc, s, f));
    assert forall|t: TokenId| #[trigger] s.tokens.contains_key(t) implies (rm.contains(t)
        <==> tuple(s.tokens, t).contains(f)) by {
        lemma_removed_iff(net, s, f, t);
    }
    assert forall|t: TokenId| #[trigger]
        sm.tokens.contains_key(t) <==> (s.tokens.contains_key(t) && !tuple(s.tokens, t).contains(
            f,
        )) by {
        if s.tokens.contains_key(t) {
            assert(rm.contains(t) <==> tuple(s.tokens, t).contains(f));
        }
    }
    // A surviving token's parent survives and its own fact is not `f`.
    assert forall|t: TokenId| #[trigger]
        sm.tokens.contains_key(t) && sm.tokens[t].owner > 0 implies sm.tokens.contains_key(
        s.tokens[t].parent->0,
    ) && s.tokens[t].fact->0 != f by {
        lemma_parent(net, s, t);
        let p = s.tokens[t].parent->0;
        assert(s.tokens.contains_key(p));
    }
    assert(inv_struct(net, sm)) by {
        assert(tuple(s.tokens, s.root) =~= Seq::<FactId>::empty());
        assert(sm.tokens.contains_key(s.root));
        assert forall|k: nat, t: TokenId|
            k <= net.n && #[trigger] sm.mem[k].contains(t) implies sm.tokens.contains_key(t)
            && sm.tokens[t].owner == k by {
            assert(s.mem[k].contains(t));
        }
        assert forall|t: TokenId|
            #![trigger sm.tokens[t].parent]
            sm.tokens.contains_key(t) && sm.tokens[t].owner > 0 implies {
            &&& sm.tokens[t].parent is Some
            &&& sm.tokens.contains_key(sm.tokens[t].parent->0)
            &&& sm.tokens[sm.tokens[t].parent->0].owner + 1 == sm.tokens[t].owner
        } by {
            lemma_parent(net, s, t);
        }
    }
    assert(inv_sound(net, sm)) by {
        assert forall|t: TokenId|
            #![trigger sm.tokens[t].parent]
            sm.tokens.contains_key(t) && sm.tokens[t].owner > 0 implies {
            &&& jmatch(
                net,
                sm.wm,
                sm.tokens[t].owner,
                sm.tokens[sm.tokens[t].parent->0].data,
                sm.tokens[t].fact->0,
            )
            &&& sm.tokens[t].data == sm.tokens[sm.tokens[t].parent->0].data.push(
                sm.wm[sm.tokens[t].fact->0],
            )
        } by {
            lemma_parent(net, s, t);
        }
    }
    assert(inv_unique(sm)) by {
        assert forall|c1: TokenId, c2: TokenId, p: TokenId, g: FactId|
            #[trigger] is_child(sm.tokens, c1, p, g) && #[trigger] is_child(
                sm.tokens,
                c2,
                p,
                g,
            ) implies c1 == c2 by {
            assert(is_child(s.tokens, c1, p, g));
            assert(is_child(s.tokens, c2, p, g));
        }
    }
    assert(inv_alpha(net, sm)) by {
        assert forall|a: nat, g: FactId| sm.amem.contains_key(a) implies (
        #[trigger] sm.amem[a].contains(g) <==> (sm.wm.contains_key(g) && (net.alpha)(
            a,
            g,
            sm.wm[g],
        ))) by {
            assert(s.amem.contains_key(a));
            if g != f {
                assert(s.amem[a].contains(g) <==> sm.amem[a].contains(g));
            }
        }
    }
    assert forall|u: TokenId| #[trigger] sm.tokens.contains_key(u) implies complete_node(
        net,
        sm.wm,
        sm.tokens,
        u,
    ) by {
        if sm.tokens[u].owner < net.n {
            assert forall|g: FactId|
                #![trigger has_child(sm.tokens, u, g)]
                jmatch(net, sm.wm, sm.tokens[u].owner + 1, sm.tokens[u].data, g) implies has_child(
                sm.tokens,
                u,
                g,
            ) by {
                assert(g != f);
                assert(jmatch(net, s.wm, s.tokens[u].owner + 1, s.tokens[u].data, g));
                assert(complete_node(net, s.wm, s.tokens, u));
                assert(has_child(s.tokens, u, g));
                let c = choose|c: TokenId| #[trigger] is_child(s.tokens, c, u, g);
                if s.tokens[c].owner == 0 {
                    assert(c == s.root);
                }
                lemma_parent(net, s, c);
                assert(!tuple(s.tokens, c).contains(f));
                assert(is_child(sm.tokens, c, u, g));
            }
        }
    }
    // Negative memory after cleanup and blocker removal, before unblocking.
    assert forall|d: Seq<V>, g: FactId| #[trigger] nmatch(net, sm.wm, d, g) <==> (g != f
        && nmatch(net, s.wm, d, g)) by {}
    if net.neg {
        assert(s.amem.contains_key(net.neg_alpha));
    }
    assert(inv_neg_except(net, sm, freed)) by {
        assert forall|pt: TokenId| #[trigger] sm.mem[n + 1].contains(pt) <==> sm.pts.contains_key(
            pt,
        ) by {}
        assert forall|pt: TokenId| #[trigger] sm.pts.contains_key(pt) implies {
            &&& !sm.tokens.contains_key(pt)
            &&& sm.pts[pt] == pt_tok(
                net,
                sm.tokens[sm.pts[pt].parent->0].data,
                sm.pts[pt].parent->0,
            )
            &&& sm.unblocked.contains_key(sm.pts[pt].parent->0)
            &&& sm.unblocked[sm.pts[pt].parent->0] == pt
        } by {
            let q = s.pts[pt].parent->0;
            assert(s.unblocked.contains_key(q));
            assert(!rm.contains(q));
        }
        assert forall|q: TokenId| #[trigger] sm.unblocked.contains_key(q) implies {
            &&& sm.tokens.contains_key(q)
            &&& sm.tokens[q].owner == net.n
            &&& sm.pts.contains_key(sm.unblocked[q])
            &&& sm.pts[sm.unblocked[q]].parent == Some(q)
            &&& !sm.blocked.contains_key(q)
            &&& !freed.contains(q)
            &&& no_blocker(net, sm.wm, sm.tokens[q].data)
        } by {
            assert(s.unblocked.contains_key(q));
            let pt = s.unblocked[q];
            assert(s.pts.contains_key(pt));
            assert(!gone.contains(pt));
            assert(no_blocker(net, s.wm, s.tokens[q].data));
            assert forall|g: FactId| !#[trigger] nmatch(net, sm.wm, sm.tokens[q].data, g) by {
                assert(!nmatch(net, s.wm, s.tokens[q].data, g));
            }
        }
        assert forall|q: TokenId| #[trigger] sm.blocked.contains_key(q) implies {
            &&& sm.tokens.contains_key(q)
            &&& sm.tokens[q].owner == net.n
            &&& !freed.contains(q)
            &&& exact_blockers(net, sm.wm, sm.tokens[q].data, sm.blocked[q])
        } by {
            assert(blocked1.contains_key(q));
            assert(s.blocked.contains_key(q) && !rm.contains(q));
            let d = s.tokens[q].data;
            let b = s.blocked[q];
            let b2 = sm.blocked[q];
            assert(exact_blockers(net, s.wm, d, b));
            assert forall|g: FactId|
                #![trigger b2.contains(g)]
                #![trigger nmatch(net, sm.wm, d, g)]
                b2.contains(g) <==> nmatch(net, sm.wm, d, g) by {
                assert(b.contains(g) <==> nmatch(net, s.wm, d, g));
                if g == f && !negr {
                    assert(!s.amem[net.neg_alpha].contains(f));
                }
            }
            if negr {
                assert(!freed.contains(q));
                assert(b != Set::<FactId>::empty().insert(f));
                let g0 = choose|g: FactId| #[trigger] b.contains(g);
                if forall|g: FactId| #[trigger] b.contains(g) ==> g == f {
                    assert(b =~= Set::<FactId>::empty().insert(f));
                }
                let g1 = choose|g: FactId| #[trigger] b.contains(g) && g != f;
                assert(b2.contains(g1));
            } else {
                let g0 = choose|g: FactId| #[trigger] b.contains(g);
                assert(b2.contains(g0));
            }
        }
        assert forall|q: TokenId| #[trigger] freed.contains(q) implies sm.tokens.contains_key(q)
            && sm.tokens[q].owner == net.n by {
            assert(negr);
            assert(blocked1.contains_key(q));
            assert(s.blocked.contains_key(q) && !rm.contains(q));
        }
        if net.neg {
            assert forall|q: TokenId| #[trigger]
                sm.tokens.contains_key(q) && sm.tokens[q].owner == net.n implies sm.blocked.contains_key(
                q,
            ) || sm.unblocked.contains_key(q) || freed.contains(q) by {
                assert(s.tokens.contains_key(q) && !rm.contains(q));
                if s.blocked.contains_key(q) {
                    assert(blocked1.contains_key(q));
                    if negr && blocked1[q] == Set::<FactId>::empty().insert(f) {
                        assert(freed.contains(q));
                    } else {
                        assert(sm.blocked.contains_key(q));
                    }
                } else {
                    assert(s.unblocked.contains_key(q));
                    assert(sm.unblocked.contains_key(q));
                }
            }
        } else {
            assert(sm.pts.dom() =~= Set::<TokenId>::empty());
            assert(sm.blocked.dom() =~= Set::<TokenId>::empty());
            assert(sm.unblocked.dom() =~= Set::<TokenId>::empty());
        }
    }
    assert forall|q: TokenId| #[trigger] freed.contains(q) implies no_blocker(
        net,
        sm.wm,
        sm.tokens[q].data,
    ) by {
        assert(negr);
        assert(blocked1.contains_key(q));
        let d = s.tokens[q].data;
        let b = s.blocked[q];
        assert(exact_blockers(net, s.wm, d, b));
        assert(b == Set::<FactId>::empty().insert(f));
        assert forall|g: FactId| !#[trigger] nmatch(net, sm.wm, sm.tokens[q].data, g) by {
            if g != f {
                assert(!b.contains(g));
            }
        }
    }
    assert(inv_pos(net, sm));
    lemma_unblock_loop(net, sc, sm, ps, freed);
    assert(s2.tokens == sm.tokens && s2.wm == sm.wm);
}

pub proof fn lemma_unblock_loop<V>(
    net: Net<V>,
    sc: Sched,
    s: St<V>,
    ps: Seq<TokenId>,
    free: Set<TokenId>,
)
    requires
        net_wf(net),
        sched_ok(sc),
        inv_pos(net, s),
        inv_neg_except(net, s, free),
        ps.no_duplicates(),
        forall|p: TokenId| #[trigger] ps.contains(p) <==> free.contains(p),
        forall|p: TokenId| #[trigger]
            free.contains(p) ==> no_blocker(net, s.wm, s.tokens[p].data),
        !net.neg ==> free == Set::<TokenId>::empty(),
    ensures
        ({
            let s2 = unblock_loop(net, sc, s, ps);
            &&& inv_core(net, s2)
            &&& s2.tokens == s.tokens
            &&& s2.wm == s.wm
            &&& s2.amem == s.amem
            &&& s2.root == s.root
        }),
    decreases ps.len(),
{
    if ps.len() == 0 {
        assert forall|q: TokenId| !#[trigger] free.contains(q) by {
            if free.contains(q) {
                assert(ps.contains(q));
            }
        }
        assert(free =~= Set::<TokenId>::empty());
    } else {
        let p = ps[0];
        let rest = ps.drop_first();
        assert(ps.contains(p));
        assert(free.contains(p));
        assert(net.neg);
        let pt = (sc.fresh)(s.clock, s.tokens.dom() + s.pts.dom());
        assert(!(s.tokens.dom() + s.pts.dom()).contains(pt));
        let s1 = St {
            pts: s.pts.insert(pt, pt_tok(net, s.tokens[p].data, p)),
            mem: s.mem.insert(net.n + 1, s.mem[net.n + 1].insert(pt)),
            unblocked: s.unblocked.insert(p, pt),
            clock: s.clock + 1,
            ..s
        };
        let free1 = free.remove(p);
        assert(!s.unblocked.contains_key(p) && !s.blocked.contains_key(p));
        assert(inv_neg_except(net, s1, free1)) by {
            assert forall|pt2: TokenId| #[trigger] s1.pts.contains_key(pt2) implies {
                &&& !s1.tokens.contains_key(pt2)
                &&& s1.pts[pt2] == pt_tok(
                    net,
                    s1.tokens[s1.pts[pt2].parent->0].data,
                    s1.pts[pt2].parent->0,
                )
                &&& s1.unblocked.contains_key(s1.pts[pt2].parent->0)
                &&& s1.unblocked[s1.pts[pt2].parent->0] == pt2
            } by {
                if pt2 != pt {
                    assert(s.pts.contains_key(pt2));
                    assert(s.pts[pt2].parent->0 != p);
                }
            }
            assert forall|q: TokenId| #[trigger] s1.unblocked.contains_key(q) implies {
                &&& s1.tokens.contains_key(q)
                &&& s1.tokens[q].owner == net.n
                &&& s1.pts.contains_key(s1.unblocked[q])
                &&& s1.pts[s1.unblocked[q]].parent == Some(q)
                &&& !s1.blocked.contains_key(q)
                &&& !free1.contains(q)
                &&& no_blocker(net, s1.wm, s1.tokens[q].data)
            } by {
                if q != p {
                    assert(s.unblocked.contains_key(q));
                }
            }
            assert forall|q: TokenId| #[trigger] s1.blocked.contains_key(q) implies {
                &&& s1.tokens.contains_key(q)
                &&& s1.tokens[q].owner == net.n
                &&& !free1.contains(q)
                &&& exact_blockers(net, s1.wm, s1.tokens[q].data, s1.blocked[q])
            } by {}
            assert forall|q: TokenId| #[trigger]
                s1.tokens.contains_key(q) && s1.tokens[q].owner == net.n implies s1.blocked.contains_key(
                q,
            ) || s1.unblocked.contains_key(q) || free1.contains(q) by {
                assert(s.blocked.contains_key(q) || s.unblocked.contains_key(q) || free.contains(
                    q,
                ));
            }
        }
        assert(inv_pos(net, s1)) by {
            assert(inv_struct(net, s1));
        }
        assert(rest.no_duplicates()) by {
            assert forall|i: int, j: int|
                0 <= i < rest.len() && 0 <= j < rest.len() && i != j implies rest[i] != rest[j] by {
                assert(ps[i + 1] != ps[j + 1]);
            }
        }
        assert forall|q: TokenId| #[trigger] rest.contains(q) <==> free1.contains(q) by {
            if rest.contains(q) {
                let i = choose|i: int| 0 <= i < rest.len() && rest[i] == q;
                assert(ps[i + 1] == q);
                assert(ps.contains(q));
            }
            if free1.contains(q) {
                assert(ps.contains(q));
                let i = choose|i: int| 0 <= i < ps.len() && ps[i] == q;
                assert(i != 0);
                assert(rest[i - 1] == q);
            }
        }
        lemma_unblock_loop(net, sc, s1, rest, free1);
        assert(unblock_loop(net, sc, s, ps) == unblock_loop(net, sc, s1, rest));
    }
}

// ---------------------------------------------------------------------------
// Declarative semantics
// ---------------------------------------------------------------------------
pub open spec fn data_of<V>(wm: Map<FactId, V>, x: Seq<FactId>) -> Seq<V> {
    Seq::new(x.len(), |i: int| wm[x[i]])
}

pub open spec fn is_match<V>(net: Net<V>, wm: Map<FactId, V>, x: Seq<FactId>) -> bool {
    forall|j: int|
        0 <= j < x.len() ==> {
            &&& wm.contains_key(#[trigger] x[j])
            &&& (net.alpha)((net.alpha_of)((j + 1) as nat), x[j], wm[x[j]])
            &&& (net.test)((j + 1) as nat, data_of(wm, x.take(j)), wm[x[j]])
        }
}

pub open spec fn matches_k<V>(net: Net<V>, wm: Map<FactId, V>, k: nat) -> ISet<Seq<FactId>> {
    ISet::new(|x: Seq<FactId>| x.len() == k && is_match(net, wm, x))
}

pub open spec fn beta_tuples<V>(s: St<V>, k: nat) -> ISet<Seq<FactId>> {
    ISet::new(
        |x: Seq<FactId>| exists|t: TokenId| #[trigger] s.mem[k].contains(t) && tuple(s.tokens, t) == x,
    )
}

pub open spec fn declarative_ok<V>(net: Net<V>, s: St<V>) -> bool {
    &&& forall|k: nat| k <= net.n ==> #[trigger] beta_tuples(s, k) == matches_k(net, s.wm, k)
    &&& forall|k: nat, t1: TokenId, t2: TokenId|
        k <= net.n && #[trigger] s.mem[k].contains(t1) && #[trigger] s.mem[k].contains(t2)
            && tuple(s.tokens, t1) == tuple(s.tokens, t2) ==> t1 == t2
    &&& forall|k: nat, t: TokenId|
        1 <= k <= net.n && #[trigger] s.mem[k].contains(t) ==> s.tokens[t].parent is Some
            && s.mem[(k - 1) as nat].contains(s.tokens[t].parent->0)
    // every token's bindings are those of the facts of its tuple
    &&& forall|k: nat, t: TokenId|
        k <= net.n && #[trigger] s.mem[k].contains(t) ==> s.tokens[t].data == data_of(
            s.wm,
            tuple(s.tokens, t),
        )
}

pub proof fn lemma_is_match_push<V>(net: Net<V>, wm: Map<FactId, V>, x: Seq<FactId>, g: FactId)
    ensures
        is_match(net, wm, x.push(g)) <==> (is_match(net, wm, x) && jmatch(
            net,
            wm,
            x.len() + 1,
            data_of(wm, x),
            g,
        )),
{
    let y = x.push(g);
    assert(y.take(x.len() as int) =~= x);
    assert forall|j: int| 0 <= j < x.len() implies #[trigger] y.take(j) =~= x.take(j) && y[j]
        == x[j] by {}
    if is_match(net, wm, y) {
        assert(y[x.len() as int] == g);
        assert forall|j: int| 0 <= j < x.len() implies {
            &&& wm.contains_key(#[trigger] x[j])
            &&& (net.alpha)((net.alpha_of)((j + 1) as nat), x[j], wm[x[j]])
            &&& (net.test)((j + 1) as nat, data_of(wm, x.take(j)), wm[x[j]])
        } by {
            assert(y[j] == x[j]);
        }
    }
    if is_match(net, wm, x) && jmatch(net, wm, x.len() + 1, data_of(wm, x), g) {
        assert forall|j: int| 0 <= j < y.len() implies {
            &&& wm.contains_key(#[trigger] y[j])
            &&& (net.alpha)((net.alpha_of)((j + 1) as nat), y[j], wm[y[j]])
            &&& (net.test)((j + 1) as nat, data_of(wm, y.take(j)), wm[y[j]])
        } by {
            if j < x.len() {
                assert(x[j] == y[j]);
            }
        }
    }
}

pub proof fn lemma_sound<V>(net: Net<V>, s: St<V>, t: TokenId)
    requires
        inv_core(net, s),
        s.tokens.contains_key(t),
    ensures
        tuple(s.tokens, t).len() == s.tokens[t].owner,
        is_match(net, s.wm, tuple(s.tokens, t)),
        s.tokens[t].data == data_of(s.wm, tuple(s.tokens, t)),
    decreases s.tokens[t].owner,
{
    lemma_facts_len(s.tokens, t, s.tokens[t].owner);
    if s.tokens[t].owner == 0 {
        assert(t == s.root);
        assert(data_of(s.wm, tuple(s.tokens, t)) =~= Seq::<V>::empty());
    } else {
        lemma_parent(net, s, t);
        let p = s.tokens[t].parent->0;
        let g = s.tokens[t].fact->0;
        lemma_sound(net, s, p);
        lemma_is_match_push(net, s.wm, tuple(s.tokens, p), g);
        assert(data_of(s.wm, tuple(s.tokens, p).push(g)) =~= data_of(
            s.wm,
            tuple(s.tokens, p),
        ).push(s.wm[g]));
    }
}

pub proof fn lemma_unique<V>(net: Net<V>, s: St<V>, t1: TokenId, t2: TokenId)
    requires
        inv_core(net, s),
        s.tokens.contains_key(t1),
        s.tokens.contains_key(t2),
        tuple(s.tokens, t1) == tuple(s.tokens, t2),
    ensures
        t1 == t2,
    decreases s.tokens[t1].owner,
{
    lemma_facts_len(s.tokens, t1, s.tokens[t1].owner);
    lemma_facts_len(s.tokens, t2, s.tokens[t2].owner);
    if s.tokens[t1].owner == 0 {
        assert(t1 == s.root && t2 == s.root);
    } else {
        lemma_parent(net, s, t1);
        lemma_parent(net, s, t2);
        let p1 = s.tokens[t1].parent->0;
        let p2 = s.tokens[t2].parent->0;
        let x1 = tuple(s.tokens, p1);
        let x2 = tuple(s.tokens, p2);
        let g1 = s.tokens[t1].fact->0;
        let g2 = s.tokens[t2].fact->0;
        assert(x1.push(g1)[x1.len() as int] == x2.push(g2)[x2.len() as int]);
        assert(x1 =~= x2) by {
            assert forall|i: int| 0 <= i < x1.len() implies x1[i] == x2[i] by {
                assert(x1.push(g1)[i] == x2.push(g2)[i]);
            }
        }
        lemma_unique(net, s, p1, p2);
        assert(is_child(s.tokens, t1, p1, g1));
        assert(is_child(s.tokens, t2, p1, g1));
    }
}

pub proof fn lemma_complete<V>(net: Net<V>, s: St<V>, x: Seq<FactId>) -> (t: TokenId)
    requires
        inv(net, s),
        x.len() <= net.n,
        is_match(net, s.wm, x),
    ensures
        s.tokens.contains_key(t),
        s.tokens[t].owner == x.len(),
        tuple(s.tokens, t) == x,
    decreases x.len(),
{
    if x.len() == 0 {
        assert(tuple(s.tokens, s.root) =~= x);
        s.root
    } else {
        let pre = x.drop_last();
        let g = x.last();
        assert(x =~= pre.push(g));
        lemma_is_match_push(net, s.wm, pre, g);
        let p = lemma_complete(net, s, pre);
        lemma_sound(net, s, p);
        assert(complete_node(net, s.wm, s.tokens, p));
        assert(jmatch(net, s.wm, s.tokens[p].owner + 1, s.tokens[p].data, g));
        assert(has_child(s.tokens, p, g));
        let c = choose|c: TokenId| #[trigger] is_child(s.tokens, c, p, g);
        if s.tokens[c].owner == 0 {
            assert(c == s.root);
        }
        lemma_parent(net, s, c);
        c
    }
}

pub proof fn lemma_declarative<V>(net: Net<V>, s: St<V>)
    requires
        inv(net, s),
    ensures
        declarative_ok(net, s),
{
    assert forall|k: nat| k <= net.n implies #[trigger] beta_tuples(s, k) == matches_k(
        net,
        s.wm,
        k,
    ) by {
        assert forall|x: Seq<FactId>|
            #[trigger] beta_tuples(s, k).contains(x) <==> matches_k(net, s.wm, k).contains(x) by {
            if beta_tuples(s, k).contains(x) {
                let t = choose|t: TokenId| #[trigger] s.mem[k].contains(t) && tuple(s.tokens, t) == x;
                lemma_sound(net, s, t);
            }
            if matches_k(net, s.wm, k).contains(x) {
                let t = lemma_complete(net, s, x);
                assert(s.mem[k].contains(t));
            }
        }
        assert(beta_tuples(s, k) =~= matches_k(net, s.wm, k));
    }
    assert forall|k: nat, t1: TokenId, t2: TokenId|
        k <= net.n && #[trigger] s.mem[k].contains(t1) && #[trigger] s.mem[k].contains(t2)
            && tuple(s.tokens, t1) == tuple(s.tokens, t2) implies t1 == t2 by {
        lemma_unique(net, s, t1, t2);
    }
    assert forall|k: nat, t: TokenId|
        1 <= k <= net.n && #[trigger] s.mem[k].contains(t) implies s.tokens[t].parent is Some
        && s.mem[(k - 1) as nat].contains(s.tokens[t].parent->0) by {
        lemma_parent(net, s, t);
    }
    assert forall|k: nat, t: TokenId| k <= net.n && #[trigger] s.mem[k].contains(t) implies s.tokens[t].data
        == data_of(s.wm, tuple(s.tokens, t)) by {
        lemma_sound(net, s, t);
    }
}

// ---------------------------------------------------------------------------
// Initial state, operation sequences, main theorem
// ---------------------------------------------------------------------------
/// Empty working memory after `ReteNetwork::seed_root_token`
/// (crates/ferric-rules-core/src/rete.rs:635): the root memory holds the one
/// empty-prefix token, every other memory is empty.
pub open spec fn init<V>(net: Net<V>, root: TokenId) -> St<V> {
    St {
        wm: Map::empty(),
        amem: Map::new(net.alphas, |a: nat| Set::<FactId>::empty()),
        tokens: Map::empty().insert(root, root_tok()),
        mem: Map::new(
            Set::<nat>::range(0, net.n + 2),
            |k: nat|
                if k == 0 {
                    Set::<TokenId>::empty().insert(root)
                } else {
                    Set::<TokenId>::empty()
                },
        ),
        pts: Map::empty(),
        blocked: Map::empty(),
        unblocked: Map::empty(),
        root,
        clock: 0,
    }
}

pub enum Op<V> {
    Assert(FactId, V),
    Retract(FactId),
}

/// One engine operation. An assertion carries a fresh fact id (`FactBase`
/// issues SlotMap keys; an id already present is treated as a no-op, which
/// the engine never issues); retracting an absent id is rejected by the
/// engine (`EngineError::FactNotFound`, engine.rs:1139-1156), modelled as a
/// no-op.
pub open spec fn step<V>(net: Net<V>, sc: Sched, s: St<V>, op: Op<V>) -> St<V> {
    match op {
        Op::Assert(f, v) => if s.wm.contains_key(f) {
            s
        } else {
            assert_fact(net, sc, St { wm: s.wm.insert(f, v), ..s }, f)
        },
        Op::Retract(f) => if s.wm.contains_key(f) {
            retract_fact(net, sc, s, f)
        } else {
            s
        },
    }
}

pub open spec fn run<V>(net: Net<V>, sc: Sched, s: St<V>, ops: Seq<Op<V>>) -> St<V>
    decreases ops.len(),
{
    if ops.len() == 0 {
        s
    } else {
        run(net, sc, step(net, sc, s, ops[0]), ops.drop_first())
    }
}

/// Reference semantics of the working memory, independent of the network:
/// an assertion adds a fresh fact, a retraction removes it.
pub open spec fn wm_step<V>(wm: Map<FactId, V>, op: Op<V>) -> Map<FactId, V> {
    match op {
        Op::Assert(f, v) => if wm.contains_key(f) {
            wm
        } else {
            wm.insert(f, v)
        },
        Op::Retract(f) => wm.remove(f),
    }
}

pub open spec fn wm_run<V>(wm: Map<FactId, V>, ops: Seq<Op<V>>) -> Map<FactId, V>
    decreases ops.len(),
{
    if ops.len() == 0 {
        wm
    } else {
        wm_run(wm_step(wm, ops[0]), ops.drop_first())
    }
}

pub proof fn lemma_init<V>(net: Net<V>, root: TokenId)
    requires
        net_wf(net),
    ensures
        inv(net, init(net, root)),
{
    let s = init(net, root);
    assert(inv_struct(net, s)) by {
        assert forall|k: nat, t: TokenId|
            k <= net.n && #[trigger] s.mem[k].contains(t) implies s.tokens.contains_key(t)
            && s.tokens[t].owner == k by {
            if k > 0 {
                assert(!s.mem[k].contains(t));
            }
        }
    }
    assert(inv_unique(s));
    assert forall|u: TokenId| #[trigger] s.tokens.contains_key(u) implies complete_node(
        net,
        s.wm,
        s.tokens,
        u,
    ) by {}
}

pub proof fn lemma_step<V>(net: Net<V>, sc: Sched, s: St<V>, op: Op<V>)
    requires
        net_wf(net),
        sched_ok(sc),
        inv(net, s),
    ensures
        inv(net, step(net, sc, s, op)),
        step(net, sc, s, op).wm == wm_step(s.wm, op),
{
    match op {
        Op::Assert(f, v) => {
            if !s.wm.contains_key(f) {
                lemma_assert_fact(net, sc, s, f, v);
            }
        },
        Op::Retract(f) => {
            if s.wm.contains_key(f) {
                lemma_retract_fact(net, sc, s, f);
            } else {
                assert(s.wm.remove(f) =~= s.wm);
            }
        },
    }
}

pub proof fn lemma_run<V>(net: Net<V>, sc: Sched, s: St<V>, ops: Seq<Op<V>>)
    requires
        net_wf(net),
        sched_ok(sc),
        inv(net, s),
    ensures
        inv(net, run(net, sc, s, ops)),
        run(net, sc, s, ops).wm == wm_run(s.wm, ops),
    decreases ops.len(),
{
    if ops.len() > 0 {
        lemma_step(net, sc, s, ops[0]);
        lemma_run(net, sc, step(net, sc, s, ops[0]), ops.drop_first());
    }
}

/// Main theorem: after any finite sequence of assertions and retractions,
/// the working memory is the one the operations define (`wm_run`), every
/// beta memory of the chain holds exactly one token per declarative match of
/// its prefix over that working memory, with the bindings of the match, and
/// every token's parent is in the previous memory.
pub proof fn theorem_incremental_equals_declarative<V>(
    net: Net<V>,
    sc: Sched,
    root: TokenId,
    ops: Seq<Op<V>>,
)
    requires
        net_wf(net),
        sched_ok(sc),
    ensures
        run(net, sc, init(net, root), ops).wm == wm_run(Map::<FactId, V>::empty(), ops),
        declarative_ok(net, run(net, sc, init(net, root), ops)),
        declarative_neg_ok(net, run(net, sc, init(net, root), ops)),
{
    lemma_init(net, root);
    lemma_run(net, sc, init(net, root), ops);
    lemma_declarative(net, run(net, sc, init(net, root), ops));
    lemma_declarative_neg(net, run(net, sc, init(net, root), ops));
}

// ---------------------------------------------------------------------------
// Declarative semantics of the negative node
// ---------------------------------------------------------------------------
/// Matches of the whole join chain that no current fact blocks.
pub open spec fn neg_matches<V>(net: Net<V>, wm: Map<FactId, V>) -> ISet<Seq<FactId>> {
    ISet::new(
        |x: Seq<FactId>|
            x.len() == net.n && is_match(net, wm, x) && no_blocker(net, wm, data_of(wm, x)),
    )
}

/// The parent tuples of the pass-through tokens in the negative node's memory.
pub open spec fn neg_tuples<V>(net: Net<V>, s: St<V>) -> ISet<Seq<FactId>> {
    ISet::new(
        |x: Seq<FactId>|
            exists|pt: TokenId| #[trigger]
                s.mem[net.n + 1].contains(pt) && tuple(s.tokens, s.pts[pt].parent->0) == x,
    )
}

pub open spec fn declarative_neg_ok<V>(net: Net<V>, s: St<V>) -> bool {
    &&& !net.neg ==> forall|pt: TokenId| !#[trigger] s.mem[net.n + 1].contains(pt)
    &&& net.neg ==> {
        // memory n + 1 holds exactly the unblocked matches ...
        &&& neg_tuples(net, s) == neg_matches(net, s.wm)
        // ... once each, as pass-throughs of live parents in memory n
        &&& forall|pt1: TokenId, pt2: TokenId|
            #[trigger] s.mem[net.n + 1].contains(pt1) && #[trigger] s.mem[net.n + 1].contains(pt2)
                && tuple(s.tokens, s.pts[pt1].parent->0) == tuple(s.tokens, s.pts[pt2].parent->0)
                ==> pt1 == pt2
        &&& forall|pt: TokenId| #[trigger]
            s.mem[net.n + 1].contains(pt) ==> s.pts[pt].fact is None && s.pts[pt].parent is Some
                && s.mem[net.n].contains(s.pts[pt].parent->0)
        // ... carrying the bindings of their parent's tuple
        &&& forall|pt: TokenId| #[trigger]
            s.mem[net.n + 1].contains(pt) ==> s.pts[pt].owner == net.n + 1 && s.pts[pt].data
                == data_of(s.wm, tuple(s.tokens, s.pts[pt].parent->0))
        // every parent's blocker set is exactly the set of facts blocking it
        &&& forall|p: TokenId| #[trigger]
            s.mem[net.n].contains(p) ==> {
                let d = data_of(s.wm, tuple(s.tokens, p));
                &&& s.blocked.contains_key(p) <==> !no_blocker(net, s.wm, d)
                &&& s.unblocked.contains_key(p) <==> no_blocker(net, s.wm, d)
                &&& s.blocked.contains_key(p) ==> forall|g: FactId|
                    #[trigger] s.blocked[p].contains(g) <==> nmatch(net, s.wm, d, g)
            }
    }
}

pub proof fn lemma_declarative_neg<V>(net: Net<V>, s: St<V>)
    requires
        inv(net, s),
    ensures
        declarative_neg_ok(net, s),
{
    let n = net.n;
    if net.neg {
        assert forall|x: Seq<FactId>| #[trigger]
            neg_tuples(net, s).contains(x) <==> neg_matches(net, s.wm).contains(x) by {
            if neg_tuples(net, s).contains(x) {
                let pt = choose|pt: TokenId| #[trigger]
                    s.mem[n + 1].contains(pt) && tuple(s.tokens, s.pts[pt].parent->0) == x;
                let p = s.pts[pt].parent->0;
                assert(s.unblocked.contains_key(p));
                lemma_sound(net, s, p);
            }
            if neg_matches(net, s.wm).contains(x) {
                let p = lemma_complete(net, s, x);
                lemma_sound(net, s, p);
                if s.blocked.contains_key(p) {
                    let g = choose|g: FactId| #[trigger] s.blocked[p].contains(g);
                    assert(nmatch(net, s.wm, s.tokens[p].data, g));
                }
                assert(s.unblocked.contains_key(p));
                let pt = s.unblocked[p];
                assert(s.mem[n + 1].contains(pt));
            }
        }
        assert(neg_tuples(net, s) =~= neg_matches(net, s.wm));
        assert forall|pt1: TokenId, pt2: TokenId|
            #[trigger] s.mem[n + 1].contains(pt1) && #[trigger] s.mem[n + 1].contains(pt2)
                && tuple(s.tokens, s.pts[pt1].parent->0) == tuple(s.tokens, s.pts[pt2].parent->0)
                implies pt1 == pt2 by {
            let p1 = s.pts[pt1].parent->0;
            let p2 = s.pts[pt2].parent->0;
            assert(s.unblocked.contains_key(p1) && s.unblocked.contains_key(p2));
            lemma_unique(net, s, p1, p2);
        }
        assert forall|pt: TokenId| #[trigger] s.mem[n + 1].contains(pt) implies s.pts[pt].fact is None
            && s.pts[pt].parent is Some && s.mem[n].contains(s.pts[pt].parent->0) by {
            assert(s.unblocked.contains_key(s.pts[pt].parent->0));
        }
        assert forall|pt: TokenId| #[trigger] s.mem[n + 1].contains(pt) implies s.pts[pt].owner == n
            + 1 && s.pts[pt].data == data_of(s.wm, tuple(s.tokens, s.pts[pt].parent->0)) by {
            let p = s.pts[pt].parent->0;
            assert(s.unblocked.contains_key(p));
            lemma_sound(net, s, p);
        }
        assert forall|p: TokenId| #[trigger] s.mem[n].contains(p) implies {
            let d = data_of(s.wm, tuple(s.tokens, p));
            &&& s.blocked.contains_key(p) <==> !no_blocker(net, s.wm, d)
            &&& s.unblocked.contains_key(p) <==> no_blocker(net, s.wm, d)
            &&& s.blocked.contains_key(p) ==> forall|g: FactId|
                #[trigger] s.blocked[p].contains(g) <==> nmatch(net, s.wm, d, g)
        } by {
            lemma_sound(net, s, p);
            let d = s.tokens[p].data;
            if s.blocked.contains_key(p) {
                let g = choose|g: FactId| #[trigger] s.blocked[p].contains(g);
                assert(nmatch(net, s.wm, d, g));
            }
        }
    } else {
        assert forall|pt: TokenId| !#[trigger] s.mem[n + 1].contains(pt) by {
            if s.mem[n + 1].contains(pt) {
                assert(s.pts.contains_key(pt));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Per-operation deltas
// ---------------------------------------------------------------------------
pub proof fn lemma_tuple_ext<V>(net: Net<V>, s: St<V>, toks2: Map<TokenId, Tok<V>>, t: TokenId)
    requires
        inv_struct(net, s),
        tok_ext(s.tokens, toks2),
        s.tokens.contains_key(t),
    ensures
        tuple(toks2, t) == tuple(s.tokens, t),
    decreases s.tokens[t].owner,
{
    if s.tokens[t].owner > 0 {
        lemma_parent(net, s, t);
        lemma_tuple_ext(net, s, toks2, s.tokens[t].parent->0);
    }
}

pub proof fn lemma_is_match_frame<V>(
    net: Net<V>,
    wm: Map<FactId, V>,
    f: FactId,
    v: V,
    x: Seq<FactId>,
)
    requires
        !x.contains(f),
        is_match(net, wm.insert(f, v), x),
    ensures
        is_match(net, wm, x),
{
    let wm2 = wm.insert(f, v);
    assert forall|j: int| 0 <= j < x.len() implies {
        &&& wm.contains_key(#[trigger] x[j])
        &&& (net.alpha)((net.alpha_of)((j + 1) as nat), x[j], wm[x[j]])
        &&& (net.test)((j + 1) as nat, data_of(wm, x.take(j)), wm[x[j]])
    } by {
        assert(x[j] != f);
        assert(data_of(wm2, x.take(j)) =~= data_of(wm, x.take(j))) by {
            assert forall|i: int| 0 <= i < j implies #[trigger] x.take(j)[i] != f by {
                assert(x.take(j)[i] == x[i]);
            }
        }
    }
}

/// Assertion keeps every existing token (same identity, same contents) and
/// adds exactly the tokens whose fact tuple mentions the asserted fact.
pub proof fn theorem_assert_delta<V>(net: Net<V>, sc: Sched, s: St<V>, f: FactId, v: V)
    requires
        net_wf(net),
        sched_ok(sc),
        inv(net, s),
        !s.wm.contains_key(f),
    ensures
        ({
            let s2 = step(net, sc, s, Op::Assert(f, v));
            &&& inv(net, s2)
            &&& s2.wm == s.wm.insert(f, v)
            &&& forall|t: TokenId| #[trigger]
                s.tokens.contains_key(t) ==> s2.tokens.contains_key(t) && s2.tokens[t]
                    == s.tokens[t] && tuple(s2.tokens, t) == tuple(s.tokens, t)
            &&& forall|u: TokenId| #[trigger]
                s2.tokens.contains_key(u) ==> (!s.tokens.contains_key(u) <==> tuple(
                    s2.tokens,
                    u,
                ).contains(f))
        }),
{
    lemma_assert_fact(net, sc, s, f, v);
    let s2 = step(net, sc, s, Op::Assert(f, v));
    assert forall|t: TokenId| #[trigger] s.tokens.contains_key(t) implies tuple(s2.tokens, t)
        == tuple(s.tokens, t) && !tuple(s.tokens, t).contains(f) by {
        lemma_tuple_ext(net, s, s2.tokens, t);
        lemma_sound(net, s, t);
        let x = tuple(s.tokens, t);
        if x.contains(f) {
            let j = choose|j: int| 0 <= j < x.len() && x[j] == f;
            assert(s.wm.contains_key(x[j]));
        }
    }
    assert forall|u: TokenId| #[trigger] s2.tokens.contains_key(u) implies (!s.tokens.contains_key(
        u,
    ) <==> tuple(s2.tokens, u).contains(f)) by {
        if !s.tokens.contains_key(u) && !tuple(s2.tokens, u).contains(f) {
            let x = tuple(s2.tokens, u);
            lemma_sound(net, s2, u);
            lemma_is_match_frame(net, s.wm, f, v, x);
            let t = lemma_complete(net, s, x);
            lemma_unique(net, s2, t, u);
        }
    }
}

/// Retraction removes exactly the tokens whose fact tuple mentions the
/// retracted fact and leaves every other token untouched.
pub proof fn theorem_retract_delta<V>(net: Net<V>, sc: Sched, s: St<V>, f: FactId)
    requires
        net_wf(net),
        sched_ok(sc),
        inv(net, s),
        s.wm.contains_key(f),
    ensures
        ({
            let s2 = step(net, sc, s, Op::Retract(f));
            &&& inv(net, s2)
            &&& s2.wm == s.wm.remove(f)
            &&& forall|t: TokenId| #[trigger]
                s2.tokens.contains_key(t) <==> (s.tokens.contains_key(t) && !tuple(
                    s.tokens,
                    t,
                ).contains(f))
            &&& forall|t: TokenId| #[trigger]
                s2.tokens.contains_key(t) ==> s2.tokens[t] == s.tokens[t]
        }),
{
    lemma_retract_fact(net, sc, s, f);
}

// ---------------------------------------------------------------------------
// Non-vacuity
// ---------------------------------------------------------------------------
pub proof fn lemma_fresh_exists(s: Set<nat>)
    ensures
        exists|x: nat| !s.contains(x),
{
    if forall|x: nat| s.contains(x) {
        let r = Set::<nat>::range(0, s.len() + 1);
        assert(r.subset_of(s));
        vstd::set_lib::lemma_len_subset(r, s);
    }
}

/// The scheduler hypothesis is satisfiable (so the theorems are not vacuous):
/// `Set::to_seq` is a valid iteration order and "least unused id" a valid
/// fresh-key supply.
pub proof fn lemma_sched_satisfiable() -> (sc: Sched)
    ensures
        sched_ok(sc),
{
    let sc = Sched {
        ord: |c: nat, s: Set<nat>| s.to_seq(),
        fresh: |c: nat, s: Set<nat>| choose|x: nat| !s.contains(x),
    };
    assert forall|c: nat, s: Set<nat>| #[trigger] (sc.ord)(c, s).no_duplicates() by {
        s.lemma_to_seq_no_duplicates();
    }
    assert forall|c: nat, s: Set<nat>, x: nat| #[trigger] (sc.ord)(c, s).contains(x)
        <==> s.contains(x) by {
        s.lemma_to_seq_to_set_id();
        s.to_seq().to_set_ensures();
    }
    assert forall|c: nat, s: Set<nat>| !s.contains(#[trigger] (sc.fresh)(c, s)) by {
        lemma_fresh_exists(s);
    }
    sc
}

/// A concrete two-join chain `(a ?x) (a ?y)` whose joins share one alpha
/// memory: after asserting a single fact `7`, the second beta memory holds
/// the self-join tuple `[7, 7]` (exactly once). This exercises the subtle
/// path in `assert_fact` where the new fact must be joined with a token that
/// was itself created by this assertion.
pub proof fn example_shared_alpha_self_join<V>(root: TokenId, v: V) {
    let sc = lemma_sched_satisfiable();
    let net = Net::<V> {
        n: 2,
        alphas: Set::<nat>::empty().insert(0),
        alpha_of: |k: nat| 0nat,
        alpha: |a: nat, g: FactId, d: V| true,
        test: |k: nat, d: Seq<V>, e: V| true,
        neg: false,
        neg_alpha: 0,
        neg_test: |d: Seq<V>, e: V| true,
    };
    let ops = seq![Op::Assert(7nat, v)];
    lemma_init(net, root);
    let s0 = init(net, root);
    lemma_assert_fact(net, sc, s0, 7, v);
    let s = run(net, sc, s0, ops);
    assert(ops.drop_first() =~= Seq::<Op<V>>::empty());
    reveal_with_fuel(run, 2);
    assert(s == step(net, sc, s0, ops[0]));
    assert(s.wm == Map::<FactId, V>::empty().insert(7, v));
    theorem_incremental_equals_declarative(net, sc, root, ops);
    let x = seq![7nat, 7nat];
    assert(x.take(0) =~= Seq::<FactId>::empty());
    assert(is_match(net, s.wm, x));
    assert(matches_k(net, s.wm, 2).contains(x));
    assert(beta_tuples(s, 2).contains(x));
    let t = choose|t: TokenId| #[trigger] s.mem[2].contains(t) && tuple(s.tokens, t) == x;
    assert(s.mem[2].contains(t) && tuple(s.tokens, t) == x);
    // ... exactly once, with bindings [v, v]
    assert forall|t2: TokenId| #[trigger]
        s.mem[2].contains(t2) && tuple(s.tokens, t2) == x implies t2 == t by {}
    assert(data_of(s.wm, x) =~= seq![v, v]);
    assert(s.tokens[t].data == seq![v, v]);
}

/// `(a ?x) (not (a ?y&:(= ?y (+ ?x 1))))` after asserting facts `1 -> 10`
/// and `2 -> 11`: the negative node's memory holds the match `[2]` but not
/// `[1]`, and the token for `[1]` is blocked by exactly fact `2`.
pub proof fn example_negation(root: TokenId) {
    let sc = lemma_sched_satisfiable();
    let net = Net::<int> {
        n: 1,
        alphas: Set::<nat>::empty().insert(0),
        alpha_of: |k: nat| 0nat,
        alpha: |a: nat, g: FactId, d: int| true,
        test: |k: nat, d: Seq<int>, e: int| true,
        neg: true,
        neg_alpha: 0,
        neg_test: |d: Seq<int>, e: int| e == d[0] + 1,
    };
    let ops = seq![Op::Assert(1nat, 10int), Op::Assert(2nat, 11int)];
    lemma_init(net, root);
    let s0 = init(net, root);
    lemma_assert_fact(net, sc, s0, 1, 10);
    let s1 = step(net, sc, s0, ops[0]);
    lemma_assert_fact(net, sc, s1, 2, 11);
    let s = step(net, sc, s1, ops[1]);
    assert(ops.drop_first().drop_first() =~= Seq::<Op<int>>::empty());
    reveal_with_fuel(run, 3);
    assert(s == run(net, sc, s0, ops));
    let wm = Map::<FactId, int>::empty().insert(1nat, 10int).insert(2nat, 11int);
    assert(s.wm == wm);
    theorem_incremental_equals_declarative(net, sc, root, ops);
    let x1 = seq![1nat];
    let x2 = seq![2nat];
    assert(x1.take(0) =~= Seq::<FactId>::empty());
    assert(x2.take(0) =~= Seq::<FactId>::empty());
    assert(data_of(wm, x1) =~= seq![10int]);
    assert(data_of(wm, x2) =~= seq![11int]);
    assert(is_match(net, wm, x1));
    assert(is_match(net, wm, x2));
    assert(no_blocker(net, wm, data_of(wm, x2))) by {
        assert forall|g: FactId| !#[trigger] nmatch(net, wm, data_of(wm, x2), g) by {
            if wm.contains_key(g) {
                assert(g == 1 || g == 2);
            }
        }
    }
    assert(nmatch(net, wm, data_of(wm, x1), 2));
    assert(neg_matches(net, wm).contains(x2));
    assert(!neg_matches(net, wm).contains(x1));
    assert(neg_tuples(net, s).contains(x2));
    assert(!neg_tuples(net, s).contains(x1));
    assert(matches_k(net, wm, 1).contains(x1));
    assert(beta_tuples(s, 1).contains(x1));
    let t = choose|t: TokenId| #[trigger] s.mem[1].contains(t) && tuple(s.tokens, t) == x1;
    assert(s.blocked.contains_key(t));
    assert forall|g: FactId| #[trigger] s.blocked[t].contains(g) <==> g == 2 by {
        assert(s.blocked[t].contains(g) <==> nmatch(net, wm, data_of(wm, x1), g));
        if nmatch(net, wm, data_of(wm, x1), g) {
            assert(g == 1 || g == 2);
        }
    }
}

/// The same network after asserting `1 -> 10`, `2 -> 11` and retracting fact
/// `2`: retracting the only blocker of `[1]` unblocks it (its pass-through
/// is back in the negative node's memory), and no token mentions fact `2`.
/// This exercises the retraction cascade and `apply_negative_retraction`.
pub proof fn example_negation_retract(root: TokenId) {
    let sc = lemma_sched_satisfiable();
    let net = Net::<int> {
        n: 1,
        alphas: Set::<nat>::empty().insert(0),
        alpha_of: |k: nat| 0nat,
        alpha: |a: nat, g: FactId, d: int| true,
        test: |k: nat, d: Seq<int>, e: int| true,
        neg: true,
        neg_alpha: 0,
        neg_test: |d: Seq<int>, e: int| e == d[0] + 1,
    };
    let ops = seq![Op::Assert(1nat, 10int), Op::Assert(2nat, 11int), Op::Retract(2nat)];
    theorem_incremental_equals_declarative(net, sc, root, ops);
    let s = run(net, sc, init(net, root), ops);
    reveal_with_fuel(wm_run, 4);
    assert(ops.drop_first().drop_first().drop_first() =~= Seq::<Op<int>>::empty());
    let wm = Map::<FactId, int>::empty().insert(1nat, 10int);
    assert(wm_run(Map::<FactId, int>::empty(), ops) =~= wm);
    assert(s.wm == wm);
    let x1 = seq![1nat];
    let x2 = seq![2nat];
    assert(x1.take(0) =~= Seq::<FactId>::empty());
    assert(data_of(wm, x1) =~= seq![10int]);
    assert(is_match(net, wm, x1));
    assert(!is_match(net, wm, x2)) by {
        assert(!wm.contains_key(x2[0]));
    }
    assert(no_blocker(net, wm, data_of(wm, x1))) by {
        assert forall|g: FactId| !#[trigger] nmatch(net, wm, data_of(wm, x1), g) by {
            if wm.contains_key(g) {
                assert(g == 1);
            }
        }
    }
    // [1] passes the negative node again; [2] is gone from memory 1.
    assert(neg_matches(net, wm).contains(x1));
    assert(neg_tuples(net, s).contains(x1));
    assert(!matches_k(net, wm, 1).contains(x2));
    assert(!beta_tuples(s, 1).contains(x2));
    assert(beta_tuples(s, 1).contains(x1));
    let t = choose|t: TokenId| #[trigger] s.mem[1].contains(t) && tuple(s.tokens, t) == x1;
    assert(s.unblocked.contains_key(t) && !s.blocked.contains_key(t));
}

} // verus!
