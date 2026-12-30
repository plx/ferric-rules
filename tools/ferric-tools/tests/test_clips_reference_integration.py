"""The pinned CLIPS reference itself: what the native observer reports and refuses."""

from __future__ import annotations

import hashlib
import os
import secrets
import subprocess
from pathlib import Path

import pytest

from ferric_tools.compat.projection import project_clips_observation
from ferric_tools.compat.reference import RUNTIME_VARIABLE, NativeRuntime, reference_provenance
from ferric_tools.compat.run import run_clips_observer

pytestmark = pytest.mark.skipif(
    RUNTIME_VARIABLE not in os.environ,
    reason="run //tools/ferric-tools:test_clips_reference_integration with Bazel",
)


@pytest.fixture
def runtime() -> NativeRuntime:
    return NativeRuntime.load(Path(os.environ[RUNTIME_VARIABLE]))


def test_files_are_the_ones_that_the_provenance_describes(runtime):
    assert reference_provenance(runtime)["engine_version"] == "6.30"


def test_probe_owns_private_and_imported_facts_without_lookup_errors(runtime, tmp_path):
    source = tmp_path / "modules.clp"
    source.write_text(
        """
(defmodule LEFT (export deftemplate shared))
(deftemplate LEFT::shared (slot value))
(deftemplate LEFT::private (slot value))
(deffacts LEFT::seed (shared (value imported)) (private (value left)))
(defmodule RIGHT)
(deftemplate RIGHT::private (slot value))
(deffacts RIGHT::seed (private (value right)))
(defmodule VIEW (import LEFT deftemplate shared))
(defmodule OWN)
(deffacts OWN::seed (initial-fact 7))
(defrule MAIN::ready => (printout t "ready" crlf))
""",
        encoding="utf-8",
    )
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    result = run_clips_observer(
        str(source),
        str(tmp_path),
        runtime,
        30,
        fixture_id="observer.module-ownership",
        nonce=secrets.token_hex(16),
        source_sha256=digest,
        composed_sha256=digest,
        globals_to_capture=(),
    )
    assert result["exit_code"] == 0, result
    assert "observation_error" not in result, result
    raw = result["observation"]
    assert raw["protocol_issues"] == []
    assert raw["run"]["rules_fired"] == 1
    projected = project_clips_observation(raw, harness_identity=None)
    assert projected["channels"] == {"stdout": "ready\n", "stderr": ""}
    assert projected["diagnostic"] == {
        "phase": "none",
        "category": "none",
        "continued": True,
    }
    # Imported shared facts appear once; same-named private templates retain
    # their actual owners and distinct values, regardless of enumeration order.
    assert {
        (fact["module"], fact["template"], fact["slots"][0]["value"]["value"])
        for fact in projected["facts"]
        if fact["kind"] == "template"
    } == {
        ("LEFT", "shared", "imported"),
        ("LEFT", "private", "left"),
        ("RIGHT", "private", "right"),
    }
    assert len(projected["facts"]) == 4
    # The initial fact of MAIN is no result of the program, but this one is.
    ordered = [fact for fact in projected["facts"] if fact["kind"] == "ordered"]
    assert [(fact["module"], fact["relation"]) for fact in ordered] == [("OWN", "initial-fact")]


@pytest.mark.parametrize(
    ("root", "plan", "message"),
    [
        ("workspace", "outside.plan", "not a contained regular file"),
        ("workspace", "workspace/link.plan", "not a contained regular file"),
        ("workspace", "workspace-2/outside.plan", "not a contained regular file"),
        ("workspace", "workspace/inside.plan", "scenario plan"),
        ("absent", "workspace/inside.plan", "repository root is not a directory"),
        ("outside.plan", "workspace/inside.plan", "repository root is not a directory"),
        ("/", "workspace/inside.plan", "repository root is not a directory"),
    ],
)
def test_observer_reads_only_regular_files_below_its_root(runtime, tmp_path, root, plan, message):
    for directory in ("workspace", "workspace-2"):
        (tmp_path / directory).mkdir()
    for file in ("outside.plan", "workspace-2/outside.plan", "workspace/inside.plan"):
        (tmp_path / file).write_text("no plan\n")
    (tmp_path / "workspace/link.plan").symlink_to(tmp_path / "outside.plan")
    result = subprocess.run(
        runtime.observer("--scenario", str(tmp_path / plan), root=tmp_path / root, name="test"),
        input="|".join(("0" * 32, "observer.root", "a" * 64, "b" * 64, "c" * 64)) + "\n",
        env=runtime.environment,
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert result.returncode == 127
    assert message in result.stderr
