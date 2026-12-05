# Mac App Store: assessment and plan

> Status on 2026-12-02: **assessment only, superseded by direct distribution via `dogr.dev`** (see [direct-release.md](direct-release.md)). Kept as a reference; no code, signing asset, or App Store Connect record was modified.

This document records the technical blockers, current Apple account and signing state, open product decisions, and implementation plan for shipping Dogr Desktop on the Mac App Store (MAS), as well as the alternative Developer ID path used by `herdr-app`.

## Verified state (2026-12-02)

### Local build and bundle (`dogr-desktop`)

| Item | Current state | Source |
| --- | --- | --- |
| App crate version | `0.2.1` (`CFBundleShortVersionString` `0.2.1`, `CFBundleVersion` `0.2.1`) | [crates/dogr-app/Cargo.toml](../crates/dogr-app/Cargo.toml), [tools/package-macos.sh](../tools/package-macos.sh) |
| Bundle identifier | `dev.dogr.desktop` (`cx.set_app_identity("dev.dogr.desktop", "Dogr")`) | [crates/dogr-app/src/main.rs](../crates/dogr-app/src/main.rs), [tools/package-macos.sh](../tools/package-macos.sh) |
| Minimum macOS | `LSMinimumSystemVersion` = `12.0` | [tools/package-macos.sh](../tools/package-macos.sh) |
| App icon | `Dogr.icns` built from the checked-in `resources/app-icon.svg` snapshot | [tools/package-macos.sh](../tools/package-macos.sh) |
| Signing | Ad hoc (`codesign --force --deep --sign -`), no entitlements, no provisioning profile, no `.pkg` | [tools/package-macos.sh](../tools/package-macos.sh), [tools/release-macos.py](../tools/release-macos.py) |
| Installed Rust target | `aarch64-apple-darwin` only (`x86_64-apple-darwin` is not installed) | `rustup target list --installed` |
| Missing MAS plist keys | No `ITSAppUsesNonExemptEncryption`, no `NSHumanReadableCopyright`, non-monotonic `CFBundleVersion` (`0.2.1`) | [tools/package-macos.sh](../tools/package-macos.sh) |

### Local Keychain and App Store Connect (`asc` 7.5.0)

| Item | Current state | Notes |
| --- | --- | --- |
| Team | `7X9CQ3AD4W` | Same paid team as the iOS app |
| `asc` CLI API auth | Profile `dogr` stored in System Keychain (`validation: works`) | Ready for API reads, cert/profile setup, metadata, and `.pkg` upload |
| `asc web` session | `authenticated: false` (`passwordStored: true`) | Required only for Developer Portal / App Store Connect web-only steps |
| Local code-signing certs | `Apple Distribution: rui mao (7X9CQ3AD4W)` and `Apple Development: rui mao` present | Match ASC cert IDs `Z2KBW29827` (`DISTRIBUTION`) and `BQATX87NB3` (`DEVELOPMENT`) |
| Installer cert | **Missing** in both local Keychain and ASC | `MAC_INSTALLER_DISTRIBUTION` ("3rd Party Mac Developer Installer") is required to sign the MAS `.pkg` |
| Existing Dogr app record | `6835292499` (`Dogr - Herdr Agent Remote Code`, bundle ID `dev.dogr.app`, iOS `0.2`–`0.7`) | No macOS version exists yet; bundle ID `ZDDAT262NZ` is `UNIVERSAL` (supports macOS) |
| `dev.dogr.desktop` bundle ID | **Not registered** in Apple Developer / ASC | Must be registered if shipped as a separate Mac app |
| Existing MAS profiles on team | `MAC_APP_STORE` (`VNKB763N45`) and `MAC_APP_DEVELOPMENT` (`A874Y46MQW`) for another app | Confirms the team supports Mac App Store distribution |

## Blockers and technical risks

### 1. Mandatory App Sandbox vs `hc`, `ssh`, and local terminals

Every Mac App Store submission **must** enable App Sandbox (`com.apple.security.app-sandbox = true`) and embed a Mac App Store provisioning profile. The current architecture assumes an unsandboxed desktop process:

| Current behaviour | Location | Conflict under Mac App Store App Sandbox |
| --- | --- | --- |
| Spawns external `hc` from `~/.local/bin`, `~/.cargo/bin`, `/opt/homebrew/bin`, `/usr/local/bin` | [crates/dogr-platform/src/path.rs](../crates/dogr-platform/src/path.rs), [crates/dogr-hc/src/hc.rs](../crates/dogr-hc/src/hc.rs) | Sandboxed apps cannot execute arbitrary user-installed binaries or reach the user's unsandboxed `default` core UNIX socket outside the app container / App Group |
| `herdr-core` detaches via `/bin/launchctl` (`dev.herdr.core.*`) and reads/writes outside-container `herdr-core` state dirs | `herdr-core` (`macos_launchd.rs`, `paths.rs`) | Child processes inherit the parent's App Sandbox; `launchctl` job submission is blocked inside App Sandbox |
| Local shells (`/bin/zsh`) and tools (`git`, `lazygit`, `yazi`, coding agents) run as children of `hc` | [crates/dogr-app/src/session.rs](../crates/dogr-app/src/session.rs), [crates/dogr-app/src/tools.rs](../crates/dogr-app/src/tools.rs) | Sandboxed shells cannot freely access project folders (`~/Documents`, `~/Projects`, etc.), Homebrew binaries, or arbitrary sockets without user-selected file grants (`NSOpenPanel`) |
| Reads `$HOME/.ssh/config` and relies on system `ssh` | [crates/dogr-app/src/add_panel.rs](../crates/dogr-app/src/add_panel.rs), [crates/dogr-hc/src/machines.rs](../crates/dogr-hc/src/machines.rs) | Inside a sandbox container, `HOME` points to `~/Library/Containers/<bundle-id>/Data`, not the real `~/.ssh`; reading `~/.ssh` directly is blocked without user selection or rejected temporary exceptions |
| Auto-updates `hc` on startup (`hc update`) | [crates/dogr-app/src/session.rs](../crates/dogr-app/src/session.rs), [crates/dogr-hc/src/update.rs](../crates/dogr-hc/src/update.rs) | Downloads and replaces an executable binary, violating App Review Guideline 2.5.2 (executable code downloads) |
| Relaunches via `std::env::current_exe()` | [crates/dogr-app/src/ui.rs](../crates/dogr-app/src/ui.rs) (`DogrApp::restart`) | Container paths and sandboxed relaunch semantics differ from bare binary execution and need testing under a sandboxed `.app` |

Note: `herdr-app` (local reference clone) does **not** ship on the Mac App Store for this reason; its packaging scripts (`scripts/mac-sign`, `scripts/macos-entitlements.plist`) sign with `Developer ID Application` + Hardened Runtime and notarize a `.dmg` without App Sandbox.

### 2. Clean-Mac startup and App Review Guideline 2.1

Unlike the iOS app (`dev.dogr.app`), which includes a built-in **"Try the demo"** scene (`../app-ios/Herdogr/Design/appstore/review-notes.txt`), Dogr Desktop currently has no demo mode (`docs/design.md` notes it was left out because the demo used Collie's scene). If launched on a reviewer's clean Mac without `hc` installed, Dogr Desktop currently fails to connect (`cannot run \`hc connect\`: is herdr-core installed?`), which will fail App Review Guideline 2.1 (App Completeness).

### 3. Private AppKit selectors in `gpui-fast-macos` (`ITMS-90338` risk)

Inspecting the cached `gpui-fast-macos` `0.1.19` source (`src/window.rs`) shows calls to undocumented/private AppKit selectors:

- `NSCursor`: `_windowResizeNorthWestSouthEastCursor` and `_windowResizeNorthEastSouthWestCursor` (lines 2791, 2794)
- `NSWindow`: `_zoomFill:` (lines 2391, 2393)
- `NSKeyedUnarchiver`: `_windowRestorationOptions` override (line 341)

App Store Connect static analysis may reject the uploaded `.pkg` with `ITMS-90338: Non-public API usage`. If triggered on upload validation, those selectors must be replaced with public AppKit equivalents via a `[patch.crates-io]` copy or upstream fix.

## Decisions required before starting

1. **Distribution model and sandbox boundary**:
   - **Option A (MAS sandboxed remote client)**: Disable local `hc` spawning and `hc update` in MAS builds; connect only to user-configured remote/loopback endpoints (e.g., an in-process Rust SSH client such as `russh`, or TCP loopback `127.0.0.1` / HTTPS / Collie tunnel to an externally started `hc` using `com.apple.security.network.client`), add `NSOpenPanel` / security-scoped bookmarks for any user-selected local files/SSH keys, and include a built-in Demo mode for App Review.
   - **Option B (Direct distribution outside MAS)**: Skip the Mac App Store and ship a `Developer ID Application` + Hardened Runtime + notarized `.dmg`/`.zip` (matching `herdr-app`), preserving full unsandboxed local `hc`, `ssh`, and shell capabilities.
   - **Option C (Dual-track)**: Keep direct notarized distribution for full local terminal functionality, and ship a sandboxed remote/demo variant on MAS.
2. **Bundle ID and App Store Connect record**:
   - **Universal app under `6835292499` (`dev.dogr.app`)**: Add `MAC_OS` platform to the existing Dogr app record (`ZDDAT262NZ` is already `UNIVERSAL`), sharing reviews, privacy/support URLs, and Universal Purchase.
   - **Standalone Mac app (`dev.dogr.desktop`)**: Register a new bundle ID, create a separate App Store Connect app record, and manage a separate listing.
3. **CPU architectures**: Apple Silicon only (`aarch64-apple-darwin`) vs Universal binary (`aarch64-apple-darwin` + `x86_64-apple-darwin` combined with `lipo`).
4. **Version and branding**: Release version `0.1` (matching `crates/dogr-app/Cargo.toml`) vs `0.8` (aligned with iOS), and whether to keep `Dogr - Herdr Agent Remote Code` (note the existing Guideline 4.1(c) / 2.3.7 trademark risk check recorded in `../tools/appstore-listing.py` regarding `"Herdr"` in the app name).

## Implementation plan (when resumed)

### What automation / the agent can handle

1. **Signing & profiles via `asc`**:
   - Create `MAC_INSTALLER_DISTRIBUTION` certificate (`asc certificates create --certificate-type MAC_INSTALLER_DISTRIBUTION --generate-csr ...`) and import the cert + private key into the Keychain (or use an owner-created one if API key role lacks permission).
   - Register `dev.dogr.desktop` via `asc bundle-ids create` if a standalone app is chosen.
   - Create and install `MAC_APP_STORE` (and `MAC_APP_DEVELOPMENT`) provisioning profiles via `asc profiles create` and `asc profiles download`.
2. **Code & sandbox adaptation** (gated cleanly, e.g., behind a `mas` Cargo feature so [tools/release-macos.py](../tools/release-macos.py) remains intact):
   - Disable `hc update` auto-upgrades (`session.rs`, `dogr-hc/src/update.rs`) under MAS builds.
   - Adapt `config_dir()`, `temp_dir()` (`pictures.rs`, `paste.rs`), and `restart()` for sandboxed container paths.
   - Implement the chosen connection mode (in-process SSH / loopback TCP / built-in Demo mode for clean launch without `hc`) and `NSOpenPanel` file/folder access if needed.
   - Patch `gpui-fast-macos` private selectors if `altool` / ASC upload validation flags `ITMS-90338`.
3. **MAS `.pkg` packaging script** (new helper under `tools/`):
   - Add `ITSAppUsesNonExemptEncryption` (`false` if only standard/exempt encryption is used, matching `../app-ios/Herdogr/project.yml`), `NSHumanReadableCopyright`, monotonic `CFBundleVersion`, `LSRequiresNativeExecution` (if `arm64`-only), and any required usage-description keys.
   - Build release binary (or Universal `lipo` binary), embed `Contents/embedded.provisionprofile`, sign with `Apple Distribution` + `Entitlements.plist`, and build/sign the `.pkg` with `productbuild` using the Mac Installer Distribution identity.
   - Pre-validate and upload with `asc builds upload --app ... --pkg ...`.
4. **Metadata, privacy page, and screenshots**:
   - Prepare 12-locale macOS store text (adapting `../app-ios/Herdogr/Design/appstore/listing.csv` to remove mobile-only wording) and macOS `review-notes.txt`.
   - Capture 16:10 MAS screenshots (`1280x800` / `2560x1600`) in an isolated scratch window (`DOGR_SESSION=scratch`).
   - Update `../dogr/site/pages/privacy.html` to cover the macOS app before submission (with owner approval before deploying `dogr.dev`).

### What requires the owner

1. **Product decisions** listed in "Decisions required before starting".
2. **App Store Connect web-only steps** (especially if creating a separate `dev.dogr.desktop` app record, as ASC's public API cannot create new apps):
   - Creating the new App record (or signing in for browser-assisted creation), setting App Privacy nutrition labels, Age Rating, Pricing/Availability, and confirming export compliance / EULA.
3. **Keychain / Account Holder steps** if API key permissions cannot issue `MAC_INSTALLER_DISTRIBUTION`, or when `asc web` 2FA login is required.
4. **Final verification and submission**: Testing the signed sandboxed `.app` / `.pkg` on a clean environment, approving final submission (`asc review submit`), and handling any App Review inquiries.

## Non-MAS alternative (Developer ID + Notarization)

If direct distribution outside the Mac App Store is chosen instead:

- No App Sandbox is required, so `hc`, `ssh`, `launchctl`, `~/.ssh/config`, and local coding agents continue working unchanged.
- Requires creating a `Developer ID Application` certificate (`DEVELOPER_ID_APPLICATION`), signing with `--options runtime --timestamp` and Hardened Runtime entitlements (`com.apple.security.cs.allow-jit` / `allow-dyld-environment-variables` only if needed), packaging `.zip` or `.dmg`, submitting via `xcrun notarytool`, and stapling with `xcrun stapler`.

## Rollback

- This document introduces no build or runtime changes (`git rm docs/mac-app-store.md` and reverting the link in `docs/design.md` restores the previous state).
