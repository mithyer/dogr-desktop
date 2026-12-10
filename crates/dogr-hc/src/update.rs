//! Keeping herdr-core at the version this app was made for: which version is recommended, whether a core is older than
//! that, and the `hc update` call that brings it up (terminals keep running, the core restarts).
//!
//! Two versions are kept apart on purpose. [`crate::compat::core_min`] is the oldest core the app can talk to at all (the
//! check of the first message); [`core_recommended`] is the one the library was tested against (its table
//! `dogr_shell::tested::TESTED`, the one source of that number), and the one the window updates an older core to by
//! itself when it starts. Versions are compared by the library's `tested::relation`, the only parser of version text. Everything that needs no `hc` process is plain data and is
//! unit tested here; [`update_core`] is the one function that runs `hc`.
// TEST:update::tests (this file)

use crate::Launch;
use dogr_shell::BackendKind;
use dogr_shell::tested::{Relation, relation, tested_for};
use serde_json::Value;
use std::io::Read;
use std::process::Stdio;
use std::time::{Duration, Instant};

/// How long `hc update` may take (it downloads a release) before it is given up on.
pub const UPDATE_TIMEOUT: Duration = Duration::from_secs(120);

/// The herdr-core version the app is built and tested against: the one the library was tested with
/// (`dogr_shell::tested::TESTED`), so there is no second number to forget when a new core is checked.
///
/// # Returns
/// The version text, for example `0.1.23`; `0.0.0` (which nothing is older than) if the library lists no herdr-core.
// TEST:update::tests[the_recommended_version_is_not_older_than_the_minimum]
pub fn core_recommended() -> &'static str {
    tested_for(BackendKind::Herdr).map_or("0.0.0", |tested| tested.version)
}

/// Whether a version is older than another, for the decisions that act on it (update a core, refuse a core).
///
/// The library's `relation` says `Unknown` for a text with no number; here such a `have` counts as the oldest version, as
/// the app always read it (a core that cannot say what it is gets the update). A `need` with no number is never ahead of
/// anything. A reminder that only informs must not use this: it reads `relation` itself and stays silent on `Unknown`.
///
/// # Parameters
/// - `have`: the version that runs.
/// - `need`: the version wanted.
// TEST:update::tests[versions_compare_by_their_three_numbers]
pub fn is_older(have: &str, need: &str) -> bool {
    let reads = |text: &str| relation(text, "0") != Relation::Unknown;
    match relation(have, need) {
        Relation::Older => true,
        Relation::Unknown => !reads(have) && reads(need),
        _ => false,
    }
}

/// What `hc update` answered when it succeeded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// A newer core was installed and the core restarted; the text is the version that runs now.
    Updated(String),
    /// Nothing changed: the installed `hc` was already at least that version.
    Unchanged(String),
}

/// Reads what `hc update --json` printed.
///
/// # Parameters
/// - `success`: whether the process ended with a success status.
/// - `stdout`: what it printed on standard output (`{"now":"hc 0.1.22","release":"0.1.22","updated":false}`).
/// - `stderr`: what it printed on standard error (`{"error":{"message":..,"hint":..}}` when it failed).
///
/// # Returns
/// What changed, or the text of the failure (the core's own message, with its hint when it gave one).
// TEST:update::tests[the_answer_of_hc_update_is_read]
pub fn parse_reply(success: bool, stdout: &str, stderr: &str) -> Result<Reply, String> {
    if success {
        let reply: Value = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
        let now = reply
            .get("now")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_start_matches("hc ")
            .to_owned();
        return Ok(
            if reply.get("updated").and_then(Value::as_bool) == Some(true) {
                Reply::Updated(now)
            } else {
                Reply::Unchanged(now)
            },
        );
    }
    let error: Value = serde_json::from_str(stderr.trim()).unwrap_or(Value::Null);
    let message = error.pointer("/error/message").and_then(Value::as_str);
    let hint = error
        .pointer("/error/hint")
        .and_then(Value::as_str)
        .filter(|h| !h.is_empty());
    Err(match (message, hint) {
        (Some(m), Some(h)) => format!("{m} ({h})"),
        (Some(m), None) => m.to_owned(),
        _ => {
            let raw = stderr.trim();
            if raw.is_empty() {
                "hc update failed".to_owned()
            } else {
                raw.to_owned()
            }
        }
    })
}

/// Runs `hc update --version <at_least> --json`: installs a release that is at least that version when the installed
/// `hc` is older, restarts the core of the session `launch` names (its terminals keep running), and does nothing when
/// the installed `hc` is already that version or newer.
///
/// # Parameters
/// - `launch`: which `hc` to run and with which environment (the session whose core is restarted).
/// - `at_least`: the version wanted.
///
/// # Returns
/// What changed, or why it failed (`hc` is not installed, no network, the program belongs to a package manager, or it
/// took longer than [`UPDATE_TIMEOUT`]).
// TEST:update::tests[a_stub_hc_answers_the_update_call]
pub fn update_core(launch: &Launch, at_least: &str) -> Result<Reply, String> {
    let mut command = dogr_platform::spawn::command(&launch.program);
    command.envs(launch.env.iter().map(|(k, v)| (k, v)));
    let mut child = command
        .args(["update", "--json", "--version", at_least])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run hc update: {e}"))?;
    // The answers are short, so reading them after the process has ended cannot block it on a full pipe.
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > UPDATE_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("hc update took too long".to_owned());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("cannot wait for hc update: {e}")),
        }
    };
    let (mut stdout, mut stderr) = (String::new(), String::new());
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut stderr);
    }
    parse_reply(status.success(), &stdout, &stderr)
}

#[cfg(test)]
mod tests {
    use super::{Reply, core_recommended, is_older, parse_reply};

    #[test]
    fn the_recommended_version_is_not_older_than_the_minimum() {
        assert!(!is_older(core_recommended(), crate::compat::core_min()));
        assert!(core_recommended().split('.').count() == 3);
        // The one source is the library's table: it names a herdr-core, and the number is one the library can read.
        assert_ne!(core_recommended(), "0.0.0");
    }

    #[test]
    fn versions_compare_by_their_three_numbers() {
        assert!(is_older("0.1.13", "0.1.22"));
        assert!(!is_older("0.1.22", "0.1.22"));
        assert!(!is_older("0.1.22", "0.1.13"));
        // Numbers, not text: 0.1.9 is older than 0.1.10; a leading `hc ` and a suffix are read through.
        assert!(is_older("0.1.9", "0.1.10"));
        assert!(!is_older("hc 0.2.0", "0.1.22"));
        assert!(is_older("0.1.21-rc1", "0.1.22"));
        // An unreadable version counts as 0.0.0: older than anything.
        assert!(is_older("", "0.1.22"));
    }

    #[test]
    fn the_answer_of_hc_update_is_read() {
        assert_eq!(
            parse_reply(
                true,
                r#"{"now":"hc 0.1.22","release":"0.1.22","updated":false}"#,
                ""
            ),
            Ok(Reply::Unchanged("0.1.22".into()))
        );
        assert_eq!(
            parse_reply(
                true,
                r#"{"now":"hc 0.1.23","release":"0.1.23","updated":true}"#,
                ""
            ),
            Ok(Reply::Updated("0.1.23".into()))
        );
        // A failure keeps the core's message and its hint.
        assert_eq!(
            parse_reply(
                false,
                "",
                r#"{"error":{"hint":"check your connection","kind":"unavailable","message":"cannot download"}}"#
            ),
            Err("cannot download (check your connection)".into())
        );
        assert_eq!(
            parse_reply(false, "", r#"{"error":{"message":"belongs to Homebrew"}}"#),
            Err("belongs to Homebrew".into())
        );
        // Not JSON: what was printed, or a plain sentence when nothing was.
        assert_eq!(parse_reply(false, "", " boom "), Err("boom".into()));
        assert_eq!(parse_reply(false, "", ""), Err("hc update failed".into()));
    }

    /// A stand-in for `hc` that prints a fixed answer, so the call is tested without the network or a real core.
    #[cfg(unix)]
    #[test]
    fn a_stub_hc_answers_the_update_call() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("dogr-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stub = dir.join("hc");
        std::fs::write(
            &stub,
            "#!/bin/sh\necho \"$@\" > \"$0.args\"\necho '{\"now\":\"hc 0.1.30\",\"release\":\"0.1.30\",\"updated\":true}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let launch = crate::Launch {
            program: stub.clone(),
            env: Vec::new(),
        };
        assert_eq!(
            super::update_core(&launch, "0.1.30"),
            Ok(Reply::Updated("0.1.30".into()))
        );
        // The call asks for "at least" the version and for JSON, so an up to date `hc` changes nothing.
        let args = std::fs::read_to_string(dir.join("hc.args")).unwrap();
        assert_eq!(args.trim(), "update --json --version 0.1.30");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
