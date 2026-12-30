# Review instructions: `site/` (Astro/Starlight docs site)

These checks add to the root `REVIEW.md` for changes under this directory.
`bazel test //site/...` already runs prettier, cspell, `astro check`, `tsgo`, the
build, a check that every built page links its stylesheets, Playwright
internal-link checks and axe accessibility checks.
`//tools/users-guide-sync:published_examples_test` checks that tagged code
examples match their crates in `examples/users-guide/`. Spend review attention on
what those checks miss.

## Treat as Important

- **Unchecked external links.** CI never fetches external links; the Playwright
  tests only check that they have labels. Check
  `github.com/plx/ferric-rules/(blob|tree)/main/...` links in `src/` against the
  repository when a PR moves or deletes files.
- **Edit links.** `editLink.baseUrl` in `astro.config.mjs` must stay
  `<repo>/edit/main/site/`. No test covers it, and getting it wrong produces
  404s.
- **Base path.** `/ferric-rules` is duplicated in `src/site.config.mjs`,
  `playwright.config.ts`, `tests/site.spec.ts`, `tools/check-dist.mjs` and the
  `preview` script in `package.json`. These change together, along with the site host and URL.
- **Compatibility page.** `src/content/docs/docs/compatibility.md` must list
  exactly the `divergent` cases in `tests/examples/compat-semantic-policy.json`,
  each with its issue URL and family, in a `## Known Differential Gaps` table.
  The policy has no divergent cases today, so the section is absent; a PR that
  adds one must add the section. The test that enforces this lives in
  `tools/ferric-tools` and runs only in `ci.yml`, which skips site-only PRs.

## Always check

- **Published code.** A new Rust or CLIPS example carries an `example` marker
  naming a crate file, and `tools/users-guide-sync` lists its page.
- **New or renamed pages** update the sidebar and the `docs.pages` list (the
  landing page's documentation cards) in `src/site.config.mjs`, and the
  `docsPages` list in `tests/site.spec.ts`. A page missing from `docsPages` gets
  no link or overflow checks.
- **Numeric claims match their sources.** Examples: corpus counts on the index
  and compatibility pages, and the number of scaling checks on the architecture
  page.
- **New source directories or configuration files** at the top of `site/` are in
  the `sources` and the `args` of `dist` in `BUILD.bazel`. Astro builds without a
  file that it cannot see.
- **Dependency bumps** keep `engines.node` at or above the floor of every locked
  dependency, and the Node 24 release in `bazel/node.MODULE.bazel` at or above
  `engines.node`. A new advisory override needs an entry in
  `docs/dependency-security-policy.md` and its equivalent in
  `pnpm-workspace.yaml`.
