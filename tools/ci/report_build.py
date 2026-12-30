#!/usr/bin/env python3
"""Turn a Bazel build event file into a job summary and a metrics file.

    report_build.py --events bep.json [--metrics metrics.json]

Prints Markdown: what ran, what came from the cache, how long it took, and the
end of each failing log. The metrics file has the same numbers for comparing
runs; CI keeps it as an artifact.
"""

import argparse
import collections
import json
import pathlib
import urllib.parse

LOG_LINES = 60


def local_path(uri):
    return pathlib.Path(urllib.parse.unquote(urllib.parse.urlsplit(uri).path))


def tail(uri):
    try:
        text = local_path(uri).read_text(errors="replace")
    except OSError as error:
        return f"(log unavailable: {error})"
    return "\n".join(text.splitlines()[-LOG_LINES:])


def summarize(lines):
    tests, failures, failed_builds = collections.Counter(), [], []
    metrics, exit_code = {}, "INCOMPLETE"
    for line in lines:
        event = json.loads(line)
        identity = event["id"]
        if "testSummary" in event:
            summary, label = event["testSummary"], identity["testSummary"]["label"]
            passed = summary["overallStatus"] == "PASSED"
            cached = summary.get("totalNumCached", 0) >= summary.get("runCount", 1)
            tests[
                "cached" if passed and cached else "passed" if passed else "failed"
            ] += 1
            if not passed:
                logs = [entry["uri"] for entry in summary.get("failed", [])]
                failures.append((label, summary["overallStatus"], logs))
        elif "action" in event and not event["action"].get("success"):
            stderr = event["action"].get("stderr", {}).get("uri")
            label = identity["actionCompleted"].get("label", "?")
            failed_builds.append((label, event["action"].get("type", "action"), stderr))
        elif "finished" in event:
            exit_code = event["finished"]["exitCode"]["name"]
        elif "buildMetrics" in event:
            metrics = event["buildMetrics"]
    # "total" counts actions while the others count spawns, so it is not a sum.
    runners = {
        entry["name"]: int(entry["count"])
        for entry in metrics.get("actionSummary", {}).get("runnerCount", [])
        if entry["name"] not in ("total", "internal")
    }
    timing = metrics.get("timingMetrics", {})
    hits = sum(count for name, count in runners.items() if name.endswith("cache hit"))
    executed = sum(runners.values()) - hits
    return (
        {
            "exit_code": exit_code,
            "tests": {key: tests[key] for key in ("passed", "cached", "failed")},
            "actions_executed": executed,
            "actions_from_cache": hits,
            "wall_seconds": int(timing.get("wallTimeInMs", 0)) / 1000,
            "analysis_seconds": int(timing.get("analysisPhaseTimeInMs", 0)) / 1000,
            "critical_path_seconds": float(
                timing.get("criticalPathTime", "0s").removesuffix("s")
            ),
        },
        failures,
        failed_builds,
    )


def markdown(summary, failures, failed_builds):
    tests = summary["tests"]
    yield f"**Bazel:** {summary['exit_code']}"
    yield ""
    yield "| Tests run | Tests cached | Tests failed | Actions run | Actions cached | Wall | Critical path |"
    yield "| ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    yield (
        f"| {tests['passed'] + tests['failed']} | {tests['cached']} | {tests['failed']} "
        f"| {summary['actions_executed']} | {summary['actions_from_cache']} "
        f"| {summary['wall_seconds']:.0f} s | {summary['critical_path_seconds']:.0f} s |"
    )
    details = [
        (label, kind, [uri] if uri else []) for label, kind, uri in failed_builds
    ]
    for label, status, logs in details + failures:
        yield ""
        yield f"<details><summary><code>{label}</code>: {status}</summary>"
        for uri in logs[:3]:
            yield ""
            yield "~~~~text"
            yield tail(uri)
            yield "~~~~"
        yield ""
        yield "</details>"


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--events", type=pathlib.Path, required=True)
    parser.add_argument("--metrics", type=pathlib.Path)
    arguments = parser.parse_args()
    with arguments.events.open() as lines:
        summary, failures, failed_builds = summarize(lines)
    if arguments.metrics:
        arguments.metrics.write_text(json.dumps(summary, indent=2) + "\n")
    print("\n".join(markdown(summary, failures, failed_builds)))


if __name__ == "__main__":
    main()
