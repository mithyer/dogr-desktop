#!/bin/sh
# Install the Zig compiler that builds libghostty (crates/ghostty-sys) inside this clone: tools/zig/.
# Why here and not through a package manager: libghostty-vt needs Zig 0.17, while another project on the same
# machine (herdr-app) may still need Zig 0.16, so the project carries its own copy. .cargo/config.toml points
# the ZIG variable at tools/zig/zig, so a plain `cargo build` finds it (a ZIG set in the shell wins).
# The download is checked against the SHA-256 that ziglang.org publishes for this exact version.
# Usage: tools/install-zig.sh          (does nothing when the right version is already there)
#        tools/install-zig.sh --force  (installs again)
# Windows: unpack the zip from https://ziglang.org/download/ into tools/zig by hand.
set -eu

# The version libghostty-vt asks for (vendor/ghostty/build.zig.zon: minimum_zig_version). Change it together with
# the checksums below, which come from https://ziglang.org/download/index.json.
VERSION=0.17.1

cd "$(dirname "$0")/.."
dest="tools/zig"

if [ "${1:-}" != "--force" ] && [ -x "$dest/zig" ] && [ "$("$dest/zig" version)" = "$VERSION" ]; then
    echo "Zig $VERSION is already installed in $dest"
    exit 0
fi

# Zig's names for the machine: CPU first, then the system.
case "$(uname -m)" in
    arm64 | aarch64) cpu=aarch64 ;;
    x86_64 | amd64) cpu=x86_64 ;;
    *) echo "install-zig: no Zig download for CPU $(uname -m)" >&2; exit 1 ;;
esac
case "$(uname -s)" in
    Darwin) os=macos ;;
    Linux) os=linux ;;
    *) echo "install-zig: unsupported system $(uname -s); see the note at the top of this script" >&2; exit 1 ;;
esac

case "$cpu-$os" in
    aarch64-macos) sha=75f1bc7a1e9852f17ec9a0c1895f767c4ec56d46bc8a834920eece1d0359dd8d ;;
    x86_64-macos) sha=9af07b20319fbd0c92ee46ad23e81d6a782b1aaea2cfb8dcbff35f1d2c7ddbb7 ;;
    aarch64-linux) sha=a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795 ;;
    x86_64-linux) sha=3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a ;;
esac

name="zig-$cpu-$os-$VERSION"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "downloading $name"
# -C - resumes: the first try often stops early on a slow link, so it is repeated a few times.
tries=0
until curl -fsSL -C - --max-time 600 -o "$tmp/zig.tar.xz" "https://ziglang.org/download/$VERSION/$name.tar.xz"; do
    tries=$((tries + 1))
    if [ "$tries" -ge 5 ]; then
        echo "install-zig: download failed after $tries tries" >&2
        exit 1
    fi
done

if command -v sha256sum >/dev/null 2>&1; then
    got="$(sha256sum "$tmp/zig.tar.xz" | cut -d' ' -f1)"
else
    got="$(shasum -a 256 "$tmp/zig.tar.xz" | cut -d' ' -f1)"
fi
if [ "$got" != "$sha" ]; then
    echo "install-zig: checksum mismatch (got $got, expected $sha)" >&2
    exit 1
fi

rm -rf "$dest"
mkdir -p "$dest"
tar -xf "$tmp/zig.tar.xz" -C "$dest" --strip-components=1
echo "installed: $("$dest/zig" version) in $dest"
