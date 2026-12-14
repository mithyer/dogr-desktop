//! The `dgrs` command-line tool carried by this app (docs/design.md, "The `dgrs` command ships inside the app").
//!
//! `dgrs` is the command line of the `dogr-shell` library. It is not a second program in the app: the app's own executable
//! carries it, and answers as `dgrs` when it is started under that name (the library's `command::is_program_name`, design
//! D55 of the library). A symbolic link named `dgrs` to the app's executable is therefore the tool, which is why the
//! signature and the notarization of the app stay as they are.
//!
//! Two kinds of link exist, and they never touch a file the person owns without being asked:
//! - the **terminal folder**, `<settings folder>/bin/dgrs`, ensured by the app itself when a terminal starts on this
//!   computer; its folder is put in front of `PATH` for those terminals only, so a program or an agent that runs in Dogr
//!   finds `dgrs` without any setup;
//! - the **person's link**, `~/.local/bin/dgrs`, made only when the person presses the button of the settings page, so
//!   that terminals outside Dogr can use the tool too.
//!
//! Everything here is plain data and plain file calls (no window), so it is tested on its own.
// TEST:dgrs_tool::tests (this file)
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

/// The name of the link, and of the tool.
pub const LINK_NAME: &str = "dgrs";

/// The name the tool had in Dogr 0.3.0 to 0.3.3 (`dgr`). The app no longer answers to it, so a link of ours that still
/// has this name would open a second window of the app instead of running the tool; [`remove_old_link`] takes it away.
const OLD_LINK_NAME: &str = "dgr";

/// The file name of the app's own executable; a link to a file of this name counts as a link to a Dogr.
const PROGRAM_NAME: &str = "dogr-app";

/// What is at the place of the person's link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkState {
    /// Nothing is there: the button makes the link.
    Missing,
    /// A link to this very program.
    Linked,
    /// A link to another copy of Dogr that is still there (an older copy, another folder): it may be pointed here.
    Other(PathBuf),
    /// A link to a Dogr program that is gone (the app was moved or removed): it may be pointed here.
    Dangling(PathBuf),
    /// Something else is there (a file, or a link to some other program): never touched.
    Blocked,
    /// This system cannot make the link, or the home folder is not known: the page says nothing about it.
    Unavailable,
}

/// What a look at the link's place found, before it is compared with this program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Nothing is there.
    Nothing,
    /// A symbolic link.
    Link {
        /// Where it points, made absolute against the link's own folder.
        target: PathBuf,
        /// Whether the target is there.
        exists: bool,
    },
    /// A file, a folder or anything else that is not a symbolic link.
    Other,
}

/// Why the link could not be changed.
#[derive(Debug)]
pub enum LinkError {
    /// Something that is not a link to a Dogr is at its place.
    Blocked,
    /// This system cannot make links, or the home folder or this program is not known.
    Unavailable,
    /// A file call failed.
    Io(io::Error),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Technical words for logs and tests; the settings page turns non-I/O errors into translated text.
            LinkError::Blocked => f.write_str("another file is in the way"),
            LinkError::Unavailable => f.write_str("link is unavailable on this system"),
            LinkError::Io(error) => write!(f, "{}", error.kind()),
        }
    }
}

/// Tells whether a path names a Dogr program, by its file name.
///
/// # Parameters
/// - `path`: any path.
fn is_dogr_program(path: &Path) -> bool {
    path.file_name().and_then(OsStr::to_str) == Some(PROGRAM_NAME)
}

/// Compares what was found at the link's place with this program.
///
/// # Parameters
/// - `found`: what a look at the place found ([`inspect`]).
/// - `exe`: this program, as the system names it.
///
/// # Returns
/// The state the settings page shows. A link counts as ours only when it points at a program named like ours: a link
/// to some other file, even a program called `dgrs`, belongs to the person and is left alone.
// TEST:dgrs_tool::tests[the_state_follows_what_is_at_the_place]
pub fn classify(found: &Found, exe: &Path) -> LinkState {
    match found {
        Found::Nothing => LinkState::Missing,
        Found::Other => LinkState::Blocked,
        Found::Link { target, exists } => {
            if same_file(target, exe) {
                LinkState::Linked
            } else if !is_dogr_program(target) {
                LinkState::Blocked
            } else if *exists {
                LinkState::Other(target.clone())
            } else {
                LinkState::Dangling(target.clone())
            }
        }
    }
}

/// Tells whether two paths name the same file: equal as written, or the same file once links are followed.
///
/// # Parameters
/// - `a`: the first path.
/// - `b`: the second path.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
}

/// Looks at the place of a link without following it.
///
/// # Parameters
/// - `link`: the path of the link.
///
/// # Returns
/// What is there; an unreadable place counts as something else, so it is never written over.
// TEST:dgrs_tool::tests[a_link_is_made_replaced_and_removed_but_a_file_is_never_touched]
pub fn inspect(link: &Path) -> Found {
    let Ok(meta) = std::fs::symlink_metadata(link) else {
        // Nothing there; a place that cannot be read for another reason is reported as in the way.
        return if matches!(link.try_exists(), Ok(false)) {
            Found::Nothing
        } else {
            Found::Other
        };
    };
    if !meta.file_type().is_symlink() {
        return Found::Other;
    }
    let Ok(raw) = std::fs::read_link(link) else {
        return Found::Other;
    };
    // A relative target is relative to the folder of the link.
    let target = match (raw.is_absolute(), link.parent()) {
        (false, Some(parent)) => parent.join(raw),
        _ => raw,
    };
    let exists = target.exists();
    Found::Link { target, exists }
}

/// The person's link: `~/.local/bin/dgrs`, the folder where `hc` and `rex` are installed too.
///
/// # Parameters
/// - `home`: the person's home folder.
///
/// # Returns
/// The path `~/.local/bin/dgrs` under `home`.
pub fn person_link(home: &Path) -> PathBuf {
    home.join(".local").join("bin").join(LINK_NAME)
}

/// The person's link as the settings page names it (the same on every computer, so the home folder stays out of it).
pub const PERSON_LINK_TEXT: &str = "~/.local/bin/dgrs";

/// The person's home folder and this program, which the settings page needs to look at the link or to change it.
///
/// # Returns
/// Both, or `None` where links are not made (not a Unix system) or one of them is not known.
pub fn home_and_exe() -> Option<(PathBuf, PathBuf)> {
    if !cfg!(unix) {
        return None;
    }
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)?;
    let exe = std::env::current_exe().ok()?;
    Some((home, exe))
}

/// The state of the person's link, for the settings page.
///
/// # Parameters
/// - `home`: the person's home folder, or `None` when the system gives none.
/// - `exe`: this program.
///
/// # Returns
/// The state; [`LinkState::Unavailable`] where links cannot be made or there is no home folder.
// TEST:dgrs_tool::tests[a_link_is_made_replaced_and_removed_but_a_file_is_never_touched]
pub fn person_state(home: Option<&Path>, exe: Option<&Path>) -> LinkState {
    match (cfg!(unix), home, exe) {
        (true, Some(home), Some(exe)) => classify(&inspect(&person_link(home)), exe),
        _ => LinkState::Unavailable,
    }
}

/// Makes a symbolic link, replacing a link that is there.
///
/// The new link is made beside the old one and moved over it, so a program that is just looking for `dgrs` finds the old
/// link or the new one, never a gap.
///
/// # Parameters
/// - `target`: what the link points at.
/// - `link`: the path of the link.
#[cfg(unix)]
fn put_link(target: &Path, link: &Path) -> io::Result<()> {
    use std::ffi::OsString;
    if let Some(folder) = link.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut spare = OsString::from(".");
    spare.push(link.file_name().unwrap_or(OsStr::new(LINK_NAME)));
    spare.push(format!(".new{}", std::process::id()));
    let spare = link.with_file_name(spare);
    // A leftover of an earlier run that stopped half way would make the call fail.
    let _ = std::fs::remove_file(&spare);
    std::os::unix::fs::symlink(target, &spare)?;
    std::fs::rename(&spare, link).inspect_err(|_| {
        let _ = std::fs::remove_file(&spare);
    })
}

/// The system has no links the app makes (the tool is carried by the program under a name, and Windows has none).
#[cfg(not(unix))]
fn put_link(_target: &Path, _link: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// Makes the person's link, or points it at this program.
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `exe`: this program.
///
/// # Returns
/// `Ok` when the link points at this program afterwards. [`LinkError::Blocked`] when something that is not a link to a
/// Dogr is there: it is never replaced.
// TEST:dgrs_tool::tests[a_link_is_made_replaced_and_removed_but_a_file_is_never_touched]
pub fn install_person_link(home: &Path, exe: &Path) -> Result<(), LinkError> {
    let link = person_link(home);
    let result = match classify(&inspect(&link), exe) {
        LinkState::Linked => Ok(()),
        LinkState::Missing | LinkState::Other(_) | LinkState::Dangling(_) => {
            put_link(exe, &link).map_err(LinkError::Io)
        }
        LinkState::Blocked => Err(LinkError::Blocked),
        LinkState::Unavailable => Err(LinkError::Unavailable),
    };
    // The link of the old name goes once the new one is in place (best effort: the new link is what the person asked for).
    if result.is_ok()
        && let Some(folder) = link.parent()
    {
        let _ = remove_old_link(folder, exe);
    }
    result
}

/// Removes the person's link when it is a link to a Dogr (this copy or another).
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `exe`: this program.
///
/// # Returns
/// `Ok` when no link of ours is left. [`LinkError::Blocked`] when something else is there.
// TEST:dgrs_tool::tests[a_link_is_made_replaced_and_removed_but_a_file_is_never_touched]
pub fn remove_person_link(home: &Path, exe: &Path) -> Result<(), LinkError> {
    let link = person_link(home);
    let result = match classify(&inspect(&link), exe) {
        LinkState::Missing => Ok(()),
        LinkState::Linked | LinkState::Other(_) | LinkState::Dangling(_) => {
            std::fs::remove_file(&link).map_err(LinkError::Io)
        }
        LinkState::Blocked => Err(LinkError::Blocked),
        LinkState::Unavailable => Err(LinkError::Unavailable),
    };
    // "No link of ours is left" includes the link the tool had under its old name.
    if result.is_ok()
        && let Some(folder) = link.parent()
    {
        let _ = remove_old_link(folder, exe);
    }
    result
}

/// Takes away a link named like the tool's old name (`dgr`) when it is a link to a Dogr program.
///
/// A link to any copy of Dogr counts (this one, another that is still there, or one that is gone); a file, or a link to
/// some other program (a `dgr` the person built), is left alone, the same rule as for the new link.
///
/// # Parameters
/// - `folder`: the folder that holds the link (the terminal folder, or `~/.local/bin`).
/// - `exe`: this program.
///
/// # Returns
/// `Ok` when no link of ours with the old name is left; the error of the file call when removing it failed.
// TEST:dgrs_tool::tests[the_old_dgr_link_of_ours_is_taken_away_and_nothing_else]
pub fn remove_old_link(folder: &Path, exe: &Path) -> io::Result<()> {
    let old = folder.join(OLD_LINK_NAME);
    match classify(&inspect(&old), exe) {
        LinkState::Linked | LinkState::Other(_) | LinkState::Dangling(_) => {
            std::fs::remove_file(&old)
        }
        _ => Ok(()),
    }
}

/// Makes the terminal folder's link: `<settings folder>/bin/dgrs` pointing at this program.
///
/// It is made again whenever it points elsewhere, so a copy of Dogr that moved, or a build run from another folder, is
/// the one the terminals it starts find.
///
/// # Parameters
/// - `config_dir`: the settings folder.
/// - `exe`: this program.
///
/// # Returns
/// The folder to put in front of `PATH`.
// TEST:dgrs_tool::tests[the_terminal_folder_holds_a_link_to_this_program]
pub fn prepare_terminal_folder(config_dir: &Path, exe: &Path) -> io::Result<PathBuf> {
    let folder = config_dir.join("bin");
    let link = folder.join(LINK_NAME);
    let right = matches!(inspect(&link), Found::Link { ref target, .. } if target == exe);
    if !right {
        put_link(exe, &link)?;
    }
    // A link of the old name (Dogr 0.3.0 to 0.3.3 made one here) would open a second window; a failure to remove it
    // must not keep a terminal from starting.
    let _ = remove_old_link(&folder, exe);
    Ok(folder)
}

/// The `PATH` for a terminal on this computer: the terminal folder in front of the app's own `PATH`.
///
/// The terminal gets this whole value, not an addition, because the environment given at a start replaces a variable of the
/// same name (checked against a real core, library test `herdr_live[an_environment_given_at_start_is_added_to_the_cores_own]`).
///
/// # Parameters
/// - `folder`: the terminal folder ([`prepare_terminal_folder`]).
/// - `path`: the app's own `PATH`, or `None` when it has none.
///
/// # Returns
/// The new value, or `None` when it cannot be written as text (the terminal then keeps what the core has).
// TEST:dgrs_tool::tests[the_terminal_path_puts_the_folder_first_once]
pub fn terminal_path(folder: &Path, path: Option<&OsStr>) -> Option<String> {
    let rest: Vec<PathBuf> = path
        .filter(|p| !p.is_empty())
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    let mut all = vec![folder.to_path_buf()];
    // The folder is only first once, even when the app was started from a terminal that had it already.
    // Empty segments in `PATH` are dropped so a trailing or doubled separator never adds `.` to `PATH`.
    all.extend(
        rest.into_iter()
            .filter(|p| !p.as_os_str().is_empty() && p != folder),
    );
    std::env::join_paths(all).ok()?.into_string().ok()
}

/// [`path_for_local_terminals`] with its inputs passed in, so tests need no real environment variables.
///
/// # Parameters
/// - `config_dir`: the settings folder, or `None` when none is known.
/// - `exe`: this program, or `None` when it is not known.
/// - `path`: the app's own `PATH`, or `None` when it has none.
///
/// # Returns
/// The `PATH` with `<config_dir>/bin` first, or `None` when the folder or link could not be made.
// TEST:dgrs_tool::tests[the_terminal_folder_holds_a_link_to_this_program]
pub fn path_for_local_terminals_in(
    config_dir: Option<&Path>,
    exe: Option<&Path>,
    path: Option<&OsStr>,
) -> Option<String> {
    let folder = prepare_terminal_folder(config_dir?, exe?).ok()?;
    terminal_path(&folder, path)
}

/// The `PATH` to give a terminal that starts on this computer, or `None` where the tool cannot be offered (no settings
/// folder, no way to name this program, a system without links, or a failed file call).
///
/// Checks the terminal folder and its link on each call (only metadata lookups when already in place), so deleting
/// `<settings folder>/bin` while the app runs still makes it again at the next terminal.
///
/// # Returns
/// The new `PATH` value, or `None` when the folder cannot be prepared.
// TEST:dgrs_tool::tests[the_terminal_folder_holds_a_link_to_this_program]
pub fn path_for_local_terminals() -> Option<String> {
    let config_dir = dogr_platform::dirs::config_dir()?;
    let exe = std::env::current_exe().ok()?;
    path_for_local_terminals_in(
        Some(&config_dir),
        Some(&exe),
        std::env::var_os("PATH").as_deref(),
    )
}

/// Whether the current invocation should run the embedded `dgrs` CLI instead of opening the desktop window.
///
/// On Unix, launching through a symlink named `dgrs` triggers CLI mode; additionally, on Linux `std::env::current_exe()`
/// resolves `/proc/self/exe` past the symlink to `dogr-app`, so `dgrs bench run` spawns `<exe> probe ...` with
/// `argv[0] == "dogr-app"`. Accepting the internal `probe` subcommand keeps benchmarking working without needing
/// `--probe-path`.
///
/// # Parameters
/// - `argv0`: the program name (`args_os().next()`).
/// - `first_arg`: the first positional argument, if any.
///
/// # Returns
/// `true` when the CLI should handle the process.
// TEST:dgrs_tool::tests[started_as_dgrs_or_probe_runs_the_cli]
#[cfg(unix)]
pub fn should_run_cli(argv0: &OsStr, first_arg: Option<&OsStr>) -> bool {
    dogr_shell_cli::command::is_program_name(argv0) || first_arg == Some(OsStr::new("probe"))
}

/// Runs the command line when this process was started as `dgrs` or as a benchmark `probe`; call it first thing in
/// `main`, before the app does anything of its own (it starts no thread, opens no window and reads no setting).
///
/// # Returns
/// The exit status when the CLI ran; `None` for an ordinary start of the app.
// TEST:dgrs_tool::tests[started_as_dgrs_or_probe_runs_the_cli]
#[cfg(unix)]
pub fn run_if_started_as_dgrs() -> Option<u8> {
    let mut args = std::env::args_os();
    let argv0 = args.next()?;
    let first_arg = args.next();
    should_run_cli(&argv0, first_arg.as_deref()).then(dogr_shell_cli::command::run)
}

/// Windows has no `dgrs` link: the app is a window program there and cannot print to a console.
#[cfg(not(unix))]
pub fn run_if_started_as_dgrs() -> Option<u8> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::ffi::OsString;

    /// A scratch folder that is removed when the test ends.
    #[cfg(unix)]
    struct Scratch(PathBuf);

    #[cfg(unix)]
    impl Scratch {
        /// Makes an empty folder under the system's temporary folder.
        ///
        /// # Parameters
        /// - `name`: a name that is different in every test.
        fn new(name: &str) -> Scratch {
            let path =
                std::env::temp_dir().join(format!("dogr-dgrs-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Scratch(path)
        }
    }

    #[cfg(unix)]
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    #[cfg(unix)]
    fn started_as_dgrs_or_probe_runs_the_cli() {
        assert!(should_run_cli(OsStr::new("dgrs"), None));
        assert!(should_run_cli(
            OsStr::new("/home/user/.local/bin/dgrs"),
            Some(OsStr::new("version"))
        ));
        assert!(should_run_cli(
            OsStr::new("/opt/dogr/dogr-app"),
            Some(OsStr::new("probe"))
        ));
        assert!(!should_run_cli(OsStr::new("/opt/dogr/dogr-app"), None));
        assert!(!should_run_cli(
            OsStr::new("dogr-app"),
            Some(OsStr::new("--help"))
        ));
    }

    /// A path with the file name of the app's executable.
    #[cfg(unix)]
    fn program(under: &Path, folder: &str) -> PathBuf {
        let dir = under.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(PROGRAM_NAME);
        std::fs::write(&exe, b"x").unwrap();
        exe
    }

    #[test]
    fn the_state_follows_what_is_at_the_place() {
        let exe = Path::new("/Applications/Dogr.app/Contents/MacOS/dogr-app");
        let link = |target: &str, exists| Found::Link {
            target: PathBuf::from(target),
            exists,
        };
        assert_eq!(classify(&Found::Nothing, exe), LinkState::Missing);
        assert_eq!(classify(&Found::Other, exe), LinkState::Blocked);
        assert_eq!(
            classify(
                &link("/Applications/Dogr.app/Contents/MacOS/dogr-app", true),
                exe
            ),
            LinkState::Linked
        );
        // Another copy of Dogr, there or gone: may be pointed here.
        assert_eq!(
            classify(&link("/old/Dogr.app/Contents/MacOS/dogr-app", true), exe),
            LinkState::Other(PathBuf::from("/old/Dogr.app/Contents/MacOS/dogr-app"))
        );
        assert_eq!(
            classify(&link("/old/Dogr.app/Contents/MacOS/dogr-app", false), exe),
            LinkState::Dangling(PathBuf::from("/old/Dogr.app/Contents/MacOS/dogr-app"))
        );
        // A link to a program of the person's own (a `dgrs` built from the library) is theirs, and in the way.
        assert_eq!(
            classify(&link("/Users/a/src/target/release/dgrs", true), exe),
            LinkState::Blocked
        );
        assert_eq!(
            classify(&link("/Users/a/src/target/release/dgrs", false), exe),
            LinkState::Blocked
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_link_is_made_replaced_and_removed_but_a_file_is_never_touched() {
        let scratch = Scratch::new("person");
        let home = scratch.0.join("home");
        let exe = program(&scratch.0, "new/Dogr.app/Contents/MacOS");
        let old = program(&scratch.0, "old/Dogr.app/Contents/MacOS");
        let link = person_link(&home);
        // Nothing yet: the folder is made too (a fresh home has no `.local/bin`).
        assert_eq!(person_state(Some(&home), Some(&exe)), LinkState::Missing);
        install_person_link(&home, &exe).unwrap();
        assert_eq!(person_state(Some(&home), Some(&exe)), LinkState::Linked);
        assert_eq!(std::fs::read_link(&link).unwrap(), exe);
        // Pressing again changes nothing.
        install_person_link(&home, &exe).unwrap();
        // A link to another copy is pointed here; a link to a copy that is gone too.
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&old, &link).unwrap();
        assert_eq!(
            person_state(Some(&home), Some(&exe)),
            LinkState::Other(old.clone())
        );
        install_person_link(&home, &exe).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), exe);
        std::fs::remove_file(&link).unwrap();
        std::fs::remove_file(&old).unwrap();
        std::os::unix::fs::symlink(&old, &link).unwrap();
        assert_eq!(
            person_state(Some(&home), Some(&exe)),
            LinkState::Dangling(old)
        );
        install_person_link(&home, &exe).unwrap();
        // The link goes away on request, and asking twice is fine.
        remove_person_link(&home, &exe).unwrap();
        assert_eq!(person_state(Some(&home), Some(&exe)), LinkState::Missing);
        remove_person_link(&home, &exe).unwrap();
        // A file of the person's own is never replaced or removed.
        std::fs::write(&link, b"#!/bin/sh\n").unwrap();
        assert_eq!(person_state(Some(&home), Some(&exe)), LinkState::Blocked);
        assert!(matches!(
            install_person_link(&home, &exe),
            Err(LinkError::Blocked)
        ));
        assert!(matches!(
            remove_person_link(&home, &exe),
            Err(LinkError::Blocked)
        ));
        assert_eq!(std::fs::read(&link).unwrap(), b"#!/bin/sh\n");
        // No home folder, nothing to say.
        assert_eq!(person_state(None, Some(&exe)), LinkState::Unavailable);
    }

    #[test]
    #[cfg(unix)]
    fn the_terminal_folder_holds_a_link_to_this_program() {
        let scratch = Scratch::new("folder");
        let exe = program(&scratch.0, "one");
        let other = program(&scratch.0, "two");
        let config = scratch.0.join("config");
        let folder = prepare_terminal_folder(&config, &exe).unwrap();
        assert_eq!(folder, config.join("bin"));
        assert_eq!(std::fs::read_link(folder.join(LINK_NAME)).unwrap(), exe);
        // A second start of the same program leaves it; a start of another copy points it there.
        prepare_terminal_folder(&config, &exe).unwrap();
        prepare_terminal_folder(&config, &other).unwrap();
        assert_eq!(std::fs::read_link(folder.join(LINK_NAME)).unwrap(), other);
        // Deleting the terminal folder does not break the next terminal: it is made again.
        std::fs::remove_dir_all(&folder).unwrap();
        let path = OsString::from("/usr/bin:/bin");
        assert_eq!(
            path_for_local_terminals_in(Some(&config), Some(&other), Some(&path)),
            Some(format!("{}:/usr/bin:/bin", folder.display()))
        );
        assert_eq!(std::fs::read_link(folder.join(LINK_NAME)).unwrap(), other);
        assert_eq!(
            path_for_local_terminals_in(None, Some(&other), Some(&path)),
            None
        );
        // No leftover of the spare name beside it.
        let names: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, [OsString::from(LINK_NAME)]);
    }

    /// Makes a link named like the old tool (`dgr`) in `folder` that points at `target`.
    #[cfg(unix)]
    fn old_link(folder: &Path, target: &Path) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let link = folder.join(OLD_LINK_NAME);
        std::os::unix::fs::symlink(target, &link).unwrap();
        link
    }

    #[test]
    #[cfg(unix)]
    fn the_old_dgr_link_of_ours_is_taken_away_and_nothing_else() {
        let scratch = Scratch::new("old");
        let exe = program(&scratch.0, "new/Dogr.app/Contents/MacOS");
        let other = program(&scratch.0, "old/Dogr.app/Contents/MacOS");
        let folder = scratch.0.join("bin");

        // A link to this program, to another copy, and to a copy that is gone: all three are ours and go.
        let link = old_link(&folder, &exe);
        remove_old_link(&folder, &exe).unwrap();
        assert!(std::fs::symlink_metadata(&link).is_err());
        old_link(&folder, &other);
        remove_old_link(&folder, &exe).unwrap();
        assert!(std::fs::symlink_metadata(&link).is_err());
        let gone = scratch.0.join("gone/Dogr.app/Contents/MacOS/dogr-app");
        old_link(&folder, &gone);
        remove_old_link(&folder, &exe).unwrap();
        assert!(std::fs::symlink_metadata(&link).is_err());
        // Nothing there is fine too.
        remove_old_link(&folder, &exe).unwrap();

        // A `dgr` the person built (a link to some other program) and a plain file are left as they are.
        let own = scratch.0.join("src/target/release/dgr");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, b"x").unwrap();
        old_link(&folder, &own);
        remove_old_link(&folder, &exe).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), own);
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, b"#!/bin/sh\n").unwrap();
        remove_old_link(&folder, &exe).unwrap();
        assert_eq!(std::fs::read(&link).unwrap(), b"#!/bin/sh\n");
        std::fs::remove_file(&link).unwrap();

        // The terminal folder: starting a terminal makes the new link and takes the old one away.
        let config = scratch.0.join("config");
        let terminal_folder = config.join("bin");
        let stale = old_link(&terminal_folder, &other);
        prepare_terminal_folder(&config, &exe).unwrap();
        assert_eq!(
            std::fs::read_link(terminal_folder.join(LINK_NAME)).unwrap(),
            exe
        );
        assert!(std::fs::symlink_metadata(&stale).is_err());

        // The person's link: pressing the button, either way, takes the old one away too.
        let home = scratch.0.join("home");
        let bin = person_link(&home).parent().unwrap().to_path_buf();
        let stale = old_link(&bin, &other);
        install_person_link(&home, &exe).unwrap();
        assert!(std::fs::symlink_metadata(&stale).is_err());
        let stale = old_link(&bin, &other);
        remove_person_link(&home, &exe).unwrap();
        assert!(std::fs::symlink_metadata(&stale).is_err());
        assert_eq!(person_state(Some(&home), Some(&exe)), LinkState::Missing);
        // A blocked new name keeps the old link too: the person's own file there is a reason to change nothing.
        let stale = old_link(&bin, &other);
        std::fs::write(person_link(&home), b"#!/bin/sh\n").unwrap();
        assert!(matches!(
            install_person_link(&home, &exe),
            Err(LinkError::Blocked)
        ));
        assert!(std::fs::symlink_metadata(&stale).is_ok());
    }

    #[test]
    #[cfg(unix)]
    fn the_terminal_path_puts_the_folder_first_once() {
        let folder = Path::new("/c/bin");
        let path = OsString::from("/usr/bin:/c/bin:/bin");
        assert_eq!(
            terminal_path(folder, Some(&path)).as_deref(),
            Some("/c/bin:/usr/bin:/bin")
        );
        // Empty PATH or empty segments never leave a trailing or doubled colon (`.` in PATH).
        assert_eq!(
            terminal_path(folder, Some(OsStr::new(""))).as_deref(),
            Some("/c/bin")
        );
        assert_eq!(
            terminal_path(folder, Some(OsStr::new("/usr/bin::/bin"))).as_deref(),
            Some("/c/bin:/usr/bin:/bin")
        );
        // An app with no PATH gives the folder alone.
        assert_eq!(terminal_path(folder, None).as_deref(), Some("/c/bin"));
    }
}
