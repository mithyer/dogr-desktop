//! The coding agents a machine can start: the table of the ones we know, the check of which of them a machine has, and
//! the command that starts one in a terminal.
//!
//! herdr-core has no query for installed agents (and Collie, which has one, is not part of the desktop app), so the app
//! asks the machine itself: one `machine.exec` of a fixed script, run by the machine's own login shell so that what the
//! person's terminal finds is found here too (an app started from the Dock has only a minimal `PATH`). The table, the
//! shell wrapper and the answer format follow herdr-app (`defaults/programs.json`, `src/programs.rs`,
//! `src/remote_shell.rs`; Apache-2.0, see NOTICE); changes are marked `DOGR:`.
//!
//! POSIX machines only (the same limit as the git facts): a machine without `sh` answers an error and the menu shows
//! only the plain terminal.
// TEST:agents::tests (this file)
use crate::exec::{ExecResult, exec};
use anyhow::{Result, bail};
use dogr_shell::ScopedMachineId;
use dogr_shell::commands::Terminals;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long the check may run before the core ends it (a login shell that loads a heavy profile needs a few seconds).
const CHECK_LIMIT: Duration = Duration::from_secs(20);

/// How long an answer is trusted before the menu asks again.
pub const LIFE: Duration = Duration::from_secs(60);

/// How long a failed check waits before it is tried again (so a machine that is down is not asked at every click).
pub const RETRY: Duration = Duration::from_secs(10);

/// The line the check prints last; an answer without it was cut short by a shell that exited early.
const COMPLETE: &str = "herdr-check-complete";

/// The marker in front of each program the check found (an interactive shell may print its own text around them).
const HAS: &str = "herdr-has:";

/// One coding agent the app can start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agent {
    /// The table key (`claude`, `codex`); stable, used for icons and labels.
    pub key: &'static str,
    /// The name shown to people.
    pub name: &'static str,
    /// The command and its arguments that start the agent; the first word is what the check looks for.
    pub run: &'static [&'static str],
}

/// Every agent the menu can start, the most used first and the rest by key (the order of herdr-app's menu).
pub const AGENTS: &[Agent] = &[
    Agent {
        key: "claude",
        name: "Claude Code",
        run: &["claude"],
    },
    Agent {
        key: "codex",
        name: "Codex",
        run: &["codex", "--no-daemon"],
    },
    Agent {
        key: "pi",
        name: "Pi",
        run: &["pi"],
    },
    Agent {
        key: "opencode",
        name: "OpenCode",
        run: &["opencode"],
    },
    Agent {
        key: "cursor",
        name: "Cursor",
        run: &["agent"],
    },
    Agent {
        key: "copilot",
        name: "Copilot",
        run: &["copilot"],
    },
    Agent {
        key: "amp",
        name: "Amp",
        run: &["amp"],
    },
    Agent {
        key: "gemini",
        name: "Gemini",
        run: &["gemini"],
    },
    Agent {
        key: "grok",
        name: "Grok",
        run: &["grok"],
    },
    Agent {
        key: "antigravity",
        name: "Antigravity",
        run: &["agy"],
    },
    Agent {
        key: "crush",
        name: "Crush",
        run: &["crush"],
    },
    Agent {
        key: "dsh-tui",
        name: "DeepSeek Harness",
        run: &["dsh-tui"],
    },
    Agent {
        key: "goose",
        name: "goose",
        run: &["goose"],
    },
    Agent {
        key: "hermes",
        name: "Hermes",
        run: &["hermes"],
    },
    Agent {
        key: "kimi",
        name: "Kimi",
        run: &["kimi"],
    },
    Agent {
        key: "kiro",
        name: "Kiro",
        run: &["kiro-cli"],
    },
    Agent {
        key: "omp",
        name: "oh-my-pi",
        run: &["omp"],
    },
    Agent {
        key: "pig",
        name: "PiG",
        run: &["pig"],
    },
    Agent {
        key: "qoder",
        name: "Qoder",
        run: &["qodercli"],
    },
];

/// The start command of dogr-pi-commander (<https://github.com/mithyer/dogr-pi-commander>): a pi that directs the other
/// agents of one space and writes nothing itself. It is not in [`AGENTS`], because a space has at most one: the menu shows
/// it as a row of its own, which leads to the commander that is already there.
pub const COMMANDER: Agent = Agent {
    key: "commander",
    name: "Commander",
    run: &["dgrm"],
};

/// Runs a fixed script in the machine's own shell, with the arguments passed as arguments (never pasted into the
/// script, so an argument can never be taken for a command).
///
/// The shell is the machine's `$SHELL` (login and interactive, so its profiles set `PATH`); a shell that cannot parse
/// the script (nushell) falls back to plain `sh`. The words of the command stay at `argv[4..]`.
///
/// # Parameters
/// - `posix`: the script for sh, bash, zsh, dash and ksh.
/// - `fish`: the script for fish.
/// - `fallback`: the script for any other shell, run by `sh`.
/// - `args`: the arguments of the script (`$@`; `$0` is the shell's path).
///
/// # Returns
/// The argument list for `machine.exec` or a terminal start.
// DOGR: ported from herdr-app `remote_shell::in_shell`; the code is the same, only documented here.
fn in_shell(posix: &str, fish: &str, fallback: &str, args: &[String]) -> Vec<String> {
    let quote = |s: &str| s.replace('\'', "'\\''");
    let script = format!(
        r#"shell=${{SHELL:-/bin/sh}}
case "${{shell##*/}}" in
  fish) exec "$shell" -lic '{}' "$shell" "$@" ;;
  sh|bash|zsh|dash|ksh) exec "$shell" -lic '{}' "$shell" "$@" ;;
  *) exec sh -c '{}' sh "$@" ;;
esac"#,
        quote(fish),
        quote(posix),
        quote(fallback),
    );
    let mut argv = vec!["sh".into(), "-c".into(), script, "sh".into()];
    argv.extend(args.iter().cloned());
    argv
}

/// The command that prints which of some programs the machine's shell can start.
///
/// # Parameters
/// - `commands`: the program names to look for.
///
/// # Returns
/// The argument list for `machine.exec`.
// TEST:agents::tests[the_check_finds_programs_on_the_path_of_the_shell]
pub fn check_argv(commands: &[String]) -> Vec<String> {
    // `unalias` first: an alias cannot be run by `"$@"`, so it must not count as installed.
    let posix = "for c; do unalias -- \"$c\" 2>/dev/null; command -v \"$c\" >/dev/null 2>&1 && printf 'herdr-has:%s\\n' \"$c\"; done; printf '\\nherdr-check-complete\\n'";
    let fish = "for c in $argv[2..]; command -v $c >/dev/null 2>&1; and printf 'herdr-has:%s\\n' $c; end; printf '\\nherdr-check-complete\\n'";
    in_shell(posix, fish, posix, commands)
}

/// The command that starts a program in a terminal: the program runs in the machine's login shell, and when it ends
/// the same shell stays, so the terminal does not vanish with its first screen of an error.
///
/// # Parameters
/// - `run`: the program and its arguments.
///
/// # Returns
/// The argument list for `TerminalAdmin::run`.
// TEST:agents::tests[the_launch_runs_the_program_and_keeps_the_shell]
pub fn launch_argv(run: &[&str]) -> Vec<String> {
    let args: Vec<String> = run.iter().map(|s| (*s).to_owned()).collect();
    in_shell(
        "\"$@\"; exec \"$0\" -li",
        "command $argv[2..]; exec $argv[1] -li",
        "\"$@\"; exec \"${SHELL:-sh}\" -i",
        &args,
    )
}

/// The command that runs a program of the person once, found on the `PATH` of the machine's login shell, and ends with it.
///
/// # Parameters
/// - `run`: the program and its arguments.
///
/// # Returns
/// The argument list for `machine.exec`. The shell's profiles may print something before the program does.
// TEST:agents::tests[a_program_runs_once_with_its_input_and_its_exit_status]
pub fn once_argv(run: &[&str]) -> Vec<String> {
    let args: Vec<String> = run.iter().map(|s| (*s).to_owned()).collect();
    in_shell("\"$@\"", "command $argv[2..]", "\"$@\"", &args)
}

/// Reads the answer of the check.
///
/// # Parameters
/// - `result`: how the check ended and what it wrote.
///
/// # Returns
/// The program names that were found, or an error when the check itself did not work (a shell that exited early is not
/// "no agent installed").
// TEST:agents::tests[an_answer_without_the_end_marker_is_an_error, the_found_programs_are_read_between_noise]
pub fn parse_installed(result: &ExecResult) -> Result<HashSet<String>> {
    let out = &result.stdout;
    if !result.success() || !out.lines().any(|line| line == COMPLETE) {
        let why = &result.stderr;
        bail!(
            "could not check installed agents (exit {}): {}",
            result.code.map_or_else(|| "none".into(), |c| c.to_string()),
            why.trim()
        );
    }
    // A prompt or a greeting may stand in front of a marker on the same line: split at the marker, not at lines.
    Ok(out
        .split(HAS)
        .skip(1)
        .filter_map(|s| s.split_whitespace().next())
        .map(str::to_owned)
        .collect())
}

/// The agents of the table that were found.
///
/// # Parameters
/// - `found`: the program names the check printed.
///
/// # Returns
/// The agents whose first word is among them, in the table's order, and [`COMMANDER`] last when it is there.
// TEST:agents::tests[the_found_programs_become_agents_in_table_order]
pub fn installed_agents(found: &HashSet<String>) -> Vec<&'static Agent> {
    AGENTS
        .iter()
        .chain([&COMMANDER])
        .filter(|a| a.run.first().is_some_and(|c| found.contains(*c)))
        .collect()
}

/// Asks a machine which agents of the table it can start (blocks up to [`CHECK_LIMIT`]).
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine to ask.
///
/// # Returns
/// The agents it has (see [`installed_agents`]), or an error when the machine could not be asked or the check did not work.
pub fn probe(terminals: &dyn Terminals, machine: &ScopedMachineId) -> Result<Vec<&'static Agent>> {
    let mut commands: Vec<String> = AGENTS
        .iter()
        .chain([&COMMANDER])
        .filter_map(|a| a.run.first())
        .map(|c| (*c).to_owned())
        .collect();
    commands.dedup();
    let result = exec(
        terminals,
        machine,
        &check_argv(&commands),
        None,
        CHECK_LIMIT,
    )?;
    Ok(installed_agents(&parse_installed(&result)?))
}

/// What the book knows about one machine.
#[derive(Clone)]
struct Entry {
    /// When the answer (or the failure) came.
    at: Instant,
    /// The agents of the last good answer; a later failure keeps them, so the menu does not lose its list for a blip.
    found: Option<Vec<&'static Agent>>,
    /// The last try failed.
    failed: bool,
}

/// What the menu shows for a machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Known {
    /// Nobody asked yet, or the first answer is on its way.
    Loading,
    /// The check did not work and nothing older is known.
    Failed,
    /// The agents the machine has (maybe none).
    Ready(Vec<&'static Agent>),
}

/// The answers of the check, one per machine, with the rules for when to ask again. Pure data, so that the rules are
/// tested without waiting.
// TEST:agents::tests[the_book_asks_once_and_then_after_the_life, a_failure_is_retried_sooner_and_keeps_the_old_list, one_check_runs_per_machine]
#[derive(Default)]
pub struct AgentBook {
    /// The answers by machine name (empty for this computer).
    entries: HashMap<String, Entry>,
    /// The machines with a check in progress.
    running: HashSet<String>,
}

impl AgentBook {
    /// An empty book.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the one check slot of a machine when the answer is missing or old.
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    /// - `now`: the current time.
    ///
    /// # Returns
    /// `true` when the caller must ask now; it must then call [`AgentBook::finish`] when the call ends, whatever the
    /// outcome. `false`: a check is running or the answer is still fresh.
    pub fn begin(&mut self, machine: &str, now: Instant) -> bool {
        if self.running.contains(machine) {
            return false;
        }
        let fresh = self.entries.get(machine).is_some_and(|e| {
            let life = if e.failed { RETRY } else { LIFE };
            now.saturating_duration_since(e.at) < life
        });
        if fresh {
            return false;
        }
        self.running.insert(machine.to_owned());
        true
    }

    /// Records the end of a check and frees the machine's slot.
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    /// - `outcome`: the agents found, or `None` when the check failed.
    /// - `now`: the current time.
    pub fn finish(&mut self, machine: &str, outcome: Option<Vec<&'static Agent>>, now: Instant) {
        self.running.remove(machine);
        let old = self.entries.remove(machine).and_then(|e| e.found);
        let failed = outcome.is_none();
        self.entries.insert(
            machine.to_owned(),
            Entry {
                at: now,
                found: outcome.or(old),
                failed,
            },
        );
    }

    /// What the menu shows for a machine.
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    pub fn known(&self, machine: &str) -> Known {
        match self.entries.get(machine) {
            None => Known::Loading,
            Some(e) => match &e.found {
                Some(found) => Known::Ready(found.clone()),
                None => Known::Failed,
            },
        }
    }

    /// Forgets a machine (it was removed), also a check that was running for it.
    ///
    /// # Parameters
    /// - `machine`: the machine's name; empty for this computer.
    pub fn forget_machine(&mut self, machine: &str) {
        self.entries.remove(machine);
        self.running.remove(machine);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{
        AGENTS, AgentBook, Known, LIFE, RETRY, check_argv, installed_agents, launch_argv,
        parse_installed,
    };
    use crate::exec::ExecResult;
    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Instant;

    /// A made-up check result.
    fn result(code: i32, out: &str) -> ExecResult {
        ExecResult {
            code: Some(code),
            stdout: out.to_owned(),
            ..Default::default()
        }
    }

    /// A scratch home whose `bin` folder holds executables, removed when dropped.
    struct Home(PathBuf);

    impl Home {
        fn new(programs: &[&str]) -> Self {
            use std::os::unix::fs::PermissionsExt;
            // One folder per call: tests run in parallel inside one process.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "dogr-agents-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            // A stand-in for the login shell: it drops the `-lic` flags and runs the script with plain `sh`. A real
            // login shell would rebuild `PATH` from the system's files (macOS `path_helper`) and find the programs
            // that are installed on the computer running the test.
            std::fs::create_dir_all(dir.join("shell")).unwrap();
            let shell = dir.join("shell").join("bash");
            std::fs::write(&shell, "#!/bin/sh\nshift\nexec /bin/sh -c \"$@\"\n").unwrap();
            std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
            for p in programs {
                let file = dir.join("bin").join(p);
                std::fs::write(&file, "#!/bin/sh\necho started \"$@\"\n").unwrap();
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            Self(dir)
        }

        /// Runs an argument list with this home, `sh` as the login shell and only the scratch `bin` on the path.
        fn run(&self, argv: &[String]) -> (Option<i32>, String) {
            let out = Command::new(&argv[0])
                .args(&argv[1..])
                .env_clear()
                .env("HOME", &self.0)
                .env("SHELL", self.0.join("shell").join("bash"))
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", self.0.join("bin").display()),
                )
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            )
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The names the table looks for.
    fn commands() -> Vec<String> {
        AGENTS.iter().map(|a| a.run[0].to_owned()).collect()
    }

    #[test]
    fn the_table_has_unique_keys_and_something_to_run() {
        let keys: HashSet<&str> = AGENTS.iter().map(|a| a.key).collect();
        assert_eq!(keys.len(), AGENTS.len());
        assert!(
            AGENTS
                .iter()
                .all(|a| !a.run.is_empty() && !a.name.is_empty())
        );
        assert_eq!(AGENTS[0].key, "claude", "the most used come first");
    }

    #[test]
    fn the_check_finds_programs_on_the_path_of_the_shell() {
        // `sh` with a scratch path: only the two fake programs exist, whatever the machine running the test has.
        let home = Home::new(&["claude", "agy"]);
        let (code, out) = home.run(&check_argv(&commands()));
        assert_eq!(code, Some(0));
        let found = parse_installed(&result(0, &out)).unwrap();
        let agents: Vec<&str> = installed_agents(&found).iter().map(|a| a.key).collect();
        assert_eq!(agents, ["claude", "antigravity"]);
    }

    #[test]
    fn the_launch_runs_the_program_and_keeps_the_shell() {
        let home = Home::new(&["codex"]);
        // The kept shell is the stand-in again; with no input it ends at once, so the run returns.
        let (_, text) = home.run(&launch_argv(&["codex", "--no-daemon"]));
        assert!(
            text.contains("started --no-daemon"),
            "the program ran: {text}"
        );
    }

    #[test]
    fn a_quote_in_an_argument_stays_an_argument() {
        // The words are arguments of the script, never pasted into it.
        let argv = launch_argv(&["it's; touch /tmp/dogr-never"]);
        assert_eq!(argv[4], "it's; touch /tmp/dogr-never");
        assert_eq!(&argv[..2], ["sh", "-c"]);
    }

    #[test]
    fn the_found_programs_are_read_between_noise() {
        let out = "rc greeting herdr-has:claude\nprompt$ herdr-has:pi\n\nherdr-check-complete\n";
        let found = parse_installed(&result(0, out)).unwrap();
        assert_eq!(found, HashSet::from(["claude".to_owned(), "pi".to_owned()]));
    }

    #[test]
    fn an_answer_without_the_end_marker_is_an_error() {
        assert!(parse_installed(&result(0, "herdr-has:claude\n")).is_err());
        assert!(parse_installed(&result(1, "\nherdr-check-complete\n")).is_err());
        let mut timed_out = result(0, "\nherdr-check-complete\n");
        timed_out.timed_out = true;
        assert!(parse_installed(&timed_out).is_err());
        // Nothing installed is an answer, not an error.
        assert!(
            parse_installed(&result(0, "\nherdr-check-complete\n"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn the_found_programs_become_agents_in_table_order() {
        let found: HashSet<String> = ["dgrm", "kiro-cli", "claude", "agent", "unknown"]
            .map(String::from)
            .into();
        let keys: Vec<&str> = installed_agents(&found).iter().map(|a| a.key).collect();
        assert_eq!(keys, ["claude", "cursor", "kiro", "commander"]);
    }

    #[test]
    fn the_book_asks_once_and_then_after_the_life() {
        let mut book = AgentBook::new();
        let t0 = Instant::now();
        assert_eq!(book.known("m"), Known::Loading);
        assert!(book.begin("m", t0));
        book.finish("m", Some(vec![&AGENTS[0]]), t0);
        assert_eq!(book.known("m"), Known::Ready(vec![&AGENTS[0]]));
        assert!(!book.begin("m", t0 + LIFE / 2), "fresh");
        assert!(book.begin("m", t0 + LIFE), "old");
    }

    #[test]
    fn a_failure_is_retried_sooner_and_keeps_the_old_list() {
        let mut book = AgentBook::new();
        let t0 = Instant::now();
        assert!(book.begin("m", t0));
        book.finish("m", None, t0);
        assert_eq!(book.known("m"), Known::Failed);
        assert!(!book.begin("m", t0 + RETRY / 2));
        assert!(book.begin("m", t0 + RETRY));
        book.finish("m", Some(vec![&AGENTS[1]]), t0 + RETRY);
        // A later failure does not take the list away.
        assert!(book.begin("m", t0 + RETRY + LIFE));
        book.finish("m", None, t0 + RETRY + LIFE);
        assert_eq!(book.known("m"), Known::Ready(vec![&AGENTS[1]]));
    }

    #[test]
    fn one_check_runs_per_machine() {
        let mut book = AgentBook::new();
        let t0 = Instant::now();
        assert!(book.begin("a", t0));
        assert!(!book.begin("a", t0 + LIFE * 2), "a check is running");
        assert!(book.begin("b", t0), "another machine is independent");
        book.forget_machine("a");
        assert!(
            book.begin("a", t0),
            "a forgotten machine can be asked again"
        );
    }

    #[test]
    fn a_program_runs_once_with_its_input_and_its_exit_status() {
        use std::io::Write as _;
        let argv = super::once_argv(&["sh", "-c", "cat; echo \"$1\"; exit 3", "x", "a 'b' $HOME"]);
        let mut child = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .env("SHELL", "/bin/sh")
            .env("HOME", "/nowhere")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"in\n").unwrap();
        let done = child.wait_with_output().unwrap();
        assert_eq!(done.status.code(), Some(3));
        assert!(String::from_utf8_lossy(&done.stdout).ends_with("in\na 'b' $HOME\n"));
    }
}
