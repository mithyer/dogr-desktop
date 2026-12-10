#!/usr/bin/env python3
"""Checks a new herdr-core release before the app's recommended version points at it.

The app is built and tested against one herdr-core version, kept in ONE place: the herdr-core entry of the table
`TESTED` in the library (`dogr-shell/src/tested.rs`, `dogr_shell::tested`); at start the app updates an older core to
that version with `hc update`.
When upstream (herdrdev/herdr-core) publishes a new release this script answers "does it change anything the app
uses?" and, when nothing needs a look, moves the version in that table (`--apply`; the file belongs to the `dogr-shell`
submodule, so the change is committed there first and the pointer here follows).

What it does, in order (each line of the final table is one check):

  release     the release list (`core/<version>/manifest.json` on releases.herdr.dev): same wire generation as the app,
              a build for every platform, every download answers
  upstream    the tags of both versions exist in a scratch clone of the upstream repository
  changelog   the changelog sections between the two versions, and the lines that mention things the app depends on
  methods     every RPC method the app's sources name still exists, with the same parameters and result (documentation
              text is ignored; `$ref`s are followed)
  events      the event table of `schema/README.md` (how an event is applied to a snapshot) is unchanged
  wire        the frame constants of `wire.rs` are unchanged
  commands    the manual pages of the `hc` commands the app runs are unchanged
  download    this computer's build is downloaded, its sha256 is checked and `hc --version` says the new version
  live        (`--live`) the live tests of `dogr-hc` run against that build in an isolated session; the owner's own
              core and apps must be the same processes before and after

A check ends as PASS, INFO (read it), REVIEW (a person has to read it and may accept it with `--accept-review`), FAIL
(do not move the pointer) or SKIP. Exit code: 0 all fine, 1 a FAIL, 2 a REVIEW that is not accepted.

Nothing is installed or stopped on this computer: the upstream clone and the downloaded build live in
`/tmp/dogr-core-check/` (AGENTS.md, rule 10: throw-away work lives in `/tmp/dogr-<name>/`), and the live tests use
their own session (`dogr_hc::scratch::IsolatedSession`). The owner's clone of herdr-core is not touched.

Usage:
  python3 tools/check-core-update.py                 # latest release against the recommended version
  python3 tools/check-core-update.py --version 0.1.24 --live --live-dir /path/to/a/checkout/that/builds
  python3 tools/check-core-update.py --apply         # also move the pointer when nothing is wrong
Tests: python3 tools/test-check-core-update.py
"""
import argparse
import difflib
import hashlib
import json
import os
import platform
import re
import subprocess
import sys
import tarfile
import urllib.request
from pathlib import Path

# The repository this script belongs to.
ROOT = Path(__file__).resolve().parent.parent
# The library's table of what it was tested with: the herdr-core entry is the version the app is built and tested against
# (and the one an older core is updated to). The oldest core the app can talk to is a separate file.
TESTED_RS = ROOT / "dogr-shell/src/tested.rs"
MINIMUM = ROOT / "crates/dogr-hc/distribution/core-version"
# Where the app's own wire generation is written (the core check; the connection itself is in the library).
HC_RS = ROOT / "crates/dogr-hc/src/compat.rs"
# The sources that name RPC methods: the app's crates and the library's herdr-core adapter (the checkout of the
# `dogr-shell` submodule; a clone without it is skipped by the `is_dir` test where this list is read).
SOURCE_DIRS = [
    ROOT / "crates/dogr-hc/src",
    ROOT / "crates/dogr-remote/src",
    ROOT / "crates/dogr-app/src",
    ROOT / "dogr-shell/src/herdr",
]
# Throw-away work (the upstream clone, the downloaded builds).
WORK = Path("/tmp/dogr-core-check")
UPSTREAM = os.environ.get("DOGR_CORE_UPSTREAM", "https://github.com/herdrdev/herdr-core.git")
RELEASES = os.environ.get("HERDR_RELEASES_URL", "https://releases.herdr.dev").rstrip("/")
# Platforms a release must have a build for.
PLATFORMS = ["macos-aarch64", "macos-x86_64", "linux-aarch64", "linux-x86_64", "windows-x86_64"]
# The `hc` command pages (headings of docs/commands.md) of the commands the app runs.
COMMANDS = ["hc connect", "hc update", "hc server stop", "hc machine add"]
# Words that make a changelog line worth reading for this app.
KEYWORDS = [
    "breaking", "removed", "renamed", "deprecated", "no longer", "generation", "schema", "protocol", "environment",
    "hc connect", "hc update", "events", "subscri", "status", "keep", "attach", "terminal.list", "machine",
]
# Keys of an OpenRPC document that only document: ignored when two versions of a method are compared.
DOC_KEYS = {"description", "summary", "title", "examples", "example", "externalDocs"}


# ---------------------------------------------------------------------------------------------------------------------
# Pure parts (tested)
# ---------------------------------------------------------------------------------------------------------------------

def parse_version(text):
    """The three numbers of a version text (`0.1.23`, `hc 0.1.23`, `v0.1.23-rc1`); a missing part counts as 0."""
    parts = re.split(r"[.-]", text.strip().removeprefix("hc ").removeprefix("v"))
    numbers = [int(p) if p.isdigit() else 0 for p in parts[:3]]
    return tuple(numbers + [0] * (3 - len(numbers)))


def read_generation(rust_text):
    """The wire generation the app speaks (`pub const GENERATION: u64 = 1;`), or None."""
    found = re.search(r"pub const GENERATION: u64 = (\d+)", rust_text)
    return int(found.group(1)) if found else None


# The herdr-core entry of the library's `TESTED` table: the `version` that follows `kind: BackendKind::Herdr`.
_HERDR_ENTRY = re.compile(r'(kind: BackendKind::Herdr,\s*version: ")([^"]+)(")')


def read_recommended(rust_text):
    """The herdr-core version the library was tested with (the entry of `TESTED`), or None."""
    found = _HERDR_ENTRY.search(rust_text)
    return found.group(2) if found else None


def with_recommended(rust_text, version):
    """The text of `tested.rs` with the herdr-core entry set to `version`; None when the entry cannot be found."""
    if not _HERDR_ENTRY.search(rust_text):
        return None
    return _HERDR_ENTRY.sub(lambda m: m.group(1) + version + m.group(3), rust_text, count=1)


def changelog_sections(text, after, upto):
    """The `## [x.y.z]` sections of a changelog with after < version <= upto, newest first, as (version, lines)."""
    sections, current = [], None
    for line in text.splitlines():
        head = re.match(r"## \[(\d+\.\d+\.\d+[^\]]*)\]", line)
        if head:
            current = (head.group(1), [])
            sections.append(current)
        elif current is not None:
            current[1].append(line)
    wanted = [s for s in sections if parse_version(after) < parse_version(s[0]) <= parse_version(upto)]
    return [(version, lines) for version, lines in wanted]


def risky_lines(sections, keywords=KEYWORDS):
    """The bullet lines of changelog sections that mention one of the keywords, as (version, line)."""
    found = []
    for version, lines in sections:
        for line in lines:
            if line.lstrip().startswith(("-", "*")) and any(k in line.lower() for k in keywords):
                found.append((version, line.strip()))
    return found


def normalize(node, schemas, trail=()):
    """An OpenRPC node without documentation keys and with every `$ref` replaced by what it points at.

    A reference that leads back to itself is replaced by `{"$cycle": name}` so the walk ends.
    """
    if isinstance(node, dict):
        ref = node.get("$ref")
        if isinstance(ref, str) and ref.startswith("#/components/schemas/"):
            name = ref.rsplit("/", 1)[1]
            if name in trail:
                return {"$cycle": name}
            return normalize(schemas.get(name, {"$missing": name}), schemas, trail + (name,))
        return {k: normalize(v, schemas, trail) for k, v in node.items() if k not in DOC_KEYS}
    if isinstance(node, list):
        return [normalize(v, schemas, trail) for v in node]
    return node


def method_forms(doc):
    """{method name: its parameters, result and errors as normalized JSON text} of an OpenRPC document."""
    schemas = doc.get("components", {}).get("schemas", {})
    forms = {}
    for method in doc.get("methods", []):
        body = {k: v for k, v in method.items() if k != "name"}
        forms[method["name"]] = json.dumps(normalize(body, schemas), sort_keys=True)
    return forms


def used_methods(sources, known):
    """The method names (`terminal.list`, ...) that appear as string literals in `sources` and are in `known`.

    `sources` is {path: text}; `known` is the set of every method name of the old and the new schema, so other dotted
    strings (a label such as `herdr.space`) are not taken for methods.
    """
    names = set()
    for text in sources.values():
        names.update(re.findall(r'"([a-z]+\.[a-z_]+)"', text))
    return sorted(names & set(known))


def compare_methods(old_doc, new_doc, used):
    """What changed between two schemas: (used and gone, used and changed, added, gone, others changed)."""
    old, new = method_forms(old_doc), method_forms(new_doc)
    gone_used = [m for m in used if m in old and m not in new]
    changed_used = [m for m in used if m in old and m in new and old[m] != new[m]]
    added = sorted(set(new) - set(old))
    gone = sorted(set(old) - set(new))
    others = sorted(m for m in set(old) & set(new) if m not in used and old[m] != new[m])
    return gone_used, changed_used, added, gone, others


def markdown_section(text, heading):
    """The part of a markdown page from `## heading` up to the next `## ` line (empty when there is none)."""
    out, inside = [], False
    for line in text.splitlines():
        if line.startswith("## "):
            inside = line[3:].strip() == heading
        if inside:
            out.append(line)
    return "\n".join(out)


def text_diff(old, new, label, limit=40):
    """A unified diff of two texts as lines, cut at `limit` lines; empty when they are equal."""
    lines = list(difflib.unified_diff(old.splitlines(), new.splitlines(), f"{label} (old)", f"{label} (new)", lineterm="", n=0))
    return lines[:limit] + ([f"... {len(lines) - limit} more lines"] if len(lines) > limit else [])


def rust_constants(text):
    """The `pub const` lines of a Rust file."""
    return [line.strip() for line in text.splitlines() if line.startswith("pub const ")]


def host_target():
    """The release platform of this computer (`macos-aarch64`, ...), or None when there is no build for it."""
    system = {"Darwin": "macos", "Linux": "linux", "Windows": "windows"}.get(platform.system())
    machine = {"arm64": "aarch64", "aarch64": "aarch64", "x86_64": "x86_64", "AMD64": "x86_64"}.get(platform.machine())
    return f"{system}-{machine}" if system and machine else None


class Result:
    """The outcome of one check: a status, a short name and the lines to show under the table."""

    def __init__(self, status, name, summary, detail=()):
        self.status, self.name, self.summary, self.detail = status, name, summary, list(detail)


def verdict(results, accept_review):
    """The exit code for a list of results: 1 when any check FAILed, 2 when a REVIEW is not accepted, else 0."""
    statuses = {r.status for r in results}
    if "FAIL" in statuses:
        return 1
    if "REVIEW" in statuses and not accept_review:
        return 2
    return 0


def compare_texts(name, summary_same, summary_changed, pairs, status_changed="REVIEW"):
    """A check that compares texts of two versions: PASS when all pairs are equal, else `status_changed` with diffs.

    `pairs` is a list of (label, old text, new text); a text that is None (file missing) counts as empty.
    """
    detail = []
    for label, old, new in pairs:
        detail += text_diff(old or "", new or "", label)
    if detail:
        return Result(status_changed, name, summary_changed, detail)
    return Result("PASS", name, summary_same)


# ---------------------------------------------------------------------------------------------------------------------
# Parts that touch the network, git, files and processes (not tested; thin)
# ---------------------------------------------------------------------------------------------------------------------

# The name sent with every request: releases.herdr.dev answers 403 (forbidden) to Python's default one.
USER_AGENT = "dogr-check-core-update"


def open_url(url, method="GET", timeout=30):
    """Opens a URL with the script's User-Agent; returns the response (use it in a `with`)."""
    request = urllib.request.Request(url, method=method, headers={"User-Agent": USER_AGENT})
    return urllib.request.urlopen(request, timeout=timeout)


def fetch(url, timeout=30):
    """The body of a URL as bytes (raises on an error status)."""
    with open_url(url, timeout=timeout) as reply:
        return reply.read()


def answers(url):
    """Whether a HEAD request to the URL gets a good status."""
    try:
        with open_url(url, method="HEAD") as reply:
            return 200 <= reply.status < 300
    except OSError:
        return False


def git(*args, cwd=None):
    """Runs git without prompts; returns (exit code, output)."""
    run = subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True, env={**os.environ, "GIT_TERMINAL_PROMPT": "0"})
    return run.returncode, run.stdout + run.stderr


class Upstream:
    """A scratch clone of the upstream repository (the owner's own clone is never used or changed)."""

    def __init__(self, directory):
        self.dir = directory

    def ensure(self):
        """Clones the repository without a checkout, or brings an earlier clone up to date; returns an error text or None."""
        if (self.dir / ".git").exists():
            code, out = git("fetch", "--tags", "--quiet", "origin", cwd=self.dir)
        else:
            self.dir.parent.mkdir(parents=True, exist_ok=True)
            code, out = git("clone", "--no-checkout", "--quiet", UPSTREAM, str(self.dir))
        return None if code == 0 else out.strip()

    def has_tag(self, version):
        """Whether the tag `v<version>` exists."""
        return git("rev-parse", "--verify", "--quiet", f"v{version}^{{commit}}", cwd=self.dir)[0] == 0

    def show(self, version, path):
        """The text of a file at a version's tag, or None when the file is not there."""
        code, out = git("show", f"v{version}:{path}", cwd=self.dir)
        return out if code == 0 else None


def check_release(target, base_generation):
    """Release list: version, generation, a build for every platform, every download answers."""
    try:
        manifest = json.loads(fetch(f"{RELEASES}/core/{target}/manifest.json"))
    except (OSError, ValueError) as error:
        return Result("FAIL", "release", f"no release list for {target}: {error}"), None
    problems, notes = [], []
    if manifest.get("version") != target:
        problems.append(f"the list says version {manifest.get('version')}, not {target}")
    if manifest.get("generation") != base_generation:
        problems.append(f"wire generation {manifest.get('generation')}, the app speaks {base_generation}")
    targets = manifest.get("targets", {})
    for name in PLATFORMS:
        entry = targets.get(name)
        if not entry:
            (problems if name == host_target() else notes).append(f"no build for {name}")
        elif not answers(entry["url"]):
            (problems if name == host_target() else notes).append(f"the download of {name} does not answer: {entry['url']}")
    if problems:
        return Result("FAIL", "release", "; ".join(problems), notes), manifest
    if notes:
        return Result("REVIEW", "release", "a platform other than this computer's is incomplete", notes), manifest
    return Result("PASS", "release", f"generation {base_generation}, builds for {len(PLATFORMS)} platforms answer"), manifest


def check_changelog(upstream, base, target):
    """Changelog sections between the versions; REVIEW when a line mentions something the app depends on."""
    text = upstream.show(target, "CHANGELOG.md")
    if text is None:
        return Result("REVIEW", "changelog", f"no CHANGELOG.md at v{target}")
    sections = changelog_sections(text, base, target)
    detail = []
    for version, lines in sections:
        detail.append(f"## {version}")
        detail += [line for line in lines if line.strip()]
    risky = risky_lines(sections)
    if risky:
        return Result("REVIEW", "changelog", f"{len(risky)} lines mention things the app depends on (read them)", detail)
    return Result("INFO", "changelog", f"{len(sections)} sections, nothing the app depends on", detail)


def check_methods(upstream, base, target):
    """The RPC methods the app names: still there and unchanged."""
    path = "schema/hc.openrpc.json"
    old_text, new_text = upstream.show(base, path), upstream.show(target, path)
    if old_text is None or new_text is None:
        return Result("FAIL", "methods", f"{path} is missing at one of the versions")
    old_doc, new_doc = json.loads(old_text), json.loads(new_text)
    known = {m["name"] for m in old_doc["methods"]} | {m["name"] for m in new_doc["methods"]}
    sources = {str(p): p.read_text(encoding="utf-8") for d in SOURCE_DIRS if d.is_dir() for p in d.rglob("*.rs")}
    used = used_methods(sources, known)
    gone_used, changed_used, added, gone, others = compare_methods(old_doc, new_doc, used)
    detail = [f"the app uses {len(used)} methods: {', '.join(used)}"]
    detail += [f"added: {m}" for m in added] + [f"gone: {m}" for m in gone] + [f"changed, not used by the app: {m}" for m in others]
    if gone_used:
        return Result("FAIL", "methods", f"gone: {', '.join(gone_used)}", detail)
    if changed_used:
        return Result("REVIEW", "methods", f"parameters or result changed: {', '.join(changed_used)}", detail)
    return Result("PASS", "methods", f"{len(used)} methods the app uses are unchanged", detail)


def check_download(manifest, target, directory):
    """Downloads this computer's build, checks its sha256 and its `--version`; returns (result, folder with `hc`)."""
    name = host_target()
    entry = (manifest or {}).get("targets", {}).get(name or "")
    if not entry:
        return Result("SKIP", "download", f"no build for this computer ({name})"), None
    if entry["url"].endswith(".zip"):
        return Result("SKIP", "download", "a zip build (Windows) is not run here"), None
    directory.mkdir(parents=True, exist_ok=True)
    archive = directory / "core.tgz"
    digest = hashlib.sha256(archive.read_bytes()).hexdigest() if archive.exists() else ""
    if digest != entry["sha256"]:
        # Streamed to a file with a time limit on each read: a stalled download ends instead of hanging.
        sha = hashlib.sha256()
        try:
            with open_url(entry["url"], timeout=60) as reply, open(archive, "wb") as out:
                for chunk in iter(lambda: reply.read(1 << 16), b""):
                    sha.update(chunk)
                    out.write(chunk)
        except OSError as error:
            return Result("FAIL", "download", f"cannot download {entry['url']}: {error}"), None
        digest = sha.hexdigest()
    if digest != entry["sha256"]:
        return Result("FAIL", "download", f"sha256 is {digest}, the release list says {entry['sha256']}"), None
    with tarfile.open(archive) as tar:
        for member in tar.getmembers():
            # Only plain files inside the folder: no absolute path, no `..`, no links out.
            if member.name.startswith("/") or ".." in Path(member.name).parts or not (member.isfile() or member.isdir()):
                return Result("FAIL", "download", f"the archive has an unsafe entry: {member.name}"), None
        tar.extractall(directory, members=tar.getmembers())
    core = next((p for p in directory.rglob("herdr-core") if p.is_file()), None)
    if core is None:
        return Result("FAIL", "download", "the archive has no herdr-core program"), None
    core.chmod(0o755)
    link = core.parent / "hc"
    if link.is_symlink() or link.exists():
        link.unlink()
    # The program is called as `hc`, the way people run it.
    link.symlink_to("herdr-core")
    said = subprocess.run([str(link), "--version"], capture_output=True, text=True).stdout.strip()
    if said != f"hc {target}":
        return Result("FAIL", "download", f"`hc --version` says {said!r}, not 'hc {target}'"), None
    return Result("PASS", "download", f"{name}: sha256 matches, {said}"), core.parent


def owner_processes():
    """{pid: command} of the running herdr-core processes (the owner's core and apps, and anything left over)."""
    out = subprocess.run(["ps", "-axo", "pid=,command="], capture_output=True, text=True).stdout
    found = {}
    for line in out.splitlines():
        pid, _, command = line.strip().partition(" ")
        if "herdr-core" in command.split(" ")[0] or "/herdr-core" in command or "Herdr.app" in command:
            found[int(pid)] = command
    return found


def check_live(live_dir, bin_dir):
    """The live tests of dogr-hc against the downloaded build, with the owner's processes watched."""
    if bin_dir is None:
        return Result("SKIP", "live", "no downloaded build to run against")
    ghostty = live_dir / "vendor/ghostty"
    if not (ghostty.is_dir() and any(ghostty.iterdir())):
        return Result("SKIP", "live", f"{ghostty} is empty: pass --live-dir with a checkout that builds (AGENTS.md, rule 10)")
    before = owner_processes()
    env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}"}
    run = subprocess.run(
        # One test at a time: the session and the scratch folder are named from the process id, so tests that run
        # side by side in one process share a session and remove each other's folders (true for 0.1.22 as well).
        ["cargo", "test", "-p", "dogr-hc", "--test", "live", "--", "--ignored", "--test-threads=1"],
        cwd=live_dir, env=env, capture_output=True, text=True,
    )
    after = owner_processes()
    tail = (run.stdout + run.stderr).strip().splitlines()[-12:]
    lost = [f"{pid}: {cmd}" for pid, cmd in before.items() if pid not in after]
    left = [f"{pid}: {cmd}" for pid, cmd in after.items() if pid not in before]
    if lost:
        return Result("FAIL", "live", "a process that was running before is gone", lost + tail)
    if run.returncode != 0:
        return Result("FAIL", "live", "the live tests failed", tail)
    if left:
        return Result("REVIEW", "live", "the tests passed but left processes behind", left + tail)
    return Result("PASS", "live", "the live tests passed; the owner's processes are the same", tail)


def print_report(base, target, results):
    """Prints the table and, below it, the details of every check that has some."""
    print(f"\nherdr-core {base} -> {target}\n")
    print("| Check | Status | Summary |\n|---|---|---|")
    for r in results:
        print(f"| {r.name} | {r.status} | {r.summary} |")
    for r in results:
        if r.detail:
            print(f"\n--- {r.name} ({r.status}) ---")
            print("\n".join(r.detail))


def main(argv=None):
    """Runs the checks; returns the exit code."""
    parser = argparse.ArgumentParser(description="Check a new herdr-core release before recommending it.")
    parser.add_argument("--version", help="the version to check (default: the latest release)")
    parser.add_argument("--from", dest="base", help="the version to compare with (default: the recommended one)")
    parser.add_argument("--live", action="store_true", help="also run the live tests of dogr-hc against the new build")
    parser.add_argument("--live-dir", type=Path, default=ROOT, help="a checkout that builds, for --live (default: this one)")
    parser.add_argument("--no-download", action="store_true", help="do not download the build (also skips --live)")
    parser.add_argument("--apply", action="store_true", help="move the pointer when no check failed")
    parser.add_argument("--accept-review", action="store_true", help="say that the REVIEW lines were read and are fine")
    args = parser.parse_args(argv)

    recommended = read_recommended(TESTED_RS.read_text(encoding="utf-8")) if TESTED_RS.is_file() else None
    base = args.base or recommended
    if not base:
        print(f"cannot read the herdr-core entry of {TESTED_RS.relative_to(ROOT)} (is the dogr-shell submodule checked out?)",
              file=sys.stderr)
        return 1
    target = args.version
    if not target:
        try:
            target = json.loads(fetch(f"{RELEASES}/core/latest.json"))["version"]
        except (OSError, ValueError, KeyError) as error:
            print(f"cannot read the latest release: {error}", file=sys.stderr)
            return 1
    if parse_version(target) <= parse_version(base):
        print(f"{target} is not newer than {base}: nothing to check (use --from to compare with an older one).")
        return 0

    results = []
    generation = read_generation(HC_RS.read_text(encoding="utf-8"))
    release, manifest = check_release(target, generation)
    results.append(release)

    upstream = Upstream(WORK / "repo")
    error = upstream.ensure()
    missing = [v for v in (base, target) if error is None and not upstream.has_tag(v)]
    if error or missing:
        results.append(Result("FAIL", "upstream", error or f"no tag for {', '.join(missing)}"))
    else:
        results.append(Result("PASS", "upstream", f"tags v{base} and v{target} found"))
        results.append(check_changelog(upstream, base, target))
        results.append(check_methods(upstream, base, target))
        results.append(compare_texts(
            "events", "the event table is unchanged",
            "the event table changed: check `EventLines` in dogr-shell/src/herdr/events.rs still applies every event as the table says",
            [("schema/README.md", upstream.show(base, "schema/README.md"), upstream.show(target, "schema/README.md"))],
        ))
        results.append(compare_texts(
            "wire", "the frame constants are unchanged", "the frame constants changed",
            [("wire.rs constants", "\n".join(rust_constants(upstream.show(base, "crates/herdr-core/src/wire.rs") or "")),
              "\n".join(rust_constants(upstream.show(target, "crates/herdr-core/src/wire.rs") or "")))],
        ))
        old_manual, new_manual = upstream.show(base, "docs/commands.md") or "", upstream.show(target, "docs/commands.md") or ""
        results.append(compare_texts(
            "commands", "the pages of the commands the app runs are unchanged", "a command page changed",
            [(h, markdown_section(old_manual, h), markdown_section(new_manual, h)) for h in COMMANDS],
        ))

    bin_dir = None
    if args.no_download:
        results.append(Result("SKIP", "download", "--no-download"))
    else:
        download, bin_dir = check_download(manifest, target, WORK / "bin" / target)
        results.append(download)
    if args.live:
        results.append(check_live(args.live_dir, bin_dir))

    print_report(base, target, results)
    code = verdict(results, args.accept_review)
    if code == 0 and args.apply:
        changed = with_recommended(TESTED_RS.read_text(encoding="utf-8"), target) if recommended else None
        if changed is None:
            print(f"cannot move the herdr-core entry of {TESTED_RS.relative_to(ROOT)}: it was not found", file=sys.stderr)
            return 1
        TESTED_RS.write_text(changed, encoding="utf-8")
        print(f"\nThe recommended version is now {target} ({TESTED_RS.relative_to(ROOT)}, in the dogr-shell submodule). Still to do:")
        print("  - dogr-shell: commit it there (`chore(shell): test with herdr-core " + target + "`) after its own live check, and update "
              "the places there that name the old version (README.md, docs/design.md, the CLI's examples and tests)")
        print("  - here: docs/design.md (the herdr-core version row and a section for this release, rule 11), "
              "`cargo test -p dogr-hc`, then commit the new pointer: `chore(repo): update dogr-shell`")
    elif code == 0:
        print("\nNothing blocks the move. Run again with --apply to point the app at it.")
    elif code == 2:
        print("\nRead the REVIEW lines; when they are fine, run again with --accept-review (and --apply).")
    else:
        print("\nA check failed: the recommended version stays as it is.")
    return code


if __name__ == "__main__":
    sys.exit(main())
