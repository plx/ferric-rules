"""golangci-lint as a cached test.

golangci-lint loads packages through `go list -export`, so it needs a Go SDK, the
downloaded modules and a C compiler for the cgo package, but not the native
library. An action supplies all of them, and the test prints its report. So a
change to the engine does not lint Go again.
"""

load("@rules_go//go:def.bzl", "go_context", "go_rule")

def _golangci_lint_test_impl(ctx):
    go = go_context(ctx)
    report = ctx.actions.declare_file(ctx.label.name + ".report")
    status = ctx.actions.declare_file(ctx.label.name + ".status")

    args = ctx.actions.args()
    args.add_all([report, status, ctx.executable._lint, go.sdk.root_file, ctx.file._modules_root, ctx.label.package])
    args.add_all(ctx.files.srcs)
    ctx.actions.run(
        executable = ctx.executable._script,
        arguments = [args],
        inputs = depset(
            ctx.files.srcs + ctx.files._modules + [ctx.file._modules_root, go.sdk.root_file, go.sdk.go],
            transitive = [go.sdk.srcs, go.sdk.tools, go.sdk.headers, go.cc_toolchain_files],
        ),
        tools = [ctx.executable._lint],
        outputs = [report, status],
        env = {
            "CC": go.cgo_tools.c_compiler_path,
            "CGO_CFLAGS": " ".join(go.cgo_tools.c_compile_options),
            "CGO_LDFLAGS": " ".join(go.cgo_tools.ld_executable_options),
        },
        mnemonic = "GolangciLint",
        progress_message = "Running golangci-lint on %{label}",
    )

    test = ctx.actions.declare_file(ctx.label.name + ".sh")
    ctx.actions.write(
        test,
        "#!/bin/sh\ncat {report}\nexit \"$(cat {status})\"\n".format(
            report = report.short_path,
            status = status.short_path,
        ),
        is_executable = True,
    )
    return DefaultInfo(executable = test, runfiles = ctx.runfiles([report, status]))

golangci_lint_test = go_rule(
    _golangci_lint_test_impl,
    test = True,
    attrs = {
        "srcs": attr.label_list(
            allow_files = True,
            doc = "The whole Go module of this package: sources, headers, go.mod, go.sum and .golangci.yml.",
        ),
        "_lint": attr.label(
            default = "@multitool//tools/golangci-lint",
            executable = True,
            cfg = "exec",
        ),
        "_modules": attr.label(default = "@go_module_proxy//:files"),
        "_modules_root": attr.label(default = "@go_module_proxy//:go.mod", allow_single_file = True),
        "_script": attr.label(
            default = ":golangci_lint.sh",
            allow_single_file = True,
            executable = True,
            cfg = "exec",
        ),
    },
)
