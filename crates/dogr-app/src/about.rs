//! The version of the app and the commit it was built from, for the line in the settings header.
//!
//! The version comes from `crates/dogr-app/Cargo.toml` (Cargo needs three numbers, `0.2.0` or `0.2.2`; a zero patch
//! number is left out on stable builds, so people see `0.2` or `0.2.2`, like the iOS app's `0.2`). Preview builds also
//! compile in `DOGR_PREVIEW_BUILD` (`1`, `2`, ...) and show the full base version with `-preview.<N>`, for example
//! `Dogr 0.4.7-preview.2 (6d13a0)`. The commit is written by `build.rs` as the first six characters of the git commit,
//! with a `+` when the working tree had uncommitted changes, the same label the iOS app shows (`Dogr 0.2 (6d13a0)`).
//! This module is plain data and text (no GPUI): it is tested on its own.
// TEST:about::tests (this file)

/// The version of this build as Cargo knows it, for example `0.2.2`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The preview build number `build.rs` embedded (`DOGR_PREVIEW_BUILD`), when compiled as a preview release.
pub const PREVIEW_BUILD: Option<&str> = option_env!("DOGR_PREVIEW_BUILD");

/// The commit label `build.rs` found (`DOGR_GIT_COMMIT`), exactly as written; `None` when the build was made without git.
pub const COMMIT: Option<&str> = option_env!("DOGR_GIT_COMMIT");

/// The full 40-character lowercase hexadecimal commit of a clean build (`DOGR_GIT_COMMIT_FULL`), when available.
pub const COMMIT_FULL: Option<&str> = option_env!("DOGR_GIT_COMMIT_FULL");

/// The version of the `dogr-shell` library this build links, as written in the library's own `Cargo.toml` (the settings page
/// shows it beside the herdr-core versions, so a report says which library and which core met). It is the library's own
/// constant, so there is no second number to keep.
// TEST:about::tests[the_library_version_is_three_numbers]
pub const LIBRARY_VERSION: &str = dogr_shell::tested::LIBRARY_VERSION;

/// The commit label `build.rs` found for the `dogr-shell` checkout (`DOGR_SHELL_GIT_COMMIT`), written like [`COMMIT`];
/// `None` when the library has no checkout of its own (a build from a source archive). The library's version number is
/// raised rarely, so this is what tells two builds of the library apart.
pub const LIBRARY_COMMIT: Option<&str> = option_env!("DOGR_SHELL_GIT_COMMIT");

/// The version as people read it: a patch number of zero is left out.
///
/// # Parameters
/// - `version`: a Cargo version such as `0.1.0` or `0.1.3`.
///
/// # Returns
/// `0.1` for `0.1.0`; the text unchanged when the patch number is not zero or the text has another shape.
// TEST:about::tests[a_zero_patch_number_is_left_out]
pub fn short_version(version: &str) -> String {
    match version.strip_suffix(".0") {
        // Only a version of the shape `major.minor.0` is shortened: `1.0` must not become `1`.
        Some(rest) if rest.matches('.').count() == 1 => rest.to_owned(),
        _ => version.to_owned(),
    }
}

/// Accepts a commit label only when it has the exact shape `build.rs` writes, so a damaged or foreign value is never
/// shown as if it were a commit.
///
/// # Parameters
/// - `raw`: the label, or `None` when the build has none.
///
/// # Returns
/// Six lowercase hexadecimal characters and an optional `+`; `None` for a missing value or another shape.
// TEST:about::tests[only_the_shape_build_rs_writes_is_a_commit_label]
pub fn commit_label(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    let digits = text.strip_suffix('+').unwrap_or(text);
    let hex = digits.len() == 6
        && digits
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    hex.then(|| text.to_owned())
}

/// Tells whether a 40-character commit hash represents the same clean build as the running binary.
///
/// # Parameters
/// - `offered_commit`: the 40-character lowercase hexadecimal commit from a release feed.
/// - `running_full`: the running binary's full commit ([`COMMIT_FULL`]), if compiled in.
/// - `running_short`: the running binary's short commit label ([`COMMIT`]), used as a fallback when clean (no `+`).
///
/// # Returns
/// `true` when the running build is clean and matches `offered_commit`.
// TEST:about::tests[running_commit_matches_clean_builds_only]
pub fn matches_commit(
    offered_commit: &str,
    running_full: Option<&str>,
    running_short: Option<&str>,
) -> bool {
    let offered_ok = offered_commit.len() == 40
        && offered_commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !offered_ok {
        return false;
    }
    if let Some(full) = running_full.map(str::trim)
        && full.len() == 40
        && full
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return full == offered_commit;
    }
    match commit_label(running_short) {
        Some(short) if !short.ends_with('+') => offered_commit.starts_with(&short),
        _ => false,
    }
}

/// Parses a preview build number only when it is a canonical positive decimal integer (`1`, `2`, ...).
///
/// # Parameters
/// - `raw`: the build number text (such as [`PREVIEW_BUILD`]), or `None`.
///
/// # Returns
/// The positive build number, or `None` when missing or malformed.
// TEST:about::tests[preview_build_number_accepts_only_positive_integers]
pub fn preview_build_number(raw: Option<&str>) -> Option<u32> {
    let text = raw?.trim();
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u32>().ok().filter(|&n| n >= 1)
}

/// Returns the positive preview build number compiled into this binary, or `None` for stable and local builds.
///
/// # Returns
/// [`preview_build_number`] of [`PREVIEW_BUILD`].
pub fn current_preview_build() -> Option<u32> {
    preview_build_number(PREVIEW_BUILD)
}

/// Formats the app version shown to people, including `-preview.<N>` for preview builds.
///
/// # Parameters
/// - `version`: the Cargo version of the build (for example `0.4.7` or `0.5.0`).
/// - `preview_build`: the optional preview build number (`1`, `2`, ...) as text.
///
/// # Returns
/// `<version>-preview.<N>` when `preview_build` is a positive integer, otherwise [`short_version`] of `version`.
// TEST:about::tests[preview_version_line_shows_the_preview_number]
pub fn display_version(version: &str, preview_build: Option<&str>) -> String {
    match preview_build_number(preview_build) {
        Some(build) => format!("{version}-preview.{build}"),
        None => short_version(version),
    }
}

/// The line the settings page shows: the app's name, its version (with `-preview.<N>` on preview builds) and, in
/// brackets, the commit.
///
/// # Parameters
/// - `version`: the Cargo version of the build.
/// - `preview_build`: the optional preview build number as [`preview_build_number`] accepts it, or `None`.
/// - `commit`: the commit label as [`commit_label`] accepts it, or `None`.
///
/// # Returns
/// For example `Dogr 0.4.7-preview.2 (6d13a0)`, `Dogr 0.1 (6d13a0)`, or `Dogr 0.1` without a commit label.
// TEST:about::tests[the_line_has_the_name_the_version_and_the_commit, preview_version_line_shows_the_preview_number]
pub fn version_line_for(
    version: &str,
    preview_build: Option<&str>,
    commit: Option<&str>,
) -> String {
    let shown = display_version(version, preview_build);
    match commit_label(commit) {
        Some(commit) => format!("Dogr {shown} ({commit})"),
        None => format!("Dogr {shown}"),
    }
}

/// The line the settings page shows for a non-preview build: the app's name, its version and, in brackets, the commit.
///
/// # Parameters
/// - `version`: the Cargo version of the build.
/// - `commit`: the commit label as [`commit_label`] accepts it, or `None`.
///
/// # Returns
/// For example `Dogr 0.1 (6d13a0)`, or `Dogr 0.1` when the build has no commit label.
// TEST:about::tests[the_line_has_the_name_the_version_and_the_commit]
pub fn version_line(version: &str, commit: Option<&str>) -> String {
    version_line_for(version, None, commit)
}

/// The line for this build.
///
/// # Returns
/// [`version_line_for`] of [`VERSION`], [`PREVIEW_BUILD`] and [`COMMIT`].
pub fn current_line() -> String {
    version_line_for(VERSION, PREVIEW_BUILD, COMMIT)
}

/// The library's version as the settings page shows it: the version as written, and in brackets the commit.
///
/// # Parameters
/// - `version`: the library's Cargo version, shown whole (`0.1.0`, unlike the app's own short form, because it is a
///   technical number that a report quotes).
/// - `commit`: the commit label as [`commit_label`] accepts it, or `None`.
///
/// # Returns
/// For example `0.1.0 (48c04d)`, or `0.1.0` when there is no usable commit label.
// TEST:about::tests[the_library_line_has_the_version_and_the_commit]
pub fn library_line(version: &str, commit: Option<&str>) -> String {
    match commit_label(commit) {
        Some(commit) => format!("{version} ({commit})"),
        None => version.to_owned(),
    }
}

/// The embedded Linux build identity stamp (`DOGR-BUILD:<version>:<commit>:<profile>\0`) read by
/// `tools/linux_package.py` to reject stale or mislabeled executables.
#[cfg(target_os = "linux")]
#[used]
static LINUX_BUILD_STAMP: &str = concat!(env!("DOGR_BUILD_STAMP"), "\0");

/// Retains the Linux build identity stamp in the compiled executable (no-op on other targets).
pub fn touch_build_stamp() {
    #[cfg(target_os = "linux")]
    std::hint::black_box(LINUX_BUILD_STAMP);
}

/// The library line for this build.
///
/// # Returns
/// [`library_line`] of [`LIBRARY_VERSION`] and [`LIBRARY_COMMIT`].
pub fn current_library_line() -> String {
    library_line(LIBRARY_VERSION, LIBRARY_COMMIT)
}

#[cfg(test)]
mod tests {
    use super::{
        commit_label, display_version, library_line, matches_commit, preview_build_number,
        short_version, version_line, version_line_for,
    };

    #[test]
    fn running_commit_matches_clean_builds_only() {
        let full = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
        let other = "a1b2c3ffffffffffffffffffffffffffffffffff";
        // Exact full-hash comparison wins over a matching 6-char prefix.
        assert!(matches_commit(full, Some(full), Some("a1b2c3")));
        assert!(!matches_commit(other, Some(full), Some("a1b2c3")));
        // Without a full hash, a clean 6-char label matches by prefix; a dirty `+` label never matches.
        assert!(matches_commit(full, None, Some("a1b2c3")));
        assert!(!matches_commit(full, None, Some("a1b2c3+")));
        assert!(!matches_commit(full, None, None));
        assert!(!matches_commit("not-a-commit", Some(full), Some("a1b2c3")));
    }

    #[test]
    fn a_zero_patch_number_is_left_out() {
        assert_eq!(short_version("0.1.0"), "0.1");
        assert_eq!(short_version("1.20.0"), "1.20");
        // A real patch number stays, and so does a shape that is not major.minor.patch.
        assert_eq!(short_version("0.1.3"), "0.1.3");
        assert_eq!(short_version("1.0"), "1.0");
        assert_eq!(short_version(""), "");
    }

    #[test]
    fn the_library_version_is_three_numbers() {
        // The settings page prints it as it is: three numbers, each a whole number.
        let parts: Vec<&str> = super::LIBRARY_VERSION.split('.').collect();
        assert_eq!(parts.len(), 3, "{}", super::LIBRARY_VERSION);
        assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()));
    }

    #[test]
    fn the_library_line_has_the_version_and_the_commit() {
        // The version is shown whole, even with a zero patch number.
        assert_eq!(library_line("0.1.0", Some("48c04d")), "0.1.0 (48c04d)");
        assert_eq!(library_line("0.1.0", Some("48c04d+")), "0.1.0 (48c04d+)");
        // A missing or damaged label leaves only the version.
        assert_eq!(library_line("0.1.0", None), "0.1.0");
        assert_eq!(library_line("0.1.0", Some("48C04D")), "0.1.0");
        // The line of the running build starts with the library's own version.
        assert!(super::current_library_line().starts_with(super::LIBRARY_VERSION));
    }

    #[test]
    fn only_the_shape_build_rs_writes_is_a_commit_label() {
        assert_eq!(commit_label(Some("6d13a0")).as_deref(), Some("6d13a0"));
        // A dirty tree is marked with a plus.
        assert_eq!(commit_label(Some("6d13a0+")).as_deref(), Some("6d13a0+"));
        assert_eq!(commit_label(Some(" 6d13a0\n")).as_deref(), Some("6d13a0"));
        for bad in ["", "6d13a", "6d13a01", "6D13A0", "zzzzzz", "6d13a0++", "+"] {
            assert_eq!(commit_label(Some(bad)), None, "{bad:?}");
        }
        assert_eq!(commit_label(None), None);
    }

    #[test]
    fn the_line_has_the_name_the_version_and_the_commit() {
        assert_eq!(version_line("0.1.0", Some("6d13a0")), "Dogr 0.1 (6d13a0)");
        assert_eq!(version_line("0.1.0", Some("6d13a0+")), "Dogr 0.1 (6d13a0+)");
        // Without a usable commit only the version is shown.
        assert_eq!(version_line("0.1.0", None), "Dogr 0.1");
        assert_eq!(version_line("0.1.0", Some("junk")), "Dogr 0.1");
    }

    #[test]
    fn preview_build_number_accepts_only_positive_integers() {
        assert_eq!(preview_build_number(Some("1")), Some(1));
        assert_eq!(preview_build_number(Some(" 42\n")), Some(42));
        for bad in [
            "",
            " ",
            "0",
            "01",
            "+1",
            "-1",
            "1a",
            "preview.1",
            "99999999999",
        ] {
            assert_eq!(preview_build_number(Some(bad)), None, "{bad:?}");
        }
        assert_eq!(preview_build_number(None), None);
    }

    #[test]
    fn preview_version_line_shows_the_preview_number() {
        assert_eq!(display_version("0.4.7", Some("1")), "0.4.7-preview.1");
        // Preview builds keep a zero patch number to match preview feeds and GitHub release titles.
        assert_eq!(display_version("0.5.0", Some("2")), "0.5.0-preview.2");
        assert_eq!(display_version("0.5.0", None), "0.5");
        assert_eq!(
            version_line_for("0.4.7", Some("2"), Some("215374")),
            "Dogr 0.4.7-preview.2 (215374)"
        );
        assert_eq!(
            version_line_for("0.4.7", Some("2"), None),
            "Dogr 0.4.7-preview.2"
        );
        assert_eq!(
            version_line_for("0.4.7", Some("0"), Some("215374")),
            "Dogr 0.4.7 (215374)"
        );
    }
}
