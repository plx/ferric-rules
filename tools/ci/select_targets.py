#!/usr/bin/env python3
"""Pick the Bazel targets that a CI run has to build and test.

    select_targets.py hash    --bazel-diff BIN --out FILE [--previous FILE]
    select_targets.py select  --bazel-diff BIN --base SHA [--base-hashes FILE]
                              [--tag TAG ...] --patterns FILE

`select` compares HEAD with the base commit through bazel-diff, writes a file
for `bazel test --target_pattern_file`, and reports `mode` as a step output:

    all   the file holds `//...`
    some  the file holds the impacted targets
    none  nothing is impacted, and the file is empty

For each --tag there is an output of that name: `true` when a selected target
has the tag. The output `dependencies` is `true` when the change can lock another
dependency, so that new advisories are a matter of this change.

Every doubt selects everything. An unneeded target costs a cache lookup; a
missed one lets a regression through.
"""

import argparse
import fnmatch
import json
import os
import pathlib
import subprocess
import sys
import tempfile

# Files that decide which packages are locked. `*` also matches `/`.
DEPENDENCIES = (
    "*Cargo.lock",
    "*Cargo.toml",
    "*go.mod",
    "*go.sum",
    "*package-lock.json",
    "*package.json",
    "*pnpm-lock.yaml",
    "*pnpm-workspace.yaml",
    "*pyproject.toml",
    "*uv.lock",
)

# Files that change how targets are built without appearing in the target graph.
# bazel-diff reads that graph with `bazel query`, which resolves no toolchains,
# so it reports no impact for a new Rust or LLVM version. Nor does it notice a
# file that only a module extension reads.
FULL_RUN = (
    *DEPENDENCIES,
    ".bazelrc",
    ".bazelversion",
    "MODULE.bazel",
    "MODULE.bazel.lock",
    "REPO.bazel",
    "bazel/*",
    "tools/ci/*",
    "tools/multitool.lock.json",
    ".github/actions/*",
    ".github/workflows/ci.yml",
    "rustfmt.toml",  # named by a flag in .bazelrc
    "site/chromium.json",
)

# Implicit dependencies pull the sources of LLVM and the macOS SDK into the
# query. `defaulted_labels` makes up for our own.
QUERY_OPTIONS = "--noimplicit_deps"


def run(*command, **options):
    print("+", *command, flush=True)
    return subprocess.run(command, check=True, text=True, **options)


def git(*arguments):
    return run("git", *arguments, stdout=subprocess.PIPE).stdout.strip()


def matching(paths, patterns):
    """The paths that match any of the patterns."""
    return [
        path
        for path in paths
        if any(fnmatch.fnmatchcase(path, pattern) for pattern in patterns)
    ]


def changed_paths(base):
    return git("diff", "--name-only", "--no-renames", base, "HEAD").splitlines()


def dependencies_changed(base):
    """Whether HEAD can lock other packages than the base commit."""
    try:
        return bool(base and matching(changed_paths(base), DEPENDENCIES))
    except (OSError, subprocess.CalledProcessError):
        return True


def generate(bazel_diff, out, previous=None):
    """Hash the checked-out tree, deriving from `previous` when possible."""
    out = pathlib.Path(out).resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    command = [bazel_diff, "generate-hashes", "-w", os.getcwd(), "-b", "bazel"]
    command += ["--partialGraph", f"--bazelCommandOptions={QUERY_OPTIONS}"]
    if previous and pathlib.Path(previous).is_file():
        # bazel-diff falls back to a full `bazel query` whenever the diff adds,
        # removes or renames a file, or touches one that Bazel loads.
        command.append(f"--baseHashes={pathlib.Path(previous).resolve()}")
    run(*command, str(out))


def generate_at(commit, bazel_diff, out):
    """Hash another commit in this checkout, so one Bazel server serves both."""
    command = ("git", "symbolic-ref", "--quiet", "--short", "HEAD")
    branch = subprocess.run(command, check=False, text=True, stdout=subprocess.PIPE)
    before = branch.stdout.strip() or git("rev-parse", "HEAD")
    run("git", "checkout", "--quiet", "--detach", commit)
    try:
        generate(bazel_diff, out)
    finally:
        run("git", "checkout", "--quiet", before)


def impacted(arguments, scratch):
    base_hashes = arguments.base_hashes
    if not (base_hashes and pathlib.Path(base_hashes).is_file()):
        base_hashes = scratch / "base.json"
        generate_at(arguments.base, arguments.bazel_diff, base_hashes)
    head_hashes = scratch / "head.json"
    generate(arguments.bazel_diff, head_hashes, previous=base_hashes)
    listing = scratch / "impacted.txt"
    run(
        arguments.bazel_diff, "get-impacted-targets",
        "-w", os.getcwd(), "-b", "bazel",
        "--startingHashes", str(base_hashes),
        "--finalHashes", str(head_hashes),
        "--output", str(listing),
    )  # fmt: skip
    return [label for label in listing.read_text().split() if label.startswith("//")]


def defaulted_labels():
    """Labels of this repository that rules use without a BUILD file naming them.

    They are the defaults of attributes, and QUERY_OPTIONS hides them.
    """
    command = ("bazel", "query", "--output=streamed_jsonproto", "kind(rule, //...)")
    labels = set()
    for line in run(*command, stdout=subprocess.PIPE).stdout.splitlines():
        for attribute in json.loads(line)["rule"]["attribute"]:
            explicit = attribute.get("explicitlySpecified")
            if attribute["type"].startswith("LABEL") and not explicit:
                labels.add(attribute.get("stringValue", ""))
                labels.update(attribute.get("stringListValue", ()))
    return {label for label in labels if label.startswith("//")}


def query(expression, labels, scratch):
    """Evaluate a query in which $t is the set of labels."""
    file = scratch / "targets.query"
    names = " ".join(f'"{label}"' for label in labels)
    file.write_text(f"let t = set({names}) in {expression}\n")
    command = ("bazel", "query", f"--query_file={file}")
    return run(*command, stdout=subprocess.PIPE).stdout.split()


def tagged(tag):
    return f"attr(tags, '\\b{tag}\\b', $t)"


def select(arguments):
    """Return the mode, the target patterns, the tags they have, and why."""

    def everything(reason):
        return "all", ["//..."], arguments.tag, reason

    base = arguments.base
    if not base:
        return everything("no base commit")
    try:
        if git("status", "--porcelain"):
            return everything("the checkout has local changes")
        module = ["git", "cat-file", "-e", f"{base}:MODULE.bazel"]
        if subprocess.run(module, check=False).returncode:
            return everything("the base commit has no Bazel build")
        for path in matching(changed_paths(base), FULL_RUN):
            return everything(f"{path} affects every target")
        with tempfile.TemporaryDirectory() as directory:
            scratch = pathlib.Path(directory)
            targets, tags = impacted(arguments, scratch), []
            hidden = defaulted_labels().intersection(targets) if targets else ()
            if hidden:
                return everything(f"rules use {min(hidden)} without naming it")
            if targets:
                # Naming a manual test would run it, and files are not targets
                # to build.
                rules = f"kind(rule, $t) except {tagged('manual')}"
                targets = query(rules, targets, scratch)
            if targets:
                tags = [t for t in arguments.tag if query(tagged(t), targets, scratch)]
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"::warning::Target selection failed: {error}")
        return everything("target selection failed")
    reason = f"{len(targets)} targets impacted since {base[:12]}"
    return ("some" if targets else "none"), targets, tags, reason


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    commands = parser.add_subparsers(dest="command", required=True)
    hashes = commands.add_parser("hash")
    hashes.add_argument("--bazel-diff", required=True)
    hashes.add_argument("--out", required=True)
    hashes.add_argument("--previous")
    choose = commands.add_parser("select")
    choose.add_argument("--bazel-diff", required=True)
    choose.add_argument("--base", required=True)
    choose.add_argument("--base-hashes")
    choose.add_argument("--tag", action="append", default=[])
    choose.add_argument("--patterns", required=True)
    arguments = parser.parse_args()

    if arguments.command == "hash":
        generate(arguments.bazel_diff, arguments.out, arguments.previous)
        return
    mode, patterns, tags, reason = select(arguments)
    pathlib.Path(arguments.patterns).write_text("".join(f"{p}\n" for p in patterns))
    print(f"mode={mode}: {reason}")
    outputs = {
        "mode": mode,
        "dependencies": str(dependencies_changed(arguments.base)).lower(),
        **{tag: str(tag in tags).lower() for tag in arguments.tag},
    }
    for variable, text in (
        ("GITHUB_OUTPUT", "".join(f"{k}={v}\n" for k, v in outputs.items())),
        ("GITHUB_STEP_SUMMARY", f"**Targets:** {mode} ({reason})\n\n"),
    ):
        if variable in os.environ:
            with open(os.environ[variable], "a") as stream:
                stream.write(text)


if __name__ == "__main__":
    sys.exit(main())
