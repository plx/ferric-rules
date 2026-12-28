#!/usr/bin/env python3
"""Paired release Criterion measurements for bounded performance audit suites."""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile
import tomllib

SUITES = {
    "audit-host": {
        "ferric-rules": ["cascade_bench", "churn_bench", "negation_bench", "forall_bench", "query_bench", "engine_bench"],
        "ferric-rules-runtime": ["template_registry_bench"],
    },
    "audit-focus": {
        "ferric-rules": ["engine_bench", "module_bench", "strategy_bench", "manners_bench", "waltz_bench"],
    },
    "audit-storage": {
        "ferric-rules": ["engine_bench", "join_bench", "churn_bench", "cascade_bench", "manners_bench", "alpha_fanout_bench"],
        "ferric-rules-core": ["storage_indices_bench"],
    },
    "audit-cascade": {
        "ferric-rules": ["cascade_bench", "churn_bench", "negation_bench", "forall_bench", "engine_bench", "manners_bench"],
        "ferric-rules-core": ["storage_indices_bench"],
    },
    "audit-queries": {"ferric-rules": ["query_bench"]},
    "audit-siblings": {"ferric-rules": ["manners_bench", "strategy_bench", "churn_bench"]},
    "audit-alternatives": {
        "ferric-rules": ["manners_bench", "strategy_bench", "churn_bench", "join_bench"],
    },
    "audit-stack": {
        "ferric-rules": ["join_bench", "waltz_bench", "exists_bench", "churn_bench", "evaluator_bench",
                         "query_bench", "engine_bench", "manners_bench", "constraint_bench", "negation_bench"],
    },
    "audit-counts": {"ferric-rules": ["query_bench"]},
    "audit-equality": {"ferric-rules": ["query_bench"]},
    "audit-index": {"ferric-rules": ["query_bench", "churn_bench", "engine_bench"]},
    "audit-expressions": {"ferric-rules": ["evaluator_bench", "engine_bench"]},
    "audit-pilot": {"ferric-rules": ["evaluator_bench", "engine_bench"]},
    "audit-decision": {"ferric-rules": ["evaluator_bench", "engine_bench", "serialization_bench"]},
    "audit-reset": {"ferric-rules": ["engine_bench", "exists_bench"]},
    "audit-matches": {
        "ferric-rules": ["join_bench", "manners_bench", "waltz_bench", "engine_bench", "query_bench"],
        "ferric-rules-core": ["storage_indices_bench"],
    },
    "audit-withdrawal": {
        "ferric-rules": ["churn_bench", "negation_bench", "manners_bench", "cascade_bench"],
    },
    "audit-agenda": {
        "ferric-rules": ["strategy_bench", "manners_bench", "module_bench"],
        "ferric-rules-core": ["storage_indices_bench"],
    },
    "audit-buckets": {
        "ferric-rules": ["strategy_bench", "manners_bench", "module_bench", "churn_bench", "engine_bench"],
        "ferric-rules-core": ["storage_indices_bench"],
    },
    "audit-core": {"ferric-rules-core": ["storage_indices_bench"]},
    "audit-full": {"ferric-rules": ["*"]},
    "audit-runtime": {"ferric-rules-runtime": ["*"]},
    "audit-ffi": {"ferric-rules-ffi": ["capi_bench"]},
}


# Select exact Criterion IDs. Comparing equal but incomplete sets would hide
# a missing control, e.g. after a benchmark rename on the overlaid head.
STRATEGIES = ("Depth", "Breadth", "Lex", "Mea")
FOCUSED_CASES = {
    "audit-expressions": {
        *(f"eval_callables/{phase}{name}" for phase in ("first/", "load/", "cold_one/", "cold/", "")
          for name in ("deffunction", "deffunction_untaken_branch")),
        "eval_loop/eval_loop_100000", "eval_loop/reset_run_100000",
        *(f"eval_control_frames/{phase}{name}" for phase in ("cold/", "")
          for name in ("conditional_10000", "nested_100x100")),
        "lifecycle_load_reset_run_1000", "lifecycle_reset_run_1000",
    },
    "audit-agenda": {
        "agenda_token_index_cycle", "manners_32_guests", "manners_128/manners_128_guests",
        *(f"manners_128/manners_128_guests_{s}" for s in ("breadth", "lex", "mea")),
        *(f"strategy_{case}/{s.lower()}" for case in ("activations200", "churn1000") for s in STRATEGIES),
        *(f"module_dormant_focus/{s}/{n}" for s in STRATEGIES for n in (512, 2048)),
        *(f"agenda_long_basis/cycle/{s}" for s in STRATEGIES),
        *(f"agenda_long_basis/cancel_{s}/{n}" for s in STRATEGIES for n in (256, 1024)),
    },
    "audit-withdrawal": {
        "churn_500_facts", "churn_2000_facts", "negation_50_blockers", "negation_1000_blockers",
        "manners_32_guests", "manners_128/manners_128_guests",
        "cascade_d3_100k", "cascade_d3_100k_run_only", "cascade_d10_30k/cascade_d10_30k",
        *(f"retract_independent_memories/{kind}/128" for kind in ("ncc", "exists", "negative")),
        *(f"gate_withdrawal/{kind}/{n}" for kind in ("siblings", "overlap", "sparse") for n in (256, 1024)),
    },
    "audit-reset": {
        "exists_200s_50r/exists_200s_50r",
        *(f"lifecycle_{phase}_{size}" for size in (100, 1000)
          for phase in ("load_only", "reset_only", "run_only", "reset_run", "load_reset_run")),
    },
    "audit-matches": {
        "join_3_wide", "join_9_wide", "join_21/join_21_wide", "join_nested_multifields_100",
        "manners_8_guests", "manners_32_guests", "manners_128/manners_128_guests",
        "waltz_5_junctions", "waltz_100_junctions", "expression_query_find_all_10k",
        "lifecycle_load_only_1000", "lifecycle_reset_only_1000", "lifecycle_reset_run_1000",
        *(f"token_parent_walk/{case}" for case in ("one_3", "two_9", "two_21", "five_21", "sparse_21")),
    },
}
FOCUSED_CASES["audit-siblings"] = {
    "manners_16_guests", "manners_32_guests", "manners_64/manners_64_guests",
    "manners_128/manners_128_guests", "churn_1000_facts", "churn_2000_facts",
    *(f"manners_128/manners_128_guests_{s}" for s in ("breadth", "lex", "mea")),
    *(f"strategy_{case}/{s.lower()}" for case in ("activations200", "churn1000") for s in STRATEGIES),
    *(f"requests/{kind}/{s}/{n}" for kind in ("Separate", "Shared")
      for s in ("Depth", "Breadth") for n in (32, 64, 128)),
}
FOCUSED_CASES["audit-alternatives"] = {
    *FOCUSED_CASES["audit-siblings"],
    "join_3_wide", "join_9_wide", "join_21/join_21_wide", "join_nested_multifields_100",
}

# Keep the published subset distinct from later controls. The loop, callable,
# constraint and larger scene IDs include their Criterion group names.
STACK_REFERENCE = {
    "rhs_query_product_50x50", "rhs_query_product_100x100",
    *(f"eval_loop/eval_loop_{n}" for n in (1000, 10000, 100000)),
    *(f"eval_control_frames/{case}" for case in (
        "unnamed_10000", "nested_100x100", "conditional_10000", "progn_1000",
    )),
    *(f"eval_callables/{case}" for case in (
        "deffunction", "deffunction_untaken_branch", "funcall", "generic_40_methods", "call_next_method_5",
    )),
    "eval_deffunction/eval_defun_global_sum_10000",
    "join_3_wide", "join_9_wide", "join_21/join_21_wide",
    "exists_50s_10r", "exists_100s_20r", "exists_200s_50r/exists_200s_50r",
    "waltz_100_junctions", "waltz_500/waltz_500_junctions", "waltz_1000/waltz_1000_junctions",
    "churn_2000_facts", "negation_5000/negation_5000_blockers",
    "lifecycle_reset_run_1000", "lifecycle_load_reset_run_1000",
    *(f"constraint_predicate/constraint_pred_{n}" for n in (500, 1000)),
    *(f"constraint_negation/constraint_neg_{n}" for n in (100, 500, 1000)),
    "expression_query_find_all_10k", "expression_query_any_product_100x100",
    "expression_query_find_all_wide_1k", "manners_128/manners_128_guests",
}
STACK_CONTROLS = {
    "churn_1000_facts", "waltz_5_junctions",
    "manners_8_guests", "manners_32_guests", "manners_64/manners_64_guests",
    *(f"eval_callables/{phase}/{case}" for phase in ("first", "load") for case in (
        "deffunction", "deffunction_untaken_branch", "funcall", "generic_1_method",
        "generic_40_methods", "generic_40_methods_late", "call_next_method_5",
    )),
    "eval_callables/generic_1_method", "eval_callables/generic_40_methods_late",
    *(f"lifecycle_{phase}_{n}" for phase in ("load_only", "reset_only", "run_only") for n in (100, 1000)),
    "lifecycle_load_reset_run_100", "lifecycle_reset_run_100",
}
FOCUSED_CASES["audit-stack"] = STACK_REFERENCE | STACK_CONTROLS

FOCUSED_CASES["audit-buckets"] = {
    *FOCUSED_CASES["audit-agenda"],
    "churn_500_facts", "churn_2000_facts",
    *(f"lifecycle_{phase}_1000" for phase in ("load_only", "reset_only", "run_only", "reset_run", "load_reset_run")),
    *(f"agenda_salience/{s}/{n}" for s in STRATEGIES for n in (1, 2, 1024)),
}
FOCUSED_CASES["audit-pilot"] = {
    *FOCUSED_CASES["audit-expressions"],
    "eval_loop/eval_loop_1000", "eval_loop/eval_loop_10000", "eval_control_frames/unnamed_10000",
    "eval_callables/warm_one/deffunction", "eval_callables/warm_one/deffunction_untaken_branch",
    *(f"eval_callables/{phase}deffunction_taken_branch"
      for phase in ("first/", "warm_one/", "load/", "cold_one/", "cold/", "")),
}
FOCUSED_CASES["audit-queries"] = {
    *(f"query_outer_100x100/{phase}" for phase in ("first", "repeat", "reject_all", "cold")),
    *(f"expression_query_find_all_{size}{phase}"
      for size in ("10k", "wide_1k") for phase in ("", "_first", "_repeat")),
    "expression_query_any_product_100x100", "rhs_query_product_100x100",
    "api_query_scan_1000i_50c", "api_query_load_1000i_50c",
}
FOCUSED_CASES["audit-counts"] = {
    *FOCUSED_CASES["audit-queries"],
    *(f"query_count_10k/{phase}" for phase in (
        "first_all", "repeat_none", "repeat_sparse", "repeat_half", "repeat_all",
        "addresses_none", "addresses_all", "cold_all",
    )),
}
FOCUSED_CASES["audit-equality"] = {
    *FOCUSED_CASES["audit-queries"],
    *(f"query_equality/disjoint_{n}" for n in (4, 8, 16, 25, 100, 400, 800)),
    *(f"query_equality/{kind}_{n}" for kind in ("first", "second", "last") for n in (4, 100, 400)),
    *(f"query_equality/{kind}_{n}" for kind in ("row_end", "second_outer") for n in (8, 100, 400, 4096)),
    "query_equality/cold_disjoint_100", "query_equality/cold_first_100",
}
FOCUSED_CASES["audit-index"] = {
    *FOCUSED_CASES["audit-queries"],
    "query_count_10k/addresses_none", "query_count_10k/addresses_all",
    "engine_create", "lifecycle_load_reset_run_1000", "lifecycle_reset_run_1000",
    "churn_1000_facts", "churn_2000_facts",
    *(f"query_index/{phase}_{groups}" for groups in (2, 10, 100) for phase in (
        "first", "second", "repeat", "addresses", "miss", "change_1", "change_4",
        "batch_2", "batch_4", "batch_16", "cold_1", "cold_8", "cold_32",
    )),
}
CALLABLES = ("deffunction", "deffunction_taken_branch", "deffunction_untaken_branch")
FOCUSED_CASES["audit-decision"] = {
    *FOCUSED_CASES["audit-pilot"],
    *(f"eval_callables/{phase}deffunction_mixed"
      for phase in ("first/", "warm_one/", "load/", "cold_one/", "cold/", "")),
    *(f"eval_sweep/first/{name}/{n}" for name in CALLABLES for n in (2, 8, 32, 128, 512, 1000)),
    *(f"eval_sweep/cold/{name}/{n}" for name in CALLABLES for n in (8, 128)),
    *(f"eval_sweep/cold/counted_{n}" for n in (1, 8, 32, 128, 512)),
    *(f"eval_sweep/{phase}/{name}" for phase in ("first", "warm")
      for name in ("counted_1", "counted_100000", "unnamed_10000", "nested_100x100", "conditional_10000")),
    *(f"eval_restore/{phase}/{name}_{n}" for phase in ("only", "run")
      for name in (*CALLABLES, "deffunction_mixed") for n in (1, 1000)),
    *(f"eval_restore/{phase}/counted_{n}" for phase in ("only", "run") for n in (1, 100000)),
    "reset_run_join_3", "snapshot_cbor_medium/deserialize",
}


def read_medians(criterion: Path, label: str, destination: Path) -> dict[str, float]:
    medians = {}
    for estimates in sorted(criterion.glob(f"**/{label}/estimates.json")):
        # Criterion normalizes slashes in group names for the filesystem.
        # Match on the actual ID, but retain files at their original paths.
        directory = estimates.parent.parent.relative_to(criterion)
        case = json.loads(estimates.with_name("benchmark.json").read_text())["full_id"]
        if case in medians:
            raise ValueError(f"duplicate Criterion ID: {case}")
        median = json.loads(estimates.read_text())["median"]["point_estimate"]
        if not isinstance(median, (float, int)) or not 0 < median < float("inf"):
            raise ValueError(f"invalid median for {case}: {median}")
        medians[case] = median
        shutil.copytree(estimates.parent, destination / directory / label, dirs_exist_ok=True)
    if not medians:
        raise ValueError(f"no Criterion measurements for {label}")
    return medians


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("head")
    longer = [f"{name}-long" for name in FOCUSED_CASES]
    parser.add_argument("suite", choices=[*SUITES, *longer])
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    selection_name = args.suite.removesuffix("-long")
    base_flags = rustflags = os.environ.get("RUSTFLAGS", "")
    pilot = selection_name in {"audit-pilot", "audit-decision"}
    if pilot:
        if "CARGO_ENCODED_RUSTFLAGS" in os.environ:
            parser.error("CARGO_ENCODED_RUSTFLAGS overrides the pilot build selection")
        if selection_name == "audit-decision" and "ferric_expression_pilot" in base_flags:
            parser.error("audit-decision needs a tree baseline without ferric_expression_pilot")
        rustflags = f"{rustflags} --cfg ferric_expression_pilot".strip()
        if selection_name == "audit-pilot":
            base_flags = rustflags
    for revision in (args.base, args.head):
        if not re.fullmatch(r"[0-9a-fA-F]{40}", revision):
            parser.error("base and head must be full 40-digit commit SHAs")
    repo = Path(__file__).resolve().parent.parent
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)

    def capture(*command: str) -> str:
        return subprocess.check_output(command, cwd=repo, text=True).strip()

    def run(command: list[str], cwd: Path, log: str) -> None:
        print(f"{log}: {' '.join(command)}", flush=True)
        with (output / log).open("w") as stream:
            environment = os.environ.copy()
            if command[0] == "cargo":
                environment["CARGO_TARGET_DIR"] = str(cwd / "target")
                if pilot:
                    environment["RUSTFLAGS"] = base_flags if cwd == trees["base"] else rustflags
            subprocess.run(command, cwd=cwd, env=environment, stdout=stream, stderr=subprocess.STDOUT, check=True)

    for revision in (args.base, args.head):
        capture("git", "cat-file", "-e", f"{revision}^{{commit}}")
    # A cfg unknown to the selected revision is a no-op. A pre-pilot base
    # is useful, but timing two tree builds invalidates the comparison.
    if pilot and not capture(
        "git", "ls-tree", "--name-only", args.head, "--",
        "crates/ferric-rules-runtime/src/evaluator/instructions/counted.rs",
    ):
        parser.error("the head revision must contain the counted-loop expression pilot")
    profiles = {}
    for name, revision in (("base", args.base), ("head", args.head)):
        manifest = tomllib.loads(capture("git", "show", f"{revision}:Cargo.toml"))
        profiles[name] = {key: value for key, value in manifest.get("profile", {}).items() if key in {"release", "bench"}}
    if profiles["base"] != profiles["head"]:
        raise ValueError("base and head use different release/bench profiles")
    suite = SUITES[selection_name]
    command = ["cargo", "bench"]
    for package in suite:
        command += ["-p", package]
    command += ["--features", "serde"]
    for bench in dict.fromkeys(bench for benches in suite.values() for bench in benches):
        command += ["--bench", bench]
    cases = FOCUSED_CASES.get(selection_name)
    selection = ["^(" + "|".join(map(re.escape, sorted(cases))) + ")$"] if cases else []
    sampling = [*selection, "--noplot", "--sample-size", "20", "--warm-up-time", "1",
                "--measurement-time", "2" if cases else "1"]
    if args.suite in longer:
        sampling = [*selection, "--noplot", "--sample-size", "40", "--warm-up-time", "2",
                    "--measurement-time", "6", "--nresamples", "50000"]
    elif cases:
        sampling += ["--nresamples", "10000"]
    metadata = {
        "base_revision": args.base, "head_revision": args.head,
        "benchmark_source_revision": args.head, "suite": args.suite,
        "command": command, "criterion_arguments": sampling,
        "rustc": capture("rustc", "-Vv"), "platform": platform.platform(),
        "machine": platform.machine(), "rustflags": rustflags, "base_rustflags": base_flags,
        "profile": profiles["head"],
        "cpu": Path("/proc/cpuinfo").read_text() if Path("/proc/cpuinfo").exists() else platform.processor(),
        "note": "Identical benchmark sources; both builds finish before base/head then head/base measurements. Existing per-group sample-size overrides remain in effect.",
    }
    if selection_name == "audit-stack":
        metadata["selections"] = {"Reference": sorted(STACK_REFERENCE), "Controls": sorted(STACK_CONTROLS)}
    (output / "environment.json").write_text(json.dumps(metadata, indent=2) + "\n")
    with tempfile.TemporaryDirectory(prefix="ferric-audit-") as temporary:
        trees = {name: Path(temporary) / name for name in ("base", "head")}
        try:
            for name, revision in (("base", args.base), ("head", args.head)):
                run(["git", "worktree", "add", "--detach", str(trees[name]), revision], repo, f"checkout-{name}.log")
                # Only benchmark source is overlaid. Production code and manifests
                # remain at the selected revision, including its release profile.
                for package in suite:
                    prefix = f"crates/{package}/benches/"
                    files = capture("git", "ls-tree", "-r", "--name-only", args.head, "--", prefix).splitlines()
                    for filename in files:
                        if not filename.startswith(prefix) or ".." in Path(filename).parts:
                            raise ValueError(f"invalid benchmark path: {filename}")
                        destination = trees[name] / filename
                        destination.parent.mkdir(parents=True, exist_ok=True)
                        destination.write_bytes(subprocess.check_output(["git", "show", f"{args.head}:{filename}"], cwd=repo))
                run(command + ["--no-run"], trees[name], f"build-{name}.log")
            if cases:
                for name, tree in trees.items():
                    run(command + ["--", *selection, "--test"], tree, f"check-{name}.log")
            rounds = []
            for number, order in enumerate((("base", "head"), ("head", "base")), start=1):
                values = {}
                for name in order:
                    label = f"audit-{name}-{number}"
                    run(command + ["--", *sampling, "--save-baseline", label], trees[name], f"{label}.log")
                    values[name] = read_medians(trees[name] / "target/criterion", label, output / "criterion")
                    if cases and values[name].keys() != cases:
                        raise ValueError(f"{label} unexpected workload set: {sorted(values[name].keys() ^ cases)}")
                if values["base"].keys() != values["head"].keys():
                    raise ValueError("base and head measured different workloads")
                rounds.append({case: {"before_ns": before, "after_ns": values["head"][case],
                    "delta_percent": 100 * (values["head"][case] / before - 1)}
                    for case, before in values["base"].items()})
            if rounds[0].keys() != rounds[1].keys():
                raise ValueError("repeat measured different workloads")
            (output / "measurements.json").write_text(json.dumps({**metadata, "rounds": rounds}, indent=2) + "\n")
            report = [f"# {args.suite} · {len(rounds[0])} paired workloads", "",
                      "Negative changes in the Criterion median indicate faster execution. "
                      "Raw estimates and logs accompany this report.", ""]
            for heading, names in metadata.get("selections", {"": sorted(rounds[0])}).items():
                if heading:
                    report.extend([f"## {heading} ({len(names)})", ""])
                report.extend(["| Workload | First pass | Repeat |", "| --- | ---: | ---: |"])
                for case in names:
                    changes = [r[case]["delta_percent"] for r in rounds]
                    report.append(f"| {case} | {changes[0]:+.2f}% | {changes[1]:+.2f}% |")
                report.append("")
            (output / "report.md").write_text("\n".join(report) + "\n")
        finally:
            for tree in trees.values():
                if tree.exists():
                    subprocess.run(["git", "worktree", "remove", "--force", str(tree)], cwd=repo, check=False)


if __name__ == "__main__":
    main()
