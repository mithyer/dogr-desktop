#!/usr/bin/env python3
"""Check offline notice coverage and fail-closed review boundaries.

Run: python3 tools/test-third-party-credits.py
"""

from copy import deepcopy
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest import mock

import third_party_credits as credits


# Tests read the actual tracked inventory but never modify it or contact the network.
ROOT = Path(__file__).resolve().parent.parent

# The app's own crate version changes with each release; read it so the tests do not need an edit every time.
APP_VERSION = tomllib.loads((ROOT / "crates/dogr-app/Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]


class CreditsTests(unittest.TestCase):
    """Protect notice evidence, source hashes, and HTML rendering from regressions."""

    @classmethod
    def setUpClass(cls):
        """Load the complete inventory once; individual tests receive independent copies."""
        # Preserve the checked-in evidence; each test makes its own editable copy.
        cls.inventory = credits.load_inventory(ROOT)

    def setUp(self):
        """Give every test its own inventory, including the original notices."""
        # Isolate each test's edits from the shared inventory.
        self.data = deepcopy(self.inventory)
        # The real target graph is checked when packaging after Cargo has fetched its dependencies.
        self.graph = mock.patch.object(credits, "runtime_dependencies", return_value={
            ("dogr-app", APP_VERSION), ("option-ext", "0.2.0"), ("seahash", "4.1.0"),
        })
        self.graph.start()
        self.addCleanup(self.graph.stop)

    def test_complete_inventory_is_accepted(self):
        """The checked-in asset contains original notices, exact sources, and native components."""
        credits.verify_inventory(self.data, ROOT)
        self.assertGreaterEqual(len(self.data["packages"]), 400)
        self.assertGreaterEqual(len(self.data["texts"]), 200)
        self.assertEqual({item["name"] for item in self.data["mpl_sources"]}, {"option-ext", "cbindgen"})

    def test_rejects_changed_inputs(self):
        """A different Cargo lockfile or bundled license requires a fresh review."""
        for name in ("cargo_lock_sha256", "workspace_manifests_sha256", "bundled_assets_sha256", "cargo_config_sha256",
                     "rust_toolchain_sha256", "ghostty_build_sha256", "zig_installer_sha256",
                     "notice_sha256", "theme_license_sha256", "font_license_sha256"):
            data = deepcopy(self.data)
            data["inputs"][name] = "0" * 64
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "stale"):
                credits.verify_inventory(data, ROOT)

    def test_bundled_asset_hash_detects_changes_and_links(self):
        """New, changed, or externally linked assets cannot reuse the same review hash."""
        with tempfile.TemporaryDirectory(prefix="dogr-credits-test-") as directory:
            root = Path(directory)
            for folder in ("resources/themes", "crates/dogr-app/assets", "crates/dogr-term/assets"):
                (root / folder).mkdir(parents=True)
            (root / "resources/app-icon.svg").write_text("icon")
            asset = root / "resources/themes/example.json"
            asset.write_text("first")
            original = credits.bundled_assets_sha256(root)
            asset.write_text("second")
            self.assertNotEqual(original, credits.bundled_assets_sha256(root))
            asset.unlink()
            asset.symlink_to(root / "resources/app-icon.svg")
            with self.assertRaisesRegex(ValueError, "symbolic link"):
                credits.bundled_assets_sha256(root)

    def test_rejects_changed_gitlink(self):
        """A new terminal library cannot silently reuse an earlier native dependency review."""
        self.data["inputs"]["ghostty_gitlink"] = "0" * 40
        with self.assertRaisesRegex(ValueError, "Ghostty"):
            credits.verify_inventory(self.data, ROOT)

    def test_rejects_missing_runtime_dependency(self):
        """Every non-workspace runtime dependency needs an indexed license entry."""
        self.graph.stop()
        with mock.patch.object(credits, "runtime_dependencies", return_value={("missing-crate", "1.0.0")}):
            with self.assertRaisesRegex(ValueError, "missing-crate"):
                credits.verify_inventory(self.data, ROOT)

    # TEST:tools/third_party_credits.py[verify_inventory,runtime_dependencies]
    def test_intel_dependencies_are_checked_for_intel_packages(self):
        """An Intel package fails closed when Intel-only notice evidence is missing."""
        self.graph.stop()
        def graph(_root, target=credits.TARGET):
            """Return an Intel-only dependency only for the Intel target."""
            return {("multiversion", "0.8.1")} if target == credits.INTEL_TARGET else {("dogr-app", APP_VERSION)}
        with mock.patch.object(credits, "runtime_dependencies", side_effect=graph):
            credits.verify_inventory(self.data, ROOT, include_intel=True)
            self.data["packages"] = [item for item in self.data["packages"] if item["name"] != "multiversion"]
            with self.assertRaisesRegex(ValueError, "multiversion"):
                credits.verify_inventory(self.data, ROOT, include_intel=True)

    # TEST:tools/third_party_credits.py[verify_inventory,runtime_dependencies]
    def test_linux_dependencies_are_checked_for_linux_packages(self):
        """Both Linux architectures verify against their own reviewed target graphs."""
        self.graph.stop()
        for target in credits.LINUX_TARGETS:
            with self.subTest(target=target):
                def graph(_root, asked=credits.TARGET, expected=target):
                    """Return a Linux-only dependency only for the selected Linux target."""
                    return {("gpui-fast-linux", "0.1.19")} if asked == expected else {("dogr-app", APP_VERSION)}
                with mock.patch.object(credits, "runtime_dependencies", side_effect=graph):
                    credits.verify_inventory(self.data, ROOT, linux_target=target)
                    modified = deepcopy(self.data)
                    modified["packages"] = [item for item in modified["packages"] if item["name"] != "gpui-fast-linux"]
                    with self.assertRaisesRegex(ValueError, "gpui-fast-linux"):
                        credits.verify_inventory(modified, ROOT, linux_target=target)

    def test_rejects_tampered_or_generic_only_notices(self):
        """A modified original or a generic license without attribution is insufficient."""
        digest = next(iter(self.data["texts"]))
        self.data["texts"][digest].append("changed")
        with self.assertRaisesRegex(ValueError, "digest"):
            credits.verify_inventory(self.data, ROOT)
        self.data = deepcopy(self.inventory)
        sea = next(item for item in self.data["packages"] if item["name"] == "seahash")
        sea["notices"] = [ref for ref in sea["notices"] if ref["origin"].startswith("Generic SPDX template")]
        self.assertTrue(sea["notices"])
        with self.assertRaisesRegex(ValueError, "generic license template"):
            credits.verify_inventory(self.data, ROOT)

    def test_rejects_unverified_mpl_source(self):
        """MPL source links must identify the exact published archive recorded in Cargo.lock."""
        self.data["mpl_sources"][0]["checksum"] = "0" * 64
        with self.assertRaisesRegex(ValueError, "MPL source"):
            credits.verify_inventory(self.data, ROOT)
        self.data = deepcopy(self.inventory)
        self.data["mpl_sources"].pop()
        with self.assertRaisesRegex(ValueError, "MPL dependency"):
            credits.verify_inventory(self.data, ROOT)

    def test_rejects_missing_native_notice(self):
        """Licenses for native libraries and the embedded iTerm themes cannot disappear."""
        self.data["components"] = [item for item in self.data["components"] if item["name"] != "iTerm2 Color Schemes"]
        with self.assertRaisesRegex(ValueError, "native component"):
            credits.verify_inventory(self.data, ROOT)

    def test_renders_escaped_offline_page(self):
        """The distributable page includes exact source links and escapes upstream HTML."""
        self.data["packages"][0]["authors"].append("<script>alert(1)</script>")
        page = credits.render_page(self.data)
        self.assertIn("&lt;script&gt;alert(1)&lt;/script&gt;", page)
        self.assertNotIn("<script>", page)
        self.assertIn("iTerm2 Color Schemes", page)
        self.assertIn("option-ext-0.2.0.crate", page)
        self.assertIn("Some bindings".lower(), page.lower())
        self.assertIn("uncertain", page)
        self.assertNotIn("<script src=", page)


if __name__ == "__main__":
    unittest.main()
