// Fails unless package-lock.json is up to date with package.json and
// pnpm-lock.yaml, if the project has one, locks exactly the same packages.
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const [directory, pnpmLock] = process.argv.slice(2);
const read = (name) => readFileSync(join(directory, name), "utf8");

function requireSame(left, inLeft, right, inRight, advice) {
  const difference = [
    ...[...inLeft].filter((entry) => !inRight.has(entry)).map((entry) => `only in ${left}: ${entry}`),
    ...[...inRight].filter((entry) => !inLeft.has(entry)).map((entry) => `only in ${right}: ${entry}`),
  ];
  if (difference.length === 0) return;
  console.error(`${directory}:\n${difference.join("\n")}\n${advice}`);
  process.exit(1);
}

const { packages } = JSON.parse(read("package-lock.json"));

const requests = (project) =>
  new Set(
    ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"].flatMap((kind) =>
      Object.entries(project[kind] ?? {}).map(([name, range]) => `${kind} ${name}@${range}`)),
  );
requireSame(
  "package.json", requests(JSON.parse(read("package.json"))),
  "package-lock.json", requests(packages[""]),
  "Run npm install.",
);

// The lockfile does not record "overrides", so let npm check that every locked
// version fits. It asks for the network only when one does not.
const { status } = spawnSync(
  "npm",
  ["ci", "--dry-run", "--offline", "--no-audit", "--loglevel=error"],
  {
    cwd: directory,
    env: { ...process.env, npm_config_cache: join(process.env.TEST_TMPDIR, "npm-cache") },
    stdio: ["ignore", "ignore", "inherit"],
  },
);
if (status !== 0) {
  console.error(`${directory}: npm ci rejects package-lock.json. Run npm install.`);
  process.exit(1);
}

const npm = new Set(
  Object.entries(packages)
    // The root project and unpublished optional packages have no integrity.
    .filter(([, entry]) => entry.integrity)
    .map(([path, { name, version, integrity }]) =>
      `${name ?? path.split("node_modules/").at(-1)}@${version} ${integrity}`),
);
if (npm.size === 0) throw new Error(`${directory}/package-lock.json locks no packages`);

if (pnpmLock) {
  const lock = read(pnpmLock);
  const locked = lock.slice(lock.indexOf("\npackages:\n"), lock.indexOf("\nsnapshots:\n"));
  const pnpm = new Set(
    [...locked.matchAll(/^ {2}'?([^\s']+)'?:\n {4}resolution: \{integrity: ([^},]+)/gm)]
      .map(([, id, integrity]) => `${id} ${integrity}`),
  );
  requireSame(
    "package-lock.json", npm,
    pnpmLock, pnpm,
    "Run pnpm import; see scripts/update-dependencies.sh.",
  );
}
console.log(`${directory}: ${npm.size} packages agree`);
