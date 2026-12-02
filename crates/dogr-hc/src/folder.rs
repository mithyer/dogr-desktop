//! Checking that a folder exists on a machine (the page that changes a workspace's folder, see `docs/design.md`).
//!
//! The same way as the git facts: the core's `machine.exec` runs `test -d <folder>` on the machine that owns the folder,
//! so a folder of an SSH machine is checked there and never on this computer. Nothing is written or started in a
//! terminal.
// TEST:folder::tests (this file)

use crate::Core;
use crate::exec::{ExecResult, exec};
use crate::git::{CALL_LIMIT, askable};
use anyhow::{Result, bail};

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
/// - `core`: the connection to herdr-core.
/// - `machine`: the machine's name; empty for this computer.
/// - `folder`: the folder, which must be [`askable`] (absolute, no line break).
///
/// # Returns
/// Whether it is a folder there, or an error when the call failed (the machine does not answer, the time ran out).
pub fn is_directory(core: &Core, machine: &str, folder: &str) -> Result<bool> {
    if !askable(folder) {
        bail!("folder: the folder cannot be checked");
    }
    read_check(&exec(core, machine, &check_argv(folder), None, CALL_LIMIT)?)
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
    fn anything_else_is_an_error() {
        assert!(read_check(&ended(Some(2), false)).is_err());
        assert!(read_check(&ended(None, false)).is_err());
        // A timeout is an error even when the (cut) program left a code of 0 or 1 behind.
        assert!(read_check(&ended(Some(0), true)).is_err());
        assert!(read_check(&ended(Some(1), true)).is_err());
    }
}
