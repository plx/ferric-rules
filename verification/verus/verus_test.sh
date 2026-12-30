#!/usr/bin/env bash
# Checks one Verus proof. The `verus` launcher would look for rustup; its driver
# needs only the compiler libraries it was linked against.
set -euo pipefail
sysroot="$(cd "$(dirname "$(realpath "$RUSTC")")/.." && pwd)"
export LD_LIBRARY_PATH="$sysroot/lib" RUSTC_BOOTSTRAP=1
VERUS_Z3_PATH="$(realpath "$Z3")"
export VERUS_Z3_PATH
exec "$(realpath "$RUST_VERIFY")" --sysroot "$sysroot" --crate-type=lib "$1"
