// Fails unless pnpm-lock.yaml locks exactly the packages in the
// package-lock.json beside it. scripts/update-dependencies.sh derives it.
import { readFileSync } from "node:fs";
import { join } from "node:path";

const [directory] = process.argv.slice(2);
const read = (name) => readFileSync(join(directory, name), "utf8");

const npm = new Set(
  Object.entries(JSON.parse(read("package-lock.json")).packages)
    // The root project and unpublished optional packages have no integrity.
    .filter(([, entry]) => entry.integrity)
    .map(([path, { name, version, integrity }]) =>
      `${name ?? path.split("node_modules/").at(-1)}@${version} ${integrity}`),
);

const lock = read("pnpm-lock.yaml");
const packages = lock.slice(lock.indexOf("\npackages:\n"), lock.indexOf("\nsnapshots:\n"));
const pnpm = new Set(
  [...packages.matchAll(/^ {2}'?([^\s']+)'?:\n {4}resolution: \{integrity: ([^},]+)/gm)]
    .map(([, id, integrity]) => `${id} ${integrity}`),
);

const difference = [
  ...[...npm].filter((entry) => !pnpm.has(entry)).map((entry) => `only in package-lock.json: ${entry}`),
  ...[...pnpm].filter((entry) => !npm.has(entry)).map((entry) => `only in pnpm-lock.yaml: ${entry}`),
];
if (npm.size === 0) throw new Error(`${directory}/package-lock.json locks no packages`);
if (difference.length > 0) {
  console.error(`${difference.join("\n")}\nRun pnpm import; see scripts/update-dependencies.sh.`);
  process.exit(1);
}
console.log(`${directory}: ${npm.size} packages agree`);
