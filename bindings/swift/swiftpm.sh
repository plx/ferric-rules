#!/usr/bin/env bash
# Runs SwiftPM on a private copy of the package, as somebody who copied
# `bindings/swift` out of the repository would. Bazel supplies the files as
# symlinks, and SwiftPM writes next to its manifest, so nothing runs in place.
#
# usage: swiftpm.sh test | build-ios | build-ios-simulator
#        swiftpm.sh adapter ADAPTER_ARGUMENT...
#        swiftpm.sh consumer CONSUMER_DIR LAUNCH_CLP
set -euo pipefail

command="$1"
shift
package="$(dirname "$0")"

work="$(mktemp -d "${TEST_TMPDIR:-${TMPDIR:-/tmp}}/swiftpm.XXXXXX")"
trap 'rm -rf "$work"' EXIT
# Bazel starts tests without a home directory; SwiftPM and clang want one.
export HOME="$work/home"
mkdir "$HOME"

copy_tree() { # FROM TO, with symlinks replaced by the files they name
    cp -RL "$1" "$2"
    chmod -R u+w "$2"
}

swiftpm() { # SUBCOMMAND ARGUMENTS...
    local subcommand="$1"
    shift
    # SwiftPM's own sandbox cannot start inside another one.
    swift "$subcommand" --disable-sandbox \
        --cache-path "$work/cache" --config-path "$work/config" --security-path "$work/security" \
        -Xswiftc -strict-concurrency=complete "$@"
}

build_ios() { # SDK TRIPLE
    local sdk
    sdk="$(xcrun --sdk "$1" --show-sdk-path)"
    # The conformance adapter is a macOS tool, so iOS builds only the wrapper.
    swiftpm build --package-path "$work/Ferric" --target Ferric --triple "$2" --sdk "$sdk"
}

copy_tree "$package" "$work/Ferric"

case "$command" in
    test)
        swiftpm test --package-path "$work/Ferric" 2>&1 | tee "$work/log"
        # `swift test` succeeds when it finds no tests.
        declared="$(cat "$work"/Ferric/Tests/FerricTests/*.swift | grep -c '^ *@Test')"
        if ! grep -q "Test run with $declared tests" "$work/log"; then
            echo "swiftpm: expected $declared tests to run" >&2
            exit 1
        fi
        ;;
    build-ios) build_ios iphoneos arm64-apple-ios18.0 ;;
    build-ios-simulator) build_ios iphonesimulator arm64-apple-ios18.0-simulator ;;
    adapter)
        # Standard output belongs to the adapter protocol.
        swiftpm build --package-path "$work/Ferric" --product BindingsConformance >&2
        products="$(swiftpm build --package-path "$work/Ferric" --show-bin-path)"
        "$products/BindingsConformance" "$@"
        ;;
    consumer)
        copy_tree "$1" "$work/Consumer"
        mkdir "$work/Consumer/Sources/Consumer/Resources"
        cp -L "$2" "$work/Consumer/Sources/Consumer/Resources/launch.clp"
        swiftpm run --package-path "$work/Consumer" Consumer
        ;;
    *)
        echo "swiftpm: unknown command $command" >&2
        exit 2
        ;;
esac
