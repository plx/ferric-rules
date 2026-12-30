"""Start the pinned CLIPS 6.30: directly from its files, or in its container.

Both runtimes start the same bytes. The container adds nothing that the corpus
or the observer protocol relies on, so Bazel starts the files with Debian's own
dynamic loader inside its sandbox and caches the results. Like the container,
`ferric-clips-confine` keeps a program from changing any file; it does not block
the network or hide the host's files. The container remains for hosts other than
Linux, and for the test that compares the two.
"""

from __future__ import annotations

import argparse
import contextlib
import json
import os
import re
import subprocess
import sys
import uuid
from collections.abc import Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Protocol

from ferric_tools._harness import sha256_bytes
from ferric_tools._paths import repo_root

IMAGE = "ferric-rules/clips-reference:latest"
WORKSPACE = "/workspace"
RUNTIME_VARIABLE = "FERRIC_CLIPS_RUNTIME"
_PROVENANCE_RE = re.compile(
    r"FERRIC-CLIPS-PROVENANCE\|1\|(?P<engine>6\.30)\|(?P<package>6\.30-4\.1)\|"
    r"(?P<platform>linux/(?:amd64|arm64))\|(?P<binary>[0-9a-f]{64})\|(?P<library>[0-9a-f]{64})\|"
    r"(?P<base>debian:bookworm-slim@sha256:[0-9a-f]{64})\n"
)
_IMAGE_ID_RE = re.compile(r"sha256:[0-9a-f]{64}")


class ReferenceProvenanceError(RuntimeError):
    """Raised when the CLIPS reference identity is unavailable or malformed."""


def _relative(file: Path, root: Path) -> str:
    relative = file.relative_to(root).as_posix()
    if any(ord(character) < 0x20 or ord(character) == 0x7F for character in relative):
        raise ValueError(f"unsupported control character in path: {relative!r}")
    return relative


class Runtime(Protocol):
    """One way to start the reference, with `root` as its workspace."""

    # Passed to subprocess; None inherits the caller's environment.
    environment: dict[str, str] | None

    def path(self, file: Path, *, root: Path) -> str:
        """The name under which the started program sees a file of the workspace."""

    def clips(self, *args: str, root: Path, name: str) -> list[str]:
        """The command that starts the ordinary CLIPS program."""

    def observer(self, *args: str, root: Path, name: str) -> list[str]:
        """The command that starts the structured observer."""

    def remove(self, name: str) -> None:
        """Clean up after the command that was given `name` had to be killed."""

    def identity(self, timeout: float) -> str:
        """A digest that changes with any byte of the reference."""

    def provenance_record(self) -> str:
        """The FERRIC-CLIPS-PROVENANCE line."""


@dataclass(frozen=True)
class DockerRuntime:
    """The image, in one container for each program."""

    image: str = IMAGE
    environment: None = field(default=None, init=False)

    def _run(self, *args: str, root: Path, name: str) -> list[str]:
        return [
            *("docker", "run", "--rm", "-i", "--network", "none", "--read-only"),
            *("--cap-drop", "ALL", "--security-opt", "no-new-privileges"),
            *("--name", name, "-v", f"{root}:{WORKSPACE}:ro", "-w", WORKSPACE),
            self.image,
            *args,
        ]

    def path(self, file: Path, *, root: Path) -> str:
        return f"{WORKSPACE}/{_relative(file, root)}"

    def clips(self, *args: str, root: Path, name: str) -> list[str]:
        return self._run(*args, root=root, name=name)

    def observer(self, *args: str, root: Path, name: str) -> list[str]:
        return self._run("--ferric-observer", *args, root=root, name=name)

    def remove(self, name: str) -> None:
        # Killing the Docker client alone can leave the container running. A
        # missing daemon or container is expected when startup lost the race.
        with contextlib.suppress(OSError, subprocess.SubprocessError):
            subprocess.run(
                ["docker", "rm", "-f", name], capture_output=True, check=False, timeout=10
            )

    def identity(self, timeout: float) -> str:
        return subprocess.run(
            ["docker", "image", "inspect", self.image, "--format", "{{.Id}}"],
            capture_output=True,
            text=True,
            check=True,
            timeout=timeout,
        ).stdout.strip()

    def provenance_record(self) -> str:
        return subprocess.run(
            ["docker", "run", "--rm", self.image, "--ferric-provenance"],
            capture_output=True,
            text=True,
            check=True,
            timeout=30,
        ).stdout


@dataclass(frozen=True)
class NativeRuntime:
    """The files of the image, started by Debian's loader, without a container."""

    loader: Path
    confine: Path
    clips_binary: Path
    observer_binary: Path
    provenance: Path
    libraries: tuple[Path, ...]
    # Nothing of the caller's environment reaches a fixture.
    environment: dict[str, str] = field(default_factory=dict, init=False)

    @classmethod
    def load(cls, description: Path) -> NativeRuntime:
        """Read the file that the `clips_runtime` rule writes."""
        raw = json.loads(description.read_text())

        def file(path: str) -> Path:
            # Lexically: Bazel may present the description itself as a symlink.
            return Path(os.path.normpath(description.absolute().parent / raw["base"] / path))

        return cls(
            loader=file(raw["loader"]),
            confine=file(raw["confine"]),
            clips_binary=file(raw["clips"]),
            observer_binary=file(raw["observer"]),
            provenance=file(raw["provenance"]),
            libraries=tuple(file(path) for path in raw["libraries"]),
        )

    def _start(self, program: Path, *args: str) -> list[str]:
        directories = dict.fromkeys(str(path.parent) for path in self.libraries)
        # The host's library cache could otherwise supply a missing library.
        load = (str(self.loader), "--inhibit-cache", "--library-path", ":".join(directories))
        return [*load, str(self.confine), *load, str(program), *args]

    def path(self, file: Path, *, root: Path) -> str:
        return f"{root}/{_relative(file, root)}"

    def clips(self, *args: str, root: Path, name: str) -> list[str]:
        return self._start(self.clips_binary, *args)

    def observer(self, *args: str, root: Path, name: str) -> list[str]:
        return self._start(self.observer_binary, "--repository-root", str(root), *args)

    def remove(self, name: str) -> None:
        """The caller has already killed the only process."""

    def identity(self, timeout: float) -> str:
        """Stand in for the image ID: a digest of every file that runs."""
        programs = (self.confine, self.clips_binary, self.observer_binary)
        files = (self.loader, *programs, *self.libraries)
        listing = sorted(f"{sha256_bytes(path.read_bytes())}  {path.name}\n" for path in files)
        return "sha256:" + sha256_bytes("".join(listing).encode())

    def provenance_record(self) -> str:
        record = self.provenance.read_text()
        libraries = {path.name: path for path in self.libraries}
        fields = record.split("|")
        for index, path in ((5, self.clips_binary), (6, libraries["libclips.so.6"])):
            if len(fields) != 8 or fields[index] != sha256_bytes(path.read_bytes()):
                raise ReferenceProvenanceError(
                    f"{path.name} is not the file that the CLIPS reference provenance describes"
                )
        return record


def select_runtime(description: str | None, image: str = IMAGE) -> Runtime:
    """The native runtime that a description names, or else the container."""
    if not description:
        return DockerRuntime(image)
    path = Path(description)
    if not path.exists():
        # Bazel names a file relative to the runfiles, but `bazel run --run_in_cwd`
        # starts the program where the caller is.
        manifest = os.environ.get("RUNFILES_MANIFEST_FILE", "").removesuffix("/MANIFEST")
        runfiles = os.environ.get("RUNFILES_DIR") or manifest.removesuffix("_manifest")
        path = Path(runfiles, "_main", path)
    return NativeRuntime.load(path)


def reference_provenance(runtime: Runtime) -> dict[str, object]:
    """The measured identity that a compatibility manifest records."""
    try:
        record = runtime.provenance_record()
        identity = runtime.identity(30)
    except subprocess.CalledProcessError as error:
        detail = str(error.stderr).strip() or str(error)
        raise ReferenceProvenanceError(f"CLIPS reference provenance failed: {detail}") from error
    except (OSError, UnicodeError, subprocess.SubprocessError) as error:
        raise ReferenceProvenanceError(
            f"cannot obtain CLIPS reference provenance: {error}"
        ) from error
    match = _PROVENANCE_RE.fullmatch(record)
    if match is None or _IMAGE_ID_RE.fullmatch(identity) is None:
        raise ReferenceProvenanceError("CLIPS reference provenance is malformed")
    return {
        "schema": "ferric.clips-reference-provenance",
        "version": 1,
        "engine": "clips",
        "engine_version": match["engine"],
        "package": "clips",
        "package_version": match["package"],
        "platform": match["platform"],
        "binary_sha256": match["binary"],
        "library_sha256": match["library"],
        "base_image": match["base"],
        "image_id": identity,
    }


def _source(path: Path, root: Path) -> Path:
    """A file for CLIPS to load; it must be a regular file inside `root`."""
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"not a regular file: {path}")
    resolved = path.resolve(strict=True)
    if not resolved.is_relative_to(root):
        raise ValueError(f"file is not inside {root}: {path}")
    return resolved


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--runtime",
        default=os.environ.get(RUNTIME_VARIABLE),
        help="Description of the native runtime; empty for the container",
    )
    parser.add_argument("--image", default=IMAGE)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("provenance", help="Print the measured reference identity as JSON")
    run = commands.add_parser("run", help="Load files, then run expressions (default: reset, run)")
    run.add_argument("--file", type=Path, action="append", default=[])
    run.add_argument("--op", action="append", default=[])
    run.add_argument(
        "--root",
        type=Path,
        default=repo_root(),
        help="Workspace that contains every --file (default: the repository)",
    )
    run.add_argument("--quiet", action="store_true", help="No banner, prompts or return values")
    args = parser.parse_args(argv)
    try:
        runtime = select_runtime(args.runtime, args.image)
        if args.command == "provenance":
            print(json.dumps(reference_provenance(runtime), separators=(",", ":")))
            return 0
        root = args.root.resolve(strict=True)
        # `bazel run` starts programs in their runfiles.
        caller = Path(os.environ.get("BUILD_WORKING_DIRECTORY", "."))
        lines = []
        for file in args.file:
            path = runtime.path(_source(caller / file, root), root=root)
            path = path.replace("\\", "\\\\").replace('"', '\\"')
            lines.append(f'(batch* "{path}")')
        lines += [*(args.op or ["(reset)", "(run)"]), "(exit)"]
        options = ("-f2", "/dev/stdin") if args.quiet else ()
        return subprocess.run(
            runtime.clips(*options, root=root, name=f"ferric-clips-{uuid.uuid4().hex}"),
            input="".join(f"{line}\n" for line in lines).encode(),
            cwd=root,
            env=runtime.environment,
        ).returncode
    except (OSError, ValueError, ReferenceProvenanceError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
