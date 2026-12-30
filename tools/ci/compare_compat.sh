#!/usr/bin/env bash
# Compare the compatibility evidence of HEAD with that of a base commit.
#
#     tools/ci/compare_compat.sh BASE_COMMIT OUTPUT_DIR
#
# Fails when HEAD lost a compatible outcome that the base has, or when the base
# has no complete evidence; together with //tests/compat:gate_test, that is the
# blocking compatibility check. Writes
#
#     OUTPUT_DIR/base, OUTPUT_DIR/head   the evidence of each commit
#     OUTPUT_DIR/report                  the reports; compat-diff-report.md is
#                                        the one for the pull request
#
# and prints `changed=true` or `changed=false`: whether there is anything to
# report. A complete OUTPUT_DIR/base is reused, so that CI can restore what
# main's run stored there. Otherwise the base is checked out for a while and
# assessed with its own tools, normally from main's cache.
set -euo pipefail

# A function, because checking out the base replaces this file while it runs.
main() {
    if [[ $# -ne 2 ]]; then
        echo "usage: tools/ci/compare_compat.sh BASE_COMMIT OUTPUT_DIR" >&2
        exit 2
    fi
    local base output head gate
    mkdir -p "$2"
    output="$(cd "$2" && pwd)"
    cd "$(dirname "${BASH_SOURCE[0]}")/../.."
    base="$(git rev-parse --verify "$1^{commit}")"

    bazel run //tests/compat:bind -- "$output/head" >&2

    # Commits from before the gate was a Bazel test have no evidence to compare.
    # Unlike `git cat-file`, this fails when git cannot read the commit's tree.
    gate="$(git ls-tree --name-only "$base" -- tests/compat/BUILD.bazel)"
    if [[ -z "$gate" ]]; then
        mkdir -p "$output/report"
        printf '## CLIPS Compatibility Comparison\n\n%s\n' \
            "No comparison: the base commit ${base:0:10} predates //tests/compat." \
            > "$output/report/compat-diff-report.md"
        echo "changed=true"
        return
    fi

    # The last file that `bind` writes.
    if [[ ! -f "$output/base/corpus.json" ]]; then
        head="$(git symbolic-ref --quiet --short HEAD || git rev-parse HEAD)"
        # shellcheck disable=SC2064 # `head` is local, and gone when the trap runs.
        trap "git checkout --quiet '$head'" EXIT
        git checkout --quiet --detach "$base"
        bazel run //tests/compat:bind -- "$output/base" >&2
        git checkout --quiet "$head"
        trap - EXIT
    fi

    bazel run //tools/ferric-tools:compat-evidence -- compare \
        --base "$output/base" --base-sha "$base" --head "$output/head" \
        --output "$output/report" ${GITHUB_REPOSITORY:+--repo "$GITHUB_REPOSITORY"}
}

main "$@"
