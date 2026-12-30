#!/usr/bin/env bash
# Builds the tests of a Go module with the go command.
# Usage: go_command_link.sh MODULE_ENV GOROOT_FILE PROXY_MARKER MODULE_DIR \
#            LIBRARY LIBRARY_PATH UNWINDER OUT FILE...
#
# LIBRARY goes to LIBRARY_PATH in the module, and OUT gets one program for each
# package with tests, named after the package's directory.
set -euo pipefail

# shellcheck source=bazel/go/module_env.sh
source "$1"
place=("${@:2:3}") library="$PWD/$5" library_path="$6" unwinder="$PWD/$7" out="$PWD/$8"
shift 8
enter_module "${place[@]}" "$@"

# Rust's standard library needs an unwinder. gcc and clang add one by default, but
# not with the flags of this toolchain.
CGO_LDFLAGS+=" $unwinder"

mkdir -p "$(dirname "$library_path")"
cp -L "$library" "$library_path"
# From the go command's own list, so that no package is left out.
go list -f '{{if or .TestGoFiles .XTestGoFiles}}{{.Dir}}{{end}}' ./... | while read -r directory; do
    if [[ -z "$directory" ]]; then continue; fi
    package="${directory#"$PWD"}"
    mkdir -p "$out/$package"
    go test -c -trimpath -o "$out/$package/package.test" ".$package"
done
