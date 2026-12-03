#!/usr/bin/env python3
"""Exercise configurable publishing without signing, publishing, or real credentials."""

import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock
import zipfile


# Load the command as a module so no real release can be created by these tests.
_SPEC = importlib.util.spec_from_file_location("publish_macos", Path(__file__).with_name("publish-macos.py"))
assert _SPEC is not None and _SPEC.loader is not None
publish = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(publish)


# TEST:tools/publish-macos.py[load_config,package,verify_zip_paths,publish]
class PublishTests(unittest.TestCase):
    """Check configuration, secret handling and draft-first publication."""

    # TEST:tools/publish-macos.py[load_config]
    def test_config_rejects_secret_fields(self):
        """Only the documented non-secret publish fields are accepted."""
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            path = Path(temp) / "settings.json"
            settings = {"repository": "owner/releases", "target_branch": "main", "team_id": "ABCDEFGHIJ",
                        "prerelease": True, "latest": False}
            path.write_text(json.dumps({"publish": settings}), encoding="utf-8")
            self.assertEqual(publish.load_config(path), settings)
            settings["private_key"] = "not-a-real-key"
            path.write_text(json.dumps({"publish": settings}), encoding="utf-8")
            with self.assertRaises(ValueError):
                publish.load_config(path)

    # TEST:tools/publish-macos.py[load_config]
    def test_config_rejects_invalid_release_flags(self):
        """A prerelease cannot accidentally become GitHub's latest stable release."""
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            path = Path(temp) / "settings.json"
            path.write_text(json.dumps({"publish": {"repository": "owner/releases", "target_branch": "main",
                                                   "team_id": "ABCDEFGHIJ", "prerelease": True,
                                                   "latest": True}}), encoding="utf-8")
            with self.assertRaises(ValueError):
                publish.load_config(path)

    # TEST:tools/publish-macos.py[package]
    def test_package_reads_credentials_from_environment(self):
        """Signing passes transient environment values to the existing packaging helper."""
        env = {"DOGR_SIGN_IDENTITY": "test identity", "DOGR_SIGN_KEYCHAIN": "/tmp/test.keychain",
               "ASC_KEY_PATH": "/tmp/test.p8", "ASC_KEY_ID": "test-key-id", "ASC_ISSUER_ID": "test-issuer"}
        with mock.patch.dict(os.environ, env, clear=True), mock.patch.object(publish.signed, "package") as helper:
            publish.package({"team_id": "ABCDEFGHIJ"}, Path("app"), Path("output"), "1.0.0", "a" * 40)
        helper.assert_called_once_with(Path("app"), Path("output"), "1.0.0", "a" * 40, "test identity",
                                       Path("/tmp/test.keychain"), Path("/tmp/test.p8"), "test-key-id",
                                       "test-issuer", "ABCDEFGHIJ", architecture="arm64")

    # TEST:tools/publish-macos.py[package]
    def test_package_forwards_separate_intel_architecture(self):
        """Intel packaging forwards one app and its architecture, without merging inputs."""
        env = {"DOGR_SIGN_IDENTITY": "test identity", "DOGR_SIGN_KEYCHAIN": "/tmp/test.keychain",
               "ASC_KEY_PATH": "/tmp/test.p8", "ASC_KEY_ID": "test-key-id", "ASC_ISSUER_ID": "test-issuer"}
        with mock.patch.dict(os.environ, env, clear=True), mock.patch.object(publish.signed, "package") as helper:
            publish.package({"team_id": "ABCDEFGHIJ"}, Path("intel"), Path("out"), "1.0.0", "a" * 40, "x86_64")
        self.assertEqual(helper.call_args.args[0], Path("intel"))
        self.assertEqual(helper.call_args.kwargs, {"architecture": "x86_64"})

    # TEST:tools/publish-macos.py[verify_zip_paths]
    def test_rejects_unsafe_archive(self):
        """Parent-directory ZIP paths are rejected before extraction."""
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            archive = Path(temp) / "unsafe.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("../outside", "bad")
            with self.assertRaises(ValueError):
                publish.verify_zip_paths(archive)

    # TEST:tools/publish-macos.py[publish]
    def test_publication_checks_assets_before_network(self):
        """No GitHub request is made if signed package verification fails."""
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            root = Path(temp)
            for name in (*publish.signed.preview.asset_names("1.0.0", "a" * 40), "SHA256SUMS", "release-notes.md"):
                (root / name).write_text("invalid", encoding="utf-8")
            with (mock.patch.dict(os.environ, {"GH_TOKEN": "not-a-real-token"}, clear=True),
                  mock.patch.object(publish, "verify_assets", side_effect=ValueError("invalid")) as verify,
                  mock.patch.object(publish.signed, "run") as run):
                with self.assertRaises(ValueError):
                    publish.publish({}, root, "1.0.0", "a" * 40, "v1")
            verify.assert_called_once()
            run.assert_not_called()

    # TEST:tools/publish-macos.py[publish]
    def test_draft_is_verified_before_publication(self):
        """The draft is published only after every downloaded asset matches."""
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            root = Path(temp)
            files = [root / name for name in (*publish.signed.preview.asset_names("1.0.0", "a" * 40), "SHA256SUMS")]
            for item in files:
                item.write_text(item.name, encoding="utf-8")
            (root / "release-notes.md").write_text("test notes", encoding="utf-8")
            config = {"repository": "owner/releases", "target_branch": "main", "team_id": "ABCDEFGHIJ",
                      "prerelease": True, "latest": False}
            calls = []
            uploaded = {}

            # Simulate GitHub and overwrite the original output after the snapshot is made.
            def fake_run(*args):
                """Record a fake GitHub operation and return its requested result."""
                calls.append(args[2])
                self.assertEqual(args[args.index("--repo") + 1], "github.com/owner/releases")
                self.assertNotIn("not-a-real-token", args)
                if args[2] == "create":
                    for path in args[4:7]:
                        uploaded[Path(path).name] = Path(path).read_bytes()
                    files[0].write_text("replaced by a later build", encoding="utf-8")
                if args[2] == "view":
                    return json.dumps({"tagName": "v1", "isDraft": "edit" not in calls, "isPrerelease": True,
                                       "assets": [{"name": item.name} for item in files]})
                if args[2] == "download":
                    destination = Path(args[args.index("--dir") + 1])
                    for name, content in uploaded.items():
                        (destination / name).write_bytes(content)
                return ""

            with (mock.patch.dict(os.environ, {"GH_TOKEN": "not-a-real-token"}, clear=True),
                  mock.patch.object(publish, "verify_assets", side_effect=lambda _c, path, _v, _s, _a: [path / p.name for p in files]),
                  mock.patch.object(publish.signed, "run", side_effect=fake_run)):
                self.assertEqual(publish.publish(config, root, "1.0.0", "a" * 40, "v1"), "v1")
            self.assertEqual(calls, ["create", "view", "download", "edit", "view"])

    # TEST:tools/publish-macos.py[publish]
    def test_corrupt_download_leaves_draft(self):
        """A mismatched downloaded asset prevents the public release edit."""
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            root = Path(temp)
            files = [root / name for name in (*publish.signed.preview.asset_names("1.0.0", "a" * 40), "SHA256SUMS")]
            for item in files:
                item.write_text(item.name, encoding="utf-8")
            (root / "release-notes.md").write_text("test notes", encoding="utf-8")
            config = {"repository": "owner/releases", "target_branch": "main", "team_id": "ABCDEFGHIJ",
                      "prerelease": True, "latest": False}
            calls = []

            # Return the expected draft but intentionally alter the downloaded bytes.
            def fake_run(*args):
                """Simulate a corrupt download without contacting GitHub."""
                calls.append(args[2])
                if args[2] == "view":
                    return json.dumps({"tagName": "v1", "isDraft": True, "isPrerelease": True,
                                       "assets": [{"name": item.name} for item in files]})
                if args[2] == "download":
                    destination = Path(args[args.index("--dir") + 1])
                    for item in files:
                        (destination / item.name).write_text("corrupt", encoding="utf-8")
                return ""

            with (mock.patch.dict(os.environ, {"GH_TOKEN": "not-a-real-token"}, clear=True),
                  mock.patch.object(publish, "verify_assets", side_effect=lambda _c, path, _v, _s, _a: [path / p.name for p in files]),
                  mock.patch.object(publish.signed, "run", side_effect=fake_run)):
                with self.assertRaises(ValueError):
                    publish.publish(config, root, "1.0.0", "a" * 40, "v1")
            self.assertEqual(calls, ["create", "view", "download"])


if __name__ == "__main__":
    unittest.main()
