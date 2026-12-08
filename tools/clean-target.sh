#!/bin/sh
# clean-target.sh - remove stale or oversized cargo build output (`target/` directories).
#
# Why: a GPUI workspace builds to several GB per profile and the owner's disk is tight. Everything this script
# deletes is rebuilt by `cargo build` on the next run (a cold debug build of this workspace takes about 2 minutes).
#
# Rules, applied to every cargo target directory found (see AGENTS.md, "Build output"):
#   1. Stale:    no file in the target changed for STALE_DAYS (scratch spikes under /tmp/dogr-*: SCRATCH_DAYS)
#                -> the whole target is removed.
#   2. Too big:  the target is larger than MAX_MB -> remove, in this order and only until it fits:
#                a) every `incremental` directory (cheap to rebuild),
#                b) the `rust-analyzer` directory,
#                c) the whole target, but only if nothing in it changed during the last HOT_DAYS day(s).
#   3. Nothing is touched while cargo, rustc or clippy-driver runs (only with --apply).
#
# Safety: a directory is only ever removed when it is named `target`, is not a symlink, holds cargo's own
# CACHEDIR.TAG and has a `Cargo.toml` next to it. Default mode is a dry run; nothing is deleted without --apply.
#
# External targets (tools/install-external-target.py puts a clone's target on the external build disk): such a folder is
# `<root>/targets/<name>`, so it is neither named `target` nor next to a Cargo.toml. It is accepted instead when it is
# not a symlink, holds cargo's CACHEDIR.TAG and holds the marker file `.dogr-external-target` that the installer writes.
# The same rules 1 and 2 apply, with its own size limit (a debug and a release build with tests need more than 12 GB);
# folders of clones that no longer exist go by rule 1.
#
# Usage: tools/clean-target.sh [--apply] [--max-mb N] [--stale-days N] [--scratch-days N]
#                              [--root WORKSPACE_DIR]... [--scan DIR]... [--external DIR]... [--external-max-mb N]
#                              [--no-default-roots]
#   (no option)        dry run: print what would happen
#   --apply            really delete
#   --max-mb N         size limit per target in MB (default 12288 = 12 GB)
#   --stale-days N     idle days after which a workspace target goes (default 14)
#   --scratch-days N   idle days after which a /tmp/dogr-* scratch target goes (default 3)
#   --root DIR         one more workspace directory to check (its DIR/target); repeatable
#   --scan DIR         look for cargo targets up to 4 levels below DIR; repeatable (never done by default)
#   --external DIR     DIR holds one external target per folder (`<root>/targets`); repeatable
#   --external-max-mb N size limit per external target in MB (default 30720 = 30 GB)
#   --no-default-roots check only the folders given with --root / --scan (the tests need this)
# Default roots: the workspace this script lives in, every /tmp/dogr-*/ scratch project, and the folder of external
# targets that this workspace's `.cargo/local.toml` points into (when it has one).
# Environment: CLEAN_TARGET_BUSY_PROCS = process names that mean "a build is running"
#              (default "cargo rustc clippy-driver"; the tests change it).
# TEST:tools/test-clean-target.sh

set -u

# The first line cargo writes into the CACHEDIR.TAG of every target directory it creates.
SIGNATURE="Signature: 8a477f597d28d172789f06886806bc55"
STALE_DAYS=14
SCRATCH_DAYS=3
MAX_MB=12288
# The limit of one external target (see the header); the external disk is large, so it is more generous.
EXTERNAL_MAX_MB=30720
# The marker the installer writes into every external target folder.
EXTERNAL_MARKER=".dogr-external-target"
# A target that changed within this many days is "in use today": rule 2c leaves it alone.
HOT_DAYS=1
APPLY=0
# 0 = also check this workspace and the /tmp/dogr-* scratch projects; 1 = only what --root / --scan name.
NO_DEFAULTS=0
BUSY_PROCS=${CLEAN_TARGET_BUSY_PROCS:-"cargo rustc clippy-driver"}

# Folders given with --root / --scan, one per line (newline separated, filled by the option loop).
EXTRA_ROOTS=""
EXTRA_SCANS=""
# Folders given with --external (and the one found in .cargo/local.toml), one per line.
EXTRA_EXTERNALS=""

usage() {
    # Print the comment block at the top of this file (from the title line to the TEST line).
    sed -n '2,/^# TEST:/p' "$0" | sed 's/^# \{0,1\}//'
}

die() {
    echo "clean-target: $*" >&2
    exit 2
}

# Parameter: a value that must be a positive whole number. Exits with a usage error otherwise.
need_number() {
    case "$2" in
        '' | *[!0-9]*) die "$1 needs a whole number, got '$2'" ;;
    esac
}

while [ $# -gt 0 ]; do
    case "$1" in
        --apply) APPLY=1 ;;
        --max-mb) [ $# -ge 2 ] || die "--max-mb needs a value"; need_number "$1" "$2"; MAX_MB=$2; shift ;;
        --stale-days) [ $# -ge 2 ] || die "--stale-days needs a value"; need_number "$1" "$2"; STALE_DAYS=$2; shift ;;
        --scratch-days) [ $# -ge 2 ] || die "--scratch-days needs a value"; need_number "$1" "$2"; SCRATCH_DAYS=$2; shift ;;
        --root) [ $# -ge 2 ] || die "--root needs a directory"; EXTRA_ROOTS="$EXTRA_ROOTS
$2"; shift ;;
        --scan) [ $# -ge 2 ] || die "--scan needs a directory"; EXTRA_SCANS="$EXTRA_SCANS
$2"; shift ;;
        --external) [ $# -ge 2 ] || die "--external needs a directory"; EXTRA_EXTERNALS="$EXTRA_EXTERNALS
$2"; shift ;;
        --external-max-mb) [ $# -ge 2 ] || die "--external-max-mb needs a value"; need_number "$1" "$2"; EXTERNAL_MAX_MB=$2; shift ;;
        --no-default-roots) NO_DEFAULTS=1 ;;
        -h | --help) usage; exit 0 ;;
        *) die "unknown option '$1' (try --help)" ;;
    esac
    shift
done

# Parameter $1: a path. Prints its size in kilobytes (0 when it does not exist).
kb_of() {
    du -sk "$1" 2>/dev/null | awk '{print $1+0}' | head -n 1
}

# Parameter $1: kilobytes. Prints a short human size such as "7.1G" or "340M".
human() {
    awk -v kb="$1" 'BEGIN {
        if (kb >= 1048576) printf "%.1fG", kb / 1048576;
        else if (kb >= 1024) printf "%.0fM", kb / 1024;
        else printf "%dK", kb;
    }'
}

# Parameters: $1 directory, $2 days. Succeeds when some file below $1 changed less than $2 days ago.
# `-quit` stops at the first hit, so a busy target is answered at once; an idle one is walked completely.
changed_within() {
    [ -n "$(find "$1" -type f -mtime -"$2" -print -quit 2>/dev/null)" ]
}

# Parameter $1: a path. Prints why it is NOT a removable cargo target, or nothing when it is one.
# The four conditions are the safety net of this whole script; do not weaken them.
refusal_reason() {
    _t=$1
    [ -d "$_t" ] || { echo "not a directory"; return; }
    [ -L "$_t" ] && { echo "is a symlink"; return; }
    [ "$(basename "$_t")" = "target" ] || { echo "not named target"; return; }
    [ "$(head -n 1 "$_t/CACHEDIR.TAG" 2>/dev/null | tr -d '\r')" = "$SIGNATURE" ] || { echo "no cargo CACHEDIR.TAG"; return; }
    [ -f "$(dirname "$_t")/Cargo.toml" ] || { echo "no Cargo.toml next to it"; return; }
}

# Parameter $1: a path. Prints why it is NOT a removable external target, or nothing when it is one. The conditions
# replace "named target" and "Cargo.toml next to it" with the installer's marker; the rest of the safety net stays.
external_refusal_reason() {
    _t=$1
    [ -d "$_t" ] || { echo "not a directory"; return; }
    [ -L "$_t" ] && { echo "is a symlink"; return; }
    [ -f "$_t/$EXTERNAL_MARKER" ] || { echo "no $EXTERNAL_MARKER marker"; return; }
    [ "$(head -n 1 "$_t/CACHEDIR.TAG" 2>/dev/null | tr -d '\r')" = "$SIGNATURE" ] || { echo "no cargo CACHEDIR.TAG"; return; }
}

# Parameters: $1 the validated target, $2 a path inside it. Deletes it (only with --apply), refusing any path
# that is not the target itself or below it.
remove_inside() {
    case "$2" in
        "$1" | "$1"/*) ;;
        *) die "internal error: refusing to remove '$2' outside '$1'" ;;
    esac
    [ "$APPLY" -eq 1 ] && rm -rf "$2"
    return 0
}

# Total kilobytes that were (or, in a dry run, would be) freed by this run.
FREED_KB=0

# Parameters: $1 target directory (already validated), $2 "workspace", "scratch" or "external", $3 the size limit
# in MB (default: MAX_MB). Applies rules 1 and 2 to one target and prints one line per decision.
process_target() {
    _t=$1
    _kind=$2
    _label=$_kind
    _days=$STALE_DAYS
    [ "$_kind" = "scratch" ] && _days=$SCRATCH_DAYS
    _size=$(kb_of "$_t")
    _cap=$((${3:-$MAX_MB} * 1024))

    # Rule 1: stale target, remove it whole.
    if ! changed_within "$_t" "$_days"; then
        echo "[$_label] $_t  $(human "$_size")  idle >= ${_days}d  -> remove whole target"
        remove_inside "$_t" "$_t"
        FREED_KB=$((FREED_KB + _size))
        return
    fi

    if [ "$_size" -le "$_cap" ]; then
        echo "[$_label] $_t  $(human "$_size")  active  -> keep"
        return
    fi

    # Rule 2: over the limit. `_now` follows the planned size so a dry run prints what --apply would do.
    _now=$_size
    echo "[$_label] $_t  $(human "$_size")  over the limit of $(human "$_cap")"

    # 2a: incremental caches (any profile or target triple, up to three levels down). Split the list on newlines
    # only, so a path with a space stays in one piece.
    _saved_ifs=$IFS
    IFS='
'
    # shellcheck disable=SC2044 # IFS is a newline here on purpose, so a path with spaces stays whole
    for _inc in $(find "$_t" -maxdepth 3 -type d -name incremental 2>/dev/null); do
        [ "$_now" -le "$_cap" ] && break
        _k=$(kb_of "$_inc")
        echo "    remove $_inc  $(human "$_k")"
        remove_inside "$_t" "$_inc"
        _now=$((_now - _k))
        FREED_KB=$((FREED_KB + _k))
    done
    IFS=$_saved_ifs

    # 2b: the rust-analyzer build directory (rebuilt by the editor on demand).
    if [ "$_now" -gt "$_cap" ] && [ -d "$_t/rust-analyzer" ]; then
        _k=$(kb_of "$_t/rust-analyzer")
        echo "    remove $_t/rust-analyzer  $(human "$_k")"
        remove_inside "$_t" "$_t/rust-analyzer"
        _now=$((_now - _k))
        FREED_KB=$((FREED_KB + _k))
    fi

    # 2c: the whole target, unless it was in use today (then the limit is allowed to be exceeded once).
    if [ "$_now" -gt "$_cap" ]; then
        if changed_within "$_t" "$HOT_DAYS"; then
            echo "    still $(human "$_now"), but changed within ${HOT_DAYS}d -> kept for now"
        else
            echo "    still $(human "$_now") and idle >= ${HOT_DAYS}d -> remove whole target"
            remove_inside "$_t" "$_t"
            FREED_KB=$((FREED_KB + _now))
        fi
    fi
}

# Targets already handled in this run (physical paths, newline separated), so one path is never done twice.
SEEN=""

# Parameters: $1 a candidate target path, $2 "workspace", "scratch" or "external", $3 "explicit" when it was named by
# hand (a refusal is then reported; for a scan it stays silent). The "external" kind is checked by
# external_refusal_reason and has its own size limit.
consider() {
    _path=$(cd -P "$1" 2>/dev/null && pwd -P) || {
        [ "$3" = "explicit" ] && echo "[skip] $1  does not exist"
        return
    }
    case "$SEEN" in
        *"
$_path
"*) return ;;
    esac
    SEEN="$SEEN
$_path
"
    # A symlink was resolved by `cd -P` above, so check the original spelling for that case.
    if [ -L "$1" ]; then
        [ "$3" = "explicit" ] && echo "[skip] $1  is a symlink"
        return
    fi
    if [ "$2" = "external" ]; then
        _why=$(external_refusal_reason "$_path")
    else
        _why=$(refusal_reason "$_path")
    fi
    if [ -n "$_why" ]; then
        [ "$3" = "explicit" ] && echo "[skip] $_path  $_why"
        return
    fi
    if [ "$2" = "external" ]; then
        process_target "$_path" "$2" "$EXTERNAL_MAX_MB"
    else
        process_target "$_path" "$2"
    fi
}

# Scratch spikes live under /tmp/dogr-<name>/ (on macOS /tmp is /private/tmp); only that spelling gets the short limit.
kind_of() {
    case "$1" in
        /tmp/dogr-* | /private/tmp/dogr-*) echo scratch ;;
        *) echo workspace ;;
    esac
}

# Is a build running? With --apply this ends the run quietly (exit 0, so a scheduler does not report a failure).
for _p in $BUSY_PROCS; do
    if pgrep -x "$_p" >/dev/null 2>&1; then
        if [ "$APPLY" -eq 1 ]; then
            echo "clean-target: '$_p' is running, nothing was removed (try again later)"
            exit 0
        fi
        echo "clean-target: note: '$_p' is running; --apply would do nothing now"
    fi
done

[ "$APPLY" -eq 1 ] && echo "clean-target: applying" || echo "clean-target: dry run (add --apply to delete)"

if [ "$NO_DEFAULTS" -eq 0 ]; then
    # 1. the workspace this script belongs to
    _here=$(cd "$(dirname "$0")/.." && pwd -P)
    consider "$_here/target" "$(kind_of "$_here")" implicit

    # 2. every scratch project of the spikes
    for _d in /tmp/dogr-*/target; do
        [ -e "$_d" ] || continue
        consider "$_d" scratch implicit
    done

    # 3. the external targets beside the one this workspace's `.cargo/local.toml` names (every clone's folder is
    #    `<root>/targets/<name>`, so the parent of `target-dir` is the folder to look through)
    if [ -f "$_here/.cargo/local.toml" ]; then
        _td=$(sed -n 's/^target-dir *= *"\(.*\)"$/\1/p' "$_here/.cargo/local.toml" | head -n 1)
        if [ -n "$_td" ]; then
            EXTRA_EXTERNALS="$EXTRA_EXTERNALS
$(dirname "$_td")"
        fi
    fi
fi

# 4. folders named by hand
_oldifs=$IFS
IFS='
'
for _r in $EXTRA_ROOTS; do
    [ -n "$_r" ] || continue
    _abs=$(cd -P "$_r" 2>/dev/null && pwd -P) || _abs=$_r
    consider "$_r/target" "$(kind_of "$_abs")" explicit
done
for _s in $EXTRA_SCANS; do
    [ -n "$_s" ] || continue
    [ -d "$_s" ] || { echo "[skip] $_s  does not exist"; continue; }
    # -prune: never look inside a target (nested crates would double count)
    # shellcheck disable=SC2044 # IFS is a newline in this block (see above)
    for _c in $(find "$_s" -maxdepth 4 -type d -name target -prune 2>/dev/null); do
        _abs=$(cd -P "$_c/.." 2>/dev/null && pwd -P) || _abs=$_c
        consider "$_c" "$(kind_of "$_abs")" scan
    done
done
for _x in $EXTRA_EXTERNALS; do
    [ -n "$_x" ] || continue
    [ -d "$_x" ] || { echo "[skip] $_x  does not exist"; continue; }
    for _e in "$_x"/*; do
        [ -e "$_e" ] || continue
        consider "$_e" external implicit
    done
done
IFS=$_oldifs

if [ "$APPLY" -eq 1 ]; then
    echo "clean-target: freed $(human "$FREED_KB")"
else
    echo "clean-target: would free $(human "$FREED_KB")"
fi
