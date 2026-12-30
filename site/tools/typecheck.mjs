// Astro generates the types that the native compiler reads, so order matters.
import { spawnSync } from "node:child_process";

for (const command of [
  ["node_modules/astro/bin/astro.mjs", "check"],
  ["node_modules/@typescript/native-preview/bin/tsgo", "--noEmit"],
]) {
  const { status } = spawnSync(process.execPath, command, { stdio: "inherit" });
  if (status !== 0) process.exit(status ?? 1);
}
