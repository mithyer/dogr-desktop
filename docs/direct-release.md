# Direct distribution via dogr.dev: plan and decisions

> Status on 2026-12-03: **distribution decisions recorded; the distribution implementation and Intel verification have not started**. An Apple Silicon build and local ad hoc package were tested in an external worktree (see [design.md](design.md#external-build-worktree-owners-decision-and-verification-2026-12-03)); no signing asset, GitHub repository, or `dogr.dev` site file was modified.

On 2026-12-02, the owner decided to distribute Dogr Desktop directly from `dogr.dev` rather than through the Mac App Store (see [mac-app-store.md](mac-app-store.md) for the paused MAS assessment). Direct distribution uses `Developer ID Application` signing, Hardened Runtime, and Apple notarization, avoiding App Sandbox restrictions on `hc`, system `ssh`, `~/.ssh`, `launchctl`, local shells, and `hc update`.

## Owner decisions (2026-12-02 / 2026-12-03)

| Item | Decision | Details and notes |
| --- | --- | --- |
| 1. CPU architectures | **Universal binary (`arm64` + `x86_64` via `lipo`)** | First verify and get the `x86_64` build working over SSH on `mb17` (the owner's Intel Mac); once verified, evaluate moving CI builds to GitHub Actions |
| 2. Package hosting | **GitHub Releases in a new public repo `mithyer/dogr-desktop-build`** | Keeps source code in private `mithyer/dogr-desktop` while publishing signed `.dmg`, `.zip`, checksums, and update metadata publicly |
| 3. Desktop auto-update | **Full in-app auto-update** | Automatic check, download, signature verification, replacement, and relaunch (Sparkle 2 vs self-built updater to be chosen at implementation) |
| 4. `dogr.dev` entry | **Side-by-side Mobile + macOS download on the homepage** | Add macOS download alongside iOS/iPadOS on the landing page, plus `/get/mac` redirect, screenshots, 12-language strings, and privacy policy updates |

## Verified baseline (2026-12-03)

| Item | Current state | Source |
| --- | --- | --- |
| App version and bundle ID | `0.1.0` (`CFBundleShortVersionString` `0.1`), `dev.dogr.desktop` | [crates/dogr-app/Cargo.toml](../crates/dogr-app/Cargo.toml), [tools/package-macos.sh](../tools/package-macos.sh) |
| Local signing identities | `Apple Development` and `Apple Distribution` (`7X9CQ3AD4W`) exist in Keychain and ASC; **`Developer ID Application` is missing** | `security find-identity -v -p codesigning`, `asc certificates list` |
| Local packaging script | [tools/package-macos.sh](../tools/package-macos.sh) signs ad hoc (`codesign --force --sign -`), writes `LSMinimumSystemVersion` `12.0`, omits `NSHumanReadableCopyright`, and reads icon from `../app-ios/Herdogr/Design/app-icon.svg` | [tools/package-macos.sh](../tools/package-macos.sh) |
| Local release output | [tools/release-macos.py](../tools/release-macos.py) produces `out/release/Dogr-<version>-<commit>-<cpu>.zip` and installs `/Applications/Dogr.app`; no `.dmg`, no notarization | [tools/release-macos.py](../tools/release-macos.py) |
| Notarization and DMG tools | `xcrun` (`notarytool`, `stapler`), `codesign`, `lipo`, and `asc` (`1.1.4`) are installed; `create-dmg` is not installed | Local `which` / `xcrun notarytool --version` check |
| Installed Rust targets | Only `aarch64-apple-darwin`; `x86_64-apple-darwin` is not installed (`Dogr.app` binary is `arm64` only) | `rustup target list --installed`, `file /Applications/Dogr.app/Contents/MacOS/dogr-app` |
| Build-time inputs from `herdogr` | `dogr-app` reads `DOGR_STRINGS_CSV` (default `../../../app-ios/Herdogr/l10n/strings.csv`), `dogr-theme` reads `DOGR_THEMES_DIR` (default `../../../app-ios/CollieKit/Sources/CollieKit/Resources/Themes`), and `package-macos.sh` reads `../app-ios/Herdogr/Design/app-icon.svg` (no env override yet) | [crates/dogr-app/build.rs](../crates/dogr-app/build.rs), [crates/dogr-theme/build.rs](../crates/dogr-theme/build.rs), [tools/package-macos.sh](../tools/package-macos.sh) |
| Cross-compile readiness in build scripts | `ghostty-sys` maps `x86_64-apple-darwin` to Zig `-Dtarget=x86_64-macos` and passes `-isysroot`. The current Dogr dependency graph enables `gpui-fast-apple`'s `runtime_shaders`: its build script uses `cbindgen` and stitches shader source for runtime compilation instead of invoking `metal` / `metallib`. A fresh Apple Silicon app build succeeded with the separate Xcode Metal Toolchain uninstalled; the Intel graph and build have not been verified. | [crates/ghostty-sys/build.rs](../crates/ghostty-sys/build.rs), `cargo tree -p dogr-app -e features -i gpui-fast-apple`, cached `gpui-fast-apple-0.1.19/build.rs`; see [design.md](design.md#external-build-worktree-owners-decision-and-verification-2026-12-03) |
| Repository visibility | `mithyer/dogr-desktop` and `mithyer/herdogr` are `PRIVATE`; `mithyer/dogr-desktop-build` does not exist yet | `gh repo view` |
| `dogr.dev` website | `/get` redirects (302, `no-store`) to the iOS App Store; `page.html`, `strings.csv`, and `pages/privacy.html` cover iPhone/iPad only | [../dogr/worker.js](../../dogr/worker.js), [../dogr/site/page.html](../../dogr/site/page.html), [../dogr/site/pages/privacy.html](../../dogr/site/pages/privacy.html) |

## Technical assessment of the 4 decisions

### 1. Universal build: `mb17` verification first, then GitHub Actions

#### Why verify on `mb17` first
- `mb17` (`169.254.57.69` in `~/.ssh/config`) is an Intel x86_64 Mac. Building and launching `Dogr.app` on `mb17` verifies both:
  1. Compilation of the full dependency graph for `x86_64-apple-darwin` (Rust toolchain + `ghostty-sys` via Zig 0.17.1 `x86_64-macos` + `bindgen`, `gpui-fast-apple` Metal shaders, `ring`, `core-foundation-sys`).
  2. Real runtime behaviour on Intel macOS (Metal GPU rendering, windowing, `hc`, and `ssh`), which cannot be confirmed purely by cross-compiling on Apple Silicon.

#### Can GitHub Actions build it later?
**Yes**, with two runner strategies and three setup requirements to keep in mind:

| Topic | Details |
| --- | --- |
| Cross-compiling on an `arm64` macOS runner (`macos-26`) | `collie` already cross-compiles `macos-x64` on `macos-26` (see [../collie/.github/workflows/dogr-release.yml](../../collie/.github/workflows/dogr-release.yml); `macos-15` had severe capacity shortages, while `macos-26` allocated runners reliably). One `macos-26` job might build both `aarch64-apple-darwin` and `x86_64-apple-darwin` and merge them with `lipo -create`, avoiding retired/scarce Intel runners. Ghostty has an x86_64 Zig target mapping, but the full cross-build and its selected shader features are **not verified**. Test `cargo build --release --target x86_64-apple-darwin` on `arm64`, then run the `x86_64` slice on `mb17`. |
| Native Intel runner (`macos-15-intel`) | If an Intel runner is available when needed, it can build `x86_64-apple-darwin` natively and upload an artifact to merge with `arm64` via `lipo`. Keep cross-compilation on `macos-26` as the primary CI target so builds do not break if GitHub retires Intel runners. |
| Private-repo build inputs | CI in `mithyer/dogr-desktop` needs: (a) `--recursive` checkout for `vendor/ghostty`, (b) `tools/install-zig.sh` (Zig `0.17.1`), (c) a read token (`HERDOGR_READ_TOKEN`) to fetch `strings.csv`, `Resources/Themes`, and `app-icon.svg` from private `mithyer/herdogr` (or pass `DOGR_STRINGS_CSV`, `DOGR_THEMES_DIR`, and a new `DOGR_ICON_SVG` override in `tools/package-macos.sh`). |
| Private-repo Actions minutes & secrets | Because `mithyer/dogr-desktop` is `PRIVATE`, macOS runners consume GitHub Actions minutes at the 10x macOS multiplier (e.g., 2,000 free Linux-equivalent minutes = ~200 macOS minutes/month). Rust + Zig + `gpui-kit` caching (`~/.cargo`, `target/`, `tools/zig`) or running releases locally / on a self-hosted Mac runner keeps CI quota usage bounded. CI also needs `APPLE_CERTIFICATE_P12`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_API_KEY`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER`, and a token to publish releases to `mithyer/dogr-desktop-build`. |

### 2. Public distribution repo (`mithyer/dogr-desktop-build`) and signing/notarization

- **Repo role**: `mithyer/dogr-desktop-build` is public and stores **only** GitHub Releases (signed + notarized `Dogr-<version>-universal.dmg`, auto-update archive, SHA-256 checksums, and update manifest/appcast) plus a minimal `README.md`. Source stays in private `mithyer/dogr-desktop`.
- **Signing and notarization pipeline** (adaptable from the local reference `herdr-app/scripts/mac-sign`, `macos-entitlements.plist`, and `mac-dmg`):
  1. Create a **`Developer ID Application`** certificate under team `7X9CQ3AD4W` (Account Holder action in Apple Developer portal, export `.p12` with private key for Keychain / CI).
  2. Package Universal `Dogr.app` (`lipo -create` `arm64` + `x86_64` binaries into `Contents/MacOS/dogr-app`), complete `Info.plist` (`NSHumanReadableCopyright`, verified `LSMinimumSystemVersion`, monotonic version/build metadata if needed by updater).
  3. Sign `Dogr.app` (and any embedded frameworks/helpers inside out) with `codesign --force --options runtime --timestamp --sign "Developer ID Application: ..."` and an entitlements plist (no App Sandbox; keep `allow-jit` out unless `dogr-kit` QuickJS is enabled later; verify `hc`, `ssh`, `~/.ssh`, and user notifications work under Hardened Runtime).
  4. Package `.dmg` (plain styled volume or `create-dmg` with background artwork), sign the `.dmg`, submit via `xcrun notarytool submit --wait` (using ASC API key `dogr`), `xcrun stapler staple`, and verify with `spctl --assess --type open --context context:primary-signature --verbose=2`.
  5. Smoke-test on another Mac (e.g. `mb17` or a browser-downloaded file carrying `com.apple.quarantine`) to confirm Gatekeeper opens it cleanly without warnings.

### 3. Full auto-update (`dogr-desktop`)

Two implementation choices will be compared when work starts:

| Approach | How it works | Pros | Cons |
| --- | --- | --- | --- |
| **Sparkle 2** (`Sparkle.framework`) | Embed `Sparkle.framework` in `Dogr.app/Contents/Frameworks/`; host EdDSA-signed `appcast.xml` + `.zip`/`.dmg` in `dogr-desktop-build` Releases | Battle-tested macOS bundle swap, delta updates, authorization prompt for `/Applications`, built-in release notes & background scheduling | macOS-only (Linux/Windows need another updater later); requires embedding & signing nested framework/XPC services and Rust FFI/Obj-C bridge |
| **Self-built Rust updater** (extending the pattern in `crates/dogr-hc/src/update.rs`) | Fetch a signed `latest.json` from `dogr-desktop-build` Releases, download `.zip`/`.tar.gz`, verify SHA-256 + Ed25519 + `codesign` Team ID, replace `.app`, relaunch | Reuses Rust codebase; single architecture across macOS/Linux/Windows later; no external framework bundling/XPC signing | Must carefully implement atomic `.app` swap, `/Applications` write-permission handling, quarantine cleanup, and rollback |

- Regardless of approach, **Settings** should surface version, update check ("Check for updates"), and auto-update status, and **clean-Mac onboarding** (when `hc` is missing) should point clearly to installing `herdr-core` (already partially handled by the setup page).

### 4. `dogr.dev` homepage and privacy updates

| Target | Planned changes |
| --- | --- |
| [../dogr/worker.js](../../dogr/worker.js) | Add `/get/mac` (302 `private, no-store`) pointing to the latest `Dogr.dmg` asset on `mithyer/dogr-desktop-build` Releases (mirroring `/get` -> App Store) |
| [../dogr/site/page.html](../../dogr/site/page.html) & `style.css` | Hero dual download block: keep iOS/iPadOS QR + App Store badge, add macOS `.dmg` download button (`/get/mac`, noting Universal macOS + `herdr-core` requirement); add `macOS` badge; add isolated `DOGR_SESSION=scratch` desktop screenshot(s) under `../dogr/site/img/` |
| [../dogr/site/i18n/strings.csv](../../dogr/site/i18n/strings.csv) | Add/update all new homepage and macOS strings in **all 12 languages** (`build-site.mjs` and `tests/site.test.mjs` fail on missing keys or mismatched markup/numbers) |
| [../dogr/site/whatsnew-1.json](../../dogr/site/whatsnew-1.json) & `whatsnew.html` | Clarify iOS (`0.7`+) vs macOS (`0.1`+) version lines so desktop downloads and mobile release notes are clearly distinguished |
| [../dogr/site/pages/privacy.html](../../dogr/site/pages/privacy.html) | Add macOS desktop section: local data (`~/Library/Application Support/dev.dogr.desktop/settings.json`, `workspace.json`, `themes/`), local `hc` / `ssh` behavior, and desktop auto-update check requests to GitHub / `dogr.dev` |

## Phased execution plan (when approved to start)

### Phase 1: `x86_64` verification on `mb17` and Universal binary
1. Check `mb17` over SSH (`rustup`, Xcode Command Line Tools, Zig `0.17.1`, `herdr-core`) and run `cargo build --release -p dogr-app` on `mb17` to confirm native `x86_64` build and runtime on Intel hardware.
2. Test cross-compiling `--target x86_64-apple-darwin` on the Apple Silicon Mac, merge `arm64` + `x86_64` with `lipo`, and verify the `x86_64` slice on `mb17`.
3. Add Universal packaging support (and `DOGR_ICON_SVG` override) to `tools/package-macos.sh` / release scripts while keeping `tools/release-macos.py` fast for local dev installs.

### Phase 2: Signing, notarization, and `dogr-desktop-build`
1. Owner creates and exports `Developer ID Application` certificate (`7X9CQ3AD4W`).
2. Create public GitHub repo `mithyer/dogr-desktop-build`.
3. Implement signed Hardened Runtime `.app` + `.dmg` + `notarytool` + `stapler` + `spctl` script, and test Gatekeeper on `mb17` with a quarantined `.dmg`.
4. Set up GitHub Actions workflow in `mithyer/dogr-desktop` (evaluating private Actions minute budget / caching vs local/self-hosted runner) to publish releases to `mithyer/dogr-desktop-build`.

### Phase 3: Desktop auto-update
1. Finalize Sparkle 2 vs self-built Rust updater and implement signature-verified background/manual update + relaunch.
2. Test an end-to-end upgrade from an older signed version to a newer signed version via `dogr-desktop-build` Releases.

### Phase 4: `dogr.dev` website update
1. Capture sanitized macOS screenshots from `DOGR_SESSION=scratch` and `DOGR_CONFIG_DIR` scratch folder.
2. Update `worker.js`, `page.html`, `strings.csv` (12 languages), and `pages/privacy.html`, run `node --test tests/site.test.mjs`, and deploy with owner approval (`npx wrangler@4 deploy`).

## Rollback

- This document makes no build, code, signing, or website changes (`git rm docs/direct-release.md` and reverting the links in `docs/design.md` and `docs/mac-app-store.md` restores the previous state).
