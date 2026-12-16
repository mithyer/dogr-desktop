#!/usr/bin/env python3
"""Put this clone's cargo `target/` on the external build disk and cache compiler output there.

Why: a GPUI workspace builds to many GB per clone, and the owner's internal disk is tight (AGENTS.md rule 10). The
machine's build root (`build.root` of `.dogr-local.json`, the same one the external build queue uses) gets one cargo
target folder per clone, `<root>/targets/<name>`, plus two shared caches, `<root>/sccache` and `<root>/zig-cache`:

  * Each clone keeps its OWN target folder. Cargo cannot share one between clones: it trusts file times, so a second
    checkout with the same layout can be told "nothing changed" and silently get the first one's binary (verified
    2026-12-08 with two scratch crates). Do not point two clones at one folder.
  * The compiler cache (`sccache`) is keyed by file contents and compiler options, so it is safe to share: a new clone,
    a new branch or a deleted target rebuilds the dependencies from the cache instead of compiling them again.
  * Zig's compile cache (`zig-cache`) holds libghostty-vt, which `crates/ghostty-sys/build.rs` builds with Zig (about
    70 s, and `sccache` cannot cache it because it is a build script, not a compiler call). Zig's cache is keyed by
    content too, so every clone and profile shares one folder through `DOGR_ZIG_CACHE_DIR` (measured 2026-12-08).

What it writes (all ignored by Git, none of it leaves this machine):
  * `.cargo/local.toml` in the clone: `build.target-dir`, `DOGR_ZIG_CACHE_DIR` in `[env]`, and `build.rustc-wrapper`
    (with the cache folder, its size and the server port in `[env]`) when `sccache` is installed.
    The tracked `.cargo/config.toml` includes it with `optional = true`, so a clone without the file builds into its
    own `target/` exactly as before (other machines, CI).
  * `dogr-shell/.cargo/config.toml` (the library checkout inside the clone is a separate cargo workspace and needs its
    own folder, or it would share the desktop's), hidden from that checkout's Git through its `info/exclude`.
  * `dogr-backend/.cargo/local.toml`, the same for the backend checkout (a third cargo workspace). Unlike the library it
    has a tracked `.cargo/config.toml` of its own, so the tool writes the file that config includes, and only when the
    checked-out commit really has that `include` line (an older commit would ignore the file and still build into the
    desktop's folder, so the tool says so instead). The checkout is optional: `.gitmodules` marks it `update = none`.

A missing or unmounted disk is an error, never a quiet fall back to the internal disk: cargo itself refuses to create
a folder below an unmounted `/Volumes/<name>`.

Usage: tools/install-external-target.py [--status | --remove] [--no-sccache]
  (no option)   write the files and create the folders; safe to run again
  --status      print what is set up, change nothing
  --remove      delete the generated files again (the folders on the external disk stay; clean-target.sh ages them out)
  --no-sccache  leave the compiler cache out
Environment: DOGR_LOCAL_CONFIG names the machine configuration, as for the build queue (tools/dogr_config.py).

TEST:tools/test-install-external-target.py[InstallTests]
"""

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

from dogr_config import ConfigError, load_external_config


# Written into every target folder this tool makes; clean-target.sh only touches external folders that carry it.
MARKER = ".dogr-external-target"
# The first line of each generated cargo file: a file without it is somebody's own and is never overwritten.
HEADER = "# Written by tools/install-external-target.py (ignored by Git). Remove with --remove."
# How large the shared compiler cache may grow (owner's decision of 2026-12-08).
CACHE_SIZE = "30G"
# The port of this project's own sccache server. sccache keeps ONE background server per port and fixes its cache
# folder and size when the server starts, from the environment of whoever started it. Any `sccache --show-stats` typed
# in a plain shell starts a server on the default port 4226 with the default folder (found 2026-12-08: the builds then
# silently used `~/Library/Caches/Mozilla.sccache`, 10 GB), so cargo is pointed at a port of its own that only cargo
# (with the environment below) ever starts. Use the same port in `sccache --show-stats` (see --status).
SCCACHE_PORT = "4261"
# The optional backend checkout inside the clone (a git submodule with its own cargo workspace).
BACKEND_DIR = "dogr-backend"
# The nested library checkout (a separate cargo workspace); `status` looks for its generated config.
SHELL_DIR = "dogr-shell"


class Refusal(Exception):
    """The setup cannot be made safely; the message says why and what to do."""


def toml_string(text: str) -> str:
    """Quote a text as a TOML basic string.

    Args:
        text: The raw text, for example an absolute path.

    Returns:
        The text in double quotes with backslashes and quotes escaped. JSON strings are valid TOML basic strings.
    """
    return json.dumps(text)


# TEST:tools/test-install-external-target.py[InstallTests.test_target_names_differ_per_clone]
def target_name(worktree: Path) -> str:
    """Name the folder of one clone below `<root>/targets`.

    Args:
        worktree: The absolute path of the clone.

    Returns:
        The clone's folder name plus a short hash of its full path, so two clones that share a name (`source`, `main`)
        never share a target. Characters outside letters, digits, `.`, `_` and `-` become `_`.
    """
    real = worktree.resolve()
    digest = hashlib.sha256(str(real).encode("utf-8")).hexdigest()[:6]
    return f"{re.sub(r'[^A-Za-z0-9._-]', '_', real.name)}-{digest}"


# TEST:tools/test-install-external-target.py[InstallTests.test_volume_must_be_mounted]
def check_volume(root: Path) -> None:
    """Require a real mount for a root below `/Volumes`; a root elsewhere is a local disk and is allowed.

    The same checks as the build queue's `check_mount` (tools/build-external-macos.py), kept here because that file is
    an installed copy that must not depend on this one.

    Args:
        root: The absolute configured build root.

    Raises:
        Refusal: The volume is not mounted, or a path component is a symlink that could redirect onto another disk.
    """
    if len(root.parts) < 2 or root.parts[1] != "Volumes":
        return
    if len(root.parts) < 3:
        raise Refusal("build.root must be a folder on a mounted volume, not /Volumes itself")
    mount = Path(*root.parts[:3])
    current = mount
    if mount.is_symlink():
        raise Refusal(f"the volume path is a symlink: {mount}")
    for part in root.relative_to(mount).parts:
        current /= part
        if current.is_symlink():
            raise Refusal(f"a build.root path component is a symlink: {current}")
    try:
        info = subprocess.run(["diskutil", "info", "-plist", str(mount)], capture_output=True, check=True)
        reported = plistlib.loads(info.stdout)["MountPoint"]
        if not os.path.samefile(mount, reported):
            raise Refusal(f"the volume is not mounted at {mount}")
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, plistlib.InvalidFileException) as error:
        raise Refusal(f"cannot confirm the volume at {mount}: {error}") from error
    if not root.is_dir():
        raise Refusal(f"build.root does not exist on the volume: {root}")


# TEST:tools/test-install-external-target.py[InstallTests.test_local_file_names_target_and_cache]
def local_toml(target: Path, wrapper: str | None, cache: Path, zig_cache: Path) -> str:
    """Build the text of the clone's `.cargo/local.toml`.

    Args:
        target: The absolute target folder of this clone.
        wrapper: The absolute path of `sccache`, or `None` to leave the compiler cache out.
        cache: The shared `sccache` folder (`SCCACHE_DIR`).
        zig_cache: The shared Zig cache folder (`DOGR_ZIG_CACHE_DIR`, read by `crates/ghostty-sys/build.rs`).

    Returns:
        The file contents. The wrapper is given as an absolute path because an editor started from the Dock does not
        have Homebrew's folder on its PATH; the environment variables use `force = false` so a person's own win.
    """
    lines = [HEADER, "[build]", f"target-dir = {toml_string(str(target))}"]
    if wrapper:
        lines.append(f"rustc-wrapper = {toml_string(wrapper)}")
    lines += ["", "[env]", f"DOGR_ZIG_CACHE_DIR = {{ value = {toml_string(str(zig_cache))}, force = false }}"]
    if wrapper:
        lines += [
            f"SCCACHE_DIR = {{ value = {toml_string(str(cache))}, force = false }}",
            f"SCCACHE_CACHE_SIZE = {{ value = {toml_string(CACHE_SIZE)}, force = false }}",
            f"SCCACHE_SERVER_PORT = {{ value = {toml_string(SCCACHE_PORT)}, force = false }}",
        ]
    return "\n".join(lines) + "\n"


def shell_toml(target: Path) -> str:
    """Build the text of `dogr-shell/.cargo/config.toml`.

    Args:
        target: The absolute target folder of the library workspace (not the desktop's).

    Returns:
        The file contents. Only the target folder is set: the compiler cache and the rest come from the clone's own
        `.cargo/config.toml`, which cargo also reads for this nested folder.
    """
    return "\n".join([HEADER, "[build]", f"target-dir = {toml_string(str(target))}"]) + "\n"


def backend_toml(target: Path) -> str:
    """Build the text of `dogr-backend/.cargo/local.toml`.

    Args:
        target: The absolute target folder of the backend workspace (not the desktop's, not the library's).

    Returns:
        The file contents: the same single setting as the library's file. It goes into `local.toml` instead of
        `config.toml` because the backend's own tracked `.cargo/config.toml` includes it.
    """
    return shell_toml(target)


# TEST:tools/test-install-external-target.py[InstallTests.test_backend_only_with_the_include_line]
def backend_includes_local(config: Path) -> bool:
    """Tell whether the checked-out backend commit can take a target folder of its own.

    Args:
        config: The backend's tracked `.cargo/config.toml`.

    Returns:
        True when the file exists and has an uncommented top-level `include` that names `local.toml`; False for a
        missing file or an older commit (cargo would then ignore the generated file).
    """
    if not config.is_file():
        return False
    return re.search(r"^include\s*=.*\blocal\.toml\b", config.read_text(encoding="utf-8"), re.MULTILINE) is not None


def write_generated(path: Path, text: str) -> None:
    """Write one generated cargo file, never replacing a file that is not ours.

    Args:
        path: The file to write.
        text: Its new contents.

    Raises:
        Refusal: The file exists and does not start with [`HEADER`].
    """
    if path.exists() and not path.read_text(encoding="utf-8").startswith(HEADER):
        raise Refusal(f"{path} exists and was not written by this tool; move it away first")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def make_target_folder(folder: Path, worktree: Path) -> None:
    """Create a target folder and mark it as this clone's.

    Args:
        folder: `<root>/targets/<name>`.
        worktree: The clone it belongs to.

    Raises:
        Refusal: The folder already belongs to a different clone (two clones hashed to one name).
    """
    marker = folder / MARKER
    if marker.exists() and marker.read_text(encoding="utf-8").strip() != str(worktree.resolve()):
        raise Refusal(f"{folder} belongs to another clone: {marker.read_text(encoding='utf-8').strip()}")
    folder.mkdir(parents=True, exist_ok=True)
    marker.write_text(f"{worktree.resolve()}\n", encoding="utf-8")


def hide_from_library_git(shell: Path, relative: str) -> None:
    """Keep a generated file out of `git status` of the library checkout, without touching its tracked files.

    Args:
        shell: A nested checkout inside the clone (`dogr-shell` or `dogr-backend`).
        relative: The file's path inside it, for example `.cargo/config.toml`.
    """
    found = subprocess.run(["git", "-C", str(shell), "rev-parse", "--git-path", "info/exclude"],
                           capture_output=True, text=True, check=False)
    if found.returncode != 0:
        return
    exclude = Path(found.stdout.strip())
    if not exclude.is_absolute():
        exclude = shell / exclude
    line = f"/{relative}"
    current = exclude.read_text(encoding="utf-8") if exclude.exists() else ""
    if line not in current.splitlines():
        exclude.parent.mkdir(parents=True, exist_ok=True)
        exclude.write_text(current + ("" if current.endswith("\n") or not current else "\n") + line + "\n",
                           encoding="utf-8")


# TEST:tools/test-install-external-target.py[InstallTests.test_install_sets_up_both_workspaces,
#      InstallTests.test_backend_only_with_the_include_line, InstallTests.test_cargo_builds_outside_the_clone]
def install(worktree: Path, root: Path, wrapper: str | None) -> list[str]:
    """Set the clone up: folders on the external disk and the generated cargo files.

    The library and the backend checkouts are separate cargo workspaces nested in the clone; each gets a target folder
    of its own, or cargo (which also reads the outer folder's `.cargo` settings) would build it into the desktop's.
    The backend is optional and is only set up when its checked-out commit includes `local.toml` (see
    [`backend_includes_local`]).

    Args:
        worktree: The clone to set up.
        root: The configured build root.
        wrapper: The absolute path of `sccache`, or `None` for no compiler cache.

    Returns:
        Human-readable lines about what was done.

    Raises:
        Refusal: The disk is not usable, a file is not ours, or the folder belongs to another clone.
    """
    check_volume(root)
    name = target_name(worktree)
    target = root / "targets" / name
    shell_target = root / "targets" / f"{name}-dogr-shell"
    cache = root / "sccache"
    zig_cache = root / "zig-cache"
    # Check every file first so a refusal leaves nothing half done.
    local = worktree / ".cargo" / "local.toml"
    shell = worktree / "dogr-shell"
    shell_config = shell / ".cargo" / "config.toml"
    backend = worktree / BACKEND_DIR
    backend_target = root / "targets" / f"{name}-{BACKEND_DIR}"
    backend_local = backend / ".cargo" / "local.toml"
    backend_ready = backend_includes_local(backend / ".cargo" / "config.toml")
    ours = (local, shell_config, backend_local) if backend_ready else (local, shell_config)
    for path in ours:
        if path.exists() and not path.read_text(encoding="utf-8").startswith(HEADER):
            raise Refusal(f"{path} exists and was not written by this tool; move it away first")
    make_target_folder(target, worktree)
    if wrapper:
        cache.mkdir(parents=True, exist_ok=True)
    zig_cache.mkdir(parents=True, exist_ok=True)
    write_generated(local, local_toml(target, wrapper, cache, zig_cache))
    done = [f"target folder: {target}", f"wrote {local}"]
    if shell.is_dir():
        make_target_folder(shell_target, worktree)
        write_generated(shell_config, shell_toml(shell_target))
        hide_from_library_git(shell, ".cargo/config.toml")
        done += [f"library target folder: {shell_target}", f"wrote {shell_config}"]
    if backend_ready:
        make_target_folder(backend_target, worktree)
        write_generated(backend_local, backend_toml(backend_target))
        hide_from_library_git(backend, ".cargo/local.toml")
        done += [f"backend target folder: {backend_target}", f"wrote {backend_local}"]
    elif (backend / ".cargo" / "config.toml").is_file():
        # An older backend commit would ignore the file, so say why nothing was written instead of looking safe.
        done.append(f"warning: {backend}/.cargo/config.toml does not include local.toml (an older commit), so a build "
                    f"there would share the desktop's target folder; check out a newer dogr-backend commit first")
    done.append(f"compiler cache: {cache} ({CACHE_SIZE})" if wrapper else "compiler cache: not used")
    done.append(f"Zig cache: {zig_cache}")
    if (worktree / "target").exists():
        done.append(f"note: the old {worktree / 'target'} is no longer used; delete it to free the internal disk")
    return done


# TEST:tools/test-install-external-target.py[InstallTests.test_remove_deletes_only_our_files]
def remove(worktree: Path) -> list[str]:
    """Delete the generated cargo files; the folders on the external disk stay.

    Args:
        worktree: The clone to restore.

    Returns:
        Human-readable lines about what was removed or skipped.
    """
    done = []
    for path in (worktree / ".cargo" / "local.toml", worktree / "dogr-shell" / ".cargo" / "config.toml",
                 worktree / BACKEND_DIR / ".cargo" / "local.toml"):
        if not path.exists():
            continue
        if path.read_text(encoding="utf-8").startswith(HEADER):
            path.unlink()
            done.append(f"removed {path}")
        else:
            done.append(f"left {path}: not written by this tool")
    return done or ["nothing to remove"]


def status(worktree: Path) -> list[str]:
    """Describe the current setup without changing anything.

    Args:
        worktree: The clone to look at.

    Returns:
        Human-readable lines: for the desktop, the library and the backend, where the target goes and whether an
        old in-tree `target/` is still here (it is no longer used once the external folder is set up).
    """
    local = worktree / ".cargo" / "local.toml"
    lines = [f"{local}: " + ("present" if local.exists() else "missing (this clone builds into its own target/)")]
    if local.exists():
        lines += [line for line in local.read_text(encoding="utf-8").splitlines() if line.startswith(("target-dir", "rustc-wrapper"))]
    if (worktree / "target").exists():
        lines.append(f"an internal {worktree / 'target'} exists")
    # The library checkout is its own cargo workspace with a generated, Git-hidden `.cargo/config.toml`. It was missing
    # from this report, which made a correctly set up library look as if it still built on the internal disk.
    shell = worktree / SHELL_DIR
    if shell.is_dir():
        shell_config = shell / ".cargo" / "config.toml"
        if shell_config.exists():
            lines.append(f"{shell_config}: present")
            lines += [line for line in shell_config.read_text(encoding="utf-8").splitlines()
                      if line.startswith("target-dir")]
        else:
            lines.append(f"{shell_config}: missing (the library builds into its own target/)")
        if (shell / "target").exists():
            lines.append(f"an internal {shell / 'target'} exists")
    backend = worktree / BACKEND_DIR
    if backend.is_dir() and (backend / ".cargo" / "config.toml").is_file():
        backend_local = backend / ".cargo" / "local.toml"
        if (backend / "target").exists():
            lines.append(f"an internal {backend / 'target'} exists")
        if backend_local.exists():
            lines.append(f"{backend_local}: present")
            lines += [line for line in backend_local.read_text(encoding="utf-8").splitlines()
                      if line.startswith("target-dir")]
        elif backend_includes_local(backend / ".cargo" / "config.toml"):
            lines.append(f"{backend_local}: missing (the backend builds into the desktop's target folder)")
        else:
            lines.append(f"{backend}: its commit has no local.toml include (older commit)")
    if local.exists() and "SCCACHE_SERVER_PORT" in local.read_text(encoding="utf-8"):
        # The statistics of the right server need the same port; a bare `sccache --show-stats` asks another one.
        lines.append(f"cache statistics: SCCACHE_SERVER_PORT={SCCACHE_PORT} sccache --show-stats")
    return lines


def main(argv: list[str] | None = None) -> int:
    """Run the command line.

    Args:
        argv: Arguments without the program name; `None` reads `sys.argv`.

    Returns:
        The process exit code: 0 on success, 1 when the setup was refused, 2 for a configuration problem.
    """
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--status", action="store_true", help="print the current setup only")
    mode.add_argument("--remove", action="store_true", help="delete the generated cargo files")
    parser.add_argument("--no-sccache", action="store_true", help="leave the compiler cache out")
    args = parser.parse_args(argv)
    worktree = Path(__file__).resolve().parent.parent
    try:
        if args.status:
            lines = status(worktree)
        elif args.remove:
            lines = remove(worktree)
        else:
            root = load_external_config(worktree).root
            wrapper = None if args.no_sccache else shutil.which("sccache")
            lines = install(worktree, root, wrapper)
            if wrapper is None and not args.no_sccache:
                lines.append("note: sccache is not installed (brew install sccache), then run this again")
    except ConfigError as error:
        print(f"install-external-target: {error}", file=sys.stderr)
        return 2
    except Refusal as error:
        print(f"install-external-target: {error}", file=sys.stderr)
        return 1
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    sys.exit(main())
