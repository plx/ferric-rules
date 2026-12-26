# TypeScript Binding Conformance Matrix

Date: 2026-04-11
Updated: 2026-08-09 (FR-NODE-011 bounded pool backpressure)

Companion documents:
- [TypeScript Binding Architecture (Revised)](typescript-binding-architecture.md)
- [TypeScript Binding Normative Contract (Revised)](typescript-binding-normative-contract.md)
- [TypeScript Binding Test Specification (Revised)](typescript-binding-test-spec.md)

## Purpose
This matrix converts the API spec into executable conformance requirements.

Each item is:
- Normative (`MUST`)
- Testable (type-level and/or runtime)
- Traceable (spec reference + remediation linkage)

## Status Legend
- `PASS`: Verified conformant by the current conformance suite.
- `FAIL`: Verified non-conformant in the 2026-04-11 audit.
- `UNKNOWN`: Not yet verified by direct probe.

## Normative Clarifications (Resolved Ambiguities)

| Decision ID | Clarification |
|---|---|
| `N-01` | `Engine.run(limit)` and `EngineHandle.run({limit})` interpret `limit` as: omitted/`undefined` => unlimited, `0` => zero firings, positive integer => maximum firings. |
| `N-02` | `EvaluateRequest.limit` keeps documented convenience behavior: `0` or omitted => unlimited. |
| `N-03` | `EnginePool.do(..., { signal })` rejects with `AbortError` if abort wins before the pool observes callback settlement. In-flight proxy `run` operations use the same logical-run batching and out-of-band host-cancellation mechanism as `EngineHandle.run`; N-14 defines proxy admission and accepted-work effects. |
| `N-04` | `EnginePool.close()` must stop accepting new requests and wait for already-dispatched requests to settle before worker teardown. |
| `N-05` | Worker symbol wire format is canonicalized as `{ __type: "FerricSymbol", value: string }` at the TS layer. |
| `N-06` | Public library API exports concrete `Engine` and `FerricSymbol` classes (not optional exports). |
| `N-07` | Fact IDs have one canonical output representation, `FactId = bigint`; ID-taking APIs additionally accept only legacy safe-integer `number` values through `FactIdInput`. This is separate from CLIPS integer values and run counts/limits. |
| `N-08` | A worker-backed run starts one fresh logical run and uses continuation for later chunks. Absent host cancellation it matches synchronous fired count, halt reason, halted state, agenda, and diagnostics, including exact batch-boundary halts. Caller-limit exhaustion has synchronous precedence over a pending boundary halt. |
| `N-09` | Host abort is an out-of-band worker outcome. Existing APIs retain their partial `HaltRequested` projection, but the worker does not call native `halt()` merely to represent host cancellation; every later public run starts fresh. |
| `N-10` | `EnginePool.do` acquires a FIFO, slot-wide exclusive lease before callback invocation. The callback's proxy serializes calls in invocation order. Normal settlement is the pool's registered reaction to the returned Promise: callback-pre-registered reactions remain within the lease, accepted calls drain before release, and the proxy is invalid before `do` delivers the callback outcome. The lease does not roll back state. Same-pool `do`/`evaluate`/`close` reentry rejects, other-pool calls remain allowed, and `close` waits for an admitted callback. N-14 closes proxy admission on abort without shortening this lease. |
| `N-11` | The first unexpected EnginePool Worker `error` or pre-termination `exit` establishes one pool-wide terminal failure whose exact error identity cannot be replaced. The pool does not respawn or replay: all work assigned to the failed slot rejects once with that failure, its counters/listeners/waiters are reconciled, and future pool admission fails before dispatch. Work already accepted by another healthy slot, including its FIFO and active-lease owner work, may finish. Ordinary response errors and close-triggered exits do not poison the pool. A failed-slot fault rejects proxy work but does not forcibly settle arbitrary JavaScript in an admitted `do` callback. |
| `N-12` | `EnginePool.create` defaults to one Worker only when `threads` is omitted or `undefined`; every explicit count must be a safe integer in the inclusive range `1..64`. Counts are not coerced or clamped, and there is no override. An invalid count throws `RangeError` synchronously before `create` returns a Promise or constructs a Worker. |
| `N-13` | Every registered main-to-Worker request send is transactional through `postMessage` acceptance. If the send throws while the exact entry is still owned, Ferric removes that entry and its request listener, restores its in-flight unit, wakes waiters, and rejects with the exact thrown value. A prior synchronous settlement wins by entry identity. The failure is request-local: no handle/pool poisoning, termination, respawn, replay, ID or round-robin rewind, or lease release; pool dispatch continues the applicable FIFO. Pool initialization instead rejects creation and tears down unpublished Workers. Successful root-dispatch listener cleanup remains FR-NODE-006, proxy admission follows N-14, and concurrent close sharing remains FR-NODE-010. |
| `N-14` | A `do` proxy request is accepted when its final lifetime/slot/signal gate passes immediately before request-ID allocation; the signal is gated before validation and rechecked after preprocessing. Calls accepted before abort—including lease-private queued calls—retain FIFO order, their own response/send/terminal outcome, and possible state effects. If abort beats pool-observed callback settlement, the outer `do` promptly rejects with `new DOMException("The operation was aborted", "AbortError")`; every later active-proxy method returns that rejection before validation, ID/accounting/listener/queue/post. Abort does not preempt the callback or release its N-10 lease: callback settlement plus accepted-call drain releases exactly once. Callback settlement first wins over later abort. Proxy gate precedence is inactive lifetime error, active failed-slot exact error, active closed error, then active-running abort; an accepted send retains N-13 first-settlement, and an accepted run retains N-09's partial `HaltRequested` projection. |
| `N-15` | `EnginePool.create` exposes `queueCapacity`, defaulting to `1024` waiting entries per slot and accepting only nonnegative safe integers (including normalized zero). One selected slot shares that budget across queued root requests, queued lease admissions, and lease-private owner requests; dispatched work and the admitted callback/lease do not count. Work that must wait on a full selected slot rejects, without another-slot scan, wait, retry, replay, round-robin rewind, ID/lease/accounting allocation, queue mutation, or Worker post. Existing lifecycle/cancellation/validation gates win before capacity admission. An already-full rejection installs no listener; if the replaceable cooperative-listener hook for `evaluate` or proxy `run` synchronously admits nested work, Ferric rechecks every gate and current capacity before ID allocation, lets the nested work linearize first, and removes any transient listener when the outer call rejects. A finally accepted signaled root request or waiting lease reserves its structural FIFO unit before its replaceable dequeue-listener hook; hook-time abort or registration failure reclaims it, while an earlier hook-driven dispatch/admission/terminal/close outcome wins without double settlement or stale listener. Structural dequeue/removal otherwise owns capacity reclamation, with N-14's accepted-owner abort exception and N-13's no-double-reclaim send rule. Synchronous detached `metrics()` snapshots report the configured per-slot limit plus aggregate and stable per-slot queued, in-flight, and queue-full rejection counts through callback, failure, and close states. |

## Release Gates

A release is conformant only if all are true:
1. All `FAIL` items are remediated to `PASS`.
2. No `UNKNOWN` remains in sections A-E.
3. Type conformance examples compile under strict mode.
4. Runtime conformance suite runs non-zero tests.

## Conformance Matrix

### A) Public API and Type Surface

| ID | Requirement (`MUST`) | Validation | Spec Ref | Related Remediation | Status |
|---|---|---|---|---|---|
| `A-001` | Public export `Engine` is a concrete class value, not `undefined \| class`. | `tsc --strict` on `new Engine()` from package entrypoint. | API: Engine class | TSB-002 | PASS |
| `A-002` | Public export `FerricSymbol` is a concrete class value. | `tsc --strict` on `new FerricSymbol("x")`. | Value types | TSB-002 | PASS |
| `A-003` | `ClipsValue` includes `FerricSymbol` in public API types. | Type assertion: `const v: ClipsValue = new FerricSymbol("x")`. | Value types | TSB-002 | PASS |
| `A-004` | Public enums are regular TS enums in the package-facing API (no `const enum` in public `dist/index.d.ts` surface). | Inspect generated public d.ts and compile consumer sample. | Implementation notes (enum guidance) | TSB-002 | PASS |
| `A-005` | `Engine` supports `[Symbol.dispose](): void` for `using`. | Runtime check + `using` integration test on supported Node. | Engine lifecycle + examples | TSB-006 | PASS |
| `A-006` | `EngineHandle` and `EnginePool` support `[Symbol.asyncDispose](): Promise<void>`. | Runtime `await using` test. | EngineHandle/Pool lifecycle | TSB-006 | PASS |
| `A-007` | Public declarations export `FactId = bigint` and `FactIdInput = FactId \| number`; all fact-ID producer, snapshot, and consumer signatures use them consistently. | Strict type assertions against sync, handle, and pool surfaces. | Fact identifier representation | FR-NODE-001 | PASS |
| `A-008` | The usage examples in the API reference and the package README compile unchanged. | Extract every fence that imports `@ferric-rules/node` and compile it as a strict NodeNext module against `dist/index.d.ts`. | Contract section 2.2 | - | PASS |

### B) Value Conversion and Fact Shape

| ID | Requirement (`MUST`) | Validation | Spec Ref | Related Remediation | Status |
|---|---|---|---|---|---|
| `B-001` | JS `FerricSymbol` input works in sync `Engine.assertFact` / `assertTemplate`. | Runtime assertion + rule match test. | Value conversion JS->CLIPS | TSB-001 | PASS |
| `B-002` | JS `FerricSymbol` input works in `EngineHandle` and `EnginePool` operations. | Runtime assertion via worker-backed APIs. | Worker serialization + value conversion | TSB-001 | PASS |
| `B-003` | CLIPS symbol values returned via sync `Engine` are `FerricSymbol` instances. | Assert `instanceof FerricSymbol` on fact/global output. | Value conversion CLIPS->JS | TSB-001 | PASS |
| `B-004` | CLIPS symbol values returned via worker-backed APIs are reconstructed as `FerricSymbol` values (not `{}` / untyped objects). | Assert shape/class for `facts/getFact/getGlobal/evaluate`. | Worker serialization/reconstruction | TSB-001 | PASS |
| `B-005` | `string` maps to CLIPS string, not symbol. | Rule discrimination test (`"red"` vs `red`). | Value types note | TSB-001 | PASS |
| `B-006` | `boolean` maps to CLIPS symbols `TRUE/FALSE`. | Assert facts and inspect returned symbol values. | JS->CLIPS table | TSB-001 | PASS |
| `B-007` | Integers in safe range return JS `number`; outside safe range return `bigint`. | Boundary tests around `2^53-1`. | Integer representation section | TSB-001 | PASS |
| `B-008` | `assertString` returns all asserted fact IDs. | Assert multi-fact string and verify length/IDs. | Engine API | TSB-001 | PASS |
| `B-009` | `Fact` shape conforms: ordered facts have `relation+fields`, template facts have `templateName+fields` and slot map when applicable. | Snapshot structural assertions. | Result types (`Fact`) | TSB-001 | PASS |
| `B-010` | Sync `Engine` emits every fact ID as `bigint` and round-trips IDs below, at, and above `2^53-1` through every accepting API without loss. | Native conversion boundaries plus high-generation assert/get/retract subprocess. | Fact identifier representation + N-07 | FR-NODE-001 | PASS |
| `B-011` | Every sync fact-ID consumer accepts `bigint` and legacy safe numbers, while rejecting unsafe numbers, negative/out-of-range bigints, and other types with targeted errors. | Input-kind and boundary matrix for `retract`, `getFact`, and `getFactSlot`. | Fact identifier representation + N-07 | FR-NODE-001 | PASS |
| `B-012` | CLIPS fact addresses are returned as `FerricFactAddress` values by sync and worker-backed APIs, including inside multifields and for `<Dummy Fact>`, and are rejected as fact input. | Runtime assertion for `facts`/`findFacts`/`getGlobal`/`evaluate` output and for `assertFact`/`assertTemplate` input. | Value conversion CLIPS->JS | #464 | PASS |
| `B-013` | `JSON.stringify` writes `FerricSymbol`, `FerricInstanceName` and `FerricFactAddress` as their canonical tagged objects, alone and inside facts and multifields; parsed symbols and instance names are accepted as fact input. | Compare the JSON text of each class, of sync and worker-backed fact fields, slots and nested multifields; assert the parsed values again. | Contract section 3.5 | #524 | PASS |
| `B-014` | `assertFact("p")` and `evaluate` use the relation that the current module sees, `findFacts("p")` reads those of all modules, and `A::p` names that of module `A`. An unknown module, and a plain name of which only another module has a relation, fail with their error classes. | Assertions and lookups by plain and qualified name in a program where two modules have a relation of one name, in sync and worker-backed APIs. | Contract section 4.1 | #525 | PASS |

### C) Error Mapping and Hierarchy

| ID | Requirement (`MUST`) | Validation | Spec Ref | Related Remediation | Status |
|---|---|---|---|---|---|
| `C-001` | Parse failures surface as `FerricParseError` (sync and worker-backed). | Trigger parse error and assert `instanceof`, `.name`, `.code`. | Error hierarchy | TSB-003 | PASS |
| `C-002` | Compile failures surface as `FerricCompileError`. | Trigger compile error and assert class/code. | Error hierarchy | TSB-003 | PASS |
| `C-003` | Runtime/fact/template/slot/module/encoding/serialization failures map to documented subclasses. | One targeted case per class. | Error hierarchy | TSB-003 | PASS |
| `C-004` | Worker response error payload contains stable `name`, `code`, `message` used for reconstruction. | Inspect worker responses via harness. | Worker protocol | TSB-003 | PASS |
| `C-005` | Unknown worker errors degrade to base `FerricError` with preserved code/message. | Inject synthetic unknown error payload. | Error hierarchy | TSB-003 | PASS |
| `C-006` | Selected-slot queue overflow rejects with exported `EnginePoolQueueFullError extends FerricError`: name `EnginePoolQueueFullError`, code `FERRIC_POOL_QUEUE_FULL`, exact message `EnginePool queue is full`, and readonly `capacity`, `queued`, and `slotIndex` rejection-snapshot fields. The scheduler-local class is not reconstructed through the Worker `ERROR_REGISTRY`. | Fill a deterministic slot, assert class/prototype/name/code/message/fields and Promise-only rejection across root, lease-admission, and proxy paths; inspect the public entrypoint and registry boundary. | EnginePool bounded backpressure + N-15 | FR-NODE-011 | PASS |

### D) EngineHandle and Worker Protocol

| ID | Requirement (`MUST`) | Validation | Spec Ref | Related Remediation | Status |
|---|---|---|---|---|---|
| `D-001` | `EngineHandle.create({source})` performs load + reset. | Rules available immediately after creation. | EngineHandleOptions | TSB-008 | PASS |
| `D-002` | `EngineHandle.create({snapshot})` restores from snapshot. | Snapshot round-trip and rule presence check. | EngineHandleOptions | TSB-008 | PASS |
| `D-003` | `source` and `snapshot` are mutually exclusive; passing both throws argument error. | Construct with both and assert rejection. | EngineHandleOptions | TSB-008 | PASS |
| `D-004` | `run({signal})` rejects immediately with `AbortError` if already aborted. | Pre-aborted signal test. | Cancellation semantics | TSB-004 | PASS |
| `D-005` | `run({signal})` abort during execution returns a partial result with `HaltReason.HaltRequested` without calling native `halt()` merely to represent host cancellation. | Long-running rule plus abort; deterministic worker seam asserts no native-halt call. | Cancellation semantics + N-09 | FR-NODE-002 | PASS |
| `D-006` | `run({limit: 0})` follows `N-01`: it fires zero rules but starts a fresh native run that clears the previous halt request and diagnostics. | Compare sync `Engine` and `EngineHandle`, including post-halt/diagnostic state. | Engine run contract + N-01 | FR-NODE-002 | PASS |
| `D-007` | Buffer snapshot transfer across worker boundary functions correctly. | `serialize()` and `fromSnapshot` path via worker. | Worker protocol (Buffer transfer) | TSB-001 | PASS |
| `D-008` | `EngineHandle` preserves `FactId` bigint values through structured clone in responses and ID-taking requests. | High-generation worker assert/get/retract round-trip. | Worker boundary + N-07 | FR-NODE-001 | PASS |
| `D-009` | `EngineHandle.run` uses one fresh chunk followed by continuation chunks and is observationally equivalent to synchronous execution at halt boundaries `1`, batch size, batch size + 1, and twice batch size. | Compare total/result, halted state, agenda, diagnostics, exact-limit precedence, and a later fresh run; D-005 covers cancellation between chunks. | Logical-run batching + N-08/N-09 | FR-NODE-002 | PASS |
| `D-010` | Once Worker construction succeeds, every rejected `EngineHandle.create()` clears its initialization bookkeeping and registered listeners, invokes and awaits `terminate()` exactly once before rejecting, and preserves the primary failure by identity. A termination failure is attached when cleanup can define or redefine an own writable/configurable cause property on the primary `Error`; attachment is best-effort when that descriptor update is rejected and for non-`Error` primaries because identity takes precedence. Successful initialization transfers the live Worker unchanged. Pre-Worker validation and Worker-constructor throws own no Worker; ordinary request-send rollback is D-011 and concurrent public close barriers remain FR-NODE-010. | Real invalid-source subprocess exits naturally with active resources back at baseline; injected source/snapshot protocol failures, synchronous init send failure, delayed/rejected termination, replaceable/immutable/locked-cause primary failures, duplicate terminal signals, constructor/pre-spawn failures, and successful construction controls. | EngineHandle failed-create ownership | FR-NODE-004 | PASS |
| `D-011` | An ordinary `EngineHandle` request whose `postMessage` throws applies N-13: it rejects its Promise with the exact thrown value after exact-entry pending rollback and, for `run`, request-owned abort-listener removal. A prior synchronous settlement wins. The handle retains its Worker, shared listeners, and forward-only request IDs, and a later valid request can succeed. Handle initialization remains D-010. | Force an uncloneable ordinary request and injected ordinary/run send throws; assert Promise-only exact-identity rejection, pending and abort-listener baselines before observation, unchanged Worker listeners/termination state, no ID reuse, successful later request, and response/error/exit-before-throw first-settlement controls. | Worker protocol + N-13 | FR-NODE-008 | PASS |

### E) EnginePool Semantics

| ID | Requirement (`MUST`) | Validation | Spec Ref | Related Remediation | Status |
|---|---|---|---|---|---|
| `E-001` | `EnginePool.create(..., {threads})` defaults to `1` when omitted. | Behavioral check with one-worker queueing. | EnginePool API | TSB-004 | PASS |
| `E-002` | `evaluate()` performs `reset -> assert -> run -> collect facts/output`. | Stateful contamination test across calls. | EnginePool evaluate contract | TSB-004 | PASS |
| `E-003` | `evaluate(..., {signal})` rejects immediately if already aborted. | Pre-aborted signal test. | Cancellation semantics | TSB-004 | PASS |
| `E-004` | `evaluate` queued-and-aborted requests reject with `AbortError` when dequeuable. | Single-thread queue test with abort while waiting. | Cancellation semantics | TSB-004 | PASS |
| `E-005` | `evaluate` in-execution abort uses out-of-band batched cancellation and retains the partial `HaltRequested` projection without a synthetic native halt. | Long-running evaluation plus abort; deterministic seam asserts no native-halt call. | Cancellation semantics + N-09 | FR-NODE-002 | PASS |
| `E-006` | `do(..., {signal})` rejects when abort wins before callback settlement (per `N-03`); E-016 defines proxy admission and accepted-work effects. | Abort during callback/proxy operations; expect rejection. | Cancellation semantics + N-03 | TSB-004 | PASS |
| `E-007` | `EngineProxy` operation semantics match documented subset. | Signature/runtime parity checks. | EngineProxy interface | TSB-004 | PASS |
| `E-008` | `close()` waits for in-flight requests to settle before teardown (per `N-04`). | Start long run, call close, verify request completion. | EnginePool close contract | TSB-005 | PASS |
| `E-009` | `close()` is idempotent. | Multiple `close()` calls succeed. | EnginePool lifecycle | TSB-005 | PASS |
| `E-010` | `EngineProxy` preserves `FactId` bigint values through pool structured clone in responses and ID-taking requests. | High-generation pool assert/get/retract round-trip. | Worker boundary + N-07 | FR-NODE-001 | PASS |
| `E-011` | Pool `evaluate` and proxy runs preserve one logical run across chunks and match synchronous exact-boundary results and state. | Exercise proxy/direct runs at `1`, batch size, batch size + 1, and twice batch size, plus `evaluate` at an exact batch boundary and after a reset that an error in a condition cut short; compare totals/state/diagnostics, exact-limit precedence, and a later fresh run. E-005 covers cancellation. | Logical-run batching + N-08/N-09 | FR-NODE-002 | PASS |
| `E-012` | A `do` callback exclusively leases its whole worker slot through the pool-observed normal-settlement boundary and accepted-call drain, with per-slot FIFO admission, serial proxy calls, deterministic invalidation before `do` delivers the outcome, no rollback, topology-independent same-pool reentry rejection, and close waiting for admitted callbacks. | One- and multi-thread delayed callbacks across same and different specs; FIFO and parallel-call ordering; callback-pre-registered Promise reaction ordering; fulfillment/rejection release; retained-proxy method table after the `do` barrier; same-pool `do`/`evaluate`/`close` versus other-pool nesting; close during an idle callback gap; seeded randomized-await stress. | EnginePool worker-slot lease + N-10 | FR-NODE-003 | PASS |
| `E-013` | A Worker error or unexpected zero/nonzero exit applies N-11 exactly once: it creates an explicit failed slot, preserves the first terminal failure pool-wide, rejects all work assigned to that slot, removes its owned listeners, reconciles counters and close waiters, forbids respawn/replay, and makes future pool or failed-slot proxy sends fail before bookkeeping or dispatch while previously accepted healthy-slot work remains eligible to finish. | Inject error, zero/nonzero exit, duplicate terminal signals, pending/root-queued/lease-queued failed-slot work, multi-slot healthy accepted work, close races, and retained proxy calls; assert exact rejection identity, single settlement, listener/counter baselines, no replacement Worker, later root admission, or failed-slot post, ordinary response-error survival, expected close-exit behavior, and natural subprocess exit. | EnginePool terminal Worker lifecycle + N-11 | FR-NODE-005 | PASS |
| `E-014` | Pool creation applies N-12 before any Worker side effect: invalid explicit thread counts throw a synchronous `RangeError`, while `1`, `64`, omitted, and `undefined` are accepted. | Direct-call invalid-value table for `NaN`, both infinities, zero, negatives, fractions, safe integers above 64, and unsafe integers; assert no Promise is returned and a Worker-constructor seam records zero calls. Exercise accepted boundaries with deterministic Workers and a timeout-guarded invalid-count subprocess that exits naturally. | EnginePool construction + N-12 | FR-NODE-007 | PASS |
| `E-015` | Every EnginePool initialization, immediate/queued root, and immediate/queued lease send applies N-13. Owned rollback restores pending/in-flight/listener/waiter and lease-call accounting, preserves exact error identity and pool health, and continues the correct FIFO across consecutive failures. It does not poison, replay, reschedule, release a lease, or rewind allocation history. Pool-init failure rejects creation and cleans every unpublished Worker. | Inject throws at every send site plus real uncloneable root/proxy inputs; assert exact Promise rejection, entry/counter/listener/waiter/lease baselines, correct root and lease FIFO progress through consecutive failures, later success, no terminal state/respawn/replay/ID or round-robin rewind, pool-create teardown, close completion, and response/terminal-before-throw first-settlement controls. | Worker protocol + N-13 | FR-NODE-008 | PASS |
| `E-016` | `EnginePool.do` applies N-14 at every cancellation phase. Abort closes only future proxy admission; every request accepted before abort drains with its own outcome, callback settlement still owns one lease release, and no post-abort admission can allocate or dispatch. | Real post-abort mutation reproducer; deterministic preflight, queued admission, admission-race, between-awaits, validation-race, active-native-run, callback-first, abort-first, send/fault precedence, all-proxy-method, retained-proxy, listener/lease-accounting, and seeded race tests. Assert exact `AbortError`/lifetime/terminal phase errors, accepted queued state effects and partial run result, Promise-only rejection, no new ID/accounting/listener/queue/post, release exactly once, and listener baselines. | EnginePool callback cancellation + N-03/N-09/N-10/N-11/N-13/N-14 | FR-NODE-009 | PASS |
| `E-017` | EnginePool bounded admission and metrics apply N-15 exactly: construction validates the finite per-slot limit synchronously; mixed root/lease-private traffic never retains more than the configured waiting count; overflow is prompt, typed, selected-slot-local, and FIFO-neutral; every dequeue, abortable removal, terminal cleanup, close rejection, and synchronous-send path reclaims exactly once; and snapshots remain detached and internally consistent in every lifecycle state. | Test omitted/`undefined` default, zero, valid boundaries, invalid-value/no-Worker construction, capacity+N mixed traffic, RR advancement without cross-slot rescue, guard/validation/abort/overflow precedence, no ID/accounting/queue/post or retained listener on rejection, already-full zero-listener admission, cooperative-listener hook fill/drain revalidation, structural queued-root/lease listener reservation plus abort/registration-throw/removal-retry/dispatch/admission/terminal/close reconciliation, root and owner FIFO, N-14 accepted-owner abort retention, N-13 send rollback, fault/close cleanup, aggregate/per-slot metrics, callback/failed/closed snapshots, a memory-limited public burst subprocess, and deterministic stress. | EnginePool bounded backpressure + N-15 | FR-NODE-011 | PASS |

### F) Lifecycle and Closed-State Behavior

| ID | Requirement (`MUST`) | Validation | Spec Ref | Related Remediation | Status |
|---|---|---|---|---|---|
| `F-001` | `Engine.close()` is idempotent. | Call twice; no throw. | Engine lifecycle | TSB-006 | PASS |
| `F-002` | After `Engine.close()`, all operational methods throw deterministic errors. | Method matrix post-close. | Engine lifecycle | TSB-006 | PASS |
| `F-003` | `EngineHandle.close()` is idempotent and releases worker resources. | Call twice; subsequent calls reject appropriately. | EngineHandle lifecycle | TSB-005 | PASS |
| `F-004` | `EnginePool.close()` prevents new submissions after close. | Call evaluate/do post-close. | EnginePool lifecycle | TSB-005 | PASS |

### G) Packaging and Test Coverage

| ID | Requirement (`MUST`) | Validation | Spec Ref | Related Remediation | Status |
|---|---|---|---|---|---|
| `G-001` | Packed main and exact-version native artifacts install without source or network access and expose the barrel, sync engine, and worker API through CommonJS and dynamic import. | Pack the host tarballs, install them offline with an empty npm cache, create/run/close sync and worker engines, and compare manifest/embedded versions and the facade's exact-version optionalDependencies pins. | Package layout sections; FR-DIST-001 | TSB-009 | PASS |
| `G-002` | Native load failure is explicit at runtime for missing, unsupported, or version-skewed value imports (no silent undefined API surface). | Simulate missing packages, unsupported targets, and metadata/embedded binary version mismatch. | Public API expectations; FR-DIST-001 | TSB-002 | PASS |
| `G-003` | TS binding tests execute non-zero cases in CI/local scripts. | `npm test` should report >0 tests. | Process quality requirement | TSB-009 | PASS |
| `G-004` | Conformance matrix items map to concrete test files and are tracked in CI. | CI config + test manifest check. | This document | TSB-009 | PASS |
| `G-005` | A packed install loads native addons only from the declared optional dependency; the source-checkout lookup is unavailable there. | Install the host tarballs beside a sentinel at the former sibling path and record every opened addon, with and without the platform package. | Contract section 9 | - | PASS |

## Recommended Test Artifact Layout

- `packages/ferric/test/conformance/types/*.ts` for strict type tests (`A-*`).
- `packages/ferric/test/conformance/runtime/sync/*.test.ts` for `Engine` (`B-*`, `C-*`, `F-*`).
- `packages/ferric/test/conformance/runtime/worker/*.test.ts` for `EngineHandle` (`B-*`, `C-*`, `D-*`).
- `packages/ferric/test/conformance/runtime/pool/*.test.ts` for `EnginePool` (`B-*`, `C-*`, `E-*`).
- `packages/ferric/test/conformance/package/*.test.ts` for packaging/load behavior (`G-*`).

Each test should include the matrix ID in its title, for example `E-004 queued evaluate abort rejects`.

## Implementation Plan Tie-In

Recommended remediation sequence aligned with risk:
1. `A-001` / `A-002` / `A-003` / `B-002` / `B-004` / `C-*`
2. `C-006` / `D-003` / `D-006` / `D-009` / `D-010` / `D-011` / `E-004` / `E-006` / `E-008` / `E-011` / `E-012` / `E-013` / `E-015` / `E-016` / `E-017`
3. `A-005` / `F-*`
4. `G-*` hardening and CI gating
