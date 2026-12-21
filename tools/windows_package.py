"""Create and verify the Windows x64 installer and portable ZIP without running them.

TEST:tools/test-windows-package.py
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from typing import IO
import zipfile

import third_party_credits as credits


# Keep the portable archive concise and pair it with an Inno Setup per-user installer.
TARGET = "windows-x86_64"
EXECUTABLE = "Dogr.exe"
METADATA = "build-info.json"
MAX_EXE_BYTES = 256 * 1024 * 1024
MAX_INSTALLER_BYTES = 256 * 1024 * 1024
MAX_HEADER_OFFSET = 64 * 1024
TOOLS_DIR = Path(__file__).resolve().parent
INSTALLER_SCRIPT = TOOLS_DIR / "windows-installer.iss"
SIGN_HOOK = TOOLS_DIR / "windows-sign-hook.ps1"


def _resolve_display_version(version: str, display_version: str | None) -> str:
    """Validate an optional preview display version (`<version>-preview.<N>`) against a plain Cargo version."""
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("invalid Windows version or full source commit")
    if display_version is None:
        return version
    if (display_version != version
            and not re.fullmatch(rf"{re.escape(version)}-preview\.[1-9][0-9]*", display_version)):
        raise ValueError("invalid Windows preview display version")
    return display_version


def asset_name(version: str, commit: str, *, display_version: str | None = None) -> str:
    """Return the portable ZIP name for the given version and full source commit."""
    shown = _resolve_display_version(version, display_version)
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("invalid Windows version or full source commit")
    return f"Dogr-{shown}-{commit[:12]}-{TARGET}.zip"


def installer_base_name(version: str, commit: str, *, display_version: str | None = None) -> str:
    """Return the Inno Setup base filename (without extension) for the given version and full commit."""
    shown = _resolve_display_version(version, display_version)
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("invalid Windows version or full source commit")
    return f"Dogr-{shown}-{commit[:12]}-{TARGET}-setup"


def installer_name(version: str, commit: str, *, display_version: str | None = None) -> str:
    """Return the Inno Setup installer filename for the given version and full source commit."""
    return f"{installer_base_name(version, commit, display_version=display_version)}.exe"


def build_info(version: str, commit: str) -> bytes:
    """Encode the expected version, full commit and release profile for a Windows package."""
    return (json.dumps({"version": version, "commit": commit, "target": TARGET, "profile": "release"},
                       sort_keys=True) + "\n").encode("utf-8")


def checked_credits(root: Path) -> bytes:
    """Return the rendered notice bytes for the Windows graph at the given source root."""
    inventory = credits.load_inventory(root)
    credits.verify_inventory(inventory, root, windows=True)
    return credits.render_page(inventory).encode("utf-8")


# Shared PE header validation for both the 64-bit app executable and the Inno Setup wrapper.
# TEST:tools/test-windows-package.py[WindowsPackageTests.test_rejects_wrong_binary,WindowsPackageTests.test_installer_verification_checks_pe_and_signature]
def _read_pe_headers(stream: IO[bytes], size: int, max_bytes: int,
                     *, allowed_machines: tuple[int, ...]) -> tuple[int, int, bool]:
    """Validate common PE headers and report machine, PE magic and Authenticode table presence."""
    dos = stream.read(64)
    if len(dos) != 64 or dos[:2] != b"MZ" or size > max_bytes:
        raise ValueError("expected a bounded Windows PE executable")
    offset = struct.unpack_from("<I", dos, 60)[0]
    if not 64 <= offset <= min(MAX_HEADER_OFFSET, size - 24):
        raise ValueError("invalid Windows PE header offset")
    stream.seek(offset)
    coff = stream.read(24)
    if len(coff) != 24 or coff[:4] != b"PE\0\0":
        raise ValueError("invalid Windows PE signature")
    machine, sections = struct.unpack_from("<HH", coff, 4)
    optional_size, flags = struct.unpack_from("<HH", coff, 20)
    if (machine not in allowed_machines or not 1 <= sections <= 96 or not flags & 0x0002 or flags & 0x2000
            or optional_size < 112 or offset + 24 + optional_size + sections * 40 > size):
        raise ValueError("expected a Windows GUI application, not a DLL or unsupported architecture")
    optional = stream.read(optional_size)
    if len(optional) != optional_size:
        raise ValueError("truncated Windows PE optional header")
    magic = struct.unpack_from("<H", optional)[0]
    if magic not in (0x010B, 0x020B):
        raise ValueError("expected a Windows PE32 or PE32+ executable")
    if struct.unpack_from("<H", optional, 68)[0] != 2:
        raise ValueError("expected a Windows GUI subsystem executable")
    # In PE32 the data directories begin at offset 96 (64+32); in PE32+ they begin at offset 112.
    rva_offset = 92 if magic == 0x010B else 108
    dir_offset = 96 if magic == 0x010B else 112
    sec_entry_offset = dir_offset + 4 * 8
    has_authenticode = False
    if struct.unpack_from("<I", optional, rva_offset)[0] > 4:
        if len(optional) < sec_entry_offset + 8:
            raise ValueError("truncated Windows PE security data directory")
        has_authenticode = any(optional[sec_entry_offset:sec_entry_offset + 8])
    return machine, magic, has_authenticode


def _scan_markers(stream: IO[bytes], required: tuple[tuple[bytes, ...], ...]) -> list[bool]:
    """Scan a binary stream in bounded overlapping chunks for each marker group."""
    found = [False] * len(required)
    longest = max(len(item) for group in required for item in group)
    overlap = b""
    while chunk := stream.read(1024 * 1024):
        block = overlap + chunk
        for index, group in enumerate(required):
            if not found[index] and any(item in block for item in group):
                found[index] = True
        overlap = block[1 - longest:] if longest > 1 else b""
    return found


def verify_executable(stream: IO[bytes], size: int, version: str, commit: str,
                      *, require_signed: bool = False) -> None:
    """Check x64 PE headers, signing expectation and embedded release stamp without executing it."""
    machine, magic, has_authenticode = _read_pe_headers(
        stream, size, MAX_EXE_BYTES, allowed_machines=(0x8664,)
    )
    if machine != 0x8664 or magic != 0x020B:
        raise ValueError("expected a Windows x64 PE32+ executable")
    if has_authenticode != require_signed:
        expectation = "signed" if require_signed else "unsigned"
        raise ValueError(f"expected a {expectation} Windows executable")
    # RC embeds the version, full HEAD and Cargo profile; do not relabel an older or debug executable.
    stamp = f"DOGR-BUILD:{version}:{commit}:release\0".encode("ascii")
    if not _scan_markers(stream, ((stamp,),))[0]:
        raise ValueError("Windows executable does not match the requested release version and commit")


def verify_installer(stream: IO[bytes], size: int, version: str,
                     *, require_signed: bool = False) -> None:
    """Check Inno Setup PE headers, signing expectation and product metadata without executing it."""
    _, _, has_authenticode = _read_pe_headers(
        stream, size, MAX_INSTALLER_BYTES, allowed_machines=(0x014C, 0x8664)
    )
    if has_authenticode != require_signed:
        expectation = "signed" if require_signed else "unsigned"
        raise ValueError(f"expected a {expectation} Windows installer")
    markers = (
        (b"Inno Setup",),
        ("Dogr".encode("utf-16le"), b"Dogr"),
        (f"{version}.0".encode("utf-16le"), version.encode("utf-16le"), version.encode("ascii")),
    )
    if not all(_scan_markers(stream, markers)):
        raise ValueError("Windows installer does not match the expected Dogr Inno Setup release")


def checksum_line(archive: Path) -> bytes:
    """Return the SHA256SUMS line for one file, reading it without loading it into memory."""
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    return f"{digest}  {archive.name}\n".encode("ascii")


def release_notes(version: str, commit: str, *, signed: bool = False,
                  display_version: str | None = None) -> bytes:
    """Return the exact public notes for this version and source commit."""
    shown = _resolve_display_version(version, display_version)
    signing_line = (
        "Signed with free code signing by SignPath.io (certificate by SignPath Foundation). "
        if signed
        else "Unsigned preview. Windows may warn before opening the installer or app. "
    )
    return (f"# Dogr {shown} for Windows x64\n\n"
            f"Source commit: `{commit}`.\n\n"
            f"{signing_line}"
            "Run the `-setup.exe` installer for a per-user install in `%LOCALAPPDATA%\\Programs\\Dogr` "
            "(downloads the [Microsoft Visual C++ x64 Redistributable]"
            "(https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist) if missing), "
            "or extract the portable ZIP and open `Dogr.exe`.\n"
            "In-app updates for Windows are not enabled yet. See `Third-Party-Notices.html` for credits.\n").encode("utf-8")


def find_inno_compiler() -> Path:
    """Locate Inno Setup's command-line compiler (`ISCC.exe`)."""
    candidates: list[Path] = []
    if override := os.environ.get("DOGR_INNO_ISCC", "").strip():
        candidates.append(Path(override))
    for command in ("ISCC.exe", "iscc"):
        if found := shutil.which(command):
            candidates.append(Path(found))
    for base in (os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"),
                 os.environ.get("ProgramFiles", r"C:\Program Files")):
        candidates.append(Path(base) / "Inno Setup 6" / "ISCC.exe")
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    raise FileNotFoundError("Inno Setup compiler ISCC.exe was not found; install Inno Setup 6 or set DOGR_INNO_ISCC")


def compile_installer(root: Path, staging: Path, output_dir: Path, base_name: str, version: str,
                      *, signed_uninstaller_dir: Path | None = None) -> Path:
    """Compile the Inno Setup per-user installer from a staged Dogr directory."""
    iscc = find_inno_compiler()
    output_dir.mkdir(parents=True, exist_ok=True)
    command = [
        str(iscc),
        "/Q",
        f"/DAppVersion={version}",
        f"/DSourceRoot={root.resolve()}",
        f"/DStagingDir={staging.resolve()}",
        f"/DOutputDir={output_dir.resolve()}",
        f"/DOutputBaseFilename={base_name}",
    ]
    if signed_uninstaller_dir is not None:
        signed_uninstaller_dir.mkdir(parents=True, exist_ok=True)
        command.extend([
            "/DSignUninstaller=1",
            f"/DSignedUninstallerDir={signed_uninstaller_dir.resolve()}",
            f"/sdogr=powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $q{SIGN_HOOK.resolve()}$q $f",
        ])
    command.append(str(INSTALLER_SCRIPT.resolve()))
    result = subprocess.run(command, text=True, capture_output=True, check=False)
    if result.returncode:
        detail = (result.stderr or result.stdout or "").strip()
        raise RuntimeError(f"Inno Setup compilation failed ({result.returncode}): {detail}")
    built = output_dir / f"{base_name}.exe"
    if not built.is_file() or built.is_symlink():
        raise ValueError("Inno Setup did not produce the expected installer executable")
    return built


def stage_files(root: Path, exe: Path, staging: Path, version: str, commit: str,
                *, require_signed: bool = False) -> None:
    """Copy a verified Dogr.exe alongside exact build metadata and offline notices."""
    if not exe.is_file() or exe.is_symlink():
        raise ValueError("expected an existing Windows executable")
    with exe.open("rb") as stream:
        verify_executable(stream, exe.stat().st_size, version, commit, require_signed=require_signed)
    staging.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(exe, staging / EXECUTABLE)
    (staging / METADATA).write_bytes(build_info(version, commit))
    (staging / credits.CREDITS_NAME).write_bytes(checked_credits(root))


def verify_assets(root: Path, output: Path, version: str, commit: str,
                  *, signed: bool = False, display_version: str | None = None) -> list[Path]:
    """Return verified upload paths for the installer and ZIP at output, matching source and build metadata."""
    installer = output / installer_name(version, commit, display_version=display_version)
    archive = output / asset_name(version, commit, display_version=display_version)
    sums, notes = output / "SHA256SUMS", output / "release-notes.md"
    if any(not file.is_file() or file.is_symlink() for file in (installer, archive, sums, notes)):
        raise ValueError("Windows assets are missing or are symlinks")
    if installer.stat().st_size > MAX_INSTALLER_BYTES:
        raise ValueError("Windows installer exceeds the package size limit")
    if archive.stat().st_size > MAX_EXE_BYTES + 16 * 1024 * 1024:
        raise ValueError("Windows ZIP exceeds the package size limit")
    expected_sums = checksum_line(installer) + checksum_line(archive)
    if sums.read_bytes() != expected_sums or notes.read_bytes() != release_notes(
        version, commit, signed=signed, display_version=display_version
    ):
        raise ValueError("Windows checksums or release notes do not match")
    with installer.open("rb") as stream:
        verify_installer(stream, installer.stat().st_size, version, require_signed=signed)
    metadata = {METADATA: build_info(version, commit), credits.CREDITS_NAME: checked_credits(root)}
    try:
        with zipfile.ZipFile(archive) as contents:
            entries = contents.infolist()
            # Exact, case-sensitive names also reject nested files, traversal and Windows path aliases.
            if (len(entries) != 3 or {entry.filename for entry in entries} != {EXECUTABLE, *metadata}
                    or any(entry.create_system == 3 and (entry.external_attr >> 28) not in (0, 8)
                           for entry in entries)):
                raise ValueError("Windows ZIP contains unexpected or unsafe entries")
            for name, expected in metadata.items():
                if contents.getinfo(name).file_size != len(expected) or contents.read(name) != expected:
                    raise ValueError(f"Windows ZIP has stale or missing {name}")
            exe = contents.getinfo(EXECUTABLE)
            with contents.open(exe) as stream:
                # The identity scan also reads through the end, validating the entry's ZIP CRC.
                verify_executable(stream, exe.file_size, version, commit, require_signed=signed)
    except (zipfile.BadZipFile, RuntimeError, NotImplementedError) as error:
        raise ValueError("invalid Windows ZIP archive") from error
    return [installer, archive, sums, notes]


def package(root: Path, exe: Path, output: Path, version: str, commit: str,
            *, installer: Path | None = None, require_signed: bool = False,
            display_version: str | None = None) -> None:
    """Package a built executable into an installer and portable ZIP in a new directory.

    Args:
        root: Source checkout used to review third-party dependencies.
        exe: Existing Windows x64 release executable; never started by this function.
        output: New package directory; existing output is never overwritten.
        version: Version from the source manifest.
        commit: Full commit verified by the workflow before it invokes Cargo.
        installer: Optional pre-built (and signed) Inno Setup installer matching this release.
        require_signed: Whether `exe` and the packaged installer must carry Authenticode signatures.
        display_version: Optional preview label (`<version>-preview.<N>`) for filenames and release notes.

    Returns:
        None; on failure no package directory is installed at output.
    """
    name = asset_name(version, commit, display_version=display_version)
    setup_name = installer_name(version, commit, display_version=display_version)
    if not exe.is_file() or exe.is_symlink() or output.exists() or output.is_symlink():
        raise ValueError("expected an existing Windows executable and a new package directory")
    if installer is not None and (not installer.is_file() or installer.is_symlink()):
        raise ValueError("expected an existing Windows installer executable")
    with exe.open("rb") as stream:
        verify_executable(stream, exe.stat().st_size, version, commit, require_signed=require_signed)
    if installer is not None:
        with installer.open("rb") as stream:
            verify_installer(stream, installer.stat().st_size, version, require_signed=require_signed)
    output.parent.mkdir(parents=True, exist_ok=True)
    # Stage beside the destination so the final directory rename stays on the same volume.
    with tempfile.TemporaryDirectory(prefix=".dogr-windows-", dir=output.parent) as temp:
        root_tmp = Path(temp)
        files_dir = root_tmp / "files"
        stage = root_tmp / "package"
        stage.mkdir()
        stage_files(root, exe, files_dir, version, commit, require_signed=require_signed)
        archive = stage / name
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as contents:
            contents.write(files_dir / EXECUTABLE, EXECUTABLE)
            contents.write(files_dir / METADATA, METADATA)
            contents.write(files_dir / credits.CREDITS_NAME, credits.CREDITS_NAME)
        setup_path = stage / setup_name
        if installer is not None:
            shutil.copyfile(installer, setup_path)
        else:
            compile_installer(
                root, files_dir, stage,
                installer_base_name(version, commit, display_version=display_version), version,
            )
        (stage / "SHA256SUMS").write_bytes(checksum_line(setup_path) + checksum_line(archive))
        (stage / "release-notes.md").write_bytes(
            release_notes(version, commit, signed=require_signed, display_version=display_version)
        )
        verify_assets(root, stage, version, commit, signed=require_signed, display_version=display_version)
        # Refuse to replace a package that appeared during compression.
        if output.exists() or output.is_symlink():
            raise ValueError("Windows package output already exists")
        stage.rename(output)


def _main() -> int:
    """CLI helpers used by GitHub Actions when signing Windows executables and installers in stages."""
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    stage_cmd = sub.add_parser("stage", help="Stage verified Dogr.exe, build-info.json and notices.")
    stage_cmd.add_argument("--root", type=Path, default=TOOLS_DIR.parent)
    stage_cmd.add_argument("--exe", type=Path, required=True)
    stage_cmd.add_argument("--out", type=Path, required=True)
    stage_cmd.add_argument("--version", required=True)
    stage_cmd.add_argument("--commit", required=True)
    stage_cmd.add_argument("--signed", action="store_true")

    compile_cmd = sub.add_parser("compile-installer", help="Compile the Inno Setup installer from a staged folder.")
    compile_cmd.add_argument("--root", type=Path, default=TOOLS_DIR.parent)
    compile_cmd.add_argument("--staging", type=Path, required=True)
    compile_cmd.add_argument("--out", type=Path, required=True)
    compile_cmd.add_argument("--version", required=True)
    compile_cmd.add_argument("--commit", required=True)
    compile_cmd.add_argument("--uninstaller-dir", type=Path, default=None)
    compile_cmd.add_argument("--preview-build", type=int, default=None)

    args = parser.parse_args()
    if args.command == "stage":
        stage_files(args.root, args.exe, args.out, args.version, args.commit, require_signed=args.signed)
        return 0
    if args.preview_build is not None and args.preview_build < 1:
        raise ValueError("--preview-build must be a positive integer")
    display_version = f"{args.version}-preview.{args.preview_build}" if args.preview_build is not None else None
    built = compile_installer(
        args.root, args.staging, args.out,
        installer_base_name(args.version, args.commit, display_version=display_version),
        args.version, signed_uninstaller_dir=args.uninstaller_dir,
    )
    print(built)
    return 0


if __name__ == "__main__":
    sys.exit(_main())
