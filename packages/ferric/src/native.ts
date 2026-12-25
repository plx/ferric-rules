/**
 * Loads the native napi-rs addon and re-exports its public surface.
 *
 * The version-checking loader is bundled in `native/`. In a source checkout it
 * resolves the locally built addon; in an npm install it resolves the exact
 * platform-specific optional dependency declared by this package.
 *
 * The native module must be loaded via `require()` because napi-rs produces
 * a CommonJS module that binds a `.node` native addon.
 */

import { resolve } from "node:path";
import { convertNativeError } from "./types";
import type { Fact, FactId, FactIdInput } from "./types";
import type { WireFactAddress, WireInstanceName, WireSymbol } from "./wire";

// ---------------------------------------------------------------------------
// Native class type declarations
// (The real runtime types come from the loaded native module; these
// declarations let TypeScript understand the shape without importing .d.ts
// files that may not exist during type-checking in CI.)
// ---------------------------------------------------------------------------

/** Native FerricSymbol constructor interface. */
export interface NativeFerricSymbolConstructor {
  new (value: string): NativeFerricSymbol;
}

/** A native FerricSymbol instance. */
export interface NativeFerricSymbol {
  readonly value: string;
  toString(): string;
  valueOf(): string;
  /** The tagged form that `JSON.stringify` writes. */
  toJSON(): WireSymbol;
}

/** Native FerricInstanceName constructor interface. */
export interface NativeFerricInstanceNameConstructor {
  new (value: string): NativeFerricInstanceName;
}

/** A native FerricInstanceName instance; `value` omits the brackets. */
export interface NativeFerricInstanceName {
  readonly value: string;
  toString(): string;
  valueOf(): string;
  /** The tagged form that `JSON.stringify` writes. */
  toJSON(): WireInstanceName;
}

/**
 * Native FerricFactAddress constructor interface. Engines create these values;
 * the constructor rebuilds them on the receiving side of a worker message.
 */
export interface NativeFerricFactAddressConstructor {
  new (index: number | null): NativeFerricFactAddress;
}

/** A native FerricFactAddress instance; `index` is `null` for `<Dummy Fact>`. */
export interface NativeFerricFactAddress {
  readonly index: number | null;
  toString(): string;
  /** The tagged form that `JSON.stringify` writes. */
  toJSON(): WireFactAddress;
}

/** Native Engine constructor interface. */
export interface NativeEngineConstructor {
  new (options?: { strategy?: number; encoding?: number; maxCallDepth?: number; maxPartialMatches?: number; maxSplitAttempts?: number }): NativeEngine;
  fromSource(source: string, options?: { strategy?: number; encoding?: number; maxCallDepth?: number; maxPartialMatches?: number; maxSplitAttempts?: number }): NativeEngine;
  fromSnapshot(data: Buffer, format?: number): NativeEngine;
  fromSnapshotFile(path: string, format?: number): NativeEngine;
}

/** Shape of a native Engine instance. */
export interface NativeEngine {
  load(source: string): void;
  loadFile(path: string): void;
  assertString(source: string): FactId[];
  assertFact(relation: string, ...fields: unknown[]): FactId;
  assertTemplate(templateName: string, slots: Record<string, unknown>): FactId;
  retract(factId: FactIdInput): void;
  getFact(factId: FactIdInput): Fact | null;
  facts(): Fact[];
  findFacts(relation: string): Fact[];
  getFactSlot(factId: FactIdInput, slotName: string): unknown;
  run(limit?: number): { rulesFired: number; haltReason: number };
  step(): { ruleName: string } | null;
  halt(): void;
  reset(): void;
  clear(): void;
  readonly factCount: number;
  readonly isHalted: boolean;
  readonly agendaSize: number;
  readonly currentModule: string;
  readonly focus: string | null;
  readonly focusStack: string[];
  rules(): Array<{ name: string; salience: number }>;
  templates(): string[];
  modules(): string[];
  getGlobal(name: string): unknown | null;
  setFocus(moduleName: string): void;
  pushFocus(moduleName: string): void;
  getOutput(channel: string): string | null;
  clearOutput(channel: string): void;
  pushInput(line: string): void;
  readonly diagnostics: string[];
  clearDiagnostics(): void;
  serialize(format?: number): Buffer;
  saveSnapshot(path: string, format?: number): void;
  close(): void;
  [Symbol.dispose](): void;
}

// ---------------------------------------------------------------------------
// Native module loading
// ---------------------------------------------------------------------------

// eslint-disable-next-line @typescript-eslint/no-require-imports
const requireFn: NodeRequire = require;

function loadNativeModule(): Record<string, unknown> {
  const thisDir = __dirname;

  // __dirname is packages/ferric/dist/, so ".." goes to packages/ferric/.
  const bundledPath = resolve(thisDir, "..", "native", "index.js");

  try {
    return requireFn(bundledPath) as Record<string, unknown>;
  } catch (error) {
    throw new Error(
      `[ferric] Could not load native addon through ${bundledPath}. ` +
      `Cause: ${String(error)}`,
      { cause: error },
    );
  }
}

const nativeModule = loadNativeModule();

// ---------------------------------------------------------------------------
// Error-converting proxy for the native Engine
// ---------------------------------------------------------------------------

/**
 * Wraps a native Engine class so that all method calls, property accesses,
 * and static factory methods convert napi-rs errors into the correct
 * FerricError subclass. Uses a Proxy on instances to intercept calls.
 */
function wrapEngineWithErrorConversion(RawEngine: NativeEngineConstructor): NativeEngineConstructor {
  // Instance handler: wrap method calls and getter accesses.
  const instanceHandler: ProxyHandler<NativeEngine> = {
    get(target, prop, receiver) {
      // A-005: Support Symbol.dispose, delegating to close().
      if (prop === Symbol.dispose) {
        return function () {
          try {
            target.close();
          } catch (err) {
            throw convertNativeError(err);
          }
        };
      }

      let value: unknown;
      try { value = Reflect.get(target, prop, target); }
      catch (error) { throw convertNativeError(error); }
      if (typeof value === "function") {
        return function (this: unknown, ...args: unknown[]) {
          try {
            return value.apply(target, args);
          } catch (err) {
            throw convertNativeError(err);
          }
        };
      }
      return value;
    },
  };

  class WrappedEngine {
    constructor(...args: ConstructorParameters<NativeEngineConstructor>) {
      try {
        const instance = Reflect.construct(RawEngine, args);
        return new Proxy(instance, instanceHandler);
      } catch (err) {
        throw convertNativeError(err);
      }
    }

    // Every engine this class hands back (from `new`, `fromSource`, and the
    // snapshot factories) is a Proxy whose target is a raw native engine, so
    // its prototype chain contains `RawEngine.prototype` but not
    // `WrappedEngine.prototype`. Without a custom `Symbol.hasInstance`,
    // `engine instanceof Engine` would be `false`. Delegate the identity check
    // to the native class so the proxies are recognized as `Engine` instances,
    // matching the behavior of the previous constructor-Proxy implementation.
    static [Symbol.hasInstance](value: unknown): boolean {
      return value instanceof RawEngine;
    }

    static fromSource(
      source: string,
      options?: { strategy?: number; encoding?: number; maxCallDepth?: number; maxPartialMatches?: number; maxSplitAttempts?: number },
    ): NativeEngine {
      try {
        return new Proxy(RawEngine.fromSource(source, options), instanceHandler);
      } catch (err) {
        throw convertNativeError(err);
      }
    }

    static fromSnapshot(data: Buffer, format?: number): NativeEngine {
      try {
        return new Proxy(RawEngine.fromSnapshot(data, format), instanceHandler);
      } catch (err) {
        throw convertNativeError(err);
      }
    }

    static fromSnapshotFile(path: string, format?: number): NativeEngine {
      try {
        return new Proxy(RawEngine.fromSnapshotFile(path, format), instanceHandler);
      } catch (err) {
        throw convertNativeError(err);
      }
    }
  }

  // Preserve the public class name "Engine". The constructor-Proxy this class
  // replaced forwarded `.name` to the native class (whose name is "Engine"),
  // so keep it stable for tooling and error messages that read `Engine.name`.
  Object.defineProperty(WrappedEngine, "name", { value: "Engine", configurable: true });

  return WrappedEngine as unknown as NativeEngineConstructor;
}

/**
 * The native Engine class exported by the napi-rs addon.
 *
 * This is the synchronous engine. All methods execute on (and block) the
 * calling thread. Use EngineHandle for async worker-backed access that keeps
 * the event loop free.
 *
 * All methods are wrapped with error conversion — napi-rs errors are
 * converted to the correct FerricError subclass.
 */
export const Engine = wrapEngineWithErrorConversion(
  nativeModule["Engine"] as NativeEngineConstructor
);

/**
 * The native FerricSymbol class exported by the napi-rs addon.
 *
 * Construct explicit CLIPS symbols with `new FerricSymbol("foo")`.
 * Plain strings are mapped to CLIPS *strings* (quoted), not symbols.
 */
export const FerricSymbol = nativeModule["FerricSymbol"] as NativeFerricSymbolConstructor;

/**
 * The native FerricInstanceName class exported by the napi-rs addon.
 *
 * `new FerricInstanceName("widget")` is the CLIPS instance name `[widget]`.
 * Ferric has no object system, so no instance needs to exist.
 */
export const FerricInstanceName = nativeModule[
  "FerricInstanceName"
] as NativeFerricInstanceNameConstructor;

/**
 * The native FerricFactAddress class exported by the napi-rs addon.
 *
 * Engines return it where a rule stored a fact address (`?f <- (...)`). It is
 * output only: passing it to `assertFact` or `assertTemplate` is rejected.
 * `index` is display metadata, not a `FactId`.
 */
export const FerricFactAddress = nativeModule[
  "FerricFactAddress"
] as NativeFerricFactAddressConstructor;
