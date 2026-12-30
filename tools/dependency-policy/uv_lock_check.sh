#!/usr/bin/env bash
# Fail when uv.lock does not satisfy pyproject.toml. Needs no network: an
# up-to-date lockfile already holds every answer the resolver asks for.
set -euo pipefail

uv="$1"
lock="$2"
export HOME="$TEST_TMPDIR"
exec "$uv" lock --project "$(dirname "$lock")" --check --offline
