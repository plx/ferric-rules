# Review instructions: `site/` (Astro/Starlight docs site)

These checks add to the root `REVIEW.md` for changes under this directory.
`site-check.yml` already runs prettier, cspell, `astro check`, `tsgo`, the
build, Playwright internal-link checks and axe accessibility checks. Spend
review attention on what those checks miss.

## Treat as Important

- **Unchecked external links.** CI never fetches external links; the
  Playwright tests only check that they have labels. Check
  `github.com/plx/ferric-rules/(blob|tree)/main/...` links in `src/` against
  the repository when a PR moves or deletes files. `site-check.yml` only runs
  for `site/**` changes, so a move elsewhere never triggers it.
- **Edit links.** `editLink.baseUrl` in `astro.config.mjs` must stay
  `<repo>/edit/main/site/`. No test covers it, and getting it wrong produces
  404s.
- **Base path.** `/ferric-rules` is duplicated in `src/site.config.mjs`,
  `playwright.config.ts`, `tests/site.spec.ts` and the `preview` script in
  `package.json`. These change together, along with the site host and URL.
- **Compatibility page.** `src/content/docs/docs/compatibility.md` keeps its
  "Known Differential Gaps" table in step with
  `tests/examples/compat-semantic-policy.json`. The test that enforces this
  lives in `tools/ferric-tools` and runs only in `ci.yml`, which skips
  site-only PRs.

## Always check

- **New or renamed pages** update the sidebar in `src/site.config.mjs` and the
  `docsPages` list in `tests/site.spec.ts`. A page missing from that list gets
  no link or overflow checks.
- **Numeric claims match their sources.** Examples: corpus counts on the index
  and compatibility pages, and the number of scaling checks on the architecture
  page.
- **Dependency bumps** keep `engines.node` at or above the floor of every
  locked dependency. A new advisory override needs an entry in
  `docs/dependency-security-policy.md`.
