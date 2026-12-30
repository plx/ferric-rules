#!/usr/bin/env bash
# Copies the native libraries into bindings/swift/Artifacts, where Package.swift
# expects them, so that Xcode and SwiftPM can use the package in place.
set -euo pipefail

package="$BUILD_WORKSPACE_DIRECTORY/bindings/swift"
rm -rf "$package/Artifacts"
cp -RL bindings/swift/Artifacts "$package/Artifacts"
chmod -R u+w "$package/Artifacts"
echo "Swift package ready: $package"
