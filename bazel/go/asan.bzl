"""go_test under AddressSanitizer and LeakSanitizer.

rules_go has a race and an msan mode, but no asan mode. What `go test -asan`
does is the "asan" build tag, -asan for the compiler and the linker, and
external linking, and rules_go has a setting for each. The go command
also instruments the C code of cgo packages; the `copts` of such a go_library
have to do that here.

The sanitizer runtime is the one that Rust ships; see //bazel/sanitizers.
go_asan_runtime.patch keeps `-fsanitize=address` out of Go's runtime/asan, or
clang would look for a runtime of its own, which the C++ toolchain lacks.

A report names functions if the machine has llvm-symbolizer and the command
`--strip=never`: rules_go strips `fastbuild` programs, and with_cfg cannot set that
option for a rule that it can reset.
"""

load("@rules_go//go:def.bzl", "go_test")
load("@with_cfg.bzl", "with_cfg")

_builder = with_cfg(go_test)
_builder.extend(Label("@rules_go//go/config:tags"), ["asan"])
_builder.extend(Label("@rules_go//go/config:gc_goopts"), ["-asan"])
_builder.extend(Label("@rules_go//go/config:gc_linkopts"), [
    "-asan",
    "-linkmode=external",
    # The runtime replaces functions of libc, for libc's own calls too.
    "-extldflags=-Wl,--export-dynamic",
])
_builder.set(Label("@rules_go//go/config:race"), False)
_builder.set(Label("@rules_go//go/toolchain:sdk_version"), "1.25.14")
_builder.set(Label("//bazel/sanitizers:rust_sanitizer"), "asan")
_builder.resettable(Label(":go_asan_original_settings"))
_go_asan_test, go_asan_reset = _builder.build()

def go_asan_test(name, env = {}, **kwargs):
    _go_asan_test(
        name = name,
        env = {"ASAN_OPTIONS": "detect_leaks=1:halt_on_error=1"} | env,
        target_compatible_with = [
            "@platforms//cpu:x86_64",
            "@platforms//os:linux",
        ],
        **kwargs
    )
