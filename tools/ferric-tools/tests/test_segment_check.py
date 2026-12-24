"""Tests for the sweep over the extracted test-suite segments."""

from __future__ import annotations

import json
import stat

import pytest
from typer.testing import CliRunner

from ferric_tools._paths import repo_root
from ferric_tools.bat import segment


@pytest.fixture
def repository(tmp_path, monkeypatch):
    """A repository whose `ferric check` refuses every file that says so."""
    monkeypatch.setattr(segment, "repo_root", lambda: tmp_path)
    segments = tmp_path / "tests/generated/test-suite-segments"
    segments.mkdir(parents=True)
    (segments / "good.clp").write_text("(defrule r =>)\n")
    (segments / "bad.clp").write_text("(refuse)\n")
    ferric = tmp_path / "bin/ferric"
    ferric.parent.mkdir()
    ferric.write_text(
        '#!/bin/sh\ntest "$1" = check || exit 9\n'
        'grep -q refuse "$2" || exit 0\n'
        'echo "ferric check: [CODE1] refused at line 1, column 1" >&2\nexit 1\n'
    )
    ferric.chmod(ferric.stat().st_mode | stat.S_IXUSR)
    # The recipe runs somewhere else.
    elsewhere = tmp_path / "tools/ferric-tools"
    elsewhere.mkdir(parents=True)
    monkeypatch.chdir(elsewhere)
    return tmp_path


def expect(repository, entries):
    path = repository / "tests/generated/segment-check-expectations.json"
    path.write_text(json.dumps({"version": 2, "groups": [], "entries": entries}))


def sweep(*args):
    return CliRunner().invoke(segment.app, ["--ferric-bin", "bin/ferric", *args])


def test_relative_paths_start_at_the_repository_root(repository):
    expect(repository, {"bad.clp": {"contains": ["[CODE1] refused"]}})
    result = sweep("--json-out", "out/report.json")
    assert result.exit_code == 0, result.output
    report = json.loads((repository / "out/report.json").read_text())
    assert report["total"] == 2
    assert report["files"]["bad.clp"]["status"] == "expected_fail"
    assert report["files"]["good.clp"]["status"] == "pass"


@pytest.mark.parametrize(
    "entries",
    [
        {},
        {"bad.clp": {"contains": ["another reason"]}},
        {"bad.clp": {"contains": ["[CODE1]"]}, "good.clp": {"contains": []}},
    ],
)
def test_a_result_that_is_not_expected_fails(repository, entries):
    expect(repository, entries)
    assert sweep().exit_code == 1


def test_missing_inputs_fail(repository):
    assert sweep().exit_code == 2, "no expectations"
    expect(repository, {})
    assert sweep("--ferric-bin", "bin/none").exit_code == 2
    assert sweep("--segments-dir", "bin").exit_code == 2, "no segments"


def test_every_expected_segment_exists_and_says_why():
    generated = repo_root() / "tests/generated"
    payload = json.loads((generated / "segment-check-expectations.json").read_text())
    for name, entry in payload["entries"].items():
        assert (generated / "test-suite-segments" / name).is_file(), name
        assert entry["contains"], name
        assert entry["category"] in {"intentional-invalid-fixture", "documented-difference"}, name
