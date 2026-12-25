#!/usr/bin/env python3
"""Check that the version of dgrm the app names is the version in the commit it installs.

Usage:
    tools/check-dgrm-pin.py            check the file as it is
    tools/check-dgrm-pin.py --staged   check it as it will be committed, and only when it is part of the commit

`crates/dogr-app/src/commander.rs` holds both: `DGRM_COMMIT`, whose `install.sh` installs dgrm, and `DGRM_VERSION`, which the
settings recommend and below which dgrm is updated before a commander starts. If the commit holds an older version than the one
named, every start of a commander would install again and still be too old. The version is read from `package.json` of that commit:
from the clone of dogr-pi-commander beside this repository, else from GitHub. The commit has to be pushed, because the installer is
downloaded from there. The exit code is 1 when something is wrong and 0 when it is right or cannot be looked up (a warning says so).
"""

import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FILE = "crates/dogr-app/src/commander.rs"
CLONE = os.path.join(os.path.dirname(ROOT), "dogr-pi-commander")
RAW = "https://raw.githubusercontent.com/mithyer/dogr-pi-commander/{}/package.json"

COMMIT_LINE = re.compile(r'^const DGRM_COMMIT: &str = "([0-9a-f]{40})";$', re.MULTILINE)
VERSION_LINE = re.compile(r'^pub const DGRM_VERSION: &str = "(\d+\.\d+\.\d+)";$', re.MULTILINE)


class Unknown(Exception):
    """The commit cannot be looked up now."""


def git(folder, *args):
    """Run git.

    Args:
        folder: the repository.
        args: the arguments.

    Returns:
        What it printed, or None when it failed.
    """
    # A hook runs with variables that name its own repository; they would win over the folder.
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    done = subprocess.run(["git", "-C", folder, *args], capture_output=True, text=True, env=env)
    return done.stdout if done.returncode == 0 else None


def package_of(commit, clone=CLONE):
    """Read package.json of a commit of dogr-pi-commander.

    Args:
        commit: the whole hash.
        clone: a clone to look into first.

    Returns:
        The text, or None when the commit is not on GitHub.

    Raises:
        Unknown: there is no clone that knows the commit, and GitHub does not answer.
    """
    if os.path.exists(os.path.join(clone, ".git")):
        text = git(clone, "show", f"{commit}:package.json")
        if text is not None:
            return text if (git(clone, "branch", "-r", "--contains", commit) or "").strip() else None
    try:
        with urllib.request.urlopen(RAW.format(commit), timeout=15) as answer:
            return answer.read().decode()
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return None
        raise Unknown(str(error)) from error
    except OSError as error:
        raise Unknown(str(error)) from error


def check(text, package=package_of):
    """Compare the two constants.

    Args:
        text: the contents of commander.rs.
        package: gives package.json of a commit, see `package_of`.

    Returns:
        What is wrong, or None.
    """
    commit, version = COMMIT_LINE.search(text), VERSION_LINE.search(text)
    if not commit or not version:
        return f"{FILE}: DGRM_COMMIT or DGRM_VERSION was not found"
    found = package(commit.group(1))
    if found is None:
        return f"dogr-pi-commander {commit.group(1)[:7]} is not on GitHub, so nobody can install it; push it first"
    there = json.loads(found).get("version")
    if there != version.group(1):
        return f"DGRM_VERSION is {version.group(1)}, but commit {commit.group(1)[:7]} holds dgrm {there}; move them together"
    return None


def main(args):
    """Run the check.

    Args:
        args: the command line.

    Returns:
        The exit code.
    """
    if args == ["--staged"]:
        if not (git(ROOT, "diff", "--cached", "--name-only", "--", FILE) or "").strip():
            return 0
        text = git(ROOT, "show", f":{FILE}") or ""
    elif not args:
        with open(os.path.join(ROOT, FILE), encoding="utf-8") as file:
            text = file.read()
    else:
        print(__doc__, file=sys.stderr)
        return 2
    try:
        problem = check(text)
    except Unknown as error:
        print(f"check-dgrm-pin: not checked, dogr-pi-commander cannot be reached: {error}", file=sys.stderr)
        return 0
    if problem:
        print(f"check-dgrm-pin: {problem}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
