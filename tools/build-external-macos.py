#!/usr/bin/env python3
"""Queue local macOS test builds in one external worktree, without installing them.

The installed copy lives outside the worktree it checks out, so it can also build
revisions that predate this tool. This is not the distribution release workflow.

TEST:tools/test-build-external-macos.py
"""

import argparse
import contextlib
import datetime
import fcntl
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import signal
import subprocess
import sys
import time
import uuid

from dogr_config import CONFIG_ENV, ConfigError, load_external_config


# Populated from the shared machine config before any queue or disk operation.
BASE = None
# The dispatcher polls an existing build lock rather than assuming it is stale.
POLL_SECONDS = 1
# This public repository carries release assets, not inputs needed to compile the app.
PUBLISH_SUBMODULE = "distribution/dogr-desktop-publish"


class Failure(Exception):
    """An expected queue or build failure that can be reported without a traceback."""


class Cancelled(Failure):
    """A requested cancellation stopped this job without affecting the rest of the queue."""


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_lock_serializes_submissions]
@contextlib.contextmanager
def locked(path: Path):
    """Hold an advisory lock until the surrounding block finishes.

    Args:
        path: Persistent lock file shared by all queue processes.

    Yields:
        The open lock file while it is exclusively locked.
    """
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a+") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        try:
            yield handle
        finally:
            fcntl.flock(handle, fcntl.LOCK_UN)


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_branch_folders_are_safe_and_distinct]
def branch_folder(ref: str) -> str:
    """Make a readable, collision-resistant directory name for a revision argument.

    Args:
        ref: The branch, tag, or commit spelling supplied by the caller.

    Returns:
        A safe path component with a hash of the normalized revision spelling.
    """
    # Equivalent Git branch spellings must share both their output and duplicate key.
    ref = ref.removeprefix("refs/heads/")
    readable = re.sub(r"[^A-Za-z0-9_-]+", "-", ref).strip("-")[:48] or "revision"
    digest = hashlib.sha256(ref.encode("utf-8")).hexdigest()[:16]
    return f"{readable}--{digest}"


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_notification_uses_arguments]
def notification_argv(title: str, message: str) -> list:
    """Pass notification text as AppleScript arguments rather than executable script.

    Args:
        title: Notification title.
        message: Notification message, possibly containing quotes.

    Returns:
        The argument vector for `osascript`.
    """
    script = 'on run argv\n display notification (item 2 of argv) with title (item 1 of argv)\nend run'
    return ["osascript", "-e", script, "--", title, message]


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_notification_failure_is_logged]
def notify(title: str, message: str, log_path: Path) -> None:
    """Try to post a notification; record delivery errors without failing a build.

    Args:
        title: Notification title.
        message: Notification text.
        log_path: The affected job's log for a notification error.

    Returns:
        None; macOS notification permissions remain under the person's control.
    """
    try:
        result = subprocess.run(notification_argv(title, message), capture_output=True, text=True, timeout=10)
        if result.returncode:
            append_log(log_path, f"Notification could not be posted (osascript exit {result.returncode}).")
    except (OSError, subprocess.SubprocessError) as error:
        append_log(log_path, f"Notification could not be posted: {error}")


def now() -> str:
    """Return a timezone-aware timestamp for a job record or log line."""
    return datetime.datetime.now().astimezone().isoformat(timespec="seconds")


def append_log(path: Path, message: str) -> None:
    """Append a timestamped message to one job log.

    Args:
        path: Existing job log path.
        message: Human-readable event text.

    Returns:
        None; the line is visible after the file is closed.
    """
    with path.open("a", encoding="utf-8") as handle:
        print(f"[{now()}] {message}", file=handle, flush=True)


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_external_mount_is_checked]
def check_mount(base: Path) -> None:
    """Require a real mount for paths under `/Volumes`; allow configured local paths elsewhere.

    Args:
        base: The absolute configured build root.

    Returns:
        None when the path is local or its named external volume is mounted.

    Raises:
        Failure: A `/Volumes` path is not on the named mounted volume.
    """
    if len(base.parts) < 2 or base.parts[1] != "Volumes":
        return
    if len(base.parts) < 3:
        raise Failure("Configure a mounted volume below /Volumes, not /Volumes itself.")
    mount = Path(*base.parts[:3])
    if mount.is_symlink():
        raise Failure(f"The configured volume mount is a symlink: {mount}")
    # A linked intermediate folder could otherwise redirect the build onto a different disk.
    current = mount
    for part in base.relative_to(mount).parts:
        current /= part
        if current.is_symlink():
            raise Failure(f"A configured volume path is a symlink: {current}")
    try:
        result = subprocess.run(["diskutil", "info", "-plist", str(mount)], capture_output=True, check=True)
        reported = plistlib.loads(result.stdout)["MountPoint"]
        if not os.path.samefile(mount, reported):
            raise Failure(f"The configured volume is not mounted at {mount}.")
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, plistlib.InvalidFileException) as error:
        raise Failure(f"Cannot confirm the configured volume at {mount}: {error}") from error


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_build_root_is_checked]
def check_disk(base: Path) -> None:
    """Refuse to work on a missing build root, worktree or mounted volume.

    Args:
        base: The configured local or external build root.

    Returns:
        None when the root and worktree are usable.

    Raises:
        Failure: The mount, worktree, or target fails a safety check.
    """
    if base != BASE:
        raise Failure(f"Unexpected build root: {base}")
    check_mount(base)
    worktree = base / "build-worktree"
    git_file = worktree / ".git"
    if not base.is_dir() or not git_file.is_file():
        raise Failure("Missing configured build root or worktree; refusing to build.")
    guarded = [base, worktree, git_file, worktree / "target", base / "builds", base / ".build-queue"]
    if any(path.is_symlink() for path in guarded):
        raise Failure("A build, target, result, or queue path is a symlink; refusing to build.")


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_build_inputs_prefer_checkout_and_support_old_revisions]
def build_inputs(worktree: Path, base: Path) -> tuple[Path, Path, Path]:
    """Select a complete text, theme and icon snapshot for the checked-out revision.

    Args:
        worktree: The selected revision's clean build worktree.
        base: The configured build root with optional compatibility inputs.

    Returns:
        Paths to the text table, theme directory, and SVG icon, in that order.

    Raises:
        Failure: The selected snapshot is incomplete or no compatible inputs exist.
    """
    # Old revisions do not contain resources; prefer an installed desktop snapshot over the legacy parent link.
    candidates = [
        (worktree / "resources", ("strings.csv", "themes", "app-icon.svg")),
        (base / "build-inputs", ("strings.csv", "themes", "app-icon.svg")),
        (base / "app-ios", ("Herdogr/l10n/strings.csv",
                            "CollieKit/Sources/CollieKit/Resources/Themes", "Herdogr/Design/app-icon.svg")),
    ]
    for root, names in candidates:
        if root.exists() or root.is_symlink():
            strings, themes, icon = (root / name for name in names)
            if not strings.is_file() or not themes.is_dir() or not icon.is_file():
                raise Failure(f"Incomplete desktop build inputs at {root}.")
            return strings, themes, icon
    raise Failure("No desktop build inputs or historical compatibility snapshot was found.")


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_result_directories_reject_symlinks]
def make_result_directory(root: Path, directory: Path) -> None:
    """Create an output directory without following links inside the managed result root.

    Args:
        root: The queue's managed result root.
        directory: A directory at or below that root.

    Returns:
        None after the directory exists.

    Raises:
        Failure: The path escapes the result root or contains a symbolic link.
    """
    try:
        parts = directory.relative_to(root).parts
    except ValueError as error:
        raise Failure(f"Result path escapes the build root: {directory}") from error
    current = root
    for part in ("", *parts):
        current = current / part
        if current.is_symlink():
            raise Failure(f"Result directory is a symlink: {current}")
        current.mkdir(exist_ok=True)


def capture(argv: list, cwd: Path) -> str:
    """Run a short command and return its standard output.

    Args:
        argv: Command and arguments, without a shell.
        cwd: Directory in which to execute the command.

    Returns:
        Decoded standard output.

    Raises:
        Failure: The command fails or cannot be started.
    """
    try:
        result = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, check=False)
    except OSError as error:
        raise Failure(f"Cannot start {argv[0]}: {error}") from error
    if result.returncode:
        raise Failure(f"{argv[0]} failed ({result.returncode}): {result.stderr.strip()}")
    return result.stdout


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_build_submodules_allow_historical_switches]
def guard_publish_submodule_switch(worktree: Path, target: str) -> None:
    """Refuse a historical checkout that would strand a populated publication submodule.

    Args:
        worktree: The clean external Git worktree about to switch revisions.
        target: The full commit selected for the build.

    Returns:
        None when switching will not disturb a populated publication checkout.

    Raises:
        Failure: The old revision lacks a publication submodule that still contains files.
    """
    path = PUBLISH_SUBMODULE
    current = capture(["git", "ls-tree", "HEAD", "--", path], worktree)
    desired = capture(["git", "ls-tree", target, "--", path], worktree)
    if not current.startswith("160000 ") or desired.startswith("160000 "):
        return
    checkout = worktree / path
    # Do not deinitialize it: that would alter Git configuration shared by all linked worktrees.
    if checkout.is_symlink() or (checkout.exists() and (not checkout.is_dir() or any(checkout.iterdir()))):
        raise Failure("The publication submodule checkout contains files and is absent from the requested revision; "
                      "refusing to remove or overwrite it.")


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_commit_is_snapshotted_at_submission]
def resolve_commit(worktree: Path, ref: str) -> str:
    """Resolve a requested revision before placing its job in the queue.

    Args:
        worktree: External Git worktree used to resolve local references.
        ref: Branch, tag, or commit expression.

    Returns:
        The full immutable commit identifier captured for this job.

    Raises:
        Failure: The revision cannot be resolved to a commit.
    """
    if not ref or ref.startswith("-"):
        raise Failure("Choose a branch, tag, or commit that does not start with '-'.")
    commit = capture(["git", "rev-parse", "--verify", "--end-of-options", ref + "^{commit}"], worktree).strip()
    if not re.fullmatch(r"[0-9a-f]{40,64}", commit):
        raise Failure("Git did not return a full commit identifier.")
    return commit


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_explicit_commit_must_belong_to_branch]
def explicit_commit(worktree: Path, ref: str, requested: str) -> str:
    """Resolve an explicit commit and require it to belong to the selected revision's history.

    Args:
        worktree: Git worktree containing the branch and requested commit.
        ref: Branch, tag, or revision whose history is allowed.
        requested: Hexadecimal commit prefix selected by the caller.

    Returns:
        The full commit identifier after validating its ancestry.

    Raises:
        Failure: Git cannot resolve either revision or the commit is outside its history.
    """
    commit = resolve_commit(worktree, requested)
    head = resolve_commit(worktree, ref)
    result = subprocess.run(["git", "merge-base", "--is-ancestor", commit, head], cwd=worktree,
                            capture_output=True, text=True, check=False)
    if result.returncode == 1:
        raise Failure(f"The requested commit is not in the history of {ref}.")
    if result.returncode:
        raise Failure(f"Cannot verify commit history: {result.stderr.strip()}")
    return commit


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_old_records_keep_the_release_profile]
def job_profile(job: dict) -> str:
    """Return a job's build profile, including compatibility with old release-only records.

    Args:
        job: Persisted job record, which may predate the profile field.

    Returns:
        Either `debug` or `release`.

    Raises:
        Failure: The persisted profile is not a recognized build profile.
    """
    profile = job.get("profile", "release")
    if profile not in ("debug", "release"):
        raise Failure(f"Unrecognized build profile: {profile}")
    return profile


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_preview_build_is_forwarded_and_verified]
def parse_preview_build(raw) -> int | None:
    """Validate an optional positive preview build number (`1`, `2`, ...).

    Args:
        raw: None, empty string, positive integer, or canonical positive integer string.

    Returns:
        Positive integer build number, or None when unset.

    Raises:
        Failure: The supplied value is not a positive integer.
    """
    if raw is None or raw == "":
        return None
    if isinstance(raw, bool):
        raise Failure(f"--preview-build must be a positive integer, got {raw!r}.")
    if isinstance(raw, int):
        if raw >= 1:
            return raw
        raise Failure(f"--preview-build must be a positive integer, got {raw}.")
    if isinstance(raw, str) and re.fullmatch(r"[1-9][0-9]*", raw.strip()):
        return int(raw.strip())
    raise Failure(f"--preview-build must be a positive integer, got {raw!r}.")


class BuildQueue:
    """Persist jobs and serialize builds in a single external worktree.

    Args:
        base: Build root containing `build-worktree`; tests may use a scratch root.

    TEST:tools/test-build-external-macos.py[BuildQueueTests]
    """

    def __init__(self, base: Path) -> None:
        """Remember disk paths without creating folders until a job is submitted.

        Args:
            base: Build root containing the detached build worktree.

        Returns:
            None.
        """
        # Root owned by this external build setup.
        self.base = base
        # Detached worktree whose target and package are reused between revisions.
        self.worktree = base / "build-worktree"
        # Per-revision, per-job logs and preserved app bundles.
        self.results = base / "builds"
        # Persistent dispatcher and short-lived metadata locks.
        self.queue = base / ".build-queue"
        # Directory lock also respected by the original machine-local build helper.
        self.build_lock = base / ".build.lock"
        # The current record and lock safety flag are set by the single dispatcher.
        self.active_job = None
        self.keep_lock = False

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_fifo_and_unique_results,BuildQueueTests.test_preview_build_is_forwarded_and_verified]
    def submit(self, ref: str, commit: str, profile: str = "debug", pinned: bool = False,
               preview_build: int | None = None) -> Path:
        """Register one immutable request in FIFO order.

        Args:
            ref: Original branch or revision spelling, used to group the result.
            commit: Full commit identifier already resolved by the caller.
            profile: `debug` by default, or `release` for an optimized build.
            pinned: Put the complete commit in an extra directory when explicitly requested.
            preview_build: Optional positive preview build number to embed via DOGR_PREVIEW_BUILD.

        Returns:
            Path to the new job's `job.json` file.

        Raises:
            Failure: The profile, preview build, or full commit is invalid, or an identical job is already active.
        """
        job_profile({"profile": profile})
        preview_build = parse_preview_build(preview_build)
        if not re.fullmatch(r"[0-9a-f]{40,64}", commit):
            raise Failure("A job must have a full commit identifier.")
        with locked(self.queue / "state.lock"):
            # Hold the metadata lock across both duplicate detection and registration.
            branch_key = ref.removeprefix("refs/heads/")
            for _, existing in self.jobs():
                if (existing["state"] in ("queued", "running")
                        and existing["ref"].removeprefix("refs/heads/") == branch_key
                        and existing["commit"] == commit and job_profile(existing) == profile
                        and existing.get("preview_build") == preview_build):
                    raise Failure(f"An identical {profile} build is already {existing['state']}: {existing['id']}")
            counter = self.queue / "sequence"
            sequence = int(counter.read_text(encoding="utf-8")) + 1 if counter.exists() else 1
            self._atomic_text(counter, f"{sequence}\n")
            job_id = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
            job_id += f"-{commit[:8]}-{uuid.uuid4().hex[:12]}"
            parent = self.results / branch_folder(ref)
            # Logs stay unique; the same branch, profile and explicit pin replace one stable app.
            directory = parent / ".jobs" / job_id
            app_directory = parent / profile / commit if pinned else parent / profile
            make_result_directory(self.results, directory.parent)
            directory.mkdir(exist_ok=False)
            job = {"id": job_id, "sequence": sequence, "ref": ref, "commit": commit, "profile": profile,
                   "pinned": pinned, "app": str(app_directory / "Dogr.app"),
                   "state": "queued", "submitted": now(), "started": None, "finished": None,
                   "error": None}
            if preview_build is not None:
                job["preview_build"] = preview_build
            job_path = directory / "job.json"
            self._save(job_path, job)
            suffix = f" (preview.{preview_build})" if preview_build is not None else ""
            append_log(directory / "build.log", f"Queued #{sequence}: {ref} {profile}{suffix} at {commit}.")
            return job_path

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_fifo_and_unique_results]
    def jobs(self) -> list:
        """Return all readable job records ordered by their queue sequence.

        Returns:
            A list of `(job_path, record)` pairs, earliest first.
        """
        result = []
        # Support the original job folders and the new hidden per-branch log folders.
        paths = list(self.results.glob("*/*/job.json")) + list(self.results.glob("*/*/*/job.json"))
        for path in paths:
            try:
                record = json.loads(path.read_text(encoding="utf-8"))
                result.append((path, record))
            except (OSError, ValueError, KeyError, TypeError) as error:
                # A damaged record must stop the queue rather than silently jump ahead of a job.
                raise Failure(f"Cannot read job record {path}: {error}") from error
        try:
            return sorted(result, key=lambda pair: pair[1]["sequence"])
        except (KeyError, TypeError) as error:
            raise Failure(f"A job record has an invalid sequence: {error}") from error

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_cancel_queued_and_running_jobs]
    def cancel(self, job_id: str) -> str:
        """Request cancellation of only the named queued or running job.

        Args:
            job_id: Identifier returned when the job was submitted.

        Returns:
            `cancelled`, `requested`, or the job's already finished state.

        Raises:
            Failure: The identifier does not name a recorded job.
        """
        with locked(self.queue / "state.lock"):
            matches = [(path, job) for path, job in self.jobs() if job["id"] == job_id]
            if len(matches) != 1:
                raise Failure(f"Unknown or ambiguous job: {job_id}")
            path, job = matches[0]
            if job["state"] == "queued":
                self._finish(path, job, "cancelled", "Cancelled before the build started.")
                return "cancelled"
            if job["state"] == "running":
                job["cancel_requested"] = True
                self._save(path, job)
                append_log(path.parent / "build.log", "Cancellation requested.")
                return "requested"
            return job["state"]

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_fifo_and_unique_results]
    def drain(self) -> None:
        """Process registered jobs in order until the queue is empty.

        Returns:
            None. Only one dispatcher can own the worker lock; others return immediately.
        """
        self.queue.mkdir(parents=True, exist_ok=True)
        with (self.queue / "worker.lock").open("a+") as worker:
            try:
                fcntl.flock(worker, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                return
            while True:
                recovered = []
                stopping = False
                with locked(self.queue / "state.lock"):
                    jobs = self.jobs()
                    interrupted = [(path, job) for path, job in jobs if job["state"] == "running"]
                    if interrupted and not self.build_lock.exists():
                        # A previous dispatcher died after releasing its build lock: never claim its result succeeded.
                        for path, job in interrupted:
                            self._finish(path, job, "failed", "Dispatcher interrupted; inspect the log and resubmit.")
                            recovered.append((path, job))
                        jobs = self.jobs()
                        interrupted = []
                    queued = [(path, job) for path, job in jobs if job["state"] == "queued"]
                    selected = None
                    if not queued and not interrupted:
                        # Release while holding the submission lock: a new submit cannot miss starting its dispatcher.
                        fcntl.flock(worker, fcntl.LOCK_UN)
                        stopping = True
                    elif not interrupted and queued:
                        try:
                            self.build_lock.mkdir()
                        except FileExistsError:
                            pass  # A prior or manually started build may still be running; never remove its lock.
                        else:
                            selected = queued[0]
                            path, job = selected
                            (self.build_lock / "pid").write_text(f"{os.getpid()}\n", encoding="utf-8")
                            (self.build_lock / "job").write_text(job["id"] + "\n", encoding="utf-8")
                            job["state"] = "running"
                            job["started"] = now()
                            self._save(path, job)
                for path, job in recovered:
                    notify(f"Dogr {job_profile(job)} build failed", job["ref"], path.parent / "build.log")
                if stopping:
                    return
                if selected is None:
                    time.sleep(POLL_SECONDS)
                    continue
                self._execute(*selected)

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_failure_does_not_block_following_job]
    def _execute(self, path: Path, job: dict) -> None:
        """Run one selected job, always recording normal failures and releasing its lock."""
        log_path = path.parent / "build.log"
        profile = job_profile(job)
        append_log(log_path, f"Starting #{job['sequence']}: {job['ref']} {profile} at {job['commit']}.")
        notify(f"Dogr {profile} build started", job["ref"], log_path)
        self.active_job, self.keep_lock = path, False
        state, error = "succeeded", None
        try:
            self._build(path, job)
        except Cancelled as exc:
            state, error = "cancelled", str(exc)
        except Exception as exc:
            state, error = "failed", str(exc) or type(exc).__name__
        with locked(self.queue / "state.lock"):
            # Cancellation can arrive just as the final command finishes.
            job = json.loads(path.read_text(encoding="utf-8"))
            if state == "succeeded" and job.get("cancel_requested"):
                state, error = "cancelled", "Cancelled as the build completed."
            self._finish(path, job, state, error)
            # A surviving child means this worktree must stay locked for manual inspection.
            try:
                if not self.keep_lock and (self.build_lock / "job").read_text(encoding="utf-8").strip() == job["id"]:
                    (self.build_lock / "pid").unlink(missing_ok=True)
                    (self.build_lock / "job").unlink()
                    self.build_lock.rmdir()
            except OSError as exc:
                append_log(log_path, f"Could not release the build lock: {exc}")
        self.active_job = None
        ending = "ready" if state == "succeeded" else state
        notify(f"Dogr {profile} build {ending}", job["ref"], log_path)

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_failure_does_not_block_following_job]
    def _finish(self, path: Path, job: dict, state: str, error: str | None) -> None:
        """Record the final state and its location in the job log."""
        job["state"] = state
        job["finished"] = now()
        job["error"] = error
        self._save(path, job)
        app = job.get("app", str(path.parent / "Dogr.app"))
        text = f"{state.capitalize()}: {error}" if error else f"Succeeded: {app}"
        append_log(path.parent / "build.log", text)

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_build_failure_never_publishes_app]
    def _build(self, path: Path, job: dict) -> None:
        """Check out, build, package, and preserve a job without installing the app."""
        check_disk(self.base)
        log_path = path.parent / "build.log"
        actual_root = capture(["git", "rev-parse", "--show-toplevel"], self.worktree).strip()
        if Path(actual_root) != self.worktree:
            raise Failure(f"Unexpected Git worktree root: {actual_root}")
        if capture(["git", "status", "--porcelain", "--untracked-files=normal"], self.worktree).strip():
            raise Failure("The external worktree has uncommitted or untracked files.")
        zig = self.worktree / "tools/zig/zig"
        if not os.access(zig, os.X_OK):
            raise Failure("The local Zig is missing or is not executable.")
        env = os.environ.copy()
        target = self.worktree / "target"
        packager = self.base / "package-macos.sh"
        if not packager.is_file() or packager.is_symlink():
            raise Failure("The installed external package-macos.sh is missing or is a symlink.")
        profile = job_profile(job)
        env.update(CARGO_TARGET_DIR=str(target), CARGO_BUILD_BUILD_DIR=str(target), ZIG=str(zig),
                   ZIG_GLOBAL_CACHE_DIR=str(target / "zig-global-cache"), DOGR_PACKAGE_WORKTREE=str(self.worktree))
        guard_publish_submodule_switch(self.worktree, job["commit"])
        self._run(["git", "switch", "--detach", job["commit"]], log_path, env)
        # Fetch all build submodules, but never initialize the public release repository in this reusable checkout.
        self._run(["git", "submodule", "update", "--init", "--recursive", "--", ".",
                   f":(exclude){PUBLISH_SUBMODULE}"], log_path, env)
        # Resolve after checkout: new commits carry their own inputs, while old ones use a compatibility snapshot.
        strings, themes, icon = build_inputs(self.worktree, self.base)
        env.update(DOGR_STRINGS_CSV=str(strings), DOGR_THEMES_DIR=str(themes), DOGR_APP_ICON=str(icon))
        append_log(log_path, f"Build inputs: {strings}, {themes}, {icon}")
        # Both the compiler and packager receive the same immutable commit, even when the branch moves.
        label = capture(["git", "rev-parse", "--short=6", job["commit"]], self.worktree).strip()
        env["DOGR_GIT_COMMIT"] = label
        preview_build = parse_preview_build(job.get("preview_build"))
        if preview_build is not None:
            env["DOGR_PREVIEW_BUILD"] = str(preview_build)
        else:
            # Never inherit a caller's stray DOGR_PREVIEW_BUILD into a non-preview build.
            env.pop("DOGR_PREVIEW_BUILD", None)
        (target / "zig-global-cache").mkdir(parents=True, exist_ok=True)
        messages = path.parent / ".cargo-messages.jsonl"
        cargo = ["cargo", "build", "--locked", "-p", "dogr-app", "--message-format=json-render-diagnostics"]
        if profile == "release":
            cargo.append("--release")
        try:
            status = self._run(cargo, log_path, env, stdout_path=messages, check=False)
            self._check_cargo(messages, log_path, target / profile / "dogr-app", status)
        finally:
            messages.unlink(missing_ok=True)
        package = ["sh", str(packager), "--no-build", "--commit", job["commit"]]
        if profile == "debug":
            package.append("--debug")
        if preview_build is not None:
            package.extend(["--preview-build", str(preview_build)])
        self._run(package, log_path, env)
        check_disk(self.base)
        # Old queued records retain their historical per-job output path.
        expected = self.results / branch_folder(job["ref"]) / profile
        if job.get("pinned"):
            expected /= job["commit"]
        final = Path(job.get("app", path.parent / "Dogr.app"))
        if "app" in job and final != expected / "Dogr.app":
            raise Failure("Job output does not match its branch, profile and commit.")
        make_result_directory(self.results, final.parent)
        temporary = final.parent / f".Dogr.app.partial-{job['id']}"
        backup = final.parent / f".Dogr.app.previous-{job['id']}"
        if any(item.exists() or item.is_symlink() for item in (temporary, backup)):
            raise Failure("This job's temporary bundle path already exists.")
        self._run(["ditto", str(target / "package/Dogr.app"), str(temporary)], log_path, env)
        self._run(["codesign", "--verify", "--deep", "--strict", str(temporary)], log_path, env)
        with (temporary / "Contents/Info.plist").open("rb") as info_file:
            info = plistlib.load(info_file)
        expected_preview = str(preview_build) if preview_build is not None else None
        if (info.get("DogrGitCommit") != label or info.get("DogrGitCommitFull") != job["commit"]
                or info.get("DogrBuildProfile") != profile or info.get("DogrPreviewBuild") != expected_preview):
            raise Failure("The packaged commit, preview build, or build profile does not match the requested job.")
        if self._cancel_requested():
            raise Cancelled("Cancelled before publishing the bundle.")
        # Publish a verified replacement; restore the old app if the final rename fails.
        if final.is_symlink() or (final.exists() and not final.is_dir()):
            raise Failure("The existing app path is not a real directory.")
        had_old = final.exists()
        if had_old:
            final.rename(backup)
        try:
            temporary.rename(final)
        except OSError:
            if had_old:
                backup.rename(final)
            raise
        if had_old:
            shutil.rmtree(backup)

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_cargo_requires_expected_host_executable]
    def _check_cargo(self, messages: Path, log_path: Path, expected: Path, status: int) -> None:
        """Keep compiler diagnostics and refuse a missing or wrong-architecture executable."""
        executables = []
        with messages.open(encoding="utf-8") as source, log_path.open("a", encoding="utf-8") as log:
            for line in source:
                item = json.loads(line)
                if item.get("reason") == "compiler-message":
                    log.write(item.get("message", {}).get("rendered") or "")
                target = item.get("target", {})
                if (item.get("reason") == "compiler-artifact" and target.get("name") == "dogr-app"
                        and "bin" in target.get("kind", []) and item.get("executable")):
                    executables.append(os.path.realpath(item["executable"]))
        if status:
            raise Failure(f"Cargo failed with exit status {status}.")
        if executables != [os.path.realpath(expected)] or not expected.is_file():
            raise Failure(f"Cargo did not produce the expected host executable: {executables}")

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_cancel_queued_and_running_jobs]
    def _cancel_requested(self) -> bool:
        """Read the active job's cancellation flag without overwriting another process's update."""
        if self.active_job is None:
            return False
        with locked(self.queue / "state.lock"):
            job = json.loads(self.active_job.read_text(encoding="utf-8"))
            return bool(job.get("cancel_requested"))

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_cancel_queued_and_running_jobs]
    def _stop_command(self, process: subprocess.Popen) -> None:
        """Stop this job's private process group; keep the build lock if it might still contain children."""
        # Each command gets its own session, so this signal cannot hit another job or the owner's processes.
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            process.poll()  # Reap the group leader as soon as it exits.
            try:
                os.killpg(process.pid, 0)
            except ProcessLookupError:
                return
            time.sleep(0.05)
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            return
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            process.poll()
            try:
                os.killpg(process.pid, 0)
            except ProcessLookupError:
                return
            time.sleep(0.05)
        self.keep_lock = True
        raise Failure("A cancelled command may still have children; inspect the retained build lock.")

    # TEST:tools/test-build-external-macos.py[BuildQueueTests.test_cancel_queued_and_running_jobs]
    def _run(self, argv: list, log_path: Path, env: dict, stdout_path: Path | None = None,
             check: bool = True) -> int:
        """Run and, if requested, cancel one command in this job's own process group."""
        append_log(log_path, "$ " + " ".join(argv))
        if self._cancel_requested():
            raise Cancelled("Cancelled before the next build command.")
        with log_path.open("a", encoding="utf-8") as log, contextlib.ExitStack() as stack:
            output = stack.enter_context(stdout_path.open("w", encoding="utf-8")) if stdout_path else log
            try:
                process = subprocess.Popen(argv, cwd=self.worktree, env=env, stdout=output, stderr=log,
                                           start_new_session=True)
            except OSError as error:
                raise Failure(f"Cannot start {argv[0]}: {error}") from error
            while process.poll() is None:
                if self._cancel_requested():
                    self._stop_command(process)
                    raise Cancelled("Cancelled the running build command.")
                time.sleep(0.1)
            status = process.returncode
        if self._cancel_requested():
            raise Cancelled("Cancelled after the build command finished.")
        if status and check:
            raise Failure(f"{argv[0]} failed with exit status {status}.")
        return status

    @staticmethod
    def _atomic_text(path: Path, text: str) -> None:
        """Replace one small state file atomically while the caller holds the state lock."""
        temporary = path.with_name(path.name + ".tmp")
        temporary.write_text(text, encoding="utf-8")
        temporary.replace(path)

    @staticmethod
    def _save(path: Path, job: dict) -> None:
        """Persist one job record without exposing a partially written JSON file."""
        BuildQueue._atomic_text(path, json.dumps(job, indent=2) + "\n")


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_dispatcher_is_detached]
def start_dispatcher(queue: BuildQueue) -> None:
    """Start a detached dispatcher; an existing dispatcher safely wins the worker lock.

    Args:
        queue: Queue whose disk root will hold the dispatcher log.

    Returns:
        None once the worker has been launched; build completion is asynchronous.

    Raises:
        Failure: The dispatcher could not be launched.
    """
    queue.queue.mkdir(parents=True, exist_ok=True)
    try:
        with (queue.queue / "dispatcher.log").open("a", encoding="utf-8") as output:
            # Always launch the installed copy, not a file the build checkout may replace.
            controller = queue.base / "build-queue.py"
            subprocess.Popen([sys.executable, str(controller), "--worker"], cwd=queue.base,
                             stdin=subprocess.DEVNULL, stdout=output, stderr=output, start_new_session=True)
    except OSError as error:
        raise Failure(f"Cannot start the dispatcher; run --resume after fixing it: {error}") from error


def show_status(queue: BuildQueue) -> None:
    """Print recorded job states and the build-lock owner, without changing them.

    Args:
        queue: Queue to inspect.

    Returns:
        None; each line includes the job identifier, state, revision and log path.
    """
    with locked(queue.queue / "state.lock"):
        jobs = queue.jobs()
        if not jobs:
            print("No builds have been queued.")
        for path, job in jobs:
            print(f"#{job['sequence']} {job['state']:<9} {job_profile(job)} {job['ref']} "
                  f"{job['commit'][:8]} {job['id']}")
            print(f"    log: {path.parent / 'build.log'}")
        if queue.build_lock.exists():
            try:
                pid = (queue.build_lock / "pid").read_text(encoding="utf-8").strip()
            except OSError:
                pid = "unknown"
            print(f"Build lock: {queue.build_lock} (PID {pid}; inspect before removing)")


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_json_wait_includes_stable_app_path]
def job_result(path: Path, job: dict) -> dict:
    """Describe a recorded job and its log and stable output paths.

    Args:
        path: The job's metadata path.
        job: The persisted job record, including old records without an app field.

    Returns:
        A copy of the record with `job_path`, `log`, and `app` paths.
    """
    return dict(job, job_path=str(path), log=str(path.parent / "build.log"),
                app=job.get("app", str(path.parent / "Dogr.app")))


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_json_wait_includes_stable_app_path]
def wait_for_job(queue: BuildQueue, job_id: str, json_output: bool = False) -> int:
    """Wait for a named submitted job and report whether it succeeded.

    Args:
        queue: Queue containing the job.
        job_id: Full job identifier printed when the request was submitted.
        json_output: Print the final metadata as one JSON object for another tool.

    Returns:
        Zero on successful completion and one on cancellation, failure or an unknown job.
    """
    while True:
        with locked(queue.queue / "state.lock"):
            matches = [(path, job) for path, job in queue.jobs() if job["id"] == job_id]
        if len(matches) != 1:
            print(f"Unknown job: {job_id}", file=sys.stderr)
            return 1
        path, job = matches[0]
        if job["state"] in ("succeeded", "failed", "cancelled"):
            result = job_result(path, job)
            if json_output:
                print(json.dumps(result))
            else:
                print(f"{job['state']}: {result['log']}")
                if job["state"] == "succeeded":
                    print(f"app: {result['app']}")
            return 0 if job["state"] == "succeeded" else 1
        time.sleep(POLL_SECONDS)


# TEST:tools/test-build-external-macos.py[BuildQueueTests.test_current_ref_requires_same_repository]
def current_ref(worktree: Path, cwd: Path) -> str:
    """Find the caller's branch only if its worktree belongs to this same repository.

    Args:
        worktree: Detached external worktree of the intended repository.
        cwd: Caller's current directory.

    Returns:
        The current branch, or the full commit for a detached caller.

    Raises:
        Failure: The caller is not in a worktree of this repository.
    """
    try:
        actual = capture(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd).strip()
        expected = capture(["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], worktree).strip()
        if Path(actual).resolve() != Path(expected).resolve():
            raise Failure("The current directory is not a worktree of this Dogr repository.")
        result = subprocess.run(["git", "symbolic-ref", "--quiet", "--short", "HEAD"], cwd=cwd,
                                text=True, capture_output=True, check=False)
        return result.stdout.strip() if result.returncode == 0 else capture(["git", "rev-parse", "HEAD"], cwd).strip()
    except (OSError, Failure) as error:
        raise Failure("Specify a branch when not running inside a Dogr worktree.") from error


def main(argv: list) -> int:
    """Submit, inspect, resume, or wait for external builds.

    Args:
        argv: Arguments after the program name.

    Returns:
        Zero for successful submission or completion; nonzero on an error.
    """
    global BASE
    try:
        config = load_external_config(Path(__file__).resolve().parent.parent)
        BASE = config.root
        # Detached workers and installed scripts inherit the exact same shared configuration file.
        os.environ[CONFIG_ENV] = str(config.config_path)
        check_disk(BASE)
        queue = BuildQueue(BASE)
        if argv == ["--worker"]:
            queue.drain()
            return 0
        if argv == ["--check"]:
            packager = BASE / "package-macos.sh"
            zig = queue.worktree / "tools/zig/zig"
            if not packager.is_file() or packager.is_symlink() or not os.access(zig, os.X_OK):
                raise Failure("The installed external packager or Zig is missing.")
            print("External build worktree, disk and packager are available.")
            return 0
        if argv == ["--status"]:
            show_status(queue)
            return 0
        if argv == ["--resume"]:
            start_dispatcher(queue)
            print("Dispatcher started; use --status to inspect the queue.")
            return 0
        if len(argv) in (2, 3) and argv[0] == "--wait" and (len(argv) == 2 or argv[2] == "--json"):
            return wait_for_job(queue, argv[1], json_output=len(argv) == 3)
        if len(argv) == 2 and argv[0] == "--cancel":
            print(f"{queue.cancel(argv[1])}: {argv[1]}")
            return 0
        parser = argparse.ArgumentParser(description="Queue a debug or release build on the external disk.")
        parser.add_argument("ref", nargs="?", help="branch, tag or commit; default: caller's current branch")
        parser.add_argument("--release", action="store_true", help="build an optimized release instead of debug")
        pins = parser.add_mutually_exclusive_group()
        pins.add_argument("--commit", help="build this commit and put it in a commit-specific output folder")
        pins.add_argument("--snapshot", help=argparse.SUPPRESS)
        parser.add_argument("--pin-output", action="store_true", help=argparse.SUPPRESS)
        parser.add_argument("--preview-build", default=None,
                            help="embed DOGR_PREVIEW_BUILD=<N> (positive integer) for a local preview build")
        parser.add_argument("--json", action="store_true", help=argparse.SUPPRESS)
        options = parser.parse_args(argv)
        if options.pin_output and not options.snapshot:
            raise Failure("--pin-output requires an already validated --snapshot.")
        preview_build = parse_preview_build(options.preview_build)
        ref = options.ref or current_ref(queue.worktree, Path.cwd())
        requested = options.commit or options.snapshot
        if requested and not re.fullmatch(r"[0-9a-fA-F]{6,64}", requested):
            raise Failure("--commit must be a hexadecimal commit identifier.")
        # Resolve before enqueueing so later branch updates cannot change the requested build.
        # An internal snapshot was already checked at release launch; its branch may have moved since.
        commit = (explicit_commit(queue.worktree, ref, options.commit) if options.commit
                  else resolve_commit(queue.worktree, requested or ref))
        profile = "release" if options.release else "debug"
        job_path = queue.submit(ref, commit, profile=profile, pinned=bool(options.commit or options.pin_output),
                                preview_build=preview_build)
        job = json.loads(job_path.read_text(encoding="utf-8"))
        try:
            start_dispatcher(queue)
        except Failure:
            # A machine caller cannot recover the job ID from a failed JSON submission.
            if options.json:
                queue.cancel(job["id"])
                print(f"Job cancelled after dispatcher startup failed: {job['id']}", file=sys.stderr)
            else:
                print(f"Job remains queued: {job['id']} (use --resume)", file=sys.stderr)
            raise
        result = job_result(job_path, job)
        if options.json:
            print(json.dumps(result))
        else:
            print(f"Queued #{job['sequence']}: {ref} {profile} at {commit}")
            print(f"Job: {job['id']}")
            print(f"Log: {result['log']}")
            print(f"App on success: {result['app']}")
        return 0
    except (ConfigError, Failure, OSError, ValueError) as error:
        print(f"External build: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
