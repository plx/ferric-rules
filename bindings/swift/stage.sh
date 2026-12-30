#!/usr/bin/env bash
# Copies the native libraries into bindings/swift/Artifacts, where Package.swift
# expects them, so that Xcode and SwiftPM can use the package in place.
# Usage: stage.sh KIND, which says how the libraries were built.
set -euo pipefail

package="$BUILD_WORKSPACE_DIRECTORY/bindings/swift"
rm -rf "$package/Artifacts"
cp -RL bindings/swift/Artifacts "$package/Artifacts"
chmod -R u+w "$package/Artifacts"
echo "Swift package ready, with $1 libraries: $package"
if [[ "$1" != release ]]; then
    echo "Add --config=shipped to the command for the release libraries."
fi
