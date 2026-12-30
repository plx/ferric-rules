"""An offline Go module proxy for tools that insist on running the go command."""

def _go_module_proxy_impl(rctx):
    rctx.file("go.mod", rctx.read(rctx.attr.go_mod))
    rctx.file("go.sum", rctx.read(rctx.attr.go_sum))
    result = rctx.execute(
        [rctx.path(rctx.attr.go), "mod", "download"],
        environment = {
            "GOFLAGS": "-modcacherw",
            "GOMODCACHE": str(rctx.path("modcache")),
            "GOTOOLCHAIN": "local",
            "GOWORK": "off",
            "HOME": str(rctx.path(".")),
        },
    )
    if result.return_code:
        fail("go mod download failed:\n" + result.stderr)

    # GOMODCACHE/cache/download has the layout of a module proxy.
    rctx.file("BUILD.bazel", """\
exports_files(["go.mod"])

filegroup(
    name = "files",
    srcs = glob([
        "modcache/cache/download/**/*.info",
        "modcache/cache/download/**/*.mod",
        "modcache/cache/download/**/*.zip",
    ]),
    visibility = ["//visibility:public"],
)
""")
    return rctx.repo_metadata(reproducible = True)

go_module_proxy = repository_rule(
    implementation = _go_module_proxy_impl,
    doc = "Downloads the modules that go.sum pins, in the layout GOPROXY=file:// reads.",
    attrs = {
        "go": attr.label(mandatory = True, doc = "The go command of a host SDK."),
        "go_mod": attr.label(mandatory = True),
        "go_sum": attr.label(mandatory = True),
    },
)
