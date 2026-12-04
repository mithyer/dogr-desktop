#!/usr/bin/env python3
"""Check the macOS preview packager and publisher without building or releasing an app.

Run: python3 tools/test-macos-preview.py
"""

import importlib.util
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock
import zipfile


# Load the real preview implementation, whose filename is also its command name.
SCRIPT = Path(__file__).resolve().with_name("macos-preview.py")
SPEC = importlib.util.spec_from_file_location("macos_preview", SCRIPT)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError("cannot load the macOS preview implementation")
PREVIEW = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PREVIEW)


class PreviewTests(unittest.TestCase):
    """Exercise bundle validation, release assets, and draft-only failure handling."""

    def setUp(self):
        """Create one synthetic signed app and isolated output directory."""
        self.scratch = tempfile.TemporaryDirectory(prefix="dogr-preview-test-", dir="/tmp")
        self.root = Path(self.scratch.name)
        self.app = self.root / "Dogr.app"
        self.output = self.root / "output"
        self.version = "0.1.0"
        self.commit = "a" * 40
        # Record fake platform operations so tests can check signing and cleanup order.
        self.commands = []
        contents = self.app / "Contents"
        (contents / "MacOS").mkdir(parents=True)
        (contents / "Resources").mkdir()
        (contents / "MacOS/dogr-app").write_bytes(b"synthetic binary")
        (contents / "Resources/Dogr.icns").write_bytes(b"synthetic icon")
        self.info = {
            "CFBundleIdentifier": "dev.dogr.desktop",
            "CFBundleVersion": self.version,
            "DogrGitCommitFull": self.commit,
            "DogrBuildProfile": "release",
            "CFBundleIconFile": "Dogr",
            "LSMinimumSystemVersion": "12.0",
        }
        self.save_info()

    def tearDown(self):
        """Remove only the temporary directory owned by this test."""
        self.scratch.cleanup()

    def save_info(self):
        """Write the synthetic app's metadata for the next validation."""
        (self.app / "Contents/Info.plist").write_bytes(plistlib.dumps(self.info))

    def fake_package_command(self, *args):
        """Replace Apple tools with deterministic scratch-only file operations.

        Args:
            *args: The program and command arguments.

        Returns:
            The fake command's standard output.
        """
        self.commands.append(args)
        if args[:2] == ("lipo", "-archs"):
            return "arm64\n"
        if args[:2] == ("vtool", "-show-build"):
            return "platform MACOS\n    minos 12.0\n"
        if args[0] == "codesign":
            return ""
        if args[:3] == ("ditto", "-c", "-k"):
            source = Path(args[-2])
            with zipfile.ZipFile(args[-1], "w") as archive:
                for path in source.rglob("*"):
                    if path.is_file() and not path.is_symlink():
                        archive.write(path, path.relative_to(source).as_posix())
        elif args[0] == "ditto":
            shutil.copytree(args[1], args[2], symlinks=True)
        elif args[:2] == ("hdiutil", "create"):
            source = Path(args[args.index("-srcfolder") + 1])
            shutil.copytree(source, self.root / "dmg-contents", symlinks=True)
            Path(args[-1]).write_bytes(b"synthetic dmg")
        elif args[:2] == ("hdiutil", "attach"):
            mount = Path(args[args.index("-mountpoint") + 1])
            shutil.copytree(self.root / "dmg-contents", mount, dirs_exist_ok=True, symlinks=True)
        elif args[:2] not in (("hdiutil", "verify"), ("hdiutil", "detach"), ("unzip", "-tq")):
            raise AssertionError(f"unexpected command: {args}")
        return ""

    def make_package(self):
        """Create the test artifacts using simulated platform commands."""
        result = subprocess.CompletedProcess([], 0, stdout="", stderr="Signature=adhoc\n")
        with mock.patch.object(PREVIEW, "run", side_effect=self.fake_package_command), \
             mock.patch.object(PREVIEW.subprocess, "run", return_value=result), \
             mock.patch.object(PREVIEW, "checked_credits_page", return_value="<html>Notices</html>"):
            PREVIEW.package(self.app, self.output, self.version, self.commit)

    def test_rejects_invalid_metadata(self):
        """Asset and tag input cannot inject paths, commands, or incomplete commits."""
        for version, commit in (("../0.1.0", self.commit), (self.version, "a" * 6), (self.version, "Z" * 40)):
            with self.assertRaises(ValueError):
                PREVIEW.asset_names(version, commit)

    # TEST:tools/macos-preview.py[asset_names]
    def test_asset_names_keep_architectures_separate(self):
        """Each architecture gets distinct files and Universal output is not accepted."""
        arm = PREVIEW.asset_names(self.version, self.commit, "arm64")
        intel = PREVIEW.asset_names(self.version, self.commit, "x86_64")
        self.assertTrue(all("macos-arm64" in name for name in arm))
        self.assertTrue(all("macos-x86_64" in name for name in intel))
        self.assertTrue(set(arm).isdisjoint(intel))
        with self.assertRaisesRegex(ValueError, "unsupported package architecture"):
            PREVIEW.asset_names(self.version, self.commit, "universal")

    def test_rejects_wrong_bundle_identity(self):
        """Wrong commit, profile, icon, architecture, or signature fails before packaging."""
        for field, value in (("DogrGitCommitFull", "b" * 40), ("DogrBuildProfile", "debug"),
                             ("CFBundleIconFile", "")):
            original = self.info[field]
            self.info[field] = value
            self.save_info()
            with self.assertRaises(ValueError):
                PREVIEW.verify_app(self.app, self.version, self.commit)
            self.info[field] = original
        self.save_info()
        with mock.patch.object(PREVIEW, "run", return_value="x86_64\n"):
            with self.assertRaisesRegex(ValueError, "arm64"):
                PREVIEW.verify_app(self.app, self.version, self.commit)
        # The binary's minimum OS cannot be newer than the version in its Info.plist.
        with mock.patch.object(PREVIEW, "run", side_effect=["arm64\n", "minos 13.0\n"]):
            with self.assertRaisesRegex(ValueError, "newer macOS"):
                PREVIEW.verify_app(self.app, self.version, self.commit)
        identity = subprocess.CompletedProcess([], 0, stdout="", stderr="Authority=Developer ID\n")
        with mock.patch.object(PREVIEW, "run", side_effect=self.fake_package_command), \
             mock.patch.object(PREVIEW.subprocess, "run", return_value=identity):
            with self.assertRaisesRegex(ValueError, "ad-hoc"):
                PREVIEW.verify_app(self.app, self.version, self.commit)
        self.assertFalse(self.output.exists())

    def test_package_creates_verified_assets(self):
        """Package checksums match both formats and the notes warn about their signature."""
        self.make_package()
        dmg, archive = PREVIEW.asset_names(self.version, self.commit)
        self.assertEqual((self.output / dmg).read_bytes(), b"synthetic dmg")
        with zipfile.ZipFile(self.output / archive) as contents:
            page = b"<html>Notices</html>"
            self.assertEqual(contents.read("Third-Party-Notices.html"), page)
            self.assertEqual(contents.read("Dogr.app/Contents/Resources/Third-Party-Notices.html"), page)
        self.assertFalse((self.app / "Contents/Resources/Third-Party-Notices.html").exists())
        self.assertTrue(any(command[:4] == ("codesign", "--force", "--deep", "--sign") for command in self.commands))
        sums = (self.output / "SHA256SUMS").read_text()
        for name in (dmg, archive):
            self.assertIn(f"{PREVIEW.sha256(self.output / name)}  {name}\n", sums)
        notes = (self.output / "release-notes.md").read_text()
        self.assertIn("not notarized by Apple", notes)
        self.assertIn("Apple Silicon Macs only", notes)
        self.assertIn(self.commit, notes)

    def test_existing_output_is_not_replaced(self):
        """An existing artifact directory is left untouched rather than overwritten."""
        self.output.mkdir()
        marker = self.output / "keep"
        marker.write_text("owner data")
        with self.assertRaisesRegex(ValueError, "empty"):
            self.make_package()
        self.assertEqual(marker.read_text(), "owner data")

    def test_publication_rejects_stale_credits(self):
        """A direct publish call fails before GitHub when the notice review is stale."""
        with mock.patch.object(PREVIEW, "checked_credits_page", side_effect=ValueError("stale third-party credits")), \
             mock.patch.dict(os.environ, {"GH_TOKEN": "test-token"}), mock.patch.object(PREVIEW, "run") as command:
            with self.assertRaisesRegex(ValueError, "third-party credits"):
                PREVIEW.publish(self.output, self.version, self.commit, "1234", "1")
        command.assert_not_called()
        self.assertFalse(self.output.exists())

    def test_rejects_missing_packaged_credits(self):
        """Both download formats must contain the expected offline notices before publication."""
        self.make_package()
        dmg, archive = PREVIEW.asset_names(self.version, self.commit)
        identity = subprocess.CompletedProcess([], 0, stdout="", stderr="Signature=adhoc\n")
        with mock.patch.object(PREVIEW, "checked_credits_page", return_value="<html>Notices</html>"), \
             mock.patch.object(PREVIEW, "run", side_effect=self.fake_package_command), \
             mock.patch.object(PREVIEW.subprocess, "run", return_value=identity):
            PREVIEW.verify_packaged_credits(self.output / dmg, self.output / archive, self.version, self.commit)
            (self.root / "dmg-contents/Third-Party-Notices.html").write_text("changed")
            with self.assertRaisesRegex(ValueError, "DMG.*credits"):
                PREVIEW.verify_packaged_credits(self.output / dmg, self.output / archive, self.version, self.commit)
            self.assertEqual(self.commands[-1][:2], ("hdiutil", "detach"))
        with zipfile.ZipFile(self.output / archive, "w") as contents:
            contents.writestr("Third-Party-Notices.html", "changed")
        with mock.patch.object(PREVIEW, "checked_credits_page", return_value="<html>Notices</html>"), \
             mock.patch.object(PREVIEW, "run") as command:
            with self.assertRaisesRegex(ValueError, "ZIP.*credits"):
                PREVIEW.verify_packaged_credits(self.output / dmg, self.output / archive, self.version, self.commit)
        command.assert_not_called()

    def test_publication_rejects_uncredited_archive(self):
        """Fresh checksums cannot make an old archive without notices publishable."""
        self.make_package()
        dmg, archive = PREVIEW.asset_names(self.version, self.commit)
        with zipfile.ZipFile(self.output / archive, "w") as contents:
            contents.writestr("Dogr.app/Contents/Info.plist", "old app")
        (self.output / "SHA256SUMS").write_text("".join(
            f"{PREVIEW.sha256(self.output / name)}  {name}\n" for name in (dmg, archive)
        ))
        with mock.patch.object(PREVIEW, "checked_credits_page", return_value="<html>Notices</html>"), \
             mock.patch.dict(os.environ, {"GH_TOKEN": "test-token"}), mock.patch.object(PREVIEW, "run") as command:
            with self.assertRaisesRegex(ValueError, "ZIP.*credits"):
                PREVIEW.publish(self.output, self.version, self.commit, "1234", "1")
        command.assert_not_called()

    def test_publish_is_draft_until_downloads_match(self):
        """Only a verified download permits the unique prerelease to become public."""
        self.make_package()
        commands = []

        def gh(*args):
            """Simulate the remote draft and download into the requested scratch folder."""
            commands.append(args)
            if args[:3] == ("gh", "release", "view"):
                return json.dumps({"tagName": args[3], "isDraft": True, "isPrerelease": True,
                                   "assets": [{"name": name} for name in
                                              (*PREVIEW.asset_names(self.version, self.commit), "SHA256SUMS")]})
            if args[:3] == ("gh", "release", "download"):
                destination = Path(args[args.index("--dir") + 1])
                for name in (*PREVIEW.asset_names(self.version, self.commit), "SHA256SUMS"):
                    shutil.copyfile(self.output / name, destination / name)
            return ""

        # Exercise remote draft handling after the separate local credit checks pass.
        with mock.patch.object(PREVIEW, "check_publication_credits"), \
             mock.patch.object(PREVIEW, "verify_packaged_credits"), \
             mock.patch.dict(os.environ, {"GH_TOKEN": "test-token"}), mock.patch.object(PREVIEW, "run", side_effect=gh):
            tag = PREVIEW.publish(self.output, self.version, self.commit, "1234", "2")
        self.assertEqual(tag, "v0.1.0-arm64-preview.1234.2")
        self.assertEqual([c[2] for c in commands], ["create", "view", "download", "edit"])
        self.assertIn("--draft", commands[0])
        self.assertIn("--prerelease", commands[0])
        self.assertIn("--latest=false", commands[-1])
        self.assertIn("--draft=false", commands[-1])
        self.assertTrue(all("test-token" not in str(c) for c in commands))

    def test_bad_download_never_publishes_draft(self):
        """A missing or changed uploaded asset must never trigger the publish edit."""
        self.make_package()
        commands = []

        def gh(*args):
            """Return valid draft metadata but no downloaded assets."""
            commands.append(args)
            if args[:3] == ("gh", "release", "view"):
                return json.dumps({"tagName": args[3], "isDraft": True, "isPrerelease": True,
                                   "assets": [{"name": name} for name in
                                              (*PREVIEW.asset_names(self.version, self.commit), "SHA256SUMS")]})
            return ""

        # Exercise the remote failure after independent local credit checks pass.
        with mock.patch.object(PREVIEW, "check_publication_credits"), \
             mock.patch.object(PREVIEW, "verify_packaged_credits"), \
             mock.patch.dict(os.environ, {"GH_TOKEN": "test-token"}), mock.patch.object(PREVIEW, "run", side_effect=gh):
            with self.assertRaisesRegex(ValueError, "downloaded release asset"):
                PREVIEW.publish(self.output, self.version, self.commit, "1234", "1")
        self.assertEqual([c[2] for c in commands], ["create", "view", "download"])

    def test_non_prerelease_draft_is_never_published(self):
        """A draft missing the prerelease flag fails before downloads or publication."""
        self.make_package()
        commands = []

        def gh(*args):
            """Simulate a draft with the wrong prerelease flag."""
            commands.append(args)
            return json.dumps({"tagName": args[3], "isDraft": True, "isPrerelease": False, "assets": []})

        # Exercise the remote failure after independent local credit checks pass.
        with mock.patch.object(PREVIEW, "check_publication_credits"), \
             mock.patch.object(PREVIEW, "verify_packaged_credits"), \
             mock.patch.dict(os.environ, {"GH_TOKEN": "test-token"}), mock.patch.object(PREVIEW, "run", side_effect=gh):
            with self.assertRaisesRegex(ValueError, "draft metadata"):
                PREVIEW.publish(self.output, self.version, self.commit, "1234", "1")
        self.assertEqual([c[2] for c in commands], ["create", "view"])

    def test_tampered_local_checksum_fails_before_remote_mutation(self):
        """A changed local asset is rejected before any GitHub command is called."""
        self.make_package()
        dmg, _ = PREVIEW.asset_names(self.version, self.commit)
        (self.output / dmg).write_bytes(b"changed")
        # Simulate a completed credits review only within this failure-path test.
        with mock.patch.object(PREVIEW, "check_publication_credits"), \
             mock.patch.dict(os.environ, {"GH_TOKEN": "test-token"}), mock.patch.object(PREVIEW, "run") as command:
            with self.assertRaisesRegex(ValueError, "checksums"):
                PREVIEW.publish(self.output, self.version, self.commit, "1234", "1")
        command.assert_not_called()

    def test_invalid_run_or_missing_token_cannot_publish(self):
        """Bad run identifiers and absent credentials fail before remote mutation."""
        self.make_package()
        # Simulate a completed credits review only within this failure-path test.
        with mock.patch.object(PREVIEW, "check_publication_credits"), \
             mock.patch.dict(os.environ, {"GH_TOKEN": ""}), mock.patch.object(PREVIEW, "run") as command:
            with self.assertRaisesRegex(ValueError, "token"):
                PREVIEW.publish(self.output, self.version, self.commit, "1234", "1")
            with self.assertRaisesRegex(ValueError, "run identifier"):
                PREVIEW.publish(self.output, self.version, self.commit, "../bad", "1")
        command.assert_not_called()


class WorkflowTests(unittest.TestCase):
    """Keep the preview workflow opt-in, pinned, and separate from local installation."""

    def test_workflow_uses_guarded_pushes_and_pinned_actions(self):
        """A future workflow edit must retain the publication and credential safeguards."""
        workflow = SCRIPT.parent.parent / ".github/workflows/macos-arm64-preview.yml"
        text = workflow.read_text(encoding="utf-8")
        self.assertIn("publish/arm64-preview-*", text)
        self.assertIn("[publish-preview]", text)
        self.assertNotIn("HERDOGR_READ_TOKEN", text)
        self.assertNotIn("repository: mithyer/herdogr", text)
        self.assertIn("DOGR_PUBLISH_TOKEN", text)
        self.assertIn("test -s resources/strings.csv", text)
        self.assertIn("test -s resources/app-icon.svg", text)
        self.assertIn("test -s resources/themes/dogr.json", text)
        self.assertIn("python3 tools/macos-preview.py package", text)
        self.assertIn("python3 tools/macos-preview.py publish", text)
        # The private artifact survives the gate, but credentials and public release come after it.
        artifact = text.index("name: Save the preview for troubleshooting")
        credits = text.index("python3 tools/macos-preview.py check-credits")
        token = text.index("name: Check the publication credential")
        publish = text.index("name: Publish the verified preview")
        self.assertLess(artifact, credits)
        self.assertLess(credits, token)
        self.assertLess(token, publish)
        self.assertNotIn("python3 tools/release-macos.py", text)
        actions = re.findall(r"^\s*uses:\s*(\S+)", text, re.MULTILINE)
        self.assertEqual(len(actions), 3)
        self.assertTrue(all(re.fullmatch(r"[^@\s]+@[0-9a-f]{40}", action) for action in actions))


if __name__ == "__main__":
    unittest.main()
