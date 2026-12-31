#!/usr/bin/env python3
"""Make a Dogr Desktop release for macOS in one command: build, package, zip, install into /Applications, verify.

This is the entry point for "make a release" ("rl"). Run it from anywhere; it finds its own repository.

    tools/release-macos.py                 queue the script worktree's latest commit, then return at once
    tools/release-macos.py --commit COMMIT release a chosen commit from that worktree's history
    tools/release-macos.py --check         only the checks (clean tree, external builder), nothing is built
    tools/release-macos.py --running       is a release running, which stage, the end of its log
    tools/release-macos.py --wait          block until the running release ends (exit 0 = made, 1 = failed)
    tools/release-macos.py --stop          end the running release and everything it started
    tools/release-macos.py --foreground    run the release in this terminal under the same lock (the worker's mode)
    option: --no-install (do not touch /Applications); uncommitted changes cannot be released.

What it does, in order (each stage is a line in the log and the failing one is named in the notification):
    checks   macOS, external builder available, the script's worktree clean, and a full commit captured
    build    queue a release build of that commit in the external worktree and wait for it
    package  verify and snapshot the queue's signed app while holding the shared build lock
    zip      out/release/Dogr-<version>-<commit>-<cpu>.zip  (to hand the app to someone else)
    install  /Applications/Dogr.app is replaced by the new bundle (the fixed place)
    verify   the installed bundle has the right version and commit, the signature holds, the program holds the label

Where things are: the log of a run is out/release/release-<time>-<commit>.log (out/release/latest.log points at the
newest), the result of the newest run is out/release/last.json, the zips are in out/release/. The folder out/ is
git-ignored. macOS notifications say when it starts, when it fails and when the app is ready.
A Dogr that is running keeps running its old copy; quit it and open it again to use the new one.
"""
import argparse
import contextlib
import fcntl
import json
import os
import platform
import plistlib
import shutil
import signal
import subprocess
import uuid
import sys
import time
from datetime import datetime
from pathlib import Path

from dogr_config import CONFIG_ENV, ConfigError, load_external_config

# The repository this script belongs to (dogr-desktop).
REPO = Path(__file__).resolve().parent.parent
# Everything the script writes outside `target/` lives here (git-ignored).
OUT = REPO / "out" / "release"
# Held (flock) by the worker for as long as a release runs: the one way to tell "running" without a pid race.
LOCK = OUT / "release.lock"
# What the worker is doing now: {"pid", "stage", "log", "started"}.
STATE = OUT / "state.json"
# The result of the newest finished run.
LAST = OUT / "last.json"
# Populated from the shared machine config before launching or running a release.
EXTERNAL = None
BUILDER = None
BUILD_LOCK = None
# The fixed place the app is installed to.
INSTALLED = Path("/Applications/Dogr.app")
# How many logs and zips are kept (the newest).
KEEP_LOGS = 20
KEEP_ZIPS = 5
# The stages in the order they run.
STAGES = ["checks", "build", "package", "zip", "install", "verify"]
# The local tools needed by release verification and the external queue.
TOOLS = ["git", "cargo", "codesign", "plutil", "ditto", "sips", "iconutil"]


class Failure(Exception):
    """A stage could not finish; the message is what the person reads in the notification and the log."""


class Stopped(Exception):
    """The release was ended by `--stop` (SIGTERM)."""


# TEST:tools/test-dogr-config.py[ConfigTests.test_shared_file_is_found_from_linked_worktree]
def configure_external() -> None:
    """Load the common per-machine build location before any release work.

    Returns:
        None after configuring the external builder and its shared lock.

    Raises:
        ConfigError: The local configuration is missing or invalid.
    """
    global EXTERNAL, BUILDER, BUILD_LOCK
    config = load_external_config(REPO)
    EXTERNAL = config.root
    BUILDER = EXTERNAL / "build.sh"
    BUILD_LOCK = EXTERNAL / ".build.lock"
    # The queue and its detached worker must read the same file as this release.
    os.environ[CONFIG_ENV] = str(config.config_path)


# TEST:tools/test-release-macos.py[QueueReleaseTests.test_unconfigured_external_is_refused]
def configured_external() -> tuple[Path, Path, Path]:
    """Return the configured build root, launcher and shared lock.

    Returns:
        The external root, builder path and lock directory, in that order.

    Raises:
        Failure: The machine configuration has not been loaded yet.
    """
    if EXTERNAL is None or BUILDER is None or BUILD_LOCK is None:
        raise Failure("the external build location has not been configured")
    return EXTERNAL, BUILDER, BUILD_LOCK


def read_version(cargo_toml: str) -> str:
    """Reads the version of the app crate from the text of its `Cargo.toml`.

    Args:
        cargo_toml: the text of `crates/dogr-app/Cargo.toml`.

    Returns:
        The first `version = "x.y.z"` value.

    Raises:
        Failure: when there is no version of the shape `major.minor.patch`.
    """
    for line in cargo_toml.splitlines():
        line = line.strip()
        if line.startswith("version") and "=" in line:
            value = line.split("=", 1)[1].strip().strip('"')
            parts = value.split(".")
            if len(parts) == 3 and all(p.isdigit() for p in parts):
                return value
    raise Failure("no version of the shape major.minor.patch in crates/dogr-app/Cargo.toml")


def short_version(version: str) -> str:
    """The version as people read it: `0.1.0` is `0.1`, `0.1.3` stays.

    Args:
        version: a Cargo version.
    """
    return version[:-2] if version.endswith(".0") and version.count(".") == 2 else version


# TEST:tools/test-release-macos.py[QueueReleaseTests.test_preview_build_is_forwarded_and_verified]
def parse_preview_build(raw) -> int | None:
    """Validates an optional positive preview build number (`1`, `2`, ...).

    Args:
        raw: None, empty string, positive integer, or canonical positive integer string.

    Returns:
        Positive integer preview build number, or None when unset.

    Raises:
        Failure: when `raw` is not a positive integer.
    """
    if raw is None or raw == "":
        return None
    if isinstance(raw, bool):
        raise Failure(f"--preview-build must be a positive integer, got {raw!r}")
    if isinstance(raw, int):
        if raw >= 1:
            return raw
        raise Failure(f"--preview-build must be a positive integer, got {raw}")
    text = str(raw).strip()
    if text and not text.startswith("0") and text.isdigit():
        return int(text)
    raise Failure(f"--preview-build must be a positive integer, got {raw!r}")


# TEST:tools/test-release-macos.py[QueueReleaseTests.test_preview_build_is_forwarded_and_verified]
def display_version(version: str, preview_build: int | None = None) -> str:
    """The human-readable version shown in notifications, logs, and zip names.

    Args:
        version: the Cargo version (for example `0.5.1`).
        preview_build: optional preview build number (`1`, `2`, ...).

    Returns:
        `<version>-preview.<N>` for a preview build, else `short_version(version)`.
    """
    if preview_build is not None:
        return f"{version}-preview.{preview_build}"
    return short_version(version)


def commit_label(head: str, dirty: bool) -> str:
    """The label `crates/dogr-app/build.rs` writes: six characters of the commit, `+` when the tree is not clean.

    Args:
        head: the output of `git rev-parse --short=6 HEAD`.
        dirty: whether `git status --porcelain` printed anything.
    """
    head = head.strip()
    return head + "+" if dirty else head


def zip_name(version: str, commit: str, cpu: str, preview_build: int | None = None) -> str:
    """The file name of the zip.

    Args:
        version: the Cargo version.
        commit: the commit label (a `+` is kept: it says the build was not clean).
        cpu: the machine name, for example `arm64`.
        preview_build: optional preview build number (`1`, `2`, ...).
    """
    return f"Dogr-{display_version(version, preview_build)}-{commit}-{cpu}.zip"


def log_name(now: datetime, commit: str) -> str:
    """The file name of a run's log.

    Args:
        now: the start time.
        commit: the commit label.
    """
    return f"release-{now.strftime('%Y%m%d-%H%M%S')}-{commit}.log"


def stale(names, keep: int):
    """The files to delete so only the newest `keep` remain (the names sort by time).

    Args:
        names: file names that contain their time, so that a plain sort is oldest first.
        keep: how many to keep.

    Returns:
        The names to delete, oldest first.
    """
    ordered = sorted(names)
    return ordered[: max(0, len(ordered) - keep)]


def notification_argv(title: str, message: str, sound: str = "") -> list:
    """The `osascript` command that shows a macOS notification.

    Args:
        title: the notification title.
        message: the text.
        sound: the name of a system sound, or empty for none.

    Returns:
        The argument list; quotes and backslashes in the texts are escaped so they cannot end the AppleScript string.
    """

    def esc(text: str) -> str:
        return text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", " ")

    script = f'display notification "{esc(message)}" with title "{esc(title)}"'
    if sound:
        script += f' sound name "{esc(sound)}"'
    return ["osascript", "-e", script]


def binary_has_label(path: Path, label: str) -> bool:
    """Whether the program file holds the commit label as text (`build.rs` compiles it in).

    Args:
        path: the program inside the bundle.
        label: the commit label.
    """
    needle = label.encode()
    carry = b""
    with open(path, "rb") as handle:
        # Read in pieces so the 100 MB program is never held at once; the carry joins a label split by a boundary.
        while chunk := handle.read(1 << 22):
            if needle in carry + chunk:
                return True
            carry = chunk[-len(needle):]
    return False


def stamp() -> str:
    """The time for a log line."""
    return time.strftime("%H:%M:%S")


def log(text: str) -> None:
    """One line of the log: written at once, so a reader of the file sees it as it happens."""
    print(f"[{stamp()}] {text}", flush=True)


def notify(title: str, message: str, sound: str = "") -> None:
    """Shows a notification and never fails the release because of it."""
    try:
        subprocess.run(notification_argv(title, message, sound), check=False, capture_output=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        pass


def run(argv: list, cwd: Path = REPO) -> None:
    """Runs a command whose output goes straight into the log (it inherits the worker's output).

    Args:
        argv: the command.
        cwd: the folder to run in.

    Raises:
        Failure: when the command ends with an error.
    """
    log("$ " + " ".join(str(a) for a in argv))
    result = subprocess.run([str(a) for a in argv], cwd=cwd, check=False)
    if result.returncode != 0:
        raise Failure(f"{Path(str(argv[0])).name} ended with status {result.returncode}")


def capture(argv: list, cwd: Path | None = None) -> str:
    """Runs a short command and returns its output.

    Args:
        argv: the command.
        cwd: the folder to run in, or the script's repository when omitted.

    Returns:
        The command's standard output.

    Raises:
        Failure: when the command ends with an error.
    """
    result = subprocess.run([str(a) for a in argv], cwd=cwd or REPO, check=False, capture_output=True, text=True)
    if result.returncode != 0:
        raise Failure(f"{argv[0]} ended with status {result.returncode}: {result.stderr.strip()}")
    return result.stdout


def write_json(path: Path, data: dict) -> None:
    """Writes a small state file in one step, so a reader never sees half of it.

    Args:
        path: the file.
        data: the content.
    """
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    temp.replace(path)


def read_json(path: Path) -> dict:
    """Reads a state file; an empty dict when it is missing or damaged.

    Args:
        path: the file.
    """
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def lock_is_held() -> bool:
    """Whether a release is running (its worker holds the lock)."""
    OUT.mkdir(parents=True, exist_ok=True)
    with open(LOCK, "a+") as handle:
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            return True
        fcntl.flock(handle, fcntl.LOCK_UN)
        return False


def current_commit() -> tuple:
    """The commit label of the working tree and whether it is dirty.

    Returns:
        `(label, dirty)`.
    """
    head = capture(["git", "rev-parse", "--short=6", "HEAD"]).strip()
    dirty = bool(capture(["git", "--no-optional-locks", "status", "--porcelain"]).strip())
    return commit_label(head, dirty), dirty


# TEST:tools/test-release-macos.py[QueueReleaseTests.test_dirty_release_is_refused]
def stage_checks(allow_dirty: bool) -> str:
    """Stage 1: refuse an unavailable external builder or uncommitted source.

    Args:
        allow_dirty: Legacy option, explicitly rejected because the queue builds committed code only.

    Returns:
        The current checkout's short commit label.

    Raises:
        Failure: The environment is unsuitable or the source is not clean.
    """
    if allow_dirty:
        raise Failure("--allow-dirty is no longer supported; commit changes before releasing")
    if platform.system() != "Darwin":
        raise Failure("this release is for macOS and runs on macOS only")
    missing = [t for t in TOOLS if shutil.which(t) is None]
    if missing:
        raise Failure("missing programs: " + ", ".join(missing))
    _, builder, _ = configured_external()
    if not builder.is_file() or builder.is_symlink():
        raise Failure(f"external build launcher is missing: {builder}")
    capture([builder, "--check"])
    label, dirty = current_commit()
    if dirty:
        raise Failure("the working tree has uncommitted changes; commit them first")
    log(f"current checkout {label}")
    return label


# TEST:tools/test-release-macos.py[QueueReleaseTests.test_selects_and_pins_requested_commit]
def release_selection(requested: str, saved_branch: str = "", saved_head: str = "") -> tuple[str, str, str, str]:
    """Snapshot the script worktree's branch and an optional commit from its history.

    Args:
        requested: Optional hexadecimal commit prefix; empty selects the captured HEAD.
        saved_branch: Branch captured by the launcher, or empty to inspect the worktree now.
        saved_head: Full HEAD captured by the launcher, or empty to inspect the worktree now.

    Returns:
        `(branch, head, commit, label)` with full immutable hashes and the bundle's short label.

    Raises:
        Failure: The commit is invalid or is not in the captured branch history.
    """
    if bool(saved_branch) != bool(saved_head):
        raise Failure("the captured branch and HEAD must be supplied together")
    if saved_head and (len(saved_head) not in (40, 64)
                       or any(char not in "0123456789abcdefABCDEF" for char in saved_head)):
        raise Failure("the captured HEAD must be a full hexadecimal commit")
    head = capture(["git", "rev-parse", "--verify", "--end-of-options", (saved_head or "HEAD") + "^{commit}"]).strip()
    if saved_branch:
        branch = saved_branch
    else:
        branch_result = subprocess.run(["git", "symbolic-ref", "--quiet", "--short", "HEAD"], cwd=REPO,
                                       capture_output=True, text=True, check=False)
        branch = branch_result.stdout.strip() if branch_result.returncode == 0 else head
    if requested and (len(requested) < 6 or any(char not in "0123456789abcdefABCDEF" for char in requested)):
        raise Failure("--commit must be a hexadecimal commit identifier")
    commit = capture(["git", "rev-parse", "--verify", "--end-of-options", (requested or head) + "^{commit}"]).strip()
    # A release represents the script worktree's branch, not an unrelated branch with a similar name.
    ancestor = subprocess.run(["git", "merge-base", "--is-ancestor", commit, head], cwd=REPO,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    if ancestor.returncode:
        raise Failure(f"commit {commit} is not in the current branch's history")
    label = capture(["git", "rev-parse", "--short=6", commit]).strip()
    return branch, head, commit, label


# TEST:tools/test-release-macos.py[QueueReleaseTests.test_queue_receives_exact_commit_and_profile,QueueReleaseTests.test_preview_build_is_forwarded_and_verified]
def stage_build(branch: str, commit: str, pin_output: bool, preview_build: int | None = None) -> Path:
    """Stage 2: queue the exact release commit and wait for its completed bundle.

    Args:
        branch: Script worktree's branch, used to group the result.
        commit: Full immutable commit captured before starting the detached worker.
        pin_output: Whether the user explicitly requested a commit-specific output path.
        preview_build: Optional positive preview build number embedded via DOGR_PREVIEW_BUILD.

    Returns:
        Stable external path of the successfully built app.

    Raises:
        Failure: Submission, the queued build, or result verification failed.
    """
    _, builder, _ = configured_external()
    # The commit was checked against the captured branch at launch, not its possibly newer tip.
    command = [builder, "--release", "--json", "--snapshot", commit, branch]
    if pin_output:
        command.append("--pin-output")
    if preview_build is not None:
        command.extend(["--preview-build", str(preview_build)])
    # Do not leave an untracked queued release if --stop arrives while its job ID is being recorded.
    mask = signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGTERM})
    job_id = None
    try:
        submitted = json.loads(capture(command))
        job_id = submitted.get("id")
        if (not isinstance(job_id, str) or submitted.get("commit") != commit
                or submitted.get("profile") != "release" or not isinstance(submitted.get("log"), str)
                or submitted.get("preview_build") != preview_build):
            raise Failure("external queue returned invalid job details, commit, preview build or profile")
        state = read_json(STATE)
        state.update({"queue_job_id": job_id, "queue_log": submitted["log"]})
        write_json(STATE, state)
        log(f"external job {job_id}; log {submitted['log']}")
    except BaseException:
        if isinstance(job_id, str):
            subprocess.run([str(builder), "--cancel", job_id], capture_output=True, text=True, check=False)
        raise
    finally:
        signal.pthread_sigmask(signal.SIG_SETMASK, mask)
    completed = subprocess.run([str(builder), "--wait", job_id, "--json"], cwd=REPO,
                               capture_output=True, text=True, check=False)
    if completed.returncode:
        raise Failure(f"external build {job_id} failed: {completed.stdout.strip()} {completed.stderr.strip()}")
    result = json.loads(completed.stdout)
    if (result.get("id") != job_id or result.get("commit") != commit or result.get("profile") != "release"
            or result.get("preview_build") != preview_build or result.get("state") != "succeeded"):
        raise Failure("external queue returned an unexpected completed job")
    return Path(result["app"])


# TEST:tools/test-release-macos.py[QueueReleaseTests.test_snapshot_holds_build_lock]
@contextlib.contextmanager
def stage_package(bundle: Path, version: str, commit: str, full_commit: str, preview_build: int | None = None):
    """Stage 3: copy a verified queue bundle under the shared lock for the remaining release steps.

    Args:
        bundle: Stable queue output, which a later job could otherwise replace.
        version: Expected app version.
        commit: Expected short commit label.
        full_commit: Complete immutable commit expected in the bundle.
        preview_build: Expected preview build number, or None for non-preview builds.

    Yields:
        An external temporary app path safe from later queue overwrites.

    Raises:
        Failure: The bundle does not match or cannot be copied safely.
    """
    external, builder, build_lock = configured_external()
    while True:
        # Recheck the configured mount while waiting; never create a lock on an accidental fallback disk.
        capture([builder, "--check"])
        try:
            build_lock.mkdir()
            break
        except FileExistsError:
            time.sleep(1)
    temp_root = external / ".release-staging" / f"release-{uuid.uuid4().hex}"
    temp_app = temp_root / "Dogr.app"
    try:
        (build_lock / "pid").write_text(f"{os.getpid()}\n", encoding="utf-8")
        (build_lock / "job").write_text("release-snapshot\n", encoding="utf-8")
        if temp_root.parent.is_symlink() or bundle.is_symlink():
            raise Failure("refusing a symlinked release staging or bundle path")
        temp_root.mkdir(parents=True)
        stage_verify(bundle, version, commit, full_commit, preview_build=preview_build)
        run(["ditto", bundle, temp_app])
        stage_verify(temp_app, version, commit, full_commit, preview_build=preview_build)
    except BaseException:
        if temp_root.exists():
            shutil.rmtree(temp_root)
        raise
    finally:
        (build_lock / "pid").unlink(missing_ok=True)
        (build_lock / "job").unlink(missing_ok=True)
        build_lock.rmdir()
    try:
        yield temp_app
    finally:
        shutil.rmtree(temp_root)


def stage_zip(version: str, commit: str, bundle: Path, preview_build: int | None = None) -> Path:
    """Stage 4: the zip next to the log, and the old zips pruned.

    Args:
        version: the Cargo version.
        commit: the commit label.
        bundle: the verified, private snapshot of the queued app.
        preview_build: optional preview build number (`1`, `2`, ...).

    Returns:
        The zip's path.
    """
    target = OUT / zip_name(version, commit, platform.machine(), preview_build=preview_build)
    target.unlink(missing_ok=True)
    # `ditto` keeps the signature, the links and the extended attributes that a plain zip loses.
    run(["ditto", "-c", "-k", "--keepParent", bundle, target])
    for name in stale([p.name for p in OUT.glob("Dogr-*.zip")], KEEP_ZIPS):
        (OUT / name).unlink(missing_ok=True)
    return target


# TEST:tools/test-release-macos.py[QueueReleaseTests.test_install_restores_previous_app_on_failure]
def stage_install(bundle: Path, version: str, commit: str, full_commit: str,
                  preview_build: int | None = None) -> bool:
    """Stage 5: safely replace /Applications/Dogr.app with a verified queued release.

    Args:
        bundle: The private snapshot of the queued release.
        version: Expected app version.
        commit: Expected short commit label.
        full_commit: Complete immutable commit expected in the bundle.
        preview_build: Expected preview build number, or None for non-preview builds.

    Returns:
        Whether a Dogr was running during the replacement.

    Raises:
        Failure: The copy cannot be verified or the installed app cannot be replaced.
    """
    running = (
        subprocess.run(["pgrep", "-f", str(INSTALLED / "Contents/MacOS/dogr-app")], capture_output=True).returncode == 0
    )
    if running:
        log("Dogr is running now: the new copy is used after it is quit and opened again")
    suffix = uuid.uuid4().hex
    staged = INSTALLED.parent / f".Dogr.app.new-{suffix}"
    backup = INSTALLED.parent / f".Dogr.app.previous-{suffix}"
    if INSTALLED.is_symlink() or staged.exists() or backup.exists():
        raise Failure("refusing a symlinked app or an existing temporary installation path")
    try:
        run(["ditto", bundle, staged])
        if preview_build is None:
            stage_verify(staged, version, commit, full_commit)
        else:
            stage_verify(staged, version, commit, full_commit, preview_build=preview_build)
        had_old = INSTALLED.exists()
        if had_old:
            INSTALLED.rename(backup)
        try:
            staged.rename(INSTALLED)
            if preview_build is None:
                stage_verify(INSTALLED, version, commit, full_commit)
            else:
                stage_verify(INSTALLED, version, commit, full_commit, preview_build=preview_build)
        except BaseException:
            # If replacement or verification fails, put the previous app back before reporting failure.
            if INSTALLED.exists():
                INSTALLED.rename(staged)
            if had_old:
                backup.rename(INSTALLED)
            raise
        if had_old:
            shutil.rmtree(backup)
    except OSError as error:
        raise Failure(f"cannot safely replace {INSTALLED}: {error}") from error
    finally:
        if staged.exists():
            shutil.rmtree(staged)
    return running


def stage_verify(app: Path, version: str, commit: str, full_commit: str,
                 preview_build: int | None = None) -> None:
    """Stage 6: look at the finished bundle instead of trusting the steps.

    Args:
        app: the bundle to look at (the installed one, or the built one with `--no-install`).
        version: the Cargo version the bundle must carry.
        commit: the short commit label the bundle must carry.
        full_commit: the complete immutable commit the bundle must carry.
        preview_build: expected preview build number, or None when built without one.

    Raises:
        Failure: when something differs.
    """
    info = plistlib.loads((app / "Contents" / "Info.plist").read_bytes())
    if info.get("CFBundleVersion") != version:
        raise Failure(f"the bundle says version {info.get('CFBundleVersion')}, expected {version}")
    if info.get("DogrGitCommit") != commit:
        raise Failure(f"the bundle says commit {info.get('DogrGitCommit')}, expected {commit}")
    if info.get("DogrGitCommitFull") != full_commit:
        raise Failure(f"the bundle says full commit {info.get('DogrGitCommitFull')}, expected {full_commit}")
    if info.get("DogrBuildProfile") != "release":
        raise Failure(f"the bundle says profile {info.get('DogrBuildProfile')}, expected release")
    expected_preview = str(preview_build) if preview_build is not None else None
    if info.get("DogrPreviewBuild") != expected_preview:
        raise Failure(f"the bundle says preview build {info.get('DogrPreviewBuild')}, expected {expected_preview}")
    run(["codesign", "--verify", "--deep", "--strict", app])
    if not binary_has_label(app / "Contents" / "MacOS" / "dogr-app", commit):
        raise Failure(f"the program does not hold the label {commit} (stale build?)")
    log(f"verified {app}: Dogr {display_version(version, preview_build)} ({commit})")


def set_stage(stage: str, log_path: str) -> None:
    """Records the stage in the state file and the log.

    Args:
        stage: the stage that begins.
        log_path: the log's path, for `--running`.
    """
    log(f"== {stage}")
    state = read_json(STATE)
    state.update({"pid": os.getpid(), "stage": stage, "log": log_path})
    write_json(STATE, state)


def worker(args) -> int:
    """The release itself, under the lock; everything it prints is the log.

    Args:
        args: the parsed command line.

    Returns:
        The exit status: 0 made, 1 failed, 3 another release holds the lock.
    """
    OUT.mkdir(parents=True, exist_ok=True)
    handle = open(LOCK, "a+")
    try:
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        log("another release is running")
        return 3
    started = datetime.now()
    log_path = args.log_path or "(terminal)"
    write_json(STATE, {"pid": os.getpid(), "stage": "starting", "log": log_path, "started": started.isoformat()})

    def on_term(_signum, _frame):
        """Unwind the worker so its own queued build can be cancelled."""
        raise Stopped()

    previous_handler = signal.signal(signal.SIGTERM, on_term)
    stage = "checks"
    result = {"ok": False, "log": log_path, "started": started.isoformat()}
    try:
        set_stage(stage, log_path)
        stage_checks(args.allow_dirty)
        preview_build = parse_preview_build(getattr(args, "preview_build", None))
        # Keep the launcher's snapshot even if the source branch advances while the worker starts.
        branch, head, full_commit, commit = release_selection(args.commit, args.expected_branch, args.expected_head)
        version = read_version(capture(["git", "show", f"{full_commit}:crates/dogr-app/Cargo.toml"]))
        shown = display_version(version, preview_build)
        result.update({"version": version, "display_version": shown, "commit": commit,
                       "full_commit": full_commit, "branch": branch})
        if preview_build is not None:
            result["preview_build"] = preview_build
        notify("Dogr release", f"Started: Dogr {shown} ({commit})")
        stage = "build"
        set_stage(stage, log_path)
        # The launcher always passes a snapshot; only an explicit user pin changes the output path.
        pinned = args.pin_output if args.expected_head else bool(args.commit)
        bundle = stage_build(branch, full_commit, pinned, preview_build=preview_build)
        stage = "package"
        set_stage(stage, log_path)
        with stage_package(bundle, version, commit, full_commit, preview_build=preview_build) as snapshot:
            stage = "zip"
            set_stage(stage, log_path)
            zipped = stage_zip(version, commit, snapshot, preview_build=preview_build)
            result["zip"] = str(zipped)
            running = False
            if not args.no_install:
                stage = "install"
                set_stage(stage, log_path)
                running = stage_install(snapshot, version, commit, full_commit, preview_build=preview_build)
            stage = "verify"
            set_stage(stage, log_path)
            app = bundle if args.no_install else INSTALLED
            stage_verify(snapshot if args.no_install else app, version, commit, full_commit,
                         preview_build=preview_build)
        result.update({"ok": True, "app": str(app)})
        where = str(app) if not args.no_install else f"{app} (not installed)"
        extra = " Quit and reopen Dogr to use it." if running else ""
        notify("Dogr release ready", f"Dogr {shown} ({commit}) is at {where}.{extra}", "Glass")
        log(f"done: {where}; zip {zipped}")
        return 0
    except Stopped:
        job_id = read_json(STATE).get("queue_job_id")
        if isinstance(job_id, str):
            # Only this release's job is cancelled; unrelated queued builds continue.
            cancelled = subprocess.run([str(BUILDER), "--cancel", job_id], capture_output=True, text=True, check=False)
            log(f"external job cancellation: {cancelled.stdout.strip()} {cancelled.stderr.strip()}")
        result.update({"stage": stage, "error": "stopped"})
        log(f"stopped during {stage}")
        notify("Dogr release stopped", f"Stopped during {stage}.")
        return 1
    except Failure as failure:
        result.update({"stage": stage, "error": str(failure)})
        log(f"FAILED in {stage}: {failure}")
        notify("Dogr release failed", f"{stage}: {failure}", "Basso")
        return 1
    except Exception as error:  # noqa: BLE001 - any surprise must still end in a note and a log line
        result.update({"stage": stage, "error": repr(error)})
        log(f"FAILED in {stage}: {error!r}")
        notify("Dogr release failed", f"{stage}: {error}", "Basso")
        return 1
    finally:
        result["finished"] = datetime.now().isoformat()
        write_json(LAST, result)
        state = read_json(STATE)
        state["stage"] = "finished" if result["ok"] else "failed"
        write_json(STATE, state)
        fcntl.flock(handle, fcntl.LOCK_UN)
        handle.close()
        signal.signal(signal.SIGTERM, previous_handler)


def launch(args) -> int:
    """Checks, then starts the worker detached and returns at once.

    Args:
        args: the parsed command line.

    Returns:
        0 when the worker started, 1 when the checks refuse, 3 when a release is already running.
    """
    OUT.mkdir(parents=True, exist_ok=True)
    if lock_is_held():
        print("a release is already running: see --running", file=sys.stderr)
        return 3
    try:
        stage_checks(args.allow_dirty)
        preview_build = parse_preview_build(args.preview_build)
        branch, head, commit, label = release_selection(args.commit)
    except Failure as failure:
        print(f"release refused: {failure}", file=sys.stderr)
        return 1
    if args.check:
        print(f"checks passed (commit {label})")
        return 0
    now = datetime.now()
    log_path = OUT / log_name(now, label)
    for name in stale([p.name for p in OUT.glob("release-*.log")], KEEP_LOGS - 1):
        (OUT / name).unlink(missing_ok=True)
    command = [sys.executable, str(Path(__file__).resolve()), "--foreground", "--log-path", str(log_path),
               "--commit", commit, "--expected-head", head, "--expected-branch", branch]
    command += ["--no-install"] if args.no_install else []
    command += ["--pin-output"] if args.commit else []
    command += ["--preview-build", str(preview_build)] if preview_build is not None else []
    with open(log_path, "ab") as sink:
        # A new session, so closing the terminal does not end the release and --stop can end the whole group.
        subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=sink, stderr=subprocess.STDOUT, start_new_session=True)
    latest = OUT / "latest.log"
    latest.unlink(missing_ok=True)
    latest.symlink_to(log_path.name)
    suffix = f", preview.{preview_build}" if preview_build is not None else ""
    print(f"release started (commit {label}{suffix}); log: {log_path}")
    print("macOS notifications say when it fails and when the app is ready; see also --running, --wait, --stop")
    return 0


def running(_args) -> int:
    """Prints whether a release runs, its stage and the end of its log.

    Returns:
        0 when one is running, 1 when none is.
    """
    if not lock_is_held():
        last = read_json(LAST)
        print("no release is running" + (f"; the last one {'was made' if last.get('ok') else 'failed'}: {LAST}" if last else ""))
        return 1
    state = read_json(STATE)
    print(f"running: stage {state.get('stage')}, pid {state.get('pid')}, log {state.get('log')}")
    path = Path(state.get("log", ""))
    if path.is_file():
        print("".join(path.read_text(encoding="utf-8", errors="replace").splitlines(keepends=True)[-5:]), end="")
    return 0


def wait(_args) -> int:
    """Blocks until the running release ends.

    Returns:
        0 when the last release was made, 1 when it failed.
    """
    while lock_is_held():
        time.sleep(2)
    last = read_json(LAST)
    print(json.dumps(last, indent=2))
    return 0 if last.get("ok") else 1


# TEST:tools/test-release-macos.py[QueueReleaseTests.test_stop_signals_only_the_release_worker]
def stop(_args) -> int:
    """Ask only the release worker to stop and cancel its own queued build.

    Args:
        _args: Parsed command-line arguments, unused by this command.

    Returns:
        0 when the worker was signalled, or 1 when none was running.
    """
    if not lock_is_held():
        print("no release is running")
        return 1
    pid = read_json(STATE).get("pid")
    if not isinstance(pid, int):
        print("the running release has no recorded pid", file=sys.stderr)
        return 1
    # A foreground worker can share the caller's process group; never signal that whole group.
    # The worker's handler cancels its own external queue job before exiting.
    try:
        os.kill(pid, signal.SIGTERM)
    except ProcessLookupError:
        print("the release has already ended")
        return 1
    print(f"sent stop to release {pid}")
    return 0


def parse(argv=None):
    """Reads the command line.

    Args:
        argv: the arguments (default: `sys.argv[1:]`).
    """
    parser = argparse.ArgumentParser(description="Make a Dogr Desktop release for macOS.")
    parser.add_argument("--check", action="store_true", help="only run the checks")
    parser.add_argument("--running", action="store_true", help="show the running release")
    parser.add_argument("--wait", action="store_true", help="block until the running release ends")
    parser.add_argument("--stop", action="store_true", help="end the running release")
    parser.add_argument("--foreground", action="store_true", help="run in this terminal (the worker's mode)")
    parser.add_argument("--no-install", action="store_true", help="do not replace /Applications/Dogr.app")
    parser.add_argument("--allow-dirty", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--commit", default="", help="commit to release; default: latest commit of this worktree")
    parser.add_argument("--preview-build", default=None,
                        help="embed DOGR_PREVIEW_BUILD=<N> (positive integer) so the local app matches a preview build")
    parser.add_argument("--expected-head", default="", help=argparse.SUPPRESS)
    parser.add_argument("--expected-branch", default="", help=argparse.SUPPRESS)
    parser.add_argument("--pin-output", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--log-path", default="", help=argparse.SUPPRESS)
    return parser.parse_args(argv)


def main() -> int:
    """The command line entry."""
    args = parse()
    if args.running:
        return running(args)
    if args.wait:
        return wait(args)
    if args.stop:
        return stop(args)
    try:
        configure_external()
    except ConfigError as error:
        print(f"release refused: {error}", file=sys.stderr)
        return 1
    if args.foreground:
        return worker(args)
    return launch(args)


if __name__ == "__main__":
    sys.exit(main())
