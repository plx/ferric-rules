# How do I do X here? Most recipes are one Bazel command; read them as examples
# and use `bazel` directly for anything finer, such as one test:
#
#     bazel test //crates/ferric-rules-runtime:shared_joins --test_arg=large_field
#
# `just --list` shows everything.
set quiet
set shell := ["bash", "-cu"]
# "$@" keeps arguments such as '(reset)' whole.
set positional-arguments

default:
    @just --list --unsorted

# ── Set up ───────────────────────────────────────────────────────────────────

# Install Bazelisk, which fetches the Bazel in .bazelversion, and set up this checkout; Bazel fetches everything else
setup:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v bazel >/dev/null; then
        if command -v brew >/dev/null; then
            brew install bazelisk
        else
            case "$(uname -m)" in
                x86_64) arch=amd64 sha256=22e7d3a188699982f661cf4687137ee52d1f24fec1ec893d91a6c4d791a75de8 ;;
                aarch64) arch=arm64 sha256=8ded44b58a0d9425a4178af26cf17693feac3b87bdcfef0a2a0898fcd1afc9f2 ;;
                *) echo "No Bazelisk for $(uname -m)" >&2; exit 1 ;;
            esac
            mkdir -p "$HOME/.local/bin"
            download="$(mktemp)"
            curl -fsSL -o "$download" \
                "https://github.com/bazelbuild/bazelisk/releases/download/v1.28.1/bazelisk-linux-$arch"
            echo "$sha256  $download" | sha256sum --check --quiet
            install -m 755 "$download" "$HOME/.local/bin/bazel"
            rm "$download"
            export PATH="$HOME/.local/bin:$PATH"
            echo "Installed ~/.local/bin/bazel; make sure that ~/.local/bin is on your PATH."
        fi
    fi
    scripts/small-disk.sh
    bazel version

# Lower the limits of Bazel's caches if the disk is small, or remove them again (part of `just setup`)
small-disk:
    scripts/small-disk.sh

# ── Every day ────────────────────────────────────────────────────────────────

# Build targets (default: everything)
build *targets="//...":
    bazel build {{targets}}

# Test targets (default: everything), e.g. `just test //bindings/go/...`
test *targets="//...":
    bazel test {{targets}}

# Everything that CI checks: build, clippy, formatting, docs and tests
check:
    bazel test --config=lint //...

# Before a pull request: fix what can be fixed, then check everything
preflight-pr: fmt update-generated check

# Test only what differs from a commit, as CI does for a pull request (commit your changes first)
check-changed base="origin/main":
    #!/usr/bin/env bash
    set -euo pipefail
    scratch="$(mktemp -d)"
    trap 'rm -rf "$scratch"' EXIT
    bazel build @multitool//tools/bazel-diff
    cp -L "$(bazel cquery --output=files @multitool//tools/bazel-diff)" "$scratch/bazel-diff"
    python3 tools/ci/select_targets.py select --bazel-diff "$scratch/bazel-diff" \
        --base "$(git merge-base "{{base}}" HEAD)" --patterns "$scratch/targets"
    if [[ -s "$scratch/targets" ]]; then
        status=0
        bazel test --config=lint --skip_incompatible_explicit_targets \
            --target_pattern_file="$scratch/targets" || status=$?
        # 4: the build passed, and none of the targets is a test.
        if [[ "$status" != 4 ]]; then exit "$status"; fi
    fi

# Format Rust, Python and the site
fmt:
    find crates examples tools -name '*.rs' -not -path '*/target/*' -not -path '*/node_modules/*' -print0 | xargs -0 bazel run --run_in_cwd @rules_rust//tools/upstream_wrapper:rustfmt -- --edition 2021
    bazel run --run_in_cwd //tools/ferric-tools:ruff -- check --fix tools/ferric-tools/src tools/ferric-tools/tests
    bazel run --run_in_cwd //tools/ferric-tools:ruff -- format tools/ferric-tools/src tools/ferric-tools/tests
    bazel run //site:format

# Rewrite the checked-in files that a build generates
update-generated:
    bazel mod deps --lockfile_mode=update > /dev/null
    bazel run //crates/ferric-rules-ffi:update_header
    bazel run //tools/dependency-policy:update_license_notices

# Run the ferric program, e.g. `just ferric run rules.clp`
[no-cd]
ferric *args:
    bazel run --run_in_cwd --compilation_mode=opt //crates/ferric-rules-cli:ferric -- "$@"

# Open the Rust API documentation
doc-open:
    cargo doc --workspace --no-deps --open

# Run a program of tools/ferric-tools, e.g. `just tool compat-corpus-reference --filter stdlib`
[no-cd]
tool name *args:
    bazel run --run_in_cwd //tools/ferric-tools:{{name}} -- "${@:2}"

# ── Benchmarks ───────────────────────────────────────────────────────────────

# Run a Criterion benchmark in the release profile, e.g. `just bench join`
bench name *args:
    CRITERION_HOME="$PWD/target/criterion" bazel run --config=release //crates/ferric-rules:{{name}}_bench -- --bench "${@:2}"

# Check the absolute limits on the main workloads
bench-thresholds:
    scripts/bench-thresholds.sh

# Compare with CLIPS (`--docker` on macOS, `--quick` for a few small workloads)
bench-compare *args:
    scripts/bench-compare.sh {{args}}

# Check how core operations scale with their input
scaling-check:
    bazel test --nocache_test_results --test_output=all //crates/ferric-rules:scaling_tests

# ── CLIPS compatibility ──────────────────────────────────────────────────────

# The blocking compatibility gate
compat-gate:
    bazel test //tests/compat:gate_test

# Run a .clp file through the pinned CLIPS 6.30
[no-cd]
clips-run *args:
    bazel run --run_in_cwd //tools/ferric-tools:clips-reference -- run "$@"

# Load the CLIPS reference image into Docker
clips-image:
    bazel run //docker/clips-reference:load

# ── Native libraries for the language toolchains ─────────────────────────────

# Build and place the library that plain `go build` links
install-go-lib:
    bazel run //bindings/go/internal/ffi:install_native_lib

# Build and place bindings/swift/Artifacts, which SwiftPM and Xcode use
install-swift-libs *flags:
    bazel run --config=shipped {{flags}} //bindings/swift:stage

# ── Site ─────────────────────────────────────────────────────────────────────

# Serve the documentation site with live reload
site-dev:
    cd site && npm ci && npm run dev -- --host 127.0.0.1

# ── Proofs ───────────────────────────────────────────────────────────────────

# Check the Verus proofs
verify-verus:
    bazel test //verification/verus/...

# Run Kani harnesses: all, one crate's, or a filter. Takes hours; see docs/verification.md
verify-kani crate="" filter="":
    scripts/verify-kani.sh '{{crate}}' '{{filter}}'

# Run one Kani harness by its full path
verify-kani-harness crate harness:
    scripts/verify-kani.sh '{{crate}}' '{{harness}}'

# ── Maintenance ──────────────────────────────────────────────────────────────

# Move every lockfile to the newest versions its constraints allow
update-dependencies:
    scripts/update-dependencies.sh

# Scan the locked dependencies for new advisories
advisories:
    bazel test //tools/dependency-policy:advisories

# Find the next unblocked issue matching comma-separated labels
find-next-matching-issue labels:
    scripts/find-next-matching-issue.sh {{labels}}

# List open issues matching comma-separated labels as a markdown table
list-open-issues labels:
    scripts/list-open-issues.sh {{labels}}
