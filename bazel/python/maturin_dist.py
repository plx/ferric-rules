"""Package a crate with maturin and Cargo, as someone without Bazel does.

Works offline on a copy of the Cargo workspace. Writes three directories with one
file each: `wheel`, built from the workspace and its Cargo.lock for the given
interpreter; `sdist`; and `sdist-wheel`, built from that sdist alone through its
PEP 517 backend, which this program's interpreter runs.
"""

import argparse
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

UNOPTIMIZED = {
    "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "16",
    "CARGO_PROFILE_RELEASE_LTO": "off",
    "CARGO_PROFILE_RELEASE_OPT_LEVEL": "0",
}


def main() -> None:
    parser = argparse.ArgumentParser()
    for option in (
        "cargo",
        "rustc",
        "sysroot",
        "maturin",
        "interpreter",
        "vendor",
        "package",
        "sources",
        "out",
    ):
        parser.add_argument(f"--{option}", required=True)
    parser.add_argument("--optimize", action="store_true")
    options = parser.parse_args()

    with tempfile.TemporaryDirectory() as directory:
        scratch = Path(directory)
        # maturin does not accept the links that Bazel's inputs are.
        workspace = scratch / "workspace"
        for source in Path(options.sources).read_text(encoding="utf-8").splitlines():
            target = workspace / source
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)

        tools = scratch / "bin"
        tools.mkdir()
        for tool in ("cargo", "rustc", "maturin"):
            (tools / tool).symlink_to(Path(getattr(options, tool)).absolute())
        cargo_home = scratch / "cargo-home"
        cargo_home.mkdir()
        (cargo_home / "config.toml").write_text(
            '[source.crates-io]\nreplace-with = "vendored"\n'
            f'[source.vendored]\ndirectory = "{Path(options.vendor).absolute()}"\n',
            encoding="utf-8",
        )
        env = {
            "CARGO_BUILD_JOBS": "2",
            "CARGO_HOME": str(cargo_home),
            "CARGO_NET_OFFLINE": "true",
            "CARGO_TARGET_DIR": str(scratch / "target"),
            "HOME": directory,
            # The linker is the machine's `cc`, as in every source install.
            "PATH": f"{tools}:/usr/bin:/bin",
            "RUSTC": str(Path(options.rustc).absolute()),
            "RUSTFLAGS": f"--sysroot={Path(options.sysroot).absolute()}",
        } | ({} if options.optimize else UNOPTIMIZED)

        def run(*command: str, **extra_env: str) -> None:
            result = subprocess.run(
                command,
                check=False,
                cwd=scratch,
                env=env | extra_env,
                stderr=subprocess.STDOUT,
                stdout=subprocess.PIPE,
            )
            if result.returncode:
                sys.stderr.buffer.write(result.stdout)
                sys.exit(f"exit code {result.returncode}: {shlex.join(command)}")

        out = Path(options.out).absolute()
        manifest = str(workspace / options.package / "Cargo.toml")
        run(
            "maturin",
            "build",
            "--release",
            "--locked",
            "--manifest-path",
            manifest,
            "--interpreter",
            str(Path(options.interpreter).absolute()),
            "--out",
            str(out / "wheel"),
        )
        run("maturin", "sdist", "--manifest-path", manifest, "--out", str(out / "sdist"))
        (sdist,) = (out / "sdist").iterdir()
        run(
            sys.executable,
            "-m",
            "pip",
            "wheel",
            "--no-build-isolation",
            "--no-cache-dir",
            "--no-deps",
            "--no-index",
            "--wheel-dir",
            str(out / "sdist-wheel"),
            str(sdist),
            # Where pip and the backend are, for this interpreter only.
            PYTHONPATH=os.pathsep.join(path for path in sys.path if path),
        )


main()
