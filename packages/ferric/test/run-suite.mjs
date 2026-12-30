// Runs every *.test.ts below the given directories, one process per file.
import { spawnSync } from "node:child_process";
import { globSync } from "node:fs";

const files = process.argv
  .slice(2)
  .flatMap((directory) => globSync(`${directory}/**/*.test.ts`))
  .sort();
if (files.length === 0) throw new Error("no test files found");

const { status } = spawnSync(
  process.execPath,
  ["--import", "tsx", "--test", "--test-concurrency=2", ...files],
  { stdio: "inherit" },
);
process.exit(status ?? 1);
