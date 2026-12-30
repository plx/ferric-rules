"""golangci-lint as a cached test.

golangci-lint loads packages through `go list -export`, so it needs a Go SDK, the
downloaded modules and a C compiler for the cgo package, but not the native
library. An action supplies all of them, and the test prints its report. So a
change to the engine does not lint Go again.
"""

load("@rules_go//go:def.bzl", "go_rule")
load(":module_action.bzl", "MODULE_ACTION_ATTRS", "module_action")

def _golangci_lint_test_impl(ctx):
    report = ctx.actions.declare_file(ctx.label.name + ".report")
    status = ctx.actions.declare_file(ctx.label.name + ".status")
    module_action(
        ctx,
        script = ctx.executable._script,
        arguments = [ctx.executable._lint, report, status],
        tools = [ctx.executable._lint],
        outputs = [report, status],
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
    attrs = MODULE_ACTION_ATTRS | {
        "_lint": attr.label(
            default = "@multitool//tools/golangci-lint",
            executable = True,
            cfg = "exec",
        ),
        "_script": attr.label(
            default = ":golangci_lint.sh",
            allow_single_file = True,
            executable = True,
            cfg = "exec",
        ),
    },
)
