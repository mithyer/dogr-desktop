#!/usr/bin/env python3
"""Verify Linux release packaging using inert ELF byte fixtures, never executing binaries or contacting GitHub."""

import io
from pathlib import Path
import struct
import tarfile
import tempfile
import unittest
from unittest import mock

import linux_package as package


VERSION, COMMIT = "0.2.6", "1" * 40


def elf_fixture(machine: int = 0x3E, ei_class: int = 2, e_type: int = 3,
                stamp: str | None = None) -> bytes:
    """Build inert 64-bit ELF headers with the selected CPU architecture and release stamp."""
    raw = bytearray(128)
    raw[:4] = b"\x7fELF"
    raw[4] = ei_class
    raw[5] = 1
    raw[6] = 1
    struct.pack_into("<HHI", raw, 16, e_type, machine, 1)
    text = f"DOGR-BUILD:{VERSION}:{COMMIT}:release\0" if stamp is None else stamp
    return bytes(raw) + text.encode("ascii")


def make_source_root(root: Path) -> None:
    """Populate the minimal checked-in icon and license files needed by linux_package."""
    (root / "resources").mkdir(parents=True, exist_ok=True)
    (root / "resources/app-icon.svg").write_text("<svg/>", encoding="utf-8")
    (root / "LICENSE").write_text("Apache License 2.0", encoding="utf-8")


# TEST:tools/linux_package.py[verify_executable,package,verify_assets]
class LinuxPackageTests(unittest.TestCase):
    """Exercise Linux ELF validation, deterministic tar.gz packaging and tamper rejection."""

    def test_rejects_wrong_binary(self):
        """Reject wrong CPUs, non-ELF64 inputs, non-executable types and mismatched stamps."""
        for bad in (
            elf_fixture(machine=0xB7),
            elf_fixture(ei_class=1),
            elf_fixture(e_type=1),
            elf_fixture()[:32],
            elf_fixture(stamp=f"DOGR-BUILD:{VERSION}:{'2' * 40}:release\0"),
            elf_fixture(stamp=f"DOGR-BUILD:{VERSION}:{COMMIT}:debug\0"),
        ):
            with self.subTest(size=len(bad)), self.assertRaises(ValueError):
                package.verify_executable(io.BytesIO(bad), len(bad), VERSION, COMMIT, "linux-x86_64")
        # Arm64 accepts machine 0xB7 and rejects 0x3E.
        arm = elf_fixture(machine=0xB7)
        package.verify_executable(io.BytesIO(arm), len(arm), VERSION, COMMIT, "linux-arm64")

    @mock.patch.object(package, "checked_credits", return_value=b"Linux offline notices")
    def test_round_trip_and_no_overwrite(self, credits_mock):
        """Package both Linux architectures, verify entries and refuse overwriting output."""
        for target, machine in (("linux-x86_64", 0x3E), ("linux-arm64", 0xB7)):
            with self.subTest(target=target), tempfile.TemporaryDirectory(prefix="dogr-linux-pkg-") as temp:
                root = Path(temp) / "src"
                make_source_root(root)
                exe = Path(temp) / "dogr-app"
                output = Path(temp) / "output"
                exe.write_bytes(elf_fixture(machine=machine))
                package.package(root, exe, output, VERSION, COMMIT, target)
                archive, sums, notes = package.verify_assets(root, output, VERSION, COMMIT, target)
                with tarfile.open(archive, "r:gz") as contents:
                    names = set(contents.getnames())
                    self.assertEqual(names, {
                        package.EXECUTABLE, package.DESKTOP_FILE, package.ICON_FILE,
                        package.INSTALLER, package.METADATA, package.LICENSE_FILE, package.NOTICES_FILE,
                    })
                    notices = contents.extractfile(package.NOTICES_FILE)
                    assert notices is not None
                    self.assertEqual(notices.read(), b"Linux offline notices")
                    self.assertEqual(contents.getmember(package.EXECUTABLE).mode & 0o777, 0o755)
                    self.assertEqual(contents.getmember(package.INSTALLER).mode & 0o777, 0o755)
                    installer = contents.extractfile(package.INSTALLER)
                    assert installer is not None
                    self.assertIn(b'install -m 0644 "$here/build-info.json" "$lib_dir/build-info.json"', installer.read())
                notes_bytes = notes.read_bytes()
                self.assertIn(b"Portable unsigned archive", notes_bytes)
                self.assertIn(b"verified in-app updates", notes_bytes)
                self.assertEqual(sums.read_bytes(), package.checksum_line(archive))
                with self.assertRaisesRegex(ValueError, "new package directory"):
                    package.package(root, exe, output, VERSION, COMMIT, target)
                sums.write_bytes(b"bad")
                with self.assertRaisesRegex(ValueError, "checksums"):
                    package.verify_assets(root, output, VERSION, COMMIT, target)
        self.assertEqual(credits_mock.call_count, 6)

    @mock.patch.object(package, "checked_credits", return_value=b"Reviewed notices")
    def test_rechecks_archive_contents_and_rejects_symlinks(self, _credits):
        """A recomputed checksum must never validate altered metadata, extra files or symlinks."""
        with tempfile.TemporaryDirectory(prefix="dogr-linux-verify-") as temp:
            root = Path(temp) / "src"
            make_source_root(root)
            exe = Path(temp) / "dogr-app"
            output = Path(temp) / "output"
            exe.write_bytes(elf_fixture(machine=0x3E))
            package.package(root, exe, output, VERSION, COMMIT, "linux-x86_64")
            archive = output / package.asset_name("linux-x86_64", VERSION, COMMIT)
            with tarfile.open(archive, "r:gz") as contents:
                entries = {}
                for member in contents.getmembers():
                    extracted = contents.extractfile(member)
                    assert extracted is not None
                    entries[member.name] = (extracted.read(), member.mode)
            for name in (package.METADATA, package.NOTICES_FILE, "dogr/extra.txt", package.EXECUTABLE):
                with self.subTest(name=name):
                    with tarfile.open(archive, "w:gz") as contents:
                        for entry_name, (data, mode) in (entries | {name: (b"unexpected", 0o644)}).items():
                            package._add_tar_bytes(contents, entry_name, data, mode)
                    (output / "SHA256SUMS").write_bytes(package.checksum_line(archive))
                    with self.assertRaises(ValueError):
                        package.verify_assets(root, output, VERSION, COMMIT, "linux-x86_64")
            # Symlink entries inside the archive must be rejected before unpacking.
            with tarfile.open(archive, "w:gz") as contents:
                for entry_name, (data, mode) in entries.items():
                    package._add_tar_bytes(contents, entry_name, data, mode)
                link = tarfile.TarInfo(name="dogr/escape")
                link.type = tarfile.SYMTYPE
                link.linkname = "/etc/passwd"
                contents.addfile(link)
            (output / "SHA256SUMS").write_bytes(package.checksum_line(archive))
            with self.assertRaises(ValueError):
                package.verify_assets(root, output, VERSION, COMMIT, "linux-x86_64")

    @mock.patch.object(package, "checked_credits", return_value=b"Linux offline notices")
    def test_preview_display_version_labels_assets_and_notes(self, _credits):
        """Preview display_version labels the archive and notes while keeping plain Cargo version in build-info."""
        with tempfile.TemporaryDirectory(prefix="dogr-linux-preview-") as temp:
            root = Path(temp) / "src"
            make_source_root(root)
            exe = Path(temp) / "dogr-app"
            output = Path(temp) / "output"
            exe.write_bytes(elf_fixture(machine=0x3E))
            preview = f"{VERSION}-preview.2"
            package.package(root, exe, output, VERSION, COMMIT, "linux-x86_64", display_version=preview)
            archive, _sums, notes = package.verify_assets(
                root, output, VERSION, COMMIT, "linux-x86_64", display_version=preview
            )
            self.assertIn(preview, archive.name)
            notes_text = notes.read_text(encoding="utf-8")
            self.assertIn(f"# Dogr {preview} for Linux x64", notes_text)
            self.assertIn(archive.name, notes_text)
            with self.assertRaises(ValueError):
                package.verify_assets(root, output, VERSION, COMMIT, "linux-x86_64")
            with self.assertRaises(ValueError):
                package.asset_name("linux-x86_64", VERSION, COMMIT, display_version="9.9.9-preview.1")


if __name__ == "__main__":
    unittest.main()
