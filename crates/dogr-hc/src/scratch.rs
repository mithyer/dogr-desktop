//! An isolated herdr-core session for tests and test rigs: its own session name, its own `XDG_*` folders, `HOME`
//! and `ZDOTDIR` under `/tmp`, so the owner's `default` session and Herdr.app are never touched and shells never
//! read or write the real history (AGENTS.md "Safety when testing").
//!
//! The folder is under `/tmp` and not the system temp folder because a Unix socket path must stay short
//! (104 bytes on macOS).

use crate::Launch;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The start of every folder this module deletes; nothing outside it is ever removed.
const ROOT_PREFIX: &str = "/tmp/dogr-hc-test-";

/// A scratch session of its own: the folders and the environment that point `hc` at them.
/// Dropping it stops that session's core and deletes the folder, also when a test fails.
// TEST:live[a_typed_command_shows_its_output_on_the_screen] (crates/dogr-hc/tests/live.rs)
pub struct IsolatedSession {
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
        sweep_stale();
        Self::for_pid(std::process::id())
    }

    /// The session of process `pid`: creates its folders and environment (the same ones a stale sweep stops).
    ///
    /// # Parameters
    /// - `pid`: the process id the names are made from.
    fn for_pid(pid: u32) -> IsolatedSession {
        let root = PathBuf::from(format!("{ROOT_PREFIX}{pid}"));
        let session = format!("test-{pid}");
        for dir in ["home", "zdot", "state", "config", "data", "cache"] {
            std::fs::create_dir_all(root.join(dir)).expect("create the scratch folders");
        }
        std::fs::write(root.join("zdot/.zshrc"), "PROMPT='%% '\nSAVEHIST=0\n")
            .expect("write the scratch .zshrc");
        let path = |d: &str| OsString::from(root.join(d));
        let env = vec![
            ("HC_SESSION".into(), OsString::from(&session)),
            ("XDG_STATE_HOME".into(), path("state")),
            ("XDG_CONFIG_HOME".into(), path("config")),
            ("XDG_DATA_HOME".into(), path("data")),
            ("XDG_CACHE_HOME".into(), path("cache")),
            ("HOME".into(), path("home")),
            ("ZDOTDIR".into(), path("zdot")),
        ];
        IsolatedSession { root, session, env }
    }

    /// Runs `hc <args>` in the scratch environment.
    ///
    /// # Parameters
    /// - `args`: the arguments after `hc`.
    ///
    /// # Returns
    /// Whether `hc` ran and exited successfully.
    pub fn hc(&self, args: &[&str]) -> bool {
        Command::new(crate::core_bin::program())
            .args(args)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// How a client launches `hc connect` for this session.
    pub fn launch(&self) -> Launch {
        Launch {
            program: crate::core_bin::program(),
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
        if self.root.to_string_lossy().starts_with(ROOT_PREFIX) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

/// Stops and removes the scratch sessions of processes that no longer exist (a killed test or example cannot clean
/// up after itself). Only folders named `/tmp/dogr-hc-test-<pid>` whose pid is gone are touched.
#[cfg(unix)]
fn sweep_stale() {
    let Ok(entries) = std::fs::read_dir("/tmp") else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name
            .strip_prefix("dogr-hc-test-")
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
        let stale = IsolatedSession::for_pid(pid);
        // Dropping stops that session's core and removes its folder.
        drop(stale);
    }
}

/// Nothing to sweep where the scratch sessions are not supported yet.
#[cfg(not(unix))]
fn sweep_stale() {}
