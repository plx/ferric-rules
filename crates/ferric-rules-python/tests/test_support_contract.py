"""Keep published Python support metadata internally consistent."""

import pathlib
import re


# Not resolve(): under Bazel this file is a link into the source tree, where the
# test would find files that it does not declare.
REPO_ROOT = pathlib.Path(__file__).absolute().parents[3]
PYPROJECT = REPO_ROOT / "crates" / "ferric-rules-python" / "pyproject.toml"
JUSTFILE = REPO_ROOT / "justfile"
BAZEL_CONFIGURATION = REPO_ROOT / "bazel" / "python.MODULE.bazel"
UV_LOCK = REPO_ROOT / "crates" / "ferric-rules-python" / "uv.lock"
WORKSPACE_CARGO = REPO_ROOT / "Cargo.toml"

SUPPORTED_MINORS = ["3.12", "3.13", "3.14", "3.15"]
REQUIRES_PYTHON = ">=3.12,<3.16"
LOCK_REQUIRES_PYTHON = ">=3.12, <3.16"


def _accepts_minor(specifier: str, minor: str) -> bool:
    version = tuple(int(part) for part in minor.split("."))
    for clause in specifier.split(","):
        match = re.fullmatch(r"\s*(>=|<)\s*(\d+)\.(\d+)\s*", clause)
        assert match is not None, f"unsupported requires-python clause: {clause!r}"
        boundary = (int(match.group(2)), int(match.group(3)))
        if match.group(1) == ">=" and version < boundary:
            return False
        if match.group(1) == "<" and version >= boundary:
            return False
    return True


def test_python_metadata_declares_the_supported_range():
    pyproject = PYPROJECT.read_text(encoding="utf-8")

    requires_python = re.search(
        r'^requires-python\s*=\s*"([^"]+)"', pyproject, re.MULTILINE
    )
    assert requires_python is not None
    assert requires_python.group(1) == REQUIRES_PYTHON
    assert '"Programming Language :: Python :: Implementation :: CPython"' in pyproject

    classifiers = re.findall(
        r'"Programming Language :: Python :: (\d+\.\d+)"',
        pyproject,
    )
    assert classifiers == SUPPORTED_MINORS
    assert "3.16" not in classifiers

    expected_acceptance = {
        "3.9": False,
        "3.11": False,
        "3.12": True,
        "3.13": True,
        "3.14": True,
        "3.15": True,
        "3.16": False,
    }
    actual_acceptance = {
        minor: _accepts_minor(requires_python.group(1), minor)
        for minor in expected_acceptance
    }
    assert actual_acceptance == expected_acceptance


def test_lockfile_carries_the_same_python_range():
    pyproject = PYPROJECT.read_text(encoding="utf-8")
    lockfile = UV_LOCK.read_text(encoding="utf-8")

    project_range = re.search(
        r'^requires-python\s*=\s*"([^"]+)"', pyproject, re.MULTILINE
    )
    lock_range = re.search(r'^requires-python\s*=\s*"([^"]+)"', lockfile, re.MULTILINE)
    assert project_range is not None
    assert lock_range is not None
    assert lock_range.group(1) == LOCK_REQUIRES_PYTHON
    assert "".join(lock_range.group(1).split()) == "".join(
        project_range.group(1).split()
    )


def test_stable_abi_floor_matches_the_oldest_supported_minor():
    pyproject = PYPROJECT.read_text(encoding="utf-8")
    workspace = WORKSPACE_CARGO.read_text(encoding="utf-8")

    abi3_floor = "abi3-py" + SUPPORTED_MINORS[0].replace(".", "")
    assert re.findall(r'"pyo3/(abi3-py\d+)"', pyproject) == [abi3_floor]
    pyo3_dependency = re.search(r"^pyo3\s*=\s*\{[^}]*\}", workspace, re.MULTILINE)
    assert pyo3_dependency is not None
    assert re.findall(r'"(abi3-py\d+)"', pyo3_dependency.group(0)) == [abi3_floor]


def test_supported_builds_do_not_use_pyo3_forward_compatibility_escape_hatch():
    for file in (JUSTFILE, BAZEL_CONFIGURATION):
        text = file.read_text(encoding="utf-8")
        assert "PYO3_USE_ABI3_FORWARD_COMPATIBILITY" not in text, file
