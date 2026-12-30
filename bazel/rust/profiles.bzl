"""Cargo's profiles as Bazel settings, for transitions.

A transition that uses all of a profile shares its output with every other one
that does, the compilers' helper programs included.
"""

# `cargo build` with the dev profile is the default compilation mode, and
# [profile.release] without its link-time optimization is this.
OPTIMIZED_SETTINGS = {
    "//command_line_option:compilation_mode": "opt",
}

# [profile.release] in Cargo.toml: what ships.
RELEASE_SETTINGS = {
    "//command_line_option:compilation_mode": "opt",
    str(Label("@rules_rust//rust/settings:codegen_units")): 1,
    str(Label("@rules_rust//rust/settings:lto")): "fat",
}
