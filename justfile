# ferric-rules justfile
# Run `just --list` to see all available recipes.
set quiet

# Pin PyO3 to a uv-managed Python 3.12 so builds work regardless of system Python.
export PYO3_PYTHON := `uv python find 3.12 2>/dev/null || echo python3`

default:
    @just --list

# ── Workspace-wide builds ────────────────────────────────────────────────────

# Build the entire workspace (debug)
build:
    cargo build --workspace

# Build the entire workspace (release)
build-release:
    cargo build --workspace --release

# ── Per-crate builds ─────────────────────────────────────────────────────────

# Build a single crate by name (e.g. `just build-crate ferric-rules-parser`)
build-crate crate:
    cargo build -p {{crate}}

# Build the FFI crate with unwind-capable C-boundary containment (dev)
build-ffi:
    cargo build -p ferric-rules-ffi --profile ffi-dev

# Build the FFI crate with unwind-capable C-boundary containment (release)
build-ffi-release:
    cargo build -p ferric-rules-ffi --profile ffi-release

# Compare Cargo's generated C header without modifying source files.
check-ffi-header:
    python3 scripts/ffi-header.py check

# Explicitly update canonical Rust/C and Go header copies.
generate-ffi-header:
    python3 scripts/ffi-header.py generate

# Build the CLI
build-cli:
    cargo build -p ferric-rules-cli

# Build the CLI (release)
build-cli-release:
    cargo build -p ferric-rules-cli --release

# ── Testing ──────────────────────────────────────────────────────────────────

# Run all workspace tests
test:
    cargo test --workspace

# Run tests for a single crate (e.g. `just test-crate ferric-rules-core`)
test-crate crate:
    cargo test -p {{crate}}

# Run tests matching a filter (e.g. `just test-filter rete`)
test-filter filter:
    cargo test --workspace -- {{filter}}

# Run tests for the core crate
test-core:
    cargo test -p ferric-rules-core

# Run tests for the parser crate
test-parser:
    cargo test -p ferric-rules-parser

# Run tests for the runtime crate
test-runtime:
    cargo test -p ferric-rules-runtime

# Run tests for the FFI crate
test-ffi:
    cargo test -p ferric-rules-ffi

# Build the FFI staticlib and run the C ABI regression harnesses as real C
# subprocesses under ASan/UBSan (when the compiler supports them)
ffi-c-harness:
    ./scripts/ffi-c-harness.sh

# Exercise generated panic wrappers in debug and release FFI subprocesses
ffi-panic-harness:
    ./scripts/ffi-panic-harness.sh

# Run the mixed Rust/C pthread diagnostic harness under ThreadSanitizer
# (x86_64 Linux; uses a pinned nightly to instrument Rust and std)
ffi-tsan-harness:
    ./scripts/ffi-tsan-harness.sh

# Build the Rust static library and Go cgo binding with AddressSanitizer, then
# run the real-handle post-Close lifecycle regression (Linux amd64/arm64)
ffi-go-asan-harness:
    ./scripts/ffi-go-asan-harness.sh

# Run tests for the facade crate
test-ferric:
    cargo test -p ferric-rules

# Run tests for the CLI crate
test-cli:
    cargo test -p ferric-rules-cli

# ── Linting & formatting ────────────────────────────────────────────────────

# Check formatting (no changes)
fmt-check:
    cargo fmt --all --check

# Apply formatting fixes
fmt:
    cargo fmt --all

# Run clippy with warnings denied
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Run cargo check
cargo-check:
    cargo check --workspace

# ── Python tooling ───────────────────────────────────────────────────────────

# Helper to run ferric-tools commands
_uv *args:
    cd tools/ferric-tools && uv run {{args}}

# Check Python formatting
py-fmt-check:
    cd tools/ferric-tools && uv run ruff format --check src/ tests/

# Apply Python formatting
py-fmt:
    cd tools/ferric-tools && uv run ruff format src/ tests/

# Run Python linter
py-lint:
    cd tools/ferric-tools && uv run ruff check src/ tests/

# Run Python linter with auto-fix
py-lint-fix:
    cd tools/ferric-tools && uv run ruff check --fix src/ tests/

# Run Python tests (tools)
py-test:
    cd tools/ferric-tools && uv run pytest

# Build and test Python bindings
py-bindings-test:
    cd crates/ferric-rules-python && uv run maturin develop --locked --quiet && .venv/bin/python -m pytest tests/

# Build a host wheel and an sdist and exercise each from a fresh external Python environment
python-consumer-smoke:
    scripts/python-consumer-smoke.sh

# Run one language-neutral semantic corpus through Rust, C, Go, Node, and Python, plus Swift on macOS.
bindings-conformance:
    just build-go-ffi
    just build-napi
    just ts-build
    cd packages/ferric && npm run test:bindings-conformance:types
    cd crates/ferric-rules-python && uv run maturin develop --locked --quiet
    ./scripts/build-bindings-conformance-c.sh
    if [ "$(uname -s)" = Darwin ]; then ./scripts/build-swift.sh --macos-only && ./scripts/build-bindings-conformance-swift.sh; fi
    uv run --project tools/ferric-tools ferric-bindings-conformance

# ── Composite checks ────────────────────────────────────────────────────────

# Full check (no auto-fix): formatting, clippy, tests, cargo check, rustdoc, examples, Python, Go/TS lint, license notices
check: fmt-check clippy test cargo-check doc check-examples check-examples-sync py-fmt-check py-lint py-test py-bindings-test go-lint ts-lint license-notices-check

# Alias for `check`
preflight: check

# PR preflight: like `check`, but auto-fixes formatting/lint and regenerates license notices; also checks the FFI header
preflight-pr: fmt clippy test cargo-check doc check-examples check-examples-sync py-fmt py-lint-fix py-test py-bindings-test go-lint ts-lint license-notices check-ffi-header

# ── User-guide examples ─────────────────────────────────────────────────────

# Build every example under examples/users-guide/.
build-examples:
    #!/usr/bin/env bash
    set -euo pipefail
    for dir in examples/users-guide/*/; do
        [[ -f "$dir/Cargo.toml" ]] || continue
        pkg=$(awk -F '"' '/^name *=/ { print $2; exit }' "$dir/Cargo.toml")
        cargo build -p "$pkg"
    done

# Build and run every example under examples/users-guide/.
check-examples:
    #!/usr/bin/env bash
    set -euo pipefail
    for dir in examples/users-guide/*/; do
        [[ -f "$dir/Cargo.toml" ]] || continue
        pkg=$(awk -F '"' '/^name *=/ { print $2; exit }' "$dir/Cargo.toml")
        printf "running %s ... " "$pkg"
        if cargo run --quiet -p "$pkg" >/dev/null; then
            echo OK
        else
            echo FAIL
            exit 1
        fi
    done

# Verify the code published in docs/users-guide.md and on the site matches the example projects.
check-examples-sync:
    cargo run --quiet -p users-guide-sync -- check

# ── Formal verification ─────────────────────────────────────────────────────
# See docs/verification.md. Install the pinned tools with
# `scripts/install-verification-tools.sh`.

# Run every Kani harness and every Verus proof
verify: verify-kani verify-verus

# Run the Kani bounded model-checking harnesses one at a time (all crates, one crate, or a filter)
verify-kani crate="" filter="":
    scripts/verify-kani.sh '{{crate}}' '{{filter}}'

# Run one Kani harness by its full path (e.g. `just verify-kani-harness ferric-rules-core ordered_set::kani_refinement::promotion_refines_spec`)
verify-kani-harness crate harness:
    scripts/verify-kani.sh '{{crate}}' '{{harness}}'

# Check the Verus proofs under verification/verus/
verify-verus:
    #!/usr/bin/env bash
    set -euo pipefail
    verus="${VERUS:-$(command -v verus || echo "$HOME/.verus/verus-x86-linux/verus")}"
    status=0
    for proof in verification/verus/*.rs; do
        echo "── $proof"
        "$verus" --crate-type=lib "$proof" || status=1
    done
    exit "$status"

# ── Tracing / profiling ────────────────────────────────────────────────────

# Check that tracing feature compiles and passes clippy + tests
check-tracing:
    cargo check --workspace --features tracing --locked
    cargo clippy --workspace --all-targets --features tracing --locked -- -D warnings
    cargo test --workspace --features tracing --locked

# ── Benchmarks ───────────────────────────────────────────────────────────────

# Run all Criterion benchmarks
bench:
    cargo bench -p ferric-rules

# Run the engine benchmark suite
bench-engine:
    cargo bench -p ferric-rules --bench engine_bench

# Run the waltz benchmark suite
bench-waltz:
    cargo bench -p ferric-rules --bench waltz_bench

# Run the CBOR snapshot serialize/deserialize benchmarks
bench-serde:
    cargo bench -p ferric-rules --features serde --bench serialization_bench

# Run the manners benchmark suite
bench-manners:
    cargo bench -p ferric-rules --bench manners_bench

# Run the join benchmark suite
bench-join:
    cargo bench -p ferric-rules --bench join_bench

# Run the churn benchmark suite
bench-churn:
    cargo bench -p ferric-rules --bench churn_bench

# Run the negation benchmark suite
bench-negation:
    cargo bench -p ferric-rules --bench negation_bench

# Run benchmark threshold evaluation
bench-thresholds:
    ./scripts/bench-thresholds.sh

# Run comparative benchmarks (ferric vs. CLIPS)
bench-compare *args:
    ./scripts/bench-compare.sh {{args}}

# Run scaling regression checks (catches accidentally-quadratic behavior)
scaling-check:
    cargo test -p ferric-rules --test scaling_tests --release --locked -- --ignored --nocapture --test-threads=1

# ── Compatibility assessment ─────────────────────────────────────────────────

# Scan test files and produce a compatibility manifest
compat-scan *args:
    just _uv ferric-compat-scan {{args}}

# Run compatibility tests against ferric and CLIPS
compat-run *args:
    just _uv ferric-compat-run {{args}}

# Generate compatibility report from manifest
compat-report *args:
    just _uv ferric-compat-report {{args}}

# Compare two compat manifests
compat-diff *args:
    just _uv ferric-compat-diff {{args}}

# Granular CLIPS corpus: conformance plus active known-gap characterizations
compat-corpus *args:
    cargo test -p ferric-rules --test compat_corpus {{args}}

# Verify corpus goldens with the local CLIPS 6.30 Docker image (no fallback)
compat-corpus-reference *args:
    just _uv python -m ferric_tools.compat.corpus {{args}}

# Capture one revision and verify the full Ferric and pinned-reference corpus
compat-corpus-evidence output:
    #!/usr/bin/env bash
    set -euo pipefail
    corpus_output={{quote(output)}}
    corpus_revision="$(git rev-parse HEAD)"
    corpus_run_id="local-$(python3 -c 'import uuid; print(uuid.uuid4().hex)')"
    scripts/corpus-evidence.sh capture "$corpus_output" "$corpus_revision" "$corpus_run_id"
    scripts/corpus-evidence.sh verify "$corpus_output" "$corpus_revision" "$corpus_run_id"

# Enforce the exact pinned-CLIPS result policy for the semantic matrix
compat-semantic-gate *args:
    just _uv ferric-compat-semantic-gate {{args}}

# Enforce the complete blocking compatibility CI policy
compat-ci-gate *args:
    just _uv ferric-compat-ci-gate {{args}}

# Test the native observer against the already-built pinned CLIPS image
compat-observer-test:
    FERRIC_CLIPS_REFERENCE_TESTS=1 just _uv pytest tests/test_clips_reference_integration.py -q

# Rebuild and execute the complete pinned-CLIPS semantic differential lane
compat-semantic-lane:
    docker build -t ferric-rules/clips-reference:latest docker/clips-reference/
    just compat-observer-test
    just build-cli-release
    just compat-scan
    just compat-run --all --source ferric-semantic
    just compat-semantic-gate

# Full blocking compatibility assessment with generated-harness verification
assess-compatibility:
    just build-cli-release
    docker build -t ferric-rules/clips-reference:latest docker/clips-reference/
    just compat-corpus-evidence "$PWD/.ferric-compat/corpus-evidence"
    just compat-observer-test
    just compat-scan
    just harness-gen --output-dir "$PWD/.ferric-compat/assessment-harnesses"
    just harness-gen --output-dir "$PWD/.ferric-compat/assessment-harnesses" --check
    assessment_sha="$(git rev-parse HEAD)"; just compat-run --all --require-selected --candidate-sha "$assessment_sha"
    assessment_sha="$(git rev-parse HEAD)"; just compat-ci-gate --expected-commit-sha "$assessment_sha"
    just compat-report --corpus-summary "$PWD/.ferric-compat/corpus-evidence/summary.json"

# ── Bat processing ───────────────────────────────────────────────────────────

# Analyze .bat files from the test suite
bat-analyze *args:
    just _uv ferric-bat-analyze {{args}}

# Extract standalone .clp segments from .bat analysis
bat-extract *args:
    just _uv ferric-bat-extract {{args}}

# Convert benchmark .bat files into self-contained .clp files
bat-convert *args:
    just _uv ferric-bat-convert {{args}}

# Generate harness files for library-only .clp files
harness-gen *args:
    just _uv ferric-harness-gen {{args}}

# Run segment check against extracted segments (relative paths start at the repository root)
segment-check *args:
    cargo build -p ferric-rules-cli
    just _uv ferric-segment-check {{args}}

# ── Performance assessment ─────────────────────────────────────────────────

# Collect Criterion benchmark results into a performance manifest
perf-collect *args:
    just _uv ferric-perf-collect {{args}}

# Generate performance report from manifest
perf-report *args:
    just _uv ferric-perf-report {{args}}

# Compare two performance manifests
perf-diff *args:
    just _uv ferric-perf-diff {{args}}

# Full performance assessment: collect (with CLIPS reference) and report
assess-performance: clips-build
    just _uv ferric-perf-collect --clips-reference
    just _uv ferric-perf-report

# ── CLIPS reference ─────────────────────────────────────────────────────────

# Build the CLIPS Docker reference image
clips-build *args:
    ./scripts/clips-reference.sh build {{args}}

# Run a .clp file through the CLIPS Docker reference
clips-run *args:
    ./scripts/clips-reference.sh run {{args}}

# ── Documentation ────────────────────────────────────────────────────────────

# Build rustdoc for the workspace; its warnings are errors
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# Build and open rustdoc in a browser
doc-open:
    cargo doc --workspace --no-deps --open

# ── Licensing ────────────────────────────────────────────────────────────────

# Scan all locked dependency surfaces and check Rust licenses/notices.
dependency-policy:
    ./scripts/dependency-check.sh

# Move every lockfile to the newest versions its constraints allow
update-dependencies:
    ./scripts/update-dependencies.sh

# Regenerate Rust third-party license notices from the locked Cargo graph
license-notices:
    ./scripts/license-notices.sh generate

# Check that Rust third-party license notices are current
license-notices-check:
    ./scripts/license-notices.sh check

# ── Go bindings ─────────────────────────────────────────────────────────────

# Build the Rust static library for Go bindings (includes serde for serialization)
build-go-ffi:
    cargo build -p ferric-rules-ffi --release --features serde
    cp target/release/libferric_rules_ffi.a bindings/go/internal/ffi/lib/
    cp crates/ferric-rules-ffi/ferric.h bindings/go/internal/ffi/lib/

# Run Go binding tests
test-go:
    cd bindings/go && go test -v ./...

# Run Go binding tests with race detector
test-go-race:
    cd bindings/go && go test -race -v ./...

# Run Go binding tests repeatedly under -race to surface intermittent lifecycle races (default: 10 iterations)
test-go-stress count="10":
    cd bindings/go && go test -race -count={{count}} -v ./...

# Version of golangci-lint to install when not already present.
# v2.12.x is the first line that runs under the Go 1.26 toolchain; v2.8.0
# panics when loading 1.26 export data (CI itself runs Go 1.25, so it was
# unaffected, but local 1.26 developers hit the crash on auto-install).
golangci_lint_version := "v2.12.2"

# Run CI's exact golangci-lint version (install to ./bin/ if needed).
run-golang-ci:
    #!/usr/bin/env bash
    set -euo pipefail

    required="{{golangci_lint_version}}"
    lint=""
    for candidate in "$(command -v golangci-lint || true)" "$PWD/bin/golangci-lint"; do
        if [[ -x "$candidate" ]]; then
            case "$("$candidate" --version)" in
                "golangci-lint has version ${required#v} "*)
                    lint="$(cd "$(dirname "$candidate")" && pwd)/$(basename "$candidate")"
                    break ;;
            esac
        fi
    done
    if [[ -z "$lint" ]]; then
        echo "Installing CI's golangci-lint $required to ./bin/ ..." >&2
        curl -sSfL "https://raw.githubusercontent.com/golangci/golangci-lint/$required/install.sh" \
            | sh -s -- -b ./bin "$required"
        lint="$PWD/bin/golangci-lint"
    fi

    cd bindings/go
    # Match setup-go's go-version-file in CI: an older linter cannot parse a
    # newer host Go standard library, even when this module's source is valid.
    go_version="$(awk '$1 == "go" { print $2; exit }' go.mod)"
    GOTOOLCHAIN="go$go_version" "$lint" run

# Run Go lint checks for bindings.
go-lint: build-go-ffi
    just run-golang-ci

# Full Go build pipeline: build Rust static lib, then run Go tests
go-full: build-go-ffi test-go-race

# ── Node.js bindings ───────────────────────────────────────────────────────

# Build the napi-rs native addon for Node.js bindings
build-napi:
    cd crates/ferric-rules-napi && npm ci && npm run build

# Install TypeScript package dependencies
ts-install:
    cd packages/ferric && npm ci --omit=optional

# Build the TypeScript package
ts-build: ts-install
    cd packages/ferric && npm run build

# Lint TypeScript (type-check only)
ts-lint: ts-install
    cd packages/ferric && npm run lint

# Run Node.js binding tests
test-napi: build-napi ts-build
    cd packages/ferric && npm test

# Full Node.js build pipeline: build native addon, then build and test TS
napi-full: build-napi ts-build test-napi

# Pack the host Node binding and exercise it in a clean consumer
node-package-smoke: build-napi ts-install
    cd packages/ferric && npm run test:artifact

# ── Cleanup ──────────────────────────────────────────────────────────────────

# Remove build artifacts
clean:
    cargo clean

# ── Issue tracking ────────────────────────────────────────────────────────────

# Find the next unblocked issue matching comma-separated labels (e.g. `just find-next-matching-issue golang-binding,remediation`)
find-next-matching-issue labels:
    ./scripts/find-next-matching-issue.sh {{labels}}

# List open GitHub issues matching comma-separated labels as a markdown table (e.g. `just list-open-issues golang-binding,remediation`)
list-open-issues labels:
    ./scripts/list-open-issues.sh {{labels}}
