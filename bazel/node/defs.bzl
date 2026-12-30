"""Shared by the packages that run Node programs."""

load("@aspect_rules_js//js:defs.bzl", "js_test")

# The site is built and tested with Node 24. Everything else uses the default
# toolchain, which is the oldest release line that @ferric-rules/node supports.
NODE24 = select({
    "//bazel/node:linux_aarch64": "@node24_linux_arm64//:node_toolchain",
    "//bazel/node:linux_x86_64": "@node24_linux_amd64//:node_toolchain",
    "//bazel/node:macos_aarch64": "@node24_darwin_arm64//:node_toolchain",
})

def npm_lock_test(name = "npm_lock_test", pnpm = True):
    """Checks package-lock.json against package.json, and pnpm-lock.yaml against both.

    npm and the advisory scan read package-lock.json. Bazel installs from the
    pnpm-lock.yaml that `pnpm import` derives from it.

    Args:
      name: target name.
      pnpm: whether Bazel installs the packages, so that there is a pnpm-lock.yaml.
    """
    pnpm_lock = ["pnpm-lock.yaml"] if pnpm else []
    files = [
        "package.json",
        "package-lock.json",
    ] + pnpm_lock
    js_test(
        name = name,
        size = "small",
        args = [native.package_name()] + pnpm_lock,
        data = files,
        entry_point = "//bazel/node:check_npm_lock",
        include_npm = True,
        no_copy_to_bin = files,
    )
