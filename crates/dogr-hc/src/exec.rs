//! Running one program on a machine without a terminal (`machine.exec`, the same as `hc exec --on <machine>`).
//!
//! Nothing shows in the owner's terminals: the core starts the program, collects what it wrote and ends everything it
//! started when it is done or when the time is up. Used for facts that are read from a machine (the git branch of a
//! folder), never for typing into a terminal.
//!
//! The call itself is the library's ([`Terminals::exec`], the one `exec` command every backend answers or refuses with
//! `Unsupported`); this module gives the modules above it (git, agents, folder, worktree) one short function and one name
//! for the answer. Whether a machine can be asked at all is [`can_exec`], read from the backend, never from its name.
// TEST:exec::tests[a_job_keeps_the_program_the_folder_and_the_limit]; the answer is covered by the library
// (`commands_herdr[a_program_is_run_on_a_machine]`, `commands_rex[...]` for the refusal) and `can_exec` by the live check
// crates/dogr-hc/tests/live.rs[git_facts_come_from_the_machine_that_owns_the_folders]
use anyhow::Result;
use dogr_shell::commands::{CommandName, ExecJob, ExecOutcome, Terminals};
use dogr_shell::{CallOptions, ScopedMachineId};
use std::time::Duration;

/// What a program wrote and how it ended: the library's outcome (`code`, `stdout`, `stderr`, `timed_out`, ...). The two
/// streams are text (a byte that is not UTF-8 is the replacement character), which is all the facts here read.
pub type ExecResult = ExecOutcome;

/// Whether a backend can run a program on its machines without a terminal.
///
/// A card, a menu or a page that needs git facts, the installed agents, a work tree or a folder check asks this once per
/// connection and shows nothing (instead of an error) when it is `false`.
///
/// # Parameters
/// - `terminals`: the connection's handle.
///
/// # Returns
/// `true` when the backend answers the `exec` command.
pub fn can_exec(terminals: &dyn Terminals) -> bool {
    terminals.supports(CommandName::Exec)
}

/// The job that runs one program: the program and its arguments as given, never joined into a shell line.
///
/// # Parameters
/// - `argv`: the program and its arguments.
/// - `cwd`: the working directory, if it must not be the default.
/// - `timeout`: how long the program may run before the backend ends it.
// TEST:exec::tests[a_job_keeps_the_program_the_folder_and_the_limit]
fn job_of(argv: &[String], cwd: Option<&str>, timeout: Duration) -> ExecJob {
    ExecJob {
        argv: argv.to_vec(),
        cwd: cwd.map(str::to_owned),
        // A limit longer than u64 milliseconds is not a limit anyone sets; the clamp keeps the conversion total.
        timeout_ms: Some(u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX)),
        ..ExecJob::default()
    }
}

/// Runs one program on a machine without a terminal and waits for it.
///
/// A program that exits with a nonzero code or runs out of time is a result, not an error; an error means the call
/// itself failed (the machine is unknown or unreachable, the program could not be started, the backend is gone, or it
/// has no `exec`). The library sends the call as one that changes something, so a lost reply is `OutcomeUnknown` and the
/// program is never run twice.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine to run it on (the connection's own host runs it locally).
/// - `argv`: the program and its arguments, run as given (no shell: an argument can never be taken for a command).
/// - `cwd`: the working directory, if it must not be the default.
/// - `timeout`: how long the program may run before the backend ends it.
///
/// # Returns
/// What the program wrote and how it ended.
pub fn exec(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    argv: &[String],
    cwd: Option<&str>,
    timeout: Duration,
) -> Result<ExecResult> {
    // The call waits for the program's own limit plus a few seconds (the library adds it), so a program that runs to its
    // limit still reports.
    Ok(terminals.exec(
        Some(machine.machine.as_str()),
        &job_of(argv, cwd, timeout),
        CallOptions::default(),
    )?)
}

/// Runs one program on a machine without a terminal, with bytes on its standard input, and waits for it.
///
/// The same as [`exec`] otherwise: a nonzero exit or a time-out is a result, an error means the call itself failed.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine to run it on.
/// - `argv`: the program and its arguments, run as given.
/// - `input`: what the program reads (at most 8 MiB, the backend's limit); empty gives it no input.
/// - `timeout`: how long the program may run before the backend ends it.
///
/// # Returns
/// What the program wrote and how it ended.
// TEST:exec::tests[a_job_with_input_carries_the_bytes]
pub fn exec_with_input(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    argv: &[String],
    input: &[u8],
    timeout: Duration,
) -> Result<ExecResult> {
    Ok(terminals.exec(
        Some(machine.machine.as_str()),
        &job_with_input(argv, input, timeout),
        CallOptions::default(),
    )?)
}

/// The job that runs one program with bytes on its standard input.
///
/// # Parameters
/// - `argv`: the program and its arguments.
/// - `input`: what the program reads.
/// - `timeout`: how long the program may run.
// TEST:exec::tests[a_job_with_input_carries_the_bytes]
fn job_with_input(argv: &[String], input: &[u8], timeout: Duration) -> ExecJob {
    let mut job = job_of(argv, None, timeout);
    job.set_input(input);
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_with_input_carries_the_bytes() {
        let argv = vec!["cat".to_owned()];
        let job = job_with_input(&argv, b"abc", Duration::from_secs(3));
        assert_eq!(job.argv, argv);
        assert_eq!(job.input_base64.as_deref(), Some("YWJj"));
        assert_eq!(job.timeout_ms, Some(3000));
        // No bytes is no input at all.
        assert_eq!(
            job_with_input(&argv, b"", Duration::from_secs(1)).input_base64,
            None
        );
    }

    #[test]
    fn a_job_keeps_the_program_the_folder_and_the_limit() {
        let argv = vec!["git".to_owned(), "status".to_owned()];
        let job = job_of(&argv, Some("/work"), Duration::from_millis(2500));
        assert_eq!(job.argv, argv);
        assert_eq!(job.line, None, "never a shell line");
        assert_eq!(job.cwd.as_deref(), Some("/work"));
        assert_eq!(job.timeout_ms, Some(2500));
        // No folder stays no folder.
        assert_eq!(job_of(&argv, None, Duration::from_secs(1)).cwd, None);
    }
}
