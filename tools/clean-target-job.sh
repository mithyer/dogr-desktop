#!/bin/sh
# clean-target-job.sh - run tools/clean-target.sh every day by itself (macOS launchd; Linux and Windows follow later).
#
# Usage: tools/clean-target-job.sh <command> [clean-target options]
#   print      write the launchd job file to the terminal; installs nothing
#   install    write ~/Library/LaunchAgents/dev.dogr.desktop.clean-target.plist and load it
#              (the options after `install` are handed to clean-target.sh after --apply, for example
#              `install --max-mb 10240 --scan ~/Documents/projects`); running `install` again replaces the job
#   uninstall  unload the job and delete the job file (the log stays)
#   status     say whether the job is loaded and show the end of its log
#   run-now    start the job once, now
#
# The job runs every day at 10:30 (a Mac that sleeps then runs it after waking), at low priority, and writes
# ~/Library/Logs/dogr-desktop-clean-target.log (a few lines a day). It never runs while cargo is building: that
# check is inside clean-target.sh. To remove everything this file ever did: `uninstall`, then delete the log.
# TEST:tools/test-clean-target.sh[plist]

set -u

LABEL="dev.dogr.desktop.clean-target"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LOG="$HOME/Library/Logs/dogr-desktop-clean-target.log"
HERE=$(cd "$(dirname "$0")" && pwd -P)
CLEAN="$HERE/clean-target.sh"

die() {
    echo "clean-target-job: $*" >&2
    exit 2
}

# Parameter $1: text. Prints it with the three characters XML cares about escaped.
xml() {
    printf '%s' "$1" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g'
}

# Parameters: the extra clean-target options. Prints the launchd job file.
print_plist() {
    cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$LABEL</string>
    <key>ProgramArguments</key>
    <array>
        <string>/bin/sh</string>
        <string>$(xml "$CLEAN")</string>
        <string>--apply</string>
EOF
    for _a in "$@"; do
        printf '        <string>%s</string>\n' "$(xml "$_a")"
    done
    cat <<EOF
    </array>
    <key>StartCalendarInterval</key>
    <dict>
        <key>Hour</key>
        <integer>10</integer>
        <key>Minute</key>
        <integer>30</integer>
    </dict>
    <key>EnvironmentVariables</key>
    <dict>
        <key>PATH</key>
        <string>/usr/bin:/bin:/usr/sbin:/sbin</string>
    </dict>
    <key>StandardOutPath</key>
    <string>$(xml "$LOG")</string>
    <key>StandardErrorPath</key>
    <string>$(xml "$LOG")</string>
    <key>ProcessType</key>
    <string>Background</string>
    <key>LowPriorityIO</key>
    <true/>
    <key>Nice</key>
    <integer>10</integer>
</dict>
</plist>
EOF
}

# Stops with a message unless this is macOS: the other systems get their own job type later.
need_macos() {
    [ "$(uname -s)" = "Darwin" ] || die "only macOS (launchd) is supported for now; on Linux use a systemd timer or cron that runs: sh $CLEAN --apply"
}

# Unloads the job when it is loaded; a job that is not loaded is not an error.
unload() {
    launchctl bootout "gui/$(id -u)/$LABEL" >/dev/null 2>&1
    return 0
}

[ $# -ge 1 ] || die "usage: $0 print|install|uninstall|status|run-now [clean-target options]"
_cmd=$1
shift

case "$_cmd" in
    print)
        print_plist "$@"
        ;;
    install)
        need_macos
        mkdir -p "$(dirname "$PLIST")" "$(dirname "$LOG")"
        print_plist "$@" >"$PLIST"
        plutil -lint "$PLIST" >/dev/null || die "the job file is not valid, see $PLIST"
        unload
        launchctl bootstrap "gui/$(id -u)" "$PLIST" || die "launchctl could not load $PLIST"
        echo "installed: $PLIST (daily 10:30, log $LOG)"
        ;;
    uninstall)
        need_macos
        unload
        rm -f "$PLIST"
        echo "uninstalled (the log $LOG was kept)"
        ;;
    status)
        need_macos
        if launchctl print "gui/$(id -u)/$LABEL" >/dev/null 2>&1; then
            echo "loaded: $LABEL"
            launchctl print "gui/$(id -u)/$LABEL" | grep -E "state =|last exit code|runs =" | sed 's/^[[:space:]]*/  /'
        else
            echo "not loaded: $LABEL"
        fi
        [ -f "$LOG" ] && { echo "log tail ($LOG):"; tail -n 8 "$LOG" | sed 's/^/  /'; }
        ;;
    run-now)
        need_macos
        launchctl kickstart "gui/$(id -u)/$LABEL" || die "the job is not loaded (run install first)"
        ;;
    *)
        die "unknown command '$_cmd'"
        ;;
esac
