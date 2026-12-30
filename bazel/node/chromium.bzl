"""Fetches the Chrome Headless Shell that the locked Playwright release expects."""

load("@bazel_tools//tools/build_defs/repo:http.bzl", "http_archive")

_BUILD = """\
package(default_visibility = ["//visibility:public"])

filegroup(
    name = "files",
    srcs = glob(["**"], exclude = ["BUILD.bazel"]),
)

alias(
    name = "binary",
    actual = "chrome-headless-shell",
)
"""

_URL = "https://cdn.playwright.dev/builds/cft/{version}/{platform}/chrome-headless-shell-{platform}.zip"

def _chromium_impl(module_ctx):
    pin = json.decode(module_ctx.read(Label("//site:chromium.json")))
    for platform, integrity in pin["integrity"].items():
        http_archive(
            name = "chromium_" + platform.replace("-", "_"),
            build_file_content = _BUILD,
            integrity = integrity,
            strip_prefix = "chrome-headless-shell-" + platform,
            url = _URL.format(version = pin["version"], platform = platform),
        )
    return module_ctx.extension_metadata(reproducible = True)

chromium = module_extension(implementation = _chromium_impl)
