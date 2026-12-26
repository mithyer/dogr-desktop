#!/usr/bin/env python3
"""Check that the oldest dgrm the app accepts is a published version.

Usage:
    tools/check-dgrm-pin.py            check the file as it is
    tools/check-dgrm-pin.py --staged   check it as it will be committed, and only when it is part of the commit

`DGRM_OLDEST` in `crates/dogr-app/src/commander.rs` is the version below which dgrm is updated before a commander starts. The update
installs the highest version tag of dogr-pi-commander. If no tag were as high as `DGRM_OLDEST`, every start of a commander would
install again and still be too old, so its own tag `vX.Y.Z` has to be on GitHub. The exit code is 1 when something is wrong and 0
when it is right or cannot be looked up (a warning says so).
"""

import os
import re
import subprocess
import sys
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FILE = "crates/dogr-app/src/commander.rs"
# The list that `resources/commander-setup.sh` and `dgrm update` read, too.
REFS = "https://github.com/mithyer/dogr-pi-commander/info/refs?service=git-upload-pack"

OLDEST_LINE = re.compile(r'^pub const DGRM_OLDEST: &str = "(\d+\.\d+\.\d+)";$', re.MULTILINE)


class Unknown(Exception):
    """The tags cannot be looked up now."""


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


def published_refs():
    """Read the branches and tags of dogr-pi-commander from GitHub.

    Returns:
        The list as git gets it.

    Raises:
        Unknown: GitHub does not answer.
    """
    try:
        with urllib.request.urlopen(REFS, timeout=15) as answer:
            return answer.read().decode(errors="replace")
    except OSError as error:
        raise Unknown(str(error)) from error


def check(text, refs=published_refs):
    """Look for the tag of the oldest version.

    Args:
        text: the contents of commander.rs.
        refs: gives the branches and tags, see `published_refs`.

    Returns:
        What is wrong, or None.
    """
    oldest = OLDEST_LINE.search(text)
    if not oldest:
        return f"{FILE}: DGRM_OLDEST was not found"
    tag = f"v{oldest.group(1)}"
    if not re.search(rf" refs/tags/{re.escape(tag)}$", refs(), re.MULTILINE):
        return f"dogr-pi-commander has no tag {tag} on GitHub, so nobody can install that version; publish it first"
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
