# Direct distribution via dogr.dev: plan and decisions

> Status on 2026-12-11 (open-source migration): **`mithyer/dogr-desktop` is configured for standalone Apache-2.0 release builds and publishing.** Releases, downloads, and stable macOS update feeds (`update/<target>.json` and `download/<target>.json` on branch `release-feeds`) consolidate into `mithyer/dogr-desktop`; the separate `distribution/dogr-desktop-publish` submodule has been removed. Passing `--open` to `tools/desktop-publish.py` dispatches the unified five-target GitHub Actions matrix (`macos-arm64`, `macos-x86_64`, `windows-x86_64`, `linux-x86_64`, `linux-arm64`) and creates one combined GitHub Release per tag.

> Historical status on 2026-12-03 (before the 2026-12-11 migration): the first ad-hoc Apple Silicon preview was published to the former `mithyer/dogr-desktop-publish` repository (`v0.1.0-arm64-preview.47071776904.1`), including offline third-party notices and source information. The owner accepted the unresolved Apple SDK-derived binding question for that preview; this is not legal clearance.

On 2026-12-02, the owner decided to distribute Dogr Desktop directly from `dogr.dev` rather than through the Mac App Store (see [mac-app-store.md](mac-app-store.md) for the paused MAS assessment). Direct distribution uses `Developer ID Application` signing, Hardened Runtime, and Apple notarization, avoiding App Sandbox restrictions on `hc`, system `ssh`, `~/.ssh`, `launchctl`, local shells, and `hc update`.

## Owner decisions (2026-12-02 / 2026-12-03)

| Item | Decision | Details and notes |
| --- | --- | --- |
| 1. CPU architectures | **Separate Apple Silicon (`arm64`) and Intel (`x86_64`) packages** | The owner replaced the earlier Universal plan on 2026-12-03; verify Intel execution on an Intel macOS host before describing it as tested |
| 2. Package hosting | **GitHub Releases consolidated into `mithyer/dogr-desktop` (migrated 2026-12-11 from `mithyer/dogr-desktop-publish`)** | Preview artifacts may be ad-hoc signed, while stable releases require signing, notarization, and `release-feeds` update metadata |
| 3. Desktop auto-update | **Full in-app auto-update** | Automatic check, download, signature verification, replacement, and relaunch (Sparkle 2 vs self-built updater to be chosen at implementation) |
| 4. `dogr.dev` entry | **Side-by-side Mobile + macOS download on the homepage** | Add macOS download alongside iOS/iPadOS on the landing page, plus `/get/mac` redirect, screenshots, 12-language strings, and privacy policy updates |

## Verified baseline (2026-12-03)

| Item | Current state | Source |
| --- | --- | --- |
| App version and bundle ID | `0.2.6` (`CFBundleShortVersionString` `0.2.6`), `dev.dogr.desktop` | [crates/dogr-app/Cargo.toml](../crates/dogr-app/Cargo.toml), [tools/package-macos.sh](../tools/package-macos.sh) |
| Local signing identities | A `Developer ID Application` identity for team `7X9CQ3AD4W` was created and used for private notarization tests | `security find-identity -v -p codesigning`, `asc certificates list` |
| Local packaging script | [tools/package-macos.sh](../tools/package-macos.sh) signs ad hoc (`codesign --force --sign -`), writes `LSMinimumSystemVersion` `12.0`, omits `NSHumanReadableCopyright`, and reads `resources/app-icon.svg` (or `DOGR_APP_ICON` when set) | [tools/package-macos.sh](../tools/package-macos.sh) |
| Local release output | [tools/release-macos.py](../tools/release-macos.py) produces `out/release/Dogr-<version>-<commit>-<cpu>.zip` and installs `/Applications/Dogr.app`; no `.dmg`, no notarization | [tools/release-macos.py](../tools/release-macos.py) |
| Notarization and DMG tools | `xcrun` (`notarytool`, `stapler`), `codesign`, `lipo`, and `asc` (`1.1.4`) are installed; `create-dmg` is not installed | Local `which` / `xcrun notarytool --version` check |
| Installed Rust targets | `aarch64-apple-darwin` and `x86_64-apple-darwin` are installed for the pinned toolchain; the installed app was not changed by the Intel test | `rustup target list --installed`, `file /Applications/Dogr.app/Contents/MacOS/dogr-app` |
| Build-time input snapshots | The private desktop repository tracks `resources/strings.csv`, `resources/themes/`, and `resources/app-icon.svg`; `DOGR_STRINGS_CSV`, `DOGR_THEMES_DIR`, and `DOGR_APP_ICON` can select other inputs. The parity fixtures are tracked too. | [crates/dogr-app/build.rs](../crates/dogr-app/build.rs), [crates/dogr-theme/build.rs](../crates/dogr-theme/build.rs), [tools/package-macos.sh](../tools/package-macos.sh) |
| Cross-compile readiness in build scripts | `ghostty-sys` maps `x86_64-apple-darwin` to Zig `-Dtarget=x86_64-macos` and passes `-isysroot`. The current Dogr dependency graph enables `gpui-fast-apple`'s `runtime_shaders`: its build script uses `cbindgen` and stitches shader source for runtime compilation instead of invoking `metal` / `metallib`. A fresh Apple Silicon app build succeeded with the separate Xcode Metal Toolchain uninstalled; the Intel dependency graph and cross-build were later verified, but Intel runtime was not. | [crates/ghostty-sys/build.rs](../crates/ghostty-sys/build.rs), `cargo tree -p dogr-app -e features -i gpui-fast-apple`, cached `gpui-fast-apple-0.1.19/build.rs`; see [design.md](design.md#external-build-worktree-owners-decision-and-verification-2026-12-03) |
| Repository visibility | Migrating `mithyer/dogr-desktop` from private to public Apache-2.0 (`LICENSE` added, `distribution/dogr-desktop-publish` detached on 2026-12-11); `mithyer/herdogr` stays private | `git submodule` / `LICENSE` on 2026-12-11 |
| `dogr.dev` website | `/get` redirects (302, `no-store`) to the iOS App Store; `page.html`, `strings.csv`, and `pages/privacy.html` cover iPhone/iPad only | [../dogr/worker.js](../../dogr/worker.js), [../dogr/site/page.html](../../dogr/site/page.html), [../dogr/site/pages/privacy.html](../../dogr/site/pages/privacy.html) |

## Apple Silicon preview (owner's decision, 2026-12-03)

The owner approved a first, explicitly labelled **Apple Silicon preview**, before the Intel work. It is **not** an official signed or notarized release: macOS Gatekeeper may block it, and a checksum alone does not establish the publisher's identity. The workflow must not mark it as the latest stable release or provide an automatic-update feed.

| Area | Implementation and verification |
| --- | --- |
| Public repository | `mithyer/dogr-desktop-publish` is a public submodule at `distribution/dogr-desktop-publish`; raw source and build inputs remain in their private repositories. The app still contains its compiled interface text, themes, and icon, which users can extract. GitHub Release assets are stored by GitHub, not in the submodule checkout. |
| Workflow | `.github/workflows/macos-arm64-preview.yml` uses GitHub's `macos-26` runner, pinned Actions, the project's Rust and Zig versions, and a maximum of two Cargo jobs. A push to `publish/arm64-preview-*` needs `[publish-preview]` in its commit message; manual dispatch becomes available after the workflow reaches the default branch. It can build and save a private Actions artifact without a publication token. |
| Build inputs | The desktop commit itself contains the text, icon, themes, and parity fixtures; no checkout of `mithyer/herdogr` is needed. Their initial snapshot came from parent commit `67dbb023a349f7a9d3e737e9c99facad55cf2d57`. Keep the snapshots and fixtures in sync with reviewed shared changes; updates are not automatic. |
| Credentials | The private desktop repository needs only `DOGR_PUBLISH_TOKEN` (fine-grained access to `mithyer/dogr-desktop-publish`, Contents read/write). The default Actions token reads the private desktop checkout; no parent-repository read token is needed. Never print, commit, or paste token values into a conversation. |
| Third-party credits | `resources/third-party-notices.json` records 433 locked Cargo crate versions (including build-time dependencies), 12 native or asset references and 280 deduplicated original notice texts. Each of the 52 initial generic SPDX fallbacks also has package-specific evidence; native Ghostty dependencies, iTerm themes, Lucide icons, the bundled font and upstream herdr notices are included. The page identifies the exact MPL source archives. Some listed upstream/build-time references are not necessarily shipped. |
| Packages | `tools/macos-preview.py` verifies the exact source commit, release profile, icon, ad-hoc signature, `arm64` architecture, and executable minimum OS against macOS 12. It places the same offline `Third-Party-Notices.html` beside and inside a temporary app copy, signs and verifies that copy again, and makes a DMG, ZIP, and SHA-256 checksums. Each GitHub run and attempt gets a distinct prerelease tag. |
| Safe publication | `check-credits` and the publisher refuse stale or incomplete inventory: they check the Cargo lockfile, workspace manifests, native build inputs, Ghostty gitlink, bundled asset contents and license files, runtime dependency graph, original notice digests and exact MPL source hashes. Before creating a draft, the publisher also inspects both archive formats and verifies the DMG app signature. The workflow saves a private artifact before reading the publication token. A draft becomes public with `--latest=false` only after every uploaded asset is downloaded and hashed; a failed upload or check leaves the draft for inspection. |
| Local checks | `python3 tools/test-macos-preview.py` passed 13 isolated tests and `python3 tools/test-third-party-credits.py` passed 9, including missing, altered and stale notices and changed or linked assets. A previously downloaded ad-hoc `arm64` app was packaged in scratch with matching offline notices: a 16,022,201-byte DMG and a 14,245,962-byte ZIP. The DMG was inspected read-only and detached; the extracted ZIP app passed strict signature verification. Neither app was launched or installed. |
| Hosted build and release | On 2026-12-03, [run 47071776904](https://github.com/mithyer/dogr-desktop/actions/runs/47071776904) built commit `6bc587b7891d62c3b67d792441891c77a13722ae`; the optimized build took 18 minutes 16 seconds. The credits and scoped publication credential checks passed, and it published [prerelease `v0.1.0-arm64-preview.47071776904.1`](https://github.com/mithyer/dogr-desktop-publish/releases/tag/v0.1.0-arm64-preview.47071776904.1) at 09:20:53 UTC, without marking it latest. An earlier run `47055236469` intentionally stopped at the old credits guard after saving a private artifact. |
| Public package verification | Both files were downloaded from the public URLs without credentials. The 16,036,445-byte DMG and 14,259,861-byte ZIP matched `SHA256SUMS` and GitHub's reported digests. The ZIP had no raw `.rs`, `.csv`, `.toml` or `.py` source files. Both archives held identical offline notices beside and inside the app; the extracted app and the read-only mounted DMG passed strict ad-hoc signature checks. The executables matched, were `arm64` only, required macOS 12.0, and carried the exact commit and release profile. The DMG's Applications link was present and the image was detached. Neither app was launched or installed. |
| Public SHA-256 | DMG: `0735e735e729f6fe072d89acbc4f6dd958beb1b43a8ac119f1937e5adf9b1dca`. ZIP: `68d94cee6ccb0bee5fa7856979e4b80eac4455163cc90ec386abeed7037b147e`. These hashes verify file identity and transfer, not the developer's identity. |

On 2026-12-03, the exact public `option-ext` 0.2.0 source archive and build-only `cbindgen` 0.28.0 archive were
downloaded and their SHA-256 hashes matched `Cargo.lock`; their URLs, hashes and MPL text appear in the offline page.
This establishes the source locations at the time checked, not a guarantee of permanent availability or legal clearance.
Ghostty's own `zig build lib-vt-packages -Demit-lib-vt -Dtarget=aarch64-macos -Doptimize=ReleaseFast` report was run
under the external build lock. Its linked package paths, the pinned Ghostty package metadata, and original license
files informed the native notices. The root package list alone does not prove every listed project is linked.

The owner explicitly chose to publish this preview after adding the notices despite an unresolved question: the
[objc2 upstream license explanation](https://github.com/madsmtm/objc2/blob/7b1abfd750a2cacaea71d6a56ecfb83cb7de560b/LICENSE.md)
states that some bindings are derived from Apple SDKs and that their redistribution terms are uncertain. This is not a
finding of a violation or legal approval. The offline page repeats the uncertainty and links to the original text.

When dependencies, build features, native inputs, bundled assets, or their licenses change, review the target-specific Cargo graph
and Ghostty's linked dependencies again, obtain original notices and exact applicable source archives, update the
inventory and its input fingerprints, and run `python3 tools/test-third-party-credits.py` plus
`python3 tools/macos-preview.py check-credits` after Cargo has fetched the locked dependencies. Do not merely change
hashes to bypass a failed check. The original `cargo-about` 0.9.3 report needed upstream follow-up for 52 generic
fallbacks; generic SPDX templates alone do not identify copyright holders.

**Toolchain move, 2026-12-10 (Rust 1.98.1 to 1.100.1).** `rust-toolchain.toml` is one of the fingerprinted inputs, so the move made
`check-credits` fail, and the fingerprint was renewed only after this comparison of what the two toolchains ship: the licence
texts in `share/doc/rust/licenses` are byte-identical (12 files); the standard library's own `COPYRIGHT-library.html` lists 7 blocks
instead of 6 (one new in-tree entry under `Apache-2.0 WITH LLVM-exception AND (Apache-2.0 OR MIT)`, the licence pair that was already
listed) and its out-of-tree crate list moved from 142 to 141 names, with version steps for `libc`, `gimli`, `rustc-demangle`,
`itertools`, `rand`, `dlmalloc` and `wasip2`, and crates that joined or left (`bstr`, `shlex`, `similar`, `find-msvc-tools`,
`hermit-abi`; `thiserror`, `diff`, `serde-xml-rs`, `xml`), which are build, test or non-macOS dependencies of the standard library.
No licence family appeared that the inventory did not already carry. This is a comparison of the published lists, not an audit of
what the compiled binary links; whoever audits the next release should repeat it from the binaries (`COPYRIGHT-library.html` of the pinned
toolchain), and `cargo` itself (1.100.1) ships its own `LICENSE-THIRD-PARTY`, which is not part of the app.

The scratch audit is under `/tmp/dogr-license-audit-6q1rfw00`, the linked-package report under
`/tmp/dogr-libvt-report-yhyv_ppj`, and the credited scratch package under `/tmp/dogr-credited-preview-cxtjs8is`. The
downloaded private artifact is under `/tmp/dogr-github-preview-47055236469-euphv2uh`; the ZIP extraction and the now
detached mount point are `/tmp/dogr-gh-zip-extract-d61lzc_9` and `/tmp/dogr-gh-dmg-mount-pbrg2xzj`. The public
release download and extraction are under `/tmp/dogr-public-release-xgvoggz6` and `/tmp/dogr-public-extract-ezlbg9sa`.
These scratch paths can be removed when no longer needed.

## Configurable signed package and publication

`tools/desktop-publish.py` packages existing local release apps or asks GitHub Actions to build them; neither path launches
or installs an app. Add the `publish` section shown in `.dogr-local.example.json` to the shared ignored
`.dogr-local.json` (or supply a separate JSON file with `--config`). Set `repository` to the public release repository, `target_branch`
to a branch in that repository, and `team_id` to the expected Apple Developer team. `prerelease` and `latest` are
explicit booleans; a prerelease cannot be marked latest. The configuration contains **no private keys or passwords**.

For packaging, make the signing identity available in a keychain and supply `DOGR_SIGN_IDENTITY`,
`DOGR_SIGN_KEYCHAIN`, `ASC_KEY_PATH`, `ASC_KEY_ID` and `ASC_ISSUER_ID` in the process environment. The API key path
points to a protected temporary `.p8` file, not the file contents. Do not place credentials in commands, config files,
Git, terminal history or logs. Set `FULL_COMMIT` and supply the actual app path, version and an empty destination:

```sh
python3 tools/desktop-publish.py package --app /path/to/Dogr.app --output /path/to/output \
  --version 0.1.0 --commit "$FULL_COMMIT"
```

For separate packages, build the thin release binaries from the **same clean commit** with
`MACOSX_DEPLOYMENT_TARGET=12.0`: the native Apple Silicon build and `cargo build --release --locked --target
x86_64-apple-darwin -p dogr-app`. Install the target into the pinned toolchain with `rustup target add
x86_64-apple-darwin --toolchain 1.100.1` if necessary. Within the build worktree, use
`tools/package-macos.sh --no-build --commit "$FULL_COMMIT"` for the Apple Silicon app and
`tools/package-macos.sh --no-build --commit "$FULL_COMMIT" --target x86_64-apple-darwin` for the Intel app.
The latter is written separately to `target/package/x86_64-apple-darwin/Dogr.app`. Follow the external queue's build
lock and clean-checkout rules; do not run these commands concurrently with another build in that worktree.

The earlier single-target commands remain supported with distinct empty output directories. The publisher checks each
app's full commit, version, single architecture and minimum macOS version before signing; the Intel run also verifies
the Intel-specific credits. No binaries are merged:

```sh
python3 tools/desktop-publish.py package --app /path/to/arm64/Dogr.app \
  --architecture arm64 --output /path/to/arm64-output --version 0.1.0 --commit "$FULL_COMMIT"
python3 tools/desktop-publish.py package --app /path/to/x86_64/Dogr.app \
  --architecture x86_64 --output /path/to/intel-output --version 0.1.0 --commit "$FULL_COMMIT"
```

Packaging inserts the reviewed offline notices, signs and notarizes the app and DMG, and writes a ZIP, DMG,
checksums and release notes. For an explicitly authorized release, provide a narrowly scoped
`GH_TOKEN` through the environment, set `FULL_COMMIT` and `RELEASE_TAG`, and run:

```sh
python3 tools/desktop-publish.py publish --output /path/to/output \
  --version 0.1.0 --commit "$FULL_COMMIT" --tag "$RELEASE_TAG"
```

Select `--architecture arm64` or `--architecture x86_64` for the corresponding legacy output directory; the default is
`arm64`. Filenames contain `macos-arm64` or `macos-x86_64`. Each release needs its own tag; the publisher does not add
assets to an existing release. Intel execution on an Intel macOS host was not yet verified when separate builds began.

To package both existing local apps in one request, give each a platform-qualified name. The results go into separate
`macos-arm64/` and `macos-x86_64/` directories under the output root:

```sh
python3 tools/desktop-publish.py package --architecture macos-arm64,macos-x86_64 \
  --app macos-arm64=/path/to/arm64/Dogr.app --app macos-x86_64=/path/to/x86_64/Dogr.app \
  --output /path/to/output --version 0.1.0 --commit "$FULL_COMMIT"
```

Add `--publish` to that command only when public publication is intended. It first packages and verifies **all**
requested targets, then creates an independent release for each. Supply `--tag "$RELEASE_TAG"` to choose the tag base;
otherwise a unique base is generated. Multi-target releases append `-macos-arm64` and `-macos-x86_64` respectively.
The local publication step also needs the narrowly scoped `GH_TOKEN` in its environment. The existing `publish`
operation accepts the same comma-separated targets and output root, with an explicit tag base.

### Windows x64 installer, portable ZIP and SignPath signing (updated 2026-12-14)

`tools/desktop-publish.py` is the shared entry point for macOS, Windows and Linux. For a private Windows build:

```sh
python3 tools/desktop-publish.py package --github --architecture windows-x86_64
```

Use `--architecture macos-arm64,macos-x86_64,windows-x86_64` (or `--open`, which includes Linux too) to request
multiple targets in one run. Each target has its own artifact. The Windows job runs on `windows-2022` (which ships
Inno Setup 6); it does not receive Apple signing credentials. Each Windows package directory contains:

- `Dogr-<version>-<commit12>-windows-x86_64-setup.exe`: per-user Inno Setup 6 installer (`tools/windows-installer.iss`)
  that installs into `%LOCALAPPDATA%\Programs\Dogr` without administrator elevation, registers Start Menu and optional
  Desktop shortcuts plus an uninstaller, closes/restarts running `Dogr.exe` on upgrades, and checks the registry for
  the Microsoft Visual C++ 2015–2022 x64 Redistributable (`14.40+`), downloading `vc_redist.x64.exe` from Microsoft's
  official HTTPS endpoint (`https://aka.ms/vs/17/release/vc_redist.x64.exe`), verifying its Microsoft Authenticode
  signature, and running `/install /quiet /norestart` only when missing.
- `Dogr-<version>-<commit12>-windows-x86_64.zip`: portable ZIP containing `Dogr.exe`, `build-info.json` and
  `Third-Party-Notices.html`.
- `SHA256SUMS` and `release-notes.md` covering both files.

For a local Windows build, use the same target with `--app path/to/dogr-app.exe` (and optional `--windows-installer`
/ `--windows-signed`), `--output`, `--version` and `--commit`. The executable must already contain the matching
release identity.

**SignPath Foundation open-source code signing:** `.github/workflows/macos-publish.yml` reserves SignPath integration
using `SignPath/github-action-submit-signing-request@v3`, gated on repository variable `SIGNPATH_PROJECT_SLUG`. When
`SIGNPATH_PROJECT_SLUG` is empty, the Windows job emits unsigned packages and verifies empty Authenticode tables. When
`SIGNPATH_PROJECT_SLUG` is configured (together with secret `SIGNPATH_API_TOKEN`, `SIGNPATH_ORGANIZATION_ID`, optional
`SIGNPATH_SIGNING_POLICY`, and optional `SIGNPATH_EXE_CONFIG` / `SIGNPATH_UNINSTALLER_CONFIG` /
`SIGNPATH_INSTALLER_CONFIG`), the workflow:

1. Signs `Dogr.exe` with SignPath and checks `Get-AuthenticodeSignature` is `Valid`;
2. Packages the signed `Dogr.exe` into the portable ZIP and compiles the Inno Setup installer (including optional
   two-pass uninstaller stub signing via `SignedUninstaller=yes` and `tools/windows-sign-hook.ps1` when
   `SIGNPATH_UNINSTALLER_CONFIG` is set);
3. Signs the installer executable with SignPath and verifies `Get-AuthenticodeSignature`;
4. Runs `desktop-publish.py verify --windows-signed` in both the `build` and `publish` jobs so unsigned Windows
   binaries are rejected.

Without `--publish`, no GitHub Release is created; private artifacts expire in seven days. Standalone Windows-only
releases remain marked prerelease and are never marked latest (`release_is_preview`); multi-platform releases that
include stable macOS targets publish all targets together. On Windows, Dogr checks `download/windows-x86_64.json`
and lets the user click **Update now** (in either the corner notification or Settings) when running from an installed
per-user Inno Setup or portable ZIP folder (`Dogr.exe` beside `build-info.json`) to download the verified ZIP via the
system `curl.exe`, inspect and extract it with the built-in `tar.exe` (avoiding browser Mark-of-the-Web prompts while
preview packages remain unsigned), verify the PE32+ x64 GUI headers, embedded `DOGR-BUILD:<version>:<commit>:release`
stamp, and `build-info.json`, move the running `Dogr.exe` to `.Dogr-previous.exe`, move the new binary and companion
files into place, and relaunch `Dogr.exe` (falling back to the direct download URL or release page when not writable,
such as in `Program Files` or `cargo run`). After publication, the publisher writes
`download/windows-x86_64.json` (schema 1: version, tag, commit, `installer`, and `zip`, each with `name`, `size`, and
`sha256`) to `release-feeds`. Only the website reads it for `/get/windows` and Windows Dogr for updates. To discard
a local build, remove its output directory; the packager does not install or run the executable.

For a standalone Windows VM build and release procedure, see the `dogr-desktop-windows-release.md` runbook in a local checkout of the parent wiki repository.

### Open-source consolidation, `--open`, and Linux packages (2026-12-11)

- **Consolidated repository and `--open`**: `tools/desktop-publish.py` supports `--open`, which targets open-source `mithyer/dogr-desktop` on orphan metadata branch `release-feeds` without requiring a local `.dogr-local.json`, implies `--github`, and defaults `--architecture` to all five targets (`macos-arm64`, `macos-x86_64`, `windows-x86_64`, `linux-x86_64`, `linux-arm64`). When `--publish` is supplied, all selected targets share one GitHub Release for `--tag` (using GitHub's built-in `GITHUB_TOKEN` scoped to the publish job after every matrix artifact verifies). Setting `latest` applies only when stable signed macOS targets are present.
- **Separated preview feeds (2026-12-21)**: Stable releases write `update/<target>.json` (macOS) and `download/<target>.json` (Windows/Linux), keeping strict `wanted > current` ordering. Preview releases (`prerelease: true`, or unsigned-only selections such as Windows/Linux alone) never touch `update/` or `download/`: they write `preview/<target>.json` on `release-feeds` with the plain `X.Y.Z` base `version` from `Cargo.toml` plus an auto-incrementing `preview_build` and `display_version` (`<version>-preview.<N>`). Release titles and combined notes use `display_version`, while Cargo manifests, `DOGR-BUILD` stamps, Windows `VersionInfoVersion`, and macOS `Info.plist` keep plain `X.Y.Z` so installed `0.4.3–0.4.6` updaters remain unaffected and repeated previews never block the stable release of the same version. Existing `dogr.dev` redirects (`/get/windows`, `/get/linux`, `/get/mac`) and in-app updaters continue reading stable feeds (`download/` and `update/`).
- **Linux `.tar.gz` packages (`tools/linux_package.py`)**: Ubuntu CI jobs (`ubuntu-22.04` for `linux-x86_64` and `ubuntu-22.04-arm` for `linux-arm64`) run `cargo test --locked --workspace` natively, build `dogr-app` with the embedded `DOGR-BUILD` stamp, and stage portable `.tar.gz` archives containing `dogr/dogr-app`, `.desktop` metadata, icon SVG, `install.sh`, `build-info.json`, `LICENSE`, and `Third-Party-Notices.html`. Windows and Linux preview releases write `download/<target>.json` to `release-feeds` and are marked prerelease. On Linux (`linux-x86_64` and `linux-arm64`), Dogr checks `download/<target>.json` and lets the user click **Update now** when running from an installed (`~/.local/lib/dogr/dogr-app`) or user-writable extracted directory (`dogr-app` beside `build-info.json` or offline notices) to download the verified `.tar.gz` via `curl`, inspect entries and regular-file metadata with `tar`, validate 64-bit ELF headers for the running architecture plus `build-info.json` and `DOGR-BUILD:<version>:<commit>:release\0`, mark `0755` permissions, atomically rename over `dogr-app`, and relaunch the replaced binary (falling back to the direct archive URL or release page when non-writable or under `cargo run`).
- **Third-party inventory**: `resources/third-party-notices.json` covers all five Cargo target graphs (627 locked packages, 372 deduplicated notice texts, including native Windows and x86_64 proc-macro/build host crates) and is verified offline in `verify` and `--portable-verify`.

### Local macOS release (2026-12-08)

When the owner explicitly asks for a local macOS release, this signed, notarized and verified path may be used instead of
GitHub builds. Public upload still uses `tools/desktop-publish.py`; a manual upload does not replace its checks. Previously,
when the repository was private with limited GitHub Actions minutes, versions 0.2.2 through 0.2.6 were built, signed,
notarized and published locally from the owner's Mac with the same checks (before the 2026-12-11 migration to
`mithyer/dogr-desktop`). Windows cannot be built on this Mac: its local route used a dedicated Windows x64 VM with a pinned
SSH host key and native offline build tools (local paths omitted from public docs). Keep new source bundles and outputs
separate, check exact commits and Ghostty revisions, and hold any VM build lock before reusing a clean workspace.
All three 0.2.5 and 0.2.6 releases and their update/download records were verified after publication on 2026-12-08
(`08e033ddb58a2f94a02167ebdfc17945c24d880b` and `fc4cfe889f4a35b780368322f0a8d9cb0a865a7a`). Both macOS applications and DMGs
were accepted by Apple, and publication downloaded every asset and compared bytes before publishing. No local installation or
source push was performed.

The 0.2.6 ARM wait initially lost its TLS connection after Apple had accepted the job. The continuation checked the
exact original ZIP checksum and Apple's CodeDirectory hash before adopting that ticket, without a duplicate upload.
A later verification left a release-owned temporary read-only DMG mounted; it was detached normally, the abandoned
temporary directory was removed, and all standard package checks were rerun successfully. The final recovery ran
publication only, with bounded retries for a busy verification-owned mount and no forced detach, relaxed TLS,
rebuild or new notarization.

The 0.2.5 run exposed two recoverable service failures. An Intel notarization wait disconnected and its first task later
vanished from Apple's history; the replacement task was submitted only after confirming that absence. For subsequent
runs, preserve each exact signed ZIP/DMG, save its submission ID and SHA-256 before waiting, and keep separate journal
keys for each architecture. A wait timeout is not an Apple rejection and is not permission to upload the same code again.
The GitHub asset upload also returned EOF; a real upload and hash-checked download succeeded with
`GODEBUG=http2client=0` only in the release process. This is a transport mitigation, not proof of the underlying cause.
On retry, validate the matching draft and download existing assets to compare their hashes before uploading anything
missing; never overwrite an asset or skip the publisher's final download/hash checks. Keep TLS and system network
settings unchanged. Temporary Apple key copies are removed after packaging; saved task records, inputs and partial
drafts must be inspected before any retry. These safeguards do not install or replace `/Applications/Dogr.app`.

Write optional short update text in `distribution/update-summaries/<version>.json`, separately from the full GitHub
release notes. Use the app's language codes (English `en` is required) and no more than 120 Unicode characters on
one line for each translation. The local and GitHub publishers copy the same text into both stable macOS update files,
not previews or Windows downloads. Invalid source text stops publication before any release is made public. Omit the
file when no summary is needed; old clients ignore `summary`, and new clients fall back to English or show no summary.

| Step | What was done | Notes |
|---|---|---|
| 1. Build | In the external build worktree, under the queue's `.build.lock`: `git switch --detach <full commit>`, then `cargo build --release --locked -p dogr-app` and the same with `--target x86_64-apple-darwin`, with `MACOSX_DEPLOYMENT_TARGET=12.0` and `DOGR_GIT_COMMIT=<first 6 characters>`. The `target/release` folders were removed first, because Cargo does not track the deployment target | The queue itself does not set the deployment target, so a queued build is not enough for a public package (the check wants `minos 12.0`). About 10 minutes with a warm Zig cache |
| 2. Bundles | `tools/package-macos.sh --no-build --commit <full commit>` for each architecture (the Intel one with `--target x86_64-apple-darwin`); each bundle was copied out with `ditto` before the next was made | Both report `minos 12.0`, one architecture each |
| 3. Sign and notarize | `tools/desktop-publish.py package --architecture macos-arm64,macos-x86_64 --app macos-arm64=... --app macos-x86_64=... --output ... --version ... --commit ...` with `DOGR_SIGN_IDENTITY`, `DOGR_SIGN_KEYCHAIN` (the login keychain), `ASC_KEY_PATH` (a 0600 temporary copy of the `.p8`, removed afterwards), `ASC_KEY_ID`, `ASC_ISSUER_ID` | The first signing with the login keychain shows a dialog ("codesign wants to sign using key ..."); the owner enters the keychain password and chooses **Always Allow**, and later runs do not ask. Without it `codesign` waits forever. About 8 minutes for both |
| 4. Check | `desktop-publish.py verify`, and by hand on the unpacked ZIP: `codesign --verify --deep --strict`, `spctl --assess --type execute --verbose=4` (must say `source=Notarized Developer ID`), `stapler validate` | The same checks the app makes before it swaps itself |
| 5. Publish | `GH_TOKEN=$(gh auth token) python3 tools/desktop-publish.py publish --architecture macos-arm64,macos-x86_64 --output ... --version ... --commit ... --tag v<version> --config <one-off file with prerelease false>` | The script wants a `GH_TOKEN`; this uses the owner's own login, which is wider than the narrow token the Actions run uses. Run it with a long timeout (or in the background): a 290-second limit cut it off while it compared the second draft |

If a publication stops after the first architecture, the second release stays a draft with its files uploaded. Compare
the draft's files with the local ones (`gh release download`, then `shasum -a 256`), make it public with `gh release
edit <tag> --draft=false --latest=false`, and write its update file with `desktop-publish.py feed --architecture
macos-x86_64 --tag <tag> ...`. The publisher cannot resume a half-finished release by itself.

### Build on GitHub Actions

The source repository's **default branch** must already contain `.github/workflows/macos-publish.yml`; GitHub does not
register a manually dispatched workflow from a feature branch alone. Push the chosen source branch or tag separately,
keep the local checkout clean and authenticate `gh` for `mithyer/dogr-desktop`. The command does **not** push
code. It resolves the current branch and commit, confirms the remote ref still names that exact commit, reads the app
version from that commit, and prints the newly created run URL. `--ref`, `--commit` and `--version` can select or check
an already-pushed snapshot. A branch that advances before the workflow starts fails its own commit check.

```sh
# Build, sign, notarize, and package all five open-source targets without creating a Release (dry run):
python3 tools/desktop-publish.py package --open

# Build, verify, and publish one combined GitHub Release plus release-feeds metadata:
python3 tools/desktop-publish.py package --open --publish
```

The macOS matrix entries run on Apple Silicon runners, cross-compiling the Intel target; this does not test on an Intel
Mac. GitHub repository secrets `DOGR_SIGN_P12_BASE64`, `DOGR_SIGN_P12_PASSWORD`, `ASC_NOTARY_P8_BASE64`,
`ASC_NOTARY_KEY_ID` and `ASC_NOTARY_ISSUER_ID` are used by the macOS build/sign step. On open-source `mithyer/dogr-desktop`,
the `publish` job uses `secrets.GITHUB_TOKEN` with `contents: write` (or `DOGR_PUBLISH_TOKEN` when targeting an external
repository override) only after every selected matrix job succeeds and passes offline notice and package verification.
The public certificate fingerprint defaults to the tested identity and can be changed through the non-secret GitHub
Actions variable `DOGR_SIGN_IDENTITY`. No private key or password belongs in the config, command line or Git.

The GitHub publication job runs only if every matrix job succeeds. It downloads and verifies every requested package
before obtaining the publication token. Publication snapshots each package privately, checks both containers, their
Apple tickets, signatures, expected team, app metadata and notices before creating a draft, and downloads and compares
every asset before making that release public. This prevents a **build or verification** failure from publishing a
subset; GitHub cannot make several releases transactional. If a later upload or public edit fails, an earlier release
may already be public and a draft may remain. Check the run log and release page before retrying or cleaning up. If the
initial dispatch response is lost, inspect Actions before retrying because a run may already have started.

**A run of one platform (fixed 2026-12-12).** `actions/download-artifact` unpacks into the chosen folder itself when
exactly one artifact exists, and into one sub-folder per artifact when there are several; a pattern does not change
this. The publisher reads `<folder>/<target>/` whenever a target is named in full, so the first single-platform
GitHub release (run 48917267981, `windows-x86_64`, version 0.3.2) built and tested fine and then stopped in the publish
job with "Windows assets are missing or are symlinks". Nothing was published (no Release, no tag, `release-feeds`
unchanged), because verification comes before the publication token. The workflow now runs
`tools/place-lone-artifact.sh` after the download, which moves a lone artifact into `<folder>/<target>/` (tests:
`PlaceLoneArtifactTests` in `tools/test-desktop-publish.py`). The same package from the failed run passes
`desktop-publish.py verify --portable-verify` after the move and fails with the original message before it. The
later steps (draft, upload, byte comparison, public edit, feed) use the same folders and are exercised by a
single-platform run for the first time, so read the run log of the next one.

**Verification status (2026-12-04):** the multi-target command, publication ordering and workflow planning have been
exercised with isolated tests and the workflow has passed actionlint. The new workflow has not yet been registered or
run on GitHub; no new public release was made for this change. The older, single-architecture hosted signing test
remains the verified GitHub result.
Revoke the scoped token to stop future publishing; do not delete an existing public release without the owner's
approval. Keep or remove private output and temporary credentials according to the owner's retention wishes. The
separate GitHub signing test workflow continues to produce a private artifact; it does not invoke this publisher.

### Earlier Universal packaging verification (2026-12-03; superseded)

A clean checkout of `4b05bcff0b9079e91b2f5c323013bad92ae16719` produced separate Apple Silicon and Intel release
apps on an Apple Silicon Mac; the Intel build is cross-compilation, not an Intel runtime test. Both inputs passed
architecture, commit, deployment target and ad-hoc signature checks. The publisher merged them, signed both slices with
Developer ID and obtained Apple acceptance for the app (`7b0e2838-b0f6-4be7-a755-2e7f881daa8a`) and disk image
(`c6def9b0-04a0-41bc-b23e-c6be68f3eed5`). Both stapled tickets, all-slice signatures, matching apps, notices,
checksums and the two minimum deployment targets passed the publisher's independent verification. The DMG SHA-256 was
`492fcedc6e94b257c1b1f0f249640bbe06375251f36270dc0533392c5484d9d7`; the ZIP SHA-256 was
`1bd1043ab00141041480f3e0faa04ea67b156a0a68d8bc79c0db7425e20f75f6`. The test did not install, launch or publish an
app; its scratch assets at `/tmp/dogr-universal-notarized-3wd4ox2r` may be removed when no longer needed. An early copy of its release notes incorrectly said Intel was unsupported; the generator was fixed
and the scratch artifact must not be published. The owner later chose separate architecture packages; the real Intel
run on an Intel Mac and a public Intel release remained unverified at that time.

**Separate-package checks (2026-12-03):** the previously built thin `arm64` and `x86_64` inputs passed real metadata,
architecture, minimum OS and ad-hoc signature checks; each was rejected when presented as the other architecture. The
publisher rejected the previously notarized Universal archive as an Intel-only package, and the Intel notice inventory
passed. Isolated tests exercise separate Intel packaging, names and release notes without contacting Apple. These
checks did not perform a new Intel-only Apple submission, install or launch either app, or publish a release.

The Intel runtime graph adds `multiversion` 0.8.1, `multiversion-macros` 0.8.1 and `target-features` 0.1.6; their
original crate license texts are in the inventory. Ghostty's own arm64 and x86_64 VT package reports had identical
sets of linked native package identifiers. These checks are not a legal opinion.

## Technical assessment of the 4 decisions

### 1. Separate builds: Intel verification after the Apple Silicon preview

#### Why verify on an Intel Mac first
- An Intel `x86_64` Mac host (reached over SSH) verifies both:
  1. Compilation of the full dependency graph for `x86_64-apple-darwin` (Rust toolchain + `ghostty-sys` via Zig 0.17.1 `x86_64-macos` + `bindgen`, `gpui-fast-apple` Metal shaders, `ring`, `core-foundation-sys`).
  2. Real runtime behaviour on Intel macOS (Metal GPU rendering, windowing, `hc`, and `ssh`), which cannot be confirmed purely by cross-compiling on Apple Silicon.

#### Can GitHub Actions build it later?
**Yes**, with two runner strategies and three setup requirements to keep in mind:

| Topic | Details |
| --- | --- |
| Cross-compiling on an `arm64` macOS runner (`macos-26`) | `collie` already cross-compiles `macos-x64` on `macos-26` (see [../collie/.github/workflows/dogr-release.yml](../../collie/.github/workflows/dogr-release.yml); `macos-15` had severe capacity shortages, while `macos-26` allocated runners reliably). One `macos-26` job can build `aarch64-apple-darwin` and cross-build `x86_64-apple-darwin` separately, avoiding retired/scarce Intel runners. The full Intel cross-build succeeded; run the Intel app on an Intel Mac to verify runtime. |
| Native Intel runner (`macos-15-intel`) | If an Intel runner is available when needed, it can build `x86_64-apple-darwin` natively and upload its own separate artifact. Keep cross-compilation on `macos-26` as the primary CI target so builds do not break if GitHub retires Intel runners. |
| Standalone build inputs | CI in `mithyer/dogr-desktop` needs a recursive checkout for `vendor/ghostty` and `dogr-shell`, the checked-in `resources/` snapshot, and `tools/install-zig.sh` (Zig `0.17.1`). It does not need the parent `herdogr-v2` repository. |
| Runner minutes & secrets | On open-source public repositories GitHub Actions provides standard hosted runners (including `ubuntu-22.04-arm`); macOS signing and notarization still require repository secrets (`DOGR_SIGN_P12_BASE64`, etc.). Note that forks do not receive repository secrets on dispatch/PRs. |

### 2. Consolidated public repository (`mithyer/dogr-desktop`) and signing/notarization

- **Repo role**: Following the 2026-12-11 migration from the earlier `mithyer/dogr-desktop-publish` repository, `mithyer/dogr-desktop` itself hosts public Releases and the `release-feeds` metadata branch alongside the Apache-2.0 source tree.
- **Signing and notarization pipeline** (adaptable from the local reference `herdr-app/scripts/mac-sign`, `macos-entitlements.plist`, and `mac-dmg`):
  1. Create a **`Developer ID Application`** certificate under team `7X9CQ3AD4W` (Account Holder action in Apple Developer portal, export `.p12` with private key for Keychain / CI).
  2. Package each architecture's `Dogr.app` separately, complete `Info.plist` (`NSHumanReadableCopyright`, verified `LSMinimumSystemVersion`, monotonic version/build metadata if needed by updater).
  3. Sign `Dogr.app` (and any embedded frameworks/helpers inside out) with `codesign --force --options runtime --timestamp --sign "Developer ID Application: ..."` and an entitlements plist (no App Sandbox; keep `allow-jit` out unless `dogr-kit` QuickJS is enabled later; verify `hc`, `ssh`, `~/.ssh`, and user notifications work under Hardened Runtime).
  4. Package `.dmg` (plain styled volume or `create-dmg` with background artwork), sign the `.dmg`, submit via `xcrun notarytool submit --wait` (using ASC API key `dogr`), `xcrun stapler staple`, and verify with `spctl --assess --type open --context context:primary-signature --verbose=2`.
  5. Smoke-test on another Mac (e.g. an Intel Mac or a browser-downloaded file carrying `com.apple.quarantine`) to confirm Gatekeeper opens it cleanly without warnings.

### 3. Full auto-update (`dogr-desktop`)

Two implementation choices will be compared when work starts:

| Approach | How it works | Pros | Cons |
| --- | --- | --- | --- |
| **Sparkle 2** (`Sparkle.framework`) | Embed `Sparkle.framework` in `Dogr.app/Contents/Frameworks/`; host EdDSA-signed `appcast.xml` + `.zip`/`.dmg` in `dogr-desktop` Releases | Battle-tested macOS bundle swap, delta updates, authorization prompt for `/Applications`, built-in release notes & background scheduling | macOS-only (Linux/Windows need another updater later); requires embedding & signing nested framework/XPC services and Rust FFI/Obj-C bridge |
| **Self-built Rust updater** (extending the pattern in `crates/dogr-hc/src/update.rs`) | Fetch `update/<target>.json` from `mithyer/dogr-desktop` `release-feeds`, download `.zip`, verify SHA-256 + `codesign` Team ID + Gatekeeper, replace `.app`, relaunch | Reuses Rust codebase; single architecture across platforms; no external framework bundling/XPC signing | Must carefully implement atomic `.app` swap, `/Applications` write-permission handling, quarantine cleanup, and rollback |

- Regardless of approach, **Settings** should surface version, update check ("Check for updates"), and auto-update status, and **clean-Mac onboarding** (when `hc` is missing) should point clearly to installing `herdr-core` (already partially handled by the setup page).

### 4. `dogr.dev` homepage and privacy updates

| Target | Planned changes |
| --- | --- |
| [../dogr/worker.js](../../dogr/worker.js) | Add `/get/mac` (302 `private, no-store`) pointing to the latest `Dogr.dmg` asset on `mithyer/dogr-desktop` Releases (mirroring `/get` -> App Store) |
| [../dogr/site/page.html](../../dogr/site/page.html) & `style.css` | Hero dual download block: keep iOS/iPadOS QR + App Store badge, add macOS `.dmg` download choices (`/get/mac`, noting the two architectures and `herdr-core` requirement); add `macOS` badge; add isolated `DOGR_SESSION=scratch` desktop screenshot(s) under `../dogr/site/img/` |
| [../dogr/site/i18n/strings.csv](../../dogr/site/i18n/strings.csv) | Add/update all new homepage and macOS strings in **all 12 languages** (`build-site.mjs` and `tests/site.test.mjs` fail on missing keys or mismatched markup/numbers) |
| [../dogr/site/whatsnew-1.json](../../dogr/site/whatsnew-1.json) & `whatsnew.html` | Clarify iOS (`0.7`+) vs macOS (`0.1`+) version lines so desktop downloads and mobile release notes are clearly distinguished |
| [../dogr/site/pages/privacy.html](../../dogr/site/pages/privacy.html) | Add macOS desktop section: local data (`~/Library/Application Support/dev.dogr.desktop/settings.json`, `workspace.json`, `themes/`), local `hc` / `ssh` behavior, and desktop auto-update check requests to GitHub / `dogr.dev` |

## Phased execution plan

The Apple Silicon preview above is the first approved trial. The remaining work below is not completed by that preview.

### Phase 1: `x86_64` verification on an Intel Mac and separate binaries
1. Check an Intel Mac (`rustup`, Xcode Command Line Tools, Zig `0.17.1`, `herdr-core`) and run `cargo build --release -p dogr-app` there to confirm native `x86_64` build and runtime on Intel hardware.
2. The `--target x86_64-apple-darwin` cross-build succeeded on the Apple Silicon Mac; verify the resulting Intel app on Intel macOS hardware.
3. Package, sign and notarize each architecture separately while keeping `tools/release-macos.py` fast for local dev installs.

### Phase 2: Signing, notarization, and consolidated `dogr-desktop` releases
1. **Verified 2026-12-03:** the owner created a usable `Developer ID Application` certificate for team `7X9CQ3AD4W`, and the existing local App Store Connect credential submitted a scratch app to Apple. Submission `d54f601e-f8d2-4000-8e1b-3adcf561db87` was accepted. The copied app used Hardened Runtime and a secure timestamp; stapling, ticket validation, strict signature verification and `spctl --assess --type execute` passed with `source=Notarized Developer ID`. This is a local Apple Silicon test, not a published or installed release.
2. The isolated test used a temporary keychain and removed it after signing; it did not change the login keychain's access rules. Its scratch files are under `/tmp/dogr-notary-clean-982k5t3f` and can be removed when no longer needed. A first interrupted signing attempt left an invalid scratch copy under `/tmp/dogr-notary-check-mujedfiz`; it was not installed or published.
3. **Verified locally 2026-12-03:** `tools/macos-notarized.py` staged the independently verified public preview, inserted the offline notices before signing, used a disposable keychain, and submitted both app and signed disk image with `notarytool`. Apple accepted app submission `2def999a-6d4f-4669-9b89-9056b163a073` and DMG submission `56e4c1f0-8557-431c-97b3-d39f2539f0ee`. The stapled app passed `codesign --verify --deep --strict` and `spctl --assess --type execute`; the stapled DMG passed `codesign --verify --strict`, `hdiutil verify`, and ticket validation. The ZIP's app ticket and signature passed independently and its two notice copies matched. No app was installed or launched. Private scratch outputs are under `/tmp/dogr-notarized-pipeline-juxa8jm1` and may be removed when no longer needed.
4. `.github/workflows/macos-arm64-notarized-test.yml` builds an exact arm64 commit and runs that script only after an explicit dispatch or a `[notarize-preview-test]` push to a `publish/arm64-notarized-*` branch. It keeps the result as a private Actions artifact for seven days; it does not publish a Release or install an app. The source build runs before secrets are exposed. The signing step uses a temporary keychain, adds it to the runner's search list, restores that list and deletes its key and API credential files on exit. Tests: `python3 tools/test-macos-notarized.py`. **Verified 2026-12-03:** hosted run `47095443361` built commit `af96ec6c809e1c4b3780b2900722bbff9c3815d1`, signed and notarized both app and DMG, and saved the private artifact. The independently downloaded DMG (SHA-256 `2101938e856a8fa351c839f38f03547cba7bdd8b830585ee76b53fafd147dee5`) and ZIP (SHA-256 `9c9420ff402e031306c001e0a65f556626ccdb5f5178bfb68ed8b3a1289d18da`) passed checksum, signature and ticket verification; the ZIP app passed Gatekeeper and carried the expected source commit, arm64 architecture and matching offline notices. The private download is under `/tmp/dogr-hosted-notarized-srw5_k8e`; remove it only when no longer needed.
5. `mithyer/dogr-desktop` Actions secrets are `DOGR_SIGN_P12_BASE64`, `DOGR_SIGN_P12_PASSWORD`, `ASC_NOTARY_P8_BASE64`, `ASC_NOTARY_KEY_ID`, and `ASC_NOTARY_ISSUER_ID` (plus optional `DOGR_PUBLISH_TOKEN` if targeting another repo). The signed workflow must not print their values. Rotate the original exported certificate and its password if previously exposed locally and update CI secrets after rotation. To stop CI signing, disable the workflow and remove or rotate these secrets; revoking the certificate or API key also affects every other use, so inspect those uses first.
6. Test Gatekeeper on an Intel Mac with a quarantined `.dmg` from consolidated `mithyer/dogr-desktop` Releases.

### Phase 3: Desktop auto-update
0. **Step 1 built (2026-12-04, migrated to `release-feeds` on 2026-12-11):** `tools/desktop-publish.py` writes `update/<target>.json` on the `release-feeds` branch of `mithyer/dogr-desktop` after a stable release is public (never for a prerelease, never with a version that is not higher); the app reads it 30 s after the start and every 6 h and says in the settings (and with a dot on the gear) that a newer version exists, with a button that opens the release page. Details, privacy note and rollback: `docs/design.md`, "Looking for a newer Dogr".
0b. **Steps 2 and 3 built (2026-12-04):** a self-built updater, no Sparkle. "Update now" downloads the ZIP, checks size, SHA-256, identifier, version, code signature, Developer ID team `7X9CQ3AD4W` and Gatekeeper "Notarized Developer ID"; "Restart now" swaps the app (the old one stays as `.Dogr-previous.app`) and starts it again. Details, rollback and what is not yet verified: `docs/design.md`, "Installing a newer Dogr". A real upgrade between two signed, notarized releases (item 2 below) is still to be run.
1. ~~Finalize Sparkle 2 vs self-built Rust updater~~ Decided and built: self-built (item 0b).
2. Test an end-to-end upgrade from an older signed version to a newer signed version via `mithyer/dogr-desktop` Releases.

### Phase 4: `dogr.dev` website update
1. Capture sanitized macOS screenshots from `DOGR_SESSION=scratch` and `DOGR_CONFIG_DIR` scratch folder.
2. Update `worker.js`, `page.html`, `strings.csv` (12 languages), and `pages/privacy.html`, run `node --test tests/site.test.mjs`, and deploy with owner approval (`npx wrangler@4 deploy`).

## Rollback

- Disable the preview workflow and revoke its scoped publication secret to stop future builds and publication. Removing the submodule from the private source does not delete the public repository or its Release assets; do not remove those assets without the owner's approval. A failed publication leaves its draft for inspection. The former private input-snapshot branch is not required by the new workflow; inspect any historical uses before removing it. No signing asset or website was changed for this preview.
