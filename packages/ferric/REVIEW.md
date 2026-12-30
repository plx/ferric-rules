# Review instructions: `packages/ferric` (`@ferric-rules/node`)

These checks add to the root `REVIEW.md` for changes under this directory. The
normative contract is `docs/typescript-binding-normative-contract.md`, and it
wins over the code and the other `docs/typescript-binding-*.md` files. "§" below
refers to its sections.

## Treat as Important

- **Run batching** (`batchedRun` in `src/worker.ts`, duplicated in
  `src/pool-worker.ts`).
  - The first chunk calls native `run()`, and later chunks call `__continueRun`.
  - After `LimitReached`, check in this order (§5.1): the caller's exhausted
    limit (LimitReached), then a host abort (partial `HaltRequested`), then
    `isHalted` (`HaltRequested`).
  - A host abort never calls native `halt()` (§7.1).
  - `run({ limit: 0 })` really calls native `run(0)` (§5 item 5).
- **Send rollback.** Every `postMessage` made after a pending entry is
  registered needs a try/catch that rolls back exactly that entry
  (`this.pending.get(id) === entry` in `EngineHandle`, `slot.pending` in
  `EnginePool.dispatchRequest`) and rejects the returned Promise with the exact
  thrown value.
  - A send failure rejects the returned Promise and never escapes as a
    synchronous throw (§8.1 item 2).
  - Request IDs and the round-robin cursor are never rewound.
  - A pool send failure stays local to its request (§8.1).
- **`EngineHandle` lifecycle.**
  - `close()` returns one shared Promise and rejects every pending request, even
    if `terminate()` fails (§4.2).
  - A worker `error` or `exit`, including exit code 0, rejects all pending work.
  - A failed `create()` terminates the worker exactly once, awaits it, then
    rejects with the original error object.
- **`EnginePool` faults and close.**
  - The first unexpected worker error or exit becomes the pool's immutable
    failure.
  - Work on the failed slot rejects exactly once. Nothing is respawned or
    replayed.
  - Later admissions reject before any round-robin or ID allocation
    (§4.3.6–4.3.9).
  - `close()` shares one Promise, rejects queued work, and waits for admitted
    `do` callbacks and in-flight work.
- **`do` leases.**
  - A lease exclusively holds a whole worker slot.
  - Leases are admitted FIFO per slot, and proxy calls are serialized.
  - The `AsyncLocalStorage` reentrancy guard wraps the whole
    `Promise.resolve(fn(proxy))` in `src/engine-pool.ts`. Narrowing it lets a
    returned thenable's `then` reenter the same pool and deadlock behind its own
    lease.
  - Every proxy method passes `withActiveLease` before validation or allocation.
    Precedence is: inactive proxy, then failed slot, then closed, then
    `AbortError` (§7.3).
- **Backpressure.**
  - Capacity is counted per selected slot, across the root queue, waiting leases
    and the lease-private queue.
  - Overflow returns a rejected Promise with `EnginePoolQueueFullError` and
    never retries on another slot.
  - The capacity check runs after the lifecycle, abort and validation gates and
    before any bookkeeping (§4.5).
- **Values crossing the worker boundary.**
  - Outbound values go through `toWire` and then `fromWireToNative`, and results
    come back through `toWire` and then `fromWire`.
  - Symbols, instance names and fact addresses come back as class instances,
    strings stay strings, and fact IDs stay `bigint`.
  - Conformance-matrix rows: B-002, B-004, B-012, D-008 and E-010.
- **Snapshot buffers.** Copy into an owned `ArrayBuffer` before transferring.
  Transferring `buf.buffer` directly detaches the caller's `Buffer`, and for a
  pooled `Buffer` it makes `postMessage` throw `DataCloneError`.
- **Error reconstruction** (`src/native.ts`, `reconstructError` in
  `engine-handle.ts` and `engine-pool.ts`).
  - Errors thrown by property access are converted too: `Reflect.get` stays
    inside the try.
  - `instanceof Engine` and `Engine.name === "Engine"` keep working.
  - Registry names map back to their classes, `AbortError` maps to
    `DOMException`, and unknown names become `FerricError` with code and message
    preserved (§6.2).
  - `EnginePoolQueueFullError` stays out of `ERROR_REGISTRY`.
- **Packaging and loading.**
  - `exports` stays `"."` plus `"./package.json"`, and `files` stays `dist/`
    plus `native/` (§2).
  - `optionalDependencies` lists exactly the packages in `native/targets.json`,
    each pinned to the exact package version (§9).
  - The native version check runs before any engine is exposed.
  - Each Linux target names exactly one libc.
  - Flag any new native-addon lookup that resolves outside the package
    directory. The one existing lookup, for a checkout build, depends on
    `development-addon.js`, which must stay out of the tarball.
- **Node version floor.** `engines` is `>=22`, but CI runs only the 22.x release
  in `bazel/node.MODULE.bazel`. A runtime API added after Node 22.0 passes CI and
  still breaks the floor, unless `engines`, contract §2, the README, the API doc
  and the CI version all change together.
- **Failed-create cause.** When `terminate()` also fails,
  `attachCreateCleanupCause` in `src/engine-handle.ts` attaches that failure as
  `cause` whenever it can define or redefine an own configurable `cause` on the
  primary `Error`, and folds an existing cause into an `AggregateError`. Cleanup
  never wraps or replaces the primary: a frozen error, a non-configurable own
  `cause` or a non-`Error` primary becomes the rejection unchanged (§4.2 item 6,
  matrix D-010).
- **Send rollback completeness.** Besides deleting the exact pending entry, an
  owned pool rollback decrements the slot's in-flight count exactly once,
  removes the request's abort listener, wakes pending-drain waiters, and then
  continues the lease-private or root FIFO. A queued entry's capacity unit was
  already reclaimed at dequeue and must not be reclaimed again. `EngineHandle`
  send failures also remove the `run` abort listener (§8.1 items 3, 5 and 7,
  §4.5 item 10).
- **Replaceable signal hooks.** `signal.addEventListener` is user code and can
  reenter the pool. `evaluate` and proxy `run` install their listener only after
  the capacity gate, then reapply the lifetime, closed, terminal, abort and
  capacity gates before allocating an ID (`sendToSlot` / `sendOnLease` in
  `src/engine-pool.ts`). A queued entry enters its FIFO before its dequeue
  listener is registered. If registration throws while the entry is still
  queued, it is removed, reclaimed and rejected with the thrown value (§4.5
  items 7 and 9).

## Always check

- **Contract changes.** Update the conformance-matrix row (ID, validation,
  status), the test-spec inventory, `docs/typescript-binding-api.md` and the
  README in the same PR. A new A–E requirement needs an ID and at least one test
  whose title contains that ID. CI no longer enforces that mapping, so grep the
  test titles.
- **Mirrored code changes in pairs.**
  - `worker.ts` ↔ `pool-worker.ts`: batching, dispatch, buffer transfer and
    error payloads.
  - `engine-handle.ts` ↔ `engine-pool.ts`: `reconstructError` and send rollback.
  - Method lists: `NativeEngine` ↔ worker dispatch ↔ `EngineHandle` ↔
    `pool-worker.ts` / `EngineProxy` / `makeProxy` ↔ the API doc.
- **Version bumps** move all of these together:
  - the Cargo workspace version, which the addon reports through
    `nativePackageVersion`;
  - `crates/ferric-rules-napi/package.json` and `packages/ferric/package.json`;
  - every `optionalDependencies` pin;
  - both `package-lock.json` files.
- **`scripts/test-node-package-artifact.mjs`** must keep its coverage.
  - It installs offline into a consumer directory outside the checkout, with an
    empty cache.
  - It exercises CommonJS, ESM, dynamic import, Node16/NodeNext type resolution
    and the worker path, and asserts the version and the `__continueRun` privacy
    check.
  - It places a sentinel at `node_modules/crates/ferric-rules-napi/` and asserts
    that the loader never opens it, with and without the platform package.
  - Flag anything that weakens these. It also reads
    `examples/embedding/launch-selection.clp`.
- **Tests.**
  - Use the deterministic seams from `docs/typescript-binding-test-spec.md`, not
    sleeps.
  - Subprocess tests exit naturally, with no `process.exit()` or `unref()`.
  - Conformance adapters read results from the engine and never report
    constants.
- **Dependency changes.** Bazel reads `pnpm-lock.yaml`, which `pnpm import`
  derives from `package-lock.json`. `npm_lock_test` fails when they do not lock
  the same packages, or when `package.json` asks for others;
  `scripts/update-dependencies.sh` has the command to run.
- **What CI does not check.**
  - The package has no ESLint or Prettier.
  - Runtime and package test files are not type-checked: `tsx` strips types.
  - Only linux-x64-gnu loading is exercised.

  Review these by reading the code.
- **Coverage gate.** `//packages/ferric:coverage_test` needs every line,
  branch and function of the shipped JavaScript covered in one test process.
  Excluding a shipped file, lowering a threshold or adding a
  `node:coverage` ignore comment weakens it. A new test file joins it through
  `test/conformance/coverage-entrypoint.test.ts`.

## Evidence required

- **Ordering or race claims** about the pool or the handle must spell out the
  event and microtask interleaving and the contract clause it violates. The
  contract fixes precedence deliberately (§7.3, §8.1).
- **Leak claims** (listeners, workers, pending entries) must show the path that
  leaves the resource behind.
- **Node-compatibility claims** must name the API and the Node version that
  introduced it.
- **"Missing test" claims** require grepping the test titles for the matrix ID
  first.
