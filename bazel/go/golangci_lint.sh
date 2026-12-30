#!/usr/bin/env bash
# Runs golangci-lint on a Go module.
# Usage: golangci_lint.sh MODULE_ENV GOROOT_FILE PROXY_MARKER MODULE_DIR LINT REPORT STATUS FILE...
#
# STATUS gets 0 or 1, the statuses that golangci-lint has for a finished run. Any
# other fails the action, so that a broken run is never cached as a result.
set -euo pipefail

# shellcheck source=bazel/go/module_env.sh
source "$1"
place=("${@:2:3}") module="$4" lint="$PWD/$5" report="$PWD/$6" status="$PWD/$7"
shift 7
enter_module "${place[@]}" "$@"

export GOLANGCI_LINT_CACHE="$work/lintcache"
code=0
"$lint" run --allow-parallel-runners --path-prefix="$module" >"$report" 2>&1 || code=$?
if ((code > 1)); then
    cat "$report" >&2
    exit "$code"
fi
echo "$code" >"$status"
