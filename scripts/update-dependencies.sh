#!/usr/bin/env bash
# Move every locked dependency graph to the newest versions its declared
# constraints allow. Manifests keep their constraints, except that Go records
# selected versions in go.mod itself. Run by dependency-update.yml each week.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

# Never select a crate release that needs a newer compiler than the MSRV.
CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo update

for project in packages/ferric crates/ferric-rules-napi site; do
    npm --prefix "$project" update --package-lock-only --ignore-scripts
done

# Bazel reads the npm packages from pnpm-lock.yaml, and the browser that the
# locked Playwright expects from site/chromium.json.
for project in packages/ferric site; do
    bazel run @pnpm -- --dir "$PWD/$project" import
done
bazel run //site:update_chromium_pin

for project in crates/ferric-rules-python tools/ferric-tools; do
    uv lock --project "$project" --upgrade
done

# With GOTOOLCHAIN=local, a module that needs a newer Go than the installed one
# fails here instead of raising the go directive.
(
    cd bindings/go
    GOTOOLCHAIN=local go get -t -u ./...
    GOTOOLCHAIN=local go mod tidy
)

./scripts/license-notices.sh generate
