"""The tests of the Go module as its users build them: with the go command.

rules_go compiles the module by its own rules. It ignores the `#cgo LDFLAGS` line
that finds the native library, and the go_test targets link an engine with debug
assertions. Here an action links every test with the go command and the release
library, and the test runs them.
"""

load("@rules_go//go:def.bzl", "go_rule")
load(":module_action.bzl", "MODULE_ACTION_ATTRS", "module_action")

def _go_command_test_impl(ctx):
    programs = ctx.actions.declare_directory(ctx.label.name + ".programs")
    module_action(
        ctx,
        script = ctx.executable._script,
        arguments = [ctx.file.library, ctx.attr.library_path, ctx.file._unwinder, programs],
        inputs = [ctx.file.library, ctx.file._unwinder],
        outputs = [programs],
        mnemonic = "GoCommandLink",
        progress_message = "Linking the tests of %{label} with the go command",
    )

    test = ctx.actions.declare_file(ctx.label.name + ".sh")
    ctx.actions.expand_template(
        template = ctx.file._runner,
        output = test,
        substitutions = {
            "{module}": ctx.label.package,
            "{programs}": programs.short_path,
        },
        is_executable = True,
    )
    return DefaultInfo(
        executable = test,
        # Some tests read the sources of their package.
        runfiles = ctx.runfiles([programs] + ctx.files.srcs),
    )

go_command_test = go_rule(
    _go_command_test_impl,
    test = True,
    attrs = MODULE_ACTION_ATTRS | {
        "library": attr.label(
            allow_single_file = [".a"],
            doc = "The native library that the module links.",
            mandatory = True,
        ),
        "library_path": attr.string(
            doc = "Where the `#cgo LDFLAGS` line looks for it, relative to the module.",
            mandatory = True,
        ),
        "_runner": attr.label(
            default = ":go_command_test.sh.tpl",
            allow_single_file = True,
        ),
        "_script": attr.label(
            default = ":go_command_link.sh",
            allow_single_file = True,
            executable = True,
            cfg = "exec",
        ),
        "_unwinder": attr.label(
            default = "@llvm//runtimes/libunwind:libunwind.static",
            allow_single_file = [".a"],
        ),
    },
)
