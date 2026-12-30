"""Install one ferric wheel into a fresh environment and use it from there.

usage: consumer_test.py DIRECTORY
"""

import os
import subprocess
import sys
import tempfile
import venv
from pathlib import Path

PROGRAM = r'''
from pathlib import Path
import sys

import ferric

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

print(f"Python {sys.version.split()[0]}: import, run, facts, output and snapshot resume passed")
'''


def main() -> None:
    (wheel,) = Path(sys.argv[1]).resolve().glob("*.whl")
    if "-cp312-abi3-" not in wheel.name or wheel.suffix != ".whl":
        raise SystemExit(f"expected a cp312-abi3 wheel, got {wheel.name}")
    # The consumer must see nothing of this process's import path.
    clean = {k: v for k, v in os.environ.items() if not k.startswith(("PYTHON", "PIP_"))}
    with tempfile.TemporaryDirectory(dir=os.environ.get("TEST_TMPDIR")) as directory:
        environment = Path(directory) / "venv"
        venv.EnvBuilder(with_pip=True).create(environment)
        python = str(environment / "bin" / "python")

        def run(*arguments: str) -> None:
            subprocess.run([python, "-I", *arguments], cwd=directory, env=clean, check=True)

        run("-m", "pip", "install", "--no-index", "--no-cache-dir", str(wheel))
        run("-c", PROGRAM)


main()
