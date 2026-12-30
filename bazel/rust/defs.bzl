"""Rust macros shared by every first-party crate.

Dependencies, enabled features and lints come from Cargo.toml and Cargo.lock
through `@crates//<package>:data.bzl`; the macros below only add what Cargo does
by convention (target discovery, `cfg` checking, its environment variables).

Feature variants
----------------
`crate.from_cargo` resolves features the way `cargo build --workspace` does: the
Python and Node crates turn `serde` on, so every engine crate sees it. That
graph is the default one and carries the test suite. Other builds that Cargo
does with `-p` or `--features` are targets of their own, named with a suffix:

* `<crate>_bare`: no optional feature, as in the shipped `ferric` program.
* `<crate>_serde`: for a crate that does not have `serde` on by default.
* `<crate>_tracing`: the default features plus `tracing`.

They are targets and not a build setting because a setting would give every
crate below it, external ones included, a second output directory and a second
compilation.
"""

load("@rules_rs//rs:cargo_build_script.bzl", "cargo_build_script")
load("@rules_rs//rs:rust_binary.bzl", "rust_binary")
load("@rules_rs//rs:rust_library.bzl", "rust_library")
load("@rules_rs//rs:rust_proc_macro.bzl", "rust_proc_macro")
load("@rules_rs//rs:rust_shared_library.bzl", "rust_shared_library")
load("@rules_rs//rs:rust_static_library.bzl", "rust_static_library")
load("@rules_rs//rs:rust_test.bzl", "rust_test")
load("@rules_rust//rust:defs.bzl", "rust_clippy_test", "rust_doc", "rust_doc_test", "rustfmt_test")
load(":profiles.bzl", "opt_native_test")

# [workspace.package] in Cargo.toml.
EDITION = "2021"
RUST_VERSION = "1.75"
VERSION = "0.1.0"

BARE = "_bare"
SERDE = "_serde"
TRACING = "_tracing"

# The variants that each engine crate has besides the default one.
_CRATE_VARIANTS = {
    "//crates/ferric-rules": [BARE, TRACING],
    "//crates/ferric-rules-core": [BARE, TRACING],
    "//crates/ferric-rules-ffi": [BARE, SERDE, TRACING],
    "//crates/ferric-rules-parser": [BARE, TRACING],
    "//crates/ferric-rules-runtime": [BARE, TRACING],
}

def _variant_label(label, variant):
    if variant not in _CRATE_VARIANTS.get(label, []):
        return label
    return "{}:{}{}".format(label, label.split("/")[-1], variant)

def variant_deps(deps, variant):
    """Points first-party dependencies at the given variant, where they have it."""
    return [_variant_label(dep, variant) for dep in deps]

def variant_aliases(aliases, variant):
    """Rewrites a crate's `aliases()` for the given variant."""
    return {_variant_label(label, variant): name for label, name in aliases.items()}

def cargo_env(rust_version = RUST_VERSION):
    """The Cargo variables that first-party code and clippy read.

    Clippy takes the oldest supported compiler from CARGO_PKG_RUST_VERSION and
    does not suggest newer library functions. CARGO_MANIFEST_DIR is relative to
    the workspace root, where Bazel starts tests, so that a path built from it
    is valid in the test's runfiles.
    """
    return {
        "CARGO_MANIFEST_DIR": native.package_name(),
        "CARGO_PKG_RUST_VERSION": rust_version,
    }

# [workspace.lints.rust] unexpected_cfgs in Cargo.toml. The crates' lint_config
# has it too, but rustdoc does not read that.
_WORKSPACE_CFGS = ["kani"]

def cargo_check_cfg(cargo_features):
    """The rustc flags with which Cargo names the `cfg`s that a crate may use.

    With them, a `cfg` on a feature that Cargo.toml does not declare is an error.
    """
    return ["--check-cfg=cfg(docsrs,test)", "--check-cfg=cfg(feature, values({}))".format(
        ", ".join(["\"{}\"".format(feature) for feature in cargo_features]),
    )]

def _cargo_attrs(cargo, cargo_features, rust_version, rustc_env, rustc_flags):
    return dict(
        lint_config = cargo["lint_config"],
        rustc_env = cargo_env(rust_version) | rustc_env,
        rustc_flags = cargo_check_cfg(cargo_features) + rustc_flags,
    )

def _docs(name, cargo, cargo_features, rustc_flags = [], private = False):
    # The features are not taken from the crate.
    rust_doc(
        name = "doc" if name == native.package_name().split("/")[-1] else name + "_doc",
        crate = name,
        crate_features = cargo["crate_features"],
        rustdoc_flags = ["-Dwarnings"] + cargo_check_cfg(cargo_features) +
                        ["--check-cfg=cfg({})".format(cfg) for cfg in _WORKSPACE_CFGS] + rustc_flags +
                        (["--document-private-items"] if private else []),
    )

def ferric_rust_library(
        name,
        cargo,
        cargo_features,
        deps,
        aliases = {},
        optional_deps = [],
        rust_version = RUST_VERSION,
        rustc_env = {},
        rustc_flags = [],
        tracing_deps = [],
        **kwargs):
    """A library crate in its default variant and its others, with its docs.

    Args:
      name: target name; the Cargo package's name, so that the package's default
        target is the crate.
      cargo: the crate's `crate_data()`.
      cargo_features: the features that the crate's Cargo.toml declares.
      deps: the crate's `all_crate_deps(normal = True)`.
      aliases: the crate's `aliases()`.
      optional_deps: labels in `deps` that a Cargo feature turns on; the bare
        variant leaves them out, so that code using one without its `cfg` fails.
      rust_version: the crate's `rust-version`.
      rustc_env: more compile-time environment variables.
      rustc_flags: more compiler flags.
      tracing_deps: what the `tracing` feature adds.
      **kwargs: passed to every `rust_library`.
    """
    for optional in optional_deps:
        if optional not in deps:
            fail("{} is not a dependency of {}".format(optional, name))

    common = dict(
        srcs = native.glob(["src/**/*.rs"]),
        crate_name = cargo["crate_name"],
        edition = EDITION,
        version = VERSION,
        visibility = ["//visibility:public"],
    ) | _cargo_attrs(cargo, cargo_features, rust_version, rustc_env, rustc_flags) | kwargs

    for variant in [""] + _CRATE_VARIANTS.get("//" + native.package_name(), []):
        enabled = cargo["crate_features"]
        enabled_deps = deps
        if variant == BARE:
            enabled = []
            enabled_deps = [dep for dep in deps if dep not in optional_deps]
        elif variant == SERDE:
            enabled = enabled + ["serde"]
        elif variant == TRACING:
            enabled = enabled + [feature for feature in cargo_features if feature == "tracing"]
            enabled_deps = deps + tracing_deps
        rust_library(
            name = name + variant,
            aliases = variant_aliases(aliases, variant),
            crate_features = enabled,
            deps = variant_deps(enabled_deps, variant),
            **common
        )

    _docs(name, cargo, cargo_features, rustc_flags)
    rust_doc_test(
        name = "doc_test",
        crate = name,
        crate_features = cargo["crate_features"],
    )

def _lint_tests(name, target):
    """The lints for a target that `--config=lint //...` skips."""
    rust_clippy_test(
        name = name + "_clippy_test",
        size = "small",
        targets = [target],
    )
    rustfmt_test(
        name = name + "_rustfmt_test",
        size = "small",
        targets = [target],
    )

def ferric_rust_build_script(name, cargo, deps, data = [], rust_version = RUST_VERSION, **kwargs):
    """The crate's `build.rs`, linted.

    Args:
      name: target name, to be listed in the `deps` of the crate.
      cargo: the crate's `crate_data()`.
      deps: the crate's `all_crate_deps(build = True)`.
      data: the files that the script reads.
      rust_version: the crate's `rust-version`.
      **kwargs: passed to `cargo_build_script`.
    """
    cargo_build_script(
        name = name,
        srcs = ["build.rs"],
        crate_root = "build.rs",
        data = data,
        edition = EDITION,
        lint_config = cargo["lint_config"],
        pkg_name = cargo["package_name"],
        rustc_env = {"CARGO_PKG_RUST_VERSION": rust_version},
        version = VERSION,
        deps = deps,
        **kwargs
    )

    # The program is a target tagged `manual`.
    _lint_tests(name, name + "_")

def ferric_rust_proc_macro(
        name,
        cargo,
        cargo_features = [],
        rust_version = RUST_VERSION,
        rustc_env = {},
        rustc_flags = [],
        **kwargs):
    """A proc-macro crate, with its docs and unit tests. The arguments are those of `ferric_rust_library`."""
    rust_proc_macro(
        name = name,
        **(dict(
               srcs = native.glob(["src/**/*.rs"]),
               crate_name = cargo["crate_name"],
               edition = EDITION,
               version = VERSION,
               visibility = ["//visibility:public"],
           ) |
           _cargo_attrs(cargo, cargo_features, rust_version, rustc_env, rustc_flags) |
           kwargs)
    )
    _docs(name, cargo, cargo_features, rustc_flags)
    ferric_rust_test(
        name = "unit_tests",
        size = "small",
        cargo = cargo,
        cargo_features = cargo_features,
        crate = name,
        rust_version = rust_version,
        rustc_env = rustc_env,
        rustc_flags = rustc_flags,
    )

def ferric_rust_static_library(
        name,
        cargo,
        cargo_features,
        crate_name = None,
        features = [],
        rust_version = RUST_VERSION,
        rustc_env = {},
        rustc_flags = [],
        tags = [],
        **kwargs):
    """A crate and all it depends on as an archive for a C linker.

    Args:
      name: target name.
      cargo: the crate's `crate_data()`.
      cargo_features: the features that the crate's Cargo.toml declares.
      crate_name: names the archive, `lib<crate_name>.a`; by default `name`. It
        must be unique in the package.
      features: C++ toolchain features.
      rust_version: the crate's `rust-version`.
      rustc_env: more compile-time environment variables.
      rustc_flags: more compiler flags.
      tags: tags of the target.
      **kwargs: passed to `rust_static_library`.
    """
    rust_static_library(
        name = name,
        crate_name = crate_name or name,
        edition = EDITION,
        # Otherwise rustc copies the toolchain's libc++, libc++abi and libunwind
        # into the archive, where they collide with those of its consumer.
        features = features + ["-static_link_cpp_runtimes"],
        # The library target has the same sources.
        tags = tags + [
            "no_clippy",
            "no_rustfmt",
        ],
        version = VERSION,
        **(_cargo_attrs(cargo, cargo_features, rust_version, rustc_env, rustc_flags) | kwargs)
    )

def ferric_rust_shared_library(
        name,
        cargo,
        cargo_features,
        crate_name = None,
        rust_version = RUST_VERSION,
        rustc_env = {},
        rustc_flags = [],
        **kwargs):
    """A crate as a library that another program loads, such as an extension module.

    Args:
      name: target name.
      cargo: the crate's `crate_data()`.
      cargo_features: the features that the crate's Cargo.toml declares.
      crate_name: names the library, `lib<crate_name>.so`; by default `name`. It
        must be unique in the package.
      rust_version: the crate's `rust-version`.
      rustc_env: more compile-time environment variables.
      rustc_flags: more compiler flags.
      **kwargs: passed to `rust_shared_library`.
    """
    rust_shared_library(
        name = name,
        # Otherwise it needs the toolchain's libc++, libc++abi and libunwind,
        # which nothing finds outside bazel-out.
        cc_runtime_linkage = "static",
        crate_name = crate_name or name,
        edition = EDITION,
        version = VERSION,
        **(dict(crate_features = cargo["crate_features"]) |
           _cargo_attrs(cargo, cargo_features, rust_version, rustc_env, rustc_flags) |
           kwargs)
    )

def ferric_rust_binary(
        name,
        cargo,
        cargo_features = [],
        doc = True,
        rust_version = RUST_VERSION,
        rustc_env = {},
        rustc_flags = [],
        **kwargs):
    """A `rust_binary` with the environment, lints and docs that Cargo gives it.

    Args:
      name: target name.
      cargo: the crate's `crate_data()`.
      cargo_features: the features that the crate's Cargo.toml declares.
      doc: whether `cargo doc` documents the program.
      rust_version: the crate's `rust-version`.
      rustc_env: more compile-time environment variables.
      rustc_flags: more compiler flags.
      **kwargs: passed to `rust_binary`.
    """
    rust_binary(
        name = name,
        **(dict(
               crate_features = cargo["crate_features"],
               crate_name = cargo["crate_name"],
               edition = EDITION,
               version = VERSION,
           ) |
           _cargo_attrs(cargo, cargo_features, rust_version, rustc_env, rustc_flags) |
           kwargs)
    )
    if doc:
        _docs(name, cargo, cargo_features, rustc_flags, private = True)

def ferric_rust_test(
        name,
        cargo,
        cargo_features,
        crate = None,
        rust_version = RUST_VERSION,
        rustc_env = {},
        rustc_flags = [],
        test_rule = rust_test,
        **kwargs):
    """A `rust_test` with the environment and lints that Cargo gives a test.

    Args:
      name: target name.
      cargo: the crate's `crate_data()`.
      cargo_features: the features that the crate's Cargo.toml declares.
      crate: the crate whose unit tests to run; without it, `srcs` is the test.
      rust_version: the crate's `rust-version`.
      rustc_env: more compile-time environment variables.
      rustc_flags: more compiler flags.
      test_rule: `rust_test`, or a variant such as `opt_rust_test`.
      **kwargs: passed to `test_rule`.
    """

    # Cargo builds every test with the features of its package. rules_rust does
    # not take them from `crate`: without them here, tests behind a `cfg(feature)`
    # would vanish and the target would still pass.
    attrs = dict(crate = crate, crate_features = cargo["crate_features"]) | (
        dict() if crate else dict(edition = EDITION, version = VERSION)
    ) | _cargo_attrs(cargo, cargo_features, rust_version, rustc_env, rustc_flags) | kwargs
    test_rule(name = name, **attrs)
    if test_rule != rust_test:
        # The lints do not see through a variant.
        plain = name + "_plain"
        rust_test(name = plain, **(attrs | {"tags": ["manual"]}))
        _lint_tests(name, plain)

def ferric_rust_integration_tests(
        name,
        srcs,
        deps,
        modules = {},
        overrides = {},
        shared_srcs = [],
        **kwargs):
    """One test target for each file in `tests/`, as Cargo does, and a suite.

    Args:
      name: name of the `test_suite` with all of them.
      srcs: the crate roots, normally `glob(["tests/*.rs"])`.
      deps: dependencies of every test.
      modules: extra sources for a crate root, by its file stem.
      overrides: extra attributes for a crate root, by its file stem.
      shared_srcs: extra sources for every crate root.
      **kwargs: passed to every `ferric_rust_test`.
    """
    tests = [src.split("/")[-1].removesuffix(".rs") for src in srcs]
    for stem in list(modules) + list(overrides):
        if stem not in tests:
            fail("{} is not one of the tests of {}".format(stem, name))
    for src, stem in zip(srcs, tests):
        ferric_rust_test(
            name = stem,
            srcs = [src] + shared_srcs + modules.get(stem, []),
            crate_root = src,
            deps = deps,
            **(kwargs | overrides.get(stem, {}))
        )
    native.test_suite(name = name, tests = tests)

def ferric_rust_benches(name, srcs, deps, shared_srcs = [], **kwargs):
    """One Criterion program for each file in `benches/`.

    Measure with `bazel run --config=release <label> -- --bench`. Other builds
    only compile and lint them, as `cargo clippy --all-targets` does.
    `<bench>_smoke_test` runs each benchmark once, which checks its results. These
    tests are `manual`, with the tag `bench-smoke` for finding them.

    Args:
      name: name of the filegroup with all of them.
      srcs: the crate roots.
      deps: dependencies of every bench.
      shared_srcs: modules that the roots include.
      **kwargs: passed to every `ferric_rust_binary`.
    """
    benches = []
    for src in srcs:
        stem = src.split("/")[-1].removesuffix(".rs")
        ferric_rust_binary(
            name = stem,
            testonly = True,
            srcs = [src] + shared_srcs,
            crate_name = stem,
            crate_root = src,
            doc = False,
            deps = deps,
            **kwargs
        )

        # Without `--bench`, Criterion runs in its test mode.
        opt_native_test(
            name = stem + "_smoke_test",
            size = "medium",
            src = stem,
            tags = [
                "bench-smoke",
                "manual",
            ],
        )
        benches.append(stem)
    native.filegroup(name = name, testonly = True, srcs = benches)
