#!/usr/bin/env python3
"""Package or publish macOS, Windows and Linux builds through GitHub Actions or locally.

Only non-secret settings come from machine configuration; credentials stay in the
local environment or the repository's GitHub Actions secrets.

TEST:tools/test-desktop-publish.py[PublishTests]
"""

import argparse
import base64
import datetime
import importlib.util
import json
import os
from pathlib import Path, PurePosixPath
import plistlib
import re
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import tomllib
import unicodedata
from urllib.parse import quote
import uuid
import zipfile

import dogr_config
import linux_package
import windows_package


# Import the macOS signing implementation without changing its existing CLI.
_SPEC = importlib.util.spec_from_file_location("macos_notarized", Path(__file__).with_name("macos-notarized.py"))
assert _SPEC is not None and _SPEC.loader is not None
signed = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(signed)
REPO = Path(__file__).resolve().parent.parent

# Canonical open-source GitHub repository, isolated feed branch and signed release team identifier.
OPEN_REPOSITORY = "mithyer/dogr-desktop"
OPEN_FEED_BRANCH = "release-feeds"
DEFAULT_TEAM_ID = "7X9CQ3AD4W"
MACOS_TARGETS = ("macos-arm64", "macos-x86_64")
LINUX_TARGETS = tuple(linux_package.TARGETS)
ALL_TARGETS = (*MACOS_TARGETS, windows_package.TARGET, *LINUX_TARGETS)

# Each target maps to a package selector and the exact Cargo target triple.
# TEST:tools/test-desktop-publish.py[PublishTests.test_targets_accept_platform_combinations_and_reject_duplicates]
TARGETS = {
    "macos-arm64": ("arm64", "aarch64-apple-darwin"),
    "macos-x86_64": ("x86_64", "x86_64-apple-darwin"),
    windows_package.TARGET: (windows_package.TARGET, "x86_64-pc-windows-msvc"),
    "linux-x86_64": ("linux-x86_64", linux_package.TARGETS["linux-x86_64"][0]),
    "linux-arm64": ("linux-arm64", linux_package.TARGETS["linux-arm64"][0]),
}
# Pin native runner images per OS and CPU so every platform compiles and tests natively except macOS Intel.
RUNNERS = {
    "macos-arm64": "macos-26",
    "macos-x86_64": "macos-26",
    windows_package.TARGET: "windows-2022",
    "linux-x86_64": "ubuntu-22.04",
    "linux-arm64": "ubuntu-22.04-arm",
}
# The shape of the update file the app reads (crates/dogr-app/src/app_update.rs, FEED_SCHEMA); change both together.
FEED_SCHEMA = 1
# The app bounds each language's short display text to this many Unicode characters too.
SUMMARY_MAX_CHARS = 120
# Use the same language codes as crates/dogr-app/src/i18n.rs.
SUMMARY_LANGUAGES = frozenset("en de es ko ja zh zh-TW ru it fr pt tr".split())
# Historical spellings remain available for the existing single-target CLI.
TARGET_ALIASES = {"arm64": "macos-arm64", "x86_64": "macos-x86_64"}
# A dispatch requires this workflow to exist on the source repository's default branch.
GITHUB_WORKFLOW = "macos-publish.yml"
# Expected little-endian 64-bit Mach-O CPU types when verifying signed archives on non-macOS publish runners.
MACHO_CPU_TYPES = {"arm64": 0x0100000C, "x86_64": 0x01000007}


def is_macos_target(target: str) -> bool:
    """Return True when the canonical target names a macOS build."""
    return target in MACOS_TARGETS


def is_linux_target(target: str) -> bool:
    """Return True when the canonical target names a Linux build."""
    return target in linux_package.TARGETS


def validate_config(data: dict) -> dict:
    """Validate a decoded non-secret publish configuration mapping.

    Args:
        data: Mapping expected to contain only the documented `publish` fields.

    Returns:
        Validated dictionary copy; raises ValueError if fields are missing, unexpected or malformed.
    """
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
    return dict(data)


# Reject unexpected configuration fields so private keys cannot accidentally be placed here.
# TEST:tools/test-desktop-publish.py[PublishTests.test_config_rejects_secret_fields]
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
    return validate_config(data)


# TEST:tools/test-desktop-publish.py[PublishTests.test_open_mode_uses_open_repo_and_all_targets_without_config]
def load_open_config(config_path: Path | None) -> dict:
    """Build validated settings targeting the open-source repository and its isolated feed branch.

    Args:
        config_path: Optional explicit config file overriding local defaults.

    Returns:
        Validated publish settings forced onto `OPEN_REPOSITORY` and `OPEN_FEED_BRANCH`.
    """
    base = {
        "repository": OPEN_REPOSITORY,
        "target_branch": OPEN_FEED_BRANCH,
        "team_id": DEFAULT_TEAM_ID,
        "prerelease": True,
        "latest": False,
    }
    if config_path is not None:
        loaded = load_config(config_path)
    else:
        try:
            detected = dogr_config.find_config(REPO)
            raw = json.loads(detected.read_text(encoding="utf-8"))
            loaded = validate_config(raw["publish"]) if "publish" in raw else base
        except (dogr_config.ConfigError, OSError, ValueError, KeyError, TypeError):
            loaded = base
    loaded["repository"] = OPEN_REPOSITORY
    loaded["target_branch"] = OPEN_FEED_BRANCH
    return validate_config(loaded)


# Validate the whole selection before starting any build or publishing any release.
# TEST:tools/test-desktop-publish.py[PublishTests.test_targets_accept_platform_combinations_and_reject_duplicates]
def parse_targets(value: str) -> list[str]:
    """Normalize a comma-separated list of supported operating-system and CPU targets.

    Args:
        value: Target names or the historical single-architecture aliases.

    Returns:
        Ordered, unique canonical target names; invalid targets raise ValueError.
    """
    targets = []
    for item in value.split(","):
        target = TARGET_ALIASES.get(item, item)
        if target not in TARGETS or target in targets:
            raise ValueError(f"unsupported or duplicate package target: {item!r}")
        targets.append(target)
    return targets


# An aggregated release may mark GitHub's latest release only when it contains signed stable macOS builds.
# TEST:tools/test-desktop-publish.py[PublishTests.test_release_preview_and_latest_rules_for_aggregated_targets]
def release_is_preview(config: dict, targets: list[str] | str) -> bool:
    """Tell whether the resulting GitHub Release must be marked as a prerelease.

    Args:
        config: Validated release settings.
        targets: One canonical target or the full selected target list for an aggregated release.

    Returns:
        True when `prerelease` is requested or when no signed macOS target is included.
    """
    selected = [targets] if isinstance(targets, str) else list(targets)
    return bool(config["prerelease"]) or not any(is_macos_target(target) for target in selected)


# TEST:tools/test-desktop-publish.py[PublishTests.test_release_preview_and_latest_rules_for_aggregated_targets]
def check_publish_selection(config: dict, targets: list[str]) -> None:
    """Refuse a selection that would mark a prerelease or unsigned-only release as GitHub's latest release.

    Args:
        config: Validated release settings.
        targets: Canonical targets selected for publication.

    Returns:
        None; raises ValueError when `latest` is combined with a preview or unsigned-only selection.
    """
    if config["latest"] and release_is_preview(config, targets):
        raise ValueError("a prerelease or unsigned-only release cannot be marked latest (latest=false)")


# A small JSON file in the public feed branch follows each public release:
# - stable releases write `update/<target>.json` (macOS) and `download/<target>.json` (Windows/Linux),
# - preview releases write `preview/<target>.json` for all selected targets with an auto-incrementing `preview_build`
#   so previews never collide with or block the stable release of the same base version.
# TEST:tools/test-desktop-publish.py[PublishTests.test_windows_and_linux_always_get_download_files,PublishTests.test_preview_releases_write_preview_feed_with_build_number]
def writes_small_file(config: dict, target: str, *, preview: bool | None = None) -> bool:
    """Tell whether publishing a target writes a small JSON metadata file on the feed branch.

    Args:
        config: Validated release settings.
        target: Canonical package target.
        preview: Optional prerelease state of the aggregated release (defaults to `config['prerelease']`).

    Returns:
        True for every canonical target; stable releases write `update/` or `download/`, and preview releases write
        the isolated `preview/` folder without touching stable feeds.
    """
    _ = (config, preview)
    return target in TARGETS


# What the owner still has to do on dogr.dev once a stable release is public. The tool only lists it: the site lives in the
# parent repository (`dogr/`), and its edit, push and deploy need the owner's own permission.
# TEST:tools/test-desktop-publish.py[PublishTests.test_a_stable_release_lists_the_site_follow_ups]
def stable_follow_ups(config: dict, targets: list[str], version: str, publishing: bool) -> list[str]:
    """List the manual steps that follow a stable public release.

    Args:
        config: Validated release settings.
        targets: Canonical targets of the run.
        version: Version of the release (from `Cargo.toml`).
        publishing: True when the run is going to publish (a dry run publishes nothing).

    Returns:
        Lines to print, or an empty list for a dry run and for a preview (a preview is not announced on the site).
    """
    if not publishing or release_is_preview(config, targets):
        return []
    return [
        f"After the release of {version} is public, update dogr.dev/desktop (the owner decides; nothing here does it):",
        f"  1. Add {version} with its notes in all twelve languages to dogr/site/desktop-whatsnew-1.json; its newest"
        " entry is the version shown on the page.",
        "  2. Run `node --test tests/site.test.mjs` in dogr/, then deploy with `npx wrangler@4 deploy` (needs permission).",
        "  3. Check that /get/mac, /get/windows and /get/linux lead to this release (the site reads the small files of"
        " this repository's release-feeds branch, so it needs no code change; a cached answer can take a minute to change).",
    ]


def small_file_folder(target: str, *, preview_feed: bool = False) -> str:
    """Name the folder of the feed branch that holds the small JSON file of a target."""
    if preview_feed:
        return "preview"
    return "download" if (target == windows_package.TARGET or is_linux_target(target)) else "update"


def small_file_name(target: str, *, preview_feed: bool = False) -> str:
    """Name the small JSON file of a target for messages."""
    if preview_feed:
        return "preview file"
    return "download file" if (target == windows_package.TARGET or is_linux_target(target)) else "update file"


# Group platform-qualified outputs while preserving existing single-target paths.
# TEST:tools/test-desktop-publish.py[PublishTests.test_legacy_single_target_and_multi_target_outputs]
def output_directory(root: Path, target: str, grouped: bool) -> Path:
    """Choose a target's separate output directory."""
    return root / target if grouped else root


# Explicit mappings prevent a multi-target local request from reusing the wrong app.
# TEST:tools/test-desktop-publish.py[PublishTests.test_multiple_targets_require_a_matching_app_for_each]
def app_inputs(values: list[str], targets: list[str]) -> dict[str, Path]:
    """Match each selected local target to its already-built app or executable."""
    if len(values) == 1 and len(targets) == 1:
        prefix, separator, path = values[0].partition("=")
        if not separator or TARGET_ALIASES.get(prefix, prefix) not in TARGETS:
            return {targets[0]: Path(values[0])}
    result: dict[str, Path] = {}
    for value in values:
        prefix, separator, path = value.partition("=")
        target = TARGET_ALIASES.get(prefix, prefix)
        if not separator or not path or target not in targets or target in result:
            raise ValueError("use one --app target=path for each selected target")
        result[target] = Path(path)
    if set(result) != set(targets):
        raise ValueError("use one --app target=path for each selected target")
    return result


# Pin API requests to GitHub.com and keep credential-bearing output out of errors.
# TEST:tools/test-desktop-publish.py[PublishTests.test_github_dispatch_carries_only_nonsecret_inputs_and_returns_run]
def github_api(method: str, endpoint: str, payload: dict | None = None) -> str:
    """Call the GitHub API using the caller's authenticated GitHub CLI."""
    command = ["gh", "api", "--hostname", "github.com", "--method", method,
               "-H", "Accept: application/vnd.github+json", endpoint]
    if payload is not None:
        command.extend(["--input", "-"])
    result = subprocess.run(command, input=json.dumps(payload) if payload is not None else None,
                            text=True, capture_output=True, check=False)
    if result.returncode:
        raise RuntimeError("GitHub API request failed; check CLI authentication and repository permissions")
    return result.stdout


# Accept only a GitHub.com source remote; never redirect the caller's credential to another host.
# TEST:tools/test-desktop-publish.py[PublishTests.test_source_remote_rejects_non_github_hosts]
def source_repository(remote: str) -> str:
    """Extract a GitHub.com owner/repository from a supported Git remote URL."""
    match = re.fullmatch(r"(?:git@github\.com:|ssh://git@github\.com/|https://github\.com/)"
                         r"([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+?)(?:\.git)?", remote)
    if match is None:
        raise ValueError("origin must be a GitHub.com repository URL")
    return match.group(1)


# Use an already-pushed ref and immutable commit; never push or dispatch a stale local tree.
# TEST:tools/test-desktop-publish.py[PublishTests.test_github_source_requires_clean_checkout]
def github_source(requested_ref: str | None, requested_commit: str | None,
                  requested_version: str | None, *, open_mode: bool = False) -> tuple[str, str, str, str]:
    """Read a clean source snapshot and its GitHub branch or tag.

    Args:
        requested_ref: Optional remote branch or tag name; defaults to the current branch.
        requested_commit: Optional full commit hash; defaults to the checked-out commit.
        requested_version: Optional version, which must match that commit's manifest.
        open_mode: When True, verify the source remote targets `OPEN_REPOSITORY`.

    Returns:
        Source repository, Git ref, full commit and package version, in that order.
    """
    def git(*args: str) -> str:
        """Run a read-only Git command in this script's repository."""
        result = subprocess.run(["git", *args], cwd=REPO, text=True, capture_output=True, check=False)
        if result.returncode:
            raise ValueError("cannot inspect the requested local Git source")
        return result.stdout.strip()

    if git("status", "--porcelain", "--untracked-files=normal", "--ignore-submodules=none"):
        raise ValueError("GitHub builds require a clean checkout; uncommitted changes are not uploaded")
    remote = source_repository(git("remote", "get-url", "origin"))
    if open_mode and remote != OPEN_REPOSITORY:
        # Allow an explicit `open` remote while staging the transition, otherwise reject wrong origins.
        open_check = subprocess.run(["git", "remote", "get-url", "open"], cwd=REPO,
                                    text=True, capture_output=True, check=False)
        if open_check.returncode == 0 and source_repository(open_check.stdout.strip()) == OPEN_REPOSITORY:
            remote = OPEN_REPOSITORY
        else:
            raise ValueError(f"--open builds require origin (or remote 'open') to point to {OPEN_REPOSITORY}")
    ref = requested_ref or git("symbolic-ref", "--quiet", "--short", "HEAD")
    if (not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9._/-]*", ref) or ".." in ref
            or "//" in ref or ref.endswith(("/", ".", ".lock"))):
        raise ValueError("invalid GitHub source branch or tag")
    commit = requested_commit or git("rev-parse", "--verify", "HEAD^{commit}")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("the full lowercase source commit is required")
    manifest = tomllib.loads(git("show", f"{commit}:crates/dogr-app/Cargo.toml"))
    version = manifest.get("package", {}).get("version")
    if not isinstance(version, str) or (requested_version is not None and requested_version != version):
        raise ValueError("the requested version does not match the source commit")
    signed.preview.check_metadata(version, commit)
    return remote, ref, commit, version


# Dispatch only after checking both the remote ref and default-branch workflow registration.
# TEST:tools/test-desktop-publish.py[PublishTests.test_github_dispatch_carries_only_nonsecret_inputs_and_returns_run,PublishTests.test_github_dispatch_rejects_advanced_branch_before_start]
def dispatch_github(repository: str, ref: str, config: dict, targets: list[str], version: str,
                    commit: str, publish_directly: bool, tag: str) -> str:
    """Start one GitHub Actions run without transferring local credentials."""
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository):
        raise ValueError("invalid GitHub source repository")
    remote = json.loads(github_api("GET", f"repos/{repository}/commits/{quote(ref, safe='')}"))
    if remote.get("sha") != commit:
        raise ValueError("the GitHub source ref does not point to the requested commit; push or select the right ref")
    try:
        workflow = json.loads(github_api("GET", f"repos/{repository}/actions/workflows/{GITHUB_WORKFLOW}"))
    except RuntimeError as error:
        raise ValueError("the publishing workflow is unavailable; check the default branch and GitHub Actions access") from error
    if workflow.get("state") != "active":
        raise ValueError("the GitHub publishing workflow is not enabled")
    inputs = {"targets": ",".join(targets), "source_commit": commit, "version": version,
              "publish": publish_directly, "repository": config["repository"],
              "target_branch": config["target_branch"], "team_id": config["team_id"],
              "prerelease": config["prerelease"], "latest": config["latest"], "tag": tag}
    try:
        response = json.loads(github_api("POST", f"repos/{repository}/actions/workflows/{GITHUB_WORKFLOW}/dispatches",
                                         {"ref": ref, "inputs": inputs, "return_run_details": True}))
        run_id, url = response["workflow_run_id"], response["html_url"]
        if not isinstance(run_id, int) or url != f"https://github.com/{repository}/actions/runs/{run_id}":
            raise ValueError("unexpected run details")
    except (RuntimeError, ValueError, KeyError, TypeError) as error:
        raise RuntimeError("GitHub dispatch was not confirmed; inspect Actions for a run before retrying") from error
    return url


# Resolve private credentials only from the current environment, never from JSON or CLI options.
# TEST:tools/test-desktop-publish.py[PublishTests.test_package_reads_credentials_from_environment]
def package(config: dict, app: Path, output: Path, version: str, commit: str,
            architecture: str = "arm64", *, display_version: str | None = None) -> None:
    """Sign and notarize an existing release app into a fresh DMG and ZIP."""
    names = ("DOGR_SIGN_IDENTITY", "DOGR_SIGN_KEYCHAIN", "ASC_KEY_PATH", "ASC_KEY_ID", "ASC_ISSUER_ID")
    values = [os.environ.get(name, "") for name in names]
    if not all(values):
        raise ValueError("signing or notarization environment variables are missing")
    extra = {"display_version": display_version} if display_version is not None else {}
    signed.package(app, output, version, commit, values[0], Path(values[1]), Path(values[2]),
                   values[3], values[4], config["team_id"], architecture=architecture, **extra)


# Archive paths must be safe before ditto reads a package that may have been replaced.
# TEST:tools/test-desktop-publish.py[PublishTests.test_rejects_unsafe_archive]
def verify_zip_paths(archive: Path) -> None:
    """Reject ZIP entries that can escape extraction or hide ambiguous files."""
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


def _verify_macos_portable(archive: Path, expected_credits: bytes, version: str, commit: str,
                           architecture: str) -> None:
    """Inspect macOS ZIP contents in pure Python on non-macOS CI publish runners.

    Apple signing, notarization, Gatekeeper and DMG verification run natively in the `macos-26` build job
    before artifacts reach the Linux `publish` job.
    """
    short = version.removesuffix(".0") if version.endswith(".0") and version.count(".") == 2 else version
    with zipfile.ZipFile(archive) as contents:
        if contents.read(signed.CREDITS_NAME) != expected_credits:
            raise ValueError("ZIP app or offline notices do not match")
        if contents.read(f"Dogr.app/Contents/Resources/{signed.CREDITS_NAME}") != expected_credits:
            raise ValueError("ZIP app is missing its offline notices")
        plist = plistlib.loads(contents.read("Dogr.app/Contents/Info.plist"))
        if (plist.get("CFBundleIdentifier") != "dev.dogr.desktop"
                or plist.get("CFBundleVersion") != version
                or plist.get("CFBundleShortVersionString") != short
                or plist.get("DogrGitCommitFull") != commit
                or plist.get("DogrBuildProfile") != "release"):
            raise ValueError("ZIP app Info.plist metadata does not match the release")
        with contents.open("Dogr.app/Contents/MacOS/dogr-app") as exe_stream:
            macho_header = exe_stream.read(8)
        if len(macho_header) < 8:
            raise ValueError("ZIP app executable header is truncated")
        magic, cputype = struct.unpack_from("<II", macho_header, 0)
        if magic != 0xFEEDFACF or cputype != MACHO_CPU_TYPES[architecture]:
            raise ValueError("ZIP app executable architecture does not match the requested target")


# Verify packages and metadata before creating any public draft.
# TEST:tools/test-desktop-publish.py[PublishTests.test_publication_checks_assets_before_network,PublishTests.test_portable_macos_verification_checks_plist_and_macho]
def verify_assets(config: dict, output: Path, version: str, commit: str,
                  architecture: str = "arm64", *, portable_macos: bool = False,
                  windows_signed: bool = False, display_version: str | None = None) -> list[Path]:
    """Check a platform package's checksums, metadata, signature and offline notices.

    Args:
        config: Validated non-secret publication configuration.
        output: Directory containing the packaged output for this target.
        version: Expected app version.
        commit: Expected complete source commit.
        architecture: `arm64`, `x86_64`, `windows-x86_64`, `linux-x86_64` or `linux-arm64`.
        portable_macos: When True, verify macOS ZIP notices, Info.plist and Mach-O headers without macOS tools
            (used on the Linux CI `publish` runner after the `macos-26` job verified codesign/spctl/DMG).
        windows_signed: When True, require Authenticode signatures on Windows binaries and installers.
        display_version: Optional preview label (`<version>-preview.<N>`) expected in filenames and notes.

    Returns:
        Verified platform-specific assets and checksum file.
    """
    if architecture == windows_package.TARGET:
        extra: dict[str, object] = {}
        if windows_signed:
            extra["signed"] = True
        if display_version is not None:
            extra["display_version"] = display_version
        return windows_package.verify_assets(REPO, output, version, commit, **extra)
    if is_linux_target(architecture):
        if display_version is not None:
            return linux_package.verify_assets(REPO, output, version, commit, architecture,
                                               display_version=display_version)
        return linux_package.verify_assets(REPO, output, version, commit, architecture)
    signed.preview.check_metadata(version, commit)
    dmg_name, zip_name = signed.preview.asset_names(version, commit, architecture, display_version=display_version)
    dmg, archive, sums = output / dmg_name, output / zip_name, output / "SHA256SUMS"
    files = [dmg, archive, sums]
    if any(not path.is_file() or path.is_symlink() for path in files):
        raise ValueError("package assets are missing or are symlinks")
    if sums.read_text(encoding="utf-8") != "".join(f"{signed.preview.sha256(path)}  {path.name}\n" for path in files[:2]):
        raise ValueError("package checksums do not match")
    expected = (signed.preview.checked_credits_page(include_intel=True) if architecture == "x86_64"
                else signed.preview.checked_credits_page()).encode("utf-8")
    verify_zip_paths(archive)
    if sys.platform != "darwin" and not portable_macos:
        raise ValueError("macOS asset verification requires macOS unless --portable-verify is set")
    if portable_macos:
        _verify_macos_portable(archive, expected, version, commit, architecture)
        return files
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
            signed.run("hdiutil", "detach", str(mount))
    return files


def _target_assets(target: str, version: str, commit: str, *, display_version: str | None = None) -> tuple[str, ...]:
    """Return the package archive filename(s) expected for one canonical target."""
    if target == windows_package.TARGET:
        return (
            windows_package.installer_name(version, commit, display_version=display_version),
            windows_package.asset_name(version, commit, display_version=display_version),
        )
    if is_linux_target(target):
        return (linux_package.asset_name(target, version, commit, display_version=display_version),)
    return signed.preview.asset_names(version, commit, TARGETS[target][0], display_version=display_version)


def _target_platform_label(target: str) -> str:
    """Return the human-readable heading label for one target in release notes."""
    if target == windows_package.TARGET:
        return "Windows x64"
    if target == "linux-x86_64":
        return "Linux x64"
    if target == "linux-arm64":
        return "Linux ARM64"
    return f"macOS {TARGETS[target][0]}"


# TEST:tools/test-desktop-publish.py[PublishTests.test_unified_release_stages_all_targets_and_checks_download]
def publish_combined(config: dict, targets: list[str], outputs: dict[str, Path],
                     version: str, commit: str, tag: str, *, portable_macos: bool = False,
                     windows_signed: bool = False, display_version: str | None = None) -> str:
    """Verify all selected targets, stage one combined Release and publish after byte comparison.

    Args:
        config: Validated non-secret release settings.
        targets: Ordered canonical target list.
        outputs: Mapping from each target to its verified output directory.
        version: Expected app version.
        commit: Expected 40-character source commit.
        tag: Explicit new Git tag for the combined release.
        portable_macos: Whether to run portable ZIP verification for macOS targets.

    Returns:
        The published Git tag.
    """
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}", tag) or ".." in tag:
        raise ValueError("invalid release tag")
    if not os.environ.get("GH_TOKEN"):
        raise ValueError("GH_TOKEN must contain a narrowly scoped publication credential")
    signed.preview.check_metadata(version, commit)
    check_publish_selection(config, targets)
    preview = release_is_preview(config, targets)

    with tempfile.TemporaryDirectory(prefix="dogr-publish-stage-") as temp:
        stage = Path(temp)
        upload_paths: list[Path] = []
        seen_names: set[str] = set()
        sum_lines: list[str] = []
        note_sections: list[str] = []

        for target in targets:
            directory = outputs[target]
            verify_extra = {"display_version": display_version} if display_version is not None else {}
            verified = verify_assets(config, directory, version, commit, TARGETS[target][0],
                                     portable_macos=portable_macos, windows_signed=windows_signed, **verify_extra)
            notes = directory / "release-notes.md"
            if not notes.is_file() or notes.is_symlink():
                raise ValueError("release notes are missing or are a symlink")
            note_sections.append(notes.read_text(encoding="utf-8").strip())
            sums = directory / "SHA256SUMS"
            sum_lines.append(sums.read_text(encoding="utf-8").rstrip("\n"))
            for item in verified:
                if item.name in ("SHA256SUMS", "release-notes.md"):
                    continue
                if item.name in seen_names:
                    raise ValueError(f"duplicate package asset name: {item.name}")
                seen_names.add(item.name)
                copied = stage / item.name
                shutil.copyfile(item, copied)
                upload_paths.append(copied)

        combined_sums = stage / "SHA256SUMS"
        combined_sums.write_text("\n".join(line for line in sum_lines if line) + "\n", encoding="utf-8")
        upload_paths.append(combined_sums)

        combined_notes = stage / "release-notes.md"
        shown = display_version or version
        if len(targets) == 1:
            combined_notes.write_text(note_sections[0] + "\n", encoding="utf-8")
            title = f"Dogr {shown} {_target_platform_label(targets[0])}"
        else:
            combined_notes.write_text(
                f"# Dogr {shown}\n\n"
                f"Source commit: `{commit}`.\n\n"
                "---\n\n" + "\n\n---\n\n".join(note_sections) + "\n",
                encoding="utf-8",
            )
            title = f"Dogr {shown}"

        repository = f"github.com/{config['repository']}"
        # Tag the exact verified source commit rather than the feed branch so GitHub tags match built source.
        args = ["gh", "release", "create", tag, *(str(p) for p in upload_paths), "--repo", repository,
                "--target", commit, "--draft", "--latest=false",
                "--title", title, "--notes-file", str(combined_notes)]
        if preview:
            args.append("--prerelease")
        signed.run(*args)
        data = json.loads(signed.run("gh", "release", "view", tag, "--repo", repository,
                                     "--json", "tagName,isDraft,isPrerelease,assets"))
        if (data.get("tagName") != tag or data.get("isDraft") is not True
                or data.get("isPrerelease") is not preview
                or {item.get("name") for item in data.get("assets", [])} != {p.name for p in upload_paths}):
            raise ValueError("GitHub draft metadata does not match the requested release")
        with tempfile.TemporaryDirectory(prefix="dogr-publish-download-") as download_temp:
            signed.run("gh", "release", "download", tag, "--repo", repository, "--dir", download_temp)
            for path in upload_paths:
                downloaded = Path(download_temp) / path.name
                if not downloaded.is_file() or signed.preview.sha256(downloaded) != signed.preview.sha256(path):
                    raise ValueError("downloaded release asset does not match its local copy")
        signed.run("gh", "release", "edit", tag, "--repo", repository, "--draft=false",
                   f"--latest={'true' if config['latest'] else 'false'}")
        published = json.loads(signed.run("gh", "release", "view", tag, "--repo", repository,
                                          "--json", "tagName,isDraft,isPrerelease"))
        if (published.get("tagName") != tag or published.get("isDraft") is not False
                or published.get("isPrerelease") is not preview):
            raise ValueError("release edit completed but its final state is unexpected; inspect GitHub")
    return tag


# Single-target wrapper retained for compatibility with direct callers.
# TEST:tools/test-desktop-publish.py[PublishTests.test_draft_is_verified_before_publication]
def publish(config: dict, output: Path, version: str, commit: str, tag: str,
            architecture: str = "arm64", *, portable_macos: bool = False) -> str:
    """Verify and publish one target package directory as a draft-first release."""
    target = TARGET_ALIASES.get(architecture, architecture)
    if target not in TARGETS:
        raise ValueError(f"unsupported package target: {architecture!r}")
    return publish_combined(config, [target], {target: output}, version, commit, tag,
                            portable_macos=portable_macos)


# The app compares versions the same way (crates/dogr-app/src/app_update.rs, parse_version).
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_versions_are_three_plain_numbers]
def parse_version(text: str) -> tuple[int, int, int]:
    """Read a version of exactly three plain numbers, the form Cargo uses."""
    if not isinstance(text, str) or not re.fullmatch(r"[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}", text):
        raise ValueError("the version must be three plain numbers such as 0.2.0")
    major, minor, patch = (int(part) for part in text.split("."))
    return major, minor, patch


# The optional short texts travel with the source version; the full notes stay in release-notes.md.
# TEST:tools/test-desktop-publish.py[PublishTests.test_update_summary_is_versioned_and_macos_only,PublishTests.test_invalid_update_summary_stops_publication]
def read_update_summary(version: str) -> dict[str, str]:
    """Load and validate the version's short, localized update texts for stable macOS feeds."""
    parse_version(version)
    path = REPO / "distribution/update-summaries" / f"{version}.json"
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}
    if not isinstance(data, dict) or "en" not in data or not data.keys() <= SUMMARY_LANGUAGES:
        raise ValueError(f"{path.name}: update summary needs English and may use only supported language codes")
    for language, text in data.items():
        if (not isinstance(text, str) or not 1 <= len(text.strip()) <= SUMMARY_MAX_CHARS
                or any(unicodedata.category(char) in {"Cc", "Cs", "Zl", "Zp"} for char in text)):
            raise ValueError(f"{path.name}: update summary for {language} must be 1–{SUMMARY_MAX_CHARS} characters on one line")
    return {language: text.strip() for language, text in data.items()}


# Format and validate an optional positive preview build number into `<version>-preview.<N>`.
# TEST:tools/test-desktop-publish.py[PublishTests.test_next_preview_build_and_default_tag]
def format_preview_version(version: str, preview_build: int | None) -> str | None:
    """Validate an optional preview build number and return `<version>-preview.<N>`, or None."""
    if preview_build is None:
        return None
    if isinstance(preview_build, bool) or not isinstance(preview_build, int) or preview_build < 1:
        raise ValueError("preview_build must be a positive integer")
    parse_version(version)
    return f"{version}-preview.{preview_build}"


# The update/download/preview file of one target lives at a fixed path of the configured feed branch.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_document_describes_the_release_without_addresses,PublishTests.test_preview_releases_write_preview_feed_with_build_number]
def feed_document(target: str, version: str, commit: str, tag: str, directory: Path,
                  published: str, *, preview_build: int | None = None) -> dict:
    """Describe a published release for the app's update check, the site's download buttons, or preview feeds."""
    def entry(name: str) -> dict:
        path = directory / name
        return {"name": name, "size": path.stat().st_size, "sha256": signed.preview.sha256(path)}

    display_version = format_preview_version(version, preview_build)
    document = {"schema": FEED_SCHEMA, "target": target, "version": version, "tag": tag, "commit": commit,
                "published": published}
    if preview_build is not None:
        document["preview_build"] = preview_build
        document["display_version"] = display_version
    if target == windows_package.TARGET:
        return {
            **document,
            "installer": entry(windows_package.installer_name(version, commit, display_version=display_version)),
            "zip": entry(windows_package.asset_name(version, commit, display_version=display_version)),
        }
    if is_linux_target(target):
        return {**document, "tar_gz": entry(linux_package.asset_name(target, version, commit, display_version=display_version))}
    if preview_build is None and (summary := read_update_summary(version)):
        document["summary"] = summary
    dmg_name, zip_name = signed.preview.asset_names(version, commit, TARGETS[target][0], display_version=display_version)
    return {**document, "zip": entry(zip_name), "dmg": entry(dmg_name)}


# Create the isolated metadata branch automatically on first publication without touching source branches.
# TEST:tools/test-desktop-publish.py[PublishTests.test_ensure_feed_branch_creates_orphan_branch_when_missing]
def ensure_feed_branch(config: dict) -> None:
    """Ensure the configured metadata branch exists in the GitHub repository, bootstrapping an orphan root if missing."""
    repo, branch = config["repository"], config["target_branch"]
    check = subprocess.run(
        ["gh", "api", "--hostname", "github.com", "--method", "GET",
         "-H", "Accept: application/vnd.github+json",
         f"repos/{repo}/branches/{quote(branch, safe='')}"],
        text=True, capture_output=True, check=False,
    )
    if check.returncode == 0:
        return
    if "HTTP 404" not in check.stderr:
        raise RuntimeError("GitHub API request failed; check CLI authentication and repository permissions")
    readme = ("This orphan branch stores Dogr Desktop update and download JSON feeds.\n")
    blob = json.loads(github_api("POST", f"repos/{repo}/git/blobs",
                                 {"content": readme, "encoding": "utf-8"}))
    tree = json.loads(github_api("POST", f"repos/{repo}/git/trees",
                                 {"tree": [{"path": "README.md", "mode": "100644", "type": "blob",
                                            "sha": blob["sha"]}]}))
    commit = json.loads(github_api("POST", f"repos/{repo}/git/commits",
                                   {"message": "chore(feeds): initialize release metadata branch",
                                    "tree": tree["sha"], "parents": []}))
    github_api("POST", f"repos/{repo}/git/refs",
               {"ref": f"refs/heads/{branch}", "sha": commit["sha"]})


# A missing file is normal for the first release; any other failure stops publication.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_is_read_with_its_revision_and_a_missing_file_is_none]
def read_feed(config: dict, target: str, *, preview_feed: bool = False) -> tuple[dict | None, str | None]:
    """Read the current update, download, or preview file of a target from the configured repository."""
    folder = small_file_folder(target, preview_feed=preview_feed)
    label = small_file_name(target, preview_feed=preview_feed)
    endpoint = (f"repos/{config['repository']}/contents/{folder}/{target}.json"
                f"?ref={quote(config['target_branch'], safe='')}")
    command = ["gh", "api", "--hostname", "github.com", "--method", "GET",
               "-H", "Accept: application/vnd.github+json", endpoint]
    result = subprocess.run(command, text=True, capture_output=True, check=False)
    if result.returncode:
        if "HTTP 404" in result.stderr:
            return None, None
        raise RuntimeError("GitHub API request failed; check CLI authentication and repository permissions")
    data = json.loads(result.stdout)
    try:
        document = json.loads(base64.b64decode(data["content"]))
    except ValueError as error:
        raise ValueError(f"the existing {label} of {target} is not valid JSON; "
                         f"fix or delete it first") from error
    return document, data["sha"]


# Stable releases must strictly increase `version`. Preview releases allow repeated builds for the same base
# `version` with an auto-incrementing `preview_build` (`<version>-preview.<N>`) stored in `preview/<target>.json`.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_must_not_go_back_to_an_older_version,PublishTests.test_preview_releases_write_preview_feed_with_build_number]
def check_feed_order(version: str, target: str, existing: dict | None, *, preview_feed: bool = False) -> int | None:
    """Validate version ordering and return the next `preview_build` for preview feeds (or `None` for stable)."""
    label = small_file_name(target, preview_feed=preview_feed)
    wanted = parse_version(version)
    if existing is None:
        return 1 if preview_feed else None
    try:
        current_text = existing.get("version")
        if not isinstance(current_text, str):
            raise ValueError("missing version string")
        current = parse_version(current_text)
    except (ValueError, AttributeError) as error:
        raise ValueError(f"the {label} of {target} has an unreadable version; "
                         f"fix or delete it first") from error
    if not preview_feed:
        if wanted <= current:
            raise ValueError(f"the {label} of {target} already offers {existing['version']}; "
                             f"a new release needs a higher version than that")
        return None
    if wanted < current:
        raise ValueError(f"the {label} of {target} already offers {existing['version']}; "
                         f"a new preview needs version {existing['version']} or higher")
    if wanted > current:
        return 1
    previous = existing.get("preview_build", 0)
    if isinstance(previous, bool) or not isinstance(previous, int) or previous < 0:
        raise ValueError(f"the {label} of {target} has an unreadable preview_build; fix or delete it first")
    return previous + 1


# Query existing `v<version>-preview.<N>` tags so an auto-chosen preview tag never collides with a prior tag.
# TEST:tools/test-desktop-publish.py[PublishTests.test_next_preview_build_and_default_tag]
def existing_preview_tag_builds(config: dict, version: str) -> list[int]:
    """Return existing positive preview build numbers from Git tags named `v<version>-preview.<N>`."""
    parse_version(version)
    prefix = f"v{version}-preview."
    endpoint = f"repos/{config['repository']}/git/matching-refs/tags/{quote(prefix, safe='')}"
    command = ["gh", "api", "--hostname", "github.com", "--method", "GET",
               "-H", "Accept: application/vnd.github+json", endpoint]
    result = subprocess.run(command, text=True, capture_output=True, check=False)
    if result.returncode:
        if "HTTP 404" in result.stderr:
            return []
        raise RuntimeError("GitHub API request failed; check CLI authentication and repository permissions")
    try:
        refs = json.loads(result.stdout)
    except json.JSONDecodeError as error:
        raise ValueError("GitHub returned unreadable tag metadata") from error
    if not isinstance(refs, list):
        raise ValueError("GitHub returned unexpected tag metadata")
    pattern = re.compile(rf"refs/tags/{re.escape(prefix)}([1-9][0-9]*)\Z")
    builds: list[int] = []
    for item in refs:
        if not isinstance(item, dict):
            continue
        match = pattern.fullmatch(str(item.get("ref", "")))
        if match is not None:
            builds.append(int(match.group(1)))
    return builds


# Compute the next preview build number before builds start so binaries, tags, notes, assets and feeds match.
# TEST:tools/test-desktop-publish.py[PublishTests.test_next_preview_build_and_default_tag]
def next_preview_build(config: dict, targets: list[str], version: str) -> int:
    """Compute the next unused positive preview build number across preview feeds and existing preview tags."""
    parse_version(version)
    feed_next = max(
        (
            check_feed_order(
                version, target, read_feed(config, target, preview_feed=True)[0], preview_feed=True
            ) or 1
            for target in targets
        ),
        default=1,
    )
    tag_next = max(existing_preview_tag_builds(config, version), default=0) + 1
    return max(feed_next, tag_next)


# Use `v<version>-preview.<N>` as the default GitHub tag for previews so the release page clearly identifies it.
# TEST:tools/test-desktop-publish.py[PublishTests.test_next_preview_build_and_default_tag]
def default_release_tag(version: str, commit: str, run_id: str, run_attempt: str,
                        *, preview_build: int | None = None) -> str:
    """Choose the default GitHub release tag when no explicit `--tag` was supplied."""
    if preview_build is not None:
        return f"v{format_preview_version(version, preview_build)}"
    return f"v{version}-{commit[:12]}-{run_id}-{run_attempt}"


# Stable releases write `update/<target>.json` (macOS) or `download/<target>.json` (Windows/Linux).
# Preview releases write `preview/<target>.json` with `preview_build` and never touch stable feeds.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_is_written_only_for_a_public_stable_release,PublishTests.test_windows_and_linux_always_get_download_files,PublishTests.test_preview_releases_write_preview_feed_with_build_number]
def publish_feed(config: dict, target: str, version: str, commit: str, tag: str, directory: Path,
                 published: str | None = None, *, release_preview: bool | None = None,
                 preview_build: int | None = None) -> None:
    """Write the small JSON file of a target after the GitHub release is public."""
    repository = f"github.com/{config['repository']}"
    expected_preview = bool(config["prerelease"]) if release_preview is None else release_preview
    if not writes_small_file(config, target, preview=expected_preview):
        raise ValueError("this target does not write a feed file for this release channel")
    folder = small_file_folder(target, preview_feed=expected_preview)
    label = small_file_name(target, preview_feed=expected_preview)
    view = json.loads(signed.run("gh", "release", "view", tag, "--repo", repository,
                                 "--json", "tagName,isDraft,isPrerelease,assets"))
    names = {item.get("name") for item in view.get("assets", [])}
    if (view.get("tagName") != tag or view.get("isDraft") is not False
            or view.get("isPrerelease") is not expected_preview):
        raise ValueError(f"the {label} is written only for a public release that has "
                         f"the expected assets and stability")
    existing, revision = read_feed(config, target, preview_feed=expected_preview)
    next_build = check_feed_order(version, target, existing, preview_feed=expected_preview)
    chosen_build: int | None = None
    if expected_preview:
        assert next_build is not None
        chosen_build = next_build if preview_build is None else preview_build
        format_preview_version(version, chosen_build)
        if chosen_build < next_build:
            raise ValueError(f"the {label} of {target} already reached preview build {next_build - 1} for {version}; "
                             f"cannot write older build {chosen_build}")
    elif preview_build is not None:
        raise ValueError("preview_build is only valid for preview feeds")
    display_version = format_preview_version(version, chosen_build)
    needed = set(_target_assets(target, version, commit, display_version=display_version))
    if not needed <= names:
        raise ValueError(f"the {label} is written only for a public release that has "
                         f"the expected assets and stability")
    when = published or datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    document = feed_document(target, version, commit, tag, directory, when, preview_build=chosen_build)
    text = json.dumps(document, indent=2, ensure_ascii=False) + "\n"
    shown = document.get("display_version", version)
    verb = "Offer preview" if expected_preview else ("Offer" if is_macos_target(target) else "Point the site at")
    payload = {"message": f"{verb} Dogr {shown} for {target}",
               "content": base64.b64encode(text.encode("utf-8")).decode("ascii"),
               "branch": config["target_branch"]}
    if revision:
        payload["sha"] = revision
    github_api("PUT", f"repos/{config['repository']}/contents/{folder}/{target}.json", payload)


# Validate the single unified tag before any target is made public.
# TEST:tools/test-desktop-publish.py[PublishTests.test_legacy_single_target_and_multi_target_outputs]
def release_tag(base: str) -> str:
    """Validate one safe Git release tag for the unified or single-target release."""
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}", base) or ".." in base:
        raise ValueError("invalid release tag")
    return base


# Verify all target outputs before allowing any release operation.
# TEST:tools/test-desktop-publish.py[PublishTests.test_multi_target_verification_failure_never_publishes]
def verify_targets(config: dict, output: Path, version: str, commit: str,
                   targets: list[str], grouped: bool, *, portable_macos: bool = False,
                   windows_signed: bool = False, preview_build: int | None = None) -> None:
    """Verify every independently packaged target without contacting GitHub."""
    display_version = format_preview_version(version, preview_build)
    extra = {"display_version": display_version} if display_version is not None else {}
    for target in targets:
        verify_assets(config, output_directory(output, target, grouped), version, commit,
                      TARGETS[target][0], portable_macos=portable_macos, windows_signed=windows_signed, **extra)


# Complete all verification and feed order checks before creating the unified Release.
# TEST:tools/test-desktop-publish.py[PublishTests.test_multi_target_package_verifies_every_target_before_publication,PublishTests.test_multi_target_verification_failure_never_publishes]
def publish_targets(config: dict, output: Path, version: str, commit: str, targets: list[str],
                    tag: str, grouped: bool, *, portable_macos: bool = False,
                    windows_signed: bool = False, preview_build: int | None = None) -> None:
    """Verify every target, publish one unified GitHub Release and write its feed descriptors."""
    check_publish_selection(config, targets)
    resolved_tag = release_tag(tag)
    preview = release_is_preview(config, targets)
    if preview_build is not None:
        format_preview_version(version, preview_build)
        if not preview:
            raise ValueError("preview_build is only valid for prerelease or preview publications")
    verify_extra = {"preview_build": preview_build} if preview_build is not None else {}
    verify_targets(config, output, version, commit, targets, grouped,
                   portable_macos=portable_macos, windows_signed=windows_signed, **verify_extra)
    writers = [target for target in targets if writes_small_file(config, target, preview=preview)]
    if not preview and any(is_macos_target(target) for target in writers):
        read_update_summary(version)
    chosen_preview_build: int | None = None
    display_version: str | None = None
    if preview and writers:
        min_build = max(
            check_feed_order(
                version, target, read_feed(config, target, preview_feed=True)[0], preview_feed=True
            ) or 1
            for target in writers
        )
        chosen_preview_build = min_build if preview_build is None else preview_build
        if chosen_preview_build < min_build:
            raise ValueError(f"preview feeds already reached preview build {min_build - 1} for {version}; "
                             f"cannot publish older build {chosen_preview_build}")
        display_version = format_preview_version(version, chosen_preview_build)
    else:
        for target in writers:
            check_feed_order(version, target, read_feed(config, target)[0])

    outputs = {target: output_directory(output, target, grouped) for target in targets}
    published_tag = publish_combined(config, targets, outputs, version, commit, resolved_tag,
                                     portable_macos=portable_macos, windows_signed=windows_signed,
                                     display_version=display_version)
    print(f"Published release: {published_tag} ({', '.join(targets)})", flush=True)

    if writers:
        ensure_feed_branch(config)
        for target in writers:
            label = small_file_name(target, preview_feed=preview)
            try:
                publish_feed(config, target, version, commit, published_tag, outputs[target],
                             release_preview=preview, preview_build=chosen_preview_build)
            except (OSError, ValueError, RuntimeError) as error:
                raise ValueError(f"Release {published_tag} is public but {target} {label} was not written ({error}); "
                                 f"run the feed operation with the same arguments to write it") from error
            print(f"{label.capitalize()} written: {target}", flush=True)


# The recovery path when a release is public but one or more feed files could not be written.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_operation_writes_only_for_stable_releases]
def publish_feeds(config: dict, output: Path, version: str, commit: str, targets: list[str],
                  tag: str, grouped: bool, *, portable_macos: bool = False,
                  windows_signed: bool = False, preview_build: int | None = None) -> None:
    """Write the small JSON files of an already public release."""
    preview = release_is_preview(config, targets)
    if any(not writes_small_file(config, target, preview=preview) for target in targets):
        raise ValueError("this target does not write a feed file for this release channel")
    if preview_build is not None:
        format_preview_version(version, preview_build)
        if not preview:
            raise ValueError("preview_build is only valid for prerelease or preview publications")
    resolved_tag = release_tag(tag)
    verify_extra = {"preview_build": preview_build} if preview_build is not None else {}
    verify_targets(config, output, version, commit, targets, grouped,
                   portable_macos=portable_macos, windows_signed=windows_signed, **verify_extra)
    ensure_feed_branch(config)
    chosen_preview_build: int | None = None
    if preview and targets:
        min_build = max(
            check_feed_order(
                version, target, read_feed(config, target, preview_feed=True)[0], preview_feed=True
            ) or 1
            for target in targets
        )
        chosen_preview_build = min_build if preview_build is None else preview_build
        if chosen_preview_build < min_build:
            raise ValueError(f"preview feeds already reached preview build {min_build - 1} for {version}; "
                             f"cannot write older build {chosen_preview_build}")
    for target in targets:
        publish_feed(config, target, version, commit, resolved_tag, output_directory(output, target, grouped),
                     release_preview=preview, preview_build=chosen_preview_build)
        print(f"{small_file_name(target, preview_feed=preview).capitalize()} written: {target}", flush=True)


# A failed build or signature check for any target prevents all publication.
# TEST:tools/test-desktop-publish.py[PublishTests.test_multi_target_package_verifies_every_target_before_publication]
def package_targets(config: dict, apps: dict[str, Path], output: Path, version: str, commit: str,
                    targets: list[str], publish_directly: bool, tag: str, grouped: bool,
                    *, windows_installer: Path | None = None, windows_signed: bool = False,
                    preview_build: int | None = None) -> None:
    """Package independent local apps and optionally publish them as one unified Release."""
    if publish_directly:
        check_publish_selection(config, targets)
        release_tag(tag)
    display_version = format_preview_version(version, preview_build)
    for target in targets:
        directory = output_directory(output, target, grouped)
        if target == windows_package.TARGET:
            win_extra: dict[str, object] = {}
            if windows_installer is not None:
                win_extra["installer"] = windows_installer
            if windows_signed:
                win_extra["require_signed"] = True
            if display_version is not None:
                win_extra["display_version"] = display_version
            windows_package.package(REPO, apps[target], directory, version, commit, **win_extra)
        elif is_linux_target(target):
            if display_version is not None:
                linux_package.package(REPO, apps[target], directory, version, commit, target,
                                      display_version=display_version)
            else:
                linux_package.package(REPO, apps[target], directory, version, commit, target)
        else:
            if display_version is not None:
                package(config, apps[target], directory, version, commit, TARGETS[target][0],
                        display_version=display_version)
            else:
                package(config, apps[target], directory, version, commit, TARGETS[target][0])
    if publish_directly:
        pub_extra: dict[str, object] = {}
        if windows_signed:
            pub_extra["windows_signed"] = True
        if preview_build is not None:
            pub_extra["preview_build"] = preview_build
        publish_targets(config, output, version, commit, targets, tag, grouped, **pub_extra)


# Keep private credentials out of command-line arguments and error output.
# TEST:tools/test-desktop-publish.py[PublishTests]
def main() -> int:
    """Run local packaging, verification, publication, or a GitHub build request."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("package", "verify", "publish", "feed"))
    parser.add_argument("--config", type=Path, help="non-secret JSON configuration (default: shared .dogr-local.json)")
    parser.add_argument("--app", action="append", default=[], help="local app or executable path, or target=path for each target")
    parser.add_argument("--architecture", default=None, help="comma-separated platform/CPU targets (default: arm64, or all platforms with --open)")
    parser.add_argument("--github", action="store_true", help="ask GitHub Actions to build instead of using local apps")
    parser.add_argument("--open", action="store_true", help="build and publish through the open-source GitHub repository (defaults to all macOS, Windows and Linux targets)")
    parser.add_argument("--publish", action="store_true", help="publish after all requested packages verify")
    parser.add_argument("--portable-verify", action="store_true", help="verify macOS ZIP structure/Mach-O without Apple tools (for Linux CI publish jobs)")
    parser.add_argument("--windows-installer", type=Path, help="pre-built (and optionally signed) Windows Inno Setup installer")
    parser.add_argument("--windows-signed", action="store_true", help="require Authenticode signatures on Windows binaries and installers")
    parser.add_argument("--ref", help="already-pushed GitHub branch or tag (default: current branch)")
    parser.add_argument("--output", type=Path, help="local output directory; not used for GitHub builds")
    parser.add_argument("--version", help="expected version (default for GitHub: source manifest)")
    parser.add_argument("--commit", help="full source commit (default for GitHub: checked-out commit)")
    parser.add_argument("--tag", help="release tag")
    parser.add_argument("--preview-build", type=int, default=None,
                        help="positive preview build number (e.g. 1 for <version>-preview.1)")
    args = parser.parse_args()
    try:
        config = load_open_config(args.config) if args.open else load_config(args.config or dogr_config.find_config(REPO))
        architecture_arg = args.architecture
        if architecture_arg is None:
            architecture_arg = ",".join(ALL_TARGETS) if args.open else "arm64"
        targets = parse_targets(architecture_arg)
        grouped = len(targets) > 1 or architecture_arg in TARGETS
        use_github = args.github or args.open
        if use_github:
            if (args.operation != "package" or args.app or args.output or args.portable_verify
                    or args.windows_installer or args.windows_signed or args.preview_build is not None):
                raise ValueError("--github/--open packages remotely and does not accept local package inputs or verification flags")
            if args.tag and not args.publish:
                raise ValueError("--tag requires --publish for a GitHub build")
            if args.publish:
                check_publish_selection(config, targets)
            repository, ref, commit, version = github_source(args.ref, args.commit, args.version,
                                                             open_mode=args.open)
            if args.open:
                repository = OPEN_REPOSITORY
            if args.tag:
                release_tag(args.tag)
            url = dispatch_github(repository, ref, config, targets, version, commit, args.publish, args.tag or "")
            print(f"GitHub build started: {url}")
            for line in stable_follow_ups(config, targets, version, args.publish):
                print(line)
            return 0
        if args.ref:
            raise ValueError("--ref is only used for GitHub builds")
        if args.output is None or not args.version or not args.commit:
            raise ValueError("local operations require --output, --version and --commit")
        signed.preview.check_metadata(args.version, args.commit)
        if args.preview_build is not None:
            format_preview_version(args.version, args.preview_build)
        if args.operation == "package":
            if args.tag and not args.publish:
                raise ValueError("--tag requires --publish when packaging")
            if args.portable_verify:
                raise ValueError("--portable-verify is only used with verify, publish or feed")
            if args.windows_installer is not None and windows_package.TARGET not in targets:
                raise ValueError("--windows-installer requires the windows-x86_64 target")
            apps = app_inputs(args.app, targets)
            tag = args.tag or (
                f"v{format_preview_version(args.version, args.preview_build)}"
                if args.preview_build is not None
                else f"v{args.version}-{args.commit[:12]}-{uuid.uuid4().hex[:8]}"
            )
            extra = {}
            if args.windows_installer is not None:
                extra["windows_installer"] = args.windows_installer
            if args.windows_signed:
                extra["windows_signed"] = True
            if args.preview_build is not None:
                extra["preview_build"] = args.preview_build
            package_targets(config, apps, args.output, args.version, args.commit, targets, args.publish, tag, grouped, **extra)
        elif args.operation == "verify":
            if args.app or args.publish or args.tag or args.windows_installer is not None:
                raise ValueError("verify does not accept --app, --publish, --tag or --windows-installer")
            extra = {}
            if args.windows_signed:
                extra["windows_signed"] = True
            if args.preview_build is not None:
                extra["preview_build"] = args.preview_build
            verify_targets(config, args.output, args.version, args.commit, targets, grouped,
                           portable_macos=args.portable_verify, **extra)
            print("All requested packages verified")
        elif args.operation == "feed":
            if args.app or args.publish or not args.tag or args.windows_installer is not None:
                raise ValueError("feed requires --tag and does not accept --app, --publish or --windows-installer")
            extra = {}
            if args.windows_signed:
                extra["windows_signed"] = True
            if args.preview_build is not None:
                extra["preview_build"] = args.preview_build
            publish_feeds(config, args.output, args.version, args.commit, targets, args.tag, grouped,
                          portable_macos=args.portable_verify, **extra)
        else:
            if args.app or args.publish or not args.tag or args.windows_installer is not None:
                raise ValueError("publish requires --tag and does not accept --app, --publish or --windows-installer")
            extra = {}
            if args.windows_signed:
                extra["windows_signed"] = True
            if args.preview_build is not None:
                extra["preview_build"] = args.preview_build
            publish_targets(config, args.output, args.version, args.commit, targets, args.tag, grouped,
                            portable_macos=args.portable_verify, **extra)
        return 0
    except (OSError, ValueError, RuntimeError, dogr_config.ConfigError, subprocess.SubprocessError) as error:
        print(f"desktop-publish: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
