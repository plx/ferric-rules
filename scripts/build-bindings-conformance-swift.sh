#!/usr/bin/env bash
# Build the Swift conformance adapter against the package's native artifact
# (macOS only; run scripts/build-swift.sh first).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
package="$root/bindings/swift"
outdir="$root/target/bindings-conformance"

if [[ $(uname -s) != Darwin ]]; then
    echo "build-bindings-conformance-swift: requires macOS with Xcode" >&2
    exit 1
fi
if [[ ! -d "$package/Artifacts/CFerric.xcframework" ]]; then
    echo "build-bindings-conformance-swift: run scripts/build-swift.sh first" >&2
    exit 1
fi

mkdir -p "$outdir"
swift build --package-path "$package" --product BindingsConformance \
    -Xswiftc -strict-concurrency=complete
products="$(swift build --package-path "$package" --show-bin-path)"
cp "$products/BindingsConformance" "$outdir/swift-adapter"
