// Runs `astro build` on a copy of the given sources and writes the site to the
// given directory. Astro leaves stylesheets out of pages, without an error, when
// a page is a symbolic link to a file outside its root. In Bazel's sandbox
// every input is one. A link also leads Astro to files beside its target that
// are no longer part of the site.
import { spawnSync } from "node:child_process";
import { rmSync, symlinkSync } from "node:fs";
import { cp } from "node:fs/promises";
import { resolve } from "node:path";

const [output, ...sources] = process.argv.slice(2);
if (output === undefined || sources.length === 0) {
  throw new Error("usage: build.mjs <output> <source>...");
}
// Astro needs the root and node_modules to have a parent directory in common.
const root = resolve(".build");
rmSync(root, { force: true, recursive: true });
for (const source of sources) {
  // cpSync would keep the links below a directory.
  await cp(source, resolve(root, source), {
    dereference: true,
    recursive: true,
  });
}
symlinkSync(resolve("node_modules"), resolve(root, "node_modules"), "dir");
const { status } = spawnSync(
  process.execPath,
  ["node_modules/astro/bin/astro.mjs", "build", "--outDir", resolve(output)],
  { cwd: root, stdio: "inherit" },
);
rmSync(root, { force: true, recursive: true });
process.exit(status ?? 1);
