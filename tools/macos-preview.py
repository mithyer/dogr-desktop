#!/usr/bin/env python3
"""Package and publish an explicitly unnotarized Apple Silicon preview.

The app is built and ad-hoc signed by ``package-macos.sh``. This tool verifies its
identity, makes a DMG and ZIP, and publishes a GitHub prerelease only after its
uploaded assets have been downloaded again and checked. It never installs or
launches the app. TEST:tools/test-macos-preview.py
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

import third_party_credits


# A release must go only to the project's public repository.
PUBLISH_REPOSITORY = "mithyer/dogr-desktop"
# Restrict values that become asset names, tags, or metadata.
VERSION_PATTERN = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+][A-Za-z0-9.-]+)?\Z")
COMMIT_PATTERN = re.compile(r"[0-9a-f]{40}\Z")
NUMBER_PATTERN = re.compile(r"[1-9][0-9]*\Z")


# Run without a shell so filenames and GitHub metadata cannot become commands.
# TEST:tools/test-macos-preview.py[PreviewTests]
def run(*args: str) -> str:
    """Run a command and return its standard output.

    Args:
        *args: The program and its individual arguments.

    Returns:
        The command's decoded standard output.
    """
    result = subprocess.run(args, capture_output=True, text=True, check=True)
    return result.stdout


# Read large release artifacts incrementally rather than loading them into memory.
# TEST:tools/test-macos-preview.py[PreviewTests]
def sha256(path: Path) -> str:
    """Calculate the SHA-256 digest of a file.

    Args:
        path: The file to hash.

    Returns:
        The lowercase hexadecimal digest.
    """
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


# Never let caller-supplied values escape the asset directory or form a different tag.
# TEST:tools/test-macos-preview.py[PreviewTests.test_rejects_invalid_metadata]
def check_metadata(version: str, commit: str) -> None:
    """Reject a version or source commit that cannot safely identify this preview.

    Args:
        version: The Cargo package version.
        commit: The full lowercase Git commit hash.

    Returns:
        None. Invalid input raises ValueError.
    """
    if not VERSION_PATTERN.fullmatch(version):
        raise ValueError("invalid Cargo version")
    if not COMMIT_PATTERN.fullmatch(commit):
        raise ValueError("the full lowercase source commit is required")


# Keep filenames stable and explicitly identify both architecture and source.
# TEST:tools/test-macos-preview.py[PreviewTests]
def asset_names(version: str, commit: str, architecture: str = "arm64",
                *, display_version: str | None = None) -> tuple[str, str]:
    """Choose the disk-image and archive names for one preview.

    Args:
        version: The Cargo package version.
        commit: The full source commit hash.
        architecture: Either `arm64` or `x86_64`.
        display_version: Optional preview label (`<version>-preview.<N>`) shown in filenames.

    Returns:
        The DMG and ZIP filenames, in that order.
    """
    check_metadata(version, commit)
    if architecture not in ("arm64", "x86_64"):
        raise ValueError("unsupported package architecture")
    shown = version
    if display_version is not None:
        if (display_version != version
                and not re.fullmatch(rf"{re.escape(version)}-preview\.[1-9][0-9]*", display_version)):
            raise ValueError("invalid preview display version")
        shown = display_version
    stem = f"Dogr-{shown}-{commit[:12]}-macos-{architecture}"
    return f"{stem}.dmg", f"{stem}.zip"


# Fail before creating files if the app is stale, has another architecture, or is not ad-hoc signed.
# TEST:tools/test-macos-preview.py[PreviewTests.test_rejects_wrong_bundle_identity]
def verify_app(app: Path, version: str, commit: str, architecture: str = "arm64") -> None:
    """Verify the source, version, architecture, icon, and ad-hoc signature of a bundle.

    Args:
        app: The app bundle created by the existing macOS packager.
        version: The expected Cargo package version.
        commit: The expected full source commit hash.
        architecture: Expected `arm64` or `x86_64` input architecture.

    Returns:
        None. A mismatch raises ValueError or a command error.
    """
    check_metadata(version, commit)
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    expected = {
        "CFBundleIdentifier": "dev.dogr.desktop",
        "CFBundleVersion": version,
        "DogrGitCommitFull": commit,
        "DogrBuildProfile": "release",
        "CFBundleIconFile": "Dogr",
        "LSMinimumSystemVersion": "12.0",
    }
    if any(info.get(key) != value for key, value in expected.items()):
        raise ValueError("app metadata does not match the requested release")
    if not (app / "Contents/Resources/Dogr.icns").is_file():
        raise ValueError("the app icon is missing")
    binary = app / "Contents/MacOS/dogr-app"
    if architecture not in ("arm64", "x86_64"):
        raise ValueError("unsupported input architecture")
    if run("lipo", "-archs", str(binary)).split() != [architecture]:
        raise ValueError(f"the input app must contain only the {architecture} architecture")
    # The executable must not require a newer macOS than the bundle claims to support.
    build_info = run("vtool", "-show-build", str(binary))
    minimums = re.findall(r"^\s*minos\s+(\d+(?:\.\d+)*)\s*$", build_info, re.MULTILINE)
    if (not re.search(r"^\s*platform\s+MACOS\s*$", build_info, re.MULTILINE) or not minimums
            or any(tuple(map(int, minimum.split("."))) > (12, 0, 0) for minimum in minimums)):
        raise ValueError("the executable requires a newer macOS than the bundle declares")
    run("codesign", "--verify", "--deep", "--strict", str(app))
    # codesign writes its identity description to stderr even on success.
    identity = subprocess.run(
        ["codesign", "--display", "--verbose=4", str(app)], capture_output=True, text=True, check=True
    )
    if "signature=adhoc" not in (identity.stdout + identity.stderr).lower():
        raise ValueError("the preview must use the expected ad-hoc signature")


# Render only credits matching the checkout's reviewed dependencies and bundled assets.
# TEST:tools/test-macos-preview.py[PreviewTests.test_package_creates_verified_assets]
def checked_credits_page(include_intel: bool = False) -> str:
    """Verify and render the offline notices for the current source checkout.

    Args:
        include_intel: Also check every Intel runtime dependency.

    Returns:
        A self-contained HTML page. Missing or stale notice evidence raises an exception.
    """
    root = Path(__file__).resolve().parent.parent
    inventory = third_party_credits.load_inventory(root)
    if include_intel:
        third_party_credits.verify_inventory(inventory, root, include_intel=True)
    else:
        third_party_credits.verify_inventory(inventory, root)
    return third_party_credits.render_page(inventory)


# Build both download formats in a private scratch directory; never alter an existing output.
# TEST:tools/test-macos-preview.py[PreviewTests.test_package_creates_verified_assets]
def package(app: Path, output: Path, version: str, commit: str) -> None:
    """Create an arm64 preview DMG, ZIP, checksums, and warning-bearing release notes.

    Args:
        app: The verified app bundle to include.
        output: A new or empty directory for the release files.
        version: The expected Cargo package version.
        commit: The expected full source commit hash.

    Returns:
        None. Existing output files and unverified apps are never replaced.
    """
    verify_app(app, version, commit)
    credits = checked_credits_page().encode("utf-8")
    dmg_name, zip_name = asset_names(version, commit)
    output.mkdir(parents=True, exist_ok=True)
    if any(output.iterdir()):
        raise ValueError("preview output directory must be empty")
    dmg, archive = output / dmg_name, output / zip_name
    with tempfile.TemporaryDirectory(prefix="dogr-macos-preview-", dir="/tmp") as temp:
        staging = Path(temp) / "image"
        staging.mkdir()
        staged_app = staging / "Dogr.app"
        run("ditto", str(app), str(staged_app))
        # Adding a bundled notice changes signed resources, so sign and verify the copy again.
        bundled = staged_app / "Contents/Resources" / third_party_credits.CREDITS_NAME
        bundled.write_bytes(credits)
        shutil.copyfile(bundled, staging / third_party_credits.CREDITS_NAME)
        run("codesign", "--force", "--deep", "--sign", "-", str(staged_app))
        verify_app(staged_app, version, commit)
        (staging / "Applications").symlink_to("/Applications")
        run("hdiutil", "create", "-volname", "Dogr", "-srcfolder", str(staging), "-format", "UDZO", str(dmg))
        run("hdiutil", "verify", str(dmg))
        # ZIP users also receive the readable notice beside the app, without the DMG-only shortcut.
        (staging / "Applications").unlink()
        run("ditto", "-c", "-k", "--sequesterRsrc", str(staging), str(archive))
        run("unzip", "-tq", str(archive))
    (output / "SHA256SUMS").write_text(
        "".join(f"{sha256(path)}  {path.name}\n" for path in (dmg, archive)), encoding="utf-8"
    )
    # Make the absence of Developer ID signing and Apple notarization impossible to miss.
    (output / "release-notes.md").write_text(
        "# macOS Apple Silicon preview\n\n"
        "**This is a test release. It is ad-hoc signed and is not notarized by Apple.** "
        "macOS may block it; only open it if you understand and accept that risk.\n\n"
        "This build runs on Apple Silicon Macs only. It does not support Intel Macs, "
        "and automatic application updates are not available yet.\n\n"
        f"Version: `{version}`  \nSource commit: `{commit}`\n\n"
        "Verify the downloaded DMG or ZIP against `SHA256SUMS`. A checksum detects transfer "
        "errors but does not replace a trusted developer signature.\n\n"
        "Third-party notices and source information are included in `Third-Party-Notices.html` "
        "beside and inside the application.\n",
        encoding="utf-8",
    )


# A direct publication call and the hosted gate both require current, complete offline notices.
# TEST:tools/test-macos-preview.py[PreviewTests.test_publication_rejects_stale_credits]
def check_publication_credits() -> None:
    """Reject publication when reviewed credits or their source inputs no longer match.

    Returns:
        Nothing. Missing or stale credits raise an exception before any token or draft is used.
    """
    checked_credits_page()


# Check the actual ZIP and read-only DMG, not just the source inventory, before creating a draft.
# TEST:tools/test-macos-preview.py[PreviewTests.test_rejects_missing_packaged_credits]
def verify_packaged_credits(dmg: Path, archive: Path, version: str, commit: str) -> None:
    """Verify both download formats contain the same current notices and a signed DMG app.

    Args:
        dmg: The disk image to inspect without modifying it.
        archive: The ZIP file to inspect without extracting it.
        version: The expected application version.
        commit: The expected full source commit hash.

    Returns:
        Nothing. Missing or altered notices and invalid app signatures raise an exception.
    """
    expected = checked_credits_page().encode("utf-8")
    name = third_party_credits.CREDITS_NAME
    bundled = f"Dogr.app/Contents/Resources/{name}"
    try:
        with zipfile.ZipFile(archive) as contents:
            # Duplicate ZIP names are ambiguous across extractors, so do not accept them.
            for path in (name, bundled):
                if contents.namelist().count(path) != 1 or contents.read(path) != expected:
                    raise ValueError(f"the ZIP is missing or has altered credits: {path}")
    except (zipfile.BadZipFile, KeyError) as error:
        raise ValueError("the ZIP is missing valid third-party credits") from error
    with tempfile.TemporaryDirectory(prefix="dogr-preview-verify-", dir="/tmp") as temp:
        mount = Path(temp) / "image"
        mount.mkdir()
        run("hdiutil", "verify", str(dmg))
        run("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", str(mount), str(dmg))
        try:
            if (mount / name).read_bytes() != expected or (mount / bundled).read_bytes() != expected:
                raise ValueError("the DMG is missing or has altered third-party credits")
            verify_app(mount / "Dogr.app", version, commit)
        finally:
            # This is our own read-only scratch mount; never detach an owner's disk.
            run("hdiutil", "detach", str(mount))


# Verify local checksums and then redownload every draft asset before making it public.
# TEST:tools/test-macos-preview.py[PreviewTests.test_publish_is_draft_until_downloads_match]
def publish(output: Path, version: str, commit: str, run_id: str, attempt: str) -> str:
    """Publish a uniquely tagged prerelease after verifying each uploaded asset.

    Args:
        output: The directory produced by package().
        version: The Cargo package version used to name the assets.
        commit: The full source commit hash embedded in the app.
        run_id: The GitHub Actions run identifier.
        attempt: The GitHub Actions attempt number.

    Returns:
        The newly published release tag. A failed verification leaves a draft.

    Raises:
        ValueError: Publication is blocked when credits, assets or metadata fail verification.
    """
    # This guard runs before a token is read or a GitHub draft is created.
    check_publication_credits()
    dmg, archive = asset_names(version, commit)
    if not NUMBER_PATTERN.fullmatch(run_id) or not NUMBER_PATTERN.fullmatch(attempt):
        raise ValueError("invalid GitHub Actions run identifier or attempt")
    if not os.environ.get("GH_TOKEN"):
        raise ValueError("the GitHub publication token is missing")
    files = [output / dmg, output / archive, output / "SHA256SUMS"]
    notes = output / "release-notes.md"
    expected_sums = "".join(f"{sha256(path)}  {path.name}\n" for path in files[:2])
    if files[2].read_text(encoding="utf-8") != expected_sums or not notes.is_file():
        raise ValueError("preview assets or checksums do not match")
    # Do not let a direct caller publish an older, uncredited package with fresh checksums.
    verify_packaged_credits(files[0], files[1], version, commit)
    tag = f"v{version}-arm64-preview.{run_id}.{attempt}"
    # A draft is not visible publicly while GitHub receives or verifies its assets.
    run(
        "gh", "release", "create", tag, *(str(path) for path in files),
        "--repo", PUBLISH_REPOSITORY, "--target", "main", "--draft", "--prerelease",
        "--latest=false", "--title", f"Dogr {version} macOS arm64 preview",
        "--notes-file", str(notes),
    )
    # Check the release flags and asset set while it is still private, before downloading it.
    draft = json.loads(run("gh", "release", "view", tag, "--repo", PUBLISH_REPOSITORY,
                           "--json", "tagName,isDraft,isPrerelease,assets"))
    if (draft.get("tagName") != tag or draft.get("isDraft") is not True or draft.get("isPrerelease") is not True
            or {asset.get("name") for asset in draft.get("assets", [])} != {path.name for path in files}):
        raise ValueError("GitHub draft metadata does not match the requested preview")
    with tempfile.TemporaryDirectory(prefix="dogr-preview-download-", dir="/tmp") as temp:
        run("gh", "release", "download", tag, "--repo", PUBLISH_REPOSITORY, "--dir", temp)
        for path in files:
            downloaded = Path(temp) / path.name
            if not downloaded.is_file() or sha256(downloaded) != sha256(path):
                raise ValueError(f"downloaded release asset does not match: {path.name}")
    # A prerelease is deliberately excluded from the normal latest-release endpoint.
    run("gh", "release", "edit", tag, "--repo", PUBLISH_REPOSITORY, "--draft=false", "--latest=false")
    return tag


# Keep the command-line boundary small so the workflow never passes credentials as arguments.
# TEST:tools/test-macos-preview.py[PreviewTests]
def main() -> int:
    """Run the requested package, publish, or credits-check operation.

    Returns:
        Zero on success, or a nonzero exit status when validation or a tool fails.
    """
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("package", "publish", "check-credits"))
    parser.add_argument("--output", type=Path)
    parser.add_argument("--version")
    parser.add_argument("--commit")
    parser.add_argument("--app", type=Path)
    options = parser.parse_args()
    try:
        # The hosted build can save a private artifact before checking whether public release is safe.
        if options.operation == "check-credits":
            check_publication_credits()
            print("Third-party credits match the reviewed inputs.")
            return 0
        if options.output is None or options.version is None or options.commit is None:
            raise ValueError("--output, --version and --commit are required")
        if options.operation == "package":
            if options.app is None:
                raise ValueError("--app is required when packaging")
            package(options.app, options.output, options.version, options.commit)
        else:
            tag = publish(options.output, options.version, options.commit, os.environ.get("GITHUB_RUN_ID", ""),
                          os.environ.get("GITHUB_RUN_ATTEMPT", ""))
            print(f"Published prerelease {tag} in {PUBLISH_REPOSITORY}")
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        if isinstance(error, subprocess.CalledProcessError) and error.stderr:
            print(error.stderr.strip(), file=sys.stderr)
        print(f"macos-preview: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
