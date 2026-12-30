"""An action that runs the go command on a copy of the Go module, offline."""

load("@rules_go//go:def.bzl", "go_context")

MODULE_ACTION_ATTRS = {
    "srcs": attr.label_list(
        allow_files = True,
        doc = "The whole Go module of this package: sources, headers, go.mod, go.sum and .golangci.yml.",
        mandatory = True,
    ),
    "_module_env": attr.label(default = "//bazel/go:module_env.sh", allow_single_file = True),
    "_modules": attr.label(default = "@go_module_proxy//:files"),
    "_modules_root": attr.label(default = "@go_module_proxy//:go.mod", allow_single_file = True),
}

def module_action(ctx, script, arguments, outputs, inputs = [], tools = [], **kwargs):
    """Runs `script`, which sources module_env.sh, on ctx.files.srcs.

    Args:
      ctx: the context of a go_rule with MODULE_ACTION_ATTRS.
      script: the executable.
      arguments: what the script takes between the module's place and its files.
      outputs: the outputs of the action.
      inputs: files other than the module, the SDK and the C toolchain.
      tools: programs that the script starts.
      **kwargs: passed to ctx.actions.run.
    """
    go = go_context(ctx)
    args = ctx.actions.args()
    args.add_all([ctx.file._module_env, go.sdk.root_file, ctx.file._modules_root, ctx.label.package])
    args.add_all(arguments, expand_directories = False)
    args.add_all(ctx.files.srcs)
    ctx.actions.run(
        executable = script,
        arguments = [args],
        inputs = depset(
            ctx.files.srcs + ctx.files._modules + inputs +
            [ctx.file._module_env, ctx.file._modules_root, go.sdk.root_file, go.sdk.go],
            transitive = [go.sdk.srcs, go.sdk.tools, go.sdk.headers, go.cc_toolchain_files],
        ),
        tools = tools,
        outputs = outputs,
        env = {
            "CC": go.cgo_tools.c_compiler_path,
            "CGO_CFLAGS": " ".join(go.cgo_tools.c_compile_options),
            "CGO_LDFLAGS": " ".join(go.cgo_tools.ld_executable_options),
        },
        **kwargs
    )
