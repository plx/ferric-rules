# Benchmarks

Benchmarks follow Rust conventions and live in individual crate `benches/` directories.

## Main benchmark suite

The `ferric-rules` facade crate contains the primary benchmark suite covering the full
engine lifecycle (create, load, run, reset).

**Run the benchmarks:**

```sh
just bench engine
```

This runs `engine_bench` in the release profile; the other names are those of the
files in `crates/ferric-rules/benches/`. For the benchmarks of another crate, use
`bazel run --config=release //crates/ferric-rules-ffi:capi_bench -- --bench`.
`cargo bench` works too and uses the same optimizations.

**Criterion HTML reports** are written to `target/criterion/` and can be opened in
any browser:

```sh
open target/criterion/report/index.html
```

**Test mode** (verifies benchmarks execute without running full measurement):

```sh
bazel test //crates/ferric-rules:engine_bench_smoke_test
```

Each retained engine workload checks its expected rule firings, completion, and
useful final facts or output before Criterion starts timing. Compilation and
snapshot workloads also check subsequent rule behavior. The oracle uses the same
generated source or preparation function as the measured iteration; expected
results come from a simple model of the workload. Filtering a benchmark skips
its oracle as well as its measurement. Snapshot checks require `--features serde`.

Use smoke tests only as correctness evidence. Measurements and comparisons come
from release-profile runs and Criterion's actual median estimates.

## Allocation and agenda diagnostics

Run the probe as a separate process, outside Criterion. Add `-- --steps` to
include every observed agenda length on standard error.

```sh
cargo run --quiet -p ferric-rules --release --features serde --example allocation_probe
```

The example alone installs a counting allocator. Its tab-separated standard
output lists requests for allocation, zeroed allocation and reallocation,
their total and the sum of requested bytes on the calling thread. A reallocation
counts its entire new size. These values describe requests. They cannot tell
you the live or peak memory footprint, physical bytes copied or elapsed time.
Compare the same workload, compiler, target and features across fresh processes.

- `load` loads generated source into a fresh engine. `run` executes after its
  first reset. `reset` clears that completed state and reasserts the inputs.
  `run_after_reset` executes the same program again on the same engine.
- `load_reset_run` counts engine creation, load, the first reset and execution
  together in a separate sample, as in the churn and Manners benchmarks.
- `traverse_10k` measures the first and second host calls on unchanged facts.
- `count-rows_N` and `select-rows_N` measure those same two calls on
  10,000 rows with N hits, for N = 0, 100, 5,000 and 10,000. The first
  returns a length and the second returns the addresses. Both include parsing
  the call. The result stays live through the end of each sample.
- `equality_*` measures the first and repeated existential queries described
  below. The probe adds a case that first matches on the second outer row
  one row beyond the 4,096-row limit for the temporary map.
- `indexed_N_G` measures the first, second and third calls to `(query 1)`
  on N items in G groups. The 32,768 and 32,769 cases straddle the
  retention limit. Compare the second and third calls to see the cost of
  preparing the index on unchanged facts.
- Engine creation is outside all other counters. Source generation, checking
  answers and printing reports are always outside. At startup a known allocation
  between two no-op samples checks that the counter works and clears between phases.

The agenda report on standard error comes from a separate engine. It records
`agenda_len()` before each single firing and checks the ordered facts with
public indices, output, firing count, diagnostics and completion against the
uninterrupted run. An activation that waits for five firings can contribute
five to the sum. Use this measure to understand the sizes of agendas that
the engine encounters. It cannot count distinct insertions.

### Sibling matches and live bytes

Run the same example with `--siblings` for a separate TSV report. It
compares Manners with the [request controls](#manners_bench) at 16, 32,
64 and 128 inputs, under depth and breadth.

```sh
cargo run --quiet -p ferric-rules --release --features serde --example allocation_probe -- --siblings
```

Row zero covers the reset including the root token. Each later row covers
one firing. Counts of events are per row. Counts of live objects describe
the end of that row.

- `born` and `removed` count token identities. `descendants` counts the
  removed tokens that also lost their parent. `tokens` counts live tokens.
- `created`, `cancelled` and `fired` count distinct activations.
  `pending` is the remaining queue length. `negative` counts pending
  activations whose token comes from a negative node.
- `widths` lists sibling counts greater than one for each distinct pair of
  parent token and owner node. The empty prefix at the root is excluded.
  `withdrawn_widths` lists such groups removed with their parent.
  `repeated_births` counts new members beyond the first in each live
  group, including all new members if an older member survives.
- `payload` sums the sizes of the live token and activation structs and
  any spilled recency capacity. The inputs bind at most two scalar fields
  per token. Indexes, slot capacity and allocator overhead are excluded.
- `token_bytes` counts repeated parent and owner fields within the live
  groups. For siblings reaching the same rule through plain positive joins,
  `terminal_repeats` counts the activations beyond the first and
  `terminal_bytes` adds their common rule, salience, complexity and prefix
  recency fields. These estimates assume free grouping and no padding.
  Each individual identity, match, ordering position and final recency
  tag must still be represented.
- `live` and `peak` track outstanding requested heap bytes at the end of
  each step and the high water mark during that step. Row zero includes
  engine creation, load and reset. `full_peak` repeats the peak over an
  uninterrupted lifecycle including destruction. These samples use separate
  engines with inspection and reporting outside the measurement. Successful
  reallocations replace the old size with the new one. The probe checks
  that destruction returns the count to zero. These numbers exclude the
  input source, stack, allocator overhead and any temporary copy internal
  to a reallocation.

The controlled rules withdraw old matches before adding new ones. The
probe compares live identities across each boundary, then checks their
cumulative births against the saved token and agenda clocks. A match
created and withdrawn within one step or an extra token clock tick
invalidates the sample. Keep the probe limited to programs satisfying
those checks. Every run compares the full ordered agenda, chosen rule and
token, facts, output and diagnostics with an ordinary execution. It also
checks the next random draw against a seeded engine that consumed one
draw per activation, including cancellations, and repeats after reset.

## Benchmark inventory

### engine_bench

| Benchmark | What it measures |
|-----------|-----------------|
| `engine_create` | Bare engine construction cost |
| `load_and_run_simple` | Full pipeline: create + load + reset + run (3 facts, 1 rule) |
| `load_and_run_chain_4` | Full pipeline with 4-step rule chain |
| `reset_run_simple` | Reset + run cycle (3 facts, 1 rule) — no compilation |
| `reset_run_20_facts` | Reset + run with 20 facts, 1 rule — alpha throughput |
| `reset_run_negation` | Reset + run with negation patterns |
| `reset_run_join_3` | Reset + run with 2-pattern join (3 entity pairs) |
| `reset_run_retract_3` | Reset + run with retract actions (3 facts consumed) |
| `compile_template_rule` | Parser + loader only (template + rule, no execution) |
| `lifecycle_load_reset_run_{100,1000}` | Load, reset, consume N facts and assert N results |
| `lifecycle_reset_run_{100,1000}` | The same verified workload with compilation excluded |
| `lifecycle_load_only_{100,1000}` | Load the same source into a fresh, empty engine |
| `lifecycle_reset_only_{100,1000}` | Reset after one complete consume run |
| `lifecycle_run_only_{100,1000}` | Run once from a freshly loaded and reset engine |

The three isolated cases use one engine per iteration. Criterion prepares the
engine before the clock starts and drops the engine and returned value after it
stops. The reset sample includes clearing the previous results and activating
all N inputs. The run sample includes retraction and assertion. Each case checks
two complete reset/run cycles outside timing, including N firings, all `done`
facts in descending input order, no surviving items, no action diagnostics and
an empty follow-up run.

The original full lifecycle includes engine creation and destruction. The
combined reset/run case reuses a loaded engine across iterations. Measure
those windows directly. Adding the isolated medians cannot reconstruct them.

### compile_bench

| Benchmark | What it measures |
|-----------|-----------------|
| `compile_{10r_5t,50r_10t,100r_20t,200r_30t,500r_50t,2000r_100t}` | Load R rules over T templates into a new engine; no reset or run |
| `online_rule_install/{100,1000}_wmes/{1,10}_rules` | Install rules after working memory is populated |

### waltz_bench

Simplified Waltz line-labeling benchmark. Labels edges in a scene graph based
on junction types (L, T, fork). Exercises template matching, `modify`, and
negation over template slots.

| Benchmark | What it measures |
|-----------|-----------------|
| `waltz_5_junctions` | Full pipeline with 5-junction scene |
| `waltz_20_junctions` | Full pipeline with 20-junction scene |
| `waltz_50_junctions` | Full pipeline with 50-junction scene |
| `waltz_100_junctions` | Full pipeline with 100-junction scene |
| `waltz_5_junctions_run_only` | Reset + run only (no compilation) |

### manners_bench

Simplified Manners seating benchmark. Seats N guests at a table subject to
the constraint that adjacent guests must have different hobbies. Exercises
template matching, multi-pattern joins, `test` CE with `neq`, negation, and
retraction cycles.

| Benchmark | What it measures |
|-----------|-----------------|
| `manners_8_guests` | Full pipeline with 8 guests |
| `manners_16_guests` | Full pipeline with 16 guests |
| `manners_32_guests` | Full pipeline with 32 guests |
| `manners_64/manners_64_guests` | Full pipeline with 64 guests (reduced sample size) |
| `manners_128/manners_128_guests` | Full pipeline with depth ordering, plus separate `_breadth`, `_lex` and `_mea` variants |
| `manners_8_guests_run_only` | Reset + run only (no compilation) |
| `requests/{Separate,Shared}/{Depth,Breadth}/{32,64,128}` | Full lifecycle for positive joins with independent or competing offers |

Both request programs start with N offers and fire N times. Separate
requests each match just the offer with the same ID. One shared request
matches every offer. Choosing one withdraws the request, cancels the
other N−1 alternatives, and issues another request until N choices have
been made. Each control checks the entire sequence of choices through
two resets before timing. The Manners checks also validate the exact
guest order, unique seats and different hobbies at adjacent seats.

A wide group of guest matches can occur earlier in a rule than the
condition that creates an activation. For the first seat, each guest
matches the count separately. For subsequent seats a negative condition
checks whether that guest already has a seat. Count the direct positive
matches and the pending activations separately when comparing Manners
with the shared request control.

Run `cargo test -p ferric-rules --features serde --test bench_workloads siblings`
to check the ordered agenda before each seating choice, withdrawal of
one offer, a change of strategy, snapshot restoration, partial-match
limits and resumption in a module that starts out of focus.

### Evaluator control frames

`evaluator_bench` includes named counted loops at 1,000–100,000 iterations and
`eval_control_frames/{unnamed_10000,nested_100x100,conditional_10000,progn_1000}`.
The named loops under `eval_loop/eval_loop_*` include engine creation, load,
reset, execution and drop. `eval_loop/reset_run_100000` reuses the loaded rule.
The control frames time reset plus execution. The `cold/` cases repeat the
nested and conditional inputs with the full lifecycle. Each checks the sum
through two resets and verifies quiescence before timing. The allocation probe
uses the same sources for the 100,000-step loop and all four control frames.

### Evaluator callables

The unprefixed cases under `eval_callables` in `evaluator_bench` time reset and
1,000 calls per iteration. A model checks the sum for each workload, including
a small deffunction called directly and through
`funcall`, both paths through a deffunction with 50 assignments, a generic with 40
methods, and a chain of five methods. The cost of a call should not depend on the
size of the skipped branch. The positive input leaves the sum at 500,500.
The negative input adds twice the integers from 0 through 49 to each
argument and yields 1,949,500.

`first/` measures execution of one call immediately after load and reset.
`warm_one/` times the same rule after a previous execution and reset, both
outside the measurement. Subtracting the latter from the former estimates
the cost of all lazy setup on the first firing, including translation. Small
differences can be lost in run-to-run variation.
`load/` measures loading the 1,000-call source into a fresh engine.
For the direct call, mixed control and both paths through the long branch,
`cold_one/` and `cold/` time a full lifecycle with one or 1,000 calls
respectively. All windows use the same rule and result assertion. The
call count changes only the loop bound.

`eval_effects/*` runs 1,000 `modify` calls, or `retract` and `assert` pairs, whose
slot values are expressions. They run in a rule's actions and, for `modify`, in a
deffunction. The last fact's slots are checked against the loop bounds.

### Expression invocation sweep

`eval_sweep/first` times the first firing on a freshly loaded and reset rule
for 2, 8, 32, 128, 512 and 1,000 invocations. The single-invocation window
is under `eval_callables/first`. Each series uses the same increment or
50-assignment function as above. The `deffunction_mixed` control combines
arithmetic with a global write. Its sum depends on exactly one write per call.

`eval_sweep/cold` adds full load, reset, execution and drop at 8 and 128 calls
and at 1 through 512 counted loop iterations. For the small and large named
loops and the three counted control frames, `first` and `warm` measure one
firing. Only the warm window executes the region once before the final reset.
Both exclude setup, reset and drop.

In `serialization_bench`, `eval_restore` saves a CBOR snapshot after one
execution and a reset. The saved engine has one pending activation. The
`only` window measures deserialization and drop. The `run` window includes
the pending firing. Both verify the first restored run and a second run
after reset outside measurement.

### Shared-value and query workloads

`join_strings_{100,1000}` and `join_nested_multifields_{100,1000}` load three
relations with one fact per integer key. They join on that key while carrying
UTF-8 strings or nested multifields through bindings into result facts. The
oracle checks every key and payload, including ordered-assert multifield splicing.
They do not claim support for structural multifield equality as a join key.

`query_bench` uses the public fact inspection API to count and sum each category
of template facts. `api_query_load_*` includes load/reset; `api_query_scan_*`
measures repeated host-side scans. The expected categories, counts, and sums are
checked outside timing.

`rhs_query_product_*` is a `do-for-all-facts` in a rule whose predicate rejects
every pair of two templates. `expression_query_*` calls result queries from a
deffunction: `find_all_10k` selects 1% of 10,000 facts, `any_product_100x100`
rejects every pair, and `find_all_wide_1k` scans facts with 100-field multislots.

`expression_query_find_all_10k_first` and `expression_query_find_all_10k_repeat`
both evaluate `(query 7)` through `Engine::eval_str`, including parsing the call
and returning the integer count. The first case prepares a fresh loaded and
reset engine outside each sample. The repeat case makes one untimed call and
keeps the same 10,000 facts for all subsequent calls. Neither times engine
destruction. Each call has a fresh return value, independent of rule refraction
or a stored answer fact. Before timing, both cases check repeated counts of 100
and an absent group with count zero across two resets. The original unsuffixed
case still times one rule firing and assertion of an answer on a fresh reset.

`query_outer_100x100` tests only the first member of a two-template
product. The first and repeat cases return all 10,000 addresses of the
5,000 qualifying pairs in order. Both include parsing `(query 50)` and
materializing the result. The repeat case warms the engine with one call.
`reject_all` is a warm call with limit zero, and `cold` includes engine
creation, loading, reset, one half-selective query and engine destruction.
An untimed check compares every public fact index with the expected sequence,
including after a change of limit and a second reset.

`query_count_10k` scans 10,000 integer IDs with a variable upper bound.
The repeat cases return counts of 0, 100, 5,000 and 10,000 after one
warmup call. The address controls return the empty and full multifields.
The first-call and cold cases count every row. The cold case also includes
engine creation, load, reset and destruction. The untimed checks compare
every count and ordered address before and after reset.

`query_equality` asks whether any two integers from two templates are equal.
The disjoint cases put 4, 8, 16, 25, 100, 400 or 800 facts on each side.
Matching cases replace one inner key so just the first, second or last
tuple matches. At 8, 100, 400 and 4,096 rows the `row_end` and `second_outer`
cases match on the last tuple of the first row and the first tuple of
the second row. The latter includes building a table for one probe.
The 100-row disjoint program is the same as the existing
`expression_query_any_product_100x100` rule's query. These cases measure
one call through `eval_str`, including any temporary table construction,
lookup and destruction. Only the two `cold_*` cases include engine creation,
load, reset and destruction. Repeated calls and a second reset must yield
the expected 0 or 1 with an empty agenda, no output and no action diagnostics.

`query_index` uses 10,000 items partitioned by integer group, as in the
10k result query. The final number in each name is the number of groups.
2, 10 and 100 groups give 50%, 10% and 1% matches. All calls include
parsing the expression through `eval_str`.

- `first` and `second` time just the indicated count on a fresh engine.
  The first call is outside the second timer. Any index construction on
  the second call is inside it. `repeat`, `addresses` and `miss` measure
  a count, a full address result or an absent group after two counts.
- `batch_K` times the first K counts on freshly reset inputs. `cold_K`
  also includes engine creation, load, reset and destruction. The calls
  alternate groups 1 and 0 to exercise reuse across keys. Compare batch
  and cold medians directly at each K to find the break-even range.
- `change_K` starts with an extra item and two untimed counts. Each sample
  retracts the last item by handle, appends its replacement in the other
  group and performs K counts. The number of live facts stays at 10,001.

The untimed check compares counts and every public index in assertion
order on both sides of a reset, including a missing group and repeated
replacements. It requires an empty agenda, no output and no diagnostics.

### Comparability after correctness repairs

The September 2026 oracle preparation exposed invalid historical workloads:

- Manners retained its initial zero counter and could assign every guest seat 1.
  The initial rule now retracts that counter; every seat and adjacent hobby is checked.
- Constraint-negation repeated category/status pairs, allowing fact deduplication
  to cap working memory at 60 facts. A unique id now preserves the stated input size.
- Churn and negation now use explicit template slots for their empty-slot patterns;
  forall uses a matching task pattern as its consequent, replacing the failing
  `forall`/`test` combination.
- The historical `do-for-all-facts` query action halted with an evaluation error.
  It is retired from timing; the host API replacement has distinct benchmark names.
- The old deffunction sum stopped at unsupported local `bind`. It now uses
  a supported global accumulator with distinct `eval_defun_global_sum_*` names.
- Several template-result workloads halted at RHS assertions. Successful
  `run().unwrap()` alone did not establish successful execution; the oracles now
  reject `ActionError` and missing or incomplete results.

Do not compare old timings that skipped this work with repaired benchmarks.
Apply workload and necessary semantic fixes to a common base before measuring
implementation changes. A failing oracle invalidates that workload's timing.

### Owned template fact capture

`cargo bench -p ferric-rules-runtime --bench template_registry_bench -- owned_template_fact`
measures public owned-fact reads at 8 and 64 slots. Before timing, each workload
checks all values, retracts the source, reasserts the captured fact, and checks the
recaptured values. The measured read includes the owned fact's allocation and
destruction and retention of its template definition.

## Adding new benchmarks

1. Add your benchmark functions to `crates/ferric-rules/benches/engine_bench.rs`, or
   create a new `[[bench]]` entry in `crates/ferric-rules/Cargo.toml` for a separate file.
2. Register new benchmark functions in the `criterion_group!` macro at the bottom
   of the file.
3. Keep benchmarks focused on stable, representative workloads so regressions are
   easy to detect.
4. Before timing, verify expected firings and useful final state outside the timed
   region, using the same source and preparation helpers. Check execution's halt
   reason as well as its `Result`.

## Measurement Protocol

See `benches/PROTOCOL.md` for the full measurement protocol, including environment
guidance and anti-flake recommendations.

## C ABI consumer overhead

`cargo bench -p ferric-rules-ffi --bench capi_bench` uses the same release/LTO
profile as the engine suites. `-- --test` runs untimed correctness oracles.
At 100 and 1,000 input items, `capi/lifecycle` includes create/load/reset/run,
owned typed fact reads, output copies, and native destruction; `capi/read_output`
measures those reads and copies against a prepared engine. ABI functions are
called through black-boxed function pointers so LTO cannot inline away the
boundary. This measures the C substrate used by hosts, not Python's GIL or
Swift scheduling overhead.

Before timing, the shared operations must produce N firings, 2N facts, exactly
N selected integer/string pairs and output labels, and an owned missing-fact
error. The lifecycle oracle inspects returned copies after RAII has freed the
engine. Every handle is uniquely owned and freed once on the invoking thread,
so the benchmark source works unchanged on the confined baseline and the
transferable candidate. Use identical source, sizes, features, sampling, and
profile for comparisons; no benchmark numbers come from smoke runs.

### Independent-memory retraction

`cargo bench -p ferric-rules --bench cascade_bench -- retract_independent_memories`
varies independent negative, NCC, and exists rules from 1 to 512. Compilation is
excluded; the timed operation resets the engine, retracts all parent facts, and
runs to quiescence. Reset still includes assertion/matching work. Untimed oracles
check initial firings and result values, parent cleanup, and refiring after a
parent is reinserted. The separate independent-negative scaling gate excludes
compilation and assertion setup to isolate destructive cleanup.

### Withdrawing a shared fact

`cascade_bench` includes `gate_withdrawal/{siblings,overlap,sparse}/{256,1024}`.
Each measurement retracts one fact from an engine with a full agenda. The
siblings share that fact at the root. Overlap also matches it at every leaf.
The sparse control gives each row its own gate, so one activation goes away.
The checks run the survivors, put the gate back and verify the complete set
of results. Setup, checking and engine destruction are excluded from timing.

### Host boundary controls

The runtime `template_registry_bench` includes `host_assert_retract_{1,8}_fields`
for checked public assertions and retractions, and
`host_first_sparse_export/{1000,100000}` for the first read of one fact near the
end of an otherwise unexported arena. Sparse-read setup and engine destruction
are excluded with `iter_batched_ref`; target values and stable identities are
checked before timing. These complement the owned-template capture controls.

### Dormant module focus

`module_bench` includes `module_dormant_focus/{Depth,Breadth,Lex,Mea}/{128,512,2048}`.
Each case resets and runs a focused module while a higher-salience dormant module
retains one activation per input fact. Untimed oracles check firing counts, exact
output order, retained dormant matches, and quiescence. The scaling gate measures
execution after setup to catch repeated scans of the dormant agenda.

### Agenda keys with long recency lists

The core `storage_indices_bench` target includes `agenda_long_basis` for depth,
breadth, LEX and MEA. Every activation has 24 recency tags, with absent and
out-of-order tags after the newest one. The `cycle` cases add 1,024 activations,
cancel every fourth token and drain the rest. Input construction and cloning
stay outside the timer. The `cancel` cases time only those cancellations with
256 or 1,024 entries after a focus miss has built the per-rule index. Each
case checks the full remaining order and the indexes outside the timer.

The 128-guest Manners group exercises cancellation in a complete program.
The original `manners_128_guests` uses depth. The `_breadth`, `_lex` and
`_mea` variants change only the strategy. Before timing, each checks the guest
at every seat, the firing count and quiescence.

The `agenda_salience` group holds 1,024 activations at one, two or 1,024
distinct priorities. The measured operation includes queuing, cancelling
every fourth token and popping the rest. The untimed check sorts by
priority and uses the expected tie order for each strategy. Recencies are
empty and rule specificities are equal, so only depth breaks ties newest first.

### Small ordered memberships

`storage_indices_bench` includes `beta_membership_sizes/{1,2,3,32,1024}`. It times
cold beta membership construction, traversal, and removal, covering both sides
of the inline promotion threshold and larger-set controls. Untimed oracles check
duplicates, remove/reinsert order, and complete reclamation.

### Reading an earlier binding

`storage_indices_bench` includes `token_parent_walk/{one_3,two_9,two_21,five_21,sparse_21}`.
It builds 512 chains level by level. The first word names the number of bound
values per level and the number gives the depth. The sparse case keeps two
values per level and removes 15 of every 16 chains before timing. Each iteration
reads the last field of the root from every surviving leaf. Untimed checks
verify those values, the complete fact order, live counts and reverse indexes.

### Cascade traversal stacks

`storage_indices_bench` includes `token_cascade_stack/{chain_32,fanout_4,fanout_32}`.
Setup is excluded; timed work removes the cascade. Untimed oracles compare exact
LIFO traversal against the original vector algorithm and check complete removal.
