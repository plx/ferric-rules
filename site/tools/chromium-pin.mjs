// Keeps chromium.json, from which Bazel downloads the browser, equal to what
// the locked Playwright expects. Checks it, or rewrites it with `--update`.
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";

// `bazel run` names the checkout; a test runs beside its copy of the file.
const checkout = process.env.BUILD_WORKSPACE_DIRECTORY;
const pinFile = checkout
  ? join(checkout, "site", "chromium.json")
  : "chromium.json";
/** @type {{ version: string, integrity: Record<string, string> }} */
const pin = JSON.parse(readFileSync(pinFile, "utf8"));

let resolver = createRequire(import.meta.url);
for (const name of ["@playwright/test", "playwright"]) {
  resolver = createRequire(resolver.resolve(`${name}/package.json`));
}
const core = dirname(resolver.resolve("playwright-core/package.json"));
/** @type {{ browsers: { name: string, browserVersion?: string }[] }} */
const { browsers } = JSON.parse(
  readFileSync(join(core, "browsers.json"), "utf8"),
);
const version = browsers.find(
  ({ name }) => name === "chromium-headless-shell",
)?.browserVersion;
if (version === undefined) {
  throw new Error("Playwright names no Chrome Headless Shell version");
}

if (pin.version === version) {
  console.log(`chromium.json pins ${version}`);
} else if (process.argv.includes("--update")) {
  for (const platform of Object.keys(pin.integrity)) {
    const url = `https://cdn.playwright.dev/builds/cft/${version}/${platform}/chrome-headless-shell-${platform}.zip`;
    const response = await fetch(url);
    if (!response.ok) throw new Error(`${url}: ${response.status}`);
    const digest = createHash("sha256")
      .update(Buffer.from(await response.arrayBuffer()))
      .digest("base64");
    pin.integrity[platform] = `sha256-${digest}`;
  }
  pin.version = version;
  writeFileSync(pinFile, `${JSON.stringify(pin, null, 2)}\n`);
} else {
  throw new Error(
    `chromium.json pins ${pin.version}, but Playwright expects ${version}; run bazel run //site:update_chromium_pin`,
  );
}
