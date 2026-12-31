#!/bin/sh
# Low-level helper: wrap a debug or release build of dogr-app into a macOS app bundle with an icon.
# The entry point for "make a release" is tools/release-macos.py (checks, log, notifications, zip, install into
# /Applications); call this script directly only to look at the bundle step on its own.
# Result: target/package/Dogr.app (the build output folder, git-ignored; cleaned by tools/clean-target.sh like the rest).
# "target" is wherever cargo's target-dir points: with tools/install-external-target.py that is the external build disk.
# `--no-build` must find the binary in the same place a plain `cargo build` put it.
# The app is signed ad hoc (no developer account): it runs on the Mac that built it and on others after
# "Open anyway"; it is not notarised. The version is the one in crates/dogr-app/Cargo.toml (0.2.0 is shown as 0.2);
# the settings page also shows the git commit the build was made from (label written by crates/dogr-app/build.rs).
# Usage: tools/package-macos.sh [--debug] [--no-build] [--commit COMMIT] [--target TRIPLE] [--preview-build N]
# Without --debug it builds a release; --no-build wraps an existing binary. --commit pins and checks the checkout.
# --preview-build embeds DOGR_PREVIEW_BUILD=N when building and records DogrPreviewBuild in Info.plist.
# An explicit macOS target uses a separate target/package/<triple>/Dogr.app to preserve the host bundle.
# TEST:tools/test-package-macos.py[PackageTests.test_intel_target_has_a_separate_bundle]
# An installed copy can set DOGR_PACKAGE_WORKTREE to the checkout whose inputs and target it should use.
# DOGR_APP_ICON can select the icon snapshot when packaging an older checkout without its own resources.
# Build it from a clean working tree: with uncommitted changes the label ends with "+" when no commit is pinned.
# TEST:tools/test-package-macos.py
set -eu

cd "${DOGR_PACKAGE_WORKTREE:-$(dirname "$0")/..}"

build=1
profile=release
requested_commit=""
target_triple=""
preview_build=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --no-build) build=0 ;;
        --debug) profile=debug ;;
        --target)
            if [ "$#" -lt 2 ]; then
                echo "package-macos: --target needs a macOS target triple" >&2; exit 2
            fi
            case "$2" in
                aarch64-apple-darwin|x86_64-apple-darwin) target_triple=$2 ;;
                *) echo "package-macos: unsupported macOS target $2" >&2; exit 2 ;;
            esac
            shift ;;
        --commit)
            if [ "$#" -lt 2 ] || [ -z "$2" ]; then
                echo "package-macos: --commit needs a commit" >&2; exit 2
            fi
            requested_commit=$2
            shift ;;
        --preview-build)
            if [ "$#" -lt 2 ] || [ -z "$2" ]; then
                echo "package-macos: --preview-build needs a positive integer" >&2; exit 2
            fi
            case "$2" in
                [1-9]*)
                    case "$2" in
                        *[!0-9]*) echo "package-macos: --preview-build must be a positive integer" >&2; exit 2 ;;
                    esac ;;
                *) echo "package-macos: --preview-build must be a positive integer" >&2; exit 2 ;;
            esac
            preview_build=$2
            shift ;;
        *) echo "package-macos: unknown option $1" >&2; exit 2 ;;
    esac
    shift
done

if [ "$(uname -s)" != "Darwin" ]; then
    echo "package-macos: this script builds the macOS app and runs on macOS only" >&2
    exit 1
fi

# The version Cargo knows (first `version =` line of the app crate), shown without a trailing ".0" like the settings page.
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' crates/dogr-app/Cargo.toml | head -n 1)
case "$version" in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "package-macos: cannot read the version from crates/dogr-app/Cargo.toml" >&2; exit 1 ;;
esac
short=${version%.0}

# An explicit commit must name this exact clean checkout; otherwise a stale binary could be mislabeled.
if [ -n "$requested_commit" ]; then
    requested=$(git rev-parse --verify --end-of-options "$requested_commit^{commit}") || exit 1
    actual=$(git rev-parse --verify 'HEAD^{commit}') || exit 1
    if [ "$requested" != "$actual" ] || [ -n "$(git --no-optional-locks status --porcelain)" ]; then
        echo "package-macos: --commit does not match a clean checkout" >&2
        exit 1
    fi
    full_commit=$requested
    commit=$(git rev-parse --short=6 "$requested")
else
    # Without a pin, preserve the standalone helper's historical dirty-tree label.
    full_commit=$(git rev-parse --verify 'HEAD^{commit}' 2>/dev/null || echo "")
    commit=$(git rev-parse --short=6 HEAD 2>/dev/null || echo "")
    if [ -n "$commit" ] && [ -n "$(git --no-optional-locks status --porcelain 2>/dev/null)" ]; then
        commit="$commit+"
    fi
fi

if [ "$build" = 1 ]; then
    # Pin the compiled label as well as the bundle label when the caller supplies a commit.
    if [ -n "$requested_commit" ]; then
        export DOGR_GIT_COMMIT="$commit"
    fi
    # Embed the preview build number when requested so Settings and the updater match the preview feed.
    if [ -n "$preview_build" ]; then
        export DOGR_PREVIEW_BUILD="$preview_build"
    fi
    # Explicit cross targets keep Cargo's artifacts separate from the host build.
    if [ -n "$target_triple" ]; then
        if [ "$profile" = release ]; then
            cargo build --release --target "$target_triple" -p dogr-app
        else
            cargo build --target "$target_triple" -p dogr-app
        fi
    elif [ "$profile" = release ]; then
        cargo build --release -p dogr-app
    else
        cargo build -p dogr-app
    fi
fi
# The folder cargo writes to. It is `target/` unless this clone's `.cargo/local.toml` moved it to the external build disk
# (tools/install-external-target.py), so ask cargo instead of assuming. Without a usable cargo or manifest (the
# packager's own tests use a bare checkout) the historical `target` stays.
# TEST:tools/test-package-macos.py[PackageTests.test_moved_target_folder_is_found]
target_dir=target
if resolved=$(cargo metadata --no-deps --offline --format-version 1 2>/dev/null |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])' 2>/dev/null) && [ -n "$resolved" ]; then
    # Keep the short relative spelling for the usual folder, so messages and the queue's paths do not change.
    [ "$resolved" = "$(pwd -P)/target" ] || target_dir=$resolved
fi
binary="$target_dir/$profile/dogr-app"
if [ -n "$target_triple" ]; then
    binary="$target_dir/$target_triple/$profile/dogr-app"
fi
if [ ! -x "$binary" ]; then
    echo "package-macos: $binary is missing (run without --no-build)" >&2
    exit 1
fi
# In --no-build mode the checkout can be correct while the binary still came from a previous commit.
if [ -n "$requested_commit" ] && ! LC_ALL=C grep -a -F -q -- "$commit" "$binary"; then
    echo "package-macos: $binary does not contain the requested commit label $commit" >&2
    exit 1
fi

out="$target_dir/package"
if [ -n "$target_triple" ]; then
    out="$out/$target_triple"
fi
app="$out/Dogr.app"
rm -rf "$app" "$out/icon"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$out/icon"
cp "$binary" "$app/Contents/MacOS/dogr-app"

# The icon: the checked-in snapshot of the iOS pixel dog head on the macOS rounded-square shape. Older revisions
# can use an explicit compatibility snapshot, or the historical parent path when run without the queue.
if [ -n "${DOGR_APP_ICON:-}" ]; then
    master=$DOGR_APP_ICON
elif [ -d resources ]; then
    master="resources/app-icon.svg"
else
    master="../app-ios/Herdogr/Design/app-icon.svg"
fi
icon_name=""
if [ -f "$master" ] && command -v rsvg-convert >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
    {
        echo '<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">'
        echo '<defs><clipPath id="shape"><rect x="100" y="100" width="824" height="824" rx="185"/></clipPath></defs>'
        # 824 / 32 = 25.75: the master is drawn on a 32 by 32 grid. The clip sits on an outer group and the scaling on an
        # inner one: a clip path is measured in the coordinates of the element that uses it, scaling included.
        echo '<g clip-path="url(#shape)"><g transform="translate(100 100) scale(25.75)">'
        # The master's own content without its outer <svg> element: its first line is the opening tag, and the closing
        # tag sits at the end of the last line (after the </g> that closes the pixel group), so cut it by pattern.
        sed -e '1d' -e 's#</svg>[[:space:]]*$##' "$master"
        echo '</g></g></svg>'
    } > "$out/icon/wrapped.svg"
    rsvg-convert -w 1024 -h 1024 "$out/icon/wrapped.svg" -o "$out/icon/1024.png"
    set_dir="$out/icon/Dogr.iconset"
    mkdir -p "$set_dir"
    for size in 16 32 128 256 512; do
        sips -z "$size" "$size" "$out/icon/1024.png" --out "$set_dir/icon_${size}x${size}.png" >/dev/null
        double=$((size * 2))
        sips -z "$double" "$double" "$out/icon/1024.png" --out "$set_dir/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$set_dir" -o "$app/Contents/Resources/Dogr.icns"
    icon_name="Dogr"
else
    echo "package-macos: no icon (needs $master, rsvg-convert and iconutil)" >&2
fi

# Record the preview build number in Info.plist only for preview builds so release verification can check it.
preview_plist=""
shown_version="$short"
if [ -n "$preview_build" ]; then
    preview_plist="    <key>DogrPreviewBuild</key><string>$preview_build</string>"
    shown_version="$version-preview.$preview_build"
fi

# The bundle identifier is also the name of the settings folder (dev.dogr.desktop).
{
    cat <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Dogr</string>
    <key>CFBundleDisplayName</key><string>Dogr</string>
    <key>CFBundleIdentifier</key><string>dev.dogr.desktop</string>
    <key>CFBundleExecutable</key><string>dogr-app</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$short</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleIconFile</key><string>$icon_name</string>
    <key>DogrGitCommit</key><string>$commit</string>
    <key>DogrGitCommitFull</key><string>$full_commit</string>
    <key>DogrBuildProfile</key><string>$profile</string>
PLIST
    if [ -n "$preview_plist" ]; then
        printf '%s\n' "$preview_plist"
    fi
    cat <<PLIST
    <key>LSMinimumSystemVersion</key><string>12.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST
} > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >/dev/null

# Ad hoc signature: macOS on Apple Silicon refuses to run an unsigned program.
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"
echo "built $app (Dogr $shown_version, $profile, commit ${commit:-unknown})"
