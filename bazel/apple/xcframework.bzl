"""Builds a static-library XCFramework from one Rust static library.

An XCFramework that holds plain static libraries is a directory with one
subdirectory per platform and an Info.plist that lists them, so it needs neither
Xcode nor a Mac.
"""

load("@bazel_skylib//lib:paths.bzl", "paths")
load("//bazel/rust:profiles.bzl", "RELEASE_SETTINGS")

# Named as `xcodebuild -create-xcframework` does.
_SLICES = {
    "ios-arm64": struct(platform = "ios", triple = "aarch64-apple-ios", variant = None),
    "ios-arm64-simulator": struct(platform = "ios", triple = "aarch64-apple-ios-sim", variant = "simulator"),
    "macos-arm64": struct(platform = "macos", triple = "aarch64-apple-darwin", variant = None),
}

_ENABLED = "//bazel/apple:slices"
_ARCHIVE_ONLY = "//bazel/apple:archive_only"
_PLATFORMS = "//command_line_option:platforms"
_SHIPPED = "//bazel/rust:shipped"

def _profile(settings, platform):
    if settings[_SHIPPED] == "release":
        return RELEASE_SETTINGS

    # Tests run the macOS library, on threads of Swift with 512 KiB of stack. The
    # frames of an unoptimized engine are too large for that. Nothing runs the
    # libraries for iOS.
    return {setting: settings[setting] for setting in RELEASE_SETTINGS} | {
        "//command_line_option:compilation_mode": "opt" if platform == "macos" else "fastbuild",
    }

def _slices_transition_impl(settings, _attr):
    unknown = [name for name in settings[_ENABLED] if name not in _SLICES]
    if unknown:
        fail("unknown XCFramework slices {}; choose from {}".format(unknown, sorted(_SLICES)))
    return {
        name: _profile(settings, _SLICES[name].platform) | {
            _ARCHIVE_ONLY: True,
            _PLATFORMS: [str(Label("@rules_rs//rs/platforms:" + _SLICES[name].triple))],
        }
        for name in settings[_ENABLED]
    }

_slices_transition = transition(
    implementation = _slices_transition_impl,
    inputs = [_ENABLED, _SHIPPED] + RELEASE_SETTINGS.keys(),
    outputs = RELEASE_SETTINGS.keys() + [_ARCHIVE_ONLY, _PLATFORMS],
)

_INFO_PLIST = """\
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AvailableLibraries</key>
	<array>
{}	</array>
	<key>CFBundlePackageType</key>
	<string>XFWK</string>
	<key>XCFrameworkFormatVersion</key>
	<string>1.0</string>
</dict>
</plist>
"""

_LIBRARY = """\
		<dict>
			<key>BinaryPath</key>
			<string>{library}</string>
			<key>HeadersPath</key>
			<string>Headers</string>
			<key>LibraryIdentifier</key>
			<string>{name}</string>
			<key>LibraryPath</key>
			<string>{library}</string>
			<key>SupportedArchitectures</key>
			<array>
				<string>arm64</string>
			</array>
			<key>SupportedPlatform</key>
			<string>{platform}</string>
{variant}		</dict>
"""

_VARIANT = """\
			<key>SupportedPlatformVariant</key>
			<string>{}</string>
"""

def _static_xcframework_impl(ctx):
    outputs = []

    def place(directory, file):
        out = ctx.actions.declare_file("{}/{}".format(directory, file.basename))
        ctx.actions.symlink(output = out, target_file = file)
        outputs.append(out)

    libraries = []
    for name, target in sorted(ctx.split_attr.library.items()):
        archives = [f for f in target[DefaultInfo].files.to_list() if f.extension == "a"]
        if len(archives) != 1:
            fail("{} must produce one static library, got {}".format(target.label, archives))
        place("{}/{}".format(ctx.attr.path, name), archives[0])
        for header in ctx.files.headers:
            place("{}/{}/Headers".format(ctx.attr.path, name), header)
        slice = _SLICES[name]
        libraries.append(_LIBRARY.format(
            library = archives[0].basename,
            name = name,
            platform = slice.platform,
            variant = _VARIANT.format(slice.variant) if slice.variant else "",
        ))
    plist = ctx.actions.declare_file(ctx.attr.path + "/Info.plist")
    ctx.actions.write(plist, _INFO_PLIST.format("".join(libraries)))
    outputs.append(plist)
    for notice in ctx.files.notices:
        place(paths.dirname(ctx.attr.path), notice)

    files = depset(outputs)
    return DefaultInfo(files = files, runfiles = ctx.runfiles(transitive_files = files))

static_xcframework = rule(
    implementation = _static_xcframework_impl,
    attrs = {
        "headers": attr.label_list(
            allow_files = [".h", ".modulemap"],
            doc = "Headers and module map, copied by base name into every slice.",
            mandatory = True,
        ),
        "library": attr.label(
            cfg = _slices_transition,
            doc = "A Rust static library, built once for each slice, as //bazel/rust:shipped says.",
            mandatory = True,
        ),
        "notices": attr.label_list(
            allow_files = True,
            doc = "License texts, placed next to the framework.",
        ),
        "path": attr.string(
            doc = "Output directory below the package, ending in .xcframework.",
            mandatory = True,
        ),
    },
)
