"""Checks what a C or C++ consumer of a header sees at compile time."""

load("@bazel_skylib//rules:build_test.bzl", "build_test")
load("@rules_cc//cc:action_names.bzl", "CPP_COMPILE_ACTION_NAME", "C_COMPILE_ACTION_NAME")
load("@rules_cc//cc:find_cc_toolchain.bzl", "find_cpp_toolchain", "use_cc_toolchain")
load("@rules_cc//cc/common:cc_common.bzl", "cc_common")
load("@rules_cc//cc/common:cc_info.bzl", "CcInfo")

def _header_compiles_impl(ctx):
    cc_toolchain = find_cpp_toolchain(ctx)
    features = cc_common.configure_features(
        ctx = ctx,
        cc_toolchain = cc_toolchain,
        requested_features = ctx.features,
        unsupported_features = ctx.disabled_features,
    )
    is_c = ctx.attr.language == "c"
    source = ctx.actions.declare_file(ctx.label.name + (".c" if is_c else ".cc"))
    ctx.actions.write(source, "".join(
        ["#include \"{}\"\n".format(ctx.attr.include)] +
        ["int main({}) {{ return 0; }}\n".format("void" if is_c else "")],
    ))

    compilation = ctx.attr.dep[CcInfo].compilation_context
    action = C_COMPILE_ACTION_NAME if is_c else CPP_COMPILE_ACTION_NAME
    variables = cc_common.create_compile_variables(
        feature_configuration = features,
        cc_toolchain = cc_toolchain,
        source_file = source.path,
        output_file = "/dev/null",
        user_compile_flags = ctx.attr.copts,
        include_directories = depset(transitive = [compilation.includes, compilation.system_includes]),
        quote_include_directories = compilation.quote_includes,
        preprocessor_defines = compilation.defines,
    )
    marker = ctx.actions.declare_file(ctx.label.name + ".ok")
    ctx.actions.run_shell(
        inputs = depset([source], transitive = [compilation.headers]),
        tools = cc_toolchain.all_files,
        outputs = [marker],
        env = cc_common.get_environment_variables(
            feature_configuration = features,
            action_name = action,
            variables = variables,
        ) | {"REJECTED_WITH": ctx.attr.rejected_with},
        arguments = [marker.path, cc_common.get_tool_for_action(
            feature_configuration = features,
            action_name = action,
        )] + cc_common.get_memory_inefficient_command_line(
            feature_configuration = features,
            action_name = action,
            variables = variables,
        ),
        command = """
marker=$1; shift
if diagnostics=$("$@" 2>&1); then accepted=1; else accepted=; fi
if [[ -z $REJECTED_WITH ]]; then
    [[ -n $accepted ]] || { echo "$diagnostics" >&2; exit 1; }
elif [[ -n $accepted ]]; then
    echo "the header compiled, but must be rejected with: $REJECTED_WITH" >&2; exit 1
elif [[ $diagnostics != *"$REJECTED_WITH"* ]]; then
    echo "$diagnostics" >&2; echo "expected: $REJECTED_WITH" >&2; exit 1
fi
touch "$marker"
""",
        mnemonic = "HeaderCompileTest",
    )
    return DefaultInfo(files = depset([marker]))

_header_compiles = rule(
    implementation = _header_compiles_impl,
    attrs = {
        "copts": attr.string_list(),
        "dep": attr.label(mandatory = True, providers = [CcInfo]),
        "include": attr.string(mandatory = True),
        "language": attr.string(default = "c", values = ["c", "c++"]),
        "rejected_with": attr.string(doc = "Text of the diagnostic, if the compiler must reject the header."),
    },
    fragments = ["cpp"],
    toolchains = use_cc_toolchain(),
)

def header_compile_test(name, tags = [], **kwargs):
    """Tests that a header compiles, or that the compiler rejects it as it must."""
    _header_compiles(name = name + "_check", tags = tags + ["manual"], testonly = True, **kwargs)
    build_test(name = name, targets = [name + "_check"], tags = tags)
