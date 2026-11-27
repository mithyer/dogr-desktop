#!/usr/bin/env python3
"""Tests of tools/check-english.py. Run: python3 tools/test-check-english.py"""
import contextlib
import importlib.util
import io
import os
import tempfile
import unittest

# The script has a dash in its name, so load it by path.
HERE = os.path.dirname(os.path.abspath(__file__))
SPEC = importlib.util.spec_from_file_location("check_english", os.path.join(HERE, "check-english.py"))
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)

# Test data written as escapes so that this file itself stays ASCII.
CHINESE = "\u4e2d\u6587"
JAPANESE = "\u65e5\u672c\u8a9e"
KOREAN = "\ud55c\uae00"
FULL_WIDTH_COMMA = "\uff0c"


def offences(path: str, text: str) -> int:
    """Count the offences check_code finds when `text` is added to `path` (its report is swallowed).

    Args:
        path: the file the line pretends to be in.
        text: the added line.

    Returns:
        The number of offences.
    """
    with contextlib.redirect_stdout(io.StringIO()):
        return check.check_code([(path, 1, text)])


class CodeFiles(unittest.TestCase):
    """Comments are checked in code files, string literals are not."""

    def test_comment_lines_are_checked(self):
        self.assertEqual(offences("a.rs", "// " + CHINESE), 1)
        self.assertEqual(offences("a.rs", "/// " + JAPANESE), 1)
        self.assertEqual(offences("a.rs", "//! " + KOREAN), 1)
        self.assertEqual(offences("a.rs", " * " + CHINESE), 1)
        self.assertEqual(offences("a.sh", "# " + CHINESE), 1)
        self.assertEqual(offences("Cargo.toml", "# " + CHINESE), 1)

    def test_trailing_comments_are_checked(self):
        self.assertEqual(offences("a.rs", "let x = 1; // " + CHINESE), 1)
        self.assertEqual(offences("a.sh", "echo hi # " + CHINESE), 1)

    def test_string_data_is_exempt(self):
        self.assertEqual(offences("a.rs", 'c.set("' + CHINESE + '");'), 0)
        self.assertEqual(offences("a.rs", 'let u = "https://x.example/' + CHINESE + '";'), 0)
        self.assertEqual(offences("a.sh", 'echo "# ' + CHINESE + '"'), 0)

    def test_english_and_symbols_pass(self):
        self.assertEqual(offences("a.rs", "// Box drawing: \u250c\u2500\u2510 and an emoji \U0001f436"), 0)
        self.assertEqual(offences("a.rs", "// resume and cafe\u0301"), 0)

    def test_full_width_punctuation_is_caught(self):
        self.assertEqual(offences("a.rs", "// a" + FULL_WIDTH_COMMA + "b"), 1)


class Documents(unittest.TestCase):
    """Every line of a document is checked."""

    def test_any_cjk_line_fails(self):
        self.assertEqual(offences("README.md", CHINESE), 1)
        self.assertEqual(offences("NOTICE", JAPANESE), 1)
        self.assertEqual(offences("docs/a.txt", KOREAN), 1)

    def test_english_document_passes(self):
        self.assertEqual(offences("README.md", "Plain English."), 0)


class Skipped(unittest.TestCase):
    """Some paths are never checked."""

    def test_vendor_and_fonts_and_other_files(self):
        self.assertEqual(offences("vendor/ghostty/a.rs", "// " + CHINESE), 0)
        self.assertEqual(offences("crates/x/assets/fonts/a.md", CHINESE), 0)
        self.assertEqual(offences("a.json", CHINESE), 0)


class Messages(unittest.TestCase):
    """Commit messages are checked, git's own comment lines are not."""

    def check(self, text: str) -> int:
        """Write `text` to a temporary file and run check_message on it.

        Args:
            text: the message.

        Returns:
            The number of offences.
        """
        with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False, encoding="utf-8") as handle:
            handle.write(text)
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                return check.check_message(handle.name)
        finally:
            os.unlink(handle.name)

    def test_subject_and_body(self):
        self.assertEqual(self.check("feat(term): " + CHINESE + "\n"), 1)
        self.assertEqual(self.check("feat(term): ok\n\n" + JAPANESE + "\n"), 1)

    def test_english_and_git_comment_lines_pass(self):
        self.assertEqual(self.check("feat(term): add a view\n\nBody.\n# " + CHINESE + "\n"), 0)


class Diff(unittest.TestCase):
    """The diff parser finds the line numbers of added lines."""

    def test_added_lines(self):
        diff = "+++ b/a.rs\n@@ -1,0 +5,2 @@\n+one\n+two\n+++ /dev/null\n"
        self.assertEqual(check.added_lines(diff), [("a.rs", 5, "one"), ("a.rs", 6, "two")])


if __name__ == "__main__":
    unittest.main()
