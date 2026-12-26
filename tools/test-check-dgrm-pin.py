#!/usr/bin/env python3
"""Tests of tools/check-dgrm-pin.py. Run: python3 tools/test-check-dgrm-pin.py"""
import importlib.util
import os
import unittest

# The script has a dash in its name, so load it by path.
HERE = os.path.dirname(os.path.abspath(__file__))
SPEC = importlib.util.spec_from_file_location("check_dgrm_pin", os.path.join(HERE, "check-dgrm-pin.py"))
pin = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pin)

# As GitHub sends it: lengths in front, a branch that looks like a version, and a longer version that only begins like one.
REFS = """001e# service=git-upload-pack
003daa refs/heads/v0.3.0
003eaa refs/tags/v0.2.0
003eaa refs/tags/v0.4.01
0000"""


def source(version: str) -> str:
    """The line of commander.rs.

    Args:
        version: the oldest version.

    Returns:
        The text.
    """
    return f'/// Words.\npub const DGRM_OLDEST: &str = "{version}";\n'


class Check(unittest.TestCase):
    """The oldest version has to be one that can be installed."""

    def test_only_a_version_with_a_tag_is_right(self):
        """A branch of that name or a tag that only begins so does not count."""
        self.assertIsNone(pin.check(source("0.2.0"), lambda: REFS))
        for version in ["0.3.0", "0.4.0", "0.5.0"]:
            self.assertIn("publish it first", pin.check(source(version), lambda: REFS))

    def test_a_line_that_cannot_be_read_is_a_problem(self):
        """A renamed constant must not switch the check off."""
        self.assertIn("not found", pin.check("", lambda: REFS))

    def test_the_real_file_can_be_read(self):
        """The line still looks as the check expects it."""
        with open(os.path.join(pin.ROOT, pin.FILE), encoding="utf-8") as file:
            self.assertTrue(pin.OLDEST_LINE.search(file.read()))


if __name__ == "__main__":
    unittest.main()
