# Dependency checks

`bazel test //tools/dependency-policy/...` scans the locked Rust, npm, and Python
dependencies and verifies Rust licenses and notices. `just advisories` runs only the
scans, whose answers can change while the repository does not.

In CI, a pull request that changes a lockfile, a manifest or the policy has to pass
the checks of that file. Every other pull request scans for new advisories too, but
they fail it only if its run covers all targets, as after a change to `bazel/` or
`.bazelrc`. All checks run on pushes to `main`, and `dependency-policy.yml` repeats
them every week. A scanner that cannot run fails like one that finds something.

The scanners own report parsing and advisory matching. There is no separate
exception evaluator, workspace graph hash, SBOM reconciliation service, or
calendar-based waiver renewal. The earlier bespoke `dependency-policy.json` and
Python policy engine remain available in the repository history (see
[history](history.md)).

## Covered surfaces

| Surface | Check |
| --- | --- |
| Cargo workspace, all features and targets, including development/build dependencies | `cargo deny --locked --all-features check advisories bans licenses sources`, configured in [`deny.toml`](../deny.toml) |
| `packages/ferric`, `crates/ferric-rules-napi`, `site` | `npm audit --package-lock-only --audit-level=info`, including dev, optional, and peer dependencies |
| `crates/ferric-rules-python`, `tools/ferric-tools` | `uv lock --check`; `uv export --frozen --all-groups --all-extras --no-emit-project --format pylock.toml`, then `pip-audit --locked --strict` |
| Rust third-party license texts | `cargo about generate`, configured in [`about.toml`](../about.toml), compared with [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md) by `license_notices_test` |

The native pylock reader audits every exported name/version, including versions
selected only on another Python/OS marker. It does not install or execute these
packages. Build tools locked in dependency groups (including maturin) are covered;
unlocked PEP 517 isolated build environments are not represented as locked scans.
Bazel installs npm packages from the `pnpm-lock.yaml` files, which are derived
from `package-lock.json`. `//packages/ferric:npm_lock_test` and
`//site:npm_lock_test` fail unless both files lock the same packages, versions and
hashes, so the npm scans hold for what Bazel uses. These tests and
`//crates/ferric-rules-napi:npm_lock_test` also fail when `package-lock.json` is
not up to date with `package.json`. No package's install script runs. The browser
of the site tests is pinned in `site/chromium.json`; no scanner covers it.
The Go module and optional integrations retain their existing build/lint/lifecycle checks;
these tests do not audit their third-party dependencies. Add new npm or Python
dependency surfaces to
[`tools/dependency-policy/BUILD.bazel`](../tools/dependency-policy/BUILD.bazel) when
introducing them; no new policy schema is needed.

The tests use Rust 1.93.0, cargo-deny 0.20.2, cargo-about 0.9.0, Node 22.23.4,
uv 0.11.16, and pip-audit 2.10.1, all of which Bazel fetches. These tool versions are
installation choices, not a separate graph-authentication protocol.

## Weekly updates

`dependency-update.yml` keeps the locked graphs current:

- **Monday:** it runs `just update-dependencies`, which moves every Cargo, npm,
  uv and Go lockfile to the newest versions the manifests allow (never past the
  Rust MSRV) and regenerates `THIRD_PARTY_NOTICES.md`, the `pnpm-lock.yaml` files,
  `site/chromium.json` and `MODULE.bazel.lock`. The result is one pull
  request from `automation/dependency-update`, with the full set of checks
  started on it.
- **Thursday:** it scans the same commit again for new advisories and merges the
  pull request if the newest run of every check on that commit succeeded.

A failed check leaves the pull request open. Push a fix to its branch and merge
it yourself (the workflow never merges or overwrites a branch whose last commit
is by a person), or leave it for the next Monday run to replace. Close the pull
request to skip a week. Either half can also be dispatched by hand.

The workflow does not change version constraints in manifests, `=` pins, GitHub
Actions, or the tool versions listed above. It needs the repository setting
"Allow GitHub Actions to create and approve pull requests"
(Settings → Actions → General); without it the Monday run fails when it opens the
pull request. GitHub starts no push-triggered workflow for a merge made with the
workflow's token, so the merge job starts `ci.yml` on `main` itself.

## Reviewed exceptions

There are no Rust, npm, or Python advisory exceptions, severity cutoffs, or
package-wide suppressions. Cargo-deny's `unused-ignored-advisory = "deny"`
remains enabled. New security findings require fixing or an applicability
decision, recorded here, in the same reviewed change.

## Reviewed overrides

When a fixed version exists but an intermediate package's declared range
excludes it, an npm `overrides` entry may lock the fixed version instead of
adding an advisory exception. The scanner then audits the versions actually
locked. Each override needs an applicability decision and a removal condition
here. The override below was reviewed on December 10, 2026.

| Override and affected surface | Applicability, verification, and removal condition |
| --- | --- |
| `site`: under `svgo`, `css-select` ^7.0.0 and `css-what` ^8.1.0, for [GHSA-4x64-245j-54h4](https://github.com/advisories/GHSA-4x64-245j-54h4), [GHSA-2xp8-p559-r942](https://github.com/advisories/GHSA-2xp8-p559-r942) and [GHSA-9j36-46c5-8qff](https://github.com/advisories/GHSA-9j36-46c5-8qff) (css-what <8.1.0) | Every Astro 7 release depends on svgo ^4.1.0, and svgo 4.1.0, the latest release, requires css-what ^7 and css-select ^6, so no in-range update exists. Astro loads svgo only when `experimental.svgOptimizer` is configured. The site does not configure it, so the build never parses selectors with css-what, and the advisories are not reachable from the site. The override keeps the vulnerable versions out of the lockfile anyway. With it, svgo 4.1.0 produced byte-identical output on the site's SVGs and a selector-heavy fixture under preset-default, inlineStyles, removeDeprecatedAttrs and removeAttributesBySelector. Re-run that comparison before enabling `experimental.svgOptimizer`. Remove the override when the svgo version Astro depends on accepts css-what >=8.1.0. |

## September 6 replacement evidence

The baseline scan at `a38de6a852cce3f503467cd000ba7b182c4b5b30` reproduced
all 19 previous exception records. Compatible npm lock updates patched esbuild,
fast-uri, js-yaml, nanoid, and postcss. Targeted uv updates patched click,
Pygments, and pytest on Python >=3.10. Removing the experimental bincode,
MessagePack and Postcard snapshot codecs later removed bincode
(RUSTSEC-2025-0141), paste/rmp (RUSTSEC-2024-0436) and postcard from the
dependency graph. Upgrading PyO3 to 0.29.3 removed the remaining Rust advisory
exceptions for RUSTSEC-2025-0020 and RUSTSEC-2026-0177.

Rust license allowlists, crate-specific MPL permission for the cbindgen build
tool, and generated [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md) remain.
New npm/Python license enforcement and release-wide SBOM products are deferred;
advisory scanning for their actual graphs remains active. Raw before/after
scanner logs are local execution evidence.
