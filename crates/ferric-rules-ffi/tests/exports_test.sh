#!/usr/bin/env bash
# Checks that each ARCHIVE defines every function that the header declares.
# Usage: exports_test.sh NM HEADER ARCHIVE...
set -euo pipefail

nm="$1" header="$2"
shift 2
expected="$(sed -nE 's/.*[ *](ferric_[a-z0-9_]+)\(.*/\1/p' "$header" | sort -u)"
if [[ $(wc -l <<<"$expected") -ne 74 ]]; then
    echo "expected 74 functions in $header" >&2
    exit 1
fi
(($# > 0)) || { echo "no archive given" >&2; exit 1; }
for archive in "$@"; do
    symbols="$("$nm" -g --defined-only "$archive")"
    # Mach-O symbols start with an underscore.
    defined="$(awk '{ sub(/^_/, "", $NF); print $NF }' <<<"$symbols" | sort -u)"
    missing="$(comm -23 <(echo "$expected") <(echo "$defined"))"
    if [[ -n $missing ]]; then
        printf '%s does not define:\n%s\n' "$archive" "$missing" >&2
        exit 1
    fi
done
