# Review instructions: `docs/`

These checks add to the root `REVIEW.md` for changes under this directory.
Several documents here are normative contracts that code is reviewed against:
`compatibility.md`, `snapshots.md`, `host-api.md`, `migration.md`,
`compatibility-assessment.md`, `verification.md`, `benchmark-policy.md` and the
`typescript-binding-*` set. A wrong statement in a contract misleads the next
change as well as the reader.

## Treat as Important

- **Overclaims.** A document that promises more than the code or CI actually
  checks is Important. This includes contract text, verification coverage,
  thread-safety guarantees, and CI or gate descriptions. Each new guarantee
  should point to the code or test that backs it; flag ones that don't.
- **Silent contract changes.** An edit that changes a normative contract
  without the matching code change, or without a `migration.md` entry for a
  pre-1.0 break.
- **Plans and records** (`AGENTS.md`). Flag new plan, audit, status-log or
  evidence documents, and measurement dumps. Plans and work tracking belong in
  GitHub issues. `history.md` is a short record of past phases: at most a new
  phase row, never a progress log.

## Always check

- **Duplicated facts change together:**
  - the scaling-test count and list: `AGENTS.md`, `project-overview.md`, and
    the site's architecture page;
  - the CI description in `project-overview.md` §5 against
    `.github/workflows/`;
  - the threshold table in `benchmark-policy.md` against
    `scripts/bench-thresholds.sh`;
  - tool versions in `dependency-security-policy.md` against
    `dependency-policy.yml` and `scripts/dependency-check.sh`;
  - the MSRV policy: the README, `ci.yml`, and `rust-version` in the root and
    Python `Cargo.toml` files;
  - corpus case and gap counts: `compatibility.md`, the corpus README,
    `GAPS.md` and the site.
- **Users guide.** Code blocks in `users-guide.md` tagged
  `<!-- example: path -->` must match their example crate, and CI checks this
  with `just check-examples-sync`. Untagged blocks are unchecked, so read them.
- **Site pages.** The site keeps its own condensed versions of several topics
  under `site/src/content/docs/docs/` (compatibility, architecture, embedding,
  getting started). They are rewrites, not copies. A changed fact (counts,
  known gaps, supported features, limits) usually needs the same change there.
- **Relative links.** Nothing checks links in `docs/`. When a PR moves or
  deletes files, check relative links that point at them.
