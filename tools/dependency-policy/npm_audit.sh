#!/usr/bin/env bash
# Report every npm advisory for one lockfile, without installing anything.
set -euo pipefail

npm="$PWD/$1"
lock="$2"
project="$TEST_TMPDIR/project"
mkdir -p "$project"
cp "$lock" "$(dirname "$lock")/package.json" "$project/"

export HOME="$TEST_TMPDIR"
exec "$npm" --prefix "$project" audit --package-lock-only \
    --json --audit-level=info --include=dev --include=optional --include=peer \
    --registry=https://registry.npmjs.org/
