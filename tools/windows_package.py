"""Create and verify the unsigned Windows x64 preview ZIP without running it.

TEST:tools/test-windows-package.py
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
import re
import struct
import tempfile
from typing import IO
import zipfile

import third_party_credits as credits


# Keep exactly one executable and two metadata files in the portable archive.
TARGET = "windows-x86_64"
EXECUTABLE = "Dogr.exe"
METADATA = "build-info.json"
MAX_EXE_BYTES = 256 * 1024 * 1024
MAX_HEADER_OFFSET = 64 * 1024


def asset_name(version: str, commit: str) -> str:
    """Return the ZIP name for the given version and full source commit."""
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) or not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("invalid Windows version or full source commit")
    return f"Dogr-{version}-{commit[:12]}-{TARGET}.zip"


def build_info(version: str, commit: str) -> bytes:
    """Encode the expected version, full commit and release profile for a Windows ZIP."""
    return (json.dumps({"version": version, "commit": commit, "target": TARGET, "profile": "release"},
                       sort_keys=True) + "\n").encode("utf-8")


def checked_credits(root: Path) -> bytes:
    """Return the rendered notice bytes for the Windows graph at the given source root."""
    inventory = credits.load_inventory(root)
    credits.verify_inventory(inventory, root, windows=True)
    return credits.render_page(inventory).encode("utf-8")


def verify_executable(stream: IO[bytes], size: int, version: str, commit: str) -> None:
    """Check PE headers and the embedded release version/commit in a bounded byte stream without executing it."""
    dos = stream.read(64)
    if len(dos) != 64 or dos[:2] != b"MZ" or size > MAX_EXE_BYTES:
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
    if (machine != 0x8664 or not 1 <= sections <= 96 or not flags & 0x0002 or flags & 0x2000
            or optional_size < 112 or offset + 24 + optional_size + sections * 40 > size):
        raise ValueError("expected a Windows x64 application, not a DLL or another architecture")
    optional = stream.read(optional_size)
    if len(optional) != optional_size or struct.unpack_from("<H", optional)[0] != 0x020B:
        raise ValueError("expected a Windows PE32+ executable")
    if struct.unpack_from("<H", optional, 68)[0] != 2:
        raise ValueError("expected a Windows GUI subsystem executable")
    # In PE32+ the fifth data directory, when present, is the Authenticode certificate table.
    if struct.unpack_from("<I", optional, 108)[0] > 4:
        if len(optional) < 152 or any(optional[144:152]):
            raise ValueError("expected an unsigned Windows preview executable")
    # RC embeds the version, full HEAD and Cargo profile; do not relabel an older or debug executable.
    stamp = f"DOGR-BUILD:{version}:{commit}:release\0".encode("ascii")
    matched, overlap = False, b""
    while chunk := stream.read(1024 * 1024):
        block = overlap + chunk
        matched |= stamp in block
        overlap = block[1 - len(stamp):]
    if not matched:
        raise ValueError("Windows executable does not match the requested release version and commit")


def checksum_line(archive: Path) -> bytes:
    """Return the SHA256SUMS line for the archive, reading it without loading it into memory."""
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    return f"{digest}  {archive.name}\n".encode("ascii")


def release_notes(version: str, commit: str) -> bytes:
    """Return the exact public notes for this version and source commit."""
    return (f"# Dogr {version} for Windows x64\n\n"
            f"Source commit: `{commit}`.\n\n"
            "Unsigned preview. Extract the ZIP and open `Dogr.exe`. Windows may warn about the unsigned app.\n"
            "Requires the [Microsoft Visual C++ x64 Redistributable]"
            "(https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist).\n"
            "No installer or automatic updates are included. See `Third-Party-Notices.html` for credits.\n").encode("utf-8")


def verify_assets(root: Path, output: Path, version: str, commit: str) -> list[Path]:
    """Return verified upload paths for the ZIP at output, matching the given source and build metadata."""
    archive = output / asset_name(version, commit)
    sums, notes = output / "SHA256SUMS", output / "release-notes.md"
    if any(not file.is_file() or file.is_symlink() for file in (archive, sums, notes)):
        raise ValueError("Windows assets are missing or are symlinks")
    if archive.stat().st_size > MAX_EXE_BYTES + 16 * 1024 * 1024:
        raise ValueError("Windows ZIP exceeds the package size limit")
    if sums.read_bytes() != checksum_line(archive) or notes.read_bytes() != release_notes(version, commit):
        raise ValueError("Windows checksums or release notes do not match")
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
                verify_executable(stream, exe.file_size, version, commit)
    except (zipfile.BadZipFile, RuntimeError, NotImplementedError) as error:
        raise ValueError("invalid Windows ZIP archive") from error
    return [archive, sums, notes]


def package(root: Path, exe: Path, output: Path, version: str, commit: str) -> None:
    """Package a built executable with exact source metadata and offline notices in a new directory.

    Args:
        root: Source checkout used to review third-party dependencies.
        exe: Existing unsigned Windows x64 release executable; never started by this function.
        output: New package directory; existing output is never overwritten.
        version: Version from the source manifest.
        commit: Full commit verified by the workflow before it invokes Cargo.

    Returns:
        None; on failure no package directory is installed at output.
    """
    name = asset_name(version, commit)
    if not exe.is_file() or exe.is_symlink() or output.exists() or output.is_symlink():
        raise ValueError("expected an existing Windows executable and a new package directory")
    with exe.open("rb") as stream:
        verify_executable(stream, exe.stat().st_size, version, commit)
    output.parent.mkdir(parents=True, exist_ok=True)
    # Stage beside the destination so the final directory rename stays on the same volume.
    with tempfile.TemporaryDirectory(prefix=".dogr-windows-", dir=output.parent) as temp:
        stage = Path(temp) / "package"
        stage.mkdir()
        archive = stage / name
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as contents:
            contents.write(exe, EXECUTABLE)
            contents.writestr(METADATA, build_info(version, commit))
            contents.writestr(credits.CREDITS_NAME, checked_credits(root))
        (stage / "SHA256SUMS").write_bytes(checksum_line(archive))
        (stage / "release-notes.md").write_bytes(release_notes(version, commit))
        verify_assets(root, stage, version, commit)
        # Refuse to replace a package that appeared during compression.
        if output.exists() or output.is_symlink():
            raise ValueError("Windows package output already exists")
        stage.rename(output)
