#!/usr/bin/env python3
"""Exercise configurable publishing without signing, publishing, or real credentials."""

import base64
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
import tomllib
import unittest
from unittest import mock
import zipfile


# Load the command as a module so no real release can be created by these tests.
_SPEC = importlib.util.spec_from_file_location("desktop_publish", Path(__file__).with_name("desktop-publish.py"))
assert _SPEC is not None and _SPEC.loader is not None
publish = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(publish)


# TEST:tools/desktop-publish.py[load_config,package,verify_zip_paths,publish]
class PublishTests(unittest.TestCase):
    """Check configuration, secret handling and draft-first publication."""

    # Capture the attempted feed write even when a rejected release interrupts the helper.
    last_api: mock.MagicMock

    # TEST:tools/desktop-publish.py[package_targets,verify_targets]
    def test_windows_uses_only_windows_packager(self):
        """Windows-only packaging requires no macOS signing tools and never publishes by default."""
        target = "windows-x86_64"
        with (mock.patch.object(publish.windows_package, "package") as build,
              mock.patch.object(publish.windows_package, "verify_assets") as verify,
              mock.patch.object(publish, "package") as mac, mock.patch.object(publish, "publish_targets") as release):
            publish.package_targets({}, {target: Path("app.exe")}, Path("out"), "0.2.0", "a" * 40,
                                    [target], publish_directly=False, tag="", grouped=True)
            publish.verify_targets({}, Path("out"), "0.2.0", "a" * 40, [target], True)
        build.assert_called_once_with(publish.REPO, Path("app.exe"), Path("out") / target, "0.2.0", "a" * 40)
        verify.assert_called_once_with(publish.REPO, Path("out") / target, "0.2.0", "a" * 40)
        mac.assert_not_called()
        release.assert_not_called()

    # TEST:tools/desktop-publish.py[check_publish_selection,publish_targets]
    def test_windows_is_never_the_latest_release(self):
        """The unsigned Windows package may not be marked latest, whatever else is selected."""
        targets = ["macos-arm64", "windows-x86_64"]
        asked_latest = {"prerelease": False, "latest": True}
        with mock.patch.object(publish, "publish") as release:
            with self.assertRaisesRegex(ValueError, "cannot be marked latest"):
                publish.publish_targets(asked_latest, Path("out"), "0.2.0", "a" * 40, targets, "test", True)
            release.assert_not_called()
        # Stable settings are fine with Windows: only the macOS targets are stable then (next test).
        publish.check_publish_selection({"prerelease": False, "latest": False}, targets)
        publish.check_publish_selection({"prerelease": True, "latest": False}, targets)

    # TEST:tools/desktop-publish.py[release_is_preview,writes_small_file,publish_targets,publish_feed,publish_staged,feed_document]
    def test_windows_is_always_a_pre_release_and_gets_a_download_file(self):
        """One run can make macOS stable and Windows a preview; Windows gets a download file, not an update file."""
        windows = "windows-x86_64"
        base = {"repository": "owner/releases", "target_branch": "main", "team_id": "ABCDEFGHIJ", "latest": False}
        stable, preview = {**base, "prerelease": False}, {**base, "prerelease": True}
        self.assertEqual([publish.release_is_preview(stable, t) for t in ("macos-arm64", windows)], [False, True])
        self.assertTrue(publish.release_is_preview(preview, "macos-arm64"))
        self.assertEqual([publish.writes_small_file(stable, t) for t in ("macos-x86_64", windows)], [True, True])
        self.assertEqual([publish.writes_small_file(preview, t) for t in ("macos-x86_64", windows)], [False, True])
        self.assertEqual((publish.small_file_folder(windows), publish.small_file_folder("macos-arm64")),
                         ("download", "update"))

        # A mixed run: the stable macOS releases write update files, Windows writes its download file, and every
        # file's version is checked before the first release is public.
        targets = ["macos-arm64", "macos-x86_64", windows]
        events = []

        def run(config, existing=None):
            """Publish the three targets with every outside step replaced by a recorder.

            `existing` maps a target to the small file already in the public repository.
            """
            events.clear()

            def fake_read(_config, target):
                """Record a read of a small file and answer with the given current document."""
                events.append(("read", target))
                return (existing or {}).get(target), "s"

            with (mock.patch.object(publish, "verify_targets"),
                  mock.patch.object(publish, "read_feed", side_effect=fake_read),
                  mock.patch.object(publish, "publish", side_effect=lambda _c, _p, _v, _s, tag, _a: tag),
                  mock.patch.object(publish, "publish_feed", side_effect=lambda _c, t, *_a: events.append(("file", t)))):
                publish.publish_targets(config, Path("/tmp/out"), "1.0.0", "a" * 40, targets, "v1", True)

        run(stable)
        self.assertEqual(events, [("read", "macos-arm64"), ("read", "macos-x86_64"), ("read", windows),
                                  ("file", "macos-arm64"), ("file", "macos-x86_64"), ("file", windows)])
        # With preview settings only Windows keeps a file.
        run(preview)
        self.assertEqual(events, [("read", windows), ("file", windows)])
        # An old Windows download file that is not older stops everything before any release is public.
        with self.assertRaisesRegex(ValueError, "download file of windows-x86_64 already offers"):
            run(stable, existing={windows: {"version": "1.0.0"}})
        self.assertNotIn(("file", "macos-arm64"), events)

        # The Windows release is a GitHub pre-release even with stable settings, and never the latest.
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            root = Path(temp)
            name = publish.windows_package.asset_name("1.0.0", "a" * 40)
            files = [root / name, root / "SHA256SUMS"]
            for item in files:
                item.write_text(item.name, encoding="utf-8")
            (root / "release-notes.md").write_text("test notes", encoding="utf-8")
            calls, created, uploaded = [], [], {}

            def fake_gh(*args):
                """Record a fake GitHub operation; the release is shown as a draft until the edit."""
                calls.append(args[2])
                if args[2] == "create":
                    created.extend(args)
                    for path in args[4:6]:
                        uploaded[Path(path).name] = Path(path).read_bytes()
                if args[2] == "view":
                    return json.dumps({"tagName": "v1", "isDraft": "edit" not in calls, "isPrerelease": True,
                                       "assets": [{"name": item.name} for item in files]})
                if args[2] == "download":
                    for file_name, content in uploaded.items():
                        (Path(args[args.index("--dir") + 1]) / file_name).write_bytes(content)
                return ""

            with (mock.patch.dict(os.environ, {"GH_TOKEN": "not-a-real-token"}, clear=True),
                  mock.patch.object(publish, "verify_assets", side_effect=lambda _c, path, _v, _s, _a: [path / f.name for f in files]),
                  mock.patch.object(publish.signed, "run", side_effect=fake_gh)):
                self.assertEqual(publish.publish_staged(stable, root, "1.0.0", "a" * 40, "v1", windows), "v1")
            self.assertIn("--prerelease", created)
            self.assertIn("--latest=false", created)
            self.assertEqual(calls, ["create", "view", "download", "edit", "view"])

            # Its download file names only the ZIP, lives in `download/`, and needs a public pre-release.
            (root / name).write_bytes(b"zip")

            def view(**changes):
                """The answer of `gh release view` for the good Windows release, with some fields changed."""
                data = {"tagName": "v1", "isDraft": False, "isPrerelease": True, "assets": [{"name": name}]}
                return json.dumps({**data, **changes})

            def write(config, answer, target=windows):
                """Run publish_feed against a pretend GitHub and return the mocked write."""
                with (mock.patch.object(publish.signed, "run", return_value=answer),
                      mock.patch.object(publish, "read_feed", return_value=(None, None)),
                      mock.patch.object(publish, "github_api") as api):
                    try:
                        publish.publish_feed(config, target, "1.0.0", "a" * 40, "v1", root, "2026-12-05T10:00:00Z")
                    finally:
                        self.last_api = api
                return self.last_api

            method, endpoint, payload = write(stable, view()).call_args.args
            self.assertEqual((method, endpoint), ("PUT", "repos/owner/releases/contents/download/windows-x86_64.json"))
            document = json.loads(base64.b64decode(payload["content"]))
            self.assertEqual((document["target"], document["version"], document["tag"]), (windows, "1.0.0", "v1"))
            self.assertEqual(document["zip"]["name"], name)
            self.assertNotIn("dmg", document)
            # Preview settings write the same file; a draft, a stable-marked release or a missing ZIP writes nothing.
            write(preview, view())
            for answer in (view(isDraft=True), view(isPrerelease=False), view(assets=[]), view(tagName="other")):
                with self.subTest(answer=answer), self.assertRaises(ValueError):
                    write(stable, answer)
                self.last_api.assert_not_called()
            # A macOS preview still never writes an update file.
            with self.assertRaisesRegex(ValueError, "only for a stable release"):
                write(preview, view(), "macos-arm64")

    # TEST:tools/desktop-publish.py[load_config]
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

    # TEST:tools/desktop-publish.py[load_config]
    def test_config_rejects_invalid_release_flags(self):
        """A prerelease cannot accidentally become GitHub's latest stable release."""
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            path = Path(temp) / "settings.json"
            path.write_text(json.dumps({"publish": {"repository": "owner/releases", "target_branch": "main",
                                                   "team_id": "ABCDEFGHIJ", "prerelease": True,
                                                   "latest": True}}), encoding="utf-8")
            with self.assertRaises(ValueError):
                publish.load_config(path)

    # TEST:tools/desktop-publish.py[package]
    def test_package_reads_credentials_from_environment(self):
        """Signing passes transient environment values to the existing packaging helper."""
        env = {"DOGR_SIGN_IDENTITY": "test identity", "DOGR_SIGN_KEYCHAIN": "/tmp/test.keychain",
               "ASC_KEY_PATH": "/tmp/test.p8", "ASC_KEY_ID": "test-key-id", "ASC_ISSUER_ID": "test-issuer"}
        with mock.patch.dict(os.environ, env, clear=True), mock.patch.object(publish.signed, "package") as helper:
            publish.package({"team_id": "ABCDEFGHIJ"}, Path("app"), Path("output"), "1.0.0", "a" * 40)
        helper.assert_called_once_with(Path("app"), Path("output"), "1.0.0", "a" * 40, "test identity",
                                       Path("/tmp/test.keychain"), Path("/tmp/test.p8"), "test-key-id",
                                       "test-issuer", "ABCDEFGHIJ", architecture="arm64")

    # TEST:tools/desktop-publish.py[package]
    def test_package_forwards_separate_intel_architecture(self):
        """Intel packaging forwards one app and its architecture, without merging inputs."""
        env = {"DOGR_SIGN_IDENTITY": "test identity", "DOGR_SIGN_KEYCHAIN": "/tmp/test.keychain",
               "ASC_KEY_PATH": "/tmp/test.p8", "ASC_KEY_ID": "test-key-id", "ASC_ISSUER_ID": "test-issuer"}
        with mock.patch.dict(os.environ, env, clear=True), mock.patch.object(publish.signed, "package") as helper:
            publish.package({"team_id": "ABCDEFGHIJ"}, Path("intel"), Path("out"), "1.0.0", "a" * 40, "x86_64")
        self.assertEqual(helper.call_args.args[0], Path("intel"))
        self.assertEqual(helper.call_args.kwargs, {"architecture": "x86_64"})

    # TEST:tools/desktop-publish.py[verify_zip_paths]
    def test_rejects_unsafe_archive(self):
        """Parent-directory ZIP paths are rejected before extraction."""
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            archive = Path(temp) / "unsafe.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("../outside", "bad")
            with self.assertRaises(ValueError):
                publish.verify_zip_paths(archive)

    # TEST:tools/desktop-publish.py[publish]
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

    # TEST:tools/desktop-publish.py[publish]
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

    # TEST:tools/desktop-publish.py[publish]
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

    # TEST:tools/desktop-publish.py[parse_targets]
    def test_targets_accept_platform_combinations_and_reject_duplicates(self):
        """Targets name both the platform and architecture without merging packages."""
        self.assertEqual(publish.parse_targets("macos-arm64,macos-x86_64"), ["macos-arm64", "macos-x86_64"])
        self.assertEqual(publish.parse_targets("arm64"), ["macos-arm64"])
        for value in ("macos-arm64,arm64", "linux-x86_64", "macos-arm64,", ""):
            with self.subTest(value=value), self.assertRaises(ValueError):
                publish.parse_targets(value)

    # TEST:tools/desktop-publish.py[app_inputs]
    def test_multiple_targets_require_a_matching_app_for_each(self):
        """A multi-target local build cannot silently use the same app for both targets."""
        targets = ["macos-arm64", "macos-x86_64"]
        self.assertEqual(publish.app_inputs(["macos-arm64=/tmp/arm.app", "macos-x86_64=/tmp/intel.app"], targets),
                         {"macos-arm64": Path("/tmp/arm.app"), "macos-x86_64": Path("/tmp/intel.app")})
        for values in (["/tmp/app"], ["macos-arm64=/tmp/app"],
                       ["macos-arm64=/tmp/a", "arm64=/tmp/b"]):
            with self.subTest(values=values), self.assertRaises(ValueError):
                publish.app_inputs(values, targets)
        self.assertEqual(publish.app_inputs(["/tmp/single=app"], ["macos-arm64"]),
                         {"macos-arm64": Path("/tmp/single=app")})

    # TEST:tools/desktop-publish.py[package_targets]
    def test_multi_target_package_verifies_every_target_before_publication(self):
        """No release starts until every independent package has passed verification."""
        targets = ["macos-arm64", "macos-x86_64"]
        apps = {target: Path("/tmp") / target for target in targets}
        events = []
        with (mock.patch.object(publish, "package", side_effect=lambda _c, app, *_a: events.append(("package", app.name))),
              mock.patch.object(publish, "verify_assets", side_effect=lambda _c, path, *_a: events.append(("verify", path.name))),
              mock.patch.object(publish, "publish", side_effect=lambda _c, path, _v, _s, tag, _a: events.append(("publish", path.name, tag)))):
            publish.package_targets({"prerelease": True}, apps, Path("/tmp/out"), "1.0.0", "a" * 40, targets, True, "v1", True)
        self.assertEqual(events, [("package", "macos-arm64"), ("package", "macos-x86_64"),
                                  ("verify", "macos-arm64"), ("verify", "macos-x86_64"),
                                  ("publish", "macos-arm64", "v1-macos-arm64"),
                                  ("publish", "macos-x86_64", "v1-macos-x86_64")])

    # TEST:tools/desktop-publish.py[publish_targets]
    def test_multi_target_verification_failure_never_publishes(self):
        """A failed later target cannot expose an earlier package as a release."""
        targets = ["macos-arm64", "macos-x86_64"]
        with (mock.patch.object(publish, "verify_assets", side_effect=[[], ValueError("bad Intel package")]),
              mock.patch.object(publish, "publish") as create):
            with self.assertRaises(ValueError):
                publish.publish_targets({}, Path("/tmp/out"), "1.0.0", "a" * 40, targets, "v1", True)
        create.assert_not_called()

    # TEST:tools/desktop-publish.py[output_directory,release_tag]
    def test_legacy_single_target_and_multi_target_outputs(self):
        """Legacy single-target paths and explicit tags stay compatible."""
        self.assertEqual(publish.output_directory(Path("/tmp/out"), "macos-arm64", False), Path("/tmp/out"))
        self.assertEqual(publish.output_directory(Path("/tmp/out"), "macos-arm64", True), Path("/tmp/out/macos-arm64"))
        self.assertEqual(publish.release_tag("v1", "macos-arm64", False), "v1")
        self.assertEqual(publish.release_tag("v1", "macos-arm64", True), "v1-macos-arm64")

    # TEST:tools/desktop-publish.py[dispatch_github]
    def test_github_dispatch_carries_only_nonsecret_inputs_and_returns_run(self):
        """The remote request pins the commit and never transmits local signing secrets."""
        config = {"repository": "owner/releases", "target_branch": "main", "team_id": "ABCDEFGHIJ",
                  "prerelease": True, "latest": False}
        responses = [json.dumps({"sha": "a" * 40}), json.dumps({"state": "active"}),
                     json.dumps({"workflow_run_id": 123,
                                 "html_url": "https://github.com/owner/source/actions/runs/123"})]
        with (mock.patch.object(publish, "github_api", side_effect=responses) as api,
              mock.patch.dict(os.environ, {"DOGR_SIGN_P12_PASSWORD": "not-a-real-secret"}, clear=True)):
            url = publish.dispatch_github("owner/source", "feature/test", config,
                                          ["macos-arm64", "macos-x86_64"], "1.0.0", "a" * 40, True, "v1")
        self.assertEqual(url, "https://github.com/owner/source/actions/runs/123")
        payload = api.call_args.args[2]
        self.assertEqual(payload["ref"], "feature/test")
        # Without this flag GitHub returns no body and the run cannot be told from a lost request.
        self.assertIs(payload["return_run_details"], True)
        self.assertEqual(payload["inputs"]["targets"], "macos-arm64,macos-x86_64")
        self.assertEqual(payload["inputs"]["source_commit"], "a" * 40)
        self.assertTrue(payload["inputs"]["publish"])
        self.assertNotIn("not-a-real-secret", json.dumps(payload))

    # TEST:tools/desktop-publish.py[dispatch_github]
    def test_github_dispatch_rejects_advanced_branch_before_start(self):
        """A branch that moved to another commit must not start a mislabeled build."""
        with mock.patch.object(publish, "github_api", return_value=json.dumps({"sha": "b" * 40})) as api:
            with self.assertRaises(ValueError):
                publish.dispatch_github("owner/source", "main", {}, ["macos-arm64"], "1.0.0", "a" * 40, False, "")
        self.assertEqual(api.call_count, 1)

    # TEST:tools/desktop-publish.py[dispatch_github]
    def test_unconfirmed_dispatch_warns_before_retry(self):
        """A lost response must not encourage starting a duplicate GitHub run."""
        config = {"repository": "owner/releases", "target_branch": "main", "team_id": "ABCDEFGHIJ",
                  "prerelease": True, "latest": False}
        responses = [json.dumps({"sha": "a" * 40}), json.dumps({"state": "active"}), ""]
        with mock.patch.object(publish, "github_api", side_effect=responses):
            with self.assertRaisesRegex(RuntimeError, "inspect Actions"):
                publish.dispatch_github("owner/source", "main", config, ["macos-arm64"], "1.0.0", "a" * 40, False, "")

    # TEST:tools/desktop-publish.py[source_repository]
    def test_source_remote_rejects_non_github_hosts(self):
        """Only a credential-free GitHub.com source remote can receive dispatch requests."""
        for remote in ("git@github.com:owner/source.git", "https://github.com/owner/source.git",
                       "ssh://git@github.com/owner/source.git"):
            with self.subTest(remote=remote):
                self.assertEqual(publish.source_repository(remote), "owner/source")
        for remote in ("https://evil.example/owner/source.git", "https://token@github.com/owner/source.git"):
            with self.subTest(remote=remote), self.assertRaises(ValueError):
                publish.source_repository(remote)

    # TEST:tools/desktop-publish.py[github_source]
    def test_github_source_requires_clean_checkout(self):
        """Uncommitted local changes are never silently omitted from a GitHub build."""
        result = mock.Mock(returncode=0, stdout=" M source.rs\n")
        with mock.patch.object(publish.subprocess, "run", return_value=result) as run:
            with self.assertRaisesRegex(ValueError, "clean checkout"):
                publish.github_source(None, None, None)
        self.assertEqual(run.call_count, 1)

    # TEST:tools/desktop-publish.py[main]
    def test_cli_packages_multiple_apps_and_passes_publish_flag(self):
        """The public command maps each local app to its matching independent target."""
        command = ["desktop-publish.py", "package", "--config", "/tmp/config.json",
                   "--architecture", "macos-arm64,macos-x86_64", "--app", "macos-arm64=/tmp/a.app",
                   "--app", "macos-x86_64=/tmp/i.app", "--output", "/tmp/out", "--version", "1.0.0",
                   "--commit", "a" * 40, "--publish", "--tag", "v1"]
        with (mock.patch.object(sys, "argv", command), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "package_targets") as package):
            self.assertEqual(publish.main(), 0)
        package.assert_called_once_with({}, {"macos-arm64": Path("/tmp/a.app"), "macos-x86_64": Path("/tmp/i.app")},
                                        Path("/tmp/out"), "1.0.0", "a" * 40,
                                        ["macos-arm64", "macos-x86_64"], True, "v1", True)

    # TEST:tools/desktop-publish.py[main]
    def test_cli_github_dispatch_does_not_require_local_apps(self):
        """A GitHub build sends the immutable ref without requesting local signing inputs."""
        command = ["desktop-publish.py", "package", "--config", "/tmp/config.json", "--github",
                   "--architecture", "macos-arm64,macos-x86_64", "--publish"]
        source = ("owner/source", "feature/test", "a" * 40, "1.0.0")
        with (mock.patch.object(sys, "argv", command), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "github_source", return_value=source),
              mock.patch.object(publish, "dispatch_github", return_value="https://github.com/owner/source/actions/runs/1") as dispatch):
            self.assertEqual(publish.main(), 0)
        dispatch.assert_called_once_with("owner/source", "feature/test", {}, ["macos-arm64", "macos-x86_64"],
                                         "1.0.0", "a" * 40, True, "")

    # TEST:tools/desktop-publish.py[package_targets]
    def test_later_package_failure_prevents_any_publication(self):
        """If the second build fails, the first remains private and is not published."""
        targets = ["macos-arm64", "macos-x86_64"]
        with (mock.patch.object(publish, "package", side_effect=[None, ValueError("Intel signing failed")]),
              mock.patch.object(publish, "publish_targets") as release):
            with self.assertRaises(ValueError):
                publish.package_targets({}, {target: Path(target) for target in targets}, Path("/tmp/out"),
                                        "1.0.0", "a" * 40, targets, True, "v1", True)
        release.assert_not_called()

    # TEST:.github/workflows/macos-publish.yml
    def test_github_prepare_script_validates_ref_and_builds_matrix(self):
        """Execute the workflow's actual planning script without GitHub or credentials."""
        workflow = (publish.REPO / ".github/workflows/macos-publish.yml").read_text(encoding="utf-8")
        block = workflow.split("          python3 - <<'PY'\n", 1)[1].split("          PY\n", 1)[0]
        script = textwrap.dedent(block)
        manifest = tomllib.loads((publish.REPO / "crates/dogr-app/Cargo.toml").read_text(encoding="utf-8"))
        with tempfile.TemporaryDirectory(prefix="dogr-publish-plan-") as temp:
            output = Path(temp) / "outputs"
            env = {**os.environ, "RUNNER_TEMP": temp, "GITHUB_OUTPUT": str(output), "GITHUB_SHA": "a" * 40,
                   "GITHUB_RUN_ID": "123", "GITHUB_RUN_ATTEMPT": "1", "DOGR_TARGETS": "macos-arm64,macos-x86_64,windows-x86_64",
                   "DOGR_COMMIT": "a" * 40, "DOGR_VERSION": manifest["package"]["version"],
                   "DOGR_REPOSITORY": "owner/releases", "DOGR_RELEASE_BRANCH": "main", "DOGR_TEAM_ID": "ABCDEFGHIJ",
                   "DOGR_PRERELEASE": "true", "DOGR_LATEST": "false", "DOGR_DIRECT_PUBLISH": "true", "DOGR_TAG": ""}
            result = subprocess.run([sys.executable, "-"], input=script, text=True, capture_output=True,
                                    cwd=publish.REPO, env=env, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            values = dict(line.split("=", 1) for line in output.read_text().splitlines())
            matrix = json.loads(values["matrix"])["include"]
            self.assertEqual([row["target"] for row in matrix], env["DOGR_TARGETS"].split(","))
            self.assertEqual([row["triple"] for row in matrix],
                             ["aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-pc-windows-msvc"])
            self.assertEqual([row["runner"] for row in matrix], ["macos-26", "macos-26", "windows-2022"])
            self.assertEqual(values["targets"], env["DOGR_TARGETS"])
            output.unlink()
            env["DOGR_TARGETS"] = "arm64"
            single = subprocess.run([sys.executable, "-"], input=script, text=True, capture_output=True,
                                    cwd=publish.REPO, env=env, check=False)
            self.assertEqual(single.returncode, 0, single.stderr)
            self.assertIn("targets=macos-arm64\n", output.read_text())
            env["GITHUB_SHA"] = "b" * 40
            failed = subprocess.run([sys.executable, "-"], input=script, text=True, capture_output=True,
                                    cwd=publish.REPO, env=env, check=False)
            self.assertNotEqual(failed.returncode, 0)
            self.assertIn("dispatched ref moved", failed.stderr)

    # TEST:.github/workflows/macos-publish.yml
    def test_github_workflow_waits_for_all_builds_before_publication(self):
        """The publication job depends on the whole matrix and obtains its token only afterwards."""
        text = (Path(__file__).parent.parent / ".github/workflows/macos-publish.yml").read_text(encoding="utf-8")
        self.assertIn("needs: [prepare, build]", text)
        self.assertIn("if: ${{ inputs.publish }}", text)
        self.assertLess(text.index("Verify every downloaded package"), text.index("DOGR_PUBLISH_TOKEN"))
        self.assertIn("workflow_dispatch:", text)
        self.assertIn("github.sha", text)

    # TEST:tools/desktop-publish.py[parse_version]
    def test_feed_versions_are_three_plain_numbers(self):
        """The version of an update file is read the way the app reads it."""
        self.assertEqual(publish.parse_version("0.2.0"), (0, 2, 0))
        self.assertEqual(publish.parse_version("10.20.30"), (10, 20, 30))
        for bad in ("", "1", "1.2", "1.2.3.4", "1.2.x", "1.2.3-beta", "+1.2.3", " 1.2.3", "1.2.1234567890", None):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                publish.parse_version(bad)

    # TEST:tools/desktop-publish.py[feed_document]
    def test_feed_document_describes_the_release_without_addresses(self):
        """The update file names the packages and their hashes but carries no download address."""
        with tempfile.TemporaryDirectory(prefix="dogr-feed-test-") as temp:
            root = Path(temp)
            dmg_name, zip_name = publish.signed.preview.asset_names("1.0.0", "a" * 40)
            (root / dmg_name).write_bytes(b"dmg bytes")
            (root / zip_name).write_bytes(b"zip bytes!")
            document = publish.feed_document("macos-arm64", "1.0.0", "a" * 40, "v1-macos-arm64", root,
                                             "2026-12-04T10:00:00Z")
        self.assertEqual(set(document), {"schema", "target", "version", "tag", "commit", "published", "zip", "dmg"})
        self.assertEqual((document["schema"], document["target"], document["version"], document["tag"]),
                         (1, "macos-arm64", "1.0.0", "v1-macos-arm64"))
        self.assertEqual(document["zip"], {"name": zip_name, "size": 10, "sha256": hashlib.sha256(b"zip bytes!").hexdigest()})
        self.assertEqual(document["dmg"]["size"], 9)
        self.assertNotIn("http", json.dumps(document))

    # TEST:tools/desktop-publish.py[feed_document,read_update_summary]
    def test_update_summary_is_versioned_and_macos_only(self):
        """Both macOS feeds get the same translations; Windows and releases without a file do not."""
        with tempfile.TemporaryDirectory(prefix="dogr-summary-test-") as temp:
            root = Path(temp)
            commit, version = "a" * 40, "1.0.0"
            source = root / "distribution/update-summaries"
            source.mkdir(parents=True)
            translated = {"en": "  Clearer update notices. ", "de": "Klarere Update-Hinweise."}
            (source / f"{version}.json").write_text(json.dumps(translated), encoding="utf-8")
            # Fake asset bytes are sufficient to test the document and its architecture-specific names.
            for architecture in ("arm64", "x86_64"):
                for name in publish.signed.preview.asset_names(version, commit, architecture):
                    (root / name).write_bytes(b"archive")
            windows = publish.windows_package.TARGET
            (root / publish.windows_package.asset_name(version, commit)).write_bytes(b"archive")
            with mock.patch.object(publish, "REPO", root):
                for target in ("macos-arm64", "macos-x86_64"):
                    document = publish.feed_document(target, version, commit, f"v1-{target}", root, "today")
                    self.assertEqual(document["summary"], {**translated, "en": "Clearer update notices."})
                self.assertNotIn("summary", publish.feed_document(windows, version, commit, f"v1-{windows}", root, "today"))
                self.assertEqual(publish.read_update_summary("1.0.1"), {})

    # TEST:tools/desktop-publish.py[publish_targets,read_update_summary]
    def test_invalid_update_summary_stops_publication(self):
        """A malformed summary cannot leave a public release without its intended stable feed."""
        with tempfile.TemporaryDirectory(prefix="dogr-summary-test-") as temp:
            root = Path(temp)
            path = root / "distribution/update-summaries/1.0.0.json"
            path.parent.mkdir(parents=True)
            with (mock.patch.object(publish, "REPO", root), mock.patch.object(publish, "verify_targets"),
                  mock.patch.object(publish, "read_feed") as read, mock.patch.object(publish, "publish") as release):
                for invalid in ({"de": "No English"}, {"en": "ok", "xx": "unknown"}, {"en": False},
                                {"en": " "}, {"en": "two\nlines"}, {"en": "x" * 121}, {"en": "\ud800"}):
                    with self.subTest(invalid=invalid):
                        path.write_text(json.dumps(invalid), encoding="utf-8")
                        with self.assertRaisesRegex(ValueError, "update summary"):
                            publish.publish_targets({"prerelease": False}, root, "1.0.0", "a" * 40,
                                                    ["macos-arm64"], "v1", False)
                read.assert_not_called()
                release.assert_not_called()

    # TEST:tools/desktop-publish.py[read_feed]
    def test_feed_is_read_with_its_revision_and_a_missing_file_is_none(self):
        """Only a 404 means there is no update file yet; every other failure stops the release."""
        config = {"repository": "owner/releases", "target_branch": "main"}
        content = base64.b64encode(json.dumps({"version": "0.2.0"}).encode()).decode()
        found = subprocess.CompletedProcess([], 0, json.dumps({"content": content, "sha": "abc"}), "")
        missing = subprocess.CompletedProcess([], 1, "", "gh: Not Found (HTTP 404)")
        refused = subprocess.CompletedProcess([], 1, "", "gh: Forbidden (HTTP 403)")
        with mock.patch.object(publish.subprocess, "run", return_value=found) as run:
            self.assertEqual(publish.read_feed(config, "macos-arm64"), ({"version": "0.2.0"}, "abc"))
            self.assertEqual(run.call_args.args[0][-1],
                             "repos/owner/releases/contents/update/macos-arm64.json?ref=main")
        with mock.patch.object(publish.subprocess, "run", return_value=missing):
            self.assertEqual(publish.read_feed(config, "macos-arm64"), (None, None))
        with mock.patch.object(publish.subprocess, "run", return_value=refused), self.assertRaises(RuntimeError):
            publish.read_feed(config, "macos-arm64")
        broken = subprocess.CompletedProcess([], 0, json.dumps({"content": base64.b64encode(b"{").decode(), "sha": "x"}), "")
        with mock.patch.object(publish.subprocess, "run", return_value=broken), self.assertRaises(ValueError):
            publish.read_feed(config, "macos-arm64")

    # TEST:tools/desktop-publish.py[check_feed_order]
    def test_feed_must_not_go_back_to_an_older_version(self):
        """A release must be strictly newer than the one the update file already offers."""
        publish.check_feed_order("0.3.0", "macos-arm64", None)
        publish.check_feed_order("0.3.0", "macos-arm64", {"version": "0.2.9"})
        publish.check_feed_order("0.10.0", "macos-arm64", {"version": "0.9.0"})
        for current in ("0.3.0", "0.4.0", "junk"):
            with self.subTest(current=current), self.assertRaises(ValueError):
                publish.check_feed_order("0.3.0", "macos-arm64", {"version": current})
        with self.assertRaises(ValueError):
            publish.check_feed_order("0.3", "macos-arm64", None)

    # TEST:tools/desktop-publish.py[publish_feed]
    def test_feed_is_written_only_for_a_public_stable_release(self):
        """The update file follows a release that GitHub shows as public, stable and complete."""
        config = {"repository": "owner/releases", "target_branch": "main", "team_id": "ABCDEFGHIJ",
                  "prerelease": False, "latest": False}
        with tempfile.TemporaryDirectory(prefix="dogr-feed-test-") as temp:
            root = Path(temp)
            names = publish.signed.preview.asset_names("1.0.0", "a" * 40)
            for name in names:
                (root / name).write_bytes(name.encode())

            def view(**changes):
                """The answer of `gh release view` for a good release, with some fields changed."""
                data = {"tagName": "v1", "isDraft": False, "isPrerelease": False,
                        "assets": [{"name": name} for name in names]}
                return json.dumps({**data, **changes})

            def write(answer, existing=(None, None)):
                """Run publish_feed against a pretend GitHub and return the mocked write."""
                with (mock.patch.object(publish.signed, "run", return_value=answer),
                      mock.patch.object(publish, "read_feed", return_value=existing),
                      mock.patch.object(publish, "github_api") as api):
                    try:
                        publish.publish_feed(config, "macos-arm64", "1.0.0", "a" * 40, "v1", root, "2026-12-04T10:00:00Z")
                    finally:
                        self.last_api = api
                return self.last_api

            api = write(view())
            method, endpoint, payload = api.call_args.args
            self.assertEqual((method, endpoint), ("PUT", "repos/owner/releases/contents/update/macos-arm64.json"))
            self.assertEqual(payload["branch"], "main")
            self.assertNotIn("sha", payload)
            document = json.loads(base64.b64decode(payload["content"]))
            self.assertEqual((document["version"], document["published"]), ("1.0.0", "2026-12-04T10:00:00Z"))
            # An existing file is replaced by its revision.
            api = write(view(), ({"version": "0.9.0"}, "abc"))
            self.assertEqual(api.call_args.args[2]["sha"], "abc")
            # A draft, a preview, another tag, a missing package or a version that is not newer writes nothing.
            for answer, existing in ((view(isDraft=True), (None, None)), (view(isPrerelease=True), (None, None)),
                                     (view(tagName="other"), (None, None)), (view(assets=[]), (None, None)),
                                     (view(), ({"version": "1.0.0"}, "abc"))):
                with self.subTest(answer=answer, existing=existing), self.assertRaises(ValueError):
                    write(answer, existing)
                self.last_api.assert_not_called()

    # TEST:tools/desktop-publish.py[publish_targets]
    def test_feed_follows_every_stable_release_and_never_a_preview(self):
        """A stable release writes its update file after it is public; a preview never touches it."""
        targets = ["macos-arm64", "macos-x86_64"]
        stable = {"prerelease": False}
        events = []

        def fake_publish(_config, path, _version, _commit, tag, _arch):
            """Record a publication and answer with its tag."""
            events.append(("publish", tag))
            return tag

        def run(config, feed_error=None, existing=None):
            """Publish both targets with every outside step replaced by a recorder."""
            events.clear()

            def fake_read(*_args):
                """Record a read of the update file and answer with the given current document."""
                events.append("read")
                return existing, "s"

            def fake_feed(_config, target, *_args):
                """Record an update file write, failing when the test asks for it."""
                events.append(("feed", target))
                if feed_error:
                    raise feed_error

            with (mock.patch.object(publish, "verify_targets"),
                  mock.patch.object(publish, "read_feed", side_effect=fake_read),
                  mock.patch.object(publish, "publish", side_effect=fake_publish),
                  mock.patch.object(publish, "publish_feed", side_effect=fake_feed)):
                publish.publish_targets(config, Path("/tmp/out"), "1.0.0", "a" * 40, targets, "v1", True)

        # Both update files are checked before any release is public, and each follows its own release.
        run(stable)
        self.assertEqual(events, ["read", "read", ("publish", "v1-macos-arm64"), ("feed", "macos-arm64"),
                                  ("publish", "v1-macos-x86_64"), ("feed", "macos-x86_64")])
        # A preview never reads or writes the update file.
        run({"prerelease": True})
        self.assertEqual(events, [("publish", "v1-macos-arm64"), ("publish", "v1-macos-x86_64")])
        # A version that is not newer stops everything before the first release is public.
        with self.assertRaises(ValueError):
            run(stable, existing={"version": "1.0.0"})
        self.assertNotIn(("publish", "v1-macos-arm64"), events)
        # A failed write is reported with the way to repeat it, and the next target is not started.
        with self.assertRaises(ValueError) as caught:
            run(stable, feed_error=ValueError("boom"))
        self.assertIn("public as v1-macos-arm64", str(caught.exception))
        self.assertIn("feed operation", str(caught.exception))
        self.assertNotIn(("publish", "v1-macos-x86_64"), events)

    # TEST:tools/desktop-publish.py[publish_feeds, main]
    def test_feed_operation_writes_only_for_stable_releases(self):
        """The recovery command writes the update files of public stable releases and refuses previews."""
        targets = ["macos-arm64", "macos-x86_64"]
        with (mock.patch.object(publish, "verify_targets"), mock.patch.object(publish, "publish_feed") as write):
            with self.assertRaises(ValueError):
                publish.publish_feeds({"prerelease": True}, Path("/tmp/out"), "1.0.0", "a" * 40, targets, "v1", True)
            write.assert_not_called()
            publish.publish_feeds({"prerelease": False}, Path("/tmp/out"), "1.0.0", "a" * 40, targets, "v1", True)
            self.assertEqual([call.args[1:5] for call in write.call_args_list],
                             [("macos-arm64", "1.0.0", "a" * 40, "v1-macos-arm64"),
                              ("macos-x86_64", "1.0.0", "a" * 40, "v1-macos-x86_64")])
        command = ["desktop-publish.py", "feed", "--config", "/tmp/config.json", "--architecture", "macos-arm64",
                   "--output", "/tmp/out", "--version", "1.0.0", "--commit", "a" * 40, "--tag", "v1-macos-arm64"]
        with (mock.patch.object(sys, "argv", command), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "publish_feeds") as feeds):
            self.assertEqual(publish.main(), 0)
        feeds.assert_called_once_with({}, Path("/tmp/out"), "1.0.0", "a" * 40, ["macos-arm64"], "v1-macos-arm64", True)
        # Windows takes part in the recovery too: its download file is written whatever the macOS settings are.
        with (mock.patch.object(publish, "verify_targets"), mock.patch.object(publish, "publish_feed") as write):
            publish.publish_feeds({"prerelease": True}, Path("/tmp/out"), "1.0.0", "a" * 40,
                                  ["windows-x86_64"], "v1", False)
            self.assertEqual(write.call_args.args[1:5], ("windows-x86_64", "1.0.0", "a" * 40, "v1"))
            with self.assertRaises(ValueError):
                publish.publish_feeds({"prerelease": True}, Path("/tmp/out"), "1.0.0", "a" * 40,
                                      ["macos-arm64", "windows-x86_64"], "v1", True)
        # The tag is required: without it nothing is written.
        with (mock.patch.object(sys, "argv", command[:-2]), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "publish_feeds") as feeds):
            self.assertEqual(publish.main(), 1)
        feeds.assert_not_called()


if __name__ == "__main__":
    unittest.main()
