"""The files of the Go module, collected package by package for tests of the whole module."""

def go_module_srcs():
    """Declares `module_srcs`: the files of this package and of those below it.

    Every package of the module calls this at the end of its BUILD file. One that
    does not is an error in the package above, not a gap in the lint.

    A test that no go_test lists is an error too: `go test ./...` would run it,
    but Bazel would skip it silently.
    """
    listed = [
        src.removeprefix(":")
        for rule in native.existing_rules().values()
        if rule["kind"] == "go_test"
        for src in rule["srcs"]
    ]
    skipped = [
        test
        for test in native.glob(["**/*_test.go"], allow_empty = True)
        if test not in listed
    ]
    if skipped:
        fail("not in the srcs of a go_test: " + ", ".join(skipped))

    native.filegroup(
        name = "module_srcs",
        srcs = native.glob(
            ["**"],
            exclude = [
                "*.md",
                "BUILD.bazel",
                "lib/*.a",
            ],
        ) + [
            "//{}/{}:module_srcs".format(native.package_name(), package)
            for package in native.subpackages(
                include = ["**"],
                allow_empty = True,
            )
        ],
        visibility = ["//bindings/go:__subpackages__"],
    )
