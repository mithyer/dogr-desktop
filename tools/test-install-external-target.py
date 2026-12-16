#!/usr/bin/env python3
"""Test the external target setup in scratch folders, with a real cargo and toy crates (nothing of the owner's is touched).

Run: python3 tools/test-install-external-target.py
"""

import importlib.util
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


# Load the hyphenated tool as a module.
TOOL = Path(__file__).with_name("install-external-target.py")
SPEC = importlib.util.spec_from_file_location("install_external_target", TOOL)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError(f"Cannot load {TOOL}")
INSTALL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(INSTALL)

# The tracked line that lets a clone opt in; the same text as the repository's `.cargo/config.toml`.
INCLUDE = 'include = [{ path = "local.toml", optional = true }]\n'


def toy_crate(folder: Path, name: str) -> None:
    """Create a one-file binary crate.

    Args:
        folder: Where the crate goes.
        name: The package name.
    """
    (folder / "src").mkdir(parents=True)
    (folder / "Cargo.toml").write_text(f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n',
                                       encoding="utf-8")
    (folder / "src/main.rs").write_text("fn main() {}\n", encoding="utf-8")


class InstallTests(unittest.TestCase):
    """Exercise naming, the disk check, the generated files, removal and a real cargo build."""

    def setUp(self):
        """Create a clone with a nested library checkout and a fake external disk, all under /tmp."""
        self.temp = tempfile.TemporaryDirectory(prefix="dogr-external-target-test-", dir="/tmp")
        self.base = Path(self.temp.name)
        self.clone = self.base / "clone"
        self.root = self.base / "disk"
        self.root.mkdir()
        toy_crate(self.clone, "desktop")
        (self.clone / ".cargo").mkdir()
        (self.clone / ".cargo/config.toml").write_text(INCLUDE, encoding="utf-8")
        # The library checkout is a separate Git repository and a separate cargo workspace inside the clone.
        toy_crate(self.clone / "dogr-shell", "library")
        subprocess.run(["git", "init", "-q", str(self.clone / "dogr-shell")], check=True)

    def tearDown(self):
        """Remove only this test's scratch folder."""
        self.temp.cleanup()

    def add_backend(self, with_include: bool) -> Path:
        """Add the optional backend checkout: a third cargo workspace and Git repository with a tracked config.

        Args:
            with_include: True for a commit whose `.cargo/config.toml` includes `local.toml`, False for an older one.

        Returns:
            The backend checkout's folder. Calling it again only replaces the tracked config, as a checkout of another
            commit would.
        """
        backend = self.clone / "dogr-backend"
        if not backend.exists():
            toy_crate(backend, "backend")
            # The real backend is a workspace root of its own.
            manifest = backend / "Cargo.toml"
            manifest.write_text(manifest.read_text(encoding="utf-8") + "\n[workspace]\n", encoding="utf-8")
            (backend / ".cargo").mkdir()
            subprocess.run(["git", "init", "-q", str(backend)], check=True)
        # The real file also holds a Windows setting; only the include line decides what the tool does.
        older = '[target.x86_64-pc-windows-msvc]\nrustflags = ["-C", "target-feature=+crt-static"]\n'
        (backend / ".cargo/config.toml").write_text(INCLUDE + older if with_include else older, encoding="utf-8")
        return backend

    def test_target_names_differ_per_clone(self):
        """Two clones with the same folder name get different target folders."""
        one = INSTALL.target_name(self.base / "a" / "main")
        two = INSTALL.target_name(self.base / "b" / "main")
        self.assertNotEqual(one, two)
        self.assertTrue(one.startswith("main-"))
        self.assertEqual(INSTALL.target_name(self.base / "odd name!"), INSTALL.target_name(self.base / "odd name!"))
        self.assertRegex(INSTALL.target_name(self.base / "odd name!"), r"^odd_name_-[0-9a-f]{6}$")

    def test_volume_must_be_mounted(self):
        """A root below an unmounted volume is refused; a local root is allowed."""
        INSTALL.check_volume(self.root)
        with self.assertRaises(INSTALL.Refusal):
            INSTALL.check_volume(Path("/Volumes/DogrTestNoSuchDisk/dogr-desktop"))
        with self.assertRaises(INSTALL.Refusal):
            INSTALL.check_volume(Path("/Volumes"))

    def test_local_file_names_target_and_cache(self):
        """The generated file holds the target folder, and the cache only when a wrapper is given."""
        target = Path("/Volumes/X/targets/clone-abc123")
        cache = Path("/Volumes/X/sccache")
        zig_cache = Path("/Volumes/X/zig-cache")
        with_cache = INSTALL.local_toml(target, "/opt/homebrew/bin/sccache", cache, zig_cache)
        self.assertTrue(with_cache.startswith(INSTALL.HEADER))
        self.assertIn('target-dir = "/Volumes/X/targets/clone-abc123"', with_cache)
        self.assertIn('rustc-wrapper = "/opt/homebrew/bin/sccache"', with_cache)
        self.assertIn('SCCACHE_DIR = { value = "/Volumes/X/sccache", force = false }', with_cache)
        # A server of its own: a stray `sccache --show-stats` in a plain shell must not decide the cache folder.
        self.assertIn(f'SCCACHE_SERVER_PORT = {{ value = "{INSTALL.SCCACHE_PORT}", force = false }}', with_cache)
        self.assertNotEqual(INSTALL.SCCACHE_PORT, "4226")
        # The Zig cache does not depend on sccache: it is the one that saves the 70 s build of libghostty.
        self.assertIn('DOGR_ZIG_CACHE_DIR = { value = "/Volumes/X/zig-cache", force = false }', with_cache)
        without = INSTALL.local_toml(target, None, cache, zig_cache)
        self.assertNotIn("rustc-wrapper", without)
        self.assertNotIn("SCCACHE", without)
        self.assertIn("DOGR_ZIG_CACHE_DIR", without)

    def test_install_sets_up_both_workspaces(self):
        """Both folders, both files and the Git exclusion exist; running again changes nothing."""
        lines = INSTALL.install(self.clone, self.root, "/opt/homebrew/bin/sccache")
        name = INSTALL.target_name(self.clone)
        for folder in (self.root / "targets" / name, self.root / "targets" / f"{name}-dogr-shell"):
            self.assertEqual((folder / INSTALL.MARKER).read_text(encoding="utf-8").strip(), str(self.clone.resolve()))
        self.assertTrue((self.root / "sccache").is_dir())
        self.assertTrue((self.root / "zig-cache").is_dir())
        self.assertIn(str(self.root / "targets" / name), (self.clone / ".cargo/local.toml").read_text(encoding="utf-8"))
        shell_config = (self.clone / "dogr-shell/.cargo/config.toml").read_text(encoding="utf-8")
        self.assertIn(f"{name}-dogr-shell", shell_config)
        self.assertTrue(any("compiler cache" in line for line in lines))
        # The generated library file is invisible to the library checkout's own Git.
        untracked = subprocess.run(["git", "-C", str(self.clone / "dogr-shell"), "status", "--porcelain",
                                    "--untracked-files=all"], capture_output=True, text=True, check=True).stdout
        self.assertNotIn(".cargo", untracked)
        before = (self.clone / ".cargo/local.toml").read_text(encoding="utf-8")
        INSTALL.install(self.clone, self.root, "/opt/homebrew/bin/sccache")
        self.assertEqual(before, (self.clone / ".cargo/local.toml").read_text(encoding="utf-8"))
        exclude = Path(subprocess.run(["git", "-C", str(self.clone / "dogr-shell"), "rev-parse", "--path-format=absolute",
                                       "--git-path", "info/exclude"], capture_output=True, text=True,
                                      check=True).stdout.strip())
        self.assertEqual(exclude.read_text(encoding="utf-8").splitlines().count("/.cargo/config.toml"), 1)

    def test_status_reports_the_library_and_old_in_tree_targets(self):
        """`--status` names the library's target folder and warns about an old in-tree `target/` of each checkout."""
        shell = self.clone / "dogr-shell"
        # Before the install the library is reported as building into its own folder.
        self.assertTrue(any("dogr-shell" in line and "missing" in line for line in INSTALL.status(self.clone)))
        INSTALL.install(self.clone, self.root, None)
        folder = self.root / "targets" / f"{INSTALL.target_name(self.clone)}-dogr-shell"
        lines = INSTALL.status(self.clone)
        self.assertTrue(any(str(shell / ".cargo/config.toml") in line and "present" in line for line in lines))
        self.assertTrue(any(line.startswith("target-dir") and str(folder) in line for line in lines))
        self.assertFalse(any("an internal" in line for line in lines))
        # A leftover build folder inside the library is called out, so it can be deleted by hand.
        (shell / "target").mkdir()
        self.assertTrue(any(f"an internal {shell / 'target'} exists" == line for line in INSTALL.status(self.clone)))

    def test_foreign_files_and_other_clones_are_refused(self):
        """A file that is not ours is never overwritten, and nothing is half written."""
        (self.clone / ".cargo/local.toml").write_text("[build]\njobs = 2\n", encoding="utf-8")
        with self.assertRaises(INSTALL.Refusal):
            INSTALL.install(self.clone, self.root, None)
        self.assertEqual((self.clone / ".cargo/local.toml").read_text(encoding="utf-8"), "[build]\njobs = 2\n")
        self.assertFalse((self.root / "targets").exists())
        (self.clone / ".cargo/local.toml").unlink()
        # A target folder claimed by another clone is refused too.
        folder = self.root / "targets" / INSTALL.target_name(self.clone)
        folder.mkdir(parents=True)
        (folder / INSTALL.MARKER).write_text("/somewhere/else\n", encoding="utf-8")
        with self.assertRaises(INSTALL.Refusal):
            INSTALL.install(self.clone, self.root, None)

    def test_remove_deletes_only_our_files(self):
        """`--remove` deletes the generated files and keeps a file that is somebody else's."""
        INSTALL.install(self.clone, self.root, None)
        (self.clone / "dogr-shell/.cargo/config.toml").write_text("[build]\njobs = 2\n", encoding="utf-8")
        lines = INSTALL.remove(self.clone)
        self.assertFalse((self.clone / ".cargo/local.toml").exists())
        self.assertTrue((self.clone / "dogr-shell/.cargo/config.toml").exists())
        self.assertTrue(any("left" in line for line in lines))

    def test_backend_only_with_the_include_line(self):
        """The backend gets a folder of its own only when its commit includes local.toml; an older one is warned about."""
        backend = self.add_backend(with_include=False)
        lines = INSTALL.install(self.clone, self.root, None)
        name = INSTALL.target_name(self.clone)
        folder = self.root / "targets" / f"{name}-dogr-backend"
        # An older commit would ignore the file, so nothing is written and the output says why.
        self.assertFalse((backend / ".cargo/local.toml").exists())
        self.assertFalse(folder.exists())
        self.assertTrue(any(line.startswith("warning:") and "dogr-backend" in line for line in lines))
        self.assertTrue(any("older commit" in line for line in INSTALL.status(self.clone)))
        # A newer commit is set up, and running again changes nothing.
        self.add_backend(with_include=True)
        lines = INSTALL.install(self.clone, self.root, None)
        INSTALL.install(self.clone, self.root, None)
        self.assertFalse(any(line.startswith("warning:") for line in lines))
        self.assertEqual((folder / INSTALL.MARKER).read_text(encoding="utf-8").strip(), str(self.clone.resolve()))
        self.assertIn(str(folder), (backend / ".cargo/local.toml").read_text(encoding="utf-8"))
        self.assertTrue(any(str(folder) in line for line in INSTALL.status(self.clone)))
        # The generated file is invisible to the backend checkout's own Git, and listed once in its exclusion file.
        untracked = subprocess.run(["git", "-C", str(backend), "status", "--porcelain", "--untracked-files=all"],
                                   capture_output=True, text=True, check=True).stdout
        self.assertNotIn("local.toml", untracked)
        exclude = Path(subprocess.run(["git", "-C", str(backend), "rev-parse", "--path-format=absolute",
                                       "--git-path", "info/exclude"], capture_output=True, text=True,
                                      check=True).stdout.strip())
        self.assertEqual(exclude.read_text(encoding="utf-8").splitlines().count("/.cargo/local.toml"), 1)

    def test_remove_covers_the_backend_file(self):
        """`--remove` deletes the backend's generated file; a file that is somebody else's is refused and kept."""
        backend = self.add_backend(with_include=True)
        INSTALL.install(self.clone, self.root, None)
        INSTALL.remove(self.clone)
        self.assertFalse((backend / ".cargo/local.toml").exists())
        (backend / ".cargo/local.toml").write_text("[build]\njobs = 2\n", encoding="utf-8")
        with self.assertRaises(INSTALL.Refusal):
            INSTALL.install(self.clone, self.root, None)
        lines = INSTALL.remove(self.clone)
        self.assertEqual((backend / ".cargo/local.toml").read_text(encoding="utf-8"), "[build]\njobs = 2\n")
        self.assertTrue(any("left" in line and "dogr-backend" in line for line in lines))

    def test_cargo_builds_outside_the_clone(self):
        """A real cargo puts both workspaces' output on the external disk and leaves no target/ in the clone."""
        INSTALL.install(self.clone, self.root, None)
        name = INSTALL.target_name(self.clone)
        for crate, folder in ((self.clone, name), (self.clone / "dogr-shell", f"{name}-dogr-shell")):
            built = subprocess.run(["cargo", "build", "--offline"], cwd=crate, capture_output=True, text=True)
            self.assertEqual(built.returncode, 0, built.stderr)
            self.assertTrue((self.root / "targets" / folder / "debug").is_dir(), folder)
            self.assertFalse((crate / "target").exists(), f"{crate}/target was created")
        # The two workspaces did not share a folder.
        self.assertFalse((self.root / "targets" / name / "debug/library").exists())
        self.assertTrue((self.root / "targets" / f"{name}-dogr-shell" / "debug/library").exists())

    def test_cargo_keeps_the_backend_out_of_the_desktop_folder(self):
        """A real cargo: an older backend commit lands in the desktop's folder, a newer one in a folder of its own."""
        name = INSTALL.target_name(self.clone)
        desktop = self.root / "targets" / name
        backend_folder = self.root / "targets" / f"{name}-dogr-backend"
        backend = self.add_backend(with_include=False)
        INSTALL.install(self.clone, self.root, None)
        built = subprocess.run(["cargo", "build", "--offline"], cwd=backend, capture_output=True, text=True)
        self.assertEqual(built.returncode, 0, built.stderr)
        # The problem this setup exists to avoid: cargo also reads the outer folder's settings, so without a folder of
        # its own the backend is built into the desktop's.
        self.assertTrue((desktop / "debug/backend").exists())
        shutil.rmtree(desktop / "debug")
        self.add_backend(with_include=True)
        INSTALL.install(self.clone, self.root, None)
        built = subprocess.run(["cargo", "build", "--offline"], cwd=backend, capture_output=True, text=True)
        self.assertEqual(built.returncode, 0, built.stderr)
        self.assertTrue((backend_folder / "debug/backend").exists())
        self.assertFalse((desktop / "debug/backend").exists())
        self.assertFalse((backend / "target").exists())


if __name__ == "__main__":
    unittest.main()
