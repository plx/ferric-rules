#!/usr/bin/env bash
# Runs every program that go_command_link.sh built, in its package's directory.
set -euo pipefail

programs="$PWD/{programs}"
status=0 count=0
while IFS= read -r program; do
    count=$((count + 1))
    package="$(dirname "${program#"$programs"}")"
    echo "==> {module}$package"
    (cd "{module}/$package" && "$program" -test.v) || status=1
done < <(find -L "$programs" -name package.test | sort)
if ((count == 0)); then
    echo "no package has tests" >&2
    status=1
fi
exit "$status"
