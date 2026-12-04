#!/usr/bin/env python3
"""Exercise configurable publishing without signing, publishing, or real credentials."""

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

    # TEST:tools/publish-macos.py[parse_targets]
    def test_targets_accept_platform_combinations_and_reject_duplicates(self):
        """Targets name both the platform and architecture without merging packages."""
        self.assertEqual(publish.parse_targets("macos-arm64,macos-x86_64"), ["macos-arm64", "macos-x86_64"])
        self.assertEqual(publish.parse_targets("arm64"), ["macos-arm64"])
        for value in ("macos-arm64,arm64", "linux-x86_64", "macos-arm64,", ""):
            with self.subTest(value=value), self.assertRaises(ValueError):
                publish.parse_targets(value)

    # TEST:tools/publish-macos.py[app_inputs]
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

    # TEST:tools/publish-macos.py[package_targets]
    def test_multi_target_package_verifies_every_target_before_publication(self):
        """No release starts until every independent package has passed verification."""
        targets = ["macos-arm64", "macos-x86_64"]
        apps = {target: Path("/tmp") / target for target in targets}
        events = []
        with (mock.patch.object(publish, "package", side_effect=lambda _c, app, *_a: events.append(("package", app.name))),
              mock.patch.object(publish, "verify_assets", side_effect=lambda _c, path, *_a: events.append(("verify", path.name))),
              mock.patch.object(publish, "publish", side_effect=lambda _c, path, _v, _s, tag, _a: events.append(("publish", path.name, tag)))):
            publish.package_targets({}, apps, Path("/tmp/out"), "1.0.0", "a" * 40, targets, True, "v1", True)
        self.assertEqual(events, [("package", "macos-arm64"), ("package", "macos-x86_64"),
                                  ("verify", "macos-arm64"), ("verify", "macos-x86_64"),
                                  ("publish", "macos-arm64", "v1-macos-arm64"),
                                  ("publish", "macos-x86_64", "v1-macos-x86_64")])

    # TEST:tools/publish-macos.py[publish_targets]
    def test_multi_target_verification_failure_never_publishes(self):
        """A failed later target cannot expose an earlier package as a release."""
        targets = ["macos-arm64", "macos-x86_64"]
        with (mock.patch.object(publish, "verify_assets", side_effect=[[], ValueError("bad Intel package")]),
              mock.patch.object(publish, "publish") as create):
            with self.assertRaises(ValueError):
                publish.publish_targets({}, Path("/tmp/out"), "1.0.0", "a" * 40, targets, "v1", True)
        create.assert_not_called()

    # TEST:tools/publish-macos.py[output_directory,release_tag]
    def test_legacy_single_target_and_multi_target_outputs(self):
        """Legacy single-target paths and explicit tags stay compatible."""
        self.assertEqual(publish.output_directory(Path("/tmp/out"), "macos-arm64", False), Path("/tmp/out"))
        self.assertEqual(publish.output_directory(Path("/tmp/out"), "macos-arm64", True), Path("/tmp/out/macos-arm64"))
        self.assertEqual(publish.release_tag("v1", "macos-arm64", False), "v1")
        self.assertEqual(publish.release_tag("v1", "macos-arm64", True), "v1-macos-arm64")

    # TEST:tools/publish-macos.py[dispatch_github]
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
        self.assertEqual(payload["inputs"]["targets"], "macos-arm64,macos-x86_64")
        self.assertEqual(payload["inputs"]["source_commit"], "a" * 40)
        self.assertTrue(payload["inputs"]["publish"])
        self.assertNotIn("not-a-real-secret", json.dumps(payload))

    # TEST:tools/publish-macos.py[dispatch_github]
    def test_github_dispatch_rejects_advanced_branch_before_start(self):
        """A branch that moved to another commit must not start a mislabeled build."""
        with mock.patch.object(publish, "github_api", return_value=json.dumps({"sha": "b" * 40})) as api:
            with self.assertRaises(ValueError):
                publish.dispatch_github("owner/source", "main", {}, ["macos-arm64"], "1.0.0", "a" * 40, False, "")
        self.assertEqual(api.call_count, 1)

    # TEST:tools/publish-macos.py[dispatch_github]
    def test_unconfirmed_dispatch_warns_before_retry(self):
        """A lost response must not encourage starting a duplicate GitHub run."""
        config = {"repository": "owner/releases", "target_branch": "main", "team_id": "ABCDEFGHIJ",
                  "prerelease": True, "latest": False}
        responses = [json.dumps({"sha": "a" * 40}), json.dumps({"state": "active"}), ""]
        with mock.patch.object(publish, "github_api", side_effect=responses):
            with self.assertRaisesRegex(RuntimeError, "inspect Actions"):
                publish.dispatch_github("owner/source", "main", config, ["macos-arm64"], "1.0.0", "a" * 40, False, "")

    # TEST:tools/publish-macos.py[source_repository]
    def test_source_remote_rejects_non_github_hosts(self):
        """Only a credential-free GitHub.com source remote can receive dispatch requests."""
        for remote in ("git@github.com:owner/source.git", "https://github.com/owner/source.git",
                       "ssh://git@github.com/owner/source.git"):
            with self.subTest(remote=remote):
                self.assertEqual(publish.source_repository(remote), "owner/source")
        for remote in ("https://evil.example/owner/source.git", "https://token@github.com/owner/source.git"):
            with self.subTest(remote=remote), self.assertRaises(ValueError):
                publish.source_repository(remote)

    # TEST:tools/publish-macos.py[github_source]
    def test_github_source_requires_clean_checkout(self):
        """Uncommitted local changes are never silently omitted from a GitHub build."""
        result = mock.Mock(returncode=0, stdout=" M source.rs\n")
        with mock.patch.object(publish.subprocess, "run", return_value=result) as run:
            with self.assertRaisesRegex(ValueError, "clean checkout"):
                publish.github_source(None, None, None)
        self.assertEqual(run.call_count, 1)

    # TEST:tools/publish-macos.py[main]
    def test_cli_packages_multiple_apps_and_passes_publish_flag(self):
        """The public command maps each local app to its matching independent target."""
        command = ["publish-macos.py", "package", "--config", "/tmp/config.json",
                   "--architecture", "macos-arm64,macos-x86_64", "--app", "macos-arm64=/tmp/a.app",
                   "--app", "macos-x86_64=/tmp/i.app", "--output", "/tmp/out", "--version", "1.0.0",
                   "--commit", "a" * 40, "--publish", "--tag", "v1"]
        with (mock.patch.object(sys, "argv", command), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "package_targets") as package):
            self.assertEqual(publish.main(), 0)
        package.assert_called_once_with({}, {"macos-arm64": Path("/tmp/a.app"), "macos-x86_64": Path("/tmp/i.app")},
                                        Path("/tmp/out"), "1.0.0", "a" * 40,
                                        ["macos-arm64", "macos-x86_64"], True, "v1", True)

    # TEST:tools/publish-macos.py[main]
    def test_cli_github_dispatch_does_not_require_local_apps(self):
        """A GitHub build sends the immutable ref without requesting local signing inputs."""
        command = ["publish-macos.py", "package", "--config", "/tmp/config.json", "--github",
                   "--architecture", "macos-arm64,macos-x86_64", "--publish"]
        source = ("owner/source", "feature/test", "a" * 40, "1.0.0")
        with (mock.patch.object(sys, "argv", command), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "github_source", return_value=source),
              mock.patch.object(publish, "dispatch_github", return_value="https://github.com/owner/source/actions/runs/1") as dispatch):
            self.assertEqual(publish.main(), 0)
        dispatch.assert_called_once_with("owner/source", "feature/test", {}, ["macos-arm64", "macos-x86_64"],
                                         "1.0.0", "a" * 40, True, "")

    # TEST:tools/publish-macos.py[package_targets]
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
                   "GITHUB_RUN_ID": "123", "GITHUB_RUN_ATTEMPT": "1", "DOGR_TARGETS": "macos-arm64,macos-x86_64",
                   "DOGR_COMMIT": "a" * 40, "DOGR_VERSION": manifest["package"]["version"],
                   "DOGR_REPOSITORY": "owner/releases", "DOGR_RELEASE_BRANCH": "main", "DOGR_TEAM_ID": "ABCDEFGHIJ",
                   "DOGR_PRERELEASE": "true", "DOGR_LATEST": "false", "DOGR_DIRECT_PUBLISH": "true", "DOGR_TAG": ""}
            result = subprocess.run([sys.executable, "-"], input=script, text=True, capture_output=True,
                                    cwd=publish.REPO, env=env, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            values = dict(line.split("=", 1) for line in output.read_text().splitlines())
            matrix = json.loads(values["matrix"])["include"]
            self.assertEqual([row["target"] for row in matrix], ["macos-arm64", "macos-x86_64"])
            self.assertEqual([row["triple"] for row in matrix], ["aarch64-apple-darwin", "x86_64-apple-darwin"])
            self.assertEqual(values["targets"], "macos-arm64,macos-x86_64")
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


if __name__ == "__main__":
    unittest.main()
