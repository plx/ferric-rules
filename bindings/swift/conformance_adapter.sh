#!/usr/bin/env bash
# Builds the Swift conformance adapter from the package next to this script and
# runs it with the given arguments.
set -euo pipefail
exec "$(dirname "$0")/swiftpm.sh" adapter "$@"
