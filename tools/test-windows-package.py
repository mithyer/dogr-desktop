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
    """Build inert PE32+ headers with the selected architecture, subsystem and certificate table offset."""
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


def installer_fixture(machine: int = 0x014C, subsystem: int = 2, certificate: int = 0,
                      *, version: str = VERSION, product: str = "Dogr", marker: bytes = b"Inno Setup") -> bytes:
    """Build inert PE32 Inno Setup headers with the selected subsystem, certificate table and markers."""
    raw = bytearray(512)
    raw[:2] = b"MZ"
    struct.pack_into("<I", raw, 60, 64)
    raw[64:68] = b"PE\0\0"
    struct.pack_into("<HH", raw, 68, machine, 1)
    struct.pack_into("<HH", raw, 84, 224, 2)
    struct.pack_into("<H", raw, 88, 0x010b)
    struct.pack_into("<H", raw, 156, subsystem)
    struct.pack_into("<I", raw, 180, 16)
    struct.pack_into("<I", raw, 216, certificate)
    return (bytes(raw) + marker + b"\0" + product.encode("utf-16le") + b"\0"
            + f"{version}.0".encode("utf-16le") + b"\0")


# TEST:tools/windows_package.py[verify_executable,verify_installer,package,verify_assets]
class WindowsPackageTests(unittest.TestCase):
    """Exercise the independent package and verifier, including failure before replacing existing output."""

    def test_rejects_wrong_binary(self):
        """Reject other CPUs, console apps, unexpected signatures, truncated headers and an older source stamp."""
        for content in (fixture(machine=0x14c), fixture(subsystem=3), fixture(certificate=512),
                        fixture()[:150], fixture().replace(COMMIT.encode(), b"2" * 40)):
            with self.subTest(size=len(content)), self.assertRaises(ValueError):
                package.verify_executable(io.BytesIO(content), len(content), VERSION, COMMIT)
        signed = fixture(certificate=512)
        package.verify_executable(io.BytesIO(signed), len(signed), VERSION, COMMIT, require_signed=True)
        with self.assertRaises(ValueError):
            package.verify_executable(io.BytesIO(fixture()), len(fixture()), VERSION, COMMIT, require_signed=True)

    def test_installer_verification_checks_pe_and_signature(self):
        """Validate PE32 Inno Setup headers, product/version markers and matching signature expectations."""
        unsigned = installer_fixture()
        package.verify_installer(io.BytesIO(unsigned), len(unsigned), VERSION, require_signed=False)
        signed = installer_fixture(certificate=512)
        package.verify_installer(io.BytesIO(signed), len(signed), VERSION, require_signed=True)
        for bad in (installer_fixture(subsystem=3), installer_fixture(marker=b"Other"),
                    installer_fixture(product="Other"), installer_fixture(version="9.9.9")):
            with self.subTest(size=len(bad)), self.assertRaises(ValueError):
                package.verify_installer(io.BytesIO(bad), len(bad), VERSION, require_signed=False)
        with self.assertRaisesRegex(ValueError, "signed"):
            package.verify_installer(io.BytesIO(unsigned), len(unsigned), VERSION, require_signed=True)
        with self.assertRaisesRegex(ValueError, "unsigned"):
            package.verify_installer(io.BytesIO(signed), len(signed), VERSION, require_signed=False)

    @mock.patch.object(package, "checked_credits", return_value=b"Offline notices")
    def test_round_trip_and_no_overwrite(self, _credits):
        """Check installer + ZIP packaging, combined SHA256SUMS and no overwrite on existing output."""
        def fake_compile(_root, _staging, out_dir, base_name, version, **_kw):
            """Write an inert PE32 Inno Setup fixture instead of invoking ISCC.exe."""
            built = out_dir / f"{base_name}.exe"
            built.write_bytes(installer_fixture(version=version))
            return built

        with tempfile.TemporaryDirectory(prefix="dogr-win-zip-") as temp:
            root = Path(temp)
            exe, output = root / "dogr-app.exe", root / "output"
            exe.write_bytes(fixture())
            with mock.patch.object(package, "compile_installer", side_effect=fake_compile) as compile_mock:
                package.package(root, exe, output, VERSION, COMMIT)
            compile_mock.assert_called_once()
            installer, archive, sums, notes = package.verify_assets(root, output, VERSION, COMMIT)
            self.assertEqual(installer.name, package.installer_name(VERSION, COMMIT))
            with zipfile.ZipFile(archive) as contents:
                self.assertEqual(contents.read("Dogr.exe"), exe.read_bytes())
                self.assertEqual(contents.read(package.credits.CREDITS_NAME), b"Offline notices")
            self.assertIn(b"Unsigned preview", notes.read_bytes())
            self.assertIn(b"-setup.exe", notes.read_bytes())
            self.assertEqual(sums.read_bytes(), package.checksum_line(installer) + package.checksum_line(archive))
            with self.assertRaisesRegex(ValueError, "new package directory"):
                package.package(root, exe, output, VERSION, COMMIT)
            sums.write_bytes(b"not the checksum")
            with self.assertRaisesRegex(ValueError, "checksums"):
                package.verify_assets(root, output, VERSION, COMMIT)

    @mock.patch.object(package, "checked_credits", return_value=b"Reviewed notices")
    def test_signed_packaging_with_prebuilt_installer(self, _credits):
        """Verify signed exe and signed installer packaging without recompiling ISCC."""
        with tempfile.TemporaryDirectory(prefix="dogr-win-signed-") as temp:
            root = Path(temp)
            exe, prebuilt, output = root / "dogr-app.exe", root / "setup.exe", root / "output"
            exe.write_bytes(fixture(certificate=512))
            prebuilt.write_bytes(installer_fixture(certificate=512))
            package.package(root, exe, output, VERSION, COMMIT, installer=prebuilt, require_signed=True)
            installer, archive, _sums, notes = package.verify_assets(root, output, VERSION, COMMIT, signed=True)
            self.assertEqual(installer.read_bytes(), prebuilt.read_bytes())
            self.assertIn(b"SignPath.io", notes.read_bytes())
            self.assertIn(b"SignPath Foundation", notes.read_bytes())
            with self.assertRaises(ValueError):
                package.verify_assets(root, output, VERSION, COMMIT, signed=False)
            self.assertTrue(archive.is_file())

    @mock.patch.object(package, "checked_credits", return_value=b"Reviewed notices")
    def test_rechecks_archive_contents(self, _credits):
        """A new outer checksum must not legitimize stale metadata, missing notices or extra files."""
        def fake_compile(_root, _staging, out_dir, base_name, version, **_kw):
            """Write an inert PE32 Inno Setup fixture instead of invoking ISCC.exe."""
            built = out_dir / f"{base_name}.exe"
            built.write_bytes(installer_fixture(version=version))
            return built

        with tempfile.TemporaryDirectory(prefix="dogr-win-verify-") as temp:
            root = Path(temp)
            exe, output = root / "dogr-app.exe", root / "output"
            exe.write_bytes(fixture())
            with mock.patch.object(package, "compile_installer", side_effect=fake_compile):
                package.package(root, exe, output, VERSION, COMMIT)
            installer = output / package.installer_name(VERSION, COMMIT)
            archive = output / package.asset_name(VERSION, COMMIT)
            with zipfile.ZipFile(archive) as contents:
                files = {name: contents.read(name) for name in contents.namelist()}
            for name in (package.METADATA, package.credits.CREDITS_NAME, "extra.txt", package.EXECUTABLE):
                with self.subTest(name=name):
                    with zipfile.ZipFile(archive, "w") as contents:
                        for entry, value in (files | {name: b"unexpected"}).items():
                            contents.writestr(entry, value)
                    (output / "SHA256SUMS").write_bytes(
                        package.checksum_line(installer) + package.checksum_line(archive)
                    )
                    with self.assertRaises(ValueError):
                        package.verify_assets(root, output, VERSION, COMMIT)

    def test_installer_script_requirements(self):
        """Ensure the Inno Setup script enforces per-user install, 12 languages and VC++ runtime check."""
        script = package.INSTALLER_SCRIPT.read_text(encoding="utf-8")
        for expected in (
            "PrivilegesRequired=lowest",
            r"DefaultDirName={localappdata}\Programs\Dogr",
            "CloseApplicationsFilter=Dogr.exe",
            "RestartApplications=yes",
            "SignedUninstaller=yes",
            "https://aka.ms/vs/17/release/vc_redist.x64.exe",
            "VerifyMicrosoftSignature",
            "/install /quiet /norestart",
            "O=Microsoft Corporation",
            "AddBackslash(CompilerPath)",
            r"Languages\Unofficial\ChineseSimplified.isl",
        ):
            self.assertIn(expected, script)
        for lang in ("Default.isl", "German.isl", "Spanish.isl", "Korean.isl", "Japanese.isl",
                     "ChineseSimplified.isl", "ChineseTraditional.isl", "Russian.isl", "Italian.isl",
                     "French.isl", "BrazilianPortuguese.isl", "Turkish.isl"):
            self.assertIn(lang, script)
        build_rs = (package.TOOLS_DIR.parent / "crates/dogr-app/build.rs").read_text(encoding="utf-8")
        for token in ("1 VERSIONINFO", 'VALUE "ProductName", "Dogr"', 'VALUE "ProductVersion", "{version}"'):
            self.assertIn(token, build_rs)

    @mock.patch.object(package, "checked_credits", return_value=b"Offline notices")
    def test_preview_display_version_labels_assets_and_notes(self, _credits):
        """Preview display_version labels filenames and notes while keeping plain Cargo version in metadata."""
        def fake_compile(_root, _staging, out_dir, base_name, version, **_kw):
            """Write an inert PE32 Inno Setup fixture with plain X.Y.Z metadata."""
            built = out_dir / f"{base_name}.exe"
            built.write_bytes(installer_fixture(version=version))
            return built

        with tempfile.TemporaryDirectory(prefix="dogr-win-preview-") as temp:
            exe = Path(temp) / "dogr-app.exe"
            output = Path(temp) / "output"
            exe.write_bytes(fixture())
            preview = f"{VERSION}-preview.2"
            with mock.patch.object(package, "compile_installer", side_effect=fake_compile):
                package.package(Path(temp), exe, output, VERSION, COMMIT, display_version=preview)
            installer, archive, _sums, notes = package.verify_assets(
                Path(temp), output, VERSION, COMMIT, display_version=preview
            )
            self.assertIn(preview, installer.name)
            self.assertIn(preview, archive.name)
            self.assertIn(f"# Dogr {preview} for Windows x64".encode("utf-8"), notes.read_bytes())
            with self.assertRaises(ValueError):
                package.verify_assets(Path(temp), output, VERSION, COMMIT)
            with self.assertRaises(ValueError):
                package.asset_name(VERSION, COMMIT, display_version="0.9.9-preview.1")


if __name__ == "__main__":
    unittest.main()
