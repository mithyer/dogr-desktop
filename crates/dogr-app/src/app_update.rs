//! Looking for a newer Dogr: the small update file at a fixed address, and what the app makes of it.
//!
//! The first step of the in-app update (docs/design.md, "Looking for a newer Dogr"). The publisher
//! (`tools/desktop-publish.py`) writes `update/<target>.json` for stable macOS builds and `download/<target>.json`
//! for Windows and Linux builds on the public release repository. The app reads its target's file with the system
//! `curl`, compares the version with its own and tells the person; on macOS, Windows, and Linux, clicking "Update
//! now" then lets `crate::app_install` download, verify, and swap the package in place when running from an
//! installed or writable copy (falling back to the direct package download or release page otherwise).
//!
//! Only fixed fields identify a release and its package. An optional translated summary is display text only.
//! The addresses of the release page and of the package are built from [`REPOSITORY`], the tag
//! and the checked name, never read from the file, so a damaged or altered file cannot send the person to another site.
//! The checksum only tells a damaged download from a whole one: `crate::app_install` checks Developer ID signatures on
//! macOS, PE32+ headers, `DOGR-BUILD` stamps, and `build-info.json` on Windows, and ELF64 headers, `DOGR-BUILD`
//! stamps, and `build-info.json` on Linux before replacing the app. This module is plain data and text plus one
//! `curl` call (no GPUI).
// TEST:app_update::tests (this file); the file the publisher writes: tools/test-desktop-publish.py[PublishTests]

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;

/// The public repository that holds the releases and the update files.
pub const REPOSITORY: &str = "mithyer/dogr-desktop";

/// The branch of [`REPOSITORY`] the update files are written to (the `target_branch` of the publisher's settings).
pub const FEED_BRANCH: &str = "release-feeds";

/// The only shape of update file this app understands (`schema` in the file).
pub const FEED_SCHEMA: u32 = 1;

/// How long after the start the first automatic look happens: the start is busy enough without a network call.
pub const FIRST_CHECK_DELAY: Duration = Duration::from_secs(30);

/// How often the automatic look is repeated while the app stays open.
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// curl's own time limit for reading the file (`--max-time`), in seconds.
const FETCH_SECONDS: &str = "15";

/// The most bytes the update file may have (it is a few hundred bytes); a longer answer is not an update file.
const FEED_MAX_BYTES: usize = 16 * 1024;

/// The most characters allowed in one short translation; keep in step with `tools/desktop-publish.py`.
const SUMMARY_MAX_CHARS: usize = 120;

/// The most bytes the package may have (the zip is a few tens of megabytes); the feed's size is checked against this.
pub const PACKAGE_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// The environment variable that points the app at another update file (an address or a `file://` path), for tests and
/// for a mirror. The release page address does not follow it.
pub const FEED_OVERRIDE: &str = "DOGR_UPDATE_FEED";

/// The environment variable that points the app at another preview update file (an address or a `file://` path), for
/// tests and mirrors.
pub const PREVIEW_FEED_OVERRIDE: &str = "DOGR_PREVIEW_UPDATE_FEED";

/// The newest version the update file offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// The version as Cargo writes it, for example `0.3.0`.
    pub version: String,
    /// Preview build number (`1`, `2`, ...) when this offer came from `preview/<target>.json`; `None` for stable.
    pub preview_build: Option<u32>,
    /// Validated UTC publication timestamp (`YYYY-MM-DDTHH:MM:SSZ`) from the feed, used to order same-version stable
    /// and preview builds.
    pub published: Option<String>,
    /// The tag of the release on GitHub (checked: letters, digits, dot, dash and underscore only).
    pub tag: String,
    /// The full source commit of the release (40 lowercase hexadecimal characters).
    pub commit: String,
    /// The archive package the install downloads (`.zip` on macOS and Windows, `.tar.gz` on Linux).
    pub zip: Asset,
    /// Optional platform installer asset (Windows Inno Setup executable) when provided by the feed.
    pub installer: Option<Asset>,
    /// Short, plain-text release summaries indexed by the app's language codes; empty for older feeds.
    pub summary: BTreeMap<String, String>,
}

/// One file of the release, as the update file describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    /// The file name on the release page (checked: `Dogr-` start, expected archive suffix, plain characters, no path).
    pub name: String,
    /// The size in bytes (1 up to [`PACKAGE_MAX_BYTES`]).
    pub size: u64,
    /// The SHA-256 as 64 lowercase hexadecimal characters.
    pub sha256: String,
}

impl Offer {
    /// Selects the short text for an update reminder, independently of the full release notes.
    ///
    /// # Parameters
    /// - `language`: The app's current language code.
    ///
    /// # Returns
    /// The matching text, English if it is missing, or `None` if neither is available.
    // TEST:app_update::tests[an_optional_summary_is_localized_and_does_not_block_updates]
    pub fn summary_for(&self, language: &str) -> Option<&str> {
        self.summary
            .get(language)
            .or_else(|| self.summary.get("en"))
            .map(String::as_str)
    }

    /// Whether this offer comes from the preview channel.
    pub fn is_preview(&self) -> bool {
        self.preview_build.is_some()
    }

    /// Unique display/dismissal identifier for this offer: plain `version` for stable releases (for example `0.3.0`),
    /// and `<version>-preview.<N>` for preview builds (so dismissing `0.4.7-preview.1` does not hide `0.4.7-preview.2`
    /// or stable `0.4.7`, and staging directories stay distinct).
    // TEST:app_update::tests[an_offer_is_shown_like_the_running_version]
    pub fn identity(&self) -> String {
        match self.preview_build {
            Some(build) => format!("{}-preview.{build}", self.version),
            None => self.version.clone(),
        }
    }

    /// The version as people read it (`0.3` for stable `0.3.0`, `0.4.7-preview.2` for a preview build), the same way
    /// the settings page and GitHub release titles show it.
    // TEST:app_update::tests[an_offer_is_shown_like_the_running_version]
    pub fn shown_version(&self) -> String {
        match self.preview_build {
            Some(build) => format!("{}-preview.{build}", self.version),
            None => crate::about::short_version(&self.version),
        }
    }

    /// The address of the release page, built from the fixed repository and the checked tag.
    ///
    /// # Returns
    /// For example `https://github.com/mithyer/dogr-desktop/releases/tag/v0.3.0`.
    // TEST:app_update::tests[the_release_page_comes_from_the_tag_and_not_from_the_file]
    pub fn release_url(&self) -> String {
        format!("https://github.com/{REPOSITORY}/releases/tag/{}", self.tag)
    }

    /// Direct package download address opened in the browser when in-app replacement is unavailable.
    ///
    /// # Returns
    /// The verified release asset URL, preferring [`Self::installer`] (Windows setup executable) when present and
    /// falling back to [`Self::zip`].
    // TEST:app_update::tests[a_good_feed_is_read]
    pub fn download_url(&self) -> String {
        let name = self
            .installer
            .as_ref()
            .map_or(self.zip.name.as_str(), |asset| asset.name.as_str());
        format!(
            "https://github.com/{REPOSITORY}/releases/download/{}/{}",
            self.tag, name
        )
    }

    /// The address of the package, built from the fixed repository, the checked tag and the checked file name.
    ///
    /// # Parameters
    /// - `base`: another folder address to take the file from instead of the release (tests only: the caller passes
    ///   it in debug builds alone), or `None`.
    ///
    /// # Returns
    /// For example `https://github.com/mithyer/dogr-desktop/releases/download/v0.3.0/Dogr-0.3.0-1a2b3c4d-arm64.zip`.
    // TEST:app_update::tests[the_package_address_comes_from_the_tag_and_the_name]
    pub fn package_url(&self, base: Option<&str>) -> String {
        match base
            .map(|b| b.trim_end_matches('/'))
            .filter(|b| !b.is_empty())
        {
            Some(base) => format!("{base}/{}", self.zip.name),
            None => format!(
                "https://github.com/{REPOSITORY}/releases/download/{}/{}",
                self.tag, self.zip.name
            ),
        }
    }
}

/// Why a look for an update did not give an answer. The settings page turns each into its own text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The file could not be read: no network, a blocked address, a missing file. The last line curl said.
    Fetch(String),
    /// The file was read but is not a valid update file for this platform target.
    Invalid,
    /// The file is made in a newer shape than this app reads (`schema` is higher): this app is too old to follow it.
    TooNew,
}

/// What the app knows about updates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// No look has been made (or the person switched the automatic look off).
    #[default]
    Idle,
    /// A look is running.
    Checking,
    /// The newest version is the one that runs (or an older one is offered).
    UpToDate,
    /// A newer version exists.
    Available(Box<Offer>),
    /// The look failed.
    Failed(Problem),
}

/// The name this build uses in the release feed files: one per supported macOS, Windows, and Linux architecture.
///
/// # Returns
/// `macos-arm64`, `macos-x86_64`, `windows-x86_64`, `linux-x86_64`, or `linux-arm64`; `None` on targets without an
/// update feed check (the settings then leave out the update section and no check runs).
// TEST:app_update::tests[this_build_has_a_target_on_macos_windows_x64_and_linux]
pub fn target_name() -> Option<&'static str> {
    // One-line gates: macOS reads `update/` feeds and Windows/Linux read `download/` feeds.
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("macos-arm64")
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some("macos-x86_64")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("windows-x86_64")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("linux-arm64")
    } else {
        None
    }
}

/// Tells whether a release target name belongs to Linux (`linux-x86_64` or `linux-arm64`).
///
/// # Parameters
/// - `target`: the release target identifier.
///
/// # Returns
/// `true` when `target` selects one of the Linux release feeds.
pub(crate) fn is_linux_target_name(target: &str) -> bool {
    matches!(target, "linux-x86_64" | "linux-arm64")
}

/// The address of the update or download feed file for one target.
///
/// # Parameters
/// - `target`: the name from [`target_name`].
/// - `override_with`: the value of [`FEED_OVERRIDE`], when it is set and not empty.
///
/// # Returns
/// The override as it is, or the fixed address on GitHub's raw file host (`update/<target>.json` on macOS,
/// `download/<target>.json` on Windows and Linux).
// TEST:app_update::tests[the_feed_address_is_fixed_unless_overridden]
pub fn feed_url(target: &str, override_with: Option<&str>) -> String {
    match override_with.map(str::trim).filter(|v| !v.is_empty()) {
        Some(url) => url.to_owned(),
        None => {
            let folder = if target == "windows-x86_64" || is_linux_target_name(target) {
                "download"
            } else {
                "update"
            };
            format!(
                "https://raw.githubusercontent.com/{REPOSITORY}/{FEED_BRANCH}/{folder}/{target}.json"
            )
        }
    }
}

/// The address of the preview update feed file for one target.
///
/// # Parameters
/// - `target`: the name from [`target_name`].
/// - `override_with`: the value of [`PREVIEW_FEED_OVERRIDE`], when it is set and not empty.
///
/// # Returns
/// The override as it is, or `preview/<target>.json` on the public feed branch.
// TEST:app_update::tests[the_feed_address_is_fixed_unless_overridden]
pub fn preview_feed_url(target: &str, override_with: Option<&str>) -> String {
    match override_with.map(str::trim).filter(|v| !v.is_empty()) {
        Some(url) => url.to_owned(),
        None => format!(
            "https://raw.githubusercontent.com/{REPOSITORY}/{FEED_BRANCH}/preview/{target}.json"
        ),
    }
}

/// The web site that has the "What's new" page of the desktop app. Fixed, like the repository of the releases: nothing read
/// from the network ever decides where the button leads.
pub const SITE: &str = "https://dogr.dev";

/// The address of the "What's new" page of Dogr Desktop in one language.
///
/// The address always names the language, English included: the short address without one (`/desktop/whatsnew`) is
/// answered by the web site's Worker, which would pick a language from the browser and so could answer a person who
/// chose English in the app with another language.
///
/// # Parameters
/// - `language`: a column name of [`crate::i18n::LANGUAGES`] (`zh-TW` and so on); any other value gives English.
///
/// # Returns
/// For example `https://dogr.dev/de/desktop/whatsnew/`, or `https://dogr.dev/zh-tw/desktop/whatsnew/` for `zh-TW`.
// TEST:app_update::tests[the_whats_new_page_is_named_by_language]
pub fn whats_new_url(language: &str) -> String {
    // The site's folders are the table's codes in lower case (`zh-tw`).
    let code = crate::i18n::LANGUAGES
        .iter()
        .find(|known| known.eq_ignore_ascii_case(language))
        .map_or("en".to_owned(), |known| known.to_ascii_lowercase());
    format!("{SITE}/{code}/desktop/whatsnew/")
}

/// Reads a version of exactly three plain numbers.
///
/// # Parameters
/// - `text`: for example `0.2.0`.
///
/// # Returns
/// The three numbers; `None` for any other shape (a suffix like `-beta`, a missing part, a sign, an empty part, a
/// number longer than nine digits).
// TEST:app_update::tests[versions_have_three_plain_numbers]
pub fn parse_version(text: &str) -> Option<[u64; 3]> {
    let mut parts = text.split('.');
    let mut numbers = [0u64; 3];
    for slot in &mut numbers {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 9 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

/// Tells whether the offered version is newer than the running one.
///
/// # Parameters
/// - `offered`: the version of the update file.
/// - `running`: the version of this build.
///
/// # Returns
/// `true` only when both read as versions and the offered one is higher; an unreadable version never offers anything.
// TEST:app_update::tests[only_a_higher_version_is_newer]
pub fn is_newer(offered: &str, running: &str) -> bool {
    match (parse_version(offered), parse_version(running)) {
        (Some(offered), Some(running)) => offered > running,
        _ => false,
    }
}

/// The fields of the update file this app reads (others are ignored, so the publisher may add some).
#[derive(Deserialize)]
struct RawFeed {
    /// The shape of the file.
    schema: u32,
    /// The platform target the file is for.
    target: String,
    /// The newest version.
    version: String,
    /// Preview build number (`1`, `2`, ...) in `preview/<target>.json`; omitted in stable feeds.
    #[serde(default)]
    preview_build: Option<u32>,
    /// Human-readable preview version (`<version>-preview.<N>`) in preview feeds.
    #[serde(default)]
    display_version: Option<String>,
    /// UTC publication timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
    #[serde(default)]
    published: Option<String>,
    /// The tag of its release.
    tag: String,
    /// Its source commit.
    commit: String,
    /// The package of the release on macOS and Windows (`zip`).
    #[serde(default)]
    zip: Option<RawAsset>,
    /// The tarball package of the release on Linux (`tar_gz`).
    #[serde(default)]
    tar_gz: Option<RawAsset>,
    /// Optional installer package (for Windows download feeds).
    #[serde(default)]
    installer: Option<RawAsset>,
    /// Optional display data: parse it separately so a bad translation cannot block a valid update.
    #[serde(default)]
    summary: Value,
}

/// A file of the release as the update file writes it (`name`, `size`, `sha256`).
#[derive(Deserialize)]
struct RawAsset {
    /// The file name.
    name: String,
    /// The size in bytes.
    size: u64,
    /// The SHA-256 in hexadecimal.
    sha256: String,
}

/// Tells whether a tag is safe to put into the release page address.
///
/// # Parameters
/// - `tag`: the text from the file.
// TEST:app_update::tests[a_feed_with_an_unsafe_tag_is_invalid]
fn tag_ok(tag: &str) -> bool {
    let mut chars = tag.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    first_ok
        && tag.len() <= 128
        && !tag.contains("..")
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Tells whether a release asset entry is safe and matches the expected trailing filename suffix.
///
/// # Parameters
/// - `asset`: the package entry of the update file.
/// - `suffix`: required trailing suffix (such as `.zip` or `-windows-x86_64-setup.exe`).
// TEST:app_update::tests[a_feed_with_a_bad_package_is_invalid]
fn asset_ok(asset: &RawAsset, suffix: &str) -> bool {
    let name_ok = asset.name.len() <= 128
        && asset.name.starts_with("Dogr-")
        && asset.name.ends_with(suffix)
        && !asset.name.contains("..")
        && asset
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    let hash_ok = asset.sha256.len() == 64
        && asset
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    name_ok && hash_ok && (1..=PACKAGE_MAX_BYTES).contains(&asset.size)
}

/// Tells whether a publication timestamp has the exact UTC format written by `tools/desktop-publish.py`
/// (`YYYY-MM-DDTHH:MM:SSZ`), so lexicographical comparison matches chronological order.
///
/// # Parameters
/// - `text`: the raw `published` string from the feed.
// TEST:app_update::tests[preview_and_stable_feeds_pick_the_newer_build_without_loops]
fn published_ok(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 20 {
        return false;
    }
    b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'Z'
        && [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18]
            .into_iter()
            .all(|i| b[i].is_ascii_digit())
}

/// Keeps only supported translations with a short, single-line text from the feed's optional `summary` object.
// TEST:app_update::tests[an_optional_summary_is_localized_and_does_not_block_updates]
fn clean_summary(raw: &Value) -> BTreeMap<String, String> {
    crate::i18n::LANGUAGES
        .into_iter()
        .filter_map(|language| {
            let text = raw.get(language)?.as_str()?.trim();
            let single_line = !text
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'));
            (!text.is_empty() && single_line && text.chars().count() <= SUMMARY_MAX_CHARS)
                .then(|| (language.to_owned(), text.to_owned()))
        })
        .collect()
}

/// Reads the update file.
///
/// # Parameters
/// - `text`: the file's text.
/// - `target`: the name from [`target_name`]; a file for another target is not valid here.
///
/// # Returns
/// The offer, or why the text is not one.
// TEST:app_update::tests[a_good_feed_is_read, a_damaged_feed_is_invalid, a_newer_schema_is_too_new, a_feed_for_another_target_is_invalid, a_feed_with_an_unsafe_tag_is_invalid]
pub fn parse_feed(text: &str, target: &str) -> Result<Offer, Problem> {
    let raw: RawFeed = serde_json::from_str(text).map_err(|_| {
        // A newer shape may rename fields, so look at `schema` alone before calling the file damaged.
        let newer = serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .and_then(|v| v.get("schema").and_then(serde_json::Value::as_u64))
            .is_some_and(|schema| schema > u64::from(FEED_SCHEMA));
        if newer {
            Problem::TooNew
        } else {
            Problem::Invalid
        }
    })?;
    if raw.schema > FEED_SCHEMA {
        return Err(Problem::TooNew);
    }
    let commit_ok = raw.commit.len() == 40
        && raw
            .commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let preview_ok = match (raw.preview_build, raw.display_version.as_deref()) {
        (None, None) => true,
        (Some(build), Some(display)) if build >= 1 => {
            display == format!("{}-preview.{build}", raw.version)
        }
        (Some(build), None) if build >= 1 => true,
        _ => false,
    };
    if raw.schema != FEED_SCHEMA
        || raw.target != target
        || parse_version(&raw.version).is_none()
        || !preview_ok
        || !tag_ok(&raw.tag)
        || !commit_ok
    {
        return Err(Problem::Invalid);
    }
    let package = if is_linux_target_name(&raw.target) {
        if raw.zip.is_some() || raw.installer.is_some() {
            None
        } else {
            raw.tar_gz.filter(|asset| asset_ok(asset, ".tar.gz"))
        }
    } else if raw.tar_gz.is_some() {
        None
    } else {
        let installer_ok = match &raw.installer {
            Some(installer) => {
                raw.target == "windows-x86_64" && asset_ok(installer, "-windows-x86_64-setup.exe")
            }
            None => true,
        };
        if installer_ok {
            raw.zip.filter(|asset| asset_ok(asset, ".zip"))
        } else {
            None
        }
    };
    let Some(package) = package else {
        return Err(Problem::Invalid);
    };
    Ok(Offer {
        version: raw.version,
        preview_build: raw.preview_build,
        published: raw.published.filter(|s| published_ok(s)),
        tag: raw.tag,
        commit: raw.commit,
        zip: Asset {
            name: package.name,
            size: package.size,
            sha256: package.sha256,
        },
        installer: raw.installer.map(|asset| Asset {
            name: asset.name,
            size: asset.size,
            sha256: asset.sha256,
        }),
        summary: clean_summary(&raw.summary),
    })
}

/// Reads a preview update file (`preview/<target>.json`), requiring a valid `preview_build` number.
///
/// # Parameters
/// - `text`: the file's text.
/// - `target`: the name from [`target_name`].
///
/// # Returns
/// The preview offer, or why the file is invalid or too new.
// TEST:app_update::tests[a_preview_feed_requires_a_positive_preview_build]
pub fn parse_preview_feed(text: &str, target: &str) -> Result<Offer, Problem> {
    let offer = parse_feed(text, target)?;
    if offer.preview_build.is_none() {
        return Err(Problem::Invalid);
    }
    Ok(offer)
}

/// What this running build knows about itself when comparing against stable and preview update feeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunningBuild<'a> {
    /// Cargo package version (`crate::about::VERSION`).
    pub version: &'a str,
    /// Preview build number (`crate::about::current_preview_build()`), or `None` for stable and local builds.
    pub preview_build: Option<u32>,
    /// Full 40-character clean source commit (`crate::about::COMMIT_FULL`), when compiled from a clean checkout.
    pub commit_full: Option<&'a str>,
    /// Short 6-character commit label (`crate::about::COMMIT`), fallback when clean.
    pub commit_short: Option<&'a str>,
}

impl RunningBuild<'static> {
    /// Identity of this compiled binary.
    pub fn current() -> Self {
        Self {
            version: crate::about::VERSION,
            preview_build: crate::about::current_preview_build(),
            commit_full: crate::about::COMMIT_FULL,
            commit_short: crate::about::COMMIT,
        }
    }
}

impl RunningBuild<'_> {
    /// Whether this running binary was built cleanly from `offered_commit`.
    fn matches_commit(&self, offered_commit: &str) -> bool {
        crate::about::matches_commit(offered_commit, self.commit_full, self.commit_short)
    }
}

/// Picks the newer candidate between a stable offer and a preview offer.
///
/// # Parameters
/// - `stable`: offer from the stable feed.
/// - `preview`: offer from the preview feed.
///
/// # Returns
/// `(winner, same_version_preview_existed)` where `same_version_preview_existed` is `true` when both feeds share the
/// same base `X.Y.Z` version (so a preview user can still graduate to the newer stable release of that same version).
fn prefer_offer(stable: Offer, preview: Offer) -> (Offer, bool) {
    match (
        parse_version(&preview.version),
        parse_version(&stable.version),
    ) {
        (Some(p), Some(s)) if p > s => (preview, false),
        (Some(p), Some(s)) if s > p => (stable, false),
        (Some(_), Some(_)) => {
            if preview.commit == stable.commit {
                return (stable, true);
            }
            // Same base version, different commits: prefer whichever was published more recently (preferring preview
            // only when strictly newer than stable, or when stable carries no timestamp).
            let preview_newer = match (&preview.published, &stable.published) {
                (Some(p), Some(s)) => p > s,
                (Some(_), None) => true,
                _ => false,
            };
            if preview_newer {
                (preview, true)
            } else {
                (stable, true)
            }
        }
        _ => (stable, false),
    }
}

/// Tells whether a stable feed offer supersedes `running`, including graduating a running preview of `X.Y.Z`
/// (`X.Y.Z-preview.N`) to the final stable `X.Y.Z` release.
///
/// # Parameters
/// - `offer`: the parsed stable offer.
/// - `running`: the running build's version, preview build number, and commit.
fn stable_supersedes_running(offer: &Offer, running: RunningBuild<'_>) -> bool {
    match (
        parse_version(&offer.version),
        parse_version(running.version),
    ) {
        (Some(offered), Some(current)) if offered > current => true,
        (Some(offered), Some(current)) if offered == current => {
            offer.preview_build.is_none() && running.preview_build.is_some()
        }
        _ => false,
    }
}

/// Tells whether `offer` should be offered to `running` when preview updates are enabled.
///
/// # Parameters
/// - `offer`: the winning offer from stable/preview comparison.
/// - `same_version_preview`: whether a preview existed at `offer.version` (lets a legacy preview build without
///   `DOGR_PREVIEW_BUILD` upgrade to the final stable build of the same `X.Y.Z` without downgrading an unrelated
///   local build when no preview exists).
/// - `running`: the running build's version, preview build number, and commit.
fn offer_is_newer(offer: &Offer, same_version_preview: bool, running: RunningBuild<'_>) -> bool {
    match (
        parse_version(&offer.version),
        parse_version(running.version),
    ) {
        (Some(offered), Some(current)) if offered > current => true,
        (Some(offered), Some(current)) if offered < current => false,
        (Some(_), Some(_)) => match (offer.preview_build, running.preview_build) {
            // A higher preview build of the same base version always supersedes an older preview; an equal build
            // only offers when the source commit differs, preventing update loops.
            (Some(offered_build), Some(running_build)) => {
                offered_build > running_build
                    || (offered_build == running_build && !running.matches_commit(&offer.commit))
            }
            // A stable release of the same base version always supersedes a running preview build.
            (None, Some(_)) => true,
            // Builds without compiled preview metadata (local builds or older previews before DOGR_PREVIEW_BUILD)
            // fall back to clean commit comparison when a preview exists at this base version.
            (Some(_), None) => !running.matches_commit(&offer.commit),
            (None, None) => same_version_preview && !running.matches_commit(&offer.commit),
        },
        _ => false,
    }
}

/// Decides what the stable and preview feeds mean together for the running build when preview updates are enabled.
///
/// # Parameters
/// - `stable`: parsed stable feed result.
/// - `preview`: parsed preview feed result (`Ok(None)` when no preview feed exists yet, e.g. HTTP 404).
/// - `running`: the running build's version, preview build number, and commit.
///
/// # Returns
/// [`Status::Available`] with the newer of the two feeds, [`Status::UpToDate`], or [`Status::Failed`].
// TEST:app_update::tests[preview_and_stable_feeds_pick_the_newer_build_without_loops]
pub fn decide_with_preview(
    stable: Result<Offer, Problem>,
    preview: Result<Option<Offer>, Problem>,
    running: RunningBuild<'_>,
) -> Status {
    match (stable, preview) {
        (Ok(stable), Ok(Some(preview))) => {
            let (winner, same_version_preview) = prefer_offer(stable, preview);
            if offer_is_newer(&winner, same_version_preview, running) {
                Status::Available(Box::new(winner))
            } else {
                Status::UpToDate
            }
        }
        (Ok(stable), Ok(None)) => {
            if stable_supersedes_running(&stable, running) {
                Status::Available(Box::new(stable))
            } else {
                Status::UpToDate
            }
        }
        (Ok(stable), Err(preview_problem)) => {
            if stable_supersedes_running(&stable, running) {
                Status::Available(Box::new(stable))
            } else {
                Status::Failed(preview_problem)
            }
        }
        (Err(stable_problem), Ok(Some(preview))) => {
            if offer_is_newer(&preview, true, running) {
                Status::Available(Box::new(preview))
            } else {
                Status::Failed(stable_problem)
            }
        }
        (Err(stable_problem), Ok(None)) | (Err(stable_problem), Err(_)) => {
            Status::Failed(stable_problem)
        }
    }
}

/// Decides what a stable feed's text means for `running`, also allowing a running preview of `X.Y.Z` to graduate to
/// stable `X.Y.Z` when preview updates are switched off.
///
/// # Parameters
/// - `text`: the stable feed's text.
/// - `target`: the name from [`target_name`].
/// - `running`: the running build's version, preview build number, and commit.
///
/// # Returns
/// [`Status::Available`], [`Status::UpToDate`], or [`Status::Failed`].
// TEST:app_update::tests[preview_and_stable_feeds_pick_the_newer_build_without_loops]
pub fn decide_for(text: &str, target: &str, running: RunningBuild<'_>) -> Status {
    match parse_feed(text, target) {
        Ok(offer) if stable_supersedes_running(&offer, running) => {
            Status::Available(Box::new(offer))
        }
        Ok(_) => Status::UpToDate,
        Err(problem) => Status::Failed(problem),
    }
}

/// Decides what the file's text means for the running version.
///
/// # Parameters
/// - `text`: the file's text.
/// - `target`: the name from [`target_name`].
/// - `running`: the version of this build.
///
/// # Returns
/// [`Status::Available`] when the file offers a higher version, [`Status::UpToDate`] when it offers the same or a lower
/// one, [`Status::Failed`] when the text is not an update file.
// TEST:app_update::tests[a_higher_version_is_available_and_the_same_one_is_up_to_date]
pub fn decide(text: &str, target: &str, running: &str) -> Status {
    decide_for(
        text,
        target,
        RunningBuild {
            version: running,
            preview_build: None,
            commit_full: None,
            commit_short: None,
        },
    )
}

/// Chooses what to show after a look ended: an automatic look that fails (the laptop is offline) must not wipe out what
/// an earlier look found, such as a newer version the person has not read about yet.
///
/// # Parameters
/// - `before`: the status before this look started.
/// - `found`: what this look found.
/// - `manual`: whether the person asked for this look (then the failure is shown: they are waiting for the answer).
///
/// # Returns
/// `before` when an automatic look failed after a good answer; otherwise `found`.
// TEST:app_update::tests[an_automatic_failure_keeps_the_earlier_answer]
pub fn after_check(before: &Status, found: Status, manual: bool) -> Status {
    let good_before = matches!(before, Status::Available(_) | Status::UpToDate);
    if !manual && good_before && matches!(found, Status::Failed(_)) {
        before.clone()
    } else {
        found
    }
}

/// The last non-empty line of what a program said, cut to a length a settings line can hold.
///
/// # Parameters
/// - `said`: the program's error output.
// TEST:app_update::tests[the_last_line_curl_said_is_kept_short]
pub(crate) fn last_line(said: &str) -> String {
    let line = said
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no answer");
    line.chars().take(160).collect()
}

/// Reads the text at an address with the system `curl`. Blocks, so it runs off the window's thread.
///
/// # Parameters
/// - `url`: the address (an `https://` address, or `file://` for tests).
///
/// # Returns
/// The text, or [`Problem::Fetch`] when curl failed or could not start, or [`Problem::Invalid`] when the answer is too
/// long or is not text.
// TEST:app_update::tests[a_file_is_read_and_a_missing_one_is_a_fetch_problem]
pub fn fetch(url: &str) -> Result<String, Problem> {
    let agent = format!("Dogr/{}", crate::about::VERSION);
    let out = dogr_platform::spawn::curl()
        .args([
            "-fsSL",
            "--max-time",
            FETCH_SECONDS,
            "--max-filesize",
            &FEED_MAX_BYTES.to_string(),
            "-A",
            &agent,
            "--",
            url,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Problem::Fetch(format!("curl: {e}")))?;
    if !out.status.success() {
        return Err(Problem::Fetch(last_line(&String::from_utf8_lossy(
            &out.stderr,
        ))));
    }
    if out.stdout.len() > FEED_MAX_BYTES {
        return Err(Problem::Invalid);
    }
    String::from_utf8(out.stdout).map_err(|_| Problem::Invalid)
}

/// Reads an optional update file (such as `preview/<target>.json`), treating HTTP 404 or a missing `file://` path as
/// `Ok(None)` instead of an error because a target may have no preview published yet.
///
/// # Parameters
/// - `url`: the address (`https://`, `http://`, or `file://` for tests).
///
/// # Returns
/// `Ok(Some(text))` when present, `Ok(None)` when absent (404 / missing file), or a [`Problem`] on network or size
/// errors.
// TEST:app_update::tests[an_optional_feed_returns_none_when_missing]
pub fn fetch_optional(url: &str) -> Result<Option<String>, Problem> {
    let agent = format!("Dogr/{}", crate::about::VERSION);
    let is_http = url.starts_with("http://") || url.starts_with("https://");
    if is_http {
        let out = dogr_platform::spawn::curl()
            .args([
                "-sSL",
                "--max-time",
                FETCH_SECONDS,
                "--max-filesize",
                &FEED_MAX_BYTES.to_string(),
                "-A",
                &agent,
                "-w",
                "\n%{http_code}",
                "--",
                url,
            ])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| Problem::Fetch(format!("curl: {e}")))?;
        if !out.status.success() {
            return Err(Problem::Fetch(last_line(&String::from_utf8_lossy(
                &out.stderr,
            ))));
        }
        let Some(split) = out.stdout.iter().rposition(|b| *b == b'\n') else {
            return Err(Problem::Invalid);
        };
        let (body, code_bytes) = (&out.stdout[..split], &out.stdout[split + 1..]);
        let code = std::str::from_utf8(code_bytes).unwrap_or("").trim();
        return match code {
            "404" => Ok(None),
            "200" => {
                if body.len() > FEED_MAX_BYTES {
                    return Err(Problem::Invalid);
                }
                String::from_utf8(body.to_vec())
                    .map(Some)
                    .map_err(|_| Problem::Invalid)
            }
            _ => Err(Problem::Fetch(format!("HTTP {code}"))),
        };
    }
    let out = dogr_platform::spawn::curl()
        .args([
            "-fsSL",
            "--max-time",
            FETCH_SECONDS,
            "--max-filesize",
            &FEED_MAX_BYTES.to_string(),
            "-A",
            &agent,
            "--",
            url,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Problem::Fetch(format!("curl: {e}")))?;
    if !out.status.success() {
        // curl exit code 37 is CURLE_FILE_COULDNT_READ_FILE (missing local file in tests).
        if out.status.code() == Some(37) {
            return Ok(None);
        }
        return Err(Problem::Fetch(last_line(&String::from_utf8_lossy(
            &out.stderr,
        ))));
    }
    if out.stdout.len() > FEED_MAX_BYTES {
        return Err(Problem::Invalid);
    }
    String::from_utf8(out.stdout)
        .map(Some)
        .map_err(|_| Problem::Invalid)
}

/// Looks for an update: reads the file and decides. Blocks, so it runs off the window's thread.
///
/// # Parameters
/// - `url`: the address of the update file.
/// - `target`: the name from [`target_name`].
/// - `running`: the version of this build.
///
/// # Returns
/// [`Status::Available`], [`Status::UpToDate`] or [`Status::Failed`]; never an unfinished state.
pub fn check(url: &str, target: &str, running: &str) -> Status {
    match fetch(url) {
        Ok(text) => decide(&text, target, running),
        Err(problem) => Status::Failed(problem),
    }
}

/// Looks for an update on the chosen channel: stable only when `preview_url` is `None`, or both stable and preview
/// feeds together when `preview_url` is `Some`. Blocks, so it runs off the window's thread.
///
/// # Parameters
/// - `stable_url`: the address of the stable update/download feed.
/// - `preview_url`: the address of the preview feed when preview updates are enabled, else `None`.
/// - `target`: the name from [`target_name`].
/// - `running`: the running build's version and commit.
///
/// # Returns
/// [`Status::Available`], [`Status::UpToDate`] or [`Status::Failed`]; never an unfinished state.
// TEST:app_update::tests[an_optional_feed_returns_none_when_missing, preview_and_stable_feeds_pick_the_newer_build_without_loops]
pub fn check_channel(
    stable_url: &str,
    preview_url: Option<&str>,
    target: &str,
    running: RunningBuild<'_>,
) -> Status {
    let Some(preview_url) = preview_url else {
        return match fetch(stable_url) {
            Ok(text) => decide_for(&text, target, running),
            Err(problem) => Status::Failed(problem),
        };
    };
    let stable = fetch(stable_url).and_then(|text| parse_feed(&text, target));
    let preview = fetch_optional(preview_url).and_then(|opt| {
        opt.map(|text| parse_preview_feed(&text, target))
            .transpose()
    });
    decide_with_preview(stable, preview, running)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A good update file for the `macos-arm64` target at the given version.
    fn feed(version: &str) -> String {
        format!(
            r#"{{"schema":1,"target":"macos-arm64","version":"{version}","tag":"v{version}-macos-arm64","commit":"{}","published":"2026-12-04T10:00:00Z","zip":{{"name":"Dogr-{version}-aaaaaaaa-arm64.zip","size":1234567,"sha256":"{}"}}}}"#,
            "a".repeat(40),
            "b".repeat(64)
        )
    }

    #[test]
    fn versions_have_three_plain_numbers() {
        assert_eq!(parse_version("0.2.0"), Some([0, 2, 0]));
        assert_eq!(parse_version("10.20.30"), Some([10, 20, 30]));
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1..3",
            "+1.2.3",
            "-1.2.3",
            "1.2.3-beta",
            " 1.2.3",
            "1.2.1234567890",
        ] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_a_higher_version_is_newer() {
        assert!(is_newer("0.2.1", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        // An unreadable version on either side offers nothing.
        assert!(!is_newer("0.3", "0.2.0"));
        assert!(!is_newer("0.3.0", "dev"));
    }

    #[test]
    fn a_good_feed_is_read() {
        let offer = parse_feed(&feed("0.3.0"), "macos-arm64").expect("offer");
        assert_eq!(offer.version, "0.3.0");
        assert_eq!(offer.tag, "v0.3.0-macos-arm64");
        assert_eq!(offer.commit, "a".repeat(40));
        assert_eq!(offer.zip.name, "Dogr-0.3.0-aaaaaaaa-arm64.zip");
        assert_eq!(offer.zip.size, 1_234_567);
        assert_eq!(offer.zip.sha256, "b".repeat(64));

        // Windows download feeds include an optional installer entry alongside the portable ZIP.
        let win_feed = format!(
            r#"{{"schema":1,"target":"windows-x86_64","version":"0.3.5","tag":"v0.3.5","commit":"{}","published":"2026-12-14T10:00:00Z","installer":{{"name":"Dogr-0.3.5-aaaaaaaaaaaa-windows-x86_64-setup.exe","size":2345678,"sha256":"{}"}},"zip":{{"name":"Dogr-0.3.5-aaaaaaaaaaaa-windows-x86_64.zip","size":1234567,"sha256":"{}"}}}}"#,
            "a".repeat(40),
            "c".repeat(64),
            "b".repeat(64)
        );
        let win_offer = parse_feed(&win_feed, "windows-x86_64").expect("windows offer");
        assert_eq!(win_offer.version, "0.3.5");
        assert_eq!(
            win_offer.release_url(),
            "https://github.com/mithyer/dogr-desktop/releases/tag/v0.3.5"
        );
        assert_eq!(
            win_offer.download_url(),
            "https://github.com/mithyer/dogr-desktop/releases/download/v0.3.5/Dogr-0.3.5-aaaaaaaaaaaa-windows-x86_64-setup.exe"
        );
        // Without an installer entry (e.g. v0.3.4), direct download falls back to the validated ZIP asset.
        assert_eq!(
            offer.download_url(),
            "https://github.com/mithyer/dogr-desktop/releases/download/v0.3.0-macos-arm64/Dogr-0.3.0-aaaaaaaa-arm64.zip"
        );
        // A malformed or non-Windows installer entry is rejected instead of falling back.
        let bad_installer = win_feed.replace("-windows-x86_64-setup.exe", ".dmg");
        assert_eq!(
            parse_feed(&bad_installer, "windows-x86_64"),
            Err(Problem::Invalid)
        );
        let mac_with_exe = feed("0.3.0").replace(
            "\"published\"",
            &format!(
                "\"installer\":{{\"name\":\"Dogr-0.3.0-aaaaaaaa-windows-x86_64-setup.exe\",\"size\":10,\"sha256\":\"{}\"}},\"published\"",
                "c".repeat(64)
            ),
        );
        assert_eq!(
            parse_feed(&mac_with_exe, "macos-arm64"),
            Err(Problem::Invalid)
        );

        // Linux download feeds use `tar_gz` and reject `zip` or `installer`.
        for linux_target in ["linux-x86_64", "linux-arm64"] {
            let linux_feed = format!(
                r#"{{"schema":1,"target":"{linux_target}","version":"0.3.5","tag":"v0.3.5","commit":"{}","published":"2026-12-15T10:00:00Z","tar_gz":{{"name":"Dogr-0.3.5-aaaaaaaaaaaa-{linux_target}.tar.gz","size":1234567,"sha256":"{}"}}}}"#,
                "a".repeat(40),
                "b".repeat(64)
            );
            let linux_offer = parse_feed(&linux_feed, linux_target).expect("linux offer");
            assert_eq!(
                linux_offer.zip.name,
                format!("Dogr-0.3.5-aaaaaaaaaaaa-{linux_target}.tar.gz")
            );
            assert_eq!(
                linux_offer.download_url(),
                format!(
                    "https://github.com/mithyer/dogr-desktop/releases/download/v0.3.5/Dogr-0.3.5-aaaaaaaaaaaa-{linux_target}.tar.gz"
                )
            );
            let bad_ext = linux_feed.replace(".tar.gz", ".zip");
            assert_eq!(parse_feed(&bad_ext, linux_target), Err(Problem::Invalid));
            let with_zip = linux_feed.replace(
                "\"published\"",
                &format!(
                    "\"zip\":{{\"name\":\"Dogr-0.3.5-aaaaaaaaaaaa-{linux_target}.zip\",\"size\":10,\"sha256\":\"{}\"}},\"published\"",
                    "c".repeat(64)
                ),
            );
            assert_eq!(parse_feed(&with_zip, linux_target), Err(Problem::Invalid));
        }
        let mac_with_tar = feed("0.3.0").replace(
            "\"published\"",
            &format!(
                "\"tar_gz\":{{\"name\":\"Dogr-0.3.0-aaaaaaaa-macos-arm64.tar.gz\",\"size\":10,\"sha256\":\"{}\"}},\"published\"",
                "c".repeat(64)
            ),
        );
        assert_eq!(
            parse_feed(&mac_with_tar, "macos-arm64"),
            Err(Problem::Invalid)
        );
    }

    /// A summary is optional display data and leaves the same validated package offer in place.
    #[test]
    fn an_optional_summary_is_localized_and_does_not_block_updates() {
        let mut document: Value = serde_json::from_str(&feed("0.3.0")).unwrap();
        let before = parse_feed(&document.to_string(), "macos-arm64").unwrap();
        assert_eq!(before.summary_for("en"), None);
        document["summary"] = serde_json::json!({
            "en": " Better update notices. ", "zh": "更新提示更清楚。", "de": false,
            "fr": "two\nlines", "ja": "あ".repeat(SUMMARY_MAX_CHARS + 1), "xx": "unsupported",
        });
        let offer = parse_feed(&document.to_string(), "macos-arm64").unwrap();
        assert_eq!(offer.summary_for("zh"), Some("更新提示更清楚。"));
        for language in ["en", "de", "fr", "ja", "xx", "pt"] {
            assert_eq!(offer.summary_for(language), Some("Better update notices."));
        }
        assert_eq!(offer.zip, before.zip);
        assert_eq!(offer.release_url(), before.release_url());
        document["summary"] = serde_json::json!(["unexpected shape"]);
        assert_eq!(
            parse_feed(&document.to_string(), "macos-arm64").unwrap(),
            before
        );
    }

    #[test]
    fn a_feed_with_a_bad_package_is_invalid() {
        let good = feed("0.3.0");
        let name = "Dogr-0.3.0-aaaaaaaa-arm64.zip";
        for bad in [
            // A path, another start or end, a hidden folder climb, a space.
            good.replace(name, "../Dogr-x.zip"),
            good.replace(name, "sub/Dogr-x.zip"),
            good.replace(name, "Other-0.3.0.zip"),
            good.replace(name, "Dogr-0.3.0.dmg"),
            good.replace(name, "Dogr-0..3.zip"),
            good.replace(name, "Dogr 0.3.zip"),
            // A size of nothing, or larger than a package can be.
            good.replace("1234567", "0"),
            good.replace("1234567", "999999999999"),
            // A checksum of the wrong length, upper case or not hexadecimal.
            good.replace(&"b".repeat(64), &"b".repeat(63)),
            good.replace(&"b".repeat(64), &"B".repeat(64)),
            good.replace(&"b".repeat(64), &"g".repeat(64)),
            // No package at all.
            good.replace(
                &format!(
                    r#","zip":{{"name":"{name}","size":1234567,"sha256":"{}"}}"#,
                    "b".repeat(64)
                ),
                "",
            ),
        ] {
            assert_eq!(
                parse_feed(&bad, "macos-arm64"),
                Err(Problem::Invalid),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn the_package_address_comes_from_the_tag_and_the_name() {
        let offer = parse_feed(&feed("0.3.0"), "macos-arm64").expect("offer");
        assert_eq!(
            offer.package_url(None),
            "https://github.com/mithyer/dogr-desktop/releases/download/v0.3.0-macos-arm64/Dogr-0.3.0-aaaaaaaa-arm64.zip"
        );
        // A folder replaces the release (tests); an empty one changes nothing.
        assert_eq!(
            offer.package_url(Some("file:///tmp/x/")),
            "file:///tmp/x/Dogr-0.3.0-aaaaaaaa-arm64.zip"
        );
        assert_eq!(offer.package_url(Some("")), offer.package_url(None));
    }

    #[test]
    fn a_damaged_feed_is_invalid() {
        for bad in [
            "",
            "not json",
            "[]",
            r#"{"schema":1}"#,
            &feed("0.3").replace("0.3.0", "0.3"),
            &feed("0.3.0").replace(&"a".repeat(40), "xyz"),
            &feed("0.3.0").replace(&"a".repeat(40), &"A".repeat(40)),
            &feed("0.3.0").replace("\"schema\":1", "\"schema\":0"),
        ] {
            assert_eq!(
                parse_feed(bad, "macos-arm64"),
                Err(Problem::Invalid),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_newer_schema_is_too_new() {
        // The newer shape may have renamed anything, even the fields this app reads.
        assert_eq!(
            parse_feed(r#"{"schema":2,"whatever":true}"#, "macos-arm64"),
            Err(Problem::TooNew)
        );
        assert_eq!(
            parse_feed(
                &feed("0.3.0").replace("\"schema\":1", "\"schema\":2"),
                "macos-arm64"
            ),
            Err(Problem::TooNew)
        );
    }

    #[test]
    fn a_feed_for_another_target_is_invalid() {
        assert_eq!(
            parse_feed(&feed("0.3.0"), "macos-x86_64"),
            Err(Problem::Invalid)
        );
    }

    #[test]
    fn a_feed_with_an_unsafe_tag_is_invalid() {
        for tag in [
            "",
            "-v1",
            "v1/../x",
            "v1 2",
            "v1..2",
            "v1?x=1",
            "v1#a",
            &"t".repeat(129),
        ] {
            let text = feed("0.3.0").replace("v0.3.0-macos-arm64", tag);
            assert_eq!(
                parse_feed(&text, "macos-arm64"),
                Err(Problem::Invalid),
                "{tag:?}"
            );
        }
        for tag in [
            "v1",
            "0.3.0",
            "v0.3.0-macos-arm64",
            "a_b.c-d",
            &"t".repeat(128),
        ] {
            assert!(tag_ok(tag), "{tag:?}");
        }
    }

    #[test]
    fn a_higher_version_is_available_and_the_same_one_is_up_to_date() {
        assert!(matches!(
            decide(&feed("0.3.0"), "macos-arm64", "0.2.0"),
            Status::Available(_)
        ));
        assert_eq!(
            decide(&feed("0.2.0"), "macos-arm64", "0.2.0"),
            Status::UpToDate
        );
        assert_eq!(
            decide(&feed("0.1.0"), "macos-arm64", "0.2.0"),
            Status::UpToDate
        );
        assert_eq!(
            decide("nope", "macos-arm64", "0.2.0"),
            Status::Failed(Problem::Invalid)
        );
    }

    #[test]
    fn an_automatic_failure_keeps_the_earlier_answer() {
        let offer = parse_feed(&feed("0.3.0"), "macos-arm64").expect("offer");
        let failed = || Status::Failed(Problem::Fetch("offline".into()));
        for before in [Status::Available(Box::new(offer.clone())), Status::UpToDate] {
            // Automatic: the earlier answer stays. Asked for: the failure is shown.
            assert_eq!(after_check(&before, failed(), false), before);
            assert_eq!(after_check(&before, failed(), true), failed());
            // A good answer always replaces the earlier one.
            assert_eq!(
                after_check(&before, Status::UpToDate, false),
                Status::UpToDate
            );
        }
        // With no earlier answer a failure is shown even when automatic.
        for before in [Status::Idle, Status::Checking, failed()] {
            assert_eq!(after_check(&before, failed(), false), failed());
        }
    }

    #[test]
    fn the_release_page_comes_from_the_tag_and_not_from_the_file() {
        // A file that carries its own address is ignored: only the checked tag is used.
        let text = feed("0.3.0").replace(
            "\"published\"",
            "\"release_url\":\"https://evil.example/x\",\"published\"",
        );
        let offer = parse_feed(&text, "macos-arm64").expect("offer");
        assert_eq!(
            offer.release_url(),
            "https://github.com/mithyer/dogr-desktop/releases/tag/v0.3.0-macos-arm64"
        );
    }

    #[test]
    fn an_offer_is_shown_like_the_running_version() {
        let offer = parse_feed(&feed("0.3.0"), "macos-arm64").expect("offer");
        assert_eq!(offer.shown_version(), "0.3");
        assert_eq!(offer.identity(), "0.3.0");
        assert!(!offer.is_preview());
        let offer = parse_feed(&feed("0.3.1"), "macos-arm64").expect("offer");
        assert_eq!(offer.shown_version(), "0.3.1");
        assert_eq!(offer.identity(), "0.3.1");
        let preview = parse_preview_feed(
            &preview_feed("0.4.0", 2, &"c".repeat(40), "2026-12-21T18:00:00Z"),
            "macos-arm64",
        )
        .expect("preview");
        assert!(preview.is_preview());
        assert_eq!(preview.shown_version(), "0.4.0-preview.2");
        assert_eq!(preview.identity(), "0.4.0-preview.2");
    }

    /// A preview update file for `macos-arm64` at the given version, build number, commit and timestamp.
    fn preview_feed(version: &str, build: u32, commit: &str, published: &str) -> String {
        format!(
            r#"{{"schema":1,"target":"macos-arm64","version":"{version}","preview_build":{build},"display_version":"{version}-preview.{build}","tag":"v{version}-preview-{build}","commit":"{commit}","published":"{published}","zip":{{"name":"Dogr-{version}-aaaaaaaa-arm64.zip","size":1234567,"sha256":"{}"}}}}"#,
            "b".repeat(64)
        )
    }

    /// A stable update file for `macos-arm64` with explicit commit and publication timestamp.
    fn stable_feed_at(version: &str, commit: &str, published: &str) -> String {
        format!(
            r#"{{"schema":1,"target":"macos-arm64","version":"{version}","tag":"v{version}","commit":"{commit}","published":"{published}","zip":{{"name":"Dogr-{version}-aaaaaaaa-arm64.zip","size":1234567,"sha256":"{}"}}}}"#,
            "b".repeat(64)
        )
    }

    #[test]
    fn a_preview_feed_requires_a_positive_preview_build() {
        let good = preview_feed("0.4.7", 1, &"1".repeat(40), "2026-12-21T18:00:00Z");
        let parsed = parse_preview_feed(&good, "macos-arm64").expect("valid preview");
        assert_eq!(parsed.preview_build, Some(1));
        assert_eq!(parsed.published.as_deref(), Some("2026-12-21T18:00:00Z"));
        // A plain stable feed is rejected as a preview feed.
        assert_eq!(
            parse_preview_feed(&feed("0.4.7"), "macos-arm64"),
            Err(Problem::Invalid)
        );
        // Zero build or mismatched display_version is invalid.
        let zero = good
            .replace("\"preview_build\":1", "\"preview_build\":0")
            .replace("0.4.7-preview.1", "0.4.7-preview.0");
        assert_eq!(parse_feed(&zero, "macos-arm64"), Err(Problem::Invalid));
        let mismatch = good.replace("0.4.7-preview.1", "0.4.7-preview.9");
        assert_eq!(parse_feed(&mismatch, "macos-arm64"), Err(Problem::Invalid));
    }

    #[test]
    fn preview_and_stable_feeds_pick_the_newer_build_without_loops() {
        let c_stable = "1".repeat(40);
        let c_p1 = "2".repeat(40);
        let c_p2 = "3".repeat(40);
        let c_stable_new = "4".repeat(40);
        let c_local = "5".repeat(40);
        let s46 = parse_feed(
            &stable_feed_at("0.4.6", &c_stable, "2026-12-21T01:00:00Z"),
            "macos-arm64",
        )
        .unwrap();
        let p46_1 = parse_preview_feed(
            &preview_feed("0.4.6", 1, &c_p1, "2026-12-21T10:00:00Z"),
            "macos-arm64",
        )
        .unwrap();
        let p46_2 = parse_preview_feed(
            &preview_feed("0.4.6", 2, &c_p2, "2026-12-21T12:00:00Z"),
            "macos-arm64",
        )
        .unwrap();
        let p47_1 = parse_preview_feed(
            &preview_feed("0.4.7", 1, &c_p1, "2026-12-21T10:00:00Z"),
            "macos-arm64",
        )
        .unwrap();
        let s47 = parse_feed(
            &stable_feed_at("0.4.7", &c_stable_new, "2026-12-22T10:00:00Z"),
            "macos-arm64",
        )
        .unwrap();

        fn on<'a>(version: &'a str, commit: &'a str) -> RunningBuild<'a> {
            RunningBuild {
                version,
                preview_build: None,
                commit_full: Some(commit),
                commit_short: Some(&commit[..6]),
            }
        }

        fn on_preview<'a>(version: &'a str, build: u32, commit: &'a str) -> RunningBuild<'a> {
            RunningBuild {
                version,
                preview_build: Some(build),
                commit_full: Some(commit),
                commit_short: Some(&commit[..6]),
            }
        }

        // Stable 0.4.6 user with preview enabled gets same-version 0.4.6-preview.1 published later.
        assert_eq!(
            decide_with_preview(
                Ok(s46.clone()),
                Ok(Some(p46_1.clone())),
                on("0.4.6", &c_stable)
            ),
            Status::Available(Box::new(p46_1.clone()))
        );
        // Once running 0.4.6-preview.1, matching commit reports UpToDate (no update loop).
        assert_eq!(
            decide_with_preview(Ok(s46.clone()), Ok(Some(p46_1.clone())), on("0.4.6", &c_p1)),
            Status::UpToDate
        );
        // Next preview 0.4.6-preview.2 on a new commit is offered.
        assert_eq!(
            decide_with_preview(Ok(s46.clone()), Ok(Some(p46_2.clone())), on("0.4.6", &c_p1)),
            Status::Available(Box::new(p46_2.clone()))
        );
        // Missing preview feed (404 -> Ok(None)) falls back cleanly to stable without failing.
        assert_eq!(
            decide_with_preview(Ok(s46.clone()), Ok(None), on("0.4.6", &c_stable)),
            Status::UpToDate
        );
        assert_eq!(
            decide_with_preview(Ok(s47.clone()), Ok(None), on("0.4.6", &c_stable)),
            Status::Available(Box::new(s47.clone()))
        );
        // Stable 0.4.7 published after 0.4.7-preview.1 wins: preview user upgrades to stable 0.4.7...
        assert_eq!(
            decide_with_preview(Ok(s47.clone()), Ok(Some(p47_1.clone())), on("0.4.7", &c_p1)),
            Status::Available(Box::new(s47.clone()))
        );
        // ...and a user already on stable 0.4.7 is UpToDate (never downgrades back to preview.1).
        assert_eq!(
            decide_with_preview(
                Ok(s47.clone()),
                Ok(Some(p47_1.clone())),
                on("0.4.7", &c_stable_new)
            ),
            Status::UpToDate
        );
        // Higher preview 0.4.7-preview.1 beats older stable 0.4.6.
        assert_eq!(
            decide_with_preview(
                Ok(s46.clone()),
                Ok(Some(p47_1.clone())),
                on("0.4.6", &c_stable)
            ),
            Status::Available(Box::new(p47_1.clone()))
        );
        // Local 0.4.7 build does not downgrade to stable 0.4.7 when no preview exists.
        assert_eq!(
            decide_with_preview(Ok(s47.clone()), Ok(None), on("0.4.7", &c_local)),
            Status::UpToDate
        );
        // If preview fails while stable already offers a newer release, still offer stable.
        assert_eq!(
            decide_with_preview(
                Ok(s47.clone()),
                Err(Problem::Fetch("timeout".into())),
                on("0.4.6", &c_stable)
            ),
            Status::Available(Box::new(s47))
        );
        // If preview fails and stable is already up to date, surface the preview error.
        assert_eq!(
            decide_with_preview(
                Ok(s46.clone()),
                Err(Problem::TooNew),
                on("0.4.6", &c_stable)
            ),
            Status::Failed(Problem::TooNew)
        );
        // Running build with compiled preview_build never downgrades to an older preview build...
        assert_eq!(
            decide_with_preview(
                Ok(s46.clone()),
                Ok(Some(p46_1.clone())),
                on_preview("0.4.6", 2, &c_p2)
            ),
            Status::UpToDate
        );
        // ...is UpToDate on the matching preview build + commit...
        assert_eq!(
            decide_with_preview(
                Ok(s46.clone()),
                Ok(Some(p46_1.clone())),
                on_preview("0.4.6", 1, &c_p1)
            ),
            Status::UpToDate
        );
        // ...upgrades from preview.1 to preview.2 even if built from the same commit...
        let p46_2_same_commit = parse_preview_feed(
            &preview_feed("0.4.6", 2, &c_p1, "2026-12-21T12:00:00Z"),
            "macos-arm64",
        )
        .unwrap();
        assert_eq!(
            decide_with_preview(
                Ok(s46.clone()),
                Ok(Some(p46_2_same_commit.clone())),
                on_preview("0.4.6", 1, &c_p1)
            ),
            Status::Available(Box::new(p46_2_same_commit))
        );
        // ...and graduates from 0.4.7-preview.1 to stable 0.4.7 even on the same commit or with preview turned off.
        let s47_same_commit = parse_feed(
            &stable_feed_at("0.4.7", &c_p1, "2026-12-22T10:00:00Z"),
            "macos-arm64",
        )
        .unwrap();
        assert_eq!(
            decide_with_preview(
                Ok(s47_same_commit.clone()),
                Ok(Some(p47_1)),
                on_preview("0.4.7", 1, &c_p1)
            ),
            Status::Available(Box::new(s47_same_commit))
        );
        assert_eq!(
            decide_for(
                &stable_feed_at("0.4.7", &c_p1, "2026-12-22T10:00:00Z"),
                "macos-arm64",
                on_preview("0.4.7", 1, &c_p1)
            ),
            Status::Available(Box::new(
                parse_feed(
                    &stable_feed_at("0.4.7", &c_p1, "2026-12-22T10:00:00Z"),
                    "macos-arm64"
                )
                .unwrap()
            ))
        );
        assert_eq!(
            decide_for(
                &stable_feed_at("0.4.6", &c_stable, "2026-12-21T01:00:00Z"),
                "macos-arm64",
                on_preview("0.4.7", 1, &c_p1)
            ),
            Status::UpToDate
        );
    }

    #[test]
    fn the_feed_address_is_fixed_unless_overridden() {
        assert_eq!(
            feed_url("macos-arm64", None),
            "https://raw.githubusercontent.com/mithyer/dogr-desktop/release-feeds/update/macos-arm64.json"
        );
        assert_eq!(
            feed_url("windows-x86_64", None),
            "https://raw.githubusercontent.com/mithyer/dogr-desktop/release-feeds/download/windows-x86_64.json"
        );
        assert_eq!(
            feed_url("linux-x86_64", None),
            "https://raw.githubusercontent.com/mithyer/dogr-desktop/release-feeds/download/linux-x86_64.json"
        );
        assert_eq!(
            feed_url("linux-arm64", None),
            "https://raw.githubusercontent.com/mithyer/dogr-desktop/release-feeds/download/linux-arm64.json"
        );
        assert_eq!(
            feed_url("macos-arm64", Some("  ")),
            feed_url("macos-arm64", None)
        );
        assert_eq!(
            feed_url("macos-arm64", Some(" file:///tmp/f.json ")),
            "file:///tmp/f.json"
        );
        assert_eq!(
            preview_feed_url("macos-arm64", None),
            "https://raw.githubusercontent.com/mithyer/dogr-desktop/release-feeds/preview/macos-arm64.json"
        );
        assert_eq!(
            preview_feed_url("windows-x86_64", None),
            "https://raw.githubusercontent.com/mithyer/dogr-desktop/release-feeds/preview/windows-x86_64.json"
        );
        assert_eq!(
            preview_feed_url("macos-arm64", Some(" file:///tmp/p.json ")),
            "file:///tmp/p.json"
        );
    }

    #[test]
    fn the_whats_new_page_is_named_by_language() {
        assert_eq!(whats_new_url("de"), "https://dogr.dev/de/desktop/whatsnew/");
        // English is named too, so a browser in another language cannot turn it into that language.
        assert_eq!(whats_new_url("en"), "https://dogr.dev/en/desktop/whatsnew/");
        // The site writes the folder of the traditional Chinese page in lower case.
        assert_eq!(
            whats_new_url("zh-TW"),
            "https://dogr.dev/zh-tw/desktop/whatsnew/"
        );
        assert_eq!(whats_new_url("ZH"), "https://dogr.dev/zh/desktop/whatsnew/");
        // Every language of the app has a page; anything else falls back to English.
        for language in crate::i18n::LANGUAGES {
            let url = whats_new_url(language);
            assert!(url.starts_with("https://dogr.dev/") && url.ends_with("/desktop/whatsnew/"));
            assert!(!url.contains(char::is_uppercase), "{language}");
        }
        assert_eq!(whats_new_url("xx"), whats_new_url("en"));
        assert_eq!(whats_new_url(""), whats_new_url("en"));
        assert_eq!(whats_new_url("../x"), whats_new_url("en"));
    }

    #[test]
    fn this_build_has_a_target_on_macos_windows_x64_and_linux() {
        let target = target_name();
        if cfg!(target_os = "macos") {
            assert!(matches!(target, Some("macos-arm64" | "macos-x86_64")));
        } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
            assert_eq!(target, Some("windows-x86_64"));
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(target, Some("linux-x86_64"));
        } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            assert_eq!(target, Some("linux-arm64"));
        } else {
            assert_eq!(target, None);
        }
    }

    #[test]
    fn the_last_line_curl_said_is_kept_short() {
        assert_eq!(
            last_line("a\n\ncurl: (6) Could not resolve host\n\n"),
            "curl: (6) Could not resolve host"
        );
        assert_eq!(last_line(""), "no answer");
        assert_eq!(last_line(&"x".repeat(500)).len(), 160);
    }

    #[test]
    fn a_file_is_read_and_a_missing_one_is_a_fetch_problem() {
        // curl is on every system this app runs on, but a test must not fail where it is not.
        if dogr_platform::spawn::command("curl")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = std::env::temp_dir().join(format!("dogr-app-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("feed.json");
        std::fs::write(&file, feed("0.3.0")).expect("write");
        let url = format!("file://{}", file.display());
        assert_eq!(fetch(&url).expect("text"), feed("0.3.0"));
        assert!(matches!(
            check(&url, "macos-arm64", "0.2.0"),
            Status::Available(_)
        ));
        let missing = format!("file://{}", dir.join("none.json").display());
        assert!(matches!(fetch(&missing), Err(Problem::Fetch(_))));
        // A file over the limit is not an update file.
        std::fs::write(&file, "x".repeat(FEED_MAX_BYTES + 1)).expect("write");
        assert!(fetch(&url).is_err());
        std::fs::remove_dir_all(&dir).expect("remove");
    }

    #[test]
    fn an_optional_feed_returns_none_when_missing() {
        if dogr_platform::spawn::command("curl")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("dogr-app-update-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let stable_file = dir.join("stable.json");
        let preview_file = dir.join("preview.json");
        let c1 = "1".repeat(40);
        let c2 = "2".repeat(40);
        std::fs::write(
            &stable_file,
            stable_feed_at("0.4.6", &c1, "2026-12-21T01:00:00Z"),
        )
        .expect("write stable");
        let stable_url = format!("file://{}", stable_file.display());
        let preview_url = format!("file://{}", preview_file.display());
        let running = RunningBuild {
            version: "0.4.6",
            preview_build: None,
            commit_full: Some(&c1),
            commit_short: Some(&c1[..6]),
        };
        // Missing preview file is treated as absent, not an error.
        assert_eq!(fetch_optional(&preview_url), Ok(None));
        assert_eq!(
            check_channel(&stable_url, Some(&preview_url), "macos-arm64", running),
            Status::UpToDate
        );
        // Once a preview file appears at the same base version with a new commit, check_channel offers it.
        std::fs::write(
            &preview_file,
            preview_feed("0.4.6", 1, &c2, "2026-12-21T10:00:00Z"),
        )
        .expect("write preview");
        match check_channel(&stable_url, Some(&preview_url), "macos-arm64", running) {
            Status::Available(offer) => assert_eq!(offer.shown_version(), "0.4.6-preview.1"),
            other => panic!("expected preview offer, got {other:?}"),
        }
        std::fs::remove_dir_all(&dir).expect("remove");
    }
}
