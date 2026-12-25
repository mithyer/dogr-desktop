#!/usr/bin/env python3
"""Tests of tools/check-dgrm-pin.py. Run: python3 tools/test-check-dgrm-pin.py"""
import importlib.util
import os
import subprocess
import tempfile
import unittest

# The script has a dash in its name, so load it by path.
HERE = os.path.dirname(os.path.abspath(__file__))
SPEC = importlib.util.spec_from_file_location("check_dgrm_pin", os.path.join(HERE, "check-dgrm-pin.py"))
pin = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pin)

COMMIT = "a" * 40


def source(commit: str = COMMIT, version: str = "0.2.0") -> str:
    """The two lines of commander.rs.

    Args:
        commit: the pinned commit.
        version: the named version.

    Returns:
        The text.
    """
    return f'const DGRM_COMMIT: &str = "{commit}";\n\npub const DGRM_VERSION: &str = "{version}";\n'


class Check(unittest.TestCase):
    """The two constants belong together."""

    def test_the_version_of_the_commit_counts(self):
        """The same version is right, another one is not."""
        package = lambda commit: '{"version": "0.2.0"}' if commit == COMMIT else self.fail(commit)
        self.assertIsNone(pin.check(source(), package))
        self.assertIn("move them together", pin.check(source(version="0.3.0"), package))

    def test_a_commit_that_is_not_pushed_is_refused(self):
        """Nobody could install it."""
        self.assertIn("push it first", pin.check(source(), lambda _: None))

    def test_lines_that_cannot_be_read_are_a_problem(self):
        """A renamed constant must not switch the check off."""
        self.assertIn("not found", pin.check("", lambda _: "{}"))

    def test_the_real_file_can_be_read(self):
        """The lines still look as the check expects them."""
        with open(os.path.join(pin.ROOT, pin.FILE), encoding="utf-8") as file:
            text = file.read()
        self.assertTrue(pin.COMMIT_LINE.search(text) and pin.VERSION_LINE.search(text))


class Clone(unittest.TestCase):
    """The clone beside the repository is asked before GitHub."""

    def test_only_a_pushed_commit_counts(self):
        """A commit counts as pushed when a branch of the remote holds it."""
        with tempfile.TemporaryDirectory() as folder:
            def git(*args):
                name = ["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "core.hooksPath=/dev/null"]
                return subprocess.run(["git", "-C", folder, *name, *args], check=True, capture_output=True, text=True).stdout.strip()

            git("init", "-q")
            with open(os.path.join(folder, "package.json"), "w", encoding="utf-8") as file:
                file.write('{"version": "0.2.0"}')
            git("add", ".")
            git("commit", "-qm", "test")
            commit = git("rev-parse", "HEAD")
            self.assertIsNone(pin.package_of(commit, folder))
            git("update-ref", "refs/remotes/origin/main", commit)
            self.assertEqual(pin.package_of(commit, folder), '{"version": "0.2.0"}')


if __name__ == "__main__":
    unittest.main()
