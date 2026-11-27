#!/usr/bin/env python3
"""Enforce AGENTS.md rule 1 ("everything in this repository is English") on commits.

Usage:
    tools/check-english.py [--staged]      check the lines added to the index (default, used by pre-commit)
    tools/check-english.py --worktree      check lines added in the working tree, untracked files included
    tools/check-english.py --all           check every tracked file as it is now (a full audit)
    tools/check-english.py --msg FILE      check a commit message file (used by commit-msg)

What counts as an offence (Chinese, Japanese or Korean characters, and full-width punctuation):
    * code files (.rs .sh .py .toml .yml .yaml): the comment part of a line (`//`, `///`, `//!`, `/* */`, `#`).
      String literals are exempt, because the tests need real wide-character text (CJK, emoji) as data.
    * documents (.md, NOTICE, .txt): any such character on a line, because documents here have no data.
    * commit messages: any such character outside git's own `#` lines.
Only ADDED lines are inspected (except with --all), so an old line never blocks unrelated work; when you touch it you
translate it. Fonts, lock files, vendored code and binary files are never checked.
The script exits with 1 and prints every offending line.
"""
import os
import re
import subprocess
import sys

# Japanese kana, CJK ideographs and punctuation, Korean syllables, and full-width forms.
CJK = re.compile(r"[\u3000-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uac00-\ud7af\uff00-\uffef]")
# Files whose comments are checked (their string literals are not).
CODE_SUFFIXES = (".rs", ".sh", ".py", ".toml", ".yml", ".yaml")
# Files that are plain documents: every line is checked.
DOC_SUFFIXES = (".md", ".txt")
DOC_NAMES = ("NOTICE",)
# Paths that are never checked: third-party code, generated files, fonts.
SKIP_PARTS = ("/vendor/", "/target/", "/assets/fonts/")
# A line that is entirely a comment.
COMMENT_LINE = re.compile(r"^\s*(//|/\*|\*|#)")
# The start of a trailing comment: ` // ...` everywhere, ` # ...` for shell, Python, TOML and YAML.
TRAILING_SLASH = re.compile(r"\s//\s?(.*)$")
TRAILING_HASH = re.compile(r"\s#\s?(.*)$")


def run(*args: str) -> str:
    """Run a git command and return its standard output.

    Args:
        *args: the command and its arguments.

    Returns:
        What the command printed to standard output.
    """
    return subprocess.run(args, capture_output=True, text=True, check=True).stdout


def comment_text(line: str, path: str) -> str | None:
    """Return the comment part of `line`, or None when the line has no comment.

    A trailing comment only counts when the code before it has balanced double quotes, which keeps
    URLs or test data that merely contain `//` or `#` out of the result.

    Args:
        line: one source line without its newline.
        path: the file it is from (decides whether `#` starts a comment).

    Returns:
        The comment text, or None.
    """
    if COMMENT_LINE.match(line):
        return line
    patterns = [TRAILING_SLASH]
    if path.endswith((".sh", ".py", ".toml", ".yml", ".yaml")):
        patterns.append(TRAILING_HASH)
    for pattern in patterns:
        match = pattern.search(line)
        if match and line[: match.start()].count('"') % 2 == 0:
            return match.group(1)
    return None


def kind(path: str) -> str | None:
    """Tell how a file is checked.

    Args:
        path: a repository-relative path.

    Returns:
        "code" (comments only), "doc" (every line), or None (never checked).
    """
    if any(part in "/" + path for part in SKIP_PARTS):
        return None
    if path.endswith(CODE_SUFFIXES):
        return "code"
    if path.endswith(DOC_SUFFIXES) or os.path.basename(path) in DOC_NAMES:
        return "doc"
    return None


def added_lines(diff: str) -> list[tuple[str, int, str]]:
    """Parse a zero-context unified diff into (path, line number, text) for every added line.

    Args:
        diff: the output of `git diff -U0`.

    Returns:
        One tuple per added line.
    """
    result: list[tuple[str, int, str]] = []
    path, number = "", 0
    for raw in diff.splitlines():
        if raw.startswith("+++ "):
            path = raw[6:] if raw.startswith("+++ b/") else ""
        elif raw.startswith("@@"):
            number = int(re.search(r"\+(\d+)", raw).group(1))
        elif raw.startswith("+") and not raw.startswith("+++"):
            result.append((path, number, raw[1:]))
            number += 1
    return result


def whole_files(paths: list[str]) -> list[tuple[str, int, str]]:
    """Every line of the given files (for files that have no diff yet, or for a full audit).

    Args:
        paths: repository-relative paths; unreadable and binary files are skipped.

    Returns:
        One tuple per line.
    """
    result: list[tuple[str, int, str]] = []
    for path in paths:
        if kind(path) is None:
            continue
        try:
            with open(path, encoding="utf-8") as handle:
                for number, text in enumerate(handle, 1):
                    result.append((path, number, text.rstrip("\n")))
        except (OSError, UnicodeDecodeError):
            continue
    return result


def check_code(lines: list[tuple[str, int, str]]) -> int:
    """Report lines that break the rule for their file kind.

    Args:
        lines: (path, line number, text) tuples.

    Returns:
        The number of offences (each is printed).
    """
    offences = 0
    for path, number, text in lines:
        how = kind(path)
        if how is None or not CJK.search(text):
            continue
        if how == "doc":
            where = text
        else:
            where = comment_text(text, path)
        if where is not None and CJK.search(where):
            what = "a document" if how == "doc" else "a comment"
            print(f"{path}:{number}: CJK text in {what}: {text.strip()[:100]}")
            offences += 1
    return offences


def check_message(path: str) -> int:
    """Report a commit message that contains CJK text outside git's own `#` lines.

    Args:
        path: the commit message file git passes to the commit-msg hook.

    Returns:
        The number of offending lines (each is printed).
    """
    offences = 0
    with open(path, encoding="utf-8") as handle:
        for number, text in enumerate(handle, 1):
            if text.startswith("#"):
                continue
            if CJK.search(text):
                print(f"commit message line {number}: CJK text: {text.strip()[:100]}")
                offences += 1
    return offences


def main(argv: list[str]) -> int:
    """Entry point.

    Args:
        argv: the command line, with the program name first.

    Returns:
        The process exit code: 0 clean, 1 offences, 2 bad usage.
    """
    mode = argv[1] if len(argv) > 1 else "--staged"
    if mode == "--msg" and len(argv) > 2:
        offences = check_message(argv[2])
    elif mode == "--worktree":
        diff = run("git", "diff", "HEAD", "-U0", "--no-color", "--no-ext-diff")
        others = run("git", "ls-files", "--others", "--exclude-standard").splitlines()
        offences = check_code(added_lines(diff) + whole_files(others))
    elif mode == "--all":
        offences = check_code(whole_files(run("git", "ls-files").splitlines()))
    elif mode == "--staged":
        diff = run("git", "diff", "--cached", "-U0", "--no-color", "--no-ext-diff")
        offences = check_code(added_lines(diff))
    else:
        print(__doc__)
        return 2
    if offences:
        print(f"\n{offences} offence(s): AGENTS.md rule 1 requires English comments, documents and commit messages.")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
