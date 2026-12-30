"""One pinned Debian package, unpacked, for amd64 and arm64.

Bazel itself unpacks the ar and tar archives, so nothing depends on a host
dpkg, ar, tar or xz. Dependencies are not resolved: MODULE.bazel names each
package that something uses, so an update shows every changed file.
"""

_ARCHITECTURES = {
    "amd64": struct(cpu = "x86_64", loader = "ld-linux-x86-64.so.2", triplet = "x86_64-linux-gnu"),
    "arm64": struct(cpu = "aarch64", loader = "ld-linux-aarch64.so.1", triplet = "aarch64-linux-gnu"),
}

_BUILD = """\
load("@rules_cc//cc:cc_library.bzl", "cc_library")

package(default_visibility = ["//visibility:public"])
"""

_FILE = """
alias(
    name = {name},
    actual = select({choices}),
)
"""

_HEADERS = """
cc_library(
    name = "headers_{arch}",
    hdrs = glob(["{arch}/usr/include/**/*.h"]),
    includes = ["{arch}/usr/include", "{arch}/usr/include/{triplet}"],
)
"""

def _choices(labels):
    return "{" + ", ".join([
        "{}: {}".format(repr("@platforms//cpu:" + _ARCHITECTURES[arch].cpu), repr(label))
        for arch, label in labels.items()
    ]) + "}"

def _deb_package_impl(rctx):
    build = _BUILD
    found = []
    for path, sha256 in rctx.attr.debs.items():
        arch = path.removesuffix(".deb").split("_")[-1]
        found.append(arch)
        rctx.download_and_extract(
            url = [mirror + "/" + path for mirror in rctx.attr.mirrors],
            output = "deb/" + arch,
            sha256 = sha256,
            type = "deb",
        )
        payload = [
            name
            for name in ["data.tar.xz", "data.tar.zst", "data.tar.gz"]
            if rctx.path("deb/{}/{}".format(arch, name)).exists
        ]
        if len(payload) != 1:
            fail("{}: expected one payload, found {}".format(path, payload))
        rctx.extract("deb/{}/{}".format(arch, payload[0]), output = arch)
        if rctx.attr.headers:
            build += _HEADERS.format(arch = arch, triplet = _ARCHITECTURES[arch].triplet)
    if sorted(found) != sorted(_ARCHITECTURES):
        fail("{} needs one package for each of {}".format(rctx.name, _ARCHITECTURES.keys()))
    for name, path in rctx.attr.files.items():
        build += _FILE.format(name = repr(name), choices = _choices({
            arch: arch + "/" + path.format(loader = info.loader, triplet = info.triplet)
            for arch, info in _ARCHITECTURES.items()
        }))
    if rctx.attr.headers:
        build += _FILE.format(
            name = repr("headers"),
            choices = _choices({arch: "headers_" + arch for arch in found}),
        )
    rctx.file("BUILD.bazel", build, executable = False)
    return rctx.repo_metadata(reproducible = True)

deb_package = repository_rule(
    implementation = _deb_package_impl,
    attrs = {
        "debs": attr.string_dict(
            doc = "Path of each package below the mirrors' `pool/main`, and its SHA-256.",
            mandatory = True,
        ),
        "files": attr.string_dict(
            doc = "Target name to path in the package; `{triplet}` and `{loader}` vary by architecture.",
        ),
        "headers": attr.bool(doc = "Declare a `headers` library for `usr/include`."),
        "mirrors": attr.string_list(
            # The snapshot keeps every version for good; the pool drops a
            # superseded one, but answers while the snapshot service is down.
            default = [
                "https://snapshot.debian.org/archive/debian/20260801T000000Z/pool/main",
                "https://deb.debian.org/debian/pool/main",
            ],
        ),
    },
)
