#!/usr/bin/env bash
# Checks that a sanitizer is awake: PROGRAM must die with REPORT.
# Usage: canary_test.sh PROGRAM REPORT
set -euo pipefail

if output="$("$1" 2>&1)"; then
    echo "$output"
    echo "expected a report: $2" >&2
    exit 1
fi
if [[ $output != *"$2"* ]]; then
    echo "$output"
    echo "failed without the expected report: $2" >&2
    exit 1
fi
