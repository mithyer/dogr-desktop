//! The programs that the built-in quick commands know: how to ask a machine whether one is installed, and the line that
//! installs it in a floating terminal.
//!
//! Only the two built-in buttons (lazygit and yazi) are known; any other command is run as typed, with no check. The table
//! is the only place that holds program names, so a command typed by a person never becomes part of a script: the
//! command picks a row, and the scripts are built from the row.
//!
//! This file is pure (no window, no core): the check itself is run by `ui/float_area.rs`.
// TEST:tools::tests
use crate::quick::QuickCommand;
use std::time::Duration;

/// The exit code of the probe script when the program is not on the machine. The code 0 means it was found; any other
/// code (a machine with no `sh`, a shell that failed, a signal) is not a verdict and the command is run anyway.
pub const MISSING_CODE: i32 = 3;

/// How long the probe may run: it starts the person's own login shell, which can be slow to start, but a click must not
/// wait for long.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// One program the app knows how to find and to install.
#[derive(Debug)]
pub struct Tool {
    /// The program's name, as typed to run it.
    pub program: &'static str,
    /// The page that says how to install it, shown when no package manager here can (and in the question).
    pub url: &'static str,
    /// The package managers to try, in order: the manager's program and the command that installs with it. A command that
    /// needs administrator rights starts with `sudo`, which asks for the password in the floating terminal.
    managers: &'static [(&'static str, &'static str)],
    /// The official Windows instructions and the manual WinGet command, if available.
    pub windows_install: Option<(&'static str, &'static str)>,
}

/// The known programs.
static TOOLS: [Tool; 2] = [
    Tool {
        program: "lazygit",
        url: "https://github.com/jesseduffield/lazygit#installation",
        windows_install: Some((
            "https://github.com/jesseduffield/lazygit#winget-windows-10-1709-or-later",
            "winget install -e --id=JesseDuffield.lazygit",
        )),
        managers: &[
            ("brew", "brew install lazygit"),
            ("pacman", "sudo pacman -S --noconfirm lazygit"),
            ("dnf", "sudo dnf install -y lazygit"),
            ("apt-get", "sudo apt-get install -y lazygit"),
        ],
    },
    Tool {
        program: "yazi",
        url: "https://yazi-rs.github.io/docs/installation/",
        windows_install: Some((
            "https://yazi-rs.github.io/docs/installation/#windows",
            "winget install sxyazi.yazi",
        )),
        managers: &[
            ("brew", "brew install yazi"),
            ("pacman", "sudo pacman -S --noconfirm yazi"),
            ("snap", "sudo snap install yazi --classic"),
            ("cargo", "cargo install --force yazi-build"),
        ],
    },
];

/// The quick commands a fresh list starts with: one button for each known program.
///
/// # Returns
/// The two commands, named after their programs.
// TEST:tools::tests[the_built_in_buttons_are_the_known_programs]
pub fn builtins() -> Vec<QuickCommand> {
    TOOLS
        .iter()
        // A new Windows profile should not offer a default with no native install route.
        .filter(|tool| !cfg!(windows) || tool.windows_install.is_some())
        .map(|tool| QuickCommand {
            name: tool.program.to_owned(),
            command: tool.program.to_owned(),
        })
        .collect()
}

/// Every known program (the list the edit dialog offers).
pub fn all() -> &'static [Tool] {
    &TOOLS
}

/// Finds the known program that a quick command runs.
///
/// # Parameters
/// - `entry`: the quick command.
///
/// # Returns
/// The row, or `None` when the command's first word is not a known program, or is a path (`/opt/bin/yazi`: the person
/// said where it is, so it is run as typed and never checked, which is also the way out when the check is wrong).
// TEST:tools::tests[a_known_program_is_found_by_its_first_word]
pub fn tool_of(entry: &QuickCommand) -> Option<&'static Tool> {
    let first = entry.command.split_whitespace().next()?;
    TOOLS.iter().find(|tool| tool.program == first)
}

/// What the check found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The program is on the machine.
    Found,
    /// The program is not on the machine: the person is asked whether to install it.
    Missing,
    /// The check could not say (no `sh` there, a timeout, an error): the command is run as if it were found.
    Unknown,
}

/// Turns the probe's exit into a verdict.
///
/// # Parameters
/// - `code`: the probe script's exit code; `None` when it did not end by itself or the call failed.
///
/// # Returns
/// The verdict.
// TEST:tools::tests[the_exit_code_gives_the_verdict]
pub fn verdict(code: Option<i32>) -> Verdict {
    match code {
        Some(0) => Verdict::Found,
        Some(MISSING_CODE) => Verdict::Missing,
        _ => Verdict::Unknown,
    }
}

impl Tool {
    /// The program and arguments that ask a machine whether the program is installed (run without a terminal).
    ///
    /// The person's own login shell is asked first, because that is where the shell that will run the program gets its
    /// `PATH`; common install paths are checked next on POSIX machines.
    ///
    /// # Parameters
    /// - `local_windows`: the execution host is this Windows machine, not a machine reached by SSH.
    ///
    /// # Returns
    /// The `argv` for `machine.exec`.
    // TEST:tools::tests[the_probe_is_valid_shell_and_finds_a_program_in_the_home_folder,windows_tools_use_native_commands]
    pub fn probe_argv(&self, local_windows: bool) -> Vec<String> {
        if local_windows {
            // Look for the native executable on the core's PATH without running it or loading a user profile.
            vec![
                "powershell.exe".into(),
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                format!(
                    "if (Get-Command {}.exe -CommandType Application -ErrorAction SilentlyContinue) {{ exit 0 }}; exit {MISSING_CODE}",
                    self.program
                ),
            ]
        } else {
            vec!["sh".to_owned(), "-c".to_owned(), self.probe_script()]
        }
    }

    /// The text of the probe script.
    fn probe_script(&self) -> String {
        let program = self.program;
        format!(
            "\"${{SHELL:-/bin/sh}}\" -ilc 'command -v {program}' </dev/null >/dev/null 2>&1 && exit 0; \
             for d in /opt/homebrew/bin /usr/local/bin \"$HOME/.local/bin\" \"$HOME/go/bin\" \"$HOME/.cargo/bin\"; \
             do [ -x \"$d/{program}\" ] && exit 0; done; exit {MISSING_CODE}"
        )
    }

    /// The line typed into the floating terminal's shell to install the program and then run the command.
    ///
    /// It tries the package managers in order and uses the first one that exists; when none exists, or the one that was
    /// used fails, it says so and shows the page that tells how to install by hand. The command after it runs only when
    /// the installation worked, so a failure stays on the screen for the person to read.
    ///
    /// # Parameters
    /// - `command`: the quick command to run after the installation.
    ///
    /// # Returns
    /// One line (no line break, and no single quote inside the script, so that one pair of single quotes holds it in every
    /// shell).
    // TEST:tools::tests[the_install_script_falls_back_to_the_page_when_nothing_can_install]
    pub fn install_line(&self, command: &str) -> String {
        format!("sh -c '{}' && {}", self.install_script(), command.trim())
    }

    /// The text of the install script (the part inside the single quotes of [`Tool::install_line`]).
    fn install_script(&self) -> String {
        let program = self.program;
        let url = self.url;
        let mut script = format!("printf \"\\033[2J\\033[H\"; echo \"Installing {program} ...\"; ");
        for (index, (manager, command)) in self.managers.iter().enumerate() {
            let word = if index == 0 { "if" } else { "elif" };
            script.push_str(&format!(
                "{word} command -v {manager} >/dev/null 2>&1; then {command}; "
            ));
        }
        script.push_str(&format!(
            "else echo \"No package manager that has {program} was found.\"; false; fi \
             || {{ echo; echo \"The installation did not work. How to install {program}: {url}\"; false; }}"
        ));
        script
    }
}

#[cfg(test)]
mod tests {
    use super::{MISSING_CODE, Verdict, all, builtins, tool_of, verdict};
    use crate::quick::{QuickCommand, clean};

    /// A quick command with only a command line.
    fn command(text: &str) -> QuickCommand {
        QuickCommand {
            name: String::new(),
            command: text.to_owned(),
        }
    }

    // TEST:tools[the_built_in_buttons_are_the_known_programs]
    #[test]
    fn the_built_in_buttons_are_the_known_programs() {
        let list = builtins();
        let names: Vec<_> = list.iter().map(|q| q.command.as_str()).collect();
        assert_eq!(names, ["lazygit", "yazi"]);
        // They survive the cleaning of a list, and each one is a program the app can check.
        assert_eq!(clean(list.clone()), list);
        assert!(list.iter().all(|q| tool_of(q).is_some()));
    }

    // TEST:tools[a_known_program_is_found_by_its_first_word]
    #[test]
    fn a_known_program_is_found_by_its_first_word() {
        assert_eq!(tool_of(&command("yazi")).unwrap().program, "yazi");
        assert_eq!(
            tool_of(&command("  lazygit -p /srv")).unwrap().program,
            "lazygit"
        );
        // Another program, a path, a program that only starts with the name, and nothing: no check.
        assert!(tool_of(&command("htop")).is_none());
        assert!(tool_of(&command("/opt/bin/yazi")).is_none());
        assert!(tool_of(&command("yazi2")).is_none());
        assert!(tool_of(&command("")).is_none());
    }

    /// Windows defaults use native executables and the exact official package IDs; SSH keeps the POSIX probe.
    #[test]
    fn windows_tools_use_native_commands() {
        let commands = [
            "winget install -e --id=JesseDuffield.lazygit",
            "winget install sxyazi.yazi",
        ];
        for (tool, command) in all().iter().zip(commands) {
            assert_eq!(
                tool.windows_install.map(|(_, command)| command),
                Some(command)
            );
            let argv = tool.probe_argv(true);
            assert_eq!(
                argv[..4],
                [
                    "powershell.exe",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command"
                ]
            );
            assert!(argv[4].contains(&format!(
                "Get-Command {}.exe -CommandType Application",
                tool.program
            )));
            assert!(argv[4].ends_with(&format!("exit {MISSING_CODE}")));
            assert_eq!(tool.probe_argv(false)[0], "sh");
        }
    }

    // TEST:tools[the_exit_code_gives_the_verdict]
    #[test]
    fn the_exit_code_gives_the_verdict() {
        assert_eq!(verdict(Some(0)), Verdict::Found);
        assert_eq!(verdict(Some(MISSING_CODE)), Verdict::Missing);
        // No `sh` on the machine, a signal, a timeout, a failed call: no verdict, so the command runs.
        for other in [Some(127), Some(1), Some(-1), None] {
            assert_eq!(verdict(other), Verdict::Unknown);
        }
    }

    #[test]
    fn the_scripts_hold_what_they_need_and_no_single_quote() {
        for tool in all() {
            let line = tool.install_line("  run-it --now ");
            // One line that ends with the command, so the command runs only after a good installation.
            assert!(!line.contains('\n'));
            assert!(line.starts_with("sh -c '"));
            assert!(line.ends_with("' && run-it --now"), "{line}");
            let script = tool.install_script();
            assert!(
                !script.contains('\''),
                "a single quote would end the quoting"
            );
            assert!(script.contains(tool.url) && script.contains(tool.program));
            for (manager, install) in tool.managers {
                assert!(script.contains(&format!("command -v {manager} ")));
                assert!(script.contains(install));
            }
            let probe = tool.probe_script();
            assert!(probe.contains(tool.program) && probe.contains("exit 3"));
        }
    }

    /// Runs a script with the system shell.
    #[cfg(unix)]
    fn sh(args: &[&str], envs: &[(&str, &str)]) -> std::process::Output {
        let mut run = std::process::Command::new("/bin/sh");
        run.args(args);
        for (key, value) in envs {
            run.env(key, value);
        }
        run.output().expect("run /bin/sh")
    }

    // TEST:tools[the_probe_is_valid_shell_and_finds_a_program_in_the_home_folder]
    #[cfg(unix)]
    #[test]
    fn the_probe_is_valid_shell_and_finds_a_program_in_the_home_folder() {
        use std::os::unix::fs::PermissionsExt;
        for tool in all() {
            // The scripts are valid shell (parsed, not run).
            assert!(
                sh(&["-n", "-c", &tool.probe_script()], &[])
                    .status
                    .success()
            );
            assert!(
                sh(&["-n", "-c", &tool.install_script()], &[])
                    .status
                    .success()
            );
            // A program in `$HOME/.local/bin` is found whatever the shell says.
            let home = std::env::temp_dir().join(format!(
                "dogr-tools-test-{}-{}",
                std::process::id(),
                tool.program
            ));
            let bin = home.join(".local/bin");
            std::fs::create_dir_all(&bin).unwrap();
            let file = bin.join(tool.program);
            std::fs::write(&file, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            let argv = tool.probe_argv(false);
            let found = sh(
                &[&argv[1], &argv[2]],
                &[("HOME", home.to_str().unwrap()), ("SHELL", "/bin/sh")],
            );
            let _ = std::fs::remove_dir_all(&home);
            assert_eq!(found.status.code(), Some(0));
        }
    }

    // TEST:tools[the_install_script_falls_back_to_the_page_when_nothing_can_install]
    #[cfg(unix)]
    #[test]
    fn the_install_script_falls_back_to_the_page_when_nothing_can_install() {
        for tool in all() {
            // With no program on the path at all there is no package manager: the script must say so, show the page, and
            // end with a failure (so that the command after `&&` does not run).
            let out = sh(
                &["-c", &tool.install_script()],
                &[("PATH", "/nonexistent-dogr-path")],
            );
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(!out.status.success());
            assert!(text.contains("No package manager"), "{text}");
            assert!(text.contains(tool.url), "{text}");
        }
    }
}
