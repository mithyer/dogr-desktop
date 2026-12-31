#!/usr/bin/env python3
"""Tests for tools/release-macos.py: the parts that need no build (names, versions, labels, notification text, the
lock, pruning, the program check). Run: python3 tools/test-release-macos.py"""
import importlib.util
import json
import os
import plistlib
import shutil
import signal
import subprocess
import tempfile
import unittest
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

# The script's name has a hyphen, so it is loaded by path.
_path = Path(__file__).resolve().parent / "release-macos.py"
_spec = importlib.util.spec_from_file_location("release_macos", _path)
if _spec is None or _spec.loader is None:
    raise RuntimeError(f"Cannot load the release controller at {_path}")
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


class QueueReleaseTests(unittest.TestCase):
    """Verify queue integration and installation only against scratch files and fake commands."""

    def setUp(self):
        """Create a scratch repository and an isolated release state directory."""
        self.temp = tempfile.TemporaryDirectory(prefix="dogr-release-test-", dir="/tmp")
        self.base = Path(self.temp.name)
        self.repo = self.base / "repo"
        self.repo.mkdir()
        subprocess.run(["git", "init", "-q", str(self.repo)], check=True)
        (self.repo / "file").write_text("first", encoding="utf-8")
        self.git("add", "file")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "first")
        self.first = self.git("rev-parse", "HEAD")
        (self.repo / "file").write_text("second", encoding="utf-8")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qam", "second")
        self.head = self.git("rev-parse", "HEAD")
        self.builder = self.base / "build.sh"
        self.builder.touch()
        self.out = self.base / "out"
        self.out.mkdir()
        self.patches = [mock.patch.object(release, "REPO", self.repo), mock.patch.object(release, "OUT", self.out),
                        mock.patch.object(release, "LOCK", self.out / "release.lock"),
                        mock.patch.object(release, "STATE", self.out / "state.json"),
                        mock.patch.object(release, "LAST", self.out / "last.json"),
                        mock.patch.object(release, "BUILDER", self.builder),
                        mock.patch.object(release, "EXTERNAL", self.base),
                        mock.patch.object(release, "BUILD_LOCK", self.base / ".build.lock"),
                        mock.patch.object(release, "INSTALLED", self.base / "Applications/Dogr.app")]
        for patch in self.patches:
            patch.start()

    def tearDown(self):
        """Restore globals and remove only the test's scratch files."""
        for patch in reversed(self.patches):
            patch.stop()
        self.temp.cleanup()

    def git(self, *args):
        """Run Git against the scratch repository.

        Args:
            *args: Arguments passed to Git.

        Returns:
            The command's trimmed standard output.
        """
        return subprocess.run(["git", *args], cwd=self.repo, capture_output=True, text=True, check=True).stdout.strip()

    def test_selects_and_pins_requested_commit(self):
        """Explicit history and default HEAD both produce immutable full hashes."""
        branch, head, selected, label = release.release_selection(self.first[:8])
        self.assertEqual(head, self.head)
        self.assertEqual(selected, self.first)
        self.assertEqual(label, self.git("rev-parse", "--short=6", self.first))
        self.assertEqual(branch, self.git("symbolic-ref", "--short", "HEAD"))
        self.assertEqual(release.release_selection("")[2], self.head)
        # A later branch update must not change the snapshot a detached worker was given.
        (self.repo / "file").write_text("third", encoding="utf-8")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qam", "third")
        self.assertEqual(release.release_selection(self.head, branch, self.head)[2], self.head)
        with self.assertRaises(release.Failure):
            release.release_selection("--not-a-hash")
        self.git("checkout", "--orphan", "unrelated")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--allow-empty", "-qm", "other")
        unrelated = self.git("rev-parse", "HEAD")
        self.git("switch", branch)
        with self.assertRaisesRegex(release.Failure, "not in the current branch"):
            release.release_selection(unrelated)

    def test_unconfigured_external_is_refused(self):
        """Release stages cannot use build paths before loading machine configuration."""
        with mock.patch.object(release, "EXTERNAL", None):
            with self.assertRaisesRegex(release.Failure, "has not been configured"):
                release.configured_external()

    def test_stop_signals_only_the_release_worker(self):
        """Stopping a foreground release must not signal its caller's process group."""
        with mock.patch.object(release, "lock_is_held", return_value=True), \
                mock.patch.object(release, "read_json", return_value={"pid": 4321}), \
                mock.patch.object(release.os, "kill") as kill, \
                mock.patch.object(release.os, "getpgid", return_value=1234), \
                mock.patch.object(release.os, "killpg") as kill_group:
            self.assertEqual(release.stop(None), 0)
        kill.assert_called_once_with(4321, signal.SIGTERM)
        kill_group.assert_not_called()

    def test_dirty_release_is_refused(self):
        """Neither a dirty tree nor the old --allow-dirty switch may start a release."""
        with self.assertRaisesRegex(release.Failure, "no longer supported"):
            release.stage_checks(True)
        with mock.patch.object(release.platform, "system", return_value="Darwin"), \
                mock.patch.object(release.shutil, "which", return_value="/synthetic/tool"), \
                mock.patch.object(release, "capture", return_value="ok"), \
                mock.patch.object(release, "current_commit", return_value=("abc123+", True)):
            with self.assertRaisesRegex(release.Failure, "uncommitted changes"):
                release.stage_checks(False)

    def test_queue_receives_exact_commit_and_profile(self):
        """Queue submissions pin the captured hash but only explicit pins change output paths."""
        commit = "a" * 40
        submitted = {"id": "job-one", "commit": commit, "profile": "release", "log": "/scratch/job.log"}
        finished = dict(submitted, state="succeeded", app="/scratch/Dogr.app")
        with mock.patch.object(release, "capture", return_value=json.dumps(submitted)) as submit, \
                mock.patch.object(release.subprocess, "run", return_value=SimpleNamespace(
                    returncode=0, stdout=json.dumps(finished), stderr="")):
            self.assertEqual(release.stage_build("main", commit, False), Path("/scratch/Dogr.app"))
            self.assertIn("--snapshot", submit.call_args.args[0])
            self.assertNotIn("--commit", submit.call_args.args[0])
            self.assertEqual(json.loads(release.STATE.read_text())["queue_job_id"], "job-one")
            release.stage_build("main", commit, True)
            self.assertIn("--snapshot", submit.call_args.args[0])
            self.assertIn("--pin-output", submit.call_args.args[0])
            self.assertIn(commit, submit.call_args.args[0])

    def test_snapshot_holds_build_lock(self):
        """Verification and copying hold the queue lock; the private snapshot outlives it."""
        bundle = self.base / "builds/main/release/Dogr.app"
        (bundle / "Contents/MacOS").mkdir(parents=True)
        (bundle / "Contents/Info.plist").write_bytes(plistlib.dumps({"CFBundleVersion": "0.1.0",
                                                                      "DogrGitCommit": "abc123",
                                                                      "DogrGitCommitFull": "abc123" + "a" * 34,
                                                                      "DogrBuildProfile": "release"}))
        (bundle / "Contents/MacOS/dogr-app").write_text("abc123", encoding="utf-8")

        def run(argv, cwd=None):
            """Assert the queue lock protects both signature verification and the copy."""
            self.assertTrue(release.BUILD_LOCK.is_dir())
            if argv[0] == "ditto":
                shutil.copytree(argv[1], argv[2])

        with mock.patch.object(release, "run", side_effect=run), mock.patch.object(release, "capture", return_value="ok"):
            with release.stage_package(bundle, "0.1.0", "abc123", "abc123" + "a" * 34) as snapshot:
                self.assertFalse(release.BUILD_LOCK.exists())
                self.assertTrue(snapshot.is_dir())
                (bundle / "Contents/MacOS/dogr-app").write_text("changed", encoding="utf-8")
                self.assertEqual((snapshot / "Contents/MacOS/dogr-app").read_text(), "abc123")
            self.assertFalse(snapshot.exists())
            # A matching short label is not enough if another commit shares its prefix.
            info_path = bundle / "Contents/Info.plist"
            info = plistlib.loads(info_path.read_bytes())
            info["DogrGitCommitFull"] = "abc123" + "b" * 34
            info_path.write_bytes(plistlib.dumps(info))
            with self.assertRaisesRegex(release.Failure, "full commit"):
                with release.stage_package(bundle, "0.1.0", "abc123", "abc123" + "a" * 34):
                    self.fail("a bundle for another full commit was accepted")

    def test_install_restores_previous_app_on_failure(self):
        """Failed post-replacement verification restores the old scratch app."""
        app = release.INSTALLED
        app.mkdir(parents=True)
        (app / "old").write_text("keep", encoding="utf-8")
        bundle = self.base / "source.app"
        bundle.mkdir()
        (bundle / "new").write_text("new", encoding="utf-8")

        def run(argv, cwd=None):
            """Emulate only a copy into the scratch Applications directory."""
            if argv[0] == "ditto":
                shutil.copytree(argv[1], argv[2])

        def verify(path, _version, _commit, _full_commit):
            """Fail only after the replacement app has moved into place."""
            if path == app:
                raise release.Failure("synthetic verification failure")

        with mock.patch.object(release, "run", side_effect=run), \
                mock.patch.object(release, "stage_verify", side_effect=verify), \
                mock.patch.object(release.subprocess, "run", return_value=SimpleNamespace(returncode=1)):
            with self.assertRaises(release.Failure):
                release.stage_install(bundle, "0.1.0", "abc123", "abc123" + "a" * 34)
        self.assertEqual((app / "old").read_text(), "keep")
        self.assertFalse((app / "new").exists())

    def test_stopping_release_cancels_only_its_job(self):
        """The stop handler cancels the recorded job without calling the installation stage."""
        args = SimpleNamespace(log_path="test.log", allow_dirty=False, commit="", expected_head="",
                               expected_branch="", pin_output=False, no_install=False)

        def interrupted(*_args, **_kwargs):
            """Record one synthetic queue job, then simulate the worker receiving SIGTERM."""
            state = release.read_json(release.STATE)
            state["queue_job_id"] = "release-job"
            release.write_json(release.STATE, state)
            raise release.Stopped()

        response = SimpleNamespace(returncode=0, stdout="requested", stderr="")
        with mock.patch.object(release, "stage_checks"), \
                mock.patch.object(release, "release_selection", return_value=("main", self.head, self.head, "abc123")), \
                mock.patch.object(release, "capture", return_value='[package]\nversion = "0.1.0"\n'), \
                mock.patch.object(release, "stage_build", side_effect=interrupted), \
                mock.patch.object(release, "stage_install") as install, mock.patch.object(release, "notify"), \
                mock.patch.object(release.subprocess, "run", return_value=response) as cancel:
            self.assertEqual(release.worker(args), 1)
        cancel.assert_called_once_with([str(self.builder), "--cancel", "release-job"],
                                       capture_output=True, text=True, check=False)
        install.assert_not_called()
        self.assertEqual(release.read_json(release.LAST)["error"], "stopped")

    # TEST:tools/release-macos.py[parse_preview_build,display_version,stage_build,stage_verify]
    def test_preview_build_is_forwarded_and_verified(self):
        """--preview-build formats preview names, passes through the queue, and is verified on Info.plist."""
        self.assertIsNone(release.parse_preview_build(None))
        self.assertEqual(release.parse_preview_build("2"), 2)
        for bad in ("0", "02", "-1", "abc", True):
            with self.assertRaises(release.Failure):
                release.parse_preview_build(bad)
        self.assertEqual(release.display_version("0.5.1", 2), "0.5.1-preview.2")
        self.assertEqual(release.display_version("0.5.0", None), "0.5")
        self.assertEqual(release.zip_name("0.5.1", "abc123", "arm64", preview_build=2),
                         "Dogr-0.5.1-preview.2-abc123-arm64.zip")
        full = "abc123" + "a" * 34
        bundle = self.base / "preview.app"
        (bundle / "Contents/MacOS").mkdir(parents=True)
        (bundle / "Contents/MacOS/dogr-app").write_text("abc123", encoding="utf-8")
        (bundle / "Contents/Info.plist").write_bytes(plistlib.dumps({
            "CFBundleVersion": "0.5.1",
            "DogrGitCommit": "abc123",
            "DogrGitCommitFull": full,
            "DogrBuildProfile": "release",
            "DogrPreviewBuild": "2",
        }))
        with mock.patch.object(release, "run"):
            release.stage_verify(bundle, "0.5.1", "abc123", full, preview_build=2)
            with self.assertRaisesRegex(release.Failure, "preview build"):
                release.stage_verify(bundle, "0.5.1", "abc123", full, preview_build=None)
            with self.assertRaisesRegex(release.Failure, "preview build"):
                release.stage_verify(bundle, "0.5.1", "abc123", full, preview_build=3)
        submitted = {"id": "job-p2", "commit": full, "profile": "release", "preview_build": 2, "log": "b.log"}
        completed = SimpleNamespace(returncode=0, stdout=json.dumps(dict(submitted, state="succeeded", app=str(bundle))),
                                    stderr="")
        with mock.patch.object(release, "capture", return_value=json.dumps(submitted)) as cap, \
                mock.patch.object(release.subprocess, "run", return_value=completed):
            built = release.stage_build("main", full, False, preview_build=2)
        self.assertEqual(built, bundle)
        cap.assert_called_once_with([self.builder, "--release", "--json", "--snapshot", full, "main",
                                     "--preview-build", "2"])


if __name__ == "__main__":
    unittest.main()
