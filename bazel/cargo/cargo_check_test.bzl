"""`cargo check` with the Cargo and rustc of one release, as a test."""

load("@rules_shell//shell:sh_test.bzl", "sh_test")

def cargo_check_test(name, repository, flags, env = {}, **kwargs):
    """Checks the workspace with the Cargo and rustc of a `cargo_sysroot`.

    Args:
      name: target name.
      repository: name of the `cargo_sysroot`, visible from the root module.
      flags: one string of `cargo check` flags for each run.
      env: extra variables.
      **kwargs: passed to `sh_test`.
    """
    sh_test(
        name = name,
        srcs = ["//bazel/cargo:cargo_check_test.sh"],
        args = ["'{}'".format(f) for f in flags],
        data = [
            "//bazel/cargo:workspace",
            "@cargo_vendor//:vendor",
            "@{}//:bin/cargo".format(repository),
            "@{}//:sysroot".format(repository),
        ],
        env = {
            "CARGO_BIN": "$(rootpath @{}//:bin/cargo)".format(repository),
            "VENDOR": "$(rootpath @cargo_vendor//:vendor)",
        } | env,
        target_compatible_with = [
            "@platforms//cpu:x86_64",
            "@platforms//os:linux",
        ],
        **kwargs
    )
