//! Checking that a folder exists on a machine (the page that changes a workspace's folder, see `docs/design.md`).
//!
//! The same way as the git facts: the core's `machine.exec` runs `test -d <folder>` on the machine that owns the folder,
//! so a folder of an SSH machine is checked there and never on this computer. Nothing is written or started in a
//! terminal.
//!
//! A person may also type `~` or `~/work` for a folder. The core does not expand it for a terminal's start folder, and
//! the home folder of a machine is that machine's own (an SSH machine has another one), so [`home_of`] asks the machine
//! and [`expand_home`] puts the answer in front.
// TEST:folder::tests (this file)

use crate::exec::{ExecResult, exec};
use crate::git::{CALL_LIMIT, askable};
use anyhow::{Result, bail};
use dogr_shell::ScopedMachineId;
use dogr_shell::herdr::Connection;

/// The program and arguments that tell whether a folder exists (`test -d`; run as given, no shell, so the folder can
/// never be taken for a command).
///
/// # Parameters
/// - `folder`: the folder, an [`askable`] one.
// TEST:folder::tests[the_check_is_one_test_with_the_folder_as_an_argument]
pub fn check_argv(folder: &str) -> Vec<String> {
    vec!["test".to_owned(), "-d".to_owned(), folder.to_owned()]
}

/// Reads how `test -d` ended.
///
/// # Parameters
/// - `result`: what the program did.
///
/// # Returns
/// `true` for exit code 0 (a folder), `false` for 1 (not a folder); an error when the time ran out, a signal ended it
/// or the code is another one (the machine could not tell).
// TEST:folder::tests[an_exit_code_of_one_says_it_is_not_a_folder, anything_else_is_an_error]
pub fn read_check(result: &ExecResult) -> Result<bool> {
    if result.timed_out {
        bail!("folder: the check ran out of time");
    }
    match result.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        other => bail!("folder: the check ended with {other:?}"),
    }
}

/// Whether a folder exists on a machine.
///
/// # Parameters
/// - `connection`: the connection to herdr-core.
/// - `machine`: the machine that owns the folder.
/// - `folder`: the folder, which must be [`askable`] (absolute, no line break).
///
/// # Returns
/// Whether it is a folder there, or an error when the call failed (the machine does not answer, the time ran out).
pub fn is_directory(
    connection: &Connection,
    machine: &ScopedMachineId,
    folder: &str,
) -> Result<bool> {
    if !askable(folder) {
        bail!("folder: the folder cannot be checked");
    }
    read_check(&exec(
        connection,
        machine,
        &check_argv(folder),
        None,
        CALL_LIMIT,
    )?)
}

/// The program and arguments that print a machine's home folder (`$HOME`, read by the machine's own `sh`; the text of
/// the script is fixed, nothing typed is ever put in it).
// TEST:folder::tests[the_home_is_read_from_the_machines_own_shell]
pub fn home_argv() -> Vec<String> {
    vec![
        "sh".to_owned(),
        "-c".to_owned(),
        "printf '%s' \"$HOME\"".to_owned(),
    ]
}

/// Reads what [`home_argv`] printed.
///
/// # Parameters
/// - `result`: what the program did.
///
/// # Returns
/// The home folder without a slash at its end (`/` stays), or an error when the program failed, ran out of time or
/// printed something that is not an absolute path on one line.
// TEST:folder::tests[the_home_is_read_from_the_machines_own_shell, a_home_that_is_not_a_plain_path_is_refused]
pub fn read_home(result: &ExecResult) -> Result<String> {
    if !result.success() {
        bail!("folder: the home folder could not be read");
    }
    let text = String::from_utf8_lossy(&result.stdout);
    let home = text.trim();
    if !askable(home) {
        bail!("folder: the machine's home is not a plain absolute path");
    }
    Ok(match home.trim_end_matches('/') {
        "" => "/".to_owned(),
        shorter => shorter.to_owned(),
    })
}

/// The home folder of a machine.
///
/// # Parameters
/// - `connection`: the connection to herdr-core.
/// - `machine`: the machine to ask.
///
/// # Returns
/// Its home folder, or an error when the machine did not answer.
pub fn home_of(connection: &Connection, machine: &ScopedMachineId) -> Result<String> {
    read_home(&exec(connection, machine, &home_argv(), None, CALL_LIMIT)?)
}

/// Whether a typed folder starts at the home folder: `~` alone, or `~/` and more. (`~name` is another user's home and
/// is not expanded.)
///
/// # Parameters
/// - `text`: the folder as typed.
// TEST:folder::tests[only_a_leading_tilde_alone_or_before_a_slash_is_home]
pub fn starts_at_home(text: &str) -> bool {
    let text = text.trim();
    text == "~" || text.starts_with("~/")
}

/// Puts a home folder in front of a typed `~` folder.
///
/// # Parameters
/// - `text`: the folder as typed.
/// - `home`: the machine's home folder (an absolute path).
///
/// # Returns
/// The expanded folder (`~` and `~/` give the home itself, `~/work/` gives `<home>/work/`); any other text unchanged.
// TEST:folder::tests[a_leading_tilde_becomes_the_home_folder]
pub fn expand_home(text: &str, home: &str) -> String {
    let text = text.trim();
    if !starts_at_home(text) {
        return text.to_owned();
    }
    let home = home.trim_end_matches('/');
    let rest = text[1..].trim_start_matches('/');
    if rest.is_empty() {
        if home.is_empty() {
            "/".to_owned()
        } else {
            home.to_owned()
        }
    } else {
        format!("{home}/{rest}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A result that ended with an exit code.
    fn ended(code: Option<i32>, timed_out: bool) -> ExecResult {
        ExecResult {
            code,
            timed_out,
            ..ExecResult::default()
        }
    }

    #[test]
    fn the_check_is_one_test_with_the_folder_as_an_argument() {
        // A folder with spaces or a leading dash-like name is one argument, never parsed by a shell.
        assert_eq!(
            check_argv("/a b/$(x)"),
            ["test", "-d", "/a b/$(x)"].map(str::to_owned)
        );
    }

    #[test]
    fn an_exit_code_of_one_says_it_is_not_a_folder() {
        assert!(read_check(&ended(Some(0), false)).unwrap());
        assert!(!read_check(&ended(Some(1), false)).unwrap());
    }

    #[test]
    fn the_home_is_read_from_the_machines_own_shell() {
        // One fixed script; the machine's `sh` expands `$HOME`.
        assert_eq!(home_argv()[..2], ["sh", "-c"].map(str::to_owned));
        assert!(home_argv()[2].contains("$HOME"));
        let said = |text: &str| ExecResult {
            code: Some(0),
            stdout: text.as_bytes().to_vec(),
            ..ExecResult::default()
        };
        assert_eq!(read_home(&said("/Users/ray")).unwrap(), "/Users/ray");
        // A slash at the end and a line end are dropped; the root stays the root.
        assert_eq!(read_home(&said("/home/a/\n")).unwrap(), "/home/a");
        assert_eq!(read_home(&said("/")).unwrap(), "/");
    }

    #[test]
    fn a_home_that_is_not_a_plain_path_is_refused() {
        let said = |code: Option<i32>, text: &str, timed_out: bool| ExecResult {
            code,
            stdout: text.as_bytes().to_vec(),
            timed_out,
            ..ExecResult::default()
        };
        // Empty (no HOME), relative, two lines, a failed program and a timeout.
        assert!(read_home(&said(Some(0), "", false)).is_err());
        assert!(read_home(&said(Some(0), "home", false)).is_err());
        assert!(read_home(&said(Some(0), "/a\n/b", false)).is_err());
        assert!(read_home(&said(Some(1), "/home/a", false)).is_err());
        assert!(read_home(&said(Some(0), "/home/a", true)).is_err());
    }

    #[test]
    fn only_a_leading_tilde_alone_or_before_a_slash_is_home() {
        assert!(starts_at_home("~"));
        assert!(starts_at_home("~/work"));
        assert!(starts_at_home("  ~/work  "));
        assert!(!starts_at_home("~ray/work"));
        assert!(!starts_at_home("/a/~/b"));
        assert!(!starts_at_home("work/~"));
        assert!(!starts_at_home(""));
    }

    #[test]
    fn a_leading_tilde_becomes_the_home_folder() {
        assert_eq!(expand_home("~", "/Users/ray"), "/Users/ray");
        assert_eq!(expand_home("~/", "/Users/ray"), "/Users/ray");
        assert_eq!(
            expand_home("~/work/app", "/Users/ray"),
            "/Users/ray/work/app"
        );
        assert_eq!(expand_home("~//work/", "/Users/ray/"), "/Users/ray/work/");
        assert_eq!(expand_home("~/x", "/"), "/x");
        // Anything that does not start at home is left as typed (spaces around it go).
        assert_eq!(expand_home(" /a/b ", "/h"), "/a/b");
        assert_eq!(expand_home("~ray/x", "/h"), "~ray/x");
    }

    #[test]
    fn anything_else_is_an_error() {
        assert!(read_check(&ended(Some(2), false)).is_err());
        assert!(read_check(&ended(None, false)).is_err());
        // A timeout is an error even when the (cut) program left a code of 0 or 1 behind.
        assert!(read_check(&ended(Some(0), true)).is_err());
        assert!(read_check(&ended(Some(1), true)).is_err());
    }
}
