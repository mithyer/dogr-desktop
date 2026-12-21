#!/usr/bin/env python3
"""Exercise the private Developer ID preview's safety and failure paths."""

import importlib.util
import json
import os
from pathlib import Path
import plistlib
import sys
import tempfile
import unittest
from unittest.mock import patch


# The helper's hyphenated name is a CLI filename rather than a Python module name.
_SPEC = importlib.util.spec_from_file_location("macos_notarized", Path(__file__).with_name("macos-notarized.py"))
assert _SPEC is not None and _SPEC.loader is not None
module = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(module)


# TEST:tools/macos-notarized.py[verify_signed_app,notarize,package,run,main]
class NotarizedTests(unittest.TestCase):
    """Check signing identity, Apple acceptance, operation ordering, and secret-safe errors."""

    # Prepare an isolated app and never inspect a real developer's key in unit tests.
    def setUp(self):
        """Create disposable input files for each test."""
        self.temp = tempfile.TemporaryDirectory(prefix="dogr-notarized-test-", dir="/tmp")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.app = self.root / "Dogr.app"
        (self.app / "Contents/Resources").mkdir(parents=True)
        (self.app / "Contents/MacOS").mkdir()
        (self.app / "Contents/Info.plist").write_bytes(plistlib.dumps({
            "CFBundleIdentifier": "dev.dogr.desktop", "CFBundleVersion": "0.1.0",
            "DogrGitCommitFull": "a" * 40, "DogrBuildProfile": "release", "LSMinimumSystemVersion": "12.0",
        }))
        self.keychain = self.root / "keychain"
        self.key = self.root / "key.p8"
        self.keychain.touch()
        self.key.touch()

    # A valid signature from a different developer must not pass this release's identity check.
    def test_rejects_unexpected_identity(self):
        """Reject an otherwise valid signature from the wrong developer team."""
        details = "Authority=Developer ID Application: Example (WRONGTEAM)\nTeamIdentifier=WRONGTEAM\nTimestamp=now\nCodeDirectory v=1 flags=0x10000(runtime)\n"
        def fake_run(*args):
            """Provide valid architecture and deployment target but an incorrect team."""
            return "arm64" if args[0] == "lipo" else "platform MACOS\nminos 12.0\n" if args[0] == "vtool" else details
        with patch.object(module, "run", side_effect=fake_run):
            with self.assertRaisesRegex(ValueError, "expected Developer ID"):
                module.verify_signed_app(self.app, "0.1.0", "a" * 40)

    # The required identity includes a timestamp and Hardened Runtime as well as the team.
    def test_accepts_expected_identity(self):
        """Accept the expected Developer ID, secure timestamp, and Hardened Runtime."""
        details = (f"Authority=Developer ID Application: Example ({module.TEAM_ID})\n"
                   f"TeamIdentifier={module.TEAM_ID}\nTimestamp=now\n"
                   "CodeDirectory v=1 flags=0x10000(runtime)\n")
        def fake_run(*args):
            """Provide a valid architecture, deployment target, and signature."""
            return "arm64" if args[0] == "lipo" else "platform MACOS\nminos 12.0\n" if args[0] == "vtool" else details
        with patch.object(module, "run", side_effect=fake_run):
            module.verify_signed_app(self.app, "0.1.0", "a" * 40)

    # TEST:tools/macos-notarized.py[verify_signed_app]
    def test_signature_accepts_only_requested_thin_architecture(self):
        """Each distribution accepts its own slice and rejects a combined or mismatched binary."""
        details = (f"Authority=Developer ID Application: Example ({module.TEAM_ID})\n"
                   f"TeamIdentifier={module.TEAM_ID}\nTimestamp=now\n"
                   "CodeDirectory v=1 flags=0x10000(runtime)\n")
        for arch in ("arm64", "x86_64"):
            with self.subTest(arch=arch):
                calls = []
                def fake_run(*args):
                    """Simulate the requested slice while recording its signature check."""
                    calls.append(args)
                    return arch if args[0] == "lipo" else "platform MACOS\nminos 12.0\n" if args[0] == "vtool" else details
                with patch.object(module, "run", side_effect=fake_run):
                    module.verify_signed_app(self.app, "0.1.0", "a" * 40, architecture=arch)
                self.assertEqual({args[args.index("--architecture") + 1] for args in calls if "--architecture" in args}, {arch})
                for actual in ("arm64 x86_64", "x86_64" if arch == "arm64" else "arm64"):
                    with patch.object(module, "run", return_value=actual):
                        with self.assertRaisesRegex(ValueError, "architectures"):
                            module.verify_signed_app(self.app, "0.1.0", "a" * 40, architecture=arch)

    # Upload success alone is not Apple acceptance.
    def test_requires_apple_acceptance(self):
        """Accept only a completed notarization response with a submission identifier."""
        for response in ({"status": "In Progress", "id": "abc"}, {"status": "Accepted"}, {}):
            with self.subTest(response=response), patch.object(module, "run", return_value=json.dumps(response)):
                with self.assertRaises(ValueError):
                    module.notarize(self.root / "app.zip", self.key, "KEY", "ISSUER")
        with patch.object(module, "run", return_value=json.dumps({"status": "Accepted", "id": "abc"})):
            module.notarize(self.root / "app.zip", self.key, "KEY", "ISSUER")

    # Credentials must never appear in an exception, even if an external tool fails.
    def test_command_failure_does_not_echo_arguments(self):
        """Hide command arguments and stderr when a subprocess fails."""
        with patch.object(module.subprocess, "run") as proc:
            proc.return_value.returncode = 1
            proc.return_value.stderr = "private information"
            with self.assertRaises(RuntimeError) as error:
                module.run("signer", "sensitive argument")
            self.assertNotIn("sensitive", str(error.exception))
            self.assertNotIn("private", str(error.exception))

    # The notarized app must be stapled before packaging; the DMG gets its own notarization.
    def test_package_order(self):
        """Create artifacts only after the app and disk image are both accepted and stapled."""
        calls = []
        output = self.root / "output"
        def fake_run(*args):
            calls.append(args)
            if args[0] == "ditto" and args[1] == str(self.app):
                import shutil
                shutil.copytree(self.app, Path(args[2]))
            if args[:2] == ("hdiutil", "create"):
                Path(args[-1]).touch()
            if args[:3] == ("ditto", "-c", "-k"):
                Path(args[-1]).touch()
            return ""
        def fake_notary(path, key, key_id, issuer):
            calls.append(("notarize", str(path)))
        with patch.object(module.preview, "verify_app"), patch.object(module.preview, "checked_credits_page", return_value="notices"), \
             patch.object(module, "verify_signed_app"), patch.object(module, "notarize", side_effect=fake_notary), \
             patch.object(module, "run", side_effect=fake_run):
            module.package(self.app, output, "0.1.0", "a" * 40, "identity", self.keychain, self.key, "KEY", "ISSUER")
        operations = [call[0:2] for call in calls]
        first_submission = next(i for i, op in enumerate(operations) if op[0] == "notarize")
        first_staple = next(i for i, op in enumerate(operations) if op == ("xcrun", "stapler"))
        image_creation = next(i for i, op in enumerate(operations) if op == ("hdiutil", "create"))
        second_submission = [i for i, op in enumerate(operations) if op[0] == "notarize"][1]
        self.assertLess(first_submission, first_staple)
        self.assertLess(first_staple, image_creation)
        self.assertLess(image_creation, second_submission)
        self.assertTrue((output / "SHA256SUMS").is_file())

    # TEST:tools/macos-notarized.py[package]
    def test_intel_rejects_wrong_input_before_signing(self):
        """A mismatched Intel input must fail before signing or output creation."""
        with patch.object(module.preview, "verify_app", side_effect=ValueError("metadata")) as verify, \
             patch.object(module, "run") as run:
            with self.assertRaisesRegex(ValueError, "metadata"):
                module.package(self.app, self.root / "out", "0.1.0", "a" * 40, "identity", self.keychain,
                               self.key, "KEY", "ISSUER", architecture="x86_64")
        verify.assert_called_once_with(self.app, "0.1.0", "a" * 40, architecture="x86_64")
        run.assert_not_called()
        self.assertFalse((self.root / "out").exists())

    # TEST:tools/macos-notarized.py[package]
    def test_intel_package_keeps_a_separate_thin_binary(self):
        """An Intel package uses its own input, credits, name, and release notes without merging."""
        import shutil
        binary = self.app / "Contents/MacOS/dogr-app"
        binary.write_text("intel")
        calls = []
        def fake_run(*args):
            """Simulate tools and materialize only files the package logic needs."""
            calls.append(args)
            if args[0] == "ditto" and args[1] == str(self.app):
                shutil.copytree(self.app, Path(args[2]))
            if args[:2] == ("hdiutil", "create") or args[:3] == ("ditto", "-c", "-k"):
                Path(args[-1]).touch()
            return ""
        with patch.object(module.preview, "verify_app") as verify, \
             patch.object(module.preview, "checked_credits_page", return_value="notices") as credits, \
             patch.object(module, "verify_signed_app") as signed, patch.object(module, "notarize"), \
             patch.object(module, "run", side_effect=fake_run):
            module.package(self.app, self.root / "out", "0.1.0", "a" * 40, "identity", self.keychain,
                           self.key, "KEY", "ISSUER", architecture="x86_64")
        verify.assert_called_once_with(self.app, "0.1.0", "a" * 40, architecture="x86_64")
        credits.assert_called_once_with(include_intel=True)
        self.assertTrue(all(call.args[-1] == "x86_64" for call in signed.call_args_list))
        self.assertFalse(any(c[:2] == ("lipo", "-create") for c in calls))
        self.assertEqual(binary.read_text(), "intel")
        self.assertTrue((self.root / "out" / ("Dogr-0.1.0-" + "a" * 12 + "-macos-x86_64.dmg")).is_file())
        notes = (self.root / "out/release-notes.md").read_text()
        self.assertIn("for Intel Macs", notes)
        self.assertIn("not yet been tested on an Intel Mac", notes)
        self.assertNotIn("Apple Silicon", notes)

    # TEST:tools/macos-notarized.py[package]
    def test_preview_display_version_labels_assets_and_notes(self):
        """A preview display_version labels the DMG, ZIP and release notes while Info.plist keeps the plain version."""
        import shutil

        def fake_run(*args):
            """Simulate Apple tools while recording packaged files."""
            if args[0] == "ditto" and args[1] == str(self.app):
                shutil.copytree(self.app, Path(args[2]))
            if args[:2] == ("hdiutil", "create") or args[:3] == ("ditto", "-c", "-k"):
                Path(args[-1]).touch()
            return ""

        out = self.root / "preview-out"
        with patch.object(module.preview, "verify_app"), \
             patch.object(module.preview, "checked_credits_page", return_value="notices"), \
             patch.object(module, "verify_signed_app"), patch.object(module, "notarize"), \
             patch.object(module, "run", side_effect=fake_run):
            module.package(self.app, out, "0.1.0", "a" * 40, "identity", self.keychain,
                           self.key, "KEY", "ISSUER", display_version="0.1.0-preview.2")
        self.assertTrue((out / ("Dogr-0.1.0-preview.2-" + "a" * 12 + "-macos-arm64.dmg")).is_file())
        self.assertTrue((out / ("Dogr-0.1.0-preview.2-" + "a" * 12 + "-macos-arm64.zip")).is_file())
        notes = (out / "release-notes.md").read_text()
        self.assertIn("Version: `0.1.0-preview.2`", notes)

    # Signing credentials are exposed only after build and never to a public-release step.
    def test_workflow_stays_private(self):
        """Check the separate workflow is gated, read-only, pinned, and never publishes."""
        workflow = (Path(__file__).resolve().parent.parent / ".github/workflows/macos-arm64-notarized-test.yml").read_text()
        self.assertIn("publish/arm64-notarized-*", workflow)
        self.assertIn("[notarize-preview-test]", workflow)
        self.assertIn("contents: read", workflow)
        self.assertNotIn("DOGR_PUBLISH_TOKEN", workflow)
        self.assertNotIn("gh release", workflow)
        self.assertLess(workflow.index("cargo build --release"), workflow.index("python3 tools/macos-preview.py check-credits"))
        self.assertLess(workflow.index("python3 tools/macos-preview.py check-credits"), workflow.index("Sign and notarize private test"))
        self.assertIn("persist-credentials: false", workflow)
        self.assertIn("trap cleanup EXIT", workflow)
        # The cloud signing diagnostic proved the temporary keychain must be in the search list.
        self.assertIn('"list-keychains", "-d", "user", "-s", k, *p', workflow)
        self.assertIn('"list-keychains", "-d", "user", "-s", *p', workflow)
        for action in ("d23441a48e516b6c34aea4fa41551a30e30af803",
                       "ece7cb06caefa5fff74198d8649806c4678c61a1",
                       "ea165f8d65b6e75b540449e92b4886f43607fa02"):
            self.assertIn(action, workflow)

    # Missing CI credentials must fail before any signing or network operation.
    def test_cli_requires_credentials(self):
        """Refuse a CLI invocation without complete credentials."""
        args = ["macos-notarized.py", "--app", str(self.app), "--output", str(self.root / "out"),
                "--version", "0.1.0", "--commit", "a" * 40]
        with patch.dict(os.environ, {}, clear=True), patch.object(sys, "argv", args):
            with self.assertRaises(SystemExit):
                module.main()


if __name__ == "__main__":
    unittest.main()
