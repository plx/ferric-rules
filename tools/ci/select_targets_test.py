"""Tests for select_targets.py, with stand-ins for bazel and bazel-diff."""

import argparse
import os
import pathlib
import subprocess
import tempfile
import unittest

import select_targets

BAZEL_DIFF = """#!/bin/sh
case "$1" in
generate-hashes) for last; do :; done; git rev-parse HEAD > "$last" ;;
get-impacted-targets) for last; do :; done; printf '%s\\n' $IMPACTED > "$last" ;;
esac
"""
BAZEL = """#!/bin/sh
if [ "$2" = --output=streamed_jsonproto ]; then
  printf '{"rule":{"attribute":[{"type":"LABEL","stringValue":"%s"}]}}\\n' "$DEFAULT"
  exit
fi
query="${2#--query_file=}"
if grep -q "except attr" "$query"; then filter="-v manual"; else filter="mac"; fi
grep -o '"[^"]*"' "$query" | tr -d '"' | grep $filter || true
"""


class SelectTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = pathlib.Path(directory.name)
        for name, body in (("bazel-diff", BAZEL_DIFF), ("bazel", BAZEL)):
            (root / name).write_text(body)
            (root / name).chmod(0o755)
        self.bazel_diff = str(root / "bazel-diff")
        self.repository = root / "repository"
        self.repository.mkdir()
        environment = {
            "PATH": f"{root}{os.pathsep}{os.environ.get('PATH', os.defpath)}",
            "HOME": str(root),
            "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.com",
            "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.com",
            "IMPACTED": "//a:lib //a:manual_test //b/c:test @crates//:x",
            "DEFAULT": "//a:unrelated",
        }  # fmt: skip
        self.addCleanup(os.chdir, os.getcwd())
        self.addCleanup(os.environ.update, dict(os.environ))
        os.environ.update(environment)
        os.chdir(self.repository)
        subprocess.run(["git", "init", "--quiet"], check=True)
        self.start = self.commit("README.md")
        self.base = self.commit("MODULE.bazel")

    def commit(self, path):
        file = self.repository / path
        file.parent.mkdir(parents=True, exist_ok=True)
        with file.open("a") as stream:
            stream.write("change\n")
        subprocess.run(["git", "add", "--all"], check=True)
        subprocess.run(["git", "commit", "--quiet", "-m", path], check=True)
        return select_targets.git("rev-parse", "HEAD")

    def select(self, base=None):
        return select_targets.select(
            argparse.Namespace(
                bazel_diff=self.bazel_diff,
                base=self.base if base is None else base,
                base_hashes=None,
                tag=["requires-macos"],
            )
        )[:3]

    everything = ("all", ["//..."], ["requires-macos"])

    def test_selects_impacted_rules_of_this_repository(self):
        selected = ("some", ["//a:lib", "//b/c:test"], [])
        head = self.commit("a/lib.rs")
        branch = select_targets.git("symbolic-ref", "HEAD")
        self.assertEqual(self.select(), selected)
        self.assertEqual(select_targets.git("symbolic-ref", "HEAD"), branch)
        subprocess.run(["git", "checkout", "--quiet", "--detach"], check=True)
        self.assertEqual(self.select(), selected)
        self.assertEqual(select_targets.git("rev-parse", "HEAD"), head)

    def test_reports_tags_of_selected_targets(self):
        self.commit("a/lib.rs")
        os.environ["IMPACTED"] = "//a:lib //a:mac_test"
        self.assertEqual(
            self.select(),
            ("some", ["//a:lib", "//a:mac_test"], ["requires-macos"]),
        )

    def test_selects_nothing_when_only_manual_targets_are_impacted(self):
        self.commit("a/lib.rs")
        for labels in ("", "//a:manual_test"):
            with self.subTest(labels=labels):
                os.environ["IMPACTED"] = labels
                self.assertEqual(self.select(), ("none", [], []))

    def test_runs_everything_when_the_graph_cannot_show_the_change(self):
        for path in (
            "bazel/rust.MODULE.bazel",
            ".bazelrc",
            "tools/ci/x.py",
            "crates/a/Cargo.toml",
            "site/package.json",
        ):
            with self.subTest(path=path):
                base = select_targets.git("rev-parse", "HEAD")
                self.commit(path)
                self.assertEqual(self.select(base), self.everything)

    def test_recognizes_changes_of_locked_dependencies(self):
        for path, expected in (
            ("Cargo.lock", True),
            ("crates/a/Cargo.toml", True),
            ("packages/a/package-lock.json", True),
            ("bazel/rust/defs.bzl", False),
            ("crates/a/src/lib.rs", False),
        ):
            with self.subTest(path=path):
                base = select_targets.git("rev-parse", "HEAD")
                self.commit(path)
                changed = select_targets.dependencies_changed(base)
                self.assertEqual(changed, expected)
        self.assertFalse(select_targets.dependencies_changed(""))
        self.assertTrue(select_targets.dependencies_changed("0" * 40))

    def test_runs_everything_when_a_rule_uses_the_target_by_default(self):
        self.commit("a/lib.rs")
        os.environ["DEFAULT"] = "//a:lib"
        self.assertEqual(self.select(), self.everything)

    def test_runs_everything_without_a_usable_base(self):
        self.commit("a/lib.rs")
        for base in ("", self.start, "0" * 40):
            with self.subTest(base=base):
                self.assertEqual(self.select(base), self.everything)

    def test_runs_everything_when_a_tool_fails(self):
        self.commit("a/lib.rs")
        pathlib.Path(self.bazel_diff).write_text("#!/bin/sh\nexit 1\n")
        self.assertEqual(self.select(), self.everything)


if __name__ == "__main__":
    unittest.main()
