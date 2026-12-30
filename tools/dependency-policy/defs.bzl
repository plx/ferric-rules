"""Test macros for the dependency checks.

`requires-network` opens the sandbox for one test. `external` tells Bazel never
to reuse a result: advisories are published without a change in this repository.
CI finds these tests by the tag `advisories`, to keep them from failing a pull
request that does not change the locked dependencies.
"""

load("@rules_python//python:defs.bzl", "py_binary", "py_test")
load("@rules_shell//shell:sh_test.bzl", "sh_test")

_CARGO = "@rules_rust//cargo:current_cargo_toolchain"
_RUSTC = "@rules_rust//rust/toolchain:current_rustc_files"
_INPUTS = ["//bazel/cargo:graph", "//:cargo_policy"]
_LIVE = ["advisories", "external", "requires-network"]

# How to reach the network from here, for a machine behind a proxy with a
# certificate of its own. Only tests that use the network see these: a variable
# that a test inherits is part of its cache key.
_NETWORK_ENV = [
    "CARGO_HTTP_CAINFO",
    "HTTPS_PROXY",
    "NODE_EXTRA_CA_CERTS",
    "NO_PROXY",
    "REQUESTS_CA_BUNDLE",
    "SSL_CERT_FILE",
]

def _cargo_policy(rule, name, action, tool, args = [], **kwargs):
    rule(
        name = name,
        main_module = "cargo_policy",
        deps = [":cargo_policy"],
        args = [
            "--cargo=$(rootpath {})".format(_CARGO),
            "--rustc=$(rootpath {})".format(_RUSTC),
            "--tool=$(rootpath {})".format(tool),
        ] + args + [action] + ["$(rootpaths {})".format(label) for label in _INPUTS],
        data = _INPUTS + [_CARGO, _RUSTC, tool],
        **kwargs
    )

def cargo_policy_test(name, action, tool, live = False, **kwargs):
    _cargo_policy(
        py_test,
        name,
        action,
        tool,
        env_inherit = _NETWORK_ENV,
        tags = _LIVE if live else ["requires-network"],
        **kwargs
    )

def cargo_policy_binary(name, action, tool, args, **kwargs):
    _cargo_policy(py_binary, name, action, tool, args = args, **kwargs)

def npm_audit_test(name, package):
    files = [package + ":package.json", package + ":package-lock.json"]
    sh_test(
        name = name,
        size = "small",
        srcs = ["npm_audit.sh"],
        args = ["$(rootpath @nodejs_host//:npm)", "$(rootpath {})".format(files[1])],
        data = files + ["@nodejs_host//:npm", "@nodejs_host//:npm_files"],
        env_inherit = _NETWORK_ENV,
        tags = _LIVE,
    )

def uv_project_tests(name, package):
    """<name>_audit_test scans the lockfile; <name>_lock_test compares it with pyproject.toml."""
    lock = package + ":uv.lock"
    files = [lock, package + ":pyproject.toml", "@uv//:uv"]
    sh_test(
        name = name + "_audit_test",
        size = "small",
        srcs = ["pip_audit.sh"],
        args = ["$(rootpath @uv//:uv)", "$(rootpath :pip_audit)", "$(rootpath {})".format(lock)],
        data = files + [":pip_audit"],
        env_inherit = _NETWORK_ENV,
        tags = _LIVE,
    )
    sh_test(
        name = name + "_lock_test",
        size = "small",
        srcs = ["uv_lock_check.sh"],
        args = ["$(rootpath @uv//:uv)", "$(rootpath {})".format(lock)],
        data = files,
    )
