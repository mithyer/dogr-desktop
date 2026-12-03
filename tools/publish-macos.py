#!/usr/bin/env python3
"""Package and publish a signed macOS build using non-secret machine configuration.

TEST:tools/test-publish-macos.py[PublishTests]
"""

import argparse
import importlib.util
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import zipfile

import dogr_config


# Import the private signing implementation without changing its existing CLI.
_SPEC = importlib.util.spec_from_file_location("macos_notarized", Path(__file__).with_name("macos-notarized.py"))
assert _SPEC is not None and _SPEC.loader is not None
signed = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(signed)
REPO = Path(__file__).resolve().parent.parent


# Reject unexpected configuration fields so private keys cannot accidentally be placed here.
# TEST:tools/test-publish-macos.py[PublishTests.test_config_rejects_secret_fields]
def load_config(path: Path) -> dict:
    """Read the non-secret release settings from a machine configuration file.

    Args:
        path: JSON file containing a `publish` section.

    Returns:
        Validated repository, target branch, team identifier and release flags.

    Raises:
        ValueError: The configuration is missing, unsafe, or contains unrecognized fields.
    """
    try:
        data = json.loads(path.read_text(encoding="utf-8"))["publish"]
    except (OSError, ValueError, KeyError, TypeError) as error:
        raise ValueError("cannot read the publish section from the configuration") from error
    allowed = {"repository", "target_branch", "team_id", "prerelease", "latest"}
    if not isinstance(data, dict) or set(data) != allowed:
        raise ValueError("publish configuration must contain only the documented non-secret fields")
    repo, branch, team = data["repository"], data["target_branch"], data["team_id"]
    if not isinstance(repo, str) or not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo):
        raise ValueError("invalid GitHub repository")
    if (not isinstance(branch, str) or not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9._/-]*", branch)
            or ".." in branch or branch.endswith(("/", ".", ".lock")) or "//" in branch):
        raise ValueError("invalid release target branch")
    if not isinstance(team, str) or not re.fullmatch(r"[A-Z0-9]{10}", team):
        raise ValueError("invalid Apple Developer team identifier")
    if not isinstance(data["prerelease"], bool) or not isinstance(data["latest"], bool):
        raise ValueError("prerelease and latest must be booleans")
    if data["prerelease"] and data["latest"]:
        raise ValueError("a prerelease cannot be marked latest")
    return data


# Resolve private credentials only from the current environment, never from JSON or CLI options.
# TEST:tools/test-publish-macos.py[PublishTests.test_package_reads_credentials_from_environment]
def package(config: dict, app: Path, output: Path, version: str, commit: str,
            intel_app: Path | None = None) -> None:
    """Sign and notarize an existing release app into a fresh DMG and ZIP.

    Args:
        config: Validated non-secret publication configuration.
        app: Ad-hoc signed release app, for example the external queue's output.
        output: Empty destination directory, preserved for inspection on failure.
        version: Expected app version.
        commit: Expected full source commit recorded in the app.
        intel_app: Optional Intel app from the same source commit for a Universal package.

    Returns:
        None; this operation does not install or publish the app.
    """
    names = ("DOGR_SIGN_IDENTITY", "DOGR_SIGN_KEYCHAIN", "ASC_KEY_PATH", "ASC_KEY_ID", "ASC_ISSUER_ID")
    values = [os.environ.get(name, "") for name in names]
    if not all(values):
        raise ValueError("signing or notarization environment variables are missing")
    if intel_app is None:
        signed.package(app, output, version, commit, values[0], Path(values[1]), Path(values[2]),
                       values[3], values[4], config["team_id"])
    else:
        signed.package(app, output, version, commit, values[0], Path(values[1]), Path(values[2]),
                       values[3], values[4], config["team_id"], intel_app=intel_app)


# Archive paths must be safe before ditto reads a package that may have been replaced.
# TEST:tools/test-publish-macos.py[PublishTests.test_rejects_unsafe_archive]
def verify_zip_paths(archive: Path) -> None:
    """Reject ZIP entries that can escape extraction or hide ambiguous files.

    Args:
        archive: ZIP file to inspect without extracting.

    Returns:
        None; raises ValueError if an entry is unsafe or duplicated.
    """
    try:
        with zipfile.ZipFile(archive) as contents:
            names = set()
            for entry in contents.infolist():
                path = PurePosixPath(entry.filename)
                if (entry.filename in names or path.is_absolute() or ".." in path.parts
                        or "\\" in entry.filename or stat.S_ISLNK(entry.external_attr >> 16)):
                    raise ValueError("ZIP contains an unsafe or duplicate entry")
                names.add(entry.filename)
            if contents.testzip() is not None:
                raise ValueError("ZIP failed its integrity check")
    except zipfile.BadZipFile as error:
        raise ValueError("invalid ZIP archive") from error


# Verify both notarized containers and matching apps before creating any public draft.
# TEST:tools/test-publish-macos.py[PublishTests.test_publication_checks_assets_before_network]
def verify_assets(config: dict, output: Path, version: str, commit: str,
                  architecture: str = "arm64") -> list[Path]:
    """Check checksums, signed app metadata, tickets and offline notices in both archives.

    Args:
        config: Validated non-secret publication configuration.
        output: Directory containing the notarized package output.
        version: Expected app version.
        commit: Expected complete source commit.
        architecture: Expected `arm64` or `universal` package architecture.

    Returns:
        The verified DMG, ZIP and checksum paths, in upload order.
    """
    signed.preview.check_metadata(version, commit)
    dmg_name, zip_name = signed.preview.asset_names(version, commit, architecture)
    dmg, archive, sums = output / dmg_name, output / zip_name, output / "SHA256SUMS"
    files = [dmg, archive, sums]
    if any(not path.is_file() or path.is_symlink() for path in files):
        raise ValueError("package assets are missing or are symlinks")
    if sums.read_text(encoding="utf-8") != "".join(f"{signed.preview.sha256(path)}  {path.name}\n" for path in files[:2]):
        raise ValueError("package checksums do not match")
    expected = (signed.preview.checked_credits_page(include_intel=True) if architecture == "universal"
                else signed.preview.checked_credits_page()).encode("utf-8")
    verify_zip_paths(archive)
    with tempfile.TemporaryDirectory(prefix="dogr-publish-verify-", dir="/tmp") as temp:
        root = Path(temp)
        extracted, mount = root / "zip", root / "dmg"
        extracted.mkdir()
        mount.mkdir()
        signed.run("ditto", "-x", "-k", str(archive), str(extracted))
        app = extracted / "Dogr.app"
        if app.is_symlink() or (extracted / signed.CREDITS_NAME).read_bytes() != expected:
            raise ValueError("ZIP app or offline notices do not match")
        if (app / "Contents/Resources" / signed.CREDITS_NAME).read_bytes() != expected:
            raise ValueError("ZIP app is missing its offline notices")
        signed.verify_signed_app(app, version, commit, config["team_id"], architecture)
        signed.run("xcrun", "stapler", "validate", str(app))
        signed.run("spctl", "--assess", "--type", "execute", str(app))
        binary_hash = signed.preview.sha256(app / "Contents/MacOS/dogr-app")
        signed.run("codesign", "--verify", "--strict", str(dmg))
        # A valid signature from a different developer must not pass this release's check.
        dmg_details = signed.run("codesign", "--display", "--verbose=4", str(dmg))
        if f"TeamIdentifier={config['team_id']}" not in dmg_details.splitlines():
            raise ValueError("DMG was signed by an unexpected Apple Developer team")
        signed.run("xcrun", "stapler", "validate", str(dmg))
        signed.run("hdiutil", "verify", str(dmg))
        signed.run("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", str(mount), str(dmg))
        try:
            image_app = mount / "Dogr.app"
            if image_app.is_symlink() or (mount / signed.CREDITS_NAME).read_bytes() != expected:
                raise ValueError("DMG app or offline notices do not match")
            if (image_app / "Contents/Resources" / signed.CREDITS_NAME).read_bytes() != expected:
                raise ValueError("DMG app is missing its offline notices")
            signed.verify_signed_app(image_app, version, commit, config["team_id"], architecture)
            signed.run("xcrun", "stapler", "validate", str(image_app))
            if signed.preview.sha256(image_app / "Contents/MacOS/dogr-app") != binary_hash:
                raise ValueError("DMG and ZIP contain different application binaries")
        finally:
            # Detach only the read-only mount created in this temporary directory.
            signed.run("hdiutil", "detach", str(mount))
    return files


# A draft stays private until GitHub serves byte-identical copies of every asset.
# TEST:tools/test-publish-macos.py[PublishTests.test_draft_is_verified_before_publication]
def publish(config: dict, output: Path, version: str, commit: str, tag: str,
            architecture: str = "arm64") -> str:
    """Publish verified notarized packages to the configured GitHub repository.

    Args:
        config: Validated non-secret release settings.
        output: Directory previously written by package().
        version: Expected app version.
        commit: Expected full source commit.
        tag: Explicit new Git tag for this release.
        architecture: Expected `arm64` or `universal` package architecture.

    Returns:
        The published release tag; failures leave a draft for manual inspection.
    """
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}", tag) or ".." in tag:
        raise ValueError("invalid release tag")
    if not os.environ.get("GH_TOKEN"):
        raise ValueError("GH_TOKEN must contain a narrowly scoped publication credential")
    signed.preview.check_metadata(version, commit)
    names = (*signed.preview.asset_names(version, commit, architecture), "SHA256SUMS", "release-notes.md")
    # A private snapshot prevents another build from replacing verified files before upload.
    with tempfile.TemporaryDirectory(prefix="dogr-publish-stage-", dir="/tmp") as temp:
        stage = Path(temp)
        for name in names:
            source = output / name
            if not source.is_file() or source.is_symlink():
                raise ValueError("package output is missing an expected file or contains a symlink")
            shutil.copyfile(source, stage / name)
        return publish_staged(config, stage, version, commit, tag, architecture)


# TEST:tools/test-publish-macos.py[PublishTests.test_draft_is_verified_before_publication]
def publish_staged(config: dict, output: Path, version: str, commit: str, tag: str,
                   architecture: str = "arm64") -> str:
    """Verify and publish an isolated snapshot of a signed package.

    Args:
        config: Validated non-secret release settings.
        output: Private snapshot directory containing the release files.
        version: Expected app version.
        commit: Expected full source commit.
        tag: Explicit new Git tag for this release.
        architecture: Expected `arm64` or `universal` package architecture.

    Returns:
        The published release tag; failures leave a draft for manual inspection.
    """
    files = verify_assets(config, output, version, commit, architecture)
    notes = output / "release-notes.md"
    if not notes.is_file() or notes.is_symlink():
        raise ValueError("release notes are missing or are a symlink")
    # Pin the public host so an inherited GH_HOST cannot redirect the scoped token.
    repository = f"github.com/{config['repository']}"
    args = ["gh", "release", "create", tag, *(str(p) for p in files), "--repo", repository,
            "--target", config["target_branch"], "--draft", "--latest=false",
            "--title", f"Dogr {version} macOS {architecture}", "--notes-file", str(notes)]
    if config["prerelease"]:
        args.append("--prerelease")
    signed.run(*args)
    data = json.loads(signed.run("gh", "release", "view", tag, "--repo", repository,
                                 "--json", "tagName,isDraft,isPrerelease,assets"))
    if (data.get("tagName") != tag or data.get("isDraft") is not True
            or data.get("isPrerelease") is not config["prerelease"]
            or {item.get("name") for item in data.get("assets", [])} != {p.name for p in files}):
        raise ValueError("GitHub draft metadata does not match the requested release")
    with tempfile.TemporaryDirectory(prefix="dogr-publish-download-", dir="/tmp") as temp:
        signed.run("gh", "release", "download", tag, "--repo", repository, "--dir", temp)
        for path in files:
            downloaded = Path(temp) / path.name
            if not downloaded.is_file() or signed.preview.sha256(downloaded) != signed.preview.sha256(path):
                raise ValueError("downloaded release asset does not match its local copy")
    signed.run("gh", "release", "edit", tag, "--repo", repository, "--draft=false",
               f"--latest={'true' if config['latest'] else 'false'}")
    # A successful edit is not enough; check the public state and warn if it is uncertain.
    published = json.loads(signed.run("gh", "release", "view", tag, "--repo", repository,
                                      "--json", "tagName,isDraft,isPrerelease"))
    if (published.get("tagName") != tag or published.get("isDraft") is not False
            or published.get("isPrerelease") is not config["prerelease"]):
        raise ValueError("release edit completed but its final state is unexpected; inspect GitHub")
    return tag


# Keep private credentials out of command-line arguments and error output.
# TEST:tools/test-publish-macos.py[PublishTests]
def main() -> int:
    """Run one explicit packaging or publication operation.

    Returns:
        Zero on success; a nonzero exit code on validation or tool failure.
    """
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("package", "publish"))
    parser.add_argument("--config", type=Path, help="non-secret JSON configuration (default: shared .dogr-local.json)")
    parser.add_argument("--app", type=Path, help="ad-hoc signed Apple Silicon release app")
    parser.add_argument("--intel-app", type=Path, help="Intel app from the same commit; creates a Universal package")
    parser.add_argument("--architecture", choices=("arm64", "universal"), default="arm64",
                        help="package architecture to publish (default: arm64)")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--version", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--tag", help="new GitHub release tag (required for publish)")
    args = parser.parse_args()
    try:
        config = load_config(args.config or dogr_config.find_config(REPO))
        if args.operation == "package":
            if args.app is None:
                raise ValueError("--app is required for packaging")
            if args.architecture == "universal" and args.intel_app is None:
                raise ValueError("Universal packaging requires --intel-app")
            package(config, args.app, args.output, args.version, args.commit, args.intel_app)
        else:
            if not args.tag:
                raise ValueError("--tag is required for publication")
            if args.intel_app is not None:
                raise ValueError("--intel-app is only used when packaging")
            print(f"Published release {publish(config, args.output, args.version, args.commit, args.tag, args.architecture)}")
        return 0
    except (OSError, ValueError, RuntimeError, dogr_config.ConfigError, subprocess.SubprocessError) as error:
        print(f"publish-macos: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
