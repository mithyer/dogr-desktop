//! Running one program on a machine without a terminal (`machine.exec`, the same as `hc exec --on <machine>`).
//!
//! Nothing shows in the owner's terminals: the core starts the program, collects what it wrote and ends everything it
//! started when it is done or when the time is up. Used for facts that are read from a machine (the git branch of a
//! folder), never for typing into a terminal.
//!
//! The call itself is the library's ([`MachineExec`]); this module gives the modules above it (git, agents, folder,
//! worktree) one short function and one name for the answer.
// TEST:live[git_facts_come_from_the_machine_that_owns_the_folders] (crates/dogr-hc/tests/live.rs); the parsing of the
// answer is covered by the library (`herdr_services[a_program_is_run_and_its_output_is_read]`)
use anyhow::Result;
use dogr_shell::herdr::Connection;
use dogr_shell::{CallOptions, MachineExec, ScopedMachineId};
use std::time::Duration;

/// What a program wrote and how it ended: the library's reply (`code`, `stdout`, `stderr`, `timed_out`, ...).
pub type ExecResult = dogr_shell::ExecReply;

/// Runs one program on a machine without a terminal and waits for it.
///
/// A program that exits with a nonzero code or runs out of time is a result, not an error; an error means the call
/// itself failed (the machine is unknown or unreachable, the program could not be started, the core is gone). The library
/// sends the call as one that changes something, so a lost reply is `OutcomeUnknown` and the program is never run twice.
///
/// # Parameters
/// - `connection`: the connection to herdr-core.
/// - `machine`: the machine to run it on (the connection's own host runs it locally).
/// - `argv`: the program and its arguments, run as given (no shell: an argument can never be taken for a command).
/// - `cwd`: the working directory, if it must not be the default.
/// - `timeout`: how long the program may run before the core ends it.
///
/// # Returns
/// What the program wrote and how it ended.
pub fn exec(
    connection: &Connection,
    machine: &ScopedMachineId,
    argv: &[String],
    cwd: Option<&str>,
    timeout: Duration,
) -> Result<ExecResult> {
    // The call waits for the program's own limit plus a few seconds, so a program that runs to its limit still reports.
    Ok(connection.exec(machine, argv, cwd, timeout, CallOptions::default())?)
}
