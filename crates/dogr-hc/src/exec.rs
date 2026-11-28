//! Running one program on a machine without a terminal (`machine.exec`, the same as `hc exec --on <machine>`).
//!
//! Nothing shows in the owner's terminals: the core starts the program, collects what it wrote and ends everything it
//! started when it is done or when the time is up. Used for facts that are read from a machine (the git branch of a
//! folder), never for typing into a terminal.
// TEST:exec::tests (this file), live[git_facts_come_from_the_machine_that_owns_the_folders] (crates/dogr-hc/tests/live.rs)
use crate::Core;
use anyhow::{Context, Result};
use base64::Engine;
use serde_json::{Value, json};
use std::time::Duration;

/// How much longer than the program's own limit the call waits for the core's answer (the core needs a moment to end
/// the program and to send the result over a slow link).
const REPLY_SLACK: Duration = Duration::from_secs(3);

/// What a program wrote and how it ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecResult {
    /// The exit code; `None` when a signal ended the program or the time ran out.
    pub code: Option<i32>,
    /// What it wrote to its standard output (the core keeps the first 8 MB).
    pub stdout: Vec<u8>,
    /// What it wrote to its standard error (the core keeps the first 1 MB).
    pub stderr: Vec<u8>,
    /// The time ran out and the core ended the program; the output is what came so far.
    pub timed_out: bool,
}

impl ExecResult {
    /// Whether the program ended by itself with exit code 0.
    pub fn success(&self) -> bool {
        !self.timed_out && self.code == Some(0)
    }

    /// The standard output as text; bytes that are not UTF-8 are replaced.
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

/// The parameters of `machine.exec`.
///
/// # Parameters
/// - `machine`: the machine's name; empty for this computer (the core runs it itself then).
/// - `argv`: the program and its arguments, run as given (no shell: an argument can never be taken for a command).
/// - `cwd`: the working directory; `None`: the core's own (the machine's home with `machine`).
/// - `timeout`: how long the program may run before the core ends it.
///
/// # Returns
/// The JSON object for `Core::call`.
// TEST:exec::tests[params_name_the_machine_and_keep_arguments_apart]
pub fn exec_params(machine: &str, argv: &[String], cwd: Option<&str>, timeout: Duration) -> Value {
    let mut params = serde_json::Map::new();
    params.insert("argv".into(), json!(argv));
    if !machine.is_empty() {
        params.insert("on".into(), machine.into());
    }
    if let Some(cwd) = cwd {
        params.insert("cwd".into(), cwd.into());
    }
    params.insert("timeout".into(), json!(timeout.as_secs_f64()));
    Value::Object(params)
}

/// Reads the answer of `machine.exec`.
///
/// # Parameters
/// - `value`: the `result` of the call (`stdout` and `stderr` are base64).
///
/// # Returns
/// The result, or an error when a field is not what the core's schema promises.
// TEST:exec::tests[an_answer_is_decoded, a_bad_answer_is_an_error]
pub fn parse_result(value: &Value) -> Result<ExecResult> {
    let decode = |field: &str| -> Result<Vec<u8>> {
        let text = value[field].as_str().unwrap_or_default();
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .with_context(|| format!("machine.exec: `{field}` is not base64"))
    };
    Ok(ExecResult {
        code: value["code"].as_i64().and_then(|c| i32::try_from(c).ok()),
        stdout: decode("stdout")?,
        stderr: decode("stderr")?,
        timed_out: value["timed_out"].as_bool().unwrap_or(false),
    })
}

/// Runs one program on a machine without a terminal and waits for it.
///
/// A program that exits with a nonzero code or runs out of time is a result, not an error; an error means the call
/// itself failed (the machine is unknown or unreachable, the program could not be started, the core is gone).
///
/// # Parameters
/// - `core`: the connection to herdr-core.
/// - `machine`: the machine's name; empty for this computer.
/// - `argv`: the program and its arguments.
/// - `cwd`: the working directory, if it must not be the default.
/// - `timeout`: how long the program may run.
///
/// # Returns
/// What the program wrote and how it ended.
pub fn exec(
    core: &Core,
    machine: &str,
    argv: &[String],
    cwd: Option<&str>,
    timeout: Duration,
) -> Result<ExecResult> {
    let reply = core.call_timeout(
        "machine.exec",
        exec_params(machine, argv, cwd, timeout),
        timeout + REPLY_SLACK,
    )?;
    parse_result(&reply)
}

#[cfg(test)]
mod tests {
    use super::{ExecResult, exec_params, parse_result};
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn params_name_the_machine_and_keep_arguments_apart() {
        let argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            "echo $1".to_owned(),
            "a b; rm -rf /".to_owned(),
        ];
        let remote = exec_params("vps", &argv, Some("/srv"), Duration::from_secs(5));
        assert_eq!(remote["on"], "vps");
        assert_eq!(remote["cwd"], "/srv");
        assert_eq!(remote["timeout"], 5.0);
        // The strange argument stays one entry: nothing is joined into a shell line.
        assert_eq!(remote["argv"][3], "a b; rm -rf /");
        assert!(remote.get("line").is_none());
        // This computer has no `on`, and no cwd when none is given.
        let local = exec_params("", &argv, None, Duration::from_millis(1500));
        assert!(local.get("on").is_none());
        assert!(local.get("cwd").is_none());
        assert_eq!(local["timeout"], 1.5);
    }

    #[test]
    fn an_answer_is_decoded() {
        let answer = json!({
            "code": 3, "ms": 4, "stdout": "aGkK", "stderr": "", "truncated": false, "timed_out": false
        });
        let result = parse_result(&answer).unwrap();
        assert_eq!(result.code, Some(3));
        assert_eq!(result.stdout_text(), "hi\n");
        assert!(!result.success());
        let ok = parse_result(&json!({"code": 0, "stdout": "", "stderr": ""})).unwrap();
        assert!(ok.success());
        // A signal leaves no code; a timeout is never a success even with code 0.
        let killed =
            parse_result(&json!({"code": null, "signal": 9, "stdout": "", "stderr": ""})).unwrap();
        assert_eq!(killed.code, None);
        assert!(!killed.success());
        let late = ExecResult {
            code: Some(0),
            timed_out: true,
            ..Default::default()
        };
        assert!(!late.success());
    }

    #[test]
    fn a_bad_answer_is_an_error() {
        let bad = json!({"code": 0, "stdout": "***", "stderr": ""});
        assert!(parse_result(&bad).is_err());
    }
}
