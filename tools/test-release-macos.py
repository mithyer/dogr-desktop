#!/usr/bin/env python3
"""Tests for tools/release-macos.py: the parts that need no build (names, versions, labels, notification text, the
lock, pruning, the program check). Run: python3 tools/test-release-macos.py"""
import importlib.util
import tempfile
import unittest
from datetime import datetime
from pathlib import Path

# The script's name has a hyphen, so it is loaded by path.
_path = Path(__file__).resolve().parent / "release-macos.py"
_spec = importlib.util.spec_from_file_location("release_macos", _path)
release = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(release)


class VersionTests(unittest.TestCase):
    def test_the_version_is_read_from_the_manifest(self):
        text = '[package]\nname = "dogr-app"\nversion = "0.1.0"\nedition.workspace = true\n'
        self.assertEqual(release.read_version(text), "0.1.0")

    def test_a_manifest_without_a_real_version_is_refused(self):
        for text in ["", 'version = "0.1"\n', 'version = "x.y.z"\n', "version.workspace = true\n"]:
            with self.assertRaises(release.Failure):
                release.read_version(text)

    def test_a_zero_patch_number_is_left_out(self):
        self.assertEqual(release.short_version("0.1.0"), "0.1")
        self.assertEqual(release.short_version("0.1.3"), "0.1.3")
        self.assertEqual(release.short_version("1.0"), "1.0")


class NameTests(unittest.TestCase):
    def test_the_commit_label_marks_a_dirty_tree(self):
        self.assertEqual(release.commit_label("6d13a0\n", False), "6d13a0")
        self.assertEqual(release.commit_label("6d13a0", True), "6d13a0+")

    def test_the_zip_and_log_names_carry_version_commit_and_time(self):
        self.assertEqual(release.zip_name("0.1.0", "6d13a0", "arm64"), "Dogr-0.1-6d13a0-arm64.zip")
        now = datetime(2026, 11, 30, 9, 5, 7)
        self.assertEqual(release.log_name(now, "6d13a0"), "release-20261130-090507-6d13a0.log")

    def test_old_files_are_pruned_oldest_first(self):
        names = ["release-20261130-090000-a.log", "release-20261128-090000-b.log", "release-20261129-090000-c.log"]
        self.assertEqual(release.stale(names, 2), ["release-20261128-090000-b.log"])
        self.assertEqual(release.stale(names, 5), [])
        self.assertEqual(release.stale(names, 0), sorted(names))


class NotificationTests(unittest.TestCase):
    def test_quotes_and_backslashes_cannot_end_the_text(self):
        argv = release.notification_argv('say "hi"', "a\\b\nc", "Glass")
        self.assertEqual(argv[:2], ["osascript", "-e"])
        script = argv[2]
        self.assertIn('display notification "a\\\\b c"', script)
        self.assertIn('with title "say \\"hi\\""', script)
        self.assertTrue(script.endswith('sound name "Glass"'))

    def test_no_sound_means_no_sound_clause(self):
        self.assertNotIn("sound", release.notification_argv("t", "m")[2])


class ProgramCheckTests(unittest.TestCase):
    def test_the_label_is_found_even_across_a_read_boundary(self):
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder) / "prog"
            size = 1 << 22
            # The label starts three bytes before the first read ends, so only the carry can see it whole.
            file.write_bytes(b"x" * (size - 3) + b"6d13a0+" + b"y" * 10)
            self.assertTrue(release.binary_has_label(file, "6d13a0+"))
            self.assertFalse(release.binary_has_label(file, "abcdef"))


class StateTests(unittest.TestCase):
    def test_a_missing_or_damaged_state_file_reads_as_empty(self):
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder) / "state.json"
            self.assertEqual(release.read_json(file), {})
            file.write_text("{not json", encoding="utf-8")
            self.assertEqual(release.read_json(file), {})
            release.write_json(file, {"stage": "build"})
            self.assertEqual(release.read_json(file), {"stage": "build"})

    def test_the_stages_run_in_the_documented_order(self):
        self.assertEqual(release.STAGES, ["checks", "build", "package", "zip", "install", "verify"])


if __name__ == "__main__":
    unittest.main()
