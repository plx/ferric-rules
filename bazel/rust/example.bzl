"""The users-guide example programs."""

load("@bazel_skylib//rules:native_binary.bzl", "native_test")
load("//bazel/cargo:package.bzl", "cargo_package")
load(":defs.bzl", "ferric_rust_binary")

def users_guide_example(cargo, deps, aliases):
    """An example program, named after its folder, and a test that runs it.

    Args:
      cargo: the crate's `crate_data()`.
      deps: the crate's `all_crate_deps(normal = True)`.
      aliases: the crate's `aliases()`.
    """
    name = native.package_name().split("/")[-1]
    cargo_package()
    ferric_rust_binary(
        name = name,
        srcs = native.glob(["src/**/*.rs"]),
        aliases = aliases,
        cargo = cargo,
        compile_data = native.glob(["src/**/*.clp", "rules/**"], allow_empty = True),
        visibility = ["//visibility:public"],
        deps = deps,
    )
    native_test(
        name = "run_test",
        src = name,
        out = "run_test_bin",
        size = "small",
    )
    native.filegroup(
        name = "sources",
        srcs = native.glob(["src/**", "rules/**", "Cargo.toml"], allow_empty = True),
        visibility = ["//examples/users-guide:__pkg__"],
    )
