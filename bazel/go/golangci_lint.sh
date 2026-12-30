#!/usr/bin/env bash
# Runs golangci-lint on a copy of a Go module, offline.
# Usage: golangci_lint.sh REPORT STATUS LINT GOROOT_FILE PROXY_MARKER MODULE_DIR FILE...
# CC, CGO_CFLAGS and CGO_LDFLAGS name the C compiler for the cgo package.
#
# STATUS gets 0 or 1, the statuses that golangci-lint has for a finished run. Any
# other fails the action, so that a broken run is never cached as a result.
set -euo pipefail

root="$PWD"
report="$root/$1" status="$root/$2" lint="$root/$3"
# The go command rejects symlinks in //go:embed, which the standard library uses.
GOROOT="$(dirname "$(realpath "$4")")"
proxy="$(dirname "$(realpath "$5")")/modcache/cache/download"
module="$6"
shift 6

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/src" "$work/tmp" "$work/home"
for file in "$@"; do
    copy="$work/src/${file#"$module/"}"
    mkdir -p "${copy%/*}"
    cp -L "$file" "$copy"
done

# The toolchain names its files relative to the execution root.
absolute() {
    sed -E "s@(^|[ =:,]|-I|-L|-B|-isystem|-iquote)(external|bazel-out)/@\\1$root/\\2/@g" <<<"$1"
}
CC="$(absolute "$CC")"
CGO_CFLAGS="$(absolute "$CGO_CFLAGS")"
CGO_LDFLAGS="$(absolute "$CGO_LDFLAGS")"
export CC CGO_CFLAGS CGO_LDFLAGS CGO_ENABLED=1 CGO_CFLAGS_ALLOW='.*' CGO_LDFLAGS_ALLOW='.*'

export GOROOT PATH="$GOROOT/bin:/usr/bin:/bin"
export GOTOOLCHAIN=local GOWORK=off GOSUMDB=off GOFLAGS=-modcacherw GOPROXY="file://$proxy"
export HOME="$work/home" TMPDIR="$work/tmp" GOPATH="$work/gopath"
export GOCACHE="$work/gocache" GOLANGCI_LINT_CACHE="$work/lintcache"

cd "$work/src"
code=0
"$lint" run --allow-parallel-runners --path-prefix="$module" >"$report" 2>&1 || code=$?
if ((code > 1)); then
    cat "$report" >&2
    exit "$code"
fi
echo "$code" >"$status"
