#!/usr/bin/env python3
"""Verify and render the offline third-party notices for desktop releases.

The tracked inventory contains public license texts and source locations, not private
application source. It is tied to the exact Cargo lockfile and terminal-library snapshot.
TEST:tools/test-third-party-credits.py
"""

from __future__ import annotations

import hashlib
import html
import json
from pathlib import Path
import re
import subprocess
import tomllib
from typing import Any
from urllib.parse import quote, urlsplit


# Each release checks the dependency graph for its supported Cargo target.
TARGET = "aarch64-apple-darwin"
INTEL_TARGET = "x86_64-apple-darwin"
WINDOWS_TARGET = "x86_64-pc-windows-msvc"
LINUX_X64_TARGET = "x86_64-unknown-linux-gnu"
LINUX_ARM64_TARGET = "aarch64-unknown-linux-gnu"
LINUX_TARGETS = (LINUX_X64_TARGET, LINUX_ARM64_TARGET)
# The preview bundle and its two download formats use the same visible page name.
CREDITS_NAME = "Third-Party-Notices.html"
# Restrict dependency identifiers before turning them into source URLs or HTML anchors.
NAME_PATTERN = re.compile(r"[A-Za-z0-9_-]+\Z")
VERSION_PATTERN = re.compile(r"[A-Za-z0-9.+_-]+\Z")
HASH_PATTERN = re.compile(r"[0-9a-f]{64}\Z")
# These non-Cargo components include the terminal library, its dependencies and shipped assets.
REQUIRED_COMPONENTS = frozenset({
    "Ghostty terminal library", "Highway", "simdutf", "Wuffs", "Zig translate-c", "uucode",
    "aro (build tool)", "Nerd Fonts (Ghostty reference)", "herdr-app (copied terminal and client code)",
    "JetBrains Mono", "iTerm2 Color Schemes", "Lucide icons",
})


# Read only the checked-in, offline inventory; never fetch during packaging or publication.
# TEST:tools/test-third-party-credits.py[CreditsTests]
def load_inventory(root: Path) -> dict[str, Any]:
    """Load the third-party notice inventory from the given source checkout.

    Args:
        root: Root of the committed Dogr Desktop checkout.

    Returns:
        The decoded inventory object. A missing or malformed file raises an error.
    """
    data = json.loads((root / "resources/third-party-notices.json").read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError("the third-party notice inventory must be an object")
    return data


# Hash exact bytes so changes to source licenses or lockfiles require an explicit review.
# TEST:tools/test-third-party-credits.py[CreditsTests.test_rejects_changed_inputs]
def file_sha256(path: Path) -> str:
    """Return the SHA-256 digest of one source file.

    Args:
        path: The file whose exact bytes are to be checked.

    Returns:
        The lowercase hexadecimal SHA-256 digest.
    """
    return hashlib.sha256(path.read_bytes()).hexdigest()


# Feature changes can alter distributed code even if Cargo.lock itself stays the same.
# TEST:tools/test-third-party-credits.py[CreditsTests.test_rejects_changed_inputs]
def workspace_manifests_sha256(root: Path) -> str:
    """Hash workspace manifest names and contents in a deterministic order.

    Args:
        root: Root of the source checkout whose crate manifests are to be reviewed.

    Returns:
        The lowercase SHA-256 digest of the root and immediate crate manifests.
    """
    digest = hashlib.sha256()
    # Sort by the portable name, not WindowsPath's case-insensitive ordering.
    for path in sorted([root / "Cargo.toml", *(root / "crates").glob("*/Cargo.toml")], key=Path.as_posix):
        digest.update(path.relative_to(root).as_posix().encode("utf-8") + b"\0" + path.read_bytes() + b"\0")
    return digest.hexdigest()


# Changed embedded assets may carry new license obligations even when their license files stay unchanged.
# TEST:tools/test-third-party-credits.py[CreditsTests.test_rejects_changed_inputs,test_bundled_asset_hash_detects_changes_and_links]
def bundled_assets_sha256(root: Path) -> str:
    """Hash shipped asset names and bytes in a stable order, refusing external links.

    Args:
        root: Root of the source checkout whose embedded assets are to be reviewed.

    Returns:
        The lowercase SHA-256 digest of the checked-in icon, themes, fonts and program icons.
    """
    icon = root / "resources/app-icon.svg"
    if icon.is_symlink() or not icon.is_file():
        raise ValueError("the reviewed application icon is missing or linked")
    paths = [icon]
    for relative in ("resources/themes", "crates/dogr-app/assets", "crates/dogr-term/assets"):
        directory = root / relative
        if directory.is_symlink() or not directory.is_dir():
            raise ValueError(f"the reviewed asset directory is missing or linked: {relative}")
        paths.extend(directory.rglob("*"))
    digest = hashlib.sha256()
    # Exact relative names must hash in the same order on Windows and macOS.
    for path in sorted(paths, key=Path.as_posix):
        if path.is_symlink():
            raise ValueError(f"a reviewed asset must not be a symbolic link: {path.relative_to(root)}")
        if path.is_file():
            digest.update(path.relative_to(root).as_posix().encode("utf-8") + b"\0" + path.read_bytes() + b"\0")
    return digest.hexdigest()


# Compare the recorded terminal dependency with the repository's staged gitlink, not a parent Git checkout.
# TEST:tools/test-third-party-credits.py[CreditsTests.test_rejects_changed_gitlink]
def ghostty_gitlink(root: Path) -> str:
    """Read the terminal-library submodule commit from this checkout's Git index.

    Args:
        root: Root of the committed Dogr Desktop checkout.

    Returns:
        The full Git commit recorded for ``vendor/ghostty``.
    """
    result = subprocess.run(
        ["git", "ls-files", "--stage", "--", "vendor/ghostty"], cwd=root,
        capture_output=True, text=True, check=True,
    ).stdout
    match = re.fullmatch(r"160000 ([0-9a-f]{40}) 0\tvendor/ghostty\n", result)
    if match is None:
        raise ValueError("the Ghostty submodule is absent or has an unresolved Git index entry")
    return match.group(1)


# Cargo's normal dependency tree excludes unrelated workspace packages while retaining target-specific dependencies.
# TEST:tools/test-third-party-credits.py[CreditsTests.test_rejects_missing_runtime_dependency]
def runtime_dependencies(root: Path, target: str = TARGET) -> set[tuple[str, str]]:
    """List the package names and versions used by a supported release build.

    Args:
        root: Root of the source checkout, after its locked Cargo dependencies have been fetched.
        target: The macOS, Windows or Linux Cargo target to inspect.

    Returns:
        The unique ``(name, version)`` pairs printed by Cargo, including workspace crates.
    """
    if target not in (TARGET, INTEL_TARGET, WINDOWS_TARGET, *LINUX_TARGETS):
        raise ValueError("unsupported release dependency target")
    # Include build dependencies on Windows and Linux so native SDK, pkg-config and scanner crates stay reviewed.
    edges = "normal,build" if target in (WINDOWS_TARGET, *LINUX_TARGETS) else "normal"
    result = subprocess.run(
        ["cargo", "tree", "--locked", "--offline", "--target", target, "-p", "dogr-app",
         "-e", edges, "--prefix", "none", "--format", "{p}"],
        cwd=root, capture_output=True, text=True, check=True,
    )
    found: set[tuple[str, str]] = set()
    for line in result.stdout.splitlines():
        match = re.match(r"^([A-Za-z0-9_-]+) v([^\s]+)", line)
        if match is None:
            raise ValueError("Cargo returned an unrecognised dependency line")
        found.add((match.group(1), match.group(2)))
    if not found:
        raise ValueError("Cargo returned an empty dependency graph")
    return found


# Fail closed when a source, attribution, packaged notice, or required source link changes.
# TEST:tools/test-third-party-credits.py[CreditsTests]
def verify_inventory(data: dict[str, Any], root: Path, include_intel: bool = False,
                     *, windows: bool = False, linux_target: str | None = None) -> None:
    """Verify the notice inventory against the exact dependency and asset inputs.

    Args:
        data: The decoded, offline notice inventory to validate.
        root: Root of the source checkout whose release is being prepared.
        include_intel: Also require every Intel runtime dependency to have reviewed notices.
        windows: Check the Windows release graph instead of requiring macOS dependencies on that runner.
        linux_target: Check one Linux Cargo target graph (`x86_64-unknown-linux-gnu` or `aarch64-unknown-linux-gnu`).

    Returns:
        None. An incomplete or stale inventory raises ValueError.
    """
    if windows and linux_target is not None:
        raise ValueError("cannot verify Windows and Linux release graphs at the same time")
    if data.get("schema") != 1 or data.get("target") != TARGET:
        raise ValueError("the third-party notice inventory has the wrong schema or target")
    inputs = data.get("inputs")
    if not isinstance(inputs, dict):
        raise ValueError("the third-party notice inputs are missing")
    files = {
        "cargo_lock_sha256": "Cargo.lock",
        "cargo_config_sha256": ".cargo/config.toml",
        "rust_toolchain_sha256": "rust-toolchain.toml",
        "ghostty_build_sha256": "crates/ghostty-sys/build.rs",
        "zig_installer_sha256": "tools/install-zig.sh",
        "notice_sha256": "NOTICE",
        "theme_license_sha256": "resources/themes/LICENSE-iTerm2-Color-Schemes.txt",
        "font_license_sha256": "crates/dogr-term/assets/fonts/OFL-JetBrainsMono.txt",
    }
    for key, name in files.items():
        if inputs.get(key) != file_sha256(root / name):
            raise ValueError(f"third-party notices are stale for {name}")
    if inputs.get("workspace_manifests_sha256") != workspace_manifests_sha256(root):
        raise ValueError("third-party notices are stale for the workspace Cargo manifests")
    if inputs.get("bundled_assets_sha256") != bundled_assets_sha256(root):
        raise ValueError("third-party notices are stale for the bundled assets")
    if inputs.get("ghostty_gitlink") != ghostty_gitlink(root):
        raise ValueError("third-party notices are stale for the Ghostty submodule")

    # Source replacement could make the recorded, checksum-pinned crate archives incomplete.
    workspace = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    cargo_config = tomllib.loads((root / ".cargo/config.toml").read_text(encoding="utf-8"))
    if (workspace.get("patch") or workspace.get("replace") or cargo_config.get("source")
            or cargo_config.get("patch") or cargo_config.get("replace")):
        raise ValueError("Cargo source replacements need a new third-party source review")
    lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))
    locked = {(item["name"], item["version"]): item for item in lock["package"]}
    workspace_packages = {key for key, item in locked.items() if item.get("source") is None}

    texts = data.get("texts")
    if not isinstance(texts, dict) or not texts:
        raise ValueError("the third-party license texts are missing")
    for key, lines in texts.items():
        if (not HASH_PATTERN.fullmatch(key) or not isinstance(lines, list) or not lines
                or any(not isinstance(line, str) for line in lines)
                or hashlib.sha256("".join(lines).encode("utf-8")).hexdigest() != key):
            raise ValueError("a third-party notice text does not match its digest")
    if inputs["theme_license_sha256"] not in texts or inputs["font_license_sha256"] not in texts:
        raise ValueError("the bundled theme or font license is missing from the notices")

    packages, components = data.get("packages"), data.get("components")
    if not isinstance(packages, list) or not packages or not isinstance(components, list):
        raise ValueError("the third-party component index is missing")
    indexed: set[tuple[str, str]] = set()
    mpl_packages: set[tuple[str, str]] = set()
    for item in packages + components:
        if (not isinstance(item, dict) or not isinstance(item.get("name"), str) or not item["name"]
                or not isinstance(item.get("version"), str) or not item["version"]
                or not isinstance(item.get("license"), str) or not item["license"]):
            raise ValueError("a third-party component is invalid")
        authors = item.get("authors", [])
        if not isinstance(authors, list) or any(not isinstance(author, str) for author in authors):
            raise ValueError(f"author metadata is invalid for {item['name']}")
        notices = item.get("notices")
        if (not isinstance(notices, list) or not notices or any(
            not isinstance(ref, dict) or ref.get("sha256") not in texts or not isinstance(ref.get("origin"), str)
            or not ref["origin"].strip() for ref in notices
        )):
            raise ValueError(f"license evidence is missing for {item['name']}")
        # Generic SPDX text alone does not supply a package-specific copyright notice.
        if not any(not ref["origin"].startswith("Generic SPDX template") for ref in notices):
            raise ValueError(f"only a generic license template is present for {item['name']}")
    for package in packages:
        name, version = package.get("name"), package.get("version")
        if not isinstance(name, str) or not NAME_PATTERN.fullmatch(name) or not isinstance(version, str) or not VERSION_PATTERN.fullmatch(version):
            raise ValueError("a third-party crate name or version is invalid")
        key = (name, version)
        entry = locked.get(key, {})
        if (key in indexed or not str(entry.get("source", "")).startswith("registry+")
                or entry.get("checksum") != package.get("crate_sha256")):
            raise ValueError(f"the locked source for {name} {version} does not match the notices")
        indexed.add(key)
        if "MPL-2.0" in package["license"]:
            mpl_packages.add(key)
    if not REQUIRED_COMPONENTS.issubset({component["name"] for component in components}):
        raise ValueError("a required native component or bundled asset notice is missing")
    additional = data.get("additional_targets", [])
    if windows:
        if WINDOWS_TARGET not in additional:
            raise ValueError("the third-party inventory has not been reviewed for Windows")
        dependencies = runtime_dependencies(root, WINDOWS_TARGET)
    elif linux_target is not None:
        if linux_target not in LINUX_TARGETS:
            raise ValueError(f"unsupported Linux release dependency target: {linux_target}")
        if linux_target not in additional:
            raise ValueError(f"the third-party inventory has not been reviewed for {linux_target}")
        dependencies = runtime_dependencies(root, linux_target)
    else:
        dependencies = runtime_dependencies(root)
        if include_intel:
            # The Intel build can pull in crates absent from the Apple Silicon graph.
            if INTEL_TARGET not in additional:
                raise ValueError("the third-party inventory has not been reviewed for Intel")
            dependencies |= runtime_dependencies(root, INTEL_TARGET)
    missing = dependencies - workspace_packages - indexed
    if missing:
        raise ValueError(f"runtime dependencies are absent from the notices: {sorted(missing)}")

    # MPL source locations refer to unmodified published crate archives verified against Cargo.lock.
    sources = data.get("mpl_sources")
    if not isinstance(sources, list):
        raise ValueError("MPL source locations are missing")
    recorded: set[tuple[str, str]] = set()
    for item in sources:
        if not isinstance(item, dict):
            raise ValueError("an MPL source location is invalid")
        name, version = item.get("name"), item.get("version")
        if not isinstance(name, str) or not isinstance(version, str):
            raise ValueError("an MPL source name or version is invalid")
        key = (name, version)
        if key not in mpl_packages or key in recorded:
            raise ValueError("an unexpected or duplicate MPL source was recorded")
        expected = f"https://static.crates.io/crates/{name}/{name}-{version}.crate"
        if item.get("url") != expected or item.get("checksum") != locked[key].get("checksum"):
            raise ValueError(f"the MPL source for {name} {version} is not the locked crate")
        recorded.add(key)
    if recorded != mpl_packages:
        raise ValueError("an MPL dependency is missing its exact source location")


# Escape all upstream data: license authors and text are external input, never HTML or script.
# TEST:tools/test-third-party-credits.py[CreditsTests.test_renders_escaped_offline_page]
def render_page(data: dict[str, Any]) -> str:
    """Render the verified attribution inventory as a self-contained HTML page.

    Args:
        data: A notice inventory already accepted by ``verify_inventory``.

    Returns:
        UTF-8-compatible HTML containing the component index and original license texts.
    """
    escape = html.escape
    parts = [
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">",
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
        "<title>Dogr Desktop third-party notices</title>",
        "<style>body{font:16px system-ui,sans-serif;max-width:76rem;margin:2rem auto;padding:0 1rem;line-height:1.5}",
        "pre{white-space:pre-wrap;overflow-wrap:anywhere;font:13px ui-monospace,monospace}",
        "details{margin:1em 0}li{overflow-wrap:anywhere}</style></head><body>",
        "<h1>Dogr Desktop third-party notices</h1>",
        "<p>This index covers the software and assets reviewed for Dogr Desktop across supported targets. "
        "It also includes platform-specific, build-time and upstream-reference notices; "
        "their presence does not mean every referenced component is shipped in Dogr. "
        "Upstream author metadata is attribution, not an independent copyright determination. "
        "Generic SPDX templates are labelled and do not replace package-specific notices.</p>",
        "<p>The objc2 project states that some bindings are derived from Apple SDKs and "
        "that the application of redistribution terms is uncertain. See the project's "
        "<a href=\"https://github.com/madsmtm/objc2/blob/7b1abfd750a2cacaea71d6a56ecfb83cb7de560b/LICENSE.md\">"
        "upstream license explanation</a>.</p>",
        "<h2>Mozilla Public License source</h2>",
        "<p>The following unmodified published crate sources correspond to the checksums in "
        "Dogr's Cargo.lock. Download the archives from crates.io; the checksums identify the exact source versions. "
        "The MPL license text is included below with its component notices.</p><ul>",
    ]
    for source in data["mpl_sources"]:
        name, version, url, checksum = (source[key] for key in ("name", "version", "url", "checksum"))
        parts.append(f'<li>{escape(name)} {escape(version)}: <a href="{escape(url, quote=True)}">source archive</a> '
                     f'(SHA-256 <code>{escape(checksum)}</code>)</li>')
    parts.append("</ul><h2>Components and license references</h2>")
    for item in data["components"] + data["packages"]:
        name, version = item["name"], item["version"]
        parts.append(f"<h3>{escape(name)} {escape(version)}</h3><p>Declared license: {escape(item['license'])}.</p>")
        authors = item.get("authors")
        if authors:
            parts.append("<p>Upstream authors: " + escape(", ".join(authors)) + ".</p>")
        if "crate_sha256" in item:
            url = f"https://crates.io/crates/{quote(name, safe='')}/{quote(version, safe='')}"
            parts.append(f'<p><a href="{url}">Published crate</a>; archive SHA-256 '
                         f"<code>{escape(item['crate_sha256'])}</code>.</p>")
        elif item.get("source"):
            source = item["source"]
            parsed = urlsplit(source)
            if parsed.scheme == "https" and parsed.hostname and not parsed.username and not parsed.password:
                parts.append(f'<p>Source: <a href="{escape(source, quote=True)}">{escape(source)}</a>.</p>')
        parts.append("<ul>")
        for ref in item["notices"]:
            parts.append(f'<li><a href="#notice-{ref["sha256"]}">{escape(ref["origin"])}</a></li>')
        parts.append("</ul>")
    parts.append("<h2>Original license and notice texts</h2>")
    for digest, lines in sorted(data["texts"].items()):
        parts.append(f'<details id="notice-{digest}"><summary>Notice SHA-256 {digest}</summary><pre>')
        parts.append(escape("".join(lines)))
        parts.append("</pre></details>")
    parts.append("</body></html>\n")
    return "\n".join(parts)
