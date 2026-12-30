"""What the container images have in common."""

LINUX = ["@platforms//os:linux"]

# An image is for Linux on every host; Docker on macOS runs the ones for its CPU.
LINUX_PLATFORM_OF_HOST = select({
    "@llvm//platforms/config:macos_aarch64": "@llvm//platforms:linux_aarch64",
    "@llvm//platforms/config:macos_x86_64": "@llvm//platforms:linux_x86_64",
    "//conditions:default": None,
})
