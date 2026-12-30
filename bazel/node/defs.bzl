"""Shared by the packages that run Node programs."""

load("@aspect_rules_js//js:defs.bzl", "js_test")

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
