#!/usr/bin/env python3
"""Verify Windows release packaging using inert byte fixtures, never running a binary or contacting GitHub."""

import io
from pathlib import Path
import struct
import tempfile
import unittest
from unittest import mock
import zipfile

import windows_package as package


# All package tests use the same fixed version and full SHA as the embedded resource.
VERSION, COMMIT = "0.2.0", "1" * 40


def fixture(machine: int = 0x8664, subsystem: int = 2, certificate: int = 0) -> bytes:
    """Build inert PE headers with the selected architecture, subsystem and certificate table offset."""
    raw = bytearray(512)
    raw[:2] = b"MZ"
    struct.pack_into("<I", raw, 60, 64)
    raw[64:68] = b"PE\0\0"
    struct.pack_into("<HH", raw, 68, machine, 1)
    struct.pack_into("<HH", raw, 84, 240, 2)
    struct.pack_into("<H", raw, 88, 0x20b)
    struct.pack_into("<H", raw, 156, subsystem)
    struct.pack_into("<I", raw, 196, 16)
    struct.pack_into("<I", raw, 232, certificate)
    return bytes(raw) + f"DOGR-BUILD:{VERSION}:{COMMIT}:release\0".encode()


# TEST:tools/windows_package.py[verify_executable,package,verify_assets]
class WindowsPackageTests(unittest.TestCase):
    """Exercise the independent package and verifier, including failure before replacing existing output."""

    def test_rejects_wrong_binary(self):
        """Reject other CPUs, console apps, signed binaries, truncated headers and an older source stamp."""
        for content in (fixture(machine=0x14c), fixture(subsystem=3), fixture(certificate=512),
                        fixture()[:150], fixture().replace(COMMIT.encode(), b"2" * 40)):
            with self.subTest(size=len(content)), self.assertRaises(ValueError):
                package.verify_executable(io.BytesIO(content), len(content), VERSION, COMMIT)

    @mock.patch.object(package, "checked_credits", return_value=b"Offline notices")
    def test_round_trip_and_no_overwrite(self, _credits):
        """Check the extracted bytes and the detached checksum; refuse to reuse an existing directory."""
        with tempfile.TemporaryDirectory(prefix="dogr-win-zip-") as temp:
            root = Path(temp)
            exe, output = root / "dogr-app.exe", root / "output"
            exe.write_bytes(fixture())
            package.package(root, exe, output, VERSION, COMMIT)
            archive, sums, notes = package.verify_assets(root, output, VERSION, COMMIT)
            with zipfile.ZipFile(archive) as contents:
                self.assertEqual(contents.read("Dogr.exe"), exe.read_bytes())
                self.assertEqual(contents.read(package.credits.CREDITS_NAME), b"Offline notices")
            self.assertIn(b"Unsigned preview", notes.read_bytes())
            self.assertEqual(sums.read_bytes(), package.checksum_line(archive))
            with self.assertRaisesRegex(ValueError, "new package directory"):
                package.package(root, exe, output, VERSION, COMMIT)
            sums.write_bytes(b"not the checksum")
            with self.assertRaisesRegex(ValueError, "checksums"):
                package.verify_assets(root, output, VERSION, COMMIT)

    @mock.patch.object(package, "checked_credits", return_value=b"Reviewed notices")
    def test_rechecks_archive_contents(self, _credits):
        """A new outer checksum must not legitimize stale metadata, missing notices or extra files."""
        with tempfile.TemporaryDirectory(prefix="dogr-win-verify-") as temp:
            root = Path(temp)
            exe, output = root / "dogr-app.exe", root / "output"
            exe.write_bytes(fixture())
            package.package(root, exe, output, VERSION, COMMIT)
            archive = output / package.asset_name(VERSION, COMMIT)
            with zipfile.ZipFile(archive) as contents:
                files = {name: contents.read(name) for name in contents.namelist()}
            for name in (package.METADATA, package.credits.CREDITS_NAME, "extra.txt", package.EXECUTABLE):
                with self.subTest(name=name):
                    with zipfile.ZipFile(archive, "w") as contents:
                        for entry, value in (files | {name: b"unexpected"}).items():
                            contents.writestr(entry, value)
                    (output / "SHA256SUMS").write_bytes(package.checksum_line(archive))
                    with self.assertRaises(ValueError):
                        package.verify_assets(root, output, VERSION, COMMIT)


if __name__ == "__main__":
    unittest.main()
