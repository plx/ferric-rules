#!/usr/bin/env bash
# Audit every version in one uv.lock, whatever Python or OS selects it.
# pip-audit reads the exported pylock directly and installs nothing.
set -euo pipefail

uv="$1"
pip_audit="$2"
lock="$3"
export HOME="$TEST_TMPDIR"
mkdir -p "$TEST_TMPDIR/locked"
"$uv" export --project "$(dirname "$lock")" --frozen --offline --all-groups --all-extras \
    --no-emit-project --format pylock.toml \
    --output-file "$TEST_TMPDIR/locked/pylock.toml" >/dev/null
exec "$pip_audit" --locked "$TEST_TMPDIR/locked" --strict --format json
