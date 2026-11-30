#!/usr/bin/env python3
"""Make a Dogr Desktop release for macOS in one command: build, package, zip, install into /Applications, verify.

This is the entry point for "make a release" ("rl"). Run it from anywhere; it finds its own repository.

    tools/release-macos.py                 check, then start the release in a detached worker and return at once
    tools/release-macos.py --check         only the checks (clean tree, tools), nothing is built
    tools/release-macos.py --running       is a release running, which stage, the end of its log
    tools/release-macos.py --wait          block until the running release ends (exit 0 = made, 1 = failed)
    tools/release-macos.py --stop          end the running release and everything it started
    tools/release-macos.py --foreground    run the release in this terminal under the same lock (the worker's mode)
    options: --no-install (do not touch /Applications), --allow-dirty (build with uncommitted changes: the label gets a "+")

What it does, in order (each stage is a line in the log and the failing one is named in the notification):
    checks   macOS, tools present, the working tree is clean (the commit label of the build must name the code)
    build    cargo build --release -p dogr-app
    package  tools/package-macos.sh --no-build  ->  target/package/Dogr.app (icon, Info.plist, ad hoc signature)
    zip      out/release/Dogr-<version>-<commit>-<cpu>.zip  (to hand the app to someone else)
    install  /Applications/Dogr.app is replaced by the new bundle (the fixed place)
    verify   the installed bundle has the right version and commit, the signature holds, the program holds the label

Where things are: the log of a run is out/release/release-<time>-<commit>.log (out/release/latest.log points at the
newest), the result of the newest run is out/release/last.json, the zips are in out/release/. The folder out/ is
git-ignored. macOS notifications say when it starts, when it fails and when the app is ready.
A Dogr that is running keeps running its old copy; quit it and open it again to use the new one.
"""
import argparse
import fcntl
import json
import os
import platform
import plistlib
import shutil
import signal
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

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
# The bundle `tools/package-macos.sh` makes.
BUNDLE = REPO / "target" / "package" / "Dogr.app"
# The fixed place the app is installed to.
INSTALLED = Path("/Applications/Dogr.app")
# How many logs and zips are kept (the newest).
KEEP_LOGS = 20
KEEP_ZIPS = 5
# The stages in the order they run.
STAGES = ["checks", "build", "package", "zip", "install", "verify"]
# The programs the stages call.
TOOLS = ["git", "cargo", "codesign", "plutil", "ditto", "sips", "iconutil"]


class Failure(Exception):
    """A stage could not finish; the message is what the person reads in the notification and the log."""


class Stopped(Exception):
    """The release was ended by `--stop` (SIGTERM)."""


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


def commit_label(head: str, dirty: bool) -> str:
    """The label `crates/dogr-app/build.rs` writes: six characters of the commit, `+` when the tree is not clean.

    Args:
        head: the output of `git rev-parse --short=6 HEAD`.
        dirty: whether `git status --porcelain` printed anything.
    """
    head = head.strip()
    return head + "+" if dirty else head


def zip_name(version: str, commit: str, cpu: str) -> str:
    """The file name of the zip.

    Args:
        version: the Cargo version.
        commit: the commit label (a `+` is kept: it says the build was not clean).
        cpu: the machine name, for example `arm64`.
    """
    return f"Dogr-{short_version(version)}-{commit}-{cpu}.zip"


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


def capture(argv: list, cwd: Path = REPO) -> str:
    """Runs a short command and returns its output.

    Args:
        argv: the command.
        cwd: the folder to run in.

    Raises:
        Failure: when the command ends with an error.
    """
    result = subprocess.run([str(a) for a in argv], cwd=cwd, check=False, capture_output=True, text=True)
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


def stage_checks(allow_dirty: bool) -> str:
    """Stage 1: the things that would make the release useless, found before the long build.

    Args:
        allow_dirty: build even when the working tree has uncommitted changes.

    Returns:
        The commit label.

    Raises:
        Failure: with the reason.
    """
    if platform.system() != "Darwin":
        raise Failure("this release is for macOS and runs on macOS only")
    missing = [t for t in TOOLS if shutil.which(t) is None]
    if missing:
        raise Failure("missing programs: " + ", ".join(missing))
    # The project's own Zig builds libghostty (tools/install-zig.sh); a ZIG in the environment wins like in cargo.
    if not os.environ.get("ZIG") and not (REPO / "tools" / "zig" / "zig").exists():
        raise Failure("Zig is not installed: run tools/install-zig.sh")
    if not (REPO / "vendor" / "ghostty" / "build.zig").exists():
        raise Failure("vendor/ghostty is empty: run git submodule update --init --recursive")
    label, dirty = current_commit()
    if dirty and not allow_dirty:
        raise Failure("the working tree has uncommitted changes; commit them first (or pass --allow-dirty)")
    log(f"commit {label}")
    return label


def stage_build() -> None:
    """Stage 2: the optimised program."""
    run(["cargo", "build", "--release", "-p", "dogr-app"])


def stage_package() -> None:
    """Stage 3: the app bundle (icon, Info.plist, ad hoc signature)."""
    run([REPO / "tools" / "package-macos.sh", "--no-build"])


def stage_zip(version: str, commit: str) -> Path:
    """Stage 4: the zip next to the log, and the old zips pruned.

    Args:
        version: the Cargo version.
        commit: the commit label.

    Returns:
        The zip's path.
    """
    target = OUT / zip_name(version, commit, platform.machine())
    target.unlink(missing_ok=True)
    # `ditto` keeps the signature, the links and the extended attributes that a plain zip loses.
    run(["ditto", "-c", "-k", "--keepParent", BUNDLE, target])
    for name in stale([p.name for p in OUT.glob("Dogr-*.zip")], KEEP_ZIPS):
        (OUT / name).unlink(missing_ok=True)
    return target


def stage_install() -> bool:
    """Stage 5: replace /Applications/Dogr.app.

    Returns:
        Whether a Dogr was running during the replacement (it keeps its old copy until it is opened again).

    Raises:
        Failure: when /Applications cannot be written.
    """
    running = (
        subprocess.run(["pgrep", "-f", str(INSTALLED / "Contents/MacOS/dogr-app")], capture_output=True).returncode == 0
    )
    if running:
        log("Dogr is running now: the new copy is used after it is quit and opened again")
    try:
        if INSTALLED.exists():
            shutil.rmtree(INSTALLED)
    except OSError as error:
        raise Failure(f"cannot replace {INSTALLED}: {error} (try sudo rm -rf {INSTALLED})") from error
    run(["ditto", BUNDLE, INSTALLED])
    return running


def stage_verify(app: Path, version: str, commit: str) -> None:
    """Stage 6: look at the finished bundle instead of trusting the steps.

    Args:
        app: the bundle to look at (the installed one, or the built one with `--no-install`).
        version: the Cargo version the bundle must carry.
        commit: the commit label the bundle must carry.

    Raises:
        Failure: when something differs.
    """
    info = plistlib.loads((app / "Contents" / "Info.plist").read_bytes())
    if info.get("CFBundleVersion") != version:
        raise Failure(f"the bundle says version {info.get('CFBundleVersion')}, expected {version}")
    if info.get("DogrGitCommit") != commit:
        raise Failure(f"the bundle says commit {info.get('DogrGitCommit')}, expected {commit}")
    run(["codesign", "--verify", "--deep", "--strict", app])
    if not binary_has_label(app / "Contents" / "MacOS" / "dogr-app", commit):
        raise Failure(f"the program does not hold the label {commit} (stale build?)")
    log(f"verified {app}: Dogr {short_version(version)} ({commit})")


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
        raise Stopped()

    signal.signal(signal.SIGTERM, on_term)
    stage = "checks"
    result = {"ok": False, "log": log_path, "started": started.isoformat()}
    try:
        set_stage(stage, log_path)
        commit = stage_checks(args.allow_dirty)
        version = read_version((REPO / "crates" / "dogr-app" / "Cargo.toml").read_text(encoding="utf-8"))
        result.update({"version": version, "commit": commit})
        notify("Dogr release", f"Started: Dogr {short_version(version)} ({commit})")
        stage = "build"
        set_stage(stage, log_path)
        stage_build()
        stage = "package"
        set_stage(stage, log_path)
        stage_package()
        stage = "zip"
        set_stage(stage, log_path)
        zipped = stage_zip(version, commit)
        result["zip"] = str(zipped)
        running = False
        if not args.no_install:
            stage = "install"
            set_stage(stage, log_path)
            running = stage_install()
        stage = "verify"
        set_stage(stage, log_path)
        app = BUNDLE if args.no_install else INSTALLED
        stage_verify(app, version, commit)
        result.update({"ok": True, "app": str(app)})
        where = str(app) if not args.no_install else f"{app} (not installed)"
        extra = " Quit and reopen Dogr to use it." if running else ""
        notify("Dogr release ready", f"Dogr {short_version(version)} ({commit}) is at {where}.{extra}", "Glass")
        log(f"done: {where}; zip {zipped}")
        return 0
    except Stopped:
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
        label = stage_checks(args.allow_dirty)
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
    command = [sys.executable, str(Path(__file__).resolve()), "--foreground", "--log-path", str(log_path)]
    command += ["--no-install"] if args.no_install else []
    command += ["--allow-dirty"] if args.allow_dirty else []
    with open(log_path, "ab") as sink:
        # A new session, so closing the terminal does not end the release and --stop can end the whole group.
        subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=sink, stderr=subprocess.STDOUT, start_new_session=True)
    latest = OUT / "latest.log"
    latest.unlink(missing_ok=True)
    latest.symlink_to(log_path.name)
    print(f"release started (commit {label}); log: {log_path}")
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


def stop(_args) -> int:
    """Ends the running release (the worker, cargo and everything they started).

    Returns:
        0 when one was ended, 1 when none was running.
    """
    if not lock_is_held():
        print("no release is running")
        return 1
    pid = read_json(STATE).get("pid")
    if not isinstance(pid, int):
        print("the running release has no recorded pid", file=sys.stderr)
        return 1
    # The worker is the leader of its own session, so its pid is also the id of its process group.
    try:
        os.killpg(os.getpgid(pid), signal.SIGTERM)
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
    parser.add_argument("--allow-dirty", action="store_true", help="build with uncommitted changes")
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
    if args.foreground:
        return worker(args)
    return launch(args)


if __name__ == "__main__":
    sys.exit(main())
