"""Cargo's profiles as Bazel configurations.

Each rule builds itself and its dependencies in one profile, whatever the command
line says:

* `opt_*` optimizes each crate by itself. Enough for tests that need speed, and
  much cheaper than the next one.
* `release_*` is Cargo's `release` profile: fat LTO, one codegen unit, no
  symbols. For what is shipped or measured. It is `ffi-release` too: Bazel never
  sets `panic = "abort"`.
* `shipped_*` is one of the two, as the flag //bazel/rust:shipped says. For tests
  of what is shipped.

`--config=release` in .bazelrc applies the same settings to a whole command.
"""

load("@bazel_skylib//rules:native_binary.bzl", "native_test")
load("@rules_cc//cc:cc_library.bzl", "cc_library")
load("@rules_rs//rs:rust_test.bzl", "rust_test")
load("@with_cfg.bzl", "with_cfg")

# The same for a rule with a transition of its own. A transition that uses all of a
# profile shares its output with every other one that does; `lto` and
# `codegen_units` reach proc macros and build scripts, so that includes those.
OPTIMIZED_SETTINGS = {
    "//command_line_option:compilation_mode": "opt",
}

RELEASE_SETTINGS = {
    "//command_line_option:compilation_mode": "opt",
    str(Label("@rules_rust//rust/settings:codegen_units")): 1,
    str(Label("@rules_rust//rust/settings:lto")): "fat",
}

def _opt(kind):
    builder = with_cfg(kind)
    builder.set("compilation_mode", "opt")
    return builder

def _release(kind):
    builder = _opt(kind)
    builder.set(Label("@rules_rust//rust/settings:codegen_units"), 1)
    builder.set(Label("@rules_rust//rust/settings:lto"), "fat")
    builder.extend(Label("@rules_rust//rust/settings:extra_rustc_flag"), ["-Cstrip=symbols"])
    return builder

opt_files, _opt_files = _opt(native.filegroup).build()
opt_cc_library, _opt_cc_library = _opt(cc_library).build()
opt_native_test, _opt_native_test = _opt(native_test).build()
opt_rust_test, _opt_rust = _opt(rust_test).build()
release_files, _release_files = _release(native.filegroup).build()
release_cc_library, _release_cc_library = _release(cc_library).build()

def _shipped(name, fast, release, tags = [], visibility = None, **kwargs):
    # `manual`, because `//...` would build both.
    manual = tags + ["manual"]
    fast(name = name + "_fast", tags = manual, visibility = ["//visibility:private"], **kwargs)
    release(name = name + "_release", tags = manual, visibility = ["//visibility:private"], **kwargs)
    native.alias(
        name = name,
        actual = select({
            "//bazel/rust:shipped_release": name + "_release",
            "//conditions:default": name + "_fast",
        }),
        tags = tags,
        visibility = visibility,
    )

def shipped_files(name, **kwargs):
    """A filegroup whose `srcs` are built as //bazel/rust:shipped says."""
    _shipped(name, opt_files, release_files, **kwargs)

def shipped_cc_library(name, **kwargs):
    """A cc_library whose `deps` are built as //bazel/rust:shipped says."""
    _shipped(name, opt_cc_library, release_cc_library, **kwargs)
