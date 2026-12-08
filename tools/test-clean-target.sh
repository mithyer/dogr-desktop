#!/bin/sh
# test-clean-target.sh - tests of tools/clean-target.sh on fake cargo target directories.
#
# Everything happens in a scratch folder under $TMPDIR and one /tmp/dogr-clean-test-<pid>/ folder (for the scratch
# rule); nothing outside of them is read or written. Run: sh tools/test-clean-target.sh
# TEST:tools/clean-target.sh

set -u

HERE=$(cd "$(dirname "$0")" && pwd -P)
SCRIPT="$HERE/clean-target.sh"
SIGNATURE="Signature: 8a477f597d28d172789f06886806bc55"

WORK=$(mktemp -d "${TMPDIR:-/tmp}/clean-target-test.XXXXXX") || exit 1
SCRATCH="/tmp/dogr-clean-test-$$"
SLEEPER=""
PASS=0
FAIL=0

cleanup() {
    [ -n "$SLEEPER" ] && kill "$SLEEPER" 2>/dev/null
    rm -rf "$WORK" "$SCRATCH"
}
trap cleanup EXIT INT TERM

# Parameters: $1 description, $2 "yes" when the condition below held. Counts and prints one result line.
check() {
    if [ "$2" = "yes" ]; then
        PASS=$((PASS + 1))
        echo "ok   - $1"
    else
        FAIL=$((FAIL + 1))
        echo "FAIL - $1"
    fi
}

# Parameter $1: a path. Prints "yes" when it exists.
exists() { [ -e "$1" ] && echo yes || echo no; }

# Parameter $1: a number of days. Prints a `touch -t` stamp that many days in the past (BSD or GNU date).
stamp_days_ago() {
    date -v-"$1"d +%Y%m%d%H%M 2>/dev/null || date -d "$1 days ago" +%Y%m%d%H%M
}

# Parameters: $1 workspace dir, $2 age in days of every file, $3 size in MB of deps, $4 MB of incremental,
# $5 MB of rust-analyzer. Builds a fake but valid cargo workspace with its target directory.
make_ws() {
    mkdir -p "$1/target/debug/deps" "$1/target/debug/incremental" "$1/target/rust-analyzer"
    printf '[package]\nname = "fake"\n' >"$1/Cargo.toml"
    printf '%s\n# fake\n' "$SIGNATURE" >"$1/target/CACHEDIR.TAG"
    [ "$3" -gt 0 ] && dd if=/dev/zero of="$1/target/debug/deps/blob" bs=1048576 count="$3" 2>/dev/null
    [ "$4" -gt 0 ] && dd if=/dev/zero of="$1/target/debug/incremental/blob" bs=1048576 count="$4" 2>/dev/null
    [ "$5" -gt 0 ] && dd if=/dev/zero of="$1/target/rust-analyzer/blob" bs=1048576 count="$5" 2>/dev/null
    find "$1/target" -exec touch -t "$(stamp_days_ago "$2")" {} +
}

# Runs the script with the given options; prints its output into $WORK/out. --no-default-roots is always added:
# a test must never look at the real workspace or at the real /tmp/dogr-* scratch projects.
run() {
    CLEAN_TARGET_BUSY_PROCS=${BUSY_FOR_TEST:-dogr-no-such-process} sh "$SCRIPT" --no-default-roots "$@" >"$WORK/out" 2>&1
}

# Process names the script treats as "a build is running" during run(); a name nobody uses unless a test sets it,
# so a real cargo build on this Mac cannot disturb the tests.
BUSY_FOR_TEST=""

# --- 1. dry run never deletes ----------------------------------------------------------------------------------
make_ws "$WORK/a" 30 2 0 0
run --root "$WORK/a"
check "dry run keeps a stale target" "$(exists "$WORK/a/target")"
check "dry run says what it would do" "$(grep -q 'remove whole target' "$WORK/out" && echo yes || echo no)"

# --- 2. stale removed, fresh kept, only with --apply -----------------------------------------------------------
make_ws "$WORK/stale" 20 2 0 0
make_ws "$WORK/fresh" 1 2 0 0
run --apply --root "$WORK/stale" --root "$WORK/fresh"
check "stale target (20 days, limit 14) is removed" "$([ -e "$WORK/stale/target" ] && echo no || echo yes)"
check "fresh target (1 day) is kept" "$(exists "$WORK/fresh/target")"
check "the sources next to a removed target stay" "$(exists "$WORK/stale/Cargo.toml")"

# --- 3. refusals ------------------------------------------------------------------------------------------------
mkdir -p "$WORK/notcargo/target"
printf '[package]\n' >"$WORK/notcargo/Cargo.toml"
dd if=/dev/zero of="$WORK/notcargo/target/blob" bs=1048576 count=1 2>/dev/null
find "$WORK/notcargo/target" -exec touch -t "$(stamp_days_ago 60)" {} +
run --apply --root "$WORK/notcargo"
check "a target without CACHEDIR.TAG is refused" "$(exists "$WORK/notcargo/target/blob")"

make_ws "$WORK/nomanifest" 60 1 0 0
rm "$WORK/nomanifest/Cargo.toml"
run --apply --root "$WORK/nomanifest"
check "a target without Cargo.toml next to it is refused" "$(exists "$WORK/nomanifest/target")"

make_ws "$WORK/real" 60 1 0 0
mkdir -p "$WORK/linkws"
printf '[package]\n' >"$WORK/linkws/Cargo.toml"
ln -s "$WORK/real/target" "$WORK/linkws/target"
run --apply --root "$WORK/linkws"
check "a symlinked target is refused" "$(exists "$WORK/real/target/CACHEDIR.TAG")"

# --- 4. size limit ladder ---------------------------------------------------------------------------------------
# 3 MB deps + 3 MB incremental + 3 MB rust-analyzer, fresh (1 day old).
make_ws "$WORK/b" 2 3 3 3
run --apply --max-mb 8 --root "$WORK/b"
check "over the limit: incremental goes first" "$([ -e "$WORK/b/target/debug/incremental" ] && echo no || echo yes)"
check "over the limit: rust-analyzer stays when that was enough" "$(exists "$WORK/b/target/rust-analyzer")"

make_ws "$WORK/c" 2 3 3 3
run --apply --max-mb 4 --root "$WORK/c"
check "needs more: rust-analyzer goes second" "$([ -e "$WORK/c/target/rust-analyzer" ] && echo no || echo yes)"
check "needs more: deps stay while the limit is met" "$(exists "$WORK/c/target/debug/deps/blob")"

make_ws "$WORK/d" 3 3 3 3
run --apply --max-mb 1 --root "$WORK/d"
check "still over and idle for days: the whole target goes" "$([ -e "$WORK/d/target" ] && echo no || echo yes)"

# A target that changed today must not be removed whole, only trimmed (HOT_DAYS = 1; age 0 = now).
make_ws "$WORK/e" 0 3 3 3
touch "$WORK/e/target/debug/deps/blob"
run --apply --max-mb 1 --root "$WORK/e"
check "still over but changed today: whole target kept" "$(exists "$WORK/e/target/debug/deps/blob")"
check "still over but changed today: caches were trimmed" "$([ -e "$WORK/e/target/debug/incremental" ] && echo no || echo yes)"

# --- 5. dry run prints the same plan as apply -------------------------------------------------------------------
make_ws "$WORK/f" 2 3 3 3
run --max-mb 4 --root "$WORK/f"
check "dry run of the size rule deletes nothing" "$(exists "$WORK/f/target/debug/incremental/blob")"
check "dry run of the size rule names the steps" "$(grep -q 'incremental' "$WORK/out" && grep -q 'rust-analyzer' "$WORK/out" && echo yes || echo no)"

# --- 6. scratch folders use the short limit ---------------------------------------------------------------------
make_ws "$SCRATCH" 5 1 0 0
make_ws "$WORK/g" 5 1 0 0
run --apply --root "$SCRATCH" --root "$WORK/g"
check "a /tmp/dogr-* scratch target idle for 5 days (limit 3) is removed" "$([ -e "$SCRATCH/target" ] && echo no || echo yes)"
check "the same age in a normal workspace (limit 14) is kept" "$(exists "$WORK/g/target")"

# --- 7. a running build stops --apply ---------------------------------------------------------------------------
make_ws "$WORK/h" 60 1 0 0
sleep 60 &
SLEEPER=$!
BUSY_FOR_TEST='sleep'
run --apply --root "$WORK/h"
check "nothing is removed while a build runs" "$(exists "$WORK/h/target")"
check "the run ends quietly with exit 0" "$(CLEAN_TARGET_BUSY_PROCS="sleep" sh "$SCRIPT" --no-default-roots --apply --root "$WORK/h" >/dev/null 2>&1 && echo yes || echo no)"
kill "$SLEEPER" 2>/dev/null
SLEEPER=""
BUSY_FOR_TEST=""

# --- 8. --scan finds targets below a folder ---------------------------------------------------------------------
mkdir -p "$WORK/many"
make_ws "$WORK/many/one" 40 1 0 0
make_ws "$WORK/many/two/inner" 1 1 0 0
run --apply --scan "$WORK/many"
check "--scan removes the stale one" "$([ -e "$WORK/many/one/target" ] && echo no || echo yes)"
check "--scan keeps the fresh one" "$(exists "$WORK/many/two/inner/target")"

# --- 8b. external targets (tools/install-external-target.py) ---------------------------------------------------
# Parameters: $1 folder, $2 age in days, $3 MB of deps, $4 "marked" for the installer's marker. A fake external target.
make_external() {
    mkdir -p "$1/debug/deps" "$1/debug/incremental"
    printf '%s\n# fake\n' "$SIGNATURE" >"$1/CACHEDIR.TAG"
    [ "$3" -gt 0 ] && dd if=/dev/zero of="$1/debug/deps/blob" bs=1048576 count="$3" 2>/dev/null
    [ "$4" = "marked" ] && printf '/somewhere/clone\n' >"$1/.dogr-external-target"
    find "$1" -exec touch -t "$(stamp_days_ago "$2")" {} +
}
mkdir -p "$WORK/ext"
make_external "$WORK/ext/old-clone" 40 2 marked
make_external "$WORK/ext/busy-clone" 1 2 marked
make_external "$WORK/ext/unmarked" 40 2 plain
run --apply --external "$WORK/ext"
check "an external target idle for 40 days is removed" "$([ -e "$WORK/ext/old-clone" ] && echo no || echo yes)"
check "a recent external target is kept" "$(exists "$WORK/ext/busy-clone")"
check "a folder without the installer's marker is never touched" "$(exists "$WORK/ext/unmarked/debug/deps/blob")"

make_external "$WORK/ext/link-target" 40 1 marked
mkdir -p "$WORK/extlinks"
ln -s "$WORK/ext/link-target" "$WORK/extlinks/clone"
run --apply --external "$WORK/extlinks"
check "a symlinked external target is refused" "$(exists "$WORK/ext/link-target/debug/deps/blob")"

# The external limit is its own: 3 MB of deps + 3 MB of incremental is under 12 GB but over a 4 MB external limit.
make_external "$WORK/ext/big" 2 3 marked
dd if=/dev/zero of="$WORK/ext/big/debug/incremental/blob" bs=1048576 count=3 2>/dev/null
find "$WORK/ext/big" -exec touch -t "$(stamp_days_ago 2)" {} +
run --apply --external "$WORK/ext" --external-max-mb 4
check "over the external limit: incremental goes first" "$([ -e "$WORK/ext/big/debug/incremental" ] && echo no || echo yes)"
check "over the external limit: deps stay once it fits" "$(exists "$WORK/ext/big/debug/deps/blob")"

# The default run finds the folder through the workspace's own `.cargo/local.toml` (a copy of the script in a fake
# workspace, so the real workspace is not looked at).
mkdir -p "$WORK/fakews/tools" "$WORK/fakews/.cargo" "$WORK/extdefault"
cp "$SCRIPT" "$WORK/fakews/tools/clean-target.sh"
printf '[build]\ntarget-dir = "%s/extdefault/fakews-abc123"\n' "$WORK" >"$WORK/fakews/.cargo/local.toml"
make_external "$WORK/extdefault/fakews-abc123" 1 1 marked
make_external "$WORK/extdefault/gone-clone-def456" 40 1 marked
CLEAN_TARGET_BUSY_PROCS=dogr-no-such-process sh "$WORK/fakews/tools/clean-target.sh" --apply >"$WORK/out" 2>&1
check "by default the folder named in .cargo/local.toml is looked through (orphan removed)" "$([ -e "$WORK/extdefault/gone-clone-def456" ] && echo no || echo yes)"
check "by default the current clone's external target is kept" "$(exists "$WORK/extdefault/fakews-abc123")"

# --- 9. option errors -------------------------------------------------------------------------------------------
sh "$SCRIPT" --no-default-roots --max-mb abc >/dev/null 2>&1
check "a non-number for --max-mb is a usage error (exit 2)" "$([ $? -eq 2 ] && echo yes || echo no)"
sh "$SCRIPT" --no-default-roots --bogus >/dev/null 2>&1
check "an unknown option is a usage error (exit 2)" "$([ $? -eq 2 ] && echo yes || echo no)"

# --- 10. the post-commit hook (tools/hooks/post-commit) ---------------------------------------------------------
HOOK="$HERE/hooks/post-commit"
REPO="$WORK/hookrepo"
mkdir -p "$REPO"
git -C "$REPO" init -q 2>/dev/null
# Parameters: the options of the hook run are in the environment of the caller. Runs the hook inside the fake repo.
# CLEAN_TARGET_HOOK_ARGS keeps the cleanup away from the real workspace and the real /tmp/dogr-* projects.
run_hook() {
    (cd "$REPO" && CLEAN_TARGET_HOOK_FOREGROUND=1 CLEAN_TARGET_BUSY_PROCS=${BUSY_FOR_TEST:-dogr-no-such-process} \
        CLEAN_TARGET_HOOK_ARGS="--no-default-roots --root $WORK/hook1 --root $WORK/hook2" sh "$HOOK")
}
make_ws "$WORK/hook1" 40 1 0 0
make_ws "$WORK/hook2" 40 1 0 0
run_hook
check "the hook removes a stale target on its first run" "$([ -e "$WORK/hook1/target" ] && echo no || echo yes)"
check "the hook leaves a log and a stamp in the git dir" "$([ -s "$REPO/.git/clean-target.log" ] && [ -f "$REPO/.git/clean-target.stamp" ] && echo yes || echo no)"
# The first run removed both; build a new stale one so the second run has something it could remove.
make_ws "$WORK/hook2" 40 1 0 0
run_hook
check "a second commit within the interval does nothing" "$(exists "$WORK/hook2/target")"
touch -t "$(stamp_days_ago 1)" "$REPO/.git/clean-target.stamp"
run_hook
check "after the interval the hook cleans again" "$([ -e "$WORK/hook2/target" ] && echo no || echo yes)"
# Cargo busy: the run must not use up the interval.
make_ws "$WORK/hook1" 40 1 0 0
rm -f "$REPO/.git/clean-target.stamp"
BUSY_FOR_TEST="sleep"
sleep 30 &
SLEEPER=$!
run_hook
BUSY_FOR_TEST=""
kill "$SLEEPER" 2>/dev/null
SLEEPER=""
check "a busy build leaves the target alone" "$(exists "$WORK/hook1/target")"
check "a busy build does not use up the interval (no stamp)" "$([ -f "$REPO/.git/clean-target.stamp" ] && echo no || echo yes)"
# A failing cleanup (bad option) must still let the commit through.
rm -f "$REPO/.git/clean-target.stamp"
if (cd "$REPO" && CLEAN_TARGET_HOOK_FOREGROUND=1 CLEAN_TARGET_HOOK_ARGS="--bogus" sh "$HOOK" >/dev/null 2>&1); then
    check "a failing cleanup does not fail the hook (exit 0)" yes
else
    check "a failing cleanup does not fail the hook (exit 0)" no
fi
# Detached mode: the hook returns at once and the work finishes in the background.
rm -f "$REPO/.git/clean-target.stamp"
(cd "$REPO" && CLEAN_TARGET_BUSY_PROCS=dogr-no-such-process \
    CLEAN_TARGET_HOOK_ARGS="--no-default-roots --root $WORK/hook1" sh "$HOOK" >/dev/null 2>&1)
_n=0
while [ -e "$WORK/hook1/target" ] && [ "$_n" -lt 50 ]; do
    sleep 0.1
    _n=$((_n + 1))
done
check "the detached run removes the stale target in the background" "$([ -e "$WORK/hook1/target" ] && echo no || echo yes)"

echo "---"
echo "passed $PASS, failed $FAIL"
[ "$FAIL" -eq 0 ]
