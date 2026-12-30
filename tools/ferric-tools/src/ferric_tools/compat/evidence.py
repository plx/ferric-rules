"""Collect compatibility evidence under Bazel, and tie it to a commit afterwards.

Bazel stores a result under a key made of its inputs, so evidence must not
depend on anything else: the collecting commands record the all-zero commit.
`bind` then checks, in a checkout, that the evidence describes that checkout's
corpus and exactly the given Ferric program, and only then writes the commit
into it.
"""

from __future__ import annotations

import contextlib
import csv
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
from collections.abc import Iterator
from pathlib import Path
from typing import Annotated

import typer

from ferric_tools._harness import sha256_bytes
from ferric_tools._paths import repo_root
from ferric_tools.compat import corpus_summary
from ferric_tools.compat.corpus_summary import UNBOUND_REVISION, write_json

app = typer.Typer(help=__doc__)
RUN_ID = "bazel"
EXAMPLES_MANIFEST = Path("tests/examples/compat-manifest.json")
FIXTURES = ("tests/clips_compat", "tests/examples")
# What `bind` writes, besides the inputs of failed runs in `failures/`.
EVIDENCE_FILES = (
    "compat-ci-gate.json",
    "compat-ci-gate.md",
    "compat-manifest.json",
    "corpus.json",
    "scan.json",
    "status.json",
)

Files = Annotated[Path, typer.Option(help="File that lists every input, one path per line")]
ClipsRuntime = Annotated[Path, typer.Option(help="Description of the native CLIPS runtime")]
CorpusSummary = Annotated[Path, typer.Option(help="Summary that collect-corpus wrote")]
Plan = Annotated[Path, typer.Option(help="Directory that plan-examples wrote")]
Examples = Annotated[Path, typer.Option(help="Directory that collect-examples wrote")]


@contextlib.contextmanager
def staged(files: Path) -> Iterator[Path]:
    """Copy declared inputs into a tree of regular files that stands for the repository.

    Bazel presents inputs as symlinks, which the fixture rules reject; the
    engines also need one root that contains every source.
    """
    with tempfile.TemporaryDirectory(prefix="ferric-compat-") as directory:
        root = Path(directory).resolve()
        for line in files.read_text().splitlines():
            target = root / line
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(line, target)
        yield root


def _copy_files(source: Path, target: Path) -> None:
    """Copy a tree without its modes: Bazel makes its outputs read-only."""
    for file in source.rglob("*"):
        if file.is_file():
            copy = target / file.relative_to(source)
            copy.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(file, copy)


def _manifest(evidence: Path) -> dict:
    return json.loads((evidence / EXAMPLES_MANIFEST.name).read_text())


def _tool(root: Path, module: str, *args: str, stdout: int | None = None) -> int:
    """Run one of this package's programs on the repository at `root`."""
    return subprocess.run(
        [sys.executable, "-m", module, *args],
        cwd=root,
        env={
            "PATH": os.environ.get("PATH", ""),
            "PYTHONPATH": os.pathsep.join(path for path in sys.path if path),
            # As under `bazel run`; repo_root() reads it.
            "BUILD_WORKSPACE_DIRECTORY": str(root),
        },
        stdout=stdout,
    ).returncode


def _require_reference(problems: list[str]) -> None:
    """Fail the action, so that Bazel keeps no result that depends on the machine.

    CLIPS is pinned and every reviewed program terminates in it. When it gives no
    result, the evidence says nothing about Ferric.
    """
    if problems:
        print("\n".join(problems), file=sys.stderr)
        raise typer.Exit(1)


def _require_no_network() -> None:
    """Fail unless the sandbox has cut this process off the network, as the container does.

    Without user namespaces Bazel silently uses a sandbox that cannot do that, and
    then shares the results with every other machine.
    """
    for family, address in ((socket.AF_INET, "192.0.2.1"), (socket.AF_INET6, "2001:db8::1")):
        # Connecting a UDP socket sends nothing: it only looks for a route.
        with contextlib.suppress(OSError), socket.socket(family, socket.SOCK_DGRAM) as probe:
            probe.connect((address, 9))
            print(
                "Fixtures could use the network: Bazel's linux-sandbox is not in use. It needs "
                "unprivileged user namespaces, which Ubuntu allows after\n"
                "    sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0",
                file=sys.stderr,
            )
            raise typer.Exit(1)


@app.command()
def check_goldens(
    files: Files,
    runtime: ClipsRuntime,
    output: Annotated[Path, typer.Option(help="Reference report to write")],
) -> None:
    """Check every golden of the corpus against CLIPS; Ferric takes no part."""
    _require_no_network()
    output, runtime = output.absolute(), runtime.absolute()
    with staged(files) as root:
        # A mismatch is in the report as well as in the exit code.
        _tool(
            root,
            "ferric_tools.compat.corpus",
            *("--runtime", str(runtime), "--report", str(output)),
            *("--revision", UNBOUND_REVISION, "--run-id", RUN_ID),
        )
    report = json.loads(output.read_text())
    problems = [
        f"{path}: {result['error']}"
        for path, result in report["results"].items()
        if "error" in result
    ]
    if error := report["evidence"]["error"]:
        problems.append(f"{error['stage']}: {error['message']}")
    _require_reference(problems)


@app.command()
def collect_corpus(
    files: Files,
    ferric_corpus: Annotated[Path, typer.Option(help="The compat_corpus test program")],
    reference: Annotated[Path, typer.Option(help="Report that check-goldens wrote")],
    output: Annotated[Path, typer.Option(help="Corpus summary to write")],
) -> None:
    """Characterize the corpus with Ferric, and combine that with the reference report."""
    _require_no_network()
    ferric_corpus, reference = ferric_corpus.resolve(), reference.resolve()
    output = output.absolute()
    with staged(files) as root, tempfile.TemporaryDirectory() as scratch:
        observations, status = Path(scratch) / "ferric.json", Path(scratch) / "ferric-status.json"
        code = subprocess.run(
            [ferric_corpus, "--exact", "characterize_corpus", "--nocapture"],
            cwd=root,
            env={
                "FERRIC_CORPUS_REPORT": str(observations),
                "FERRIC_CORPUS_STATUS": str(status),
                "FERRIC_CORPUS_RUN_ID": RUN_ID,
                "FERRIC_CORPUS_REVISION": UNBOUND_REVISION,
            },
        ).returncode
        summary = corpus_summary.capture(root, UNBOUND_REVISION, RUN_ID)
        corpus_summary.attach_run(summary, "ferric", observations, code, status)
    passed = json.loads(reference.read_text())["evidence"]["status"] == "passed"
    corpus_summary.attach_run(summary, "reference", reference, 0 if passed else 1)
    write_json(output, summary)


@app.command()
def plan_examples(
    files: Files,
    output: Annotated[Path, typer.Option(help="Directory for the plan")],
) -> None:
    """Scan the examples, then generate and check the harnesses.

    No engine starts, so a failure is an error in the repository and not evidence.
    """
    output = output.absolute()
    output.mkdir(parents=True, exist_ok=True)
    with staged(files) as root:

        def step(module: str, *args: str) -> None:
            if _tool(root, module, *args):
                raise typer.Exit(1)

        step("ferric_tools.compat.scan")
        # The comparison of scanners needs the scanner's own output, which the
        # harness step adds to.
        shutil.copyfile(root / EXAMPLES_MANIFEST, output / "scan.json")
        step("ferric_tools.bat.harness")
        step("ferric_tools.bat.harness", "--check")
        shutil.copyfile(root / EXAMPLES_MANIFEST, output / "manifest.json")
        _copy_files(root / ".ferric-compat/harnesses", output / "harnesses")


@app.command()
def collect_examples(
    files: Files,
    plan: Plan,
    ferric: Annotated[Path, typer.Option(help="The Ferric program to assess")],
    runtime: ClipsRuntime,
    output: Annotated[Path, typer.Option(help="Directory for the evidence")],
) -> None:
    """Run every declared example oracle in both engines, and apply the CI policy.

    A failure is evidence, so Bazel keeps it; `verify` is what fails.
    """
    _require_no_network()
    runtime, output = runtime.absolute(), output.absolute()
    candidate = ("--ferric-bin", str(ferric.resolve()))
    output.mkdir(parents=True, exist_ok=True)
    with staged(files) as root:
        manifest = root / EXAMPLES_MANIFEST
        shutil.copyfile(plan / "manifest.json", manifest)
        _copy_files(plan / "harnesses", root / ".ferric-compat/harnesses")
        codes = {
            "run": _tool(
                root,
                *("ferric_tools.compat.run", "--all", "--require-selected", *candidate),
                *("--candidate-sha", UNBOUND_REVISION, "--clips-runtime", str(runtime)),
            ),
            # Also after a failed run, which it explains.
            "gate": _tool(
                root,
                *("ferric_tools.compat.ci_gate", *candidate),
                *("--expected-commit-sha", UNBOUND_REVISION),
                *("--report-json", str(output / "compat-ci-gate.json")),
                *("--report-markdown", str(output / "compat-ci-gate.md")),
            ),
        }
        write_json(output / "status.json", codes)
        shutil.copyfile(manifest, output / EXAMPLES_MANIFEST.name)
        _copy_files(root / ".ferric-compat/failures", output / "failures")
    problems = []
    for path, entry in _manifest(output)["files"].items():
        if not entry.get("oracle"):
            continue
        clips = entry.get("clips") or {}
        end = clips.get("termination", {}).get("kind", "no run")
        if end != "exit" or clips.get("harness_error"):
            detail = clips.get("observation_error", "no result")
            problems.append(f"{path}: {end} of CLIPS: {detail}\n{clips.get('stderr', '')}")
    _require_reference(problems)


@app.command()
def verify(corpus: CorpusSummary, examples: Examples) -> None:
    """Fail unless the full corpus is verified and the examples pass the CI policy."""
    problems = []
    summary = corpus_summary.load_summary(corpus)
    verification = corpus_summary.corpus_verification(summary)
    if verification["status"] != "verified":
        problems.append(f"corpus: {verification['reason']}")
        for kind, run in summary["runs"].items():
            problems += [f"corpus {kind}: {path}" for path in run["failures"]]
            if run["error"]:
                problems.append(f"corpus {kind}: {run['error']['message']}")
    codes = json.loads((examples / "status.json").read_text())
    if codes != {"run": 0, "gate": 0}:
        problems.append(f"examples: exit codes {codes}")
    gate = examples / "compat-ci-gate.json"
    report = json.loads(gate.read_text()) if gate.exists() else {"status": "missing"}
    if report["status"] != "passed":
        problems += [f"gate: {failure}" for failure in report.get("failures", ["no report"])]
    if problems:
        print("\n".join(problems), file=sys.stderr)
        raise typer.Exit(1)
    for kind, run in summary["runs"].items():
        print(f"corpus {kind}: {run['accepted']} of {len(summary['corpus']['cases'])} accepted")
    print(f"examples: {report['claimed_outcomes']} claimed outcomes accepted")


def _from_caller(path: Path) -> Path:
    """Where `bazel run` was started, relative paths start; programs start in their runfiles."""
    return Path(os.environ.get("BUILD_WORKING_DIRECTORY", ".")).resolve() / path


@app.command()
def bind(
    ferric: Annotated[Path, typer.Option(help="The Ferric program that was assessed")],
    corpus: CorpusSummary,
    plan: Plan,
    examples: Examples,
    output: Annotated[Path, typer.Argument(help="Directory for the bound evidence")],
) -> None:
    """Write the checkout's commit into evidence that provably describes the checkout."""
    root, output = repo_root(), _from_caller(output)
    output.mkdir(parents=True, exist_ok=True)
    # First, so that a refusal leaves nothing of an earlier commit behind.
    shutil.rmtree(output / "failures", ignore_errors=True)
    for name in EVIDENCE_FILES:
        (output / name).unlink(missing_ok=True)

    # Every input of a Bazel action is a link, so only the checkout shows a fixture
    # whose content is not in the reviewed diff.
    if links := [
        str(file.relative_to(root))
        for directory in FIXTURES
        for file in (root / directory).rglob("*")
        if file.is_symlink()
    ]:
        raise typer.BadParameter(f"fixtures must not be symlinks: {', '.join(sorted(links))}")
    summary = corpus_summary.load_summary(corpus)
    checkout = corpus_summary.checkout_identity(root)
    if summary["checkout"]["revision"] != UNBOUND_REVISION:
        raise typer.BadParameter("the corpus summary already names a commit")
    if summary["corpus"] != corpus_summary.corpus_identity(root):
        raise typer.BadParameter("the corpus summary describes another corpus")
    summary["checkout"] = checkout
    for run in summary["runs"].values():
        # A run that produced no usable report has no identity.
        if "revision" in run:
            run["revision"] = checkout["revision"]
    manifest = _manifest(examples)
    candidate = manifest.get("candidate", {})
    if candidate.get("binary_sha256") != sha256_bytes(ferric.read_bytes()):
        raise typer.BadParameter("the manifest describes another Ferric program")
    if candidate["commit_sha"] != UNBOUND_REVISION:
        raise typer.BadParameter("the manifest already names a commit")
    candidate["commit_sha"] = checkout["revision"]

    _copy_files(examples, output)
    shutil.copyfile(plan / "scan.json", output / "scan.json")
    write_json(output / EXAMPLES_MANIFEST.name, manifest)
    # Last: its presence says that the evidence is complete.
    write_json(output / "corpus.json", summary)
    corpus_summary.load_summary(output / "corpus.json")
    print(f"{output}: evidence for {checkout['revision']}")


@app.command()
def compare(
    base: Annotated[Path, typer.Option(help="Bound evidence of the base commit")],
    head: Annotated[Path, typer.Option(help="Bound evidence of the head commit")],
    output: Annotated[Path, typer.Option(help="Directory for the reports")],
    base_sha: Annotated[
        str | None, typer.Option(help="Commit that the base evidence must describe")
    ] = None,
    repo: Annotated[str | None, typer.Option(help="GitHub repository for commit links")] = None,
) -> None:
    """Report how the head differs from the base; fail when it lost a compatible outcome.

    Prints `changed=true` or `changed=false`: whether any outcome, the corpus or what
    the scanner says about a file differs.
    """
    base, head, output = _from_caller(base), _from_caller(head), _from_caller(output)
    output.mkdir(parents=True, exist_ok=True)
    summaries = [corpus_summary.load_summary(side / "corpus.json") for side in (base, head)]
    commits = [summary["checkout"]["revision"] for summary in summaries]
    if base_sha not in (None, commits[0]):
        raise typer.BadParameter(f"the base evidence describes {commits[0]}, not {base_sha}")
    for name, side, commit in zip(("base", "head"), (base, head), commits, strict=True):
        if (assessed := _manifest(side)["candidate"]["commit_sha"]) != commit:
            raise typer.BadParameter(f"the {name} evidence mixes {commit} and {assessed}")
    # A divergence has an outcome. A run that failed has none for some fixture, and
    # then nothing that the head does to that fixture would count as a regression.
    if json.loads((base / "status.json").read_text()).get("run") != 0:
        raise typer.BadParameter(
            f"the base commit {commits[0]} has no complete evidence to compare with: "
            "an engine failed there; see its compat-manifest.json"
        )
    links = ("--base-sha", commits[0], "--head-sha", commits[1])
    if repo:
        links += ("--repo", repo)
    report, scanner = output / "compat-diff-report.md", output / "compat-scanner-diff-report.md"
    comparisons = (
        (
            *(str(base / EXAMPLES_MANIFEST.name), str(head / EXAMPLES_MANIFEST.name)),
            *("--base-corpus-summary", str(base / "corpus.json")),
            *("--head-corpus-summary", str(head / "corpus.json")),
            *("--tsv", str(output / "compat-diff.tsv"), "--report", str(report), *links),
        ),
        (
            *(str(base / "scan.json"), str(head / "scan.json"), "--scanner-only"),
            *("--tsv", str(output / "compat-scanner-diff.tsv")),
            *("--json", str(output / "compat-scanner-diff.json"), "--report", str(scanner)),
            *links,
        ),
    )
    # The copies of the reports go to stderr: stdout is for `changed=`.
    codes = [
        _tool(repo_root(), "ferric_tools.compat.diff", *args, stdout=2) for args in comparisons
    ]
    with report.open("a", encoding="utf-8") as file:
        file.write("\n" + scanner.read_text(encoding="utf-8"))
    # Nonces make the manifests differ in every run, so look at the outcomes.
    with (output / "compat-diff.tsv").open(newline="", encoding="utf-8") as file:
        changed = any(row["change"] != "unchanged" for row in csv.DictReader(file, delimiter="\t"))
    changed |= summaries[0]["corpus"] != summaries[1]["corpus"]
    # The list also has every malformed file, which is no difference.
    observations = json.loads((output / "compat-scanner-diff.json").read_text())["changes"]
    changed |= any(row["change"] != "structured-evidence" for row in observations)
    print(f"changed={str(changed).lower()}")
    if any(codes):
        raise typer.Exit(1)


if __name__ == "__main__":
    app()
