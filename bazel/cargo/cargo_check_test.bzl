"""`cargo check` with the Cargo and rustc of one release, as a test."""

load("@rules_shell//shell:sh_test.bzl", "sh_test")

def _is_crate_root(path):
    """Whether Cargo refuses the workspace without this file, or builds it."""
    return path.endswith(("/src/lib.rs", "/src/main.rs", "/build.rs")) or (
        path.endswith(".rs") and ("/benches/" in path or "/examples/" in path)
    )

def _checked_dependencies_impl(ctx):
    archive = ctx.actions.declare_file(ctx.label.name + ".tar.gz")
    listing = ctx.actions.declare_file(ctx.label.name + ".files")

    # The names of the crate roots decide what Cargo does here, but not their
    # contents, so a change to a source does not repeat this.
    ctx.actions.write(listing, "".join([
        file.short_path + "\n"
        for file in ctx.files.graph + [f for f in ctx.files.workspace if _is_crate_root(f.short_path)]
    ]))
    ctx.actions.run(
        executable = ctx.executable._script,
        arguments = ["dependencies", archive.path, listing.path] + ctx.attr.flags,
        inputs = ctx.files.graph + ctx.files.vendor + ctx.files.sysroot + [listing],
        outputs = [archive],
        env = ctx.attr.env | {
            "CARGO_BIN": ctx.file.cargo.path,
            "VENDOR": ctx.files.vendor[0].path,
            "WORK": ctx.attr.work,
        },
        mnemonic = "CargoCheckDependencies",
        progress_message = "Checking the crates.io packages for %{label}",
        resource_set = _all_cpus,
    )
    return DefaultInfo(files = depset([archive]))

def _all_cpus(_os, _inputs):
    return {"cpu": 4, "memory": 2048}

_checked_dependencies = rule(
    implementation = _checked_dependencies_impl,
    attrs = {
        "cargo": attr.label(allow_single_file = True, mandatory = True),
        "env": attr.string_dict(),
        "flags": attr.string_list(mandatory = True),
        "graph": attr.label(allow_files = True, mandatory = True),
        "sysroot": attr.label(allow_files = True, mandatory = True),
        "vendor": attr.label(allow_files = True, mandatory = True),
        "work": attr.string(mandatory = True),
        "workspace": attr.label(allow_files = True, mandatory = True),
        "_script": attr.label(
            default = "//bazel/cargo:cargo_check.sh",
            allow_single_file = True,
            executable = True,
            cfg = "exec",
        ),
    },
)

_PLATFORM = [
    "@platforms//cpu:x86_64",
    "@platforms//os:linux",
]

def cargo_check_test(name, repository, flags, env = {}, **kwargs):
    """Checks the workspace with the Cargo and rustc of a `cargo_sysroot`.

    Args:
      name: target name.
      repository: name of the `cargo_sysroot`, visible from the root module.
      flags: one string of `cargo check` flags for each run.
      env: extra variables.
      **kwargs: passed to `sh_test`.
    """
    cargo = "@{}//:bin/cargo".format(repository)
    sysroot = "@{}//:sysroot".format(repository)
    vendor = "@cargo_vendor//:vendor"
    work = "/tmp/ferric-" + name

    _checked_dependencies(
        name = name + "_dependencies",
        cargo = cargo,
        env = env,
        flags = flags,
        graph = "//bazel/cargo:graph",
        sysroot = sysroot,
        target_compatible_with = _PLATFORM,
        vendor = vendor,
        work = work,
        workspace = "//bazel/cargo:workspace",
    )
    sh_test(
        name = name,
        srcs = ["//bazel/cargo:cargo_check.sh"],
        args = [
            "test",
            "$(rootpath {}_dependencies)".format(name),
        ] + ["'{}'".format(f) for f in flags],
        data = [
            name + "_dependencies",
            cargo,
            sysroot,
            vendor,
            "//bazel/cargo:workspace",
        ],
        env = env | {
            "CARGO_BIN": "$(rootpath {})".format(cargo),
            "VENDOR": "$(rootpath {})".format(vendor),
            "WORK": work,
        },
        target_compatible_with = _PLATFORM,
        **kwargs
    )
