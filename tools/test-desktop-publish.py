#!/usr/bin/env python3
"""Exercise configurable and open-source publishing without signing, publishing, or real credentials."""

import base64
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import plistlib
import struct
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


def _make_macos_zip(root: Path, version: str, commit: str, arch: str, credits_bytes: bytes) -> tuple[Path, Path]:
    """Create minimal DMG, ZIP and SHA256SUMS fixtures for portable macOS verification tests."""
    short = version.removesuffix(".0") if version.endswith(".0") and version.count(".") == 2 else version
    dmg_name, zip_name = publish.signed.preview.asset_names(version, commit, arch)
    dmg = root / dmg_name
    archive = root / zip_name
    dmg.write_bytes(b"dmg-payload")
    macho = struct.pack("<II", 0xFEEDFACF, publish.MACHO_CPU_TYPES[arch]) + b"\0" * 24
    plist = plistlib.dumps({
        "CFBundleIdentifier": "dev.dogr.desktop",
        "CFBundleVersion": version,
        "CFBundleShortVersionString": short,
        "DogrGitCommitFull": commit,
        "DogrBuildProfile": "release",
    })
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as contents:
        contents.writestr(publish.signed.CREDITS_NAME, credits_bytes)
        contents.writestr(f"Dogr.app/Contents/Resources/{publish.signed.CREDITS_NAME}", credits_bytes)
        contents.writestr("Dogr.app/Contents/Info.plist", plist)
        contents.writestr("Dogr.app/Contents/MacOS/dogr-app", macho)
    (root / "SHA256SUMS").write_text(
        "".join(f"{publish.signed.preview.sha256(p)}  {p.name}\n" for p in (dmg, archive)),
        encoding="utf-8",
    )
    return dmg, archive


# TEST:tools/desktop-publish.py[load_config,load_open_config,package,verify_zip_paths,publish,publish_targets]
class PublishTests(unittest.TestCase):
    """Check configuration, open-source defaults, secret handling and unified draft-first publication."""

    # Capture the attempted feed write even when a rejected release interrupts the helper.
    last_api: mock.MagicMock

    # TEST:tools/desktop-publish.py[package_targets,verify_targets]
    def test_windows_and_linux_use_only_their_native_packagers(self):
        """Windows and Linux packaging require no macOS signing tools and never publish by default."""
        for target, app in (("windows-x86_64", Path("app.exe")), ("linux-x86_64", Path("app-x64")),
                            ("linux-arm64", Path("app-arm64"))):
            with (self.subTest(target=target),
                  mock.patch.object(publish.windows_package, "package") as win_build,
                  mock.patch.object(publish.windows_package, "verify_assets") as win_verify,
                  mock.patch.object(publish.linux_package, "package") as lin_build,
                  mock.patch.object(publish.linux_package, "verify_assets") as lin_verify,
                  mock.patch.object(publish, "package") as mac,
                  mock.patch.object(publish, "publish_targets") as release):
                publish.package_targets({}, {target: app}, Path("out"), "0.2.6", "a" * 40,
                                        [target], publish_directly=False, tag="", grouped=True)
                publish.verify_targets({}, Path("out"), "0.2.6", "a" * 40, [target], True)
            if target == "windows-x86_64":
                win_build.assert_called_once_with(publish.REPO, app, Path("out") / target, "0.2.6", "a" * 40)
                win_verify.assert_called_once_with(publish.REPO, Path("out") / target, "0.2.6", "a" * 40)
                lin_build.assert_not_called()
            else:
                lin_build.assert_called_once_with(publish.REPO, app, Path("out") / target, "0.2.6", "a" * 40, target)
                lin_verify.assert_called_once_with(publish.REPO, Path("out") / target, "0.2.6", "a" * 40, target)
                win_build.assert_not_called()
            mac.assert_not_called()
            release.assert_not_called()

    # TEST:tools/desktop-publish.py[check_publish_selection,release_is_preview,publish_targets]
    def test_release_preview_and_latest_rules_for_aggregated_targets(self):
        """A unified release can be latest when stable macOS is included, never for prerelease or unsigned-only."""
        all_targets = list(publish.ALL_TARGETS)
        unsigned_only = ["windows-x86_64", "linux-x86_64", "linux-arm64"]
        # Stable macOS + Windows + Linux unified release is stable and may be marked latest.
        stable_latest = {"prerelease": False, "latest": True}
        self.assertFalse(publish.release_is_preview(stable_latest, all_targets))
        publish.check_publish_selection(stable_latest, all_targets)
        # Unsigned-only or prerelease=true forces prerelease and blocks latest=true.
        self.assertTrue(publish.release_is_preview({"prerelease": False, "latest": False}, unsigned_only))
        for bad_targets in (unsigned_only, ["windows-x86_64"], ["linux-x86_64"]):
            with self.subTest(targets=bad_targets), self.assertRaisesRegex(ValueError, "cannot be marked latest"):
                publish.check_publish_selection(stable_latest, bad_targets)
        with mock.patch.object(publish, "publish_combined") as release:
            with self.assertRaisesRegex(ValueError, "cannot be marked latest"):
                publish.publish_targets({"prerelease": True, "latest": True}, Path("out"),
                                        "0.2.6", "a" * 40, all_targets, "v0.2.6", True)
            release.assert_not_called()

    # TEST:tools/desktop-publish.py[stable_follow_ups,release_is_preview]
    def test_a_stable_release_lists_the_site_follow_ups(self):
        """Only a published stable release lists the dogr.dev steps; a preview and a dry run stay silent."""
        all_targets = list(publish.ALL_TARGETS)
        stable = {"prerelease": False, "latest": True}
        lines = publish.stable_follow_ups(stable, all_targets, "0.3.1", True)
        self.assertIn("0.3.1", lines[0])
        self.assertTrue(any("desktop-whatsnew-1.json" in line for line in lines))
        self.assertTrue(any("/get/mac" in line and "release-feeds" in line for line in lines))
        # A dry run publishes nothing, and a preview is not announced on the site.
        self.assertEqual(publish.stable_follow_ups(stable, all_targets, "0.3.1", False), [])
        self.assertEqual(publish.stable_follow_ups({"prerelease": True, "latest": False}, all_targets, "0.3.1", True), [])
        # No signed macOS build in the selection makes the release a preview as well.
        self.assertEqual(publish.stable_follow_ups(stable, ["linux-x86_64"], "0.3.1", True), [])

    # TEST:tools/desktop-publish.py[release_is_preview,writes_small_file,publish_targets,publish_feed,feed_document]
    def test_windows_and_linux_always_get_download_files(self):
        """Stable runs write update/ (macOS) and download/ (Windows/Linux); preview runs write preview/ only."""
        base = {"repository": "owner/releases", "target_branch": "release-feeds",
                "team_id": "ABCDEFGHIJ", "latest": False}
        stable, preview = {**base, "prerelease": False}, {**base, "prerelease": True}
        targets = list(publish.ALL_TARGETS)
        self.assertEqual(
            [publish.writes_small_file(stable, t, preview=False) for t in targets],
            [True, True, True, True, True],
        )
        self.assertEqual(
            [publish.writes_small_file(preview, t, preview=True) for t in targets],
            [True, True, True, True, True],
        )
        self.assertEqual(
            [publish.small_file_folder(t) for t in targets],
            ["update", "update", "download", "download", "download"],
        )
        self.assertEqual(
            [publish.small_file_folder(t, preview_feed=True) for t in targets],
            ["preview", "preview", "preview", "preview", "preview"],
        )

        events = []

        def run(config, existing=None):
            """Publish all targets as one release with mocked GitHub calls."""
            events.clear()

            def fake_read(_config, target, *, preview_feed=False):
                """Record feed reads and answer with configured existing JSON."""
                events.append(("read", target, preview_feed))
                return (existing or {}).get(target), "s"

            with (mock.patch.object(publish, "verify_targets"),
                  mock.patch.object(publish, "read_feed", side_effect=fake_read),
                  mock.patch.object(publish, "ensure_feed_branch", side_effect=lambda _c: events.append(("branch", _c["target_branch"]))),
                  mock.patch.object(publish, "publish_combined", side_effect=lambda _c, tlist, _o, _v, _cm, tag, **kw: (events.append(("release", tag, kw.get("display_version"), tuple(tlist))), tag)[1]),
                  mock.patch.object(publish, "publish_feed", side_effect=lambda _c, t, *_a, **kw: events.append(("file", t, kw.get("preview_build"))))):
                publish.publish_targets(config, Path("/tmp/out"), "1.0.0", "a" * 40, targets, "v1.0.0", True)

        run(stable)
        self.assertEqual(events, [
            ("read", "macos-arm64", False), ("read", "macos-x86_64", False),
            ("read", "windows-x86_64", False), ("read", "linux-x86_64", False), ("read", "linux-arm64", False),
            ("release", "v1.0.0", None, tuple(targets)),
            ("branch", "release-feeds"),
            ("file", "macos-arm64", None), ("file", "macos-x86_64", None),
            ("file", "windows-x86_64", None), ("file", "linux-x86_64", None), ("file", "linux-arm64", None),
        ])
        run(preview)
        self.assertEqual(events, [
            ("read", "macos-arm64", True), ("read", "macos-x86_64", True),
            ("read", "windows-x86_64", True), ("read", "linux-x86_64", True), ("read", "linux-arm64", True),
            ("release", "v1.0.0", "1.0.0-preview.1", tuple(targets)),
            ("branch", "release-feeds"),
            ("file", "macos-arm64", 1), ("file", "macos-x86_64", 1),
            ("file", "windows-x86_64", 1), ("file", "linux-x86_64", 1), ("file", "linux-arm64", 1),
        ])
        with self.assertRaisesRegex(ValueError, "download file of linux-x86_64 already offers"):
            run(stable, existing={"linux-x86_64": {"version": "1.0.0"}})

    # TEST:tools/desktop-publish.py[check_feed_order,feed_document,publish_feed,read_feed]
    def test_preview_releases_write_preview_feed_with_build_number(self):
        """Previews write preview/<target>.json with incrementing preview_build without blocking stable releases."""
        self.assertEqual(publish.check_feed_order("0.4.6", "windows-x86_64", None, preview_feed=True), 1)
        self.assertEqual(
            publish.check_feed_order("0.4.6", "windows-x86_64", {"version": "0.4.5", "preview_build": 4}, preview_feed=True),
            1,
        )
        self.assertEqual(
            publish.check_feed_order("0.4.6", "windows-x86_64", {"version": "0.4.6", "preview_build": 1}, preview_feed=True),
            2,
        )
        self.assertEqual(
            publish.check_feed_order("0.4.6", "windows-x86_64", {"version": "0.4.6"}, preview_feed=True),
            1,
        )
        with self.assertRaises(ValueError):
            publish.check_feed_order("0.4.5", "windows-x86_64", {"version": "0.4.6", "preview_build": 1}, preview_feed=True)
        with self.assertRaises(ValueError):
            publish.check_feed_order("0.4.6", "windows-x86_64", {"version": "0.4.6", "preview_build": True}, preview_feed=True)

        config = {"repository": "owner/releases", "target_branch": "release-feeds", "team_id": "ABCDEFGHIJ",
                  "prerelease": True, "latest": False}
        with tempfile.TemporaryDirectory(prefix="dogr-preview-feed-") as temp:
            root = Path(temp)
            names = publish._target_assets("windows-x86_64", "0.4.6", "a" * 40, display_version="0.4.6-preview.3")
            for name in names:
                (root / name).write_bytes(name.encode())
            view = json.dumps({
                "tagName": "v0.4.6-preview.3",
                "isDraft": False,
                "isPrerelease": True,
                "assets": [{"name": name} for name in names],
            })
            with (mock.patch.object(publish.signed, "run", return_value=view),
                  mock.patch.object(publish, "read_feed",
                                    return_value=({"version": "0.4.6", "preview_build": 2}, "rev2")),
                  mock.patch.object(publish, "github_api") as api):
                publish.publish_feed(config, "windows-x86_64", "0.4.6", "a" * 40, "v0.4.6-preview.3", root,
                                     "2026-12-21T01:00:00Z", release_preview=True, preview_build=3)
            method, endpoint, payload = api.call_args.args
            self.assertEqual((method, endpoint), ("PUT", "repos/owner/releases/contents/preview/windows-x86_64.json"))
            self.assertEqual(payload["sha"], "rev2")
            doc = json.loads(base64.b64decode(payload["content"]))
            self.assertEqual(doc["version"], "0.4.6")
            self.assertEqual(doc["preview_build"], 3)
            self.assertEqual(doc["display_version"], "0.4.6-preview.3")
            self.assertIn("0.4.6-preview.3", doc["installer"]["name"])
            self.assertIn("0.4.6-preview.3", doc["zip"]["name"])
            # Reject an older preview build number against a newer feed state.
            with (mock.patch.object(publish.signed, "run", return_value=view),
                  mock.patch.object(publish, "read_feed",
                                    return_value=({"version": "0.4.6", "preview_build": 3}, "rev3")),
                  mock.patch.object(publish, "github_api") as api,
                  self.assertRaisesRegex(ValueError, "already reached preview build 3")):
                publish.publish_feed(config, "windows-x86_64", "0.4.6", "a" * 40, "v0.4.6-preview.3", root,
                                     "2026-12-21T01:00:00Z", release_preview=True, preview_build=2)
            api.assert_not_called()

    # TEST:tools/desktop-publish.py[format_preview_version,existing_preview_tag_builds,next_preview_build,default_release_tag]
    def test_next_preview_build_and_default_tag(self):
        """Preview build numbering accounts for both preview feeds and existing preview Git tags."""
        self.assertIsNone(publish.format_preview_version("0.4.7", None))
        self.assertEqual(publish.format_preview_version("0.4.7", 2), "0.4.7-preview.2")
        for bad in (0, -1, True, "2"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                publish.format_preview_version("0.4.7", bad)

        self.assertEqual(publish.default_release_tag("0.4.7", "a" * 40, "12", "1", preview_build=2), "v0.4.7-preview.2")
        self.assertEqual(publish.default_release_tag("0.4.7", "a" * 40, "12", "1"), "v0.4.7-" + "a" * 12 + "-12-1")

        config = {"repository": "owner/releases", "target_branch": "release-feeds", "team_id": "ABCDEFGHIJ",
                  "prerelease": True, "latest": False}
        refs = [
            {"ref": "refs/tags/v0.4.7-preview.1"},
            {"ref": "refs/tags/v0.4.7-preview.4"},
            {"ref": "refs/tags/v0.4.7-preview.bad"},
            {"ref": "refs/tags/v0.4.7-preview.0"},
        ]
        found = subprocess.CompletedProcess([], 0, json.dumps(refs), "")
        missing = subprocess.CompletedProcess([], 1, "", "gh: Not Found (HTTP 404)")
        refused = subprocess.CompletedProcess([], 1, "", "gh: Forbidden (HTTP 403)")
        with mock.patch.object(publish.subprocess, "run", return_value=found):
            self.assertEqual(publish.existing_preview_tag_builds(config, "0.4.7"), [1, 4])
        with mock.patch.object(publish.subprocess, "run", return_value=missing):
            self.assertEqual(publish.existing_preview_tag_builds(config, "0.4.7"), [])
        with mock.patch.object(publish.subprocess, "run", return_value=refused), self.assertRaises(RuntimeError):
            publish.existing_preview_tag_builds(config, "0.4.7")

        # Next preview build advances past the highest of existing preview feeds and existing preview tags.
        with (mock.patch.object(publish, "read_feed",
                                side_effect=[({"version": "0.4.7", "preview_build": 2}, "s1"), (None, None)]),
              mock.patch.object(publish, "existing_preview_tag_builds", return_value=[1, 4])):
            self.assertEqual(publish.next_preview_build(config, ["macos-arm64", "linux-x86_64"], "0.4.7"), 5)
        with (mock.patch.object(publish, "read_feed", return_value=({"version": "0.4.7", "preview_build": 3}, "s1")),
              mock.patch.object(publish, "existing_preview_tag_builds", return_value=[])):
            self.assertEqual(publish.next_preview_build(config, ["macos-arm64"], "0.4.7"), 4)

        # Reject an explicit preview_build on a stable release or older than existing preview feeds.
        stable = {**config, "prerelease": False}
        with mock.patch.object(publish, "verify_targets") as ver, self.assertRaisesRegex(ValueError, "preview_build"):
            publish.publish_targets(stable, Path("/tmp/out"), "0.4.7", "a" * 40, ["macos-arm64"], "v0.4.7", True,
                                    preview_build=1)
        ver.assert_not_called()
        with (mock.patch.object(publish, "verify_targets"),
              mock.patch.object(publish, "read_feed", return_value=({"version": "0.4.7", "preview_build": 3}, "s")),
              mock.patch.object(publish, "publish_combined") as rel,
              self.assertRaisesRegex(ValueError, "already reached preview build 3")):
            publish.publish_targets(config, Path("/tmp/out"), "0.4.7", "a" * 40, ["macos-arm64"], "v0.4.7-preview.2", True,
                                    preview_build=2)
        rel.assert_not_called()

    # TEST:tools/desktop-publish.py[publish_combined]
    def test_unified_release_stages_all_targets_and_checks_download(self):
        """A multi-platform release uploads all platform archives and one combined SHA256SUMS into a single Release."""
        config = {"repository": publish.OPEN_REPOSITORY, "target_branch": publish.OPEN_FEED_BRANCH,
                  "team_id": "ABCDEFGHIJ", "prerelease": False, "latest": True}
        version, commit = "1.0.0", "a" * 40
        targets = ["macos-arm64", "windows-x86_64", "linux-x86_64"]
        with tempfile.TemporaryDirectory(prefix="dogr-unified-test-") as temp:
            root = Path(temp)
            outputs = {t: root / t for t in targets}
            for t, dir_path in outputs.items():
                dir_path.mkdir()
                names = publish._target_assets(t, version, commit)
                for asset_name in names:
                    asset = dir_path / asset_name
                    asset.write_bytes(f"bytes-{asset_name}".encode())
                (dir_path / "SHA256SUMS").write_text(
                    "".join(
                        f"{publish.signed.preview.sha256(dir_path / asset_name)}  {asset_name}\n"
                        for asset_name in names
                    ),
                    encoding="utf-8",
                )
                (dir_path / "release-notes.md").write_text(f"# Notes for {t}\n", encoding="utf-8")

            calls, created_args, edited_args, uploaded = [], [], [], {}

            def fake_verify(_cfg, directory, _v, _c, arch, **_kw):
                """Return the dummy archive(s) and checksum path for each test target."""
                target_name = arch if arch in ("windows-x86_64", "linux-x86_64", "linux-arm64") else f"macos-{arch}"
                names = publish._target_assets(target_name, version, commit)
                return [*(directory / name for name in names), directory / "SHA256SUMS"]

            def fake_run(*args):
                """Simulate `gh release` draft creation, download verification and edit."""
                calls.append(args[2])
                if args[2] == "create":
                    created_args.extend(args)
                    for item in args[4:]:
                        if item.startswith("--"):
                            break
                        p = Path(item)
                        uploaded[p.name] = p.read_bytes()
                elif args[2] == "edit":
                    edited_args.extend(args)
                elif args[2] == "view":
                    return json.dumps({
                        "tagName": "v1.0.0",
                        "isDraft": "edit" not in calls,
                        "isPrerelease": False,
                        "assets": [{"name": name} for name in uploaded],
                    })
                elif args[2] == "download":
                    dest = Path(args[args.index("--dir") + 1])
                    for name, data in uploaded.items():
                        (dest / name).write_bytes(data)
                return ""

            with (mock.patch.dict(os.environ, {"GH_TOKEN": "not-a-real-token"}, clear=True),
                  mock.patch.object(publish, "verify_assets", side_effect=fake_verify),
                  mock.patch.object(publish.signed, "run", side_effect=fake_run)):
                tag = publish.publish_combined(config, targets, outputs, version, commit, "v1.0.0")
            self.assertEqual(tag, "v1.0.0")
            self.assertEqual(calls, ["create", "view", "download", "edit", "view"])
            self.assertEqual(created_args[created_args.index("--target") + 1], commit)
            self.assertIn("--latest=false", created_args)
            self.assertIn("--latest=true", edited_args)
            self.assertNotIn("--prerelease", created_args)
            self.assertEqual(set(uploaded), {
                *publish._target_assets("macos-arm64", version, commit),
                *publish._target_assets("windows-x86_64", version, commit),
                *publish._target_assets("linux-x86_64", version, commit),
                "SHA256SUMS",
            })
            self.assertEqual(len(uploaded["SHA256SUMS"].decode().strip().splitlines()), 5)

    # TEST:tools/desktop-publish.py[verify_assets,_verify_macos_portable]
    def test_portable_macos_verification_checks_plist_and_macho(self):
        """Linux publish runner rejects non-macOS verify without flag and validates plist/Mach-O when enabled."""
        version, commit = "0.2.6", "a" * 40
        with tempfile.TemporaryDirectory(prefix="dogr-portable-mac-") as temp:
            root = Path(temp)
            credits_bytes = b"Reviewed macOS notices"
            _make_macos_zip(root, version, commit, "arm64", credits_bytes)
            with (mock.patch.object(publish.sys, "platform", "linux"),
                  mock.patch.object(publish.signed.preview, "checked_credits_page", return_value=credits_bytes.decode())):
                with self.assertRaisesRegex(ValueError, "--portable-verify"):
                    publish.verify_assets({"team_id": "ABCDEFGHIJ"}, root, version, commit, "arm64")
                files = publish.verify_assets({"team_id": "ABCDEFGHIJ"}, root, version, commit, "arm64",
                                              portable_macos=True)
                self.assertEqual(len(files), 3)
                # Wrong CPU architecture inside ZIP must fail.
                with self.assertRaisesRegex(ValueError, "architecture"):
                    _make_macos_zip(root, version, commit, "x86_64", credits_bytes)
                    # Replace arm64 archive bytes with x86_64 Mach-O under the arm64 filename.
                    arm_name = publish.signed.preview.asset_names(version, commit, "arm64")[1]
                    intel_name = publish.signed.preview.asset_names(version, commit, "x86_64")[1]
                    (root / arm_name).write_bytes((root / intel_name).read_bytes())
                    dmg = root / publish.signed.preview.asset_names(version, commit, "arm64")[0]
                    (root / "SHA256SUMS").write_text(
                        "".join(f"{publish.signed.preview.sha256(p)}  {p.name}\n" for p in (dmg, root / arm_name)),
                        encoding="utf-8",
                    )
                    publish.verify_assets({"team_id": "ABCDEFGHIJ"}, root, version, commit, "arm64",
                                          portable_macos=True)

    # TEST:tools/desktop-publish.py[ensure_feed_branch]
    def test_ensure_feed_branch_creates_orphan_branch_when_missing(self):
        """Missing metadata branch is initialized as an orphan branch without touching main."""
        config = {"repository": publish.OPEN_REPOSITORY, "target_branch": publish.OPEN_FEED_BRANCH}
        missing = subprocess.CompletedProcess([], 1, "", "gh: Not Found (HTTP 404)")
        existing = subprocess.CompletedProcess([], 0, "{}", "")
        with (mock.patch.object(publish.subprocess, "run", return_value=existing),
              mock.patch.object(publish, "github_api") as api):
            publish.ensure_feed_branch(config)
            api.assert_not_called()
        api_responses = [json.dumps({"sha": "blob1"}), json.dumps({"sha": "tree1"}),
                         json.dumps({"sha": "commit1"}), "{}"]
        with (mock.patch.object(publish.subprocess, "run", return_value=missing),
              mock.patch.object(publish, "github_api", side_effect=api_responses) as api):
            publish.ensure_feed_branch(config)
        self.assertEqual([call.args[1] for call in api.call_args_list], [
            f"repos/{publish.OPEN_REPOSITORY}/git/blobs",
            f"repos/{publish.OPEN_REPOSITORY}/git/trees",
            f"repos/{publish.OPEN_REPOSITORY}/git/commits",
            f"repos/{publish.OPEN_REPOSITORY}/git/refs",
        ])
        self.assertEqual(api.call_args_list[2].args[2]["parents"], [])
        self.assertEqual(api.call_args_list[3].args[2]["ref"], f"refs/heads/{publish.OPEN_FEED_BRANCH}")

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

    # TEST:tools/desktop-publish.py[load_open_config,main]
    def test_open_mode_uses_open_repo_and_all_targets_without_config(self):
        """--open works without local config, overrides repo/branch and defaults to all 5 platforms."""
        command = ["desktop-publish.py", "package", "--open", "--publish"]
        source = (publish.OPEN_REPOSITORY, "main", "a" * 40, "0.2.6")
        with (mock.patch.object(publish.dogr_config, "find_config", side_effect=publish.dogr_config.ConfigError("none")),
              mock.patch.object(sys, "argv", command),
              mock.patch.object(publish, "github_source", return_value=source) as src,
              mock.patch.object(publish, "dispatch_github", return_value=f"https://github.com/{publish.OPEN_REPOSITORY}/actions/runs/9") as dispatch):
            self.assertEqual(publish.main(), 0)
        src.assert_called_once_with(None, None, None, open_mode=True)
        cfg = dispatch.call_args.args[2]
        self.assertEqual(cfg["repository"], publish.OPEN_REPOSITORY)
        self.assertEqual(cfg["target_branch"], publish.OPEN_FEED_BRANCH)
        self.assertEqual(dispatch.call_args.args[3], list(publish.ALL_TARGETS))

        # Explicit --architecture narrows --open targets while keeping open repo destination.
        command = ["desktop-publish.py", "package", "--open", "--architecture", "linux-x86_64,linux-arm64"]
        with (mock.patch.object(publish.dogr_config, "find_config", side_effect=publish.dogr_config.ConfigError("none")),
              mock.patch.object(sys, "argv", command),
              mock.patch.object(publish, "github_source", return_value=source),
              mock.patch.object(publish, "dispatch_github", return_value=f"https://github.com/{publish.OPEN_REPOSITORY}/actions/runs/10") as dispatch):
            self.assertEqual(publish.main(), 0)
        self.assertEqual(dispatch.call_args.args[3], ["linux-x86_64", "linux-arm64"])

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
        """No GitHub request is made if package verification fails."""
        with tempfile.TemporaryDirectory(prefix="dogr-publish-test-") as temp:
            root = Path(temp)
            for name in (*publish.signed.preview.asset_names("1.0.0", "a" * 40), "SHA256SUMS", "release-notes.md"):
                (root / name).write_text("invalid", encoding="utf-8")
            config = {"prerelease": True, "latest": False}
            with (mock.patch.dict(os.environ, {"GH_TOKEN": "not-a-real-token"}, clear=True),
                  mock.patch.object(publish, "verify_assets", side_effect=ValueError("invalid")) as verify,
                  mock.patch.object(publish.signed, "run") as run):
                with self.assertRaises(ValueError):
                    publish.publish(config, root, "1.0.0", "a" * 40, "v1")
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
            config = {"repository": "owner/releases", "target_branch": "release-feeds", "team_id": "ABCDEFGHIJ",
                      "prerelease": True, "latest": False}
            calls = []
            uploaded = {}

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
                  mock.patch.object(publish, "verify_assets", side_effect=lambda _c, path, _v, _s, _a, **_kw: [path / p.name for p in files]),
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
            config = {"repository": "owner/releases", "target_branch": "release-feeds", "team_id": "ABCDEFGHIJ",
                      "prerelease": True, "latest": False}
            calls = []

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
                  mock.patch.object(publish, "verify_assets", side_effect=lambda _c, path, _v, _s, _a, **_kw: [path / p.name for p in files]),
                  mock.patch.object(publish.signed, "run", side_effect=fake_run)):
                with self.assertRaises(ValueError):
                    publish.publish(config, root, "1.0.0", "a" * 40, "v1")
            self.assertEqual(calls, ["create", "view", "download"])

    # TEST:tools/desktop-publish.py[parse_targets]
    def test_targets_accept_platform_combinations_and_reject_duplicates(self):
        """Targets name both the platform and architecture without merging packages."""
        self.assertEqual(publish.parse_targets("macos-arm64,macos-x86_64,linux-x86_64,linux-arm64"),
                         ["macos-arm64", "macos-x86_64", "linux-x86_64", "linux-arm64"])
        self.assertEqual(publish.parse_targets("arm64"), ["macos-arm64"])
        for value in ("macos-arm64,arm64", "linux-riscv64", "macos-arm64,", ""):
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
        """No release starts until every independent package has passed packaging."""
        targets = ["macos-arm64", "macos-x86_64"]
        apps = {target: Path("/tmp") / target for target in targets}
        events = []
        with (mock.patch.object(publish, "package", side_effect=lambda _c, app, *_a: events.append(("package", app.name))),
              mock.patch.object(publish, "publish_targets", side_effect=lambda _c, _o, _v, _s, tlist, tag, _g: events.append(("publish", tuple(tlist), tag)))):
            publish.package_targets({"prerelease": True, "latest": False}, apps, Path("/tmp/out"),
                                    "1.0.0", "a" * 40, targets, True, "v1", True)
        self.assertEqual(events, [
            ("package", "macos-arm64"), ("package", "macos-x86_64"),
            ("publish", ("macos-arm64", "macos-x86_64"), "v1"),
        ])

    # TEST:tools/desktop-publish.py[publish_targets]
    def test_multi_target_verification_failure_never_publishes(self):
        """A failed later target cannot expose an earlier package as a release."""
        targets = ["macos-arm64", "macos-x86_64"]
        with (mock.patch.object(publish, "verify_assets", side_effect=[[], ValueError("bad Intel package")]),
              mock.patch.object(publish, "publish_combined") as create):
            with self.assertRaises(ValueError):
                publish.publish_targets({"prerelease": True, "latest": False}, Path("/tmp/out"),
                                        "1.0.0", "a" * 40, targets, "v1", True)
        create.assert_not_called()

    # TEST:tools/desktop-publish.py[output_directory,release_tag]
    def test_legacy_single_target_and_multi_target_outputs(self):
        """Legacy single-target paths and unified tags stay valid."""
        self.assertEqual(publish.output_directory(Path("/tmp/out"), "macos-arm64", False), Path("/tmp/out"))
        self.assertEqual(publish.output_directory(Path("/tmp/out"), "macos-arm64", True), Path("/tmp/out/macos-arm64"))
        self.assertEqual(publish.release_tag("v1"), "v1")

    # TEST:tools/desktop-publish.py[dispatch_github]
    def test_github_dispatch_carries_only_nonsecret_inputs_and_returns_run(self):
        """The remote request pins the commit and never transmits local signing secrets."""
        config = {"repository": "owner/releases", "target_branch": "release-feeds", "team_id": "ABCDEFGHIJ",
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
        config = {"repository": "owner/releases", "target_branch": "release-feeds", "team_id": "ABCDEFGHIJ",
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
        with (mock.patch.object(sys, "argv", command),
              mock.patch.object(publish, "load_config", return_value={"prerelease": True, "latest": False}),
              mock.patch.object(publish, "github_source", return_value=source),
              mock.patch.object(publish, "dispatch_github", return_value="https://github.com/owner/source/actions/runs/1") as dispatch):
            self.assertEqual(publish.main(), 0)
        dispatch.assert_called_once_with("owner/source", "feature/test", {"prerelease": True, "latest": False},
                                         ["macos-arm64", "macos-x86_64"], "1.0.0", "a" * 40, True, "")

    # TEST:tools/desktop-publish.py[package_targets]
    def test_later_package_failure_prevents_any_publication(self):
        """If the second build fails, the first remains private and is not published."""
        targets = ["macos-arm64", "macos-x86_64"]
        with (mock.patch.object(publish, "package", side_effect=[None, ValueError("Intel signing failed")]),
              mock.patch.object(publish, "publish_targets") as release):
            with self.assertRaises(ValueError):
                publish.package_targets({"prerelease": True, "latest": False},
                                        {target: Path(target) for target in targets}, Path("/tmp/out"),
                                        "1.0.0", "a" * 40, targets, True, "v1", True)
        release.assert_not_called()

    # TEST:.github/workflows/macos-publish.yml
    def test_github_prepare_script_validates_ref_and_builds_matrix(self):
        """Execute the workflow's actual planning script for all five targets without GitHub or credentials."""
        workflow = (publish.REPO / ".github/workflows/macos-publish.yml").read_text(encoding="utf-8")
        block = workflow.split("          python3 - <<'PY'\n", 1)[1].split("          PY\n", 1)[0]
        script = textwrap.dedent(block)
        manifest = tomllib.loads((publish.REPO / "crates/dogr-app/Cargo.toml").read_text(encoding="utf-8"))
        with tempfile.TemporaryDirectory(prefix="dogr-publish-plan-") as temp:
            output = Path(temp) / "outputs"
            env = {**os.environ, "RUNNER_TEMP": temp, "GITHUB_OUTPUT": str(output), "GITHUB_SHA": "a" * 40,
                   "GITHUB_RUN_ID": "123", "GITHUB_RUN_ATTEMPT": "1",
                   "DOGR_TARGETS": ",".join(publish.ALL_TARGETS),
                   "DOGR_COMMIT": "a" * 40, "DOGR_VERSION": manifest["package"]["version"],
                   "DOGR_REPOSITORY": publish.OPEN_REPOSITORY, "DOGR_RELEASE_BRANCH": publish.OPEN_FEED_BRANCH,
                   "DOGR_TEAM_ID": "ABCDEFGHIJ", "DOGR_PRERELEASE": "false", "DOGR_LATEST": "true",
                   "DOGR_DIRECT_PUBLISH": "true", "DOGR_TAG": "v0.2.6"}
            result = subprocess.run([sys.executable, "-"], input=script, text=True, capture_output=True,
                                    cwd=publish.REPO, env=env, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            values = dict(line.split("=", 1) for line in output.read_text().splitlines())
            matrix = json.loads(values["matrix"])["include"]
            self.assertEqual([row["target"] for row in matrix], list(publish.ALL_TARGETS))
            self.assertEqual([row["triple"] for row in matrix], [
                "aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-pc-windows-msvc",
                "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
            ])
            self.assertEqual([row["runner"] for row in matrix], [
                "macos-26", "macos-26", "windows-2022", "ubuntu-22.04", "ubuntu-22.04-arm",
            ])
            self.assertEqual(values["targets"], env["DOGR_TARGETS"])
            self.assertEqual(values["tag"], "v0.2.6")
            self.assertEqual(values["preview_build"], "")
            output.unlink()
            env["DOGR_TARGETS"] = "arm64"
            env["DOGR_TAG"] = ""
            single = subprocess.run([sys.executable, "-"], input=script, text=True, capture_output=True,
                                    cwd=publish.REPO, env=env, check=False)
            self.assertEqual(single.returncode, 0, single.stderr)
            self.assertIn("targets=macos-arm64\n", output.read_text())
            # Preview runs compute preview_build across feeds + tags and default the tag to v<version>-preview.<N>.
            output.unlink()
            bin_dir = Path(temp) / "bin"
            bin_dir.mkdir()
            version = manifest["package"]["version"]
            feed_b64 = base64.b64encode(json.dumps({"version": version, "preview_build": 1}).encode()).decode()
            fake_gh = bin_dir / "gh"
            fake_gh.write_text(
                f"#!{sys.executable}\n"
                "import json, sys\n"
                "endpoint = sys.argv[-1]\n"
                "if '/contents/preview/' in endpoint:\n"
                f"    print(json.dumps({{'content': {feed_b64!r}, 'sha': 'rev1'}}))\n"
                "elif '/git/matching-refs/tags/' in endpoint:\n"
                f"    print(json.dumps([{{'ref': 'refs/tags/v{version}-preview.2'}}]))\n"
                "else:\n"
                "    sys.exit(1)\n",
                encoding="utf-8",
            )
            fake_gh.chmod(0o755)
            preview_env = {**env, "PATH": f"{bin_dir}:{env.get('PATH', '')}",
                           "DOGR_TARGETS": ",".join(publish.ALL_TARGETS),
                           "DOGR_PRERELEASE": "true", "DOGR_LATEST": "false", "DOGR_TAG": ""}
            preview_run = subprocess.run([sys.executable, "-"], input=script, text=True, capture_output=True,
                                         cwd=publish.REPO, env=preview_env, check=False)
            self.assertEqual(preview_run.returncode, 0, preview_run.stderr)
            preview_values = dict(line.split("=", 1) for line in output.read_text().splitlines())
            self.assertEqual(preview_values["preview_build"], "3")
            self.assertEqual(preview_values["tag"], f"v{version}-preview.3")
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
        self.assertIn("preview_build: ${{ steps.plan.outputs.preview_build }}", text)
        self.assertIn("DOGR_PREVIEW_BUILD: ${{ needs.prepare.outputs.preview_build }}", text)
        self.assertIn("--preview-build", text)
        # A lone artifact is placed in its target folder after the download and before the checks read it.
        self.assertLess(text.index("Download all selected private package artifacts"),
                        text.index("tools/place-lone-artifact.sh"))
        self.assertLess(text.index("tools/place-lone-artifact.sh"), text.index("Verify every downloaded package"))
        self.assertIn("inputs.repository == github.repository && github.token", text)
        self.assertIn("--portable-verify", text)
        self.assertIn("x86_64-unknown-linux-gnu", text)
        self.assertIn("aarch64-unknown-linux-gnu", text)
        self.assertIn("workflow_dispatch:", text)
        self.assertIn("github.sha", text)
        # SignPath stays gated on SIGNPATH_PROJECT_SLUG, drops intermediate artifacts before place-lone-artifact,
        # and enforces --windows-signed during verification when enabled.
        self.assertIn("SignPath/github-action-submit-signing-request@", text)
        self.assertIn("SIGNPATH_PROJECT_SLUG", text)
        self.assertIn("--windows-signed", text)
        self.assertLess(text.index("signpath-*"), text.index("tools/place-lone-artifact.sh"))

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
        """The feed file names each platform package and hash without download addresses."""
        with tempfile.TemporaryDirectory(prefix="dogr-feed-test-") as temp:
            root = Path(temp)
            dmg_name, zip_name = publish.signed.preview.asset_names("1.0.0", "a" * 40)
            (root / dmg_name).write_bytes(b"dmg bytes")
            (root / zip_name).write_bytes(b"zip bytes!")
            document = publish.feed_document("macos-arm64", "1.0.0", "a" * 40, "v1.0.0", root,
                                             "2026-12-04T10:00:00Z")
            linux_name = publish.linux_package.asset_name("linux-x86_64", "1.0.0", "a" * 40)
            (root / linux_name).write_bytes(b"tar bytes")
            linux_doc = publish.feed_document("linux-x86_64", "1.0.0", "a" * 40, "v1.0.0", root,
                                              "2026-12-04T10:00:00Z")
            win_setup = publish.windows_package.installer_name("1.0.0", "a" * 40)
            win_zip = publish.windows_package.asset_name("1.0.0", "a" * 40)
            (root / win_setup).write_bytes(b"setup bytes")
            (root / win_zip).write_bytes(b"zip win")
            win_doc = publish.feed_document("windows-x86_64", "1.0.0", "a" * 40, "v1.0.0", root,
                                            "2026-12-04T10:00:00Z")
        self.assertEqual(set(document), {"schema", "target", "version", "tag", "commit", "published", "zip", "dmg"})
        self.assertEqual((document["schema"], document["target"], document["version"], document["tag"]),
                         (1, "macos-arm64", "1.0.0", "v1.0.0"))
        self.assertEqual(document["zip"], {"name": zip_name, "size": 10, "sha256": hashlib.sha256(b"zip bytes!").hexdigest()})
        self.assertEqual(document["dmg"]["size"], 9)
        self.assertEqual(set(linux_doc), {"schema", "target", "version", "tag", "commit", "published", "tar_gz"})
        self.assertEqual(linux_doc["tar_gz"]["name"], linux_name)
        self.assertEqual(set(win_doc), {"schema", "target", "version", "tag", "commit", "published", "installer", "zip"})
        self.assertEqual(win_doc["installer"]["name"], win_setup)
        self.assertEqual(win_doc["zip"]["name"], win_zip)
        self.assertNotIn("http", json.dumps(document))

    # TEST:tools/desktop-publish.py[feed_document,read_update_summary]
    def test_update_summary_is_versioned_and_macos_only(self):
        """Both macOS feeds get the same translations; Windows/Linux and missing summary files do not."""
        with tempfile.TemporaryDirectory(prefix="dogr-summary-test-") as temp:
            root = Path(temp)
            commit, version = "a" * 40, "1.0.0"
            source = root / "distribution/update-summaries"
            source.mkdir(parents=True)
            translated = {"en": "  Clearer update notices. ", "de": "Klarere Update-Hinweise."}
            (source / f"{version}.json").write_text(json.dumps(translated), encoding="utf-8")
            for architecture in ("arm64", "x86_64"):
                for name in publish.signed.preview.asset_names(version, commit, architecture):
                    (root / name).write_bytes(b"archive")
            windows = publish.windows_package.TARGET
            (root / publish.windows_package.installer_name(version, commit)).write_bytes(b"setup")
            (root / publish.windows_package.asset_name(version, commit)).write_bytes(b"archive")
            (root / publish.linux_package.asset_name("linux-x86_64", version, commit)).write_bytes(b"archive")
            with mock.patch.object(publish, "REPO", root):
                for target in ("macos-arm64", "macos-x86_64"):
                    document = publish.feed_document(target, version, commit, "v1.0.0", root, "today")
                    self.assertEqual(document["summary"], {**translated, "en": "Clearer update notices."})
                self.assertNotIn("summary", publish.feed_document(windows, version, commit, "v1.0.0", root, "today"))
                self.assertNotIn("summary", publish.feed_document("linux-x86_64", version, commit, "v1.0.0", root, "today"))
                self.assertEqual(publish.read_update_summary("1.0.1"), {})

    # TEST:tools/desktop-publish.py[publish_targets,read_update_summary]
    def test_invalid_update_summary_stops_publication(self):
        """A malformed summary cannot leave a public release without its intended stable feed."""
        with tempfile.TemporaryDirectory(prefix="dogr-summary-test-") as temp:
            root = Path(temp)
            path = root / "distribution/update-summaries/1.0.0.json"
            path.parent.mkdir(parents=True)
            with (mock.patch.object(publish, "REPO", root), mock.patch.object(publish, "verify_targets"),
                  mock.patch.object(publish, "read_feed") as read, mock.patch.object(publish, "publish_combined") as release):
                for invalid in ({"de": "No English"}, {"en": "ok", "xx": "unknown"}, {"en": False},
                                {"en": " "}, {"en": "two\nlines"}, {"en": "x" * 121}, {"en": "\ud800"}):
                    with self.subTest(invalid=invalid):
                        path.write_text(json.dumps(invalid), encoding="utf-8")
                        with self.assertRaisesRegex(ValueError, "update summary"):
                            publish.publish_targets({"prerelease": False, "latest": False}, root, "1.0.0", "a" * 40,
                                                    ["macos-arm64"], "v1", False)
                read.assert_not_called()
                release.assert_not_called()

    # TEST:tools/desktop-publish.py[read_feed]
    def test_feed_is_read_with_its_revision_and_a_missing_file_is_none(self):
        """Only a 404 means there is no update file yet; every other failure stops the release."""
        config = {"repository": "owner/releases", "target_branch": "release-feeds"}
        content = base64.b64encode(json.dumps({"version": "0.2.0"}).encode()).decode()
        found = subprocess.CompletedProcess([], 0, json.dumps({"content": content, "sha": "abc"}), "")
        missing = subprocess.CompletedProcess([], 1, "", "gh: Not Found (HTTP 404)")
        refused = subprocess.CompletedProcess([], 1, "", "gh: Forbidden (HTTP 403)")
        with mock.patch.object(publish.subprocess, "run", return_value=found) as run:
            self.assertEqual(publish.read_feed(config, "macos-arm64"), ({"version": "0.2.0"}, "abc"))
            self.assertEqual(run.call_args.args[0][-1],
                             "repos/owner/releases/contents/update/macos-arm64.json?ref=release-feeds")
        with mock.patch.object(publish.subprocess, "run", return_value=missing):
            self.assertEqual(publish.read_feed(config, "macos-arm64"), (None, None))
        with mock.patch.object(publish.subprocess, "run", return_value=refused), self.assertRaises(RuntimeError):
            publish.read_feed(config, "macos-arm64")
        broken = subprocess.CompletedProcess([], 0, json.dumps({"content": base64.b64encode(b"{").decode(), "sha": "x"}), "")
        with mock.patch.object(publish.subprocess, "run", return_value=broken), self.assertRaises(ValueError):
            publish.read_feed(config, "macos-arm64")

    # TEST:tools/desktop-publish.py[check_feed_order]
    def test_feed_must_not_go_back_to_an_older_version(self):
        """A release must be strictly newer than the one the feed file already offers."""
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
        config = {"repository": "owner/releases", "target_branch": "release-feeds", "team_id": "ABCDEFGHIJ",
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
            self.assertEqual(payload["branch"], "release-feeds")
            self.assertNotIn("sha", payload)
            document = json.loads(base64.b64decode(payload["content"]))
            self.assertEqual((document["version"], document["published"]), ("1.0.0", "2026-12-04T10:00:00Z"))
            api = write(view(), ({"version": "0.9.0"}, "abc"))
            self.assertEqual(api.call_args.args[2]["sha"], "abc")
            for answer, existing in ((view(isDraft=True), (None, None)), (view(isPrerelease=True), (None, None)),
                                     (view(tagName="other"), (None, None)), (view(assets=[]), (None, None)),
                                     (view(), ({"version": "1.0.0"}, "abc"))):
                with self.subTest(answer=answer, existing=existing), self.assertRaises(ValueError):
                    write(answer, existing)
                self.last_api.assert_not_called()

    # TEST:tools/desktop-publish.py[publish_feeds, main]
    def test_feed_operation_writes_only_for_stable_releases(self):
        """The recovery command writes update/download feeds for stable releases and preview/ feeds for previews."""
        targets = ["macos-arm64", "macos-x86_64"]
        with (mock.patch.object(publish, "verify_targets"),
              mock.patch.object(publish, "ensure_feed_branch"),
              mock.patch.object(publish, "read_feed", return_value=(None, None)),
              mock.patch.object(publish, "publish_feed") as write):
            publish.publish_feeds({"prerelease": True, "latest": False}, Path("/tmp/out"), "1.0.0", "a" * 40, targets, "v1", True)
            self.assertEqual([(c.args[1], c.kwargs["release_preview"], c.kwargs["preview_build"]) for c in write.call_args_list],
                             [("macos-arm64", True, 1), ("macos-x86_64", True, 1)])
            write.reset_mock()
            publish.publish_feeds({"prerelease": False, "latest": False}, Path("/tmp/out"), "1.0.0", "a" * 40, targets, "v1", True)
            self.assertEqual([call.args[1:5] for call in write.call_args_list],
                             [("macos-arm64", "1.0.0", "a" * 40, "v1"),
                              ("macos-x86_64", "1.0.0", "a" * 40, "v1")])
        command = ["desktop-publish.py", "feed", "--config", "/tmp/config.json", "--architecture", "macos-arm64",
                   "--output", "/tmp/out", "--version", "1.0.0", "--commit", "a" * 40, "--tag", "v1"]
        with (mock.patch.object(sys, "argv", command), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "publish_feeds") as feeds):
            self.assertEqual(publish.main(), 0)
        feeds.assert_called_once_with({}, Path("/tmp/out"), "1.0.0", "a" * 40, ["macos-arm64"], "v1", True, portable_macos=False)
        with (mock.patch.object(publish, "verify_targets"),
              mock.patch.object(publish, "ensure_feed_branch"),
              mock.patch.object(publish, "read_feed", return_value=({"version": "1.0.0", "preview_build": 2}, "s")),
              mock.patch.object(publish, "publish_feed") as write):
            publish.publish_feeds({"prerelease": True, "latest": False}, Path("/tmp/out"), "1.0.0", "a" * 40,
                                  ["windows-x86_64", "linux-x86_64"], "v1", True)
            self.assertEqual([(c.args[1], c.kwargs["release_preview"], c.kwargs["preview_build"]) for c in write.call_args_list],
                             [("windows-x86_64", True, 3), ("linux-x86_64", True, 3)])
        with (mock.patch.object(sys, "argv", command[:-2]), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "publish_feeds") as feeds):
            self.assertEqual(publish.main(), 1)
        feeds.assert_not_called()

    # TEST:tools/desktop-publish.py[main,verify_assets,package_targets]
    def test_windows_signed_and_installer_flags(self):
        """Windows signing and prebuilt installer CLI options forward cleanly and validate targets."""
        cmd = ["desktop-publish.py", "package", "--architecture", "windows-x86_64",
               "--app", "/tmp/dogr-app.exe", "--windows-installer", "/tmp/setup.exe",
               "--windows-signed", "--output", "/tmp/out", "--version", "1.0.0", "--commit", "a" * 40]
        with (mock.patch.object(sys, "argv", cmd), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "package_targets") as pkg):
            self.assertEqual(publish.main(), 0)
        pkg.assert_called_once_with(
            {}, {"windows-x86_64": Path("/tmp/dogr-app.exe")}, Path("/tmp/out"),
            "1.0.0", "a" * 40, ["windows-x86_64"], False, mock.ANY, True,
            windows_installer=Path("/tmp/setup.exe"), windows_signed=True,
        )
        verify_cmd = ["desktop-publish.py", "verify", "--architecture", "windows-x86_64",
                      "--windows-signed", "--output", "/tmp/out", "--version", "1.0.0", "--commit", "a" * 40]
        with (mock.patch.object(sys, "argv", verify_cmd), mock.patch.object(publish, "load_config", return_value={}),
              mock.patch.object(publish, "verify_targets") as ver):
            self.assertEqual(publish.main(), 0)
        ver.assert_called_once_with({}, Path("/tmp/out"), "1.0.0", "a" * 40, ["windows-x86_64"], True,
                                    portable_macos=False, windows_signed=True)
        bad_cmd = ["desktop-publish.py", "package", "--architecture", "linux-x86_64",
                   "--app", "/tmp/dogr", "--windows-installer", "/tmp/setup.exe",
                   "--output", "/tmp/out", "--version", "1.0.0", "--commit", "a" * 40]
        with mock.patch.object(sys, "argv", bad_cmd), mock.patch.object(publish, "load_config", return_value={}):
            self.assertEqual(publish.main(), 1)

    # TEST:tools/desktop-publish.py[main]
    def test_preview_build_cli_flag_forwards_and_validates(self):
        """CLI --preview-build forwards to local operations and rejects invalid or remote use."""
        for op, func, extra_args in (
            ("package", "package_targets", ["--app", "/tmp/Dogr.app"]),
            ("verify", "verify_targets", []),
            ("publish", "publish_targets", ["--tag", "v1.0.0-preview.2"]),
            ("feed", "publish_feeds", ["--tag", "v1.0.0-preview.2"]),
        ):
            cmd = ["desktop-publish.py", op, "--architecture", "macos-arm64", *extra_args,
                   "--output", "/tmp/out", "--version", "1.0.0", "--commit", "a" * 40, "--preview-build", "2"]
            with (mock.patch.object(sys, "argv", cmd), mock.patch.object(publish, "load_config", return_value={}),
                  mock.patch.object(publish, func) as target_fn):
                self.assertEqual(publish.main(), 0)
            self.assertEqual(target_fn.call_args.kwargs.get("preview_build"), 2)
        for bad in (
            ["desktop-publish.py", "verify", "--output", "/tmp/out", "--version", "1.0.0", "--commit", "a" * 40,
             "--preview-build", "0"],
            ["desktop-publish.py", "package", "--open", "--preview-build", "1"],
        ):
            with mock.patch.object(sys, "argv", bad), mock.patch.object(publish, "load_open_config", return_value={}), \
                 mock.patch.object(publish, "load_config", return_value={}):
                self.assertEqual(publish.main(), 1)


class PlaceLoneArtifactTests(unittest.TestCase):
    """tools/place-lone-artifact.sh gives one downloaded artifact the same layout as several."""

    SCRIPT = Path(__file__).with_name("place-lone-artifact.sh")

    def run_script(self, folder: Path, targets: str) -> subprocess.CompletedProcess:
        """Run the script on a folder with the target list, returning the finished process."""
        return subprocess.run(["sh", str(self.SCRIPT), str(folder), targets], capture_output=True, text=True)

    # TEST:tools/place-lone-artifact.sh
    def test_a_lone_artifact_moves_into_its_target_folder(self):
        """The three files of one downloaded artifact end up in `<folder>/<target>/`, hidden files included."""
        with tempfile.TemporaryDirectory(prefix="dogr-place-test-") as temp:
            folder = Path(temp)
            names = ("Dogr-1.0.0-windows-x86_64.zip", "SHA256SUMS", "release-notes.md", ".hidden")
            for name in names:
                (folder / name).write_bytes(name.encode())
            result = self.run_script(folder, "windows-x86_64")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual({p.name for p in folder.iterdir()}, {"windows-x86_64"})
            self.assertEqual({p.name for p in (folder / "windows-x86_64").iterdir()}, set(names))
            self.assertEqual((folder / "windows-x86_64" / "SHA256SUMS").read_bytes(), b"SHA256SUMS")

    # TEST:tools/place-lone-artifact.sh
    def test_several_targets_and_an_existing_target_folder_are_left_alone(self):
        """Several targets already have one folder each, and a second run changes nothing."""
        with tempfile.TemporaryDirectory(prefix="dogr-place-test-") as temp:
            folder = Path(temp)
            for target in ("macos-arm64", "windows-x86_64"):
                (folder / target).mkdir()
                (folder / target / "SHA256SUMS").write_bytes(b"x")
            self.assertEqual(self.run_script(folder, "macos-arm64,windows-x86_64").returncode, 0)
            self.assertEqual(self.run_script(folder, "windows-x86_64").returncode, 0)
            self.assertEqual({p.name for p in folder.iterdir()}, {"macos-arm64", "windows-x86_64"})
            self.assertTrue((folder / "windows-x86_64" / "SHA256SUMS").is_file())

    # TEST:tools/place-lone-artifact.sh
    def test_wrong_calls_fail_without_moving_anything(self):
        """An empty folder, a missing folder and a target name that is a path all fail."""
        with tempfile.TemporaryDirectory(prefix="dogr-place-test-") as temp:
            folder = Path(temp)
            self.assertEqual(self.run_script(folder, "windows-x86_64").returncode, 1)
            self.assertEqual(list(folder.iterdir()), [])
            self.assertEqual(self.run_script(folder / "missing", "windows-x86_64").returncode, 1)
            (folder / "SHA256SUMS").write_bytes(b"x")
            for bad in ("", "..", "../escape", "a/b", ".hidden", "with space"):
                with self.subTest(target=bad):
                    self.assertEqual(self.run_script(folder, bad).returncode, 1)
            self.assertEqual({p.name for p in folder.iterdir()}, {"SHA256SUMS"})


if __name__ == "__main__":
    unittest.main()
