"""How CLIPS is started: what it may see, what it is told, and what identifies it."""

from __future__ import annotations

import json
from pathlib import Path
from types import SimpleNamespace

import pytest

from ferric_tools._harness import sha256_bytes
from ferric_tools.compat import reference
from ferric_tools.compat.reference import (
    DockerRuntime,
    NativeRuntime,
    ReferenceProvenanceError,
    reference_provenance,
)
from ferric_tools.compat.run import run_clips_observer

IMAGE_ID = "sha256:" + "d" * 64
BASE = "debian:bookworm-slim@sha256:" + "c" * 64

# Stands for Docker and for Debian's loader: it records how it was started.
RECORDER = """#!/bin/sh
printf '%s\\n' "$@" > "{directory}/arguments"
cat > "{directory}/stdin"
env > "{directory}/environment"
"""


def _record(clips: bytes, library: bytes) -> str:
    digests = (sha256_bytes(clips), sha256_bytes(library))
    return "|".join(
        ("FERRIC-CLIPS-PROVENANCE", "1", "6.30", "6.30-4.1", "linux/amd64", *digests, BASE + "\n")
    )


@pytest.fixture
def workspace(tmp_path) -> Path:
    root = tmp_path / "repo space Ω"
    fixture = root / "fixtures" / 'rules space Ω "quoted".clp'
    fixture.parent.mkdir(parents=True)
    fixture.write_text("(reset)\n", encoding="utf-8")
    return root


@pytest.fixture
def fixture_file(workspace) -> Path:
    return next(workspace.rglob("*.clp"))


@pytest.fixture
def runtime_description(tmp_path) -> Path:
    """What the `clips_runtime` rule writes, with a recorder for a loader."""
    files = tmp_path / "bazel" / "out"
    files.mkdir(parents=True)
    (files / "clips").write_bytes(b"clips")
    (files / "libclips.so.6").write_bytes(b"library")
    (files / "confine").write_bytes(b"confine")
    (files / "observer").write_bytes(b"observer")
    (files / "provenance").write_text(_record(b"clips", b"library"))
    (files / "loader").write_text(RECORDER.format(directory=tmp_path))
    (files / "loader").chmod(0o755)
    description = files / "runtime.json"
    description.write_text(
        json.dumps(
            {
                "base": "..",
                "clips": "out/clips",
                "confine": "out/confine",
                "libraries": ["out/libclips.so.6"],
                "loader": "out/loader",
                "observer": "out/observer",
                "provenance": "out/provenance",
            }
        )
    )
    return description


@pytest.fixture(params=["container", "native"])
def runtime(request, tmp_path, monkeypatch, runtime_description):
    """Each way to start CLIPS, with the program that it starts replaced by a recorder."""
    if request.param == "native":
        return NativeRuntime.load(runtime_description)
    docker = tmp_path / "bin" / "docker"
    docker.parent.mkdir()
    docker.write_text(RECORDER.format(directory=tmp_path))
    docker.chmod(0o755)
    monkeypatch.setenv("PATH", f"{docker.parent}:/usr/bin:/bin")
    return DockerRuntime()


def _path(runtime, file: Path, root: Path) -> str:
    """Where the started program finds a file of the workspace."""
    directory = "/workspace" if isinstance(runtime, DockerRuntime) else str(root)
    return f"{directory}/{file.relative_to(root)}"


def _run(runtime, runtime_description, *args: str) -> int:
    description = "" if isinstance(runtime, DockerRuntime) else str(runtime_description)
    return reference.main(["--runtime", description, "run", *args])


@pytest.mark.parametrize("quiet", [False, True])
def test_program_receives_its_files_and_expressions_on_stdin(
    tmp_path, workspace, fixture_file, runtime, runtime_description, quiet
):
    options = ("--quiet",) if quiet else ()
    arguments = ("--root", str(workspace), "--file", str(fixture_file), *options)
    assert _run(runtime, runtime_description, *arguments) == 0
    path = _path(runtime, fixture_file, workspace).replace('"', '\\"')
    assert (tmp_path / "stdin").read_text() == f'(batch* "{path}")\n(reset)\n(run)\n(exit)\n'
    command = (tmp_path / "arguments").read_text().splitlines()
    assert (command[-2:] == ["-f2", "/dev/stdin"]) is quiet

    assert _run(runtime, runtime_description, *arguments, "--op", "(facts)") == 0
    assert (tmp_path / "stdin").read_text() == f'(batch* "{path}")\n(facts)\n(exit)\n'


def test_container_is_isolated_and_sees_the_workspace_read_only(workspace):
    clips = DockerRuntime().clips(root=workspace, name="ferric-test")
    observer = DockerRuntime().observer("--source", "x", root=workspace, name="ferric-test")
    for command in (clips, observer):
        text = " ".join(command)
        assert "--network none --read-only --cap-drop ALL" in text
        assert "--security-opt no-new-privileges" in text
        assert f"-v {workspace}:/workspace:ro -w /workspace" in text
        assert "--name ferric-test" in text


def test_native_program_is_confined_with_no_environment_and_only_the_given_libraries(
    tmp_path, monkeypatch, workspace, runtime_description
):
    monkeypatch.setenv("SECRET", "caller")
    assert (
        reference.main(
            ["--runtime", str(runtime_description), "run", "--root", str(workspace)],
        )
        == 0
    )
    assert "SECRET" not in (tmp_path / "environment").read_text()
    files = tmp_path / "bazel" / "out"
    load = ["--inhibit-cache", "--library-path", str(files)]
    assert (tmp_path / "arguments").read_text().splitlines() == [
        *(*load, str(files / "confine")),
        *(str(files / "loader"), *load, str(files / "clips")),
    ]


def _observe(source: Path, root: Path, runtime, **bindings) -> dict:
    return run_clips_observer(
        str(source),
        str(root),
        runtime,
        30,
        **(
            {
                "fixture_id": "oracle.test",
                "nonce": "0123456789abcdef" * 2,
                "source_sha256": "a" * 64,
                "composed_sha256": "b" * 64,
                "globals_to_capture": (),
            }
            | bindings
        ),
    )


def test_observer_bindings_travel_on_stdin_only(tmp_path, workspace, fixture_file, runtime):
    result = _observe(fixture_file, workspace, runtime)
    command = (tmp_path / "arguments").read_text().splitlines()
    first, *operations = (tmp_path / "stdin").read_text().splitlines()
    key = result["observer_auth_key"]
    assert first == f"{'0123456789abcdef' * 2}|oracle.test|{'a' * 64}|{'b' * 64}|{key}"
    assert operations and "(exit)" not in operations
    # A fixture can read the argument list and the environment of its process.
    for secret in (key, "0123456789abcdef" * 2):
        assert not any(secret in argument for argument in command)
        assert secret not in (tmp_path / "environment").read_text()
    source = _path(runtime, fixture_file, workspace)
    assert command[-2:] == ["--source", source]
    if isinstance(runtime, DockerRuntime):
        assert "--ferric-observer" in command
        assert command[command.index("--name") + 1] == f"ferric-compat-{key[:32]}"
    else:
        assert command[-4:-2] == ["--repository-root", str(workspace)]


@pytest.mark.parametrize(
    "binding",
    [
        {"nonce": "not-hex"},
        {"fixture_id": "two\nlines"},
        {"fixture_id": "a|b"},
        {"source_sha256": "A" * 64},
        {"composed_sha256": "b" * 63},
    ],
)
def test_malformed_observer_bindings_start_nothing(
    tmp_path, workspace, fixture_file, runtime, binding
):
    with pytest.raises(ValueError):
        _observe(fixture_file, workspace, runtime, **binding)
    assert not (tmp_path / "arguments").exists()


def test_signal_of_a_native_observer_has_the_status_that_docker_reports(
    workspace, fixture_file, runtime_description
):
    runtime = NativeRuntime.load(runtime_description)
    runtime.loader.write_text("#!/bin/sh\nkill -9 $$\n")
    result = _observe(fixture_file, workspace, runtime)
    assert result["exit_code"] == 137
    assert result["termination"] == {"kind": "signal", "exit_code": None, "signal": 9}


def test_files_must_be_regular_and_inside_the_workspace(
    tmp_path, capsys, workspace, runtime, runtime_description
):
    outside = tmp_path / "outside.clp"
    outside.write_text("(reset)\n", encoding="utf-8")
    link = workspace / "fixtures" / "escaped.clp"
    link.symlink_to(outside)
    control = workspace / "fixtures" / "two\nlines.clp"
    control.write_text("(reset)\n", encoding="utf-8")
    for file, message in (
        (link, "not a regular file"),
        (workspace / "absent.clp", "not a regular file"),
        (outside, "file is not inside"),
        (control, "unsupported control character"),
    ):
        arguments = ("--root", str(workspace), "--file", str(file))
        assert _run(runtime, runtime_description, *arguments) == 1
        assert message in capsys.readouterr().err
        assert not (tmp_path / "arguments").exists()


def _measured(record: str, image_id: str = IMAGE_ID):
    """A runtime whose measurements the test supplies."""
    return SimpleNamespace(
        provenance_record=lambda: record,
        identity=lambda _timeout: image_id,
    )


def test_provenance_reports_every_measured_field():
    assert reference_provenance(_measured(_record(b"clips", b"library"))) == {
        "schema": "ferric.clips-reference-provenance",
        "version": 1,
        "engine": "clips",
        "engine_version": "6.30",
        "package": "clips",
        "package_version": "6.30-4.1",
        "platform": "linux/amd64",
        "binary_sha256": sha256_bytes(b"clips"),
        "library_sha256": sha256_bytes(b"library"),
        "base_image": BASE,
        "image_id": IMAGE_ID,
    }


@pytest.mark.parametrize(
    ("old", "new"),
    [
        ("|1|", "|2|"),
        ("6.30-4.1", "6.40-1"),
        ("linux/amd64", "linux/riscv64"),
        ("debian:", "ubuntu:"),
        ("|debian", "|extra|debian"),
        ("\n", ""),
        ("\n", "\n\n"),
        ("\n", "\nFERRIC-CLIPS-PROVENANCE|1|forged\n"),
        ("FERRIC", " FERRIC"),
    ],
)
def test_malformed_provenance_is_rejected(old, new):
    record = _record(b"clips", b"library").replace(old, new, 1)
    with pytest.raises(ReferenceProvenanceError, match="malformed"):
        reference_provenance(_measured(record))


def test_mutable_image_name_is_no_identity():
    with pytest.raises(ReferenceProvenanceError, match="malformed"):
        reference_provenance(_measured(_record(b"clips", b"library"), "clips:latest"))


def test_native_identity_covers_every_file_that_runs(runtime_description):
    runtime = NativeRuntime.load(runtime_description)
    assert reference_provenance(runtime)["binary_sha256"] == sha256_bytes(b"clips")
    before = runtime.identity(1)
    for path in (runtime.loader, runtime.confine, runtime.observer_binary, *runtime.libraries):
        content = path.read_bytes()
        path.write_bytes(content + b"changed")
        assert runtime.identity(1) != before
        path.write_bytes(content)
    assert runtime.identity(1) == before


@pytest.mark.parametrize("name", ["clips", "libclips.so.6"])
def test_native_files_must_be_the_ones_that_the_provenance_describes(runtime_description, name):
    (runtime_description.parent / name).write_bytes(b"replaced")
    with pytest.raises(ReferenceProvenanceError, match="is not the file"):
        reference_provenance(NativeRuntime.load(runtime_description))
