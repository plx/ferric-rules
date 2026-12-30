"""Cargo commands with the Cargo and rustc of one release, as a test."""

load("@rules_shell//shell:sh_test.bzl", "sh_test")

def _is_crate_root(path):
    """Whether Cargo refuses the workspace without this file, or builds it."""
    return path.endswith(("/src/lib.rs", "/src/main.rs", "/build.rs")) or (
        path.endswith(".rs") and ("/benches/" in path or "/examples/" in path)
    )

def _dependencies_impl(ctx):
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
        arguments = ["dependencies", archive.path, listing.path] + ctx.attr.commands,
        inputs = ctx.files.graph + ctx.files.vendor + ctx.files.sysroot + [listing],
        outputs = [archive],
        env = ctx.attr.env | {
            "CARGO_BIN": ctx.file.cargo.path,
            "VENDOR": ctx.files.vendor[0].path,
            "WORK": ctx.attr.work,
        },
        mnemonic = "CargoDependencies",
        progress_message = "Compiling the crates.io packages for %{label}",
        resource_set = _all_cpus,
    )
    return DefaultInfo(files = depset([archive]))

def _all_cpus(_os, _inputs):
    return {"cpu": 4, "memory": 2048}

_dependencies = rule(
    implementation = _dependencies_impl,
    attrs = {
        "cargo": attr.label(allow_single_file = True, mandatory = True),
        "commands": attr.string_list(mandatory = True),
        "env": attr.string_dict(),
        "graph": attr.label(allow_files = True, mandatory = True),
        "sysroot": attr.label(allow_files = True, mandatory = True),
        "vendor": attr.label(allow_files = True, mandatory = True),
        "work": attr.string(mandatory = True),
        "workspace": attr.label(allow_files = True, mandatory = True),
        "_script": attr.label(
            default = "//bazel/cargo:cargo_test.sh",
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

def cargo_test(name, repository, commands, creates = [], env = {}, **kwargs):
    """Runs Cargo on the workspace, with the Cargo and rustc of a `cargo_sysroot`.

    A command that links uses the machine's `cc`, as for any user of Cargo.

    Args:
      name: target name.
      repository: name of the `cargo_sysroot`, visible from the root module.
      commands: one string for each run, such as "check --workspace".
      creates: files that they have to leave in the target directory.
      env: extra variables.
      **kwargs: passed to `sh_test`.
    """
    cargo = "@{}//:bin/cargo".format(repository)
    sysroot = "@{}//:sysroot".format(repository)
    vendor = "@cargo_vendor//:vendor"
    work = "/tmp/ferric-" + name

    _dependencies(
        name = name + "_dependencies",
        cargo = cargo,
        commands = commands,
        env = env,
        graph = "//bazel/cargo:graph",
        sysroot = sysroot,
        target_compatible_with = _PLATFORM,
        vendor = vendor,
        work = work,
        workspace = "//bazel/cargo:workspace",
    )
    sh_test(
        name = name,
        srcs = ["//bazel/cargo:cargo_test.sh"],
        args = [
            "test",
            "$(rootpath {}_dependencies)".format(name),
        ] + ["'{}'".format(command) for command in commands],
        data = [
            name + "_dependencies",
            cargo,
            sysroot,
            vendor,
            "//bazel/cargo:workspace",
        ],
        env = env | {
            "CARGO_BIN": "$(rootpath {})".format(cargo),
            "CREATES": " ".join(creates),
            "VENDOR": "$(rootpath {})".format(vendor),
            "WORK": work,
        },
        target_compatible_with = _PLATFORM,
        **kwargs
    )
