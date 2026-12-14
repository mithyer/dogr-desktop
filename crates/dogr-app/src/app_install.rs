//! Installing a newer Dogr: download the package, check it, swap it for the running app.
//!
//! The second and third step of the in-app update (docs/design.md, "Installing a newer Dogr"). `crate::app_update` says
//! which version is newest and where its package is; this module does the rest in two parts, so that every failure is
//! shown while the old app still runs and nothing of the installed app has changed:
//!
//! 1. [`prepare`] (while the app runs): downloads the ZIP with the system `curl`, compares size and SHA-256 with the
//!    update file, unpacks it next to the installed app (same folder, so the later rename is atomic), and checks the
//!    app inside: the same bundle identifier, the version of the offer, a whole code signature, the Developer ID team
//!    [`RELEASE_TEAM`] and Gatekeeper's verdict "Notarized Developer ID". The checksum only tells a damaged download from
//!    a whole one; the signature is what makes a package trusted.
//! 2. [`finish`] (when the person presses "Restart now"): renames the installed app to `.Dogr-previous.app` and the
//!    checked one to its place, and puts the old one back if the second rename fails. The caller then starts the app
//!    again (`DogrApp::restart`, which runs the executable at the same path, now the new one).
//!
//! The pure rules (paths, the zip listing, the readings of `codesign` and `spctl`) and the steps are separate, so the
//! rules are tested without a network; the steps are tested with a real zip, `ditto`, `codesign` and `curl` on a Mac.
//! Debug builds alone can loosen the trust (a scratch package signed ad hoc, a download folder): see [`Options`].
// TEST:app_install::tests (this file)

use crate::app_update::{Offer, last_line};
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// The Apple Developer team that signs the releases (the `team_id` of the publisher's settings). A package signed by
/// any other team is refused, whatever its checksum says.
pub const RELEASE_TEAM: &str = "7X9CQ3AD4W";

/// The name of the app folder inside the package and in the install place.
const APP_NAME: &str = "Dogr.app";

/// Where the replaced app waits, next to the installed one: hidden (no Launchpad or Finder entry), one copy only.
const PREVIOUS_NAME: &str = ".Dogr-previous.app";

/// The start of the name of the folder a package is unpacked in, next to the installed app.
const STAGING_PREFIX: &str = ".Dogr-update-";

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
    /// The installed app that will be replaced (`.../Dogr.app`).
    pub bundle: PathBuf,
    /// The folder the package was unpacked in (removed after the swap).
    pub staging: PathBuf,
    /// The checked new app inside `staging`.
    pub app: PathBuf,
    /// The version it carries (as the update file wrote it).
    pub version: String,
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
    let out = run("curl", &args).ok_or_else(|| "curl could not start".to_owned())?;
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
    let executable_ok = plist_value(&plist, "CFBundleExecutable")
        .is_some_and(|name| !name.contains('/') && app.join("Contents/MacOS").join(name).is_file());
    if !(id_ok && version_ok && executable_ok) {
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

/// Removes what an earlier update left: the work folder and the unpacked packages next to the installed app. The
/// replaced app (`.Dogr-previous.app`) stays: it is the way back.
///
/// # Parameters
/// - `bundle`: the installed app.
/// - `work`: the work folder ([`work_dir`]).
// TEST:app_install::tests[leftovers_are_removed_and_the_previous_app_stays]
pub fn clean_up(bundle: &Path, work: &Path) {
    let _ = std::fs::remove_dir_all(work);
    let Some(parent) = bundle.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_staging = name.to_string_lossy().starts_with(STAGING_PREFIX);
        // `file_type` does not follow a link, so a link with that name is never entered, only removed.
        if is_staging && let Ok(kind) = entry.file_type() {
            if kind.is_dir() {
                let _ = std::fs::remove_dir_all(entry.path());
            } else {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// A downloaded package whose size and checksum are right, before it is opened. [`check`] takes it from here.
#[derive(Debug)]
pub struct Fetched {
    /// The installed app that will be replaced.
    bundle: PathBuf,
    /// The work folder that holds the zip (removed by [`check`]).
    work: PathBuf,
    /// The folder next to the installed app the package is unpacked in.
    staging: PathBuf,
    /// The downloaded zip.
    zip: PathBuf,
    /// The bundle identifier of the installed app, which the new app must carry too.
    running_id: String,
}

/// Downloads the package of an offer and compares its size and checksum with the update file. The installed app is
/// not touched. Blocks for as long as the download takes, so it runs off the window's thread.
///
/// # Parameters
/// - `offer`: the newer version.
/// - `bundle`: the installed app ([`running_bundle`]).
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
    let plist = bundle.join("Contents/Info.plist");
    let running_id = plist_value(&plist, "CFBundleIdentifier").ok_or(Problem::NotHere)?;
    clean_up(bundle, work);
    let staging = staging_dir(bundle, &offer.version);
    // Making the folder proves that this place can be written; it is also where the package is unpacked.
    std::fs::create_dir(&staging).map_err(|_| Problem::NotHere)?;
    let zip = work.join("update.zip");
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
        version: offer.version.clone(),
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

/// Replaces the installed app with the checked one. The old app waits in `.Dogr-previous.app`; if the second step
/// fails, the old app is put back.
///
/// # Parameters
/// - `staged`: the result of [`prepare`].
///
/// # Returns
/// `Ok` when the new app is at the installed path; the system's sentence otherwise (the old app is in its place).
// TEST:app_install::tests[the_swap_keeps_the_old_app_aside, the_swap_puts_the_old_app_back_when_it_fails]
pub fn finish(staged: &Staged) -> Result<(), Problem> {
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
    // TEST:app_install[the_swap_keeps_the_old_app_aside,the_swap_puts_the_old_app_back_when_it_fails,leftovers_are_removed_and_the_previous_app_stays]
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

    /// The options of a scratch package: it comes from a folder and is signed ad hoc.
    fn scratch_options(downloads: &Path) -> Options {
        Options {
            downloads: Some(format!("file://{}", downloads.display())),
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

    /// Cleanup removes temporary directories without touching either retained bundle.
    #[test]
    fn leftovers_are_removed_and_the_previous_app_stays() {
        let place = Scratch::new("clean");
        let bundle = marker_bundle(&place.0, "Dogr.app", "old");
        let _ = marker_bundle(&place.0, PREVIOUS_NAME, "older");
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
        assert!(bundle.exists() && previous_dir(&bundle).exists());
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
}
