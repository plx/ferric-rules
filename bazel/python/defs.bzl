"""Rules for the Python binding: built once, tested on every supported interpreter."""

load("@bazel_skylib//rules:common_settings.bzl", "BuildSettingInfo")
load("@rules_python//python:defs.bzl", "PyInfo")
load("@rules_python//python:pytest_test.bzl", "pytest_test")

# Every supported CPython minor, as in `requires-python` of the binding's
# pyproject.toml, from oldest to newest. The binding uses the stable ABI of the
# first, which must be the default toolchain in //bazel:tools.MODULE.bazel.
PYTHON_VERSIONS = [
    "3.12",
    "3.13",
    "3.14",
    "3.15",
]

_PYTHON_VERSION = str(Label("@rules_python//python/config_settings:python_version"))

# `python_version` on a test reaches everything below it, so the engine would be
# compiled once per interpreter. What is built here does not depend on the
# interpreter and goes back to the default one.
_any_interpreter = transition(
    implementation = lambda _settings, _attr: {_PYTHON_VERSION: PYTHON_VERSIONS[0]},
    inputs = [],
    outputs = [_PYTHON_VERSION],
)

def _abi3_extension_impl(ctx):
    package = ctx.attr.package_name
    (cdylib,) = [f for f in ctx.files.cdylib if f.extension in ("so", "dylib")]

    # The files that maturin makes for a crate without Python sources.
    directory = "/".join([ctx.label.name, package])
    extension = ctx.actions.declare_file("{}/{}.abi3.so".format(directory, package))
    ctx.actions.symlink(output = extension, target_file = cdylib)
    init = ctx.actions.declare_file(directory + "/__init__.py")
    ctx.actions.write(init, """\
from .{0} import *

__doc__ = {0}.__doc__
if hasattr({0}, "__all__"):
    __all__ = {0}.__all__
""".format(package))

    files = depset([init, extension])
    return [
        DefaultInfo(files = files, runfiles = ctx.runfiles(transitive_files = files)),
        PyInfo(
            imports = depset(["/".join([ctx.workspace_name, ctx.label.package, ctx.label.name])]),
            transitive_sources = depset([init]),
        ),
    ]

abi3_extension = rule(
    implementation = _abi3_extension_impl,
    doc = "An importable package around a stable-ABI extension module.",
    cfg = _any_interpreter,
    attrs = {
        "cdylib": attr.label(mandatory = True, doc = "The Rust shared library."),
        "package_name": attr.string(mandatory = True, doc = "The name in `#[pymodule]`."),
    },
)

def _two_cpus(_os, _inputs):
    return {"cpu": 2}

def _maturin_dist_impl(ctx):
    out = ctx.actions.declare_directory(ctx.label.name)
    rust = ctx.toolchains["@rules_rust//rust:toolchain_type"]
    (maturin,) = [f for f in ctx.files._maturin if f.basename == "maturin"]
    python = ctx.toolchains["@rules_python//python:toolchain_type"].py3_runtime

    sources = ctx.actions.declare_file(ctx.label.name + "_sources.txt")
    lines = ctx.actions.args()
    lines.set_param_file_format("multiline")
    lines.add_all(ctx.files.srcs)
    ctx.actions.write(sources, lines)

    args = ctx.actions.args()
    args.add("--cargo", ctx.file._cargo)
    args.add("--rustc", rust.make_variables.variables["RUSTC"])
    args.add("--sysroot", rust.make_variables.variables["RUST_SYSROOT"])
    args.add("--maturin", maturin)
    args.add("--interpreter", python.interpreter)
    args.add("--vendor", ctx.file.vendor)
    args.add("--package", ctx.label.package)
    args.add("--sources", sources)
    args.add("--out", out.path)
    if ctx.var["COMPILATION_MODE"] == "opt" or ctx.attr._shipped[BuildSettingInfo].value == "release":
        args.add("--optimize")
    ctx.actions.run(
        mnemonic = "MaturinDist",
        progress_message = "Packaging %{label} with maturin",
        executable = ctx.executable._tool,
        arguments = [args],
        inputs = depset(
            ctx.files.srcs + [ctx.file._cargo, ctx.file.vendor, maturin, sources],
            transitive = [rust.all_files, python.files],
        ),
        outputs = [out],
        resource_set = _two_cpus,
    )
    return [DefaultInfo(files = depset([out]), runfiles = ctx.runfiles([out]))]

maturin_dist = rule(
    implementation = _maturin_dist_impl,
    doc = """The package's wheel and sdist, made by maturin and Cargo.

The output has the directories `wheel`, `sdist` and `sdist-wheel` with one file
each; the last wheel is built from the sdist alone. The oldest supported
interpreter builds the first wheel and the newest one the last.

With `-c opt` or `--config=shipped` the wheels are what a user gets; otherwise Cargo does not optimize,
because the build takes minutes. The sdist has only the files that `cargo_package`
exports, so it lacks the tests that `maturin sdist` includes in a checkout.""",
    cfg = _any_interpreter,
    attrs = {
        "srcs": attr.label_list(allow_files = True, mandatory = True, doc = "The Cargo workspace."),
        "vendor": attr.label(allow_single_file = True, mandatory = True, doc = "A `cargo_vendor` directory."),
        "_cargo": attr.label(
            default = "@rules_rust//cargo:current_cargo_toolchain",
            allow_single_file = True,
            cfg = "exec",
        ),
        "_shipped": attr.label(default = "//bazel/rust:shipped", providers = [BuildSettingInfo]),
        "_maturin": attr.label(default = "@ferric_python_pip//maturin:data", cfg = "exec"),
        "_tool": attr.label(default = "//bazel/python:maturin_dist", cfg = "exec", executable = True),
    },
    toolchains = [
        "@rules_python//python:toolchain_type",
        "@rules_rust//rust:toolchain_type",
    ],
)

def binding_pytest(name, **kwargs):
    """A `pytest_test` with the pytest of the binding's uv.lock."""
    pytest_test(
        name = name,
        pytest = "@ferric_python_pip//pytest",
        pytest_bazel = "@ferric_python_pip//pytest_bazel",
        pytest_randomly = "@rules_python//python:none",
        **kwargs
    )
