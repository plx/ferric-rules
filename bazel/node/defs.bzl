"""Shared by the packages that run Node programs."""

load("@aspect_rules_js//js:defs.bzl", "js_test")

# The site is built and tested with Node 24. Everything else uses the default
# toolchain, which is the oldest release line that @ferric-rules/node supports.
NODE24 = select({
    "//bazel/node:linux_aarch64": "@node24_linux_arm64//:node_toolchain",
    "//bazel/node:linux_x86_64": "@node24_linux_amd64//:node_toolchain",
    "//bazel/node:macos_aarch64": "@node24_darwin_arm64//:node_toolchain",
})

def npm_lock_test(name = "npm_lock_test"):
    """Checks that Bazel's npm packages are the ones in package-lock.json.

    npm and the advisory scan read package-lock.json; Bazel reads the
    pnpm-lock.yaml that `pnpm import` derives from it.

    Args:
      name: target name.
    """
    locks = [
        "package-lock.json",
        "pnpm-lock.yaml",
    ]
    js_test(
        name = name,
        size = "small",
        args = [native.package_name()],
        data = locks,
        entry_point = "//bazel/node:check_npm_lock",
        no_copy_to_bin = locks,
    )
