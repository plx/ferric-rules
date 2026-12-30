"""The Go modules of go.mod, from the go command itself."""

def _go_modules_impl(rctx):
    rctx.file("go.mod", rctx.read(rctx.attr.go_mod))
    rctx.file("go.sum", rctx.read(rctx.attr.go_sum))
    result = rctx.execute(
        [rctx.path(rctx.attr.go), "mod", "download", "-json"],
        environment = {
            "GOFLAGS": "-modcacherw",
            "GOMODCACHE": str(rctx.path("modcache")),
            "GOTOOLCHAIN": "local",
            "GOWORK": "off",
            "HOME": str(rctx.path(".")),
        },
    )
    if result.return_code:
        fail("go mod download failed:\n" + result.stdout + result.stderr)

    # One JSON object after the other. Out of the module cache, so that the paths
    # do not contain a version.
    for text in result.stdout.split("\n}\n"):
        if text:
            module = json.decode(text + "}")
            rctx.rename(module["Dir"], "modules/" + module["Path"])
    rctx.file("BUILD.bazel", rctx.read(rctx.attr.build_file))
    return rctx.repo_metadata(reproducible = True)

go_modules = repository_rule(
    implementation = _go_modules_impl,
    doc = """Downloads the modules that go.sum pins, with the go command, which checks them.

`modules/PATH` has the sources of each. `modcache/cache/download` has the layout
that GOPROXY=file:// reads, for tools that insist on running the go command.

Gazelle's go_deps does this too, but compiles its own tools on every machine first.
""",
    attrs = {
        "build_file": attr.label(mandatory = True),
        "go": attr.label(mandatory = True, doc = "The go command of a host SDK."),
        "go_mod": attr.label(mandatory = True),
        "go_sum": attr.label(mandatory = True),
    },
)
