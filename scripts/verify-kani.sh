#!/usr/bin/env bash
# Run Kani harnesses one at a time, each with the flags its proof file needs.
#
# Usage:
#   scripts/verify-kani.sh                     # every harness in every crate
#   scripts/verify-kani.sh <crate>             # every harness in one crate
#   scripts/verify-kani.sh <crate> <filter>    # harnesses whose path contains <filter>,
#                                              # or only the harness named exactly <filter>
#   scripts/verify-kani.sh --list [<crate> [<filter>]]
#                                              # print harnesses and their flags
#
# Environment:
#   KANI_MEMORY_LIMIT_KB  address-space limit per harness (default 7000000)
#   KANI_TIMEOUT          seconds per harness (default 1800)
#
# Harnesses run one at a time because the heaviest need about 7 GB. Each build
# configuration gets its own target directory under target/kani-verify/, so
# switching between them never rebuilds. Listing a configuration's harnesses
# uses a separate directory (list-<build>), because every single-harness run
# leaves a metadata file naming only that harness next to the full one.
# Per-harness logs go to target/kani-verify/logs/. The exit status is non-zero
# if any harness does not report VERIFICATION SUCCESSFUL or leaves a
# `kani::cover!` unsatisfied.
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
cd "$root"

memory_kb="${KANI_MEMORY_LIMIT_KB:-7000000}"
timeout_s="${KANI_TIMEOUT:-1800}"
work="$root/target/kani-verify"

# Build configurations: "<crate>|<RUSTFLAGS>|<cargo kani build flags>".
# The flags come from each proof file's header.
declare -A builds=(
    [core]="ferric-rules-core||"
    [parser]="ferric-rules-parser||-Z stubbing"
    [runtime]="ferric-rules-runtime|--cfg kani_stubbing|-Z stubbing --features serde"
    [ffi]="ferric-rules-ffi||-Z stubbing --features serde"
    [ffi-c]="ferric-rules-ffi||-Z stubbing -Z c-ffi -Z unstable-options --features serde"
)
declare -A builds_of_crate=(
    [ferric-rules-core]="core"
    [ferric-rules-parser]="parser"
    [ferric-rules-runtime]="runtime"
    [ferric-rules-ffi]="ffi ffi-c"
)
crates=(ferric-rules-core ferric-rules-parser ferric-rules-runtime ferric-rules-ffi)

# Which build a harness runs in, plus verification-only flags:
# "<build>|<cargo kani flags>|<cbmc args>".
profile_for() {
    local crate="$1" harness="$2"
    case "$crate:$harness" in
    ferric-rules-core:*) echo "core||" ;;
    ferric-rules-parser:*) echo "parser||" ;;
    ferric-rules-runtime:evaluator::*)
        # CBMC's arithmetic checks also flag NaN and infinite float results,
        # which Rust defines. Rust's own overflow and division panics are
        # assertions in the compiled code and stay checked.
        echo "runtime|--no-overflow-checks|" ;;
    ferric-rules-runtime:*) echo "runtime||" ;;
    ferric-rules-ffi:types::*)
        echo "ffi-c||--memory-leak-check --max-field-sensitivity-array-size 2048" ;;
    ferric-rules-ffi:engine::kani_proofs::engine_c_str_to_str*) echo "ffi-c||" ;;
    ferric-rules-ffi:*) echo "ffi||" ;;
    *) echo "unknown crate: $crate" >&2; return 1 ;;
    esac
}

# Run a command with RUSTFLAGS set to $1, or unset when $1 is empty (an empty
# RUSTFLAGS reaches the Kani compiler as an empty file-name argument).
# Kani reports covers in a summary such as "** 1 of 2 cover properties satisfied
# (1 unreachable)" but verifies the harness whatever they say. The proofs'
# non-vacuity rule needs every cover satisfied, except in a `should_panic`
# harness, whose one cover placed after the panicking call must be unreachable
# (showing the call never returns) while every other cover is satisfied.
covers_satisfied() {
    local line satisfied total unreachable=0
    line="$(grep -E '^ *\*\* [0-9]+ of [0-9]+ cover properties satisfied' "$1" | tail -1)" || return 0
    [[ -z "$line" ]] && return 0
    [[ "$line" =~ \*\*\ ([0-9]+)\ of\ ([0-9]+)\  ]] || return 1
    satisfied=${BASH_REMATCH[1]}
    total=${BASH_REMATCH[2]}
    if [[ "$line" =~ \(([0-9]+)\ unreachable\) ]]; then
        unreachable=${BASH_REMATCH[1]}
    fi
    if grep -q '^VERIFICATION:- SUCCESSFUL (encountered one or more panics as expected)' "$1"; then
        ((satisfied + unreachable == total && unreachable <= 1))
    else
        ((satisfied == total))
    fi
}

with_rustflags() {
    local rustflags="$1"
    shift
    if [[ -n "$rustflags" ]]; then
        RUSTFLAGS="$rustflags" "$@"
    else
        env -u RUSTFLAGS "$@"
    fi
}

# Compile one build configuration and print the harnesses it contains.
harnesses_of_build() {
    local build="$1" crate rustflags flags dir log metadata
    IFS='|' read -r crate rustflags flags <<<"${builds[$build]}"
    dir="$work/list-$build"
    log="$work/logs/$build.codegen.log"
    mkdir -p "$(dirname "$log")"
    # shellcheck disable=SC2086 # flags are deliberately word-split
    if ! with_rustflags "$rustflags" cargo kani -p "$crate" --target-dir "$dir" $flags --only-codegen >"$log" 2>&1; then
        echo "codegen failed for $build; see $log" >&2
        return 1
    fi
    metadata="$(find "$dir" -name "${crate//-/_}*.kani-metadata.json" -printf '%T@ %p\n' | sort -n | tail -1 | cut -d' ' -f2-)"
    python3 - "$metadata" <<'PY'
import json, sys
for harness in json.load(open(sys.argv[1]))["proof_harnesses"]:
    print(harness["pretty_name"])
PY
}

list_only=false
if [[ "${1:-}" == "--list" ]]; then
    list_only=true
    shift
fi
if [[ -n "${1:-}" ]]; then
    crates=("$1")
fi
filter="${2:-}"

passed=0
failed=()
for crate in "${crates[@]}"; do
    [[ -n "${builds_of_crate[$crate]:-}" ]] || { echo "unknown crate: $crate" >&2; exit 2; }
    for build in ${builds_of_crate[$crate]}; do
        IFS='|' read -r _ rustflags build_flags <<<"${builds[$build]}"
        # Discover in this shell, not a process substitution, so a codegen
        # failure counts as a failed run instead of an empty harness list.
        listing="$work/list-$build.harnesses"
        mkdir -p "$work"
        if ! harnesses_of_build "$build" >"$listing"; then
            failed+=("$crate $build (harness discovery)")
            continue
        fi
        mapfile -t harnesses < <(sort "$listing")
        # A filter that names a harness exactly selects only that harness.
        exact=false
        for harness in "${harnesses[@]}"; do
            [[ "$harness" == "$filter" ]] && exact=true
        done
        for harness in "${harnesses[@]}"; do
            if $exact; then
                [[ "$harness" == "$filter" ]] || continue
            else
                [[ -z "$filter" || "$harness" == *"$filter"* ]] || continue
            fi
            IFS='|' read -r wanted run_flags cbmc_args <<<"$(profile_for "$crate" "$harness")"
            [[ "$wanted" == "$build" ]] || continue
            if $list_only; then
                printf '%s %s  [%s %s] [%s]\n' "$crate" "$harness" "$build_flags" "$run_flags" "$cbmc_args"
                continue
            fi
            log="$work/logs/$crate/$harness.log"
            mkdir -p "$(dirname "$log")"
            # shellcheck disable=SC2206 # flags are deliberately word-split
            cmd=(cargo kani -p "$crate" --target-dir "$work/$build" $build_flags $run_flags
                --harness "$harness" --exact)
            if [[ -n "$cbmc_args" ]]; then
                # shellcheck disable=SC2206
                cmd+=(--cbmc-args $cbmc_args)
            fi
            start=$SECONDS
            set +e
            (
                ulimit -v "$memory_kb"
                with_rustflags "$rustflags" timeout "$timeout_s" "${cmd[@]}"
            ) >"$log" 2>&1
            set -e
            elapsed=$((SECONDS - start))
            if ! grep -q '^VERIFICATION:- SUCCESSFUL' "$log"; then
                failed+=("$crate $harness")
                printf 'FAILED %5ss  %s %s  (log: %s)\n' "$elapsed" "$crate" "$harness" "$log"
            elif ! covers_satisfied "$log"; then
                failed+=("$crate $harness (unsatisfied cover)")
                printf 'COVER  %5ss  %s %s  (unsatisfied cover; log: %s)\n' "$elapsed" "$crate" "$harness" "$log"
            else
                passed=$((passed + 1))
                printf 'ok     %5ss  %s %s\n' "$elapsed" "$crate" "$harness"
            fi
        done
    done
done

if $list_only; then
    if ((${#failed[@]} > 0)); then
        echo "harness discovery failed:" >&2
        printf '  %s\n' "${failed[@]}" >&2
        exit 1
    fi
else
    if ((passed + ${#failed[@]} == 0)); then
        echo "no harness matched; see scripts/verify-kani.sh --list" >&2
        exit 1
    fi
    echo "Kani: $passed verified, ${#failed[@]} not verified"
    if ((${#failed[@]} > 0)); then
        printf '  %s\n' "${failed[@]}"
        exit 1
    fi
fi
