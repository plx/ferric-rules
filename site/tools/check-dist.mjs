// Fails unless every page of the built site links a stylesheet of its own that
// exists. Without one a page still builds, and looks broken.
import { existsSync, globSync, readFileSync } from "node:fs";
import { join } from "node:path";

const base = "/ferric-rules/";
const pages = globSync("dist/**/*.html").sort();
if (pages.length === 0) throw new Error("dist has no pages");

let failed = false;
for (const page of pages) {
  const links = readFileSync(page, "utf8").match(/<link\b[^>]*>/g) ?? [];
  const stylesheets = links
    .filter((link) => /\brel="stylesheet"/.test(link))
    .filter((link) => !/\bmedia="print"/.test(link))
    .map((link) => /\bhref="([^"]*)"/.exec(link)?.[1] ?? "")
    .filter((href) => href.startsWith(base));
  const missing = stylesheets.filter(
    (href) => !existsSync(join("dist", href.slice(base.length))),
  );
  if (stylesheets.length === 0 || missing.length > 0) failed = true;
  console.log(
    `${page}: ${stylesheets.join(", ") || "no stylesheet"}` +
      (missing.length > 0 ? `; not in dist: ${missing.join(", ")}` : ""),
  );
}
process.exit(failed ? 1 : 0);
