"""The Cargo side of a package, for the checks that run Cargo itself."""

# `[workspace] members` in the root Cargo.toml, with its globs expanded. A glob
# cannot cross Bazel packages, so the members are listed; Cargo refuses a graph
# in which one is missing that Cargo.toml names.
CARGO_MEMBERS = [
    "//crates/ferric-rules",
    "//crates/ferric-rules-bench-gen",
    "//crates/ferric-rules-cli",
    "//crates/ferric-rules-core",
    "//crates/ferric-rules-ffi",
    "//crates/ferric-rules-ffi-macros",
    "//crates/ferric-rules-napi",
    "//crates/ferric-rules-parser",
    "//crates/ferric-rules-python",
    "//crates/ferric-rules-runtime",
    "//examples/users-guide/00-getting-started",
    "//examples/users-guide/00-landing",
    "//examples/users-guide/01-minimal-embedding",
    "//examples/users-guide/02-ordered-vs-template",
    "//examples/users-guide/03-salience-and-guards",
    "//examples/users-guide/04-pattern-menagerie",
    "//examples/users-guide/05-rhs-actions",
    "//examples/users-guide/06-functions-and-generics",
    "//examples/users-guide/07-globals",
    "//examples/users-guide/08-modules-and-focus",
    "//examples/users-guide/09-driving-from-rust",
    "//examples/users-guide/10-io-channels",
    "//examples/users-guide/11-configuration",
    "//examples/users-guide/12-error-handling",
    "//examples/users-guide/13-snapshots",
    "//examples/users-guide/14-pipeline",
    "//tools/bindings-conformance-adapter",
    "//tools/users-guide-sync",
]

def cargo_package(exclude = []):
    """Exports the manifest, and `cargo_files` with all that Cargo may read.

    Args:
      exclude: patterns that Cargo does not need.
    """
    if "//" + native.package_name() not in CARGO_MEMBERS:
        fail("add //{} to CARGO_MEMBERS".format(native.package_name()))
    native.exports_files(["Cargo.toml"], visibility = ["//visibility:public"])
    native.filegroup(
        name = "cargo_files",
        srcs = native.glob(["**"], exclude = ["**/BUILD.bazel"] + exclude),
        visibility = ["//bazel/cargo:__pkg__"],
    )
