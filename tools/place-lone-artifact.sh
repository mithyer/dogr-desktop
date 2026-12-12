#!/bin/sh
# Put a lone downloaded artifact into its target's folder.
#
# actions/download-artifact unpacks straight into the chosen folder when exactly ONE artifact exists, and into one
# sub-folder per artifact when there are several (its source: `artifacts.length === 1 ? resolvedPath : join(resolvedPath,
# artifact.name)`). tools/desktop-publish.py always reads `<folder>/<target>/` when a target is named by its full name,
# so a build of one platform failed in the publish job with "assets are missing or are symlinks" (2026-12-12, run
# 48917267981) while every build of several platforms worked. This script makes the one-artifact layout the same.
#
# Usage: place-lone-artifact.sh FOLDER TARGETS
#   FOLDER   the folder the artifacts were downloaded into
#   TARGETS  the comma-separated target names of the run (as the workflow's `prepare` job writes them)
# Exit status: 0 on success or when nothing needs doing, 1 on a wrong call or when FOLDER holds nothing.
# TEST:tools/test-desktop-publish.py[PlaceLoneArtifactTests]
set -eu

if [ "$#" -ne 2 ]; then
    echo "usage: place-lone-artifact.sh FOLDER TARGETS" >&2
    exit 1
fi
folder=$1
targets=$2

[ -d "$folder" ] || { echo "place-lone-artifact: $folder is not a folder" >&2; exit 1; }

case "$targets" in
    # Several targets: the action already made one folder per artifact.
    *,*) exit 0 ;;
    # A target name is a plain word; anything else would let a caller build a path out of the folder.
    '' | */* | .* | *[!A-Za-z0-9._-]*) echo "place-lone-artifact: bad target name" >&2; exit 1 ;;
esac

# The folder of the target is already there: either the action made it or this script ran before.
[ -d "$folder/$targets" ] && exit 0

# Nothing to move means the download failed in a way the action did not report; do not make an empty folder.
if [ -z "$(ls -A "$folder")" ]; then
    echo "place-lone-artifact: $folder is empty" >&2
    exit 1
fi

# Build the folder beside the files first and move into it by name, so the new folder never moves into itself.
staging="$folder/.place-lone-artifact"
mkdir "$staging"
for entry in "$folder"/* "$folder"/.[!.]*; do
    [ -e "$entry" ] || continue
    [ "$entry" = "$staging" ] && continue
    mv "$entry" "$staging/"
done
mv "$staging" "$folder/$targets"
