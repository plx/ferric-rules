"""Tests that run SwiftPM on a copy of the Swift package."""

load("@rules_shell//shell:sh_test.bzl", "sh_test")

# For every test that runs SwiftPM.
SWIFTPM_TEST_ATTRS = dict(
    # Bazel does not see Xcode, so whoever starts Bazel sets XCODE_BUILD_VERSION,
    # and a result from another Xcode is not reused.
    env_inherit = [
        "DEVELOPER_DIR",
        "XCODE_BUILD_VERSION",
    ],
    # Swift's own tools do not start inside Bazel's macOS sandbox.
    tags = [
        "no-sandbox",
        "requires-macos",
    ],
    target_compatible_with = ["@platforms//os:macos"],
)

def swiftpm_test(name, args, data = []):
    """A macOS test that gives `args` to swiftpm.sh.

    Args:
      name: target name.
      args: the swiftpm.sh command and its arguments.
      data: files beyond the package itself.
    """
    sh_test(
        name = name,
        srcs = ["swiftpm.sh"],
        args = args,
        data = [":package"] + data,
        **SWIFTPM_TEST_ATTRS
    )
