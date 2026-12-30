"""Test macro for the ferric-tools pytest suite."""

load("@rules_python//python:pytest_test.bzl", "pytest_test")

def ferric_pytest(name, deps, size = "small", **kwargs):
    """Runs tests/<name>.py under pytest as its own cacheable test target."""
    pytest_test(
        name = name,
        size = size,
        srcs = ["tests/{}.py".format(name)],
        pytest = "@ferric_tools_pip//pytest",
        pytest_bazel = "@ferric_tools_pip//pytest_bazel",
        pytest_randomly = "@rules_python//python:none",
        deps = deps,
        **kwargs
    )

def ferric_pytest_inventory(files):
    """Fails the build when a test file has no target. Call it last."""
    for file in files:
        name = file.removeprefix("tests/").removesuffix(".py")
        if not native.existing_rule(name):
            fail("tests/{}.py has no ferric_pytest target".format(name))
