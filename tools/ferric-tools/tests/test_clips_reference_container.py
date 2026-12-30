"""The container and the files without it are the same reference. Needs a Docker daemon."""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

from ferric_tools._paths import repo_root
from ferric_tools.compat.corpus import run_reference
from ferric_tools.compat.projection import project_clips_observation
from ferric_tools.compat.reference import (
    RUNTIME_VARIABLE,
    DockerRuntime,
    NativeRuntime,
    reference_provenance,
)
from ferric_tools.compat.run import run_clips_observer

ARCHIVE_VARIABLE = "FERRIC_CLIPS_IMAGE_ARCHIVE"
SAMPLE = 60

pytestmark = pytest.mark.skipif(
    ARCHIVE_VARIABLE not in os.environ,
    reason="run //tools/ferric-tools:test_clips_reference_container with Bazel",
)


@pytest.fixture(scope="module")
def runtimes() -> tuple[DockerRuntime, NativeRuntime]:
    subprocess.run(["docker", "load", "--input", os.environ[ARCHIVE_VARIABLE]], check=True)
    # As every assessment does: whatever `latest` becomes, these are the bytes.
    container = DockerRuntime(DockerRuntime().identity(30))
    return container, NativeRuntime.load(Path(os.environ[RUNTIME_VARIABLE]))


@pytest.fixture
def workspace(tmp_path) -> Path:
    # Without capabilities, root in the container is an ordinary user to the host.
    tmp_path.chmod(0o755)
    return tmp_path


def test_provenance_is_the_same(runtimes):
    container, native = (reference_provenance(runtime) for runtime in runtimes)
    assert container.pop("image_id") != native.pop("image_id")
    assert container == native


def test_observations_are_the_same(runtimes, workspace):
    source = workspace / "program.clp"
    shutil.copyfile(repo_root() / "tests/examples/ferric-oracle/empty-output-state.clp", source)
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    observations = []
    for runtime in runtimes:
        result = run_clips_observer(
            str(source),
            str(workspace),
            runtime,
            60,
            fixture_id="observer.container",
            nonce="0" * 32,
            source_sha256=digest,
            composed_sha256=digest,
            globals_to_capture=(),
        )
        assert result["exit_code"] == 0, result
        assert result["observation"]["protocol_issues"] == []
        observations.append(project_clips_observation(result["observation"], harness_identity=None))
    assert observations[0]["facts"]
    assert observations[0] == observations[1]


def test_neither_lets_a_program_change_files(runtimes, workspace):
    (workspace / "kept.txt").write_text("kept\n")
    program = """
(printout t (open "new.txt" a "w") (open "kept.txt" b "w") (open "/tmp/new.txt" c "w"))
(printout t (remove "kept.txt") (rename "kept.txt" "new.txt"))
(printout t (open "kept.txt" d "r") (open "/dev/null" e "w") crlf)
(exit)
"""
    for runtime in runtimes:
        result = subprocess.run(
            runtime.clips("-f2", "/dev/stdin", root=workspace, name="ferric-container-test"),
            input=program,
            cwd=workspace,
            env=runtime.environment,
            capture_output=True,
            text=True,
            check=True,
            timeout=60,
        )
        assert result.stdout == "FALSE" * 5 + "TRUETRUE\n"
    assert [path.name for path in workspace.iterdir()] == ["kept.txt"]


def test_container_reproduces_goldens(runtimes, workspace):
    """A sample from the whole corpus; the native runtime reproduces every golden."""
    relative = Path("tests/clips_compat/corpus")
    corpus = workspace / relative
    shutil.copytree(repo_root() / relative, corpus, copy_function=shutil.copyfile)
    cases = json.loads((corpus / "manifest.json").read_text())["cases"]
    sample = cases[:: len(cases) // SAMPLE]
    assert len(sample) >= SAMPLE
    wrong = [
        case["path"]
        for case in sample
        if run_reference(workspace, case, runtimes[0], 120).encode("utf-8", "surrogateescape")
        != (corpus / case["path"]).with_suffix(".out").read_bytes()
    ]
    assert wrong == []
