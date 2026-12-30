"""Check the locked Cargo graph with cargo-deny or cargo-about.

The inputs are the manifests, the lockfile and the policy files, so an edit to
Rust source does not repeat these checks. Cargo rejects a manifest whose target
files are missing; the staged workspace has empty ones in their place.
"""

from __future__ import annotations

import argparse
import difflib
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

NOTICES = "THIRD_PARTY_NOTICES.md"
TARGET_DIRS = {"bin": "src/bin", "bench": "benches", "test": "tests", "example": "examples"}


def stage(inputs: list[str], workspace: Path) -> None:
    for name in inputs:
        copy = workspace / name
        copy.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(name, copy)
        if copy.name != "Cargo.toml":
            continue
        manifest = tomllib.loads(copy.read_text(encoding="utf-8"))
        if "package" not in manifest:
            continue
        targets = [manifest.get("lib", {}).get("path", "src/lib.rs")]
        for kind, directory in TARGET_DIRS.items():
            targets += [
                target.get("path", f"{directory}/{target['name']}.rs")
                for target in manifest.get(kind, [])
            ]
        for target in targets:
            stub = copy.parent / target
            stub.parent.mkdir(parents=True, exist_ok=True)
            stub.touch()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cargo", required=True)
    parser.add_argument("--rustc", required=True)
    parser.add_argument("--tool", required=True)
    parser.add_argument("--write", action="store_true", help="Replace the notices in the checkout.")
    parser.add_argument("action", choices=["advisories", "policy", "notices"])
    parser.add_argument("inputs", nargs="+")
    args = parser.parse_args()

    tool = os.path.abspath(args.tool)
    with tempfile.TemporaryDirectory(dir=os.environ.get("TEST_TMPDIR")) as directory:
        workspace = Path(directory, "workspace")
        stage(args.inputs, workspace)
        environment = {
            **os.environ,
            "CARGO": os.path.abspath(args.cargo),
            "CARGO_HOME": str(Path(directory, "cargo-home")),
            "RUSTC": os.path.abspath(args.rustc),
            "PATH": os.pathsep.join([str(Path(args.cargo).absolute().parent), os.environ["PATH"]]),
        }

        def run(*command: str, **options) -> subprocess.CompletedProcess:
            return subprocess.run(command, cwd=workspace, env=environment, check=False, **options)

        if args.action == "advisories":
            return run(tool, "--locked", "--all-features", "check", "advisories").returncode
        if args.action == "policy":
            checks = ("bans", "licenses", "sources")
            return run(tool, "--locked", "--all-features", "check", *checks).returncode

        if run(environment["CARGO"], "fetch", "--locked").returncode:
            return 1
        generated = run(
            tool, "generate", "--config", "about.toml", "--workspace", "--all-features",
            "--locked", "--offline", "--fail", "licenses/third-party-notices.hbs",
            stdout=subprocess.PIPE, text=True,
        )  # fmt: skip
        if generated.returncode:
            return generated.returncode
    notices = generated.stdout.replace("\r", "")
    if args.write:
        Path(os.environ["BUILD_WORKSPACE_DIRECTORY"], NOTICES).write_text(notices, encoding="utf-8")
        return 0
    current = Path(NOTICES).read_text(encoding="utf-8")
    if current == notices:
        return 0
    sys.stderr.writelines(
        difflib.unified_diff(
            current.splitlines(keepends=True), notices.splitlines(keepends=True), NOTICES, "generated"
        )
    )
    print(f"{NOTICES} is stale. Run: just update-generated", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
