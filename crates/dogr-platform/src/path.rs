//! The program search path of a window app.
//!
//! An app started from Finder, the Dock or `open` is not started by a shell, so it gets the system's short `PATH`
//! (`/usr/bin:/bin:/usr/sbin:/sbin` on macOS), without the folders where people keep `hc` (`~/.local/bin`,
//! `~/.cargo/bin`, Homebrew). The app starts `hc` and `ssh` by bare name, so [`completed`] adds the usual folders that
//! really exist, after the ones already there (a folder the person put first stays first). On Windows the search path is
//! complete as the installer leaves it, so nothing is added.
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The folders, relative to the home folder, where a person's own programs live.
#[cfg(not(windows))]
const HOME_FOLDERS: [&str; 2] = [".local/bin", ".cargo/bin"];

/// The folders, absolute, where package managers put programs (Homebrew on macOS/Linux and the traditional local
/// folder).
#[cfg(target_os = "linux")]
const SYSTEM_FOLDERS: [&str; 3] = [
    "/opt/homebrew/bin",
    "/home/linuxbrew/.linuxbrew/bin",
    "/usr/local/bin",
];

/// The folders, absolute, where package managers put programs (Homebrew on Apple Silicon and on Intel, and the
/// traditional local folder).
#[cfg(all(not(windows), not(target_os = "linux")))]
const SYSTEM_FOLDERS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// The search path with the usual program folders added.
///
/// # Parameters
/// - `path`: the current `PATH` value, or `None` when it is not set.
/// - `home`: the person's home folder, or `None` when the system gives none.
/// - `exists`: tells whether a folder exists (a parameter so a test needs no real folders).
///
/// # Returns
/// The new value for `PATH`, or `None` when nothing has to change (nothing to add, or the system needs no help).
/// TEST:path::tests
pub fn completed(
    path: Option<&OsString>,
    home: Option<&Path>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<OsString> {
    #[cfg(windows)]
    {
        let _ = (path, home, exists);
        None
    }
    #[cfg(not(windows))]
    {
        let mut folders: Vec<PathBuf> = path
            .map(|p| std::env::split_paths(p).collect())
            .unwrap_or_default();
        let before = folders.len();
        let candidates = home
            .into_iter()
            .flat_map(|home| HOME_FOLDERS.iter().map(move |f| home.join(f)))
            .chain(SYSTEM_FOLDERS.iter().map(PathBuf::from));
        for folder in candidates {
            // Only folders that exist and are not there already are added, so a repeated call changes nothing.
            if !folders.contains(&folder) && exists(&folder) {
                folders.push(folder);
            }
        }
        if folders.len() == before {
            return None;
        }
        std::env::join_paths(folders).ok()
    }
}

/// Completes this process's own `PATH`; call it once, first thing in `main`, before any other thread exists.
///
/// # Returns
/// `true` when the value was changed.
pub fn complete_own() -> bool {
    let path = std::env::var_os("PATH");
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);
    match completed(path.as_ref(), home.as_deref(), &|p| p.is_dir()) {
        Some(value) => {
            // SAFETY: called at the start of `main`, before the app starts any thread, so no other thread reads or
            // writes the environment at the same time (the reason `set_var` is unsafe since the 2024 edition).
            unsafe { std::env::set_var("PATH", value) };
            true
        }
        None => false,
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::completed;
    use std::ffi::OsString;
    use std::path::Path;

    /// Every folder exists, as on the owner's Mac.
    fn all(_: &Path) -> bool {
        true
    }

    #[test]
    fn the_short_finder_path_gets_the_usual_folders_after_it() {
        let short = OsString::from("/usr/bin:/bin:/usr/sbin:/sbin");
        let got = completed(Some(&short), Some(Path::new("/Users/me")), &all).unwrap();
        let expected = if cfg!(target_os = "linux") {
            "/usr/bin:/bin:/usr/sbin:/sbin:/Users/me/.local/bin:/Users/me/.cargo/bin:/opt/homebrew/bin:/home/linuxbrew/.linuxbrew/bin:/usr/local/bin"
        } else {
            "/usr/bin:/bin:/usr/sbin:/sbin:/Users/me/.local/bin:/Users/me/.cargo/bin:/opt/homebrew/bin:/usr/local/bin"
        };
        assert_eq!(got, OsString::from(expected));
    }

    #[test]
    fn only_folders_that_exist_are_added() {
        let short = OsString::from("/usr/bin");
        let only_local = |p: &Path| p == Path::new("/Users/me/.local/bin");
        let got = completed(Some(&short), Some(Path::new("/Users/me")), &only_local).unwrap();
        assert_eq!(got, OsString::from("/usr/bin:/Users/me/.local/bin"));
        assert_eq!(
            completed(Some(&short), Some(Path::new("/Users/me")), &|_| false),
            None
        );
    }

    #[test]
    fn a_complete_path_stays_as_it_is_and_the_order_is_kept() {
        let full = OsString::from(if cfg!(target_os = "linux") {
            "/usr/local/bin:/Users/me/.local/bin:/opt/homebrew/bin:/home/linuxbrew/.linuxbrew/bin:/Users/me/.cargo/bin:/usr/bin"
        } else {
            "/usr/local/bin:/Users/me/.local/bin:/opt/homebrew/bin:/Users/me/.cargo/bin:/usr/bin"
        });
        assert_eq!(
            completed(Some(&full), Some(Path::new("/Users/me")), &all),
            None
        );
    }

    #[test]
    fn a_missing_path_or_home_is_handled() {
        // No PATH at all: the usual folders become the path.
        let got = completed(None, Some(Path::new("/Users/me")), &all).unwrap();
        assert!(got.to_string_lossy().starts_with("/Users/me/.local/bin"));
        // No home: only the system folders.
        let got = completed(None, None, &all).unwrap();
        let expected = if cfg!(target_os = "linux") {
            "/opt/homebrew/bin:/home/linuxbrew/.linuxbrew/bin:/usr/local/bin"
        } else {
            "/opt/homebrew/bin:/usr/local/bin"
        };
        assert_eq!(got, OsString::from(expected));
    }
}
