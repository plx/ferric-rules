"""The Cargo side of a package, for the checks that run Cargo itself."""

# `[workspace] members` in the root Cargo.toml, with its globs expanded. A glob
# cannot cross Bazel packages, so the members are listed; Cargo refuses a graph
# in which one is missing that Cargo.toml names, and
# examples/users-guide/BUILD.bazel checks those that it only names by a glob.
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

def _sources_used_impl(name, visibility, sources):  # buildifier: disable=unused-variable
    used = {}
    roots = {}
    for rule in native.existing_rules().values():
        if rule["kind"] == "filegroup":  # such as `cargo_files`, which has every file
            continue
        srcs = _files(rule, "srcs")
        root = _files(rule, "crate_root") or (srcs if len(srcs) == 1 else [])
        used.update({src: True for src in srcs + root + _files(rule, "compile_data")})
        roots.update({src: True for src in root})
    unused = [
        src
        for src in sources
        # The glob of a library or program has the other programs of the crate too.
        if src not in (roots if _is_program(src) else used)
    ]
    if unused:
        fail("in no target of {}: {}".format(native.package_name(), ", ".join(unused)))

def _is_program(src):
    parts = src.split("/")
    return parts[:2] == ["src", "bin"] and (len(parts) == 3 or parts[3:] == ["main.rs"])

def _files(rule, attribute):
    value = rule.get(attribute) or []
    return [v.removeprefix(":") for v in ([value] if type(value) == "string" else value) if type(v) == "string"]

# A finalizer runs after the whole BUILD file, wherever it is called.
_sources_used = macro(
    implementation = _sources_used_impl,
    attrs = {"sources": attr.string_list(configurable = False)},
    finalizer = True,
)

def cargo_package(exclude = []):
    """Exports the manifest, and `cargo_files` with all that Cargo may read.

    It also refuses a Rust source that no target has. Cargo finds new tests,
    benches, examples and programs by their path; here one would be skipped
    without a word.

    Args:
      exclude: patterns that Cargo does not need.
    """
    if "//" + native.package_name() not in CARGO_MEMBERS:
        fail("add //{} to CARGO_MEMBERS".format(native.package_name()))
    _sources_used(
        name = "sources_used",
        sources = native.glob(["**/*.rs", "tests/c/*.c"], allow_empty = True),
    )
    native.exports_files(["Cargo.toml"], visibility = ["//visibility:public"])
    native.filegroup(
        name = "cargo_files",
        srcs = native.glob(["**"], exclude = ["**/BUILD.bazel"] + exclude),
        visibility = ["//bazel/cargo:__pkg__"],
    )
