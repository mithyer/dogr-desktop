//! An isolated core session for tests and test rigs: its own session name, its own `XDG_*` folders, `HOME` and
//! `ZDOTDIR` under `/tmp`, so the owner's `default` session and Herdr.app are never touched and shells never read or
//! write the real history (AGENTS.md "Safety when testing"). The core is herdr-core ([`IsolatedSession::new`]) or a
//! dogr-backend ([`IsolatedSession::new_dogr_backend`]); each has its own folder prefix, so one process can hold both.
//!
//! The folder is under `/tmp` and not the system temp folder because a Unix socket path must stay short
//! (104 bytes on macOS).

use crate::Launch;
use dogr_shell::BackendKind;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The start of every folder of a herdr-core session this module deletes; nothing outside it is ever removed.
const ROOT_PREFIX: &str = "/tmp/dogr-hc-test-";

/// The start of every folder of a dogr-backend session this module deletes.
const DGRN_ROOT_PREFIX: &str = "/tmp/dogr-dgrn-test-";

/// The variable that names the dogr-backend program a scratch session runs. There is no default on purpose: a
/// `dgrn` found on `PATH` could be the owner's own installation, and a test must never reach it.
pub const DGRN_PROGRAM_VARIABLE: &str = "DOGR_DGRN_BIN";

/// The folder inside a scratch session in which every command of the session runs (and so where a core it starts
/// keeps its working folder). It is under `/tmp`, never in a place macOS protects with a question.
// TEST:scratch::tests[the_commands_of_a_session_run_in_a_folder_of_its_own]
const WORK_FOLDER: &str = "work";

/// The names of the two environment variables with which a core family is told which session and which socket to use.
///
/// The library keeps the same names (`dogr_shell::herdr::endpoint::EndpointNames`), but that module is built on Unix
/// only (it holds the rules for finding a Unix socket), and this file is part of the Windows build too, so the names
/// are kept here as plain data. A Unix-only test compares them with the library's, so the two lists cannot drift apart.
// TEST:scratch::tests[the_variables_are_the_ones_of_the_library]
struct Variables {
    /// The variable that names the session (`HC_SESSION`, `DGRN_SESSION`).
    session: &'static str,
    /// The variable that names the socket and wins over every other rule of the core (`HC_SOCKET`, `DGRN_SOCKET`).
    socket: &'static str,
}

/// The variables of herdr-core.
const HERDR_VARIABLES: Variables = Variables {
    session: "HC_SESSION",
    socket: "HC_SOCKET",
};

/// The variables of dogr-backend.
const DGRN_VARIABLES: Variables = Variables {
    session: "DGRN_SESSION",
    socket: "DGRN_SOCKET",
};

/// The variables of the core family of a backend kind.
///
/// # Parameters
/// - `kind`: the core the session runs; every kind but dogr-backend uses the herdr-core names.
///
/// # Returns
/// The names for `kind`.
// TEST:scratch::tests[the_variables_are_the_ones_of_the_library]
fn variables(kind: BackendKind) -> &'static Variables {
    match kind {
        BackendKind::DogrBackend => &DGRN_VARIABLES,
        _ => &HERDR_VARIABLES,
    }
}

/// The folder prefix of the scratch sessions of a backend kind.
///
/// # Parameters
/// - `kind`: the core the session runs; only the herdr family has scratch sessions.
fn root_prefix(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::DogrBackend => DGRN_ROOT_PREFIX,
        _ => ROOT_PREFIX,
    }
}

/// The dogr-backend program of the scratch sessions.
///
/// # Returns
/// The absolute path in [`DGRN_PROGRAM_VARIABLE`] when it names a file, else `None`.
fn dgrn_program() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os(DGRN_PROGRAM_VARIABLE)?);
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// A scratch session of its own: the folders and the environment that point the core's program (`hc`, or `dgrn`) at
/// them. Dropping it stops that session's core and deletes the folder, also when a test fails.
// TEST:live[a_typed_command_shows_its_output_on_the_screen] (crates/dogr-hc/tests/live.rs),
// TEST:scratch::tests, dgrn_live[the_scratch_session_is_its_own_world]
pub struct IsolatedSession {
    /// The core this session runs: herdr-core or dogr-backend.
    pub kind: BackendKind,
    /// The scratch folder, `/tmp/dogr-hc-test-<pid>`.
    pub root: PathBuf,
    /// The session name, `test-<pid>`.
    pub session: String,
    /// The environment every `hc` of this session gets.
    pub env: Vec<(OsString, OsString)>,
}

impl IsolatedSession {
    /// Creates the folders, an empty `.zshrc` (no history is kept) and the environment. The core is not started yet.
    ///
    /// # Returns
    /// The scratch session.
    pub fn new() -> IsolatedSession {
        sweep_stale(BackendKind::Herdr);
        Self::for_pid(BackendKind::Herdr, std::process::id())
    }

    /// Like [`IsolatedSession::new`], for a dogr-backend: the program is the one [`DGRN_PROGRAM_VARIABLE`] names, the
    /// session is `DGRN_SESSION`, and the folder is `/tmp/dogr-dgrn-test-<pid>`.
    ///
    /// # Returns
    /// The scratch session. The core is not started yet.
    ///
    /// # Panics
    /// When [`DGRN_PROGRAM_VARIABLE`] is not set to the absolute path of a file: a scratch session must never fall back
    /// to a `dgrn` of the owner's.
    pub fn new_dogr_backend() -> IsolatedSession {
        assert!(
            dgrn_program().is_some(),
            "set {DGRN_PROGRAM_VARIABLE} to the absolute path of the dogr-backend program to run (there is no default)"
        );
        sweep_stale(BackendKind::DogrBackend);
        Self::for_pid(BackendKind::DogrBackend, std::process::id())
    }

    /// The session of process `pid`: creates its folders and environment (the same ones a stale sweep stops).
    ///
    /// # Parameters
    /// - `kind`: the core the session runs.
    /// - `pid`: the process id the names are made from.
    fn for_pid(kind: BackendKind, pid: u32) -> IsolatedSession {
        let root = PathBuf::from(format!("{}{pid}", root_prefix(kind)));
        let session = format!("test-{pid}");
        for dir in [
            "home",
            "zdot",
            "state",
            "config",
            "data",
            "cache",
            WORK_FOLDER,
        ] {
            std::fs::create_dir_all(root.join(dir)).expect("create the scratch folders");
        }
        std::fs::write(root.join("zdot/.zshrc"), "PROMPT='%% '\nSAVEHIST=0\n")
            .expect("write the scratch .zshrc");
        let path = |d: &str| OsString::from(root.join(d));
        // The session variable of the core family (`HC_SESSION` or `DGRN_SESSION`), never a literal of one of them.
        let names = variables(kind);
        let mut env: Vec<(OsString, OsString)> = vec![
            (names.session.into(), OsString::from(&session)),
            ("XDG_STATE_HOME".into(), path("state")),
            ("XDG_CONFIG_HOME".into(), path("config")),
            ("XDG_DATA_HOME".into(), path("data")),
            ("XDG_CACHE_HOME".into(), path("cache")),
            ("HOME".into(), path("home")),
            ("ZDOTDIR".into(), path("zdot")),
        ];
        if kind == BackendKind::DogrBackend {
            // The socket variable wins over every other rule of the core (an empty value counts as unset), so a
            // `DGRN_SOCKET` of the person's shell must not send a scratch session to the person's own backend.
            env.push((names.socket.into(), OsString::new()));
        }
        IsolatedSession {
            kind,
            root,
            session,
            env,
        }
    }

    /// The program of this session's core.
    ///
    /// # Returns
    /// `hc` as the window finds it, or the dogr-backend program of [`DGRN_PROGRAM_VARIABLE`] (a path that cannot run
    /// when it has gone, so a call fails and nothing else is started).
    fn program(&self) -> PathBuf {
        match self.kind {
            BackendKind::DogrBackend => {
                dgrn_program().unwrap_or_else(|| PathBuf::from("/nonexistent/dogr-backend"))
            }
            _ => crate::core_bin::program(),
        }
    }

    /// Runs `hc <args>` (or `dgrn <args>` for a dogr-backend session) in the scratch environment.
    ///
    /// # Parameters
    /// - `args`: the arguments after the program.
    ///
    /// # Returns
    /// Whether the program ran and exited successfully.
    pub fn hc(&self, args: &[&str]) -> bool {
        Command::new(self.program())
            .args(args)
            // The core keeps the folder it was started in, and answers a call that names no folder from it. On macOS
            // a core whose folder is inside `~/Documents`, `~/Desktop` or `~/Downloads` stops on the system's
            // "access files in your Documents folder" question the first time it looks at that folder, and every
            // call waits behind it (seen 2026-12-16: `terminal.run` got no reply). The scratch folder is never one.
            .current_dir(self.root.join(WORK_FOLDER))
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// How a client launches `hc connect` (or `dgrn connect`) for this session.
    pub fn launch(&self) -> Launch {
        Launch {
            program: self.program(),
            env: self.env.clone(),
        }
    }
}

impl Default for IsolatedSession {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for IsolatedSession {
    fn drop(&mut self) {
        // Stop only the scratch session; a path outside the prefix is never removed.
        self.hc(&["server", "stop"]);
        // A string prefix on purpose: `Path::starts_with` compares whole path components, so it would never match here.
        if self
            .root
            .to_string_lossy()
            .starts_with(root_prefix(self.kind))
        {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

/// Stops and removes the scratch sessions of processes that no longer exist (a killed test or example cannot clean
/// up after itself). Only folders named `<prefix of the kind><pid>` whose pid is gone are touched.
///
/// # Parameters
/// - `kind`: the core whose stale sessions are swept. A dogr-backend sweep does nothing while the program is unknown
///   (the folder would be deleted under a core that still runs).
#[cfg(unix)]
fn sweep_stale(kind: BackendKind) {
    if kind == BackendKind::DogrBackend && dgrn_program().is_none() {
        return;
    }
    let Ok(entries) = std::fs::read_dir("/tmp") else {
        return;
    };
    // The folder name without the leading `/tmp/`.
    let prefix = root_prefix(kind).trim_start_matches("/tmp/");
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name
            .strip_prefix(prefix)
            .and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        // `kill -0` only asks whether the process exists.
        let alive = Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if alive {
            continue;
        }
        let stale = IsolatedSession::for_pid(kind, pid);
        // Dropping stops that session's core and removes its folder.
        drop(stale);
    }
}

/// Nothing to sweep where the scratch sessions are not supported yet.
#[cfg(not(unix))]
fn sweep_stale(_kind: BackendKind) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A herdr-core session keeps its variable, its folder and its program as before.
    #[test]
    fn a_herdr_core_session_is_unchanged() {
        let session = IsolatedSession::for_pid(BackendKind::Herdr, 4_000_001);
        assert_eq!(session.session, "test-4000001");
        assert!(session.root.starts_with("/tmp/dogr-hc-test-4000001"));
        assert_eq!(session.env[0].0, OsString::from("HC_SESSION"));
        assert!(!session.env.iter().any(|(k, _)| k == "DGRN_SOCKET"));
        let _ = std::fs::remove_dir_all(&session.root);
        std::mem::forget(session);
    }

    /// The commands of a session run in a folder of the session, which exists, so a core started by one never holds a
    /// folder of the person's that macOS asks about (`~/Documents` and the like).
    #[test]
    fn the_commands_of_a_session_run_in_a_folder_of_its_own() {
        let session = IsolatedSession::for_pid(BackendKind::DogrBackend, 4_000_003);
        let work = session.root.join(WORK_FOLDER);
        assert!(work.is_dir(), "the folder is made with the session");
        assert!(work.starts_with("/tmp/"), "and it is under /tmp");
        let _ = std::fs::remove_dir_all(&session.root);
        std::mem::forget(session);
    }

    /// The names kept in this file are the ones the library keeps, so a rename there cannot leave a scratch session
    /// without its isolation. Unix only, because the library module is (see [`Variables`]).
    #[cfg(unix)]
    #[test]
    fn the_variables_are_the_ones_of_the_library() {
        use dogr_shell::herdr::endpoint::EndpointNames;
        for (kind, library) in [
            (BackendKind::Herdr, &EndpointNames::HERDR_CORE),
            (BackendKind::DogrBackend, &EndpointNames::DOGR_BACKEND),
        ] {
            let ours = variables(kind);
            assert_eq!(ours.session, library.session_variable);
            assert_eq!(ours.socket, library.socket_variable);
        }
    }

    /// A dogr-backend session has its own folder and variable, and an empty `DGRN_SOCKET` so that an inherited one
    /// cannot lead it to a real backend.
    #[test]
    fn a_dogr_backend_session_has_its_own_names_and_no_inherited_socket() {
        let session = IsolatedSession::for_pid(BackendKind::DogrBackend, 4_000_002);
        assert!(session.root.starts_with("/tmp/dogr-dgrn-test-4000002"));
        assert_eq!(session.env[0].0, OsString::from("DGRN_SESSION"));
        assert_eq!(session.env[0].1, OsString::from("test-4000002"));
        let socket = session
            .env
            .iter()
            .find(|(k, _)| k == "DGRN_SOCKET")
            .expect("DGRN_SOCKET is set");
        assert!(socket.1.is_empty(), "an empty value counts as unset");
        let _ = std::fs::remove_dir_all(&session.root);
        // The drop would run `server stop` of a program that is not there; nothing is left to stop.
        std::mem::forget(session);
    }
}
