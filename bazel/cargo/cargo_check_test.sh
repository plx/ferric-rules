#!/usr/bin/env bash
# Runs `cargo check` with the toolchain of CARGO_BIN on this test's copy of the
# workspace, offline, once for each argument: a string of extra Cargo flags.
set -euo pipefail

sysroot="$(cd "$(dirname "$(realpath "$CARGO_BIN")")/.." && pwd)"
vendor="$(realpath "$VENDOR")"
export CARGO_HOME="$TEST_TMPDIR/cargo" CARGO_TARGET_DIR="$TEST_TMPDIR/target"
export CARGO_NET_OFFLINE=true RUSTFLAGS="-D warnings"
export RUSTC="$sysroot/bin/rustc" PATH="$sysroot/bin:/usr/bin:/bin"
unset RUSTUP_TOOLCHAIN
mkdir -p "$CARGO_HOME"
cat >"$CARGO_HOME/config.toml" <<TOML
[source.crates-io]
replace-with = "vendored"
[source.vendored]
directory = "$vendor"
TOML

rustc --version
for flags in "$@"; do
    echo "cargo check --locked $flags"
    # shellcheck disable=SC2086 # flags are deliberately word-split
    cargo check --locked $flags
done
