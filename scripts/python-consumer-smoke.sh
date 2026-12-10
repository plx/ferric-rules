#!/usr/bin/env bash
# Build one host wheel and one sdist, and use each from a fresh environment
# outside the checkout.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
package="$root/crates/ferric-rules-python"
if [[ $# -gt 1 ]]; then
    echo "usage: scripts/python-consumer-smoke.sh [python-interpreter]" >&2
    exit 1
fi
# Leave the binding's development environment alone: find, never sync.
candidate="${1:-$(uv python find --project "$package")}"
python_path="$("$candidate" -c 'import sys; print(sys.executable)')"
smoke_dir="$(mktemp -d "${TMPDIR:-/tmp}/ferric-python-consumer.XXXXXX")"
trap 'rm -rf "$smoke_dir"' EXIT
# A caller's TMPDIR must not turn this into an in-checkout import test.
"$python_path" -c '
from pathlib import Path
import sys
root, temporary = (Path(value).resolve() for value in sys.argv[1:])
if root == temporary or root in temporary.parents:
    raise SystemExit("python-consumer-smoke: TMPDIR must be outside the checkout")
' "$root" "$smoke_dir"
# The locked maturin comes from a throwaway environment, not the project .venv.
build_env="$smoke_dir/build-env"
UV_PROJECT_ENVIRONMENT="$build_env" uv sync --project "$package" \
    --locked --no-install-project --python "$python_path" --quiet
shopt -s nullglob

# Print the only file in a directory whose name matches a glob, or fail.
only_artifact() {
    local description="$1" directory="$2" name_glob="$3"
    # shellcheck disable=SC2206 # name_glob is meant to expand.
    local matches=("$directory"/$name_glob)
    if [[ ${#matches[@]} -ne 1 ]]; then
        echo "python-consumer-smoke: expected one $description, found ${#matches[@]}" >&2
        return 1
    fi
    printf '%s\n' "${matches[0]}"
}

# Print the only wheel in a directory, failing unless it is a cp312-abi3 wheel.
only_abi3_wheel() {
    local wheel
    wheel="$(only_artifact "host wheel" "$1" '*.whl')" || return 1
    if [[ "${wheel##*/}" != *-cp312-abi3-*.whl ]]; then
        echo "python-consumer-smoke: expected a cp312-abi3 host wheel, got ${wheel##*/}" >&2
        return 1
    fi
    printf '%s\n' "$wheel"
}

# Install one wheel into a fresh virtual environment and exercise it.
consume_wheel() {
    local label="$1" wheel="$2"
    local venv="$smoke_dir/venv-$label"
    uv venv --python "$python_path" "$venv"
    uv pip install --python "$venv/bin/python" --no-index "$wheel"
    (cd "$smoke_dir" && "$venv/bin/python" -I - "$label") <<'PY'
from pathlib import Path
import sys

import ferric

label = sys.argv[1]
assert sys.prefix != sys.base_prefix, "consumer must use its fresh virtual environment"
module = Path(ferric.__file__).resolve()
assert Path(sys.prefix).resolve() in module.parents, f"import escaped the consumer: {module}"
assert not hasattr(ferric, "engine_instance_count"), "wheel must not enable testing features"

source = """
(deffacts startup (ready))
(defrule complete ?f <- (ready) =>
  (retract ?f)
  (assert (packaged-result 42))
  (printout t "packaged:42" crlf))
"""


def consume(engine):
    result = engine.run()
    assert result.rules_fired == 1
    facts = engine.find_facts("packaged-result")
    assert len(facts) == 1 and facts[0].fields == [42]
    assert engine.get_output("t") == "packaged:42\n"
    assert engine.run().rules_fired == 0


with ferric.Engine.from_source(source) as engine:
    engine.reset()
    checkpoint = engine.serialize()
    consume(engine)
with ferric.Engine.from_snapshot(checkpoint) as restored:
    consume(restored)

print(f"Python {label} consumer: isolated import, rule execution, facts, output and snapshot resume passed")
PY
}

"$build_env/bin/maturin" build \
    --manifest-path "$package/Cargo.toml" --release --locked \
    --interpreter "$python_path" --out "$smoke_dir/wheels"
wheel="$(only_abi3_wheel "$smoke_dir/wheels")"
consume_wheel host-wheel "$wheel"

# Build a wheel from the sdist alone through its PEP 517 backend, using the
# locked maturin rather than an isolated build environment.
"$build_env/bin/maturin" sdist \
    --manifest-path "$package/Cargo.toml" --out "$smoke_dir/sdist"
sdist="$(only_artifact sdist "$smoke_dir/sdist" '*.tar.gz')"
(cd "$smoke_dir" && uv build --no-config --wheel --no-build-isolation \
    --python "$build_env/bin/python" --out-dir "$smoke_dir/sdist-wheels" "$sdist")
wheel="$(only_abi3_wheel "$smoke_dir/sdist-wheels")"
consume_wheel sdist "$wheel"
