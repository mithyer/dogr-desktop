//! How the window reaches herdr-core: it starts `hc connect` and opens a [`dogr_shell::herdr::Connection`] on it.
//!
//! The framing, the calls and the terminal streams are the library's work (`dogr-shell`); this module only says which
//! `hc` to run with which environment ([`Launch`]), how a child process is started on this OS ([`AppSpawner`]) and what
//! a failed start reads like on the install page.
//!
//! DOGR: [`Launch`] is the launch description of herdr-app's `src/hc.rs` (copied at 2d1464e, Apache-2.0, see NOTICE),
//! moved here when the connection code moved to the library.
// TEST:link::tests (this file), live_link (crates/dogr-hc/tests/link_live.rs)
use dogr_shell::herdr::{Connection, OpenOptions};
use dogr_shell::transport::{ChildTransport, CommandSpec, Spawner};
use dogr_shell::{ActionRequired, BackendKind, ConnectionId, Error, ErrorKind};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

/// The connection id of the window's one herdr-core connection. It is part of every machine key the window saves, so it
/// never changes: a new text here would make every saved key a stranger.
pub const CONNECTION: &str = "local-core";

/// The connection id of the window's herdr-core connection.
///
/// # Returns
/// A [`ConnectionId`] made of [`CONNECTION`].
pub fn connection_id() -> ConnectionId {
    ConnectionId::new(CONNECTION)
}

/// How to start `hc connect`: which `hc` to run and which environment to give it (tests give an isolated session).
#[derive(Clone, Debug)]
pub struct Launch {
    /// The `hc` program: a bare name is looked up on PATH.
    pub program: PathBuf,
    /// Variables set for the child on top of ours (for example `HC_SESSION` and the `XDG_*` folders of an isolated session).
    pub env: Vec<(OsString, OsString)>,
}

impl Default for Launch {
    fn default() -> Self {
        Launch {
            program: crate::core_bin::program(),
            env: Vec::new(),
        }
    }
}

impl Launch {
    /// The user's own core: `hc` from PATH with our environment unchanged.
    pub fn user_core() -> Self {
        Self::default()
    }

    /// The user's own core in a session of a given name: `hc` from PATH with `HC_SESSION` set to `name`, so the
    /// window reaches that session whatever `HC_SESSION` the app was started with. Folders (`XDG_*`) stay the
    /// person's own, so the session lives beside their `default` one and keeps its terminals after the window closes.
    ///
    /// # Parameters
    /// - `name`: the session name; the caller has cleaned it (letters, digits, `-`, `_`). `default` is the same core
    ///   as `hc` reaches without any name.
    // TEST:link::tests[a_named_session_sets_hc_session]
    pub fn session(name: &str) -> Self {
        Launch {
            program: crate::core_bin::program(),
            env: vec![("HC_SESSION".into(), name.into())],
        }
    }

    /// A dogr-backend in a session of a given name: `dgrn` as [`crate::dgrn_bin::program`] says, with `DGRN_SESSION` set
    /// to `name` (never `HC_SESSION`). Folders (`XDG_*`) stay the person's own, so the session lives beside their
    /// `default` one and keeps its terminals after the window closes.
    ///
    /// # Parameters
    /// - `name`: the session name; the caller has cleaned it (letters, digits, `-`, `_`).
    // TEST:link::tests[a_dogr_backend_session_sets_dgrn_session], dgrn_bin::tests[a_chosen_program_is_the_one_that_runs]
    pub fn dogr_backend_session(name: &str) -> Self {
        Launch {
            program: crate::dgrn_bin::program(),
            env: vec![("DGRN_SESSION".into(), name.into())],
        }
    }

    /// The program and arguments the library runs for this launch.
    ///
    /// # Returns
    /// `hc connect` with the environment of this launch added.
    // TEST:link::tests[the_library_runs_hc_connect_with_the_launch_environment]
    pub fn command_spec(&self) -> CommandSpec {
        CommandSpec {
            program: self.program.clone(),
            args: vec![OsString::from("connect")],
            env: self.env.clone(),
        }
    }

    /// The program and arguments that stop the background core daemon for this launch.
    ///
    /// # Returns
    /// `<program> server stop` with the environment of this launch added.
    // TEST:link::tests[stop_command_spec_runs_server_stop_with_launch_env]
    pub fn stop_command_spec(&self) -> CommandSpec {
        CommandSpec {
            program: self.program.clone(),
            args: vec![OsString::from("server"), OsString::from("stop")],
            env: self.env.clone(),
        }
    }
}

/// Stops the local core daemon described by `launch` by running `<program> server stop` with `launch.env`.
///
/// # Parameters
/// - `launch`: the program and environment (`HC_SESSION` or `DGRN_SESSION`) of the core to stop.
///
/// # Returns
/// `Ok(())` when the command exited successfully, or a short error description on failure.
pub fn stop_server(launch: &Launch) -> Result<(), String> {
    let spec = launch.stop_command_spec();
    let mut cmd = dogr_platform::spawn::command(&spec.program);
    cmd.args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    let output = cmd.output().map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if !stderr.is_empty() {
        return Err(stderr);
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !stdout.is_empty() {
        return Err(stdout);
    }
    Err(format!("exit status {}", output.status))
}

/// Starts child processes the way a window application has to on each OS (no console window, a search path that
/// holds the places `hc` is installed in), through `dogr_platform::spawn`.
#[derive(Clone, Copy, Debug, Default)]
pub struct AppSpawner;

impl Spawner for AppSpawner {
    fn command(&self, program: &Path) -> Command {
        dogr_platform::spawn::command(program)
    }
}

/// The text a failed start of `hc connect` gives when `hc` cannot be run at all (not installed, or not on `PATH`).
const NOT_INSTALLED: &str = "cannot run `hc connect`: is herdr-core installed?";

/// The same for a dogr-backend (`dgrn connect`).
const DGRN_NOT_INSTALLED: &str = "cannot run `dgrn connect`: is dogr-backend installed?";

/// Opens a connection to a core: starts `hc connect`, switches it to framed mode and reads its hello.
///
/// # Parameters
/// - `launch`: how to start `hc connect`.
///
/// # Returns
/// The ready connection (the caller checks the core's version with [`crate::compat::check`]), or the library's typed
/// error. A program that cannot be run keeps the kind `Transport` and the action `BackendMissing`, and says the way
/// the install page expects ([`NOT_INSTALLED`]).
///
/// # Errors
/// `Transport` for a core that did not start (the core's own words are in the message), `Timeout` when it did not
/// answer the hello in time.
// TEST:link::tests[a_program_that_cannot_run_says_so], live_link[the_window_connects_and_the_core_answers]
pub fn connect(launch: &Launch) -> Result<Connection, Error> {
    connect_with(launch, OpenOptions::default())
}

/// [`connect`] with the library's options (limits, a token that cancels the attempt).
///
/// # Parameters
/// - `launch`: how to start `hc connect`.
/// - `options`: the limits and the cancel token of the attempt.
pub fn connect_with(launch: &Launch, options: OpenOptions) -> Result<Connection, Error> {
    connect_as(launch, options, BackendKind::Herdr)
}

/// [`connect_with`] for any core of the herdr family: `kind` is the core the launch starts, and the connection
/// carries it in [`Connection::info`] (the hello does not say it, so the caller must).
///
/// # Parameters
/// - `launch`: how to start `<program> connect` (the program is `hc`, or `dgrn` for a dogr-backend).
/// - `options`: the limits and the cancel token of the attempt.
/// - `kind`: the core the launch leads to; it must speak the herdr protocol.
///
/// # Returns
/// The ready connection, or the library's typed error. A program that cannot be run keeps the kind `Transport` and
/// the action `BackendMissing`, and says which core is missing.
///
/// # Errors
/// As [`connect`]; `Unsupported` when `kind` does not speak the herdr protocol.
// TEST:link::tests[a_program_that_cannot_run_says_which_core_is_missing], dgrn_live[the_window_connects_to_a_dogr_backend]
pub fn connect_as(
    launch: &Launch,
    options: OpenOptions,
    kind: BackendKind,
) -> Result<Connection, Error> {
    let transport = ChildTransport::new(
        launch.command_spec(),
        Arc::new(AppSpawner),
        options.limits.diagnostic_bytes,
    );
    Connection::open_as(Box::new(transport), options, kind).map_err(|mut error| {
        // The library says "the backend is missing"; the person is told which core to install.
        if error.kind == ErrorKind::Transport
            && error.action == Some(ActionRequired::BackendMissing)
        {
            error.message = match kind {
                BackendKind::DogrBackend => DGRN_NOT_INSTALLED,
                _ => NOT_INSTALLED,
            }
            .to_owned();
        }
        error
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A named session is reached by setting `HC_SESSION` on the child, nothing else.
    #[test]
    fn a_named_session_sets_hc_session() {
        let launch = Launch::session("work");
        assert_eq!(launch.program, PathBuf::from("hc"));
        assert_eq!(launch.env.len(), 1);
        assert_eq!(launch.env[0].0, OsString::from("HC_SESSION"));
        assert_eq!(launch.env[0].1, OsString::from("work"));
        // The plain constructor adds nothing, so an inherited `HC_SESSION` still applies there.
        assert!(Launch::user_core().env.is_empty());
    }

    /// A dogr-backend session is reached by setting `DGRN_SESSION` (never `HC_SESSION`) and running `connect`.
    #[test]
    fn a_dogr_backend_session_sets_dgrn_session() {
        let launch = Launch::dogr_backend_session("work");
        assert_eq!(launch.env.len(), 1);
        assert_eq!(launch.env[0].0, OsString::from("DGRN_SESSION"));
        assert_eq!(launch.env[0].1, OsString::from("work"));
        assert_eq!(launch.command_spec().args, vec![OsString::from("connect")]);
    }

    #[test]
    fn the_library_runs_hc_connect_with_the_launch_environment() {
        let spec = Launch::session("work").command_spec();
        assert_eq!(spec.args, vec![OsString::from("connect")]);
        assert_eq!(
            spec.env,
            vec![(OsString::from("HC_SESSION"), OsString::from("work"))]
        );
    }

    #[test]
    fn stop_command_spec_runs_server_stop_with_launch_env() {
        let spec = Launch::session("work").stop_command_spec();
        assert_eq!(
            spec.args,
            vec![OsString::from("server"), OsString::from("stop")]
        );
        assert_eq!(
            spec.env,
            vec![(OsString::from("HC_SESSION"), OsString::from("work"))]
        );
        let dgrn = Launch::dogr_backend_session("default").stop_command_spec();
        assert_eq!(
            dgrn.args,
            vec![OsString::from("server"), OsString::from("stop")]
        );
        assert_eq!(
            dgrn.env,
            vec![(OsString::from("DGRN_SESSION"), OsString::from("default"))]
        );
    }

    #[test]
    fn a_program_that_cannot_run_says_so() {
        let launch = Launch {
            program: PathBuf::from("/nonexistent/dogr-test/hc"),
            env: Vec::new(),
        };
        let error = connect(&launch).err().expect("no program, no connection");
        assert_eq!(error.kind, ErrorKind::Transport);
        assert_eq!(error.action, Some(ActionRequired::BackendMissing));
        assert_eq!(error.message, NOT_INSTALLED);
        assert!(
            !error.message.contains("nonexistent"),
            "no path in the message"
        );
    }

    /// A dogr-backend that cannot be run says so in its own words (it is not herdr-core that is missing), and a core
    /// that does not speak the herdr protocol is refused before anything starts.
    #[test]
    fn a_program_that_cannot_run_says_which_core_is_missing() {
        let launch = Launch {
            program: PathBuf::from("/nonexistent/dogr-test/dgrn"),
            env: Vec::new(),
        };
        let error = connect_as(&launch, OpenOptions::default(), BackendKind::DogrBackend)
            .err()
            .expect("no program, no connection");
        assert_eq!(error.action, Some(ActionRequired::BackendMissing));
        assert_eq!(error.message, DGRN_NOT_INSTALLED);
        let refused = connect_as(&launch, OpenOptions::default(), BackendKind::Rex)
            .err()
            .expect("Rex has no `connect`");
        assert_eq!(refused.kind, ErrorKind::Unsupported);
    }
}
