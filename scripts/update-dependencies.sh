#!/usr/bin/env bash
# Move every locked dependency graph to the newest versions its declared
# constraints allow. Manifests keep their constraints, except that Go records
# selected versions in go.mod itself. Run by dependency-update.yml each week, whose
# list of allowed files has every file that can change here.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# MODULE.bazel.lock depends on the other lockfiles. In CI, Bazel stops when it is
# stale unless a command says otherwise.
run() { bazel run --lockfile_mode=update "$@"; }

# Never select a crate release that needs a newer compiler than the MSRV.
CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback \
    run @rules_rust//tools/upstream_wrapper:cargo -- update

for project in packages/ferric crates/ferric-rules-napi site; do
    run @nodejs_host//:npm -- --prefix "$PWD/$project" \
        update --package-lock-only --ignore-scripts
done

# Bazel reads the npm packages from pnpm-lock.yaml, and the browser that the
# locked Playwright expects from site/chromium.json.
for project in packages/ferric site; do
    run @pnpm -- --dir "$PWD/$project" import
done
run //site:update_chromium_pin

for project in crates/ferric-rules-python tools/ferric-tools; do
    run @uv//:uv -- lock --project "$PWD/$project" --upgrade
done

# The go command is the one of go.mod's go directive and downloads no other, so a
# module that needs a newer Go fails here instead of raising the directive.
#
# When go.mod has changed, rules_go runs `$BAZEL mod tidy`, which must not happen: it
# breaks bazel/checks.MODULE.bazel (see bazel/REVIEW.md).
bindings_go() { BAZEL=true run @rules_go//go -- -C "$PWD/bindings/go" "$@"; }
bindings_go get -t -u ./...
bindings_go mod tidy

run //tools/dependency-policy:update_license_notices

# The commands above update only the parts of MODULE.bazel.lock that they use.
bazel mod deps --lockfile_mode=update >/dev/null
