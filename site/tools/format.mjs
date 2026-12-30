// Formats the checked-out site: `bazel run //site:format`.
import process from "node:process";

process.chdir(`${process.env.BUILD_WORKSPACE_DIRECTORY}/site`);
process.argv.push("--write", ".");
// @ts-expect-error: Prettier has no type declarations for its program.
await import("prettier/bin/prettier.cjs");
