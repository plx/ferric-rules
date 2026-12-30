#!/usr/bin/env bash
# Usage: toolchain_version_test.sh RUSTC RUST_TOOLCHAIN_TOML
set -euo pipefail

version="$("$TEST_SRCDIR/$1" --version | cut -d ' ' -f 2)"
if ! grep -qxF "channel = \"$version\"" "$2"; then
    echo "bazel/rust.MODULE.bazel has Rust $version, but rust-toolchain.toml says:" >&2
    cat "$2" >&2
    exit 1
fi
