"""Rules for the pinned CLIPS reference."""

load("@rules_img//img:providers.bzl", "ImageIndexInfo")

def _image_index_file_impl(ctx):
    return [DefaultInfo(files = depset([ctx.attr.image[ImageIndexInfo].index]))]

image_index_file = rule(
    implementation = _image_index_file_impl,
    doc = "The raw index of a pulled image; its SHA-256 is the digest that MODULE.bazel pins.",
    attrs = {"image": attr.label(mandatory = True, providers = [ImageIndexInfo])},
)

ClipsRuntimeInfo = provider(
    doc = "The files that make up the native CLIPS reference.",
    fields = {
        "description": "JSON for ferric_tools.compat.reference, with paths for a build action.",
        "files": "depset of every file, the description included.",
    },
)

def _describe(ctx, name, path):
    description = ctx.actions.declare_file(name)
    ctx.actions.write(description, json.encode_indent({
        # From the description to the directory that the other paths start at.
        "base": "/".join([".."] * path(description).count("/")),
        "clips": path(ctx.file.clips),
        "confine": path(ctx.executable.confine),
        "libraries": [path(file) for file in ctx.files.libraries],
        "loader": path(ctx.file.loader),
        "observer": path(ctx.executable.observer),
        "provenance": path(ctx.file.provenance),
    }) + "\n")
    return description

def _clips_runtime_impl(ctx):
    files = ctx.files.libraries + [
        ctx.executable.confine,
        ctx.executable.observer,
        ctx.file.clips,
        ctx.file.loader,
        ctx.file.provenance,
    ]

    # A test and `bazel run` start in their runfiles, a build action elsewhere.
    runfiles = _describe(ctx, ctx.label.name + ".json", lambda file: file.short_path)
    action = _describe(ctx, ctx.label.name + ".action.json", lambda file: file.path)
    return [
        DefaultInfo(files = depset([runfiles]), runfiles = ctx.runfiles(files + [runfiles])),
        ClipsRuntimeInfo(description = action, files = depset(files + [action])),
    ]

clips_runtime = rule(
    implementation = _clips_runtime_impl,
    doc = "CLIPS and its observer, started by Debian's own dynamic loader instead of in a container.",
    attrs = {
        "clips": attr.label(allow_single_file = True, mandatory = True),
        "confine": attr.label(
            cfg = "target",
            doc = "Starts a program that cannot change any file.",
            executable = True,
            mandatory = True,
        ),
        "libraries": attr.label_list(allow_files = True, mandatory = True),
        "loader": attr.label(allow_single_file = True, mandatory = True),
        "observer": attr.label(executable = True, cfg = "target", mandatory = True),
        "provenance": attr.label(allow_single_file = True, mandatory = True),
    },
)
