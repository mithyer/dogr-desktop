#!/usr/bin/env python3
"""Package or publish separate macOS and Windows targets through GitHub Actions or from local builds.

Only non-secret settings come from machine configuration; credentials stay in the
local environment or the private source repository's GitHub Actions secrets.

TEST:tools/test-desktop-publish.py[PublishTests]
"""

import argparse
import base64
import datetime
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
import tomllib
import unicodedata
from urllib.parse import quote
import uuid
import zipfile

import dogr_config
import windows_package


# Import the private signing implementation without changing its existing CLI.
_SPEC = importlib.util.spec_from_file_location("macos_notarized", Path(__file__).with_name("macos-notarized.py"))
assert _SPEC is not None and _SPEC.loader is not None
signed = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(signed)
REPO = Path(__file__).resolve().parent.parent

# Each target maps to a package format selector and the exact Cargo target.
# TEST:tools/test-desktop-publish.py[PublishTests.test_targets_accept_platform_combinations_and_reject_duplicates]
TARGETS = {
    "macos-arm64": ("arm64", "aarch64-apple-darwin"),
    "macos-x86_64": ("x86_64", "x86_64-apple-darwin"),
    windows_package.TARGET: (windows_package.TARGET, "x86_64-pc-windows-msvc"),
}
# Pin the runner family per platform; Windows needs native MSVC and SDK tools.
RUNNERS = {target: "windows-2022" if target == windows_package.TARGET else "macos-26" for target in TARGETS}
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


# TEST:tools/test-desktop-publish.py[PublishTests.test_windows_is_never_the_latest_release]
def check_publish_selection(config: dict, targets: list[str]) -> None:
    """Refuse a selection that would make the unsigned Windows package GitHub's "latest" release.

    The Windows ZIP has no Authenticode signature, no installer and no updater, so GitHub always shows it as a
    pre-release (see `release_is_preview`); `prerelease` in the settings then only decides about the macOS targets.

    Args:
        config: Validated release settings.
        targets: Canonical targets selected for publication.

    Returns:
        None; raises ValueError before any public operation on an unsupported selection.
    """
    if windows_package.TARGET in targets and config["latest"]:
        raise ValueError("the unsigned Windows package is a pre-release and cannot be marked latest (latest=false)")


# One target is one GitHub release; this tells whether GitHub must show it as a pre-release.
# TEST:tools/test-desktop-publish.py[PublishTests.test_windows_is_always_a_pre_release_and_gets_a_download_file]
def release_is_preview(config: dict, target: str) -> bool:
    """Tell whether a target's release is published as a GitHub pre-release.

    Args:
        config: Validated release settings.
        target: Canonical package target.

    Returns:
        True for every target when the settings say `prerelease`, and always for the unsigned Windows package.
    """
    return target == windows_package.TARGET or config["prerelease"]


# A small JSON file in the public repository follows each public release: the update file of a stable macOS release
# (read by the app) and the download file of the Windows preview (read only by the web site).
# TEST:tools/test-desktop-publish.py[PublishTests.test_windows_is_always_a_pre_release_and_gets_a_download_file]
def writes_small_file(config: dict, target: str) -> bool:
    """Tell whether publishing a target also writes its small JSON file.

    Args:
        config: Validated release settings.
        target: Canonical package target.

    Returns:
        True for a stable macOS release (its update file) and for the Windows package (its download file, which
        the site uses because Windows has no updater); False for a macOS preview.
    """
    return target == windows_package.TARGET or not config["prerelease"]


def small_file_folder(target: str) -> str:
    """Name the folder of the public repository that holds the small JSON file of a target.

    Args:
        target: Canonical package target.

    Returns:
        `download` for Windows (read by the site only), `update` for macOS (read by the app).
    """
    return "download" if target == windows_package.TARGET else "update"


def small_file_name(target: str) -> str:
    """Name the small JSON file of a target for messages.

    Args:
        target: Canonical package target.

    Returns:
        `download file` for Windows, `update file` for macOS.
    """
    return "download file" if target == windows_package.TARGET else "update file"


# Group platform-qualified outputs while preserving existing single-target paths.
# TEST:tools/test-desktop-publish.py[PublishTests.test_legacy_single_target_and_multi_target_outputs]
def output_directory(root: Path, target: str, grouped: bool) -> Path:
    """Choose a target's separate output directory.

    Args:
        root: Caller-selected output directory.
        target: Validated canonical target name.
        grouped: Whether the root contains one subdirectory per target.

    Returns:
        The directory holding this target's DMG, ZIP, and checksums.
    """
    return root / target if grouped else root


# Explicit mappings prevent a multi-target local request from reusing the wrong app.
# TEST:tools/test-desktop-publish.py[PublishTests.test_multiple_targets_require_a_matching_app_for_each]
def app_inputs(values: list[str], targets: list[str]) -> dict[str, Path]:
    """Match each selected local target to its already-built app.

    Args:
        values: One app path, or repeated `target=path` entries.
        targets: Validated canonical target names.

    Returns:
        A mapping from every selected target to its corresponding app path.
    """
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
    """Call the GitHub API using the caller's authenticated GitHub CLI.

    Args:
        method: HTTP method for the request.
        endpoint: GitHub REST path, without a host or credentials.
        payload: Optional non-secret JSON request body.

    Returns:
        The response body; failures raise a generic RuntimeError without command output.
    """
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
    """Extract a GitHub.com owner/repository from a supported Git remote URL.

    Args:
        remote: The `origin` URL from the local desktop repository.

    Returns:
        The source repository as `owner/name`; unsafe hosts and URLs are rejected.
    """
    match = re.fullmatch(r"(?:git@github\.com:|ssh://git@github\.com/|https://github\.com/)"
                         r"([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+?)(?:\.git)?", remote)
    if match is None:
        raise ValueError("origin must be a GitHub.com repository URL")
    return match.group(1)


# Use an already-pushed ref and immutable commit; never push or dispatch a stale local tree.
# TEST:tools/test-desktop-publish.py[PublishTests.test_github_source_requires_clean_checkout]
def github_source(requested_ref: str | None, requested_commit: str | None,
                  requested_version: str | None) -> tuple[str, str, str, str]:
    """Read a clean source snapshot and its GitHub branch or tag.

    Args:
        requested_ref: Optional remote branch or tag name; defaults to the current branch.
        requested_commit: Optional full commit hash; defaults to the checked-out commit.
        requested_version: Optional version, which must match that commit's manifest.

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
    """Start one GitHub Actions run without transferring local credentials.

    Args:
        repository: Private source repository in `owner/name` form.
        ref: Source branch or tag registered on GitHub.
        config: Validated non-secret public release settings.
        targets: Validated canonical build targets.
        version: Expected package version at the source commit.
        commit: Full immutable source commit.
        publish_directly: Whether the workflow should publish after all targets verify.
        tag: Optional non-secret release tag base.

    Returns:
        The newly created GitHub Actions run URL.
    """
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
    # Without `return_run_details` GitHub answers 204 with no body (since 2026-02), so the run could not be confirmed
    # although it had started (seen on 2026-12-04). A lost response may still mean a run was created; callers must
    # inspect Actions before retrying.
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
            architecture: str = "arm64") -> None:
    """Sign and notarize an existing release app into a fresh DMG and ZIP.

    Args:
        config: Validated non-secret publication configuration.
        app: Ad-hoc signed release app, for example the external queue's output.
        output: Empty destination directory, preserved for inspection on failure.
        version: Expected app version.
        commit: Expected full source commit recorded in the app.
        architecture: Expected `arm64` or `x86_64` input and output architecture.

    Returns:
        None; this operation does not install or publish the app.
    """
    names = ("DOGR_SIGN_IDENTITY", "DOGR_SIGN_KEYCHAIN", "ASC_KEY_PATH", "ASC_KEY_ID", "ASC_ISSUER_ID")
    values = [os.environ.get(name, "") for name in names]
    if not all(values):
        raise ValueError("signing or notarization environment variables are missing")
    # Pass only one thin app: Intel and Apple Silicon are independent distributions.
    signed.package(app, output, version, commit, values[0], Path(values[1]), Path(values[2]),
                   values[3], values[4], config["team_id"], architecture=architecture)


# Archive paths must be safe before ditto reads a package that may have been replaced.
# TEST:tools/test-desktop-publish.py[PublishTests.test_rejects_unsafe_archive]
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
# TEST:tools/test-desktop-publish.py[PublishTests.test_publication_checks_assets_before_network]
def verify_assets(config: dict, output: Path, version: str, commit: str,
                  architecture: str = "arm64") -> list[Path]:
    """Check the package's checksums, platform metadata and offline notices.

    Args:
        config: Validated non-secret publication configuration.
        output: Directory containing the notarized package output.
        version: Expected app version.
        commit: Expected complete source commit.
        architecture: `arm64` or `x86_64` for macOS, or the Windows package target.

    Returns:
        Verified platform-specific assets and the checksum file, in upload order.
    """
    if architecture == windows_package.TARGET:
        return windows_package.verify_assets(REPO, output, version, commit)
    signed.preview.check_metadata(version, commit)
    dmg_name, zip_name = signed.preview.asset_names(version, commit, architecture)
    dmg, archive, sums = output / dmg_name, output / zip_name, output / "SHA256SUMS"
    files = [dmg, archive, sums]
    if any(not path.is_file() or path.is_symlink() for path in files):
        raise ValueError("package assets are missing or are symlinks")
    if sums.read_text(encoding="utf-8") != "".join(f"{signed.preview.sha256(path)}  {path.name}\n" for path in files[:2]):
        raise ValueError("package checksums do not match")
    expected = (signed.preview.checked_credits_page(include_intel=True) if architecture == "x86_64"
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
# TEST:tools/test-desktop-publish.py[PublishTests.test_draft_is_verified_before_publication]
def publish(config: dict, output: Path, version: str, commit: str, tag: str,
            architecture: str = "arm64") -> str:
    """Publish verified macOS packages or a Windows preview to the configured GitHub repository.

    Args:
        config: Validated non-secret release settings.
        output: Directory previously written by package().
        version: Expected app version.
        commit: Expected full source commit.
        tag: Explicit new Git tag for this release.
        architecture: Expected `arm64` or `x86_64` package architecture.

    Returns:
        The published release tag; failures leave a draft for manual inspection.
    """
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}", tag) or ".." in tag:
        raise ValueError("invalid release tag")
    if not os.environ.get("GH_TOKEN"):
        raise ValueError("GH_TOKEN must contain a narrowly scoped publication credential")
    signed.preview.check_metadata(version, commit)
    if architecture == windows_package.TARGET:
        check_publish_selection(config, [architecture])
        archives = (windows_package.asset_name(version, commit),)
    else:
        archives = signed.preview.asset_names(version, commit, architecture)
    names = (*archives, "SHA256SUMS", "release-notes.md")
    # A private snapshot prevents another build from replacing verified files before upload.
    with tempfile.TemporaryDirectory(prefix="dogr-publish-stage-") as temp:
        stage = Path(temp)
        for name in names:
            source = output / name
            if not source.is_file() or source.is_symlink():
                raise ValueError("package output is missing an expected file or contains a symlink")
            shutil.copyfile(source, stage / name)
        return publish_staged(config, stage, version, commit, tag, architecture)


# TEST:tools/test-desktop-publish.py[PublishTests.test_draft_is_verified_before_publication]
def publish_staged(config: dict, output: Path, version: str, commit: str, tag: str,
                   architecture: str = "arm64") -> str:
    """Verify and publish an isolated snapshot of a platform package.

    Args:
        config: Validated non-secret release settings.
        output: Private snapshot directory containing the release files.
        version: Expected app version.
        commit: Expected full source commit.
        tag: Explicit new Git tag for this release.
        architecture: Expected `arm64` or `x86_64` package architecture.

    Returns:
        The published release tag; failures leave a draft for manual inspection.
    """
    platform = f"macOS {architecture}"
    if architecture == windows_package.TARGET:
        check_publish_selection(config, [architecture])
        platform = "Windows x64"
    files = verify_assets(config, output, version, commit, architecture)
    notes = output / "release-notes.md"
    if not notes.is_file() or notes.is_symlink():
        raise ValueError("release notes are missing or are a symlink")
    # Pin the public host so an inherited GH_HOST cannot redirect the scoped token.
    repository = f"github.com/{config['repository']}"
    args = ["gh", "release", "create", tag, *(str(p) for p in files), "--repo", repository,
            "--target", config["target_branch"], "--draft", "--latest=false",
            "--title", f"Dogr {version} {platform}", "--notes-file", str(notes)]
    preview = release_is_preview(config, architecture)
    if preview:
        args.append("--prerelease")
    signed.run(*args)
    data = json.loads(signed.run("gh", "release", "view", tag, "--repo", repository,
                                 "--json", "tagName,isDraft,isPrerelease,assets"))
    if (data.get("tagName") != tag or data.get("isDraft") is not True
            or data.get("isPrerelease") is not preview
            or {item.get("name") for item in data.get("assets", [])} != {p.name for p in files}):
        raise ValueError("GitHub draft metadata does not match the requested release")
    with tempfile.TemporaryDirectory(prefix="dogr-publish-download-") as temp:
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
            or published.get("isPrerelease") is not preview):
        raise ValueError("release edit completed but its final state is unexpected; inspect GitHub")
    return tag


# The app compares versions the same way (crates/dogr-app/src/app_update.rs, parse_version).
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_versions_are_three_plain_numbers]
def parse_version(text: str) -> tuple[int, int, int]:
    """Read a version of exactly three plain numbers, the form Cargo uses.

    Args:
        text: For example `0.2.0`.

    Returns:
        The three numbers; any other shape raises ValueError.
    """
    if not isinstance(text, str) or not re.fullmatch(r"[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}", text):
        raise ValueError("the version must be three plain numbers such as 0.2.0")
    major, minor, patch = (int(part) for part in text.split("."))
    return major, minor, patch


# The optional short texts travel with the source version; the full notes stay in release-notes.md.
# TEST:tools/test-desktop-publish.py[PublishTests.test_update_summary_is_versioned_and_macos_only,PublishTests.test_invalid_update_summary_stops_publication]
def read_update_summary(version: str) -> dict[str, str]:
    """Load and validate the version's short, localized update texts for stable macOS feeds.

    Args:
        version: Three-part version of the release whose file is selected.

    Returns:
        The display texts by language, or an empty dictionary if the file is absent. Invalid text raises ValueError.
    """
    parse_version(version)
    path = REPO / "distribution/update-summaries" / f"{version}.json"
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return {}
    if not isinstance(data, dict) or "en" not in data or not data.keys() <= SUMMARY_LANGUAGES:
        raise ValueError(f"{path.name}: update summary needs English and may use only supported language codes")
    for language, text in data.items():
        # Keep the field small and single-line; reject lone surrogates before the UTF-8 feed write.
        if (not isinstance(text, str) or not 1 <= len(text.strip()) <= SUMMARY_MAX_CHARS
                or any(unicodedata.category(char) in {"Cc", "Cs", "Zl", "Zp"} for char in text)):
            raise ValueError(f"{path.name}: update summary for {language} must be 1–{SUMMARY_MAX_CHARS} characters on one line")
    return {language: text.strip() for language, text in data.items()}


# The update file of one target lives at a fixed path of the public repository's target branch.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_document_describes_the_release_without_addresses]
def feed_document(target: str, version: str, commit: str, tag: str, directory: Path,
                  published: str) -> dict:
    """Describe a published release for the app's update check, or for the site's Windows download button.

    Args:
        target: Canonical package target, such as `macos-arm64` or `windows-x86_64`.
        version: Application version of the release.
        commit: Full source commit of the release.
        tag: Release tag on GitHub.
        directory: Verified package output of this target (the ZIP, and for macOS the DMG, are measured here).
        published: UTC time of the publication, as `YYYY-MM-DDTHH:MM:SSZ`.

    Returns:
        The JSON document. It carries no download address: the app builds the release page address from
        its fixed repository and the tag, so a damaged file cannot send anyone to another site.
    """
    def entry(name: str) -> dict:
        path = directory / name
        return {"name": name, "size": path.stat().st_size, "sha256": signed.preview.sha256(path)}

    document = {"schema": FEED_SCHEMA, "target": target, "version": version, "tag": tag, "commit": commit,
                "published": published}
    if target == windows_package.TARGET:
        # The Windows download file names the one ZIP; it has no disk image.
        return {**document, "zip": entry(windows_package.asset_name(version, commit))}
    # The website's Windows download file does not describe an in-app update.
    if summary := read_update_summary(version):
        document["summary"] = summary
    dmg_name, zip_name = signed.preview.asset_names(version, commit, TARGETS[target][0])
    return {**document, "zip": entry(zip_name), "dmg": entry(dmg_name)}


# A missing file is normal for the first stable release; any other failure stops publication.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_is_read_with_its_revision_and_a_missing_file_is_none]
def read_feed(config: dict, target: str) -> tuple[dict | None, str | None]:
    """Read the current update file of a target from the public repository.

    Args:
        config: Validated non-secret release settings.
        target: Canonical package target.

    Returns:
        The parsed document and the file's revision (needed to replace it), or `(None, None)` when the file does
        not exist yet. Any other failure raises.
    """
    endpoint = (f"repos/{config['repository']}/contents/{small_file_folder(target)}/{target}.json"
                f"?ref={quote(config['target_branch'], safe='')}")
    command = ["gh", "api", "--hostname", "github.com", "--method", "GET",
               "-H", "Accept: application/vnd.github+json", endpoint]
    result = subprocess.run(command, text=True, capture_output=True, check=False)
    if result.returncode:
        # `gh` reports a missing file as "HTTP 404"; that is the only failure that is not an error here.
        if "HTTP 404" in result.stderr:
            return None, None
        raise RuntimeError("GitHub API request failed; check CLI authentication and repository permissions")
    data = json.loads(result.stdout)
    try:
        document = json.loads(base64.b64decode(data["content"]))
    except ValueError as error:
        raise ValueError(f"the existing {small_file_name(target)} of {target} is not valid JSON; "
                         f"fix or delete it first") from error
    return document, data["sha"]


# A release must be newer than what the feed already offers, or the app would never see it.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_must_not_go_back_to_an_older_version]
def check_feed_order(version: str, target: str, existing: dict | None) -> None:
    """Refuse a version that is not higher than the one the update file offers.

    Args:
        version: Application version about to be published.
        target: Canonical package target (for the message).
        existing: The current update file's document, or None when there is none.

    Returns:
        None; raises ValueError when the new version is not strictly higher.
    """
    wanted = parse_version(version)
    if existing is None:
        return
    try:
        # A malformed feed must never be mistaken for an older release.
        current_text = existing.get("version")
        if not isinstance(current_text, str):
            raise ValueError("missing version string")
        current = parse_version(current_text)
    except (ValueError, AttributeError) as error:
        raise ValueError(f"the {small_file_name(target)} of {target} has an unreadable version; "
                         f"fix or delete it first") from error
    if wanted <= current:
        raise ValueError(f"the {small_file_name(target)} of {target} already offers {existing['version']}; "
                         f"a new release needs a higher version than that")


# macOS: stable releases only, a preview must never reach the update check of people who run a real version.
# Windows: its release is always a pre-release; the file only tells the site where the newest ZIP is.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_is_written_only_for_a_public_stable_release,PublishTests.test_windows_is_always_a_pre_release_and_gets_a_download_file]
def publish_feed(config: dict, target: str, version: str, commit: str, tag: str, directory: Path,
                 published: str | None = None) -> None:
    """Write the small JSON file of a target after its release is public: the update file of a stable macOS
    release, or the download file of the Windows pre-release.

    Args:
        config: Validated non-secret release settings.
        target: Canonical package target.
        version: Application version of the release.
        commit: Full source commit of the release.
        tag: Release tag on GitHub.
        directory: Verified package output of this target.
        published: UTC time to record (default: now).

    Returns:
        None; raises when the release is not public (and stable for macOS), when the version would go backwards, or
        when GitHub refuses the write.
    """
    repository = f"github.com/{config['repository']}"
    if not writes_small_file(config, target):
        raise ValueError("the update file is written only for a stable release")
    if target == windows_package.TARGET:
        needed = {windows_package.asset_name(version, commit)}
    else:
        needed = set(signed.preview.asset_names(version, commit, TARGETS[target][0]))
    view = json.loads(signed.run("gh", "release", "view", tag, "--repo", repository,
                                 "--json", "tagName,isDraft,isPrerelease,assets"))
    names = {item.get("name") for item in view.get("assets", [])}
    if (view.get("tagName") != tag or view.get("isDraft") is not False
            or view.get("isPrerelease") is not release_is_preview(config, target) or not needed <= names):
        raise ValueError(f"the {small_file_name(target)} is written only for a public release that has "
                         f"{'its package' if target == windows_package.TARGET else 'both packages (stable)'}")
    existing, revision = read_feed(config, target)
    check_feed_order(version, target, existing)
    when = published or datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    # Write translations as UTF-8, not expanded Unicode escapes, to stay within the app's feed size limit.
    text = json.dumps(feed_document(target, version, commit, tag, directory, when), indent=2, ensure_ascii=False) + "\n"
    verb = "Point the site at" if target == windows_package.TARGET else "Offer"
    payload = {"message": f"{verb} Dogr {version} for {target}",
               "content": base64.b64encode(text.encode("utf-8")).decode("ascii"),
               "branch": config["target_branch"]}
    if revision:
        payload["sha"] = revision
    github_api("PUT", f"repos/{config['repository']}/contents/{small_file_folder(target)}/{target}.json", payload)


# Validate every derived tag before any target is made public.
# TEST:tools/test-desktop-publish.py[PublishTests.test_legacy_single_target_and_multi_target_outputs]
def release_tag(base: str, target: str, multiple: bool) -> str:
    """Select one safe release tag for a separate architecture package.

    Args:
        base: Caller-supplied or generated tag base.
        target: Canonical target used as a suffix for multi-target requests.
        multiple: Whether multiple independent releases are being created.

    Returns:
        The complete release tag; invalid or overly long tags raise ValueError.
    """
    tag = f"{base}-{target}" if multiple else base
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}", tag) or ".." in tag:
        raise ValueError("invalid release tag")
    return tag


# Verify all target outputs before allowing any release operation.
# TEST:tools/test-desktop-publish.py[PublishTests.test_multi_target_verification_failure_never_publishes]
def verify_targets(config: dict, output: Path, version: str, commit: str,
                   targets: list[str], grouped: bool) -> None:
    """Verify every independently packaged target without contacting GitHub.

    Args:
        config: Validated non-secret release settings.
        output: Output root, or the single legacy output directory.
        version: Expected application version.
        commit: Expected full source commit.
        targets: Validated canonical package targets.
        grouped: Whether each target lives in its own output subdirectory.

    Returns:
        None; the first invalid package raises before any release is made public.
    """
    for target in targets:
        verify_assets(config, output_directory(output, target, grouped), version, commit, TARGETS[target][0])


# Complete the entire validation pass before creating the first release draft.
# TEST:tools/test-desktop-publish.py[PublishTests.test_multi_target_package_verifies_every_target_before_publication,PublishTests.test_multi_target_verification_failure_never_publishes]
def publish_targets(config: dict, output: Path, version: str, commit: str, targets: list[str],
                    tag: str, grouped: bool) -> None:
    """Publish separately packaged targets only after every package verifies.

    Args:
        config: Validated non-secret release settings.
        output: Output root, or the single legacy output directory.
        version: Expected application version.
        commit: Expected full source commit.
        targets: Validated canonical package targets.
        tag: Release tag base; multi-target requests receive target suffixes.
        grouped: Whether each target lives in its own output subdirectory.

    Returns:
        None; a later failure may leave earlier releases public or a draft for inspection.
    """
    check_publish_selection(config, targets)
    tags = {target: release_tag(tag, target, len(targets) > 1) for target in targets}
    verify_targets(config, output, version, commit, targets, grouped)
    # Only a stable macOS release moves its update file and a macOS preview never does; the Windows package always
    # writes its download file. A version that would not move a file forward is found now, before any release is
    # public, not after.
    writers = [target for target in targets if writes_small_file(config, target)]
    # A bad summary must fail before any stable release is made public, not when its feed is written.
    if any(target != windows_package.TARGET for target in writers):
        read_update_summary(version)
    for target in writers:
        check_feed_order(version, target, read_feed(config, target)[0])
    for target in targets:
        result = publish(config, output_directory(output, target, grouped), version, commit,
                         tags[target], TARGETS[target][0])
        # Record each completed release before starting another, so partial success is visible.
        print(f"Published {target}: {result}", flush=True)
        if target in writers:
            label = small_file_name(target)
            try:
                publish_feed(config, target, version, commit, result, output_directory(output, target, grouped))
            except (OSError, ValueError, RuntimeError) as error:
                raise ValueError(f"{target} is public as {result} but its {label} was not written ({error}); "
                                 f"run the feed operation with the same arguments to write it") from error
            print(f"{label.capitalize()} written: {target}", flush=True)


# The recovery path when a release is public but its update file could not be written.
# TEST:tools/test-desktop-publish.py[PublishTests.test_feed_operation_writes_only_for_stable_releases]
def publish_feeds(config: dict, output: Path, version: str, commit: str, targets: list[str],
                  tag: str, grouped: bool) -> None:
    """Write the small JSON files of already public releases (macOS update files, Windows download file).

    Args:
        config: Validated non-secret release settings.
        output: Output root, or the single legacy output directory.
        version: Application version of the releases.
        commit: Full source commit of the releases.
        targets: Validated canonical package targets.
        tag: Release tag base; multi-target requests receive target suffixes.
        grouped: Whether each target lives in its own output subdirectory.

    Returns:
        None; raises when the settings are for previews or a release is not public and stable.
    """
    if any(not writes_small_file(config, target) for target in targets):
        raise ValueError("preview releases have no update file; set prerelease to false for a stable release")
    tags = {target: release_tag(tag, target, len(targets) > 1) for target in targets}
    verify_targets(config, output, version, commit, targets, grouped)
    for target in targets:
        publish_feed(config, target, version, commit, tags[target], output_directory(output, target, grouped))
        print(f"{small_file_name(target).capitalize()} written: {target}", flush=True)


# A failed build or signature check for any target prevents all publication.
# TEST:tools/test-desktop-publish.py[PublishTests.test_multi_target_package_verifies_every_target_before_publication]
def package_targets(config: dict, apps: dict[str, Path], output: Path, version: str, commit: str,
                    targets: list[str], publish_directly: bool, tag: str, grouped: bool) -> None:
    """Package independent local apps and optionally publish them after verification.

    Args:
        config: Validated non-secret release settings.
        apps: One existing ad-hoc signed app or unsigned Windows executable per target.
        output: Output root, or the single legacy output directory.
        version: Expected application version.
        commit: Expected full source commit.
        targets: Validated canonical package targets.
        publish_directly: Whether to publish once all packages have verified.
        tag: Release tag base when direct publication is requested.
        grouped: Whether each target lives in its own output subdirectory.

    Returns:
        None; failures leave completed private outputs for inspection.
    """
    if publish_directly:
        check_publish_selection(config, targets)
        for target in targets:
            release_tag(tag, target, len(targets) > 1)
    for target in targets:
        directory = output_directory(output, target, grouped)
        if target == windows_package.TARGET:
            windows_package.package(REPO, apps[target], directory, version, commit)
        else:
            package(config, apps[target], directory, version, commit, TARGETS[target][0])
    if publish_directly:
        publish_targets(config, output, version, commit, targets, tag, grouped)


# Keep private credentials out of command-line arguments and error output.
# TEST:tools/test-desktop-publish.py[PublishTests]
def main() -> int:
    """Run local packaging, verification, publication, or a GitHub build request.

    Returns:
        Zero on success; a nonzero exit code on validation or tool failure.
    """
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("package", "verify", "publish", "feed"))
    parser.add_argument("--config", type=Path, help="non-secret JSON configuration (default: shared .dogr-local.json)")
    parser.add_argument("--app", action="append", default=[], help="local app or executable path, or target=path for each target")
    parser.add_argument("--architecture", default="arm64", help="comma-separated platform/CPU targets (default: arm64)")
    parser.add_argument("--github", action="store_true", help="ask GitHub Actions to build instead of using local apps")
    parser.add_argument("--publish", action="store_true", help="publish after all requested packages verify")
    parser.add_argument("--ref", help="already-pushed GitHub branch or tag (default: current branch)")
    parser.add_argument("--output", type=Path, help="local output directory; not used for GitHub builds")
    parser.add_argument("--version", help="expected version (default for GitHub: source manifest)")
    parser.add_argument("--commit", help="full source commit (default for GitHub: checked-out commit)")
    parser.add_argument("--tag", help="release tag or multi-target tag base")
    args = parser.parse_args()
    try:
        config = load_config(args.config or dogr_config.find_config(REPO))
        targets = parse_targets(args.architecture)
        # New platform-qualified targets use independent directories; old aliases keep the original layout.
        grouped = len(targets) > 1 or args.architecture in TARGETS
        if args.github:
            if args.operation != "package" or args.app or args.output:
                raise ValueError("--github packages remotely and does not accept --app or --output")
            if args.tag and not args.publish:
                raise ValueError("--tag requires --publish for a GitHub build")
            if args.publish:
                check_publish_selection(config, targets)
            repository, ref, commit, version = github_source(args.ref, args.commit, args.version)
            if args.tag:
                for target in targets:
                    release_tag(args.tag, target, len(targets) > 1)
            url = dispatch_github(repository, ref, config, targets, version, commit, args.publish, args.tag or "")
            print(f"GitHub build started: {url}")
            return 0
        if args.ref:
            raise ValueError("--ref is only used for GitHub builds")
        if args.output is None or not args.version or not args.commit:
            raise ValueError("local operations require --output, --version and --commit")
        signed.preview.check_metadata(args.version, args.commit)
        if args.operation == "package":
            if args.tag and not args.publish:
                raise ValueError("--tag requires --publish when packaging")
            apps = app_inputs(args.app, targets)
            # A random suffix avoids accidentally reusing a previous release's generated tag.
            tag = args.tag or f"v{args.version}-{args.commit[:12]}-{uuid.uuid4().hex[:8]}"
            package_targets(config, apps, args.output, args.version, args.commit, targets, args.publish, tag, grouped)
        elif args.operation == "verify":
            if args.app or args.publish or args.tag:
                raise ValueError("verify does not accept --app, --publish or --tag")
            verify_targets(config, args.output, args.version, args.commit, targets, grouped)
            print("All requested packages verified")
        elif args.operation == "feed":
            if args.app or args.publish or not args.tag:
                raise ValueError("feed requires --tag and does not accept --app or --publish")
            publish_feeds(config, args.output, args.version, args.commit, targets, args.tag, grouped)
        else:
            if args.app or args.publish or not args.tag:
                raise ValueError("publish requires --tag and does not accept --app or --publish")
            publish_targets(config, args.output, args.version, args.commit, targets, args.tag, grouped)
        return 0
    except (OSError, ValueError, RuntimeError, dogr_config.ConfigError, subprocess.SubprocessError) as error:
        print(f"desktop-publish: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
