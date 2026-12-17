//! Looking for the Rex server of this computer, for the "add a machine" page.
//!
//! The page asks once when "Rex" and "This computer" are chosen: is the `rex` program here, and if it is, where does
//! its server listen? The question is the library's own ([`dogr_shell::rex::local`]): it runs
//! `rex server status --json` with `REX_AUTOSTART=0`, so asking starts no server and writes nothing (library decision
//! D51). The answer is a plain [`RexProbe`] that the page says in its own words: fill the socket in, say that the
//! server is not running, or say that Rex is not installed.
//!
//! A look never starts a Rex server (D25). Dogr starts one in two places only (library decision D53): [`start_here`],
//! which the page's "Start the server" and "Install and start" buttons call after the person pressed them, and
//! [`revive`], which a connection to the Rex server of this computer calls when the server is not running (owner's
//! decision of 2026-12-14: when the app opens, when its window comes back to the front, and when the person retries).
//!
//! The library looks for the program in `PATH` and in `~/.local/bin`. This module adds the copy that Rex's macOS app
//! carries inside itself, because a person who installed only the app has no `rex` in `PATH`. That path is taken from
//! a third-party description of Rex.app and has not been checked against a real installation; when it is wrong the
//! page says "not installed" for an app-only install, and the person can still type the socket by hand.
// TEST:rex_probe::tests (this file)
use dogr_shell::{Error, ErrorKind};
use std::path::{Path, PathBuf};

/// The page that tells how to install Rex on every system it runs on (opened by the page's "Get Rex" button).
pub const INSTALL_URL: &str = "https://www.superlogical.com/rex/docs/installation";

/// Whether this system can ask a local Rex server at all (the library's socket code is Unix-only).
pub const SUPPORTED: bool = cfg!(unix);

/// How long the `rex` program may take to say where its server is.
#[cfg(unix)]
const ASK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// How long `rex server start` and the question after it may take together (a first start of a new program can be
/// slower than a look).
#[cfg(unix)]
const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Where Rex's macOS app keeps its own copy of the command-line program, below an `Applications` folder.
const APP_PROGRAM: &str = "Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex";

/// What the look for the local Rex server found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RexProbe {
    /// The question is still being asked.
    Checking,
    /// A server answered; this is the path of its Unix socket.
    Found(String),
    /// The `rex` program is here, but no server is running.
    NotRunning,
    /// No `rex` program was found on this computer.
    NotInstalled,
    /// The program is here but the question failed (it timed out, could not be run or gave an answer that is not a
    /// status), or the server listens somewhere that is not a Unix socket.
    Failed,
}

/// The places inside Rex's macOS app where its command-line program may be.
///
/// # Parameters
/// - `home`: the person's home folder, whose own `Applications` folder is searched after the system's.
///
/// # Returns
/// The candidate paths, in the order they are tried.
// TEST:rex_probe::tests[the_app_program_is_looked_for_in_both_applications_folders]
pub fn app_programs(home: Option<&Path>) -> Vec<PathBuf> {
    std::iter::once(PathBuf::from("/Applications"))
        .chain(home.map(|home| home.join("Applications")))
        .map(|folder| folder.join(APP_PROGRAM))
        .collect()
}

/// Turns the answer of the question into what the page says.
///
/// # Parameters
/// - `program`: the `rex` program, or `None` when there is none on this computer.
/// - `ask`: asks that program where its server listens (the library's `local_socket`; a closure so a test needs no
///   program).
///
/// # Returns
/// [`RexProbe::NotInstalled`] without a program; otherwise [`RexProbe::Found`] with the socket,
/// [`RexProbe::NotRunning`] when the library says no server answers, and [`RexProbe::Failed`] for any other failure.
// TEST:rex_probe::tests[no_program_is_not_installed, an_answer_is_a_socket, no_server_is_not_running, any_other_failure_is_failed]
pub fn answer(
    program: Option<&Path>,
    ask: impl FnOnce(&Path) -> Result<PathBuf, Error>,
) -> RexProbe {
    let Some(program) = program else {
        return RexProbe::NotInstalled;
    };
    match ask(program) {
        Ok(socket) => RexProbe::Found(socket.to_string_lossy().into_owned()),
        // `NotFound` is the library's word for "`rex server status` says no server is running".
        Err(error) if error.kind == ErrorKind::NotFound => RexProbe::NotRunning,
        Err(_) => RexProbe::Failed,
    }
}

/// Finds the `rex` program: the library's search first (`PATH`, then `~/.local/bin`), then the copy inside Rex's
/// macOS app.
///
/// # Parameters
/// - `path_var`: the value of `PATH`, or `None` when it is not set.
/// - `home`: the person's home folder.
/// - `apps`: the candidates inside the app ([`app_programs`]; a parameter so a test needs no real app).
///
/// # Returns
/// The first regular, executable file found, or `None`.
// TEST:rex_probe::tests[a_program_in_path_wins_over_the_app_copy, the_app_copy_is_found_when_path_has_none]
#[cfg(unix)]
pub fn find_program(
    path_var: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
    apps: &[PathBuf],
) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    dogr_shell::rex::local::find_program(path_var, home).or_else(|| {
        apps.iter()
            .find(|candidate| {
                std::fs::metadata(candidate)
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })
            .cloned()
    })
}

/// Finds the `rex` program of this computer with this process's own `HOME` and `PATH`.
///
/// # Returns
/// The program, or `None` when there is none.
#[cfg(unix)]
pub fn locate_program() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from);
    let path = std::env::var_os("PATH");
    let apps = app_programs(home.as_deref());
    find_program(path.as_deref(), home.as_deref(), &apps)
}

/// This system has no local Rex (see [`SUPPORTED`]); the settings page never asks.
///
/// # Returns
/// Always `None`.
#[cfg(not(unix))]
pub fn locate_program() -> Option<PathBuf> {
    None
}

/// Looks for the Rex server of this computer. Runs the `rex` program, so it blocks: call it off the window's thread.
///
/// # Returns
/// What was found; never [`RexProbe::Checking`].
// TEST:rex_probe::tests (the parts: `answer` and `find_program`; the question itself is tested in the library, `rex_local`)
#[cfg(unix)]
pub fn probe_here() -> RexProbe {
    answer(locate_program().as_deref(), |program| {
        dogr_shell::rex::local::local_socket(program, ASK_TIMEOUT, None)
    })
}

/// The system cannot ask a local Rex server (see [`SUPPORTED`]); the page never calls this.
///
/// # Returns
/// Always [`RexProbe::Failed`].
#[cfg(not(unix))]
pub fn probe_here() -> RexProbe {
    RexProbe::Failed
}

/// Starts the Rex server of this computer, because the person asked for it, and says where it listens. Runs the `rex`
/// program, so it blocks: call it off the window's thread. This is the only place where Dogr starts a Rex server
/// (library decision D53); a look ([`probe_here`]) never does.
///
/// # Returns
/// [`RexProbe::Found`] with the socket when the server runs; [`RexProbe::NotInstalled`] without a program;
/// [`RexProbe::NotRunning`] when the start ended but no server answers; [`RexProbe::Failed`] for any other failure
/// (the start failed or timed out).
// TEST:rex_probe::tests (the parts: `answer`; the start itself is tested in the library, `rex_local`)
#[cfg(unix)]
pub fn start_here() -> RexProbe {
    answer(locate_program().as_deref(), |program| {
        dogr_shell::rex::local::start_server(program, START_TIMEOUT, None)
    })
}

/// The system cannot start a local Rex server (see [`SUPPORTED`]); the page never calls this.
///
/// # Returns
/// Always [`RexProbe::Failed`].
#[cfg(not(unix))]
pub fn start_here() -> RexProbe {
    RexProbe::Failed
}

/// Starts a Rex server when, and only when, the look says that none is running.
///
/// # Parameters
/// - `program`: the `rex` program, or `None` when there is none on this computer.
/// - `ask`: asks that program where its server listens (the library's `local_socket`; a closure so a test needs no
///   program).
/// - `start`: starts the server (the library's `start_server`; a closure for the same reason).
///
/// # Returns
/// `true` only when a server was missing and the start succeeded, so that opening the connection again is worth a try.
/// `false` when there is no program, when a server already answers (whatever went wrong with the connection is not
/// cured by a start), when the look failed for another reason, and when the start failed.
// TEST:rex_probe::tests[a_missing_server_is_started, a_running_server_is_left_alone, no_program_starts_nothing, a_failed_look_starts_nothing, a_failed_start_is_not_a_revival]
pub fn revive(
    program: Option<&Path>,
    ask: impl FnOnce(&Path) -> Result<PathBuf, Error>,
    start: impl FnOnce(&Path) -> Result<PathBuf, Error>,
) -> bool {
    let Some(program) = program else {
        return false;
    };
    match ask(program) {
        // `NotFound` is the library's word for "`rex server status` says no server is running".
        Err(error) if error.kind == ErrorKind::NotFound => start(program).is_ok(),
        _ => false,
    }
}

/// Starts the Rex server of this computer when it is not running (see [`revive`]). Runs the `rex` program, so it
/// blocks: call it off the window's thread. The look comes first and starts nothing, and `rex server start` leaves a
/// running server as it is, so a call that finds a server is harmless.
///
/// # Returns
/// `true` when a server was missing and is running now.
// TEST:rex_probe::tests (the parts: `revive`; the look and the start are tested in the library, `rex_local`)
#[cfg(unix)]
pub fn revive_here() -> bool {
    revive(
        locate_program().as_deref(),
        |program| dogr_shell::rex::local::local_socket(program, ASK_TIMEOUT, None),
        |program| dogr_shell::rex::local::start_server(program, START_TIMEOUT, None),
    )
}

/// The system cannot start a local Rex server (see [`SUPPORTED`]).
///
/// # Returns
/// Always `false`.
#[cfg(not(unix))]
pub fn revive_here() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::{RexProbe, answer, app_programs, revive};
    use dogr_shell::{Error, ErrorKind};
    use std::path::{Path, PathBuf};

    /// A socket path for the closures of the `revive` tests.
    fn socket() -> PathBuf {
        PathBuf::from("/Users/x/Library/Application Support/rex/server.sock")
    }

    /// A missing server is started, with the same program the look used.
    // TEST:rex_probe::tests[a_missing_server_is_started]
    #[test]
    fn a_missing_server_is_started() {
        let revived = revive(
            Some(Path::new("/bin/rex")),
            |_| Err(Error::new(ErrorKind::NotFound, "no Rex server is running")),
            |program| {
                assert_eq!(program, Path::new("/bin/rex"));
                Ok(socket())
            },
        );
        assert!(revived);
    }

    /// A server that answers is never started again: the connection failed for another reason.
    // TEST:rex_probe::tests[a_running_server_is_left_alone]
    #[test]
    fn a_running_server_is_left_alone() {
        let revived = revive(
            Some(Path::new("/bin/rex")),
            |_| Ok(socket()),
            |_| panic!("started a server that was running"),
        );
        assert!(!revived);
    }

    /// Without a program nothing is asked and nothing is started.
    // TEST:rex_probe::tests[no_program_starts_nothing]
    #[test]
    fn no_program_starts_nothing() {
        let revived = revive(
            None,
            |_| panic!("asked without a program"),
            |_| panic!("started without a program"),
        );
        assert!(!revived);
    }

    /// A look that failed for any reason but "not running" starts nothing: the state of the server is not known.
    // TEST:rex_probe::tests[a_failed_look_starts_nothing]
    #[test]
    fn a_failed_look_starts_nothing() {
        for kind in [
            ErrorKind::Timeout,
            ErrorKind::Transport,
            ErrorKind::Protocol,
            ErrorKind::Unsupported,
            ErrorKind::Cancelled,
        ] {
            let revived = revive(
                Some(Path::new("/bin/rex")),
                |_| Err(Error::new(kind, "x")),
                |_| panic!("started after a look that failed: {kind:?}"),
            );
            assert!(!revived, "{kind:?}");
        }
    }

    /// A start that fails is no revival, so the caller keeps the first error of the connection.
    // TEST:rex_probe::tests[a_failed_start_is_not_a_revival]
    #[test]
    fn a_failed_start_is_not_a_revival() {
        let revived = revive(
            Some(Path::new("/bin/rex")),
            |_| Err(Error::new(ErrorKind::NotFound, "no Rex server is running")),
            |_| Err(Error::new(ErrorKind::Transport, "start failed")),
        );
        assert!(!revived);
    }

    #[test]
    fn no_program_is_not_installed() {
        // Nothing may be asked when there is no program to ask.
        let probe = answer(None, |_| panic!("asked without a program"));
        assert_eq!(probe, RexProbe::NotInstalled);
    }

    #[test]
    fn an_answer_is_a_socket() {
        let socket = PathBuf::from("/Users/x/Library/Application Support/rex/server.sock");
        let probe = answer(Some(Path::new("/bin/rex")), |program| {
            assert_eq!(program, Path::new("/bin/rex"));
            Ok(socket.clone())
        });
        // A space in the path stays as it is.
        assert_eq!(
            probe,
            RexProbe::Found(socket.to_string_lossy().into_owned())
        );
    }

    #[test]
    fn no_server_is_not_running() {
        let probe = answer(Some(Path::new("/bin/rex")), |_| {
            Err(Error::new(ErrorKind::NotFound, "no Rex server is running"))
        });
        assert_eq!(probe, RexProbe::NotRunning);
    }

    #[test]
    fn any_other_failure_is_failed() {
        for kind in [
            ErrorKind::Timeout,
            ErrorKind::Transport,
            ErrorKind::Protocol,
            ErrorKind::Unsupported,
            ErrorKind::Cancelled,
        ] {
            let probe = answer(Some(Path::new("/bin/rex")), |_| Err(Error::new(kind, "x")));
            assert_eq!(probe, RexProbe::Failed, "{kind:?}");
        }
    }

    #[test]
    fn the_app_program_is_looked_for_in_both_applications_folders() {
        let list = app_programs(Some(Path::new("/Users/x")));
        assert_eq!(list.len(), 2);
        assert!(list[0].starts_with("/Applications/Rex.app"));
        assert!(list[1].starts_with("/Users/x/Applications/Rex.app"));
        assert!(list.iter().all(|path| path.ends_with("MacOS/rex")));
        // With no home folder only the system's folder remains.
        assert_eq!(app_programs(None).len(), 1);
    }

    #[cfg(unix)]
    mod unix {
        use super::super::find_program;
        use std::os::unix::fs::PermissionsExt;
        use std::path::{Path, PathBuf};

        /// A scratch folder that is removed when dropped.
        struct Scratch(PathBuf);

        impl Scratch {
            /// Makes a new folder named after the test.
            fn new(name: &str) -> Scratch {
                let path = std::env::temp_dir()
                    .join(format!("dogr-rex-probe-{name}-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&path);
                std::fs::create_dir_all(&path).unwrap();
                Scratch(path)
            }

            /// Writes a file of the given mode and returns its path.
            fn file(&self, name: &str, mode: u32) -> PathBuf {
                let path = self.0.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, "#!/bin/sh\n").unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
                path
            }
        }

        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn a_program_in_path_wins_over_the_app_copy() {
            let scratch = Scratch::new("path");
            let in_path = scratch.file("bin/rex", 0o755);
            let in_app = scratch.file("app/rex", 0o755);
            let found = find_program(
                Some(scratch.0.join("bin").as_os_str()),
                Some(Path::new("/nonexistent-home")),
                &[in_app],
            );
            assert_eq!(found, Some(in_path));
        }

        #[test]
        fn the_app_copy_is_found_when_path_has_none() {
            let scratch = Scratch::new("app");
            let missing = scratch.0.join("nowhere/rex");
            // A file that cannot run is not a program.
            let plain = scratch.file("plain/rex", 0o644);
            let in_app = scratch.file("app/rex", 0o755);
            let found = find_program(
                Some(scratch.0.join("empty").as_os_str()),
                Some(Path::new("/nonexistent-home")),
                &[missing, plain, in_app.clone()],
            );
            assert_eq!(found, Some(in_app));
            // Nothing anywhere: nothing found.
            assert_eq!(
                find_program(None, Some(Path::new("/nonexistent-home")), &[]),
                None
            );
        }
    }
}
