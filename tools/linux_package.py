"""Create and verify portable Linux release archives without running their binaries.

TEST:tools/test-linux-package.py
"""

from __future__ import annotations

import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import struct
import tarfile
import tempfile
from typing import IO

import third_party_credits as credits


# Map canonical release target names to Rust target triples, ELF e_machine values and display labels.
TARGETS: dict[str, tuple[str, int, str]] = {
    "linux-x86_64": (credits.LINUX_X64_TARGET, 0x3E, "x64"),
    "linux-arm64": (credits.LINUX_ARM64_TARGET, 0xB7, "ARM64"),
}
PACKAGE_DIR = "dogr"
EXECUTABLE = f"{PACKAGE_DIR}/dogr-app"
DESKTOP_FILE = f"{PACKAGE_DIR}/dev.dogr.desktop.desktop"
ICON_FILE = f"{PACKAGE_DIR}/dogr.svg"
INSTALLER = f"{PACKAGE_DIR}/install.sh"
METADATA = f"{PACKAGE_DIR}/build-info.json"
LICENSE_FILE = f"{PACKAGE_DIR}/LICENSE"
NOTICES_FILE = f"{PACKAGE_DIR}/{credits.CREDITS_NAME}"
MAX_EXE_BYTES = 256 * 1024 * 1024
DESKTOP_ENTRY = """[Desktop Entry]
Type=Application
Name=Dogr
Comment=Native terminal and coding agent workspace
Exec=dogr-app
Icon=dev.dogr.desktop
Terminal=false
Categories=System;TerminalEmulator;Development;
StartupWMClass=dev.dogr.desktop
StartupNotify=true
"""
INSTALL_SCRIPT = """#!/bin/sh
# Install the portable Dogr archive into the user's home directories without root access.
set -eu

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
prefix="${DOGR_PREFIX:-$HOME/.local}"
lib_dir="$prefix/lib/dogr"
bin_dir="$prefix/bin"
apps_dir="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons_dir="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"

mkdir -p "$lib_dir" "$bin_dir" "$apps_dir" "$icons_dir"
install -m 0755 "$here/dogr-app" "$lib_dir/dogr-app"
install -m 0644 "$here/dogr.svg" "$icons_dir/dev.dogr.desktop.svg"
install -m 0644 "$here/dev.dogr.desktop.desktop" "$apps_dir/dev.dogr.desktop.desktop"
install -m 0644 "$here/build-info.json" "$lib_dir/build-info.json"
install -m 0644 "$here/LICENSE" "$lib_dir/LICENSE"
install -m 0644 "$here/Third-Party-Notices.html" "$lib_dir/Third-Party-Notices.html"
ln -sf "$lib_dir/dogr-app" "$bin_dir/dogr-app"
ln -sf "$lib_dir/dogr-app" "$bin_dir/dgrs"
# Dogr 0.3.x named the command-line tool `dgr`; the old link of ours goes, a file or a link to another program stays.
if [ -L "$bin_dir/dgr" ] && [ "$(readlink "$bin_dir/dgr")" = "$lib_dir/dogr-app" ]; then
    rm -f "$bin_dir/dgr"
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$apps_dir" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor" >/dev/null 2>&1 || true
fi
echo "Installed Dogr to $bin_dir/dogr-app (and $bin_dir/dgrs)"
"""


def check_target(target: str) -> tuple[str, int, str]:
    """Validate and describe one supported Linux release target.

    Args:
        target: Canonical target name (`linux-x86_64` or `linux-arm64`).

    Returns:
        Cargo target triple, ELF `e_machine` constant and display label.
    """
    info = TARGETS.get(target)
    if info is None:
        raise ValueError(f"unsupported Linux release target: {target!r}")
    return info


def _resolve_display_version(version: str, display_version: str | None) -> str:
    """Validate an optional preview display version (`<version>-preview.<N>`) against a plain Cargo version."""
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("invalid Linux version or full source commit")
    if display_version is None:
        return version
    if (display_version != version
            and not re.fullmatch(rf"{re.escape(version)}-preview\.[1-9][0-9]*", display_version)):
        raise ValueError("invalid Linux preview display version")
    return display_version


def asset_name(target: str, version: str, commit: str, *, display_version: str | None = None) -> str:
    """Return the tarball name for the given Linux target, version and full source commit.

    Args:
        target: Canonical Linux target (`linux-x86_64` or `linux-arm64`).
        version: Three-part Cargo package version.
        commit: Full 40-character lowercase source commit hash.
        display_version: Optional preview label (`<version>-preview.<N>`) shown in the archive filename.

    Returns:
        Archive file name inside the release directory.
    """
    check_target(target)
    shown = _resolve_display_version(version, display_version)
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("invalid Linux version or full source commit")
    return f"Dogr-{shown}-{commit[:12]}-{target}.tar.gz"


def build_info(target: str, version: str, commit: str) -> bytes:
    """Encode the expected version, full commit, target and release profile for a Linux archive."""
    check_target(target)
    return (json.dumps({"version": version, "commit": commit, "target": target, "profile": "release"},
                       sort_keys=True) + "\n").encode("utf-8")


def checked_credits(root: Path, target: str) -> bytes:
    """Return the rendered notice bytes for the selected Linux target graph at the given source root.

    Args:
        root: Source checkout root.
        target: Canonical Linux target (`linux-x86_64` or `linux-arm64`).

    Returns:
        UTF-8 HTML bytes verified against the locked Linux dependency graph.
    """
    triple, _, _ = check_target(target)
    inventory = credits.load_inventory(root)
    credits.verify_inventory(inventory, root, linux_target=triple)
    return credits.render_page(inventory).encode("utf-8")


def verify_executable(stream: IO[bytes], size: int, version: str, commit: str, target: str) -> None:
    """Check ELF headers and the embedded release version/commit in a bounded byte stream without executing it.

    Args:
        stream: Readable binary stream starting at byte 0 of the ELF file.
        size: Declared size in bytes.
        version: Expected Cargo version string.
        commit: Expected 40-character lowercase Git commit.
        target: Canonical Linux target (`linux-x86_64` or `linux-arm64`).

    Returns:
        None; raises ValueError on mismatched architecture, format, size limit or build stamp.
    """
    _, expected_machine, _ = check_target(target)
    header = stream.read(64)
    if len(header) != 64 or size > MAX_EXE_BYTES:
        raise ValueError("expected a bounded Linux ELF executable")
    if header[:4] != b"\x7fELF" or header[4] != 2 or header[5] != 1:
        raise ValueError("expected a 64-bit little-endian ELF executable")
    e_type, e_machine, e_version = struct.unpack_from("<HHI", header, 16)
    if e_type not in (2, 3) or e_machine != expected_machine or e_version != 1:
        raise ValueError(f"expected a {target} ELF executable")
    stamp = f"DOGR-BUILD:{version}:{commit}:release\0".encode("ascii")
    matched, overlap = False, b""
    while chunk := stream.read(1024 * 1024):
        block = overlap + chunk
        matched |= stamp in block
        overlap = block[1 - len(stamp):]
    if not matched:
        raise ValueError("Linux executable does not match the requested release version and commit")


def checksum_line(archive: Path) -> bytes:
    """Return the SHA256SUMS line for the archive without loading the whole file into memory."""
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    return f"{digest}  {archive.name}\n".encode("ascii")


def release_notes(target: str, version: str, commit: str, *, display_version: str | None = None) -> bytes:
    """Return the public release notes snippet for one Linux target, version and commit."""
    _, _, label = check_target(target)
    shown = _resolve_display_version(version, display_version)
    archive = asset_name(target, version, commit, display_version=display_version)
    return (f"# Dogr {shown} for Linux {label}\n\n"
            f"Source commit: `{commit}`.\n\n"
            f"Portable unsigned archive. Extract `{archive}` and run `./dogr/dogr-app`, "
            "or run `./dogr/install.sh` to install `dogr-app`, `dgrs` and the desktop entry under `~/.local`.\n"
            "Checks for updates and supports verified in-app updates when installed in a user-writable folder. "
            "See `Third-Party-Notices.html` for credits.\n").encode("utf-8")


def _static_entries(root: Path, target: str, version: str, commit: str) -> dict[str, tuple[bytes, int]]:
    """Build deterministic packaged metadata, desktop integration and notice entries."""
    return {
        DESKTOP_FILE: (DESKTOP_ENTRY.encode("utf-8"), 0o644),
        ICON_FILE: ((root / "resources/app-icon.svg").read_bytes(), 0o644),
        INSTALLER: (INSTALL_SCRIPT.encode("utf-8"), 0o755),
        METADATA: (build_info(target, version, commit), 0o644),
        LICENSE_FILE: ((root / "LICENSE").read_bytes(), 0o644),
        NOTICES_FILE: (checked_credits(root, target), 0o644),
    }


def _safe_tar_entry_names(members: list[tarfile.TarInfo]) -> None:
    """Reject symlinks, traversal paths, duplicates or non-regular entries before reading archive data."""
    seen: set[str] = set()
    for member in members:
        path = PurePosixPath(member.name)
        if (member.name in seen or path.is_absolute() or ".." in path.parts
                or "\\" in member.name or not member.isreg()):
            raise ValueError("Linux archive contains an unsafe, symlinked or duplicate entry")
        seen.add(member.name)


# TEST:tools/test-linux-package.py[LinuxPackageTests]
def verify_assets(root: Path, output: Path, version: str, commit: str, target: str,
                  *, display_version: str | None = None) -> list[Path]:
    """Verify the Linux tarball, checksum and notes in output against the exact source and target metadata.

    Args:
        root: Source checkout root.
        output: Directory holding the packaged archive, SHA256SUMS and release-notes.md.
        version: Expected package version.
        commit: Expected full source commit.
        target: Canonical Linux target (`linux-x86_64` or `linux-arm64`).
        display_version: Optional preview label (`<version>-preview.<N>`) for filenames and release notes.

    Returns:
        Verified upload paths `[archive, sums, notes]`.
    """
    archive = output / asset_name(target, version, commit, display_version=display_version)
    sums, notes = output / "SHA256SUMS", output / "release-notes.md"
    if any(not file.is_file() or file.is_symlink() for file in (archive, sums, notes)):
        raise ValueError("Linux assets are missing or are symlinks")
    if archive.stat().st_size > MAX_EXE_BYTES + 32 * 1024 * 1024:
        raise ValueError("Linux archive exceeds the package size limit")
    if sums.read_bytes() != checksum_line(archive) or notes.read_bytes() != release_notes(
        target, version, commit, display_version=display_version
    ):
        raise ValueError("Linux checksums or release notes do not match")
    expected_entries = _static_entries(root, target, version, commit)
    expected_names = {EXECUTABLE, *expected_entries}
    try:
        with tarfile.open(archive, "r:gz") as contents:
            members = contents.getmembers()
            _safe_tar_entry_names(members)
            if {member.name for member in members} != expected_names:
                raise ValueError("Linux archive contains unexpected or missing entries")
            by_name = {member.name: member for member in members}
            for name, (expected_bytes, expected_mode) in expected_entries.items():
                member = by_name[name]
                if (member.mode & 0o777) != expected_mode or member.size != len(expected_bytes):
                    raise ValueError(f"Linux archive entry {name} has unexpected metadata")
                extracted = contents.extractfile(member)
                if extracted is None or extracted.read() != expected_bytes:
                    raise ValueError(f"Linux archive has stale or corrupted {name}")
            exe_member = by_name[EXECUTABLE]
            if (exe_member.mode & 0o777) != 0o755:
                raise ValueError("Linux executable is not marked executable in archive")
            exe_stream = contents.extractfile(exe_member)
            if exe_stream is None:
                raise ValueError("Linux executable is unreadable in archive")
            verify_executable(exe_stream, exe_member.size, version, commit, target)
    except (tarfile.TarError, EOFError, OSError) as error:
        raise ValueError("invalid Linux tar.gz archive") from error
    return [archive, sums, notes]


def _add_tar_bytes(contents: tarfile.TarFile, name: str, data: bytes, mode: int) -> None:
    """Write one deterministic regular file entry into an open tar archive."""
    info = tarfile.TarInfo(name=name)
    info.size = len(data)
    info.mode = mode
    info.mtime = 0
    info.uid = 0
    info.gid = 0
    info.uname = "root"
    info.gname = "root"
    contents.addfile(info, io.BytesIO(data))


# TEST:tools/test-linux-package.py[LinuxPackageTests.test_round_trip_and_no_overwrite]
def package(root: Path, exe: Path, output: Path, version: str, commit: str, target: str,
            *, display_version: str | None = None) -> None:
    """Package a built Linux executable with desktop metadata and offline notices into a new directory.

    Args:
        root: Source checkout used to verify notices, icon and license.
        exe: Existing Linux release executable (`dogr-app`); never executed by this function.
        output: New package directory; existing output is never overwritten.
        version: Version from the source manifest.
        commit: Full 40-character commit verified against the executable stamp.
        target: Canonical Linux target (`linux-x86_64` or `linux-arm64`).
        display_version: Optional preview label (`<version>-preview.<N>`) for filenames and release notes.

    Returns:
        None; raises ValueError on verification or packaging failure.
    """
    name = asset_name(target, version, commit, display_version=display_version)
    if not exe.is_file() or exe.is_symlink() or output.exists() or output.is_symlink():
        raise ValueError("expected an existing Linux executable and a new package directory")
    with exe.open("rb") as stream:
        verify_executable(stream, exe.stat().st_size, version, commit, target)
    static = _static_entries(root, target, version, commit)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".dogr-linux-", dir=output.parent) as temp:
        stage = Path(temp) / "package"
        stage.mkdir()
        archive = stage / name
        with tarfile.open(archive, "w:gz", compresslevel=6) as contents:
            exe_bytes = exe.read_bytes()
            _add_tar_bytes(contents, EXECUTABLE, exe_bytes, 0o755)
            for entry_name, (entry_bytes, mode) in sorted(static.items()):
                _add_tar_bytes(contents, entry_name, entry_bytes, mode)
        (stage / "SHA256SUMS").write_bytes(checksum_line(archive))
        (stage / "release-notes.md").write_bytes(release_notes(target, version, commit, display_version=display_version))
        verify_assets(root, stage, version, commit, target, display_version=display_version)
        if output.exists() or output.is_symlink():
            raise ValueError("Linux package output already exists")
        stage.rename(output)
