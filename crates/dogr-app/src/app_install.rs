//! Installing a newer Dogr: download the package, check it, swap it for the running app.
//!
//! The second and third step of the in-app update (docs/design.md, "Installing a newer Dogr"). `crate::app_update` says
//! which version is newest and where its package is; this module does the rest in two parts, so that every failure is
//! shown while the old app still runs and nothing of the installed app has changed:
//!
//! 1. [`prepare`] (while the app runs): downloads the release archive with the system `curl`, compares size and
//!    SHA-256 with the update file, and unpacks it next to the installed app (same folder, so the later rename stays on
//!    one volume):
//!    - On macOS (`Dogr.app`), checks the bundle identifier, offered version, whole code signature, Developer ID team
//!      [`RELEASE_TEAM`], and Gatekeeper's verdict "Notarized Developer ID".
//!    - On Windows (`Dogr.exe` beside `build-info.json`), unpacks with the system `tar`, ensures the archive holds only
//!      known release files (`Dogr.exe`, `build-info.json`, `Third-Party-Notices.html`), validates the PE32+ x64 GUI
//!      headers and embedded `DOGR-BUILD:<version>:<commit>:release` stamp of `Dogr.exe`, and checks `build-info.json`
//!      against the offer (preview Windows builds are unsigned; when code signing is added, verify Authenticode here
//!      too).
//!    - On Linux (`dogr-app` beside `build-info.json` or offline notices), unpacks `.tar.gz` with the system `tar`,
//!      ensures the archive holds only known files under `dogr/` (with regular-file checks after unpacking), validates
//!      64-bit little-endian ELF headers for the running architecture and the embedded
//!      `DOGR-BUILD:<version>:<commit>:release` stamp of `dogr-app`, and checks `dogr/build-info.json` against the
//!      offer.
//! 2. [`finish`] (when the person presses "Restart now"):
//!    - On macOS, renames `Dogr.app` to `.Dogr-previous` (no `.app` ending, so the system never takes it for an app) and
//!      moves the checked bundle into its place, rolling back on failure. The next launch removes `.Dogr-previous` and the
//!      `.Dogr-previous.app` that versions up to 0.4.3 left ([`clean_up`]): a second app with the same identifier makes
//!      the system name and check privacy permissions against the wrong copy.
//!    - On Windows, renames the running `Dogr.exe` to `.Dogr-previous.exe` (allowed on the same NTFS volume while running),
//!      moves the new `Dogr.exe` and companion metadata/notices into place, rolling back on failure, and launches the
//!      new `Dogr.exe` path explicitly before quitting. The next launch cleans up `.Dogr-previous.exe`.
//!    - On Linux, marks the staged `dogr-app` executable (`0755`), atomically renames it over the installed `dogr-app`
//!      (POSIX keeps the running process on the unlinked inode), updates companion files in the same folder, and
//!      launches the replaced `dogr-app` path explicitly (since `/proc/self/exe` reports `(deleted)` after overwrite).
//!
//! The pure rules (paths, archive listings, PE/ELF headers/stamps, `codesign` and `spctl` readings) and the steps are
//! separate, so the rules run cross-platform without a network. Debug builds alone can loosen macOS trust or redirect
//! downloads: see [`Options`].
// TEST:app_install::tests (this file)

use crate::app_update::{Offer, last_line};
use serde::Deserialize;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// The Apple Developer team that signs the releases (the `team_id` of the publisher's settings). A package signed by
/// any other team is refused, whatever its checksum says.
pub const RELEASE_TEAM: &str = "7X9CQ3AD4W";

/// The name of the app folder inside the macOS package and in the install place.
const APP_NAME: &str = "Dogr.app";

/// The name of the Windows executable inside the ZIP package and in the install place.
const WIN_EXE_NAME: &str = "Dogr.exe";

/// The top-level directory inside Linux `.tar.gz` release archives (`dogr/`).
const LINUX_ARCHIVE_DIR: &str = "dogr";

/// The name of the Linux executable inside `dogr/` and in the install place.
const LINUX_EXE_NAME: &str = "dogr-app";

/// The license file shipped alongside the Linux release binary.
const LINUX_LICENSE_NAME: &str = "LICENSE";

/// The desktop entry file shipped inside portable Linux archives.
const LINUX_DESKTOP_NAME: &str = "dev.dogr.desktop.desktop";

/// The SVG application icon shipped inside portable Linux archives.
const LINUX_ICON_NAME: &str = "dogr.svg";

/// The user-local install script shipped inside portable Linux archives.
const LINUX_INSTALLER_NAME: &str = "install.sh";

/// Canonical filenames permitted inside `dogr/` of a Linux release `.tar.gz` archive.
const LINUX_RELEASE_FILES: [&str; 7] = [
    LINUX_EXE_NAME,
    BUILD_INFO_NAME,
    NOTICES_NAME,
    LINUX_LICENSE_NAME,
    LINUX_INSTALLER_NAME,
    LINUX_DESKTOP_NAME,
    LINUX_ICON_NAME,
];

/// The build metadata file packaged beside the binary in Windows and Linux releases.
const BUILD_INFO_NAME: &str = "build-info.json";

/// The third-party notices file packaged beside the binary in release archives.
const NOTICES_NAME: &str = "Third-Party-Notices.html";

/// Where the replaced macOS app waits, next to the installed one: hidden (no Launchpad or Finder entry), one copy only,
/// and only until the new app has started ([`clean_up`]).
///
/// The name has no `.app` ending on purpose: without it the folder is a plain folder to the system (checked 2026-12-21:
/// `isApplication` false, type `public.folder`), so it is never registered as a second app with the identifier
/// `dev.dogr.desktop`. Such a second app made the privacy questions name ".Dogr-previous" and, once deleted, made the
/// system refuse the running app's reads in `~/Documents` without asking (`Failed to get code requirements`).
const PREVIOUS_NAME: &str = ".Dogr-previous";

/// The name the replaced app had up to 0.4.3. The swap is done by the old version's code, so an update from such a
/// version still leaves this name; the new app removes it at its start like [`PREVIOUS_NAME`].
const LEGACY_PREVIOUS_NAME: &str = ".Dogr-previous.app";

/// Where the replaced Windows executable waits while the old process finishes exiting; deleted at next start.
const PREVIOUS_WIN_EXE: &str = ".Dogr-previous.exe";

/// The start of the name of the folder a package is unpacked in, next to the installed app.
const STAGING_PREFIX: &str = ".Dogr-update-";

/// Largest standalone Windows or Linux executable accepted for in-app replacement (kept in step with packaging scripts).
const MAX_RELEASE_EXE_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum offset from the start of a Windows PE file where the `PE\0\0` signature may sit.
const MAX_WIN_HEADER_OFFSET: usize = 64 * 1024;

/// Largest `build-info.json` read when checking an unpacked Windows or Linux update.
const MAX_BUILD_INFO_BYTES: u64 = 16 * 1024;

/// curl's time limit for the whole download, in seconds.
const DOWNLOAD_SECONDS: &str = "900";

/// The environment variable that takes the package from another folder address (debug builds only).
pub const DOWNLOADS_OVERRIDE: &str = "DOGR_UPDATE_DOWNLOADS";

/// The environment variable that accepts a package signed ad hoc (debug builds only): no team and no Gatekeeper check.
pub const UNSIGNED_OVERRIDE: &str = "DOGR_UPDATE_UNSIGNED";

/// Which part of the preparation runs now (the settings page names it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The package is coming down.
    Downloading,
    /// The package is whole and is being opened and checked.
    Checking,
}

/// Why the update could not be installed. The settings page turns each into its own text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The download failed: the last line `curl` said.
    Download(String),
    /// The download is not what the update file describes (another size or checksum): cut off or damaged.
    Damaged,
    /// The package could not be opened.
    Unpack,
    /// The package is not what a release is: wrong content, wrong app, wrong version, a broken or foreign signature, or
    /// not accepted by Gatekeeper. It was not installed.
    NotTrusted,
    /// This copy of Dogr cannot replace itself: it does not run from an app folder, or its folder is not writable.
    NotHere,
    /// Replacing the app failed (the system's sentence); the old app is back in its place.
    Swap(String),
}

/// A package that was downloaded, unpacked and checked, waiting for the restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    /// The installed target that will be replaced (`.../Dogr.app` on macOS, `.../Dogr.exe` on Windows, `.../dogr-app`
    /// on Linux).
    pub bundle: PathBuf,
    /// The folder the package was unpacked in (removed after the swap).
    pub staging: PathBuf,
    /// The checked new app bundle or executable inside `staging`.
    pub app: PathBuf,
    /// The version it carries (as the update file wrote it).
    pub version: String,
}

impl Staged {
    /// Returns an explicit executable path to relaunch after [`finish`] swaps the update into place, when needed.
    ///
    /// Windows builds pass `&self.bundle` (`...\Dogr.exe`) because renaming a running Windows executable to
    /// `.Dogr-previous.exe` can leave `current_exe()` pointing at the renamed image on some systems; Linux builds
    /// also pass `&self.bundle` (`.../dogr-app`) because overwriting the active binary unlinks `/proc/self/exe`
    /// (`" (deleted)"`). macOS returns `None` so restart continues launching `std::env::current_exe()`.
    // TEST:app_install::tests[windows_swap_keeps_previous_and_updates_companion_files, linux_swap_replaces_binary_and_updates_companion_files]
    pub fn launch_path(&self) -> Option<&Path> {
        (is_windows_target(&self.bundle) || is_linux_target(&self.bundle))
            .then_some(self.bundle.as_path())
    }
}

/// What the install is doing, as the settings page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    /// The preparation runs: the step, and the version being installed (as the update file wrote it).
    Working(Step, String),
    /// The new app is checked and waits for "Restart now".
    Ready(Staged),
    /// The install failed.
    Failed(Problem),
}

/// What an install may loosen. A release build always uses [`Options::strict`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// A folder address to take the package from instead of the release page (tests).
    pub downloads: Option<String>,
    /// The Developer ID team the package must be signed by.
    pub team: String,
    /// Accept a package without a team and without Gatekeeper's verdict (an ad-hoc signed scratch package).
    pub unsigned: bool,
}

impl Options {
    /// The rules of a release: the real release page, the real team, signature and Gatekeeper required.
    pub fn strict() -> Self {
        Self {
            downloads: None,
            team: RELEASE_TEAM.to_owned(),
            unsigned: false,
        }
    }

    /// The options for this run.
    ///
    /// # Parameters
    /// - `get`: reads an environment variable.
    /// - `debug`: whether this is a debug build. Only then are [`DOWNLOADS_OVERRIDE`] and [`UNSIGNED_OVERRIDE`] read, so
    ///   a release build cannot be pointed at a package it would trust less.
    ///
    /// # Returns
    /// [`Options::strict`] with the overrides of a debug build applied.
    // TEST:app_install::tests[only_a_debug_build_can_loosen_the_trust]
    pub fn from_env(get: &dyn Fn(&str) -> Option<String>, debug: bool) -> Self {
        let mut options = Self::strict();
        if debug {
            options.downloads = get(DOWNLOADS_OVERRIDE).filter(|v| !v.trim().is_empty());
            options.unsigned = get(UNSIGNED_OVERRIDE).is_some_and(|v| v == "1");
        }
        options
    }
}

/// Tells whether an update target path denotes a Windows executable (`*.exe`) rather than a macOS `.app` bundle or
/// Linux binary.
///
/// # Parameters
/// - `target`: path returned by [`running_bundle`], [`running_windows_exe`], or [`running_linux_exe`].
pub fn is_windows_target(target: &Path) -> bool {
    target
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// Tells whether an update target path denotes an installed or extracted Linux executable (`dogr-app`).
///
/// # Parameters
/// - `target`: path returned by [`running_bundle`], [`running_windows_exe`], or [`running_linux_exe`].
pub fn is_linux_target(target: &Path) -> bool {
    target
        .file_name()
        .is_some_and(|name| name == LINUX_EXE_NAME)
        && running_bundle(target).is_none()
}

/// Finds the app folder the running executable belongs to.
///
/// # Parameters
/// - `exe`: the running executable, for example `/Applications/Dogr.app/Contents/MacOS/dogr-app`.
///
/// # Returns
/// `/Applications/Dogr.app`; `None` when the executable does not live in `<name>.app/Contents/MacOS/` (a plain
/// `cargo run`, then there is nothing to replace).
// TEST:app_install::tests[the_app_folder_is_found_from_the_executable]
pub fn running_bundle(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle
        .extension()
        .is_some_and(|extension| extension == "app");
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
        .then(|| bundle.to_path_buf())
}

/// Finds the packaged Windows executable (`Dogr.exe`) when it runs from an installed or extracted release directory.
///
/// # Parameters
/// - `exe`: the running executable path reported by `std::env::current_exe()`.
///
/// # Returns
/// The executable path when its filename is `Dogr.exe` (case-insensitive) and a sibling `build-info.json` exists;
/// `None` for plain `cargo run` binaries or unbundled copies.
// TEST:app_install::tests[the_windows_exe_is_found_from_an_installed_folder]
pub fn running_windows_exe(exe: &Path) -> Option<PathBuf> {
    let name = exe.file_name()?.to_str()?;
    if !name.eq_ignore_ascii_case(WIN_EXE_NAME) {
        return None;
    }
    let dir = exe.parent()?;
    dir.join(BUILD_INFO_NAME)
        .is_file()
        .then(|| exe.to_path_buf())
}

/// Finds the packaged Linux executable (`dogr-app`) when it runs from an installed (`install.sh`) or extracted
/// release directory.
///
/// # Parameters
/// - `exe`: the running executable path reported by `std::env::current_exe()`.
///
/// # Returns
/// The executable path when its filename is `dogr-app`, it does not sit inside `<name>.app/Contents/MacOS/`, and its
/// folder holds sibling `build-info.json` (current archives and `install.sh`) or both `LICENSE` and
/// `Third-Party-Notices.html` (supporting upgrade from earlier 0.3.x `install.sh` copies); `None` for `cargo run`
/// binaries.
// TEST:app_install::tests[the_linux_exe_is_found_from_an_installed_folder]
pub fn running_linux_exe(exe: &Path) -> Option<PathBuf> {
    let name = exe.file_name()?.to_str()?;
    if name != LINUX_EXE_NAME || running_bundle(exe).is_some() {
        return None;
    }
    let dir = exe.parent()?;
    let has_metadata = dir.join(BUILD_INFO_NAME).is_file()
        || (dir.join(LINUX_LICENSE_NAME).is_file() && dir.join(NOTICES_NAME).is_file());
    has_metadata.then(|| exe.to_path_buf())
}

/// The folder the update files are kept in while they are worked on (the downloaded zip).
///
/// # Parameters
/// - `config_dir`: the settings folder, when there is one.
///
/// # Returns
/// `<settings folder>/updates`, or a folder in the system's temporary place.
pub fn work_dir(config_dir: Option<&Path>) -> PathBuf {
    match config_dir {
        Some(dir) => dir.join("updates"),
        None => std::env::temp_dir().join("dogr-updates"),
    }
}

/// The folder a package is unpacked in: next to the installed app, so the swap is one rename on one volume.
///
/// # Parameters
/// - `bundle`: the installed app.
/// - `version`: the version of the package.
fn staging_dir(bundle: &Path, version: &str) -> PathBuf {
    bundle
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!("{STAGING_PREFIX}{version}"))
}

/// The place the replaced app waits in.
///
/// # Parameters
/// - `bundle`: the installed app.
fn previous_dir(bundle: &Path) -> PathBuf {
    bundle
        .parent()
        .unwrap_or(Path::new("."))
        .join(PREVIOUS_NAME)
}

/// Tells whether the entries of a zip are the app, its release notices and metadata, with no paths outside the folder.
///
/// # Parameters
/// - `listing`: one entry name per line (`unzip -Z1`).
///
/// # Returns
/// `true` when every entry is under `Dogr.app/` or `__MACOSX/`, or is the top-level `Third-Party-Notices.html`,
/// no entry is an absolute path or has a `..` part, and the app is there.
// TEST:app_install::tests[a_zip_may_hold_the_app_and_nothing_else]
pub fn zip_entries_ok(listing: &str) -> bool {
    let mut app_seen = false;
    for entry in listing.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if entry.starts_with('/')
            || entry.contains('\\')
            || entry.split('/').any(|part| part == "..")
        {
            return false;
        }
        // Official release ZIPs carry this one notice beside the app; do not allow a directory with that name.
        if entry == "Third-Party-Notices.html" {
            continue;
        }
        let top = entry.split('/').next().unwrap_or("");
        match top {
            APP_NAME => app_seen = true,
            "__MACOSX" => {}
            _ => return false,
        }
    }
    app_seen
}

/// Checks that an archive path has no root slash, Windows separator, drive prefix, or parent directory traversal.
fn archive_entry_safe(raw: &str) -> bool {
    !(raw.starts_with('/')
        || raw.contains('\\')
        || raw.contains(':')
        || raw.split('/').any(|part| part == ".."))
}

/// Tells whether the entries of a Windows release ZIP hold only the expected release files inside the staging
/// directory, with no path traversal, drive prefixes, or extra files.
///
/// # Parameters
/// - `listing`: one archive entry path per line (`tar -tf`).
///
/// # Returns
/// `true` when every non-empty line names `Dogr.exe`, `build-info.json`, or `Third-Party-Notices.html` (with an
/// optional `./` prefix), contains no leading `/`, `\`, `:`, or `..` segments, and includes both `Dogr.exe` and
/// `build-info.json`.
// TEST:app_install::tests[a_windows_zip_may_hold_only_the_release_files]
pub fn windows_zip_entries_ok(listing: &str) -> bool {
    let mut exe_seen = false;
    let mut info_seen = false;
    for raw in listing.lines().map(str::trim).filter(|l| !l.is_empty()) {
        // Reject drive prefixes, root slashes, backslashes, and parent traversal before stripping `./`.
        if !archive_entry_safe(raw) {
            return false;
        }
        let entry = raw.strip_prefix("./").unwrap_or(raw);
        match entry {
            WIN_EXE_NAME => exe_seen = true,
            BUILD_INFO_NAME => info_seen = true,
            NOTICES_NAME => {}
            _ => return false,
        }
    }
    exe_seen && info_seen
}

/// Tells whether the entries of a Linux release `.tar.gz` hold only known files under `dogr/`, without duplicates,
/// unexpected paths, or traversal segments.
///
/// # Parameters
/// - `listing`: one archive entry path per line (`tar -tzf`).
///
/// # Returns
/// `true` when every non-empty line stays inside `dogr/`, names one of the seven expected Linux release files without
/// duplicates (allowing an optional `dogr/` directory header), and includes both `dogr/dogr-app` and
/// `dogr/build-info.json`.
// TEST:app_install::tests[a_linux_tar_may_hold_only_the_release_files]
pub fn linux_tar_entries_ok(listing: &str) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    for raw in listing.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !archive_entry_safe(raw) {
            return false;
        }
        let entry = raw.strip_prefix("./").unwrap_or(raw);
        let trimmed = entry.trim_end_matches('/');
        if entry.ends_with('/') {
            if trimmed == LINUX_ARCHIVE_DIR {
                continue;
            }
            return false;
        }
        if trimmed == LINUX_ARCHIVE_DIR {
            continue;
        }
        let Some(name) = trimmed.strip_prefix(&format!("{LINUX_ARCHIVE_DIR}/")) else {
            return false;
        };
        if !LINUX_RELEASE_FILES.contains(&name) || !seen.insert(name) {
            return false;
        }
    }
    seen.contains(LINUX_EXE_NAME) && seen.contains(BUILD_INFO_NAME)
}

/// Fields expected inside the packaged `build-info.json` file on Windows and Linux.
#[derive(Deserialize)]
struct ReleaseBuildInfo {
    version: String,
    commit: String,
    target: String,
    profile: String,
}

/// Checks that `build-info.json` inside `dir` matches `offer` and `expected_target` for a release build.
fn release_build_info_ok(dir: &Path, offer: &Offer, expected_target: &str) -> bool {
    let path = dir.join(BUILD_INFO_NAME);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return false;
    };
    if !meta.is_file() || meta.len() > MAX_BUILD_INFO_BYTES {
        return false;
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Ok(info) = serde_json::from_str::<ReleaseBuildInfo>(&raw) else {
        return false;
    };
    info.version == offer.version
        && info.commit == offer.commit
        && info.target == expected_target
        && info.profile == "release"
}

/// Validates PE32+ x86_64 Windows GUI executable headers without loading or executing the binary.
fn windows_pe_headers_ok(file: &mut std::fs::File, size: u64) -> bool {
    if !(64..=MAX_RELEASE_EXE_BYTES).contains(&size) {
        return false;
    }
    let mut dos = [0u8; 64];
    if file.seek(SeekFrom::Start(0)).is_err() || file.read_exact(&mut dos).is_err() {
        return false;
    }
    if &dos[..2] != b"MZ" {
        return false;
    }
    let Ok(raw_offset) = dos[60..64].try_into() else {
        return false;
    };
    let offset = u64::from(u32::from_le_bytes(raw_offset));
    if offset < 64 || offset > (MAX_WIN_HEADER_OFFSET as u64).min(size - 24) {
        return false;
    }
    let mut coff = [0u8; 24];
    if file.seek(SeekFrom::Start(offset)).is_err() || file.read_exact(&mut coff).is_err() {
        return false;
    }
    if &coff[..4] != b"PE\0\0" {
        return false;
    }
    let machine = u16::from_le_bytes([coff[4], coff[5]]);
    let sections = u16::from_le_bytes([coff[6], coff[7]]);
    let optional_size = u16::from_le_bytes([coff[20], coff[21]]);
    let flags = u16::from_le_bytes([coff[22], coff[23]]);
    // Match `tools/windows_package.py`: x86_64 executable image (not a DLL), valid section count, bounded headers.
    let headers_end = offset
        .saturating_add(24)
        .saturating_add(u64::from(optional_size))
        .saturating_add(u64::from(sections) * 40);
    if machine != 0x8664
        || !(1..=96).contains(&sections)
        || (flags & 0x0002) == 0
        || (flags & 0x2000) != 0
        || optional_size < 112
        || headers_end > size
    {
        return false;
    }
    let mut optional = [0u8; 72];
    if file.read_exact(&mut optional).is_err() {
        return false;
    }
    let magic = u16::from_le_bytes([optional[0], optional[1]]);
    let subsystem = u16::from_le_bytes([optional[68], optional[69]]);
    // Require PE32+ (`0x020B`) and Windows GUI subsystem (`2`).
    magic == 0x020B && subsystem == 2
}

/// Scans `file` in bounded overlapping chunks for an exact embedded release stamp (`DOGR-BUILD:...`).
fn file_contains_bytes(file: &mut std::fs::File, needle: &[u8]) -> bool {
    if needle.is_empty() || file.seek(SeekFrom::Start(0)).is_err() {
        return false;
    }
    let chunk_size = 256 * 1024;
    let overlap = needle.len().saturating_sub(1);
    let mut buf = vec![0u8; overlap + chunk_size];
    let mut carry = 0usize;
    loop {
        let Ok(read_len) = file.read(&mut buf[carry..]) else {
            return false;
        };
        if read_len == 0 {
            return false;
        }
        let total = carry + read_len;
        if buf[..total].windows(needle.len()).any(|w| w == needle) {
            return true;
        }
        if overlap == 0 || total < overlap {
            carry = total.min(overlap);
            if carry > 0 && total > carry {
                buf.copy_within(total - carry..total, 0);
            }
        } else {
            buf.copy_within(total - overlap..total, 0);
            carry = overlap;
        }
    }
}

/// Verifies an unpacked Windows release directory (`Dogr.exe`, `build-info.json`, optional notices) against `offer`.
///
/// Note: Windows preview packages are currently unsigned; when code signing is added to the release pipeline, verify
/// Authenticode alongside these checks.
///
/// # Parameters
/// - `exe`: unpacked `Dogr.exe` inside `staging`.
/// - `staging`: temporary extraction directory next to the installed executable.
/// - `offer`: verified update offer from the release feed.
///
/// # Returns
/// `true` when `Dogr.exe` and companion files are plain files (not links), `build-info.json` matches `offer`, `Dogr.exe`
/// is a valid PE32+ x64 GUI executable, and `Dogr.exe` carries the exact `DOGR-BUILD:<version>:<commit>:release\0` stamp.
// TEST:app_install::tests[a_windows_executable_must_carry_pe_headers_stamp_and_metadata]
pub fn windows_exe_trusted(exe: &Path, staging: &Path, offer: &Offer) -> bool {
    if offer.version.is_empty() || offer.commit.len() != 40 {
        return false;
    }
    let exe_meta = match std::fs::symlink_metadata(exe) {
        Ok(meta) if meta.is_file() => meta,
        _ => return false,
    };
    let notices = staging.join(NOTICES_NAME);
    if let Ok(meta) = std::fs::symlink_metadata(&notices)
        && !meta.is_file()
    {
        return false;
    }
    if !release_build_info_ok(staging, offer, "windows-x86_64") {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(exe) else {
        return false;
    };
    if !windows_pe_headers_ok(&mut file, exe_meta.len()) {
        return false;
    }
    let stamp = format!("DOGR-BUILD:{}:{}:release\0", offer.version, offer.commit);
    file_contains_bytes(&mut file, stamp.as_bytes())
}

/// Maps a Linux release target identifier to its expected ELF `e_machine` constant (`tools/linux_package.py`).
fn linux_elf_machine(target: &str) -> Option<u16> {
    match target {
        "linux-x86_64" => Some(0x003E),
        "linux-arm64" => Some(0x00B7),
        _ => None,
    }
}

/// Validates 64-bit little-endian ELF executable headers without loading or executing the binary.
fn linux_elf_headers_ok(file: &mut std::fs::File, size: u64, expected_machine: u16) -> bool {
    if !(64..=MAX_RELEASE_EXE_BYTES).contains(&size) {
        return false;
    }
    let mut header = [0u8; 64];
    if file.seek(SeekFrom::Start(0)).is_err() || file.read_exact(&mut header).is_err() {
        return false;
    }
    // Check ELF magic, 64-bit class (`2`), and little-endian encoding (`1`).
    if &header[..4] != b"\x7fELF" || header[4] != 2 || header[5] != 1 {
        return false;
    }
    let e_type = u16::from_le_bytes([header[16], header[17]]);
    let e_machine = u16::from_le_bytes([header[18], header[19]]);
    let e_version = u32::from_le_bytes([header[20], header[21], header[22], header[23]]);
    matches!(e_type, 2 | 3) && e_machine == expected_machine && e_version == 1
}

/// Verifies an unpacked Linux release directory (`dogr/dogr-app`, `dogr/build-info.json`, notices) against `offer`.
///
/// # Parameters
/// - `exe`: unpacked `dogr-app` inside `pkg_dir`.
/// - `pkg_dir`: unpacked `dogr/` directory inside staging.
/// - `offer`: verified update offer from the release feed.
/// - `target`: canonical Linux target (`linux-x86_64` or `linux-arm64`) expected by the host build.
///
/// # Returns
/// `true` when `pkg_dir` contains only regular files in [`LINUX_RELEASE_FILES`] (never symlinks or extra entries),
/// `build-info.json` matches `offer` and `target`, and `dogr-app` carries valid ELF64 headers for `target` plus the
/// exact `DOGR-BUILD:<version>:<commit>:release\0` stamp.
// TEST:app_install::tests[a_linux_executable_must_carry_elf_headers_stamp_and_metadata]
pub fn linux_elf_trusted(exe: &Path, pkg_dir: &Path, offer: &Offer, target: &str) -> bool {
    let Some(expected_machine) = linux_elf_machine(target) else {
        return false;
    };
    if offer.version.is_empty() || offer.commit.len() != 40 {
        return false;
    }
    if !std::fs::symlink_metadata(pkg_dir).is_ok_and(|meta| meta.is_dir()) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(pkg_dir) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        // Reject symlinks, nested folders, or non-release files left inside `dogr/`.
        let Ok(kind) = entry.file_type() else {
            return false;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return false;
        };
        if !kind.is_file() || !LINUX_RELEASE_FILES.contains(&name.as_str()) {
            return false;
        }
    }
    let Ok(exe_meta) = std::fs::symlink_metadata(exe) else {
        return false;
    };
    if !exe_meta.is_file() || !release_build_info_ok(pkg_dir, offer, target) {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(exe) else {
        return false;
    };
    if !linux_elf_headers_ok(&mut file, exe_meta.len(), expected_machine) {
        return false;
    }
    let stamp = format!("DOGR-BUILD:{}:{}:release\0", offer.version, offer.commit);
    file_contains_bytes(&mut file, stamp.as_bytes())
}

/// Reads the team out of `codesign -dvv` output.
///
/// # Parameters
/// - `output`: what `codesign -dvv` printed (it writes to the error stream).
///
/// # Returns
/// The team identifier; `None` when it says `not set` (an ad-hoc signature) or the line is missing.
// TEST:app_install::tests[the_team_is_read_from_codesign]
pub fn team_of(output: &str) -> Option<String> {
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|team| !team.is_empty() && *team != "not set")
        .map(str::to_owned)
}

/// Tells whether Gatekeeper's verdict says the app is a notarized Developer ID app.
///
/// # Parameters
/// - `output`: what `spctl --assess --verbose=4` printed.
///
/// # Returns
/// `true` for `source=Notarized Developer ID`; a plain Developer ID app (not notarized) or anything else is `false`.
// TEST:app_install::tests[gatekeeper_must_say_notarized]
pub fn notarized(output: &str) -> bool {
    output
        .lines()
        .any(|line| line.trim() == "source=Notarized Developer ID")
}

/// Runs a program and waits; the answer is its output, or `None` when it could not start.
///
/// # Parameters
/// - `program`: the program (looked up on PATH).
/// - `args`: its arguments.
fn run(program: &str, args: &[&std::ffi::OsStr]) -> Option<std::process::Output> {
    dogr_platform::spawn::command(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()
}

/// Reads one key of an `Info.plist` with the system's `plutil`.
///
/// # Parameters
/// - `plist`: the file.
/// - `key`: the top-level key, for example `CFBundleIdentifier`.
///
/// # Returns
/// The value as text; `None` when the key or the file is missing.
fn plist_value(plist: &Path, key: &str) -> Option<String> {
    let out = run(
        "plutil",
        &[
            "-extract".as_ref(),
            key.as_ref(),
            "raw".as_ref(),
            "-o".as_ref(),
            "-".as_ref(),
            plist.as_os_str(),
        ],
    )?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Downloads a file with the system `curl` into a path.
///
/// # Parameters
/// - `url`: the address.
/// - `dest`: the file to write.
/// - `size`: the size the update file promised; curl stops at a larger answer.
/// - `https_only`: refuse every other protocol, also after a redirect (a release build always does).
///
/// # Returns
/// `Ok` when curl succeeded; the last line it said otherwise.
pub(crate) fn download(url: &str, dest: &Path, size: u64, https_only: bool) -> Result<(), String> {
    let agent = format!("Dogr/{}", crate::about::VERSION);
    let size = size.to_string();
    let mut args: Vec<&std::ffi::OsStr> = vec![
        "-fsSL".as_ref(),
        "--max-time".as_ref(),
        DOWNLOAD_SECONDS.as_ref(),
        "--max-filesize".as_ref(),
        size.as_ref(),
        "-A".as_ref(),
        agent.as_ref(),
    ];
    if https_only {
        args.extend(["--proto", "=https", "--proto-redir", "=https"].map(std::ffi::OsStr::new));
    }
    args.extend(["-o".as_ref(), dest.as_os_str(), "--".as_ref(), url.as_ref()]);
    let out = dogr_platform::spawn::curl()
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .ok()
        .ok_or_else(|| "curl could not start".to_owned())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(last_line(&String::from_utf8_lossy(&out.stderr)))
    }
}

/// Checks the new app against the running one and the offer. Nothing is trusted that this does not confirm.
///
/// # Parameters
/// - `app`: the unpacked new app.
/// - `offer`: the offer the package came from.
/// - `running_id`: the bundle identifier of the installed app.
/// - `options`: the trust rules.
///
/// # Returns
/// `true` only when all of these hold: same bundle identifier, the offered version, an existing executable, a whole code
/// signature, and (unless [`Options::unsigned`]) the expected team and Gatekeeper's "Notarized Developer ID".
// TEST:app_install::tests[a_package_is_checked_before_it_is_staged]
fn app_is_trusted(app: &Path, offer: &Offer, running_id: &str, options: &Options) -> bool {
    let plist = app.join("Contents/Info.plist");
    let id_ok = plist_value(&plist, "CFBundleIdentifier").as_deref() == Some(running_id);
    let version_ok = plist_value(&plist, "CFBundleShortVersionString")
        == Some(crate::about::short_version(&offer.version));
    // Verify the exact source commit when the bundle records `DogrGitCommitFull`, so same-version preview packages
    // cannot be swapped for a different commit.
    let commit_ok =
        plist_value(&plist, "DogrGitCommitFull").is_none_or(|commit| commit == offer.commit);
    let executable_ok = plist_value(&plist, "CFBundleExecutable")
        .is_some_and(|name| !name.contains('/') && app.join("Contents/MacOS").join(name).is_file());
    if !(id_ok && version_ok && commit_ok && executable_ok) {
        return false;
    }
    // A signature that does not hold together (an edited file, a missing seal) fails here, signed ad hoc or not.
    let whole = run(
        "codesign",
        &["--verify".as_ref(), "--deep".as_ref(), app.as_os_str()],
    )
    .is_some_and(|out| out.status.success());
    if !whole {
        return false;
    }
    if options.unsigned {
        return true;
    }
    let team_ok = run("codesign", &["-dvv".as_ref(), app.as_os_str()])
        .and_then(|out| team_of(&String::from_utf8_lossy(&out.stderr)))
        .is_some_and(|team| team == options.team);
    let gatekeeper_ok = run(
        "spctl",
        &[
            "--assess".as_ref(),
            "--type".as_ref(),
            "execute".as_ref(),
            "--verbose=4".as_ref(),
            app.as_os_str(),
        ],
    )
    .is_some_and(|out| {
        out.status.success()
            && notarized(&format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ))
    });
    team_ok && gatekeeper_ok
}

/// Removes what an earlier update left: the work folder, unpacked staging directories beside the installed app, and the
/// replaced app (`.Dogr-previous`, or `.Dogr-previous.app` from versions up to 0.4.3, on macOS; `.Dogr-previous.exe` on
/// Windows, left only while the replaced program was exiting). Called at the start of the running app, so the new
/// version has started by then.
///
/// On macOS the replaced bundle must not stay: it has the same identifier as the installed one, and the system then
/// names the app after the hidden copy in its privacy questions ("\".Dogr-previous\" would like to access files in your
/// Documents folder") and records the answer against that copy's signature (seen 2026-12-21 with an ad-hoc signed
/// copy next to the signed app).
///
/// # Parameters
/// - `bundle`: the installed app (`.../Dogr.app` or `.../Dogr.exe`).
/// - `work`: the work folder ([`work_dir`]).
// TEST:app_install::tests[leftovers_are_removed_with_the_previous_app, a_running_previous_app_is_not_removed, windows_swap_keeps_previous_and_updates_companion_files]
pub fn clean_up(bundle: &Path, work: &Path) {
    let _ = std::fs::remove_dir_all(work);
    let Some(parent) = bundle.parent() else {
        return;
    };
    if is_windows_target(bundle) {
        let _ = std::fs::remove_file(parent.join(PREVIOUS_WIN_EXE));
    } else if !is_linux_target(bundle)
        // An app started from the hidden copy itself (by hand, as a way back) never removes itself.
        && bundle
            .file_name()
            .is_none_or(|name| name != PREVIOUS_NAME && name != LEGACY_PREVIOUS_NAME)
    {
        remove_entry(&parent.join(PREVIOUS_NAME));
        remove_entry(&parent.join(LEGACY_PREVIOUS_NAME));
    }
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(STAGING_PREFIX) {
            remove_entry(&entry.path());
        }
    }
}

/// Removes a folder with what is in it, or a file. A link is removed, never followed (`symlink_metadata` does not
/// follow it, so a link with that name is never entered). Nothing happens when nothing is there.
///
/// # Parameters
/// - `path`: what to remove.
fn remove_entry(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// A downloaded package whose size and checksum are right, before it is opened. [`check`] takes it from here.
#[derive(Debug)]
pub struct Fetched {
    /// The installed app or executable that will be replaced.
    bundle: PathBuf,
    /// The work folder that holds the zip (removed by [`check`]).
    work: PathBuf,
    /// The folder next to the installed app the package is unpacked in.
    staging: PathBuf,
    /// The downloaded zip.
    zip: PathBuf,
    /// The bundle identifier of the installed macOS app, which the new app must carry too (empty on Windows).
    running_id: String,
}

/// Finds the canonical Linux release target matching this build (`None` on non-Linux hosts).
fn host_linux_target() -> Option<&'static str> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("linux-arm64")
    } else {
        None
    }
}

/// Downloads the package of an offer and compares its size and checksum with the update file. The installed app is
/// not touched. Blocks for as long as the download takes, so it runs off the window's thread.
///
/// # Parameters
/// - `offer`: the newer version.
/// - `bundle`: the installed app ([`running_bundle`], [`running_windows_exe`], or [`running_linux_exe`]).
/// - `work`: the work folder ([`work_dir`]).
/// - `options`: the trust rules ([`Options::strict`] in a release build).
///
/// # Returns
/// The package ready to be opened by [`check`]; or why it cannot be installed ([`Problem::NotHere`] when this copy cannot
/// replace itself, [`Problem::Download`], [`Problem::Damaged`]). On failure nothing is left behind.
// TEST:app_install::tests[a_damaged_download_is_refused, a_missing_download_says_what_curl_said, a_copy_that_is_not_an_app_cannot_be_replaced]
pub fn fetch(
    offer: &Offer,
    bundle: &Path,
    work: &Path,
    options: &Options,
) -> Result<Fetched, Problem> {
    let running_id = if is_windows_target(bundle) {
        if running_windows_exe(bundle).is_none() {
            return Err(Problem::NotHere);
        }
        String::new()
    } else if is_linux_target(bundle) {
        if running_linux_exe(bundle).is_none() {
            return Err(Problem::NotHere);
        }
        String::new()
    } else {
        let plist = bundle.join("Contents/Info.plist");
        plist_value(&plist, "CFBundleIdentifier").ok_or(Problem::NotHere)?
    };
    clean_up(bundle, work);
    let staging = staging_dir(bundle, &offer.identity());
    // Making the folder proves that this place can be written; it is also where the package is unpacked.
    std::fs::create_dir(&staging).map_err(|_| Problem::NotHere)?;
    let archive_name = if is_linux_target(bundle) {
        "update.tar.gz"
    } else {
        "update.zip"
    };
    let zip = work.join(archive_name);
    let got = download_checked(offer, work, &zip, options);
    if got.is_err() {
        let _ = std::fs::remove_dir_all(work);
        let _ = std::fs::remove_dir_all(&staging);
    }
    got.map(|()| Fetched {
        bundle: bundle.to_path_buf(),
        work: work.to_path_buf(),
        staging,
        zip,
        running_id,
    })
}

/// The download and the comparison of [`fetch`].
///
/// # Parameters
/// - `offer`, `options`: as in [`fetch`].
/// - `work`: the work folder (made here).
/// - `zip`: where the package is written.
fn download_checked(
    offer: &Offer,
    work: &Path,
    zip: &Path,
    options: &Options,
) -> Result<(), Problem> {
    std::fs::create_dir_all(work).map_err(|e| Problem::Download(e.to_string()))?;
    let url = offer.package_url(options.downloads.as_deref());
    download(&url, zip, offer.zip.size, options.downloads.is_none()).map_err(Problem::Download)?;
    // Whole and as described: the size first (cheap), then the checksum.
    let size_ok = std::fs::metadata(zip).is_ok_and(|m| m.len() == offer.zip.size);
    if !size_ok || crate::sha256::file_hex(zip).ok().as_deref() != Some(offer.zip.sha256.as_str()) {
        return Err(Problem::Damaged);
    }
    Ok(())
}

/// Opens a fetched package next to the installed app and checks the app inside. The installed app is not touched.
///
/// # Parameters
/// - `offer`: the offer the package came from.
/// - `fetched`: the result of [`fetch`].
/// - `options`: the trust rules.
///
/// # Returns
/// The checked package, waiting for [`finish`]; or [`Problem::Unpack`] / [`Problem::NotTrusted`]. The work folder is
/// removed either way, the unpacked folder after a failure.
// TEST:app_install::tests[a_package_is_checked_before_it_is_staged, a_damaged_download_is_refused]
pub fn check(offer: &Offer, fetched: Fetched, options: &Options) -> Result<Staged, Problem> {
    let result = unpack_and_verify(offer, &fetched, options);
    let _ = std::fs::remove_dir_all(&fetched.work);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&fetched.staging);
    }
    result
}

/// The steps of [`check`]; the caller cleans up after it.
///
/// # Parameters
/// - `offer`, `options`: as in [`check`].
/// - `fetched`: the downloaded package.
fn unpack_and_verify(
    offer: &Offer,
    fetched: &Fetched,
    options: &Options,
) -> Result<Staged, Problem> {
    if is_windows_target(&fetched.bundle) {
        return unpack_and_verify_windows(offer, fetched);
    }
    if is_linux_target(&fetched.bundle) {
        let target = host_linux_target().ok_or(Problem::NotHere)?;
        return unpack_and_verify_linux_for(offer, fetched, target);
    }
    // The listing is read before anything is written: an entry that would leave the folder is refused here.
    let listing =
        run("unzip", &["-Z1".as_ref(), fetched.zip.as_os_str()]).ok_or(Problem::Unpack)?;
    if !listing.status.success() {
        return Err(Problem::Unpack);
    }
    if !zip_entries_ok(&String::from_utf8_lossy(&listing.stdout)) {
        return Err(Problem::NotTrusted);
    }
    let unpacked = run(
        "ditto",
        &[
            "-x".as_ref(),
            "-k".as_ref(),
            fetched.zip.as_os_str(),
            fetched.staging.as_os_str(),
        ],
    )
    .is_some_and(|out| out.status.success());
    if !unpacked {
        return Err(Problem::Unpack);
    }
    let _ = std::fs::remove_dir_all(fetched.staging.join("__MACOSX"));
    let app = fetched.staging.join(APP_NAME);
    // A symbolic link in place of the app would let the checks look at one thing and the swap move another.
    let real_app = std::fs::symlink_metadata(&app).is_ok_and(|m| m.is_dir());
    if !real_app || !app_is_trusted(&app, offer, &fetched.running_id, options) {
        return Err(Problem::NotTrusted);
    }
    Ok(Staged {
        bundle: fetched.bundle.clone(),
        staging: fetched.staging.clone(),
        app,
        version: offer.identity(),
    })
}

/// Lists an archive with the system `tar`, checks every entry before extracting, and unpacks it into `staging`.
fn unpack_tar_archive(
    archive: &Path,
    staging: &Path,
    list_flag: &str,
    extract_flag: &str,
    entries_ok: fn(&str) -> bool,
) -> Result<(), Problem> {
    // Inspect entries before unpacking anything into `staging` so traversal or unexpected paths fail untouched.
    let listing = run("tar", &[list_flag.as_ref(), archive.as_os_str()]).ok_or(Problem::Unpack)?;
    if !listing.status.success() {
        return Err(Problem::Unpack);
    }
    if !entries_ok(&String::from_utf8_lossy(&listing.stdout)) {
        return Err(Problem::NotTrusted);
    }
    let unpacked = run(
        "tar",
        &[
            extract_flag.as_ref(),
            archive.as_os_str(),
            "-C".as_ref(),
            staging.as_os_str(),
        ],
    )
    .is_some_and(|out| out.status.success());
    if !unpacked {
        return Err(Problem::Unpack);
    }
    Ok(())
}

/// Unpacks and checks a Windows `.zip` update using the built-in system `tar`.
fn unpack_and_verify_windows(offer: &Offer, fetched: &Fetched) -> Result<Staged, Problem> {
    // `tar.exe` on Windows handles `.zip` without writing Mark-of-the-Web (`Zone.Identifier`) streams.
    unpack_tar_archive(
        &fetched.zip,
        &fetched.staging,
        "-tf",
        "-xf",
        windows_zip_entries_ok,
    )?;
    let exe = fetched.staging.join(WIN_EXE_NAME);
    if !windows_exe_trusted(&exe, &fetched.staging, offer) {
        return Err(Problem::NotTrusted);
    }
    Ok(Staged {
        bundle: fetched.bundle.clone(),
        staging: fetched.staging.clone(),
        app: exe,
        version: offer.identity(),
    })
}

/// Unpacks and checks a Linux `.tar.gz` update against `target` using the system `tar`.
// TEST:app_install::tests[a_linux_tar_package_is_downloaded_checked_and_staged]
fn unpack_and_verify_linux_for(
    offer: &Offer,
    fetched: &Fetched,
    target: &str,
) -> Result<Staged, Problem> {
    unpack_tar_archive(
        &fetched.zip,
        &fetched.staging,
        "-tzf",
        "-xzf",
        linux_tar_entries_ok,
    )?;
    let pkg_dir = fetched.staging.join(LINUX_ARCHIVE_DIR);
    let exe = pkg_dir.join(LINUX_EXE_NAME);
    if !linux_elf_trusted(&exe, &pkg_dir, offer, target) {
        return Err(Problem::NotTrusted);
    }
    Ok(Staged {
        bundle: fetched.bundle.clone(),
        staging: fetched.staging.clone(),
        app: exe,
        version: offer.identity(),
    })
}

/// [`fetch`] and [`check`] in one call, for tests and for callers that do not show the two steps.
///
/// # Parameters
/// - `offer`, `bundle`, `work`, `options`: as in [`fetch`].
/// - `report`: called when a new [`Step`] starts.
///
/// # Returns
/// The checked package, or why it cannot be installed.
// TEST:app_install::tests[a_package_is_checked_before_it_is_staged]
pub fn prepare(
    offer: &Offer,
    bundle: &Path,
    work: &Path,
    options: &Options,
    report: &dyn Fn(Step),
) -> Result<Staged, Problem> {
    report(Step::Downloading);
    let fetched = fetch(offer, bundle, work, options)?;
    report(Step::Checking);
    check(offer, fetched, options)
}

/// Moves a checked companion file (`build-info.json` or notices) from `staging` into the install folder.
fn replace_companion_file(src: &Path, dst: &Path) {
    if !src.is_file() {
        return;
    }
    if std::fs::rename(src, dst).is_err() && dst.exists() {
        // Windows refuses `rename` over a read-only file; remove the old file once and retry.
        let _ = std::fs::remove_file(dst);
        let _ = std::fs::rename(src, dst);
    }
}

/// Swaps a staged Windows release executable and its companion metadata/notices into the install directory.
fn finish_windows(staged: &Staged) -> Result<(), Problem> {
    let dir = staged
        .bundle
        .parent()
        .ok_or_else(|| Problem::Swap("missing install folder".to_owned()))?;
    let previous = dir.join(PREVIOUS_WIN_EXE);
    if previous.exists() {
        std::fs::remove_file(&previous).map_err(|e| Problem::Swap(e.to_string()))?;
    }
    // Same-volume rename works on Windows even while `Dogr.exe` is running, freeing the path for the new binary.
    std::fs::rename(&staged.bundle, &previous).map_err(|e| Problem::Swap(e.to_string()))?;
    if let Err(why) = std::fs::rename(&staged.app, &staged.bundle) {
        // The way back: `Dogr.exe` must never be missing after a failed update.
        let _ = std::fs::rename(&previous, &staged.bundle);
        return Err(Problem::Swap(why.to_string()));
    }
    replace_companion_file(
        &staged.staging.join(BUILD_INFO_NAME),
        &dir.join(BUILD_INFO_NAME),
    );
    replace_companion_file(&staged.staging.join(NOTICES_NAME), &dir.join(NOTICES_NAME));
    let _ = std::fs::remove_dir_all(&staged.staging);
    Ok(())
}

/// Applies POSIX `0755` executable permissions to a staged Linux file before swapping it into place.
#[cfg(unix)]
fn set_executable_mode(path: &Path) -> Result<(), Problem> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| Problem::Swap(e.to_string()))
}

/// Non-Unix targets have no POSIX permission bits to apply.
#[cfg(not(unix))]
fn set_executable_mode(_path: &Path) -> Result<(), Problem> {
    Ok(())
}

/// Atomically replaces an installed or portable Linux `dogr-app` executable and updates sibling metadata/notices.
fn finish_linux(staged: &Staged) -> Result<(), Problem> {
    let dir = staged
        .bundle
        .parent()
        .ok_or_else(|| Problem::Swap("missing install folder".to_owned()))?;
    let pkg_dir = staged
        .app
        .parent()
        .ok_or_else(|| Problem::Swap("missing staged package folder".to_owned()))?;
    set_executable_mode(&staged.app)?;
    // POSIX rename replaces `dogr-app` atomically while leaving the old binary untouched if rename fails.
    std::fs::rename(&staged.app, &staged.bundle).map_err(|e| Problem::Swap(e.to_string()))?;
    for name in [BUILD_INFO_NAME, NOTICES_NAME, LINUX_LICENSE_NAME] {
        replace_companion_file(&pkg_dir.join(name), &dir.join(name));
    }
    // Extracted portable directories also hold `install.sh`, `.desktop`, and `dogr.svg`; refresh only what is already
    // there so `~/.local/lib/dogr` stays uncluttered.
    for name in [LINUX_INSTALLER_NAME, LINUX_DESKTOP_NAME, LINUX_ICON_NAME] {
        let dst = dir.join(name);
        if dst.exists() {
            let src = pkg_dir.join(name);
            if name == LINUX_INSTALLER_NAME && src.is_file() {
                let _ = set_executable_mode(&src);
            }
            replace_companion_file(&src, &dst);
        }
    }
    let _ = std::fs::remove_dir_all(&staged.staging);
    Ok(())
}

/// Replaces the installed app with the checked one. On macOS the old bundle waits in `.Dogr-previous` (a plain folder to
/// the system, removed by [`clean_up`] when the new app starts); on Windows
/// the running executable moves to `.Dogr-previous.exe` (cleaned up on next launch); on Linux the new `dogr-app`
/// atomically replaces the installed binary.
///
/// # Parameters
/// - `staged`: the result of [`prepare`].
///
/// # Returns
/// `Ok` when the new app is at the installed path; the system's sentence otherwise (the old app is in its place).
// TEST:app_install::tests[the_swap_keeps_the_old_app_aside, the_swap_puts_the_old_app_back_when_it_fails, windows_swap_keeps_previous_and_updates_companion_files, windows_swap_rolls_back_when_second_rename_fails, linux_swap_replaces_binary_and_updates_companion_files]
pub fn finish(staged: &Staged) -> Result<(), Problem> {
    if is_windows_target(&staged.bundle) {
        return finish_windows(staged);
    }
    if is_linux_target(&staged.bundle) {
        return finish_linux(staged);
    }
    let previous = previous_dir(&staged.bundle);
    if previous.exists() {
        std::fs::remove_dir_all(&previous).map_err(|e| Problem::Swap(e.to_string()))?;
    }
    std::fs::rename(&staged.bundle, &previous).map_err(|e| Problem::Swap(e.to_string()))?;
    if let Err(why) = std::fs::rename(&staged.app, &staged.bundle) {
        // The way back: the installed app must never be missing after a failed update.
        let _ = std::fs::rename(&previous, &staged.bundle);
        return Err(Problem::Swap(why.to_string()));
    }
    let _ = std::fs::remove_dir_all(&staged.staging);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_update::{Asset, Offer};

    /// A scratch folder that is removed when it goes out of scope.
    struct Scratch(PathBuf);

    impl Scratch {
        /// Makes a new empty folder under the system's temporary place.
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("dogr-install-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            // The system's temporary place may be a link (`/var` to `/private/var`); work on the real path.
            Self(dir.canonicalize().unwrap())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Writes a bundle-shaped directory for filesystem tests that never run or sign an executable.
    // TEST:app_install[the_swap_keeps_the_old_app_aside,the_swap_puts_the_old_app_back_when_it_fails,leftovers_are_removed_with_the_previous_app,a_running_previous_app_is_not_removed]
    fn marker_bundle(dir: &Path, name: &str, marker: &str) -> PathBuf {
        let app = dir.join(name);
        std::fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        std::fs::write(app.join("Contents/Resources/marker"), marker).unwrap();
        app
    }

    /// Writes a fake app with a signable macOS executable, a plist and a marker file.
    // TEST:app_install[a_package_is_checked_before_it_is_staged]
    ///
    /// # Parameters
    /// - `dir`: the folder that gets `<name>.app`.
    /// - `name`: the folder name, for example `Dogr.app`.
    /// - `id`: the bundle identifier.
    /// - `short`: the short version string.
    /// - `marker`: the content of `Contents/Resources/marker`, to tell two apps apart.
    fn fake_app(dir: &Path, name: &str, id: &str, short: &str, marker: &str) -> PathBuf {
        let app = marker_bundle(dir, name, marker);
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/dogr-app")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleExecutable</key><string>dogr-app</string>
<key>CFBundleShortVersionString</key><string>{short}</string>
</dict></plist>"#
            ),
        )
        .unwrap();
        app
    }

    /// Signs an app ad hoc (a scratch package has no Developer ID). Returns whether `codesign` accepted it.
    fn sign_ad_hoc(app: &Path) -> bool {
        std::process::Command::new("codesign")
            .args(["--force", "--deep", "-s", "-"])
            .arg(app)
            .output()
            .is_ok_and(|out| out.status.success())
    }

    /// Zips an app the way the publisher does (`ditto -c -k --keepParent`). Returns the zip, or `None` without `ditto`.
    fn zip_of(app: &Path, zip: &Path) -> Option<()> {
        std::process::Command::new("ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(app)
            .arg(zip)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|_| ())
    }

    /// An offer for `zip` (its real size and checksum) at version `0.3.0`.
    fn offer_for(zip: &Path) -> Offer {
        Offer {
            version: "0.3.0".into(),
            preview_build: None,
            published: None,
            tag: "v0.3.0-macos-arm64".into(),
            commit: "a".repeat(40),
            zip: Asset {
                name: zip.file_name().unwrap().to_string_lossy().into_owned(),
                size: std::fs::metadata(zip).unwrap().len(),
                sha256: crate::sha256::file_hex(zip).unwrap(),
            },
            installer: None,
            // The installer uses the package, not the optional display text.
            summary: Default::default(),
        }
    }

    /// Formats an absolute path as a `file://` URL accepted by both Unix and Windows `curl`.
    fn file_url(path: &Path) -> String {
        let text = path.to_string_lossy();
        // `canonicalize()` on Windows returns `\\?\C:\...`, which `curl.exe` rejects in a `file://` URL.
        let clean = text.strip_prefix(r"\\?\").unwrap_or(&text);
        if clean.starts_with('/') {
            format!("file://{clean}")
        } else {
            format!("file:///{}", clean.replace('\\', "/"))
        }
    }

    /// The options of a scratch package: it comes from a folder and is signed ad hoc.
    fn scratch_options(downloads: &Path) -> Options {
        Options {
            downloads: Some(file_url(downloads)),
            team: RELEASE_TEAM.into(),
            unsigned: true,
        }
    }

    /// Whether this machine has the tools a full preparation needs (a Mac).
    fn have_tools() -> bool {
        cfg!(target_os = "macos")
            && ["ditto", "codesign", "plutil", "unzip", "zip", "curl"]
                .iter()
                .all(|tool| {
                    std::process::Command::new("which")
                        .arg(tool)
                        .output()
                        .is_ok_and(|out| out.status.success())
                })
    }

    #[test]
    fn the_app_folder_is_found_from_the_executable() {
        assert_eq!(
            running_bundle(Path::new("/Applications/Dogr.app/Contents/MacOS/dogr-app")),
            Some(PathBuf::from("/Applications/Dogr.app"))
        );
        for not_an_app in [
            "/work/dogr/target/debug/dogr-app",
            "/Applications/Dogr.app/Contents/dogr-app",
            "/Applications/Dogr/Contents/MacOS/dogr-app",
            "/Applications/Dogr.app/Other/MacOS/dogr-app",
            "dogr-app",
        ] {
            assert_eq!(running_bundle(Path::new(not_an_app)), None, "{not_an_app}");
        }
    }

    /// Official archives also carry the third-party notices next to the app.
    #[test]
    fn a_zip_may_hold_the_app_and_nothing_else() {
        assert!(zip_entries_ok(
            "Dogr.app/\nDogr.app/Contents/\nDogr.app/Contents/Info.plist\n"
        ));
        assert!(zip_entries_ok(
            "Dogr.app/Contents/x\nThird-Party-Notices.html\n__MACOSX/._Third-Party-Notices.html\n"
        ));
        assert!(zip_entries_ok(
            "Dogr.app/Contents/x\n__MACOSX/\n__MACOSX/Dogr.app/._x\n"
        ));
        for bad in [
            "",
            "__MACOSX/only\n",
            "Dogr.app/x\nother.txt\n",
            "Dogr.app/x\nThird-Party-Notices.html/child\n",
            "Dogr.app/x\nThird-Party-Notices.html.evil\n",
            "Third-Party-Notices.html\n",
            "Dogr.app/x\n/etc/passwd\n",
            "Dogr.app/../../escape\n",
            "Dogr.app/x\n../Dogr.app/y\n",
            "Dogr.app/x\nDogr.app\\y\n",
            "Other.app/Contents/x\n",
            "Dogr.app.evil/x\n",
        ] {
            assert!(!zip_entries_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_team_is_read_from_codesign() {
        // As `codesign -dvv` prints it for a Developer ID app.
        let signed = "Executable=/x/Dogr\nIdentifier=dev.dogr.desktop\nFormat=app bundle with Mach-O thin (arm64)\nAuthority=Developer ID Application: Someone (7X9CQ3AD4W)\nAuthority=Apple Root CA\nTeamIdentifier=7X9CQ3AD4W\nSealed Resources version=2\n";
        assert_eq!(team_of(signed).as_deref(), Some("7X9CQ3AD4W"));
        // Ad hoc: no team.
        assert_eq!(team_of("Signature=adhoc\nTeamIdentifier=not set\n"), None);
        assert_eq!(team_of("Identifier=x\n"), None);
        assert_eq!(team_of("TeamIdentifier=\n"), None);
    }

    #[test]
    fn gatekeeper_must_say_notarized() {
        assert!(notarized(
            "/x/Dogr.app: accepted\nsource=Notarized Developer ID\norigin=Developer ID Application: A (T)\n"
        ));
        // Accepted but not notarized (an old Developer ID app), or refused.
        assert!(!notarized("/x/Dogr.app: accepted\nsource=Developer ID\n"));
        assert!(!notarized(
            "/x/Dogr.app: rejected\nsource=no usable signature\n"
        ));
        assert!(!notarized(""));
    }

    #[test]
    fn only_a_debug_build_can_loosen_the_trust() {
        let env = |name: &str| match name {
            DOWNLOADS_OVERRIDE => Some("file:///tmp/x".to_owned()),
            UNSIGNED_OVERRIDE => Some("1".to_owned()),
            _ => None,
        };
        assert_eq!(Options::from_env(&env, false), Options::strict());
        let loose = Options::from_env(&env, true);
        assert_eq!(loose.downloads.as_deref(), Some("file:///tmp/x"));
        assert!(loose.unsigned);
        assert_eq!(loose.team, RELEASE_TEAM);
        // Only the exact value 1 loosens the signature check; an empty folder is no folder.
        let odd = |name: &str| match name {
            DOWNLOADS_OVERRIDE => Some(" ".to_owned()),
            UNSIGNED_OVERRIDE => Some("yes".to_owned()),
            _ => None,
        };
        assert_eq!(Options::from_env(&odd, true), Options::strict());
        assert!(!Options::strict().unsigned);
    }

    /// A successful directory swap keeps the previous bundle without inspecting any executable.
    #[test]
    fn the_swap_keeps_the_old_app_aside() {
        let place = Scratch::new("swap");
        let bundle = marker_bundle(&place.0, "Dogr.app", "old");
        let staging = staging_dir(&bundle, "0.3.0");
        let app = marker_bundle(&staging, "Dogr.app", "new");
        let staged = Staged {
            bundle: bundle.clone(),
            staging: staging.clone(),
            app,
            version: "0.3.0".into(),
        };
        finish(&staged).expect("swap");
        let read =
            |app: &Path| std::fs::read_to_string(app.join("Contents/Resources/marker")).unwrap();
        assert_eq!(read(&bundle), "new");
        assert_eq!(read(&previous_dir(&bundle)), "old");
        // The copy aside has no `.app` ending, so the system never registers it as a second app.
        assert!(previous_dir(&bundle).extension().is_none());
        assert!(!staging.exists(), "the unpacking folder is removed");
        // The next update replaces the copy aside: one old app only.
        let staging = staging_dir(&bundle, "0.4.0");
        let app = marker_bundle(&staging, "Dogr.app", "newer");
        finish(&Staged {
            bundle: bundle.clone(),
            staging,
            app,
            version: "0.4.0".into(),
        })
        .expect("second swap");
        assert_eq!(read(&bundle), "newer");
        assert_eq!(read(&previous_dir(&bundle)), "new");
    }

    /// A failed directory swap restores the previous bundle on the same filesystem.
    #[test]
    fn the_swap_puts_the_old_app_back_when_it_fails() {
        let place = Scratch::new("rollback");
        let bundle = marker_bundle(&place.0, "Dogr.app", "old");
        // The checked app is missing, so the second rename fails.
        let staged = Staged {
            bundle: bundle.clone(),
            staging: staging_dir(&bundle, "0.3.0"),
            app: place.0.join("missing/Dogr.app"),
            version: "0.3.0".into(),
        };
        assert!(matches!(finish(&staged), Err(Problem::Swap(_))));
        let marker = std::fs::read_to_string(bundle.join("Contents/Resources/marker")).unwrap();
        assert_eq!(marker, "old", "the installed app is back in its place");
        assert!(!previous_dir(&bundle).exists());
    }

    /// Cleanup removes temporary directories and the replaced app, and leaves the installed app and other files alone.
    #[test]
    fn leftovers_are_removed_with_the_previous_app() {
        let place = Scratch::new("clean");
        let bundle = marker_bundle(&place.0, "Dogr.app", "old");
        let _ = marker_bundle(&place.0, PREVIOUS_NAME, "older");
        // What an update done by a version up to 0.4.3 leaves.
        let legacy = marker_bundle(&place.0, LEGACY_PREVIOUS_NAME, "oldest");
        std::fs::create_dir_all(place.0.join(".Dogr-update-0.3.0/Dogr.app")).unwrap();
        std::fs::create_dir_all(place.0.join(".Dogr-update-0.4.0")).unwrap();
        std::fs::write(place.0.join("other.txt"), "keep").unwrap();
        let work = place.0.join("work/updates");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("update.zip"), "x").unwrap();
        clean_up(&bundle, &work);
        assert!(!place.0.join(".Dogr-update-0.3.0").exists());
        assert!(!place.0.join(".Dogr-update-0.4.0").exists());
        assert!(!work.exists());
        assert!(place.0.join("other.txt").exists());
        assert!(bundle.exists());
        assert!(!previous_dir(&bundle).exists());
        assert!(!legacy.exists());
    }

    /// An app that runs from the hidden copy (started by hand as the way back, under either name) does not remove itself.
    #[test]
    fn a_running_previous_app_is_not_removed() {
        for name in [PREVIOUS_NAME, LEGACY_PREVIOUS_NAME] {
            let place = Scratch::new("clean-self");
            let _ = marker_bundle(&place.0, "Dogr.app", "new");
            let running = marker_bundle(&place.0, name, "old");
            let work = place.0.join("work/updates");
            clean_up(&running, &work);
            assert!(running.exists(), "{name} keeps itself");
            assert!(place.0.join("Dogr.app").exists());
        }
    }

    /// A release-shaped archive stages successfully without weakening the signature and identity checks.
    #[test]
    fn a_package_is_checked_before_it_is_staged() {
        if !have_tools() {
            return;
        }
        let place = Scratch::new("prepare");
        let installed = place.0.join("Applications");
        let downloads = place.0.join("downloads");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        let bundle = fake_app(&installed, "Dogr.app", "dev.dogr.desktop", "0.2", "old");
        let build = place.0.join("build");
        std::fs::create_dir_all(&build).unwrap();
        let fresh = fake_app(&build, "Dogr.app", "dev.dogr.desktop", "0.3", "new");
        if !sign_ad_hoc(&fresh) {
            return;
        }
        let zip = downloads.join("Dogr-0.3.0-aaaaaaaa-arm64.zip");
        zip_of(&fresh, &zip).expect("zip");
        // The publisher places the notices beside Dogr.app in the same archive.
        let notices = build.join("Third-Party-Notices.html");
        std::fs::write(&notices, "test notices").unwrap();
        assert!(
            std::process::Command::new("zip")
                .arg("-j")
                .arg(&zip)
                .arg(&notices)
                .output()
                .unwrap()
                .status
                .success()
        );
        let offer = offer_for(&zip);
        let work = place.0.join("work");
        let steps = std::cell::RefCell::new(Vec::new());
        let staged = prepare(&offer, &bundle, &work, &scratch_options(&downloads), &|s| {
            steps.borrow_mut().push(s)
        })
        .expect("a good scratch package is staged");
        assert_eq!(steps.into_inner(), vec![Step::Downloading, Step::Checking]);
        assert_eq!(staged.app, installed.join(".Dogr-update-0.3.0/Dogr.app"));
        assert!(staged.app.join("Contents/MacOS/dogr-app").is_file());
        assert!(!work.exists(), "the downloaded zip is removed");
        // The installed app was not touched.
        let old = std::fs::read_to_string(bundle.join("Contents/Resources/marker")).unwrap();
        assert_eq!(old, "old");
        // The same package under the rules of a release: it has no Developer ID team, so it is refused, and
        // nothing is left next to the installed app.
        let strict = Options {
            unsigned: false,
            ..scratch_options(&downloads)
        };
        let refused = prepare(&offer, &bundle, &work, &strict, &|_| {});
        assert_eq!(refused, Err(Problem::NotTrusted));
        assert!(!installed.join(".Dogr-update-0.3.0").exists());
        // Another app's identifier or another version is refused as well, signed or not.
        for (id, short) in [("dev.other.app", "0.3"), ("dev.dogr.desktop", "0.9")] {
            let other = place.0.join(format!("other-{short}"));
            std::fs::create_dir_all(&other).unwrap();
            let app = fake_app(&other, "Dogr.app", id, short, "x");
            assert!(sign_ad_hoc(&app));
            let zip = downloads.join("Dogr-0.3.0-bbbbbbbb-arm64.zip");
            zip_of(&app, &zip).expect("zip");
            let offer = offer_for(&zip);
            let refused = prepare(
                &offer,
                &bundle,
                &work,
                &scratch_options(&downloads),
                &|_| {},
            );
            assert_eq!(refused, Err(Problem::NotTrusted), "{id} {short}");
        }
        // An unsigned app (no seal at all) is refused even in the loose mode: its signature does not hold.
        let bare = place.0.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        let app = fake_app(&bare, "Dogr.app", "dev.dogr.desktop", "0.3", "x");
        let _ = std::process::Command::new("codesign")
            .args(["--remove-signature"])
            .arg(app.join("Contents/MacOS/dogr-app"))
            .output();
        let zip = downloads.join("Dogr-0.3.0-cccccccc-arm64.zip");
        zip_of(&app, &zip).expect("zip");
        let offer = offer_for(&zip);
        let refused = prepare(
            &offer,
            &bundle,
            &work,
            &scratch_options(&downloads),
            &|_| {},
        );
        assert_eq!(refused, Err(Problem::NotTrusted));
    }

    #[test]
    fn a_preview_package_stages_under_its_preview_identity_and_checks_commit() {
        if !have_tools() {
            return;
        }
        let place = Scratch::new("preview-prepare");
        let installed = place.0.join("Applications");
        let downloads = place.0.join("downloads");
        let build = place.0.join("build");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::create_dir_all(&build).unwrap();
        let bundle = fake_app(&installed, "Dogr.app", "dev.dogr.desktop", "0.3", "old");
        let fresh = fake_app(&build, "Dogr.app", "dev.dogr.desktop", "0.3", "new");
        let commit = "a".repeat(40);
        // Add `DogrGitCommitFull` the way `package-macos.sh` writes it.
        let plist = fresh.join("Contents/Info.plist");
        let text = std::fs::read_to_string(&plist).unwrap().replace(
            "</dict>",
            &format!("<key>DogrGitCommitFull</key><string>{commit}</string>\n</dict>"),
        );
        std::fs::write(&plist, text).unwrap();
        if !sign_ad_hoc(&fresh) {
            return;
        }
        let zip = downloads.join("Dogr-0.3.0-aaaaaaaa-arm64.zip");
        zip_of(&fresh, &zip).expect("zip");
        let mut offer = offer_for(&zip);
        offer.preview_build = Some(2);
        let work = place.0.join("work");
        let staged = prepare(
            &offer,
            &bundle,
            &work,
            &scratch_options(&downloads),
            &|_| {},
        )
        .expect("preview package stages with plain Info.plist version");
        assert_eq!(staged.version, "0.3.0-preview.2");
        assert_eq!(
            staged.app,
            installed.join(".Dogr-update-0.3.0-preview.2/Dogr.app")
        );
        // A package whose `DogrGitCommitFull` disagrees with the offer is refused.
        let mut wrong_commit = offer;
        wrong_commit.commit = "b".repeat(40);
        let refused = prepare(
            &wrong_commit,
            &bundle,
            &work,
            &scratch_options(&downloads),
            &|_| {},
        );
        assert_eq!(refused, Err(Problem::NotTrusted));
    }

    #[test]
    fn a_damaged_download_is_refused() {
        if !have_tools() {
            return;
        }
        let place = Scratch::new("damaged");
        let installed = place.0.join("Applications");
        let downloads = place.0.join("downloads");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        let bundle = fake_app(&installed, "Dogr.app", "dev.dogr.desktop", "0.2", "old");
        let zip = downloads.join("Dogr-0.3.0-aaaaaaaa-arm64.zip");
        std::fs::write(&zip, b"not really a zip").unwrap();
        let mut offer = offer_for(&zip);
        let work = place.0.join("work");
        // Another checksum, then another size: both are told from a whole download.
        offer.zip.sha256 = "0".repeat(64);
        let got = prepare(
            &offer,
            &bundle,
            &work,
            &scratch_options(&downloads),
            &|_| {},
        );
        assert_eq!(got, Err(Problem::Damaged));
        let mut offer = offer_for(&zip);
        offer.zip.size += 1;
        let got = prepare(
            &offer,
            &bundle,
            &work,
            &scratch_options(&downloads),
            &|_| {},
        );
        assert!(
            matches!(got, Err(Problem::Download(_)) | Err(Problem::Damaged)),
            "{got:?}"
        );
        // Right size and checksum but not a zip: it cannot be opened.
        let offer = offer_for(&zip);
        let got = prepare(
            &offer,
            &bundle,
            &work,
            &scratch_options(&downloads),
            &|_| {},
        );
        assert_eq!(got, Err(Problem::Unpack));
        assert!(
            !installed.join(".Dogr-update-0.3.0").exists(),
            "nothing is left behind"
        );
        assert!(!work.exists());
    }

    #[test]
    fn a_missing_download_says_what_curl_said() {
        if !have_tools() {
            return;
        }
        let place = Scratch::new("missing");
        let installed = place.0.join("Applications");
        std::fs::create_dir_all(&installed).unwrap();
        let bundle = fake_app(&installed, "Dogr.app", "dev.dogr.desktop", "0.2", "old");
        let offer = Offer {
            version: "0.3.0".into(),
            preview_build: None,
            published: None,
            tag: "v0.3.0-macos-arm64".into(),
            commit: "a".repeat(40),
            zip: Asset {
                name: "Dogr-0.3.0-aaaaaaaa-arm64.zip".into(),
                size: 10,
                sha256: "0".repeat(64),
            },
            installer: None,
            // The release summary is display-only and not part of this check.
            summary: Default::default(),
        };
        let got = prepare(
            &offer,
            &bundle,
            &place.0.join("work"),
            &scratch_options(&place.0.join("nothing-here")),
            &|_| {},
        );
        assert!(matches!(got, Err(Problem::Download(why)) if !why.is_empty()));
        assert!(!installed.join(".Dogr-update-0.3.0").exists());
    }

    #[test]
    fn a_copy_that_is_not_an_app_cannot_be_replaced() {
        let place = Scratch::new("nothere");
        let offer = Offer {
            version: "0.3.0".into(),
            preview_build: None,
            published: None,
            tag: "v0.3.0-macos-arm64".into(),
            commit: "a".repeat(40),
            zip: Asset {
                name: "Dogr-0.3.0-aaaaaaaa-arm64.zip".into(),
                size: 10,
                sha256: "0".repeat(64),
            },
            installer: None,
            // The release summary is display-only and not part of this check.
            summary: Default::default(),
        };
        // No `Contents/Info.plist`: not an app folder.
        let got = prepare(
            &offer,
            &place.0.join("Dogr.app"),
            &place.0.join("work"),
            &Options::strict(),
            &|_| {},
        );
        assert_eq!(got, Err(Problem::NotHere));
    }

    /// Builds a minimal synthetic PE32+ executable matching `tools/windows_package.py` validation headers.
    fn fake_pe(machine: u16, magic: u16, subsystem: u16, flags: u16, payload: &[u8]) -> Vec<u8> {
        let pe_offset: usize = 64;
        let optional_size: u16 = 112;
        let section_offset = pe_offset + 24 + usize::from(optional_size);
        let headers_end = section_offset + 40;
        let mut bytes = vec![0u8; headers_end + payload.len().max(64)];
        bytes[0..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&(pe_offset as u32).to_le_bytes());
        bytes[pe_offset..pe_offset + 4].copy_from_slice(b"PE\0\0");
        bytes[pe_offset + 4..pe_offset + 6].copy_from_slice(&machine.to_le_bytes());
        bytes[pe_offset + 6..pe_offset + 8].copy_from_slice(&1u16.to_le_bytes());
        bytes[pe_offset + 20..pe_offset + 22].copy_from_slice(&optional_size.to_le_bytes());
        bytes[pe_offset + 22..pe_offset + 24].copy_from_slice(&flags.to_le_bytes());
        let opt = pe_offset + 24;
        bytes[opt..opt + 2].copy_from_slice(&magic.to_le_bytes());
        bytes[opt + 68..opt + 70].copy_from_slice(&subsystem.to_le_bytes());
        bytes[headers_end..headers_end + payload.len()].copy_from_slice(payload);
        bytes
    }

    /// Writes `build-info.json` formatted like `tools/windows_package.py::build_info`.
    fn write_windows_build_info(
        dir: &Path,
        version: &str,
        commit: &str,
        target: &str,
        profile: &str,
    ) {
        let json = serde_json::json!({
            "version": version,
            "commit": commit,
            "target": target,
            "profile": profile,
        });
        std::fs::write(dir.join(BUILD_INFO_NAME), json.to_string()).unwrap();
    }

    /// Whether host CLI tools (`tar` with libarchive `bsdtar`, `curl`, and `zip` on Unix) can run the Windows ZIP
    /// preparation round-trip. GNU `tar` on Linux does not read `.zip` archives.
    fn have_windows_zip_tools() -> bool {
        let Ok(tar) = std::process::Command::new("tar").arg("--version").output() else {
            return false;
        };
        let tar_version = format!(
            "{}{}",
            String::from_utf8_lossy(&tar.stdout),
            String::from_utf8_lossy(&tar.stderr)
        );
        if !tar.status.success() || !tar_version.contains("bsdtar") {
            return false;
        }
        let needed: &[&str] = if cfg!(windows) {
            &["curl"]
        } else {
            &["curl", "zip"]
        };
        needed.iter().all(|tool| {
            std::process::Command::new(tool)
                .arg("--version")
                .output()
                .is_ok()
        })
    }

    #[test]
    fn the_windows_exe_is_found_from_an_installed_folder() {
        let place = Scratch::new("win-running");
        let installed = place.0.join("Programs/Dogr");
        std::fs::create_dir_all(&installed).unwrap();
        let exe = installed.join("Dogr.exe");
        std::fs::write(&exe, b"exe").unwrap();
        // Without sibling `build-info.json`, even `Dogr.exe` is not eligible for in-place replacement.
        assert_eq!(running_windows_exe(&exe), None);

        std::fs::write(installed.join("build-info.json"), "{}").unwrap();
        assert_eq!(running_windows_exe(&exe), Some(exe.clone()));

        let lower = installed.join("dogr.exe");
        assert_eq!(running_windows_exe(&lower), Some(lower));

        let cargo_bin = place.0.join("target/release/dogr-app.exe");
        std::fs::create_dir_all(cargo_bin.parent().unwrap()).unwrap();
        std::fs::write(&cargo_bin, b"exe").unwrap();
        std::fs::write(cargo_bin.parent().unwrap().join("build-info.json"), "{}").unwrap();
        assert_eq!(running_windows_exe(&cargo_bin), None);
    }

    #[test]
    fn a_windows_zip_may_hold_only_the_release_files() {
        assert!(windows_zip_entries_ok(
            "Dogr.exe\nbuild-info.json\nThird-Party-Notices.html\n"
        ));
        assert!(windows_zip_entries_ok("Dogr.exe\r\nbuild-info.json\r\n"));
        assert!(windows_zip_entries_ok("./Dogr.exe\n./build-info.json\n"));
        for bad in [
            "",
            "Dogr.exe\n",
            "build-info.json\n",
            "Dogr.exe\nbuild-info.json\nextra.txt\n",
            "Dogr.exe\nbuild-info.json\n../Dogr.exe\n",
            "Dogr.exe\nbuild-info.json\n..\\Dogr.exe\n",
            "Dogr.exe\nbuild-info.json\n/etc/passwd\n",
            "Dogr.exe\nbuild-info.json\nC:Dogr.exe\n",
            "Dogr.exe/child\nbuild-info.json\n",
        ] {
            assert!(!windows_zip_entries_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_windows_executable_must_carry_pe_headers_stamp_and_metadata() {
        let place = Scratch::new("win-trust");
        let staging = place.0.join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let commit = "b".repeat(40);
        let offer = Offer {
            version: "0.3.0".into(),
            preview_build: None,
            published: None,
            tag: "v0.3.0-windows-x86_64".into(),
            commit: commit.clone(),
            zip: Asset {
                name: format!("Dogr-0.3.0-{}-windows-x86_64.zip", &commit[..12]),
                size: 100,
                sha256: "0".repeat(64),
            },
            installer: None,
            summary: Default::default(),
        };
        let exe = staging.join("Dogr.exe");
        let stamp = format!("DOGR-BUILD:0.3.0:{commit}:release\0");
        std::fs::write(&exe, fake_pe(0x8664, 0x020B, 2, 0x0002, stamp.as_bytes())).unwrap();
        write_windows_build_info(&staging, "0.3.0", &commit, "windows-x86_64", "release");
        std::fs::write(staging.join("Third-Party-Notices.html"), "notices").unwrap();
        assert!(windows_exe_trusted(&exe, &staging, &offer));

        // Stamp split across read buffer boundary (256 KiB) must still match.
        let mut chunked = fake_pe(0x8664, 0x020B, 2, 0x0002, b"pad");
        chunked.resize(256 * 1024 - 10, 0x90);
        chunked.extend_from_slice(stamp.as_bytes());
        std::fs::write(&exe, &chunked).unwrap();
        assert!(windows_exe_trusted(&exe, &staging, &offer));

        // Reject wrong architecture, PE32 (32-bit), console subsystem, DLL flag, or mismatched stamp/metadata.
        for (bad_pe, label) in [
            (
                fake_pe(0x014C, 0x020B, 2, 0x0002, stamp.as_bytes()),
                "x86 machine",
            ),
            (
                fake_pe(0x8664, 0x010B, 2, 0x0002, stamp.as_bytes()),
                "PE32 magic",
            ),
            (
                fake_pe(0x8664, 0x020B, 3, 0x0002, stamp.as_bytes()),
                "CUI subsystem",
            ),
            (
                fake_pe(0x8664, 0x020B, 2, 0x2002, stamp.as_bytes()),
                "DLL flag",
            ),
            (
                fake_pe(
                    0x8664,
                    0x020B,
                    2,
                    0x0002,
                    format!("DOGR-BUILD:0.3.0:{commit}:debug\0").as_bytes(),
                ),
                "debug profile stamp",
            ),
            (b"not a pe binary".to_vec(), "non-PE"),
        ] {
            std::fs::write(&exe, bad_pe).unwrap();
            assert!(!windows_exe_trusted(&exe, &staging, &offer), "{label}");
        }

        // Restore valid PE, then verify bad `build-info.json` fails.
        std::fs::write(&exe, fake_pe(0x8664, 0x020B, 2, 0x0002, stamp.as_bytes())).unwrap();
        write_windows_build_info(&staging, "0.2.9", &commit, "windows-x86_64", "release");
        assert!(!windows_exe_trusted(&exe, &staging, &offer));
        write_windows_build_info(&staging, "0.3.0", &commit, "linux-x86_64", "release");
        assert!(!windows_exe_trusted(&exe, &staging, &offer));
        write_windows_build_info(&staging, "0.3.0", &commit, "windows-x86_64", "debug");
        assert!(!windows_exe_trusted(&exe, &staging, &offer));
    }

    #[test]
    fn windows_swap_keeps_previous_and_updates_companion_files() {
        let place = Scratch::new("win-swap");
        let dir = place.0.join("Programs/Dogr");
        std::fs::create_dir_all(&dir).unwrap();
        let installed = dir.join("Dogr.exe");
        std::fs::write(&installed, b"old-exe").unwrap();
        std::fs::write(dir.join("build-info.json"), r#"{"version":"0.2.0"}"#).unwrap();
        std::fs::write(dir.join("Third-Party-Notices.html"), "old-notices").unwrap();
        std::fs::write(dir.join("unins000.exe"), "inno-uninstaller").unwrap();

        let staging = dir.join(".Dogr-update-0.3.0");
        std::fs::create_dir_all(&staging).unwrap();
        let new_exe = staging.join("Dogr.exe");
        std::fs::write(&new_exe, b"new-exe").unwrap();
        std::fs::write(staging.join("build-info.json"), r#"{"version":"0.3.0"}"#).unwrap();
        std::fs::write(staging.join("Third-Party-Notices.html"), "new-notices").unwrap();

        let staged = Staged {
            bundle: installed.clone(),
            staging: staging.clone(),
            app: new_exe,
            version: "0.3.0".into(),
        };
        assert_eq!(staged.launch_path(), Some(installed.as_path()));
        finish(&staged).unwrap();

        assert_eq!(std::fs::read(&installed).unwrap(), b"new-exe");
        assert_eq!(
            std::fs::read_to_string(dir.join("build-info.json")).unwrap(),
            r#"{"version":"0.3.0"}"#
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("Third-Party-Notices.html")).unwrap(),
            "new-notices"
        );
        assert_eq!(
            std::fs::read(dir.join(".Dogr-previous.exe")).unwrap(),
            b"old-exe"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("unins000.exe")).unwrap(),
            "inno-uninstaller"
        );
        assert!(!staging.exists());

        // Next launch cleans up `.Dogr-previous.exe` and any old staging directories.
        let leftover = dir.join(".Dogr-update-0.2.9");
        let work = place.0.join("work");
        std::fs::create_dir_all(&leftover).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        clean_up(&installed, &work);
        assert!(!dir.join(".Dogr-previous.exe").exists());
        assert!(!leftover.exists());
        assert!(!work.exists());
    }

    #[test]
    fn windows_swap_rolls_back_when_second_rename_fails() {
        let place = Scratch::new("win-rollback");
        let dir = place.0.join("Programs/Dogr");
        std::fs::create_dir_all(&dir).unwrap();
        let installed = dir.join("Dogr.exe");
        std::fs::write(&installed, b"old-exe").unwrap();
        std::fs::write(dir.join("build-info.json"), r#"{"version":"0.2.0"}"#).unwrap();

        let staging = dir.join(".Dogr-update-0.3.0");
        std::fs::create_dir_all(&staging).unwrap();
        let staged = Staged {
            bundle: installed.clone(),
            staging,
            app: dir.join(".Dogr-update-0.3.0/missing.exe"),
            version: "0.3.0".into(),
        };
        assert!(matches!(finish(&staged), Err(Problem::Swap(_))));
        assert_eq!(std::fs::read(&installed).unwrap(), b"old-exe");
        assert!(!dir.join(".Dogr-previous.exe").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("build-info.json")).unwrap(),
            r#"{"version":"0.2.0"}"#
        );
    }

    #[test]
    fn a_windows_zip_package_is_downloaded_checked_and_staged() {
        if !have_windows_zip_tools() {
            return;
        }
        let place = Scratch::new("win-prepare");
        let installed = place.0.join("Programs/Dogr");
        let downloads = place.0.join("downloads");
        let source = place.0.join("source");
        let work = place.0.join("work");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::create_dir_all(&source).unwrap();

        let exe = installed.join("Dogr.exe");
        std::fs::write(&exe, b"old-exe").unwrap();
        std::fs::write(installed.join("build-info.json"), r#"{"version":"0.2.0"}"#).unwrap();

        let commit = "c".repeat(40);
        let stamp = format!("DOGR-BUILD:0.3.0:{commit}:release\0");
        std::fs::write(
            source.join("Dogr.exe"),
            fake_pe(0x8664, 0x020B, 2, 0x0002, stamp.as_bytes()),
        )
        .unwrap();
        write_windows_build_info(&source, "0.3.0", &commit, "windows-x86_64", "release");
        std::fs::write(source.join("Third-Party-Notices.html"), "notices").unwrap();

        let zip_name = format!("Dogr-0.3.0-{}-windows-x86_64.zip", &commit[..12]);
        let zip_path = downloads.join(&zip_name);
        let zipped = if cfg!(windows) {
            std::process::Command::new("tar")
                .current_dir(&source)
                .args(["-a", "-c", "-f"])
                .arg(&zip_path)
                .args(["Dogr.exe", "build-info.json", "Third-Party-Notices.html"])
                .output()
        } else {
            std::process::Command::new("zip")
                .current_dir(&source)
                .arg("-q")
                .arg(&zip_path)
                .args(["Dogr.exe", "build-info.json", "Third-Party-Notices.html"])
                .output()
        }
        .unwrap();
        assert!(zipped.status.success(), "{zipped:?}");

        let offer = Offer {
            version: "0.3.0".into(),
            preview_build: None,
            published: None,
            tag: "v0.3.0-windows-x86_64".into(),
            commit: commit.clone(),
            zip: Asset {
                name: zip_name,
                size: std::fs::metadata(&zip_path).unwrap().len(),
                sha256: crate::sha256::file_hex(&zip_path).unwrap(),
            },
            installer: None,
            summary: Default::default(),
        };
        let steps = std::cell::RefCell::new(Vec::new());
        let staged = prepare(&offer, &exe, &work, &scratch_options(&downloads), &|step| {
            steps.borrow_mut().push(step)
        })
        .unwrap();
        assert_eq!(*steps.borrow(), [Step::Downloading, Step::Checking]);
        assert_eq!(staged.launch_path(), Some(exe.as_path()));
        assert_eq!(staged.bundle, exe);
        assert!(staged.app.is_file());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old-exe");

        // An archive carrying an unexpected file is refused before installation.
        std::fs::write(source.join("unexpected.txt"), "bad").unwrap();
        let _ = std::fs::remove_file(&zip_path);
        let bad_zip = if cfg!(windows) {
            std::process::Command::new("tar")
                .current_dir(&source)
                .args(["-a", "-c", "-f"])
                .arg(&zip_path)
                .args(["Dogr.exe", "build-info.json", "unexpected.txt"])
                .output()
        } else {
            std::process::Command::new("zip")
                .current_dir(&source)
                .arg("-q")
                .arg(&zip_path)
                .args(["Dogr.exe", "build-info.json", "unexpected.txt"])
                .output()
        }
        .unwrap();
        assert!(bad_zip.status.success());
        let bad_offer = Offer {
            zip: Asset {
                size: std::fs::metadata(&zip_path).unwrap().len(),
                sha256: crate::sha256::file_hex(&zip_path).unwrap(),
                ..offer.zip.clone()
            },
            ..offer
        };
        assert_eq!(
            prepare(
                &bad_offer,
                &exe,
                &work,
                &scratch_options(&downloads),
                &|_| {}
            ),
            Err(Problem::NotTrusted)
        );
    }

    /// Writes a synthetic 64-bit little-endian ELF binary carrying `payload` for header and stamp tests.
    fn fake_elf(e_type: u16, machine: u16, class: u8, data: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; 64 + payload.len()];
        bytes[..4].copy_from_slice(b"\x7fELF");
        bytes[4] = class;
        bytes[5] = data;
        bytes[6] = 1;
        bytes[16..18].copy_from_slice(&e_type.to_le_bytes());
        bytes[18..20].copy_from_slice(&machine.to_le_bytes());
        bytes[20..24].copy_from_slice(&1u32.to_le_bytes());
        bytes[64..64 + payload.len()].copy_from_slice(payload);
        bytes
    }

    /// Whether host CLI tools (`tar`, `curl`) can run the Linux `.tar.gz` preparation round-trip.
    fn have_linux_tar_tools() -> bool {
        ["tar", "curl"].iter().all(|tool| {
            std::process::Command::new(tool)
                .arg("--version")
                .output()
                .is_ok()
        })
    }

    #[test]
    fn the_linux_exe_is_found_from_an_installed_folder() {
        let place = Scratch::new("linux-running");
        let installed = place.0.join(".local/lib/dogr");
        std::fs::create_dir_all(&installed).unwrap();
        let exe = installed.join("dogr-app");
        std::fs::write(&exe, b"elf").unwrap();
        assert_eq!(running_linux_exe(&exe), None);

        // Old `install.sh` copies carried `LICENSE` and `Third-Party-Notices.html` without `build-info.json`.
        std::fs::write(installed.join("LICENSE"), "Apache-2.0").unwrap();
        assert_eq!(running_linux_exe(&exe), None);
        std::fs::write(installed.join("Third-Party-Notices.html"), "notices").unwrap();
        assert_eq!(running_linux_exe(&exe), Some(exe.clone()));

        // Portable and current `install.sh` directories carry `build-info.json`.
        let portable = place.0.join("portable/dogr");
        std::fs::create_dir_all(&portable).unwrap();
        let p_exe = portable.join("dogr-app");
        std::fs::write(&p_exe, b"elf").unwrap();
        std::fs::write(portable.join("build-info.json"), "{}").unwrap();
        assert_eq!(running_linux_exe(&p_exe), Some(p_exe));

        // A macOS `.app` bundle executable must never be misdetected as a standalone Linux binary.
        let mac = place.0.join("Dogr.app/Contents/MacOS");
        std::fs::create_dir_all(&mac).unwrap();
        let mac_exe = mac.join("dogr-app");
        std::fs::write(&mac_exe, b"macho").unwrap();
        std::fs::write(mac.join("build-info.json"), "{}").unwrap();
        assert_eq!(running_linux_exe(&mac_exe), None);
    }

    #[test]
    fn a_linux_tar_may_hold_only_the_release_files() {
        assert!(linux_tar_entries_ok(
            "dogr/dogr-app\ndogr/build-info.json\ndogr/Third-Party-Notices.html\ndogr/LICENSE\ndogr/install.sh\ndogr/dev.dogr.desktop.desktop\ndogr/dogr.svg\n"
        ));
        assert!(linux_tar_entries_ok(
            "./dogr/\n./dogr/dogr-app\n./dogr/build-info.json\n"
        ));
        for bad in [
            "",
            "dogr/dogr-app\n",
            "dogr/build-info.json\n",
            "dogr/dogr-app\ndogr/dogr-app\ndogr/build-info.json\n",
            "dogr/dogr-app\ndogr/build-info.json\ndogr/extra.txt\n",
            "dogr-app\nbuild-info.json\n",
            "dogr/dogr-app\ndogr/build-info.json\n../dogr/dogr-app\n",
            "dogr/dogr-app\ndogr/build-info.json\ndogr\\extra\n",
            "dogr/dogr-app\ndogr/build-info.json\n/etc/passwd\n",
            "dogr/dogr-app/sub\ndogr/build-info.json\n",
        ] {
            assert!(!linux_tar_entries_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_linux_executable_must_carry_elf_headers_stamp_and_metadata() {
        let place = Scratch::new("linux-trust");
        let pkg_dir = place.0.join("staging/dogr");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        let commit = "d".repeat(40);
        let stamp = format!("DOGR-BUILD:0.3.5:{commit}:release\0");
        for (target, machine) in [("linux-x86_64", 0x003E), ("linux-arm64", 0x00B7)] {
            let offer = Offer {
                version: "0.3.5".into(),
                preview_build: None,
                published: None,
                tag: "v0.3.5".into(),
                commit: commit.clone(),
                zip: Asset {
                    name: format!("Dogr-0.3.5-{}-{target}.tar.gz", &commit[..12]),
                    size: 100,
                    sha256: "0".repeat(64),
                },
                installer: None,
                summary: Default::default(),
            };
            let exe = pkg_dir.join("dogr-app");
            std::fs::write(&exe, fake_elf(3, machine, 2, 1, stamp.as_bytes())).unwrap();
            write_windows_build_info(&pkg_dir, "0.3.5", &commit, target, "release");
            std::fs::write(pkg_dir.join("Third-Party-Notices.html"), "notices").unwrap();
            assert!(
                linux_elf_trusted(&exe, &pkg_dir, &offer, target),
                "{target}"
            );
            // Cross-arch binary must be refused even when `build-info.json` claims the expected target.
            let wrong_arch = if machine == 0x003E { 0x00B7 } else { 0x003E };
            std::fs::write(&exe, fake_elf(3, wrong_arch, 2, 1, stamp.as_bytes())).unwrap();
            assert!(!linux_elf_trusted(&exe, &pkg_dir, &offer, target));
        }

        // Reject 32-bit ELF, big-endian ELF, non-executable `ET_REL`, missing stamp, and wrong profile.
        let offer = Offer {
            version: "0.3.5".into(),
            preview_build: None,
            published: None,
            tag: "v0.3.5".into(),
            commit: commit.clone(),
            zip: Asset {
                name: format!("Dogr-0.3.5-{}-linux-x86_64.tar.gz", &commit[..12]),
                size: 100,
                sha256: "0".repeat(64),
            },
            installer: None,
            summary: Default::default(),
        };
        let exe = pkg_dir.join("dogr-app");
        write_windows_build_info(&pkg_dir, "0.3.5", &commit, "linux-x86_64", "release");
        for (bad_elf, label) in [
            (fake_elf(3, 0x003E, 1, 1, stamp.as_bytes()), "32-bit ELF"),
            (
                fake_elf(3, 0x003E, 2, 2, stamp.as_bytes()),
                "big-endian ELF",
            ),
            (fake_elf(1, 0x003E, 2, 1, stamp.as_bytes()), "ET_REL ELF"),
            (
                fake_elf(
                    3,
                    0x003E,
                    2,
                    1,
                    format!("DOGR-BUILD:0.3.5:{commit}:debug\0").as_bytes(),
                ),
                "debug profile stamp",
            ),
            (b"not an elf binary".to_vec(), "non-ELF"),
        ] {
            std::fs::write(&exe, bad_elf).unwrap();
            assert!(
                !linux_elf_trusted(&exe, &pkg_dir, &offer, "linux-x86_64"),
                "{label}"
            );
        }

        // Valid binary with unexpected extra file or symlink inside `dogr/` must be rejected.
        std::fs::write(&exe, fake_elf(3, 0x003E, 2, 1, stamp.as_bytes())).unwrap();
        assert!(linux_elf_trusted(&exe, &pkg_dir, &offer, "linux-x86_64"));
        std::fs::write(pkg_dir.join("unexpected.txt"), "bad").unwrap();
        assert!(!linux_elf_trusted(&exe, &pkg_dir, &offer, "linux-x86_64"));
        let _ = std::fs::remove_file(pkg_dir.join("unexpected.txt"));
        #[cfg(unix)]
        {
            let link_notices = pkg_dir.join("Third-Party-Notices.html");
            let _ = std::fs::remove_file(&link_notices);
            std::os::unix::fs::symlink("/etc/passwd", &link_notices).unwrap();
            assert!(!linux_elf_trusted(&exe, &pkg_dir, &offer, "linux-x86_64"));
            let _ = std::fs::remove_file(&link_notices);
            std::fs::write(&link_notices, "notices").unwrap();
        }
        write_windows_build_info(&pkg_dir, "0.3.5", &commit, "linux-x86_64", "debug");
        assert!(!linux_elf_trusted(&exe, &pkg_dir, &offer, "linux-x86_64"));
    }

    #[test]
    fn linux_swap_replaces_binary_and_updates_companion_files() {
        let place = Scratch::new("linux-swap");
        let dir = place.0.join(".local/lib/dogr");
        std::fs::create_dir_all(&dir).unwrap();
        let installed = dir.join("dogr-app");
        std::fs::write(&installed, b"old-elf").unwrap();
        std::fs::write(dir.join("build-info.json"), r#"{"version":"0.3.4"}"#).unwrap();
        std::fs::write(dir.join("Third-Party-Notices.html"), "old-notices").unwrap();
        std::fs::write(dir.join("LICENSE"), "old-license").unwrap();

        let pkg_dir = dir.join(".Dogr-update-0.3.5/dogr");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        let new_exe = pkg_dir.join("dogr-app");
        std::fs::write(&new_exe, b"new-elf").unwrap();
        std::fs::write(pkg_dir.join("build-info.json"), r#"{"version":"0.3.5"}"#).unwrap();
        std::fs::write(pkg_dir.join("Third-Party-Notices.html"), "new-notices").unwrap();
        std::fs::write(pkg_dir.join("LICENSE"), "Apache-2.0").unwrap();
        std::fs::write(pkg_dir.join("install.sh"), "#!/bin/sh\n").unwrap();

        let staged = Staged {
            bundle: installed.clone(),
            staging: dir.join(".Dogr-update-0.3.5"),
            app: new_exe,
            version: "0.3.5".into(),
        };
        assert_eq!(staged.launch_path(), Some(installed.as_path()));
        finish(&staged).unwrap();

        assert_eq!(std::fs::read(&installed).unwrap(), b"new-elf");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&installed).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("build-info.json")).unwrap(),
            r#"{"version":"0.3.5"}"#
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("Third-Party-Notices.html")).unwrap(),
            "new-notices"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("LICENSE")).unwrap(),
            "Apache-2.0"
        );
        // `~/.local/lib/dogr` did not contain `install.sh`, so it is not copied there unnecessarily.
        assert!(!dir.join("install.sh").exists());
        assert!(!staged.staging.exists());
    }

    #[test]
    fn a_linux_tar_package_is_downloaded_checked_and_staged() {
        if !have_linux_tar_tools() {
            return;
        }
        let place = Scratch::new("linux-prepare");
        let installed = place.0.join("portable/dogr");
        let downloads = place.0.join("downloads");
        let src_root = place.0.join("src");
        let src_pkg = src_root.join("dogr");
        let work = place.0.join("work");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::create_dir_all(&src_pkg).unwrap();

        let exe = installed.join("dogr-app");
        std::fs::write(&exe, b"old-elf").unwrap();
        std::fs::write(installed.join("build-info.json"), r#"{"version":"0.3.4"}"#).unwrap();

        let tar_target = host_linux_target().unwrap_or("linux-x86_64");
        let machine = linux_elf_machine(tar_target).unwrap();
        let commit = "e".repeat(40);
        let stamp = format!("DOGR-BUILD:0.3.5:{commit}:release\0");
        std::fs::write(
            src_pkg.join("dogr-app"),
            fake_elf(3, machine, 2, 1, stamp.as_bytes()),
        )
        .unwrap();
        write_windows_build_info(&src_pkg, "0.3.5", &commit, tar_target, "release");
        std::fs::write(src_pkg.join("Third-Party-Notices.html"), "notices").unwrap();
        std::fs::write(src_pkg.join("LICENSE"), "Apache-2.0").unwrap();
        std::fs::write(src_pkg.join("install.sh"), "#!/bin/sh\n").unwrap();
        std::fs::write(
            src_pkg.join("dev.dogr.desktop.desktop"),
            "[Desktop Entry]\n",
        )
        .unwrap();
        std::fs::write(src_pkg.join("dogr.svg"), "<svg/>\n").unwrap();

        let tar_name = format!("Dogr-0.3.5-{}-{tar_target}.tar.gz", &commit[..12]);
        let tar_path = downloads.join(&tar_name);
        let tarred = std::process::Command::new("tar")
            .current_dir(&src_root)
            .args(["-czf"])
            .arg(&tar_path)
            .arg("dogr")
            .output()
            .unwrap();
        assert!(tarred.status.success(), "{tarred:?}");

        let offer = Offer {
            version: "0.3.5".into(),
            preview_build: None,
            published: None,
            tag: "v0.3.5".into(),
            commit: commit.clone(),
            zip: Asset {
                name: tar_name,
                size: std::fs::metadata(&tar_path).unwrap().len(),
                sha256: crate::sha256::file_hex(&tar_path).unwrap(),
            },
            installer: None,
            summary: Default::default(),
        };
        let staged = if host_linux_target().is_some() {
            prepare(&offer, &exe, &work, &scratch_options(&downloads), &|_| {}).unwrap()
        } else {
            let fetched = fetch(&offer, &exe, &work, &scratch_options(&downloads)).unwrap();
            let staged = unpack_and_verify_linux_for(&offer, &fetched, tar_target).unwrap();
            let _ = std::fs::remove_dir_all(&work);
            staged
        };
        assert_eq!(staged.launch_path(), Some(exe.as_path()));
        assert_eq!(staged.bundle, exe);
        assert!(staged.app.is_file());
        finish(&staged).unwrap();
        assert!(std::fs::read(&exe).unwrap().starts_with(b"\x7fELF"));
        assert!(!work.exists());

        // Unexpected files inside the tarball are rejected before unpacking/trust.
        std::fs::write(src_pkg.join("unexpected.txt"), "bad").unwrap();
        let _ = std::fs::remove_file(&tar_path);
        let bad_tar = std::process::Command::new("tar")
            .current_dir(&src_root)
            .args(["-czf"])
            .arg(&tar_path)
            .arg("dogr")
            .output()
            .unwrap();
        assert!(bad_tar.status.success());
        let bad_offer = Offer {
            zip: Asset {
                size: std::fs::metadata(&tar_path).unwrap().len(),
                sha256: crate::sha256::file_hex(&tar_path).unwrap(),
                ..offer.zip.clone()
            },
            ..offer
        };
        let bad_result = if host_linux_target().is_some() {
            prepare(
                &bad_offer,
                &exe,
                &work,
                &scratch_options(&downloads),
                &|_| {},
            )
        } else {
            let bad_fetched = fetch(&bad_offer, &exe, &work, &scratch_options(&downloads)).unwrap();
            unpack_and_verify_linux_for(&bad_offer, &bad_fetched, tar_target)
        };
        assert_eq!(bad_result, Err(Problem::NotTrusted));
    }
}
