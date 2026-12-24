"use strict";

const { existsSync } = require("node:fs");
const { resolve } = require("node:path");

const targets = require("./targets.json");
const packageMetadata = require("../package.json");
const {
  detectRuntimeTarget,
  selectDeclaredTarget,
} = require("./runtime-target");

const expectedVersion = packageMetadata.version;
const detectedRuntime = detectRuntimeTarget();
const detectedTarget = selectDeclaredTarget(targets, detectedRuntime);

function formatCause(error) {
  return String(error);
}

function verifyBindingVersion(binding, source) {
  if (
    binding === null ||
    typeof binding !== "object" ||
    typeof binding.nativePackageVersion !== "function"
  ) {
    throw new Error(
      `[ferric] Native addon from ${source} does not expose ` +
        "`nativePackageVersion()`. Reinstall matching Ferric packages.",
    );
  }

  const actualVersion = binding.nativePackageVersion();
  if (actualVersion !== expectedVersion) {
    throw new Error(
      `[ferric] Native addon version mismatch: JavaScript package is ` +
        `${expectedVersion}, but ${source} contains ${String(actualVersion)}. ` +
        "Install @ferric-rules/node and its native package at the same version.",
    );
  }
}

// Only a source checkout has development-addon.js, which names the locally
// built addon. The npm tarball omits it, so a packed install looks for an addon
// only in its declared platform package.
function developmentAddonPath() {
  const resolver = resolve(__dirname, "..", "development-addon.js");
  return existsSync(resolver) ? require(resolver) : undefined;
}

function loadNativeBinding() {
  const developmentBinary = developmentAddonPath();
  let developmentError;
  if (developmentBinary !== undefined && existsSync(developmentBinary)) {
    try {
      const binding = require(developmentBinary);
      verifyBindingVersion(binding, developmentBinary);
      return binding;
    } catch (error) {
      developmentError = error;
    }
  }

  try {
    const nativeMetadata = require(
      `${detectedTarget.packageName}/package.json`,
    );
    if (nativeMetadata.version !== expectedVersion) {
      throw new Error(
        `package metadata reports ${String(nativeMetadata.version)}`,
      );
    }

    const binding = require(detectedTarget.packageName);
    verifyBindingVersion(binding, detectedTarget.packageName);
    return binding;
  } catch (error) {
    const developmentContext = developmentError
      ? ` The development addon at ${developmentBinary} also failed: ` +
        `${formatCause(developmentError)}.`
      : "";
    throw new Error(
      `[ferric] Could not load ${detectedTarget.packageName}@${expectedVersion} ` +
        `for ${detectedTarget.id}. Ensure npm optional dependencies were not ` +
        `omitted and reinstall @ferric-rules/node.${developmentContext} ` +
        `Platform package cause: ${formatCause(error)}`,
      { cause: error },
    );
  }
}

const nativeBinding = loadNativeBinding();
// Capture the native class method moved off the prototype during addon init.
// Calling with an Engine receiver keeps V8's native receiver validation before
// napi-rs creates a shared Rust reference. Foreign wrapped objects cannot pass.
const nativeContinueRun = nativeBinding.__continueRun;
const continueRun = (engine, limit) => nativeContinueRun.call(engine, limit);

// napi-rs class instances (FerricSymbol, FerricInstanceName, FerricFactAddress)
// lose their native pointer when passed through Vec<JsUnknown> extraction. Convert them to tagged
// plain objects that the Rust boundary recognizes. These shapes are distinct
// from the worker wire representation in packages/ferric/src/wire.ts.
const FerricSymbolClass = nativeBinding.FerricSymbol;
const FerricInstanceNameClass = nativeBinding.FerricInstanceName;
const FerricFactAddressClass = nativeBinding.FerricFactAddress;

function marshalValue(value, depth = 0) {
  if (value === null || value === undefined) return value;
  if (value instanceof FerricSymbolClass) {
    return { __ferric_symbol: true, value: value.value };
  }
  if (FerricInstanceNameClass && value instanceof FerricInstanceNameClass) {
    return { __ferric_instance_name: true, value: value.value };
  }
  // Fact addresses are output only; the marker selects the native rejection.
  if (FerricFactAddressClass && value instanceof FerricFactAddressClass) {
    return { __ferric_fact_address: true };
  }
  if (Array.isArray(value)) {
    if (depth >= 128) throw new TypeError("multifield nesting exceeds 128 levels (cyclic values are unsupported)");
    return value.map((item) => marshalValue(item, depth + 1));
  }
  if (typeof value === "object") {
    const tag = Object.getOwnPropertyDescriptor(value, "__type");
    const payload = Object.getOwnPropertyDescriptor(value, "value");
    if (tag?.value === "FerricSymbol" && typeof payload?.value === "string") {
      return { __ferric_symbol: true, value: payload.value };
    }
    if (tag?.value === "FerricInstanceName" && typeof payload?.value === "string") {
      return { __ferric_instance_name: true, value: payload.value };
    }
    if (tag?.value === "FerricFactAddress") return { __ferric_fact_address: true };
  }
  return value;
}

function marshalSlots(slots) {
  if (!slots || typeof slots !== "object") return slots;
  const output = {};
  for (const [key, value] of Object.entries(slots)) {
    output[key] = marshalValue(value);
  }
  return output;
}

// This file runs again when a host reloads its modules, while the native addon
// and its Engine class stay loaded. Keep each native method under a registered
// symbol, so that a later run wraps that method and not the earlier wrapper.
function wrapNativeMethod(name, wrap) {
  const prototype = nativeBinding.Engine.prototype;
  const nativeKey = Symbol.for(`@ferric-rules/node.native.${name}`);
  if (!Object.hasOwn(prototype, nativeKey)) {
    Object.defineProperty(prototype, nativeKey, { value: prototype[name] });
  }
  prototype[name] = wrap(prototype[nativeKey]);
}

wrapNativeMethod("assertFact", (native) => function (relation, ...fields) {
  return native.call(this, relation, fields.map((value) => marshalValue(value)));
});

wrapNativeMethod("assertTemplate", (native) => function (templateName, slots) {
  return native.call(this, templateName, marshalSlots(slots));
});

module.exports = { ...nativeBinding, __continueRun: continueRun };
