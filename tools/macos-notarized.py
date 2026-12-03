#!/usr/bin/env python3
"""Create a privately testable, Developer ID signed and notarized macOS preview."""

import argparse
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


# Load the existing preview's source and notice checks without changing its ad-hoc behavior.
# TEST:tools/test-macos-notarized.py[NotarizedTests]
_SPEC = importlib.util.spec_from_file_location("macos_preview", Path(__file__).with_name("macos-preview.py"))
assert _SPEC is not None and _SPEC.loader is not None
preview = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(preview)

# The first signed preview is intentionally limited to the owner's existing Developer ID team.
# TEST:tools/test-macos-notarized.py[NotarizedTests.test_rejects_unexpected_identity]
TEAM_ID = "7X9CQ3AD4W"
CREDITS_NAME = "Third-Party-Notices.html"


# Capture tool output so authentication arguments and private paths are never printed by this helper.
# TEST:tools/test-macos-notarized.py[NotarizedTests.test_command_failure_does_not_echo_arguments]
def run(*args: str) -> str:
    """Run a signing tool, returning its output without exposing arguments on failure.

    Args:
        *args: Command and arguments to execute.

    Returns:
        Combined standard output and standard error; raises RuntimeError on failure.
    """
    result = subprocess.run(args, capture_output=True, text=True, check=False)
    if result.returncode:
        raise RuntimeError(f"{Path(args[0]).name} failed (exit {result.returncode}); details suppressed to protect credentials")
    return result.stdout + result.stderr


# Verify both integrity and the expected Developer ID before trusting any packaged app.
# TEST:tools/test-macos-notarized.py[NotarizedTests.test_rejects_unexpected_identity]
def verify_signed_app(app: Path, version: str, commit: str, team_id: str = TEAM_ID,
                      architecture: str = "arm64") -> None:
    """Verify a macOS app's metadata, Developer ID signature, and hardened runtime.

    Args:
        app: Signed app bundle to inspect.
        version: Expected Cargo package version.
        commit: Expected full source commit.
        team_id: Expected public Apple Developer team identifier.
        architecture: Expected `arm64` or `universal` bundle architecture.

    Returns:
        None; raises ValueError or RuntimeError on any mismatch.
    """
    preview.check_metadata(version, commit)
    import plistlib

    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    expected = {"CFBundleIdentifier": "dev.dogr.desktop", "CFBundleVersion": version,
                "DogrGitCommitFull": commit, "DogrBuildProfile": "release", "LSMinimumSystemVersion": "12.0"}
    if any(info.get(key) != value for key, value in expected.items()):
        raise ValueError("signed app metadata does not match the requested release")
    binary = app / "Contents/MacOS/dogr-app"
    expected_arches = {"arm64": {"arm64"}, "universal": {"arm64", "x86_64"}}.get(architecture)
    if expected_arches is None or set(run("lipo", "-archs", str(binary)).split()) != expected_arches:
        raise ValueError("the signed app has unexpected architectures")
    # Verification covers all slices; inspect each slice's identity and runtime separately too.
    run("codesign", "--verify", "--deep", "--strict", str(app))
    for arch in sorted(expected_arches):
        # A thin input was checked before merging, but publication may inspect an independently built app.
        build = run("vtool", "-arch", arch, "-show-build", str(binary))
        minimum = re.search(r"^\s*minos\s+(\d+)\.(\d+)(?:\.(\d+))?\s*$", build, re.MULTILINE)
        if (not re.search(r"^\s*platform\s+MACOS\s*$", build, re.MULTILINE) or minimum is None
                or (int(minimum.group(1)), int(minimum.group(2)), int(minimum.group(3) or 0)) > (12, 0, 0)):
            raise ValueError("signed app slice has an unsupported macOS deployment target")
        details = run("codesign", "--display", "--verbose=4", "--architecture", arch, str(binary))
        if (not re.fullmatch(r"[A-Z0-9]{10}", team_id)
                or f"TeamIdentifier={team_id}" not in details
                or not re.search(r"^Authority=Developer ID Application: .+ \(" + re.escape(team_id) + r"\)$", details, re.MULTILINE)
                or not re.search(r"^Timestamp=.+$", details, re.MULTILINE)
                or not re.search(r"^CodeDirectory .*flags=.*runtime", details, re.MULTILINE)):
            raise ValueError("signed app lacks the expected Developer ID, timestamp, or hardened runtime")


# Require Apple's explicit acceptance, not merely a successful upload.
# TEST:tools/test-macos-notarized.py[NotarizedTests.test_requires_apple_acceptance]
def notarize(path: Path, key: Path, key_id: str, issuer: str) -> None:
    """Submit a signed archive and wait for Apple's acceptance.

    Args:
        path: ZIP or DMG to submit.
        key: Private App Store Connect API key file.
        key_id: App Store Connect API key identifier.
        issuer: App Store Connect issuer identifier.

    Returns:
        None; raises ValueError or RuntimeError if Apple does not accept the submission.
    """
    result = run("xcrun", "notarytool", "submit", str(path), "--key", str(key), "--key-id", key_id,
                 "--issuer", issuer, "--wait", "--output-format", "json")
    try:
        response = json.loads(result)
    except json.JSONDecodeError as error:
        raise ValueError("Apple returned an invalid notarization response") from error
    if response.get("status") != "Accepted" or not response.get("id"):
        raise ValueError("Apple did not accept the notarization submission")
    print(f"Apple accepted submission {response['id']}")


# Sign after inserting notices, notarize the app before creating either distribution format.
# TEST:tools/test-macos-notarized.py[NotarizedTests.test_package_order]
def package(app: Path, output: Path, version: str, commit: str, identity: str, keychain: Path,
            api_key: Path, key_id: str, issuer: str, team_id: str = TEAM_ID,
            intel_app: Path | None = None) -> None:
    """Build a signed and notarized macOS DMG and ZIP without touching the source apps.

    Args:
        app: Ad-hoc signed input app from the normal packager.
        output: New or empty directory for private test artifacts.
        version: Expected package version.
        commit: Full source commit hash.
        identity: Developer ID Application identity to use.
        keychain: Isolated keychain containing the signing key.
        api_key: App Store Connect API private key file.
        key_id: App Store Connect API key identifier.
        issuer: App Store Connect issuer identifier.
        team_id: Expected public Apple Developer team identifier.
        intel_app: Optional separately built Intel app with the same version and commit.

    Returns:
        None; failures never publish or install the app.
    """
    preview.verify_app(app, version, commit)
    architecture = "universal" if intel_app is not None else "arm64"
    if intel_app is not None:
        # Check both thin inputs and Intel-specific notices before changing the output.
        preview.verify_app(intel_app, version, commit, architecture="x86_64")
        credits = preview.checked_credits_page(include_intel=True).encode("utf-8")
    else:
        credits = preview.checked_credits_page().encode("utf-8")
    if not identity or not keychain.is_file() or not api_key.is_file() or not key_id or not issuer:
        raise ValueError("signing and notarization credentials must be present")
    output.mkdir(parents=True, exist_ok=True)
    if any(output.iterdir()):
        raise ValueError("output directory must be empty")
    dmg_name, zip_name = preview.asset_names(version, commit, architecture)
    dmg, archive = output / dmg_name, output / zip_name
    with tempfile.TemporaryDirectory(prefix="dogr-notarized-", dir="/tmp") as temp:
        stage = Path(temp) / "image"
        stage.mkdir()
        signed = stage / "Dogr.app"
        run("ditto", str(app), str(signed))
        if intel_app is not None:
            # Merge only into the private staging copy; the signature below covers both slices.
            binary = signed / "Contents/MacOS/dogr-app"
            merged = Path(temp) / "universal-dogr-app"
            run("lipo", "-create", str(binary), str(intel_app / "Contents/MacOS/dogr-app"), "-output", str(merged))
            shutil.copymode(binary, merged)
            os.replace(merged, binary)
        (signed / "Contents/Resources" / CREDITS_NAME).write_bytes(credits)
        (stage / CREDITS_NAME).write_bytes(credits)
        # Do not use --deep when signing: unexpected nested executables must fail verification instead.
        run("codesign", "--force", "--options", "runtime", "--timestamp", "--keychain", str(keychain),
            "--sign", identity, str(signed))
        verify_signed_app(signed, version, commit, team_id, architecture)
        submission = Path(temp) / "app-submission.zip"
        run("ditto", "-c", "-k", "--keepParent", str(signed), str(submission))
        notarize(submission, api_key, key_id, issuer)
        run("xcrun", "stapler", "staple", str(signed))
        run("xcrun", "stapler", "validate", str(signed))
        verify_signed_app(signed, version, commit, team_id, architecture)
        run("spctl", "--assess", "--type", "execute", str(signed))
        (stage / "Applications").symlink_to("/Applications")
        run("hdiutil", "create", "-volname", "Dogr", "-srcfolder", str(stage), "-format", "UDZO", str(dmg))
        run("codesign", "--timestamp", "--keychain", str(keychain), "--sign", identity, str(dmg))
        notarize(dmg, api_key, key_id, issuer)
        run("xcrun", "stapler", "staple", str(dmg))
        run("xcrun", "stapler", "validate", str(dmg))
        run("codesign", "--verify", "--strict", str(dmg))
        run("hdiutil", "verify", str(dmg))
        (stage / "Applications").unlink()
        run("ditto", "-c", "-k", "--sequesterRsrc", str(stage), str(archive))
        run("unzip", "-tq", str(archive))
    (output / "SHA256SUMS").write_text(
        "".join(f"{preview.sha256(path)}  {path.name}\n" for path in (dmg, archive)), encoding="utf-8"
    )
    (output / "release-notes.md").write_text(
        f"# macOS {'Universal' if intel_app is not None else 'Apple Silicon'} notarized preview\n\n"
        "This build is signed with Developer ID and notarized by Apple. "
        + ("It contains Apple Silicon and Intel binaries for macOS 12 or newer. "
           "The Intel binary has not yet been tested on an Intel Mac. " if intel_app is not None else
           "It supports Apple Silicon and macOS 12 or newer; Intel is not supported. ")
        + "Automatic updates are not yet supported.\n\n"
        f"Version: `{version}`  \nSource commit: `{commit}`\n\n"
        "Third-party notices and source information are included beside and inside the application.\n",
        encoding="utf-8",
    )


# Read credentials only from the environment; never put private values in the workflow command line.
# TEST:tools/test-macos-notarized.py[NotarizedTests.test_cli_requires_credentials]
def main() -> None:
    """Parse the private build request and run the signing and notarization pipeline.

    Returns:
        None; exits nonzero on failure.
    """
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", required=True, type=Path)
    parser.add_argument("--intel-app", type=Path, help="Intel app from the same commit for a Universal package")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--version", required=True)
    parser.add_argument("--commit", required=True)
    args = parser.parse_args()
    names = ("DOGR_SIGN_IDENTITY", "DOGR_SIGN_KEYCHAIN", "ASC_KEY_PATH", "ASC_KEY_ID", "ASC_ISSUER_ID")
    values = [os.environ.get(name, "") for name in names]
    if not all(values):
        parser.error("signing or notarization credential is missing")
    package(args.app, args.output, args.version, args.commit, values[0], Path(values[1]), Path(values[2]),
            values[3], values[4], intel_app=args.intel_app)


if __name__ == "__main__":
    main()
