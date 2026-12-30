"""One test per binding over the shared semantic corpus."""

load("@rules_python//python:defs.bzl", "py_test")
load("//bindings/swift:swiftpm.bzl", "SWIFTPM_TEST_ATTRS")

# Also checked against corpus.json by the runner.
_BINDINGS = ["c", "go", "node", "python", "rust", "swift"]

# The Swift adapter compiles the package before it runs.
_EXTRA_ATTRS = {"swift": SWIFTPM_TEST_ATTRS | {"size": "medium"}}

def bindings_conformance_tests(name, adapters, **kwargs):
    """Declares <name>_<binding>_test for every binding and a suite called <name>."""
    if sorted(adapters) != _BINDINGS:
        fail("adapters must name exactly {}, got {}".format(_BINDINGS, sorted(adapters)))
    tests = []
    for binding, adapter in adapters.items():
        tests.append("{}_{}_test".format(name, binding))
        py_test(
            name = tests[-1],
            main_module = "ferric_tools.bindings_conformance",
            args = [
                "--binding={}".format(binding),
                "--adapter={}=$(rootpath {})".format(binding, adapter),
            ],
            data = [
                adapter,
                "//tests/bindings-conformance:corpus",
            ],
            deps = ["//tools/ferric-tools:bindings_conformance"],
            **({"size": "small"} | kwargs | _EXTRA_ATTRS.get(binding, {}))
        )
    native.test_suite(name = name, tests = tests)
