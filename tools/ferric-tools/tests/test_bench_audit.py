"""The paired audit runner must retain actual medians and reject invalid inputs."""

import importlib.util
import json
import re
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[3] / "scripts" / "bench-audit.py"
spec = importlib.util.spec_from_file_location("bench_audit", SCRIPT)
assert spec and spec.loader
bench_audit = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bench_audit)


def test_audit_uses_median_and_preserves_raw_measurements(tmp_path):
    source = tmp_path / "criterion" / "case" / "paired"
    source.mkdir(parents=True)
    estimates = {"median": {"point_estimate": 7.0}, "mean": {"point_estimate": 99.0}}
    (source / "estimates.json").write_text(json.dumps(estimates))
    (source / "benchmark.json").write_text('{"full_id": "group/case"}')
    (source / "sample.json").write_text('{"sample": [3, 7, 11]}')
    result = bench_audit.read_medians(tmp_path / "criterion", "paired", tmp_path / "retained")
    assert result == {"group/case": 7.0}
    for filename in ("estimates.json", "sample.json", "benchmark.json"):
        assert (tmp_path / "retained" / "case" / "paired" / filename).read_bytes() == (
            source / filename
        ).read_bytes()


def test_audit_rejects_duplicate_full_ids(tmp_path):
    for name in ("case", "case_2"):
        source = tmp_path / "criterion" / name / "paired"
        source.mkdir(parents=True)
        (source / "benchmark.json").write_text('{"full_id": "group/case"}')
        (source / "estimates.json").write_text('{"median": {"point_estimate": 7.0}}')
    with pytest.raises(ValueError, match="duplicate Criterion ID"):
        bench_audit.read_medians(tmp_path / "criterion", "paired", tmp_path / "retained")


@pytest.mark.parametrize("value", [0, -1, "bad", float("inf"), float("nan")])
def test_audit_rejects_invalid_medians(tmp_path, value):
    source = tmp_path / "criterion" / "case" / "paired"
    source.mkdir(parents=True)
    (source / "benchmark.json").write_text('{"full_id": "case"}')
    (source / "estimates.json").write_text(json.dumps({"median": {"point_estimate": value}}))
    with pytest.raises(ValueError, match="invalid median"):
        bench_audit.read_medians(tmp_path / "criterion", "paired", tmp_path / "retained")


def test_audit_rejects_missing_measurements(tmp_path):
    with pytest.raises(ValueError, match="no Criterion measurements"):
        bench_audit.read_medians(tmp_path, "missing", tmp_path / "retained")


def test_audit_rejects_non_sha_input_before_accessing_git(tmp_path, monkeypatch):
    monkeypatch.setattr(
        "sys.argv",
        [str(SCRIPT), "main; echo invalid", "0" * 40, "audit-host", str(tmp_path / "output")],
    )
    monkeypatch.setattr(
        bench_audit.subprocess,
        "check_output",
        lambda *args, **kwargs: pytest.fail("invalid SHA reached git"),
    )
    with pytest.raises(SystemExit) as error:
        bench_audit.main()
    assert error.value.code == 2
    assert not (tmp_path / "output").exists()


@pytest.mark.parametrize("suite", ["audit-pilot", "audit-decision-long"])
def test_pilot_rejects_flags_that_would_silently_override_selection(tmp_path, monkeypatch, suite):
    monkeypatch.setenv("CARGO_ENCODED_RUSTFLAGS", "")
    monkeypatch.setattr("sys.argv", [str(SCRIPT), "a" * 40, "b" * 40, suite, str(tmp_path)])
    with pytest.raises(SystemExit) as error:
        bench_audit.main()
    assert error.value.code == 2


def test_decision_requires_an_unmodified_tree_baseline(tmp_path, monkeypatch):
    monkeypatch.delenv("CARGO_ENCODED_RUSTFLAGS", raising=False)
    monkeypatch.setenv("RUSTFLAGS", "-D warnings --cfg=ferric_expression_pilot")
    monkeypatch.setattr(
        "sys.argv", [str(SCRIPT), "a" * 40, "a" * 40, "audit-decision", str(tmp_path)]
    )
    with pytest.raises(SystemExit) as error:
        bench_audit.main()
    assert error.value.code == 2


@pytest.mark.parametrize("suite", ["audit-pilot", "audit-decision-long"])
def test_pilot_rejects_a_revision_without_the_interpreter(tmp_path, monkeypatch, suite, capsys):
    monkeypatch.delenv("CARGO_ENCODED_RUSTFLAGS", raising=False)
    monkeypatch.delenv("RUSTFLAGS", raising=False)
    monkeypatch.setattr("sys.argv", [str(SCRIPT), "a" * 40, "b" * 40, suite, str(tmp_path)])
    monkeypatch.setattr(bench_audit.subprocess, "check_output", lambda *args, **kwargs: "")
    with pytest.raises(SystemExit) as error:
        bench_audit.main()
    assert error.value.code == 2
    assert "counted-loop expression pilot" in capsys.readouterr().err


@pytest.mark.parametrize(
    "suite,missing",
    [(suite, False) for suite in bench_audit.FOCUSED_CASES]
    + [("audit-withdrawal-long", False), ("audit-decision-long", False), ("audit-reset", True)],
)
def test_focused_audit_checks_both_trees_then_reverses_order(tmp_path, monkeypatch, suite, missing):
    output = tmp_path / "output"
    monkeypatch.delenv("CARGO_ENCODED_RUSTFLAGS", raising=False)
    monkeypatch.setenv("RUSTFLAGS", "-D warnings")
    flags = "-D warnings"
    if suite.startswith(("audit-pilot", "audit-decision")):
        flags += " --cfg ferric_expression_pilot"
    decision = suite.startswith("audit-decision")
    base_flags = "-D warnings" if decision else flags
    head = "a" * 40 if decision else "b" * 40
    monkeypatch.setattr("sys.argv", [str(SCRIPT), "a" * 40, head, suite, str(output)])

    def git_output(command, **kwargs):
        if command[:3] == ("git", "ls-tree", "--name-only"):
            assert command[3] == head
            return command[-1]
        return ""

    monkeypatch.setattr(bench_audit.subprocess, "check_output", git_output)
    monkeypatch.setattr(bench_audit.platform, "platform", lambda: "test")
    monkeypatch.setattr(bench_audit.platform, "processor", lambda: "test")
    calls = []
    cases = bench_audit.FOCUSED_CASES[suite.removesuffix("-long")]

    def simulate(command, *, cwd, **kwargs):
        if command[0] == "git":
            return
        assert command[:2] == ["cargo", "bench"]
        assert kwargs["env"]["RUSTFLAGS"] == (base_flags if cwd.name == "base" else flags)
        if "--no-run" in command:
            calls.append(("build", cwd.name))
            return
        pattern = re.compile(command[command.index("--") + 1])
        assert all(pattern.search(case) for case in cases)
        assert not pattern.search("lifecycle_reset_only_10000")
        if "--test" in command:
            calls.append(("check", cwd.name))
            return
        calls.append(("measure", cwd.name))
        options = ["--sample-size", "--warm-up-time", "--measurement-time", "--nresamples"]
        settings = [int(command[command.index(key) + 1]) for key in options]
        assert settings == ([40, 2, 6, 50000] if suite.endswith("-long") else [20, 1, 2, 10000])
        label = command[command.index("--save-baseline") + 1]
        for case in cases:
            if missing and case == "lifecycle_reset_only_100":
                continue
            dest = cwd / "target" / "criterion" / case / label
            dest.mkdir(parents=True)
            (dest / "benchmark.json").write_text(json.dumps({"full_id": case}))
            value = 10 if cwd.name == "base" else 8
            (dest / "estimates.json").write_text(json.dumps({"median": {"point_estimate": value}}))

    monkeypatch.setattr(bench_audit.subprocess, "run", simulate)
    if missing:
        with pytest.raises(ValueError, match="lifecycle_reset_only_100"):
            bench_audit.main()
        assert not (output / "measurements.json").exists()
        return

    bench_audit.main()
    assert calls == [
        ("build", "base"),
        ("build", "head"),
        ("check", "base"),
        ("check", "head"),
        ("measure", "base"),
        ("measure", "head"),
        ("measure", "head"),
        ("measure", "base"),
    ]
    measurements = json.loads((output / "measurements.json").read_text())
    assert measurements["rustflags"] == flags
    assert measurements["base_rustflags"] == base_flags
    if suite.removesuffix("-long") == "audit-stack":
        reference = set(measurements["selections"]["Reference"])
        controls = set(measurements["selections"]["Controls"])
        assert (len(reference), len(controls)) == (37, 29)
        assert reference.isdisjoint(controls)
        assert reference | controls == cases
        assert {"expression_query_find_all_10k", "manners_128/manners_128_guests"} <= reference
        assert {"eval_callables/first/deffunction", "lifecycle_load_only_1000"} <= controls
        report = (output / "report.md").read_text()
        before, after = report.split("## Controls")
        assert all(f"| {name} |" in before for name in reference)
        assert all(f"| {name} |" in after for name in controls)
    rounds = measurements["rounds"]
    assert len(rounds) == 2
    for result in rounds:
        assert result.keys() == cases
        assert all(m["before_ns"] == 10 and m["after_ns"] == 8 for m in result.values())
