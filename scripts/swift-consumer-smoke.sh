#!/usr/bin/env bash
# Exercise a self-contained copy of the local Swift package outside the checkout.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
package="$root/bindings/swift"
if [[ ! -d "$package/Artifacts/CFerric.xcframework" ]]; then
    echo "swift-consumer-smoke: run scripts/build-swift.sh first" >&2
    exit 1
fi
if ! cmp -s "$root/examples/embedding/launch-selection.clp" "$package/Tests/FerricTests/Fixtures/launch.clp"; then
    echo "swift-consumer-smoke: Swift fixture differs from the canonical launch source" >&2
    exit 1
fi
smoke_dir="$(mktemp -d)"
trap 'rm -rf "$smoke_dir"' EXIT
mkdir -p "$smoke_dir/Ferric" "$smoke_dir/Consumer"
tar -C "$package" --exclude=.build --exclude=.swiftpm -cf - . | tar -C "$smoke_dir/Ferric" -xf -
cp -R "$root/tests/swift-consumer/." "$smoke_dir/Consumer"
mkdir "$smoke_dir/Consumer/Sources/Consumer/Resources"
cp "$root/examples/embedding/launch-selection.clp" "$smoke_dir/Consumer/Sources/Consumer/Resources/launch.clp"
swift run --package-path "$smoke_dir/Consumer" -Xswiftc -strict-concurrency=complete Consumer
