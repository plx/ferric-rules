"""Checks every library of the XCFramework in place of Apple's tools.

`xcodebuild -create-xcframework` reads the platform out of each library; ours comes
from a table in //bazel/apple:xcframework.bzl. The Swift tests link only the macOS
library, so nothing else notices a wrong or incomplete one for iOS.

usage: artifacts_test.py EXPORTS_TEST NM READOBJ LD64 XCFRAMEWORK
"""

import os
import plistlib
import re
import subprocess
import sys
from pathlib import Path

# The platforms and oldest systems of Package.swift, by directory.
SLICES = {
    "ios-arm64": ("ios", "18.0"),
    "ios-arm64-simulator": ("ios-simulator", "18.0"),
    "macos-arm64": ("macos", "15.0"),
}


def output(*command: str | Path) -> str:
    return subprocess.run(command, check=True, stdout=subprocess.PIPE, text=True).stdout


def expect(what: str, actual: object, expected: object) -> None:
    if actual != expected:
        sys.exit(f"{what}: expected {expected}, got {actual}")


def main(exports_test: str, nm: str, readobj: str, ld64: str, xcframework: str) -> None:
    root = Path(xcframework)
    info = plistlib.loads((root / "Info.plist").read_bytes())
    libraries = {library["LibraryIdentifier"]: library for library in info["AvailableLibraries"]}
    expect("slices", sorted(libraries), sorted(SLICES))

    for name, (platform, oldest) in SLICES.items():
        library = libraries[name]
        variant = library.get("SupportedPlatformVariant")
        declared = library["SupportedPlatform"] + (f"-{variant}" if variant else "")
        expect(f"{name}: platform in Info.plist", declared, platform)

        archive = root / name / library["LibraryPath"]
        header = root / name / library["HeadersPath"] / "ferric.h"
        subprocess.run([exports_test, nm, header, archive], check=True)

        # The linker below accepts a simulator's objects for a device. Objects for
        # devices may carry the older load command, which names no platform.
        versions = output(readobj, "--macho-version-min", archive).replace(
            "Cmd: LC_VERSION_MIN_IPHONEOS", "Platform: ios"
        )
        platforms = set(re.findall(r"^ *Platform: (.+)", versions, re.MULTILINE))
        expect(f"{name}: platforms", platforms, {platform.replace("-", "")})
        # Rust's standard library supports older systems than this package does.
        newest = max(
            re.findall(r"^ *Version: (.+)", versions, re.MULTILINE),
            key=lambda version: [int(part) for part in version.split(".")],
        )
        expect(f"{name}: oldest system", newest, oldest)

        linked = Path(os.environ["TEST_TMPDIR"], name)
        system = ["-platform_version", platform, oldest, oldest, "-undefined", "dynamic_lookup"]
        link = [ld64, "-dylib", "-all_load", "-arch", "arm64", *system, "-o", linked, archive]
        subprocess.run(link, check=True)
        # Without Apple's SDK, the linker cannot tell what the system provides.
        # It provides nothing written in Rust, and Package.swift does not link C++.
        undefined = output(nm, "-u", linked).split()
        ours = re.compile(r"_(_Z|_R|__rust|rust_|ferric_)")
        expect(f"{name}: undefined symbols", list(filter(ours.match, undefined)), [])


if __name__ == "__main__":
    main(*sys.argv[1:])
