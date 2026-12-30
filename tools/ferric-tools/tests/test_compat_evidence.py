"""Evidence that Bazel caches never claims more than the engines showed."""

from __future__ import annotations

import json
from pathlib import Path
from types import SimpleNamespace

import pytest
from typer.testing import CliRunner

from ferric_tools._harness import sha256_bytes
from ferric_tools.compat import corpus_summary as cs
from ferric_tools.compat import evidence
from ferric_tools.compat.corpus_summary import UNBOUND_REVISION, write_json

REVISION = "a" * 40
GOLDEN_FILES = ("one.clp", "one.out")


def call(*args: object):
    return CliRunner().invoke(evidence.app, [str(arg) for arg in args])


@pytest.fixture
def checkout(tmp_path, monkeypatch) -> Path:
    """A repository with one corpus case, from which commands run."""
    root = tmp_path / "checkout"
    corpus = (root / cs.MANIFEST).parent
    corpus.mkdir(parents=True)
    (corpus / "one.clp").write_text("(defrule r =>)\n")
    (corpus / "one.out").write_text("")
    write_json(
        root / cs.MANIFEST, {"schema_version": 1, "cases": [{"path": "one.clp", "level": "basic"}]}
    )
    names = [cs.MANIFEST, *(str(Path(cs.MANIFEST).parent / name) for name in GOLDEN_FILES)]
    (tmp_path / "files").write_text("".join(f"{name}\n" for name in names))
    monkeypatch.chdir(root)
    monkeypatch.setattr(evidence, "repo_root", lambda: root)
    monkeypatch.setattr(
        cs,
        "checkout_identity",
        lambda _root, revision=REVISION: {
            "revision": revision,
            "requested_revision": revision,
            "dirty": False,
        },
    )
    return root


def _producer(root: Path, schema: str, **fields) -> dict:
    identity = cs.corpus_identity(root)
    return {
        "schema": f"ferric.compat-corpus-{schema}",
        "version": 1,
        "run_id": evidence.RUN_ID,
        "revision": UNBOUND_REVISION,
        "manifest_sha256": identity["manifest_sha256"],
        "files_sha256": identity["files_sha256"],
        "selection": {"filter": "", "level": None, "paths": ["one.clp"]},
        "complete": True,
        "status": "passed",
        "error": None,
        **fields,
    }


def _reference_report(root: Path, path: Path, **fields) -> Path:
    provenance = {"image_id": "sha256:" + "b" * 64, "version": "CLIPS (6.30 3/17/15)"}
    write_json(
        path,
        {
            "evidence": _producer(root, "reference", provenance=provenance, **fields),
            "results": {"one.clp": {"matches": True, "output": ""}},
        },
    )
    return path


def _ferric_corpus(root: Path, directory: Path, code: int, *, observations: str | None) -> Path:
    """Stands for the Rust test: writes what it is told to, and ends with `code`."""
    raw = json.dumps({"one.clp": {"phase": "complete"}}) if observations is None else observations
    verdict = {"verdict": "conformance", "conforms": True, "accepted": True}
    status = _producer(
        root,
        "status",
        scope="characterization",
        results={"one.clp": verdict},
        observations_sha256=sha256_bytes(raw.encode()),
    )
    (directory / "raw").write_text(raw)
    write_json(directory / "status", status)
    program = directory / "compat_corpus"
    program.write_text(
        f'#!/bin/sh\ncp "{directory}/raw" "$FERRIC_CORPUS_REPORT"\n'
        f'cp "{directory}/status" "$FERRIC_CORPUS_STATUS"\nexit {code}\n'
    )
    program.chmod(0o755)
    return program


def _collect_corpus(root: Path, scratch: Path, reference: Path, code=0, observations=None) -> dict:
    program = _ferric_corpus(root, scratch, code, observations=observations)
    output = scratch / "corpus.json"
    result = call(
        *("collect-corpus", "--files", scratch / "files", "--ferric-corpus", program),
        *("--reference", reference, "--output", output),
    )
    assert result.exit_code == 0, result.output
    return cs.load_summary(output)


@pytest.fixture
def results(checkout, tmp_path) -> SimpleNamespace:
    """Outputs of a run in which both engines agreed on everything."""
    _collect_corpus(checkout, tmp_path, _reference_report(checkout, tmp_path / "goldens.json"))
    plan, examples = tmp_path / "plan", tmp_path / "examples"
    (examples / "failures").mkdir(parents=True)
    (examples / "failures" / "input.clp").write_text("(reset)\n")
    entry = {
        "source": "",
        "classification": "equivalent",
        "reason": "oracle-v1-match",
        "oracle_evidence": {
            "status": "valid",
            "version": 1,
            "declaration": True,
            "reached": True,
            "completed": True,
            "effect": True,
            "normalizations": [],
            "violations": [],
        },
        "ferric": {"canonical_observation": {}},
        "clips": {"canonical_observation": {}},
    }
    ferric = tmp_path / "ferric"
    ferric.write_bytes(b"candidate")
    candidate = {"commit_sha": UNBOUND_REVISION, "binary_sha256": sha256_bytes(b"candidate")}
    manifest = {"version": 4, "candidate": candidate, "files": {"case.clp": entry}}
    write_json(examples / "compat-manifest.json", manifest)
    write_json(plan / "scan.json", {"version": 4, "files": {}})
    write_json(examples / "status.json", {"run": 0, "gate": 0})
    write_json(examples / "compat-ci-gate.json", {"status": "passed", "claimed_outcomes": 1})
    outputs = SimpleNamespace(
        corpus=tmp_path / "corpus.json", plan=plan, examples=examples, ferric=ferric
    )
    outputs.args = ("--corpus", outputs.corpus, "--examples", examples)
    return outputs


def test_staged_inputs_are_regular_files(checkout, tmp_path):
    corpus = checkout / Path(cs.MANIFEST).parent
    (corpus / "one.clp").rename(tmp_path / "elsewhere")
    (corpus / "one.clp").symlink_to(tmp_path / "elsewhere")
    with evidence.staged(tmp_path / "files") as root:
        copy = root / Path(cs.MANIFEST).parent / "one.clp"
        assert copy.is_file() and not copy.is_symlink()
        assert cs.corpus_identity(root) == cs.corpus_identity(checkout)


def test_agreeing_engines_are_verified(results):
    verdict = call("verify", *results.args)
    assert verdict.exit_code == 0, verdict.output
    assert "corpus ferric: 1 of 1 accepted" in verdict.output
    assert "corpus reference: 1 of 1 accepted" in verdict.output
    assert "examples: 1 claimed" in verdict.output


@pytest.mark.parametrize(
    ("code", "observations", "status"),
    [(0, "{truncated", "incomplete"), (101, "{truncated", "failed"), (101, None, "failed")],
)
def test_partial_and_failed_ferric_runs_do_not_invent_success(
    checkout, tmp_path, results, code, observations, status
):
    summary = _collect_corpus(checkout, tmp_path, tmp_path / "goldens.json", code, observations)
    assert summary["runs"]["ferric"]["status"] == status
    assert summary["runs"]["ferric"]["exit_code"] == code
    assert call("verify", *results.args).exit_code == 1


@pytest.mark.parametrize(
    "stale",
    [{"run_id": "other"}, {"files_sha256": "c" * 64}, {"complete": False}, {"status": "failed"}],
)
def test_goldens_of_another_or_unfinished_run_cannot_verify(checkout, tmp_path, results, stale):
    reference = _reference_report(checkout, tmp_path / "goldens.json", **stale)
    summary = _collect_corpus(checkout, tmp_path, reference)
    assert summary["runs"]["reference"]["status"] != "passed"
    assert call("verify", *results.args).exit_code == 1


@pytest.mark.parametrize(
    ("file", "value", "message"),
    [
        ("examples/status.json", {"run": 1, "gate": 0}, "exit codes"),
        ("examples/status.json", {"run": 0, "gate": 1}, "exit codes"),
        ("examples/status.json", {"run": 0}, "exit codes"),
        (
            "examples/compat-ci-gate.json",
            {"status": "failed", "failures": ["case.clp: diverged"]},
            "case.clp: diverged",
        ),
        ("examples/compat-ci-gate.json", None, "no report"),
    ],
)
def test_failed_missing_and_unfinished_steps_fail_the_verdict(
    tmp_path, results, file, value, message
):
    if value is None:
        (tmp_path / file).unlink()
    else:
        write_json(tmp_path / file, value)
    verdict = call("verify", *results.args)
    assert verdict.exit_code == 1
    assert message in verdict.output


@pytest.mark.parametrize(
    ("result", "error", "code"),
    [
        ({"matches": True, "output": ""}, None, 0),
        # A wrong golden is evidence; that CLIPS did not run is not.
        ({"matches": False, "output": "wrong"}, None, 0),
        ({"matches": False, "error": "reference timed out after 120.0s"}, None, 1),
        (None, {"stage": "version", "message": "expected CLIPS 6.30"}, 1),
    ],
)
def test_only_an_unusable_reference_fails_the_golden_action(
    checkout, tmp_path, monkeypatch, result, error, code
):
    output = tmp_path / "goldens.json"

    def corpus(_root, module, *_args):
        assert module == "ferric_tools.compat.corpus"
        results = {} if result is None else {"one.clp": result}
        write_json(output, {"evidence": {"error": error}, "results": results})
        return 0 if result == {"matches": True, "output": ""} else 1

    monkeypatch.setattr(evidence, "_tool", corpus)
    outcome = call(
        *("check-goldens", "--files", tmp_path / "files"),
        *("--runtime", tmp_path / "runtime.json", "--output", output),
    )
    assert outcome.exit_code == code


@pytest.mark.parametrize("failing", [None, "scan", "harness", "harness --check"])
def test_a_plan_is_complete_or_the_action_fails(checkout, tmp_path, monkeypatch, failing):
    steps = []

    def tool(root, module, *args):
        steps.append(" ".join((module.rpartition(".")[2], *args)))
        (root / evidence.EXAMPLES_MANIFEST).parent.mkdir(parents=True, exist_ok=True)
        (root / evidence.EXAMPLES_MANIFEST).write_text(steps[-1])
        return int(steps[-1] == failing)

    monkeypatch.setattr(evidence, "_tool", tool)
    output = tmp_path / "new-plan"
    result = call("plan-examples", "--files", tmp_path / "files", "--output", output)
    if failing:
        assert (result.exit_code, steps[-1]) == (1, failing)
    else:
        assert result.exit_code == 0, result.output
        assert steps == ["scan", "harness", "harness --check"]
        assert (output / "scan.json").read_text() == "scan"
        assert (output / "manifest.json").read_text() == "harness --check"


def _bind(results, output: Path):
    return call("bind", "--ferric", results.ferric, "--plan", results.plan, *results.args, output)


def test_bind_names_the_commit_everywhere_and_replaces_only_its_own_files(tmp_path, results):
    output = tmp_path / "bound"
    (output / "failures").mkdir(parents=True)
    (output / "failures" / "old.clp").write_text("(reset)\n")
    (output / "compat-ci-gate.md").write_text("old")
    (output / "other.txt").write_text("retain")
    bound = _bind(results, output)
    assert bound.exit_code == 0, bound.output
    summary = cs.load_summary(output / "corpus.json")
    assert summary["checkout"]["revision"] == REVISION
    assert {run["revision"] for run in summary["runs"].values()} == {REVISION}
    assert cs.corpus_verification(summary)["status"] == "verified"
    manifest = json.loads((output / "compat-manifest.json").read_text())
    assert manifest["candidate"]["commit_sha"] == REVISION
    assert UNBOUND_REVISION not in "".join(f.read_text() for f in output.glob("*.json"))
    assert [file.name for file in (output / "failures").iterdir()] == ["input.clp"]
    assert not (output / "compat-ci-gate.md").exists()
    assert (output / "other.txt").read_text() == "retain"


def test_refused_bind_leaves_no_evidence_of_an_earlier_commit(tmp_path, results):
    output = tmp_path / "bound"
    assert _bind(results, output).exit_code == 0
    results.ferric.write_bytes(b"another program")
    refusal = _bind(results, output)
    assert refusal.exit_code != 0
    assert "another Ferric program" in refusal.output
    assert not (output / "corpus.json").exists()


def test_bind_refuses_another_corpus(checkout, tmp_path, results):
    (checkout / Path(cs.MANIFEST).parent / "one.out").write_text("changed\n")
    refusal = _bind(results, tmp_path / "bound")
    assert refusal.exit_code != 0
    assert "another corpus" in refusal.output


@pytest.mark.parametrize("name", ["corpus.json", "compat-manifest.json"])
def test_bind_refuses_evidence_that_names_a_commit(tmp_path, results, name):
    assert _bind(results, tmp_path / "bound").exit_code == 0
    unbound = results.corpus if name == "corpus.json" else results.examples / name
    unbound.write_text((tmp_path / "bound" / name).read_text())
    refusal = _bind(results, tmp_path / "again")
    assert refusal.exit_code != 0
    assert "already names a commit" in refusal.output


def _compare(tmp_path: Path, *options: str):
    return call(
        *("compare", "--base", tmp_path / "base", "--head", tmp_path / "head"),
        *("--output", tmp_path / "report", *options),
    )


def test_compare_tells_no_change_from_a_regression(tmp_path, results):
    for side in ("base", "head"):
        assert _bind(results, tmp_path / side).exit_code == 0
    same = _compare(tmp_path)
    assert same.exit_code == 0, same.output
    assert "changed=false" in same.output.splitlines()

    path = tmp_path / "head" / "compat-manifest.json"
    manifest = json.loads(path.read_text())
    manifest["files"]["case.clp"] |= {"classification": "divergent", "reason": "facts"}
    write_json(path, manifest)
    worse = _compare(tmp_path)
    assert worse.exit_code == 1
    assert "changed=true" in worse.output.splitlines()
    report = (tmp_path / "report" / "compat-diff-report.md").read_text()
    assert "case.clp" in report and "Scanner" in report


def test_compare_requires_the_evidence_of_both_commits(tmp_path, results):
    assert _bind(results, tmp_path / "head").exit_code == 0
    assert _compare(tmp_path).exit_code != 0


def test_compare_refuses_evidence_of_another_base(tmp_path, results):
    for side in ("base", "head"):
        assert _bind(results, tmp_path / side).exit_code == 0
    assert _compare(tmp_path, "--base-sha", REVISION).exit_code == 0
    refusal = _compare(tmp_path, "--base-sha", "f" * 40)
    assert refusal.exit_code != 0
    assert "describes" in refusal.output
