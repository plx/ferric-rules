"""Rules for the Python binding: built once, tested on every supported interpreter."""

load("@rules_python//python:defs.bzl", "PyInfo")
load("@rules_python//python:pytest_test.bzl", "pytest_test")

# Every supported CPython minor, as in `requires-python` of the binding's
# pyproject.toml. The first is the oldest, whose stable ABI the binding uses,
# and must be the default toolchain in //bazel:tools.MODULE.bazel.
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

def binding_pytest(name, **kwargs):
    """A `pytest_test` with the pytest of the binding's uv.lock."""
    pytest_test(
        name = name,
        pytest = "@ferric_python_pip//pytest",
        pytest_bazel = "@ferric_python_pip//pytest_bazel",
        pytest_randomly = "@rules_python//python:none",
        **kwargs
    )
