"""C tests of the C ABI under a sanitizer.

Rust ships its standard library instrumented for each sanitizer as a target of
its own, together with LLVM's runtime. The runtime also serves the C side, so that
nobody has to build compiler-rt.
"""

load("@rules_cc//cc:cc_library.bzl", "cc_library")
load("@rules_cc//cc:cc_test.bzl", "cc_test")
load("@with_cfg.bzl", "with_cfg")

_LINUX_X86_64 = [
    "@platforms//cpu:x86_64",
    "@platforms//os:linux",
]

# The runtime replaces functions of libc, for libc's own calls too.
_LINKOPTS = ["-Wl,--export-dynamic", "-lpthread", "-lrt", "-ldl", "-lm"]

def _instrumented(sanitizer):
    builder = with_cfg(cc_library)
    builder.set(Label(":rust_sanitizer"), sanitizer)

    # A newer rustc has newer warnings, which are not errors here.
    builder.set(Label("@rules_rust//rust/settings:extra_rustc_flag"), [])
    builder.set("extra_toolchains", [
        "@rust_sanitizer//rustc:all",
        "//bazel/sanitizers:all",
    ])
    return builder.build()

# A cc_library whose Rust `deps`, `std` included, are instrumented.
rust_asan_cc_library, _rust_asan_cc_library = _instrumented("asan")
rust_tsan_cc_library, _rust_tsan_cc_library = _instrumented("tsan")

def c_asan_ubsan_test(name, conlyopts = [], deps = [], **kwargs):
    """A C test with AddressSanitizer, LeakSanitizer and UndefinedBehaviorSanitizer.

    Rust `deps` may be uninstrumented: their malloc and free still go through
    AddressSanitizer, which is what finds leaks and wrong frees.
    """
    cc_test(
        name = name,
        conlyopts = conlyopts + [
            "-fsanitize=address,undefined",
            "-fno-sanitize-recover=all",
            "-fno-omit-frame-pointer",
        ],
        env = {
            "ASAN_OPTIONS": "detect_leaks=1:halt_on_error=1",
            "UBSAN_OPTIONS": "halt_on_error=1",
        },
        linkopts = _LINKOPTS,
        target_compatible_with = _LINUX_X86_64,
        deps = deps + ["@rust_std_gnuasan//:runtime"],
        **kwargs
    )

def c_tsan_test(name, conlyopts = [], deps = [], **kwargs):
    """A C test with ThreadSanitizer.

    Rust `deps` must come from a `rust_tsan_cc_library`: ThreadSanitizer reports
    races that uninstrumented code excludes by synchronization it cannot see.
    """
    cc_test(
        name = name,
        conlyopts = conlyopts + ["-fsanitize=thread", "-fno-omit-frame-pointer"],
        env = {"TSAN_OPTIONS": "halt_on_error=1:exitcode=66:detect_deadlocks=1"},
        linkopts = _LINKOPTS,
        target_compatible_with = _LINUX_X86_64,
        deps = deps + ["@rust_std_gnutsan//:runtime"],
        **kwargs
    )
