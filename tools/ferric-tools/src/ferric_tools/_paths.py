"""Repository path detection and standard directory helpers."""

from __future__ import annotations

import os
from functools import lru_cache
from pathlib import Path


@lru_cache(maxsize=1)
def repo_root() -> Path:
    """Return the repository root.

    A Bazel test sees only its declared inputs, below TEST_SRCDIR. `bazel run`
    acts on the checkout it was started from. Otherwise, walk up from this file
    to the directory that contains Cargo.toml.
    """
    if runfiles := os.environ.get("TEST_SRCDIR"):
        return Path(runfiles, os.environ["TEST_WORKSPACE"])
    if checkout := os.environ.get("BUILD_WORKSPACE_DIRECTORY"):
        return Path(checkout)
    here = Path(__file__).resolve().parent
    for ancestor in [here, *here.parents]:
        if (ancestor / "Cargo.toml").exists():
            return ancestor
    # Fallback: tools/ferric-tools/src/ferric_tools -> 4 levels up
    return here.parent.parent.parent.parent


def examples_dir() -> Path:
    """Return the path to tests/examples/."""
    return repo_root() / "tests" / "examples"


def compat_manifest_path() -> Path:
    """Return the default compat-manifest.json path."""
    return examples_dir() / "compat-manifest.json"


def default_harness_dir(root: Path) -> Path:
    """Return the git-ignored default directory for generated oracle harnesses."""
    return root / ".ferric-compat" / "harnesses"


def target_dir() -> Path:
    """Return the path to the target/ directory."""
    return repo_root() / "target"


def ferric_bin(release: bool = True) -> Path:
    """Return the path to the ferric CLI binary: the one that Bazel supplies, or else Cargo's."""
    if binary := os.environ.get("FERRIC_BIN"):
        # Bazel presents its outputs as symlinks, which the assessment rejects.
        return Path(binary).resolve()
    profile = "release" if release else "debug"
    return target_dir() / profile / "ferric"
