#!/usr/bin/env python3
"""Exercise the low-level macOS packager in scratch Git worktrees without signing a real app.

Run: python3 tools/test-package-macos.py
"""

import os
from pathlib import Path
import plistlib
import subprocess
import tempfile
import unittest


# Use the tracked packager but direct every input and output to a scratch checkout.
PACKAGER = Path(__file__).resolve().with_name("package-macos.sh")


class PackageTests(unittest.TestCase):
    """Verify profile selection and explicit commit checks without touching installed apps."""

    def setUp(self):
        """Create a clean Git checkout, fake signing tools and two fake executable profiles."""
        self.temp = tempfile.TemporaryDirectory(prefix="dogr-package-test-", dir="/tmp")
        self.base = Path(self.temp.name)
        self.repo = self.base / "worktree"
        self.repo.mkdir()
        subprocess.run(["git", "init", "-q", str(self.repo)], check=True)
        manifest = self.repo / "crates/dogr-app/Cargo.toml"
        manifest.parent.mkdir(parents=True)
        manifest.write_text('[package]\nname = "dogr-app"\nversion = "0.1.0"\n', encoding="utf-8")
        (self.repo / ".gitignore").write_text("target/\n", encoding="utf-8")
        self.git("add", ".")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "first")
        self.commit = self.git("rev-parse", "HEAD")
        self.label = self.git("rev-parse", "--short=6", "HEAD")
        for profile in ("debug", "release"):
            binary = self.repo / "target" / profile / "dogr-app"
            binary.parent.mkdir(parents=True)
            binary.write_text(f"synthetic {profile} binary {self.label}\n", encoding="utf-8")
            binary.chmod(0o755)
        self.bin = self.base / "bin"
        self.bin.mkdir()
        for name in ("codesign", "plutil"):
            tool = self.bin / name
            tool.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            tool.chmod(0o755)
        self.env = os.environ.copy()
        self.env.pop("DOGR_APP_ICON", None)
        self.env.update(DOGR_PACKAGE_WORKTREE=str(self.repo), PATH=f"{self.bin}:{self.env['PATH']}")

    def tearDown(self):
        """Remove only this test's scratch directory."""
        self.temp.cleanup()

    def git(self, *args):
        """Run Git in the scratch checkout and return its trimmed output.

        Args:
            *args: Arguments to Git.

        Returns:
            The command's standard output.
        """
        result = subprocess.run(["git", *args], cwd=self.repo, capture_output=True, text=True, check=True)
        return result.stdout.strip()

    def package(self, *args):
        """Run the real packaging shell script with isolated inputs and stubbed signing.

        Args:
            *args: Command-line options passed to the packager.

        Returns:
            The completed process, including its output and exit status.
        """
        return subprocess.run(["sh", str(PACKAGER), *args], cwd=self.base, env=self.env,
                              capture_output=True, text=True, check=False)

    def test_debug_and_release_read_the_correct_binary(self):
        """Each profile records the selected commit and uses its own binary."""
        for profile, extra in (("debug", ["--debug"]), ("release", [])):
            result = self.package("--no-build", "--commit", self.commit, *extra)
            self.assertEqual(result.returncode, 0, result.stderr)
            app = self.repo / "target/package/Dogr.app/Contents"
            info = plistlib.loads((app / "Info.plist").read_bytes())
            self.assertEqual(info["DogrGitCommit"], self.label)
            self.assertEqual(info["DogrGitCommitFull"], self.commit)
            self.assertEqual(info["DogrBuildProfile"], profile)
            self.assertEqual((app / "MacOS/dogr-app").read_text(), f"synthetic {profile} binary {self.label}\n")

    def test_checked_in_icon_and_compatibility_override(self):
        """A checkout uses its own icon unless the queue explicitly selects a legacy snapshot."""
        resources = self.repo / "resources"
        resources.mkdir()
        (resources / "app-icon.svg").write_text("<svg>\n<!-- checkout icon -->\n</svg>\n", encoding="utf-8")
        compatibility = self.base / "legacy icon.svg"
        compatibility.write_text("<svg>\n<!-- compatibility icon -->\n</svg>\n", encoding="utf-8")
        # The fake converters only create their output; the wrapped SVG reveals which input was selected.
        for name in ("rsvg-convert", "iconutil"):
            tool = self.bin / name
            tool.write_text("#!/bin/sh\nfor last do :; done\n: > \"$last\"\n", encoding="utf-8")
            tool.chmod(0o755)
        (self.bin / "sips").write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        (self.bin / "sips").chmod(0o755)
        result = self.package("--no-build")
        self.assertEqual(result.returncode, 0, result.stderr)
        wrapped = self.repo / "target/package/icon/wrapped.svg"
        self.assertIn("checkout icon", wrapped.read_text(encoding="utf-8"))
        self.env["DOGR_APP_ICON"] = str(compatibility)
        result = self.package("--no-build")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("compatibility icon", wrapped.read_text(encoding="utf-8"))

    def test_wrong_or_dirty_commit_never_replaces_bundle(self):
        """A mismatching or dirty checkout is rejected before an old bundle is touched."""
        self.assertEqual(self.package("--no-build", "--commit", self.commit).returncode, 0)
        marker = self.repo / "target/package/Dogr.app/marker"
        marker.write_text("keep", encoding="utf-8")
        (self.repo / "uncommitted").write_text("dirty", encoding="utf-8")
        result = self.package("--no-build", "--commit", self.commit)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match a clean checkout", result.stderr)
        self.assertEqual(marker.read_text(), "keep")
        (self.repo / "uncommitted").unlink()
        (self.repo / "change").write_text("new", encoding="utf-8")
        self.git("add", "change")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "second")
        result = self.package("--no-build", "--commit", self.commit)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match a clean checkout", result.stderr)
        self.assertEqual(marker.read_text(), "keep")

    def test_stale_binary_is_refused_before_replacement(self):
        """A pinned checkout must not wrap a binary lacking its commit label."""
        self.assertEqual(self.package("--no-build", "--commit", self.commit).returncode, 0)
        marker = self.repo / "target/package/Dogr.app/marker"
        marker.write_text("keep", encoding="utf-8")
        (self.repo / "target/release/dogr-app").write_text("stale binary", encoding="utf-8")
        result = self.package("--no-build", "--commit", self.commit)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not contain the requested commit label", result.stderr)
        self.assertEqual(marker.read_text(), "keep")

    # TEST:tools/package-macos.sh[--target]
    def test_intel_target_has_a_separate_bundle(self):
        """An Intel-targeted build never replaces the host bundle."""
        self.assertEqual(self.package("--no-build", "--commit", self.commit).returncode, 0)
        host = self.repo / "target/package/Dogr.app/marker"
        host.write_text("keep", encoding="utf-8")
        binary = self.repo / "target/x86_64-apple-darwin/release/dogr-app"
        binary.parent.mkdir(parents=True)
        binary.write_text(f"synthetic intel binary {self.label}\n", encoding="utf-8")
        binary.chmod(0o755)
        result = self.package("--no-build", "--commit", self.commit, "--target", "x86_64-apple-darwin")
        self.assertEqual(result.returncode, 0, result.stderr)
        intel = self.repo / "target/package/x86_64-apple-darwin/Dogr.app/Contents/MacOS/dogr-app"
        self.assertEqual(intel.read_text(encoding="utf-8"), f"synthetic intel binary {self.label}\n")
        self.assertEqual(host.read_text(encoding="utf-8"), "keep")
        self.assertNotEqual(self.package("--target", "x86_64-unknown-linux-gnu").returncode, 0)

    # TEST:tools/package-macos.sh[target_dir]
    def test_moved_target_folder_is_found(self):
        """With a target folder moved off the clone (external build disk), the binary and the bundle use it."""
        moved = self.base / "external disk" / "targets" / "clone"
        binary = moved / "release/dogr-app"
        binary.parent.mkdir(parents=True)
        binary.write_text(f"synthetic moved binary {self.label}\n", encoding="utf-8")
        binary.chmod(0o755)
        # A stand-in for `cargo metadata` that names the moved folder, as cargo does when `.cargo/local.toml` sets it.
        cargo = self.bin / "cargo"
        cargo.write_text(f'#!/bin/sh\n[ "$1" = metadata ] || exit 1\necho \'{{"target_directory": "{moved}"}}\'\n',
                         encoding="utf-8")
        cargo.chmod(0o755)
        result = self.package("--no-build", "--commit", self.commit)
        self.assertEqual(result.returncode, 0, result.stderr)
        moved_app = moved / "package/Dogr.app/Contents/MacOS/dogr-app"
        self.assertEqual(moved_app.read_text(encoding="utf-8"), f"synthetic moved binary {self.label}\n")
        self.assertFalse((self.repo / "target/package").exists())

    def test_commit_requires_an_argument(self):
        """A missing commit option value is an error rather than an unpinned build."""
        result = self.package("--commit")
        self.assertEqual(result.returncode, 2)
        self.assertIn("--commit needs a commit", result.stderr)

    # TEST:tools/package-macos.sh[--preview-build]
    def test_preview_build_records_plist_and_rejects_bad_values(self):
        """--preview-build writes DogrPreviewBuild into Info.plist and rejects zero or non-digits."""
        result = self.package("--no-build", "--commit", self.commit, "--preview-build", "2")
        self.assertEqual(result.returncode, 0, result.stderr)
        info = plistlib.loads((self.repo / "target/package/Dogr.app/Contents/Info.plist").read_bytes())
        self.assertEqual(info.get("DogrPreviewBuild"), "2")
        self.assertIn("-preview.2", result.stdout)
        # Without --preview-build the key is omitted.
        plain = self.package("--no-build", "--commit", self.commit)
        self.assertEqual(plain.returncode, 0, plain.stderr)
        plain_info = plistlib.loads((self.repo / "target/package/Dogr.app/Contents/Info.plist").read_bytes())
        self.assertNotIn("DogrPreviewBuild", plain_info)
        for bad in ("0", "-1", "02", "abc"):
            failed = self.package("--no-build", "--commit", self.commit, "--preview-build", bad)
            self.assertEqual(failed.returncode, 2)


if __name__ == "__main__":
    unittest.main()
