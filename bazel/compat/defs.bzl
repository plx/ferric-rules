"""Evidence for the CLIPS compatibility gate, as cached build outputs.

Each evidence rule runs engines and records what happened; it succeeds even when
an engine fails, so that a failure is cached and can be uploaded. The test
//tests/compat:gate_test turns the evidence into a verdict.
"""

load("@bazel_skylib//rules:common_settings.bzl", "BuildSettingInfo")
load("//bazel/rust:profiles.bzl", "OPTIMIZED_SETTINGS", "RELEASE_SETTINGS")
load("//docker/clips-reference:defs.bzl", "ClipsRuntimeInfo")

# ── The assessed program ────────────────────────────────────────────────────

_PROFILE = str(Label("//tests/compat:profile"))
_PROFILE_SETTINGS = {
    "optimized": OPTIMIZED_SETTINGS,
    "release": RELEASE_SETTINGS,
}

def _assessed_profile_impl(settings, _attr):
    # The flag has done its work here; without it, the program shares its
    # configuration with every other user of the profile.
    return dict(settings) | _PROFILE_SETTINGS[settings[_PROFILE]] | {_PROFILE: "optimized"}

_assessed_profile = transition(
    implementation = _assessed_profile_impl,
    inputs = [_PROFILE] + RELEASE_SETTINGS.keys(),
    outputs = [_PROFILE] + RELEASE_SETTINGS.keys(),
)

def _assessed_program_impl(ctx):
    program = ctx.actions.declare_file(ctx.label.name)
    ctx.actions.symlink(output = program, target_file = ctx.executable.program, is_executable = True)
    return [DefaultInfo(files = depset([program]), executable = program)]

assessed_program = rule(
    implementation = _assessed_program_impl,
    doc = "The Ferric program that the gate assesses, built with the profile that //tests/compat:profile names.",
    attrs = {
        "program": attr.label(cfg = _assessed_profile, executable = True, mandatory = True),
    },
    executable = True,
)

# ── Evidence ────────────────────────────────────────────────────────────────

def _workers(_os, _inputs):
    # The collectors keep four programs running.
    return {"cpu": 4, "memory": 1024}

def _collect(ctx, command, args, outputs, inputs = [], tools = []):
    """Runs one command of ferric_tools.compat.evidence on `srcs`."""
    listing = ctx.actions.declare_file(ctx.label.name + ".inputs")
    ctx.actions.write(listing, "".join([file.path + "\n" for file in ctx.files.srcs]))
    common = ctx.actions.args()
    common.add(command)
    common.add("--files", listing)
    runtime = []
    if hasattr(ctx.attr, "runtime"):
        common.add("--runtime", ctx.attr.runtime[ClipsRuntimeInfo].description)
        runtime = [ctx.attr.runtime[ClipsRuntimeInfo].files]
    ctx.actions.run(
        executable = ctx.executable._collector,
        arguments = [common, args],
        inputs = depset(ctx.files.srcs + [listing] + inputs, transitive = runtime),
        tools = tools,
        outputs = outputs,
        mnemonic = "CompatEvidence",
        progress_message = "Collecting compatibility evidence %{label}",
        # Fixtures are programs that CLIPS and Ferric execute.
        execution_requirements = {"block-network": "1"},
        resource_set = _workers if runtime else None,
    )

_SRCS = {
    "srcs": attr.label_list(
        allow_files = True,
        doc = "Repository files; each is copied to its own path in a staged repository.",
        mandatory = True,
    ),
    "_collector": attr.label(
        cfg = "exec",
        default = "//tools/ferric-tools:compat-evidence",
        executable = True,
    ),
}

# Every engine is an input in the target configuration: `cfg = "exec"` would
# compile it a second time.
_RUNTIME = {
    "runtime": attr.label(mandatory = True, providers = [ClipsRuntimeInfo]),
}

def _corpus_goldens_impl(ctx):
    report = ctx.actions.declare_file(ctx.label.name + ".json")
    args = ctx.actions.args()
    args.add("--output", report)
    _collect(ctx, "check-goldens", args, [report])
    return [DefaultInfo(files = depset([report]))]

corpus_goldens = rule(
    implementation = _corpus_goldens_impl,
    doc = "Checks every golden of the granular corpus against CLIPS. Independent of the engine.",
    attrs = _SRCS | _RUNTIME,
)

def _corpus_evidence_impl(ctx):
    summary = ctx.actions.declare_file(ctx.label.name + ".json")
    args = ctx.actions.args()
    args.add("--ferric-corpus", ctx.executable.ferric_corpus)
    args.add("--reference", ctx.file.goldens)
    args.add("--output", summary)
    _collect(ctx, "collect-corpus", args, [summary], [ctx.file.goldens], [ctx.executable.ferric_corpus])
    return [DefaultInfo(files = depset([summary]))]

corpus_evidence = rule(
    implementation = _corpus_evidence_impl,
    doc = "Characterizes the granular corpus with Ferric; combines that with the golden report.",
    attrs = _SRCS | {
        "ferric_corpus": attr.label(cfg = "target", executable = True, mandatory = True),
        "goldens": attr.label(allow_single_file = [".json"], mandatory = True),
    },
)

def _examples_plan_impl(ctx):
    plan = ctx.actions.declare_directory(ctx.label.name)
    args = ctx.actions.args()
    args.add("--output", plan.path)
    _collect(ctx, "plan-examples", args, [plan])
    return [DefaultInfo(files = depset([plan]))]

examples_plan = rule(
    implementation = _examples_plan_impl,
    doc = "Scans the examples and generates their harnesses. Independent of the engine.",
    attrs = _SRCS,
)

def _examples_evidence_impl(ctx):
    evidence = ctx.actions.declare_directory(ctx.label.name)
    args = ctx.actions.args()
    args.add("--ferric", ctx.executable.ferric)
    args.add("--plan", ctx.file.plan.path)
    args.add("--output", evidence.path)
    _collect(ctx, "collect-examples", args, [evidence], [ctx.file.plan], [ctx.executable.ferric])
    return [DefaultInfo(files = depset([evidence]))]

examples_evidence = rule(
    implementation = _examples_evidence_impl,
    doc = "Runs every declared example oracle in both engines and applies the CI policy.",
    attrs = _SRCS | _RUNTIME | {
        "ferric": attr.label(cfg = "target", executable = True, mandatory = True),
        "plan": attr.label(allow_single_file = True, mandatory = True),
    },
)
