"""A C++ toolchain for Rust static libraries on Apple platforms.

rustc writes a static library itself and starts no linker, but rules_rust wants
a linker path for every crate that is not an rlib. The LLVM toolchain has no iOS
target, and for macOS it would download Apple's SDK and build compiler-rt and
libc++ for nothing. This toolchain gives rules_rust its path; running it fails.
"""

load("@rules_cc//cc:cc_toolchain_config_lib.bzl", "tool_path")
load("@rules_cc//cc/common:cc_common.bzl", "cc_common")
load("@rules_cc//cc/toolchains:cc_toolchain_config_info.bzl", "CcToolchainConfigInfo")

def _archive_only_cc_toolchain_config_impl(ctx):
    return cc_common.create_cc_toolchain_config_info(
        ctx = ctx,
        toolchain_identifier = "apple_archive_only",
        target_system_name = "apple",
        target_cpu = "arm64",
        target_libc = "unknown",
        compiler = "none",
        tool_paths = [
            tool_path(name = tool, path = "/usr/bin/false")
            for tool in ["ar", "cpp", "gcc", "gcov", "ld", "nm", "objdump", "strip"]
        ],
    )

archive_only_cc_toolchain_config = rule(
    implementation = _archive_only_cc_toolchain_config_impl,
    provides = [CcToolchainConfigInfo],
)
