//! Finding the dogr-backend program (`dgrn`) on this computer, the way [`crate::core_bin`] finds `hc`.
//!
//! A dogr-backend is a second kind of core the window can be connected to (a saved record, see
//! `docs/handoff-dogr-backend.md`). Its program is `dogr-backend`, and `dgrn` is the name it is run by (a link
//! beside it), so both file names are tried. A program counts only when `--version` answers `dgrn X.Y.Z`: that is how
//! it is told from herdr-core (`hc`) and from any other `dgrn` on the `PATH`.
//!
//! Nothing here starts a core. The window never looks for a dogr-backend until the person adds a record of that kind.
// TEST:dgrn_bin::tests (this file)
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;

/// The program this process uses for a dogr-backend, once one was found or chosen.
static KNOWN: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The program to run for `dgrn`.
///
/// # Returns
/// The program [`use_program`] was given, or a bare `dgrn` (looked up on `PATH`) when none was.
pub fn program() -> PathBuf {
    KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .unwrap_or_else(|| PathBuf::from("dgrn"))
}

/// Uses this program for every dogr-backend from now on.
///
/// # Parameters
/// - `bin`: the program, checked by the caller (see [`version`]).
pub fn use_program(bin: PathBuf) {
    *KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(bin);
}

/// Makes sure the program for `dgrn` is one that runs, looking for it when it is not known or no longer answers.
///
/// An app started from the Dock has only the system's short `PATH`, so a bare `dgrn` would not be found for a core
/// that was added in an earlier run. This looks the way [`find`] does and keeps the result for every later launch.
/// It runs programs (and, last, the person's login shell), so it is blocking: call it from a thread of its own.
///
/// # Returns
/// The program that answers as a dogr-backend, or `None` when there is none on this computer.
// TEST:dgrn_link::tests[a_missing_program_is_told_in_words]
pub fn ensure() -> Option<PathBuf> {
    let known = KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    // The known program is tried first, so a program that was chosen and still runs is never replaced by another.
    let found = find(known.as_deref().and_then(Path::to_str))?;
    use_program(found.clone());
    Some(found)
}

/// What `--version` says when a program is a dogr-backend.
///
/// # Parameters
/// - `ok`: whether the program ended with success.
/// - `stdout`: what it printed.
///
/// # Returns
/// The line (`dgrn 0.1.23`), or `None` when this is some other program (herdr-core says `hc ...`).
// TEST:dgrn_bin::tests[only_an_answer_that_says_dgrn_counts]
pub fn parse_version(ok: bool, stdout: &str) -> Option<String> {
    let text = stdout.trim();
    (ok && text.starts_with("dgrn ")).then(|| text.to_owned())
}

/// Runs `bin --version`.
///
/// # Parameters
/// - `bin`: the program.
///
/// # Returns
/// `dgrn X.Y.Z` when `bin` is a dogr-backend and runs, else `None`.
pub fn version(bin: &Path) -> Option<String> {
    let out = dogr_platform::spawn::command(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    parse_version(out.status.success(), &String::from_utf8_lossy(&out.stdout))
}

/// The two file names a dogr-backend goes by.
///
/// # Parameters
/// - `dir`: a folder.
// TEST:dgrn_bin::tests[both_names_of_the_program_are_tried]
fn names(dir: &Path) -> [PathBuf; 2] {
    let exe = std::env::consts::EXE_SUFFIX;
    [
        dir.join(format!("dgrn{exe}")),
        dir.join(format!("dogr-backend{exe}")),
    ]
}

/// The folder the Windows installer (`install.ps1`) leaves dogr-backend in, as a place to look beside `PATH`.
///
/// The installer adds that folder to the person's `PATH` in the registry, but a program that is already running keeps
/// the `PATH` it started with, so a window opened before the install would never find the program through `PATH`.
/// Elsewhere there is nothing to add: the usual folders of [`crate::core_bin::usual_dirs`] already hold `~/.local/bin`.
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `chosen`: the value of `DGRN_INSTALL_DIR` in the environment, when it is set.
/// - `local_app_data`: the value of `LOCALAPPDATA` in the environment, when it is set.
/// - `windows`: whether this is Windows (a parameter so a test can ask for the Windows answer on any system).
///
/// # Returns
/// The folder on Windows, an empty list elsewhere.
// TEST:dgrn_bin::tests[the_windows_installer_folder_is_a_place_to_look]
fn installer_dirs(
    home: &Path,
    chosen: Option<std::ffi::OsString>,
    local_app_data: Option<std::ffi::OsString>,
    windows: bool,
) -> Vec<PathBuf> {
    if !windows {
        return Vec::new();
    }
    vec![crate::install::dgrn_install_dir(
        home,
        chosen,
        local_app_data,
        crate::install::ScriptShell::PowerShell,
    )]
}

/// Looks for a dogr-backend.
///
/// # Parameters
/// - `configured`: a program the person chose, if any (tried first; a leading `~/` is expanded).
///
/// # Returns
/// The first program that runs and answers as a dogr-backend, looking in this order: `configured`; the folders of
/// `DOGR_DGRN_DIRS` alone when that variable is set (a check that replaces every place to look); `PATH` and the usual
/// folders; the `PATH` of the person's login shell (an app started from the Dock has only the system's short one).
pub fn find(configured: Option<&str>) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_default();
    let runs = |p: &Path| p.is_file() && version(p).is_some();
    if let Some(chosen) = configured.map(str::trim).filter(|c| !c.is_empty())
        && let Some(found) =
            crate::core_bin::pick(vec![crate::core_bin::expand(chosen, &home)], &runs)
    {
        return Some(found);
    }
    let from = |dirs: &OsStr| -> Vec<PathBuf> {
        std::env::split_paths(dirs)
            .flat_map(|d| names(&d))
            .collect()
    };
    if let Some(dirs) = std::env::var_os("DOGR_DGRN_DIRS") {
        return crate::core_bin::pick(from(&dirs), &runs);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let own = installer_dirs(
        &home,
        std::env::var_os("DGRN_INSTALL_DIR"),
        std::env::var_os("LOCALAPPDATA"),
        cfg!(windows),
    );
    let quick: Vec<PathBuf> = std::env::split_paths(&path)
        .chain(crate::core_bin::usual_dirs(&home))
        .chain(own)
        .flat_map(|d| names(&d))
        .collect();
    crate::core_bin::pick(quick, &runs).or_else(|| {
        let login = crate::core_bin::login_shell_path()?;
        crate::core_bin::pick(from(&login), &runs)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dogr-backend answers `dgrn X.Y.Z`; herdr-core, a failure and silence do not count.
    #[test]
    fn only_an_answer_that_says_dgrn_counts() {
        assert_eq!(
            parse_version(true, "dgrn 0.1.23\n"),
            Some("dgrn 0.1.23".to_owned())
        );
        assert_eq!(parse_version(true, "hc 0.1.22"), None);
        assert_eq!(parse_version(false, "dgrn 0.1.23"), None);
        assert_eq!(parse_version(true, ""), None);
    }

    /// Both file names are tried, `dgrn` first.
    #[test]
    fn both_names_of_the_program_are_tried() {
        let names = names(Path::new("/x"));
        assert_eq!(
            names[0].file_name().unwrap(),
            OsStr::new(&format!("dgrn{}", std::env::consts::EXE_SUFFIX))
        );
        assert!(names[1].to_string_lossy().contains("dogr-backend"));
    }

    /// On Windows the installer's own folder is looked at beside `PATH`, so a window that was opened before the install
    /// finds the program at once; elsewhere there is nothing to add.
    // TEST:dgrn_bin[installer_dirs]
    #[test]
    fn the_windows_installer_folder_is_a_place_to_look() {
        let home = Path::new("/home/me");
        let local = Some(std::ffi::OsString::from("/win/local"));
        assert_eq!(
            installer_dirs(home, None, local.clone(), true),
            vec![
                PathBuf::from("/win/local")
                    .join("Programs")
                    .join("dogr-backend")
            ]
        );
        // A folder the person chose for the installer is the one that holds the program.
        assert_eq!(
            installer_dirs(home, Some("/opt/dgrn".into()), local.clone(), true),
            vec![PathBuf::from("/opt/dgrn")]
        );
        assert!(installer_dirs(home, None, local, false).is_empty());
    }

    /// Nothing known means a bare `dgrn`; a chosen program is the one every launch runs.
    #[test]
    fn a_chosen_program_is_the_one_that_runs() {
        // The one process-wide value is only set here and in no other test of this crate.
        assert_eq!(program(), PathBuf::from("dgrn"));
        use_program(PathBuf::from("/opt/x/dgrn"));
        assert_eq!(program(), PathBuf::from("/opt/x/dgrn"));
        assert_eq!(
            crate::Launch::dogr_backend_session("work").program,
            PathBuf::from("/opt/x/dgrn")
        );
        *KNOWN.lock().unwrap() = None;
    }
}
