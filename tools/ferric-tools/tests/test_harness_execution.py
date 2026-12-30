"""Run a generated harness with the ferric program that Bazel built."""

import os
import re
import subprocess

from ferric_tools._harness import HARNESS_GENERATION_VERSION, build_harness_plans
from ferric_tools._paths import repo_root


def test_generated_verifier_executes_after_trailing_module_without_changing_feature_output(
    tmp_path,
):
    source_text = (
        "(defmodule MAIN)\n"
        "(defrule MAIN::feature-result\n"
        "   (declare (salience -10000))\n"
        "   (initial-fact)\n"
        "   =>\n"
        '   (printout t "FEATURE|module=MAIN" crlf))\n'
        "(defmodule TRAILING)\n"
    )
    root = tmp_path / "fixture-repo"
    examples = root / "tests" / "examples"
    source = examples / "trailing.clp"
    source.parent.mkdir(parents=True)
    source.write_text(source_text, encoding="utf-8")
    plan = build_harness_plans(
        {"trailing.clp": {"runability": "library"}},
        examples_dir=examples,
        output_dir=root / ".ferric-compat" / "harnesses",
        root=root,
        eligible_keys={"trailing.clp"},
    )["trailing.clp"]
    assert plan.harness_bytes is not None
    composed = root / "composed.clp"
    composed.write_bytes(plan.source_bytes + b"\n" + plan.harness_bytes)

    command = [str(repo_root() / os.environ["FERRIC_BIN"]), "run"]
    baseline = subprocess.run(
        [*command, str(source)],
        capture_output=True,
        text=True,
        timeout=300,
    )
    instrumented = subprocess.run(
        [*command, str(composed)],
        capture_output=True,
        text=True,
        timeout=300,
    )

    assert baseline.returncode == 0, baseline.stderr
    assert instrumented.returncode == 0, instrumented.stderr
    rule_match = re.search(
        rb"\(defrule MAIN::(ferric-harness-[0-9a-f]{64})-verify\b",
        plan.harness_bytes,
    )
    assert rule_match is not None
    verifier_id = rule_match.group(1).decode()
    proof_lines = [
        line for line in instrumented.stdout.splitlines() if line.startswith("FERRIC-HARNESS|")
    ]
    assert proof_lines == [
        f"FERRIC-HARNESS|{HARNESS_GENERATION_VERSION}|{verifier_id}|START",
        (f"FERRIC-HARNESS|{HARNESS_GENERATION_VERSION}|{verifier_id}|STATE|focus=MAIN"),
        f"FERRIC-HARNESS|{HARNESS_GENERATION_VERSION}|{verifier_id}|COMPLETE",
    ]
    feature_lines = [
        line for line in instrumented.stdout.splitlines() if not line.startswith("FERRIC-HARNESS|")
    ]
    assert feature_lines == baseline.stdout.splitlines() == ["FEATURE|module=MAIN"]
