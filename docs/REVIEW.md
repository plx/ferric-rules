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
  thread-safety guarantees, and CI or gate descriptions. Each new guarantee must
  be backed by code or a test, in the PR or already in the tree; flag ones that
  aren't.
- **Silent contract changes.** An edit that changes a normative contract without
  the matching code change, or without a `migration.md` entry for a pre-1.0
  break.
- **Plans and records** (`AGENTS.md`). Flag new plan, audit, status-log or
  evidence documents, and measurement dumps. Plans and work tracking belong in
  GitHub issues. `history.md` is a short record of past phases: at most one new
  phase (a table row and a short section), never a progress log.

## Always check

- **Duplicated facts change together:**
  - the scaling-test count: `AGENTS.md` and the site's architecture page (each
    with a list), `project-overview.md`, and the site's landing page
    (`site/src/pages/index.astro`);
  - the CI description in `project-overview.md` §5 against `.github/workflows/`;
  - the build description: `README.md`, `AGENTS.md`, `project-overview.md` §5 and
    the `justfile`;
  - the threshold table in `benchmark-policy.md` against
    `scripts/bench-thresholds.sh`;
  - tool versions in `dependency-security-policy.md` against
    `tools/multitool.lock.json`, `bazel/tools.MODULE.bazel`,
    `bazel/node.MODULE.bazel` and `tools/ferric-tools/pyproject.toml`;
  - the MSRV policy: the README, `bazel/cargo/BUILD.bazel`, `project-overview.md` §5,
    the site's getting-started page, and `rust-version` in the root and Python
    `Cargo.toml` files;
  - corpus case and gap counts: `compatibility.md`, the corpus README, `GAPS.md`
    and the site.
- **Users guide.** Code blocks in `users-guide.md` tagged
  `<!-- example: path -->` must match their example crate, and CI checks this
  with `//tools/users-guide-sync:published_examples_test`. Untagged blocks are
  unchecked, so read them.
- **TypeScript usage examples.** `//packages/ferric:types_test` compiles the
  `typescript` fences in `typescript-binding-api.md` and the package README that
  import `@ferric-rules/node`. Other fences there are unchecked.
- **Site pages.** The site keeps its own condensed versions of several topics
  under `site/src/content/docs/docs/` (compatibility, architecture, embedding,
  getting started). They are rewrites, not copies. A changed fact (counts, known
  gaps, supported features, limits) usually needs the same change there.
- **Commands.** Nothing runs the commands in documents. When a PR renames a `just`
  recipe, a Bazel target or a script, grep for the old name.
- **Relative links.** Nothing checks links in `docs/`. When a PR moves or
  deletes files, check relative links that point at them.
- **Heading renames.** Renaming or renumbering a heading breaks `#anchor` links
  to it, and nothing checks them. Anchor links into `docs/` come from the
  documents here, every `examples/users-guide/*/README.md` and
  `tests/clips_compat/corpus/GAPS.md`. Grep for the old anchor.
