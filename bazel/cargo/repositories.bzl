"""Repositories for the few checks that need Cargo itself.

`cargo_sysroot` is a Rust release laid out as rustup would, for releases that
rules_rs cannot provision or that must stay apart from the build's toolchain.
`cargo_vendor` holds every crates.io package of a Cargo.lock as a Cargo directory
source, so that Cargo runs without a network.
"""

def _cargo_sysroot_impl(rctx):
    triple = rctx.attr.triple
    for component in rctx.attr.sha256s:
        prefix = "rust-std-" + triple if component == "rust-std" else component
        name = "{}-{}-{}".format(component, rctx.attr.version, triple)
        rctx.download_and_extract(
            "https://static.rust-lang.org/dist/{}.tar.xz".format(name),
            sha256 = rctx.attr.sha256s[component],
            strip_prefix = "{}/{}".format(name, prefix),
        )
    rctx.delete("share")
    rctx.delete("manifest.in")
    rctx.file("BUILD.bazel", """\
package(default_visibility = ["//visibility:public"])

exports_files(["bin/cargo", "bin/rustc"])

filegroup(
    name = "sysroot",
    srcs = glob(["bin/**", "lib/**", "libexec/**"], allow_empty = True),
)
""")
    return rctx.repo_metadata(reproducible = True)

cargo_sysroot = repository_rule(
    implementation = _cargo_sysroot_impl,
    attrs = {
        "sha256s": attr.string_dict(mandatory = True, doc = "Of each component to install: rustc, rust-std, and optionally cargo."),
        "triple": attr.string(default = "x86_64-unknown-linux-gnu"),
        "version": attr.string(mandatory = True),
    },
)

_CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"

def _field(line, name):
    prefix = name + ' = "'
    return line[len(prefix):-1] if line.startswith(prefix) else None

def _locked_packages(lockfile):
    """The crates.io packages of a Cargo.lock, whose format has one field per line."""
    packages = []
    for block in lockfile.split("\n[[package]]\n")[1:]:
        fields = {}
        for line in block.split("\n"):
            for name in ["name", "version", "source", "checksum"]:
                value = _field(line, name)
                if value != None:
                    fields[name] = value
        source = fields.get("source")
        if source == _CRATES_IO:
            packages.append(struct(**fields))
        elif source:
            fail("cargo_vendor supports crates.io only: " + source)
    return packages

def _cargo_vendor_impl(rctx):
    packages = _locked_packages(rctx.read(rctx.attr.cargo_lock))
    downloads = []
    for package in packages:
        stem = "{}-{}".format(package.name, package.version)
        downloads.append((package, stem, rctx.download(
            "https://static.crates.io/crates/{}/{}.crate".format(package.name, stem),
            output = "archives/{}.tar.gz".format(stem),
            sha256 = package.checksum,
            block = False,
        )))
    for package, stem, download in downloads:
        download.wait()
        rctx.extract("archives/{}.tar.gz".format(stem), output = "vendor")
        rctx.file(
            "vendor/{}/.cargo-checksum.json".format(stem),
            json.encode({"files": {}, "package": package.checksum}),
        )

        # A package must not hide its files from the glob below.
        for name in ["BUILD", "BUILD.bazel"]:
            rctx.delete("vendor/{}/{}".format(stem, name))
    rctx.delete("archives")
    rctx.file("BUILD.bazel", """\
# One directory artifact, so that a test does not carry thousands of links.
exports_files(["vendor"], visibility = ["//visibility:public"])
""")
    return rctx.repo_metadata(reproducible = True)

cargo_vendor = repository_rule(
    implementation = _cargo_vendor_impl,
    attrs = {
        "cargo_lock": attr.label(mandatory = True, allow_single_file = True),
    },
)
